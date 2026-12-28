//! Who sends (`docs/CONTRACT.md`, "Sync"). A post goes out only from whoever
//! has its claim at the relay: the relay itself, for a plan it was handed,
//! or a computer, which claims right before it asks the platform.
//!
//! Every claim has a number. A post can be claimed again only by a computer
//! that knows the last claim is over without the post being out
//! (`sync_rounds.settled`), which travels with the post's sending state. So
//! an edit, a retry or a clock never makes room for a second send; news of
//! the first one does.
//!
//! One computer is the sender: it sends what the relay can't, and does the
//! automatic work. The role only spares the others the work; the claim is
//! what keeps a post from going out twice.

use std::collections::HashMap;

use base64::Engine;
use base64::engine::general_purpose::STANDARD_NO_PAD as B64;
use chrono::{DateTime, Duration, Utc};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};

use super::exchange::Session;
use super::merge;
use super::records::Kind;
use super::schema::{self, set_state, state};
use crate::automation::WebhookEvent;
use crate::db::{self, ts};
use crate::messages::Msg;
use crate::scheduler::{fail_rest_of_thread, needs_review_message};
use crate::{Dandipost, Error, Result};

/// What the relay said is taken as true this long: a computer that sends
/// asks again after it (a pull, which also brings the others' changes).
const FRESH_SECONDS: i64 = 90;
/// A computer that was preparing a post and hasn't claimed it by then isn't
/// going to.
const NEVER_BEGAN_MINUTES: i64 = 3;
/// A computer that claimed a post and wasn't seen for this long: the person
/// has to look whether it went out.
const GONE_MINUTES: i64 = 10;
/// Asked for within this time before it was due: by a person, for now.
const ASKED_NOW_SECONDS: i64 = 60;

/// `posts` rows (as `p`) someone else has claimed, as far as is known here.
pub(crate) const CLAIMED_ELSEWHERE: &str = "EXISTS (SELECT 1 FROM sync_claims k \
     LEFT JOIN sync_rounds r ON r.post_id = k.post_id \
     WHERE k.post_id = p.id AND k.released = 0 AND k.n > COALESCE(r.settled, 0) \
       AND k.holder IS NOT (SELECT value FROM sync_state WHERE key = 'device_id'))";

/// `posts` rows (as `p`) another computer is sending, as far as is known
/// here: it said so, or it has the claim and hasn't said anything yet.
fn sent_by_another() -> String {
    format!(
        "((p.status = 'publishing' AND p.claim_owner IS NULL AND p.pending_data IS NULL) \
          OR (p.status = 'scheduled' AND p.handed_off = 0 AND p.claim_owner IS NULL \
              AND {CLAIMED_ELSEWHERE} \
              AND (SELECT holder FROM sync_claims WHERE post_id = p.id) <> 'relay'))"
    )
}

/// A claim as the relay tells it.
struct Claim {
    n: i64,
    holder: String,
    plan: Option<String>,
    released: bool,
}

impl Claim {
    fn read(v: &Value) -> Option<Self> {
        Some(Self {
            n: v["n"].as_i64()?,
            holder: v["holder"].as_str()?.to_string(),
            plan: v["plan"].as_str().map(Into::into),
            released: v["released"] == true,
        })
    }
}

/// A later claim replaces an earlier one; one given back stays so.
fn save_claim(c: &Connection, id: &str, claim: &Claim, version: Option<&str>) -> Result<()> {
    c.execute(
        "INSERT INTO sync_claims (post_id, n, holder, plan, version, released) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6) ON CONFLICT(post_id) DO UPDATE SET \
           released = CASE WHEN n = excluded.n THEN MAX(released, excluded.released) \
             ELSE excluded.released END, \
           version = COALESCE(excluded.version, CASE WHEN n = excluded.n THEN version END), \
           n = excluded.n, holder = excluded.holder, plan = excluded.plan \
         WHERE excluded.n >= sync_claims.n",
        params![
            id,
            claim.n,
            claim.holder,
            claim.plan,
            version,
            claim.released
        ],
    )?;
    Ok(())
}

/// The relay gave a plan back: its posts are free.
pub(crate) fn plan_released(c: &Connection, plan: &str) -> Result<()> {
    c.execute(
        "UPDATE sync_claims SET released = 1 WHERE plan = ?1",
        params![plan],
    )?;
    Ok(())
}

