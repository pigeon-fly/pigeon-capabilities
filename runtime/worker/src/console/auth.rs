//! Passkeys, challenges and sessions; the gate's sign-in; the first passkey (the enrolment
//! code) and the ones after it (approved by a passkey the owner already has); proposer keys.

use crate::keys;
use pigeon_identity_passkeys::{
    self as passkeys, Assertion, CHALLENGE_TTL_MS, Challenge, ClientData, Credential, Known,
    Registration, Verified, b64url, creation_options, issue, purpose, redeem, request_options,
    unb64url, write_digest,
};
use pigeon_kit::Env;
use pigeon_runtime_transport::Http;
use pigeon_web_routes::gate;
use serde::Deserialize;
use serde_json::{Value, json};

use super::{
    Console, OWNER, PASSKEY_REMOVE_BEGIN, PROPOSER_TTL_MS, Reply, Req, SESSION_TTL_MS, State, Who,
    at, cookie_value, hash, internal, parse,
};
use crate::gate::{NoPasskeys, Passkeys, Session, Verdict};
use crate::store::{Store, get_json, put_json, take, update};

pub use pigeon_identity_passkeys::enrol::enrol_purpose;
pub use pigeon_web_console::host::{
    CREATE, Proposer, SIGN_IN, SessionRecord, Stored, proposer_hint, session_cookie,
};
pub use pigeon_web_routes::gate::cleared_cookie;

pub use pigeon_runtime_transport::console::PROPOSER_PREFIXES;

/// The client data a ceremony signed.
pub fn client_data(b64: &str) -> Result<ClientData, String> {
    let bytes = unb64url(b64, "clientDataJSON").map_err(|p| p.to_string())?;
    serde_json::from_slice(&bytes).map_err(|e| format!("client data: {e}"))
}

/// [`gate::ENROL_OPTIONS`]'s body.
#[derive(Deserialize)]
struct CodeBody {
    code: String,
}

/// [`gate::ENROL`]'s body.
#[derive(Deserialize)]
struct EnrolBody {
    code: String,
    registration: Registration,
}

#[derive(Deserialize)]
struct AddBody {
    assertion: Assertion,
    registration: Registration,
}

#[derive(Deserialize)]
struct LabelBody {
    #[serde(default)]
    label: String,
}

#[derive(Deserialize)]
struct IdBody {
    id: String,
}

