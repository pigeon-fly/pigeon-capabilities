//! Patterns a rule or a grant names: addresses (`home-a:buckets.hydrate.*`), repository paths
//! (`ci/**`) and plain names (`ai-agent:*`).
//!
//! - A **name** pattern is text in which `*` stands for any run of characters.
//! - An **address** pattern is `[space:]capability.tool`, its dotted parts each a name pattern.
//!   `**` stands for any number of parts, none included; a last part of exactly `*` covers
//!   everything below (`models.*` covers `models.run` and `models.batch.run`). With no space,
//!   it matches every space.
//! - A **path** pattern is `/`-separated parts, each a name pattern; `**` stands for any number
//!   of parts. `ci/**` covers everything under `ci/`; `tests/smoke/*.rs` only its direct files.

use std::fmt;

use pigeon_kit::address::{Address, SpaceRef, ToolRef};
use pigeon_kit::problem::{Problem, Problems, codes};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// A `policy.invalid` problem for a pattern that does not parse, with the text in `data`.
pub fn invalid(text: &str, why: String) -> Problems {
    Problems::one(Problem::error(codes::policy::INVALID, why).with("pattern", text))
}

/// The messages of `problems`, joined: for serde's errors.
pub fn messages(problems: &Problems) -> String {
    problems
        .iter()
        .map(|p| p.message.as_str())
        .collect::<Vec<_>>()
        .join("; ")
}

/// Whether `text` matches the name pattern `pattern` (`*` is any run of characters).
pub fn glob(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let mut star: Option<(usize, usize)> = None;
    while ti < t.len() {
        if pi < p.len() && p[pi] == '*' {
            star = Some((pi, ti));
            pi += 1;
        } else if pi < p.len() && p[pi] == t[ti] {
            pi += 1;
            ti += 1;
        } else if let Some((sp, st)) = star {
            pi = sp + 1;
            ti = st + 1;
            star = Some((sp, st + 1));
        } else {
            return false;
        }
    }
    p[pi..].iter().all(|c| *c == '*')
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Part {
    /// `**`: any number of parts.
    Any,
    /// A name pattern for one part.
    One(String),
}

fn parts_match(p: &[Part], s: &[&str]) -> bool {
    match p.split_first() {
        None => s.is_empty(),
        Some((Part::Any, rest)) => (0..=s.len()).any(|i| parts_match(rest, &s[i..])),
        Some((Part::One(g), rest)) => {
            s.first().is_some_and(|first| glob(g, first)) && parts_match(rest, &s[1..])
        }
    }
}

fn split_parts(text: &str, sep: char, trailing_star_covers: bool) -> Vec<Part> {
    let raw: Vec<&str> = text.split(sep).collect();
    let mut out: Vec<Part> = raw
        .iter()
        .map(|p| {
            if *p == "**" {
                Part::Any
            } else {
                Part::One((*p).to_owned())
            }
        })
        .collect();
    if trailing_star_covers && raw.last() == Some(&"*") {
        out.push(Part::Any);
    }
    out
}

fn name_ok(part: &str, extra: &[char]) -> bool {
    !part.is_empty()
        && part.chars().all(|c| {
            c.is_ascii_lowercase()
                || c.is_ascii_digit()
                || c == '_'
                || c == '-'
                || c == '*'
                || extra.contains(&c)
        })
}

/// A pattern over addresses: `buckets.hydrate.*`, `home-a:models.*`, `*:spaces.core.set`.
#[derive(Clone, PartialEq, Eq)]
pub struct AddressPattern {
    text: String,
    space: Option<String>,
    parts: Vec<Part>,
}

impl AddressPattern {
    /// Parses a pattern; the reason it is not one otherwise.
    pub fn parse(text: &str) -> Result<Self, Problems> {
        let (space, tool) = match text.split_once(':') {
            Some((s, t)) => (Some(s), t),
            None => (None, text),
        };
        if let Some(s) = space
            && (s.is_empty() || !name_ok(s, &['.', '/', '@']))
        {
            return Err(invalid(
                text,
                format!("`{text}`: the space before `:` is a space id, which may hold `*`"),
            ));
        }
        if tool.is_empty() || !tool.split('.').all(|p| name_ok(p, &[])) {
            return Err(invalid(
                text,
                format!(
                    "`{text}`: an address pattern is dotted parts of lowercase letters, digits, `_`, `-` and `*`"
                ),
            ));
        }
        Ok(AddressPattern {
            text: text.to_owned(),
            space: space.map(str::to_owned),
            parts: split_parts(tool, '.', true),
        })
    }

    /// Whether it covers `address`.
    pub fn matches(&self, address: &Address) -> bool {
        self.space
            .as_deref()
            .is_none_or(|s| glob(s, &address.space.to_string()))
            && self.matches_tool(&address.tool_ref())
    }

    /// Whether it covers `tool` in some space (the space part is not looked at).
    pub fn matches_tool(&self, tool: &ToolRef) -> bool {
        let full = tool.to_string();
        let s: Vec<&str> = full.split('.').collect();
        parts_match(&self.parts, &s)
    }

    /// Whether it names a space, and that space matches `space`.
    pub fn space_matches(&self, space: &SpaceRef) -> bool {
        self.space
            .as_deref()
            .is_none_or(|s| glob(s, &space.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.text
    }
}

/// A pattern over repository paths: `ci/**`, `.pigeon/policy.toml`, `tests/smoke/*.rs`.
#[derive(Clone, PartialEq, Eq)]
pub struct PathPattern {
    text: String,
    parts: Vec<Part>,
}

impl PathPattern {
    /// Parses a pattern; the reason it is not one otherwise.
    pub fn parse(text: &str) -> Result<Self, Problems> {
        if text.is_empty()
            || text.starts_with('/')
            || text.ends_with('/')
            || text.chars().any(char::is_whitespace)
        {
            return Err(invalid(
                text,
                format!(
                    "`{text}`: a path pattern is relative, with no spaces and no leading or trailing `/`"
                ),
            ));
        }
        if text
            .split('/')
            .any(|p| p.is_empty() || p == "." || p == "..")
        {
            return Err(invalid(
                text,
                format!("`{text}`: a path pattern has no empty, `.` or `..` parts"),
            ));
        }
        Ok(PathPattern {
            text: text.to_owned(),
            parts: split_parts(text, '/', false),
        })
    }

    /// Whether it covers `path` (a leading `./` or `/` is ignored).
    pub fn matches(&self, path: &str) -> bool {
        let clean = path.trim_start_matches("./").trim_start_matches('/');
        let s: Vec<&str> = clean.split('/').collect();
        parts_match(&self.parts, &s)
    }

    pub fn as_str(&self) -> &str {
        &self.text
    }
}

/// A name pattern over actors: `ai-agent:*`, `person:*`.
#[derive(Clone, PartialEq, Eq)]
pub struct NamePattern(String);

impl NamePattern {
    pub fn parse(text: &str) -> Result<Self, Problems> {
        if text.is_empty() || text.chars().any(char::is_whitespace) {
            return Err(invalid(
                text,
                format!("`{text}`: a name pattern is not empty and has no spaces"),
            ));
        }
        Ok(NamePattern(text.to_owned()))
    }

    pub fn matches(&self, name: &str) -> bool {
        glob(&self.0, name)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

macro_rules! text_serde {
    ($t:ty) => {
        impl fmt::Display for $t {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(self.as_str())
            }
        }
        impl fmt::Debug for $t {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "{}({:?})", stringify!($t), self.as_str())
            }
        }
        impl Serialize for $t {
            fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                s.serialize_str(self.as_str())
            }
        }
        impl<'de> Deserialize<'de> for $t {
            fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                let text = String::deserialize(d)?;
                <$t>::parse(&text).map_err(|p| serde::de::Error::custom(messages(&p)))
            }
        }
    };
}

