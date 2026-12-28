//! The endpoints, for one account: each answers the [`Call`] or [`List`] to send. Zones are
//! named by id; the account's own paths carry its id, which [`crate::redact`] hides in messages.

use pigeon_kit::Problems;
use serde_json::{Value, json};

use crate::answer::{Call, List, done, done_or_gone, envelope, optional, required, result};
use crate::http::{Body, Method, Part, Request, Response, Secret, Token, key, seg};
use crate::types::*;

/// The secrets a Worker upload keeps by default: set apart from it, and kept across it.
pub const KEEP_SECRETS: &[&str] = &["secret_text"];

/// The id of the one lifecycle rule pigeon writes (plan.md S5).
pub const EXPIRE_RULE: &str = "pigeon-expire";

/// The ids of pigeon's tidy rules in a hydrating space's content bucket (0.18.0): unfinished
/// multipart uploads aborted, and stages deleted, after `spaces.plan`'s `TIDY_DAYS`.
pub const ABORT_RULE: &str = "pigeon-abort-unfinished-uploads";
pub const STAGE_RULE: &str = "pigeon-delete-stages";

/// Pigeon's two tidy rules, as written and as a read must find them.
pub fn tidy_rules() -> [LifecycleRule; 2] {
    use pigeon_spaces_plan::step::{STAGE_PREFIX, TIDY_DAYS};
    [
        LifecycleRule::abort_after(ABORT_RULE, TIDY_DAYS),
        LifecycleRule::delete_after(STAGE_RULE, STAGE_PREFIX, TIDY_DAYS),
    ]
}

/// Whether a rule read is one of pigeon's tidy rules (by its id).
pub fn is_tidy_rule(rule: &Value) -> bool {
    matches!(
        rule.get("id").and_then(Value::as_str),
        Some(ABORT_RULE | STAGE_RULE)
    )
}

/// The id of the one lock rule pigeon writes.
pub const LOCK_RULE: &str = "pigeon";

/// A Durable Object migration an upload carries: the classes it makes, SQLite-backed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Migration {
    /// The tag the Worker is at before; none for a Worker with no migration yet.
    pub old_tag: Option<String>,
    pub new_tag: String,
    pub new_sqlite_classes: Vec<String>,
}

/// One account's endpoints.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Account {
    pub id: String,
}

fn req(method: Method, path: String, body: Body) -> Request {
    Request::new(method, path, body)
}

/// The zone named `name` among `zones`, ignoring case.
pub fn zone_named(zones: Vec<ZoneInfo>, name: &str) -> Option<ZoneInfo> {
    zones
        .into_iter()
        .find(|z| z.name.eq_ignore_ascii_case(name))
}

impl Account {
    pub fn new(id: impl Into<String>) -> Self {
        Account { id: id.into() }
    }

    fn acct(&self, rest: &str) -> String {
        format!("/accounts/{}{rest}", seg(&self.id))
    }

    // Zones and DNS.

    /// The account's zones named `name` (one at most; [`zone_named`] picks it).
    pub fn zones(&self, name: &str) -> List<ZoneInfo> {
        List::pages(
            format!("/zones?name={}&account.id={}", seg(name), seg(&self.id)),
            50,
        )
    }

    pub fn dns_records(&self, zone: &str) -> List<DnsRecord> {
        List::pages(format!("/zones/{}/dns_records", seg(zone)), 50)
    }

    pub fn create_dns(&self, zone: &str, r: &DnsRecord) -> Call<()> {
        let mut body = json!({"name": r.name, "type": r.kind, "content": r.content, "proxied": r.proxied, "ttl": 1});
        if let Some(p) = r.priority {
            body["priority"] = json!(p);
        }
        done(req(
            Method::Post,
            format!("/zones/{}/dns_records", seg(zone)),
            Body::Json(body),
        ))
    }

