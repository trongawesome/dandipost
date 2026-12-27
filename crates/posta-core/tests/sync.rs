//! Multi-device sync, one computer at a time: stamps, the sync key, the
//! outbox and the merge rules (`docs/CONTRACT.md`, "Sync"). Several computers
//! against the real relay Worker: `sync_e2e.rs`.

use posta_core::sync::{Stamp, SyncKey};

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
    let c = posta_core::db::open(&dir.path().join("posta.db")).unwrap();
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
