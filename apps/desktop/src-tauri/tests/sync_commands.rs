//! Sync commands on temp data folders, without a relay: what the page sends
//! and gets. The syncing itself is tested in dandipost-core (`sync_e2e.rs`).

use dandipost_core::{Dandipost, Workspaces};
use dandipost_desktop_lib::sync_commands::{
    ops, SyncDeviceArgs, SyncJoinArgs, SyncNameArgs, SyncStatusView, SyncTokenArgs, SyncVersionArgs,
};
use serde_json::{from_value, json, to_value};

fn dandipost(dir: &std::path::Path) -> Dandipost {
    std::env::set_var("DANDIPOST_SECRETS", "file");
    Dandipost::open(dir).unwrap()
}

#[tokio::test]
async fn sync_commands_take_the_frontend_json() {
    let root = tempfile::tempdir().unwrap();
    let p = dandipost(root.path());
    let s = to_value(ops::status(&p).await.unwrap()).unwrap();
    assert_eq!(s["enabled"], false);
    assert_eq!(s["devices"], json!([]));
    assert_eq!(
        (&s["waiting"], &s["problemCoded"]),
        (&json!(0), &json!(null))
    );

    let name: SyncNameArgs = from_value(json!({ "name": "Work" })).unwrap();
    let e = ops::turn_on(&p, name).await.unwrap_err();
    assert!(e.coded.is_some(), "the app can translate it: {e}");
    let e = ops::pairing_code(&p).await.unwrap_err();
    assert_eq!(e.coded.unwrap().code, "sync_is_off");
    let lost: SyncDeviceArgs = from_value(json!({ "deviceId": "x" })).unwrap();
    assert!(ops::remove_lost(&p, lost).await.is_err());
    let token: SyncTokenArgs = from_value(json!({ "token": "x" })).unwrap();
    let e = ops::set_cloudflare_token(&p, token).await.unwrap_err();
    assert_eq!(e.coded.unwrap().code, "sync_is_off");
    let v: SyncVersionArgs = from_value(json!({ "seq": 3 })).unwrap();
    assert_eq!(v.seq, 3);
}

#[tokio::test]
async fn something_else_than_a_pairing_code_changes_nothing() {
    std::env::set_var("DANDIPOST_SECRETS", "file");
    let root = tempfile::tempdir().unwrap();
    let ws = Workspaces::at(root.path());
    for code in ["", "hello", "dandipost-sync-1:abc"] {
        let a: SyncJoinArgs = from_value(json!({ "code": code, "name": "" })).unwrap();
        let e = ops::join(&ws, a).await.unwrap_err();
        assert!(e.coded.is_some(), "{code}: {e}");
    }
    assert_eq!(ws.list().unwrap().len(), 1);
}

#[test]
fn a_problem_is_translated_and_tells_a_removed_computer_apart() {
    let problem = dandipost_core::messages::Msg::SyncRemoved.to_string();
    let v = SyncStatusView {
        problem_coded: dandipost_core::messages::recognise(&problem),
        status: dandipost_core::sync::SyncStatus {
            enabled: true,
            problem: Some(problem),
            ..Default::default()
        },
    };
    let v = to_value(v).unwrap();
    assert_eq!(v["problemCoded"]["code"], "sync_removed");
    assert_eq!(v["enabled"], true);
}
