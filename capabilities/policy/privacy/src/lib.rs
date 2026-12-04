//! policy.privacy: the public mirror's boundary. A scan that finds space-identifying text in
//! what is about to enter a public repository, so it can be refused before it lands, and the
//! owner's two private lists that tune it.
//!
//! Ported from the platform's `pigeon_core::privacy` and the pure parts of its `privacy` and
//! `privacy_lists` capabilities.
//!
//! - **The deny-list is never written down.** The host derives it at runtime from the records it
//!   holds ([`sources::sources_from`]), less the platform's own vocabulary and the owner's
//!   exempt list, plus the owner's extra terms ([`Rules::derive`]); only its size is ever
//!   reported. Fixtures use placeholders.
//! - **A finding names where, never what**: `file:line (kind)`. As a problem it is
//!   `policy.privacy.finding` at the file and line, with the kind in `data`.
//! - **The lists change only with the owner's passkey**: the writes `exempt_set` and
//!   `terms_set` carry the term as their one sensitive field and declare nothing delegable.
#![forbid(unsafe_code)]

pub mod lists;
pub mod scan;
pub mod sources;

use std::collections::BTreeSet;

use pigeon_kit::declare::{Effect, code, write};
use pigeon_kit::machine::{args, output, unknown_tool};
use pigeon_kit::{Declaration, Env, Placement, Problem, Problems, Pure, tool};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub use scan::{
    Finding, Kind, List, Lists, Report, Rules, Sources, Vocabulary, add_refusal, exempt_term,
    normalize, scan_change, scan_commits, scan_diff, scan_line, scan_message, scan_text, summary,
    term_digest,
};

/// The problem codes of `policy.privacy`.
pub mod codes {
    use pigeon_kit::Code;
    /// A line that identifies a space, a person or an account: `file:line (kind)`.
    pub const FINDING: Code = Code::new("policy.privacy.finding");
    /// A list entry that is empty or spans lines.
    pub const EMPTY: Code = Code::new("policy.privacy.empty");
    /// An exempt entry that is a whole record identifier: those are never exempt.
    pub const WHOLE_IDENTIFIER: Code = Code::new("policy.privacy.whole_identifier");
    /// An extra term shorter than three characters.
    pub const TOO_SHORT: Code = Code::new("policy.privacy.too_short");
    /// An extra term that is a platform name, which would refuse everything.
    pub const PLATFORM_NAME: Code = Code::new("policy.privacy.platform_name");
    /// A SHA-256 prefix too short, or matching more than one entry.
    pub const PREFIX: Code = Code::new("policy.privacy.prefix");
    /// The term at run time is not the one approved.
    pub const TERM_CHANGED: Code = Code::new("policy.privacy.term_changed");
    /// What was to be scanned could not be read (a malformed pack).
    pub const INVALID: Code = Code::new("policy.privacy.invalid");
}

/// A `policy.privacy.invalid` problem.
pub fn invalid(message: impl Into<String>) -> Problems {
    Problems::one(Problem::error(codes::INVALID, message))
}

/// How many findings a refusal names before it counts the rest.
pub const SHOWN: usize = 40;

/// Each finding as a `policy.privacy.finding` problem at its file and line, with its kind (and
/// commit) in `data`. Never the matched text.
pub fn problems(findings: &[Finding]) -> Problems {
    findings
        .iter()
        .map(|f| {
            let mut p = Problem::error(
                codes::FINDING,
                format!(
                    "{}:{} ({}): replace it with a generic placeholder (tenant-a, home-a, \
                     Person B, example.test, 00000000000000000000000000000001, \
                     example-source-bucket)",
                    f.file,
                    f.line,
                    f.kind.as_str()
                ),
            )
            .at_file(f.file.clone(), u32::try_from(f.line).unwrap_or(u32::MAX), 0)
            .with("kind", f.kind.as_str());
            if let Some(c) = &f.commit {
                p = p.with("commit", c.as_str());
            }
            p
        })
        .collect()
}

