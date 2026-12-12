//! A branch of the work fork landed on canonical `main` by fast-forward (plan.md A5).
//!
//! `POST` [`LAND_PATH`] `{branch}` with a proposer key: the console makes itself a read token
//! for the work fork and a write token for the canonical repository (five minutes each,
//! audited), reads both advertisements, and asks the work fork for the branch's tip with
//! `main`'s tip as had (`git.core::protocol`, smart HTTP v1 over the Worker's `fetch`). When
//! `main` is not an ancestor of the tip it answers `behind` with `main`'s tip; else it pushes
//! the pack unchanged to the canonical repository as `<old main> <tip> refs/heads/main`, which
//! git refuses unless `main` is still the old value (then `behind` too). A pack over 32 MiB is
//! refused.
//!
//! Every landing is kept ([`landing_key`], by the commit `main` moved to, for the push events
//! to tell a landing from any other move, plan.md A4) and audited: the branch, before, after,
//! and who asked.

use pigeon_approvals_audit::{Kind, Record};
use pigeon_cloud_cloudflare::Method;
use pigeon_cloud_cloudflare::artifacts::Scope;
use pigeon_cloud_cloudflare::machine::git::RepoAsk;
use pigeon_git::protocol::{self, Advert, PACK_MAX, RECEIVE_PACK, UPLOAD_PACK};
use pigeon_kit::Env;
use pigeon_runtime_transport::Http;
use pigeon_runtime_transport::git::{LandAnswer, LandAsk, Landed, Which, branch_ok};
use serde::{Deserialize, Serialize};

use super::git::{artifacts_repo, audit_id};
use super::{Console, Reply, Req, internal, parse};
use crate::store::{Store, get_json, put_json};

pub use pigeon_runtime_transport::git::LAND_PATH;

/// Where the landings are kept, by the commit `main` moved to.
pub const LANDINGS: &str = "_pigeon/console/git/landings/";
/// `main` as the console last knew it: a landing, a push event or the reconcile.
pub const MAIN: &str = "_pigeon/console/git/main.json";

/// The ref a landing moves.
pub const MAIN_REF: &str = "refs/heads/main";

/// How long the landing's own git tokens live.
const TOKEN_TTL_S: u64 = 300;
/// The most an advertisement or a report may be.
const SMALL_MAX: usize = 1024 * 1024;

/// Where the landing that moved `main` to `after` is kept.
pub fn landing_key(after: &str) -> String {
    format!("{LANDINGS}{after}.json")
}

/// A landing as kept.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Landing {
    pub branch: String,
    pub before: String,
    pub after: String,
    /// Who asked: the proposer key's id, or the name a grant gives it.
    pub by: String,
    pub at_ms: i64,
}

/// `main` as the console last knew it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MainSeen {
    pub tip: String,
    pub at_ms: i64,
    /// How it was learned: `landing`, `push` or `reconcile`.
    pub via: String,
}

/// The audit record of `l`.
pub fn landing_record(l: &Landing) -> Record {
    let mut r = Record::new(
        Kind::Call,
        l.at_ms,
        &l.by,
        format!("landed {} on main: {} -> {}", l.branch, l.before, l.after),
    );
    r.key = Some(l.after.clone());
    r
}

fn git_headers<'a>(token: &'a str, content: Option<&'a str>) -> Vec<(&'a str, String)> {
    let mut h = vec![
        ("authorization", format!("Bearer {token}")),
        ("user-agent", "git/pigeon".to_owned()),
    ];
    if let Some(service) = content {
        h.push(("content-type", format!("application/x-{service}-request")));
        h.push(("accept", format!("application/x-{service}-result")));
    }
    h
}

