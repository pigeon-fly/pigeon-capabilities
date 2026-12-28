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
        bucket: None,
    }
}

struct World {
    account: Account,
    ledger: Ledger,
    uploads: BTreeMap<String, String>,
    published: Option<Manifest>,
    copies: Vec<String>,
}

impl World {
    fn new() -> Self {
        World {
            account: account(),
            ledger: Ledger::default(),
            uploads: BTreeMap::new(),
            published: None,
            copies: vec![],
        }
    }

    fn plan(&self, carries: Carries, stage: Option<Stage>, bundle: &str) -> HostPlan {
        self.plan_with(carries, stage, bundle, None, None)
    }

    fn plan_with(
        &self,
        carries: Carries,
        stage: Option<Stage>,
        bundle: &str,
        lending: Option<Lending>,
        trusting: Option<Trusting>,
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
            buckets: vec!["example-mail".into()],
            lock: None,
            executor: None,
            importer: None,
            transcoder: None,
            tidy: None,
            imports: Default::default(),
            site: Some(&site),
            bundle: Some(bundle.into()),
            lending,
            trusting,
            stage,
            today: Day(20_791),
            notes: vec![],
            copies: self.copies.clone(),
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
                                migration_tag: None,
                                name: name.clone(),
                                workers_dev: false,
                            });
                            self.uploads
                                .insert(name.clone(), p.bundle.clone().unwrap_or_default());
                        }
                        _ => {}
                    }
                }
                HostStep::Publish(p) => {
                    self.published = Some(Manifest {
                        bucket: Some(p.bucket.clone()),
                        ..built()
                    })
                }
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
fn a_site_moved_to_another_bucket_is_published_whole() {
    let puts = |bucket: Option<&str>| {
        let mut w = World::new();
        w.published = Some(Manifest {
            bucket: bucket.map(str::to_owned),
            ..built()
        });
        let p = w.plan(Carries::Lender, Some(Stage::Preview), "bundle-1");
        p.steps.iter().find_map(|s| match s {
            HostStep::Publish(p) => Some(p.put.len()),
            HostStep::Published { .. } => Some(0),
            _ => None,
        })
    };
    // Published to the site's bucket: nothing to put.
    assert_eq!(puts(Some("example-site")), Some(0));
    // Published elsewhere, or kept before hosts said where: every object.
    assert_eq!(puts(Some("example-gated")), Some(2));
    assert_eq!(puts(None), Some(2));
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
fn a_borrower_with_a_zone_carries_its_zones_steps() {
    let p = World::new().plan(Carries::BorrowerWithZone, None, "bundle-1");
    assert!(
        p.lines.iter().all(|l| !l.contains("does not carry")),
        "{:#?}",
        p.lines
    );
    assert!(
        p.lines.iter().any(|l| l.starts_with("serve ")),
        "{:#?}",
        p.lines
    );
    // What a lender does not carry, it does not carry either.
    assert!(unsupported(
        Carries::BorrowerWithZone,
        &Step::RemoveClient {
            redirect_uri: "https://example.test/cb".into(),
            client_id: "c".into()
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
        None,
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
        None,
    );
    assert!(
        same.steps
            .iter()
            .any(|s| matches!(s, HostStep::LeasesWritten { .. }))
    );
    // No table and nothing lent: no step.
    let none = w.plan_with(Carries::Lender, None, "bundle-1", Some(lending(None)), None);
    assert!(
        !none
            .steps
            .iter()
            .any(|s| matches!(s, HostStep::Leases(_) | HostStep::LeasesWritten { .. }))
    );
}

#[test]
fn a_trust_key_is_made_once_and_then_shown() {
    let w = World::new();
    let trusting = |public: Option<&str>| Trusting {
        bucket: "example-data".into(),
        key: "_pigeon/trust-key.pub".into(),
        public: public.map(str::to_owned),
    };
    let p = w.plan_with(
        Carries::Lender,
        None,
        "bundle-1",
        None,
        Some(trusting(None)),
    );
    assert!(!p.stopped, "{:#?}", p.lines);
    let n = names(&p);
    let (make, upload) = (
        p.steps
            .iter()
            .position(|s| matches!(s, HostStep::TrustKey { .. }))
            .expect("the key is made"),
        n.iter()
            .position(|s| s == "upload_worker")
            .expect("an upload"),
    );
    assert!(
        upload < make,
        "the Worker is there before its secret: {n:?}"
    );
    match &p.steps[make] {
        HostStep::TrustKey {
            worker,
            bucket,
            key,
        } => {
            assert_eq!(bucket, "example-data");
            assert_eq!(key, "_pigeon/trust-key.pub");
            assert!(!worker.is_empty());
        }
        other => panic!("{other:?}"),
    }
    assert!(
        p.approval
            .subjects
            .0
            .iter()
            .any(|s| s.to.capability == "spaces.federation" && s.to.tool == "trust-key")
    );

    let public = format!("BA{}", "A".repeat(85));
    let made = w.plan_with(
        Carries::Lender,
        None,
        "bundle-1",
        None,
        Some(trusting(Some(&public))),
    );
    let shown = made
        .steps
        .iter()
        .find_map(|s| match s {
            HostStep::TrustKeyMade { kid, public } => Some((kid.clone(), public.clone())),
            _ => None,
        })
        .expect("shown");
    assert_eq!(shown, (pigeon_spaces::trust::key_id(&public), public));
    assert!(
        !made
            .steps
            .iter()
            .any(|s| matches!(s, HostStep::TrustKey { .. }))
    );

    let none = w.plan(Carries::Lender, None, "bundle-1");
    assert!(
        !none
            .steps
            .iter()
            .any(|s| matches!(s, HostStep::TrustKey { .. } | HostStep::TrustKeyMade { .. }))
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
        buckets: vec!["example-mail".into()],
        lock: None,
        executor: None,
        importer: None,
        transcoder: None,
        tidy: None,
        imports: Default::default(),
        site: None,
        bundle: None,
        lending: None,
        trusting: None,
        stage: None,
        today: Day(20_791),
        notes: vec![],
        copies: vec![],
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

mod run {
    use super::*;
    use crate::host::run::*;

    #[test]
    fn an_approval_runs_only_its_digest_and_never_a_stopped_plan() {
        let p = World::new().plan(Carries::Lender, Some(Stage::Preview), "bundle-1");
        let approved = |digest: &str| Authorization::Approved {
            proposal: "p-1".into(),
            digest: digest.into(),
            person: "owner".into(),
        };
        assert!(approved(&p.digest).check(&p).is_ok());
        assert!(approved("v1:other").check(&p).is_err());
        assert!(Authorization::Bootstrap.check(&p).is_ok());
        assert_eq!(
            Authorization::Bootstrap.words("the long-lived key"),
            "bootstrap, on the long-lived key"
        );
        assert_eq!(
            serde_json::to_value(approved("d")).unwrap(),
            json!({"kind": "approved", "proposal": "p-1", "digest": "d", "person": "owner"})
        );

        assert!(check_approved(&p.digest, &p).is_ok());
        let e = check_approved("v1:other", &p).expect_err("changed");
        assert!(e.to_string().contains("the plan changed"), "{e}");
        let mut w = World::new();
        w.account.buckets.push("example-mail".into());
        let stopped = w.plan(Carries::Lender, Some(Stage::Preview), "bundle-1");
        let e = check_approved(&stopped.digest, &stopped).expect_err("stopped");
        assert!(e.to_string().contains("the plan is stopped: stop:"), "{e}");
    }

    #[test]
    fn the_running_workers_own_upload_goes_last() {
        let p = World::new().plan(Carries::Lender, None, "bundle-1");
        let name = |s: &HostStep| match s {
            HostStep::Space(s) => s.name().to_owned(),
            other => other.kind().to_owned(),
        };
        let planned: Vec<String> = p.changes().map(name).collect();
        let as_is: Vec<String> = in_order(&p, None).into_iter().map(name).collect();
        assert_eq!(planned, as_is);
        let own: Vec<String> = in_order(&p, Some("example"))
            .into_iter()
            .map(name)
            .collect();
        assert_eq!(own.last().map(String::as_str), Some("upload_worker"));
        assert_eq!(own.len(), planned.len());
        assert_ne!(planned.last(), own.last(), "{planned:?}");
    }

    #[test]
    fn a_bundle_loads_only_as_its_files_and_digest() {
        let js = b"export default {}".to_vec();
        let wasm = vec![0, 97, 115, 109];
        let modules = |names: [&str; 2]| BundleRef {
            digest: None,
            modules: names
                .iter()
                .zip([&js, &wasm])
                .map(|(n, b)| ModuleRef {
                    name: (*n).into(),
                    content_type: "x".into(),
                    sha256: pigeon_web::publish::sha256_hex(b),
                })
                .collect(),
        };
        let b = modules(["index.js", "index_bg.wasm"]);
        assert!(b.check_files().is_ok());
        assert!(
            modules(["index_bg.wasm", "index.js"])
                .check_files()
                .is_err()
        );
        let loaded = [
            ("index.js", js.as_slice()),
            ("index_bg.wasm", wasm.as_slice()),
        ];
        let plain = b.check_loaded(loaded, None).expect("digest");
        let forwarded = b
            .check_loaded(loaded, Some("someone@example.test"))
            .expect("digest");
        assert_ne!(plain, forwarded, "the forward destination is in the digest");
        assert!(plain.starts_with("sha256:"));
        let staged = BundleRef {
            digest: Some(plain.clone()),
            ..b.clone()
        };
        assert_eq!(staged.check_loaded(loaded, None), Ok(plain.clone()));
        assert!(staged.check_loaded(loaded, Some("x")).is_err());
        // Without a digest, the JSON is as it was without the field.
        assert!(serde_json::to_value(&b).unwrap().get("digest").is_none());
        assert!(check_staged(&b.modules[0].sha256, &js).is_ok());
        assert!(check_staged(&b.modules[0].sha256, &wasm).is_err());
    }
}

mod proposal {
    use super::*;
    use crate::host::proposal::*;

    #[test]
    fn the_account_is_the_hosts_for_a_home_record_else_the_records() {
        let home = record();
        assert_eq!(account_id(&home, ACCOUNT).unwrap(), ACCOUNT);
        assert!(account_id(&home, "").is_err());
        assert!(account_id(&home, "ABC").is_err());
        let mut linked = record();
        linked.account = pigeon_spaces::Account::Linked {
            account_id: Some(ACCOUNT.into()),
        };
        assert_eq!(account_id(&linked, " ").unwrap(), ACCOUNT);
    }

    #[test]
    fn inputs_read_strictly_and_a_plans_token_covers_its_space_changes() {
        let i: Inputs = serde_json::from_value(json!({"record": "r", "host": "h"})).unwrap();
        assert!(i.check().is_ok());
        assert!(
            serde_json::from_value::<Inputs>(json!({"record": "r", "host": "h", "x": 1})).is_err()
        );
        let mut bad = built();
        bad.objects
            .insert("_pigeon/x".into(), bad.objects["index.html"].clone());
        let i = Inputs {
            site: Some(bad),
            ..i
        };
        assert!(i.check().is_err());

        let p = World::new().plan(Carries::Lender, Some(Stage::Preview), "bundle-1");
        let steps = space_changes(&p);
        assert!(!steps.is_empty());
        assert_eq!(
            steps.len(),
            p.changes()
                .filter(|s| matches!(s, HostStep::Space(_)))
                .count()
        );
    }
}

/// The destinations a plan adds and removes.
fn destination_changes(p: &HostPlan) -> (Vec<String>, Vec<String>) {
    let (mut added, mut removed) = (vec![], vec![]);
    for s in &p.steps {
        match s {
            HostStep::Space(Step::AddDestination { email }) => added.push(email.clone()),
            HostStep::Space(Step::RemoveDestination { email }) => removed.push(email.clone()),
            _ => {}
        }
    }
    (added, removed)
}

#[test]
fn each_leases_copy_is_a_destination_added_verified_and_kept() {
    let mut w = World::new();
    w.copies = vec![
        " Copy-A@Example.org ".into(),
        "copy-b@example.net".into(),
        "copy-a@example.org".into(),
    ];
    let p = w.plan(Carries::Lender, None, "bundle-1");
    assert_eq!(
        destination_changes(&p),
        (
            vec![
                "copy-a@example.org".to_owned(),
                "copy-b@example.net".to_owned()
            ],
            vec![]
        )
    );
    let waits = p
        .steps
        .iter()
        .filter(|s| matches!(s, HostStep::Space(Step::Pending { what, .. }) if what == "forward destination"))
        .count();
    assert_eq!(waits, 2, "each waits until it is verified");

    // Added and verified: kept while a lease copies to it, removed once none does.
    w.apply(&p);
    for email in ["copy-a@example.org", "copy-b@example.net"] {
        w.account
            .destinations
            .push(crate::account::SeenDestination {
                email: email.into(),
                verified: true,
            });
    }
    let p = w.plan(Carries::Lender, None, "bundle-1");
    assert_eq!(destination_changes(&p), (vec![], vec![]));
    w.copies = vec!["copy-b@example.net".into()];
    let p = w.plan(Carries::Lender, None, "bundle-1");
    assert_eq!(
        destination_changes(&p),
        (vec![], vec!["copy-a@example.org".to_owned()])
    );
}

#[test]
fn a_copy_that_is_not_an_address_is_refused() {
    let mut w = World::new();
    w.copies = vec!["nobody".into()];
    let r = record();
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
        buckets: vec![],
        lock: None,
        executor: None,
        importer: None,
        transcoder: None,
        tidy: None,
        imports: Default::default(),
        site: Some(&built()),
        bundle: Some("bundle-1".into()),
        lending: None,
        trusting: None,
        stage: None,
        today: Day(20_791),
        notes: vec![],
        copies: w.copies.clone(),
    })
    .expect_err("refused");
    assert!(
        e.to_string().contains("not a forward destination address"),
        "{e}"
    );
}

/// The Worker's upload, with the account at `tag`, carrying the executor and, if `importer`,
/// the importer.
fn objects_at(tag: Option<&str>, importer: bool) -> Result<Step, Problems> {
    all_objects_at(tag, importer, false)
}

fn all_objects_at(tag: Option<&str>, importer: bool, transcoder: bool) -> Result<Step, Problems> {
    let mut w = World::new();
    w.ledger.workers.insert("example".into(), "made".into());
    if let Some(t) = tag {
        w.account.workers.push(SeenWorker {
            name: "example".into(),
            workers_dev: false,
            migration_tag: Some(t.into()),
        });
    }
    let r = record();
    let p = make(&Made {
        host: "host-a",
        carries: Carries::Lender,
        record: &r,
        resolved: &resolved(&r),
        peers: vec![],
        account: &w.account,
        ledger: &w.ledger,
        uploads: &w.uploads,
        published: None,
        buckets: vec![],
        lock: None,
        executor: Some("Executor".into()),
        importer: importer.then(|| "Importer".into()),
        transcoder: transcoder.then(starts),
        tidy: None,
        imports: Default::default(),
        site: Some(&built()),
        bundle: Some("bundle-1".into()),
        lending: None,
        trusting: None,
        stage: None,
        today: Day(20_791),
        notes: vec![],
        copies: vec![],
    })?;
    Ok(p.steps
        .iter()
        .find_map(|s| match s {
            HostStep::Space(st @ Step::UploadWorker { .. }) => Some(st.clone()),
            _ => None,
        })
        .expect("an upload"))
}

fn migrating(s: &Step) -> Vec<(String, String, bool)> {
    let Step::UploadWorker {
        executor,
        importer,
        transcoder,
        ..
    } = s
    else {
        unreachable!()
    };
    let transcoder = transcoder.as_ref().map(|t| &t.object);
    [executor.as_ref(), importer.as_deref(), transcoder]
        .into_iter()
        .flatten()
        .map(|x| (x.class.clone(), x.tag.clone(), x.migrate))
        .collect()
}

#[test]
fn the_importer_s_class_is_made_once_after_the_executor_s() {
    let t = |c: &str, tag: &str, m: bool| (c.to_owned(), tag.to_owned(), m);
    // From an empty account: both, in one upload.
    let fresh = objects_at(None, true).expect("plan");
    assert_eq!(
        migrating(&fresh),
        [t("Executor", "v1", true), t("Importer", "v2", true)]
    );
    assert!(
        fresh
            .line()
            .contains("making its importer's Durable Object Importer (migration v2)")
    );
    // At v1 (the executor's): the importer's alone.
    assert_eq!(
        migrating(&objects_at(Some("v1"), true).expect("plan")),
        [t("Executor", "v1", false), t("Importer", "v2", true)]
    );
    // At v2: neither again.
    assert_eq!(
        migrating(&objects_at(Some("v2"), true).expect("plan")),
        [t("Executor", "v1", false), t("Importer", "v2", false)]
    );
    // Without the importer: the executor alone, as before; at v2 it is not made again.
    assert_eq!(
        migrating(&objects_at(None, false).expect("plan")),
        [t("Executor", "v1", true)]
    );
    assert_eq!(
        migrating(&objects_at(Some("v2"), false).expect("plan")),
        [t("Executor", "v1", false)]
    );
    let Step::UploadWorker { importer, .. } = objects_at(Some("v1"), false).expect("plan") else {
        unreachable!()
    };
    assert!(importer.is_none());
}

fn starts() -> Starts {
    Starts {
        class: "Transcoder".into(),
        image: format!("pigeon-media@sha256:{}", "a".repeat(64)),
    }
}

#[test]
fn the_transcoder_s_class_is_made_once_after_the_importer_s_and_names_its_image() {
    let t = |c: &str, tag: &str, m: bool| (c.to_owned(), tag.to_owned(), m);
    let at = |tag| all_objects_at(tag, true, true).expect("plan");
    // A space that imports already is at v2: the transcoder's alone is made.
    let first = at(Some("v2"));
    assert_eq!(
        migrating(&first),
        [
            t("Executor", "v1", false),
            t("Importer", "v2", false),
            t("Transcoder", "v3", true)
        ]
    );
    assert!(
        first.line().ends_with(&format!(
            "making its transcoder's Durable Object Transcoder (migration v3), which starts the \
             container image pigeon-media@sha256:{}",
            "a".repeat(64)
        )),
        "{}",
        first.line()
    );
    // At v3: none again. From nothing: all three.
    assert!(migrating(&at(Some("v3"))).iter().all(|x| !x.2));
    assert!(migrating(&at(None)).iter().all(|x| x.2));
    // No longer selected: the classes stay made, and the step is as it was before.
    let dropped = objects_at(Some("v3"), true).expect("plan");
    assert!(migrating(&dropped).iter().all(|x| !x.2));
    let json = serde_json::to_value(&dropped).expect("json");
    assert!(json.get("transcoder").is_none(), "{json}");
    // Its runs step in the importer's object: without one it is refused.
    let e = all_objects_at(None, false, true).expect_err("refused");
    assert!(e.to_string().contains("rides beside the importer's"), "{e}");
}

#[test]
fn an_importer_without_an_executor_is_refused() {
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
        buckets: vec![],
        lock: None,
        executor: None,
        importer: Some("Importer".into()),
        transcoder: None,
        tidy: None,
        imports: Default::default(),
        site: Some(&built()),
        bundle: Some("bundle-1".into()),
        lending: None,
        trusting: None,
        stage: None,
        today: Day(20_791),
        notes: vec![],
        copies: vec![],
    })
    .expect_err("refused");
    assert!(e.to_string().contains("needs a console"), "{e}");
}

#[test]
fn migration_tags_hold_the_classes_made_before_them() {
    assert!(!at_least(None, EXECUTOR_TAG));
    assert!(at_least(Some("v1"), EXECUTOR_TAG));
    assert!(!at_least(Some("v1"), IMPORTER_TAG));
    assert!(at_least(Some("v2"), EXECUTOR_TAG));
    assert!(at_least(Some("v2"), IMPORTER_TAG));
    assert!(!at_least(Some("other"), EXECUTOR_TAG));
}

/// The plan of `World::new()`'s account holding `buckets`, `expiring` of them expiring, for a
/// space importing from `imports`.
fn imports_plan(buckets: &[&str], expiring: &[&str], imports: Imports) -> HostPlan {
    retiring_plan(buckets, expiring, &[], imports)
}

fn retiring_plan(buckets: &[&str], expiring: &[&str], made: &[&str], imports: Imports) -> HostPlan {
    let mut w = World::new();
    w.ledger
        .buckets
        .extend(made.iter().map(|b| (*b).to_owned()));
    w.account.buckets = buckets.iter().map(|b| (*b).to_owned()).collect();
    w.account.expiring = expiring.iter().map(|b| (*b).to_owned()).collect();
    let r = record();
    make(&Made {
        host: "host-a",
        carries: Carries::Lender,
        record: &r,
        resolved: &resolved(&r),
        peers: vec![],
        account: &w.account,
        ledger: &w.ledger,
        uploads: &w.uploads,
        published: None,
        buckets: vec![],
        lock: None,
        executor: None,
        importer: None,
        transcoder: None,
        tidy: None,
        imports,
        site: Some(&built()),
        bundle: Some("bundle-1".into()),
        lending: None,
        trusting: None,
        stage: None,
        today: Day(20_791),
        notes: vec![],
        copies: vec![],
    })
    .expect("a plan")
}

fn space_steps(p: &HostPlan) -> Vec<Step> {
    p.steps
        .iter()
        .filter_map(|s| match s {
            HostStep::Space(st) => Some(st.clone()),
            _ => None,
        })
        .collect()
}

fn bound(p: &HostPlan) -> Vec<String> {
    space_steps(p)
        .into_iter()
        .find_map(|s| match s {
            Step::UploadWorker { imported, .. } => Some(imported),
            _ => None,
        })
        .expect("an upload")
}

/// S5: an imported bucket, the account's already, is bound to the Worker in order (as
/// `IMPORTED_0`, the runtime's binding of the first) and never made; one the account does not
/// hold stops the plan.
#[test]
fn an_imported_bucket_is_bound_and_never_made() {
    let imports = Imports {
        bound: vec!["old-archive".into()],
        expiring: vec![],
        retiring: vec![],
    };
    let p = imports_plan(&["old-archive"], &[], imports.clone());
    assert_eq!(bound(&p), ["old-archive"]);
    let steps = space_steps(&p);
    assert!(steps.contains(&Step::Ok {
        what: "imported bucket".into(),
        name: "old-archive".into()
    }));
    assert!(
        !steps
            .iter()
            .any(|s| matches!(s, Step::CreateBucket { name, .. } if name == "old-archive"))
    );
    let line = steps
        .iter()
        .find(|s| matches!(s, Step::UploadWorker { .. }))
        .unwrap()
        .line();
    assert!(line.contains("never served"), "{line}");
    let p = imports_plan(&[], &[], imports);
    assert!(
        space_steps(&p)
            .iter()
            .any(|s| matches!(s, Step::Blocked { why } if why.contains("not in the account")))
    );
}

/// S5: an imported bucket is removed in two proposals. The first, with it in `imported` and
/// `expiring`, still binds it and gives it a rule expiring every object (then as it should be).
/// The second, with it in `expiring` only, uploads the Worker without it, then deletes it once
/// the rule is seen (after the upload); before the rule it stops; once gone it is done.
#[test]
fn an_imported_bucket_is_removed_in_two_proposals() {
    let first = Imports {
        bound: vec!["old-archive".into()],
        expiring: vec!["old-archive".into()],
        retiring: vec![],
    };
    let p = imports_plan(&["old-archive"], &[], first.clone());
    assert_eq!(bound(&p), ["old-archive"]);
    let steps = space_steps(&p);
    let expire = Step::ExpireBucket {
        name: "old-archive".into(),
    };
    assert!(steps.contains(&expire));
    assert_eq!(expire.observes(), ["lifecycle:old-archive"]);
    assert!(!expire.creates(), "a destructive step: never a delegate's");
    assert!(!steps.iter().any(|s| matches!(s, Step::DeleteBucket { .. })));
    let p = imports_plan(&["old-archive"], &["old-archive"], first);
    assert!(space_steps(&p).contains(&Step::Ok {
        what: "bucket expiry".into(),
        name: "old-archive".into()
    }));

    let second = Imports {
        bound: vec![],
        expiring: vec!["old-archive".into()],
        retiring: vec![],
    };
    let p = imports_plan(&["old-archive"], &["old-archive"], second.clone());
    assert!(bound(&p).is_empty(), "unbound");
    let steps = space_steps(&p);
    let upload = steps
        .iter()
        .position(|s| matches!(s, Step::UploadWorker { .. }))
        .unwrap();
    let delete = steps
        .iter()
        .position(|s| matches!(s, Step::DeleteBucket { name } if name == "old-archive"))
        .expect("deleted");
    assert!(upload < delete, "unbound before it is deleted");
    let p = imports_plan(&["old-archive"], &[], second.clone());
    assert!(space_steps(&p).iter().any(
        |s| matches!(s, Step::Blocked { why } if why.contains("only once its objects expire"))
    ));
    let p = imports_plan(&[], &[], second);
    assert!(space_steps(&p).contains(&Step::Ok {
        what: "deleted bucket".into(),
        name: "old-archive".into()
    }));
}

/// plan.md W, rollout 5: a bucket the space made and no longer binds is deleted in two proposals, as an
/// imported one is: a rule that expires every object, then, once the rule is seen, the delete.
/// It is no longer kept, and once gone it is done. One the space did not make is never deleted.
#[test]
fn a_bucket_the_space_made_is_retired_in_two_proposals() {
    let retiring = Imports {
        bound: vec![],
        expiring: vec![],
        retiring: vec!["host-a-gated-site".into()],
    };
    let kept = |p: &HostPlan| {
        space_steps(p)
            .iter()
            .any(|s| matches!(s, Step::Keep { what, name, .. } if what == "bucket" && name == "host-a-gated-site"))
    };
    // Before: made, unbound, kept.
    let p = retiring_plan(
        &["host-a-gated-site"],
        &[],
        &["host-a-gated-site"],
        Imports::default(),
    );
    assert!(kept(&p), "{:#?}", p.lines);

    let p = retiring_plan(
        &["host-a-gated-site"],
        &[],
        &["host-a-gated-site"],
        retiring.clone(),
    );
    let steps = space_steps(&p);
    assert!(!kept(&p), "{:#?}", p.lines);
    assert!(steps.contains(&Step::ExpireBucket {
        name: "host-a-gated-site".into()
    }));
    assert!(!steps.iter().any(|s| matches!(s, Step::DeleteBucket { .. })));
    assert!(bound(&p).is_empty());

    let p = retiring_plan(
        &["host-a-gated-site"],
        &["host-a-gated-site"],
        &["host-a-gated-site"],
        retiring.clone(),
    );
    let steps = space_steps(&p);
    assert!(steps.contains(&Step::DeleteBucket {
        name: "host-a-gated-site".into()
    }));
    assert!(!steps.iter().any(|s| matches!(s, Step::ExpireBucket { .. })));

    let p = retiring_plan(&[], &[], &["host-a-gated-site"], retiring.clone());
    assert!(space_steps(&p).contains(&Step::Ok {
        what: "deleted bucket".into(),
        name: "host-a-gated-site".into()
    }));

    // Not the space's: blocked, never expired.
    let p = retiring_plan(&["host-a-gated-site"], &[], &[], retiring);
    let steps = space_steps(&p);
    assert!(
        steps
            .iter()
            .any(|s| matches!(s, Step::Blocked { why } if why.contains("not one this space made")))
    );
    assert!(!steps.iter().any(|s| matches!(s, Step::ExpireBucket { .. })));
}

/// plan.md W, rollout 5: a deleted bucket leaves the ledger.
#[test]
fn a_deleted_bucket_leaves_the_ledger() {
    let mut l = crate::Ledger::default();
    l.buckets.push("host-a-gated-site".into());
    let l = l.after(&Step::DeleteBucket {
        name: "host-a-gated-site".into(),
    });
    assert!(l.buckets.is_empty());
}
