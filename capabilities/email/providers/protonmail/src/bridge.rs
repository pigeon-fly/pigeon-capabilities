//! Proton Mail Bridge: an IMAP server on this machine, so an IMAP preset (`email.imap`) with
//! its quirks: STARTTLS on a loopback port, and its own certificate, pinned exactly (no
//! authority signs it, and it names `localhost`). The host does the TLS; this says which
//! certificate to accept. Ported from `pigeon-cli`'s `mail-sync::session` (`fingerprint`,
//! `PinnedCertificate`) and `mail-import.py`'s Bridge defaults.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use pigeon_email_imap::{Endpoint, Preset, parse_preset};
use pigeon_kit::{Problem, Problems};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::codes;

const PRESET: &str = include_str!("../presets/bridge.toml");

/// Bridge's IMAP port unless the person changed it.
pub const PORT: u16 = 1143;

/// The Bridge preset.
pub fn preset() -> Result<Preset, Problems> {
    parse_preset(PRESET)
}

/// Whether `host` is this machine: Bridge listens on loopback only.
pub fn loopback(host: &str) -> bool {
    matches!(host, "127.0.0.1" | "::1" | "[::1]" | "localhost")
        || host.strip_prefix("127.").is_some_and(|rest| {
            rest.split('.').count() == 3 && rest.split('.').all(|o| o.parse::<u8>().is_ok())
        })
}

/// Where Bridge is: loopback, its port (1143 unless given), STARTTLS. `email.protonmail.host`
/// for any other host.
pub fn endpoint(host: Option<&str>, port: Option<u16>) -> Result<Endpoint, Problems> {
    let host = host.unwrap_or("127.0.0.1");
    if !loopback(host) {
        return Err(Problems::one(
            Problem::error(
                codes::HOST,
                "Proton Mail Bridge is reached on this machine only (127.0.0.1)",
            )
            .at_path("host"),
        ));
    }
    let port = port.unwrap_or(PORT);
    if port == 0 {
        return Err(Problems::one(
            Problem::error(codes::HOST, "the port is 1 to 65535").at_path("port"),
        ));
    }
    let p = preset()?;
    Ok(Endpoint {
        host: host.to_owned(),
        port,
        tls: p.tls,
    })
}

/// The DER bytes of the first certificate in a PEM text (Bridge's exported `cert.pem`).
pub fn pem_certificate(pem: &str) -> Result<Vec<u8>, Problems> {
    let unreadable = || {
        Problems::one(
            Problem::error(codes::PIN, "no certificate reads from the PEM given").at_path("pem"),
        )
    };
    let begin = "-----BEGIN CERTIFICATE-----";
    let end = "-----END CERTIFICATE-----";
    let start = pem.find(begin).ok_or_else(unreadable)? + begin.len();
    let stop = pem[start..].find(end).ok_or_else(unreadable)? + start;
    let body: String = pem[start..stop]
        .chars()
        .filter(|c| !c.is_ascii_whitespace())
        .collect();
    let der = STANDARD.decode(body).map_err(|_| unreadable())?;
    if der.is_empty() {
        return Err(unreadable());
    }
    Ok(der)
}

/// The SHA-256 fingerprint of a certificate's DER bytes as colon-separated upper-case hex
/// (`7F:2A:…`), for the person to compare with Bridge's.
pub fn fingerprint(der: &[u8]) -> String {
    Sha256::digest(der)
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect::<Vec<_>>()
        .join(":")
}

/// The certificate a run accepts: its fingerprint, which a snapshot may hold (it is public).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pin {
    pub sha256: String,
}

impl Pin {
    /// The pin of the first certificate in `pem`.
    pub fn of_pem(pem: &str) -> Result<Pin, Problems> {
        Ok(Pin {
            sha256: fingerprint(&pem_certificate(pem)?),
        })
    }

    /// Accepts exactly the pinned certificate (byte for byte, by digest), whatever it names.
    /// `email.protonmail.pin` for any other.
    pub fn check(&self, presented_der: &[u8]) -> Result<(), Problems> {
        let seen = fingerprint(presented_der);
        if seen.eq_ignore_ascii_case(&self.sha256) {
            Ok(())
        } else {
            Err(Problems::one(
                Problem::error(
                    codes::PIN,
                    "the server's certificate is not the Bridge certificate pinned",
                )
                .with("pinned", self.sha256.clone())
                .with("presented", seen)
                .ask_person(),
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_preset_is_bridge() {
        let p = preset().expect("it reads");
        assert_eq!(p.port, PORT);
        assert_eq!(p.tls, pigeon_email_imap::Tls::Starttls);
        assert!(p.quirks.iter().any(|q| q == "pinned_certificate"));
    }

    #[test]
    fn bridge_is_loopback_only() {
        assert!(endpoint(None, None).is_ok());
        assert!(endpoint(Some("127.0.0.2"), Some(1144)).is_ok());
        assert!(endpoint(Some("example.test"), None).is_err());
        assert!(endpoint(Some("127.0.0"), None).is_err());
    }

    #[test]
    fn a_pin_accepts_only_its_certificate() {
        let pem = "-----BEGIN CERTIFICATE-----\nAAECAwQF\n-----END CERTIFICATE-----\n";
        let pin = Pin::of_pem(pem).expect("a pin");
        assert!(pin.check(&[0, 1, 2, 3, 4, 5]).is_ok());
        assert!(pin.check(&[0, 1, 2]).is_err());
        assert_eq!(pin.sha256.len(), 32 * 3 - 1);
        assert!(pem_certificate("no pem").is_err());
    }
}
