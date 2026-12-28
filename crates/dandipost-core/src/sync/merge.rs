//! Turning a record into what other computers get, and merging what they
//! send. The rules, for two changes of one record:
//!
//! - The later change wins. If its author had not seen the other one, that
//!   one is kept as a previous version ([`previous_versions`]).
//! - A post's sending state only moves forward within a round
//!   (`sync_rounds`), whichever change is later, and published is final.
//! - What went out stays as it went out: an edit or deletion made without
//!   knowing it is not applied, and kept.
//! - A computer that merges two changes into something neither had sends
//!   the result as a change of its own, so all end up the same.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use chrono::{DateTime, Duration, Utc};
use rusqlite::types::Value as Sql;
use rusqlite::{Connection, OptionalExtension, params, params_from_iter};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use super::records::{Kind, is_synced_secret, is_synced_setting};
use super::schema::{self, KNOWN_SENT, SENT, queue, set_state, state};
use super::{Stamp, records};
use crate::db::{self, ts};
use crate::error::{Error, Result};
use crate::secrets::SecretStore;

/// The version of the records' form. Raised whenever a synced field is
/// added: an older Dandipost would drop the field and send the record back.
pub const SYNC_FORMAT: u32 = 1;

/// How long a replaced version is kept.
const KEEP_PREVIOUS_DAYS: i64 = 30;

/// What is sealed and sent for a record.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Envelope {
    pub format: u32,
    /// The latest change of each computer this version takes into account.
    pub seen: BTreeMap<String, String>,
    /// `None`: deleted.
    pub body: Option<Value>,
}

/// A change to send.
#[derive(Debug, Clone)]
pub struct Outgoing {
    pub kind: Kind,
    pub id: String,
    pub stamp: Stamp,
    pub envelope: Envelope,
}

/// What became of a change from another computer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Applied {
    Taken,
    /// This computer has a later version.
    Stale,
    /// Taken; the version it replaced here was kept.
    KeptLocalAsPrevious,
    /// It changes a post that is out or being sent, unknowingly. Kept as a
    /// previous version; the rest of the record was taken.
    RefusedSentPost,
    /// Made by a newer Dandipost: nothing was changed.
    NewerFormat,
    /// It needs a record that isn't here yet ([`retry_waiting`]).
    Waiting,
}

/// A version that was replaced.
#[derive(Debug, Clone)]
pub struct Previous {
    pub seq: i64,
    /// When this version was made.
    pub changed_at: DateTime<Utc>,
    /// The other computer.
    pub device_name: String,
    pub body: Value,
}

/// A version that was replaced, for the list of all of them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KeptVersion {
    pub seq: i64,
    pub kind: Kind,
    /// The record's id; a post's is its group id.
    pub id: String,
    /// When this version was made.
    pub changed_at: DateTime<Utc>,
    /// When it was replaced here.
    pub kept_at: DateTime<Utc>,
    /// The other computer.
    pub device_name: String,
    /// Its text or name, to recognise it by.
    pub text: String,
}

// ------------------------------------------------------------------ tables

/// Kinds whose record is one row of a table.
struct Table {
    name: &'static str,
    cols: &'static [&'static str],
    updated_at: bool,
}

fn table(kind: Kind) -> Option<Table> {
    let (name, cols, updated_at) = match kind {
        Kind::Customer => ("customers", &["name"][..], false),
        Kind::Channel => ("channels", schema::CHANNEL, false),
        Kind::Media => ("media", schema::MEDIA, false),
        Kind::Template => ("templates", schema::TEMPLATE, true),
        Kind::Signature => ("signatures", schema::SIGNATURE, true),
        Kind::Set => ("sets", schema::TEMPLATE, true),
        Kind::Tag => ("tags", schema::TAG, false),
        Kind::Series => ("series", schema::SERIES, true),
        Kind::Feed => ("feeds", schema::FEED, true),
        Kind::Webhook => ("webhooks", schema::WEBHOOK, true),
        Kind::PlugRule => ("plug_rules", schema::PLUG_RULE, true),
        Kind::ReplyRule => ("reply_rules", schema::REPLY_RULE, true),
        _ => return None,
    };
    Some(Table {
        name,
        cols,
        updated_at,
    })
}

const WATCH: &[&str] = &[
    "id",
    "rule_id",
    "post_id",
    "plug",
    "channel_id",
    "state",
    "checks",
    "likes",
    "threshold",
    "message",
    "result_url",
    "created_at",
    "updated_at",
];
const JOB: &[&str] = &[
    "id",
    "post_id",
    "plug",
    "channel_id",
    "delay_minutes",
    "text",
    "state",
    "due_at",
    "message",
    "result_url",
    "created_at",
    "updated_at",
];
const REPLY: &[&str] = &[
    "id",
    "channel_id",
    "rule_id",
    "comment_id",
    "media_id",
    "media_url",
    "author",
    "comment_text",
    "commented_at",
    "reply",
    "state",
    "message",
    "reply_id",
    "created_at",
    "updated_at",
];

fn json_of(v: Sql) -> Value {
    match v {
        Sql::Null | Sql::Blob(_) => Value::Null,
        Sql::Integer(i) => i.into(),
        Sql::Real(f) => f.into(),
        Sql::Text(t) => t.into(),
    }
}

fn sql_of(v: Option<&Value>) -> Sql {
    match v {
        None | Some(Value::Null) => Sql::Null,
        Some(Value::Bool(b)) => Sql::Integer(*b as i64),
        Some(Value::Number(n)) => match n.as_i64() {
            Some(i) => Sql::Integer(i),
            None => Sql::Real(n.as_f64().unwrap_or_default()),
        },
        Some(Value::String(s)) => Sql::Text(s.clone()),
        Some(other) => Sql::Text(other.to_string()),
    }
}

fn rows(conn: &Connection, sql: &str, args: &[&str]) -> Result<Vec<Map<String, Value>>> {
    let mut st = conn.prepare(sql)?;
    let names: Vec<String> = st.column_names().iter().map(|n| n.to_string()).collect();
    let found = st.query_map(params_from_iter(args), |r| {
        names
            .iter()
            .enumerate()
            .map(|(i, n)| Ok((n.clone(), json_of(r.get(i)?))))
            .collect::<rusqlite::Result<Map<_, _>>>()
    })?;
    Ok(found.collect::<rusqlite::Result<Vec<_>>>()?)
}

fn row(conn: &Connection, sql: &str, args: &[&str]) -> Result<Option<Map<String, Value>>> {
    Ok(rows(conn, sql, args)?.into_iter().next())
}

fn text<'a>(o: &'a Map<String, Value>, key: &str) -> &'a str {
    o.get(key).and_then(Value::as_str).unwrap_or_default()
}

fn int(o: &Map<String, Value>, key: &str) -> i64 {
    o.get(key).and_then(Value::as_i64).unwrap_or(0)
}

fn list<'a>(body: &'a Value, key: &str) -> &'a [Value] {
    body.get(key)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
}

fn insert(conn: &Connection, table: &str, values: &[(&str, Sql)]) -> Result<()> {
    let names: Vec<&str> = values.iter().map(|(n, _)| *n).collect();
    let marks = vec!["?"; values.len()].join(", ");
    conn.execute(
        &format!(
            "INSERT OR IGNORE INTO {table} ({}) VALUES ({marks})",
            names.join(", ")
        ),
        params_from_iter(values.iter().map(|(_, v)| v)),
    )?;
    Ok(())
}

fn update(
    conn: &Connection,
    table: &str,
    values: &[(&str, Sql)],
    key: &str,
    id: &str,
) -> Result<()> {
    let sets: Vec<String> = values.iter().map(|(n, _)| format!("{n} = ?")).collect();
    let id = Sql::Text(id.into());
    conn.execute(
        &format!("UPDATE {table} SET {} WHERE {key} = ?", sets.join(", ")),
        params_from_iter(values.iter().map(|(_, v)| v).chain([&id])),
    )?;
    Ok(())
}

fn exists(conn: &Connection, table: &str, id: &str) -> Result<bool> {
    Ok(conn
        .query_row(
            &format!("SELECT 1 FROM {table} WHERE id = ?1"),
            params![id],
            |_| Ok(()),
        )
        .optional()?
        .is_some())
}

// ------------------------------------------------------------------ export

/// A record as other computers get it; `None` when it isn't here (deleted).
pub fn export(
    conn: &Connection,
    secrets: &dyn SecretStore,
    kind: Kind,
    id: &str,
) -> Result<Option<Value>> {
    if let Some(t) = table(kind) {
        if let Some(new) = alias(conn, kind, id)? {
            return Ok(Some(json!({ "merged_into": new })));
        }
        let path = if kind == Kind::Media { ", path" } else { "" };
        let sql = format!(
            "SELECT {}, created_at{path} FROM {} WHERE id = ?1",
            t.cols.join(", "),
            t.name
        );
        let Some(mut found) = row(conn, &sql, &[id])? else {
            return Ok(None);
        };
        // Where the file is on this computer is nobody else's business.
        if let Some(path) = found.remove("path") {
            let ext = Path::new(path.as_str().unwrap_or_default())
                .extension()
                .map(|e| e.to_string_lossy().into_owned());
            found.insert("ext".into(), ext.into());
            let sql = "SELECT sha FROM sync_media WHERE media_id = ?1 AND sha <> ''";
            if let Some(mut m) = row(conn, sql, &[id])? {
                found.insert("sha256".into(), m.remove("sha").unwrap_or_default());
            }
        }
        return Ok(Some(Value::Object(found)));
    }
    Ok(match kind {
        Kind::ChannelOrg => {
            let cols = schema::CHANNEL_ORG.join(", ");
            row(
                conn,
                &format!("SELECT {cols} FROM channels WHERE id = ?1"),
                &[id],
            )?
            .map(Value::Object)
        }
        Kind::Secret if is_synced_secret(id) => secrets.get(id)?.map(|s| json!({ "secrets": s })),
        Kind::Setting if is_synced_setting(id) => {
            db::get_setting(conn, id)?.map(|v| json!({ "value": v }))
        }
        Kind::PostContent => export_content(conn, id)?,
        Kind::PostSending => export_sending(conn, id)?,
        Kind::PostTag => {
            let tags = rows(
                conn,
                "SELECT tag_id FROM post_tags WHERE group_id = ?1 ORDER BY tag_id",
                &[id],
            )?;
            let tags: Vec<&str> = tags.iter().map(|t| text(t, "tag_id")).collect();
            (!tags.is_empty()).then(|| json!({ "tags": tags }))
        }
        Kind::ShortLink => {
            let links = rows(
                conn,
                "SELECT original, short, service, created_at FROM short_links \
                 WHERE post_id = ?1 ORDER BY original",
                &[id],
            )?;
            (!links.is_empty()).then(|| json!({ "links": links }))
        }
        Kind::AutoAction => export_action(conn, id)?,
        _ => None,
    })
}

