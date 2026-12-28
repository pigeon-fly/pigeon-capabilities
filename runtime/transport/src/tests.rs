use std::cell::RefCell;

use pigeon_cloud_cloudflare::machine::run::digest_with;
use pigeon_cloud_cloudflare::{Method, Request, Response};
use pigeon_spaces_plan::host::run::{BundleRef, ModuleRef};
use serde_json::json;

use super::*;

/// Answers every request with `answer`, keeping what was sent and with which token.
struct Fake {
    sent: RefCell<Vec<(String, String, Body)>>,
    answer: fn(&Request) -> Response,
}

impl Http for Fake {
    async fn send(&self, request: &Request, token: &str) -> Result<Response, String> {
        self.sent
            .borrow_mut()
            .push((request.what(), token.to_owned(), request.body.clone()));
        Ok((self.answer)(request))
    }
}

#[derive(Default)]
struct Buckets(RefCell<BTreeMap<String, Vec<u8>>>);

impl Objects for Buckets {
    async fn get(&self, bucket: &str, key: &str) -> Result<Option<Vec<u8>>, String> {
        Ok(self.0.borrow().get(&format!("{bucket}/{key}")).cloned())
    }
    async fn put(
        &self,
        bucket: &str,
        key: &str,
        bytes: Vec<u8>,
        _: &str,
        _: Option<&str>,
    ) -> Result<(), String> {
        self.0.borrow_mut().insert(format!("{bucket}/{key}"), bytes);
        Ok(())
    }
    async fn delete(&self, bucket: &str, key: &str) -> Result<(), String> {
        self.0.borrow_mut().remove(&format!("{bucket}/{key}"));
        Ok(())
    }
}

fn ok(r: &Request) -> Response {
    if r.path.ends_with("/tokens") {
        return Response::new(
            200,
            json!({"success": true, "result": {"id": "t1", "name": "n", "value": "secret-value"}})
                .to_string(),
        );
    }
    Response::new(200, json!({"success": true, "result": {}}).to_string())
}

fn runner<'a>(
    http: &'a Fake,
    objects: &'a Buckets,
    staged: &'a Memory,
) -> Runner<'a, Fake, Buckets, Memory> {
    Runner {
        account: "0".repeat(32),
        http,
        objects,
        staged,
        keys: Keys::new(Some("run-key".into()), Some("parent-key".into())),
        seed: Some(|| Ok([7; 32])),
    }
}

#[test]
fn a_minted_token_is_kept_by_id_and_never_answered() {
    let http = Fake {
        sent: RefCell::default(),
        answer: ok,
    };
    let (objects, staged) = (Buckets::default(), Memory::default());
    let mut r = runner(&http, &objects, &staged);
    let o = pollster::block_on(r.answer(&Effect::Mint { body: json!({}) }));
    assert_eq!(
        o,
        Outcome::Minted {
            id: "t1".into(),
            name: "n".into(),
            expires_on: None
        }
    );
    assert!(!format!("{o:?}").contains("secret-value"));
    let req = Request::new(Method::Get, "/x", Body::None);
    pollster::block_on(r.answer(&Effect::Send {
        request: req.clone(),
        key: Key::Minted("t1".into()),
    }));
    let sent = http.sent.borrow();
    assert_eq!(sent[0].1, "parent-key");
    assert_eq!(sent[1].1, "secret-value");
    drop(sent);
    let o = pollster::block_on(r.answer(&Effect::Send {
        request: req,
        key: Key::Minted("t2".into()),
    }));
    assert!(matches!(o, Outcome::Failed { .. }), "{o:?}");
}