    pub fn delete_dns(&self, zone: &str, id: &str) -> Call<()> {
        done(req(
            Method::Delete,
            format!("/zones/{}/dns_records/{}", seg(zone), seg(id)),
            Body::None,
        ))
    }

    pub fn worker_routes(&self, zone: &str) -> Call<Vec<RouteInfo>> {
        required(req(
            Method::Get,
            format!("/zones/{}/workers/routes", seg(zone)),
            Body::None,
        ))
    }

    pub fn create_route(&self, zone: &str, pattern: &str, script: &str) -> Call<()> {
        done(req(
            Method::Post,
            format!("/zones/{}/workers/routes", seg(zone)),
            Body::Json(json!({"pattern": pattern, "script": script})),
        ))
    }

    pub fn delete_route(&self, zone: &str, id: &str) -> Call<()> {
        done(req(
            Method::Delete,
            format!("/zones/{}/workers/routes/{}", seg(zone), seg(id)),
            Body::None,
        ))
    }

    // Workers.

    pub fn scripts(&self) -> Call<Vec<ScriptInfo>> {
        required(req(Method::Get, self.acct("/workers/scripts"), Body::None))
    }

    /// The account's workers.dev subdomain; none when it has none.
    pub fn workers_subdomain(&self) -> Call<Option<String>> {
        optional::<SubdomainInfo>(req(
            Method::Get,
            self.acct("/workers/subdomain"),
            Body::None,
        ))
        .map(|s| s.and_then(|s| s.subdomain))
    }

    /// Whether the Worker answers at its workers.dev address.
    pub fn script_subdomain(&self, name: &str) -> Call<bool> {
        required::<ScriptSubdomain>(req(
            Method::Get,
            self.acct(&format!("/workers/scripts/{}/subdomain", seg(name))),
            Body::None,
        ))
        .map(|s| s.enabled)
    }

    pub fn set_script_subdomain(&self, name: &str, enabled: bool) -> Call<()> {
        done(req(
            Method::Post,
            self.acct(&format!("/workers/scripts/{}/subdomain", seg(name))),
            Body::Json(json!({"enabled": enabled})),
        ))
    }

    /// Uploads a Worker of ES modules, `main` first among `modules`, with its bindings; the
    /// bindings of the kinds in `keep` (`secret_text`: [`KEEP_SECRETS`]) are kept across it.
    pub fn upload_worker(
        &self,
        name: &str,
        main: &str,
        compatibility_date: &str,
        bindings: &[Binding],
        keep: &[&str],
        modules: Vec<Module>,
    ) -> Result<Call<()>, Problems> {
        self.upload_worker_migrating(
            name,
            main,
            compatibility_date,
            bindings,
            keep,
            None,
            None,
            None,
            modules,
        )
    }

    /// [`upload_worker`](Self::upload_worker), carrying a Durable Object `migration` and the
    /// `container` one of its classes starts.
    #[allow(clippy::too_many_arguments)]
    pub fn upload_worker_migrating(
        &self,
        name: &str,
        main: &str,
        compatibility_date: &str,
        bindings: &[Binding],
        keep: &[&str],
        migration: Option<&Migration>,
        container: Option<&crate::containers::Container>,
        cpu_ms: Option<u32>,
        modules: Vec<Module>,
    ) -> Result<Call<()>, Problems> {
        let mut metadata = json!({
            "main_module": main,
            "compatibility_date": compatibility_date,
            "bindings": bindings,
            "keep_bindings": keep,
            "observability": {"enabled": true},
        });
        // Each invocation's CPU, above the default 30 s (plan.md S2: the importer's alarms).
        if let Some(ms) = cpu_ms {
            metadata["limits"] = json!({ "cpu_ms": ms });
        }
        if let Some(m) = migration {
            let mut mig = json!({
                "new_tag": m.new_tag,
                "new_sqlite_classes": m.new_sqlite_classes,
            });
            if let Some(old) = &m.old_tag {
                mig["old_tag"] = json!(old);
            }
            metadata["migrations"] = mig;
        }
        if let Some(c) = container {
            metadata["containers"] = json!([c.metadata()]);
        }
        let mut parts = vec![Part {
            name: "metadata".into(),
            filename: None,
            content_type: "application/json".into(),
            bytes: serde_json::to_vec(&metadata)
                .map_err(|e| crate::invalid(format!("the upload's metadata: {e}")))?,
        }];
        for m in modules {
            parts.push(Part {
                name: m.name.clone(),
                filename: Some(m.name),
                content_type: m.content_type,
                bytes: m.bytes,
            });
        }
        Ok(done(req(
            Method::Put,
            self.acct(&format!("/workers/scripts/{}", seg(name))),
            Body::Multipart(parts),
        )))
    }

