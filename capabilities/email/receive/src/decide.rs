//! What becomes of one message Email Routing hands over, decided from its envelope before a
//! byte is stored: rejected (with a reason safe to send back), or stored in a mailbox and
//! perhaps forwarded. The catch-all is a setting: off, mail to an address that is not listed
//! is rejected.

use serde::{Deserialize, Serialize};

use crate::codes;
use crate::settings::{CATCH_ALL, Scope, Settings, domain_of};

/// The header every forward carries, naming the space, so a message that comes back is never
/// forwarded again.
pub const LOOP_HEADER: &str = "X-Pigeon-Data";
/// The largest message Email Routing delivers, in bytes (25 MiB).
pub const ROUTING_MAX_MESSAGE: u64 = 25 * 1024 * 1024;
/// The largest message parsed whole in memory; a larger one takes the large path
/// (`mail_large_mime`'s `BUFFERED`).
pub const BUFFERED_MAX: u64 = 8 * 1024 * 1024;

/// The reason sent back when the space does not receive mail.
pub const NOT_SET_UP: &str = "this address is not set up";
/// The reason sent back when storing failed.
pub const NOT_STORED: &str = "the message could not be stored; try again later";
/// The reason sent back for a message over the size limit.
pub const TOO_LARGE: &str = "the message is larger than 25 MiB";
/// The reason sent back for an address that is not listed, with the catch-all off.
pub const UNKNOWN_ADDRESS: &str = "no such address here";
/// The reason sent back for a message with no bytes.
pub const EMPTY: &str = "the message is empty";

/// One message as Email Routing hands it over, before its bytes are read.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Envelope {
    /// The SMTP envelope sender.
    pub from: String,
    /// The SMTP envelope recipient.
    pub to: String,
    /// The message's size in bytes, as Email Routing states it (`rawSize`).
    pub size: u64,
    /// The values of every [`LOOP_HEADER`] it arrived with.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub loop_marks: Vec<String>,
}

/// What the host knows of the space when a message arrives.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Context {
    /// The space's id, carried in the forward's [`LOOP_HEADER`].
    pub space: String,
    /// The space's primary zone, the domain when the settings name none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub primary_zone: Option<String>,
    /// Whether Email Routing has verified the forward destination; unknown when `None`
    /// (forwarded, and a refusal is recorded as the delivery's outcome).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verified: Option<bool>,
}

/// How the message's bytes are taken in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Path {
    /// Read whole, hashed and parsed in memory ([`crate::store::store`]).
    Buffered,
    /// Streamed to the bucket in parts, then parsed by ranges ([`crate::large::Large`]).
    Large,
}

/// Why a message is stored where it is, and forwarded or not.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Why {
    /// The recipient is a listed address.
    Listed,
    /// Not listed: the catch-all stores it.
    CatchAll,
    /// Forwarded: a listed address, scope `listed`.
    ForwardListed,
    /// Forwarded: scope `all`.
    ForwardAll,
    /// Not forwarded: no destination is set.
    NoForward,
    /// Not forwarded: the catch-all's mail, scope `listed`.
    NotListed,
    /// Not forwarded: it came back through this space's own forward.
    Loop,
    /// Not forwarded: the destination is the recipient, or on the receiving domain.
    SelfForward,
    /// Not forwarded: Email Routing has not verified the destination.
    Unverified,
}

/// The forward to make once the message is stored.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Forward {
    pub to: String,
    /// The header to add: [`LOOP_HEADER`] with the space's id.
    pub header: Header,
}

/// A header a forward adds.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Header {
    pub name: String,
    pub value: String,
}

/// What becomes of a message.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "verdict", rename_all = "snake_case")]
pub enum Decision {
    /// Not stored: the sender gets a bounce with `reason`, which is safe to send.
    Reject { code: String, reason: String },
    /// Stored in `mailbox`, then forwarded when `forward` says so.
    Accept {
        /// The receiving domain.
        domain: String,
        /// The recipient's local part when listed, else [`CATCH_ALL`].
        mailbox: String,
        /// The recipient, normalised (lowercase, no angle brackets).
        to: String,
        path: Path,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        forward: Option<Forward>,
        /// It came back through this space's own forward.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        looped: bool,
        why: Vec<Why>,
    },
}