impl<S: Store, H: Http> Console<'_, S, H> {
    // Challenges.

    /// Keeps `c` until it is answered or expires, by the hash of its value.
    pub async fn keep_challenge(&self, c: &Challenge) -> Result<(), String> {
        put_json(self.state, &at::challenge(&hash(&c.challenge)), c).await
    }

    /// Takes the challenge `value` once, for `purpose`, before it expires.
    pub async fn take_challenge(
        &self,
        value: &str,
        purpose: &str,
        now_ms: i64,
    ) -> Result<(), String> {
        let bytes = take(self.state, &at::challenge(&hash(value)))
            .await?
            .ok_or("no such challenge")?;
        let mut stored: Option<Challenge> = serde_json::from_slice(&bytes).ok();
        let c = redeem(&mut stored, purpose, now_ms).map_err(|p| p.to_string())?;
        if c != value {
            return Err("the challenge does not match".into());
        }
        Ok(())
    }

    // Passkeys.

    /// Every passkey of the space.
    pub async fn passkeys(&self) -> Result<Vec<Stored>, String> {
        let keys: Vec<String> = self
            .state
            .list(at::PASSKEYS)
            .await?
            .into_iter()
            .map(|l| l.key)
            .collect();
        let mut out: Vec<Stored> = super::index::values::<S, Stored>(self.state, &keys)
            .await?
            .into_iter()
            .map(|(_, p)| p)
            .collect();
        out.sort_by_key(|p| p.added_ms);
        Ok(out)
    }

    pub(super) async fn add_passkey(
        &self,
        credential: Credential,
        how: String,
        now_ms: i64,
    ) -> Result<(), String> {
        let key = at::passkey(&hash(&credential.id));
        if self.state.has(&key).await? {
            return Err("that passkey is already enrolled".into());
        }
        put_json(
            self.state,
            &key,
            &Stored {
                credential,
                added_ms: now_ms,
                how,
            },
        )
        .await
    }

    /// Checks an assertion answering a challenge for `purpose`: the challenge taken once, the
    /// passkey one of the space's, its relying party listing the origin exactly, the signature,
    /// and its counter moved on (kept conditionally).
    pub async fn check_assertion(
        &self,
        a: &Assertion,
        purpose: &str,
        now_ms: i64,
    ) -> Result<Verified, String> {
        let client = client_data(&a.client_data)?;
        self.take_challenge(&client.challenge, purpose, now_ms)
            .await?;
        let key = at::passkey(&hash(&a.id));
        let (stored, _) = get_json::<S, Stored>(self.state, &key)
            .await?
            .ok_or("not a passkey of this space")?;
        let known = Known {
            parties: vec![self.rp.clone()],
            credentials: vec![stored.credential.clone()],
        };
        let (credential, rp) = known
            .for_assertion(&a.id, &client.origin, None)
            .map_err(|p| p.to_string())?;
        let v =
            passkeys::assert(a, credential, &client.challenge, rp).map_err(|p| p.to_string())?;
        let count = v.sign_count;
        update(self.state, &key, |p: &mut Stored| {
            let was = p.credential.sign_count;
            if (count != 0 || was != 0) && count <= was {
                return Err("the passkey's counter went backwards".into());
            }
            p.credential.sign_count = count;
            Ok(true)
        })
        .await?;
        Ok(v)
    }

    // Sessions.

    /// A new session for `person`: kept by the hash of its id; answers its `Set-Cookie`.
    pub async fn new_session(
        &self,
        env: &Env,
        person: &str,
        credential: &str,
    ) -> Result<String, String> {
        let id = b64url(&env.bytes::<32>("pigeon.console.session"));
        let h = hash(&id);
        put_json(
            self.state,
            &at::session(&h),
            &SessionRecord {
                person: person.into(),
                credential: credential.into(),
                created_ms: env.now_ms,
                expires_ms: env.now_ms + SESSION_TTL_MS,
                id_hash: h,
            },
        )
        .await?;
        Ok(session_cookie(&id))
    }

    /// The session a cookie's value names, if it is one and still good; none on a headless
    /// console, which signs nobody in.
    pub async fn session_of(&self, value: &str, now_ms: i64) -> Option<SessionRecord> {
        if self.cfg.headless() || !gate::is_session_id(value) {
            return None;
        }
        let (s, _) = get_json::<S, SessionRecord>(self.state, &at::session(&hash(value)))
            .await
            .ok()??;
        (s.expires_ms > now_ms).then_some(s)
    }

    pub(super) async fn sign_out(&self, req: &Req<'_>) -> Result<Reply, Reply> {
        if let Some(v) = cookie_value(req.cookie) {
            self.state
                .delete(&at::session(&hash(v)))
                .await
                .map_err(internal)?;
        }
        // The page goes to the gate's page after (`[gate] path`).
        let gate = crate::serve::GateRules::of(&self.cfg.settings);
        Ok(Reply::Json {
            status: 200,
            body: json!({"ok": true, "gate": gate.paths.page()}),
            set_cookie: Some(cleared_cookie()),
        })
    }

    // Proposer keys.

    /// The proposer key's id, if `key` is a live one.
    pub async fn proposer_of(&self, key: &str, now_ms: i64) -> Option<String> {
        if !PROPOSER_PREFIXES.iter().any(|p| key.starts_with(p)) {
            return None;
        }
        let h = hash(key);
        let (p, _) = get_json::<S, Proposer>(self.state, &at::proposer(&h))
            .await
            .ok()??;
        (!p.revoked && p.expires_ms > now_ms).then(|| h[..12].to_owned())
    }

    /// Every proposer key, by id.
    pub async fn proposers(&self) -> Result<Vec<(String, Proposer)>, String> {
        let mut out = self.proposers_kept().await?;
        for (h, _) in &mut out {
            h.truncate(12);
        }
        Ok(out)
    }

    /// The labels of the proposer keys among `by` (who proposals were filed by), by id: what
    /// the page, the status and the shared proposals show beside the id (plan.md I3). Read
    /// only when one of them is a key's id; a key revoked or expired keeps its label, so its
    /// proposals still say whose they were. Not read, it is empty, and only ids are shown.
    pub async fn proposer_labels<'b>(
        &self,
        by: impl IntoIterator<Item = &'b str>,
    ) -> std::collections::BTreeMap<String, String> {
        let wanted: std::collections::BTreeSet<&str> = by
            .into_iter()
            .filter(|b| pigeon_web_console::host::is_proposer_id(b))
            .collect();
        if wanted.is_empty() {
            return Default::default();
        }
        match self.proposers().await {
            Ok(keys) => keys
                .into_iter()
                .filter(|(id, p)| wanted.contains(id.as_str()) && !p.label.trim().is_empty())
                .map(|(id, p)| (id, p.label))
                .collect(),
            Err(e) => {
                crate::log(&format!("proposer keys not read: {e}"));
                Default::default()
            }
        }
    }

    /// Every proposer key, by the hash it is kept under: newest first.
    pub async fn proposers_kept(&self) -> Result<Vec<(String, Proposer)>, String> {
        let keys: Vec<String> = self
            .state
            .list(at::PROPOSERS)
            .await?
            .into_iter()
            .map(|l| l.key)
            .collect();
        let mut out: Vec<(String, Proposer)> =
            super::index::values::<S, Proposer>(self.state, &keys)
                .await?
                .into_iter()
                .map(|(k, p)| {
                    let h = k
                        .trim_start_matches(at::PROPOSERS)
                        .trim_end_matches(".json");
                    (h.to_owned(), p)
                })
                .collect();
        out.sort_by_key(|(_, p)| -p.created_ms);
        Ok(out)
    }

    pub(super) async fn proposer_new(&self, req: &Req<'_>, env: &Env) -> Result<Reply, Reply> {
        let b: LabelBody = parse(req.body)?;
        let label: String = b
            .label
            .chars()
            .filter(|c| !c.is_control())
            .take(60)
            .collect();
        let key = format!(
            "{}{}",
            PROPOSER_PREFIXES[0],
            b64url(&env.bytes::<32>("pigeon.console.proposer"))
        );
        let h = hash(&key);
        put_json(
            self.state,
            &at::proposer(&h),
            &Proposer {
                label,
                created_ms: env.now_ms,
                expires_ms: env.now_ms + PROPOSER_TTL_MS,
                revoked: false,
            },
        )
        .await
        .map_err(internal)?;
        Ok(Reply::json(
            200,
            json!({"ok": true, "id": &h[..12], "key": key}),
        ))
    }

    pub(super) async fn proposer_revoke(&self, req: &Req<'_>) -> Result<Reply, Reply> {
        let b: IdBody = parse(req.body)?;
        for l in self.state.list(at::PROPOSERS).await.map_err(internal)? {
            let h = l.key.trim_start_matches(at::PROPOSERS);
            if h.starts_with(&b.id) && b.id.len() == 12 {
                update(self.state, &l.key, |p: &mut Proposer| {
                    p.revoked = true;
                    Ok(true)
                })
                .await
                .map_err(internal)?;
                return Ok(Reply::json(200, json!({"ok": true})));
            }
        }
        Err(Reply::error(404, "no such proposer key"))
    }

    // The enrolment code: the first passkey.

    /// The code's hash, if `code` is the live enrolment code and unused.
    pub async fn enrol_open(&self, code: &str, now_ms: i64) -> Option<String> {
        let h = keys::code_hash(code)?;
        let (want, until) = keys::enrol_secret(self.enrol.as_deref()?)?;
        if h != want || now_ms >= until {
            return None;
        }
        let (state, _) = get_json::<S, State>(self.state, keys::STATE).await.ok()??;
        (!state.enrol_used.contains(&h)).then_some(h)
    }

    /// The creation options of the first passkey for the code of hash `hash`: the relying
    /// party is the lent name's, the challenge kept for the enrolment of that code.
    pub async fn enrol_begin(&self, hash: &str, env: &Env) -> Result<Value, String> {
        let c = issue(env, &enrol_purpose(hash));
        self.keep_challenge(&c).await?;
        let exclude: Vec<String> = self
            .passkeys()
            .await?
            .into_iter()
            .map(|p| p.credential.id)
            .collect();
        Ok(creation_options(&c, self.rp, OWNER, "owner", &exclude))
    }

    /// The first passkey: the registration checked against its challenge, the code spent
    /// (conditionally, so once), the passkey kept and a session begun; answers its
    /// `Set-Cookie`.
    pub async fn enrol_finish(
        &self,
        hash: &str,
        registration: &Registration,
        env: &Env,
    ) -> Result<String, String> {
        let client = client_data(&registration.client_data)?;
        self.take_challenge(&client.challenge, &enrol_purpose(hash), env.now_ms)
            .await?;
        let credential = passkeys::register(registration, &client.challenge, self.rp, OWNER)
            .map_err(|p| p.to_string())?;
        let mut spent = false;
        update(self.state, keys::STATE, |s: &mut State| {
            if s.enrol_used.iter().any(|h| h == hash) {
                return Err("the enrolment code is used".into());
            }
            s.enrol_used.push(hash.to_owned());
            spent = true;
            Ok(true)
        })
        .await?
        .ok_or("no console state: run the bootstrap")?;
        if !spent {
            return Err("the enrolment code is used".into());
        }
        let id = credential.id.clone();
        self.add_passkey(credential, "enrolment".into(), env.now_ms)
            .await?;
        self.new_session(env, OWNER, &id).await
    }

    // Passkeys after the first: approved by one the owner has.

    /// What binds adding the passkey made with creation challenge `create`.
    fn add_binding(&self, person: &str, create: &str) -> String {
        let d = write_digest(
            "passkey",
            person,
            &json!({"space": self.cfg.space}),
            &json!({"create": create}),
            None,
        );
        purpose("passkey", &d)
    }

    pub(super) async fn passkey_begin(&self, s: &SessionRecord, env: &Env) -> Result<Reply, Reply> {
        let create = issue(env, CREATE);
        let approve = Challenge {
            purpose: self.add_binding(&s.person, &create.challenge),
            challenge: b64url(&env.bytes::<32>("pigeon.console.passkey.approve")),
            expires_ms: env.now_ms + CHALLENGE_TTL_MS,
        };
        self.keep_challenge(&create).await.map_err(internal)?;
        self.keep_challenge(&approve).await.map_err(internal)?;
        let mine: Vec<String> = self
            .passkeys()
            .await
            .map_err(internal)?
            .into_iter()
            .filter(|p| p.credential.person == s.person)
            .map(|p| p.credential.id)
            .collect();
        Ok(Reply::json(
            200,
            json!({
                "get": request_options(&approve, &self.rp.id, &mine),
                "create": creation_options(&create, self.rp, &s.person, &s.person, &mine),
            }),
        ))
    }

    pub(super) async fn passkey_finish(
        &self,
        s: &SessionRecord,
        req: &Req<'_>,
        env: &Env,
    ) -> Result<Reply, Reply> {
        let b: AddBody = parse(req.body)?;
        let create = client_data(&b.registration.client_data).map_err(|e| Reply::error(400, e))?;
        let v = self
            .check_assertion(
                &b.assertion,
                &self.add_binding(&s.person, &create.challenge),
                env.now_ms,
            )
            .await
            .map_err(|e| Reply::error(403, e))?;
        if v.person != s.person {
            return Err(Reply::error(403, "another person's passkey"));
        }
        self.take_challenge(&create.challenge, CREATE, env.now_ms)
            .await
            .map_err(|e| Reply::error(403, e))?;
        let credential = passkeys::register(&b.registration, &create.challenge, self.rp, &s.person)
            .map_err(|p| Reply::error(403, p.to_string()))?;
        self.add_passkey(
            credential,
            format!("approved by {}", v.credential),
            env.now_ms,
        )
        .await
        .map_err(|e| Reply::error(409, e))?;
        Ok(Reply::json(200, json!({"ok": true})))
    }
}

