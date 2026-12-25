//! A space's own app (docs/apps.md): what its `apps.publish` selection says, for the parts of
//! the Worker that serve it.

use pigeon_spaces::Record;
use serde_json::Value;

/// The capability a space selects for its app.
pub const APPS_PUBLISH: &str = "apps.publish";

/// What the selection says that serving the app needs. Never a secret: a slot is its name.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AppSettings {
    pub bundle_id: String,
    pub team_id: String,
    /// The association file, OAuth and the contract are served to the app.
    pub sign_in: bool,
    /// Pushes are sent (with `apns_key` and `apns_key_id`).
    pub push: bool,
    pub apns_key_id: String,
    /// The Worker secret holding the APNs key: `NAME` of `${NAME}`.
    pub apns_key_slot: Option<String>,
}

impl AppSettings {
    /// The space's app; none when the record does not select one. The record as written: its
    /// `${NAME}`s not filled.
    pub fn of(record: &Record) -> Option<AppSettings> {
        let o = &record.capabilities.get(APPS_PUBLISH)?.options;
        let text = |k: &str| o.get(k).and_then(Value::as_str).unwrap_or("").to_owned();
        let on = |k: &str| o.get(k).and_then(Value::as_bool).unwrap_or(false);
        let slot = |k: &str| {
            text(k)
                .strip_prefix("${")
                .and_then(|s| s.strip_suffix('}'))
                .map(str::to_owned)
        };
        Some(AppSettings {
            bundle_id: text("bundle_id"),
            team_id: text("team_id"),
            sign_in: on("sign_in"),
            push: on("push"),
            apns_key_id: text("apns_key_id"),
            apns_key_slot: slot("apns_key"),
        })
    }
}
