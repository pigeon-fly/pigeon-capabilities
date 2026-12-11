//! The space's mail settings, `capabilities."email.receive".options` on its record: which
//! addresses exist, whether the catch-all stores the rest, and where mail is forwarded.
//! They are plain options:
//!
//! ```toml
//! [capabilities."email.receive".options]
//! domain = "example.test"          # optional; default: the space's primary zone
//! addresses = ["hello"]            # local parts that exist
//! catch_all = true                 # store mail for any other local part
//! forward_to = "user@example.test" # optional: one destination (verified by Email Routing)
//! forward_scope = "listed"         # "listed" (only `addresses`) or "all"
//! ```
//!
//! Or mail on several of the space's zones, each a row of `domains` keyed by its name, whose
//! values override the top-level ones (which are then the defaults of every row); `domain` is
//! not set with it:
//!
//! ```toml
//! [capabilities."email.receive".options]
//! addresses = ["mail"]
//! forward_to = "a@example.org"
//! forward_scope = "all"
//! [capabilities."email.receive".options.domains."example-b.test"]
//! [capabilities."email.receive".options.domains."example-c.test"]
//! forward_to = "b@example.org"
//! ```

use std::collections::{BTreeMap, BTreeSet};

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

/// One mail domain's own options (a row of `domains`): each set one overrides the top-level
/// value for mail to that domain.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DomainOptions {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub addresses: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub catch_all: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forward_to: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forward_scope: Option<Scope>,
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
    /// The mail domains, by name (lowercase, no trailing dot), each with its own options; empty:
    /// the one domain is `domain` (or the primary zone).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub domains: BTreeMap<String, DomainOptions>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            domain: None,
            addresses: Vec::new(),
            catch_all: true,
            forward_to: None,
            forward_scope: Scope::Listed,
            domains: BTreeMap::new(),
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
        OptionSpec::rows(
            "domains",
            vec![
                OptionSpec::string("name")
                    .label("Domain")
                    .hint("A zone of the space mail is received on, such as example.test.")
                    .pattern(DOMAIN_PATTERN)
                    .max_len(253)
                    .mono(),
                OptionSpec::list("addresses")
                    .label("Addresses")
                    .hint("The local parts that exist on this domain; the top-level addresses when unset.")
                    .pattern(LOCAL_PATTERN)
                    .max_len(64)
                    .max(256)
                    .optional(),
                OptionSpec::bool("catch_all")
                    .label("Catch-all")
                    .hint("Store mail sent to any other address of this domain; the top-level catch-all when unset.")
                    .optional(),
                OptionSpec::string("forward_to")
                    .label("Forward to")
                    .hint("One address this domain's mail is forwarded to; the top-level one when unset.")
                    .pattern(DESTINATION_PATTERN)
                    .max_len(254)
                    .mono()
                    .optional(),
                OptionSpec::enumeration("forward_scope", &["listed", "all"])
                    .label("Forward")
                    .hint("listed or all; the top-level scope when unset.")
                    .optional(),
            ],
        )
        .label("Mail domains")
        .hint("Several of the space's zones that receive mail, each with its own addresses, catch-all and forward; the top-level options are their defaults. Not with `domain`.")
        .key("name")
        .map()
        .max(64)
        .optional(),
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

/// Whether `address` looks like a mailbox Email Routing can verify as a destination.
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

/// A domain name as a key of `domains`: trimmed, lowercase, without a trailing dot.
pub fn normal_domain(name: &str) -> String {
    name.trim().trim_end_matches('.').to_ascii_lowercase()
}

/// An options object with its text lowercased and trimmed (`catch_all` as it is).
fn lower_fields(o: &serde_json::Map<String, Value>) -> serde_json::Map<String, Value> {
    o.iter()
        .map(|(k, v)| {
            let v = if k == "catch_all" {
                v.clone()
            } else {
                lower(v)
            };
            (k.clone(), v)
        })
        .collect()
}

