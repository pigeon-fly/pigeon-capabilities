//! A space's own app (`crate::apps`): its signing identity and a release, each proposed,
//! approved with the passkey, stepped by the executor's alarm against App Store Connect and
//! Buildkite in memory, and answered to the build's own job alone.

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use pigeon_apps::{IPA_MAX, State};
use pigeon_apps_apple::der;
use pigeon_apps_publish::{Identity, Stage};
use pigeon_ci_buildkite::oidc::{ISSUER, JWKS, Key};
use pigeon_kit::change::Subject;
use pigeon_runtime_transport::apps as asks;

use super::writes::{Owner, at_min, json_of, propose};
use super::*;
use crate::apps::job::Call;
use crate::apps::work::Io;
use crate::apps::{ARCHIVES, ICONS, IDENTITY, KeptRelease, KeptRun, STATUS, release_key, run_key};

const COMMIT: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const APP_TOML: &str = "name = \"Example\"\nversion = \"0.1.0\"\naccent = \"#3366ff\"\nicon = \".pigeon/app/icon.png\"\n";
const BUILDKITE_TOKEN: &str = "bk-token-of-the-example";
const HOST: &str = "rough-pear.example.test";
/// What must appear in no object, log line, reason or answer but `identity`'s: the body of a
/// made key's private part, as PEM shows it.
const PRIVATE: [u8; 48] = [9; 48];

fn app_config(more: &str) -> Config {
    let (record, settings) = by_role();
    let record = format!(
        "{record}
[capabilities.\"apps.publish\"]
pin = \"^0.1\"

[capabilities.\"apps.publish\".options]
bundle_id = \"test.example.app\"
team_id = \"0000000000\"
asc_issuer_id = \"00000000-0000-0000-0000-000000000000\"
asc_key_id = \"0000000000\"
asc_key = \"${{APPLE_ASC_KEY}}\"
buildkite_org = \"example\"
buildkite_pipeline = \"ios-release\"
buildkite_token = \"${{BUILDKITE_TOKEN}}\"
{more}
"
    );
    config_of(&record, &settings)
}

fn element(tag: u8, parts: &[&[u8]]) -> Vec<u8> {
    let body = parts.concat();
    let mut out = vec![tag];
    match body.len() {
        n if n < 0x80 => out.push(n as u8),
        n => out.extend([0x82, (n >> 8) as u8, n as u8]),
    }
    out.extend(body);
    out
}

/// A PKCS#8 shape around made-up numbers, another for each `n`: not a key.
fn rsa(n: u8) -> Vec<u8> {
    const OID: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x01];
    let modulus = [&[0u8, 0xc1][..], &[n; 255]].concat();
    let inner = element(
        0x30,
        &[
            &element(2, &[&[0]]),
            &element(2, &[&modulus]),
            &element(2, &[&[1, 0, 1]]),
            &element(2, &[&PRIVATE]),
        ],
    );
    element(
        0x30,
        &[
            &element(2, &[&[0]]),
            &element(0x30, &[&element(6, &[OID]), &element(5, &[])]),
            &element(4, &[&inner]),
        ],
    )
}

/// App Store Connect's `.p8`, as a password field leaves it: its newlines gone.
fn p8() -> String {
    const EC: &[u8] = &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01];
    const P256: &[u8] = &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07];
    let inner = element(0x30, &[&element(2, &[&[1]]), &element(4, &[&[5; 32]])]);
    let der = element(
        0x30,
        &[
            &element(2, &[&[0]]),
            &element(0x30, &[&element(6, &[EC]), &element(6, &[P256])]),
            &element(4, &[&inner]),
        ],
    );
    der::pem_of(&der).replace('\n', "")
}

/// The signer's signature in this world: a hash with its key's modulus.
fn signature(n: &str, data: &[u8]) -> Vec<u8> {
    sha256_hex(&[n.as_bytes(), data].concat()).into_bytes()
}

fn modulus() -> String {
    URL_SAFE_NO_PAD.encode([0xc3; 256])
}

/// The world: what the two services hold, and the Worker's secrets as it was last deployed.
#[derive(Default)]
struct World {
    secrets: RefCell<std::collections::BTreeMap<String, String>>,
    keys: RefCell<u8>,
    calls: RefCell<Vec<String>>,
    capabilities: RefCell<Vec<String>>,
    certificates: RefCell<Vec<Value>>,
    /// The end of the next certificate.
    ends: RefCell<String>,
    profiles: RefCell<Vec<String>>,
    /// Builds asked for: their bodies.
    builds: RefCell<Vec<Value>>,
    build_state: RefCell<String>,
    uploads: RefCell<Vec<Value>>,
    parts: RefCell<Vec<Vec<u8>>>,
    whole: RefCell<bool>,
    processing: RefCell<String>,
    /// The answer to this call (`METHOD path…`) is lost once, though it was done.
    lose: RefCell<Option<&'static str>>,
}

