//! Presets: Gmail, Fastmail and iCloud are IMAP with settings, not crates (design.md, "Gmail,
//! Fastmail and iCloud are presets"). A preset holds the host, port and TLS mode, the login and
//! password hints, the special-use mapping for servers that do not advertise it
//! (`[Gmail]/All Mail` is `\All`), and which mailboxes are left out by default. `plan` applies
//! one to a listing and the person's choice.

use pigeon_email::{INBOX, Mailbox, Skip, special_use};
use pigeon_kit::{Problem, Problems};
use serde::{Deserialize, Serialize};

use crate::codes::{self, problem};
use crate::names::encode_name;

/// The presets this crate carries, by name.
pub const NAMES: [&str; 4] = ["gmail", "fastmail", "icloud", "generic"];

const TEXTS: [(&str, &str); 4] = [
    ("gmail", include_str!("../presets/gmail.toml")),
    ("fastmail", include_str!("../presets/fastmail.toml")),
    ("icloud", include_str!("../presets/icloud.toml")),
    ("generic", include_str!("../presets/generic.toml")),
];

/// How the connection is protected.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tls {
    /// TLS from the first byte (port 993).
    Implicit,
    /// Plain, then `STARTTLS` before the login (Proton Mail Bridge on 1143).
    Starttls,
}

/// What the password is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PasswordKind {
    /// The account's own password.
    Password,
    /// A password made for one app at the provider.
    AppPassword,
    /// The password Proton Mail Bridge generates for this machine.
    Bridge,
}

/// A mailbox name a server uses for a special-use mailbox without saying so.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NamedUse {
    /// The raw name.
    pub mailbox: String,
    #[serde(rename = "use")]
    pub special_use: String,
}

/// One provider's settings.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Preset {
    pub name: String,
    pub title: String,
    /// None for `generic`: the person gives it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    pub port: u16,
    pub tls: Tls,
    /// What to log in with.
    pub login: String,
    pub password: PasswordKind,
    pub password_hint: String,
    /// The special-use attribute of a mailbox holding every message, when the provider has
    /// one (`\All`): an import of everything reads it alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub all_mail: Option<String>,
    /// Mailboxes left out of "everything" by their special use.
    #[serde(default)]
    pub skip_special_use: Vec<String>,
    /// Mailboxes left out of "everything" by raw name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skip_mailboxes: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub special_use: Vec<NamedUse>,
    /// Words for how this provider differs (`labels_are_folders`, `pinned_certificate`, …).
    #[serde(default)]
    pub quirks: Vec<String>,
    #[serde(default)]
    pub notes: Vec<String>,
}

/// Which mailboxes the person wants.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Which {
    /// Everything, but what the preset leaves out (junk, trash) and what another mailbox holds.
    #[default]
    All,
    /// The inbox alone.
    Inbox,
    /// The mailboxes named in `chosen`.
    Chosen,
}

/// The person's choice of mailboxes.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Selection {
    #[serde(default)]
    pub mailboxes: Which,
    /// Raw or shown names, for `chosen`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub chosen: Vec<String>,
}

/// Where to connect.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Endpoint {
    pub host: String,
    pub port: u16,
    pub tls: Tls,
}

/// A listing with the preset and the choice applied.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Plan {
    /// Every mailbox listed; those not read carry why.
    pub mailboxes: Vec<Mailbox>,
    /// Names chosen that the listing does not have.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub missing: Vec<String>,
}

impl Plan {
    /// The mailboxes read.
    pub fn read(&self) -> impl Iterator<Item = &Mailbox> {
        self.mailboxes.iter().filter(|m| m.skip.is_none())
    }
}

/// A preset by name (`email.imap.preset` for none).
pub fn preset(name: &str) -> Result<Preset, Problems> {
    let Some((_, text)) = TEXTS.iter().find(|(n, _)| *n == name) else {
        return Err(Problems::one(
            Problem::error(
                codes::PRESET,
                format!("there is no IMAP preset named {name}"),
            )
            .at_path("preset")
            .with("known", NAMES.to_vec()),
        ));
    };
    parse_preset(text)
}

/// Every preset this crate carries.
pub fn all() -> Result<Vec<Preset>, Problems> {
    NAMES.iter().map(|n| preset(n)).collect()
}

/// A preset from its TOML (a provider crate's own, such as Proton Mail Bridge's).
pub fn parse_preset(text: &str) -> Result<Preset, Problems> {
    let p: Preset = toml::from_str(text).map_err(|e| {
        problem(
            codes::PRESET,
            format!("an IMAP preset does not read: {}", e.message()),
        )
    })?;
    let mut out = Problems::new();
    for s in p
        .skip_special_use
        .iter()
        .chain(p.all_mail.iter())
        .chain(p.special_use.iter().map(|n| &n.special_use))
    {
        if special_use(s) != Some(s.as_str()) {
            out.push(Problem::error(
                codes::PRESET,
                format!("{} names {s}, which is not a special-use attribute", p.name),
            ));
        }
    }
    out.into_result(p)
}

