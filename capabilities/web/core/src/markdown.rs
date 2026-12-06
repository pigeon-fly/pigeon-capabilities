//! Markdown, as every site renders it: pulldown-cmark with tables, footnotes, strikethrough,
//! task lists and heading attributes, no smart punctuation (from the platform's `blog`
//! template, which follows Zola). Headings get a slugified `id`, with `-1`, `-2` for repeats;
//! fenced code is `<pre><code data-lang="x">`; a link to `#x` becomes `{path}#x`, so a page
//! works on every host it is served from.
//!
//! A titled image alone in its paragraph (`![alt](src "caption")`) is a `<figure>` with the
//! title as its `<figcaption>`; an image with no title renders as before.
//!
//! One rule differs from `blog@1`: **raw HTML is shown as text**, never passed through
//! (design.md: `prose` renders "Markdown, raw HTML shown as text"). Links and images whose
//! address is not safe ([`crate::html::safe_link`]) are refused when the site is built
//! ([`unsafe_links`]); [`render`] drops them to their text if one reaches it anyway.

use pulldown_cmark::{CodeBlockKind, CowStr, Event, LinkType, Options, Parser, Tag, TagEnd, html};

use crate::html::{LinkStyle, esc, href, safe_link};

/// Lowercase ASCII letters and digits, every other run as one `-`, none at the ends: the slugs
/// of heading ids and tags. Other letters are dropped.
pub fn slugify(s: &str) -> String {
    let mut out = String::new();
    let mut dash = false;
    for c in s.chars().flat_map(char::to_lowercase) {
        if c.is_ascii_alphanumeric() {
            if dash && !out.is_empty() {
                out.push('-');
            }
            out.push(c);
            dash = false;
        } else {
            dash = true;
        }
    }
    out
}

fn options() -> Options {
    let mut o = Options::empty();
    o.insert(Options::ENABLE_TABLES);
    o.insert(Options::ENABLE_FOOTNOTES);
    o.insert(Options::ENABLE_STRIKETHROUGH);
    o.insert(Options::ENABLE_TASKLISTS);
    o.insert(Options::ENABLE_HEADING_ATTRIBUTES);
    o
}

/// Every link and image address in `text` that is not safe, with its line (from 1).
pub fn unsafe_links(text: &str) -> Vec<(u32, String)> {
    let mut out = Vec::new();
    for (e, range) in Parser::new_ext(text, options()).into_offset_iter() {
        if let Event::Start(Tag::Link { dest_url, .. } | Tag::Image { dest_url, .. }) = e
            && !safe_link(&dest_url)
        {
            out.push((line_of(text, range.start), dest_url.to_string()));
        }
    }
    out
}

/// Every link address in `text`, in order.
pub fn links(text: &str) -> Vec<String> {
    Parser::new_ext(text, options())
        .filter_map(|e| match e {
            Event::Start(Tag::Link { dest_url, .. }) => Some(dest_url.to_string()),
            _ => None,
        })
        .collect()
}

/// The line, from 1, of byte `at` in `text`.
pub fn line_of(text: &str, at: usize) -> u32 {
    let n = text
        .get(..at.min(text.len()))
        .map_or(0, |s| s.matches('\n').count());
    u32::try_from(n + 1).unwrap_or(u32::MAX)
}

/// Renders a Markdown body. `path` is the page's site path, for `#anchor` links.
pub fn render(text: &str, path: &str) -> String {
    render_with(text, path, &LinkStyle::default())
}

