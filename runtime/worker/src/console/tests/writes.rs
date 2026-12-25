//! Capability writes as proposals (plan.md B3), on the console's fakes: a `buckets.hydrate`
//! start proposed, approved with the owner's passkey and handed on exactly once; one that is
//! expired, stale, refused or no longer carried never is; proposals kept before still read.

use base64::Engine as _;
use pigeon_buckets_hydrate::{DestSpec, JobSpec, SourceSpec};
use pigeon_kit::address::Address;
use pigeon_kit::change::{Observed, Subject};
use pigeon_runtime_transport::console::{WRITE_PATH, WriteSubmission};
use sha2::Digest as _;

use super::super::writes::{RUNS, import_start::Queued, run_key};
use super::*;
use crate::store::update;

const ORIGIN: &str = "https://rough-pear.example.test";

/// The console carrying `buckets.hydrate`, as runtime 0.6.0 makes it.
pub(super) fn import_config() -> Config {
    let mut cfg = config();
    if !cfg
        .offer
        .entries
        .iter()
        .any(|e| e.declaration.name == pigeon_buckets_hydrate::NAME)
    {
        cfg.offer.entries.push(pigeon_kit::declare::Offered::new(
            pigeon_buckets_hydrate::declaration(),
            pigeon_kit::declare::Placement::Inline,
        ));
    }
    cfg
}

/// A console whose runtime does not carry `buckets.hydrate`, as one before 0.6.0.
fn without_import() -> Config {
    let mut cfg = config();
    cfg.offer
        .entries
        .retain(|e| e.declaration.name != pigeon_buckets_hydrate::NAME);
    cfg
}

pub(super) fn job(run: &str) -> JobSpec {
    JobSpec {
        run: run.into(),
        space: "rough-pear".into(),
        source: s3_source(),
        dest: DestSpec {
            endpoint: format!("https://{ACCOUNT}.r2.cloudflarestorage.com"),
            bucket: "rough-pear-content".into(),
        },
        max_minutes: Some(60),
        ..JobSpec::default()
    }
}

fn s3_source() -> SourceSpec {
    serde_json::from_value(json!({
        "kind": "s3",
        "account": "backblaze:home-a",
        "endpoint": "https://s3.us-west-004.example.test",
        "region": "us-west-004",
        "bucket": "photos-a",
        "prefix": "",
    }))
    .unwrap()
}

pub(super) fn start(job: &JobSpec) -> Subject {
    Subject::typed(Address::new(&job.space, "buckets.hydrate", "start"), job).unwrap()
}

fn body_of(subject: Subject) -> Vec<u8> {
    serde_json::to_vec(&WriteSubmission {
        subject,
        reason: "copy the photos".into(),
        also: Vec::new(),
    })
    .unwrap()
}

pub(super) fn json_of(r: Option<Reply>) -> (u16, Value) {
    match r {
        Some(Reply::Json { status, body, .. }) => (status, body),
        other => panic!("not JSON: {other:?}"),
    }
}

/// Proposes `subject` with a proposer key, each proposal at its own request's randomness.
pub(super) fn propose(console: &Console<'_, Memory, Api>, subject: Subject) -> (u16, Value) {
    static N: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(100);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let body = body_of(subject);
    json_of(block(console.route(
        &Who::Proposer { id: "cli".into() },
        &proposer_post(WRITE_PATH, &body),
        &Env {
            now_ms: NOW,
            entropy: [n; 32],
        },
    )))
}

/// The owner of rough-pear, signed in, with a passkey: what the browser would answer.
pub(super) struct Owner {
    key: p256::ecdsa::SigningKey,
}

impl Owner {
    pub(super) fn enrol(state: &Memory) -> Owner {
        let key = p256::ecdsa::SigningKey::from_slice(&[5; 32]).unwrap();
        let point = key.verifying_key().to_encoded_point(false);
        let b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD;
        let credential = pigeon_identity_passkeys::Credential {
            id: "cred-a".into(),
            person: "owner".into(),
            rp_id: "rough-pear.example.test".into(),
            point: b64.encode(point.as_bytes()),
            sign_count: 0,
            origin: ORIGIN.into(),
        };
        block(put_json(
            state,
            &at::passkey(&host::hash("cred-a")),
            &host::Stored {
                credential,
                added_ms: NOW,
                how: "enrolment".into(),
            },
        ))
        .unwrap();
        Owner { key }
    }

