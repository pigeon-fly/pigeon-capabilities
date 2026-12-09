//! One shape for every refusal (docs/design.md, "`kit::problem`").
//!
//! A [`Problem`] has a stable dotted [`Code`] that programs act on, an optional [`Location`], a
//! message for people (free to reword), a [`Severity`], `data` for programs (never a sensitive
//! value) and an optional [`Next`] step. Problems always travel as a list, [`Problems`], so
//! every problem found is reported together.
//!
//! The common code families live in [`codes`]; each capability declares its own codes under
//! its component name (`email.backfill.uidvalidity_changed`).
//!
//! ```
//! use pigeon_kit_problem::{codes, Location, Problem, Problems};
//!
//! let p = Problem::error(codes::options::REQUIRED, "pick at least one tool")
//!     .at(Location::file(".pigeon/site.toml", 4, 1))
//!     .command("pigeon space set site tools=read");
//! let all = Problems::from(p);
//! assert!(all.has_errors());
//! assert!(all.to_string().starts_with("error[options.required]: pick at least one tool"));
//! ```
#![forbid(unsafe_code)]

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;

pub mod codes;

/// A stable, dotted problem code: `options.required`, `approval.stale`,
/// `email.backfill.uidvalidity_changed`.
///
/// Codes are contract: agents act on them. Removing a code or changing its meaning is a major
/// release. Each part is lowercase ASCII letters, digits, `_` or `-`; there are at least two.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Code(Cow<'static, str>);

impl Code {
    /// A code from a static string, usable in a `const`.
    pub const fn new(code: &'static str) -> Self {
        Code(Cow::Borrowed(code))
    }

    /// A code built at run time.
    pub fn owned(code: impl Into<String>) -> Self {
        Code(Cow::Owned(code.into()))
    }

    /// The code as text.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The family: the first part (`options` for `options.required`).
    pub fn family(&self) -> &str {
        self.0.split('.').next().unwrap_or("")
    }

    /// Whether this code is in `prefix` (`approval`, or `email.backfill`).
    pub fn is_in(&self, prefix: &str) -> bool {
        self.0
            .strip_prefix(prefix)
            .is_some_and(|rest| rest.starts_with('.'))
    }

    /// Whether the code is well formed: two or more dotted parts of `[a-z0-9_-]`, each starting
    /// with a letter.
    pub fn is_valid(&self) -> bool {
        valid_code(&self.0)
    }
}

/// Whether `s` is a well-formed code (see [`Code::is_valid`]).
pub fn valid_code(s: &str) -> bool {
    let parts: Vec<&str> = s.split('.').collect();
    parts.len() >= 2
        && parts.iter().all(|p| {
            p.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
                && p.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
        })
}

impl fmt::Display for Code {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl fmt::Debug for Code {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Code({:?})", self.0)
    }
}

impl PartialEq<str> for Code {
    fn eq(&self, other: &str) -> bool {
        self.0 == other
    }
}

impl PartialEq<&str> for Code {
    fn eq(&self, other: &&str) -> bool {
        self.0 == *other
    }
}

impl From<&'static str> for Code {
    fn from(s: &'static str) -> Self {
        Code::new(s)
    }
}

impl From<String> for Code {
    fn from(s: String) -> Self {
        Code::owned(s)
    }
}

impl Serialize for Code {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for Code {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Ok(Code::owned(String::deserialize(d)?))
    }
}

/// How bad a problem is.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    /// Something to know; nothing is refused.
    Note,
    /// Allowed, but probably not meant.
    Warning,
    /// Refused.
    #[default]
    Error,
}

impl Severity {
    fn is_error(&self) -> bool {
        matches!(self, Severity::Error)
    }

    /// The word the CLI form starts with.
    pub fn word(&self) -> &'static str {
        match self {
            Severity::Error => "error",
            Severity::Warning => "warning",
            Severity::Note => "note",
        }
    }
}

