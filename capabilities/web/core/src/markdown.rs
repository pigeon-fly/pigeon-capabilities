//! Markdown, as every site renders it: pulldown-cmark with tables, footnotes, strikethrough,
//! task lists and heading attributes, no smart punctuation (from the platform's `blog`
//! template, which follows Zola). Headings get a slugified `id`, with `-1`, `-2` for repeats;
//! fenced code is `<pre><code data-lang="x">`; a link to `#x` becomes `{path}#x`, so a page
//! works on every host it is served from.
//!
//! One rule differs from `blog@1`: **raw HTML is shown as text**, never passed through
//! (design.md: `prose` renders "Markdown, raw HTML shown as text"). Links and images whose
//! address is not safe ([`crate::html::safe_link`]) are refused when the site is built
//! ([`unsafe_links`]); [`render`] drops them to their text if one reaches it anyway.

use pulldown_cmark::{CodeBlockKind, CowStr, Event, Options, Parser, Tag, TagEnd, html};

use crate::html::{esc, href, safe_link};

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
    let events: Vec<Event> = Parser::new_ext(text, options()).collect();
    let mut anchors: Vec<String> = Vec::new();
    let mut out: Vec<Event> = Vec::with_capacity(events.len());
    // For each open link and image: whether it was dropped (its end is dropped too).
    let mut kept: Vec<bool> = Vec::new();
    let mut i = 0;
    while i < events.len() {
        match &events[i] {
            Event::Html(h) | Event::InlineHtml(h) => {
                out.push(Event::Text(h.clone()));
                i += 1;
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
                let ok = safe_link(dest_url);
                kept.push(ok);
                if ok {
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
                }
                i += 1;
            }
            Event::End(TagEnd::Link) => {
                if kept.pop().unwrap_or(true) {
                    out.push(Event::End(TagEnd::Link));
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
    fn slugs_and_plain() {
        assert_eq!(slugify("  Hello, World! 2 "), "hello-world-2");
        assert_eq!(plain("# A\n\nsome *b* `c`"), "A some b c");
        assert_eq!(
            plain("See [about](/a/), *now*.\n\n- one\n- two"),
            "See about, now. one two"
        );
    }
}
