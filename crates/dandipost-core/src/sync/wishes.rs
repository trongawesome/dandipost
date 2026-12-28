//! Changes another computer made to a post without knowing that its platform
//! holds it already (YouTube until the publish time). What is shown stays what
//! will go out, and the change is made at the platform, as if it had been made
//! here: by one computer, once.

use chrono::{DateTime, Duration, Utc};
use rusqlite::{Connection, params};
use serde_json::{Map, Value, json};

use super::merge;
use crate::Dandipost;
use crate::db::ts;
use crate::error::{Error, Result};
use crate::messages::Msg;
use crate::types::{Post, PostPatch, PostStatus};

/// How often a change the platform didn't take is tried, and how long apart.
const TRIES: i64 = 5;
const TRY_AGAIN_MINUTES: i64 = 5;

/// What an edit can change at the platform.
const CHANGEABLE: &[&str] = &["content", "media", "settings", "publish_at"];

struct Wish {
    post: String,
    what: String,
    stamp: String,
    body: Option<Map<String, Value>>,
    /// The post when the last try failed. Edited since then: that counts.
    base: Option<String>,
    tries: i64,
}

fn parsed(row: &Map<String, Value>, col: &str) -> Value {
    match row.get(col) {
        Some(Value::String(s)) if col != "content" && col != "publish_at" => {
            serde_json::from_str(s).unwrap_or_else(|_| json!(s))
        }
        Some(v) => v.clone(),
        None => Value::Null,
    }
}

/// Whether the platform has to be told for `now` to become `wanted`.
fn differs(now: &Map<String, Value>, wanted: &Map<String, Value>) -> bool {
    CHANGEABLE
        .iter()
        .any(|c| parsed(now, c) != parsed(wanted, c))
}

/// The edit that makes `now` into `wanted`.
fn patch(now: &Map<String, Value>, wanted: &Map<String, Value>) -> Result<PostPatch> {
    let new = |col: &str| Some(parsed(wanted, col)).filter(|v| *v != parsed(now, col));
    Ok(PostPatch {
        content: new("content").and_then(|v| v.as_str().map(Into::into)),
        settings: new("settings"),
        media: new("media").map(|v| {
            let all = v.as_array().map(Vec::as_slice).unwrap_or_default();
            all.iter()
                .filter_map(|m| m["id"].as_str().map(Into::into))
                .collect()
        }),
        publish_at: new("publish_at").as_ref().and_then(time),
        status: None,
    })
}

fn time(v: &Value) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(v.as_str()?)
        .ok()
        .map(|d| d.with_timezone(&Utc))
}