    pub(super) fn answer(&self, options: &Value, count: u32) -> Value {
        use p256::ecdsa::signature::Signer;
        let b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD;
        let challenge = options["challenge"].as_str().expect("a challenge");
        let client = serde_json::to_vec(&json!({
            "type": "webauthn.get", "challenge": challenge, "origin": ORIGIN,
        }))
        .unwrap();
        let mut data = sha2::Sha256::digest(b"rough-pear.example.test").to_vec();
        data.push(0x05);
        data.extend_from_slice(&count.to_be_bytes());
        let mut signed = data.clone();
        signed.extend_from_slice(&sha2::Sha256::digest(&client));
        let sig: p256::ecdsa::Signature = self.key.sign(&signed);
        json!({
            "id": "cred-a",
            "clientDataJSON": b64.encode(&client),
            "authenticatorData": b64.encode(&data),
            "signature": b64.encode(sig.to_der().as_bytes()),
        })
    }

    /// Approves proposal `id` on `console` with this passkey (signed `count`), at `env`.
    pub(super) fn approve(
        &self,
        console: &Console<'_, Memory, Api>,
        id: &str,
        count: u32,
        env: &Env,
    ) -> (u16, Value) {
        let who = Who::Owner(owner_session());
        let cfg = console.cfg;
        let body = serde_json::to_vec(&json!({"id": id})).unwrap();
        let (status, options) = json_of(block(console.route(
            &who,
            &post(cfg, "/_pigeon/console/approve/begin", &body),
            env,
        )));
        assert_eq!(status, 200, "{options}");
        let body =
            serde_json::to_vec(&json!({"id": id, "assertion": self.answer(&options, count)}))
                .unwrap();
        json_of(block(console.route(
            &who,
            &post(cfg, "/_pigeon/console/approve/finish", &body),
            env,
        )))
    }
}

pub(super) fn kept(site: &Memory, id: &str) -> Proposal {
    block(get_json::<_, Proposal>(site, &at::proposal(id)))
        .unwrap()
        .unwrap()
        .0
}

fn runs(site: &Memory) -> Vec<String> {
    site.objects
        .borrow()
        .keys()
        .filter(|k| k.starts_with(RUNS))
        .cloned()
        .collect()
}

pub(super) fn at_min(min: i64) -> Env {
    Env {
        now_ms: NOW + min * 60_000,
        entropy: [min as u8 + 9; 32],
    }
}

