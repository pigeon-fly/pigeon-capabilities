//! The account read: what the record's plan needs, through the API, into `spaces.plan`'s
//! [`Account`](pigeon_spaces_plan::account::Account) by [`Reading`], with the [`Ids`] a run
//! needs to change what it read; and the host's own objects. Merged from the two first hosts'
//! own reads: a space with zones reads them (their DNS, routes and Email Routing), the account's
//! custom domains and forward destinations; one without (a borrower) reads none of them.

use pigeon_spaces::Record;
use pigeon_spaces::host::{HostSettings, Location};
use pigeon_spaces_host::Read;
use pigeon_spaces_plan::artifacts::{SeenArtifacts, SeenQueue, SeenSubscription};
use serde::{Deserialize, Serialize};

use super::{Halt, Job, Key, Script};
use crate::Account;
use crate::seen::{Ids, Reading};

/// Reads the account for a plan.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ReadAccount {
    pub account: String,
    pub record: Record,
    pub settings: HostSettings,
    /// The space's Worker: whether its workers.dev address is on is read.
    pub worker: Option<String>,
    /// The key the calls are sent with.
    pub key: Key,
}

/// What a read ends with.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Got {
    pub read: Read,
    pub ids: Ids,
    /// What the read noticed (Email Routing's settings unread, say).
    pub notes: Vec<String>,
}

impl Job for ReadAccount {
    type Done = Got;
    const NAME: &'static str = "cloud.cloudflare.read";

    fn run(&self, cx: &mut Script<'_>) -> Result<Got, Halt> {
        read(
            cx,
            &self.account,
            &self.record,
            &self.settings,
            self.worker.as_deref(),
            &self.key,
        )
    }
}

fn object<V: serde::de::DeserializeOwned>(
    cx: &mut Script<'_>,
    buckets: &[String],
    loc: &Location,
) -> Result<Option<V>, Halt> {
    if !buckets.contains(&loc.bucket) {
        return Ok(None);
    }
    cx.get_json(&loc.bucket, &loc.key)
}