impl Decision {
    fn reject(code: pigeon_kit::Code, reason: &str) -> Decision {
        Decision::Reject {
            code: code.as_str().to_owned(),
            reason: reason.to_owned(),
        }
    }

    /// Whether it stores the message.
    pub fn accepted(&self) -> bool {
        matches!(self, Decision::Accept { .. })
    }
}

/// The recipient normalised: trimmed, angle brackets removed, lowercase.
pub fn normal_address(a: &str) -> String {
    a.trim().trim_matches(['<', '>']).to_ascii_lowercase()
}

/// Whether a message whose [`LOOP_HEADER`] values are `marks` was already forwarded by
/// `space`.
pub fn looped(space: &str, marks: &[String]) -> bool {
    marks
        .iter()
        .flat_map(|m| m.split(','))
        .any(|m| m.trim() == space)
}

/// The listed local part `to` names on `domain`, without its `+tag`; `None` when it names
/// another domain or no listed address.
pub fn listed_local(settings: &Settings, domain: &str, to: &str) -> Option<String> {
    let (local, d) = to.rsplit_once('@')?;
    if d != domain {
        return None;
    }
    let base = local.split_once('+').map_or(local, |(base, _)| base);
    settings.listed(base).then(|| base.to_owned())
}

/// Decides for one message from its envelope; `settings` is `None` when the space does not
/// receive mail.
///
/// With one mail domain (no `domains`), that domain is the receiving one whatever the
/// recipient's: mail to another domain is the catch-all's. With `domains`, the recipient's
/// domain is the receiving one and its settings are [`Settings::for_domain`]'s; a recipient on
/// a domain that is not a mail domain is an unknown address. A destination on any mail domain
/// is a self-forward.
pub fn decide(settings: Option<&Settings>, cx: &Context, envelope: &Envelope) -> Decision {
    let Some(all) = settings else {
        return Decision::reject(codes::NOT_SET_UP, NOT_SET_UP);
    };
    let primary = cx.primary_zone.as_deref();
    let mail_domains = all.mail_domains(primary);
    if mail_domains.is_empty() {
        return Decision::reject(codes::NOT_SET_UP, NOT_SET_UP);
    }
    if envelope.size == 0 {
        return Decision::reject(codes::EMPTY, EMPTY);
    }
    if envelope.size > ROUTING_MAX_MESSAGE {
        return Decision::reject(codes::TOO_LARGE, TOO_LARGE);
    }
    let to = normal_address(&envelope.to);
    let own;
    let (settings, domain) = if all.domains.is_empty() {
        (all, mail_domains[0].clone())
    } else {
        let recipient = domain_of(&to).unwrap_or_default();
        let Some(s) = all.for_domain(&recipient, primary) else {
            return Decision::reject(codes::UNKNOWN_ADDRESS, UNKNOWN_ADDRESS);
        };
        own = s;
        (&own, recipient)
    };
    let mut why = Vec::new();
    let mailbox = match listed_local(settings, &domain, &to) {
        Some(local) => {
            why.push(Why::Listed);
            local
        }
        None if settings.catch_all => {
            why.push(Why::CatchAll);
            CATCH_ALL.to_owned()
        }
        None => return Decision::reject(codes::UNKNOWN_ADDRESS, UNKNOWN_ADDRESS),
    };
    let is_looped = looped(&cx.space, &envelope.loop_marks);
    let forward = match &settings.forward_to {
        None => {
            why.push(Why::NoForward);
            None
        }
        Some(_) if is_looped => {
            why.push(Why::Loop);
            None
        }
        Some(dest)
            if *dest == to
                || domain_of(dest).is_some_and(|d| d == domain || mail_domains.contains(&d)) =>
        {
            why.push(Why::SelfForward);
            None
        }
        Some(_) if mailbox == CATCH_ALL && settings.forward_scope == Scope::Listed => {
            why.push(Why::NotListed);
            None
        }
        Some(_) if cx.verified == Some(false) => {
            why.push(Why::Unverified);
            None
        }
        Some(dest) => {
            why.push(match settings.forward_scope {
                Scope::Listed => Why::ForwardListed,
                Scope::All => Why::ForwardAll,
            });
            Some(Forward {
                to: dest.clone(),
                header: Header {
                    name: LOOP_HEADER.to_owned(),
                    value: cx.space.clone(),
                },
            })
        }
    };
    let path = if envelope.size > BUFFERED_MAX {
        Path::Large
    } else {
        Path::Buffered
    };
    Decision::Accept {
        domain,
        mailbox,
        to,
        path,
        forward,
        looped: is_looped,
        why,
    }
}

