//! A space's host settings: `.pigeon/host.toml`, what the record does not name and the runtime
//! needs to plan, apply and serve it (design.md, "The runtime: hosts as data").
//!
//! One type for every host: where the host keeps its own objects (the ledger, the site's last
//! manifest, what it uploaded), the mail bucket, the Worker's compatibility date, a borrower's
//! lender ([`LenderPin`]) or a lender's lease table, lending key and origins ([`LeaseHost`]),
//! and the runtime's pin (`runtime`, `bundle`). The two hosts' own `host/host.toml` files read
//! as they are; [`convert`] writes one as `.pigeon/host.toml` with the runtime pinned.

use std::collections::BTreeMap;

use pigeon_kit::{Problem, Problems};
use serde::{Deserialize, Serialize};

/// Where the settings live in a space's repository.
pub const PATH: &str = ".pigeon/host.toml";

/// Where the hosts kept them before the runtime.
pub const OLD_PATH: &str = "host/host.toml";

/// An object in a bucket: where a host keeps its own.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Location {
    pub bucket: String,
    pub key: String,
}

/// A space's host settings (`.pigeon/host.toml`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HostSettings {
    /// The runtime version the space runs (`pigeon-runtime-worker`'s); empty before the
    /// runtime (a host with code of its own).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub runtime: String,
    /// The runtime's Worker bundle by its modules' digest (`sha256:…`): what the plan uploads.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub bundle: String,
    /// What the plan's digest is taken as (`<host>.host.plan`); empty: the record's id.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub host: String,
    /// The Cloudflare account the space runs in (32 lowercase hex), for a record whose account
    /// is `home` and so names none. Empty: the record's linked account, or the environment's.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub account: String,
    /// The R2 bucket received mail is stored in.
    pub mail_bucket: String,
    /// Where pigeon's ledger of this space is kept.
    pub ledger: Location,
    /// Where the manifest of the site's last publish is kept.
    pub manifest: Location,
    /// The host's own record of what it uploaded (the Worker bundle's digest).
    pub uploads: Location,
    /// The Worker's compatibility date.
    pub compatibility_date: String,
    /// `Cache-Control` for files under `static/` (the template's own files carry theirs).
    #[serde(default = "static_cache")]
    pub static_cache: String,
    /// The site's `Content-Security-Policy`; empty: the runtime's strict one (its own styles
    /// and images, no script, no frames, no forms).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub csp: String,
    /// The console and its executor run in the space's Worker.
    #[serde(default, skip_serializing_if = "is_false")]
    pub console: bool,
    /// A borrower: the space that lends it its name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lender: Option<LenderPin>,
    /// A lender: where the lease table the Worker forwards lent names by is kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub leases: Option<Location>,
    /// A lender: where the lending key's public half is kept (its seed is the Worker secret
    /// `LEND_KEY`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lend_key: Option<Location>,
    /// A lender: per name the record lends (`[[lend]] name`), where it is forwarded.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub lend: BTreeMap<String, LeaseHost>,
}

fn static_cache() -> String {
    "public, max-age=3600".into()
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// The lender, as a borrower pins it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LenderPin {
    /// The lending space's id.
    pub space: String,
    /// The lent name, in full (`<name>.<zone>`): the only host the Worker answers for.
    pub name: String,
    /// What the lease grants (`site`, `console`, `mail`), as the lender's `[[lend]]` writes it.
    #[serde(rename = "for")]
    pub uses: Vec<String>,
    /// The lender's Ed25519 public key, base64url without padding; empty until the lender has
    /// made it (then the Worker refuses every request).
    #[serde(default)]
    pub key: String,
}

impl LenderPin {
    /// The name's label and the zone it is under.
    pub fn split(&self) -> Option<(&str, &str)> {
        self.name
            .split_once('.')
            .filter(|(l, z)| !l.is_empty() && z.contains('.'))
    }
}

