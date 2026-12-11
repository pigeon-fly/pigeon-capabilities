//! Markdown, as every site renders it: pulldown-cmark with tables, footnotes, strikethrough, task
//! lists and heading attributes, no smart punctuation (as Zola renders it). Headings get a
//! slugified `id`, with `-1`, `-2` for repeats; fenced code is `<pre><code data-lang="x">`; a link
//! to `#x` becomes `{path}#x`, so a page works on every host it is served from.
//!
//! A titled image alone in its paragraph (`![alt](src "caption")`) is a `<figure>` with the
//! title as its `<figcaption>`; an image with no title renders as before.
//!
//! One rule differs from Zola: **raw HTML is shown as text**, never passed through
//! (design.md: `prose` renders "Markdown, raw HTML shown as text"). Links and images whose
//! address is not safe ([`crate::html::safe_link`]) are refused when the site is built
//! ([`unsafe_links`]); [`render`] drops them to their text if one reaches it anyway.
//!
//! A template may render some fenced blocks itself ([`Fences`]: a chart, a gallery): with
//! [`render_with_fences`], [`render_feed_with_fences`] and [`plain_with_fences`], a fenced block
//! whose language it answers is replaced by the HTML or text it gives, and its CSS rules and
//! problems are gathered. Fences are answered wherever they stand, in a list item or a quote
//! too; an indented code block has no language and is never asked about. Raw HTML around them
//! is still text, and a fence's own HTML is put in as it is: it is template code.

use pulldown_cmark::{CodeBlockKind, CowStr, Event, LinkType, Options, Parser, Tag, TagEnd, html};

use pigeon_kit::Problems;
use pigeon_kit::problem::Location;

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

/// What a fence is rendered for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    /// A page's HTML, with the page's stylesheet: [`render_with_fences`].
    Page,
    /// A feed entry's HTML, read with no stylesheet: [`render_feed_with_fences`].
    Feed,
    /// Plain text, for summaries and search: [`plain_with_fences`].
    Text,
}

/// A fenced code block with a language, as a [`Fences`] is asked about it.
#[derive(Clone, Copy, Debug)]
pub struct Fence<'a> {
    /// The language: the info string's first word (`chart` in ```` ```chart title ````).
    pub lang: &'a str,
    /// The whole info string after the opening fence.
    pub info: &'a str,
    /// The body: the lines between the fences, each ending in `\n`, a list item's or quote's
    /// indent and markers taken off.
    pub body: &'a str,
    /// Its index, from 0, among the fences answered before it in the same text: two answered
    /// fences are 0 and 1, whatever unanswered fences lie between.
    pub index: usize,
    /// The line, from 1, of its opening fence in the text rendered.
    pub line: u32,
    /// What it is rendered for.
    pub target: Target,
}

/// What a [`Fences`] gives for a fence it answers.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FenceOutput {
    /// The HTML put in the fence's place, as it is: trusted template code, never the author's
    /// text unescaped. Ignored for [`Target::Text`].
    pub html: String,
    /// CSS rules for the page's stylesheet. Ignored for [`Target::Text`].
    pub css: Vec<String>,
    /// The fence as plain text, for summaries and search. Used for [`Target::Text`].
    pub text: String,
    /// What is wrong with the fence. A problem at a file line ([`Location::File`], whatever its
    /// path) names a line of the fence's body, from 1; any other is about the whole fence.
    /// Gathered by the HTML renders; ignored for [`Target::Text`].
    pub problems: Problems,
}

/// The fenced blocks a caller renders itself, by language: a chart, a gallery. Web core knows
/// none; a template passes them in.
pub trait Fences {
    /// What `fence` renders as, or `None` when it is not this caller's: then it is code, as
    /// [`render`] writes it.
    fn fence(&self, fence: &Fence<'_>) -> Option<FenceOutput>;
}

/// No fences: every fenced block is code.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoFences;

impl Fences for NoFences {
    fn fence(&self, _: &Fence<'_>) -> Option<FenceOutput> {
        None
    }
}

/// A Markdown body rendered with [`Fences`]: its HTML, and its answered fences' rules and
/// problems.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Fenced {
    /// The HTML.
    pub html: String,
    /// The answered fences' CSS rules, in order, each once.
    pub css: Vec<String>,
    /// The answered fences' problems, each at [`Location::File`] with an empty path and its line,
    /// from 1, in the text rendered: a body line's own, or else its fence's opening line. A
    /// problem that was at a [`Location::Path`] keeps that path as its `path` data; one at a
    /// file line with a path (in a file the fence reads, such as a CSV) keeps its location.
    pub problems: Problems,
}

