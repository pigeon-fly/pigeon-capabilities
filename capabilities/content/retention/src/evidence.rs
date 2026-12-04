//! The evidence that an archive's stored copy is redundant, and the rules that decide from it.
//! Ported from the platform's `ingest/archive_delete.rs` (docs/plans/data-delete-archives.md).
//!
//! An archive blob is eligible only when one finished, succeeded, live run that did not keep
//! archives recorded it `not_kept` because it extracted it completely (its `extracted`
//! marker): every direct member recorded and held, every held member's blob still indexed,
//! each nested archive proven the same way, and no sighting of the blob outside that run's own
//! `not_kept` lines. Rows carry hashes, counts and decisions only: never a path or a name.

use std::collections::BTreeMap;

use pigeon_content::{Kind, Verdict, blob_key};
use pigeon_content_archive::Flag;
use pigeon_content_manifest::{Checkpoint, ManifestLine, Report, RunState, Status};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Nested archives read for one candidate, at most.
pub const MAX_NESTED: usize = 64;
/// Nesting levels below a candidate, at most.
pub const MAX_DEPTH: usize = 8;
/// Sightings one candidate may have, at most.
pub const MAX_SIGHTINGS: usize = 64;
/// The media type of the only archives a run opens.
pub const ZIP: &str = "application/zip";

fn name<T: Serialize>(v: &T) -> String {
    match serde_json::to_value(v) {
        Ok(serde_json::Value::String(s)) => s,
        _ => String::new(),
    }
}

// ---- the projection a host keeps of each manifest part ----

/// A member's class: 2 held (stored or already held), 1 an archive not kept (proven on its
/// own), 0 anything else. A member zip kept whole is held, whatever its flags: its bytes are
/// stored.
pub fn member_class(l: &ManifestLine) -> u8 {
    const LOST: [Flag; 5] = [
        Flag::Encrypted,
        Flag::CrcMismatch,
        Flag::MemberTooLarge,
        Flag::TooLarge,
        Flag::Transformed,
    ];
    if l.sha256.is_empty() || l.flags.iter().any(|f| LOST.contains(f)) {
        return 0;
    }
    match l.verdict {
        Verdict::Upload | Verdict::Duplicate | Verdict::Unchanged => 2,
        Verdict::NotKept => 1,
        _ => 0,
    }
}

/// An archive's own line, projected.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArchiveRow {
    pub sighting: String,
    pub sha256: String,
    pub depth: u32,
    pub verdict: String,
    pub reason: String,
    pub kind: String,
    /// Comma-separated.
    pub flags: String,
    pub members: Option<u64>,
    pub member_bytes: Option<u64>,
    pub reopened: bool,
    /// Its place in the part: a later part, or a later line of the same part, wins.
    pub line: usize,
}

/// A member's line, projected.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemberRow {
    pub parent_sha256: String,
    pub sighting: String,
    pub sha256: String,
    pub class: u8,
    pub size: u64,
    pub line: usize,
}

/// What one part adds to the evidence projection. The host upserts by `(run, sighting)` and
/// `(run, parent_sha256, sighting)`, the latest part and line winning, and keeps a member row
/// only under an archive row recorded `not_kept` with reason `extracted` and members.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PartRows {
    pub archives: Vec<ArchiveRow>,
    pub members: Vec<MemberRow>,
}

/// The evidence rows of `lines`.
pub fn part_rows(lines: &[ManifestLine]) -> PartRows {
    let mut out = PartRows::default();
    for (n, l) in lines.iter().enumerate() {
        if !l.sha256.is_empty() && (l.kind == Kind::Archive || l.verdict == Verdict::NotKept) {
            out.archives.push(ArchiveRow {
                sighting: l.id.clone(),
                sha256: l.sha256.clone(),
                depth: l.member.as_ref().map_or(0, |m| m.depth),
                verdict: name(&l.verdict),
                reason: name(&l.reason),
                kind: name(&l.kind),
                flags: l.flags.iter().map(name).collect::<Vec<_>>().join(","),
                members: l.extracted.as_ref().map(|x| x.members),
                member_bytes: l.extracted.as_ref().map(|x| x.member_bytes),
                reopened: l.extracted.as_ref().is_some_and(|x| x.reopened),
                line: n,
            });
        }
        if let Some(m) = &l.member {
            out.members.push(MemberRow {
                parent_sha256: m.parent_sha256.clone(),
                sighting: l.id.clone(),
                sha256: l.sha256.clone(),
                class: member_class(l),
                size: l.size,
                line: n,
            });
        }
    }
    out
}

