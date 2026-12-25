//! One push, whole but for the send: a card waits for its owner (docs/apps.md, "Push"). The
//! provider token signed with the space's key, the request for each device, and what comes of
//! each answer. The host holds the key and the devices and sends; nothing here prints either.

use std::fmt;

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use p256::ecdsa::signature::Signer as _;
use p256::ecdsa::{Signature, SigningKey};
use p256::pkcs8::DecodePrivateKey as _;
use pigeon_kit::{Problem, Problems};
use serde::Deserialize;
use serde_json::json;

use crate::apns::{self, Action, PushType};
use crate::{codes, refused};

/// How long one provider token is made for, in seconds: APNs refuses one replaced within
/// [`apns::TOKEN_MIN_REFRESH_SECS`] and one over an hour old, and this lies between.
pub const TOKEN_WINDOW_SECS: u64 = 30 * 60;

/// The title of the push, and all it says.
pub const TITLE: &str = "Approval waiting";
/// Its body: never a card's contents.
pub const BODY: &str = "Open the app to review it.";

/// A `.p8` file is a few hundred bytes; anything over this is not one.
const MAX_KEY_TEXT: usize = 4096;
const BEGIN: &str = "-----BEGIN PRIVATE KEY-----";
const END: &str = "-----END PRIVATE KEY-----";

fn key_problem(why: &str) -> Problems {
    Problems::one(Problem::error(codes::KEY, why))
}

/// The P-256 key of a `.p8` file's text: PKCS#8, PEM. Its line breaks may be lost (a value
/// pasted into one line). A refusal never quotes the text.
fn signing_key(p8: &str) -> Result<SigningKey, Problems> {
    let no = || key_problem("the APNs key is not a .p8 file's text (PKCS#8 PEM, P-256)");
    if p8.len() > MAX_KEY_TEXT {
        return Err(no());
    }
    let inner = p8
        .trim()
        .strip_prefix(BEGIN)
        .and_then(|s| s.strip_suffix(END))
        .ok_or_else(no)?;
    let text: String = inner.chars().filter(|c| !c.is_ascii_whitespace()).collect();
    let der = STANDARD.decode(text).map_err(|_| no())?;
    SigningKey::from_pkcs8_der(&der).map_err(|_| no())
}

/// Whether `id` has the form of a key id or a team id: 10 letters and digits.
fn is_apple_id(id: &str) -> bool {
    id.len() == 10 && id.bytes().all(|b| b.is_ascii_alphanumeric())
}

/// When the token used at `now_secs` was issued: the start of its [`TOKEN_WINDOW_SECS`]. With a
/// deterministic signature every host makes the same token for the whole window, so none is
/// kept and APNs sees no more than one new token a window.
pub fn token_issued_at(now_secs: u64) -> u64 {
    now_secs - now_secs % TOKEN_WINDOW_SECS
}

/// The provider token to send with at `now_secs`: signed ES256 (RFC 6979, so no randomness)
/// with the `.p8` text the host holds and passes in.
pub fn provider_token(
    p8: &str,
    key_id: &str,
    team_id: &str,
    now_secs: u64,
) -> Result<String, Problems> {
    if !is_apple_id(key_id) || !is_apple_id(team_id) {
        return Err(key_problem(
            "the APNs key id and the team id are 10 letters and digits each",
        ));
    }
    let key = signing_key(p8)?;
    let input = apns::signing_input(key_id, team_id, token_issued_at(now_secs));
    let sig: Signature = key.sign(input.as_bytes());
    Ok(format!(
        "{input}.{}",
        URL_SAFE_NO_PAD.encode(sig.to_bytes())
    ))
}

/// One request to APNs: a `POST`, with the provider token as its bearer. Its `Debug` leaves
/// out the URL, which holds the device token.
#[derive(Clone, PartialEq, Eq)]
pub struct Send {
    pub url: String,
    pub headers: Vec<(&'static str, String)>,
    pub payload: String,
}

impl fmt::Debug for Send {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Send")
            .field("headers", &self.headers)
            .field("payload", &self.payload)
            .finish_non_exhaustive()
    }
}

