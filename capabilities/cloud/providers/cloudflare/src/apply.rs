//! What a space's plan step asks of the account: the calls it makes, with the ids
//! [`seen::Reading`](crate::seen::Reading) read for the ones that change or remove what is
//! there. A Worker's upload needs its modules, which the host loads: [`calls`] leaves it to
//! the host, and [`worker_bindings`] names what it is uploaded with. Moved from the hosts' own
//! `apply.rs` (plan.md, "H: hosts as data", H1).

use pigeon_kit::{Problem, Problems};
use pigeon_spaces_plan::account::Account as Seen;
use pigeon_spaces_plan::{Held, Step};

use crate::seen::Ids;
use crate::{Account, Action, Binding, Call, DnsRecord};

fn invalid(message: impl Into<String>) -> Problems {
    Problems::one(Problem::error(crate::codes::INVALID, message))
}

fn id<'a>(found: Option<&'a String>, what: &str) -> Result<&'a str, Problems> {
    found
        .map(String::as_str)
        .ok_or_else(|| invalid(format!("the {what}'s id was not read")))
}

/// Whether `step` is a Worker's upload: the host loads its modules and uploads it
/// ([`Account::upload_worker`] with [`worker_bindings`]).
pub fn is_upload(step: &Step) -> bool {
    matches!(step, Step::UploadWorker { .. })
}

