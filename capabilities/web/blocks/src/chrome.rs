//! The site-wide blocks, `header` and `footer`: the site's name, its nav, the footer's line
//! and links, from `site.toml`. Script-free: a footer's alternate wording is a `<details>`, or
//! (`style = "swap"`) a checkbox whose label swaps the line's two wordings in CSS. Links are
//! drawn as the site's [`LinkStyle`] says (`_with`): a mark link's tile, the `↗`.

use pigeon_web::html::{LEAVES_SITE, LinkStyle, anchor, esc, external, href, styled_anchor};
use pigeon_web::{Footer, FooterStyle, Link, markdown};

/// The skip link alone: what a site without the header bar (`header = false`) keeps.
pub fn skip() -> String {
    String::from("<a class=\"skip\" href=\"#main\">Skip to content</a>\n")
}

/// The header: a skip link, the site's name linking home, and the nav.
pub fn header(title: &str, home: &str, nav: &[Link]) -> String {
    header_with(title, home, nav, &LinkStyle::default())
}

/// [`header`], its nav's links drawn as `style` says.
pub fn header_with(title: &str, home: &str, nav: &[Link], style: &LinkStyle) -> String {
    let mut o = skip();
    o.push_str("<header class=\"site-header\">\n");
    o.push_str(&format!(
        "<a class=\"site-name\" href=\"{}\">{}</a>\n",
        href(home),
        esc(title)
    ));
    if !nav.is_empty() {
        o.push_str("<nav aria-label=\"Site\"><ul>");
        for l in nav {
            o.push_str(&format!(
                "<li>{}</li>",
                styled_anchor(&l.href, &l.label, None, style)
            ));
        }
        o.push_str("</ul></nav>\n");
    }
    o.push_str("</header>\n");
    o
}

/// The footer: its line (with the alternate wording behind a disclosure), its links, and the
/// site's feeds.
pub fn footer(footer: Option<&Footer>, feeds: &[(String, String)]) -> String {
    footer_with(footer, feeds, &LinkStyle::default())
}

/// [`footer`], its links (but not the feeds') drawn as `style` says, with its `powered_by`
/// link after the line and its `credit` last, small and to the right.
pub fn footer_with(
    footer: Option<&Footer>,
    feeds: &[(String, String)],
    style: &LinkStyle,
) -> String {
    let mut o = String::from("<footer class=\"site-footer\">\n");
    if let Some(f) = footer.filter(|f| f.style == FooterStyle::Swap) {
        o.push_str(&swap_line(f, style));
    } else if let Some(f) = footer {
        match (&f.text, &f.alternate) {
            (Some(t), Some(a)) => o.push_str(&format!(
                "<details class=\"footer-line\"><summary>{}</summary><p>{}</p></details>\n",
                esc(t),
                esc(a)
            )),
            (Some(t), None) => o.push_str(&format!("<p class=\"footer-line\">{}</p>\n", esc(t))),
            _ => {}
        }
        if let Some(p) = &f.powered_by {
            o.push_str(&format!(
                "<p class=\"footer-powered\">{}</p>\n",
                styled_anchor(&p.href, &p.label, None, style)
            ));
        }
        if !f.links.is_empty() {
            o.push_str("<ul class=\"footer-links\">");
            for l in &f.links {
                o.push_str(&format!(
                    "<li>{}</li>",
                    styled_anchor(&l.href, &l.label, None, style)
                ));
            }
            o.push_str("</ul>\n");
        }
    }
    if !feeds.is_empty() {
        o.push_str("<ul class=\"footer-feeds\">");
        for (label, path) in feeds {
            o.push_str(&format!("<li>{}</li>", anchor(path, label, None)));
        }
        o.push_str("</ul>\n");
    }
    if let Some(c) = footer.and_then(|f| f.credit.as_deref()) {
        o.push_str(&format!(
            "<p class=\"footer-credit\">{}</p>\n",
            markdown::render_links(c, "", style)
        ));
    }
    o.push_str("</footer>\n");
    o
}

/// The footer's one line, `swap` style: the wording, which a hidden checkbox's label swaps for
/// the alternate and back, then its `powered_by` link and the links, with `↗` on those that
/// leave the site (whether or not the style asks for it) and a mark link's tile.
fn swap_line(f: &Footer, style: &LinkStyle) -> String {
    let mut o = String::from("<p class=\"footer-line swap\">");
    match (&f.text, &f.alternate) {
        (Some(t), Some(a)) => o.push_str(&format!(
            "<input type=\"checkbox\" id=\"footer-swap\" class=\"swap-box\"><label for=\"footer-swap\" class=\"copy\"><span class=\"t1\">{}</span><span class=\"t2\">{}</span></label>",
            esc(t),
            esc(a)
        )),
        (Some(t), None) => o.push_str(&format!("<span class=\"copy\">{}</span>", esc(t))),
        _ => {}
    }
    for l in f.powered_by.iter().chain(&f.links) {
        let (out, rel) = if external(&l.href) {
            (LEAVES_SITE, " rel=\"noopener\"")
        } else {
            ("", "")
        };
        let class = match style.class(&l.href) {
            Some(c) => format!("ext {c}"),
            None => "ext".into(),
        };
        o.push_str(&format!(
            " <a class=\"{class}\" href=\"{}\"{rel}>{}{}{out}</a>",
            href(&l.href),
            style.before(&l.href),
            esc(&l.label)
        ));
    }
    o.push_str("</p>\n");
    o
}
