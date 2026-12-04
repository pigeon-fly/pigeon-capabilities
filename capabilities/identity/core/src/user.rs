//! Users and the rules about them (mapping.md, `users`: user and link rules). A user is a
//! person (`standard`), an agent or app (`service`), or a site visitor (`site:<host>`). Only a
//! person signs in to the console, approves, and is an admin; a service user acts for the
//! person it is linked to.

use std::fmt;

use pigeon_kit::{Problem, Problems};
use serde::{Deserialize, Serialize};

use crate::codes;

/// What kind of user.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum Kind {
    /// A person.
    Standard,
    /// An agent or an app, acting for a person once linked.
    Service,
    /// A visitor of one site host.
    Site(String),
}

impl fmt::Display for Kind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Kind::Standard => f.write_str("standard"),
            Kind::Service => f.write_str("service"),
            Kind::Site(host) => write!(f, "site:{host}"),
        }
    }
}

impl From<Kind> for String {
    fn from(k: Kind) -> String {
        k.to_string()
    }
}

impl TryFrom<String> for Kind {
    type Error = String;
    fn try_from(s: String) -> Result<Kind, String> {
        match s.as_str() {
            "standard" => Ok(Kind::Standard),
            "service" => Ok(Kind::Service),
            other => match other.strip_prefix("site:") {
                Some(host) if dns_name(host) => Ok(Kind::Site(host.to_ascii_lowercase())),
                _ => Err(format!(
                    "a user is standard, service, or site:<host> for a valid hostname, not `{other}`"
                )),
            },
        }
    }
}

/// Whether `host` is a DNS name: dot-separated labels of letters, digits and inner hyphens,
/// each 1 to 63 characters, at least two of them, at most 253 characters in all.
pub fn dns_name(host: &str) -> bool {
    let labels: Vec<&str> = host.split('.').collect();
    host.len() <= 253
        && labels.len() >= 2
        && labels.iter().all(|l| {
            !l.is_empty()
                && l.len() <= 63
                && !l.starts_with('-')
                && !l.ends_with('-')
                && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
}

/// A user.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct User {
    pub id: String,
    pub kind: Kind,
    pub name: String,
    #[serde(default)]
    pub created_ms: i64,
}

impl User {
    /// Whether it is a person.
    pub fn is_person(&self) -> bool {
        self.kind == Kind::Standard
    }
}

/// Who is calling: a user, and the person it acts for when it is a linked service user.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Caller {
    pub user: User,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acting_for: Option<User>,
}

/// The person `caller` acts as: themselves when a person, else the person a service user acts
/// for. A service user acting for no one, and a site visitor, is no person.
pub fn person_of(caller: &Caller) -> Option<&User> {
    match caller.user.kind {
        Kind::Standard => Some(&caller.user),
        Kind::Service => caller.acting_for.as_ref().filter(|u| u.is_person()),
        Kind::Site(_) => None,
    }
}

fn no(code: pigeon_kit::Code, msg: impl Into<String>) -> Problems {
    Problems::one(Problem::error(code, msg))
}

/// A display name as the invitation forms accept it: trimmed, 1 to 64 characters, none of them
/// control characters.
pub fn name(name: &str) -> Result<String, Problems> {
    let name = name.trim();
    let len = name.chars().count();
    if len == 0 || len > 64 || name.chars().any(char::is_control) {
        Err(Problems::one(
            Problem::error(
                codes::NAME,
                "a name is 1 to 64 characters, none of them control characters",
            )
            .at_path("name"),
        ))
    } else {
        Ok(name.to_owned())
    }
}

/// One or two uppercase letters for `name`: the first letters of its first and last words.
pub fn initials(name: &str) -> String {
    let words: Vec<&str> = name.split_whitespace().collect();
    let first = |w: &str| w.chars().next().map(|c| c.to_uppercase().to_string());
    match words.as_slice() {
        [] => "?".into(),
        [one] => first(one).unwrap_or_default(),
        [a, .., z] => [first(a), first(z)].into_iter().flatten().collect(),
    }
}

