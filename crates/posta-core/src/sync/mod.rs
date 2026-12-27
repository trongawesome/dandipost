//! One workspace on several computers, synced end-to-end encrypted through
//! the person's own relay (`docs/CONTRACT.md`, "Sync").

mod clock;
mod crypto;
mod records;
pub(crate) mod schema;

pub(crate) use clock::register_stamp;
pub use clock::{Stamp, StampError};
pub use crypto::{SYNC_KEY_NAME, SyncKey};
pub use records::{Kind, LOCAL_SETTINGS, SYNCED_SETTINGS, is_synced_setting};
pub use schema::{start_tracking, stop_tracking};
