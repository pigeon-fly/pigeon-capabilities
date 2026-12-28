//! Running exactly a plan: authorized, its steps in order (the running Worker's own upload
//! last), the ledger written after each. Merged from the two first hosts' own runs.
//!
//! The run's bytes are never in its effects: the site's objects are written from what was
//! staged or built by SHA-256 ([`Effect::PutStaged`]) and the Worker's modules are loaded by
//! the runtime from the bundle's hashes ([`Effect::Upload`]), checked against its digest.
//! Resumable: a step that fails stops the run with the ledger as far as it got; a new plan
//! then starts from there.

use pigeon_kit::{Problem, Problems};
use pigeon_spaces::host::{HostSettings, Location};
use pigeon_spaces_host::Read;
use pigeon_spaces_names::lend::Leases;
use pigeon_spaces_plan::artifacts::{ArtifactsStep, SeenArtifacts, SeenQueue, SeenSubscription};
use pigeon_spaces_plan::host::run::{Authorization, BUNDLE_FILES, BundleRef, in_order};
use pigeon_spaces_plan::host::{Carries, HostPlan, HostStep, unsupported};
use pigeon_spaces_plan::{Ledger, Step};
use pigeon_web::publish::{self, Manifest};
use serde::{Deserialize, Serialize};

use super::{Effect, Halt, Job, Key, Outcome, Script, stop};
use crate::apply::{bindings_for, calls, container_for, migration_for};
use crate::containers::{Container, PREPARE_TRIES, PREPARE_WAIT_MS, Prepared};
use crate::seen::Ids;
use crate::{Account, Binding, KEEP_SECRETS};

/// The plain-text binding the forward destination is uploaded as.
pub const FORWARD_TO: &str = "FORWARD_TO";

/// The plain-text binding the space's record and settings are uploaded as: what the runtime's
/// one Worker serves the space by. A text longer than [`TEXT_MAX`] goes on in `PIGEON_SPACE_2`,
/// `PIGEON_SPACE_3`… ([`space_parts`], [`joined_space`]).
pub const SPACE_BINDING: &str = "PIGEON_SPACE";

/// The most bytes of the space's text one binding holds: Cloudflare refuses a text binding over
/// 5 KiB (5,120 bytes; its error 10054).
pub const TEXT_MAX: usize = 5_000;

/// The first runtime that reads a space's text in more than one binding.
pub const SPLIT_FROM: (u64, u64, u64) = (0, 23, 3);

/// The name of the space text's binding `n`, from 1.
fn part_name(n: usize) -> String {
    match n {
        1 => SPACE_BINDING.to_owned(),
        n => format!("{SPACE_BINDING}_{n}"),
    }
}

/// The space's text as its bindings, in order: one when it fits, so a space that fits is
/// uploaded, and its bundle's digest made, as before.
pub fn space_parts(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut rest = text;
    loop {
        let mut at = rest.len().min(TEXT_MAX);
        while !rest.is_char_boundary(at) {
            at -= 1;
        }
        let (part, after) = rest.split_at(at);
        out.push((part_name(out.len() + 1), part.to_owned()));
        if after.is_empty() {
            return out;
        }
        rest = after;
    }
}

/// The space's text joined again from its bindings, as `var` reads each: untrimmed, since a part
/// may start or end with a space. None when the first is not there.
pub fn joined_space(var: impl Fn(&str) -> Option<String>) -> Option<String> {
    let mut out = var(SPACE_BINDING)?;
    let mut n = 2;
    while let Some(part) = var(&part_name(n)).filter(|p| !p.is_empty()) {
        out.push_str(&part);
        n += 1;
    }
    Some(out)
}

/// Refuses `texts` that hold the space's text in more than one binding when runtime `version`
/// reads only the first (before [`SPLIT_FROM`]): that Worker would serve nothing, its console
/// included. An empty or unreadable version is not known and passes.
pub fn check_split(version: &str, texts: &[(String, String)]) -> Result<(), Problems> {
    let second = part_name(2);
    if !texts.iter().any(|(n, _)| *n == second) {
        return Ok(());
    }
    let mut parts = version.split('.').map(|p| p.parse::<u64>());
    let old = matches!(
        (parts.next(), parts.next(), parts.next()),
        (Some(Ok(a)), Some(Ok(b)), Some(Ok(c))) if (a, b, c) < SPLIT_FROM
    );
    if !old {
        return Ok(());
    }
    let (a, b, c) = SPLIT_FROM;
    let bytes: usize = texts
        .iter()
        .filter(|(n, _)| n.starts_with(SPACE_BINDING))
        .map(|(_, t)| t.len())
        .sum();
    Err(Problems::one(Problem::error(
        super::codes::JOB,
        format!(
            "the space's record and settings take {bytes} bytes without their comments, over the \
             {TEXT_MAX} one text binding holds, and runtime {version} reads only one: upgrade to \
             runtime {a}.{b}.{c} or later first, with a record that fits, then add to it"
        ),
    )))
}

