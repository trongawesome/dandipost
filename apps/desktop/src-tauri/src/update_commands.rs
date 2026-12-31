//! Tauri commands for updates. Every answer is the whole [`UpdateView`]; later
//! changes come as [`updates::CHANGED_EVENT`].

use dandipost_core::updates::UpdateEvent;
use serde::Deserialize;
use tauri::{AppHandle, Runtime, State};

use crate::commands::{message, CmdResult, NoArgs};
use crate::updates::{self, UpdateView, Updates};

#[derive(Debug, Clone, Deserialize)]
pub struct SetAutomaticArgs {
    pub on: bool,
}

#[tauri::command]
pub async fn update_status<R: Runtime>(
    app: AppHandle<R>,
    updates: State<'_, Updates>,
    args: NoArgs,
) -> CmdResult<UpdateView> {
    let _ = args;
    Ok(updates.view(&app))
}

/// Someone wants to know: checks, unless an update is already on its way.
#[tauri::command]
pub async fn update_check<R: Runtime>(
    app: AppHandle<R>,
    updates: State<'_, Updates>,
    args: NoArgs,
) -> CmdResult<UpdateView> {
    let _ = args;
    updates::send(&app, UpdateEvent::Asked);
    Ok(updates.view(&app))
}

/// The person has seen that an update is ready.
#[tauri::command]
pub async fn update_seen<R: Runtime>(
    app: AppHandle<R>,
    updates: State<'_, Updates>,
    args: NoArgs,
) -> CmdResult<UpdateView> {
    let _ = args;
    updates::send(&app, UpdateEvent::Seen);
    Ok(updates.view(&app))
}

/// Installs a ready update and restarts, once no post is being sent. The page
/// asks about unsaved work first.
#[tauri::command]
pub async fn update_restart<R: Runtime>(
    app: AppHandle<R>,
    updates: State<'_, Updates>,
    args: NoArgs,
) -> CmdResult<UpdateView> {
    let _ = args;
    updates::restart(&app);
    Ok(updates.view(&app))
}

#[tauri::command]
pub async fn set_update_automatic<R: Runtime>(
    app: AppHandle<R>,
    updates: State<'_, Updates>,
    args: SetAutomaticArgs,
) -> CmdResult<UpdateView> {
    updates.set_automatic(args.on).map_err(message)?;
    Ok(updates.view(&app))
}

#[derive(Debug, Clone, Deserialize)]
pub struct WhatsNewArgs {
    /// The version whose What's New screen it is.
    pub page: semver::Version,
}

/// Whether the What's New screen for `page` is still to be shown here.
#[tauri::command]
pub async fn whats_new_due(updates: State<'_, Updates>, args: WhatsNewArgs) -> CmdResult<bool> {
    updates.whats_new_due(&args.page).map_err(message)
}

#[tauri::command]
pub async fn whats_new_seen(updates: State<'_, Updates>, args: WhatsNewArgs) -> CmdResult<()> {
    updates.whats_new_seen(&args.page).map_err(message)
}