impl Fenced {
    /// Keeps a fence's rules and problems (its opening fence at `line`) and returns its HTML.
    fn take(&mut self, line: u32, given: FenceOutput) -> String {
        for rule in given.css {
            if !self.css.contains(&rule) {
                self.css.push(rule);
            }
        }
        for mut p in given.problems.0 {
            let (at, col) = match p.at.take() {
                // A problem in another file (a CSV the fence reads) stays where it is.
                Some(Location::File {
                    path: other,
                    line: l,
                    col,
                }) if !other.is_empty() => {
                    self.problems.push(p.at_file(other, l, col));
                    continue;
                }
                Some(Location::File { line: l, col, .. }) if l > 0 => (line.saturating_add(l), col),
                Some(Location::Path(path)) => {
                    p = p.with("path", path);
                    (line, 0)
                }
                _ => (line, 0),
            };
            self.problems.push(p.at_file("", at, col));
        }
        given.html
    }

    /// The problems at `file`, the text rendered having started at its line `first_line` (a
    /// page's `body_line` after its front matter): each line `l` becomes `first_line + l - 1`.
    /// A problem in another file keeps its own path and line.
    pub fn problems_in(&self, file: &str, first_line: u32) -> Problems {
        let mut out = Problems::new();
        for p in &self.problems.0 {
            let p = match &p.at {
                Some(Location::File { path, line, col }) if path.is_empty() => p.clone().at_file(
                    file,
                    first_line.saturating_add(*line).saturating_sub(1),
                    *col,
                ),
                _ => p.clone(),
            };
            out.push(p);
        }
        out
    }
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
    render_fenced(text, path, style, &NoFences, Target::Page).html
}

/// [`render_with`], each fenced block whose language `fences` answers replaced by the HTML it
/// gives for a page ([`Target::Page`]); the rules and problems of the answered fences are
/// gathered in the result. With [`NoFences`] its HTML is [`render_with`]'s, byte for byte.
pub fn render_with_fences(
    text: &str,
    path: &str,
    style: &LinkStyle,
    fences: &dyn Fences,
) -> Fenced {
    render_fenced(text, path, style, fences, Target::Page)
}

/// [`render`] for a feed: links plain, as a feed's entries are, and each answered fence the HTML
/// it gives for a feed ([`Target::Feed`]). With [`NoFences`] its HTML is [`render`]'s.
pub fn render_feed_with_fences(text: &str, path: &str, fences: &dyn Fences) -> Fenced {
    render_fenced(text, path, &LinkStyle::default(), fences, Target::Feed)
}

/// The language of a fenced block's info string: its first word, before a space, `,` or `{`.
fn fence_lang(info: &str) -> &str {
    info.split([' ', ',', '{']).next().unwrap_or("").trim()
}

