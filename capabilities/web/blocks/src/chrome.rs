//! The site-wide blocks, `header` and `footer`: the site's name, its nav, the footer's line
//! and links, from `site.toml`. Script-free: a footer's alternate wording is a `<details>`, or
//! (`style = "swap"`) a checkbox whose label swaps the line's two wordings in CSS. Links are
//! drawn as the site's [`LinkStyle`] says (`_with`): a mark link's tile, the `↗`.

use pigeon_web::html::{LEAVES_SITE, LinkStyle, anchor, esc, external, href, styled_anchor};
use pigeon_web::{Footer, FooterLayout, FooterStyle, Link, markdown};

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
    header_at(title, home, nav, style, false, false)
}

/// [`header_with`] on a given page: `current` (the home page) marks the site's name
/// `aria-current="page"`; `link` (`[theme] site_name = "link"`) adds the class `link`, which
/// draws the name as a link where it is not current.
pub fn header_at(
    title: &str,
    home: &str,
    nav: &[Link],
    style: &LinkStyle,
    current: bool,
    link: bool,
) -> String {
    let mut o = skip();
    o.push_str("<header class=\"site-header\">\n");
    o.push_str(&format!(
        "<a class=\"site-name{}\" href=\"{}\"{}>{}</a>\n",
        if link { " link" } else { "" },
        href(home),
        if current {
            " aria-current=\"page\""
        } else {
            ""
        },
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
    if let Some(f) = footer.filter(|f| f.layout == FooterLayout::Split) {
        return split(f, feeds, style);
    }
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
        o.push_str(&links(f, style));
    }
    o.push_str(&feeds_list(feeds));
    if let Some(c) = footer.and_then(|f| f.credit.as_deref()) {
        o.push_str(&format!(
            "<p class=\"footer-credit\">{}</p>\n",
            markdown::render_links(c, "", style)
        ));
    }
    o.push_str("</footer>\n");
    o
}

/// The footer's links, as a row, or nothing.
fn links(f: &Footer, style: &LinkStyle) -> String {
    if f.links.is_empty() {
        return String::new();
    }
    let mut o = String::from("<ul class=\"footer-links\">");
    for l in &f.links {
        o.push_str(&format!(
            "<li>{}</li>",
            styled_anchor(&l.href, &l.label, None, style)
        ));
    }
    o.push_str("</ul>\n");
    o
}

/// The site's feeds, as a row of plain links, or nothing.
fn feeds_list(feeds: &[(String, String)]) -> String {
    if feeds.is_empty() {
        return String::new();
    }
    let mut o = String::from("<ul class=\"footer-feeds\">");
    for (label, path) in feeds {
        o.push_str(&format!("<li>{}</li>", anchor(path, label, None)));
    }
    o.push_str("</ul>\n");
    o
}

/// The footer in two columns (`layout = "split"`): at the start the feeds, then the line; at the
/// end `powered_text` and the `powered_by` link, then the links, then the credit.
fn split(f: &Footer, feeds: &[(String, String)], style: &LinkStyle) -> String {
    let mut o =
        String::from("<footer class=\"site-footer split\">\n<div class=\"footer-start\">\n");
    o.push_str(&feeds_list(feeds));
    if let Some(t) = &f.text {
        o.push_str(&format!("<p class=\"footer-line\">{}</p>\n", esc(t)));
    }
    o.push_str("</div>\n<div class=\"footer-end\">\n");
    let words = f.powered_text.as_deref().map(esc);
    let link = f
        .powered_by
        .as_ref()
        .map(|p| styled_anchor(&p.href, &p.label, None, style));
    let powered = match (words, link) {
        (Some(w), Some(l)) => Some(format!("{w} {l}")),
        (w, l) => w.or(l),
    };
    if let Some(p) = powered {
        o.push_str(&format!("<p class=\"footer-powered\">{p}</p>\n"));
    }
    o.push_str(&links(f, style));
    if let Some(c) = &f.credit {
        o.push_str(&format!(
            "<p class=\"footer-credit\">{}</p>\n",
            markdown::render_links(c, "", style)
        ));
    }
    o.push_str("</div>\n</footer>\n");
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

#[cfg(test)]
mod tests {
    use super::*;
    use pigeon_web::MarkLink;

    fn feeds() -> Vec<(String, String)> {
        vec![("Posts (Atom)".into(), "/posts/atom.xml".into())]
    }

    fn split_footer() -> Footer {
        Footer {
            text: Some("© Person A".into()),
            powered_text: Some("Powered by".into()),
            powered_by: Some(Link {
                label: "Brand".into(),
                href: "https://brand.example.test".into(),
            }),
            links: vec![Link {
                label: "Source".into(),
                href: "/source/".into(),
            }],
            credit: Some("Icons by [Example](https://icons.example.test)".into()),
            layout: FooterLayout::Split,
            ..Footer::default()
        }
    }

    #[test]
    fn a_split_footer_has_two_columns() {
        let marks = [MarkLink {
            href: "https://brand.example.test".into(),
            image: "/marks/brand.webp".into(),
        }];
        let style = LinkStyle {
            external_arrow: true,
            marks: &marks,
        };
        let html = footer_with(Some(&split_footer()), &feeds(), &style);
        let brand = styled_anchor("https://brand.example.test", "Brand", None, &style);
        assert!(
            brand.contains("pfmark") && brand.contains(LEAVES_SITE),
            "{brand}"
        );
        let credit =
            markdown::render_links("Icons by [Example](https://icons.example.test)", "", &style);
        assert_eq!(
            html,
            format!(
                "<footer class=\"site-footer split\">\n<div class=\"footer-start\">\n<ul class=\"footer-feeds\"><li><a href=\"/posts/atom.xml\">Posts (Atom)</a></li></ul>\n<p class=\"footer-line\">© Person A</p>\n</div>\n<div class=\"footer-end\">\n<p class=\"footer-powered\">Powered by {brand}</p>\n<ul class=\"footer-links\"><li><a href=\"/source/\">Source</a></li></ul>\n<p class=\"footer-credit\">{credit}</p>\n</div>\n</footer>\n"
            )
        );
    }

    #[test]
    fn a_split_footer_leaves_out_what_is_unset() {
        let f = Footer {
            layout: FooterLayout::Split,
            powered_by: Some(Link {
                label: "Brand".into(),
                href: "/brand/".into(),
            }),
            ..Footer::default()
        };
        assert_eq!(
            footer(Some(&f), &[]),
            "<footer class=\"site-footer split\">\n<div class=\"footer-start\">\n</div>\n<div class=\"footer-end\">\n<p class=\"footer-powered\"><a href=\"/brand/\">Brand</a></p>\n</div>\n</footer>\n"
        );
    }

    #[test]
    fn the_stacked_footer_is_as_before() {
        let f = Footer {
            layout: FooterLayout::Stacked,
            powered_text: None,
            ..split_footer()
        };
        assert_eq!(
            footer_with(Some(&f), &feeds(), &LinkStyle::default()),
            "<footer class=\"site-footer\">\n<p class=\"footer-line\">© Person A</p>\n<p class=\"footer-powered\"><a href=\"https://brand.example.test\" rel=\"noopener\">Brand</a></p>\n<ul class=\"footer-links\"><li><a href=\"/source/\">Source</a></li></ul>\n<ul class=\"footer-feeds\"><li><a href=\"/posts/atom.xml\">Posts (Atom)</a></li></ul>\n<p class=\"footer-credit\">Icons by <a href=\"https://icons.example.test\" rel=\"noopener\">Example</a></p>\n</footer>\n"
        );
        assert_eq!(
            footer(None, &[]),
            "<footer class=\"site-footer\">\n</footer>\n"
        );
    }

    #[test]
    fn the_header_marks_the_home_page_and_the_link_look() {
        let style = LinkStyle::default();
        let plain = header_with("Example", "/", &[], &style);
        assert!(plain.contains("<a class=\"site-name\" href=\"/\">Example</a>\n"));
        assert_eq!(header_at("Example", "/", &[], &style, false, false), plain);
        assert!(
            header_at("Example", "/", &[], &style, true, false)
                .contains("<a class=\"site-name\" href=\"/\" aria-current=\"page\">Example</a>\n")
        );
        assert!(
            header_at("Example", "/", &[], &style, false, true)
                .contains("<a class=\"site-name link\" href=\"/\">Example</a>\n")
        );
        assert!(header_at("Example", "/", &[], &style, true, true).contains(
            "<a class=\"site-name link\" href=\"/\" aria-current=\"page\">Example</a>\n"
        ));
    }
}
