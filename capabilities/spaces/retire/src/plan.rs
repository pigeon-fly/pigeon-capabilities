//! The retire plan: from the space's record, the other spaces' records, what its account holds
//! and pigeon's ledger, the ordered steps that remove what pigeon made and nothing else.

use std::collections::BTreeMap;

use pigeon_kit::change::Digest;
use pigeon_kit::{Day, Problems};
use pigeon_spaces::Record;
use pigeon_spaces::record::Account as Where;
use pigeon_spaces_names::REUSE_DAYS;
use pigeon_spaces_plan::{Account, Ledger};
use serde::{Deserialize, Serialize};

use crate::step::Step;

/// What becomes of a bucket that holds data.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "fate", rename_all = "snake_case", deny_unknown_fields)]
pub enum Fate {
    /// Leave the bucket and its data in the account; pigeon forgets it.
    Keep,
    /// Copy its objects to `to` (another bucket, or an archive the host names), then empty and
    /// delete it.
    Export { to: String },
}

/// A site user of one of the space's hosts (kind `site:<host>`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SiteUser {
    pub id: String,
    pub host: String,
}

/// What the host gives the plan.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Inputs {
    /// The space to retire.
    pub record: Record,
    /// Every other space's record: its peers, lenders and borrowers, and any that might
    /// depend on it or share its account.
    #[serde(default)]
    pub others: Vec<Record>,
    /// What its account holds now (`spaces.plan`'s reading).
    #[serde(default)]
    pub account: Account,
    /// What pigeon made for it.
    #[serde(default)]
    pub ledger: Ledger,
    /// How many objects each of pigeon's buckets holds.
    #[serde(default)]
    pub objects: BTreeMap<String, u64>,
    /// What becomes of each bucket that holds data. One that holds data with no fate stops
    /// the plan: data is never deleted without being kept or exported first.
    #[serde(default)]
    pub data: BTreeMap<String, Fate>,
    /// Its site users.
    #[serde(default)]
    pub site_users: Vec<SiteUser>,
    /// The settings pigeon holds for it, by key.
    #[serde(default)]
    pub settings: Vec<String>,
    /// Whether it has an account link kept.
    #[serde(default)]
    pub linked: bool,
    /// Keep the link, so the space can be set up again without linking anew.
    #[serde(default)]
    pub keep_link: bool,
}

/// A retire plan.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Plan {
    pub space: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_id: Option<String>,
    pub steps: Vec<Step>,
    /// The digest of the space, the account read and the steps.
    pub digest: Digest,
}

/// The kind a plan's digest is taken as.
pub const PLAN_KIND: &str = "spaces.retire.plan";

impl Plan {
    /// Whether a step stops it.
    pub fn stopped(&self) -> bool {
        self.steps.iter().any(Step::stops)
    }

    /// The steps that change something.
    pub fn changes(&self) -> impl Iterator<Item = &Step> {
        self.steps.iter().filter(|s| s.changes())
    }

    /// The steps in words.
    pub fn lines(&self) -> Vec<String> {
        self.steps.iter().map(Step::line).collect()
    }
}

/// Why the space may not be retired at all, if it may not: the home space never is.
pub fn refusal(record: &Record) -> Option<String> {
    (record.account == Where::Home).then(|| {
        format!(
            "{} is the home space, the platform's own account: it is never retired",
            record.id
        )
    })
}

/// What other spaces use of what retiring this one would remove: a Worker pigeon made for it,
/// or a bucket that is not kept.
pub fn dependents(
    record: &Record,
    ledger: &Ledger,
    data: &BTreeMap<String, Fate>,
    others: &[Record],
) -> Vec<String> {
    let gone = |b: &str| ledger.buckets.iter().any(|x| x == b) && data.get(b) != Some(&Fate::Keep);
    let mut out = Vec::new();
    for o in others.iter().filter(|o| o.id != record.id) {
        if let Some(w) = o.worker.as_deref().filter(|w| ledger.has_worker(w)) {
            out.push(format!("space {} is served by Worker {w}", o.id));
        }
        for s in o.sites.iter().filter(|s| gone(&s.bucket)) {
            out.push(format!(
                "space {}'s site {} reads bucket {}",
                o.id, s.name, s.bucket
            ));
        }
    }
    out
}

