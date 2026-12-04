//! A shared account's reservation index: who holds which Worker, bucket, zone, hostname and
//! secret slot in it, with no overlaps. Every space that lives in the account is a member; a
//! space that moved out is departed, and its claims stay reserved until a separate cleanup, so
//! no one takes its names while what it left behind still runs.

use std::collections::{BTreeMap, BTreeSet};

use pigeon_kit::{Day, Problem, Problems};
use pigeon_spaces::Record;
use pigeon_spaces::record::{Account, in_zone};
use serde::{Deserialize, Serialize};

use crate::codes;

/// What kind of thing a claim reserves.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Worker,
    Bucket,
    /// A hostname a custom domain serves.
    Domain,
    /// A zone, and every name under it.
    Zone,
    /// One Secrets Store slot, by its exact name.
    Secret,
    /// Every Secrets Store slot whose name starts with this.
    SecretPrefix,
}

/// One reservable thing.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Resource {
    pub kind: Kind,
    pub id: String,
}

impl Resource {
    pub fn new(kind: Kind, id: impl Into<String>) -> Self {
        Resource {
            kind,
            id: id.into(),
        }
    }
}

/// A resource and the space that holds it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Claim {
    pub resource: Resource,
    pub owner: String,
}

/// A space that moved out to another account. Its claims stay until cleanup.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Departed {
    pub space: String,
    /// The account it moved to.
    pub to: String,
    pub moved: Day,
}

/// One account's reservation index.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Index {
    pub account_id: String,
    /// Bumped by every change: a plan pins the revision it read.
    #[serde(default)]
    pub revision: u64,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub members: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub claims: Vec<Claim>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub departed: Vec<Departed>,
    /// A moved-in space's zones not active in this account yet, by space.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub arriving: BTreeMap<String, BTreeSet<String>>,
}

/// Whether `id` is an exact 32-hex account id.
pub fn account_id_ok(id: &str) -> bool {
    id.len() == 32
        && id
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

/// Whether two resources overlap: the same thing; a hostname or zone inside a zone; or, for
/// secret slots, one namespace holding the other's name.
pub fn overlaps(a: &Resource, b: &Resource) -> bool {
    use Kind::*;
    let name = |r: &Resource| r.id.trim_end_matches('.').to_ascii_lowercase();
    match (a.kind, b.kind) {
        (Domain, Domain) => name(a) == name(b),
        (Zone, Zone) => in_zone(&name(a), &name(b)) || in_zone(&name(b), &name(a)),
        (Zone, Domain) => in_zone(&name(b), &name(a)),
        (Domain, Zone) => in_zone(&name(a), &name(b)),
        (SecretPrefix, SecretPrefix) => a.id.starts_with(&b.id) || b.id.starts_with(&a.id),
        (SecretPrefix, Secret) => b.id.starts_with(&a.id),
        (Secret, SecretPrefix) => a.id.starts_with(&b.id),
        _ => a == b,
    }
}

/// Whether claim `resource` covers secret slot `slot`.
pub fn covers(resource: &Resource, slot: &str) -> bool {
    match resource.kind {
        Kind::Secret => resource.id == slot,
        Kind::SecretPrefix => slot.len() > resource.id.len() && slot.starts_with(&resource.id),
        _ => false,
    }
}

/// What a space's record reserves in its account: its Worker, each site's bucket, each zone,
/// each hostname its routes serve, and its secret slots (`<space>_`, upper-cased, `-` and `.`
/// as `_`).
pub fn resources(record: &Record) -> Vec<Resource> {
    let mut out = BTreeSet::new();
    let worker = record
        .worker
        .clone()
        .or_else(|| pigeon_spaces::check::worker_for(record));
    if let Some(w) = worker {
        out.insert(Resource::new(Kind::Worker, w));
    }
    for s in &record.sites {
        out.insert(Resource::new(Kind::Bucket, s.bucket.clone()));
    }
    for z in &record.zones {
        out.insert(Resource::new(Kind::Zone, z.name.to_ascii_lowercase()));
    }
    for r in &record.routes {
        for h in &r.hosts {
            out.insert(Resource::new(Kind::Domain, h.to_ascii_lowercase()));
        }
    }
    out.insert(Resource::new(Kind::SecretPrefix, secret_prefix(&record.id)));
    out.into_iter().collect()
}

/// The namespace of a space's secret slots.
pub fn secret_prefix(space: &str) -> String {
    let mut p: String = space
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_uppercase()
            } else {
                '_'
            }
        })
        .collect();
    p.push('_');
    p
}