impl World {
    fn new() -> World {
        let w = World::default();
        w.secrets.borrow_mut().extend([
            ("APPLE_ASC_KEY".to_owned(), p8()),
            ("BUILDKITE_TOKEN".to_owned(), BUILDKITE_TOKEN.to_owned()),
        ]);
        *w.ends.borrow_mut() = "2027-12-25T00:00:00.000+00:00".into();
        *w.build_state.borrow_mut() = "running".into();
        *w.processing.borrow_mut() = "PROCESSING".into();
        w
    }

    /// Deploys the secrets put at `api`, as Cloudflare does.
    fn deploy(&self, api: &Api) {
        for s in api.secrets.borrow().iter() {
            self.secrets.borrow_mut().insert(
                s["name"].as_str().unwrap().into(),
                s["text"].as_str().unwrap().into(),
            );
        }
    }

    fn asked(&self, what: &str) -> usize {
        self.calls
            .borrow()
            .iter()
            .filter(|c| c.starts_with(what))
            .count()
    }

    fn build(&self) -> Value {
        json!({"id": "b-1", "number": 3, "state": *self.build_state.borrow(), "commit": COMMIT,
            "web_url": "https://buildkite.com/example/ios-release/builds/3"})
    }

    fn answer(&self, what: &str, body: &Value) -> Value {
        let one = |id: &str| json!({"data": {"id": id, "attributes": {}}});
        match what {
            w if w.starts_with("GET /v1/bundleIds?") => json!({"data": [
                {"id": "BUNDLE", "attributes": {"identifier": "test.example.app"}}]}),
            w if w.starts_with("GET /v1/bundleIds/BUNDLE") => json!({"data": {"id": "BUNDLE"},
                "included": self.capabilities.borrow().iter().map(|c| json!({
                    "type": "bundleIdCapabilities", "id": c,
                    "attributes": {"capabilityType": c}})).collect::<Vec<_>>()}),
            "POST /v1/bundleIdCapabilities" => {
                let kind = &body["data"]["attributes"]["capabilityType"];
                self.capabilities
                    .borrow_mut()
                    .push(kind.as_str().unwrap().into());
                one("CAP")
            }
            w if w.starts_with("GET /v1/certificates") => {
                json!({"data": *self.certificates.borrow()})
            }
            "POST /v1/certificates" => {
                // A certificate for the request's key: here the request itself.
                let c = json!({"id": format!("CERT{}", self.certificates.borrow().len()),
                    "attributes": {"serialNumber": "0A", "expirationDate": *self.ends.borrow(),
                        "certificateContent": body["data"]["attributes"]["csrContent"]}});
                self.certificates.borrow_mut().push(c.clone());
                json!({"data": c})
            }
            "POST /v1/profiles" => {
                let name = body["data"]["attributes"]["name"].as_str().unwrap();
                assert!(!self.profiles.borrow().iter().any(|p| p == name));
                self.profiles.borrow_mut().push(name.into());
                json!({"data": {"id": "PROFILE", "attributes": {"name": name,
                    "uuid": format!("00000000-0000-0000-0000-{:012}", self.profiles.borrow().len()),
                    "expirationDate": "2027-12-25T00:00:00.000+00:00",
                    "profileContent": STANDARD.encode("profile")}}})
            }
            w if w.starts_with("GET /v1/apps?") => json!({"data": [
                {"id": "APP", "attributes": {"bundleId": "test.example.app"}}]}),
            w if w.starts_with("GET /v1/builds?") => json!({"data": [
                {"id": "B", "attributes": {"version": "6"}}]}),
            w if w.starts_with("GET /v1/apps/APP/buildUploads") => {
                json!({"data": *self.uploads.borrow()})
            }
            "POST /v1/buildUploads" => {
                let u = json!({"id": "UPLOAD", "attributes": body["data"]["attributes"]});
                self.uploads.borrow_mut().push(u.clone());
                json!({"data": u})
            }
            "POST /v1/buildUploadFiles" => one("FILE"),
            "GET /v1/buildUploadFiles/FILE" => {
                let op = |offset: u64, length: u64| {
                    json!({"method": "PUT",
                    "url": format!("https://upload.example.test/part?sig=permission&at={offset}"),
                    "offset": offset, "length": length, "requestHeaders": []})
                };
                let state = if *self.whole.borrow() {
                    "COMPLETE"
                } else {
                    "AWAITING_UPLOAD"
                };
                json!({"data": {"id": "FILE", "attributes": {
                    "assetDeliveryState": {"state": state},
                    "uploadOperations": [op(0, 4), op(4, 6)]}}})
            }
            "PATCH /v1/buildUploadFiles/FILE" => {
                *self.whole.borrow_mut() = true;
                one("FILE")
            }
            w if w.starts_with("GET /v1/buildUploads/UPLOAD") => json!({
                "data": {"id": "UPLOAD", "attributes": {"state": {"state": "PROCESSING"}}},
                "included": [{"type": "builds",
                    "attributes": {"processingState": *self.processing.borrow()}}]}),
            "POST /v2/organizations/example/pipelines/ios-release/builds" => {
                self.builds.borrow_mut().push(body.clone());
                self.build()
            }
            w if w.starts_with("GET /v2/organizations/example/pipelines/ios-release/builds?") => {
                let made = !self.builds.borrow().is_empty();
                json!(made.then(|| self.build()).into_iter().collect::<Vec<_>>())
            }
            w if w.starts_with("GET /v2/organizations/example/pipelines/ios-release/builds/3") => {
                self.build()
            }
            w => panic!("not asked for in this world: {w}"),
        }
    }
}

