//! The tool fixtures, and the certificate request against OpenSSL's.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use pigeon_apps_apple::{Tools, csr};

#[test]
fn tools() {
    pigeon_kit_testing::check_tools!(Tools, "fixtures/tools");
}

#[test]
fn a_certificate_request_is_the_one_openssl_writes() {
    let f: toml::Table = toml::from_str(include_str!("../fixtures/csr.toml")).expect("toml");
    let bytes = |k: &str| {
        let text: String = f[k].as_str().expect("text").split_whitespace().collect();
        STANDARD.decode(text).expect("base64")
    };
    let theirs = bytes("request");
    let info = csr::info("pigeon distribution", &bytes("public"));
    let signature = &theirs[theirs.len() - 256..];
    assert_eq!(csr::request(&info, signature), theirs);
}
