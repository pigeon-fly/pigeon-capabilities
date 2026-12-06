//! The hero: `fly@1`'s masthead. A field of dots, with walks through it ([`walks`]); the brand
//! row (the mark framed as an app icon, the wordmark and its accented ending); the headline,
//! written as one `headline` or as `lines` (the first kept on one line, the typed words on a line
//! of their own on narrow screens), its typed words in CSS alone ([`typing`]), in an order the
//! page's seed may shuffle; a lede (Markdown) or intro paragraphs (a newline is a break wide
//! screens keep); and a row with a status chip and an email button showing the address.
//!
//! What is drawn at random comes from one [`Rng`] on the page's seed, in `fly@1`'s order: the
//! shuffle first, then the walks, so the same seed draws what `fly@1` drew.

use pigeon_kit::{Problem, Problems};
use pigeon_web::html::{esc, href};
use pigeon_web::markdown;
use serde::{Deserialize, Serialize};

use crate::content::{Block, Context, HeroStyle, MarkFit, action};
use crate::rng::{Rng, order};
use crate::walks::{self, Walks};
use crate::{codes, typing};

/// The typed words' order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Shuffle {
    /// As written.
    #[default]
    None,
    /// Shuffled once per build, from the page's seed.
    All,
    /// All but the last shuffled; the last always comes last (`fly@1`'s `last_word`).
    KeepLast,
}

impl Shuffle {
    /// Whether the words keep their order.
    pub fn is_none(&self) -> bool {
        *self == Shuffle::None
    }
}

/// The email button: its text, then the address in small type.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Contact {
    /// The button's text, such as `Email`.
    pub label: String,
    /// A plain address, such as `user@example.test`.
    pub email: String,
    /// The subject the message starts with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
}

fn blank(s: &str) -> bool {
    s.trim().is_empty()
}

