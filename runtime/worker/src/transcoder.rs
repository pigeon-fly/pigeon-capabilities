//! The `Transcoder` Durable Object and its container, bound to workers-rs (wasm32 only): the
//! ports of [`crate::transcode`] over `ctx.container`, R2 and the space's `Importer` object.
//!
//! One object steps one machine of a run and owns one container, as large as they come. Its
//! alarm does the work; `/step` arms it, and `/source` tells the Worker which source the
//! container may read.
//!
//! workers-rs binds `start`, `destroy` and `running` of a container and no more, so its images,
//! its commands and its outbound names are called here as JavaScript ([`js`]).
//!
//! The container has no internet and holds no key. The one name it reaches is
//! `pigeon_media_transcode::SOURCE_HOST`, answered by this Worker's own `fetch` ([`source`]),
//! which knows such a request by the `props` only [`Up::attach`] can give it.

use pigeon_media_transcode::{Kept, SOURCE_HOST, Text};
use worker::js_sys::{Array, Object, Uint8Array};
use worker::wasm_bindgen::{JsCast, JsValue};
use worker::{
    Bucket, Conditional, Context, Data, Env, Headers, HttpMetadata, Method, Range, Request,
    RequestInit, Response, ResponseBody, Result, web_sys,
};

use crate::runtime::{IMPORTER, WorkerClock, content_bucket, err, now_ms, space, state_store};
use crate::transcode::host::{IN_HAND, Runs, Stepper};
use crate::transcode::ports::{self, Own as _};
use crate::transcode::shell::{self, Found, Go};
use crate::transcode::source::{Part, named, part};
use crate::transcode::{BINDING, machine_object, ports::Container as _};

type Said<T> = std::result::Result<T, String>;

/// The size of the container: 4 vCPU, 12 GiB and 20 GB of disk.
const INSTANCE: &str = "standard-4";
/// How long a container nothing is asked of stays up: past the longest pause of a run.
const IDLE_MS: f64 = 10.0 * 60_000.0;
/// The most bytes one put takes: R2's 5 GB, less a little.
const PUT_MAX: u64 = 4_900_000_000;
/// The parts of a larger one.
const PART: u64 = 1 << 30;
/// How far past its time an alarm may be before a wake sets it again.
const OVERDUE_MS: i64 = 15 * 60 * 1000;

/// JavaScript, called by name.
mod js {
    use super::*;
    use worker::js_sys::futures::JsFuture;
    use worker::js_sys::{Function, Promise, Reflect};

    pub fn why(e: JsValue) -> String {
        let text = Reflect::get(&e, &"message".into()).ok();
        text.and_then(|m| m.as_string())
            .or_else(|| e.as_string())
            .unwrap_or_else(|| format!("{e:?}"))
    }

    pub fn get(o: &JsValue, name: &str) -> Said<JsValue> {
        Reflect::get(o, &name.into()).map_err(why)
    }

    pub fn call(o: &JsValue, name: &str, args: &[&JsValue]) -> Said<JsValue> {
        let f: Function = get(o, name)?
            .dyn_into()
            .map_err(|_| format!("there is no {name} to call"))?;
        // Not `f.apply`: `ctx.exports.default` is a stub, whose `apply` is a remote method.
        Reflect::apply(&f, o, &args.iter().copied().collect::<Array>()).map_err(why)
    }

    pub async fn wait(v: JsValue) -> Said<JsValue> {
        JsFuture::from(Promise::resolve(&v)).await.map_err(why)
    }

    pub async fn call_wait(o: &JsValue, name: &str, args: &[&JsValue]) -> Said<JsValue> {
        wait(call(o, name, args)?).await
    }

    /// `new <class>(<arg>)`, of a global.
    pub fn new(of: &JsValue, class: &str, arg: &JsValue) -> Said<JsValue> {
        let f: Function = get(of, class)?
            .dyn_into()
            .map_err(|_| format!("there is no {class}"))?;
        Reflect::construct(&f, &Array::of1(arg)).map_err(why)
    }

