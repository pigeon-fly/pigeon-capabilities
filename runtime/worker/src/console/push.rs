//! Push (docs/apps.md, "Push"): the devices a person's apps register, and the notification
//! that a card waits. `cloud.apns` decides (the token, the request, what comes of an answer);
//! here the devices are kept and the requests sent.
//!
//! - **Devices**: one object per client under [`DEVICES`], replaced when the client registers
//!   again. A device token is never answered, logged or audited, nor is the APNs key.
//! - **When**: a proposal filed for the owner's passkey is noted ([`Console::notify`]) and sent
//!   by the Worker once its answer has gone ([`push_waiting`], in `wait_until`), so nothing
//!   that happens here reaches the proposal. A digest is pushed once a day ([`PUSHED`]).
//! - **Bounds**: [`TRIES`] of [`SEND_MS`] a device, all devices at once, [`MAX_DEVICES`] of
//!   them, within the 30 seconds a Worker has after its answer.

use std::collections::BTreeMap;
use std::fmt;
use std::pin::pin;

use futures_util::future::{Either, join_all, select};
use pigeon_cloud_apns::apns::{is_device_token, is_environment, rate_limit};
use pigeon_cloud_apns::waiting::{self, After, Send};
use pigeon_kit::Env;
use pigeon_kit::problem::Code;
use pigeon_runtime_transport::Http;
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::proposals::Proposal;
use super::{Config, Console, OWNER, PROPOSAL_TTL_MS, Reply, Req};
use crate::apps::{APPS_PUBLISH, AppSettings};
use crate::store::{Store, get_json, put_json, update};

/// Where the devices are, by client: `<client>.json`.
pub const DEVICES: &str = "_pigeon/apps/devices/";
/// The digests pushed in the last day, and when: a proposal made again is not pushed again.
pub const PUSHED: &str = "_pigeon/apps/pushed.json";

/// The most devices one card is sent to, the newest registered.
pub const MAX_DEVICES: usize = 20;
/// How often one device is tried, how long each try may take, and the waits between them:
/// 19 seconds at most.
pub const TRIES: usize = 3;
pub const SEND_MS: u64 = 5_000;
pub const WAITS_MS: [u64; TRIES - 1] = [1_000, 3_000];
/// A registration's body is a token and a word.
const MAX_BODY: usize = 1024;

/// The registration is not one: its body, token, environment or client.
pub const DEVICE: Code = Code::new("runtime.device");
/// The space's app sends no pushes (`push` is not on), so no device is kept.
pub const PUSH_OFF: Code = Code::new("runtime.push_off");
/// The device was not kept or forgotten: try again.
pub const DEVICE_STORE: Code = Code::new("runtime.device_store");

/// Where client `client`'s device is; none when the id is not one a key may hold.
pub fn device_key(client: &str) -> Option<String> {
    let reads = (1..=128).contains(&client.len())
        && client
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'));
    reads.then(|| format!("{DEVICES}{client}.json"))
}

/// A client's device, as kept.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Device {
    pub person: String,
    pub client: String,
    /// The APNs device token, in lower-case hex: never answered, logged or audited.
    pub token: String,
    /// `development` or `production`.
    pub environment: String,
    pub registered_ms: i64,
}

impl fmt::Debug for Device {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Device")
            .field("person", &self.person)
            .field("client", &self.client)
            .field("environment", &self.environment)
            .field("registered_ms", &self.registered_ms)
            .finish_non_exhaustive()
    }
}

/// A card that newly waits for the owner's passkey.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Waiting {
    pub card: String,
    pub digest: String,
    pub expires_ms: i64,
}

/// An answer of APNs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Answer {
    pub status: u16,
    pub body: Vec<u8>,
}

/// The request got no answer. It says no more: a transport's own words may hold the URL, and
/// so the device token.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Unsent;

/// How a push is sent: the runtime's `fetch`, or a test's double.
#[allow(async_fn_in_trait)]
pub trait Apns {
    /// `POST`s `send`, with `token` as its bearer.
    async fn send(&self, send: &Send, token: &str) -> Result<Answer, Unsent>;
    /// Waits `ms` milliseconds.
    async fn pause(&self, ms: u64);
}

/// The digests pushed, by when.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Pushed {
    sent: BTreeMap<String, i64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Registration {
    token: String,
    environment: String,
}

fn problem(status: u16, code: Code, message: &str) -> Reply {
    Reply::json(
        status,
        json!({"problems": [{"code": code.as_str(), "message": message}]}),
    )
}

