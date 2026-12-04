//! Mailbox names: modified UTF-7 (RFC 3501 5.1.3) both ways, and a `LIST` entry as a
//! [`Mailbox`], by the platform's rules (`ingest/mail_backfill/imap.rs`): a raw name of
//! printable ASCII within [`MAX_MAILBOX_BYTES`], `INBOX` in its canonical case, the
//! special-use attributes, and `\Noselect` / `\NonExistent` kept as the reason it is skipped.

use base64::Engine;
use base64::engine::general_purpose::STANDARD_NO_PAD;
use pigeon_email::{MAX_MAILBOX_BYTES, Mailbox, Skip};
use pigeon_kit::Problems;

use crate::codes::{self, problem};
use crate::parse::ListEntry;

/// The shown name of a raw (modified UTF-7) mailbox name, or none if it does not decode.
pub fn decode_name(raw: &str) -> Option<String> {
    let mut output = String::new();
    let mut rest = raw;
    while let Some((plain, encoded)) = rest.split_once('&') {
        output.push_str(plain);
        let (encoded, after) = encoded.split_once('-')?;
        if encoded.is_empty() {
            output.push('&');
        } else {
            if !encoded
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'+' | b','))
            {
                return None;
            }
            let bytes = STANDARD_NO_PAD.decode(encoded.replace(',', "/")).ok()?;
            if bytes.len() % 2 != 0 {
                return None;
            }
            let units = bytes
                .chunks_exact(2)
                .map(|w| u16::from_be_bytes([w[0], w[1]]));
            for character in char::decode_utf16(units) {
                let character = character.ok()?;
                if character.is_ascii() || character.is_control() {
                    return None;
                }
                output.push(character);
            }
        }
        rest = after;
    }
    output.push_str(rest);
    Some(output)
}

/// The raw (modified UTF-7) form of a shown name: what `EXAMINE` sends for a name a person
/// typed.
pub fn encode_name(name: &str) -> String {
    let mut out = String::new();
    let mut run: Vec<u16> = Vec::new();
    let flush = |run: &mut Vec<u16>, out: &mut String| {
        if run.is_empty() {
            return;
        }
        let bytes: Vec<u8> = run.iter().flat_map(|u| u.to_be_bytes()).collect();
        out.push('&');
        out.push_str(&STANDARD_NO_PAD.encode(bytes).replace('/', ","));
        out.push('-');
        run.clear();
    };
    for c in name.chars() {
        if (' '..='~').contains(&c) {
            flush(&mut run, &mut out);
            if c == '&' {
                out.push_str("&-");
            } else {
                out.push(c);
            }
        } else {
            let mut units = [0u16; 2];
            run.extend_from_slice(c.encode_utf16(&mut units));
        }
    }
    flush(&mut run, &mut out);
    out
}

/// A `LIST` entry as a mailbox: `email.imap.protocol` for a raw name that is not printable
/// ASCII, too long, or does not decode.
pub fn mailbox(entry: &ListEntry) -> Result<Mailbox, Problems> {
    let bad = |why: &str| problem(codes::PROTOCOL, format!("an IMAP mailbox name {why}"));
    let raw = String::from_utf8(entry.name.clone()).map_err(|_| bad("is not ASCII"))?;
    let mut skip = None;
    for flag in &entry.flags {
        if flag.eq_ignore_ascii_case("\\Noselect") && skip.is_none() {
            skip = Some(Skip::Noselect);
        } else if flag.eq_ignore_ascii_case("\\NonExistent") {
            skip = Some(Skip::Nonexistent);
        }
    }
    if raw.is_empty() && skip.is_none() {
        return Err(bad("is empty"));
    }
    if raw.len() > MAX_MAILBOX_BYTES || !raw.bytes().all(|b| (b' '..=b'~').contains(&b)) {
        return Err(bad("is not printable ASCII within the limit"));
    }
    let name = decode_name(&raw).ok_or_else(|| bad("is not modified UTF-7"))?;
    if name.len() > MAX_MAILBOX_BYTES {
        return Err(bad("is too long once decoded"));
    }
    let raw = if raw.eq_ignore_ascii_case(pigeon_email::INBOX) {
        pigeon_email::INBOX.to_owned()
    } else {
        raw
    };
    let name = if raw == pigeon_email::INBOX {
        raw.clone()
    } else {
        name
    };
    Ok(Mailbox {
        raw,
        name,
        special_use: entry.special_use(),
        skip,
    })
}

/// What a refused command's text says: throttled (`[LIMIT]`, `[UNAVAILABLE]`, "rate limit",
/// "throttl", "too many"), or the request's own `fallback`.
pub fn rejection(text: &str, fallback: pigeon_kit::Code) -> pigeon_kit::Code {
    let upper = text.to_ascii_uppercase();
    if [
        "[LIMIT",
        "[UNAVAILABLE",
        "RATE LIMIT",
        "THROTTL",
        "TOO MANY",
    ]
    .iter()
    .any(|needle| upper.contains(needle))
    {
        codes::THROTTLED
    } else {
        fallback
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_round_trip() {
        for name in [
            "INBOX",
            "Entw\u{fc}rfe",
            "A & B",
            "\u{65e5}\u{672c}\u{8a9e}",
            "Caf\u{e9}/2025 \u{1f4e7}",
        ] {
            let raw = encode_name(name);
            assert!(raw.is_ascii(), "{raw}");
            assert_eq!(decode_name(&raw).as_deref(), Some(name), "{raw}");
        }
        assert_eq!(encode_name("Entw\u{fc}rfe"), "Entw&APw-rfe");
        assert_eq!(decode_name("&Jjo-!"), Some("\u{263a}!".into()));
        assert_eq!(decode_name("&-"), Some("&".into()));
        assert_eq!(
            decode_name("&AGE-"),
            None,
            "an ASCII character encoded is refused"
        );
        assert_eq!(decode_name("&unterminated"), None);
    }

    #[test]
    fn throttles_are_recognised() {
        assert_eq!(
            rejection("[LIMIT] slow down", codes::TRANSIENT),
            codes::THROTTLED
        );
        assert_eq!(
            rejection("Too many simultaneous connections", codes::AUTH),
            codes::THROTTLED
        );
        assert_eq!(
            rejection("[AUTHENTICATIONFAILED] no", codes::AUTH),
            codes::AUTH
        );
    }
}