impl Dandipost {
    fn sync_wishes(&self) -> Result<Vec<Wish>> {
        let now = ts(self.now());
        self.db(|c| {
            // For a post the platform doesn't hold any more there is
            // nothing to do.
            c.execute(
                "DELETE FROM sync_held_wishes WHERE post_id NOT IN \
                   (SELECT id FROM posts WHERE status = 'scheduled' AND handed_off = 1)",
                [],
            )?;
            let mut st = c.prepare(
                "SELECT post_id, what, stamp, body, base, tries FROM sync_held_wishes \
                 WHERE next_at IS NULL OR next_at <= ?1 ORDER BY stamp",
            )?;
            let all = st
                .query_map([&now], |r| {
                    Ok(Wish {
                        post: r.get(0)?,
                        what: r.get(1)?,
                        stamp: r.get(2)?,
                        body: r
                            .get::<_, Option<String>>(3)?
                            .and_then(|b| serde_json::from_str(&b).ok()),
                        base: r.get(4)?,
                        tries: r.get(5)?,
                    })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(all)
        })
    }

    /// Makes the changes that came too late for the hand-over at the
    /// platform. One it refuses stays in the list of replaced versions.
    pub(crate) async fn sync_do_held_wishes(&self) -> Result<()> {
        for w in self.sync_wishes()? {
            let drop = |c: &Connection| -> Result<()> {
                c.execute(
                    "DELETE FROM sync_held_wishes WHERE post_id = ?1 AND what = ?2 AND stamp = ?3",
                    params![w.post, w.what, w.stamp],
                )?;
                Ok(())
            };
            // An earlier one may have taken it off the platform.
            let Ok(post) = self.get_post(&w.post).await else {
                self.db(drop)?;
                continue;
            };
            let now = self.db(|c| merge::content_row(c, &w.post))?;
            let base = serde_json::to_string(&now)?;
            if !self.sync_wish_stands(&w, &post, &now, &base).await? {
                self.db(drop)?;
                continue;
            }
            // One computer does it. The relay not answering: next time.
            if w.tries == 0 {
                let key = format!("held/{}/{}/{}", w.post, w.what, w.stamp);
                if !self.sync_claim_auto(&key, None).await? {
                    self.db(drop)?;
                    continue;
                }
            }
            let done = match w.what.as_str() {
                "delete" => self.delete_post(&w.post).await,
                "draft" => {
                    let draft = PostPatch {
                        status: Some(PostStatus::Draft),
                        ..Default::default()
                    };
                    self.update_post(&w.post, draft).await.map(|_| ())
                }
                _ => {
                    let wanted = w.body.as_ref().unwrap_or(&now);
                    self.update_post(&w.post, patch(&now, wanted)?)
                        .await
                        .map(|_| ())
                }
            };
            let next = ts(self.now() + Duration::minutes(TRY_AGAIN_MINUTES));
            self.db(|c| {
                if done.is_ok() || w.tries + 1 >= TRIES {
                    // Of the two versions, the one that isn't used stays.
                    merge::forget_versions_in_use(c, &post.group_id)?;
                    return drop(c);
                }
                c.execute(
                    "UPDATE sync_held_wishes SET tries = tries + 1, next_at = ?4, base = ?5 \
                     WHERE post_id = ?1 AND what = ?2 AND stamp = ?3",
                    params![w.post, w.what, w.stamp, next, base],
                )?;
                Ok(())
            })?;
        }
        Ok(())
    }

    /// Whether a wish is still to be done: the platform lets Dandipost change
    /// what it holds, nobody edited the post since, and it wouldn't go out
    /// at once.
    async fn sync_wish_stands(
        &self,
        w: &Wish,
        post: &Post,
        now: &Map<String, Value>,
        base: &str,
    ) -> Result<bool> {
        if w.base.as_deref().is_some_and(|b| b != base) || !self.holds_for_us(post).await? {
            return Ok(false);
        }
        if w.what != "change" {
            return Ok(true);
        }
        Ok(w.body.as_ref().is_some_and(|wanted| {
            differs(now, wanted)
                && wanted
                    .get("publish_at")
                    .and_then(time)
                    .is_some_and(|t| t > self.now())
        }))
    }

    /// Puts a replaced version back, as a new edit. A post its platform
    /// holds is changed there first.
    pub async fn sync_restore_previous(&self, seq: i64) -> Result<()> {
        for wanted in self.db(|c| merge::version_rows(c, seq))? {
            let Some(id) = wanted.get("id").and_then(Value::as_str) else {
                continue;
            };
            // Not here any more: the version puts it back.
            let Ok(now) = self.db(|c| merge::content_row(c, id)) else {
                continue;
            };
            let post = self.get_post(id).await?;
            let held = post.status == PostStatus::Scheduled && self.is_handed_off(id)?;
            if !held || !differs(&now, &wanted) {
                continue;
            }
            if !wanted
                .get("publish_at")
                .and_then(time)
                .is_some_and(|t| t > self.now())
            {
                return Err(Error::from(Msg::SyncVersionPast));
            }
            self.update_post(id, patch(&now, &wanted)?).await?;
        }
        self.db(|c: &Connection| merge::restore_previous(c, seq))?;
        self.changed();
        self.inner.notify.notify_one();
        Ok(())
    }
}
