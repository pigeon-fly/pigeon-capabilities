//! Every space one console shows (design.md, "Every space you reach, in one console"):
//!
//! ```text
//! the console's space          every panel it runs; approvals you answer
//! spaces you are a member of   its panels, as far as your role allows (a viewer reads)
//! spaces shared with it        only the tools granted by share/accept
//! ```
//!
//! The console's space is the source: `spaces.federation::reach` lists what it reaches (itself
//! and the peers that share with it), and each space the person is a member of is reached as
//! that space's own connection would reach it. Every read is still an `Address` the host
//! checks with `permitted` on each call, so a revoke hides a space at once. A headless space
//! needs nothing: its panels are in the declarations, and any console shows them.

use pigeon_identity_membership::{Access, Role};
use pigeon_kit::Declaration;
use pigeon_kit::console::{ConsoleSchema, Panel};
use pigeon_kit::declare::Access as ToolAccess;
use pigeon_spaces::Record;
use pigeon_spaces_federation::{Caller, Offers, Rules, Via, reach};
use serde::{Deserialize, Serialize};

/// How the console reaches a space.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum How {
    /// The console's own space.
    ThisConsole,
    /// A space the person is a member of.
    Member,
    /// A peer that shares tools with the console's space.
    Shared,
}

/// One space in the switcher.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Choice {
    pub space: String,
    pub how: How,
    /// The person's role there.
    pub role: Role,
    /// `capability.tool` the console may call there, sorted.
    pub tools: Vec<String>,
    /// What the switcher says: `this console`, `member · Owner`, `shared · 3 reads`.
    pub label: String,
}

impl Choice {
    /// Whether the person may answer approvals and enter secrets here: their own role is
    /// enough to write, and the space is theirs, not a peer reached by its share.
    pub fn may_write(&self) -> bool {
        self.how != How::Shared && self.role >= Role::needed_for(ToolAccess::Approve)
    }

    /// Whether a read tool is callable here.
    pub fn reads(&self, tool: &str) -> bool {
        self.tools.iter().any(|t| t == tool)
    }
}

fn title(role: Role) -> String {
    let n = role.name();
    let mut c = n.chars();
    c.next()
        .map(|f| f.to_ascii_uppercase().to_string() + c.as_str())
        .unwrap_or_default()
}

fn label(how: How, role: Role, tools: usize) -> String {
    match how {
        How::ThisConsole => "this console".into(),
        How::Member => format!("member · {}", title(role)),
        How::Shared => format!("shared · {tools} read{}", if tools == 1 { "" } else { "s" }),
    }
}

/// Every space the console of `source` shows the person `caller` is: the console's own
/// space, then each space they are a member of, then each peer that shares with it, each by
/// id. `records` are the spaces' records the host holds; `offers` what each runs.
pub fn choices(
    caller: &Caller,
    source: &Record,
    records: &[Record],
    access: &Access,
    offers: &Offers,
    rules: &Rules,
) -> Vec<Choice> {
    let here = reach(caller, source, records, access, offers, rules);
    let mut out: Vec<Choice> = Vec::new();
    if let Some(own) = here.space(&source.id).filter(|s| s.via == Via::Local) {
        out.push(Choice {
            space: own.space.clone(),
            how: How::ThisConsole,
            role: own.role,
            label: label(How::ThisConsole, own.role, own.tools.len()),
            tools: own.tools.clone(),
        });
    }
    let mut members: Vec<&Record> = records
        .iter()
        .filter(|r| r.id != source.id && access.exact_role(&r.id).is_some())
        .collect();
    members.sort_by(|a, b| a.id.cmp(&b.id));
    members.dedup_by(|a, b| a.id == b.id);
    for r in members {
        let theirs = reach(caller, r, &[], access, offers, rules);
        if let Some(s) = theirs.space(&r.id).filter(|s| s.via == Via::Local) {
            out.push(Choice {
                space: s.space.clone(),
                how: How::Member,
                role: s.role,
                label: label(How::Member, s.role, s.tools.len()),
                tools: s.tools.clone(),
            });
        }
    }
    for s in here.spaces.iter().filter(|s| s.via == Via::Shared) {
        if out.iter().any(|c| c.space == s.space) {
            continue;
        }
        out.push(Choice {
            space: s.space.clone(),
            how: How::Shared,
            role: s.role,
            label: label(How::Shared, s.role, s.tools.len()),
            tools: s.tools.clone(),
        });
    }
    out
}

/// One panel as it shows in a space: the capability, the panel's index in its schema, and the
/// blocks whose read the space allows.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Shown {
    pub capability: String,
    pub panel: usize,
    pub area: String,
    pub blocks: Vec<usize>,
    /// The secret slots the person may fill here.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub secrets: Vec<String>,
}

fn shown_blocks(panel: &Panel, choice: &Choice) -> Vec<usize> {
    panel
        .blocks
        .iter()
        .enumerate()
        .filter(|(_, b)| choice.reads(&b.source().tool))
        .map(|(i, _)| i)
        .collect()
}

/// The panels a space shows, by capability: those with at least one block it may read. A
/// capability's secret slots show, on its first panel's side, where the person may write.
pub fn panels(choice: &Choice, catalogue: &[(Declaration, ConsoleSchema)]) -> Vec<Shown> {
    let mut out = Vec::new();
    for (d, schema) in catalogue {
        let runs = choice.tools.iter().any(|t| {
            t.strip_prefix(d.name.as_str())
                .is_some_and(|r| r.starts_with('.') && !r[1..].contains('.'))
        });
        let secrets: Vec<String> = if runs && choice.may_write() {
            schema.secrets.iter().map(|s| s.name.clone()).collect()
        } else {
            Vec::new()
        };
        let mut first = true;
        for (i, p) in schema.panels.iter().enumerate() {
            let blocks = shown_blocks(p, choice);
            if blocks.is_empty() {
                continue;
            }
            out.push(Shown {
                capability: d.name.clone(),
                panel: i,
                area: p.area.clone(),
                blocks,
                secrets: if first { secrets.clone() } else { Vec::new() },
            });
            first = false;
        }
    }
    out
}

/// Of the cards waiting, those the person answers in the spaces this console shows: one list
/// across spaces, each card naming its space.
pub fn approvals<'a, T>(
    cards: &'a [T],
    space_of: impl Fn(&T) -> &str,
    choices: &[Choice],
) -> Vec<&'a T> {
    cards
        .iter()
        .filter(|c| {
            choices
                .iter()
                .any(|ch| ch.space == space_of(c) && ch.may_write())
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels() {
        assert_eq!(label(How::ThisConsole, Role::Owner, 9), "this console");
        assert_eq!(label(How::Member, Role::Viewer, 2), "member · Viewer");
        assert_eq!(label(How::Shared, Role::Viewer, 1), "shared · 1 read");
        assert_eq!(label(How::Shared, Role::Viewer, 3), "shared · 3 reads");
    }
}