/// Why `report` refuses, if it has findings: one problem per finding, the first [`SHOWN`].
pub fn refusal(report: &Report) -> Problems {
    let mut out = problems(&report.findings[..report.findings.len().min(SHOWN)]);
    if report.findings.len() > SHOWN {
        out.push(
            Problem::note(
                codes::FINDING,
                format!("and {} more", report.findings.len() - SHOWN),
            )
            .with("more", report.findings.len() - SHOWN),
        );
    }
    out
}

/// What the host gives a scan: where the terms come from, the platform's vocabulary (its
/// identifiers and paths) and the owner's lists. Assembled at runtime; never kept.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Basis {
    #[serde(default)]
    pub sources: Sources,
    /// The platform's own identifiers (Worker names, scripts, queues, templates).
    #[serde(default)]
    pub vocabulary: Vec<String>,
    /// The platform's own paths and path patterns.
    #[serde(default)]
    pub paths: Vec<String>,
    #[serde(default)]
    pub lists: Lists,
}

impl Basis {
    /// The rules it derives.
    pub fn rules(&self) -> Rules {
        let mut v = Vocabulary::default();
        for id in &self.vocabulary {
            v.add_id(id);
        }
        for p in &self.paths {
            v.add_path(p);
        }
        let lists = Lists::new(
            self.lists.exempt.iter().cloned(),
            self.lists.terms.iter().cloned(),
        );
        Rules::derive(&self.sources, &v, &lists)
    }
}

/// What `policy.privacy` is.
pub fn declaration() -> Declaration {
    let set_input = json!({
        "type": "object",
        "additionalProperties": false,
        "properties": {
            "term": {"type": "string"},
            "sha256": {"type": "string", "description": "To remove: the entry's SHA-256 prefix (at least 8 hex characters) instead of the term."},
            "remove": {"type": "boolean"}
        }
    });
    let change = json!({
        "type": "object",
        "properties": {
            "list": {"enum": ["exempt", "terms"]},
            "action": {"enum": ["add", "remove"]},
            "sha256": {"type": "string"},
            "length": {"type": "integer"},
            "term": {"type": "string"}
        },
        "required": ["list", "action", "sha256", "length"]
    });
    Declaration::new(
        "policy.privacy",
        "The public mirror's boundary: a scan for space-identifying text, and the owner's private lists.",
        pigeon_kit::version!(),
    )
    .depends("git", "^0.1")
    .depends("git.rebase", "^0.1")
    .tool(
        tool("scan")
            .read()
            .describe("Scan a diff, a text or lines against the deny-list the host derived: findings as file:line (kind), never the text.")
            .input(json!({
                "type": "object",
                "properties": {
                    "basis": {"type": "object"},
                    "diff": {"type": "string"},
                    "text": {"type": "string"},
                    "file": {"type": "string"}
                },
                "required": ["basis"]
            })),
    )
    .tool(
        tool("add_check")
            .read()
            .describe("Whether a term may go on a list, and why not. Never repeats the term.")
            .input(json!({
                "type": "object",
                "properties": {
                    "list": {"enum": ["exempt", "terms"]},
                    "term": {"type": "string"},
                    "sources": {"type": "object"}
                },
                "required": ["list", "term"]
            })),
    )
    .tool(
        tool("propose")
            .read()
            .describe("The subject a list change would be, on the list as it is now, or why there is nothing to change.")
            .input(json!({
                "type": "object",
                "properties": {
                    "space": {"type": "string"},
                    "list": {"enum": ["exempt", "terms"]},
                    "ask": set_input.clone(),
                    "entries": {"type": "array"},
                    "sources": {"type": "object"}
                },
                "required": ["space", "list", "ask"]
            })),
    )
    .tool(
        tool("status")
            .read()
            .describe("How many entries each list holds and how many terms the deny-list has; with `hashes`, the exempt entries' SHA-256 prefixes. Never a term.")
            .input(json!({"type": "object", "properties": {"hashes": {"type": "boolean"}}})),
    )
    .tool(
        tool("exempt_set")
            .write()
            .describe("Add (or remove) a generic word on the owner's private exempt list. A whole record identifier is refused. The owner approves with their passkey; never delegated.")
            .input(set_input.clone()),
    )
    .tool(
        tool("terms_set")
            .write()
            .describe("Add (or remove) a private term on the owner's extra-terms list: denied like the records' own. At least 3 characters, not a platform name. The owner approves with their passkey; never delegated.")
            .input(set_input),
    )
    .write(
        write("exempt_set")
            .summary("Change the owner's private exempt list.")
            .change(change.clone())
            .effects(&[Effect::Update])
            .sensitive(&["term"]),
    )
    .write(
        write("terms_set")
            .summary("Change the owner's private extra-terms list.")
            .change(change)
            .effects(&[Effect::Update])
            .sensitive(&["term"]),
    )
    .problem(code(codes::FINDING).summary("a line identifies a space, person or account"))
    .problem(code(codes::EMPTY).summary("an empty or multi-line list entry"))
    .problem(code(codes::WHOLE_IDENTIFIER).summary("a whole record identifier is never exempt"))
    .problem(code(codes::TOO_SHORT).summary("an extra term is too short"))
    .problem(code(codes::PLATFORM_NAME).summary("an extra term is a platform name"))
    .problem(code(codes::PREFIX).summary("a SHA-256 prefix too short or ambiguous"))
    .problem(code(codes::TERM_CHANGED).summary("the term is not the one approved"))
    .problem(code(codes::INVALID).summary("what was to be scanned could not be read"))
    .placement(Placement::Inline)
}

