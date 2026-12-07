//! One question, asked by the space's Worker on every request: what answers at this host and
//! path, and who may enter (design.md: `route(host, path, table) -> (Answer, Access)`).

use serde::{Deserialize, Serialize};

use crate::compile::{Compiled, Host, Target};
use crate::names::{Who, normal_host, under};

/// What answers.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "answer", rename_all = "snake_case")]
pub enum Answer {
    /// A site's file: `path` is relative to the site's mount (`/posts/x/` for `/blog/posts/x/`
    /// under a site mounted at `/blog/`).
    Serve {
        site: String,
        mount: String,
        path: String,
    },
    /// A redirect, with its `Location` and `Cache-Control`.
    Redirect {
        location: String,
        status: u16,
        cache: String,
    },
    /// The console; `path` relative to its mount.
    Console { path: String },
    /// A lent name: forwarded to the borrower's protected origin.
    Forward {
        name: String,
        to: String,
        path: String,
    },
    /// The Worker's own: `/.well-known/`, `/_pigeon/` (visitor sign-in, the origin check), and
    /// the console's `/api/` when it is mounted on a path.
    Reserved { prefix: String },
    /// Nothing here: the same answer as a name never given.
    NotFound,
}

/// Who may enter.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "access", rename_all = "snake_case")]
pub enum Access {
    Public,
    /// The host's face is the gate: a visitor without a session gets the gate page
    /// (`crate::gate::page`), whatever the answer; with one, the answer.
    Gate {
        rp_id: String,
    },
    /// A passkey session for `rp_id` (the host) of someone in `allow`, checked before anything
    /// under `private` is served.
    Passkey {
        /// The private path that matched, such as `/abc/`.
        private: String,
        allow: Vec<Who>,
        rp_id: String,
    },
}

/// The answer and the access for one request.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Resolved {
    #[serde(flatten)]
    pub answer: Answer,
    #[serde(flatten)]
    pub access: Access,
}

/// Permanent redirects may be cached for an hour; temporary ones never (as `site_redirect.js`).
fn cache_for(status: u16) -> &'static str {
    if matches!(status, 301 | 308) {
        "public, max-age=3600"
    } else {
        "no-store"
    }
}

fn relative(path: &str, mount: &str) -> String {
    if mount == "/" {
        return path.to_owned();
    }
    let base = mount.trim_end_matches('/');
    let rest = path.strip_prefix(base).unwrap_or(path);
    if rest.is_empty() || rest.starts_with('?') {
        format!("/{rest}")
    } else {
        rest.to_owned()
    }
}

