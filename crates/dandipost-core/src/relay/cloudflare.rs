//! Deploying, updating, checking and removing the relay in the person's own
//! Cloudflare account through Cloudflare's API (no wrangler). The API token
//! is kept only in the secret store (the OS keychain), used only here, and
//! never sent to the relay (`docs/CONTRACT.md`, "Dandipost Relay").
//!
//! What is created: one Worker script `dandipost-relay` (the embedded
//! `relay/worker.js`) with a Durable Object class `PostaRelay` (SQLite
//! storage, the free plan's kind), two secrets, a plain-text version, an
//! optional R2 binding to the person's existing media bucket, a cron
//! trigger `* * * * *`, and its `workers.dev` address (and, only when the
//! account has none yet, the account's `workers.dev` subdomain).

use std::time::Duration;

use base64::Engine as _;
use chrono::{DateTime, Utc};
use rusqlite::params;
use serde::Serialize;
use serde_json::{Value, json};

use super::client::{self, RelayError};
use super::sync::{AUTO_SETTING, LAST_CONTACT_SETTING, LAST_PROBLEM_SETTING, RELAY_KEY};
use super::{RELAY_VERSION, WORKER_JS};
use crate::db;
use crate::messages::Msg;
use crate::{Dandipost, Error, Result};

/// Cloudflare's API.
pub const CF_API: &str = "https://api.cloudflare.com/client/v4";
/// The Worker's name in the person's account.
pub const SCRIPT: &str = "dandipost-relay";
/// Its name when the app was called Posta. Such a relay keeps it: another
/// name would be another Worker, without the posts and sync data it holds.
pub const OLD_SCRIPT: &str = "posta-relay";
/// In the relay's secret: a key the relay is being given.
const NEXT_KEY: &str = "nextAuthKey";
/// Secret-store entry of the Cloudflare token: `token`, `accountId`, `api`.
pub const CF_KEY: &str = "relay-cloudflare";
/// Setting: what was deployed (JSON: version, accountName, bucket, at).
pub const DEPLOYED_SETTING: &str = "relay.deployed";
/// Cron schedule: every minute (UTC).
pub const CRON: &str = "* * * * *";
const COMPATIBILITY_DATE: &str = "2025-09-01";
/// The free plan's Durable Object requests per day.
pub const FREE_REQUESTS_PER_DAY: u64 = 100_000;
/// The free plan's Durable Object rows written per day.
pub const FREE_ROWS_WRITTEN_PER_DAY: u64 = 100_000;
/// Rows a comment check writes at the relay (its claim, the seen comments
/// and the record).
const ROWS_PER_REPLY_CHECK: u64 = 3;
/// Requests to the relay a held file is counted for in the daily estimate.
const MEDIA_FETCHES_PER_FILE: u64 = 5;

/// The token's permissions, as the dashboard names them.
pub const TOKEN_PERMISSIONS: &[&str] = &[
    "Account · Workers Scripts · Edit",
    "Account · Account Settings · Read",
];

/// The dashboard's "create token" page with the permissions filled in
/// (https://developers.cloudflare.com/fundamentals/api/how-to/account-owned-token-template/).
pub fn token_url() -> String {
    let groups = json!([
        {"key": "workers_scripts", "type": "edit"},
        {"key": "account_settings", "type": "read"},
    ])
    .to_string();
    let enc = |s: &str| {
        percent_encoding::utf8_percent_encode(s, percent_encoding::NON_ALPHANUMERIC).to_string()
    };
    format!(
        "https://dash.cloudflare.com/profile/api-tokens?permissionGroupKeys={}&accountId=*&zoneId=all&name={}",
        enc(&groups),
        enc("Dandipost Relay")
    )
}

/// The setup steps, for people and for assistants.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SetupGuide {
    pub privacy: String,
    pub steps: Vec<String>,
    pub token_url: String,
    pub permissions: Vec<String>,
    pub free_plan: String,
}

pub fn setup_guide() -> SetupGuide {
    SetupGuide {
        privacy: "Your relay is a small program that runs in your own Cloudflare account, not on a Dandipost server: \
                  Dandipost puts there only the posts you schedule for when this computer is off and the sign-ins \
                  needed to send them, encrypted. Pictures and videos of those posts go to your own R2 media \
                  bucket, if it is in the same account, and are deleted once the post is out. Nobody else, \
                  including Dandipost's makers, can read them, and removing the relay deletes all of it."
            .into(),
        steps: vec![
            "Sign in to Cloudflare at dash.cloudflare.com, or create a free account.".into(),
            "Open the token link below. It fills in what Dandipost needs.".into(),
            "Check that the permissions read \"Workers Scripts: Edit\" and \"Account Settings: Read\", then choose Continue to summary and Create Token.".into(),
            "Copy the token, paste it into Dandipost, and choose Set up relay.".into(),
        ],
        token_url: token_url(),
        permissions: TOKEN_PERMISSIONS.iter().map(|s| s.to_string()).collect(),
        free_plan: "Cloudflare's free plan is enough: the relay wakes once a minute and uses a few thousand \
                    of the 100,000 requests a day the free plan allows. Each picture or video it holds adds a few \
                    requests when the platform fetches it; waiting for a platform to process a video adds none."
            .into(),
    }
}

