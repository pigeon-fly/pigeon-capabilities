use serde_json::json;

use super::*;

const ACCOUNT: &str = "0123456789abcdef0123456789abcdef";

fn ok(result: serde_json::Value) -> Response {
    Response::new(
        200,
        json!({"success": true, "errors": [], "result": result}).to_string(),
    )
}

fn ok_paged(result: serde_json::Value, info: serde_json::Value) -> Response {
    Response::new(
        200,
        json!({"success": true, "errors": null, "result": result, "result_info": info}).to_string(),
    )
}

fn codes(p: &Problems) -> Vec<String> {
    p.codes().into_iter().map(|c| c.to_string()).collect()
}

#[test]
fn its_declaration_checks() {
    let problems = pigeon_kit::declare::check(&declaration());
    assert!(problems.is_empty(), "{problems}");
}

#[test]
fn a_failure_names_the_call_with_the_account_hidden() {
    let a = Account::new(ACCOUNT);
    let c = a.scripts();
    assert_eq!(
        c.request.path,
        format!("/accounts/{ACCOUNT}/workers/scripts")
    );
    let bad = Response::new(
        403,
        json!({"success": false, "errors": [{"code": 10000, "message": "Authentication error"}]})
            .to_string(),
    );
    let e = (c.read)(&bad).expect_err("refused");
    assert_eq!(codes(&e), ["cloud.cloudflare.answer"]);
    let text = e.to_string();
    assert!(
        text.contains(
            "GET /accounts/<account>/workers/scripts: HTTP 403: 10000 Authentication error"
        ),
        "{text}"
    );
    assert!(!text.contains(ACCOUNT));
    let garbled = Response::new(502, "<html>");
    assert!(
        (c.read)(&garbled)
            .expect_err("refused")
            .to_string()
            .contains("does not read")
    );
}

#[test]
fn a_404_is_none_where_absence_is_an_answer() {
    let a = Account::new(ACCOUNT);
    let gone = Response::new(404, json!({"success": false, "errors": []}).to_string());
    assert_eq!((a.workers_subdomain().read)(&gone).expect("none"), None);
    assert_eq!(
        (a.workers_subdomain().read)(&ok(json!({"subdomain": "sub-a"}))).expect("one"),
        Some("sub-a".into())
    );
    assert_eq!((a.routing("zone-a").read)(&gone).expect("none"), None);
    assert!(
        (a.routing_dns("zone-a").read)(&gone)
            .expect("none")
            .is_empty()
    );
    assert!((a.revoke("token-a").read)(&gone).is_ok());
    assert_eq!(
        (a.get_object("bucket-a", "k").read)(&gone).expect("none"),
        None
    );
    assert!((a.delete_object("bucket-a", "k").read)(&gone).is_ok());
    // Elsewhere a 404 is a failure.
    assert!((a.scripts().read)(&gone).is_err());
}

#[test]
fn routing_dns_reads_both_shapes() {
    let a = Account::new(ACCOUNT);
    let rec =
        json!({"name": "example.test", "type": "MX", "content": "mx.example.test", "priority": 10});
    let list = (a.routing_dns("zone-a").read)(&ok(json!([rec.clone()]))).expect("list");
    let wrapped = (a.routing_dns("zone-a").read)(&ok(json!({"record": [rec]}))).expect("wrapped");
    assert_eq!(list, wrapped);
    assert_eq!(list[0].priority, Some(10));
}

#[test]
fn a_paged_list_reads_every_page_and_stops() {
    let a = Account::new(ACCOUNT);
    let l = a.rules("zone-a");
    let at = l.first();
    assert_eq!(
        l.request(&at).path,
        "/zones/zone-a/email/routing/rules?page=1&per_page=50"
    );
    let (items, next) = l
        .read(
            &at,
            &ok_paged(
                json!([{"id": null, "tag": "rule-a", "enabled": true}]),
                json!({"page": 1, "total_pages": 2}),
            ),
        )
        .expect("page 1");
    assert_eq!(items[0].id, "rule-a", "the id is read from the tag");
    assert_eq!(next, Some(At::Page(2)));
    let (_, next) = l
        .read(
            &At::Page(2),
            &ok_paged(
                json!([{"id": "rule-b"}]),
                json!({"page": 2, "total_pages": 2}),
            ),
        )
        .expect("page 2");
    assert_eq!(next, None);
    // An empty page ends it, whatever it says.
    let (_, next) = l
        .read(
            &at,
            &ok_paged(json!([]), json!({"page": 1, "total_pages": 9})),
        )
        .expect("empty");
    assert_eq!(next, None);

    let t = a.tokens();
    let (_, next) = t
        .read(
            &At::Page(20),
            &ok_paged(json!([{}]), json!({"page": 20, "total_pages": 99})),
        )
        .expect("page 20");
    assert_eq!(next, None, "tokens stop at 20 pages");
}

#[test]
fn a_cursor_list_follows_the_cursor_until_it_repeats_or_ends() {
    let a = Account::new(ACCOUNT);
    let l = a.buckets();
    let at = l.first();
    assert_eq!(
        l.request(&at).path,
        format!("/accounts/{ACCOUNT}/r2/buckets?per_page=1000")
    );
    let (items, next) = l
        .read(
            &at,
            &ok_paged(
                json!({"buckets": [{"name": "bucket-a"}]}),
                json!({"cursor": "c/1"}),
            ),
        )
        .expect("first");
    assert_eq!(items, ["bucket-a"]);
    let next = next.expect("a cursor");
    assert_eq!(
        l.request(&next).path,
        format!("/accounts/{ACCOUNT}/r2/buckets?per_page=1000&cursor=c%2F1")
    );
    let (_, again) = l
        .read(
            &next,
            &ok_paged(json!({"buckets": []}), json!({"cursor": "c/1"})),
        )
        .expect("same cursor");
    assert_eq!(again, None);
    let (_, end) = l
        .read(
            &next,
            &ok_paged(json!({"buckets": []}), json!({"cursor": ""})),
        )
        .expect("no cursor");
    assert_eq!(end, None);
}