/// The relay reported how a plan ended for a post. `over`: it is not out,
/// and may be sent from elsewhere.
pub(crate) fn plan_ended(c: &Connection, id: &str, plan: &str, over: bool) -> Result<()> {
    let n: Option<i64> = c
        .query_row(
            "SELECT n FROM sync_claims WHERE post_id = ?1 AND plan = ?2",
            params![id, plan],
            |r| r.get(0),
        )
        .optional()?;
    let Some(n) = n else { return Ok(()) };
    if over {
        merge::settle(c, id, n)?;
        let group: String = c.query_row("SELECT group_id FROM posts WHERE id = ?1", [id], |r| {
            r.get(0)
        })?;
        return schema::queue(c, Kind::PostSending, &group);
    }
    under(c, id, n)
}

/// The post's state from now on is about claim `n`.
fn under(c: &Connection, id: &str, n: i64) -> Result<()> {
    c.execute(
        "INSERT INTO sync_rounds (post_id, claim) VALUES (?1, ?2) \
         ON CONFLICT(post_id) DO UPDATE SET claim = excluded.claim, asked = NULL",
        params![id, n],
    )?;
    Ok(())
}

/// Whether the relay still has `plan`, as far as the claims say (a plan the
/// relay doesn't list may have been taken back or acknowledged elsewhere).
pub(crate) fn plan_claimed(c: &Connection, plan: &str) -> Result<bool> {
    Ok(c.query_row(
        "SELECT EXISTS (SELECT 1 FROM sync_claims WHERE plan = ?1 AND released = 0)",
        [plan],
        |r| r.get(0),
    )?)
}

/// Posts show as at the relay on every computer, whichever handed them over.
pub(super) fn show_held(tx: &Connection) -> Result<usize> {
    // Given back, over, or held under another plan by now.
    let back = tx.execute(
        "UPDATE posts AS p SET handed_off = 0, relay_state = NULL, relay_plan = NULL, \
           relay_handed_at = NULL, send_from = 'this_computer' \
         WHERE handed_off = 2 AND relay_state = 'held' AND EXISTS (SELECT 1 FROM sync_claims k \
           LEFT JOIN sync_rounds r ON r.post_id = k.post_id WHERE k.post_id = p.id \
           AND (k.released = 1 OR k.n <= COALESCE(r.settled, 0) OR k.plan IS NOT p.relay_plan))",
        [],
    )?;
    let held = tx.execute(
        "UPDATE posts AS p SET handed_off = 2, relay_state = 'held', send_from = 'relay', \
           relay_note = NULL, relay_plan = (SELECT plan FROM sync_claims WHERE post_id = p.id) \
         WHERE status = 'scheduled' AND handed_off = 0 AND claim_owner IS NULL \
           AND EXISTS (SELECT 1 FROM sync_claims k \
           LEFT JOIN sync_rounds r ON r.post_id = k.post_id WHERE k.post_id = p.id \
           AND k.holder = 'relay' AND k.released = 0 AND k.n > COALESCE(r.settled, 0))",
        [],
    )?;
    Ok(back + held)
}

/// Whether this computer knows what `plan` is about.
pub(crate) fn plan_heard_of(c: &Connection, plan: &str) -> Result<bool> {
    Ok(c.query_row(
        "SELECT EXISTS (SELECT 1 FROM sync_claims WHERE plan = ?1)",
        [plan],
        |r| r.get(0),
    )?)
}

/// The relay was set up again: what it held is gone. The computers' claims
/// stay, because they are about posts that may be out.
pub(super) fn forget_relays_claims(c: &Connection) -> Result<()> {
    c.execute("DELETE FROM sync_claims WHERE holder = 'relay'", [])?;
    Ok(())
}

impl Session {
    fn blind_post(&self, id: &str) -> String {
        self.key.blind(&format!("claim/{id}"))
    }

    fn claim_context(&self, blind: &str) -> String {
        format!("{}/claim/{blind}", self.sync_id)
    }

    /// The post a claim in a pull is about, and the version of its text.
    pub(super) fn open_claim(&self, c: &Connection, r: &Value) -> Result<()> {
        let bad = || Error::from(Msg::SyncUnreadable);
        let claim = Claim::read(&r["claim"]).ok_or_else(bad)?;
        let blob = B64
            .decode(r["blob"].as_str().unwrap_or_default())
            .map_err(|_| bad())?;
        let context = self.claim_context(r["id"].as_str().unwrap_or_default());
        let plain = self.key.open_name(&context, &blob).map_err(|_| bad())?;
        let v: Value = serde_json::from_slice(&plain)?;
        let id = v["id"].as_str().ok_or_else(bad)?;
        save_claim(c, id, &claim, v["version"].as_str())
    }

