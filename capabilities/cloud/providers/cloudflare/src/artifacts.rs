//! Artifacts (git repositories) and Queues, as a space whose repository is in Artifacts uses
//! them (plan.md A1): the namespace and repositories, a repository's git tokens and `main`'s
//! tip, the Queue its pushes go to, the Queue's consumer and the event subscriptions.
//!
//! From Cloudflare's documentation (December 2026): the REST API under
//! `/accounts/{id}/artifacts/namespaces` (developers.cloudflare.com/artifacts/api/rest-api/),
//! permission groups `Artifacts Read` and `Artifacts Edit`; Queues under `/accounts/{id}/queues`
//! with consumers under `/queues/{queue_id}/consumers`, and event subscriptions under
//! `/accounts/{id}/event_subscriptions/subscriptions` (`Queues Read`, `Queues Write`;
//! developers.cloudflare.com/api/resources/queues/subscriptions/). The subscription's source for
//! one repository's events is not in the API reference's list of sources yet: its shape is
//! [`push_subscription_body`]'s, read from the Artifacts guide's words (a source of type
//! `artifacts.repo` "with a `namespace` and `repo_name`"), and checked against the account by
//! the first apply.
//!
//! A repository's git token is a secret: [`Account::create_repo_token`] answers its value in a
//! [`Token`], never printed, and [`scrub_tokens`] takes the token a create or fork answers with
//! out of an answer before anything keeps it.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::account::Account;
use crate::answer::{Call, List, done, envelope, optional, required, result};
use crate::http::{Body, Method, Request, Token, seg};

/// A namespace, as read.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct NamespaceInfo {
    #[serde(default, alias = "namespace")]
    pub name: String,
}

/// A repository, as read.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct RepoInfo {
    pub name: String,
    #[serde(default)]
    pub default_branch: String,
    #[serde(default)]
    pub remote: Option<String>,
}

/// A repository's git token just made: its value held in a [`Token`], never printed.
#[derive(Debug)]
pub struct RepoToken {
    pub id: String,
    pub scope: String,
    pub expires_at: String,
    pub value: Token,
}

#[derive(Deserialize)]
struct RepoTokenRaw {
    #[serde(default)]
    id: String,
    #[serde(default)]
    plaintext: String,
    #[serde(default)]
    scope: String,
    #[serde(default)]
    expires_at: String,
}

/// One commit of a repository's log, as read.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct LogCommit {
    pub hash: String,
    #[serde(default)]
    pub parents: Vec<String>,
}

/// A Queue, as read.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct QueueInfo {
    pub queue_id: String,
    pub queue_name: String,
}

/// A Queue's consumer, as read.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct ConsumerInfo {
    #[serde(default, alias = "script")]
    pub script_name: Option<String>,
    #[serde(default, rename = "type")]
    pub kind: String,
}

/// An event subscription, as read.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct SubscriptionInfo {
    pub id: String,
    #[serde(default)]
    pub source: Value,
    #[serde(default)]
    pub destination: Value,
    #[serde(default)]
    pub events: Vec<String>,
}

impl SubscriptionInfo {
    /// Its source's namespace and repository, when it is one repository's (`artifacts.repo`),
    /// its repository read under either spelling.
    pub fn repo_source(&self) -> Option<(String, String)> {
        if self.source["type"].as_str() != Some(REPO_SOURCE) {
            return None;
        }
        let ns = self.source["namespace"].as_str()?;
        let repo = self.source["repo_name"]
            .as_str()
            .or_else(|| self.source["repoName"].as_str())?;
        Some((ns.to_owned(), repo.to_owned()))
    }

    /// The queue it delivers to.
    pub fn queue_id(&self) -> Option<&str> {
        self.destination["queue_id"].as_str()
    }
}

/// The event-subscription source of one repository's events.
pub const REPO_SOURCE: &str = "artifacts.repo";

/// What a git token may do.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    Read,
    Write,
}

impl Scope {
    pub fn as_str(self) -> &'static str {
        match self {
            Scope::Read => "read",
            Scope::Write => "write",
        }
    }
}

/// The shortest and longest a git token lives, in seconds.
pub const REPO_TOKEN_TTL_MIN_S: u64 = 60;
pub const REPO_TOKEN_TTL_MAX_S: u64 = 31_536_000;

/// The body that subscribes `queue_id` to the pushes of `namespace`/`repo`. Its source's shape
/// is not yet in the API reference (see the module's note): `{type: "artifacts.repo",
/// namespace, repo_name}`, as the Artifacts guide names its fields.
pub fn push_subscription_body(name: &str, queue_id: &str, namespace: &str, repo: &str) -> Value {
    json!({
        "name": name,
        "enabled": true,
        "source": {"type": REPO_SOURCE, "namespace": namespace, "repo_name": repo},
        "events": [pigeon_spaces_plan::artifacts::PUSHED],
        "destination": {"type": "queues.queue", "queue_id": queue_id},
    })
}

