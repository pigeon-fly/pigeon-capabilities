//! A gallery: a few photos drawn together, cropped to fill, then a caption. Written as a
//! Markdown fence whose body is TOML; [`render`] takes that body and draws it. No script and no
//! `style` attribute: what one gallery needs of its own (where a crop centres, how tall a
//! stacked photo is) goes into the page's own rules, by class.
//!
//! ```toml
//! layout = "feature"
//! caption = "A day out."
//!
//! [[photo]]
//! src = "/photos/a.jpg"
//! alt = "A red door in a white wall"
//! focus = "50% 40%"
//!
//! [[photo]]
//! src = "/photos/b.jpg"
//! alt = "A bicycle against the door"
//! size = 2
//! ```
//!
//! `layout = "feature"`, the only layout (and the default): by the number of photos,
//! - 4: the first large at the left (about square), the other three stacked at the right in
//!   equal rows (each about 3:2);
//! - 3: the first large at the left, the other two stacked at the right;
//! - 2: side by side, in equal halves;
//! - 1: the photo alone, the full width.
//!
//! The whole is 3:2 (4:3 on a narrow screen). Per photo: `src` (a site path of a file under
//! `static/`), `alt` (required), `focus` (`"x% y%"`: where the crop centres, CSS's
//! `object-position`; default the middle) and, on a stacked photo (with 3 or 4 photos), `size`
//! (its share of the column's height, a number from 0.1 to 10; default 1).
//!
//! A photo whose facts ([`pigeon_web::Repo::images`]) say it carries a GPS location is refused:
//! where it was taken would be published with it. Its size, when known, is the `<img>`'s
//! `width` and `height`.

use pigeon_kit::{Problem, Problems};
use pigeon_web::Repo;
use pigeon_web::html::{esc, href, safe_link};
use pigeon_web::markdown::line_of;
use serde::Deserialize;
use toml::Spanned;

use crate::codes;

/// The galleries' styles, which the site adds to its stylesheet when a page has a gallery.
pub const CSS: &str = include_str!("../assets/gallery.css");

/// The most photos a gallery holds.
pub const MAX_PHOTOS: usize = 4;

