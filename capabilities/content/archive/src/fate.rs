//! What a decided file's type adds to its line, and whether a zip's own write waits on its
//! members. Ported from the platform's `ingest/engine.rs` (`fate`, `zip_fate`, `holds`).

use pigeon_content::{Kind, Verdict};
use serde::{Deserialize, Serialize};

use crate::container::{Container, NotOpened, NotOpenedReason};
use crate::limits::Flag;

/// What is known of a file once read, for its fate.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Facts {
    /// A zip (by its bytes, not its name).
    #[serde(default)]
    pub zip: bool,
    /// A document or package format ([`crate::classify`]): kept whole.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub container: Option<Container>,
    /// Its kind is `archive`.
    #[serde(default)]
    pub archive: bool,
    /// Larger than the scratch: hashed while streaming, not kept to open.
    #[serde(default)]
    pub over_spool: bool,
}

impl Facts {
    /// The facts of a file of `kind`, a zip or not.
    pub fn of(kind: Kind, zip: bool) -> Self {
        Facts {
            zip,
            archive: kind == Kind::Archive,
            ..Facts::default()
        }
    }
}

/// What the file's type adds to its line.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fate {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub flags: Vec<Flag>,
    /// It counts as an archive not opened.
    #[serde(default)]
    pub not_opened: bool,
    /// It is a zip to open now.
    #[serde(default)]
    pub open: bool,
    /// A document or package format, kept whole.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<NotOpened>,
}

/// The fate of a file at `depth` decided `verdict`: a document container is kept whole (flag
/// `not_opened`, not a problem); a zip in the spool goes to [`zip_fate`]; another archive is
/// kept unopened (flag `not_opened` unless it was over the spool, which has its own flag).
pub fn fate(facts: &Facts, verdict: Verdict, depth: u32, max_depth: u32, redo: bool) -> Fate {
    let mut f = Fate::default();
    if let Some(format) = facts.container {
        f.flags.push(Flag::NotOpened);
        f.note = Some(NotOpened {
            reason: NotOpenedReason::DocumentContainer,
            format,
        });
    } else if facts.zip && !facts.over_spool {
        f = zip_fate(verdict, depth, max_depth, redo);
    } else if facts.archive || facts.zip {
        if !facts.over_spool {
            f.flags.push(Flag::NotOpened);
        }
        f.not_opened = true;
    }
    f
}

/// The fate of a zip to open at `depth`, decided `verdict`: opened unless the space already
/// held it (it was opened when it was stored) or it is nested deeper than `max_depth`
/// (`depth_limit`). With `redo` (a listed object a resumed run records again, or a zip kept
/// whole that a run opens again) a held zip is opened too.
pub fn zip_fate(verdict: Verdict, depth: u32, max_depth: u32, redo: bool) -> Fate {
    let mut f = Fate::default();
    if verdict == Verdict::Duplicate && !redo {
        // Not opened again.
    } else if depth > max_depth {
        f.flags.push(Flag::DepthLimit);
        f.not_opened = true;
    } else {
        f.open = true;
    }
    f
}

/// Whether a zip's own write waits on its members: the run does not keep archives, the zip is
/// in the spool and to be opened within the depth limit, and it would be written; or
/// (`again`) it is a listed zip kept whole earlier that this run opens again.
pub fn holds(
    keep_archives: bool,
    facts: &Facts,
    verdict: Verdict,
    depth: u32,
    max_depth: u32,
    again: bool,
) -> bool {
    !keep_archives
        && facts.zip
        && !facts.over_spool
        && (matches!(verdict, Verdict::Upload | Verdict::WouldUpload)
            || (again && depth == 0 && verdict == Verdict::Duplicate))
        && depth <= max_depth
}
