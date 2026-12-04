//! One step of a retire plan, with its place in the order ([`Step::phase`]), what it does
//! ([`Step::effects`]) and what it depends on ([`Step::observes`]).

use pigeon_kit::Day;
use pigeon_kit::declare::Effect;
use serde::{Deserialize, Serialize};

/// One step, in the order the host applies them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "step", rename_all = "snake_case", deny_unknown_fields)]
pub enum Step {
    /// There, but not pigeon's to remove, or kept as asked: left alone.
    Keep {
        what: String,
        name: String,
        why: String,
    },
    /// Something that stops the plan until the person deals with it.
    Blocked { why: String },

    /// End a lease this space lends: the borrower stops serving the name, and the name is put
    /// aside until `free_from`.
    EndLease {
        host: String,
        borrower: String,
        free_from: Day,
    },
    /// Give back a name this space borrows: the lender keeps it aside until `free_from`.
    ReleaseLease {
        host: String,
        lender: String,
        free_from: Day,
    },
    /// End federation with a peer: what this space shares with it and accepts from it, and the
    /// peer's rows that name this space.
    RevokeFederation {
        peer: String,
        /// `share:<app>` and `accept:<app>` rows of this space naming the peer.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        ours: Vec<String>,
        /// How many of the peer's rows name this space.
        #[serde(default, skip_serializing_if = "is_zero")]
        theirs: usize,
    },
    /// Copy every object of a bucket pigeon made to where the person said, before it is emptied.
    ExportBucket {
        name: String,
        to: String,
        objects: u64,
    },
    /// Stop serving a custom domain from pigeon's Worker.
    DetachDomain { hostname: String, worker: String },
    /// Remove a Worker route pigeon added.
    RemoveRoute { pattern: String, worker: String },
    /// Remove a DNS record pigeon added.
    RemoveDns { zone_id: String, name: String },
    /// Turn off a Worker's workers.dev address.
    DisableWorkersDev { name: String },
    /// Delete a Worker pigeon uploaded.
    DeleteWorker { name: String },
    /// Delete every object in a bucket pigeon made, once exported.
    EmptyBucket {
        name: String,
        objects: u64,
        exported_to: String,
    },
    /// Delete a bucket pigeon made, now empty.
    DeleteBucket { name: String },
    /// Forget the console's OAuth client: its tokens stop working.
    RemoveClient {
        redirect_uri: String,
        client_id: String,
    },
    /// Stop accepting passkeys made for the console's relying party.
    RemoveRelyingParty { id: String },
    /// Remove a site user of one of the space's hosts, with their passkeys and sessions.
    RemoveSiteUser { id: String, host: String },
    /// Forget one of pigeon's settings for the space.
    Forget { key: String },
    /// Revoke the account link's grant and forget the link.
    Unlink,
    /// Forget the link, keeping its grant: other spaces live in the same account.
    ForgetLink { shared_with: Vec<String> },
    /// Remove the space's record: always last.
    RemoveRecord { id: String },
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

impl Step {
    /// Its name on the wire: `end_lease`, `delete_worker`, …
    pub fn name(&self) -> &'static str {
        match self {
            Step::Keep { .. } => "keep",
            Step::Blocked { .. } => "blocked",
            Step::EndLease { .. } => "end_lease",
            Step::ReleaseLease { .. } => "release_lease",
            Step::RevokeFederation { .. } => "revoke_federation",
            Step::ExportBucket { .. } => "export_bucket",
            Step::DetachDomain { .. } => "detach_domain",
            Step::RemoveRoute { .. } => "remove_route",
            Step::RemoveDns { .. } => "remove_dns",
            Step::DisableWorkersDev { .. } => "disable_workers_dev",
            Step::DeleteWorker { .. } => "delete_worker",
            Step::EmptyBucket { .. } => "empty_bucket",
            Step::DeleteBucket { .. } => "delete_bucket",
            Step::RemoveClient { .. } => "remove_client",
            Step::RemoveRelyingParty { .. } => "remove_relying_party",
            Step::RemoveSiteUser { .. } => "remove_site_user",
            Step::Forget { .. } => "forget",
            Step::Unlink => "unlink",
            Step::ForgetLink { .. } => "forget_link",
            Step::RemoveRecord { .. } => "remove_record",
        }
    }

    /// Its place in the order: names and peers first, the data out, then stop serving, the
    /// Worker, the bucket, the platform's clients, pigeon's own state, the record last. Kept and
    /// blocked lines sort first.
    pub fn phase(&self) -> u8 {
        match self {
            Step::Keep { .. } | Step::Blocked { .. } => 0,
            Step::EndLease { .. } | Step::ReleaseLease { .. } => 1,
            Step::RevokeFederation { .. } => 2,
            Step::ExportBucket { .. } => 3,
            Step::DetachDomain { .. } | Step::RemoveRoute { .. } | Step::RemoveDns { .. } => 4,
            Step::DisableWorkersDev { .. } => 5,
            Step::DeleteWorker { .. } => 6,
            Step::EmptyBucket { .. } => 7,
            Step::DeleteBucket { .. } => 8,
            Step::RemoveClient { .. } | Step::RemoveRelyingParty { .. } => 9,
            Step::RemoveSiteUser { .. } => 10,
            Step::Forget { .. } => 11,
            Step::Unlink | Step::ForgetLink { .. } => 12,
            Step::RemoveRecord { .. } => 13,
        }
    }

