//! Tauri commands for the Dandipost desktop app.
//!
//! Each command is a thin wrapper: the work is in [`ops`], plain async
//! functions over `&Dandipost` that tests can call without a window. The frontend
//! calls every command as `invoke(name, { args })`, so each command takes
//! exactly one `args` parameter. Errors cross to the UI as `{ code, message }`
//! ([`CmdError`]): `message` is a sentence to show as is, `code` is the core's
//! stable error kind (`media_host_required`, `connect`, `not_found`, ...).

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use dandipost_core::confirm::HeldBy;
use dandipost_core::{
    AppCredentialStatus, BucketConfig, Channel, ChannelAnalytics, ChannelCheck, ChannelRemoval,
    ConnectOutcome, ConnectStart, CopyPost, Dandipost, Fields, LateAction, Media, MentionSearch,
    NewPost, Post, PostAnalytics, PostFamily, PostPatch, PostSet, PostSetInput, PostStatus,
    ProviderInfo, Repeat, SchedulerStatus, SendFrom, Series, SeriesChange, SeriesCreated,
    SeriesPatch, Signature, SignatureInput, Tag, TagInput, Template, TemplateInput, ThreadEdit,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tauri::State;

// ------------------------------------------------------------------ arguments

/// For commands that take no input. The frontend sends `{ args: {} }`.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct NoArgs {}

#[derive(Debug, Clone, Deserialize)]
pub struct IdArgs {
    pub id: String,
}

/// See [`ops::held_by`].
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Held {
    pub platform: String,
    pub deleted_there: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct AddChannelArgs {
    pub provider: String,
    pub fields: Fields,
}

#[derive(Debug, Clone, Deserialize)]
pub struct UpdatePostArgs {
    pub id: String,
    pub patch: PostPatch,
}

/// Both bounds are optional; a post's time is `publishAt`, or `createdAt`
/// for undated drafts.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListPostsArgs {
    #[serde(default)]
    pub from: Option<DateTime<Utc>>,
    #[serde(default)]
    pub to: Option<DateTime<Utc>>,
    #[serde(default)]
    pub status: Option<PostStatus>,
    /// Only posts carrying this tag (name, case ignored).
    #[serde(default)]
    pub tag: Option<String>,
    /// Words to find in the text, channel name or tags (additions 0.9).
    #[serde(default)]
    pub search: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ImportMediaArgs {
    pub path: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ResolveLateArgs {
    pub id: String,
    pub action: LateAction,
}

/// `platform_posts` (core 0.18). `goAhead`: the person asked, on a
/// platform that charges for reads.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlatformPostsArgs {
    pub id: String,
    #[serde(default)]
    pub go_ahead: bool,
    #[serde(default)]
    pub refresh: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkPlatformPostArgs {
    pub id: String,
    pub remote_id: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MarkNotPublishedArgs {
    pub id: String,
    pub status: PostStatus,
    #[serde(default)]
    pub publish_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct EditLivePostArgs {
    pub id: String,
    pub content: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SetLateWindowArgs {
    pub minutes: i64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SetChannelDisabledArgs {
    pub id: String,
    pub disabled: bool,
}

/// `begin_connect`: the provider and the app credentials the user pasted
/// (empty values fall back to the ones saved from an earlier sign-in).
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BeginConnectArgs {
    pub provider: String,
    #[serde(default)]
    pub app_fields: Fields,
    /// Sign-in choices (keys of `ProviderInfo.oauth.optionalScopes`).
    #[serde(default)]
    pub options: Vec<String>,
}

/// `begin_server_connect`: the platform (Mastodon) and the server address
/// the person typed.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BeginServerConnectArgs {
    pub provider: String,
    pub server: String,
}

/// A browser sign-in in progress.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionArgs {
    pub session_id: String,
}

/// `finish_connect_with_url`: the address the browser ended up on.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FinishWithUrlArgs {
    pub session_id: String,
    pub url: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChooseAccountsArgs {
    pub session_id: String,
    pub account_ids: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ProviderArgs {
    pub provider: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct BucketArgs {
    pub config: BucketConfig,
}

/// `test_media_bucket`: the settings to test, or none for the saved ones.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct TestBucketArgs {
    #[serde(default)]
    pub config: Option<BucketConfig>,
}

/// `run_provider_tool`: `input` is passed to the tool as its arguments.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunToolArgs {
    pub channel_id: String,
    pub tool: String,
    #[serde(default)]
    pub input: Value,
}

/// `search_mentions`: accounts to mention on the channel's platform.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchMentionsArgs {
    pub channel_id: String,
    pub query: String,
}

/// `save_thread`: the first post of the thread and the whole new list of
/// replies, in order (see `Dandipost::save_thread`).
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveThreadArgs {
    pub root_id: String,
    #[serde(default)]
    pub items: Vec<ThreadEdit>,
}

/// `set_sign_in_page_url`: an `https://` address, `""` to turn the sign-in
/// page off, or `null` to go back to the built-in address.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct SignInPageArgs {
    #[serde(default)]
    pub url: Option<String>,
}

/// `channel_analytics`: one of the provider's `analytics.days`. `refresh`
/// asks the platform again instead of using the hour-old answer.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChannelAnalyticsArgs {
    pub channel_id: String,
    pub days: u32,
    #[serde(default)]
    pub refresh: bool,
}

/// `post_analytics`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PostAnalyticsArgs {
    pub post_id: String,
    #[serde(default)]
    pub refresh: bool,
}

/// `create_series`: the first occurrence (scheduled, with `publishAt`), how
/// it repeats, and tags for every occurrence.
#[derive(Debug, Clone, Deserialize)]
pub struct CreateSeriesArgs {
    pub post: NewPost,
    pub repeat: Repeat,
    #[serde(default)]
    pub tags: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct UpdateSeriesArgs {
    pub id: String,
    pub patch: SeriesPatch,
}

/// `copy_post`: republish or duplicate a post (see `Dandipost::copy_post`).
#[derive(Debug, Clone, Deserialize)]
pub struct CopyPostArgs {
    pub id: String,
    #[serde(default)]
    pub copy: CopyPost,
}

/// `set_post_tags`: the post's whole new tag list, by name.
#[derive(Debug, Clone, Deserialize)]
pub struct SetPostTagsArgs {
    pub id: String,
    #[serde(default)]
    pub tags: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SaveTagArgs {
    pub tag: TagInput,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SaveTemplateArgs {
    pub template: TemplateInput,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SaveSignatureArgs {
    pub signature: SignatureInput,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SaveSetArgs {
    pub set: PostSetInput,
}

/// One row of a post's attempt log, as the UI shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Attempt {
    pub attempt: i64,
    /// `ok`, `failed`, `retry`, ..., or `running` while it is in progress.
    pub outcome: String,
    pub message: Option<String>,
    /// `message` as a coded message the app translates.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_coded: Option<dandipost_core::messages::Coded>,
}

/// An error as the frontend gets it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CmdError {
    /// The core's stable error kind ([`dandipost_core::Error::code`]).
    pub code: String,
    /// A sentence the UI can show as is.
    pub message: String,
    /// `message` as a coded message (`{code, params}`, see
    /// `dandipost_core::messages`) the app translates; absent when it has none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub coded: Option<dandipost_core::messages::Coded>,
}

impl std::fmt::Display for CmdError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

pub type CmdResult<T> = Result<T, CmdError>;

/// Turns a core error into a [`CmdError`].
pub fn message(e: dandipost_core::Error) -> CmdError {
    use dandipost_core::Error;
    let code = e.code().to_string();
    let message = match e {
        Error::NotFound(what) => format!("Could not find {what}. It may have been deleted."),
        other => capitalize(&other.to_string()),
    };
    let coded = dandipost_core::messages::recognise(&message);
    CmdError {
        code,
        message,
        coded,
    }
}

fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect(),
        None => String::new(),
    }
}

// ------------------------------------------------------------------ command bodies

/// The command bodies, callable from tests with a `Dandipost` opened on a temp dir.
pub mod ops {
    use super::*;

    pub async fn providers(p: &Dandipost) -> CmdResult<Vec<ProviderInfo>> {
        Ok(p.providers().await)
    }

    pub async fn channels(p: &Dandipost) -> CmdResult<Vec<Channel>> {
        p.channels().await.map_err(message)
    }

    pub async fn add_channel(p: &Dandipost, a: AddChannelArgs) -> CmdResult<Channel> {
        p.add_channel(&a.provider, a.fields).await.map_err(message)
    }

    pub async fn remove_channel(p: &Dandipost, a: IdArgs) -> CmdResult<()> {
        p.remove_channel(&a.id).await.map(drop).map_err(message)
    }

    pub async fn create_post(p: &Dandipost, a: NewPost) -> CmdResult<Vec<Post>> {
        p.create_post(a).await.map_err(message)
    }

    pub async fn update_post(p: &Dandipost, a: UpdatePostArgs) -> CmdResult<Post> {
        p.update_post(&a.id, a.patch).await.map_err(message)
    }

    pub async fn delete_post(p: &Dandipost, a: IdArgs) -> CmdResult<()> {
        p.delete_post(&a.id).await.map_err(message)
    }

    pub async fn get_post(p: &Dandipost, a: IdArgs) -> CmdResult<Post> {
        p.get_post(&a.id).await.map_err(message)
    }

    pub async fn list_posts(p: &Dandipost, a: ListPostsArgs) -> CmdResult<Vec<Post>> {
        p.query_posts(&dandipost_core::PostQuery {
            from: a.from,
            to: a.to,
            status: a.status,
            tag: a.tag,
            search: a.search,
            ..Default::default()
        })
        .await
        .map(|page| page.items)
        .map_err(message)
    }

    pub async fn import_media(p: &Dandipost, a: ImportMediaArgs) -> CmdResult<Media> {
        p.import_media(&a.path).await.map_err(message)
    }

    pub async fn list_media(p: &Dandipost) -> CmdResult<Vec<Media>> {
        p.list_media().await.map_err(message)
    }

    pub async fn delete_media(p: &Dandipost, a: IdArgs) -> CmdResult<()> {
        p.delete_media(&a.id).await.map_err(message)
    }

    pub async fn scheduler_status(p: &Dandipost) -> CmdResult<SchedulerStatus> {
        p.scheduler_status().await.map_err(message)
    }

    pub async fn late_posts(p: &Dandipost) -> CmdResult<Vec<Post>> {
        p.late_posts().await.map_err(message)
    }

    pub async fn resolve_late(p: &Dandipost, a: ResolveLateArgs) -> CmdResult<Post> {
        p.resolve_late(&a.id, a.action).await.map_err(message)
    }

    pub async fn platform_posts(
        p: &Dandipost,
        a: PlatformPostsArgs,
    ) -> CmdResult<dandipost_core::PlatformPostList> {
        p.platform_posts(
            &a.id,
            dandipost_core::FindOptions {
                limit: None,
                go_ahead: a.go_ahead,
                refresh: a.refresh,
            },
        )
        .await
        .map_err(message)
    }

    pub async fn link_platform_post(p: &Dandipost, a: LinkPlatformPostArgs) -> CmdResult<Post> {
        p.link_platform_post(&a.id, &a.remote_id)
            .await
            .map_err(message)
    }

    pub async fn mark_not_published(p: &Dandipost, a: MarkNotPublishedArgs) -> CmdResult<Post> {
        p.mark_not_published(&a.id, a.status, a.publish_at)
            .await
            .map_err(message)
    }

    pub async fn edit_live_post(p: &Dandipost, a: EditLivePostArgs) -> CmdResult<Post> {
        p.edit_live_post(&a.id, &a.content).await.map_err(message)
    }

    pub async fn late_window_minutes(p: &Dandipost) -> CmdResult<i64> {
        p.late_window_minutes().await.map_err(message)
    }

    pub async fn set_late_window_minutes(p: &Dandipost, a: SetLateWindowArgs) -> CmdResult<()> {
        p.set_late_window_minutes(a.minutes).await.map_err(message)
    }

    pub async fn set_channel_disabled(
        p: &Dandipost,
        a: SetChannelDisabledArgs,
    ) -> CmdResult<Channel> {
        p.set_channel_disabled(&a.id, a.disabled)
            .await
            .map_err(message)
    }

    /// The attempt log of a post, oldest first. Checks the post exists so a
    /// wrong id reads as "not found" rather than an empty log.
    pub async fn attempts(p: &Dandipost, a: IdArgs) -> CmdResult<Vec<Attempt>> {
        p.get_post(&a.id).await.map_err(message)?;
        let rows = p.attempts(&a.id).await.map_err(message)?;
        Ok(rows
            .into_iter()
            .map(|(attempt, outcome, message)| Attempt {
                attempt,
                outcome,
                message_coded: dandipost_core::messages::recognise_opt(message.as_deref()),
                message,
            })
            .collect())
    }

    // -------------------------------------------------------- browser sign-in

    /// Starts a browser sign-in. The UI opens `authUrl` with the opener
    /// plugin, then calls `finish_connect`.
    pub async fn begin_connect(p: &Dandipost, a: BeginConnectArgs) -> CmdResult<ConnectStart> {
        p.begin_connect_with(&a.provider, a.app_fields, &a.options)
            .await
            .map_err(message)
    }

    /// Starts a sign-in on the person's own server (Mastodon): the core
    /// checks the address, registers Dandipost there (or reuses the saved
    /// registration) and returns the server's sign-in address. Then as
    /// `begin_connect`.
    pub async fn begin_server_connect(
        p: &Dandipost,
        a: BeginServerConnectArgs,
    ) -> CmdResult<ConnectStart> {
        p.begin_server_connect(&a.provider, &a.server)
            .await
            .map_err(message)
    }

    /// Waits for the browser to come back (up to the core's timeout). It runs
    /// on the async runtime, never on the UI thread, and `cancel_connect`
    /// ends it early with a `connect` error.
    pub async fn finish_connect(p: &Dandipost, a: SessionArgs) -> CmdResult<ConnectOutcome> {
        p.finish_connect(&a.session_id).await.map_err(message)
    }

    pub async fn finish_connect_with_url(
        p: &Dandipost,
        a: FinishWithUrlArgs,
    ) -> CmdResult<ConnectOutcome> {
        p.finish_connect_with_url(&a.session_id, &a.url)
            .await
            .map_err(message)
    }

    /// Ends a sign-in. A session that already ended (finished, timed out or
    /// cancelled) is not an error: the user only wants it gone.
    pub async fn cancel_connect(p: &Dandipost, a: SessionArgs) -> CmdResult<()> {
        match p.cancel_connect(&a.session_id).await {
            Err(dandipost_core::Error::NotFound(_)) => Ok(()),
            r => r.map_err(message),
        }
    }

    pub async fn choose_accounts(p: &Dandipost, a: ChooseAccountsArgs) -> CmdResult<Vec<Channel>> {
        p.choose_accounts(&a.session_id, a.account_ids)
            .await
            .map_err(message)
    }

    /// Whether app credentials are saved for an `oauth` provider (secrets
    /// are never returned).
    pub async fn oauth_app(p: &Dandipost, a: ProviderArgs) -> CmdResult<AppCredentialStatus> {
        p.oauth_app(&a.provider).await.map_err(message)
    }

    /// The sign-in choices a channel was granted at its last sign-in
    /// (`optionalScopes` keys), for a reconnect to start with them ticked.
    pub async fn granted_options(p: &Dandipost, a: IdArgs) -> CmdResult<Vec<String>> {
        p.granted_options(&a.id).await.map_err(message)
    }

    // ------------------------------------------------------------ media host

    pub async fn media_bucket(p: &Dandipost) -> CmdResult<Option<BucketConfig>> {
        p.media_bucket().await.map_err(message)
    }

    pub async fn set_media_bucket(p: &Dandipost, a: BucketArgs) -> CmdResult<BucketConfig> {
        p.set_media_bucket(a.config).await.map_err(message)
    }

    /// Uploads, fetches and deletes a small file; returns the URL it fetched.
    pub async fn test_media_bucket(p: &Dandipost, a: TestBucketArgs) -> CmdResult<String> {
        p.test_media_bucket(a.config).await.map_err(message)
    }

    pub async fn clear_media_bucket(p: &Dandipost) -> CmdResult<()> {
        p.clear_media_bucket().await.map_err(message)
    }

    // ----------------------------------------------------------------- posts

    /// The checks `create_post` runs, without saving anything.
    pub async fn validate_post(p: &Dandipost, a: NewPost) -> CmdResult<()> {
        p.validate_post(&a).await.map_err(message)
    }

    /// Where each channel's post would be sent from: `{channelId: sendFrom}`.
    pub async fn predict_send_from(
        p: &Dandipost,
        a: NewPost,
    ) -> CmdResult<HashMap<String, SendFrom>> {
        p.predict_send_from(&a).await.map_err(message)
    }

    /// Calls a provider tool for a channel (dynamic setting choices).
    pub async fn run_provider_tool(p: &Dandipost, a: RunToolArgs) -> CmdResult<Value> {
        let input = if a.input.is_null() {
            Value::Object(Default::default())
        } else {
            a.input
        };
        p.run_provider_tool(&a.channel_id, &a.tool, input)
            .await
            .map_err(message)
    }

    /// Accounts to mention (`Dandipost::search_mentions`).
    pub async fn search_mentions(p: &Dandipost, a: SearchMentionsArgs) -> CmdResult<MentionSearch> {
        p.search_mentions(&a.channel_id, &a.query)
            .await
            .map_err(message)
    }

    /// Every problem per channel (`Dandipost::validate_post_all`).
    pub async fn validate_post_all(p: &Dandipost, a: NewPost) -> CmdResult<Vec<ChannelCheck>> {
        p.validate_post_all(&a).await.map_err(message)
    }

    /// Replaces a saved thread's replies in one step.
    pub async fn save_thread(p: &Dandipost, a: SaveThreadArgs) -> CmdResult<Vec<Post>> {
        p.save_thread(&a.root_id, a.items).await.map_err(message)
    }

    /// A post's thread (replies with their delays) and its other channels.
    pub async fn post_family(p: &Dandipost, a: IdArgs) -> CmdResult<PostFamily> {
        p.post_family(&a.id).await.map_err(message)
    }

    /// Removes a channel, revoking Dandipost's access first where the platform
    /// allows it, and says what happened.
    pub async fn disconnect_channel(p: &Dandipost, a: IdArgs) -> CmdResult<ChannelRemoval> {
        p.disconnect_channel(&a.id).await.map_err(message)
    }

    /// The platform that already holds a scheduled post, and whether deleting
    /// the post deletes it there. `null`: no platform holds it.
    pub async fn held_by(p: &Dandipost, a: IdArgs) -> CmdResult<Option<Held>> {
        Ok(match p.held_by(&a.id).await.map_err(message)? {
            HeldBy::Nobody => None,
            HeldBy::PlatformCancels(platform) => Some(Held {
                platform,
                deleted_there: true,
            }),
            HeldBy::PlatformKeeps(platform) => Some(Held {
                platform,
                deleted_there: false,
            }),
        })
    }

    /// How many of a channel's scheduled posts its platform publishes even
    /// when the channel is removed.
    pub async fn held_count(p: &Dandipost, a: IdArgs) -> CmdResult<usize> {
        p.held_count(&a.id).await.map_err(message)
    }

    // ------------------------------------------------------- sign-in page

    pub async fn sign_in_page_url(p: &Dandipost) -> CmdResult<Option<String>> {
        p.sign_in_page_url().await.map_err(message)
    }

    /// Returns the address now in effect (`null`: turned off).
    pub async fn set_sign_in_page_url(
        p: &Dandipost,
        a: SignInPageArgs,
    ) -> CmdResult<Option<String>> {
        p.set_sign_in_page_url(a.url.as_deref())
            .await
            .map_err(message)
    }

    /// A channel's statistics (`Dandipost::channel_analytics`); platforms
    /// without them answer `notAvailable`, not an error.
    pub async fn channel_analytics(
        p: &Dandipost,
        a: ChannelAnalyticsArgs,
    ) -> CmdResult<ChannelAnalytics> {
        p.channel_analytics(&a.channel_id, a.days, a.refresh)
            .await
            .map_err(message)
    }

    /// One published post's statistics (`Dandipost::post_analytics`).
    pub async fn post_analytics(p: &Dandipost, a: PostAnalyticsArgs) -> CmdResult<PostAnalytics> {
        p.post_analytics(&a.post_id, a.refresh)
            .await
            .map_err(message)
    }

    pub async fn create_series(p: &Dandipost, a: CreateSeriesArgs) -> CmdResult<SeriesCreated> {
        p.create_series(a.post, a.repeat, a.tags)
            .await
            .map_err(message)
    }

    pub async fn get_series(p: &Dandipost, a: IdArgs) -> CmdResult<Series> {
        p.get_series(&a.id).await.map_err(message)
    }

    pub async fn list_series(p: &Dandipost) -> CmdResult<Vec<Series>> {
        p.list_series().await.map_err(message)
    }

    pub async fn update_series(p: &Dandipost, a: UpdateSeriesArgs) -> CmdResult<SeriesChange> {
        p.update_series(&a.id, a.patch).await.map_err(message)
    }

    pub async fn stop_series(p: &Dandipost, a: IdArgs) -> CmdResult<SeriesChange> {
        p.stop_series(&a.id).await.map_err(message)
    }

    pub async fn copy_post(p: &Dandipost, a: CopyPostArgs) -> CmdResult<Vec<Post>> {
        p.copy_post(&a.id, a.copy).await.map_err(message)
    }

    pub async fn set_post_tags(p: &Dandipost, a: SetPostTagsArgs) -> CmdResult<Post> {
        p.set_post_tags(&a.id, a.tags).await.map_err(message)
    }

    pub async fn list_tags(p: &Dandipost) -> CmdResult<Vec<Tag>> {
        p.list_tags().await.map_err(message)
    }

    pub async fn save_tag(p: &Dandipost, a: SaveTagArgs) -> CmdResult<Tag> {
        p.save_tag(a.tag).await.map_err(message)
    }

    pub async fn delete_tag(p: &Dandipost, a: IdArgs) -> CmdResult<()> {
        p.delete_tag(&a.id).await.map_err(message)
    }

    pub async fn list_templates(p: &Dandipost) -> CmdResult<Vec<Template>> {
        p.list_templates().await.map_err(message)
    }

    pub async fn save_template(p: &Dandipost, a: SaveTemplateArgs) -> CmdResult<Template> {
        p.save_template(a.template).await.map_err(message)
    }

    pub async fn delete_template(p: &Dandipost, a: IdArgs) -> CmdResult<()> {
        p.delete_template(&a.id).await.map_err(message)
    }

    pub async fn list_signatures(p: &Dandipost) -> CmdResult<Vec<Signature>> {
        p.list_signatures().await.map_err(message)
    }

    pub async fn save_signature(p: &Dandipost, a: SaveSignatureArgs) -> CmdResult<Signature> {
        p.save_signature(a.signature).await.map_err(message)
    }

    pub async fn delete_signature(p: &Dandipost, a: IdArgs) -> CmdResult<()> {
        p.delete_signature(&a.id).await.map_err(message)
    }

    pub async fn list_sets(p: &Dandipost) -> CmdResult<Vec<PostSet>> {
        p.list_sets().await.map_err(message)
    }

    pub async fn save_set(p: &Dandipost, a: SaveSetArgs) -> CmdResult<PostSet> {
        p.save_set(a.set).await.map_err(message)
    }

    pub async fn delete_set(p: &Dandipost, a: IdArgs) -> CmdResult<()> {
        p.delete_set(&a.id).await.map_err(message)
    }
}

// ------------------------------------------------------------------ Tauri commands

#[tauri::command]
pub async fn providers(
    dandipost: State<'_, Dandipost>,
    args: NoArgs,
) -> CmdResult<Vec<ProviderInfo>> {
    let _ = args;
    ops::providers(&dandipost).await
}

#[tauri::command]
pub async fn channels(dandipost: State<'_, Dandipost>, args: NoArgs) -> CmdResult<Vec<Channel>> {
    let _ = args;
    ops::channels(&dandipost).await
}

#[tauri::command]
pub async fn add_channel(
    dandipost: State<'_, Dandipost>,
    args: AddChannelArgs,
) -> CmdResult<Channel> {
    ops::add_channel(&dandipost, args).await
}

#[tauri::command]
pub async fn remove_channel(dandipost: State<'_, Dandipost>, args: IdArgs) -> CmdResult<()> {
    ops::remove_channel(&dandipost, args).await
}

#[tauri::command]
pub async fn create_post(dandipost: State<'_, Dandipost>, args: NewPost) -> CmdResult<Vec<Post>> {
    ops::create_post(&dandipost, args).await
}

#[tauri::command]
pub async fn update_post(dandipost: State<'_, Dandipost>, args: UpdatePostArgs) -> CmdResult<Post> {
    ops::update_post(&dandipost, args).await
}

#[tauri::command]
pub async fn delete_post(dandipost: State<'_, Dandipost>, args: IdArgs) -> CmdResult<()> {
    ops::delete_post(&dandipost, args).await
}

#[tauri::command]
pub async fn get_post(dandipost: State<'_, Dandipost>, args: IdArgs) -> CmdResult<Post> {
    ops::get_post(&dandipost, args).await
}

#[tauri::command]
pub async fn list_posts(
    dandipost: State<'_, Dandipost>,
    args: ListPostsArgs,
) -> CmdResult<Vec<Post>> {
    ops::list_posts(&dandipost, args).await
}

#[tauri::command]
pub async fn import_media(
    dandipost: State<'_, Dandipost>,
    args: ImportMediaArgs,
) -> CmdResult<Media> {
    ops::import_media(&dandipost, args).await
}

/// The extensions the file picker offers: the core's list, so the app never
/// offers a file the core refuses.
#[tauri::command]
pub fn media_extensions(args: NoArgs) -> Vec<&'static str> {
    let _ = args;
    dandipost_core::media::PICKER_EXTENSIONS.to_vec()
}

#[tauri::command]
pub async fn list_media(dandipost: State<'_, Dandipost>, args: NoArgs) -> CmdResult<Vec<Media>> {
    let _ = args;
    ops::list_media(&dandipost).await
}

#[tauri::command]
pub async fn delete_media(dandipost: State<'_, Dandipost>, args: IdArgs) -> CmdResult<()> {
    ops::delete_media(&dandipost, args).await
}

#[tauri::command]
pub async fn scheduler_status(
    dandipost: State<'_, Dandipost>,
    args: NoArgs,
) -> CmdResult<SchedulerStatus> {
    let _ = args;
    ops::scheduler_status(&dandipost).await
}

#[tauri::command]
pub async fn late_posts(dandipost: State<'_, Dandipost>, args: NoArgs) -> CmdResult<Vec<Post>> {
    let _ = args;
    ops::late_posts(&dandipost).await
}

#[tauri::command]
pub async fn resolve_late(
    dandipost: State<'_, Dandipost>,
    args: ResolveLateArgs,
) -> CmdResult<Post> {
    ops::resolve_late(&dandipost, args).await
}

#[tauri::command]
pub async fn platform_posts(
    dandipost: State<'_, Dandipost>,
    args: PlatformPostsArgs,
) -> CmdResult<dandipost_core::PlatformPostList> {
    ops::platform_posts(&dandipost, args).await
}

#[tauri::command]
pub async fn link_platform_post(
    dandipost: State<'_, Dandipost>,
    args: LinkPlatformPostArgs,
) -> CmdResult<Post> {
    ops::link_platform_post(&dandipost, args).await
}

#[tauri::command]
pub async fn mark_not_published(
    dandipost: State<'_, Dandipost>,
    args: MarkNotPublishedArgs,
) -> CmdResult<Post> {
    ops::mark_not_published(&dandipost, args).await
}

#[tauri::command]
pub async fn edit_live_post(
    dandipost: State<'_, Dandipost>,
    args: EditLivePostArgs,
) -> CmdResult<Post> {
    ops::edit_live_post(&dandipost, args).await
}

#[tauri::command]
pub async fn late_window_minutes(dandipost: State<'_, Dandipost>, args: NoArgs) -> CmdResult<i64> {
    let _ = args;
    ops::late_window_minutes(&dandipost).await
}

#[tauri::command]
pub async fn set_late_window_minutes(
    dandipost: State<'_, Dandipost>,
    args: SetLateWindowArgs,
) -> CmdResult<()> {
    ops::set_late_window_minutes(&dandipost, args).await
}

#[tauri::command]
pub async fn set_channel_disabled(
    dandipost: State<'_, Dandipost>,
    args: SetChannelDisabledArgs,
) -> CmdResult<Channel> {
    ops::set_channel_disabled(&dandipost, args).await
}

#[tauri::command]
pub async fn attempts(dandipost: State<'_, Dandipost>, args: IdArgs) -> CmdResult<Vec<Attempt>> {
    ops::attempts(&dandipost, args).await
}

#[tauri::command]
pub async fn begin_connect(
    dandipost: State<'_, Dandipost>,
    args: BeginConnectArgs,
) -> CmdResult<ConnectStart> {
    ops::begin_connect(&dandipost, args).await
}

#[tauri::command]
pub async fn begin_server_connect(
    dandipost: State<'_, Dandipost>,
    args: BeginServerConnectArgs,
) -> CmdResult<ConnectStart> {
    ops::begin_server_connect(&dandipost, args).await
}

#[tauri::command]
pub async fn finish_connect(
    dandipost: State<'_, Dandipost>,
    args: SessionArgs,
) -> CmdResult<ConnectOutcome> {
    ops::finish_connect(&dandipost, args).await
}

#[tauri::command]
pub async fn finish_connect_with_url(
    dandipost: State<'_, Dandipost>,
    args: FinishWithUrlArgs,
) -> CmdResult<ConnectOutcome> {
    ops::finish_connect_with_url(&dandipost, args).await
}

#[tauri::command]
pub async fn cancel_connect(dandipost: State<'_, Dandipost>, args: SessionArgs) -> CmdResult<()> {
    ops::cancel_connect(&dandipost, args).await
}

#[tauri::command]
pub async fn choose_accounts(
    dandipost: State<'_, Dandipost>,
    args: ChooseAccountsArgs,
) -> CmdResult<Vec<Channel>> {
    ops::choose_accounts(&dandipost, args).await
}

#[tauri::command]
pub async fn oauth_app(
    dandipost: State<'_, Dandipost>,
    args: ProviderArgs,
) -> CmdResult<AppCredentialStatus> {
    ops::oauth_app(&dandipost, args).await
}

#[tauri::command]
pub async fn granted_options(
    dandipost: State<'_, Dandipost>,
    args: IdArgs,
) -> CmdResult<Vec<String>> {
    ops::granted_options(&dandipost, args).await
}

#[tauri::command]
pub async fn media_bucket(
    dandipost: State<'_, Dandipost>,
    args: NoArgs,
) -> CmdResult<Option<BucketConfig>> {
    let _ = args;
    ops::media_bucket(&dandipost).await
}

#[tauri::command]
pub async fn set_media_bucket(
    dandipost: State<'_, Dandipost>,
    args: BucketArgs,
) -> CmdResult<BucketConfig> {
    ops::set_media_bucket(&dandipost, args).await
}

#[tauri::command]
pub async fn test_media_bucket(
    dandipost: State<'_, Dandipost>,
    args: TestBucketArgs,
) -> CmdResult<String> {
    ops::test_media_bucket(&dandipost, args).await
}

#[tauri::command]
pub async fn clear_media_bucket(dandipost: State<'_, Dandipost>, args: NoArgs) -> CmdResult<()> {
    let _ = args;
    ops::clear_media_bucket(&dandipost).await
}

#[tauri::command]
pub async fn validate_post(dandipost: State<'_, Dandipost>, args: NewPost) -> CmdResult<()> {
    ops::validate_post(&dandipost, args).await
}

#[tauri::command]
pub async fn predict_send_from(
    dandipost: State<'_, Dandipost>,
    args: NewPost,
) -> CmdResult<HashMap<String, SendFrom>> {
    ops::predict_send_from(&dandipost, args).await
}

#[tauri::command]
pub async fn run_provider_tool(
    dandipost: State<'_, Dandipost>,
    args: RunToolArgs,
) -> CmdResult<Value> {
    ops::run_provider_tool(&dandipost, args).await
}

#[tauri::command]
pub async fn search_mentions(
    dandipost: State<'_, Dandipost>,
    args: SearchMentionsArgs,
) -> CmdResult<MentionSearch> {
    ops::search_mentions(&dandipost, args).await
}

#[tauri::command]
pub async fn validate_post_all(
    dandipost: State<'_, Dandipost>,
    args: NewPost,
) -> CmdResult<Vec<ChannelCheck>> {
    ops::validate_post_all(&dandipost, args).await
}

#[tauri::command]
pub async fn save_thread(
    dandipost: State<'_, Dandipost>,
    args: SaveThreadArgs,
) -> CmdResult<Vec<Post>> {
    ops::save_thread(&dandipost, args).await
}

#[tauri::command]
pub async fn post_family(dandipost: State<'_, Dandipost>, args: IdArgs) -> CmdResult<PostFamily> {
    ops::post_family(&dandipost, args).await
}

#[tauri::command]
pub async fn disconnect_channel(
    dandipost: State<'_, Dandipost>,
    args: IdArgs,
) -> CmdResult<ChannelRemoval> {
    ops::disconnect_channel(&dandipost, args).await
}

#[tauri::command]
pub async fn held_by(dandipost: State<'_, Dandipost>, args: IdArgs) -> CmdResult<Option<Held>> {
    ops::held_by(&dandipost, args).await
}

#[tauri::command]
pub async fn held_count(dandipost: State<'_, Dandipost>, args: IdArgs) -> CmdResult<usize> {
    ops::held_count(&dandipost, args).await
}

#[tauri::command]
pub async fn sign_in_page_url(
    dandipost: State<'_, Dandipost>,
    args: NoArgs,
) -> CmdResult<Option<String>> {
    let _ = args;
    ops::sign_in_page_url(&dandipost).await
}

#[tauri::command]
pub async fn set_sign_in_page_url(
    dandipost: State<'_, Dandipost>,
    args: SignInPageArgs,
) -> CmdResult<Option<String>> {
    ops::set_sign_in_page_url(&dandipost, args).await
}

#[tauri::command]
pub async fn channel_analytics(
    dandipost: State<'_, Dandipost>,
    args: ChannelAnalyticsArgs,
) -> CmdResult<ChannelAnalytics> {
    ops::channel_analytics(&dandipost, args).await
}

#[tauri::command]
pub async fn post_analytics(
    dandipost: State<'_, Dandipost>,
    args: PostAnalyticsArgs,
) -> CmdResult<PostAnalytics> {
    ops::post_analytics(&dandipost, args).await
}

#[tauri::command]
pub async fn create_series(
    dandipost: State<'_, Dandipost>,
    args: CreateSeriesArgs,
) -> CmdResult<SeriesCreated> {
    ops::create_series(&dandipost, args).await
}

#[tauri::command]
pub async fn get_series(dandipost: State<'_, Dandipost>, args: IdArgs) -> CmdResult<Series> {
    ops::get_series(&dandipost, args).await
}

#[tauri::command]
pub async fn list_series(dandipost: State<'_, Dandipost>, args: NoArgs) -> CmdResult<Vec<Series>> {
    let _ = args;
    ops::list_series(&dandipost).await
}

#[tauri::command]
pub async fn update_series(
    dandipost: State<'_, Dandipost>,
    args: UpdateSeriesArgs,
) -> CmdResult<SeriesChange> {
    ops::update_series(&dandipost, args).await
}

#[tauri::command]
pub async fn stop_series(dandipost: State<'_, Dandipost>, args: IdArgs) -> CmdResult<SeriesChange> {
    ops::stop_series(&dandipost, args).await
}

#[tauri::command]
pub async fn copy_post(
    dandipost: State<'_, Dandipost>,
    args: CopyPostArgs,
) -> CmdResult<Vec<Post>> {
    ops::copy_post(&dandipost, args).await
}

#[tauri::command]
pub async fn set_post_tags(
    dandipost: State<'_, Dandipost>,
    args: SetPostTagsArgs,
) -> CmdResult<Post> {
    ops::set_post_tags(&dandipost, args).await
}

#[tauri::command]
pub async fn list_tags(dandipost: State<'_, Dandipost>, args: NoArgs) -> CmdResult<Vec<Tag>> {
    let _ = args;
    ops::list_tags(&dandipost).await
}

#[tauri::command]
pub async fn save_tag(dandipost: State<'_, Dandipost>, args: SaveTagArgs) -> CmdResult<Tag> {
    ops::save_tag(&dandipost, args).await
}

#[tauri::command]
pub async fn delete_tag(dandipost: State<'_, Dandipost>, args: IdArgs) -> CmdResult<()> {
    ops::delete_tag(&dandipost, args).await
}

#[tauri::command]
pub async fn list_templates(
    dandipost: State<'_, Dandipost>,
    args: NoArgs,
) -> CmdResult<Vec<Template>> {
    let _ = args;
    ops::list_templates(&dandipost).await
}

#[tauri::command]
pub async fn save_template(
    dandipost: State<'_, Dandipost>,
    args: SaveTemplateArgs,
) -> CmdResult<Template> {
    ops::save_template(&dandipost, args).await
}

#[tauri::command]
pub async fn delete_template(dandipost: State<'_, Dandipost>, args: IdArgs) -> CmdResult<()> {
    ops::delete_template(&dandipost, args).await
}

#[tauri::command]
pub async fn list_signatures(
    dandipost: State<'_, Dandipost>,
    args: NoArgs,
) -> CmdResult<Vec<Signature>> {
    let _ = args;
    ops::list_signatures(&dandipost).await
}

#[tauri::command]
pub async fn save_signature(
    dandipost: State<'_, Dandipost>,
    args: SaveSignatureArgs,
) -> CmdResult<Signature> {
    ops::save_signature(&dandipost, args).await
}

#[tauri::command]
pub async fn delete_signature(dandipost: State<'_, Dandipost>, args: IdArgs) -> CmdResult<()> {
    ops::delete_signature(&dandipost, args).await
}

#[tauri::command]
pub async fn list_sets(dandipost: State<'_, Dandipost>, args: NoArgs) -> CmdResult<Vec<PostSet>> {
    let _ = args;
    ops::list_sets(&dandipost).await
}

#[tauri::command]
pub async fn save_set(dandipost: State<'_, Dandipost>, args: SaveSetArgs) -> CmdResult<PostSet> {
    ops::save_set(&dandipost, args).await
}

#[tauri::command]
pub async fn delete_set(dandipost: State<'_, Dandipost>, args: IdArgs) -> CmdResult<()> {
    ops::delete_set(&dandipost, args).await
}
