//! Reads of the space's bound buckets under a read grant (`buckets.read`, plan.md Q).
//!
//! - **The grant** is a capability write, `<space>:buckets.read.grant`, proposed at
//!   `WRITE_PATH` and approved with the owner's passkey (on a headless space, by its approver
//!   from their own console). Once approved the executor keeps it at [`grant_key`]
//!   ([`grant_write`]); it stands until its terms' minutes from its approval have passed, or
//!   it is revoked.
//! - **Revoking** only narrows: [`REVOKE_PATH`] takes it from any proposer key of the space or
//!   the owner's session, at once; `buckets.read.revoke` does the same as a proposal.
//! - **The reads** ([`LIST_PATH`], [`HEAD_PATH`], [`ZIP_PATH`], [`BYTES_PATH`]) are a proposer
//!   key's: each checked first against the deny list (`buckets.read::deny`: `_pigeon/`, the
//!   mail prefix, `_private/`), then against the key's standing grants
//!   (`buckets.read::check`), then counted against the grant's per-day limits
//!   ([`usage_key`], `buckets.read::Usage`). Only buckets the Worker binds are read, through
//!   its bindings: the imported buckets (`IMPORTED_<n>`), the content bucket and the site
//!   bucket. A listing leaves out every key no grant reads (`hidden`).
//! - **A dehydrated original** is answered `410`, naming its lighter copy when the bucket holds
//!   one. An ask with `lighter` reads that copy instead (a head or a range), under the grant
//!   that reads the original, the answer saying so (`Lighter`): never bytes passed off as the
//!   original's.
//! - **On the record**: the grant made and revoked, and each hour's reads by bucket, kept in
//!   the audit bucket (`approvals.audit`) once the hour is over, and shown in Past activity.

use base64::Engine as _;
use pigeon_approvals::executor::Order;
use pigeon_approvals_audit::{Kind, Record as AuditRecord};
use pigeon_buckets_read::{
    self as read, Action, Census, DIRECTORY_MAX, Grant, HOUR_MS, RANGE_MAX, Revoke, Role, TAIL,
    Tail, Terms, Usage, day_of,
};
use pigeon_kit::Env;
use pigeon_kit::address::SpaceRef;
use pigeon_kit::change::Subject;
use pigeon_kit::problem::{Problem, Problems};
use pigeon_runtime_transport::Http;
use pigeon_runtime_transport::buckets::{
    BytesAnswer, BytesAsk, GrantView, GrantsAnswer, HeadAnswer, KeyAsk, Lighter, ListAnswer,
    ListAsk, ObjectView, PAGE_MAX, RevokeAsk,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub use pigeon_runtime_transport::buckets::{
    BYTES_PATH, GRANTS_PATH, HEAD_PATH, LIST_PATH, PATHS, REVOKE_PATH, ZIP_PATH,
};

use super::writes::{DISPATCH, Dispatch};
use super::{Console, Reply, Req, internal, parse};
use crate::store::{Object, Store, get_json, put_json, update};

/// `buckets.read`'s `grant`, run by the executor: the grant kept.
pub const BUCKETS_READ_GRANT: &str = "buckets.read.grant";
/// `buckets.read`'s `revoke`, run by the executor: the grant ended.
pub const BUCKETS_READ_REVOKE: &str = "buckets.read.revoke";

/// Where read grants are kept: `<id>.json`.
pub const GRANTS_AT: &str = "_pigeon/console/reads/grants/";
/// Where what each grant read is kept, by day: `<day>/<grant>.json`.
pub const USAGE_AT: &str = "_pigeon/console/reads/usage/";
/// Days of reads Past activity shows.
pub const DAYS_SHOWN: i64 = 14;
/// At most this many days' usage of a grant are read for Past activity.
pub const USAGE_SHOWN: usize = 64;

/// Where read grant `id` is kept.
pub fn grant_key(id: &str) -> String {
    format!("{GRANTS_AT}{id}.json")
}

/// Where what grant `grant` read on `day` (Unix ms / a day) is kept.
pub fn usage_key(day: i64, grant: &str) -> String {
    format!("{USAGE_AT}{day:08}/{grant}.json")
}

/// A grant as kept: the grant, and the order it was made under (once).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeptGrant {
    pub grant: Grant,
    /// The order's idempotency key (`<approval>/<digest>/<index>`).
    pub key: String,
}

