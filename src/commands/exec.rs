//! Runs a process in a sandbox and follows it. The process outlives the
//! connection: if the socket drops, this reconnects and resumes after the last
//! output it printed.

use std::collections::HashMap;
use std::time::Duration;

use anyhow::{anyhow, bail};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;

use crate::api::Api;
use crate::node::{Node, Socket};

// The socket multiplexes streams; one process needs only one ID.
const STREAM: u32 = 1;
// Asks whether the input sent so far reached the process.
const CHECK: u32 = 2;
const STDOUT: u8 = 1;
const RECONNECT_TRIES: u32 = 6;

pub enum Start {
    Spawn {
        argv: Vec<String>,
        env: Vec<String>,
        cwd: String,
        stdin: bool,
        user: String,
    },
    Attach {
        process: u64,
        from_seq: u64,
        tail: Option<u32>,
        follow: bool,
    },
}

impl Start {
    fn message(&self) -> anyhow::Result<Value> {
        Ok(match self {
            Start::Spawn {
                argv,
                env,
                cwd,
                stdin,
                user,
            } => {
                let mut vars = HashMap::new();
                for pair in env {
                    let (key, value) = pair
                        .split_once('=')
                        .ok_or_else(|| anyhow!("--env takes KEY=VALUE, got {pair}"))?;
                    vars.insert(key, value);
                }
                json!({ "op": "spawn", "id": STREAM, "argv": argv, "env": vars, "cwd": cwd, "stdin": stdin, "user": user })
            }
            Start::Attach {
                process,
                from_seq,
                tail,
                follow,
            } => {
                json!({ "op": "attach", "id": STREAM, "process": process, "from_seq": from_seq, "tail": tail, "follow": follow })
            }
        })
    }
}

pub struct Options {
    /// Pass this terminal's stdin to the process.
    pub stdin: bool,
    /// Return once the process has started.
    pub detach: bool,
    /// Ctrl+C signals the process instead of detaching from it.
    pub forward_signals: bool,
    pub no_wake: bool,
}

enum Ended {
    Exit(i32),
    Detached,
    Dropped,
}

/// Reads stdin on its own task, since a read cancelled by `select!` would drop
/// the bytes it had taken. An empty chunk marks end of input.
fn read_stdin() -> mpsc::Receiver<Vec<u8>> {
    let (chunks, receiver) = mpsc::channel(8);
    tokio::spawn(async move {
        let mut stdin = tokio::io::stdin();
        let mut buffer = vec![0u8; 64 * 1024];
        loop {
            let read = stdin.read(&mut buffer).await.unwrap_or(0);
            if chunks.send(buffer[..read].to_vec()).await.is_err() || read == 0 {
                break;
            }
        }
    });
    receiver
}

async fn interrupt() {
    let _ = tokio::signal::ctrl_c().await;
}

#[cfg(unix)]
async fn terminate() {
    use tokio::signal::unix::{SignalKind, signal};
    match signal(SignalKind::terminate()) {
        Ok(mut stream) => {
            stream.recv().await;
        }
        Err(_) => std::future::pending().await,
    }
}

#[cfg(not(unix))]
async fn terminate() {
    std::future::pending().await
}

/// Input sent to a process whose stdin is closed: started without `-i`,
/// closed with `send --eof`, or exited.
pub fn takes_no_input(process: &Value) -> String {
    format!("process {process} takes no input: start it again with exec -d -i to send it input")
}

fn signal_message(signal: i32) -> Message {
    Message::text(json!({ "op": "signal", "id": STREAM, "signal": signal }).to_string())
}

/// What `exec -d` prints: the isles process ID, and where the guest says so,
/// the Linux PID, the user and the working directory.
fn started_line(event: &Value) -> String {
    let mut line = format!("process {}", event["process"]);
    if let Some(pid) = event["pid"].as_i64() {
        line += &format!(" (pid {pid})");
    }
    if let Some(user) = event["user"].as_str() {
        line += &format!(" as {user}");
    }
    if let Some(cwd) = event["cwd"].as_str() {
        line += &format!(" in {cwd}");
    }
    line
}

struct Session {
    /// Set once the node reports the process started.
    process: Option<u64>,
    /// Whether this connection follows the process yet. Input sent before it
    /// does is refused.
    following: bool,
    /// Sequence number of the last output printed.
    last_seq: Option<u64>,
    stdin: Option<mpsc::Receiver<Vec<u8>>>,
    options: Options,
    attached: bool,
    follow: bool,
}

