//! Reads under a read grant (`buckets.read`, plan.md Q), on the console's fakes: no grant, a
//! grant for another key, a denied prefix and a revoked grant are each refused; the day's
//! limits hold; a listing hides what no grant reads; a zip's directory is counted from its
//! ranges; and a grant proposed, approved with the passkey and run is kept once.

use pigeon_buckets_read::{
    Action, DEFAULT_MINUTES, Grant, HOUR_MS, Limits, Named, Role, Terms, codes, day_of,
};
use pigeon_kit::address::Address;
use pigeon_kit::change::Subject;
use pigeon_runtime_transport::buckets::{
    BYTES_PATH, GRANTS_PATH, HEAD_PATH, LIST_PATH, REVOKE_PATH, ZIP_PATH,
};

use super::super::reads::{self, KeptGrant, KeptUsage, grant_key, usage_key};
use super::writes::{Owner, at_min, json_of, propose};
use super::*;

const KEY: &str = "cli";
const IMPORTED: &str = "photos-a";

fn terms(grant: &str, key: &str) -> Terms {
    Terms {
        space: "rough-pear".into(),
        grant: grant.into(),
        key: key.into(),
        buckets: vec![Named::Role(Role::Imported)],
        prefixes: Vec::new(),
        actions: vec![Action::List, Action::Head, Action::Zip, Action::Bytes],
        minutes: DEFAULT_MINUTES,
        limits: Limits::default(),
    }
}

/// Keeps `terms` as the executor would once approved, at [`NOW`].
fn keep(site: &Memory, terms: Terms) {
    let id = terms.grant.clone();
    let k = KeptGrant {
        grant: Grant::approved(terms, "p-1", "owner", NOW),
        key: format!("p-1/{id}/0"),
    };
    block(put_json(site, &grant_key(&id), &k)).unwrap();
}

fn put(store: &Memory, key: &str, bytes: &[u8]) {
    block(store.put(key, bytes.to_vec(), "application/octet-stream", None)).unwrap();
}

/// Asks `path` with `body` as proposer key `id`, at `env`.
fn ask(
    console: &Console<'_, Memory, Api>,
    id: &str,
    path: &str,
    body: Value,
    env: &Env,
) -> (u16, Value) {
    let body = serde_json::to_vec(&body).unwrap();
    json_of(block(console.route(
        &Who::Proposer { id: id.into() },
        &proposer_post(path, &body),
        env,
    )))
}

fn head(console: &Console<'_, Memory, Api>, id: &str, key: &str) -> (u16, Value) {
    ask(
        console,
        id,
        HEAD_PATH,
        json!({"bucket": IMPORTED, "key": key}),
        &env(),
    )
}

#[test]
fn a_read_needs_a_standing_grant_for_its_own_key() {
    let cfg = config();
    let (site, mail, api, photos) = (
        Memory::default(),
        Memory::default(),
        Api::default(),
        Memory::default(),
    );
    put(&photos, "2019/a.jpg", b"jpeg");
    let console = Console {
        imported: vec![(IMPORTED.into(), &photos)],
        ..Console::new(&cfg, &site, &mail, &api)
    };

    // No grant: refused.
    let (status, answer) = head(&console, KEY, "2019/a.jpg");
    assert_eq!(status, 403, "{answer}");
    assert_eq!(answer["code"], json!(codes::NO_GRANT));

    // A grant for another key reads nothing for this one.
    keep(&site, terms("read-other", "a2f2545dfc56"));
    let (status, answer) = head(&console, KEY, "2019/a.jpg");
    assert_eq!(status, 403, "{answer}");
    assert_eq!(answer["code"], json!(codes::NO_GRANT));
    let (status, answer) = head(&console, "a2f2545dfc56", "2019/a.jpg");
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["object"]["size"], 4);

    // Its own grant: read; a bucket the Worker does not bind is not.
    keep(&site, terms("read-1", KEY));
    let (status, answer) = head(&console, KEY, "2019/a.jpg");
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["object"]["key"], "2019/a.jpg");
    let (status, answer) = ask(
        &console,
        KEY,
        HEAD_PATH,
        json!({"bucket": "elsewhere", "key": "a"}),
        &env(),
    );
    assert_eq!(status, 404, "{answer}");
    assert_eq!(answer["code"], json!(codes::UNBOUND));

    // An action the grant does not name is refused.
    let mut narrow = terms("read-2", "narrow-key");
    narrow.actions = vec![Action::List];
    keep(&site, narrow);
    let (status, answer) = head(&console, "narrow-key", "2019/a.jpg");
    assert_eq!(status, 403, "{answer}");
    assert_eq!(answer["code"], json!(codes::NOT_GRANTED));

    // Once its minutes have passed, it reads nothing.
    let later = Env {
        now_ms: NOW + DEFAULT_MINUTES as i64 * 60_000 + 1,
        entropy: [3; 32],
    };
    let (status, _) = ask(
        &console,
        KEY,
        HEAD_PATH,
        json!({"bucket": IMPORTED, "key": "2019/a.jpg"}),
        &later,
    );
    assert_eq!(status, 403);
}

