//! Approval cards: subjects in words (design.md, "Approvals"; the console's approval panel).
//!
//! A card's title, steps, state and view, over any [`Approval`]: each subject is shown by what its
//! write declares, its summary with the change's fields filled in, what it does in words, its
//! fields, and a diff of the declared fields against what is so now. Sensitive fields are hidden
//! because the write declares them, not because of their names.
#![forbid(unsafe_code)]

use pigeon_approvals::executor::Current;
use pigeon_approvals::floor;
use pigeon_approvals::sensitive::{HIDDEN, is_sensitive};
use pigeon_approvals::undo::{self, Way};
use pigeon_approvals::{Approval, RunStatus, State, Via};
use pigeon_kit::change::{Observed, Subject};
use pigeon_kit::declare::{Effect, WriteSpec};
use pigeon_kit::env::{Env, format_time};
use pigeon_kit::machine::{Pure, args, output, unknown_tool};
use pigeon_kit::problem::Problems;
use pigeon_kit::{Declaration, tool};
use pigeon_policy::{ApproverSet, Party};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// A field of a change, as shown.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Field {
    /// Dotted, list items by index: `connection.key`, `steps.0.name`.
    pub path: String,
    /// The value, or [`HIDDEN`].
    pub value: Value,
}

/// One difference between what is so now and what the change sets.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Change {
    pub path: String,
    /// What is so now; none when it is new.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<Value>,
    /// What the change sets; none when it goes away.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<Value>,
    /// A sensitive field: it changes, and neither value is shown.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hidden: bool,
}

/// One subject, in words.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SubjectCard {
    /// `home-a:email.import.start`.
    pub address: String,
    /// The write's summary with the change's fields filled in, or what it is when it has none.
    pub summary: String,
    /// What it does, as its write declares (a computed write: as its steps list).
    pub effects: Vec<Effect>,
    /// What it does: "creates", "deletes", …
    pub does: Vec<String>,
    /// Whether it overwrites, deletes, purges or revokes.
    pub destructive: bool,
    /// Why no delegate may approve it, when something keeps it with the person.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub never_delegated: Vec<String>,
    /// The change's fields, sensitive ones hidden.
    pub fields: Vec<Field>,
    /// What changes, when the host gave what is so now.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub diff: Vec<Change>,
    /// What it was proposed on.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub basis: Vec<Observed>,
}

/// One slot of the approver set.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Slot {
    pub party: Party,
    /// "the owner of home-a".
    pub words: String,
    /// Who filled it, when someone has.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
}

/// A decision a delegate made for the person, as the card shows it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Delegated {
    /// The delegate.
    pub by: String,
    pub grant: String,
    /// Its reason, kept with it.
    pub reason: String,
    /// When it may run, RFC 3339, when it is held.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runs_at: Option<String>,
    /// Whole minutes left in the hold (rounded up), when it is held.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runs_in_min: Option<i64>,
    /// "decided for you by ai-agent:executor under grant grant-1".
    pub line: String,
}

/// An approval, as the console's approval panel and the CLI show it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Card {
    pub id: String,
    pub title: String,
    pub state: State,
    /// Where it stands, in words.
    pub status: String,
    /// What every approver signs.
    pub digest: String,
    pub proposer: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reason: String,
    /// When it expires, RFC 3339.
    pub expires: String,
    pub approvers: Vec<Slot>,
    /// Whether any subject is destructive.
    pub destructive: bool,
    /// Whether a delegate may approve it, by the floor worked out when it was filed (an
    /// `expose` only where a grant names it).
    pub delegable: bool,
    /// A delegate's decision for the person, when one approved it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delegated: Option<Delegated>,
    /// How it can be taken back now: stop it while held, or propose its reversal once it ran.
    pub undo: Way,
    pub subjects: Vec<SubjectCard>,
}

/// One line of a card, with its kind, as a list of a plan's steps shows it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Line {
    /// The write (`buckets.hydrate.start`) for a subject's summary; `does`, `field` or
    /// `approvers` for the rest.
    pub kind: String,
    pub text: String,
}

impl Card {
    /// The card as lines: for each subject its summary (kind: its write), what it does, and
    /// each field (sensitive ones hidden); then who approves.
    pub fn lines(&self) -> Vec<Line> {
        let line = |kind: &str, text: String| Line {
            kind: kind.to_owned(),
            text,
        };
        let mut out = Vec::new();
        for s in &self.subjects {
            let write = s
                .address
                .split_once(':')
                .map_or(s.address.as_str(), |(_, w)| w);
            out.push(line(write, s.summary.clone()));
            if !s.does.is_empty() {
                out.push(line("does", format!("it {}", s.does.join(", "))));
            }
            for f in &s.fields {
                out.push(line("field", format!("{} = {}", f.path, text_of(&f.value))));
            }
        }
        let who: Vec<String> = self.approvers.iter().map(|a| a.words.clone()).collect();
        if !who.is_empty() {
            out.push(line(
                "approvers",
                format!("approved by {}", who.join(" and ")),
            ));
        }
        out
    }
}

