//! Escaping and safe links: the rules every page of every site follows (design.md, "Rules that
//! carry over"). From the platform's templates (`blog`'s `esc`, `timeline`'s `safe_link`).

use crate::config::MarkLink;

/// Text for HTML, in an element or a quoted attribute: `& < > " '`.
pub fn esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#x27;"),
            c => out.push(c),
        }
    }
    out
}

/// Text for XML (feeds, the sitemap): `& < > " '`.
pub fn esc_xml(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c => out.push(c),
        }
    }
    out
}

/// A URL for an `href` or `src`: characters a URL may hold are kept, `&` and `'` are escaped
/// for HTML, and anything else is percent-encoded (as pulldown-cmark's `escape_href`).
pub fn href(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'&' => out.push_str("&amp;"),
            b'\'' => out.push_str("&#x27;"),
            b if b.is_ascii_alphanumeric() || b"-_.~!*();:@=+$,/?#[]%".contains(&b) => {
                out.push(char::from(b));
            }
            b => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// A JSON string for a `<script type="application/ld+json">`, with `<` escaped.
pub fn json_string(s: &str) -> String {
    serde_json::Value::String(s.to_owned())
        .to_string()
        .replace('<', "\\u003c")
}

/// Whether a link is safe to write in a page: a site path (`/x`, not `//x`), a `#fragment`, or
/// an `http(s)` or `mailto` URL, with no spaces, control characters or backslashes. Anything
/// else (`javascript:`, `data:`, a relative path) is refused when the site is built.
pub fn safe_link(link: &str) -> bool {
    if link.is_empty()
        || link
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || c == '\\')
    {
        return false;
    }
    let lower = link.to_ascii_lowercase();
    (link.starts_with('/') && !link.starts_with("//"))
        || link.starts_with('#')
        || lower.starts_with("https://")
        || lower.starts_with("http://")
        || lower.starts_with("mailto:")
}

/// Whether a link leaves the site (an `http(s)` URL): such links open with `rel="noopener"`.
pub fn external(link: &str) -> bool {
    let lower = link.to_ascii_lowercase();
    lower.starts_with("https://") || lower.starts_with("http://")
}

/// An `<a>`: the escaped link and text, `rel="noopener"` when it leaves the site.
pub fn anchor(link: &str, text: &str, class: Option<&str>) -> String {
    let class = class
        .map(|c| format!(" class=\"{}\"", esc(c)))
        .unwrap_or_default();
    let rel = if external(link) {
        " rel=\"noopener\""
    } else {
        ""
    };
    format!("<a href=\"{}\"{class}{rel}>{}</a>", href(link), esc(text))
}

/// What ends a link that leaves the site: a `↗` for the eye and words for a screen reader.
pub const LEAVES_SITE: &str =
    "<span aria-hidden=\"true\"> ↗</span><span class=\"sr\"> (leaves the site)</span>";

/// How the site draws its links beyond `<a>`: `[theme] external_arrow` and `[[mark_links]]`.
/// The default draws nothing more.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LinkStyle<'a> {
    /// Whether a link that leaves the site ends with [`LEAVES_SITE`].
    pub external_arrow: bool,
    /// Links drawn with a picture in a tile before their text.
    pub marks: &'a [MarkLink],
}

impl LinkStyle<'_> {
    /// Whether it draws nothing more than a plain `<a>`.
    pub fn is_plain(&self) -> bool {
        !self.external_arrow && self.marks.is_empty()
    }

    /// The picture drawn before `link`'s text, if a mark link has its href.
    pub fn mark(&self, link: &str) -> Option<&str> {
        self.marks
            .iter()
            .find(|m| m.href == link)
            .map(|m| m.image.as_str())
    }

    /// What goes right after `link`'s `<a …>`: its mark's tile, or nothing.
    pub fn before(&self, link: &str) -> String {
        self.mark(link).map(mark_tile).unwrap_or_default()
    }

    /// What goes right before `link`'s `</a>`: [`LEAVES_SITE`] when it leaves the site and the
    /// arrow is on, or nothing.
    pub fn after(&self, link: &str) -> &'static str {
        if self.external_arrow && external(link) {
            LEAVES_SITE
        } else {
            ""
        }
    }

    /// The class `link`'s `<a>` adds: `marked` (text and tile kept on one line) with a mark.
    pub fn class(&self, link: &str) -> Option<&'static str> {
        self.mark(link).is_some().then_some("marked")
    }
}

