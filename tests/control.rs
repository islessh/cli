use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    process::Command,
    thread,
    time::{Duration, Instant},
};

fn vm(name: &str) -> Value {
    json!({"name":name,"id":name,"host":format!("{name}.test"),"size":1,"state":"running","archived":false,"health":"healthy"})
}
fn run(args: &[&str], calls: Vec<(&'static str, Option<Value>, Value)>) -> String {
    let socket = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", socket.local_addr().unwrap());
    socket.set_nonblocking(true).unwrap();
    let server = thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(8);
        for (route, body, reply) in calls {
            let mut client = loop {
                if let Ok((s, _)) = socket.accept() {
                    s.set_nonblocking(false).unwrap();
                    break BufReader::new(s);
                }
                assert!(Instant::now() < deadline, "missing {route}");
                thread::sleep(Duration::from_millis(5));
            };
            client
                .get_ref()
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut head = String::new();
            while !head.ends_with("\r\n\r\n") {
                assert!(client.read_line(&mut head).unwrap() > 0);
            }
            assert_eq!(head.lines().next().unwrap(), format!("{route} HTTP/1.1"));
            assert!(
                head.to_lowercase()
                    .contains("authorization: bearer local-test")
            );
            if let Some(expected) = body {
                let len = head
                    .lines()
                    .find_map(|s| {
                        s.to_lowercase()
                            .strip_prefix("content-length: ")?
                            .parse()
                            .ok()
                    })
                    .unwrap();
                let mut buf = vec![0; len];
                client.read_exact(&mut buf).unwrap();
                assert_eq!(serde_json::from_slice::<Value>(&buf).unwrap(), expected);
            }
            let text = reply.to_string();
            write!(client.get_mut(),"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\nContent-Type: application/json\r\n\r\n{text}",text.len()).unwrap()
        }
    });
    let out = Command::new(env!("CARGO_BIN_EXE_isles"))
        .env("ISLES_API_URL", url)
        .env("ISLES_API_KEY", "local-test")
        .env("NO_PROXY", "127.0.0.1")
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    server.join().unwrap();
    String::from_utf8(out.stdout).unwrap()
}
#[test]
fn resize_only_restarts_when_requested() {
    for restart in [false, true] {
        let mut args = vec!["resize", "web", "8"];
        let mut updated = vm("web");
        updated["size"] = json!(8);
        if restart {
            args.push("--restart");
        } else {
            updated["state"] = json!("stopped");
        }
        run(
            &args,
            vec![(
                "PATCH /v1/sandboxes/web",
                Some(json!({"size":8,"restart":restart})),
                updated,
            )],
        );
    }
}

#[test]
fn resize_rejects_unknown_sizes_before_connecting() {
    let out = Command::new(env!("CARGO_BIN_EXE_isles"))
        .args(["resize", "web", "16"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("1, 2, 4 or 8"));
}

#[test]
fn listing_keeps_all_three_dimensions() {
    let mut down = vm("beta");
    down["health"] = json!("unreachable");
    down["operation"] = json!("move");
    let out = run(
        &["ls"],
        vec![
            (
                "GET /v1/sandboxes?limit=200",
                None,
                json!({"sandboxes":[vm("alpha")],"next":"alpha"}),
            ),
            (
                "GET /v1/sandboxes?limit=200&after=alpha",
                None,
                json!({"sandboxes":[down]}),
            ),
        ],
    );
    assert!(
        out.contains("alpha")
            && out.contains("beta")
            && out.contains("unreachable")
            && out.contains("move")
    );
}
#[test]
fn listing_explains_current_and_older_network_holds() {
    let held = |name, reason| {
        let mut sandbox = vm(name);
        sandbox["abuse_hold"] = json!({"reason":reason});
        sandbox
    };
    let out = run(
        &["ls"],
        vec![(
            "GET /v1/sandboxes?limit=200",
            None,
            json!({"sandboxes":[
                held("fleet", "service_fanout"),
                held("old", "scanning"),
                held("other", "future_reason")
            ]}),
        )],
    );
    assert!(
        out.contains("fleet.test  [network paused (same login or database port on many hosts)]")
    );
    assert!(out.contains("old.test  [network paused (many network destinations)]"));
    assert!(out.contains("other.test  [network paused]"));
}

#[test]
fn named_forks_send_only_names() {
    let out = run(
        &["fork", "web", "copy"],
        vec![(
            "POST /v1/sandboxes/web/fork",
            Some(json!({"names":["copy"]})),
            json!({"sandboxes":[vm("copy")]}),
        )],
    );
    assert_eq!(out.trim(), "copy");
}
#[test]
fn start_waits_for_restore() {
    let mut pending = vm("web");
    pending["state"] = json!("stopped");
    pending["operation"] = json!("restore");
    run(
        &["start", "web"],
        vec![
            ("POST /v1/sandboxes/web/start", None, pending),
            ("GET /v1/sandboxes/web", None, vm("web")),
        ],
    );
}

#[test]
fn agents_run_per_environment() {
    let staging = ["--environment", "staging"];
    let put = "PUT /v1/environments/staging/agents/codex";
    let list = json!({"agents":[{"name":"codex","connection":"chatgpt","model":null,"ready":true,"accepts":[]}]});
    let out = run(
        &[&["agent", "ls"][..], &staging].concat(),
        vec![("GET /v1/environments/staging/agents", None, list)],
    );
    assert!(out.contains("chatgpt"));
    run(
        &[&["agent", "use", "codex", "chatgpt"][..], &staging].concat(),
        vec![(put, Some(json!({"connection":"chatgpt"})), json!({}))],
    );
    run(
        &[&["agent", "model", "codex", "-"][..], &staging].concat(),
        vec![(put, Some(json!({"model":null})), json!({}))],
    );
    run(
        &[&["agent", "clear", "codex"][..], &staging].concat(),
        vec![(
            "DELETE /v1/environments/staging/agents/codex",
            None,
            json!({}),
        )],
    );
    for args in [&[][..], &["--environment", "default"]] {
        run(
            &[&["agent", "use", "codex", "chatgpt"][..], args].concat(),
            vec![(
                "PUT /v1/agents/codex",
                Some(json!({"connection":"chatgpt"})),
                json!({}),
            )],
        );
    }
}
