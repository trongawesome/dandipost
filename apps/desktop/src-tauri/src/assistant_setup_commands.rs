//! Tauri commands that add Dandipost to Claude Code and Codex
//! (`dandipost_core::assistant_setup`). Same rules as `commands.rs`: one `args`
//! object each, the work in [`ops`].

use dandipost_core::ai_cli::CliTool;
use dandipost_core::assistant_setup::{AssistantSetup, SetupReport};
use dandipost_core::Dandipost;
use serde::Deserialize;
use tauri::State;

use crate::commands::{message, CmdResult, NoArgs};

#[derive(Debug, Clone, Deserialize)]
pub struct AddArgs {
    pub tool: CliTool,
    /// Also replace an entry named `dandipost` that isn't Dandipost's.
    #[serde(default)]
    pub replace: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RemoveArgs {
    pub tool: CliTool,
}

pub mod ops {
    use std::path::Path;

    use super::*;

    pub async fn status(p: &Dandipost, exe: &Path) -> CmdResult<SetupReport> {
        p.assistant_setup_status(exe).await.map_err(message)
    }
    pub async fn add(p: &Dandipost, exe: &Path, a: AddArgs) -> CmdResult<AssistantSetup> {
        p.assistant_setup_add(exe, a.tool, a.replace)
            .await
            .map_err(message)
    }
    pub async fn remove(p: &Dandipost, exe: &Path, a: RemoveArgs) -> CmdResult<AssistantSetup> {
        p.assistant_setup_remove(exe, a.tool).await.map_err(message)
    }
}

fn exe() -> CmdResult<std::path::PathBuf> {
    std::env::current_exe().map_err(|e| message(e.into()))
}

#[tauri::command]
pub async fn assistant_setup_status(
    dandipost: State<'_, Dandipost>,
    args: NoArgs,
) -> CmdResult<SetupReport> {
    let _ = args;
    ops::status(&dandipost, &exe()?).await
}

#[tauri::command]
pub async fn assistant_setup_add(
    dandipost: State<'_, Dandipost>,
    args: AddArgs,
) -> CmdResult<AssistantSetup> {
    ops::add(&dandipost, &exe()?, args).await
}

#[tauri::command]
pub async fn assistant_setup_remove(
    dandipost: State<'_, Dandipost>,
    args: RemoveArgs,
) -> CmdResult<AssistantSetup> {
    ops::remove(&dandipost, &exe()?, args).await
}
