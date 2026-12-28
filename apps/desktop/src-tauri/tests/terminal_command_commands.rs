//! The `dandipost` command's settings with the frontend's JSON shapes, in
//! temporary folders. Unix only (a shell script stands for `dandipost`).
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::sync::Arc;

use dandipost_core::ai_cli::{CliEnv, SystemRunner};
use dandipost_desktop_lib::terminal_command_commands::ops;
use serde_json::json;

#[tokio::test]
async fn command_settings_speak_the_frontends_json() {
    std::env::set_var("DANDIPOST_SECRETS", "file");
    let dir = tempfile::tempdir().unwrap();
    let at = |rel: &str| dir.path().canonicalize().unwrap().join(rel);
    let bin = at("home/.local/bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::write(at("dandipost"), "#!/bin/sh\necho dandipost 0.1.0\n").unwrap();
    std::fs::set_permissions(at("dandipost"), std::fs::Permissions::from_mode(0o755)).unwrap();
    let dandipost = dandipost_core::Dandipost::open(dir.path().join("data")).unwrap();
    let path = bin.to_string_lossy().into_owned();
    let runner = Arc::new(SystemRunner);
    dandipost.set_cli_env(CliEnv::new(runner, at("home"), path, vec![]));
    let exe = at("Dandipost");

    let s = serde_json::to_value(ops::status(&dandipost, &exe).await.unwrap()).unwrap();
    assert_eq!(
        s,
        json!({
            "program": at("dandipost"),
            "noCommand": null,
            "state": { "state": "notAdded" },
            "place": "~/.local/bin",
            "needsPassword": false,
            "removable": false,
            "byHand": format!("ln -s {} {}", at("dandipost").display(), bin.join("dandipost").display()),
        })
    );
    let a = serde_json::from_value(json!({})).unwrap();
    let s = serde_json::to_value(ops::add(&dandipost, &exe, a).await.unwrap()).unwrap();
    assert_eq!(
        s["state"],
        json!({ "state": "added", "path": bin.join("dandipost") })
    );
    let s = serde_json::to_value(ops::remove(&dandipost, &exe).await.unwrap()).unwrap();
    assert_eq!(s["state"]["state"], "notAdded");

    std::fs::write(bin.join("dandipost"), "mail").unwrap();
    let s = serde_json::to_value(ops::status(&dandipost, &exe).await.unwrap()).unwrap();
    assert_eq!(s["state"]["kept"], "dandipost-old");
    let a = serde_json::from_value(json!({ "replace": false })).unwrap();
    let e = ops::add(&dandipost, &exe, a).await.unwrap_err();
    let e = serde_json::to_value(e).unwrap();
    assert!(e.to_string().contains("command_not_ours"), "{e}");
}
