//! Tauri commands for plugs (additions 0.16): like rules per channel and the
//! actions that follow a post. Same rules as `commands.rs`: one `args`
//! object each, the work in [`ops`].

use dandipost_core::{Dandipost, PlatformPlugs, PlugActivity, PlugQuery, PlugRule, PlugRuleInput};
use serde::Deserialize;
use tauri::State;

use crate::commands::{message, CmdResult, IdArgs, NoArgs};

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlugRulesArgs {
    #[serde(default)]
    pub channel_id: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SavePlugRuleArgs {
    pub rule: PlugRuleInput,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct PlugActivityArgs {
    #[serde(default)]
    pub query: PlugQuery,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PostPlugsArgs {
    pub post_id: String,
}

/// The command bodies, callable from tests.
pub mod ops {
    use super::*;

    pub fn plug_support(p: &Dandipost) -> Vec<PlatformPlugs> {
        p.plug_support()
    }

    pub fn plug_rules(p: &Dandipost, a: PlugRulesArgs) -> CmdResult<Vec<PlugRule>> {
        p.plug_rules(a.channel_id.as_deref()).map_err(message)
    }

    pub async fn save_plug_rule(p: &Dandipost, a: SavePlugRuleArgs) -> CmdResult<PlugRule> {
        p.save_plug_rule(a.rule).await.map_err(message)
    }

    pub fn remove_plug_rule(p: &Dandipost, a: IdArgs) -> CmdResult<()> {
        p.remove_plug_rule(&a.id).map_err(message)
    }

    pub fn plug_activity(p: &Dandipost, a: PlugActivityArgs) -> CmdResult<Vec<PlugActivity>> {
        p.plug_activity(&a.query).map_err(message)
    }

    pub async fn post_plugs(p: &Dandipost, a: PostPlugsArgs) -> CmdResult<Vec<PlugActivity>> {
        p.post_plugs(&a.post_id).await.map_err(message)
    }

    pub fn cancel_plug(p: &Dandipost, a: IdArgs) -> CmdResult<PlugActivity> {
        p.cancel_plug(&a.id).map_err(message)
    }
}

#[tauri::command]
pub async fn plug_support(
    dandipost: State<'_, Dandipost>,
    args: NoArgs,
) -> CmdResult<Vec<PlatformPlugs>> {
    let _ = args;
    Ok(ops::plug_support(&dandipost))
}

#[tauri::command]
pub async fn plug_rules(
    dandipost: State<'_, Dandipost>,
    args: PlugRulesArgs,
) -> CmdResult<Vec<PlugRule>> {
    ops::plug_rules(&dandipost, args)
}

#[tauri::command]
pub async fn save_plug_rule(
    dandipost: State<'_, Dandipost>,
    args: SavePlugRuleArgs,
) -> CmdResult<PlugRule> {
    ops::save_plug_rule(&dandipost, args).await
}

#[tauri::command]
pub async fn remove_plug_rule(dandipost: State<'_, Dandipost>, args: IdArgs) -> CmdResult<()> {
    ops::remove_plug_rule(&dandipost, args)
}

#[tauri::command]
pub async fn plug_activity(
    dandipost: State<'_, Dandipost>,
    args: PlugActivityArgs,
) -> CmdResult<Vec<PlugActivity>> {
    ops::plug_activity(&dandipost, args)
}

#[tauri::command]
pub async fn post_plugs(
    dandipost: State<'_, Dandipost>,
    args: PostPlugsArgs,
) -> CmdResult<Vec<PlugActivity>> {
    ops::post_plugs(&dandipost, args).await
}

#[tauri::command]
pub async fn cancel_plug(dandipost: State<'_, Dandipost>, args: IdArgs) -> CmdResult<PlugActivity> {
    ops::cancel_plug(&dandipost, args)
}