#[test]
fn an_approved_start_is_handed_on_once_and_audited() {
    let cfg = import_config();
    let (site, mail, api, audit) = (
        Memory::default(),
        Memory::default(),
        Api::default(),
        Memory::default(),
    );
    let console = Console {
        audit: Some(&audit),
        ..Console::new(&cfg, &site, &mail, &api)
    };
    let owner = Owner::enrol(&site);

    // Proposed: its card's lines, the write as its first kind, waiting.
    let (status, answer) = propose(&console, start(&job("run-1")));
    assert_eq!(status, 200, "{answer}");
    let id = answer["id"].as_str().unwrap().to_owned();
    assert_eq!(answer["write"], "buckets.hydrate.start");
    let p = kept(&site, &id);
    assert_eq!(p.status, Status::Pending);
    assert_eq!(p.kinds[0], "buckets.hydrate.start");
    assert_eq!(p.kinds.len(), p.lines.len());
    assert!(p.lines[1].starts_with("it creates, "), "{:?}", p.lines);
    assert!(p.lines.iter().any(|l| l == "run = run-1"), "{:?}", p.lines);
    assert_eq!(
        p.lines.last().unwrap(),
        "approved by the owner of rough-pear"
    );
    let a = p.write.clone().unwrap();
    assert_eq!(p.digest, a.digest.to_string());
    assert_eq!(p.expires_ms, NOW + PROPOSAL_TTL_MS);
    assert!(p.inputs.record.is_empty() && p.inputs.bundle.is_none());

    // The status lists it with its write, as `pigeon status` reads it.
    let mut req = post(&cfg, STATUS, b"");
    req.method = "GET";
    let (_, st) = json_of(block(console.route(
        &Who::Proposer { id: "cli".into() },
        &req,
        &env(),
    )));
    assert_eq!(st["proposals"][0]["write"], "buckets.hydrate.start");
    assert_eq!(st["proposals"][0]["word"], "waiting");
    assert!(
        st["features"]
            .as_array()
            .unwrap()
            .contains(&json!("writes"))
    );

    // Approved with the passkey, bound to the approval's digest; queued for the executor.
    let (status, answer) = owner.approve(&console, &id, 1, &env());
    assert_eq!(status, 200, "{answer}");
    assert_eq!(console.take_queued(), vec![id.clone()]);
    let p = kept(&site, &id);
    assert_eq!(p.status, Status::Approved);
    assert_eq!(
        p.approval.as_ref().unwrap().binding,
        console.binding("owner", &p).0
    );
    assert_eq!(
        p.write.as_ref().unwrap().state,
        pigeon_approvals::State::Approved
    );
    assert!(runs(&site).is_empty(), "nothing runs before the executor");

    // The executor's alarm: checked again and handed on, once.
    let said = block(console.alarm(&at_min(1), std::slice::from_ref(&id)));
    assert!(
        said.iter().any(|l| l == &format!("proposal {id}: Applied")),
        "{said:?}"
    );
    assert_eq!(runs(&site), vec![run_key("run-1")]);
    // The `Importer` is ordered to start it once the alarm is done.
    assert_eq!(
        console.take_orders(),
        vec![super::super::imports::Order::Start {
            run: "run-1".into()
        }]
    );
    let (q, _) = block(get_json::<_, Queued>(&site, &run_key("run-1")))
        .unwrap()
        .unwrap();
    assert_eq!(q.status, "queued");
    assert_eq!(q.proposal, id);
    assert_eq!(q.job, job("run-1"));
    assert_eq!(q.budget.minutes, Some(60));
    assert_eq!((q.budget.writes, q.budget.bytes), (None, None));
    assert_eq!(q.approved_by, "owner");
    assert_eq!(q.subject, start(&job("run-1")).digest().to_string());
    let p = kept(&site, &id);
    assert_eq!(p.status, Status::Applied);
    let o = p.outcome.clone().unwrap();
    assert_eq!(o.reason.as_deref(), Some("queued for Importer: run run-1"));
    let a = p.write.clone().unwrap();
    assert_eq!(a.state, pigeon_approvals::State::Executed);
    assert_eq!(
        a.run.as_ref().map(|r| r.status),
        Some(pigeon_approvals::RunStatus::Done)
    );

    // The alarm again, and the cron: nothing runs twice.
    let said = block(console.alarm(&at_min(2), std::slice::from_ref(&id)));
    assert!(
        said.iter()
            .any(|l| l == &format!("proposal {id}: not approved; left")),
        "{said:?}"
    );
    block(put_json(&site, keys::LOCK, &Lock::default())).unwrap();
    block(console.scheduled(&at_min(3)));
    assert_eq!(runs(&site), vec![run_key("run-1")]);
    assert!(console.take_orders().is_empty(), "ordered once");
    let (again, _) = block(get_json::<_, Queued>(&site, &run_key("run-1")))
        .unwrap()
        .unwrap();
    assert_eq!(again, q);
    // A decision and a run, audited.
    let records: Vec<Value> = audit
        .objects
        .borrow()
        .values()
        .map(|(b, ..)| serde_json::from_slice(b).unwrap())
        .collect();
    let kinds: Vec<&str> = records.iter().filter_map(|r| r["kind"].as_str()).collect();
    assert!(
        kinds.contains(&"decision") && kinds.contains(&"run"),
        "{kinds:?}"
    );
}