/// The relay as Dandipost sees it.
#[derive(Debug, Clone, Default, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RelayStatus {
    pub set_up: bool,
    pub url: Option<String>,
    pub auto: bool,
    /// The version deployed, and the one this Dandipost carries.
    pub deployed_version: Option<u32>,
    pub bundled_version: u32,
    pub update_available: bool,
    pub account_name: Option<String>,
    /// The R2 bucket bound to it (the media bucket), if any.
    pub bucket: Option<String>,
    pub last_contact: Option<DateTime<Utc>>,
    pub last_problem: Option<String>,
    /// Posts the relay holds (threads count each post).
    pub posts_held: u64,
    /// The relay's own view, when it answered just now (`relay_check`).
    pub relay: Option<Value>,
    pub next_run: Option<String>,
    /// About how many of the free plan's daily requests it uses.
    pub daily_requests_estimate: u64,
    pub free_requests_per_day: u64,
    /// Channels whose comments the relay answers (0.24).
    pub reply_channels: u64,
    /// Their comment checks a day (one read each, inside the cron runs:
    /// subrequests of a run, not requests of the day).
    pub reply_checks_per_day: u64,
    /// About how many storage rows the relay writes a day, and the free
    /// plan's daily allowance.
    pub daily_rows_written_estimate: u64,
    pub free_rows_written_per_day: u64,
}

/// What `relay_check` found.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RelayCheck {
    pub ok: bool,
    pub reached: bool,
    pub self_test: bool,
    pub problem: Option<String>,
    pub status: RelayStatus,
}

/// What "Forget this relay" did (`relay_forget`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RelayForget {
    /// The relay answered and was removed the normal way: nothing forced.
    pub removed: bool,
    /// Why the normal removal did not work, when it was tried.
    pub problem: Option<String>,
    /// The Worker was deleted from the Cloudflare account, so it sends
    /// nothing more. When false it may still be running.
    pub worker_deleted: bool,
    /// Posts back here as scheduled (their time is more than an hour away).
    pub scheduled: usize,
    /// Posts back here needing review (their time had passed or was within
    /// the hour: the relay may have sent them).
    pub needs_review: usize,
    /// Channels whose comment replies this computer answers again.
    pub reply_channels: usize,
    /// Replies the relay had and never reported finished: unknown.
    pub replies_unknown: usize,
}

struct Cf {
    http: reqwest::Client,
    api: String,
    token: String,
    /// The Worker's name: [`SCRIPT`], or [`OLD_SCRIPT`] for a relay from then.
    script: &'static str,
}

fn cf_problem(v: &Value, status: u16) -> String {
    let errs: Vec<String> = v["errors"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|e| {
            format!(
                "{} ({})",
                e["message"].as_str().unwrap_or("error"),
                e["code"].as_i64().unwrap_or(0)
            )
        })
        .collect();
    if errs.is_empty() {
        format!("HTTP {status}")
    } else {
        errs.join("; ")
    }
}

fn has_code(v: &Value, codes: &[i64]) -> bool {
    v["errors"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|e| e["code"].as_i64().is_some_and(|c| codes.contains(&c)))
}

impl Cf {
    fn new(api: &str, token: &str) -> Self {
        Self {
            http: reqwest::Client::builder()
                .timeout(Duration::from_secs(60))
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .unwrap_or_default(),
            api: api.trim_end_matches('/').to_string(),
            token: token.trim().to_string(),
            script: SCRIPT,
        }
    }

    /// For the relay at `url`, whose address begins with the Worker's name.
    fn at(mut self, url: Option<&str>) -> Self {
        let old = format!("https://{OLD_SCRIPT}.");
        if url.is_some_and(|u| u.starts_with(&old)) {
            self.script = OLD_SCRIPT;
        }
        self
    }

    /// One call: `(status, body)`, the body Cloudflare's envelope.
    async fn call(&self, rb: reqwest::RequestBuilder) -> Result<(u16, Value)> {
        let resp = rb.bearer_auth(&self.token).send().await.map_err(|e| {
            Error::Invalid(
                Msg::CloudflareFailed {
                    detail: e.to_string().into(),
                }
                .into(),
            )
        })?;
        let status = resp.status().as_u16();
        let v: Value = resp.json().await.unwrap_or(Value::Null);
        Ok((status, v))
    }

    async fn get(&self, path: &str) -> Result<(u16, Value)> {
        self.call(self.http.get(format!("{}{path}", self.api)))
            .await
    }

    /// A call that must succeed.
    async fn ok(&self, rb: reqwest::RequestBuilder, what: &str) -> Result<Value> {
        let (status, v) = self.call(rb).await?;
        if v["success"] == true {
            return Ok(v["result"].clone());
        }
        if status == 401 || status == 403 || has_code(&v, &[9109, 10000, 1000]) {
            return Err(Msg::CloudflareNeedsPermission {
                detail: format!("{what}: {}", cf_problem(&v, status)).into(),
            }
            .into());
        }
        Err(Msg::CloudflareFailed {
            detail: format!("{what}: {}", cf_problem(&v, status)).into(),
        }
        .into())
    }