text_serde!(AddressPattern);
text_serde!(PathPattern);
text_serde!(NamePattern);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn globs() {
        assert!(glob("*", ""));
        assert!(glob("data_*", "data_ingest_plan"));
        assert!(glob("*-a", "home-a"));
        assert!(!glob("home-*", "tenant-a"));
        assert!(glob("a*b*c", "aXXbYc"));
        assert!(!glob("a*b*c", "aXXbY"));
    }

    #[test]
    fn addresses() {
        let a = |s: &str| Address::parse(s).unwrap();
        let p = AddressPattern::parse("buckets.hydrate.*").unwrap();
        assert!(p.matches(&a("home-a:buckets.hydrate.start")));
        assert!(!p.matches(&a("home-a:buckets.list")));
        let models = AddressPattern::parse("models.*").unwrap();
        assert!(models.matches(&a("home-a:models.run")));
        assert!(models.matches(&a("home-a:models.batch.run")));
        let exact = AddressPattern::parse("home-a:spaces.set").unwrap();
        assert!(exact.matches(&a("home-a:spaces.set")));
        assert!(!exact.matches(&a("tenant-a:spaces.set")));
        let any = AddressPattern::parse("**.delete").unwrap();
        assert!(any.matches(&a("home-a:content.retention.delete")));
        let inner = AddressPattern::parse("buckets.*.start").unwrap();
        assert!(inner.matches(&a("home-a:buckets.hydrate.start")));
        assert!(!inner.matches(&a("home-a:buckets.hydrate.x.start")));
        let tenants = AddressPattern::parse("tenant-*:spaces.*").unwrap();
        assert!(tenants.matches(&a("tenant-a:spaces.set")));
        assert!(!tenants.matches(&a("home-a:spaces.set")));
        for bad in ["", "Buckets.x", "a..b", ":x.y", "a b.c"] {
            assert!(AddressPattern::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn paths() {
        let ci = PathPattern::parse("ci/**").unwrap();
        assert!(ci.matches("ci/runner/test.sh"));
        assert!(ci.matches("ci/x"));
        assert!(!ci.matches("src/ci/x"));
        let file = PathPattern::parse(".pigeon/policy.toml").unwrap();
        assert!(file.matches(".pigeon/policy.toml"));
        assert!(file.matches("./.pigeon/policy.toml"));
        assert!(!file.matches(".pigeon/ci.toml"));
        let smoke = PathPattern::parse("tests/smoke/*.rs").unwrap();
        assert!(smoke.matches("tests/smoke/policy.rs"));
        assert!(!smoke.matches("tests/smoke/a/b.rs"));
        let deep = PathPattern::parse("**/Cargo.toml").unwrap();
        assert!(deep.matches("Cargo.toml"));
        assert!(deep.matches("kit/env/Cargo.toml"));
        for bad in ["", "/abs", "a/../b", "a//b", "a b", "dir/"] {
            assert!(PathPattern::parse(bad).is_err(), "{bad}");
        }
    }
}