    /// The posts of a claim request, and their ids by the names the relay
    /// knows them by.
    fn claim_posts(&self, c: &Connection, ids: &[String]) -> Result<(Value, Named)> {
        let (mut posts, mut named) = (Vec::new(), Named::new());
        for id in ids {
            let (group, settled): (String, i64) = c.query_row(
                "SELECT group_id, COALESCE((SELECT settled FROM sync_rounds \
                   WHERE post_id = posts.id), 0) FROM posts WHERE id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            let version = merge::content_stamp(c, &group)?.map(|s| s.to_string());
            let blind = self.blind_post(id);
            let plain = serde_json::to_vec(&json!({ "id": id, "version": version }))?;
            let blob = B64.encode(self.key.seal_name(&self.claim_context(&blind), &plain));
            posts.push(json!({ "id": blind, "settled": settled, "blob": blob }));
            named.insert(blind, (id.clone(), version));
        }
        Ok((json!(posts), named))
    }
}

/// Post id and text version, by the relay's name for the post.
type Named = HashMap<String, (String, Option<String>)>;

/// A hand-over's claims, from the request to the answer.
pub(crate) struct Claims {
    named: Named,
}

fn save_others(c: &Connection, named: &Named, claims: &Value) -> Result<()> {
    for (blind, v) in claims.as_object().into_iter().flatten() {
        if let (Some((id, _)), Some(claim)) = (named.get(blind), Claim::read(v)) {
            save_claim(c, id, &claim, None)?;
        }
    }
    Ok(())
}

impl Dandipost {
    /// Claims a post for this computer, right before it is sent. `false`:
    /// someone else has it (who, is remembered). An error: the relay didn't
    /// say; the same attempt may ask again.
    pub(crate) async fn sync_claim(&self, id: &str) -> Result<bool> {
        let Some(s) = self.sync_session()? else {
            return Ok(true);
        };
        // Named before asking: when the answer is lost, the claim that was
        // given is recognized by the name.
        let ids = [id.to_string()];
        let (posts, named, token) = self.db(|c| {
            c.execute(
                "INSERT INTO sync_rounds (post_id, asked) VALUES (?1, ?2) \
                 ON CONFLICT(post_id) DO UPDATE SET asked = COALESCE(asked, excluded.asked)",
                params![id, uuid::Uuid::new_v4().to_string()],
            )?;
            let token: String = c.query_row(
                "SELECT asked FROM sync_rounds WHERE post_id = ?1",
                [id],
                |r| r.get(0),
            )?;
            let (posts, named) = s.claim_posts(c, &ids)?;
            Ok((posts, named, token))
        })?;
        let body = json!({ "token": token, "posts": posts });
        let Some(v) = self.sync_call(&s, "/v1/claims/take", body).await? else {
            return Err(Msg::SyncUnreadable.into());
        };
        self.db(|c| {
            let tx = db::write_tx(c)?;
            let ok = v["result"] == "ok";
            if ok {
                let n = v["numbers"][s.blind_post(id)].as_i64().unwrap_or_default();
                let claim = Claim {
                    n,
                    holder: s.device.clone(),
                    plan: None,
                    released: false,
                };
                save_claim(&tx, id, &claim, None)?;
                under(&tx, id, n)?;
            } else {
                save_others(&tx, &named, &v["claims"])?;
                tx.execute(
                    "UPDATE sync_rounds SET asked = NULL WHERE post_id = ?1",
                    [id],
                )?;
            }
            tx.commit()?;
            Ok(ok)
        })
    }

    /// Adds the claims of a thread to a hold. `None` without sync.
    pub(crate) fn sync_claims_for_hold(
        &self,
        thread: &[String],
        body: &mut Value,
    ) -> Result<Option<Claims>> {
        let Some(s) = self.sync_session()? else {
            return Ok(None);
        };
        let (posts, named) = self.db(|c| s.claim_posts(c, thread))?;
        body["syncId"] = json!(s.sync_id);
        body["deviceId"] = json!(s.device);
        body["posts"] = posts;
        Ok(Some(Claims { named }))
    }

