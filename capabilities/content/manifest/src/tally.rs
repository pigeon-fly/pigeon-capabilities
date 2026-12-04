//! A run's tally: its counters, flag counts, the report's lists and duplicate groups, as each
//! line is recorded; then the report. Ported from the platform's `ingest/engine.rs`
//! (`count_line`, `count_verdict`, `report`).

use std::collections::BTreeMap;

use pigeon_content::Verdict;
use pigeon_content_archive::Flag;
use serde::{Deserialize, Serialize};

use crate::line::{ManifestLine, Strength, strength};
use crate::run::{Counters, LIST_CAP, Report, RunState, TOP_DUPLICATES, rate};

/// Most entries in the duplicate-group table by default.
pub const DUP_CAP: usize = 200_000;

/// What a run has recorded so far this session. Its counters carry on from the checkpoint it
/// resumed; its flags, lists and duplicate groups cover this session only.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Tally {
    pub counters: Counters,
    #[serde(default)]
    pub flags: BTreeMap<Flag, u64>,
    #[serde(default)]
    pub conflicts: Vec<ManifestLine>,
    #[serde(default)]
    pub failures: Vec<ManifestLine>,
    #[serde(default)]
    pub not_opened: Vec<ManifestLine>,
    #[serde(default)]
    pub too_large: Vec<ManifestLine>,
    /// SHA-256 → (times seen, size).
    #[serde(default)]
    pub dups: BTreeMap<String, (u64, u64)>,
    /// Most entries in `dups`.
    pub dup_cap: usize,
    /// The counters' `listed`, `unchanged` and `bytes_read` when this session began, for its
    /// rates.
    #[serde(default)]
    pub base: (u64, u64, u64),
}

impl Default for Tally {
    fn default() -> Self {
        Self::resume(Counters::default(), DUP_CAP)
    }
}

/// What the report says of the run beyond its tally.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ending {
    pub run: String,
    pub state: RunState,
    pub dry_run: bool,
    pub started_ms: i64,
    pub finished_ms: i64,
    #[serde(default)]
    pub continues: Option<String>,
    #[serde(default)]
    pub budget_spent: bool,
    #[serde(default)]
    pub error: Option<String>,
}

impl Tally {
    /// A session resuming from `counters`, keeping at most `dup_cap` duplicate groups.
    pub fn resume(counters: Counters, dup_cap: usize) -> Self {
        let base = (counters.listed, counters.unchanged, counters.bytes_read);
        Self {
            counters,
            flags: BTreeMap::new(),
            conflicts: Vec::new(),
            failures: Vec::new(),
            not_opened: Vec::new(),
            too_large: Vec::new(),
            dups: BTreeMap::new(),
            dup_cap,
            base,
        }
    }

    /// Counts a line: files or members, transform links, flags, lists, and its verdict.
    /// `not_opened`: it is an archive kept but not opened ([`pigeon_content_archive::Fate`]).
    /// `links`: for a listed original in a run that links transforms, whether any were looked
    /// for.
    pub fn record(&mut self, line: &ManifestLine, not_opened: bool, links: bool) {
        if line.member.is_some() {
            self.counters.members += 1;
        } else {
            self.counters.files += 1;
            if links {
                match strength(&line.transform) {
                    Some(Strength::Exact) => self.counters.transform_exact += 1,
                    Some(Strength::Ambiguous) => self.counters.transform_ambiguous += 1,
                    None => self.counters.transform_none += 1,
                }
            }
            if line.flags.contains(&Flag::Transformed) {
                self.counters.transform_skipped += 1;
                self.counters.transform_skipped_bytes += line.size;
            }
        }
        for f in &line.flags {
            *self.flags.entry(*f).or_insert(0) += 1;
        }
        if not_opened {
            self.counters.archives_not_opened += 1;
            push_capped(&mut self.not_opened, line);
        }
        if line.not_opened.is_some() {
            self.counters.containers_kept += 1;
        }
        self.verdict(line);
    }

    /// Counts a line's verdict: its counters, the report's lists and the duplicate groups.
    pub fn verdict(&mut self, line: &ManifestLine) {
        let c = &mut self.counters;
        match line.verdict {
            Verdict::Upload => {
                c.uploaded += 1;
                c.uploaded_bytes += line.size;
            }
            Verdict::WouldUpload => {
                c.would_upload += 1;
                c.would_upload_bytes += line.size;
            }
            Verdict::Duplicate => {
                c.duplicates += 1;
                c.duplicate_bytes += line.size;
            }
            Verdict::Conflict => {
                c.conflicts += 1;
                push_capped(&mut self.conflicts, line);
            }
            Verdict::Failed => {
                c.failed += 1;
                push_capped(&mut self.failures, line);
            }
            Verdict::Unchanged => {
                c.unchanged += 1;
                c.unchanged_bytes += line.size;
            }
            Verdict::Skipped => {
                c.skipped += 1;
                if line.flags.contains(&Flag::TooLarge) {
                    push_capped(&mut self.too_large, line);
                }
            }
            Verdict::NotKept => {
                c.archives_not_kept += 1;
                c.archives_not_kept_bytes += line.size;
            }
        }
        if !line.sha256.is_empty()
            && matches!(
                line.verdict,
                Verdict::Upload | Verdict::WouldUpload | Verdict::Duplicate | Verdict::Conflict
            )
        {
            let n = self.dups.len();
            match self.dups.get_mut(&line.sha256) {
                Some(e) => e.0 += 1,
                None if n < self.dup_cap => {
                    self.dups.insert(line.sha256.clone(), (1, line.size));
                }
                None => {}
            }
        }
    }

    /// The SHA-256 values seen at least twice, most first, at most [`TOP_DUPLICATES`].
    pub fn top_duplicates(&self) -> Vec<(String, u64, u64)> {
        let mut top: Vec<(String, u64, u64)> = self
            .dups
            .iter()
            .filter(|(_, (n, _))| *n >= 2)
            .map(|(sha, (n, size))| (sha.clone(), *n, *size))
            .collect();
        top.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        top.truncate(TOP_DUPLICATES);
        top
    }

    /// The report of the run ending as `end` says. Rates count only objects read this session.
    pub fn report(&self, end: &Ending) -> Report {
        let elapsed = end.finished_ms.saturating_sub(end.started_ms);
        let (listed, unchanged, read) = self.base;
        let c = &self.counters;
        let read_objects = c
            .listed
            .saturating_sub(listed)
            .saturating_sub(c.unchanged.saturating_sub(unchanged));
        Report {
            run: end.run.clone(),
            state: end.state,
            dry_run: end.dry_run,
            counters: c.clone(),
            flags: self.flags.iter().map(|(f, n)| (*f, *n)).collect(),
            conflicts: self.conflicts.clone(),
            failures: self.failures.clone(),
            not_opened: self.not_opened.clone(),
            top_duplicates: self.top_duplicates(),
            started_ms: end.started_ms,
            finished_ms: end.finished_ms,
            files_per_s: rate(read_objects, elapsed),
            bytes_per_s: rate(c.bytes_read.saturating_sub(read), elapsed),
            continues: end.continues.clone(),
            too_large: self.too_large.clone(),
            budget_spent: end.budget_spent,
            timings: None,
            error: if end.state == RunState::Failed {
                end.error.clone()
            } else {
                None
            },
        }
    }
}

fn push_capped(list: &mut Vec<ManifestLine>, line: &ManifestLine) {
    if list.len() < LIST_CAP {
        list.push(line.clone());
    }
}
