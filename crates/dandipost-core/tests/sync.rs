//! Multi-device sync, one computer at a time: stamps, the sync key, the
//! outbox and the merge rules (`docs/CONTRACT.md`, "Sync"). Several computers
//! against the real relay Worker: `sync_e2e.rs`.

use dandipost_core::sync::{PairingCode, Stamp, SyncKey};

fn stamp(ms: i64, counter: u32, device: &str) -> Stamp {
    Stamp {
        ms,
        counter,
        device: device.into(),
    }
}

// ------------------------------------------------------------------- stamps

#[test]
fn stamps_order_by_time_then_counter_then_device() {
    assert!(stamp(1, 9, "z") < stamp(2, 0, "a"));
    assert!(stamp(5, 1, "z") < stamp(5, 2, "a"));
    assert!(stamp(5, 1, "a") < stamp(5, 1, "b"));
}

#[test]
fn a_clock_never_goes_backwards() {
    let first = Stamp::after(None, 1000, "a");
    let second = Stamp::after(Some(&first), 900, "a");
    assert_eq!(first, stamp(1000, 0, "a"));
    assert_eq!(second, stamp(1000, 1, "a"));
    assert_eq!(Stamp::after(Some(&second), 1001, "a"), stamp(1001, 0, "a"));
}

/// Another computer's clock is far ahead: an edit made here after seeing its
/// change still counts as later.
#[test]
fn an_edit_after_a_remote_stamp_is_later_than_it() {
    let remote = stamp(10_000_000, 3, "zzz");
    let here = Stamp::after(Some(&remote), 1000, "aaa");
    assert!(here > remote);
    assert_eq!(here, stamp(10_000_000, 4, "aaa"));
}

#[test]
fn a_full_counter_moves_on_to_the_next_millisecond() {
    let last = stamp(1000, 999_999, "a");
    let next = Stamp::after(Some(&last), 1000, "a");
    assert_eq!(next, stamp(1001, 0, "a"));
    assert!(next.to_string() > last.to_string());
}

#[test]
fn stamp_text_sorts_like_stamps() {
    let mut all = Vec::new();
    for i in 0..50i64 {
        all.push(stamp(
            (i * 7919) % 13 * 100_000_000_000,
            ((i * 31) % 17) as u32 * 60_000,
            ["a", "b", "0f"][(i % 3) as usize],
        ));
    }
    for a in &all {
        assert_eq!(&a.to_string().parse::<Stamp>().unwrap(), a);
        for b in &all {
            assert_eq!(a.to_string().cmp(&b.to_string()), a.cmp(b), "{a} {b}");
        }
    }
}

#[test]
fn text_that_is_not_a_stamp_is_refused() {
    for s in [
        "",
        "12",
        "x-1-a",
        "0000000001000-000001",
        "0000000001000-000001-",
    ] {
        assert!(s.parse::<Stamp>().is_err(), "{s:?}");
    }
}

/// The app and the MCP server share a database but no memory: the last stamp
/// is handed in from the database, so either one's edit follows the other's.
#[test]
fn the_sql_function_follows_the_stamp_it_is_given() {
    let dir = tempfile::tempdir().unwrap();
    let c = dandipost_core::db::open(&dir.path().join("dandipost.db")).unwrap();
    let next = |last: Option<&str>| -> Stamp {
        c.query_row("SELECT posta_stamp(?1, 'dev')", [last], |r| {
            r.get::<_, String>(0)
        })
        .unwrap()
        .parse()
        .unwrap()
    };
    let now = chrono::Utc::now().timestamp_millis();
    assert!((next(None).ms - now).abs() < 60_000);
    let ahead = stamp(now + 3_600_000, 7, "other");
    assert_eq!(next(Some(&ahead.to_string())), stamp(ahead.ms, 8, "dev"));
}

// ------------------------------------------------------------- the sync key

#[test]
fn sealed_data_opens_only_with_its_key() {
    let key = SyncKey::generate();
    let sealed = key.seal("post:1", b"x");
    assert_eq!(key.open("post:1", &sealed).unwrap(), b"x");
    assert!(SyncKey::generate().open("post:1", &sealed).is_err());
    for i in 0..sealed.len() {
        let mut bad = sealed.clone();
        bad[i] ^= 1;
        assert!(key.open("post:1", &bad).is_err(), "byte {i}");
    }
    assert!(key.open("post:1", &sealed[..5]).is_err());
    assert_ne!(sealed, key.seal("post:1", b"x"));
}