#[test]
fn an_upload_carries_the_modules_its_digest_names() {
    let http = Fake {
        sent: RefCell::default(),
        answer: ok,
    };
    let objects = Buckets::default();
    let mut staged = Memory::default();
    let js = staged.keep(b"export default {}".to_vec());
    let wasm = staged.keep(b"\0asm".to_vec());
    let texts = vec![("PIGEON_SPACE".to_owned(), "{}".to_owned())];
    let digest = digest_with(
        [
            ("index.js", &b"export default {}"[..]),
            ("index_bg.wasm", &b"\0asm"[..]),
        ],
        &texts,
    );
    let bundle = BundleRef {
        digest: Some(digest.clone()),
        modules: vec![
            ModuleRef {
                name: "index.js".into(),
                content_type: "application/javascript+module".into(),
                sha256: js,
            },
            ModuleRef {
                name: "index_bg.wasm".into(),
                content_type: "application/wasm".into(),
                sha256: wasm,
            },
        ],
    };
    let request = Request::new(
        Method::Put,
        "/accounts/a/workers/scripts/space",
        Body::Multipart(vec![Part {
            name: "metadata".into(),
            filename: None,
            content_type: "application/json".into(),
            bytes: b"{}".to_vec(),
        }]),
    );
    let mut r = runner(&http, &objects, &staged);
    let upload = |digest: &str| Effect::Upload {
        request: request.clone(),
        bundle: bundle.clone(),
        digest: digest.to_owned(),
        texts: texts.clone(),
        key: Key::Run,
    };
    let o = pollster::block_on(r.answer(&upload(&digest)));
    assert!(matches!(o, Outcome::Answer { status: 200, .. }), "{o:?}");
    let sent = http.sent.borrow();
    let Body::Multipart(parts) = &sent[0].2 else {
        panic!("multipart")
    };
    let names: Vec<_> = parts.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["metadata", "index.js", "index_bg.wasm"]);
    drop(sent);
    let o = pollster::block_on(r.answer(&upload("sha256:00")));
    assert!(matches!(o, Outcome::Failed { .. }), "{o:?}");
    assert_eq!(
        http.sent.borrow().len(),
        1,
        "nothing sent for a wrong digest"
    );
}

#[test]
fn a_lending_key_sets_the_secret_and_writes_the_public_half() {
    let http = Fake {
        sent: RefCell::default(),
        answer: ok,
    };
    let (objects, staged) = (Buckets::default(), Memory::default());
    let mut r = runner(&http, &objects, &staged);
    let o = pollster::block_on(r.answer(&Effect::LendKey {
        worker: "space".into(),
        bucket: "site".into(),
        object: "_pigeon/lend-key.pub".into(),
        key: Key::Run,
    }));
    let Outcome::Public { public } = o else {
        panic!("{o:?}")
    };
    assert_eq!(
        objects.0.borrow()["site/_pigeon/lend-key.pub"],
        format!("{public}\n").into_bytes()
    );
    assert!(http.sent.borrow()[0].0.ends_with("/secrets"));
}

#[test]
fn a_trust_key_sets_the_secret_and_writes_the_public_half() {
    let http = Fake {
        sent: RefCell::default(),
        answer: ok,
    };
    let (objects, staged) = (Buckets::default(), Memory::default());
    let mut r = runner(&http, &objects, &staged);
    let o = pollster::block_on(r.answer(&Effect::TrustKey {
        worker: "space".into(),
        bucket: "data".into(),
        object: "_pigeon/trust-key.pub".into(),
        key: Key::Run,
    }));
    let Outcome::Public { public } = o else {
        panic!("{o:?}")
    };
    // The public half is the seed's P-256 point, never the seed.
    assert_eq!(
        public,
        pigeon_identity_oauth::exchange::public_key(&[7; 32]).unwrap()
    );
    assert!(pigeon_spaces::trust::p256_point(&public));
    assert_eq!(
        objects.0.borrow()["data/_pigeon/trust-key.pub"],
        format!("{public}\n").into_bytes()
    );
    let sent = http.sent.borrow();
    assert!(sent[0].0.ends_with("/secrets"), "{:?}", sent[0].0);
    let body = format!("{:?}", sent[0]);
    assert!(body.contains("TRUST_KEY"), "{body}");
    assert!(!body.contains(&public), "the public half is not the secret");
}

