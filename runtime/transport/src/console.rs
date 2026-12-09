//! What the command line and the Worker's console agree on: the executor's snapshot of the
//! account that a proposal is planned against, and the plain-text bindings a bundle's digest
//! covers.

use pigeon_cloud_cloudflare::machine::executor::space_binding;
use pigeon_cloud_cloudflare::machine::run::{digest_with, texts};
use pigeon_spaces_host::Read;
use serde::{Deserialize, Serialize};

/// The environment variable holding a proposer key, when the session's proxy does not
/// inject it.
pub const PROPOSE_KEY_ENV: &str = "PIGEON_PROPOSE_KEY";

/// How a proposer key starts: the runtime's, then the first borrower's own (still taken). A
/// key is the first of these and 32 random bytes, base64url; it is kept by its SHA-256.
pub const PROPOSER_PREFIXES: &[&str] = &["pgp_", "wbp_"];

/// Where a space's console answers its status: the Worker's version and routes, and the
/// newest proposals' outcomes (read with a proposer key, `pigeon status`).
pub const STATUS_PATH: &str = "/_pigeon/console/status";

/// Where the command line asks the executor to read the account again, looking for zones a
/// proposal will name that the space's record does not yet (`{"zones": [...]}`).
pub const READ_PATH: &str = "/_pigeon/console/read";

/// The executor's last read of the account, which `propose` plans against.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Snapshot {
    pub read: Read,
    pub read_at_ms: i64,
}

/// The plain-text bindings a space's Worker is uploaded with: its forward destination, and
/// the record and settings as `PIGEON_SPACE`.
pub fn space_texts(
    forward_to: Option<&str>,
    record: &str,
    settings: &str,
) -> Vec<(String, String)> {
    texts(forward_to, Some(&space_binding(record, settings)))
}

/// The digest of a bundle's modules uploaded with `texts`.
pub fn bundle_digest<'a>(
    modules: impl IntoIterator<Item = (&'a str, &'a [u8])>,
    texts: &[(String, String)],
) -> String {
    digest_with(modules, texts)
}