/// The last claim whose outcome is known here: an edit made with it knows
/// whether that attempt gave the post to the platform.
const KNOWS_CLAIM: &str =
    "COALESCE((SELECT MAX(claim, settled) FROM sync_rounds WHERE post_id = posts.id), 0)";

const THREAD_ORDER: &str = "ORDER BY channel_id, thread_index, id";

fn content_cols() -> String {
    // The group is the record's id.
    let cols: Vec<&str> = schema::POST_CONTENT[1..]
        .iter()
        .map(|c| match *c {
            "media" => "posta_media_names(media) AS media",
            c => c,
        })
        .collect();
    format!("{}, created_at", cols.join(", "))
}

/// A post's media list (JSON) with each path changed by `f`.
pub(super) fn with_paths(list: &str, f: impl Fn(&str) -> String) -> String {
    let Ok(Value::Array(mut items)) = serde_json::from_str(list) else {
        return list.to_string();
    };
    for m in &mut items {
        if let Some(p) = m.get("path").and_then(Value::as_str).map(&f) {
            m["path"] = p.into();
        }
    }
    Value::Array(items).to_string()
}

fn export_content(conn: &Connection, group: &str) -> Result<Option<Value>> {
    let mut found = rows(
        conn,
        &format!(
            "SELECT id, {}, {KNOWN_SENT} AS sent, {KNOWS_CLAIM} AS knows_claim \
             FROM posts WHERE group_id = ?1 {THREAD_ORDER}",
            content_cols()
        ),
        &[group],
    )?;
    for r in &mut found {
        // What its author knew: an edit of a post that is out, or that the
        // platform holds, is only taken from someone who knew it was.
        let sent = r.get("sent") == Some(&json!(1));
        r.insert("sent".into(), sent.into());
    }
    let gone = rows(
        conn,
        "SELECT post_id FROM sync_deleted_posts WHERE group_id = ?1 AND sent = 1 ORDER BY post_id",
        &[group],
    )?;
    let gone: Vec<&str> = gone.iter().map(|r| text(r, "post_id")).collect();
    if found.is_empty() && gone.is_empty() {
        return Ok(None);
    }
    Ok(Some(json!({ "rows": found, "deleted_sent": gone })))
}

/// What is known of a post's attempts, beside its row.
const ROUND: &str = "handed_off = 1 AS platform_holds, COALESCE(r.round, 0) AS round, \
     COALESCE(r.claim, 0) AS claim, COALESCE(r.settled, 0) AS settled";

fn export_sending(conn: &Connection, group: &str) -> Result<Option<Value>> {
    let mut found = rows(
        conn,
        &format!(
            "SELECT posts.id, {}, status IN {SENT} AS sent, {ROUND} \
             FROM posts LEFT JOIN sync_rounds r ON r.post_id = posts.id \
             WHERE group_id = ?1 {THREAD_ORDER}",
            schema::POST_SENDING.join(", ")
        ),
        &[group],
    )?;
    if found.is_empty() {
        return Ok(None);
    }
    for r in &mut found {
        // With what went out, or is at the platform, so that nobody shows
        // an edit that came too late for it.
        let sent = r.remove("sent") == Some(json!(1));
        if sent || int(r, "platform_holds") == 1 {
            let sql = format!("SELECT {} FROM posts WHERE id = ?1", content_cols());
            let content = row(conn, &sql, &[text(r, "id")])?;
            r.insert(
                "content".into(),
                content.map(Value::Object).unwrap_or_default(),
            );
        }
    }
    Ok(Some(json!({ "posts": found })))
}

/// `plug:<post>:<plug>:<channel>`.
fn plug_key(id: &str) -> Option<(&str, &str, &str)> {
    let (post, rest) = id.strip_prefix("plug:")?.split_once(':')?;
    let (plug, channel) = rest.rsplit_once(':')?;
    Some((post, plug, channel))
}

/// How sure it is that an action is over; an action never goes back.
fn action_rank(state: &str) -> u8 {
    match state {
        "planned" | "watching" | "retry" | "waiting" => 0,
        "sending" => 1,
        "failed" => 3,
        "unknown" => 4,
        "done" => 5,
        _ => 2,
    }
}

fn over(row: Option<Map<String, Value>>) -> Option<Map<String, Value>> {
    row.filter(|r| action_rank(text(r, "state")) >= 2)
}

fn watch_row(conn: &Connection, key: (&str, &str, &str)) -> Result<Option<Map<String, Value>>> {
    let sql = format!(
        "SELECT {} FROM plug_watch WHERE post_id = ?1 AND plug = ?2 AND channel_id = ?3",
        WATCH.join(", ")
    );
    row(conn, &sql, &[key.0, key.1, key.2])
}

fn job_row(conn: &Connection, key: (&str, &str, &str)) -> Result<Option<Map<String, Value>>> {
    let sql = format!(
        "SELECT {} FROM plug_jobs WHERE post_id = ?1 AND plug = ?2 AND channel_id = ?3",
        JOB.join(", ")
    );
    row(conn, &sql, &[key.0, key.1, key.2])
}

fn reply_row(conn: &Connection, comment: &str) -> Result<Option<Map<String, Value>>> {
    let sql = format!(
        "SELECT {} FROM reply_jobs WHERE comment_id = ?1",
        REPLY.join(", ")
    );
    row(conn, &sql, &[comment])
}

fn export_action(conn: &Connection, id: &str) -> Result<Option<Value>> {
    if let Some((feed, item)) = id.strip_prefix("feed:").and_then(|r| r.split_once(':')) {
        return Ok(row(
            conn,
            "SELECT link, group_id, seen_at FROM feed_items WHERE feed_id = ?1 AND item_key = ?2",
            &[feed, item],
        )?
        .map(|item| json!({ "item": item })));
    }
    if let Some(key) = plug_key(id) {
        let (watch, job) = (over(watch_row(conn, key)?), over(job_row(conn, key)?));
        return Ok(
            (watch.is_some() || job.is_some()).then(|| json!({ "watch": watch, "job": job }))
        );
    }
    if let Some(comment) = id.strip_prefix("reply:") {
        return Ok(over(reply_row(conn, comment)?).map(|reply| json!({ "reply": reply })));
    }
    Ok(None)
}

// ---------------------------------------------------------------- versions

type Seen = BTreeMap<String, String>;

/// Where this computer is with a record.
struct Local {
    version: Option<Stamp>,
    seen: Seen,
    deleted: bool,
    /// The stamp of a change here that isn't sent yet.
    pending: Option<Stamp>,
}

impl Local {
    fn read(conn: &Connection, kind: Kind, id: &str) -> Result<Local> {
        let version = row(
            conn,
            "SELECT stamp, seen, deleted FROM sync_versions WHERE kind = ?1 AND id = ?2",
            &[kind.as_str(), id],
        )?;
        let pending = row(
            conn,
            "SELECT stamp FROM sync_outbox WHERE kind = ?1 AND id = ?2",
            &[kind.as_str(), id],
        )?;
        let v = version.unwrap_or_default();
        Ok(Local {
            version: text(&v, "stamp").parse().ok(),
            seen: serde_json::from_str(text(&v, "seen")).unwrap_or_default(),
            deleted: v.get("deleted") == Some(&json!(1)),
            pending: pending.and_then(|p| text(&p, "stamp").parse().ok()),
        })
    }

    /// The stamp of the record as it is here.
    fn stamp(&self) -> Option<&Stamp> {
        self.pending.as_ref().or(self.version.as_ref())
    }

    /// Whether the author of a version that has `seen` this knew ours.
    fn known_to(&self, seen: &Seen) -> bool {
        self.pending.is_none()
            && self.version.as_ref().is_none_or(|v| {
                seen.get(&v.device)
                    .is_some_and(|s| s.as_str() >= v.to_string().as_str())
            })
    }
}

fn add_seen(seen: &mut Seen, more: &Seen) {
    for (device, stamp) in more {
        let e = seen.entry(device.clone()).or_default();
        if stamp > e {
            *e = stamp.clone();
        }
    }
}

fn seen_of(stamp: &Stamp) -> Seen {
    Seen::from([(stamp.device.clone(), stamp.to_string())])
}

fn save_version(
    conn: &Connection,
    kind: Kind,
    id: &str,
    stamp: &Stamp,
    seen: &Seen,
    deleted: bool,
) -> Result<()> {
    conn.execute(
        "INSERT INTO sync_versions (kind, id, stamp, seen, deleted) VALUES (?1, ?2, ?3, ?4, ?5) \
         ON CONFLICT(kind, id) DO UPDATE SET stamp = excluded.stamp, seen = excluded.seen, \
           deleted = excluded.deleted WHERE excluded.stamp >= sync_versions.stamp",
        params![
            kind.as_str(),
            id,
            stamp.to_string(),
            serde_json::to_string(seen)?,
            deleted
        ],
    )?;
    Ok(())
}

fn drop_pending(conn: &Connection, kind: Kind, id: &str) -> Result<()> {
    conn.execute(
        "DELETE FROM sync_outbox WHERE kind = ?1 AND id = ?2",
        params![kind.as_str(), id],
    )?;
    Ok(())
}

/// The changes to send, what others need first at the front.
pub fn outgoing(
    conn: &Connection,
    secrets: &dyn SecretStore,
    limit: usize,
) -> Result<Vec<Outgoing>> {
    let mut queued = Vec::new();
    for r in rows(conn, "SELECT kind, id, stamp FROM sync_outbox", &[])? {
        if let (Some(kind), Ok(stamp)) = (
            Kind::parse(text(&r, "kind")),
            text(&r, "stamp").parse::<Stamp>(),
        ) {
            queued.push((kind, stamp, text(&r, "id").to_string()));
        }
    }
    queued.sort();
    queued
        .into_iter()
        .take(limit)
        .map(|(kind, stamp, id)| {
            let mut seen = Local::read(conn, kind, &id)?.seen;
            add_seen(&mut seen, &seen_of(&stamp));
            let body = export(conn, secrets, kind, &id)?;
            Ok(Outgoing {
                kind,
                id,
                stamp,
                envelope: Envelope {
                    format: SYNC_FORMAT,
                    seen,
                    body,
                },
            })
        })
        .collect()
}