/// Whoever holds the relay's storage can't pass one record off as another.
#[test]
fn sealed_data_opens_only_as_what_it_was_sealed_for() {
    let key = SyncKey::generate();
    let sealed = key.seal("post:1", b"x");
    assert!(key.open("post:2", &sealed).is_err());
}

#[test]
fn a_key_survives_being_saved_and_never_prints_itself() {
    let key = SyncKey::generate();
    let text = key.to_text();
    let again = SyncKey::from_text(&text).unwrap();
    assert_eq!(again.open("a", &key.seal("a", b"x")).unwrap(), b"x");
    assert!(!format!("{key:?}").contains(&text));
    assert!(SyncKey::from_text("short").is_err());
}

/// Records, claims and files keep their names when a computer is removed, so
/// that what was claimed or done stays so; what they say needs the new key.
#[test]
fn a_new_key_keeps_the_names_and_opens_nothing_old() {
    let old = SyncKey::generate();
    let new = old.renewed();
    assert_eq!(new.blind("post:1"), old.blind("post:1"));
    assert_ne!(SyncKey::generate().blind("post:1"), old.blind("post:1"));
    assert!(new.open("a", &old.seal("a", b"x")).is_err());
    assert!(old.open("a", &new.seal("a", b"x")).is_err());
    // What a claim is about: ids, which both have.
    assert_eq!(new.open_name("a", &old.seal_name("a", b"x")).unwrap(), b"x");
    assert!(new.open("a", &new.seal_name("a", b"x")).is_err());
    assert_eq!(SyncKey::from_text(&new.to_text()).unwrap(), new);
}

// --------------------------------------------------------------- the outbox

mod common;

use dandipost_core::sync::{Kind, is_synced_setting, start_tracking, stop_tracking};
use rusqlite::Connection;

/// A database with tracking on and one row in every table sync cares about.
struct Db {
    _dir: tempfile::TempDir,
    c: Connection,
}

const ROWS: &str = "
INSERT INTO customers (id, name, created_at) VALUES ('cu', 'Shop', 't');
INSERT INTO channels (id, provider, external_id, name, created_at)
  VALUES ('c1', 'mock', 'e1', 'One', 't'), ('c2', 'mock', 'e2', 'Two', 't');
INSERT INTO media (id, path, mime, size, created_at) VALUES ('m', 'm.png', 'image/png', 1, 't');
INSERT INTO series (id, rule, template, anchor, last_at, created_at, updated_at)
  VALUES ('se', '{}', '{}', 't', 't', 't', 't');
INSERT INTO posts (id, group_id, channel_id, parent_id, thread_index, content, status, created_at, updated_at)
  VALUES ('p1', 'g', 'c1', NULL, 0, 'one', 'scheduled', 't', 't'),
         ('p2', 'g', 'c1', 'p1', 1, 'two', 'scheduled', 't', 't'),
         ('p3', 'g', 'c2', NULL, 0, 'one', 'scheduled', 't', 't');
INSERT INTO templates (id, name, content, created_at, updated_at) VALUES ('te', 'n', 'c', 't', 't');
INSERT INTO signatures (id, name, content, created_at, updated_at) VALUES ('si', 'n', 'c', 't', 't');
INSERT INTO sets (id, name, content, created_at, updated_at) VALUES ('st', 'n', '{}', 't', 't');
INSERT INTO tags (id, name, color, created_at) VALUES ('ta', 'Launch', '#f00', 't');
INSERT INTO short_links (post_id, original, short, service, created_at)
  VALUES ('p1', 'https://a.example', 'https://s/1', 'dub', 't');
INSERT INTO feeds (id, url, template, created_at, updated_at) VALUES ('fe', 'https://f', '{title}', 't', 't');
INSERT INTO webhooks (id, name, url, created_at, updated_at) VALUES ('we', 'n', 'https://w', 't', 't');
INSERT INTO plug_rules (id, channel_id, plug, likes, since, created_at, updated_at)
  VALUES ('pr', 'c1', 'repost', 10, 't', 't', 't');
INSERT INTO plug_watch (id, rule_id, post_id, plug, channel_id, state, created_at, updated_at)
  VALUES ('pw', 'pr', 'p1', 'repost', 'c1', 'watching', 't', 't');