/// The push that says card `card` waits, for the device `device_token` of `environment`, on
/// the app `bundle_id`. It carries the card's id and nothing of its contents; the id is its
/// collapse id too, so a device shows a card once; APNs lets it go at `expires_secs`, when the
/// card no longer waits.
pub fn approval_waiting(
    bundle_id: &str,
    environment: &str,
    device_token: &str,
    card: &str,
    expires_secs: u64,
) -> Result<Send, Problems> {
    let host = apns::host(environment).ok_or_else(|| refused("no such APNs environment"))?;
    if !apns::is_device_token(device_token) {
        return Err(refused("the device token is not 64 to 200 hex characters"));
    }
    if card.is_empty()
        || card.len() > 64
        || !card
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    {
        return Err(refused(
            "a card's id is 1 to 64 letters, digits, `-`, `_` or `.`",
        ));
    }
    if bundle_id.is_empty() {
        return Err(refused("the app has no bundle id"));
    }
    let apps = [(String::new(), bundle_id.to_owned())];
    let mut headers = apns::headers(&apps, "", PushType::Alert, Some(card))?;
    headers.push(("apns-expiration", expires_secs.to_string()));
    Ok(Send {
        url: format!("https://{host}/3/device/{device_token}"),
        headers,
        payload: apns::payload(
            PushType::Alert,
            Some((TITLE, BODY)),
            Some(&json!({ "card": card })),
        )?,
    })
}

/// What comes of an answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum After {
    /// It was taken.
    Sent,
    /// The device is gone, or never was one: forget it.
    Drop,
    /// APNs failed: try again, a few times.
    Retry,
    /// The key, the team or the topic is wrong: no other send would be taken.
    Stop,
    /// Not sent, and nothing to do about it.
    Leave,
}

/// An answer's body: why, and for a device that is gone, since when.
#[derive(Default, Deserialize)]
struct Said {
    #[serde(default)]
    reason: String,
    #[serde(default)]
    timestamp: Option<u64>,
}

/// What comes of the answer (`status`, `body`) to a send to a device registered at
/// `registered_ms`, and APNs's reason as a word safe to log.
pub fn after(status: u16, body: &[u8], registered_ms: u64) -> (After, String) {
    let said: Said = serde_json::from_slice(body).unwrap_or_default();
    let after = match apns::action(status, &said.reason) {
        Action::Ok => After::Sent,
        Action::MarkDevice => After::Drop,
        Action::DeleteIfNewer if apns::drop_on_gone(said.timestamp, registered_ms) => After::Drop,
        Action::Retry => After::Retry,
        // The token is this window's: another would be refused alike, or too soon.
        Action::StopReport | Action::RefreshToken | Action::KeepTokenReport => After::Stop,
        _ => After::Leave,
    };
    let word: String = said
        .reason
        .chars()
        .filter(char::is_ascii_alphabetic)
        .take(40)
        .collect();
    (after, word)
}

#[cfg(test)]
mod tests {
    use p256::ecdsa::VerifyingKey;
    use p256::ecdsa::signature::Verifier as _;
    use serde_json::Value;

    use super::*;

    /// The PKCS#8 of a key made for these tests from the bytes 7, 7, …: no key of anyone's.
    fn p8(secret: &[u8; 32]) -> String {
        let key = SigningKey::from_slice(secret).expect("a key");
        let point = key.verifying_key().to_encoded_point(false);
        // SEQUENCE { 0, { ecPublicKey, prime256v1 }, OCTET STRING { ECPrivateKey } }
        let mut der =
            hex_bytes("308187020100301306072a8648ce3d020106082a8648ce3d030107046d306b0201010420");
        der.extend_from_slice(secret);
        der.extend_from_slice(&[0xa1, 0x44, 0x03, 0x42, 0x00]);
        der.extend_from_slice(point.as_bytes());
        let text = STANDARD.encode(der);
        let lines: Vec<&str> = text
            .as_bytes()
            .chunks(64)
            .map(|c| std::str::from_utf8(c).expect("ascii"))
            .collect();
        format!("{BEGIN}\n{}\n{END}\n", lines.join("\n"))
    }

