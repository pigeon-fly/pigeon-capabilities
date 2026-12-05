//! What the command line and the Worker's console agree on: where the console keeps its
//! objects, the enrolment code's form.

pub use pigeon_cloud_tokens::proposal::Lock;
pub use pigeon_identity_passkeys::enrol::{
    ENROL_TTL_MS, base32, code_hash, enrol_code, enrol_secret, normal_code,
};
pub use pigeon_web_console::host::{
    CLI_COOKIE, CRON, ENROL_SECRET, LOCK, MINT_SECRET, PREFIX, SNAPSHOT, STAGE, STATE, STATE_EMPTY,
};

/// The lock as the bootstrap first writes it.
pub const LOCK_FREE: &str = Lock::FREE;