impl Io for World {
    async fn send(
        &self,
        method: &str,
        url: &str,
        headers: &[(String, String)],
        body: Option<Vec<u8>>,
    ) -> Result<(u16, Vec<u8>), String> {
        let rest = url.strip_prefix("https://").expect("https");
        let (host, path) = rest.split_once('/').unwrap();
        let what = format!("{method} /{path}");
        self.calls.borrow_mut().push(what.clone());
        let bearer = headers
            .iter()
            .find(|(k, _)| k == "authorization")
            .map(|(_, v)| v.as_str());
        if url == JWKS {
            assert_eq!(bearer, None);
            let keys = json!({"keys": [{"kid": "k1", "kty": "RSA", "alg": "RS256", "use": "sig",
                "n": modulus(), "e": "AQAB"}]});
            return Ok((200, keys.to_string().into_bytes()));
        }
        match host {
            // The team's token is for App Store Connect alone.
            "upload.example.test" => {
                assert_eq!(bearer, None);
                self.parts.borrow_mut().push(body.unwrap());
                return Ok((200, Vec::new()));
            }
            "api.buildkite.com" => {
                assert_eq!(bearer, Some(format!("Bearer {BUILDKITE_TOKEN}").as_str()));
            }
            "api.appstoreconnect.apple.com" => assert!(bearer.unwrap().starts_with("Bearer ey")),
            other => panic!("nothing is sent to {other}"),
        }
        let body = body.map_or(Value::Null, |b| serde_json::from_slice(&b).unwrap());
        let answer = self.answer(&what, &body).to_string().into_bytes();
        let lost = self.lose.borrow().is_some_and(|l| what.starts_with(l));
        if lost {
            *self.lose.borrow_mut() = None;
            return Err("no answer".into());
        }
        Ok((200, answer))
    }

    fn secret(&self, name: &str) -> Option<String> {
        self.secrets.borrow().get(name).cloned()
    }

    async fn new_rsa(&self) -> Result<Vec<u8>, String> {
        *self.keys.borrow_mut() += 1;
        Ok(rsa(*self.keys.borrow()))
    }

    async fn sign_rsa(&self, _: &[u8], data: &[u8]) -> Result<Vec<u8>, String> {
        Ok(sha256_hex(data).into_bytes())
    }

    async fn verify_rsa(&self, key: &Key, given: &[u8], data: &[u8]) -> Result<bool, String> {
        Ok(given == signature(&key.n, data))
    }
}

/// A space, its buckets and the world around it.
struct Place {
    cfg: Config,
    site: Memory,
    mail: Memory,
    audit: Memory,
    api: Api,
    world: World,
    owner: Owner,
    count: std::cell::Cell<u32>,
    /// Everything said: answers, log lines, reasons.
    said: RefCell<String>,
}

impl Place {
    fn new(more: &str) -> Place {
        let site = Memory::default();
        *site.now_ms.borrow_mut() = NOW;
        let owner = Owner::enrol(&site);
        Place {
            cfg: app_config(more),
            site,
            mail: Memory::default(),
            audit: Memory::default(),
            api: Api::default(),
            world: World::new(),
            owner,
            count: std::cell::Cell::new(0),
            said: RefCell::default(),
        }
    }

