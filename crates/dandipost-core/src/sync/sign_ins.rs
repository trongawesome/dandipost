//! Sign-ins on several computers (`docs/CONTRACT.md`, "Sync"). They sync
//! like everything else, sealed. Many platforms' refresh tokens work once,
//! so only one computer, or the relay, renews a channel's sign-in at a time:
//! the one the relay gave it to (its lease). A computer gives it on when the
//! new sign-in is where the others find it.

use chrono::{DateTime, Utc};
use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};
use std::sync::Arc;

use super::records::Kind;
use super::schema::{self, set_state};
use crate::db::ts;
use crate::messages::Msg;
use crate::providers::{Provider, ProviderError, Secrets};
use crate::{Dandipost, Result};

/// A lease is used this soon after it was given, or asked for again: a
/// computer that slept in between may have lost it.
const LEASE_FRESH_SECONDS: i64 = 60;
/// How long to wait for a computer that is renewing (milliseconds): it takes
/// it a second or two.
const BUSY_WAITS: [u64; 4] = [300, 700, 2000, 4000];
/// `sync_state` keys of sign-ins that are new here and may not have reached
/// the relay: `renewed:<channel>`, the lease's number.
const RENEWED: &str = "renewed:";

/// This computer may renew a channel's sign-in.
struct Lease {
    channel: String,
    n: i64,
    at: DateTime<Utc>,
    /// Another computer may have renewed it and hasn't told.
    lost: bool,
    /// The sign-in as the relay had it.
    tokens: Option<Value>,
}

enum Asked {
    Granted(Lease),
    /// The relay has it, under this number.
    Relay(i64),
    /// The relay is sending with it, or (`false`) another computer has it.
    Busy(bool),
}

/// How to hand a channel's sign-in to the relay with a plan.
pub(crate) struct ForRelay {
    pub(crate) number: i64,
    /// This computer has it now; the relay has it already otherwise.
    lease: Option<Lease>,
}

impl ForRelay {
    pub(crate) fn is_new(&self) -> bool {
        self.lease.is_some()
    }
}

impl Dandipost {
    /// Saves a secret, for every computer of the workspace.
    pub(crate) fn save_secret(&self, name: &str, secret: &Secrets) -> Result<()> {
        self.secret_changes(name, || self.inner.secrets.set(name, secret))
    }

    /// Deletes a secret, on every computer of the workspace.
    pub(crate) fn drop_secret(&self, name: &str) -> Result<()> {
        self.secret_changes(name, || self.inner.secrets.delete(name))
    }

    /// Queued before, so that an older one that arrives meanwhile doesn't
    /// replace it, and after, so that it is sent as it is now.
    fn secret_changes(&self, name: &str, change: impl FnOnce() -> Result<()>) -> Result<()> {
        self.db(|c| schema::queue(c, Kind::Secret, name))?;
        change()?;
        self.db(|c| schema::queue(c, Kind::Secret, name))
    }

    async fn ask_lease(&self, channel: &str, how: Value) -> Result<Asked> {
        let busy = Asked::Busy(false);
        let Some(s) = self.sync_session()? else {
            return Ok(busy);
        };
        let mut body = how;
        body["channelId"] = json!(channel);
        let at = self.now();
        for _ in 0..2 {
            let answer = self.sync_call(&s, "/v1/lease/take", body.clone()).await?;
            // Not known at the relay yet: told now, asked again.
            let Some(v) = answer else { continue };
            return Ok(match v["result"].as_str() {
                Some("granted") => Asked::Granted(Lease {
                    channel: channel.into(),
                    n: v["n"].as_i64().unwrap_or_default(),
                    at,
                    lost: v["lost"] == true,
                    tokens: v.get("tokens").filter(|t| t.is_object()).cloned(),
                }),
                Some("relay") => Asked::Relay(v["gen"].as_i64().unwrap_or_default()),
                _ => Asked::Busy(v["by"] == "relay"),
            });
        }
        Ok(busy)
    }

