#![allow(clippy::unwrap_used, clippy::expect_used)]

use pigeon_web::publish::Entry;

use super::*;
use crate::account::{SeenWorker, SeenZone};

const ACCOUNT: &str = "0123456789abcdef0123456789abcdef";

fn record() -> Record {
    pigeon_spaces::parse(
        r#"
id = "tenant-a"
title = "Tenant A"
account = { kind = "home" }
worker = "example"
worker_override = true

[[zone]]
name = "example.test"
primary = true
face = "site"

[[site]]
name = "main"
bucket = "example-site"
template = "site@1"

[[route]]
hosts = ["example.test"]
path = "/"
site = "main"
"#,
    )
    .unwrap()
}

fn resolved(r: &Record) -> Resolved {
    serde_json::from_value(json!({"space": r.id, "home": false, "entries": []})).unwrap()
}

fn account() -> Account {
    Account {
        account_id: Some(ACCOUNT.into()),
        workers_dev: Some("sub-a".into()),
        zones: vec![SeenZone {
            id: "zone-a".into(),
            name: "example.test".into(),
            active: true,
        }],
        ..Default::default()
    }
}

fn built() -> Manifest {
    let entry = |n: u8| Entry {
        sha256: format!("{n:02x}").repeat(32),
        size: 10,
        content_type: "text/html; charset=utf-8".into(),
        cache_control: "public, max-age=300".into(),
    };
    Manifest {
        template: "site@1".into(),
        version: "1".into(),
        output: "v1:00".into(),
        objects: [
            ("index.html".to_owned(), entry(1)),
            ("404.html".to_owned(), entry(2)),
        ]
        .into(),
    }
}

struct World {
    account: Account,
    ledger: Ledger,
    uploads: BTreeMap<String, String>,
    published: Option<Manifest>,
}

impl World {
    fn new() -> Self {
        World {
            account: account(),
            ledger: Ledger::default(),
            uploads: BTreeMap::new(),
            published: None,
        }
    }

    fn plan(&self, carries: Carries, stage: Option<Stage>, bundle: &str) -> HostPlan {
        self.plan_with(carries, stage, bundle, None)
    }

    fn plan_with(
        &self,
        carries: Carries,
        stage: Option<Stage>,
        bundle: &str,
        lending: Option<Lending>,
    ) -> HostPlan {
        let r = record();
        let site = built();
        make(&Made {
            host: "host-a",
            carries,
            record: &r,
            resolved: &resolved(&r),
            peers: vec![],
            account: &self.account,
            ledger: &self.ledger,
            uploads: &self.uploads,
            published: self.published.as_ref(),
            mail_bucket: "example-mail",
            site: Some(&site),
            bundle: Some(bundle.into()),
            lending,
            stage,
            today: Day(20_791),
            notes: vec![],
        })
        .expect("plan")
    }

    /// The plan applied on paper: the account as its steps leave it, the ledger after each.
    fn apply(&mut self, p: &HostPlan) {
        for s in &p.steps {
            match s {
                HostStep::Space(step) => {
                    self.ledger = self.ledger.after(step);
                    match step {
                        Step::CreateBucket { name, .. } => self.account.buckets.push(name.clone()),
                        Step::UploadWorker { name, .. } => {
                            self.account.workers.push(SeenWorker {
                                name: name.clone(),
                                workers_dev: false,
                            });
                            self.uploads
                                .insert(name.clone(), p.bundle.clone().unwrap_or_default());
                        }
                        _ => {}
                    }
                }
                HostStep::Publish(_) => self.published = Some(built()),
                _ => {}
            }
        }
    }
}

fn names(p: &HostPlan) -> Vec<String> {
    p.steps
        .iter()
        .map(|s| match s {
            HostStep::Space(s) => s.name().to_owned(),
            HostStep::Publish(_) => "publish".into(),
            other => other.kind().to_owned(),
        })
        .collect()
}

