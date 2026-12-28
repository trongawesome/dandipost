//! Tauri commands that make `dandipost` work in a terminal
//! (`dandipost_core::terminal_command`). Same rules as `commands.rs`: one `args`
//! object each, the work in [`ops`].

use dandipost_core::terminal_command::CommandReport;
use dandipost_core::Dandipost;
use serde::Deserialize;
use tauri::State;

use crate::commands::{message, CmdResult, NoArgs};

#[derive(Debug, Clone, Deserialize)]
pub struct AddArgs {
    /// Also when another program has the name (it is kept beside it).
    #[serde(default)]
    pub replace: bool,
}

pub mod ops {
    use std::path::Path;

    use super::*;
    use crate::lang;

    pub async fn status(p: &Dandipost, exe: &Path) -> CmdResult<CommandReport> {
        p.terminal_command_status(exe).await.map_err(message)
    }
    /// macOS's password window speaks the interface's language.
    pub async fn add(p: &Dandipost, exe: &Path, a: AddArgs) -> CmdResult<CommandReport> {
        p.terminal_command_add(exe, a.replace, &lang::core)
            .await
            .map_err(message)
    }
    pub async fn remove(p: &Dandipost, exe: &Path) -> CmdResult<CommandReport> {
        p.terminal_command_remove(exe, &lang::core)
            .await
            .map_err(message)
    }
}

fn exe() -> CmdResult<std::path::PathBuf> {
    std::env::current_exe().map_err(|e| message(e.into()))
}

#[tauri::command]
pub async fn terminal_command_status(
    dandipost: State<'_, Dandipost>,
    args: NoArgs,
) -> CmdResult<CommandReport> {
    let _ = args;
    ops::status(&dandipost, &exe()?).await
}

#[tauri::command]
pub async fn terminal_command_add(
    dandipost: State<'_, Dandipost>,
    args: AddArgs,
) -> CmdResult<CommandReport> {
    ops::add(&dandipost, &exe()?, args).await
}

#[tauri::command]
pub async fn terminal_command_remove(
    dandipost: State<'_, Dandipost>,
    args: NoArgs,
) -> CmdResult<CommandReport> {
    let _ = args;
    ops::remove(&dandipost, &exe()?).await
}