/// Runs an approved plan.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RunPlan {
    pub plan: HostPlan,
    pub auth: Authorization,
    /// The key a bootstrap runs on, in words.
    pub bootstrap: String,
    pub account: String,
    pub settings: HostSettings,
    pub carries: Carries,
    /// What was read for the plan.
    pub read: Read,
    #[serde(default)]
    pub ids: Ids,
    /// The site's build, when the plan publishes it.
    #[serde(default)]
    pub site: Option<Manifest>,
    /// The Worker bundle, by its modules' hashes and digest.
    #[serde(default)]
    pub bundle: Option<BundleRef>,
    /// The plain-text bindings the Worker is uploaded with, covered by the bundle's digest:
    /// the forward destination, the space.
    #[serde(default)]
    pub texts: Vec<(String, String)>,
    /// The lease table the plan writes.
    #[serde(default)]
    pub leases: Option<Leases>,
    /// The Worker running this, whose upload goes last (the executor replaces itself).
    #[serde(default)]
    pub upload_last: Option<String>,
    /// The buckets a publish writes through the API with `key`, not a binding: ones the Worker
    /// running this does not bind (a site's new bucket, bound by the Worker uploaded last).
    #[serde(default)]
    pub unbound: Vec<String>,
    pub key: Key,
}

/// What a run ends with: the ledger, and the account as the run left it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Ran {
    pub ledger: Ledger,
    pub read: Read,
}

impl Job for RunPlan {
    type Done = Ran;
    const NAME: &'static str = "cloud.cloudflare.run";

    fn run(&self, cx: &mut Script<'_>) -> Result<Ran, Halt> {
        let mut r = Running {
            job: self,
            read: self.read.clone(),
        };
        self.auth.check(&self.plan)?;
        cx.say(format!("authorized: {}", self.auth.words(&self.bootstrap)));
        for step in in_order(&self.plan, self.upload_last.as_deref()) {
            r.step(cx, step)?;
        }
        // The ledger once more, now its bucket surely exists.
        let l = r.read.ledger.clone();
        r.record_ledger(cx, &l)?;
        cx.say("applied");
        Ok(Ran {
            ledger: r.read.ledger.clone(),
            read: r.read,
        })
    }
}

/// The text a forward destination and a space are uploaded with, covered by the digest.
pub fn texts(forward_to: Option<&str>, space: Option<&str>) -> Vec<(String, String)> {
    let mut out = Vec::new();
    if let Some(f) = forward_to {
        out.push((FORWARD_TO.to_owned(), f.to_owned()));
    }
    if let Some(s) = space {
        out.extend(space_parts(s));
    }
    out
}

/// How many objects a publish writes between keeping what landed ([`publish::landed`]).
pub const PUT_BATCH: usize = 10;

/// The run's name in what it keeps: its proposal, or `bootstrap`.
fn run_id(auth: &Authorization) -> String {
    match auth {
        Authorization::Approved { proposal, .. } => proposal.clone(),
        Authorization::Bootstrap => "bootstrap".into(),
    }
}

/// A publish under way: what it keeps as it goes, so a run that stops partway is resumed by
/// diff (the next plan puts only what did not land) and says how far it got.
struct Progress<'a> {
    old: Option<Manifest>,
    built: &'a Manifest,
    bucket: &'a str,
    loc: &'a Location,
    run: String,
    of: usize,
    /// Whether it kept anything, to be cleared at the end.
    kept: bool,
}

