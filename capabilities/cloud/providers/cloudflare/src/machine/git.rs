//! The executor's git jobs for a space whose repository is in Artifacts (plan.md A2, A4, A5):
//! repositories' git tokens ([`RepoTokens`]) and `main`'s tip as the REST log reads it
//! ([`MainTip`]). Each mints an account token for exactly that (`Artifacts Edit` for tokens,
//! `Artifacts Read` for the log; 5 minutes), records it, uses it and revokes it.
//!
//! A git token's value is never in an effect, an outcome or what a job ends with: the runtime
//! keeps it by id ([`Effect::RepoToken`]) and hands it to whoever asked, once.

use pigeon_cloud_tokens::{Needs, READ_TTL_MS, TokenUse, group};
use pigeon_kit::{Digest, Problems};
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::executor::Executor;
use super::{Effect, Halt, Job, Key, Outcome, Script, stop};
use crate::Account;
use crate::artifacts::{REPO_TOKEN_TTL_MAX_S, REPO_TOKEN_TTL_MIN_S, Scope};

/// One git token asked for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepoAsk {
    pub repo: String,
    pub scope: Scope,
    pub ttl_s: u64,
}

/// A git token made: its id, never its value (the runtime holds it by this id).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IssuedToken {
    pub id: String,
    pub repo: String,
    pub scope: Scope,
    pub expires_at: String,
}

/// What a git job ends with: what it made or read, the account tokens it minted, its lines,
/// and why it stopped, if it did.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GitDone<T> {
    pub value: Option<T>,
    pub minted: Vec<TokenUse>,
    pub log: Vec<String>,
    #[serde(default)]
    pub error: Option<String>,
}

fn refused(message: impl Into<String>) -> Problems {
    Problems::one(pigeon_kit::Problem::error(super::codes::JOB, message))
}

/// Mints an account token with `groups` for `what`, runs `body` with it, and revokes it.
fn with_token<T>(
    e: &Executor,
    cx: &mut Script<'_>,
    groups_wanted: &[&str],
    what: &str,
    done: &mut GitDone<T>,
    body: impl FnOnce(&mut Script<'_>, &Key) -> Result<T, Halt>,
) -> Result<(), Halt> {
    let groups = match e.groups(cx) {
        Ok(g) => g,
        Err(Halt::Stop(p)) => {
            done.error = Some(p.to_string());
            return Ok(());
        }
        Err(ask) => return Err(ask),
    };
    let digest = Digest::of(
        &format!("{}.git", e.space),
        &json!({"what": what, "at": e.now_ms}),
    );
    let needs = Needs::new(e.account.clone()).with_account(groups_wanted);
    let key = match e.mint(
        cx,
        &groups,
        &needs,
        &digest,
        READ_TTL_MS,
        what,
        None,
        &mut done.minted,
    ) {
        Ok(k) => k,
        Err(Halt::Stop(p)) => {
            done.error = Some(p.to_string());
            return Ok(());
        }
        Err(ask) => return Err(ask),
    };
    let r = body(cx, &key);
    // An effect still to be answered halts the job here: the revoke comes after it.
    if let Err(Halt::Ask(a)) = r {
        return Err(Halt::Ask(a));
    }
    e.revoke_last(cx, &mut done.minted, &mut done.log)?;
    match r {
        Ok(v) => done.value = Some(v),
        Err(Halt::Stop(p)) => done.error = Some(p.to_string()),
        Err(ask) => return Err(ask),
    }
    Ok(())
}

/// Makes git tokens for repositories of `namespace`, on an account token minted for that.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RepoTokens {
    pub executor: Executor,
    pub namespace: String,
    pub asks: Vec<RepoAsk>,
}

impl Job for RepoTokens {
    type Done = GitDone<Vec<IssuedToken>>;
    const NAME: &'static str = "cloud.cloudflare.repo_tokens";