    fn console(&self) -> Console<'_, Memory, Api> {
        let mut c = Console::new(&self.cfg, &self.site, &self.mail, &self.api);
        c.mint_key = Some("parent".into());
        c.audit = Some(&self.audit);
        c
    }

    /// The settings and the app as the command line reads them.
    fn asked(&self) -> (pigeon_apps_publish::Settings, pigeon_apps::App) {
        (
            crate::apps::settings(&self.cfg).expect("settings"),
            pigeon_apps::App::parse(APP_TOML).expect("app.toml"),
        )
    }

    fn identity_subject(&self, min: i64) -> Subject {
        let (s, app) = self.asked();
        asks::identity("rough-pear", &s, &app, &at_min(min)).expect("a subject")
    }

    fn start_subject(&self, min: i64) -> Subject {
        let (s, app) = self.asked();
        let icon = stage(&self.site, &pigeon_apps::icon::sample());
        asks::start("rough-pear", &s, &app, &icon, COMMIT, &at_min(min)).expect("a subject")
    }

    fn say(&self, text: impl std::fmt::Display) {
        self.said.borrow_mut().push_str(&format!("{text}\n"));
    }

    /// Proposes, approves and hands on `subject`; the run's id.
    fn approved(&self, subject: Subject, min: i64) -> String {
        let console = self.console();
        let (status, answer) = propose(&console, subject);
        assert_eq!(status, 200, "{answer}");
        self.say(&answer);
        let id = answer["id"].as_str().unwrap().to_owned();
        self.count.set(self.count.get() + 1);
        let (status, answer) = self
            .owner
            .approve(&console, &id, self.count.get(), &at_min(min));
        assert_eq!(status, 200, "{answer}");
        let said = block(console.alarm(&at_min(min), std::slice::from_ref(&id)));
        assert!(said.iter().any(|l| l.ends_with("Applied")), "{said:?}");
        let o = super::writes::kept(&self.site, &id).outcome.unwrap();
        let reason = o.reason.unwrap();
        reason
            .strip_prefix("queued for Executor: run ")
            .expect("queued")
            .to_owned()
    }

    fn tick(&self, min: i64) -> crate::apps::Tick {
        let t = block(self.console().apps(&at_min(min), &self.world));
        self.say(t.said.join("\n"));
        t
    }

    fn run(&self, id: &str) -> pigeon_apps_publish::IdentityRun {
        block(get_json::<_, KeptRun>(&self.site, &run_key(id)))
            .unwrap()
            .unwrap()
            .0
            .work
    }

    fn release(&self, id: &str) -> pigeon_apps::Release {
        block(get_json::<_, KeptRelease>(&self.site, &release_key(id)))
            .unwrap()
            .unwrap()
            .0
            .work
    }

    fn identity(&self) -> Identity {
        block(get_json::<_, Identity>(&self.site, IDENTITY))
            .unwrap()
            .unwrap()
            .0
    }

    /// The signing identity, made at minutes `min` and `min + 1`.
    fn with_identity(&self, min: i64) -> String {
        let run = self.approved(self.identity_subject(min), min);
        self.tick(min);
        self.world.deploy(&self.api);
        self.tick(min + 1);
        assert_eq!(
            self.run(&run).stage,
            Stage::Done,
            "{:?}",
            self.run(&run).why
        );
        run
    }

    /// A release whose build was asked for at minute `min`.
    fn building(&self, min: i64) -> String {
        let id = self.approved(self.start_subject(min), min);
        self.tick(min);
        assert_eq!(self.release(&id).state, State::Building);
        id
    }

    /// One call of the job, with the token of `claims`, at minute `min`.
    fn call(&self, c: &Job<'_>, min: i64) -> Result<Value, String> {
        let token = c.token(min);
        let bearer = format!("Bearer {token}");
        let path = format!("/_pigeon/apps/job/{}", c.step);
        let sha = c.sha256.clone().unwrap_or_else(|| sha256_hex(&c.body));
        let call = Call {
            method: "POST",
            host: c.host,
            path: &path,
            authorization: Some(&bearer),
            release: Some(c.release),
            sha256: Some(&sha),
            length: Some(c.length.unwrap_or(c.body.len() as u64)),
        };
        let console = self.console();
        let done = block(async {
            let proven = console
                .prove(&call, &self.world, at_min(min).now_ms)
                .await?;
            console
                .job(&proven, &call, c.body.clone(), &self.world, &at_min(min))
                .await
        });
        match &done {
            Ok(v) if c.step != "identity" => self.say(v),
            Err(e) => self.say(e),
            _ => {}
        }
        done
    }

    /// Nothing kept, audited or said holds the key's private half, in any of its forms.
    fn keeps_no_secret(&self) {
        let mut all = format!(
            "{}{}{}{}",
            all_text(&self.site),
            all_text(&self.mail),
            all_text(&self.audit),
            self.said.borrow()
        );
        for (b, _, _) in self.site.objects.borrow().values() {
            assert!(!b.windows(PRIVATE.len()).any(|w| w == PRIVATE));
        }
        all.retain(|c| c != '\n');
        let mut secrets = vec![p8(), BUILDKITE_TOKEN.to_owned()];
        for n in 1..=*self.world.keys.borrow() {
            let pem = der::pem_of(&rsa(n));
            secrets.push(pem.lines().rev().nth(2).unwrap().to_owned());
        }
        for s in secrets {
            assert!(!all.contains(&s), "a secret was kept or said");
        }
        assert!(!all.contains("sig=permission"), "a part's url was said");
    }
}