impl Progress<'_> {
    /// Keeps the manifest of what the bucket holds with `landed` written, and how far it got.
    fn keep(&mut self, cx: &mut Script<'_>, landed: &[String]) -> Result<(), Halt> {
        let m = publish::landed(self.old.as_ref(), self.built, self.bucket, landed);
        cx.put_json(&self.loc.bucket, &self.loc.key, &m)?;
        let l = publish::Landed {
            run: self.run.clone(),
            output: self.built.output.clone(),
            put: landed.len() as u64,
            of: self.of as u64,
        };
        cx.put_json(&self.loc.bucket, &publish::landed_key(&self.loc.key), &l)?;
        self.kept = true;
        Ok(())
    }

    /// The halt of a publish that stopped with `landed` written: what landed is kept first
    /// (when keeping it fails, the first failure is the one said), then the stop says how far
    /// it got. A halt asking for an effect passes as it is.
    fn stopped(&mut self, cx: &mut Script<'_>, landed: &[String], h: Halt) -> Halt {
        let Halt::Stop(p) = h else {
            return h;
        };
        if !landed.is_empty()
            && let Err(Halt::Ask(e)) = self.keep(cx, landed)
        {
            return Halt::Ask(e);
        }
        let words = publish::Landed {
            run: self.run.clone(),
            output: self.built.output.clone(),
            put: landed.len() as u64,
            of: self.of as u64,
        }
        .words();
        let mut out = Problems::one(Problem::error(
            super::codes::JOB,
            format!(
                "the publish {words}: what landed is kept with the site's manifest, so the \
                 next proposal puts only the rest"
            ),
        ));
        out.extend(p);
        Halt::Stop(out)
    }
}

struct Running<'a> {
    job: &'a RunPlan,
    read: Read,
}

fn under(line: &str, h: Halt) -> Halt {
    match h {
        Halt::Stop(p) => {
            let mut out = Problems::one(Problem::error(super::codes::JOB, line.to_owned()));
            out.extend(p);
            Halt::Stop(out)
        }
        ask => ask,
    }
}