    /// Sets a Worker secret. Its value leaves only in the body; a message names the path alone.
    pub fn put_secret(&self, script: &str, name: &str, value: &Secret) -> Call<()> {
        done(req(
            Method::Put,
            self.acct(&format!("/workers/scripts/{}/secrets", seg(script))),
            Body::Json(json!({"name": name, "text": value.value(), "type": "secret_text"})),
        ))
    }

    /// Deletes a Worker secret; one already gone (404) is deleted.
    pub fn delete_secret(&self, script: &str, name: &str) -> Call<()> {
        done_or_gone(req(
            Method::Delete,
            self.acct(&format!(
                "/workers/scripts/{}/secrets/{}",
                seg(script),
                seg(name)
            )),
            Body::None,
        ))
    }

    /// Sets a Worker's cron triggers to exactly `crons`.
    pub fn set_schedules(&self, script: &str, crons: &[&str]) -> Call<()> {
        let body: Vec<Value> = crons.iter().map(|c| json!({"cron": c})).collect();
        done(req(
            Method::Put,
            self.acct(&format!("/workers/scripts/{}/schedules", seg(script))),
            Body::Json(Value::Array(body)),
        ))
    }

    pub fn domains(&self) -> Call<Vec<DomainInfo>> {
        required(req(Method::Get, self.acct("/workers/domains"), Body::None))
    }

    pub fn attach_domain(&self, hostname: &str, service: &str, zone: &str) -> Call<()> {
        done(req(
            Method::Put,
            self.acct("/workers/domains"),
            Body::Json(json!({
                "hostname": hostname, "service": service, "zone_id": zone,
                "environment": "production",
            })),
        ))
    }

    pub fn detach_domain(&self, id: &str) -> Call<()> {
        done(req(
            Method::Delete,
            self.acct(&format!("/workers/domains/{}", seg(id))),
            Body::None,
        ))
    }

    // Tokens: the parent key's calls (its only permission is to create API tokens).

    /// The account's permission groups, as `cloud.tokens::PermissionGroups::parse` reads them.
    pub fn permission_groups(&self) -> Call<Value> {
        required(req(
            Method::Get,
            self.acct("/tokens/permission_groups"),
            Body::None,
        ))
    }

    /// The account's tokens (at most 20 pages), as `cloud.tokens::listed` reads them. Never a
    /// value.
    pub fn tokens(&self) -> List<Value> {
        List::pages(self.acct("/tokens"), 50).at_most(20)
    }

    /// Mints a token from `body` (`cloud.tokens::mint_body`): its id, name, expiry and value.
    pub fn mint(&self, body: &Value) -> Call<MintedToken> {
        let request = req(Method::Post, self.acct("/tokens"), Body::Json(body.clone()));
        let what = request.what();
        Call::new(request, move |r| {
            let v = envelope(&what, r)?
                .0
                .ok_or_else(|| crate::answer(format!("{what}: no result")))?;
            let m: MintedRaw = result(&what, v)?;
            if m.value.is_empty() || m.id.is_empty() {
                return Err(crate::answer(format!("{what}: the answer has no token")));
            }
            Ok(MintedToken {
                id: m.id,
                name: m.name,
                expires_on: m.expires_on,
                value: Token::new(m.value),
            })
        })
    }

