//! A folder on this machine as a source, listed in the shape of an S3 listing so the machine's
//! `list` effect answers from it as from a bucket:
//!
//! - **Key:** the path relative to the folder, its parts joined by `/` (on every OS). A name
//!   that is not UTF-8, a symbolic link and anything that is not a file or a folder are left
//!   out, and counted ([`Walked::left_out`]).
//! - **Order:** by the key's bytes, as S3 lists.
//! - **Size:** the file's length.
//! - **ETag:** [`etag`], from the file's modification time and size: `<ns>-<size>`, the
//!   modification time in nanoseconds since 1970 and the size, both in lowercase hex. Not a
//!   digest: the content index takes a file whose time and size are unchanged as unchanged, as
//!   it takes an S3 object whose ETag and size are, so a file rewritten with the same size
//!   within the file system's time resolution is not read again (`--revalidate` reads all).
//! - **Last modified:** the modification time, RFC 3339 in UTC.
//! - **Pages:** [`page`] cuts the sorted listing under a prefix, after a key, `max_keys` at a
//!   time; the continuation token is the page's last key.

use std::cell::RefCell;
use std::io::{Read as _, Seek as _, SeekFrom};
use std::path::{Path, PathBuf};

use pigeon_buckets::Object;
use pigeon_kit::{Env, Problem, Problems};

use super::IMPORT;
use super::ports::Source;

/// The listing ETag of a file modified `mtime_ns` after 1970 and `size` bytes long.
pub fn etag(mtime_ns: u128, size: u64) -> String {
    format!("{mtime_ns:x}-{size:x}")
}

/// A folder's files, as a listing.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Walked {
    /// Sorted by key.
    pub objects: Vec<Object>,
    /// Entries left out: names that are not UTF-8, links, and what is neither file nor folder.
    pub left_out: Vec<String>,
}

/// Every file under `root`, keyed by its path relative to it.
pub fn walk(root: &Path) -> std::io::Result<Walked> {
    let mut out = Walked::default();
    let mut dirs = vec![(root.to_path_buf(), String::new())];
    while let Some((dir, rel)) = dirs.pop() {
        for entry in std::fs::read_dir(&dir)? {
            let entry = entry?;
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                out.left_out
                    .push(format!("{rel}{}", entry.file_name().to_string_lossy()));
                continue;
            };
            let key = format!("{rel}{name}");
            let kind = entry.file_type()?;
            if kind.is_dir() {
                dirs.push((entry.path(), format!("{key}/")));
            } else if kind.is_file() {
                let meta = entry.metadata()?;
                let modified = meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .unwrap_or_default();
                out.objects.push(Object {
                    key,
                    size: meta.len(),
                    etag: etag(modified.as_nanos(), meta.len()),
                    last_modified: pigeon_kit::env::format_time(
                        i64::try_from(modified.as_millis()).unwrap_or(i64::MAX),
                    ),
                });
            } else {
                out.left_out.push(key);
            }
        }
    }
    out.objects.sort_by(|a, b| a.key.cmp(&b.key));
    out.left_out.sort();
    Ok(out)
}

/// One page of `all` (sorted by key): the keys under `prefix`, after `token` when given, else
/// after `after`, at most `max_keys` (1 to 1000). The next token is the page's last key, when
/// more follow.
pub fn page(
    all: &[Object],
    prefix: &str,
    after: Option<&str>,
    token: Option<&str>,
    max_keys: u32,
) -> (Vec<Object>, Option<String>) {
    let from = token.filter(|t| !t.is_empty()).or(after);
    let start = match from {
        Some(k) => all.partition_point(|o| o.key.as_str() <= k),
        None => all.partition_point(|o| o.key.as_str() < prefix),
    };
    let max = max_keys.clamp(1, 1000) as usize;
    let mut under = all[start..]
        .iter()
        .skip_while(|o| o.key.as_str() < prefix)
        .take_while(|o| o.key.starts_with(prefix));
    let objects: Vec<Object> = under.by_ref().take(max).cloned().collect();
    let next = if objects.len() == max && under.next().is_some() {
        objects.last().map(|o| o.key.clone())
    } else {
        None
    };
    (objects, next)
}

/// A key a folder may hold: relative, `/`-separated, with no empty, `.` or `..` part.
pub fn safe_key(key: &str) -> bool {
    !key.is_empty()
        && !key.starts_with('/')
        && key
            .split('/')
            .all(|p| !p.is_empty() && p != "." && p != "..")
        && !key.contains('\\')
        && !key.contains('\0')
}

/// A folder as a source: walked once per process, on the first page.
pub struct Folder {
    pub root: PathBuf,
    walked: RefCell<Option<Vec<Object>>>,
}

impl Folder {
    pub fn new(root: PathBuf) -> Self {
        Folder {
            root,
            walked: RefCell::new(None),
        }
    }

    fn path(&self, key: &str) -> Result<PathBuf, Problems> {
        if !safe_key(key) {
            return Err(Problems::one(Problem::error(
                IMPORT,
                format!("{key} is not a path within the folder"),
            )));
        }
        Ok(key
            .split('/')
            .fold(self.root.clone(), |p, part| p.join(part)))
    }
}

fn io_problem(what: &str, e: &std::io::Error) -> Problems {
    Problems::one(Problem::error(IMPORT, format!("{what}: {e}")))
}

impl Source for Folder {
    async fn list(
        &self,
        _env: &Env,
        prefix: &str,
        after: Option<&str>,
        token: Option<&str>,
        max_keys: u32,
    ) -> Result<(Vec<Object>, Option<String>), Problems> {
        if self.walked.borrow().is_none() {
            let w = walk(&self.root).map_err(|e| io_problem("the folder is not read", &e))?;
            if !w.left_out.is_empty() {
                eprintln!(
                    "{} entries left out (not UTF-8, links, or not files): {}",
                    w.left_out.len(),
                    w.left_out
                        .iter()
                        .take(5)
                        .cloned()
                        .collect::<Vec<_>>()
                        .join(", ")
                );
            }
            *self.walked.borrow_mut() = Some(w.objects);
        }
        let walked = self.walked.borrow();
        let all = walked.as_deref().unwrap_or_default();
        Ok(page(all, prefix, after, token, max_keys))
    }

    async fn read(
        &self,
        _env: &Env,
        key: &str,
        offset: u64,
        length: u64,
    ) -> Result<Option<Vec<u8>>, Problems> {
        let path = self.path(key)?;
        let mut f = std::fs::File::open(&path).map_err(|e| io_problem(key, &e))?;
        let size = f.metadata().map_err(|e| io_problem(key, &e))?.len();
        if offset >= size && offset > 0 {
            return Ok(None);
        }
        f.seek(SeekFrom::Start(offset))
            .map_err(|e| io_problem(key, &e))?;
        let mut out = Vec::new();
        f.take(length)
            .read_to_end(&mut out)
            .map_err(|e| io_problem(key, &e))?;
        Ok(Some(out))
    }

    fn local_path(&self, key: &str) -> Option<PathBuf> {
        self.path(key).ok()
    }
}
