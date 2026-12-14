//! The `public` variant's build: a repository in, an [`Output`] out.
//!
//! - Pages from blocks: `content/index.toml` is `/`, `content/<name>.toml` is `/<name>/` and
//!   `content/<dir>/index.toml` is `/<dir>/`. A file a block reads as its `source` is not a page.
//! - Collections from `.pigeon/site.toml`: `content/<dir>/<slug>.md` or
//!   `<dir>/YYYY-MM-DD-<slug>.md`, at the collection's permalink. A collection with a literal
//!   prefix (`/blog/posts/`) gets a list there unless a page takes it.
//! - Atom and RSS feeds per collection with `feed = true`, the sitemap, `robots.txt`, the 404
//!   page, `search.json`, and a redirect page for each alias.
//!
//! An entry with `unlisted = true` is built at its path, public unless its path is private,
//! `noindex` but with its canonical link. Nothing lists it: not its collection's list, posts
//! blocks, tag pages, a timeline's posts, the feeds, the sitemap or the search index
//! ([`Entry::listed`]). A tag only unlisted entries use has no page.
//!
//! An entry is private by its `access`, by a private tag (`tag_access`) or by its path; private
//! paths come from the space's routes ([`pigeon_web_routes::private_paths`]). The site is drawn
//! twice ([`View`]): the public view's files are [`Output::files`], and never name a private
//! entry, tag or timeline value; the private view's files that differ from them go to
//! [`Output::private`] (the pages only it has, `noindex` without a canonical link, and the
//! owner's overlay of each list), and a static file only private files name to
//! [`Output::private_statics`].

use std::collections::{BTreeMap, BTreeSet};

use pigeon_kit::{Problem, Problems};
use pigeon_web::html::{LinkStyle, esc, external};
use pigeon_web::model::{dir_path, file_of, newest_first};
use pigeon_web::shell::{BASE_CSS, Head, document, theme_colours, theme_css};
use pigeon_web::{
    Access, ArticleAlign, Backdrop, Collection, Entry, File, Output, OutsideOrigins, Permalink,
    PublicView, Repo, SiteConfig, SiteName, TagPermalink, Variant, front,
};
use pigeon_web_blocks::content::{
    Context, DateFormat, Meta, MetaValue, PostsFilter, PostsGroup, TagPages, article, article_with,
    meta_css, meta_title, posts_headed, tag_name,
};
use pigeon_web_blocks::timeline::{self, Timeline};
use pigeon_web_blocks::{Block, assets, chrome};
use pigeon_web_routes::SitePrivate;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::codes;
use crate::console::{self, ConsoleOptions};
use crate::feeds;
use crate::fences::{SiteFences, Used};

/// The site's stylesheet: the base, the theme's tokens and every block's styles.
pub const CSS_PATH: &str = "/assets/site.css";

/// What a build needs besides the repository: where the site is served, from the space's
/// routes (`web.routes`' `site_paths` answers exactly this).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Options {
    /// The canonical base URL without a trailing slash: `https://example.test`, or
    /// `https://example.test/blog` for a site mounted at `/blog/`. None: feeds, the sitemap and
    /// canonical links use site paths, with a note.
    #[serde(default)]
    pub canonical: Option<String>,
    /// The site's private paths, relative to its root.
    #[serde(default)]
    pub private: Vec<SitePrivate>,
    /// The `console` variant's catalogue ([`crate::console`]); the public variant ignores it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub console: Option<ConsoleOptions>,
    /// The commit being built, short. With each page's file it seeds what a page draws at
    /// random ([`seed`]): the same content at the same commit renders the same bytes.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub commit: String,
}

/// A page's seed: the first eight bytes of sha256 over its file, a zero byte and the commit.
pub fn seed(page: &str, commit: &str) -> u64 {
    let mut h = Sha256::new();
    h.update(page.as_bytes());
    h.update([0]);
    h.update(commit.as_bytes());
    let d = h.finalize();
    u64::from_be_bytes([d[0], d[1], d[2], d[3], d[4], d[5], d[6], d[7]])
}

/// A page file: `content/*.toml`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PageFile {
    /// The page's title; the site's title for the home page when unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// The blocks, top to bottom.
    #[serde(default, rename = "block")]
    pub blocks: Vec<Block>,
}

/// A built site, with what the build noted.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Built {
    pub output: Output,
    /// Warnings and notes: private links, things left out.
    pub notes: Problems,
    /// What the public pages load from outside the site, by CSP directive: with
    /// `[analytics] cloudflare`, its beacon's script origin and the origin it reports to,
    /// which the host's `csp` must allow. Empty, and not serialised, without analytics.
    #[serde(skip_serializing_if = "OutsideOrigins::is_empty")]
    pub origins: OutsideOrigins,
}

/// One page to write.
struct Page {
    path: String,
    title: String,
    description: String,
    body: String,
    /// The page's own rules ([`pigeon_web_blocks::css`]), written beside it.
    css: String,
    scripts: BTreeSet<&'static str>,
    image: Option<String>,
    private: bool,
    noindex: bool,
    /// An unlisted entry's page: `noindex`, but with its canonical link, and in no sitemap or
    /// search index.
    unlisted: bool,
    /// Whether it is drawn on the theme's backdrop (`[theme] backdrop`).
    backdrop: bool,
    /// What wrote it, for clash problems.
    from: String,
}

/// The class of what holds a page drawn on the backdrop, and the wrapper that holds its
/// `backdrop_end` block and every block after it (the backdrop stops at its top).
const BACKDROP: &str = "backdrop backdrop-dots";
const BACKDROP_END: &str = "<div class=\"backdrop-end\">\n";
const BACKDROP_END_CLOSE: &str = "</div>\n";

/// How the site draws its links: `[theme] external_arrow` and `[[mark_links]]`.
fn link_style(config: &SiteConfig) -> LinkStyle<'_> {
    LinkStyle {
        external_arrow: config.theme.external_arrow,
        marks: &config.mark_links,
    }
}

/// An entry's article, in the middle of the column with `[theme] article = "centred"`.
fn centred(article: String, config: &SiteConfig) -> String {
    if config.theme.article == ArticleAlign::Centred {
        article.replacen(
            "<article class=\"block article\"",
            "<article class=\"block article centred\"",
            1,
        )
    } else {
        article
    }
}

/// Whether every page is drawn on the backdrop whole (a backdrop with no `backdrop_end`).
fn backdrop_everywhere(config: &SiteConfig) -> bool {
    config.theme.backdrop != Backdrop::None && config.theme.backdrop_end.is_none()
}

struct Site<'a> {
    config: &'a SiteConfig,
    base: String,
    mount: String,
    private: &'a [SitePrivate],
}

impl Site<'_> {
    fn is_private(&self, path: &str) -> bool {
        let path = if path.starts_with('/') {
            path.to_owned()
        } else {
            format!("/{path}")
        };
        self.private.iter().any(|p| path.starts_with(&p.path))
    }

    /// An absolute URL for a site path.
    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base)
    }
}

/// The literal path a collection's feeds and list live at: its permalink's prefix, else
/// `/<key>/`.
pub fn collection_base(key: &str, c: &Collection) -> String {
    Permalink::parse(&c.permalink)
        .ok()
        .and_then(|p| p.prefix())
        .unwrap_or_else(|| format!("/{key}/"))
}