/// An effect in words.
pub fn effect_words(e: Effect) -> &'static str {
    match e {
        Effect::Create => "creates",
        Effect::Update => "changes (the previous value is kept)",
        Effect::Overwrite => "overwrites, without keeping what was there",
        Effect::Delete => "deletes",
        Effect::Purge => "removes for good",
        Effect::Revoke => "revokes access",
        Effect::Expose => "publishes or shares",
        Effect::Spend => "costs money",
    }
}

/// The change's leaves, dotted, sensitive subtrees as one hidden field.
pub fn fields(change: &Value, sensitive: &[String]) -> Vec<Field> {
    let mut out = Vec::new();
    leaves(change, "", sensitive, &mut out);
    out
}

fn leaves(v: &Value, at: &str, sensitive: &[String], out: &mut Vec<Field>) {
    if !at.is_empty() && is_sensitive(at, sensitive) {
        out.push(Field {
            path: at.to_owned(),
            value: Value::String(HIDDEN.into()),
        });
        return;
    }
    let join = |k: &str| {
        if at.is_empty() {
            k.to_owned()
        } else {
            format!("{at}.{k}")
        }
    };
    match v {
        Value::Object(m) if !m.is_empty() => {
            for (k, inner) in m {
                leaves(inner, &join(k), sensitive, out);
            }
        }
        Value::Array(a) if !a.is_empty() => {
            for (i, inner) in a.iter().enumerate() {
                leaves(inner, &join(&i.to_string()), sensitive, out);
            }
        }
        other if !at.is_empty() => out.push(Field {
            path: at.to_owned(),
            value: other.clone(),
        }),
        _ => {}
    }
}

/// What differs between `before` (what is so now) and `after` (the change), by field.
pub fn diff(before: &Value, after: &Value, sensitive: &[String]) -> Vec<Change> {
    let b = fields(before, sensitive);
    let a = fields(after, sensitive);
    let mut out = Vec::new();
    for f in &a {
        let was = b.iter().find(|x| x.path == f.path);
        let hidden = f.value == HIDDEN;
        match was {
            Some(w) if w.value == f.value && !hidden => {}
            _ if hidden => out.push(Change {
                path: f.path.clone(),
                before: None,
                after: None,
                hidden: true,
            }),
            w => out.push(Change {
                path: f.path.clone(),
                before: w.map(|w| w.value.clone()),
                after: Some(f.value.clone()),
                hidden: false,
            }),
        }
    }
    for w in &b {
        if !a.iter().any(|f| f.path == w.path) {
            out.push(Change {
                path: w.path.clone(),
                before: (w.value != HIDDEN).then(|| w.value.clone()),
                after: None,
                hidden: w.value == HIDDEN,
            });
        }
    }
    out
}

/// A field's value as text in a sentence.
fn text_of(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => "nothing".into(),
        Value::Array(a) => a.iter().map(text_of).collect::<Vec<_>>().join(", "),
        other => other.to_string(),
    }
}

/// The write's summary with `{path}` filled from the change (a sensitive one as [`HIDDEN`],
/// an absent one as `?`); without a summary, what it is: "identity.passkeys.remove in home-a".
pub fn summary(subject: &Subject, write: &WriteSpec) -> String {
    if write.summary.trim().is_empty() {
        return format!("{} in {}", subject.to.tool_ref(), subject.to.space);
    }
    let mut out = String::new();
    let mut rest = write.summary.as_str();
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let Some(close) = after.find('}') else {
            out.push_str(&rest[open..]);
            rest = "";
            break;
        };
        let path = &after[..close];
        let shown = if is_sensitive(path, &write.sensitive) {
            HIDDEN.to_owned()
        } else {
            match pigeon_kit::options::at(&subject.change, path) {
                Value::Null => "?".to_owned(),
                v => text_of(v),
            }
        };
        out.push_str(&shown);
        rest = &after[close + 1..];
    }
    out.push_str(rest);
    out
}

/// One subject in words, with a diff when `before` is given.
pub fn subject_card(subject: &Subject, write: &WriteSpec, before: Option<&Value>) -> SubjectCard {
    let effects = floor::effects_of(subject, write).unwrap_or_else(|_| write.effects.clone());
    let mut does: Vec<String> = effects
        .iter()
        .map(|e| effect_words(*e).to_owned())
        .collect();
    does.dedup();
    SubjectCard {
        address: subject.to.to_string(),
        summary: summary(subject, write),
        destructive: effects.iter().any(Effect::is_destructive),
        effects,
        does,
        never_delegated: Vec::new(),
        fields: fields(&subject.change, &write.sensitive),
        diff: before
            .map(|b| diff(b, &subject.change, &write.sensitive))
            .unwrap_or_default(),
        basis: subject.basis.clone(),
    }
}