impl Session {
    /// Follows the process until it exits or the connection drops.
    async fn follow(&mut self, socket: &mut Socket) -> anyhow::Result<Ended> {
        let (mut stdout, mut stderr) = (tokio::io::stdout(), tokio::io::stderr());
        loop {
            let forwarding = self.following;
            let stdin = &mut self.stdin;
            let input = async {
                match stdin.as_mut().filter(|_| forwarding) {
                    Some(stdin) => stdin.recv().await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                message = socket.next() => match message {
                    // Output frame: stream ID (4 bytes), fd (1), sequence (8), data.
                    Some(Ok(Message::Binary(frame))) if frame.len() >= 13 => {
                        self.last_seq = Some(u64::from_be_bytes(frame[5..13].try_into()?));
                        if frame[4] == STDOUT {
                            stdout.write_all(&frame[13..]).await?;
                            stdout.flush().await?;
                        } else {
                            stderr.write_all(&frame[13..]).await?;
                        }
                    }
                    Some(Ok(Message::Text(text))) => {
                        let event: Value = serde_json::from_str(&text)?;
                        let message = event["message"].as_str().unwrap_or_default();
                        match event["ev"].as_str() {
                            Some("started") => {
                                self.process = event["process"].as_u64();
                                self.following = true;
                                if self.options.detach {
                                    println!("{}", started_line(&event));
                                    return Ok(Ended::Detached);
                                }
                            }
                            Some("exit") => {
                                let (code, signal) = (event["code"].as_i64().unwrap_or(0), event["signal"].as_i64().unwrap_or(0));
                                // Killed by a signal: 128 + n, as a shell reports it.
                                return Ok(Ended::Exit(if signal > 0 { 128 + signal as i32 } else { code as i32 }));
                            }
                            Some("end") => return Ok(Ended::Detached),
                            Some("done") if event["id"] == CHECK => return Ok(Ended::Detached),
                            Some("stdin_refused") if self.attached && event["code"] == "stdin_closed" => {
                                bail!("{}", takes_no_input(&json!(self.process)))
                            }
                            Some("stdin_refused") if self.attached => bail!("{message}"),
                            Some("stdin_refused") => {
                                eprintln!("warning: {message}");
                                self.stdin = None;
                            }
                            Some("error") => bail!("{}", if message.is_empty() { "could not start the process" } else { message }),
                            _ => {}
                        }
                    }
                    Some(Ok(Message::Close(_))) | Some(Err(_)) | None => return Ok(Ended::Dropped),
                    Some(Ok(_)) => {}
                },
                chunk = input => match chunk {
                    Some(chunk) if !chunk.is_empty() => {
                        let mut frame = STREAM.to_be_bytes().to_vec();
                        frame.extend_from_slice(&chunk);
                        if socket.send(Message::binary(frame)).await.is_err() {
                            return Ok(Ended::Dropped);
                        }
                    }
                    // At end of input, `exec -i` closes the process's stdin. `attach -i`
                    // leaves it open and detaches once the node confirms delivery.
                    _ if self.attached => {
                        self.stdin = None;
                        let check = json!({ "op": "stdin", "id": CHECK, "process": self.process, "data": "" });
                        if socket.send(Message::text(check.to_string())).await.is_err() {
                            return Ok(Ended::Dropped);
                        }
                    }
                    _ => {
                        self.stdin = None;
                        let _ = socket.send(Message::text(json!({ "op": "close_stdin", "id": STREAM }).to_string())).await;
                    }
                },
                () = interrupt() => {
                    if !self.options.forward_signals {
                        self.detached();
                        return Ok(Ended::Detached);
                    }
                    let _ = socket.send(signal_message(2)).await;
                }
                () = terminate() => {
                    if !self.options.forward_signals {
                        return Ok(Ended::Detached);
                    }
                    let _ = socket.send(signal_message(15)).await;
                }
            }
        }
    }

    fn detached(&self) {
        if let Some(process) = self.process {
            eprintln!("\ndetached: process {process} is still running");
        }
    }
}

/// A connection for processes to the sandbox's node, which wakes the sandbox
/// if it is asleep. With `no_wake`, an asleep sandbox is an error here.
pub async fn connect(api: &Api, name: &str, no_wake: bool) -> anyhow::Result<Socket> {
    let sandbox = api.sandbox(name).await?;
    match sandbox["state"].as_str() {
        Some("asleep") if no_wake => {
            bail!("sandbox {name} is asleep: leave out --no-wake to wake it")
        }
        Some("running" | "asleep") => {}
        Some("stopped") => bail!("sandbox {name} is stopped: start it with `isles start {name}`"),
        Some(state) => bail!("{name} is {state}; it must be running"),
        None => {}
    }
    Node::from_sandbox(&sandbox)?.exec_socket().await
}

pub async fn run(api: &Api, name: &str, start: Start, options: Options) -> anyhow::Result<i32> {
    let (attached, follow, tail) = match &start {
        Start::Attach { follow, tail, .. } => (true, *follow, *tail),
        Start::Spawn { .. } => (false, true, None),
    };
    let mut session = Session {
        process: None,
        following: false,
        last_seq: None,
        stdin: options.stdin.then(read_stdin),
        options,
        attached,
        follow,
    };
    let mut socket = connect(api, name, session.options.no_wake).await?;
    socket
        .send(Message::text(start.message()?.to_string()))
        .await?;

    loop {
        match session.follow(&mut socket).await? {
            Ended::Exit(code) => return Ok(code),
            Ended::Detached => return Ok(0),
            Ended::Dropped => session.following = false,
        }
        let Some(process) = session.process else {
            bail!("the connection dropped before the process started")
        };
        let mut tries = 0;
        socket = loop {
            tokio::time::sleep(Duration::from_millis(200 << tries)).await;
            // Fetch the sandbox again each try: the node token may have expired.
            let reconnected = async {
                Node::from_sandbox(&api.sandbox(name).await?)?
                    .exec_socket()
                    .await
            };
            match reconnected.await {
                Ok(socket) => break socket,
                Err(e) if tries + 1 >= RECONNECT_TRIES => {
                    return Err(e.context("lost the connection to the sandbox"));
                }
                Err(_) => tries += 1,
            }
        };
        let resume = Start::Attach {
            process,
            from_seq: session.last_seq.map_or(0, |seq| seq + 1),
            tail: tail.filter(|_| session.last_seq.is_none()),
            follow: session.follow,
        };
        socket
            .send(Message::text(resume.message()?.to_string()))
            .await?;
    }
}