/// What a grant read on a day, as kept: and until when its hours are on the record.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeptUsage {
    pub usage: Usage,
    /// Hours that start before this are in the audit bucket.
    #[serde(default)]
    pub audited_ms: i64,
}

fn refuse(m: impl Into<String>) -> Problems {
    Problems::one(Problem::error(DISPATCH, m.into()))
}

/// `buckets.read.grant`: the approved grant kept for the reads.
pub mod grant_write {
    use super::*;

    /// The terms, refused unless they check and are for `space`.
    pub fn check(space: &str, subject: &Subject) -> Result<Terms, String> {
        let terms: Terms = subject.change_as().map_err(|p| p.to_string())?;
        terms
            .check()
            .into_result(())
            .map_err(|p| format!("the grant: {p}"))?;
        if terms.space != space || !subject.to.is_in(&SpaceRef::local(space)) {
            return Err(format!(
                "the grant reads space {}, not {space}",
                terms.space
            ));
        }
        Ok(terms)
    }

    fn answer(k: &KeptGrant) -> Value {
        json!({
            "grant": k.grant.terms.grant,
            "key": k.grant.terms.key,
            "ends_ms": k.grant.ends_ms,
            "kept": grant_key(&k.grant.terms.grant),
        })
    }

    pub async fn dispatch<S: Store>(state: &S, d: &Dispatch<'_>) -> Result<Value, Problems> {
        let space = d.order.subject.to.space.id.clone();
        let terms = check(&space, &d.order.subject).map_err(refuse)?;
        let key = grant_key(&terms.grant);
        if let Some((k, _)) = get_json::<S, KeptGrant>(state, &key)
            .await
            .map_err(refuse)?
        {
            if k.key == d.order.key {
                return Ok(answer(&k));
            }
            return Err(refuse(format!(
                "read grant {} was made before: a grant id is made once",
                terms.grant
            )));
        }
        let (by, at) = d.approved();
        let k = KeptGrant {
            grant: Grant::approved(terms, d.proposal, &by, at.max(d.now_ms)),
            key: d.order.key.clone(),
        };
        put_json(state, &key, &k).await.map_err(refuse)?;
        Ok(answer(&k))
    }

    pub async fn kept<S: Store>(state: &S, order: &Order) -> Result<Option<Value>, String> {
        let Ok(terms) = order.subject.change_as::<Terms>() else {
            return Ok(None);
        };
        if !read::valid_id(&terms.grant) {
            return Ok(None);
        }
        let got = get_json::<S, KeptGrant>(state, &grant_key(&terms.grant)).await?;
        Ok(got
            .filter(|(k, _)| k.key == order.key)
            .map(|(k, _)| answer(&k)))
    }
}

/// `buckets.read.revoke`: the grant ended, as [`REVOKE_PATH`] ends it.
pub mod revoke_write {
    use super::*;

    pub fn check(space: &str, subject: &Subject) -> Result<Revoke, String> {
        let r: Revoke = subject.change_as().map_err(|p| p.to_string())?;
        r.check()
            .into_result(())
            .map_err(|p| format!("the revocation: {p}"))?;
        if r.space != space || !subject.to.is_in(&SpaceRef::local(space)) {
            return Err(format!("the grant is of space {}, not {space}", r.space));
        }
        Ok(r)
    }

    pub async fn dispatch<S: Store>(state: &S, d: &Dispatch<'_>) -> Result<Value, Problems> {
        let space = d.order.subject.to.space.id.clone();
        let r = check(&space, &d.order.subject).map_err(refuse)?;
        let (by, _) = d.approved();
        let k = revoke(state, &r.grant, &by, d.now_ms)
            .await
            .map_err(refuse)?;
        Ok(json!({ "grant": r.grant, "state": k.grant.state(d.now_ms) }))
    }