/// What answers `host` at `path` (which may carry a `?query`).
pub fn resolve(table: &Compiled, host: &str, path: &str) -> Resolved {
    let host = normal_host(host);
    let path = if path.starts_with('/') {
        path.to_owned()
    } else {
        format!("/{path}")
    };
    let bare = path.split(['?', '#']).next().unwrap_or("/").to_owned();
    let gated = table.zone_of(&host).is_some_and(|z| z.face.is_gate());
    let public = |answer| Resolved {
        answer,
        access: if gated {
            Access::Gate {
                rp_id: host.clone(),
            }
        } else {
            Access::Public
        },
    };
    let open = |answer| Resolved {
        answer,
        access: Access::Public,
    };
    match table.hosts.get(&host) {
        Some(Host::Redirect(r)) => {
            let location = if r.keep_path {
                format!("{}{path}", r.to.trim_end_matches('/'))
            } else {
                r.to.clone()
            };
            public(Answer::Redirect {
                location,
                status: r.status,
                cache: cache_for(r.status).into(),
            })
        }
        Some(Host::Served {
            mounts,
            private,
            reserved,
            redirects,
        }) => {
            if let Some(prefix) = reserved.iter().find(|p| under(&bare, p)) {
                if prefix == crate::names::CONSOLE_API {
                    return open(Answer::Console { path });
                }
                return open(Answer::Reserved {
                    prefix: prefix.clone(),
                });
            }
            if let Some(p) = redirects.iter().find(|p| under(&bare, &p.path)) {
                let r = &p.redirect;
                let location = if r.keep_path {
                    // What follows the redirected path: nothing, a query, or a deeper path.
                    let rest = path
                        .strip_prefix(p.path.trim_end_matches('/'))
                        .unwrap_or("");
                    match rest.strip_prefix('/') {
                        Some(deeper) if !deeper.is_empty() && !deeper.starts_with('?') => {
                            format!("{}/{deeper}", r.to.trim_end_matches('/'))
                        }
                        Some(q) => format!("{}{q}", r.to),
                        None => format!("{}{rest}", r.to),
                    }
                } else {
                    r.to.clone()
                };
                return public(Answer::Redirect {
                    location,
                    status: r.status,
                    cache: cache_for(r.status).into(),
                });
            }
            let Some(m) = mounts.iter().find(|m| under(&bare, &m.path)) else {
                return public(Answer::NotFound);
            };
            let rel = relative(&path, &m.path);
            let answer = match &m.target {
                Target::Console => return open(Answer::Console { path: rel }),
                Target::Site(site) => Answer::Serve {
                    site: site.clone(),
                    mount: m.path.clone(),
                    path: rel,
                },
            };
            let access = match private.iter().find(|p| under(&bare, &p.path)) {
                Some(p) => Access::Passkey {
                    private: p.path.clone(),
                    allow: p.allow.clone(),
                    rp_id: host.clone(),
                },
                None => return public(answer),
            };
            Resolved { answer, access }
        }
        None => match table.lent.get(&host) {
            Some(l) => open(Answer::Forward {
                name: l.name.clone(),
                to: l.to.clone(),
                path,
            }),
            None => public(Answer::NotFound),
        },
    }
}

/// A private path as a site's build sees it: relative to the site's mount, with who may enter.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct SitePrivate {
    /// Relative to the site's root: `/abc/`, or `/` when the whole site is private there.
    pub path: String,
    pub allow: Vec<Who>,
}

/// Every private path that falls in `site`, relative to where it is mounted: what the site's
/// build needs to keep private pages out of its public files.
pub fn private_paths(table: &Compiled, site: &str) -> Vec<SitePrivate> {
    let mut out = Vec::new();
    for host in table.hosts.values() {
        let Host::Served {
            mounts, private, ..
        } = host
        else {
            continue;
        };
        for m in mounts {
            if m.target != Target::Site(site.to_owned()) {
                continue;
            }
            for p in private {
                // The private path is inside this mount, or covers it whole.
                let inside = under(&p.path, &m.path)
                    && !mounts.iter().any(|other| {
                        other.path.len() > m.path.len()
                            && under(&other.path, &m.path)
                            && under(&p.path, &other.path)
                    });
                if inside {
                    out.push(SitePrivate {
                        path: relative(&p.path, &m.path),
                        allow: p.allow.clone(),
                    });
                } else if under(&m.path, &p.path) {
                    out.push(SitePrivate {
                        path: "/".into(),
                        allow: p.allow.clone(),
                    });
                }
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

/// The site's canonical base URL, without a trailing slash: on the primary zone (its apex
/// first), where the site is mounted. Feeds, the sitemap and canonical links use it.
pub fn canonical(table: &Compiled, site: &str) -> Option<String> {
    let mut found: Vec<(u8, usize, String)> = Vec::new();
    for (host, h) in &table.hosts {
        let Host::Served { mounts, .. } = h else {
            continue;
        };
        let rank = if *host == table.primary {
            0
        } else if crate::names::in_zone(host, &table.primary) {
            1
        } else {
            2
        };
        for m in mounts {
            if m.target == Target::Site(site.to_owned()) {
                let base = format!("https://{host}{}", m.path.trim_end_matches('/'));
                found.push((rank, m.path.len(), base));
            }
        }
    }
    found.sort();
    found.into_iter().next().map(|(_, _, b)| b)
}
