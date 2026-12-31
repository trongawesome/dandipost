//! Who sees the What's New screen after a big update, and when: each page once,
//! and only people who updated past it. The pages are the app's
//! (`apps/desktop/src/whats-new`); most releases have none.

use std::path::{Path, PathBuf};

use semver::Version;
use serde::{Deserialize, Serialize};

use crate::error::Result;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct History {
    last_run: Option<Version>,
    /// Due, and not shown yet.
    pending: Option<Version>,
    seen: Option<Version>,
}

fn path(root: &Path) -> PathBuf {
    root.join("whats-new.json")
}

fn read(root: &Path) -> History {
    std::fs::read(path(root))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

fn write(root: &Path, h: &History) -> Result<()> {
    std::fs::create_dir_all(root)?;
    std::fs::write(path(root), serde_json::to_vec_pretty(h)?)?;
    Ok(())
}

/// This start of the app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Launch {
    current: Version,
    /// What ran before this. 0.1.0 didn't write its version down.
    previous: Option<Version>,
    /// Dandipost was used here before.
    is_used: bool,
}

/// Call once at every start, before anything is written to `root`: an empty
/// folder is someone new.
pub fn note_launch(root: &Path, current: &Version) -> Launch {
    let is_used = std::fs::read_dir(root).is_ok_and(|mut d| d.next().is_some());
    let mut h = read(root);
    let previous = h.last_run.replace(current.clone());
    if previous.as_ref() != Some(current) {
        // Not worth a message: at worst a page shows twice.
        let _ = write(root, &h);
    }
    Launch {
        current: current.clone(),
        previous,
        is_used,
    }
}

/// Whether the page of version `page` should show. One that is due stays due at
/// later starts until [`whats_new_seen`].
pub fn whats_new_due(root: &Path, launch: &Launch, page: &Version) -> Result<bool> {
    let mut h = read(root);
    if !launch.is_used || *page > launch.current || h.seen.as_ref().is_some_and(|s| page <= s) {
        return Ok(false);
    }
    if h.pending.as_ref() == Some(page) {
        return Ok(true);
    }
    let updated_past_it = launch.previous.as_ref().is_none_or(|p| p < page);
    if updated_past_it {
        h.pending = Some(page.clone());
        write(root, &h)?;
    }
    Ok(updated_past_it)
}

/// Call once the page is on screen.
pub fn whats_new_seen(root: &Path, page: &Version) -> Result<()> {
    write(
        root,
        &History {
            seen: Some(page.clone()),
            pending: None,
            ..read(root)
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &str) -> Version {
        s.parse().unwrap()
    }

    /// Starts `current` in `root` and says whether the page of `page` is due.
    fn due(root: &Path, current: &str, page: &str) -> bool {
        let launch = note_launch(root, &v(current));
        whats_new_due(root, &launch, &v(page)).unwrap()
    }

    /// A data folder that has been used.
    fn used() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("dandipost.db"), "").unwrap();
        dir
    }

    #[test]
    fn someone_new_never_sees_it() {
        let dir = tempfile::tempdir().unwrap();
        assert!(!due(dir.path(), "0.2.0", "0.2.0"));
        assert!(!due(dir.path(), "0.2.0", "0.2.0"), "nor at the next start");
        assert!(!due(&dir.path().join("none yet"), "0.2.0", "0.2.0"));
    }

    #[test]
    fn an_update_shows_it_once() {
        let dir = used();
        assert!(due(dir.path(), "0.2.0", "0.2.0"), "from 0.1.0");
        assert!(due(dir.path(), "0.2.0", "0.2.0"), "not looked at yet");
        whats_new_seen(dir.path(), &v("0.2.0")).unwrap();
        assert!(!due(dir.path(), "0.2.0", "0.2.0"));
        assert!(!due(dir.path(), "0.2.1", "0.2.0"));
        assert!(due(dir.path(), "0.10.0", "0.10.0"), "the next one");
    }

    #[test]
    fn a_skipped_release_still_shows_its_page() {
        let dir = used();
        note_launch(dir.path(), &v("0.1.1"));
        assert!(due(dir.path(), "0.2.3", "0.2.0"));
    }

    #[test]
    fn a_page_from_before_or_ahead_does_not_show() {
        let dir = used();
        note_launch(dir.path(), &v("0.2.0"));
        assert!(!due(dir.path(), "0.2.1", "0.2.0"), "already had it");
        assert!(!due(dir.path(), "0.2.1", "0.3.0"), "not this version yet");
    }
}