/// The delegate's decision on `a`, at `now_ms`.
pub fn delegated(a: &Approval, now_ms: i64) -> Option<Delegated> {
    let d = a.delegated().last()?;
    let Via::Grant(grant) = &d.via else {
        return None;
    };
    let held = a.held_until_ms.filter(|_| a.is_held(now_ms));
    let runs_in_min = held.map(|t| (t - now_ms + 59_999) / 60_000);
    let line = format!(
        "decided for you by {} under grant {grant}{}",
        d.by,
        runs_in_min.map_or_else(String::new, |m| format!(
            "; runs in {m} min unless you stop it"
        ))
    );
    Some(Delegated {
        by: d.by.clone(),
        grant: grant.clone(),
        reason: d.reason.clone(),
        runs_at: held.map(format_time),
        runs_in_min,
        line,
    })
}

fn status(a: &Approval, now_ms: i64) -> String {
    if a.is_held(now_ms)
        && let Some(d) = delegated(a, now_ms)
    {
        return format!("Approved for you by {}; {}", d.by, {
            let m = d.runs_in_min.unwrap_or(0);
            format!("runs in {m} min, unless you stop it")
        });
    }
    let ended = a
        .ended
        .as_ref()
        .map(|e| e.message.clone())
        .unwrap_or_default();
    match a.state {
        State::Proposed => format!("Waits for {}", ApproverSet::of(a.missing()).words()),
        State::Approved => {
            "Approved; it runs once the policy and what it was proposed on are checked again".into()
        }
        State::Denied => format!("Refused: {ended}"),
        State::Expired => format!("Expired: {ended}"),
        State::Stale => format!("Not run: {ended}"),
        State::Executed => match a.run.as_ref().map(|r| r.status) {
            Some(RunStatus::Done) | None => "Done".into(),
            Some(RunStatus::Running) => "Running, once".into(),
            Some(RunStatus::Failed) => {
                let why = a
                    .run
                    .as_ref()
                    .and_then(|r| r.problems.iter().next())
                    .map_or_else(String::new, |p| format!(": {}", p.message));
                format!("Failed{why}")
            }
        },
    }
}

/// The card for `a` at `now_ms`: each subject by its write (`approvals.unknown_write` for one
/// the host does not carry), with a diff against `before[i]` where given, what keeps it from
/// delegates, a delegate's decision and its hold, and how to take it back.
pub fn render(
    a: &Approval,
    current: &Current,
    before: &[Option<Value>],
    now_ms: i64,
) -> Result<Card, Problems> {
    let writes = current.writes_for(&a.bundle.0)?;
    let bars = a.floor.clone().unwrap_or_default();
    let subjects: Vec<SubjectCard> = a
        .bundle
        .0
        .iter()
        .zip(&writes)
        .enumerate()
        .map(|(i, (s, w))| {
            let mut c = subject_card(s, w, before.get(i).and_then(Option::as_ref));
            c.never_delegated = bars
                .iter()
                .filter(|b| b.index == i)
                .map(|b| b.message.clone())
                .collect();
            c
        })
        .collect();
    let delegable = a.floor.is_some() && bars.iter().all(floor::Bar::waivable);
    let title = match subjects.as_slice() {
        [one] => one.summary.clone(),
        many => {
            let spaces: Vec<String> = {
                let mut v: Vec<String> =
                    a.bundle.0.iter().map(|s| s.to.space.to_string()).collect();
                v.dedup();
                v
            };
            format!("{} changes in {}", many.len(), spaces.join(", "))
        }
    };
    let filled: Vec<(Party, String)> = a
        .decisions
        .iter()
        .filter(|d| d.approve)
        .filter_map(|d| d.party.clone().map(|p| (p, d.by.clone())))
        .collect();
    let approvers = a
        .approvers
        .parties()
        .iter()
        .map(|p| Slot {
            party: p.clone(),
            words: p.words(),
            by: filled
                .iter()
                .find(|(f, _)| f == p)
                .map(|(_, by)| by.clone()),
        })
        .collect();
    Ok(Card {
        id: a.id.clone(),
        title,
        state: a.state,
        status: status(a, now_ms),
        digest: a.digest.to_string(),
        proposer: a.proposer.clone(),
        reason: a.reason.clone(),
        expires: format_time(a.expires_ms),
        approvers,
        destructive: subjects.iter().any(|s| s.destructive),
        delegable,
        delegated: delegated(a, now_ms),
        undo: undo::way(a, now_ms),
        subjects,
    })
}

