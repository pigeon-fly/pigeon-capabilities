//! Every call is addressed to a space (docs/design.md, "Federation: every call names a space").
//!
//! An [`Address`] names a tool of a capability in a space: `{ space, capability, tool }`. A
//! local call is an address whose space is the caller's own; a call into another space is
//! decided by `spaces.federation`; a space on another platform carries its [`SpaceRef::platform`].
//!
//! # Text form
//!
//! ```text
//! home-a:email.backfill.runs                        a space on this platform
//! tenant-a@platform-b.example.test:email.backfill.runs   a space on another platform
//! email.backfill.runs                               a tool, no space (ToolRef)
//! ```
//!
//! The space comes before the first `:`; `@` splits a space from its platform. The tool is the
//! part after the last `.`; the capability is everything between. Space ids never hold `:` or
//! `@`, tools never hold `.`, so the form is unambiguous.
//!
//! On the wire an address is a struct (`{"space": {"id": "home-a"}, "capability": …, "tool": …}`)
//! so fields can be added; [`as_text`] serializes it as its text form where that reads better.
//!
//! ```
//! use pigeon_kit_address::Address;
//!
//! let a: Address = "home-a:email.backfill.runs".parse().unwrap();
//! assert_eq!(a.capability, "email.backfill");
//! assert_eq!(a.tool, "runs");
//! assert!(a.space.is_local());
//! assert_eq!(a.to_string(), "home-a:email.backfill.runs");
//! ```
#![forbid(unsafe_code)]

use std::fmt;
use std::str::FromStr;

use pigeon_kit_problem::{Problem, Problems, codes};
use serde::{Deserialize, Serialize};

/// A space, on this platform or another.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct SpaceRef {
    /// The platform the space lives on; `None` is this platform.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform: Option<String>,
    /// The space's id on its platform: `home-a`, `tenant-a`.
    pub id: String,
}

impl SpaceRef {
    /// A space on this platform.
    pub fn local(id: impl Into<String>) -> Self {
        SpaceRef {
            platform: None,
            id: id.into(),
        }
    }

    /// A space on another platform.
    pub fn remote(platform: impl Into<String>, id: impl Into<String>) -> Self {
        SpaceRef {
            platform: Some(platform.into()),
            id: id.into(),
        }
    }

    /// Whether it is on this platform.
    pub fn is_local(&self) -> bool {
        self.platform.is_none()
    }

    /// The platform it is on, `here` when it is local.
    pub fn platform_or<'a>(&'a self, here: &'a str) -> &'a str {
        self.platform.as_deref().unwrap_or(here)
    }

    /// Whether it is on `platform`, with `here` the platform reading it.
    pub fn is_on(&self, platform: &str, here: &str) -> bool {
        self.platform_or(here).eq_ignore_ascii_case(platform)
    }

    /// The same space as `here` (the platform reading it) names it: a reference that names
    /// `here` itself is local, so its text, wire form and digests are a local reference's.
    pub fn seen_from(&self, here: &str) -> SpaceRef {
        match &self.platform {
            Some(p) if p.eq_ignore_ascii_case(here) => SpaceRef::local(self.id.clone()),
            _ => self.clone(),
        }
    }

    /// The same space as another platform names it: a local reference gains `here`, and one
    /// on `there` becomes local. What a platform writes into an assertion for `there`.
    pub fn seen_from_other(&self, here: &str, there: &str) -> SpaceRef {
        let full = SpaceRef {
            platform: Some(self.platform_or(here).to_owned()),
            id: self.id.clone(),
        };
        full.seen_from(there)
    }

    /// Parses `id` or `id@platform`.
    pub fn parse(s: &str) -> Result<Self, Problems> {
        let (id, platform) = match s.split_once('@') {
            Some((id, p)) => (id, Some(p)),
            None => (s, None),
        };
        if !valid_space_id(id) {
            return Err(invalid(
                s,
                "a space id is lowercase labels of letters, digits and `-`, split by `/` (at most two) or `.`",
            ));
        }
        if let Some(p) = platform
            && !valid_platform(p)
        {
            return Err(invalid(
                s,
                "a platform is a DNS name, such as platform-b.example.test",
            ));
        }
        Ok(SpaceRef {
            platform: platform.map(str::to_owned),
            id: id.to_owned(),
        })
    }