impl Running<'_> {
    fn ready(&self, loc: &Location) -> bool {
        self.read.has_bucket(loc)
    }

    fn record_ledger(&mut self, cx: &mut Script<'_>, ledger: &Ledger) -> Result<(), Halt> {
        self.read.ledger = ledger.clone();
        let loc = &self.job.settings.ledger;
        if self.ready(loc) {
            cx.put_json(&loc.bucket, &loc.key, ledger)?;
        }
        Ok(())
    }

    fn step(&mut self, cx: &mut Script<'_>, step: &HostStep) -> Result<(), Halt> {
        cx.say(format!("- {}", step.line()));
        let job = self.job;
        match step {
            HostStep::Space(s) => {
                self.space(cx, s).map_err(|h| under(&s.line(), h))?;
                let next = self.read.ledger.after(s);
                self.record_ledger(cx, &next)?;
            }
            HostStep::Publish(p) => {
                let built = job
                    .site
                    .as_ref()
                    .ok_or_else(|| stop("the site's manifest was not given"))?;
                if built.digest() != p.manifest {
                    return Err(stop(
                        "the site's manifest is not the one the plan publishes",
                    ));
                }
                let through_api = job.unbound.contains(&p.bucket);
                if through_api && job.key == Key::None {
                    return Err(stop(format!(
                        "bucket {} is not bound to this Worker and the run has no key to write it with",
                        p.bucket
                    )));
                }
                let order = publish::put_order(&p.put, built);
                let mut progress = Progress {
                    old: self.read.manifest.clone(),
                    built,
                    bucket: &p.bucket,
                    loc: &job.settings.manifest,
                    run: run_id(&job.auth),
                    of: order.len(),
                    kept: false,
                };
                for (i, key) in order.iter().enumerate() {
                    let e = built
                        .objects
                        .get(key)
                        .ok_or_else(|| stop(format!("{key} is not in the manifest")))?;
                    let put = cx.done(if through_api {
                        Effect::PutStagedApi {
                            bucket: p.bucket.clone(),
                            key: key.clone(),
                            sha256: e.sha256.clone(),
                            content_type: e.content_type.clone(),
                            cache_control: Some(e.cache_control.clone()),
                            with: job.key.clone(),
                        }
                    } else {
                        Effect::PutStaged {
                            bucket: p.bucket.clone(),
                            key: key.clone(),
                            sha256: e.sha256.clone(),
                            content_type: e.content_type.clone(),
                            cache_control: Some(e.cache_control.clone()),
                        }
                    });
                    if let Err(h) = put {
                        return Err(progress.stopped(cx, &order[..i], h));
                    }
                    let n = i + 1;
                    // Kept every batch, once the objects are all written (before the pages),
                    // and before the deletes.
                    let page = |k: &String| {
                        built
                            .objects
                            .get(k)
                            .is_some_and(|e| publish::is_page(&e.content_type))
                    };
                    let pages_next = !page(key) && order.get(n).is_some_and(page);
                    let more = n < order.len() || !p.delete.is_empty();
                    if more && (n % PUT_BATCH == 0 || pages_next || n == order.len()) {
                        progress.keep(cx, &order[..n])?;
                    }
                }
                for key in &p.delete {
                    let gone = if through_api {
                        cx.call(
                            Account::new(&job.account).delete_object(&p.bucket, key),
                            &job.key,
                        )
                    } else {
                        cx.done(Effect::Delete {
                            bucket: p.bucket.clone(),
                            key: key.clone(),
                        })
                    };
                    if let Err(h) = gone {
                        return Err(progress.stopped(cx, &order, h));
                    }
                }
                // Kept with the bucket it went to, so a move to another bucket puts everything.
                let kept = Manifest {
                    bucket: Some(p.bucket.clone()),
                    ..built.clone()
                };
                let loc = &job.settings.manifest;
                cx.put_json(&loc.bucket, &loc.key, &kept)?;
                if progress.kept {
                    cx.done(Effect::Delete {
                        bucket: loc.bucket.clone(),
                        key: publish::landed_key(&loc.key),
                    })?;
                }
                self.read.manifest = Some(kept);
            }
            HostStep::Leases(w) => {
                let leases = job
                    .leases
                    .as_ref()
                    .ok_or_else(|| stop("the lease table was not given"))?;
                if w.digest != leases.digest() {
                    return Err(stop(
                        "the lease table changed since the plan was made: plan again",
                    ));
                }
                cx.put_json(&w.bucket, &w.key, leases)?;
                self.read.leases = Some(leases.clone());
            }
            HostStep::LendKey {
                worker,
                bucket,
                key,
            } => {
                let public = match cx.ask(Effect::LendKey {
                    worker: worker.clone(),
                    bucket: bucket.clone(),
                    object: key.clone(),
                    key: job.key.clone(),
                })? {
                    Outcome::Public { public } => public,
                    Outcome::Failed { message } => {
                        return Err(stop(format!("the lending key: {message}")));
                    }
                    other => return Err(stop(format!("the lending key was answered {other:?}"))),
                };
                cx.say(format!("  the lending key's public half: {public}"));
                self.read.lend_key = Some(public);
            }
            HostStep::TrustKey {
                worker,
                bucket,
                key,
            } => {
                let public = match cx.ask(Effect::TrustKey {
                    worker: worker.clone(),
                    bucket: bucket.clone(),
                    object: key.clone(),
                    key: job.key.clone(),
                })? {
                    Outcome::Public { public } => public,
                    Outcome::Failed { message } => {
                        return Err(stop(format!("the trust key: {message}")));
                    }
                    other => return Err(stop(format!("the trust key was answered {other:?}"))),
                };
                cx.say(format!(
                    "  the trust key: kid {}, public half {public}",
                    pigeon_spaces::trust::key_id(&public)
                ));
                self.read.trust_key = Some(public);
            }
            HostStep::Artifacts(a) => self.artifacts(cx, a).map_err(|h| under(&a.line(), h))?,
            HostStep::Published { .. }
            | HostStep::LeasesWritten { .. }
            | HostStep::LendKeyMade { .. }
            | HostStep::TrustKeyMade { .. } => {}
        }
        Ok(())
    }

    /// One of the space's Artifacts parts made (plan.md A1); what it made is kept in the read,
    /// so the Queue made first is the one its consumer and subscriptions name.
    fn artifacts(&mut self, cx: &mut Script<'_>, a: &ArtifactsStep) -> Result<(), Halt> {
        let job = self.job;
        let api = Account::new(&job.account);
        let key = &job.key;
        let seen = self
            .read
            .account
            .artifacts
            .get_or_insert_with(Default::default);
        let queue_id = |seen: &SeenArtifacts, queue: &str| {
            seen.queue
                .as_ref()
                .map(|q| q.id.clone())
                .ok_or_else(|| stop(format!("Queue {queue} is not there")))
        };
        match a {
            ArtifactsStep::Namespace { namespace } => {
                cx.call(api.create_namespace(namespace), key)?;
                seen.namespace = true;
            }
            ArtifactsStep::Repo {
                namespace,
                repo,
                default_branch,
            } => {
                cx.call(api.create_repo(namespace, repo, default_branch), key)?;
                seen.repos.push(repo.clone());
            }
            ArtifactsStep::Fork {
                namespace,
                from,
                repo,
            } => {
                cx.call(api.fork_repo(namespace, from, repo), key)?;
                seen.repos.push(repo.clone());
            }
            ArtifactsStep::Queue { queue } => {
                let q = cx.call(api.create_queue(queue), key)?;
                seen.queue = Some(SeenQueue {
                    id: q.queue_id,
                    consumers: Vec::new(),
                });
            }
            ArtifactsStep::Consumer { queue, worker } => {
                let id = queue_id(seen, queue)?;
                cx.call(api.add_consumer(&id, worker), key)?;
                if let Some(q) = seen.queue.as_mut() {
                    q.consumers.push(worker.clone());
                }
            }
            ArtifactsStep::Subscribe {
                queue,
                namespace,
                repo,
            } => {
                let id = queue_id(seen, queue)?;
                cx.call(api.subscribe_pushes(&id, namespace, repo), key)?;
                seen.subscriptions.push(SeenSubscription {
                    id: String::new(),
                    namespace: namespace.clone(),
                    repo: repo.clone(),
                    events: vec![pigeon_spaces_plan::artifacts::PUSHED.into()],
                });
            }
        }
        Ok(())
    }

    fn space(&mut self, cx: &mut Script<'_>, s: &Step) -> Result<(), Halt> {
        let job = self.job;
        let api = Account::new(&job.account);
        if unsupported(job.carries, s) {
            return Err(stop(format!("this host cannot apply {}", s.name())));
        }
        let Step::UploadWorker { name, .. } = s else {
            for call in calls(&api, &self.read.account, &job.ids, s)? {
                cx.call(call, &job.key)?;
            }
            if let Step::CreateBucket { name, .. } = s {
                self.read.account.buckets.push(name.clone());
            }
            if let Step::ExpireBucket { name } = s {
                self.read.account.expiring.push(name.clone());
            }
            if let Step::TidyBucket { name } = s {
                self.read.account.tidy.push(name.clone());
            }
            if let Step::DeleteBucket { name } = s {
                self.read.account.buckets.retain(|b| b != name);
                self.read.account.expiring.retain(|b| b != name);
            }
            if let Step::LockBucket {
                name,
                retention_days,
                ..
            } = s
            {
                let locks = &mut self.read.account.locks;
                locks.retain(|l| l.bucket != *name);
                locks.push(pigeon_spaces_plan::account::SeenLock {
                    bucket: name.clone(),
                    locked: true,
                    retention_days: *retention_days,
                });
            }
            return Ok(());
        };
        let bundle = job
            .bundle
            .as_ref()
            .ok_or_else(|| stop("the plan uploads the Worker and no bundle was given"))?;
        bundle.check_files()?;
        let digest = bundle
            .digest
            .clone()
            .ok_or_else(|| stop("the bundle names no digest"))?;
        check_split(&job.settings.runtime, &job.texts)?;
        let forward_to = job
            .texts
            .iter()
            .find(|(n, _)| n == FORWARD_TO)
            .map(|(_, t)| t.as_str());
        let mut bindings = bindings_for(&job.settings, s, forward_to);
        for (n, t) in job.texts.iter().filter(|(n, _)| n != FORWARD_TO) {
            bindings.push(Binding::PlainText {
                name: n.clone(),
                text: t.clone(),
            });
        }
        let migration = migration_for(s, &self.read.account);
        // The image first: one the registry does not hold stops the run with nothing changed.
        let container = container_for(&api, s);
        let mut scheduled = true;
        if let Some(c) = &container {
            self.image_ready(cx, &api, c)?;
            // The upload may restart the executor running this, so the container application is
            // made before it when the class is there already, as it is after a run cut short.
            scheduled = self.application(cx, &api, name, c)?;
        }
        let call = api.upload_worker_migrating(
            name,
            BUNDLE_FILES[0].0,
            &job.settings.compatibility_date,
            &bindings,
            KEEP_SECRETS,
            migration.as_ref(),
            container.as_ref(),
            crate::apply::cpu_ms_for(s),
            vec![],
        )?;
        let crate::Call { request, read } = call;
        let what = request.what();
        let answer = match cx.ask(Effect::Upload {
            request,
            bundle: bundle.clone(),
            digest: digest.clone(),
            texts: job.texts.clone(),
            key: job.key.clone(),
        })? {
            Outcome::Answer { status, body } => {
                let bytes = match body {
                    serde_json::Value::String(s) => s.into_bytes(),
                    v => serde_json::to_vec(&v).unwrap_or_default(),
                };
                crate::Response::new(status, bytes)
            }
            Outcome::Failed { message } => return Err(stop(format!("{what}: {message}"))),
            other => return Err(stop(format!("{what} was answered {other:?}"))),
        };
        read(&answer)?;
        // Before the upload is recorded: a run cut short here is not taken for finished, and
        // the next proposal uploads again and makes the application first.
        if let Some(c) = &container
            && !scheduled
        {
            let mut tries = 0;
            while !self.application(cx, &api, name, c)? {
                tries += 1;
                if tries == NAMESPACE_TRIES {
                    return Err(stop(format!(
                        "the Worker is uploaded, but its Durable Object {} is not listed yet, so \
                         its container application is not made: propose again",
                        c.class
                    )));
                }
                cx.done(Effect::Pause {
                    ms: NAMESPACE_WAIT_MS,
                })?;
            }
        }
        if let Some(m) = &migration
            && let Some(w) = self
                .read
                .account
                .workers
                .iter_mut()
                .find(|w| w.name == *name)
        {
            w.migration_tag = Some(m.new_tag.clone());
        }
        self.read.uploads.bundles.insert(name.clone(), digest);
        let loc = &job.settings.uploads;
        if self.ready(loc) {
            let uploads = self.read.uploads.clone();
            cx.put_json(&loc.bucket, &loc.key, &uploads)?;
        }
        Ok(())
    }
}

