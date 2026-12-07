//! `convert`: an old template's repository as `site@1`'s. Each old template maps onto blocks
//! and collections; whatever has no place is left out with a `site.dropped` note naming it.
//!
//! | Old | Becomes |
//! | --- | --- |
//! | `blog@1` | collections `posts` (`/posts/:slug/`, with feeds) and `pages` (`/pages/:slug/`); the home page a hero (avatar, intro) and the posts |
//! | `blog@2` | the same collections; the home page the hero (picture, headline, typed words, bio, links) and a timeline of the posts, with `content/timeline.toml`'s tracks when there is one |
//! | `landing@1` | the hero, sections as steps, tiles, prose and links; `content/pages/*.md` the collection `pages` at `/:slug/` |
//! | `branding@1`, `fly@1` | the hero (calm and wandering walks for branding, wandering ones in the accent for fly) with the mark; `quotes`; the outcomes as a `list` of steps beside their timeline (`columns` of `steps` and `events`); a `checklist`; `connected` steps and tiles with their pictures; the story beside the closing (`columns`); the swap footer; the old look (tokens, fonts, width, compact density, no header, no script) and icons |
//! | `timeline@1` | a hero (title, intro) and a timeline block reading `content/timeline.toml`, kept as it is |
//!
//! The URLs stay: a blog's posts are still at `/posts/:slug/` and its pages at
//! `/pages/:slug/`, a landing page's pages at `/:slug/`.

use std::collections::BTreeMap;

use pigeon_kit::{Problem, Problems};
use pigeon_web::config::FILE;
use pigeon_web::config::Icons;
use pigeon_web::front::Front;
use pigeon_web::{
    Collection, Density, Footer, Link, Repo, SiteConfig, TemplateRef, Theme, Variant,
};
use pigeon_web_blocks::hero::{Contact, Shuffle};
use pigeon_web_blocks::sections::{self, Event, Layout, Photo, Point};
use pigeon_web_blocks::walks::{Kind, Walks};
use pigeon_web_blocks::{Action, Block, HeroStyle, MarkFit, Step, StepsStyle, Tile, Visual};
use serde::Serialize;
use toml::{Table, Value};

use crate::build::PageFile;
use crate::codes;

/// A converted repository.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Converted {
    /// The old template, as its `site.toml` named it.
    pub from: String,
    /// The repository's text files after conversion, whole: every file given, with
    /// `.pigeon/site.toml`, `content/index.toml` and the Markdown entries rewritten.
    pub files: BTreeMap<String, String>,
    /// What was left out, as `site.dropped` notes.
    pub notes: Problems,
}

struct Ctx {
    files: BTreeMap<String, String>,
    notes: Problems,
}

impl Ctx {
    fn drop(&mut self, file: &str, what: impl Into<String>) {
        self.notes
            .push(Problem::note(codes::DROPPED, what.into()).at_file(file, 0, 0));
    }

    fn put_toml<T: Serialize>(&mut self, file: &str, value: &T) -> Result<(), Problems> {
        let text = toml::to_string(value).map_err(|e| {
            Problems::one(Problem::error(
                codes::CONVERT,
                format!("{file} cannot be written: {e}"),
            ))
        })?;
        self.files.insert(file.into(), text);
        Ok(())
    }
}

fn refuse(file: &str, message: impl Into<String>) -> Problems {
    Problems::one(Problem::error(codes::CONVERT, message.into()).at_file(file, 0, 0))
}

fn read_table(repo: &Repo, file: &str) -> Result<Option<Table>, Problems> {
    match repo.file(file) {
        None => Ok(None),
        Some(text) => text
            .parse::<Table>()
            .map(Some)
            .map_err(|e| refuse(file, format!("{file} is not TOML: {}", e.message()))),
    }
}

fn s(t: &Table, key: &str) -> Option<String> {
    t.get(key).and_then(Value::as_str).map(str::to_owned)
}

fn strings(t: &Table, key: &str) -> Vec<String> {
    t.get(key)
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

fn tables<'a>(t: &'a Table, key: &str) -> Vec<&'a Table> {
    t.get(key)
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_table).collect())
        .unwrap_or_default()
}

