//! Runs an update: looks at the feed, downloads, waits, installs.
//! `dandipost_core::updates` decides every step; this file does the work and
//! tells the page. All of it is off in a build without the updater settings
//! (`scripts/tauri.updater.conf.json`), which is every build but a release.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use dandipost_core::updates::{
    self as core, DownloadMeter, Effect, FailureReason, InstallAccess, UpdateEvent, UpdateFlow,
    UpdateStatus,
};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, Runtime};
use tauri_plugin_updater::{Error as UpdaterError, Update, UpdaterExt};

/// The page draws the [`UpdateView`] this carries.
pub const CHANGED_EVENT: &str = "updates://changed";
/// Opens the page's update alert (the app menu, the tray).
pub const OPEN_EVENT: &str = "updates://open";
/// Tells the page to show the What's New screen again.
pub const WHATS_NEW_EVENT: &str = "whats-new://open";

/// Lets the app start before the first check.
const FIRST_LOOK_AFTER: Duration = Duration::from_secs(15);
/// How often to see whether the daily check is due. A check that got no
/// answer is tried again this soon.
const LOOK_EVERY: Duration = Duration::from_secs(60 * 60);
const SENDING_POLL: Duration = Duration::from_secs(1);
const RESULT_STAYS: Duration = Duration::from_secs(120);

pub struct Updates {
    /// This build has the updater settings.
    supported: bool,
    root: PathBuf,
    flow: Mutex<UpdateFlow>,
    /// Found; then, once downloaded, with its bytes.
    found: Mutex<Option<(Update, Option<Vec<u8>>)>>,
    /// For the What's New screen.
    launch: core::Launch,
    /// The app is restarting itself, not quitting.
    restarting: AtomicBool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateView {
    pub supported: bool,
    pub current: String,
    pub automatic: bool,
    pub last_checked_at: Option<chrono::DateTime<chrono::Utc>>,
    pub access: InstallAccess,
    pub unseen: bool,
    pub status: UpdateStatus,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Whether this build was given the updater settings.
pub fn is_configured(config: &tauri::Config) -> bool {
    config.plugins.0.contains_key("updater")
}

impl Updates {
    pub fn new(supported: bool, root: PathBuf, launch: core::Launch) -> Self {
        Self {
            supported,
            root,
            launch,
            flow: Mutex::default(),
            found: Mutex::default(),
            restarting: AtomicBool::new(false),
        }
    }

    pub fn status(&self) -> UpdateStatus {
        lock(&self.flow).status().clone()
    }

    pub fn is_supported(&self) -> bool {
        self.supported
    }

    /// The app is about to start again by itself: [`install_on_quit`] leaves
    /// the update for later.
    pub fn restarting(&self) {
        self.restarting.store(true, Ordering::SeqCst);
    }

    pub fn view<R: Runtime>(&self, app: &AppHandle<R>) -> UpdateView {
        let settings = core::settings(&self.root);
        let flow = lock(&self.flow);
        UpdateView {
            supported: self.supported,
            current: app.package_info().version.to_string(),
            automatic: settings.automatic,
            last_checked_at: settings.last_checked_at,
            access: install_access(),
            unseen: flow.is_unseen(),
            status: flow.status().clone(),
        }
    }

    pub fn set_automatic(&self, on: bool) -> dandipost_core::Result<()> {
        core::set_automatic(&self.root, on).map(|_| ())
    }

    pub fn whats_new_due(&self, page: &semver::Version) -> dandipost_core::Result<bool> {
        core::whats_new_due(&self.root, &self.launch, page)
    }

    pub fn whats_new_seen(&self, page: &semver::Version) -> dandipost_core::Result<()> {
        core::whats_new_seen(&self.root, page)
    }
}

/// The only way in: takes an event, tells the page and does what is next.
pub fn send<R: Runtime>(app: &AppHandle<R>, event: UpdateEvent) {
    let updates = app.state::<Updates>();
    if !updates.supported {
        return;
    }
    let effect = lock(&updates.flow).handle(event);
    let _ = app.emit(CHANGED_EVENT, updates.view(app));
    crate::update_menu_changed(app);
    if updates.status() == UpdateStatus::UpToDate {
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(RESULT_STAYS).await;
            send(&app, UpdateEvent::ResultExpired);
        });
    }
    let app = app.clone();
    match effect {
        Some(Effect::Check) => {
            tauri::async_runtime::spawn(async move {
                let event = check(&app).await;
                send(&app, event);
            });
        }
        Some(Effect::Download) => {
            tauri::async_runtime::spawn(async move {
                let event = download(&app).await;
                send(&app, event);
            });
        }
        Some(Effect::Install) => {
            tauri::async_runtime::spawn_blocking(move || install_and_restart(&app));
        }
        None => {}
    }
}

