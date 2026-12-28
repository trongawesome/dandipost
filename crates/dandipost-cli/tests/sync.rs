//! `dandipost sync`: one workspace on two computers (two data folders) through
//! the real relay Worker under Node, with the file secret store. The rules
//! are tested in the core (`tests/sync_e2e.rs`). Skipped, with a note, when
//! Node 18 or later is not installed.

#[allow(dead_code)]
#[path = "../../dandipost-core/tests/common/worker.rs"]
mod worker;

use std::io::Write as _;
use std::path::Path;
use std::process::{Command, Stdio};

use base64::Engine;
use dandipost_core::secrets::{FileSecretStore, SecretStore};
use serde_json::{Value, json};
use worker::{Worker, node_ok, start};

fn run(root: &Path, args: &[&str], input: &str) -> (bool, String) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_dandipost"))
        .args(args)
        .env("DANDIPOST_DATA_DIR", root)
        .env("DANDIPOST_ENABLE_MOCK", "1")
        .env("DANDIPOST_SECRETS", "file")
        .env("DANDIPOST_BUCKET_SECRET_ACCESS_KEY", "bucket-secret")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // A command that reads no input may have ended already.
    let _ = child.stdin.take().unwrap().write_all(input.as_bytes());
    let out = child.wait_with_output().unwrap();
    // With --json, only what is printed for programs.
    let text = match args[0] {
        "--json" if out.status.success() => out.stdout,
        _ => [out.stdout, out.stderr].concat(),
    };
    (
        out.status.success(),
        String::from_utf8_lossy(&text).into_owned(),
    )
}

fn dandipost(root: &Path, args: &[&str]) -> Value {
    dandipost_in(root, args, "")
}

fn dandipost_in(root: &Path, args: &[&str], input: &str) -> Value {
    let (ok, text) = run(root, &[&["--json"], args].concat(), input);
    assert!(ok, "dandipost {args:?} failed: {text}");
    serde_json::from_str(&text).unwrap_or_else(|_| panic!("dandipost {args:?}: {text}"))
}

fn says(root: &Path, args: &[&str]) -> String {
    let (ok, text) = run(root, args, "");
    assert!(ok, "dandipost {args:?} failed: {text}");
    text
}

fn fails(root: &Path, args: &[&str], input: &str) -> String {
    let (ok, text) = run(root, args, input);
    assert!(!ok, "dandipost {args:?} should fail: {text}");
    text
}