fn table<'a>(t: &'a Table, key: &str) -> Option<&'a Table> {
    t.get(key).and_then(Value::as_table)
}

/// Notes every key of `t` not in `known`, as `where.key`.
fn leftovers(ctx: &mut Ctx, file: &str, place: &str, t: &Table, known: &[&str]) {
    for k in t.keys() {
        if !known.contains(&k.as_str()) {
            let at = if place.is_empty() {
                k.clone()
            } else {
                format!("{place}.{k}")
            };
            ctx.drop(
                file,
                format!("`{at}` has no place in site@1 and is left out"),
            );
        }
    }
}

/// Links written `{ title, link }` (blog, landing, timeline) or `{ title, url }` (branding).
fn links(t: &Table, key: &str) -> Vec<Link> {
    tables(t, key)
        .into_iter()
        .filter_map(|l| {
            Some(Link {
                label: s(l, "title")?,
                href: s(l, "link")
                    .or_else(|| s(l, "url"))
                    .or_else(|| s(l, "href"))?,
            })
        })
        .collect()
}

fn site_config(title: String, description: String) -> SiteConfig {
    SiteConfig {
        icons: None,
        template: "site@1".into(),
        variant: Variant::Public,
        title,
        description,
        language: "en".into(),
        theme: Theme::default(),
        nav: Vec::new(),
        footer: None,
        mark_links: Vec::new(),
        header: true,
        scripts: true,
        collections: BTreeMap::new(),
    }
}

fn collection(path: &str, permalink: &str, feed: bool, title: &str) -> Collection {
    Collection {
        path: path.into(),
        permalink: permalink.into(),
        feed,
        title: Some(title.into()),
        dated: None,
        tag_pages: false,
        tag_permalink: None,
        meta: Vec::new(),
        meta_tracks: Default::default(),
    }
}

/// Rewrites the Markdown files under `folder` to site@1's front matter: `taxonomies.tags` as
/// `tags`, `extra.og_image` as `image`, aliases as site paths.
fn rewrite_entries(repo: &Repo, folder: &str, ctx: &mut Ctx) -> Result<(), Problems> {
    let files: Vec<(String, String)> = repo
        .files
        .iter()
        .filter(|(f, _)| {
            f.strip_prefix(folder)
                .is_some_and(|n| n.ends_with(".md") && !n.contains('/'))
        })
        .map(|(f, t)| (f.clone(), t.clone()))
        .collect();
    for (file, text) in files {
        let (front, body, _) = pigeon_web::front::split(&file, &text)?;
        let mut t: Table = front.parse().map_err(|e: toml::de::Error| {
            refuse(&file, format!("{file}: front matter: {}", e.message()))
        })?;
        let mut out = Front {
            title: s(&t, "title").unwrap_or_default(),
            description: s(&t, "description"),
            date: t.remove("date"),
            updated: t.remove("updated"),
            ..Front::default()
        };
        out.aliases = strings(&t, "aliases")
            .into_iter()
            .map(|a| format!("/{}/", a.trim_matches('/')))
            .collect();
        out.draft = t.get("draft").and_then(Value::as_bool).unwrap_or(false);
        if let Some(tax) = table(&t, "taxonomies") {
            out.tags = strings(tax, "tags");
            leftovers(ctx, &file, "taxonomies", tax, &["tags"]);
        }
        out.tags.extend(strings(&t, "tags"));
        if let Some(extra) = table(&t, "extra") {
            out.image = s(extra, "og_image");
            leftovers(ctx, &file, "extra", extra, &["og_image"]);
        }
        leftovers(
            ctx,
            &file,
            "",
            &t,
            &[
                "title",
                "description",
                "aliases",
                "draft",
                "taxonomies",
                "tags",
                "extra",
            ],
        );
        let front = toml::to_string(&out)
            .map_err(|e| refuse(&file, format!("{file} cannot be written: {e}")))?;
        ctx.files
            .insert(file.clone(), format!("+++\n{front}+++\n{body}"));
    }
    Ok(())
}

