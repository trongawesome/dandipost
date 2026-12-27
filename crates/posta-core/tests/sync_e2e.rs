//! End to end: Posta on several computers with one workspace, synced through
//! the real relay Worker (`relay/worker.js` under Node with fake storage).
//! Skipped, with a note, when Node 18 or later is not installed.

mod common;

use base64::Engine;
use chrono::{DateTime, Duration, Utc};
use common::platform::png;
use common::worker::{
    Worker, WorkerBucket, bucket_keys, bucket_object, control, node_ok, start, stored, worker_time,
};
use common::{Env, env, t0};
use posta_core::clock::Clock;
use posta_core::sync::{Kind, SyncKey};
use posta_core::*;
use serde_json::json;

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
        e.posta
            .relay_attach(&self.w.url, &b64(&[3u8; 32]), &b64(&[4u8; 32]))
            .await
            .unwrap();
        e.posta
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
        e.posta
            .sync_attach(SYNC_ID, &self.key, name, true)
            .await
            .unwrap();
    }

    /// A computer that joins, with nothing of its own.
    async fn join(&self, name: &str) -> Env {
        let e = env();
        self.reach(&e).await;
        e.posta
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

async fn sync(e: &Env) -> posta_core::sync::PullReport {
    e.clock.advance(Duration::milliseconds(5));
    e.posta.sync_now().await.unwrap()
}

/// A draft on a mock channel.
async fn draft(e: &Env, channel: &str, text: &str) -> Post {
    e.posta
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
    e.posta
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
    assert_eq!(b.posta.channels().await.unwrap()[0].name, ch.name);

    edit(&b, &p.id, "hello from home").await;
    sync(&b).await;
    let seq = a.posta.change_seq();
    let r = sync(&a).await;
    assert_eq!(text(&a, &p.id).await, "hello from home");
    assert_eq!((r.applied, r.conflicts.len()), (1, 0));
    assert!(a.posta.change_seq() > seq, "the screens look again");

    let s = a.posta.sync_status().await.unwrap();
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
        .posta
        .sync_previous_versions(Kind::PostContent, &p.group_id)
        .await
        .unwrap();
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].device_name, "Home");
    assert!(kept[0].body.to_string().contains("from work"));

    // Restoring is a new edit, on both.
    a.clock.advance(Duration::milliseconds(5));
    a.posta.sync_restore_previous(kept[0].seq).await.unwrap();
    sync(&a).await;
    sync(&b).await;
    assert_eq!(text(&b, &p.id).await, "from work");
}

#[tokio::test]
async fn a_long_list_comes_whole() {
    need_node!();
    let net = Net::new().await;
    let a = net.first("Work").await;
    for i in 0..430 {
        a.posta
            .save_template(TemplateInput {
                id: None,
                name: format!("t{i:03}"),
                content: "x".into(),
            })
            .await
            .unwrap();
    }
    sync(&a).await;
    assert_eq!(a.posta.sync_status().await.unwrap().waiting, 0);
    let b = net.join("Home").await;
    assert_eq!(b.posta.list_templates().await.unwrap().len(), 430);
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
    a.posta.delete_post(&gone.id).await.unwrap();
    a.posta.delete_post(&edited.id).await.unwrap();
    edit(&a, &stays.id, "stays, edited").await;
    sync(&a).await;
    net.time(&[&a, &b], t0() + Duration::days(91)).await;
    control(&net.w, "/__run", json!({})).await;

    sync(&b).await;
    assert!(b.posta.get_post(&gone.id).await.is_err());
    assert!(b.posta.get_post(&edited.id).await.is_err());
    assert_eq!(text(&b, &stays.id).await, "stays, edited");
    let kept = b
        .posta
        .sync_previous_versions(Kind::PostContent, &edited.group_id)
        .await
        .unwrap();
    assert!(kept[0].body.to_string().contains("a last word"));
    // What only it had reaches the others; what was deleted stays deleted.
    sync(&a).await;
    assert_eq!(text(&a, &new.id).await, "written on the plane");
    assert!(a.posta.get_post(&gone.id).await.is_err());
    assert_eq!(b.posta.sync_status().await.unwrap().waiting, 0);
}