/// The text of the code block that starts at `events[i]`, and the index of its end.
fn code_of(events: &[Event<'_>], i: usize) -> (String, usize) {
    let mut j = i + 1;
    let mut code = String::new();
    while j < events.len() && !matches!(events[j], Event::End(TagEnd::CodeBlock)) {
        if let Event::Text(t) = &events[j] {
            code.push_str(t);
        }
        j += 1;
    }
    (code, j)
}

/// Asks `fences` for the block at `events[i]`, which starts at byte `start` of `text`, as the
/// `index`-th answered fence: when it is a fenced block with a language and `fences` answers,
/// the fence's opening line, what it gave, and the index of the block's end.
fn ask(
    fences: &dyn Fences,
    text: &str,
    start: usize,
    events: &[Event<'_>],
    i: usize,
    index: usize,
    target: Target,
) -> Option<(u32, FenceOutput, usize)> {
    let Event::Start(Tag::CodeBlock(CodeBlockKind::Fenced(info))) = &events[i] else {
        return None;
    };
    let lang = fence_lang(info);
    if lang.is_empty() {
        return None;
    }
    let (body, end) = code_of(events, i);
    let line = line_of(text, start);
    let fence = Fence {
        lang,
        info,
        body: &body,
        index,
        line,
        target,
    };
    fences.fence(&fence).map(|given| (line, given, end))
}

/// [`render_with`] and the two fenced renders: the HTML, and the answered fences' rules and
/// problems.
fn render_fenced(
    text: &str,
    path: &str,
    style: &LinkStyle,
    fences: &dyn Fences,
    target: Target,
) -> Fenced {
    let (events, starts): (Vec<Event>, Vec<usize>) = Parser::new_ext(text, options())
        .into_offset_iter()
        .map(|(e, r)| (e, r.start))
        .unzip();
    let mut fenced = Fenced::default();
    let mut answered = 0;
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
            Event::Start(Tag::CodeBlock(_))
                if let Some((line, given, end)) =
                    ask(fences, text, starts[i], &events, i, answered, target) =>
            {
                answered += 1;
                let html = fenced.take(line, given);
                out.push(Event::Html(CowStr::from(html)));
                i = end + 1;
            }
            Event::Start(Tag::CodeBlock(kind)) => {
                let lang = match kind {
                    CodeBlockKind::Fenced(info) => fence_lang(info).to_string(),
                    CodeBlockKind::Indented => String::new(),
                };
                let (code, j) = code_of(&events, i);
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
    html::push_html(&mut fenced.html, out.into_iter());
    fenced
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
    plain_with_fences(text, &NoFences)
}

/// [`plain`], each fenced block whose language `fences` answers given as the text it gives for
/// [`Target::Text`] in place of its body. With [`NoFences`] it is [`plain`]'s, byte for byte.
pub fn plain_with_fences(text: &str, fences: &dyn Fences) -> String {
    let (events, starts): (Vec<Event>, Vec<usize>) = Parser::new_ext(text, options())
        .into_offset_iter()
        .map(|(e, r)| (e, r.start))
        .unzip();
    let mut words = String::new();
    let mut answered = 0;
    let mut i = 0;
    while i < events.len() {
        let e = &events[i];
        if let Some((_, given, end)) =
            ask(fences, text, starts[i], &events, i, answered, Target::Text)
        {
            answered += 1;
            words.push(' ');
            words.push_str(&given.text);
            words.push(' ');
            i = end + 1;
            continue;
        }
        i += 1;
        match e {
            Event::Text(t) | Event::Code(t) => words.push_str(t),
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

    /// Answers ```` ```tally ````: its HTML names its index, target and opening line; each body
    /// line `bad` is a problem at that line; a body line `whole` is a problem with no line, and
    /// one `path` a problem at a path.
    struct Tally;

    impl Fences for Tally {
        fn fence(&self, f: &Fence<'_>) -> Option<FenceOutput> {
            if f.lang != "tally" {
                return None;
            }
            let mut problems = Problems::new();
            for (n, l) in f.body.lines().enumerate() {
                let p = pigeon_kit::Problem::error(crate::codes::EMPTY, format!("{l} in tally"));
                match l {
                    "bad" => problems.push(p.at_file("", u32::try_from(n + 1).unwrap(), 2)),
                    "whole" => problems.push(p),
                    "path" => problems.push(p.at_path("series.0")),
                    "csv" => problems.push(p.at_file("content/charts/a.csv", 4, 1)),
                    _ => {}
                }
            }
            Some(FenceOutput {
                html: format!(
                    "<div class=\"tally\">{:?} {} at {}: {}</div>\n",
                    f.target,
                    f.index,
                    f.line,
                    esc(f.body.trim())
                ),
                css: vec![".tally{}".into(), format!(".tally-{}{{}}", f.index)],
                text: format!("tally {} of {}", f.index, f.info),
                problems,
            })
        }
    }

    /// Markdown that touches every path of the renderer.
    const SAMPLES: &[&str] = &[
        "# Hello world\n\n## Hello world\n\n[up](#hello-world)\n\n```rust\nlet x = 1 < 2;\n```\n",
        "![A gull](/i/g.jpg \"On the <pier>\")\n\n![x](javascript:1)\n",
        "<script>x</script>\n\n[go](javascript:alert(1)) and <b>b</b>\n",
        "```\nplain\n```\n\n```text\nt\n```\n\n    indented\n\n```tally\nnot asked\n```\n",
        "- one\n\n  ```chart\n  a = 1\n  ```\n\n> ```gallery\n> <img>\n> ```\n",
        "| a | b |\n|---|---|\n| 1 | 2 |\n\n~~x~~ [^1]\n\n[^1]: note\n\n- [x] done\n",
    ];

    #[test]
    fn no_fences_renders_as_before() {
        let marks = [crate::MarkLink {
            href: "https://brand.example.test".into(),
            image: "/marks/brand.webp".into(),
        }];
        let style = LinkStyle {
            external_arrow: true,
            marks: &marks,
        };
        for text in SAMPLES {
            for style in [&LinkStyle::default(), &style] {
                let f = render_with_fences(text, "/p/", style, &NoFences);
                assert_eq!(f.html, render_with(text, "/p/", style));
                assert!(f.css.is_empty() && f.problems.is_empty());
            }
            assert_eq!(
                render_feed_with_fences(text, "/p/", &NoFences).html,
                render(text, "/p/")
            );
            assert_eq!(plain_with_fences(text, &NoFences), plain(text));
        }
        // A language no fence answers is code, as it always was.
        let f = render_with_fences(SAMPLES[0], "/", &LinkStyle::default(), &Tally);
        assert!(
            f.html
                .contains("<pre><code data-lang=\"rust\">let x = 1 &lt; 2;\n</code></pre>")
        );
        assert!(f.css.is_empty());
    }

    #[test]
    fn an_answered_fence_is_its_html_and_raw_html_stays_text() {
        let text = "<b>before</b>\n\n```tally\n<script>x</script>\n```\n\n```rust\nlet a;\n```\n\n\
                    <i>between</i>\n\n``` tally two\nb\n```\n";
        let f = render_with_fences(text, "/p/", &LinkStyle::default(), &Tally);
        assert_eq!(
            f.html,
            "<p>&lt;b&gt;before&lt;/b&gt;</p>\n\
             <div class=\"tally\">Page 0 at 3: &lt;script&gt;x&lt;/script&gt;</div>\n\
             <pre><code data-lang=\"rust\">let a;\n</code></pre>\n\
             <p>&lt;i&gt;between&lt;/i&gt;</p>\n\
             <div class=\"tally\">Page 1 at 13: b</div>\n"
        );
        assert_eq!(f.css, [".tally{}", ".tally-0{}", ".tally-1{}"]);
        assert!(f.problems.is_empty());
        // For a feed, the fence is asked for its feed HTML; its rules come all the same.
        let feed = render_feed_with_fences(text, "/p/", &Tally);
        assert!(feed.html.contains("<div class=\"tally\">Feed 0 at 3:"));
        assert!(
            feed.html
                .contains("<div class=\"tally\">Feed 1 at 13: b</div>")
        );
        // Plain text takes the fence's text in place of its body (raw HTML is left out of plain
        // text, as it always was).
        assert_eq!(
            plain_with_fences(text, &Tally),
            "before tally 0 of tally let a; between tally 1 of tally two"
        );
        assert_eq!(plain(text), "before <script>x</script> let a; between b");
    }

    #[test]
    fn fences_in_lists_and_quotes_are_answered() {
        let text = "- one\n\n  ```tally\n  x\n  bad\n  ```\n\n> ```tally\n> y\n> ```\n";
        let f = render_with_fences(text, "/", &LinkStyle::default(), &Tally);
        assert!(
            f.html.contains(
                "<li>\n<p>one</p>\n<div class=\"tally\">Page 0 at 3: x\nbad</div>\n</li>"
            ),
            "{}",
            f.html
        );
        assert!(
            f.html
                .contains("<blockquote>\n<div class=\"tally\">Page 1 at 8: y</div>\n</blockquote>"),
            "{}",
            f.html
        );
        assert_eq!(f.problems.0.len(), 1);
        assert_eq!(f.problems.0[0].at, Some(Location::file("", 5, 2)));
    }

    #[test]
    fn fence_problems_are_at_lines_of_the_text() {
        // A fence at the top: its body's line 2 is the text's line 3.
        let text = "```tally\nok\nbad\nwhole\npath\n```\n";
        let f = render_with_fences(text, "/", &LinkStyle::default(), &Tally);
        let at: Vec<_> = f.problems.iter().map(|p| p.at.clone()).collect();
        assert_eq!(
            at,
            [
                Some(Location::file("", 3, 2)),
                Some(Location::file("", 1, 0)),
                Some(Location::file("", 1, 0)),
            ]
        );
        assert_eq!(
            f.problems.0[2].data.get("path"),
            Some(&serde_json::json!("series.0"))
        );
        // A page's body starts after its front matter: at the file's line 5 here, as
        // `front::Parsed::body_line` says. The fence opens on the body's line 3, its `bad` is the
        // body's line 4, and so the file's line 8.
        let file = "+++\ntitle = \"T\"\ndate = 2025-01-02\n+++\nIntro.\n\n```tally\nbad\n```\n";
        let parsed = crate::front::parse("content/posts/p.md", file).unwrap();
        let f = render_with_fences(&parsed.body, "/", &LinkStyle::default(), &Tally);
        let ps = f.problems_in("content/posts/p.md", parsed.body_line);
        assert_eq!(ps.0[0].at, Some(Location::file("content/posts/p.md", 8, 2)));
        assert_eq!(
            file.lines().nth(7),
            Some("bad"),
            "line 8 of the file is the fence's bad line"
        );
    }

    #[test]
    fn problems_in_a_file_the_fence_reads_stay_there() {
        let file = "+++\ntitle = \"T\"\n+++\n```tally\ncsv\nbad\n```\n";
        let parsed = crate::front::parse("content/posts/p.md", file).unwrap();
        let f = render_with_fences(&parsed.body, "/", &LinkStyle::default(), &Tally);
        let at: Vec<_> = f
            .problems_in("content/posts/p.md", parsed.body_line)
            .iter()
            .map(|p| p.at.clone())
            .collect();
        assert_eq!(
            at,
            [
                Some(Location::file("content/charts/a.csv", 4, 1)),
                Some(Location::file("content/posts/p.md", 6, 2)),
            ]
        );
    }
}