/// Converts a repository whose `.pigeon/site.toml` names an old template.
pub fn convert(repo: &Repo) -> Result<Converted, Problems> {
    let site = read_table(repo, FILE)?.ok_or_else(|| refuse(FILE, format!("{FILE} is missing")))?;
    let from = s(&site, "template").ok_or_else(|| refuse(FILE, "site.toml names no template"))?;
    let Some(t) = TemplateRef::parse(&from) else {
        return Err(refuse(
            FILE,
            format!("template `{from}` is not a name@major"),
        ));
    };
    let mut ctx = Ctx {
        files: repo.files.clone(),
        notes: Problems::new(),
    };
    match (t.name.as_str(), t.major) {
        ("blog", 1 | 2) => blog(repo, &site, t.major, &mut ctx)?,
        ("landing", 1) => landing(repo, &site, &mut ctx)?,
        ("branding", 1) => branding(repo, &site, Kind::Both, &mut ctx)?,
        ("fly", 1) => branding(repo, &site, Kind::Wandering, &mut ctx)?,
        ("timeline", 1) => timeline(repo, &site, &mut ctx)?,
        ("site", _) => return Err(refuse(FILE, "the site is already site@1")),
        _ => {
            return Err(refuse(
                FILE,
                format!(
                    "template `{from}`: convert reads blog@1, blog@2, branding@1, fly@1, landing@1 and timeline@1"
                ),
            ));
        }
    }
    Ok(Converted {
        from,
        files: ctx.files,
        notes: ctx.notes,
    })
}

fn blog(repo: &Repo, file: &Table, major: u64, ctx: &mut Ctx) -> Result<(), Problems> {
    let settings = table(file, "site").ok_or_else(|| refuse(FILE, "site.toml has no [site]"))?;
    let mut config = site_config(
        s(settings, "title").unwrap_or_default(),
        s(settings, "description").unwrap_or_default(),
    );
    config.nav = links(settings, "nav");
    config.collections.insert(
        "posts".into(),
        collection("content/posts", "/posts/:slug/", true, "Posts"),
    );
    let mut pages = collection("content/pages", "/pages/:slug/", false, "Pages");
    pages.dated = Some(false);
    config.collections.insert("pages".into(), pages);
    for f in strings(file, "features") {
        if f != "feed" && f != "fonts" && f != "commit" {
            ctx.drop(
                FILE,
                format!("feature `{f}` has no place in site@1 and is left out"),
            );
        }
    }
    ctx.drop(
        FILE,
        "the posts' feed moves from /posts/posts_feed.xml to /posts/feed.xml (and /posts/rss.xml)",
    );
    let mut blocks = Vec::new();
    if major == 1 {
        leftovers(
            ctx,
            FILE,
            "site",
            settings,
            &["title", "description", "intro", "avatar", "nav"],
        );
        blocks.push(Block::Hero {
            style: HeroStyle::Plain,
            pill: None,
            mark: s(settings, "avatar"),
            mark_alt: s(settings, "avatar").map(|_| s(settings, "title").unwrap_or_default()),
            mark_fit: MarkFit::Crop,
            lede_wide: false,
            wordmark: None,
            headline: config.title.clone(),
            wordmark_accent: None,
            lines: Vec::new(),
            shuffle: Shuffle::None,
            intro: Vec::new(),
            status: None,
            contact: None,
            walks: None,
            typed: Vec::new(),
            lede: s(settings, "intro"),
            actions: Vec::new(),
        });
        blocks.push(Block::Posts {
            label: None,
            collection: "posts".into(),
            title: None,
            limit: None,
            tag: None,
            empty: None,
            summaries: false,
            group: None,
            date_format: None,
            filter: None,
        });
    } else {
        let hero =
            table(settings, "hero").ok_or_else(|| refuse(FILE, "blog@2 has no [site.hero]"))?;
        leftovers(
            ctx,
            FILE,
            "site",
            settings,
            &["title", "description", "nav", "hero"],
        );
        leftovers(
            ctx,
            FILE,
            "site.hero",
            hero,
            &[
                "image",
                "image_alt",
                "headline",
                "line_break_after",
                "typed",
                "bio",
                "link",
            ],
        );
        blocks.push(Block::Hero {
            style: HeroStyle::Plain,
            pill: None,
            mark: s(hero, "image"),
            mark_alt: s(hero, "image_alt"),
            mark_fit: MarkFit::Crop,
            lede_wide: false,
            wordmark: None,
            headline: s(hero, "headline").unwrap_or_default(),
            wordmark_accent: None,
            lines: Vec::new(),
            shuffle: Shuffle::None,
            intro: Vec::new(),
            status: None,
            contact: None,
            walks: None,
            typed: strings(hero, "typed"),
            lede: s(hero, "bio"),
            actions: tables(hero, "link")
                .into_iter()
                .filter_map(|l| {
                    Some(Action {
                        label: s(l, "title")?,
                        href: s(l, "href")?,
                        style: None,
                    })
                })
                .collect(),
        });
        let tracks = repo.file("content/timeline.toml").is_some();
        blocks.push(Block::Timeline {
            label: None,
            title: None,
            source: tracks.then(|| "content/timeline.toml".into()),
            collection: Some("posts".into()),
            style: Default::default(),
            years_label: None,
            posts_label: None,
        });
    }
    rewrite_entries(repo, "content/posts/", ctx)?;
    rewrite_entries(repo, "content/pages/", ctx)?;
    ctx.put_toml(FILE, &config)?;
    ctx.put_toml(
        "content/index.toml",
        &PageFile {
            title: None,
            description: None,
            blocks,
        },
    )
}