/// Queues every record there is: when sync is turned on, and for a relay
/// that was set up again. A record that was synced before keeps its stamp:
/// filling the relay again is no edit, and must not win over one.
/// `secrets_named` are the entries the secret store may have.
pub(super) fn queue_everything(
    conn: &Connection,
    secrets: &dyn SecretStore,
    secrets_named: &BTreeSet<String>,
) -> Result<()> {
    let mut all: Vec<(Kind, String)> = Vec::new();
    let mut add = |kind, sql: &str| -> Result<()> {
        for r in rows(conn, sql, &[])? {
            all.push((kind, text(&r, "id").to_string()));
        }
        Ok(())
    };
    for kind in Kind::ALL {
        if let Some(t) = table(*kind) {
            add(*kind, &format!("SELECT id FROM {}", t.name))?;
        }
    }
    add(Kind::ChannelOrg, "SELECT id FROM channels")?;
    for kind in [Kind::PostContent, Kind::PostSending] {
        add(kind, "SELECT DISTINCT group_id AS id FROM posts")?;
    }
    add(
        Kind::PostTag,
        "SELECT DISTINCT group_id AS id FROM post_tags",
    )?;
    add(
        Kind::ShortLink,
        "SELECT DISTINCT post_id AS id FROM short_links",
    )?;
    // Deletions the others may not have heard of, and merged records.
    for kind in Kind::ALL {
        let sql = "SELECT id FROM sync_versions WHERE kind = ?1";
        for r in rows(conn, sql, &[kind.as_str()])? {
            all.push((*kind, text(&r, "id").to_string()));
        }
    }
    for sql in [
        "SELECT 'feed:' || feed_id || ':' || item_key AS id FROM feed_items",
        "SELECT 'plug:' || post_id || ':' || plug || ':' || channel_id AS id FROM plug_watch \
           UNION SELECT 'plug:' || post_id || ':' || plug || ':' || channel_id FROM plug_jobs",
        "SELECT 'reply:' || comment_id AS id FROM reply_jobs",
    ] {
        for r in rows(conn, sql, &[])? {
            let id = text(&r, "id").to_string();
            if export_action(conn, &id)?.is_some() {
                all.push((Kind::AutoAction, id));
            }
        }
    }
    for key in super::SYNCED_SETTINGS {
        if db::get_setting(conn, key)?.is_some() {
            all.push((Kind::Setting, key.to_string()));
        }
    }
    for name in secrets_named {
        if is_synced_secret(name) && secrets.get(name)?.is_some() {
            all.push((Kind::Secret, name.clone()));
        }
    }
    let tx = db::write_tx(conn)?;
    for (kind, id) in all {
        let local = Local::read(&tx, kind, &id)?;
        match (local.pending, local.version) {
            (Some(_), _) => {}
            (None, Some(v)) => {
                tx.execute(
                    "INSERT INTO sync_outbox (kind, id, stamp) VALUES (?1, ?2, ?3)",
                    params![kind.as_str(), id, v.to_string()],
                )?;
            }
            _ => queue(&tx, kind, &id)?,
        }
    }
    tx.commit()?;
    Ok(())
}

/// After downloading everything: what this computer has from the others and
/// the relay has no more was deleted while it was away, longer ago than
/// deletions are kept. Deletes it here too, an unsent edit of it kept as a
/// previous version. `there` is what the relay has.
pub(super) fn delete_missing(
    conn: &Connection,
    secrets: &dyn SecretStore,
    there: &BTreeSet<(Kind, String)>,
) -> Result<Vec<(Kind, String, Applied)>> {
    let mut gone = Vec::new();
    for r in rows(
        conn,
        "SELECT kind, id, seen FROM sync_versions WHERE deleted = 0",
        &[],
    )? {
        let Some(kind) = Kind::parse(text(&r, "kind")) else {
            continue;
        };
        // A post's state goes with its content; what was done stays done.
        if matches!(kind, Kind::PostSending | Kind::AutoAction) {
            continue;
        }
        let id = text(&r, "id").to_string();
        if !there.contains(&(kind, id.clone())) {
            let seen: Seen = serde_json::from_str(text(&r, "seen")).unwrap_or_default();
            gone.push((kind, id, seen));
        }
    }
    gone.sort();
    gone.into_iter()
        .map(|(kind, id, seen)| {
            let device = state(conn, "device_id")?.unwrap_or_default();
            let clock: Option<Stamp> = state(conn, "clock")?.and_then(|c| c.parse().ok());
            let stamp = Stamp::after(clock.as_ref(), 0, &device);
            let envelope = Envelope {
                format: SYNC_FORMAT,
                seen,
                body: None,
            };
            let out = apply(conn, secrets, kind, &id, &envelope, &stamp, "")?;
            Ok((kind, id, out))
        })
        .collect()
}

/// The relay has this version. A change made since stays queued.
pub fn mark_pushed(conn: &Connection, kind: Kind, id: &str, stamp: &Stamp) -> Result<()> {
    let tx = db::write_tx(conn)?;
    let mut seen = Local::read(&tx, kind, id)?.seen;
    add_seen(&mut seen, &seen_of(stamp));
    let gone = match table(kind) {
        Some(t) => !exists(&tx, t.name, id)? && alias(&tx, kind, id)?.is_none(),
        None => false,
    };
    save_version(&tx, kind, id, stamp, &seen, gone)?;
    tx.execute(
        "DELETE FROM sync_outbox WHERE kind = ?1 AND id = ?2 AND stamp = ?3",
        params![kind.as_str(), id, stamp.to_string()],
    )?;
    tx.commit()?;
    Ok(())
}

// ----------------------------------------------------------- merged records

fn alias(conn: &Connection, kind: Kind, id: &str) -> Result<Option<String>> {
    Ok(conn
        .query_row(
            "SELECT new_id FROM sync_alias WHERE kind = ?1 AND old_id = ?2",
            params![kind.as_str(), id],
            |r| r.get(0),
        )
        .optional()?)
}

/// Replaces ids of merged records, alone or quoted inside a JSON text.
fn follow_aliases(conn: &Connection, body: &mut Value) -> Result<()> {
    fn walk(v: &mut Value, old: &str, new: &str, quoted: &str) {
        match v {
            Value::String(s) if s == old => *s = new.into(),
            Value::String(s) if s.contains(quoted) => *s = s.replace(quoted, &format!("\"{new}\"")),
            Value::Array(a) => a.iter_mut().for_each(|v| walk(v, old, new, quoted)),
            Value::Object(o) => o.values_mut().for_each(|v| walk(v, old, new, quoted)),
            _ => {}
        }
    }
    for a in rows(conn, "SELECT old_id, new_id FROM sync_alias", &[])? {
        let old = text(&a, "old_id");
        walk(body, old, text(&a, "new_id"), &format!("\"{old}\""));
    }
    Ok(())
}

/// Another row here that is the same thing as an incoming record.
fn twin(conn: &Connection, kind: Kind, id: &str, body: &Value) -> Result<Option<String>> {
    let (table, a, b) = match kind {
        Kind::Tag => ("tags", "name", "name"),
        Kind::Customer => ("customers", "name", "name"),
        Kind::Channel => ("channels", "provider", "external_id"),
        Kind::PlugRule => ("plug_rules", "channel_id", "plug"),
        _ => return Ok(None),
    };
    Ok(conn
        .query_row(
            &format!("SELECT id FROM {table} WHERE {a} = ?1 AND {b} = ?2 AND id <> ?3"),
            params![sql_of(body.get(a)), sql_of(body.get(b)), id],
            |r| r.get(0),
        )
        .optional()?)
}

/// Columns that hold the id of a record of `kind`.
fn id_columns(kind: Kind) -> &'static [(&'static str, &'static str)] {
    match kind {
        Kind::Tag => &[("post_tags", "tag_id")],
        Kind::Customer => &[("channels", "customer_id")],
        Kind::PlugRule => &[("plug_watch", "rule_id")],
        Kind::Channel => &[
            ("posts", "channel_id"),
            ("signatures", "channel_id"),
            ("plug_rules", "channel_id"),
            ("plug_watch", "channel_id"),
            ("plug_jobs", "channel_id"),
            ("reply_rules", "channel_id"),
            ("reply_jobs", "channel_id"),
            ("reply_channels", "channel_id"),
            ("reply_seen", "channel_id"),
            ("reply_relay", "channel_id"),
            ("relay_leases", "channel_id"),
        ],
        _ => &[],
    }
}

/// JSON columns that name channels.
const CHANNELS_IN_JSON: &[(&str, &str)] = &[
    ("posts", "settings"),
    ("sets", "content"),
    ("series", "template"),
    ("feeds", "channel_ids"),
    ("webhooks", "channel_ids"),
];

/// Makes `lose` and `keep`, the same thing under two ids, one: `keep`.
fn merge_ids(
    conn: &Connection,
    secrets: &dyn SecretStore,
    kind: Kind,
    lose: &str,
    keep: &str,
) -> Result<()> {
    let Some(t) = table(kind) else { return Ok(()) };
    conn.execute(
        "UPDATE sync_alias SET new_id = ?3 WHERE kind = ?1 AND new_id = ?2",
        params![kind.as_str(), lose, keep],
    )?;
    conn.execute(
        "INSERT INTO sync_alias (kind, old_id, new_id) VALUES (?1, ?2, ?3) \
         ON CONFLICT(kind, old_id) DO UPDATE SET new_id = excluded.new_id",
        params![kind.as_str(), lose, keep],
    )?;
    let had_both = exists(conn, t.name, keep)?;
    if !had_both {
        conn.execute(
            &format!("UPDATE {} SET id = ?2 WHERE id = ?1", t.name),
            params![lose, keep],
        )?;
    }
    for (table, col) in id_columns(kind) {
        conn.execute(
            &format!("UPDATE OR IGNORE {table} SET {col} = ?2 WHERE {col} = ?1"),
            params![lose, keep],
        )?;
    }
    if kind == Kind::Channel {
        for (table, col) in CHANNELS_IN_JSON {
            conn.execute(
                &format!(
                    "UPDATE {table} SET {col} = replace({col}, ?1, ?2) WHERE instr({col}, ?1) > 0"
                ),
                params![format!("\"{lose}\""), format!("\"{keep}\"")],
            )?;
        }
        if let Some(s) = secrets.get(lose)? {
            if secrets.get(keep)?.is_none() {
                secrets.set(keep, &s)?;
            }
            secrets.delete(lose)?;
        }
    }
    if had_both {
        conn.execute(
            &format!("DELETE FROM {} WHERE id = ?1", t.name),
            params![lose],
        )?;
    }
    Ok(())
}

/// Whether a record another one refers to is here.
#[derive(PartialEq)]
enum Presence {
    Here,
    /// Deleted: the reference is dropped.
    Gone,
    /// Not here yet.
    Unknown,
}

fn presence(conn: &Connection, kind: Kind, id: &str) -> Result<Presence> {
    let Some(t) = table(kind) else {
        return Ok(Presence::Unknown);
    };
    if exists(conn, t.name, id)? {
        return Ok(Presence::Here);
    }
    let l = Local::read(conn, kind, id)?;
    Ok(if l.deleted || l.pending.is_some() {
        Presence::Gone
    } else {
        Presence::Unknown
    })
}

// ------------------------------------------------------------------- apply

