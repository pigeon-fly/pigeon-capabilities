//! Delegation grants hosted (plan.md B7; design.md, "Delegation: agents deciding for you"):
//! the person makes, renews and widens a grant with the passkey, and revokes it, or stops an
//! approval a delegate made under it while it is held, signed in (open question 25: both only
//! narrow).
//!
//! - **Making, renewing, widening** ([`GRANT_BEGIN`], [`GRANT_FINISH`]): the grant (as
//!   `approvals.grants` keeps it, or one of its presets) and the proposer keys it names, by key
//!   id, as the delegate or as proposers. The begin answers the passkey's options and the card
//!   the person reads (what is allowed and, apart, what never is); the finish takes the same
//!   grant with the assertion. A grant id made again is renewed or widened, its uses and history
//!   kept.
//! - **Revoking** ([`GRANT_REVOKE`], `{id}`): at once; approvals not yet run under it are
//!   refused when they would run.
//! - **Stopping** ([`PROPOSAL_STOP`], `{id, reason}`): an approval a delegate made, during its
//!   hold; it never runs.
//! - **Approving for the person** ([`approve_delegated_path`]): a delegate's proposer key,
//!   `{grant, reason}`; held for the grant's hold before the executor checks it again and runs
//!   it.

use super::esc;

/// The owner, signed in: `{grant | preset, keys}` gets the card and the passkey's options.
pub const GRANT_BEGIN: &str = "/_pigeon/console/grants/begin";
/// `{grant, keys, assertion}`: the grant kept.
pub const GRANT_FINISH: &str = "/_pigeon/console/grants/finish";
/// `{id}`: revoked at once, signed in.
pub const GRANT_REVOKE: &str = "/_pigeon/console/grants/revoke";
/// The grants as JSON, for the owner and the proposer keys (the command line).
pub const GRANTS: &str = "/_pigeon/console/grants";
/// `{id, reason}`: a held approval stopped, signed in.
pub const PROPOSAL_STOP: &str = "/_pigeon/console/proposals/stop";
/// Settings' Grants: [`grants_section`].
pub const SETTINGS_GRANTS: &str = "/_pigeon/console/view/grants";

/// The prefix of a delegate's approval: `<prefix><proposal id>/approve-delegated`.
pub const PROPOSALS_PREFIX: &str = "/_pigeon/console/proposals/";
/// The suffix of a delegate's approval.
pub const APPROVE_DELEGATED: &str = "/approve-delegated";

/// Where a delegate approves proposal `id` under a grant.
pub fn approve_delegated_path(id: &str) -> String {
    format!("{PROPOSALS_PREFIX}{id}{APPROVE_DELEGATED}")
}

/// The proposal a delegate's approval path names, if `path` is one.
pub fn approve_delegated_id(path: &str) -> Option<&str> {
    let id = path
        .strip_prefix(PROPOSALS_PREFIX)?
        .strip_suffix(APPROVE_DELEGATED)?;
    (!id.is_empty() && id.bytes().all(|b| b.is_ascii_hexdigit())).then_some(id)
}

/// An approval a delegate made for the person, while it is held: on its card, with Stop.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeldView<'a> {
    pub by: &'a str,
    pub grant: &'a str,
    pub reason: &'a str,
    pub until_ms: i64,
    /// Whole minutes until it may run, rounded up.
    pub runs_in_min: i64,
}

/// The words a held approval is shown with: "approved for you by … under grant …; runs in N
/// min".
pub fn held_words(h: &HeldView<'_>) -> String {
    format!(
        "approved for you by {} under grant {}; runs in {} min",
        h.by, h.grant, h.runs_in_min
    )
}

/// A held approval on its card: who approved it for the person, under which grant, why, when
/// it runs, and Stop.
pub fn held_html(id: &str, h: &HeldView<'_>, now_ms: i64) -> String {
    format!(
        "<div class=\"foot held\" role=\"status\"><span><b>{}</b>{}<span class=\"sub\">It \
         runs {} unless you stop it.</span></span><span class=\"acts\"><button type=\"button\" \
         class=\"btn\" data-stop=\"{}\">Stop</button></span></div>\n",
        esc(&format!(
            "Approved for you by {} under grant {}",
            h.by, h.grant
        )),
        if h.reason.is_empty() {
            String::new()
        } else {
            format!(": {}", esc(h.reason))
        },
        super::times::until_in_text(h.until_ms, now_ms),
        esc(id),
    )
}