    /// Remembers what the relay answered to a hold: the claims it has now,
    /// or who had them.
    pub(crate) fn sync_save_hold(
        &self,
        c: &Connection,
        claims: &Claims,
        plan: &str,
        answer: &Value,
    ) -> Result<()> {
        for (blind, n) in answer["numbers"].as_object().into_iter().flatten() {
            if let (Some((id, version)), Some(n)) = (claims.named.get(blind), n.as_i64()) {
                let claim = Claim {
                    n,
                    holder: "relay".into(),
                    plan: Some(plan.into()),
                    released: false,
                };
                save_claim(c, id, &claim, version.as_deref())?;
            }
        }
        save_others(c, &claims.named, &answer["claims"])
    }

    /// Whether this computer is the sender, in step with the others; `None`
    /// when the relay can't be asked. Without sync there is no other.
    pub(crate) async fn sync_ready(&self) -> Result<Option<bool>> {
        if !self.sync_enabled()? {
            return Ok(Some(true));
        }
        if let Some(mine) = self.sync_sender_known()? {
            return Ok(Some(mine));
        }
        if let Err(e) = self.sync_pull_as_sender().await {
            tracing::info!("sync: nothing is sent while the relay can't be asked: {e}");
            return Ok(None);
        }
        self.sync_sender_known()
    }

    /// As [`Self::sync_ready`], from what the relay said lately.
    pub(crate) fn sync_sender_known(&self) -> Result<Option<bool>> {
        if !self.sync_allows_sending()? {
            return Ok(None);
        }
        let (at, sender, me) = self.db(|c| {
            Ok((
                state(c, "sender_asked")?,
                state(c, "sender")?,
                state(c, "device_id")?,
            ))
        })?;
        let fresh = at
            .and_then(|t| t.parse::<DateTime<Utc>>().ok())
            .is_some_and(|t| (self.now() - t).num_seconds().abs() <= FRESH_SECONDS);
        Ok(fresh.then(|| sender.is_some() && sender == me))
    }

    /// [`Self::sync_ready`] without asking the relay.
    pub(crate) fn sync_sender_known_or_alone(&self) -> Result<Option<bool>> {
        if !self.sync_enabled()? {
            return Ok(Some(true));
        }
        self.sync_sender_known()
    }

    /// Whether this computer does the workspace's automatic work now. Not
    /// while the relay can't be asked: another computer may be doing it.
    pub(crate) async fn background_allowed(&self) -> Result<bool> {
        Ok(self.sync_ready().await? == Some(true))
    }

    /// Asks to do one automatic action, right before it is done: `key` says
    /// what. `false`: a computer did it already, or the relay answers this
    /// channel's comments (`channel`). An error: the relay didn't say, so it
    /// waits.
    pub(crate) async fn sync_claim_auto(&self, key: &str, channel: Option<&str>) -> Result<bool> {
        let Some(s) = self.sync_session()? else {
            return Ok(true);
        };
        let mut body = json!({ "key": s.key.blind(&format!("auto/{key}")) });
        if let Some(channel) = channel {
            body["channelId"] = json!(channel);
        }
        match self.sync_call(&s, "/v1/claims/auto", body).await? {
            Some(v) => Ok(v["result"] == "ok"),
            None => Err(Msg::SyncUnreadable.into()),
        }
    }

