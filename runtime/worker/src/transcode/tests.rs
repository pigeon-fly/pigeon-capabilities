//! The host against an index, a bucket and a container in memory: photos made and recorded, a
//! run in shards, an isolate or a container lost at every point, a stop and what continues it,
//! and what is refused.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;

use pigeon_content_renditions::{Record, Row};
use pigeon_media_transcode::{Ran, Text, WORK};
use pigeon_runtime_transport::transcodes::check_start;
use pigeon_spaces::Record as SpaceRecord;
use pigeon_spaces::host::HostSettings;
use pigeon_web_console::host::transcodes::TranscodeForm;
use sha2::{Digest, Sha256};

use super::host::{Held, IN_HAND, Runs, Stepper};
use super::index::{Grouped, RenditionsDb, answer_index};
use super::ports::{Bucket, Container, Index, Objects, Own};
use super::shell::{Found, Go};
use super::*;
use crate::import::ports::Clock;
use crate::store::memory::Memory;

const NOW: i64 = 1_798_243_200_000;

const RECORD: &str = r#"
id = "home-a"
title = "home-a"
account = { kind = "home" }

[capabilities."media.transcode"]
pin = "^0.1"
"#;

fn block<F: std::future::Future>(f: F) -> F::Output {
    pollster::block_on(f)
}

fn sha(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

fn image() -> String {
    format!("sha256:{}", "ab".repeat(32))
}

/// Path, or key, to bytes.
type Files = BTreeMap<String, Vec<u8>>;

/// Everything outside the objects, as it is while isolates come and go.
#[derive(Default)]
struct World {
    now: Cell<i64>,
    state: Memory,
    /// Each object's own store.
    own: RefCell<BTreeMap<String, BTreeMap<String, String>>>,
    /// The bucket: key to bytes.
    bucket: RefCell<BTreeMap<String, Vec<u8>>>,
    deleted: RefCell<Vec<String>>,
    index: RefCell<Vec<Grouped>>,
    rows: RefCell<BTreeMap<String, Row>>,
    /// Each object's container: its id and its files.
    containers: RefCell<BTreeMap<String, (String, Files)>>,
    begun: Cell<u32>,
    ended: Cell<u32>,
    /// Machines ordered, and at once or not.
    orders: RefCell<Vec<(String, bool)>>,
    told: Cell<u32>,
    unbound: Cell<bool>,
    /// Effects done so far, and what happens at one of them.
    done: Cell<u32>,
    at: Cell<Option<(u32, Mishap)>>,
    /// Commands are said to be under way this many times before they end.
    slow: Cell<u32>,
    asked_while_slow: Cell<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Mishap {
    /// The container is gone just before the effect.
    Container,
    /// The isolate is lost just after it: nothing the host would do next is done.
    Isolate,
    /// The bucket or the container says no, once.
    Refuses,
}

/// How a test loses an isolate: it unwinds, and only the world is left.
struct IsolateLost;

impl World {
    fn new(photos: usize) -> World {
        let w = World::default();
        w.now.set(NOW);
        for n in 0..photos {
            w.source(b"photo", n, "image/jpeg", b"\xff\xd8\xff\xe0\0\x10JFIF\0");
        }
        w.source(b"doc", 0, "application/pdf", b"%PDF-1.7");
        w
    }

    fn source(&self, name: &[u8], n: usize, mime: &str, head: &[u8]) {
        let mut bytes = head.to_vec();
        bytes.extend(name);
        bytes.extend(n.to_le_bytes());
        bytes.resize(5_000 + n, 7);
        let s = sha(&bytes);
        self.index
            .borrow_mut()
            .push((s.clone(), bytes.len() as u64, mime.into()));
        self.index.borrow_mut().sort();
        self.bucket
            .borrow_mut()
            .insert(pigeon_content::blob_key(&s).unwrap(), bytes);
    }

    /// Counts an effect: whether it goes through.
    fn before(&self, object: &str) -> Result<(), String> {
        match self.at.get() {
            Some((n, m)) if n == self.done.get() && m != Mishap::Isolate => {
                self.at.set(None);
                if m == Mishap::Container {
                    self.containers.borrow_mut().remove(object);
                }
                Err("it did not go through".into())
            }
            _ => Ok(()),
        }
    }

    fn after(&self) {
        let n = self.done.get();
        self.done.set(n + 1);
        self.now.set(self.now.get() + 500);
        if self.at.get() == Some((n, Mishap::Isolate)) {
            self.at.set(None);
            std::panic::resume_unwind(Box::new(IsolateLost));
        }
    }
}

impl Clock for World {
    fn now_ms(&self) -> i64 {
        self.now.get()
    }

    fn env(&self) -> Env {
        Env::test().with_now(self.now.get())
    }
}

impl RenditionsDb for World {
    fn rendition_tables(&self) -> Result<(), String> {
        Ok(())
    }

    fn sources(&self, after: &str, limit: u32) -> Result<Vec<Grouped>, String> {
        let all = self.index.borrow();
        let rest = all.iter().filter(|g| g.0.as_str() > after);
        Ok(rest.take(limit as usize).cloned().collect())
    }

    fn put_rendition(&self, row: &Row) -> Result<(), String> {
        self.rows.borrow_mut().insert(row.id.clone(), row.clone());
        Ok(())
    }
}

/// One object's view of the world.
struct At<'a>(&'a World, String);

impl Index for At<'_> {
    async fn ask(&self, body: &Value) -> Result<Value, String> {
        self.0.before(&self.1)?;
        let v = answer_index(self.0, body);
        self.0.after();
        v
    }
}