fn landing(repo: &Repo, file: &Table, ctx: &mut Ctx) -> Result<(), Problems> {
    let settings = table(file, "site").ok_or_else(|| refuse(FILE, "site.toml has no [site]"))?;
    let mut config = site_config(
        s(settings, "title").unwrap_or_default(),
        s(settings, "description").unwrap_or_default(),
    );
    config.nav = links(file, "nav");
    if let Some(url) = s(settings, "console_url") {
        config.nav.push(Link {
            label: s(settings, "console_label").unwrap_or_else(|| "Console".into()),
            href: url,
        });
    }
    let footer_links = links(file, "links");
    if !footer_links.is_empty() {
        config.footer = Some(Footer {
            text: None,
            alternate: None,
            links: footer_links,
            style: Default::default(),
            credit: None,
            powered_by: None,
            powered_text: None,
            layout: Default::default(),
        });
    }
    let mut pages = collection("content/pages", "/:slug/", false, "Pages");
    pages.dated = Some(false);
    config.collections.insert("pages".into(), pages);
    rewrite_entries(repo, "content/pages/", ctx)?;

    let index_file = "content/index.toml";
    let index = read_table(repo, index_file)?.unwrap_or_default();
    leftovers(
        ctx,
        index_file,
        "",
        &index,
        &["hero", "example", "sections"],
    );
    let mut blocks = Vec::new();
    if let Some(h) = table(&index, "hero") {
        leftovers(
            ctx,
            index_file,
            "hero",
            h,
            &["pill", "title", "lede", "actions", "fine"],
        );
        let lede = [s(h, "lede"), s(h, "fine")]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join("\n\n");
        blocks.push(Block::Hero {
            style: HeroStyle::Plain,
            pill: table(h, "pill").and_then(|p| s(p, "text")),
            mark: None,
            mark_alt: None,
            mark_fit: MarkFit::Crop,
            lede_wide: false,
            wordmark: None,
            headline: s(h, "title").unwrap_or_default(),
            wordmark_accent: None,
            lines: Vec::new(),
            shuffle: Shuffle::None,
            intro: Vec::new(),
            status: None,
            contact: None,
            walks: None,
            typed: Vec::new(),
            lede: (!lede.is_empty()).then_some(lede),
            actions: actions(h, "actions"),
        });
    }
    if index.contains_key("example") {
        ctx.drop(
            index_file,
            "`example` (the sample panel) has no block in site@1 and is left out",
        );
    }
    for sec in tables(&index, "sections") {
        let first = blocks.len();
        let label = s(sec, "label");
        let title = s(sec, "title");
        let steps = tables(sec, "steps");
        if !steps.is_empty() {
            blocks.push(Block::Steps {
                label: label.clone(),
                title: title.clone(),
                steps: steps
                    .into_iter()
                    .map(|st| Step::Full {
                        title: s(st, "title").unwrap_or_default(),
                        body: s(st, "text").unwrap_or_default(),
                        number: None,
                        wide: false,
                        visual: None,
                    })
                    .collect(),
                style: Default::default(),
            });
        }
        let rows = tables(sec, "rows");
        if !rows.is_empty() {
            blocks.push(Block::Tiles {
                label: label.clone(),
                title: title.clone(),
                tiles: rows
                    .into_iter()
                    .map(|r| {
                        let status = table(r, "status").and_then(|p| s(p, "text"));
                        let text = s(r, "text").unwrap_or_default();
                        Tile {
                            title: s(r, "name").unwrap_or_default(),
                            body: match status {
                                Some(st) => format!("{text} ({st})"),
                                None => text,
                            },
                            href: None,
                            visual: None,
                        }
                    })
                    .collect(),
            });
        }
        if let Some(text) = s(sec, "text") {
            blocks.push(Block::Prose {
                label: None,
                title: title.clone(),
                markdown: text,
                source: None,
            });
        }
        let acts = actions(sec, "links");
        if !acts.is_empty() {
            blocks.push(Block::Links {
                label: None,
                title: None,
                links: acts,
            });
        }
        // The section's label and title head its first block only.
        for b in blocks.iter_mut().skip(first + 1) {
            match b {
                Block::Steps { label, title, .. } | Block::Tiles { label, title, .. } => {
                    *label = None;
                    *title = None;
                }
                Block::Prose { title, .. } => *title = None,
                _ => {}
            }
        }
    }
    ctx.put_toml(FILE, &config)?;
    ctx.put_toml(
        index_file,
        &PageFile {
            title: None,
            description: None,
            blocks,
        },
    )
}