    pub fn object(fields: &[(&str, &JsValue)]) -> JsValue {
        let o = Object::new();
        for (k, v) in fields {
            // Setting a field of a plain object does not fail.
            let _ = Reflect::set(&o, &(*k).into(), v);
        }
        o.into()
    }

    pub fn bytes(v: &JsValue) -> Vec<u8> {
        Uint8Array::new(v).to_vec()
    }
}

/// `stream`, which gives exactly `length` bytes, as one that says so.
fn of_length(stream: &JsValue, length: u64) -> Said<web_sys::ReadableStream> {
    let global = worker::js_sys::global();
    let fixed = js::new(
        &global,
        "FixedLengthStream",
        &JsValue::from_f64(length as f64),
    )?;
    js::call(stream, "pipeThrough", &[&fixed])?
        .dyn_into()
        .map_err(|_| "a stream is not one".into())
}

fn stream_of(body: ResponseBody) -> Said<JsValue> {
    match body {
        ResponseBody::Stream(s) => Ok(s.into()),
        _ => Err("the object has no stream".into()),
    }
}

// The Worker's side of a container's read.

#[derive(serde::Deserialize)]
struct Props {
    /// The object whose container asks.
    #[serde(default)]
    transcoder: Option<String>,
}

/// Answers a container's request; none when the request is not one. Only the container's own
/// binding carries the `props`: a request from outside to a host of that name has none.
pub async fn source(req: &Request, env: &Env, ctx: &Context) -> Result<Option<Response>> {
    if req.url()?.host_str() != Some(SOURCE_HOST) {
        return Ok(None);
    }
    let Some(object) = ctx.props::<Props>().ok().and_then(|p| p.transcoder) else {
        return Ok(None);
    };
    let nothing = || Response::error("Not found", 404).map(Some);
    let path = req.path();
    let Some(sha256) = named(&path) else {
        return nothing();
    };
    let get = matches!(req.method(), Method::Get);
    if !get && !matches!(req.method(), Method::Head) {
        return Response::error("Method not allowed", 405).map(Some);
    }
    let stub = env
        .durable_object(BINDING)?
        .id_from_name(&object)?
        .get_stub()?;
    let mut said = stub.fetch_with_str("https://transcoder/source").await?;
    if said.text().await? != sha256 {
        return nothing();
    }
    let (Some(bucket), Ok(key)) = (
        space(env).and_then(|s| content_bucket(env, &s)),
        pigeon_content::blob_key(sha256),
    ) else {
        return nothing();
    };
    let Some(size) = bucket.head(&key).await?.map(|o| o.size()) else {
        return nothing();
    };
    let headers = Headers::new();
    headers.set("accept-ranges", "bytes")?;
    headers.set("content-type", "application/octet-stream")?;
    let range = req.headers().get("range")?;
    let (status, offset, length) = match part(range.as_deref(), size) {
        Part::Whole => (200, 0, size),
        Part::Some { offset, length } => {
            let last = offset + length - 1;
            headers.set("content-range", &format!("bytes {offset}-{last}/{size}"))?;
            (206, offset, length)
        }
        Part::None => {
            headers.set("content-range", &format!("bytes */{size}"))?;
            let r = Response::empty()?.with_status(416).with_headers(headers);
            return Ok(Some(r));
        }
    };
    if !get || length == 0 {
        headers.set("content-length", &length.to_string())?;
        let r = Response::empty()?.with_status(status).with_headers(headers);
        return Ok(Some(r));
    }
    let object = bucket
        .get(&key)
        .range(Range::OffsetWithLength { offset, length })
        .execute()
        .await?;
    let Some(body) = object.as_ref().and_then(|o| o.body()) else {
        return nothing();
    };
    let body = stream_of(body.response_body()?).and_then(|s| of_length(&s, length));
    let body = body.map_err(worker::Error::RustError)?;
    let r = Response::from_body(ResponseBody::Stream(body))?;
    Ok(Some(r.with_status(status).with_headers(headers)))
}

// The bucket.

struct Media(Bucket);