#[tokio::test]
async fn a_newer_posta_pauses_the_older_one() {
    need_node!();
    let net = Net::new().await;
    let a = net.first("Work").await;
    let ch = a.channel("Shop").await;
    let at = t0() + Duration::hours(1);
    let due = a.schedule(&ch.id, "due soon", at).await;
    let p = draft(&a, &ch.id, "one").await;
    sync(&a).await;
    let b = net.join("Home").await;

    // Work gets the new Posta.
    a.posta.sync_set_format(2);
    edit(&a, &p.id, "with a new kind of setting").await;
    sync(&a).await;
    let mine = draft(&b, &ch.id, "written at home").await;
    b.posta.sync_now().await.unwrap();
    let s = b.posta.sync_status().await.unwrap();
    assert_eq!(
        s.problem.as_deref(),
        Some("Update Posta on this computer to keep syncing.")
    );
    assert_eq!(text(&b, &p.id).await, "one");
    assert!(s.waiting > 0, "nothing was pushed");
    // It doesn't send either: it can't know what it would send.
    b.clock.set(at + Duration::minutes(1));
    b.posta.tick().await.unwrap();
    assert_eq!(b.mock.published().len(), 0);
    assert_eq!(b.post(&due.id).await.status, PostStatus::Scheduled);
    b.clock.set(a.clock.now());

    // Home gets it too.
    b.posta.sync_set_format(2);
    sync(&b).await;
    let s = b.posta.sync_status().await.unwrap();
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
    for e in [&b, &a] {
        again.reach(e).await;
        sync(e).await;
    }
    sync(&b).await;
    for e in [&a, &b] {
        assert_eq!(text(e, &p.id).await, "two");
        assert_eq!(text(e, &only_b.id).await, "not sent yet");
        assert_eq!(e.posta.sync_status().await.unwrap().devices.len(), 2);
    }
    // A third computer gets everything from the new one.
    let c = again.join("Laptop").await;
    assert_eq!(c.posta.list_posts(None, None, None).await.unwrap().len(), 2);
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
        .posta
        .sync_status()
        .await
        .unwrap()
        .devices
        .into_iter()
        .chain(b.posta.sync_status().await.unwrap().devices)
        .find(|d| d.name == "Laptop")
        .unwrap();
    a.posta.sync_forget_device(&gone.id).await.unwrap();
    edit(&a, &p.id, "after").await;
    sync(&a).await;
    b.posta.sync_now().await.unwrap();
    assert_eq!(text(&b, &p.id).await, "one");
    assert_eq!(
        b.posta.sync_status().await.unwrap().problem.as_deref(),
        Some("This computer was removed from sync.")
    );
    b.clock.set(at + Duration::minutes(1));
    b.posta.tick().await.unwrap();
    assert_eq!(b.mock.published().len(), 0);
}