fn actions(t: &Table, key: &str) -> Vec<Action> {
    tables(t, key)
        .into_iter()
        .filter_map(|a| {
            Some(Action {
                label: s(a, "title")?,
                href: s(a, "link")?,
                style: s(a, "style").filter(|st| st == "primary" || st == "ghost"),
            })
        })
        .collect()
}

/// `branding@1`'s and `fly@1`'s colours (their shared stylesheet's tokens), light and dark, by
/// site@1's token names; the accent is the theme's own, dark mode's in `dark`.
const OLD_ACCENT: &str = "#B03A6A";
const OLD_LIGHT: [(&str, &str); 23] = [
    ("bg", "#FFFFFF"),
    ("sunk", "#F6F5F7"),
    ("card", "#FFFFFF"),
    ("raised", "#FAF9FB"),
    ("hover", "#F3F1F5"),
    ("line", "#E4E2E8"),
    ("line_strong", "#CFCCD6"),
    ("fg", "#1D1B21"),
    ("fg_2", "#47434F"),
    ("muted", "#6E6A76"),
    ("accent_ink", "#FFFFFF"),
    ("accent_soft", "#FBEAF1"),
    ("accent_line", "#E9B7CC"),
    ("orange", "#A9521D"),
    ("green", "#2F7A4F"),
    ("ok", "#2F7A4F"),
    ("doubt_1", "#A57E62"),
    ("doubt_2", "#918274"),
    ("doubt_3", "#B39176"),
    ("dot", "#D5D1DB"),
    ("ex1", "#A9521D"),
    ("ex2", "#8A6A00"),
    ("ex3", "#2F63A8"),
];
const OLD_DARK: [(&str, &str); 24] = [
    ("bg", "#141418"),
    ("sunk", "#101013"),
    ("card", "#18181D"),
    ("raised", "#1D1D23"),
    ("hover", "#212128"),
    ("line", "#2A2A31"),
    ("line_strong", "#3B3B44"),
    ("fg", "#ECEAE6"),
    ("fg_2", "#C3C0C8"),
    ("muted", "#98949F"),
    ("accent", "#E07FA8"),
    ("accent_ink", "#1A0F14"),
    ("accent_soft", "#2B1821"),
    ("accent_line", "#6A3550"),
    ("orange", "#E28B4E"),
    ("green", "#6CCB93"),
    ("ok", "#6CCB93"),
    ("doubt_1", "#8F7562"),
    ("doubt_2", "#7C7068"),
    ("doubt_3", "#9F8670"),
    ("dot", "#34333D"),
    ("ex1", "#E28B4E"),
    ("ex2", "#D6B24A"),
    ("ex3", "#7FA8E6"),
];

