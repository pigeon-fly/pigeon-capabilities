//! The space's repositories' push events, and `main` kept in view (plan.md A4).
//!
//! Each repository's event subscription delivers its pushes (`cf.artifacts.repo.pushed`) to
//! the space's Queue, which the Worker consumes (`runtime.rs`'s `queue`): each push is one
//! audit record (the repository, ref, before, after and its commits' ids). A move of the
//! canonical repository's `main` that no landing explains ([`super::land`]: kept by the commit
//! `main` moved to) raises a notice ([`NOTICES`], listed in the status read): nothing is
//! approved or blocked by it.
//!
//! Events can be lost or late, so the tend reads `main`'s tip by the REST log at most hourly
//! ([`Console::reconcile_main`]) and treats a move it had not seen as a push would be.

use pigeon_approvals_audit::{Kind, Record};
use pigeon_cloud_cloudflare::machine::git::MainTip;
use pigeon_kit::Env;
use pigeon_runtime_transport::Http;
use pigeon_spaces_plan::artifacts::{DEFAULT_BRANCH, PUSHED_TYPE};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::Console;
use super::git::{artifacts_repo, audit_id};
use super::land::{MAIN_REF, MainSeen};
use super::proposals::Staged;
use crate::store::{Store, get_json, put_json};

/// Where the notices of `main` moved by no landing are kept, by time.
pub const NOTICES: &str = "_pigeon/console/git/notices/";
/// How many the status lists, newest first.
pub const NOTICES_SHOWN: usize = 10;
/// How often the tend reads `main`'s tip.
pub const RECONCILE_EVERY_MS: i64 = 60 * 60 * 1000;
/// Who an event's audit record names.
pub const ARTIFACTS: &str = "artifacts";

/// One push, as its event says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pushed {
    pub namespace: String,
    pub repo: String,
    pub refname: String,
    pub before: String,
    pub after: String,
    /// The commits' ids, as delivered (perhaps not all: `truncated`).
    pub commits: Vec<String>,
    pub truncated: bool,
}

/// The push `v` is, if it is one: `{type: "cf.artifacts.repo.pushed", source: {namespace,
/// repoName}, payload: {ref, before, after, commits: [{id}], commitsTruncated}}`.
pub fn pushed(v: &Value) -> Option<Pushed> {
    if v["type"].as_str()? != PUSHED_TYPE {
        return None;
    }
    let s = |x: &Value| x.as_str().map(str::to_owned);
    let p = &v["payload"];
    Some(Pushed {
        namespace: s(&v["source"]["namespace"])?,
        repo: s(&v["source"]["repoName"])?,
        refname: s(&p["ref"])?,
        before: s(&p["before"]).unwrap_or_default(),
        after: s(&p["after"]).unwrap_or_default(),
        commits: p["commits"]
            .as_array()
            .map(|cs| cs.iter().filter_map(|c| s(&c["id"])).collect())
            .unwrap_or_default(),
        truncated: p["commitsTruncated"].as_bool().unwrap_or(false),
    })
}

/// The audit record of push `p`.
pub fn push_record(p: &Pushed, now_ms: i64) -> Record {
    let more = if p.truncated { " and more" } else { "" };
    let mut r = Record::new(
        Kind::Call,
        now_ms,
        ARTIFACTS,
        format!(
            "push to {}/{} {}: {} -> {}; {} commit(s): {}{more}",
            p.namespace,
            p.repo,
            p.refname,
            p.before,
            p.after,
            p.commits.len(),
            p.commits.join(" ")
        ),
    );
    r.key = Some(p.after.clone());
    r
}

/// A move of `main` no landing explains.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Notice {
    pub at_ms: i64,
    /// `main` before, as last known (or as the event says).
    pub before: String,
    pub after: String,
    /// How it was seen: `push` or `reconcile`.
    pub via: String,
    pub line: String,
}