/// A summary of a body's text: about 160 characters, cut at a word.
pub fn summary(text: &str) -> String {
    const MAX: usize = 160;
    if text.chars().count() <= MAX {
        return text.to_owned();
    }
    let mut out = String::new();
    for w in text.split_whitespace() {
        if out.chars().count() + w.chars().count() + 1 > MAX {
            break;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(w);
    }
    out.push('…');
    out
}

/// The path part of a canonical base: `/blog/` for `https://example.test/blog`, else `/`.
fn mount_of(base: &str) -> String {
    let rest = base
        .strip_prefix("https://")
        .or_else(|| base.strip_prefix("http://"))
        .unwrap_or("");
    match rest.find('/') {
        Some(i) => dir_path(&rest[i..]),
        None => "/".into(),
    }
}

/// Root paths in a page, for a site mounted below `/`: `href="/x"` becomes `href="/blog/x"`.
fn mounted(html: &str, mount: &str) -> String {
    if mount == "/" {
        return html.to_owned();
    }
    let mut out = html.to_owned();
    for attr in ["href", "src"] {
        let from = format!(" {attr}=\"/");
        let mut o = String::with_capacity(out.len());
        let mut rest = out.as_str();
        while let Some(i) = rest.find(&from) {
            let after = &rest[i + from.len()..];
            o.push_str(&rest[..i]);
            if after.starts_with('/') {
                o.push_str(&from);
            } else {
                o.push_str(&format!(" {attr}=\"{mount}"));
            }
            rest = after;
        }
        o.push_str(rest);
        out = o;
    }
    out
}

/// Reads one collection's entries.
fn read_collection(
    repo: &Repo,
    key: &str,
    c: &Collection,
    site: &Site,
    used: &Uses,
    out: &mut Problems,
) -> Vec<Entry> {
    let folder = format!("{}/", c.path.trim_end_matches('/'));
    let Ok(permalink) = Permalink::parse(&c.permalink) else {
        return Vec::new();
    };
    let mut entries = Vec::new();
    for (file, text) in repo.files.range(folder.clone()..) {
        let Some(name) = file.strip_prefix(&folder) else {
            break;
        };
        let Some(stem) = name.strip_suffix(".md") else {
            continue;
        };
        if stem.contains('/') {
            continue;
        }
        let problem = |message: String| Problem::error(codes::ENTRY, message).at_file(file, 0, 0);
        let parsed = match front::parse(file, text) {
            Ok(p) => p,
            Err(p) => {
                out.extend(p);
                continue;
            }
        };
        if parsed.front.draft {
            continue;
        }
        let (date, updated) = match (
            front::date(file, "date", &parsed.front.date),
            front::date(file, "updated", &parsed.front.updated),
        ) {
            (Ok(d), Ok(u)) => (d, u),
            (d, u) => {
                out.extend(d.err().into_iter().flatten());
                out.extend(u.err().into_iter().flatten());
                continue;
            }
        };
        // `YYYY-MM-DD-slug`: the prefix must be the date.
        let dated_name = stem.len() > 11
            && stem.as_bytes()[10] == b'-'
            && pigeon_web::Date::parse(&stem[..10]).is_some();
        let slug = if dated_name { &stem[11..] } else { stem };
        if dated_name {
            match &date {
                Some(d) if d.ymd() == stem[..10] => {}
                Some(d) => {
                    out.push(problem(format!(
                        "{file} is named for {} but its date is {}",
                        &stem[..10],
                        d.ymd()
                    )));
                    continue;
                }
                None => {
                    out.push(problem(format!(
                        "{file} is named for {} but has no date",
                        &stem[..10]
                    )));
                    continue;
                }
            }
        }
        if !pigeon_web::config::is_slug(slug) {
            out.push(problem(format!(
                "{file}: `{slug}` is not a slug: use lowercase letters, digits and single dashes"
            )));
            continue;
        }
        if date.is_none() && c.needs_date() {
            out.push(problem(format!(
                "{file} has no date, and collection `{key}` needs one"
            )));
            continue;
        }
        let Some(path) = permalink.expand(slug, date.as_ref()) else {
            out.push(problem(format!(
                "{file} has no date, and the permalink `{}` needs one",
                c.permalink
            )));
            continue;
        };
        for (line, link) in pigeon_web::markdown::unsafe_links(&parsed.body) {
            out.push(
                Problem::error(
                    pigeon_web::codes::LINK,
                    format!(
                        "{file} links to `{link}`: use a site path, a #fragment, or an http(s) or mailto URL"
                    ),
                )
                .at_file(file, parsed.body_line + line - 1, 0),
            );
        }
        let mut aliases = Vec::new();
        for a in &parsed.front.aliases {
            let a = dir_path(a);
            if a == "/" || a.contains("..") {
                out.push(problem(format!("{file}: alias `{a}` must be a site path")));
                continue;
            }
            aliases.push(a);
        }
        let f = parsed.front;
        // Private by its own `access`, by a private tag, or by its path ([[access]]). Saying
        // `access = "public"` with a private tag is refused: one of them is a mistake.
        let private_tag = f
            .tags
            .iter()
            .find(|t| c.tag_access.get(*t).is_some_and(|a| a.is_private()));
        if let (Some(Access::Public), Some(t)) = (f.access, private_tag) {
            out.push(
                Problem::error(
                    codes::ACCESS,
                    format!(
                        "{file} says access = \"public\", but its tag `{t}` is private (collection `{key}`'s tag_access): remove one"
                    ),
                )
                .at_file(file, 0, 0)
                .with("tag", t.as_str()),
            );
            continue;
        }
        let private = site.is_private(&path)
            || f.access.is_some_and(Access::is_private)
            || private_tag.is_some();
        let used = used.of(private);
        entries.push(Entry {
            collection: key.to_owned(),
            file: file.clone(),
            slug: slug.to_owned(),
            private,
            // The feed's form: a chart as its table, a gallery as its photos. The page draws the
            // body again with the site's links and the fences' page forms.
            html: pigeon_web::markdown::render_feed_with_fences(
                &parsed.body,
                &path,
                &SiteFences::new(repo, used),
            )
            .html,
            summary: f.description.clone().unwrap_or_else(|| {
                summary(&pigeon_web::markdown::plain_with_fences(
                    &parsed.body,
                    &SiteFences::new(repo, used),
                ))
            }),
            path,
            title: f.title,
            description: f.description,
            date,
            updated,
            tags: f.tags,
            aliases,
            image: f.image,
            unlisted: f.unlisted,
        });
    }
    newest_first(&mut entries);
    entries
}

/// Parses `.pigeon/site.toml` for this build: `site@1`, the `public` variant.
pub fn config(repo: &Repo) -> Result<SiteConfig, Problems> {
    let Some(text) = repo.file(pigeon_web::config::FILE) else {
        return Err(Problems::one(
            Problem::error(
                pigeon_web::codes::PARSE,
                format!("{} is missing", pigeon_web::config::FILE),
            )
            .at_file(pigeon_web::config::FILE, 0, 0),
        ));
    };
    // The console variant is built by `web.console` (phase 4); this build refuses it.
    let config =
        pigeon_web::config::parse_site(text, ("site", &[1]), &[Variant::Public, Variant::Console])?;
    if let Some(end) = &config.theme.backdrop_end {
        if !Block::TYPES.contains(&end.as_str()) {
            let line = text
                .find("backdrop_end")
                .map_or(0, |at| pigeon_web::markdown::line_of(text, at));
            return Err(Problems::one(
                Problem::error(
                    pigeon_web::codes::PARSE,
                    format!(
                        "theme.backdrop_end `{end}` is not a block type: use one of {}",
                        Block::TYPES.join(", ")
                    ),
                )
                .at_file(pigeon_web::config::FILE, line, 0),
            ));
        }
    }
    Ok(config)
}

/// Where a page file is served: `content/index.toml` at `/`, `content/a.toml` at `/a/`,
/// `content/a/index.toml` at `/a/`.
pub fn page_path(file: &str) -> Option<String> {
    let rel = file.strip_prefix("content/")?.strip_suffix(".toml")?;
    let rel = rel.strip_suffix("index").unwrap_or(rel);
    Some(dir_path(rel))
}

/// Builds the site.
pub fn build(repo: &Repo, options: &Options) -> Result<Built, Problems> {
    let config = config(repo)?;
    if config.variant == Variant::Console {
        let (output, notes) = console::build(repo, &config, options.console.as_ref())?;
        return Ok(Built {
            output,
            notes,
            origins: OutsideOrigins::default(),
        });
    }
    let mut out = Problems::new();
    let base = options
        .canonical
        .clone()
        .unwrap_or_default()
        .trim_end_matches('/')
        .to_owned();
    let site = Site {
        config: &config,
        mount: mount_of(&base),
        base,
        private: &options.private,
    };

    // Collections: every entry built, then those lists may name (`all`, for private pages), and
    // of those the public ones.
    let used = Uses::default();
    let mut built: BTreeMap<String, Vec<Entry>> = BTreeMap::new();
    for (key, c) in &config.collections {
        built.insert(
            key.clone(),
            read_collection(repo, key, c, &site, &used, &mut out),
        );
    }
    let listed = |keep: fn(&Entry) -> bool| -> BTreeMap<String, Vec<Entry>> {
        built
            .iter()
            .map(|(k, es)| (k.clone(), es.iter().filter(|e| keep(e)).cloned().collect()))
            .collect()
    };
    let all = listed(Entry::listed);
    let public = listed(|e| e.listed() && !e.private);
    let collection_folders: Vec<String> = config
        .collections
        .values()
        .map(|c| format!("{}/", c.path.trim_end_matches('/')))
        .collect();

    // Page files, and the sources they read.
    let mut page_files: Vec<(String, String, PageFile)> = Vec::new();
    let mut failed: Vec<(String, Problems)> = Vec::new();
    for (file, text) in repo.files.range("content/".to_owned()..) {
        if !file.starts_with("content/") {
            break;
        }
        if !file.ends_with(".toml") || collection_folders.iter().any(|f| file.starts_with(f)) {
            continue;
        }
        let Some(path) = page_path(file) else {
            continue;
        };
        match pigeon_web::config::parse_toml::<PageFile>(file, text) {
            Ok(p) => page_files.push((file.clone(), path, p)),
            Err(p) => failed.push((file.clone(), p)),
        }
    }
    let sources: BTreeSet<String> = page_files
        .iter()
        .flat_map(|(_, _, p)| {
            p.blocks
                .iter()
                .flat_map(Block::parts)
                .filter_map(|b| b.source().map(str::to_owned))
        })
        .collect();
    page_files.retain(|(file, _, _)| !sources.contains(file));
    for (file, p) in failed {
        if !sources.contains(&file) {
            out.extend(p);
        }
    }
    let mut timelines: BTreeMap<String, Timeline> = BTreeMap::new();
    for (file, _, page) in &page_files {
        for b in &page.blocks {
            out.extend(
                pigeon_web_blocks::check(b)
                    .into_iter()
                    .map(|p| p.at_file(file, 0, 0)),
            );
        }
        for b in page.blocks.iter().flat_map(Block::parts) {
            let Some(src) = b.source() else { continue };
            match (b, repo.file(src)) {
                (_, None) => out.push(
                    Problem::error(
                        codes::SOURCE,
                        format!(
                            "{file}: a {} block reads `{src}`, which is not in the repository",
                            b.type_name()
                        ),
                    )
                    .at_file(file, 0, 0),
                ),
                (Block::Timeline { .. }, Some(text)) if !timelines.contains_key(src) => {
                    match timeline::parse(src, text) {
                        Ok(t) => {
                            // A flag is an image the site serves: it must be under static/.
                            for (code, path) in &t.flags {
                                if !repo.statics.contains(path.trim_start_matches('/')) {
                                    out.push(
                                        Problem::error(
                                            codes::SOURCE,
                                            format!(
                                                "{src}: [flags] `{code}` is {path}, which is not a file under static/"
                                            ),
                                        )
                                        .at_file(src, 0, 0),
                                    );
                                }
                            }
                            timelines.insert(src.to_owned(), t);
                        }
                        Err(p) => out.extend(p),
                    }
                }
                _ => {}
            }
        }
        if let Some(c) = page.blocks.iter().find_map(|b| b.collection()) {
            if !all.contains_key(c) {
                out.push(
                    Problem::error(
                        codes::PAGE,
                        format!("{file}: there is no collection `{c}` in site.toml"),
                    )
                    .at_file(file, 0, 0),
                );
            }
        }
        for b in page.blocks.iter().flat_map(Block::parts) {
            if let Block::Posts {
                collection,
                filter: Some(PostsFilter::Tags),
                ..
            } = b
            {
                let Some(c) = config.collections.get(collection) else {
                    continue;
                };
                if !c.tag_pages {
                    out.push(
                        Problem::error(
                            codes::PAGE,
                            format!(
                                "{file}: a posts block has filter = \"tags\", but collection `{collection}` has no tag_pages = true"
                            ),
                        )
                        .at_file(file, 0, 0),
                    );
                }
                let list = collection_base(collection, c);
                let listed = Permalink::parse(&c.permalink)
                    .ok()
                    .and_then(|p| p.prefix())
                    .is_some()
                    || page_files.iter().any(|(_, p, _)| *p == list);
                if !listed {
                    out.push(
                        Problem::error(
                            codes::PAGE,
                            format!(
                                "{file}: a posts block has filter = \"tags\", but collection `{collection}` has no list page at {list}: add a page there"
                            ),
                        )
                        .at_file(file, 0, 0),
                    );
                }
            }
        }
    }
    // Tag pages: each entry's tags must be slugs, the tag's part of its page's path.
    for (key, _) in config.collections.iter().filter(|(_, c)| c.tag_pages) {
        for e in built.get(key).into_iter().flatten() {
            for t in e.tags.iter().filter(|t| !pigeon_web::config::is_slug(t)) {
                out.push(
                    Problem::error(
                        codes::ENTRY,
                        format!(
                            "{}: tag `{t}` is not a slug, and collection `{key}` has tag pages: use lowercase letters, digits and single dashes",
                            e.file
                        ),
                    )
                    .at_file(&e.file, 0, 0),
                );
            }
        }
    }
    let meta_timelines = meta_timelines(&config, &page_files, &timelines, &mut out);
    let meta_pages = meta_indexes(&config, &all, &meta_timelines, repo, &site, &mut out);
    if out.has_errors() {
        return Err(out);
    }
    let (tags_all, tags_public) = tag_indexes(&config, &all, &site);
    let public_timelines: BTreeMap<String, Timeline> = timelines
        .iter()
        .map(|(k, t)| (k.clone(), timeline::public_view(t)))
        .collect();
    let views = Views {
        config: &config,
        repo,
        site: &site,
        commit: &options.commit,
        page_files: &page_files,
        built: &built,
        all: &all,
        public: &public,
        timelines: &timelines,
        public_timelines: &public_timelines,
        meta_timelines: &meta_timelines,
        meta_pages: &meta_pages,
        tags_all: &tags_all,
        tags_public: &tags_public,
        used: &used,
    };
    // Every page twice: as anyone sees it, then as a signed-in reader does (every entry, tag
    // and value). The second view's problems are the first's again, but for what only it draws.
    let public_pages = views.pages(View::Public, &mut out)?;
    let mut again = Problems::new();
    let private_pages = views.pages(View::Private, &mut again);
    merge(&mut out, again);
    let private_pages = private_pages?;
    if out.has_errors() {
        return Err(out);
    }
    used.join();

    // Links from public pages into private paths, private entries' pages included: kept, with
    // a warning.
    let private_targets: BTreeSet<String> = private_pages
        .iter()
        .filter(|p| p.private)
        .map(|p| p.path.clone())
        .collect();
    let is_private_link = |link: &str| {
        site.is_private(link)
            || private_targets.contains(&dir_path(link.split(['#', '?']).next().unwrap_or(link)))
    };
    let mut public_links: Vec<(String, String)> = config
        .nav
        .iter()
        .chain(config.footer.iter().flat_map(|f| f.links.iter()))
        .chain(config.footer.iter().flat_map(|f| f.powered_by.iter()))
        .map(|l| (pigeon_web::config::FILE.to_owned(), l.href.clone()))
        .collect();
    if let Some(credit) = config.footer.as_ref().and_then(|f| f.credit.as_deref()) {
        public_links.extend(
            pigeon_web::markdown::links(credit)
                .into_iter()
                .map(|l| (pigeon_web::config::FILE.to_owned(), l)),
        );
    }
    for (file, path, page) in &page_files {
        if site.is_private(path) {
            continue;
        }
        for b in &page.blocks {
            let b = with_source(b, repo);
            public_links.extend(b.links().into_iter().map(|l| (file.clone(), l.to_owned())));
            for part in b.parts() {
                if let Block::Prose { markdown, .. }
                | Block::Hero {
                    lede: Some(markdown),
                    ..
                } = part
                {
                    public_links.extend(
                        pigeon_web::markdown::links(markdown)
                            .into_iter()
                            .map(|l| (file.clone(), l)),
                    );
                }
            }
        }
    }
    // An unlisted entry is public too: its links count, and links to it are fine.
    for e in built.values().flatten().filter(|e| !e.private) {
        let body = repo
            .file(&e.file)
            .and_then(|t| front::split(&e.file, t).ok())
            .map(|(_, b, _)| b)
            .unwrap_or_default();
        public_links.extend(
            pigeon_web::markdown::links(&body)
                .into_iter()
                .map(|l| (e.file.clone(), l)),
        );
    }
    for (file, link) in public_links {
        if link.starts_with('/') && !external(&link) && is_private_link(&link) {
            out.push(
                Problem::warning(
                    codes::PRIVATE_LINK,
                    format!("{file}, a public page, links to `{link}`, which is private"),
                )
                .at_file(&file, 0, 0),
            );
        }
    }
    // Statics a private entry's or page's own source names (its Markdown, its image, its
    // blocks): for the warning when a public file names one too.
    let private_sources: Vec<&str> = built
        .values()
        .flatten()
        .filter(|e| e.private)
        .map(|e| e.file.as_str())
        .chain(
            page_files
                .iter()
                .filter(|(_, path, _)| site.is_private(path))
                .map(|(file, _, _)| file.as_str()),
        )
        .collect();
    let private_named: BTreeSet<&String> = repo
        .statics
        .iter()
        .filter(|s| {
            private_sources
                .iter()
                .any(|f| repo.file(f).is_some_and(|text| mentions(text, s)))
        })
        .collect();

    // The pages that carry the analytics beacon: every public page but an alias.
    let beacon_files: BTreeSet<String> = public_pages
        .iter()
        .filter(|p| !p.private && !p.noindex)
        .map(|p| file_of(&p.path))
        .collect();
    let public_files = write(
        repo,
        &site,
        &all,
        &public,
        View::Public,
        public_pages,
        &used.public,
        &mut out,
    )?;
    let mut again = Problems::new();
    let private_files = write(
        repo,
        &site,
        &all,
        &all,
        View::Private,
        private_pages,
        &used.private,
        &mut again,
    );
    merge(&mut out, again);
    let private_files = private_files?;
    let mut output = Output {
        template: config.template.clone(),
        version: env!("CARGO_PKG_VERSION").into(),
        statics: repo.statics.iter().cloned().collect(),
        files: public_files,
        ..Output::default()
    };
    // The private view where it differs from the public one: pages only it has, and the
    // owner's overlay of each public page that lists more (served first after sign-in).
    for (path, f) in private_files {
        let same = output
            .files
            .get(&path)
            .is_some_and(|p| p.body == f.body && p.content_type == f.content_type);
        if !same {
            output
                .private
                .insert(path, File::private(f.body, &f.content_type));
        }
    }
    // Analytics: the beacon at the end of each public page's body, once the private view is
    // compared with the public one, so no private file, the 404 page or the console has it.
    if let Some(cf) = config.cloudflare() {
        let tag = cf.tag();
        for path in &beacon_files {
            if let Some(f) = output.files.get_mut(path) {
                if let Some(at) = f.body.rfind("</body>") {
                    f.body.insert_str(at, &tag);
                }
            }
        }
        let origins = config.outside_origins();
        out.push(Problem::note(
            codes::ANALYTICS,
            format!(
                "the public pages load Cloudflare's beacon: the host's csp must allow {} in script-src and {} in connect-src",
                origins.script.join(" "),
                origins.connect.join(" ")
            ),
        ));
    }
    // A static file only private files name is private too; one a public file names stays
    // public, with a warning when a private page's own content names it.
    for s in &repo.statics {
        let public = output.files.values().any(|f| mentions(&f.body, s));
        if public {
            if private_named.contains(s) {
                out.push(
                    Problem::warning(
                        codes::PRIVATE_ASSET,
                        format!(
                            "static/{s} is named by a private page and by a public one, so it stays public: anyone can fetch it"
                        ),
                    )
                    .at_file(format!("static/{s}"), 0, 0),
                );
            }
        } else if output.private.values().any(|f| mentions(&f.body, s)) {
            output.private_statics.insert(s.clone());
        }
    }
    if options.canonical.is_none() {
        out.push(Problem::note(
            codes::SKIPPED,
            "no canonical base URL: feeds, the sitemap and canonical links use site paths",
        ));
    }
    Ok(Built {
        output: output.sealed(),
        notes: out,
        origins: config.outside_origins(),
    })
}

/// Problems from a second pass that the first did not find already.
fn merge(out: &mut Problems, more: Problems) {
    for p in more.0 {
        if !out.iter().any(|q| *q == p) {
            out.push(p);
        }
    }
}

/// Whether `text` names the static file `path` (`img/a.png`): `/img/a.png` not followed by
/// more of a path. A site mounted below the root writes `/notes/img/a.png`, which names it too.
fn mentions(text: &str, path: &str) -> bool {
    let needle = format!("/{path}");
    text.match_indices(&needle).any(|(at, _)| {
        text[at + needle.len()..]
            .chars()
            .next()
            .is_none_or(|c| !(c.is_alphanumeric() || matches!(c, '.' | '-' | '_' | '/' | '%')))
    })
}

/// Which fences each view draws: the public site's stylesheet takes a fence's styles only when
/// a public page draws it; the private view's (written apart when it differs) when any does.
#[derive(Debug, Default)]
struct Uses {
    public: Used,
    private: Used,
}

impl Uses {
    /// What a page of `private` content marks.
    fn of(&self, private: bool) -> &Used {
        if private { &self.private } else { &self.public }
    }

    /// Once every page is drawn: the private view uses what the public one does too.
    fn join(&self) {
        for (p, q) in [
            (&self.private.charts, &self.public.charts),
            (&self.private.galleries, &self.public.galleries),
        ] {
            p.set(p.get() || q.get());
        }
    }
}

/// Who a set of pages is drawn for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum View {
    /// Anyone: public pages only, listing public entries, tags and timeline values.
    Public,
    /// A signed-in reader: every page, listing every entry, tag and value.
    Private,
}