/// How often, and how far apart, a Durable Object just made is looked for in the account's list.
const NAMESPACE_TRIES: usize = 5;
const NAMESPACE_WAIT_MS: u64 = 2_000;

impl Running<'_> {
    /// Waits until the registry says `c`'s image can start.
    fn image_ready(&self, cx: &mut Script<'_>, api: &Account, c: &Container) -> Result<(), Halt> {
        for _ in 0..PREPARE_TRIES {
            if cx.call(api.prepare_image(&c.image), &self.job.key)? == Prepared::Ready {
                cx.say("  the container image is ready");
                return Ok(());
            }
            cx.done(Effect::Pause {
                ms: PREPARE_WAIT_MS,
            })?;
        }
        Err(stop(format!(
            "the container image is still being made ready after {} minutes, and the Worker is \
             not uploaded: propose again in a few minutes",
            PREPARE_WAIT_MS * PREPARE_TRIES as u64 / 60_000
        )))
    }

    /// The container application over `worker`'s class, found or made; false when the account
    /// does not list the class yet.
    fn application(
        &self,
        cx: &mut Script<'_>,
        api: &Account,
        worker: &str,
        c: &Container,
    ) -> Result<bool, Halt> {
        let key = &self.job.key;
        let Some(namespace) = cx
            .all(api.namespaces(), key)?
            .into_iter()
            .find(|n| n.is(worker, &c.class))
        else {
            return Ok(false);
        };
        match cx.call(api.container_application(&namespace.id), key)? {
            Some(a) => a.check(&namespace.id)?,
            None => {
                cx.call(
                    api.create_container_application(&c.name, &namespace.id),
                    key,
                )?;
                cx.say(format!("  made the container application {}", c.name));
            }
        }
        Ok(true)
    }
}

