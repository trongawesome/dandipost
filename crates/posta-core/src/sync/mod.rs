//! One workspace on several computers, synced end-to-end encrypted through
//! the person's own relay (`docs/CONTRACT.md`, "Sync").

mod clock;
mod crypto;
mod merge;
mod records;
pub(crate) mod schema;

pub(crate) use clock::register_stamp;
pub use clock::{Stamp, StampError};
pub use crypto::{SYNC_KEY_NAME, SyncKey};
pub use merge::{
    Applied, Envelope, Outgoing, Previous, SYNC_FORMAT, apply, export, forget_old_versions,
    mark_pushed, outgoing, previous_versions, restore_previous, retry_waiting,
};
pub use records::{
    Kind, LOCAL_SECRETS, LOCAL_SETTINGS, SYNCED_SETTINGS, is_synced_secret, is_synced_setting,
};
pub use schema::{queue, start_tracking, stop_tracking};
