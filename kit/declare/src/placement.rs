//! Where a capability may run, and what a host offers (design.md, "Offer: one macro call in
//! each host").

use std::collections::BTreeSet;
use std::ops::BitOr;

use pigeon_kit_problem::{Problem, Problems, codes};
use serde::{Deserialize, Serialize};

use crate::Declaration;

/// Where a capability runs.
///
/// On the wire: `"inline"`, `"own_worker"`, or `{"remote": {"worker": "…", "routes": […]}}`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Placement {
    /// In the host's own process (the space's Worker, the CLI).
    Inline,
    /// In a Worker of its own, beside the space's.
    OwnWorker,
    /// In another Worker that sent this declaration in its manifest (`kit::wire`), reached
    /// through it; `routes` are the path prefixes the host forwards to it.
    Remote {
        worker: String,
        #[serde(default)]
        routes: Vec<String>,
    },
}

impl Placement {
    /// A remote placement in `worker`.
    pub fn remote(worker: impl Into<String>, routes: &[&str]) -> Self {
        Placement::Remote {
            worker: worker.into(),
            routes: routes.iter().map(|r| (*r).to_owned()).collect(),
        }
    }

    /// Its kind's name: `inline`, `own_worker`, `remote`.
    pub fn kind(&self) -> &'static str {
        match self {
            Placement::Inline => "inline",
            Placement::OwnWorker => "own_worker",
            Placement::Remote { .. } => "remote",
        }
    }
}

/// A set of placements, with whether the capability runs only on the home space.
///
/// `Placement::OwnWorker | Placement::Inline` builds one; the first is the default.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Placements {
    /// Allowed placements, the default first.
    pub allowed: Vec<Placement>,
    /// Runs only on the home space (the platform's own parts).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub home_only: bool,
}

impl Default for Placements {
    /// Inline, anywhere.
    fn default() -> Self {
        Placements {
            allowed: vec![Placement::Inline],
            home_only: false,
        }
    }
}

impl Placements {
    /// Only on the home space.
    pub fn home_only(mut self) -> Self {
        self.home_only = true;
        self
    }

    /// Whether `p` is allowed (a remote placement matches any remote one by kind).
    pub fn allows(&self, p: &Placement) -> bool {
        self.allowed.iter().any(|a| a.kind() == p.kind())
    }

    /// The default placement.
    pub fn default_placement(&self) -> Option<&Placement> {
        self.allowed.first()
    }
}

impl From<Placement> for Placements {
    fn from(p: Placement) -> Self {
        Placements {
            allowed: vec![p],
            home_only: false,
        }
    }
}

impl BitOr for Placement {
    type Output = Placements;
    fn bitor(self, rhs: Placement) -> Placements {
        Placements::from(self) | rhs
    }
}

impl BitOr<Placement> for Placements {
    type Output = Placements;
    fn bitor(mut self, rhs: Placement) -> Placements {
        if !self.allowed.contains(&rhs) {
            self.allowed.push(rhs);
        }
        self
    }
}

/// One capability a host carries, and where it may run there.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Offered {
    pub declaration: Declaration,
    pub placements: Placements,
}

impl Offered {
    pub fn new(declaration: Declaration, placements: impl Into<Placements>) -> Self {
        Offered {
            declaration,
            placements: placements.into(),
        }
    }
}

/// What a host carries: every capability it links (two majors are two entries), and where each
/// may run. Built with [`catalogue!`](crate::catalogue).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Offer {
    pub entries: Vec<Offered>,
}

impl Offer {
    pub fn new(entries: Vec<Offered>) -> Self {
        Offer { entries }
    }

    /// Adds declarations a remote Worker sent in its manifest, placed in it.
    pub fn with_remote(
        mut self,
        worker: &str,
        routes: &[&str],
        declarations: Vec<Declaration>,
    ) -> Self {
        for d in declarations {
            self.entries
                .push(Offered::new(d, Placement::remote(worker, routes)));
        }
        self
    }

    /// Every entry for component `name`, newest version first.
    pub fn find(&self, name: &str) -> Vec<&Offered> {
        let mut out: Vec<&Offered> = self
            .entries
            .iter()
            .filter(|e| e.declaration.name == name)
            .collect();
        out.sort_by_key(|e| std::cmp::Reverse(e.declaration.version));
        out
    }

    /// The declarations, in the offer's order.
    pub fn declarations(&self) -> impl Iterator<Item = &Declaration> {
        self.entries.iter().map(|e| &e.declaration)
    }

    /// What is wrong with it: each declaration's own problems (at `entries.<i>`), a component
    /// offered twice at one major, and placements the declaration does not allow (a remote
    /// placement is always allowed: the Worker that sent it decides).
    pub fn check(&self) -> Problems {
        let mut out = Problems::new();
        let mut seen = BTreeSet::new();
        for (i, e) in self.entries.iter().enumerate() {
            let at = format!("entries.{i}");
            let d = &e.declaration;
            out.extend(crate::check(d).under(&at));
            let major = if d.version.major == 0 {
                (0, d.version.minor)
            } else {
                (d.version.major, 0)
            };
            if !seen.insert((d.name.clone(), major)) {
                out.push(
                    Problem::error(
                        codes::declare::OFFER,
                        format!("{} is offered twice at {}", d.name, d.version),
                    )
                    .at_path(at.clone()),
                );
            }
            if e.placements.allowed.is_empty() {
                out.push(
                    Problem::error(
                        codes::declare::OFFER,
                        format!("{} is offered nowhere", d.name),
                    )
                    .at_path(format!("{at}.placements")),
                );
            }
            for p in &e.placements.allowed {
                if !matches!(p, Placement::Remote { .. }) && !d.placement.allows(p) {
                    out.push(
                        Problem::error(
                            codes::declare::PLACEMENT,
                            format!("{} does not run {}", d.name, p.kind()),
                        )
                        .at_path(format!("{at}.placements")),
                    );
                }
            }
        }
        out
    }
}

/// A host's offer: each capability crate it links and where it may run.
///
/// Each named path is a capability crate (or a module) exposing `pub fn declaration() ->
/// Declaration` at its root, as every capability crate does.
///
/// ```ignore
/// let offer = catalogue![
///     pigeon_site_v1 => Placement::Inline,
///     pigeon_site_v2 => Placement::Inline,   // a second major, while a space pins site@1
///     pigeon_email_backfill => Placement::OwnWorker | Placement::Inline,
/// ];
/// ```
#[macro_export]
macro_rules! catalogue {
    ($($($segment:ident)::+ => $placement:expr),* $(,)?) => {
        $crate::Offer::new(::std::vec![
            $($crate::Offered::new($($segment)::+::declaration(), $placement)),*
        ])
    };
}