impl Media {
    /// An object's stream, and its size.
    async fn stream(&self, key: &str) -> Said<(JsValue, u64)> {
        let o = self.0.get(key).execute().await.map_err(err)?;
        let o = o.ok_or_else(|| format!("{key} is not in the bucket"))?;
        let body = o.body().ok_or("the object has no body")?;
        let stream = stream_of(body.response_body().map_err(err)?)?;
        Ok((stream, o.size()))
    }

    /// The SHA-256 of what is at `key`, read back.
    async fn sha256(&self, key: &str) -> Said<String> {
        let (stream, _) = self.stream(key).await?;
        let crypto = js::get(&worker::js_sys::global(), "crypto")?;
        let digest = js::new(&crypto, "DigestStream", &"SHA-256".into())?;
        js::call_wait(&stream, "pipeTo", &[&digest]).await?;
        let sum = js::wait(js::get(&digest, "digest")?).await?;
        Ok(hex::encode(js::bytes(&sum)))
    }
}

fn sha_of(o: &worker::Object) -> Option<String> {
    o.checksum().sha256.map(hex::encode)
}

impl ports::Bucket for Media {
    async fn head_bytes(&self, key: &str, length: u64) -> Said<Option<Vec<u8>>> {
        let Some(o) = self.0.head(key).await.map_err(err)? else {
            return Ok(None);
        };
        let length = length.min(o.size());
        if length == 0 {
            return Ok(Some(Vec::new()));
        }
        let get = self.0.get(key).range(Range::Prefix { length });
        let o = get.execute().await.map_err(err)?.ok_or("it went away")?;
        let body = o.body().ok_or("the object has no body")?;
        body.bytes().await.map(Some).map_err(err)
    }

    async fn list(&self, prefix: &str) -> Said<Vec<Kept>> {
        let (mut out, mut cursor) = (Vec::new(), None::<String>);
        loop {
            let mut ask = self.0.list().prefix(prefix);
            if let Some(c) = cursor {
                ask = ask.cursor(c);
            }
            let page = ask.execute().await.map_err(err)?;
            for o in page.objects() {
                out.push(Kept {
                    key: o.key(),
                    size: o.size(),
                    sha256: sha_of(&o),
                });
            }
            cursor = page.cursor().filter(|_| page.truncated());
            if cursor.is_none() {
                return Ok(out);
            }
        }
    }

    async fn text(&self, key: &str) -> Said<Option<String>> {
        let Some(o) = self.0.get(key).execute().await.map_err(err)? else {
            return Ok(None);
        };
        let body = o.body().ok_or("the object has no body")?;
        body.text().await.map(Some).map_err(err)
    }

    async fn put_text(&self, t: &Text) -> Said<()> {
        let put = self.0.put(&t.key, t.text.clone()).http_metadata(json());
        put.execute().await.map(drop).map_err(err)
    }

    async fn create_text(&self, t: &Text) -> Said<bool> {
        let absent = Conditional {
            etag_does_not_match: Some("*".into()),
            ..Default::default()
        };
        let put = self.0.put(&t.key, t.text.clone()).http_metadata(json());
        let put = put.only_if(absent).execute().await.map_err(err)?;
        Ok(put.is_some())
    }

    async fn delete(&self, keys: &[String]) -> Said<()> {
        for some in keys.chunks(1000) {
            let some: Vec<&str> = some.iter().map(String::as_str).collect();
            self.0.delete_multiple(some).await.map_err(err)?;
        }
        Ok(())
    }
}

fn json() -> HttpMetadata {
    HttpMetadata {
        content_type: Some("application/json".into()),
        ..Default::default()
    }
}

// The other objects.

/// Another object of the space, asked.
async fn ask(env: &Env, binding: &str, name: &str, path: &str, body: String) -> Said<Response> {
    let ns = env.durable_object(binding).map_err(err)?;
    let stub = ns.id_from_name(name).and_then(|id| id.get_stub());
    let mut init = RequestInit::new();
    init.with_method(Method::Post).with_body(Some(body.into()));
    let url = format!("https://{}{path}", binding.to_ascii_lowercase());
    let r = Request::new_with_init(&url, &init).map_err(err)?;
    let mut said = stub
        .map_err(err)?
        .fetch_with_request(r)
        .await
        .map_err(err)?;
    if said.status_code() >= 300 {
        let text = said.text().await.unwrap_or_default();
        return Err(format!("{path}: {} {text}", said.status_code()));
    }
    Ok(said)
}