/// A call of the release's job; each test changes one thing.
#[derive(Clone)]
struct Job<'a> {
    step: &'a str,
    release: &'a str,
    host: &'a str,
    body: Vec<u8>,
    sha256: Option<String>,
    length: Option<u64>,
    claims: Vec<(&'a str, Value)>,
    signer: String,
}

impl<'a> Job<'a> {
    fn new(step: &'a str, release: &'a str) -> Job<'a> {
        Job {
            step,
            release,
            host: HOST,
            body: Vec::new(),
            sha256: None,
            length: None,
            claims: Vec::new(),
            signer: modulus(),
        }
    }

    fn with(mut self, claim: &'a str, value: Value) -> Self {
        self.claims.push((claim, value));
        self
    }

    fn sends(mut self, body: &[u8]) -> Self {
        self.body = body.to_vec();
        self
    }

    fn token(&self, min: i64) -> String {
        let s = at_min(min).now_ms / 1000;
        let mut claims = json!({"iss": ISSUER, "aud": format!("https://{HOST}/_pigeon/apps/job"),
            "iat": s, "nbf": s, "exp": s + 300, "organization_slug": "example",
            "pipeline_slug": "ios-release", "build_number": 3, "build_commit": COMMIT,
            "build_branch": "main", "step_key": "release", "job_id": "job-1"});
        for (k, v) in &self.claims {
            claims[*k] = v.clone();
        }
        let b = |v: Value| URL_SAFE_NO_PAD.encode(v.to_string());
        let signed = format!("{}.{}", b(json!({"alg": "RS256", "kid": "k1"})), b(claims));
        let sig = URL_SAFE_NO_PAD.encode(signature(&self.signer, signed.as_bytes()));
        format!("{signed}.{sig}")
    }
}

const IPA: &[u8] = b"PK\x03\x04sixmor";

#[test]
fn an_identity_and_a_release_go_the_whole_way_and_no_secret_is_kept() {
    let p = Place::new("");
    let run = p.approved(p.identity_subject(1), 1);
    assert_eq!(p.run(&run).stage, Stage::Queued);
    let t = p.tick(1);
    // The key is the Worker's before anything is asked of Apple.
    assert_eq!(p.run(&run).stage, Stage::Key);
    assert_eq!(t.wake_ms, Some(at_min(1).now_ms + 30_000));
    assert!(p.world.calls.borrow().is_empty());
    {
        let put = p.api.secrets.borrow();
        assert_eq!((put.len(), &put[0]["name"]), (1, &json!("APPLE_DIST_KEY")));
        assert_eq!(put[0]["text"], der::pem_of(&rsa(1)).trim());
    }
    // An alarm before the new version runs only waits.
    p.tick(1);
    assert_eq!(*p.world.keys.borrow(), 1);
    p.world.deploy(&p.api);
    assert_eq!(p.tick(2).wake_ms, None);
    assert_eq!(p.run(&run).stage, Stage::Done);
    assert_eq!(p.identity().capabilities, Vec::<String>::new());

    let id = p.building(3);
    let r = p.release(&id);
    // One more than App Store Connect's highest.
    assert_eq!(r.build_number, Some(7));
    let asked = p.world.builds.borrow()[0].clone();
    assert_eq!(asked["commit"], COMMIT);
    assert_eq!(asked["env"]["PIGEON_ORIGIN"], format!("https://{HOST}"));
    assert_eq!(asked["env"]["PIGEON_RELEASE"], id.as_str());

    let v = p.call(&Job::new("start", &id), 4).expect("start");
    assert_eq!(
        (&v["build_number"], &v["version"]),
        (&json!(7), &json!("0.1.0"))
    );
    let files = v["files"].as_array().unwrap();
    let file = |path: &str| {
        let f = files.iter().find(|f| f["path"] == path).expect(path);
        STANDARD.decode(f["base64"].as_str().unwrap()).unwrap()
    };
    assert_eq!(
        file("Pigeon/Assets.xcassets/AppIcon.appiconset/AppIcon.png"),
        pigeon_apps::icon::sample()
    );
    // XcodeGen's settings, with the space's own ids.
    let project: Value = serde_json::from_slice(&file("project.yml")).unwrap();
    assert_eq!(
        project["targets"]["Pigeon"]["settings"]["base"]["DEVELOPMENT_TEAM"],
        "0000000000"
    );
    let settings: Value = serde_json::from_slice(&file("Pigeon/Pigeon.json")).unwrap();
    assert_eq!(
        (&settings["build"], &settings["origin"]),
        (&json!(7), &Value::Null)
    );

    let v = p.call(&Job::new("identity", &id), 5).expect("identity");
    assert_eq!(v["private_key"], der::pem_of(&rsa(1)));
    assert_eq!(v["team_id"], "0000000000");
    assert!(v["export_options"].as_str().unwrap().contains("<plist"));

    let upload = Job::new("upload", &id).sends(IPA);
    let v = p.call(&upload, 6).expect("upload");
    assert_eq!(v["state"], "uploading");
    // The same bytes again change nothing.
    p.call(&upload, 6).expect("the same again");
    p.tick(6);
    assert_eq!(p.release(&id).state, State::Processing);
    assert_eq!(p.world.parts.borrow().concat(), IPA);
    assert!(p.site.keys(ARCHIVES).is_empty() && p.site.keys(ICONS).is_empty());
    *p.world.processing.borrow_mut() = "VALID".into();
    assert_eq!(p.tick(8).wake_ms, None);
    assert_eq!(p.release(&id).state, State::Ready);

    // Read back, with nothing of the key.
    let (status, v) = json_of(block(p.console().route(
        &Who::Proposer { id: "cli".into() },
        &Req {
            method: "GET",
            ..proposer_post(STATUS, b"")
        },
        &at_min(9),
    )));
    assert_eq!(status, 200, "{v}");
    assert_eq!(v["releases"][0]["status"], "ready");
    assert_eq!(v["identity"]["certificate_serial"], "0A");
    assert_eq!(v["identity_run"]["status"], "done");
    p.say(&v);
    let audit = all_text(&p.audit);
    for line in [
        "key made",
        &format!("app identity {run} made"),
        &format!("app release {id} started"),
        "the signing identity handed to job job-1",
        "archive taken from job job-1",
        "sent to App Store Connect",
        "is in TestFlight",
    ] {
        assert!(audit.contains(line), "{line} in {audit}");
    }
    p.keeps_no_secret();
}

