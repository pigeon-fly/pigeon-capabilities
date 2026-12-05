//! The space's mail settings, `capabilities."email.receive".options` on its record: which
//! addresses exist, whether the catch-all stores the rest, and where mail is forwarded.
//! Ported from the platform's `capabilities/email.rs` (`field_problems`, `valid_destination`)
//! and `datastore::EmailConfig`, with the record's `data.email` flattened into plain options:
//!
//! ```toml
//! [capabilities."email.receive".options]
//! domain = "example.test"          # optional; default: the space's primary zone
//! addresses = ["hello"]            # local parts that exist
//! catch_all = true                 # store mail for any other local part
//! forward_to = "user@example.test" # optional: one destination (verified by Email Routing)
//! forward_scope = "listed"         # "listed" (only `addresses`) or "all"
//! ```

use std::collections::BTreeSet;

use pigeon_kit::options::{OptionSpec, validate};
use pigeon_kit::{Problem, Problems};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::codes;

/// The mailbox of mail for an address that is not listed.
pub const CATCH_ALL: &str = "catch-all";

/// A DNS name, lowercase: labels of letters, digits and `-`, at least two.
pub const DOMAIN_PATTERN: &str =
    r"([a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?";
/// A listed local part, lowercase: 1 to 64 of `a-z`, `0-9`, `.`, `_`, `-`, not starting or
/// ending with a dot.
pub const LOCAL_PATTERN: &str = r"[a-z0-9_-]([a-z0-9._-]{0,62}[a-z0-9_-])?";
/// A forward destination, lowercase: a local part, `@`, a DNS name.
pub const DESTINATION_PATTERN: &str =
    r"[^@\s]{1,64}@([a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?";

/// Which mail is forwarded.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    /// Only mail to a listed address.
    #[default]
    Listed,
    /// Everything stored, the catch-all's mail too.
    All,
}

impl Scope {
    pub fn word(self) -> &'static str {
        match self {
            Scope::Listed => "listed",
            Scope::All => "all",
        }
    }
}

/// The settings, checked and normalised (lowercase).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settings {
    /// The domain mail is received on; `None`: the space's primary zone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub domain: Option<String>,
    /// The listed local parts, in the order given.
    #[serde(default)]
    pub addresses: Vec<String>,
    /// Store mail for a local part that is not listed (in the `catch-all` mailbox).
    pub catch_all: bool,
    /// The one forward destination; `None`: nothing is forwarded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forward_to: Option<String>,
    pub forward_scope: Scope,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            domain: None,
            addresses: Vec::new(),
            catch_all: true,
            forward_to: None,
            forward_scope: Scope::Listed,
        }
    }
}

/// The options `email.receive` takes, every one a plain [`OptionSpec`].
pub fn option_specs() -> Vec<OptionSpec> {
    vec![
        OptionSpec::string("domain")
            .label("Domain")
            .hint("The domain mail is received on, such as example.test; the space's primary zone when unset.")
            .pattern(DOMAIN_PATTERN)
            .max_len(253)
            .mono()
            .optional(),
        OptionSpec::list("addresses")
            .label("Addresses")
            .hint("The local parts that exist, such as hello: 1 to 64 of a-z, 0-9, '.', '_' and '-'.")
            .pattern(LOCAL_PATTERN)
            .max_len(64)
            .max(256)
            .optional(),
        OptionSpec::bool("catch_all")
            .label("Catch-all")
            .hint("Store mail sent to any other address of the domain.")
            .default(true),
        OptionSpec::string("forward_to")
            .label("Forward to")
            .hint("One address mail is forwarded to; Email Routing must have verified it.")
            .pattern(DESTINATION_PATTERN)
            .max_len(254)
            .mono()
            .optional(),
        OptionSpec::enumeration("forward_scope", &["listed", "all"])
            .label("Forward")
            .hint("listed: mail to the listed addresses only; all: everything stored.")
            .default("listed")
            .shown_if("forward_to"),
    ]
}

/// Whether `local` can be a listed address (`catch-all` is the mailbox of the rest).
pub fn valid_local(local: &str) -> bool {
    (1..=64).contains(&local.len())
        && local
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"._-".contains(&b))
        && !local.starts_with('.')
        && !local.ends_with('.')
        && local != CATCH_ALL
}

/// Whether `name` is a lowercase DNS name of at least two labels.
pub fn valid_domain(name: &str) -> bool {
    let labels: Vec<&str> = name.split('.').collect();
    name.len() <= 253
        && labels.len() >= 2
        && labels.iter().all(|l| {
            (1..=63).contains(&l.len())
                && l.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
                && !l.starts_with('-')
                && !l.ends_with('-')
        })
}

/// Whether `address` looks like a mailbox Email Routing can verify as a destination (the
/// platform's `valid_destination`).
pub fn valid_destination(address: &str) -> bool {
    let Some((local, domain)) = address.rsplit_once('@') else {
        return false;
    };
    !local.is_empty()
        && local.len() <= 64
        && valid_domain(&domain.to_ascii_lowercase())
        && !address.chars().any(|c| c.is_whitespace() || c.is_control())
}

/// The domain of an address, lowercase.
pub fn domain_of(address: &str) -> Option<String> {
    address
        .trim()
        .trim_matches(['<', '>'])
        .rsplit_once('@')
        .map(|(_, d)| d.to_ascii_lowercase())
}

