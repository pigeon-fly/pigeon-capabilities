//! The browse tree: accounts, buckets (or mailboxes), folders, archives and files, from live
//! manifest lines that prove bytes are stored. Ported from the platform's `ingest/browse.rs`
//! (`project`, `project_lines`) as typed rows; the host's storage writes them.
//!
//! Source identity and names come from the manifest; digest equality affects unique
//! statistics only. An archive member's ancestors are its original key and chain prefix, so
//! two occurrences of one nested zip never share a subtree.

use std::collections::BTreeMap;

use pigeon_content::{Kind, Verdict};
use pigeon_content_manifest::{ManifestLine, line_id};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::index::proves_stored;

/// The root's id.
pub const ROOT: &str = "";
/// Upper limits keep one unusual object from expanding the work without bound: a line past
/// them is left out and counted.
pub const MAX_FOLDER_DEPTH: usize = 32;
pub const MAX_ARCHIVE_DEPTH: usize = 32;
pub const MAX_FIELD_BYTES: usize = 16_384;
/// Size bands' lower bounds: an entry's band is the last it reaches.
pub const BANDS: &[u64] = &[0, 1, 1_024, 1 << 20, 1 << 26, 1 << 30, 1 << 34, 1 << 37];

fn identity(label: &str, parts: &[&str]) -> String {
    let mut hash = Sha256::new();
    for part in std::iter::once(&label).chain(parts.iter()) {
        hash.update((part.len() as u64).to_be_bytes());
        hash.update(part.as_bytes());
    }
    hex::encode(hash.finalize())
}

/// An account's node id.
pub fn account_id(account: &str) -> String {
    identity("account", &[account])
}

/// A bucket's (or mailbox's) node id.
pub fn bucket_id(account: &str, bucket: &str) -> String {
    identity("bucket", &[account, bucket])
}

/// A folder's node id, from its key prefix (ending in `/`).
pub fn folder_id(account: &str, bucket: &str, prefix: &str) -> String {
    identity("folder", &[account, bucket, prefix])
}

/// The node id of the occurrence whose line id is `line_id`.
pub fn occurrence(line_id: &str) -> String {
    identity("occurrence", &[line_id])
}

/// What a node is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NodeKind {
    Account,
    Bucket,
    Mailbox,
    Folder,
    Archive,
    Message,
    File,
}

/// A `browse_nodes` row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Node {
    pub id: String,
    pub parent: String,
    pub name: String,
    pub kind: NodeKind,
    pub account: String,
    pub bucket: String,
    pub key: Option<String>,
    pub member_path: Option<String>,
    /// The chain as JSON text, such as `[3,1]`.
    pub member_chain: Option<String>,
    /// A placeholder for an archive whose own line has not been seen: a real row replaces it.
    pub synthetic: bool,
}

/// A `browse_entries` row: a leaf with bytes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub id: String,
    pub sighting_id: String,
    pub sha256: String,
    pub size: u64,
    pub mime: String,
    pub kind: Kind,
    /// Its index in [`BANDS`].
    pub band: usize,
    /// Every ancestor's id, the root first, and its own last: the scopes it counts in.
    pub scopes: Vec<String>,
}

/// One line's nodes and its entry (none for an archive opened and not kept).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Projected {
    pub nodes: Vec<Node>,
    pub entry: Option<Entry>,
}

fn node(id: &str, parent: &str, name: &str, kind: NodeKind, account: &str, bucket: &str) -> Node {
    Node {
        id: id.into(),
        parent: parent.into(),
        name: name.into(),
        kind,
        account: account.into(),
        bucket: bucket.into(),
        key: None,
        member_path: None,
        member_chain: None,
        synthetic: false,
    }
}

fn chain_text(chain: &[u64]) -> String {
    serde_json::to_string(chain).unwrap_or_default()
}

