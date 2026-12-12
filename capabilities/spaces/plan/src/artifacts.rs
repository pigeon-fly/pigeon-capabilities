//! A space's git host in Artifacts (plan.md A1): a record whose `repo` is
//! `{ kind = "artifacts", namespace = <id>, repo = <id> }` has its account hold the namespace,
//! the canonical repository (`default_branch = "main"`), the work fork `<id>-work` agents push
//! to, a Queue `<id>-artifacts-events` the space's Worker consumes, and one event subscription
//! per repository delivering its pushes (`cf.artifacts.repo.pushed`) to the Queue.
//!
//! Create-only: what is there is adopted as it is, never replaced, and no plan ever deletes a
//! namespace, a repository, the Queue or a subscription. What is there is read into
//! [`SeenArtifacts`] (the account read's `artifacts`); a record that names Artifacts with
//! nothing read stops the plan, so a plan never creates what may already be there.

use pigeon_spaces::{Record, Repo};
use serde::{Deserialize, Serialize};

use crate::step::Step;

/// The work fork's name: the space's id and this.
pub const WORK_SUFFIX: &str = "-work";
/// The Queue's name: the space's id and this.
pub const QUEUE_SUFFIX: &str = "-artifacts-events";
/// The canonical repository's default branch.
pub const DEFAULT_BRANCH: &str = "main";
/// The event a subscription delivers, as `events` names it for the `artifacts.repo` source.
pub const PUSHED: &str = "pushed";
/// The event's `type` in what is delivered.
pub const PUSHED_TYPE: &str = "cf.artifacts.repo.pushed";

/// What the record wants in the account.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Wanted {
    pub namespace: String,
    /// The canonical repository: `main` moves only by a landing.
    pub canonical: String,
    /// The work fork: where agents push their branches.
    pub work: String,
    /// The Queue the pushes are delivered to.
    pub queue: String,
    /// The Worker that consumes the Queue: the space's own.
    pub worker: Option<String>,
}

impl Wanted {
    /// Both repositories, the canonical first.
    pub fn repos(&self) -> [&str; 2] {
        [&self.canonical, &self.work]
    }
}

/// What the record wants, when its repository is in Artifacts.
pub fn wanted(record: &Record, worker: Option<&str>) -> Option<Wanted> {
    let Some(Repo::Artifacts { namespace, repo }) = &record.repo else {
        return None;
    };
    Some(Wanted {
        namespace: namespace.clone(),
        canonical: repo.clone(),
        work: format!("{repo}{WORK_SUFFIX}"),
        queue: format!("{}{QUEUE_SUFFIX}", record.id),
        worker: worker.map(str::to_owned),
    })
}

/// The Queue, as read: its id and the Workers that consume it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeenQueue {
    pub id: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub consumers: Vec<String>,
}

/// An event subscription to the Queue, as read.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeenSubscription {
    pub id: String,
    /// Its source's namespace and repository (an `artifacts.repo` source).
    pub namespace: String,
    pub repo: String,
    pub events: Vec<String>,
}

/// What the account holds of a space's Artifacts, as read.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeenArtifacts {
    /// Whether the namespace is there.
    pub namespace: bool,
    /// The repositories in it, by name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub repos: Vec<String>,
    /// The Queue, when it is there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queue: Option<SeenQueue>,
    /// The subscriptions that deliver to it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub subscriptions: Vec<SeenSubscription>,
}

impl SeenArtifacts {
    /// Whether a subscription delivers `repo`'s pushes in `namespace`.
    pub fn subscribed(&self, namespace: &str, repo: &str) -> bool {
        self.subscriptions.iter().any(|s| {
            s.namespace == namespace && s.repo == repo && s.events.iter().any(|e| e == PUSHED)
        })
    }
}

/// One change to a space's Artifacts. Each only makes: what is there is never replaced.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "make", rename_all = "snake_case")]
pub enum ArtifactsStep {
    /// Make the namespace.
    Namespace { namespace: String },
    /// Make the canonical repository, empty, its default branch `main`.
    Repo {
        namespace: String,
        repo: String,
        default_branch: String,
    },
    /// Fork the canonical repository as the work fork.
    Fork {
        namespace: String,
        from: String,
        repo: String,
    },
    /// Make the Queue the pushes are delivered to.
    Queue { queue: String },
    /// Make the space's Worker the Queue's consumer.
    Consumer { queue: String, worker: String },
    /// Subscribe the Queue to a repository's pushes.
    Subscribe {
        queue: String,
        namespace: String,
        repo: String,
    },
}