impl Own for At<'_> {
    fn get(&self, name: &str) -> Result<Option<String>, String> {
        Ok(self
            .0
            .own
            .borrow()
            .get(&self.1)
            .and_then(|o| o.get(name).cloned()))
    }

    fn put(&self, name: &str, text: &str) -> Result<(), String> {
        let mut own = self.0.own.borrow_mut();
        own.entry(self.1.clone())
            .or_default()
            .insert(name.into(), text.into());
        Ok(())
    }
}

impl Bucket for At<'_> {
    async fn head_bytes(&self, key: &str, length: u64) -> Result<Option<Vec<u8>>, String> {
        let b = self.0.bucket.borrow();
        Ok(b.get(key)
            .map(|v| v[..v.len().min(length as usize)].to_vec()))
    }

    async fn list(&self, prefix: &str) -> Result<Vec<pigeon_media_transcode::Kept>, String> {
        let b = self.0.bucket.borrow();
        Ok(b.iter()
            .filter(|(k, _)| k.starts_with(prefix))
            .map(|(k, v)| pigeon_media_transcode::Kept {
                key: k.clone(),
                size: v.len() as u64,
                sha256: Some(sha(v)),
            })
            .collect())
    }

    async fn text(&self, key: &str) -> Result<Option<String>, String> {
        let b = self.0.bucket.borrow();
        Ok(b.get(key).map(|v| String::from_utf8(v.clone()).unwrap()))
    }

    async fn put_text(&self, t: &Text) -> Result<(), String> {
        self.0.before(&self.1)?;
        self.0
            .bucket
            .borrow_mut()
            .insert(t.key.clone(), t.text.clone().into_bytes());
        self.0.after();
        Ok(())
    }

    async fn create_text(&self, t: &Text) -> Result<bool, String> {
        self.0.before(&self.1)?;
        let fresh = !self.0.bucket.borrow().contains_key(&t.key);
        if fresh {
            self.0
                .bucket
                .borrow_mut()
                .insert(t.key.clone(), t.text.clone().into_bytes());
        }
        self.0.after();
        Ok(fresh)
    }

    async fn delete(&self, keys: &[String]) -> Result<(), String> {
        for k in keys {
            self.0.bucket.borrow_mut().remove(k);
            self.0.deleted.borrow_mut().push(k.clone());
        }
        Ok(())
    }
}

/// One command, on a container's files: what the picture tools would say.
fn tool(files: &mut BTreeMap<String, Vec<u8>>, c: &[String]) -> Ran {
    let last = c.last().unwrap().clone();
    let ok = |stdout: String, stderr: &str| Ran {
        exit: Some(0),
        stdout,
        stderr: stderr.into(),
    };
    let here = files.get(&last).cloned();
    match (c[0].as_str(), here) {
        ("sha256sum", Some(b)) => ok(format!("{}  {last}\n", sha(&b)), ""),
        ("stat", Some(b)) => ok(format!("{}\n", b.len()), ""),
        ("vipsheader", Some(_)) => {
            let (w, h, loader) = if last.ends_with("out.webp") {
                (2560, 1920, "webpload")
            } else {
                (4032, 3024, "jpegload")
            };
            ok(
                format!("width: {w}\nheight: {h}\nformat: uchar\nvips-loader: {loader}\n"),
                "",
            )
        }
        ("vipsthumbnail", _) => {
            let from = files[&format!("{WORK}/source")].clone();
            let to = last.split('[').next().unwrap().to_owned();
            files.insert(to, sha(&from).repeat(15).into_bytes());
            ok(String::new(), "")
        }
        ("ffmpeg", _) => ok(String::new(), "[ssim] SSIM Y:0.9 All:0.985000 (17)\n"),
        (name, _) => Ran {
            exit: Some(1),
            stderr: format!("{name}: no such file: {last}"),
            ..Ran::default()
        },
    }
}