/// Where a problem is.
///
/// On the wire, one key names the kind: `{"path": "federation.0.tools"}`,
/// `{"file": {"path": ".pigeon/site.toml", "line": 4, "col": 1}}`,
/// `{"address": "home-a:email.backfill.runs"}`, `{"step": 3}`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Location {
    /// A dotted path into a value: `federation.0.tools`, `mailboxes`. Array items by index.
    Path(String),
    /// A place in a file: 1-based line and column (0 when unknown).
    File {
        path: String,
        #[serde(default)]
        line: u32,
        #[serde(default)]
        col: u32,
    },
    /// An address, as `kit::address::Address` writes it (`home-a:email.backfill.runs`). Held as
    /// text so this crate depends on nothing in `kit`.
    Address(String),
    /// A machine's step, or an item's index in a list of steps.
    Step(u64),
}

impl Location {
    /// A dotted path.
    pub fn path(path: impl Into<String>) -> Self {
        Location::Path(path.into())
    }

    /// A place in a file.
    pub fn file(path: impl Into<String>, line: u32, col: u32) -> Self {
        Location::File {
            path: path.into(),
            line,
            col,
        }
    }

    /// The location with `prefix` put before a path (`prefix.path`); other kinds unchanged.
    pub fn under(self, prefix: &str) -> Self {
        match self {
            Location::Path(p) => Location::Path(join_path(prefix, &p)),
            other => other,
        }
    }
}

/// `prefix.path`, leaving out empty parts.
pub fn join_path(prefix: &str, path: &str) -> String {
    match (prefix.is_empty(), path.is_empty()) {
        (true, _) => path.to_string(),
        (false, true) => prefix.to_string(),
        (false, false) => format!("{prefix}.{path}"),
    }
}

impl fmt::Display for Location {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Location::Path(p) if p.is_empty() => f.write_str("(the whole value)"),
            Location::Path(p) => f.write_str(p),
            Location::File { path, line, col } => match (line, col) {
                (0, _) => f.write_str(path),
                (l, 0) => write!(f, "{path}:{l}"),
                (l, c) => write!(f, "{path}:{l}:{c}"),
            },
            Location::Address(a) => f.write_str(a),
            Location::Step(n) => write!(f, "step {n}"),
        }
    }
}

/// What to do about a problem.
///
/// On the wire: `{"retry": {"after_ms": 900000}}`, `{"propose": [...subjects]}`,
/// `{"command": "pigeon ..."}` or `"ask_person"`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Next {
    /// Try the same again, no sooner than `after_ms` from now.
    Retry {
        #[serde(default)]
        after_ms: u64,
    },
    /// Propose these changes: a JSON list of `kit::change::Subject`s.
    ///
    /// Held as a JSON value, not typed, because `Subject` lives in `kit::change`, which depends
    /// on this crate. `pigeon_kit_change::propose` builds one and
    /// `pigeon_kit_change::proposed` reads it back.
    Propose(Value),
    /// Run this command (for a person at a terminal, or an agent).
    Command(String),
    /// Only the person can settle it.
    AskPerson,
}

impl fmt::Display for Next {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Next::Retry { after_ms: 0 } => f.write_str("retry"),
            Next::Retry { after_ms } => write!(f, "retry after {}", human_ms(*after_ms)),
            Next::Propose(v) => {
                let n = v.as_array().map_or(1, Vec::len);
                if n == 1 {
                    f.write_str("propose the change")
                } else {
                    write!(f, "propose the {n} changes")
                }
            }
            Next::Command(c) => write!(f, "run `{c}`"),
            Next::AskPerson => f.write_str("ask the person"),
        }
    }
}

/// `90000` as `1m30s`.
fn human_ms(ms: u64) -> String {
    if ms < 1000 {
        return format!("{ms}ms");
    }
    let mut s = ms / 1000;
    let mut out = String::new();
    for (unit, size) in [("d", 86_400), ("h", 3_600), ("m", 60), ("s", 1)] {
        if s >= size {
            out.push_str(&format!("{}{unit}", s / size));
            s %= size;
        }
    }
    out
}