    pub async fn kept<S: Store>(state: &S, order: &Order) -> Result<Option<Value>, String> {
        let Ok(r) = order.subject.change_as::<Revoke>() else {
            return Ok(None);
        };
        if !read::valid_id(&r.grant) {
            return Ok(None);
        }
        let got = get_json::<S, KeptGrant>(state, &grant_key(&r.grant)).await?;
        Ok(got.filter(|(k, _)| k.grant.revoked_ms.is_some()).map(
            |(k, _)| json!({ "grant": r.grant, "state": "revoked", "at_ms": k.grant.revoked_ms }),
        ))
    }
}

/// What a read grant's card says of it beyond its fields: [`Terms::lines`] (none for another
/// write, or terms that do not read).
pub fn card_lines(tool: &str, subject: &Subject) -> Vec<String> {
    if tool != BUCKETS_READ_GRANT {
        return Vec::new();
    }
    subject
        .change_as::<Terms>()
        .map(|t| t.lines())
        .unwrap_or_default()
}

/// Ends grant `id` at once, by `by`; it was already ended is no error (revoking only narrows).
pub async fn revoke<S: Store>(
    state: &S,
    id: &str,
    by: &str,
    now_ms: i64,
) -> Result<KeptGrant, String> {
    update(state, &grant_key(id), |k: &mut KeptGrant| {
        Ok(k.grant.revoke(by, now_ms))
    })
    .await?
    .ok_or_else(|| format!("no read grant {id} is kept"))
}

/// Every read grant kept, newest first.
pub async fn grants<S: Store>(state: &S) -> Result<Vec<KeptGrant>, String> {
    let mut out = Vec::new();
    for l in state.list(GRANTS_AT).await? {
        if let Some((k, _)) = get_json::<S, KeptGrant>(state, &l.key).await? {
            out.push(k);
        }
    }
    out.sort_by_key(|k| std::cmp::Reverse(k.grant.approved_ms));
    Ok(out)
}

/// One hour's reads of a bucket under a grant, by whom, as Past activity shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadHour {
    pub grant: String,
    /// The proposer key the grant is for.
    pub key: String,
    pub hour: read::Hour,
}

/// Each hour's reads of the last [`DAYS_SHOWN`] days, newest first: from the newest
/// [`USAGE_SHOWN`] days' usage of a grant at most.
pub async fn hours<S: Store>(state: &S, now_ms: i64) -> Result<Vec<ReadHour>, String> {
    let since = day_of(now_ms) - DAYS_SHOWN;
    let mut listed = state.list(USAGE_AT).await?;
    if listed.is_empty() {
        return Ok(Vec::new());
    }
    listed.sort_by(|a, b| b.key.cmp(&a.key));
    listed.truncate(USAGE_SHOWN);
    let grants = grants(state).await?;
    let mut out = Vec::new();
    for l in listed {
        let day = l.key[USAGE_AT.len()..]
            .split('/')
            .next()
            .and_then(|d| d.parse::<i64>().ok());
        if day.is_none_or(|d| d < since) {
            continue;
        }
        let Some((k, _)) = get_json::<S, KeptUsage>(state, &l.key).await? else {
            continue;
        };
        let key = grants
            .iter()
            .find(|g| g.grant.terms.grant == k.usage.grant)
            .map(|g| g.grant.terms.key.clone())
            .unwrap_or_default();
        for h in k.usage.hours {
            out.push(ReadHour {
                grant: k.usage.grant.clone(),
                key: key.clone(),
                hour: h,
            });
        }
    }
    out.sort_by_key(|h| std::cmp::Reverse(h.hour.hour_ms));
    Ok(out)
}

/// The audit record of one hour's reads.
pub fn hour_record(grant: &str, key: &str, h: &read::Hour) -> AuditRecord {
    let mut r = AuditRecord::new(Kind::Call, h.hour_ms, key, h.words(key, grant));
    r.grant = Some(grant.to_owned());
    r.subjects = vec![format!("bucket:{}", h.bucket)];
    r
}