    /// Revokes (deletes) the token `id`. One already gone counts as revoked.
    pub fn revoke(&self, id: &str) -> Call<()> {
        done_or_gone(req(
            Method::Delete,
            self.acct(&format!("/tokens/{}", seg(id))),
            Body::None,
        ))
    }

    // R2.

    /// The account's buckets, by name.
    pub fn buckets(&self) -> List<String> {
        List::cursor(self.acct("/r2/buckets"), 1000, |v| {
            let l: BucketList = serde_json::from_value(v)?;
            Ok(l.buckets.into_iter().map(|b| b.name).collect())
        })
    }

    pub fn create_bucket(&self, name: &str, jurisdiction: Option<&str>) -> Call<()> {
        let path = self.acct("/r2/buckets");
        let body = json!({"name": name});
        match jurisdiction {
            None => done(req(Method::Post, path, Body::Json(body))),
            Some(j) => done(req(
                Method::Post,
                path,
                Body::Bytes {
                    bytes: body.to_string().into_bytes(),
                    headers: vec![
                        ("content-type".into(), "application/json".into()),
                        ("cf-r2-jurisdiction".into(), j.into()),
                    ],
                },
            )),
        }
    }

    fn lock_path(&self, bucket: &str) -> String {
        self.acct(&format!("/r2/buckets/{}/lock", seg(bucket)))
    }

    /// A bucket's lock rules; none when it has none.
    pub fn bucket_lock(&self, bucket: &str) -> Call<Vec<LockRule>> {
        optional::<LockRules>(req(Method::Get, self.lock_path(bucket), Body::None))
            .map(|r| r.map(|r| r.rules).unwrap_or_default())
    }

    /// Sets a bucket's lock to one rule over every key: each object kept `retention_days`
    /// after it is written, or for ever.
    pub fn lock_bucket(&self, bucket: &str, retention_days: Option<u32>) -> Call<()> {
        let condition = match retention_days {
            Some(d) => LockCondition::Age {
                max_age_seconds: u64::from(d) * 86_400,
            },
            None => LockCondition::Indefinite,
        };
        let rule = LockRule {
            id: LOCK_RULE.into(),
            enabled: true,
            prefix: None,
            condition,
        };
        done(req(
            Method::Put,
            self.lock_path(bucket),
            Body::Json(json!({ "rules": [rule] })),
        ))
    }

    fn lifecycle_path(&self, bucket: &str) -> String {
        self.acct(&format!("/r2/buckets/{}/lifecycle", seg(bucket)))
    }

    /// A bucket's object lifecycle rules (plan.md S5); none when it has none.
    pub fn bucket_lifecycle(&self, bucket: &str) -> Call<Vec<LifecycleRule>> {
        optional::<LifecycleRules>(req(Method::Get, self.lifecycle_path(bucket), Body::None))
            .map(|r| r.map(|r| r.rules).unwrap_or_default())
    }

    /// A bucket's object lifecycle rules as answered, every field kept (0.18.0).
    pub fn bucket_lifecycle_raw(&self, bucket: &str) -> Call<Vec<Value>> {
        optional::<RawLifecycleRules>(req(Method::Get, self.lifecycle_path(bucket), Body::None))
            .map(|r| r.map(|r| r.rules).unwrap_or_default())
    }

    /// Sets a bucket's lifecycle to `others` (the rules read that are not pigeon's, as they
    /// were) and pigeon's two tidy rules (0.18.0, `Step::TidyBucket`).
    pub fn tidy_bucket(&self, bucket: &str, others: &[Value]) -> Call<()> {
        let mut rules: Vec<Value> = others
            .iter()
            .filter(|r| !is_tidy_rule(r))
            .cloned()
            .collect();
        rules.extend(tidy_rules().iter().map(|r| json!(r)));
        done(req(
            Method::Put,
            self.lifecycle_path(bucket),
            Body::Json(json!({ "rules": rules })),
        ))
    }