#[test]
fn a_minted_token_never_prints() {
    let a = Account::new(ACCOUNT);
    let c = a.mint(&json!({"name": "n"}));
    let m = (c.read)(&ok(
        json!({"id": "token-a", "name": "n", "value": "secret-value"}),
    ))
    .expect("minted");
    assert_eq!(m.value.expose(), "secret-value");
    assert!(!format!("{m:?}").contains("secret-value"));
    let e = (c.read)(&ok(json!({"id": "token-a"}))).expect_err("no value");
    assert!(e.to_string().contains("has no token"));
}

#[test]
fn a_secret_leaves_only_in_the_body() {
    let a = Account::new(ACCOUNT);
    let s = Secret::new("seed-value");
    assert!(!format!("{s:?}").contains("seed-value"));
    let c = a.put_secret("worker-a", "LEND_KEY", &s);
    assert!(!c.request.what().contains("seed-value"));
    assert_eq!(
        c.request.body,
        Body::Json(json!({"name": "LEND_KEY", "text": "seed-value", "type": "secret_text"}))
    );
}

#[test]
fn an_upload_names_its_bindings_and_keeps_secrets() {
    let a = Account::new(ACCOUNT);
    let c = a
        .upload_worker(
            "worker-a",
            "index.js",
            "2026-11-01",
            &[Binding::R2Bucket {
                name: "SITE".into(),
                bucket_name: "bucket-a".into(),
            }],
            KEEP_SECRETS,
            vec![Module {
                name: "index.js".into(),
                content_type: "application/javascript+module".into(),
                bytes: b"export default {}".to_vec(),
            }],
        )
        .expect("an upload");
    assert_eq!(c.request.method, Method::Put);
    let Body::Multipart(parts) = &c.request.body else {
        panic!("multipart");
    };
    let meta: serde_json::Value = serde_json::from_slice(&parts[0].bytes).expect("json");
    assert_eq!(meta["main_module"], "index.js");
    assert_eq!(meta["keep_bindings"], json!(["secret_text"]));
    assert_eq!(meta["bindings"][0]["type"], "r2_bucket");
    assert_eq!(parts[1].filename.as_deref(), Some("index.js"));
}

#[test]
fn multipart_is_framed_with_a_boundary_no_part_holds() {
    let parts = [
        Part {
            name: "metadata".into(),
            filename: None,
            content_type: "application/json".into(),
            bytes: b"{}".to_vec(),
        },
        Part {
            name: "index.js".into(),
            filename: Some("index.js".into()),
            content_type: "application/javascript+module".into(),
            bytes: b"x".to_vec(),
        },
    ];
    let (ct, body) = multipart(&parts).expect("encodes");
    let b = ct.rsplit("boundary=").next().expect("boundary").to_owned();
    let text = String::from_utf8(body).expect("utf-8");
    assert!(text.starts_with(&format!("--{b}\r\n")));
    assert!(text.contains("name=\"index.js\"; filename=\"index.js\""));
    assert!(text.ends_with(&format!("--{b}--\r\n")));

    // A module that holds the boundary its bytes would make gets another.
    let one = |bytes: Vec<u8>| Part {
        name: "index.js".into(),
        filename: None,
        content_type: "application/javascript+module".into(),
        bytes,
    };
    let first = boundary_for(&[one(b"x".to_vec())]);
    let mut bytes = b"x".to_vec();
    bytes.extend_from_slice(first.as_bytes());
    let holding = [one(bytes)];
    let other = boundary_for(&holding);
    assert!(
        !holding[0]
            .bytes
            .windows(other.len())
            .any(|w| w == other.as_bytes())
    );
    assert!(multipart(&holding).is_ok());

    let bad = [Part {
        name: "a\"b".into(),
        filename: None,
        content_type: "text/plain".into(),
        bytes: vec![],
    }];
    assert_eq!(
        codes(&multipart(&bad).expect_err("refused")),
        ["cloud.cloudflare.invalid"]
    );
}

#[test]
fn paths_escape_and_redact() {
    assert_eq!(seg("a b/c"), "a%20b%2Fc");
    assert_eq!(key("dir/a b.txt"), "dir/a%20b.txt");
    assert_eq!(
        redact(&format!("/accounts/{ACCOUNT}/r2/buckets")),
        "/accounts/<account>/r2/buckets"
    );
    assert_eq!(
        redact("/zones/zone-a/dns_records"),
        "/zones/zone-a/dns_records"
    );
    let a = Account::new(ACCOUNT);
    assert_eq!(
        a.get_object("bucket-a", "_pigeon/ledger.json").request.path,
        format!("/accounts/{ACCOUNT}/r2/buckets/bucket-a/objects/_pigeon/ledger.json")
    );
    assert_eq!(
        zone_named(
            vec![ZoneInfo {
                id: "zone-a".into(),
                name: "Example.TEST".into(),
                status: String::new()
            }],
            "example.test"
        )
        .map(|z| z.id),
        Some("zone-a".into())
    );
}