INSERT INTO plug_jobs (id, post_id, plug, channel_id, delay_minutes, state, created_at, updated_at)
  VALUES ('pj', 'p1', 'repost', 'c2', 0, 'waiting', 't', 't');
INSERT INTO reply_rules (id, channel_id, keywords, reply, position, since, created_at, updated_at)
  VALUES ('rr', 'c1', '[]', 'hi', 0, 't', 't', 't');
INSERT INTO reply_jobs (id, channel_id, comment_id, media_id, reply, state, created_at, updated_at)
  VALUES ('rj', 'c1', 'com', 'med', 'hi', 'waiting', 't', 't');
";

impl Db {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let c = dandipost_core::db::open(&dir.path().join("dandipost.db")).unwrap();
        c.execute_batch(ROWS).unwrap();
        start_tracking(&c).unwrap();
        Self { _dir: dir, c }
    }

    /// Runs `sql` and returns the records it queued, sorted.
    fn queued(&self, sql: &str) -> Vec<String> {
        self.c.execute("DELETE FROM sync_outbox", []).unwrap();
        self.c
            .execute_batch(sql)
            .unwrap_or_else(|e| panic!("{sql}: {e}"));
        self.outbox().into_iter().map(|(k, _)| k).collect()
    }

    fn outbox(&self) -> Vec<(String, Stamp)> {
        self.c
            .prepare("SELECT kind || ':' || id, stamp FROM sync_outbox ORDER BY 1")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get::<_, String>(1)?)))
            .unwrap()
            .map(|r| r.unwrap())
            .map(|(k, s)| (k, s.parse().unwrap()))
            .collect()
    }
}

#[test]
fn nothing_is_tracked_until_sync_is_turned_on() {
    let d = Db::new();
    stop_tracking(&d.c).unwrap();
    assert!(d.queued("UPDATE posts SET content = 'x'").is_empty());
    // A program from before sync can write as long as sync is off.
    d.c.remove_function("posta_stamp", 2).unwrap();
    d.c.execute("UPDATE posts SET content = 'y'", []).unwrap();
}

#[test]
fn editing_a_post_queues_its_content_record() {
    let d = Db::new();
    for change in [
        "content = 'x'",
        "media = '[{}]'",
        "settings = '{\"a\":1}'",
        "publish_at = 'later'",
        "delay_minutes = 5",
    ] {
        assert_eq!(
            d.queued(&format!("UPDATE posts SET {change} WHERE id = 'p2'")),
            ["post_content:g"],
            "{change}"
        );
    }
}

#[test]
fn publishing_queues_only_the_sending_record() {
    let d = Db::new();
    for change in [
        "status = 'publishing'",
        "status = 'published', published_at = 't2'",
        "release_id = 'r'",
        "release_url = 'https://p'",
        "error = 'no'",
    ] {
        assert_eq!(
            d.queued(&format!("UPDATE posts SET {change} WHERE id = 'p1'")),
            ["post_sending:g"],
            "{change}"
        );
    }
}

#[test]
fn a_posts_sending_bookkeeping_stays_here() {
    let d = Db::new();
    for change in [
        "claim_owner = 'x', claimed_at = 't'",
        "attempts = 3, retry_at = 't'",
        "handed_off = 2, relay_state = 'held', relay_plan = 'p', relay_note = 'n'",
        "pending_data = '{}', pending_checks = 1, pending_next_at = 't'",
        "upload_sent = 5, held_next_at = 't', stop_requested = 1",
        "resolve_state = 'x', resolve_tries = 1",
        "late_ok = 1, send_from = 'relay', updated_at = 'now'",
        // Written again, not changed.
        "content = content, status = status",
    ] {
        let q = d.queued(&format!("UPDATE posts SET {change}"));
        assert!(q.is_empty(), "{change}: {q:?}");
    }
}

#[test]
fn a_new_post_queues_both_records_and_deleting_it_too() {
    let d = Db::new();
    let both = ["post_content:g2", "post_sending:g2"];
    assert_eq!(
        d.queued(
            "INSERT INTO posts (id, group_id, channel_id, content, status, created_at, updated_at) \
             VALUES ('p9', 'g2', 'c1', 'x', 'draft', 't', 't')"
        ),
        both
    );
    assert_eq!(d.queued("DELETE FROM posts WHERE id = 'p9'"), both);
}

