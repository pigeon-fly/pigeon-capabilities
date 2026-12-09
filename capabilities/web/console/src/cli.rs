//! The CLI's commands, generated from the declarations, as data (design.md, "Off: the CLI is
//! the entry point"). The CLI reads these at the stand-up; until then they are its contract.
//!
//! | Console | CLI |
//! |---|---|
//! | panels | a read command per read tool: `pigeon email backfill runs` |
//! | settings | `pigeon space set <capability> key=value`, from its options |
//! | changes | a proposal command per write: `pigeon propose email backfill start --bytes …` |
//! | approvals | `pigeon approvals`; `pigeon approve <id>` |
//! | secret input | `pigeon secret set <capability> <slot>` (value on stdin) |
//!
//! `approve` and `secret set` take the passkey on the platform's ceremony page
//! ([`crate::ceremony`]). A command never edits: a write's command proposes it.

use pigeon_kit::Declaration;
use pigeon_kit::declare::Access;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// What a command does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// Calls a read tool and prints its answer.
    Read,
    /// Proposes a write: an approval card, answered in a console or with `approve`.
    Propose,
    /// Proposes a change of a capability's options in the space's record.
    Set,
    /// Lists the cards waiting for the person.
    Approvals,
    /// Answers a card with a passkey, on the ceremony page.
    Approve,
    /// Enters a secret with a passkey, on the ceremony page; the value from stdin.
    Secret,
}

/// One argument.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Arg {
    pub name: String,
    /// `string`, `integer`, `number`, `boolean`, `object`, `array`, or one of `choices`.
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub choices: Vec<String>,
    pub required: bool,
    /// A positional argument, not a `--flag`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub positional: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub help: String,
}

/// One command.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Command {
    /// After `pigeon`: `["email", "import", "runs"]`.
    pub words: Vec<String>,
    pub kind: Kind,
    /// The tool it calls, `capability.tool`, when it calls one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool: Option<String>,
    pub summary: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<Arg>,
    /// Reads a value from stdin (a secret), never from an argument.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stdin: bool,
    /// Its call shown as the console's "propose a change" hint.
    pub usage: String,
}

fn words_of(capability: &str) -> Vec<String> {
    capability.split('.').map(str::to_owned).collect()
}

/// A tool's arguments from its input schema: `properties`, `required`, `enum`, `description`.
pub fn args_of(schema: &Value) -> Vec<Arg> {
    let required: Vec<&str> = schema["required"]
        .as_array()
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let mut out: Vec<Arg> = schema["properties"]
        .as_object()
        .map(|props| {
            props
                .iter()
                .map(|(name, p)| {
                    let choices: Vec<String> = p["enum"]
                        .as_array()
                        .map(|a| {
                            a.iter()
                                .filter_map(Value::as_str)
                                .map(str::to_owned)
                                .collect()
                        })
                        .unwrap_or_default();
                    Arg {
                        name: name.clone(),
                        kind: if choices.is_empty() {
                            p["type"].as_str().unwrap_or("string").to_owned()
                        } else {
                            "choice".into()
                        },
                        choices,
                        required: required.contains(&name.as_str()),
                        positional: false,
                        help: p["description"].as_str().unwrap_or_default().to_owned(),
                    }
                })
                .collect()
        })
        .unwrap_or_default();
    // Required first, each group by name.
    out.sort_by(|a, b| {
        b.required
            .cmp(&a.required)
            .then_with(|| a.name.cmp(&b.name))
    });
    out
}

fn usage(words: &[String], args: &[Arg]) -> String {
    let mut u = format!("pigeon {}", words.join(" "));
    for a in args.iter().filter(|a| a.required) {
        if a.positional {
            u.push_str(&format!(" <{}>", a.name));
        } else {
            u.push_str(&format!(" --{} <{}>", a.name, a.kind));
        }
    }
    u
}

fn command(
    words: Vec<String>,
    kind: Kind,
    tool: Option<String>,
    summary: &str,
    args: Vec<Arg>,
) -> Command {
    Command {
        usage: usage(&words, &args),
        words,
        kind,
        tool,
        summary: summary.to_owned(),
        args,
        stdin: kind == Kind::Secret,
    }
}

fn positional(name: &str, help: &str) -> Arg {
    Arg {
        name: name.into(),
        kind: "string".into(),
        choices: Vec::new(),
        required: true,
        positional: true,
        help: help.into(),
    }
}

fn space_flag() -> Arg {
    Arg {
        name: "space".into(),
        kind: "string".into(),
        choices: Vec::new(),
        required: false,
        positional: false,
        help: "The space; the one you signed in to by default.".into(),
    }
}

