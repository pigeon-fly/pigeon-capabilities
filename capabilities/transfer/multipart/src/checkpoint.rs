//! A multipart upload's checkpoint: the parts verified so far, as a chain of SHA-256 states,
//! and the parts pinned ahead of it. Saved before every provider request, so a retried or
//! delayed request can only send the same bytes for a part, and a resumed upload goes on from
//! the verified prefix. Ported from the platform's `ingest/immutable_multipart.rs`.

use std::collections::BTreeMap;

use pigeon_kit::{Problem, Problems};
use pigeon_transfer::{ChainDigest, PART_BYTES, sha256_hex};
use serde::{Deserialize, Serialize};

use crate::codes;
use crate::write::Write;

/// Most parts pinned ahead of the verified prefix, so the checkpoint stays small.
pub const AHEAD: u32 = 16;
/// Parts of one upload a sender may have in flight at once.
pub const PARALLEL: u32 = 4;
/// The header that carries a part's prefix state ([`ChainDigest::state_hex`]).
pub const PREFIX_HEADER: &str = "x-ingest-prefix";

/// What to do with a part's bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PartAction {
    /// Send it to the provider.
    Upload,
    /// Already sent with these bytes: answer as before.
    Replay,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
struct Verified {
    sha256: String,
    etag: String,
}

/// A part pinned or uploaded ahead of the verified prefix: its bytes' digest, the state its
/// sender says comes before it, and the state after it (none for the last part).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Ahead {
    sha256: String,
    prefix: ChainDigest,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    after: Option<ChainDigest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    etag: Option<String>,
}

/// What part `number`'s bytes prove, worked out once ([`Checkpoint::prove`]): its digest and,
/// when known, the state before it and after it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Proof {
    number: u32,
    sha256: String,
    chain: Option<(ChainDigest, Option<ChainDigest>)>,
}

impl Proof {
    pub fn number(&self) -> u32 {
        self.number
    }
    pub fn sha256(&self) -> &str {
        &self.sha256
    }
}

/// The checkpoint.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Checkpoint {
    pub write: Write,
    /// The SHA-256 state after `parts`, the verified prefix.
    digest: ChainDigest,
    parts: Vec<Verified>,
    /// A pin of the next part from an older sender (one part at a time).
    pending: Option<String>,
    /// Keyed by part number, written as strings (JSON keys).
    #[serde(
        default,
        skip_serializing_if = "BTreeMap::is_empty",
        with = "ahead_keys"
    )]
    ahead: BTreeMap<u32, Ahead>,
}

mod ahead_keys {
    use std::collections::BTreeMap;

    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    use super::Ahead;

    pub fn serialize<S: Serializer>(
        ahead: &BTreeMap<u32, Ahead>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        ahead
            .iter()
            .map(|(n, part)| (n.to_string(), part))
            .collect::<BTreeMap<String, &Ahead>>()
            .serialize(serializer)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<BTreeMap<u32, Ahead>, D::Error> {
        BTreeMap::<String, Ahead>::deserialize(deserializer)?
            .into_iter()
            .map(|(n, part)| {
                n.parse::<u32>()
                    .map(|n| (n, part))
                    .map_err(serde::de::Error::custom)
            })
            .collect()
    }
}

fn valid_etag(etag: &str) -> bool {
    etag.len() == 32 && etag.bytes().all(|c| c.is_ascii_hexdigit())
}

impl Checkpoint {
    pub fn new(write: Write) -> Self {
        Self {
            write,
            digest: ChainDigest::default(),
            parts: Vec::new(),
            pending: None,
            ahead: BTreeMap::new(),
        }
    }

    /// The parts verified, in order.
    pub fn verified(&self) -> u32 {
        u32::try_from(self.parts.len()).unwrap_or(u32::MAX)
    }

    /// Whether every part is verified and nothing waits ahead: ready to complete.
    pub fn complete(&self) -> bool {
        self.pending.is_none() && self.ahead.is_empty() && self.verified() == self.write.parts()
    }

    /// The part numbers a sender may send now, at most `parallel` of them counting those
    /// pinned and not yet confirmed: the next ones after the verified prefix, within
    /// [`AHEAD`]. A resumed upload starts here.
    pub fn next_parts(&self, parallel: u32) -> Vec<u32> {
        let in_flight = self.ahead.values().filter(|a| a.etag.is_none()).count();
        let room = (parallel.max(1) as usize).saturating_sub(in_flight);
        let first = self.verified() + 1;
        let last = self.write.parts().min(self.verified() + AHEAD);
        (first..=last)
            .filter(|n| !self.ahead.contains_key(n))
            .take(room)
            .collect()
    }

    /// The prefix state a sender sends with part `number` when it is the next in order
    /// (`None` otherwise: the sender computes it from the bytes before it).
    pub fn prefix_for(&self, number: u32) -> Option<String> {
        (number == self.verified() + 1).then(|| self.digest.state_hex())
    }