/// What writing a record came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Wrote {
    /// The record is now as sent.
    AsSent,
    /// It is now something else: other computers must hear of it.
    Merged,
    /// As `Merged`, because it would have changed a post that is out.
    Refused,
    Waiting,
}

struct Incoming<'a> {
    kind: Kind,
    id: &'a str,
    stamp: &'a Stamp,
    envelope: &'a Envelope,
    from: &'a str,
}

/// Merges a record from another computer, in one transaction. `from` is the
/// name the person gave that computer.
pub fn apply(
    conn: &Connection,
    secrets: &dyn SecretStore,
    kind: Kind,
    id: &str,
    envelope: &Envelope,
    stamp: &Stamp,
    from: &str,
) -> Result<Applied> {
    if envelope.format > SYNC_FORMAT {
        return Ok(Applied::NewerFormat);
    }
    let tx = db::write_tx(conn)?;
    let inc = Incoming {
        kind,
        id,
        stamp,
        envelope,
        from,
    };
    let out = while_applying(&tx, || apply_in(&tx, secrets, &inc, false))?;
    tx.commit()?;
    Ok(out)
}

/// [`while_applying`] in a transaction of its own.
pub(super) fn applying<T>(
    conn: &Connection,
    f: impl FnOnce(&Connection) -> Result<T>,
) -> Result<T> {
    let tx = db::write_tx(conn)?;
    let out = while_applying(&tx, || f(&tx))?;
    tx.commit()?;
    Ok(out)
}

/// Runs `f` with the triggers quiet. Only inside a transaction: if `f`
/// fails, rolling back turns them on again.
fn while_applying<T>(tx: &Connection, f: impl FnOnce() -> Result<T>) -> Result<T> {
    tx.execute_batch("PRAGMA defer_foreign_keys = ON")?;
    set_state(tx, "applying", "1")?;
    let out = f()?;
    set_state(tx, "applying", "0")?;
    Ok(out)
}

/// `again`: from the waiting list, so the version may be recorded already.
fn apply_in(
    tx: &Connection,
    secrets: &dyn SecretStore,
    inc: &Incoming,
    again: bool,
) -> Result<Applied> {
    let local = Local::read(tx, inc.kind, inc.id)?;
    if !again && local.version.as_ref().is_some_and(|v| inc.stamp <= v) {
        return Ok(Applied::Stale);
    }
    // Every later change here gets a later stamp than what was seen.
    let clock: Option<Stamp> = state(tx, "clock")?.and_then(|c| c.parse().ok());
    if clock.is_none_or(|c| *inc.stamp > c) {
        set_state(tx, "clock", &inc.stamp.to_string())?;
    }
    let mut body = inc.envelope.body.clone();
    if let Some(b) = &mut body {
        follow_aliases(tx, b)?;
    }
    if inc.kind == Kind::PostSending {
        return apply_sending(tx, inc, &local, body.as_ref(), again);
    }
    // Later wins; except that a deleted channel stays deleted (its posts are
    // gone, and connecting it again makes a new one), an action done stays
    // done, and a merge both computers found needs saying once.
    let later = local.pending.as_ref().is_none_or(|p| inc.stamp > p);
    let merge = body
        .as_ref()
        .and_then(|b| b.get("merged_into"))
        .and_then(Value::as_str);
    let always = inc.kind == Kind::AutoAction
        || (inc.kind == Kind::Channel && inc.envelope.body.is_none())
        || (merge.is_some() && alias(tx, inc.kind, inc.id)?.as_deref() == merge);
    if !later && !always {
        return Ok(Applied::Stale);
    }

    let before = export(tx, secrets, inc.kind, inc.id)?;
    let lost = keeps_previous(inc.kind)
        && !local.known_to(&inc.envelope.seen)
        && before.is_some()
        && plain(before.as_ref()) != plain(body.as_ref())
        && (inc.kind != Kind::PostContent || typed_here(tx, inc.id, body.as_ref())?);
    let wrote = write(tx, secrets, inc, body.as_ref())?;
    if wrote == Wrote::Waiting {
        wait(tx, inc)?;
        return Ok(Applied::Waiting);
    }
    if lost && let (Some(b), Some(at)) = (&before, local.stamp()) {
        keep_previous(tx, inc.kind, inc.id, at, inc.from, b)?;
    }
    if wrote == Wrote::Refused
        && let Some(b) = &body
    {
        keep_previous(tx, inc.kind, inc.id, inc.stamp, inc.from, b)?;
    }
    if inc.kind == Kind::PostContent && wrote != Wrote::Refused {
        forget_versions_in_use(tx, inc.id)?;
    }
    finish(tx, inc, &local, wrote)?;
    Ok(match wrote {
        Wrote::Refused => Applied::RefusedSentPost,
        _ if lost => Applied::KeptLocalAsPrevious,
        _ => Applied::Taken,
    })
}

/// Records the version, and queues the record again if it became something
/// its author doesn't have.
fn finish(tx: &Connection, inc: &Incoming, local: &Local, wrote: Wrote) -> Result<()> {
    let merged = wrote != Wrote::AsSent;
    let mut seen = inc.envelope.seen.clone();
    add_seen(&mut seen, &seen_of(inc.stamp));
    if wrote == Wrote::Refused {
        // Not taken into account: whoever has it keeps it as a previous
        // version when the refusal arrives, and says so.
        let device = &inc.stamp.device;
        match local.seen.get(device) {
            Some(before) => seen.insert(device.clone(), before.clone()),
            None => seen.remove(device),
        };
    }
    if merged {
        add_seen(&mut seen, &local.seen);
        if let Some(p) = &local.pending {
            add_seen(&mut seen, &seen_of(p));
        }
    }
    let deleted = inc.envelope.body.is_none();
    save_version(tx, inc.kind, inc.id, inc.stamp, &seen, deleted)?;
    drop_pending(tx, inc.kind, inc.id)?;
    tx.execute(
        "DELETE FROM sync_waiting WHERE kind = ?1 AND id = ?2 AND stamp <= ?3",
        params![inc.kind.as_str(), inc.id, inc.stamp.to_string()],
    )?;
    if merged {
        queue(tx, inc.kind, inc.id)?;
    }
    Ok(())
}

fn wait(tx: &Connection, inc: &Incoming) -> Result<()> {
    tx.execute(
        "INSERT INTO sync_waiting (kind, id, stamp, device_name, envelope) \
         VALUES (?1, ?2, ?3, ?4, ?5) \
         ON CONFLICT(kind, id) DO UPDATE SET stamp = excluded.stamp, \
           device_name = excluded.device_name, envelope = excluded.envelope \
         WHERE excluded.stamp > sync_waiting.stamp",
        params![
            inc.kind.as_str(),
            inc.id,
            inc.stamp.to_string(),
            inc.from,
            serde_json::to_string(inc.envelope)?
        ],
    )?;
    Ok(())
}

/// Tries the waiting records again, until none of them can go on. Returns
/// how many were applied.
pub fn retry_waiting(conn: &Connection, secrets: &dyn SecretStore) -> Result<usize> {
    let mut applied = 0;
    loop {
        let mut waiting = rows(
            conn,
            "SELECT kind, id, stamp, device_name, envelope FROM sync_waiting",
            &[],
        )?;
        waiting.sort_by_key(|w| Kind::parse(text(w, "kind")));
        let before = applied;
        for w in &waiting {
            let (Some(kind), Ok(stamp), Ok(envelope)) = (
                Kind::parse(text(w, "kind")),
                text(w, "stamp").parse::<Stamp>(),
                serde_json::from_str::<Envelope>(text(w, "envelope")),
            ) else {
                continue;
            };
            let tx = db::write_tx(conn)?;
            let inc = Incoming {
                kind,
                id: text(w, "id"),
                stamp: &stamp,
                envelope: &envelope,
                from: text(w, "device_name"),
            };
            let out = while_applying(&tx, || {
                let out = apply_in(&tx, secrets, &inc, true)?;
                if out == Applied::Stale {
                    tx.execute(
                        "DELETE FROM sync_waiting WHERE kind = ?1 AND id = ?2",
                        params![kind.as_str(), inc.id],
                    )?;
                }
                Ok(out)
            })?;
            tx.commit()?;
            if out != Applied::Waiting {
                applied += 1;
            }
        }
        if applied == before {
            return Ok(applied);
        }
    }
}

/// Writes a record's body, whoever it came from.
fn write(
    tx: &Connection,
    secrets: &dyn SecretStore,
    inc: &Incoming,
    body: Option<&Value>,
) -> Result<Wrote> {
    let (kind, id) = (inc.kind, inc.id);
    if table(kind).is_some() {
        return write_row(tx, secrets, inc, body);
    }
    match kind {
        Kind::ChannelOrg => write_org(tx, id, body),
        Kind::Secret => {
            if !is_synced_secret(id) {
                return Ok(Wrote::AsSent);
            }
            if id == crate::MEDIA_BUCKET_KEY {
                // The other programs of this computer read it again.
                let rev = uuid::Uuid::new_v4().to_string();
                db::set_setting(tx, crate::MEDIA_BUCKET_REV_KEY, &rev)?;
            }
            let to = alias(tx, Kind::Channel, id)?;
            match (body.and_then(|b| b.get("secrets")), &to) {
                (Some(Value::Object(s)), None) => secrets.set(id, s)?,
                // The sign-in of a channel that became another: only if that
                // one has none.
                (Some(Value::Object(s)), Some(to)) if secrets.get(to)?.is_none() => {
                    secrets.set(to, s)?
                }
                (None, None) => secrets.delete(id)?,
                _ => {}
            }
            Ok(Wrote::AsSent)
        }
        Kind::Setting => {
            if !records::is_synced_setting(id) {
                return Ok(Wrote::AsSent);
            }
            match body.and_then(|b| b.get("value")).and_then(Value::as_str) {
                Some(v) => db::set_setting(tx, id, v)?,
                None => {
                    tx.execute("DELETE FROM settings WHERE key = ?1", params![id])?;
                }
            }
            Ok(Wrote::AsSent)
        }
        Kind::PostContent => write_content(tx, inc, body),
        Kind::PostTag => {
            let mut tags = Vec::new();
            for t in body.map(|b| list(b, "tags")).unwrap_or_default() {
                let t = t.as_str().unwrap_or_default();
                match presence(tx, Kind::Tag, t)? {
                    Presence::Here => tags.push(t),
                    Presence::Gone => {}
                    Presence::Unknown => return Ok(Wrote::Waiting),
                }
            }
            tx.execute("DELETE FROM post_tags WHERE group_id = ?1", params![id])?;
            for t in tags {
                tx.execute(
                    "INSERT OR IGNORE INTO post_tags (group_id, tag_id) VALUES (?1, ?2)",
                    params![id, t],
                )?;
            }
            Ok(Wrote::AsSent)
        }
        Kind::ShortLink => {
            tx.execute("DELETE FROM short_links WHERE post_id = ?1", params![id])?;
            for l in body.map(|b| list(b, "links")).unwrap_or_default() {
                let mut values = vec![("post_id", Sql::Text(id.into()))];
                for c in ["original", "short", "service", "created_at"] {
                    values.push((c, sql_of(l.get(c))));
                }
                insert(tx, "short_links", &values)?;
            }
            Ok(Wrote::AsSent)
        }
        Kind::AutoAction => write_action(tx, id, body),
        _ => Ok(Wrote::AsSent),
    }
}