/// The files `branding@1` and `fly@1` served from their own crate: the icons and the mark.
const OLD_FAVICON: &str = "/favicon-32.png";
const OLD_TOUCH: &str = "/apple-touch-icon.png";
const OLD_MARK: &str = "/mark/head.webp";

/// The old pages' whole look: their tokens, fonts, a 1072px page of 13px text, small corners,
/// compact sections.
fn old_theme() -> Theme {
    let map = |pairs: &[(&str, &str)]| {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect()
    };
    Theme {
        accent: OLD_ACCENT.into(),
        font_family: Some(
            "Inter, system-ui, -apple-system, \"Segoe UI\", Roboto, sans-serif".into(),
        ),
        mono_family: Some(
            "\"JetBrains Mono\", ui-monospace, SFMono-Regular, Menlo, Consolas, monospace".into(),
        ),
        light: map(&OLD_LIGHT),
        dark: map(&OLD_DARK),
        width: Some("1072px".into()),
        text_size: Some("13px".into()),
        line_height: Some("1.5".into()),
        radius: Some("6px".into()),
        radius_small: Some("3px".into()),
        density: Density::Compact,
        ..Theme::default()
    }
}

/// A picture as the old page wrote it (`{ kind = "search", … }`), as site@1's [`Visual`].
fn visual(t: &Table) -> Option<Visual> {
    let kind = s(t, "kind")?;
    let fields = t
        .iter()
        .filter(|(k, _)| *k != "kind")
        .filter_map(|(k, v)| Some((k.clone(), serde_json::to_value(v).ok()?)))
        .collect();
    Some(Visual { kind, fields })
}

fn contact(t: &Table) -> Option<Contact> {
    Some(Contact {
        label: s(t, "label")?,
        email: s(t, "email")?,
        subject: s(t, "subject"),
    })
}

