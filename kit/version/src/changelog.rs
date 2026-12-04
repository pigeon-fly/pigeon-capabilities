//! A crate's `CHANGELOG.toml`: its [`Entry`] list as data, newest first.
//!
//! ```toml
//! [[entry]]
//! version = "0.2.0"
//! breaking = true
//! summary = "Options are typed."
//! migration = "Rename `max` to `max_bytes` in each declaration."
//!
//! [[entry]]
//! version = "0.1.0"
//! summary = "First release."
//! ```

use pigeon_kit_problem::{Problem, Problems, codes};
use serde::{Deserialize, Serialize};

use crate::{Component, Entry, Kind};

/// A parsed `CHANGELOG.toml`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Changelog {
    /// Newest first.
    #[serde(default, rename = "entry")]
    pub entries: Vec<Entry>,
}

impl Changelog {
    /// Parses the text of a `CHANGELOG.toml`. `file` names it in problems.
    pub fn parse(file: &str, text: &str) -> Result<Self, Problems> {
        toml::from_str(text).map_err(|e| {
            let (line, col) = e.span().map(|s| line_col(text, s.start)).unwrap_or((0, 0));
            Problems::one(
                Problem::error(
                    codes::version::CHANGELOG,
                    format!("the changelog does not parse: {}", e.message()),
                )
                .at_file(file, line, col),
            )
        })
    }

    /// The component it describes at `version`.
    pub fn component(&self, name: &str, kind: Kind, version: &str) -> Component {
        Component {
            name: name.into(),
            kind,
            version: version.into(),
            serves: Vec::new(),
            changelog: self.entries.clone(),
        }
    }

    /// What is wrong with it for component `name` at `version` (the crate's version): the rules
    /// of [`Component::problems`].
    pub fn problems(&self, name: &str, version: &str) -> Problems {
        self.component(name, Kind::Capability, version).problems()
    }

    /// The newest entry.
    pub fn newest(&self) -> Option<&Entry> {
        self.entries.first()
    }
}

/// The 1-based line and column of byte `offset` in `text`.
pub(crate) fn line_col(text: &str, offset: usize) -> (u32, u32) {
    let before = &text[..offset.min(text.len())];
    let line = before.matches('\n').count() + 1;
    let col = before.rsplit('\n').next().map_or(0, |l| l.chars().count()) + 1;
    (
        u32::try_from(line).unwrap_or(u32::MAX),
        u32::try_from(col).unwrap_or(u32::MAX),
    )
}