/// One problem.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Problem {
    /// Stable and dotted: what programs act on.
    pub code: Code,
    /// Where it is, if it is anywhere in particular.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<Location>,
    /// For people; may be reworded in any release.
    pub message: String,
    #[serde(default)]
    pub severity: Severity,
    /// For programs: limits, what was observed and expected. Never a sensitive value.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub data: BTreeMap<String, Value>,
    /// What to do about it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<Next>,
}

impl Problem {
    /// A problem of `severity`.
    pub fn new(code: impl Into<Code>, severity: Severity, message: impl Into<String>) -> Self {
        Problem {
            code: code.into(),
            at: None,
            message: message.into(),
            severity,
            data: BTreeMap::new(),
            next: None,
        }
    }

    /// An error: something refused.
    pub fn error(code: impl Into<Code>, message: impl Into<String>) -> Self {
        Self::new(code, Severity::Error, message)
    }

    /// A warning.
    pub fn warning(code: impl Into<Code>, message: impl Into<String>) -> Self {
        Self::new(code, Severity::Warning, message)
    }

    /// A note.
    pub fn note(code: impl Into<Code>, message: impl Into<String>) -> Self {
        Self::new(code, Severity::Note, message)
    }

    /// Sets where it is.
    pub fn at(mut self, at: Location) -> Self {
        self.at = Some(at);
        self
    }

    /// Sets where it is to a dotted path.
    pub fn at_path(self, path: impl Into<String>) -> Self {
        self.at(Location::Path(path.into()))
    }

    /// Sets where it is to a place in a file.
    pub fn at_file(self, path: impl Into<String>, line: u32, col: u32) -> Self {
        self.at(Location::file(path, line, col))
    }

    /// Sets where it is to a step.
    pub fn at_step(self, step: u64) -> Self {
        self.at(Location::Step(step))
    }

    /// Adds `key: value` to `data`.
    pub fn with(mut self, key: impl Into<String>, value: impl Into<Value>) -> Self {
        self.data.insert(key.into(), value.into());
        self
    }

    /// Sets what to do next.
    pub fn next(mut self, next: Next) -> Self {
        self.next = Some(next);
        self
    }

    /// Next: retry after `after_ms`.
    pub fn retry(self, after_ms: u64) -> Self {
        self.next(Next::Retry { after_ms })
    }

    /// Next: run `command`.
    pub fn command(self, command: impl Into<String>) -> Self {
        self.next(Next::Command(command.into()))
    }

    /// Next: ask the person.
    pub fn ask_person(self) -> Self {
        self.next(Next::AskPerson)
    }

    /// Sets the severity.
    pub fn severity(mut self, severity: Severity) -> Self {
        self.severity = severity;
        self
    }

    /// Puts `prefix` before its path location (`prefix.path`); a problem with no location gets
    /// `prefix` as its path.
    pub fn under(mut self, prefix: &str) -> Self {
        self.at = Some(match self.at.take() {
            Some(at) => at.under(prefix),
            None => Location::Path(prefix.to_string()),
        });
        self
    }

    /// Whether it refuses.
    pub fn is_error(&self) -> bool {
        self.severity.is_error()
    }
}

impl fmt::Display for Problem {
    /// The CLI form, compiler style:
    ///
    /// ```text
    /// error[options.required]: pick at least one tool
    ///   --> .pigeon/site.toml:4:1
    ///   = next: run `pigeon space set site tools=read`
    /// ```
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}[{}]: {}",
            self.severity.word(),
            self.code,
            self.message
        )?;
        if let Some(at) = &self.at {
            write!(f, "\n  --> {at}")?;
        }
        if let Some(next) = &self.next {
            write!(f, "\n  = next: {next}")?;
        }
        Ok(())
    }
}

impl std::error::Error for Problem {}

/// Every problem found, reported together. Empty means none.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Problems(pub Vec<Problem>);

impl Problems {
    /// No problems.
    pub fn new() -> Self {
        Problems(Vec::new())
    }