impl ArtifactsStep {
    /// What it makes, in words.
    pub fn line(&self) -> String {
        match self {
            ArtifactsStep::Namespace { namespace } => {
                format!("make Artifacts namespace {namespace}")
            }
            ArtifactsStep::Repo {
                namespace,
                repo,
                default_branch,
            } => format!(
                "make Artifacts repository {namespace}/{repo} (default branch {default_branch})"
            ),
            ArtifactsStep::Fork {
                namespace,
                from,
                repo,
            } => format!("fork Artifacts repository {namespace}/{from} as {namespace}/{repo}"),
            ArtifactsStep::Queue { queue } => format!("make Queue {queue}"),
            ArtifactsStep::Consumer { queue, worker } => {
                format!("make Worker {worker} the consumer of Queue {queue}")
            }
            ArtifactsStep::Subscribe {
                queue,
                namespace,
                repo,
            } => format!("deliver the pushes of {namespace}/{repo} to Queue {queue}"),
        }
    }

    /// What it observes absent: the key its approval's subject names.
    pub fn observes(&self) -> String {
        match self {
            ArtifactsStep::Namespace { namespace } => format!("artifacts:{namespace}"),
            ArtifactsStep::Repo {
                namespace, repo, ..
            }
            | ArtifactsStep::Fork {
                namespace, repo, ..
            } => format!("artifacts:{namespace}/{repo}"),
            ArtifactsStep::Queue { queue } => format!("queue:{queue}"),
            ArtifactsStep::Consumer { queue, worker } => format!("consumer:{queue}/{worker}"),
            ArtifactsStep::Subscribe {
                queue,
                namespace,
                repo,
            } => format!("subscription:{queue}/{namespace}/{repo}"),
        }
    }

    /// Whether it changes a namespace or a repository (Artifacts), rather than the Queue.
    pub fn is_artifacts(&self) -> bool {
        matches!(
            self,
            ArtifactsStep::Namespace { .. }
                | ArtifactsStep::Repo { .. }
                | ArtifactsStep::Fork { .. }
        )
    }
}

/// Either a change, or a step of [`Step`]'s that changes nothing (`ok`) or stops the plan.
#[derive(Clone, Debug, PartialEq, Eq)]
#[allow(clippy::large_enum_variant)]
pub enum Planned {
    Make(ArtifactsStep),
    Space(Step),
}

fn ok(what: &str, name: impl Into<String>) -> Planned {
    Planned::Space(Step::Ok {
        what: what.into(),
        name: name.into(),
    })
}

