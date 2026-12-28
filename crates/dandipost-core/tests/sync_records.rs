//! How a change made on one computer is merged on another (`docs/CONTRACT.md`,
//! "Sync"). Two databases and a stand-in for the relay's change store that
//! keeps the latest version of each record; no network, no encryption.

use std::collections::BTreeMap;

use dandipost_core::sync::{
    Applied, Envelope, Kind, SYNC_FORMAT, Stamp, apply, export, mark_pushed, outgoing,
    previous_versions, queue, restore_previous, retry_waiting, start_tracking,
};
use dandipost_core::{MemorySecretStore, SecretStore};
use rusqlite::Connection;
use serde_json::{Value, json};

struct Computer {
    name: &'static str,
    _dir: tempfile::TempDir,
    c: Connection,
    secrets: MemorySecretStore,
}

/// The relay: the latest version of each record, in the order it came.
#[derive(Default)]
struct Relay {
    seq: u64,
    records: BTreeMap<(String, String), (u64, Stamp, Envelope, &'static str)>,
}

impl Computer {
    fn new(name: &'static str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let c = dandipost_core::db::open(&dir.path().join("dandipost.db")).unwrap();
        start_tracking(&c).unwrap();
        Self {
            name,
            _dir: dir,
            c,
            secrets: MemorySecretStore::default(),
        }
    }

    /// Runs a change, later than any before it on any computer.
    fn run(&self, sql: &str) {
        std::thread::sleep(std::time::Duration::from_millis(2));
        self.c
            .execute_batch(sql)
            .unwrap_or_else(|e| panic!("{sql}: {e}"));
    }

    fn one(&self, sql: &str) -> String {
        self.c
            .query_row(sql, [], |r| r.get::<_, rusqlite::types::Value>(0))
            .map(|v| match v {
                rusqlite::types::Value::Null => "null".into(),
                rusqlite::types::Value::Integer(i) => i.to_string(),
                rusqlite::types::Value::Text(t) => t,
                other => format!("{other:?}"),
            })
            .unwrap_or_else(|e| format!("none ({e})"))
    }

    fn waiting(&self) -> i64 {
        self.one("SELECT COUNT(*) FROM sync_outbox")
            .parse()
            .unwrap()
    }

    fn push(&self, relay: &mut Relay) {
        for out in outgoing(&self.c, &self.secrets, 1000).unwrap() {
            let key = (out.kind.as_str().to_string(), out.id.clone());
            let newer = relay.records.get(&key).is_none_or(|r| r.1 < out.stamp);
            if newer {
                relay.seq += 1;
                relay
                    .records
                    .insert(key, (relay.seq, out.stamp.clone(), out.envelope, self.name));
                mark_pushed(&self.c, out.kind, &out.id, &out.stamp).unwrap();
            }
        }
    }