struct Others {
    env: Env,
    space: String,
}

impl ports::Objects for Others {
    fn bound(&self) -> bool {
        self.env.durable_object(BINDING).is_ok()
    }

    async fn machine(&self, machine: &str, parent: &str, now: bool) -> Said<()> {
        let body = serde_json::json!({ "run": machine, "parent": parent, "now": now });
        let name = machine_object(&self.space, machine);
        ask(&self.env, BINDING, &name, "/step", body.to_string())
            .await
            .map(drop)
    }

    async fn space(&self) -> Said<()> {
        let body = r#"{"run": ""}"#.to_owned();
        ask(&self.env, IMPORTER, &self.space, "/transcode", body)
            .await
            .map(drop)
    }
}

impl ports::Index for Others {
    async fn ask(&self, body: &serde_json::Value) -> Said<serde_json::Value> {
        let path = "/transcode-index";
        let mut r = ask(&self.env, IMPORTER, &self.space, path, body.to_string()).await?;
        r.json().await.map_err(err)
    }
}

/// The space's `Importer` object's part: takes and sums the runs, and says when to look again.
/// None for a space that selects no `media.transcode`, or with nothing under way.
pub async fn runs(env: &Env) -> Option<i64> {
    let s = space(env)?;
    s.space.record.selection(pigeon_media_transcode::NAME)?;
    let state = match state_store(env, &s) {
        Ok(st) => st,
        Err(e) => {
            worker::console_log!("transcodes: the state bucket: {e}");
            return None;
        }
    };
    let objects = Others {
        env: env.clone(),
        space: s.id().to_owned(),
    };
    let runs = Runs {
        record: &s.space.record,
        settings: &s.space.settings,
        state: &state,
        clock: &WorkerClock,
        objects: &objects,
    };
    let (said, next) = runs.step().await;
    for line in said {
        worker::console_log!("transcode {line}");
    }
    next
}

// The object.

/// What `/step` is sent: the machine, its run, and whether to step it at once.
#[derive(serde::Deserialize)]
struct Order {
    run: String,
    parent: String,
    #[serde(default)]
    now: bool,
}

#[derive(serde::Deserialize)]
struct TextRow {
    text: String,
}

/// The object's own store: a table of texts by name.
struct Own(worker::SqlStorage);

/// The names [`Own`] keeps beside the host's: the machine and its run, and the container up.
const MACHINE: &str = "machine";
const PARENT: &str = "parent";
const UP: &str = "up";
const UP_IMAGE: &str = "up_image";

impl Own {
    fn of(state: &worker::State) -> Said<Own> {
        let sql = state.storage().sql();
        sql.exec(
            "CREATE TABLE IF NOT EXISTS own (name TEXT PRIMARY KEY, text TEXT NOT NULL)",
            None,
        )
        .map_err(err)?;
        Ok(Own(sql))
    }

    /// A text that is not empty.
    fn some(&self, name: &str) -> Option<String> {
        self.get(name).ok().flatten().filter(|t| !t.is_empty())
    }
}

impl ports::Own for Own {
    fn get(&self, name: &str) -> Said<Option<String>> {
        let sql = "SELECT text FROM own WHERE name = ?";
        let rows = self.0.exec(sql, vec![name.into()]);
        let rows: Vec<TextRow> = rows.and_then(|c| c.to_array()).map_err(err)?;
        Ok(rows.into_iter().next().map(|r| r.text))
    }

    fn put(&self, name: &str, text: &str) -> Said<()> {
        let sql = "INSERT INTO own (name, text) VALUES (?, ?) \
                   ON CONFLICT (name) DO UPDATE SET text = excluded.text";
        let done = self.0.exec(sql, vec![name.into(), text.into()]);
        done.map(drop).map_err(err)
    }
}

