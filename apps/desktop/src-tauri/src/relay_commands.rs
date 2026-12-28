//! Tauri commands for the relay: "Publish while your computer is off"
//! (additions 0.19). Same rules as `commands.rs`: one `args` object each,
//! the work in [`ops`]. The Cloudflare token goes from the form to the core,
//! which keeps it in the OS keychain; no command returns it.

use dandipost_core::relay::{RelayCheck, RelayForget, RelayStatus, SetupGuide};
use dandipost_core::{Dandipost, SendFrom};
use serde::{Deserialize, Serialize};
use tauri::State;

use crate::commands::{message, CmdResult, IdArgs, NoArgs};

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RelayConnectArgs {
    pub token: String,
    /// Which account, when the token can use several.
    #[serde(default)]
    pub account_id: Option<String>,
    /// Replace a relay that another workspace or computer set up there.
    #[serde(default)]
    pub replace: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RelayAutoArgs {
    pub on: bool,
}

/// Where a saved post is sent from, and why when it is not the relay.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RelayRoute {
    pub send_from: SendFrom,
    pub reason: Option<String>,
}

/// The command bodies, callable from tests.
pub mod ops {
    use super::*;

    pub async fn relay_status(p: &Dandipost) -> CmdResult<RelayStatus> {
        p.relay_status().await.map_err(message)
    }

    pub fn relay_setup_guide() -> SetupGuide {
        dandipost_core::relay::setup_guide()
    }

    pub async fn relay_connect(p: &Dandipost, a: RelayConnectArgs) -> CmdResult<RelayStatus> {
        p.relay_connect(&a.token, a.account_id.as_deref(), a.replace)
            .await
            .map_err(message)
    }

    pub async fn relay_update(p: &Dandipost) -> CmdResult<RelayStatus> {
        p.relay_update().await.map_err(message)
    }

    pub async fn relay_check(p: &Dandipost) -> CmdResult<RelayCheck> {
        p.relay_check().await.map_err(message)
    }

    pub async fn relay_remove(p: &Dandipost) -> CmdResult<()> {
        p.relay_remove().await.map_err(message)
    }

    pub async fn relay_forget(p: &Dandipost) -> CmdResult<RelayForget> {
        p.relay_forget().await.map_err(message)
    }

    pub async fn set_relay_auto(p: &Dandipost, a: RelayAutoArgs) -> CmdResult<()> {
        p.set_relay_auto(a.on).await.map_err(message)
    }

    pub async fn relay_route(p: &Dandipost, a: IdArgs) -> CmdResult<RelayRoute> {
        let (send_from, reason) = p.relay_route(&a.id).await.map_err(message)?;
        Ok(RelayRoute { send_from, reason })
    }
}

#[tauri::command]
pub async fn relay_status(dandipost: State<'_, Dandipost>, args: NoArgs) -> CmdResult<RelayStatus> {
    let _ = args;
    ops::relay_status(&dandipost).await
}

#[tauri::command]
pub async fn relay_setup_guide(args: NoArgs) -> CmdResult<SetupGuide> {
    let _ = args;
    Ok(ops::relay_setup_guide())
}

#[tauri::command]
pub async fn relay_connect(
    dandipost: State<'_, Dandipost>,
    args: RelayConnectArgs,
) -> CmdResult<RelayStatus> {
    ops::relay_connect(&dandipost, args).await
}

#[tauri::command]
pub async fn relay_update(dandipost: State<'_, Dandipost>, args: NoArgs) -> CmdResult<RelayStatus> {
    let _ = args;
    ops::relay_update(&dandipost).await
}

#[tauri::command]
pub async fn relay_check(dandipost: State<'_, Dandipost>, args: NoArgs) -> CmdResult<RelayCheck> {
    let _ = args;
    ops::relay_check(&dandipost).await
}

#[tauri::command]
pub async fn relay_remove(dandipost: State<'_, Dandipost>, args: NoArgs) -> CmdResult<()> {
    let _ = args;
    ops::relay_remove(&dandipost).await
}

/// "Forget this relay": the app asks first (Settings → Computer off).
#[tauri::command]
pub async fn relay_forget(dandipost: State<'_, Dandipost>, args: NoArgs) -> CmdResult<RelayForget> {
    let _ = args;
    ops::relay_forget(&dandipost).await
}

#[tauri::command]
pub async fn set_relay_auto(dandipost: State<'_, Dandipost>, args: RelayAutoArgs) -> CmdResult<()> {
    ops::set_relay_auto(&dandipost, args).await
}

#[tauri::command]
pub async fn relay_route(dandipost: State<'_, Dandipost>, args: IdArgs) -> CmdResult<RelayRoute> {
    ops::relay_route(&dandipost, args).await
}
