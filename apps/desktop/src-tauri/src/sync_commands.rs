//! Tauri commands for one workspace on several computers (additions 0.27).
//! Same rules as `commands.rs`: one `args` object each, the work in [`ops`].
//! The pairing code is the one secret that goes to the page: a person has to
//! carry it to the other computer.

use std::collections::HashMap;
use std::time::Duration;

use dandipost_core::messages::{recognise, Coded};
use dandipost_core::sync::{
    default_device_name, KeptVersion, LostComputerSteps, PairingCode, SyncStatus,
};
use dandipost_core::{Dandipost, WorkspaceInfo, Workspaces};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Runtime, State};

use crate::commands::{message, CmdResult, IdArgs, NoArgs};
use crate::workspace_commands::Runners;
use crate::Background;

#[derive(Debug, Clone, Deserialize)]
pub struct SyncNameArgs {
    /// This computer's name; empty for the system's.
    #[serde(default)]
    pub name: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SyncJoinArgs {
    pub code: String,
    #[serde(default)]
    pub name: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncDeviceArgs {
    pub device_id: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SyncTokenArgs {
    pub token: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SyncVersionArgs {
    pub seq: i64,
}

/// The core's status, its problem also as a coded message.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncStatusView {
    #[serde(flatten)]
    pub status: SyncStatus,
    pub problem_coded: Option<Coded>,
}

/// The command bodies, callable from tests.
pub mod ops {
    use super::*;

    pub async fn status(p: &Dandipost) -> CmdResult<SyncStatusView> {
        let status = p.sync_status().await.map_err(message)?;
        let problem_coded = status.problem.as_deref().and_then(recognise);
        Ok(SyncStatusView {
            status,
            problem_coded,
        })
    }

    pub async fn turn_on(p: &Dandipost, a: SyncNameArgs) -> CmdResult<()> {
        p.sync_turn_on(&a.name).await.map(|_| ()).map_err(message)
    }

    pub async fn pairing_code(p: &Dandipost) -> CmdResult<String> {
        let code = p.sync_pairing_code().await.map_err(message)?;
        Ok(code.encode())
    }

    /// A failed exchange isn't an error here: the status says it.
    pub async fn now(p: &Dandipost) -> CmdResult<SyncStatusView> {
        let tried = p.sync_now().await;
        let status = status(p).await?;
        match tried {
            Err(e) if status.status.problem.is_none() => Err(message(e)),
            _ => Ok(status),
        }
    }

    pub async fn join(ws: &Workspaces, a: SyncJoinArgs) -> CmdResult<WorkspaceInfo> {
        let code = PairingCode::decode(&a.code).map_err(message)?;
        ws.join_synced(&code, &a.name).await.map_err(message)
    }

    pub async fn remove_lost(p: &Dandipost, a: SyncDeviceArgs) -> CmdResult<LostComputerSteps> {
        p.sync_remove_lost(&a.device_id).await.map_err(message)
    }

    pub async fn set_cloudflare_token(p: &Dandipost, a: SyncTokenArgs) -> CmdResult<()> {
        let saved = p.sync_set_cloudflare_token(&a.token).await;
        saved.map(|_| ()).map_err(message)
    }
}

#[tauri::command]
pub async fn sync_status(
    dandipost: State<'_, Dandipost>,
    args: NoArgs,
) -> CmdResult<SyncStatusView> {
    let _ = args;
    ops::status(&dandipost).await
}

#[tauri::command]
pub async fn sync_computer_name(args: NoArgs) -> CmdResult<String> {
    let _ = args;
    Ok(default_device_name())
}

#[tauri::command]
pub async fn sync_turn_on(dandipost: State<'_, Dandipost>, args: SyncNameArgs) -> CmdResult<()> {
    ops::turn_on(&dandipost, args).await
}

#[tauri::command]
pub async fn sync_turn_off(dandipost: State<'_, Dandipost>, args: NoArgs) -> CmdResult<()> {
    let _ = args;
    dandipost.sync_turn_off().await.map_err(message)
}

#[tauri::command]
pub async fn sync_now(dandipost: State<'_, Dandipost>, args: NoArgs) -> CmdResult<SyncStatusView> {
    let _ = args;
    ops::now(&dandipost).await
}

#[tauri::command]
pub async fn sync_pairing_code(dandipost: State<'_, Dandipost>, args: NoArgs) -> CmdResult<String> {
    let _ = args;
    ops::pairing_code(&dandipost).await
}

/// Brings a workspace from another computer here, or gives one that is here
/// already its new keys.
#[tauri::command]
pub async fn sync_join(
    runners: State<'_, Runners>,
    dandipost: State<'_, Dandipost>,
    args: SyncJoinArgs,
) -> CmdResult<WorkspaceInfo> {
    let mut w = ops::join(&runners.workspaces, args).await?;
    w.current = w.id() == runners.shown_id;
    // Like a new workspace, its scheduler runs from now on.
    if !runners.runs(w.id()) {
        let p = Dandipost::open(&w.path).map_err(message)?;
        if let Ok(t) = dandipost.theme() {
            let _ = p.set_theme(t);
        }
        runners.start(w.id(), p);
    }
    Ok(w)
}

/// Takes the shown workspace off this computer and starts the app again,
/// into the one that is left.
#[tauri::command]
pub async fn sync_remove_this_computer<R: Runtime>(
    app: AppHandle<R>,
    runners: State<'_, Runners>,
    background: State<'_, Background>,
    dandipost: State<'_, Dandipost>,
    args: NoArgs,
) -> CmdResult<()> {
    let _ = args;
    let id = runners.shown_id.clone();
    // Nothing of it runs or is open while it is deleted.
    runners.stop(&id).await;
    background.stop().await;
    let removed = match dandipost.close_database() {
        Ok(()) => runners.workspaces.remove_this_computer(&id).await,
        Err(e) => Err(e),
    };
    if let Err(e) = removed {
        // Still there: it goes on as before.
        let e = message(e);
        if dandipost.reopen_database().is_ok() {
            runners.start(&id, dandipost.inner().clone());
            background.start(&app, &dandipost);
        }
        return Err(e);
    }
    tauri::async_runtime::spawn(async move {
        // Let the answer reach the page first.
        tokio::time::sleep(Duration::from_millis(150)).await;
        app.restart();
    });
    Ok(())
}

#[tauri::command]
pub async fn sync_remove_lost(
    dandipost: State<'_, Dandipost>,
    args: SyncDeviceArgs,
) -> CmdResult<LostComputerSteps> {
    ops::remove_lost(&dandipost, args).await
}

#[tauri::command]
pub async fn sync_lost_computer(
    dandipost: State<'_, Dandipost>,
    args: NoArgs,
) -> CmdResult<Option<LostComputerSteps>> {
    let _ = args;
    dandipost.sync_lost_computer().await.map_err(message)
}

#[tauri::command]
pub async fn sync_lost_computer_done(
    dandipost: State<'_, Dandipost>,
    args: NoArgs,
) -> CmdResult<()> {
    let _ = args;
    dandipost.sync_lost_computer_done().await.map_err(message)
}

#[tauri::command]
pub async fn sync_set_cloudflare_token(
    dandipost: State<'_, Dandipost>,
    args: SyncTokenArgs,
) -> CmdResult<()> {
    ops::set_cloudflare_token(&dandipost, args).await
}

#[tauri::command]
pub async fn sync_kept_versions(
    dandipost: State<'_, Dandipost>,
    args: NoArgs,
) -> CmdResult<Vec<KeptVersion>> {
    let _ = args;
    dandipost.sync_kept_versions().await.map_err(message)
}

#[tauri::command]
pub async fn sync_restore_previous(
    dandipost: State<'_, Dandipost>,
    args: SyncVersionArgs,
) -> CmdResult<()> {
    dandipost
        .sync_restore_previous(args.seq)
        .await
        .map_err(message)
}

#[tauri::command]
pub async fn sync_discard_previous(
    dandipost: State<'_, Dandipost>,
    args: SyncVersionArgs,
) -> CmdResult<()> {
    dandipost
        .sync_discard_previous(args.seq)
        .await
        .map_err(message)
}

/// Post id to the other computer that is sending it.
#[tauri::command]
pub async fn sync_sending_from(
    dandipost: State<'_, Dandipost>,
    args: NoArgs,
) -> CmdResult<HashMap<String, String>> {
    let _ = args;
    dandipost.sync_sending_from().await.map_err(message)
}

/// Gets a picture or video that isn't on this computer yet.
#[tauri::command]
pub async fn sync_fetch_media(dandipost: State<'_, Dandipost>, args: IdArgs) -> CmdResult<()> {
    let got = dandipost.sync_fetch_media(&args.id).await;
    got.map(|_| ()).map_err(message)
}