    /// Sets a bucket's lifecycle to one rule over every key: each object deleted a day after
    /// it was written (plan.md S5: an imported bucket being removed). It replaces any rule
    /// the bucket had.
    pub fn expire_bucket(&self, bucket: &str) -> Call<()> {
        let rule = LifecycleRule {
            id: EXPIRE_RULE.into(),
            enabled: true,
            conditions: LifecycleConditions::default(),
            delete_objects_transition: Some(DeleteTransition::age(1)),
            abort_multipart_uploads_transition: None,
        };
        done(req(
            Method::Put,
            self.lifecycle_path(bucket),
            Body::Json(json!({ "rules": [rule] })),
        ))
    }

    /// Deletes a bucket, which R2 does only when it is empty; one already gone is deleted.
    pub fn delete_bucket(&self, bucket: &str) -> Call<()> {
        done_or_gone(req(
            Method::Delete,
            self.acct(&format!("/r2/buckets/{}", seg(bucket))),
            Body::None,
        ))
    }

    fn object_path(&self, bucket: &str, k: &str) -> String {
        self.acct(&format!("/r2/buckets/{}/objects/{}", seg(bucket), key(k)))
    }

    /// An object's bytes; none when nothing is at the key.
    pub fn get_object(&self, bucket: &str, k: &str) -> Call<Option<Vec<u8>>> {
        let request = req(Method::Get, self.object_path(bucket, k), Body::None);
        let what = request.what();
        Call::new(request, move |r: &Response| match r.status {
            200 => Ok(Some(r.body.clone())),
            404 => Ok(None),
            s => Err(crate::answer(format!("{what}: HTTP {s}"))),
        })
    }

    pub fn put_object(
        &self,
        bucket: &str,
        k: &str,
        bytes: Vec<u8>,
        content_type: &str,
        cache_control: Option<&str>,
    ) -> Call<()> {
        let mut headers = vec![("content-type".to_owned(), content_type.to_owned())];
        if let Some(c) = cache_control {
            headers.push(("cache-control".into(), c.into()));
        }
        let request = req(
            Method::Put,
            self.object_path(bucket, k),
            Body::Bytes { bytes, headers },
        );
        let what = request.what();
        Call::new(request, move |r| {
            if (200..300).contains(&r.status) {
                Ok(())
            } else {
                Err(crate::answer(format!("{what}: HTTP {}", r.status)))
            }
        })
    }

    pub fn delete_object(&self, bucket: &str, k: &str) -> Call<()> {
        let request = req(Method::Delete, self.object_path(bucket, k), Body::None);
        let what = request.what();
        Call::new(request, move |r| {
            if (200..300).contains(&r.status) || r.status == 404 {
                Ok(())
            } else {
                Err(crate::answer(format!("{what}: HTTP {}", r.status)))
            }
        })
    }

    // Email Routing.

    /// The zone's Email Routing settings; none when it has none.
    pub fn routing(&self, zone: &str) -> Call<Option<RoutingSettings>> {
        optional(req(
            Method::Get,
            format!("/zones/{}/email/routing", seg(zone)),
            Body::None,
        ))
    }

    /// The DNS records Email Routing needs on the zone.
    pub fn routing_dns(&self, zone: &str) -> Call<Vec<DnsRecord>> {
        optional::<RoutingDns>(req(
            Method::Get,
            format!("/zones/{}/email/routing/dns", seg(zone)),
            Body::None,
        ))
        .map(|r| match r {
            Some(RoutingDns::List(l)) => l,
            Some(RoutingDns::Wrapped { record }) => record,
            None => Vec::new(),
        })
    }