/// Kinds that are one row of a table.
fn write_row(
    tx: &Connection,
    secrets: &dyn SecretStore,
    inc: &Incoming,
    body: Option<&Value>,
) -> Result<Wrote> {
    let (kind, id) = (inc.kind, inc.id);
    let t = table(kind).expect("a kind with a table");
    if let Some(keep) = body
        .and_then(|b| b.get("merged_into"))
        .and_then(Value::as_str)
    {
        // Both computers may have found it; the lower id is kept by both.
        if keep < id {
            merge_ids(tx, secrets, kind, id, keep)?;
        }
        return Ok(Wrote::AsSent);
    }
    if alias(tx, kind, id)?.is_some() {
        return Ok(Wrote::Merged);
    }
    let Some(body) = body else {
        if kind == Kind::Channel {
            before_channel_goes(tx, inc)?;
        }
        tx.execute(
            &format!("DELETE FROM {} WHERE id = ?1", t.name),
            params![id],
        )?;
        return Ok(Wrote::AsSent);
    };
    if kind == Kind::Channel && matches!(presence(tx, kind, id)?, Presence::Gone) {
        return Ok(Wrote::Merged);
    }
    // What belongs to one channel goes with it.
    if matches!(kind, Kind::Signature | Kind::PlugRule | Kind::ReplyRule)
        && let Some(channel) = body.get("channel_id").and_then(Value::as_str)
    {
        match presence(tx, Kind::Channel, channel)? {
            Presence::Here => {}
            Presence::Gone => return Ok(Wrote::AsSent),
            Presence::Unknown => return Ok(Wrote::Waiting),
        }
    }
    if let Some(other) = twin(tx, kind, id, body)? {
        let (lose, keep) = if other.as_str() < id {
            (id, other.as_str())
        } else {
            (other.as_str(), id)
        };
        merge_ids(tx, secrets, kind, lose, keep)?;
        if keep != id {
            return Ok(Wrote::Merged);
        }
        queue(tx, kind, lose)?;
    }

    let mut out = Wrote::AsSent;
    let mut values: Vec<(&str, Sql)> = t.cols.iter().map(|c| (*c, sql_of(body.get(*c)))).collect();
    if t.updated_at {
        values.push(("updated_at", Sql::Text(ts(Utc::now()))));
    }
    if kind == Kind::Series {
        // The newest occurrence made, by anyone.
        let here: Option<String> = tx
            .query_row(
                "SELECT last_at FROM series WHERE id = ?1",
                params![id],
                |r| r.get(0),
            )
            .optional()?;
        for (c, v) in &mut values {
            if *c == "last_at"
                && let (Some(h), Sql::Text(theirs)) = (&here, &*v)
                && h > theirs
            {
                *v = Sql::Text(h.clone());
                out = Wrote::Merged;
            }
        }
    }
    if exists(tx, t.name, id)? {
        update(tx, t.name, &values, "id", id)?;
    } else {
        values.push(("id", Sql::Text(id.into())));
        values.push(("created_at", sql_of(body.get("created_at"))));
        if kind == Kind::Media {
            values.push(("path", Sql::Text(media_path(tx, id, body)?)));
        }
        insert(tx, t.name, &values)?;
    }
    if let (Kind::Media, Some(sha)) = (kind, body.get("sha256").and_then(Value::as_str)) {
        tx.execute(
            "INSERT INTO sync_media (media_id, sha) VALUES (?1, ?2) \
             ON CONFLICT(media_id) DO UPDATE SET sha = excluded.sha, bucket = NULL \
             WHERE sha <> excluded.sha",
            params![id, sha],
        )?;
    }
    Ok(out)
}

/// Where a file from another computer goes: next to this workspace's own.
fn media_path(conn: &Connection, id: &str, body: &Value) -> Result<String> {
    let dir = media_dir(conn)?;
    Ok(match body.get("ext").and_then(Value::as_str) {
        Some(ext) if !ext.is_empty() => media_file(&dir, &format!("{id}.{ext}")),
        _ => media_file(&dir, id),
    })
}

fn media_dir(conn: &Connection) -> Result<String> {
    Ok(conn.query_row("SELECT posta_media_dir()", [], |r| r.get(0))?)
}

/// The path of a media file here. The name comes from another computer: it
/// can't lead out of the folder.
fn media_file(dir: &str, name: &str) -> String {
    let safe = |s: &str| -> String {
        s.chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
            .collect()
    };
    let name = match name.rsplit_once('.') {
        Some((stem, ext)) => format!("{}.{}", safe(stem), safe(ext)),
        None => safe(name),
    };
    Path::new(dir).join(name).to_string_lossy().into_owned()
}

/// Another computer removed a channel. Posts on it that never went out are
/// kept as previous versions of their group.
fn before_channel_goes(tx: &Connection, inc: &Incoming) -> Result<()> {
    let groups = rows(
        tx,
        &format!(
            "SELECT DISTINCT group_id FROM posts WHERE channel_id = ?1 AND status NOT IN {SENT}"
        ),
        &[inc.id],
    )?;
    for g in &groups {
        let g = text(g, "group_id");
        if let Some(body) = export_content(tx, g)? {
            let local = Local::read(tx, Kind::PostContent, g)?;
            let at = local.stamp().unwrap_or(inc.stamp);
            keep_previous(tx, Kind::PostContent, g, at, inc.from, &body)?;
        }
    }
    tx.execute(
        &format!(
            "INSERT INTO sync_deleted_posts (post_id, group_id, sent) \
               SELECT id, group_id, status IN {SENT} FROM posts WHERE channel_id = ?1 \
             ON CONFLICT(post_id) DO UPDATE SET sent = excluded.sent"
        ),
        params![inc.id],
    )?;
    Ok(())
}

fn write_org(tx: &Connection, id: &str, body: Option<&Value>) -> Result<Wrote> {
    let Some(body) = body else {
        return Ok(Wrote::AsSent);
    };
    if alias(tx, Kind::Channel, id)?.is_some() {
        return Ok(Wrote::AsSent);
    }
    match presence(tx, Kind::Channel, id)? {
        Presence::Here => {}
        Presence::Gone => return Ok(Wrote::AsSent),
        Presence::Unknown => return Ok(Wrote::Waiting),
    }
    let mut values: Vec<(&str, Sql)> = schema::CHANNEL_ORG
        .iter()
        .map(|c| (*c, sql_of(body.get(*c))))
        .collect();
    if let Some(customer) = body.get("customer_id").and_then(Value::as_str) {
        match presence(tx, Kind::Customer, customer)? {
            Presence::Here => {}
            Presence::Gone => values.retain(|(c, _)| *c != "customer_id"),
            Presence::Unknown => return Ok(Wrote::Waiting),
        }
    }
    update(tx, "channels", &values, "id", id)?;
    Ok(Wrote::AsSent)
}

// ------------------------------------------------------------------- posts

fn is_sent(status: &str) -> bool {
    matches!(status, "publishing" | "published")
}

/// Content columns of a row, for comparing.
fn content_of(row: &Map<String, Value>) -> Map<String, Value> {
    row.iter()
        .filter(|(k, _)| schema::POST_CONTENT.contains(&k.as_str()))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect()
}

/// A body without what its author knew, for comparing.
fn plain(body: Option<&Value>) -> Option<Value> {
    let body = body?;
    let Some(rows) = body.get("rows").and_then(Value::as_array) else {
        return Some(body.clone());
    };
    if rows.is_empty() {
        return None;
    }
    let mut rows: Vec<Value> = rows.clone();
    for r in rows.iter_mut().filter_map(Value::as_object_mut) {
        r.remove("sent");
        r.remove("knows_claim");
    }
    Some(Value::Array(rows))
}

fn delete_post(tx: &Connection, id: &str) -> Result<()> {
    // With the replies under it, which the database deletes too.
    tx.execute(
        &format!(
            "WITH RECURSIVE t(id) AS (SELECT ?1 UNION SELECT p.id FROM posts p JOIN t ON p.parent_id = t.id) \
             INSERT INTO sync_deleted_posts (post_id, group_id, sent) \
               SELECT id, group_id, status IN {SENT} OR handed_off = 1 FROM posts \
                 WHERE id IN (SELECT id FROM t) \
             ON CONFLICT(post_id) DO UPDATE SET sent = excluded.sent"
        ),
        params![id],
    )?;
    tx.execute("DELETE FROM posts WHERE id = ?1", params![id])?;
    Ok(())
}

fn content_values(dir: &str, r: &Map<String, Value>) -> Vec<(&'static str, Sql)> {
    schema::POST_CONTENT[1..]
        .iter()
        .map(|c| match (*c, r.get(*c)) {
            ("media", Some(Value::String(list))) => (
                *c,
                Sql::Text(with_paths(list, |name| media_file(dir, name))),
            ),
            (c, v) => (c, sql_of(v)),
        })
        .collect()
}

/// A new post, as a draft until its status is known. Returns whether it was
/// deleted here before.
fn insert_post(tx: &Connection, group: &str, id: &str, r: &Map<String, Value>) -> Result<bool> {
    let now = Sql::Text(ts(Utc::now()));
    let mut values = content_values(&media_dir(tx)?, r);
    if let Some(parent) = r.get("parent_id").and_then(Value::as_str)
        && !exists(tx, "posts", parent)?
    {
        values.retain(|(c, _)| *c != "parent_id");
    }
    values.extend([
        ("id", Sql::Text(id.into())),
        ("group_id", Sql::Text(group.into())),
        ("status", Sql::Text("draft".into())),
        ("created_at", sql_of(r.get("created_at"))),
        ("updated_at", now),
    ]);
    insert(tx, "posts", &values)?;
    let revived = tx.execute(
        "DELETE FROM sync_deleted_posts WHERE post_id = ?1",
        params![id],
    )?;
    Ok(revived > 0)
}

fn update_post(tx: &Connection, id: &str, r: &Map<String, Value>) -> Result<()> {
    // A new time is a new decision: "send it although it's late" and the
    // next try were about the old one.
    tx.execute(
        "UPDATE posts SET late_ok = 0, retry_at = NULL, attempts = 0 \
         WHERE id = ?1 AND publish_at IS NOT ?2",
        params![id, sql_of(r.get("publish_at"))],
    )?;
    let mut values = content_values(&media_dir(tx)?, r);
    values.push(("updated_at", Sql::Text(ts(Utc::now()))));
    tx.execute(
        "UPDATE sync_rounds SET held_edit = 0 WHERE post_id = ?1",
        params![id],
    )?;
    update(tx, "posts", &values, "id", id)
}