impl Container for At<'_> {
    fn up(&self) -> Option<String> {
        self.0.containers.borrow().get(&self.1).map(|c| c.0.clone())
    }

    async fn begin(&self, named: &str) -> Result<String, String> {
        assert_eq!(named, image());
        self.0.before(&self.1)?;
        let id = match self.up() {
            Some(id) => id,
            None => {
                self.0.begun.set(self.0.begun.get() + 1);
                let id = format!("c{}", self.0.begun.get());
                let new = (id.clone(), BTreeMap::new());
                self.0.containers.borrow_mut().insert(self.1.clone(), new);
                id
            }
        };
        self.0.after();
        Ok(id)
    }

    async fn run(&self, go: &Go<'_>, _: u64) -> Result<Found, String> {
        self.0.before(&self.1)?;
        if self.0.slow.get() > 0 {
            self.0.slow.set(self.0.slow.get() - 1);
            self.0
                .asked_while_slow
                .set(self.0.asked_while_slow.get() + 1);
            self.0.now.set(self.0.now.get() + 15_000);
            return Ok(Found::Running);
        }
        let mut results = Vec::new();
        {
            let mut all = self.0.containers.borrow_mut();
            let files = &mut all.get_mut(&self.1).expect("a container is up").1;
            if go.fresh {
                files.clear();
            }
            for f in go.files {
                files.insert(f.path.clone(), f.text.clone().into_bytes());
            }
            for c in go.commands {
                let r = tool(files, c);
                let went = r.exit == Some(0);
                results.push(r);
                if !went {
                    break;
                }
            }
        }
        self.0.after();
        Ok(Found::Ended(results))
    }

    async fn put(&self, key: &str, size: u64, path: &str, fresh: bool) -> Result<(), String> {
        self.0.before(&self.1)?;
        {
            let bytes = self
                .0
                .bucket
                .borrow()
                .get(key)
                .cloned()
                .ok_or("no such object")?;
            assert_eq!(bytes.len() as u64, size);
            let mut all = self.0.containers.borrow_mut();
            let files = &mut all.get_mut(&self.1).expect("a container is up").1;
            if fresh {
                files.clear();
            }
            files.insert(path.into(), bytes);
        }
        self.0.after();
        Ok(())
    }

    async fn take(
        &self,
        path: &str,
        key: &str,
        size: u64,
        sha256: &str,
        _: &str,
    ) -> Result<(), String> {
        self.0.before(&self.1)?;
        let bytes = self.0.containers.borrow()[&self.1].1.get(path).cloned();
        let bytes = bytes.ok_or("no such file")?;
        assert_eq!((bytes.len() as u64, sha(&bytes).as_str()), (size, sha256));
        self.0.bucket.borrow_mut().insert(key.into(), bytes);
        self.0.after();
        Ok(())
    }

    async fn end(&self) {
        if self.0.containers.borrow_mut().remove(&self.1).is_some() {
            self.0.ended.set(self.0.ended.get() + 1);
        }
    }
}

impl Objects for World {
    fn bound(&self) -> bool {
        !self.unbound.get()
    }

    async fn machine(&self, machine: &str, _: &str, now: bool) -> Result<(), String> {
        self.orders.borrow_mut().push((machine.into(), now));
        Ok(())
    }

    async fn space(&self) -> Result<(), String> {
        self.told.set(self.told.get() + 1);
        Ok(())
    }
}

fn space_record() -> SpaceRecord {
    pigeon_spaces::parse_file(".pigeon/space.toml", RECORD).unwrap()
}

fn settings() -> HostSettings {
    let text = format!(
        "runtime = \"0.1.0\"\naccount = \"00000000000000000000000000000001\"\n\
         compatibility_date = \"2026-11-01\"\n[buckets]\nsite = \"home-a-site\"\n\
         data = \"home-a-data\"\naudit = \"home-a-audit\"\n[media]\nimage = \"{}\"\n",
        image()
    );
    HostSettings::parse(".pigeon/host.toml", &text).unwrap()
}