/// How an open link ends.
enum Open {
    /// It was dropped: so is its end.
    Dropped,
    /// pulldown-cmark writes it.
    Plain,
    /// Written here, with what goes before its `</a>`.
    Styled(&'static str),
}

/// The address a link is written with: `#x` as `{path}#x`, an email autolink as `mailto:`.
fn destination(link_type: LinkType, dest_url: &str, path: &str) -> String {
    if dest_url.starts_with('#') && dest_url.len() > 1 {
        format!("{path}{dest_url}")
    } else if link_type == LinkType::Email && !dest_url.starts_with("mailto:") {
        format!("mailto:{dest_url}")
    } else {
        dest_url.to_owned()
    }
}

/// [`render`], its links drawn as `style` says: a mark's tile before the text of a link whose
/// address is a mark link's, and the `↗` after one that leaves the site. A plain style
/// renders as [`render`].
pub fn render_with(text: &str, path: &str, style: &LinkStyle) -> String {
    let events: Vec<Event> = Parser::new_ext(text, options()).collect();
    let mut anchors: Vec<String> = Vec::new();
    let mut out: Vec<Event> = Vec::with_capacity(events.len());
    // For each open link and image: how it ends.
    let mut kept: Vec<Open> = Vec::new();
    let mut i = 0;
    while i < events.len() {
        match &events[i] {
            Event::Html(h) | Event::InlineHtml(h) => {
                out.push(Event::Text(h.clone()));
                i += 1;
            }
            // A titled image alone in its paragraph is a figure, its title the caption
            // (plan.md D2): `![alt](src "caption")`.
            Event::Start(Tag::Paragraph) if figure(&events[i..]).is_some() => {
                if let Some((html, len)) = figure(&events[i..]) {
                    out.push(Event::Html(CowStr::from(html)));
                    i += len;
                }
            }
            Event::Start(Tag::Heading {
                level, id, classes, ..
            }) => {
                let mut j = i + 1;
                let mut text = String::new();
                while j < events.len() && !matches!(events[j], Event::End(TagEnd::Heading(_))) {
                    if let Event::Text(t) | Event::Code(t) = &events[j] {
                        text.push_str(t);
                    }
                    j += 1;
                }
                let id = match id {
                    Some(id) => id.to_string(),
                    None => {
                        let base = slugify(&text);
                        let mut slug = base.clone();
                        let mut n = 1;
                        while anchors.contains(&slug) {
                            slug = format!("{base}-{n}");
                            n += 1;
                        }
                        slug
                    }
                };
                anchors.push(id.clone());
                let n = *level as u8;
                let class = if classes.is_empty() {
                    String::new()
                } else {
                    let c: Vec<String> = classes.iter().map(|c| esc(c)).collect();
                    format!(" class=\"{}\"", c.join(" "))
                };
                out.push(Event::Html(CowStr::from(format!(
                    "<h{n} id=\"{}\"{class}>",
                    esc(&id)
                ))));
                for e in &events[i + 1..j] {
                    out.push(match e {
                        Event::Html(h) | Event::InlineHtml(h) => Event::Text(h.clone()),
                        e => e.clone(),
                    });
                }
                out.push(Event::Html(CowStr::from(format!("</h{n}>\n"))));
                i = j + 1;
            }
            Event::Start(Tag::CodeBlock(kind)) => {
                let lang = match kind {
                    CodeBlockKind::Fenced(info) => info
                        .split([' ', ',', '{'])
                        .next()
                        .unwrap_or("")
                        .trim()
                        .to_string(),
                    CodeBlockKind::Indented => String::new(),
                };
                let mut j = i + 1;
                let mut code = String::new();
                while j < events.len() && !matches!(events[j], Event::End(TagEnd::CodeBlock)) {
                    if let Event::Text(t) = &events[j] {
                        code.push_str(t);
                    }
                    j += 1;
                }
                let attr = if lang.is_empty() || ["plain", "text", "txt"].contains(&lang.as_str()) {
                    String::new()
                } else {
                    format!(" data-lang=\"{}\"", esc(&lang))
                };
                out.push(Event::Html(CowStr::from(format!(
                    "<pre><code{attr}>{}</code></pre>\n",
                    esc(&code)
                ))));
                i = j + 1;
            }
            Event::Start(Tag::Image {
                dest_url, title, ..
            }) => {
                let mut j = i + 1;
                let mut alt = String::new();
                let mut depth = 0;
                while j < events.len() {
                    match &events[j] {
                        Event::End(TagEnd::Image) if depth == 0 => break,
                        Event::Start(Tag::Image { .. }) => depth += 1,
                        Event::End(TagEnd::Image) => depth -= 1,
                        Event::Text(t) | Event::Code(t) => alt.push_str(t),
                        _ => {}
                    }
                    j += 1;
                }
                if safe_link(dest_url) {
                    let title = if title.is_empty() {
                        String::new()
                    } else {
                        format!(" title=\"{}\"", esc(title))
                    };
                    out.push(Event::Html(CowStr::from(format!(
                        "<img src=\"{}\" alt=\"{}\"{title} />",
                        href(dest_url),
                        esc(&alt)
                    ))));
                } else {
                    out.push(Event::Text(CowStr::from(alt)));
                }
                i = j + 1;
            }
            Event::Start(Tag::Link {
                link_type,
                dest_url,
                title,
                id,
            }) => {
                let before = style.before(dest_url);
                let after = style.after(dest_url);
                if !safe_link(dest_url) {
                    kept.push(Open::Dropped);
                } else if before.is_empty() && after.is_empty() {
                    kept.push(Open::Plain);
                    let dest = if dest_url.starts_with('#') && dest_url.len() > 1 {
                        CowStr::from(format!("{path}{dest_url}"))
                    } else {
                        dest_url.clone()
                    };
                    out.push(Event::Start(Tag::Link {
                        link_type: *link_type,
                        dest_url: dest,
                        title: title.clone(),
                        id: id.clone(),
                    }));
                } else {
                    kept.push(Open::Styled(after));
                    out.push(Event::Html(CowStr::from(open_link(
                        *link_type, dest_url, title, path, style,
                    ))));
                    if !before.is_empty() {
                        out.push(Event::Html(CowStr::from(before)));
                    }
                }
                i += 1;
            }
            Event::End(TagEnd::Link) => {
                match kept.pop().unwrap_or(Open::Plain) {
                    Open::Dropped => {}
                    Open::Plain => out.push(Event::End(TagEnd::Link)),
                    Open::Styled(after) => {
                        out.push(Event::Html(CowStr::from(format!("{after}</a>"))));
                    }
                }
                i += 1;
            }
            e => {
                out.push(e.clone());
                i += 1;
            }
        }
    }
    let mut s = String::new();
    html::push_html(&mut s, out.into_iter());
    s
}

/// A link's `<a …>` as [`render_with`] writes it: its address, its title, the style's class
/// and `rel="noopener"` when it leaves the site.
fn open_link(
    link_type: LinkType,
    dest_url: &str,
    title: &str,
    path: &str,
    style: &LinkStyle,
) -> String {
    let dest = destination(link_type, dest_url, path);
    let title = if title.is_empty() {
        String::new()
    } else {
        format!(" title=\"{}\"", esc(title))
    };
    let class = style
        .class(dest_url)
        .map(|c| format!(" class=\"{c}\""))
        .unwrap_or_default();
    let rel = if crate::html::external(dest_url) {
        " rel=\"noopener\""
    } else {
        ""
    };
    format!("<a href=\"{}\"{title}{class}{rel}>", href(&dest))
}

/// The figure a paragraph makes when it holds one safe, titled image and nothing else, and how
/// many events it spans: `<figure><img src alt loading="lazy" /><figcaption>title`.
fn figure(events: &[Event<'_>]) -> Option<(String, usize)> {
    let Some(Event::Start(Tag::Image {
        dest_url, title, ..
    })) = events.get(1)
    else {
        return None;
    };
    if title.trim().is_empty() || !safe_link(dest_url) {
        return None;
    }
    let mut alt = String::new();
    let mut j = 2;
    loop {
        match events.get(j)? {
            Event::End(TagEnd::Image) => break,
            Event::Text(t) | Event::Code(t) => alt.push_str(t),
            Event::Start(Tag::Image { .. }) => return None,
            _ => {}
        }
        j += 1;
    }
    let mut end = j + 1;
    while matches!(events.get(end), Some(Event::SoftBreak | Event::HardBreak)) {
        end += 1;
    }
    if !matches!(events.get(end), Some(Event::End(TagEnd::Paragraph))) {
        return None;
    }
    Some((
        format!(
            "<figure><img src=\"{}\" alt=\"{}\" loading=\"lazy\" /><figcaption>{}</figcaption></figure>\n",
            href(dest_url),
            esc(&alt),
            esc(title.trim())
        ),
        end + 1,
    ))
}

/// One line of Markdown of which only links are kept, for a footer's credit: the text
/// escaped, every other markup dropped to its text, paragraphs and breaks as spaces, and the
/// links (unsafe ones dropped to their text) drawn as `style` says. No `<p>` around it.
pub fn render_links(text: &str, path: &str, style: &LinkStyle) -> String {
    let mut o = String::new();
    let mut open: Vec<Option<&'static str>> = Vec::new();
    let mut paragraphs = 0;
    for e in Parser::new_ext(text, options()) {
        match e {
            Event::Text(t) | Event::Code(t) | Event::Html(t) | Event::InlineHtml(t) => {
                o.push_str(&esc(&t));
            }
            Event::SoftBreak | Event::HardBreak => o.push(' '),
            Event::Start(Tag::Paragraph) => {
                if paragraphs > 0 {
                    o.push(' ');
                }
                paragraphs += 1;
            }
            Event::Start(Tag::Link {
                link_type,
                dest_url,
                title,
                ..
            }) => {
                if safe_link(&dest_url) {
                    o.push_str(&open_link(link_type, &dest_url, &title, path, style));
                    o.push_str(&style.before(&dest_url));
                    open.push(Some(style.after(&dest_url)));
                } else {
                    open.push(None);
                }
            }
            Event::End(TagEnd::Link) => {
                if let Some(Some(after)) = open.pop() {
                    o.push_str(after);
                    o.push_str("</a>");
                }
            }
            _ => {}
        }
    }
    o.trim().to_owned()
}

/// The text of a Markdown body with its markup gone, for summaries and search: words only, one
/// space between them.
pub fn plain(text: &str) -> String {
    let mut words = String::new();
    for e in Parser::new_ext(text, options()) {
        match e {
            Event::Text(t) | Event::Code(t) => words.push_str(&t),
            // Blocks and breaks part words; inline markup does not ("see [x](/x).").
            Event::End(
                TagEnd::Paragraph
                | TagEnd::Heading(_)
                | TagEnd::Item
                | TagEnd::CodeBlock
                | TagEnd::BlockQuote(_)
                | TagEnd::TableCell,
            )
            | Event::SoftBreak
            | Event::HardBreak => words.push(' '),
            _ => {}
        }
    }
    words.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn headings_code_and_anchors() {
        let html = render(
            "# Hello world\n\n## Hello world\n\n[up](#hello-world)\n\n```rust\nlet x = 1 < 2;\n```\n",
            "/blog/posts/hi/",
        );
        assert!(html.contains("<h1 id=\"hello-world\">Hello world</h1>"));
        assert!(html.contains("<h2 id=\"hello-world-1\">"));
        assert!(html.contains("href=\"/blog/posts/hi/#hello-world\""));
        assert!(html.contains("<pre><code data-lang=\"rust\">let x = 1 &lt; 2;\n</code></pre>"));
    }

    #[test]
    fn a_titled_image_alone_is_a_figure() {
        let html = render("![A gull](/i/g.jpg \"On the <pier>\")\n", "/");
        assert_eq!(
            html.trim(),
            "<figure><img src=\"/i/g.jpg\" alt=\"A gull\" loading=\"lazy\" /><figcaption>On the &lt;pier&gt;</figcaption></figure>"
        );
        // Untitled, or sharing its paragraph, it stays an inline image.
        for text in ["![A gull](/i/g.jpg)\n", "Look: ![A gull](/i/g.jpg \"t\")\n"] {
            let html = render(text, "/");
            assert!(!html.contains("<figure>"), "{html}");
            assert!(html.contains("<img src=\"/i/g.jpg\""), "{html}");
        }
        // An unsafe source is never a figure.
        assert!(!render("![x](javascript:1 \"t\")\n", "/").contains("<figure>"));
        // Raw figure HTML is still text.
        let raw = render("<figure><img src=\"/i/g.jpg\"></figure>\n", "/");
        assert!(raw.contains("&lt;figure&gt;") && !raw.contains("<figure>"));
    }

    #[test]
    fn raw_html_is_text_and_unsafe_links_drop() {
        let html = render(
            "<script>x</script>\n\n[go](javascript:alert(1)) and <b>b</b>",
            "/",
        );
        assert!(!html.contains("<script>"));
        assert!(html.contains("&lt;script&gt;"));
        assert!(!html.contains("javascript:"));
        assert!(html.contains("go"));
        assert_eq!(
            unsafe_links("a\n\n[x](javascript:1)"),
            vec![(3, "javascript:1".to_string())]
        );
    }

    #[test]
    fn styled_links_in_markdown() {
        let text = "See [out](https://example.test/a), [in](/a/), [up](#top), \
                    [brand](https://brand.example.test \"Brand\") and [mail](mailto:user@example.test).";
        let plain = render(text, "/p/");
        assert_eq!(render_with(text, "/p/", &LinkStyle::default()), plain);
        assert!(!plain.contains("↗") && !plain.contains("pfmark"));
        let marks = [crate::MarkLink {
            href: "https://brand.example.test".into(),
            image: "/marks/brand.webp".into(),
        }];
        let style = LinkStyle {
            external_arrow: true,
            marks: &marks,
        };
        let html = render_with(text, "/p/", &style);
        assert!(html.contains(&format!(
            "<a href=\"https://example.test/a\" rel=\"noopener\">out{}</a>",
            crate::html::LEAVES_SITE
        )));
        assert!(html.contains("<a href=\"/a/\">in</a>"));
        assert!(html.contains("<a href=\"/p/#top\">up</a>"));
        assert!(html.contains("<a href=\"mailto:user@example.test\">mail</a>"));
        assert!(html.contains("<a href=\"https://brand.example.test\" title=\"Brand\" class=\"marked\" rel=\"noopener\"><span class=\"pfmark\" aria-hidden=\"true\"><img src=\"/marks/brand.webp\" alt=\"\" width=\"64\" height=\"64\"></span>brand<span aria-hidden"));
        assert_eq!(html.matches("↗").count(), 2);
        assert_eq!(html.matches("pfmark").count(), 1);
        // Unsafe links still drop to their text.
        let dropped = render_with("[go](javascript:1)", "/", &style);
        assert!(!dropped.contains("<a") && dropped.contains("go"));
    }

    #[test]
    fn a_credit_keeps_only_links() {
        let style = LinkStyle {
            external_arrow: true,
            marks: &[],
        };
        assert_eq!(
            render_links(
                "Icons by *[Example](https://icons.example.test)* <b>x</b>",
                "",
                &style
            ),
            format!(
                "Icons by <a href=\"https://icons.example.test\" rel=\"noopener\">Example{}</a> &lt;b&gt;x&lt;/b&gt;",
                crate::html::LEAVES_SITE
            )
        );
        assert_eq!(
            render_links("[x](javascript:1) and [y](#a)", "", &LinkStyle::default()),
            "x and <a href=\"#a\">y</a>"
        );
    }

    #[test]
    fn slugs_and_plain() {
        assert_eq!(slugify("  Hello, World! 2 "), "hello-world-2");
        assert_eq!(plain("# A\n\nsome *b* `c`"), "A some b c");
        assert_eq!(
            plain("See [about](/a/), *now*.\n\n- one\n- two"),
            "See about, now. one two"
        );
    }
}
