//! A run by its source paths: one folder of a run's lines at a time, its sub-folders with
//! what they hold and its files with what was decided. Every line counts, whatever its
//! verdict (unlike the browse tree, which holds only what is stored), so a dry run, a stopped
//! run and its failures can be walked through as the source lays them out.
//!
//! A line's path is its source key; a member's is its zip's key, `!/`, and its path in the
//! zip, so a zip whose members have lines opens as a folder (`photos.zip!/`) beside its own
//! file line.

use std::collections::BTreeMap;

use pigeon_content_archive::Flag;
use pigeon_content_manifest::ManifestLine;
use serde::{Deserialize, Serialize};

use crate::history::verdict_name;

/// What divides a zip's key from a member's path in a [`path`].
pub const IN_ZIP: &str = "!/";
/// Folders and files a view lists at most; the rest are counted in `omitted`.
pub const MAX_VIEW: usize = 1000;

/// The path a line is shown at: its source key, or for a member its zip's key, [`IN_ZIP`] and
/// its path in the zip.
pub fn path(line: &ManifestLine) -> String {
    match &line.member {
        Some(m) => format!("{}{IN_ZIP}{}", line.origin.key, m.path),
        None => line.origin.key.clone(),
    }
}

/// What a folder holds, all the way down.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Folder {
    /// Its last segment, ending in `/` (`photos.zip!/` for a zip's members).
    pub name: String,
    /// The path to view it at: the view's folder and its name.
    pub path: String,
    /// Lines under it.
    pub lines: u64,
    pub bytes: u64,
    /// Lines by verdict name ([`verdict_name`]).
    pub verdicts: BTreeMap<String, u64>,
}

/// One line in the folder viewed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct File {
    pub name: String,
    pub path: String,
    pub size: u64,
    pub verdict: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub sha256: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub flags: Vec<Flag>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// For a zip whose members have lines: the folder they are viewed at.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub members: Option<String>,
}

/// One folder of a run: its sub-folders, then its files, each by name.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunView {
    /// The folder viewed: empty for the top, else ending in `/`.
    pub dir: String,
    pub folders: Vec<Folder>,
    pub files: Vec<File>,
    /// Lines under it, and their bytes.
    pub lines: u64,
    pub bytes: u64,
    /// Folders and files past [`MAX_VIEW`], not listed.
    pub omitted: u64,
}

/// Whether `dir` is a folder a view takes: empty, or ending in `/` with no empty segment.
pub fn valid_dir(dir: &str) -> bool {
    dir.is_empty() || (dir.ends_with('/') && !dir.starts_with('/') && !dir.contains("//"))
}

/// The folder `dir` of a run whose lines are `lines` (later lines of a path replace earlier
/// ones: a resumed object recorded again). Sizes are the lines' own; a member's bytes count in
/// its zip's folder, not the zip's.
pub fn run_view(lines: &[ManifestLine], dir: &str, dry_run: bool) -> RunView {
    let mut latest: BTreeMap<String, &ManifestLine> = BTreeMap::new();
    for l in lines {
        latest.insert(path(l), l);
    }
    let zips: std::collections::BTreeSet<String> = lines
        .iter()
        .filter(|l| l.member.is_some())
        .map(|l| format!("{}{IN_ZIP}", l.origin.key))
        .collect();
    let mut view = RunView {
        dir: dir.to_owned(),
        ..RunView::default()
    };
    let mut folders: BTreeMap<String, Folder> = BTreeMap::new();
    let mut files: Vec<File> = Vec::new();
    for (p, l) in &latest {
        let Some(rest) = p.strip_prefix(dir) else {
            continue;
        };
        if rest.is_empty() {
            continue;
        }
        view.lines += 1;
        view.bytes += l.size;
        let verdict = verdict_name(l.verdict, dry_run).to_owned();
        // The next segment: up to a `/`, a zip's `!/` counted as one.
        match rest.find('/') {
            Some(i) => {
                let name = &rest[..=i];
                let f = folders.entry(name.to_owned()).or_insert_with(|| Folder {
                    name: name.to_owned(),
                    path: format!("{dir}{name}"),
                    ..Folder::default()
                });
                f.lines += 1;
                f.bytes += l.size;
                *f.verdicts.entry(verdict).or_insert(0) += 1;
            }
            None => {
                let opens = format!("{p}{IN_ZIP}");
                files.push(File {
                    name: rest.to_owned(),
                    path: p.clone(),
                    size: l.size,
                    verdict,
                    sha256: l.sha256.clone(),
                    flags: l.flags.clone(),
                    error: l.error.clone(),
                    members: zips.contains(&opens).then_some(opens),
                });
            }
        }
    }
    let mut listed = 0usize;
    for f in folders.into_values() {
        if listed < MAX_VIEW {
            view.folders.push(f);
            listed += 1;
        } else {
            view.omitted += 1;
        }
    }
    for f in files {
        if listed < MAX_VIEW {
            view.files.push(f);
            listed += 1;
        } else {
            view.omitted += 1;
        }
    }
    view
}

