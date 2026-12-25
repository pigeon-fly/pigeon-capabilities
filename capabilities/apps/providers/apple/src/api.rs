//! App Store Connect's requests and what is read from each answer. Every request goes to
//! [`HOST`] with the team's token; nothing here revokes, deletes or changes what is there.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use pigeon_kit::Problems;
use serde_json::{Value, json};

use crate::codes::{ANSWER, REFUSED, no};

/// Where every request goes.
pub const HOST: &str = "https://api.appstoreconnect.apple.com";

/// The most characters of App Store Connect's own words that are kept.
const SAID_MAX: usize = 400;

/// How a request is sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    Get,
    Post,
    Patch,
}

impl Method {
    pub fn as_str(self) -> &'static str {
        match self {
            Method::Get => "GET",
            Method::Post => "POST",
            Method::Patch => "PATCH",
        }
    }
}

/// One request: its path (from [`HOST`]) and JSON body.
#[derive(Clone, Debug, PartialEq)]
pub struct Ask {
    pub method: Method,
    pub path: String,
    pub body: Option<Value>,
}

impl Ask {
    fn get(path: String) -> Ask {
        Ask {
            method: Method::Get,
            path,
            body: None,
        }
    }

    fn send(method: Method, path: &str, data: Value) -> Ask {
        Ask {
            method,
            path: path.to_owned(),
            body: Some(json!({ "data": data })),
        }
    }
}

fn rel(kind: &str, id: &str) -> Value {
    json!({ "data": { "type": kind, "id": id } })
}

/// An answer's JSON when its status is a success, else App Store Connect's own reasons.
pub fn answer(status: u16, body: &[u8]) -> Result<Value, Problems> {
    let v: Option<Value> = serde_json::from_slice(body).ok();
    if !(200..300).contains(&status) {
        let said: Vec<String> = v
            .as_ref()
            .and_then(|v| v["errors"].as_array())
            .into_iter()
            .flatten()
            .map(|e| {
                let text = |k: &str| e[k].as_str().unwrap_or("").to_owned();
                format!("{} {}", text("code"), text("detail"))
                    .trim()
                    .to_owned()
            })
            .collect();
        let said: String = said.join("; ").chars().take(SAID_MAX).collect();
        let mut p = pigeon_kit::Problem::error(
            REFUSED,
            format!("App Store Connect answered {status}: {said}"),
        )
        .with("status", status);
        if status == 429 || status >= 500 {
            p = p.retry(60_000);
        }
        return Err(Problems::one(p));
    }
    v.ok_or_else(|| no(ANSWER, "App Store Connect's answer is not JSON"))
}

/// Whether a refusal is worth asking again later: a throttle or its own fault.
pub fn retryable(p: &Problems) -> bool {
    p.iter()
        .any(|p| matches!(p.next, Some(pigeon_kit::Next::Retry { .. })))
}

/// An id App Store Connect gave: it goes in later paths, so nothing but letters, digits, `-`,
/// `_` and `.`.
fn id_in(v: &Value, what: &str) -> Result<String, Problems> {
    v["id"]
        .as_str()
        .filter(|s| {
            (1..=128).contains(&s.len())
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
                && *s != "."
                && *s != ".."
        })
        .map(str::to_owned)
        .ok_or_else(|| no(ANSWER, format!("App Store Connect gave {what} no id")))
}

/// The id of what a request made.
pub fn made_id(v: &Value, what: &str) -> Result<String, Problems> {
    id_in(&v["data"], what)
}

fn rows(v: &Value) -> impl Iterator<Item = &Value> {
    v["data"].as_array().into_iter().flatten()
}

fn text(v: &Value, key: &str) -> String {
    v["attributes"][key].as_str().unwrap_or("").to_owned()
}

/// The bundle id's record, if registered.
pub fn find_bundle(bundle_id: &str) -> Ask {
    Ask::get(format!(
        "/v1/bundleIds?filter[identifier]={bundle_id}&fields[bundleIds]=identifier&limit=200"
    ))
}

/// [`find_bundle`]'s answer. The filter also matches ids that begin with it: compared whole.
pub fn read_bundle(v: &Value, bundle_id: &str) -> Result<Option<String>, Problems> {
    rows(v)
        .find(|r| text(r, "identifier") == bundle_id)
        .map(|r| id_in(r, "the bundle id"))
        .transpose()
}

/// Registers the bundle id.
pub fn register_bundle(bundle_id: &str, name: &str) -> Ask {
    // A name here takes letters, digits and spaces alone.
    let name: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { ' ' })
        .collect();
    let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    let name = if name.is_empty() {
        "App".to_owned()
    } else {
        name
    };
    Ask::send(
        Method::Post,
        "/v1/bundleIds",
        json!({ "type": "bundleIds",
            "attributes": { "identifier": bundle_id, "name": name, "platform": "IOS" } }),
    )
}

/// What the bundle id may do, as [`read_capabilities`] reads it.
pub fn capabilities(bundle: &str) -> Ask {
    Ask::get(format!(
        "/v1/bundleIds/{bundle}?include=bundleIdCapabilities"
    ))
}