#[test]
fn no_trust_key_is_made_where_no_seed_is_given() {
    let http = Fake {
        sent: RefCell::default(),
        answer: ok,
    };
    let (objects, staged) = (Buckets::default(), Memory::default());
    let mut r = runner(&http, &objects, &staged);
    r.seed = None;
    let o = pollster::block_on(r.answer(&Effect::TrustKey {
        worker: "space".into(),
        bucket: "data".into(),
        object: "_pigeon/trust-key.pub".into(),
        key: Key::Run,
    }));
    assert!(matches!(o, Outcome::Failed { .. }), "{o:?}");
    assert!(http.sent.borrow().is_empty() && objects.0.borrow().is_empty());
}

/// A proposal names its read only when asked to: without one it is exactly spaces.plan's
/// `Submitted`, which a Worker before 0.4.1 reads and which refuses any other key.
#[test]
fn a_submission_without_its_read_is_a_submitted() {
    use crate::console::Submission;
    use pigeon_spaces_plan::host::proposal::{Inputs, Submitted};
    let inputs = Inputs {
        record: "id = \"home-a\"".into(),
        host: String::new(),
        site: None,
        bundle: None,
    };
    let bare = Submission {
        inputs,
        digest: "v1:00".into(),
        read_at_ms: None,
    };
    let text = serde_json::to_string(&bare).unwrap();
    let old: Submitted = serde_json::from_str(&text).expect("an old Worker reads it");
    assert_eq!(old.digest, "v1:00");
    let with = Submission {
        read_at_ms: Some(7),
        ..bare
    };
    let text = serde_json::to_string(&with).unwrap();
    assert!(serde_json::from_str::<Submitted>(&text).is_err(), "{text}");
    assert_eq!(serde_json::from_str::<Submission>(&text).unwrap(), with);
}

