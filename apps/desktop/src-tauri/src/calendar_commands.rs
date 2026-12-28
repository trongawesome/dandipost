//! Tauri commands for the calendar's list view, moving posts and media
//! search (additions 0.9). Same rules as `commands.rs`: one `args` object
//! each, the work in [`ops`].

use chrono::{DateTime, Utc};
use dandipost_core::{Dandipost, Media, Page, Post, PostQuery};
use serde::Deserialize;
use tauri::State;

use crate::commands::{message, CmdResult};

#[derive(Debug, Clone, Default, Deserialize)]
pub struct QueryPostsArgs {
    /// Every field of `PostQuery` is optional.
    #[serde(default)]
    pub query: PostQuery,
}

#[derive(Debug, Clone, Deserialize)]
pub struct MovePostArgs {
    pub id: String,
    /// The new time; `null` takes the time off a draft.
    #[serde(default)]
    pub at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct SearchMediaArgs {
    /// Words to find in the file name or alt text; blank or `null`: all.
    #[serde(default)]
    pub search: Option<String>,
    /// Most items; `null`: all.
    #[serde(default)]
    pub limit: Option<usize>,
    #[serde(default)]
    pub offset: usize,
}

/// The command bodies, callable from tests.
pub mod ops {
    use super::*;

    pub async fn query_posts(p: &Dandipost, a: QueryPostsArgs) -> CmdResult<Page<Post>> {
        p.query_posts(&a.query).await.map_err(message)
    }

    pub async fn move_post(p: &Dandipost, a: MovePostArgs) -> CmdResult<Post> {
        p.move_post(&a.id, a.at).await.map_err(message)
    }

    pub async fn search_media(p: &Dandipost, a: SearchMediaArgs) -> CmdResult<Page<Media>> {
        p.search_media(a.search.as_deref(), a.limit, a.offset)
            .await
            .map_err(message)
    }
}

#[tauri::command]
pub async fn query_posts(
    dandipost: State<'_, Dandipost>,
    args: QueryPostsArgs,
) -> CmdResult<Page<Post>> {
    ops::query_posts(&dandipost, args).await
}

#[tauri::command]
pub async fn move_post(dandipost: State<'_, Dandipost>, args: MovePostArgs) -> CmdResult<Post> {
    ops::move_post(&dandipost, args).await
}

#[tauri::command]
pub async fn search_media(
    dandipost: State<'_, Dandipost>,
    args: SearchMediaArgs,
) -> CmdResult<Page<Media>> {
    ops::search_media(&dandipost, args).await
}
