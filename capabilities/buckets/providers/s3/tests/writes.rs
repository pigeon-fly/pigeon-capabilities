//! The write requests: signatures against the fixed test env, canonical requests, refusals,
//! and the multipart answers.

use pigeon_buckets::Keys;
use pigeon_buckets_s3::*;
use pigeon_kit::Env;

fn example_keys() -> Keys {
    // The example key pair of AWS's own Signature Version 4 documentation.
    Keys {
        access_key_id: "AKIAIOSFODNN7EXAMPLE".into(),
        secret_access_key: "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY".into(),
    }
}

fn aws() -> Endpoint {
    Endpoint {
        base: "https://examplebucket.s3.amazonaws.com".into(),
        region: "us-east-1".into(),
    }
}

fn b2() -> Endpoint {
    Endpoint {
        base: "https://s3.us-west-004.example.test".into(),
        region: "us-west-004".into(),
    }
}

fn keys() -> Keys {
    Keys {
        access_key_id: "AKEXAMPLE".into(),
        secret_access_key: "example-secret".into(),
    }
}

fn header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.as_str())
}

// The signatures below are pinned, and were checked once against an independent SigV4
// implementation over the canonical requests each test spells out.

/// The canonical request a request was signed with, read back from what it sends: its path
/// and query from the URL (the query is sent as it was signed), its headers but
/// `authorization`.
fn canonical_of(r: &Request) -> String {
    let rest = r.url.strip_prefix(&b2().base).expect("the endpoint's URL");
    let (path, query) = rest.split_once('?').unwrap_or((rest, ""));
    let signed: Vec<&(String, String)> = r
        .headers
        .iter()
        .filter(|(k, _)| k != "authorization")
        .collect();
    let lines: String = signed.iter().map(|(k, v)| format!("{k}:{v}\n")).collect();
    let names = signed
        .iter()
        .map(|(k, _)| k.as_str())
        .collect::<Vec<_>>()
        .join(";");
    let hash = header(&r.headers, "x-amz-content-sha256").unwrap_or_default();
    format!("{}\n{path}\n{query}\n{lines}\n{names}\n{hash}", r.method)
}

fn signature_of(r: &Request) -> &str {
    header(&r.headers, "authorization")
        .and_then(|a| a.split_once("Signature="))
        .map(|(_, s)| s)
        .unwrap_or_default()
}

fn codes_of(p: &pigeon_kit::Problems) -> Vec<&str> {
    p.codes()
}

#[test]
fn signs_the_documented_put_object_example() {
    let payload = Payload::of(b"Welcome to Amazon S3.");
    assert_eq!(
        payload.hash(),
        "44ce7dd67c959e0d3524ffac1771dfbba87d2b6b4b4e99e42034a8b803f8b072"
    );
    let headers = sign(
        "PUT",
        &aws(),
        &format!("/{}", uri_encode("test$file.text", false)),
        &[],
        &[
            ("Date".into(), "Fri, 24 May 2013 00:00:00 GMT".into()),
            ("x-amz-storage-class".into(), "REDUCED_REDUNDANCY".into()),
        ],
        payload.hash(),
        &example_keys(),
        "20130524T000000Z",
    );
    assert_eq!(
        header(&headers, "authorization"),
        Some(
            "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20130524/us-east-1/s3/aws4_request,\
             SignedHeaders=date;host;x-amz-content-sha256;x-amz-date;x-amz-storage-class,\
             Signature=98ad721746da40c64f1a55b78f14c238d841ea1380cd77a1b5971af0ece108bd"
        )
    );
}

#[test]
fn signs_the_documented_subresource_example() {
    // GET ?lifecycle: a query name with an empty value, as `?uploads` is.
    let headers = sign(
        "GET",
        &aws(),
        "/",
        &[("lifecycle".into(), String::new())],
        &[],
        EMPTY_SHA256,
        &example_keys(),
        "20130524T000000Z",
    );
    assert!(header(&headers, "authorization").is_some_and(|a| {
        a.ends_with("Signature=fea454ca298b7da1c68078a5d1bdbfbbe0d65c699e0f91ac7a200a0136783543")
    }));
}

