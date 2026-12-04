//! Headless spaces (design.md, "Off: the CLI is the entry point"): with the console off, the
//! CLI reads and proposes, and `pigeon approve` and `pigeon secret set` take the passkey on a
//! **small fixed ceremony page of the platform**: one card or one slot, then back to the
//! terminal, as `pigeon space authorize` does. It is not the console.
//!
//! The flow, for a secret: the CLI reads the value from stdin and begins the write with its
//! hash ([`crate::writes::Step::Begin`]); it opens the ceremony page, where the person's
//! passkey answers the challenge bound to that hash; the browser goes back to the CLI's
//! loopback address; the CLI finishes with the value, which binds to the same purpose. For an
//! approval, the page shows the card and its digest, and the answer is the whole write.

use pigeon_identity_oauth::urls::{loopback_http, with_query};
use pigeon_kit::{Problem, Problems};
use serde::{Deserialize, Serialize};

use crate::codes;

/// Where the platform serves the ceremony page (under its reserved `/_pigeon/`).
pub const PATH: &str = "/_pigeon/ceremony/";

/// What one ceremony page shows.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "ceremony", rename_all = "snake_case")]
pub enum Ceremony {
    /// One approval card.
    Card { space: String, approval: String },
    /// One secret slot; the value stays in the terminal.
    Slot {
        space: String,
        capability: String,
        slot: String,
    },
}

/// A ceremony the CLI asks for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Request {
    #[serde(flatten)]
    pub ceremony: Ceremony,
    /// The CLI's loopback address, where the browser goes back.
    pub return_to: String,
    /// The CLI's state, sent back as it is.
    pub state: String,
}

impl Request {
    /// Checks it: the way back is plain HTTP to the loopback address only (never another
    /// site), and the state is there.
    pub fn check(&self) -> Result<(), Problems> {
        let mut out = Problems::new();
        if !loopback_http(&self.return_to) || self.return_to.contains('#') {
            out.push(
                Problem::error(
                    codes::CEREMONY,
                    "the ceremony goes back only to the CLI's loopback address",
                )
                .at_path("return_to")
                .with("return_to", self.return_to.as_str()),
            );
        }
        if self.state.len() < 16 {
            out.push(
                Problem::error(codes::CEREMONY, "the state is missing or too short")
                    .at_path("state"),
            );
        }
        let empty = match &self.ceremony {
            Ceremony::Card { space, approval } => space.is_empty() || approval.is_empty(),
            Ceremony::Slot {
                space,
                capability,
                slot,
            } => space.is_empty() || capability.is_empty() || slot.is_empty(),
        };
        if empty {
            out.push(Problem::error(
                codes::CEREMONY,
                "the ceremony names its space and its card or slot",
            ));
        }
        out.check()
    }

    /// The page's URL on the platform at `platform` (`https://example.test`).
    pub fn url(&self, platform: &str) -> String {
        let base = platform.trim_end_matches('/');
        let mut fields: Vec<(&str, &str)> = Vec::new();
        let kind = match &self.ceremony {
            Ceremony::Card { space, approval } => {
                fields.push(("space", space));
                fields.push(("approval", approval));
                "card"
            }
            Ceremony::Slot {
                space,
                capability,
                slot,
            } => {
                fields.push(("space", space));
                fields.push(("capability", capability));
                fields.push(("slot", slot));
                "slot"
            }
        };
        fields.push(("return_to", &self.return_to));
        fields.push(("state", &self.state));
        with_query(&format!("{base}{PATH}{kind}"), &fields)
    }

    /// Where the browser goes when the ceremony ends: back to the CLI with its state and the
    /// outcome (`done` or `refused`).
    pub fn back(&self, done: bool) -> String {
        with_query(
            &self.return_to,
            &[
                ("state", &self.state),
                ("outcome", if done { "done" } else { "refused" }),
            ],
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card(return_to: &str) -> Request {
        Request {
            ceremony: Ceremony::Card {
                space: "tenant-a".into(),
                approval: "apr-1".into(),
            },
            return_to: return_to.into(),
            state: "s".repeat(43),
        }
    }

    #[test]
    fn back_to_the_terminal_only() {
        let r = card("http://127.0.0.1:50000/done");
        r.check().unwrap();
        assert!(r.url("https://example.test/").starts_with("https://example.test/_pigeon/ceremony/card?space=tenant-a&approval=apr-1&return_to=http%3A%2F%2F127.0.0.1"));
        assert!(r.back(true).ends_with("&outcome=done"));
        assert_eq!(
            card("https://example.test/done")
                .check()
                .unwrap_err()
                .codes(),
            ["web.console.ceremony"]
        );
    }
}