fn branding(repo: &Repo, file: &Table, kind: Kind, ctx: &mut Ctx) -> Result<(), Problems> {
    let settings = table(file, "site").ok_or_else(|| refuse(FILE, "site.toml has no [site]"))?;
    let mut config = site_config(
        s(settings, "title").unwrap_or_default(),
        s(settings, "description").unwrap_or_default(),
    );
    // The old pages' look: no header bar, no script, the icons they served.
    config.theme = old_theme();
    config.header = false;
    config.scripts = false;
    config.icons = Some(Icons {
        favicon: Some(OLD_FAVICON.into()),
        touch: Some(OLD_TOUCH.into()),
    });
    let missing: Vec<&str> = [OLD_FAVICON, OLD_TOUCH, OLD_MARK]
        .into_iter()
        .filter(|p| !repo.statics.contains(p.trim_start_matches('/')))
        .collect();
    if !missing.is_empty() {
        let files = missing
            .iter()
            .map(|p| format!("static{p}"))
            .collect::<Vec<_>>()
            .join(", ");
        ctx.notes.push(
            Problem::note(
                codes::STATIC,
                format!(
                    "the old template served {} itself: put the files at {files} (the site does not build without its icons)",
                    missing.join(", ")
                ),
            )
            .at_file(FILE, 0, 0),
        );
    }
    if let Some(f) = table(file, "footer") {
        config.footer = Some(Footer {
            text: s(f, "text"),
            alternate: s(f, "alternate"),
            links: table(f, "link")
                .and_then(|l| {
                    Some(Link {
                        label: s(l, "title")?,
                        href: s(l, "url")?,
                    })
                })
                .into_iter()
                .collect(),
            // The line swaps to its second wording when pressed, as the old page's did.
            style: pigeon_web::FooterStyle::Swap,
            credit: None,
            powered_by: None,
            powered_text: None,
            layout: Default::default(),
        });
    }
    let index_file = "content/index.toml";
    let index = read_table(repo, index_file)?
        .ok_or_else(|| refuse(index_file, format!("{index_file} is missing")))?;
    let mut blocks = Vec::new();
    let h = table(&index, "hero").ok_or_else(|| refuse(index_file, "there is no [hero]"))?;
    // The words were shuffled per build, the last word (if any) kept last; fly@1 drew three
    // wandering walks in the accent, branding@1 calm and wandering walks in turn.
    let mut typed = strings(h, "words");
    let last = s(h, "last_word");
    let shuffle = if last.is_some() {
        Shuffle::KeepLast
    } else {
        Shuffle::All
    };
    typed.extend(last);
    let fly = kind == Kind::Wandering;
    blocks.push(Block::Hero {
        style: HeroStyle::Walks,
        pill: None,
        mark: Some(OLD_MARK.into()),
        mark_alt: None,
        mark_fit: MarkFit::Crop,
        lede_wide: false,
        wordmark: s(h, "wordmark"),
        wordmark_accent: s(h, "wordmark_accent"),
        headline: String::new(),
        lines: strings(h, "lines"),
        shuffle: if typed.len() > 1 {
            shuffle
        } else {
            Shuffle::None
        },
        typed,
        lede: None,
        intro: strings(h, "intro"),
        status: s(h, "status"),
        contact: table(h, "contact").and_then(contact),
        actions: Vec::new(),
        walks: Some(Walks {
            kind,
            count: Some(3),
            colour: fly.then(|| "accent".into()),
            start_ms: None,
            gap_ms: None,
        }),
    });
    if let Some(f) = table(&index, "familiar") {
        blocks.push(Block::Quotes {
            label: s(f, "label"),
            title: s(f, "title"),
            quotes: strings(f, "quotes"),
            note_lead: s(f, "note_lead"),
            note: s(f, "note"),
        });
    }
    if let Some(o) = table(&index, "outcomes") {
        let list = Block::Steps {
            label: None,
            title: None,
            style: StepsStyle::List,
            steps: tables(o, "items")
                .into_iter()
                .map(|i| Step::Full {
                    title: s(i, "title").unwrap_or_default(),
                    body: s(i, "text").unwrap_or_default(),
                    number: None,
                    wide: false,
                    visual: None,
                })
                .collect(),
        };
        // The outcomes beside their example timeline, the wider column; alone without one.
        blocks.push(match table(o, "timeline") {
            Some(t) => Block::Columns {
                label: s(o, "label"),
                title: s(o, "title"),
                layout: Layout::WideRight,
                blocks: vec![
                    list,
                    Block::Events {
                        label: None,
                        title: None,
                        caption: s(t, "title"),
                        tag: s(t, "tag"),
                        events: tables(t, "events")
                            .into_iter()
                            .map(|e| Event {
                                date: s(e, "date").unwrap_or_default(),
                                text: s(e, "text").unwrap_or_default(),
                                source: s(e, "source"),
                                flag: s(e, "flag"),
                            })
                            .collect(),
                    },
                ],
            },
            None => match list {
                Block::Steps { steps, style, .. } => Block::Steps {
                    label: s(o, "label"),
                    title: s(o, "title"),
                    steps,
                    style,
                },
                other => other,
            },
        });
    }
    if let Some(b) = table(&index, "before") {
        blocks.push(Block::Checklist {
            label: None,
            title: s(b, "title"),
            items: tables(b, "items")
                .into_iter()
                .map(|p| Point {
                    lead: s(p, "lead").unwrap_or_default(),
                    text: s(p, "text"),
                    link: table(p, "link").and_then(|l| {
                        Some(sections::Link {
                            title: s(l, "title")?,
                            url: s(l, "url")?,
                        })
                    }),
                })
                .collect(),
        });
    }
    if let Some(st) = table(&index, "steps") {
        blocks.push(Block::Steps {
            label: s(st, "label"),
            title: s(st, "title"),
            steps: tables(st, "items")
                .into_iter()
                .map(|i| Step::Full {
                    title: s(i, "title").unwrap_or_default(),
                    body: s(i, "text").unwrap_or_default(),
                    number: s(i, "number"),
                    wide: i.get("wide").and_then(Value::as_bool).unwrap_or(false),
                    visual: table(i, "visual").and_then(visual),
                })
                .collect(),
            style: StepsStyle::Connected,
        });
    }
    if let Some(f) = table(&index, "features") {
        blocks.push(Block::Tiles {
            label: s(f, "label"),
            title: s(f, "title"),
            tiles: tables(f, "tiles")
                .into_iter()
                .map(|t| Tile {
                    title: s(t, "title").unwrap_or_default(),
                    body: s(t, "text").unwrap_or_default(),
                    href: None,
                    visual: table(t, "visual").and_then(visual).map(|mut v| {
                        // The old vault drew the mark beside its title.
                        if v.kind == "vault" && !v.fields.contains_key("mark") {
                            v.fields.insert("mark".into(), OLD_MARK.into());
                        }
                        v
                    }),
                })
                .collect(),
        });
    }
    let story = table(&index, "story").map(|st| Block::Story {
        label: None,
        title: s(st, "title"),
        paragraphs: strings(st, "paragraphs"),
        photo: table(st, "photo").and_then(|p| {
            Some(Photo {
                src: s(p, "src")?,
                alt: s(p, "alt").unwrap_or_default(),
                paragraph: p
                    .get("paragraph")
                    .and_then(Value::as_integer)
                    .and_then(|i| usize::try_from(i).ok())
                    .unwrap_or(1),
            })
        }),
        signature: s(st, "signature"),
    });
    let closing = table(&index, "closing").map(|c| Block::Closing {
        label: None,
        title: s(c, "title"),
        text: s(c, "text"),
        contact: table(c, "contact").and_then(contact),
        note: s(c, "note"),
    });
    // The page ends with the story beside the closing invitation, or whichever there is.
    match (story, closing) {
        (Some(st), Some(c)) => blocks.push(Block::Columns {
            label: None,
            title: None,
            layout: Layout::Halves,
            blocks: vec![st, c],
        }),
        (st, c) => blocks.extend(st.into_iter().chain(c)),
    }
    leftovers(
        ctx,
        index_file,
        "",
        &index,
        &[
            "hero", "familiar", "outcomes", "before", "steps", "features", "story", "closing",
        ],
    );
    ctx.put_toml(FILE, &config)?;
    ctx.put_toml(
        index_file,
        &PageFile {
            title: None,
            description: None,
            blocks,
        },
    )
}