/// The git remote of `namespace`/`repo` in `account`.
pub fn remote(account: &str, namespace: &str, repo: &str) -> String {
    format!("https://{account}.artifacts.cloudflare.net/git/{namespace}/{repo}.git")
}

/// Takes the git token a repository's create, fork or import answers with out of `body` (the
/// envelope's `result.token`, and a token's `result.plaintext`), so the answer can be kept.
pub fn scrub_tokens(body: &mut Value) {
    if let Some(r) = body.get_mut("result").and_then(Value::as_object_mut) {
        for k in ["token", "plaintext"] {
            if r.contains_key(k) {
                r.insert(k.into(), Value::String("(not kept)".into()));
            }
        }
    }
}

impl Account {
    fn ns_path(&self, rest: &str) -> String {
        format!("/accounts/{}/artifacts/namespaces{rest}", seg(&self.id))
    }

    fn acct_path(&self, rest: &str) -> String {
        format!("/accounts/{}{rest}", seg(&self.id))
    }

    // Artifacts.

    /// The namespace `name`; none when it is not there.
    pub fn namespace(&self, name: &str) -> Call<Option<NamespaceInfo>> {
        optional(Request::new(
            Method::Get,
            self.ns_path(&format!("/{}", seg(name))),
            Body::None,
        ))
    }

    pub fn create_namespace(&self, name: &str) -> Call<()> {
        done(Request::new(
            Method::Post,
            self.ns_path(""),
            Body::Json(json!({"namespace": name})),
        ))
    }

    /// The repository `name` in `namespace`; none when it is not there.
    pub fn repo(&self, namespace: &str, name: &str) -> Call<Option<RepoInfo>> {
        optional(Request::new(
            Method::Get,
            self.ns_path(&format!("/{}/repos/{}", seg(namespace), seg(name))),
            Body::None,
        ))
    }

    /// Makes an empty repository. Its answer carries a git token: [`scrub_tokens`].
    pub fn create_repo(&self, namespace: &str, name: &str, default_branch: &str) -> Call<()> {
        done(Request::new(
            Method::Post,
            self.ns_path(&format!("/{}/repos", seg(namespace))),
            Body::Json(json!({"name": name, "default_branch": default_branch})),
        ))
    }

    /// Forks `from` as `name`, every branch. Its answer carries a git token: [`scrub_tokens`].
    pub fn fork_repo(&self, namespace: &str, from: &str, name: &str) -> Call<()> {
        done(Request::new(
            Method::Post,
            self.ns_path(&format!("/{}/repos/{}/fork", seg(namespace), seg(from))),
            Body::Json(json!({"name": name, "default_branch_only": false})),
        ))
    }

    /// Makes a git token for `repo`, living `ttl_s` seconds.
    pub fn create_repo_token(
        &self,
        namespace: &str,
        repo: &str,
        scope: Scope,
        ttl_s: u64,
    ) -> Call<RepoToken> {
        let request = Request::new(
            Method::Post,
            self.ns_path(&format!("/{}/tokens", seg(namespace))),
            Body::Json(json!({"repo": repo, "scope": scope.as_str(), "ttl": ttl_s})),
        );
        let what = request.what();
        Call::new(request, move |r| {
            let v = envelope(&what, r)?
                .0
                .ok_or_else(|| crate::answer(format!("{what}: no result")))?;
            let t: RepoTokenRaw = result(&what, v)?;
            if t.id.is_empty() || t.plaintext.is_empty() {
                return Err(crate::answer(format!("{what}: the answer has no token")));
            }
            Ok(RepoToken {
                id: t.id,
                scope: t.scope,
                expires_at: t.expires_at,
                value: Token::new(t.plaintext),
            })
        })
    }

    /// Revokes a git token. One already gone counts as revoked.
    pub fn revoke_repo_token(&self, namespace: &str, id: &str) -> Call<()> {
        crate::answer::done_or_gone(Request::new(
            Method::Delete,
            self.ns_path(&format!("/{}/tokens/{}", seg(namespace), seg(id))),
            Body::None,
        ))
    }

    /// The newest commit at `rf` (`main`): none when the repository has no such ref.
    pub fn tip(&self, namespace: &str, repo: &str, rf: &str) -> Call<Option<String>> {
        let request = Request::new(
            Method::Get,
            self.ns_path(&format!(
                "/{}/repos/{}/log?ref={}&limit=1",
                seg(namespace),
                seg(repo),
                seg(rf)
            )),
            Body::None,
        );
        let what = request.what();
        Call::new(request, move |r| {
            if r.status == 404 {
                return Ok(None);
            }
            let commits: Vec<LogCommit> = match envelope(&what, r)?.0 {
                None | Some(Value::Null) => Vec::new(),
                Some(v) => result(&what, v)?,
            };
            Ok(commits.into_iter().next().map(|c| c.hash))
        })
    }

    // Queues.

    /// The Queue named `name`, if it is there.
    pub fn queues_named(&self, name: &str) -> List<QueueInfo> {
        List::pages(self.acct_path(&format!("/queues?name={}", seg(name))), 100).at_most(5)
    }