mod seen {
    use super::*;
    use crate::seen::{Reading, routing_on, same_dns};
    use pigeon_spaces_plan::account::SeenDns;

    fn record() -> pigeon_spaces::Record {
        pigeon_spaces::parse(
            r#"
id = "tenant-a"
title = "Tenant A"
account = { kind = "home" }
worker = "example"

[[zone]]
name = "example.test"
primary = true

[[lend]]
name = "lent-a"
to = "tenant-b"
for = ["web", "mail"]
"#,
        )
        .expect("record")
    }

    fn rec(name: &str, kind: &str, content: &str) -> DnsRecord {
        DnsRecord {
            id: format!("id-{kind}-{content}"),
            name: name.into(),
            kind: kind.into(),
            content: content.into(),
            proxied: false,
            priority: None,
        }
    }

    fn reading() -> Reading {
        let mut r = Reading::new(ACCOUNT, Some("sub-a".into()));
        r.zone(Some(ZoneInfo {
            id: "zone-a".into(),
            name: "Example.TEST".into(),
            status: "active".into(),
        }));
        r.zone(None);
        r
    }

    #[test]
    fn a_reading_keeps_the_records_zones_and_their_ids() {
        let mut r = reading();
        assert_eq!(r.zones, [("example.test".to_owned(), "zone-a".to_owned())]);
        assert!(r.account.zones[0].active);
        r.buckets(vec!["b".into(), "a".into()]);
        assert_eq!(r.account.buckets, ["a", "b"]);
        r.domains(
            &record(),
            vec![
                DomainInfo {
                    id: "dom-a".into(),
                    hostname: "WWW.example.test".into(),
                    service: "example".into(),
                    zone_id: "zone-a".into(),
                },
                DomainInfo {
                    id: "dom-b".into(),
                    hostname: "other.test".into(),
                    service: "tenant-b".into(),
                    zone_id: "zone-b".into(),
                },
            ],
        );
        assert_eq!(
            r.account.domains.len(),
            1,
            "another space's domain is not read"
        );
        assert_eq!(r.ids.domains["www.example.test"], "dom-a");
        r.dns("zone-a", vec![rec("Example.test", "txt", "\"v=x\"")]);
        assert_eq!(r.account.dns[0].kind, "TXT");
        let id = &r.ids.dns["example.test"][0];
        assert!(id.matches(Some("TXT"), Some("v=x")));
        assert!(!id.matches(Some("MX"), None));
        r.rules(
            "example.test",
            vec![RuleInfo {
                id: "rule-a".into(),
                tag: String::new(),
                matchers: vec![Matcher {
                    kind: "literal".into(),
                    field: Some("to".into()),
                    value: Some("Hello@example.test".into()),
                }],
                actions: vec![Action {
                    kind: "worker".into(),
                    value: vec!["example".into()],
                }],
                enabled: true,
            }],
            Some(RuleInfo {
                id: String::new(),
                tag: String::new(),
                matchers: vec![Matcher {
                    kind: "all".into(),
                    field: None,
                    value: None,
                }],
                actions: vec![Action {
                    kind: "forward".into(),
                    value: vec!["someone@example.test".into()],
                }],
                enabled: false,
            }),
        );
        assert_eq!(r.ids.rules["hello@example.test"], "rule-a");
        assert_eq!(
            r.account.rule("*@example.test").expect("catch-all").forward,
            ["someone@example.test"]
        );
    }

    #[test]
    fn email_routing_refused_reads_from_the_zones_dns() {
        let mail = [
            rec("example.test", "MX", "route1.mx.cloudflare.net"),
            rec("example.test", "MX", "route2.mx.cloudflare.net"),
            rec("example.test", "MX", "route3.mx.cloudflare.net"),
            rec(
                "example.test",
                "TXT",
                "v=spf1 include:_spf.mx.cloudflare.net ~all",
            ),
            rec("cf2024-1._domainkey.example.test", "TXT", "v=DKIM1; k=rsa"),
        ];
        let refused = || Err::<Option<RoutingSettings>, String>("HTTP 403: no".into());
        let mut r = reading();
        r.dns("zone-a", mail.to_vec());
        let note = r
            .routing("example.test", refused(), Ok(vec![]))
            .expect("read");
        assert!(note.expect("a note").contains("read from its DNS"));
        assert!(r.account.routing[0].enabled);
        assert!(routing_on(&r.account.routing[0].records));

        let mut bare = reading();
        let note = bare
            .routing("example.test", refused(), Ok(vec![]))
            .expect("read");
        assert!(note.expect("a note").contains("left unread"));
        assert!(bare.account.routing.is_empty());

        let other = reading().routing(
            "example.test",
            Err::<Option<RoutingSettings>, String>("HTTP 500".into()),
            Ok(vec![]),
        );
        assert!(other.is_err());

        let mut ok = reading();
        assert_eq!(
            ok.routing::<String>(
                "example.test",
                Ok(Some(RoutingSettings {
                    enabled: true,
                    status: None
                })),
                Ok(mail[..1].to_vec())
            ),
            Ok(None)
        );
        assert_eq!(ok.account.routing[0].records.len(), 1);
    }