#[test]
fn an_expired_stale_refused_or_uncarried_start_never_runs() {
    let cfg = import_config();
    let plain = without_import();
    let (site, mail, api) = (Memory::default(), Memory::default(), Api::default());
    let console = Console::new(&cfg, &site, &mail, &api);
    let owner = Owner::enrol(&site);
    let mut count = 0;
    let mut approved = |run: &str| {
        let (status, answer) = propose(&console, start(&job(run)));
        assert_eq!(status, 200, "{answer}");
        let id = answer["id"].as_str().unwrap().to_owned();
        count += 1;
        let (status, answer) = owner.approve(&console, &id, count, &env());
        assert_eq!(status, 200, "{answer}");
        id
    };

    // Expired: approved, then not run within its ten minutes.
    let expired = approved("run-expired");
    block(console.alarm(&at_min(11), std::slice::from_ref(&expired)));
    let p = kept(&site, &expired);
    assert_eq!(p.status, Status::Refused);
    assert!(
        p.outcome
            .unwrap()
            .reason
            .unwrap()
            .contains("approval.expired"),
        "refused as expired"
    );
    assert_eq!(p.write.unwrap().state, pigeon_approvals::State::Expired);

    // No longer carried: the Worker that runs it does not carry buckets.hydrate.
    let uncarried = approved("run-uncarried");
    let without = Console::new(&plain, &site, &mail, &api);
    block(without.alarm(&at_min(1), std::slice::from_ref(&uncarried)));
    let p = kept(&site, &uncarried);
    assert_eq!(p.status, Status::Refused);
    assert!(
        p.outcome
            .unwrap()
            .reason
            .unwrap()
            .contains("approvals.unknown_write"),
        "refused as not carried"
    );

    // Stale: what its subject was proposed on is no longer so.
    let stale = approved("run-stale");
    block(update(&site, &at::proposal(&stale), |q: &mut Proposal| {
        let a = q.write.as_mut().unwrap();
        a.bundle.0[0].basis.push(Observed::new("source", "etag-1"));
        Ok(true)
    }))
    .unwrap();
    block(console.alarm(&at_min(1), std::slice::from_ref(&stale)));
    let p = kept(&site, &stale);
    assert_eq!(p.status, Status::Refused);
    assert_eq!(p.write.unwrap().state, pigeon_approvals::State::Stale);

    // Refused by the owner: never approved, never run.
    let (_, answer) = propose(&console, start(&job("run-rejected")));
    let rejected = answer["id"].as_str().unwrap().to_owned();
    let body = serde_json::to_vec(&json!({"id": rejected})).unwrap();
    let (status, _) = json_of(block(console.route(
        &Who::Owner(owner_session()),
        &post(&cfg, "/_pigeon/console/reject", &body),
        &env(),
    )));
    assert_eq!(status, 200);
    block(console.alarm(&at_min(1), std::slice::from_ref(&rejected)));
    let p = kept(&site, &rejected);
    assert_eq!(p.status, Status::Rejected);
    assert_eq!(p.write.unwrap().state, pigeon_approvals::State::Denied);

    // A run id starts once: a second approval of the same run is not handed on.
    let first = approved("run-twice");
    block(console.alarm(&at_min(1), std::slice::from_ref(&first)));
    assert_eq!(kept(&site, &first).status, Status::Applied);
    let second = approved("run-twice");
    block(console.alarm(&at_min(1), std::slice::from_ref(&second)));
    let p = kept(&site, &second);
    assert_eq!(p.status, Status::Failed);
    assert!(p.outcome.unwrap().reason.unwrap().contains("starts once"));

    assert_eq!(runs(&site), vec![run_key("run-twice")]);
}

