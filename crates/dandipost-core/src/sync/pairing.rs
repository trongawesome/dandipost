//! Turning sync on, and the one code another computer joins with
//! (`docs/CONTRACT.md`, "Sync"). The code holds everything there is to know:
//! whoever has it has the workspace.

use std::fmt;
use std::path::Path;

use base64::Engine;
use base64::alphabet;
use base64::engine::general_purpose::{GeneralPurpose, NO_PAD, URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::SyncKey;
use super::removal::keys_changed;
use super::schema::{set_state, state};
use crate::messages::Msg;
use crate::providers::Secrets;
use crate::relay::{cloudflare, sync as relay_sync};
use crate::workspace::{DEFAULT_WORKSPACE_ID, WorkspaceInfo, WorkspaceInput, Workspaces};
use crate::{Dandipost, DandipostOptions, Error, Result, db};

/// What a code starts with, before its version.
const PREFIX: &str = "dandipost-sync-";
/// The same, from a computer that still runs Posta.
const OLD_PREFIX: &str = "posta-sync-";
const VERSION: u32 = 1;
/// Letters at the end that tell a mistyped code.
const CHECK: usize = 4;
/// The first relay that can sync (`relay/worker.ts`).
const RELAY_VERSION: u64 = 9;

/// Everything another computer needs to join.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingCode {
    #[serde(rename = "u")]
    pub relay_url: String,
    #[serde(rename = "a")]
    pub auth_key: String,
    /// The relay is deployed with it, and any computer may update the relay.
    #[serde(rename = "d")]
    pub data_key: String,
    #[serde(rename = "t")]
    pub cf_token: String,
    #[serde(rename = "c")]
    pub cf_account_id: String,
    #[serde(rename = "i")]
    pub sync_id: String,
    #[serde(rename = "k", with = "key_text")]
    pub sync_key: SyncKey,
    /// The workspace's name here; the new computer uses it if it can.
    #[serde(rename = "n", default)]
    pub workspace: String,
}

mod key_text {
    use super::SyncKey;
    use serde::{Deserialize, Deserializer, Serializer, de::Error};

    pub(super) fn serialize<S: Serializer>(k: &SyncKey, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&k.to_text())
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<SyncKey, D::Error> {
        SyncKey::from_text(&String::deserialize(d)?).map_err(D::Error::custom)
    }
}

impl fmt::Debug for PairingCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PairingCode")
            .field("relay_url", &self.relay_url)
            .field("sync_id", &self.sync_id)
            .finish_non_exhaustive()
    }
}

fn check(body: &str) -> String {
    let sum = URL_SAFE_NO_PAD.encode(Sha256::digest(body.as_bytes()));
    sum[..CHECK].to_string()
}

impl PairingCode {
    pub fn encode(&self) -> String {
        let body = URL_SAFE_NO_PAD.encode(serde_json::to_vec(self).expect("json"));
        format!("{PREFIX}{VERSION}:{body}{}", check(&body))
    }

    pub fn decode(text: &str) -> Result<PairingCode> {
        // A long code gets wrapped on its way.
        let text: String = text.split_whitespace().collect();
        let (version, rest) = text
            .strip_prefix(PREFIX)
            .or_else(|| text.strip_prefix(OLD_PREFIX))
            .and_then(|t| t.split_once(':'))
            .and_then(|(v, rest)| Some((v.parse::<u32>().ok()?, rest)))
            .ok_or(Msg::PairingCodeOther)?;
        if version > VERSION {
            return Err(Msg::PairingCodeNewer.into());
        }
        let wrong = || Error::from(Msg::PairingCodeMistyped);
        if !rest.is_ascii() {
            return Err(wrong());
        }
        if cut_off(rest) {
            return Err(Msg::PairingCodeCutOff.into());
        }
        let (body, sum) = rest.split_at(rest.len().saturating_sub(CHECK));
        if check(body) != sum {
            return Err(wrong());
        }
        let json = URL_SAFE_NO_PAD.decode(body).map_err(|_| wrong())?;
        serde_json::from_slice(&json).map_err(|_| wrong())
    }
}

