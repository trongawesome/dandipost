//! End to end: Dandipost on several computers with one workspace, synced through
//! the real relay Worker (`relay/worker.js` under Node with fake storage).
//! Skipped, with a note, when Node 18 or later is not installed.

mod common;

use base64::Engine;
use chrono::{DateTime, Duration, Utc};
use common::platform::{OEnv, open_oauth, png};
use common::worker::{
    Worker, WorkerBucket, bucket_keys, bucket_object, control, node_ok, start, stored, worker_time,
};
use common::{Env, env, t0};
use dandipost_core::clock::Clock;
use dandipost_core::sync::{Kind, PairingCode, SyncKey};
use dandipost_core::*;
use serde_json::{Value, json};

macro_rules! need_node {
    () => {
        if !node_ok() {
            eprintln!("note: Node 18 or later is not installed; this sync test is skipped");
            return;
        }
    };
}

const SYNC_ID: &str = "0123456789ab";

fn b64(b: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(b)
}

/// The relay and the keys every computer of the workspace has.
struct Net {
    w: Worker,
    key: SyncKey,
}

impl Net {
    async fn new() -> Self {
        let w = start(&b64(&[3u8; 32]), &b64(&[4u8; 32]));
        worker_time(&w, t0()).await;
        Self {
            w,
            key: SyncKey::generate(),
        }
    }

    async fn reach(&self, e: &Env) {
        e.dandipost
            .relay_attach(&self.w.url, &b64(&[3u8; 32]), &b64(&[4u8; 32]))
            .await
            .unwrap();
        e.dandipost
            .set_media_host(Some(std::sync::Arc::new(WorkerBucket {
                url: self.w.url.clone(),
            })));
    }

    /// The computer whose workspace it was.
    async fn first(&self, name: &str) -> Env {
        let e = env();
        self.turn_on(&e, name).await;
        e
    }

    async fn turn_on(&self, e: &Env, name: &str) {
        self.reach(e).await;
        e.dandipost
            .sync_attach(SYNC_ID, &self.key, name, true)
            .await
            .unwrap();
    }

    /// A computer that joins, with nothing of its own.
    async fn join(&self, name: &str) -> Env {
        self.join_as(env(), name).await
    }

    async fn join_as(&self, e: Env, name: &str) -> Env {
        self.reach(&e).await;
        e.dandipost
            .sync_attach(SYNC_ID, &self.key, name, false)
            .await
            .unwrap();
        sync(&e).await;
        e
    }

    async fn time(&self, all: &[&Env], t: DateTime<Utc>) {
        worker_time(&self.w, t).await;
        for e in all {
            e.clock.set(t);
        }
    }
}

async fn sync(e: &Env) -> dandipost_core::sync::PullReport {
    e.clock.advance(Duration::milliseconds(5));
    e.dandipost.sync_now().await.unwrap()
}

/// A draft on a mock channel.
async fn draft(e: &Env, channel: &str, text: &str) -> Post {
    e.dandipost
        .create_post(NewPost {
            channel_ids: vec![channel.into()],
            content: text.into(),
            mode: PostMode::Draft,
            ..Default::default()
        })
        .await
        .unwrap()
        .remove(0)
}