/// Going back (Retry, Reschedule, back to draft) starts a new round, so it
/// isn't mistaken for old news about the round before.
#[test]
fn only_going_back_starts_a_new_round_of_sending() {
    let d = Db::new();
    let round = |status: &str| -> i64 {
        d.c.execute("UPDATE posts SET status = ?1 WHERE id = 'p1'", [status])
            .unwrap();
        d.c.query_row(
            "SELECT COALESCE((SELECT round FROM sync_rounds WHERE post_id = 'p1'), 0)",
            [],
            |r| r.get(0),
        )
        .unwrap()
    };
    assert_eq!(round("publishing"), 0);
    assert_eq!(round("failed"), 0);
    assert_eq!(round("scheduled"), 1);
    assert_eq!(round("publishing"), 1);
    assert_eq!(round("needs_review"), 1);
    assert_eq!(round("published"), 1);
    assert_eq!(round("draft"), 2);
}

#[test]
fn what_the_person_made_is_queued() {
    let d = Db::new();
    for (sql, want) in [
        (
            "UPDATE channels SET name = 'x' WHERE id = 'c1'",
            "channel:c1",
        ),
        (
            "UPDATE channels SET needs_reconnect = 1 WHERE id = 'c1'",
            "channel:c1",
        ),
        (
            "UPDATE channels SET custom_name = 'x' WHERE id = 'c1'",
            "channel_org:c1",
        ),
        (
            "UPDATE channels SET time_slots = '[1]' WHERE id = 'c1'",
            "channel_org:c1",
        ),
        (
            "UPDATE channels SET disabled = 1 WHERE id = 'c1'",
            "channel_org:c1",
        ),
        ("UPDATE media SET alt = 'x'", "media:m"),
        ("UPDATE series SET stopped_at = 'x'", "series:se"),
        ("UPDATE templates SET content = 'x'", "template:te"),
        ("UPDATE signatures SET auto_add = 1", "signature:si"),
        ("UPDATE sets SET content = 'x'", "set:st"),
        ("UPDATE tags SET color = 'x'", "tag:ta"),
        ("INSERT INTO post_tags VALUES ('g', 'ta')", "post_tag:g"),
        ("DELETE FROM post_tags", "post_tag:g"),
        ("UPDATE customers SET name = 'x'", "customer:cu"),
        ("UPDATE short_links SET short = 'x'", "short_link:p1"),
        ("UPDATE feeds SET template = 'x'", "feed:fe"),
        ("UPDATE webhooks SET url = 'x'", "webhook:we"),
        ("UPDATE plug_rules SET likes = 5", "plug_rule:pr"),
        ("UPDATE reply_rules SET reply = 'x'", "reply_rule:rr"),
    ] {
        assert_eq!(d.queued(sql), [want], "{sql}");
    }
}

#[test]
fn bookkeeping_is_never_queued() {
    let d = Db::new();
    for sql in [
        "UPDATE media SET path = 'elsewhere.png'",
        "UPDATE feeds SET etag = 'x', last_modified = 'x', checked_at = 'x', next_check_at = 'x', \
         failures = 2, last_error = 'x', note = 'x', posted_count = 1, last_posted_at = 'x', updated_at = 'x'",
        "INSERT INTO webhook_deliveries (webhook_id, delivery_id, event, outcome, created_at) \
         VALUES ('we', 'd', 'test', 'sending', 't')",
        "INSERT INTO jobs (post_id, attempt, started_at) VALUES ('p1', 1, 't')",
        "INSERT INTO mention_cache (platform, id, label, found_at) VALUES ('x', 'i', 'l', 't')",
        "INSERT INTO assistant_threads VALUES ('a', 't', '[]', 't', 't')",
        "INSERT INTO hosted_media VALUES ('k', 'p1', 't')",
        "INSERT INTO relay_leases VALUES ('c1', 'relay', 1, 't')",
        "INSERT INTO reply_channels (channel_id, updated_at) VALUES ('c1', 't')",
        "INSERT INTO reply_seen VALUES ('c1', 'x', 't')",
        "INSERT INTO reply_relay (channel_id, updated_at) VALUES ('c1', 't')",
    ] {
        let q = d.queued(sql);
        assert!(q.is_empty(), "{sql}: {q:?}");
    }
}