/// What both views of the site are drawn from.
struct Views<'a> {
    config: &'a SiteConfig,
    repo: &'a Repo,
    site: &'a Site<'a>,
    commit: &'a str,
    page_files: &'a [(String, String, PageFile)],
    built: &'a BTreeMap<String, Vec<Entry>>,
    all: &'a BTreeMap<String, Vec<Entry>>,
    public: &'a BTreeMap<String, Vec<Entry>>,
    timelines: &'a BTreeMap<String, Timeline>,
    public_timelines: &'a BTreeMap<String, Timeline>,
    meta_timelines: &'a BTreeMap<String, (&'a str, &'a Timeline)>,
    meta_pages: &'a BTreeMap<String, MetaPages>,
    tags_all: &'a BTreeMap<String, TagPages>,
    tags_public: &'a BTreeMap<String, TagPages>,
    used: &'a Uses,
}

impl Views<'_> {
    /// Every page `view` has. The public view leaves out each private page, entry, tag page
    /// and place or name page, and draws timelines without what is private
    /// ([`timeline::public_view`]); the private view has them all. A page only the private
    /// view has is marked `private`.
    fn pages(&self, view: View, out: &mut Problems) -> Result<Vec<Page>, Problems> {
        let Views {
            config,
            repo,
            site,
            page_files,
            ..
        } = *self;
        let private_view = view == View::Private;
        let entries = if private_view { self.all } else { self.public };
        let tags = if private_view {
            self.tags_all
        } else {
            self.tags_public
        };
        let timelines = if private_view {
            self.timelines
        } else {
            self.public_timelines
        };
        let links = link_style(config);
        let backdrop_end = config
            .theme
            .backdrop_end
            .as_deref()
            .filter(|_| config.theme.backdrop != Backdrop::None);
        let mut pages: Vec<Page> = Vec::new();
        for (file, path, page) in page_files {
            let private = site.is_private(path);
            if private && !private_view {
                continue;
            }
            let ctx = Context {
                page_path: path,
                scripts: config.scripts,
                collections: Some(entries),
                timelines: Some(timelines),
                now_ms: None,
                seed: seed(
                    repo.files.get(file).map(String::as_str).unwrap_or_default(),
                    self.commit,
                ),
                index: 0,
                tags: Some(tags),
                links,
            };
            let mut body = String::new();
            let mut css = String::new();
            let mut scripts = BTreeSet::new();
            // With a `backdrop_end`, the page is on the backdrop only if it holds such a block, and
            // the backdrop stops above the first.
            let end_at = backdrop_end.and_then(|t| page.blocks.iter().position(|b| b.holds(t)));
            // One numbering of charts and galleries for the page's prose blocks, and their rules
            // once each.
            let fences = SiteFences::new(repo, self.used.of(private_view));
            let mut fence_css: Vec<String> = Vec::new();
            for (index, b) in page.blocks.iter().enumerate() {
                if end_at == Some(index) {
                    body.push_str(BACKDROP_END);
                }
                let b = with_source(b, repo);
                let ctx = Context {
                    index,
                    ..ctx.clone()
                };
                css.push_str(&pigeon_web_blocks::css(&b, &ctx).unwrap_or_default());
                match pigeon_web_blocks::render_with_fences(&b, &ctx, &fences) {
                    Ok(r) => {
                        body.push_str(&r.html);
                        body.push('\n');
                        for rule in r.css {
                            if !fence_css.contains(&rule) {
                                fence_css.push(rule);
                            }
                        }
                        let parts = b.parts();
                        for (part, fenced) in &r.problems {
                            out.extend(prose_fence_problems(repo, file, parts.get(*part), fenced));
                        }
                    }
                    Err(p) => out.extend(p.into_iter().map(|p| p.at_file(file, 0, 0))),
                }
                scripts.extend(b.script(config.scripts));
            }
            for rule in fence_css {
                css.push_str(&rule);
                css.push('\n');
            }
            if end_at.is_some() {
                body.push_str(BACKDROP_END_CLOSE);
            }
            pages.push(Page {
                path: path.clone(),
                title: page.title.clone().unwrap_or_else(|| config.title.clone()),
                description: page
                    .description
                    .clone()
                    .unwrap_or_else(|| config.description.clone()),
                body,
                css,
                scripts,
                image: None,
                private,
                noindex: false,
                unlisted: false,
                backdrop: backdrop_everywhere(config) || end_at.is_some(),
                from: file.clone(),
            });
        }
        for es in self.built.values() {
            for e in es.iter().filter(|e| private_view || !e.private) {
                // The entry's own links drawn as the site's are, and its fences in their page form;
                // its feeds keep the plain HTML and the fences' feed form.
                let text = repo.file(&e.file).unwrap_or_default();
                let (body, body_line) = front::split(&e.file, text)
                    .map(|(_, b, l)| (b, l))
                    .unwrap_or_default();
                let fenced = pigeon_web::markdown::render_with_fences(
                    &body,
                    &e.path,
                    &links,
                    &SiteFences::new(repo, self.used.of(private_view)),
                );
                out.extend(fenced.problems_in(&e.file, body_line));
                let styled = Entry {
                    html: fenced.html,
                    ..e.clone()
                };
                let e = &styled;
                let (body, mut css) = entry_body(
                    e,
                    config.collections.get(&e.collection),
                    self.meta_timelines
                        .get(&e.collection)
                        .and_then(|(src, t)| Some((*t, self.public_timelines.get(*src)?))),
                    tags,
                    self.meta_pages.get(&e.collection),
                    view,
                );
                for rule in &fenced.css {
                    css.push_str(rule);
                    css.push('\n');
                }
                pages.push(Page {
                    path: e.path.clone(),
                    title: e.title.clone(),
                    description: e.summary.clone(),
                    body: centred(body, config),
                    css,
                    scripts: BTreeSet::new(),
                    image: e.image.clone(),
                    private: e.private,
                    noindex: false,
                    unlisted: e.unlisted,
                    backdrop: backdrop_everywhere(config),
                    from: e.file.clone(),
                });
            }
        }
        // A list at each collection's prefix, unless a page is there.
        for (key, c) in &config.collections {
            let Some(prefix) = Permalink::parse(&c.permalink).ok().and_then(|p| p.prefix()) else {
                continue;
            };
            if pages.iter().any(|p| p.path == prefix) {
                continue;
            }
            let private = site.is_private(&prefix);
            if private && !private_view {
                continue;
            }
            let title = c.title.clone().unwrap_or_else(|| key.clone());
            let look = list_look(key, c, page_files);
            let block = look.block(key, Some(title.clone()), None);
            let ctx = Context {
                page_path: &prefix,
                scripts: config.scripts,
                collections: Some(entries),
                timelines: None,
                now_ms: None,
                seed: 0,
                index: 0,
                tags: Some(tags),
                links,
            };
            let held = backdrop_end.is_some_and(|t| block.holds(t));
            let mut body = if held {
                BACKDROP_END.to_owned()
            } else {
                String::new()
            };
            body.push_str(&pigeon_web_blocks::render(&block, &ctx)?);
            if held {
                body.push_str(BACKDROP_END_CLOSE);
            }
            pages.push(Page {
                title,
                description: config.description.clone(),
                body,
                css: String::new(),
                scripts: BTreeSet::new(),
                image: None,
                private,
                noindex: false,
                unlisted: false,
                backdrop: backdrop_everywhere(config) || held,
                from: format!("collection `{key}`"),
                path: prefix,
            });
        }
        // A page per tag of each collection with `tag_pages`, looking like its list.
        for (key, c) in config.collections.iter().filter(|(_, c)| c.tag_pages) {
            let Some(index) = self.tags_all.get(key) else {
                continue;
            };
            let title = c.title.clone().unwrap_or_else(|| key.clone());
            let look = list_look(key, c, page_files);
            for (tag, path) in &index.tags {
                // Public when a public entry uses the tag and its path is public; else only the
                // private view has it.
                let public = self
                    .tags_public
                    .get(key)
                    .is_some_and(|i| i.tags.contains_key(tag));
                if !public && !private_view {
                    continue;
                }
                let private = !public;
                let name = tag_name(tag);
                let heading = if look.filter.is_some() {
                    title.clone()
                } else {
                    name.clone()
                };
                let block = look.block(key, Some(heading), Some(tag.clone()));
                let ctx = Context {
                    page_path: path,
                    scripts: config.scripts,
                    collections: Some(entries),
                    timelines: None,
                    now_ms: None,
                    seed: 0,
                    index: 0,
                    tags: Some(tags),
                    links,
                };
                // Like the list page: on the backdrop when its posts block is the backdrop's end.
                let held = backdrop_end.is_some_and(|t| block.holds(t));
                let mut body = if held {
                    BACKDROP_END.to_owned()
                } else {
                    String::new()
                };
                body.push_str(&pigeon_web_blocks::render(&block, &ctx)?);
                if held {
                    body.push_str(BACKDROP_END_CLOSE);
                }
                pages.push(Page {
                    title: format!("{name} · {title}"),
                    description: config.description.clone(),
                    body,
                    css: String::new(),
                    scripts: BTreeSet::new(),
                    image: None,
                    private,
                    noindex: false,
                    unlisted: false,
                    backdrop: backdrop_everywhere(config) || held,
                    from: format!("collection `{key}`'s tag `{tag}`"),
                    path: path.clone(),
                });
            }
        }
        // A page per place and name of each collection with `meta_pages`, listing the entries that
        // show it, as a tag page lists its entries.
        for (key, index) in self.meta_pages {
            let Some(c) = config.collections.get(key) else {
                continue;
            };
            let look = ListLook {
                filter: None,
                ..list_look(key, c, page_files)
            };
            for ((item, _), page) in &index.pages {
                // The public view has a page a public entry shows with a public value, at a public
                // path, listing those entries; the private view has every page, listing every
                // entry that shows the value.
                if !page.public && !private_view {
                    continue;
                }
                let private = !page.public;
                let path = &page.path;
                let (value, files) = if private_view {
                    (&page.value, &page.files)
                } else {
                    (
                        page.public_value.as_ref().unwrap_or(&page.value),
                        &page.public_files,
                    )
                };
                let label = c.meta_labels.of(item);
                let entries: BTreeMap<String, Vec<Entry>> = BTreeMap::from([(
                    key.clone(),
                    entries
                        .get(key)
                        .into_iter()
                        .flatten()
                        .filter(|e| files.contains(&e.file))
                        .cloned()
                        .collect(),
                )]);
                let block = look.block(key, None, None);
                let ctx = Context {
                    page_path: path,
                    scripts: config.scripts,
                    collections: Some(&entries),
                    timelines: None,
                    now_ms: None,
                    seed: 0,
                    index: 0,
                    tags: Some(tags),
                    links,
                };
                let held = backdrop_end.is_some_and(|t| block.holds(t));
                let mut body = if held {
                    BACKDROP_END.to_owned()
                } else {
                    String::new()
                };
                body.push_str(&posts_headed(
                    &block,
                    &ctx,
                    &meta_title(label, &value.display),
                )?);
                if held {
                    body.push_str(BACKDROP_END_CLOSE);
                }
                pages.push(Page {
                    title: format!("{label} {}", value.plain),
                    description: config.description.clone(),
                    body,
                    css: timeline::bar_css(".meta-title", value.display.widths.iter().copied())
                        .unwrap_or_default(),
                    scripts: BTreeSet::new(),
                    image: None,
                    private,
                    noindex: false,
                    unlisted: false,
                    backdrop: backdrop_everywhere(config) || held,
                    from: format!("collection `{key}`'s {item} `{}`", value.plain),
                    path: path.clone(),
                });
            }
        }

        // Aliases: a page that sends the visitor on.
        for e in self.built.values().flatten() {
            for a in &e.aliases {
                let private = e.private || site.is_private(a);
                if private && !private_view {
                    continue;
                }
                pages.push(Page {
                path: a.clone(),
                title: e.title.clone(),
                description: String::new(),
                body: format!(
                    "<main id=\"main\"><p>This page has moved to <a href=\"{}\">{}</a>.</p></main>",
                    pigeon_web::html::href(&e.path),
                    esc(&e.title)
                ),
                css: String::new(),
                scripts: BTreeSet::new(),
                image: None,
                private,
                noindex: true,
                unlisted: false,
                backdrop: backdrop_everywhere(config),
                from: format!("{} (alias)", e.file),
            });
            }
        }
        Ok(pages)
    }
}