/// A mark link's tile: the picture, for the eye only, in a small rounded frame.
pub fn mark_tile(image: &str) -> String {
    format!(
        "<span class=\"pfmark\" aria-hidden=\"true\"><img src=\"{}\" alt=\"\" width=\"64\" height=\"64\"></span>",
        href(image)
    )
}

/// [`anchor`], drawn as `style` says: a mark's tile before the text, [`LEAVES_SITE`] after it.
/// With a plain style, or for a link the style does not touch, it is [`anchor`].
pub fn styled_anchor(link: &str, text: &str, class: Option<&str>, style: &LinkStyle) -> String {
    let before = style.before(link);
    let after = style.after(link);
    if before.is_empty() && after.is_empty() {
        return anchor(link, text, class);
    }
    let class = match (class, style.class(link)) {
        (Some(c), Some(m)) => Some(format!("{c} {m}")),
        (Some(c), None) => Some(c.to_owned()),
        (None, m) => m.map(str::to_owned),
    };
    let class = class
        .map(|c| format!(" class=\"{}\"", esc(&c)))
        .unwrap_or_default();
    let rel = if external(link) {
        " rel=\"noopener\""
    } else {
        ""
    };
    format!(
        "<a href=\"{}\"{class}{rel}>{before}{}{after}</a>",
        href(link),
        esc(text)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links() {
        for ok in [
            "/a/",
            "#top",
            "https://example.test/x",
            "mailto:user@example.test",
        ] {
            assert!(safe_link(ok), "{ok}");
        }
        for bad in [
            "javascript:alert(1)",
            "//example.test",
            "a/b",
            "",
            "/a b",
            "data:x",
        ] {
            assert!(!safe_link(bad), "{bad}");
        }
    }

    #[test]
    fn escapes() {
        assert_eq!(
            esc("<a href=\"x\">'&'</a>"),
            "&lt;a href=&quot;x&quot;&gt;&#x27;&amp;&#x27;&lt;/a&gt;"
        );
        assert_eq!(href("/a b?c=1&d=\"2\""), "/a%20b?c=1&amp;d=%222%22");
        assert_eq!(json_string("</script>"), "\"\\u003c/script>\"");
    }

    #[test]
    fn styled_links() {
        let marks = [MarkLink {
            href: "https://brand.example.test".into(),
            image: "/marks/brand.webp".into(),
        }];
        let plain = LinkStyle::default();
        for l in ["/a/", "https://example.test", "https://brand.example.test"] {
            assert_eq!(styled_anchor(l, "x", None, &plain), anchor(l, "x", None));
        }
        let arrow = LinkStyle {
            external_arrow: true,
            marks: &[],
        };
        assert_eq!(
            styled_anchor("https://example.test/x", "Out", None, &arrow),
            format!("<a href=\"https://example.test/x\" rel=\"noopener\">Out{LEAVES_SITE}</a>")
        );
        assert_eq!(
            styled_anchor("/in/", "In", None, &arrow),
            anchor("/in/", "In", None)
        );
        assert_eq!(
            styled_anchor("mailto:user@example.test", "Mail", None, &arrow),
            anchor("mailto:user@example.test", "Mail", None)
        );
        let marked = LinkStyle {
            external_arrow: false,
            marks: &marks,
        };
        assert_eq!(
            styled_anchor("https://brand.example.test", "Brand", Some("ext"), &marked),
            "<a href=\"https://brand.example.test\" class=\"ext marked\" rel=\"noopener\"><span class=\"pfmark\" aria-hidden=\"true\"><img src=\"/marks/brand.webp\" alt=\"\" width=\"64\" height=\"64\"></span>Brand</a>"
        );
        assert_eq!(
            styled_anchor("https://brand.example.test/other", "B", None, &marked),
            anchor("https://brand.example.test/other", "B", None)
        );
    }
}