#[test]
fn a_finished_action_is_queued() {
    let d = Db::new();
    assert!(
        d.queued("UPDATE plug_watch SET checks = 1, state = 'sending'")
            .is_empty()
    );
    assert!(
        d.queued("UPDATE plug_jobs SET state = 'sending'")
            .is_empty()
    );
    assert!(
        d.queued("UPDATE reply_jobs SET state = 'sending'")
            .is_empty()
    );
    for (sql, want) in [
        (
            "INSERT INTO feed_items (feed_id, item_key, seen_at) VALUES ('fe', 'item:1', 't')",
            "auto_action:feed:fe:item:1",
        ),
        (
            "UPDATE plug_watch SET state = 'done'",
            "auto_action:plug:p1:repost:c1",
        ),
        (
            "UPDATE plug_jobs SET state = 'unknown'",
            "auto_action:plug:p1:repost:c2",
        ),
        (
            "UPDATE reply_jobs SET state = 'failed'",
            "auto_action:reply:com",
        ),
    ] {
        assert_eq!(d.queued(sql), [want], "{sql}");
    }
}

#[test]
fn deleting_a_channel_queues_everything_that_goes_with_it() {
    let d = Db::new();
    d.c.execute("INSERT INTO post_tags VALUES ('g', 'ta')", [])
        .unwrap();
    let q = d.queued("DELETE FROM channels WHERE id = 'c1'");
    for k in [
        "channel:c1",
        "channel_org:c1",
        "post_content:g",
        "post_sending:g",
    ] {
        assert!(q.contains(&k.to_string()), "{k} in {q:?}");
    }
}

#[test]
fn only_workspace_settings_are_queued() {
    let d = Db::new();
    let set = |k: &str| {
        d.queued(&format!(
            "INSERT INTO settings (key, value) VALUES ('{k}', '1') \
             ON CONFLICT(key) DO UPDATE SET value = value || '1'"
        ))
    };
    for k in [
        "time_zone",
        "late_window_minutes",
        "oauth_sign_in_page_url",
        "notification_settings",
        "email_settings",
        "link_shortener",
        "relay.auto",
    ] {
        assert!(is_synced_setting(k), "{k}");
        assert_eq!(set(k), [format!("setting:{k}")]);
        assert_eq!(set(k), [format!("setting:{k}")], "changed");
        assert_eq!(
            d.queued(&format!("DELETE FROM settings WHERE key = '{k}'")),
            [format!("setting:{k}")]
        );
    }
    for k in [
        "ai_settings",
        "theme",
        "scheduler_heartbeat",
        "notices_state",
        "media_bucket_rev",
        "local_api_enabled",
        "local_api_port",
        "relay.deployed",
        "relay.last_contact",
        "relay.last_problem",
        "something_new",
    ] {
        assert!(!is_synced_setting(k), "{k}");
        assert!(set(k).is_empty(), "{k}");
    }
}

/// Every setting name in the source is on one of the two lists, so a new one
/// makes its author choose.
#[test]
fn every_setting_is_marked_as_synced_or_local() {
    use dandipost_core::sync::{LOCAL_SETTINGS, SYNCED_SETTINGS};
    let all: Vec<&str> = SYNCED_SETTINGS
        .iter()
        .chain(LOCAL_SETTINGS)
        .copied()
        .collect();
    for k in [
        dandipost_core::LATE_WINDOW_KEY,
        dandipost_core::SIGN_IN_PAGE_KEY,
        dandipost_core::MEDIA_BUCKET_REV_KEY,
        dandipost_core::ai::AI_SETTINGS_KEY,
        dandipost_core::appearance::THEME_KEY,
        dandipost_core::email::EMAIL_SETTINGS_KEY,
        dandipost_core::notices::NOTICES_STATE_KEY,
        dandipost_core::notices::NOTIFICATION_SETTINGS_KEY,
        dandipost_core::zone::TIME_ZONE_KEY,
    ] {
        assert!(all.contains(&k), "{k}");
    }
    for k in SYNCED_SETTINGS {
        assert!(!LOCAL_SETTINGS.contains(k), "{k} is on both lists");
    }
}

#[test]
fn writes_while_applying_are_not_queued() {
    let d = Db::new();
    d.c.execute(
        "UPDATE sync_state SET value = '1' WHERE key = 'applying'",
        [],
    )
    .unwrap();
    assert!(
        d.queued("UPDATE posts SET content = 'x', status = 'published'")
            .is_empty()
    );
    assert!(d.queued("DELETE FROM channels").is_empty());
}