/// A grant as Settings shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GrantView<'a> {
    pub id: &'a str,
    pub delegate: &'a str,
    /// What `approvals.grants::lines` says of it: what is allowed, how, and apart, what never
    /// is.
    pub lines: &'a [String],
    /// The proposer keys it names, by key id, and as whom.
    pub keys: Vec<(&'a str, &'a str)>,
    pub expires_ms: i64,
    pub uses_left: u32,
    pub revoked_ms: Option<i64>,
    pub expired: bool,
}

/// Settings' Grants: each grant's card with Revoke while it stands, and a field to make,
/// renew or widen one (its JSON, or a preset's) that is read back as a card before the
/// passkey.
pub fn grants_section(grants: &[GrantView<'_>], now_ms: i64) -> String {
    let mut h = String::from(
        "<section class=\"card\"><p class=\"label\">Delegation</p><h2>Grants</h2>\
         <p class=\"meta\">A grant lets a delegate's proposer key approve for you, within its \
         limits. Each such approval waits for the grant's hold, shown on its card, before it \
         runs; you can stop it until then. Making, renewing or widening a grant takes your \
         passkey; revoking does not.</p>",
    );
    if grants.is_empty() {
        h.push_str("<p class=\"empty\">No grants.</p>");
    }
    for g in grants {
        let state = match (g.revoked_ms, g.expired) {
            (Some(at), _) => format!("revoked {}", super::times::in_text(at, now_ms)),
            (None, true) => "expired".to_owned(),
            (None, false) => format!(
                "expires {}, {} use(s) left",
                super::times::until_in_text(g.expires_ms, now_ms),
                g.uses_left
            ),
        };
        h.push_str(&format!(
            "<article class=\"grant\" data-grant=\"{id}\"><h3>Grant <code>{id}</code> for \
             <code>{d}</code></h3><p class=\"meta\">{state}</p><ul>",
            id = esc(g.id),
            d = esc(g.delegate),
        ));
        for l in g.lines {
            h.push_str(&format!("<li>{}</li>", esc(l)));
        }
        h.push_str("</ul>");
        if !g.keys.is_empty() {
            h.push_str("<p class=\"meta\">Proposer keys: ");
            let named: Vec<String> = g
                .keys
                .iter()
                .map(|(k, n)| format!("<code>{}</code> as <code>{}</code>", esc(k), esc(n)))
                .collect();
            h.push_str(&named.join(", "));
            h.push_str("</p>");
        }
        if g.revoked_ms.is_none() && !g.expired {
            h.push_str(&format!(
                "<button type=\"button\" class=\"btn\" data-grant-revoke=\"{}\">Revoke</button>",
                esc(g.id)
            ));
        }
        h.push_str("</article>");
    }
    h.push_str(
        "<h3>Make, renew or widen a grant</h3>\
         <label class=\"sr\" for=\"grant-text\">The grant, as JSON</label>\
         <textarea id=\"grant-text\" rows=\"8\" spellcheck=\"false\" placeholder=\"{&quot;grant&quot;: {...}, &quot;keys&quot;: {&quot;&lt;key id&gt;&quot;: &quot;ai-agent:executor&quot;}}\"></textarea>\
         <p><button type=\"button\" class=\"btn\" id=\"grant-review\">Review</button></p>\
         <div id=\"grant-card\" hidden><ul id=\"grant-lines\"></ul>\
         <button type=\"button\" class=\"btn btn-primary\" id=\"grant-approve\">Approve with passkey</button></div>",
    );
    h.push_str("</section>\n");
    h
}

/// A read grant (`buckets.read`, plan.md Q) as Settings shows it: whose key reads what, until
/// when, and what it read today.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadGrantView<'a> {
    pub id: &'a str,
    /// The proposer key id it is for.
    pub key: &'a str,
    /// What `buckets.read::Terms::lines` says of it.
    pub lines: &'a [String],
    /// `standing`, `ended` or `revoked`.
    pub state: &'a str,
    pub ends_ms: i64,
    pub revoked_ms: Option<i64>,
    pub revoked_by: Option<&'a str>,
    /// What it read today, in words.
    pub today: Option<String>,
}

