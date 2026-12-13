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

/// The zones a proposal asked the executor to look for, with when each was asked: read as the
/// record's own until the record names them or a day passes (`console/proposals.rs`).
pub const ZONES_ASKED: &str = "_pigeon/console/zones-asked.json";
/// When a proposal last asked the executor to read the space's Artifacts (plan.md A3).
pub const ARTIFACTS_ASKED: &str = "_pigeon/console/artifacts-asked.json";
/// Why the executor's last read of the account failed, and when; gone once a read succeeds.
pub const READ_FAILED: &str = "_pigeon/console/read-failed.json";