#[test]
fn the_deny_list_holds_even_for_a_grant_that_names_it() {
    let cfg = config();
    let (site, mail, api, photos) = (
        Memory::default(),
        Memory::default(),
        Api::default(),
        Memory::default(),
    );
    for k in [
        "2019/a.jpg",
        "_pigeon/ledger.json",
        "_private/notes.txt",
        "_pigeon/console/reads/grants/x.json",
    ] {
        put(&photos, k, b"x");
    }
    let console = Console {
        imported: vec![(IMPORTED.into(), &photos)],
        ..Console::new(&cfg, &site, &mail, &api)
    };
    let mut t = terms("read-1", KEY);
    t.prefixes = vec!["2019/".into(), "_private/".into()];
    // A grant naming a denied prefix does not check; kept anyway, as an older one might be.
    assert!(!t.check().is_empty());
    keep(&site, t);

    for key in ["_pigeon/ledger.json", "_private/notes.txt"] {
        let (status, answer) = head(&console, KEY, key);
        assert_eq!(status, 403, "{key}: {answer}");
        assert_eq!(answer["code"], json!(codes::DENIED), "{key}");
        let (status, answer) = ask(
            &console,
            KEY,
            BYTES_PATH,
            json!({"bucket": IMPORTED, "key": key, "offset": 0, "length": 1}),
            &env(),
        );
        assert_eq!(status, 403, "{key}: {answer}");
        assert_eq!(answer["code"], json!(codes::DENIED), "{key}");
    }
    let (status, answer) = ask(
        &console,
        KEY,
        LIST_PATH,
        json!({"bucket": IMPORTED, "prefix": "_pigeon/"}),
        &env(),
    );
    assert_eq!(status, 403, "{answer}");

    // A listing of the whole bucket is a prefix no grant names here; of 2019/, it reads.
    let (status, answer) = ask(
        &console,
        KEY,
        LIST_PATH,
        json!({"bucket": IMPORTED, "prefix": "2019/"}),
        &env(),
    );
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["objects"][0]["key"], "2019/a.jpg");
    assert!(
        answer.get("hidden").is_none(),
        "none hidden is not said: {answer}"
    );
}

#[test]
fn a_listing_hides_what_no_grant_reads() {
    let cfg = config();
    let (site, mail, api, photos) = (
        Memory::default(),
        Memory::default(),
        Api::default(),
        Memory::default(),
    );
    for k in ["a.jpg", "_pigeon/ledger.json", "_private/n.txt", "b/c.jpg"] {
        put(&photos, k, b"x");
    }
    let console = Console {
        imported: vec![(IMPORTED.into(), &photos)],
        ..Console::new(&cfg, &site, &mail, &api)
    };
    keep(&site, terms("read-1", KEY));
    let (status, answer) = ask(
        &console,
        KEY,
        LIST_PATH,
        json!({"bucket": IMPORTED, "prefix": ""}),
        &env(),
    );
    assert_eq!(status, 200, "{answer}");
    let keys: Vec<&str> = answer["objects"]
        .as_array()
        .unwrap()
        .iter()
        .map(|o| o["key"].as_str().unwrap())
        .collect();
    assert_eq!(keys, vec!["a.jpg", "b/c.jpg"]);
    assert_eq!(answer["hidden"], 2);

    let (status, answer) = ask(
        &console,
        KEY,
        LIST_PATH,
        json!({"bucket": IMPORTED, "prefix": "", "delimiter": "/"}),
        &env(),
    );
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["prefixes"], json!(["b/"]));
    assert_eq!(answer["hidden"], 2);
}