    fn pull(&self, relay: &Relay) -> Vec<Applied> {
        let mut all: Vec<_> = relay
            .records
            .iter()
            .filter(|(_, r)| r.3 != self.name)
            .collect();
        all.sort_by_key(|(_, r)| r.0);
        let mut out = Vec::new();
        for ((kind, id), (_, stamp, env, from)) in all {
            let kind = Kind::parse(kind).unwrap();
            out.push(apply(&self.c, &self.secrets, kind, id, env, stamp, from).unwrap());
        }
        retry_waiting(&self.c, &self.secrets).unwrap();
        out
    }
}

thread_local! {
    /// What a random run did, for when it goes wrong.
    static LOG: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
}

/// Until nobody has anything left to send or learn.
fn sync(relay: &mut Relay, all: &[&Computer]) {
    for round in 0.. {
        let before = relay.seq;
        for c in all {
            c.pull(relay);
            c.push(relay);
        }
        if relay.seq == before && all.iter().all(|c| c.waiting() == 0) {
            break;
        }
        if round == 10 {
            let left: Vec<_> = relay
                .records
                .iter()
                .filter(|(_, r)| r.0 + 6 > relay.seq)
                .map(|(k, r)| format!("{} {k:?} {:?}", r.3, r.2.body))
                .collect();
            panic!(
                "{}\nthe computers never agree: {left:#?}",
                LOG.with(|l| l.borrow().clone())
            );
        }
    }
    for c in all {
        c.pull(relay);
        assert_eq!(c.waiting(), 0, "{} has more to say after the end", c.name);
    }
}

const CHANNELS: &str = "
INSERT INTO channels (id, provider, external_id, name, created_at)
  VALUES ('c1', 'mock', 'e1', 'One', 't'), ('c2', 'mock', 'e2', 'Two', 't');";
const POSTS: &str = "
INSERT INTO posts (id, group_id, channel_id, parent_id, thread_index, content, status, publish_at, created_at, updated_at)
  VALUES ('p1', 'g', 'c1', NULL, 0, 'one', 'scheduled', 't', 't', 't'),
         ('p2', 'g', 'c1', 'p1', 1, 'two', 'scheduled', 't', 't', 't'),
         ('p3', 'g', 'c2', NULL, 0, 'one', 'scheduled', 't', 't', 't'),
         ('p4', 'g', 'c2', 'p3', 1, 'two', 'scheduled', 't', 't', 't');";

/// Two computers that both have the post.
fn pair() -> (Computer, Computer, Relay) {
    let (a, b) = (Computer::new("Work"), Computer::new("Home"));
    let mut r = Relay::default();
    a.run(CHANNELS);
    a.run(POSTS);
    sync(&mut r, &[&a, &b]);
    assert_eq!(b.one("SELECT COUNT(*) FROM posts"), "4");
    (a, b, r)
}

const TEXT: &str = "SELECT content FROM posts WHERE id = 'p1'";
const STATUS: &str = "SELECT status FROM posts WHERE id = 'p1'";

// ------------------------------------------------------------------- export

#[test]
fn a_thread_exports_as_one_content_record() {
    let a = Computer::new("Work");
    a.run(CHANNELS);
    a.run(POSTS);
    let body = export(&a.c, &a.secrets, Kind::PostContent, "g")
        .unwrap()
        .unwrap();
    let rows = body["rows"].as_array().unwrap();
    let ids: Vec<&str> = rows.iter().map(|r| r["id"].as_str().unwrap()).collect();
    assert_eq!(ids, ["p1", "p2", "p3", "p4"]);
    assert_eq!(rows[1]["content"], "two");
    assert_eq!(rows[1]["parent_id"], "p1");
    for local in ["status", "error", "release_id", "claim_owner", "relay_plan"] {
        assert!(rows[0].get(local).is_none(), "{local}");
    }
}

#[test]
fn a_deleted_record_exports_as_none() {
    let a = Computer::new("Work");
    for kind in Kind::ALL {
        assert_eq!(
            export(&a.c, &a.secrets, *kind, "gone").unwrap(),
            None,
            "{kind:?}"
        );
    }
}

#[test]
fn a_channel_secret_exports_from_the_keychain() {
    let a = Computer::new("Work");
    let s = json!({"accessToken": "t"}).as_object().unwrap().clone();
    a.secrets.set("c1", &s).unwrap();
    let body = export(&a.c, &a.secrets, Kind::Secret, "c1")
        .unwrap()
        .unwrap();
    assert_eq!(body["secrets"], Value::Object(s));
}

#[test]
fn a_files_place_on_this_computer_is_not_exported() {
    let a = Computer::new("Work");
    a.run("INSERT INTO media (id, path, mime, size, created_at) VALUES ('m', '/Users/me/m.png', 'image/png', 1, 't')");
    let body = export(&a.c, &a.secrets, Kind::Media, "m").unwrap().unwrap();
    assert!(!body.to_string().contains("/Users/me"));
}

// ------------------------------------------------------------ plain changes

#[test]
fn everything_reaches_the_other_computer() {
    let (a, b) = (Computer::new("Work"), Computer::new("Home"));
    let mut r = Relay::default();
    a.run("INSERT INTO customers VALUES ('cu', 'Shop', 't')");
    a.run(CHANNELS);
    a.run(POSTS);
    a.run(
        "UPDATE channels SET customer_id = 'cu', custom_name = 'Mine' WHERE id = 'c1';
         INSERT INTO settings VALUES ('time_zone', 'Asia/Singapore'), ('theme', 'dark');
         INSERT INTO media (id, path, mime, size, alt, created_at) VALUES ('m', 'here.png', 'image/png', 1, 'a cat', 't');
         INSERT INTO series (id, rule, template, anchor, last_at, created_at, updated_at) VALUES ('se', '{}', '{}', 't', 't', 't', 't');
         INSERT INTO templates VALUES ('te', 'n', 'body', 't', 't');
         INSERT INTO signatures VALUES ('si', 'n', 'sig', 'c1', 1, 't', 't');
         INSERT INTO sets VALUES ('st', 'n', '{}', 't', 't');
         INSERT INTO tags VALUES ('ta', 'Launch', '#f00', 't');
         INSERT INTO post_tags VALUES ('g', 'ta');
         INSERT INTO short_links VALUES ('p1', 'https://a.example', 'https://s/1', 'dub', 't');
         INSERT INTO feeds (id, url, template, etag, created_at, updated_at) VALUES ('fe', 'https://f', 'x', 'mine', 't', 't');
         INSERT INTO feed_items VALUES ('fe', 'i1', NULL, 'g', 't');
         INSERT INTO webhooks (id, name, url, created_at, updated_at) VALUES ('we', 'n', 'https://w', 't', 't');
         INSERT INTO plug_rules (id, channel_id, plug, likes, since, created_at, updated_at) VALUES ('pr', 'c1', 'repost', 10, 't', 't', 't');
         INSERT INTO plug_watch (id, rule_id, post_id, plug, channel_id, state, created_at, updated_at) VALUES ('pw', 'pr', 'p1', 'repost', 'c1', 'done', 't', 't');
         INSERT INTO plug_jobs (id, post_id, plug, channel_id, delay_minutes, state, created_at, updated_at) VALUES ('pj', 'p1', 'repost', 'c2', 0, 'unknown', 't', 't');
         INSERT INTO reply_rules (id, channel_id, keywords, reply, position, since, created_at, updated_at) VALUES ('rr', 'c1', '[]', 'hi', 0, 't', 't', 't');
         INSERT INTO reply_jobs (id, channel_id, comment_id, media_id, reply, state, created_at, updated_at) VALUES ('rj', 'c1', 'com', 'med', 'hi', 'done', 't', 't');",
    );
    a.secrets
        .set("c1", json!({"accessToken": "t"}).as_object().unwrap())
        .unwrap();
    queue(&a.c, Kind::Secret, "c1").unwrap();
    sync(&mut r, &[&a, &b]);
    for q in [
        "SELECT customer_id || custom_name || name FROM channels WHERE id = 'c1'",
        "SELECT value FROM settings WHERE key = 'time_zone'",
        "SELECT alt FROM media",
        "SELECT rule FROM series",
        "SELECT content FROM templates",
        "SELECT content || channel_id || auto_add FROM signatures",
        "SELECT content FROM sets",
        "SELECT t.name FROM post_tags p JOIN tags t ON t.id = p.tag_id WHERE p.group_id = 'g'",
        "SELECT short FROM short_links",
        "SELECT url FROM feeds",
        "SELECT item_key || group_id FROM feed_items",
        "SELECT url FROM webhooks",
        "SELECT likes FROM plug_rules",
        "SELECT state FROM plug_watch",
        "SELECT state FROM plug_jobs",
        "SELECT reply FROM reply_rules",
        "SELECT state FROM reply_jobs",
        "SELECT group_concat(content || status || thread_index || COALESCE(parent_id, '-')) FROM (SELECT * FROM posts ORDER BY id)",
    ] {
        assert_eq!(a.one(q), b.one(q), "{q}");
        assert!(!a.one(q).starts_with("none"), "{q}: {}", a.one(q));
    }
    assert_eq!(b.secrets.get("c1").unwrap().unwrap()["accessToken"], "t");
    // This computer's own things stayed.
    assert!(
        b.one("SELECT value FROM settings WHERE key = 'theme'")
            .starts_with("none")
    );
    assert_eq!(b.one("SELECT etag FROM feeds"), "null");
    assert_ne!(b.one("SELECT path FROM media"), "here.png");
}

#[test]
fn a_newer_remote_edit_replaces_the_local_one() {
    let (a, b, mut r) = pair();
    a.run("UPDATE posts SET content = 'edited' WHERE id = 'p1'");
    a.push(&mut r);
    assert!(b.pull(&r).contains(&Applied::Taken));
    assert_eq!(b.one(TEXT), "edited");
    // It had seen the version this replaced: nothing to keep.
    assert!(
        previous_versions(&b.c, Kind::PostContent, "g")
            .unwrap()
            .is_empty()
    );
}

#[test]
fn an_older_remote_edit_is_ignored() {
    let (a, b, mut r) = pair();
    a.run("UPDATE posts SET content = 'first' WHERE id = 'p1'");
    a.push(&mut r);
    b.run("UPDATE posts SET content = 'second' WHERE id = 'p1'");
    assert!(b.pull(&r).contains(&Applied::Stale));
    assert_eq!(b.one(TEXT), "second");
}

#[test]
fn applying_queues_nothing() {
    let (a, b, mut r) = pair();
    a.run("UPDATE posts SET content = 'x', status = 'published'; UPDATE channels SET name = 'x';");
    a.push(&mut r);
    b.pull(&r);
    assert_eq!(b.waiting(), 0);
    assert_eq!(
        b.one("SELECT value FROM sync_state WHERE key = 'applying'"),
        "0"
    );
}

#[test]
fn a_change_while_an_earlier_one_is_on_its_way_is_still_sent() {
    let (a, b, mut r) = pair();
    a.run("UPDATE posts SET content = 'first' WHERE id = 'p1'");
    let out = outgoing(&a.c, &a.secrets, 10).unwrap();
    a.run("UPDATE posts SET content = 'second' WHERE id = 'p1'");
    mark_pushed(&a.c, out[0].kind, &out[0].id, &out[0].stamp).unwrap();
    assert_eq!(a.waiting(), 1);
    sync(&mut r, &[&a, &b]);
    assert_eq!(b.one(TEXT), "second");
}

#[test]
fn removing_a_channel_from_a_post_removes_it_there_too() {
    let (a, b, mut r) = pair();
    a.run("DELETE FROM posts WHERE id = 'p3'");
    sync(&mut r, &[&a, &b]);
    assert_eq!(b.one("SELECT group_concat(id) FROM posts"), "p1,p2");
}

#[test]
fn deleting_reaches_the_other_computer() {
    let (a, b, mut r) = pair();
    a.run("DELETE FROM posts WHERE group_id = 'g'");
    a.run("INSERT INTO templates VALUES ('te', 'n', 'b', 't', 't'); DELETE FROM templates;");
    sync(&mut r, &[&a, &b]);
    assert_eq!(b.one("SELECT COUNT(*) FROM posts"), "0");
    assert_eq!(b.one("SELECT COUNT(*) FROM channels"), "2");
}

// ---------------------------------------------------------------- conflicts

#[test]
fn an_unsent_edit_is_kept_as_a_previous_version() {
    let (a, b, mut r) = pair();
    b.run("UPDATE posts SET content = 'from home' WHERE id = 'p1'");
    a.run("UPDATE posts SET content = 'from work' WHERE id = 'p1'");
    a.push(&mut r);
    assert!(b.pull(&r).contains(&Applied::KeptLocalAsPrevious));
    assert_eq!(b.one(TEXT), "from work");
    let kept = previous_versions(&b.c, Kind::PostContent, "g").unwrap();
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].device_name, "Work");
    assert_eq!(kept[0].body["rows"][0]["content"], "from home");
    let now = chrono::Utc::now();
    assert!((now - kept[0].changed_at).num_seconds().abs() < 60);
}

