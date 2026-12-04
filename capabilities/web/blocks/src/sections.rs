//! The landing page's sections, ported from `fly@1`'s page (the platform's `branding` crate):
//! `quotes` (quotes a reader may recognise, and a note), `checklist` (points to read before
//! starting), `story` (paragraphs with a photo floated in one, and a signature), `closing` (an
//! invitation with an email button and a note), `events` (a sample timeline card), and
//! `columns` (blocks side by side, in one of a few fixed layouts). Steps draw `fly@1`'s outcomes
//! list with `style = "list"` ([`StepsStyle`]).
//!
//! No script and no inline style; every text is escaped and every link checked.

use pigeon_kit::{Problem, Problems};
use pigeon_web::html::{anchor, esc, external, href};
use serde::{Deserialize, Serialize};

use crate::codes;
use crate::content::{self, Block, Context, check, heading};

/// How `steps` draws.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepsStyle {
    /// A list of outcomes: each number in a soft accent circle beside its title and body
    /// (`fly@1`'s "What you get").
    List,
}

/// A link: its text and where it goes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Link {
    pub title: String,
    /// A site path, a `#fragment`, or an `http(s)` or `mailto` URL.
    pub url: String,
}

/// One point of a checklist: its lead in bold, then text, a link, or both.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Point {
    pub lead: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<Link>,
}

/// A story's photo: a file under `static/`, floated at the start of one paragraph.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Photo {
    /// Its site path, such as `/story/photo.webp`.
    pub src: String,
    /// What it shows, for screen readers.
    pub alt: String,
    /// The paragraph it sits in, counting from one.
    #[serde(default = "first")]
    pub paragraph: usize,
}

fn first() -> usize {
    1
}

/// An email button: its text, then the address in small type.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Contact {
    pub label: String,
    /// A plain address, such as `user@example.test`.
    pub email: String,
    /// The subject the message starts with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
}

/// One event of a sample timeline.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Event {
    /// Such as `May 2023`, in mono.
    pub date: String,
    pub text: String,
    /// Where it was found, such as `bank email`, in a chip.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// Why it stands out: an event with a flag gets the accent dot and an accent chip.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flag: Option<String>,
}

/// How `columns` lays its blocks out on wide screens. Narrow screens stack them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Layout {
    /// Two columns of equal width, the blocks stretched to the same height.
    #[default]
    Halves,
    /// Two columns, the right one wider (5 to 6), the blocks at their own heights.
    WideRight,
}

impl Layout {
    fn class(self) -> &'static str {
        match self {
            Layout::Halves => "halves",
            Layout::WideRight => "wide-right",
        }
    }
}

/// The `ctx.index` of the `k`th block of the columns at `parent`: unique on a page of fewer
/// than a thousand blocks.
pub fn child_index(parent: usize, k: usize) -> usize {
    (parent + 1) * 1000 + k
}

/// The context a block of the columns at `ctx.index` renders in.
pub fn child_ctx<'a>(ctx: &Context<'a>, k: usize) -> Context<'a> {
    Context {
        index: child_index(ctx.index, k),
        ..ctx.clone()
    }
}

/// A plain email address: letters, digits and `._+-`, one `@`, a dot in the host.
pub fn plain_email(email: &str) -> bool {
    let Some((user, host)) = email.split_once('@') else {
        return false;
    };
    let ok = |s: &str| {
        !s.is_empty()
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b))
    };
    ok(user) && ok(host) && host.contains('.')
}

/// Whether `src` is a plain site path to an image (`/story/photo.webp`).
pub fn image_path(src: &str) -> bool {
    let Some(rest) = src.strip_prefix('/') else {
        return false;
    };
    let lower = rest.to_ascii_lowercase();
    [".webp", ".png", ".jpg", ".jpeg", ".avif", ".gif", ".svg"]
        .iter()
        .any(|e| lower.ends_with(e))
        && !rest
            .split('/')
            .any(|p| p.is_empty() || p == "." || p == "..")
        && rest
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"/._-".contains(&b))
}