#[test]
fn a_revoked_grant_is_refused_at_once_and_revoked_once() {
    let cfg = config();
    let (site, mail, api, photos, audit) = (
        Memory::default(),
        Memory::default(),
        Api::default(),
        Memory::default(),
        Memory::default(),
    );
    put(&photos, "a.jpg", b"jpeg");
    let console = Console {
        imported: vec![(IMPORTED.into(), &photos)],
        audit: Some(&audit),
        ..Console::new(&cfg, &site, &mail, &api)
    };
    keep(&site, terms("read-1", "agent-key"));
    assert_eq!(head(&console, "agent-key", "a.jpg").0, 200);

    // Another proposer key of the space may revoke it: it only narrows.
    let (status, answer) = ask(
        &console,
        KEY,
        REVOKE_PATH,
        json!({"grant": "read-1"}),
        &env(),
    );
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["revoked"], true);
    assert_eq!(answer["state"], "revoked");
    let (status, answer) = head(&console, "agent-key", "a.jpg");
    assert_eq!(status, 403, "{answer}");
    assert_eq!(answer["code"], json!(codes::NO_GRANT));

    // Again: said, not done twice; one record.
    let (status, answer) = ask(
        &console,
        KEY,
        REVOKE_PATH,
        json!({"grant": "read-1"}),
        &env(),
    );
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["revoked"], false);
    assert_eq!(audit.objects.borrow().len(), 1);
    // No such grant.
    let (status, _) = ask(
        &console,
        KEY,
        REVOKE_PATH,
        json!({"grant": "read-9"}),
        &env(),
    );
    assert_eq!(status, 404);

    // The grants as Settings shows them.
    let mut req = proposer_post(GRANTS_PATH, b"");
    req.method = "GET";
    let (status, answer) = json_of(block(console.route(
        &Who::Proposer { id: KEY.into() },
        &req,
        &env(),
    )));
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["grants"][0]["state"], "revoked");
    assert_eq!(answer["grants"][0]["grant"]["revoked_by"], KEY);
}