fn queue(w: &World, form: &TranscodeForm) -> String {
    let (job, _) = check_start(&space_record(), &settings(), form, &w.env()).unwrap();
    queue_job(w, job)
}

fn queue_job(w: &World, job: JobSpec) -> String {
    let run = job.run.clone();
    let k = Kept {
        run: run.clone(),
        proposal: "p".into(),
        approval: "a".into(),
        key: "k".into(),
        subject: "s".into(),
        job,
        approved_by: "owner".into(),
        approved_ms: w.now.get(),
        queued_ms: w.now.get(),
        status: "queued".into(),
        asked: None,
        machines: Vec::new(),
        figures: Counts::default(),
        started_ms: None,
        ends_ms: None,
        updated_ms: None,
        error: None,
        complete: None,
    };
    block(put_json(&w.state, &run_key(&run), &k)).unwrap();
    run
}

fn space_steps(w: &World) -> (Vec<String>, Option<i64>) {
    let (record, settings) = (space_record(), settings());
    block(
        Runs {
            record: &record,
            settings: &settings,
            state: &w.state,
            clock: w,
            objects: w,
        }
        .step(),
    )
}

/// One alarm of a machine's object; none when its isolate was lost.
fn alarm(w: &World, run: &str, machine: &str) -> Option<(String, Option<i64>)> {
    let one = || {
        let at = At(w, machine_object("home-a", machine));
        block(
            Stepper {
                state: &w.state,
                own: &at,
                index: &at,
                bucket: &at,
                container: &at,
                clock: w,
                objects: w,
            }
            .slice(run, machine),
        )
    };
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(one)) {
        Ok(x) => Some(x),
        Err(e) if e.is::<IsolateLost>() => None,
        Err(e) => std::panic::resume_unwind(e),
    }
}

/// Alarms until the machine has ended: how many.
fn drive(w: &World, run: &str, machine: &str) -> u32 {
    for n in 1..200 {
        match alarm(w, run, machine) {
            Some((_, None)) => return n,
            Some((_, Some(at))) => w.now.set(w.now.get().max(at)),
            None => {}
        }
    }
    panic!("{machine} does not end");
}

fn run_of(w: &World, run: &str) -> Kept {
    block(get_json::<_, Kept>(&w.state, &run_key(run)))
        .unwrap()
        .unwrap()
        .0
}

fn stop(w: &World, run: &str) {
    let asked = Asked {
        want: "stop".into(),
        by: "cli".into(),
        at_ms: w.now.get(),
    };
    block(update(&w.state, &run_key(run), |k: &mut Kept| {
        k.asked = Some(asked.clone());
        Ok(true)
    }))
    .unwrap();
}

/// What the bucket holds that a run wrote, less when each record was written.
fn written(w: &World) -> BTreeMap<String, String> {
    let b = w.bucket.borrow();
    b.iter()
        .filter(|(k, _)| k.starts_with("renditions/"))
        .map(|(k, v)| {
            let mut text = String::from_utf8(v.clone()).unwrap();
            if k.starts_with("renditions/links/") {
                text = Record::read(k, &text).unwrap().id;
            }
            (k.clone(), text)
        })
        .collect()
}

#[test]
fn a_run_makes_stores_and_records_each_photo_and_stops_its_container() {
    let w = World::new(5);
    let before = w.bucket.borrow().clone();
    let run = queue(&w, &TranscodeForm::default());
    let (said, next) = space_steps(&w);
    assert!(said[0].contains("running, 1 of 1 open"), "{said:?}");
    assert!(next.is_some());
    assert_eq!(*w.orders.borrow(), [(run.clone(), true)]);
    drive(&w, &run, &run);
    assert_eq!((w.begun.get(), w.ended.get()), (1, 1));
    assert!(w.containers.borrow().is_empty());
    assert!(w.told.get() > 0, "the space is told");

    let (_, next) = space_steps(&w);
    assert_eq!(next, None, "nothing under way");
    let k = run_of(&w, &run);
    assert_eq!((k.status.as_str(), k.complete), ("done", Some(true)));
    assert_eq!((k.figures.made, k.figures.listed), (5, 6));
    assert!(k.figures.made_bytes < k.figures.made_from_bytes);

    // A copy, a record and an index row for each, the row naming the copy.
    let rows = w.rows.borrow();
    assert_eq!(rows.len(), 5);
    let b = w.bucket.borrow();
    for r in rows.values() {
        let key =
            pigeon_content_renditions::rendition_key(r.output_sha256.as_ref().unwrap()).unwrap();
        assert_eq!(b[&key].len() as u64, r.output_size.unwrap());
        let links = pigeon_content_renditions::links_prefix(&r.source_sha256).unwrap();
        assert_eq!(b.keys().filter(|k| k.starts_with(&links)).count(), 1);
    }
    // Every source is as it was.
    for (k, v) in &before {
        assert_eq!(&b[k], v);
    }
    assert!(w.deleted.borrow().is_empty());
    drop((b, rows));

    // Another run finds them all made.
    w.now.set(w.now.get() + 1);
    let job = JobSpec {
        run: "20261228-transcode-000002".into(),
        ..k.job
    };
    let again = queue_job(&w, job);
    space_steps(&w);
    drive(&w, &again, &again);
    space_steps(&w);
    let k = run_of(&w, &again);
    assert_eq!((k.figures.made, k.figures.held), (0, 5));
    assert_eq!(
        w.begun.get(),
        1,
        "with nothing to make, no container is started"
    );
}