    #[test]
    fn a_name_lent_for_mail_is_a_mail_domain_of_its_zone() {
        let r = record();
        let needs = pigeon_spaces_names::plan::DnsRecord::mail("lent-a.example.test");
        let mut off = reading();
        off.lent_mail(&r);
        let routing = off.account.routing_of("lent-a.example.test").expect("read");
        assert!(!routing.enabled);
        assert_eq!(routing.records.len(), needs.len());

        let mut on = reading();
        on.dns(
            "zone-a",
            needs
                .iter()
                .map(|d| rec(&d.name, &d.kind, &d.content))
                .collect(),
        );
        on.lent_mail(&r);
        assert!(
            on.account
                .routing_of("lent-a.example.test")
                .expect("read")
                .enabled
        );
        assert!(same_dns(
            &SeenDns {
                name: "A.test".into(),
                kind: "txt".into(),
                content: "\"x\"".into(),
                proxied: false
            },
            &SeenDns {
                name: "a.test".into(),
                kind: "TXT".into(),
                content: "x".into(),
                proxied: true
            }
        ));
    }
}

mod apply {
    use super::*;
    use crate::apply::{calls, is_upload, worker_bindings};
    use crate::seen::{DnsId, Ids};
    use pigeon_spaces_plan::account::Account as Seen;
    use pigeon_spaces_plan::{Held, Step};

    fn paths(c: &[Call<()>]) -> Vec<String> {
        c.iter()
            .map(|c| format!("{:?} {}", c.request.method, c.request.path))
            .collect()
    }

    #[test]
    fn a_step_asks_its_calls_with_the_ids_read() {
        let a = Account::new(ACCOUNT);
        let mut ids = Ids::default();
        ids.dns.insert(
            "example.test".into(),
            vec![
                DnsId {
                    zone: "zone-a".into(),
                    id: "dns-1".into(),
                    kind: "TXT".into(),
                    content: "a".into(),
                },
                DnsId {
                    zone: "zone-a".into(),
                    id: "dns-2".into(),
                    kind: "MX".into(),
                    content: "b".into(),
                },
            ],
        );
        ids.rules
            .insert("hello@example.test".into(), "rule-a".into());
        let seen = Seen {
            buckets: vec!["bucket-a".into()],
            ..Default::default()
        };
        let c = calls(
            &a,
            &seen,
            &ids,
            &Step::RemoveDns {
                zone_id: "zone-a".into(),
                name: "Example.test".into(),
                kind: Some("TXT".into()),
                content: None,
            },
        )
        .expect("calls");
        assert_eq!(paths(&c), ["Delete /zones/zone-a/dns_records/dns-1"]);
        let rule = calls(
            &a,
            &seen,
            &ids,
            &Step::RemoveMailRule {
                zone_id: "zone-a".into(),
                matches: "hello@example.test".into(),
                action: "worker".into(),
            },
        )
        .expect("calls");
        assert_eq!(
            paths(&rule),
            ["Delete /zones/zone-a/email/routing/rules/rule-a"]
        );
        assert!(
            calls(
                &a,
                &seen,
                &ids,
                &Step::RemoveDestination {
                    email: "x@example.test".into()
                }
            )
            .is_err(),
            "an id not read"
        );
        let adopt = |name: &str| Step::Adopt {
            what: Held::Bucket,
            name: name.into(),
        };
        assert!(
            calls(&a, &seen, &ids, &adopt("bucket-a"))
                .expect("none")
                .is_empty()
        );
        assert!(calls(&a, &seen, &ids, &adopt("bucket-b")).is_err());
        assert_eq!(
            paths(
                &calls(
                    &a,
                    &seen,
                    &ids,
                    &Step::EnableWorkersDev {
                        name: "worker-a".into()
                    }
                )
                .expect("calls")
            ),
            [format!(
                "Post /accounts/{ACCOUNT}/workers/scripts/worker-a/subdomain"
            )]
        );
    }

    #[test]
    fn a_web_record_removed_leaves_the_names_mail_and_a_record_gone_is_removed() {
        // Found at windy-glue retiring its old name: the name's web record went with its
        // Email Routing's MX (refused while routing is on) and, at its wildcard, with the MX a
        // later step named (gone by then).
        let a = Account::new(ACCOUNT);
        let mut ids = Ids::default();
        let dns = |id: &str, kind: &str, content: &str| DnsId {
            zone: "zone-a".into(),
            id: id.into(),
            kind: kind.into(),
            content: content.into(),
        };
        ids.dns.insert(
            "rough-pear.example.test".into(),
            vec![
                dns("dns-web", "AAAA", "100::"),
                dns("dns-mx", "MX", "route1.mx.cloudflare.net"),
                dns(
                    "dns-spf",
                    "TXT",
                    "\"v=spf1 include:_spf.mx.cloudflare.net ~all\"",
                ),
            ],
        );
        let web: Step = serde_json::from_value(json!({
            "step": "remove_dns", "zone_id": "zone-a", "name": "rough-pear.example.test"
        }))
        .expect("a step");
        let c = calls(&a, &Seen::default(), &ids, &web).expect("calls");
        assert_eq!(paths(&c), ["Delete /zones/zone-a/dns_records/dns-web"]);
        let mx: Step = serde_json::from_value(json!({
            "step": "remove_dns", "zone_id": "zone-a", "name": "rough-pear.example.test",
            "type": "MX", "content": "route1.mx.cloudflare.net"
        }))
        .expect("a step");
        let c = calls(&a, &Seen::default(), &ids, &mx).expect("calls");
        assert_eq!(paths(&c), ["Delete /zones/zone-a/dns_records/dns-mx"]);
        let gone = Response::new(
            404,
            json!({"success": false, "errors": [{"code": 81044, "message": "Record does not exist."}], "result": null}).to_string(),
        );
        assert!((c[0].read)(&gone).is_ok());
        let refused = Response::new(
            400,
            json!({"success": false, "errors": [{"code": 1046, "message": "This record is managed by Email Routing."}], "result": null}).to_string(),
        );
        assert!((c[0].read)(&refused).is_err());
    }