#[test]
fn the_day_s_limits_hold_and_its_hours_go_on_the_record() {
    let cfg = config();
    let (site, mail, api, photos, audit) = (
        Memory::default(),
        Memory::default(),
        Api::default(),
        Memory::default(),
        Memory::default(),
    );
    put(&photos, "a.jpg", b"0123456789");
    let console = Console {
        imported: vec![(IMPORTED.into(), &photos)],
        audit: Some(&audit),
        ..Console::new(&cfg, &site, &mail, &api)
    };
    let mut t = terms("read-1", KEY);
    t.limits.heads = 2;
    t.limits.bytes = 8;
    keep(&site, t);

    assert_eq!(head(&console, KEY, "a.jpg").0, 200);
    assert_eq!(head(&console, KEY, "a.jpg").0, 200);
    let (status, answer) = head(&console, KEY, "a.jpg");
    assert_eq!(status, 429, "{answer}");
    assert_eq!(answer["code"], json!(codes::LIMIT));

    let read = |offset: u64, length: u64, env: &Env| {
        ask(
            &console,
            KEY,
            BYTES_PATH,
            json!({"bucket": IMPORTED, "key": "a.jpg", "offset": offset, "length": length}),
            env,
        )
    };
    let (status, answer) = read(2, 5, &env());
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["base64"], "MjM0NTY=");
    assert_eq!(answer["size"], 10);
    let (status, answer) = read(0, 5, &env());
    assert_eq!(status, 429, "{answer}");
    let (status, answer) = read(0, 2 * 1024 * 1024, &env());
    assert_eq!(status, 400, "{answer}");
    assert_eq!(answer["code"], json!(codes::TOO_LARGE));

    let (u, _) = block(get_json::<_, KeptUsage>(
        &site,
        &usage_key(day_of(NOW), "read-1"),
    ))
    .unwrap()
    .unwrap();
    assert_eq!((u.usage.counts.heads, u.usage.counts.bytes), (2, 5));
    assert!(audit.objects.borrow().is_empty(), "the hour is not over");

    // The next hour's first read puts the last hour on the record, once.
    let next = Env {
        now_ms: NOW + HOUR_MS,
        entropy: [4; 32],
    };
    assert_eq!(read(0, 1, &next).0, 200);
    assert_eq!(audit.objects.borrow().len(), 1);
    assert_eq!(read(1, 1, &next).0, 200);
    assert_eq!(audit.objects.borrow().len(), 1);
    let hours = block(reads::hours(&site, NOW + HOUR_MS)).unwrap();
    assert!(
        hours
            .iter()
            .any(|h| h.grant == "read-1" && h.hour.counts.heads == 2),
        "{hours:?}"
    );

    // Past activity shows each hour's reads; Settings › Grants the grant, with Revoke and
    // what it read today.
    let owner = Who::Owner(owner_session());
    let view = |path: &str| -> String {
        match block(console.route(&owner, &owner_get(&cfg, path, ""), &next)) {
            Some(Reply::Json { body, .. }) => body["html"].as_str().unwrap_or("").to_owned(),
            other => panic!("{path}: {other:?}"),
        }
    };
    let past = view("/_pigeon/console/view/past?page=1");
    assert!(past.contains("data-kind=\"reads\""), "{past}");
    assert!(
        past.contains("Key <code>cli</code> read the metadata of 2 objects and read 5 B from <code>photos-a</code>"),
        "{past}"
    );
    let settings = view(super::super::grants::SETTINGS_GRANTS);
    assert!(
        settings.contains("Read grant <code>read-1</code>"),
        "{settings}"
    );
    assert!(
        settings.contains("data-read-revoke=\"read-1\""),
        "{settings}"
    );
    assert!(
        settings.contains("Today: read the metadata of 2 objects and read 7 B"),
        "{settings}"
    );

    // The owner's session revokes it, as its own.
    let body = serde_json::to_vec(&json!({"grant": "read-1"})).unwrap();
    let (status, answer) = json_of(block(console.route(
        &owner,
        &post(&cfg, REVOKE_PATH, &body),
        &next,
    )));
    assert_eq!(status, 200, "{answer}");
    assert_eq!(read(0, 1, &next).0, 403);
    assert!(!view(super::super::grants::SETTINGS_GRANTS).contains("data-read-revoke"));
}

#[test]
fn a_zip_s_directory_is_counted_from_its_ranges() {
    let cfg = config();
    let (site, mail, api, photos) = (
        Memory::default(),
        Memory::default(),
        Api::default(),
        Memory::default(),
    );
    let zip = pigeon_content_archive::zip::stored(&[
        ("a.txt", b"hello"),
        ("dir/b.txt", b"world!"),
        ("inner.zip", b"PK\x05\x06"),
    ]);
    put(&photos, "box/one.zip", &zip);
    put(&photos, "box/not.zip", b"just some bytes, not a zip at all");
    let console = Console {
        imported: vec![(IMPORTED.into(), &photos)],
        ..Console::new(&cfg, &site, &mail, &api)
    };
    keep(&site, terms("read-1", KEY));
    let (status, c) = ask(
        &console,
        KEY,
        ZIP_PATH,
        json!({"bucket": IMPORTED, "key": "box/one.zip"}),
        &env(),
    );
    assert_eq!(status, 200, "{c}");
    assert_eq!(c["entries"], 3);
    assert_eq!(c["files"], 3);
    assert_eq!(c["nested_zips"], 1);
    assert_eq!(c["size"], zip.len());
    assert_eq!(c["hydrate"]["opened"], true, "{c}");

    let (status, answer) = ask(
        &console,
        KEY,
        ZIP_PATH,
        json!({"bucket": IMPORTED, "key": "box/not.zip"}),
        &env(),
    );
    assert_eq!(status, 422, "{answer}");
    assert_eq!(answer["code"], json!(codes::NOT_A_ZIP));
}