#[tokio::test]
async fn a_change_too_large_stays_here_and_the_rest_goes() {
    need_node!();
    let net = Net::new().await;
    let a = net.first("Work").await;
    for (name, len) in [("a", 10), ("big", 900_000), ("z", 10)] {
        a.posta
            .save_template(TemplateInput {
                id: None,
                name: name.into(),
                content: "x".repeat(len),
            })
            .await
            .unwrap();
    }
    sync(&a).await;
    let s = a.posta.sync_status().await.unwrap();
    assert_eq!(s.waiting, 1);
    assert_eq!(
        s.problem.as_deref(),
        Some("Changes too large to sync, kept only on this computer: 1.")
    );
    let b = net.join("Home").await;
    let mut names: Vec<String> = b
        .posta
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
    b.posta
        .sync_attach(SYNC_ID, &SyncKey::generate(), "Home", false)
        .await
        .unwrap();
    b.channel("Mine").await;
    assert!(b.posta.sync_now().await.is_err());
    let s = b.posta.sync_status().await.unwrap();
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
    let p = a.posta.clone();
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let running = tokio::spawn(async move {
        p.run_scheduler(async {
            let _ = stopped.await;
        })
        .await
    });
    for _ in 0..100 {
        if a.posta.sync_status().await.unwrap().waiting == 0 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    stop.send(()).unwrap();
    running.await.unwrap().unwrap();
    let b = net.join("Home").await;
    assert_eq!(b.posta.channels().await.unwrap().len(), 1);
}

#[tokio::test]
async fn offline_changes_wait() {
    need_node!();
    let net = Net::new().await;
    let a = net.first("Work").await;
    a.channel("Shop").await;
    let url = net.w.url.clone();
    drop(net);
    assert!(a.posta.sync_now().await.is_err(), "{url}");
    let s = a.posta.sync_status().await.unwrap();
    assert!(s.waiting > 0);
    assert!(s.problem.is_some());
}

#[tokio::test]
async fn without_sync_nothing_changes() {
    let e = env();
    e.channel("Shop").await;
    assert_eq!(e.posta.sync_push().await.unwrap(), 0);
    let s = e.posta.sync_status().await.unwrap();
    assert!(!s.enabled && s.devices.is_empty() && s.waiting == 0);
}

// ------------------------------------------------------------------- media

/// Sends what is due, and waits for it.
async fn send_due(e: &Env) {
    for j in e.posta.dispatch_due().await.unwrap() {
        j.await.unwrap();
    }
}

/// A post with one picture on it.
async fn picture_post(e: &Env, channel: &str, mode: PostMode) -> (Media, Post) {
    let m = e.posta.import_media(png(e.dir.path())).await.unwrap();
    let post = NewPost {
        channel_ids: vec![channel.into()],
        content: "with a picture".into(),
        publish_at: (mode == PostMode::Schedule).then(|| e.clock.now() + Duration::hours(3)),
        mode,
        media: vec![m.id.clone()],
        ..Default::default()
    };
    let p = e.posta.create_post(post).await.unwrap().remove(0);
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

    let there = b.posta.get_media(&m.id).await.unwrap();
    assert!(!here(&there), "a draft's file waits until it is opened");
    let path = b.posta.sync_fetch_media(&m.id).await.unwrap();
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
    assert!(here(&b.posta.get_media(&m.id).await.unwrap()));
}

#[tokio::test]
async fn the_same_file_twice_is_stored_once() {
    need_node!();
    let net = Net::new().await;
    let a = net.first("Work").await;
    let one = a.posta.import_media(png(a.dir.path())).await.unwrap();
    let two = a.posta.import_media(png(a.dir.path())).await.unwrap();
    sync(&a).await;
    assert_eq!(bucket_keys(&net.w).await.len(), 1);
    let b = net.join("Home").await;
    for m in [&one, &two] {
        b.posta.sync_fetch_media(&m.id).await.unwrap();
    }
    // The same file added at home is the one that is there.
    b.posta.import_media(png(b.dir.path())).await.unwrap();
    sync(&b).await;
    assert_eq!(bucket_keys(&net.w).await.len(), 1);
}

#[tokio::test]
async fn media_in_the_bucket_is_not_readable() {
    need_node!();
    let net = Net::new().await;
    let a = net.first("Work").await;
    let m = a.posta.import_media(png(a.dir.path())).await.unwrap();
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
    let m = a.posta.import_media(png(a.dir.path())).await.unwrap();
    sync(&a).await;
    let b = net.join("Home").await;
    let at_home = b.posta.sync_fetch_media(&m.id).await.unwrap();

    a.posta.delete_media(&m.id).await.unwrap();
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
    let m = a.posta.import_media(png(a.dir.path())).await.unwrap();
    sync(&a).await;
    let b = net.join("Home").await;
    // Described at home and deleted at work, before either heard.
    b.posta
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
    a.posta.delete_media(&m.id).await.unwrap();
    sync(&a).await;
    sync(&b).await;
    let old = b
        .posta
        .sync_previous_versions(Kind::Media, &m.id)
        .await
        .unwrap();
    b.posta.sync_restore_previous(old[0].seq).await.unwrap();
    b.posta.sync_fetch_media(&m.id).await.unwrap();
    sync(&b).await;
    sync(&a).await;
    let back = a.posta.get_media(&m.id).await.unwrap();
    assert_eq!(back.alt.as_deref(), Some("A red square"));
    a.posta.sync_fetch_media(&m.id).await.unwrap();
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
    a.posta.set_media_host(Some(std::sync::Arc::new(NoBucket)));
    let (m, p) = picture_post(&a, &ch.id, PostMode::Draft).await;
    sync(&a).await;
    let s = a.posta.sync_status().await.unwrap();
    assert_eq!(s.waiting, 1, "the picture");
    assert!(s.problem.unwrap().contains("no bucket"));
    let b = net.join("Home").await;
    assert_eq!(text(&b, &p.id).await, "with a picture");
    assert!(b.posta.sync_fetch_media(&m.id).await.is_err());

    net.reach(&a).await;
    sync(&a).await;
    let s = a.posta.sync_status().await.unwrap();
    assert_eq!((s.waiting, s.problem), (0, None));
    sync(&b).await;
    b.posta.sync_fetch_media(&m.id).await.unwrap();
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
    b.posta.set_media_host(Some(std::sync::Arc::new(NoBucket)));
    b.posta.update_post(&p.id, now).await.unwrap();
    b.clock.advance(Duration::minutes(5));
    send_due(&b).await;
    let now = b.post(&p.id).await;
    assert_eq!(now.status, PostStatus::Scheduled, "{:?}", now.error);
    net.reach(&b).await;
    b.clock.advance(Duration::minutes(10));
    send_due(&b).await;
    assert_eq!(b.post(&p.id).await.status, PostStatus::Published);
}

#[tokio::test]
async fn a_new_bucket_is_filled_again() {
    need_node!();
    let net = Net::new().await;
    let a = net.first("Work").await;
    let m = a.posta.import_media(png(a.dir.path())).await.unwrap();
    sync(&a).await;
    let keys = bucket_keys(&net.w).await;
    // Another bucket in Settings: same relay, nothing in it yet.
    WorkerBucket {
        url: net.w.url.clone(),
    }
    .delete(&keys[0])
    .await
    .unwrap();
    a.posta
        .set_media_bucket(common::worker::r2_bucket())
        .await
        .unwrap();
    sync(&a).await;
    assert_eq!(bucket_keys(&net.w).await, keys);
    let b = net.join("Home").await;
    b.posta.sync_fetch_media(&m.id).await.unwrap();
}
