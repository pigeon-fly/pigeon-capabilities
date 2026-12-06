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
        b.lender.as_ref().map(|l| l.space.as_str()),
        Some("tenant-a")
    );
    assert_eq!(b.host_name("rough-pear"), "rough-pear");
    assert!(!b.console);
    let l = HostSettings::parse(OLD_PATH, LENDER).expect("lender");
    assert_eq!(l.static_cache, "public, max-age=3600");
    assert_eq!(l.lend.len(), 1);
    assert!(l.lender.is_none());
}

#[test]
fn a_borrower_lends_nothing_and_a_pin_is_whole() {
    let mixed = format!("{BORROWER}\n[leases]\nbucket = \"b\"\nkey = \"k\"\n");
    assert!(HostSettings::parse(OLD_PATH, &mixed).is_err());
    let half = format!("bundle = \"sha256:{}\"\n{BORROWER}", "0".repeat(64));
    assert!(HostSettings::parse(PATH, &half).is_err());
    let bad = format!("runtime = \"0.1.0\"\nbundle = \"sha256:00\"\n{BORROWER}");
    assert!(HostSettings::parse(PATH, &bad).is_err());
    assert!(HostSettings::parse(PATH, "nonsense = 1\n").is_err());
}

#[test]
fn convert_pins_the_runtime_and_keeps_the_rest() {
    let bundle = format!("sha256:{}", "a".repeat(64));
    let text = convert(BORROWER, "0.1.0", &bundle, true).expect("converts");
    let s = HostSettings::parse(PATH, &text).expect("reads");
    assert_eq!(s.runtime, "0.1.0");
    assert_eq!(s.bundle, bundle);
    assert!(s.console);
    let old = HostSettings::parse(OLD_PATH, BORROWER).expect("old");
    assert_eq!(
        HostSettings {
            runtime: String::new(),
            bundle: String::new(),
            console: false,
            ..s.clone()
        },
        old
    );
    let again = HostSettings::parse(PATH, &s.to_toml().expect("toml")).expect("round trip");
    assert_eq!(again, s);
}

const BY_ROLE: &str = r#"
runtime = "0.2.0"
account = "00000000000000000000000000000001"
compatibility_date = "2026-11-01"
console = true

[buckets]
public = "rough-pear-public-site"
gated = "rough-pear-gated-site"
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
    assert_eq!(b.role("rough-pear-gated-site"), Some(Role::Gated));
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
        format!("{BY_ROLE}\n[ledger]\nbucket = \"rough-pear-public-site\"\nkey = \"l.json\"\n");
    assert!(HostSettings::parse(PATH, &with_ledger).is_err());
    let twice = BY_ROLE.replace(
        "gated = \"rough-pear-gated-site\"",
        "gated = \"rough-pear-public-site\"",
    );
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