/// Settings' read grants: each one's card, with Revoke while it stands. Revoking takes no
/// passkey: it only narrows. A grant is made as a proposal, approved with the passkey.
pub fn read_grants_html(grants: &[ReadGrantView<'_>], now_ms: i64) -> String {
    let mut h = String::from(
        "<section class=\"card\" id=\"read-grants\"><p class=\"label\">Buckets</p><h2>Read grants</h2>\
         <p class=\"meta\">A read grant lets one proposer key list, look into and (if it says \
         so) read the bound buckets, within a day&rsquo;s limits, never the runtime&rsquo;s own \
         keys, mail or <code>_private/</code>. It is proposed and approved with your passkey; \
         revoking it ends it at once.</p>",
    );
    if grants.is_empty() {
        h.push_str("<p class=\"empty\">No read grants.</p>");
    }
    for g in grants {
        let state = match (g.state, g.revoked_ms) {
            ("revoked", Some(at)) => format!(
                "revoked {}{}",
                super::times::in_text(at, now_ms),
                g.revoked_by
                    .map(|b| format!(" by {}", esc(b)))
                    .unwrap_or_default()
            ),
            ("standing", _) => format!("ends {}", super::times::until_in_text(g.ends_ms, now_ms)),
            _ => "ended".to_owned(),
        };
        h.push_str(&format!(
            "<article class=\"grant\" data-read-grant=\"{id}\"><h3>Read grant <code>{id}</code> \
             for key <code>{k}</code></h3><p class=\"meta\">{state}</p><ul>",
            id = esc(g.id),
            k = esc(g.key),
        ));
        for l in g.lines {
            h.push_str(&format!("<li>{}</li>", esc(l)));
        }
        h.push_str("</ul>");
        if let Some(t) = &g.today {
            h.push_str(&format!("<p class=\"meta\">Today: {}</p>", esc(t)));
        }
        if g.state == "standing" {
            h.push_str(&format!(
                "<button type=\"button\" class=\"btn\" data-read-revoke=\"{}\">Revoke</button>",
                esc(g.id)
            ));
        }
        h.push_str("</article>");
    }
    h.push_str("</section>\n");
    h
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_delegate_s_path_names_its_proposal() {
        let p = approve_delegated_path("00ab");
        assert_eq!(p, "/_pigeon/console/proposals/00ab/approve-delegated");
        assert_eq!(approve_delegated_id(&p), Some("00ab"));
        assert_eq!(
            approve_delegated_id("/_pigeon/console/proposals/write"),
            None
        );
        assert_eq!(
            approve_delegated_id("/_pigeon/console/proposals/x y/approve-delegated"),
            None
        );
    }

    #[test]
    fn the_section_lists_grants_and_revokes_only_what_stands() {
        let lines = vec!["Let ai-agent:executor approve".to_owned()];
        let live = GrantView {
            id: "grant-1",
            delegate: "ai-agent:executor",
            lines: &lines,
            keys: vec![("0123456789ab", "ai-agent:executor")],
            expires_ms: 0,
            uses_left: 3,
            revoked_ms: None,
            expired: false,
        };
        let gone = GrantView {
            id: "grant-2",
            revoked_ms: Some(0),
            ..live.clone()
        };
        let h = grants_section(&[live, gone], 0);
        assert!(h.contains("data-grant-revoke=\"grant-1\""));
        assert!(!h.contains("data-grant-revoke=\"grant-2\""));
        assert!(h.contains("<code>0123456789ab</code> as <code>ai-agent:executor</code>"));
        let held = HeldView {
            by: "ai-agent:executor",
            grant: "grant-1",
            reason: "<b>",
            until_ms: 0,
            runs_in_min: 12,
        };
        assert!(held_html("00ab", &held, 0).contains("data-stop=\"00ab\""));
        assert!(held_html("00ab", &held, 0).contains("&lt;b&gt;"));
        let rl = vec!["proposer key 0123456789ab may list in the imported buckets".to_owned()];
        let standing = ReadGrantView {
            id: "read-1",
            key: "0123456789ab",
            lines: &rl,
            state: "standing",
            ends_ms: 3_600_000,
            revoked_ms: None,
            revoked_by: None,
            today: Some("listed 3 pages".into()),
        };
        let revoked = ReadGrantView {
            id: "read-2",
            state: "revoked",
            revoked_ms: Some(0),
            revoked_by: Some("<owner>"),
            today: None,
            ..standing.clone()
        };
        let h = read_grants_html(&[standing, revoked], 0);
        assert!(h.contains("data-read-revoke=\"read-1\""));
        assert!(!h.contains("data-read-revoke=\"read-2\""));
        assert!(h.contains("Today: listed 3 pages"));
        assert!(h.contains("by &lt;owner&gt;"));
        assert!(read_grants_html(&[], 0).contains("No read grants."));
        assert_eq!(
            held_words(&held),
            "approved for you by ai-agent:executor under grant grant-1; runs in 12 min"
        );
    }
}