    /// The token is active; the account it can use.
    async fn account(&self, wanted: Option<&str>) -> Result<(String, String)> {
        let (status, v) = self.get("/user/tokens/verify").await?;
        let user_ok = v["success"] == true && v["result"]["status"] == "active";
        let accounts = self
            .ok(
                self.http.get(format!("{}/accounts?per_page=50", self.api)),
                "listing accounts",
            )
            .await
            .map_err(|e| {
                if user_ok {
                    e
                } else {
                    Msg::CloudflareTokenRejected.into()
                }
            })?;
        let list: Vec<(String, String)> = accounts
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|a| {
                Some((
                    a["id"].as_str()?.to_string(),
                    a["name"].as_str().unwrap_or("").to_string(),
                ))
            })
            .collect();
        let chosen = match wanted {
            Some(id) => list.iter().find(|a| a.0 == id).cloned(),
            None if list.len() == 1 => list.first().cloned(),
            None if list.is_empty() => None,
            None => {
                return Err(Msg::CloudflareManyAccounts {
                    names: list
                        .iter()
                        .map(|a| format!("{} ({})", a.1, a.0))
                        .collect::<Vec<_>>()
                        .join(", "),
                }
                .into());
            }
        };
        let Some(acc) = chosen else {
            return Err(Msg::CloudflareTokenRejected.into());
        };
        if !user_ok {
            // An account-owned token.
            let (s2, v2) = self
                .get(&format!("/accounts/{}/tokens/verify", acc.0))
                .await?;
            if !(v2["success"] == true && v2["result"]["status"] == "active") {
                tracing::info!(
                    "cloudflare token verify: {} / {}",
                    cf_problem(&v, status),
                    cf_problem(&v2, s2)
                );
                return Err(Msg::CloudflareTokenRejected.into());
            }
        }
        Ok(acc)
    }

    /// The account's `workers.dev` subdomain, made when there is none.
    async fn subdomain(&self, account: &str) -> Result<String> {
        let (status, v) = self
            .get(&format!("/accounts/{account}/workers/subdomain"))
            .await?;
        if v["success"] == true
            && let Some(s) = v["result"]["subdomain"].as_str()
        {
            return Ok(s.to_string());
        }
        if status == 401 || status == 403 {
            return Err(Msg::CloudflareNeedsPermission {
                detail: format!(
                    "reading the workers.dev address: {}",
                    cf_problem(&v, status)
                )
                .into(),
            }
            .into());
        }
        let name = format!("dandipost-{}", crate::oauth::random_hex(4));
        let r = self
            .ok(
                self.http
                    .put(format!("{}/accounts/{account}/workers/subdomain", self.api))
                    .json(&json!({ "subdomain": name })),
                "creating a workers.dev address",
            )
            .await?;
        Ok(r["subdomain"].as_str().unwrap_or(&name).to_string())
    }

    async fn script_exists(&self, account: &str) -> Result<bool> {
        let script = self.script;
        let (status, v) = self
            .get(&format!(
                "/accounts/{account}/workers/scripts/{script}/settings"
            ))
            .await?;
        Ok(status == 200 && v["success"] == true)
    }

    /// Uploads the Worker with its bindings; the Durable Object class is
    /// created on the first upload.
    async fn upload(
        &self,
        account: &str,
        first: bool,
        keys: (&str, &str),
        bucket: Option<&str>,
    ) -> Result<()> {
        let script = self.script;
        let mut bindings = vec![
            json!({"type": "durable_object_namespace", "name": "RELAY", "class_name": "PostaRelay"}),
            json!({"type": "secret_text", "name": "POSTA_RELAY_AUTH_KEY", "text": keys.0}),
            json!({"type": "secret_text", "name": "POSTA_RELAY_DATA_KEY", "text": keys.1}),
            json!({"type": "plain_text", "name": "POSTA_RELAY_VERSION", "text": RELAY_VERSION.to_string()}),
        ];
        if let Some(b) = bucket {
            bindings.push(json!({"type": "r2_bucket", "name": "MEDIA", "bucket_name": b}));
        }
        let mut metadata = json!({
            "main_module": "worker.js",
            "compatibility_date": COMPATIBILITY_DATE,
            "bindings": bindings,
        });
        if first {
            metadata["migrations"] = json!({"new_tag": "v1", "new_sqlite_classes": ["PostaRelay"]});
        }
        let form = reqwest::multipart::Form::new()
            .part(
                "metadata",
                reqwest::multipart::Part::text(metadata.to_string())
                    .mime_str("application/json")
                    .expect("mime"),
            )
            .part(
                "worker.js",
                reqwest::multipart::Part::text(WORKER_JS)
                    .file_name("worker.js")
                    .mime_str("application/javascript+module")
                    .expect("mime"),
            );
        self.ok(
            self.http
                .put(format!(
                    "{}/accounts/{account}/workers/scripts/{script}",
                    self.api
                ))
                .multipart(form),
            "uploading the relay",
        )
        .await?;
        self.set_schedule(account).await?;
        self.ok(
            self.http
                .post(format!(
                    "{}/accounts/{account}/workers/scripts/{script}/subdomain",
                    self.api
                ))
                .json(&json!({ "enabled": true, "previews_enabled": false })),
            "turning on its workers.dev address",
        )
        .await?;
        Ok(())
    }

    async fn set_schedule(&self, account: &str) -> Result<()> {
        let script = self.script;
        self.ok(
            self.http
                .put(format!(
                    "{}/accounts/{account}/workers/scripts/{script}/schedules",
                    self.api
                ))
                .json(&json!([{ "cron": CRON }])),
            "setting its schedule",
        )
        .await?;
        Ok(())
    }

    /// Whether the token still works, if Cloudflare says so.
    async fn works(&self, account: &str) -> Option<bool> {
        let own = format!("/accounts/{account}/tokens/verify");
        for path in ["/user/tokens/verify", &own] {
            let (status, v) = self.get(path).await.ok()?;
            if v["success"] == true {
                return Some(v["result"]["status"] == "active");
            }
            // An account's token isn't a user's.
            if !matches!(status, 400 | 401 | 403 | 404) {
                return None;
            }
        }
        Some(false)
    }

    async fn delete(&self, account: &str) -> Result<()> {
        let script = self.script;
        let (status, v) = self
            .call(self.http.delete(format!(
                "{}/accounts/{account}/workers/scripts/{script}?force=true",
                self.api
            )))
            .await?;
        // Already gone counts as removed.
        if v["success"] == true || status == 404 || has_code(&v, &[10007]) {
            return Ok(());
        }
        Err(Msg::CloudflareFailed {
            detail: format!("removing the relay: {}", cf_problem(&v, status)).into(),
        }
        .into())
    }
}