// ---- the rules ----

/// Why a run, or one of its blobs, is refused.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Refusal {
    pub reason: String,
    pub detail: String,
}

fn refuse(reason: &str, detail: impl Into<String>) -> Refusal {
    Refusal {
        reason: reason.into(),
        detail: detail.into(),
    }
}

/// What a run's job said, as far as the rules need it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunJob {
    pub run: String,
    /// The space it ran for (the wire name predates spaces).
    #[serde(rename = "instance")]
    pub space: String,
    pub dry_run: bool,
    pub keep_archives: bool,
}

/// What is read of a run: its control objects and the projection's coverage of its parts.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RunFacts {
    /// The space asking.
    pub space: String,
    pub run: String,
    #[serde(default)]
    pub job: Option<RunJob>,
    #[serde(default)]
    pub status: Option<Status>,
    #[serde(default)]
    pub report: Option<Report>,
    #[serde(default)]
    pub checkpoint: Option<Checkpoint>,
    /// Parts below the checkpoint's `seq` the projection holds, and their unreadable lines.
    #[serde(default)]
    pub projected: u64,
    #[serde(default)]
    pub invalid: u64,
}

/// The run's part of the evidence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunEvidence {
    pub run: String,
    /// Its manifest parts, each projected.
    pub parts: u64,
}

/// The run rule: a live run of this space that does not keep archives, finished `done` with
/// its report, whose every manifest part (per its checkpoint) is projected, no line
/// unreadable.
pub fn judge_run(f: &RunFacts) -> Result<RunEvidence, Refusal> {
    let Some(job) = f
        .job
        .as_ref()
        .filter(|j| j.run == f.run && j.space == f.space)
    else {
        return Err(refuse("run_not_found", "No run of this space has that id."));
    };
    if job.dry_run {
        return Err(refuse("dry_run", "A dry run stores and proves nothing."));
    }
    if job.keep_archives {
        return Err(refuse(
            "keeps_archives",
            "The run kept archives whole, so it proves none redundant.",
        ));
    }
    let Some(status) = f.status.as_ref().filter(|s| s.run == f.run) else {
        return Err(refuse("not_finished", "The run has no status."));
    };
    match status.state {
        RunState::Done => {}
        RunState::Failed | RunState::Stopped => {
            return Err(refuse(
                "not_succeeded",
                "The run did not finish done; continue it to completion first.",
            ));
        }
        _ => return Err(refuse("not_finished", "The run is still running.")),
    }
    let Some(report) = f.report.as_ref().filter(|r| r.run == f.run) else {
        return Err(refuse("not_finished", "The run has no report yet."));
    };
    if report.state != RunState::Done || report.dry_run || report.budget_spent {
        return Err(refuse(
            "not_succeeded",
            "The run's report is not a done run's.",
        ));
    }
    let Some(checkpoint) = f.checkpoint.as_ref() else {
        return Err(refuse("no_checkpoint", "The run has no checkpoint."));
    };
    if checkpoint.inside.is_some() {
        return Err(refuse(
            "not_finished",
            "The run's checkpoint stopped inside an object.",
        ));
    }
    let parts = checkpoint.seq;
    if parts == 0 {
        return Err(refuse("no_manifest", "The run wrote no manifest."));
    }
    if f.projected < parts {
        return Err(refuse(
            "evidence_incomplete",
            format!(
                "{} of {parts} manifest parts are projected; project the rest and review again.",
                f.projected
            ),
        ));
    }
    if f.invalid > 0 {
        return Err(refuse(
            "evidence_incomplete",
            format!("{} manifest lines could not be read.", f.invalid),
        ));
    }
    Ok(RunEvidence {
        run: f.run.clone(),
        parts,
    })
}

/// The index row of a blob.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexedBlob {
    pub size: u64,
    pub mime: String,
    pub kind: String,
    pub r2_key: String,
    #[serde(default)]
    pub blake3: String,
}

/// One projected line of an archive in the run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArchiveLine {
    pub sighting: String,
    pub verdict: String,
    pub reason: String,
    #[serde(default)]
    pub flags: String,
    #[serde(default)]
    pub members: Option<u64>,
    #[serde(default)]
    pub member_bytes: Option<u64>,
    #[serde(default)]
    pub reopened: bool,
}

/// The run's members of one archive: distinct sightings by class, and held members whose blob
/// the index no longer holds.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Members {
    pub total: u64,
    pub bytes: u64,
    pub held: u64,
    pub nested: u64,
    pub bad: u64,
    pub unstored: u64,
}