    /// The zone's own name is refused (422, 2007): the zone is asked for by naming nothing.
    #[test]
    fn email_routing_on_names_a_subdomain_and_never_the_zone() {
        let a = Account::new(ACCOUNT);
        let seen: Seen = serde_json::from_value(json!({
            "zones": [
                {"name": "example.test", "id": "zone-a", "active": true},
                {"name": "other.test", "id": "zone-b", "active": true},
            ]
        }))
        .expect("an account");
        let body = |zone: &str| {
            let step: Step = serde_json::from_value(json!({
                "step": "enable_email_routing", "zone": zone, "zone_id": "zone-a"
            }))
            .expect("a step");
            let c = calls(&a, &seen, &Ids::default(), &step).expect("calls");
            assert_eq!(paths(&c), ["Post /zones/zone-a/email/routing/dns"]);
            match &c[0].request.body {
                crate::http::Body::Json(v) => v.clone(),
                other => panic!("{other:?}"),
            }
        };
        assert_eq!(body("example.test"), json!({}));
        assert_eq!(body("Example.test"), json!({}));
        assert_eq!(
            body("rough-pear.example.test"),
            json!({"name": "rough-pear.example.test"})
        );
    }

    #[test]
    fn email_routing_off_is_its_delete_then_each_record_left() {
        let a = Account::new(ACCOUNT);
        let mut ids = Ids::default();
        let dns = |id: &str, kind: &str, content: &str| DnsId {
            zone: "zone-a".into(),
            id: id.into(),
            kind: kind.into(),
            content: content.into(),
        };
        ids.dns.insert(
            "rough-pear.example.test".into(),
            vec![
                dns("dns-mx", "MX", "route1.mx.cloudflare.net"),
                dns(
                    "dns-spf",
                    "TXT",
                    "\"v=spf1 include:_spf.mx.cloudflare.net ~all\"",
                ),
                dns("dns-web", "AAAA", "100::"),
            ],
        );
        let step: Step = serde_json::from_value(json!({
            "step": "disable_email_routing", "zone": "rough-pear.example.test",
            "zone_id": "zone-a", "removes": [
                {"name": "rough-pear.example.test", "type": "MX",
                 "content": "route1.mx.cloudflare.net"},
                {"name": "rough-pear.example.test", "type": "TXT",
                 "content": "v=spf1 include:_spf.mx.cloudflare.net ~all"},
            ]
        }))
        .expect("a step");
        let c = calls(&a, &Seen::default(), &ids, &step).expect("calls");
        assert_eq!(
            paths(&c),
            [
                "Delete /zones/zone-a/email/routing/dns",
                "Delete /zones/zone-a/dns_records/dns-mx",
                "Delete /zones/zone-a/dns_records/dns-spf",
            ]
        );
        match &c[0].request.body {
            crate::http::Body::Json(v) => {
                assert_eq!(v, &json!({"name": "rough-pear.example.test"}))
            }
            other => panic!("{other:?}"),
        }
        // A record the provider removed already is done.
        let gone = Response::new(
            404,
            json!({"success": false, "errors": [{"code": 81044, "message": "Record does not exist."}], "result": null}).to_string(),
        );
        assert!((c[1].read)(&gone).is_ok());
        assert!(
            (c[0].read)(&gone).is_err(),
            "Email Routing's own delete must succeed"
        );
    }

    #[test]
    fn an_upload_is_the_hosts_with_its_bindings() {
        let step: Step = serde_json::from_value(json!({
            "step": "upload_worker", "name": "worker-a", "module": "v1:00", "routes": "v1:00",
            "buckets": ["site-a"], "replaces": false
        }))
        .expect("a step");
        assert!(is_upload(&step));
        assert!(
            calls(
                &Account::new(ACCOUNT),
                &Seen::default(),
                &Ids::default(),
                &step
            )
            .is_err()
        );
        let b = worker_bindings("mail-a", &step, Some("someone@example.test"));
        assert_eq!(
            serde_json::to_value(&b).expect("json"),
            json!([
                {"type": "r2_bucket", "name": "MAIL", "bucket_name": "mail-a"},
                {"type": "r2_bucket", "name": "SITE", "bucket_name": "site-a"},
                {"type": "plain_text", "name": "FORWARD_TO", "text": "someone@example.test"}
            ])
        );
        assert_eq!(worker_bindings("mail-a", &step, None).len(), 2);
    }