    pub fn create_queue(&self, name: &str) -> Call<QueueInfo> {
        required(Request::new(
            Method::Post,
            self.acct_path("/queues"),
            Body::Json(json!({"queue_name": name})),
        ))
    }

    pub fn consumers(&self, queue_id: &str) -> Call<Vec<ConsumerInfo>> {
        required(Request::new(
            Method::Get,
            self.acct_path(&format!("/queues/{}/consumers", seg(queue_id))),
            Body::None,
        ))
    }

    /// Makes Worker `script` the Queue's consumer: batches of up to ten, each retried three
    /// times.
    pub fn add_consumer(&self, queue_id: &str, script: &str) -> Call<()> {
        done(Request::new(
            Method::Post,
            self.acct_path(&format!("/queues/{}/consumers", seg(queue_id))),
            Body::Json(json!({
                "type": "worker",
                "script_name": script,
                "settings": {"batch_size": 10, "max_retries": 3},
            })),
        ))
    }

    /// The event subscriptions that deliver to `queue_id`.
    pub fn subscriptions(&self, queue_id: &str) -> List<SubscriptionInfo> {
        List::pages(
            self.acct_path(&format!(
                "/event_subscriptions/subscriptions?queue_id={}",
                seg(queue_id)
            )),
            50,
        )
        .at_most(10)
    }

    /// Subscribes `queue_id` to the pushes of `namespace`/`repo` ([`push_subscription_body`]).
    pub fn subscribe_pushes(&self, queue_id: &str, namespace: &str, repo: &str) -> Call<()> {
        done(Request::new(
            Method::Post,
            self.acct_path("/event_subscriptions/subscriptions"),
            Body::Json(push_subscription_body(
                &format!("{namespace}-{repo}-pushed"),
                queue_id,
                namespace,
                repo,
            )),
        ))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::Response;

    const ACCOUNT: &str = "00000000000000000000000000000001";

    fn ok(result: Value) -> Response {
        Response::new(
            200,
            serde_json::to_vec(&json!({"success": true, "errors": [], "result": result})).unwrap(),
        )
    }

    #[test]
    fn a_git_token_reads_and_never_prints() {
        let api = Account::new(ACCOUNT);
        let c = api.create_repo_token("home-a", "home-a-work", Scope::Write, 3600);
        assert_eq!(
            c.request.what(),
            "POST /accounts/<account>/artifacts/namespaces/home-a/tokens"
        );
        let Body::Json(b) = &c.request.body else {
            panic!("json")
        };
        assert_eq!(
            b,
            &json!({"repo": "home-a-work", "scope": "write", "ttl": 3600})
        );
        let t = (c.read)(&ok(json!({
            "id": "t1", "plaintext": "art_v2_x_secret?expires=1", "scope": "write",
            "expires_at": "2026-12-12T18:00:00Z"
        })))
        .unwrap();
        assert_eq!(t.id, "t1");
        assert_eq!(t.value.expose(), "art_v2_x_secret?expires=1");
        assert!(!format!("{t:?}").contains("secret"));
        assert!((c.read)(&ok(json!({"id": "t1"}))).is_err());
    }

    #[test]
    fn the_tip_is_the_logs_first_commit_and_none_when_there_is_no_main() {
        let api = Account::new(ACCOUNT);
        let c = api.tip("home-a", "home-a", "main");
        assert_eq!(
            c.request.what(),
            "GET /accounts/<account>/artifacts/namespaces/home-a/repos/home-a/log?ref=main&limit=1"
        );
        let a = "a".repeat(40);
        assert_eq!(
            (c.read)(&ok(json!([{"hash": a, "parents": []}]))).unwrap(),
            Some(a)
        );
        assert_eq!((c.read)(&ok(json!([]))).unwrap(), None);
        assert_eq!((c.read)(&Response::new(404, b"{}".to_vec())).unwrap(), None);
    }

    #[test]
    fn a_subscription_reads_its_repository_and_queue() {
        let body = push_subscription_body("n", "q1", "home-a", "home-a-work");
        let s: SubscriptionInfo =
            serde_json::from_value(json!({"id": "s1", "source": body["source"], "destination": body["destination"], "events": body["events"]}))
                .unwrap();
        assert_eq!(
            s.repo_source(),
            Some(("home-a".into(), "home-a-work".into()))
        );
        assert_eq!(s.queue_id(), Some("q1"));
        assert_eq!(s.events, ["pushed"]);
        let other: SubscriptionInfo =
            serde_json::from_value(json!({"id": "s2", "source": {"type": "r2"}})).unwrap();
        assert_eq!(other.repo_source(), None);
    }

    #[test]
    fn a_create_answers_token_is_scrubbed() {
        let mut v = json!({"success": true, "result": {"name": "r", "token": "art_v2_x_s"}});
        scrub_tokens(&mut v);
        assert_eq!(v["result"]["token"], "(not kept)");
        assert_eq!(v["result"]["name"], "r");
    }
}