fn lower(v: &Value) -> Value {
    match v {
        Value::String(s) => Value::String(s.trim().to_ascii_lowercase()),
        Value::Array(a) => Value::Array(a.iter().map(lower).collect()),
        other => other.clone(),
    }
}

impl Settings {
    /// The settings of a selection's (filled) options; none when mail is off or the options do
    /// not hold (then every message is refused as not set up).
    pub fn of_selection(options: Option<&serde_json::Map<String, Value>>) -> Option<Settings> {
        Settings::from_options(&Value::Object(options?.clone())).ok()
    }

    /// Reads and checks the options (`capabilities."email.receive".options`): each against
    /// [`option_specs`] (kit's `options.*` codes), then the rules across them. Text is
    /// lowercased and trimmed first.
    pub fn from_options(options: &Value) -> Result<Settings, Problems> {
        let normal = match options {
            Value::Object(o) => Value::Object(
                o.iter()
                    .map(|(k, v)| {
                        let v = if k == "catch_all" {
                            v.clone()
                        } else {
                            lower(v)
                        };
                        (k.clone(), v)
                    })
                    .collect(),
            ),
            other => other.clone(),
        };
        validate(&option_specs(), &normal).check()?;
        let text = |k: &str| {
            normal[k]
                .as_str()
                .map(str::to_owned)
                .filter(|s| !s.is_empty())
        };
        let settings = Settings {
            domain: text("domain"),
            addresses: normal["addresses"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|v| v.as_str().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default(),
            catch_all: normal["catch_all"].as_bool().unwrap_or(true),
            forward_to: text("forward_to"),
            forward_scope: match text("forward_scope").as_deref() {
                Some("all") => Scope::All,
                _ => Scope::Listed,
            },
        };
        settings.problems(None).into_result(settings)
    }

    /// The settings as options again (what a write proposes for the record).
    pub fn to_options(&self) -> Value {
        let mut o = serde_json::Map::new();
        if let Some(d) = &self.domain {
            o.insert("domain".into(), Value::from(d.as_str()));
        }
        o.insert("addresses".into(), Value::from(self.addresses.clone()));
        o.insert("catch_all".into(), Value::from(self.catch_all));
        if let Some(t) = &self.forward_to {
            o.insert("forward_to".into(), Value::from(t.as_str()));
            o.insert(
                "forward_scope".into(),
                Value::from(self.forward_scope.word()),
            );
        }
        Value::Object(o)
    }

    /// The rules across the options, with `domain` the receiving domain when known (the
    /// settings' own, else the space's primary zone).
    pub fn problems(&self, primary_zone: Option<&str>) -> Problems {
        let mut out = Problems::new();
        if let Some(d) = &self.domain
            && !valid_domain(d)
        {
            out.push(
                Problem::error(codes::DOMAIN, format!("{d} is not a domain name."))
                    .at_path("domain"),
            );
        }
        let mut seen = BTreeSet::new();
        for (i, local) in self.addresses.iter().enumerate() {
            if !valid_local(local) {
                out.push(
                    Problem::error(
                        codes::ADDRESS,
                        format!(
                            "\"{local}\" is not a listed address: use 1 to 64 of a-z, 0-9, '.', '_' and '-', not \"{CATCH_ALL}\"."
                        ),
                    )
                    .at_path(format!("addresses.{i}")),
                );
            } else if !seen.insert(local.as_str()) {
                out.push(
                    Problem::error(codes::ADDRESS, format!("\"{local}\" is listed twice."))
                        .at_path(format!("addresses.{i}")),
                );
            }
        }
        if !self.catch_all && self.addresses.is_empty() {
            out.push(
                Problem::error(
                    codes::RECEIVES_NOTHING,
                    "With no address listed and the catch-all off, no mail is received: list an address or turn the catch-all on.",
                )
                .at_path("catch_all"),
            );
        }
        if let Some(to) = &self.forward_to {
            if !valid_destination(to) {
                out.push(
                    Problem::error(
                        codes::DESTINATION,
                        format!("\"{to}\" is not a forward destination address."),
                    )
                    .at_path("forward_to"),
                );
            }
            let receiving = self.domain.as_deref().or(primary_zone);
            if let (Some(d), Some(dest)) = (receiving, domain_of(to))
                && dest == d
            {
                out.push(
                    Problem::error(
                        codes::SELF_FORWARD,
                        format!(
                            "Mail received on {d} cannot be forwarded to an address on {d}: it would come back."
                        ),
                    )
                    .at_path("forward_to"),
                );
            }
            if self.forward_scope == Scope::Listed && self.addresses.is_empty() {
                out.push(
                    Problem::error(
                        codes::FORWARD_NOTHING,
                        "Forwarding only listed addresses, with none listed, forwards nothing: list an address or forward all.",
                    )
                    .at_path("forward_scope"),
                );
            }
        }
        out
    }

    /// The receiving domain: the settings' own, else `primary_zone`.
    pub fn domain_or(&self, primary_zone: Option<&str>) -> Option<String> {
        self.domain
            .clone()
            .or_else(|| primary_zone.map(|z| z.trim().to_ascii_lowercase()))
            .filter(|d| !d.is_empty())
    }

    /// Whether `local` is listed.
    pub fn listed(&self, local: &str) -> bool {
        self.addresses.iter().any(|a| a == local)
    }

    /// Every destination mail may be forwarded to (none or one).
    pub fn destinations(&self) -> Vec<String> {
        self.forward_to.iter().cloned().collect()
    }
}