    /// One problem.
    pub fn one(p: Problem) -> Self {
        Problems(vec![p])
    }

    /// Adds a problem.
    pub fn push(&mut self, p: Problem) {
        self.0.push(p);
    }

    /// Adds every problem of `other`.
    pub fn extend(&mut self, other: impl IntoIterator<Item = Problem>) {
        self.0.extend(other);
    }

    /// Adds an error.
    pub fn error(&mut self, code: impl Into<Code>, message: impl Into<String>) -> &mut Problem {
        self.0.push(Problem::error(code, message));
        let last = self.0.len() - 1;
        &mut self.0[last]
    }

    /// Whether there are none.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// How many.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Whether any refuses.
    pub fn has_errors(&self) -> bool {
        self.0.iter().any(Problem::is_error)
    }

    /// The problems that refuse.
    pub fn errors(&self) -> impl Iterator<Item = &Problem> {
        self.0.iter().filter(|p| p.is_error())
    }

    /// Every problem.
    pub fn iter(&self) -> std::slice::Iter<'_, Problem> {
        self.0.iter()
    }

    /// The codes, in order, repeated as they occur.
    pub fn codes(&self) -> Vec<&str> {
        self.0.iter().map(|p| p.code.as_str()).collect()
    }

    /// Whether any problem has `code`.
    pub fn has(&self, code: &str) -> bool {
        self.0.iter().any(|p| p.code == code)
    }

    /// The first problem with `code`.
    pub fn find(&self, code: &str) -> Option<&Problem> {
        self.0.iter().find(|p| p.code == code)
    }

    /// Every problem with `prefix` put before its path (see [`Problem::under`]).
    pub fn under(self, prefix: &str) -> Self {
        Problems(self.0.into_iter().map(|p| p.under(prefix)).collect())
    }

    /// `Ok(value)` when nothing refuses (warnings and notes are dropped), else `Err(self)`.
    pub fn into_result<T>(self, value: T) -> Result<T, Problems> {
        if self.has_errors() {
            Err(self)
        } else {
            Ok(value)
        }
    }

    /// `Ok(())` when nothing refuses, else `Err(self)`.
    pub fn check(self) -> Result<(), Problems> {
        self.into_result(())
    }

    /// The list as JSON for MCP: `{"problems": [...]}`.
    pub fn to_mcp(&self) -> Value {
        serde_json::json!({ "problems": self })
    }
}

impl From<Problem> for Problems {
    fn from(p: Problem) -> Self {
        Problems::one(p)
    }
}

impl From<Vec<Problem>> for Problems {
    fn from(v: Vec<Problem>) -> Self {
        Problems(v)
    }
}

impl FromIterator<Problem> for Problems {
    fn from_iter<I: IntoIterator<Item = Problem>>(iter: I) -> Self {
        Problems(iter.into_iter().collect())
    }
}

impl IntoIterator for Problems {
    type Item = Problem;
    type IntoIter = std::vec::IntoIter<Problem>;
    fn into_iter(self) -> Self::IntoIter {
        self.0.into_iter()
    }
}

impl<'a> IntoIterator for &'a Problems {
    type Item = &'a Problem;
    type IntoIter = std::slice::Iter<'a, Problem>;
    fn into_iter(self) -> Self::IntoIter {
        self.0.iter()
    }
}

impl Extend<Problem> for Problems {
    fn extend<I: IntoIterator<Item = Problem>>(&mut self, iter: I) {
        self.0.extend(iter);
    }
}

impl fmt::Display for Problems {
    /// Each problem in the CLI form, a blank line between them.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, p) in self.0.iter().enumerate() {
            if i > 0 {
                f.write_str("\n\n")?;
            }
            write!(f, "{p}")?;
        }
        Ok(())
    }
}

impl std::error::Error for Problems {}

