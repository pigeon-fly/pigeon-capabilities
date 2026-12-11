//! The document every page is written into, and the theme's tokens as CSS. Pages carry no
//! inline script or style, so a strict CSP (`script-src 'self'`, `style-src 'self'`, or no
//! `script-src` at all for a site with `scripts = false`) holds.

use crate::config::{Density, Font, Theme};
use crate::html::{esc, href};

/// What goes in a page's `<head>`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Head {
    /// The `<title>`.
    pub title: String,
    pub description: String,
    /// `en` by default.
    pub language: String,
    /// The canonical URL, on the primary zone; none for private pages.
    pub canonical: Option<String>,
    /// `noindex`: every private page, and the 404 page.
    pub noindex: bool,
    /// With `noindex`, robots may still follow the page's links: `noindex` alone, not
    /// `noindex, nofollow`. An unlisted entry's page, which keeps its canonical link.
    pub follow: bool,
    /// Stylesheets, as site paths.
    pub stylesheets: Vec<String>,
    /// Scripts, as site paths (deferred).
    pub scripts: Vec<String>,
    /// Feeds to announce: title, site path, content type.
    pub feeds: Vec<(String, String, String)>,
    /// The Open Graph image, as an absolute URL.
    pub image: Option<String>,
    /// The favicon and the touch icon, as site paths.
    pub favicon: Option<String>,
    pub touch_icon: Option<String>,
    /// The browser's colour around the page, light and dark ([`theme_colours`]).
    pub theme_colours: Option<(String, String)>,
}

/// A whole HTML document: `head`, then `body` (already HTML).
pub fn document(head: &Head, body: &str) -> String {
    let lang = if head.language.is_empty() {
        "en"
    } else {
        head.language.as_str()
    };
    let mut o = String::new();
    o.push_str("<!doctype html>\n");
    o.push_str(&format!("<html lang=\"{}\">\n<head>\n", esc(lang)));
    o.push_str("<meta charset=\"utf-8\">\n");
    o.push_str("<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n");
    o.push_str(&format!("<title>{}</title>\n", esc(&head.title)));
    if !head.description.is_empty() {
        o.push_str(&format!(
            "<meta name=\"description\" content=\"{}\">\n",
            esc(&head.description)
        ));
    }
    if let Some((light, dark)) = &head.theme_colours {
        o.push_str(&format!(
            "<meta name=\"theme-color\" content=\"{}\" media=\"(prefers-color-scheme: light)\">\n",
            esc(light)
        ));
        o.push_str(&format!(
            "<meta name=\"theme-color\" content=\"{}\" media=\"(prefers-color-scheme: dark)\">\n",
            esc(dark)
        ));
    }
    if head.noindex && head.follow {
        o.push_str("<meta name=\"robots\" content=\"noindex\">\n");
    } else if head.noindex {
        o.push_str("<meta name=\"robots\" content=\"noindex, nofollow\">\n");
    }
    if let Some(c) = &head.canonical {
        o.push_str(&format!("<link rel=\"canonical\" href=\"{}\">\n", href(c)));
        o.push_str(&format!(
            "<meta property=\"og:url\" content=\"{}\">\n",
            esc(c)
        ));
        o.push_str(&format!(
            "<meta property=\"og:title\" content=\"{}\">\n",
            esc(&head.title)
        ));
    }
    if let Some(i) = &head.image {
        o.push_str(&format!(
            "<meta property=\"og:image\" content=\"{}\">\n",
            esc(i)
        ));
    }
    for (title, path, kind) in &head.feeds {
        o.push_str(&format!(
            "<link rel=\"alternate\" type=\"{}\" title=\"{}\" href=\"{}\">\n",
            esc(kind),
            esc(title),
            href(path)
        ));
    }
    if let Some(f) = &head.favicon {
        o.push_str(&format!(
            "<link rel=\"icon\" type=\"image/png\" sizes=\"32x32\" href=\"{}\">\n",
            href(f)
        ));
    }
    if let Some(t) = &head.touch_icon {
        o.push_str(&format!(
            "<link rel=\"apple-touch-icon\" href=\"{}\">\n",
            href(t)
        ));
    }
    for s in &head.stylesheets {
        o.push_str(&format!("<link rel=\"stylesheet\" href=\"{}\">\n", href(s)));
    }
    for s in &head.scripts {
        o.push_str(&format!("<script src=\"{}\" defer></script>\n", href(s)));
    }
    o.push_str("</head>\n<body>\n");
    o.push_str(body);
    if !body.ends_with('\n') {
        o.push('\n');
    }
    o.push_str("</body>\n</html>\n");
    o
}