/// How a collection's generated list and tag pages draw their posts block.
#[derive(Clone, Debug, PartialEq)]
struct ListLook {
    group: Option<PostsGroup>,
    date_format: Option<DateFormat>,
    filter: Option<PostsFilter>,
    summaries: bool,
}

impl ListLook {
    fn block(&self, key: &str, title: Option<String>, tag: Option<String>) -> Block {
        Block::Posts {
            label: None,
            collection: key.to_owned(),
            title,
            limit: None,
            tag,
            empty: None,
            summaries: self.summaries,
            group: self.group,
            date_format: self.date_format,
            filter: self.filter,
        }
    }
}

/// The look of `key`'s list and tag pages: that of the first `posts` block for `key` on the
/// page at the collection's list path (when a page takes it), else on the home page, when that
/// block sets `group`, `date_format` or `filter` (its `summaries` then too); else today's list
/// (summaries, no grouping, the long date after the title, no menu).
fn list_look(key: &str, c: &Collection, page_files: &[(String, String, PageFile)]) -> ListLook {
    let plain = ListLook {
        group: None,
        date_format: None,
        filter: None,
        summaries: true,
    };
    let list = collection_base(key, c);
    let page = page_files
        .iter()
        .find(|(_, p, _)| *p == list)
        .or_else(|| page_files.iter().find(|(_, p, _)| p == "/"));
    let Some((_, _, page)) = page else {
        return plain;
    };
    let first = page
        .blocks
        .iter()
        .flat_map(Block::parts)
        .find_map(|b| match b {
            Block::Posts {
                collection,
                summaries,
                group,
                date_format,
                filter,
                ..
            } if collection == key => Some(ListLook {
                group: *group,
                date_format: *date_format,
                filter: *filter,
                summaries: *summaries,
            }),
            _ => None,
        });
    match first {
        Some(l) if l.group.is_some() || l.date_format.is_some() || l.filter.is_some() => l,
        _ => plain,
    }
}