/// `domains` normalised: names as [`normal_domain`], each row's text lowercased; a row given
/// as nothing (null) is an empty row. Two names that are one once normalised are a problem.
fn normal_domains(v: &Value, out: &mut Problems) -> Value {
    let Value::Object(o) = v else {
        return v.clone();
    };
    let mut rows = serde_json::Map::new();
    for (k, row) in o {
        let name = normal_domain(k);
        let row = match row {
            Value::Object(r) => Value::Object(lower_fields(r)),
            Value::Null => Value::Object(serde_json::Map::new()),
            other => other.clone(),
        };
        if rows.insert(name.clone(), row).is_some() {
            out.push(
                Problem::error(codes::DOMAINS, format!("{name} is listed twice."))
                    .at_path(format!("domains.{name}")),
            );
        }
    }
    Value::Object(rows)
}

fn text_at(v: &Value, k: &str) -> Option<String> {
    v[k].as_str().map(str::to_owned).filter(|s| !s.is_empty())
}

fn scope_at(v: &Value, k: &str) -> Option<Scope> {
    match text_at(v, k).as_deref() {
        Some("all") => Some(Scope::All),
        Some("listed") => Some(Scope::Listed),
        _ => None,
    }
}

fn list_at(v: &Value, k: &str) -> Option<Vec<String>> {
    v[k].as_array().map(|a| {
        a.iter()
            .filter_map(|v| v.as_str().map(str::to_owned))
            .collect()
    })
}

/// Where a value of the domain `name`'s effective settings comes from: its own row when it
/// sets it, else the top level.
fn path_of(name: &str, own: bool, field: &str) -> String {
    if own {
        format!("domains.{name}.{field}")
    } else {
        field.to_owned()
    }
}

/// Each listed local part in `list` that is invalid or listed twice, at `at.<i>`.
fn address_problems(list: &[String], at: &str, out: &mut Problems) {
    let mut seen = BTreeSet::new();
    for (i, local) in list.iter().enumerate() {
        if !valid_local(local) {
            out.push(
                Problem::error(
                    codes::ADDRESS,
                    format!(
                        "\"{local}\" is not a listed address: use 1 to 64 of a-z, 0-9, '.', '_' and '-', not \"{CATCH_ALL}\"."
                    ),
                )
                .at_path(format!("{at}.{i}")),
            );
        } else if !seen.insert(local.as_str()) {
            out.push(
                Problem::error(codes::ADDRESS, format!("\"{local}\" is listed twice."))
                    .at_path(format!("{at}.{i}")),
            );
        }
    }
}

fn destination_problem(to: &str, at: &str, out: &mut Problems) {
    if !valid_destination(to) {
        out.push(
            Problem::error(
                codes::DESTINATION,
                format!("\"{to}\" is not a forward destination address."),
            )
            .at_path(at),
        );
    }
}

/// What one mail domain's flat settings `s` receive and forward: nothing received, a
/// destination on any of `receiving` (it would come back), nothing forwarded; each at
/// `path(field)`; with `destination`, whether the destination is an address too.
fn flow_problems(
    s: &Settings,
    receiving: Vec<&str>,
    destination: bool,
    path: impl Fn(&str) -> String,
    out: &mut Problems,
) {
    if !s.catch_all && s.addresses.is_empty() {
        out.push(
            Problem::error(
                codes::RECEIVES_NOTHING,
                "With no address listed and the catch-all off, no mail is received: list an address or turn the catch-all on.",
            )
            .at_path(path("catch_all")),
        );
    }
    let Some(to) = &s.forward_to else {
        return;
    };
    if destination {
        destination_problem(to, &path("forward_to"), out);
    }
    if let Some(dest) = domain_of(to)
        && let Some(d) = receiving.iter().find(|d| **d == dest)
    {
        let here = s.domain.as_deref().unwrap_or(d);
        out.push(
            Problem::error(
                codes::SELF_FORWARD,
                format!(
                    "Mail received on {here} cannot be forwarded to an address on {d}: it would come back."
                ),
            )
            .at_path(path("forward_to")),
        );
    }
    if s.forward_scope == Scope::Listed && s.addresses.is_empty() {
        out.push(
            Problem::error(
                codes::FORWARD_NOTHING,
                "Forwarding only listed addresses, with none listed, forwards nothing: list an address or forward all.",
            )
            .at_path(path("forward_scope")),
        );
    }
}