#[test]
fn whatever_is_lost_and_whenever_the_bucket_ends_the_same() {
    let clean = World::new(3);
    let run = queue(&clean, &TranscodeForm::default());
    space_steps(&clean);
    drive(&clean, &run, &run);
    let (want, effects) = (written(&clean), clean.done.get());
    assert!(effects > 15, "{effects}");
    for mishap in [Mishap::Container, Mishap::Isolate, Mishap::Refuses] {
        for n in 0..effects {
            let w = World::new(3);
            w.at.set(Some((n, mishap)));
            let run = queue(&w, &TranscodeForm::default());
            space_steps(&w);
            drive(&w, &run, &run);
            space_steps(&w);
            assert_eq!(w.at.get(), None, "{mishap:?} at {n} happened");
            let k = run_of(&w, &run);
            assert_eq!(k.status, "done", "{mishap:?} at {n}: {:?}", k.error);
            assert_eq!(k.figures.made, 3, "{mishap:?} at {n}");
            assert_eq!(k.figures.failed, 0, "{mishap:?} at {n}");
            assert_eq!(written(&w), want, "{mishap:?} at {n}");
            assert_eq!(
                w.rows.borrow().len(),
                3,
                "{mishap:?} at {n}: a row for each"
            );
            assert!(w.containers.borrow().is_empty(), "{mishap:?} at {n}");
        }
    }
}

#[test]
fn a_long_command_is_waited_for_across_slices() {
    let w = World::new(1);
    w.slow.set(20);
    let run = queue(&w, &TranscodeForm::default());
    space_steps(&w);
    let alarms = drive(&w, &run, &run);
    assert!(
        alarms >= 5,
        "{alarms}: 20 waits of 15 s do not fit one slice"
    );
    assert_eq!(w.asked_while_slow.get(), 20);
    space_steps(&w);
    let k = run_of(&w, &run);
    assert_eq!((k.figures.made, k.figures.failed), (1, 0));
}

#[test]
fn shards_each_have_a_container_and_the_run_is_their_sum() {
    let w = World::new(12);
    let form = TranscodeForm {
        shards: Some(3),
        ..TranscodeForm::default()
    };
    let run = queue(&w, &form);
    space_steps(&w);
    let k = run_of(&w, &run);
    assert_eq!(k.machines.len(), 3);
    for m in &k.machines[..2] {
        drive(&w, &run, m);
    }
    let (said, _) = space_steps(&w);
    assert!(said[0].contains("running, 1 of 3 open"), "{said:?}");
    assert_eq!(
        w.orders.borrow().last(),
        Some(&(k.machines[2].clone(), false))
    );
    drive(&w, &run, &k.machines[2]);
    space_steps(&w);
    let k = run_of(&w, &run);
    assert_eq!((k.status.as_str(), k.figures.made), ("done", 12));
    assert_eq!(w.begun.get(), w.ended.get());
    assert!(w.begun.get() >= 2, "{}", w.begun.get());
}

