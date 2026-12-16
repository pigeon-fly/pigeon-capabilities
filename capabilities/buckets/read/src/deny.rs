//! What no grant may read, whatever it says: the runtime's own keys (`_pigeon/`: the
//! ledger, the console's records, staged artifacts), mail (under the space's mail prefix) and
//! a site's private pages (`_private/`). A bucket the Worker does not bind is never read
//! either: the host reads only through its own bindings ([`crate::codes::UNBOUND`]).

/// The runtime's own keys: the ledger (`_pigeon/ledger.json`), the console's records
/// (`_pigeon/console/`), staged artifacts (`_pigeon/stage/`).
pub const RUNTIME: &str = "_pigeon/";
/// A site's pages read only by a signed-in owner.
pub const PRIVATE: &str = "_private/";

/// Why `key` (or a listing's prefix) is never read, if it is not: under the runtime's own
/// keys, a site's private pages, or `mail` (the bucket's mail prefix, when it holds mail).
pub fn denied(key: &str, mail: Option<&str>) -> Option<&'static str> {
    if key.starts_with(RUNTIME) {
        Some("the runtime's own keys")
    } else if key.starts_with(PRIVATE) {
        Some("a site's private pages")
    } else if mail.is_some_and(|m| !m.is_empty() && key.starts_with(m)) {
        Some("the space's mail")
    } else {
        None
    }
}

/// Whether a listing's common prefix may be shown: one at or under a denied root is not.
/// (The objects of a listing are each checked with [`denied`]; a common prefix such as `_`,
/// above a denied root, is shown, and listing under it shows only what may be read.)
pub fn shown(prefix: &str, mail: Option<&str>) -> bool {
    denied(prefix, mail).is_none()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_denied_root_is_refused() {
        for key in [
            "_pigeon/ledger.json",
            "_pigeon/console/grants/g.json",
            "_pigeon/stage/abc",
            "_pigeon/",
            "_private/notes.html",
        ] {
            assert!(denied(key, None).is_some(), "{key}");
        }
        assert_eq!(
            denied("mail/2026/a.eml", Some("mail/")),
            Some("the space's mail")
        );
        assert_eq!(
            denied("mail/2026/a.eml", None),
            None,
            "no mail in this bucket"
        );
        assert_eq!(denied("mail/2026/a.eml", Some("")), None);
        for key in [
            "blobs/ab/cd",
            "ingest/runs/r1/report.json",
            "_pigeonx",
            "a/_pigeon/b",
        ] {
            assert_eq!(denied(key, Some("mail/")), None, "{key}");
        }
    }

    #[test]
    fn common_prefixes_above_a_root_are_shown() {
        assert!(!shown("_pigeon/", None));
        assert!(!shown("_private/", None));
        assert!(shown("_", None));
        assert!(!shown("mail/", Some("mail/")));
    }
}
