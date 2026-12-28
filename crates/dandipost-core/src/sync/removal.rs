//! Taking a computer out of a synced workspace, changing its keys, and
//! turning sync off (`docs/CONTRACT.md`, "Sync").
//!
//! A computer that is lost knows everything there is to know: the relay's
//! key, the sync key, the Cloudflare token. The first two are changed here.
//! The token is the person's to change, so Dandipost only guides them.

use std::path::Path;
use std::time::Duration;

use rusqlite::params;
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::SYNC_KEY_NAME;
use super::exchange::Device;
use super::schema::{self, set_state, state};
use crate::db::{self, ts};
use crate::messages::Msg;
use crate::relay::cloudflare;
use crate::workspace::{SchedulerLock, WorkspaceInfo, Workspaces};
use crate::{Dandipost, DandipostOptions, Error, Result};

/// `sync_state`: the lost computer the person is being guided about.
const LOST: &str = "lost";
/// How long a workspace that is being deleted waits for the relay.
const FAREWELL: Duration = Duration::from_secs(10);

/// What is left to do after a lost computer was removed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LostComputerSteps {
    /// The lost computer's name.
    pub computer: String,
    /// The keys are changed. Otherwise the removal stopped halfway: do it
    /// again.
    pub finished: bool,
    /// Computers that need the new pairing code before they sync again.
    pub waiting: Vec<String>,
    /// Dandipost has a new Cloudflare token.
    pub new_token: bool,
    /// Whether the token the lost computer has still works. `None`:
    /// Cloudflare didn't say.
    pub old_token_works: Option<bool>,
    /// Where a new token is made, filled in.
    pub token_url: String,
}

#[derive(Serialize, Deserialize)]
struct Lost {
    computer: String,
    finished: bool,
    /// Id and name.
    waiting: Vec<(String, String)>,
}

impl Dandipost {
    fn sync_lost(&self) -> Result<Option<Lost>> {
        let s = self.db(|c| state(c, LOST))?;
        Ok(s.and_then(|s| serde_json::from_str(&s).ok()))
    }

    fn sync_save_lost(&self, lost: &Lost) -> Result<()> {
        let s = serde_json::to_string(lost)?;
        self.db(|c| set_state(c, LOST, &s))
    }

    /// A pairing code made now wouldn't work for long.
    pub(super) fn sync_removal_finished(&self) -> Result<()> {
        match self.sync_lost()? {
            Some(l) if !l.finished => Err(Msg::SyncRemovalUnfinished {
                computer: l.computer,
            }
            .into()),
            _ => Ok(()),
        }
    }

    /// Removes a lost computer: the relay and the sync key get new keys, so
    /// that it can neither ask for anything nor open anything new. What it
    /// has, it keeps. The other computers need the new pairing code. If this
    /// fails, it can be done again.
    pub async fn sync_remove_lost(&self, device_id: &str) -> Result<LostComputerSteps> {
        let Some(s) = self.sync_session()? else {
            return Err(Msg::SyncIsOff.into());
        };
        if device_id == s.device {
            return Err(Msg::SyncLostIsThis.into());
        }
        if let Some(why) = self.sync_stopped_why()? {
            return Err(why.into());
        }
        self.sync_exchange().await?;
        self.relay_not_newer().await?;
        let computer = self
            .sync_device_names()?
            .remove(device_id)
            .ok_or_else(|| Error::NotFound(format!("computer {device_id}")))?;
        self.relay_sync_results_only().await;
        self.relay_new_auth_key().await?;
        // From here on the others are locked out.
        let mut lost = Lost {
            computer,
            finished: false,
            waiting: self.sync_lost()?.map(|l| l.waiting).unwrap_or_default(),
        };
        for d in self.sync_devices()? {
            if !d.this_computer && !lost.waiting.iter().any(|w| w.0 == d.id) {
                lost.waiting.push((d.id, d.name));
            }
        }
        lost.waiting.retain(|w| w.0 != device_id);
        self.sync_save_lost(&lost)?;
        self.sync_change_key(lost).await?;
        self.changed();
        self.inner.notify.notify_one();
        self.sync_lost_computer()
            .await?
            .ok_or_else(|| Msg::SyncIsOff.into())
    }