    /// `ok`: every computer finds the sign-in that works. If this doesn't
    /// arrive, the relay stops waiting after a few minutes.
    async fn lease_done(&self, channel: &str, n: i64, ok: bool) -> Result<bool> {
        let Some(s) = self.sync_session()? else {
            return Ok(true);
        };
        let body = json!({ "channelId": channel, "n": n, "ok": ok });
        Ok(self
            .sync_call(&s, "/v1/lease/done", body)
            .await?
            .is_some_and(|v| v["ok"] == true))
    }

    async fn give_up(&self, lease: &Lease) {
        if let Err(e) = self.lease_done(&lease.channel, lease.n, false).await {
            tracing::info!(
                "sync: the sign-in of {} wasn't given back: {e}",
                lease.channel
            );
        }
    }

    /// A sign-in that is new here (renewed, or the person signed in): the
    /// others are told when the relay has it.
    pub(crate) fn sign_in_is_new(&self, channel: &str, lease: i64) -> Result<()> {
        if !self.sync_enabled()? {
            return Ok(());
        }
        self.db(|c| set_state(c, &format!("{RENEWED}{channel}"), &lease.to_string()))
    }

    /// Tells the relay which new sign-ins the other computers can get now.
    pub(super) async fn tell_renewed(&self) -> Result<()> {
        let told: Vec<(String, String)> = self.db(|c| {
            let mut st = c.prepare(
                "SELECT key, value FROM sync_state WHERE key LIKE ?1 || '%' AND NOT EXISTS \
                 (SELECT 1 FROM sync_outbox WHERE kind = 'secret' \
                  AND id = substr(sync_state.key, length(?1) + 1))",
            )?;
            let v = st
                .query_map([RENEWED], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<_>>()?;
            Ok(v)
        })?;
        for (key, n) in told {
            let channel = &key[RENEWED.len()..];
            if self
                .lease_done(channel, n.parse().unwrap_or(0), true)
                .await?
            {
                self.db(|c| {
                    let sql = "DELETE FROM sync_state WHERE key = ?1 AND value = ?2";
                    c.execute(sql, params![key, n])?;
                    Ok(())
                })?;
            }
        }
        Ok(())
    }

    /// New credentials after `used` was refused, in a synced workspace: the
    /// ones another computer or the relay got, or renewed here. The caller
    /// holds the channel's refresh locks.
    pub(crate) async fn sync_refreshed(
        &self,
        p: &Arc<dyn Provider>,
        channel: &str,
        used: &Secrets,
    ) -> std::result::Result<Secrets, ProviderError> {
        let retry = |e: crate::Error| ProviderError::Retryable(e.to_string());
        let newer = || -> std::result::Result<Option<Secrets>, ProviderError> {
            let cur = self.inner.secrets.get(channel).map_err(retry)?;
            Ok(cur.filter(|c| c != used))
        };
        let unreachable = |e: crate::Error| {
            tracing::info!("sync: the sign-in of {channel}: {e}");
            ProviderError::Retryable(Msg::RelayLeaseUnreachable.to_string())
        };
        let mut waits = BUSY_WAITS.iter();
        let mut reclaimed = false;
        let lease = loop {
            let keep = json!({ "keep": true });
            let asked = self.ask_lease(channel, keep).await.map_err(unreachable)?;
            // Who had it before has shared what it got.
            let pulled = self.sync_pull().await.map_err(unreachable);
            let got = pulled.and_then(|_| newer());
            if let Asked::Granted(l) = &asked
                && !matches!(got, Ok(None))
            {
                self.give_up(l).await;
            }
            if let Some(cur) = got? {
                return Ok(cur);
            }
            match asked {
                Asked::Granted(l) => break l,
                Asked::Relay(_) if !reclaimed => {
                    reclaimed = true;
                    self.relay_reclaim_lease(channel, false)
                        .await
                        .map_err(ProviderError::Retryable)?;
                }
                // Another computer handed over a post meanwhile.
                Asked::Relay(_) => {
                    return Err(ProviderError::Retryable(Msg::RelayLeaseBusy.to_string()));
                }
                Asked::Busy(relay) => match waits.next() {
                    Some(ms) => tokio::time::sleep(std::time::Duration::from_millis(*ms)).await,
                    None if relay => {
                        return Err(ProviderError::Retryable(Msg::RelayLeaseBusy.to_string()));
                    }
                    None => {
                        let busy = Msg::SignInBusyElsewhere.to_string();
                        return Err(ProviderError::Retryable(busy));
                    }
                },
            }
        };
        if (self.now() - lease.at).num_seconds() > LEASE_FRESH_SECONDS {
            self.give_up(&lease).await;
            let busy = Msg::SignInBusyElsewhere.to_string();
            return Err(ProviderError::Retryable(busy));
        }
        let ctx = self.provider_ctx(p.as_ref());
        let new = match p.refresh_with(&ctx, used).await {
            Ok(new) => new,
            Err(e) => {
                self.give_up(&lease).await;
                if !matches!(e, ProviderError::Disconnected(_)) {
                    return Err(e);
                }
                let _ = self.sync_pull().await;
                return match newer()? {
                    Some(cur) => Ok(cur),
                    // Perhaps only this copy of it is used up.
                    None if lease.lost => {
                        let msg = Msg::SignInRenewedElsewhere.to_string();
                        Err(ProviderError::Retryable(msg))
                    }
                    None => Err(e),
                };
            }
        };
        self.save_sign_in(channel, &new).await?;
        self.sign_in_is_new(channel, lease.n).map_err(retry)?;
        // If this fails, the next sync does it.
        let told = match self.sync_push().await {
            Ok(_) => self.tell_renewed().await,
            Err(e) => Err(e),
        };
        if let Err(e) = told {
            tracing::info!("sync: the new sign-in of {channel} isn't shared yet: {e}");
        }
        Ok(new)
    }

    /// Takes a channel's sign-in from the relay, for every computer. `idle`:
    /// only if nothing there needs it. The caller holds the channel's
    /// refresh locks and the relay lock, and has taken its posts back.
    pub(crate) async fn sync_reclaim_lease(
        &self,
        channel: &str,
        idle: bool,
    ) -> std::result::Result<(), String> {
        let unreachable = |e: crate::Error| {
            tracing::info!("sync: the sign-in of {channel}: {e}");
            Msg::RelayLeaseUnreachable.to_string()
        };
        let asked = self
            .ask_lease(channel, json!({ "idle": idle }))
            .await
            .map_err(unreachable)?;
        let lease = match asked {
            Asked::Granted(l) => l,
            Asked::Relay(_) => return Ok(()),
            Asked::Busy(true) => return Err(Msg::RelayLeaseBusy.to_string()),
            Asked::Busy(false) => return Err(Msg::SignInBusyElsewhere.to_string()),
        };
        let mut saved = Ok(());
        if let Some(tokens) = &lease.tokens {
            // What another computer renewed since is newer than this.
            saved = match self.sync_pull().await {
                Ok(_) => self
                    .relay_save_tokens(channel, tokens)
                    .and_then(|()| self.sign_in_is_new(channel, lease.n)),
                Err(e) => Err(e),
            };
        }
        if let Err(e) = saved {
            self.give_up(&lease).await;
            return Err(unreachable(e));
        }
        self.db(|c| {
            c.execute(
                "UPDATE relay_leases SET owner = 'desktop', updated_at = ?2 WHERE channel_id = ?1",
                params![channel, ts(self.now())],
            )?;
            Ok(())
        })
        .map_err(|e| e.to_string())?;
        if lease.tokens.is_none() {
            self.give_up(&lease).await;
        } else if let Err(e) = match self.sync_push().await {
            Ok(_) => self.tell_renewed().await,
            Err(e) => Err(e),
        } {
            tracing::info!("sync: the sign-in of {channel} isn't shared yet: {e}");
        }
        Ok(())
    }

    /// Before a plan that needs the channel's sign-in goes to the relay.
    /// `None`: not now.
    pub(crate) async fn lease_for_relay(&self, channel: &str) -> Result<Option<ForRelay>> {
        let lease = match self.ask_lease(channel, json!({ "keep": true })).await? {
            Asked::Relay(number) => {
                return Ok(Some(ForRelay {
                    number,
                    lease: None,
                }));
            }
            Asked::Busy(_) => return Ok(None),
            Asked::Granted(l) => l,
        };
        let ready = match self.sync_pull().await {
            Ok(_) => match &lease.tokens {
                Some(t) => self.relay_save_tokens(channel, t),
                None => Ok(()),
            },
            Err(e) => Err(e),
        };
        // The relay would be refused with a sign-in that is used up.
        if lease.lost || ready.is_err() {
            self.give_up(&lease).await;
            return ready.map(|()| None);
        }
        Ok(Some(ForRelay {
            number: lease.n,
            lease: Some(lease),
        }))
    }

    /// The plan is at the relay, or isn't: this computer is done with the
    /// sign-in either way.
    pub(crate) async fn lease_offered(&self, offer: ForRelay) {
        if let Some(l) = offer.lease {
            self.give_up(&l).await;
        }
    }

    /// Whether the relay needs the channel's sign-in, as far as is known
    /// here.
    pub(crate) fn relay_uses_sign_in(&self, channel: &str) -> Result<bool> {
        if self.relay_has_lease(channel)? {
            return Ok(true);
        }
        self.db(|c| {
            let sql = "SELECT 1 FROM posts WHERE channel_id = ?1 AND handed_off = 2 LIMIT 1";
            Ok(c.query_row(sql, [channel], |_| Ok(()))
                .optional()?
                .is_some())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{DandipostOptions, FileSecretStore, MockClock, ProviderRegistry, SchedulerConfig};

    /// A `Dandipost` that syncs.
    async fn synced() -> (tempfile::TempDir, Dandipost) {
        let dir = tempfile::tempdir().unwrap();
        let options = DandipostOptions {
            clock: Arc::new(MockClock::new(Utc::now())),
            secrets: Box::new(FileSecretStore::new(dir.path().join("secrets.json"))),
            registry: ProviderRegistry::new(),
            config: SchedulerConfig::default(),
        };
        let p = Dandipost::open_with(dir.path(), options).unwrap();
        let key = super::super::SyncKey::generate();
        p.sync_attach("0123456789ab", &key, "Work", true)
            .await
            .unwrap();
        (dir, p)
    }

    #[tokio::test]
    async fn a_secret_sent_while_it_changes_is_sent_again() {
        let (_dir, p) = synced().await;
        let queued = || {
            p.db(|c| {
                let sql = "SELECT COUNT(*) FROM sync_outbox WHERE kind = 'secret' AND id = 'ch'";
                Ok(c.query_row(sql, [], |r| r.get::<_, i64>(0))?)
            })
            .unwrap()
        };
        p.secret_changes("ch", || {
            assert_eq!(queued(), 1, "one that arrives now is older");
            p.db(|c| Ok(c.execute("DELETE FROM sync_outbox", [])?))?;
            Ok(())
        })
        .unwrap();
        assert_eq!(queued(), 1);
    }

    #[tokio::test]
    async fn an_older_sign_in_from_the_relay_doesnt_replace_a_newer_one() {
        let (_dir, p) = synced().await;
        let tokens = |n: i64| json!({ "accessToken": format!("at-{n}"), "expiresAt": n });
        let has = || p.inner.secrets.get("ch").unwrap().unwrap()["accessToken"].clone();
        for (comes, stays) in [(200, "at-200"), (100, "at-200"), (300, "at-300")] {
            p.relay_save_tokens("ch", &tokens(comes)).unwrap();
            assert_eq!(has(), stays);
        }
    }
}
