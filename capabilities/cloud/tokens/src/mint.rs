//! The account's permission groups ([`PermissionGroups`]) and the body that mints a token for
//! [`Needs`] ([`mint_body`]): `POST /accounts/{id}/tokens`.

use std::collections::{BTreeMap, BTreeSet};

use pigeon_kit::env::format_time;
use pigeon_kit::{Digest, Env, Problem, Problems};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::codes;
use crate::name::name;
use crate::needs::{Needs, Scope};

/// The longest a minted token lives: 30 minutes. An executor applies a plan in minutes.
pub const TTL_MAX_MS: i64 = 30 * 60_000;

/// The shortest: one minute.
pub const TTL_MIN_MS: i64 = 60_000;

/// One permission group, as the API lists it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Group {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub scopes: Vec<String>,
}

/// The account's permission groups: `GET /accounts/{id}/tokens/permission_groups`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PermissionGroups(pub Vec<Group>);

impl PermissionGroups {
    /// From the API's answer: its envelope (`{"result": [...]}`) or the bare list.
    pub fn parse(value: &Value) -> Result<Self, Problems> {
        let list = value.get("result").unwrap_or(value);
        serde_json::from_value(list.clone())
            .map(PermissionGroups)
            .map_err(|e| {
                Problems::one(Problem::error(
                    codes::INVALID,
                    format!("the permission groups do not parse: {e}"),
                ))
            })
    }

    /// The group named `name` at `scope`. Names repeat across scopes, so both must match. A
    /// name the API may spell otherwise ([`ALIASES`]) is found under its other spelling too.
    pub fn find(&self, name: &str, scope: Scope) -> Option<&Group> {
        self.find_at(name, scope.key()).or_else(|| {
            ALIASES
                .iter()
                .filter(|(n, _)| *n == name)
                .flat_map(|(_, also)| also.iter())
                .find_map(|a| self.find_at(a, scope.key()))
        })
    }

    /// The group named `name` at the scope key `scope` (such as a bucket's,
    /// [`crate::bucket::BUCKET_SCOPE`]).
    pub fn find_at(&self, name: &str, scope: &str) -> Option<&Group> {
        self.0
            .iter()
            .find(|g| g.name == name && g.scopes.iter().any(|s| s == scope))
    }

    /// Names that share `name`'s first word, for a refusal.
    fn similar(&self, name: &str) -> String {
        let first = name
            .split_whitespace()
            .next()
            .unwrap_or(name)
            .to_lowercase();
        let names: BTreeSet<&str> = self
            .0
            .iter()
            .filter(|g| g.name.to_lowercase().contains(&first))
            .map(|g| g.name.as_str())
            .collect();
        if names.is_empty() {
            "none".into()
        } else {
            names.into_iter().collect::<Vec<_>>().join(", ")
        }
    }

    /// The ids of `names` at `scope`, refusing each name it cannot find: a token never gets a
    /// group other than the one named.
    fn ids(&self, names: &BTreeSet<String>, scope: Scope, out: &mut Problems) -> Vec<Value> {
        let mut ids = Vec::new();
        for name in names {
            match self.find(name, scope) {
                Some(g) => ids.push(json!({ "id": g.id })),
                None => out.push(
                    Problem::error(
                        codes::GROUP,
                        format!(
                            "no `{name}` permission group at {}; similar: {}",
                            scope.key(),
                            self.similar(name)
                        ),
                    )
                    .with("group", name.as_str())
                    .with("scope", scope.key()),
                ),
            }
        }
        ids
    }
}

/// Permission groups the API may name otherwise than this crate does: the dashboard and the
/// permissions reference call Queues' write group `Queues Edit` (plan.md A3, unconfirmed live).
pub const ALIASES: &[(&str, &[&str])] = &[
    (crate::needs::group::QUEUES_WRITE, &["Queues Edit"]),
    // The account names it so (December 2026), though the Artifacts docs say Edit.
    (crate::needs::group::ARTIFACTS_EDIT, &["Artifacts Write"]),
    // The account names it `Workers Containers Write` (December 2026); the permissions reference
    // gives these two.
    (
        crate::needs::group::CONTAINERS_WRITE,
        &["Containers Write", "Containers Edit"],
    ),
];

/// Whole seconds: the API's times are to the second.
fn seconds(ms: i64) -> i64 {
    ms - ms.rem_euclid(1000)
}