fn grant_subject(t: &Terms) -> Subject {
    Subject::typed(Address::new(&t.space, "buckets.read", "grant"), t).unwrap()
}

/// The grant as a capability write: proposed by a key, approved with the owner's passkey,
/// run by the executor and kept once; then the key reads.
#[test]
fn a_grant_proposed_and_approved_is_kept_and_read_under() {
    let cfg = config();
    let (site, mail, api, photos) = (
        Memory::default(),
        Memory::default(),
        Api::default(),
        Memory::default(),
    );
    put(&photos, "a.jpg", b"jpeg");
    let console = Console {
        imported: vec![(IMPORTED.into(), &photos)],
        ..Console::new(&cfg, &site, &mail, &api)
    };
    let owner = Owner::enrol(&site);
    let t = terms("read-7", KEY);

    let (status, answer) = propose(&console, grant_subject(&t));
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["write"], "buckets.read.grant");
    let id = answer["id"].as_str().unwrap().to_owned();
    // Its card says what it reads, in words, after what it creates.
    let p = super::writes::kept(&site, &id);
    assert!(
        p.lines.iter().zip(&p.kinds).any(|(l, k)| k == "grant"
            && l == "proposer key cli may list, head, zip, bytes in the imported buckets"),
        "{:?}",
        p.lines
    );
    // Proposed is not granted.
    assert_eq!(head(&console, KEY, "a.jpg").0, 403);

    let (status, answer) = owner.approve(&console, &id, 1, &env());
    assert_eq!(status, 200, "{answer}");
    let said = block(console.alarm(&at_min(1), std::slice::from_ref(&id)));
    assert!(
        said.iter().any(|l| l == &format!("proposal {id}: Applied")),
        "{said:?}"
    );
    let (k, _) = block(get_json::<_, KeptGrant>(&site, &grant_key("read-7")))
        .unwrap()
        .unwrap();
    assert_eq!(k.grant.terms, t);
    assert_eq!(k.grant.proposal, id);
    assert_eq!(k.grant.approved_by, "owner");
    assert_eq!(head(&console, KEY, "a.jpg").0, 200);

    // A grant for another space does not check.
    let mut elsewhere = terms("read-8", KEY);
    elsewhere.space = "home-b".into();
    let (status, answer) = propose(
        &console,
        Subject::typed(
            Address::new("rough-pear", "buckets.read", "grant"),
            &elsewhere,
        )
        .unwrap(),
    );
    assert_ne!(status, 200, "{answer}");
}

/// A content blob of `original` marked dehydrated in `site`,
/// and (`copied`) its lighter copy `copy` in `content` with its record. The original's key and
/// the copy's.
fn dehydrated(
    site: &Memory,
    content: &Memory,
    original: &[u8],
    copy: Option<&[u8]>,
) -> (String, String) {
    use pigeon_content_renditions::{Blob, Outcome, RecipeRef, Record as Made, Verified};
    let sha = sha256_hex(original);
    let key = pigeon_content::blob_key(&sha).unwrap();
    let gone = crate::dehydrate::Dehydrated {
        sha256: sha.clone(),
        state: "purged".into(),
        approval: "p-1".into(),
        location: None,
        at_ms: NOW,
    };
    block(put_json(
        site,
        &crate::dehydrate::dehydrated_key(&key),
        &gone,
    ))
    .unwrap();
    let Some(copy) = copy else {
        return (key, String::new());
    };
    let made = Made::new(
        Blob {
            sha256: sha,
            size: original.len() as u64,
            mime: "video/quicktime".into(),
        },
        RecipeRef {
            name: "video-h264-1080".into(),
            version: 2,
            digest: pigeon_kit::change::Digest::of("media.recipe", &json!({"crf": 21})).to_string(),
        },
        format!("sha256:{}", "1".repeat(64)),
        Outcome::Rendered {
            output: Blob {
                sha256: sha256_hex(copy),
                size: copy.len() as u64,
                mime: "video/mp4".into(),
            },
            verified: Verified {
                decoded: true,
                duration_delta_ms: Some(0),
                similarity: Some(980),
            },
        },
        "run-1",
    )
    .unwrap();
    let at = made.output_key().unwrap().unwrap();
    put(content, &at, copy);
    put(
        content,
        &made.key().unwrap(),
        made.text().unwrap().as_bytes(),
    );
    (key, at)
}