/// The audit record of a read grant revoked.
pub fn revoked_record(grant: &str, key: &str, by: &str, at_ms: i64) -> AuditRecord {
    let mut r = AuditRecord::new(
        Kind::Revoked,
        at_ms,
        by,
        format!("{by} revoked read grant {grant}: proposer key {key} reads no bucket under it"),
    );
    r.by = Some(by.to_owned());
    r.grant = Some(grant.to_owned());
    r
}

fn problems_reply(status: u16, p: &Problems) -> Reply {
    let code = p
        .iter()
        .next()
        .map(|p| p.code.to_string())
        .unwrap_or_default();
    Reply::json(
        status,
        json!({ "ok": false, "error": p.to_string(), "code": code }),
    )
}

fn view(o: Object) -> ObjectView {
    ObjectView {
        key: o.key,
        size: o.size,
        etag: o.etag,
        uploaded_ms: o.uploaded_ms,
        content_type: o.content_type,
        dehydrated: false,
    }
}

/// A bucket the Worker binds, as a read sees it.
struct Bound<'s, S> {
    store: &'s S,
    role: Role,
    /// Its mail prefix, when it holds the space's mail.
    mail: Option<String>,
}

impl<S: Store, H: Http> Console<'_, S, H> {
    /// The bound bucket `name`: an imported one, the content bucket or the site bucket.
    fn bound(&self, name: &str) -> Option<Bound<'_, S>> {
        if let Some((_, s)) = self.imported.iter().find(|(n, _)| n == name) {
            return Some(Bound {
                store: *s,
                role: Role::Imported,
                mail: None,
            });
        }
        if let Some(content) = self.content
            && self.cfg.settings.content_bucket() == Some(name)
        {
            // The data bucket holds the mail too, under its prefix (a content bucket of its
            // own does not).
            let data = self
                .cfg
                .settings
                .buckets
                .as_ref()
                .is_some_and(|b| b.data == name);
            return Some(Bound {
                store: content,
                role: Role::Content,
                mail: data.then(|| self.cfg.settings.mail_prefix().to_owned()),
            });
        }
        self.buckets
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, s)| Bound {
                store: *s,
                role: Role::Site,
                mail: None,
            })
    }

    /// The bucket, the grant that lets `id` do `action` at `path` in it, and the day's usage
    /// admitted for it (`bytes` read): refused with why.
    async fn admit(
        &self,
        id: &str,
        bucket: &str,
        action: Action,
        path: &str,
        bytes: u64,
        now_ms: i64,
    ) -> Result<(Bound<'_, S>, Grant), Reply> {
        let Some(b) = self.bound(bucket) else {
            return Err(problems_reply(
                404,
                &Problems::one(Problem::error(
                    read::codes::UNBOUND,
                    format!(
                        "{bucket} is not a bucket this Worker binds: an imported bucket, the content bucket or the site bucket"
                    ),
                )),
            ));
        };
        let kept = grants(self.state).await.map_err(internal)?;
        let all: Vec<Grant> = kept.into_iter().map(|k| k.grant).collect();
        let ask = read::Ask {
            key_id: id,
            bucket,
            role: b.role,
            mail: b.mail.as_deref(),
            action,
            path,
        };
        let g = read::check(&all, &ask, now_ms)
            .map_err(|p| problems_reply(403, &p))?
            .clone();
        self.take(&g, action, bytes, bucket, now_ms).await?;
        Ok((b, g))
    }

    /// Counts `action` reading `bytes` of `bucket` against grant `g`'s day, refused past a
    /// limit; the hours before this one go on the record once.
    async fn take(
        &self,
        g: &Grant,
        action: Action,
        bytes: u64,
        bucket: &str,
        now_ms: i64,
    ) -> Result<(), Reply> {
        let id = &g.terms.grant;
        let key = usage_key(day_of(now_ms), id);
        if self.state.get(&key).await.map_err(internal)?.is_none() {
            let fresh = KeptUsage {
                usage: Usage::of_day(id, now_ms),
                audited_ms: 0,
            };
            put_json(self.state, &key, &fresh).await.map_err(internal)?;
        }
        let limits = g.terms.limits;
        let hour = now_ms - now_ms.rem_euclid(HOUR_MS);
        let mut refused: Option<Problems> = None;
        let mut to_audit: Vec<read::Hour> = Vec::new();
        update(self.state, &key, |k: &mut KeptUsage| {
            refused = None;
            to_audit.clear();
            if let Err(p) = k.usage.admit(&limits, action, bytes, bucket, now_ms) {
                refused = Some(p);
                return Ok(false);
            }
            to_audit = k
                .usage
                .hours
                .iter()
                .filter(|h| h.hour_ms >= k.audited_ms && h.hour_ms < hour)
                .cloned()
                .collect();
            if !to_audit.is_empty() {
                k.audited_ms = hour;
            }
            Ok(true)
        })
        .await
        .map_err(internal)?;
        if let Some(p) = refused {
            return Err(problems_reply(429, &p));
        }
        for h in &to_audit {
            self.audit(id, &hour_record(id, &g.terms.key, h)).await;
        }
        Ok(())
    }

    /// Takes `bytes` more read under `g` (a zip's directory, once its size is known).
    async fn charge(&self, g: &Grant, bytes: u64, bucket: &str, now_ms: i64) -> Result<(), Reply> {
        self.take(g, Action::Bytes, bytes, bucket, now_ms).await
    }

    /// A content blob a dehydrate tombstoned or purged is answered `410` with where its bytes
    /// are (0.21.12): its key in the content bucket only, never mail's or another bucket's.
    /// Its lighter copy, when the bucket holds one, is what to read instead if `lighter` asks
    /// for it, and is named in the `410` if not (0.23.4). None for a blob that is there.
    async fn dehydrated(
        &self,
        b: &Bound<'_, S>,
        key: &str,
        lighter: bool,
    ) -> Result<Option<Lighter>, Reply> {
        if b.role != Role::Content {
            return Ok(None);
        }
        let Some(d) = crate::dehydrate::dehydrated(self.state, key)
            .await
            .map_err(internal)?
        else {
            return Ok(None);
        };
        let copy = crate::dehydrate::lighter(b.store, key, &d.sha256)
            .await
            .map_err(internal)?;
        match copy {
            Some(l) if lighter => Ok(Some(l)),
            l => Err(crate::dehydrate::gone_reply(&d, l.as_ref())),
        }
    }

    /// The read routes, for proposer key `id`; none for another path.
    pub(super) async fn bucket_route(
        &self,
        id: &str,
        req: &Req<'_>,
        env: &Env,
    ) -> Option<Result<Reply, Reply>> {
        let now = env.now_ms;
        let path = req.bare();
        let get = req.method == "GET";
        let post = req.method == "POST";
        Some(match (path, get, post) {
            (LIST_PATH, _, true) => self.bucket_list(id, req, now).await,
            (HEAD_PATH, _, true) => self.bucket_head(id, req, now).await,
            (ZIP_PATH, _, true) => self.bucket_zip(id, req, now).await,
            (BYTES_PATH, _, true) => self.bucket_bytes(id, req, now).await,
            (GRANTS_PATH, true, _) => self.read_grants_reply(now).await,
            (REVOKE_PATH, _, true) => self.read_revoke(id, req, now).await,
            _ => return None,
        })
    }

    async fn bucket_list(&self, id: &str, req: &Req<'_>, now: i64) -> Result<Reply, Reply> {
        let a: ListAsk = parse(req.body)?;
        let (b, _) = self
            .admit(id, &a.bucket, Action::List, &a.prefix, 0, now)
            .await?;
        let limit = a.limit.unwrap_or(PAGE_MAX).clamp(1, PAGE_MAX);
        let page = b
            .store
            .page(
                &a.prefix,
                a.delimiter.as_deref(),
                a.cursor.as_deref(),
                limit,
            )
            .await
            .map_err(internal)?;
        let mail = b.mail.as_deref();
        // 0.21.12: the content blobs a dehydrate tombstoned, badged.
        let marked = if b.role == Role::Content {
            crate::dehydrate::dehydrated_under(self.state, &a.prefix)
                .await
                .map_err(internal)?
        } else {
            Default::default()
        };
        let mut hidden = 0u64;
        let mut objects = Vec::new();
        for o in page.objects {
            if read::deny::denied(&o.key, mail).is_some() {
                hidden += 1;
            } else {
                let mut v = view(o);
                v.dehydrated = marked.contains(&v.key);
                objects.push(v);
            }
        }
        let prefixes = page
            .prefixes
            .into_iter()
            .filter(|p| {
                let shown = read::deny::shown(p, mail);
                hidden += u64::from(!shown);
                shown
            })
            .collect();
        let answer = ListAnswer {
            bucket: a.bucket,
            objects,
            prefixes,
            cursor: page.cursor,
            hidden,
        };
        Ok(Reply::json(200, json!(answer)))
    }

    async fn bucket_head(&self, id: &str, req: &Req<'_>, now: i64) -> Result<Reply, Reply> {
        let a: KeyAsk = parse(req.body)?;
        let (b, _) = self
            .admit(id, &a.bucket, Action::Head, &a.key, 0, now)
            .await?;
        let lighter = self.dehydrated(&b, &a.key, a.lighter).await?;
        let key = lighter.as_ref().map_or(&a.key, |l| &l.key);
        let mut object = b.store.head(key).await.map_err(internal)?.map(view);
        if let (Some(o), Some(l)) = (&mut object, &lighter) {
            o.content_type = Some(l.mime.clone());
        }
        Ok(Reply::json(
            200,
            json!(HeadAnswer {
                bucket: a.bucket,
                object,
                lighter,
            }),
        ))
    }

    async fn bucket_bytes(&self, id: &str, req: &Req<'_>, now: i64) -> Result<Reply, Reply> {
        let a: BytesAsk = parse(req.body)?;
        if a.length == 0 || a.length > RANGE_MAX {
            return Err(problems_reply(
                400,
                &Problems::one(Problem::error(
                    read::codes::TOO_LARGE,
                    format!("a read is 1 to {RANGE_MAX} bytes, not {}", a.length),
                )),
            ));
        }
        let (b, _) = self
            .admit(id, &a.bucket, Action::Bytes, &a.key, a.length, now)
            .await?;
        let lighter = self.dehydrated(&b, &a.key, a.lighter).await?;
        let key = lighter.as_ref().map_or(a.key, |l| l.key.clone());
        let Some((bytes, size)) = b
            .store
            .range(&key, a.offset, a.length)
            .await
            .map_err(internal)?
        else {
            return Err(Reply::error(404, format!("no object at {key}")));
        };
        Ok(Reply::json(
            200,
            json!(BytesAnswer {
                bucket: a.bucket,
                key,
                offset: a.offset,
                size,
                base64: base64::engine::general_purpose::STANDARD.encode(bytes),
                lighter,
            }),
        ))
    }

    /// A zip's directory: its last bytes, then its ZIP64 end record if it is elsewhere, then
    /// its central directory (at most [`DIRECTORY_MAX`]) and a stored `mimetype` member's
    /// text, each read counted against the grant's bytes; counted by `buckets.read::census`.
    async fn bucket_zip(&self, id: &str, req: &Req<'_>, now: i64) -> Result<Reply, Reply> {
        let a: KeyAsk = parse(req.body)?;
        let (b, g) = self
            .admit(id, &a.bucket, Action::Zip, &a.key, 0, now)
            .await?;
        self.dehydrated(&b, &a.key, false).await?;
        let Some(head) = b.store.head(&a.key).await.map_err(internal)? else {
            return Err(Reply::error(404, format!("no object at {}", a.key)));
        };
        let size = head.size;
        let want = TAIL.min(size);
        self.charge(&g, want, &a.bucket, now).await?;
        let tail = self.range_of(b.store, &a.key, size - want, want).await?;
        let not_zip = |p: Problems| problems_reply(422, &p);
        let end = match read::zip::tail(size, &tail).map_err(not_zip)? {
            Tail::End(e) => e,
            Tail::Zip64At { offset, split } => {
                self.charge(&g, read::zip::EOCD64_LEN, &a.bucket, now)
                    .await?;
                let record = self
                    .range_of(b.store, &a.key, offset, read::zip::EOCD64_LEN)
                    .await?;
                read::zip::end64(&record, split).map_err(not_zip)?
            }
        };
        let limits = pigeon_content_archive::Limits::default();
        if end.cd_size > DIRECTORY_MAX || end.cd_offset.saturating_add(end.cd_size) > size {
            let c = read::census(&a.key, size, &end, None, None, &limits);
            return Ok(Reply::json(200, json!(c)));
        }
        self.charge(&g, end.cd_size, &a.bucket, now).await?;
        let cd = self
            .range_of(b.store, &a.key, end.cd_offset, end.cd_size)
            .await?;
        let mut mimetype = None;
        if let Some((offset, len)) = read::zip::mimetype_range(&cd, &end) {
            let len = len.min(size.saturating_sub(offset));
            self.charge(&g, len, &a.bucket, now).await?;
            let local = self.range_of(b.store, &a.key, offset, len).await?;
            mimetype = read::zip::mimetype_text(&local);
        }
        let c: Census = read::census(&a.key, size, &end, Some(&cd), mimetype.as_deref(), &limits);
        Ok(Reply::json(200, json!(c)))
    }

    async fn range_of(&self, s: &S, key: &str, offset: u64, length: u64) -> Result<Vec<u8>, Reply> {
        match s.range(key, offset, length).await.map_err(internal)? {
            Some((bytes, _)) => Ok(bytes),
            None => Err(Reply::error(404, format!("no object at {key}"))),
        }
    }

    /// The read grants kept, with their state and what each read today.
    pub(super) async fn read_grants(&self, now: i64) -> Result<Vec<GrantView>, String> {
        let mut out = Vec::new();
        for k in grants(self.state).await? {
            let id = k.grant.terms.grant.clone();
            let today = get_json::<S, KeptUsage>(self.state, &usage_key(day_of(now), &id))
                .await?
                .map(|(u, _)| u.usage);
            out.push(GrantView {
                state: k.grant.state(now).to_owned(),
                grant: k.grant,
                today,
            });
        }
        Ok(out)
    }

    async fn read_grants_reply(&self, now: i64) -> Result<Reply, Reply> {
        let grants = self.read_grants(now).await.map_err(internal)?;
        Ok(Reply::json(200, json!(GrantsAnswer { grants })))
    }

    /// Ends a read grant at once, for any proposer key of the space or the owner's session:
    /// it only narrows.
    pub(super) async fn read_revoke(
        &self,
        by: &str,
        req: &Req<'_>,
        now: i64,
    ) -> Result<Reply, Reply> {
        let a: RevokeAsk = parse(req.body)?;
        if !read::valid_id(&a.grant) {
            return Err(Reply::error(400, "a grant id is 1 to 64 of a-z, 0-9 and -"));
        }
        let before = get_json::<S, KeptGrant>(self.state, &grant_key(&a.grant))
            .await
            .map_err(internal)?
            .map(|(k, _)| k);
        let Some(before) = before else {
            return Err(Reply::error(
                404,
                format!("no read grant {} is kept", a.grant),
            ));
        };
        let k = revoke(self.state, &a.grant, by, now)
            .await
            .map_err(internal)?;
        let newly = before.grant.revoked_ms.is_none();
        if newly {
            self.audit(
                &a.grant,
                &revoked_record(&a.grant, &k.grant.terms.key, by, now),
            )
            .await;
        }
        Ok(Reply::json(
            200,
            json!({
                "ok": true,
                "grant": a.grant,
                "revoked": newly,
                "state": k.grant.state(now),
            }),
        ))
    }
}