/// The one local part a name lent for mail receives at: `mail@rough-pear.example.test` (and its
/// `+tag` forms), as `spaces.names` lends it.
pub const LENT_LOCAL: &str = "mail";

/// A message a lender's Worker handed over for a name it lends (`spaces.names`'
/// `LeaseTable::forward_mail`), raw, over HTTPS with the borrower's origin key, which the host
/// checks before this is asked.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Handover {
    /// The SMTP envelope sender, as the lender received it.
    pub from: String,
    /// The SMTP envelope recipient: `mail@<name>.<zone>` or `mail+tag@<name>.<zone>`.
    pub to: String,
    /// The lent name the mail is for: `rough-pear.example.test`, the receiving domain.
    pub domain: String,
}

/// The values of every [`LOOP_HEADER`] in `raw`'s header section (unfolded).
pub fn loop_marks(raw: &[u8]) -> Vec<String> {
    let text = String::from_utf8_lossy(raw);
    let mut headers: Vec<String> = Vec::new();
    for line in text.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if line.is_empty() {
            break;
        }
        match headers.last_mut() {
            Some(last) if line.starts_with([' ', '\t']) => last.push_str(line),
            _ => headers.push(line.to_owned()),
        }
    }
    headers
        .iter()
        .filter_map(|h| h.split_once(':'))
        .filter(|(name, _)| name.trim().eq_ignore_ascii_case(LOOP_HEADER))
        .map(|(_, value)| value.trim().to_owned())
        .collect()
}

/// Decides for a message a lender handed over: the same path as one from Email Routing
/// ([`decide`]), its domain the lent name's and its size and loop marks read from the raw
/// bytes. Only `mail@` (and `mail+tag@`) the lent name is received, in the `mail` mailbox; any
/// other recipient is rejected as an unknown address, as for a name never given.
pub fn handover(settings: Option<&Settings>, cx: &Context, h: &Handover, raw: &[u8]) -> Decision {
    let Some(settings) = settings else {
        return Decision::reject(codes::NOT_SET_UP, NOT_SET_UP);
    };
    let domain = h.domain.trim().trim_end_matches('.').to_ascii_lowercase();
    let to = normal_address(&h.to);
    let lent = to.rsplit_once('@').is_some_and(|(local, d)| {
        d == domain && local.split_once('+').map_or(local, |(base, _)| base) == LENT_LOCAL
    });
    if !lent {
        return Decision::reject(codes::UNKNOWN_ADDRESS, UNKNOWN_ADDRESS);
    }
    let mut s = settings.clone();
    s.domain = Some(domain);
    s.addresses = vec![LENT_LOCAL.to_owned()];
    s.domains.clear();
    let envelope = Envelope {
        from: h.from.clone(),
        to,
        size: u64::try_from(raw.len()).unwrap_or(u64::MAX),
        loop_marks: loop_marks(raw),
    };
    decide(Some(&s), cx, &envelope)
}