#[test]
fn a_dehydrated_original_is_shown_by_its_lighter_copy() {
    let (record, settings) = by_role();
    let cfg = config_of(&record, &settings);
    let bucket = cfg.settings.content_bucket().unwrap().to_owned();
    let (site, mail, api, content) = (
        Memory::default(),
        Memory::default(),
        Api::default(),
        Memory::default(),
    );
    let console = Console {
        content: Some(&content),
        ..Console::new(&cfg, &site, &mail, &api)
    };
    let mut t = terms("read-1", KEY);
    t.buckets = vec![Named::Role(Role::Content)];
    // The grant reads originals: a copy is read under its original's.
    t.prefixes = vec!["blobs/".into()];
    keep(&site, t);
    let (key, at) = dehydrated(&site, &content, b"the original", Some(b"the copy"));
    let of = |lighter: bool| {
        let mut b = json!({"bucket": bucket, "key": key});
        if lighter {
            b["lighter"] = json!(true);
        }
        b
    };

    // Not asked for, it is named and never given.
    let (status, a) = ask(&console, KEY, HEAD_PATH, of(false), &env());
    assert_eq!(status, 410, "{a}");
    assert_eq!(a["dehydrated"], true);
    assert_eq!(a["lighter"]["key"], json!(at));
    // Asked for, it is given as what it is.
    let (status, a) = ask(&console, KEY, HEAD_PATH, of(true), &env());
    assert_eq!(status, 200, "{a}");
    assert_eq!(a["object"]["key"], json!(at));
    assert_eq!(a["object"]["content_type"], "video/mp4");
    assert_eq!(a["lighter"]["of"], json!(key));
    assert_eq!(a["lighter"]["original_size"], 12);
    let mut b = of(true);
    b["offset"] = json!(4);
    b["length"] = json!(4);
    let (status, a) = ask(&console, KEY, BYTES_PATH, b, &env());
    assert_eq!(status, 200, "{a}");
    assert_eq!((&a["key"], &a["size"]), (&json!(at), &json!(8)));
    assert_eq!(a["base64"], "Y29weQ==");
    assert_eq!(a["lighter"]["sha256"], json!(sha256_hex(b"the copy")));
    // The copy's own key is not one the grant reads.
    let own = json!({"bucket": bucket, "key": at});
    let (status, a) = ask(&console, KEY, HEAD_PATH, own, &env());
    assert_eq!(status, 403, "{a}");

    // A copy cut short is not shown, nor is one of an original that has none.
    put(&content, &at, b"the");
    let (status, a) = ask(&console, KEY, HEAD_PATH, of(true), &env());
    assert_eq!(status, 410, "{a}");
    assert!(a.get("lighter").is_none(), "{a}");
    let (none, _) = dehydrated(&site, &content, b"no copy", None);
    let b = json!({"bucket": bucket, "key": none, "lighter": true});
    let (status, _) = ask(&console, KEY, HEAD_PATH, b, &env());
    assert_eq!(status, 410);

    // An original that is there is itself, asked for either way.
    let here = pigeon_content::blob_key(&sha256_hex(b"here")).unwrap();
    put(&content, &here, b"here");
    let b = json!({"bucket": bucket, "key": here, "lighter": true});
    let (status, a) = ask(&console, KEY, HEAD_PATH, b, &env());
    assert_eq!(status, 200, "{a}");
    assert_eq!(a["object"]["key"], json!(here));
    assert!(a.get("lighter").is_none(), "{a}");
}
