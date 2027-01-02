use crate::node::{Node, Socket};
use anyhow::{Context, Result, bail, ensure};
use futures_util::{SinkExt, StreamExt};
use std::{
    path::Path,
    time::{Duration, Instant},
};
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::{Bytes, Message};

const CONFIG: u8 = 1;
const FRAME: u8 = 2;
const ACK: u8 = 16;

async fn next(socket: &mut Socket) -> Result<Bytes> {
    loop {
        match socket.next().await.context("desktop disconnected")?? {
            Message::Binary(bytes) if !bytes.is_empty() => return Ok(bytes),
            Message::Close(Some(frame)) => bail!("desktop disconnected: {}", frame.reason),
            Message::Close(None) => bail!("desktop disconnected"),
            Message::Ping(_) | Message::Pong(_) => continue,
            _ => bail!("invalid desktop message"),
        }
    }
}

async fn open(node: &Node) -> Result<(Socket, u16, u16)> {
    let mut socket = node.desktop_socket().await?;
    loop {
        match next(&mut socket).await?.as_ref() {
            [CONFIG, a, b, c, d] => {
                let width = u16::from_le_bytes([*a, *b]);
                let height = u16::from_le_bytes([*c, *d]);
                ensure!(width > 0 && height > 0, "invalid desktop dimensions");
                return Ok((socket, width, height));
            }
            [CONFIG | FRAME, ..] => bail!("invalid desktop configuration"),
            _ => {}
        }
    }
}

// Append frames in delivery order, keeping a single buffer until the recording succeeds.
struct Ivf {
    data: Vec<u8>,
    count: u32,
    keys: u32,
    base: u64,
    last: u64,
    needs_key: bool,
}

impl Ivf {
    fn new(width: u16, height: u16) -> Self {
        let mut data = Vec::from(*b"DKIF\0\0\x20\0AV01");
        data.extend(width.to_le_bytes());
        data.extend(height.to_le_bytes());
        data.extend(1_000_000u32.to_le_bytes()); // timestamps are microseconds
        data.extend(1u32.to_le_bytes());
        data.extend([0; 8]);
        Self {
            data,
            count: 0,
            keys: 0,
            base: 0,
            last: 0,
            needs_key: true,
        }
    }

    fn append(&mut self, packet: &[u8], elapsed: Duration) -> Result<Option<Message>> {
        let data = &packet[1..];
        match packet[0] {
            CONFIG => {
                ensure!(
                    data == &self.data[12..16],
                    "desktop dimensions changed during recording"
                );
                // A replacement encoder starts its own clock. Arrival time also includes the pause.
                self.base = (elapsed.as_micros() as u64).max(self.last.saturating_add(1));
                self.needs_key = true;
                return Ok(None);
            }
            FRAME => ensure!(data.len() > 13, "empty desktop frame"),
            _ => return Ok(None),
        }
        let seq = u32::from_le_bytes(data[..4].try_into()?);
        ensure!(seq == self.count + 1, "desktop frame out of sequence");
        let key = data[4] & 1 != 0;
        ensure!(!self.needs_key || key, "expected a keyframe");
        let pts = u64::from_le_bytes(data[5..13].try_into()?);
        self.last = self
            .base
            .checked_add(pts)
            .context("invalid frame timestamp")?;
        self.needs_key = false;
        self.keys += u32::from(key);
        self.count += 1;
        let frame = &data[13..];
        self.data.extend((frame.len() as u32).to_le_bytes());
        self.data.extend(self.last.to_le_bytes());
        self.data.extend_from_slice(frame);
        let [a, b, c, d] = seq.to_le_bytes();
        Ok(Some(Message::binary(vec![ACK, a, b, c, d])))
    }

    fn finish(mut self) -> Vec<u8> {
        self.data[24..28].copy_from_slice(&self.count.to_le_bytes());
        self.data
    }
}

pub(super) async fn save(node: &Node, file: &Path, length: Duration) -> Result<()> {
    let started = Instant::now();
    let (mut socket, width, height) = timeout(Duration::from_secs(30), open(node))
        .await
        .context("the desktop did not start streaming in time")??;
    let connected = started.elapsed();
    let mut video = Ivf::new(width, height);
    let (mut first, mut last, mut longest) = (None, None, Duration::ZERO);
    let deadline = tokio::time::sleep(length);
    tokio::pin!(deadline);
    let mut heartbeat = tokio::time::interval(Duration::from_secs(10));
    heartbeat.tick().await;
    loop {
        let packet = tokio::select! {
            _ = &mut deadline => break,
            _ = heartbeat.tick() => {
                socket.send(Message::Ping(Bytes::new())).await?;
                continue;
            }
            message = next(&mut socket) => message?,
        };
        let now = started.elapsed();
        let Some(ack) = video.append(&packet, now - connected)? else {
            continue;
        };
        socket.send(ack).await?;
        first.get_or_insert(now);
        if let Some(prev) = last.replace(now) {
            longest = longest.max(now - prev);
        }
    }
    let _ = socket.close(None).await;
    let (count, keys) = (video.count, video.keys);
    let out = video.finish();
    let bytes = out.len() - 32 - 12 * count as usize;
    tokio::fs::write(file, &out)
        .await
        .with_context(|| format!("could not write {}", file.display()))?;
    println!(
        "{width}x{height}, {count} frames ({keys} key) in {} s, {} kB, streaming after {} ms, first frame after {} ms, longest wait for a frame {} ms",
        length.as_secs(),
        bytes / 1000,
        connected.as_millis(),
        first.map_or(0, |first| first.as_millis()),
        longest.as_millis(),
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_in_order_across_encoder_restarts() {
        let mut video = Ivf::new(800, 600);
        let mut frame = [FRAME, 1, 0, 0, 0, 1, 7, 0, 0, 0, 0, 0, 0, 0, 42];
        let ack = video.append(&frame, Duration::ZERO).unwrap().unwrap();
        assert_eq!(ack.into_data().as_ref(), &[ACK, 1, 0, 0, 0]);
        assert!(video.append(&frame, Duration::ZERO).is_err());
        assert!(
            video
                .append(&[CONFIG, 32, 3, 88, 2], Duration::from_secs(1))
                .unwrap()
                .is_none()
        );
        frame[1] = 2;
        frame[5] = 0;
        assert!(video.append(&frame, Duration::ZERO).is_err());
        frame[5] = 1;
        video.append(&frame, Duration::from_secs(1)).unwrap();
        let file = video.finish();
        assert_eq!(&file[24..28], &2u32.to_le_bytes());
        assert_eq!(&file[36..44], &7u64.to_le_bytes());
        assert_eq!(&file[49..57], &1_000_007u64.to_le_bytes());
        assert_eq!(file[57], 42);
    }
}
