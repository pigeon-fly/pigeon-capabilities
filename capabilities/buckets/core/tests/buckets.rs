use pigeon_buckets::*;

#[test]
fn a_cursor_reads_only_in_its_own_listing() {
    let profile = Profile::Enabled {
        store: "scaleway:home-a".into(),
        bucket: "example-source-bucket".into(),
        prefix: "example/".into(),
    };
    let scope = profile.scope().expect("a scope");
    let secret = b"0123456789abcdef";
    let here = scope.page(
        "home-a",
        "https://s3.fr-par.scw.cloud",
        "fr-par",
        "example/",
        None,
    );
    let cursor = here.encode(secret, "provider-token");
    assert_eq!(
        here.decode(secret, &cursor).ok().as_deref(),
        Some("provider-token")
    );
    let elsewhere = scope.page(
        "tenant-a",
        "https://s3.fr-par.scw.cloud",
        "fr-par",
        "example/",
        None,
    );
    assert!(elsewhere.decode(secret, &cursor).is_err());
    assert!(here.decode(b"another secret", &cursor).is_err());
}

#[test]
fn keys_never_show_their_secret() {
    let keys = parse_keys(" AKEXAMPLE : s3cr3t ").expect("keys");
    assert_eq!(keys.access_key_id, "AKEXAMPLE");
    assert!(!format!("{keys:?}").contains("s3cr3t"));
    let p = parse_keys("AKEXAMPLE s3cr3t").expect_err("no colon");
    assert!(!p.to_string().contains("s3cr3t"));
}

#[test]
fn connection_names() {
    assert!(valid_name("home-a-photos"));
    assert!(!valid_name("-a") && !valid_name("a-") && !valid_name("A") && !valid_name(""));
    assert!(!valid_name(&"a".repeat(49)));
}