/// The timeline each collection whose `meta` lists `place` or `name` reads: the file of the
/// first `timeline` block (pages in file order) that names the collection
/// (`collection = "posts"`). None, or a track `meta_tracks` names that it lacks, is refused,
/// naming the collection. Each with the file it is.
fn meta_timelines<'t>(
    config: &SiteConfig,
    page_files: &[(String, String, PageFile)],
    timelines: &'t BTreeMap<String, Timeline>,
    out: &mut Problems,
) -> BTreeMap<String, (&'t str, &'t Timeline)> {
    let mut found = BTreeMap::new();
    for (key, c) in &config.collections {
        let reads: Vec<&str> = c
            .meta
            .iter()
            .filter(|m| *m != "tags")
            .map(String::as_str)
            .collect();
        if reads.is_empty() {
            continue;
        }
        let source = page_files.iter().find_map(|(_, _, p)| {
            p.blocks
                .iter()
                .flat_map(Block::parts)
                .find_map(|b| match b {
                    Block::Timeline {
                        source: Some(src),
                        collection: Some(of),
                        ..
                    } if of == key => Some(src.as_str()),
                    _ => None,
                })
        });
        let Some(source) = source else {
            out.push(
                Problem::error(
                    codes::SOURCE,
                    format!(
                        "collection `{key}`: meta `{}` reads a timeline, but no page has a timeline block with a source and collection = \"{key}\"",
                        reads[0]
                    ),
                )
                .at_file(pigeon_web::config::FILE, 0, 0),
            );
            continue;
        };
        // A file that does not parse (or is missing) is refused already.
        let Some((source, t)) = timelines.get_key_value(source) else {
            continue;
        };
        for item in reads {
            let id = c.meta_tracks.of(item).unwrap_or_default();
            let kind = t
                .tracks
                .iter()
                .find(|tr| tr.id == id)
                .map(|tr| tr.kind.as_deref());
            let why = match kind {
                None => format!("{source} has no track `{id}`"),
                Some(Some("spans" | "groups")) => continue,
                Some(_) => format!("track `{id}` in {source} is not of kind spans or groups"),
            };
            out.push(
                Problem::error(
                    codes::SOURCE,
                    format!("collection `{key}`: meta `{item}` reads track `{id}`, but {why}"),
                )
                .at_file(pigeon_web::config::FILE, 0, 0),
            );
        }
        found.insert(key.clone(), (source.as_str(), t));
    }
    found
}