/// A release's compat.json: the Workers it plans as, and nothing else.
#[test]
fn a_compat_file_names_the_workers_it_plans_as() {
    use crate::console::Compat;
    let c = Compat::parse(br#"{"plans_from": ["0.3.18", "0.4.0"]}"#).unwrap();
    assert!(c.plans_like("0.3.18") && c.plans_like("0.4.0"));
    assert!(!c.plans_like("0.3.17"));
    assert!(Compat::parse(br#"{"plans_from": [], "other": 1}"#).is_err());
    assert!(Compat::parse(b"[]").is_err());
}

/// A step's digest is the step's: the same step, the same digest; another, another.
#[test]
fn a_step_s_digest_follows_the_step() {
    use crate::console::step_digest;
    use pigeon_spaces_plan::host::HostStep;
    let a = HostStep::LeasesWritten {
        digest: "v1:aa".into(),
        rows: 1,
    };
    let b = HostStep::LeasesWritten {
        digest: "v1:aa".into(),
        rows: 2,
    };
    assert_eq!(step_digest(&a), step_digest(&a.clone()));
    assert_ne!(step_digest(&a), step_digest(&b));
    assert!(step_digest(&a).starts_with("v1:"));
}

#[test]
fn a_secret_is_put_from_the_value_held_for_the_run() {
    let http = Fake {
        sent: RefCell::default(),
        answer: ok,
    };
    let objects = Buckets::default();
    let mut staged = Memory::default();
    let sha256 = staged.keep(b"value-of-the-example-key".to_vec());
    let mut r = runner(&http, &objects, &staged);
    let put = |sha256: &str| Effect::PutSecret {
        worker: "space".into(),
        name: "SOURCE_SECRET".into(),
        sha256: sha256.to_owned(),
        key: Key::Run,
    };
    let o = pollster::block_on(r.answer(&put(&sha256)));
    assert_eq!(o, Outcome::Done);
    let sent = format!("{:?}", http.sent.borrow()[0]);
    assert!(sent.contains("/workers/scripts/space/secrets"), "{sent}");
    assert!(sent.contains("SOURCE_SECRET") && sent.contains("value-of-the-example-key"));
    assert!(objects.0.borrow().is_empty(), "nothing is written anywhere");
    // A hash nothing is held as sends nothing.
    let o = pollster::block_on(r.answer(&put(&"0".repeat(64))));
    assert!(matches!(o, Outcome::Failed { .. }), "{o:?}");
    assert_eq!(http.sent.borrow().len(), 1);
}

fn artifacts(r: &Request) -> Response {
    if r.path.ends_with("/artifacts/namespaces/home-a/tokens") {
        return Response::new(
            200,
            json!({"success": true, "result": {
                "id": "rt1", "plaintext": "art_v2_x_secret?expires=1", "scope": "write",
                "expires_at": "2026-12-12T18:00:00Z"
            }})
            .to_string(),
        );
    }
    Response::new(
        200,
        json!({"success": true, "result": {"name": "home-a-work", "token": "art_v2_x_fork"}})
            .to_string(),
    )
}

#[test]
fn a_git_token_is_kept_by_id_for_its_caller_and_a_forks_token_is_dropped() {
    use pigeon_cloud_cloudflare::artifacts::Scope;
    let http = Fake {
        sent: RefCell::default(),
        answer: artifacts,
    };
    let (objects, staged) = (Buckets::default(), Memory::default());
    let mut r = runner(&http, &objects, &staged);
    let o = pollster::block_on(r.answer(&Effect::RepoToken {
        namespace: "home-a".into(),
        repo: "home-a-work".into(),
        scope: Scope::Write,
        ttl_s: 3600,
        key: Key::Run,
    }));
    assert_eq!(
        o,
        Outcome::RepoToken {
            id: "rt1".into(),
            scope: "write".into(),
            expires_at: "2026-12-12T18:00:00Z".into(),
        }
    );
    assert!(!format!("{o:?}").contains("secret"));
    assert_eq!(
        r.keys.take_repo_token("rt1").as_deref(),
        Some("art_v2_x_secret?expires=1")
    );
    assert_eq!(r.keys.take_repo_token("rt1"), None);
    let fork = Request::new(
        Method::Post,
        "/accounts/0/artifacts/namespaces/home-a/repos/home-a/fork",
        Body::None,
    );
    let o = pollster::block_on(r.answer(&Effect::Send {
        request: fork,
        key: Key::Run,
    }));
    assert!(!format!("{o:?}").contains("art_v2_x_fork"), "{o:?}");
}

#[test]
fn a_staged_object_for_an_unbound_bucket_is_put_through_the_api_with_the_runs_token() {
    let http = Fake {
        sent: RefCell::default(),
        answer: ok,
    };
    let objects = Buckets::default();
    let mut staged = Memory::default();
    let sha256 = staged.keep(b"<p>hi</p>".to_vec());
    let mut r = runner(&http, &objects, &staged);
    pollster::block_on(r.answer(&Effect::Mint { body: json!({}) }));
    let put = |sha256: String| Effect::PutStagedApi {
        bucket: "new-site".into(),
        key: "index.html".into(),
        sha256,
        content_type: "text/html; charset=utf-8".into(),
        cache_control: Some("no-cache".into()),
        with: Key::Minted("t1".into()),
    };
    let o = pollster::block_on(r.answer(&put(sha256.clone())));
    assert_eq!(o, Outcome::Done);
    let sent = http.sent.borrow();
    let (what, token, body) = &sent[1];
    assert!(
        what.ends_with("/r2/buckets/new-site/objects/index.html"),
        "{what}"
    );
    assert_eq!(token, "secret-value");
    let Body::Bytes { bytes, headers } = body else {
        panic!("{body:?}")
    };
    assert_eq!(bytes, b"<p>hi</p>");
    assert!(headers.contains(&("cache-control".into(), "no-cache".into())));
    drop(sent);
    // Nothing goes through the bindings, and bytes that differ from their hash are refused.
    assert!(objects.0.borrow().is_empty());
    let o = pollster::block_on(r.answer(&put("0".repeat(64))));
    assert!(matches!(o, Outcome::Failed { .. }), "{o:?}");
}

/// Answers a token's mint, then refuses `refusals` requests with HTTP 401 before it answers
/// 200, keeping the paths sent and the pauses waited.
struct Flaky {
    refusals: RefCell<usize>,
    sent: RefCell<Vec<String>>,
    paused: RefCell<Vec<u64>>,
}

impl Flaky {
    fn new(refusals: usize) -> Self {
        Flaky {
            refusals: RefCell::new(refusals),
            sent: RefCell::default(),
            paused: RefCell::default(),
        }
    }
}

impl Http for Flaky {
    async fn send(&self, request: &Request, _: &str) -> Result<Response, String> {
        self.sent.borrow_mut().push(request.what());
        if request.path.ends_with("/tokens") {
            return Ok(ok(request));
        }
        let mut left = self.refusals.borrow_mut();
        if *left > 0 {
            *left -= 1;
            let body = json!({"success": false, "errors": [{"code": 10000, "message": "Authentication error"}]});
            return Ok(Response::new(401, body.to_string()));
        }
        Ok(Response::new(
            200,
            json!({"success": true, "result": {"name": "home-a"}}).to_string(),
        ))
    }

    async fn pause(&self, ms: u64) {
        self.paused.borrow_mut().push(ms);
    }
}

fn send_minted(http: &Flaky, path: &str) -> Outcome {
    let (objects, staged) = (Buckets::default(), Memory::default());
    let mut r = Runner {
        account: "0".repeat(32),
        http,
        objects: &objects,
        staged: &staged,
        keys: Keys::new(None, Some("parent-key".into())),
        seed: None,
    };
    pollster::block_on(r.answer(&Effect::Mint { body: json!({}) }));
    pollster::block_on(r.answer(&Effect::Send {
        request: Request::new(Method::Get, path, Body::None),
        key: Key::Minted("t1".into()),
    }))
}

const NAMESPACE: &str = "/accounts/0/artifacts/namespaces/home-a";

#[test]
fn artifacts_refusing_a_token_just_minted_is_asked_again_until_it_takes_it() {
    let http = Flaky::new(2);
    let o = send_minted(&http, NAMESPACE);
    assert!(matches!(o, Outcome::Answer { status: 200, .. }), "{o:?}");
    assert_eq!(http.sent.borrow().len(), 1 + 3);
    assert_eq!(*http.paused.borrow(), vec![1_000, 2_000]);
}

#[test]
fn artifacts_refusing_a_minted_token_for_half_a_minute_fails_saying_so() {
    let http = Flaky::new(usize::MAX);
    let o = send_minted(&http, NAMESPACE);
    let Outcome::Failed { message } = &o else {
        panic!("{o:?}")
    };
    assert!(message.contains("HTTP 401 for 30 s"), "{message}");
    assert!(message.contains("6 tries"), "{message}");
    assert_eq!(http.sent.borrow().len(), 1 + 6);
}

#[test]
fn a_401_from_a_service_that_takes_new_tokens_at_once_is_not_asked_again() {
    let http = Flaky::new(1);
    let o = send_minted(&http, "/accounts/0/workers/scripts");
    assert!(matches!(o, Outcome::Answer { status: 401, .. }), "{o:?}");
    assert_eq!(http.sent.borrow().len(), 2);
    assert!(http.paused.borrow().is_empty());
}

#[test]
fn containers_refusing_a_token_just_minted_is_asked_again() {
    let http = Flaky::new(1);
    let o = send_minted(&http, "/accounts/0/containers/image-preparations");
    assert!(matches!(o, Outcome::Answer { status: 200, .. }), "{o:?}");
    assert_eq!(*http.paused.borrow(), vec![1_000]);
}

#[test]
fn a_pause_waits_as_long_as_it_says() {
    let http = Flaky::new(0);
    let (objects, staged) = (Buckets::default(), Memory::default());
    let mut r = Runner {
        account: "0".repeat(32),
        http: &http,
        objects: &objects,
        staged: &staged,
        keys: Keys::new(None, None),
        seed: None,
    };
    let o = pollster::block_on(r.answer(&Effect::Pause { ms: 5_000 }));
    assert_eq!(o, Outcome::Done);
    assert_eq!(*http.paused.borrow(), vec![5_000]);
}
