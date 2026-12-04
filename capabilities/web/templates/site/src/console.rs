//! The `console` variant's build: the console page of every capability a space runs, drawn
//! from each one's `console.toml` (design.md, "The console: each capability's schema, built by
//! `site`").
//!
//! The build is the static half. It writes:
//!
//! - `index.html`: the switcher's and the approvals' places, the areas in `kit::console`'s
//!   order, and in each its panels: a title, a description, the command that proposes a change
//!   there, an empty place per data block (`data-pigeon-read`), and the capability's secret
//!   slots (`web.blocks::forms::secret_form`).
//! - `ceremony/index.html`: the platform's ceremony page for a headless space
//!   (`web.console`'s `ceremony`), served at `/_pigeon/ceremony/`.
//! - `assets/console.css`: the base, the theme, the blocks' styles and the console's layout.
//! - `assets/console.js`: the console's **one** runtime script. Capabilities ship none.
//! - `console.json`: what was built (the catalogue, the read list, the areas), the script's
//!   integrity and the CSP the host sends with every console response.
//!
//! The live half is the host's, through `web.console`: it answers `api/spaces` (the switcher's
//! HTML and the panels the chosen space shows), `api/read` (one block, drawn by
//! `web.console::reads::render`), `api/approvals` (the cards), and each write's
//! `api/write/<secret|answer|revoke>/<begin|finish>`. The script only fetches, places what the
//! host drew, and runs the passkey ceremony; it never draws data itself.

use std::collections::BTreeMap;

use base64::Engine;
use pigeon_kit::console::{AREAS, ConsoleSchema, Panel};
use pigeon_kit::{Declaration, Problem, Problems};
use pigeon_web::html::esc;
use pigeon_web::shell::{BASE_CSS, Head, document, theme_css};
use pigeon_web::{File, Output, Repo, SiteConfig};
use pigeon_web_blocks::forms::{SecretForm, secret_form};
use pigeon_web_blocks::{assets, chrome};
use pigeon_web_console::Entry;
use pigeon_web_console::reads::{check_catalogue, read_list};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::codes;

/// The console's one runtime script.
pub const JS: &str = include_str!("../assets/console.js");
/// The console's own layout, after the blocks' styles.
pub const LAYOUT_CSS: &str = include_str!("../assets/console.css");
/// Where the script and the stylesheet are, relative to the console's root.
pub const JS_PATH: &str = "assets/console.js";
pub const CSS_PATH: &str = "assets/console.css";
/// The ceremony page, relative to the console's root; the platform serves it at
/// `web.console`'s `/_pigeon/ceremony/`.
pub const CEREMONY_PAGE: &str = "ceremony/index.html";
/// The CSP every console response carries: its own origin only, no inline script or style, no
/// form posts, no framing.
pub const CSP: &str = "default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; img-src 'self' data:; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

/// What the console variant needs besides the repository: the capabilities the space runs,
/// each with its declaration and its `console.toml`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConsoleOptions {
    #[serde(default)]
    pub catalogue: Vec<Entry>,
}

/// The script's Subresource Integrity value: `sha256-<base64>`.
pub fn integrity() -> String {
    format!(
        "sha256-{}",
        base64::engine::general_purpose::STANDARD.encode(Sha256::digest(JS.as_bytes()))
    )
}

/// The console's stylesheet: the base, the theme's tokens, every block's styles, the layout.
pub fn css(config: &SiteConfig) -> String {
    format!(
        "{BASE_CSS}\n{}\n{}\n{LAYOUT_CSS}",
        theme_css(&config.theme),
        assets::CSS
    )
}

/// A console document: the shell with the stylesheet and the one script, its integrity
/// pinned, `noindex`.
fn page(config: &SiteConfig, title: &str, up: &str, body: &str) -> String {
    let head = Head {
        title: title.to_owned(),
        language: config.language.clone(),
        noindex: true,
        stylesheets: vec![format!("{up}{CSS_PATH}")],
        scripts: vec![format!("{up}{JS_PATH}")],
        ..Head::default()
    };
    let html = document(&head, body);
    let tag = format!("<script src=\"{up}{JS_PATH}\" defer></script>");
    html.replacen(
        &tag,
        &format!(
            "<script src=\"{up}{JS_PATH}\" integrity=\"{}\" defer></script>",
            integrity()
        ),
        1,
    )
}