#[test]
fn the_canonical_request_is_the_documented_one() {
    let c = canonical_request(
        "GET",
        &aws(),
        "/test.txt",
        &[],
        &[("Range".into(), "bytes=0-9".into())],
        EMPTY_SHA256,
        "20130524T000000Z",
    );
    assert_eq!(
        c,
        "GET\n/test.txt\n\nhost:examplebucket.s3.amazonaws.com\nrange:bytes=0-9\n\
         x-amz-content-sha256:e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855\n\
         x-amz-date:20130524T000000Z\n\nhost;range;x-amz-content-sha256;x-amz-date\n\
         e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
}

const HOST: &str = "host:s3.us-west-004.example.test\n";
const DATE: &str = "x-amz-date:20261204T100000Z\n";

#[test]
fn a_put_is_signed_with_its_length_metadata_and_condition() {
    let env = Env::test();
    let meta = vec![
        ("Source-ETag".to_string(), "abc-2".to_string()),
        ("mtime".to_string(), "1796378400".to_string()),
    ];
    let r = put_object(
        &env,
        &b2(),
        "example-backup-bucket",
        "home-a/a b.jpg",
        21,
        &Payload::of(b"Welcome to Amazon S3."),
        &meta,
        true,
        &keys(),
    )
    .expect("a put");
    assert_eq!(r.method, "PUT");
    assert_eq!(
        r.url,
        "https://s3.us-west-004.example.test/example-backup-bucket/home-a/a%20b.jpg"
    );
    let hash = "44ce7dd67c959e0d3524ffac1771dfbba87d2b6b4b4e99e42034a8b803f8b072";
    assert_eq!(
        canonical_of(&r),
        format!(
            "PUT\n/example-backup-bucket/home-a/a%20b.jpg\n\ncontent-length:21\n{HOST}\
             if-none-match:*\nx-amz-content-sha256:{hash}\n{DATE}\
             x-amz-meta-mtime:1796378400\nx-amz-meta-source-etag:abc-2\n\n\
             content-length;host;if-none-match;x-amz-content-sha256;x-amz-date;\
             x-amz-meta-mtime;x-amz-meta-source-etag\n{hash}"
        )
    );
    assert_eq!(
        signature_of(&r),
        "a7f7d044aba7c4f2601c967ce0f5deeff0072cac7e9b2d8a1a955313c973d8c0"
    );
    let plain = put_object(
        &env,
        &b2(),
        "example-backup-bucket",
        "a.jpg",
        0,
        &Payload::Empty,
        &[],
        false,
        &keys(),
    )
    .expect("a put");
    assert_eq!(header(&plain.headers, "if-none-match"), None);
    assert_eq!(
        header(&plain.headers, "x-amz-content-sha256"),
        Some(EMPTY_SHA256)
    );
}

#[test]
fn a_multipart_upload_is_created_with_uploads() {
    let r = create_multipart_upload(
        &Env::test(),
        &b2(),
        "example-backup-bucket",
        "home-a/big.zip",
        &[("mtime".into(), "1796378400".into())],
        true,
        &keys(),
    )
    .expect("a create");
    assert_eq!(r.method, "POST");
    assert_eq!(
        r.url,
        "https://s3.us-west-004.example.test/example-backup-bucket/home-a/big.zip?uploads="
    );
    assert_eq!(
        canonical_of(&r),
        format!(
            "POST\n/example-backup-bucket/home-a/big.zip\nuploads=\n{HOST}if-none-match:*\n\
             x-amz-content-sha256:{EMPTY_SHA256}\n{DATE}x-amz-meta-mtime:1796378400\n\n\
             host;if-none-match;x-amz-content-sha256;x-amz-date;x-amz-meta-mtime\n{EMPTY_SHA256}"
        )
    );
    assert_eq!(
        signature_of(&r),
        "c7e7bd0af9ee42a779ff8b5ce19c0e56f9ef52d602bbdb0408ceec8ef550f749"
    );
}

#[test]
fn a_part_is_signed_unsigned_with_its_query_sorted_and_encoded() {
    let r = upload_part(
        &Env::test(),
        &b2(),
        "example-backup-bucket",
        "home-a/big.zip",
        "4_z27c8~a/b+c=d",
        7,
        5_242_880,
        &Payload::Unsigned,
        &keys(),
    )
    .expect("a part");
    assert_eq!(r.method, "PUT");
    assert_eq!(
        r.url,
        "https://s3.us-west-004.example.test/example-backup-bucket/home-a/big.zip\
         ?partNumber=7&uploadId=4_z27c8~a%2Fb%2Bc%3Dd"
    );
    assert_eq!(
        canonical_of(&r),
        format!(
            "PUT\n/example-backup-bucket/home-a/big.zip\npartNumber=7&uploadId=4_z27c8~a%2Fb%2Bc%3Dd\n\
             content-length:5242880\n{HOST}x-amz-content-sha256:UNSIGNED-PAYLOAD\n{DATE}\n\
             content-length;host;x-amz-content-sha256;x-amz-date\nUNSIGNED-PAYLOAD"
        )
    );
    assert_eq!(
        signature_of(&r),
        "4ab08ef46d13e07370d89a4398b97e3909d8bf28c76d694a19799561c16f9843"
    );
}

#[test]
fn a_completion_is_signed_with_its_body() {
    let parts = vec![(1, "\"a1\"".to_string()), (2, "\"b<2>&\"".to_string())];
    let (r, body) = complete_multipart_upload(
        &Env::test(),
        &b2(),
        "example-backup-bucket",
        "home-a/big.zip",
        "up-1",
        &parts,
        &keys(),
    )
    .expect("a completion");
    assert_eq!(
        body,
        "<CompleteMultipartUpload><Part><PartNumber>1</PartNumber><ETag>&quot;a1&quot;</ETag>\
         </Part><Part><PartNumber>2</PartNumber><ETag>&quot;b&lt;2&gt;&amp;&quot;</ETag></Part>\
         </CompleteMultipartUpload>"
    );
    let hash = sha256_hex(body.as_bytes());
    assert_eq!(r.method, "POST");
    assert_eq!(
        canonical_of(&r),
        format!(
            "POST\n/example-backup-bucket/home-a/big.zip\nuploadId=up-1\ncontent-length:{}\n\
             {HOST}x-amz-content-sha256:{hash}\n{DATE}\n\
             content-length;host;x-amz-content-sha256;x-amz-date\n{hash}",
            body.len()
        )
    );
    assert_eq!(
        signature_of(&r),
        "a310709471d6b898e45e51072d404294ddffbbcf47432a896f56ae2a780f2e7b"
    );
}

#[test]
fn an_abort_and_a_part_list() {
    let env = Env::test();
    let r = abort_multipart_upload(
        &env,
        &b2(),
        "example-backup-bucket",
        "home-a/big.zip",
        "up-1",
        &keys(),
    )
    .expect("an abort");
    assert_eq!(r.method, "DELETE");
    assert_eq!(
        canonical_of(&r),
        format!(
            "DELETE\n/example-backup-bucket/home-a/big.zip\nuploadId=up-1\n{HOST}\
             x-amz-content-sha256:{EMPTY_SHA256}\n{DATE}\n\
             host;x-amz-content-sha256;x-amz-date\n{EMPTY_SHA256}"
        )
    );
    assert_eq!(
        signature_of(&r),
        "3c045f98ff3e4c4d6b281b52c819f85b1e05e43241ef6fc9a2cc04a36e265e7b"
    );
    let r = list_parts(
        &env,
        &b2(),
        "example-backup-bucket",
        "home-a/big.zip",
        "up-1",
        Some(1000),
        &keys(),
    )
    .expect("a part list");
    assert_eq!(r.method, "GET");
    assert_eq!(
        r.url,
        "https://s3.us-west-004.example.test/example-backup-bucket/home-a/big.zip\
         ?part-number-marker=1000&uploadId=up-1"
    );
    assert_eq!(
        signature_of(&r),
        "210da5076464722a262e3199ffd2d8cdd020af0d7e1a9f264429809df65f1d0c"
    );
    let first = list_parts(&env, &b2(), "b", "k", "up-1", None, &keys()).expect("a part list");
    assert!(first.url.ends_with("/b/k?uploadId=up-1"));
}

#[test]
fn headers_that_cannot_be_sent_are_refused() {
    let env = Env::test();
    let put = |meta: &[(String, String)], len: u64, payload: Payload| {
        put_object(&env, &b2(), "b", "k", len, &payload, meta, false, &keys())
    };
    for (name, value) in [
        ("", "v"),
        ("a b", "v"),
        ("a_b", "v"),
        ("é", "v"),
        ("a", " v"),
        ("a", "v "),
        ("a", "v  w"),
        ("a", "v\r\nx-amz-acl: public-read"),
        ("a", "é"),
    ] {
        let e = put(&[(name.into(), value.into())], 0, Payload::Empty).expect_err(name);
        assert_eq!(codes_of(&e), ["buckets.s3.header"], "{name:?} {value:?}");
    }
    let twice = [
        ("A".to_string(), "1".to_string()),
        ("a".to_string(), "2".to_string()),
    ];
    assert!(put(&twice, 0, Payload::Empty).is_err());
    let long = [("a".to_string(), "x".repeat(MAX_META))];
    assert_eq!(
        codes_of(&put(&long, 0, Payload::Empty).expect_err("too much")),
        ["buckets.s3.header"]
    );
    let fits = [("a".to_string(), "x".repeat(MAX_META - 1))];
    assert!(put(&fits, 0, Payload::Empty).is_ok());
    assert!(put(&[], 1, Payload::Empty).is_err());
    assert!(put(&[], MAX_PUT + 1, Payload::Unsigned).is_err());
    assert!(put(&[], MAX_PUT, Payload::Unsigned).is_ok());
    assert!(put(&[], 1, Payload::Sha256("ABC".into())).is_err());
    assert!(put(&[], 1, Payload::Sha256(EMPTY_SHA256.to_uppercase())).is_err());
    assert_eq!(
        codes_of(
            &put_object(
                &env,
                &b2(),
                "b",
                "",
                0,
                &Payload::Empty,
                &[],
                false,
                &keys()
            )
            .expect_err("no key")
        ),
        ["buckets.s3.key"]
    );
    assert!(abort_multipart_upload(&env, &b2(), "b", "k", "", &keys()).is_err());
}

#[test]
fn part_numbers_are_held_to_their_range() {
    let env = Env::test();
    let part = |n: u32| {
        upload_part(
            &env,
            &b2(),
            "b",
            "k",
            "u",
            n,
            1,
            &Payload::Unsigned,
            &keys(),
        )
    };
    assert_eq!(codes_of(&part(0).expect_err("0")), ["buckets.s3.part"]);
    assert!(part(1).is_ok());
    assert!(part(MAX_PART).is_ok());
    assert_eq!(
        codes_of(&part(MAX_PART + 1).expect_err("10001")),
        ["buckets.s3.part"]
    );
    assert!(list_parts(&env, &b2(), "b", "k", "u", Some(MAX_PART + 1), &keys()).is_err());
    let tag = |n: u32| (n, "\"e\"".to_string());
    assert!(complete_body(&[]).is_err());
    assert!(complete_body(&[tag(2), tag(1)]).is_err());
    assert!(complete_body(&[tag(1), tag(1)]).is_err());
    assert!(complete_body(&[tag(0)]).is_err());
    assert!(complete_body(&[(1, String::new())]).is_err());
    assert!(complete_body(&[(1, "\"a\nb\"".into())]).is_err());
    assert!(complete_body(&[tag(1), tag(3)]).is_ok());
}

#[test]
fn multipart_answers_are_read() {
    let started = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<InitiateMultipartUploadResult>\
                   <Bucket>b</Bucket><Key>k</Key><UploadId>4_z27&amp;x</UploadId>\
                   </InitiateMultipartUploadResult>";
    assert_eq!(
        parse_initiate_multipart(started).ok().as_deref(),
        Some("4_z27&x")
    );
    assert!(
        parse_initiate_multipart("<InitiateMultipartUploadResult></InitiateMultipartUploadResult>")
            .is_err()
    );
    assert!(parse_initiate_multipart("<html/>").is_err());

    let done = "<CompleteMultipartUploadResult><Location>x</Location><Bucket>b</Bucket>\
                <Key>k</Key><ETag>&quot;abc-2&quot;</ETag></CompleteMultipartUploadResult>";
    assert_eq!(
        parse_complete_multipart(done).ok().as_deref(),
        Some("abc-2")
    );
    let late = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<Error><Code>InternalError</Code>\
                <Message>We encountered an internal error. Please try again.</Message></Error>";
    let e = parse_complete_multipart(late).expect_err("an error with 200");
    assert_eq!(codes_of(&e), ["buckets.s3.answer"]);
    let p = e.iter().next().expect("a problem");
    assert_eq!(
        p.message,
        "S3 200 InternalError: We encountered an internal error. Please try again."
    );
    assert!(parse_complete_multipart("<html/>").is_err());

    let page = "<ListPartsResult><Bucket>b</Bucket><UploadId>u</UploadId>\
                <PartNumberMarker>0</PartNumberMarker><NextPartNumberMarker>2</NextPartNumberMarker>\
                <IsTruncated>true</IsTruncated>\
                <Part><PartNumber>1</PartNumber><ETag>&quot;a&quot;</ETag><Size>5242880</Size></Part>\
                <Part><PartNumber>2</PartNumber><ETag>\"b\"</ETag><Size>10</Size></Part>\
                </ListPartsResult>";
    let parts = parse_list_parts(page).expect("a page");
    assert_eq!(parts.next, Some(2));
    assert_eq!(
        parts.parts,
        [
            Part {
                number: 1,
                etag: "\"a\"".into(),
                size: 5_242_880
            },
            Part {
                number: 2,
                etag: "\"b\"".into(),
                size: 10
            },
        ]
    );
    let last =
        parse_list_parts("<ListPartsResult><IsTruncated>false</IsTruncated></ListPartsResult>")
            .expect("an empty page");
    assert_eq!(last, Parts::default());
    assert!(
        parse_list_parts("<ListPartsResult><IsTruncated>true</IsTruncated></ListPartsResult>")
            .is_err()
    );
    assert!(parse_list_parts("<ListPartsResult><Part><PartNumber>0</PartNumber><ETag>a</ETag><Size>1</Size></Part></ListPartsResult>").is_err());

    let h = vec![("ETag".to_string(), " \"abc\" ".to_string())];
    assert_eq!(etag_of(&h).ok().as_deref(), Some("\"abc\""));
    assert!(etag_of(&[]).is_err());
    assert!(etag_of(&[("etag".into(), "\"\"".into())]).is_err());
}

#[test]
fn escapes_round_trip() {
    let s = "\"a\" & <b> 'c'";
    assert_eq!(escape(s), "&quot;a&quot; &amp; &lt;b&gt; &apos;c&apos;");
    assert_eq!(unescape(&escape(s)), s);
}

#[test]
fn a_range_is_sent_but_not_signed() {
    // A proxy on the way may drop `range`; a signature that named it would then be refused,
    // `SignatureDoesNotMatch`. So it is sent unsigned, and the signature is the same with it
    // or without.
    let env = Env::test();
    let whole = get_object(&env, &b2(), "example-bucket", "home-a/a.jpg", None, &keys());
    let ranged = get_object(
        &env,
        &b2(),
        "example-bucket",
        "home-a/a.jpg",
        Some((10, 5)),
        &keys(),
    );
    assert_eq!(ranged.method, "GET");
    assert_eq!(ranged.url, whole.url);
    assert_eq!(header(&ranged.headers, "range"), Some("bytes=10-14"));
    assert_eq!(header(&whole.headers, "range"), None);
    assert_eq!(signature_of(&ranged), signature_of(&whole));
    assert_eq!(
        header(&ranged.headers, "authorization"),
        header(&whole.headers, "authorization")
    );
    let auth = header(&ranged.headers, "authorization").unwrap_or_default();
    assert!(
        auth.contains("SignedHeaders=host;x-amz-content-sha256;x-amz-date,"),
        "{auth}"
    );
    // The headers but `range` are the ones signed.
    let unranged = Request {
        headers: ranged
            .headers
            .iter()
            .filter(|(k, _)| k != "range")
            .cloned()
            .collect(),
        ..ranged.clone()
    };
    assert_eq!(unranged, whole);
    // An empty range asks the whole object.
    let empty = get_object(
        &env,
        &b2(),
        "example-bucket",
        "home-a/a.jpg",
        Some((10, 0)),
        &keys(),
    );
    assert_eq!(empty, whole);
}

#[test]
fn only_host_and_amz_headers_are_signed_on_reads() {
    // Reads go through proxies most; their signed headers are `host` and `x-amz-*` alone.
    let env = Env::test();
    let reads = [
        list_buckets(&env, &b2(), &keys()),
        list_objects(
            &env,
            &b2(),
            "example-bucket",
            Some("home-a/"),
            Some("/"),
            1000,
            Some("t"),
            &keys(),
        ),
        list_versions(&env, &b2(), "example-bucket", &keys()),
        head_object(&env, &b2(), "example-bucket", "a.jpg", &keys()),
        get_object(
            &env,
            &b2(),
            "example-bucket",
            "a.jpg",
            Some((0, 9)),
            &keys(),
        ),
        abort_multipart_upload(&env, &b2(), "example-bucket", "a.jpg", "u1", &keys())
            .expect("an abort"),
        list_parts(
            &env,
            &b2(),
            "example-bucket",
            "a.jpg",
            "u1",
            Some(2),
            &keys(),
        )
        .expect("a part list"),
    ];
    for r in &reads {
        let auth = header(&r.headers, "authorization").unwrap_or_default();
        assert!(
            auth.contains("SignedHeaders=host;x-amz-content-sha256;x-amz-date,"),
            "{} {}: {auth}",
            r.method,
            r.url
        );
    }
}