    /// The problems with it, at `space`.
    pub fn problems(&self) -> Problems {
        let mut out = Problems::new();
        if !valid_space_id(&self.id) {
            out.push(
                Problem::error(
                    codes::address::INVALID,
                    format!("`{}` is not a space id", self.id),
                )
                .at_path("space.id"),
            );
        }
        if let Some(p) = &self.platform
            && !valid_platform(p)
        {
            out.push(
                Problem::error(codes::address::INVALID, format!("`{p}` is not a platform"))
                    .at_path("space.platform"),
            );
        }
        out
    }
}

impl fmt::Display for SpaceRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.platform {
            Some(p) => write!(f, "{}@{p}", self.id),
            None => f.write_str(&self.id),
        }
    }
}

impl FromStr for SpaceRef {
    type Err = Problems;
    fn from_str(s: &str) -> Result<Self, Problems> {
        SpaceRef::parse(s)
    }
}

/// A tool of a capability, with no space: `email.backfill.runs`. What a console source or a
/// policy rule names.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct ToolRef {
    /// The capability's component name: `email.backfill`.
    pub capability: String,
    /// The tool's name within it: `runs`.
    pub tool: String,
}

impl ToolRef {
    /// A tool reference, unchecked.
    pub fn new(capability: impl Into<String>, tool: impl Into<String>) -> Self {
        ToolRef {
            capability: capability.into(),
            tool: tool.into(),
        }
    }

    /// Parses `capability.tool`: the tool is after the last `.`.
    pub fn parse(s: &str) -> Result<Self, Problems> {
        let Some((capability, tool)) = s.rsplit_once('.') else {
            return Err(invalid(
                s,
                "a tool is named `capability.tool`, such as email.backfill.runs",
            ));
        };
        if !valid_component(capability) {
            return Err(invalid(
                s,
                "a capability is dotted lowercase parts of letters, digits, `_` and `-`",
            ));
        }
        if !valid_tool(tool) {
            return Err(invalid(
                s,
                "a tool's name is lowercase letters, digits, `_` and `-`",
            ));
        }
        Ok(ToolRef::new(capability, tool))
    }

    /// The address of this tool in `space`.
    pub fn in_space(&self, space: SpaceRef) -> Address {
        Address {
            space,
            capability: self.capability.clone(),
            tool: self.tool.clone(),
        }
    }
}

impl fmt::Display for ToolRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}", self.capability, self.tool)
    }
}

impl FromStr for ToolRef {
    type Err = Problems;
    fn from_str(s: &str) -> Result<Self, Problems> {
        ToolRef::parse(s)
    }
}

/// A tool of a capability in a space: what every call is addressed to.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Address {
    pub space: SpaceRef,
    /// The capability's component name: `email.backfill`.
    pub capability: String,
    /// The tool's name within the capability: `runs`.
    pub tool: String,
}

impl Address {
    /// An address on this platform, unchecked.
    pub fn new(
        space: impl Into<String>,
        capability: impl Into<String>,
        tool: impl Into<String>,
    ) -> Self {
        Address {
            space: SpaceRef::local(space),
            capability: capability.into(),
            tool: tool.into(),
        }
    }

    /// Parses the text form (see the crate's documentation).
    pub fn parse(s: &str) -> Result<Self, Problems> {
        let Some((space, tool)) = s.split_once(':') else {
            return Err(invalid(
                s,
                "an address is `space:capability.tool`, such as home-a:email.backfill.runs",
            ));
        };
        let space = SpaceRef::parse(space)
            .map_err(|_| invalid(s, "the space before `:` is an id, or `id@platform`"))?;
        let tool = ToolRef::parse(tool).map_err(|p| {
            Problems::from_iter(p.into_iter().map(|mut p| {
                p.message = format!("`{s}`: {}", p.message);
                p
            }))
        })?;
        Ok(tool.in_space(space))
    }