/// An entry's page body as `view` draws it, with its collection's meta row (a place or a name
/// linked to its page, `pages`, when `view` has that page), and its page rules (the row's
/// redaction bars' widths). In the public view a private value is left out, or drawn as a bar
/// alone with `public_view = "redact"`.
fn entry_body(
    e: &Entry,
    c: Option<&Collection>,
    t: Option<(&Timeline, &Timeline)>,
    tags: &BTreeMap<String, TagPages>,
    pages: Option<&MetaPages>,
    view: View,
) -> (String, String) {
    let Some(c) = c.filter(|c| !c.meta.is_empty()) else {
        return (article(e), String::new());
    };
    let date = e
        .date
        .as_ref()
        .and_then(|d| timeline::When::parse(&d.ymd()));
    let on = |item: &str| {
        let ((t, public_t), date, id) = (t?, date?, c.meta_tracks.of(item)?);
        let value = match view {
            View::Private => timeline::value_on(t, id, date)?,
            View::Public => match shown_publicly(t, public_t, id, date, c.public_view)? {
                Shown::Value(v) => v,
                Shown::Withheld => {
                    return Some(MetaValue {
                        covered: timeline::withheld_value(),
                        href: None,
                    });
                }
            },
        };
        // A link only to a page this view has.
        let href = value
            .slug
            .as_deref()
            .and_then(|slug| pages?.href(item, slug, view));
        Some(MetaValue {
            covered: value.display,
            href,
        })
    };
    let meta: Vec<Meta> = c
        .meta
        .iter()
        .filter_map(|m| match m.as_str() {
            "tags" => Some(Meta::Tags(tags.get(&e.collection))),
            "place" => Some(Meta::Place(on("place"))),
            "name" => Some(Meta::Name(on("name"))),
            _ => None,
        })
        .collect();
    let widths = meta.iter().flat_map(|m| match m {
        Meta::Place(Some(v)) | Meta::Name(Some(v)) => v.covered.widths.clone(),
        _ => Vec::new(),
    });
    let css = timeline::bar_css(".post-meta", widths).unwrap_or_default();
    (article_with(e, &meta, c.meta_layout, &c.meta_labels), css)
}

/// What the public view shows of a track on a date ([`shown_publicly`]).
enum Shown {
    Value(timeline::Value),
    /// A private value, drawn as a bar alone (`public_view = "redact"`).
    Withheld,
}

/// What the public view shows of `track` on `date`: the value `t` gives, unless it is private;
/// then with `public_view = "redact"` a bar alone, else what the public view of the timeline
/// (`public_t`, [`timeline::public_view`]) gives there, as if the private item were not in the
/// file (a public group whose private span it was, or nothing).
fn shown_publicly(
    t: &Timeline,
    public_t: &Timeline,
    track: &str,
    date: timeline::When,
    view: PublicView,
) -> Option<Shown> {
    let v = timeline::value_on(t, track, date)?;
    if !v.private {
        return Some(Shown::Value(v));
    }
    match view {
        PublicView::Redact => Some(Shown::Withheld),
        PublicView::Omit => timeline::value_on(public_t, track, date).map(Shown::Value),
    }
}

/// A place's or a name's page (`meta_pages`).
struct MetaPage {
    /// Its site path.
    path: String,
    /// The value, as the timeline names it ([`timeline::values`]).
    value: timeline::Value,
    /// The value as the public view of the timeline names it, when a public item has its slug.
    public_value: Option<timeline::Value>,
    /// The files of the listed entries (`all`) that show it.
    files: BTreeSet<String>,
    /// Of those, the public entries that show it as a public value: the public page's list.
    public_files: BTreeSet<String>,
    /// Whether it is built as a public page: a public entry shows it as a public value, and
    /// its path is public. Else only the private view has it.
    public: bool,
}

/// A collection's place and name pages, by item (`place`, `name`) and slug.
#[derive(Default)]
struct MetaPages {
    pages: BTreeMap<(&'static str, String), MetaPage>,
}

impl MetaPages {
    /// The path of `item`'s page for the value `slug`, when `view` has it: the private view
    /// has every page, the public view only the public ones.
    fn href(&self, item: &str, slug: &str, view: View) -> Option<String> {
        let page = self.pages.get(&(meta_item(item)?, slug.to_owned()))?;
        (view == View::Private || page.public).then(|| page.path.clone())
    }
}

/// `item` as one of the meta items with pages.
fn meta_item(item: &str) -> Option<&'static str> {
    ["place", "name"].into_iter().find(|i| *i == item)
}