/// One line's place in the tree, or none when it is past a limit or its id is not the one its
/// origin and chain make.
pub fn project(line: &ManifestLine) -> Option<Projected> {
    let origin = &line.origin;
    let member = line.member.as_ref();
    let chain = member.map_or(&[][..], |m| &m.chain);
    let (key, account, bucket) = (&origin.key, &origin.account, &origin.bucket);
    if [key, account, bucket]
        .iter()
        .any(|s| s.len() > MAX_FIELD_BYTES)
        || chain.len() > MAX_ARCHIVE_DEPTH
        || member.is_some_and(|m| {
            chain.is_empty() || chain.len() != m.depth as usize || m.path.len() > MAX_FIELD_BYTES
        })
        || line.id != line_id(origin, chain)
    {
        return None;
    }
    let mail = origin.mail.as_ref();
    let account_scope = account_id(account);
    let bucket_scope = bucket_id(account, bucket);
    let mut scopes = vec![ROOT.to_owned(), account_scope.clone(), bucket_scope.clone()];
    let mut nodes = vec![
        node(
            &account_scope,
            ROOT,
            account,
            NodeKind::Account,
            account,
            "",
        ),
        node(
            &bucket_scope,
            &account_scope,
            mail.map_or(bucket.as_str(), |m| m.mailbox.as_str()),
            if mail.is_some() {
                NodeKind::Mailbox
            } else {
                NodeKind::Bucket
            },
            account,
            bucket,
        ),
    ];
    let mut parent = bucket_scope;
    let mut name = key.as_str();
    let mut prefix_len = 0;
    while let Some((segment, rest)) = mail.is_none().then(|| name.split_once('/')).flatten() {
        if nodes.len() >= MAX_FOLDER_DEPTH + 2 {
            return None;
        }
        prefix_len += segment.len() + 1;
        let prefix = &key[..prefix_len];
        let folder = folder_id(account, bucket, prefix);
        let mut row = node(&folder, &parent, segment, NodeKind::Folder, account, bucket);
        row.key = Some(prefix.into());
        nodes.push(row);
        scopes.push(folder.clone());
        parent = folder;
        name = rest;
    }
    for prefix in 0..chain.len() {
        let archive = occurrence(&line_id(origin, &chain[..prefix]));
        let mut placeholder = node(
            &archive,
            &parent,
            if prefix == 0 { name } else { "" },
            if mail.is_some() && prefix == 0 {
                NodeKind::Message
            } else {
                NodeKind::Archive
            },
            account,
            bucket,
        );
        placeholder.key = Some(key.clone());
        if prefix != 0 {
            placeholder.member_chain = Some(chain_text(&chain[..prefix]));
        }
        placeholder.synthetic = true;
        nodes.push(placeholder);
        scopes.push(archive.clone());
        parent = archive;
    }
    let id = occurrence(&line.id);
    let kind = if mail.is_some() && member.is_none() {
        NodeKind::Message
    } else if line.kind == Kind::Archive {
        NodeKind::Archive
    } else {
        NodeKind::File
    };
    let mut leaf = node(
        &id,
        &parent,
        member.map_or(name, |m| m.path.as_str()),
        kind,
        account,
        bucket,
    );
    leaf.key = Some(key.clone());
    if let Some(m) = member {
        leaf.member_path = Some(m.path.clone());
        leaf.member_chain = Some(chain_text(&m.chain));
    }
    nodes.push(leaf);
    scopes.push(id.clone());
    let entry = if line.verdict == Verdict::NotKept {
        None
    } else {
        i64::try_from(line.size).ok()?;
        let band = BANDS.iter().rposition(|&minimum| line.size >= minimum)?;
        Some(Entry {
            id,
            sighting_id: line.id.clone(),
            sha256: line.sha256.clone(),
            size: line.size,
            mime: line.mime.clone(),
            kind: line.kind,
            band,
            scopes,
        })
    };
    Some(Projected { nodes, entry })
}

/// What a part, or a slice of one, adds to the tree.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Projection {
    /// Distinct by id; a real node wins over a placeholder.
    pub nodes: Vec<Node>,
    pub entries: Vec<Entry>,
    /// Lines left out for a limit or a wrong id.
    pub omitted: usize,
}

/// The tree rows of `lines`: only those proving bytes are stored, and archives opened and not
/// kept. A dry run's lines add nothing. Ids make a retry, or a replay interleaved with the
/// live stream, safe; the host upserts a node only to replace a placeholder.
pub fn project_lines(lines: &[ManifestLine], dry_run: bool) -> Projection {
    let mut nodes: BTreeMap<String, Node> = BTreeMap::new();
    let mut out = Projection::default();
    if dry_run {
        return out;
    }
    for line in lines.iter().filter(|line| {
        proves_stored(line) || line.verdict == Verdict::NotKept && line.kind == Kind::Archive
    }) {
        let Some(p) = project(line) else {
            out.omitted += 1;
            continue;
        };
        for row in p.nodes {
            match nodes.get(&row.id) {
                Some(old) if !(old.synthetic && !row.synthetic) => {}
                _ => {
                    nodes.insert(row.id.clone(), row);
                }
            }
        }
        out.entries.extend(p.entry);
    }
    out.nodes = nodes.into_values().collect();
    out
}