/// The earlier edit had already reached the relay when the later one,
/// made without knowing it, replaced it there.
#[test]
fn an_edit_already_sent_is_kept_too_when_one_that_never_saw_it_wins() {
    let (a, b, mut r) = pair();
    a.run("UPDATE posts SET content = 'from work' WHERE id = 'p1'");
    b.run("UPDATE posts SET content = 'from home' WHERE id = 'p1'");
    a.push(&mut r);
    b.push(&mut r);
    sync(&mut r, &[&a, &b]);
    for c in [&a, &b] {
        assert_eq!(c.one(TEXT), "from home", "{}", c.name);
    }
    let kept = previous_versions(&a.c, Kind::PostContent, "g").unwrap();
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].device_name, "Home");
    assert_eq!(kept[0].body["rows"][0]["content"], "from work");
}

#[test]
fn the_same_edit_on_both_is_no_conflict() {
    let (a, b, mut r) = pair();
    a.run("UPDATE posts SET content = 'same' WHERE id = 'p1'");
    b.run("UPDATE posts SET content = 'same' WHERE id = 'p1'");
    sync(&mut r, &[&a, &b]);
    for c in [&a, &b] {
        assert!(
            previous_versions(&c.c, Kind::PostContent, "g")
                .unwrap()
                .is_empty()
        );
    }
}