    fn run(&self, cx: &mut Script<'_>) -> Result<Self::Done, Halt> {
        let mut done = GitDone::default();
        if self.asks.is_empty() {
            done.error = Some("no token was asked for".into());
            return Ok(done);
        }
        for a in &self.asks {
            if !(REPO_TOKEN_TTL_MIN_S..=REPO_TOKEN_TTL_MAX_S).contains(&a.ttl_s) {
                done.error = Some(
                    refused(format!(
                        "a git token lives {REPO_TOKEN_TTL_MIN_S} to {REPO_TOKEN_TTL_MAX_S} \
                         seconds, not {}",
                        a.ttl_s
                    ))
                    .to_string(),
                );
                return Ok(done);
            }
        }
        let e = &self.executor;
        with_token(
            e,
            cx,
            &[group::ARTIFACTS_EDIT],
            "git-token",
            &mut done,
            |cx, key| {
                let mut out = Vec::new();
                for a in &self.asks {
                    match cx.ask(Effect::RepoToken {
                        namespace: self.namespace.clone(),
                        repo: a.repo.clone(),
                        scope: a.scope,
                        ttl_s: a.ttl_s,
                        key: key.clone(),
                    })? {
                        Outcome::RepoToken { id, expires_at, .. } => {
                            cx.say(format!(
                                "a {} token for {}/{} until {expires_at}: {id}",
                                a.scope.as_str(),
                                self.namespace,
                                a.repo
                            ));
                            out.push(IssuedToken {
                                id,
                                repo: a.repo.clone(),
                                scope: a.scope,
                                expires_at,
                            });
                        }
                        Outcome::Failed { message } => {
                            return Err(stop(format!(
                                "a git token for {}/{}: {message}",
                                self.namespace, a.repo
                            )));
                        }
                        other => {
                            return Err(stop(format!("a git token was answered {other:?}")));
                        }
                    }
                }
                Ok(out)
            },
        )?;
        done.log.extend(cx.lines.iter().cloned());
        Ok(done)
    }
}

/// Reads the tip of `main` (or another ref) of an Artifacts repository by its REST log.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MainTip {
    pub executor: Executor,
    pub namespace: String,
    pub repo: String,
    #[serde(default = "main")]
    pub branch: String,
}

fn main() -> String {
    pigeon_spaces_plan::artifacts::DEFAULT_BRANCH.into()
}

impl Job for MainTip {
    /// The tip: none when the repository has no such branch yet.
    type Done = GitDone<Option<String>>;
    const NAME: &'static str = "cloud.cloudflare.main_tip";

    fn run(&self, cx: &mut Script<'_>) -> Result<Self::Done, Halt> {
        let mut done = GitDone::default();
        let e = &self.executor;
        let api = Account::new(&e.account);
        with_token(
            e,
            cx,
            &[group::ARTIFACTS_READ],
            "git-read",
            &mut done,
            |cx, key| cx.call(api.tip(&self.namespace, &self.repo, &self.branch), key),
        )?;
        Ok(done)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use serde_json::{Value, json};

    use super::*;
    use crate::machine::drive;

    const ACCOUNT: &str = "00000000000000000000000000000001";

    fn executor() -> Executor {
        Executor {
            account: ACCOUNT.into(),
            space: "home-a".into(),
            worker: Some("home-a".into()),
            forward_to: None,
            now_ms: 1_796_378_400_000,
            offer: pigeon_spaces_host::offer(vec![]),
            bound: None,
        }
    }

    fn ok(result: Value) -> Outcome {
        Outcome::Answer {
            status: 200,
            body: json!({"success": true, "errors": [], "result": result}),
        }
    }

    /// The account: its permission groups, no tokens, the log of `home-a`; mints in turn.
    fn world(seen: &mut Vec<Value>) -> impl FnMut(&Effect) -> Outcome + '_ {
        move |e| {
            seen.push(e.describe());
            match e {
                Effect::Send { request, .. } => {
                    let path = request.path.replace(&format!("/accounts/{ACCOUNT}"), "");
                    match (request.method.as_str(), path.as_str()) {
                        ("GET", "/tokens/permission_groups") => ok(json!([
                            {"id": format!("{:032x}", 1), "name": group::ARTIFACTS_READ, "scopes": ["com.cloudflare.api.account"]},
                            {"id": format!("{:032x}", 2), "name": group::ARTIFACTS_EDIT, "scopes": ["com.cloudflare.api.account"]},
                        ])),
                        ("GET", p) if p.starts_with("/tokens?") => ok(json!([])),
                        ("DELETE", "/tokens/tok-git") => ok(json!({"id": "tok-git"})),
                        (
                            "GET",
                            "/artifacts/namespaces/home-a/repos/home-a/log?ref=main&limit=1",
                        ) => ok(json!([{"hash": "b".repeat(40), "parents": ["a".repeat(40)]}])),
                        _ => Outcome::Answer {
                            status: 404,
                            body: json!({"success": false, "errors": [], "result": null}),
                        },
                    }
                }
                Effect::Mint { .. } => Outcome::Minted {
                    id: "tok-git".into(),
                    name: "pigeon:home-a:git".into(),
                    expires_on: None,
                },
                Effect::RepoToken { repo, scope, .. } => Outcome::RepoToken {
                    id: format!("rt-{repo}"),
                    scope: scope.as_str().into(),
                    expires_at: "2026-12-12T18:00:00Z".into(),
                },
                _ => Outcome::Failed {
                    message: "not here".into(),
                },
            }
        }
    }