    /// Turns Email Routing on: the provider adds its MX, SPF and DKIM records. `subdomain` is a
    /// name under the zone; `None` is the zone itself, asked for by naming nothing: Cloudflare
    /// refuses the zone's own name there (422, 2007, "must be a subdomains of").
    pub fn enable_routing(&self, zone: &str, subdomain: Option<&str>) -> Call<()> {
        done(req(
            Method::Post,
            format!("/zones/{}/email/routing/dns", seg(zone)),
            Body::Json(match subdomain {
                Some(name) => json!({"name": name}),
                None => json!({}),
            }),
        ))
    }

    /// Turns Email Routing off for `name` (a name under the zone): the provider removes the
    /// MX and SPF records it wrote there. Cloudflare's "Disable Email Routing", the delete of
    /// what [`Account::enable_routing`] posts.
    pub fn disable_routing(&self, zone: &str, name: &str) -> Call<()> {
        done(req(
            Method::Delete,
            format!("/zones/{}/email/routing/dns", seg(zone)),
            Body::Json(json!({"name": name})),
        ))
    }

    /// Deletes a DNS record that may be gone already (one the provider removes itself).
    pub fn delete_dns_if_there(&self, zone: &str, id: &str) -> Call<()> {
        done_or_gone(req(
            Method::Delete,
            format!("/zones/{}/dns_records/{}", seg(zone), seg(id)),
            Body::None,
        ))
    }

    pub fn rules(&self, zone: &str) -> List<RuleInfo> {
        List::pages(format!("/zones/{}/email/routing/rules", seg(zone)), 50).fixed(RuleInfo::mend)
    }

    pub fn catch_all(&self, zone: &str) -> Call<Option<RuleInfo>> {
        optional::<RuleInfo>(req(
            Method::Get,
            format!("/zones/{}/email/routing/rules/catch_all", seg(zone)),
            Body::None,
        ))
        .map(|r| {
            r.map(|mut r| {
                RuleInfo::mend(&mut r);
                r
            })
        })
    }

    pub fn set_catch_all(&self, zone: &str, actions: Vec<Action>, enabled: bool) -> Call<()> {
        done(req(
            Method::Put,
            format!("/zones/{}/email/routing/rules/catch_all", seg(zone)),
            Body::Json(json!({
                "matchers": [{"type": "all"}], "actions": actions, "enabled": enabled,
                "name": "pigeon: catch-all",
            })),
        ))
    }

    /// Creates a literal rule (`id` none) or replaces one.
    pub fn put_rule(
        &self,
        zone: &str,
        id: Option<&str>,
        to: &str,
        actions: Vec<Action>,
    ) -> Call<()> {
        let body = Body::Json(json!({
            "matchers": [{"type": "literal", "field": "to", "value": to}],
            "actions": actions, "enabled": true, "name": format!("pigeon: {to}"),
        }));
        match id {
            None => done(req(
                Method::Post,
                format!("/zones/{}/email/routing/rules", seg(zone)),
                body,
            )),
            Some(id) => done(req(
                Method::Put,
                format!("/zones/{}/email/routing/rules/{}", seg(zone), seg(id)),
                body,
            )),
        }
    }

    pub fn delete_rule(&self, zone: &str, id: &str) -> Call<()> {
        done(req(
            Method::Delete,
            format!("/zones/{}/email/routing/rules/{}", seg(zone), seg(id)),
            Body::None,
        ))
    }

    /// The account's forward destinations.
    pub fn destinations(&self) -> List<AddressInfo> {
        List::pages(self.acct("/email/routing/addresses"), 50).fixed(AddressInfo::mend)
    }

    pub fn add_destination(&self, email: &str) -> Call<()> {
        done(req(
            Method::Post,
            self.acct("/email/routing/addresses"),
            Body::Json(json!({"email": email})),
        ))
    }

    pub fn delete_destination(&self, id: &str) -> Call<()> {
        done(req(
            Method::Delete,
            self.acct(&format!("/email/routing/addresses/{}", seg(id))),
            Body::None,
        ))
    }
}