/// Whether `rest` is the beginning of a code: its text isn't finished, or a
/// part of the check at the end is missing.
fn cut_off(rest: &str) -> bool {
    let parsed = |body: &str| {
        let lenient = NO_PAD.with_decode_allow_trailing_bits(true);
        let whole = &body[..body.len() - usize::from(body.len() % 4 == 1)];
        let bytes = GeneralPurpose::new(&alphabet::URL_SAFE, lenient)
            .decode(whole)
            .ok()?;
        Some(serde_json::from_slice::<Value>(&bytes).map(|_| ()))
    };
    if matches!(parsed(rest), Some(Err(e)) if e.is_eof()) {
        return true;
    }
    (0..CHECK).any(|n| {
        let Some(at) = rest.len().checked_sub(n) else {
            return false;
        };
        let (body, sum) = rest.split_at(at);
        matches!(parsed(body), Some(Ok(()))) && check(body).starts_with(sum)
    })
}

/// This computer's name as its owner knows it, for the list of computers.
pub fn default_device_name() -> String {
    let said = |program: &str, args: &[&str]| {
        let out = std::process::Command::new(program)
            .args(args)
            .output()
            .ok()?;
        let name = String::from_utf8(out.stdout).ok()?.trim().to_string();
        (out.status.success() && !name.is_empty()).then_some(name)
    };
    let name = if cfg!(target_os = "macos") {
        said("scutil", &["--get", "ComputerName"])
    } else {
        None
    };
    name.or_else(|| said("hostname", &[]))
        .unwrap_or_else(|| "Dandipost".into())
}

fn clean_device_name(name: &str) -> String {
    let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    if name.is_empty() {
        return default_device_name();
    }
    name.chars().take(60).collect()
}