impl Settings {
    /// Reads and checks the options (`capabilities."email.receive".options`): each against
    /// [`option_specs`] (kit's `options.*` codes), then the rules across them. Text is
    /// lowercased and trimmed first.
    pub fn from_options(options: &Value) -> Result<Settings, Problems> {
        let mut early = Problems::new();
        let normal = match options {
            Value::Object(o) => {
                let mut o = lower_fields(o);
                if let Some(d) = options.get("domains") {
                    o.insert("domains".into(), normal_domains(d, &mut early));
                }
                Value::Object(o)
            }
            other => other.clone(),
        };
        early.extend(validate(&option_specs(), &normal));
        early.check()?;
        let domains = normal["domains"]
            .as_object()
            .map(|o| {
                o.iter()
                    .map(|(name, row)| {
                        let options = DomainOptions {
                            addresses: list_at(row, "addresses"),
                            catch_all: row["catch_all"].as_bool(),
                            forward_to: text_at(row, "forward_to"),
                            forward_scope: scope_at(row, "forward_scope"),
                        };
                        (name.clone(), options)
                    })
                    .collect()
            })
            .unwrap_or_default();
        let settings = Settings {
            domain: text_at(&normal, "domain"),
            addresses: list_at(&normal, "addresses").unwrap_or_default(),
            catch_all: normal["catch_all"].as_bool().unwrap_or(true),
            forward_to: text_at(&normal, "forward_to"),
            forward_scope: scope_at(&normal, "forward_scope").unwrap_or_default(),
            domains,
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
        if !self.domains.is_empty() {
            let rows: serde_json::Map<String, Value> = self
                .domains
                .iter()
                .map(|(name, row)| {
                    let mut r = serde_json::Map::new();
                    if let Some(a) = &row.addresses {
                        r.insert("addresses".into(), Value::from(a.clone()));
                    }
                    if let Some(c) = row.catch_all {
                        r.insert("catch_all".into(), Value::from(c));
                    }
                    if let Some(t) = &row.forward_to {
                        r.insert("forward_to".into(), Value::from(t.as_str()));
                    }
                    if let Some(s) = row.forward_scope {
                        r.insert("forward_scope".into(), Value::from(s.word()));
                    }
                    (name.clone(), Value::Object(r))
                })
                .collect();
            o.insert("domains".into(), Value::Object(rows));
        }
        Value::Object(o)
    }

    /// The rules across the options, with `primary_zone` the receiving domain when the
    /// settings name none. With `domains`, the rules about what is received and forwarded hold
    /// for each mail domain's effective settings, and no destination may be on any of them.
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
        if self.domain.is_some() && !self.domains.is_empty() {
            out.push(
                Problem::error(
                    codes::DOMAINS,
                    "Set either `domain` (one mail domain) or `domains` (several), not both.",
                )
                .at_path("domains"),
            );
        }
        address_problems(&self.addresses, "addresses", &mut out);
        if self.domains.is_empty() {
            let receiving = self.domain.as_deref().or(primary_zone);
            flow_problems(
                self,
                receiving.into_iter().collect(),
                true,
                |f| f.to_owned(),
                &mut out,
            );
            return out;
        }
        if let Some(to) = &self.forward_to {
            destination_problem(to, "forward_to", &mut out);
        }
        let mail_domains: Vec<&str> = self.domains.keys().map(String::as_str).collect();
        // A value the top level gives every domain is reported once, at the top level.
        let mut seen: BTreeSet<(String, String)> = BTreeSet::new();
        for (name, row) in &self.domains {
            if !valid_domain(name) {
                out.push(
                    Problem::error(codes::DOMAIN, format!("{name} is not a domain name."))
                        .at_path(format!("domains.{name}")),
                );
            }
            if let Some(a) = &row.addresses {
                address_problems(a, &format!("domains.{name}.addresses"), &mut out);
            }
            if let Some(to) = &row.forward_to {
                destination_problem(to, &format!("domains.{name}.forward_to"), &mut out);
            }
            let effective = self.effective(name, row);
            let mut mine = Problems::new();
            let path = |field: &str| {
                let own = match field {
                    "catch_all" => row.catch_all.is_some() || row.addresses.is_some(),
                    "forward_to" => row.forward_to.is_some(),
                    "forward_scope" => row.forward_scope.is_some() || row.addresses.is_some(),
                    _ => true,
                };
                path_of(name, own, field)
            };
            flow_problems(&effective, mail_domains.clone(), false, path, &mut mine);
            for p in mine {
                if seen.insert((p.code.as_str().to_owned(), format!("{:?}", p.at))) {
                    out.push(p);
                }
            }
        }
        out
    }