impl<S: Store, H: Http> Console<'_, S, H> {
    async fn git_send(
        &self,
        method: Method,
        url: &str,
        token: &str,
        service: Option<&str>,
        body: Option<&[u8]>,
        max: usize,
    ) -> Result<Vec<u8>, Reply> {
        let h = git_headers(token, service);
        let h: Vec<(&str, &str)> = h.iter().map(|(k, v)| (*k, v.as_str())).collect();
        let r = self
            .http
            .send_to(method, url, &h, body, max)
            .await
            .map_err(|e| Reply::error(502, e))?;
        if r.status != 200 {
            return Err(Reply::error(
                502,
                format!(
                    "{url}: HTTP {}: {}",
                    r.status,
                    String::from_utf8_lossy(&r.body[..r.body.len().min(200)])
                ),
            ));
        }
        Ok(r.body)
    }

    async fn advert(&self, remote: &str, token: &str, service: &str) -> Result<Advert, Reply> {
        let url = format!("{remote}/info/refs?service={service}");
        let body = self
            .git_send(Method::Get, &url, token, None, None, SMALL_MAX)
            .await?;
        protocol::parse_advert(&body, service).map_err(|p| Reply::error(502, format!("{url}: {p}")))
    }

    /// `branch` of the work fork landed on canonical `main` for proposer `by` ([`LAND_PATH`]).
    pub(super) async fn git_land(
        &self,
        by: &str,
        req: &Req<'_>,
        env: &Env,
    ) -> Result<Reply, Reply> {
        let LandAsk { branch } = parse(req.body)?;
        branch_ok(&branch).map_err(|p| Reply::error(422, p.to_string()))?;
        let Some((namespace, canonical)) = artifacts_repo(&self.cfg.record) else {
            return Err(Reply::error(
                409,
                "this space's repository is not in Artifacts",
            ));
        };
        let work = Which::Work.name(canonical);
        let tokens = self
            .issue_git_tokens(
                by,
                namespace,
                &[
                    RepoAsk {
                        repo: work.clone(),
                        scope: Scope::Read,
                        ttl_s: TOKEN_TTL_S,
                    },
                    RepoAsk {
                        repo: canonical.to_owned(),
                        scope: Scope::Write,
                        ttl_s: TOKEN_TTL_S,
                    },
                ],
                env,
            )
            .await?;
        let [w, c] = tokens.as_slice() else {
            return Err(internal("the landing's tokens were not made"));
        };
        let (Some(wt), Some(ct)) = (w.token.as_deref(), c.token.as_deref()) else {
            return Err(internal("the landing's tokens were not handed back"));
        };
        let theirs = self.advert(&c.remote, ct, RECEIVE_PACK).await?;
        let Some(main) = theirs.get(MAIN_REF).map(str::to_owned) else {
            return Err(Reply::error(
                409,
                "the canonical repository has no main: seed it first (plan.md A3)",
            ));
        };
        let ours = self.advert(&w.remote, wt, UPLOAD_PACK).await?;
        let Some(tip) = ours.get(&format!("refs/heads/{branch}")).map(str::to_owned) else {
            return Err(Reply::error(
                404,
                format!("the work fork has no branch {branch}"),
            ));
        };
        let answer = |status, after: &str, main: &str| {
            Reply::json(
                200,
                serde_json::json!(LandAnswer {
                    status,
                    branch: branch.clone(),
                    before: main.to_owned(),
                    after: after.to_owned(),
                    main: main.to_owned(),
                }),
            )
        };
        if tip == main {
            return Ok(answer(Landed::UpToDate, &tip, &main));
        }
        let ask = protocol::upload_request(&tip, Some(&main), &ours)
            .map_err(|p| Reply::error(502, p.to_string()))?;
        let got = self
            .git_send(
                Method::Post,
                &format!("{}/git-upload-pack", w.remote),
                wt,
                Some(UPLOAD_PACK),
                Some(&ask),
                PACK_MAX + SMALL_MAX,
            )
            .await?;
        let pack = protocol::upload_pack(&got).map_err(|p| Reply::error(502, p.to_string()))?;
        drop(got);
        let forward =
            protocol::forward(&pack, &main, &tip).map_err(|p| Reply::error(502, p.to_string()))?;
        if !forward {
            return Ok(answer(Landed::Behind, &tip, &main));
        }
        let push = protocol::receive_request(&main, &tip, MAIN_REF, &theirs, &pack)
            .map_err(|p| Reply::error(422, p.to_string()))?;
        drop(pack);
        let said = self
            .git_send(
                Method::Post,
                &format!("{}/git-receive-pack", c.remote),
                ct,
                Some(RECEIVE_PACK),
                Some(&push),
                SMALL_MAX,
            )
            .await?;
        let report = protocol::receive_report(&said, theirs.has("side-band-64k"))
            .map_err(|p| Reply::error(502, p.to_string()))?;
        if let Some(why) = &report.unpack {
            return Err(Reply::error(502, format!("the pack was not taken: {why}")));
        }
        if !report.moved(MAIN_REF) {
            // main moved since it was read: what it is now, to rebase on.
            let now = match self.advert(&c.remote, ct, RECEIVE_PACK).await {
                Ok(a) => a.get(MAIN_REF).unwrap_or(&main).to_owned(),
                Err(_) => main.clone(),
            };
            let mut r = answer(Landed::Behind, &tip, &main);
            if let Reply::Json { body, .. } = &mut r {
                body["main"] = now.into();
            }
            return Ok(r);
        }
        let l = Landing {
            branch: branch.clone(),
            before: main.clone(),
            after: tip.clone(),
            by: self.actor(by, env.now_ms).await,
            at_ms: env.now_ms,
        };
        put_json(self.state, &landing_key(&tip), &l)
            .await
            .map_err(internal)?;
        self.keep_main(&tip, "landing", env.now_ms).await;
        self.audit(&audit_id(&format!("land-{tip}")), &landing_record(&l))
            .await;
        let mut r = answer(Landed::Landed, &tip, &tip);
        if let Reply::Json { body, .. } = &mut r {
            body["before"] = main.into();
        }
        Ok(r)
    }

    /// The landing that moved `main` to `after`, if one did.
    pub(crate) async fn landing(&self, after: &str) -> Result<Option<Landing>, String> {
        Ok(get_json::<S, Landing>(self.state, &landing_key(after))
            .await?
            .map(|(l, _)| l))
    }

    /// `main` as last known.
    pub(crate) async fn main_seen(&self) -> Result<Option<MainSeen>, String> {
        Ok(get_json::<S, MainSeen>(self.state, MAIN)
            .await?
            .map(|(m, _)| m))
    }

    /// Keeps `tip` as `main`, learned `via`; a failure is logged.
    pub async fn keep_main(&self, tip: &str, via: &str, now_ms: i64) {
        let m = MainSeen {
            tip: tip.to_owned(),
            at_ms: now_ms,
            via: via.to_owned(),
        };
        if let Err(e) = put_json(self.state, MAIN, &m).await {
            crate::log(&format!("main's tip not kept: {e}"));
        }
    }
}