/// Each collection with `meta_pages`' place and name pages: one per value with a slug that a
/// listed entry (`all`) shows, by the timeline `meta_timelines` found. A value only private
/// entries show, or that is private itself, makes only a private page. A redacted value with no
/// slug that a public entry shows as a public value is refused (`site.source`, at its line in
/// the timeline, never naming its hidden text); any other value with no slug has no page, with
/// a note.
fn meta_indexes(
    config: &SiteConfig,
    all: &BTreeMap<String, Vec<Entry>>,
    timelines: &BTreeMap<String, (&str, &Timeline)>,
    repo: &Repo,
    site: &Site,
    out: &mut Problems,
) -> BTreeMap<String, MetaPages> {
    let mut indexes = BTreeMap::new();
    for (key, c) in config
        .collections
        .iter()
        .filter(|(_, c)| !c.meta_pages.is_empty())
    {
        let Some(&(source, t)) = timelines.get(key) else {
            continue;
        };
        let public_t = timeline::public_view(t);
        let mut index = MetaPages::default();
        let mut told: BTreeSet<(&str, String, bool)> = BTreeSet::new();
        for item in ["place", "name"] {
            let (Some(track), true) = (
                c.meta_tracks.of(item),
                c.meta_pages.of(item).is_some() && c.meta.iter().any(|m| m == item),
            ) else {
                continue;
            };
            let named = timeline::values(t, track);
            let named_public = timeline::values(&public_t, track);
            for e in all.get(key).into_iter().flatten() {
                let Some(date) = e
                    .date
                    .as_ref()
                    .and_then(|d| timeline::When::parse(&d.ymd()))
                else {
                    continue;
                };
                // What the private view shows, and (for a public entry) the public view.
                let full = timeline::value_on(t, track, date);
                let public = if e.private {
                    None
                } else {
                    match shown_publicly(t, &public_t, track, date, c.public_view) {
                        Some(Shown::Value(v)) => Some(v),
                        _ => None,
                    }
                };
                for (value, shown) in [(full, false), (public, true)] {
                    let Some(value) = value else { continue };
                    let Some(slug) = value.slug.clone() else {
                        if !told.insert((item, value.plain.clone(), shown)) {
                            continue;
                        }
                        if shown && value.redacted {
                            let line = repo
                                .file(source)
                                .and_then(|text| timeline::line_on(source, text, track, date))
                                .unwrap_or(0);
                            out.push(
                                Problem::error(
                                    codes::SOURCE,
                                    format!(
                                        "{source}: the {item} `{}`, which {} shows, is redacted and has no `slug`, so its page has no address: give it a `slug`",
                                        value.plain, e.file
                                    ),
                                )
                                .at_file(source, line, 0),
                            );
                        } else if !shown {
                            out.push(Problem::note(
                                codes::SKIPPED,
                                format!(
                                    "collection `{key}`: {item} `{}` has no page: it has no slug",
                                    value.plain
                                ),
                            ));
                        }
                        continue;
                    };
                    let Some(path) = c.meta_pages.path(item, &slug) else {
                        continue;
                    };
                    let page =
                        index
                            .pages
                            .entry((item, slug.clone()))
                            .or_insert_with(|| MetaPage {
                                value: named.get(&slug).cloned().unwrap_or(value),
                                public_value: named_public.get(&slug).cloned(),
                                files: BTreeSet::new(),
                                public_files: BTreeSet::new(),
                                public: false,
                                path,
                            });
                    if !shown {
                        page.files.insert(e.file.clone());
                    } else if !site.is_private(&page.path) {
                        page.public = true;
                        page.public_files.insert(e.file.clone());
                    }
                }
            }
        }
        indexes.insert(key.clone(), index);
    }
    indexes
}

/// Each collection with `tag_pages`' tags and their pages: every one (for private pages), and
/// those a public page may name (a public entry uses the tag, and its page is public).
fn tag_indexes(
    config: &SiteConfig,
    all: &BTreeMap<String, Vec<Entry>>,
    site: &Site,
) -> (BTreeMap<String, TagPages>, BTreeMap<String, TagPages>) {
    let (mut every, mut public) = (BTreeMap::new(), BTreeMap::new());
    for (key, c) in config.collections.iter().filter(|(_, c)| c.tag_pages) {
        let Some(pattern) = c
            .tag_permalink
            .as_deref()
            .and_then(|t| TagPermalink::parse(t).ok())
        else {
            continue;
        };
        let list = collection_base(key, c);
        let mut e_all = TagPages {
            list: list.clone(),
            tags: BTreeMap::new(),
        };
        let mut e_public = TagPages {
            list,
            tags: BTreeMap::new(),
        };
        for e in all.get(key).into_iter().flatten() {
            for t in &e.tags {
                let Some(path) = pattern.expand(t) else {
                    continue;
                };
                if !e.private && !site.is_private(&path) {
                    e_public.tags.insert(t.clone(), path.clone());
                }
                e_all.tags.insert(t.clone(), path);
            }
        }
        every.insert(key.clone(), e_all);
        public.insert(key.clone(), e_public);
    }
    (every, public)
}

/// The problems of a prose block's fences, `part` the prose block (on the page `file`): at the
/// lines of its `source` file, or, for Markdown written in the page file, at that file with the
/// line within the Markdown as `line` data. A problem in a file a fence reads (a chart's CSV)
/// stays at that file.
fn prose_fence_problems(
    repo: &Repo,
    file: &str,
    part: Option<&&Block>,
    fenced: &pigeon_web::markdown::Fenced,
) -> Problems {
    if let Some(Block::Prose {
        source: Some(src), ..
    }) = part.copied()
    {
        let text = repo.file(src).unwrap_or_default();
        let first = match front::split(src, text) {
            Ok((_, _, line)) if text.starts_with("+++") => line,
            _ => 1,
        };
        return fenced.problems_in(src, first);
    }
    fenced
        .problems
        .iter()
        .map(|p| match &p.at {
            Some(pigeon_kit::problem::Location::File { path, line, .. }) if path.is_empty() => {
                p.clone().with("line", *line).at_file(file, 0, 0)
            }
            _ => p.clone(),
        })
        .collect()
}

/// A prose block with a `source` reads it in (its front matter, if any, left out).
fn with_source(b: &Block, repo: &Repo) -> Block {
    match b {
        Block::Prose {
            label,
            title,
            source: Some(src),
            ..
        } => {
            let text = repo.file(src).unwrap_or_default();
            let body = match front::split(src, text) {
                Ok((_, body, _)) if text.starts_with("+++") => body,
                _ => text.to_owned(),
            };
            Block::Prose {
                label: label.clone(),
                title: title.clone(),
                markdown: body,
                source: Some(src.clone()),
            }
        }
        Block::Columns {
            label,
            title,
            layout,
            blocks,
        } => Block::Columns {
            label: label.clone(),
            title: title.clone(),
            layout: *layout,
            blocks: blocks.iter().map(|c| with_source(c, repo)).collect(),
        },
        other => other.clone(),
    }
}

