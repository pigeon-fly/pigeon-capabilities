//! The site-wide blocks, `header` and `footer`: the site's name, its nav, the footer's line
//! and links, from `site.toml`. Script-free: a footer's alternate wording is a `<details>`.

use pigeon_web::html::{anchor, esc, href};
use pigeon_web::{Footer, Link};

/// The header: a skip link, the site's name linking home, and the nav.
pub fn header(title: &str, home: &str, nav: &[Link]) -> String {
    let mut o = String::from("<a class=\"skip\" href=\"#main\">Skip to content</a>\n");
    o.push_str("<header class=\"site-header\">\n");
    o.push_str(&format!(
        "<a class=\"site-name\" href=\"{}\">{}</a>\n",
        href(home),
        esc(title)
    ));
    if !nav.is_empty() {
        o.push_str("<nav aria-label=\"Site\"><ul>");
        for l in nav {
            o.push_str(&format!("<li>{}</li>", anchor(&l.href, &l.label, None)));
        }
        o.push_str("</ul></nav>\n");
    }
    o.push_str("</header>\n");
    o
}

/// The footer: its line (with the alternate wording behind a disclosure), its links, and the
/// site's feeds.
pub fn footer(footer: Option<&Footer>, feeds: &[(String, String)]) -> String {
    let mut o = String::from("<footer class=\"site-footer\">\n");
    if let Some(f) = footer {
        match (&f.text, &f.alternate) {
            (Some(t), Some(a)) => o.push_str(&format!(
                "<details class=\"footer-line\"><summary>{}</summary><p>{}</p></details>\n",
                esc(t),
                esc(a)
            )),
            (Some(t), None) => o.push_str(&format!("<p class=\"footer-line\">{}</p>\n", esc(t))),
            _ => {}
        }
        if !f.links.is_empty() {
            o.push_str("<ul class=\"footer-links\">");
            for l in &f.links {
                o.push_str(&format!("<li>{}</li>", anchor(&l.href, &l.label, None)));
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
    o.push_str("</footer>\n");
    o
}