    /// The tool, without the space.
    pub fn tool_ref(&self) -> ToolRef {
        ToolRef::new(self.capability.clone(), self.tool.clone())
    }

    /// Whether it is in `space`.
    pub fn is_in(&self, space: &SpaceRef) -> bool {
        self.space == *space
    }

    /// The problems with it (for an address built rather than parsed), at its fields.
    pub fn problems(&self) -> Problems {
        let mut out = self.space.problems();
        if !valid_component(&self.capability) {
            out.push(
                Problem::error(
                    codes::address::INVALID,
                    format!("`{}` is not a capability's name", self.capability),
                )
                .at_path("capability"),
            );
        }
        if !valid_tool(&self.tool) {
            out.push(
                Problem::error(
                    codes::address::INVALID,
                    format!("`{}` is not a tool's name", self.tool),
                )
                .at_path("tool"),
            );
        }
        out
    }

    /// The address as a problem's location.
    pub fn location(&self) -> pigeon_kit_problem::Location {
        pigeon_kit_problem::Location::Address(self.to_string())
    }
}

impl fmt::Display for Address {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}.{}", self.space, self.capability, self.tool)
    }
}

impl FromStr for Address {
    type Err = Problems;
    fn from_str(s: &str) -> Result<Self, Problems> {
        Address::parse(s)
    }
}

fn invalid(s: &str, why: &str) -> Problems {
    Problems::one(
        Problem::error(
            codes::address::INVALID,
            format!("`{s}` is not valid: {why}"),
        )
        .with("text", s),
    )
}