/// [`PASSKEY_REMOVE_BEGIN`]'s and [`PASSKEY_REMOVE_FINISH`]'s body.
#[derive(Deserialize)]
struct RemoveBody {
    id: String,
    #[serde(default)]
    assertion: Option<Assertion>,
}

impl<S: Store, H: Http> Console<'_, S, H> {
    // Removing a passkey: confirmed with one the owner keeps.

    /// What binds removing passkey `id`.
    fn remove_binding(&self, person: &str, id: &str) -> String {
        let d = write_digest(
            "passkey-remove",
            person,
            &json!({"space": self.cfg.space}),
            &json!({"credential": id}),
            None,
        );
        purpose("passkey-remove", &d)
    }

    /// Removes one of the person's passkeys, never the last: the first step asks for a
    /// passkey (options bound to the one removed), the second checks its assertion, deletes
    /// the passkey and ends every session signed in with it.
    pub(super) async fn passkey_remove(
        &self,
        s: &SessionRecord,
        req: &Req<'_>,
        env: &Env,
    ) -> Result<Reply, Reply> {
        let b: RemoveBody = parse(req.body)?;
        let mine: Vec<String> = self
            .passkeys()
            .await
            .map_err(internal)?
            .into_iter()
            .filter(|p| p.credential.person == s.person)
            .map(|p| p.credential.id)
            .collect();
        if !mine.contains(&b.id) {
            return Err(Reply::error(404, "not a passkey of yours"));
        }
        if mine.len() < 2 {
            return Err(Reply::error(409, "your only passkey is never removed"));
        }
        let binding = self.remove_binding(&s.person, &b.id);
        if req.bare() == PASSKEY_REMOVE_BEGIN {
            let c = Challenge {
                purpose: binding,
                challenge: b64url(&env.bytes::<32>("pigeon.console.passkey.remove")),
                expires_ms: env.now_ms + CHALLENGE_TTL_MS,
            };
            self.keep_challenge(&c).await.map_err(internal)?;
            return Ok(Reply::json(200, request_options(&c, &self.rp.id, &mine)));
        }
        let a = b
            .assertion
            .as_ref()
            .ok_or_else(|| Reply::error(400, "no assertion"))?;
        let v = self
            .check_assertion(a, &binding, env.now_ms)
            .await
            .map_err(|e| Reply::error(403, e))?;
        if v.person != s.person {
            return Err(Reply::error(403, "another person's passkey"));
        }
        self.state
            .delete(&at::passkey(&hash(&b.id)))
            .await
            .map_err(internal)?;
        let sessions: Vec<String> = self
            .state
            .list(at::SESSIONS)
            .await
            .map_err(internal)?
            .into_iter()
            .map(|l| l.key)
            .collect();
        for (key, kept) in super::index::values::<S, SessionRecord>(self.state, &sessions)
            .await
            .map_err(internal)?
        {
            if kept.credential == b.id {
                self.state.delete(&key).await.map_err(internal)?;
            }
        }
        Ok(Reply::json(200, json!({"ok": true, "removed": b.id})))
    }
}

