//! One workspace on several computers (additions 0.27). The assistant can
//! read the status, sync now, and look at and put back replaced versions.
//! It never sees the pairing code, which opens the whole workspace: turning
//! sync on, joining and removing computers are the user's own steps.

use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::tool;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::{DandipostServer, ToolResult, core_message, json_result, tool_error};

#[derive(Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct VersionArgs {
    /// The version's `seq` from list_replaced_versions.
    pub number: i64,
    /// The confirmationToken from this exact call's refusal (same tool, same arguments).
    /// Pass it only after showing the user what will happen and the user agreed. Works
    /// once, for 5 minutes.
    #[serde(default, skip_serializing)]
    pub confirmation_token: Option<String>,
}

const THEIR_STEPS: &str = "The user turns sync on, adds and removes computers themselves, so that the pairing code (it opens the whole workspace, sign-ins included) never passes through you: in the Dandipost app, Settings → Sync, or in their own terminal with `dandipost sync`. Never ask the user to paste the pairing code into this chat.";

#[rmcp::tool_router(router = sync_router, vis = "pub(super)")]
impl DandipostServer {
    /// Sync (the same workspace on several of the user's computers, through
    /// their own relay): whether it is on, the computers and when each was
    /// last seen, which one sends posts, changes waiting to go out, and any
    /// problem. Reads only what Dandipost last saw (no network).
    #[tool(annotations(
        title = "Sync status",
        read_only_hint = true,
        destructive_hint = false,
        idempotent_hint = true,
        open_world_hint = false
    ))]
    async fn sync_status(&self) -> ToolResult {
        match self.dandipost.sync_status().await {
            Ok(s) => json_result(&json!({ "status": s, "note": THEIR_STEPS })),
            Err(e) => tool_error(core_message(&e)),
        }
    }

    /// Sends this computer's changes to the user's other computers and
    /// fetches theirs now. Dandipost does this by itself every minute while it
    /// runs; use it when the user has just changed something on another
    /// computer.
    #[tool(annotations(
        title = "Sync now",
        read_only_hint = false,
        destructive_hint = false,
        idempotent_hint = true,
        open_world_hint = true
    ))]
    async fn sync_now(&self) -> ToolResult {
        if let Err(e) = self.dandipost.sync_now().await {
            return tool_error(core_message(&e));
        }
        match self.dandipost.sync_status().await {
            Ok(s) => json_result(&s),
            Err(e) => tool_error(core_message(&e)),
        }
    }

    /// When two computers change the same thing, the later change counts and
    /// the other version is kept here for 30 days. Lists those versions: of
    /// posts, templates, signatures and more, each with its `seq`, kind, its
    /// text or name, and the computer whose change replaced it.
    #[tool(annotations(
        title = "List replaced versions",
        read_only_hint = true,
        destructive_hint = false,
        idempotent_hint = true,
        open_world_hint = false
    ))]
    async fn list_replaced_versions(&self) -> ToolResult {
        match self.dandipost.sync_kept_versions().await {
            Ok(v) => json_result(&json!({ "versions": v })),
            Err(e) => tool_error(core_message(&e)),
        }
    }

    /// Puts a replaced version back, on all the user's computers. The
    /// version it replaces is kept in its place, so this can be undone the
    /// same way. Needs the user's confirmation.
    #[tool(annotations(
        title = "Restore replaced version",
        read_only_hint = false,
        destructive_hint = false,
        idempotent_hint = false,
        open_world_hint = false
    ))]
    async fn restore_replaced_version(
        &self,
        Parameters(args): Parameters<VersionArgs>,
    ) -> ToolResult {
        let all = match self.dandipost.sync_kept_versions().await {
            Ok(all) => all,
            Err(e) => return tool_error(core_message(&e)),
        };
        let Some(v) = all.iter().find(|v| v.seq == args.number) else {
            return tool_error(format!(
                "There is no replaced version {}. Call list_replaced_versions for the current ones.",
                args.number
            ));
        };
        let kind = v.kind.as_str().replace('_', " ");
        if let Some(refusal) = self.confirmation(
            "restore_replaced_version",
            &args,
            args.confirmation_token.as_deref(),
            Some(format!(
                "it replaces what the user has now, on all their computers, with this earlier version ({kind}): {:?}",
                v.text
            )),
        ) {
            return refusal;
        }
        match self.dandipost.sync_restore_previous(args.number).await {
            Ok(()) => json_result(&json!({ "restored": args.number })),
            Err(e) => tool_error(core_message(&e)),
        }
    }
}

pub(super) fn router() -> ToolRouter<DandipostServer> {
    DandipostServer::sync_router()
}
