//! New versions of Dandipost: where they are published, whether there is one,
//! and the steps an update goes through ([`UpdateFlow`]). Downloading and
//! installing is the desktop app's work (`src-tauri/src/updates.rs`); the
//! command line and the assistant tools only look and change the setting.
//!
//! Updates are GitHub releases. `latest.json` on the newest published one is
//! the feed (`scripts/update-feed.mjs` writes it at release time). Asking for
//! it sends nothing but Dandipost's version.

mod flow;
mod progress;
mod whats_new;

use std::path::{Path, PathBuf};
use std::time::Duration;

use chrono::{DateTime, Utc};
use semver::Version;
use serde::{Deserialize, Serialize};

pub use flow::{Effect, FailureReason, InstallAccess, UpdateEvent, UpdateFlow, UpdateStatus};
pub use progress::{DownloadMeter, UpdateProgress};
pub use whats_new::{Launch, note_launch, whats_new_due, whats_new_seen};

use crate::error::{Error, Result};

/// The feed: always the newest published release's. Drafts and pre-releases
/// aren't in it. Installed copies have this address built in
/// (`scripts/tauri.updater.conf.json`), so it can't change.
pub const FEED_URL: &str =
    "https://github.com/trongawesome/dandipost/releases/latest/download/latest.json";
/// Where a person downloads the newest version.
pub const DOWNLOAD_PAGE: &str = "https://github.com/trongawesome/dandipost/releases/latest";

/// This computer's file for [`UpdateSettings`], in the data root: updates are
/// the app's, not a workspace's.
const SETTINGS_FILE: &str = "updates.json";
/// How often Dandipost looks by itself.
const CHECK_EVERY: chrono::Duration = chrono::Duration::hours(24);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct UpdateSettings {
    /// Look once a day, and download what is found.
    pub automatic: bool,
    /// The last check that got an answer.
    pub last_checked_at: Option<DateTime<Utc>>,
}

impl Default for UpdateSettings {
    fn default() -> Self {
        Self {
            automatic: true,
            last_checked_at: None,
        }
    }
}

impl UpdateSettings {
    /// Whether the daily check should run now.
    pub fn is_due(&self, now: DateTime<Utc>) -> bool {
        self.automatic
            && self
                .last_checked_at
                // A time in the future is a clock that was wrong.
                .is_none_or(|t| t > now || now - t >= CHECK_EVERY)
    }
}

fn settings_path(root: &Path) -> PathBuf {
    root.join(SETTINGS_FILE)
}

/// The settings in `root`; the defaults when there are none, or they can't be
/// read.
pub fn settings(root: &Path) -> UpdateSettings {
    std::fs::read(settings_path(root))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

fn save(root: &Path, s: &UpdateSettings) -> Result<()> {
    std::fs::create_dir_all(root)?;
    std::fs::write(settings_path(root), serde_json::to_vec_pretty(s)?)?;
    Ok(())
}

pub fn set_automatic(root: &Path, automatic: bool) -> Result<UpdateSettings> {
    let s = UpdateSettings {
        automatic,
        ..settings(root)
    };
    save(root, &s)?;
    Ok(s)
}

/// Remembers that a check got an answer.
pub fn record_check(root: &Path, at: DateTime<Utc>) -> Result<()> {
    save(
        root,
        &UpdateSettings {
            last_checked_at: Some(at),
            ..settings(root)
        },
    )
}

/// What the feed says, against the version asking.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateReport {
    pub current: String,
    pub latest: String,
    pub update_available: bool,
    pub download_page: &'static str,
}

impl UpdateReport {
    pub fn in_words(&self) -> String {
        if self.update_available {
            format!(
                "Dandipost {} is available; this is {}. The Dandipost app downloads it and installs it after \"Restart Now\" (Settings → General → Updates). To download it yourself: {}",
                self.latest, self.current, self.download_page
            )
        } else {
            format!("Dandipost {} is the latest version.", self.current)
        }
    }
}

/// Asks `feed` ([`FEED_URL`]) whether there is something newer than `current`.
pub async fn look(feed: &str, current: &str) -> Result<UpdateReport> {
    #[derive(Deserialize)]
    struct Feed {
        version: String,
    }
    let no_answer = |e: reqwest::Error| {
        Error::Invalid(format!("Could not check for updates: {}", e.without_url()))
    };
    let client = reqwest::Client::builder()
        .user_agent(concat!("Dandipost/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(20))
        .build()
        .map_err(no_answer)?;
    let feed: Feed = client
        .get(feed)
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(no_answer)?
        .json()
        .await
        .map_err(no_answer)?;
    let parse = |v: &str| {
        Version::parse(v.trim_start_matches('v')).map_err(|_| {
            Error::Invalid(format!(
                "Could not check for updates: `{v}` is not a version."
            ))
        })
    };
    let (latest, current) = (parse(&feed.version)?, parse(current)?);
    Ok(UpdateReport {
        update_available: latest > current,
        latest: latest.to_string(),
        current: current.to_string(),
        download_page: DOWNLOAD_PAGE,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::method;
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn at(s: &str) -> DateTime<Utc> {
        s.parse().unwrap()
    }

    #[test]
    fn checks_once_a_day_while_automatic() {
        let now = at("2027-01-02T12:00:00Z");
        let mut s = UpdateSettings::default();
        assert!(s.is_due(now), "never checked");
        s.last_checked_at = Some(at("2027-01-01T12:00:01Z"));
        assert!(!s.is_due(now));
        s.last_checked_at = Some(at("2027-01-01T12:00:00Z"));
        assert!(s.is_due(now));
        s.last_checked_at = Some(at("2030-01-01T00:00:00Z"));
        assert!(s.is_due(now), "the clock was wrong then");
        s.automatic = false;
        assert!(!s.is_due(now));
    }

    #[test]
    fn settings_survive_each_other() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(settings(dir.path()), UpdateSettings::default());
        set_automatic(dir.path(), false).unwrap();
        record_check(dir.path(), at("2027-01-01T00:00:00Z")).unwrap();
        let s = settings(dir.path());
        assert!(!s.automatic);
        assert_eq!(s.last_checked_at, Some(at("2027-01-01T00:00:00Z")));
        std::fs::write(settings_path(dir.path()), "not json").unwrap();
        assert_eq!(settings(dir.path()), UpdateSettings::default());
    }

    async fn feed(answer: ResponseTemplate) -> MockServer {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(answer)
            .mount(&server)
            .await;
        server
    }

    #[tokio::test]
    async fn compares_versions_as_versions() {
        let s = feed(
            ResponseTemplate::new(200).set_body_json(serde_json::json!({"version": "v0.10.0"})),
        )
        .await;
        let r = look(&s.uri(), "0.9.1").await.unwrap();
        assert!(r.update_available);
        assert_eq!(r.latest, "0.10.0");
        assert!(r.in_words().contains("0.10.0 is available; this is 0.9.1"));
        assert!(!look(&s.uri(), "0.10.0").await.unwrap().update_available);
        assert!(!look(&s.uri(), "0.11.0").await.unwrap().update_available);
    }

    #[tokio::test]
    async fn no_feed_is_an_error_in_words() {
        let s = feed(ResponseTemplate::new(404)).await;
        let e = look(&s.uri(), "0.1.0").await.unwrap_err().to_string();
        assert!(e.starts_with("Could not check for updates"), "{e}");
        assert!(!e.contains(&s.uri()), "{e}");
    }
}