#[test]
fn a_write_is_refused_when_proposed_unless_it_is_this_space_s_carried_and_checks() {
    let cfg = import_config();
    let plain = without_import();
    let (site, mail, api) = (Memory::default(), Memory::default(), Api::default());
    let console = Console::new(&cfg, &site, &mail, &api);

    let mut other = job("run-1");
    other.space = "home-a".into();
    let bad = job("Run 1");
    let stop = Subject::typed(
        Address::new("rough-pear", "buckets.hydrate", "stop"),
        &job("x"),
    )
    .unwrap();
    let mut basis = start(&job("run-1"));
    basis.basis.push(Observed::new("source", "etag-1"));
    for (subject, why) in [
        (start(&other), "for home-a"),
        (start(&bad), "the job"),
        (stop, "not a write this console runs"),
        (basis, "changed since it was proposed"),
    ] {
        let (status, answer) = propose(&console, subject);
        assert_eq!(status, 422, "{answer}");
        assert!(answer["error"].as_str().unwrap().contains(why), "{answer}");
    }
    let without = Console::new(&plain, &site, &mail, &api);
    let (status, answer) = propose(&without, start(&job("run-1")));
    assert_eq!(status, 422, "{answer}");
    assert!(
        answer["error"]
            .as_str()
            .unwrap()
            .contains("not a write this runtime carries")
    );
    assert!(site.objects.borrow().is_empty(), "nothing kept");

    // Through the owner's session too, and refused to the gate.
    let body = body_of(start(&job("run-1")));
    let (status, answer) = json_of(block(console.route(
        &Who::Owner(owner_session()),
        &post(&cfg, WRITE_PATH, &body),
        &env(),
    )));
    assert_eq!(status, 200, "{answer}");
    assert!(proposer_path(WRITE_PATH));
    assert!(block(console.route(&Who::Nobody, &post(&cfg, WRITE_PATH, &body), &env())).is_none());
}

/// A write's run that stopped after it was handed on is applied; one that stopped before is
/// failed, and is never handed on again.
#[test]
fn a_stopped_write_says_whether_it_was_handed_on() {
    let cfg = import_config();
    let (site, mail, api) = (Memory::default(), Memory::default(), Api::default());
    let console = Console::new(&cfg, &site, &mail, &api);
    let owner = Owner::enrol(&site);
    let approved = |run: &str, n: u32| {
        let (_, answer) = propose(&console, start(&job(run)));
        let id = answer["id"].as_str().unwrap().to_owned();
        let (status, _) = owner.approve(&console, &id, n, &env());
        assert_eq!(status, 200);
        id
    };
    // The first handed on; the second claimed, and the run cut short before it was handed
    // on. Both put back as running, as a run cut short leaves them.
    let ids = vec![approved("run-a", 1)];
    block(console.alarm(&at_min(1), &ids));
    let ids = vec![ids[0].clone(), approved("run-b", 2)];
    for id in &ids {
        block(update(&site, &at::proposal(id), |q: &mut Proposal| {
            let a = q.write.as_mut().unwrap();
            if a.run.is_none() {
                pigeon_approvals::executor::claim(a, &console.current(), NOW + 60_000).unwrap();
            }
            if let Some(r) = a.run.as_mut() {
                r.status = pigeon_approvals::RunStatus::Running;
                r.results.clear();
            }
            q.status = Status::Running;
            q.outcome = None;
            Ok(true)
        }))
        .unwrap();
    }
    let said = block(console.alarm(&at_min(2), &[]));
    assert_eq!(said.len(), 2, "{said:?}");
    assert_eq!(kept(&site, &ids[0]).status, Status::Applied);
    let p = kept(&site, &ids[1]);
    assert_eq!(p.status, Status::Failed);
    assert!(p.outcome.unwrap().reason.unwrap().contains("nothing ran"));
    assert_eq!(runs(&site), vec![run_key("run-a")]);
}

/// A host plan's proposal kept before writes existed reads, lists and approves as before.
#[test]
fn a_proposal_kept_before_writes_still_reads() {
    let cfg = config();
    let (site, mail, api) = (Memory::default(), Memory::default(), Api::default());
    let console = Console::new(&cfg, &site, &mail, &api);
    let old = json!({
        "id": "00ee", "created_ms": NOW, "expires_ms": NOW + 60_000, "status": "pending",
        "by": "cli",
        "inputs": {"record": RECORD, "host": SETTINGS, "site": null, "bundle": null},
        "digest": "v1:00", "lines": ["create bucket b"], "kinds": ["create"],
        "approval_bundle": "v1:00", "notes": [], "approval": null, "outcome": null,
    });
    block(site.put(
        &at::proposal("00ee"),
        serde_json::to_vec(&old).unwrap(),
        "application/json",
        None,
    ))
    .unwrap();
    let p = block(console.proposals()).unwrap().remove(0);
    assert!(p.write.is_none());
    assert_eq!(p.lines, ["create bucket b"]);
    let mut req = post(&cfg, STATUS, b"");
    req.method = "GET";
    let (_, st) = json_of(block(console.route(
        &Who::Proposer { id: "cli".into() },
        &req,
        &env(),
    )));
    assert_eq!(st["proposals"][0]["write"], Value::Null);
    // Its binding is the host plan's, as before writes.
    let plan = pigeon_identity_passkeys::write_digest(
        "apply",
        "owner",
        &json!({"space": "rough-pear", "proposal": "00ee"}),
        &json!({"plan": "v1:00", "approval": "v1:00"}),
        None,
    );
    assert_eq!(console.binding("owner", &p).0, plan.to_string());
    // Kept again, it is kept as it was.
    block(update(&site, &at::proposal("00ee"), |_: &mut Proposal| {
        Ok(true)
    }))
    .unwrap();
    let again: Value =
        serde_json::from_slice(&site.objects.borrow()[&at::proposal("00ee")].0).unwrap();
    assert!(again.get("write").is_none(), "{again}");
}