/// The default background, light and dark (`BASE_CSS`'s `--bg`).
pub const DEFAULT_BG: (&str, &str) = ("#fbfbf9", "#17181a");

/// The page's background, light and dark, after the theme: the browser's colour around it.
pub fn theme_colours(theme: &Theme) -> (String, String) {
    let pick = |m: &std::collections::BTreeMap<String, String>, d: &str| {
        m.get("bg").cloned().unwrap_or_else(|| d.to_owned())
    };
    (
        pick(&theme.light, DEFAULT_BG.0),
        pick(&theme.dark, DEFAULT_BG.1),
    )
}

fn tokens(m: &std::collections::BTreeMap<String, String>) -> String {
    m.iter()
        .map(|(k, v)| format!(" --{}: {v};", k.replace('_', "-")))
        .collect()
}

/// The theme's tokens as CSS custom properties on `:root`: the accent and fonts in both modes,
/// then `[theme.light]` outside dark mode and `[theme.dark]` in it, after `BASE_CSS`'s.
pub fn theme_css(theme: &Theme) -> String {
    let font = theme.font_family.clone().unwrap_or_else(|| {
        match theme.font {
            Font::Sans => "system-ui, -apple-system, \"Segoe UI\", sans-serif",
            Font::Serif => "Georgia, \"Times New Roman\", serif",
            Font::Mono => "ui-monospace, \"SFMono-Regular\", Menlo, monospace",
        }
        .to_owned()
    });
    let mut o = format!(
        ":root {{\n  --accent: {};\n  --font: {font};\n",
        theme.accent
    );
    if let Some(m) = &theme.mono_family {
        o.push_str(&format!("  --font-mono: {m};\n"));
    }
    for (var, value) in [
        ("width", &theme.width),
        ("text-size", &theme.text_size),
        ("leading", &theme.line_height),
        ("radius", &theme.radius),
        ("radius-sm", &theme.radius_small),
    ] {
        if let Some(v) = value {
            o.push_str(&format!("  --{var}: {v};\n"));
        }
    }
    if theme.density == Density::Compact {
        o.push_str(COMPACT);
    }
    o.push_str("}\n");
    if !theme.light.is_empty() {
        o.push_str(&format!(
            "@media not all and (prefers-color-scheme: dark) {{ :root {{{} }} }}\n",
            tokens(&theme.light)
        ));
    }
    if !theme.dark.is_empty() {
        o.push_str(&format!(
            "@media (prefers-color-scheme: dark) {{ :root {{{} }} }}\n",
            tokens(&theme.dark)
        ));
    }
    o
}

/// `density = "compact"`: what the blocks' stylesheet reads for its section spacing, labels,
/// headings, buttons and chips (each falls back to the comfortable look when unset).
const COMPACT: &str = "  --section-space: 64px; --heading-gap: 22px; --label-gap: 6px;
  --gutter: 16px; --footer-size: 12px; --footer-pad: 18px 16px 28px;
  --label-size: 11px; --label-weight: 500; --label-track: .06em;
  --h2-size: 24px; --h2-weight: 600; --h2-leading: 1.2; --h2-track: -.015em;
  --button-display: inline-flex; --button-height: 32px; --button-pad: 0 12px; --button-size: 12px;
  --button-weight: 500; --button-leading: 1; --button-line: var(--line-strong);
";