/// A `mailto:` subject, percent-encoded.
fn subject(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn blank(s: &str) -> bool {
    s.trim().is_empty()
}

fn wrong(what: String) -> Problem {
    Problem::error(codes::EMPTY, what)
}

/// What is wrong with one of this module's blocks (the rest of [`check`] is the caller's).
pub fn problems(block: &Block, out: &mut Problems) {
    match block {
        Block::Quotes { quotes, .. } => {
            if !(1..=9).contains(&quotes.len()) || quotes.iter().any(|q| blank(q)) {
                out.push(wrong("quotes has one to nine `quotes`, none empty".into()));
            }
        }
        Block::Checklist { items, .. } => {
            if !(1..=8).contains(&items.len()) {
                out.push(wrong("checklist has one to eight `items`".into()));
            }
            for p in items {
                if p.text.is_none() && p.link.is_none() {
                    out.push(wrong(format!(
                        "checklist: point `{}` needs `text`, a `link` or both",
                        p.lead
                    )));
                }
            }
        }
        Block::Story {
            paragraphs, photo, ..
        } => {
            if !(1..=8).contains(&paragraphs.len()) || paragraphs.iter().any(|p| blank(p)) {
                out.push(wrong(
                    "story has one to eight `paragraphs`, none empty".into(),
                ));
            }
            if let Some(p) = photo {
                if !image_path(&p.src) {
                    out.push(
                        Problem::error(
                            codes::LINK,
                            format!(
                                "story: photo `{}` is not a plain site path to an image, such as /story/photo.webp",
                                p.src
                            ),
                        )
                        .with("link", p.src.as_str()),
                    );
                }
                if p.paragraph == 0 || p.paragraph > paragraphs.len() {
                    out.push(wrong(format!(
                        "story: the photo's `paragraph` counts from one, up to the {} paragraphs",
                        paragraphs.len()
                    )));
                }
                if blank(&p.alt) {
                    out.push(wrong("story: the photo's `alt` says what it shows".into()));
                }
            }
        }
        Block::Closing {
            title,
            text,
            contact,
            note,
            ..
        } => {
            if title.is_none() && text.is_none() && contact.is_none() && note.is_none() {
                out.push(wrong("closing has no title, text, contact or note".into()));
            }
            if let Some(c) = contact
                && !plain_email(&c.email)
            {
                out.push(
                    Problem::error(
                        codes::LINK,
                        format!(
                            "closing: `email` `{}`: write a plain address, such as user@example.test",
                            c.email
                        ),
                    )
                    .with("link", c.email.as_str()),
                );
            }
        }
        Block::Events { events, .. } => {
            if !(1..=10).contains(&events.len()) {
                out.push(wrong("events has one to ten `events`".into()));
            }
        }
        Block::Columns { blocks, .. } => {
            if !(2..=4).contains(&blocks.len()) {
                out.push(wrong("columns holds two to four `blocks`".into()));
            }
            for b in blocks {
                if matches!(b, Block::Columns { .. } | Block::Hero { .. }) {
                    out.push(wrong(format!(
                        "columns cannot hold a {} block",
                        b.type_name()
                    )));
                } else {
                    out.extend(check(b));
                }
            }
        }
        _ => {}
    }
}

/// A link, with an arrow when it leaves the site.
fn link(l: &Link) -> String {
    let arrow = if external(&l.url) {
        "<span aria-hidden=\"true\"> ↗</span>"
    } else {
        ""
    };
    format!("{}{arrow}", anchor(&l.url, &l.title, None))
}

/// The email button: its text, then the address.
fn mail(c: &Contact) -> String {
    let to = match &c.subject {
        Some(s) => format!("mailto:{}?subject={}", c.email, subject(s)),
        None => format!("mailto:{}", c.email),
    };
    format!(
        "<a class=\"button mail\" href=\"{}\">{} <span class=\"addr\">{}</span></a>",
        href(&to),
        esc(&c.label),
        esc(&c.email)
    )
}

/// Renders one of this module's blocks (any other renders empty).
pub fn render(block: &Block, ctx: &Context) -> Result<String, Problems> {
    Ok(match block {
        Block::Quotes {
            label,
            title,
            quotes,
            note_lead,
            note,
        } => {
            let mut o = format!(
                "<section class=\"block quotes\">{}\n<div class=\"qgrid\">\n",
                heading(label, title)
            );
            for q in quotes {
                o.push_str(&format!(
                    "<blockquote class=\"qt\">“{}”</blockquote>\n",
                    esc(q)
                ));
            }
            o.push_str("</div>\n");
            if note_lead.is_some() || note.is_some() {
                o.push_str("<p class=\"qnote\">");
                if let Some(l) = note_lead {
                    o.push_str(&format!("<b>{}</b>", esc(l)));
                }
                if let Some(n) = note {
                    if note_lead.is_some() {
                        o.push(' ');
                    }
                    o.push_str(&esc(n));
                }
                o.push_str("</p>\n");
            }
            o.push_str("</section>");
            o
        }
        Block::Checklist {
            label,
            title,
            items,
        } => {
            let mut o = format!(
                "<section class=\"block checklist\">{}\n<ul class=\"checks\">\n",
                heading(label, title)
            );
            for p in items {
                o.push_str(&format!("<li><b>{}</b>", esc(&p.lead)));
                if let Some(t) = &p.text {
                    o.push_str(&format!(" {}", esc(t)));
                }
                if let Some(l) = &p.link {
                    o.push(' ');
                    o.push_str(&link(l));
                }
                o.push_str("</li>\n");
            }
            o.push_str("</ul>\n</section>");
            o
        }
        Block::Story {
            label,
            title,
            paragraphs,
            photo,
            signature,
        } => {
            let mut o = format!(
                "<section class=\"block story\">{}\n<div class=\"tell\">\n",
                heading(label, title)
            );
            for (i, p) in paragraphs.iter().enumerate() {
                let img = photo
                    .as_ref()
                    .filter(|ph| ph.paragraph == i + 1)
                    .map(|ph| {
                        format!(
                            "<img class=\"story-photo\" src=\"{}\" alt=\"{}\" width=\"128\" height=\"160\">",
                            href(&ph.src),
                            esc(&ph.alt)
                        )
                    })
                    .unwrap_or_default();
                o.push_str(&format!("<p>{img}{}</p>\n", esc(p)));
            }
            o.push_str("</div>\n");
            if let Some(s) = signature {
                o.push_str(&format!("<p class=\"byline\">{}</p>\n", esc(s)));
            }
            o.push_str("</section>");
            o
        }
        Block::Closing {
            label,
            title,
            text,
            contact,
            note,
        } => {
            let mut o = format!(
                "<section class=\"block closing\"><div class=\"closing-head\">{}",
                heading(label, title)
            );
            if let Some(t) = text {
                o.push_str(&format!("<p class=\"closing-text\">{}</p>", esc(t)));
            }
            o.push_str("</div>\n");
            let button = contact.as_ref().map(mail).unwrap_or_default();
            match note.as_deref().filter(|n| !blank(n)) {
                Some(n) => {
                    let sep = if button.is_empty() {
                        ""
                    } else {
                        "<span class=\"mailsep\" aria-hidden=\"true\">•</span>"
                    };
                    o.push_str(&format!(
                        "<div class=\"mailrow\">{button}{sep}<span class=\"mailnote\">{}</span></div>\n",
                        esc(n)
                    ));
                }
                None if !button.is_empty() => {
                    o.push_str(&button);
                    o.push('\n');
                }
                None => {}
            }
            o.push_str("</section>");
            o
        }
        Block::Events {
            label,
            title,
            caption,
            tag,
            events,
        } => {
            let mut o = format!(
                "<section class=\"block events\">{}\n<div class=\"ev-frame\"><div class=\"ev-card\">",
                heading(label, title)
            );
            if caption.is_some() || tag.is_some() {
                o.push_str("<div class=\"ev-head\">");
                if let Some(c) = caption {
                    o.push_str(&format!("<b>{}</b>", esc(c)));
                }
                if let Some(t) = tag {
                    o.push_str(&format!("<span>{}</span>", esc(t)));
                }
                o.push_str("</div>");
            }
            o.push_str("\n<ol class=\"ev-list\">\n");
            for e in events {
                let mut chips = String::new();
                if let Some(s) = &e.source {
                    chips.push_str(&format!("<span class=\"src\">{}</span>", esc(s)));
                }
                if let Some(f) = &e.flag {
                    chips.push_str(&format!("<span class=\"flagc\">{}</span>", esc(f)));
                }
                if !chips.is_empty() {
                    chips = format!("<div class=\"s\">{chips}</div>");
                }
                o.push_str(&format!(
                    "<li class=\"ev{}\"><span class=\"d\">{}</span><span class=\"dot\"></span><div><div class=\"t\">{}</div>{chips}</div></li>\n",
                    if e.flag.is_some() { " flag" } else { "" },
                    esc(&e.date),
                    esc(&e.text),
                ));
            }
            o.push_str("</ol></div></div>\n</section>");
            o
        }
        Block::Columns {
            label,
            title,
            layout,
            blocks,
        } => {
            let mut o = format!(
                "<section class=\"block columns columns-{}\">{}\n<div class=\"cols\">\n",
                layout.class(),
                heading(label, title)
            );
            for (k, b) in blocks.iter().enumerate() {
                o.push_str(&content::render(b, &child_ctx(ctx, k))?);
                o.push('\n');
            }
            o.push_str("</div>\n</section>");
            o
        }
        _ => String::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emails_and_images() {
        assert!(plain_email("user@example.test"));
        for bad in [
            "user",
            "a@b",
            "a b@example.test",
            "a@example.test?x=1",
            "@x.y",
        ] {
            assert!(!plain_email(bad), "{bad}");
        }
        assert!(image_path("/story/photo.webp"));
        for bad in [
            "story/photo.webp",
            "//x/a.png",
            "/a/../b.png",
            "/a.txt",
            "/a b.png",
        ] {
            assert!(!image_path(bad), "{bad}");
        }
        assert_eq!(subject("Hi there & co"), "Hi%20there%20%26%20co");
    }

    #[test]
    fn children_have_their_own_index() {
        assert_eq!(child_index(0, 0), 1000);
        assert_eq!(child_index(2, 1), 3001);
    }
}