/// What `approvals.cards` is.
pub fn declaration() -> Declaration {
    Declaration::new(
        "approvals.cards",
        "Approval cards: subjects in words, diffs of declared fields, sensitive fields hidden.",
        pigeon_kit::version!(),
    )
    .depends("approvals", "^0.2")
    .depends("policy", "^0.1")
    .tool(
        tool("render")
            .read()
            .describe("An approval as a card: its subjects in words, their fields and diffs, who approves, where it stands.")
            .input(json!({"type": "object", "properties": {
                "approval": {"type": "object"}, "current": {"type": "object"}, "before": {"type": "array"}},
                "required": ["approval", "current"]})),
    )
}

/// Cards as a pure capability.
pub struct Cards;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RenderArgs {
    approval: Approval,
    current: Current,
    #[serde(default)]
    before: Vec<Option<Value>>,
}

impl Pure for Cards {
    fn declaration() -> Declaration {
        declaration()
    }

    fn call(env: &Env, name: &str, input: &Value) -> Result<Value, Problems> {
        match name {
            "render" => {
                let a: RenderArgs = args(input)?;
                output(&render(&a.approval, &a.current, &a.before, env.now_ms)?)
            }
            other => Err(unknown_tool(&declaration(), other)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pigeon_kit::{Address, write};

    #[test]
    fn its_declaration_checks() {
        let problems = pigeon_kit::declare::check(&declaration());
        assert!(problems.is_empty(), "{problems}");
    }

    #[test]
    fn tool_fixtures() {
        pigeon_kit_testing::check_tools!(Cards, "fixtures/tools");
    }

    #[test]
    fn summaries_fill_and_hide() {
        let s = Subject::new(
            Address::new("home-a", "buckets.backblaze", "connect"),
            json!({"name": "archive", "key": "example-secret"}),
        );
        let w = write("connect")
            .summary("Connect Backblaze as {name} with key {key} in {region}")
            .sensitive(&["key"]);
        assert_eq!(
            summary(&s, &w),
            "Connect Backblaze as archive with key ‹hidden› in ?"
        );
        assert_eq!(
            summary(&s, &write("connect")),
            "buckets.backblaze.connect in home-a"
        );
        let shown = fields(&s.change, &w.sensitive);
        assert!(
            !serde_json::to_string(&shown)
                .unwrap()
                .contains("example-secret")
        );
    }

    #[test]
    fn a_card_reads_as_lines_with_secrets_hidden() {
        let env = Env {
            now_ms: 1_000,
            entropy: [1; 32],
        };
        let s = Subject::new(
            Address::new("home-a", "buckets.backblaze", "connect"),
            json!({"name": "archive", "key": "example-secret"}),
        );
        let w = write("connect")
            .summary("Connect Backblaze as {name}")
            .effects(&[Effect::Create])
            .sensitive(&["key"]);
        let d = Declaration::new(
            "buckets.backblaze",
            "Backblaze",
            pigeon_kit::Version::new(0, 1, 0),
        )
        .write(w);
        let current = Current::carrying(pigeon_policy::DEFAULT, [&d]);
        let p = pigeon_approvals::Proposal {
            subjects: vec![s],
            proposer: "person:home-a".into(),
            reason: String::new(),
            lifetime: Default::default(),
            after: None,
        };
        let a = pigeon_approvals::executor::file(&env, &p, &current).unwrap();
        let lines = render(&a, &current, &[], env.now_ms).unwrap().lines();
        let kinds: Vec<&str> = lines.iter().map(|l| l.kind.as_str()).collect();
        assert_eq!(
            kinds,
            [
                "buckets.backblaze.connect",
                "does",
                "field",
                "field",
                "approvers"
            ]
        );
        assert_eq!(lines[0].text, "Connect Backblaze as archive");
        assert_eq!(lines[1].text, "it creates");
        assert_eq!(lines[4].text, "approved by the owner of home-a");
        let all = serde_json::to_string(&lines).unwrap();
        assert!(!all.contains("example-secret"), "{all}");
    }

    #[test]
    fn diffs() {
        let before =
            json!({"pin": "^1", "options": {"mailboxes": "inbox", "max": 5}, "key": "old"});
        let after = json!({"pin": "^2", "options": {"mailboxes": "inbox"}, "key": "new"});
        let d = diff(&before, &after, &["key".to_owned()]);
        let paths: Vec<&str> = d.iter().map(|c| c.path.as_str()).collect();
        assert_eq!(paths, ["key", "pin", "options.max"]);
        assert!(d[0].hidden && d[0].before.is_none());
        assert_eq!(d[1].before, Some(json!("^1")));
        assert_eq!(d[2].after, None);
    }
}
