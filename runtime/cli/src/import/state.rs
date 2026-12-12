//! What a local import keeps on this machine, never in the space's repository (whose `.pigeon/`
//! is committed) and never a secret:
//!
//! ```text
//! <state>/imports/<space>/index.jsonl          the content index, one sighting a line
//! <state>/imports/<space>/runs/<run>/run.json  the run's record (status, counters, error)
//! <state>/imports/<space>/runs/<run>/job.json  its job, as approved here
//! <state>/imports/<space>/runs/<run>/snapshot.json    the machine's snapshot
//! <state>/imports/<space>/runs/<run>/checkpoint.json  the last checkpoint recorded
//! <state>/imports/<space>/runs/<run>/stop      present: stop after the object in hand
//! <state>/imports/<space>/runs/<run>/stage/    large objects of a bucket, while put
//! ```
//!
//! `<state>` is [`state_dir`]: `--state-dir` or `PIGEON_STATE_DIR`; else the OS's per-user data
//! folder, `~/Library/Application Support/pigeon` on macOS, `%LOCALAPPDATA%\pigeon` on Windows,
//! `$XDG_DATA_HOME/pigeon` or `~/.local/share/pigeon` elsewhere. Files are replaced whole (a
//! temporary file renamed over), so a kill leaves the old or the new, never half.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::io::{BufRead as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use pigeon_content::Known;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::ports::{Answer, Clock, Http, Index};

/// Where the state lives, from what is set: `given` (`--state-dir`, `PIGEON_STATE_DIR`), else
/// the OS's per-user data folder by `var` (`HOME`, `XDG_DATA_HOME`, `LOCALAPPDATA`).
pub fn state_dir(given: Option<PathBuf>, var: &dyn Fn(&str) -> Option<String>) -> Option<PathBuf> {
    if let Some(g) = given {
        return Some(g);
    }
    if cfg!(target_os = "macos") {
        return var("HOME").map(|h| Path::new(&h).join("Library/Application Support/pigeon"));
    }
    if cfg!(windows) {
        return var("LOCALAPPDATA").map(|h| Path::new(&h).join("pigeon"));
    }
    if let Some(x) = var("XDG_DATA_HOME").filter(|x| x.starts_with('/')) {
        return Some(Path::new(&x).join("pigeon"));
    }
    var("HOME").map(|h| Path::new(&h).join(".local/share/pigeon"))
}

/// The folder of a space's imports under `state`.
pub fn space_dir(state: &Path, space: &str) -> PathBuf {
    state.join("imports").join(space)
}

/// Writes `bytes` to `path` whole: a temporary file beside it, renamed over it.
pub fn write_whole(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let tmp = path.with_extension("tmp");
    let w = || -> std::io::Result<()> {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        std::fs::rename(&tmp, path)
    };
    w().map_err(|e| format!("{}: {e}", path.display()))
}

/// A run's record, as `pigeon hydrate status` lists it. Never a secret.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RunRecord {
    pub run: String,
    pub space: String,
    /// `running` (or cut off: resumed with `--resume`), `stopped`, `done` or `failed`.
    pub status: String,
    /// The source as a person reads it: a folder's path, or `s3://<bucket>/<prefix>`.
    pub from: String,
    /// The bucket written.
    pub dest: String,
    #[serde(default)]
    pub dry_run: bool,
    /// A folder's listing prefix (a bucket's is in its job).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub prefix: String,
    pub created_ms: i64,
    pub updated_ms: i64,
    /// The version of `buckets.hydrate` that last stepped it.
    #[serde(default)]
    pub version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub continues: Option<String>,
    /// Continued as this run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub continued_by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub counters: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// One run's folder.
#[derive(Clone, Debug)]
pub struct RunDir {
    pub dir: PathBuf,
}

impl RunDir {
    /// The folder of `run` of `space` under `state`.
    pub fn of(state: &Path, space: &str, run: &str) -> RunDir {
        RunDir {
            dir: space_dir(state, space).join("runs").join(run),
        }
    }

    /// Makes the folder; refused when it is there already.
    pub fn create(&self) -> Result<(), String> {
        if self.dir.exists() {
            return Err(format!("{} is there already", self.dir.display()));
        }
        std::fs::create_dir_all(&self.dir).map_err(|e| format!("{}: {e}", self.dir.display()))
    }

    pub fn exists(&self) -> bool {
        self.dir.join("run.json").exists()
    }

    fn read(&self, name: &str) -> Result<Option<String>, String> {
        match std::fs::read_to_string(self.dir.join(name)) {
            Ok(t) => Ok(Some(t)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("{}: {e}", self.dir.join(name).display())),
        }
    }