fn text(s: &Secrets, key: &str) -> String {
    s.get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

impl Dandipost {
    /// Starts syncing this workspace: makes its key and sends everything to
    /// the relay. Needs a relay that can sync, with the bucket for the
    /// pictures and videos. Returns the code for the other computers.
    pub async fn sync_turn_on(&self, device_name: &str) -> Result<PairingCode> {
        if self.sync_enabled()? {
            return self.sync_pairing_code().await;
        }
        if self.relay_endpoint().is_none() {
            return Err(Msg::SyncNeedsRelay.into());
        }
        if self.media_bucket().await?.is_none() {
            return Err(Msg::SyncNeedsBucket.into());
        }
        let status = self.relay_status().await?;
        let version = self.relay_version().await?;
        if !can_sync(version, status.bucket.as_deref()) {
            return Err(Msg::SyncNeedsRelayUpdate.into());
        }
        self.relay_sync_results_only().await;
        // The relay holds posts nobody has claimed: taken back, they are
        // handed over again under a claim.
        let sync_id = crate::oauth::random_hex(6);
        let name = clean_device_name(device_name);
        let busy = {
            let _relay = self.relay_locks().await;
            let busy = self.relay_take_plans_back().await? + self.sending_count()?;
            if busy == 0 {
                self.sync_attach(&sync_id, &SyncKey::generate(), &name, true)
                    .await?;
            }
            busy
        };
        self.inner.notify.notify_one();
        if busy > 0 {
            return Err(Msg::SyncWhileSending.into());
        }
        // The scheduler goes on with it if this fails.
        if let Err(e) = self.sync_turn().await {
            tracing::info!("sync: turned on, nothing sent yet: {e}");
        }
        self.sync_pairing_code().await
    }

    /// The version of the relay that answers now.
    async fn relay_version(&self) -> Result<u64> {
        let v = self
            .relay_call("/v1/ping", &json!({}))
            .await
            .map_err(|e| Error::Invalid(e.to_string()))?;
        Ok(v["version"].as_u64().unwrap_or_default())
    }

    /// The code another computer joins this workspace with.
    pub async fn sync_pairing_code(&self) -> Result<PairingCode> {
        let Some(s) = self.sync_session()? else {
            return Err(Msg::SyncIsOff.into());
        };
        self.sync_removal_finished()?;
        let secrets = &self.inner.secrets;
        let relay = secrets
            .get(relay_sync::RELAY_KEY)?
            .ok_or(Msg::RelayNotSetUp)?;
        let cf = secrets.get(cloudflare::CF_KEY)?.unwrap_or_default();
        Ok(PairingCode {
            relay_url: text(&relay, "url"),
            auth_key: text(&relay, "authKey"),
            data_key: text(&relay, "dataKey"),
            cf_token: text(&cf, "token"),
            cf_account_id: text(&cf, "accountId"),
            sync_id: s.sync_id,
            sync_key: s.key,
            workspace: Workspaces::name_of(&self.data_dir()).unwrap_or_default(),
        })
    }

    /// Everything of the workspace `code` is for, into this empty one.
    async fn sync_join(&self, code: &PairingCode, device_name: &str) -> Result<()> {
        self.relay_attach(&code.relay_url, &code.auth_key, &code.data_key)
            .await?;
        if !code.cf_token.is_empty() {
            self.save_cloudflare_token(&code.cf_token, &code.cf_account_id)?;
        }
        let ping = self.relay_call("/v1/ping", &json!({})).await;
        let version = match ping {
            Ok(v) => v["version"].as_u64().unwrap_or_default(),
            Err(e) if e.is_refusal() => return Err(Msg::PairingCodeOld.into()),
            Err(e) => return Err(Error::Invalid(e.to_string())),
        };
        self.sync_attach(
            &code.sync_id,
            &code.sync_key,
            &clean_device_name(device_name),
            false,
        )
        .await?;
        self.sync_turn().await?;
        if self.sync_others()?.is_empty() {
            return Err(Msg::PairingCodeOld.into());
        }
        // The bucket came with the rest.
        let bucket = self.media_bucket().await?.map(|b| b.bucket);
        self.relay_record_joined(version as u32, bucket.as_deref())
    }

    /// The code of a workspace that is here already: takes the keys that
    /// changed. `false`: none did.
    async fn sync_renew(&self, code: &PairingCode) -> Result<bool> {
        let secrets = &self.inner.secrets;
        let relay = secrets.get(relay_sync::RELAY_KEY)?.unwrap_or_default();
        let cf = secrets.get(cloudflare::CF_KEY)?.unwrap_or_default();
        let removed = self.sync_was_removed()?;
        let same_token = code.cf_token.is_empty() || text(&cf, "token") == code.cf_token;
        if !removed
            && same_token
            && text(&relay, "url") == code.relay_url
            && text(&relay, "authKey") == code.auth_key
            && text(&relay, "dataKey") == code.data_key
            && self.sync_session()?.is_some_and(|s| s.key == code.sync_key)
        {
            return Ok(false);
        }
        self.relay_check_key(&code.relay_url, &code.auth_key)
            .await?;
        {
            let _relay = self.relay_locks().await;
            let _one = self.sync_locks().await;
            self.relay_attach(&code.relay_url, &code.auth_key, &code.data_key)
                .await?;
            if !same_token {
                self.save_cloudflare_token(&code.cf_token, &code.cf_account_id)?;
            }
            self.sync_save_key(&code.sync_key, &[])?;
            self.db(|c| {
                let tx = db::write_tx(c)?;
                keys_changed(&tx)?;
                // Files the others don't know of yet are sealed with the
                // key from before.
                tx.execute(
                    "UPDATE sync_media SET bucket = NULL WHERE media_id IN \
                       (SELECT id FROM sync_outbox WHERE kind = 'media')",
                    [],
                )?;
                tx.execute("DELETE FROM sync_state WHERE key = 'stopped'", [])?;
                if removed {
                    // The relay is told of this computer as of a new one, and
                    // what was deleted since goes here too.
                    tx.execute("DELETE FROM sync_state WHERE key = 'store'", [])?;
                    set_state(&tx, "resync", "1")?;
                }
                tx.commit()?;
                Ok(())
            })?;
        }
        self.changed();
        if let Err(e) = self.sync_turn().await {
            tracing::info!("sync: new keys, nothing exchanged yet: {e}");
        }
        Ok(true)
    }

    /// Joining didn't work: the relay forgets this computer again.
    async fn sync_unjoin(&self) {
        if let Ok(Some(s)) = self.sync_session()
            && let Err(e) = self.sync_forget_device(&s.device).await
        {
            tracing::info!("sync: joining was undone, the relay still lists it: {e}");
        }
    }
}

/// Whether a relay of this version, with this bucket bound, can sync.
fn can_sync(version: u64, bucket: Option<&str>) -> bool {
    version >= RELAY_VERSION && bucket.is_some()
}

/// The workspace a data folder syncs as.
pub(crate) fn synced_as(dir: &Path) -> Option<String> {
    let path = db::file_in(dir);
    if !path.exists() {
        return None;
    }
    state(&db::open(&path).ok()?, "sync_id").ok()?
}

impl Workspaces {
    /// Joins the workspace a pairing code is for: a new workspace here, with
    /// everything in it. The workspaces that are here are left alone. It
    /// does not become current. If the workspace is here already, it takes
    /// the code's keys where they changed, and stays the one it is.
    pub async fn join_synced(
        &self,
        code: &PairingCode,
        device_name: &str,
    ) -> Result<WorkspaceInfo> {
        self.join_synced_with(code, device_name, DandipostOptions::from_env)
            .await
    }

    /// [`Workspaces::join_synced`], opening the new workspace with
    /// `options` (tests).
    #[doc(hidden)]
    pub async fn join_synced_with(
        &self,
        code: &PairingCode,
        device_name: &str,
        options: impl Fn(&Path) -> DandipostOptions,
    ) -> Result<WorkspaceInfo> {
        let all = self.list()?;
        if let Some(w) = all
            .iter()
            .find(|w| synced_as(&w.path).as_deref() == Some(&code.sync_id))
        {
            let dandipost = Dandipost::open_with(&w.path, options(&w.path))?;
            if dandipost.sync_renew(code).await? {
                return Ok(w.clone());
            }
            return Err(Msg::AlreadyJoined {
                name: w.name().to_string(),
            }
            .into());
        }
        let new = self.create(WorkspaceInput {
            name: free_name(&all, &code.workspace),
            color: None,
            emoji: None,
        })?;
        let joined = match Dandipost::open_with(&new.path, options(&new.path)) {
            Ok(dandipost) => {
                let joined = dandipost.sync_join(code, device_name).await;
                if joined.is_err() {
                    dandipost.sync_unjoin().await;
                }
                joined
            }
            Err(e) => Err(e),
        };
        if let Err(e) = joined {
            // Nothing half-done stays behind.
            if let Err(e) = self.erase(new.id(), |dir| options(dir).secrets).await {
                tracing::warn!("sync: the workspace of a failed join is still here: {e}");
            }
            return Err(e);
        }
        Ok(new)
    }

    /// The name of the workspace in folder `dir`, unless nobody named it.
    fn name_of(dir: &Path) -> Option<String> {
        let id = crate::workspace::folder_workspace_name(dir);
        let root = match &id {
            Some(_) => dir.parent()?.parent()?,
            None => dir,
        };
        let id = id.as_deref().unwrap_or(DEFAULT_WORKSPACE_ID);
        let name = Workspaces::at(root).get(id).ok()?.name().to_string();
        (name != crate::workspace::DEFAULT_WORKSPACE_NAME).then_some(name)
    }
}

/// `name`, or with a number behind it when a workspace here has it.
fn free_name(all: &[WorkspaceInfo], name: &str) -> String {
    let name = match name.trim() {
        "" => "Synced workspace",
        n => n,
    };
    let taken = |n: &str| {
        all.iter()
            .any(|w| w.name().to_lowercase() == n.to_lowercase())
    };
    if !taken(name) {
        return name.into();
    }
    let short: String = name
        .chars()
        .take(crate::workspace::MAX_NAME_CHARS - 4)
        .collect();
    (2..)
        .map(|n| format!("{} {n}", short.trim()))
        .find(|n| !taken(n))
        .expect("a free number")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_older_relay_cant_sync() {
        assert!(can_sync(9, Some("media")) && can_sync(10, Some("media")));
        assert!(!can_sync(8, Some("media")) && !can_sync(9, None));
    }
}
