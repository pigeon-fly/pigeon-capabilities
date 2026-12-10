//! The site-wide blocks, `header` and `footer`: the site's name (and its mark), its nav, the
//! footer's line and links, from `site.toml`. Script-free: a footer's alternate wording is a
//! `<details>`, or (`style = "swap"`) a checkbox whose label swaps the line's two wordings in
//! CSS; a short credit (`credit_short`) is such a label too, showing the rest of the credit.
//! Links are drawn as the site's [`LinkStyle`] says (`_with`): a mark link's tile, the `↗`.
//!
//! What the original look did not have is styled by [`EXTRA_CSS`], which the site adds only
//! when it uses it ([`extra_css`]), so a site that sets none of it is served the same bytes.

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
    header_marked(title, home, nav, style, current, link, None)
}

/// The site's mark (`[theme] site_mark`): a picture drawn before the site's name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SiteMark<'a> {
    /// Its site path (`/marks/site.png`).
    pub src: &'a str,
    /// Its width and height in pixels, when the host read them.
    pub size: Option<(u32, u32)>,
}

/// [`header_at`] with the site's mark, if any, in a small rounded tile (cropped to fill, with
/// the ring a mark link's tile has) before the name: for the eye only (`alt=""`, the tile
/// `aria-hidden`), since the name follows. Styled by [`EXTRA_CSS`].
pub fn header_marked(
    title: &str,
    home: &str,
    nav: &[Link],
    style: &LinkStyle,
    current: bool,
    link: bool,
    mark: Option<SiteMark>,
) -> String {
    let mut o = skip();
    o.push_str("<header class=\"site-header\">\n");
    let tile = mark.map_or_else(String::new, |m| {
        let size = m.size.map_or_else(String::new, |(w, h)| {
            format!(" width=\"{w}\" height=\"{h}\"")
        });
        format!(
            "<span class=\"site-mark\" aria-hidden=\"true\"><img src=\"{}\" alt=\"\"{size}></span>",
            href(m.src)
        )
    });
    o.push_str(&format!(
        "<a class=\"site-name{}\" href=\"{}\"{}>{tile}{}</a>\n",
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
    if let Some(c) = footer.and_then(|f| credit(f, style)) {
        o.push_str(&c);
        o.push('\n');
    }
    o.push_str("</footer>\n");
    o
}

/// The styles of what the original footer and header did not have: the split footer's chosen
/// rows and separator, the short credit's label, the split footer's swap, the site's mark.
pub const EXTRA_CSS: &str = include_str!("../assets/chrome-extra.css");

/// [`EXTRA_CSS`] when the site uses any of it (`footer`'s [`Footer::needs_extra_css`], or a
/// site mark), else nothing.
pub fn extra_css(footer: Option<&Footer>, site_mark: bool) -> &'static str {
    if site_mark || footer.is_some_and(Footer::needs_extra_css) {
        EXTRA_CSS
    } else {
        ""
    }
}

/// The credit, or nothing: its links kept; with `credit_short`, those words as a label that
/// shows the rest of the credit when pressed (a hidden checkbox, `footer-credit-swap`).
fn credit(f: &Footer, style: &LinkStyle) -> Option<String> {
    let c = f.credit.as_deref()?;
    let rest = f
        .credit_short
        .as_deref()
        .and_then(|s| Some((s, c.strip_prefix(s)?)));
    Some(match rest {
        Some((short, rest)) => {
            let lead = if rest.starts_with(char::is_whitespace) {
                " "
            } else {
                ""
            };
            format!(
                "<p class=\"footer-credit swap\"><input type=\"checkbox\" id=\"footer-credit-swap\" class=\"swap-box\"><label for=\"footer-credit-swap\" class=\"copy\">{}</label><span class=\"more\">{lead}{}</span></p>",
                esc(short),
                markdown::render_links(rest.trim_start(), "", style)
            )
        }
        None => format!(
            "<p class=\"footer-credit\">{}</p>",
            markdown::render_links(c, "", style)
        ),
    })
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

/// The footer in two columns (`layout = "split"`): each column's items in order
/// ([`Footer::start_items`], [`Footer::end_items`]): by default at the start the feeds, then the
/// line; at the end `powered_text` and the `powered_by` link, then the links, then the credit.
/// An item with nothing to show is left out. Each item is on its own line; with `separator`,
/// a column is one line, its items joined by it (the class `inline`). Chosen columns add the
/// class `rows`. With `style = "swap"` the line's wording swaps for the alternate when pressed.
fn split(f: &Footer, feeds: &[(String, String)], style: &LinkStyle) -> String {
    let mut class = String::from("site-footer split");
    if f.rows() {
        class.push_str(" rows");
    }
    if f.separator.is_some() {
        class.push_str(" inline");
    }
    let mut o = format!("<footer class=\"{class}\">\n");
    for (side, items) in [("start", f.start_items()), ("end", f.end_items())] {
        o.push_str(&format!("<div class=\"footer-{side}\">\n"));
        let drawn: Vec<String> = items
            .into_iter()
            .filter_map(|item| split_item(f, item, feeds, style))
            .collect();
        match &f.separator {
            Some(sep) if !drawn.is_empty() => {
                let sep = format!(
                    "<span class=\"sep\" aria-hidden=\"true\">{}</span>",
                    esc(sep)
                );
                o.push_str(&drawn.join(&sep));
                o.push('\n');
            }
            _ => {
                for d in drawn {
                    o.push_str(&d);
                    o.push('\n');
                }
            }
        }
        o.push_str("</div>\n");
    }
    o.push_str("</footer>\n");
    o
}

/// One item of the split footer, without its line break, or nothing to show.
fn split_item(
    f: &Footer,
    item: &str,
    feeds: &[(String, String)],
    style: &LinkStyle,
) -> Option<String> {
    let line = |s: String| {
        s.strip_suffix('\n')
            .map(str::to_owned)
            .filter(|s| !s.is_empty())
    };
    match item {
        "powered" => {
            let words = f.powered_text.as_deref().map(esc);
            let link = f
                .powered_by
                .as_ref()
                .map(|p| styled_anchor(&p.href, &p.label, None, style));
            let powered = match (words, link) {
                (Some(w), Some(l)) => Some(format!("{w} {l}")),
                (w, l) => w.or(l),
            };
            powered.map(|p| format!("<p class=\"footer-powered\">{p}</p>"))
        }
        "line" => match (&f.text, &f.alternate, f.style) {
            (Some(t), Some(a), FooterStyle::Swap) => Some(format!(
                "<p class=\"footer-line swap\"><input type=\"checkbox\" id=\"footer-swap\" class=\"swap-box\"><label for=\"footer-swap\" class=\"copy\"><span class=\"t1\">{}</span><span class=\"t2\">{}</span></label></p>",
                esc(t),
                esc(a)
            )),
            (Some(t), _, _) => Some(format!("<p class=\"footer-line\">{}</p>", esc(t))),
            _ => None,
        },
        "feeds" => line(feeds_list(feeds)),
        "links" => line(links(f, style)),
        "credit" => credit(f, style),
        _ => None,
    }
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

    #[test]
    fn chosen_rows_joined_by_a_separator() {
        let f = Footer {
            start: Some(vec!["line".into(), "feeds".into()]),
            end: Some(vec!["powered".into(), "credit".into()]),
            separator: Some("•".into()),
            credit_short: Some("Icons".into()),
            ..split_footer()
        };
        let html = footer(Some(&f), &feeds());
        let sep = "<span class=\"sep\" aria-hidden=\"true\">•</span>";
        assert_eq!(
            html,
            format!(
                "<footer class=\"site-footer split rows inline\">\n<div class=\"footer-start\">\n<p class=\"footer-line\">© Person A</p>{sep}<ul class=\"footer-feeds\"><li><a href=\"/posts/atom.xml\">Posts (Atom)</a></li></ul>\n</div>\n<div class=\"footer-end\">\n<p class=\"footer-powered\">Powered by <a href=\"https://brand.example.test\" rel=\"noopener\">Brand</a></p>{sep}<p class=\"footer-credit swap\"><input type=\"checkbox\" id=\"footer-credit-swap\" class=\"swap-box\"><label for=\"footer-credit-swap\" class=\"copy\">Icons</label><span class=\"more\"> by <a href=\"https://icons.example.test\" rel=\"noopener\">Example</a></span></p>\n</div>\n</footer>\n"
            )
        );
        // Without the separator: one item a line, as before, in the chosen order.
        let rows = footer(
            Some(&Footer {
                separator: None,
                credit_short: None,
                ..f.clone()
            }),
            &feeds(),
        );
        assert!(
            rows.starts_with("<footer class=\"site-footer split rows\">\n<div class=\"footer-start\">\n<p class=\"footer-line\">© Person A</p>\n<ul class=\"footer-feeds\">"),
            "{rows}"
        );
        assert!(!rows.contains("footer-links") && !rows.contains("sep"));
        // A column with nothing to show is empty.
        let bare = footer(
            Some(&Footer {
                end: Some(vec!["links".into()]),
                links: Vec::new(),
                ..f
            }),
            &feeds(),
        );
        assert!(
            bare.contains("<div class=\"footer-end\">\n</div>\n"),
            "{bare}"
        );
    }

    #[test]
    fn the_split_footer_swaps_its_line() {
        let f = Footer {
            alternate: Some("© Person A (Person B)".into()),
            style: FooterStyle::Swap,
            ..split_footer()
        };
        let html = footer(Some(&f), &feeds());
        assert!(
            html.contains("<p class=\"footer-line swap\"><input type=\"checkbox\" id=\"footer-swap\" class=\"swap-box\"><label for=\"footer-swap\" class=\"copy\"><span class=\"t1\">© Person A</span><span class=\"t2\">© Person A (Person B)</span></label></p>\n"),
            "{html}"
        );
        // Its other parts are where they were, the class unchanged.
        assert!(html.starts_with(
            "<footer class=\"site-footer split\">\n<div class=\"footer-start\">\n<ul class=\"footer-feeds\">"
        ));
        // Ids are unique: the credit's label has its own.
        let both = footer(
            Some(&Footer {
                credit_short: Some("Icons".into()),
                ..f
            }),
            &feeds(),
        );
        assert_eq!(both.matches("id=\"footer-swap\"").count(), 1);
        assert_eq!(both.matches("id=\"footer-credit-swap\"").count(), 1);
    }

    #[test]
    fn the_stacked_footer_takes_a_short_credit() {
        let f = Footer {
            layout: FooterLayout::Stacked,
            credit: Some("Flags by [Example](/credits/)".into()),
            credit_short: Some("Flags".into()),
            ..Footer::default()
        };
        assert_eq!(
            footer(Some(&f), &[]),
            "<footer class=\"site-footer\">\n<p class=\"footer-credit swap\"><input type=\"checkbox\" id=\"footer-credit-swap\" class=\"swap-box\"><label for=\"footer-credit-swap\" class=\"copy\">Flags</label><span class=\"more\"> by <a href=\"/credits/\">Example</a></span></p>\n</footer>\n"
        );
    }

    #[test]
    fn the_extra_styles_come_only_when_used() {
        assert_eq!(extra_css(None, false), "");
        assert_eq!(extra_css(Some(&split_footer()), false), "");
        assert_eq!(extra_css(None, true), EXTRA_CSS);
        let rows = Footer {
            separator: Some("·".into()),
            ..split_footer()
        };
        assert_eq!(extra_css(Some(&rows), false), EXTRA_CSS);
        let swap = Footer {
            style: FooterStyle::Swap,
            ..split_footer()
        };
        assert_eq!(extra_css(Some(&swap), false), EXTRA_CSS);
        // Stacked and swapped is the original look, styled by the blocks' stylesheet.
        let stacked = Footer {
            layout: FooterLayout::Stacked,
            ..swap
        };
        assert_eq!(extra_css(Some(&stacked), false), "");
        for class in [
            ".site-mark",
            ".footer-credit .more",
            ".site-footer.inline",
            ".sep",
        ] {
            assert!(EXTRA_CSS.contains(class), "{class}");
        }
    }

    #[test]
    fn the_header_draws_the_site_mark() {
        let style = LinkStyle::default();
        let mark = SiteMark {
            src: "/marks/site one.png",
            size: Some((64, 48)),
        };
        assert_eq!(
            header_marked("Example", "/", &[], &style, false, true, Some(mark)),
            "<a class=\"skip\" href=\"#main\">Skip to content</a>\n<header class=\"site-header\">\n<a class=\"site-name link\" href=\"/\"><span class=\"site-mark\" aria-hidden=\"true\"><img src=\"/marks/site%20one.png\" alt=\"\" width=\"64\" height=\"48\"></span>Example</a>\n</header>\n"
        );
        let bare = header_marked(
            "Example",
            "/",
            &[],
            &style,
            true,
            false,
            Some(SiteMark { size: None, ..mark }),
        );
        assert!(
            bare.contains("<a class=\"site-name\" href=\"/\" aria-current=\"page\"><span class=\"site-mark\" aria-hidden=\"true\"><img src=\"/marks/site%20one.png\" alt=\"\"></span>Example</a>"),
            "{bare}"
        );
        assert_eq!(
            header_marked("Example", "/", &[], &style, true, true, None),
            header_at("Example", "/", &[], &style, true, true)
        );
    }
}
