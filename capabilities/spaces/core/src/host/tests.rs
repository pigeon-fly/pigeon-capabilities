use super::*;

const BORROWER: &str = r#"
account = "00000000000000000000000000000001"
mail_bucket = "space-mail"
compatibility_date = "2026-11-01"
static_cache = "public, max-age=3600"

[lender]
space = "tenant-a"
name = "rough-pear.example.test"
for = ["site", "mail"]
key = ""

[ledger]
bucket = "space-site"
key = "_pigeon/ledger.json"

[manifest]
bucket = "space-site"
key = "_pigeon/site-manifest.json"

[uploads]
bucket = "space-site"
key = "_pigeon/uploads.json"
"#;

const LENDER: &str = r#"
mail_bucket = "tenant-a-mail"
compatibility_date = "2026-11-01"

[ledger]
bucket = "tenant-a-site"
key = "_pigeon/ledger.json"

[manifest]
bucket = "tenant-a-site"
key = "_pigeon/site-manifest.json"

[uploads]
bucket = "tenant-a-site"
key = "_pigeon/uploads.json"

[leases]
bucket = "tenant-a-site"
key = "_pigeon/leases.json"

[lend_key]
bucket = "tenant-a-site"
key = "_pigeon/lend-key.pub"

[lend."rough-pear"]
origin = "https://space.example-sub.workers.dev"
forward_to = "${FORWARD_TO}"
"#;

#[test]
fn both_old_host_files_read_as_settings() {
    let b = HostSettings::parse(OLD_PATH, BORROWER).expect("borrower");
    assert_eq!(
        b.lenders().first().map(|l| l.space.as_str()),
        Some("tenant-a")
    );
    assert!(b.is_borrower());
    assert_eq!(b.host_name("rough-pear"), "rough-pear");
    assert!(b.console.is_off());
    // Before `[buckets]` there is no data bucket, so no content bucket either.
    assert_eq!((b.content_bucket(), b.content_role()), (None, None));
    let l = HostSettings::parse(OLD_PATH, LENDER).expect("lender");
    assert_eq!(l.static_cache, "public, max-age=3600");
    assert_eq!(l.lend.len(), 1);
    assert!(l.lenders().is_empty());
}

#[test]
fn a_pin_is_whole() {
    // Whether a borrower may lend is its record's question (a zone of its own): spaces.host.
    let mixed = format!("{BORROWER}\n[leases]\nbucket = \"b\"\nkey = \"k\"\n");
    assert!(HostSettings::parse(OLD_PATH, &mixed).is_ok());
    let half = format!("bundle = \"sha256:{}\"\n{BORROWER}", "0".repeat(64));
    assert!(HostSettings::parse(PATH, &half).is_err());
    let bad = format!("runtime = \"0.1.0\"\nbundle = \"sha256:00\"\n{BORROWER}");
    assert!(HostSettings::parse(PATH, &bad).is_err());
    assert!(HostSettings::parse(PATH, "nonsense = 1\n").is_err());
}

const BY_ROLE: &str = r#"
runtime = "0.2.0"
account = "00000000000000000000000000000001"
compatibility_date = "2026-11-01"
console = true

[buckets]
site = "rough-pear-site"
data = "rough-pear-data"
audit = "rough-pear-data-audit"

[audit]

[lender]
space = "tenant-a"
name = "rough-pear.example.test"
for = ["site", "mail"]
key = ""
"#;

