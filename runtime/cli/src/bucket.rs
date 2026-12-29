//! `pigeon bucket` (plan.md Q): reads of the space's bound buckets under a read grant
//! (`buckets.read`), through the console with the proposer key. Nothing here writes a bucket.
//!
//! - `grant [--bucket NAME|--role R]... [--prefix P]... [--bytes] [--minutes N] [--reason R]`:
//!   a read grant for this proposer key proposed as `buckets.read.grant`, for the approver's
//!   passkey. It reads nothing until it is approved.
//! - `ls B [PREFIX] [--all] [--flat]`, `head B KEY`, `zip B KEY`, `read B KEY --offset O
//!   --length N [--out F]`: one read each, checked by the console against the deny list, the
//!   key's grants and the grant's day limits.
//! - `get B KEY --out F`: the whole object, read a range at a time into a new file and checked
//!   by its SHA-256 where that is known (a content blob, a lighter copy).
//! - `head`, `read` and `get` of a dehydrated original give its lighter copy, and say so on
//!   stderr; `read` and `get` with `--original` refuse it instead.
//! - `grants`, `revoke GRANT`: the read grants kept, and one ended at once (any proposer key
//!   of the space may: it only narrows).
//! - `diff A B [PREFIX]`: both listings paged through here and compared by key, size and
//!   ETag; `zips B [PREFIX]`: each `.zip` listed and its directory read, tallied by what
//!   hydrate would do with it.

use std::collections::BTreeMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use anyhow::{Result, anyhow, bail};
use base64::Engine as _;
use clap::Subcommand;
use pigeon_buckets_read::{
    Action, Census, DEFAULT_MINUTES, Limits, MAX_MINUTES, NAME, Named, RANGE_MAX, Role, Terms,
};
use pigeon_kit::Env;
use pigeon_kit::address::Address;
use pigeon_kit::change::Subject;
use pigeon_runtime_transport::buckets::{
    BYTES_PATH, BytesAnswer, BytesAsk, GRANTS_PATH, HEAD_PATH, HeadAnswer, KeyAsk, LIST_PATH,
    Lighter, ListAnswer, ListAsk, ObjectView, REVOKE_PATH, RevokeAsk, ZIP_PATH,
};
use pigeon_runtime_transport::console::{
    FEATURE_BUCKET_READ, FEATURE_LIGHTER, PROPOSE_KEY_ENV, WRITE_PATH, WriteSubmission,
};
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest as _, Sha256};

use crate::http::Console;
use crate::{
    confirm_proposal, console_at, load, now_ms, os_seed, settings, waits_for, worker_with,
    write_proposed_text,
};