/// The app that is pushed to, with the Worker secret its APNs key is in: none unless the
/// record's `apps.publish` has `push` on and names a slot a capability may have, and the
/// console signs people in. Read from the record as written: the served one's unset `${NAME}`s
/// are removed.
pub fn pushes(cfg: &Config) -> Option<(AppSettings, String)> {
    if cfg.headless() {
        return None;
    }
    let record = pigeon_spaces::parse(&cfg.record_text).ok()?;
    let app = AppSettings::of(&record).filter(|a| a.push)?;
    let slot = app.apns_key_slot.clone()?;
    pigeon_web_console::writes::slot_selected(&record, APPS_PUBLISH, &slot).ok()?;
    pigeon_cloud_cloudflare::machine::executor::check_secret_name(&slot).ok()?;
    Some((app, slot))
}

impl<S: Store, H: Http> Console<'_, S, H> {
    /// `POST devices` of the contract: keeps `client`'s device for `person`, in place of the
    /// one it had. No answer quotes the body.
    pub async fn device_register(
        &self,
        person: &str,
        client: &str,
        req: &Req<'_>,
        env: &Env,
    ) -> Result<Reply, Reply> {
        let key = device_key(client).ok_or_else(|| problem(400, DEVICE, "no such client"))?;
        if pushes(self.cfg).is_none() {
            return Err(problem(
                409,
                PUSH_OFF,
                "this space's app sends no notifications",
            ));
        }
        let asked: Registration = (req.body.len() <= MAX_BODY)
            .then(|| serde_json::from_slice(req.body).ok())
            .flatten()
            .ok_or_else(|| problem(400, DEVICE, "the body does not read"))?;
        if !is_device_token(&asked.token) {
            return Err(problem(
                422,
                DEVICE,
                "the device token is not 64 to 200 hex characters",
            ));
        }
        if !is_environment(&asked.environment) {
            return Err(problem(
                422,
                DEVICE,
                "the environment is development or production",
            ));
        }
        let device = Device {
            person: person.to_owned(),
            client: client.to_owned(),
            token: asked.token.to_ascii_lowercase(),
            environment: asked.environment,
            registered_ms: env.now_ms,
        };
        put_json(self.state, &key, &device).await.map_err(|e| {
            crate::log(&format!("push: a device was not kept: {e}"));
            problem(500, DEVICE_STORE, "the device was not kept: try again")
        })?;
        Ok(Reply::json(200, json!({"ok": {"registered": true}})))
    }

    /// `POST devices/remove` of the contract, and an app revoked: forgets `client`'s device,
    /// if it has one.
    pub async fn device_remove(&self, client: &str) -> Result<Reply, Reply> {
        let key = device_key(client).ok_or_else(|| problem(400, DEVICE, "no such client"))?;
        self.state.delete(&key).await.map_err(|e| {
            crate::log(&format!("push: a device was not forgotten: {e}"));
            problem(500, DEVICE_STORE, "the device was not forgotten: try again")
        })?;
        Ok(Reply::json(200, json!({"ok": {"registered": false}})))
    }
}

impl<S, H> Console<'_, S, H> {
    /// Notes that `p`, just filed, waits for the owner's passkey: the Worker pushes it once
    /// the answer has gone ([`Console::take_waiting`]).
    pub(super) fn notify(&self, p: &Proposal) {
        self.waiting.borrow_mut().push(Waiting {
            card: p.id.clone(),
            digest: p.digest.clone(),
            expires_ms: p.expires_ms,
        });
    }

    /// The cards that began to wait in this request, taken.
    pub fn take_waiting(&self) -> Vec<Waiting> {
        std::mem::take(&mut *self.waiting.borrow_mut())
    }
}

/// The owner's devices, each once, the newest registered first. One that does not read is
/// left out.
async fn devices<S: Store>(state: &S) -> Result<Vec<Device>, String> {
    let listed = state.list(DEVICES).await?;
    let read = join_all(listed.iter().map(|l| get_json::<S, Device>(state, &l.key))).await;
    let mut out: Vec<Device> = read
        .into_iter()
        .filter_map(|r| r.ok().flatten())
        .map(|(d, _)| d)
        .filter(|d| d.person == OWNER)
        .collect();
    out.sort_by_key(|d| -d.registered_ms);
    let mut seen = std::collections::BTreeSet::new();
    // An app installed again is another client with, it may be, the same token.
    out.retain(|d| seen.insert(d.token.clone()));
    out.truncate(MAX_DEVICES);
    Ok(out)
}

/// Whether `digest` is to be pushed at `now_ms`: not pushed in the last day, and within
/// `cloud.apns`'s rate. Then it counts as pushed.
async fn claim<S: Store>(state: &S, digest: &str, now_ms: i64) -> Result<bool, String> {
    if !state.has(PUSHED).await? {
        put_json(state, PUSHED, &Pushed::default()).await?;
    }
    let secs = |ms: i64| u64::try_from(ms / 1000).unwrap_or(0);
    let mut new = false;
    update(state, PUSHED, |p: &mut Pushed| {
        p.sent.retain(|_, at| now_ms - *at < PROPOSAL_TTL_MS);
        let past: Vec<u64> = p.sent.values().map(|at| secs(*at)).collect();
        new = !p.sent.contains_key(digest) && rate_limit(&past, secs(now_ms)).is_ok();
        if new {
            p.sent.insert(digest.to_owned(), now_ms);
        }
        Ok(new)
    })
    .await?;
    Ok(new)
}