fn label(part: &str) -> bool {
    (1..=63).contains(&part.len())
        && !part.starts_with('-')
        && !part.ends_with('-')
        && part
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// A space id as records allow it: one or two labels split by `/`, or a DNS name. Labels are
/// lowercase letters, digits and `-`, 1 to 63 long, not starting or ending with `-`; the whole
/// id is at most 64 long.
pub fn valid_space_id(id: &str) -> bool {
    (1..=64).contains(&id.len())
        && if id.contains('.') {
            !id.contains('/') && id.split('.').count() >= 2 && id.split('.').all(label)
        } else {
            id.split('/').count() <= 2 && id.split('/').all(label)
        }
}

/// A platform: a DNS name of one or more labels, at most 253 long.
pub fn valid_platform(p: &str) -> bool {
    (1..=253).contains(&p.len()) && p.split('.').all(label)
}

/// A component's name: dotted parts, each a lowercase letter then letters, digits, `_` or `-`
/// (`email`, `email.backfill`, `email.gmail-api`, `site`).
pub fn valid_component(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && name.split('.').all(|p| {
            p.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
                && p.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
        })
}

/// A tool's name: a lowercase letter, then lowercase letters, digits, `_` or `-`; no `.`.
pub fn valid_tool(tool: &str) -> bool {
    !tool.is_empty()
        && tool.len() <= 64
        && tool.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
        && tool
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
}

/// Serde helpers to write an [`Address`] as its text form: `#[serde(with = "as_text")]`.
pub mod as_text {
    use super::Address;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(a: &Address, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(a)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Address, D::Error> {
        let text = String::deserialize(d)?;
        Address::parse(&text).map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_and_prints() {
        let a = Address::parse("home-a:email.backfill.runs").unwrap();
        assert_eq!(a, Address::new("home-a", "email.backfill", "runs"));
        let r =
            Address::parse("tenant-a@platform-b.example.test:digitalocean.droplet_jobs").unwrap();
        assert_eq!(
            r.space,
            SpaceRef::remote("platform-b.example.test", "tenant-a")
        );
        assert_eq!(r.capability, "digitalocean");
        assert_eq!(r.tool, "droplet_jobs");
        assert_eq!(
            r.to_string(),
            "tenant-a@platform-b.example.test:digitalocean.droplet_jobs"
        );
        let slash = Address::parse("tenant-a/blog:site.render").unwrap();
        assert_eq!(slash.space.id, "tenant-a/blog");
        let dns = Address::parse("example.test:spaces.show").unwrap();
        assert_eq!(dns.space.id, "example.test");
        assert!(a.problems().is_empty());
        assert_eq!(a.tool_ref().to_string(), "email.backfill.runs");
        assert_eq!(
            ToolRef::parse("email.gmail-api.list").unwrap(),
            ToolRef::new("email.gmail-api", "list")
        );
    }

    #[test]
    fn refuses() {
        for bad in [
            "",
            "home-a",
            "home-a:",
            "home-a:email",
            ":email.runs",
            "Home-A:email.runs",
            "home-a:Email.runs",
            "home-a:email.backfill.",
            "home-a:.runs",
            "a/b/c:email.runs",
            "-a:email.runs",
            "home-a@:email.runs",
            "home-a@bad_platform:email.runs",
        ] {
            let p = Address::parse(bad).unwrap_err();
            assert_eq!(p.codes(), ["address.invalid"], "{bad}");
        }
        let built = Address::new("Home", "email", "Runs");
        assert_eq!(built.problems().len(), 2);
    }

    #[test]
    fn platforms_seen_from_each_side() {
        let here = "example.test";
        let local = SpaceRef::local("home-a");
        let there = SpaceRef::parse("tenant-a@platform-b.example.test").unwrap();
        assert_eq!(local.platform_or(here), here);
        assert!(local.is_on(here, here));
        assert!(there.is_on("platform-b.example.test", here));
        assert!(!there.is_on(here, here));
        // A reference naming this platform is local: one text, one wire form, one digest.
        let named = SpaceRef::parse("home-a@example.test").unwrap();
        assert_eq!(named.seen_from(here), local);
        assert_eq!(named.seen_from(here).to_string(), "home-a");
        assert_eq!(there.seen_from(here), there);
        // How the other platform names each.
        assert_eq!(
            local
                .seen_from_other(here, "platform-b.example.test")
                .to_string(),
            "home-a@example.test"
        );
        assert_eq!(
            there.seen_from_other(here, "platform-b.example.test"),
            SpaceRef::local("tenant-a")
        );
    }

    #[test]
    fn remote_wire_form() {
        let r = Address::parse("tenant-a@platform-b.example.test:cloud.digitalocean.droplet_jobs")
            .unwrap();
        let v = serde_json::to_value(&r).unwrap();
        assert_eq!(
            v,
            json!({
                "space": {"platform": "platform-b.example.test", "id": "tenant-a"},
                "capability": "cloud.digitalocean",
                "tool": "droplet_jobs"
            })
        );
        assert_eq!(serde_json::from_value::<Address>(v).unwrap(), r);
        // A local reference never writes a platform, so its wire form is as before.
        let l = serde_json::to_value(SpaceRef::local("home-a")).unwrap();
        assert_eq!(l, json!({"id": "home-a"}));
        assert_eq!(
            serde_json::from_value::<SpaceRef>(json!({"id": "home-a", "platform": null})).unwrap(),
            SpaceRef::local("home-a")
        );
    }

    #[test]
    fn wire_forms() {
        let a = Address::parse("home-a:email.backfill.runs").unwrap();
        let v = serde_json::to_value(&a).unwrap();
        assert_eq!(
            v,
            json!({"space": {"id": "home-a"}, "capability": "email.backfill", "tool": "runs"})
        );
        assert_eq!(serde_json::from_value::<Address>(v).unwrap(), a);
        #[derive(Serialize, Deserialize, PartialEq, Debug)]
        struct T {
            #[serde(with = "as_text")]
            to: Address,
        }
        let t = T { to: a };
        let v = serde_json::to_value(&t).unwrap();
        assert_eq!(v, json!({"to": "home-a:email.backfill.runs"}));
        assert_eq!(serde_json::from_value::<T>(v).unwrap(), t);
    }
}