mod delegated;

/// A `buckets.import` start (S4): proposed, approved with the passkey, and kept by the alarm
/// for the executor's own driver: no `Importer` order, the executor woken.
#[test]
fn an_approved_import_start_is_kept_for_the_executor() {
    use crate::copy::{Kept, copy_key};
    let cfg = config();
    let (site, mail, api) = (Memory::default(), Memory::default(), Api::default());
    let console = Console::new(&cfg, &site, &mail, &api);
    let owner = Owner::enrol(&site);
    let job = pigeon_buckets_import::JobSpec {
        space: "rough-pear".into(),
        run: "20261213-import-photos-a-0a1b2c".into(),
        source: pigeon_buckets_import::SourceSpec {
            account: "backblaze:home-a".into(),
            endpoint: "https://s3.us-west-004.example.test".into(),
            region: Some("us-west-004".into()),
            bucket: "photos-a".into(),
            prefix: None,
        },
        bucket: "rough-pear-temp-photos-a-2026-12-13".into(),
        max_minutes: 60,
        retry_of: None,
    };
    let subject = pigeon_runtime_transport::copies::start_subject(&job).unwrap();
    let (status, answer) = propose(&console, subject.clone());
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["write"], "buckets.import.start");
    let id = answer["id"].as_str().unwrap().to_owned();
    let (status, answer) = owner.approve(&console, &id, 1, &env());
    assert_eq!(status, 200, "{answer}");
    assert_eq!(console.take_queued(), vec![id.clone()]);

    let said = block(console.alarm(&at_min(1), std::slice::from_ref(&id)));
    assert!(
        said.iter().any(|l| l == &format!("proposal {id}: Applied")),
        "{said:?}"
    );
    assert!(
        console.take_orders().is_empty(),
        "the Importer is not ordered"
    );
    assert!(console.take_wake_copies(), "the executor's driver is woken");
    assert!(runs(&site).is_empty());
    let (k, _) = block(get_json::<_, Kept>(&site, &copy_key(&job.run)))
        .unwrap()
        .unwrap();
    assert_eq!(
        (k.status.as_str(), k.proposal.as_str()),
        ("queued", id.as_str())
    );
    assert_eq!(k.job, job);
    assert_eq!(k.approved_by, "owner");
    assert_eq!(k.subject, subject.digest().to_string());
    assert_eq!(k.wake_ms, Some(NOW + 60_000));
    let o = kept(&site, &id).outcome.unwrap();
    assert_eq!(
        o.reason.as_deref(),
        Some("queued for Executor: run 20261213-import-photos-a-0a1b2c")
    );

    // A start for another space's bucket is refused when proposed.
    let mut other = job.clone();
    other.bucket = "rough-pear-content".into();
    let (status, answer) = propose(
        &console,
        pigeon_runtime_transport::copies::start_subject(&other).unwrap(),
    );
    assert_ne!(status, 200, "{answer}");
}