#[test]
fn buckets_by_role_keep_the_host_s_objects_in_the_data_bucket() {
    let s = HostSettings::parse(PATH, BY_ROLE).expect("settings");
    let b = s.buckets.as_ref().expect("buckets");
    assert_eq!(s.mail_bucket, "rough-pear-data");
    assert_eq!(s.mail_prefix(), "mail/");
    assert_eq!(
        s.ledger,
        Location {
            bucket: "rough-pear-data".into(),
            key: "_pigeon/ledger.json".into()
        }
    );
    assert_eq!(s.manifest.key, "_pigeon/site-manifest.json");
    assert_eq!(s.uploads.bucket, "rough-pear-data");
    assert_eq!(s.audit, Some(Audit::default()));
    assert_eq!(b.role("rough-pear-site"), Some(Role::Site));
    assert_eq!(s.site_bucket(), Some("rough-pear-site"));
    assert_eq!(
        b.role("rough-pear-data-audit").map(Role::binding),
        Some("AUDIT")
    );
    assert_eq!(b.role("elsewhere"), None);
    // Parsing what a job carries again changes nothing.
    let again: HostSettings = serde_json::from_value(serde_json::to_value(&s).unwrap()).unwrap();
    assert!(!again.check().has_errors());
    assert_eq!(again, s);
}

#[test]
fn the_old_form_has_no_mail_prefix_and_needs_its_locations() {
    let b = HostSettings::parse(OLD_PATH, BORROWER).expect("borrower");
    assert_eq!(b.mail_prefix(), "");
    assert!(b.buckets.is_none());
    let missing = BORROWER.replace("mail_bucket = \"space-mail\"\n", "");
    assert!(HostSettings::parse(OLD_PATH, &missing).is_err());
    let audit = format!("{BORROWER}\n[audit]\n");
    assert!(HostSettings::parse(OLD_PATH, &audit).is_err());
}

#[test]
fn buckets_by_role_refuse_their_old_locations_and_a_bucket_twice() {
    let with_mail = BY_ROLE.replace(
        "console = true",
        "console = true\nmail_bucket = \"space-mail\"",
    );
    assert!(HostSettings::parse(PATH, &with_mail).is_err());
    let with_ledger =
        format!("{BY_ROLE}\n[ledger]\nbucket = \"rough-pear-site\"\nkey = \"l.json\"\n");
    assert!(HostSettings::parse(PATH, &with_ledger).is_err());
    let twice = BY_ROLE.replace("data = \"rough-pear-data\"", "data = \"rough-pear-site\"");
    assert!(HostSettings::parse(PATH, &twice).is_err());
    let bad = BY_ROLE.replace("rough-pear-data-audit", "Rough_Audit");
    assert!(HostSettings::parse(PATH, &bad).is_err());
}

#[test]
fn federation_keeps_the_trust_key_in_the_data_bucket() {
    let s = HostSettings::parse(PATH, &format!("federation = true\n{BY_ROLE}")).expect("settings");
    assert!(s.federation);
    let at = s.trust_key().expect("a trust key location");
    assert_eq!(at.bucket, "rough-pear-data");
    assert_eq!(at.key, TRUST_KEY_PUB);
    let again = HostSettings::parse(PATH, &s.to_toml().expect("toml")).expect("round trip");
    assert_eq!(again, s);

    let off = HostSettings::parse(PATH, BY_ROLE).expect("settings");
    assert!(!off.federation && off.trust_key().is_none());
    assert!(!off.to_toml().expect("toml").contains("federation"));
}

#[test]
fn before_buckets_by_role_the_trust_key_is_kept_beside_the_ledger() {
    let s = HostSettings::parse(PATH, &format!("federation = true\n{BORROWER}")).expect("settings");
    let at = s.trust_key().expect("a trust key location");
    assert_eq!(at.bucket, s.ledger.bucket);
    assert_eq!(at.key, TRUST_KEY_PUB);
}

const APPROVER: &str = "approvers = [\"owner:home-b@platform-b.example.test\"]";