#[derive(Subcommand, Clone, Debug)]
pub enum BucketCommand {
    /// Propose a read grant for this proposer key, for the approver's passkey.
    Grant {
        /// A bucket it reads, by name (repeat for more).
        #[arg(long = "bucket")]
        buckets: Vec<String>,
        /// Buckets it reads by role: imported, content or site (repeat for more; imported
        /// when neither this nor --bucket is given).
        #[arg(long = "role")]
        roles: Vec<String>,
        /// Only keys under this prefix (repeat for more; every key when none).
        #[arg(long = "prefix")]
        prefixes: Vec<String>,
        /// Objects' bytes too, at most 1 MiB a read.
        #[arg(long)]
        bytes: bool,
        /// How long it stands from its approval (at most 10080: 7 days).
        #[arg(long, default_value_t = DEFAULT_MINUTES)]
        minutes: u64,
        /// The grant's id (default: read-<random>).
        #[arg(long)]
        id: Option<String>,
        /// The proposer key's id it is for (default: this key's, from PIGEON_PROPOSE_KEY).
        #[arg(long)]
        key: Option<String>,
        #[arg(long, default_value = "")]
        reason: String,
        #[arg(long)]
        yes: bool,
        #[arg(long)]
        origin: Option<String>,
    },
    /// List bucket <BUCKET> under PREFIX: one page, or every page with --all.
    Ls {
        bucket: String,
        #[arg(default_value = "")]
        prefix: String,
        /// Every page, not just the first.
        #[arg(long)]
        all: bool,
        /// Every key, not rolled up into folders at `/`.
        #[arg(long)]
        flat: bool,
        #[arg(long)]
        origin: Option<String>,
    },
    /// Object <KEY>'s size, ETag, upload time and type.
    Head {
        bucket: String,
        key: String,
        #[arg(long)]
        origin: Option<String>,
    },
    /// Zip <KEY>'s directory, counted, and what hydrate would do with it.
    Zip {
        bucket: String,
        key: String,
        /// The whole census as JSON.
        #[arg(long)]
        json: bool,
        #[arg(long)]
        origin: Option<String>,
    },
    /// LENGTH bytes of <KEY> from OFFSET (at most 1 MiB), to stdout or --out.
    Read {
        bucket: String,
        key: String,
        #[arg(long, default_value_t = 0)]
        offset: u64,
        #[arg(long)]
        length: u64,
        #[arg(long)]
        out: Option<PathBuf>,
        /// Never a dehydrated original's lighter copy.
        #[arg(long)]
        original: bool,
        #[arg(long)]
        origin: Option<String>,
    },
    /// The whole of <KEY> into a new file; a dehydrated original's lighter copy in its place.
    Get {
        bucket: String,
        key: String,
        /// The file it makes (refused when there is one).
        #[arg(long)]
        out: PathBuf,
        /// Never a dehydrated original's lighter copy.
        #[arg(long)]
        original: bool,
        #[arg(long)]
        origin: Option<String>,
    },
    /// The read grants kept, each with its state and what it read today.
    Grants {
        #[arg(long)]
        origin: Option<String>,
    },
    /// End read grant <GRANT> at once.
    Revoke {
        grant: String,
        #[arg(long)]
        origin: Option<String>,
    },
    /// Compare buckets A and B under PREFIX by key, size and ETag (listed here).
    Diff {
        a: String,
        b: String,
        #[arg(default_value = "")]
        prefix: String,
        /// List each key that differs, not just the counts.
        #[arg(long)]
        keys: bool,
        #[arg(long)]
        origin: Option<String>,
    },
    /// Read the directory of each .zip in bucket <BUCKET> under PREFIX, and tally them by what
    /// hydrate would do.
    Zips {
        bucket: String,
        #[arg(default_value = "")]
        prefix: String,
        /// At most this many zips (each a zip directory of the day's limit).
        #[arg(long, default_value_t = 500)]
        max: u64,
        #[arg(long)]
        origin: Option<String>,
    },
}

impl BucketCommand {
    fn origin(&self) -> Option<&str> {
        match self {
            BucketCommand::Grant { origin, .. }
            | BucketCommand::Ls { origin, .. }
            | BucketCommand::Head { origin, .. }
            | BucketCommand::Zip { origin, .. }
            | BucketCommand::Read { origin, .. }
            | BucketCommand::Get { origin, .. }
            | BucketCommand::Grants { origin, .. }
            | BucketCommand::Revoke { origin, .. }
            | BucketCommand::Diff { origin, .. }
            | BucketCommand::Zips { origin, .. } => origin.as_deref(),
        }
    }
}

/// The console's refusal, in words: its problem code too, when it gave one.
fn refused(status: u16, answer: &Value) -> Result<()> {
    if (200..300).contains(&status) {
        return Ok(());
    }
    let code = answer["code"]
        .as_str()
        .map(|c| format!(" [{c}]"))
        .unwrap_or_default();
    bail!(
        "the console refused it (HTTP {status}){code}: {}",
        answer["error"].as_str().unwrap_or("no reason given")
    )
}

pub(crate) async fn ask<B: Serialize>(c: &Console, path: &str, body: &B) -> Result<Value> {
    let (status, answer) = c.post_any(path, body).await?;
    refused(status, &answer)?;
    Ok(answer)
}

/// The id of the proposer key `key`, as the console names it: its hash's first 12 digits.
pub fn key_id(key: &str) -> String {
    pigeon_web_console::host::hash(key.trim())[..12].to_owned()
}

