//! Relying parties: one per domain (design.md, "Passkeys on the space's domain"). A passkey
//! belongs to one RP ID, so each console domain has its own, enrolled when the console is
//! turned on there. The platform keeps every person's credentials for every domain and accepts
//! any of them for an approval (approvals are bound to the person and the digest, not to a
//! domain), but checks `clientDataJSON.origin` **exactly** against the origins it lists for
//! that RP ID.

use pigeon_kit::{Problem, Problems};
use serde::{Deserialize, Serialize};

use crate::codes;
use crate::webauthn::Credential;

/// A relying party: its RP ID (a domain), the name the browser shows, and the exact origins
/// its ceremonies may come from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RelyingParty {
    /// `example.test`.
    pub id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    /// `https://console.example.test`: scheme and host (and a port), no path, no slash.
    pub origins: Vec<String>,
}

/// The host of an `https://` origin, when it is one: no path, query, user or trailing slash.
pub fn origin_host(origin: &str) -> Option<&str> {
    let rest = origin.strip_prefix("https://")?;
    if rest.is_empty() || rest.contains(['/', '?', '#', '@']) {
        return None;
    }
    let host = rest.split(':').next()?;
    let ok = !host.is_empty()
        && host.split('.').all(|l| {
            !l.is_empty()
                && !l.starts_with('-')
                && !l.ends_with('-')
                && l.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        });
    ok.then_some(host)
}

/// Whether `host` is `id` or a name under it: what WebAuthn lets an origin claim as its RP ID.
pub fn host_within(host: &str, id: &str) -> bool {
    host == id
        || host
            .strip_suffix(id)
            .is_some_and(|label| label.ends_with('.'))
}

impl RelyingParty {
    /// The relying party for a console on `origin`, its passkeys made for `domain` (the zone the
    /// console's host is in). The origin is the only one it lists.
    pub fn for_console(domain: &str, origin: &str) -> Result<RelyingParty, Problems> {
        let rp = RelyingParty {
            id: domain.to_owned(),
            name: domain.to_owned(),
            origins: vec![origin.to_owned()],
        };
        rp.check()?;
        Ok(rp)
    }

    /// What is wrong with it: an RP ID that is not a domain, no origins, an origin that is not
    /// `https://` and a bare host, or one outside the RP ID.
    pub fn check(&self) -> Result<(), Problems> {
        let mut out = Problems::new();
        if origin_host(&format!("https://{}", self.id)).is_none_or(|h| h != self.id)
            || !self.id.contains('.')
        {
            out.push(
                Problem::error(codes::RP, format!("`{}` is not a domain", self.id)).at_path("id"),
            );
        }
        if self.origins.is_empty() {
            out.push(
                Problem::error(codes::ORIGIN, format!("{} lists no origins", self.id))
                    .at_path("origins"),
            );
        }
        for (i, o) in self.origins.iter().enumerate() {
            match origin_host(o) {
                None => out.push(
                    Problem::error(
                        codes::ORIGIN,
                        format!("`{o}` is not an origin such as https://console.example.test"),
                    )
                    .at_path(format!("origins.{i}")),
                ),
                Some(h) if !host_within(h, &self.id) => out.push(
                    Problem::error(
                        codes::ORIGIN,
                        format!(
                            "{o} is not within {}, so it cannot use its passkeys",
                            self.id
                        ),
                    )
                    .at_path(format!("origins.{i}")),
                ),
                Some(_) => {}
            }
        }
        out.check()
    }

    /// Whether a ceremony from `origin` is one of its own: an exact match, never a name under
    /// the RP ID that it does not list (a lent subdomain is someone else's).
    pub fn check_origin(&self, origin: &str) -> Result<(), Problems> {
        if self.origins.iter().any(|o| o == origin) {
            Ok(())
        } else {
            Err(Problems::one(
                Problem::error(
                    codes::ORIGIN,
                    format!("{origin} is not an origin of {}'s passkeys", self.id),
                )
                .with("origin", origin)
                .with("rp_id", self.id.as_str()),
            ))
        }
    }
}

/// Every relying party the platform knows, and every person's credentials across them.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Known {
    pub parties: Vec<RelyingParty>,
    pub credentials: Vec<Credential>,
}

impl Known {
    /// The relying party `id`.
    pub fn party(&self, id: &str) -> Option<&RelyingParty> {
        self.parties.iter().find(|p| p.id == id)
    }

    /// The relying party whose ceremonies `origin` runs: the one listing it exactly.
    pub fn party_of_origin(&self, origin: &str) -> Option<&RelyingParty> {
        self.parties
            .iter()
            .find(|p| p.origins.iter().any(|o| o == origin))
    }

    /// A person's credentials, on every domain.
    pub fn of_person<'a>(&'a self, person: &'a str) -> impl Iterator<Item = &'a Credential> + 'a {
        self.credentials.iter().filter(move |c| c.person == person)
    }

    /// The credential `id` and its relying party, for an assertion from `origin`: the
    /// credential must exist, be `person`'s when named, and its relying party must list the
    /// origin exactly.
    pub fn for_assertion(
        &self,
        id: &str,
        origin: &str,
        person: Option<&str>,
    ) -> Result<(&Credential, &RelyingParty), Problems> {
        let c = self
            .credentials
            .iter()
            .find(|c| c.id == id && person.is_none_or(|p| c.person == p))
            .ok_or_else(|| {
                Problems::one(Problem::error(
                    codes::CREDENTIAL,
                    "this passkey is not one this asks for",
                ))
            })?;
        let rp = self.party(&c.rp_id).ok_or_else(|| {
            Problems::one(Problem::error(
                codes::RP,
                format!("{} is not a relying party the platform knows", c.rp_id),
            ))
        })?;
        rp.check_origin(origin)?;
        Ok((c, rp))
    }

    /// The person's credential ids for `rp_id`: the `allowCredentials` of a sign-in there.
    pub fn allow(&self, person: &str, rp_id: &str) -> Vec<String> {
        self.of_person(person)
            .filter(|c| c.rp_id == rp_id)
            .map(|c| c.id.clone())
            .collect()
    }

    /// Whether a person has a passkey for `rp_id` yet; enrolling one on a new console domain is
    /// approved with a passkey they already have, on any domain.
    pub fn enrolled(&self, person: &str, rp_id: &str) -> bool {
        self.of_person(person).any(|c| c.rp_id == rp_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origins() {
        assert_eq!(
            origin_host("https://console.example.test"),
            Some("console.example.test")
        );
        assert_eq!(
            origin_host("https://example.test:8443"),
            Some("example.test")
        );
        for bad in [
            "http://example.test",
            "https://example.test/",
            "https://",
            "https://a@b.test",
            "https://Ex.test",
        ] {
            assert_eq!(origin_host(bad), None, "{bad}");
        }
        assert!(host_within("console.example.test", "example.test"));
        assert!(!host_within("badexample.test", "example.test"));
    }

    #[test]
    fn a_lent_subdomain_is_not_its_parents() {
        let rp = RelyingParty::for_console("example.test", "https://console.example.test").unwrap();
        assert!(rp.check_origin("https://console.example.test").is_ok());
        assert_eq!(
            rp.check_origin("https://rough-pear.example.test")
                .unwrap_err()
                .codes(),
            ["identity.passkeys.origin"]
        );
        assert_eq!(
            RelyingParty::for_console("example.test", "https://console.example-b.test")
                .unwrap_err()
                .codes(),
            ["identity.passkeys.origin"]
        );
        assert_eq!(
            RelyingParty::for_console("test", "https://test")
                .unwrap_err()
                .codes(),
            ["identity.passkeys.rp"]
        );
    }
}