    pub fn record(&self) -> Result<RunRecord, String> {
        let text = self
            .read("run.json")?
            .ok_or_else(|| format!("no run is kept at {}", self.dir.display()))?;
        serde_json::from_str(&text).map_err(|e| format!("run.json does not read: {e}"))
    }

    pub fn put_record(&self, r: &RunRecord) -> Result<(), String> {
        let text = serde_json::to_vec_pretty(r).map_err(|e| e.to_string())?;
        write_whole(&self.dir.join("run.json"), &text)
    }

    pub fn put_job(&self, job: &pigeon_buckets_hydrate::JobSpec) -> Result<(), String> {
        let text = serde_json::to_vec_pretty(job).map_err(|e| e.to_string())?;
        write_whole(&self.dir.join("job.json"), &text)
    }

    pub fn snapshot(&self) -> Result<Option<String>, String> {
        self.read("snapshot.json")
    }

    pub fn put_snapshot(&self, text: &str) -> Result<(), String> {
        write_whole(&self.dir.join("snapshot.json"), text.as_bytes())
    }

    pub fn checkpoint(&self) -> Result<Option<pigeon_content_manifest::Checkpoint>, String> {
        self.read("checkpoint.json")?
            .map(|t| {
                serde_json::from_str(&t).map_err(|e| format!("checkpoint.json does not read: {e}"))
            })
            .transpose()
    }

    pub fn put_checkpoint(&self, value: &Value) -> Result<(), String> {
        let text = serde_json::to_vec_pretty(value).map_err(|e| e.to_string())?;
        write_whole(&self.dir.join("checkpoint.json"), &text)
    }

    /// Asks the run to stop after the object in hand.
    pub fn ask_stop(&self) -> Result<(), String> {
        write_whole(&self.dir.join("stop"), b"stop\n")
    }

    pub fn stop_asked(&self) -> bool {
        self.dir.join("stop").exists()
    }

    /// Clears a stop asked before, for a run resumed.
    pub fn clear_stop(&self) -> Result<(), String> {
        match std::fs::remove_file(self.dir.join("stop")) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
            _ => Ok(()),
        }
    }

    /// Where a large object of `key` is staged: by the key's digest, so a key never names a file.
    pub fn stage_path(&self, key: &str) -> Result<PathBuf, String> {
        let dir = self.dir.join("stage");
        std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        Ok(dir.join(&super::sha256_hex(key.as_bytes())[..32]))
    }
}

/// Every run kept for a space, by run id.
pub fn runs(state: &Path, space: &str) -> Result<Vec<RunRecord>, String> {
    let dir = space_dir(state, space).join("runs");
    let entries = match std::fs::read_dir(&dir) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(format!("{}: {e}", dir.display())),
    };
    let mut out = Vec::new();
    for e in entries.flatten() {
        let d = RunDir { dir: e.path() };
        if d.exists() {
            out.push(d.record()?);
        }
    }
    out.sort_by(|a, b| a.created_ms.cmp(&b.created_ms).then(a.run.cmp(&b.run)));
    Ok(out)
}

/// One line of the index file.
#[derive(Serialize, Deserialize)]
struct Sighting {
    account: String,
    bucket: String,
    key: String,
    known: Known,
}

type Key3 = (String, String, String);

/// The content index as JSON lines: read whole when opened, a line appended for each sighting
/// (the last line of a key wins).
pub struct IndexFile {
    path: PathBuf,
    map: RefCell<BTreeMap<Key3, Known>>,
}

impl IndexFile {
    pub fn open(path: PathBuf) -> Result<IndexFile, String> {
        let mut map = BTreeMap::new();
        match std::fs::File::open(&path) {
            Ok(f) => {
                for (n, line) in std::io::BufReader::new(f).lines().enumerate() {
                    let line = line.map_err(|e| format!("{}: {e}", path.display()))?;
                    if line.trim().is_empty() {
                        continue;
                    }
                    let s: Sighting = serde_json::from_str(&line).map_err(|e| {
                        format!("{} line {} does not read: {e}", path.display(), n + 1)
                    })?;
                    map.insert((s.account, s.bucket, s.key), s.known);
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("{}: {e}", path.display())),
        }
        Ok(IndexFile {
            path,
            map: RefCell::new(map),
        })
    }
}

impl Index for IndexFile {
    fn lookup(
        &self,
        account: &str,
        bucket: &str,
        keys: &[String],
    ) -> Result<BTreeMap<String, Known>, String> {
        let map = self.map.borrow();
        Ok(keys
            .iter()
            .filter_map(|k| {
                map.get(&(account.to_owned(), bucket.to_owned(), k.clone()))
                    .map(|v| (k.clone(), v.clone()))
            })
            .collect())
    }