/// The bundle's digest with the texts it is uploaded with: as `spaces.plan`'s `bundle_digest`
/// for the forward destination alone, each further text added by its name.
pub fn digest_with<'a>(
    modules: impl IntoIterator<Item = (&'a str, &'a [u8])>,
    texts: &[(String, String)],
) -> String {
    use sha2::{Digest as _, Sha256};
    let mut h = Sha256::new();
    for (name, bytes) in modules {
        h.update(name.as_bytes());
        h.update([0]);
        h.update((bytes.len() as u64).to_be_bytes());
        h.update(bytes);
    }
    for (n, t) in texts {
        h.update(b"\0");
        h.update(n.as_bytes());
        h.update(b"\0");
        h.update(t.as_bytes());
    }
    format!("sha256:{}", hex::encode(h.finalize()))
}

/// Whether `bundle`'s loaded modules with `texts` make `digest`.
pub fn check_digest<'a>(
    bundle: &BundleRef,
    modules: impl IntoIterator<Item = (&'a str, &'a [u8])>,
    texts: &[(String, String)],
    digest: &str,
) -> Result<(), Problems> {
    bundle.check_files()?;
    let d = digest_with(modules, texts);
    if d != digest {
        return Err(Problems::one(Problem::error(
            super::codes::EFFECT,
            format!("the bundle's modules make {d}, not {digest}"),
        )));
    }
    Ok(())
}