fn new_key() -> String {
    let bytes = hex::decode(crate::oauth::random_hex(32)).expect("hex");
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

impl Dandipost {
    /// The person's media bucket when it is an R2 bucket in `account`.
    async fn relay_bucket(&self, account: &str) -> Option<String> {
        let b = self.media_bucket().await.ok().flatten()?;
        b.endpoint
            .contains(&format!("{account}.r2.cloudflarestorage.com"))
            .then_some(b.bucket)
    }

    fn relay_cf(&self) -> Result<(Cf, String)> {
        let s = self
            .inner
            .secrets
            .get(CF_KEY)?
            .ok_or_else(|| Error::Invalid(Msg::RelayNotSetUp.into()))?;
        let token = s.get("token").and_then(Value::as_str).unwrap_or_default();
        let account = s
            .get("accountId")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let api = s.get("api").and_then(Value::as_str).unwrap_or(CF_API);
        let relay = self.inner.secrets.get(RELAY_KEY)?.unwrap_or_default();
        let url = relay.get("url").and_then(Value::as_str);
        Ok((Cf::new(api, token).at(url), account.to_string()))
    }

    /// Sets up the relay with a Cloudflare API token: checks it, deploys
    /// the Worker with new keys, and tests it. `account_id` picks one when
    /// the token can use several accounts. A relay that is there already and
    /// isn't this workspace's is only replaced with `replace`: whoever uses
    /// it can't any more.
    pub async fn relay_connect(
        &self,
        token: &str,
        account_id: Option<&str>,
        replace: bool,
    ) -> Result<RelayStatus> {
        self.relay_connect_with(CF_API, token, account_id, replace, None)
            .await
    }

    /// [`Dandipost::relay_connect`] against another API address, with the
    /// relay at `relay_url` instead of its `workers.dev` address (tests).
    #[doc(hidden)]
    pub async fn relay_connect_with(
        &self,
        api: &str,
        token: &str,
        account_id: Option<&str>,
        replace: bool,
        relay_url: Option<&str>,
    ) -> Result<RelayStatus> {
        let mut cf = Cf::new(api, token);
        let (account, account_name) = cf.account(account_id).await?;
        let mut there = cf.script_exists(&account).await?;
        if !there {
            // One from Posta keeps its name, and with it what it holds.
            cf.script = OLD_SCRIPT;
            there = cf.script_exists(&account).await?;
            if !there {
                cf.script = SCRIPT;
            }
        }
        if there && !replace && !self.relay_is_ours(&account)? {
            return Err(Msg::RelayInUse.into());
        }
        let sub = cf.subdomain(&account).await?;
        // Keys: the ones already in use (setting up again keeps the posts
        // it holds readable), else new.
        let old = self.inner.secrets.get(RELAY_KEY)?.unwrap_or_default();
        let auth = old
            .get("authKey")
            .and_then(Value::as_str)
            .map(String::from)
            .unwrap_or_else(new_key);
        let data = old
            .get("dataKey")
            .and_then(Value::as_str)
            .map(String::from)
            .unwrap_or_else(new_key);
        let bucket = self.relay_bucket(&account).await;
        cf.upload(&account, !there, (&auth, &data), bucket.as_deref())
            .await?;
        self.save_cloudflare(api, token, &account)?;
        let url = relay_url
            .map(String::from)
            .unwrap_or_else(|| format!("https://{}.{sub}.workers.dev", cf.script));
        self.relay_attach(&url, &auth, &data).await?;
        self.relay_record_deploy(&account_name, bucket.as_deref())?;
        self.relay_self_test().await?;
        self.relay_status().await
    }

    /// Whether this workspace has the keys of the relay in `account`.
    fn relay_is_ours(&self, account: &str) -> Result<bool> {
        let keys = self.inner.secrets.get(RELAY_KEY)?.unwrap_or_default();
        let cf = self.inner.secrets.get(CF_KEY)?.unwrap_or_default();
        let theirs = cf.get("accountId").and_then(Value::as_str);
        Ok(keys.contains_key("authKey") && theirs.is_none_or(|a| a == account))
    }

    fn save_cloudflare(&self, api: &str, token: &str, account: &str) -> Result<()> {
        let mut s = crate::providers::Secrets::new();
        s.insert("token".into(), json!(token.trim()));
        s.insert("accountId".into(), json!(account));
        s.insert("api".into(), json!(api));
        self.inner.secrets.set(CF_KEY, &s)
    }

    /// The token that came with a pairing code.
    pub(crate) fn save_cloudflare_token(&self, token: &str, account: &str) -> Result<()> {
        let saved = self.inner.secrets.get(CF_KEY)?.unwrap_or_default();
        let api = saved.get("api").and_then(Value::as_str).unwrap_or(CF_API);
        self.save_cloudflare(api, token, account)
    }

    /// Uses another token, after trying it. `keep_old`: whether the one
    /// before still works is shown until [`Self::relay_forget_old_token`].
    pub(crate) async fn relay_set_token(&self, token: &str, keep_old: bool) -> Result<()> {
        let token = token.trim();
        if token.is_empty() {
            return Err(Msg::CloudflareTokenRejected.into());
        }
        let (now, account) = self.relay_cf()?;
        if token == now.token {
            return Err(Msg::CloudflareTokenSame.into());
        }
        let mut cf = Cf::new(&now.api, token);
        cf.script = now.script;
        cf.account(Some(&account)).await?;
        // Whether it may change the relay: this changes nothing.
        cf.set_schedule(&account).await?;
        let mut s = self.inner.secrets.get(CF_KEY)?.unwrap_or_default();
        s.insert("token".into(), json!(token));
        if keep_old {
            s.entry("old").or_insert_with(|| json!(now.token));
        }
        self.inner.secrets.set(CF_KEY, &s)?;
        self.changed();
        Ok(())
    }

    /// Whether there is a new token, and whether the one a lost computer
    /// has still works (`None`: Cloudflare didn't say).
    pub(crate) async fn relay_old_token(&self) -> Result<(bool, Option<bool>)> {
        let Ok((mut cf, account)) = self.relay_cf() else {
            return Ok((false, None));
        };
        let s = self.inner.secrets.get(CF_KEY)?.unwrap_or_default();
        let old = s.get("old").and_then(Value::as_str);
        if let Some(old) = old {
            cf.token = old.to_string();
        }
        Ok((old.is_some(), cf.works(&account).await))
    }

    pub(crate) fn relay_forget_old_token(&self) -> Result<()> {
        if let Some(mut s) = self.inner.secrets.get(CF_KEY)?
            && s.remove("old").is_some()
        {
            self.inner.secrets.set(CF_KEY, &s)?;
        }
        Ok(())
    }

    /// Whether the relay at `url` takes this key.
    pub(crate) async fn relay_check_key(&self, url: &str, auth_key: &str) -> Result<()> {
        match self.relay_ping_with(url, auth_key).await {
            Ok(_) => Ok(()),
            Err(e) if e.is_refusal() => Err(Msg::PairingCodeOld.into()),
            Err(e) => Err(Error::Invalid(e.to_string())),
        }
    }

    async fn relay_ping_with(
        &self,
        url: &str,
        auth_key: &str,
    ) -> std::result::Result<Value, RelayError> {
        let ep = client::RelayEndpoint {
            url: url.trim_end_matches('/').to_string(),
            auth_key: base64::engine::general_purpose::STANDARD
                .decode(auth_key)
                .unwrap_or_default(),
        };
        let http = client::http_client();
        client::call(&http, &ep, "/v1/ping", &json!({}), self.now()).await
    }

    /// Gives the relay a new key: whoever has the one before can't use it
    /// any more. The new one is saved first, so that it isn't lost if
    /// anything stops here ([`Self::relay_adopt_next_key`]).
    pub(crate) async fn relay_new_auth_key(&self) -> Result<()> {
        let (cf, account) = self.relay_cf()?;
        let (_, name) = cf.account(Some(&account)).await?;
        let mut s = self
            .inner
            .secrets
            .get(RELAY_KEY)?
            .ok_or(Msg::RelayNotSetUp)?;
        let part = |s: &crate::providers::Secrets, k: &str| {
            s.get(k)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string()
        };
        let next = match part(&s, NEXT_KEY) {
            n if n.is_empty() => new_key(),
            n => n,
        };
        s.insert(NEXT_KEY.into(), json!(next));
        self.inner.secrets.set(RELAY_KEY, &s)?;
        let first = !cf.script_exists(&account).await?;
        let bucket = self.relay_bucket(&account).await;
        let data = part(&s, "dataKey");
        let sent = cf
            .upload(&account, first, (&next, &data), bucket.as_deref())
            .await;
        if sent.is_ok() {
            self.relay_record_deploy(&name, bucket.as_deref())?;
        }
        // Cloudflare takes a few seconds to use it everywhere.
        let waits: &[u64] = if sent.is_ok() {
            &[0, 1, 2, 4, 8, 15]
        } else {
            &[0]
        };
        for wait in waits {
            tokio::time::sleep(Duration::from_secs(*wait)).await;
            if self.relay_adopt_next_key().await? {
                return Ok(());
            }
        }
        sent?;
        Err(Msg::RelayKeyNotTaken.into())
    }

    /// Uses the key the relay was being given, if it has it by now.
    pub(crate) async fn relay_adopt_next_key(&self) -> Result<bool> {
        let secrets = &self.inner.secrets;
        let Some(mut s) = secrets.get(RELAY_KEY)? else {
            return Ok(false);
        };
        let (Some(url), Some(next)) = (
            s.get("url").and_then(Value::as_str),
            s.get(NEXT_KEY).and_then(Value::as_str).map(String::from),
        ) else {
            return Ok(false);
        };
        if self.relay_ping_with(url, &next).await.is_err() {
            return Ok(false);
        }
        s.insert("authKey".into(), json!(next));
        s.remove(NEXT_KEY);
        secrets.set(RELAY_KEY, &s)?;
        self.changed();
        Ok(true)
    }

    /// Refuses to go on with a relay that a newer Dandipost deployed: this one
    /// would put an older version in its place. One that doesn't answer may
    /// need just that.
    pub(crate) async fn relay_not_newer(&self) -> Result<()> {
        match self.relay_call("/v1/ping", &json!({})).await {
            Ok(v) if v["version"].as_u64() > Some(RELAY_VERSION.into()) => {
                Err(Msg::RelayNewer.into())
            }
            _ => Ok(()),
        }
    }

    /// Everything the relay holds comes back to this computer: posts,
    /// comment replies and sign-ins. Refused while it is sending something.
    pub(crate) async fn relay_all_home(&self) -> Result<()> {
        // Results first, so nothing finished is lost.
        self.relay_sync_results_only().await;
        let started = self.relay_take_back_all().await?;
        if started > 0 {
            return Err(Msg::RelayStillRunning { count: started }.into());
        }
        let leased: Vec<String> = self.db(|c| {
            let mut st = c.prepare("SELECT channel_id FROM relay_leases WHERE owner = 'relay'")?;
            let v = st
                .query_map([], |r| r.get(0))?
                .collect::<rusqlite::Result<Vec<String>>>()?;
            Ok(v)
        })?;
        for ch in leased {
            let _g = self.refresh_lock(&ch).lock_owned().await;
            let _f = self.refresh_file_lock(&ch).await;
            self.relay_reclaim_lease(&ch, false)
                .await
                .map_err(Error::Invalid)?;
        }
        Ok(())
    }

    /// Whether something was handed over since. The caller holds the relay
    /// lock.
    pub(crate) fn relay_has_something(&self) -> Result<bool> {
        self.db(|c| {
            Ok(c.query_row(
                "SELECT EXISTS (SELECT 1 FROM posts WHERE handed_off = 2) \
                   OR EXISTS (SELECT 1 FROM relay_leases WHERE owner = 'relay')",
                [],
                |r| r.get(0),
            )?)
        })
    }

    /// The relay of a workspace this computer joined.
    pub(crate) fn relay_record_joined(&self, version: u32, bucket: Option<&str>) -> Result<()> {
        self.relay_record_deploy_of(None, bucket, version)
    }

    /// Records a deploy of this Dandipost's Worker with `bucket` bound, without
    /// Cloudflare (tests that run the Worker themselves).
    #[doc(hidden)]
    pub fn relay_record_deploy_for_tests(&self, bucket: Option<&str>) -> Result<()> {
        self.relay_record_deploy("test", bucket)
    }

    /// As [`Self::relay_record_deploy_for_tests`], for an older Worker
    /// (tests of "needs an update").
    #[doc(hidden)]
    pub fn relay_record_old_deploy_for_tests(
        &self,
        bucket: Option<&str>,
        version: u32,
    ) -> Result<()> {
        self.relay_record_deploy_of(Some("test"), bucket, version)
    }

    fn relay_record_deploy(&self, account_name: &str, bucket: Option<&str>) -> Result<()> {
        self.relay_record_deploy_of(Some(account_name), bucket, RELAY_VERSION)
    }

    fn relay_record_deploy_of(
        &self,
        account_name: Option<&str>,
        bucket: Option<&str>,
        version: u32,
    ) -> Result<()> {
        let info = json!({
            "version": version,
            "accountName": account_name,
            "bucket": bucket,
            "at": db::ts(self.now()),
        });
        self.db(|c| db::set_setting(c, DEPLOYED_SETTING, &info.to_string()))?;
        self.changed();
        Ok(())
    }

    /// Deploys the Worker this Dandipost carries (same keys, same storage).
    pub async fn relay_update(&self) -> Result<RelayStatus> {
        let (cf, account) = self.relay_cf()?;
        self.relay_not_newer().await?;
        let s = self
            .inner
            .secrets
            .get(RELAY_KEY)?
            .ok_or_else(|| Error::Invalid(Msg::RelayNotSetUp.into()))?;
        let auth = s
            .get("authKey")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let data = s
            .get("dataKey")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let (_, name) = cf.account(Some(&account)).await?;
        let first = !cf.script_exists(&account).await?;
        let bucket = self.relay_bucket(&account).await;
        cf.upload(&account, first, (&auth, &data), bucket.as_deref())
            .await?;
        self.relay_record_deploy(&name, bucket.as_deref())?;
        self.relay_self_test().await?;
        self.relay_status().await
    }

    /// Takes back every post the relay holds and the sign-ins it renews,
    /// then deletes the Worker and its storage. Refused while the relay is
    /// sending something (try again in a few minutes) or can't be reached
    /// (nothing is deleted: it might still send what it holds).
    pub async fn relay_remove(&self) -> Result<()> {
        let (cf, account) = self.relay_cf()?;
        if self.sync_enabled()? {
            return Err(Msg::SyncTurnOffFirst.into());
        }
        self.relay_all_home().await?;
        cf.delete(&account).await?;
        self.inner.secrets.delete(RELAY_KEY)?;
        self.inner.secrets.delete(CF_KEY)?;
        self.relay_clear_settings()
    }

    /// Forgets the relay's settings once it is gone (removed or forgotten).
    fn relay_clear_settings(&self) -> Result<()> {
        self.db(|c| {
            let tx = db::write_tx(c)?;
            for k in [
                DEPLOYED_SETTING,
                LAST_CONTACT_SETTING,
                LAST_PROBLEM_SETTING,
                AUTO_SETTING,
            ] {
                tx.execute("DELETE FROM settings WHERE key = ?1", params![k])?;
            }
            tx.execute(
                "UPDATE posts SET send_from = 'this_computer', relay_note = NULL \
                 WHERE send_from = 'relay' AND handed_off = 0 AND status IN ('scheduled', 'draft')",
                [],
            )?;
            tx.commit()?;
            Ok(())
        })?;
        self.changed();
        Ok(())
    }

    /// "Forget this relay": the way out when the relay can't be reached
    /// (the Worker deleted in Cloudflare's dashboard, the key revoked, the
    /// account lost) or the person insists. The normal removal is tried
    /// first; when it works nothing is forced. Otherwise Dandipost deletes the
    /// Worker if Cloudflare still lets it (so it can't send what it holds),
    /// stops talking to the relay, and takes every held post and reply
    /// channel back **without the relay confirming**
    /// ([`Dandipost::relay_force_back`]: a post whose time has passed or comes
    /// within the hour needs review, a later one is scheduled here again;
    /// if the relay is in fact still running, it may still send what it
    /// holds, and a post could go out twice). Sync ends here with it: other
    /// computers of the workspace keep their copies, and don't hear of each
    /// other any more.
    pub async fn relay_forget(&self) -> Result<RelayForget> {
        let mut out = RelayForget::default();
        if self.relay_endpoint().is_some() && self.relay_cf().is_ok() {
            let normal = async {
                self.sync_turn_off().await?;
                self.relay_remove().await
            };
            match normal.await {
                Ok(()) => {
                    out.removed = true;
                    out.worker_deleted = true;
                    return Ok(out);
                }
                Err(e) => out.problem = Some(e.to_string()),
            }
        }
        if let Ok((cf, account)) = self.relay_cf()
            && !account.is_empty()
        {
            match cf.delete(&account).await {
                Ok(()) => out.worker_deleted = true,
                Err(e) => tracing::warn!("forgetting the relay: the Worker was not deleted: {e}"),
            }
        }
        let forced = {
            let _relay = self.relay_locks().await;
            // From here on Dandipost does not talk to the relay.
            self.inner.secrets.delete(RELAY_KEY)?;
            self.inner.secrets.delete(CF_KEY)?;
            {
                let _one = self.sync_locks().await;
                self.sync_end_here()?;
            }
            let forced = self.relay_force_back()?;
            self.relay_clear_settings()?;
            forced
        };
        // The relay's copies of the files (best effort; a relay still
        // running then can't send them either).
        let ids: Vec<String> = forced
            .scheduled
            .iter()
            .chain(&forced.needs_review)
            .cloned()
            .collect();
        self.relay_drop_media(&ids).await;
        out.scheduled = forced.scheduled.len();
        out.needs_review = forced.needs_review.len();
        out.reply_channels = forced.reply_channels.len();
        out.replies_unknown = forced.replies_unknown;
        tracing::warn!(
            "relay forgotten: {} post(s) scheduled here again, {} need review, {} reply channel(s) back",
            out.scheduled,
            out.needs_review,
            out.reply_channels
        );
        Ok(out)
    }

    /// The relay as Dandipost last saw it (no network).
    pub async fn relay_status(&self) -> Result<RelayStatus> {
        let ep = self.relay_endpoint();
        let deployed: Option<Value> = self
            .db(|c| db::get_setting(c, DEPLOYED_SETTING))?
            .and_then(|s| serde_json::from_str(&s).ok());
        let (contact, problem, held, next, files) = self.db(|c| {
            let held: i64 =
                c.query_row("SELECT COUNT(*) FROM posts WHERE handed_off = 2", [], |r| {
                    r.get(0)
                })?;
            let files: i64 = c.query_row(
                "SELECT COUNT(*) FROM hosted_media WHERE key LIKE 'posta/relay/%'",
                [],
                |r| r.get(0),
            )?;
            let next: Option<String> = c.query_row(
                "SELECT MIN(publish_at) FROM posts WHERE handed_off = 2 AND status = 'scheduled'",
                [],
                |r| r.get(0),
            )?;
            Ok((
                db::get_setting(c, LAST_CONTACT_SETTING)?,
                db::get_setting(c, LAST_PROBLEM_SETTING)?,
                held,
                next,
                files,
            ))
        })?;
        let deployed_version = deployed
            .as_ref()
            .and_then(|d| d["version"].as_u64())
            .map(|v| v as u32);
        let reply_channels: i64 = self.db(|c| {
            Ok(c.query_row(
                "SELECT COUNT(*) FROM reply_relay WHERE answerer <> 'desktop'",
                [],
                |r| r.get(0),
            )?)
        })?;
        let reply_channels = reply_channels.max(0) as u64;
        let checks =
            reply_channels * (24 * 60 / crate::comment_replies::CHECK_EVERY_MINUTES) as u64;
        // Computers that sync: each asks for changes once a minute while it
        // is on, and sends its own up to six times a minute (counted: an hour
        // of steady editing a day). The others also exchange as this one does.
        const DAY: u64 = 24 * 60;
        let computers = match self.sync_enabled()? {
            true => self.sync_devices()?.len().max(1) as u64,
            false => 0,
        };
        let others = computers.saturating_sub(1);
        let sync_requests = computers * (DAY + 6 * 60) + others * 2 * DAY;
        // The nonce of each call, and when the computer was last seen.
        let sync_rows = computers * 2 * (DAY + 6 * 60) + others * 2 * DAY;
        Ok(RelayStatus {
            set_up: ep.is_some(),
            url: ep.map(|e| e.url),
            auto: self.relay_auto().await?,
            deployed_version,
            bundled_version: RELAY_VERSION,
            update_available: deployed_version.is_some_and(|v| v < RELAY_VERSION),
            account_name: deployed
                .as_ref()
                .and_then(|d| d["accountName"].as_str().map(String::from)),
            bucket: deployed
                .as_ref()
                .and_then(|d| d["bucket"].as_str().map(String::from)),
            last_contact: contact
                .and_then(|s| DateTime::parse_from_rfc3339(&s).ok())
                .map(|d| d.with_timezone(&Utc)),
            last_problem: problem,
            posts_held: held.max(0) as u64,
            relay: None,
            next_run: next,
            // A cron run a minute, plus this computer's exchange a minute
            // while it is on (a results call and, now and then, a hold),
            // plus the platforms fetching the files the relay holds (a few
            // fetches each; Instagram and Threads may retry or ask for
            // ranges). Polling a platform runs inside the cron runs: it
            // costs subrequests of a run (40 of the 50 allowed), not
            // requests of the day.
            daily_requests_estimate: 3 * DAY
                + MEDIA_FETCHES_PER_FILE * files.max(0) as u64
                + sync_requests,
            free_requests_per_day: FREE_REQUESTS_PER_DAY,
            reply_channels,
            reply_checks_per_day: checks,
            // A record a cron run, the nonce of each of this computer's
            // calls (two a minute), and the comment checks.
            daily_rows_written_estimate: 3 * DAY + ROWS_PER_REPLY_CHECK * checks + sync_rows,
            free_rows_written_per_day: FREE_ROWS_WRITTEN_PER_DAY,
        })
    }

    /// Reaches the relay, runs its self-test (a plan that sends nothing,
    /// round trip) and brings results home.
    pub async fn relay_check(&self) -> Result<RelayCheck> {
        if self.relay_endpoint().is_none() {
            return Ok(RelayCheck {
                ok: false,
                reached: false,
                self_test: false,
                problem: Some(Msg::RelayNotSetUp.to_string()),
                status: self.relay_status().await?,
            });
        }
        let ping = self.relay_ping().await;
        let reached = ping.is_ok();
        let test = if reached {
            self.relay_self_test().await
        } else {
            Ok(())
        };
        let sync = if reached {
            self.relay_sync().await.ok()
        } else {
            None
        };
        let mut status = self.relay_status().await?;
        status.relay = ping.as_ref().ok().cloned();
        let problem = match (&ping, &test) {
            (Err(e), _) => Some(e.to_string()),
            (_, Err(e)) => Some(e.to_string()),
            _ => sync.and_then(|s| s.problem),
        };
        Ok(RelayCheck {
            ok: reached && test.is_ok() && problem.is_none(),
            reached,
            self_test: reached && test.is_ok(),
            problem,
            status,
        })
    }

    async fn relay_ping(&self) -> Result<Value> {
        self.relay_call("/v1/ping", &json!({}))
            .await
            .map_err(|e| Error::Invalid(e.to_string()))
    }

    /// A plan whose one step sends nothing: held, run at once, its result
    /// read and acknowledged. Tried a few times while a new Worker's
    /// address comes up.
    async fn relay_self_test(&self) -> Result<()> {
        let mut last = String::new();
        for wait in [0u64, 2, 4, 8] {
            if wait > 0 {
                tokio::time::sleep(Duration::from_secs(wait)).await;
            }
            match self.relay_self_test_once().await {
                Ok(()) => return Ok(()),
                Err(e) => last = e,
            }
        }
        Err(Msg::RelaySelfTestFailed {
            detail: last.into(),
        }
        .into())
    }

    async fn relay_self_test_once(&self) -> std::result::Result<(), String> {
        let id = format!("selftest-{}", crate::oauth::random_hex(8));
        let now = self.now();
        let plan = json!({
            "v": super::plan::PLAN_VERSION,
            "planId": id,
            "channelId": "selftest",
            "publishAt": db::ts(now - chrono::Duration::seconds(1)),
            "lateUntil": db::ts(now + chrono::Duration::minutes(10)),
            "auth": {"kind": "static"},
            "secrets": {},
            "media": [],
            "segments": [{
                "postId": "selftest",
                "delayMinutes": 0,
                "steps": [{
                    "name": "noop", "effect": "safe", "optional": false,
                    "request": {"method": "NOOP", "url": "noop:", "headers": [], "body": {"kind": "none"}},
                    "accept": [], "extract": {}, "classify": []
                }],
                "release": {"id": "selftest", "url": "", "meta": null}
            }]
        });
        let call = |path: &'static str, body: Value| async move {
            self.relay_call(path, &body)
                .await
                .map_err(|e| e.to_string())
        };
        let held = call("/v1/hold", json!({ "plan": plan })).await?;
        if held["result"] != "held" {
            return Err(format!("the relay did not hold the test: {held}"));
        }
        call("/v1/run", json!({})).await?;
        let r = call("/v1/results", json!({})).await?;
        let done = r["plans"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|p| p["planId"] == id.as_str() && p["state"] == "done");
        call("/v1/ack", json!({ "planIds": [id] })).await?;
        if done {
            Ok(())
        } else {
            Err("the test plan did not finish".into())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_relay_from_posta_is_known_by_its_address() {
        let script = |url: Option<&str>| Cf::new(CF_API, "t").at(url).script;
        assert_eq!(
            script(Some("https://posta-relay.me.workers.dev")),
            OLD_SCRIPT
        );
        assert_eq!(
            script(Some("https://dandipost-relay.me.workers.dev")),
            SCRIPT
        );
        assert_eq!(script(None), SCRIPT);
    }
}