#[test]
fn console_reads_as_true_false_or_headless_and_nothing_else() {
    let with = |c: &str| BY_ROLE.replace("console = true", c);
    let on = HostSettings::parse(PATH, BY_ROLE).expect("on");
    assert_eq!(on.console, ConsoleMode::On);
    assert!(on.runs_executor() && on.serves_console_page() && !on.headless());
    let headless = with(&format!(
        "console = \"headless\"\nfederation = true\n{APPROVER}"
    ));
    let h = HostSettings::parse(PATH, &headless).expect("headless");
    assert_eq!(h.console, ConsoleMode::Headless);
    assert!(h.runs_executor() && h.headless() && !h.serves_console_page());
    assert!(h.executor_object());
    // Written back as it was read.
    let text = h.to_toml().expect("toml");
    assert!(text.contains("console = \"headless\""), "{text}");
    assert_eq!(HostSettings::parse(PATH, &text).expect("round trip"), h);
    let json: HostSettings = serde_json::from_value(serde_json::to_value(&h).unwrap()).unwrap();
    assert_eq!(json, h);
    assert!(on.to_toml().expect("toml").contains("console = true"));

    let off = HostSettings::parse(OLD_PATH, BORROWER).expect("off");
    assert!(!off.runs_executor() && !off.serves_console_page());
    assert!(!off.to_toml().expect("toml").contains("console"));

    for bad in ["console = \"on\"", "console = \"Headless\"", "console = 1"] {
        let e = HostSettings::parse(PATH, &with(bad)).expect_err(bad);
        assert!(e.to_string().contains("\"headless\""), "{bad}: {e}");
    }
}

#[test]
fn a_headless_console_federates_and_has_approvers() {
    let with = |c: &str| BY_ROLE.replace("console = true", c);
    let alone = with("console = \"headless\"");
    let e = HostSettings::parse(PATH, &alone).expect_err("refused");
    assert!(e.to_string().contains("federation = true"), "{e}");
    assert!(e.to_string().contains("nobody can"), "{e}");
    let no_approvers = with("console = \"headless\"\nfederation = true");
    let e = HostSettings::parse(PATH, &no_approvers).expect_err("refused");
    assert!(e.to_string().contains("`approvers`"), "{e}");
    assert!(!e.to_string().contains("federation = true"), "{e}");
}

#[test]
fn a_borrower_on_the_runtime_runs_a_console() {
    let off = BY_ROLE.replace("console = true\n", "");
    let e = HostSettings::parse(PATH, &off).expect_err("refused");
    assert!(e.to_string().contains("serves nothing"), "{e}");
    // An old host's own code ran its console: its file still reads.
    HostSettings::parse(OLD_PATH, BORROWER).expect("old borrower");
    // A lender needs none.
    HostSettings::parse(OLD_PATH, &format!("runtime = \"0.3.0\"\n{LENDER}")).expect("lender");
}

#[test]
fn a_content_bucket_is_optional_and_without_it_the_data_bucket_is_the_content_bucket() {
    let without = HostSettings::parse(PATH, BY_ROLE).expect("settings");
    // B10: the imports go into the data bucket, bound as `DATA`.
    assert_eq!(without.content_bucket(), Some("rough-pear-data"));
    assert_eq!(without.content_role(), Some(Role::Data));
    assert_eq!(without.buckets.as_ref().map(|b| b.all().len()), Some(3));
    assert!(!without.to_toml().expect("toml").contains("content"));

    let with = BY_ROLE.replace(
        "audit = \"rough-pear-data-audit\"",
        "audit = \"rough-pear-data-audit\"\ncontent = \"rough-pear-content\"",
    );
    let s = HostSettings::parse(PATH, &with).expect("settings");
    assert_eq!(s.content_bucket(), Some("rough-pear-content"));
    assert_eq!(s.content_role(), Some(Role::Content));
    let b = s.buckets.as_ref().expect("buckets");
    assert_eq!(b.all().last(), Some(&(Role::Content, "rough-pear-content")));
    assert_eq!(
        b.role("rough-pear-content").map(Role::binding),
        Some("CONTENT")
    );
    // Made beside the others when no site holds it.
    assert!(
        s.host_buckets(["rough-pear-site"])
            .contains(&"rough-pear-content".to_owned())
    );
    // Everything else follows from `data`, as before.
    assert_eq!(s.ledger, without.ledger);
    assert_eq!(s.mail_bucket, without.mail_bucket);
    let again = HostSettings::parse(PATH, &s.to_toml().expect("toml")).expect("round trip");
    assert_eq!(again, s);

    // One bucket, one role; a bucket's name.
    let twice = with.replace("\"rough-pear-content\"", "\"rough-pear-data\"");
    let e = HostSettings::parse(PATH, &twice).expect_err("the data bucket twice");
    assert!(e.to_string().contains("Leave `content` out"), "{e}");
    let site = with.replace("\"rough-pear-content\"", "\"rough-pear-site\"");
    let e = HostSettings::parse(PATH, &site).expect_err("the site bucket twice");
    assert!(e.to_string().contains("twice: one bucket, one role"), "{e}");
    let bad = with.replace("\"rough-pear-content\"", "\"Rough_Content\"");
    assert!(HostSettings::parse(PATH, &bad).is_err());
}