    /// The mail domains: the names of `domains`, else the one receiving domain
    /// ([`Settings::domain_or`]); empty when there is none.
    pub fn mail_domains(&self, primary_zone: Option<&str>) -> Vec<String> {
        if self.domains.is_empty() {
            self.domain_or(primary_zone).into_iter().collect()
        } else {
            self.domains.keys().cloned().collect()
        }
    }

    /// The flat settings mail to `domain` is received with: `domain` set, no `domains`, each
    /// value of its row over the top-level one. `None` when `domain` is not a mail domain.
    pub fn for_domain(&self, domain: &str, primary_zone: Option<&str>) -> Option<Settings> {
        let domain = normal_domain(domain);
        if self.domains.is_empty() {
            if !self.mail_domains(primary_zone).contains(&domain) {
                return None;
            }
            return Some(Settings {
                domain: Some(domain),
                ..self.clone()
            });
        }
        let row = self.domains.get(&domain)?;
        Some(self.effective(&domain, row))
    }

    fn effective(&self, domain: &str, row: &DomainOptions) -> Settings {
        Settings {
            domain: Some(domain.to_owned()),
            addresses: row
                .addresses
                .clone()
                .unwrap_or_else(|| self.addresses.clone()),
            catch_all: row.catch_all.unwrap_or(self.catch_all),
            forward_to: row.forward_to.clone().or_else(|| self.forward_to.clone()),
            forward_scope: row.forward_scope.unwrap_or(self.forward_scope),
            domains: BTreeMap::new(),
        }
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn several() -> Settings {
        Settings::from_options(&json!({
            "addresses": ["mail"],
            "forward_to": "a@example.org",
            "forward_scope": "all",
            "domains": {
                "Example-B.test.": {},
                "example-c.test": { "forward_to": "B@example.org", "catch_all": false },
            },
        }))
        .expect("settings hold")
    }

    fn paths(p: &Problems) -> Vec<(String, String)> {
        p.iter()
            .map(|p| {
                let at = match &p.at {
                    Some(pigeon_kit::problem::Location::Path(s)) => s.clone(),
                    other => format!("{other:?}"),
                };
                (p.code.as_str().to_owned(), at)
            })
            .collect()
    }

    #[test]
    fn domains_are_normalised_and_listed() {
        let s = several();
        assert_eq!(
            s.domains.keys().collect::<Vec<_>>(),
            ["example-b.test", "example-c.test"]
        );
        assert_eq!(
            s.mail_domains(Some("example.test")),
            ["example-b.test", "example-c.test"]
        );
        let one = Settings::default();
        assert_eq!(one.mail_domains(Some("Example.test")), ["example.test"]);
        assert!(one.mail_domains(None).is_empty());
    }

    #[test]
    fn a_row_overrides_the_top_level() {
        let s = several();
        let b = s.for_domain("example-b.test", None).expect("b");
        assert_eq!(b.domain.as_deref(), Some("example-b.test"));
        assert_eq!(b.addresses, ["mail"]);
        assert!(b.catch_all);
        assert_eq!(b.forward_to.as_deref(), Some("a@example.org"));
        assert_eq!(b.forward_scope, Scope::All);
        assert!(b.domains.is_empty());
        let c = s.for_domain("EXAMPLE-C.test.", None).expect("c");
        assert_eq!(c.forward_to.as_deref(), Some("b@example.org"));
        assert!(!c.catch_all);
        assert_eq!(c.forward_scope, Scope::All);
        assert_eq!(s.for_domain("example.test", Some("example.test")), None);
    }

    #[test]
    fn one_domain_is_the_settings_themselves() {
        let s = Settings {
            addresses: vec!["hello".into()],
            ..Settings::default()
        };
        let e = s
            .for_domain("example.test", Some("example.test"))
            .expect("one");
        assert_eq!(
            e,
            Settings {
                domain: Some("example.test".into()),
                ..s.clone()
            }
        );
        assert_eq!(s.for_domain("example-b.test", Some("example.test")), None);
        assert_eq!(s.for_domain("example.test", None), None);
    }

    #[test]
    fn domains_round_trip() {
        let s = several();
        let again = Settings::from_options(&s.to_options()).expect("again");
        assert_eq!(again, s);
        assert_eq!(
            s.to_options()["domains"],
            json!({
                "example-b.test": {},
                "example-c.test": { "forward_to": "b@example.org", "catch_all": false },
            })
        );
        // Without domains, the options say nothing of them.
        assert!(Settings::default().to_options().get("domains").is_none());
    }

    #[test]
    fn a_domain_with_domains_is_refused() {
        let err = Settings::from_options(&json!({
            "domain": "example.test",
            "domains": { "example-b.test": {} },
        }))
        .unwrap_err();
        assert_eq!(
            paths(&err),
            [("email.receive.domains".to_owned(), "domains".to_owned())]
        );
    }

    #[test]
    fn a_name_twice_once_normalised_is_refused() {
        let err = Settings::from_options(&json!({
            "domains": { "example-b.test": {}, "Example-B.test.": {} },
        }))
        .unwrap_err();
        assert_eq!(paths(&err)[0].0, "email.receive.domains");
    }

    #[test]
    fn each_domain_is_checked_on_its_own() {
        let s = Settings {
            addresses: Vec::new(),
            forward_to: Some("user@example-c.test".into()),
            forward_scope: Scope::All,
            domains: BTreeMap::from([
                (
                    "example-b.test".to_owned(),
                    DomainOptions {
                        catch_all: Some(false),
                        ..DomainOptions::default()
                    },
                ),
                ("example-c.test".to_owned(), DomainOptions::default()),
                (
                    "example-d.test".to_owned(),
                    DomainOptions {
                        addresses: Some(vec!["Bad Name".into()]),
                        forward_to: Some("user@example.org".into()),
                        forward_scope: Some(Scope::Listed),
                        ..DomainOptions::default()
                    },
                ),
            ]),
            ..Settings::default()
        };
        assert_eq!(
            paths(&s.problems(Some("example.test"))),
            [
                (
                    "email.receive.receives_nothing".to_owned(),
                    "domains.example-b.test.catch_all".to_owned()
                ),
                // The top level's destination is on a mail domain: once, at the top level.
                (
                    "email.receive.self_forward".to_owned(),
                    "forward_to".to_owned()
                ),
                (
                    "email.receive.address".to_owned(),
                    "domains.example-d.test.addresses.0".to_owned()
                ),
            ]
        );
    }

    #[test]
    fn a_row_forwarding_nothing_is_refused_at_its_row() {
        let s = Settings {
            domains: BTreeMap::from([(
                "example-b.test".to_owned(),
                DomainOptions {
                    forward_to: Some("user@example.org".into()),
                    ..DomainOptions::default()
                },
            )]),
            ..Settings::default()
        };
        assert_eq!(
            paths(&s.problems(None)),
            [(
                "email.receive.forward_nothing".to_owned(),
                "forward_scope".to_owned()
            )]
        );
        let bad = Settings {
            domains: BTreeMap::from([(
                "example-b.test".to_owned(),
                DomainOptions {
                    forward_to: Some("not an address".into()),
                    forward_scope: Some(Scope::All),
                    ..DomainOptions::default()
                },
            )]),
            ..Settings::default()
        };
        assert_eq!(
            paths(&bad.problems(None)),
            [(
                "email.receive.destination".to_owned(),
                "domains.example-b.test.forward_to".to_owned()
            )]
        );
    }
}