#[test]
fn a_version_whose_channel_is_gone_stays_in_the_list() {
    let (a, b, mut r) = pair();
    b.run("UPDATE posts SET content = 'from home' WHERE id = 'p1'");
    a.run("UPDATE posts SET content = 'from work' WHERE id = 'p1'");
    a.push(&mut r);
    b.pull(&r);
    let seq = previous_versions(&b.c, Kind::PostContent, "g").unwrap()[0].seq;
    b.run("DELETE FROM channels");
    let e = restore_previous(&b.c, seq).unwrap_err();
    assert!(e.to_string().contains("no longer connected"), "{e}");
    let left = previous_versions(&b.c, Kind::PostContent, "g").unwrap();
    assert!(left.iter().any(|v| v.seq == seq), "nothing is lost");

    // The same for what belongs to one channel, and the channel's own look.
    for (kind, id, body) in [
        (
            "signature",
            "s1",
            json!({ "name": "Hi", "channel_id": "c1" }),
        ),
        ("channel_org", "c1", json!({ "custom_name": "Mine" })),
    ] {
        b.c.execute(
            "INSERT INTO sync_previous (kind, id, stamp, device_name, body, kept_at) \
             VALUES (?1, ?2, '1798368860019-000000-b', 'Work', ?3, '2026-12-27T10:00:00Z')",
            [kind, id, &body.to_string()],
        )
        .unwrap();
        let seq = b.c.last_insert_rowid();
        let e = restore_previous(&b.c, seq).unwrap_err();
        assert!(e.to_string().contains("no longer connected"), "{kind}: {e}");
    }
}

#[test]
fn restoring_a_previous_version_is_a_new_edit() {
    let (a, b, mut r) = pair();
    b.run("UPDATE posts SET content = 'from home' WHERE id = 'p1'");
    a.run("UPDATE posts SET content = 'from work' WHERE id = 'p1'");
    a.push(&mut r);
    b.pull(&r);
    let kept = previous_versions(&b.c, Kind::PostContent, "g").unwrap();
    restore_previous(&b.c, kept[0].seq).unwrap();
    assert_eq!(b.one(TEXT), "from home");
    // The one it replaced takes its place, so this can be undone.
    let undo = previous_versions(&b.c, Kind::PostContent, "g").unwrap();
    assert_eq!(undo.len(), 1);
    assert_eq!(undo[0].body["rows"][0]["content"], "from work");
    assert_eq!(b.waiting(), 1);
    sync(&mut r, &[&a, &b]);
    assert_eq!(a.one(TEXT), "from home");
    assert!(
        previous_versions(&a.c, Kind::PostContent, "g")
            .unwrap()
            .is_empty()
    );
}

#[test]
fn a_secret_is_never_kept_in_the_database() {
    let (a, b, mut r) = pair();
    for (c, token) in [(&b, "home-token"), (&a, "work-token")] {
        c.run("");
        c.secrets
            .set("c1", json!({"accessToken": token}).as_object().unwrap())
            .unwrap();
        queue(&c.c, Kind::Secret, "c1").unwrap();
    }
    sync(&mut r, &[&a, &b]);
    assert_eq!(
        b.secrets.get("c1").unwrap().unwrap()["accessToken"],
        "work-token"
    );
    assert_eq!(b.one("SELECT COUNT(*) FROM sync_previous"), "0");
}

// ------------------------------------------------------------ sent posts

#[test]
fn a_stale_edit_never_changes_or_reschedules_a_sent_post() {
    for sent in ["publishing", "published"] {
        let (a, b, mut r) = pair();
        a.run(&format!(
            "UPDATE posts SET status = '{sent}' WHERE channel_id = 'c1'"
        ));
        // Home doesn't know, and edits both channels' posts.
        b.run(
            "UPDATE posts SET content = 'too late', publish_at = 'later' WHERE id IN ('p1', 'p3')",
        );
        b.push(&mut r);
        assert!(a.pull(&r).contains(&Applied::RefusedSentPost), "{sent}");
        assert_eq!(a.one(STATUS), sent);
        sync(&mut r, &[&a, &b]);
        for c in [&a, &b] {
            assert_eq!(c.one(TEXT), "one", "{sent} {}", c.name);
            assert_eq!(c.one(STATUS), sent, "{}", c.name);
            // The other channel's post hadn't gone out: its edit counts.
            assert_eq!(
                c.one("SELECT content FROM posts WHERE id = 'p3'"),
                "too late"
            );
        }
        let kept = previous_versions(&a.c, Kind::PostContent, "g").unwrap();
        assert_eq!(kept[0].device_name, "Home");
        assert_eq!(kept[0].body["rows"][0]["content"], "too late");
    }
}