/// One panel: its title, description, a place per block, the proposal command, and the
/// capability's secret slots when it is the capability's first panel.
fn panel(d: &Declaration, schema: &ConsoleSchema, i: usize, p: &Panel, first: bool) -> String {
    let mut o = format!(
        "<section class=\"panel\" data-pigeon-panel=\"{i}\" data-capability=\"{}\">\n<h3>{}</h3>\n",
        esc(&d.name),
        esc(&p.title)
    );
    if !p.description.is_empty() {
        o.push_str(&format!("<p class=\"muted\">{}</p>\n", esc(&p.description)));
    }
    for (j, b) in p.blocks.iter().enumerate() {
        o.push_str(&format!(
            "<div class=\"block data loading\" data-pigeon-read=\"{}\" data-block=\"{j}\" data-type=\"{}\"></div>\n",
            esc(&b.source().tool),
            b.type_name()
        ));
    }
    if let Some(cmd) = &p.propose {
        o.push_str(&format!(
            "<p class=\"propose muted\">Propose a change: <code>{}</code></p>\n",
            esc(cmd)
        ));
    }
    if first {
        for slot in &schema.secrets {
            // The space is the one the switcher chose; the script fills it in.
            let mut form = secret_form(&SecretForm {
                space: String::new(),
                capability: d.name.clone(),
                slot: slot.clone(),
                state: None,
            });
            form = form.replacen("<form ", "<form hidden ", 1);
            o.push_str(&form);
            o.push('\n');
        }
    }
    o.push_str("</section>\n");
    o
}

/// The console's page: the header, the navigation with the switcher, the approvals, then each
/// area that has a panel.
pub fn index(config: &SiteConfig, catalogue: &[(Declaration, ConsoleSchema)]) -> String {
    let mut by_area: BTreeMap<&str, String> = BTreeMap::new();
    for (d, schema) in catalogue {
        for (i, p) in schema.panels.iter().enumerate() {
            by_area
                .entry(p.area.as_str())
                .or_default()
                .push_str(&panel(d, schema, i, p, i == 0));
        }
    }
    let shown: Vec<_> = AREAS
        .iter()
        .filter(|a| a.id == "approvals" || by_area.contains_key(a.id))
        .collect();

    let mut o = String::from("<div class=\"console-root\" data-pigeon-api=\"api/\">\n");
    o.push_str(&chrome::header(&config.title, "./", &[]));
    o.push_str("\n<main id=\"main\" class=\"console\">\n");
    o.push_str("<nav class=\"console-nav\" aria-label=\"Console\">\n");
    o.push_str("<div class=\"switcher\" data-pigeon-slot=\"spaces\"></div>\n<ul>\n");
    for a in &shown {
        o.push_str(&format!(
            "<li><a href=\"#area-{}\">{}</a></li>\n",
            a.id,
            esc(a.title)
        ));
    }
    o.push_str("</ul>\n</nav>\n<div class=\"console-areas\">\n");
    for a in &shown {
        o.push_str(&format!(
            "<section class=\"area\" id=\"area-{0}\" data-pigeon-area=\"{0}\">\n<h2>{1}</h2>\n",
            a.id,
            esc(a.title)
        ));
        if a.id == "approvals" {
            o.push_str(
                "<div data-pigeon-slot=\"approvals\"><p class=\"muted\">Loading…</p></div>\n",
            );
        }
        if let Some(panels) = by_area.get(a.id) {
            o.push_str(panels);
        }
        o.push_str("</section>\n");
    }
    o.push_str("</div>\n</main>\n</div>");
    page(config, &config.title, "", &o)
}

/// The ceremony page: one card or one slot of a headless space, which the host draws into it
/// (`api/page`), then the passkey answers what the CLI began.
pub fn ceremony(config: &SiteConfig) -> String {
    let body = format!(
        "<div class=\"console-root\" data-pigeon-api=\"api/\" data-pigeon-ceremony>\n{}\n<main id=\"main\" class=\"ceremony\">\n<div data-pigeon-slot=\"ceremony\"><p class=\"muted\">Loading…</p></div>\n</main>\n</div>",
        chrome::header(&config.title, "./", &[])
    );
    page(config, &format!("{}: confirm", config.title), "../", &body)
}

