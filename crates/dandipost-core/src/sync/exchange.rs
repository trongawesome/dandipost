//! Sending changes to the relay's store and getting the others'
//! (`docs/CONTRACT.md`, "Sync"). One exchange at a time for a workspace, in
//! this program and across programs (a lock, as for the relay).
//!
//! What the relay gets of a record: its kind, a keyed hash of its id, its
//! stamp, whether it is a deletion, and the sealed rest.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::atomic::{AtomicU32, Ordering};

use base64::Engine;
use base64::engine::general_purpose::STANDARD_NO_PAD as B64;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::claims;
use super::merge::{self, Applied, Envelope, Outgoing, Previous, SYNC_FORMAT};
use super::records::Kind;
use super::schema::{self, set_state, state};
use super::{SYNC_KEY_NAME, Stamp, SyncKey};
use crate::db::ts;
use crate::messages::Msg;
use crate::relay::client::RelayError;
use crate::{Dandipost, Error, Result};

/// Records in one push, and the characters of sealed records in it
/// (`SYNC_BATCH`, `SYNC_BATCH_CHARS` in `relay/worker.ts`).
const BATCH: usize = 200;
const BATCH_CHARS: usize = 1_000_000;
/// How often the other computers' changes are fetched.
pub(crate) const PULL_EVERY: std::time::Duration = std::time::Duration::from_secs(60);
/// How often changes made here are sent, at most.
pub(crate) const PUSH_EVERY: std::time::Duration = std::time::Duration::from_secs(10);
/// The lock's name.
const LOCK: &str = "sync";
/// Pushes and pulls of one exchange, while each finds something the other
/// has to settle.
const ROUNDS: usize = 5;

/// What a program keeps in memory.
pub(crate) struct State {
    /// [`SYNC_FORMAT`], or what a test says this Dandipost knows.
    format: AtomicU32,
}

impl Default for State {
    fn default() -> Self {
        Self {
            format: AtomicU32::new(SYNC_FORMAT),
        }
    }
}

/// A computer of the workspace.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Device {
    pub id: String,
    pub name: String,
    pub last_seen: DateTime<Utc>,
    #[serde(default)]
    pub this_computer: bool,
}