/// See the module.
#[worker::durable_object]
pub struct Transcoder {
    state: worker::State,
    env: Env,
    /// Whether this isolate has the container's reads answered, and watches for its end.
    attached: std::cell::Cell<bool>,
}

impl worker::DurableObject for Transcoder {
    fn new(state: worker::State, env: Env) -> Self {
        Transcoder {
            state,
            env,
            attached: Default::default(),
        }
    }

    async fn fetch(&self, mut req: Request) -> Result<Response> {
        let own = Own::of(&self.state)?;
        match req.path().as_str() {
            "/source" => Response::ok(own.some(IN_HAND).unwrap_or_default()),
            "/step" => {
                let Ok(o) = req.json::<Order>().await else {
                    return Response::error("Bad request", 400);
                };
                own.put(MACHINE, &o.run)?;
                own.put(PARENT, &o.parent)?;
                let storage = self.state.storage();
                let now = now_ms();
                // A lost alarm is set again; one that is due soon is left.
                let set = match storage.get_alarm().await? {
                    None => true,
                    Some(at) => at < now - OVERDUE_MS || (o.now && at > now),
                };
                if set {
                    storage.set_alarm(0).await?;
                }
                Response::ok(if set { "armed" } else { "awake" })
            }
            _ => Response::error("Not found", 404),
        }
    }

    async fn alarm(&self) -> Result<Response> {
        match self.slice().await {
            Ok(Some(at)) => {
                let wait = (at - now_ms()).max(0);
                self.state.storage().set_alarm(wait).await?;
            }
            Ok(None) => {}
            Err(e) => {
                worker::console_log!("transcoder: {e}");
                self.state.storage().set_alarm(60_000).await?;
            }
        }
        Response::ok("stepped")
    }
}

impl Transcoder {
    /// One slice of the machine it was ordered to step: when to step it next.
    async fn slice(&self) -> Said<Option<i64>> {
        let own = Own::of(&self.state).map_err(|e| format!("its store: {e}"))?;
        let (Some(machine), Some(parent)) = (own.some(MACHINE), own.some(PARENT)) else {
            return Ok(None);
        };
        let s = space(&self.env).ok_or("the space does not read")?;
        let state = state_store(&self.env, &s).map_err(err)?;
        let bucket = content_bucket(&self.env, &s).ok_or("the Worker binds no data bucket")?;
        let bucket = Media(bucket);
        let others = Others {
            env: self.env.clone(),
            space: s.id().to_owned(),
        };
        let container = Up {
            object: self,
            own: &own,
            bucket: &bucket,
            name: machine_object(s.id(), &machine),
        };
        // A container up from before this isolate: its reads are this isolate's to answer.
        if container.up().is_some() {
            container.attach().await?;
        }
        let stepper = Stepper {
            state: &state,
            own: &own,
            index: &others,
            bucket: &bucket,
            container: &container,
            clock: &WorkerClock,
            objects: &others,
        };
        let (said, next) = stepper.slice(&parent, &machine).await;
        worker::console_log!("transcode {machine}: {said}");
        Ok(next)
    }
}

/// The object's container.
struct Up<'a> {
    object: &'a Transcoder,
    own: &'a Own,
    bucket: &'a Media,
    name: String,
}