/// Whether a person who is an admin (`admin`) may do `what`, which only an admin does.
pub fn admin_only(admin: bool, what: &str) -> Result<(), Problems> {
    if admin {
        Ok(())
    } else {
        Err(no(codes::ADMIN_ONLY, format!("only an admin can {what}")))
    }
}

/// Whether a new user of `kind` may be made, `admin` from the start, when the platform has
/// `people` persons already and the site binding `site_scope`: only the platform's first
/// person is an admin from the start (the bootstrap), and only a site user has (and needs) an
/// approved site binding.
pub fn create(
    kind: &Kind,
    admin: bool,
    people: usize,
    site_scope: Option<&str>,
) -> Result<(), Problems> {
    let site = matches!(kind, Kind::Site(_));
    if site != site_scope.is_some() {
        return Err(no(
            codes::SCOPE,
            "only a site user has, and needs, an approved site binding",
        ));
    }
    if admin && (*kind != Kind::Standard || people > 0) {
        return Err(no(
            codes::BOOTSTRAP,
            "only the platform's first person is an admin from the start",
        ));
    }
    Ok(())
}

/// Why a person's last passkey cannot be removed.
pub const LAST_PASSKEY: &str = "this is the user's last passkey; add another first";
/// Why the last admin cannot go or be made a member.
pub const LAST_ADMIN: &str =
    "this is the platform's last admin; make another person an admin first";
/// Why a person cannot remove themselves.
pub const SELF_REMOVAL: &str = "you cannot remove yourself; another admin can";

/// Whether `person` (an admin or not) may remove a passkey of `owner`, who has `owner_keys`
/// passkeys: their own, or anyone's as an admin; never anyone's last.
pub fn passkey_removal(
    person: &str,
    admin: bool,
    owner: &str,
    owner_keys: usize,
) -> Result<(), Problems> {
    if person != owner {
        admin_only(admin, "remove another person's passkey")?;
    }
    if owner_keys <= 1 {
        return Err(no(codes::LAST_PASSKEY, LAST_PASSKEY));
    }
    Ok(())
}

/// Whether `target` may be made an admin (`make`) or a member, given today's `admins`: the last
/// admin stays one. Who asks is checked by [`admin_only`].
pub fn role_change(admins: &[String], target: &str, make: bool) -> Result<(), Problems> {
    if !make && admins.len() <= 1 && admins.iter().any(|a| a == target) {
        return Err(no(codes::LAST_ADMIN, LAST_ADMIN));
    }
    Ok(())
}

/// Whether `remover` (an admin or not) may remove the person `target`, given today's `admins`:
/// only an admin may, never themselves, and the last admin stays.
pub fn person_removal(
    remover: &str,
    admin: bool,
    admins: &[String],
    target: &str,
) -> Result<(), Problems> {
    admin_only(admin, "remove a user")?;
    if remover == target {
        return Err(no(codes::SELF_REMOVAL, SELF_REMOVAL));
    }
    if admins.len() <= 1 && admins.iter().any(|a| a == target) {
        return Err(no(codes::LAST_ADMIN, LAST_ADMIN));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_read_and_write_as_text() {
        let k: Kind = serde_json::from_str("\"site:Example.test\"").unwrap_or(Kind::Service);
        assert_eq!(k, Kind::Site("example.test".into()));
        assert_eq!(String::from(k), "site:example.test");
        assert!(serde_json::from_str::<Kind>("\"site:nodot\"").is_err());
        assert!(serde_json::from_str::<Kind>("\"robot\"").is_err());
    }

    #[test]
    fn initials_are_first_and_last() {
        assert_eq!(initials("Person B Example"), "PE");
        assert_eq!(initials("person"), "P");
        assert_eq!(initials("  "), "?");
    }
}