/// The kinds a bundle id has, such as `PUSH_NOTIFICATIONS`.
pub fn read_capabilities(v: &Value) -> Vec<String> {
    v["included"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|r| r["type"] == "bundleIdCapabilities")
        .map(|r| text(r, "capabilityType"))
        .filter(|s| !s.is_empty())
        .collect()
}

/// The kinds an app needs: associated domains to sign in, push notifications to be told.
pub fn needed(sign_in: bool, push: bool) -> Vec<&'static str> {
    let mut out = Vec::new();
    if sign_in {
        out.push("ASSOCIATED_DOMAINS");
    }
    if push {
        out.push("PUSH_NOTIFICATIONS");
    }
    out
}

/// Gives the bundle id one more kind.
pub fn add_capability(bundle: &str, kind: &str) -> Ask {
    Ask::send(
        Method::Post,
        "/v1/bundleIdCapabilities",
        json!({ "type": "bundleIdCapabilities",
            "attributes": { "capabilityType": kind },
            "relationships": { "bundleId": rel("bundleIds", bundle) } }),
    )
}

/// A distribution certificate: public, as App Store Connect gives it.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Certificate {
    pub id: String,
    pub serial: String,
    pub expires: String,
    /// DER, base64.
    pub content: String,
}

impl Certificate {
    fn read(v: &Value) -> Result<Certificate, Problems> {
        let c = Certificate {
            id: id_in(v, "the certificate")?,
            serial: text(v, "serialNumber"),
            expires: text(v, "expirationDate"),
            content: text(v, "certificateContent"),
        };
        if STANDARD.decode(&c.content).map_or(true, |b| b.is_empty()) {
            return Err(no(ANSWER, "the certificate's content does not read"));
        }
        Ok(c)
    }

    /// Whether it certifies this key: its DER holds the key's `RSAPublicKey` element.
    pub fn is_for(&self, rsa_public: &[u8]) -> bool {
        !rsa_public.is_empty()
            && STANDARD
                .decode(&self.content)
                .is_ok_and(|der| der.windows(rsa_public.len()).any(|w| w == rsa_public))
    }
}

/// The team's distribution certificates.
pub fn certificates() -> Ask {
    Ask::get("/v1/certificates?filter[certificateType]=DISTRIBUTION&limit=200".to_owned())
}

/// The certificates among [`certificates`]' answer made for this key: the ones earlier asks
/// made, one whose answer was lost among them.
pub fn read_certificates(v: &Value, rsa_public: &[u8]) -> Vec<Certificate> {
    rows(v)
        .filter_map(|r| Certificate::read(r).ok())
        .filter(|c| c.is_for(rsa_public))
        .collect()
}

/// Asks for a distribution certificate from a request ([`crate::csr::request`], DER).
pub fn create_certificate(csr: &[u8]) -> Ask {
    Ask::send(
        Method::Post,
        "/v1/certificates",
        json!({ "type": "certificates", "attributes": {
            "certificateType": "DISTRIBUTION", "csrContent": STANDARD.encode(csr) } }),
    )
}

/// [`create_certificate`]'s answer, which must be for the key asked with.
pub fn read_certificate(v: &Value, rsa_public: &[u8]) -> Result<Certificate, Problems> {
    let c = Certificate::read(&v["data"])?;
    if !c.is_for(rsa_public) {
        return Err(no(ANSWER, "the certificate is for another key"));
    }
    Ok(c)
}

/// An App Store provisioning profile: public.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Profile {
    pub id: String,
    pub uuid: String,
    pub name: String,
    pub expires: String,
    /// The profile, base64.
    pub content: String,
}

/// Asks for an App Store profile of the bundle id with one certificate. Names are unique in a
/// team: put the run's id in it.
pub fn create_profile(name: &str, bundle: &str, certificate: &str) -> Ask {
    Ask::send(
        Method::Post,
        "/v1/profiles",
        json!({ "type": "profiles",
            "attributes": { "name": name, "profileType": "IOS_APP_STORE" },
            "relationships": {
                "bundleId": rel("bundleIds", bundle),
                "certificates": { "data": [{ "type": "certificates", "id": certificate }] },
            } }),
    )
}

/// [`create_profile`]'s answer.
pub fn read_profile(v: &Value) -> Result<Profile, Problems> {
    let d = &v["data"];
    let p = Profile {
        id: id_in(d, "the profile")?,
        uuid: text(d, "uuid"),
        name: text(d, "name"),
        expires: text(d, "expirationDate"),
        content: text(d, "profileContent"),
    };
    let uuid = (8..=64).contains(&p.uuid.len())
        && p.uuid.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-');
    if !uuid || STANDARD.decode(&p.content).map_or(true, |b| b.is_empty()) {
        return Err(no(ANSWER, "the profile's content does not read"));
    }
    if text(d, "profileState") == "INVALID" {
        return Err(no(
            ANSWER,
            "App Store Connect made a profile it calls invalid",
        ));
    }
    Ok(p)
}