impl Up<'_> {
    fn raw(&self) -> Said<JsValue> {
        let c = self.object.state.container();
        c.map(JsValue::from)
            .ok_or_else(|| "this object has no container".into())
    }

    fn running(&self) -> bool {
        self.object.state.container().is_some_and(|c| c.running())
    }

    /// Has the container's reads of [`SOURCE_HOST`] answered by this Worker, and its end
    /// noticed: once in an isolate, before it starts or while it is up.
    async fn attach(&self) -> Said<()> {
        if self.object.attached.get() {
            return Ok(());
        }
        let exports = js::get(self.object.state.as_raw(), "exports")?;
        let props = js::object(&[("transcoder", &self.name.as_str().into())]);
        let worker = js::call(&exports, "default", &[&js::object(&[("props", &props)])])?;
        let args = [&SOURCE_HOST.into(), &worker];
        js::call_wait(&self.raw()?, "interceptOutboundHttp", &args).await?;
        if self.running() {
            self.watch()?;
        }
        self.object.attached.set(true);
        Ok(())
    }

    /// `running` is told of the container's end by `monitor` alone.
    fn watch(&self) -> Said<()> {
        let end = js::call(&self.raw()?, "monitor", &[])?;
        worker::wasm_bindgen_futures::spawn_local(async move {
            if let Err(e) = js::wait(end).await {
                worker::console_log!("transcoder: the container ended: {e}");
            }
        });
        Ok(())
    }

    /// The image the Worker was uploaded with that has this digest.
    fn image(&self, digest: &str) -> Said<JsValue> {
        let images = js::get(&self.raw()?, "images")?;
        let images: Object = images.dyn_into().map_err(|_| "it has no images")?;
        Object::values(&images)
            .iter()
            .find(|v| v.as_string().is_some_and(|s| s.ends_with(&format!("@{digest}"))))
            .ok_or_else(|| {
                format!("the Worker was not uploaded with the image {digest}: approve the plan that does")
            })
    }

    /// Runs one command to its end: its exit code, `stdout`, and the end of its `stderr`.
    async fn exec(&self, cmd: &[String], stdin: Option<&JsValue>) -> Said<(i32, Vec<u8>, String)> {
        let pipe = JsValue::from("pipe");
        let mut options = vec![("stdout", &pipe), ("stderr", &pipe)];
        if let Some(s) = stdin {
            options.push(("stdin", s));
        }
        let process = self.start(cmd, &js::object(&options)).await?;
        let out = js::call_wait(&process, "output", &[]).await?;
        let code = js::get(&out, "exitCode")?.as_f64().unwrap_or(-1.0) as i32;
        let e = js::bytes(&js::get(&out, "stderr")?);
        let e = String::from_utf8_lossy(&e[e.len().saturating_sub(500)..]).into_owned();
        Ok((code, js::bytes(&js::get(&out, "stdout")?), e))
    }

    async fn start(&self, cmd: &[String], options: &JsValue) -> Said<JsValue> {
        let words: Array = cmd.iter().map(|w| JsValue::from(w.as_str())).collect();
        js::call_wait(&self.raw()?, "exec", &[&words, options]).await
    }

    /// The bytes of a file, or of a part of it, as a stream that says how many there are, and
    /// the process that gives them.
    async fn read(
        &self,
        path: &str,
        part: Option<(u64, u64)>,
        length: u64,
    ) -> Said<(web_sys::ReadableStream, JsValue)> {
        let (pipe, ignore) = (JsValue::from("pipe"), JsValue::from("ignore"));
        let options = js::object(&[("stdout", &pipe), ("stderr", &ignore)]);
        let process = self
            .start(&shell::take_command(path, part), &options)
            .await?;
        let stream = of_length(&js::get(&process, "stdout")?, length)?;
        Ok((stream, process))
    }
}

/// Whether the command that gave a stream ended well.
async fn went(process: &JsValue, path: &str) -> Said<()> {
    let code = js::wait(js::get(process, "exitCode")?).await?;
    match code.as_f64() {
        Some(0.0) => Ok(()),
        c => Err(format!("{path} was not read: exit {c:?}")),
    }
}

