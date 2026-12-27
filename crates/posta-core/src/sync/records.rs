//! What syncs: content the person made or chose for the workspace. Not
//! anything about this computer, its programs or its work in progress.
//!
//! | Kind | Record id | From |
//! |---|---|---|
//! | `channel` | channel | `channels`: what the platform says about it |
//! | `channel_org` | channel | `channels`: own name and picture, time slots, group, turned off |
//! | `post_content` | post group | `posts` of the group: text, media, settings, time, thread |
//! | `post_sending` | post group | `posts` of the group: status and result |
//! | `media` | file | `media`, without where the copy is on this computer |
//! | `setting` | name | `settings` in [`SYNCED_SETTINGS`] |
//! | `template`, `signature`, `set`, `tag`, `customer`, `series` | row | their table |
//! | `post_tag` | post group | `post_tags` of the group |
//! | `short_link` | post | `short_links` of the post |
//! | `secret` | name | the secret store |
//! | `feed` | feed | `feeds`, without fetch times, errors and counts |
//! | `webhook`, `plug_rule`, `reply_rule` | row | their table |
//! | `auto_action` | what was done | finished rows of `feed_items`, `plug_watch`, `plug_jobs`, `reply_jobs` |
//!
//! Local: `jobs`, `hosted_media`, `mention_cache`, `webhook_deliveries`,
//! `assistant_threads`, `relay_leases`, `reply_channels`, `reply_seen`,
//! `reply_relay`, and the claim, retry, upload, relay and pending columns of
//! `posts`.

macro_rules! kinds {
    ($($variant:ident = $name:literal,)*) => {
        /// A kind of synced record (table above).
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub enum Kind { $($variant,)* }

        impl Kind {
            pub const ALL: &'static [Kind] = &[$(Kind::$variant,)*];

            pub fn as_str(self) -> &'static str {
                match self { $(Kind::$variant => $name,)* }
            }

            pub fn parse(s: &str) -> Option<Kind> {
                match s { $($name => Some(Kind::$variant),)* _ => None }
            }
        }
    };
}

kinds! {
    Customer = "customer",
    Channel = "channel",
    ChannelOrg = "channel_org",
    Secret = "secret",
    Setting = "setting",
    Media = "media",
    Template = "template",
    Signature = "signature",
    Set = "set",
    Tag = "tag",
    Series = "series",
    PostContent = "post_content",
    PostSending = "post_sending",
    PostTag = "post_tag",
    ShortLink = "short_link",
    Feed = "feed",
    Webhook = "webhook",
    PlugRule = "plug_rule",
    ReplyRule = "reply_rule",
    AutoAction = "auto_action",
}

/// By its name, as at the relay.
impl serde::Serialize for Kind {
    fn serialize<S: serde::Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        s.serialize_str(self.as_str())
    }
}

/// Settings of the workspace.
pub const SYNCED_SETTINGS: &[&str] = &[
    crate::LATE_WINDOW_KEY,
    crate::SIGN_IN_PAGE_KEY,
    crate::zone::TIME_ZONE_KEY,
    crate::notices::NOTIFICATION_SETTINGS_KEY,
    crate::email::EMAIL_SETTINGS_KEY,
    crate::links::shortener::SETTINGS_KEY,
    crate::relay::sync::AUTO_SETTING,
    crate::relay::replies::AT_RELAY_SETTING,
];

/// Settings of this computer. Any name on neither list is local too.
pub const LOCAL_SETTINGS: &[&str] = &[
    crate::ai::AI_SETTINGS_KEY,
    crate::appearance::THEME_KEY,
    crate::notices::NOTICES_STATE_KEY,
    crate::MEDIA_BUCKET_REV_KEY,
    crate::scheduler::HEARTBEAT_KEY,
    crate::automation::local_api::ENABLED_KEY,
    crate::automation::local_api::PORT_KEY,
    crate::relay::cloudflare::DEPLOYED_SETTING,
    crate::relay::sync::LAST_CONTACT_SETTING,
    crate::relay::sync::LAST_PROBLEM_SETTING,
];

pub fn is_synced_setting(key: &str) -> bool {
    SYNCED_SETTINGS.contains(&key)
}

/// Entries of the secret store that never leave this computer: the sync key
/// itself, the relay (it comes with the pairing code), and what belongs to
/// this computer's own programs.
pub const LOCAL_SECRETS: &[&str] = &[
    super::SYNC_KEY_NAME,
    "relay",
    "relay-cloudflare",
    "ai-keys",
    "local-api-token",
    "posta-licence",
];

pub fn is_synced_secret(name: &str) -> bool {
    !LOCAL_SECRETS.contains(&name)
}