/// "Edit on the platform" changes the text of a post that is out.
#[test]
fn an_edit_of_a_published_post_by_someone_who_knew_is_taken() {
    let (a, b, mut r) = pair();
    a.run("UPDATE posts SET status = 'published'");
    sync(&mut r, &[&a, &b]);
    b.run("UPDATE posts SET content = 'typo fixed' WHERE id = 'p1'");
    sync(&mut r, &[&a, &b]);
    assert_eq!(a.one(TEXT), "typo fixed");
}

/// Deleted at home to cancel it, not knowing it had gone out.
#[test]
fn a_post_that_went_out_survives_a_deletion_that_did_not_know() {
    let (a, b, mut r) = pair();
    a.run("UPDATE posts SET status = 'published', release_url = 'https://p'");
    b.run("DELETE FROM posts");
    sync(&mut r, &[&a, &b]);
    for c in [&a, &b] {
        assert_eq!(
            c.one("SELECT COUNT(*) FROM posts WHERE status = 'published'"),
            "4",
            "{}",
            c.name
        );
    }
    // Deleted knowing it: gone.
    b.run("DELETE FROM posts");
    sync(&mut r, &[&a, &b]);
    assert_eq!(a.one("SELECT COUNT(*) FROM posts"), "0");
}

#[test]
fn sending_state_only_moves_forward() {
    let (a, b, mut r) = pair();
    a.run("UPDATE posts SET status = 'published', release_url = 'https://p' WHERE id = 'p1'");
    a.push(&mut r);
    // Home, not knowing, changes another channel's status later: its record
    // is the newest, and still says p1 is scheduled.
    b.run("UPDATE posts SET status = 'needs_review' WHERE id = 'p3'");
    b.push(&mut r);
    let c = Computer::new("Laptop");
    sync(&mut r, &[&a, &b, &c]);
    for x in [&a, &b, &c] {
        assert_eq!(x.one(STATUS), "published", "{}", x.name);
        assert_eq!(
            x.one("SELECT release_url FROM posts WHERE id = 'p1'"),
            "https://p"
        );
        assert_eq!(
            x.one("SELECT status FROM posts WHERE id = 'p3'"),
            "needs_review"
        );
    }
}

#[test]
fn trying_again_goes_back_on_every_computer() {
    let (a, b, mut r) = pair();
    a.run("UPDATE posts SET status = 'failed', error = 'no' WHERE id = 'p1'");
    sync(&mut r, &[&a, &b]);
    b.run("UPDATE posts SET status = 'scheduled', error = NULL WHERE id = 'p1'");
    sync(&mut r, &[&a, &b]);
    assert_eq!(a.one(STATUS), "scheduled");
    // Late news about the first try changes nothing.
    a.run("UPDATE posts SET status = 'publishing' WHERE id = 'p1'");
    sync(&mut r, &[&a, &b]);
    assert_eq!(b.one(STATUS), "publishing");
}

/// Work sent it; home, offline, had seen it fail before and tries again.
#[test]
fn trying_again_never_undoes_a_post_that_went_out() {
    let (a, b, mut r) = pair();
    b.run("UPDATE posts SET status = 'failed' WHERE id = 'p1'");
    a.run("UPDATE posts SET status = 'published' WHERE id = 'p1'");
    b.run("UPDATE posts SET status = 'scheduled' WHERE id = 'p1'");
    sync(&mut r, &[&a, &b]);
    for c in [&a, &b] {
        assert_eq!(c.one(STATUS), "published", "{}", c.name);
    }
}

#[test]
fn old_news_about_a_first_try_does_not_end_the_second() {
    let (a, b, mut r) = pair();
    a.run("UPDATE posts SET status = 'failed' WHERE id = 'p1'");
    sync(&mut r, &[&a, &b]);
    // Home tries again; work, offline, only marks the old failure reviewed.
    b.run("UPDATE posts SET status = 'scheduled' WHERE id = 'p1'");
    a.run("UPDATE posts SET status = 'needs_review' WHERE id = 'p1'");
    sync(&mut r, &[&a, &b]);
    for c in [&a, &b] {
        assert_eq!(c.one(STATUS), "scheduled", "{}", c.name);
    }
}

// --------------------------------------------------- channels, order, twins

#[test]
fn deleting_a_channel_keeps_its_scheduled_posts_as_previous_versions() {
    let (a, b, mut r) = pair();
    // A post only home knows about, on the channel work removes.
    b.run(
        "INSERT INTO posts (id, group_id, channel_id, content, status, created_at, updated_at) \
         VALUES ('px', 'gx', 'c1', 'unsent', 'scheduled', 't', 't')",
    );
    a.run("DELETE FROM channels WHERE id = 'c1'");
    a.push(&mut r);
    b.pull(&r);
    assert_eq!(b.one("SELECT COUNT(*) FROM channels WHERE id = 'c1'"), "0");
    let kept = previous_versions(&b.c, Kind::PostContent, "gx").unwrap();
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].body["rows"][0]["content"], "unsent");
    sync(&mut r, &[&a, &b]);
}