/// `Err` of one error problem: `fail(code, message)?` in a function returning
/// `Result<_, Problems>`.
pub fn fail<T>(code: impl Into<Code>, message: impl Into<String>) -> Result<T, Problems> {
    Err(Problems::one(Problem::error(code, message)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn codes_are_checked() {
        assert!(valid_code("options.required"));
        assert!(valid_code("email.gmail-api.rate_limited"));
        assert!(!valid_code("options"));
        assert!(!valid_code("Options.required"));
        assert!(!valid_code("options..required"));
        assert!(!valid_code("options.1x"));
        assert!(Code::new("approval.stale").is_in("approval"));
        assert!(!Code::new("approvals.stale").is_in("approval"));
        assert_eq!(Code::new("approval.stale").family(), "approval");
        for c in &codes::all() {
            assert!(c.is_valid(), "{c}");
        }
        let all = codes::all();
        let mut seen: Vec<&str> = all.iter().map(Code::as_str).collect();
        seen.sort_unstable();
        let n = seen.len();
        seen.dedup();
        assert_eq!(seen.len(), n, "no code twice");
    }

    #[test]
    fn cli_form() {
        let p = Problem::error(codes::options::REQUIRED, "pick at least one tool")
            .at_file(".pigeon/site.toml", 4, 1)
            .command("pigeon space set site tools=read");
        assert_eq!(
            p.to_string(),
            "error[options.required]: pick at least one tool\n  --> .pigeon/site.toml:4:1\n  = next: run `pigeon space set site tools=read`"
        );
        let w = Problem::warning("host.timeout", "slow").retry(90_000);
        assert_eq!(
            w.to_string(),
            "warning[host.timeout]: slow\n  = next: retry after 1m30s"
        );
        let both: Problems = vec![p, w].into();
        assert_eq!(both.to_string().matches("\n\n").count(), 1);
    }

    #[test]
    fn wire_form() {
        let p = Problem::error(
            codes::approval::STALE,
            "the space changed since you approved",
        )
        .at_path("basis.0")
        .with("expected", "v1:aa")
        .with("observed", "v1:bb")
        .ask_person();
        let v = serde_json::to_value(&p).unwrap();
        assert_eq!(
            v,
            json!({
                "code": "approval.stale",
                "at": {"path": "basis.0"},
                "message": "the space changed since you approved",
                "severity": "error",
                "data": {"expected": "v1:aa", "observed": "v1:bb"},
                "next": "ask_person"
            })
        );
        let back: Problem = serde_json::from_value(v).unwrap();
        assert_eq!(back, p);
        // Defaults: severity error, no data, unknown fields ignored.
        let min: Problem =
            serde_json::from_value(json!({"code": "x.y", "message": "m", "later": 1})).unwrap();
        assert_eq!(min.severity, Severity::Error);
        let retry = serde_json::to_value(Next::Retry { after_ms: 5 }).unwrap();
        assert_eq!(retry, json!({"retry": {"after_ms": 5}}));
        let file = serde_json::to_value(Location::file("a.toml", 1, 2)).unwrap();
        assert_eq!(
            file,
            json!({"file": {"path": "a.toml", "line": 1, "col": 2}})
        );
    }

    #[test]
    fn lists() {
        let mut ps = Problems::new();
        assert!(ps.clone().check().is_ok());
        ps.push(Problem::warning("x.y", "w"));
        assert!(ps.clone().into_result(1).is_ok(), "warnings do not refuse");
        ps.error("options.required", "r")
            .data
            .insert("k".into(), json!(1));
        assert!(ps.has_errors());
        assert_eq!(ps.codes(), ["x.y", "options.required"]);
        let nested = ps.under("capabilities.email");
        assert_eq!(
            nested.find("options.required").unwrap().at,
            Some(Location::path("capabilities.email"))
        );
        assert_eq!(
            Problem::error("x.y", "m").at_path("a").under("b").at,
            Some(Location::path("b.a"))
        );
        let r: Result<(), Problems> = fail("x.y", "no");
        assert!(r.is_err());
        assert_eq!(
            Problems::one(Problem::error("x.y", "m")).to_mcp(),
            json!({"problems": [{"code": "x.y", "message": "m", "severity": "error"}]})
        );
    }
}