    fn hex_bytes(s: &str) -> Vec<u8> {
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).expect("hex"))
            .collect()
    }

    const NOW: u64 = 1_796_378_400 + 1_799;
    const KEY_ID: &str = "KEY0000000";
    const TEAM: &str = "0000000000";

    #[test]
    fn a_provider_token_verifies_and_is_the_same_for_its_window() {
        let key = p8(&[7; 32]);
        let t = provider_token(&key, KEY_ID, TEAM, NOW).expect("signed");
        let parts: Vec<&str> = t.split('.').collect();
        let part = |i: usize| -> Value {
            serde_json::from_slice(&URL_SAFE_NO_PAD.decode(parts[i]).expect("b64")).expect("json")
        };
        assert_eq!(part(0), json!({"alg": "ES256", "kid": KEY_ID}));
        assert_eq!(part(1), json!({"iss": TEAM, "iat": 1_796_378_400}));
        let sig = Signature::from_slice(&URL_SAFE_NO_PAD.decode(parts[2]).expect("b64"))
            .expect("a signature");
        let public = VerifyingKey::from(&SigningKey::from_slice(&[7; 32]).expect("a key"));
        assert!(
            public
                .verify(format!("{}.{}", parts[0], parts[1]).as_bytes(), &sig)
                .is_ok()
        );
        // The same all the window, another the next one, never sooner than APNs allows.
        assert_eq!(
            t,
            provider_token(&key, KEY_ID, TEAM, NOW - 1_799).expect("signed")
        );
        assert_ne!(
            t,
            provider_token(&key, KEY_ID, TEAM, NOW + 1).expect("signed")
        );
        const { assert!(TOKEN_WINDOW_SECS >= apns::TOKEN_MIN_REFRESH_SECS) };
        const { assert!(TOKEN_WINDOW_SECS <= apns::TOKEN_REUSE_SECS) };
        // Its line breaks lost, as a one-line field leaves it.
        let flat = key.replace('\n', "");
        assert_eq!(t, provider_token(&flat, KEY_ID, TEAM, NOW).expect("signed"));
    }

    #[test]
    fn a_key_that_does_not_read_is_refused_without_a_word_of_it() {
        let key = p8(&[7; 32]);
        let short = key.replace("MIGH", "MIG");
        for bad in [
            "",
            "secret-text",
            short.as_str(),
            &key[..80],
            &"A".repeat(5000),
        ] {
            let e = provider_token(bad, KEY_ID, TEAM, NOW).expect_err("refused");
            assert_eq!(e.iter().next().map(|p| p.code.clone()), Some(codes::KEY));
            assert!(bad.is_empty() || !e.to_string().contains(bad), "{e}");
        }
        assert!(provider_token(&key, "short", TEAM, NOW).is_err());
        assert!(provider_token(&key, KEY_ID, "a team", NOW).is_err());
    }

    #[test]
    fn the_push_names_the_card_and_nothing_else() {
        let token = "ab".repeat(32);
        let s = approval_waiting(
            "test.example.app",
            "production",
            &token,
            "00aa",
            1_796_464_800,
        )
        .expect("a push");
        assert_eq!(
            s.url,
            format!("https://api.push.apple.com/3/device/{token}")
        );
        assert_eq!(
            serde_json::from_str::<Value>(&s.payload).expect("json"),
            json!({"aps": {"alert": {"title": TITLE, "body": BODY}}, "card": "00aa"})
        );
        let headers: Vec<(&str, &str)> = s.headers.iter().map(|(k, v)| (*k, v.as_str())).collect();
        assert_eq!(
            headers,
            [
                ("apns-topic", "test.example.app"),
                ("apns-push-type", "alert"),
                ("apns-priority", "10"),
                ("apns-collapse-id", "00aa"),
                ("apns-expiration", "1796464800"),
            ]
        );
        assert!(!format!("{s:?}").contains(&token));
        for (env, tok, card) in [
            ("elsewhere", token.as_str(), "00aa"),
            ("production", "zz", "00aa"),
            ("production", token.as_str(), ""),
            ("production", token.as_str(), "a b"),
        ] {
            assert!(approval_waiting("test.example.app", env, tok, card, 0).is_err());
        }
        assert!(approval_waiting("", "production", &token, "00aa", 0).is_err());
    }

    #[test]
    fn an_answer_drops_retries_stops_or_leaves() {
        let said = |status, reason: &str| {
            after(status, format!(r#"{{"reason":"{reason}"}}"#).as_bytes(), 5).0
        };
        assert_eq!(after(200, b"", 5).0, After::Sent);
        assert_eq!(said(400, "BadDeviceToken"), After::Drop);
        assert_eq!(said(410, "Unregistered"), After::Drop);
        assert_eq!(
            after(410, br#"{"reason":"Unregistered","timestamp":6}"#, 5).0,
            After::Drop
        );
        // Registered again since APNs saw it go.
        assert_eq!(
            after(410, br#"{"reason":"Unregistered","timestamp":4}"#, 5).0,
            After::Leave
        );
        assert_eq!(said(503, "ServiceUnavailable"), After::Retry);
        assert_eq!(said(403, "InvalidProviderToken"), After::Stop);
        assert_eq!(said(400, "BadTopic"), After::Stop);
        assert_eq!(said(429, "TooManyRequests"), After::Leave);
        assert_eq!(after(418, b"not json", 5), (After::Leave, String::new()));
        assert_eq!(
            after(400, br#"{"reason":"Bad\n Topic 1"}"#, 5).1,
            "BadTopic"
        );
    }
}