#[test]
fn one_lender_table_reads_and_writes_as_it_was() {
    let b = HostSettings::parse(OLD_PATH, BORROWER).expect("borrower");
    assert_eq!(b.lenders().len(), 1);
    let text = b.to_toml().expect("toml");
    assert!(text.contains("[lender]\n"), "{text}");
    assert!(!text.contains("[[lender]]"), "{text}");
    assert_eq!(HostSettings::parse(PATH, &text).expect("round trip"), b);
    assert_eq!(
        b.lender_for("Rough-Pear.example.test")
            .map(|l| l.space.as_str()),
        Some("tenant-a")
    );
    assert!(b.lender_for("other.example.test").is_none());
}

const TWO_LENDERS: &str = r#"
mail_bucket = "space-mail"
compatibility_date = "2026-11-01"

[ledger]
bucket = "space-site"
key = "_pigeon/ledger.json"

[manifest]
bucket = "space-site"
key = "_pigeon/site-manifest.json"

[uploads]
bucket = "space-site"
key = "_pigeon/uploads.json"

[[lender]]
space = "tenant-a"
name = "rough-pear.example.test"
for = ["site", "mail"]

[[lender]]
space = "tenant-b"
name = "rough-pear.example-b.test"
for = ["site"]
"#;

#[test]
fn lenders_are_a_list_one_per_borrowed_name() {
    let s = HostSettings::parse(PATH, TWO_LENDERS).expect("two lenders");
    assert_eq!(s.lenders().len(), 2);
    assert_eq!(
        s.lender_for("rough-pear.example-b.test")
            .map(|l| l.space.as_str()),
        Some("tenant-b")
    );
    let text = s.to_toml().expect("toml");
    assert!(text.contains("[[lender]]"), "{text}");
    assert_eq!(HostSettings::parse(PATH, &text).expect("round trip"), s);
    let twice = TWO_LENDERS.replace("rough-pear.example-b.test", "rough-pear.example.test");
    assert!(HostSettings::parse(PATH, &twice).is_err());
    let unknown = TWO_LENDERS.replace("for = [\"site\"]\n", "for = [\"site\"]\nnope = 1\n");
    assert!(HostSettings::parse(PATH, &unknown).is_err());
}