    /// What part `number` with `bytes` proves, from `prefix` (the state its sender says comes
    /// before it) or, for the next part in order, the verified state. The last part must
    /// finish the object's SHA-256. None when the bytes cannot be that part of this object.
    pub fn prove(&self, number: u32, bytes: &[u8], prefix: Option<ChainDigest>) -> Option<Proof> {
        if self.write.part_bytes(number)? != bytes.len() as u64 {
            return None;
        }
        let index = number as usize - 1;
        let sha256 = sha256_hex(bytes);
        let prefix = match prefix {
            Some(p) => Some(p),
            None if index == self.parts.len() => Some(self.digest.clone()),
            None => None,
        };
        let chain = match prefix {
            Some(prefix) => {
                if prefix.bytes() != u64::from(number - 1) * PART_BYTES {
                    return None;
                }
                let after = if self.write.part_bytes(number + 1).is_some() {
                    let mut after = prefix.clone();
                    after.update(bytes)?;
                    Some(after)
                } else {
                    if prefix.clone().finish(bytes).as_deref() != Some(self.write.sha256.as_str()) {
                        return None;
                    }
                    None
                };
                Some((prefix, after))
            }
            None => None,
        };
        Some(Proof {
            number,
            sha256,
            chain,
        })
    }

    /// Pins a proof before the provider request (saved first), so a delayed or retried request
    /// can only upload the same bytes for a part number. None when it contradicts a pin, does
    /// not follow the verified prefix, or is too far ahead.
    pub fn pin_proof(&mut self, proof: &Proof) -> Option<PartAction> {
        let number = proof.number;
        let index = number as usize - 1;
        if let Some(part) = self.parts.get(index) {
            return (part.sha256 == proof.sha256).then_some(PartAction::Replay);
        }
        if let Some(a) = self.ahead.get(&number) {
            if a.sha256 != proof.sha256 || proof.chain.as_ref().is_some_and(|(p, _)| *p != a.prefix)
            {
                return None;
            }
            return Some(if a.etag.is_some() {
                PartAction::Replay
            } else {
                PartAction::Upload
            });
        }
        if index == self.parts.len()
            && let Some(pinned) = &self.pending
        {
            if *pinned != proof.sha256 {
                return None;
            }
            self.pending = None;
        }
        let (prefix, after) = proof.chain.clone()?;
        if (index == self.parts.len() && prefix != self.digest)
            || number as usize > self.parts.len() + AHEAD as usize
        {
            return None;
        }
        self.ahead.insert(
            number,
            Ahead {
                sha256: proof.sha256.clone(),
                prefix,
                after,
                etag: None,
            },
        );
        Some(PartAction::Upload)
    }

    /// Records the provider's receipt (ETag) for a pinned part, then advances the verified
    /// prefix over every uploaded part whose stated prefix is the verified state before it.
    pub fn confirm_proof(&mut self, proof: &Proof, etag: &str) -> Option<()> {
        let etag = etag.trim_matches('"');
        if !valid_etag(etag) {
            return None;
        }
        if self.pin_proof(proof)? == PartAction::Replay
            && (proof.number as usize) <= self.parts.len()
        {
            return Some(());
        }
        self.ahead.get_mut(&proof.number)?.etag = Some(etag.to_string());
        loop {
            let next_number = u32::try_from(self.parts.len()).ok()? + 1;
            let ready = self
                .ahead
                .get(&next_number)
                .is_some_and(|n| n.etag.is_some() && n.prefix == self.digest);
            if !ready {
                break;
            }
            let next = self.ahead.remove(&next_number)?;
            if let Some(after) = next.after {
                self.digest = after;
            }
            self.parts.push(Verified {
                sha256: next.sha256,
                etag: next.etag?,
            });
        }
        Some(())
    }

    /// [`Checkpoint::pin_proof`] for the next part in order, with problems for a refusal.
    pub fn pin(&mut self, number: u32, bytes: &[u8]) -> Result<PartAction, Problems> {
        let proof = self
            .prove(number, bytes, None)
            .ok_or_else(|| part_problem(number))?;
        self.pin_proof(&proof).ok_or_else(|| part_problem(number))
    }

    /// [`Checkpoint::confirm_proof`] for the next part in order, with problems for a refusal.
    pub fn confirm(&mut self, number: u32, bytes: &[u8], etag: &str) -> Result<(), Problems> {
        if !valid_etag(etag.trim_matches('"')) {
            return Err(Problems::one(
                Problem::error(codes::ETAG, "an ETag is 32 hex digits").with("part", number),
            ));
        }
        let proof = self
            .prove(number, bytes, None)
            .ok_or_else(|| part_problem(number))?;
        self.confirm_proof(&proof, etag)
            .ok_or_else(|| part_problem(number))
    }

    /// The `CompleteMultipartUpload` body, only once every part is verified
    /// (`transfer.multipart.incomplete` otherwise).
    pub fn completion_xml(&self) -> Result<String, Problems> {
        if !self.complete() || self.parts.iter().any(|p| !valid_etag(&p.etag)) {
            return Err(Problems::one(
                Problem::error(
                    codes::INCOMPLETE,
                    format!(
                        "{} of {} parts are verified",
                        self.verified(),
                        self.write.parts()
                    ),
                )
                .with("verified", self.verified())
                .with("parts", self.write.parts()),
            ));
        }
        let mut xml = String::from("<CompleteMultipartUpload>");
        for (i, part) in self.parts.iter().enumerate() {
            xml.push_str(&format!(
                "<Part><PartNumber>{}</PartNumber><ETag>\"{}\"</ETag></Part>",
                i + 1,
                part.etag
            ));
        }
        xml.push_str("</CompleteMultipartUpload>");
        Ok(xml)
    }
}

fn part_problem(number: u32) -> Problems {
    Problems::one(
        Problem::error(
            codes::PART,
            format!("these bytes cannot be part {number} of this object here"),
        )
        .with("part", number),
    )
}