/// The other spaces in the same account. Revoking the link's grant could cut them off, so
/// their presence turns the unlink into forgetting this space's link only.
pub fn sharing_account(record: &Record, others: &[Record]) -> Vec<String> {
    let Where::Linked {
        account_id: Some(id),
    } = &record.account
    else {
        return Vec::new();
    };
    others
        .iter()
        .filter(|o| o.id != record.id)
        .filter(|o| matches!(&o.account, Where::Linked { account_id: Some(a) } if a == id))
        .map(|o| o.id.clone())
        .collect()
}

/// The steps that end the space's leases, as lender and as borrower.
fn leases(record: &Record, others: &[Record], today: Day) -> Vec<Step> {
    let free_from = Day(today.0 + REUSE_DAYS);
    let mut out = Vec::new();
    for (lease, _) in pigeon_spaces_names::lease::leases_of(record, others) {
        out.push(Step::EndLease {
            host: lease.host(),
            borrower: lease.borrower,
            free_from,
        });
    }
    for b in &record.borrow {
        out.push(Step::ReleaseLease {
            host: b.name.to_ascii_lowercase(),
            lender: b.from.clone(),
            free_from,
        });
    }
    out
}

/// The steps that end federation with each peer.
fn federation(record: &Record, others: &[Record]) -> Vec<Step> {
    let mut peers: BTreeMap<String, (Vec<String>, usize)> = BTreeMap::new();
    for s in &record.share {
        peers
            .entry(s.peer.clone())
            .or_default()
            .0
            .push(format!("share:{}", s.app));
    }
    for a in &record.accept {
        peers
            .entry(a.peer.clone())
            .or_default()
            .0
            .push(format!("accept:{}", a.app));
    }
    for o in others.iter().filter(|o| o.id != record.id) {
        let theirs = o.share.iter().filter(|s| s.peer == record.id).count()
            + o.accept.iter().filter(|a| a.peer == record.id).count();
        if theirs > 0 {
            peers.entry(o.id.clone()).or_default().1 = theirs;
        }
    }
    peers
        .into_iter()
        .map(|(peer, (mut ours, theirs))| {
            ours.sort();
            ours.dedup();
            Step::RevokeFederation { peer, ours, theirs }
        })
        .collect()
}

fn keep(what: &str, name: &str, why: impl Into<String>) -> Step {
    Step::Keep {
        what: what.into(),
        name: name.into(),
        why: why.into(),
    }
}