/// A gallery, drawn.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Gallery {
    /// Its HTML: a `<figure class="gallery feature">`. Empty when the body does not parse.
    pub html: String,
    /// Its own rules for the page's stylesheet (one a line), or empty.
    pub css: String,
    /// Its form for a feed, which keeps no style: the photos one after another, each with its
    /// `alt`, then the caption.
    pub feed: String,
    /// Its plain text, for summaries and search: the caption.
    pub text: String,
    /// What is wrong, at `Location::File` with an empty path and the line within the body
    /// (from 1): the caller names the file and adds the line the body starts at, less one.
    pub problems: Problems,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Raw {
    #[serde(default)]
    layout: Option<Spanned<String>>,
    #[serde(default)]
    caption: Option<String>,
    #[serde(default)]
    photo: Vec<Spanned<RawPhoto>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawPhoto {
    src: String,
    #[serde(default)]
    alt: Option<String>,
    #[serde(default)]
    focus: Option<String>,
    #[serde(default)]
    size: Option<f64>,
}

/// A problem at `line` of the body.
fn at(p: Problem, line: u32) -> Problem {
    p.at_file("", line, 0)
}

/// Whether `s` is a crop's centre: two percentages from 0 to 100 (`50% 40%`, `33.5% 0%`).
fn is_focus(s: &str) -> bool {
    let parts: Vec<&str> = s.split(' ').collect();
    parts.len() == 2
        && parts.iter().all(|p| {
            p.strip_suffix('%').is_some_and(|n| {
                let mut halves = n.split('.');
                let whole = halves.next().unwrap_or("");
                let frac = halves.next();
                halves.next().is_none()
                    && !whole.is_empty()
                    && whole.bytes().all(|b| b.is_ascii_digit())
                    && frac.is_none_or(|f| !f.is_empty() && f.bytes().all(|b| b.is_ascii_digit()))
                    && n.parse::<f64>().is_ok_and(|v| v <= 100.0)
            })
        })
}

/// Draws a gallery fence's `body` (TOML), the `n`th gallery of its page (from 1, naming its
/// classes `galN` and `gfN-i`), checking its photos against the repository's static files and
/// their facts.
pub fn render(body: &str, n: usize, repo: &Repo) -> Gallery {
    let mut problems = Problems::new();
    let raw: Raw = match toml::from_str(body) {
        Ok(r) => r,
        Err(e) => {
            let line = e.span().map_or(0, |s| line_of(body, s.start));
            problems.push(at(
                Problem::error(
                    codes::GALLERY,
                    format!("gallery does not parse: {}", e.message().trim()),
                ),
                line,
            ));
            return Gallery {
                problems,
                ..Gallery::default()
            };
        }
    };
    if let Some(l) = &raw.layout {
        if l.get_ref() != "feature" {
            problems.push(at(
                Problem::error(
                    codes::GALLERY,
                    format!(
                        "gallery layout `{}` is not a layout: use \"feature\"",
                        l.get_ref()
                    ),
                ),
                line_of(body, l.span().start),
            ));
        }
    }
    let count = raw.photo.len();
    if count == 0 || count > MAX_PHOTOS {
        let line = raw
            .photo
            .get(MAX_PHOTOS)
            .map_or(1, |p| line_of(body, p.span().start));
        problems.push(at(
            Problem::error(
                codes::GALLERY,
                format!(
                    "a gallery holds 1 to {MAX_PHOTOS} photos ([[photo]]); this one has {count}"
                ),
            ),
            line,
        ));
    }
    let stacked = count >= 3;
    let mut rules: Vec<String> = Vec::new();
    let mut cells: Vec<String> = Vec::new();
    let mut feed: Vec<String> = Vec::new();
    for (i, spanned) in raw.photo.iter().enumerate() {
        let line = line_of(body, spanned.span().start);
        let p = spanned.get_ref();
        let path = p.src.trim_start_matches('/');
        let site_path = p.src.starts_with('/') && !p.src.starts_with("//") && safe_link(&p.src);
        if !site_path || !repo.statics.contains(path) {
            problems.push(at(
                Problem::error(
                    codes::MISSING,
                    format!("gallery photo {} is not a file under static/", p.src),
                ),
                line,
            ));
        }
        let alt = p.alt.as_deref().map(str::trim).unwrap_or_default();
        if alt.is_empty() {
            problems.push(at(
                Problem::error(
                    codes::GALLERY,
                    format!(
                        "gallery photo {} has no alt: say what it shows, for those who cannot see it",
                        p.src
                    ),
                ),
                line,
            ));
        }
        let facts = repo.images.get(path);
        if facts.is_some_and(|f| f.gps) {
            problems.push(at(
                Problem::error(
                    codes::GALLERY,
                    format!(
                        "gallery photo {} carries a GPS location (in its EXIF): remove it before publishing, or where it was taken is published with it",
                        p.src
                    ),
                ),
                line,
            ));
        }
        let mut class = String::from(if i == 0 { "g-main" } else { "g-side" });
        if let Some(focus) = &p.focus {
            if is_focus(focus) {
                class.push_str(&format!(" gf{n}-{i}"));
                rules.push(format!(
                    ".gallery .g-grid img.gf{n}-{i} {{ object-position: {focus}; }}"
                ));
            } else {
                problems.push(at(
                    Problem::error(
                        codes::GALLERY,
                        format!(
                            "gallery photo {}: focus `{focus}` is not two percentages such as \"50% 40%\"",
                            p.src
                        ),
                    ),
                    line,
                ));
            }
        }
        if let Some(size) = p.size {
            if i == 0 || !stacked {
                problems.push(at(
                    Problem::error(
                        codes::GALLERY,
                        format!(
                            "gallery photo {}: size is for a stacked photo (the second to the fourth, with 3 or 4 photos)",
                            p.src
                        ),
                    ),
                    line,
                ));
            } else if !(0.1..=10.0).contains(&size) {
                problems.push(at(
                    Problem::error(
                        codes::GALLERY,
                        format!("gallery photo {}: size {size} is not from 0.1 to 10", p.src),
                    ),
                    line,
                ));
            }
        }
        let size = facts.map_or_else(String::new, |f| {
            format!(" width=\"{}\" height=\"{}\"", f.width, f.height)
        });
        let img = format!(
            "<img src=\"{}\" alt=\"{}\"{size} loading=\"lazy\" decoding=\"async\">",
            href(&p.src),
            esc(alt)
        );
        cells.push(img.replacen("<img ", &format!("<img class=\"{class}\" "), 1));
        feed.push(img);
    }
    let mut grid = String::from("g-grid");
    if (1..MAX_PHOTOS).contains(&count) {
        grid.push_str(&format!(" g-n{count}"));
    }
    if stacked {
        let sizes: Vec<f64> = raw
            .photo
            .iter()
            .skip(1)
            .map(|p| p.get_ref().size.unwrap_or(1.0))
            .collect();
        if sizes.iter().any(|s| (*s - 1.0).abs() > f64::EPSILON) {
            grid.push_str(&format!(" gal{n}"));
            let rows: Vec<String> = sizes.iter().map(|s| format!("minmax(0, {s}fr)")).collect();
            rules.push(format!(
                "figure.gallery .g-grid.gal{n} {{ grid-template-rows: {}; }}",
                rows.join(" ")
            ));
        }
    }
    let caption = raw.caption.as_deref().map(str::trim).unwrap_or_default();
    let figcaption = if caption.is_empty() {
        String::new()
    } else {
        format!("<figcaption>{}</figcaption>", esc(caption))
    };
    Gallery {
        html: format!(
            "<figure class=\"gallery feature\"><div class=\"{grid}\">{}</div>{figcaption}</figure>",
            cells.concat()
        ),
        css: rules.iter().map(|r| format!("{r}\n")).collect(),
        feed: format!("<figure>{}{figcaption}</figure>", feed.concat()),
        text: caption.to_owned(),
        problems,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pigeon_kit::problem::Location;
    use pigeon_web::ImageFacts;

    fn repo() -> Repo {
        let mut r = Repo::default();
        for (path, w, h, gps) in [
            ("photos/a.jpg", 1200, 1200, false),
            ("photos/b.jpg", 900, 600, false),
            ("photos/c.jpg", 900, 600, false),
            ("photos/d.webp", 900, 600, false),
            ("photos/located.jpg", 900, 600, true),
        ] {
            r.statics.insert(path.into());
            r.images.insert(
                path.into(),
                ImageFacts {
                    width: w,
                    height: h,
                    gps,
                },
            );
        }
        r.statics.insert("photos/unread.png".into());
        r
    }

    fn photo(src: &str, extra: &str) -> String {
        format!("\n[[photo]]\nsrc = \"{src}\"\nalt = \"Photo {src}\"\n{extra}")
    }

    fn lines(g: &Gallery) -> Vec<u32> {
        g.problems
            .iter()
            .map(|p| match &p.at {
                Some(Location::File { path, line, .. }) if path.is_empty() => *line,
                other => panic!("{other:?}"),
            })
            .collect()
    }

    #[test]
    fn four_photos_one_large_three_stacked() {
        let body = format!(
            "layout = \"feature\"\ncaption = \"A day & a night.\"\n{}{}{}{}",
            photo("/photos/a.jpg", "focus = \"50% 40%\"\n"),
            photo("/photos/b.jpg", ""),
            photo("/photos/c.jpg", "size = 2\nfocus = \"0% 100%\"\n"),
            photo("/photos/d.webp", "size = 1.5\n"),
        );
        let g = render(&body, 2, &repo());
        assert!(g.problems.is_empty(), "{}", g.problems);
        assert_eq!(
            g.html,
            "<figure class=\"gallery feature\"><div class=\"g-grid gal2\">\
<img class=\"g-main gf2-0\" src=\"/photos/a.jpg\" alt=\"Photo /photos/a.jpg\" width=\"1200\" height=\"1200\" loading=\"lazy\" decoding=\"async\">\
<img class=\"g-side\" src=\"/photos/b.jpg\" alt=\"Photo /photos/b.jpg\" width=\"900\" height=\"600\" loading=\"lazy\" decoding=\"async\">\
<img class=\"g-side gf2-2\" src=\"/photos/c.jpg\" alt=\"Photo /photos/c.jpg\" width=\"900\" height=\"600\" loading=\"lazy\" decoding=\"async\">\
<img class=\"g-side\" src=\"/photos/d.webp\" alt=\"Photo /photos/d.webp\" width=\"900\" height=\"600\" loading=\"lazy\" decoding=\"async\">\
</div><figcaption>A day &amp; a night.</figcaption></figure>"
        );
        assert_eq!(
            g.css,
            ".gallery .g-grid img.gf2-0 { object-position: 50% 40%; }\n\
.gallery .g-grid img.gf2-2 { object-position: 0% 100%; }\n\
figure.gallery .g-grid.gal2 { grid-template-rows: minmax(0, 1fr) minmax(0, 2fr) minmax(0, 1.5fr); }\n"
        );
        assert!(!g.html.contains("style="));
        assert_eq!(g.text, "A day & a night.");
        assert!(
            g.feed
                .starts_with("<figure><img src=\"/photos/a.jpg\" alt=\"Photo /photos/a.jpg\"")
        );
        assert!(
            g.feed
                .ends_with("<figcaption>A day &amp; a night.</figcaption></figure>")
        );
        assert!(!g.feed.contains("class="));
    }

    #[test]
    fn fewer_photos_and_no_caption() {
        let one = render(&photo("/photos/a.jpg", ""), 1, &repo());
        assert!(one.problems.is_empty(), "{}", one.problems);
        assert!(one.html.starts_with(
            "<figure class=\"gallery feature\"><div class=\"g-grid g-n1\"><img class=\"g-main\""
        ));
        assert!(one.html.ends_with("</div></figure>"));
        assert_eq!((one.css.as_str(), one.text.as_str()), ("", ""));
        let two = render(
            &format!(
                "{}{}",
                photo("/photos/a.jpg", ""),
                photo("/photos/b.jpg", "")
            ),
            1,
            &repo(),
        );
        assert!(two.html.contains("<div class=\"g-grid g-n2\">"));
        // Equal sizes need no rule of their own.
        let three = render(
            &format!(
                "{}{}{}",
                photo("/photos/a.jpg", ""),
                photo("/photos/b.jpg", "size = 1\n"),
                photo("/photos/c.jpg", "")
            ),
            1,
            &repo(),
        );
        assert!(three.problems.is_empty(), "{}", three.problems);
        assert!(three.html.contains("<div class=\"g-grid g-n3\">"));
        assert_eq!(three.css, "");
        for class in [".g-n1", ".g-n2", ".g-n3", ".g-main", "aspect-ratio: 4 / 3"] {
            assert!(CSS.contains(class), "{class}");
        }
    }

    #[test]
    fn a_photo_without_facts_has_no_size() {
        let g = render(&photo("/photos/unread.png", ""), 1, &repo());
        assert!(g.problems.is_empty(), "{}", g.problems);
        assert!(g.html.contains("<img class=\"g-main\" src=\"/photos/unread.png\" alt=\"Photo /photos/unread.png\" loading=\"lazy\" decoding=\"async\">"));
    }

    #[test]
    fn bad_galleries_are_refused_at_their_lines() {
        // Line 1 layout; the photos start at lines 3, 7, 11.
        let body = "layout = \"mosaic\"\n\n[[photo]]\nsrc = \"/photos/missing.jpg\"\nalt = \" \"\nsize = 2\n[[photo]]\nsrc = \"/photos/located.jpg\"\nalt = \"x\"\nfocus = \"left top\"\n[[photo]]\nsrc = \"photos/b.jpg\"\nalt = \"y\"\nsize = 0\n";
        let g = render(body, 1, &repo());
        let messages: Vec<&str> = g.problems.iter().map(|p| p.message.as_str()).collect();
        assert_eq!(
            g.problems.codes(),
            [
                "web.blocks.gallery",
                "web.blocks.missing",
                "web.blocks.gallery",
                "web.blocks.gallery",
                "web.blocks.gallery",
                "web.blocks.gallery",
                "web.blocks.missing",
                "web.blocks.gallery",
            ],
            "{messages:?}"
        );
        assert_eq!(lines(&g), [1, 3, 3, 3, 7, 7, 11, 11]);
        let all = messages.join("\n");
        for why in [
            "gallery layout `mosaic` is not a layout",
            "gallery photo /photos/missing.jpg is not a file under static/",
            "gallery photo /photos/missing.jpg has no alt",
            "size is for a stacked photo",
            "gallery photo /photos/located.jpg carries a GPS location",
            "focus `left top` is not two percentages",
            "gallery photo photos/b.jpg is not a file under static/",
            "size 0 is not from 0.1 to 10",
        ] {
            assert!(all.contains(why), "{why}\n{all}");
        }
        assert!(g.problems.iter().all(Problem::is_error));
    }

    #[test]
    fn counts_unknown_keys_and_bad_toml() {
        let none = render("caption = \"x\"\n", 1, &repo());
        assert_eq!(none.problems.codes(), ["web.blocks.gallery"]);
        assert!(none.problems.to_string().contains("1 to 4 photos"));
        let five: String = (0..5).map(|_| photo("/photos/b.jpg", "")).collect();
        let g = render(&five, 1, &repo());
        assert_eq!(g.problems.codes(), ["web.blocks.gallery"]);
        assert_eq!(lines(&g), [18]);
        let unknown = render("colour = \"red\"\n", 1, &repo());
        assert_eq!(unknown.problems.codes(), ["web.blocks.gallery"]);
        assert_eq!(unknown.html, "");
        let bad = render("caption = \"x\"\n[[photo]\n", 1, &repo());
        assert_eq!(lines(&bad), [2]);
        assert!(bad.problems.to_string().contains("gallery does not parse"));
    }

    #[test]
    fn focus_is_two_percentages() {
        for good in ["50% 40%", "0% 100%", "33.5% 0%"] {
            assert!(is_focus(good), "{good}");
        }
        for bad in [
            "50%",
            "50% 40% 1%",
            "101% 0%",
            "50%  40%",
            "-1% 0%",
            "50 40",
            "a% b%",
            "1.% 0%",
            "50%;x 0%",
        ] {
            assert!(!is_focus(bad), "{bad}");
        }
    }
}