impl ports::Container for Up<'_> {
    fn up(&self) -> Option<String> {
        self.own.some(UP).filter(|_| self.running())
    }

    async fn begin(&self, image: &str) -> Said<String> {
        if let Some(id) = self.up()
            && self.own.some(UP_IMAGE).as_deref() == Some(image)
        {
            self.attach().await?;
            return Ok(id);
        }
        let named = self.image(image)?;
        self.end().await;
        self.attach().await?;
        let options = js::object(&[
            ("image", &named),
            ("instance", &INSTANCE.into()),
            ("enableInternet", &JsValue::FALSE),
        ]);
        let raw = self.raw()?;
        js::call(&raw, "start", &[&options])?;
        self.watch()?;
        js::call_wait(&raw, "setInactivityTimeout", &[&IDLE_MS.into()]).await?;
        // It is up once it does what it is told.
        let (code, _, e) = self.exec(&["true".to_owned()], None).await?;
        if code != 0 {
            return Err(format!("the container does not run a command: {code} {e}"));
        }
        let id = format!("{}-{:.0}", now_ms(), worker::js_sys::Math::random() * 1e9);
        self.own.put(UP_IMAGE, image)?;
        self.own.put(UP, &id)?;
        Ok(id)
    }

    async fn run(&self, go: &Go<'_>, wait_ms: u64) -> Said<Found> {
        let text = Response::ok(go.text()).map_err(err)?;
        let text: web_sys::Response = text.into();
        let stdin = js::get(&text, "body")?;
        let cmd = shell::run_command(&go.id(), wait_ms);
        let (code, out, e) = self.exec(&cmd, Some(&stdin)).await?;
        if code != 0 {
            return Err(format!("the commands were not begun: {code} {e}"));
        }
        shell::found(&out)
    }

    async fn put(&self, key: &str, size: u64, path: &str, fresh: bool) -> Said<()> {
        let (stream, has) = self.bucket.stream(key).await?;
        if has != size {
            return Err(format!("{key} has {has} bytes, not {size}"));
        }
        let cmd = shell::put_command(path, fresh);
        let (code, out, e) = self.exec(&cmd, Some(&stream)).await?;
        let wrote = String::from_utf8_lossy(&out).trim().parse::<u64>().ok();
        if code != 0 || wrote != Some(size) {
            return Err(format!(
                "{wrote:?} bytes of {size} were written: {code} {e}"
            ));
        }
        Ok(())
    }

    async fn take(&self, path: &str, key: &str, size: u64, sha256: &str, mime: &str) -> Said<()> {
        let kind = HttpMetadata {
            content_type: Some(mime.to_owned()),
            ..Default::default()
        };
        let bucket = &self.bucket.0;
        if size <= PUT_MAX {
            let digest = hex::decode(sha256).map_err(|e| e.to_string())?;
            let (stream, process) = self.read(path, None, size).await?;
            let put = bucket.put(key, Data::ReadableStream(stream));
            // R2 refuses the put when the bytes do not hash to it.
            let put = put.http_metadata(kind).sha256(digest).execute().await;
            put.map_err(err)?.ok_or("R2 did not store it")?;
            return went(&process, path).await;
        }
        let upload = bucket.create_multipart_upload(key).http_metadata(kind);
        let upload = upload.execute().await.map_err(err)?;
        let parts = async {
            let mut parts = Vec::new();
            for (n, offset) in (0..size).step_by(PART as usize).enumerate() {
                let length = PART.min(size - offset);
                let (stream, process) = self.read(path, Some((offset, length)), length).await?;
                let n = u16::try_from(n + 1).map_err(|e| e.to_string())?;
                let part = upload.upload_part(n, Data::ReadableStream(stream)).await;
                parts.push(part.map_err(err)?);
                went(&process, path).await?;
            }
            Ok::<_, String>(parts)
        };
        let parts = match parts.await {
            Ok(p) => p,
            Err(e) => {
                let _ = upload.abort().await;
                return Err(e);
            }
        };
        upload.complete(parts).await.map_err(err)?;
        // R2 checks no SHA-256 of an object made of parts, so it is read back.
        let is = self.bucket.sha256(key).await?;
        if is != sha256 {
            bucket.delete(key).await.map_err(err)?;
            return Err(format!("{key} was stored with other bytes, and is deleted"));
        }
        Ok(())
    }

    async fn end(&self) {
        let said = self.own.put(UP, "");
        let ended = match self.object.state.container() {
            Some(c) if c.running() => c.destroy(None).await.map_err(err),
            _ => Ok(()),
        };
        self.object.attached.set(false);
        if let Err(e) = said.and(ended) {
            worker::console_log!("transcoder: the container was not stopped: {e}");
        }
    }
}