    /// The name of a piece of news about a post, the same on every computer
    /// that hears it, and another one after a new attempt. `None` without
    /// sync.
    pub(crate) fn sync_event_key(&self, id: &str, event: WebhookEvent) -> Result<Option<String>> {
        if !self.sync_enabled()? {
            return Ok(None);
        }
        let (round, n): (i64, i64) = self.db(|c| {
            Ok(c.query_row(
                "SELECT COALESCE((SELECT round FROM sync_rounds WHERE post_id = ?1), 0), \
                        COALESCE((SELECT n FROM sync_claims WHERE post_id = ?1), 0)",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?)
        })?;
        Ok(Some(format!("event/{id}/{}/{round}/{n}", event.as_str())))
    }

    /// Who is asking the relay for results; nothing without sync.
    pub(crate) fn sync_identity(&self) -> Result<Value> {
        Ok(match self.sync_session()? {
            Some(s) => json!({ "syncId": s.sync_id, "deviceId": s.device }),
            None => json!({}),
        })
    }

    /// The relay's answer to a pull that asked for the role.
    pub(super) fn sync_save_sender(&self, answer: &Value, asked: bool) -> Result<()> {
        self.db(|c| {
            let now = answer["sender"].as_str().unwrap_or_default();
            let before = state(c, "sender")?.unwrap_or_default();
            if state(c, "device_id")?.as_deref() == Some(now) && !["", now].contains(&&*before) {
                // It answers comments from now on. Which ones the computer
                // before it saw isn't known here: the ones that are there
                // now count as seen.
                c.execute("UPDATE reply_channels SET primed_at = NULL", [])?;
            }
            set_state(c, "sender", now)?;
            if asked {
                set_state(c, "sender_asked", &ts(self.now()))?;
            }
            Ok(())
        })
    }

    /// Before anything is sent: is this computer in step, and is it the one
    /// to send? `None`: ask again at the next turn. `Some(keep)`: posts for
    /// which `keep` is false are another computer's.
    pub(crate) async fn sync_before_sending(&self, anything_due: bool) -> Result<Option<bool>> {
        if !self.sync_enabled()? {
            return Ok(Some(true));
        }
        let strays = self.sync_strays()?;
        if !anything_due && strays.is_empty() {
            return Ok(Some(false));
        }
        let ready = self.sync_ready().await?;
        if ready == Some(true) {
            self.sync_settle_strays().await?;
        }
        Ok(ready)
    }

    /// Whether a person asked for this post here, just now: it goes out from
    /// here, also when another computer is the sender.
    pub(crate) fn sync_asked_here(&self, id: &str, due: DateTime<Utc>) -> Result<bool> {
        self.db(|c| {
            let me = state(c, "device_id")?;
            let (group, changed): (String, String) = c.query_row(
                "SELECT group_id, updated_at FROM posts WHERE id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            let mine = [
                merge::content_stamp(c, &group)?,
                merge::sending_stamp(c, &group)?,
            ]
            .into_iter()
            .flatten()
            .any(|s| Some(s.device) == me);
            let lately = changed
                .parse::<DateTime<Utc>>()
                .is_ok_and(|t| t >= due - Duration::seconds(ASKED_NOW_SECONDS));
            Ok(mine && lately)
        })
    }

    /// Posts another computer is sending.
    pub(super) fn sync_strays(&self) -> Result<Vec<String>> {
        self.db(|c| {
            let mut st = c.prepare(&format!(
                "SELECT p.id FROM posts p WHERE {} ORDER BY p.thread_index",
                sent_by_another()
            ))?;
            let ids = st.query_map([], |r| r.get(0))?;
            Ok(ids.collect::<rusqlite::Result<_>>()?)
        })
    }

    /// The sender deals with what a computer left behind that stopped while
    /// sending: a post it never claimed is sent from here; one it did claim
    /// may be out, so the person looks.
    async fn sync_settle_strays(&self) -> Result<()> {
        let now = self.now();
        for id in self.sync_strays()? {
            let (since, holder) = self.db(|c| {
                let (group, status): (String, String) = c.query_row(
                    "SELECT group_id, status FROM posts WHERE id = ?1",
                    [&id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )?;
                // One that never said that it began: how long ago that was
                // is how long nobody has seen it.
                let since = match status.as_str() {
                    "publishing" => merge::sending_stamp(c, &group)?.map_or(0, |s| s.ms),
                    _ => 0,
                };
                let holder: Option<String> = c
                    .query_row(
                        "SELECT k.holder FROM sync_claims k \
                         LEFT JOIN sync_rounds r ON r.post_id = k.post_id \
                         WHERE k.post_id = ?1 AND k.released = 0 \
                           AND k.n > COALESCE(r.settled, 0)",
                        [&id],
                        |r| r.get(0),
                    )
                    .optional()?;
                Ok((since, holder))
            })?;
            let waited = now.timestamp_millis() - since;
            match holder {
                Some(h) if waited >= GONE_MINUTES * 60_000 && self.sync_gone(&h)? => {
                    self.sync_left_unclear(&id)?;
                }
                None if waited >= NEVER_BEGAN_MINUTES * 60_000 => {
                    // Taken over first: from now on it can't begin there.
                    if self.sync_claim(&id).await? {
                        self.db(|c| {
                            c.execute(
                                "UPDATE posts SET status = 'scheduled', updated_at = ?2 \
                                 WHERE id = ?1 AND status = 'publishing' \
                                   AND claim_owner IS NULL AND pending_data IS NULL",
                                params![id, ts(now)],
                            )?;
                            Ok(())
                        })?;
                        self.changed();
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// Whether a computer hasn't been seen for a while (or was removed).
    fn sync_gone(&self, device: &str) -> Result<bool> {
        Ok(self
            .sync_devices()?
            .iter()
            .find(|d| d.id == device && !d.this_computer)
            .is_none_or(|d| self.now() - d.last_seen >= Duration::minutes(GONE_MINUTES)))
    }

    pub(super) fn sync_left_unclear(&self, id: &str) -> Result<()> {
        let now = ts(self.now());
        let done = self.db(|c| {
            let tx = db::write_tx(c)?;
            let (channel, n): (String, i64) = tx.query_row(
                "SELECT ch.name, COALESCE((SELECT n FROM sync_claims WHERE post_id = p.id), 0) \
                 FROM posts p JOIN channels ch ON ch.id = p.channel_id WHERE p.id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            let why = needs_review_message(&channel, &Msg::StoppedWhileSending.to_string());
            let done = tx.execute(
                &format!(
                    "UPDATE posts AS p SET status = 'needs_review', error = ?2, \
                       updated_at = ?3 WHERE p.id = ?1 AND {}",
                    sent_by_another()
                ),
                params![id, why, now],
            )?;
            if done == 1 {
                under(&tx, id, n)?;
                let why = Msg::ThreadEarlierNeedsReview.to_string();
                fail_rest_of_thread(&tx, id, &why, &now)?;
            }
            tx.commit()?;
            Ok(done == 1)
        })?;
        if done {
            self.changed();
            self.post_event(id, WebhookEvent::PostNeedsAttention);
        }
        Ok(())
    }

    /// Plans at the relay that no longer say what the post says: it was
    /// changed, deleted or put back to a draft on a computer that didn't
    /// know (offline). They are taken back, and handed over again if they
    /// still should be.
    pub(crate) async fn sync_take_back_outdated(&self) -> Result<()> {
        if !self.sync_enabled()? {
            return Ok(());
        }
        let outdated: Vec<(String, Option<String>)> = self.db(|c| {
            let mut st = c.prepare(
                "SELECT k.plan, k.version, p.id, p.group_id, p.status FROM sync_claims k \
                 LEFT JOIN sync_rounds r ON r.post_id = k.post_id \
                 LEFT JOIN posts p ON p.id = k.post_id \
                 WHERE k.holder = 'relay' AND k.released = 0 AND k.plan IS NOT NULL \
                   AND k.n > COALESCE(r.settled, 0) \
                   AND (p.id IS NULL OR p.status IN ('draft', 'scheduled'))",
            )?;
            type Row = (
                String,
                Option<String>,
                Option<String>,
                Option<String>,
                Option<String>,
            );
            let all: Vec<Row> = st
                .query_map([], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
                })?
                .collect::<rusqlite::Result<_>>()?;
            let mut out: Vec<(String, Option<String>)> = Vec::new();
            for (plan, version, id, group, status) in all {
                let old = match group {
                    None => true,
                    Some(g) => {
                        status.as_deref() == Some("draft")
                            || merge::content_stamp(c, &g)?.map(|s| s.to_string()) > version
                    }
                };
                if old && !out.iter().any(|(p, _)| *p == plan) {
                    out.push((plan, id));
                }
            }
            Ok(out)
        })?;
        for (plan, id) in outdated {
            if let Err(e) = self.relay_take_back_plan(&plan).await {
                tracing::info!("sync: plan {plan} of {id:?} stays at the relay: {e}");
            }
        }
        Ok(())
    }

    /// The posts another computer is sending, or holds for a platform, and
    /// that computer's name.
    pub async fn sync_sending_from(&self) -> Result<HashMap<String, String>> {
        let names = self.sync_device_names()?;
        self.db(|c| {
            let sql = format!(
                "SELECT p.id, (SELECT holder FROM sync_claims WHERE post_id = p.id) \
                 FROM posts p WHERE (p.status = 'publishing' \
                   OR (p.status = 'scheduled' AND p.handed_off <> 2)) AND {CLAIMED_ELSEWHERE}"
            );
            let mut st = c.prepare(&sql)?;
            let rows =
                st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
            let mut out = HashMap::new();
            for row in rows {
                let (id, holder) = row?;
                if let Some(name) = names.get(&holder) {
                    out.insert(id, name.clone());
                }
            }
            Ok(out)
        })
    }
}