#[test]
fn a_record_that_comes_before_what_it_needs_waits_for_it() {
    let (a, b) = (Computer::new("Work"), Computer::new("Home"));
    a.run(CHANNELS);
    a.run(POSTS);
    let out = outgoing(&a.c, &a.secrets, 100).unwrap();
    let give = |kind: Kind| {
        for o in out.iter().filter(|o| o.kind == kind) {
            let got = apply(
                &b.c,
                &b.secrets,
                o.kind,
                &o.id,
                &o.envelope,
                &o.stamp,
                "Work",
            )
            .unwrap();
            let want = if kind == Kind::Channel {
                Applied::Taken
            } else {
                Applied::Waiting
            };
            assert_eq!(got, want, "{kind:?}");
        }
    };
    give(Kind::PostSending);
    give(Kind::PostContent);
    give(Kind::Channel);
    assert_eq!(b.one("SELECT COUNT(*) FROM posts"), "0");
    retry_waiting(&b.c, &b.secrets).unwrap();
    assert_eq!(
        b.one("SELECT COUNT(*) FROM posts WHERE status = 'scheduled'"),
        "4"
    );
    assert_eq!(b.one("SELECT COUNT(*) FROM sync_waiting"), "0");
    assert_eq!(b.waiting(), 0);
}

/// Until its status arrives a new post must not look ready to send.
#[test]
fn a_post_without_its_status_is_a_draft() {
    let (a, b) = (Computer::new("Work"), Computer::new("Home"));
    a.run(CHANNELS);
    a.run(POSTS);
    for o in outgoing(&a.c, &a.secrets, 100).unwrap() {
        if o.kind != Kind::PostSending {
            apply(
                &b.c,
                &b.secrets,
                o.kind,
                &o.id,
                &o.envelope,
                &o.stamp,
                "Work",
            )
            .unwrap();
        }
    }
    retry_waiting(&b.c, &b.secrets).unwrap();
    assert_eq!(
        b.one("SELECT COUNT(*) FROM posts WHERE status = 'draft'"),
        "4"
    );
}

#[test]
fn the_same_tag_and_group_made_on_two_computers_become_one() {
    let (a, b, mut r) = pair();
    a.run(
        "INSERT INTO tags VALUES ('t-b', 'Launch', '#f00', 't'); INSERT INTO post_tags VALUES ('g', 't-b'); \
         INSERT INTO customers VALUES ('cu-b', 'Shop', 't'); UPDATE channels SET customer_id = 'cu-b' WHERE id = 'c1';",
    );
    b.run(
        "INSERT INTO tags VALUES ('t-a', 'launch', '#0f0', 't'); INSERT INTO post_tags VALUES ('other', 't-a'); \
         INSERT INTO customers VALUES ('cu-a', 'shop', 't'); UPDATE channels SET customer_id = 'cu-a' WHERE id = 'c2';",
    );
    sync(&mut r, &[&a, &b]);
    for c in [&a, &b] {
        assert_eq!(
            c.one("SELECT group_concat(id) FROM tags"),
            "t-a",
            "{}",
            c.name
        );
        assert_eq!(
            c.one(
                "SELECT group_concat(group_id || tag_id) FROM (SELECT * FROM post_tags ORDER BY 1)"
            ),
            "gt-a,othert-a"
        );
        assert_eq!(c.one("SELECT group_concat(id) FROM customers"), "cu-a");
        assert_eq!(
            c.one("SELECT COUNT(*) FROM channels WHERE customer_id = 'cu-a'"),
            "2"
        );
    }
}

#[test]
fn the_same_account_connected_on_two_computers_becomes_one_channel() {
    let (a, b) = (Computer::new("Work"), Computer::new("Home"));
    let mut r = Relay::default();
    for (c, id, post) in [(&a, "c-b", "pa"), (&b, "c-a", "pb")] {
        c.run(&format!(
            "INSERT INTO channels (id, provider, external_id, name, created_at) VALUES ('{id}', 'mock', 'e', 'One', 't'); \
             INSERT INTO posts (id, group_id, channel_id, content, status, created_at, updated_at) \
               VALUES ('{post}', 'g-{post}', '{id}', 'x', 'scheduled', 't', 't'); \
             INSERT INTO sets VALUES ('set-{post}', 'n', '{{\"channelIds\":[\"{id}\"]}}', 't', 't');"
        ));
    }
    sync(&mut r, &[&a, &b]);
    for c in [&a, &b] {
        assert_eq!(
            c.one("SELECT group_concat(id) FROM channels"),
            "c-a",
            "{}",
            c.name
        );
        assert_eq!(
            c.one("SELECT COUNT(*) FROM posts WHERE channel_id = 'c-a' AND status = 'scheduled'"),
            "2"
        );
        assert_eq!(
            c.one("SELECT COUNT(*) FROM sets WHERE content LIKE '%c-a%'"),
            "2"
        );
    }
}

// ------------------------------------------------------- versions, actions

#[test]
fn a_newer_format_changes_nothing() {
    let (a, b, _) = pair();
    a.run("UPDATE posts SET content = 'future' WHERE id = 'p1'");
    let mut o = outgoing(&a.c, &a.secrets, 10).unwrap().remove(0);
    o.envelope.format = SYNC_FORMAT + 1;
    let got = apply(
        &b.c,
        &b.secrets,
        o.kind,
        &o.id,
        &o.envelope,
        &o.stamp,
        "Work",
    )
    .unwrap();
    assert_eq!(got, Applied::NewerFormat);
    assert_eq!(b.one(TEXT), "one");
    o.envelope.format = SYNC_FORMAT;
    let got = apply(
        &b.c,
        &b.secrets,
        o.kind,
        &o.id,
        &o.envelope,
        &o.stamp,
        "Work",
    )
    .unwrap();
    assert_eq!(got, Applied::Taken, "taken after an update");
}