/// 0.21.0: a `buckets.hydrate.tree` approved with the passkey is kept for the `Importer`, which
/// is ordered to write it once; proposed for another space, it is refused.
#[test]
fn an_approved_tree_is_kept_for_the_importer_and_ordered_once() {
    use super::super::writes::{tree_task_key, tree_write::TreeTask};
    let cfg = import_config();
    let (site, mail, api) = (Memory::default(), Memory::default(), Api::default());
    let console = Console::new(&cfg, &site, &mail, &api);
    let owner = Owner::enrol(&site);
    let tree = |space: &str| {
        Subject::typed(
            Address::new(space, "buckets.hydrate", "tree"),
            &json!({"space": space, "run": "run-1"}),
        )
        .unwrap()
    };
    let (status, answer) = propose(&console, tree("rough-pear"));
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["write"], "buckets.hydrate.tree");
    let id = answer["id"].as_str().unwrap().to_owned();
    let (status, answer) = owner.approve(&console, &id, 1, &env());
    assert_eq!(status, 200, "{answer}");
    let said = block(console.alarm(&at_min(1), std::slice::from_ref(&id)));
    assert!(
        said.iter().any(|l| l == &format!("proposal {id}: Applied")),
        "{said:?}"
    );
    assert_eq!(
        console.take_orders(),
        vec![super::super::imports::Order::Tree {
            run: "run-1".into()
        }]
    );
    let (t, _) = block(get_json::<_, TreeTask>(&site, &tree_task_key("run-1")))
        .unwrap()
        .unwrap();
    assert_eq!((t.status.as_str(), t.next, t.parts), ("queued", 0, 0));
    assert_eq!(t.proposal, id);
    assert_eq!(
        kept(&site, &id).outcome.unwrap().reason.as_deref(),
        Some("queued for Importer: run run-1's tree")
    );
    let said = block(console.alarm(&at_min(2), std::slice::from_ref(&id)));
    assert!(!said.iter().any(|l| l.ends_with("Applied")), "{said:?}");
    assert!(console.take_orders().is_empty(), "ordered once");
    // 0.21.1: the status shows it, and the executor orders it again once unmoved ten minutes.
    let (status, j) = json_of(block(console.route(
        &Who::Proposer { id: "cli".into() },
        &owner_get(&cfg, STATUS, ""),
        &env(),
    )));
    assert_eq!(status, 200, "{j}");
    assert_eq!(j["trees"][0]["run"], "run-1");
    assert_eq!(j["trees"][0]["status"], "queued");
    assert_eq!(j["trees"][0]["parts"], 0);
    assert!(j.get("importer").is_none(), "nothing noted yet");
    // 0.21.2: the `Importer`'s own notes, as it keeps them.
    let health = super::super::imports::Health {
        order: Some("/tree run-1".into()),
        order_ms: Some(t.queued_ms),
        order_said: Some("refused: boom".into()),
        error: Some("boom".into()),
        error_ms: Some(t.queued_ms),
        ..Default::default()
    };
    block(put_json(&site, super::super::imports::HEALTH_KEY, &health)).unwrap();
    let (_, j) = json_of(block(console.route(
        &Who::Proposer { id: "cli".into() },
        &owner_get(&cfg, STATUS, ""),
        &env(),
    )));
    assert_eq!(j["importer"]["order"], "/tree run-1");
    assert_eq!(j["importer"]["error"], "boom");
    assert!(j["importer"].get("alarm_began_ms").is_none());
    let queued = t.queued_ms;
    let stale = super::super::writes::tree_write::STALE_MS;
    assert_eq!(
        block(console.trees_due(queued + stale - 1)).unwrap(),
        (vec!["run-1".to_owned()], vec![])
    );
    assert_eq!(
        block(console.trees_due(queued + stale)).unwrap(),
        (vec!["run-1".to_owned()], vec!["run-1".to_owned()])
    );
    let mut moved = t.clone();
    moved.updated_ms = Some(queued + stale);
    moved.status = "running".into();
    block(put_json(&site, &tree_task_key("run-1"), &moved)).unwrap();
    assert_eq!(
        block(console.trees_due(queued + stale + 1)).unwrap(),
        (vec!["run-1".to_owned()], vec![])
    );
    moved.status = "done".into();
    block(put_json(&site, &tree_task_key("run-1"), &moved)).unwrap();
    assert_eq!(
        block(console.trees_due(queued + 10 * stale)).unwrap(),
        (vec![], vec![])
    );

    let (status, answer) = propose(&console, tree("home-b"));
    assert_ne!(status, 200, "{answer}");
}