/// Whether replacing the posts of a group loses something typed here. The
/// text of one the platform holds is only news of what is there: its author
/// had it, unless it was changed from here.
fn typed_here(tx: &Connection, group: &str, body: Option<&Value>) -> Result<bool> {
    let theirs = body.map(|b| list(b, "rows")).unwrap_or_default();
    let here = rows(
        tx,
        &format!(
            "SELECT id, {}, {KNOWS_CLAIM} AS knows_claim, \
               (status = 'scheduled' AND handed_off = 1 AND NOT EXISTS (SELECT 1 FROM sync_rounds \
                  WHERE post_id = posts.id AND held_edit = 1)) AS only_held \
             FROM posts WHERE group_id = ?1",
            content_cols()
        ),
        &[group],
    )?;
    Ok(here.iter().any(|h| {
        let r = theirs
            .iter()
            .filter_map(Value::as_object)
            .find(|r| text(r, "id") == text(h, "id"));
        match r {
            Some(r) => {
                content_of(r) != content_of(h)
                    && !(int(h, "only_held") == 1 && int(r, "knows_claim") >= int(h, "knows_claim"))
            }
            None => true,
        }
    }))
}

/// An occurrence of a recurring post made by two computers at once: `true`
/// if the incoming one is dropped for the one here. A sent one stays, else
/// the lower group id.
fn loses_to_occurrence_here(
    tx: &Connection,
    group: &str,
    id: &str,
    r: &Map<String, Value>,
) -> Result<bool> {
    if r.get("series_id").is_none_or(Value::is_null)
        || !r.get("parent_id").is_none_or(Value::is_null)
    {
        return Ok(false);
    }
    let other = row(
        tx,
        "SELECT id, group_id, status FROM posts WHERE series_id = ?1 AND channel_id = ?2 \
           AND occurrence_at = ?3 AND parent_id IS NULL AND id <> ?4",
        &[
            text(r, "series_id"),
            text(r, "channel_id"),
            text(r, "occurrence_at"),
            id,
        ],
    )?;
    let Some(other) = other else { return Ok(false) };
    let other_group = text(&other, "group_id");
    if is_sent(text(&other, "status")) || other_group < group {
        return Ok(true);
    }
    delete_post(tx, text(&other, "id"))?;
    queue(tx, Kind::PostContent, other_group)?;
    queue(tx, Kind::PostSending, other_group)?;
    Ok(false)
}

/// Something done elsewhere to a post, without knowing that the platform
/// holds it: it is done there too ([`crate::Dandipost::sync_do_held_wishes`]).
fn wish(
    tx: &Connection,
    id: &str,
    what: &str,
    stamp: &Stamp,
    body: Option<&Map<String, Value>>,
) -> Result<()> {
    tx.execute(
        "INSERT INTO sync_held_wishes (post_id, what, stamp, body) VALUES (?1, ?2, ?3, ?4) \
         ON CONFLICT(post_id, what) DO UPDATE SET stamp = excluded.stamp, \
           body = excluded.body, base = NULL, tries = 0, next_at = NULL WHERE excluded.stamp > stamp",
        params![
            id,
            what,
            stamp.to_string(),
            body.map(serde_json::to_string).transpose()?
        ],
    )?;
    Ok(())
}

/// One post's content as it is synced.
pub(super) fn content_row(conn: &Connection, id: &str) -> Result<Map<String, Value>> {
    row(
        conn,
        &format!("SELECT id, {} FROM posts WHERE id = ?1", content_cols()),
        &[id],
    )?
    .ok_or_else(|| Error::NotFound(format!("post {id}")))
}

/// The posts of a replaced version (none when it isn't one of a post).
pub(super) fn version_rows(conn: &Connection, seq: i64) -> Result<Vec<Map<String, Value>>> {
    let found = row(
        conn,
        "SELECT body FROM sync_previous WHERE seq = CAST(?1 AS INTEGER) AND kind = ?2",
        &[&seq.to_string(), Kind::PostContent.as_str()],
    )?;
    let Some(found) = found else {
        return Ok(vec![]);
    };
    let mut body: Value = serde_json::from_str(text(&found, "body"))?;
    follow_aliases(conn, &mut body)?;
    let rows = list(&body, "rows").iter().filter_map(Value::as_object);
    Ok(rows.cloned().collect())
}

/// Previous versions of a post that say what it says now: they came through
/// after all.
pub(super) fn forget_versions_in_use(conn: &Connection, group: &str) -> Result<()> {
    let now = export_content(conn, group)?;
    let now: BTreeMap<&str, Map<String, Value>> = now
        .as_ref()
        .map(|b| list(b, "rows"))
        .unwrap_or_default()
        .iter()
        .filter_map(Value::as_object)
        .map(|r| (text(r, "id"), content_of(r)))
        .collect();
    for v in previous_versions(conn, Kind::PostContent, group)? {
        let mut rows = list(&v.body, "rows")
            .iter()
            .filter_map(Value::as_object)
            .peekable();
        if rows.peek().is_some() && rows.all(|r| now.get(text(r, "id")) == Some(&content_of(r))) {
            conn.execute("DELETE FROM sync_previous WHERE seq = ?1", params![v.seq])?;
        }
    }
    Ok(())
}

fn write_content(tx: &Connection, inc: &Incoming, body: Option<&Value>) -> Result<Wrote> {
    let group = inc.id;
    let incoming: Vec<&Map<String, Value>> = body
        .map(|b| list(b, "rows"))
        .unwrap_or_default()
        .iter()
        .filter_map(Value::as_object)
        .collect();
    let mut gone_channels = BTreeSet::new();
    for r in &incoming {
        let channel = text(r, "channel_id");
        match presence(tx, Kind::Channel, channel)? {
            Presence::Here => {}
            Presence::Gone => {
                gone_channels.insert(channel);
            }
            Presence::Unknown => return Ok(Wrote::Waiting),
        }
    }
    let deleted_sent: BTreeSet<&str> = body
        .map(|b| list(b, "deleted_sent"))
        .unwrap_or_default()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    let here = rows(
        tx,
        &format!(
            "SELECT id, {KNOWN_SENT} AS sent, {}, {KNOWS_CLAIM} AS knows_claim, \
               (status = 'scheduled' AND handed_off = 1) AS held \
             FROM posts WHERE group_id = ?1 {THREAD_ORDER}",
            content_cols()
        ),
        &[group],
    )?;
    let here: BTreeMap<&str, &Map<String, Value>> =
        here.iter().map(|r| (text(r, "id"), r)).collect();
    let known_gone = rows(
        tx,
        "SELECT post_id FROM sync_deleted_posts WHERE group_id = ?1 AND sent = 1",
        &[group],
    )?;
    let known_gone: BTreeSet<&str> = known_gone.iter().map(|r| text(r, "post_id")).collect();

    let known_out = |h: &Map<String, Value>| h.get("sent") == Some(&json!(1));
    let held = |h: &Map<String, Value>| int(h, "held") == 1;
    let mut out = Wrote::AsSent;
    let mut dropped: BTreeSet<&str> = BTreeSet::new();
    for r in &incoming {
        let id = text(r, "id");
        // Deleted by someone who knew it was out: for good.
        let dead = known_gone.contains(id) || gone_channels.contains(text(r, "channel_id"));
        if dead || dropped.contains(text(r, "parent_id")) || {
            !here.contains_key(id) && loses_to_occurrence_here(tx, group, id, r)?
        } {
            dropped.insert(id);
            out = out.max_merged();
            continue;
        }
        let knew_sent = r.get("sent") == Some(&json!(true));
        match here.get(id) {
            None => {
                if insert_post(tx, group, id, r)? {
                    // Deleted here before, so its status went by: a draft
                    // makes whoever knows better say so.
                    queue(tx, Kind::PostSending, group)?;
                }
            }
            Some(h) if content_of(h) == content_of(r) => {}
            Some(h) if known_out(h) && !knew_sent => {
                out = Wrote::Refused;
                continue;
            }
            Some(h) if held(h) && int(r, "knows_claim") < int(h, "knows_claim") => {
                wish(tx, id, "change", inc.stamp, Some(r))?;
                out = Wrote::Refused;
                continue;
            }
            Some(_) => update_post(tx, id, r)?,
        }
        if knew_sent {
            tx.execute(
                &format!(
                    "INSERT INTO sync_rounds (post_id, told_sent) \
                       SELECT id, 1 FROM posts WHERE id = ?1 AND status NOT IN {SENT} \
                     ON CONFLICT(post_id) DO UPDATE SET told_sent = 1"
                ),
                params![id],
            )?;
        }
    }
    for (id, h) in &here {
        if incoming.iter().any(|r| text(r, "id") == *id) {
            continue;
        }
        if (known_out(h) || held(h)) && !deleted_sent.contains(id) {
            if held(h) {
                wish(tx, id, "delete", inc.stamp, None)?;
            }
            out = out.max_merged();
        } else {
            delete_post(tx, id)?;
        }
    }
    for id in deleted_sent {
        tx.execute(
            "INSERT INTO sync_deleted_posts (post_id, group_id, sent) VALUES (?1, ?2, 1) \
             ON CONFLICT(post_id) DO UPDATE SET sent = 1",
            params![id, group],
        )?;
    }
    // Posts deleted here that others don't know of yet.
    let all_known = known_gone.iter().all(|g| {
        body.map(|b| list(b, "deleted_sent"))
            .unwrap_or_default()
            .iter()
            .any(|d| d.as_str() == Some(g))
    });
    if !all_known {
        out = out.max_merged();
    }
    Ok(out)
}

impl Wrote {
    fn max_merged(self) -> Wrote {
        if self == Wrote::Refused {
            self
        } else {
            Wrote::Merged
        }
    }
}

/// How far a status is, for choosing between two computers' news of the same
/// round.
fn status_rank(status: &str) -> u8 {
    match status {
        "draft" => 0,
        "scheduled" => 1,
        "publishing" => 2,
        _ => 3,
    }
}