fn err(code: pigeon_kit::Code, msg: impl Into<String>) -> Problem {
    Problem::error(code, msg)
}

impl Index {
    /// An empty index of `account_id`.
    pub fn new(account_id: &str) -> Self {
        Index {
            account_id: account_id.to_owned(),
            revision: 0,
            members: BTreeSet::new(),
            claims: Vec::new(),
            departed: Vec::new(),
            arriving: BTreeMap::new(),
        }
    }

    /// Who holds `resource`, exactly.
    pub fn owner(&self, resource: &Resource) -> Option<&str> {
        self.claims
            .iter()
            .find(|c| &c.resource == resource)
            .map(|c| c.owner.as_str())
    }

    /// A claim by another space that overlaps `resource`.
    pub fn conflict(&self, space: &str, resource: &Resource) -> Option<&Claim> {
        self.claims
            .iter()
            .find(|c| c.owner != space && overlaps(&c.resource, resource))
    }

    /// Every `spaces.tenancy.claimed` problem of `space` reserving `wanted`.
    pub fn conflicts(&self, space: &str, wanted: &[Resource]) -> Problems {
        let mut out = Problems::new();
        for r in wanted {
            if let Some(c) = self.conflict(space, r) {
                let gone = self.departed.iter().any(|d| d.space == c.owner);
                out.push(
                    err(
                        codes::CLAIMED,
                        format!(
                            "{} {} overlaps {} {}, reserved to {}{}",
                            kind_word(r.kind),
                            r.id,
                            kind_word(c.resource.kind),
                            c.resource.id,
                            c.owner,
                            if gone {
                                ", which moved out and keeps it until cleanup"
                            } else {
                                ""
                            }
                        ),
                    )
                    .with("owner", c.owner.as_str())
                    .with("resource", r.id.as_str()),
                );
            }
        }
        out
    }

    fn pinned(&self, revision: u64) -> Result<(), Problems> {
        if self.revision != revision {
            return Err(Problems::one(err(
                codes::STALE,
                format!(
                    "the index of account {} is at revision {}, not {revision}: plan again",
                    self.account_id, self.revision
                ),
            )));
        }
        Ok(())
    }

    fn names_me(&self, record: &Record) -> Result<(), Problems> {
        match &record.account {
            Account::Linked {
                account_id: Some(a),
            } if *a == self.account_id => Ok(()),
            _ => Err(Problems::one(err(
                codes::ACCOUNT,
                format!(
                    "space {} does not name account {}",
                    record.id, self.account_id
                ),
            ))),
        }
    }

    fn claim(&mut self, space: &str, wanted: &[Resource]) {
        for r in wanted {
            if self.owner(r).is_none() {
                self.claims.push(Claim {
                    resource: r.clone(),
                    owner: space.to_owned(),
                });
            }
        }
        self.claims.sort_by(|a, b| a.resource.cmp(&b.resource));
    }

    /// The index once `record` joins it (or changes what it reserves): every resource its
    /// record derives is claimed for it, none overlapping another space's. `revision` is the
    /// one the plan read.
    pub fn admit(&self, record: &Record, revision: u64) -> Result<Index, Problems> {
        self.pinned(revision)?;
        self.names_me(record)?;
        if self.departed.iter().any(|d| d.space == record.id) {
            return Err(Problems::one(err(
                codes::ACCOUNT,
                format!(
                    "space {} moved out of account {}: its cleanup comes first",
                    record.id, self.account_id
                ),
            )));
        }
        let wanted = resources(record);
        let found = self.conflicts(&record.id, &wanted);
        if !found.is_empty() {
            return Err(found);
        }
        let mut next = self.clone();
        next.members.insert(record.id.clone());
        next.claim(&record.id, &wanted);
        next.revision += 1;
        Ok(next)
    }