/// The app's record, which only a person makes, in App Store Connect.
pub fn find_app(bundle_id: &str) -> Ask {
    Ask::get(format!(
        "/v1/apps?filter[bundleId]={bundle_id}&fields[apps]=bundleId&limit=200"
    ))
}

/// [`find_app`]'s answer.
pub fn read_app(v: &Value, bundle_id: &str) -> Result<String, Problems> {
    match rows(v).find(|r| text(r, "bundleId") == bundle_id) {
        Some(r) => id_in(r, "the app"),
        None => Err(Problems::one(
            pigeon_kit::Problem::error(
                ANSWER,
                format!(
                    "App Store Connect has no app for {bundle_id}: it takes a person to make one \
                     (Apps, +, New App), once"
                ),
            )
            .ask_person(),
        )),
    }
}

/// The newest builds of the app, for the highest number used.
pub fn builds(app: &str) -> Ask {
    Ask::get(format!(
        "/v1/builds?filter[app]={app}&fields[builds]=version&sort=-uploadedDate&limit=200"
    ))
}

/// The highest build number of [`builds`]' answer.
pub fn read_highest(v: &Value) -> Option<u64> {
    rows(v)
        .filter_map(|r| text(r, "version").parse().ok())
        .max()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bundle_id_is_matched_whole() {
        let v = json!({"data": [
            {"id": "A1", "attributes": {"identifier": "test.example.app.widget"}},
            {"id": "A2", "attributes": {"identifier": "test.example.app"}},
        ]});
        assert_eq!(
            read_bundle(&v, "test.example.app").expect("reads"),
            Some("A2".into())
        );
        assert_eq!(read_bundle(&v, "test.example").expect("reads"), None);
        assert_eq!(
            read_app(&v, "test.example.app").expect_err("none").codes(),
            ["apps.apple.answer"]
        );
    }

    #[test]
    fn an_id_that_would_leave_its_path_is_refused() {
        for id in ["../apps/1", "a/b", "", "..", "a?b"] {
            assert!(made_id(&json!({"data": {"id": id}}), "it").is_err(), "{id}");
        }
    }

    #[test]
    fn a_refusal_keeps_apples_words_and_says_when_to_ask_again() {
        let body =
            br#"{"errors":[{"status":"409","code":"ENTITY_ERROR","detail":"There is a problem"}]}"#;
        let p = answer(409, body).expect_err("refused");
        assert_eq!(p.codes(), ["apps.apple.refused"]);
        assert!(p.to_string().contains("ENTITY_ERROR There is a problem"));
        assert!(!retryable(&p));
        assert!(retryable(&answer(503, b"<html>").expect_err("refused")));
        assert!(retryable(&answer(429, b"").expect_err("refused")));
        assert_eq!(
            answer(200, b"x").expect_err("refused").codes(),
            ["apps.apple.answer"]
        );
    }

    #[test]
    fn a_certificate_is_known_by_its_key() {
        let key = [3u8; 40];
        let content = STANDARD.encode([&[1u8, 2][..], &key, &[4]].concat());
        let row = |c: &str| json!({"id": "C1", "attributes": {"serialNumber": "01", "expirationDate": "2027-12-25T00:00:00.000+00:00", "certificateContent": c}});
        let v = json!({"data": [row(&STANDARD.encode([9u8; 60])), row(&content)]});
        let found = read_certificates(&v, &key);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].content, content);
        assert!(read_certificates(&v, &[5; 40]).is_empty());
        assert!(read_certificate(&json!({"data": row(&content)}), &[5; 40]).is_err());
        assert!(!found[0].is_for(&[]));
    }

    #[test]
    fn a_profile_must_read_whole() {
        let d = |content: &str, uuid: &str, state: &str| {
            json!({"data": {"id": "P1", "attributes": {
            "uuid": uuid, "name": "n", "expirationDate": "2027", "profileContent": content, "profileState": state}}})
        };
        let uuid = "00000000-0000-0000-0000-000000000001";
        assert!(read_profile(&d("AAAA", uuid, "ACTIVE")).is_ok());
        assert!(read_profile(&d("", uuid, "ACTIVE")).is_err());
        assert!(read_profile(&d("AAAA", "../x", "ACTIVE")).is_err());
        assert!(read_profile(&d("AAAA", uuid, "INVALID")).is_err());
    }

    #[test]
    fn a_name_apple_would_refuse_is_made_plain() {
        let a = register_bundle("test.example.app", "Person B's  app!");
        assert_eq!(
            a.body.expect("body")["data"]["attributes"]["name"],
            "Person B s app"
        );
        assert_eq!(
            register_bundle("x", "!").body.expect("body")["data"]["attributes"]["name"],
            "App"
        );
    }

    #[test]
    fn the_highest_number_is_a_number_not_a_word() {
        let v = json!({"data": [
            {"attributes": {"version": "9"}}, {"attributes": {"version": "41"}},
            {"attributes": {"version": "1.2"}}]});
        assert_eq!(read_highest(&v), Some(41));
        assert_eq!(read_highest(&json!({"data": []})), None);
    }
}