/// What the run recorded of one archive.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ArchiveFacts {
    pub lines: Vec<ArchiveLine>,
    pub members: Members,
    /// The distinct SHA-256 of its members recorded `not_kept`.
    pub nested: Vec<String>,
}

/// What is read of one candidate blob.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BlobFacts {
    pub sha256: String,
    pub blob: Option<IndexedBlob>,
    /// Its tombstones' states (`open`, `restored`, `purged`).
    pub tombstones: Vec<String>,
    /// It and its nested archives, by SHA-256; nested ones past [`MAX_NESTED`] are not read.
    pub archives: BTreeMap<String, ArchiveFacts>,
    pub nested_unread: bool,
    /// Its sightings in the index, and those the run's `not_kept` or twin lines account for.
    pub sightings: u64,
    pub covered: u64,
    /// Record rows naming it, and transform links from it.
    pub records: u64,
    pub transforms: u64,
}

/// The evidence one blob is deleted on. Its digest is what the person approves.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Evidence {
    pub run: String,
    pub sha256: String,
    pub size: u64,
    pub r2_key: String,
    pub mime: String,
    pub blake3: String,
    pub parts: u64,
    /// The run's sighting ids for the blob, sorted: they cover every indexed sighting.
    pub sightings: Vec<String>,
    pub members: u64,
    pub member_bytes: u64,
    pub reopened: bool,
    /// Its nested archives not kept, each proven the same way, sorted.
    pub nested: Vec<String>,
}

/// The SHA-256 of an evidence's JSON (its fields in declaration order), as the platform
/// computes it, so a plan made there checks here.
pub fn evidence_digest(e: &Evidence) -> String {
    hex::encode(Sha256::digest(
        serde_json::to_string(e).unwrap_or_default().as_bytes(),
    ))
}

fn harmless(flag: &str) -> bool {
    matches!(flag, "" | "unsafe_path" | "symlink")
}

/// A same-bytes copy the run did not extract, with only harmless flags.
fn is_twin(l: &ArchiveLine) -> bool {
    matches!(l.verdict.as_str(), "unchanged" | "duplicate")
        && matches!(l.reason.as_str(), "same_source" | "in_r2" | "seen_in_run")
        && l.flags.split(',').all(harmless)
}

struct Proof {
    members: u64,
    member_bytes: u64,
    reopened: bool,
    nested: Vec<String>,
}

/// Every line of `sha` says `not_kept` or is a twin; one `not_kept` line has an `extracted`
/// marker; the projected members match its count and bytes, none lost, each held one still
/// indexed, each nested one proven the same way.
fn judge_archive(facts: &BlobFacts, sha: &str, depth: usize) -> Result<Proof, Refusal> {
    let Some(a) = facts.archives.get(sha) else {
        return Err(refuse(
            "too_many_nested",
            "Too many nested archives to read.",
        ));
    };
    let lines = &a.lines;
    if lines.is_empty() {
        return Err(refuse(
            "not_extracted_in_run",
            "The run did not record this archive.",
        ));
    }
    if let Some(l) = lines
        .iter()
        .find(|l| l.verdict != "not_kept" && !is_twin(l))
    {
        return Err(refuse(
            "kept_in_run",
            format!(
                "The run kept or did not settle this archive at another location (verdict {}, \
                 reason {}).",
                l.verdict, l.reason
            ),
        ));
    }
    let not_kept = || lines.iter().filter(|l| l.verdict == "not_kept");
    let extracted: Vec<_> = not_kept().filter(|l| l.reason == "extracted").collect();
    let Some(first) = extracted.first() else {
        return Err(refuse(
            "not_extracted_in_run",
            "The run did not extract this archive itself.",
        ));
    };
    if not_kept().any(|l| !matches!(l.reason.as_str(), "extracted" | "seen_in_run")) {
        return Err(refuse("not_extracted_in_run", "An unexpected decision."));
    }
    for l in &extracted {
        if let Some(flag) = l.flags.split(',').find(|f| !harmless(f)) {
            return Err(refuse(
                "archive_flagged",
                format!("The archive was flagged `{flag}`."),
            ));
        }
        if (l.members, l.member_bytes) != (first.members, first.member_bytes) {
            return Err(refuse(
                "conflicting_decisions",
                "The run recorded different extractions.",
            ));
        }
    }
    let (Some(members), Some(member_bytes)) = (first.members, first.member_bytes) else {
        return Err(refuse(
            "no_extraction_marker",
            "The run's line has no `extracted` marker.",
        ));
    };
    if members == 0 {
        return Err(refuse(
            "extraction_incomplete",
            "The archive has no members.",
        ));
    }
    let reopened = extracted.iter().any(|l| l.reopened);
    let m = &a.members;
    if m.total != members {
        return Err(refuse(
            "members_missing",
            format!("{} of {members} member lines are projected.", m.total),
        ));
    }
    if m.bytes != member_bytes {
        return Err(refuse(
            "members_missing",
            "The projected members' sizes do not add up to the marker's member_bytes.",
        ));
    }
    if m.bad > 0 {
        return Err(refuse(
            "member_not_held",
            format!(
                "{} members failed, were skipped, encrypted or otherwise not held.",
                m.bad
            ),
        ));
    }
    if m.unstored > 0 {
        return Err(refuse(
            "member_blob_missing",
            format!("{} held members' blobs are no longer indexed.", m.unstored),
        ));
    }
    if m.held + m.nested != m.total || (m.nested > 0) != !a.nested.is_empty() {
        return Err(refuse("members_missing", "The member counts disagree."));
    }
    if !a.nested.is_empty() && depth >= MAX_DEPTH {
        return Err(refuse("too_deep", "Archives nest too deeply to prove."));
    }
    let mut nested = Vec::new();
    for n in &a.nested {
        if n == sha {
            return Err(refuse("nested_unproven", "An archive contains itself."));
        }
        let deeper = judge_archive(facts, n, depth + 1).map_err(|r| Refusal {
            reason: "nested_unproven".into(),
            detail: format!("A nested archive: {} ({})", r.detail, r.reason),
        })?;
        nested.push(n.clone());
        nested.extend(deeper.nested);
    }
    nested.sort();
    nested.dedup();
    Ok(Proof {
        members,
        member_bytes,
        reopened,
        nested,
    })
}