#[test]
fn a_finished_action_from_another_computer_is_never_done_again() {
    let (a, b, mut r) = pair();
    let row = |id: &str, state: &str| {
        format!(
            "INSERT INTO plug_jobs (id, post_id, plug, channel_id, delay_minutes, state, created_at, updated_at) \
               VALUES ('{id}', 'p1', 'repost', 'c2', 0, '{state}', 't', 't'); \
             INSERT INTO reply_jobs (id, channel_id, comment_id, media_id, reply, state, created_at, updated_at) \
               VALUES ('{id}', 'c1', 'com', 'med', 'hi', '{state}', 't', 't');"
        )
    };
    a.run(&row("ja", "done"));
    b.run(&row("jb", "waiting"));
    sync(&mut r, &[&a, &b]);
    assert_eq!(b.one("SELECT group_concat(state) FROM plug_jobs"), "done");
    assert_eq!(b.one("SELECT group_concat(state) FROM reply_jobs"), "done");
    // And news that it wasn't done doesn't reopen it.
    let (c, d, mut r) = pair();
    c.run(&row("jc", "done"));
    d.run(&row("jd", "cancelled"));
    sync(&mut r, &[&c, &d]);
    for x in [&c, &d] {
        assert_eq!(x.one("SELECT state FROM plug_jobs"), "done", "{}", x.name);
    }
}

#[test]
fn seeing_a_change_from_a_fast_clock_keeps_later_edits_later() {
    let (a, b, mut r) = pair();
    let ahead = Stamp {
        ms: chrono::Utc::now().timestamp_millis() + 600_000,
        counter: 0,
        device: "x".into(),
    };
    a.c.execute(
        "UPDATE sync_state SET value = ?1 WHERE key = 'clock'",
        [ahead.to_string()],
    )
    .unwrap();
    a.run("UPDATE posts SET content = 'fast' WHERE id = 'p1'");
    sync(&mut r, &[&a, &b]);
    b.run("UPDATE posts SET content = 'after' WHERE id = 'p1'");
    sync(&mut r, &[&a, &b]);
    assert_eq!(a.one(TEXT), "after");
}

// ------------------------------------------------------ any order, any mix

/// SplitMix64: the same numbers for the same seed.
struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((z ^ (z >> 31)) % n as u64) as usize
    }
}

/// Three computers make random changes, sync now and then in random order,
/// and must end up with the same workspace, with nothing sent ever lost.
#[test]
fn any_mix_of_changes_ends_the_same_everywhere() {
    let runs: u64 = std::env::var("SYNC_RUNS")
        .ok()
        .and_then(|r| r.parse().ok())
        .unwrap_or(25);
    let first: u64 = std::env::var("SYNC_SEED")
        .ok()
        .and_then(|r| r.parse().ok())
        .unwrap_or(0);
    for seed in first..first + runs {
        let all = [Computer::new("A"), Computer::new("B"), Computer::new("C")];
        let mut relay = Relay::default();
        all[0].run(CHANNELS);
        all[0].run(POSTS);
        sync(&mut relay, &all.iter().collect::<Vec<_>>());
        let mut log = Vec::new();
        let mut published: Vec<String> = Vec::new();
        let mut channel_gone = false;
        let skip: Vec<usize> = std::env::var("SYNC_SKIP")
            .map(|s| s.split(',').filter_map(|n| n.parse().ok()).collect())
            .unwrap_or_default();
        for step in 0..30 {
            let mut rng = Rng(seed * 1000 + step as u64);
            if skip.contains(&step) {
                continue;
            }
            let c = &all[rng.below(3)];
            let post = ["p1", "p2", "p3", "p4"][rng.below(4)];
            let status = c.one(&format!("SELECT status FROM posts WHERE id = '{post}'"));
            let is = |q: String| c.one(&q) != "0";
            let first_out = !is(format!(
                "SELECT COUNT(*) FROM posts p JOIN posts r ON r.parent_id = p.id \
                 WHERE r.id = '{post}' AND p.status <> 'published'"
            ));
            let reply_out = is(format!(
                "SELECT COUNT(*) FROM posts WHERE parent_id = '{post}' AND status = 'published'"
            ));
            let sql = match rng.below(16) {
                0 | 1 => format!("UPDATE posts SET content = 's{step}' WHERE id = '{post}'"),
                2 => format!("UPDATE posts SET publish_at = 's{step}' WHERE group_id = 'g'"),
                // A thread goes out in order.
                3 if first_out && status == "scheduled" && published.iter().all(|p| *p != post) => {
                    // One sender (the claim table sees to that).
                    published.push(post.to_string());
                    format!("UPDATE posts SET status = 'published', release_url = 'u{step}' WHERE id = '{post}'")
                }
                4 if status == "scheduled" => {
                    format!("UPDATE posts SET status = 'failed', error = 'e{step}' WHERE id = '{post}'")
                }
                5 if status == "failed" => {
                    format!("UPDATE posts SET status = 'scheduled', error = NULL WHERE id = '{post}'")
                }
                6 if status != "published" && !reply_out => {
                    format!("DELETE FROM posts WHERE id = '{post}'")
                }
                7 => format!(
                    "INSERT OR IGNORE INTO tags VALUES ('t{}{step}', 'T{}', '#0', 't')",
                    c.name,
                    rng.below(3)
                ),
                8 => "INSERT OR IGNORE INTO post_tags SELECT 'g', id FROM tags ORDER BY random() LIMIT 1".into(),
                9 => format!("UPDATE channels SET custom_name = 's{step}' WHERE id = 'c1'"),
                10 => format!("INSERT INTO settings VALUES ('time_zone', 's{step}') ON CONFLICT(key) DO UPDATE SET value = excluded.value"),
                11 if step % 4 == 0 => {
                    channel_gone = true;
                    "DELETE FROM channels WHERE id = 'c2'".into()
                }
                12 => format!(
                    "INSERT OR IGNORE INTO channels (id, provider, external_id, name, created_at) \
                       VALUES ('n{}', 'mock', 'new', 'New', 't'); \
                     INSERT INTO posts (id, group_id, channel_id, content, status, created_at, updated_at) \
                       SELECT 'q{step}', 'q{step}', id, 'q', 'scheduled', 't', 't' FROM channels \
                       WHERE external_id = 'new'",
                    c.name
                ),
                _ => {
                    c.pull(&relay);
                    c.push(&mut relay);
                    log.push(format!("{} syncs", c.name));
                    continue;
                }
            };
            c.run(&sql);
            log.push(format!("{}: {sql}", c.name));
        }
        LOG.with(|l| *l.borrow_mut() = format!("seed {seed}: {log:#?}"));
        sync(&mut relay, &all.iter().collect::<Vec<_>>());
        LOG.with(|l| l.borrow_mut().clear());
        for q in [
            "SELECT group_concat(id || content || status || COALESCE(publish_at, '-') || COALESCE(release_url, '-') || COALESCE(error, '-') || COALESCE(parent_id, '-'), ' ') FROM (SELECT * FROM posts ORDER BY id)",
            "SELECT group_concat(id || name) FROM (SELECT * FROM tags ORDER BY id)",
            "SELECT group_concat(group_id || tag_id) FROM (SELECT * FROM post_tags ORDER BY 1, 2)",
            "SELECT custom_name FROM channels WHERE id = 'c1'",
            "SELECT group_concat(id) FROM (SELECT * FROM channels ORDER BY id)",
            "SELECT group_concat(id || channel_id) FROM (SELECT * FROM posts ORDER BY id)",
            "SELECT value FROM settings WHERE key = 'time_zone'",
        ] {
            let got: Vec<String> = all.iter().map(|c| c.one(q)).collect();
            assert!(
                got[0] == got[1] && got[1] == got[2],
                "seed {seed}: {got:#?}\n{log:#?}"
            );
        }
        for p in &published {
            if channel_gone && matches!(p.as_str(), "p3" | "p4") {
                continue;
            }
            assert_eq!(
                all[0].one(&format!("SELECT status FROM posts WHERE id = '{p}'")),
                "published",
                "seed {seed} lost {p}: {log:#?}"
            );
        }
    }
}