    /// The index once `space` leaves it for good (retired, or its departure cleaned up): its
    /// membership, departure and claims gone.
    pub fn release(&self, space: &str, revision: u64) -> Result<Index, Problems> {
        self.pinned(revision)?;
        let mut next = self.clone();
        next.members.remove(space);
        next.departed.retain(|d| d.space != space);
        next.arriving.remove(space);
        next.claims.retain(|c| c.owner != space);
        next.revision += 1;
        Ok(next)
    }

    /// The source half of a move: `space` leaves for account `to`. Its claims stay, reserved
    /// as departed, until a cleanup [`Index::release`]s them.
    pub fn release_moved(
        &mut self,
        space: &str,
        to: &str,
        revision: u64,
        today: Day,
    ) -> Result<Departed, Problems> {
        self.pinned(revision)?;
        if to == self.account_id || !account_id_ok(to) {
            return Err(Problems::one(err(
                codes::ACCOUNT,
                "choose a different, exact destination account",
            )));
        }
        if !self.members.remove(space) {
            return Err(Problems::one(err(
                codes::ACCOUNT,
                format!("space {space} does not live in account {}", self.account_id),
            )));
        }
        let gone = Departed {
            space: space.to_owned(),
            to: to.to_owned(),
            moved: today,
        };
        self.departed.push(gone.clone());
        self.revision += 1;
        Ok(gone)
    }

    /// The destination half of a move: `record` (already naming this account) joins. Its
    /// staged Worker and bucket, which the stage claimed for it here, must be exactly what it
    /// holds now and what it serves; every other resource it derives is claimed for it now,
    /// and its zones are arriving until they are active here.
    pub fn admit_moved(
        &mut self,
        record: &Record,
        staged: &[Resource],
        revision: u64,
    ) -> Result<(), Problems> {
        self.pinned(revision)?;
        self.names_me(record)?;
        let stage_err = |m: &str| Problems::one(err(codes::STAGE, m));
        if self.members.contains(&record.id) || self.departed.iter().any(|d| d.space == record.id) {
            return Err(Problems::one(err(
                codes::ACCOUNT,
                format!(
                    "space {} already has a place in account {}",
                    record.id, self.account_id
                ),
            )));
        }
        let staged: BTreeSet<Resource> = staged.iter().cloned().collect();
        let owned: BTreeSet<Resource> = self
            .claims
            .iter()
            .filter(|c| c.owner == record.id)
            .map(|c| c.resource.clone())
            .collect();
        let worker = staged.iter().find(|r| r.kind == Kind::Worker);
        let bucket = staged.iter().find(|r| r.kind == Kind::Bucket);
        let (Some(worker), Some(bucket)) = (worker, bucket) else {
            return Err(stage_err("the move needs the staged Worker and bucket"));
        };
        if staged.len() != 2 || owned != staged {
            return Err(stage_err(
                "the staged claims in the destination do not match the stage",
            ));
        }
        if record.worker.as_deref() != Some(worker.id.as_str())
            || record.sites.iter().any(|s| s.bucket != bucket.id)
        {
            return Err(stage_err(
                "the moved record must serve the staged Worker and bucket",
            ));
        }
        let wanted = resources(record);
        let found = self.conflicts(&record.id, &wanted);
        if !found.is_empty() {
            return Err(found);
        }
        self.members.insert(record.id.clone());
        self.claim(&record.id, &wanted);
        let zones: BTreeSet<String> = record
            .zones
            .iter()
            .map(|z| z.name.to_ascii_lowercase())
            .collect();
        if !zones.is_empty() {
            self.arriving.insert(record.id.clone(), zones);
        }
        self.revision += 1;
        Ok(())
    }

    /// The index once zone `zone` of `space` is active here.
    pub fn arrived(&self, space: &str, zone: &str) -> Index {
        let mut next = self.clone();
        if let Some(z) = next.arriving.get_mut(space) {
            z.remove(&zone.to_ascii_lowercase());
            if z.is_empty() {
                next.arriving.remove(space);
            }
        }
        next
    }
}

fn kind_word(k: Kind) -> &'static str {
    match k {
        Kind::Worker => "Worker",
        Kind::Bucket => "bucket",
        Kind::Domain => "hostname",
        Kind::Zone => "zone",
        Kind::Secret => "secret slot",
        Kind::SecretPrefix => "secret namespace",
    }
}
