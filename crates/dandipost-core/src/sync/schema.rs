//! Sync's tables, and the triggers that queue every change to a synced
//! record. The triggers exist only while sync is on: without it Dandipost writes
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
-- The stamp of each record as it is here, and (`seen`) the latest change of
-- each computer it takes into account: a JSON object, device to stamp.
CREATE TABLE IF NOT EXISTS sync_versions (
    kind    TEXT NOT NULL,
    id      TEXT NOT NULL,
    stamp   TEXT NOT NULL,
    seen    TEXT NOT NULL DEFAULT '{}',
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
-- about an earlier round never changes a later one. `told_sent`: the post's
-- text came from someone who knew it was out, before that news came itself.
-- `claim`: the number of the claim under which the post was last sent;
-- `settled`: the last one known to be over without the post being out, so
-- it may be claimed again. `asked`: the attempt that is asking for one.
-- `held_edit`: changed here while the platform held it.
CREATE TABLE IF NOT EXISTS sync_rounds (
    post_id   TEXT PRIMARY KEY,
    round     INTEGER NOT NULL DEFAULT 0,
    told_sent INTEGER NOT NULL DEFAULT 0,
    claim     INTEGER NOT NULL DEFAULT 0,
    settled   INTEGER NOT NULL DEFAULT 0,
    asked     TEXT,
    held_edit INTEGER NOT NULL DEFAULT 0
);
-- Who sends or sent each post, as the relay last said (`claims.rs`).
-- `holder`: a computer's id, or 'relay' with its plan; `version`: the stamp
-- of the text the plan was made from.
CREATE TABLE IF NOT EXISTS sync_claims (
    post_id  TEXT PRIMARY KEY,
    n        INTEGER NOT NULL,
    holder   TEXT NOT NULL,
    plan     TEXT,
    version  TEXT,
    released INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS sync_claims_plan ON sync_claims(plan);
-- Records that came before something they need (a post before its channel).
CREATE TABLE IF NOT EXISTS sync_waiting (
    kind        TEXT NOT NULL,
    id          TEXT NOT NULL,
    stamp       TEXT NOT NULL,
    device_name TEXT NOT NULL,
    envelope    TEXT NOT NULL,
    PRIMARY KEY (kind, id)
);
-- The same account, tag, group or like rule made on two computers becomes
-- the one with the lower id.
CREATE TABLE IF NOT EXISTS sync_alias (
    kind   TEXT NOT NULL,
    old_id TEXT NOT NULL,
    new_id TEXT NOT NULL,
    PRIMARY KEY (kind, old_id)
);
-- Posts deleted, and whether it was known here that they had gone out, or
-- that the platform held them.
CREATE TABLE IF NOT EXISTS sync_deleted_posts (
    post_id  TEXT PRIMARY KEY,
    group_id TEXT NOT NULL,
    sent     INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS sync_deleted_posts_group ON sync_deleted_posts(group_id);
-- What another computer did to a post without knowing that its platform holds
-- it: still to be done there (`wishes.rs`). `what`: 'change' to the text in
-- `body`, 'delete' or 'draft'; `stamp`: that of the edit; `base`: the post when
-- the last try failed.
CREATE TABLE IF NOT EXISTS sync_held_wishes (
    post_id TEXT NOT NULL,
    what    TEXT NOT NULL,
    stamp   TEXT NOT NULL,
    body    TEXT,
    base    TEXT,
    tries   INTEGER NOT NULL DEFAULT 0,
    next_at TEXT,
    PRIMARY KEY (post_id, what)
);
-- Which file each media item is (its SHA-256; empty when it is nowhere), the
-- bucket it is known to be in, and since when nothing uses it.
CREATE TABLE IF NOT EXISTS sync_media (
    media_id     TEXT PRIMARY KEY,
    sha          TEXT NOT NULL,
    bucket       TEXT,
    unused_since TEXT
);
CREATE TABLE IF NOT EXISTS sync_state (
    key   TEXT PRIMARY KEY,
    value TEXT
);
"#;

/// Columns whose change makes a new version of a record. Everything else in
/// these tables is this computer's bookkeeping.
pub(super) const CHANNEL: &[&str] = &[
    "provider",
    "external_id",
    "name",
    "username",
    "avatar_url",
    "needs_reconnect",
];
pub(super) const CHANNEL_ORG: &[&str] = &[
    "custom_name",
    "custom_picture",
    "time_slots",
    "customer_id",
    "disabled",
];
pub(super) const POST_CONTENT: &[&str] = &[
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
pub(super) const POST_SENDING: &[&str] = &[
    "status",
    "published_at",
    "release_id",
    "release_url",
    "release_meta",
    "error",
];
pub(super) const MEDIA: &[&str] = &[
    "mime",
    "size",
    "width",
    "height",
    "alt",
    "name",
    "thumbnail_id",
    "thumbnail_ms",
];
pub(super) const SERIES: &[&str] = &[
    "rule",
    "template",
    "tags",
    "anchor",
    "last_at",
    "stopped_at",
];
pub(super) const TEMPLATE: &[&str] = &["name", "content"];
pub(super) const SIGNATURE: &[&str] = &["name", "content", "channel_id", "auto_add"];
pub(super) const TAG: &[&str] = &["name", "color"];
pub(super) const FEED: &[&str] = &[
    "url",
    "title",
    "channel_ids",
    "template",
    "mode",
    "enabled",
    "interval_minutes",
];
pub(super) const WEBHOOK: &[&str] = &[
    "name",
    "url",
    "events",
    "channel_ids",
    "enabled",
    "has_secret",
];
pub(super) const PLUG_RULE: &[&str] = &["channel_id", "plug", "likes", "text", "enabled", "since"];
pub(super) const REPLY_RULE: &[&str] = &[
    "channel_id",
    "keywords",
    "reply",
    "enabled",
    "position",
    "since",
];

/// How far a post's sending is; it only moves up within a round.
const STATUS_RANK: &str = "CASE {row}.status WHEN 'draft' THEN 0 \
     WHEN 'scheduled' THEN 1 WHEN 'publishing' THEN 2 ELSE 3 END";

/// Actions that are over, whatever came of them.
const OVER: &str = "NEW.state NOT IN ('planned', 'watching', 'retry', 'waiting', 'sending')";

/// The states of a post that is out, or on its way.
pub(super) const SENT: &str = "('publishing', 'published')";

/// Whether a post of `posts` is out as far as is known here.
pub(super) const KNOWN_SENT: &str = "(status IN ('publishing', 'published') OR \
     COALESCE((SELECT told_sent FROM sync_rounds WHERE post_id = posts.id), 0))";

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

/// Queues a record by hand: for secrets, which are not in the database, and
/// for records merged while applying another computer's change.
pub fn queue(conn: &Connection, kind: Kind, id: &str) -> Result<()> {
    if kind == Kind::Secret && !super::records::is_synced_secret(id)
        || state(conn, "tracking")?.as_deref() != Some("1")
    {
        return Ok(());
    }
    conn.execute(
        "UPDATE sync_state SET value = posta_stamp(value, \
           (SELECT value FROM sync_state WHERE key = 'device_id')) WHERE key = 'clock'",
        [],
    )?;
    conn.execute(
        "INSERT INTO sync_outbox (kind, id, stamp) \
           SELECT ?1, ?2, value FROM sync_state WHERE key = 'clock' \
         ON CONFLICT(kind, id) DO UPDATE SET stamp = excluded.stamp",
        params![kind.as_str(), id],
    )?;
    Ok(())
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
    // The platform gave up holding it: it may be sent again too.
    let let_go =
        "(OLD.handed_off = 1 AND NEW.handed_off <> 1 AND NEW.status IN ('draft', 'scheduled'))";
    all.push(trigger(
        "round",
        "UPDATE OF status, handed_off ON posts",
        &format!("{new} < {old} OR {let_go}"),
        &format!(
            "INSERT INTO sync_rounds (post_id, round) SELECT NEW.id, 0 \
               WHERE NOT EXISTS (SELECT 1 FROM sync_rounds WHERE post_id = NEW.id); \
             UPDATE sync_rounds SET round = round + 1, \
               settled = CASE WHEN {let_go} OR (NEW.handed_off <> 1 \
                   AND OLD.status IN ('publishing', 'failed', 'needs_review')) \
                 THEN MAX(settled, claim) ELSE settled END WHERE post_id = NEW.id;"
        ),
    ));
    // What the platform holds goes with the news that it does.
    let changed: Vec<String> = ["content", "media", "settings", "publish_at"]
        .iter()
        .map(|c| format!("OLD.{c} IS NOT NEW.{c}"))
        .collect();
    all.push(trigger(
        "held_edit",
        "UPDATE OF content, media, settings, publish_at ON posts",
        &format!("NEW.handed_off = 1 AND ({})", changed.join(" OR ")),
        &format!(
            "INSERT INTO sync_rounds (post_id, held_edit) VALUES (NEW.id, 1) \
               ON CONFLICT(post_id) DO UPDATE SET held_edit = 1; {}",
            queue_sql(Kind::PostSending, "NEW.group_id")
        ),
    ));
    all.push(trigger(
        "platform_holds",
        "UPDATE OF handed_off ON posts",
        "(OLD.handed_off = 1) <> (NEW.handed_off = 1)",
        &queue_sql(Kind::PostSending, "NEW.group_id"),
    ));
    all.push(trigger(
        "deleted_post",
        "DELETE ON posts",
        "1",
        &format!(
            "DELETE FROM sync_deleted_posts WHERE post_id = OLD.id; \
             INSERT INTO sync_deleted_posts (post_id, group_id, sent) \
               VALUES (OLD.id, OLD.group_id, OLD.status IN {SENT} OR OLD.handed_off = 1);"
        ),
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

/// Sync is off: its tables are as before it was turned on. Versions that were
/// replaced can still be put back, and stamps go on from the last one.
pub(super) fn forget(tx: &Connection) -> Result<()> {
    drop_triggers(tx)?;
    for table in [
        "sync_outbox",
        "sync_versions",
        "sync_rounds",
        "sync_claims",
        "sync_waiting",
        "sync_alias",
        "sync_deleted_posts",
        "sync_held_wishes",
        "sync_media",
    ] {
        tx.execute(&format!("DELETE FROM {table}"), [])?;
    }
    tx.execute(
        "DELETE FROM sync_state WHERE key NOT IN ('device_id', 'clock')",
        [],
    )?;
    Ok(())
}

/// Makes the triggers this version of Dandipost defines, if tracking is on and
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