/// The read, in a job of its own or within another (the executor's).
pub fn read(
    cx: &mut Script<'_>,
    account: &str,
    record: &Record,
    settings: &HostSettings,
    worker: Option<&str>,
    key: &Key,
) -> Result<Got, Halt> {
    let api = Account::new(account);
    let zoned = !record.zones.is_empty();
    let mut notes = Vec::new();
    let mut r = Reading::new(account, cx.call(api.workers_subdomain(), key)?);
    for z in &record.zones {
        let zones = cx.all(api.zones(&z.name), key)?;
        r.zone(crate::zone_named(zones, &z.name));
    }
    for s in cx.call(api.scripts(), key)? {
        let workers_dev = match worker {
            Some(w) if w == s.id => cx.call(api.script_subdomain(&s.id), key)?,
            _ => false,
        };
        r.worker(s.id, workers_dev, s.migration_tag);
    }
    r.buckets(cx.all(api.buckets(), key)?);
    // The audit bucket's lock, once the bucket is there.
    if let Some((audit, _)) = settings.audit_lock()
        && r.account.buckets.iter().any(|b| b == audit)
    {
        let rules = cx.call(api.bucket_lock(audit), key)?;
        r.lock(audit, rules);
    }
    // The lifecycle of each imported bucket being removed (plan.md S5), and of each bucket
    // being deleted (plan.md W, rollout 5), once it is there.
    let expiring = settings
        .buckets
        .as_ref()
        .map(|b| {
            b.expiring
                .iter()
                .chain(&b.retiring)
                .cloned()
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    for bucket in expiring {
        if r.account.buckets.contains(&bucket) {
            let rules = cx.call(api.bucket_lifecycle(&bucket), key)?;
            r.lifecycle(&bucket, &rules);
        }
    }
    // The content bucket's lifecycle, for pigeon's tidy rules (0.18.0). Read whether or not
    // the record selects `buckets.hydrate` (0.10.1): the snapshot a proposal is planned against
    // follows the running record, the apply's read the proposed one, so a proposal that selects
    // hydrate again must see the rules the bucket still holds, or the apply plans otherwise.
    if let Some(content) = settings.content_bucket()
        && r.account.buckets.iter().any(|b| b == content)
    {
        let rules = cx.call(api.bucket_lifecycle_raw(content), key)?;
        r.tidy_lifecycle(content, rules);
    }
    if zoned {
        r.domains(record, cx.call(api.domains(), key)?);
        for (name, id) in r.zones.clone() {
            r.dns(&id, cx.all(api.dns_records(&id), key)?);
            r.routes(&id, cx.call(api.worker_routes(&id), key)?);
            let settings = cx.try_call(api.routing(&id), key)?;
            let needs = cx.try_call(api.routing_dns(&id), key)?;
            if let Some(note) = r.routing(&name, settings, needs)? {
                notes.push(note);
            }
            let rules = cx.all(api.rules(&id), key)?;
            let catch_all = cx.call(api.catch_all(&id), key)?;
            r.rules(&name, rules, catch_all);
        }
        r.destinations(cx.all(api.destinations(), key)?);
    }
    r.lent_mail(record);
    let Reading {
        account: mut a,
        ids,
        ..
    } = r;
    a.artifacts = read_artifacts(cx, &api, record, worker, key)?;

    let ledger = object(cx, &a.buckets, &settings.ledger)?.unwrap_or_default();
    let manifest = object(cx, &a.buckets, &settings.manifest)?;
    let uploads = object(cx, &a.buckets, &settings.uploads)?.unwrap_or_default();
    let leases = match &settings.leases {
        Some(loc) => object(cx, &a.buckets, loc)?,
        None => None,
    };
    let lend_key = match &settings.lend_key {
        Some(loc) if !record.lend.is_empty() && a.buckets.contains(&loc.bucket) => cx
            .get(&loc.bucket, &loc.key)?
            .map(|b| String::from_utf8_lossy(&b).trim().to_owned())
            .filter(|k| pigeon_spaces_names::lend::public_key_reads(k)),
        _ => None,
    };
    let trust_key = match settings.trust_key() {
        Some(loc) if a.buckets.contains(&loc.bucket) => cx
            .get(&loc.bucket, &loc.key)?
            .map(|b| String::from_utf8_lossy(&b).trim().to_owned())
            .filter(|k| pigeon_spaces::trust::p256_point(k)),
        _ => None,
    };
    Ok(Got {
        read: Read {
            account: a,
            ledger,
            manifest,
            uploads,
            leases,
            lend_key,
            trust_key,
        },
        ids,
        notes,
    })
}

/// A space's Artifacts parts, when its record keeps its repository there (plan.md A1): the
/// namespace, both repositories, the Queue, its consumers and the subscriptions to it. None
/// for any other record.
pub fn read_artifacts(
    cx: &mut Script<'_>,
    api: &Account,
    record: &Record,
    worker: Option<&str>,
    key: &Key,
) -> Result<Option<SeenArtifacts>, Halt> {
    let Some(want) = pigeon_spaces_plan::artifacts::wanted(record, worker) else {
        return Ok(None);
    };
    let mut seen = SeenArtifacts {
        namespace: cx.call(api.namespace(&want.namespace), key)?.is_some(),
        ..SeenArtifacts::default()
    };
    if seen.namespace {
        for repo in want.repos() {
            if cx.call(api.repo(&want.namespace, repo), key)?.is_some() {
                seen.repos.push(repo.to_owned());
            }
        }
    }
    let queue = cx
        .all(api.queues_named(&want.queue), key)?
        .into_iter()
        .find(|q| q.queue_name == want.queue);
    if let Some(q) = queue {
        let consumers = cx
            .call(api.consumers(&q.queue_id), key)?
            .into_iter()
            .filter(|c| c.kind.is_empty() || c.kind == "worker")
            .filter_map(|c| c.script_name)
            .collect();
        seen.subscriptions = cx
            .all(api.subscriptions(&q.queue_id), key)?
            .into_iter()
            .filter(|s| s.queue_id().is_none_or(|id| id == q.queue_id))
            .filter_map(|s| {
                let (namespace, repo) = s.repo_source()?;
                Some(SeenSubscription {
                    id: s.id,
                    namespace,
                    repo,
                    events: s.events,
                })
            })
            .collect();
        seen.queue = Some(SeenQueue {
            id: q.queue_id,
            consumers,
        });
    }
    Ok(Some(seen))
}