#[test]
fn a_call_that_is_not_the_builds_own_is_refused() {
    let p = Place::new("");
    p.with_identity(1);
    let id = p.building(3);
    let start = || Job::new("start", &id);
    let before = all_text(&p.site);
    let fetched = p.world.asked("GET /.well-known/jwks");
    let s = at_min(4).now_ms / 1000;
    for (why, call) in [
        ("build", start().with("build_number", json!(4))),
        (
            "commit",
            start().with("build_commit", json!("b".repeat(40))),
        ),
        ("pipeline", start().with("pipeline_slug", json!("other"))),
        (
            "organization",
            start().with("organization_slug", json!("other")),
        ),
        ("branch", start().with("build_branch", json!("other"))),
        (
            "audience",
            start().with("aud", json!("https://home-b.example.test/_pigeon/apps/job")),
        ),
        (
            "issuer",
            start().with("iss", json!("https://agent.example.test")),
        ),
        (
            "expired",
            start()
                .with("iat", json!(s - 900))
                .with("nbf", json!(s - 900))
                .with("exp", json!(s - 300)),
        ),
        ("no job", start().with("job_id", Value::Null)),
        ("release", Job::new("start", "20261225-app-000000")),
        ("path", Job::new("start", "../identity")),
        (
            "host",
            Job {
                host: "home-b.example.test",
                ..start()
            },
        ),
        (
            "step",
            Job {
                step: "key",
                ..start()
            },
        ),
        (
            "too long",
            Job {
                length: Some(1 << 20),
                ..start()
            },
        ),
    ] {
        assert!(p.call(&call, 4).is_err(), "{why}");
    }
    // None of them made the Worker fetch a thing; a forged signature is found by the keys.
    assert_eq!(p.world.asked("GET /.well-known/jwks"), fetched);
    let forged = Job {
        signer: URL_SAFE_NO_PAD.encode([0xc5; 256]),
        ..start()
    };
    let e = p.call(&forged, 4).expect_err("forged");
    assert!(e.contains("signature"), "{e}");
    // Not before its turn either.
    p.call(&Job::new("identity", &id), 4).expect_err("no start");
    p.call(&Job::new("upload", &id).sends(IPA), 4)
        .expect_err("no start");
    assert_eq!(all_text(&p.site), before);
    p.call(&start(), 4).expect("its own");
}

#[test]
fn a_space_that_selects_no_app_answers_no_job() {
    let p = Place::new("");
    p.with_identity(1);
    let id = p.building(3);
    let (record, settings) = by_role();
    let p = Place {
        cfg: config_of(&record, &settings),
        ..p
    };
    let e = p.call(&Job::new("start", &id), 4).expect_err("refused");
    assert!(e.contains("selects no app"), "{e}");
    assert_eq!(p.tick(4), crate::apps::Tick::default());
}

