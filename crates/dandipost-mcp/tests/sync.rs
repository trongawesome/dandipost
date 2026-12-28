//! The sync tools over stdio: the server on one computer, Dandipost's core on
//! the other, through the real relay Worker under Node. Skipped, with a
//! note, when Node 18 or later is not installed.

#[allow(dead_code)]
#[path = "../../dandipost-core/tests/common/worker.rs"]
mod worker;

use std::path::Path;
use std::process::Stdio;
use std::sync::Arc;

use base64::Engine;
use dandipost_core::clock::SystemClock;
use dandipost_core::sync::SyncKey;
use dandipost_core::{
    Dandipost, DandipostOptions, FileSecretStore, NewPost, PostPatch, ProviderRegistry,
    SchedulerConfig, providers::mock::MockProvider,
};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use worker::{Worker, WorkerBucket, node_ok, start};

struct Client {
    _child: Child,
    stdin: ChildStdin,
    lines: Lines<BufReader<ChildStdout>>,
    id: i64,
}

impl Client {
    async fn start(dir: &Path) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_dandipost-mcp"))
            .env("DANDIPOST_DATA_DIR", dir)
            .env("DANDIPOST_ENABLE_MOCK", "1")
            .env("DANDIPOST_SECRETS", "file")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let mut c = Self {
            stdin: child.stdin.take().unwrap(),
            lines: BufReader::new(child.stdout.take().unwrap()).lines(),
            _child: child,
            id: 0,
        };
        let hello = json!({
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": { "name": "sync-test", "version": "0" }
        });
        c.request("initialize", hello).await;
        c.send(json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }))
            .await;
        c
    }

    async fn send(&mut self, msg: Value) {
        let line = format!("{msg}\n");
        self.stdin.write_all(line.as_bytes()).await.unwrap();
    }

    async fn request(&mut self, method: &str, params: Value) -> Value {
        self.id += 1;
        let id = self.id;
        self.send(json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }))
            .await;
        loop {
            let line = self.lines.next_line().await.unwrap().expect("an answer");
            let msg: Value = serde_json::from_str(&line).unwrap();
            if msg["id"] == json!(id) {
                assert!(msg.get("error").is_none(), "{method}: {msg}");
                return msg["result"].clone();
            }
        }
    }

    /// Whether it failed, its text, and its structured part.
    async fn tool(&mut self, name: &str, args: Value) -> (bool, String, Value) {
        let r = self
            .request("tools/call", json!({ "name": name, "arguments": args }))
            .await;
        let text = r["content"][0]["text"].as_str().unwrap_or_default();
        (
            r["isError"] == json!(true),
            text.into(),
            r["structuredContent"].clone(),
        )
    }

    async fn call(&mut self, name: &str, args: Value) -> Value {
        let (failed, text, _) = self.tool(name, args).await;
        assert!(!failed, "{name}: {text}");
        serde_json::from_str(&text).unwrap()
    }

    /// Refused first, then done with the token.
    async fn confirmed(&mut self, name: &str, mut args: Value) -> String {
        let (failed, why, extra) = self.tool(name, args.clone()).await;
        assert!(failed && why.contains("Nothing was done"), "{why}");
        args["confirmationToken"] = extra["confirmationToken"].clone();
        self.call(name, args).await;
        why
    }
}

fn open(dir: &Path) -> Dandipost {
    let mut registry = ProviderRegistry::new();
    registry.register(Arc::new(MockProvider::new()));
    let secrets = Box::new(FileSecretStore::new(dir.join("secrets.json")));
    Dandipost::open_with(
        dir,
        DandipostOptions {
            clock: Arc::new(SystemClock),
            secrets,
            registry,
            config: SchedulerConfig::default(),
        },
    )
    .unwrap()
}

async fn attach(p: &Dandipost, w: &Worker, key: &SyncKey, name: &str, first: bool) {
    let b64 = |b: u8| base64::engine::general_purpose::STANDARD.encode([b; 32]);
    p.relay_attach(&w.url, &b64(3), &b64(4)).await.unwrap();
    p.set_media_host(Some(Arc::new(WorkerBucket { url: w.url.clone() })));
    p.sync_attach("0123456789ab", key, name, first)
        .await
        .unwrap();
}

async fn edit(p: &Dandipost, id: &str, text: &str) {
    let patch = PostPatch {
        content: Some(text.into()),
        ..Default::default()
    };
    p.update_post(id, patch).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn without_sync_the_status_says_who_turns_it_on() {
    let dir = tempfile::tempdir().unwrap();
    let mut c = Client::start(dir.path()).await;
    let s = c.call("sync_status", json!({})).await;
    assert_eq!(s["status"]["enabled"], false);
    let note = s["note"].as_str().unwrap();
    assert!(note.contains("Settings → Sync"), "{note}");
    assert!(note.contains("Never ask the user to paste"), "{note}");
    // The pairing code opens the whole workspace: no tool gives or takes it.
    let tools = c.request("tools/list", json!({})).await.to_string();
    assert!(!tools.contains("pairingCode"), "{tools}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_replaced_version_is_listed_and_put_back() {
    if !node_ok() {
        eprintln!("note: Node 18 or later is not installed; this sync test is skipped");
        return;
    }
    let b64 = |b: u8| base64::engine::general_purpose::STANDARD.encode([b; 32]);
    let w = start(&b64(3), &b64(4));
    let key = SyncKey::generate();
    let (a, b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (work, home) = (open(a.path()), open(b.path()));
    let mut fields = serde_json::Map::new();
    fields.insert("name".into(), json!("Shop"));
    let ch = work.add_channel("mock", fields).await.unwrap().id;
    let draft = NewPost {
        channel_ids: vec![ch],
        content: "hello".into(),
        ..Default::default()
    };
    let id = work.create_post(draft).await.unwrap().remove(0).id;
    attach(&work, &w, &key, "Work", true).await;
    work.sync_now().await.unwrap();
    attach(&home, &w, &key, "Home", false).await;
    home.sync_now().await.unwrap();
    edit(&work, &id, "from work").await;
    // Two edits in the same millisecond have no later one.
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    edit(&home, &id, "from home, later").await;
    home.sync_now().await.unwrap();

    let mut c = Client::start(a.path()).await;
    let s = c.call("sync_now", json!({})).await;
    assert_eq!(s["deviceName"], "Work");
    assert_eq!(s["devices"].as_array().unwrap().len(), 2, "{s}");
    let content = async |c: &mut Client| c.call("get_post", json!({ "id": id })).await.to_string();
    assert!(content(&mut c).await.contains("from home, later"));

    let kept = c.call("list_replaced_versions", json!({})).await;
    let v = &kept["versions"][0];
    assert_eq!(
        (&v["text"], &v["deviceName"]),
        (&json!("from work"), &json!("Home"))
    );
    let why = c
        .confirmed("restore_replaced_version", json!({ "number": v["seq"] }))
        .await;
    assert!(why.contains("from work"), "{why}");
    assert!(content(&mut c).await.contains("from work"));
    let (failed, text, _) = c
        .tool("restore_replaced_version", json!({ "number": 9999 }))
        .await;
    assert!(failed && !text.contains("confirmationToken"), "{text}");

    // Forgetting the relay says what it means for the other computers.
    let (failed, why, _) = c.tool("relay_forget", json!({})).await;
    assert!(failed && why.contains("Nothing was done"), "{why}");
    assert!(
        why.contains("Home") && why.contains("both send every post"),
        "{why}"
    );
}
