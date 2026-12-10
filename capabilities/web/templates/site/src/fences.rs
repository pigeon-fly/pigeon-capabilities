//! The fences a site's Markdown may hold besides code: ```` ```chart ```` (drawn by
//! `web.charts`, its `source` a CSV file under `content/`) and ```` ```gallery ```` (drawn by
//! `web.blocks`' gallery, its photos files under `static/`). Every other fenced block is code.

use std::cell::Cell;

use pigeon_web::Repo;
use pigeon_web::markdown::{Fence, FenceOutput, Fences, Target};
use pigeon_web_blocks::gallery;

/// Which fences the site's pages draw: the site's stylesheet takes a fence's styles only when
/// some page uses them, so a site with none builds as it did before them.
#[derive(Debug, Default)]
pub struct Used {
    pub charts: Cell<bool>,
    pub galleries: Cell<bool>,
}

/// The site's fences for one rendered text. Charts are numbered from 0 and galleries from 1,
/// in the order they are asked for, so the ids and classes each writes are the page's alone; a
/// page of several texts (prose blocks) shares one [`SiteFences`].
pub struct SiteFences<'a> {
    repo: &'a Repo,
    used: &'a Used,
    charts: Cell<usize>,
    galleries: Cell<usize>,
}

impl<'a> SiteFences<'a> {
    pub fn new(repo: &'a Repo, used: &'a Used) -> Self {
        SiteFences {
            repo,
            used,
            charts: Cell::new(0),
            galleries: Cell::new(0),
        }
    }
}

/// A fence's rules, one a line, as a list.
fn rules(css: &str) -> Vec<String> {
    css.lines()
        .filter(|l| !l.trim().is_empty())
        .map(str::to_owned)
        .collect()
}

impl Fences for SiteFences<'_> {
    fn fence(&self, fence: &Fence<'_>) -> Option<FenceOutput> {
        let page = fence.target == Target::Page;
        let (html, css, feed, text, problems) = match fence.lang {
            "chart" => {
                let index = self.charts.get();
                self.charts.set(index + 1);
                let r = pigeon_web_charts::fence(fence.body, index, |path| {
                    path.starts_with("content/")
                        .then(|| self.repo.file(path))
                        .flatten()
                });
                if page && r.problems.is_empty() {
                    self.used.charts.set(true);
                }
                (r.html, r.css, r.feed, r.plain, r.problems)
            }
            "gallery" => {
                let n = self.galleries.get() + 1;
                self.galleries.set(n);
                let g = gallery::render(fence.body, n, self.repo);
                if page && g.problems.is_empty() {
                    self.used.galleries.set(true);
                }
                (g.html, g.css, g.feed, g.text, g.problems)
            }
            _ => return None,
        };
        Some(match fence.target {
            Target::Page => FenceOutput {
                html,
                css: rules(&css),
                text,
                problems,
            },
            Target::Feed => FenceOutput {
                html: feed,
                text,
                problems,
                ..FenceOutput::default()
            },
            Target::Text => FenceOutput {
                text,
                ..FenceOutput::default()
            },
        })
    }
}