#[test]
fn the_identity_is_handed_out_once() {
    let p = Place::new("");
    p.with_identity(1);
    let id = p.building(3);
    p.call(&Job::new("start", &id), 4).expect("start");
    p.call(&Job::new("identity", &id).with("job_id", json!("job-2")), 4)
        .expect_err("another job");
    p.call(&Job::new("identity", &id), 4).expect("once");
    for call in [
        Job::new("identity", &id),
        Job::new("start", &id),
        Job::new("identity", &id).with("job_id", json!("job-2")),
    ] {
        p.call(&call, 4).expect_err("replayed");
    }
    assert_eq!(p.release(&id).state, State::Signing);
    p.keeps_no_secret();
}

#[test]
fn an_archive_is_taken_whole_and_no_larger_than_said() {
    let p = Place::new("");
    p.with_identity(1);
    let id = p.building(3);
    p.call(&Job::new("start", &id), 4).expect("start");
    p.call(&Job::new("identity", &id), 4).expect("identity");
    let send = |b: &[u8]| Job::new("upload", &id).sends(b);
    for (why, call) in [
        (
            "hash",
            Job {
                sha256: Some("0".repeat(64)),
                ..send(IPA)
            },
        ),
        (
            "no hash",
            Job {
                sha256: Some(String::new()),
                ..send(IPA)
            },
        ),
        (
            "over 32 MiB",
            Job {
                length: Some(IPA_MAX + 1),
                ..send(IPA)
            },
        ),
        (
            "another length",
            Job {
                length: Some(9),
                ..send(IPA)
            },
        ),
        ("no zip", send(b"not a zip")),
        ("empty", send(b"")),
        ("another job", send(IPA).with("job_id", json!("job-2"))),
    ] {
        p.call(&call, 5).expect_err(why);
        assert!(p.site.keys(ARCHIVES).is_empty(), "{why}");
    }
    assert_eq!(p.release(&id).state, State::Signing);
    p.call(&send(IPA), 5).expect("whole");
    p.call(&send(b"PK\x03\x04other"), 5).expect_err("another");
}

#[test]
fn one_at_a_time() {
    let p = Place::new("");
    let refused = |s: Subject, word: &str| {
        let (status, v) = propose(&p.console(), s);
        assert_ne!(status, 200, "{v}");
        assert!(v.to_string().contains(word), "{v}");
    };
    // No release before there is an identity.
    refused(p.start_subject(1), "pigeon app identity");
    p.with_identity(1);
    // Two proposed before either runs: the second finds the first under way.
    let two: Vec<String> = [3, 4]
        .map(|min| {
            let (status, v) = propose(&p.console(), p.start_subject(min));
            assert_eq!(status, 200, "{v}");
            v["id"].as_str().unwrap().to_owned()
        })
        .into();
    let console = p.console();
    for (n, id) in two.iter().enumerate() {
        p.owner.approve(&console, id, n as u32 + 9, &at_min(4));
    }
    block(console.alarm(&at_min(4), &two));
    let states: Vec<Status> = two
        .iter()
        .map(|id| super::writes::kept(&p.site, id).status)
        .collect();
    assert_eq!(states.iter().filter(|s| **s == Status::Applied).count(), 1);
    p.tick(4);
    p.tick(5);
    assert_eq!(p.world.builds.borrow().len(), 1);
    refused(p.start_subject(6), "one at a time");
    refused(p.identity_subject(6), "one at a time");
}

#[test]
fn a_write_that_is_not_the_records_app_or_has_no_icon_is_refused_when_proposed() {
    let p = Place::new("");
    p.with_identity(1);
    let (s, app) = p.asked();
    let mut other = s.clone();
    other.bundle_id = "test.other.app".into();
    let icon = stage(&p.site, &pigeon_apps::icon::sample());
    let text = stage(&p.site, b"not an icon");
    for (s, icon, word) in [
        (&other, &icon, "the record selects"),
        (&s, &"0".repeat(64), "not staged"),
        (&s, &text, "PNG"),
    ] {
        let subject = asks::start("rough-pear", s, &app, icon, COMMIT, &at_min(3)).unwrap();
        let (status, v) = propose(&p.console(), subject);
        assert_ne!(status, 200, "{v}");
        assert!(v.to_string().contains(word), "{word} in {v}");
    }
}