/// The blob rule: the index holds it as a zip archive at its blob key, no tombstone of it is
/// open or purged, the archive rule holds, the run's `not_kept` or twin lines account for
/// every sighting of it, and no record or transform link names it.
pub fn judge(run: &RunEvidence, f: &BlobFacts) -> Result<Evidence, Refusal> {
    if f.tombstones.iter().any(|s| s == "open") {
        return Err(refuse(
            "already_deleted",
            "It is deleted; restore it or purge it.",
        ));
    }
    if f.tombstones.iter().any(|s| s == "purged") {
        return Err(refuse("already_purged", "It was purged."));
    }
    let Some(blob) = &f.blob else {
        return Err(refuse(
            "not_stored",
            "The index holds no stored blob with it.",
        ));
    };
    if blob.kind != "archive" || blob.mime != ZIP {
        return Err(refuse("not_archive", "It is not a zip archive."));
    }
    if blob_key(&f.sha256).ok().as_deref() != Some(blob.r2_key.as_str()) {
        return Err(refuse(
            "not_archive",
            "It is not at its content-addressed key.",
        ));
    }
    if f.nested_unread {
        return Err(refuse(
            "too_many_nested",
            "Too many nested archives to read.",
        ));
    }
    let proof = judge_archive(f, &f.sha256, 0)?;
    let mut sightings: Vec<String> = f.archives[&f.sha256]
        .lines
        .iter()
        .map(|l| l.sighting.clone())
        .collect();
    sightings.sort();
    sightings.dedup();
    if sightings.len() > MAX_SIGHTINGS || f.sightings as usize > MAX_SIGHTINGS {
        return Err(refuse("too_many_sightings", "It has too many sightings."));
    }
    if f.covered < f.sightings {
        return Err(refuse(
            "referenced_elsewhere",
            format!(
                "{} other sightings (another source location, or a member of another archive) \
                 keep it.",
                f.sightings - f.covered
            ),
        ));
    }
    if f.records > 0 {
        return Err(refuse(
            "referenced_by_record",
            "A record of the space names it.",
        ));
    }
    if f.transforms > 0 {
        return Err(refuse(
            "transform_linked",
            "It is the original of a transform output.",
        ));
    }
    Ok(Evidence {
        run: run.run.clone(),
        sha256: f.sha256.clone(),
        size: blob.size,
        r2_key: blob.r2_key.clone(),
        mime: blob.mime.clone(),
        blake3: blob.blake3.clone(),
        parts: run.parts,
        sightings,
        members: proof.members,
        member_bytes: proof.member_bytes,
        reopened: proof.reopened,
        nested: proof.nested,
    })
}
