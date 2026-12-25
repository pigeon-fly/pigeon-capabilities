//! A space's git host in Artifacts, from the console (plan.md A2): git tokens for a proposer.
//!
//! - A read token for either repository (up to a day) and a write token for the work fork
//!   (up to an hour) are made for the asker at once ([`TOKEN_PATH`],
//!   `pigeon_runtime_transport::git::decide`), on an account token minted for that and
//!   revoked (`cloud.cloudflare::machine::git::RepoTokens`).
//! - A write token for the canonical repository is never made at once: it is filed as a
//!   proposal ([`Proposal::git_token`]) the owner approves with the passkey, as any host plan.
//!   Its run applies nothing; its proposer then claims the token once (the same path, with the
//!   proposal's id), within an hour of the approval, for at most an hour. It is for seeding the
//!   repository by a mirror push (plan.md A3).
//!
//! Every token made is an audit record: its id, repository, scope, expiry and who asked;
//! never its value, which goes to the asker alone.

use pigeon_approvals_audit::{Kind, Record};
use pigeon_cloud_cloudflare::artifacts::{Scope, remote};
use pigeon_cloud_cloudflare::machine::git::{RepoAsk, RepoTokens};
use pigeon_cloud_tokens::proposal::GitToken;
use pigeon_cloud_tokens::{Outcome, Status as RunStatus};
use pigeon_kit::{Digest, Env};
use pigeon_runtime_transport::git::{Decision, TokenAnswer, TokenAsk, Which, decide};
use pigeon_runtime_transport::{Http, Keys, Runner};
use pigeon_spaces::Repo;
use serde_json::json;

use super::proposals::{Proposal, Staged, Status};
use super::writes::no_inputs;
use super::{Console, MAX_PENDING, PROPOSAL_TTL_MS, Reply, Req, at, internal, parse};
use crate::store::{Store, get_json, put_json, update};

pub use pigeon_runtime_transport::git::TOKEN_PATH;

/// How long after the owner's approval a canonical write token may be claimed.
pub const CLAIM_MS: i64 = 60 * 60 * 1000;

/// The space's repository in Artifacts: its namespace and canonical repository's name.
pub fn artifacts_repo(record: &pigeon_spaces::Record) -> Option<(&str, &str)> {
    match &record.repo {
        Some(Repo::Artifacts { namespace, repo }) => Some((namespace, repo)),
        _ => None,
    }
}

/// The audit record of git token `id` made for `actor`.
pub fn token_record(
    actor: &str,
    repo: &str,
    scope: Scope,
    id: &str,
    expires_at: &str,
    now_ms: i64,
) -> Record {
    let mut r = Record::new(
        Kind::Call,
        now_ms,
        actor,
        format!(
            "a git {} token for {repo} until {expires_at} (token {id})",
            scope.as_str()
        ),
    );
    r.key = Some(id.to_owned());
    r
}