/// What a lender's `[[lend]]` row does not name: the borrower's origin and where a copy of the
/// name's mail goes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LeaseHost {
    /// `https://<script>.<sub>.workers.dev`: the borrower's protected origin.
    pub origin: String,
    /// A copy of the name's mail, to a destination verified in this account; `${FORWARD_TO}`
    /// is the Worker's `FORWARD_TO`. Unset: handed over only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forward_to: Option<String>,
}

fn one(code: pigeon_kit::Code, message: String) -> Problems {
    Problems::one(Problem::error(code, message))
}

impl HostSettings {
    /// Reads settings from their text; `file` names it in problems.
    pub fn parse(file: &str, text: &str) -> Result<Self, Problems> {
        let s: HostSettings =
            toml::from_str(text).map_err(|e| one(crate::codes::HOST, format!("{file}: {e}")))?;
        let problems = s.check();
        if problems.has_errors() {
            return Err(problems);
        }
        Ok(s)
    }

    /// Whether the settings hold alone: a borrower lends nothing, a lender's leases and key
    /// are kept somewhere, the pin is whole.
    pub fn check(&self) -> Problems {
        let mut out = Problems::new();
        let mut err = |m: String| out.push(Problem::error(crate::codes::HOST, m));
        if self.lender.is_some()
            && (self.leases.is_some() || self.lend_key.is_some() || !self.lend.is_empty())
        {
            err("a borrower ([lender]) lends nothing: no [leases], [lend_key] or [lend]".into());
        }
        if !self.lend.is_empty() && (self.leases.is_none() || self.lend_key.is_none()) {
            err("[lend] needs [leases] and [lend_key]: where the Worker reads them".into());
        }
        if let Some(l) = &self.lender
            && l.split().is_none()
        {
            err(format!("[lender] name `{}` is not <name>.<zone>", l.name));
        }
        if !self.bundle.is_empty() && self.runtime.is_empty() {
            err("`bundle` pins a runtime's bundle: `runtime` names its version".into());
        }
        if !self.bundle.is_empty() && !is_digest(&self.bundle) {
            err(format!("`bundle` `{}` is not sha256:<64 hex>", self.bundle));
        }
        if self.csp.contains(['\r', '\n']) {
            err("`csp` is one line".into());
        }
        if !self.account.is_empty() && !is_account(&self.account) {
            err(format!(
                "`account` `{}` is not 32 lowercase hex",
                self.account
            ));
        }
        out
    }

    /// What the plan's digest is taken as: `host`, else the record's id.
    pub fn host_name<'a>(&'a self, record_id: &'a str) -> &'a str {
        if self.host.is_empty() {
            record_id
        } else {
            &self.host
        }
    }

    /// The text as `.pigeon/host.toml` keeps it.
    pub fn to_toml(&self) -> Result<String, Problems> {
        toml::to_string(self).map_err(|e| one(crate::codes::HOST, e.to_string()))
    }
}

fn is_digest(s: &str) -> bool {
    s.strip_prefix("sha256:")
        .is_some_and(|h| h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit()))
}

fn is_account(s: &str) -> bool {
    s.len() == 32 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// `host/host.toml` as `.pigeon/host.toml`: its comments kept, the runtime pinned at the top,
/// and `console = true` for a host whose Worker ran the console. Refused when it does not read.
pub fn convert(old: &str, runtime: &str, bundle: &str, console: bool) -> Result<String, Problems> {
    HostSettings::parse(OLD_PATH, old)?;
    let mut head = String::from(
        "# The space's host settings: what the record does not name. The runtime\n\
         # (pigeon-capabilities, runtime/) reads them; `runtime` and `bundle` pin its version.\n",
    );
    if !runtime.is_empty() {
        head.push_str(&format!("runtime = \"{runtime}\"\n"));
    }
    if !bundle.is_empty() {
        head.push_str(&format!("bundle = \"{bundle}\"\n"));
    }
    if console {
        head.push_str(
            "# The console and its executor run in the space's Worker.\nconsole = true\n",
        );
    }
    head.push('\n');
    let text = format!("{head}{old}");
    HostSettings::parse(PATH, &text)?;
    Ok(text)
}

#[cfg(test)]
mod tests;