async fn edit(e: &Env, id: &str, text: &str) {
    e.clock.advance(Duration::milliseconds(5));
    e.dandipost
        .update_post(
            id,
            PostPatch {
                content: Some(text.into()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
}

async fn text(e: &Env, id: &str) -> String {
    e.post(id).await.content
}

#[tokio::test]
async fn an_edit_on_one_computer_appears_on_the_other() {
    need_node!();
    let net = Net::new().await;
    // The workspace was in use before sync was turned on.
    let a = env();
    let ch = a.channel("Shop").await;
    let p = draft(&a, &ch.id, "hello").await;
    net.turn_on(&a, "Work").await;
    sync(&a).await;
    let b = net.join("Home").await;
    assert_eq!(text(&b, &p.id).await, "hello");
    assert_eq!(b.dandipost.channels().await.unwrap()[0].name, ch.name);

    edit(&b, &p.id, "hello from home").await;
    sync(&b).await;
    let seq = a.dandipost.change_seq();
    let r = sync(&a).await;
    assert_eq!(text(&a, &p.id).await, "hello from home");
    assert_eq!((r.applied, r.conflicts.len()), (1, 0));
    assert!(a.dandipost.change_seq() > seq, "the screens look again");

    let s = a.dandipost.sync_status().await.unwrap();
    assert!(s.enabled);
    assert_eq!((s.device_name.as_str(), s.waiting), ("Work", 0));
    let mut names: Vec<(&str, bool)> = s
        .devices
        .iter()
        .map(|d| (d.name.as_str(), d.this_computer))
        .collect();
    names.sort();
    assert_eq!(names, [("Home", false), ("Work", true)]);
    assert!(s.last_pull_at.is_some() && s.problem.is_none());
}

#[tokio::test]
async fn offline_edits_on_both_keep_the_later_and_save_the_earlier() {
    need_node!();
    let net = Net::new().await;
    let a = net.first("Work").await;
    let ch = a.channel("Shop").await;
    let p = draft(&a, &ch.id, "hello").await;
    sync(&a).await;
    let b = net.join("Home").await;

    edit(&a, &p.id, "from work").await;
    b.clock.set(a.clock.now());
    edit(&b, &p.id, "from home, later").await;
    sync(&a).await;
    sync(&b).await;
    let r = sync(&a).await;
    for e in [&a, &b] {
        assert_eq!(text(e, &p.id).await, "from home, later");
    }
    assert_eq!(r.conflicts.len(), 1);
    assert_eq!(r.conflicts[0].device_name, "Home");
    let kept = a
        .dandipost
        .sync_previous_versions(Kind::PostContent, &p.group_id)
        .await
        .unwrap();
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].device_name, "Home");
    assert!(kept[0].body.to_string().contains("from work"));

    // Restoring is a new edit, on both.
    a.clock.advance(Duration::milliseconds(5));
    a.dandipost
        .sync_restore_previous(kept[0].seq)
        .await
        .unwrap();
    sync(&a).await;
    sync(&b).await;
    assert_eq!(text(&b, &p.id).await, "from work");
}

/// Nothing is replaced without being listed, whatever it is.
#[tokio::test]
async fn every_replaced_version_is_listed_and_can_be_let_go() {
    need_node!();
    let net = Net::new().await;
    let a = net.first("Work").await;
    let ch = a.channel("Shop").await;
    let p = draft(&a, &ch.id, "hello").await;
    let template = |id: Option<String>, content: &str| TemplateInput {
        id,
        name: "Market".into(),
        content: content.into(),
    };
    let t = a.dandipost.save_template(template(None, "Friday")).await;
    let t = t.unwrap();
    sync(&a).await;
    let b = net.join("Home").await;
    assert!(a.dandipost.sync_kept_versions().await.unwrap().is_empty());

    for (e, word, slot) in [(&a, "work", 540), (&b, "home", 600)] {
        edit(e, &p.id, &format!("from {word}")).await;
        let input = template(
            Some(t.id.clone()),
            &format!("<p>At <strong>{word}</strong></p>"),
        );
        e.dandipost.save_template(input).await.unwrap();
        let slots = Some(vec![slot]);
        e.dandipost.set_time_slots(&ch.id, slots).await.unwrap();
        b.clock.set(a.clock.now() + Duration::seconds(1));
    }
    for e in [&a, &b, &a] {
        sync(e).await;
    }
    let kept = a.dandipost.sync_kept_versions().await.unwrap();
    let mut seen: Vec<(Kind, &str, &str)> = kept
        .iter()
        .map(|k| (k.kind, k.id.as_str(), k.text.as_str()))
        .collect();
    seen.sort();
    assert_eq!(
        seen,
        [
            (Kind::ChannelOrg, ch.id.as_str(), "Shop"),
            (Kind::Template, t.id.as_str(), "Market: At work"),
            (Kind::PostContent, p.group_id.as_str(), "from work"),
        ]
    );
    assert!(kept.iter().all(|k| k.device_name == "Home"));
    assert!(kept.windows(2).all(|w| w[0].seq > w[1].seq), "last first");

    let changes = a.dandipost.change_seq();
    a.dandipost
        .sync_discard_previous(kept[0].seq)
        .await
        .unwrap();
    assert!(a.dandipost.change_seq() > changes, "the screens look again");
    let left = a.dandipost.sync_kept_versions().await.unwrap();
    assert_eq!(left.len(), 2);
    assert!(left.iter().all(|k| k.seq != kept[0].seq));
    let again = a.dandipost.sync_discard_previous(kept[0].seq).await;
    assert!(again.unwrap_err().to_string().contains("this version"));
    // What counts stays as it is, on both.
    sync(&a).await;
    sync(&b).await;
    for e in [&a, &b] {
        assert_eq!(text(e, &p.id).await, "from home");
    }
}

/// What each kind of version is recognised by in the list.
#[tokio::test]
async fn a_replaced_version_reads_as_what_it_is() {
    let e = env();
    let ch = e.channel("Shop").await;
    let bold = "<p>Open <strong>today</strong></p>";
    let recurring = json!({ "content": "Every Monday" }).to_string();
    let versions = [
        (
            "post_content",
            "p",
            json!({ "rows": [{ "content": bold }] }),
        ),
        (
            "post_content",
            "q",
            json!({ "rows": [{ "content": "2 < 3 > 1" }] }),
        ),
        ("series", "s", json!({ "template": recurring })),
        ("channel_org", &ch.id, json!({ "custom_name": "My shop" })),
        ("channel_org", &ch.id, json!({ "custom_name": null })),
        (
            "feed",
            "f",
            json!({ "title": "News", "url": "https://x.example/f" }),
        ),
        ("reply_rule", "r", json!({ "reply": "Thanks!" })),
        ("setting", "time_zone", json!({ "value": "Asia/Tokyo" })),
        ("a_newer_kind", "n", json!({})),
    ];
    let db = dandipost_core::db::open(&e.dir.path().join("dandipost.db")).unwrap();
    for (kind, id, body) in versions {
        db.execute(
            "INSERT INTO sync_previous (kind, id, stamp, device_name, body, kept_at) \
             VALUES (?1, ?2, '1798368860019-000000-b', 'Home', ?3, '2026-12-27T10:00:00Z')",
            [kind, id, &body.to_string()],
        )
        .unwrap();
    }
    let kept = e.dandipost.sync_kept_versions().await.unwrap();
    let texts: Vec<&str> = kept.iter().rev().map(|k| k.text.as_str()).collect();
    assert_eq!(
        texts,
        [
            "Open today",
            "2 < 3 > 1",
            "Every Monday",
            "My shop",
            "Shop",
            "News: https://x.example/f",
            "Thanks!",
            "time_zone",
        ]
    );
}

#[tokio::test]
async fn a_long_list_comes_whole() {
    need_node!();
    let net = Net::new().await;
    let a = net.first("Work").await;
    for i in 0..430 {
        a.dandipost
            .save_template(TemplateInput {
                id: None,
                name: format!("t{i:03}"),
                content: "x".into(),
            })
            .await
            .unwrap();
    }
    sync(&a).await;
    assert_eq!(a.dandipost.sync_status().await.unwrap().waiting, 0);
    let b = net.join("Home").await;
    assert_eq!(b.dandipost.list_templates().await.unwrap().len(), 430);
}

#[tokio::test]
async fn a_computer_away_longer_than_90_days_resyncs() {
    need_node!();
    let net = Net::new().await;
    let a = net.first("Work").await;
    let ch = a.channel("Shop").await;
    let gone = draft(&a, &ch.id, "deleted while away").await;
    let edited = draft(&a, &ch.id, "deleted while away, edited there").await;
    let stays = draft(&a, &ch.id, "stays").await;
    sync(&a).await;
    let b = net.join("Laptop").await;

    // On the plane.
    edit(&b, &edited.id, "a last word").await;
    let new = draft(&b, &ch.id, "written on the plane").await;
    // Meanwhile, at work.
    a.dandipost.delete_post(&gone.id).await.unwrap();
    a.dandipost.delete_post(&edited.id).await.unwrap();
    edit(&a, &stays.id, "stays, edited").await;
    sync(&a).await;
    net.time(&[&a, &b], t0() + Duration::days(91)).await;
    control(&net.w, "/__run", json!({})).await;

    sync(&b).await;
    assert!(b.dandipost.get_post(&gone.id).await.is_err());
    assert!(b.dandipost.get_post(&edited.id).await.is_err());
    assert_eq!(text(&b, &stays.id).await, "stays, edited");
    let kept = b
        .dandipost
        .sync_previous_versions(Kind::PostContent, &edited.group_id)
        .await
        .unwrap();
    assert!(kept[0].body.to_string().contains("a last word"));
    // What only it had reaches the others; what was deleted stays deleted.
    sync(&a).await;
    assert_eq!(text(&a, &new.id).await, "written on the plane");
    assert!(a.dandipost.get_post(&gone.id).await.is_err());
    assert_eq!(b.dandipost.sync_status().await.unwrap().waiting, 0);
}

#[tokio::test]
async fn a_newer_dandipost_pauses_the_older_one() {
    need_node!();
    let net = Net::new().await;
    let a = net.first("Work").await;
    let ch = a.channel("Shop").await;
    let at = t0() + Duration::hours(1);
    let due = a.schedule(&ch.id, "due soon", at).await;
    let p = draft(&a, &ch.id, "one").await;
    sync(&a).await;
    let b = net.join("Home").await;

    // Work gets the new Dandipost.
    a.dandipost.sync_set_format(2);
    edit(&a, &p.id, "with a new kind of setting").await;
    sync(&a).await;
    let mine = draft(&b, &ch.id, "written at home").await;
    b.dandipost.sync_now().await.unwrap();
    let s = b.dandipost.sync_status().await.unwrap();
    assert_eq!(
        s.problem.as_deref(),
        Some("Update Dandipost on this computer to keep syncing.")
    );
    assert_eq!(text(&b, &p.id).await, "one");
    assert!(s.waiting > 0, "nothing was pushed");
    // It doesn't send either: it can't know what it would send.
    b.clock.set(at + Duration::minutes(1));
    b.dandipost.tick().await.unwrap();
    assert_eq!(b.mock.published().len(), 0);
    assert_eq!(b.post(&due.id).await.status, PostStatus::Scheduled);
    b.clock.set(a.clock.now());

    // Home gets it too.
    b.dandipost.sync_set_format(2);
    sync(&b).await;
    let s = b.dandipost.sync_status().await.unwrap();
    assert_eq!((s.problem, s.waiting), (None, 0));
    assert_eq!(text(&b, &p.id).await, "with a new kind of setting");
    sync(&a).await;
    assert_eq!(text(&a, &mine.id).await, "written at home");
}

#[tokio::test]
async fn nothing_readable_reaches_the_relay() {
    need_node!();
    let net = Net::new().await;
    let a = net.first("Work MacBook").await;
    let ch = a.channel("Bakery account").await;
    let p = draft(&a, &ch.id, "a very secret launch").await;
    sync(&a).await;
    let all = stored(&net.w).await;
    assert!(all.contains("post_content"), "it was sent");
    for word in [
        "secret launch",
        "Bakery",
        "Work MacBook",
        p.id.as_str(),
        p.group_id.as_str(),
        ch.id.as_str(),
        &net.key.to_text(),
    ] {
        assert!(!all.contains(word), "the relay can read {word:?}");
        assert!(
            !all.contains(&b64(word.as_bytes())[..word.len()]),
            "{word:?}"
        );
    }
}

#[tokio::test]
async fn a_relay_set_up_again_is_filled_again() {
    need_node!();
    let net = Net::new().await;
    let a = net.first("Work").await;
    let ch = a.channel("Shop").await;
    let p = draft(&a, &ch.id, "one").await;
    sync(&a).await;
    let b = net.join("Home").await;
    let only_b = draft(&b, &ch.id, "not sent yet").await;
    // Home hasn't heard of this edit.
    edit(&a, &p.id, "two").await;
    sync(&a).await;

    // Another Worker, empty, with the same keys.
    let again = Net {
        w: start(&b64(&[3u8; 32]), &b64(&[4u8; 32])),
        key: net.key.clone(),
    };
    worker_time(&again.w, t0()).await;
    // Home is first, with its old version and the later clock; filling the
    // relay again is no edit.
    b.clock.set(a.clock.now() + Duration::minutes(1));
    // It was also in the middle of a full download, which deletes what the
    // relay doesn't have.
    let db = dandipost_core::db::open(&b.dir.path().join("dandipost.db")).unwrap();
    db.execute(
        "INSERT OR REPLACE INTO sync_state VALUES ('resync', '1')",
        [],
    )
    .unwrap();
    drop(db);
    // The first try to fill it breaks off.
    let push = json!({ "path": "/v1/sync/push", "device": device(&b).await, "fail": true });
    control(&again.w, "/__stall", push).await;
    again.reach(&b).await;
    assert!(b.dandipost.sync_now().await.is_err());
    wake(&again).await;
    for e in [&b, &a] {
        again.reach(e).await;
        sync(e).await;
    }
    sync(&b).await;
    for e in [&a, &b] {
        assert_eq!(text(e, &p.id).await, "two");
        assert_eq!(text(e, &only_b.id).await, "not sent yet");
        assert_eq!(e.dandipost.sync_status().await.unwrap().devices.len(), 2);
    }
    // A third computer gets everything from the new one.
    let c = again.join("Laptop").await;
    assert_eq!(
        c.dandipost
            .list_posts(None, None, None)
            .await
            .unwrap()
            .len(),
        2
    );
}

#[tokio::test]
async fn a_removed_computer_stops() {
    need_node!();
    let net = Net::new().await;
    let a = net.first("Work").await;
    let ch = a.channel("Shop").await;
    let p = draft(&a, &ch.id, "one").await;
    let at = t0() + Duration::hours(1);
    a.schedule(&ch.id, "due soon", at).await;
    sync(&a).await;
    let b = net.join("Laptop").await;
    let gone = a
        .dandipost
        .sync_status()
        .await
        .unwrap()
        .devices
        .into_iter()
        .chain(b.dandipost.sync_status().await.unwrap().devices)
        .find(|d| d.name == "Laptop")
        .unwrap();
    a.dandipost.sync_forget_device(&gone.id).await.unwrap();
    edit(&a, &p.id, "after").await;
    sync(&a).await;
    b.dandipost.sync_now().await.unwrap();
    assert_eq!(text(&b, &p.id).await, "one");
    assert_eq!(
        b.dandipost.sync_status().await.unwrap().problem.as_deref(),
        Some("This computer was removed from sync.")
    );
    b.clock.set(at + Duration::minutes(1));
    b.dandipost.tick().await.unwrap();
    assert_eq!(b.mock.published().len(), 0);
}

#[tokio::test]
async fn a_change_too_large_stays_here_and_the_rest_goes() {
    need_node!();
    let net = Net::new().await;
    let a = net.first("Work").await;
    for (name, len) in [("a", 10), ("big", 900_000), ("z", 10)] {
        a.dandipost
            .save_template(TemplateInput {
                id: None,
                name: name.into(),
                content: "x".repeat(len),
            })
            .await
            .unwrap();
    }
    sync(&a).await;
    let s = a.dandipost.sync_status().await.unwrap();
    assert_eq!(s.waiting, 1);
    assert_eq!(
        s.problem.as_deref(),
        Some("Changes too large to sync, kept only on this computer: 1.")
    );
    let b = net.join("Home").await;
    let mut names: Vec<String> = b
        .dandipost
        .list_templates()
        .await
        .unwrap()
        .into_iter()
        .map(|t| t.name)
        .collect();
    names.sort();
    assert_eq!(names, ["a", "z"]);
}

#[tokio::test]
async fn a_change_the_key_cant_open_stops_syncing_there() {
    need_node!();
    let net = Net::new().await;
    let a = net.first("Work").await;
    a.channel("Shop").await;
    sync(&a).await;
    let b = env();
    net.reach(&b).await;
    b.dandipost
        .sync_attach(SYNC_ID, &SyncKey::generate(), "Home", false)
        .await
        .unwrap();
    b.channel("Mine").await;
    assert!(b.dandipost.sync_now().await.is_err());
    let s = b.dandipost.sync_status().await.unwrap();
    assert!(
        s.problem.unwrap().contains("can't be opened"),
        "says what is wrong"
    );
    assert!(s.waiting > 0, "nothing sealed with the wrong key was sent");
}

#[tokio::test]
async fn the_scheduler_syncs_when_it_starts() {
    need_node!();
    let net = Net::new().await;
    let a = net.first("Work").await;
    a.channel("Shop").await;
    let p = a.dandipost.clone();
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let running = tokio::spawn(async move {
        p.run_scheduler(async {
            let _ = stopped.await;
        })
        .await
    });
    for _ in 0..100 {
        if a.dandipost.sync_status().await.unwrap().waiting == 0 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    stop.send(()).unwrap();
    running.await.unwrap().unwrap();
    let b = net.join("Home").await;
    assert_eq!(b.dandipost.channels().await.unwrap().len(), 1);
}

#[tokio::test]
async fn offline_changes_wait() {
    need_node!();
    let net = Net::new().await;
    let a = net.first("Work").await;
    a.channel("Shop").await;
    let url = net.w.url.clone();
    drop(net);
    assert!(a.dandipost.sync_now().await.is_err(), "{url}");
    let s = a.dandipost.sync_status().await.unwrap();
    assert!(s.waiting > 0);
    assert!(s.problem.is_some());
}

#[tokio::test]
async fn without_sync_nothing_changes() {
    let e = env();
    e.channel("Shop").await;
    assert_eq!(e.dandipost.sync_push().await.unwrap(), 0);
    let s = e.dandipost.sync_status().await.unwrap();
    assert!(!s.enabled && s.devices.is_empty() && s.waiting == 0);
}

// ------------------------------------------------------------------- media

/// Sends what is due, and waits for it.
async fn send_due(e: &Env) {
    for j in e.dandipost.dispatch_due().await.unwrap() {
        j.await.unwrap();
    }
}

/// A post with one picture on it.
async fn picture_post(e: &Env, channel: &str, mode: PostMode) -> (Media, Post) {
    let m = e.dandipost.import_media(png(e.dir.path())).await.unwrap();
    let post = NewPost {
        channel_ids: vec![channel.into()],
        content: "with a picture".into(),
        publish_at: (mode == PostMode::Schedule).then(|| e.clock.now() + Duration::hours(3)),
        mode,
        media: vec![m.id.clone()],
        ..Default::default()
    };
    let p = e.dandipost.create_post(post).await.unwrap().remove(0);
    (m, p)
}

fn here(m: &Media) -> bool {
    std::path::Path::new(&m.path).exists()
}

#[tokio::test]
async fn a_picture_added_on_one_computer_opens_on_the_other() {
    need_node!();
    let net = Net::new().await;
    let a = net.first("Work").await;
    let ch = a.channel("Shop").await;
    let (m, p) = picture_post(&a, &ch.id, PostMode::Draft).await;
    sync(&a).await;
    let b = net.join("Home").await;

    let there = b.dandipost.get_media(&m.id).await.unwrap();
    assert!(!here(&there), "a draft's file waits until it is opened");
    let path = b.dandipost.sync_fetch_media(&m.id).await.unwrap();
    assert_eq!(path.to_str().unwrap(), there.path);
    assert!(path.starts_with(b.dir.path()));
    assert_eq!(
        std::fs::read(&path).unwrap(),
        std::fs::read(&m.path).unwrap()
    );
    assert_eq!(b.post(&p.id).await.media[0].path, there.path);
}

#[tokio::test]
async fn a_scheduled_posts_media_is_fetched_without_opening_it() {
    need_node!();
    let net = Net::new().await;
    let a = net.first("Work").await;
    let ch = a.channel("Shop").await;
    let (m, _) = picture_post(&a, &ch.id, PostMode::Schedule).await;
    sync(&a).await;
    let b = net.join("Home").await;
    assert!(here(&b.dandipost.get_media(&m.id).await.unwrap()));
}

#[tokio::test]
async fn the_same_file_twice_is_stored_once() {
    need_node!();
    let net = Net::new().await;
    let a = net.first("Work").await;
    let one = a.dandipost.import_media(png(a.dir.path())).await.unwrap();
    let two = a.dandipost.import_media(png(a.dir.path())).await.unwrap();
    sync(&a).await;
    let keys = bucket_keys(&net.w).await;
    assert_eq!(keys.len(), 1);
    // Encrypted anew each time, so another upload would change it.
    let first = bucket_object(&net.w, &keys[0]).await;
    let b = net.join("Home").await;
    for m in [&one, &two] {
        b.dandipost.sync_fetch_media(&m.id).await.unwrap();
    }
    // The same file added at home is the one that is there.
    b.dandipost.import_media(png(b.dir.path())).await.unwrap();
    sync(&b).await;
    assert_eq!(bucket_keys(&net.w).await, keys);
    assert!(bucket_object(&net.w, &keys[0]).await == first, "sent again");
}

#[tokio::test]
async fn media_in_the_bucket_is_not_readable() {
    need_node!();
    let net = Net::new().await;
    let a = net.first("Work").await;
    let m = a.dandipost.import_media(png(a.dir.path())).await.unwrap();
    sync(&a).await;
    let plain = std::fs::read(&m.path).unwrap();
    let keys = bucket_keys(&net.w).await;
    let stored = bucket_object(&net.w, &keys[0]).await;
    assert!(
        !stored.windows(8).any(|w| w == &plain[..8]),
        "no PNG header"
    );
    // Not even which file it is.
    use sha2::Digest;
    let sha = hex::encode(sha2::Sha256::digest(&plain));
    assert!(keys[0].starts_with(&format!("posta/sync/{SYNC_ID}/")));
    assert!(!keys[0].contains(&sha));
}

#[tokio::test]
async fn unused_media_is_deleted_after_30_days() {
    need_node!();
    let net = Net::new().await;
    let a = net.first("Work").await;
    let m = a.dandipost.import_media(png(a.dir.path())).await.unwrap();
    sync(&a).await;
    let b = net.join("Home").await;
    let at_home = b.dandipost.sync_fetch_media(&m.id).await.unwrap();

    a.dandipost.delete_media(&m.id).await.unwrap();
    sync(&a).await;
    sync(&b).await;
    assert!(!at_home.exists(), "deleted on every computer");
    net.time(&[&a, &b], t0() + Duration::days(29)).await;
    sync(&a).await;
    assert_eq!(
        bucket_keys(&net.w).await.len(),
        1,
        "could still be put back"
    );
    net.time(&[&a, &b], t0() + Duration::days(31)).await;
    sync(&a).await;
    assert!(bucket_keys(&net.w).await.is_empty());
    sync(&b).await;
}

#[tokio::test]
async fn a_deleted_picture_can_be_put_back() {
    need_node!();
    let net = Net::new().await;
    let a = net.first("Work").await;
    let m = a.dandipost.import_media(png(a.dir.path())).await.unwrap();
    sync(&a).await;
    let b = net.join("Home").await;
    // Described at home and deleted at work, before either heard.
    b.dandipost
        .set_media_details(
            &m.id,
            MediaDetailsInput {
                alt: Some("A red square".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    a.clock.advance(Duration::minutes(1));
    a.dandipost.delete_media(&m.id).await.unwrap();
    sync(&a).await;
    sync(&b).await;
    let old = b
        .dandipost
        .sync_previous_versions(Kind::Media, &m.id)
        .await
        .unwrap();
    b.dandipost.sync_restore_previous(old[0].seq).await.unwrap();
    b.dandipost.sync_fetch_media(&m.id).await.unwrap();
    sync(&b).await;
    sync(&a).await;
    let back = a.dandipost.get_media(&m.id).await.unwrap();
    assert_eq!(back.alt.as_deref(), Some("A red square"));
    a.dandipost.sync_fetch_media(&m.id).await.unwrap();
}

/// A bucket nobody can reach.
struct NoBucket;

#[async_trait::async_trait]
impl MediaHost for NoBucket {
    async fn upload(
        &self,
        _: &str,
        _: Vec<u8>,
        _: &str,
    ) -> std::result::Result<String, providers::ProviderError> {
        Err(providers::ProviderError::Retryable("no bucket".into()))
    }
    async fn delete(&self, _: &str) -> std::result::Result<(), providers::ProviderError> {
        Err(providers::ProviderError::Retryable("no bucket".into()))
    }
}

#[tokio::test]
async fn without_the_bucket_only_files_wait() {
    need_node!();
    let net = Net::new().await;
    let a = net.first("Work").await;
    let ch = a.channel("Shop").await;
    a.dandipost
        .set_media_host(Some(std::sync::Arc::new(NoBucket)));
    let (m, p) = picture_post(&a, &ch.id, PostMode::Draft).await;
    sync(&a).await;
    let s = a.dandipost.sync_status().await.unwrap();
    assert_eq!(s.waiting, 1, "the picture");
    assert!(s.problem.unwrap().contains("no bucket"));
    let b = net.join("Home").await;
    assert_eq!(text(&b, &p.id).await, "with a picture");
    assert!(b.dandipost.sync_fetch_media(&m.id).await.is_err());

    net.reach(&a).await;
    sync(&a).await;
    let s = a.dandipost.sync_status().await.unwrap();
    assert_eq!((s.waiting, s.problem), (0, None));
    sync(&b).await;
    b.dandipost.sync_fetch_media(&m.id).await.unwrap();
}

#[tokio::test]
async fn a_post_whose_picture_isnt_here_gets_it_before_it_is_sent() {
    need_node!();
    let net = Net::new().await;
    let a = env();
    let ch = a.channel("Shop").await;
    net.turn_on(&a, "Work").await;
    let (_, p) = picture_post(&a, &ch.id, PostMode::Draft).await;
    sync(&a).await;
    let b = net.join("Home").await;
    let now = PostPatch {
        publish_at: Some(b.clock.now() + Duration::minutes(5)),
        status: Some(PostStatus::Scheduled),
        ..Default::default()
    };
    // The bucket is away: the post is tried again, not given up.
    b.dandipost
        .set_media_host(Some(std::sync::Arc::new(NoBucket)));
    b.dandipost.update_post(&p.id, now).await.unwrap();
    net.time(&[&b], t0() + Duration::minutes(6)).await;
    send_due(&b).await;
    let now = b.post(&p.id).await;
    assert_eq!(now.status, PostStatus::Scheduled, "{:?}", now.error);
    net.reach(&b).await;
    net.time(&[&b], t0() + Duration::minutes(12)).await;
    send_due(&b).await;
    assert_eq!(b.post(&p.id).await.status, PostStatus::Published);
}

#[tokio::test]
async fn a_new_bucket_is_filled_again() {
    need_node!();
    let net = Net::new().await;
    let a = net.first("Work").await;
    let m = a.dandipost.import_media(png(a.dir.path())).await.unwrap();
    sync(&a).await;
    let keys = bucket_keys(&net.w).await;
    // Another bucket in Settings: same relay, nothing in it yet.
    WorkerBucket {
        url: net.w.url.clone(),
    }
    .delete(&keys[0])
    .await
    .unwrap();
    a.dandipost
        .set_media_bucket(common::worker::r2_bucket())
        .await
        .unwrap();
    sync(&a).await;
    assert_eq!(bucket_keys(&net.w).await, keys);
    let b = net.join("Home").await;
    b.dandipost.sync_fetch_media(&m.id).await.unwrap();
}

// ------------------------------------------------------------ who sends

/// What the scheduler does with sync every minute.
async fn turn(e: &Env) {
    e.dandipost.sync_turn().await.unwrap();
}

/// How often the mock platform was asked to publish, by any computer.
fn sent(all: &[&Env]) -> usize {
    all.iter().map(|e| e.mock.attempts()).sum()
}

/// Two computers with a post due in an hour; the first is the sender.
async fn two(net: &Net) -> (Env, Env, Post) {
    let a = env();
    let ch = a.channel("Shop").await;
    let p = a.schedule(&ch.id, "hello", t0() + Duration::hours(1)).await;
    net.turn_on(&a, "Work").await;
    sync(&a).await;
    turn(&a).await;
    let b = net.join("Home").await;
    (a, b, p)
}

fn due() -> DateTime<Utc> {
    t0() + Duration::hours(1) + Duration::seconds(5)
}

fn device(e: &Env) -> impl Future<Output = String> {
    let dandipost = e.dandipost.clone();
    async move {
        let s = dandipost.sync_status().await.unwrap();
        s.devices.into_iter().find(|d| d.this_computer).unwrap().id
    }
}

/// `e` falls asleep when it asks for a claim, until [`wake`].
async fn sleeps_at_the_claim(net: &Net, e: &Env) {
    let body = json!({ "path": "/v1/claims/take", "device": device(e).await });
    control(&net.w, "/__stall", body).await;
}

async fn wake(net: &Net) {
    control(&net.w, "/__stall", json!({})).await;
}

/// Starts sending what is due; answers once the post is `publishing` and
/// `ready`, with the sending still going on.
async fn starts_sending(
    e: &Env,
    id: &str,
    ready: impl Fn(&Env) -> bool,
) -> tokio::task::JoinHandle<Result<usize>> {
    let dandipost = e.dandipost.clone();
    let task = tokio::spawn(async move { dandipost.tick().await });
    for _ in 0..400 {
        if e.post(id).await.status == PostStatus::Publishing && ready(e) {
            return task;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    panic!("it never started sending");
}

async fn status(e: &Env, id: &str) -> PostStatus {
    e.post(id).await.status
}

#[tokio::test]
async fn a_post_goes_out_once_with_two_computers_running() {
    need_node!();
    let net = Net::new().await;
    let (a, b, p) = two(&net).await;
    net.time(&[&a, &b], due()).await;
    // After an hour without a word the role is anyone's: Work takes it.
    turn(&a).await;
    for _ in 0..3 {
        let (x, y) = tokio::join!(a.dandipost.tick(), b.dandipost.tick());
        x.unwrap();
        y.unwrap();
    }
    assert_eq!((a.mock.attempts(), b.mock.attempts()), (1, 0));
    sync(&a).await;
    sync(&b).await;
    for e in [&a, &b] {
        assert_eq!(status(e, &p.id).await, PostStatus::Published);
    }
}

#[tokio::test]
async fn a_post_both_were_asked_to_send_goes_out_once() {
    need_node!();
    let net = Net::new().await;
    let (a, b, p) = two(&net).await;
    net.time(&[&a, &b], due()).await;
    for e in [&a, &b] {
        turn(e).await;
        let now = PostPatch {
            publish_at: Some(due()),
            ..Default::default()
        };
        e.dandipost.update_post(&p.id, now).await.unwrap();
    }
    for _ in 0..3 {
        let (x, y) = tokio::join!(a.dandipost.tick(), b.dandipost.tick());
        x.unwrap();
        y.unwrap();
    }
    assert_eq!(sent(&[&a, &b]), 1);
    // The other hears how it went, and tries no more.
    for e in [&a, &b, &a, &b] {
        sync(e).await;
        e.dandipost.tick().await.unwrap();
    }
    assert_eq!(sent(&[&a, &b]), 1);
    for e in [&a, &b] {
        assert_eq!(status(e, &p.id).await, PostStatus::Published);
    }
}

#[tokio::test]
async fn post_now_goes_out_from_the_computer_where_it_was_asked() {
    need_node!();
    let net = Net::new().await;
    let (a, b, p) = two(&net).await;
    turn(&b).await;
    let new = NewPost {
        channel_ids: vec![p.channel_id.clone()],
        content: "right now".into(),
        mode: PostMode::Now,
        ..Default::default()
    };
    b.dandipost.create_post(new).await.unwrap();
    b.dandipost.tick().await.unwrap();
    assert_eq!((a.mock.attempts(), b.mock.attempts()), (0, 1));
}

#[tokio::test]
async fn a_send_that_never_began_goes_out_from_the_next_sender() {
    need_node!();
    let net = Net::new().await;
    let (a, b, p) = two(&net).await;
    net.time(&[&a, &b], due()).await;
    // Work prepares the post, says so, and its lid is closed.
    sleeps_at_the_claim(&net, &a).await;
    let asleep = starts_sending(&a, &p.id, |_| true).await;
    a.dandipost.sync_push().await.unwrap();
    turn(&b).await;
    b.dandipost.tick().await.unwrap();
    b.dandipost.recover_interrupted().await.unwrap();
    assert_eq!(
        status(&b, &p.id).await,
        PostStatus::Publishing,
        "left alone"
    );

    // More than three minutes later Home is the sender.
    net.time(&[&a, &b], due() + Duration::minutes(4)).await;
    turn(&b).await;
    b.dandipost.tick().await.unwrap();
    assert_eq!(b.mock.attempts(), 1);
    assert_eq!(status(&b, &p.id).await, PostStatus::Published);

    // Work wakes up exactly where it was.
    wake(&net).await;
    asleep.await.unwrap().unwrap();
    assert_eq!(a.mock.attempts(), 0, "too late");
    a.dandipost.tick().await.unwrap();
    for e in [&b, &a, &b] {
        sync(e).await;
        e.dandipost.tick().await.unwrap();
    }
    assert_eq!(sent(&[&a, &b]), 1);
    for e in [&a, &b] {
        assert_eq!(status(e, &p.id).await, PostStatus::Published);
    }
}

#[tokio::test]
async fn a_claim_whose_send_started_becomes_needs_review_not_a_resend() {
    need_node!();
    let net = Net::new().await;
    let (a, b, p) = two(&net).await;
    net.time(&[&a, &b], due()).await;
    a.mock.push(providers::mock::MockBehavior::Hang);
    let asleep = starts_sending(&a, &p.id, |e| e.mock.attempts() == 1).await;
    a.dandipost.sync_push().await.unwrap();

    // Home is the sender by now, and gives Work ten minutes to come back.
    net.time(&[&a, &b], due() + Duration::minutes(4)).await;
    turn(&b).await;
    b.dandipost.tick().await.unwrap();
    assert_eq!(status(&b, &p.id).await, PostStatus::Publishing);
    net.time(&[&a, &b], due() + Duration::minutes(11)).await;
    turn(&b).await;
    b.dandipost.tick().await.unwrap();
    assert_eq!(status(&b, &p.id).await, PostStatus::NeedsReview);
    assert_eq!(b.mock.attempts(), 0, "never by itself");
    asleep.abort();

    // The person looked: it isn't there. Sending it again is their call.
    b.clock.advance(Duration::milliseconds(5));
    let again = PostPatch {
        publish_at: Some(b.clock.now()),
        status: Some(PostStatus::Scheduled),
        ..Default::default()
    };
    b.dandipost.update_post(&p.id, again).await.unwrap();
    b.dandipost.tick().await.unwrap();
    assert_eq!(b.mock.attempts(), 1);
    assert_eq!(status(&b, &p.id).await, PostStatus::Published);
}

#[tokio::test]
async fn a_retry_goes_on_from_the_next_sender() {
    need_node!();
    let net = Net::new().await;
    let (a, b, p) = two(&net).await;
    net.time(&[&a, &b], due()).await;
    a.mock
        .fail_next(providers::ProviderError::Retryable("busy".into()));
    a.dandipost.tick().await.unwrap();
    assert_eq!(status(&a, &p.id).await, PostStatus::Scheduled);
    sync(&a).await;
    net.time(&[&a, &b], due() + Duration::minutes(4)).await;
    turn(&b).await;
    b.dandipost.tick().await.unwrap();
    assert_eq!((a.mock.attempts(), b.mock.attempts()), (1, 1));
    assert_eq!(status(&b, &p.id).await, PostStatus::Published);
}

#[tokio::test]
async fn a_sender_that_wakes_takes_the_others_changes_first() {
    need_node!();
    let net = Net::new().await;
    let (a, b, p) = two(&net).await;
    // Work sleeps; at home the text is changed.
    net.time(&[&a, &b], due() - Duration::minutes(10)).await;
    edit(&b, &p.id, "the better text").await;
    sync(&b).await;
    net.time(&[&a, &b], due()).await;
    a.dandipost.tick().await.unwrap();
    assert_eq!(a.mock.published()[0].content, "the better text");
}

#[tokio::test]
async fn an_offline_computer_sends_nothing() {
    need_node!();
    let net = Net::new().await;
    let (a, b, p) = two(&net).await;
    net.time(&[&a, &b], due()).await;
    a.dandipost
        .relay_attach("http://127.0.0.1:9", &b64(&[3u8; 32]), &b64(&[4u8; 32]))
        .await
        .unwrap();
    a.dandipost.tick().await.unwrap();
    assert_eq!(a.mock.attempts(), 0);
    assert_eq!(status(&a, &p.id).await, PostStatus::Scheduled);
    // Online again within ten minutes: it goes out.
    net.reach(&a).await;
    a.dandipost.tick().await.unwrap();
    assert_eq!(a.mock.attempts(), 1);
}

#[tokio::test]
async fn others_see_which_computer_sends() {
    need_node!();
    let net = Net::new().await;
    let (a, b, p) = two(&net).await;
    turn(&b).await;
    let sender = |e: &Env| {
        let dandipost = e.dandipost.clone();
        async move { dandipost.sync_status().await.unwrap().sender }
    };
    assert_eq!(sender(&a).await.as_deref(), Some("Work"));
    assert_eq!(sender(&b).await.as_deref(), Some("Work"));
    net.time(&[&a, &b], due()).await;
    a.mock.push(providers::mock::MockBehavior::Hang);
    let task = starts_sending(&a, &p.id, |e| e.mock.attempts() == 1).await;
    sync(&b).await;
    assert_eq!(
        b.dandipost.sync_sending_from().await.unwrap(),
        [(p.id.clone(), "Work".to_string())].into()
    );
    assert!(a.dandipost.sync_sending_from().await.unwrap().is_empty());
    task.abort();
}

// ------------------------------------------------------- sent by the relay

/// A computer with the fake OAuth platform, whose posts the relay can send.
struct Pc {
    dandipost: Dandipost,
    clock: MockClock,
    dir: tempfile::TempDir,
}

/// Two computers on one platform; the first is the sender and has handed
/// over a post due in an hour.
struct Relayed {
    net: Net,
    platform: common::platform::Platform,
    a: Pc,
    b: Pc,
    post: Post,
}

impl Relayed {
    async fn new() -> Self {
        let r = Self::unheard().await;
        r.b.turn().await;
        r
    }

    /// Home has the post, and hasn't heard yet that it was handed over.
    async fn unheard() -> Self {
        // A thread, which this platform can't hold itself.
        let r = Self::with_post(a_reply()).await;
        assert_eq!(r.a.dandipost.relay_sync().await.unwrap().handed, 1);
        r
    }

    /// The post is on both computers; nothing has happened to it.
    async fn with_post(thread: Vec<ThreadItem>) -> Self {
        let net = Net::new().await;
        let e = OEnv::new().await;
        let channel = e.connect().await.id;
        let (dandipost, platform, clock, dir) = (e.dandipost, e.platform, e.clock, e.dir);
        let a = Pc {
            dandipost,
            clock,
            dir,
        };
        let dir = tempfile::tempdir().unwrap();
        let clock = MockClock::new(t0());
        let provider = platform.provider();
        let dandipost = open_oauth(dir.path(), &clock, provider, SchedulerConfig::default());
        let b = Pc {
            dandipost,
            clock,
            dir,
        };
        for (pc, name) in [(&a, "Work"), (&b, "Home")] {
            pc.reach(&net.w.url).await;
            pc.dandipost
                .sync_attach(SYNC_ID, &net.key, name, name == "Work")
                .await
                .unwrap();
        }
        a.turn().await;
        let post = a
            .dandipost
            .create_post(NewPost {
                channel_ids: vec![channel.clone()],
                content: "hello".into(),
                thread,
                per_channel: [(
                    channel.clone(),
                    ChannelOverride {
                        content: None,
                        settings: Some(json!({"visibility": "public"})),
                    },
                )]
                .into(),
                publish_at: Some(t0() + Duration::hours(1)),
                mode: PostMode::Schedule,
                ..Default::default()
            })
            .await
            .unwrap()
            .remove(0);
        a.turn().await;
        b.turn().await;
        Self {
            net,
            platform,
            a,
            b,
            post,
        }
    }

    async fn time(&self, t: DateTime<Utc>) {
        worker_time(&self.net.w, t).await;
        self.a.clock.set(t);
        self.b.clock.set(t);
    }

    async fn relay_runs(&self) {
        control(&self.net.w, "/__run", json!({})).await;
    }

    /// The first posts of threads the platform got.
    fn sent(&self) -> Vec<String> {
        let posts = self.platform.posts();
        posts
            .iter()
            .filter(|p| p.body["reply_to"].is_null())
            .map(|p| p.body["text"].as_str().unwrap().to_string())
            .collect()
    }
}

impl Pc {
    async fn reach(&self, url: &str) {
        self.dandipost
            .relay_attach(url, &b64(&[3u8; 32]), &b64(&[4u8; 32]))
            .await
            .unwrap();
        self.dandipost
            .set_media_host(Some(std::sync::Arc::new(WorkerBucket {
                url: url.to_string(),
            })));
    }

    async fn turn(&self) {
        self.clock.advance(Duration::milliseconds(5));
        self.dandipost.sync_turn().await.unwrap();
    }

    /// Where the post is, and its status.
    async fn at(&self, id: &str) -> (Option<String>, PostStatus) {
        let p = self.dandipost.get_post(id).await.unwrap();
        (p.relay_state, p.status)
    }

    async fn edit(&self, id: &str, text: &str) -> Result<Post> {
        self.clock.advance(Duration::milliseconds(5));
        let patch = PostPatch {
            content: Some(text.into()),
            ..Default::default()
        };
        self.dandipost.update_post(id, patch).await
    }
}

fn held() -> (Option<String>, PostStatus) {
    (Some("held".into()), PostStatus::Scheduled)
}

#[tokio::test]
async fn a_handed_over_post_is_not_sent_by_the_sender() {
    need_node!();
    let r = Relayed::new().await;
    // Home shows it as at the relay, and hands nothing over itself.
    assert_eq!(r.b.at(&r.post.id).await, held());
    assert_eq!(r.b.dandipost.relay_sync().await.unwrap().handed, 0);
    // Work is off; Home becomes the sender, and the relay sends.
    r.time(due()).await;
    r.b.turn().await;
    r.b.dandipost.tick().await.unwrap();
    assert!(r.sent().is_empty());
    r.relay_runs().await;
    r.b.dandipost.tick().await.unwrap();
    assert_eq!(r.sent(), ["hello"]);
    // Work hears first, and tells Home.
    r.a.dandipost.relay_sync().await.unwrap();
    r.a.turn().await;
    // Home asks the relay before it hears the news from Work.
    r.b.dandipost.relay_sync().await.unwrap();
    assert_eq!(r.b.at(&r.post.id).await, (None, PostStatus::Published));
    r.b.turn().await;
    for pc in [&r.a, &r.b] {
        assert_eq!(pc.at(&r.post.id).await, (None, PostStatus::Published));
        pc.dandipost.tick().await.unwrap();
    }
    assert_eq!(r.sent().len(), 1);
}

#[tokio::test]
async fn an_edit_on_the_other_computer_takes_the_post_back_from_the_relay() {
    need_node!();
    let r = Relayed::new().await;
    r.b.edit(&r.post.id, "hello from home").await.unwrap();
    r.b.turn().await;
    r.a.turn().await;
    assert_eq!(r.a.at(&r.post.id).await, (None, PostStatus::Scheduled));
    // The sender hands the new version over.
    assert_eq!(r.a.dandipost.relay_sync().await.unwrap().handed, 1);
    r.a.turn().await;
    r.b.turn().await;
    assert_eq!(r.b.at(&r.post.id).await, held());
    r.time(due()).await;
    r.relay_runs().await;
    assert_eq!(r.sent(), ["hello from home"]);
}

#[tokio::test]
async fn an_edit_made_without_knowing_of_the_hand_over_still_goes_out() {
    need_node!();
    let r = Relayed::unheard().await;
    r.b.edit(&r.post.id, "written on the plane").await.unwrap();
    r.b.turn().await;
    r.a.turn().await;
    // The plan has the old text: taken back, and handed over again.
    r.a.dandipost.relay_sync().await.unwrap();
    r.time(due()).await;
    r.relay_runs().await;
    assert_eq!(r.sent(), ["written on the plane"]);
}

#[tokio::test]
async fn a_post_deleted_without_knowing_of_the_hand_over_is_not_sent() {
    need_node!();
    let r = Relayed::unheard().await;
    r.b.dandipost.delete_post(&r.post.id).await.unwrap();
    r.b.turn().await;
    r.a.turn().await;
    r.a.dandipost.relay_sync().await.unwrap();
    r.time(due()).await;
    r.relay_runs().await;
    assert!(r.sent().is_empty());
}

#[tokio::test]
async fn a_post_the_relay_was_too_late_for_goes_out_from_the_sender() {
    need_node!();
    let r = Relayed::new().await;
    // The relay slept past the post's time: it gives the post back.
    r.time(due() + Duration::minutes(15)).await;
    r.relay_runs().await;
    r.a.turn().await;
    r.a.dandipost.relay_sync().await.unwrap();
    assert_eq!(r.a.at(&r.post.id).await, (None, PostStatus::Scheduled));
    r.a.turn().await;
    r.b.turn().await;
    assert_eq!(r.b.at(&r.post.id).await, (None, PostStatus::Scheduled));
    // Late, so the person decides, on either computer.
    r.b.dandipost
        .resolve_late(&r.post.id, LateAction::Send)
        .await
        .unwrap();
    r.b.dandipost.tick().await.unwrap();
    assert_eq!(r.sent().len(), 1);
}

#[tokio::test]
async fn a_post_the_platform_holds_is_not_sent_by_the_next_sender() {
    need_node!();
    let r = Relayed::with_post(vec![]).await;
    // Work gives it to the platform ahead of its time, and is switched off.
    r.a.dandipost.tick().await.unwrap();
    assert_eq!(r.sent(), ["hello"]);
    r.a.turn().await;
    r.b.turn().await;
    assert_eq!(
        r.b.dandipost.get_post(&r.post.id).await.unwrap().send_from,
        SendFrom::Platform
    );
    r.time(due()).await;
    r.b.turn().await;
    r.b.dandipost.tick().await.unwrap();
    assert_eq!(r.sent(), ["hello"]);
    assert_eq!(r.b.at(&r.post.id).await, (None, PostStatus::Published));
}

fn a_reply() -> Vec<ThreadItem> {
    vec![ThreadItem {
        content: "a reply".into(),
        ..Default::default()
    }]
}

#[tokio::test]
async fn only_the_sender_hands_posts_over() {
    need_node!();
    let r = Relayed::with_post(a_reply()).await;
    assert_eq!(r.b.dandipost.relay_sync().await.unwrap().handed, 0);
    assert_eq!(r.a.dandipost.relay_sync().await.unwrap().handed, 1);
}

#[tokio::test]
async fn a_relay_set_up_again_gets_the_posts_it_held_again() {
    need_node!();
    let r = Relayed::new().await;
    // Another Worker, empty, with the same keys.
    let again = start(&b64(&[3u8; 32]), &b64(&[4u8; 32]));
    worker_time(&again, r.a.clock.now()).await;
    for pc in [&r.a, &r.b] {
        pc.reach(&again.url).await;
        pc.turn().await;
    }
    // Seen as lost, then handed over again.
    r.a.dandipost.relay_sync().await.unwrap();
    r.a.dandipost.relay_sync().await.unwrap();
    r.a.turn().await;
    r.b.turn().await;
    for pc in [&r.a, &r.b] {
        assert_eq!(pc.at(&r.post.id).await, held());
    }
    worker_time(&again, due()).await;
    control(&again, "/__run", json!({})).await;
    assert_eq!(r.sent(), ["hello"]);
}

#[tokio::test]
async fn a_claim_whose_answer_was_lost_is_still_this_computers() {
    need_node!();
    let net = Net::new().await;
    let (a, b, p) = two(&net).await;
    net.time(&[&a, &b], due()).await;
    let lost = json!({ "path": "/v1/claims/take", "device": device(&a).await, "lost": true });
    control(&net.w, "/__stall", lost).await;
    a.dandipost.tick().await.unwrap();
    assert_eq!(a.mock.attempts(), 0, "not without the answer");
    assert_eq!(status(&a, &p.id).await, PostStatus::Scheduled);
    wake(&net).await;
    a.dandipost.tick().await.unwrap();
    assert_eq!(a.mock.attempts(), 1);
    assert_eq!(status(&a, &p.id).await, PostStatus::Published);
}

#[tokio::test]
async fn a_slow_upload_on_a_computer_that_is_there_is_left_alone() {
    need_node!();
    let net = Net::new().await;
    let (a, b, p) = two(&net).await;
    net.time(&[&a, &b], due()).await;
    a.mock.push(providers::mock::MockBehavior::Hang);
    let slow = starts_sending(&a, &p.id, |e| e.mock.attempts() == 1).await;
    a.dandipost.sync_push().await.unwrap();
    // Its connection was away for a while, so Home became the sender.
    net.time(&[&a, &b], due() + Duration::minutes(4)).await;
    turn(&b).await;
    // Twelve minutes in, Work is still at it, and says so.
    net.time(&[&a, &b], due() + Duration::minutes(12)).await;
    turn(&b).await;
    turn(&a).await;
    turn(&b).await;
    b.dandipost.tick().await.unwrap();
    assert_eq!(status(&b, &p.id).await, PostStatus::Publishing);
    slow.abort();
}

#[tokio::test]
async fn a_computer_that_isnt_the_sender_leaves_due_posts_to_it() {
    need_node!();
    let net = Net::new().await;
    let (a, b, p) = two(&net).await;
    // Work is there, only a little later than Home.
    net.time(&[&a, &b], due()).await;
    turn(&a).await;
    for _ in 0..3 {
        b.dandipost.tick().await.unwrap();
    }
    assert_eq!(b.mock.attempts(), 0);
    assert!(b.dandipost.attempts(&p.id).await.unwrap().is_empty());
    a.dandipost.tick().await.unwrap();
    assert_eq!(a.mock.attempts(), 1);
}

/// `b` is asked to send a post `a` is about to send; it hears of the claim
/// only by asking for one itself.
async fn both_asked(net: &Net, a: &Env, b: &Env, p: &Post) {
    net.time(&[a, b], due()).await;
    let now = PostPatch {
        publish_at: Some(due()),
        ..Default::default()
    };
    b.dandipost.update_post(&p.id, now).await.unwrap();
    turn(b).await;
    turn(a).await;
}

#[tokio::test]
async fn a_post_someone_else_claimed_is_asked_for_only_once() {
    need_node!();
    let net = Net::new().await;
    let (a, b, p) = two(&net).await;
    both_asked(&net, &a, &b, &p).await;
    a.mock.push(providers::mock::MockBehavior::Hang);
    let slow = starts_sending(&a, &p.id, |e| e.mock.attempts() == 1).await;
    for _ in 0..3 {
        b.dandipost.tick().await.unwrap();
    }
    assert_eq!(b.mock.attempts(), 0);
    assert_eq!(b.dandipost.attempts(&p.id).await.unwrap().len(), 1);
    slow.abort();
}

#[tokio::test]
async fn a_refused_claim_does_not_hide_how_the_other_send_ended() {
    need_node!();
    let net = Net::new().await;
    let (a, b, p) = two(&net).await;
    both_asked(&net, &a, &b, &p).await;
    a.mock
        .fail_next(providers::ProviderError::BadBody("too long".into()));
    a.dandipost.tick().await.unwrap();
    b.dandipost.tick().await.unwrap();
    assert_eq!(b.mock.attempts(), 0);
    for e in [&b, &a, &b, &a] {
        sync(e).await;
    }
    for e in [&a, &b] {
        assert_eq!(status(e, &p.id).await, PostStatus::Failed);
    }
}

#[tokio::test]
async fn a_send_that_began_after_all_is_not_taken_over() {
    need_node!();
    let net = Net::new().await;
    let (a, b, p) = two(&net).await;
    net.time(&[&a, &b], due()).await;
    sleeps_at_the_claim(&net, &a).await;
    let asleep = starts_sending(&a, &p.id, |_| true).await;
    a.dandipost.sync_push().await.unwrap();
    net.time(&[&a, &b], due() + Duration::minutes(4)).await;
    turn(&b).await;
    // Work wakes up just before Home takes the post over.
    a.mock
        .fail_next(providers::ProviderError::BadBody("too long".into()));
    wake(&net).await;
    asleep.await.unwrap().unwrap();
    assert_eq!(a.mock.attempts(), 1);
    b.dandipost.tick().await.unwrap();
    assert_eq!(status(&b, &p.id).await, PostStatus::Publishing);
    assert_eq!(b.mock.attempts(), 0);
    for e in [&b, &a, &b, &a] {
        sync(e).await;
    }
    for e in [&a, &b] {
        assert_eq!(status(e, &p.id).await, PostStatus::Failed);
    }
}

// ----------------------------------------------- results on every computer

#[tokio::test]
async fn a_relay_result_reaches_both_computers() {
    need_node!();
    let r = Relayed::new().await;
    r.time(due()).await;
    r.relay_runs().await;
    // Work reads it and is switched off before it tells anyone.
    r.a.dandipost.relay_sync().await.unwrap();
    assert_eq!(r.a.at(&r.post.id).await.1, PostStatus::Published);
    r.b.dandipost.relay_sync().await.unwrap();
    assert_eq!(r.b.at(&r.post.id).await, (None, PostStatus::Published));
    let p = r.b.dandipost.get_post(&r.post.id).await.unwrap();
    assert!(p.release_url.is_some());
    // Both have it: the relay keeps nothing about it.
    let left = stored(&r.net.w).await;
    assert!(
        !left.contains(":done:") && !left.contains("\"plan:"),
        "{left}"
    );
}

#[tokio::test]
async fn a_result_heard_before_the_hand_over_is_understood() {
    need_node!();
    let r = Relayed::unheard().await;
    r.time(due()).await;
    r.relay_runs().await;
    // Home doesn't know what this plan is about, and can't ask now.
    let device = r.b.dandipost.sync_status().await.unwrap();
    let device = device.devices.iter().find(|d| d.this_computer).unwrap();
    let lost = json!({ "path": "/v1/sync/pull", "device": device.id, "lost": true });
    control(&r.net.w, "/__stall", lost).await;
    r.b.dandipost.relay_sync().await.unwrap();
    assert_eq!(r.b.at(&r.post.id).await, (None, PostStatus::Scheduled));
    wake(&r.net).await;
    // It is still there to read.
    r.b.dandipost.relay_sync().await.unwrap();
    assert_eq!(r.b.at(&r.post.id).await, (None, PostStatus::Published));
}

#[tokio::test]
async fn a_hold_whose_answer_was_lost_is_known_from_the_next_pull() {
    need_node!();
    let r = Relayed::with_post(a_reply()).await;
    let device = r.a.dandipost.sync_status().await.unwrap();
    let device = device.devices.iter().find(|d| d.this_computer).unwrap();
    let lost = json!({ "path": "/v1/hold", "device": device.id, "lost": true });
    control(&r.net.w, "/__stall", lost).await;
    r.a.dandipost.relay_sync().await.unwrap();
    wake(&r.net).await;
    // Nothing runs for a day: too late for the relay to send it.
    r.time(due() + Duration::days(1)).await;
    r.relay_runs().await;
    r.a.dandipost.relay_sync().await.unwrap();
    assert!(r.sent().is_empty());
    assert_eq!(r.a.at(&r.post.id).await, (None, PostStatus::Scheduled));
    // The person sends it late, from here: the relay's claim is over.
    r.a.turn().await;
    let late = r.a.dandipost.resolve_late(&r.post.id, LateAction::Send);
    late.await.unwrap();
    r.a.dandipost.tick().await.unwrap();
    assert_eq!(r.sent(), ["hello"]);
}

#[tokio::test]
async fn a_post_edited_on_b_while_a_sends_it_is_not_resent() {
    need_node!();
    let net = Net::new().await;
    let (a, b, p) = two(&net).await;
    net.time(&[&a, &b], due()).await;
    a.mock.push(providers::mock::MockBehavior::Delay(
        std::time::Duration::from_millis(300),
    ));
    let sending = starts_sending(&a, &p.id, |e| e.mock.attempts() == 1).await;
    // Home, meanwhile, changes it and asks for it now.
    edit(&b, &p.id, "another text").await;
    b.dandipost.tick().await.unwrap();
    sync(&b).await;
    sending.await.unwrap().unwrap();
    for e in [&a, &b, &a, &b] {
        sync(e).await;
        e.dandipost.tick().await.unwrap();
    }
    net.time(&[&a, &b], due() + Duration::minutes(5)).await;
    turn(&b).await;
    b.dandipost.tick().await.unwrap();
    assert_eq!(sent(&[&a, &b]), 1);
    for e in [&a, &b] {
        assert_eq!(status(e, &p.id).await, PostStatus::Published);
    }
}

// --------------------------------------------------------- automatic work

use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

/// A server with a feed at `/feed`, counting what is posted to `/hook`.
async fn site(items: &[&str]) -> MockServer {
    let server = MockServer::start().await;
    serve(&server, items).await;
    server
}

async fn serve(server: &MockServer, items: &[&str]) {
    let items: String = items
        .iter()
        .map(|i| {
            format!(
                "<item><title>{i}</title><link>https://blog.example/{i}</link><guid>{i}</guid></item>"
            )
        })
        .collect();
    let feed = format!(
        r#"<?xml version="1.0"?><rss version="2.0"><channel><title>Blog</title>{items}</channel></rss>"#
    );
    server.reset().await;
    Mock::given(method("GET"))
        .and(path("/feed"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(feed, "application/rss+xml"))
        .mount(server)
        .await;
    Mock::given(method("POST"))
        .and(path("/hook"))
        .respond_with(ResponseTemplate::new(200))
        .mount(server)
        .await;
}

async fn hooked(server: &MockServer) -> usize {
    let all = server.received_requests().await.unwrap();
    all.iter().filter(|r| r.url.path() == "/hook").count()
}

async fn add_feed(dandipost: &Dandipost, server: &MockServer, channel: &str) -> Feed {
    let input = FeedInput {
        url: format!("{}/feed", server.uri()),
        channel_ids: vec![channel.into()],
        template: Some("{title}".into()),
        mode: FeedMode::Draft,
        ..Default::default()
    };
    dandipost.save_feed(input).await.unwrap()
}

async fn add_hook(dandipost: &Dandipost, server: &MockServer) {
    let input = WebhookInput {
        name: "Receiver".into(),
        url: format!("{}/hook", server.uri()),
        events: vec![WebhookEvent::PostPublished, WebhookEvent::PostFailed],
        ..Default::default()
    };
    dandipost.save_webhook(input).await.unwrap();
}

async fn titled(e: &Env, text: &str) -> usize {
    let all = e.dandipost.list_posts(None, None, None).await.unwrap();
    all.iter().filter(|p| p.content == text).count()
}

#[tokio::test]
async fn only_the_sender_reads_feeds_and_fires_webhooks() {
    need_node!();
    let net = Net::new().await;
    let server = site(&["old"]).await;
    let (a, b, p) = two(&net).await;
    add_feed(&a.dandipost, &server, &p.channel_id).await;
    add_hook(&a.dandipost, &server).await;
    sync(&a).await;
    sync(&b).await;
    turn(&a).await;
    serve(&server, &["new", "old"]).await;
    net.time(&[&a, &b], due()).await;
    for e in [&a, &b] {
        turn(e).await;
    }
    assert!(b.dandipost.poll_feeds().await.unwrap().is_empty());
    assert_eq!(titled(&b, "new").await, 0);
    a.dandipost.poll_feeds().await.unwrap();
    assert_eq!(titled(&a, "new").await, 1);
    // One post goes out: one call, though both hear of it.
    a.dandipost.tick().await.unwrap();
    for e in [&a, &b, &a, &b] {
        sync(e).await;
        e.dandipost.tick().await.unwrap();
        e.dandipost.poll_feeds().await.unwrap();
        e.dandipost.flush_webhooks().await;
    }
    assert_eq!(hooked(&server).await, 1);
    for e in [&a, &b] {
        assert_eq!(titled(e, "new").await, 1);
        assert_eq!(titled(e, "old").await, 0);
    }
}

#[tokio::test]
async fn a_result_both_read_fires_one_webhook() {
    need_node!();
    let server = site(&[]).await;
    let r = Relayed::new().await;
    add_hook(&r.a.dandipost, &server).await;
    r.a.turn().await;
    r.b.turn().await;
    r.time(due()).await;
    r.relay_runs().await;
    for pc in [&r.a, &r.b] {
        pc.dandipost.relay_sync().await.unwrap();
        pc.dandipost.flush_webhooks().await;
    }
    // One for the post, one for its reply.
    assert_eq!(hooked(&server).await, 2);
}

#[tokio::test]
async fn a_second_failure_fires_the_webhook_again() {
    need_node!();
    let net = Net::new().await;
    let server = site(&[]).await;
    let (a, b, p) = two(&net).await;
    add_hook(&a.dandipost, &server).await;
    sync(&a).await;
    sync(&b).await;
    net.time(&[&a, &b], due()).await;
    // Tried again at home, where it fails too.
    for (n, e) in [&a, &b].into_iter().enumerate() {
        turn(e).await;
        if n > 0 {
            e.clock.advance(Duration::milliseconds(5));
            let again = PostPatch {
                publish_at: Some(e.clock.now()),
                status: Some(PostStatus::Scheduled),
                ..Default::default()
            };
            e.dandipost.update_post(&p.id, again).await.unwrap();
        }
        e.mock
            .fail_next(providers::ProviderError::BadBody("no".into()));
        e.dandipost.tick().await.unwrap();
        e.dandipost.flush_webhooks().await;
        assert_eq!(status(e, &p.id).await, PostStatus::Failed);
        assert_eq!(hooked(&server).await, n + 1);
        sync(e).await;
    }
}

#[tokio::test]
async fn a_new_feed_read_first_on_another_computer_posts_nothing_old() {
    need_node!();
    let net = Net::new().await;
    let server = site(&["one", "two"]).await;
    let (a, b, p) = two(&net).await;
    let feed = add_feed(&a.dandipost, &server, &p.channel_id).await;
    sync(&a).await;
    sync(&b).await;
    // As if only the feed had arrived, not what it remembers.
    dandipost_core::db::open(&b.dir.path().join("dandipost.db"))
        .unwrap()
        .execute("DELETE FROM feed_items", [])
        .unwrap();
    net.time(&[&a, &b], due()).await;
    turn(&b).await;
    let check = b.dandipost.check_feed(&feed.id).await.unwrap();
    assert_eq!(check.posts.len(), 0);
}

fn slots(posts: &[Post], series: &str) -> Vec<DateTime<Utc>> {
    let mut v: Vec<_> = posts
        .iter()
        .filter(|p| p.series_id.as_deref() == Some(series))
        .map(|p| p.publish_at.unwrap())
        .collect();
    v.sort();
    v
}

#[tokio::test]
async fn a_recurring_post_gets_one_next_occurrence() {
    need_node!();
    let net = Net::new().await;
    let a = env();
    let ch = a.channel("Shop").await;
    let first = t0() + Duration::hours(1);
    let new = NewPost {
        channel_ids: vec![ch.id.clone()],
        content: "daily tip".into(),
        publish_at: Some(first),
        mode: PostMode::Schedule,
        ..Default::default()
    };
    let made = a
        .dandipost
        .create_series(new, Repeat::Days { every: 1 }, vec![])
        .await
        .unwrap();
    let id = made.series.id;
    net.turn_on(&a, "Work").await;
    sync(&a).await;
    turn(&a).await;
    let b = net.join("Home").await;

    // Only the sender makes the next one.
    net.time(&[&a, &b], due()).await;
    turn(&a).await;
    turn(&b).await;
    b.dandipost.tick().await.unwrap();
    let on = async |e: &Env| {
        slots(
            &e.dandipost.list_posts(None, None, None).await.unwrap(),
            &id,
        )
    };
    assert_eq!(on(&b).await, [first]);
    // Work makes it, and is switched off before it says so. Home makes it
    // too, and it is the same one.
    a.dandipost.tick().await.unwrap();
    let next = first + Duration::days(1);
    assert_eq!(on(&a).await, [first, next]);
    net.time(&[&a, &b], due() + Duration::minutes(4)).await;
    turn(&b).await;
    b.dandipost.tick().await.unwrap();
    assert_eq!(on(&b).await, [first, next]);
    // The next day Home sends it and is switched off before it says so:
    // Work, back, doesn't send its own.
    net.time(&[&a, &b], next).await;
    turn(&b).await;
    b.dandipost.tick().await.unwrap();
    let before = a.mock.attempts();
    assert!(b.mock.attempts() > 0);
    net.time(&[&a, &b], next + Duration::minutes(4)).await;
    turn(&a).await;
    a.dandipost.tick().await.unwrap();
    assert_eq!(a.mock.attempts(), before);
    for e in [&a, &b, &a] {
        sync(e).await;
    }
    for e in [&a, &b] {
        assert_eq!(on(e).await, [first, next, next + Duration::days(1)]);
    }
}

/// A platform where posts get likes and comments, shared by the computers.
#[derive(Default)]
struct Crowd {
    likes: u64,
    comments: Vec<String>,
    reposts: usize,
    replies: Vec<String>,
}

struct Social(std::sync::Arc<std::sync::Mutex<Crowd>>);

#[async_trait::async_trait]
impl Provider for Social {
    fn info(&self) -> ProviderInfo {
        ProviderInfo {
            id: "social".into(),
            name: "Social".into(),
            auth_kind: AuthKind::Fields,
            max_length: 500,
            ..Default::default()
        }
    }
    async fn connect(&self, f: &Fields) -> Result<providers::Connected, ProviderError> {
        let id = f.get("id").and_then(Value::as_str).unwrap_or("s1");
        Ok(providers::Connected {
            account: providers::AccountDetails {
                external_id: id.into(),
                name: "Crowd".into(),
                username: Some("crowd".into()),
                avatar_url: None,
            },
            secrets: [("token".to_string(), json!("t"))].into_iter().collect(),
        })
    }
    async fn publish_with(
        &self,
        _: &providers::ProviderContext,
        _: &providers::Secrets,
        _: &providers::OutgoingPost,
    ) -> Result<providers::PublishResult, ProviderError> {
        Ok(providers::PublishResult::Done(providers::Release {
            id: "r1".into(),
            url: "https://social.example/r1".into(),
            meta: Value::Null,
        }))
    }
    fn analytics(&self) -> Option<AnalyticsSupport> {
        Some(AnalyticsSupport {
            posts: true,
            ..Default::default()
        })
    }
    async fn post_analytics(
        &self,
        _: &providers::ProviderContext,
        _: &providers::Secrets,
        _: &providers::Release,
    ) -> Result<Vec<AnalyticsMetric>, AnalyticsError> {
        let likes = self.0.lock().unwrap().likes;
        Ok(vec![AnalyticsMetric {
            label: "Likes".into(),
            data: vec![AnalyticsPoint {
                date: "2026-06-01".into(),
                value: likes as f64,
            }],
            aggregation: Default::default(),
            percent: false,
            breakdowns: vec![],
            total: Some(likes as f64),
            previous: None,
        }])
    }
    fn plugs(&self) -> PlugCaps {
        PlugCaps {
            like_repost: true,
            others_repost: true,
            ..Default::default()
        }
    }
    async fn repost(
        &self,
        _: &providers::ProviderContext,
        _: &providers::Secrets,
        _: &providers::Release,
    ) -> Result<(), ProviderError> {
        self.0.lock().unwrap().reposts += 1;
        Ok(())
    }
    fn comment_replies(&self) -> Option<CommentReplyCaps> {
        Some(CommentReplyCaps {
            permission: "comments".into(),
            option: "comments".into(),
        })
    }
    async fn recent_comments(
        &self,
        _: &providers::ProviderContext,
        _: &providers::Secrets,
        _: &CommentWindow,
    ) -> Result<Vec<RemoteMedia>, CommentError> {
        let comments = self.0.lock().unwrap().comments.clone();
        let at = Some(t0() + Duration::hours(7));
        Ok(vec![RemoteMedia {
            id: "m1".into(),
            url: "https://social.example/m1".into(),
            created_at: Some(t0()),
            comments: comments
                .into_iter()
                .map(|id| RemoteComment {
                    id,
                    text: "price?".into(),
                    author: Some("ann".into()),
                    author_id: Some("7".into()),
                    created_at: at,
                    parent_id: None,
                    own: false,
                })
                .collect(),
        }])
    }
    async fn reply_to_comment(
        &self,
        _: &providers::ProviderContext,
        _: &providers::Secrets,
        id: &str,
        _: &str,
    ) -> Result<String, CommentError> {
        self.0.lock().unwrap().replies.push(id.into());
        Ok(format!("re-{id}"))
    }
}

type Shared = std::sync::Arc<std::sync::Mutex<Crowd>>;

fn social_env(crowd: &Shared) -> Env {
    let dir = tempfile::tempdir().unwrap();
    let clock = MockClock::new(t0());
    let mock = std::sync::Arc::new(providers::mock::MockProvider::new());
    let mut registry = ProviderRegistry::new();
    registry.register(mock.clone());
    registry.register(std::sync::Arc::new(Social(crowd.clone())));
    let options = DandipostOptions {
        clock: std::sync::Arc::new(clock.clone()),
        secrets: Box::new(FileSecretStore::new(dir.path().join("secrets.json"))),
        registry,
        config: SchedulerConfig::default(),
    };
    let dandipost = Dandipost::open_with(dir.path(), options).unwrap();
    Env {
        dandipost,
        mock,
        clock,
        dir,
    }
}

/// Work with a published post, a like rule and a comment rule; Home joined.
async fn busy(net: &Net, crowd: &Shared) -> (Env, Env, Channel) {
    let a = social_env(crowd);
    let ch = a
        .dandipost
        .add_channel("social", Fields::new())
        .await
        .unwrap();
    let rule = PlugRuleInput {
        channel_id: ch.id.clone(),
        plug: PlugKind::Repost,
        likes: 10,
        text: None,
        enabled: None,
    };
    a.dandipost.save_plug_rule(rule).await.unwrap();
    let rule = ReplyRuleInput {
        id: None,
        channel_id: ch.id.clone(),
        keywords: vec!["price".into()],
        reply: "It is 5.".into(),
        enabled: None,
    };
    a.dandipost.save_reply_rule(rule).await.unwrap();
    let new = NewPost {
        channel_ids: vec![ch.id.clone()],
        content: "look".into(),
        mode: PostMode::Now,
        ..Default::default()
    };
    a.dandipost.create_post(new).await.unwrap();
    a.dandipost.tick().await.unwrap();
    net.turn_on(&a, "Work").await;
    sync(&a).await;
    turn(&a).await;
    let b = net.join_as(social_env(crowd), "Home").await;
    (a, b, ch)
}

async fn automatic(e: &Env) {
    e.dandipost.poll_feeds().await.unwrap();
    e.dandipost.run_plugs_once().await.unwrap();
    e.dandipost.run_replies_once().await.unwrap();
}

#[tokio::test]
async fn a_new_sender_does_not_repeat_what_the_old_one_did() {
    need_node!();
    let net = Net::new().await;
    let crowd = Shared::default();
    let (a, b, ch) = busy(&net, &crowd).await;
    let server = site(&["old"]).await;
    add_feed(&a.dandipost, &server, &ch.id).await;
    // Work and Home have both answered before, so both know the channel.
    let at = |m: i64| t0() + Duration::hours(7) + Duration::minutes(m);
    net.time(&[&a, &b], at(0)).await;
    turn(&a).await;
    automatic(&a).await;
    sync(&a).await;
    sync(&b).await;
    turn(&b).await;

    serve(&server, &["new", "old"]).await;
    crowd.lock().unwrap().likes = 50;
    crowd.lock().unwrap().comments = vec!["c1".into()];
    net.time(&[&a, &b], at(6 * 60)).await;
    turn(&a).await;
    // Home isn't the sender: it does none of it.
    automatic(&b).await;
    assert_eq!(crowd.lock().unwrap().replies.len(), 0);
    automatic(&a).await;
    let done = || {
        let c = crowd.lock().unwrap();
        (c.reposts, c.replies.clone())
    };
    assert_eq!(done(), (1, vec!["c1".to_string()]));
    assert_eq!(titled(&a, "new").await, 1);

    // Work is switched off before it says so. Home takes over.
    for m in [4, 16, 60] {
        net.time(&[&b], at(6 * 60 + m)).await;
        turn(&b).await;
        automatic(&b).await;
    }
    assert_eq!(done(), (1, vec!["c1".to_string()]));
    assert_eq!(titled(&b, "new").await, 0);
    // A comment made since is answered, by Home.
    crowd.lock().unwrap().comments.push("c2".into());
    net.time(&[&a, &b], at(6 * 60 + 80)).await;
    turn(&b).await;
    automatic(&b).await;
    assert_eq!(done().1, ["c1", "c2"]);

    // Work is back: everything it did shows at home, once.
    for e in [&a, &b, &a] {
        sync(e).await;
        automatic(e).await;
    }
    assert_eq!(done(), (1, vec!["c1".into(), "c2".into()]));
    for e in [&a, &b] {
        assert_eq!(titled(e, "new").await, 1);
        let q = ReplyQuery {
            channel_id: Some(ch.id.clone()),
            ..Default::default()
        };
        let acts = e.dandipost.reply_activity(&q).unwrap();
        assert!(acts.iter().all(|r| r.state == ReplyState::Done), "{acts:?}");
        assert_eq!(acts.len(), 2);
    }

    // Work is there, but Home does it.
    let last = at(6 * 60 + 100);
    crowd.lock().unwrap().comments.push("c3".into());
    net.time(&[&a, &b], last).await;
    turn(&b).await;
    turn(&a).await;
    automatic(&a).await;
    assert_eq!(done().1, ["c1", "c2"]);
    automatic(&b).await;
    assert_eq!(done().1, ["c1", "c2", "c3"]);
    // Work takes over: what is there by then counts as seen.
    crowd.lock().unwrap().comments.push("c4".into());
    for m in [4, 20] {
        net.time(&[&a], last + Duration::minutes(m)).await;
        turn(&a).await;
        automatic(&a).await;
    }
    assert_eq!(done().1, ["c1", "c2", "c3"]);
    // Work's clock stands still while it sleeps: awake, it takes itself for
    // the sender, but Home has answered.
    crowd.lock().unwrap().comments.push("c5".into());
    for m in [40, 60] {
        net.time(&[&b], last + Duration::minutes(m)).await;
        turn(&b).await;
        automatic(&b).await;
        crowd.lock().unwrap().comments.push(format!("late{m}"));
    }
    net.time(&[&b], last + Duration::minutes(80)).await;
    turn(&b).await;
    automatic(&b).await;
    let answered = done().1;
    assert!(answered.contains(&"late40".to_string()), "{answered:?}");
    a.clock.set(last + Duration::minutes(20));
    look_at_comments_now(&a);
    automatic(&a).await;
    assert_eq!(done().1, answered);
}

#[tokio::test]
async fn another_accounts_repost_waits_for_its_sign_in() {
    need_node!();
    let net = Net::new().await;
    let crowd = Shared::default();
    let (a, b, ch) = busy(&net, &crowd).await;
    let other = reposted_later(&a, &ch).await;
    sync(&b).await;
    drop(a);
    let store = FileSecretStore::new(b.dir.path().join("secrets.json"));
    let sign_in = store.get(&other.id).unwrap().unwrap();
    store.delete(&other.id).unwrap();
    for (minutes, reposts) in [(61, 0), (95, 1)] {
        net.time(&[&b], t0() + Duration::minutes(minutes)).await;
        turn(&b).await;
        b.dandipost.run_plugs_once().await.unwrap();
        assert_eq!(crowd.lock().unwrap().reposts, reposts);
        let other = b.dandipost.get_channel(&other.id).await.unwrap();
        assert!(!other.needs_reconnect);
        store.set(&other.id, &sign_in).unwrap();
    }
}

/// The next look at the comments is due.
fn look_at_comments_now(e: &Env) {
    dandipost_core::db::open(&e.dir.path().join("dandipost.db"))
        .unwrap()
        .execute("UPDATE reply_channels SET next_check_at = NULL", [])
        .unwrap();
}

/// A post of `ch` that another account, which this makes, reposts after an
/// hour.
async fn reposted_later(a: &Env, ch: &Channel) -> Channel {
    let mut second = Fields::new();
    second.insert("id".into(), json!("s2"));
    let other = a.dandipost.add_channel("social", second).await.unwrap();
    let plugs =
        json!({ "plugs": [{ "plug": "repost", "channelIds": [other.id], "delayMinutes": 60 }] });
    let settings = ChannelOverride {
        content: None,
        settings: Some(plugs),
    };
    let new = NewPost {
        channel_ids: vec![ch.id.clone()],
        content: "look again".into(),
        per_channel: [(ch.id.clone(), settings)].into(),
        mode: PostMode::Now,
        ..Default::default()
    };
    a.dandipost.create_post(new).await.unwrap();
    a.dandipost.tick().await.unwrap();
    a.dandipost.run_plugs_once().await.unwrap();
    sync(a).await;
    other
}

#[tokio::test]
async fn another_accounts_repost_is_made_once() {
    need_node!();
    let net = Net::new().await;
    let crowd = Shared::default();
    let (a, b, ch) = busy(&net, &crowd).await;
    reposted_later(&a, &ch).await;
    sync(&b).await;
    // Work reposts it and is switched off before it says so.
    net.time(&[&a, &b], t0() + Duration::minutes(61)).await;
    turn(&a).await;
    a.dandipost.run_plugs_once().await.unwrap();
    assert_eq!(crowd.lock().unwrap().reposts, 1);
    net.time(&[&a, &b], t0() + Duration::minutes(65)).await;
    turn(&b).await;
    for _ in 0..2 {
        b.dandipost.run_plugs_once().await.unwrap();
    }
    assert_eq!(crowd.lock().unwrap().reposts, 1);
}

#[tokio::test]
async fn nothing_automatic_happens_offline() {
    need_node!();
    let net = Net::new().await;
    let crowd = Shared::default();
    let (a, _b, ch) = busy(&net, &crowd).await;
    let server = site(&["old"]).await;
    add_feed(&a.dandipost, &server, &ch.id).await;
    net.time(&[&a], t0() + Duration::hours(7)).await;
    automatic(&a).await;
    serve(&server, &["new", "old"]).await;
    crowd.lock().unwrap().likes = 50;
    crowd.lock().unwrap().comments = vec!["c1".into()];
    net.time(&[&a], t0() + Duration::hours(14)).await;
    a.dandipost
        .relay_attach("http://127.0.0.1:9", &b64(&[3u8; 32]), &b64(&[4u8; 32]))
        .await
        .unwrap();
    automatic(&a).await;
    assert_eq!(crowd.lock().unwrap().reposts, 0);
    assert!(crowd.lock().unwrap().replies.is_empty());
    assert_eq!(titled(&a, "new").await, 0);
    // Online again: all of it, nothing forgotten.
    net.reach(&a).await;
    automatic(&a).await;
    assert_eq!(crowd.lock().unwrap().reposts, 1);
    assert_eq!(crowd.lock().unwrap().replies, ["c1"]);
    assert_eq!(titled(&a, "new").await, 1);
}

#[tokio::test]
async fn a_channel_to_reconnect_is_told_on_one_computer() {
    need_node!();
    let net = Net::new().await;
    let (a, b, p) = two(&net).await;
    turn(&b).await;
    // The first call remembers how things are.
    for e in [&a, &b] {
        assert!(
            e.dandipost
                .collect_notice_events()
                .await
                .unwrap()
                .is_empty()
        );
        // The platform says so to both, when each sends something.
        e.mock
            .fail_next(providers::ProviderError::Disconnected("no".into()));
        let now = NewPost {
            channel_ids: vec![p.channel_id.clone()],
            content: "now".into(),
            mode: PostMode::Now,
            ..Default::default()
        };
        e.dandipost.create_post(now).await.unwrap();
        e.dandipost.tick().await.unwrap();
    }
    let told = async |e: &Env| {
        let all = e.dandipost.collect_notice_events().await.unwrap();
        let of = |k| all.iter().filter(|n| n.kind == k).count();
        (of(NoticeKind::Reconnect), of(NoticeKind::Failed))
    };
    // What a computer did itself, it tells itself. The rest waits until it
    // is known who tells it.
    net.time(&[&a, &b], t0() + Duration::minutes(2)).await;
    assert_eq!(told(&a).await, (0, 1));
    turn(&a).await;
    turn(&b).await;
    assert_eq!((told(&a).await, told(&b).await), ((1, 0), (0, 1)));
    // Home becomes the sender: that news is old.
    net.time(&[&b], t0() + Duration::minutes(6)).await;
    assert_eq!(told(&b).await, (0, 0), "not known who tells");
    turn(&b).await;
    assert_eq!(told(&b).await, (0, 0));
}

#[tokio::test]
async fn a_late_post_is_told_on_one_computer() {
    need_node!();
    let net = Net::new().await;
    let (a, b, _p) = two(&net).await;
    for e in [&a, &b] {
        assert!(
            e.dandipost
                .collect_notice_events()
                .await
                .unwrap()
                .is_empty()
        );
    }
    // Both were off when it was due.
    net.time(&[&a, &b], due() + Duration::hours(1)).await;
    let told = async |e: &Env| {
        let all = e.dandipost.collect_notice_events().await.unwrap();
        let of = |n: &&NoticeEvent| n.kind == NoticeKind::Attention;
        all.iter().filter(of).count()
    };
    assert_eq!((told(&a).await, told(&b).await), (0, 0), "not yet");
    turn(&a).await;
    turn(&b).await;
    assert_eq!((told(&a).await, told(&b).await), (1, 0));
}

#[tokio::test]
async fn an_action_the_relay_didnt_answer_about_waits() {
    need_node!();
    let net = Net::new().await;
    let crowd = Shared::default();
    let (a, _b, ch) = busy(&net, &crowd).await;
    let server = site(&["old"]).await;
    add_feed(&a.dandipost, &server, &ch.id).await;
    let at = t0() + Duration::hours(7);
    net.time(&[&a], at).await;
    turn(&a).await;
    automatic(&a).await;
    serve(&server, &["new", "old"]).await;
    crowd.lock().unwrap().likes = 50;
    crowd.lock().unwrap().comments = vec!["c1".into()];
    net.time(&[&a], at + Duration::hours(7)).await;
    turn(&a).await;
    // It is the sender, and every request for a claim fails on the way.
    let lost = json!({ "path": "/v1/claims/auto", "device": device(&a).await, "lost": true });
    control(&net.w, "/__stall", lost).await;
    automatic(&a).await;
    {
        let c = crowd.lock().unwrap();
        assert_eq!((c.reposts, c.replies.len()), (0, 0));
    }
    assert_eq!(titled(&a, "new").await, 0);
    wake(&net).await;
    net.time(&[&a], at + Duration::hours(7) + Duration::minutes(1))
        .await;
    automatic(&a).await;
    {
        let c = crowd.lock().unwrap();
        assert_eq!((c.reposts, c.replies.len()), (1, 1));
    }
    assert_eq!(titled(&a, "new").await, 1);
}

// ---------------------------------------------------------------- sign-ins

impl Pc {
    /// Something that needs a sign-in that works.
    async fn uses(&self, channel: &str) -> Result<Value> {
        let tool = self
            .dandipost
            .run_provider_tool(channel, "boards", json!({}));
        tool.await
    }

    async fn signed_in(&self, channel: &str) -> bool {
        !self
            .dandipost
            .get_channel(channel)
            .await
            .unwrap()
            .needs_reconnect
    }

    async fn device(&self) -> String {
        let s = self.dandipost.sync_status().await.unwrap();
        s.devices.into_iter().find(|d| d.this_computer).unwrap().id
    }
}

/// Work has renewed the sign-in and sleeps before it shares it.
async fn renewing(r: &Relayed) -> tokio::task::JoinHandle<Result<Value>> {
    let stall = json!({ "path": "/v1/sync/push", "device": r.a.device().await });
    control(&r.net.w, "/__stall", stall).await;
    let (dandipost, ch) = (r.a.dandipost.clone(), r.post.channel_id.clone());
    let work =
        tokio::spawn(async move { dandipost.run_provider_tool(&ch, "boards", json!({})).await });
    let renewed = || {
        let s = secret(r.a.dir.path(), &r.post.channel_id).unwrap();
        s["refreshToken"] == json!(r.platform.state.lock().unwrap().refresh)
    };
    for _ in 0..400 {
        if r.platform.refreshes() == 1 && renewed() {
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            return work;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    panic!("it never renewed the sign-in");
}

#[tokio::test]
async fn a_sign_in_renewed_on_one_computer_works_on_the_other() {
    need_node!();
    let r = Relayed::with_post(vec![]).await;
    let ch = &r.post.channel_id;
    // The refresh tokens work once each.
    r.time(t0() + Duration::minutes(58)).await;
    r.a.uses(ch).await.unwrap();
    assert_eq!(r.platform.refreshes(), 1);
    // Home hears of it when it needs it.
    r.b.uses(ch).await.unwrap();
    assert_eq!(r.platform.refreshes(), 1);
    r.time(t0() + Duration::minutes(118)).await;
    r.b.uses(ch).await.unwrap();
    assert_eq!(r.platform.refreshes(), 2);
    r.a.uses(ch).await.unwrap();
    assert_eq!(r.platform.refreshes(), 2);
    assert!(r.a.signed_in(ch).await && r.b.signed_in(ch).await);
    // Nobody ever tried one that was used up: some platforms end the whole
    // sign-in then.
    let forms = r.platform.state.lock().unwrap().token_forms.clone();
    let renewals = |f: &&std::collections::HashMap<String, String>| {
        f.get("grant_type").is_some_and(|g| g == "refresh_token")
    };
    assert_eq!(forms.iter().filter(renewals).count(), 2);
}

#[tokio::test]
async fn a_hand_over_that_fails_gives_the_sign_in_back() {
    need_node!();
    let r = Relayed::with_post(vec![]).await;
    let ch = &r.post.channel_id;
    let post = thread_at(&r.a, ch, "later", t0() + Duration::minutes(40)).await;
    r.a.turn().await;
    r.b.turn().await;
    let fail = json!({ "path": "/v1/hold", "device": r.a.device().await, "fail": true });
    control(&r.net.w, "/__stall", fail).await;
    let _ = r.a.dandipost.relay_sync().await;
    assert_ne!(r.a.at(&post).await, held());
    // Home doesn't have to wait until Work's time is up.
    r.platform.expire_access();
    r.b.uses(ch).await.unwrap();
    assert_eq!(r.platform.refreshes(), 1);
    // Work's next try takes the new one along.
    wake(&r.net).await;
    r.a.turn().await;
    r.a.dandipost.relay_sync().await.unwrap();
    assert_eq!(r.a.at(&post).await, held());
    r.time(t0() + Duration::minutes(41)).await;
    r.relay_runs().await;
    assert_eq!(r.sent(), ["later"]);
    assert_eq!(r.platform.refreshes(), 1);
}

#[tokio::test]
async fn a_renewal_that_wasnt_shared_isnt_called_shared() {
    need_node!();
    let r = Relayed::with_post(vec![]).await;
    let ch = &r.post.channel_id;
    // Home has a newer Dandipost: Work sends nothing any more.
    r.b.dandipost
        .sync_set_format(dandipost_core::sync::SYNC_FORMAT + 1);
    r.b.edit(&r.post.id, "newer").await.unwrap();
    r.b.turn().await;
    let _ = r.a.dandipost.sync_turn().await;
    r.platform.expire_access();
    r.a.uses(ch).await.unwrap();
    assert_eq!(r.platform.refreshes(), 1);
    r.time(t0() + Duration::minutes(4)).await;
    let refused = r.b.uses(ch).await.unwrap_err().to_string();
    assert!(refused.contains("Another computer"), "{refused}");
    assert!(r.b.signed_in(ch).await);
}

#[tokio::test]
async fn two_computers_never_renew_the_same_channel() {
    need_node!();
    let r = Relayed::with_post(vec![]).await;
    let ch = &r.post.channel_id;
    r.platform.state.lock().unwrap().refresh_delay_ms = 300;
    r.time(t0() + Duration::minutes(58)).await;
    let (x, y) = tokio::join!(r.a.uses(ch), r.b.uses(ch));
    x.unwrap();
    y.unwrap();
    assert_eq!(r.platform.refreshes(), 1);
}

#[tokio::test]
async fn a_sign_in_renewed_by_a_computer_that_went_quiet_isnt_given_up() {
    need_node!();
    let r = Relayed::with_post(vec![]).await;
    let ch = r.post.channel_id.clone();
    r.time(t0() + Duration::minutes(58)).await;
    // Work renews it and falls asleep before it can say so.
    let work = renewing(&r).await;
    worker_time(&r.net.w, t0() + Duration::minutes(62)).await;
    r.b.clock.set(t0() + Duration::minutes(62));
    // Refused at home. That doesn't mean the person has to sign in again.
    let refused = r.b.uses(&ch).await.unwrap_err().to_string();
    assert!(refused.contains("Another computer"), "{refused}");
    assert!(r.b.signed_in(&ch).await);
    let again = r.b.uses(&ch).await.unwrap_err().to_string();
    assert!(again.contains("Another computer"), "{again}");
    wake(&r.net).await;
    work.await.unwrap().unwrap();
    r.b.uses(&ch).await.unwrap();
    assert_eq!(r.platform.refreshes(), 1);
}

#[tokio::test]
async fn signing_in_again_ends_the_wait_for_a_lost_renewal() {
    need_node!();
    let r = Relayed::with_post(vec![]).await;
    let ch = &r.post.channel_id;
    // Work renews it, and is gone before it can say so.
    r.platform.expire_access();
    renewing(&r).await.abort();
    r.time(t0() + Duration::minutes(4)).await;
    r.b.turn().await;
    // Nothing goes to the relay with a sign-in that may be used up.
    let post = thread_at(&r.b, ch, "later", t0() + Duration::minutes(40)).await;
    r.b.turn().await;
    r.b.dandipost.relay_sync().await.unwrap();
    assert_eq!(r.b.at(&post).await, (None, PostStatus::Scheduled));
    r.b.clock.advance(Duration::milliseconds(5));
    let again = r.platform.connect(&r.b.dandipost).await;
    assert_eq!(&again.id, ch);
    r.b.turn().await;
    r.b.dandipost.relay_sync().await.unwrap();
    assert_eq!(r.b.at(&post).await, held());
    // Work gets the new sign-in.
    r.a.turn().await;
    r.time(t0() + Duration::minutes(50)).await;
    r.a.uses(ch).await.unwrap();
    assert_eq!(r.platform.refreshes(), 1);
}

#[tokio::test]
async fn the_relays_sign_in_isnt_taken_while_another_computers_post_needs_it() {
    need_node!();
    let r = Relayed::new().await;
    let ch = &r.post.channel_id;
    // Work hands over another post; Home has heard of the sign-in only.
    let second = thread_at(&r.a, ch, "second", t0() + Duration::minutes(90)).await;
    r.a.dandipost.relay_sync().await.unwrap();
    r.time(due()).await;
    r.relay_runs().await;
    r.b.dandipost.relay_sync().await.unwrap();
    assert_eq!(r.b.at(&r.post.id).await, (None, PostStatus::Published));
    // The relay renewed it, and Home can use that without taking it away.
    r.a.turn().await;
    r.b.turn().await;
    r.b.uses(ch).await.unwrap();
    assert_eq!(r.b.at(&second).await, held());
    r.time(t0() + Duration::minutes(91)).await;
    r.relay_runs().await;
    assert_eq!(r.sent(), ["hello", "second"]);
    r.a.dandipost.relay_sync().await.unwrap();
    assert_eq!(r.a.at(&second).await, (None, PostStatus::Published));
}

#[tokio::test]
async fn a_renewal_that_couldnt_be_shared_is_shared_later() {
    need_node!();
    let r = Relayed::with_post(vec![]).await;
    let ch = &r.post.channel_id;
    r.time(t0() + Duration::minutes(58)).await;
    let lost = json!({ "path": "/v1/sync/push", "device": r.a.device().await, "lost": true });
    control(&r.net.w, "/__stall", lost).await;
    r.a.uses(ch).await.unwrap();
    wake(&r.net).await;
    r.a.turn().await;
    // Nothing is left to wait for.
    assert!(!stored(&r.net.w).await.contains(":lease:"));
    r.b.uses(ch).await.unwrap();
    assert_eq!(r.platform.refreshes(), 1);
}

#[tokio::test]
async fn a_dead_sign_in_is_said_on_both_computers() {
    need_node!();
    let r = Relayed::with_post(vec![]).await;
    let ch = &r.post.channel_id;
    r.time(due()).await;
    r.b.turn().await;
    r.platform.state.lock().unwrap().refresh_ok = false;
    r.b.dandipost.tick().await.unwrap();
    assert!(!r.b.signed_in(ch).await);
    r.b.turn().await;
    r.a.turn().await;
    assert!(!r.a.signed_in(ch).await);
}

#[tokio::test]
async fn a_sign_in_comes_back_from_the_relay_to_whichever_computer_needs_it() {
    need_node!();
    let r = Relayed::new().await;
    let ch = &r.post.channel_id;
    // Work handed the post over, with the sign-in. Work is off.
    r.time(t0() + Duration::minutes(56)).await;
    r.b.uses(ch).await.unwrap();
    assert_eq!(r.platform.refreshes(), 1);
    assert_eq!(r.b.at(&r.post.id).await, (None, PostStatus::Scheduled));
    // The relay has nothing left to renew or send.
    r.relay_runs().await;
    assert!(!stored(&r.net.w).await.contains("lease:"));
    r.a.turn().await;
    r.a.uses(ch).await.unwrap();
    // The next post goes there with the sign-in as it is now.
    let post = thread_at(&r.a, ch, "later", t0() + Duration::hours(2)).await;
    r.a.turn().await;
    r.a.dandipost.relay_sync().await.unwrap();
    assert_eq!(r.a.at(&post).await, held());
    r.time(t0() + Duration::hours(2) + Duration::seconds(5))
        .await;
    r.relay_runs().await;
    assert_eq!(r.sent(), ["later"]);
    assert_eq!(r.platform.refreshes(), 2);
}

/// A post the relay sends (a thread: the platform can't hold it itself).
async fn thread_at(pc: &Pc, channel: &str, text: &str, at: DateTime<Utc>) -> String {
    let settings = ChannelOverride {
        content: None,
        settings: Some(json!({"visibility": "public"})),
    };
    let new = NewPost {
        channel_ids: vec![channel.into()],
        content: text.into(),
        thread: a_reply(),
        per_channel: [(channel.to_string(), settings)].into(),
        publish_at: Some(at),
        mode: PostMode::Schedule,
        ..Default::default()
    };
    pc.dandipost.create_post(new).await.unwrap().remove(0).id
}

#[tokio::test]
async fn a_sign_in_the_relay_renewed_reaches_both_computers() {
    need_node!();
    for work_first in [true, false] {
        let r = Relayed::new().await;
        let ch = &r.post.channel_id;
        r.time(due()).await;
        r.relay_runs().await;
        assert_eq!((r.sent().len(), r.platform.refreshes()), (1, 1));
        // Whichever hears it first; the other one only syncs.
        let (first, other) = if work_first {
            (&r.a, &r.b)
        } else {
            (&r.b, &r.a)
        };
        first.dandipost.relay_sync().await.unwrap();
        first.uses(ch).await.unwrap();
        first.turn().await;
        other.uses(ch).await.unwrap();
        other.dandipost.relay_sync().await.unwrap();
        other.uses(ch).await.unwrap();
        assert_eq!(r.platform.refreshes(), 1);
        // And it is the computers' to renew from now on.
        r.time(due() + Duration::hours(1)).await;
        other.uses(ch).await.unwrap();
        first.uses(ch).await.unwrap();
        assert_eq!(r.platform.refreshes(), 2);
    }
}

#[tokio::test]
async fn posts_handed_over_by_two_computers_use_one_sign_in() {
    need_node!();
    let r = Relayed::new().await;
    let ch = &r.post.channel_id;
    // Home takes over and hands over another post.
    r.time(t0() + Duration::minutes(4)).await;
    r.b.turn().await;
    let at = t0() + Duration::minutes(70);
    let second = thread_at(&r.b, ch, "second", at).await;
    r.b.turn().await;
    r.b.dandipost.relay_sync().await.unwrap();
    assert_eq!(r.b.at(&second).await, held());
    assert_eq!(r.b.at(&r.post.id).await, held());
    for t in [due(), at + Duration::seconds(5)] {
        r.time(t).await;
        r.relay_runs().await;
    }
    assert_eq!(r.sent(), ["hello", "second"]);
    assert_eq!(r.platform.refreshes(), 1);
    // Work, which thinks that it gave the sign-in away, hears of both.
    r.a.turn().await;
    r.a.dandipost.relay_sync().await.unwrap();
    r.a.uses(ch).await.unwrap();
    assert_eq!(r.platform.refreshes(), 1);
}

/// What `e` keeps under `name`.
fn secret(dir: &std::path::Path, name: &str) -> Option<Value> {
    let s = FileSecretStore::new(dir.join("secrets.json"));
    s.get(name).unwrap().map(Value::Object)
}

#[tokio::test]
async fn secrets_reach_the_other_computer_encrypted() {
    need_node!();
    let net = Net::new().await;
    let a = net.first("Work").await;
    sync(&a).await;
    let b = net.join("Home").await;
    // All of it saved after sync was turned on.
    let ch = a.channel("Shop").await;
    let hook = WebhookInput {
        name: "Receiver".into(),
        url: "https://example.com/hook".into(),
        events: vec![WebhookEvent::PostPublished],
        secret: Some("hook-secret-text".into()),
        ..Default::default()
    };
    let hook = a.dandipost.save_webhook(hook).await.unwrap();
    let bucket = BucketConfig {
        endpoint: "https://bucket.example.com".into(),
        bucket: "pictures".into(),
        region: "auto".into(),
        access_key_id: "bucket-id".into(),
        secret_access_key: "bucket-secret-text".into(),
        ..Default::default()
    };
    a.dandipost.set_media_bucket(bucket).await.unwrap();
    let short: dandipost_core::ShortenerInput =
        serde_json::from_value(json!({ "service": "dub", "apiKey": "short-secret-text" })).unwrap();
    a.dandipost.set_link_shortener(short).unwrap();
    let rev = |e: &Env| {
        let c = dandipost_core::db::open(&e.dir.path().join("dandipost.db")).unwrap();
        c.query_row(
            "SELECT value FROM settings WHERE key = 'media_bucket_rev'",
            [],
            |r| r.get::<_, String>(0),
        )
        .ok()
    };
    assert_eq!(rev(&b), None);
    sync(&a).await;
    sync(&b).await;
    let names = [
        ch.id.clone(),
        format!("webhook-secret-{}", hook.id),
        "media-bucket".into(),
        "link-shortener".into(),
    ];
    for name in &names {
        let there = secret(a.dir.path(), name);
        assert!(there.is_some(), "{name}");
        assert_eq!(secret(b.dir.path(), name), there, "{name}");
    }
    // Home looks at the new bucket.
    assert!(rev(&b).is_some());
    let at_relay = stored(&net.w).await;
    for text in [
        "hook-secret-text",
        "bucket-secret-text",
        "short-secret-text",
    ] {
        assert!(!at_relay.contains(text), "{text}");
        assert!(!at_relay.contains(&b64(text.as_bytes())), "{text}");
    }
    // And they go with what they belong to.
    a.clock.advance(Duration::milliseconds(5));
    a.dandipost.remove_webhook(&hook.id).await.unwrap();
    a.dandipost.clear_media_bucket().await.unwrap();
    a.dandipost.clear_link_shortener().unwrap();
    a.dandipost.disconnect_channel(&ch.id).await.unwrap();
    sync(&a).await;
    sync(&b).await;
    for name in &names {
        assert_eq!(secret(b.dir.path(), name), None, "{name}");
    }
}

#[tokio::test]
async fn a_sign_in_that_hasnt_arrived_yet_is_waited_for() {
    need_node!();
    let net = Net::new().await;
    let (a, b, p) = two(&net).await;
    drop(a);
    let store = FileSecretStore::new(b.dir.path().join("secrets.json"));
    let sign_in = store.get(&p.channel_id).unwrap().unwrap();
    store.delete(&p.channel_id).unwrap();
    net.time(&[&b], due()).await;
    turn(&b).await;
    b.dandipost.tick().await.unwrap();
    assert_eq!(status(&b, &p.id).await, PostStatus::Scheduled);
    let ch = b.dandipost.get_channel(&p.channel_id).await.unwrap();
    assert!(!ch.needs_reconnect);
    store.set(&p.channel_id, &sign_in).unwrap();
    net.time(&[&b], due() + Duration::minutes(10)).await;
    turn(&b).await;
    b.dandipost.tick().await.unwrap();
    assert_eq!(status(&b, &p.id).await, PostStatus::Published);
}

#[tokio::test]
async fn automatic_work_waits_for_a_sign_in_too() {
    need_node!();
    let net = Net::new().await;
    let crowd = Shared::default();
    let (a, b, ch) = busy(&net, &crowd).await;
    sync(&b).await;
    drop(a);
    let store = FileSecretStore::new(b.dir.path().join("secrets.json"));
    let sign_in = store.get(&ch.id).unwrap().unwrap();
    store.delete(&ch.id).unwrap();
    crowd.lock().unwrap().likes = 50;
    let at = t0() + Duration::hours(7);
    net.time(&[&b], at).await;
    turn(&b).await;
    automatic(&b).await;
    assert!(
        !b.dandipost
            .get_channel(&ch.id)
            .await
            .unwrap()
            .needs_reconnect
    );
    assert_eq!(crowd.lock().unwrap().reposts, 0);
    store.set(&ch.id, &sign_in).unwrap();
    net.time(&[&b], at + Duration::hours(7)).await;
    turn(&b).await;
    automatic(&b).await;
    assert_eq!(crowd.lock().unwrap().reposts, 1);
}

// ------------------------------------------------- turning on and joining

/// A computer with a relay and a bucket, ready to turn sync on.
async fn ready(net: &Net) -> Env {
    let e = env();
    make_ready(net, &e).await;
    e
}

async fn make_ready(net: &Net, e: &Env) {
    set_up(net, e).await;
    let mut cf = providers::Secrets::new();
    cf.insert("token".into(), json!("cloudflare-token"));
    cf.insert("accountId".into(), json!("acc"));
    cf.insert("api".into(), json!(format!("{}/__cf", net.w.url)));
    FileSecretStore::new(e.dir.path().join("secrets.json"))
        .set("relay-cloudflare", &cf)
        .unwrap();
}

async fn set_up(net: &Net, e: &Env) {
    let bucket = common::worker::r2_bucket();
    e.dandipost.set_media_bucket(bucket.clone()).await.unwrap();
    net.reach(e).await;
    e.dandipost
        .relay_record_deploy_for_tests(Some(&bucket.bucket))
        .unwrap();
}

fn options(dir: &std::path::Path) -> DandipostOptions {
    let mut registry = ProviderRegistry::new();
    registry.register(std::sync::Arc::new(
        dandipost_core::providers::mock::MockProvider::new(),
    ));
    DandipostOptions {
        clock: std::sync::Arc::new(MockClock::new(t0() + Duration::seconds(1))),
        secrets: Box::new(FileSecretStore::new(dir.join("secrets.json"))),
        registry,
        config: SchedulerConfig::default(),
    }
}

#[tokio::test]
async fn joining_creates_a_new_workspace_with_everything() {
    need_node!();
    let net = Net::new().await;
    let a = ready(&net).await;
    let ch = a.channel("Shop").await;
    let p = a.schedule(&ch.id, "hello", t0() + Duration::hours(1)).await;
    let code = a.dandipost.sync_turn_on(" Work  MacBook ").await.unwrap();
    // Asking again shows the same code.
    assert_eq!(a.dandipost.sync_turn_on("x").await.unwrap(), code);
    assert_eq!(a.dandipost.sync_pairing_code().await.unwrap(), code);

    let home = tempfile::tempdir().unwrap();
    let there = Workspaces::at(home.path());
    let code = dandipost_core::sync::PairingCode::decode(&code.encode()).unwrap();
    let w = there
        .join_synced_with(&code, "Home", options)
        .await
        .unwrap();
    assert_eq!(w.name(), "Synced workspace");
    assert!(!w.current && !w.is_default);
    let b = Dandipost::open_with(&w.path, options(&w.path)).unwrap();
    assert_eq!(b.get_post(&p.id).await.unwrap().content, "hello");
    assert_eq!(b.channels().await.unwrap()[0].name, ch.name);
    let bucket = b.media_bucket().await.unwrap().unwrap().bucket;
    let relay = b.relay_status().await.unwrap();
    assert!(relay.set_up && !relay.update_available);
    assert_eq!(relay.bucket, Some(bucket));
    let s = b.sync_status().await.unwrap();
    assert_eq!((s.enabled, s.problem, s.waiting), (true, None, 0));
    let mut names: Vec<_> = s.devices.iter().map(|d| d.name.as_str()).collect();
    names.sort();
    assert_eq!(names, ["Home", "Work MacBook"]);
    // A third can join from the second, and either can update the relay.
    assert!(!code.cf_token.is_empty() && !code.data_key.is_empty());
    let mut again = b.sync_pairing_code().await.unwrap();
    again.workspace = code.workspace.clone();
    assert_eq!(again, code);
}

#[tokio::test]
async fn joining_never_touches_existing_workspaces() {
    need_node!();
    let net = Net::new().await;
    let work = tempfile::tempdir().unwrap();
    let there = Workspaces::at(work.path());
    let named = |name: &str| WorkspaceInput {
        name: name.into(),
        color: None,
        emoji: None,
    };
    let bakery = there.create(named("Bakery")).unwrap();
    let a = Dandipost::open_with(&bakery.path, options(&bakery.path)).unwrap();
    a.set_media_bucket(common::worker::r2_bucket())
        .await
        .unwrap();
    a.relay_attach(&net.w.url, &b64(&[3u8; 32]), &b64(&[4u8; 32]))
        .await
        .unwrap();
    a.relay_record_deploy_for_tests(Some("dandipost-media"))
        .unwrap();
    let code = a.sync_turn_on("Work").await.unwrap();
    assert_eq!(code.workspace, "Bakery");

    // The other computer has its own Bakery.
    let home = tempfile::tempdir().unwrap();
    let there = Workspaces::at(home.path());
    let own = there.create(named("bakery")).unwrap();
    let mine = Dandipost::open_with(&own.path, options(&own.path)).unwrap();
    let mut f = Fields::new();
    f.insert("name".into(), json!("My own"));
    mine.add_channel("mock", f).await.unwrap();
    let w = there
        .join_synced_with(&code, "Home", options)
        .await
        .unwrap();
    assert_eq!(w.name(), "Bakery 2");
    assert_ne!(w.path, own.path);
    assert_eq!(mine.channels().await.unwrap().len(), 1);
    assert!(!mine.sync_enabled().unwrap());
    assert_eq!(there.current().unwrap().name(), "Default");

    // Once is enough.
    let again = there.join_synced_with(&code, "Home", options).await;
    let again = again.unwrap_err().to_string();
    assert!(again.contains("Bakery 2"), "{again}");
    assert_eq!(there.list().unwrap().len(), 3);
}

#[tokio::test]
async fn a_join_that_fails_leaves_nothing_behind() {
    need_node!();
    let net = Net::new().await;
    let a = ready(&net).await;
    let good = a.dandipost.sync_turn_on("Work").await.unwrap();
    let home = tempfile::tempdir().unwrap();
    let there = Workspaces::at(home.path());
    let fails = async |code: &dandipost_core::sync::PairingCode| {
        let e = there.join_synced_with(code, "Home", options).await;
        let folders = std::fs::read_dir(home.path().join("workspaces"));
        assert_eq!(folders.map_or(0, |f| f.count()), 0);
        assert_eq!(there.list().unwrap().len(), 1);
        e.unwrap_err().to_string()
    };
    // The relay has other keys by now.
    let mut old = good.clone();
    old.auth_key = b64(&[9u8; 32]);
    assert!(fails(&old).await.contains("doesn't work any more"));
    // The relay is the same one, the workspace is gone from it.
    let mut gone = good.clone();
    gone.sync_id = "ffffffffffff".into();
    assert!(fails(&gone).await.contains("doesn't work any more"));
    // Nobody is there.
    let mut away = good.clone();
    away.relay_url = "http://127.0.0.1:1".into();
    assert!(fails(&away).await.contains("reach the relay"));
    // The key isn't the one it was sealed with.
    let mut other = good.clone();
    other.sync_key = SyncKey::generate();
    fails(&other).await;
    // The computers there never hear of any of it.
    turn(&a).await;
    let s = a.dandipost.sync_status().await.unwrap();
    assert_eq!(s.devices.len(), 1, "{:?}", s.devices);
    there
        .join_synced_with(&good, "Home", options)
        .await
        .unwrap();
}

#[tokio::test]
async fn turning_on_without_a_bound_bucket_names_the_missing_step() {
    need_node!();
    let net = Net::new().await;
    let e = env();
    let refused = async || {
        let why = e
            .dandipost
            .sync_turn_on("Work")
            .await
            .unwrap_err()
            .to_string();
        assert!(!e.dandipost.sync_enabled().unwrap());
        why
    };
    assert!(refused().await.contains("Set up your relay"));
    net.reach(&e).await;
    assert!(refused().await.contains("bucket first"));
    let bucket = common::worker::r2_bucket();
    e.dandipost.set_media_bucket(bucket.clone()).await.unwrap();
    // Set up before the bucket: the relay can't use it yet.
    e.dandipost.relay_record_deploy_for_tests(None).unwrap();
    assert!(refused().await.contains("Update your relay"));
    e.dandipost
        .relay_record_deploy_for_tests(Some(&bucket.bucket))
        .unwrap();
    e.dandipost.sync_turn_on("Work").await.unwrap();
    assert!(e.dandipost.sync_enabled().unwrap());
}

#[tokio::test]
async fn posts_the_relay_held_before_are_handed_over_again_under_a_claim() {
    need_node!();
    let net = Net::new().await;
    let e = OEnv::new().await;
    let ch = e.connect().await.id;
    let bucket = common::worker::r2_bucket();
    e.dandipost.set_media_bucket(bucket.clone()).await.unwrap();
    e.dandipost
        .relay_attach(&net.w.url, &b64(&[3u8; 32]), &b64(&[4u8; 32]))
        .await
        .unwrap();
    e.dandipost
        .relay_record_deploy_for_tests(Some(&bucket.bucket))
        .unwrap();
    let a = Pc {
        dandipost: e.dandipost,
        clock: e.clock,
        dir: e.dir,
    };
    let post = thread_at(&a, &ch, "hello", t0() + Duration::hours(1)).await;
    a.dandipost.relay_sync().await.unwrap();
    assert_eq!(a.at(&post).await, held());
    a.dandipost.sync_turn_on("Work").await.unwrap();
    a.turn().await;
    a.dandipost.relay_sync().await.unwrap();
    assert_eq!(a.at(&post).await, held());
    let claims = stored(&net.w).await;
    assert!(
        claims.contains("rec:claim:"),
        "the relay holds it under a claim"
    );
    worker_time(&net.w, due()).await;
    a.clock.set(due());
    control(&net.w, "/__run", json!({})).await;
    a.dandipost.relay_sync().await.unwrap();
    assert_eq!(e.platform.posts().len(), 2);
    assert_eq!(a.at(&post).await.1, PostStatus::Published);
}

#[tokio::test]
async fn sync_isnt_turned_on_while_a_post_is_going_out() {
    need_node!();
    let net = Net::new().await;
    let e = ready(&net).await;
    let wait = std::time::Duration::from_millis(400);
    e.mock.push(providers::mock::MockBehavior::Delay(wait));
    let ch = e.channel("Shop").await;
    let p = e
        .schedule(&ch.id, "hello", t0() + Duration::seconds(1))
        .await;
    e.clock.set(t0() + Duration::seconds(2));
    let sending = starts_sending(&e, &p.id, |e| e.mock.attempts() == 1).await;
    let why = e
        .dandipost
        .sync_turn_on("Work")
        .await
        .unwrap_err()
        .to_string();
    assert!(why.contains("being sent right now"), "{why}");
    assert!(!e.dandipost.sync_enabled().unwrap());
    sending.await.unwrap().unwrap();
    e.dandipost.sync_turn_on("Work").await.unwrap();
}

// ------------------------------------------------------ removing computers

/// A computer of the workspace, as `Workspaces` has it.
struct Joined {
    root: tempfile::TempDir,
    id: String,
    dandipost: Dandipost,
    clock: MockClock,
}

/// A picture of its own, by its size.
fn picture(dir: &std::path::Path, width: u32) -> std::path::PathBuf {
    let path = dir.join(format!("{width}.png"));
    image::RgbImage::new(width, 3).save(&path).unwrap();
    path
}

async fn joined(net: &Net, code: &PairingCode, name: &str) -> Joined {
    let root = tempfile::tempdir().unwrap();
    let there = Workspaces::at(root.path());
    let w = there.join_synced_with(code, name, options).await.unwrap();
    let clock = MockClock::new(t0() + Duration::seconds(1));
    let own = DandipostOptions {
        clock: std::sync::Arc::new(clock.clone()),
        ..options(&w.path)
    };
    let dandipost = Dandipost::open_with(&w.path, own).unwrap();
    dandipost.set_media_host(Some(std::sync::Arc::new(WorkerBucket {
        url: net.w.url.clone(),
    })));
    let id = w.id().to_string();
    Joined {
        root,
        id,
        dandipost,
        clock,
    }
}

impl Joined {
    fn all(&self) -> Workspaces {
        Workspaces::at(self.root.path())
    }

    async fn sync(&self) {
        self.dandipost.sync_now().await.unwrap();
    }

    /// What it says is wrong when it tries to sync.
    async fn problem(&self) -> String {
        let _ = self.dandipost.sync_now().await;
        let s = self.dandipost.sync_status().await.unwrap();
        s.problem.unwrap_or_default()
    }

    async fn edit(&self, id: &str, text: &str) {
        self.clock.advance(Duration::milliseconds(5));
        let patch = PostPatch {
            content: Some(text.into()),
            ..Default::default()
        };
        self.dandipost.update_post(id, patch).await.unwrap();
    }

    async fn text(&self, id: &str) -> String {
        self.dandipost.get_post(id).await.unwrap().content
    }
}

/// The id of the computer called `name`.
async fn id_of(dandipost: &Dandipost, name: &str) -> String {
    let all = dandipost.sync_status().await.unwrap().devices;
    all.into_iter().find(|d| d.name == name).unwrap().id
}

async fn names(dandipost: &Dandipost) -> Vec<String> {
    let all = dandipost.sync_status().await.unwrap().devices;
    let mut names: Vec<_> = all.into_iter().map(|d| d.name).collect();
    names.sort();
    names
}

/// The keys the relay's Worker is asked with.
fn auth_key(dir: &std::path::Path) -> String {
    let relay = secret(dir, "relay").unwrap();
    relay["authKey"].as_str().unwrap().to_string()
}

#[tokio::test]
async fn a_removed_computer_can_no_longer_pull() {
    need_node!();
    let net = Net::new().await;
    let a = ready(&net).await;
    let ch = a.channel("Shop").await;
    let p = draft(&a, &ch.id, "one").await;
    let due = a.schedule(&ch.id, "due", t0() + Duration::hours(1)).await;
    let code = a.dandipost.sync_turn_on("Work").await.unwrap();
    let laptop = joined(&net, &code, "Laptop").await;
    sync(&a).await;
    let before = auth_key(a.dir.path());

    let gone = id_of(&a.dandipost, "Laptop").await;
    let steps = a.dandipost.sync_remove_lost(&gone).await.unwrap();
    assert_eq!(steps.computer, "Laptop");
    assert!(steps.waiting.is_empty(), "{:?}", steps.waiting);
    assert_ne!(auth_key(a.dir.path()), before);
    edit(&a, &p.id, "after").await;
    sync(&a).await;
    assert_eq!(names(&a.dandipost).await, ["Work"]);

    let why = laptop.problem().await;
    assert!(why.contains("keys were changed"), "{why}");
    assert_eq!(laptop.text(&p.id).await, "one");
    // The relay itself turns it away.
    let ep = dandipost_core::relay::client::RelayEndpoint {
        url: net.w.url.clone(),
        auth_key: vec![3u8; 32],
    };
    let http = dandipost_core::relay::client::http_client();
    let ping =
        dandipost_core::relay::client::call(&http, &ep, "/v1/ping", &json!({}), a.clock.now())
            .await;
    assert!(ping.unwrap_err().to_string().contains("did not accept"));
    // The code it has opens nothing either, for anyone.
    let again = tempfile::tempdir().unwrap();
    let again = Workspaces::at(again.path())
        .join_synced_with(&code, "Thief", options)
        .await;
    assert!(
        again
            .unwrap_err()
            .to_string()
            .contains("doesn't work any more")
    );
    // Nor does it send.
    net.time(&[&a], t0() + Duration::hours(1)).await;
    laptop.clock.set(t0() + Duration::hours(1));
    laptop.dandipost.tick().await.unwrap();
    let status = laptop.dandipost.get_post(&due.id).await.unwrap().status;
    assert_eq!(status, PostStatus::Scheduled);
    turn(&a).await;
    a.dandipost.tick().await.unwrap();
    assert_eq!(a.post(&due.id).await.status, PostStatus::Published);
}

#[tokio::test]
async fn this_computer_isnt_removed_as_a_lost_one() {
    need_node!();
    let net = Net::new().await;
    let a = ready(&net).await;
    a.dandipost.sync_turn_on("Work").await.unwrap();
    let before = auth_key(a.dir.path());
    let why = a.dandipost.sync_remove_lost("a typo").await.unwrap_err();
    assert!(matches!(why, Error::NotFound(_)), "{why}");
    let me = id_of(&a.dandipost, "Work").await;
    let why = a
        .dandipost
        .sync_remove_lost(&me)
        .await
        .unwrap_err()
        .to_string();
    assert!(why.contains("this computer"), "{why}");
    assert_eq!(auth_key(a.dir.path()), before);
}

#[tokio::test]
async fn after_removing_a_lost_computer_the_others_rejoin_with_the_new_code() {
    need_node!();
    let net = Net::new().await;
    let a = ready(&net).await;
    let ch = a.channel("Shop").await;
    let p = draft(&a, &ch.id, "one").await;
    let q = draft(&a, &ch.id, "two").await;
    let code = a.dandipost.sync_turn_on("Work").await.unwrap();
    let home = joined(&net, &code, "Home").await;
    let _laptop = joined(&net, &code, "Laptop").await;
    sync(&a).await;
    // Edited at home, not sent yet when the keys change.
    home.edit(&p.id, "one, from home").await;

    let gone = id_of(&a.dandipost, "Laptop").await;
    let steps = a.dandipost.sync_remove_lost(&gone).await.unwrap();
    assert_eq!(steps.waiting, ["Home"]);
    edit(&a, &q.id, "two, from work").await;
    sync(&a).await;
    assert!(home.problem().await.contains("keys were changed"));

    // The new code, entered where the old one was.
    let new = a.dandipost.sync_pairing_code().await.unwrap();
    let w = home
        .all()
        .join_synced_with(&new, "ignored", options)
        .await
        .unwrap();
    assert_eq!(w.id(), home.id);
    assert_eq!(home.all().list().unwrap().len(), 2);
    home.sync().await;
    sync(&a).await;
    assert_eq!(text(&a, &p.id).await, "one, from home");
    assert_eq!(home.text(&q.id).await, "two, from work");
    assert_eq!(home.problem().await, "");
    assert_eq!(names(&a.dandipost).await, ["Home", "Work"]);
    let steps = a.dandipost.sync_lost_computer().await.unwrap().unwrap();
    assert!(steps.waiting.is_empty());
    // It is the current code now.
    let again = home.all().join_synced_with(&new, "Home", options).await;
    let again = again.unwrap_err().to_string();
    assert!(again.contains("on this computer already"), "{again}");
}

#[tokio::test]
async fn a_picture_added_while_the_keys_changed_opens_on_the_others() {
    need_node!();
    let net = Net::new().await;
    let a = ready(&net).await;
    let code = a.dandipost.sync_turn_on("Work").await.unwrap();
    let home = joined(&net, &code, "Home").await;
    let _laptop = joined(&net, &code, "Laptop").await;
    sync(&a).await;
    // The file goes up, and the connection fails before anyone hears of it.
    let file = picture(home.root.path(), 7);
    let m = home.dandipost.import_media(&file).await.unwrap();
    let id = id_of(&a.dandipost, "Home").await;
    let push = json!({ "path": "/v1/sync/push", "device": id, "fail": true });
    control(&net.w, "/__stall", push).await;
    assert!(home.dandipost.sync_now().await.is_err());
    assert_eq!(bucket_keys(&net.w).await.len(), 1);
    wake(&net).await;

    let gone = id_of(&a.dandipost, "Laptop").await;
    a.dandipost.sync_remove_lost(&gone).await.unwrap();
    // Once Work has forgotten the old key, only Home can seal it again.
    sync(&a).await;
    let _ = home.dandipost.sync_now().await;
    assert!(home.problem().await.contains("keys were changed"));

    let new = a.dandipost.sync_pairing_code().await.unwrap();
    let back = home.all().join_synced_with(&new, "Home", options).await;
    back.unwrap();
    home.sync().await;
    sync(&a).await;
    let here = a.dandipost.sync_fetch_media(&m.id).await.unwrap();
    assert_eq!(std::fs::read(here).unwrap(), std::fs::read(file).unwrap());
}

/// Cloudflare took the relay's new key, and Dandipost stopped before it noted it.
#[tokio::test]
async fn a_key_change_that_dandipost_didnt_see_the_end_of_is_noticed_later() {
    need_node!();
    let net = Net::new().await;
    let a = ready(&net).await;
    let code = a.dandipost.sync_turn_on("Work").await.unwrap();
    let _laptop = joined(&net, &code, "Laptop").await;
    sync(&a).await;
    let before = auth_key(a.dir.path());
    let gone = id_of(&a.dandipost, "Laptop").await;
    a.dandipost.sync_remove_lost(&gone).await.unwrap();
    let after = auth_key(a.dir.path());

    let store = FileSecretStore::new(a.dir.path().join("secrets.json"));
    let mut relay = store.get("relay").unwrap().unwrap();
    relay.insert("authKey".into(), json!(before));
    relay.insert("nextAuthKey".into(), json!(after));
    store.set("relay", &relay).unwrap();
    a.dandipost.sync_now().await.unwrap();
    assert_eq!(auth_key(a.dir.path()), after);
    assert_eq!(a.dandipost.sync_status().await.unwrap().problem, None);
}

#[tokio::test]
async fn a_code_that_doesnt_work_leaves_a_workspace_as_it_was() {
    need_node!();
    let net = Net::new().await;
    let a = ready(&net).await;
    let code = a.dandipost.sync_turn_on("Work").await.unwrap();
    let home = joined(&net, &code, "Home").await;
    let mut wrong = code.clone();
    wrong.auth_key = b64(&[9u8; 32]);
    let e = home.all().join_synced_with(&wrong, "Home", options).await;
    let e = e.unwrap_err().to_string();
    assert!(e.contains("doesn't work any more"), "{e}");
    assert_eq!(home.problem().await, "");
}

/// A computer that was forgotten and still has the workspace (put back from
/// a backup, say) comes back with a code.
#[tokio::test]
async fn a_removed_computer_comes_back_with_a_code() {
    need_node!();
    let net = Net::new().await;
    let a = ready(&net).await;
    let ch = a.channel("Shop").await;
    let p = draft(&a, &ch.id, "one").await;
    let q = draft(&a, &ch.id, "two").await;
    let code = a.dandipost.sync_turn_on("Work").await.unwrap();
    let home = joined(&net, &code, "Home").await;
    let gone = id_of(&home.dandipost, "Home").await;
    a.dandipost.sync_forget_device(&gone).await.unwrap();
    assert_eq!(home.problem().await, "This computer was removed from sync.");
    home.edit(&p.id, "one, from home").await;
    a.dandipost.delete_post(&q.id).await.unwrap();
    sync(&a).await;
    home.all()
        .join_synced_with(&code, "Home", options)
        .await
        .unwrap();
    home.sync().await;
    sync(&a).await;
    assert_eq!(home.problem().await, "");
    assert_eq!(text(&a, &p.id).await, "one, from home");
    assert!(home.dandipost.get_post(&q.id).await.is_err());
    assert!(a.dandipost.get_post(&q.id).await.is_err());
}

/// Every blob in the relay's store, with what it was sealed as.
async fn sealed(net: &Net, sync_id: &str) -> Vec<(String, Vec<u8>)> {
    let rows: Vec<(String, Value)> = serde_json::from_str(&stored(&net.w).await).unwrap();
    let bytes = |v: &Value| {
        let text = v.as_str().unwrap();
        base64::engine::general_purpose::STANDARD_NO_PAD
            .decode(text)
            .unwrap()
    };
    let mut out = Vec::new();
    for (k, v) in &rows {
        let Some(k) = k.strip_prefix(&format!("sync:{sync_id}:")) else {
            continue;
        };
        if let Some(id) = k.strip_prefix("dev:") {
            out.push((format!("{sync_id}/device/{id}"), bytes(&v["name"])));
        } else if k.starts_with("log:") && v["kind"] != "claim" {
            let part = |p: &str| v[p].as_str().unwrap().to_string();
            let context = format!(
                "{sync_id}/{}/{}/{}",
                part("kind"),
                part("id"),
                part("stamp")
            );
            out.push((context, bytes(&v["blob"])));
        }
    }
    out
}

#[tokio::test]
async fn the_old_sync_key_opens_nothing_after_rotation() {
    need_node!();
    let net = Net::new().await;
    let a = ready(&net).await;
    let ch = a.channel("Shop").await;
    let (own, _) = picture_post(&a, &ch.id, PostMode::Draft).await;
    let old = a.dandipost.sync_turn_on("Work").await.unwrap();
    sync(&a).await;
    let home = joined(&net, &old, "Home").await;
    // A picture from home that was never opened at work.
    let file = picture(home.root.path(), 7);
    let theirs = home.dandipost.import_media(&file).await.unwrap();
    home.sync().await;
    sync(&a).await;
    assert!(!here(&a.dandipost.get_media(&theirs.id).await.unwrap()));
    // And one that nothing uses any more.
    let unused = picture(a.dir.path(), 9);
    let unused = a.dandipost.import_media(&unused).await.unwrap();
    sync(&a).await;
    a.dandipost.delete_media(&unused.id).await.unwrap();
    sync(&a).await;
    assert_eq!(bucket_keys(&net.w).await.len(), 3);

    let gone = id_of(&a.dandipost, "Home").await;
    a.dandipost.sync_remove_lost(&gone).await.unwrap();
    sync(&a).await;
    let new = a.dandipost.sync_pairing_code().await.unwrap();
    assert_eq!(new.sync_id, old.sync_id);
    let all = sealed(&net, &old.sync_id).await;
    assert!(all.len() > 5, "{}", all.len());
    for (context, blob) in &all {
        assert!(old.sync_key.open(context, blob).is_err(), "{context}");
        assert!(new.sync_key.open(context, blob).is_ok(), "{context}");
    }
    let keys = bucket_keys(&net.w).await;
    assert_eq!(keys.len(), 2, "{keys:?}");
    let at = |n: &str| a.dir.path().join(n);
    let shas = [own.path.clone(), file.display().to_string()].map(|f| {
        use sha2::Digest;
        hex::encode(sha2::Sha256::digest(std::fs::read(f).unwrap()))
    });
    let mut opened = 0;
    for key in &keys {
        std::fs::write(at("sealed"), bucket_object(&net.w, key).await).unwrap();
        for sha in &shas {
            let context = format!("{}/file/{sha}", old.sync_id);
            let (from, to) = (at("sealed"), at("open"));
            assert!(old.sync_key.open_file(&context, &from, &to).is_err());
            opened += usize::from(new.sync_key.open_file(&context, &from, &to).is_ok());
        }
    }
    assert_eq!(opened, 2);
    // A new computer gets everything.
    let desk = joined(&net, &new, "Desk").await;
    for id in [&own.id, &theirs.id] {
        assert!(desk.dandipost.sync_fetch_media(id).await.unwrap().exists());
    }
    // The old key isn't kept once nothing needs it.
    let kept = secret(a.dir.path(), "sync-key").unwrap();
    assert_eq!(
        kept.as_object().unwrap().len(),
        1,
        "{:?}",
        kept.as_object().unwrap().keys()
    );
}

#[tokio::test]
async fn new_keys_never_send_a_post_twice() {
    need_node!();
    let net = Net::new().await;
    let e = OEnv::new().await;
    let ch = e.connect().await.id;
    let first = Env {
        dandipost: e.dandipost.clone(),
        clock: e.clock.clone(),
        dir: e.dir,
        mock: std::sync::Arc::new(providers::mock::MockProvider::new()),
    };
    make_ready(&net, &first).await;
    let a = Pc {
        dandipost: e.dandipost,
        clock: e.clock,
        dir: first.dir,
    };
    let code = a.dandipost.sync_turn_on("Work").await.unwrap();
    let _old = joined(&net, &code, "Old").await;
    let post = thread_at(&a, &ch, "hello", t0() + Duration::hours(1)).await;
    a.turn().await;
    a.dandipost.relay_sync().await.unwrap();
    assert_eq!(a.at(&post).await, held());
    let claimed = async || {
        let rows: Vec<(String, Value)> = serde_json::from_str(&stored(&net.w).await).unwrap();
        rows.into_iter()
            .filter(|(k, _)| k.contains("rec:claim:"))
            .map(|(k, v)| (k, v["claim"]["n"].clone()))
            .collect::<Vec<_>>()
    };
    let before = claimed().await;
    assert!(!before.is_empty());
    let old = id_of(&a.dandipost, "Old").await;
    a.dandipost.sync_remove_lost(&old).await.unwrap();
    a.turn().await;
    // The relay still has it, under the same claims.
    assert_eq!(claimed().await, before);
    assert_eq!(a.at(&post).await, held());
    worker_time(&net.w, due()).await;
    a.clock.set(due());
    control(&net.w, "/__run", json!({})).await;
    a.turn().await;
    a.dandipost.relay_sync().await.unwrap();
    a.dandipost.tick().await.unwrap();
    assert_eq!(e.platform.posts().len(), 2, "the post and its reply, once");
    assert_eq!(a.at(&post).await.1, PostStatus::Published);
}

#[tokio::test]
async fn a_removal_that_was_interrupted_can_be_done_again() {
    need_node!();
    let net = Net::new().await;
    let a = ready(&net).await;
    let ch = a.channel("Shop").await;
    let p = draft(&a, &ch.id, "one").await;
    let old = a.dandipost.sync_turn_on("Work").await.unwrap();
    let _laptop = joined(&net, &old, "Laptop").await;
    sync(&a).await;
    let gone = id_of(&a.dandipost, "Laptop").await;

    // Cloudflare refuses: nothing has changed.
    let before = auth_key(a.dir.path());
    control(&net.w, "/__cloudflare", json!({ "refuseUploads": true })).await;
    a.dandipost.sync_remove_lost(&gone).await.unwrap_err();
    assert_eq!(auth_key(a.dir.path()), before);
    assert!(a.dandipost.sync_lost_computer().await.unwrap().is_none());
    sync(&a).await;
    assert_eq!(names(&a.dandipost).await, ["Laptop", "Work"]);

    // The relay cleared its store, and the answer never came.
    control(&net.w, "/__cloudflare", json!({ "refuseUploads": false })).await;
    let me = id_of(&a.dandipost, "Work").await;
    let lost = json!({ "path": "/v1/sync/clear", "device": me, "lost": true });
    control(&net.w, "/__stall", lost).await;
    a.dandipost.sync_remove_lost(&gone).await.unwrap_err();
    control(&net.w, "/__stall", json!({})).await;
    sync(&a).await;
    let left = a.dandipost.sync_lost_computer().await.unwrap().unwrap();
    assert_eq!((left.finished, &*left.computer), (false, "Laptop"));
    for why in [
        a.dandipost.sync_pairing_code().await.unwrap_err(),
        a.dandipost.sync_lost_computer_done().await.unwrap_err(),
    ] {
        assert!(why.to_string().contains("Remove it again"), "{why}");
    }
    a.dandipost.sync_remove_lost(&gone).await.unwrap();
    sync(&a).await;
    let new = a.dandipost.sync_pairing_code().await.unwrap();
    assert_ne!(new.sync_key, old.sync_key);
    for (context, blob) in sealed(&net, &old.sync_id).await {
        assert!(new.sync_key.open(&context, &blob).is_ok(), "{context}");
    }
    let desk = joined(&net, &new, "Desk").await;
    assert_eq!(desk.text(&p.id).await, "one");
}

/// The shown workspace stays open in the app until the app starts again.
#[tokio::test]
async fn an_open_workspace_lets_go_of_its_database_and_takes_it_back() {
    let e = env();
    let ch = e.channel("Shop").await;
    let p = draft(&e, &ch.id, "hello").await;
    let other = e.dandipost.clone();
    e.dandipost.close_database().unwrap();
    for f in ["dandipost.db-wal", "dandipost.db-shm"] {
        assert!(!e.dir.path().join(f).exists(), "{f} is still in use");
    }
    assert!(other.get_post(&p.id).await.is_err());
    e.dandipost.reopen_database().unwrap();
    assert_eq!(other.get_post(&p.id).await.unwrap().content, "hello");
    // Changes are still tracked, by the same clock as before.
    let db = dandipost_core::db::open(&e.dir.path().join("dandipost.db")).unwrap();
    dandipost_core::sync::start_tracking(&db).unwrap();
    edit(&e, &p.id, "goes on").await;
    let stamp: String = db
        .query_row("SELECT stamp FROM sync_outbox", [], |r| r.get(0))
        .unwrap();
    let now = e.clock.now().timestamp_millis().to_string();
    assert!(stamp.starts_with(&now), "{stamp} at {now}");
}

/// Each computer that syncs asks the relay once a minute.
#[tokio::test]
async fn the_relays_use_counts_every_computer() {
    need_node!();
    let net = Net::new().await;
    let a = net.first("Work").await;
    let use_of = |s: dandipost_core::relay::RelayStatus| {
        (s.daily_requests_estimate, s.daily_rows_written_estimate)
    };
    sync(&a).await;
    let alone = use_of(a.dandipost.relay_status().await.unwrap());
    let without = env();
    let without = use_of(without.dandipost.relay_status().await.unwrap());
    assert_eq!(without.0, 3 * 24 * 60, "no sync, nothing counted for it");
    let _b = net.join("Home").await;
    sync(&a).await;
    let two = use_of(a.dandipost.relay_status().await.unwrap());
    let day = 24 * 60;
    assert!(alone.0 >= 3 * day + day, "{alone:?}");
    // Its pulls, its sends, and what every running Dandipost asks.
    assert!(two.0 >= alone.0 + 3 * day, "{two:?}");
    assert!(two.1 >= alone.1 + 3 * day, "{two:?}");
    assert!(two.0 < 20_000, "still a small part: {two:?}");
}

#[tokio::test]
async fn a_new_cloudflare_token_is_verified_before_it_is_saved() {
    need_node!();
    let net = Net::new().await;
    let a = ready(&net).await;
    let old = a.dandipost.sync_turn_on("Work").await.unwrap();
    let _laptop = joined(&net, &old, "Laptop").await;
    sync(&a).await;
    let gone = id_of(&a.dandipost, "Laptop").await;
    let steps = a.dandipost.sync_remove_lost(&gone).await.unwrap();
    assert!(!steps.new_token);
    assert_eq!(steps.old_token_works, Some(true));
    assert!(steps.token_url.contains("api-tokens"));

    let tokens = json!({ "cloudflare-token": "edit", "new-token": "edit", "read-token": "read" });
    control(&net.w, "/__cloudflare", json!({ "tokens": tokens })).await;
    for (token, why) in [
        ("made-up", "token"),
        ("read-token", "permission"),
        ("cloudflare-token", "has now"),
        ("  ", "token"),
    ] {
        let e = a.dandipost.sync_set_cloudflare_token(token).await;
        let e = e.unwrap_err().to_string();
        assert!(e.contains(why), "{token}: {e}");
        let saved = secret(a.dir.path(), "relay-cloudflare").unwrap();
        assert_eq!(saved["token"], "cloudflare-token");
    }
    let code = a
        .dandipost
        .sync_set_cloudflare_token(" new-token ")
        .await
        .unwrap();
    assert_eq!(code.cf_token, "new-token");
    assert_eq!(code, a.dandipost.sync_pairing_code().await.unwrap());
    let steps = a.dandipost.sync_lost_computer().await.unwrap().unwrap();
    assert!(steps.new_token);
    assert_eq!(steps.old_token_works, Some(true));
    // Deleted in Cloudflare's dashboard.
    let tokens = json!({ "tokens": { "new-token": "edit" } });
    control(&net.w, "/__cloudflare", tokens).await;
    let steps = a.dandipost.sync_lost_computer().await.unwrap().unwrap();
    assert_eq!(steps.old_token_works, Some(false));
    a.dandipost.relay_update().await.unwrap();
    // Seen by the person: the guide goes, and the old token with it.
    a.dandipost.sync_lost_computer_done().await.unwrap();
    assert!(a.dandipost.sync_lost_computer().await.unwrap().is_none());
    let saved = secret(a.dir.path(), "relay-cloudflare").unwrap();
    assert!(!saved.to_string().contains("cloudflare-token"));
}

#[tokio::test]
async fn removing_this_computer_deletes_the_workspace_here_and_nothing_else() {
    need_node!();
    let net = Net::new().await;
    let a = ready(&net).await;
    let ch = a.channel("Shop").await;
    let p = draft(&a, &ch.id, "one").await;
    let code = a.dandipost.sync_turn_on("Work").await.unwrap();
    let home = joined(&net, &code, "Home").await;
    home.edit(&p.id, "a last word from home").await;
    let all = home.all();
    let path = all.get(&home.id).unwrap().path;
    let (id, root) = (home.id.clone(), home.root);
    drop(home.dandipost);

    // Its last changes can't be sent now: nothing is deleted.
    let me = {
        let dandipost = Dandipost::open_with(&path, options(&path)).unwrap();
        id_of(&dandipost, "Home").await
    };
    let fail = json!({ "path": "/v1/sync/push", "device": me, "fail": true });
    control(&net.w, "/__stall", fail).await;
    let refused = all.remove_this_computer_with(&id, options).await;
    assert!(refused.is_err());
    assert!(path.join("dandipost.db").exists());
    sync(&a).await;
    assert_eq!(names(&a.dandipost).await, ["Home", "Work"]);

    control(&net.w, "/__stall", json!({})).await;
    all.remove_this_computer_with(&id, options).await.unwrap();
    assert!(!path.exists());
    assert_eq!(all.list().unwrap().len(), 1);
    sync(&a).await;
    assert_eq!(names(&a.dandipost).await, ["Work"]);
    assert_eq!(text(&a, &p.id).await, "a last word from home");
    // The last one keeps it.
    let why = Workspaces::at(a.dir.path())
        .remove_this_computer_with("default", options)
        .await;
    let why = why.unwrap_err().to_string();
    assert!(why.contains("only computer"), "{why}");
    drop(root);
}

#[tokio::test]
async fn the_default_workspace_is_emptied_when_its_computer_is_removed() {
    need_node!();
    let net = Net::new().await;
    let a = ready(&net).await;
    let ch = a.channel("Shop").await;
    let (picture, _) = picture_post(&a, &ch.id, PostMode::Draft).await;
    let code = a.dandipost.sync_turn_on("Work").await.unwrap();
    sync(&a).await;
    let home = joined(&net, &code, "Home").await;
    let there = Workspaces::at(a.dir.path());
    let other = WorkspaceInput {
        name: "Bakery".into(),
        color: None,
        emoji: None,
    };
    let other = there.create(other).unwrap();
    drop(a.dandipost);
    there
        .remove_this_computer_with("default", options)
        .await
        .unwrap();
    assert!(!std::path::Path::new(&picture.path).exists());
    for name in [
        "sync-key",
        "relay",
        "relay-cloudflare",
        "media-bucket",
        &ch.id,
    ] {
        assert_eq!(secret(a.dir.path(), name), None, "{name}");
    }
    let empty = Dandipost::open_with(a.dir.path(), options(a.dir.path())).unwrap();
    assert!(empty.channels().await.unwrap().is_empty());
    assert!(!empty.sync_enabled().unwrap());
    assert!(other.path.join("dandipost.db").exists());
    home.sync().await;
    assert_eq!(names(&home.dandipost).await, ["Home"]);
    assert_eq!(home.dandipost.channels().await.unwrap().len(), 1);
}

#[tokio::test]
async fn deleting_a_synced_workspace_tells_the_others() {
    need_node!();
    let net = Net::new().await;
    let a = ready(&net).await;
    let code = a.dandipost.sync_turn_on("Work").await.unwrap();
    let home = joined(&net, &code, "Home").await;
    let (all, id, _root) = (home.all(), home.id.clone(), home.root);
    drop(home.dandipost);
    // It is opened the usual way, with the computer's own clock.
    net.time(&[&a], Utc::now()).await;
    all.delete_with(&id, |d| options(d).secrets).await.unwrap();
    sync(&a).await;
    assert_eq!(names(&a.dandipost).await, ["Work"]);
}

#[tokio::test]
async fn turning_sync_off_keeps_everything_here_and_nothing_at_the_relay() {
    need_node!();
    let net = Net::new().await;
    let e = OEnv::new().await;
    let ch = e.connect().await.id;
    let first = Env {
        dandipost: e.dandipost.clone(),
        clock: e.clock.clone(),
        dir: e.dir,
        mock: std::sync::Arc::new(providers::mock::MockProvider::new()),
    };
    make_ready(&net, &first).await;
    let a = Pc {
        dandipost: e.dandipost,
        clock: e.clock,
        dir: first.dir,
    };
    let code = a.dandipost.sync_turn_on("Work").await.unwrap();
    let home = joined(&net, &code, "Home").await;
    let file = picture(home.root.path(), 7);
    let picture = home.dandipost.import_media(&file).await.unwrap();
    home.sync().await;
    let post = thread_at(&a, &ch, "hello", t0() + Duration::hours(1)).await;
    a.turn().await;
    a.dandipost.relay_sync().await.unwrap();
    assert_eq!(a.at(&post).await, held());

    // Two computers that don't know of each other would both send.
    let why = a.dandipost.sync_turn_off().await.unwrap_err().to_string();
    assert!(why.contains("Home"), "{why}");
    assert!(a.dandipost.sync_enabled().unwrap());
    let all = home.all();
    let (id, _root) = (home.id.clone(), home.root);
    drop(home.dandipost);
    all.remove_this_computer_with(&id, options).await.unwrap();

    a.dandipost.sync_turn_off().await.unwrap();
    assert!(!a.dandipost.sync_enabled().unwrap());
    assert_eq!(a.dandipost.sync_status().await.unwrap(), Default::default());
    assert!(here(&a.dandipost.get_media(&picture.id).await.unwrap()));
    assert!(
        !stored(&net.w)
            .await
            .contains(&format!("sync:{}", code.sync_id))
    );
    assert!(bucket_keys(&net.w).await.is_empty());
    assert_eq!(secret(a.dir.path(), "sync-key"), None);
    // The relay may have seen any number from the other computers.
    let db = dandipost_core::db::open(&a.dir.path().join("dandipost.db")).unwrap();
    let number: i64 = db
        .query_row(
            "SELECT gen FROM relay_leases WHERE channel_id = ?1",
            [&ch],
            |r| r.get(0),
        )
        .unwrap();
    assert!(number >= t0().timestamp_millis(), "{number}");
    // The relay sends it as it did before there was sync, sign-in included.
    a.dandipost.relay_sync().await.unwrap();
    assert_eq!(a.at(&post).await, held());
    worker_time(&net.w, due()).await;
    a.clock.set(due());
    control(&net.w, "/__run", json!({})).await;
    a.dandipost.relay_sync().await.unwrap();
    assert_eq!(e.platform.posts().len(), 2);
    assert_eq!(a.at(&post).await.1, PostStatus::Published);
    // And it can be turned on again.
    worker_time(&net.w, t0()).await;
    a.clock.set(t0());
    let again = a.dandipost.sync_turn_on("Work").await.unwrap();
    assert_ne!(again.sync_id, code.sync_id);
    let home = joined(&net, &again, "Home").await;
    assert_eq!(home.text(&post).await, "hello");
}

#[tokio::test]
async fn the_relay_isnt_removed_while_computers_sync_through_it() {
    need_node!();
    let net = Net::new().await;
    let a = ready(&net).await;
    let ch = a.channel("Shop").await;
    let p = a.schedule(&ch.id, "one", t0() + Duration::hours(1)).await;
    let code = a.dandipost.sync_turn_on("Work").await.unwrap();
    let why = a.dandipost.relay_remove().await.unwrap_err().to_string();
    assert!(why.contains("Turn sync off first"), "{why}");
    assert!(a.dandipost.relay_status().await.unwrap().set_up);
    let _home = joined(&net, &code, "Home").await;
    // The way out for a relay that is gone also ends sync here.
    let f = a.dandipost.relay_forget().await.unwrap();
    assert!(f.worker_deleted && !f.removed);
    assert!(!a.dandipost.sync_enabled().unwrap());
    a.clock.set(t0() + Duration::hours(1));
    a.dandipost.tick().await.unwrap();
    assert_eq!(a.post(&p.id).await.status, PostStatus::Published);
}

#[tokio::test]
async fn forgetting_the_relay_of_a_single_computer_turns_sync_off() {
    need_node!();
    let net = Net::new().await;
    let a = ready(&net).await;
    a.dandipost.sync_turn_on("Work").await.unwrap();
    let f = a.dandipost.relay_forget().await.unwrap();
    assert!(f.removed, "{:?}", f.problem);
    assert!(!a.dandipost.sync_enabled().unwrap());
    assert!(!stored(&net.w).await.contains("sync:"));
}

#[tokio::test]
async fn an_older_dandipost_doesnt_replace_a_newer_relay() {
    need_node!();
    let net = Net::new().await;
    let a = ready(&net).await;
    a.dandipost.sync_turn_on("Work").await.unwrap();
    control(&net.w, "/__cloudflare", json!({ "version": 99 })).await;
    let why = a.dandipost.relay_update().await.unwrap_err().to_string();
    assert!(why.contains("Update Dandipost"), "{why}");
    let before = auth_key(a.dir.path());
    let why = a
        .dandipost
        .sync_remove_lost("gone")
        .await
        .unwrap_err()
        .to_string();
    assert!(why.contains("Update Dandipost"), "{why}");
    assert_eq!(auth_key(a.dir.path()), before);
}

// ------------------------------------------- found by the final review

/// Work claims the post, and nobody ever hears from it again.
#[tokio::test]
async fn a_claimed_post_whose_computer_vanished_needs_review() {
    need_node!();
    let net = Net::new().await;
    let (a, b, p) = two(&net).await;
    net.time(&[&a, &b], due()).await;
    a.mock.push(providers::mock::MockBehavior::Hang);
    // Closed before it could tell anyone that it is sending.
    let asleep = starts_sending(&a, &p.id, |e| e.mock.attempts() == 1).await;
    asleep.abort();
    net.time(&[&a, &b], due() + Duration::minutes(4)).await;
    turn(&b).await;
    b.dandipost.tick().await.unwrap();
    assert_eq!(status(&b, &p.id).await, PostStatus::Scheduled, "wait");
    net.time(&[&a, &b], due() + Duration::minutes(11)).await;
    turn(&b).await;
    b.dandipost.tick().await.unwrap();
    assert_eq!(status(&b, &p.id).await, PostStatus::NeedsReview);
    assert!(b.post(&p.id).await.error.is_some());
    assert_eq!(b.mock.attempts(), 0, "never by itself");
    // The person looked, and sends it again.
    b.clock.advance(Duration::milliseconds(5));
    let again = PostPatch {
        publish_at: Some(b.clock.now()),
        status: Some(PostStatus::Scheduled),
        ..Default::default()
    };
    b.dandipost.update_post(&p.id, again).await.unwrap();
    b.dandipost.tick().await.unwrap();
    assert_eq!(status(&b, &p.id).await, PostStatus::Published);
}

/// Work sent it, and was lost before it told anyone.
#[tokio::test]
async fn a_removed_computers_unreported_send_needs_review() {
    need_node!();
    let net = Net::new().await;
    let a = ready(&net).await;
    let ch = a.channel("Shop").await;
    let p = a.schedule(&ch.id, "hello", t0() + Duration::hours(1)).await;
    let code = a.dandipost.sync_turn_on("Work").await.unwrap();
    let b = env();
    make_ready(&net, &b).await;
    b.dandipost
        .sync_attach(&code.sync_id, &code.sync_key, "Home", false)
        .await
        .unwrap();
    sync(&b).await;
    sync(&a).await;
    net.time(&[&a, &b], due()).await;
    turn(&a).await;
    a.dandipost.tick().await.unwrap();
    assert_eq!(a.mock.attempts(), 1);

    net.time(&[&a, &b], due() + Duration::minutes(4)).await;
    turn(&b).await;
    let gone = id_of(&b.dandipost, "Work").await;
    b.dandipost.sync_remove_lost(&gone).await.unwrap();
    turn(&b).await;
    b.dandipost.tick().await.unwrap();
    assert_eq!(status(&b, &p.id).await, PostStatus::NeedsReview);
    assert_eq!(sent(&[&a, &b]), 1);
}

/// The others hear at once that a post is going out, and how it went.
#[tokio::test]
async fn sending_is_told_at_once() {
    need_node!();
    let net = Net::new().await;
    let (a, b, p) = two(&net).await;
    let dandipost = a.dandipost.clone();
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let running = tokio::spawn(async move {
        dandipost
            .run_scheduler(async {
                let _ = stopped.await;
            })
            .await
    });
    // Its first push is over: the next one would be in ten seconds.
    tokio::time::sleep(std::time::Duration::from_millis(700)).await;
    a.mock.push(providers::mock::MockBehavior::Delay(
        std::time::Duration::from_millis(1000),
    ));
    let new = NewPost {
        channel_ids: vec![p.channel_id.clone()],
        content: "right now".into(),
        mode: PostMode::Now,
        ..Default::default()
    };
    let id = a.dandipost.create_post(new).await.unwrap().remove(0).id;
    let begun = std::time::Instant::now();
    let mut heard = Vec::new();
    while begun.elapsed() < std::time::Duration::from_secs(5) {
        b.dandipost.sync_now().await.unwrap();
        if let Ok(p) = b.dandipost.get_post(&id).await
            && heard.last() != Some(&p.status)
        {
            heard.push(p.status);
        }
        if heard.last() == Some(&PostStatus::Published) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    stop.send(()).unwrap();
    running.await.unwrap().unwrap();
    assert_eq!(heard, [PostStatus::Publishing, PostStatus::Published]);
}

async fn kept(dandipost: &Dandipost) -> Vec<String> {
    let all = dandipost.sync_kept_versions().await.unwrap();
    all.into_iter().map(|k| k.text).collect()
}

/// Whichever news travels first, the computer where the edit was typed says
/// what became of it.
#[tokio::test]
async fn an_edit_that_came_too_late_is_kept_where_it_was_typed() {
    need_node!();
    for edit_first in [false, true] {
        let net = Net::new().await;
        let (a, b, p) = two(&net).await;
        net.time(&[&a, &b], due()).await;
        a.mock.push(providers::mock::MockBehavior::Delay(
            std::time::Duration::from_millis(300),
        ));
        let sending = starts_sending(&a, &p.id, |e| e.mock.attempts() == 1).await;
        edit(&b, &p.id, "another text").await;
        if edit_first {
            sync(&b).await;
        }
        sending.await.unwrap().unwrap();
        if edit_first {
            sync(&a).await;
        } else {
            a.dandipost.sync_push().await.unwrap();
        }
        for e in [&b, &a, &b] {
            sync(e).await;
        }
        assert_eq!(text(&b, &p.id).await, "hello", "edit first: {edit_first}");
        assert_eq!(
            kept(&b.dandipost).await,
            ["another text"],
            "edit first: {edit_first}"
        );
        // It is out: nothing to put back, and the version isn't lost.
        let seq = b.dandipost.sync_kept_versions().await.unwrap()[0].seq;
        let e = b.dandipost.sync_restore_previous(seq).await.unwrap_err();
        assert!(e.to_string().contains("already public"), "{e}");
        assert_eq!(kept(&b.dandipost).await, ["another text"]);
    }
}

/// More than five minutes off, the relay takes nothing. That isn't the
/// code's fault.
#[tokio::test]
async fn a_wrong_clock_is_named_as_the_cause() {
    need_node!();
    let net = Net::new().await;
    let a = ready(&net).await;
    let code = a.dandipost.sync_turn_on("Work").await.unwrap();
    let home = tempfile::tempdir().unwrap();
    let fast = |dir: &std::path::Path| DandipostOptions {
        clock: std::sync::Arc::new(MockClock::new(t0() + Duration::minutes(10))),
        ..options(dir)
    };
    let e = Workspaces::at(home.path())
        .join_synced_with(&code, "Home", fast)
        .await
        .unwrap_err()
        .to_string();
    assert!(e.contains("clock") && e.contains("10 minutes"), "{e}");
    // The same while syncing.
    a.clock.set(t0() - Duration::minutes(7));
    let e = a.dandipost.sync_now().await.unwrap_err().to_string();
    assert!(e.contains("clock") && e.contains("7 minutes"), "{e}");
}

/// A platform that holds videos until their time, and lets Dandipost change and
/// remove them there, as YouTube does.
#[derive(Default)]
struct Shelf {
    videos: std::collections::BTreeMap<String, (String, Option<DateTime<Utc>>)>,
    made: usize,
    /// Requests to change one.
    asked: usize,
    refuses: bool,
}

type SharedShelf = std::sync::Arc<std::sync::Mutex<Shelf>>;

struct Videos(SharedShelf);

impl Videos {
    fn release(id: &str) -> providers::Release {
        providers::Release {
            id: id.into(),
            url: format!("https://videos.example/{id}"),
            meta: Value::Null,
        }
    }
}

#[async_trait::async_trait]
impl Provider for Videos {
    fn info(&self) -> ProviderInfo {
        ProviderInfo {
            id: "videos".into(),
            name: "Videos".into(),
            auth_kind: AuthKind::Fields,
            max_length: 500,
            ..Default::default()
        }
    }
    async fn connect(&self, _: &Fields) -> Result<providers::Connected, ProviderError> {
        Ok(providers::Connected {
            account: providers::AccountDetails {
                external_id: "v1".into(),
                name: "Videos".into(),
                username: None,
                avatar_url: None,
            },
            secrets: [("token".to_string(), json!("t"))].into_iter().collect(),
        })
    }
    fn platform_scheduling(&self) -> Option<PlatformScheduling> {
        Some(PlatformScheduling {
            min_lead_minutes: 15,
            max_lead_minutes: 365 * 24 * 60,
        })
    }
    async fn publish_with(
        &self,
        ctx: &providers::ProviderContext,
        _: &providers::Secrets,
        post: &providers::OutgoingPost,
    ) -> Result<providers::PublishResult, ProviderError> {
        let mut s = self.0.lock().unwrap();
        s.made += 1;
        let id = format!("v{}", s.made);
        s.videos
            .insert(id.clone(), (post.content.clone(), ctx.scheduled_for()));
        Ok(providers::PublishResult::Done(Self::release(&id)))
    }
    fn manages_held(&self) -> bool {
        true
    }
    async fn change_held(
        &self,
        _: &providers::ProviderContext,
        _: &providers::Secrets,
        held: &providers::Release,
        _: &providers::OutgoingPost,
        post: &providers::OutgoingPost,
        at: Option<DateTime<Utc>>,
    ) -> Result<providers::HeldResult, ProviderError> {
        let mut s = self.0.lock().unwrap();
        s.asked += 1;
        if s.refuses {
            return Err(ProviderError::BadBody("not today".into()));
        }
        s.videos.insert(held.id.clone(), (post.content.clone(), at));
        Ok(providers::HeldResult::Done(held.clone()))
    }
    async fn held_state(
        &self,
        _: &providers::ProviderContext,
        _: &providers::Secrets,
        held: &providers::Release,
    ) -> Result<providers::HeldState, ProviderError> {
        Ok(match self.0.lock().unwrap().videos.get(&held.id) {
            Some(_) => providers::HeldState::Public {
                release: held.clone(),
                at: None,
            },
            None => providers::HeldState::Gone,
        })
    }
    async fn cancel_held(
        &self,
        _: &providers::ProviderContext,
        _: &providers::Secrets,
        held: &providers::Release,
    ) -> Result<providers::HeldResult, ProviderError> {
        self.0.lock().unwrap().videos.remove(&held.id);
        Ok(providers::HeldResult::Done(held.clone()))
    }
}

/// Two computers and a video due in an hour, which Work gave to the platform
/// already. Home has the post, and hasn't heard.
struct OnShelf {
    net: Net,
    shelf: SharedShelf,
    a: Env,
    b: Env,
    post: Post,
}

impl OnShelf {
    fn env(shelf: &SharedShelf) -> Env {
        let dir = tempfile::tempdir().unwrap();
        let clock = MockClock::new(t0());
        let mock = std::sync::Arc::new(providers::mock::MockProvider::new());
        let mut registry = ProviderRegistry::new();
        registry.register(mock.clone());
        registry.register(std::sync::Arc::new(Videos(shelf.clone())));
        let options = DandipostOptions {
            clock: std::sync::Arc::new(clock.clone()),
            secrets: Box::new(FileSecretStore::new(dir.path().join("secrets.json"))),
            registry,
            config: SchedulerConfig::default(),
        };
        let dandipost = Dandipost::open_with(dir.path(), options).unwrap();
        Env {
            dandipost,
            mock,
            clock,
            dir,
        }
    }

    async fn new() -> Self {
        let net = Net::new().await;
        let shelf = SharedShelf::default();
        let a = Self::env(&shelf);
        let ch = a
            .dandipost
            .add_channel("videos", Fields::new())
            .await
            .unwrap();
        net.turn_on(&a, "Work").await;
        turn(&a).await;
        let post = a.schedule(&ch.id, "hello", t0() + Duration::hours(1)).await;
        sync(&a).await;
        let b = net.join_as(Self::env(&shelf), "Home").await;
        a.dandipost.tick().await.unwrap();
        let s = Self {
            net,
            shelf,
            a,
            b,
            post,
        };
        assert_eq!(s.there(), ["hello"]);
        s
    }

    /// The texts the platform holds.
    fn there(&self) -> Vec<String> {
        let s = self.shelf.lock().unwrap();
        s.videos.values().map(|v| v.0.clone()).collect()
    }

    /// Both computers exchange everything, whoever is first, and do what
    /// they do every minute.
    async fn settle(&self, home_first: bool) {
        let mut order = [&self.a, &self.b];
        if home_first {
            order.reverse();
        }
        for _ in 0..3 {
            for e in order {
                sync(e).await;
                turn(e).await;
                e.dandipost.relay_sync().await.unwrap();
                sync(e).await;
            }
        }
    }
}

#[tokio::test]
async fn an_edit_made_without_knowing_the_platform_holds_the_post_changes_it_there() {
    need_node!();
    for home_first in [false, true] {
        let s = OnShelf::new().await;
        edit(&s.b, &s.post.id, "the better text").await;
        s.settle(home_first).await;
        assert_eq!(s.there(), ["the better text"], "home first: {home_first}");
        for e in [&s.a, &s.b] {
            assert_eq!(text(e, &s.post.id).await, "the better text");
            assert_eq!(e.post(&s.post.id).await.send_from, SendFrom::Platform);
            assert_eq!(
                kept(&e.dandipost).await,
                [""; 0],
                "home first: {home_first}"
            );
        }
        // And once.
        s.net.time(&[&s.a, &s.b], due()).await;
        for e in [&s.a, &s.b] {
            turn(e).await;
            e.dandipost.tick().await.unwrap();
            assert_eq!(status(e, &s.post.id).await, PostStatus::Published);
        }
        assert_eq!(s.shelf.lock().unwrap().made, 1);
    }
}

#[tokio::test]
async fn a_post_deleted_without_knowing_the_platform_holds_it_is_removed_there() {
    need_node!();
    for home_first in [false, true] {
        let s = OnShelf::new().await;
        s.b.dandipost.delete_post(&s.post.id).await.unwrap();
        s.settle(home_first).await;
        assert_eq!(s.there(), [""; 0], "home first: {home_first}");
        for e in [&s.a, &s.b] {
            assert!(e.dandipost.get_post(&s.post.id).await.is_err());
        }
    }
}

#[tokio::test]
async fn a_post_unscheduled_without_knowing_the_platform_holds_it_is_removed_there() {
    need_node!();
    for home_first in [false, true] {
        let s = OnShelf::new().await;
        let draft = PostPatch {
            status: Some(PostStatus::Draft),
            ..Default::default()
        };
        s.b.clock.advance(Duration::milliseconds(5));
        s.b.dandipost.update_post(&s.post.id, draft).await.unwrap();
        s.settle(home_first).await;
        assert_eq!(s.there(), [""; 0], "home first: {home_first}");
        for e in [&s.a, &s.b] {
            assert_eq!(status(e, &s.post.id).await, PostStatus::Draft);
        }
    }
}

/// The platform says no: the edit isn't lost, and is tried again.
#[tokio::test]
async fn a_change_the_platform_refuses_stays_in_the_list() {
    need_node!();
    let s = OnShelf::new().await;
    s.shelf.lock().unwrap().refuses = true;
    edit(&s.b, &s.post.id, "the better text").await;
    s.settle(false).await;
    assert_eq!(s.there(), ["hello"]);
    for e in [&s.a, &s.b] {
        assert_eq!(text(e, &s.post.id).await, "hello", "what will go out");
    }
    assert_eq!(kept(&s.b.dandipost).await, ["the better text"]);
    s.shelf.lock().unwrap().refuses = false;
    s.net.time(&[&s.a, &s.b], t0() + Duration::minutes(6)).await;
    s.settle(false).await;
    assert_eq!(s.there(), ["the better text"]);
    for e in [&s.a, &s.b] {
        assert_eq!(kept(&e.dandipost).await, [""; 0]);
    }
}

#[tokio::test]
async fn putting_a_version_of_a_held_post_back_changes_it_there() {
    need_node!();
    let s = OnShelf::new().await;
    s.shelf.lock().unwrap().refuses = true;
    edit(&s.b, &s.post.id, "the better text").await;
    s.settle(false).await;
    let seq = s.b.dandipost.sync_kept_versions().await.unwrap()[0].seq;
    let e = s.b.dandipost.sync_restore_previous(seq).await.unwrap_err();
    assert!(e.to_string().contains("Not today"), "{e}");
    assert_eq!(
        kept(&s.b.dandipost).await,
        ["the better text"],
        "still there"
    );
    s.shelf.lock().unwrap().refuses = false;
    s.b.dandipost.sync_restore_previous(seq).await.unwrap();
    assert_eq!(s.there(), ["the better text"]);
    assert_eq!(text(&s.b, &s.post.id).await, "the better text");
}

/// A platform that can't change what it holds: what goes out is what is
/// shown, on both computers.
#[tokio::test]
async fn a_held_post_that_cant_be_changed_there_shows_what_will_go_out() {
    need_node!();
    for home_first in [false, true] {
        for delete in [false, true] {
            let r = Relayed::with_post(vec![]).await;
            r.a.dandipost.tick().await.unwrap();
            assert_eq!(r.sent(), ["hello"]);
            if delete {
                r.b.dandipost.delete_post(&r.post.id).await.unwrap();
            } else {
                r.b.edit(&r.post.id, "the better text").await.unwrap();
            }
            let mut order = [&r.a, &r.b];
            if home_first {
                order.reverse();
            }
            for pc in [order, order, order].concat() {
                pc.turn().await;
                pc.dandipost.relay_sync().await.unwrap();
                pc.turn().await;
            }
            let what = format!("home first: {home_first}, delete: {delete}");
            for pc in [&r.a, &r.b] {
                let p = pc.dandipost.get_post(&r.post.id).await.expect(&what);
                assert_eq!(p.content, "hello", "{what}");
                assert_eq!(p.send_from, SendFrom::Platform, "{what}");
            }
            let expected: &[&str] = if delete { &[] } else { &["the better text"] };
            assert_eq!(kept(&r.b.dandipost).await, expected, "{what}");
            assert_eq!(r.sent(), ["hello"], "{what}");
        }
    }
}

impl OnShelf {
    async fn set(e: &Env, id: &str, status: PostStatus) {
        e.clock.advance(Duration::milliseconds(5));
        let patch = PostPatch {
            status: Some(status),
            ..Default::default()
        };
        e.dandipost.update_post(id, patch).await.unwrap();
    }

    /// Home changes its mind `times` times, not knowing: a draft, scheduled
    /// again, a draft...
    async fn undecided(&self, times: usize) {
        for n in 0..times {
            let status = [PostStatus::Draft, PostStatus::Scheduled][n % 2];
            Self::set(&self.b, &self.post.id, status).await;
        }
    }

    /// One turn of one computer.
    async fn works(&self, e: &Env) {
        sync(e).await;
        e.dandipost.relay_sync().await.unwrap();
        sync(e).await;
    }
}

#[tokio::test]
async fn changing_ones_mind_without_knowing_the_platform_holds_the_post_ends_as_meant() {
    need_node!();
    for home_first in [false, true] {
        for times in 1..=4 {
            let what = format!("home first: {home_first}, times: {times}");
            let s = OnShelf::new().await;
            s.undecided(times).await;
            s.settle(home_first).await;
            let draft = times % 2 == 1;
            assert_eq!(s.there().len(), usize::from(!draft), "{what}");
            for e in [&s.a, &s.b] {
                let p = e.post(&s.post.id).await;
                let expected = [PostStatus::Scheduled, PostStatus::Draft][usize::from(draft)];
                assert_eq!(p.status, expected, "{what}");
                assert_eq!(p.send_from == SendFrom::Platform, !draft, "{what}");
            }
            assert_eq!(s.shelf.lock().unwrap().made, 1, "{what}");
        }
    }
}

/// Home goes offline after saying what it did: Work does it alone.
#[tokio::test]
async fn work_makes_homes_change_at_the_platform_when_home_is_away() {
    need_node!();
    for times in [1, 3] {
        let s = OnShelf::new().await;
        s.undecided(times).await;
        s.b.dandipost.sync_push().await.unwrap();
        s.works(&s.a).await;
        assert_eq!(s.there(), [""; 0], "times: {times}");
        assert_eq!(status(&s.a, &s.post.id).await, PostStatus::Draft);
    }
}

/// What became of the post is still heard, however often Home had changed
/// its mind before it knew.
#[tokio::test]
async fn a_held_post_that_is_gone_is_said_on_both() {
    need_node!();
    let s = OnShelf::new().await;
    s.undecided(4).await;
    sync(&s.a).await;
    sync(&s.b).await;
    s.shelf.lock().unwrap().videos.clear();
    s.net
        .time(&[&s.a, &s.b], due() + Duration::minutes(1))
        .await;
    turn(&s.a).await;
    s.a.dandipost.tick().await.unwrap();
    let there = status(&s.a, &s.post.id).await;
    assert_ne!(there, PostStatus::Scheduled);
    sync(&s.a).await;
    sync(&s.b).await;
    assert_eq!(status(&s.b, &s.post.id).await, there);
}

/// Both have the change to make. One asks the platform, and the text it had
/// in between isn't kept as if someone had typed it.
#[tokio::test]
async fn one_computer_makes_the_change_at_the_platform() {
    need_node!();
    for home_does_it in [false, true] {
        let s = OnShelf::new().await;
        edit(&s.b, &s.post.id, "the better text").await;
        s.b.dandipost.sync_push().await.unwrap();
        s.a.dandipost.sync_push().await.unwrap();
        s.b.dandipost.sync_pull().await.unwrap();
        s.a.dandipost.sync_pull().await.unwrap();
        assert_eq!(text(&s.b, &s.post.id).await, "hello");
        let mut order = [&s.a, &s.b];
        if home_does_it {
            order.reverse();
        }
        for e in order {
            e.dandipost.relay_sync().await.unwrap();
        }
        assert_eq!(s.shelf.lock().unwrap().asked, 1);
        s.settle(home_does_it).await;
        assert_eq!(s.shelf.lock().unwrap().asked, 1);
        for e in [&s.a, &s.b] {
            assert_eq!(text(e, &s.post.id).await, "the better text");
            assert_eq!(kept(&e.dandipost).await, [""; 0], "{home_does_it}");
        }
    }
}

/// Both know that the platform holds it, and change it at the same time.
#[tokio::test]
async fn two_knowing_edits_of_a_held_post_keep_the_earlier_one() {
    need_node!();
    let s = OnShelf::new().await;
    s.settle(false).await;
    edit(&s.a, &s.post.id, "from work").await;
    s.b.clock.advance(Duration::seconds(1));
    edit(&s.b, &s.post.id, "from home").await;
    s.settle(false).await;
    assert_eq!(s.there(), ["from home"]);
    for e in [&s.a, &s.b] {
        assert_eq!(text(e, &s.post.id).await, "from home");
    }
    assert_eq!(kept(&s.a.dandipost).await, ["from work"]);
}

#[tokio::test]
async fn a_refused_change_is_tried_five_times() {
    need_node!();
    let s = OnShelf::new().await;
    s.shelf.lock().unwrap().refuses = true;
    edit(&s.b, &s.post.id, "the better text").await;
    for n in 0..8 {
        s.net
            .time(&[&s.a, &s.b], t0() + Duration::minutes(6 * n + 1))
            .await;
        s.settle(false).await;
    }
    assert_eq!(s.shelf.lock().unwrap().asked, 5);
    assert_eq!(kept(&s.b.dandipost).await, ["the better text"]);
}

/// Edited again before the next try: the newer text stays.
#[tokio::test]
async fn a_refused_change_doesnt_undo_a_later_edit() {
    need_node!();
    let s = OnShelf::new().await;
    s.shelf.lock().unwrap().refuses = true;
    edit(&s.b, &s.post.id, "the better text").await;
    s.settle(false).await;
    s.shelf.lock().unwrap().refuses = false;
    for e in [&s.a, &s.b] {
        edit(e, &s.post.id, "the newest text").await;
        s.settle(false).await;
    }
    s.net.time(&[&s.a, &s.b], t0() + Duration::minutes(6)).await;
    s.settle(false).await;
    assert_eq!(s.there(), ["the newest text"]);
    assert_eq!(kept(&s.b.dandipost).await, ["the better text"]);
}

/// The time Home gave it has passed by the time it is heard of: the platform
/// would publish it at once, which nobody asked for.
#[tokio::test]
async fn a_change_whose_time_has_passed_is_not_made_at_the_platform() {
    need_node!();
    let s = OnShelf::new().await;
    s.b.clock.advance(Duration::milliseconds(5));
    let sooner = PostPatch {
        content: Some("sooner".into()),
        publish_at: Some(t0() + Duration::minutes(3)),
        ..Default::default()
    };
    s.b.dandipost.update_post(&s.post.id, sooner).await.unwrap();
    s.net.time(&[&s.a, &s.b], t0() + Duration::minutes(4)).await;
    s.settle(false).await;
    assert_eq!(s.shelf.lock().unwrap().asked, 0);
    assert_eq!(kept(&s.b.dandipost).await, ["sooner"]);
    let seq = s.b.dandipost.sync_kept_versions().await.unwrap()[0].seq;
    let e = s.b.dandipost.sync_restore_previous(seq).await.unwrap_err();
    assert!(e.to_string().contains("time has passed"), "{e}");
    assert_eq!(s.shelf.lock().unwrap().asked, 0);
    assert_eq!(kept(&s.b.dandipost).await, ["sooner"]);
}