    fn index(&self, account: &str, bucket: &str, key: &str, known: &Known) -> Result<(), String> {
        let line = serde_json::to_string(&Sighting {
            account: account.to_owned(),
            bucket: bucket.to_owned(),
            key: key.to_owned(),
            known: known.clone(),
        })
        .map_err(|e| e.to_string())?;
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
            .map_err(|e| format!("{}: {e}", self.path.display()))?;
        writeln!(f, "{line}").map_err(|e| format!("{}: {e}", self.path.display()))?;
        self.map.borrow_mut().insert(
            (account.to_owned(), bucket.to_owned(), key.to_owned()),
            known.clone(),
        );
        Ok(())
    }
}

/// HTTP over reqwest.
pub struct Web {
    client: reqwest::Client,
}

impl Web {
    pub fn new() -> Result<Self, String> {
        let client = reqwest::Client::builder()
            .user_agent("pigeon-runtime-cli")
            .build()
            .map_err(|e| format!("http client: {e}"))?;
        Ok(Web { client })
    }
}

impl Http for Web {
    async fn send(
        &self,
        req: &pigeon_buckets_s3::Request,
        body: Vec<u8>,
    ) -> Result<Answer, String> {
        let method = reqwest::Method::from_bytes(req.method.as_bytes())
            .map_err(|_| format!("not a method: {}", req.method))?;
        let mut b = self.client.request(method, &req.url);
        for (k, v) in &req.headers {
            // reqwest sets the host from the URL, as it was signed.
            if k != "host" {
                b = b.header(k, v);
            }
        }
        let r = b
            .body(body)
            .send()
            .await
            .map_err(|e| e.without_url().to_string())?;
        let status = r.status().as_u16();
        let headers = r
            .headers()
            .iter()
            .map(|(k, v)| {
                (
                    k.as_str().to_ascii_lowercase(),
                    v.to_str().unwrap_or_default().to_owned(),
                )
            })
            .collect();
        let body = r
            .bytes()
            .await
            .map_err(|e| format!("reading the answer: {}", e.without_url()))?
            .to_vec();
        Ok(Answer {
            status,
            headers,
            body,
        })
    }
}

/// The system's clock and randomness.
pub struct SystemClock;

impl Clock for SystemClock {
    fn now_ms(&self) -> i64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
            .unwrap_or_default()
    }

    fn env(&self) -> pigeon_kit::Env {
        let mut seed = [0u8; 32];
        // Without the OS's randomness the effects' keys are still unique by step.
        let _ = getrandom::getrandom(&mut seed);
        pigeon_kit::Env::new(self.now_ms(), seed)
    }

    fn sleep(&self, ms: u64) {
        std::thread::sleep(std::time::Duration::from_millis(ms));
    }
}

/// The environment variable that marks the process the supervisor started ([`supervise`]).
pub const SUPERVISED: &str = "PIGEON_IMPORT_SUPERVISED";

/// Sets `flag` once `r` ends (or fails): the supervisor's end of the pipe was closed, as when
/// Ctrl-C ended it.
pub fn watch_eof(
    mut r: impl std::io::Read + Send + 'static,
    flag: Arc<AtomicBool>,
) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let mut buf = [0u8; 64];
        loop {
            match r.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            }
        }
        flag.store(true, Ordering::SeqCst);
        eprintln!("stopping after the object in hand: `pigeon hydrate --resume` continues it");
    })
}

/// Ctrl-C without a signal handler (the runtime forbids `unsafe`, and no signal crate is a
/// dependency): this process starts itself again in a process group of its own, which the
/// terminal's Ctrl-C does not reach, holding the write end of its stdin, and waits for it.
/// Ctrl-C (or a `kill`) ends this process; the pipe closes; the run sees its stdin end
/// ([`watch_eof`]), stops after the object in hand, writes its stop and exits, saying so on
/// the terminal. Answers the run's exit code; none in the run itself, or where the OS has no
/// process groups (there Ctrl-C ends the run where it is, and `--resume` takes it up from its
/// last snapshot).
pub fn supervise() -> Result<Option<i32>, String> {
    if std::env::var_os(SUPERVISED).is_some() {
        return Ok(None);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt as _;
        let exe = std::env::current_exe().map_err(|e| format!("this program's path: {e}"))?;
        let mut child = std::process::Command::new(exe)
            .args(std::env::args_os().skip(1))
            .env(SUPERVISED, "1")
            .stdin(std::process::Stdio::piped())
            .process_group(0)
            .spawn()
            .map_err(|e| format!("the run's process: {e}"))?;
        let held = child.stdin.take();
        let status = child
            .wait()
            .map_err(|e| format!("the run's process: {e}"))?;
        drop(held);
        Ok(Some(status.code().unwrap_or(1)))
    }
    #[cfg(not(unix))]
    {
        Ok(None)
    }
}