/// A record another computer's change replaced here (or could not change,
/// because its post is out): the other version is kept.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConflictNote {
    pub kind: Kind,
    pub id: String,
    pub device_name: String,
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PullReport {
    /// Changes taken from other computers.
    pub applied: usize,
    pub conflicts: Vec<ConflictNote>,
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncStatus {
    pub enabled: bool,
    pub device_name: String,
    pub devices: Vec<Device>,
    pub last_pull_at: Option<DateTime<Utc>>,
    /// Changes made here that the relay doesn't have yet.
    pub waiting: usize,
    /// The computer that sends what the relay can't, and does the automatic
    /// work; none while no computer runs Dandipost.
    pub sender: Option<String>,
    pub problem: Option<String>,
}

/// Why syncing (and sending) stopped until something changes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "why", rename_all = "snake_case")]
enum Stopped {
    /// Another computer has a newer Dandipost.
    Newer { format: u32 },
    /// Another computer removed this one.
    Removed,
}

/// What every request needs.
pub(super) struct Session {
    pub(super) sync_id: String,
    pub(super) device: String,
    pub(super) key: SyncKey,
    /// Keys from before computers were removed, while files in the bucket
    /// are still sealed with them.
    pub(super) old_keys: Vec<SyncKey>,
    /// Another word after each change of the key (`sync_state.keys`).
    pub(super) keys: Option<String>,
}

/// What is sealed for a record.
#[derive(Serialize, Deserialize)]
struct Sealed {
    id: String,
    envelope: Envelope,
}

/// A synced workspace's relay refuses the key only when it has a new one.
fn unanswered(e: RelayError) -> Error {
    if e.is_refusal() {
        return Msg::SyncKeysChanged.into();
    }
    Error::Invalid(e.to_string())
}

impl Session {
    /// A record's id as the relay sees it.
    fn blind(&self, kind: Kind, id: &str) -> String {
        self.key.blind(&format!("{}/{id}", kind.as_str()))
    }

    fn context(&self, kind: &str, blind: &str, stamp: &str) -> String {
        format!("{}/{kind}/{blind}/{stamp}", self.sync_id)
    }

    fn device_context(&self, device: &str) -> String {
        format!("{}/device/{device}", self.sync_id)
    }

    fn seal(&self, out: &Outgoing) -> Result<Value> {
        let (kind, blind) = (out.kind.as_str(), self.blind(out.kind, &out.id));
        let stamp = out.stamp.to_string();
        let plain = serde_json::to_vec(&json!({ "id": out.id, "envelope": out.envelope }))?;
        let blob = self.key.seal(&self.context(kind, &blind, &stamp), &plain);
        Ok(json!({
            "kind": kind,
            "id": blind,
            "stamp": stamp,
            "deleted": out.envelope.body.is_none(),
            "blob": B64.encode(blob),
        }))
    }

    fn open(&self, r: &Value) -> Result<(String, Envelope)> {
        let part = |k: &str| r[k].as_str().unwrap_or_default();
        let bad = || Error::from(Msg::SyncUnreadable);
        let blob = B64.decode(part("blob")).map_err(|_| bad())?;
        let context = self.context(part("kind"), part("id"), part("stamp"));
        let plain = self.key.open(&context, &blob).map_err(|_| bad())?;
        let s: Sealed = serde_json::from_slice(&plain).map_err(|_| bad())?;
        Ok((s.id, s.envelope))
    }
}

impl Dandipost {
    /// Whether this workspace is synced with other computers.
    pub fn sync_enabled(&self) -> Result<bool> {
        self.db(|c| Ok(state(c, "sync_id")?.is_some()))
    }

    /// What forgetting the relay means for the other computers that sync
    /// through it (`None`: there are none), for the CLI and the MCP server.
    pub async fn sync_uses_relay(&self) -> Result<Option<String>> {
        let devices = self.sync_status().await?.devices;
        let others: Vec<String> = devices
            .into_iter()
            .filter(|d| !d.this_computer)
            .map(|d| d.name)
            .collect();
        Ok((!others.is_empty()).then(|| {
            format!(
                "Your other computers sync through this relay too ({}). Forget it on one \
                 computer only and delete the workspace on the others: if two of them go on \
                 without the relay, both send every post.",
                others.join(", ")
            )
        }))
    }

    pub(super) fn sync_session(&self) -> Result<Option<Session>> {
        let (Some(sync_id), Some(device), keys) = self.db(|c| {
            Ok((
                state(c, "sync_id")?,
                state(c, "device_id")?,
                state(c, "keys")?,
            ))
        })?
        else {
            return Ok(None);
        };
        let missing = || Error::Invalid("this workspace's sync key is missing".into());
        let saved = self.inner.secrets.get(SYNC_KEY_NAME)?.unwrap_or_default();
        let key = saved.get("key").and_then(Value::as_str);
        let old_keys = saved.get("old").and_then(Value::as_array);
        Ok(Some(Session {
            sync_id,
            device,
            key: SyncKey::from_text(key.ok_or_else(missing)?)?,
            old_keys: old_keys
                .into_iter()
                .flatten()
                .map(|k| SyncKey::from_text(k.as_str().unwrap_or_default()))
                .collect::<Result<_>>()?,
            keys,
        }))
    }

    pub(super) fn sync_save_key(&self, key: &SyncKey, old: &[SyncKey]) -> Result<()> {
        let mut s = crate::providers::Secrets::new();
        s.insert("key".into(), json!(key.to_text()));
        if !old.is_empty() {
            let old: Vec<String> = old.iter().map(SyncKey::to_text).collect();
            s.insert("old".into(), json!(old));
        }
        self.inner.secrets.set(SYNC_KEY_NAME, &s)
    }

    /// Starts syncing this workspace as `sync_id`. `upload`: its contents
    /// are the others' starting point (turning sync on); otherwise it takes
    /// theirs (joining).
    #[doc(hidden)]
    pub async fn sync_attach(
        &self,
        sync_id: &str,
        key: &SyncKey,
        device_name: &str,
        upload: bool,
    ) -> Result<()> {
        self.sync_save_key(key, &[])?;
        self.db(|c| {
            schema::start_tracking(c)?;
            set_state(c, "device_name", device_name)?;
            set_state(c, "sync_id", sync_id)
        })?;
        if upload {
            self.sync_queue_everything().await?;
        }
        self.changed();
        Ok(())
    }

    /// Every secret that was ever synced, for deleting a workspace.
    pub(crate) fn sync_secret_names(&self) -> Result<Vec<String>> {
        self.db(|c| {
            let mut st = c.prepare("SELECT id FROM sync_versions WHERE kind = 'secret'")?;
            let v = st.query_map([], |r| r.get(0))?;
            Ok(v.collect::<rusqlite::Result<_>>()?)
        })
    }

    async fn sync_queue_everything(&self) -> Result<()> {
        let names = crate::workspace::secret_names(self, &self.data_dir()).await?;
        self.db(|c| merge::queue_everything(c, self.inner.secrets.as_ref(), &names))
    }

    /// The records' form this Dandipost knows (tests of two versions).
    #[doc(hidden)]
    pub fn sync_set_format(&self, format: u32) {
        self.inner.sync.format.store(format, Ordering::SeqCst);
    }

    fn sync_format(&self) -> u32 {
        self.inner.sync.format.load(Ordering::SeqCst)
    }

    /// What the person is told when syncing has stopped.
    pub(super) fn sync_stopped_why(&self) -> Result<Option<Msg>> {
        Ok(self.sync_stopped()?.map(|why| match why {
            Stopped::Newer { .. } => Msg::SyncNeedsNewerDandipost,
            Stopped::Removed => Msg::SyncRemoved,
        }))
    }

    /// Whether another computer removed this one.
    pub(super) fn sync_was_removed(&self) -> Result<bool> {
        Ok(self.sync_stopped()? == Some(Stopped::Removed))
    }

    /// Why syncing stopped, if it still has to.
    fn sync_stopped(&self) -> Result<Option<Stopped>> {
        let s = self.db(|c| state(c, "stopped"))?;
        let s = s.and_then(|s| serde_json::from_str::<Stopped>(&s).ok());
        Ok(match s {
            Some(Stopped::Newer { format }) if format <= self.sync_format() => None,
            other => other,
        })
    }

    fn sync_stop(&self, why: &Stopped) -> Result<()> {
        let why = serde_json::to_string(why)?;
        self.db(|c| set_state(c, "stopped", &why))?;
        self.changed();
        Ok(())
    }

    /// Whether this computer may send or do anything by itself: always
    /// without sync; not while syncing has stopped, because what it would
    /// send may be out of date.
    pub(crate) fn sync_allows_sending(&self) -> Result<bool> {
        Ok(!self.sync_enabled()? || self.sync_stopped()?.is_none())
    }

    pub(crate) async fn sync_locks(
        &self,
    ) -> (tokio::sync::OwnedMutexGuard<()>, Option<std::fs::File>) {
        let g = self.refresh_lock(LOCK).lock_owned().await;
        let f = self.refresh_file_lock(LOCK).await;
        (g, f)
    }

    /// A request for this workspace. The relay's refusal is an error,
    /// except that it doesn't know this computer, which `Ok(None)` says
    /// after dealing with it: ask again.
    pub(super) async fn sync_call(
        &self,
        s: &Session,
        path: &str,
        mut body: Value,
    ) -> Result<Option<Value>> {
        body["syncId"] = json!(s.sync_id);
        body["deviceId"] = json!(s.device);
        let mut v = self.relay_call(path, &body).await;
        if v.as_ref().is_err_and(RelayError::is_refusal) && self.relay_adopt_next_key().await? {
            v = self.relay_call(path, &body).await;
        }
        let v = v.map_err(unanswered)?;
        match v["refused"].as_str() {
            None => Ok(Some(v)),
            Some("unknown_device") => {
                self.sync_introduce(s, v["store"].as_str()).await?;
                Ok(None)
            }
            Some(other) => Err(Msg::SyncRefused {
                detail: other.to_string().into(),
            }
            .into()),
        }
    }

    /// The relay doesn't know this computer. The first time it is told; in
    /// a store that knew it before, another computer removed it; and a new
    /// store (the relay was set up again) gets everything again.
    async fn sync_introduce(&self, s: &Session, store: Option<&str>) -> Result<()> {
        let known = self.db(|c| state(c, "store"))?;
        if known.is_some() && known.as_deref() == store {
            return self.sync_stop(&Stopped::Removed);
        }
        let name = self
            .db(|c| state(c, "device_name"))?
            .unwrap_or_else(|| "Dandipost".into());
        let sealed = s.key.seal(&s.device_context(&s.device), name.as_bytes());
        let body = json!({
            "syncId": s.sync_id,
            "deviceId": s.device,
            "name": B64.encode(sealed),
        });
        let v = self
            .relay_call("/v1/devices/register", &body)
            .await
            .map_err(unanswered)?;
        let Some(store) = v["store"].as_str() else {
            let detail = v["refused"].as_str().unwrap_or("no reason given");
            return Err(Msg::SyncRefused {
                detail: detail.to_string().into(),
            }
            .into());
        };
        if known.is_some() {
            self.db(claims::forget_relays_claims)?;
            self.sync_queue_everything().await?;
        }
        self.db(|c| {
            set_state(c, "position", "0")?;
            if known.is_some() {
                // A full download deletes what isn't there, and this store
                // is only being filled.
                set_state(c, "resync", "0")?;
            }
            set_state(c, "store", store)
        })?;
        self.sync_save_devices(s, &v["devices"])
    }

    fn sync_save_devices(&self, s: &Session, list: &Value) -> Result<()> {
        let mut names = self.sync_device_names()?;
        let mut devices = Vec::new();
        for d in list.as_array().into_iter().flatten() {
            let id = d["deviceId"].as_str().unwrap_or_default().to_string();
            let name = B64
                .decode(d["name"].as_str().unwrap_or_default())
                .ok()
                .and_then(|b| s.key.open(&s.device_context(&id), &b).ok())
                .and_then(|b| String::from_utf8(b).ok())
                .unwrap_or_else(|| "?".into());
            names.insert(id.clone(), name.clone());
            devices.push(Device {
                this_computer: id == s.device,
                id,
                name,
                last_seen: d["lastSeen"]
                    .as_str()
                    .and_then(|t| t.parse().ok())
                    .unwrap_or_default(),
            });
        }
        let (names, devices) = (
            serde_json::to_string(&names)?,
            serde_json::to_string(&devices)?,
        );
        self.db(|c| {
            set_state(c, "device_names", &names)?;
            set_state(c, "devices", &devices)
        })
    }

    /// Every computer there ever was, by id: a change can come from one
    /// that has been removed since.
    pub(super) fn sync_device_names(&self) -> Result<BTreeMap<String, String>> {
        Ok(self
            .db(|c| state(c, "device_names"))?
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default())
    }

    /// The workspace's computers, as the relay last listed them.
    pub(crate) fn sync_devices(&self) -> Result<Vec<Device>> {
        Ok(self
            .db(|c| state(c, "devices"))?
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default())
    }

    // -------------------------------------------------------------- pushing

    /// Sends the changes made here. Returns how many the relay took.
    pub async fn sync_push(&self) -> Result<usize> {
        let _one = self.sync_locks().await;
        Ok(self.sync_push_locked().await?.0)
    }

    /// How many were taken, and whether another computer's later version
    /// was in the way of any.
    async fn sync_push_locked(&self) -> Result<(usize, bool)> {
        let Some(s) = self.sync_session()? else {
            return Ok((0, false));
        };
        let mut pushed = 0;
        // Too large for the relay: left waiting, and said so.
        let mut large: BTreeSet<(Kind, String)> = BTreeSet::new();
        loop {
            if self.sync_stopped()?.is_some() {
                return Ok((pushed, false));
            }
            let mut batch: HashMap<(String, String), Outgoing> = HashMap::new();
            let mut records = Vec::new();
            let mut chars = 0;
            // Their files aren't in the bucket yet.
            let held = self.sync_held_media()?;
            let skip = large.len() + held.len();
            for mut out in
                self.db(|c| merge::outgoing(c, self.inner.secrets.as_ref(), BATCH + skip))?
            {
                if records.len() == BATCH
                    || (out.kind == Kind::Media && held.contains(&out.id))
                    || large.contains(&(out.kind, out.id.clone()))
                {
                    continue;
                }
                out.envelope.format = self.sync_format();
                let r = s.seal(&out)?;
                let size = r["blob"].as_str().map_or(0, str::len);
                if size > BATCH_CHARS {
                    large.insert((out.kind, out.id));
                    continue;
                }
                if chars + size > BATCH_CHARS {
                    break;
                }
                chars += size;
                let key = (out.kind.as_str().to_string(), s.blind(out.kind, &out.id));
                batch.insert(key, out);
                records.push(r);
            }
            let note = (!large.is_empty()).then_some(Msg::SyncTooLarge { count: large.len() });
            self.db(|c| {
                set_state(
                    c,
                    "too_large",
                    &note.map(|n| n.to_string()).unwrap_or_default(),
                )
            })?;
            if records.is_empty() {
                return Ok((pushed, false));
            }
            let body = json!({ "records": records });
            let Some(v) = self.sync_call(&s, "/v1/sync/push", body).await? else {
                continue;
            };
            let accepted = v["accepted"].as_array().cloned().unwrap_or_default();
            self.db(|c| {
                for a in &accepted {
                    let part = |k: &str| a[k].as_str().unwrap_or_default().to_string();
                    if let Some(out) = batch.get(&(part("kind"), part("id"))) {
                        merge::mark_pushed(c, out.kind, &out.id, &out.stamp)?;
                    }
                }
                Ok(())
            })?;
            pushed += accepted.len();
            self.changed();
            let stale = v["stale"].as_array().is_some_and(|s| !s.is_empty());
            if stale || accepted.is_empty() {
                return Ok((pushed, stale));
            }
        }
    }

    // -------------------------------------------------------------- pulling

    /// Takes the other computers' changes.
    pub async fn sync_pull(&self) -> Result<PullReport> {
        let _one = self.sync_locks().await;
        self.sync_pull_locked(false).await
    }

    /// A pull that also asks to be the sender, or to stay it.
    pub(super) async fn sync_pull_as_sender(&self) -> Result<PullReport> {
        let _one = self.sync_locks().await;
        self.sync_pull_locked(true).await
    }

    pub(super) async fn sync_pull_locked(&self, sender: bool) -> Result<PullReport> {
        let mut report = PullReport::default();
        let Some(s) = self.sync_session()? else {
            return Ok(report);
        };
        let (position, full) = self.db(|c| Ok((state(c, "position")?, state(c, "resync")?)))?;
        let mut after: u64 = position.and_then(|p| p.parse().ok()).unwrap_or(0);
        // A full download: everything the relay has, from the start.
        let mut full = full.as_deref() == Some("1");
        let mut there = BTreeSet::new();
        if full {
            after = 0;
        }
        loop {
            if self.sync_stopped()?.is_some() {
                return Ok(report);
            }
            let body = json!({ "after": after, "full": full, "sender": sender });
            let Some(v) = self.sync_call(&s, "/v1/sync/pull", body).await? else {
                (after, full) = (0, false);
                continue;
            };
            self.sync_save_devices(&s, &v["devices"])?;
            if v["resync"] == true {
                self.db(|c| set_state(c, "resync", "1"))?;
                (after, full) = (0, true);
                there.clear();
                continue;
            }
            let names = self.sync_device_names()?;
            for r in v["records"].as_array().into_iter().flatten() {
                if r["kind"] == "claim" {
                    self.db(|c| s.open_claim(c, r))?;
                    continue;
                }
                let kind = Kind::parse(r["kind"].as_str().unwrap_or_default());
                let (id, mut envelope) = s.open(r)?;
                let known = self.sync_format();
                let Some(kind) = kind.filter(|_| envelope.format <= known) else {
                    // The position stays: once updated, it goes on here.
                    self.sync_stop(&Stopped::Newer {
                        format: envelope.format.max(known + 1),
                    })?;
                    return Ok(report);
                };
                envelope.format = envelope.format.min(SYNC_FORMAT);
                let stamp: Stamp = r["stamp"]
                    .as_str()
                    .unwrap_or_default()
                    .parse()
                    .map_err(|_| Error::from(Msg::SyncUnreadable))?;
                let from = r["from"].as_str().unwrap_or_default();
                let from = names.get(from).map_or("?", String::as_str);
                // A deleted picture's file goes too, as where it was deleted.
                let file = match (kind, &envelope.body) {
                    (Kind::Media, None) => self.get_media(&id).await.ok().map(|m| m.path),
                    _ => None,
                };
                let out = self.db(|c| {
                    let secrets = self.inner.secrets.as_ref();
                    merge::apply(c, secrets, kind, &id, &envelope, &stamp, from)
                })?;
                if let Some(file) = file
                    && self.get_media(&id).await.is_err()
                    && std::path::Path::new(&file).starts_with(&self.inner.media_dir)
                {
                    let _ = std::fs::remove_file(file);
                }
                report.add(kind, &id, from, out);
                there.insert((kind, id));
            }
            after = v["next"].as_u64().unwrap_or(after);
            if !full {
                self.db(|c| set_state(c, "position", &after.to_string()))?;
            }
            if v["more"] != true {
                // In step from now on: not before the last page.
                self.sync_save_sender(&v, sender)?;
                break;
            }
        }
        let shown = self.db(|c| merge::applying(c, claims::show_held))?;
        self.db(|c| {
            let secrets = self.inner.secrets.as_ref();
            report.applied += merge::retry_waiting(c, secrets)?;
            if full {
                for (kind, id, out) in merge::delete_missing(c, secrets, &there)? {
                    report.add(kind, &id, "", out);
                }
                set_state(c, "position", &after.to_string())?;
                set_state(c, "resync", "0")?;
            }
            merge::forget_old_versions(c, self.now())?;
            set_state(c, "last_pull", &ts(self.now()))
        })?;
        if shown > 0 || report.applied > 0 || !report.conflicts.is_empty() {
            self.changed();
            self.inner.notify.notify_one();
        }
        Ok(report)
    }

    // ------------------------------------------------------------- together

    /// One exchange: takes the others' changes and sends this computer's,
    /// until neither has anything for the other. A failure is also kept for
    /// [`Self::sync_status`].
    pub async fn sync_now(&self) -> Result<PullReport> {
        self.sync_noting(self.sync_exchange()).await
    }

    async fn sync_noting(
        &self,
        exchange: impl Future<Output = Result<PullReport>>,
    ) -> Result<PullReport> {
        let out = exchange.await;
        let problem = out.as_ref().err().map(ToString::to_string);
        self.db(|c| {
            if state(c, "sync_id")?.is_some() {
                set_state(c, "problem", &problem.unwrap_or_default())?;
            }
            Ok(())
        })?;
        out
    }

    /// Records first, then files, then the records that waited for theirs.
    pub(super) async fn sync_exchange(&self) -> Result<PullReport> {
        let mut report = self.sync_records_alone(false).await?;
        if self.sync_files().await? > 0 {
            let r = self.sync_records_alone(false).await?;
            report.applied += r.applied;
            report.conflicts.extend(r.conflicts);
        }
        Ok(report)
    }

    pub(super) async fn sync_records(&self, sender: bool) -> Result<PullReport> {
        let mut report = PullReport::default();
        for _ in 0..ROUNDS {
            let r = self.sync_pull_locked(sender).await?;
            report.applied += r.applied;
            report.conflicts.extend(r.conflicts);
            // Pushed over an older version, or merged into a new one: the
            // next pull settles it.
            let (_, stale) = self.sync_push_locked().await?;
            if !stale {
                break;
            }
        }
        Ok(report)
    }

    /// Syncs while the scheduler runs. Files have a loop of their own: a
    /// video going up holds nothing else back.
    pub(crate) async fn run_sync(&self) {
        tokio::join!(self.run_sync_records(), self.run_sync_files());
    }

    /// Takes changes at the start and every minute, sends them every 10
    /// seconds, and at once when a post is going out or is done.
    async fn run_sync_records(&self) {
        let mut pulled: Option<std::time::Instant> = None;
        loop {
            if self.sync_enabled().unwrap_or(false) {
                let due = pulled.is_none_or(|t| t.elapsed() >= PULL_EVERY);
                if due || self.sync_sendable().unwrap_or(0) > 0 {
                    if due {
                        pulled = Some(std::time::Instant::now());
                    }
                    if let Err(e) = self.sync_turn().await {
                        tracing::info!("sync: {e}");
                    }
                }
            }
            tokio::select! {
                () = tokio::time::sleep(PUSH_EVERY) => {}
                () = self.inner.sync_soon.notified() => {}
            }
        }
    }

    /// One turn of the loop: records, and the sender role.
    #[doc(hidden)]
    pub async fn sync_turn(&self) -> Result<PullReport> {
        self.sync_noting(self.sync_records_alone(true)).await
    }

    async fn sync_records_alone(&self, sender: bool) -> Result<PullReport> {
        let _one = self.sync_locks().await;
        let report = self.sync_records(sender).await?;
        self.tell_renewed().await?;
        Ok(report)
    }

    async fn run_sync_files(&self) {
        loop {
            let mut wait = PUSH_EVERY;
            if self.sync_enabled().unwrap_or(false) {
                if let Err(e) = self.sync_files().await {
                    tracing::info!("sync: files: {e}");
                }
                if self.sync_files_problem().ok().flatten().is_some() {
                    wait = PULL_EVERY;
                }
            }
            tokio::time::sleep(wait).await;
        }
    }

    /// Changes that can go now: not the ones waiting for their file.
    fn sync_sendable(&self) -> Result<usize> {
        Ok(self
            .sync_waiting()?
            .saturating_sub(self.sync_held_media()?.len()))
    }

    pub(super) fn sync_waiting(&self) -> Result<usize> {
        self.db(|c| {
            Ok(c.query_row("SELECT COUNT(*) FROM sync_outbox", [], |r| {
                r.get::<_, i64>(0)
            })? as usize)
        })
    }

    pub async fn sync_status(&self) -> Result<SyncStatus> {
        if !self.sync_enabled()? {
            return Ok(SyncStatus::default());
        }
        let get = |key: &str| self.db(|c| Ok(state(c, key)?.filter(|s| !s.is_empty())));
        let names = self.sync_device_names()?;
        let problem = match self.sync_stopped_why()? {
            Some(why) => Some(why.to_string()),
            None => get("problem")?
                .or(self.sync_files_problem()?)
                .or(get("too_large")?),
        };
        Ok(SyncStatus {
            enabled: true,
            device_name: get("device_name")?.unwrap_or_default(),
            devices: self.sync_devices()?,
            sender: get("sender")?.and_then(|id| names.get(&id).cloned()),
            last_pull_at: get("last_pull")?.and_then(|t| t.parse().ok()),
            waiting: self.sync_waiting()?,
            problem,
        })
    }

    /// The relay forgets a computer: it can't push or pull any more.
    #[doc(hidden)]
    pub async fn sync_forget_device(&self, device_id: &str) -> Result<()> {
        let Some(s) = self.sync_session()? else {
            return Ok(());
        };
        let body = json!({ "syncId": s.sync_id, "deviceId": device_id });
        let v = self
            .relay_call("/v1/devices/forget", &body)
            .await
            .map_err(unanswered)?;
        self.sync_save_devices(&s, &v["devices"])
    }

    /// The versions of a record that other computers' changes replaced, the
    /// last replaced first. Kept 30 days.
    pub async fn sync_previous_versions(&self, kind: Kind, id: &str) -> Result<Vec<Previous>> {
        self.db(|c| merge::previous_versions(c, kind, id))
    }

    /// Every version another computer's change replaced, the last first.
    pub async fn sync_kept_versions(&self) -> Result<Vec<merge::KeptVersion>> {
        self.db(merge::kept_versions)
    }

    /// Deletes a replaced version: the one that counts is right.
    pub async fn sync_discard_previous(&self, seq: i64) -> Result<()> {
        self.db(|c| merge::discard_previous(c, seq))?;
        self.changed();
        Ok(())
    }
}

impl PullReport {
    fn add(&mut self, kind: Kind, id: &str, from: &str, out: Applied) {
        match out {
            Applied::Taken => self.applied += 1,
            Applied::KeptLocalAsPrevious | Applied::RefusedSentPost => {
                self.applied += 1;
                self.conflicts.push(ConflictNote {
                    kind,
                    id: id.into(),
                    device_name: from.into(),
                });
            }
            Applied::Stale | Applied::Waiting | Applied::NewerFormat => {}
        }
    }
}