/// The calls `step` makes in `account`, in order, given what was read (`seen`, `ids`).
/// None for a step that changes nothing there (the ledger alone takes it). Refused for a
/// Worker's upload ([`is_upload`]), a step whose id was not read, an adopted bucket that is
/// gone, and a step Cloudflare does not carry here (a capability Worker, an OAuth client, a
/// relying party).
pub fn calls(
    account: &Account,
    seen: &Seen,
    ids: &Ids,
    step: &Step,
) -> Result<Vec<Call<()>>, Problems> {
    let one = |c: Call<()>| Ok(vec![c]);
    match step {
        Step::Ok { .. }
        | Step::Keep { .. }
        | Step::Pending { .. }
        | Step::Conflict { .. }
        | Step::Blocked { .. } => Ok(vec![]),
        Step::Adopt {
            what: Held::Bucket,
            name,
        } => {
            if seen.buckets.contains(name) {
                Ok(vec![])
            } else {
                Err(invalid(format!("bucket {name} is gone")))
            }
        }
        Step::Adopt { .. } => Ok(vec![]),
        Step::CreateBucket { name, jurisdiction } => {
            one(account.create_bucket(name, jurisdiction.as_deref()))
        }
        Step::LockBucket {
            name,
            retention_days,
            ..
        } => one(account.lock_bucket(name, *retention_days)),
        Step::ExpireBucket { name } => one(account.expire_bucket(name)),
        Step::TidyBucket { name } => one(account.tidy_bucket(
            name,
            seen.lifecycles
                .iter()
                .find(|r| r.bucket == *name)
                .map_or(&[][..], |r| &r.others[..]),
        )),
        Step::DeleteBucket { name } => one(account.delete_bucket(name)),
        Step::UploadWorker { name, .. } => Err(invalid(format!(
            "Worker {name}'s upload needs its modules: the host uploads it"
        ))),
        Step::EnableWorkersDev { name } => one(account.set_script_subdomain(name, true)),
        Step::DisableWorkersDev { name } => one(account.set_script_subdomain(name, false)),
        Step::AttachDomain {
            hostname,
            zone_id,
            worker,
        } => one(account.attach_domain(hostname, worker, zone_id)),
        Step::DetachDomain { hostname, .. } => one(account.detach_domain(id(
            ids.domains.get(&hostname.to_ascii_lowercase()),
            "custom domain",
        )?)),
        Step::AddDns {
            zone_id,
            name,
            kind,
            content,
            proxied,
            priority,
        } => one(account.create_dns(
            zone_id,
            &DnsRecord {
                id: String::new(),
                name: name.clone(),
                kind: kind.clone(),
                content: content.clone(),
                proxied: *proxied,
                priority: priority.map(u32::from),
            },
        )),
        Step::RemoveDns {
            zone_id,
            name,
            kind,
            content,
        } => {
            let found = ids
                .dns
                .get(&name.to_ascii_lowercase())
                .ok_or_else(|| invalid("the DNS record's id was not read"))?;
            // Without a type, the step is the name's web record (`Step::RemoveDns`): never an
            // MX or TXT record there, which a step of their own removes (Email Routing's, which
            // the provider refuses to delete while it is on, by turning it off). A record gone
            // already (removed by an earlier step or by hand) is removed.
            Ok(found
                .iter()
                .filter(|d| d.zone == *zone_id && d.matches(kind.as_deref(), content.as_deref()))
                .filter(|d| kind.is_some() || !mail_kind(&d.kind))
                .map(|d| account.delete_dns_if_there(&d.zone, &d.id))
                .collect())
        }
        Step::AddRoute {
            zone_id,
            pattern,
            worker,
        } => one(account.create_route(zone_id, pattern, worker)),
        Step::RemoveRoute { pattern, .. } => {
            let (zone, route) = ids
                .routes
                .get(pattern)
                .ok_or_else(|| invalid("the route's id was not read"))?;
            one(account.delete_route(zone, route))
        }
        // Named only when it is a name under the zone, not the zone itself.
        Step::EnableEmailRouting { zone, zone_id, .. } => {
            let apex = seen
                .zones
                .iter()
                .any(|z| z.id == *zone_id && z.name.eq_ignore_ascii_case(zone));
            one(account.enable_routing(zone_id, (!apex).then_some(zone.as_str())))
        }
        // Off, then each record it wrote that the read found, should the provider leave one:
        // gone already is done.
        Step::DisableEmailRouting {
            zone,
            zone_id,
            removes,
        } => {
            let mut out = vec![account.disable_routing(zone_id, zone)];
            for r in removes {
                let Some(found) = ids.dns.get(&r.name.to_ascii_lowercase()) else {
                    continue;
                };
                out.extend(
                    found
                        .iter()
                        .filter(|d| {
                            d.zone == *zone_id && d.matches(Some(&r.kind), Some(&r.content))
                        })
                        .map(|d| account.delete_dns_if_there(&d.zone, &d.id)),
                );
            }
            Ok(out)
        }
        Step::SetMailRule {
            zone_id,
            matches,
            worker,
            ..
        } => {
            let actions = vec![Action {
                kind: "worker".into(),
                value: vec![worker.clone()],
            }];
            if matches.starts_with("*@") {
                one(account.set_catch_all(zone_id, actions, true))
            } else {
                let rule = ids.rules.get(matches).map(String::as_str);
                one(account.put_rule(zone_id, rule, matches, actions))
            }
        }
        Step::RemoveMailRule {
            zone_id, matches, ..
        } => {
            if matches.starts_with("*@") {
                let drop = vec![Action {
                    kind: "drop".into(),
                    value: vec![],
                }];
                one(account.set_catch_all(zone_id, drop, false))
            } else {
                one(account.delete_rule(zone_id, id(ids.rules.get(matches), "rule")?))
            }
        }
        Step::AddDestination { email } => one(account.add_destination(email)),
        Step::RemoveDestination { email } => one(account.delete_destination(id(
            ids.destinations.get(&email.to_ascii_lowercase()),
            "destination",
        )?)),
        other => Err(invalid(format!("this host cannot apply {}", other.name()))),
    }
}

/// The binding a Worker's executor object is bound as.
pub const EXECUTOR_BINDING: &str = "EXECUTOR";

/// The binding a Worker's importer object is bound as (`buckets.hydrate`'s runs; plan.md, B1).
pub const IMPORTER_BINDING: &str = "IMPORTER";

/// The binding a Worker's transcoder object is bound as: the class that starts the media
/// container.
pub const TRANSCODER_BINDING: &str = "TRANSCODER";

/// The CPU each invocation of a Worker with an importer may take (`limits.cpu_ms`, plan.md
/// S2): 5 minutes, Cloudflare's most, for its alarms' hashing; 30 s by default.
pub const IMPORTER_CPU_MS: u32 = 300_000;

/// The CPU `step`'s upload asks for: [`IMPORTER_CPU_MS`] for a Worker with an importer.
pub fn cpu_ms_for(step: &Step) -> Option<u32> {
    match step {
        Step::UploadWorker {
            importer: Some(_), ..
        } => Some(IMPORTER_CPU_MS),
        _ => None,
    }
}