/// The form the host draws on the ceremony page around a card or a slot (already HTML): the
/// challenge the CLI began, and the options the passkey answers.
pub fn confirm_form(challenge_id: &str, options: &Value, inner: &str) -> String {
    format!(
        "<form class=\"block form\" data-pigeon-form=\"confirm\" data-challenge=\"{}\" data-options=\"{}\">\n{inner}\n<button type=\"submit\" class=\"button button-primary\">Confirm with passkey</button>\n</form>",
        esc(challenge_id),
        esc(&options.to_string())
    )
}

/// What the build answers about itself, for the host: `console.json`.
pub fn manifest(config: &SiteConfig, catalogue: &[(Declaration, ConsoleSchema)]) -> Value {
    json!({
        "template": config.template,
        "variant": "console",
        "version": env!("CARGO_PKG_VERSION"),
        "title": config.title,
        "areas": AREAS.iter().map(|a| a.id).collect::<Vec<_>>(),
        "capabilities": catalogue.iter().map(|(d, s)| json!({
            "name": d.name,
            "version": d.version.to_string(),
            "schema": s,
        })).collect::<Vec<_>>(),
        "reads": read_list(catalogue).iter().map(ToString::to_string).collect::<Vec<_>>(),
        "script": { "path": JS_PATH, "integrity": integrity() },
        "csp": CSP,
        "ceremony": CEREMONY_PAGE,
        "api": {
            "spaces": "GET api/spaces?space=<space>",
            "read": "POST api/read {space, capability, panel, block}",
            "approvals": "GET api/approvals",
            "write": "POST api/write/<secret|answer|revoke>/<begin|finish>",
            "page": "GET api/page?<ceremony request> (ceremony page)",
            "finish": "POST api/finish {challenge_id, assertion} (ceremony page)",
        },
    })
}

fn file(body: String, content_type: &str) -> File {
    File {
        cache_control: "no-cache".into(),
        ..File::public(body, content_type)
    }
}

/// Builds the console: every schema checked against its declaration (`web.console`'s
/// `check_catalogue`), then the page, the ceremony page, the assets and `console.json`.
pub fn build(
    repo: &Repo,
    config: &SiteConfig,
    options: Option<&ConsoleOptions>,
) -> Result<(Output, Problems), Problems> {
    let Some(options) = options.filter(|o| !o.catalogue.is_empty()) else {
        return Err(Problems::one(Problem::error(
            codes::CONSOLE,
            "the console variant is built from the space's catalogue: give options.console.catalogue (each capability's declaration and console.toml)",
        )));
    };
    let catalogue = pigeon_web_console::pairs(&options.catalogue);
    let checked = check_catalogue(&catalogue);
    if checked.has_errors() {
        return Err(checked);
    }
    let mut notes = checked;
    for f in repo.files.keys().filter(|f| f.starts_with("content/")) {
        notes.push(Problem::note(
            codes::SKIPPED,
            format!("{f}: the console variant has no pages; it is left out"),
        ));
    }
    if !repo.statics.is_empty() {
        notes.push(Problem::note(
            codes::SKIPPED,
            "static/: the console variant serves no statics; they are left out",
        ));
    }
    let mut output = Output {
        template: config.template.clone(),
        version: env!("CARGO_PKG_VERSION").into(),
        ..Output::default()
    };
    let manifest = manifest(config, &catalogue);
    for (path, f) in [
        ("index.html", file(index(config, &catalogue), File::HTML)),
        (CEREMONY_PAGE, file(ceremony(config), File::HTML)),
        (CSS_PATH, File::public(css(config), File::CSS)),
        (JS_PATH, File::public(JS, File::JS)),
        (
            "console.json",
            file(
                serde_json::to_string_pretty(&manifest).unwrap_or_default(),
                File::JSON,
            ),
        ),
    ] {
        output.files.insert(path.to_owned(), f);
    }
    Ok((output.sealed(), notes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_script_is_the_only_one_and_has_no_inline_code() {
        assert!(!LAYOUT_CSS.contains("<"));
        assert!(integrity().starts_with("sha256-"));
        // The script talks to its own origin only.
        assert!(!JS.contains("http://") && !JS.contains("https://"));
        assert!(!JS.contains("eval(") && !JS.contains("new Function"));
    }

    #[test]
    fn confirm_form_escapes_its_options() {
        let f = confirm_form("c1", &json!({"rpId": "a\"b"}), "<p>x</p>");
        assert!(f.contains("data-options=\"{&quot;rpId&quot;:&quot;a\\&quot;b&quot;}\""));
    }
}