#[test]
fn a_record_changed_twice_is_queued_once_with_the_later_stamp() {
    let d = Db::new();
    d.queued("UPDATE tags SET color = 'a'");
    let first = d.outbox()[0].1.clone();
    d.c.execute("UPDATE tags SET color = 'b'", []).unwrap();
    let out = d.outbox();
    assert_eq!(out.len(), 1);
    assert!(out[0].1 > first);
}

/// `INSERT OR IGNORE` and upserts pass their conflict rule on to triggers.
#[test]
fn queueing_works_inside_insert_or_ignore() {
    let d = Db::new();
    d.queued("INSERT OR IGNORE INTO post_tags VALUES ('g', 'ta')");
    let first = d.outbox()[0].1.clone();
    d.c.execute_batch(
        "INSERT INTO tags (id, name, color, created_at) VALUES ('t2', 'b', '#000', 't'); \
         INSERT OR IGNORE INTO post_tags VALUES ('g', 't2');",
    )
    .unwrap();
    let again = d
        .outbox()
        .into_iter()
        .find(|(k, _)| k == "post_tag:g")
        .unwrap();
    assert!(again.1 > first, "the second change got a later stamp");
}

/// The app has pulled a change from a computer whose clock is ahead; the MCP
/// server, another program on the same database, edits next.
#[test]
fn an_edit_by_another_program_follows_what_the_app_has_seen() {
    let d = Db::new();
    let ahead = stamp(
        chrono::Utc::now().timestamp_millis() + 3_600_000,
        0,
        "other",
    );
    d.c.execute(
        "UPDATE sync_state SET value = ?1 WHERE key = 'clock'",
        [ahead.to_string()],
    )
    .unwrap();
    let mcp = dandipost_core::db::open(&d._dir.path().join("dandipost.db")).unwrap();
    mcp.execute("UPDATE tags SET color = 'x'", []).unwrap();
    assert!(d.outbox()[0].1 > ahead);
}

#[test]
fn a_program_from_before_the_update_cannot_write_past_the_queue() {
    let d = Db::new();
    d.c.remove_function("posta_stamp", 2).unwrap();
    assert!(d.c.execute("UPDATE posts SET content = 'x'", []).is_err());
    let content: String =
        d.c.query_row("SELECT content FROM posts WHERE id = 'p1'", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(content, "one");
}

#[test]
fn turning_tracking_on_again_changes_nothing() {
    let d = Db::new();
    start_tracking(&d.c).unwrap();
    assert_eq!(d.queued("UPDATE tags SET color = 'x'"), ["tag:ta"]);
}

#[test]
fn kinds_have_one_name_each() {
    let mut names: Vec<&str> = Kind::ALL.iter().map(|k| k.as_str()).collect();
    for k in Kind::ALL {
        assert_eq!(Kind::parse(k.as_str()), Some(*k));
    }
    names.sort();
    names.dedup();
    assert_eq!(names.len(), Kind::ALL.len());
    assert_eq!(Kind::parse("nonsense"), None);
}

/// Through the app's own calls, not SQL.
#[tokio::test]
async fn scheduling_and_editing_in_the_app_are_queued() {
    let e = common::env();
    let c = dandipost_core::db::open(&e.dir.path().join("dandipost.db")).unwrap();
    start_tracking(&c).unwrap();
    let ch = e.channel("One").await;
    let post = e
        .schedule(&ch.id, "hello", common::t0() + chrono::Duration::hours(1))
        .await;
    let kinds: Vec<String> = c
        .prepare("SELECT kind || ':' || id FROM sync_outbox ORDER BY 1")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .map(|r| r.unwrap())
        .collect();
    for k in [
        format!("channel:{}", ch.id),
        format!("post_content:{}", post.group_id),
        format!("post_sending:{}", post.group_id),
    ] {
        assert!(kinds.contains(&k), "{k} in {kinds:?}");
    }
}

fn trigger_count(c: &Connection) -> i64 {
    c.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'trigger'",
        [],
        |r| r.get(0),
    )
    .unwrap()
}