/// The first eight hex digits of `text`'s sha256.
fn hex8(text: &str) -> String {
    Sha256::digest(text.as_bytes())
        .iter()
        .take(4)
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The folder a page path is in: `/` for `/`, `/abc/` for `/abc/`, `/abc/` for `/abc/x.html`.
fn dir_of(path: &str) -> String {
    match path.rfind('/') {
        Some(i) => path[..=i].to_owned(),
        None => "/".to_owned(),
    }
}

/// Writes every page of `view` and the generated files, refusing clashes: each file by its
/// path. The feeds list `listed` (the view's entries); a collection whose list path is private
/// has none in either view, so the pages of both name the same feeds. The private view's
/// search index names its private pages too; the sitemap and `robots.txt` are the same in both.
#[allow(clippy::too_many_arguments)]
fn write(
    repo: &Repo,
    site: &Site,
    all: &BTreeMap<String, Vec<Entry>>,
    listed: &BTreeMap<String, Vec<Entry>>,
    view: View,
    pages: Vec<Page>,
    used: &Used,
    out: &mut Problems,
) -> Result<BTreeMap<String, File>, Problems> {
    let config = site.config;
    let mut files: BTreeMap<String, (File, String)> = BTreeMap::new();
    let mut put = |path: String, file: File, from: String, out: &mut Problems| {
        if let Some((_, other)) = files.get(&path) {
            out.push(Problem::error(
                codes::CLASH,
                format!("/{path} is written by {other} and by {from}"),
            ));
            return;
        }
        files.insert(path, (file, from));
    };

    // Feeds.
    let mut feed_links: Vec<(String, String, String)> = Vec::new();
    let mut footer_feeds: Vec<(String, String)> = Vec::new();
    for (key, c) in &config.collections {
        if !c.feed {
            continue;
        }
        let base = collection_base(key, c);
        if site.is_private(&base) {
            if view == View::Public {
                out.push(Problem::note(
                    codes::SKIPPED,
                    format!("collection `{key}` has no feed: {base} is private"),
                ));
            }
            continue;
        }
        let title = c.title.clone().unwrap_or_else(|| key.clone());
        let entries = listed.get(key).map(Vec::as_slice).unwrap_or_default();
        let atom = format!("{base}feed.xml");
        let rss = format!("{base}rss.xml");
        let named = format!("{} · {title}", config.title);
        put(
            atom.trim_start_matches('/').to_owned(),
            File::public(
                feeds::atom(config, &named, &site.base, &atom, entries),
                File::ATOM,
            ),
            format!("collection `{key}`'s feed"),
            out,
        );
        put(
            rss.trim_start_matches('/').to_owned(),
            File::public(
                feeds::rss(config, &named, &site.base, &rss, entries),
                File::RSS,
            ),
            format!("collection `{key}`'s feed"),
            out,
        );
        feed_links.push((named, atom.clone(), "application/atom+xml".into()));
        footer_feeds.push((format!("{title} (Atom)"), atom));
    }

    // Pages.
    let mut used_scripts: BTreeSet<&'static str> = BTreeSet::new();
    let mut sitemap: Vec<(String, Option<String>)> = Vec::new();
    let mut search: Vec<serde_json::Value> = Vec::new();
    let links = link_style(config);
    // With `[theme] site_name = "link"`, the home page's header marks the name as the current
    // page and every other page's (the 404's too) draws it as a link. Without, one header.
    let name_link = config.theme.site_name == SiteName::Link;
    // `[theme] site_mark`: the picture before the name, its size when the host read it.
    let site_mark = config
        .theme
        .site_mark
        .as_deref()
        .map(|src| chrome::SiteMark {
            src,
            size: repo
                .images
                .get(src.trim_start_matches('/'))
                .map(|f| (f.width, f.height)),
        });
    let header_for = |current: bool| {
        if config.header {
            chrome::header_marked(
                &config.title,
                "/",
                &config.nav,
                &links,
                current && name_link,
                name_link,
                site_mark,
            )
        } else {
            chrome::skip()
        }
    };
    let (home_header, header) = (header_for(true), header_for(false));
    let footer = chrome::footer_with(config.footer.as_ref(), &footer_feeds, &links);
    let icons = config.icons.clone().unwrap_or_default();
    for m in &config.mark_links {
        if !repo.statics.contains(m.image.trim_start_matches('/')) {
            out.push(
                Problem::error(
                    codes::SOURCE,
                    format!(
                        "mark_links `{}`: image {} is not a file under static/",
                        m.href, m.image
                    ),
                )
                .at_file(".pigeon/site.toml", 0, 0),
            );
        }
    }
    if let Some(mark) = &config.theme.site_mark {
        if !repo.statics.contains(mark.trim_start_matches('/')) {
            out.push(
                Problem::error(
                    codes::SOURCE,
                    format!("theme.site_mark {mark} is not a file under static/"),
                )
                .at_file(".pigeon/site.toml", 0, 0),
            );
        }
    }
    for (what, path) in [("favicon", &icons.favicon), ("touch", &icons.touch)] {
        if let Some(path) = path {
            if !repo.statics.contains(path.trim_start_matches('/')) {
                out.push(
                    Problem::error(
                        codes::SOURCE,
                        format!("icons.{what} {path} is not a file under static/"),
                    )
                    .at_file(".pigeon/site.toml", 0, 0),
                );
            }
        }
    }
    for p in pages {
        let home = p.path == "/";
        // The page's own rules, beside it, named by their digest so a change is a new file.
        let page_css = (!p.css.is_empty()).then(|| {
            let d = hex8(&p.css);
            format!("{}page.{d}.css", dir_of(&p.path))
        });
        if let Some(c) = &page_css {
            let file = if p.private {
                File::private(p.css.clone(), File::CSS)
            } else {
                File::public(p.css.clone(), File::CSS)
            };
            put(
                c.trim_start_matches('/').to_owned(),
                file,
                p.from.clone(),
                out,
            );
        }
        let head = Head {
            title: if home || p.title == config.title {
                config.title.clone()
            } else {
                format!("{} · {}", p.title, config.title)
            },
            description: p.description.clone(),
            language: config.language.clone(),
            canonical: (!p.private && !p.noindex).then(|| site.url(&p.path)),
            noindex: p.private || p.noindex || p.unlisted,
            follow: p.unlisted && !p.private && !p.noindex,
            stylesheets: std::iter::once(CSS_PATH.to_owned())
                .chain(page_css.clone())
                .collect(),
            scripts: p.scripts.iter().map(|s| (*s).to_owned()).collect(),
            favicon: icons.favicon.clone(),
            touch_icon: icons.touch.clone(),
            theme_colours: Some(theme_colours(&config.theme)),
            feeds: feed_links.clone(),
            image: p.image.as_ref().map(|i| {
                if i.starts_with('/') {
                    site.url(i)
                } else {
                    i.clone()
                }
            }),
        };
        let header = if home { &home_header } else { &header };
        let body = if p.noindex && p.body.starts_with("<main") {
            format!("{header}{}\n{footer}", p.body)
        } else {
            format!("{header}<main id=\"main\">\n{}</main>\n{footer}", p.body)
        };
        let body = if p.backdrop {
            format!("<div class=\"{BACKDROP}\">\n{body}</div>\n")
        } else {
            body
        };
        let html = mounted(&document(&head, &body), &site.mount);
        used_scripts.extend(p.scripts.iter().copied());
        // The private view's search index names its private pages too; no sitemap does.
        if (!p.private || view == View::Private) && !p.noindex && !p.unlisted {
            let entry = all.values().flatten().find(|e| e.path == p.path);
            if !p.private {
                sitemap.push((
                    site.url(&p.path),
                    entry
                        .and_then(|e| e.changed())
                        .map(pigeon_web::Date::lastmod),
                ));
            }
            let mut s = serde_json::json!({
                "title": p.title,
                "path": format!("{}{}", site.mount.trim_end_matches('/'), p.path),
                "summary": p.description,
            });
            if let Some(e) = entry {
                if let Some(d) = &e.date {
                    s["date"] = d.ymd().into();
                }
                if !e.tags.is_empty() {
                    s["tags"] = e.tags.clone().into();
                }
            }
            search.push(s);
        }
        let file = if p.private {
            File::private(html, File::HTML)
        } else {
            File::public(html, File::HTML)
        };
        put(file_of(&p.path), file, p.from, out);
    }

    // The 404 page, the stylesheet and scripts, the sitemap, robots and the search index.
    let not_found = document(
        &Head {
            title: format!("Not found · {}", config.title),
            language: config.language.clone(),
            noindex: true,
            stylesheets: vec![CSS_PATH.into()],
            favicon: icons.favicon.clone(),
            touch_icon: icons.touch.clone(),
            theme_colours: Some(theme_colours(&config.theme)),
            ..Head::default()
        },
        &{
            let body = format!(
                "{header}<main id=\"main\">\n<h1>Not found</h1>\n<p>There is nothing here. <a href=\"/\">Go home</a>.</p>\n</main>\n{footer}"
            );
            if backdrop_everywhere(config) {
                format!("<div class=\"{BACKDROP}\">\n{body}</div>\n")
            } else {
                body
            }
        },
    );
    let generated: Vec<(String, File)> = vec![
        (
            "404.html".into(),
            File::public(mounted(&not_found, &site.mount), File::HTML),
        ),
        (
            CSS_PATH.trim_start_matches('/').into(),
            File::public(
                format!(
                    "{BASE_CSS}{}{}{}{}{}{}",
                    theme_css(&config.theme),
                    assets::CSS,
                    chrome::extra_css(config.footer.as_ref(), config.theme.site_mark.is_some()),
                    meta_css(config.collections.values()),
                    if used.charts.get() {
                        pigeon_web_charts::STYLESHEET
                    } else {
                        ""
                    },
                    if used.galleries.get() {
                        pigeon_web_blocks::gallery::CSS
                    } else {
                        ""
                    },
                ),
                File::CSS,
            ),
        ),
        (
            "sitemap.xml".into(),
            File::public(feeds::sitemap(&sitemap), File::XML),
        ),
        (
            "robots.txt".into(),
            File::public(feeds::robots(&site.base), File::TEXT),
        ),
        (
            "search.json".into(),
            File::public(
                serde_json::to_string(&search).unwrap_or_default(),
                File::JSON,
            ),
        ),
    ];
    for (path, file) in generated {
        put(path, file, "the site".into(), out);
    }
    for (path, body, kind) in assets::FILES {
        if path != assets::CSS_PATH && used_scripts.contains(path) {
            put(
                path.trim_start_matches('/').into(),
                File::public(body, kind),
                "the site".into(),
                out,
            );
        }
    }

    // Statics may not be generated too.
    for s in &repo.statics {
        if let Some((_, from)) = files.get(s.as_str()) {
            out.push(
                Problem::error(
                    codes::CLASH,
                    format!("static/{s} is also written by {from}: remove one"),
                )
                .at_file(format!("static/{s}"), 0, 0),
            );
        }
    }
    if out.has_errors() {
        return Err(std::mem::take(out));
    }
    Ok(files
        .into_iter()
        .map(|(path, (file, _))| (path, file))
        .collect())
}