/// The base stylesheet every site shares: tokens, light and dark, the page and its prose.
pub const BASE_CSS: &str = r#":root {
  --bg: #fbfbf9; --sunk: #f3f3f0; --card: #ffffff; --raised: #f8f8f6; --hover: #f1f1ee;
  --line: #e3e4e0; --line-strong: #cfd0cb;
  --fg: #1c1d1f; --fg-2: #3f4246; --muted: #5c6066;
  --accent-ink: #ffffff;
  --accent-soft: color-mix(in srgb, var(--accent) 12%, var(--bg));
  --accent-line: color-mix(in srgb, var(--accent) 40%, var(--bg));
  --dot: #d7d8d3;
  --ok: #2b8a3e; --warn: #c27c0e; --bad: #c92a2a; --info: #1c7ed6;
  --doubt-1: #a57e62; --doubt-2: #918274; --doubt-3: #b39176;
  --orange: #a9521d; --green: #2f7a4f; --ex1: #a9521d; --ex2: #8a6a00; --ex3: #2f63a8;
  --font-mono: ui-monospace, "SFMono-Regular", Menlo, monospace;
  --radius: 10px; --measure: 42rem;
  color-scheme: light dark;
}
@media (prefers-color-scheme: dark) {
  :root { --bg: #17181a; --sunk: #121315; --card: #1f2023; --raised: #1b1c1f; --hover: #25262a;
    --line: #2c2e31; --line-strong: #3d4044; --fg: #e9eae6; --fg-2: #c4c6c2; --muted: #a2a6ab;
    --dot: #34363a; --doubt-1: #8f7562; --doubt-2: #7c7068; --doubt-3: #9f8670;
    --orange: #e28b4e; --green: #6ccb93; --ex1: #e28b4e; --ex2: #d6b24a; --ex3: #7fa8e6; }
}
* { box-sizing: border-box; }
html { background: var(--bg); color: var(--fg); font-family: var(--font); line-height: var(--leading, 1.55); }
body { margin: 0; font-size: var(--text-size, 1rem); }
a { color: var(--accent); }
code, pre, kbd { font-family: var(--font-mono); }
main { max-width: var(--width, 64rem); margin: 0 auto; padding: 1.5rem var(--gutter, 1.25rem) 3rem; }
.skip { position: absolute; left: -999px; }
.skip:focus { left: 1rem; top: 1rem; }
.prose { max-width: var(--measure); }
.prose img { max-width: 100%; height: auto; }
.prose figure { margin: 1.5rem 0; }
.prose figure img { display: block; margin: 0 auto; border-radius: var(--radius); }
.prose figcaption { margin-top: .5rem; color: var(--muted); font-size: .9em; text-align: center; }
.prose pre { overflow-x: auto; padding: .75rem 1rem; background: var(--card); border: 1px solid var(--line); border-radius: var(--radius); }
.muted { color: var(--muted); }
.sr { position: absolute; width: 1px; height: 1px; overflow: hidden; clip: rect(0 0 0 0); white-space: nowrap; }
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_private_page_is_noindex_and_has_no_canonical() {
        let head = Head {
            title: "A <b>".into(),
            noindex: true,
            stylesheets: vec!["/assets/site.css".into()],
            ..Head::default()
        };
        let html = document(&head, "<main></main>");
        assert!(html.contains("<title>A &lt;b&gt;</title>"));
        assert!(html.contains("noindex"));
        assert!(!html.contains("canonical"));
        assert!(!html.contains("<style"));
    }

    #[test]
    fn an_unlisted_page_is_noindex_and_keeps_its_canonical() {
        let head = Head {
            title: "A".into(),
            canonical: Some("https://example.test/a/".into()),
            noindex: true,
            follow: true,
            ..Head::default()
        };
        let html = document(&head, "<main></main>");
        assert!(html.contains("<meta name=\"robots\" content=\"noindex\">\n"));
        assert!(html.contains("<link rel=\"canonical\" href=\"https://example.test/a/\">"));
    }

    #[test]
    fn the_look_is_only_what_the_theme_sets() {
        assert!(!theme_css(&Theme::default()).contains("--width"));
        let theme = Theme {
            width: Some("1072px".into()),
            radius_small: Some("3px".into()),
            density: Density::Compact,
            ..Theme::default()
        };
        let css = theme_css(&theme);
        assert!(css.contains("--width: 1072px;") && css.contains("--radius-sm: 3px;"));
        assert!(css.contains("--section-space: 64px;"));
    }
}