#[test]
fn registry_console_name_and_lend_by_full_host() {
    let key = "A".repeat(43);
    let text = format!(
        "console_name = \"rough-pear.example-b.test\"\n{LENDER}\n[registry]\nspace = \"home-a\"\n\
         key = \"{key}\"\n\n[lend.\"rough-pear.example-b.test\"]\n\
         origin = \"https://other.example-sub.workers.dev\"\n"
    );
    let s = HostSettings::parse(PATH, &text).expect("zone lender");
    assert_eq!(
        s.registry.as_ref().map(|r| r.space.as_str()),
        Some("home-a")
    );
    assert_eq!(
        s.lease_host("rough-pear", "example-b.test")
            .map(|h| h.origin.as_str()),
        Some("https://other.example-sub.workers.dev")
    );
    assert_eq!(
        s.lease_host("rough-pear", "example.test")
            .map(|h| h.origin.as_str()),
        Some("https://space.example-sub.workers.dev")
    );
    assert!(s.lease_host("other", "example.test").is_none());
    let again = HostSettings::parse(PATH, &s.to_toml().expect("toml")).expect("round trip");
    assert_eq!(again, s);
    let upper = text.replace("console_name = \"rough-pear", "console_name = \"Rough-pear");
    assert!(HostSettings::parse(PATH, &upper).is_err());
    let bad_key = text.replace(&key, "not a key");
    assert!(HostSettings::parse(PATH, &bad_key).is_err());
    let no_key = text.replace(&format!("key = \"{key}\""), "key = \"\"");
    assert!(HostSettings::parse(PATH, &no_key).is_ok());
    let bad_space = text.replace("space = \"home-a\"", "space = \"Home A\"");
    assert!(HostSettings::parse(PATH, &bad_space).is_err());
}

#[test]
fn the_old_bucket_pair_reads_as_site_for_the_step_onto_this_runtime() {
    let old = BY_ROLE.replace(
        "site = \"rough-pear-site\"",
        "public = \"rough-pear-public-site\"\ngated = \"rough-pear-gated-site\"",
    );
    let s = HostSettings::parse(PATH, &old).expect("the old pair reads");
    let b = s.buckets.as_ref().expect("buckets");
    assert_eq!(b.site, "rough-pear-public-site");
    assert_eq!(
        b.former,
        Some(FormerBuckets {
            public: "rough-pear-public-site".into(),
            gated: Some("rough-pear-gated-site".into()),
        })
    );
    // `public` alone reads the same; `gated` alone is refused, saying what to write.
    let one = BY_ROLE.replace("site = ", "public = ");
    let s = HostSettings::parse(PATH, &one).expect("public alone");
    assert_eq!(s.buckets.as_ref().expect("buckets").site, "rough-pear-site");
    let gated = BY_ROLE.replace("site = ", "gated = ");
    let e = HostSettings::parse(PATH, &gated).expect_err("gated alone");
    assert!(e.to_string().contains("site = \"<space>-site\""), "{e}");
    // The new form has no former pair.
    let new = HostSettings::parse(PATH, BY_ROLE).expect("site");
    assert_eq!(new.buckets.as_ref().expect("buckets").former, None);
    let both = BY_ROLE.replace(
        "site = \"rough-pear-site\"",
        "site = \"rough-pear-site\"\ngated = \"rough-pear-gated-site\"",
    );
    let e = HostSettings::parse(PATH, &both).expect_err("site and gated");
    assert!(e.to_string().contains("one bucket since"), "{e}");
    // `site` is needed.
    let none = BY_ROLE.replace("site = \"rough-pear-site\"\n", "");
    let e = HostSettings::parse(PATH, &none).expect_err("no site");
    assert!(e.to_string().contains("needs `site`"), "{e}");
}