/// The pure tools of `policy.privacy`.
pub struct Privacy;

#[derive(Deserialize)]
struct ScanArgs {
    basis: Basis,
    #[serde(default)]
    diff: Option<String>,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    file: Option<String>,
}

#[derive(Deserialize)]
struct AddArgs {
    list: List,
    term: String,
    #[serde(default)]
    sources: Sources,
}

#[derive(Deserialize)]
struct ProposeArgs {
    space: String,
    list: List,
    ask: lists::Ask,
    #[serde(default)]
    entries: Vec<String>,
    #[serde(default)]
    sources: Sources,
}

#[derive(Deserialize)]
struct StatusArgs {
    #[serde(default)]
    basis: Basis,
    #[serde(default)]
    hashes: bool,
}

/// What a scan answers.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Scanned {
    pub clean: bool,
    pub findings: Vec<Finding>,
    /// `file:line (kind)`, the first [`SHOWN`].
    pub summary: String,
    /// How many terms the deny-list held (never which).
    pub deny_terms: usize,
}

impl Pure for Privacy {
    fn declaration() -> Declaration {
        declaration()
    }

    fn call(_env: &Env, name: &str, input: &Value) -> Result<Value, Problems> {
        match name {
            "scan" => {
                let a: ScanArgs = args(input)?;
                let rules = a.basis.rules();
                let mut findings = Vec::new();
                if let Some(d) = &a.diff {
                    findings.extend(scan_diff(d, &rules));
                }
                if let Some(t) = &a.text {
                    findings.extend(scan_text(a.file.as_deref().unwrap_or("text"), t, &rules));
                }
                findings.sort();
                findings.dedup();
                output(&Scanned {
                    clean: findings.is_empty(),
                    summary: summary(&findings, SHOWN),
                    findings,
                    deny_terms: rules.len(),
                })
            }
            "add_check" => {
                let a: AddArgs = args(input)?;
                add_refusal(a.list, &a.term, &a.sources).check()?;
                Ok(json!({"allowed": true, "sha256": term_digest(&a.term)}))
            }
            "propose" => {
                let a: ProposeArgs = args(input)?;
                output(&lists::propose(
                    &a.space, a.list, &a.ask, &a.entries, &a.sources,
                )?)
            }
            "status" => {
                let a: StatusArgs = args(input)?;
                let exempt: Vec<String> = a.basis.lists.exempt.iter().cloned().collect();
                let terms: Vec<String> = a.basis.lists.terms.iter().cloned().collect();
                let vocabulary: BTreeSet<&String> = a.basis.vocabulary.iter().collect();
                Ok(lists::status(
                    &exempt,
                    &terms,
                    a.basis.rules().len(),
                    vocabulary.len(),
                    a.hashes,
                ))
            }
            other => Err(unknown_tool(&declaration(), other)),
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn its_declaration_checks() {
        let problems = pigeon_kit::declare::check(&super::declaration());
        assert!(problems.is_empty(), "{problems}");
    }
}