/// Merges the sending state post by post, whichever record is later.
fn apply_sending(
    tx: &Connection,
    inc: &Incoming,
    local: &Local,
    body: Option<&Value>,
    again: bool,
) -> Result<Applied> {
    let group = inc.id;
    let here = rows(
        tx,
        &format!(
            "SELECT posts.id, {}, {KNOWN_SENT} AS sent, {ROUND} \
             FROM posts LEFT JOIN sync_rounds r ON r.post_id = posts.id \
             WHERE group_id = ?1",
            schema::POST_SENDING.join(", ")
        ),
        &[group],
    )?;
    let here: BTreeMap<&str, &Map<String, Value>> =
        here.iter().map(|r| (text(r, "id"), r)).collect();
    let theirs: Vec<&Map<String, Value>> = body
        .map(|b| list(b, "posts"))
        .unwrap_or_default()
        .iter()
        .filter_map(Value::as_object)
        .collect();
    let content = Local::read(tx, Kind::PostContent, group)?;
    let content_before = export_content(tx, group)?;
    let ours_unsent = content.pending.is_some()
        || content.version.as_ref().map(|v| &v.device) == state(tx, "device_id")?.as_ref();

    // Something here the other side doesn't have.
    let mut merged = here
        .keys()
        .any(|id| !theirs.iter().any(|t| text(t, "id") == *id));
    // A record that waited may be older than what is known by now.
    let old_news = local.version.as_ref().is_some_and(|v| inc.stamp < v);
    let (mut taken, mut changed, mut missing, mut too_late) = (false, false, false, false);
    for t in &theirs {
        let id = text(t, "id");
        let status = text(t, "status");
        let sent_content = t
            .get("content")
            .and_then(Value::as_object)
            .filter(|_| is_sent(status) || int(t, "platform_holds") == 1);
        let holds = |r: &Map<String, Value>| {
            int(r, "platform_holds") == 1 && text(r, "status") == "scheduled"
        };
        let knows = |r: &Map<String, Value>| int(r, "claim").max(int(r, "settled"));
        let Some(h) = here.get(id) else {
            let deleted = row(
                tx,
                "SELECT sent FROM sync_deleted_posts WHERE post_id = ?1",
                &[id],
            )?;
            match (deleted.map(|d| d["sent"] == json!(1)), sent_content) {
                // Deleted here, knowing it was out: for good.
                (Some(true), _) => taken = true,
                // Deleted here, but it had gone out: it stays.
                (Some(false), Some(c))
                    if content.pending.is_some()
                        && matches!(
                            presence(tx, Kind::Channel, text(c, "channel_id"))?,
                            Presence::Here
                        ) =>
                {
                    insert_post(tx, group, id, c)?;
                    set_sending(tx, id, t)?;
                    if let (true, Some(at)) = (holds(t), &content.pending) {
                        wish(tx, id, "delete", at, None)?;
                    }
                    queue(tx, Kind::PostContent, group)?;
                    (taken, changed) = (true, true);
                }
                // Not here yet, or a later edit elsewhere brings it back.
                _ => missing = true,
            }
            continue;
        };
        let rank = |r: &Map<String, Value>| {
            let status = text(r, "status");
            (
                // Out is out: someone trying again without knowing must not
                // send it twice.
                status == "published",
                r.get("round").and_then(Value::as_i64).unwrap_or(0),
                status_rank(status),
            )
        };
        let same = int(h, "platform_holds") == int(t, "platform_holds")
            && schema::POST_SENDING
                .iter()
                .all(|c| h.get(*c).unwrap_or(&Value::Null) == t.get(*c).unwrap_or(&Value::Null));
        // Which attempts are over is known to both from now on, whichever
        // state is taken.
        let settled = (int(h, "settled"), int(t, "settled"));
        if settled.1 > settled.0 {
            settle(tx, id, settled.1)?;
        }
        merged |= settled.0 > settled.1;
        // One of the two didn't know that the platform holds it.
        let unscheduled = |r: &Map<String, Value>| status_rank(text(r, "status")) <= 1;
        let unaware_there = holds(h) && unscheduled(t) && knows(t) < knows(h);
        let unaware_here = holds(t) && unscheduled(h) && knows(h) < knows(t);
        if unaware_there {
            if text(t, "status") == "draft" {
                wish(tx, id, "draft", inc.stamp, None)?;
            }
            // Later than what they did, or they wouldn't believe it.
            tx.execute(
                "UPDATE sync_rounds SET round = MAX(round, ?2) WHERE post_id = ?1",
                params![id, int(t, "round")],
            )?;
            (taken, merged) = (true, true);
            continue;
        }
        let take = match rank(t).cmp(&rank(h)) {
            _ if unaware_here => true,
            Ordering::Greater => true,
            Ordering::Less => false,
            Ordering::Equal => !same && local.stamp().is_none_or(|s| inc.stamp > s),
        };
        if take {
            let new = h.get("sent") != Some(&json!(1)) && (!holds(t) || unaware_here);
            if let Some(c) = sent_content.filter(|_| new) {
                let sql = format!("SELECT {} FROM posts WHERE id = ?1", content_cols());
                let now = row(tx, &sql, &[id])?.unwrap_or_default();
                if content_of(&now) != content_of(c) {
                    too_late |= ours_unsent;
                    if let (true, true, Some(at)) = (holds(t), ours_unsent, content.stamp()) {
                        wish(tx, id, "change", at, Some(&now))?;
                    }
                    update_post(tx, id, c)?;
                }
            }
            if unaware_here
                && text(h, "status") == "draft"
                && let Some(at) = local.stamp()
            {
                wish(tx, id, "draft", at, None)?;
            }
            set_sending(tx, id, t)?;
            // Someone may have heard of the round that was begun here.
            merged |= int(h, "round") > int(t, "round");
            changed = true;
        } else if rank(t) != rank(h) || !same {
            merged = true;
        }
        taken = true;
    }
    if too_late && let (Some(b), Some(at)) = (&content_before, content.stamp()) {
        keep_previous(tx, Kind::PostContent, group, at, inc.from, b)?;
    }
    if missing && ((!taken && here.is_empty()) || (again && !changed)) {
        wait(tx, inc)?;
        if here.is_empty() && local.pending.as_ref().is_some_and(|p| p < inc.stamp) {
            // Only that the posts are gone, which their content says.
            drop_pending(tx, inc.kind, inc.id)?;
        }
        return Ok(Applied::Waiting);
    }
    let wrote = if merged || (old_news && changed) {
        Wrote::Merged
    } else {
        Wrote::AsSent
    };
    finish(tx, inc, local, wrote)?;
    if missing {
        wait(tx, inc)?;
        return Ok(Applied::Waiting);
    }
    Ok(if too_late {
        Applied::KeptLocalAsPrevious
    } else {
        Applied::Taken
    })
}

fn set_sending(tx: &Connection, id: &str, t: &Map<String, Value>) -> Result<()> {
    let mut values: Vec<(&str, Sql)> = schema::POST_SENDING
        .iter()
        .map(|c| (*c, sql_of(t.get(*c))))
        .collect();
    values.push(("updated_at", Sql::Text(ts(Utc::now()))));
    let number = |c: &str| t.get(c).and_then(Value::as_i64).unwrap_or(0);
    // Held by the platform, which says so here too; and what is over is no
    // longer at the relay.
    let status = text(t, "status");
    if number("platform_holds") == 1 {
        values.push(("handed_off", Sql::Integer(1)));
        values.push(("send_from", Sql::Text("platform".into())));
    } else {
        tx.execute(
            "UPDATE posts SET handed_off = 0, send_from = CASE handed_off WHEN 1 \
               THEN 'this_computer' ELSE send_from END WHERE id = ?1 \
             AND (handed_off = 1 OR (handed_off = 2 AND ?2 <> 'scheduled'))",
            params![id, status],
        )?;
    }
    if number("platform_holds") == 1 || status != "scheduled" {
        values.push(("relay_state", Sql::Null));
        values.push(("relay_plan", Sql::Null));
    }
    let round = number("round");
    let before: i64 = tx
        .query_row(
            "SELECT round FROM sync_rounds WHERE post_id = ?1",
            params![id],
            |r| r.get(0),
        )
        .optional()?
        .unwrap_or(0);
    if round > before {
        values.extend([
            ("attempts", Sql::Integer(0)),
            ("retry_at", Sql::Null),
            ("late_ok", Sql::Integer(0)),
        ]);
        tx.execute(
            "INSERT INTO sync_rounds (post_id, round) VALUES (?1, ?2) \
             ON CONFLICT(post_id) DO UPDATE SET round = excluded.round",
            params![id, round],
        )?;
    }
    settle(tx, id, number("settled"))?;
    tx.execute(
        "UPDATE sync_rounds SET told_sent = 0, claim = ?2 WHERE post_id = ?1",
        params![id, number("claim")],
    )?;
    update(tx, "posts", &values, "id", id)
}

/// Claim `n` of a post is over, without the post being out.
pub(super) fn settle(tx: &Connection, id: &str, n: i64) -> Result<()> {
    tx.execute(
        "INSERT INTO sync_rounds (post_id, settled) VALUES (?1, ?2) \
         ON CONFLICT(post_id) DO UPDATE SET settled = MAX(settled, excluded.settled)",
        params![id, n],
    )?;
    Ok(())
}

/// The stamp of a post's text as it is here.
pub(super) fn content_stamp(conn: &Connection, group: &str) -> Result<Option<Stamp>> {
    Ok(Local::read(conn, Kind::PostContent, group)?
        .stamp()
        .cloned())
}

/// The stamp of a post's sending state as it is here.
pub(super) fn sending_stamp(conn: &Connection, group: &str) -> Result<Option<Stamp>> {
    Ok(Local::read(conn, Kind::PostSending, group)?
        .stamp()
        .cloned())
}

// ----------------------------------------------------------------- actions

fn write_action(tx: &Connection, id: &str, body: Option<&Value>) -> Result<Wrote> {
    let Some(body) = body else {
        // Nobody can undo what was done.
        let here = export_action(tx, id)?.is_some();
        return Ok(if here { Wrote::Merged } else { Wrote::AsSent });
    };
    if let Some((feed, item)) = id.strip_prefix("feed:").and_then(|r| r.split_once(':')) {
        match presence(tx, Kind::Feed, feed)? {
            Presence::Here => {}
            Presence::Gone => return Ok(Wrote::AsSent),
            Presence::Unknown => return Ok(Wrote::Waiting),
        }
        let mut values = vec![
            ("feed_id", Sql::Text(feed.into())),
            ("item_key", Sql::Text(item.into())),
        ];
        for c in ["link", "group_id", "seen_at"] {
            values.push((c, sql_of(body.get("item").and_then(|i| i.get(c)))));
        }
        insert(tx, "feed_items", &values)?;
        return Ok(Wrote::AsSent);
    }
    let mut out = Wrote::AsSent;
    if let Some((post, plug, channel)) = plug_key(id) {
        let channel = alias(tx, Kind::Channel, channel)?.unwrap_or_else(|| channel.into());
        let key = (post, plug, channel.as_str());
        let watch = watch_row(tx, key)?;
        let job = job_row(tx, key)?;
        out = finish_action(tx, "plug_watch", WATCH, watch, body.get("watch"), out)?;
        out = finish_action(tx, "plug_jobs", JOB, job, body.get("job"), out)?;
    } else if let Some(comment) = id.strip_prefix("reply:") {
        let here = reply_row(tx, comment)?;
        out = finish_action(tx, "reply_jobs", REPLY, here, body.get("reply"), out)?;
    }
    Ok(out)
}

