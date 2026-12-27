//! Sync's tables, and the triggers that queue every change to a synced
//! record. The triggers exist only while sync is on: without it Posta writes
//! exactly as before.

use rusqlite::{Connection, OptionalExtension, params};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::records::{Kind, SYNCED_SETTINGS};
use crate::db;
use crate::error::Result;

pub(crate) const SYNC_MIGRATION: &str = r#"
-- Sync between computers (`sync/`). Empty until it is turned on.
-- Records changed here and not sent yet; the stamp of the latest change.
CREATE TABLE IF NOT EXISTS sync_outbox (
    kind  TEXT NOT NULL,
    id    TEXT NOT NULL,
    stamp TEXT NOT NULL,
    PRIMARY KEY (kind, id)
);
-- The stamp of each record as it is here.
CREATE TABLE IF NOT EXISTS sync_versions (
    kind    TEXT NOT NULL,
    id      TEXT NOT NULL,
    stamp   TEXT NOT NULL,
    deleted INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (kind, id)
);
-- Versions another computer's later change replaced, kept 30 days.
CREATE TABLE IF NOT EXISTS sync_previous (
    seq         INTEGER PRIMARY KEY AUTOINCREMENT,
    kind        TEXT NOT NULL,
    id          TEXT NOT NULL,
    stamp       TEXT NOT NULL,
    device_name TEXT NOT NULL,
    body        TEXT NOT NULL,
    kept_at     TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS sync_previous_record ON sync_previous(kind, id);
-- How often a post was sent back (Retry, Reschedule, back to draft): news
-- about an earlier round never changes a later one.
CREATE TABLE IF NOT EXISTS sync_rounds (
    post_id TEXT PRIMARY KEY,
    round   INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS sync_state (
    key   TEXT PRIMARY KEY,
    value TEXT
);
"#;

/// Columns whose change makes a new version of a record. Everything else in
/// these tables is this computer's bookkeeping.
const CHANNEL: &[&str] = &[
    "provider",
    "external_id",
    "name",
    "username",
    "avatar_url",
    "needs_reconnect",
];
const CHANNEL_ORG: &[&str] = &[
    "custom_name",
    "custom_picture",
    "time_slots",
    "customer_id",
    "disabled",
];
const POST_CONTENT: &[&str] = &[
    "group_id",
    "channel_id",
    "parent_id",
    "thread_index",
    "delay_minutes",
    "content",
    "media",
    "settings",
    "publish_at",
    "series_id",
    "occurrence_at",
    "series_detached",
    "source_post_id",
    "source_kind",
];
const POST_SENDING: &[&str] = &[
    "status",
    "published_at",
    "release_id",
    "release_url",
    "release_meta",
    "error",
];
const MEDIA: &[&str] = &[
    "mime",
    "size",
    "width",
    "height",
    "alt",
    "name",
    "thumbnail_id",
    "thumbnail_ms",
];
const SERIES: &[&str] = &[
    "rule",
    "template",
    "tags",
    "anchor",
    "last_at",
    "stopped_at",
];
const TEMPLATE: &[&str] = &["name", "content"];
const SIGNATURE: &[&str] = &["name", "content", "channel_id", "auto_add"];
const TAG: &[&str] = &["name", "color"];
const FEED: &[&str] = &[
    "url",
    "title",
    "channel_ids",
    "template",
    "mode",
    "enabled",
    "interval_minutes",
];
const WEBHOOK: &[&str] = &[
    "name",
    "url",
    "events",
    "channel_ids",
    "enabled",
    "has_secret",
];
const PLUG_RULE: &[&str] = &["channel_id", "plug", "likes", "text", "enabled", "since"];
const REPLY_RULE: &[&str] = &[
    "channel_id",
    "keywords",
    "reply",
    "enabled",
    "position",
    "since",
];

/// How far a post's sending is; it only moves up within a round.
pub(super) const STATUS_RANK: &str = "CASE {row}.status WHEN 'draft' THEN 0 \
     WHEN 'scheduled' THEN 1 WHEN 'publishing' THEN 2 ELSE 3 END";

/// Actions that are over, whatever came of them.
const OVER: &str = "NEW.state NOT IN ('planned', 'watching', 'retry', 'waiting', 'sending')";

/// Queues record `id` (an SQL expression) of `kind`, one step at a time:
/// the conflict rule of the statement that fired a trigger (`INSERT OR
/// IGNORE`) replaces the ones inside it, so no upsert here.
fn queue_sql(kind: Kind, id: &str) -> String {
    let kind = kind.as_str();
    format!(
        "UPDATE sync_state SET value = posta_stamp(value, \
           (SELECT value FROM sync_state WHERE key = 'device_id')) WHERE key = 'clock'; \
         DELETE FROM sync_outbox WHERE kind = '{kind}' AND id = {id}; \
         INSERT INTO sync_outbox (kind, id, stamp) \
           SELECT '{kind}', {id}, value FROM sync_state WHERE key = 'clock';"
    )
}

const NOT_APPLYING: &str = "(SELECT value FROM sync_state WHERE key = 'applying') IS NOT '1'";

fn trigger(name: &str, event: &str, when: &str, body: &str) -> String {
    format!(
        "CREATE TRIGGER sync_{name} AFTER {event} FOR EACH ROW \
         WHEN {NOT_APPLYING} AND ({when}) BEGIN {body} END;"
    )
}

/// The three triggers of a table whose rows make up records of `kind`.
/// `id` is the record's id with `{row}` for `NEW` or `OLD`.
fn row_triggers(kind: Kind, table: &str, id: &str, cols: &[&str]) -> Vec<String> {
    let k = kind.as_str();
    let (new, old) = (id.replace("{row}", "NEW"), id.replace("{row}", "OLD"));
    let changed = cols
        .iter()
        .map(|c| format!("OLD.{c} IS NOT NEW.{c}"))
        .collect::<Vec<_>>()
        .join(" OR ");
    vec![
        trigger(
            &format!("{k}_insert"),
            &format!("INSERT ON {table}"),
            "1",
            &queue_sql(kind, &new),
        ),
        trigger(
            &format!("{k}_update"),
            &format!("UPDATE ON {table}"),
            &changed,
            &queue_sql(kind, &new),
        ),
        trigger(
            &format!("{k}_delete"),
            &format!("DELETE ON {table}"),
            "1",
            &queue_sql(kind, &old),
        ),
    ]
}

/// Queues a finished automatic action when its row is written or changes to
/// a state that is over.
fn action_triggers(table: &str, id: &str) -> Vec<String> {
    ["INSERT", "UPDATE OF state"]
        .iter()
        .zip(["insert", "update"])
        .map(|(event, name)| {
            trigger(
                &format!("{table}_{name}"),
                &format!("{event} ON {table}"),
                OVER,
                &queue_sql(Kind::AutoAction, id),
            )
        })
        .collect()
}

fn triggers() -> Vec<String> {
    let mut all = Vec::new();
    for (kind, table, id, cols) in [
        (Kind::Customer, "customers", "{row}.id", &["name"][..]),
        (Kind::Channel, "channels", "{row}.id", CHANNEL),
        (Kind::ChannelOrg, "channels", "{row}.id", CHANNEL_ORG),
        (Kind::Media, "media", "{row}.id", MEDIA),
        (Kind::Template, "templates", "{row}.id", TEMPLATE),
        (Kind::Signature, "signatures", "{row}.id", SIGNATURE),
        (Kind::Set, "sets", "{row}.id", TEMPLATE),
        (Kind::Tag, "tags", "{row}.id", TAG),
        (Kind::Series, "series", "{row}.id", SERIES),
        (Kind::PostContent, "posts", "{row}.group_id", POST_CONTENT),
        (Kind::PostSending, "posts", "{row}.group_id", POST_SENDING),
        (
            Kind::PostTag,
            "post_tags",
            "{row}.group_id",
            &["group_id", "tag_id"][..],
        ),
        (
            Kind::ShortLink,
            "short_links",
            "{row}.post_id",
            &["original", "short", "service"][..],
        ),
        (Kind::Feed, "feeds", "{row}.id", FEED),
        (Kind::Webhook, "webhooks", "{row}.id", WEBHOOK),
        (Kind::PlugRule, "plug_rules", "{row}.id", PLUG_RULE),
        (Kind::ReplyRule, "reply_rules", "{row}.id", REPLY_RULE),
    ] {
        all.extend(row_triggers(kind, table, id, cols));
    }
    let names = SYNCED_SETTINGS
        .iter()
        .map(|k| format!("'{k}'"))
        .collect::<Vec<_>>()
        .join(", ");
    for (event, row, changed) in [
        ("INSERT", "NEW", "1"),
        ("UPDATE", "NEW", "OLD.value IS NOT NEW.value"),
        ("DELETE", "OLD", "1"),
    ] {
        all.push(trigger(
            &format!("setting_{}", event.to_lowercase()),
            &format!("{event} ON settings"),
            &format!("{row}.key IN ({names}) AND {changed}"),
            &queue_sql(Kind::Setting, &format!("{row}.key")),
        ));
    }
    all.push(trigger(
        "feed_items_insert",
        "INSERT ON feed_items",
        "1",
        &queue_sql(
            Kind::AutoAction,
            "'feed:' || NEW.feed_id || ':' || NEW.item_key",
        ),
    ));
    let plug = "'plug:' || NEW.post_id || ':' || NEW.plug || ':' || NEW.channel_id";
    all.extend(action_triggers("plug_watch", plug));
    all.extend(action_triggers("plug_jobs", plug));
    all.extend(action_triggers("reply_jobs", "'reply:' || NEW.comment_id"));
    let (old, new) = (
        STATUS_RANK.replace("{row}", "OLD"),
        STATUS_RANK.replace("{row}", "NEW"),
    );
    all.push(trigger(
        "round",
        "UPDATE OF status ON posts",
        &format!("{new} < {old}"),
        "INSERT INTO sync_rounds (post_id, round) SELECT NEW.id, 0 \
           WHERE NOT EXISTS (SELECT 1 FROM sync_rounds WHERE post_id = NEW.id); \
         UPDATE sync_rounds SET round = round + 1 WHERE post_id = NEW.id;",
    ));
    all
}

/// Starts queueing changes: gives this computer its id and clock the first
/// time, and makes the triggers.
pub fn start_tracking(conn: &Connection) -> Result<()> {
    let tx = db::write_tx(conn)?;
    for (key, value) in [
        ("device_id", Some(Uuid::new_v4().simple().to_string())),
        ("clock", None),
        ("applying", Some("0".into())),
    ] {
        tx.execute(
            "INSERT OR IGNORE INTO sync_state (key, value) VALUES (?1, ?2)",
            params![key, value],
        )?;
    }
    set_state(&tx, "tracking", "1")?;
    install_triggers(&tx)?;
    tx.commit()?;
    Ok(())
}

/// Stops queueing changes.
pub fn stop_tracking(conn: &Connection) -> Result<()> {
    let tx = db::write_tx(conn)?;
    drop_triggers(&tx)?;
    set_state(&tx, "tracking", "0")?;
    tx.commit()?;
    Ok(())
}

/// Makes the triggers this version of Posta defines, if tracking is on and
/// another version made the ones there. Called at every open.
pub(crate) fn refresh_triggers(conn: &Connection) -> Result<()> {
    if state(conn, "tracking")?.as_deref() != Some("1")
        || state(conn, "triggers")? == Some(triggers_version())
    {
        return Ok(());
    }
    let tx = db::write_tx(conn)?;
    install_triggers(&tx)?;
    tx.commit()?;
    Ok(())
}

/// Runs schema steps with the triggers out of the way: one that names a
/// column the step removes would make it fail. Inside the migration's
/// transaction, so no other program writes in between.
pub(crate) fn without_triggers(
    conn: &Connection,
    steps: impl FnOnce() -> Result<()>,
) -> Result<()> {
    drop_triggers(conn)?;
    steps()?;
    if state(conn, "tracking")?.as_deref() == Some("1") {
        install_triggers(conn)?;
    }
    Ok(())
}

pub(crate) fn state(conn: &Connection, key: &str) -> Result<Option<String>> {
    Ok(conn
        .query_row(
            "SELECT value FROM sync_state WHERE key = ?1",
            params![key],
            |r| r.get::<_, Option<String>>(0),
        )
        .optional()?
        .flatten())
}

pub(crate) fn set_state(conn: &Connection, key: &str, value: &str) -> Result<()> {
    conn.execute(
        "INSERT INTO sync_state (key, value) VALUES (?1, ?2) \
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![key, value],
    )?;
    Ok(())
}

fn triggers_version() -> String {
    hex::encode(Sha256::digest(triggers().join("\n")))
}

fn install_triggers(conn: &Connection) -> Result<()> {
    drop_triggers(conn)?;
    for t in triggers() {
        conn.execute_batch(&t)?;
    }
    set_state(conn, "triggers", &triggers_version())
}

fn drop_triggers(conn: &Connection) -> Result<()> {
    while let Some(name) = conn
        .query_row(
            "SELECT name FROM sqlite_master WHERE type = 'trigger' AND name GLOB 'sync_*' LIMIT 1",
            [],
            |r| r.get::<_, String>(0),
        )
        .optional()?
    {
        conn.execute_batch(&format!("DROP TRIGGER \"{name}\""))?;
    }
    Ok(())
}