/// Forgets that `digest` was pushed: no device took it, so another proposal of it may.
async fn unclaim<S: Store>(state: &S, digest: &str) -> Result<(), String> {
    update(state, PUSHED, |p: &mut Pushed| {
        Ok(p.sent.remove(digest).is_some())
    })
    .await
    .map(drop)
}

/// Sends one push, tried again while APNs fails or does not answer in time; what came of it,
/// and why in a word.
async fn send_one<P: Apns>(apns: &P, send: &Send, token: &str, d: &Device) -> (After, String) {
    let registered = u64::try_from(d.registered_ms).unwrap_or(0);
    let mut last = (After::Leave, String::new());
    for n in 0..TRIES {
        if n > 0 {
            apns.pause(WAITS_MS[n - 1]).await;
        }
        let sent = pin!(apns.send(send, token));
        let late = pin!(apns.pause(SEND_MS));
        last = match select(sent, late).await {
            Either::Left((Ok(a), _)) => {
                let (after, reason) = waiting::after(a.status, &a.body, registered);
                (
                    after,
                    format!("{} {reason}", a.status).trim_end().to_owned(),
                )
            }
            Either::Left((Err(Unsent), _)) => (After::Retry, "no answer".into()),
            Either::Right(_) => (After::Retry, "no answer in time".into()),
        };
        if last.0 != After::Retry {
            break;
        }
    }
    last
}

/// Forgets device `d`, unless its client registered again meanwhile.
async fn forget<S: Store>(state: &S, d: &Device) -> Result<(), String> {
    let Some(key) = device_key(&d.client) else {
        return Ok(());
    };
    match get_json::<S, Device>(state, &key).await {
        Ok(Some((kept, _))) if kept == *d => state.delete(&key).await,
        _ => Ok(()),
    }
}

/// Tells the owner's devices that each of `cards` waits, with the space's app `app` and its
/// APNs key's text `key`. Called once the proposal's answer has gone: it answers only lines
/// for the log, which name cards and counts, never a device or a key.
pub async fn push_waiting<S: Store, P: Apns>(
    state: &S,
    apns: &P,
    app: &AppSettings,
    key: &str,
    cards: &[Waiting],
    now_ms: i64,
) -> Vec<String> {
    let mut said = Vec::new();
    for c in cards {
        match push_card(state, apns, app, key, c, now_ms).await {
            Ok(Some(line)) => said.push(line),
            Ok(None) => {}
            Err(e) => said.push(format!("push: card {} not sent: {e}", c.card)),
        }
    }
    said
}

async fn push_card<S: Store, P: Apns>(
    state: &S,
    apns: &P,
    app: &AppSettings,
    key: &str,
    c: &Waiting,
    now_ms: i64,
) -> Result<Option<String>, String> {
    let devices = devices(state).await?;
    if devices.is_empty() {
        return Ok(None);
    }
    let secs = |ms: i64| u64::try_from(ms / 1000).unwrap_or(0);
    let token = waiting::provider_token(key, &app.apns_key_id, &app.team_id, secs(now_ms))
        .map_err(|p| p.to_string())?;
    let sends = devices
        .iter()
        .map(|d| {
            waiting::approval_waiting(
                &app.bundle_id,
                &d.environment,
                &d.token,
                &c.card,
                secs(c.expires_ms),
            )
        })
        .collect::<Result<Vec<Send>, _>>()
        .map_err(|p| p.to_string())?;
    if !claim(state, &c.digest, now_ms).await? {
        return Ok(None);
    }
    let ended = join_all(
        sends
            .iter()
            .zip(&devices)
            .map(|(s, d)| send_one(apns, s, &token, d)),
    )
    .await;
    let (mut sent, mut dropped, mut why) = (0, 0, BTreeMap::<String, usize>::new());
    for ((after, reason), d) in ended.into_iter().zip(&devices) {
        match after {
            After::Sent => {
                sent += 1;
                continue;
            }
            After::Drop if forget(state, d).await.is_ok() => dropped += 1,
            _ => {}
        }
        *why.entry(reason).or_default() += 1;
    }
    if sent == 0 {
        unclaim(state, &c.digest).await?;
    }
    let mut line = format!("push: card {} sent to {sent} of {}", c.card, devices.len());
    if dropped > 0 {
        line.push_str(&format!(", {dropped} dropped"));
    }
    for (reason, n) in why {
        line.push_str(&format!("; {n}: {reason}"));
    }
    Ok(Some(line))
}