    #[test]
    fn buckets_by_role_and_the_executor_object_are_bound_and_migrated_once() {
        let settings = pigeon_spaces::host::HostSettings::parse(
            pigeon_spaces::host::PATH,
            r#"
runtime = "0.2.0"
console = true
compatibility_date = "2026-11-01"

[buckets]
site = "a-site"
data = "a-data"
audit = "a-data-audit"
"#,
        )
        .expect("settings");
        let step: Step = serde_json::from_value(json!({
            "step": "upload_worker", "name": "worker-a", "module": "v1:00", "routes": "v1:00",
            "buckets": ["a-site"], "replaces": false,
            "executor": {"class": "Executor", "tag": "v1", "migrate": true}
        }))
        .expect("a step");
        let b = crate::apply::bindings_for(&settings, &step, None);
        assert_eq!(
            serde_json::to_value(&b).expect("json"),
            json!([
                {"type": "r2_bucket", "name": "SITE", "bucket_name": "a-site"},
                {"type": "r2_bucket", "name": "DATA", "bucket_name": "a-data"},
                {"type": "r2_bucket", "name": "AUDIT", "bucket_name": "a-data-audit"},
                {"type": "durable_object_namespace", "name": "EXECUTOR", "class_name": "Executor"}
            ])
        );
        // One site bucket (runtime 0.14): `SITE`, and no `GATED`.
        assert!(b.iter().all(|x| {
            !serde_json::to_string(x)
                .unwrap_or_default()
                .contains("GATED")
        }));
        let m = crate::apply::migration_for(&step, &Seen::default()).expect("a migration");
        assert_eq!(m.old_tag, None);
        let c = Account::new(ACCOUNT)
            .upload_worker_migrating(
                "worker-a",
                "index.js",
                "2026-11-01",
                &b,
                KEEP_SECRETS,
                Some(&m),
                None,
                None,
                vec![],
            )
            .expect("an upload");
        let Body::Multipart(parts) = &c.request.body else {
            panic!("multipart");
        };
        let meta: serde_json::Value = serde_json::from_slice(&parts[0].bytes).expect("json");
        assert_eq!(
            meta["migrations"],
            json!({"new_tag": "v1", "new_sqlite_classes": ["Executor"]})
        );
        // Already at the tag: bound, not migrated again.
        let at: Step = serde_json::from_value(json!({
            "step": "upload_worker", "name": "worker-a", "module": "v1:00", "routes": "v1:00",
            "replaces": true, "executor": {"class": "Executor", "tag": "v1", "migrate": false}
        }))
        .expect("a step");
        assert!(crate::apply::migration_for(&at, &Seen::default()).is_none());
        assert!(crate::apply::bindings_for(&settings, &at, None).len() == 4);
    }

    #[test]
    fn the_content_bucket_and_the_importer_object_are_bound_and_migrated_once() {
        let settings = pigeon_spaces::host::HostSettings::parse(
            pigeon_spaces::host::PATH,
            r#"
runtime = "0.2.0"
console = true
compatibility_date = "2026-11-01"

[buckets]
site = "a-site"
data = "a-data"
audit = "a-data-audit"
content = "a-content"
"#,
        )
        .expect("settings");
        let step = |migrate: (bool, bool)| -> Step {
            serde_json::from_value(json!({
                "step": "upload_worker", "name": "worker-a", "module": "v1:00", "routes": "v1:00",
                "buckets": ["a-site"], "replaces": false,
                "executor": {"class": "Executor", "tag": "v1", "migrate": migrate.0},
                "importer": {"class": "Importer", "tag": "v2", "migrate": migrate.1}
            }))
            .expect("a step")
        };
        let fresh = step((true, true));
        let b = crate::apply::bindings_for(&settings, &fresh, None);
        assert_eq!(
            serde_json::to_value(&b).expect("json"),
            json!([
                {"type": "r2_bucket", "name": "SITE", "bucket_name": "a-site"},
                {"type": "r2_bucket", "name": "DATA", "bucket_name": "a-data"},
                {"type": "r2_bucket", "name": "AUDIT", "bucket_name": "a-data-audit"},
                {"type": "r2_bucket", "name": "CONTENT", "bucket_name": "a-content"},
                {"type": "durable_object_namespace", "name": "EXECUTOR", "class_name": "Executor"},
                {"type": "durable_object_namespace", "name": "IMPORTER", "class_name": "Importer"}
            ])
        );
        // From nothing: both classes, in one migration to v2.
        let m = crate::apply::migration_for(&fresh, &Seen::default()).expect("a migration");
        assert_eq!(
            (
                m.old_tag.as_deref(),
                m.new_tag.as_str(),
                m.new_sqlite_classes.clone()
            ),
            (
                None,
                "v2",
                vec!["Executor".to_owned(), "Importer".to_owned()]
            )
        );
        // At v1: the importer's alone, from v1.
        let mut seen = Seen::default();
        seen.workers.push(pigeon_spaces_plan::account::SeenWorker {
            name: "worker-a".into(),
            workers_dev: false,
            migration_tag: Some("v1".into()),
        });
        let m = crate::apply::migration_for(&step((false, true)), &seen).expect("a migration");
        let c = Account::new(ACCOUNT)
            .upload_worker_migrating(
                "worker-a",
                "index.js",
                "2026-11-01",
                &b,
                KEEP_SECRETS,
                Some(&m),
                None,
                None,
                vec![],
            )
            .expect("an upload");
        let Body::Multipart(parts) = &c.request.body else {
            panic!("multipart");
        };
        let meta: serde_json::Value = serde_json::from_slice(&parts[0].bytes).expect("json");
        assert_eq!(
            meta["migrations"],
            json!({"old_tag": "v1", "new_tag": "v2", "new_sqlite_classes": ["Importer"]})
        );
        // At v2: bound, not migrated again.
        assert!(crate::apply::migration_for(&step((false, false)), &seen).is_none());
    }