/// The grant's terms from `grant`'s flags.
#[allow(clippy::too_many_arguments)]
pub fn terms_of(
    space: &str,
    id: &str,
    key: &str,
    buckets: &[String],
    roles: &[String],
    prefixes: &[String],
    bytes: bool,
    minutes: u64,
) -> Result<Terms> {
    let mut named: Vec<Named> = Vec::new();
    for r in roles {
        let role = match r.as_str() {
            "imported" => Role::Imported,
            "content" => Role::Content,
            "site" => Role::Site,
            other => bail!("{other} is not a role: imported, content or site"),
        };
        named.push(Named::Role(role));
    }
    named.extend(buckets.iter().map(|b| Named::Name(b.clone())));
    if named.is_empty() {
        named.push(Named::Role(Role::Imported));
    }
    let mut actions = vec![Action::List, Action::Head, Action::Zip];
    if bytes {
        actions.push(Action::Bytes);
    }
    let t = Terms {
        space: space.to_owned(),
        grant: id.to_owned(),
        key: key.to_owned(),
        buckets: named,
        prefixes: prefixes.to_vec(),
        actions,
        minutes,
        limits: Limits::default(),
    };
    let p = t.check();
    if !p.is_empty() {
        bail!("the grant does not hold: {p}");
    }
    Ok(t)
}

/// One object's line, as `ls` prints it.
pub fn object_line(o: &ObjectView) -> String {
    format!(
        "{:>14}  {}  {}{}",
        o.size,
        o.etag,
        o.key,
        if o.dehydrated { "  [dehydrated]" } else { "" }
    )
}

/// What is said when a lighter copy is given in an original's place.
pub fn lighter_text(l: &Lighter) -> String {
    format!(
        "{} is dehydrated: its {} bytes are in Backblaze B2. This is its lighter copy: {} bytes, {}",
        l.of, l.original_size, l.size, l.mime
    )
}

/// The SHA-256 the object is to have: its lighter copy's, or the one a content blob's key names.
fn expected(key: &str, lighter: Option<&Lighter>) -> Option<String> {
    match lighter {
        Some(l) => Some(l.sha256.clone()),
        None => pigeon_content::blob_sha256(key).ok().map(|s| s.to_string()),
    }
}

/// Reads the whole object into the new file `out`, by way of `<out>.part`.
async fn get(c: &Console, bucket: &str, key: &str, out: &Path, lighter: bool) -> Result<()> {
    if out.exists() {
        bail!("{} is already there", out.display());
    }
    let head: HeadAnswer = serde_json::from_value(
        ask(
            c,
            HEAD_PATH,
            &KeyAsk {
                bucket: bucket.to_owned(),
                key: key.to_owned(),
                lighter,
            },
        )
        .await?,
    )?;
    let Some(o) = head.object else {
        bail!("no object at {key}");
    };
    if let Some(l) = &head.lighter {
        eprintln!("{}", lighter_text(l));
    }
    let day = Limits::default().bytes;
    if o.size > day {
        bail!(
            "it is {} bytes, and a grant reads at most {day} a day",
            o.size
        );
    }
    let mut name = out.as_os_str().to_owned();
    name.push(".part");
    let part = PathBuf::from(name);
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&part)
        .map_err(|e| anyhow!("{}: {e}", part.display()))?;
    let done = fetch(c, bucket, key, &o, lighter, &mut file).await;
    drop(file);
    let sha = match done {
        Ok(sha) => sha,
        Err(e) => {
            std::fs::remove_file(&part)?;
            return Err(e);
        }
    };
    let known = expected(key, head.lighter.as_ref());
    if known.as_ref().is_some_and(|k| *k != sha) {
        std::fs::remove_file(&part)?;
        bail!("the bytes read are not the object's: their SHA-256 is {sha}");
    }
    std::fs::rename(&part, out)?;
    eprintln!(
        "{} bytes written to {}{}",
        o.size,
        out.display(),
        if known.is_some() {
            ", checked by SHA-256"
        } else {
            ""
        }
    );
    Ok(())
}

/// Reads `o` a range at a time into `file`; the SHA-256 of what was read.
async fn fetch(
    c: &Console,
    bucket: &str,
    key: &str,
    o: &ObjectView,
    lighter: bool,
    file: &mut std::fs::File,
) -> Result<String> {
    let mut hash = Sha256::new();
    let mut offset = 0;
    while offset < o.size {
        let length = RANGE_MAX.min(o.size - offset);
        let a: BytesAnswer = serde_json::from_value(
            ask(
                c,
                BYTES_PATH,
                &BytesAsk {
                    bucket: bucket.to_owned(),
                    key: key.to_owned(),
                    offset,
                    length,
                    lighter,
                },
            )
            .await?,
        )?;
        let bytes = decoded(&a.base64)?;
        if a.key != o.key || a.size != o.size || bytes.len() as u64 != length {
            bail!("{key} changed while it was read: ask again");
        }
        hash.update(&bytes);
        file.write_all(&bytes)?;
        offset += length;
    }
    file.sync_all()?;
    Ok(hex::encode(hash.finalize()))
}

