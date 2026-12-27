//! One workspace on several computers, synced end-to-end encrypted through
//! the person's own relay (`docs/CONTRACT.md`, "Sync").

mod clock;
mod crypto;

pub(crate) use clock::register_stamp;
pub use clock::{Stamp, StampError};
pub use crypto::{SYNC_KEY_NAME, SyncKey};