#[test]
fn a_lost_answer_is_looked_up_and_nothing_is_done_twice() {
    let p = Place::new("");
    let lose = |what: &'static str| *p.world.lose.borrow_mut() = Some(what);
    let run = p.approved(p.identity_subject(1), 1);
    p.tick(1);
    p.world.deploy(&p.api);
    lose("POST /v1/certificates");
    p.tick(2);
    assert_eq!(p.run(&run).stage, Stage::Key);
    lose("POST /v1/profiles");
    p.tick(3);
    p.tick(4);
    assert_eq!(p.run(&run).stage, Stage::Done, "{:?}", p.run(&run).why);
    assert_eq!(p.world.asked("POST /v1/certificates"), 1);
    assert_eq!(
        (*p.world.keys.borrow(), p.api.secrets.borrow().len()),
        (1, 1)
    );

    let id = p.approved(p.start_subject(5), 5);
    lose("POST /v2/organizations");
    p.tick(5);
    assert_eq!(p.release(&id).state, State::Queued);
    p.tick(6);
    assert_eq!(p.release(&id).state, State::Building);
    assert_eq!(p.world.builds.borrow().len(), 1);

    p.call(&Job::new("start", &id), 7).expect("start");
    p.call(&Job::new("identity", &id), 7).expect("identity");
    p.call(&Job::new("upload", &id).sends(IPA), 7)
        .expect("upload");
    lose("POST /v1/buildUploads");
    p.tick(7);
    lose("PATCH /v1/buildUploadFiles");
    p.tick(8);
    p.tick(9);
    assert_eq!(p.release(&id).state, State::Processing);
    assert_eq!(p.world.uploads.borrow().len(), 1);
    assert_eq!(p.world.parts.borrow().concat(), IPA);
    p.keeps_no_secret();
}

#[test]
fn a_second_identity_keeps_the_key_and_turns_on_what_the_app_needs_now() {
    let p = Place::new("");
    p.with_identity(1);
    let first = p.identity();
    // Signing in and being told are turned on in the record.
    let p = Place {
        cfg: app_config(
            "sign_in = true\npush = true\napns_key = \"${APNS_KEY}\"\napns_key_id = \"0000000000\"",
        ),
        ..p
    };
    // The profile there was made without them: no release on it.
    let (status, v) = propose(&p.console(), p.start_subject(3));
    assert_ne!(status, 200, "{v}");
    assert!(v.to_string().contains("ASSOCIATED_DOMAINS"), "{v}");
    p.with_identity(4);
    let second = p.identity();
    assert_eq!(
        (*p.world.keys.borrow(), p.api.secrets.borrow().len()),
        (1, 1)
    );
    assert_eq!(second.key, first.key);
    assert_eq!(second.certificate, first.certificate);
    assert_ne!(second.profile, first.profile);
    assert_eq!(
        second.capabilities,
        ["ASSOCIATED_DOMAINS", "PUSH_NOTIFICATIONS"]
    );
    let id = p.building(6);
    p.call(&Job::new("start", &id), 7).expect("start");
    let v = p.call(&Job::new("identity", &id), 7).expect("identity");
    assert_eq!(v["profile_uuid"], second.profile.uuid);
}

#[test]
fn an_ended_certificate_or_a_key_that_is_not_its_own_gets_a_new_one() {
    let p = Place::new("");
    *p.world.ends.borrow_mut() = "2026-12-04T13:00:00.000+00:00".into();
    let run = p.approved(p.identity_subject(1), 1);
    p.tick(1);
    p.world.deploy(&p.api);
    p.tick(2);
    assert_eq!(p.run(&run).stage, Stage::Done);
    assert!(!p.identity().certificate_holds(at_min(3).now_ms));
    *p.world.ends.borrow_mut() = "2027-12-25T00:00:00.000+00:00".into();
    p.with_identity(3);
    assert_eq!(*p.world.keys.borrow(), 2);
    assert!(p.identity().certificate_holds(at_min(5).now_ms));
    // Another key was put there meanwhile: it is certified itself, not replaced.
    p.world
        .secrets
        .borrow_mut()
        .insert("APPLE_DIST_KEY".into(), der::pem_of(&rsa(77)));
    let run = p.approved(p.identity_subject(6), 6);
    p.tick(6);
    assert_eq!(p.run(&run).stage, Stage::Done);
    assert_eq!(*p.world.keys.borrow(), 2);
    assert_eq!(p.world.certificates.borrow().len(), 3);
}

#[test]
fn a_build_that_ends_or_says_so_fails_the_release() {
    let p = Place::new("");
    p.with_identity(1);
    let id = p.building(3);
    *p.world.build_state.borrow_mut() = "failed".into();
    p.tick(9);
    let r = p.release(&id);
    assert_eq!(r.state, State::Failed);
    assert!(r.why.unwrap().contains("failed"));
    assert!(p.site.keys(ICONS).is_empty());
    p.call(&Job::new("start", &id), 9).expect_err("over");

    *p.world.build_state.borrow_mut() = "running".into();
    let id = p.building(10);
    p.call(&Job::new("start", &id), 11).expect("start");
    let fail = Job::new("fail", &id).sends(br#"{"why":"xcodebuild\nstopped"}"#);
    p.call(&fail.clone().with("job_id", json!("job-2")), 11)
        .expect_err("another job");
    p.call(&fail, 11).expect("said");
    assert_eq!(
        p.release(&id).why.as_deref(),
        Some("the build said: xcodebuild stopped")
    );
    // Its number is not given out again.
    let id = p.building(12);
    assert_eq!(p.release(&id).build_number, Some(9));
}
