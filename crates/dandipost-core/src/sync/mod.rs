//! One workspace on several computers, synced end-to-end encrypted through
//! the person's own relay (`docs/CONTRACT.md`, "Sync").

mod claims;
mod clock;
mod crypto;
mod exchange;
mod media;
mod merge;
mod pairing;
mod records;
mod removal;
pub(crate) mod schema;
mod sign_ins;
mod wishes;

pub(crate) use claims::{
    CLAIMED_ELSEWHERE, plan_claimed, plan_ended, plan_heard_of, plan_released,
};
pub(crate) use clock::register_stamp;
pub use clock::{Stamp, StampError};
pub use crypto::{SYNC_KEY_NAME, SyncKey};
pub(crate) use exchange::State;
pub use exchange::{ConflictNote, Device, PullReport, SyncStatus};
pub use merge::{
    Applied, Envelope, KeptVersion, Outgoing, Previous, SYNC_FORMAT, apply, discard_previous,
    export, forget_old_versions, kept_versions, mark_pushed, outgoing, previous_versions,
    restore_previous, retry_waiting,
};
pub(crate) use pairing::synced_as;
pub use pairing::{PairingCode, default_device_name};
pub use records::{
    Kind, LOCAL_SECRETS, LOCAL_SETTINGS, SYNCED_SETTINGS, is_synced_secret, is_synced_setting,
};
pub use removal::LostComputerSteps;
pub(crate) use removal::say_farewell;
pub use schema::{queue, start_tracking, stop_tracking};
pub(crate) use sign_ins::ForRelay;