/// The gate's sign-in: the seam N3 left (`gate::Passkeys`). A headless console answers as
/// [`NoPasskeys`], the lender's decoy for a name never given.
impl<S: Store, H: Http> Passkeys for Console<'_, S, H> {
    async fn session(&self, cookie_header: Option<&str>) -> Option<Session> {
        let v = cookie_value(cookie_header)?;
        let now = crate::now();
        self.session_of(v, now)
            .await
            .map(|s| Session { person: s.person })
    }

    /// The gate's own challenge, byte for byte the decoy's shape, kept for five minutes.
    async fn challenge(&self, env: &Env, host: &str) -> Value {
        if self.cfg.headless() {
            return NoPasskeys.challenge(env, host).await;
        }
        let (options, bytes) = gate::challenge(env, host);
        let c = Challenge {
            purpose: SIGN_IN.into(),
            challenge: b64url(&bytes),
            expires_ms: env.now_ms + CHALLENGE_TTL_MS,
        };
        if let Err(e) = self.keep_challenge(&c).await {
            crate::log(&format!("challenge not kept: {e}"));
        }
        options
    }

    /// A live, unused code: the first passkey's creation options; a live grant for this name:
    /// its passkey's. Anything else: none, so the one refusal.
    async fn enrol_options(&self, env: &Env, body: &[u8]) -> Option<Value> {
        if self.cfg.headless() {
            return NoPasskeys.enrol_options(env, body).await;
        }
        let b: CodeBody = serde_json::from_slice(body).ok()?;
        let Some(hash) = self.enrol_open(&b.code, env.now_ms).await else {
            // Not the enrolment code: a grant for a passkey on this name (plan.md L4).
            return match self.grant_options(&b.code, env).await {
                Ok(options) => Some(options),
                Err(e) => {
                    crate::log(&format!("enrolment options: {e}"));
                    None
                }
            };
        };
        match self.enrol_begin(&hash, env).await {
            Ok(o) => Some(o),
            Err(e) => {
                crate::log(&format!("enrolment options: {e}"));
                None
            }
        }
    }

    /// The first passkey with a live, unused code, or one on this name with a live grant;
    /// every failure is the one refusal.
    async fn enrol(&self, env: &Env, body: &[u8]) -> Verdict {
        if self.cfg.headless() {
            return NoPasskeys.enrol(env, body).await;
        }
        let Ok(b) = serde_json::from_slice::<EnrolBody>(body) else {
            return Verdict::Refused;
        };
        let Some(hash) = self.enrol_open(&b.code, env.now_ms).await else {
            // Not the enrolment code: a grant for a passkey on this name (plan.md L4).
            return match self.grant_passkey(&b.code, &b.registration, env).await {
                Ok(set_cookie) => Verdict::SignedIn { set_cookie },
                Err(e) => {
                    crate::log(&format!("enrolment refused: {e}"));
                    Verdict::Refused
                }
            };
        };
        match self.enrol_finish(&hash, &b.registration, env).await {
            Ok(set_cookie) => Verdict::SignedIn { set_cookie },
            Err(e) => {
                crate::log(&format!("enrolment refused: {e}"));
                Verdict::Refused
            }
        }
    }

    /// Every failure is the one refusal.
    async fn verify(&self, env: &Env, host: &str, body: &[u8]) -> Verdict {
        if self.cfg.headless() {
            return NoPasskeys.verify(env, host, body).await;
        }
        let Ok(a) = serde_json::from_slice::<Assertion>(body) else {
            return Verdict::Refused;
        };
        let Ok(v) = self.check_assertion(&a, SIGN_IN, env.now_ms).await else {
            return Verdict::Refused;
        };
        match self.new_session(env, &v.person, &v.credential).await {
            Ok(set_cookie) => Verdict::SignedIn { set_cookie },
            Err(_) => Verdict::Refused,
        }
    }
}

/// Whether `who` is the owner.
pub fn is_owner(who: &Who) -> bool {
    who.is_owner()
}