#[cfg(test)]
mod tests {
    use super::*;
    use pigeon_content::{Kind, Reason, Verdict};
    use pigeon_content_manifest::{Member, Origin};

    fn line(key: &str, member: Option<&str>, size: u64, verdict: Verdict) -> ManifestLine {
        ManifestLine {
            id: String::new(),
            origin: Origin {
                account: "backblaze:home-a".into(),
                bucket: "example-source-bucket".into(),
                key: key.into(),
                etag: None,
                listed_size: size,
                modified: None,
                mail: None,
            },
            member: member.map(|p| Member {
                parent_sha256: "a".repeat(64),
                path: p.into(),
                raw_name: p.into(),
                index: 0,
                depth: 1,
                chain: vec![0],
            }),
            sha256: String::new(),
            blake3: String::new(),
            size,
            mime: "text/plain".into(),
            kind: Kind::Text,
            norm_name: String::new(),
            simhash: None,
            verdict,
            reason: Reason::New,
            flags: Vec::new(),
            hints: Vec::new(),
            r2_key: None,
            error: None,
            at_ms: 0,
            not_opened: None,
            transform: Vec::new(),
            extracted: None,
        }
    }

    fn lines() -> Vec<ManifestLine> {
        vec![
            line("t/a.txt", None, 12, Verdict::Upload),
            line("t/photos.zip", None, 300, Verdict::Upload),
            line("t/photos.zip", Some("x/1.jpg"), 100, Verdict::Upload),
            line("t/photos.zip", Some("x/2.jpg"), 100, Verdict::Duplicate),
            line("t/photos.zip", Some("3.jpg"), 50, Verdict::Failed),
            line("t/sub/b.txt", None, 3, Verdict::Duplicate),
            line("other.txt", None, 1, Verdict::Skipped),
        ]
    }

    #[test]
    fn the_top_holds_folders_then_files() {
        let v = run_view(&lines(), "", false);
        assert_eq!(v.lines, 7);
        assert_eq!(v.folders.len(), 1);
        assert_eq!(v.folders[0].path, "t/");
        assert_eq!(v.folders[0].lines, 6);
        assert_eq!(v.files.len(), 1);
        assert_eq!(v.files[0].verdict, "skipped");
    }

    #[test]
    fn a_zip_opens_as_a_folder_beside_its_own_line() {
        let v = run_view(&lines(), "t/", false);
        let names: Vec<&str> = v.folders.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["photos.zip!/", "sub/"]);
        let zip = &v.folders[0];
        assert_eq!(zip.lines, 3);
        assert_eq!(zip.bytes, 250);
        assert_eq!(zip.verdicts["stored"], 1);
        assert_eq!(zip.verdicts["failed"], 1);
        let own = v
            .files
            .iter()
            .find(|f| f.name == "photos.zip")
            .expect("the zip");
        assert_eq!(own.members.as_deref(), Some("t/photos.zip!/"));
        assert!(
            v.files
                .iter()
                .find(|f| f.name == "a.txt")
                .expect("a.txt")
                .members
                .is_none()
        );

        let inside = run_view(&lines(), "t/photos.zip!/", true);
        assert_eq!(inside.folders[0].path, "t/photos.zip!/x/");
        assert_eq!(inside.files[0].name, "3.jpg");
        let x = run_view(&lines(), "t/photos.zip!/x/", true);
        let verdicts: Vec<&str> = x.files.iter().map(|f| f.verdict.as_str()).collect();
        assert_eq!(verdicts, ["would_upload", "duplicate"]);
    }

    #[test]
    fn a_line_recorded_again_counts_once_and_a_view_is_bounded() {
        let mut ls = lines();
        ls.push(line("t/a.txt", None, 12, Verdict::Duplicate));
        let v = run_view(&ls, "t/", false);
        let a = v.files.iter().find(|f| f.name == "a.txt").expect("a.txt");
        assert_eq!(a.verdict, "duplicate");
        let many: Vec<ManifestLine> = (0..MAX_VIEW + 5)
            .map(|i| line(&format!("m/{i:05}"), None, 1, Verdict::Upload))
            .collect();
        let v = run_view(&many, "m/", false);
        assert_eq!(v.files.len(), MAX_VIEW);
        assert_eq!(v.omitted, 5);
        assert_eq!(v.lines, (MAX_VIEW + 5) as u64);
        assert!(valid_dir("") && valid_dir("a/b/") && !valid_dir("/a/") && !valid_dir("a"));
    }
}