/// What the platform holds until its time (YouTube) is neither due on the
/// other computers nor free to send, until the platform lets it go.
#[test]
fn a_post_the_platform_holds_is_held_on_every_computer() {
    let (a, b, mut r) = pair();
    a.run("UPDATE posts SET status = 'publishing' WHERE id = 'p1'");
    a.run("INSERT OR REPLACE INTO sync_rounds (post_id, claim) VALUES ('p1', 70)");
    a.run(
        "UPDATE posts SET status = 'scheduled', handed_off = 1, send_from = 'platform', \
         release_id = 'yt1' WHERE id = 'p1'",
    );
    sync(&mut r, &[&a, &b]);
    let held = "SELECT status || ' ' || handed_off || ' ' || release_id || ' ' || send_from \
                FROM posts WHERE id = 'p1'";
    assert_eq!(b.one(held), "scheduled 1 yt1 platform");
    let settled = "SELECT settled FROM sync_rounds WHERE post_id = 'p1'";
    assert_eq!(b.one(settled), "0", "it may still go out there");
    // Home changes it: the platform's copy is removed, and it is an
    // ordinary scheduled post again.
    b.run("UPDATE posts SET handed_off = 0, release_id = NULL, send_from = 'this_computer' WHERE id = 'p1'");
    sync(&mut r, &[&a, &b]);
    assert_eq!(
        a.one("SELECT status || ' ' || handed_off || ' ' || send_from FROM posts WHERE id = 'p1'"),
        "scheduled 0 this_computer"
    );
    assert_eq!(a.one(settled), "70");
}

/// Which attempt is over is learned also from a state that loses.
#[test]
fn an_attempt_that_is_over_is_known_to_both_whatever_state_wins() {
    let (a, b, mut r) = pair();
    // Work's attempt failed for now, and will be tried again.
    a.run("UPDATE posts SET status = 'publishing' WHERE id = 'p1'");
    a.run("INSERT OR REPLACE INTO sync_rounds (post_id, claim) VALUES ('p1', 70)");
    a.run("UPDATE posts SET status = 'scheduled' WHERE id = 'p1'");
    // Home, offline, put it back to a draft and scheduled it again, twice.
    for status in ["draft", "scheduled", "draft", "scheduled"] {
        b.run(&format!(
            "UPDATE posts SET status = '{status}' WHERE id = 'p1'"
        ));
    }
    let settled = "SELECT settled FROM sync_rounds WHERE post_id = 'p1'";
    assert_eq!(
        b.one(settled),
        "0",
        "an edit says nothing about the attempt"
    );
    sync(&mut r, &[&a, &b]);
    for c in [&a, &b] {
        assert_eq!(c.one(settled), "70", "{}", c.name);
    }
}
