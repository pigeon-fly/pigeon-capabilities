//! Escaping and safe links: the rules every page of every site follows (design.md, "Rules that
//! carry over"). From the platform's templates (`blog`'s `esc`, `timeline`'s `safe_link`).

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
}
