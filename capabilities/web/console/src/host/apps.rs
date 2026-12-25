//! A person's apps on the console (docs/apps.md): the paths an app calls, the pages its sign-in
//! shows, the association file iOS reads, and Settings' Apps. Pure: the runtime keeps the
//! clients and their tokens, by hash, and answers these.
//!
//! The consent page is the console's look with nothing inline, and the one page of the console
//! a form is sent from: its own content policy lets a form go to its own origin alone, and its
//! referrer policy lets the browser name that origin (under `no-referrer` a form's `Origin` is
//! `null`, and the console's same-origin check refuses it).

use serde_json::{Value, json};

use super::{CSS, Reply, esc, times};
use crate::contract::{self, Drawn};

/// The contract's calls, version 1 ([`crate::contract`]).
pub const API: &str = "/_pigeon/app/v1/";
/// An app's sign-in (OAuth 2.1 with PKCE, `identity.oauth::server`).
pub const OAUTH: &str = "/_pigeon/oauth/";
pub const REGISTER: &str = "/_pigeon/oauth/register";
pub const AUTHORIZE: &str = "/_pigeon/oauth/authorize";
pub const TOKEN: &str = "/_pigeon/oauth/token";
pub const REVOKE: &str = "/_pigeon/oauth/revoke";
/// Where a sign-in ends: the app takes it before it is loaded.
pub const CALLBACK: &str = "/_pigeon/oauth/callback";
/// The file iOS reads to know which app the name is for.
pub const ASSOCIATION: &str = "/.well-known/apple-app-site-association";

/// Settings' Apps.
pub const SETTINGS_APPS: &str = "/_pigeon/console/view/apps";
/// Ends one app's sign-in (`{"id"}`): it only narrows, so the session is enough.
pub const APP_REVOKE: &str = "/_pigeon/console/apps/revoke";

/// The consent page's content policy: the console's style sheet, and a form to its own origin.
pub const CONSENT_CSP: &str = "default-src 'none'; style-src 'self'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'";

fn page(status: u16, csp: &str, body: String) -> Reply {
    Reply::Page {
        status,
        headers: [
            ("content-type", "text/html; charset=utf-8"),
            ("cache-control", "no-store"),
            ("content-security-policy", csp),
            ("x-content-type-options", "nosniff"),
            ("referrer-policy", "same-origin"),
            ("x-frame-options", "DENY"),
            ("strict-transport-security", "max-age=31536000"),
        ]
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .into(),
        body,
    }
}

fn html(title: &str, main: &str) -> String {
    format!(
        "<!doctype html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\
         <meta name=\"robots\" content=\"noindex\">\n<title>{title}</title>\n\
         <link rel=\"stylesheet\" href=\"{CSS}\">\n</head>\n<body>\n<main>\n\
         <section class=\"card consent\">{main}</section>\n</main>\n</body>\n</html>\n",
        title = esc(title)
    )
}

/// What the consent page asks.
#[derive(Clone, Copy, Debug)]
pub struct Consent<'a> {
    pub space: &'a str,
    /// The console's name, which the app signs in on.
    pub host: &'a str,
    /// What the client calls itself: its own word, so shown as one.
    pub client: &'a str,
    /// The space's app: the one iOS hands the answer to.
    pub bundle_id: &'a str,
    /// The form's one-use ticket.
    pub ticket: &'a str,
}

/// The consent page: who asks, what it may do and may not, Allow and Cancel.
pub fn consent(c: &Consent<'_>) -> Reply {
    page(
        200,
        CONSENT_CSP,
        html(
            "Allow this app?",
            &format!(
                "<p class=\"label\">{host}</p><h1>Allow this app?</h1>\
                 <p>An app that calls itself <b>{client}</b> asks to sign in to <code>{space}</code>. \
                 On an iPhone only <code>{bundle}</code> can take the answer.</p>\
                 <ul><li>It may read what this console shows, and be told when a proposal waits.</li>\
                 <li>It may approve a proposal only with your passkey, each time.</li>\
                 <li>It cannot propose a change, enter a secret or add a passkey.</li></ul>\
                 <p class=\"meta\">Allow it only if you are signing in on your own device now. \
                 Settings lists it, and ends it.</p>\
                 <form method=\"post\" action=\"{AUTHORIZE}\" class=\"row\">\
                 <input type=\"hidden\" name=\"ticket\" value=\"{ticket}\">\
                 <button class=\"btn btn-big btn-primary\" name=\"answer\" value=\"allow\">Allow</button>\
                 <button class=\"btn btn-big\" name=\"answer\" value=\"cancel\">Cancel</button></form>",
                host = esc(c.host),
                client = esc(c.client),
                space = esc(c.space),
                bundle = esc(c.bundle_id),
                ticket = esc(c.ticket),
            ),
        ),
    )
}

/// A sign-in that cannot go on, said to the owner on a page: a client or a redirect that is
/// not registered is never redirected to.
pub fn consent_refused(status: u16, why: &str) -> Reply {
    page(
        status,
        CONSENT_CSP,
        html(
            "Not signed in",
            &format!(
                "<h1>Not signed in</h1><p>{}</p><p class=\"meta\">Go back to the app and sign in \
                 again.</p>",
                esc(why)
            ),
        ),
    )
}

/// The callback, when a browser loads it: the app was not there to take it. It says nothing of
/// the request, and has no style (nobody is signed in here, so none is served).
pub fn callback() -> Reply {
    page(
        200,
        "default-src 'none'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'",
        "<!doctype html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\
         <meta name=\"robots\" content=\"noindex\">\n<title>Return to the app</title>\n</head>\n\
         <body>\n<p>Return to the app to finish signing in.</p>\n</body>\n</html>\n"
            .to_owned(),
    )
}