#[test]
fn a_stopped_run_is_continued_after_what_it_decided() {
    let w = World::new(6);
    let run = queue(&w, &TranscodeForm::default());
    space_steps(&w);
    // An isolate lost part of the way: the machine is as its object kept it.
    w.at.set(Some((14, Mishap::Isolate)));
    while alarm(&w, &run, &run).is_some() {}
    stop(&w, &run);
    space_steps(&w);
    assert_eq!(run_of(&w, &run).status, "stopping");
    assert_eq!(
        w.orders.borrow().last(),
        Some(&(run.clone(), true)),
        "told at once"
    );
    drive(&w, &run, &run);
    space_steps(&w);
    let k = run_of(&w, &run);
    assert_eq!((k.status.as_str(), k.complete), ("stopped", Some(false)));
    assert!((1..6).contains(&k.figures.made), "{:?}", k.figures);
    assert!(w.containers.borrow().is_empty());

    let summary = block(get_json::<_, Summary>(&w.state, &summary_key(&run)))
        .unwrap()
        .unwrap()
        .0;
    let env = w.env().with_now(w.now.get() + 86_400_000);
    let next = continuation(&k, &summary, &image(), Some(30), &env).unwrap();
    assert_eq!(
        (next.max_minutes, next.resume.as_ref().unwrap().run.as_str()),
        (30, run.as_str())
    );
    let next = queue_job(&w, next);
    space_steps(&w);
    drive(&w, &next, &next);
    space_steps(&w);
    let rest = run_of(&w, &next);
    assert_eq!(rest.status, "done");
    assert_eq!(rest.figures.made + k.figures.made, 6);
    assert!(
        continuation(
            &rest,
            &Summary {
                ending: Ending::Done,
                ..summary
            },
            &image(),
            None,
            &env
        )
        .is_err()
    );
}

#[test]
fn a_run_the_space_cannot_do_fails_and_says_why() {
    let w = World::new(1);
    w.unbound.set(true);
    let run = queue(&w, &TranscodeForm::default());
    let (said, next) = space_steps(&w);
    assert!(said[0].contains("no container for media"), "{said:?}");
    assert_eq!((run_of(&w, &run).status.as_str(), next), ("failed", None));
    assert!(w.orders.borrow().is_empty());

    // The settings name another image than the one approved.
    let w = World::new(1);
    let (mut job, _) = check_start(
        &space_record(),
        &settings(),
        &TranscodeForm::default(),
        &w.env(),
    )
    .unwrap();
    job.image = format!("sha256:{}", "cd".repeat(32));
    let run = queue_job(&w, job);
    space_steps(&w);
    assert!(
        run_of(&w, &run)
            .error
            .unwrap()
            .contains("the settings name")
    );
}

#[test]
fn a_machine_nobody_asked_for_is_not_stepped() {
    let w = World::new(1);
    let run = queue(&w, &TranscodeForm::default());
    space_steps(&w);
    assert_eq!(alarm(&w, &run, "another").unwrap().1, None);
    assert_eq!(alarm(&w, "no-such-run", &run).unwrap().1, None);
    assert_eq!(w.done.get(), 0);
}

#[test]
fn the_container_may_read_only_the_source_in_hand() {
    let w = World::new(2);
    let run = queue(&w, &TranscodeForm::default());
    space_steps(&w);
    w.at.set(Some((5, Mishap::Isolate)));
    while alarm(&w, &run, &run).is_some() {}
    let at = At(&w, machine_object("home-a", &run));
    let held: Held = serde_json::from_str(&at.get("held").unwrap().unwrap()).unwrap();
    let m = Transcode::load(held.machine).unwrap();
    assert_eq!(
        at.get(IN_HAND).unwrap(),
        Some(m.work.unwrap().source.sha256)
    );
    drive(&w, &run, &run);
    assert_eq!(
        at.get(IN_HAND).unwrap().as_deref(),
        Some(""),
        "and none once it has ended"
    );
}

#[test]
fn only_one_source_s_pieces_are_ever_deleted() {
    let w = World::new(1);
    let piece = format!("renditions/work/{}/a/0", "ab".repeat(32));
    w.bucket.borrow_mut().insert(piece.clone(), vec![1]);
    let at = At(&w, "o".into());
    let s = Stepper {
        state: &w.state,
        own: &at,
        index: &at,
        bucket: &at,
        container: &at,
        clock: &w,
        objects: &w,
    };
    for prefix in [
        "",
        "renditions/work/",
        "blobs/sha256/",
        "renditions/work/ab/",
        "renditions/work/../",
    ] {
        assert!(block(s.drop_work(prefix)).is_err(), "{prefix}");
    }
    assert!(w.deleted.borrow().is_empty());
    block(s.drop_work(&format!("renditions/work/{}/", "ab".repeat(32)))).unwrap();
    assert_eq!(*w.deleted.borrow(), [piece]);
}
