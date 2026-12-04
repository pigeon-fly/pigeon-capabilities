//! Labels never generated nor lent (design.md, "Reserved labels"): those `web.routes` keeps
//! for a zone's own uses, the DNS and mail service labels, and what would pass for the
//! platform or its people. A lending space's own used labels are added per zone
//! ([`crate::Taken`]); the platform's zone adds the platform's reserved labels as `extra`.

/// Reserved in every lending zone, beyond `web.routes`' own (`www`, `mail`, `api`, `console`,
/// `admin`, …).
pub const RESERVED: &[&str] = &[
    // DNS, mail and certificates.
    "_dmarc",
    "_domainkey",
    "_acme-challenge",
    "_mta-sts",
    "_pigeon",
    "mta-sts",
    "autoconfig",
    "autodiscover",
    "ns",
    "ns1",
    "ns2",
    "smtp",
    "imap",
    "pop",
    "pop3",
    "webmail",
    "ftp",
    "localhost",
    "wpad",
    "vpn",
    // What would pass for the platform, its people or its money.
    "pigeon",
    "platform",
    "dashboard",
    "account",
    "accounts",
    "billing",
    "pay",
    "secure",
    "help",
    "support",
    "docs",
    "root",
    "origin",
    "proxy",
    // What a lending space may want for itself.
    "static",
    "assets",
    "files",
    "media",
    "blog",
    "shop",
    "dev",
    "staging",
    "test",
    "beta",
];

/// Words that sound like a reserved label; never in the word lists.
pub const HOMOPHONES: &[&str] = &["male", "maile", "aye", "eye", "wee"];

/// Whether `label` is reserved in every zone (this list and `web.routes`').
pub fn is_reserved(label: &str) -> bool {
    RESERVED.contains(&label) || pigeon_web_routes::names::RESERVED_LABELS.contains(&label)
}
