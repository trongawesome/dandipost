//! Workspaces (Additions 0.17), read only. This server serves one workspace
//! for its whole life (`--workspace`, else the current one when it started);
//! `list_workspaces` says which, and how to reach the others.

use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::tool;
use serde_json::json;

use super::{DandipostServer, ToolResult, core_message, json_result, tool_error};

fn same_dir(a: &std::path::Path, b: &std::path::Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}

#[rmcp::tool_router(router = workspaces_router, vis = "pub(super)")]
impl DandipostServer {
    /// The user's Dandipost workspaces (separate sets of channels, posts, media
    /// and settings) and which one this server serves. Every other tool
    /// works on that one workspace only. To work in another, the user
    /// registers one more Dandipost MCP server started with
    /// `dandipost-mcp --workspace <name>`.
    #[tool(annotations(
        title = "List workspaces",
        read_only_hint = true,
        destructive_hint = false,
        idempotent_hint = true,
        open_world_hint = false
    ))]
    async fn list_workspaces(&self) -> ToolResult {
        let list = match dandipost_core::Workspaces::from_env().list() {
            Ok(l) => l,
            Err(e) => return tool_error(core_message(&e)),
        };
        let here = self.dandipost.data_dir();
        let items: Vec<_> = list
            .iter()
            .map(|w| {
                json!({
                    "id": w.id(),
                    "name": w.name(),
                    "emoji": w.workspace.emoji,
                    "served": same_dir(&w.path, &here),
                    "currentInApp": w.current,
                    "isDefault": w.is_default,
                })
            })
            .collect();
        json_result(&json!({
            "workspaces": items,
            "note": "This server reads and changes only the workspace with served: true. For another one, the user adds a Dandipost MCP server started with `dandipost-mcp --workspace <name>` (`dandipost-mcp --print-config <client> --workspace <name>` prints the setup)."
        }))
    }
}

pub(super) fn router() -> ToolRouter<DandipostServer> {
    DandipostServer::workspaces_router()
}
