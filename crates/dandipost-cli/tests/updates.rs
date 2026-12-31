//! `dandipost updates automatic`. `check` asks GitHub: its answer is tested in
//! `dandipost_core::updates`.

use std::path::Path;
use std::process::Command;

use serde_json::{Value, json};

fn updates(dir: &Path, args: &[&str]) -> Value {
    let out = Command::new(env!("CARGO_BIN_EXE_dandipost"))
        .args([&["--json", "updates"], args].concat())
        .env("DANDIPOST_DATA_DIR", dir)
        .output()
        .unwrap();
    assert!(out.status.success(), "{args:?}: {out:?}");
    serde_json::from_slice(&out.stdout).unwrap()
}

#[test]
fn automatic_updates_turn_off_and_on() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(
        updates(dir.path(), &["automatic"]),
        json!({"automatic": true})
    );
    updates(dir.path(), &["automatic", "off"]);
    assert_eq!(
        updates(dir.path(), &["automatic"]),
        json!({"automatic": false})
    );
    updates(dir.path(), &["automatic", "on"]);
    assert_eq!(
        updates(dir.path(), &["automatic"]),
        json!({"automatic": true})
    );
}