/// The steps that remove what pigeon made in the account, and keep the rest.
fn account(i: &Inputs, steps: &mut Vec<Step>) {
    let (a, l) = (&i.account, &i.ledger);
    for d in &a.domains {
        if l.has_worker(&d.worker) {
            steps.push(Step::DetachDomain {
                hostname: d.hostname.clone(),
                worker: d.worker.clone(),
            });
        }
    }
    for r in &a.routes {
        if l.routes.contains(&r.pattern) {
            steps.push(Step::RemoveRoute {
                pattern: r.pattern.clone(),
                worker: r.worker.clone(),
            });
        }
    }
    for d in &a.dns {
        if !l.dns.iter().any(|n| n.eq_ignore_ascii_case(&d.name)) {
            continue;
        }
        match a.zone_of(&d.name) {
            Some(z) => steps.push(Step::RemoveDns {
                zone_id: z.id.clone(),
                name: d.name.clone(),
            }),
            None => steps.push(keep(
                "DNS record",
                &d.name,
                "its zone is not in the account",
            )),
        }
    }
    for w in &a.workers {
        if !l.has_worker(&w.name) {
            if i.record.worker.as_deref() == Some(w.name.as_str()) {
                steps.push(keep("Worker", &w.name, "pigeon did not upload it"));
            }
            continue;
        }
        if w.workers_dev {
            steps.push(Step::DisableWorkersDev {
                name: w.name.clone(),
            });
        }
        steps.push(Step::DeleteWorker {
            name: w.name.clone(),
        });
    }
    for b in &a.buckets {
        if !l.buckets.contains(b) {
            if i.record.sites.iter().any(|s| &s.bucket == b) {
                steps.push(keep("bucket", b, "pigeon did not create it"));
            }
            continue;
        }
        let objects = i.objects.get(b).copied().unwrap_or(0);
        match (objects, i.data.get(b)) {
            (_, Some(Fate::Keep)) => steps.push(keep(
                "bucket",
                b,
                "kept, as asked: its data stays in the account and pigeon forgets it",
            )),
            (0, _) => steps.push(Step::DeleteBucket { name: b.clone() }),
            (n, Some(Fate::Export { to })) => {
                steps.push(Step::ExportBucket {
                    name: b.clone(),
                    to: to.clone(),
                    objects: n,
                });
                steps.push(Step::EmptyBucket {
                    name: b.clone(),
                    objects: n,
                    exported_to: to.clone(),
                });
                steps.push(Step::DeleteBucket { name: b.clone() });
            }
            (n, None) => steps.push(Step::Blocked {
                why: format!(
                    "bucket {b} holds {n} objects: say whether to keep it or export it first"
                ),
            }),
        }
    }
    for c in &a.clients {
        if l.clients.contains(&c.redirect_uri) {
            steps.push(Step::RemoveClient {
                redirect_uri: c.redirect_uri.clone(),
                client_id: c.client_id.clone(),
            });
        }
    }
    for p in &a.parties {
        if l.parties.contains(&p.id) {
            steps.push(Step::RemoveRelyingParty { id: p.id.clone() });
        }
    }
}

/// The retire plan for `i.record`. The home space gets one blocked line; a space another
/// depends on, or whose account things cannot be read, gets blocked lines among the rest.
pub fn plan(i: &Inputs, today: Day) -> Result<Plan, Problems> {
    let r = &i.record;
    let mut steps = Vec::new();
    if let Some(why) = refusal(r) {
        steps.push(Step::Blocked { why });
    } else {
        for why in dependents(r, &i.ledger, &i.data, &i.others) {
            steps.push(Step::Blocked {
                why: format!("{why}: retire or change it first"),
            });
        }
        let made = !i.ledger.workers.is_empty() || !i.ledger.buckets.is_empty();
        if i.account.account_id.is_none() && made {
            steps.push(Step::Blocked {
                why: "pigeon's ledger lists a Worker or bucket it made in the space's account, \
                      but the account is not linked now: link it again so they can be removed"
                    .into(),
            });
        }
        for (b, _) in i.data.iter().filter(|(b, _)| !i.ledger.buckets.contains(b)) {
            steps.push(keep(
                "bucket",
                b,
                "pigeon did not create it, so its data is not the plan's",
            ));
        }
        steps.extend(leases(r, &i.others, today));
        steps.extend(federation(r, &i.others));
        account(i, &mut steps);
        let mut users = i.site_users.clone();
        users.sort_by(|a, b| (&a.host, &a.id).cmp(&(&b.host, &b.id)));
        for u in users {
            steps.push(Step::RemoveSiteUser {
                id: u.id,
                host: u.host,
            });
        }
        let mut keys = i.settings.clone();
        keys.sort();
        keys.dedup();
        for key in keys {
            steps.push(Step::Forget { key });
        }
        if i.linked {
            if i.keep_link {
                steps.push(keep(
                    "account link",
                    &r.id,
                    "kept, as asked, so the space can be set up again",
                ));
            } else {
                let shared_with = sharing_account(r, &i.others);
                steps.push(if shared_with.is_empty() {
                    Step::Unlink
                } else {
                    Step::ForgetLink { shared_with }
                });
            }
        }
        steps.push(Step::RemoveRecord { id: r.id.clone() });
        steps.sort_by_key(Step::phase);
    }
    let account_id = i.account.account_id.clone();
    let digest = Digest::of_typed(
        PLAN_KIND,
        &serde_json::json!({
            "space": r.id, "version": r.version, "account_id": account_id, "steps": steps,
        }),
    )?;
    Ok(Plan {
        space: r.id.clone(),
        account_id,
        steps,
        digest,
    })
}
