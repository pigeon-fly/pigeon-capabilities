//! The provider's answers: a create-only completion, and whether an object at the key is this
//! upload's own. Ported from the platform's `ingest/immutable_multipart.rs`.

use serde::{Deserialize, Serialize};

use crate::write::Write;

/// The completion's condition, evaluated atomically at commit: only a completion publishes.
pub const CREATE_ONLY: (&str, &str) = ("if-none-match", "*");

/// The completion's headers besides those signing adds.
pub fn completion_headers() -> Vec<(String, String)> {
    vec![
        (CREATE_ONLY.0.into(), CREATE_ONLY.1.into()),
        ("content-type".into(), "application/xml".into()),
    ]
}

/// The answer to a create-only `CompleteMultipartUpload`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "completion", rename_all = "snake_case")]
pub enum Completion {
    /// A 2xx with no `<Error>` body. Publication is still confirmed only by the metadata.
    Completed,
    /// 404 `NoSuchUpload`: this upload can never publish.
    NoSuchUpload,
    /// 412 `PreconditionFailed`: the key exists, and the upload was aborted.
    PreconditionFailed,
    /// Any other answer, with the provider's error `<Code>` (empty when none).
    Failed { status: u16, code: String },
}

impl Completion {
    /// The answer with HTTP `status` and `body`. S3 may answer an error inside a 200, so an
    /// `<Error>` body counts whatever the status.
    pub fn of(status: u16, body: &str) -> Self {
        let code = error_code(body);
        if !body.contains("<Error>") && (200..300).contains(&status) {
            return Self::Completed;
        }
        match (status, code.as_str()) {
            (404, "NoSuchUpload") => Self::NoSuchUpload,
            (412, "PreconditionFailed") => Self::PreconditionFailed,
            _ => Self::Failed { status, code },
        }
    }

    /// The upload can no longer publish (and so may be closed).
    pub fn definitive(&self) -> bool {
        matches!(self, Self::NoSuchUpload | Self::PreconditionFailed)
    }

    /// The provider refused the request itself (a 4xx other than the definitive ones, 409 and
    /// 429): retrying it cannot help until the cause is fixed.
    pub fn refused(&self) -> bool {
        matches!(self, Self::Failed { status, .. }
            if (400..500).contains(status) && !matches!(status, 409 | 429))
    }

    /// `"<status> <Code>"`: only the status and the bounded code, never an id or message.
    pub fn detail(&self) -> String {
        match self {
            Self::Completed => "2xx".into(),
            Self::NoSuchUpload => "404 NoSuchUpload".into(),
            Self::PreconditionFailed => "412 PreconditionFailed".into(),
            Self::Failed { status, code } if code.is_empty() => status.to_string(),
            Self::Failed { status, code } => format!("{status} {code}"),
        }
    }
}

/// The first `<Code>` of an S3 error body: ASCII letters and digits only, at most 64.
pub fn error_code(body: &str) -> String {
    let Some((_, rest)) = body.split_once("<Code>") else {
        return String::new();
    };
    let code = rest.split_once("</Code>").map_or("", |(code, _)| code);
    if code.len() > 64 || !code.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return String::new();
    }
    code.to_string()
}

/// What the object at a write's key is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reconciliation {
    /// This write's own: its size, digest and write id.
    Ours,
    /// Something is there this write cannot prove is its own.
    AlreadyPresent,
    /// Nothing is there.
    Unresolved,
}

/// What the key's metadata observed (`size`, `sha256`, `write-id`) proves: an existing object
/// is ours only if it carries this upload's write id.
pub fn reconcile(
    expected: &Write,
    observed: Option<(u64, Option<&str>, Option<&str>)>,
) -> Reconciliation {
    match observed {
        Some((size, Some(digest), Some(id)))
            if size == expected.size && digest == expected.sha256 && id == expected.write_id =>
        {
            Reconciliation::Ours
        }
        Some(_) => Reconciliation::AlreadyPresent,
        None => Reconciliation::Unresolved,
    }
}
