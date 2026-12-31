//! Whether there is a newer Dandipost, read only. The app installs it, after
//! the person agrees there.

use dandipost_core::updates;
use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::tool;
use serde_json::json;

use super::{DandipostServer, ToolResult, core_message, json_result, tool_error};

#[rmcp::tool_router(router = updates_router, vis = "pub(super)")]
impl DandipostServer {
    /// Whether a newer version of Dandipost has been released (asks GitHub),
    /// and whether the app updates itself automatically. Only looks: the user
    /// installs an update in the Dandipost app.
    #[tool(annotations(
        title = "Dandipost updates",
        read_only_hint = true,
        destructive_hint = false,
        idempotent_hint = true,
        open_world_hint = true
    ))]
    async fn update_status(&self) -> ToolResult {
        let root = dandipost_core::Workspaces::from_env().root().to_path_buf();
        match updates::look(updates::FEED_URL, env!("CARGO_PKG_VERSION")).await {
            Ok(r) => json_result(&json!({
                "summary": r.in_words(),
                "update": r,
                "automatic": updates::settings(&root).automatic,
            })),
            Err(e) => tool_error(core_message(&e)),
        }
    }
}

pub(super) fn router() -> ToolRouter<DandipostServer> {
    DandipostServer::updates_router()
}