    /// A new sync key, and everything sealed with it again.
    async fn sync_change_key(&self, mut lost: Lost) -> Result<()> {
        let _one = self.sync_locks().await;
        // What arrived until the relay's key changed.
        self.sync_records(false).await?;
        let Some(s) = self.sync_session()? else {
            return Err(Msg::SyncIsOff.into());
        };
        self.sync_clear_relay(&s, false).await?;
        // The relay has another store now: the next exchange fills it. One
        // with the old key would too, so a crash here only means that the
        // person has to do this again.
        let mut old = s.old_keys;
        old.insert(0, s.key.clone());
        self.sync_save_key(&s.key.renewed(), &old)?;
        lost.finished = true;
        let lost = serde_json::to_string(&lost)?;
        self.db(|c| {
            let tx = db::write_tx(c)?;
            keys_changed(&tx)?;
            // The files are in the bucket, sealed with the old key. Ones
            // nothing uses any more go now.
            tx.execute(
                "UPDATE sync_media SET bucket = NULL, unused_since = CASE \
                   WHEN EXISTS (SELECT 1 FROM media m WHERE m.id = media_id) THEN NULL \
                   ELSE '2000-01-01T00:00:00Z' END",
                [],
            )?;
            set_state(&tx, LOST, &lost)?;
            tx.commit()?;
            Ok(())
        })?;
        if let Err(e) = self.sync_records(false).await {
            tracing::info!("sync: the keys are changed, not everything is sent again yet: {e}");
        }
        Ok(())
    }

    async fn sync_clear_relay(&self, s: &super::exchange::Session, all: bool) -> Result<()> {
        for _ in 0..2 {
            // Not known there: told now, asked again.
            let answer = self
                .sync_call(s, "/v1/sync/clear", json!({ "all": all }))
                .await?;
            if answer.is_some() {
                return Ok(());
            }
        }
        Err(self
            .sync_stopped_why()?
            .unwrap_or(Msg::SyncUnreadable)
            .into())
    }

    /// What is left to do about a lost computer, as things are now. `None`:
    /// nothing is being done.
    pub async fn sync_lost_computer(&self) -> Result<Option<LostComputerSteps>> {
        let Some(lost) = self.sync_lost()? else {
            return Ok(None);
        };
        let back = self.sync_devices()?;
        let (new_token, old_token_works) = self.relay_old_token().await?;
        Ok(Some(LostComputerSteps {
            computer: lost.computer,
            finished: lost.finished,
            // One that was set up anew has another id.
            waiting: lost
                .waiting
                .into_iter()
                .filter(|(id, name)| {
                    !lost.finished || !back.iter().any(|d| d.id == *id || d.name == *name)
                })
                .map(|(_, name)| name)
                .collect(),
            new_token,
            old_token_works,
            token_url: cloudflare::token_url(),
        }))
    }

    /// The person is done with the guide.
    pub async fn sync_lost_computer_done(&self) -> Result<()> {
        self.sync_removal_finished()?;
        self.relay_forget_old_token()?;
        self.db(|c| {
            c.execute("DELETE FROM sync_state WHERE key = ?1", [LOST])?;
            Ok(())
        })?;
        self.changed();
        Ok(())
    }

    /// Uses another Cloudflare token from now on, if it can do what Dandipost
    /// needs. Returns the pairing code, which has it.
    pub async fn sync_set_cloudflare_token(&self, token: &str) -> Result<super::PairingCode> {
        if !self.sync_enabled()? {
            return Err(Msg::SyncIsOff.into());
        }
        self.relay_set_token(token, self.sync_lost()?.is_some())
            .await?;
        self.sync_pairing_code().await
    }

    /// Computers of the workspace other than this one.
    pub(super) fn sync_others(&self) -> Result<Vec<Device>> {
        let mut all = self.sync_devices()?;
        all.retain(|d| !d.this_computer);
        Ok(all)
    }

    /// The other computers have everything that was made here.
    async fn sync_everything_sent(&self) -> Result<()> {
        self.sync_exchange().await?;
        let problem = self.sync_files_problem()?;
        if self.sync_waiting()? > 0 || problem.is_some() {
            return Err(Msg::SyncNotAllSent {
                detail: problem.unwrap_or_default().into(),
            }
            .into());
        }
        Ok(())
    }

    /// Before this computer's copy of the workspace is deleted: the others
    /// have everything, and know that it is gone.
    async fn sync_leave(&self) -> Result<()> {
        let Some(s) = self.sync_session()? else {
            return Err(Msg::SyncIsOff.into());
        };
        // Another computer removed it: there is nobody to tell.
        if self.sync_was_removed()? {
            return Ok(());
        }
        self.sync_everything_sent().await?;
        if self.sync_others()?.is_empty() {
            return Err(Msg::SyncOnlyComputer.into());
        }
        self.sync_forget_device(&s.device).await
    }