#[test]
fn the_gate_defaults_to_refusing_at_its_path_with_a_link() {
    let s = HostSettings::parse(PATH, BY_ROLE).expect("settings");
    assert_eq!(s.gate, None);
    let g = s.gate();
    assert_eq!(g.path, GATE_PATH);
    assert_eq!(g.unsigned, Unsigned::Refuse);
    assert!(g.site_link);
    assert!(!s.to_toml().expect("toml").contains("[gate]"));

    let with = format!("{BY_ROLE}\n[gate]\nunsigned = \"redirect\"\n");
    let s = HostSettings::parse(PATH, &with).expect("settings");
    assert_eq!(s.gate().unsigned, Unsigned::Redirect);
    assert_eq!(s.gate().path, GATE_PATH);
    assert!(s.gate().site_link);
    let again = HostSettings::parse(PATH, &s.to_toml().expect("toml")).expect("round trip");
    assert_eq!(again, s);

    let all = format!(
        "{BY_ROLE}\n[gate]\npath = \"/_pigeon/door/\"\nunsigned = \"refuse\"\nsite_link = false\n"
    );
    let g = HostSettings::parse(PATH, &all).expect("settings").gate();
    assert_eq!(
        (g.path.as_str(), g.unsigned, g.site_link),
        ("/_pigeon/door/", Unsigned::Refuse, false)
    );
    for bad in [
        "unsigned = \"maybe\"",
        "path = \"/gate/\"",
        "path = \"/_pigeon/gate\"",
        "path = \"/_pigeon/\"",
        "sign_in = true",
    ] {
        let text = format!("{BY_ROLE}\n[gate]\n{bad}\n");
        assert!(HostSettings::parse(PATH, &text).is_err(), "{bad}");
    }
    // A lender's gate, as a borrower pins it.
    let pinned = BY_ROLE.replace("key = \"\"", "key = \"\"\ngate = \"/_pigeon/door/\"");
    let s = HostSettings::parse(PATH, &pinned).expect("settings");
    assert_eq!(s.lenders()[0].gate.as_deref(), Some("/_pigeon/door/"));
    let bad = BY_ROLE.replace("key = \"\"", "key = \"\"\ngate = \"/door/\"");
    assert!(HostSettings::parse(PATH, &bad).is_err());
}

/// S5: `[buckets] imported` names buckets the space imports from, bound as `IMPORTED_<n>` in
/// order; `expiring` those being removed. Each a bucket's name, never a role's bucket, never
/// twice; both read and write back as they were, and without them nothing changes.
#[test]
fn imported_buckets_are_named_apart_from_the_roles() {
    let with = BY_ROLE.replace(
        "audit = \"rough-pear-data-audit\"",
        "audit = \"rough-pear-data-audit\"\nimported = [\"old-archive\", \"old-photos\"]\nexpiring = [\"old-photos\"]",
    );
    let s = HostSettings::parse(PATH, &with).expect("settings");
    let b = s.buckets.as_ref().expect("buckets");
    assert_eq!(b.imported, ["old-archive", "old-photos"]);
    assert_eq!(b.expiring, ["old-photos"]);
    assert_eq!(crate::host::imported_binding(1), "IMPORTED_1");
    // Not a role's: never served, never made.
    assert_eq!(b.role("old-archive"), None);
    assert!(!s.host_buckets([]).contains(&"old-archive".to_owned()));
    let again = HostSettings::parse(PATH, &s.to_toml().expect("toml")).expect("round trip");
    assert_eq!(again, s);
    let without = HostSettings::parse(PATH, BY_ROLE).expect("settings");
    assert!(without.buckets.as_ref().unwrap().imported.is_empty());

    for (bad, says) in [
        ("[\"rough-pear-data\"]", "names the data bucket"),
        ("[\"Not_A_Bucket\"]", "is not an R2 bucket name"),
        (
            "[\"old-archive\", \"old-archive\"]",
            "names `old-archive` twice",
        ),
    ] {
        let t = with.replace("[\"old-archive\", \"old-photos\"]", bad);
        let e = HostSettings::parse(PATH, &t).expect_err(bad);
        assert!(e.to_string().contains(says), "{e}");
    }
}