/// The body of `POST /accounts/{account}/tokens` for `needs`: one policy at account scope,
/// one per set of zones needing the same groups, valid from `env`'s now for `ttl_ms`, and
/// named [`name`]`(space, digest, now)`. Refused: nothing needed, a group the account does not
/// list, a bad id or space, a TTL under [`TTL_MIN_MS`] or over [`TTL_MAX_MS`].
pub fn mint_body(
    needs: &Needs,
    groups: &PermissionGroups,
    space: &str,
    digest: &Digest,
    ttl_ms: i64,
    env: &Env,
) -> Result<Value, Problems> {
    let mut out = needs.check();
    if !(TTL_MIN_MS..=TTL_MAX_MS).contains(&ttl_ms) {
        out.push(
            Problem::error(
                codes::TTL,
                format!(
                    "a minted token lives from {} to {} minutes, not {ttl_ms} ms",
                    TTL_MIN_MS / 60_000,
                    TTL_MAX_MS / 60_000
                ),
            )
            .with("ttl_ms", ttl_ms),
        );
    }
    if needs.is_empty() {
        out.push(Problem::error(
            codes::EMPTY,
            "nothing to mint: the steps change nothing in the account",
        ));
    }
    let now = seconds(env.now_ms);
    let token_name = match name(space, digest, now) {
        Ok(n) => n,
        Err(p) => {
            out.extend(p);
            String::new()
        }
    };
    let mut policies = Vec::new();
    if !needs.account_groups.is_empty() {
        let ids = groups.ids(&needs.account_groups, Scope::Account, &mut out);
        let key = format!("{}.{}", Scope::Account.key(), needs.account);
        policies.push(policy(ids, json!({ key: "*" })));
    }
    // Zones needing the same groups share a policy.
    let mut by_groups: BTreeMap<&BTreeSet<String>, Vec<&str>> = BTreeMap::new();
    for (id, g) in needs.zones.iter().filter(|(_, g)| !g.is_empty()) {
        by_groups.entry(g).or_default().push(id);
    }
    for (names, zones) in by_groups {
        let ids = groups.ids(names, Scope::Zone, &mut out);
        let mut resources = Map::new();
        for z in zones {
            resources.insert(format!("{}.{z}", Scope::Zone.key()), json!("*"));
        }
        policies.push(policy(ids, Value::Object(resources)));
    }
    if out.has_errors() {
        return Err(out);
    }
    Ok(json!({
        "name": token_name,
        "policies": policies,
        "not_before": format_time(now),
        "expires_on": format_time(seconds(now.saturating_add(ttl_ms))),
    }))
}

fn policy(ids: Vec<Value>, resources: Value) -> Value {
    json!({ "effect": "allow", "permission_groups": ids, "resources": resources })
}

#[cfg(test)]
mod alias_tests {
    use super::*;

    #[test]
    fn queues_write_is_found_as_queues_edit() {
        let groups = PermissionGroups::parse(&json!([
            {"id": "q1", "name": "Queues Edit", "scopes": ["com.cloudflare.api.account"]}
        ]))
        .unwrap();
        let g = groups.find(crate::needs::group::QUEUES_WRITE, Scope::Account);
        assert_eq!(g.map(|g| g.id.as_str()), Some("q1"));
        assert!(groups.find("Queues Read", Scope::Account).is_none());
    }

    #[test]
    fn artifacts_edit_is_found_as_artifacts_write() {
        let groups = PermissionGroups::parse(&json!([
            {"id": "a1", "name": "Artifacts Read", "scopes": ["com.cloudflare.api.account"]},
            {"id": "a2", "name": "Artifacts Write", "scopes": ["com.cloudflare.api.account"]}
        ]))
        .unwrap();
        let g = groups.find(crate::needs::group::ARTIFACTS_EDIT, Scope::Account);
        assert_eq!(g.map(|g| g.id.as_str()), Some("a2"));
    }

    /// The account's own names, as a refused run of 0.23.0 read them; the reference's too.
    #[test]
    fn containers_write_is_found_as_the_account_names_it() {
        for name in [
            "Workers Containers Write",
            "Containers Write",
            "Containers Edit",
        ] {
            let groups = PermissionGroups::parse(&json!([
                {"id": "c1", "name": "Workers Containers Read", "scopes": ["com.cloudflare.api.account"]},
                {"id": "c2", "name": name, "scopes": ["com.cloudflare.api.account"]}
            ]))
            .unwrap();
            let g = groups.find(crate::needs::group::CONTAINERS_WRITE, Scope::Account);
            assert_eq!(g.map(|g| g.id.as_str()), Some("c2"), "{name}");
        }
    }
}