/// The daily check, for as long as the app runs.
pub fn start<R: Runtime>(app: &AppHandle<R>) {
    if !app.state::<Updates>().supported {
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(FIRST_LOOK_AFTER).await;
        loop {
            let root = app.state::<Updates>().root.clone();
            if core::settings(&root).is_due(chrono::Utc::now()) {
                send(&app, UpdateEvent::Due);
            }
            tokio::time::sleep(LOOK_EVERY).await;
        }
    });
}

async fn check<R: Runtime>(app: &AppHandle<R>) -> UpdateEvent {
    let hook = app.clone();
    // Windows only: the installer starts right after this, and the app is
    // gone. Sends in progress finish first.
    let updater = app
        .updater_builder()
        .on_before_exit(move || {
            crate::shutdown(&hook);
            hook.cleanup_before_exit();
        })
        .build();
    let answer = match updater {
        Ok(u) => u.check().await,
        Err(e) => Err(e),
    };
    let updates = app.state::<Updates>();
    let found = match answer {
        Ok(found) => found,
        // The release has nothing for this kind of computer.
        Err(UpdaterError::TargetNotFound(_) | UpdaterError::TargetsNotFound(_)) => None,
        Err(e) => return UpdateEvent::Failed(reason(&e)),
    };
    let _ = core::record_check(&updates.root, chrono::Utc::now());
    let Some(update) = found else {
        return UpdateEvent::NothingNewer;
    };
    let version = update.version.clone();
    *lock(&updates.found) = Some((update, None));
    UpdateEvent::Found {
        version,
        access: install_access(),
    }
}

async fn download<R: Runtime>(app: &AppHandle<R>) -> UpdateEvent {
    let updates = app.state::<Updates>();
    let Some((update, _)) = lock(&updates.found).clone() else {
        return UpdateEvent::Failed(FailureReason::Other(String::new()));
    };
    let started = Instant::now();
    let mut meter = DownloadMeter::new(0.0);
    let bytes = update
        .download(
            |chunk, total| {
                let at = started.elapsed().as_secs_f64();
                if let Some(p) = meter.add(chunk as u64, total, at) {
                    send(app, UpdateEvent::Progress(p));
                }
            },
            || {},
        )
        .await;
    match bytes {
        Ok(bytes) => {
            *lock(&updates.found) = Some((update, Some(bytes)));
            UpdateEvent::Downloaded
        }
        Err(e) => UpdateEvent::Failed(reason(&e)),
    }
}

/// Restart Now. Waits while a post is being sent: a restart would cut a long
/// upload off.
pub fn restart<R: Runtime>(app: &AppHandle<R>) {
    let sending = is_sending(app);
    send(app, UpdateEvent::Restart { sending });
    if !sending {
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        while matches!(
            app.state::<Updates>().status(),
            UpdateStatus::Waiting { .. }
        ) {
            tokio::time::sleep(SENDING_POLL).await;
            if !is_sending(&app) {
                send(&app, UpdateEvent::Restart { sending: false });
            }
        }
    });
}

fn is_sending<R: Runtime>(app: &AppHandle<R>) -> bool {
    app.try_state::<crate::workspace_commands::Runners>()
        .is_some_and(|r| {
            r.workspaces_open()
                .iter()
                .any(|p| p.sending_count().unwrap_or(0) > 0)
        })
}

/// Puts the new version in place while this one still runs, so that a failure
/// can be shown, then starts it. On Windows the installer does both after this
/// program has ended.
fn install_and_restart<R: Runtime>(app: &AppHandle<R>) {
    let updates = app.state::<Updates>();
    let Some((update, Some(bytes))) = lock(&updates.found).clone() else {
        return send(
            app,
            UpdateEvent::Failed(FailureReason::Other(String::new())),
        );
    };
    match update.install(&bytes) {
        Ok(()) => {
            *lock(&updates.found) = None;
            app.restart();
        }
        // The hook above has stopped the schedulers: start afresh.
        Err(e) if cfg!(windows) => {
            eprintln!("dandipost: could not install the update: {e}");
            app.restart();
        }
        Err(e) if was_refused(&e) => send(app, UpdateEvent::Refused),
        Err(e) => {
            eprintln!("dandipost: could not install the update: {e}");
            send(app, UpdateEvent::Failed(reason(&e)));
        }
    }
}

/// A downloaded update goes in when the person quits, and doesn't open
/// Dandipost again. Not where the system would ask a question: nobody
/// expects one then.
pub fn install_on_quit<R: Runtime>(app: &AppHandle<R>) {
    let Some(updates) = app.try_state::<Updates>() else {
        return;
    };
    if updates.restarting.load(Ordering::SeqCst) || install_access() != InstallAccess::Free {
        return;
    }
    let found = lock(&updates.found).take();
    if let Some((update, Some(bytes))) = found {
        if let Err(e) = update.restart_after_install(false).install(&bytes) {
            eprintln!("dandipost: could not install the update: {e}");
        }
    }
}