fn decoded(base64: &str) -> Result<Vec<u8>> {
    base64::engine::general_purpose::STANDARD
        .decode(base64)
        .map_err(|e| anyhow!("the bytes do not read: {e}"))
}

/// Every page of `bucket` under `prefix`, flat.
pub(crate) async fn every_key(c: &Console, bucket: &str, prefix: &str) -> Result<Vec<ObjectView>> {
    let mut out = Vec::new();
    let mut cursor = None;
    loop {
        let a: ListAnswer = serde_json::from_value(
            ask(
                c,
                LIST_PATH,
                &ListAsk {
                    bucket: bucket.to_owned(),
                    prefix: prefix.to_owned(),
                    delimiter: None,
                    cursor: cursor.take(),
                    limit: None,
                },
            )
            .await?,
        )?;
        out.extend(a.objects);
        match a.cursor {
            Some(next) => cursor = Some(next),
            None => break,
        }
    }
    Ok(out)
}

/// How two listings compare: the same (key, size and ETag), differing, or in one alone.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Diff {
    pub same: u64,
    pub differ: Vec<String>,
    pub only_a: Vec<String>,
    pub only_b: Vec<String>,
}

/// `a` and `b` compared by key (each listing in any order).
pub fn diff(a: &[ObjectView], b: &[ObjectView]) -> Diff {
    let bs: BTreeMap<&str, &ObjectView> = b.iter().map(|o| (o.key.as_str(), o)).collect();
    let mut d = Diff::default();
    let mut seen = std::collections::BTreeSet::new();
    for o in a {
        seen.insert(o.key.as_str());
        match bs.get(o.key.as_str()) {
            Some(p) if p.size == o.size && p.etag == o.etag => d.same += 1,
            Some(_) => d.differ.push(o.key.clone()),
            None => d.only_a.push(o.key.clone()),
        }
    }
    d.only_b = b
        .iter()
        .filter(|o| !seen.contains(o.key.as_str()))
        .map(|o| o.key.clone())
        .collect();
    d
}

/// What `diff` prints.
pub fn diff_text(a: &str, b: &str, d: &Diff, keys: bool) -> String {
    let mut out = format!(
        "{} the same, {} differ (size or ETag), {} only in {a}, {} only in {b}\n",
        d.same,
        d.differ.len(),
        d.only_a.len(),
        d.only_b.len()
    );
    if keys {
        for (what, list) in [
            ("differs", &d.differ),
            ("only in A", &d.only_a),
            ("only in B", &d.only_b),
        ] {
            for k in list {
                out.push_str(&format!("  {what}: {k}\n"));
            }
        }
    }
    out
}

/// What `zip` prints of a census.
pub fn census_text(c: &Census) -> String {
    let mut out = format!(
        "{}: {} bytes, {} entries ({} files, {} folders); hydrate: {} ({} read, {} skipped)\n",
        c.key,
        c.size,
        c.entries,
        c.files,
        c.dirs,
        c.hydrate.word(),
        c.hydrate.read,
        c.hydrate.skipped
    );
    let notes: Vec<String> = [
        (c.zip64, "ZIP64".to_owned()),
        (c.split, "split".to_owned()),
        (c.encrypted > 0, format!("{} encrypted", c.encrypted)),
        (c.symlinks > 0, format!("{} symlinks", c.symlinks)),
        (c.nested_zips > 0, format!("{} zips inside", c.nested_zips)),
    ]
    .into_iter()
    .filter_map(|(on, s)| on.then_some(s))
    .collect();
    if !notes.is_empty() {
        out.push_str(&format!("  {}\n", notes.join(", ")));
    }
    out.push_str(&format!(
        "  {} bytes inflated from {} compressed; the largest member {} bytes\n",
        c.inflated, c.compressed, c.largest
    ));
    if let Some(p) = &c.problem {
        out.push_str(&format!("  problem: {p}\n"));
    }
    out
}

/// Each zip's hydrate verdict counted, by word, and their bytes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tally {
    pub by_word: BTreeMap<String, (u64, u64)>,
    pub refused: Vec<(String, String)>,
}