    #[test]
    fn without_a_content_bucket_the_importer_is_bound_and_no_fifth_bucket() {
        // plan.md, B10: the imports go into `DATA`; nothing is bound as `CONTENT`.
        let settings = pigeon_spaces::host::HostSettings::parse(
            pigeon_spaces::host::PATH,
            r#"
runtime = "0.2.0"
console = true
compatibility_date = "2026-11-01"

[buckets]
site = "a-site"
data = "a-data"
audit = "a-data-audit"
"#,
        )
        .expect("settings");
        let step: Step = serde_json::from_value(json!({
            "step": "upload_worker", "name": "worker-a", "module": "v1:00", "routes": "v1:00",
            "buckets": ["a-site"], "replaces": false,
            "executor": {"class": "Executor", "tag": "v1", "migrate": true},
            "importer": {"class": "Importer", "tag": "v2", "migrate": true}
        }))
        .expect("a step");
        let b = crate::apply::bindings_for(&settings, &step, None);
        assert_eq!(
            serde_json::to_value(&b).expect("json"),
            json!([
                {"type": "r2_bucket", "name": "SITE", "bucket_name": "a-site"},
                {"type": "r2_bucket", "name": "DATA", "bucket_name": "a-data"},
                {"type": "r2_bucket", "name": "AUDIT", "bucket_name": "a-data-audit"},
                {"type": "durable_object_namespace", "name": "EXECUTOR", "class_name": "Executor"},
                {"type": "durable_object_namespace", "name": "IMPORTER", "class_name": "Importer"}
            ])
        );
    }

    #[test]
    fn a_bucket_is_locked_by_one_rule_and_read_back() {
        let step: Step = serde_json::from_value(json!({
            "step": "lock_bucket", "name": "a-data-audit", "replaces": false
        }))
        .expect("a step");
        let c = calls(
            &Account::new(ACCOUNT),
            &Seen::default(),
            &Ids::default(),
            &step,
        )
        .expect("calls");
        assert_eq!(
            paths(&c),
            [format!(
                "Put /accounts/{ACCOUNT}/r2/buckets/a-data-audit/lock"
            )]
        );
        let Body::Json(body) = &c[0].request.body else {
            panic!("json");
        };
        assert_eq!(
            body,
            &json!({"rules": [{"id": "pigeon", "enabled": true, "condition": {"type": "Indefinite"}}]})
        );
        let year = Account::new(ACCOUNT).lock_bucket("a-data-audit", Some(365));
        let Body::Json(body) = &year.request.body else {
            panic!("json");
        };
        assert_eq!(
            body["rules"][0]["condition"],
            json!({"type": "Age", "maxAgeSeconds": 31_536_000})
        );
        // Read back: the longest rule over every key holds; a prefix rule or a disabled one
        // does not lock the bucket.
        let rules = |v: serde_json::Value| -> Vec<LockRule> {
            (Account::new(ACCOUNT).bucket_lock("a").read)(&ok(json!({"rules": v}))).expect("rules")
        };
        let mut r = crate::seen::Reading::new(ACCOUNT, None);
        r.lock("a", rules(json!([
            {"id": "x", "enabled": true, "prefix": "logs/", "condition": {"type": "Indefinite"}},
            {"id": "y", "enabled": false, "condition": {"type": "Indefinite"}},
            {"id": "z", "enabled": true, "condition": {"type": "Age", "maxAgeSeconds": 864_000}}
        ])));
        r.lock("b", rules(json!([])));
        let l = &r.account.locks;
        assert_eq!((l[0].locked, l[0].retention_days), (true, Some(10)));
        assert!(!l[1].locked);
        assert_eq!(r.account.state("lock:a"), "10 days");
        assert_eq!(r.account.state("lock:b"), "none");
    }

    /// S5, S2: the buckets a space imports from are bound as `IMPORTED_<n>` in the step's order,
    /// beside the buckets by role, never as one of theirs (never served); a Worker with an
    /// importer asks for five minutes of CPU an invocation.
    #[test]
    fn imported_buckets_are_bound_apart_and_the_importer_gets_its_cpu() {
        let settings = pigeon_spaces::host::HostSettings::parse(
            pigeon_spaces::host::PATH,
            r#"
runtime = "0.16.0"
console = true
compatibility_date = "2026-11-01"

[buckets]
site = "a-site"
data = "a-data"
audit = "a-data-audit"
imported = ["a-old-archive"]
"#,
        )
        .expect("settings");
        let step: Step = serde_json::from_value(json!({
            "step": "upload_worker", "name": "worker-a", "module": "v1:00", "routes": "v1:00",
            "buckets": ["a-site"], "replaces": true,
            "executor": {"class": "Executor", "tag": "v1", "migrate": false},
            "importer": {"class": "Importer", "tag": "v2", "migrate": false},
            "imported": ["a-old-archive"]
        }))
        .expect("a step");
        let b =
            serde_json::to_value(crate::apply::bindings_for(&settings, &step, None)).expect("json");
        let imported: Vec<&serde_json::Value> = b
            .as_array()
            .unwrap()
            .iter()
            .filter(|x| x["bucket_name"] == "a-old-archive")
            .collect();
        assert_eq!(
            imported,
            [&json!({"type": "r2_bucket", "name": "IMPORTED_0", "bucket_name": "a-old-archive"})]
        );
        assert_eq!(crate::apply::cpu_ms_for(&step), Some(300_000));
        let c = Account::new(ACCOUNT)
            .upload_worker_migrating(
                "worker-a",
                "index.js",
                "2026-11-01",
                &[],
                KEEP_SECRETS,
                None,
                None,
                crate::apply::cpu_ms_for(&step),
                vec![],
            )
            .expect("an upload");
        let Body::Multipart(parts) = &c.request.body else {
            panic!("multipart");
        };
        let meta: serde_json::Value = serde_json::from_slice(&parts[0].bytes).expect("json");
        assert_eq!(meta["limits"], json!({"cpu_ms": 300_000}));
        let plain: Step = serde_json::from_value(json!({
            "step": "upload_worker", "name": "worker-a", "module": "v1:00", "routes": "v1:00",
            "replaces": true
        }))
        .expect("a step");
        assert_eq!(crate::apply::cpu_ms_for(&plain), None);
    }