fn was_refused(e: &UpdaterError) -> bool {
    matches!(e, UpdaterError::Io(e) if e.kind() == std::io::ErrorKind::PermissionDenied)
        || matches!(e, UpdaterError::AuthenticationFailed)
}

fn reason(e: &UpdaterError) -> FailureReason {
    use std::io::ErrorKind;
    match e {
        UpdaterError::Reqwest(e) if e.is_connect() => FailureReason::Offline,
        UpdaterError::Reqwest(e) if e.is_decode() => FailureReason::Server,
        UpdaterError::Reqwest(_) => FailureReason::ConnectionLost,
        UpdaterError::Network(_)
        | UpdaterError::ReleaseNotFound
        | UpdaterError::Serialization(_) => FailureReason::Server,
        UpdaterError::Minisign(_)
        | UpdaterError::Base64(_)
        | UpdaterError::SignatureUtf8(_)
        | UpdaterError::InvalidUpdaterFormat => FailureReason::Damaged,
        UpdaterError::Io(e) => match e.kind() {
            ErrorKind::StorageFull => FailureReason::DiskFull,
            ErrorKind::ReadOnlyFilesystem => FailureReason::MoveApp,
            _ => FailureReason::Other(e.to_string()),
        },
        e => FailureReason::Other(e.to_string()),
    }
}

/// What replacing this copy of the app takes.
fn install_access() -> InstallAccess {
    use tauri::utils::config::BundleType;
    match tauri::utils::platform::bundle_type() {
        Some(BundleType::App) => match std::env::current_exe() {
            Ok(exe) => app_bundle_access(&exe),
            Err(_) => InstallAccess::ByHand,
        },
        Some(BundleType::Nsis) => InstallAccess::Free,
        // Installed for every account: Windows asks.
        Some(BundleType::Msi) => InstallAccess::Asks,
        // Packages belong to the system's package manager.
        Some(_) if cfg!(target_os = "linux") => match std::env::var_os("APPIMAGE") {
            Some(file) if is_writable(Path::new(&file)) => InstallAccess::Free,
            _ => InstallAccess::ByHand,
        },
        _ => InstallAccess::ByHand,
    }
}

/// `exe` is `<App>.app/Contents/MacOS/<program>`. The swap needs both the app
/// and the folder it is in.
fn app_bundle_access(exe: &Path) -> InstallAccess {
    let Some(bundle) = exe.ancestors().nth(3) else {
        return InstallAccess::ByHand;
    };
    // Opened from the disk image or straight from Downloads: macOS runs it
    // from a read-only place.
    if bundle.starts_with("/Volumes") || exe.to_string_lossy().contains("/AppTranslocation/") {
        return InstallAccess::ByHand;
    }
    if is_writable(bundle) && bundle.parent().is_some_and(is_writable) {
        InstallAccess::Free
    } else {
        InstallAccess::Asks
    }
}

#[cfg(unix)]
fn is_writable(path: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let Ok(path) = std::ffi::CString::new(path.as_os_str().as_bytes()) else {
        return false;
    };
    // SAFETY: a NUL-terminated string that outlives the call, which only reads it.
    unsafe { libc::access(path.as_ptr(), libc::W_OK) == 0 }
}

#[cfg(not(unix))]
fn is_writable(_path: &Path) -> bool {
    true
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn a_mac_app_asks_when_its_folder_is_not_ours() {
        let dir = tempfile::tempdir().unwrap();
        let macos = dir.path().join("Dandipost.app/Contents/MacOS");
        std::fs::create_dir_all(&macos).unwrap();
        let exe = macos.join("dandipost-desktop");
        assert_eq!(app_bundle_access(&exe), InstallAccess::Free);

        let mode = |m| std::fs::set_permissions(dir.path(), PermissionsExt::from_mode(m)).unwrap();
        mode(0o555);
        let locked = app_bundle_access(&exe);
        mode(0o755);
        assert_eq!(locked, InstallAccess::Asks);
    }

    #[test]
    fn a_mac_app_on_a_disk_image_is_by_hand() {
        for exe in [
            "/Volumes/Dandipost/Dandipost.app/Contents/MacOS/dandipost-desktop",
            "/private/var/folders/x/T/AppTranslocation/1/d/Dandipost.app/Contents/MacOS/dandipost-desktop",
        ] {
            assert_eq!(app_bundle_access(Path::new(exe)), InstallAccess::ByHand);
        }
    }
}