fn timeline(repo: &Repo, file: &Table, ctx: &mut Ctx) -> Result<(), Problems> {
    let settings = table(file, "site").ok_or_else(|| refuse(FILE, "site.toml has no [site]"))?;
    let mut config = site_config(
        s(settings, "title").unwrap_or_default(),
        s(settings, "description").unwrap_or_default(),
    );
    let footer_links = links(file, "links");
    if !footer_links.is_empty() {
        config.footer = Some(Footer {
            text: None,
            alternate: None,
            links: footer_links,
            style: Default::default(),
            credit: None,
            powered_by: None,
            powered_text: None,
            layout: Default::default(),
        });
    }
    if repo.file("content/timeline.toml").is_none() {
        return Err(refuse(
            "content/timeline.toml",
            "content/timeline.toml is missing",
        ));
    }
    let blocks = vec![
        Block::Hero {
            style: HeroStyle::Plain,
            pill: None,
            mark: None,
            mark_alt: None,
            mark_fit: MarkFit::Crop,
            lede_wide: false,
            wordmark: None,
            headline: config.title.clone(),
            wordmark_accent: None,
            lines: Vec::new(),
            shuffle: Shuffle::None,
            intro: Vec::new(),
            status: None,
            contact: None,
            walks: None,
            typed: Vec::new(),
            lede: s(settings, "intro"),
            actions: Vec::new(),
        },
        Block::Timeline {
            label: None,
            title: None,
            source: Some("content/timeline.toml".into()),
            collection: None,
            style: Default::default(),
            years_label: None,
            posts_label: None,
        },
    ];
    ctx.put_toml(FILE, &config)?;
    ctx.put_toml(
        "content/index.toml",
        &PageFile {
            title: None,
            description: None,
            blocks,
        },
    )
}