/// An audit record's id from anything: `[a-z0-9-]` alone.
pub fn audit_id(s: &str) -> String {
    s.chars()
        .map(|c| c.to_ascii_lowercase())
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

impl<S: Store, H: Http> Console<'_, S, H> {
    /// A git token asked for by proposer `by` ([`TOKEN_PATH`]).
    pub(super) async fn git_token(
        &self,
        by: &str,
        req: &Req<'_>,
        env: &Env,
    ) -> Result<Reply, Reply> {
        let ask: TokenAsk = parse(req.body)?;
        let Some((namespace, canonical)) = artifacts_repo(&self.cfg.record) else {
            return Err(Reply::error(
                409,
                "this space's repository is not in Artifacts",
            ));
        };
        if let Some(id) = &ask.proposal {
            return self.claim_git_token(by, id, env).await;
        }
        let repo = ask.repo.name(canonical);
        match decide(&ask).map_err(|p| Reply::error(422, p.to_string()))? {
            Decision::Issue { ttl_s } => {
                let mut a = self
                    .issue_git_tokens(
                        by,
                        namespace,
                        &[RepoAsk {
                            repo: repo.clone(),
                            scope: ask.scope,
                            ttl_s,
                        }],
                        env,
                    )
                    .await?;
                let mut a = a.pop().ok_or_else(|| internal("no token was made"))?;
                if ask.repo == Which::Canonical {
                    a.work_remote = Some(remote(
                        &self.cfg.account,
                        namespace,
                        &Which::Work.name(canonical),
                    ));
                }
                Ok(Reply::json(200, json!(a)))
            }
            Decision::Propose { ttl_s } => {
                self.propose_git_token(by, namespace, &repo, ttl_s, env)
                    .await
            }
        }
    }

    /// Makes the tokens `asks` names for `by` and audits each; what the asker gets, values
    /// and all.
    pub(super) async fn issue_git_tokens(
        &self,
        by: &str,
        namespace: &str,
        asks: &[RepoAsk],
        env: &Env,
    ) -> Result<Vec<TokenAnswer>, Reply> {
        if self.mint_key.is_none() {
            return Err(Reply::error(
                503,
                "no parent key: the owner puts MINT_KEY into the Worker",
            ));
        }
        let buckets = self.buckets();
        let staged = Staged(self.state);
        let mut runner = Runner {
            account: self.cfg.account.clone(),
            http: self.http,
            objects: &buckets,
            staged: &staged,
            keys: Keys::new(None, self.mint_key.clone()),
            seed: None,
        };
        let ended = runner
            .run(RepoTokens {
                executor: self.cfg.executor(env.now_ms),
                namespace: namespace.to_owned(),
                asks: asks.to_vec(),
            })
            .await;
        let done = ended
            .result
            .map_err(|p| Reply::error(502, format!("no git token: {p}")))?;
        self.record_tokens(&done.minted).await;
        for l in &done.log {
            crate::log(l);
        }
        let made = match (done.value, done.error) {
            (Some(v), None) => v,
            (_, e) => {
                return Err(Reply::error(
                    502,
                    format!("no git token: {}", e.unwrap_or_default()),
                ));
            }
        };
        let actor = self.actor(by, env.now_ms).await;
        let mut out = Vec::new();
        for t in made {
            let token = runner.keys.take_repo_token(&t.id);
            self.audit(
                &audit_id(&format!("git-{}", t.id)),
                &token_record(&actor, &t.repo, t.scope, &t.id, &t.expires_at, env.now_ms),
            )
            .await;
            out.push(TokenAnswer {
                token,
                remote: remote(&self.cfg.account, namespace, &t.repo),
                id: Some(t.id),
                expires_at: Some(t.expires_at),
                work_remote: None,
                proposal: None,
                status: None,
            });
        }
        Ok(out)
    }

    /// A canonical write token filed as a proposal for the owner's passkey.
    async fn propose_git_token(
        &self,
        by: &str,
        namespace: &str,
        repo: &str,
        ttl_s: u64,
        env: &Env,
    ) -> Result<Reply, Reply> {
        let open = self
            .proposals()
            .await
            .map_err(internal)?
            .iter()
            .filter(|p| p.open(env.now_ms))
            .count();
        if open >= MAX_PENDING {
            return Err(Reply::error(
                429,
                format!("{MAX_PENDING} proposals already wait"),
            ));
        }
        let id = hex::encode(env.bytes::<12>("pigeon.console.proposal"));
        let ask = json!({
            "space": self.cfg.space, "proposal": id, "namespace": namespace, "repo": repo,
            "scope": "write", "ttl_s": ttl_s, "by": by,
        });
        let digest = Digest::of(&format!("{}.git_token", self.cfg.space), &ask).to_string();
        let p = Proposal {
            id: id.clone(),
            created_ms: env.now_ms,
            expires_ms: env.now_ms + PROPOSAL_TTL_MS,
            status: Status::Pending,
            by: by.to_owned(),
            inputs: no_inputs(),
            digest: digest.clone(),
            lines: vec![format!(
                "a git write token for the canonical repository {namespace}/{repo}, for \
                 {ttl_s} seconds, claimed once by its proposer within an hour of approval: \
                 to seed the repository (a mirror push moves main)"
            )],
            kinds: vec!["change".into()],
            approval_bundle: digest,
            notes: Vec::new(),
            approval: None,
            outcome: None,
            write: None,
            git_token: Some(GitToken {
                repo: repo.to_owned(),
                ttl_s,
                claimed_ms: None,
                token_id: None,
            }),
        };
        put_json(self.state, &at::proposal(&id), &p)
            .await
            .map_err(internal)?;
        self.notify(&p);
        Ok(Reply::json(
            202,
            json!(TokenAnswer {
                token: None,
                id: None,
                expires_at: None,
                remote: remote(&self.cfg.account, namespace, repo),
                work_remote: None,
                proposal: Some(id),
                status: Some(p.word(env.now_ms).to_owned()),
            }),
        ))
    }

    /// Proposer `by` claims the canonical write token their proposal `id` was approved for:
    /// once, within [`CLAIM_MS`] of the owner's approval. Until then, where it is.
    async fn claim_git_token(&self, by: &str, id: &str, env: &Env) -> Result<Reply, Reply> {
        let Some((namespace, _)) = artifacts_repo(&self.cfg.record) else {
            return Err(Reply::error(
                409,
                "this space's repository is not in Artifacts",
            ));
        };
        if id.is_empty() || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(Reply::error(404, "no such proposal"));
        }
        let key = at::proposal(id);
        let (p, _) = get_json::<S, Proposal>(self.state, &key)
            .await
            .map_err(internal)?
            .ok_or_else(|| Reply::error(404, "no such proposal"))?;
        let Some(g) = p.git_token.clone() else {
            return Err(Reply::error(404, "no such proposal"));
        };
        if p.by != by {
            return Err(Reply::error(403, "the proposal is another proposer's"));
        }
        let waiting = |p: &Proposal| {
            Reply::json(
                202,
                json!(TokenAnswer {
                    token: None,
                    id: None,
                    expires_at: None,
                    remote: remote(&self.cfg.account, namespace, &g.repo),
                    work_remote: None,
                    proposal: Some(p.id.clone()),
                    status: Some(p.word(env.now_ms).to_owned()),
                }),
            )
        };
        let approved_ms = match (&p.status, &p.approval) {
            (Status::Approved | Status::Running | Status::Applied, Some(a))
                if a.binding == self.binding(&a.person, &p).0 =>
            {
                a.at_ms
            }
            (Status::Pending, _) if p.open(env.now_ms) => return Ok(waiting(&p)),
            _ => {
                return Err(Reply::error(
                    409,
                    format!("the proposal is {}", p.word(env.now_ms)),
                ));
            }
        };
        if g.claimed_ms.is_some() {
            return Err(Reply::error(409, "the token was claimed already"));
        }
        if env.now_ms > approved_ms + CLAIM_MS {
            return Err(Reply::error(
                409,
                "the approval is more than an hour old: propose again",
            ));
        }
        // Claimed before it is made: a token is made once, even when two claims race.
        let mut claimed = false;
        update(self.state, &key, |q: &mut Proposal| {
            match q.git_token.as_mut() {
                Some(g) if g.claimed_ms.is_none() => {
                    g.claimed_ms = Some(env.now_ms);
                    claimed = true;
                    Ok(true)
                }
                _ => Ok(false),
            }
        })
        .await
        .map_err(internal)?;
        if !claimed {
            return Err(Reply::error(409, "the token was claimed already"));
        }
        let ttl_s = g.ttl_s.min(pigeon_runtime_transport::git::WRITE_TTL_MAX_S);
        let mut made = self
            .issue_git_tokens(
                by,
                namespace,
                &[RepoAsk {
                    repo: g.repo.clone(),
                    scope: Scope::Write,
                    ttl_s,
                }],
                env,
            )
            .await?;
        let mut a = made.pop().ok_or_else(|| internal("no token was made"))?;
        let token_id = a.id.clone();
        if let Err(e) = update(self.state, &key, |q: &mut Proposal| {
            if let Some(g) = q.git_token.as_mut() {
                g.token_id = token_id.clone();
            }
            Ok(true)
        })
        .await
        {
            crate::log(&format!("proposal {id}: the token's id not kept: {e}"));
        }
        a.proposal = Some(id.to_owned());
        Ok(Reply::json(200, json!(a)))
    }

    /// A git token's proposal, run: nothing to apply. Its proposer claims the token.
    pub(super) fn run_git_token(&self, p: &Proposal, now_ms: i64) -> Outcome {
        let mut o = Outcome::started(now_ms);
        o.status = RunStatus::Applied;
        o.digest = Some(p.digest.clone());
        o.lines = p.lines.clone();
        o.reason = Some("approved: its proposer claims the token once".into());
        o
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_audit_record_names_the_token_by_id_and_never_its_value() {
        let r = token_record(
            "cli",
            "home-a-work",
            Scope::Write,
            "tok_1",
            "2026-12-12T00:00:00Z",
            1,
        );
        assert_eq!(r.actor, "cli");
        assert!(r.line.contains("write") && r.line.contains("tok_1"));
        assert_eq!(audit_id("git-Tok_1"), "git-tok-1");
    }
}
