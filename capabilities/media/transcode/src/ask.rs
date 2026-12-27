//! What the run asks its host, and what the host answers.

use pigeon_content_renditions::Row;
use pigeon_kit::machine::{Common, Reply};
use serde::{Deserialize, Serialize};

/// The folder in the container that holds the file in hand, and nothing else.
pub const WORK: &str = "/tmp/work";
/// The name the container reads a source by: `http://<this>/<sha256>`. The host answers it from
/// the bucket, `GET` and `HEAD` only, with ranges.
pub const SOURCE_HOST: &str = "media.internal";

/// A source as the index has it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub sha256: String,
    pub size: u64,
    /// The media type the index holds: a hint, and wrong for some files indexed long ago.
    pub mime: String,
}

/// What the bucket holds of a source.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Seen {
    pub sha256: String,
    /// Its first `content::SNIFF_BYTES` bytes, as hex. None: the bucket does not hold it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head: Option<String>,
    /// Every record under its `content.renditions::links_prefix`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub records: Vec<Text>,
}

/// A small object: its key and its text.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Text {
    pub key: String,
    pub text: String,
}

/// A file written in the container before a command runs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct File {
    pub path: String,
    pub text: String,
}

/// An object under the prefix a [`Ask::ListWork`] names.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Kept {
    pub key: String,
    pub size: u64,
    /// The SHA-256 the bucket checked it by when it was stored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
}

/// What the run asks its host. On the wire: `{"effect": "<kind>", …}`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "effect", rename_all = "snake_case")]
pub enum Ask {
    /// The index's sources by SHA-256, ascending, after `after`. Answered [`Answer::Sources`].
    ListSources {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        after: Option<String>,
        limit: u32,
    },
    /// Each source's first bytes and records. Answered [`Answer::Looked`].
    Look { sha256s: Vec<String> },
    /// Start the container of `image`, if it is not up. Answered `done`.
    Begin { image: String },
    /// Copy a source into the container, at `to`. Answered `done` or [`Answer::Lost`].
    Fetch {
        sha256: String,
        size: u64,
        to: String,
        /// Empty [`WORK`] first.
        fresh: bool,
    },
    /// Run `commands` in order, up to the first that does not end with 0, within `limit_ms` in
    /// all. Answered [`Answer::Ran`] or [`Answer::Lost`].
    Run {
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        files: Vec<File>,
        commands: Vec<Vec<String>>,
        limit_ms: u64,
        /// Empty [`WORK`] first.
        fresh: bool,
    },
    /// The objects under `prefix`. Answered [`Answer::Work`].
    ListWork { prefix: String },
    /// Copy a file of the container to `key`, the bucket checking it against `sha256`. Answered
    /// `done` or [`Answer::Lost`].
    Store {
        path: String,
        key: String,
        size: u64,
        sha256: String,
        mime: String,
    },
    /// Copy an object of the bucket into the container. Answered `done` or [`Answer::Lost`].
    Load {
        key: String,
        path: String,
        size: u64,
        /// Empty [`WORK`] first.
        fresh: bool,
    },
    /// Keep what the tools told of a source. Answered `done`.
    Tell(Text),
    /// Write a record, only if none is at its key, and its index row. Answered `done`, or
    /// [`Answer::Exists`].
    Record { key: String, text: String, row: Row },
    /// Delete the objects under `prefix`: a finished video's pieces. Answered `done`.
    Drop { prefix: String },
}

impl Ask {
    /// Its kind, as the declaration's `machine.effects` lists it.
    pub fn name(&self) -> &'static str {
        match self {
            Ask::ListSources { .. } => "list_sources",
            Ask::Look { .. } => "look",
            Ask::Begin { .. } => "begin",
            Ask::Fetch { .. } => "fetch",
            Ask::Run { .. } => "run",
            Ask::ListWork { .. } => "list_work",
            Ask::Store { .. } => "store",
            Ask::Load { .. } => "load",
            Ask::Tell(_) => "tell",
            Ask::Record { .. } => "record",
            Ask::Drop { .. } => "drop",
        }
    }
}

/// Every effect: the kit's common ones (`checkpoint`, `sleep`, `progress`) and the run's own.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Effect {
    Common(Common),
    Ask(Ask),
}

/// How one command ended.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ran {
    /// Its exit code; none when the host stopped it at the limit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit: Option<i32>,
    /// At most the first 1 MiB.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub stdout: String,
    /// At most the last 16 KiB.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub stderr: String,
}

/// What the host answers. On the wire: `{"answer": "<kind>", …}`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "answer", rename_all = "snake_case")]
pub enum Answer {
    /// A page of sources; `more` says whether others follow.
    Sources {
        #[serde(default)]
        sources: Vec<Entry>,
        more: bool,
    },
    /// One for each source asked.
    Looked { seen: Vec<Seen> },
    /// One for each command begun.
    Ran { results: Vec<Ran> },
    Work {
        #[serde(default)]
        objects: Vec<Kept>,
    },
    /// A record is at the key already.
    Exists,
    /// The container is gone, and its files with it.
    Lost,
}

/// Every outcome: a common reply (`done`, `failed`) or an [`Answer`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Outcome {
    Reply(Reply),
    Answer(Answer),
}