/// The commands of one capability: a read per read tool, a proposal per write, `space set`
/// for its options and `secret set` per secret.
pub fn commands_of(d: &Declaration) -> Vec<Command> {
    let mut out = Vec::new();
    for t in &d.tools {
        let full = format!("{}.{}", d.name, t.name);
        let mut args = args_of(&t.input_schema);
        args.push(space_flag());
        match t.access {
            Access::Read => {
                let mut w = words_of(&d.name);
                w.push(t.name.clone());
                out.push(command(w, Kind::Read, Some(full), &t.description, args));
            }
            Access::Write => {
                let mut w = vec!["propose".to_owned()];
                w.extend(words_of(&d.name));
                w.push(t.name.clone());
                let summary = d
                    .find_write(&t.name)
                    .map(|w| w.summary.clone())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| t.description.clone());
                out.push(command(w, Kind::Propose, Some(full), &summary, args));
            }
            // Answering is `pigeon approve`, never a command per tool.
            Access::Approve => {}
        }
    }
    if !d.options.is_empty() {
        let args = d
            .options
            .iter()
            .map(|o| Arg {
                name: o.name.clone(),
                kind: "option".into(),
                choices: Vec::new(),
                required: false,
                positional: false,
                help: o.hint.clone(),
            })
            .chain([space_flag()])
            .collect();
        let mut c = command(
            vec!["space".into(), "set".into(), d.name.clone()],
            Kind::Set,
            None,
            &format!(
                "Propose a change of {}'s settings in the space's record.",
                d.name
            ),
            args,
        );
        c.usage = format!("pigeon space set {} key=value…", d.name);
        out.push(c);
    }
    for s in &d.secrets {
        let mut c = command(
            vec![
                "secret".into(),
                "set".into(),
                d.name.clone(),
                s.name.clone(),
            ],
            Kind::Secret,
            None,
            if s.purpose.is_empty() {
                "Enter a secret with your passkey."
            } else {
                &s.purpose
            },
            vec![space_flag()],
        );
        c.usage = format!("pigeon secret set {} {} < value", d.name, s.name);
        out.push(c);
    }
    out
}

/// Every command the declarations give, and the two fixed ones (`approvals`, `approve`),
/// sorted by their words.
pub fn commands(declarations: &[Declaration]) -> Vec<Command> {
    let mut out: Vec<Command> = declarations.iter().flat_map(commands_of).collect();
    out.push(command(
        vec!["approvals".into()],
        Kind::Approvals,
        None,
        "The cards waiting for you, in every space you reach.",
        vec![space_flag()],
    ));
    out.push(command(
        vec!["approve".into()],
        Kind::Approve,
        None,
        "Answer a card with your passkey, on the platform's ceremony page.",
        vec![
            positional("id", "The card's id, from `pigeon approvals`."),
            Arg {
                name: "refuse".into(),
                kind: "boolean".into(),
                choices: Vec::new(),
                required: false,
                positional: false,
                help: "Refuse it instead.".into(),
            },
        ],
    ));
    out.sort_by(|a, b| a.words.cmp(&b.words));
    out.dedup_by(|a, b| a.words == b.words);
    out
}

/// The "propose a change" hint of a capability's write, or of its settings: the command, ready
/// to copy.
pub fn propose_hint(d: &Declaration, write: Option<&str>) -> Option<String> {
    let all = commands_of(d);
    let found = match write {
        Some(w) => all
            .into_iter()
            .find(|c| c.kind == Kind::Propose && c.words.last().map(String::as_str) == Some(w)),
        None => all.into_iter().find(|c| c.kind == Kind::Set),
    };
    found.map(|c| c.usage)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pigeon_kit::declare::{Effect, secret};
    use pigeon_kit::options::OptionSpec;
    use pigeon_kit::{Version, tool, write};
    use serde_json::json;

    fn d() -> Declaration {
        Declaration::new("email.backfill", "Import mail", Version::new(1, 0, 0))
            .option(OptionSpec::enumeration("mailboxes", &["all", "inbox"]).default("all"))
            .tool(tool("runs").read().describe("The imports, newest first."))
            .tool(tool("start").write().describe("Start an import.").input(
                json!({"type": "object", "required": ["source"], "properties": {
                    "source": {"type": "string", "description": "Where from."},
                    "mode": {"enum": ["all", "new"]}
                }}),
            ))
            .write(
                write("start")
                    .summary("Start an import")
                    .effects(&[Effect::Create]),
            )
            .tool(tool("answer").approve())
            .secret(secret("password").purpose("The mailbox's app password."))
    }

    #[test]
    fn from_a_declaration() {
        let all = commands(&[d()]);
        let words: Vec<String> = all.iter().map(|c| c.words.join(" ")).collect();
        assert_eq!(
            words,
            [
                "approvals",
                "approve",
                "email backfill runs",
                "propose email backfill start",
                "secret set email.backfill password",
                "space set email.backfill",
            ]
        );
        let start = all.iter().find(|c| c.kind == Kind::Propose).unwrap();
        assert_eq!(
            start.usage,
            "pigeon propose email backfill start --source <string>"
        );
        assert_eq!(start.args[1].choices, ["all", "new"]);
        let secret = all.iter().find(|c| c.kind == Kind::Secret).unwrap();
        assert!(secret.stdin);
        assert_eq!(
            propose_hint(&d(), None).unwrap(),
            "pigeon space set email.backfill key=value…"
        );
        assert_eq!(
            propose_hint(&d(), Some("start")).unwrap(),
            "pigeon propose email backfill start --source <string>"
        );
    }
}