    #[test]
    fn git_tokens_are_made_on_a_minted_token_that_is_revoked() {
        let mut seen = Vec::new();
        let job = RepoTokens {
            executor: executor(),
            namespace: "home-a".into(),
            asks: vec![
                RepoAsk {
                    repo: "home-a-work".into(),
                    scope: Scope::Read,
                    ttl_s: 120,
                },
                RepoAsk {
                    repo: "home-a".into(),
                    scope: Scope::Write,
                    ttl_s: 120,
                },
            ],
        };
        let done = drive(job, &mut world(&mut seen)).result.unwrap();
        assert_eq!(done.error, None);
        let tokens = done.value.unwrap();
        assert_eq!(
            tokens.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
            ["rt-home-a-work", "rt-home-a"]
        );
        assert_eq!(done.minted.len(), 1);
        assert!(done.minted[0].revoked);
        let kinds: Vec<&str> = seen.iter().filter_map(|e| e["effect"].as_str()).collect();
        assert_eq!(
            kinds,
            ["send", "send", "mint", "repo_token", "repo_token", "send"]
        );
    }

    #[test]
    fn a_ttl_out_of_bounds_is_refused_before_anything_is_minted() {
        let mut seen = Vec::new();
        let job = RepoTokens {
            executor: executor(),
            namespace: "home-a".into(),
            asks: vec![RepoAsk {
                repo: "home-a".into(),
                scope: Scope::Read,
                ttl_s: 30,
            }],
        };
        let done = drive(job, &mut world(&mut seen)).result.unwrap();
        assert!(done.error.unwrap().contains("60"));
        assert!(seen.is_empty());
    }

    #[test]
    fn mains_tip_is_read_by_the_log() {
        let mut seen = Vec::new();
        let job = MainTip {
            executor: executor(),
            namespace: "home-a".into(),
            repo: "home-a".into(),
            branch: "main".into(),
        };
        let done = drive(job, &mut world(&mut seen)).result.unwrap();
        assert_eq!(done.value, Some(Some("b".repeat(40))));
        assert!(done.minted[0].revoked);
    }

    /// The read of a space's Artifacts as a job of its own.
    #[derive(Serialize, Deserialize)]
    struct ReadArtifacts(pigeon_spaces::Record);

    impl Job for ReadArtifacts {
        type Done = Option<pigeon_spaces_plan::artifacts::SeenArtifacts>;
        const NAME: &'static str = "test.read_artifacts";

        fn run(&self, cx: &mut Script<'_>) -> Result<Self::Done, Halt> {
            crate::machine::read::read_artifacts(
                cx,
                &Account::new(ACCOUNT),
                &self.0,
                Some("home-a"),
                &Key::Run,
            )
        }
    }

    #[test]
    fn the_read_finds_the_namespace_repositories_queue_and_subscriptions() {
        let mut record =
            pigeon_spaces::Record::new("home-a", "Home A", pigeon_spaces::Account::Home);
        assert_eq!(
            drive(ReadArtifacts(record.clone()), &mut |_| Outcome::Done)
                .result
                .unwrap(),
            None
        );
        record.repo = Some(pigeon_spaces::Repo::Artifacts {
            namespace: "home-a".into(),
            repo: "home-a".into(),
        });
        let sub = crate::artifacts::push_subscription_body("n", "q1", "home-a", "home-a");
        let mut asked = Vec::new();
        let got = drive(ReadArtifacts(record), &mut |e| {
            let Effect::Send { request, .. } = e else {
                return Outcome::Failed {
                    message: "not here".into(),
                };
            };
            let path = request.path.replace(&format!("/accounts/{ACCOUNT}"), "");
            asked.push(path.clone());
            match path.as_str() {
                "/artifacts/namespaces/home-a" => ok(json!({"name": "home-a"})),
                "/artifacts/namespaces/home-a/repos/home-a" => {
                    ok(json!({"name": "home-a", "default_branch": "main"}))
                }
                "/queues?name=home-a-artifacts-events&page=1&per_page=100" => ok(json!([
                    {"queue_id": "q1", "queue_name": "home-a-artifacts-events"}
                ])),
                "/queues/q1/consumers" => ok(json!([{"script_name": "home-a", "type": "worker"}])),
                "/event_subscriptions/subscriptions?queue_id=q1&page=1&per_page=50" => ok(json!([
                    {"id": "s1", "source": sub["source"], "destination": sub["destination"], "events": ["pushed"]}
                ])),
                _ => Outcome::Answer {
                    status: 404,
                    body: json!({"success": false, "errors": [], "result": null}),
                },
            }
        })
        .result
        .unwrap()
        .unwrap();
        assert!(got.namespace);
        assert_eq!(got.repos, ["home-a"]);
        let q = got.queue.as_ref().unwrap();
        assert_eq!(
            (q.id.as_str(), q.consumers.clone()),
            ("q1", vec!["home-a".to_owned()])
        );
        assert!(got.subscribed("home-a", "home-a"));
        assert!(!got.subscribed("home-a", "home-a-work"));
        assert_eq!(asked.len(), 6);
    }
}