/// What a space's Worker is uploaded with, by its settings: with `[buckets]`, each bucket under
/// its role's binding (`SITE`, `DATA`, `AUDIT`, and `CONTENT` when named: without it
/// the imports use `DATA`, plan.md B10); without `[buckets]`,
/// [`worker_bindings`]. Then the executor's Durable Object as `EXECUTOR` and the importer's as
/// `IMPORTER` and the transcoder's as `TRANSCODER` when the step carries them.
pub fn bindings_for(
    settings: &pigeon_spaces::host::HostSettings,
    step: &Step,
    forward_to: Option<&str>,
) -> Vec<Binding> {
    let mut bindings = match &settings.buckets {
        None => worker_bindings(&settings.mail_bucket, step, forward_to),
        Some(b) => {
            let mut v: Vec<Binding> = b
                .all()
                .into_iter()
                .map(|(role, name)| Binding::R2Bucket {
                    name: role.binding().into(),
                    bucket_name: name.to_owned(),
                })
                .collect();
            if let Some(f) = forward_to {
                v.push(Binding::PlainText {
                    name: "FORWARD_TO".into(),
                    text: f.to_owned(),
                });
            }
            v
        }
    };
    if let Step::UploadWorker {
        executor,
        importer,
        transcoder,
        imported,
        ..
    } = step
    {
        // The buckets the space imports from (plan.md S5), as `IMPORTED_<n>`: never served.
        for (n, bucket) in imported.iter().enumerate() {
            bindings.push(Binding::R2Bucket {
                name: pigeon_spaces::host::imported_binding(n),
                bucket_name: bucket.clone(),
            });
        }
        for (binding, x) in [
            (EXECUTOR_BINDING, executor.as_ref()),
            (IMPORTER_BINDING, importer.as_deref()),
            (TRANSCODER_BINDING, transcoder.as_ref().map(|t| &t.object)),
        ] {
            if let Some(x) = x {
                bindings.push(Binding::DurableObjectNamespace {
                    name: binding.into(),
                    class_name: x.class.clone(),
                });
            }
        }
    }
    bindings
}

/// The migration a Worker's upload carries: the classes not made yet (the executor's, the
/// importer's, the transcoder's), each made once, in one migration to the last of their tags.
pub fn migration_for(step: &Step, seen: &Seen) -> Option<crate::account::Migration> {
    let Step::UploadWorker {
        name,
        executor,
        importer,
        transcoder,
        ..
    } = step
    else {
        return None;
    };
    let transcoder = transcoder.as_ref().map(|t| &t.object);
    let made: Vec<_> = [executor.as_ref(), importer.as_deref(), transcoder]
        .into_iter()
        .flatten()
        .filter(|x| x.migrate)
        .collect();
    let last = made.last()?;
    Some(crate::account::Migration {
        old_tag: seen.worker(name).and_then(|w| w.migration_tag.clone()),
        new_tag: last.tag.clone(),
        new_sqlite_classes: made.iter().map(|x| x.class.clone()).collect(),
    })
}

/// The container `step`'s upload names, when a class of its Worker starts one: the application
/// is `<worker>-<class>`, in lowercase, as `wrangler` names it.
pub fn container_for(account: &Account, step: &Step) -> Option<crate::containers::Container> {
    let Step::UploadWorker {
        name,
        transcoder: Some(t),
        ..
    } = step
    else {
        return None;
    };
    Some(crate::containers::Container {
        name: format!("{name}-{}", t.object.class).to_lowercase(),
        class: t.object.class.clone(),
        image: account.image(&t.image),
    })
}

/// What a space's Worker is uploaded with: its mail bucket as `MAIL`, its site's bucket (the
/// step's first) as `SITE`, and the forward destination as `FORWARD_TO` when there is one.
pub fn worker_bindings(mail_bucket: &str, step: &Step, forward_to: Option<&str>) -> Vec<Binding> {
    let mut bindings = vec![Binding::R2Bucket {
        name: "MAIL".into(),
        bucket_name: mail_bucket.to_owned(),
    }];
    if let Step::UploadWorker { buckets, .. } = step
        && let Some(b) = buckets.first()
    {
        bindings.push(Binding::R2Bucket {
            name: "SITE".into(),
            bucket_name: b.clone(),
        });
    }
    if let Some(f) = forward_to {
        bindings.push(Binding::PlainText {
            name: "FORWARD_TO".into(),
            text: f.to_owned(),
        });
    }
    bindings
}

/// An MX or TXT record: a name's mail, never its web record.
fn mail_kind(kind: &str) -> bool {
    kind.eq_ignore_ascii_case("MX") || kind.eq_ignore_ascii_case("TXT")
}