/// A Dandipost update that tracks more, or changes these tables, with sync on.
#[test]
fn opening_with_a_newer_dandipost_brings_the_triggers_up_to_date() {
    let d = Db::new();
    let path = d._dir.path().join("dandipost.db");
    let all = trigger_count(&d.c);
    d.c.execute_batch(
        "DROP TRIGGER sync_tag_update; \
         UPDATE sync_state SET value = 'older' WHERE key = 'triggers';",
    )
    .unwrap();
    drop(dandipost_core::db::open(&path).unwrap());
    assert_eq!(trigger_count(&d.c), all);
    assert_eq!(d.queued("UPDATE tags SET color = 'x'"), ["tag:ta"]);

    // A step that changes a tracked table: a trigger naming a column that
    // isn't there would make it fail.
    stop_tracking(&d.c).unwrap();
    d.c.execute_batch(
        "ALTER TABLE media DROP COLUMN name; \
         DELETE FROM schema_migrations WHERE name = 'media_names'; \
         UPDATE sync_state SET value = '1' WHERE key = 'tracking'; \
         CREATE TRIGGER sync_media_update AFTER UPDATE ON media BEGIN SELECT NEW.name; END;",
    )
    .unwrap();
    drop(dandipost_core::db::open(&path).unwrap());
    assert_eq!(trigger_count(&d.c), all);
    assert_eq!(d.queued("UPDATE media SET name = 'x'"), ["media:m"]);
}

#[test]
fn opening_leaves_tracking_off_when_it_is_off() {
    let d = Db::new();
    stop_tracking(&d.c).unwrap();
    drop(dandipost_core::db::open(&d._dir.path().join("dandipost.db")).unwrap());
    assert_eq!(trigger_count(&d.c), 0);
}

// ------------------------------------------------------------- pairing code

fn code() -> PairingCode {
    PairingCode {
        relay_url: "https://posta-relay.example.workers.dev".into(),
        auth_key: "YXV0aA==".into(),
        data_key: "ZGF0YQ==".into(),
        cf_token: "cloudflare-token".into(),
        cf_account_id: "account".into(),
        sync_id: "0123456789ab".into(),
        sync_key: SyncKey::generate(),
        workspace: "Bakery ü".into(),
    }
}

fn refusal(text: &str) -> String {
    PairingCode::decode(text).unwrap_err().to_string()
}

#[test]
fn a_pairing_code_round_trips() {
    let c = code();
    let text = c.encode();
    assert!(text.starts_with("dandipost-sync-1:"), "{text}");
    assert!(text.starts_with("dandipost-sync-1:"));
    // From a computer that still runs Posta.
    let old = text.replacen("dandipost-", "posta-", 1);
    assert_eq!(PairingCode::decode(&old).unwrap(), c);
    assert_eq!(PairingCode::decode(&text).unwrap(), c);
    // As it comes out of a chat or a terminal.
    let (a, b) = text.split_at(70);
    let wrapped = format!("  {a}\n   {b}\r\n");
    assert_eq!(PairingCode::decode(&wrapped).unwrap(), c);
}

#[test]
fn a_truncated_or_mistyped_code_is_refused_clearly() {
    let text = code().encode();
    for cut in [18, 40, text.len() / 2, text.len() - 5, text.len() - 1] {
        assert!(refusal(&text[..cut]).contains("cut off"), "{cut}");
    }
    // One letter other than it was, anywhere behind the start.
    for at in [17, 18, 60, text.len() - 5, text.len() - 1] {
        let mut wrong = text.clone().into_bytes();
        wrong[at] = if wrong[at] == b'A' { b'B' } else { b'A' };
        let wrong = String::from_utf8(wrong).unwrap();
        assert!(PairingCode::decode(&wrong).is_err(), "{at}");
    }
    let mut wrong = text.clone().into_bytes();
    wrong[60] = if wrong[60] == b'A' { b'B' } else { b'A' };
    let wrong = refusal(&String::from_utf8(wrong).unwrap());
    assert!(wrong.contains("typed wrong"), "{wrong}");
    for other in ["", "hello", "https://example.com/", "dandipost-sync"] {
        assert!(refusal(other).contains("isn't a pairing code"), "{other}");
    }
}

#[test]
fn a_code_for_a_newer_version_is_refused() {
    let text = code()
        .encode()
        .replace("dandipost-sync-1:", "dandipost-sync-2:");
    let why = refusal(&text);
    assert!(why.contains("newer Dandipost"), "{why}");
}

#[test]
fn a_pairing_code_never_shows_up_in_a_log() {
    let c = code();
    let shown = format!("{c:?}");
    for secret in [&c.auth_key, &c.data_key, &c.cf_token, &c.sync_key.to_text()] {
        assert!(!shown.contains(secret.as_str()), "{shown}");
    }
}