/// plan.md W, rollout 5: `[buckets] retiring` names buckets the space made and no longer binds, being deleted.
/// Never a role's bucket, never an imported one, never twice; read and written back as it was.
#[test]
fn retiring_buckets_are_named_apart_from_the_roles_and_the_imported() {
    let with = BY_ROLE.replace(
        "audit = \"rough-pear-data-audit\"",
        "audit = \"rough-pear-data-audit\"\nimported = [\"old-archive\"]\nretiring = [\"rough-pear-gated-site\"]",
    );
    let s = HostSettings::parse(PATH, &with).expect("settings");
    let b = s.buckets.as_ref().expect("buckets");
    assert_eq!(b.retiring, ["rough-pear-gated-site"]);
    assert_eq!(b.role("rough-pear-gated-site"), None);
    assert!(
        !s.host_buckets([])
            .contains(&"rough-pear-gated-site".to_owned())
    );
    let again = HostSettings::parse(PATH, &s.to_toml().expect("toml")).expect("round trip");
    assert_eq!(again, s);
    let without = HostSettings::parse(PATH, BY_ROLE).expect("settings");
    assert!(without.buckets.as_ref().unwrap().retiring.is_empty());

    for (bad, says) in [
        ("[\"rough-pear-data\"]", "names the data bucket"),
        ("[\"old-archive\"]", "names the imported bucket"),
        (
            "[\"rough-pear-gated-site\", \"rough-pear-gated-site\"]",
            "names `rough-pear-gated-site` twice",
        ),
    ] {
        let t = with.replace("[\"rough-pear-gated-site\"]", bad);
        let e = HostSettings::parse(PATH, &t).expect_err(bad);
        assert!(e.to_string().contains(says), "{e}");
    }
}

/// The console on the zone's apex (`console_path`, `console_host_scripts`, `[[moved]]`): read,
/// written and read back alike; settings without them write exactly as they did.
#[test]
fn the_console_s_path_its_host_s_scripts_and_moved_names_round_trip() {
    for text in [BORROWER, LENDER, TWO_LENDERS] {
        let s = HostSettings::parse(PATH, text).expect("reads");
        assert!(s.console_path.is_none() && s.console_host_scripts.is_empty());
        assert!(s.moved.is_empty());
        let out = s.to_toml().expect("toml");
        assert!(
            !out.contains("console_path")
                && !out.contains("console_host_scripts")
                && !out.contains("moved"),
            "{out}"
        );
    }
    let text = format!(
        "console = true\nconsole_name = \"example.test\"\nconsole_path = \"/_pigeon/\"\n\
         console_host_scripts = [\"https://static.cloudflareinsights.com\"]\n{LENDER}\n\
         [[moved]]\nfrom = \"home-a.example.test\"\nto = \"https://example.test\"\n"
    );
    let s = HostSettings::parse(PATH, &text).expect("reads");
    assert_eq!(s.console_path.as_deref(), Some("/_pigeon/"));
    assert_eq!(
        s.console_host_scripts,
        ["https://static.cloudflareinsights.com"]
    );
    assert_eq!(s.moved.len(), 1);
    assert_eq!(s.moved[0].to_host().as_deref(), Some("example.test"));
    assert_eq!(
        s.moved[0].to_origin().as_deref(),
        Some("https://example.test")
    );
    let again = HostSettings::parse(PATH, &s.to_toml().expect("toml")).expect("round trip");
    assert_eq!(again, s);
    let unknown = text.replace(
        "to = \"https://example.test\"",
        "to = \"https://example.test\"\nkeep = true",
    );
    assert!(HostSettings::parse(PATH, &unknown).is_err());
    for to in [
        "http://example.test",
        "https://example.test/a",
        "https://",
        "example.test",
    ] {
        let m = Moved {
            from: "home-a.example.test".into(),
            to: to.into(),
        };
        assert!(m.to_host().is_none(), "{to}");
    }
}

#[test]
fn the_media_image_is_one_digest() {
    let with = |image: &str| {
        let text = format!("{BY_ROLE}\n[media]\nimage = \"{image}\"\n");
        HostSettings::parse(".pigeon/host.toml", &text)
    };
    let image = format!("sha256:{}", "ab".repeat(32));
    let read = with(&image).unwrap();
    assert_eq!(read.media.as_ref().unwrap().image, image);
    for bad in ["", "media:latest", "sha256:ab", &image.to_uppercase()] {
        assert!(with(bad).is_err(), "{bad}");
    }
    assert!(with(&format!("sha256:{}", "AB".repeat(32))).is_err());
}
