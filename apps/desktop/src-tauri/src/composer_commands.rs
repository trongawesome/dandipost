//! Tauri commands for media details and links (additions 0.13): alt text
//! and video covers, the link shortener, click counts and link cards. Same
//! rules as `commands.rs`: one `args` object each, the work in [`ops`].

use dandipost_core::{
    Dandipost, LinkPreview, Media, MediaDetailsInput, MediaSupport, PostLinkClicks, Reach,
    ShortenerInput, ShortenerSettings,
};
use serde::Deserialize;
use tauri::State;

use crate::commands::{message, CmdResult, NoArgs};

#[derive(Debug, Clone, Deserialize)]
pub struct SetMediaDetailsArgs {
    pub id: String,
    pub details: MediaDetailsInput,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SetShortenerArgs {
    pub settings: ShortenerInput,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct TestShortenerArgs {
    #[serde(default)]
    pub settings: Option<ShortenerInput>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkClicksArgs {
    pub post_id: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct LinkPreviewArgs {
    pub url: String,
}

/// The command bodies, callable from tests.
pub mod ops {
    use super::*;

    pub fn media_support(p: &Dandipost) -> Vec<MediaSupport> {
        p.media_support()
    }

    pub async fn set_media_details(p: &Dandipost, a: SetMediaDetailsArgs) -> CmdResult<Media> {
        p.set_media_details(&a.id, a.details).await.map_err(message)
    }

    pub fn link_shortener(p: &Dandipost) -> CmdResult<Option<ShortenerSettings>> {
        p.link_shortener().map_err(message)
    }

    pub fn set_link_shortener(p: &Dandipost, a: SetShortenerArgs) -> CmdResult<ShortenerSettings> {
        p.set_link_shortener(a.settings).map_err(message)
    }

    pub fn clear_link_shortener(p: &Dandipost) -> CmdResult<()> {
        p.clear_link_shortener().map_err(message)
    }

    pub async fn test_link_shortener(p: &Dandipost, a: TestShortenerArgs) -> CmdResult<String> {
        p.test_link_shortener(a.settings).await.map_err(message)
    }

    pub async fn link_clicks(p: &Dandipost, a: LinkClicksArgs) -> CmdResult<PostLinkClicks> {
        p.link_clicks(&a.post_id).await.map_err(message)
    }

    /// Public addresses only, as when the post is sent.
    pub async fn link_preview(p: &Dandipost, a: LinkPreviewArgs) -> CmdResult<LinkPreview> {
        p.link_preview(&a.url, Reach::PublicOnly)
            .await
            .map_err(message)
    }
}

#[tauri::command]
pub async fn media_support(
    dandipost: State<'_, Dandipost>,
    args: NoArgs,
) -> CmdResult<Vec<MediaSupport>> {
    let _ = args;
    Ok(ops::media_support(&dandipost))
}

#[tauri::command]
pub async fn set_media_details(
    dandipost: State<'_, Dandipost>,
    args: SetMediaDetailsArgs,
) -> CmdResult<Media> {
    ops::set_media_details(&dandipost, args).await
}

#[tauri::command]
pub async fn link_shortener(
    dandipost: State<'_, Dandipost>,
    args: NoArgs,
) -> CmdResult<Option<ShortenerSettings>> {
    let _ = args;
    ops::link_shortener(&dandipost)
}

#[tauri::command]
pub async fn set_link_shortener(
    dandipost: State<'_, Dandipost>,
    args: SetShortenerArgs,
) -> CmdResult<ShortenerSettings> {
    ops::set_link_shortener(&dandipost, args)
}

#[tauri::command]
pub async fn clear_link_shortener(dandipost: State<'_, Dandipost>, args: NoArgs) -> CmdResult<()> {
    let _ = args;
    ops::clear_link_shortener(&dandipost)
}

#[tauri::command]
pub async fn test_link_shortener(
    dandipost: State<'_, Dandipost>,
    args: TestShortenerArgs,
) -> CmdResult<String> {
    ops::test_link_shortener(&dandipost, args).await
}

#[tauri::command]
pub async fn link_clicks(
    dandipost: State<'_, Dandipost>,
    args: LinkClicksArgs,
) -> CmdResult<PostLinkClicks> {
    ops::link_clicks(&dandipost, args).await
}

#[tauri::command]
pub async fn link_preview(
    dandipost: State<'_, Dandipost>,
    args: LinkPreviewArgs,
) -> CmdResult<LinkPreview> {
    ops::link_preview(&dandipost, args).await
}
