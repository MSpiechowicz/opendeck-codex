//! Exercise the real plugin with a fake Codex CLI and OpenDeck socket.
use std::os::unix::fs::PermissionsExt;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio_tungstenite::{WebSocketStream, accept_async, tungstenite::Message};

type Ws = WebSocketStream<tokio::net::TcpStream>;

const PREFIX: &str = "io.github.mspiechowicz.codex";

async fn recv(ws: &mut Ws) -> Value {
    loop {
        let msg = tokio::time::timeout(Duration::from_secs(5), ws.next())
            .await
            .expect("plugin went quiet")
            .unwrap()
            .unwrap();
        if let Message::Text(t) = msg {
            return serde_json::from_str(&t).unwrap();
        }
    }
}

async fn expect(ws: &mut Ws, event: &str, ctx: &str) -> Value {
    loop {
        let m = recv(ws).await;
        if m["event"] == event && m["context"] == ctx {
            return m;
        }
    }
}

async fn send(ws: &mut Ws, v: Value) {
    ws.send(Message::Text(v.to_string().into())).await.unwrap();
}

fn ev(event: &str, kind: &str, ctx: &str, settings: Value) -> Value {
    json!({ "event": event, "action": format!("{PREFIX}.{kind}"), "context": ctx, "device": "dev",
		"payload": { "settings": settings, "controller": "Keypad", "state": 0, "isInMultiAction": false } })
}

fn svg(img: &Value) -> String {
    let b64 = img["payload"]["image"]
        .as_str()
        .unwrap()
        .strip_prefix("data:image/svg+xml;base64,")
        .unwrap();
    let val = |c: u8| match c {
        b'A'..=b'Z' => c - b'A',
        b'a'..=b'z' => c - b'a' + 26,
        b'0'..=b'9' => c - b'0' + 52,
        b'+' => 62,
        _ => 63,
    } as u32;
    let mut out = Vec::new();
    for chunk in b64.as_bytes().chunks(4) {
        let pad = chunk.iter().filter(|&&c| c == b'=').count();
        let n = chunk
            .iter()
            .filter(|&&c| c != b'=')
            .fold(0u32, |n, &c| n << 6 | val(c))
            << (6 * pad);
        out.extend_from_slice(&[(n >> 16) as u8, (n >> 8) as u8, n as u8][..3 - pad]);
    }
    String::from_utf8(out).unwrap()
}

async fn expect_image(ws: &mut Ws, ctx: &str, texts: &[&str]) {
    for _ in 0..60 {
        let s = svg(&expect(ws, "setImage", ctx).await);
        if texts.iter().all(|t| s.contains(t)) {
            return;
        }
    }
    panic!("{ctx} never showed {texts:?}");
}

#[tokio::test]
async fn talks_openaction() {
    let tmp = std::env::temp_dir().join(format!("codex-usage-test-{}", std::process::id()));
    std::fs::create_dir_all(&tmp).unwrap();
    let cli = tmp.join("codex");
    std::fs::write(
        &cli,
        r#"#!/usr/bin/env python3
import json,sys,os
assert sys.argv[1:] == ["app-server"]
assert json.loads(input())["method"] == "initialize"
print('{"id":0,"result":{}}',flush=True)
assert json.loads(input())["method"] == "initialized"
assert json.loads(input())["method"] == "account/rateLimits/read"
print('{"method":"notification"}')
print(open(os.environ["REPLY"]).read())
"#,
    )
    .unwrap();
    std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o700)).unwrap();
    let reply = tmp.join("reply");
    let usage = |percent: f64| {
        json!({"id":1,"result":{"rateLimits":{"planType":"plus","primary":{"windowDurationMins":300,"usedPercent":percent},"secondary":{"windowDurationMins":10080,"usedPercent":36}}}}).to_string()
    };
    std::fs::write(&reply, usage(22.7)).unwrap();

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port().to_string();
    let info = json!({ "application": { "platform": "linux", "version": "test" }, "plugin": { "uuid": "x", "version": "0" }, "devices": [] });
    let mut child = tokio::process::Command::new(env!("CARGO_BIN_EXE_codex-usage"))
        .args([
            "-port",
            &port,
            "-pluginUUID",
            PREFIX,
            "-registerEvent",
            "registerPlugin",
            "-info",
        ])
        .arg(info.to_string())
        .env("CODEX_BIN", cli)
        .env("REPLY", &reply)
        .env("CODEX_USAGE_MIN_GAP_SECS", "0")
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let (stream, _) = tokio::time::timeout(Duration::from_secs(5), listener.accept())
        .await
        .unwrap()
        .unwrap();
    let mut ws = accept_async(stream).await.unwrap();
    assert_eq!(recv(&mut ws).await["event"], "registerPlugin");

    send(&mut ws, ev("willAppear", "session", "s", json!({}))).await;
    assert_eq!(
        expect(&mut ws, "setTitle", "s").await["payload"]["title"],
        ""
    );
    expect_image(&mut ws, "s", &[">23%<", ">5-HOUR<"]).await;
    send(
        &mut ws,
        ev("willAppear", "weekly", "w", json!({ "show": "left" })),
    )
    .await;
    expect_image(&mut ws, "w", &[">64%<", ">WEEKLY LEFT<"]).await;
    send(&mut ws, json!({"event":"sendToPlugin","action":format!("{PREFIX}.session"),"context":"s","payload":{"type":"settings","settings":{"color":"#63d5ff"}}})).await;
    assert_eq!(
        expect(&mut ws, "setSettings", "s").await["payload"]["color"],
        "#63d5ff"
    );
    expect_image(&mut ws, "s", &["#63d5ff"]).await;
    std::fs::write(&reply, usage(95.)).unwrap();
    send(&mut ws, ev("keyDown", "session", "s", Value::Null)).await;
    expect_image(&mut ws, "s", &[">95%<", "#ff5252"]).await;
    send(&mut ws, json!({ "event": "sendToPlugin", "action": format!("{PREFIX}.session"), "context": "s", "payload": { "type": "status" } })).await;
    let status = expect(&mut ws, "sendToPropertyInspector", "s").await["payload"].clone();
    assert_eq!(status["plan"], "plus");
    assert_eq!(status["session"]["percent"], 95.);

    // Used / left on every key.
    send(&mut ws, json!({ "event": "sendToPlugin", "action": format!("{PREFIX}.session"), "context": "s", "payload": { "type": "showAll", "color":"#63d5ff", "show": "left" } })).await;
    let mut saved = std::collections::BTreeSet::new();
    while saved.len() < 2 {
        let m = recv(&mut ws).await;
        if m["event"] == "setSettings" {
            assert_eq!(m["payload"]["show"], "left");
            assert_eq!(m["payload"]["color"], "#63d5ff");
            saved.insert(m["context"].as_str().unwrap().to_string());
        }
    }

    drop(ws);
    let status = tokio::time::timeout(Duration::from_secs(3), child.wait())
        .await
        .expect("plugin did not exit")
        .unwrap();
    assert!(status.success());
    let _ = std::fs::remove_dir_all(&tmp);
}