    /// Stops syncing a workspace that only this computer has. Everything
    /// stays here, nothing stays at the relay or in the bucket.
    pub async fn sync_turn_off(&self) -> Result<()> {
        if !self.sync_enabled()? {
            return Ok(());
        }
        if let Some(why) = self.sync_stopped_why()? {
            return Err(why.into());
        }
        self.sync_exchange().await?;
        let others = self.sync_others()?;
        if !others.is_empty() {
            // Two computers that don't know of each other would both send.
            let names: Vec<String> = others.into_iter().map(|d| d.name).collect();
            return Err(Msg::SyncOthersFirst {
                names: names.join(", "),
            }
            .into());
        }
        for id in self.sync_media_elsewhere()? {
            self.sync_fetch_media(&id).await?;
        }
        // What the relay holds, it holds for the workspace: it comes back,
        // and goes there again for this computer alone.
        self.relay_all_home().await?;
        let files = {
            let _relay = self.relay_locks().await;
            let _one = self.sync_locks().await;
            if self.relay_has_something()? || self.sending_count()? > 0 {
                return Err(Msg::SyncOffWhileSending.into());
            }
            let Some(s) = self.sync_session()? else {
                return Ok(());
            };
            let files = self.sync_bucket_files(&s)?;
            self.sync_clear_relay(&s, true).await?;
            self.sync_end_here()?;
            files
        };
        if let Some(host) = self.media_host() {
            for key in files {
                if let Err(e) = host.delete(&key).await {
                    tracing::info!("sync is off, a file stays in the bucket: {e}");
                    break;
                }
            }
        }
        self.inner.notify.notify_one();
        Ok(())
    }

    /// This computer knows nothing of sync any more. Its workspace stays.
    pub(crate) fn sync_end_here(&self) -> Result<()> {
        if !self.sync_enabled()? {
            return Ok(());
        }
        // Posts another computer was sending: nobody will tell.
        for id in self.sync_strays()? {
            self.sync_left_unclear(&id)?;
        }
        let now = self.now();
        self.db(|c| {
            let tx = db::write_tx(c)?;
            schema::forget(&tx)?;
            // Sign-ins are numbered per computer again, after every number
            // the relay has seen.
            tx.execute(
                "INSERT INTO relay_leases (channel_id, owner, gen, updated_at) \
                 SELECT id, 'desktop', ?1, ?2 FROM channels WHERE true \
                 ON CONFLICT(channel_id) DO UPDATE SET gen = MAX(gen, excluded.gen)",
                params![now.timestamp_millis(), ts(now)],
            )?;
            tx.commit()?;
            Ok(())
        })?;
        self.inner.secrets.delete(SYNC_KEY_NAME)?;
        self.changed();
        Ok(())
    }
}

/// Notes that there is another sync key: what was sealed until now doesn't
/// count as sealed with it.
pub(super) fn keys_changed(tx: &rusqlite::Connection) -> Result<()> {
    set_state(tx, "keys", &uuid::Uuid::new_v4().to_string())
}

/// A workspace that is deleted here: its relay forgets this computer, if it
/// can be told quickly.
pub(crate) async fn say_farewell(dir: &Path, options: DandipostOptions) {
    let told = async {
        let dandipost = Dandipost::open_with(dir, options)?;
        let Some(s) = dandipost.sync_session()? else {
            return Ok(());
        };
        dandipost.sync_forget_device(&s.device).await
    };
    match tokio::time::timeout(FAREWELL, told).await {
        Ok(Ok(())) => {}
        Ok(Err(e)) => tracing::info!("sync: the relay still lists a deleted workspace: {e}"),
        Err(_) => tracing::info!("sync: the relay still lists a deleted workspace: no answer"),
    }
}

impl Workspaces {
    /// Takes this computer out of a synced workspace: the workspace is
    /// deleted here, with its keys, once the other computers have
    /// everything. The Default workspace is emptied instead. Refused while
    /// its scheduler runs.
    pub async fn remove_this_computer(&self, id: &str) -> Result<WorkspaceInfo> {
        self.remove_this_computer_with(id, DandipostOptions::from_env)
            .await
    }

    /// [`Workspaces::remove_this_computer`], opening the workspace with
    /// `options` (tests).
    #[doc(hidden)]
    pub async fn remove_this_computer_with(
        &self,
        id: &str,
        options: impl Fn(&Path) -> DandipostOptions,
    ) -> Result<WorkspaceInfo> {
        let info = self.get(id)?;
        let dir = &info.path;
        {
            let Some(_lock) = SchedulerLock::try_acquire(dir)? else {
                return Err(Msg::WorkspaceRunningElsewhere {
                    name: info.name().to_string(),
                }
                .into());
            };
            let dandipost = Dandipost::open_with(dir, options(dir))?;
            dandipost.sync_leave().await?;
        }
        if info.is_default {
            self.empty_default(|dir| options(dir).secrets).await
        } else {
            self.erase(id, |dir| options(dir).secrets).await
        }
    }
}