    /// What applying it does. Nothing for a kept or blocked line.
    pub fn effects(&self) -> Vec<Effect> {
        match self {
            Step::Keep { .. } | Step::Blocked { .. } => vec![],
            Step::ExportBucket { .. } => vec![Effect::Create],
            Step::EmptyBucket { .. } => vec![Effect::Purge],
            Step::EndLease { .. }
            | Step::ReleaseLease { .. }
            | Step::RevokeFederation { .. }
            | Step::RemoveClient { .. }
            | Step::RemoveRelyingParty { .. }
            | Step::RemoveSiteUser { .. }
            | Step::Unlink => vec![Effect::Revoke],
            Step::DetachDomain { .. }
            | Step::RemoveRoute { .. }
            | Step::RemoveDns { .. }
            | Step::DisableWorkersDev { .. }
            | Step::DeleteWorker { .. }
            | Step::DeleteBucket { .. }
            | Step::Forget { .. }
            | Step::ForgetLink { .. }
            | Step::RemoveRecord { .. } => vec![Effect::Delete],
        }
    }

    /// Whether running it changes anything.
    pub fn changes(&self) -> bool {
        !self.effects().is_empty()
    }

    /// Whether it stops the plan from being applied.
    pub fn stops(&self) -> bool {
        matches!(self, Step::Blocked { .. })
    }

    /// Whether it acts in the space's account, which must then be the one the plan read.
    pub fn in_account(&self) -> bool {
        matches!(
            self,
            Step::ExportBucket { .. }
                | Step::DetachDomain { .. }
                | Step::RemoveRoute { .. }
                | Step::RemoveDns { .. }
                | Step::DisableWorkersDev { .. }
                | Step::DeleteWorker { .. }
                | Step::EmptyBucket { .. }
                | Step::DeleteBucket { .. }
        )
    }

    /// The observation keys it depends on: `spaces.plan`'s account keys
    /// (`worker:<name>`, `domain:<host>`, …), `objects:<bucket>` for a bucket's count, and
    /// `record:<peer>` for a peer's record it changes.
    pub fn observes(&self) -> Vec<String> {
        let k = |kind: &str, name: &str| format!("{kind}:{name}");
        match self {
            Step::Keep { .. }
            | Step::Blocked { .. }
            | Step::RemoveSiteUser { .. }
            | Step::Forget { .. }
            | Step::Unlink
            | Step::ForgetLink { .. }
            | Step::RemoveRecord { .. } => vec![],
            Step::EndLease { borrower: p, .. }
            | Step::ReleaseLease { lender: p, .. }
            | Step::RevokeFederation { peer: p, .. } => vec![k("record", p)],
            Step::ExportBucket { name, .. } | Step::EmptyBucket { name, .. } => {
                vec![k("bucket", name), k("objects", name)]
            }
            Step::DeleteBucket { name } => vec![k("bucket", name)],
            Step::DetachDomain { hostname, .. } => vec![k("domain", hostname)],
            Step::RemoveRoute { pattern, .. } => vec![k("route", pattern)],
            Step::RemoveDns { name, .. } => vec![k("dns", name)],
            Step::DisableWorkersDev { name } => vec![k("workers_dev", name)],
            Step::DeleteWorker { name } => vec![k("worker", name)],
            Step::RemoveClient { redirect_uri, .. } => vec![k("client", redirect_uri)],
            Step::RemoveRelyingParty { id } => vec![k("party", id)],
        }
    }

    /// The step in words, for the card.
    pub fn line(&self) -> String {
        match self {
            Step::Keep { what, name, why } => format!("keep {what} {name}: {why}"),
            Step::Blocked { why } => format!("stop: {why}"),
            Step::EndLease {
                host,
                borrower,
                free_from,
            } => format!(
                "end the lease of {host} to {borrower}; the name is kept aside until {free_from}"
            ),
            Step::ReleaseLease {
                host,
                lender,
                free_from,
            } => format!("give {host} back to {lender}; it keeps the name aside until {free_from}"),
            Step::RevokeFederation { peer, ours, theirs } => {
                let mut parts = Vec::new();
                if !ours.is_empty() {
                    parts.push(format!("revoke {}", ours.join(", ")));
                }
                if *theirs > 0 {
                    parts.push(format!(
                        "remove {theirs} of {peer}'s rows naming this space"
                    ));
                }
                format!("end federation with {peer}: {}", parts.join("; "))
            }
            Step::ExportBucket { name, to, objects } => {
                format!("export the {objects} objects of R2 bucket {name} to {to}")
            }
            Step::DetachDomain { hostname, worker } => {
                format!("stop serving {hostname} from Worker {worker}")
            }
            Step::RemoveRoute { pattern, worker } => {
                format!("remove the route {pattern} to Worker {worker}")
            }
            Step::RemoveDns { name, .. } => format!("remove DNS record {name}"),
            Step::DisableWorkersDev { name } => format!("turn off {name}'s workers.dev address"),
            Step::DeleteWorker { name } => format!("delete Worker {name}"),
            Step::EmptyBucket {
                name,
                objects,
                exported_to,
            } => format!(
                "delete the {objects} objects in R2 bucket {name}, exported to {exported_to}"
            ),
            Step::DeleteBucket { name } => format!("delete R2 bucket {name}"),
            Step::RemoveClient { redirect_uri, .. } => {
                format!("forget the OAuth client for {redirect_uri}: its tokens stop working")
            }
            Step::RemoveRelyingParty { id } => format!("stop accepting passkeys made for {id}"),
            Step::RemoveSiteUser { id, host } => {
                format!("remove site user {id} of {host}, with their passkeys and sessions")
            }
            Step::Forget { key } => format!("forget {key}"),
            Step::Unlink => "revoke the account link's grant and forget the link".into(),
            Step::ForgetLink { shared_with } => format!(
                "forget the account link, keeping its grant: {} live in the same account",
                shared_with.join(", ")
            ),
            Step::RemoveRecord { id } => format!("remove space {id}'s record"),
        }
    }
}
