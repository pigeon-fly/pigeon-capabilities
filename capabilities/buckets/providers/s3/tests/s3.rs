use pigeon_buckets::Keys;
use pigeon_buckets_s3::*;

fn example_keys() -> Keys {
    // The example key pair of AWS's own Signature Version 4 documentation.
    Keys {
        access_key_id: "AKIAIOSFODNN7EXAMPLE".into(),
        secret_access_key: "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY".into(),
    }
}

#[test]
fn signs_the_documented_get_object_example() {
    let endpoint = Endpoint {
        base: "https://examplebucket.s3.amazonaws.com".into(),
        region: "us-east-1".into(),
    };
    let headers = sign(
        "GET",
        &endpoint,
        "/test.txt",
        &[],
        &[("Range".into(), "bytes=0-9".into())],
        EMPTY_SHA256,
        &example_keys(),
        "20130524T000000Z",
    );
    let auth = headers
        .iter()
        .find(|(k, _)| k == "authorization")
        .map(|(_, v)| v.as_str())
        .unwrap_or_default();
    assert_eq!(
        auth,
        "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20130524/us-east-1/s3/aws4_request,\
         SignedHeaders=host;range;x-amz-content-sha256;x-amz-date,\
         Signature=f0e8bdb87c964420e857bd35b5d6ed310bd44f0170aba48dd91039c6036bdb41"
    );
}

#[test]
fn presigns_the_documented_example() {
    let endpoint = Endpoint {
        base: "https://examplebucket.s3.amazonaws.com".into(),
        region: "us-east-1".into(),
    };
    let url = presign_url(
        &endpoint,
        "/test.txt",
        &example_keys(),
        "20130524T000000Z",
        86400,
    );
    assert!(url.ends_with(
        "X-Amz-Signature=aeeed9bbccd4d02ee5c0109b86d86835f995330da4c265957d157751f604d404"
    ));
}

#[test]
fn dates() {
    assert_eq!(amz_date(1_796_378_400_000), "20261204T100000Z");
    let ms = parse_http_date("Wed, 21 Oct 2015 07:28:00 GMT").expect("a date");
    assert_eq!(rfc3339_millis(ms), "2015-10-21T07:28:00.000Z");
    assert_eq!(parse_http_date("Wed, 21 Oct 2015 09:28:00 +0200"), Some(ms));
    assert_eq!(parse_http_date("Wed, 31 Feb 2015 07:28:00 GMT"), None);
    assert_eq!(parse_http_date("yesterday"), None);
}

#[test]
fn keys_are_encoded_and_entities_read() {
    assert_eq!(
        object_path("example-source-bucket", "a b/c'd+e"),
        "/example-source-bucket/a%20b/c%27d%2Be"
    );
    let xml = "<ListBucketResult><Contents><Key>it&#39;s &amp; that</Key><Size>3</Size>\
               <ETag>&quot;e&quot;</ETag></Contents><IsTruncated>true</IsTruncated>\
               <NextContinuationToken>t</NextContinuationToken></ListBucketResult>";
    let l = parse_list_objects(xml).expect("a listing");
    assert_eq!(l.objects[0].key, "it's & that");
    assert_eq!(l.objects[0].etag, "e");
    assert_eq!(l.next.as_deref(), Some("t"));
    assert_eq!(decode_numeric_refs("a&#x27;b&amp;"), "a'b&amp;");
}

#[test]
fn a_source_stays_in_its_scope() {
    assert_eq!(narrow("example/", None).ok(), Some("example/"));
    assert_eq!(
        narrow("example/", Some("example/takeout-2025-12-29/")).ok(),
        Some("example/takeout-2025-12-29/")
    );
    assert!(narrow("example/", Some("other/")).is_err());
    let mut l = pigeon_buckets::Listing::default();
    assert!(probe_in_scope(&l, "example/").is_ok());
    l.prefixes.push("example/x/".into());
    assert!(probe_in_scope(&l, "example/").is_err());
}