#[test]
fn the_mail_bucket_and_the_publish_go_before_the_worker() {
    let p = World::new().plan(Carries::Lender, Some(Stage::Preview), "bundle-1");
    assert!(!p.stopped, "{:#?}", p.lines);
    let n = names(&p);
    let at = |x: &str| n.iter().position(|s| s == x).expect(x);
    assert!(at("publish") < at("upload_worker"), "{n:?}");
    let buckets: Vec<&str> = p
        .steps
        .iter()
        .filter_map(|s| match s {
            HostStep::Space(Step::CreateBucket { name, .. }) => Some(name.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(buckets, ["example-site", "example-mail"]);
    assert!(p.steps.iter().all(|s| match s {
        HostStep::Space(s) => stage_of(s) == Stage::Preview,
        _ => true,
    }));
    assert_eq!(p.stage, Some(Stage::Preview));
    // The same inputs, the same digest; another bundle or stage, another.
    let w = World::new();
    assert_eq!(
        p.digest,
        w.plan(Carries::Lender, Some(Stage::Preview), "bundle-1")
            .digest
    );
    assert_ne!(
        p.digest,
        w.plan(Carries::Lender, Some(Stage::Preview), "bundle-2")
            .digest
    );
    assert_ne!(
        p.digest,
        w.plan(Carries::Lender, Some(Stage::Domains), "bundle-1")
            .digest
    );
    let publishes = p
        .approval
        .subjects
        .0
        .iter()
        .filter(|s| s.to.capability == "site" && s.to.tool == "publish")
        .count();
    assert_eq!(publishes, 1);
}

#[test]
fn once_applied_the_plan_is_in_step_until_the_code_changes() {
    let mut w = World::new();
    let p = w.plan(Carries::Lender, Some(Stage::Preview), "bundle-1");
    w.apply(&p);
    let again = w.plan(Carries::Lender, Some(Stage::Preview), "bundle-1");
    assert_eq!(again.changes().count(), 0, "{:#?}", again.lines);
    assert!(again.approval.subjects.is_empty());

    let code = w.plan(Carries::Lender, Some(Stage::Preview), "bundle-2");
    let changes: Vec<&HostStep> = code.changes().collect();
    assert_eq!(changes.len(), 1, "{:#?}", code.lines);
    assert!(matches!(
        changes[0],
        HostStep::Space(Step::UploadWorker { replaces: true, .. })
    ));
}

#[test]
fn a_bucket_pigeon_did_not_make_stops_the_plan() {
    let mut w = World::new();
    w.account.buckets.push("example-mail".into());
    let p = w.plan(Carries::Lender, Some(Stage::Preview), "bundle-1");
    assert!(p.stopped);
    assert!(p.approval.subjects.is_empty());
}

#[test]
fn a_borrower_does_not_carry_a_zones_steps() {
    let p = World::new().plan(Carries::Borrower, None, "bundle-1");
    assert!(p.stopped);
    assert!(
        p.lines
            .iter()
            .any(|l| l.starts_with("stop: a borrower's host does not carry attach_domain")),
        "{:#?}",
        p.lines
    );
    assert!(p.approval.subjects.is_empty());
    assert!(unsupported(
        Carries::Borrower,
        &Step::AttachDomain {
            hostname: "example.test".into(),
            zone_id: "zone-a".into(),
            worker: "example".into(),
        }
    ));
    assert!(!unsupported(
        Carries::Borrower,
        &Step::EnableWorkersDev {
            name: "example".into()
        }
    ));
    assert!(!unsupported(
        Carries::Lender,
        &Step::AttachDomain {
            hostname: "example.test".into(),
            zone_id: "zone-a".into(),
            worker: "example".into(),
        }
    ));
}

#[test]
fn a_lease_table_is_written_until_it_is_the_records() {
    let w = World::new();
    let lending = |current: Option<&str>| Lending {
        bucket: "example-site".into(),
        key: "_pigeon/leases.json".into(),
        digest: "v1:aa".into(),
        hosts: vec![],
        current: current.map(str::to_owned),
        current_empty: false,
        key_bucket: "example-site".into(),
        key_key: "_pigeon/lend-key".into(),
        public: None,
    };
    // A table there with leases, and the record lends none: it is written empty.
    let p = w.plan_with(
        Carries::Lender,
        None,
        "bundle-1",
        Some(lending(Some("v1:bb"))),
    );
    let leases = p
        .steps
        .iter()
        .find_map(|s| match s {
            HostStep::Leases(l) => Some(l),
            _ => None,
        })
        .expect("a write");
    assert_eq!(leases.replaces.as_deref(), Some("v1:bb"));
    assert!(
        p.approval
            .subjects
            .0
            .iter()
            .any(|s| s.to.capability == "spaces.names" && s.to.tool == "leases")
    );
    let same = w.plan_with(
        Carries::Lender,
        None,
        "bundle-1",
        Some(lending(Some("v1:aa"))),
    );
    assert!(
        same.steps
            .iter()
            .any(|s| matches!(s, HostStep::LeasesWritten { .. }))
    );
    // No table and nothing lent: no step.
    let none = w.plan_with(Carries::Lender, None, "bundle-1", Some(lending(None)));
    assert!(
        !none
            .steps
            .iter()
            .any(|s| matches!(s, HostStep::Leases(_) | HostStep::LeasesWritten { .. }))
    );
}

#[test]
fn a_site_with_no_build_is_refused() {
    let r = record();
    let w = World::new();
    let e = make(&Made {
        host: "host-a",
        carries: Carries::Lender,
        record: &r,
        resolved: &resolved(&r),
        peers: vec![],
        account: &w.account,
        ledger: &w.ledger,
        uploads: &w.uploads,
        published: None,
        mail_bucket: "example-mail",
        site: None,
        bundle: None,
        lending: None,
        stage: None,
        today: Day(20_791),
        notes: vec![],
    })
    .expect_err("refused");
    assert_eq!(
        e.codes()
            .into_iter()
            .map(|c| c.to_string())
            .collect::<Vec<_>>(),
        ["spaces.plan.host"]
    );
}