    /// 0.18.0: a hydrating space's content bucket gets pigeon's two tidy rules beside the
    /// owner's, which are written back exactly as read (fields pigeon does not know kept), and
    /// an older pigeon tidy rule is replaced; read back, the bucket is `tidy`, and a rule of
    /// the same id that differs is not.
    #[test]
    fn a_content_bucket_is_tidied_beside_the_owner_s_rules() {
        let owner = json!({
            "id": "Default Multipart Abort Rule", "enabled": true, "conditions": {"prefix": ""},
            "abortMultipartUploadsTransition": {"condition": {"type": "Age", "maxAge": 604_800}},
            "storageClassTransitions": [{"condition": {"type": "Age", "maxAge": 2_592_000},
                                         "storageClass": "InfrequentAccess"}]
        });
        let old = json!({
            "id": "pigeon-delete-stages", "enabled": true, "conditions": {"prefix": "ingest/stage/"},
            "deleteObjectsTransition": {"condition": {"type": "Age", "maxAge": 86_400}}
        });
        let raw = |v: serde_json::Value| -> Vec<serde_json::Value> {
            (Account::new(ACCOUNT).bucket_lifecycle_raw("a").read)(&ok(json!({"rules": v})))
                .expect("rules")
        };
        let mut r = crate::seen::Reading::new(ACCOUNT, None);
        r.buckets(vec!["home-a-data".into()]);
        r.tidy_lifecycle("home-a-data", raw(json!([owner.clone(), old])));
        assert_eq!(r.account.state("tidy:home-a-data"), "none");
        let step: Step =
            serde_json::from_value(json!({"step": "tidy_bucket", "name": "home-a-data"}))
                .expect("a step");
        assert_eq!(step.effects(), [pigeon_kit::declare::Effect::Delete]);
        let c = calls(&Account::new(ACCOUNT), &r.account, &Ids::default(), &step).expect("calls");
        assert_eq!(
            paths(&c),
            [format!(
                "Put /accounts/{ACCOUNT}/r2/buckets/home-a-data/lifecycle"
            )]
        );
        let Body::Json(body) = &c[0].request.body else {
            panic!("json");
        };
        assert_eq!(
            body,
            &json!({"rules": [
                owner,
                {"id": "pigeon-abort-unfinished-uploads", "enabled": true,
                 "conditions": {"prefix": ""},
                 "abortMultipartUploadsTransition": {"condition": {"type": "Age", "maxAge": 259_200}}},
                {"id": "pigeon-delete-stages", "enabled": true,
                 "conditions": {"prefix": "ingest/stage/"},
                 "deleteObjectsTransition": {"condition": {"type": "Age", "maxAge": 259_200}}}
            ]})
        );
        let mut again = crate::seen::Reading::new(ACCOUNT, None);
        again.buckets(vec!["home-a-data".into()]);
        again.tidy_lifecycle("home-a-data", raw(body["rules"].clone()));
        assert_eq!(again.account.state("tidy:home-a-data"), "tidy");
        assert_eq!(again.account.state("tidy:home-a-other"), "absent");
        assert_eq!(
            again.account.lifecycles[0].others.len(),
            1,
            "the owner's alone"
        );
    }

    /// S5: an imported bucket being removed gets one lifecycle rule expiring every object
    /// after a day, read back as `expire`; then the bucket is deleted (gone already is done).
    #[test]
    fn an_imported_bucket_expires_then_is_deleted() {
        let step: Step =
            serde_json::from_value(json!({"step": "expire_bucket", "name": "a-old-archive"}))
                .expect("a step");
        let c = calls(
            &Account::new(ACCOUNT),
            &Seen::default(),
            &Ids::default(),
            &step,
        )
        .expect("calls");
        assert_eq!(
            paths(&c),
            [format!(
                "Put /accounts/{ACCOUNT}/r2/buckets/a-old-archive/lifecycle"
            )]
        );
        let Body::Json(body) = &c[0].request.body else {
            panic!("json");
        };
        assert_eq!(
            body,
            &json!({"rules": [{
                "id": "pigeon-expire", "enabled": true, "conditions": {"prefix": ""},
                "deleteObjectsTransition": {"condition": {"type": "Age", "maxAge": 86_400}}
            }]})
        );
        let rules = |v: serde_json::Value| -> Vec<LifecycleRule> {
            (Account::new(ACCOUNT).bucket_lifecycle("a").read)(&ok(json!({"rules": v})))
                .expect("rules")
        };
        let mut r = crate::seen::Reading::new(ACCOUNT, None);
        r.buckets(vec!["a".into(), "b".into()]);
        r.lifecycle("a", &rules(body["rules"].clone()));
        r.lifecycle(
            "b",
            &rules(json!([
                {"id": "x", "enabled": true, "conditions": {"prefix": "logs/"},
                 "deleteObjectsTransition": {"condition": {"type": "Age", "maxAge": 86_400}}}
            ])),
        );
        assert_eq!(r.account.state("lifecycle:a"), "expire");
        assert_eq!(r.account.state("lifecycle:b"), "none");
        assert_eq!(r.account.state("lifecycle:c"), "absent");

        let step: Step =
            serde_json::from_value(json!({"step": "delete_bucket", "name": "a-old-archive"}))
                .expect("a step");
        let c = calls(
            &Account::new(ACCOUNT),
            &Seen::default(),
            &Ids::default(),
            &step,
        )
        .expect("calls");
        assert_eq!(
            paths(&c),
            [format!(
                "Delete /accounts/{ACCOUNT}/r2/buckets/a-old-archive"
            )]
        );
    }
}