impl Tally {
    pub fn add(&mut self, c: &Census) {
        let e = self.by_word.entry(c.hydrate.word()).or_default();
        e.0 += 1;
        e.1 += c.size;
    }

    pub fn text(&self) -> String {
        let mut out = String::new();
        for (w, (n, bytes)) in &self.by_word {
            out.push_str(&format!("{n:>8} {w} ({bytes} bytes)\n"));
        }
        for (k, why) in &self.refused {
            out.push_str(&format!("  not read: {k}: {why}\n"));
        }
        out
    }
}

/// Runs `pigeon bucket <cmd>` for the repository at `root`.
pub async fn run(root: &Path, cmd: BucketCommand) -> Result<()> {
    let r = load(root)?;
    if !settings(&r).runs_executor() {
        bail!(
            "{} names no console: a bucket is read through a space's console",
            pigeon_spaces::host::PATH
        );
    }
    let c = console_at(&r, cmd.origin())?;
    let live = worker_with(&c, FEATURE_BUCKET_READ, "reads under a read grant").await?;
    // An earlier Worker refuses an ask that names it.
    let lighter = live.has(FEATURE_LIGHTER);
    match cmd {
        BucketCommand::Grant {
            buckets,
            roles,
            prefixes,
            bytes,
            minutes,
            id,
            key,
            reason,
            yes,
            ..
        } => {
            if minutes > MAX_MINUTES {
                bail!("a read grant stands at most {MAX_MINUTES} minutes (7 days)");
            }
            let key = match key {
                Some(k) => k,
                None => match std::env::var(PROPOSE_KEY_ENV)
                    .ok()
                    .filter(|k| !k.trim().is_empty())
                {
                    Some(k) => key_id(&k),
                    None => bail!(
                        "no proposer key to name: set {PROPOSE_KEY_ENV}, or pass --key with \
                         the key's id"
                    ),
                },
            };
            let space = r.space.record.id.clone();
            let id = match id {
                Some(id) => id,
                None => {
                    let env = Env::new(now_ms(), os_seed().map_err(|e| anyhow!(e))?);
                    format!(
                        "read-{}",
                        hex::encode(env.bytes::<4>("pigeon.cli.read-grant"))
                    )
                }
            };
            let t = terms_of(
                &space, &id, &key, &buckets, &roles, &prefixes, bytes, minutes,
            )?;
            for l in t.lines() {
                println!("  {l}");
            }
            confirm_proposal(yes, &format!("propose read grant {id} for its approval?"))?;
            let subject = Subject::typed(Address::new(&space, NAME, "grant"), &t)
                .map_err(|p| anyhow!("{p}"))?;
            let reason = if reason.trim().is_empty() {
                "read the space's buckets".to_owned()
            } else {
                reason
            };
            let answer = ask(
                &c,
                WRITE_PATH,
                &WriteSubmission {
                    subject,
                    reason,
                    also: Vec::new(),
                },
            )
            .await?;
            print!("{}", write_proposed_text(&answer, &waits_for(&r, &c)));
        }
        BucketCommand::Ls {
            bucket,
            prefix,
            all,
            flat,
            ..
        } => {
            let mut cursor = None;
            loop {
                let a: ListAnswer = serde_json::from_value(
                    ask(
                        &c,
                        LIST_PATH,
                        &ListAsk {
                            bucket: bucket.clone(),
                            prefix: prefix.clone(),
                            delimiter: (!flat).then(|| "/".to_owned()),
                            cursor: cursor.take(),
                            limit: None,
                        },
                    )
                    .await?,
                )?;
                for p in &a.prefixes {
                    println!("{:>14}  {:32}  {p}", "PRE", "");
                }
                for o in &a.objects {
                    println!("{}", object_line(o));
                }
                if a.hidden > 0 {
                    eprintln!("({} keys no grant reads left out)", a.hidden);
                }
                match a.cursor {
                    Some(next) if all => cursor = Some(next),
                    Some(next) => {
                        eprintln!("(more: pass --all; next page after {next})");
                        break;
                    }
                    None => break,
                }
            }
        }
        BucketCommand::Head { bucket, key, .. } => {
            let a = ask(
                &c,
                HEAD_PATH,
                &KeyAsk {
                    bucket,
                    key: key.clone(),
                    lighter,
                },
            )
            .await?;
            if let Ok(Some(l)) = serde_json::from_value::<Option<Lighter>>(a["lighter"].clone()) {
                eprintln!("{}", lighter_text(&l));
            }
            match serde_json::from_value::<Option<ObjectView>>(a["object"].clone())? {
                Some(o) => println!(
                    "{}\n  {} bytes, ETag {}, uploaded {} ms{}",
                    o.key,
                    o.size,
                    o.etag,
                    o.uploaded_ms,
                    o.content_type.map(|t| format!(", {t}")).unwrap_or_default()
                ),
                None => bail!("no object at {key}"),
            }
        }
        BucketCommand::Zip {
            bucket, key, json, ..
        } => {
            let a = ask(
                &c,
                ZIP_PATH,
                &KeyAsk {
                    bucket,
                    key,
                    lighter: false,
                },
            )
            .await?;
            if json {
                println!("{}", serde_json::to_string_pretty(&a)?);
            } else {
                print!("{}", census_text(&serde_json::from_value(a)?));
            }
        }
        BucketCommand::Read {
            bucket,
            key,
            offset,
            length,
            out,
            original,
            ..
        } => {
            if length == 0 || length > RANGE_MAX {
                bail!("a read is 1 to {RANGE_MAX} bytes");
            }
            let a = ask(
                &c,
                BYTES_PATH,
                &BytesAsk {
                    bucket,
                    key,
                    offset,
                    length,
                    lighter: lighter && !original,
                },
            )
            .await?;
            if let Ok(Some(l)) = serde_json::from_value::<Option<Lighter>>(a["lighter"].clone()) {
                eprintln!("{}", lighter_text(&l));
            }
            let bytes = decoded(a["base64"].as_str().unwrap_or(""))?;
            match out {
                Some(p) => {
                    std::fs::write(&p, &bytes)?;
                    eprintln!(
                        "{} bytes of {} written to {}",
                        bytes.len(),
                        a["size"],
                        p.display()
                    );
                }
                None => {
                    std::io::stdout().write_all(&bytes)?;
                }
            }
        }
        BucketCommand::Get {
            bucket,
            key,
            out,
            original,
            ..
        } => get(&c, &bucket, &key, &out, lighter && !original).await?,
        BucketCommand::Grants { .. } => {
            let a: Value = c.get(GRANTS_PATH).await?;
            let grants = a["grants"].as_array().cloned().unwrap_or_default();
            if grants.is_empty() {
                println!("no read grants");
            }
            for g in &grants {
                let t = &g["grant"]["terms"];
                println!(
                    "{} for key {}: {}",
                    t["grant"].as_str().unwrap_or("?"),
                    t["key"].as_str().unwrap_or("?"),
                    g["state"].as_str().unwrap_or("?")
                );
                if let Ok(t) = serde_json::from_value::<Terms>(t.clone()) {
                    for l in t.lines() {
                        println!("  {l}");
                    }
                }
                if let Ok(u) =
                    serde_json::from_value::<pigeon_buckets_read::Usage>(g["today"].clone())
                {
                    println!("  today: {}", u.counts.words());
                }
            }
        }
        BucketCommand::Revoke { grant, .. } => {
            let a = ask(&c, REVOKE_PATH, &RevokeAsk { grant }).await?;
            println!(
                "read grant {}: {}",
                a["grant"].as_str().unwrap_or("?"),
                if a["revoked"] == true {
                    "revoked"
                } else {
                    "already ended"
                }
            );
        }
        BucketCommand::Diff {
            a, b, prefix, keys, ..
        } => {
            let (la, lb) = (
                every_key(&c, &a, &prefix).await?,
                every_key(&c, &b, &prefix).await?,
            );
            print!("{}", diff_text(&a, &b, &diff(&la, &lb), keys));
        }
        BucketCommand::Zips {
            bucket,
            prefix,
            max,
            ..
        } => {
            let zips: Vec<ObjectView> = every_key(&c, &bucket, &prefix)
                .await?
                .into_iter()
                .filter(|o| o.key.to_ascii_lowercase().ends_with(".zip"))
                .collect();
            let mut tally = Tally::default();
            for o in zips.iter().take(usize::try_from(max).unwrap_or(usize::MAX)) {
                let (status, a) = c
                    .post_any(
                        ZIP_PATH,
                        &KeyAsk {
                            bucket: bucket.clone(),
                            key: o.key.clone(),
                            lighter: false,
                        },
                    )
                    .await?;
                if status == 429 {
                    refused(status, &a)?;
                }
                match serde_json::from_value::<Census>(a.clone()) {
                    Ok(census) if (200..300).contains(&status) => tally.add(&census),
                    _ => tally.refused.push((
                        o.key.clone(),
                        a["error"].as_str().unwrap_or("no reason given").to_owned(),
                    )),
                }
            }
            println!(
                "{} zips under {bucket}/{prefix}{}",
                zips.len(),
                if zips.len() as u64 > max {
                    format!(", the first {max} read")
                } else {
                    String::new()
                }
            );
            print!("{}", tally.text());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn o(key: &str, size: u64, etag: &str) -> ObjectView {
        ObjectView {
            key: key.into(),
            size,
            etag: etag.into(),
            ..ObjectView::default()
        }
    }

    #[test]
    fn two_listings_compare_by_key_size_and_etag() {
        let a = [o("a", 1, "x"), o("b", 2, "y"), o("c", 3, "z")];
        let b = [o("c", 3, "z"), o("b", 2, "other"), o("d", 4, "w")];
        let d = diff(&a, &b);
        assert_eq!(d.same, 1);
        assert_eq!(d.differ, vec!["b"]);
        assert_eq!(d.only_a, vec!["a"]);
        assert_eq!(d.only_b, vec!["d"]);
        let t = diff_text("one", "two", &d, true);
        assert!(t.starts_with("1 the same, 1 differ (size or ETag), 1 only in one, 1 only in two"));
        assert!(t.contains("  only in B: d"));
    }

    #[test]
    fn a_lighter_copy_is_said_to_be_one_and_checked_as_itself() {
        let sha = "a".repeat(64);
        let key = pigeon_content::blob_key(&sha).unwrap();
        let l = Lighter {
            of: key.clone(),
            original_size: 900,
            sha256: "b".repeat(64),
            size: 90,
            mime: "video/mp4".into(),
            ..Lighter::default()
        };
        let t = lighter_text(&l);
        assert!(
            t.starts_with(&key) && t.contains("lighter copy: 90 bytes"),
            "{t}"
        );
        assert_eq!(expected(&key, Some(&l)), Some(l.sha256.clone()));
        assert_eq!(expected(&key, None), Some(sha));
        assert_eq!(expected("2019/a.jpg", None), None);
    }

    #[test]
    fn a_grant_s_flags_make_its_terms() {
        let t = terms_of("home-a", "read-1", "a2f2545dfc56", &[], &[], &[], false, 60).unwrap();
        assert_eq!(t.buckets, vec![Named::Role(Role::Imported)]);
        assert!(!t.allows(Action::Bytes));
        let t = terms_of(
            "home-a",
            "read-1",
            "a2f2545dfc56",
            &["photos-a".into()],
            &["content".into()],
            &["2019/".into()],
            true,
            60,
        )
        .unwrap();
        assert!(t.allows(Action::Bytes));
        assert_eq!(t.buckets.len(), 2);
        assert!(
            terms_of(
                "home-a",
                "read-1",
                "k",
                &[],
                &["nope".into()],
                &[],
                false,
                60
            )
            .is_err()
        );
        assert!(
            terms_of(
                "home-a",
                "read-1",
                "k",
                &[],
                &[],
                &["_pigeon/".into()],
                false,
                60
            )
            .is_err()
        );
        assert_eq!(key_id("pk_example").len(), 12);
    }

    #[test]
    fn zips_tally_by_hydrate_s_word() {
        let mut t = Tally::default();
        let mut c = Census {
            size: 10,
            ..Census::default()
        };
        c.hydrate.opened = true;
        t.add(&c);
        t.add(&c);
        let mut big = Census {
            size: 100,
            ..Census::default()
        };
        big.hydrate.flags = vec![pigeon_content_archive::Flag::Encrypted];
        t.add(&big);
        t.refused.push(("x.zip".into(), "not a zip".into()));
        let text = t.text();
        assert!(text.contains("       2 opened (20 bytes)"), "{text}");
        assert!(text.contains("encrypted (100 bytes)"), "{text}");
        assert!(text.contains("not read: x.zip: not a zip"), "{text}");
        assert!(census_text(&c).contains("hydrate: opened"));
    }
}