/// Adds a finished action, or finishes the one here. Never reopens one.
fn finish_action(
    tx: &Connection,
    table: &str,
    cols: &[&'static str],
    here: Option<Map<String, Value>>,
    theirs: Option<&Value>,
    out: Wrote,
) -> Result<Wrote> {
    let rank = |r: &Map<String, Value>| action_rank(text(r, "state"));
    let theirs = theirs.and_then(Value::as_object).filter(|t| rank(t) >= 2);
    match (here, theirs) {
        (None, Some(t)) => {
            let values: Vec<_> = cols.iter().map(|c| (*c, sql_of(t.get(*c)))).collect();
            insert(tx, table, &values)?;
            Ok(out)
        }
        (Some(h), Some(t)) if rank(t) > rank(&h) => {
            let values: Vec<_> = cols
                .iter()
                .filter(|c| !matches!(**c, "id" | "created_at" | "rule_id"))
                .map(|c| (*c, sql_of(t.get(*c))))
                .collect();
            update(tx, table, &values, "id", text(&h, "id"))?;
            Ok(out)
        }
        (Some(h), t) if rank(&h) >= 2 && t.is_none_or(|t| rank(t) < rank(&h)) => Ok(Wrote::Merged),
        _ => Ok(out),
    }
}

// ------------------------------------------------------- previous versions

/// Kinds a person edits. Sign-ins above all are never kept: they would be
/// readable in the database.
fn keeps_previous(kind: Kind) -> bool {
    !matches!(
        kind,
        Kind::Secret
            | Kind::Channel
            | Kind::ShortLink
            | Kind::PostSending
            | Kind::PostTag
            | Kind::AutoAction
    )
}

fn keep_previous(
    tx: &Connection,
    kind: Kind,
    id: &str,
    stamp: &Stamp,
    device_name: &str,
    body: &Value,
) -> Result<()> {
    tx.execute(
        "INSERT INTO sync_previous (kind, id, stamp, device_name, body, kept_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            kind.as_str(),
            id,
            stamp.to_string(),
            device_name,
            body.to_string(),
            ts(Utc::now())
        ],
    )?;
    Ok(())
}

/// The replaced versions of a record, the last replaced first.
pub fn previous_versions(conn: &Connection, kind: Kind, id: &str) -> Result<Vec<Previous>> {
    let found = rows(
        conn,
        "SELECT seq, stamp, device_name, body FROM sync_previous \
         WHERE kind = ?1 AND id = ?2 ORDER BY seq DESC",
        &[kind.as_str(), id],
    )?;
    found
        .iter()
        .map(|r| {
            let ms = text(r, "stamp").parse::<Stamp>().map_or(0, |s| s.ms);
            Ok(Previous {
                seq: r["seq"].as_i64().unwrap_or_default(),
                changed_at: DateTime::from_timestamp_millis(ms).unwrap_or_default(),
                device_name: text(r, "device_name").into(),
                body: serde_json::from_str(text(r, "body"))?,
            })
        })
        .collect()
}

/// What a person recognises a version by: a post's text, else its name, its
/// words, or both.
fn words(conn: &Connection, kind: Kind, id: &str, body: &Value) -> Result<String> {
    let of = |v: &Value, key: &str| {
        let s = v[key].as_str().unwrap_or_default();
        match key {
            "content" => {
                let plain = dandipost_text::is_plain_text(s);
                let as_it_reads = dandipost_text::StripOptions {
                    plain,
                    ..Default::default()
                };
                dandipost_text::strip_html_validation(
                    dandipost_text::Editor::Normal,
                    s,
                    as_it_reads,
                )
                .trim()
                .to_string()
            }
            _ => s.trim().to_string(),
        }
    };
    let parts = match kind {
        Kind::PostContent => {
            let first = &body["rows"][0];
            [of(first, "content"), String::new()]
        }
        Kind::Series => {
            let post = of(body, "template");
            let post: Value = serde_json::from_str(&post).unwrap_or_default();
            [of(&post, "content"), String::new()]
        }
        Kind::ChannelOrg => {
            let now = row(conn, "SELECT name FROM channels WHERE id = ?1", &[id])?;
            let now = now.map(|r| text(&r, "name").to_string());
            let own = of(body, "custom_name");
            let name = Some(own).filter(|n| !n.is_empty()).or(now);
            [name.unwrap_or_default(), String::new()]
        }
        Kind::Media => [of(body, "name"), of(body, "alt")],
        Kind::Feed => [of(body, "title"), of(body, "url")],
        Kind::Webhook => [of(body, "name"), of(body, "url")],
        Kind::PlugRule => [of(body, "text"), String::new()],
        Kind::ReplyRule => [String::new(), of(body, "reply")],
        Kind::Setting => [id.to_string(), String::new()],
        _ => [of(body, "name"), of(body, "content")],
    };
    let parts: Vec<String> = parts.into_iter().filter(|p| !p.is_empty()).collect();
    Ok(parts.join(": "))
}

/// Every replaced version that is kept, the last replaced first.
pub fn kept_versions(conn: &Connection) -> Result<Vec<KeptVersion>> {
    let found = rows(
        conn,
        "SELECT seq, kind, id, stamp, device_name, body, kept_at FROM sync_previous \
         ORDER BY seq DESC",
        &[],
    )?;
    let mut out = Vec::new();
    for r in &found {
        // A kind of a newer Dandipost stays, unseen.
        let Some(kind) = Kind::parse(text(r, "kind")) else {
            continue;
        };
        let ms = text(r, "stamp").parse::<Stamp>().map_or(0, |s| s.ms);
        let body: Value = serde_json::from_str(text(r, "body"))?;
        out.push(KeptVersion {
            seq: r["seq"].as_i64().unwrap_or_default(),
            kind,
            id: text(r, "id").into(),
            changed_at: DateTime::from_timestamp_millis(ms).unwrap_or_default(),
            kept_at: text(r, "kept_at").parse().unwrap_or_default(),
            device_name: text(r, "device_name").into(),
            text: words(conn, kind, text(r, "id"), &body)?,
        });
    }
    Ok(out)
}

/// Deletes a replaced version for good.
pub fn discard_previous(conn: &Connection, seq: i64) -> Result<()> {
    match conn.execute("DELETE FROM sync_previous WHERE seq = ?1", params![seq])? {
        0 => Err(Error::NotFound("this version".into())),
        _ => Ok(()),
    }
}

/// The channels a version is for: without one of them there is nothing to
/// put back. Empty for what doesn't belong to a channel.
fn channels_needed<'a>(kind: Kind, id: &'a str, body: &'a Value) -> Vec<&'a str> {
    let of = |v: &'a Value| v.get("channel_id").and_then(Value::as_str);
    match kind {
        Kind::PostContent => list(body, "rows").iter().filter_map(of).collect(),
        Kind::Signature | Kind::PlugRule | Kind::ReplyRule => of(body).into_iter().collect(),
        Kind::ChannelOrg => vec![id],
        _ => Vec::new(),
    }
}

/// Puts a replaced version back, as a new edit made here. The version it
/// replaces takes its place, so this can be undone the same way.
pub fn restore_previous(conn: &Connection, seq: i64) -> Result<()> {
    let tx = db::write_tx(conn)?;
    let gone = || Error::NotFound("this version".into());
    let found = row(
        &tx,
        "SELECT kind, id, stamp, device_name, body FROM sync_previous WHERE seq = CAST(?1 AS INTEGER)",
        &[&seq.to_string()],
    )?
    .ok_or_else(gone)?;
    let kind = Kind::parse(text(&found, "kind")).ok_or_else(gone)?;
    let id = text(&found, "id");
    let mut body: Value = serde_json::from_str(text(&found, "body"))?;
    follow_aliases(&tx, &mut body)?;
    if let Some(rows) = body.get_mut("rows").and_then(Value::as_array_mut) {
        // Decided by what is out now, not then.
        for r in rows.iter_mut().filter_map(Value::as_object_mut) {
            r.insert("sent".into(), false.into());
            // The platform was told first (`sync_restore_previous`).
            r.insert("knows_claim".into(), i64::MAX.into());
        }
    }
    // Merging drops what a deleted channel leaves behind. Here that would
    // lose the version and call it put back.
    let mut needs = channels_needed(kind, id, &body).into_iter().peekable();
    if needs.peek().is_some() {
        let mut any = false;
        for channel in needs {
            any |= presence(&tx, Kind::Channel, channel)? == Presence::Here;
        }
        if !any {
            return Err(crate::messages::Msg::SyncVersionNeedsChannel.into());
        }
    }
    // No kind that is kept touches the secret store.
    let secrets = crate::secrets::MemorySecretStore::default();
    let now = export(&tx, &secrets, kind, id)?;
    let local = Local::read(&tx, kind, id)?;
    let stamp: Stamp = text(&found, "stamp").parse().map_err(|_| gone())?;
    let inc = Incoming {
        kind,
        id,
        stamp: &stamp,
        envelope: &Envelope {
            format: SYNC_FORMAT,
            seen: Seen::new(),
            body: None,
        },
        from: text(&found, "device_name"),
    };
    match write(&tx, &secrets, &inc, Some(&body))? {
        Wrote::Waiting => return Err(crate::messages::Msg::SyncVersionNeedsChannel.into()),
        // Nothing of it could be put back: it stays in the list.
        Wrote::Refused
            if plain(export(&tx, &secrets, kind, id)?.as_ref()) == plain(now.as_ref()) =>
        {
            return Err(crate::messages::Msg::AlreadyPublic.into());
        }
        _ => {}
    }
    if let (Some(now), Some(at)) = (&now, local.stamp()) {
        keep_previous(&tx, kind, id, at, inc.from, now)?;
    }
    tx.execute("DELETE FROM sync_previous WHERE seq = ?1", params![seq])?;
    tx.commit()?;
    Ok(())
}

/// Forgets replaced versions after 30 days, and records that waited as long
/// for something that never came.
pub fn forget_old_versions(conn: &Connection, now: DateTime<Utc>) -> Result<()> {
    let oldest = (now - Duration::days(KEEP_PREVIOUS_DAYS)).timestamp_millis();
    conn.execute(
        "DELETE FROM sync_waiting WHERE stamp < ?1",
        params![format!("{oldest:013}")],
    )?;
    conn.execute(
        "DELETE FROM sync_previous WHERE kept_at < ?1",
        params![ts(now - Duration::days(KEEP_PREVIOUS_DAYS))],
    )?;
    Ok(())
}