impl<S: Store, H: Http> Console<'_, S, H> {
    /// Takes one delivered event: what was done, for the log.
    pub async fn push_event(&self, v: &Value, env: &Env) -> String {
        let Some(p) = pushed(v) else {
            return format!("not a push event: {}", v["type"]);
        };
        let Some((namespace, canonical)) = artifacts_repo(&self.cfg.record) else {
            return "a push event, but the space's repository is not in Artifacts".into();
        };
        if p.namespace != namespace {
            return format!("a push to namespace {}, not {namespace}", p.namespace);
        }
        self.audit(
            &audit_id(&format!("push-{}-{}", p.repo, p.after)),
            &push_record(&p, env.now_ms),
        )
        .await;
        if p.repo != canonical || p.refname != MAIN_REF {
            return format!("push to {} {}", p.repo, p.refname);
        }
        self.main_moved(&p.before, &p.after, "push", env.now_ms)
            .await
    }

    /// `main` seen at `after` (from `before`), `via` a push or the reconcile: kept, and a
    /// notice raised unless a landing moved it there.
    async fn main_moved(&self, before: &str, after: &str, via: &str, now_ms: i64) -> String {
        if let Ok(Some(seen)) = self.main_seen().await
            && seen.tip == after
        {
            // Seen already (the landing kept it, or the reconcile read it before its event).
            return format!("main at {after}: seen already");
        }
        let explained = match self.landing(after).await {
            Ok(l) => l.is_some(),
            Err(e) => {
                crate::log(&format!("the landings do not read: {e}"));
                false
            }
        };
        self.keep_main(after, via, now_ms).await;
        if explained {
            return format!("main at {after}: a landing");
        }
        let n = Notice {
            at_ms: now_ms,
            before: before.to_owned(),
            after: after.to_owned(),
            via: via.to_owned(),
            line: format!("main moved {before} -> {after} by no landing (seen by {via})"),
        };
        let key = format!("{NOTICES}{now_ms:016}-{}.json", audit_id(after));
        if let Err(e) = put_json(self.state, &key, &n).await {
            crate::log(&format!("notice not kept: {e}"));
        }
        let mut r = Record::new(Kind::Call, now_ms, ARTIFACTS, n.line.clone());
        r.key = Some(after.to_owned());
        self.audit(&audit_id(&format!("main-{after}")), &r).await;
        n.line
    }

    /// The newest notices of `main` moved by no landing.
    pub(crate) async fn notices(&self) -> Result<Vec<Notice>, String> {
        let mut listed = self.state.list(NOTICES).await?;
        listed.sort_by(|a, b| b.key.cmp(&a.key));
        let mut out = Vec::new();
        for l in listed.iter().take(NOTICES_SHOWN) {
            if let Some((n, _)) = get_json::<S, Notice>(self.state, &l.key).await? {
                out.push(n);
            }
        }
        Ok(out)
    }

    /// Reads `main`'s tip by the REST log, at most every [`RECONCILE_EVERY_MS`], and takes a
    /// move not yet seen as a push would be (a lost or late event).
    pub async fn reconcile_main(&self, env: &Env) -> Vec<String> {
        let Some((namespace, canonical)) = artifacts_repo(&self.cfg.record) else {
            return Vec::new();
        };
        let seen = match self.main_seen().await {
            Ok(s) => s,
            Err(e) => return vec![format!("main's tip: {e}")],
        };
        if seen
            .as_ref()
            .is_some_and(|s| s.via == "reconcile" && env.now_ms - s.at_ms < RECONCILE_EVERY_MS)
        {
            return Vec::new();
        }
        let buckets = self.buckets();
        let staged = Staged(self.state);
        let mut runner = pigeon_runtime_transport::Runner {
            account: self.cfg.account.clone(),
            http: self.http,
            objects: &buckets,
            staged: &staged,
            keys: pigeon_runtime_transport::Keys::new(None, self.mint_key.clone()),
            seed: None,
        };
        let ended = runner
            .run(MainTip {
                executor: self.cfg.executor(env.now_ms),
                namespace: namespace.to_owned(),
                repo: canonical.to_owned(),
                branch: DEFAULT_BRANCH.into(),
            })
            .await;
        let done = match ended.result {
            Ok(d) => d,
            Err(p) => return vec![format!("main's tip: {p}")],
        };
        self.record_tokens(&done.minted).await;
        if let Some(e) = done.error {
            return vec![format!("main's tip: {e}")];
        }
        let Some(Some(tip)) = done.value else {
            return vec!["main's tip: the canonical repository has no main yet".into()];
        };
        match seen {
            Some(MainSeen { tip: known, .. }) if known != tip => {
                vec![self.main_moved(&known, &tip, "reconcile", env.now_ms).await]
            }
            _ => {
                self.keep_main(&tip, "reconcile", env.now_ms).await;
                vec![format!("main at {tip}")]
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_push_event_reads_to_its_ref_and_commits() {
        let v = json!({
            "type": "cf.artifacts.repo.pushed",
            "source": {"type": "artifacts.repo", "namespace": "home-a", "repoName": "home-a"},
            "payload": {
                "ref": "refs/heads/main", "before": "a", "after": "b",
                "commits": [{"id": "b", "message": "B"}], "totalCommitsCount": 1,
                "commitsTruncated": false,
            },
            "metadata": {"accountId": "x", "eventSchemaVersion": 1},
        });
        let p = pushed(&v).unwrap();
        assert_eq!(
            (p.repo.as_str(), p.refname.as_str()),
            ("home-a", "refs/heads/main")
        );
        assert_eq!(p.commits, ["b"]);
        let r = push_record(&p, 1);
        assert!(
            r.line.contains("a -> b") && r.line.contains("1 commit(s): b"),
            "{}",
            r.line
        );
        assert!(pushed(&json!({"type": "cf.other"})).is_none());
    }
}