/// A data folder whose relay and bucket are the Worker's, as after
/// `dandipost relay setup` and `dandipost bucket set`.
fn with_relay(root: &Path, w: &Worker, keys: (&str, &str)) {
    dandipost(
        root,
        &[
            "bucket",
            "set",
            "--endpoint",
            &w.url,
            "--region",
            "auto",
            "--bucket",
            "__bucket",
            "--access-key-id",
            "key",
        ],
    );
    let Value::Object(relay) = json!({"url": w.url, "authKey": keys.0, "dataKey": keys.1}) else {
        unreachable!()
    };
    FileSecretStore::new(root.join("secrets.json"))
        .set("relay", &relay)
        .unwrap();
    let c = dandipost_core::db::open(&root.join("dandipost.db")).unwrap();
    let deployed = json!({"version": 9, "bucket": "__bucket"}).to_string();
    dandipost_core::db::set_setting(&c, "relay.deployed", &deployed).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_workspace_on_two_computers() {
    if !node_ok() {
        eprintln!("note: Node 18 or later is not installed; this sync test is skipped");
        return;
    }
    let b64 = |b: u8| base64::engine::general_purpose::STANDARD.encode([b; 32]);
    let (auth, data) = (b64(3), b64(4));
    let w = start(&auth, &data);
    let (a, b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (a, b) = (a.path(), b.path());
    with_relay(a, &w, (&auth, &data));
    let ch = dandipost(a, &["channels", "add", "mock", "--field", "name=Shop"]);
    let ch = ch["id"].as_str().unwrap();
    let made = dandipost(a, &["post", "create", "--channel", ch, "--text", "hello"]);
    let post = made[0]["id"].as_str().unwrap();

    // Off, and what it takes.
    assert!(says(a, &["sync", "status"]).contains("dandipost sync on"));
    assert!(
        fails(a, &["sync", "code"], "")
            .to_lowercase()
            .contains("sync")
    );

    // On. The code is only printed when it is asked for.
    let on = says(a, &["sync", "on", "--name", "Work"]);
    assert!(on.contains("dandipost sync code"), "{on}");
    assert!(!on.contains("dandipost-sync-"), "{on}");
    let code = dandipost(a, &["sync", "code"])["code"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(code.starts_with("dandipost-sync-"));

    // The other computer takes it from stdin, not from a flag.
    assert!(fails(b, &["sync", "join"], "").contains("--code-from-stdin"));
    assert!(!fails(b, &["sync", "join", "--code-from-stdin"], "nonsense").is_empty());
    assert_eq!(
        dandipost(b, &["workspaces", "list"])
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let joined = dandipost_in(
        b,
        &["sync", "join", "--code-from-stdin", "--name", "Home"],
        &code,
    );
    let ws = joined["name"].as_str().unwrap().to_string();
    let home = |args: &[&str]| dandipost(b, &[&["--workspace", &ws], args].concat());
    assert_eq!(home(&["post", "show", post])["content"], "hello");

    // A picture that was only added here is fetched there when asked for.
    let png =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/desktop/src-tauri/icons/32x32.png");
    let mug = dandipost(a, &["media", "add", png.to_str().unwrap()]);
    let mug = mug["id"].as_str().unwrap();
    dandipost(a, &["sync", "now"]);
    home(&["sync", "now"]);
    let got = home(&["sync", "fetch", mug]);
    assert!(Path::new(got["path"].as_str().unwrap()).starts_with(b));

    // An edit there, seen here.
    home(&["post", "edit", post, "--text", "hello from home"]);
    assert_eq!(home(&["sync", "now"])["waiting"], 0);
    let s = dandipost(a, &["sync", "now"]);
    assert_eq!(s["deviceName"], "Work");
    assert_eq!(s["devices"].as_array().unwrap().len(), 2);
    assert_eq!(
        dandipost(a, &["post", "show", post])["content"],
        "hello from home"
    );
    let status = says(a, &["sync", "status"]);
    assert!(
        status.contains("Home") && status.contains("Work (this computer)"),
        "{status}"
    );

    // Both changed it: the later one counts, the other can be put back.
    dandipost(a, &["post", "edit", post, "--text", "from work"]);
    home(&["post", "edit", post, "--text", "from home, later"]);
    home(&["sync", "now"]);
    dandipost(a, &["sync", "now"]);
    assert_eq!(
        dandipost(a, &["post", "show", post])["content"],
        "from home, later"
    );
    let kept = dandipost(a, &["sync", "versions"]);
    assert_eq!(kept[0]["text"], "from work");
    let seq = kept[0]["seq"].to_string();
    assert!(says(a, &["sync", "versions"]).contains(&format!("{seq}  ")));
    dandipost(a, &["sync", "restore", &seq]);
    assert_eq!(
        dandipost(a, &["post", "show", post])["content"],
        "from work"
    );
    for v in dandipost(a, &["sync", "versions"]).as_array().unwrap() {
        dandipost(a, &["sync", "discard", &v["seq"].to_string()]);
    }
    assert_eq!(dandipost(a, &["sync", "versions"]), json!([]));

    // Nothing that can't be undone goes without --yes.
    assert!(fails(a, &["sync", "off"], "").contains("Home"));
    let forget = fails(a, &["relay", "forget"], "");
    assert!(
        forget.contains("Home") && forget.contains("both send every post"),
        "{forget}"
    );
    assert!(fails(a, &["sync", "remove", "Home"], "").contains("--yes"));
    assert!(fails(a, &["sync", "remove", "Nobody", "--yes"], "").contains("Home"));
    let args = ["--workspace", &ws, "sync", "leave"];
    assert!(fails(b, &args, "").contains("--yes"));

    // The other computer leaves, and this one can turn it off.
    home(&["sync", "leave", "--yes"]);
    assert_eq!(
        dandipost(b, &["workspaces", "list"])
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let s = dandipost(a, &["sync", "now"]);
    assert_eq!(s["devices"].as_array().unwrap().len(), 1, "{s}");
    dandipost(a, &["sync", "off"]);
    assert_eq!(dandipost(a, &["sync", "status"])["enabled"], false);
    assert_eq!(
        dandipost(a, &["post", "show", post])["content"],
        "from work"
    );
}