/// A redirect after a form or to sign in: `302`, never kept, naming no referrer.
pub fn go(location: String) -> Reply {
    Reply::Page {
        status: 302,
        headers: vec![
            ("location".into(), location),
            ("cache-control".into(), "no-store".into()),
            ("referrer-policy".into(), "no-referrer".into()),
            (
                "strict-transport-security".into(),
                "max-age=31536000".into(),
            ),
        ],
        body: String::new(),
    }
}

/// [`ASSOCIATION`]: passkeys on this name for the app, and the callback's path, no other, as
/// one it opens.
pub fn association(team_id: &str, bundle_id: &str) -> Reply {
    let app = format!("{team_id}.{bundle_id}");
    let body: Value = json!({
        "applinks": {"details": [{"appIDs": [app], "components": [{"/": CALLBACK}]}]},
        "webcredentials": {"apps": [app]},
    });
    Reply::Page {
        status: 200,
        headers: vec![
            ("content-type".into(), "application/json".into()),
            ("cache-control".into(), "public, max-age=300".into()),
            ("x-content-type-options".into(), "nosniff".into()),
            (
                "strict-transport-security".into(),
                "max-age=31536000".into(),
            ),
        ],
        body: body.to_string(),
    }
}

/// An app signed in, as Settings shows it.
#[derive(Clone, Copy, Debug)]
pub struct AppRow<'a> {
    pub id: &'a str,
    pub name: &'a str,
    pub allowed_ms: i64,
    pub seen_ms: i64,
    /// When its sign-in ends if it is not used.
    pub until_ms: i64,
}

/// Settings' Apps: each one signed in, with Revoke.
pub fn apps_section(apps: &[AppRow<'_>], now_ms: i64) -> String {
    let mut h = String::from(
        "<section class=\"card\"><p class=\"label\">Sign-in</p><h2>Apps</h2>\
         <p class=\"meta\">An app reads this console and answers a card with your passkey. It \
         never proposes, and holds no secret.</p>",
    );
    if apps.is_empty() {
        h.push_str("<p class=\"empty\">No app is signed in.</p></section>\n");
        return h;
    }
    h.push_str(
        "<div class=\"scroll\"><table><thead><tr><th>App</th><th>Allowed</th><th>Last seen</th>\
         <th>Ends unless used</th><th></th></tr></thead><tbody>",
    );
    for a in apps {
        h.push_str(&format!(
            "<tr><td>{} <code>{}</code></td><td>{}</td><td>{}</td><td>{}</td>\
             <td><button type=\"button\" class=\"btn\" data-app-revoke=\"{}\">Revoke</button></td></tr>",
            esc(a.name),
            esc(a.id.get(..8).unwrap_or(a.id)),
            times::at(a.allowed_ms, now_ms),
            times::at(a.seen_ms, now_ms),
            times::until(a.until_ms, now_ms),
            esc(a.id),
        ));
    }
    h.push_str("</tbody></table></div></section>\n");
    h
}

/// A panel of a capability's schema on the page, drawn from what an app is sent for it.
pub fn panel_section(area: &str, title: &str, description: &str, blocks: &[Drawn]) -> String {
    let mut h = format!(
        "<section class=\"card drawn\"><p class=\"label\">{}</p><h2>{}</h2>",
        esc(area),
        esc(title)
    );
    if !description.is_empty() {
        h.push_str(&format!("<p class=\"meta\">{}</p>", esc(description)));
    }
    for b in blocks {
        h.push_str(&contract::html(b));
    }
    h.push_str("</section>\n");
    h
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_consent_page_escapes_and_runs_nothing() {
        let r = consent(&Consent {
            space: "home-a",
            host: "home-a.example.test",
            client: "<script>alert(1)</script>",
            bundle_id: "test.example.home",
            ticket: "t\"1",
        });
        let b = r.body();
        assert!(b.contains("&lt;script&gt;") && !b.contains("<script"));
        assert!(b.contains("value=\"t&quot;1\"") && !b.contains("style="));
        let csp = &r
            .headers()
            .into_iter()
            .find(|(k, _)| k == "content-security-policy")
            .expect("a policy")
            .1;
        assert!(csp.contains("form-action 'self'") && !csp.contains("script-src"));
        assert!(!csp.contains("unsafe"));
        assert_eq!(consent_refused(400, "<b>").body().matches("<b>").count(), 0);
        assert!(!callback().body().contains("href"));
    }

    #[test]
    fn the_association_is_the_callback_alone() {
        let v: Value = serde_json::from_str(&association("TEAMID0000", "test.example.home").body())
            .expect("json");
        assert_eq!(
            v["webcredentials"]["apps"][0],
            "TEAMID0000.test.example.home"
        );
        let d = &v["applinks"]["details"][0];
        assert_eq!(d["components"], json!([{"/": CALLBACK}]));
        assert_eq!(v["applinks"]["details"].as_array().map(Vec::len), Some(1));
    }

    #[test]
    fn settings_lists_each_app_with_revoke() {
        let row = AppRow {
            id: "0123456789abcdef01234567",
            name: "<Home>",
            allowed_ms: 0,
            seen_ms: 1000,
            until_ms: 5_000_000,
        };
        let h = apps_section(&[row], 2000);
        assert!(h.contains("data-app-revoke=\"0123456789abcdef01234567\""));
        assert!(h.contains("&lt;Home&gt;"));
        assert!(apps_section(&[], 0).contains("No app is signed in."));
    }
}
