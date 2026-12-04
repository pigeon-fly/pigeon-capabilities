//! The document every page is written into, and the theme's tokens as CSS. Pages carry no
//! inline script or style, so a strict CSP (`script-src 'self'`, `style-src 'self'`) holds.

use crate::config::{Font, Theme};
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
    /// Stylesheets, as site paths.
    pub stylesheets: Vec<String>,
    /// Scripts, as site paths (deferred).
    pub scripts: Vec<String>,
    /// Feeds to announce: title, site path, content type.
    pub feeds: Vec<(String, String, String)>,
    /// The Open Graph image, as an absolute URL.
    pub image: Option<String>,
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
    if head.noindex {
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

/// The theme's tokens as CSS custom properties on `:root`.
pub fn theme_css(theme: &Theme) -> String {
    let font = match theme.font {
        Font::Sans => "system-ui, -apple-system, \"Segoe UI\", sans-serif",
        Font::Serif => "Georgia, \"Times New Roman\", serif",
        Font::Mono => "ui-monospace, \"SFMono-Regular\", Menlo, monospace",
    };
    format!(
        ":root {{\n  --accent: {};\n  --font: {font};\n}}\n",
        theme.accent
    )
}

/// The base stylesheet every site shares: tokens, light and dark, the page and its prose.
pub const BASE_CSS: &str = r#":root {
  --bg: #fbfbf9; --fg: #1c1d1f; --muted: #5c6066; --line: #e3e4e0; --card: #ffffff;
  --ok: #2b8a3e; --warn: #c27c0e; --bad: #c92a2a; --info: #1c7ed6;
  --radius: 10px; --measure: 42rem;
}
@media (prefers-color-scheme: dark) {
  :root { --bg: #17181a; --fg: #e9eae6; --muted: #a2a6ab; --line: #2c2e31; --card: #1f2023; }
}
* { box-sizing: border-box; }
html { background: var(--bg); color: var(--fg); font-family: var(--font); line-height: 1.55; }
body { margin: 0; }
a { color: var(--accent); }
main { max-width: 64rem; margin: 0 auto; padding: 1.5rem 1.25rem 3rem; }
.skip { position: absolute; left: -999px; }
.skip:focus { left: 1rem; top: 1rem; }
.prose { max-width: var(--measure); }
.prose img { max-width: 100%; height: auto; }
.prose pre { overflow-x: auto; padding: .75rem 1rem; background: var(--card); border: 1px solid var(--line); border-radius: var(--radius); }
.muted { color: var(--muted); }
.sr { position: absolute; width: 1px; height: 1px; overflow: hidden; clip: rect(0 0 0 0); }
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
}