/// The steps for `want` against what was read, in the order they are made: the namespace,
/// the canonical repository, its fork, the Queue, its consumer, the subscriptions. Nothing
/// read stops the plan.
pub fn steps(want: &Wanted, seen: Option<&SeenArtifacts>) -> Vec<Planned> {
    let Some(seen) = seen else {
        return vec![Planned::Space(Step::Blocked {
            why: format!(
                "the record keeps its repository in Artifacts ({}/{}) and the account's \
                 Artifacts and Queues were not read",
                want.namespace, want.canonical
            ),
        })];
    };
    let ns = &want.namespace;
    let mut out = Vec::new();
    out.push(if seen.namespace {
        ok("artifacts namespace", ns.clone())
    } else {
        Planned::Make(ArtifactsStep::Namespace {
            namespace: ns.clone(),
        })
    });
    let has = |r: &str| seen.repos.iter().any(|x| x == r);
    out.push(if has(&want.canonical) {
        ok("artifacts repository", format!("{ns}/{}", want.canonical))
    } else {
        Planned::Make(ArtifactsStep::Repo {
            namespace: ns.clone(),
            repo: want.canonical.clone(),
            default_branch: DEFAULT_BRANCH.into(),
        })
    });
    out.push(if has(&want.work) {
        ok("artifacts repository", format!("{ns}/{}", want.work))
    } else {
        Planned::Make(ArtifactsStep::Fork {
            namespace: ns.clone(),
            from: want.canonical.clone(),
            repo: want.work.clone(),
        })
    });
    out.push(match &seen.queue {
        Some(_) => ok("queue", want.queue.clone()),
        None => Planned::Make(ArtifactsStep::Queue {
            queue: want.queue.clone(),
        }),
    });
    out.push(match &want.worker {
        None => Planned::Space(Step::Blocked {
            why: format!(
                "Queue {} needs the space's Worker to consume it, and the space has none",
                want.queue
            ),
        }),
        Some(w) if seen.queue.as_ref().is_some_and(|q| q.consumers.contains(w)) => {
            ok("queue consumer", format!("{}/{w}", want.queue))
        }
        Some(w) => Planned::Make(ArtifactsStep::Consumer {
            queue: want.queue.clone(),
            worker: w.clone(),
        }),
    });
    for repo in want.repos() {
        out.push(if seen.queue.is_some() && seen.subscribed(ns, repo) {
            ok("event subscription", format!("{ns}/{repo}"))
        } else {
            Planned::Make(ArtifactsStep::Subscribe {
                queue: want.queue.clone(),
                namespace: ns.clone(),
                repo: repo.to_owned(),
            })
        });
    }
    out
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn record(repo: Option<Repo>) -> Record {
        let mut r = Record::new("home-a", "Home A", pigeon_spaces::Account::Home);
        r.repo = repo;
        r
    }

    fn artifacts() -> Option<Repo> {
        Some(Repo::Artifacts {
            namespace: "home-a".into(),
            repo: "home-a".into(),
        })
    }

    fn makes(p: &[Planned]) -> Vec<ArtifactsStep> {
        p.iter()
            .filter_map(|s| match s {
                Planned::Make(m) => Some(m.clone()),
                Planned::Space(_) => None,
            })
            .collect()
    }

    #[test]
    fn a_github_record_wants_nothing() {
        let r = record(Some(Repo::Github {
            full_name: "example/home-a".into(),
            installation: None,
        }));
        assert_eq!(wanted(&r, Some("home-a")), None);
        assert_eq!(wanted(&record(None), Some("home-a")), None);
    }

    #[test]
    fn an_empty_account_makes_everything_in_order() {
        let w = wanted(&record(artifacts()), Some("home-a")).unwrap();
        assert_eq!(w.work, "home-a-work");
        assert_eq!(w.queue, "home-a-artifacts-events");
        let p = steps(&w, Some(&SeenArtifacts::default()));
        let lines: Vec<String> = makes(&p).iter().map(ArtifactsStep::line).collect();
        assert_eq!(
            lines,
            [
                "make Artifacts namespace home-a",
                "make Artifacts repository home-a/home-a (default branch main)",
                "fork Artifacts repository home-a/home-a as home-a/home-a-work",
                "make Queue home-a-artifacts-events",
                "make Worker home-a the consumer of Queue home-a-artifacts-events",
                "deliver the pushes of home-a/home-a to Queue home-a-artifacts-events",
                "deliver the pushes of home-a/home-a-work to Queue home-a-artifacts-events",
            ]
        );
    }

    #[test]
    fn what_is_there_is_adopted_never_made_again() {
        let w = wanted(&record(artifacts()), Some("home-a")).unwrap();
        let seen = SeenArtifacts {
            namespace: true,
            repos: vec!["home-a".into(), "home-a-work".into(), "other".into()],
            queue: Some(SeenQueue {
                id: "q1".into(),
                consumers: vec!["home-a".into()],
            }),
            subscriptions: vec![
                SeenSubscription {
                    id: "s1".into(),
                    namespace: "home-a".into(),
                    repo: "home-a".into(),
                    events: vec![PUSHED.into()],
                },
                // Another event only: not a delivery of pushes.
                SeenSubscription {
                    id: "s2".into(),
                    namespace: "home-a".into(),
                    repo: "home-a-work".into(),
                    events: vec!["cloned".into()],
                },
            ],
        };
        let p = steps(&w, Some(&seen));
        assert_eq!(
            makes(&p),
            [ArtifactsStep::Subscribe {
                queue: w.queue.clone(),
                namespace: "home-a".into(),
                repo: "home-a-work".into(),
            }]
        );
        assert_eq!(p.len(), 7);
        assert!(
            p.iter()
                .all(|s| !matches!(s, Planned::Space(s) if s.stops()))
        );
    }

    #[test]
    fn nothing_read_or_no_worker_stops_the_plan() {
        let w = wanted(&record(artifacts()), Some("home-a")).unwrap();
        let p = steps(&w, None);
        assert!(matches!(&p[..], [Planned::Space(s)] if s.stops()));
        let w = wanted(&record(artifacts()), None).unwrap();
        let p = steps(&w, Some(&SeenArtifacts::default()));
        assert!(
            p.iter()
                .any(|s| matches!(s, Planned::Space(s) if s.stops()))
        );
    }
}