/// Whether `email` is an address that can go in a `mailto:` link as it is.
fn plain_email(email: &str) -> bool {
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

/// A `mailto:` link's subject, percent-encoded (all but unreserved characters).
pub fn subject(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// The contact's `mailto:` link.
pub fn mailto(c: &Contact) -> String {
    match &c.subject {
        Some(s) => format!("mailto:{}?subject={}", c.email, subject(s)),
        None => format!("mailto:{}", c.email),
    }
}

/// What is wrong with a hero, beyond its links.
pub fn check(block: &Block) -> Problems {
    let mut out = Problems::new();
    let Block::Hero {
        style,
        headline,
        lines,
        typed,
        shuffle,
        contact,
        walks,
        ..
    } = block
    else {
        return out;
    };
    let err = |m: String| Problem::error(codes::EMPTY, format!("hero: {m}"));
    match (blank(headline), lines.is_empty()) {
        (true, true) => out.push(Problem::error(
            codes::EMPTY,
            "hero has no headline or lines",
        )),
        (false, false) => out.push(err("write `headline` or `lines`, not both".into())),
        _ => {}
    }
    if lines.iter().any(|l| blank(l)) {
        out.push(err("a line of `lines` is empty".into()));
    }
    if typed.iter().any(|w| blank(w)) {
        out.push(err("a word of `typed` is empty".into()));
    }
    if *shuffle != Shuffle::None && typed.len() < 2 {
        out.push(err("`shuffle` needs two or more `typed` words".into()));
    }
    if let Some(c) = contact {
        if !plain_email(&c.email) {
            out.push(
                Problem::error(
                    codes::LINK,
                    format!(
                        "hero: contact `email` `{}`: write a plain address, such as user@example.test",
                        c.email
                    ),
                )
                .with("link", c.email.as_str()),
            );
        }
        if blank(&c.label) {
            out.push(err("contact `label` is empty".into()));
        }
    }
    if let Some(w) = walks {
        if *style != HeroStyle::Walks {
            out.push(err("`walks` needs `style = \"walks\"`".into()));
        }
        for m in w.problems(&pigeon_web::config::TOKENS) {
            out.push(err(m));
        }
    }
    out
}

/// The typed words in the order they are typed, and the generator after the shuffle (the walks
/// draw on from there).
fn drawn(typed: &[String], shuffle: Shuffle, seed: u64) -> (Vec<String>, Rng) {
    let mut rng = Rng::new(seed);
    let words = match (shuffle, typed.split_last()) {
        (Shuffle::None, _) | (_, None) => typed.to_vec(),
        (Shuffle::All, _) => order(typed, None, &mut rng),
        (Shuffle::KeepLast, Some((last, head))) => order(head, Some(last), &mut rng),
    };
    (words, rng)
}

/// The hero's rules for its page's stylesheet: its typed words' keyframes and its walks' colour.
pub fn css(block: &Block, ctx: &Context) -> Option<String> {
    let Block::Hero {
        typed,
        shuffle,
        style,
        walks,
        ..
    } = block
    else {
        return None;
    };
    let mut o = String::new();
    if typed.len() > 1 {
        let (words, _) = drawn(typed, *shuffle, ctx.seed);
        o.push_str(&typing::css(&words, ctx.index));
    }
    if *style == HeroStyle::Walks {
        if let Some(c) = walks::css(walks.as_ref().unwrap_or(&Walks::default()), ctx.index) {
            o.push_str(&c);
        }
    }
    (!o.is_empty()).then_some(o)
}

/// `text` with each newline as a line break that only wide screens keep.
fn breaks(text: &str) -> String {
    text.split('\n')
        .map(esc)
        .collect::<Vec<_>>()
        .join("<br class=\"wbr\">")
}

/// Renders a hero (checked with [`check`]).
pub fn render(block: &Block, ctx: &Context) -> String {
    let Block::Hero {
        style,
        pill,
        mark,
        mark_alt,
        mark_fit,
        wordmark,
        wordmark_accent,
        headline,
        lines,
        typed,
        shuffle,
        lede,
        lede_wide,
        intro,
        status,
        contact,
        actions,
        walks,
    } = block
    else {
        return String::new();
    };
    let (words, mut rng) = drawn(typed, *shuffle, ctx.seed);
    let name = match style {
        HeroStyle::Plain => "plain",
        HeroStyle::Dots => "dots",
        HeroStyle::Walks => "walks",
    };
    let mut o = format!("<section class=\"block hero hero-{name}\">\n");
    match style {
        HeroStyle::Plain => {}
        HeroStyle::Dots => o.push_str("<div class=\"field\"></div>"),
        HeroStyle::Walks => o.push_str(&format!(
            "<div class=\"field\">{}</div>",
            walks::svg(
                &mut rng,
                walks.as_ref().unwrap_or(&Walks::default()),
                ctx.index
            )
        )),
    }
    o.push_str("<div class=\"pitch\">\n");
    let accent = wordmark_accent
        .as_deref()
        .filter(|a| !blank(a))
        .map(|a| format!("<span class=\"wm-accent\">{}</span>", esc(a)))
        .unwrap_or_default();
    if mark.is_some() || wordmark.is_some() {
        o.push_str("<div class=\"brandrow\">");
        if let Some(m) = mark {
            let fit = match mark_fit {
                MarkFit::Crop => "",
                MarkFit::Cover => " pmark-cover",
            };
            o.push_str(&format!(
                "<span class=\"pmark{fit}\"><img src=\"{}\" alt=\"{}\" width=\"64\" height=\"64\"></span>",
                href(m),
                esc(mark_alt.as_deref().unwrap_or(""))
            ));
        }
        if let Some(w) = wordmark {
            o.push_str(&format!("<span class=\"wm\">{}{accent}</span>", esc(w)));
        }
        o.push_str("</div>\n");
    }
    if let Some(p) = pill {
        o.push_str(&format!("<p class=\"pill\">{}</p>", esc(p)));
    }
    let slot = match words.as_slice() {
        [] => String::new(),
        [one] => format!("<span class=\"typed\">{}</span>", esc(one)),
        many => typing::html(many, ctx.index),
    };
    if lines.is_empty() {
        let lead = esc(headline.trim_end());
        if slot.is_empty() {
            o.push_str(&format!("<h1>{lead}</h1>"));
        } else {
            o.push_str(&format!("<h1>{lead} {slot}</h1>"));
        }
    } else {
        // Every line but the last kept whole; the typed words after the last, on a line of their
        // own where the screen is narrow.
        o.push_str("<h1>");
        let last = lines.len() - 1;
        for (i, line) in lines.iter().enumerate() {
            if i < last {
                o.push_str(&format!("<span class=\"l1\">{}</span><br>", esc(line)));
            } else if slot.is_empty() {
                o.push_str(&esc(line));
            } else {
                o.push_str(&format!("{} <span class=\"mbr\"></span>{slot}", esc(line)));
            }
        }
        o.push_str("</h1>");
    }
    o.push('\n');
    if let Some(l) = lede {
        o.push_str(&format!(
            "<div class=\"lede{}\">{}</div>",
            if *lede_wide { " wide" } else { "" },
            markdown::render_with(l, ctx.page_path, &ctx.links)
        ));
    }
    if !intro.is_empty() {
        o.push_str("<p class=\"bio\">");
        for (i, p) in intro.iter().enumerate() {
            let class = if i == 0 { "bio1" } else { "bio2" };
            o.push_str(&format!("<span class=\"{class}\">{}</span>", breaks(p)));
        }
        o.push_str("</p>\n");
    }
    let status = status
        .as_deref()
        .filter(|s| !blank(s))
        .map(|s| format!("<span class=\"invite\">{}</span>", esc(s)));
    let mail = contact.as_ref().map(|c| {
        format!(
            "<a class=\"button mail\" href=\"{}\">{} <span class=\"addr\">{}</span></a>",
            esc(&mailto(c)),
            esc(&c.label),
            esc(&c.email)
        )
    });
    if status.is_some() || mail.is_some() {
        o.push_str("<div class=\"cta\">");
        o.push_str(status.as_deref().unwrap_or_default());
        if status.is_some() && mail.is_some() {
            o.push_str("<span class=\"sep\" aria-hidden=\"true\">•</span>");
        }
        o.push_str(mail.as_deref().unwrap_or_default());
        o.push_str("</div>\n");
    }
    if !actions.is_empty() {
        o.push_str("<p class=\"actions\">");
        o.push_str(&actions.iter().map(action).collect::<Vec<_>>().join(" "));
        o.push_str("</p>\n");
    }
    o.push_str("</div>\n</section>");
    o
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_subject_is_percent_encoded() {
        assert_eq!(
            subject("Learn more: a&b ü"),
            "Learn%20more%3A%20a%26b%20%C3%BC"
        );
        let c = Contact {
            label: "Email".into(),
            email: "user@example.test".into(),
            subject: Some("Hi there".into()),
        };
        assert_eq!(mailto(&c), "mailto:user@example.test?subject=Hi%20there");
    }

    #[test]
    fn a_plain_email_only() {
        assert!(plain_email("user@example.test"));
        assert!(!plain_email("user@example.test?cc=x@example.test"));
        assert!(!plain_email("user"));
        assert!(!plain_email("a b@example.test"));
    }
}