/// Whether `host` can be a host name: 1 to 253 bytes of letters, digits, `-` and `.`, no
/// empty label.
pub fn valid_host(host: &str) -> bool {
    (1..=253).contains(&host.len())
        && host.split('.').all(|l| {
            (1..=63).contains(&l.len())
                && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                && !l.starts_with('-')
                && !l.ends_with('-')
        })
}

impl Preset {
    /// Where to connect: the preset's host and port, or the person's (`generic` needs a host).
    pub fn endpoint(&self, host: Option<&str>, port: Option<u16>) -> Result<Endpoint, Problems> {
        let host = host.or(self.host.as_deref()).ok_or_else(|| {
            Problems::one(
                Problem::error(
                    codes::PRESET,
                    format!("the {} preset needs a host", self.name),
                )
                .at_path("host"),
            )
        })?;
        if !valid_host(host) {
            return Err(Problems::one(
                Problem::error(codes::PRESET, "the host is not a host name").at_path("host"),
            ));
        }
        let port = port.unwrap_or(self.port);
        if port == 0 {
            return Err(Problems::one(
                Problem::error(codes::PRESET, "the port is 1 to 65535").at_path("port"),
            ));
        }
        Ok(Endpoint {
            host: host.to_ascii_lowercase(),
            port,
            tls: self.tls,
        })
    }

    /// The listing with special-use attributes added from the preset's names, where the
    /// server gave a mailbox none.
    pub fn with_special_use(&self, mut mailboxes: Vec<Mailbox>) -> Vec<Mailbox> {
        for m in &mut mailboxes {
            if !m.special_use.is_empty() {
                continue;
            }
            for n in self.special_use.iter().filter(|n| n.mailbox == m.raw) {
                m.special_use.push(n.special_use.clone());
            }
            m.special_use.sort();
            m.special_use.dedup();
        }
        mailboxes
    }

    /// Applies the preset and `selection` to a listing: each mailbox not read says why.
    pub fn plan(&self, mailboxes: Vec<Mailbox>, selection: &Selection) -> Plan {
        let mut mailboxes = self.with_special_use(mailboxes);
        let mut missing = Vec::new();
        match selection.mailboxes {
            Which::Inbox => {
                for m in mailboxes.iter_mut().filter(|m| m.skip.is_none()) {
                    if !m.is_inbox() {
                        m.skip = Some(Skip::NotChosen);
                    }
                }
                if !mailboxes.iter().any(|m| m.is_inbox() && m.skip.is_none()) {
                    missing.push(INBOX.to_owned());
                }
            }
            Which::Chosen => {
                let wanted = |m: &Mailbox, name: &str| {
                    m.raw == name
                        || m.name == name
                        || m.raw == encode_name(name)
                        || (m.is_inbox() && name.eq_ignore_ascii_case(INBOX))
                };
                for name in &selection.chosen {
                    if !mailboxes
                        .iter()
                        .any(|m| m.skip.is_none() && wanted(m, name))
                    {
                        missing.push(name.clone());
                    }
                }
                for m in mailboxes.iter_mut().filter(|m| m.skip.is_none()) {
                    if !selection.chosen.iter().any(|n| wanted(m, n)) {
                        m.skip = Some(Skip::NotChosen);
                    }
                }
            }
            Which::All => {
                for m in mailboxes.iter_mut().filter(|m| m.skip.is_none()) {
                    let excluded = self.skip_special_use.iter().any(|s| m.has(s))
                        || self.skip_mailboxes.contains(&m.raw);
                    if excluded {
                        m.skip = Some(Skip::Excluded);
                    }
                }
                let all = self.all_mail.as_deref().and_then(|attr| {
                    mailboxes
                        .iter()
                        .find(|m| m.skip.is_none() && m.has(attr))
                        .map(|m| m.raw.clone())
                });
                if let Some(all) = all {
                    for m in mailboxes.iter_mut().filter(|m| m.skip.is_none()) {
                        if m.raw != all {
                            m.skip = Some(Skip::Covered);
                        }
                    }
                }
            }
        }
        Plan { mailboxes, missing }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_preset_reads() {
        let all = all().expect("the presets read");
        assert_eq!(all.len(), NAMES.len());
        for p in &all {
            assert!(NAMES.contains(&p.name.as_str()));
        }
        assert!(preset("aol").is_err());
    }

    #[test]
    fn generic_needs_a_host() {
        let g = preset("generic").expect("generic");
        assert!(g.endpoint(None, None).is_err());
        let e = g
            .endpoint(Some("IMAP.example.test"), None)
            .expect("an endpoint");
        assert_eq!(
            (e.host.as_str(), e.port, e.tls),
            ("imap.example.test", 993, Tls::Implicit)
        );
        assert!(g.endpoint(Some("imap.example.test/x"), None).is_err());
    }
}
