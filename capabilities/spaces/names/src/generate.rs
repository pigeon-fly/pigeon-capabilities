//! What is taken in a zone, and a new name from the env's entropy (design.md,
//! "`spaces.names`: the names").
//!
//! ```
//! use pigeon_spaces_names::{Taken, Words, generate};
//! use pigeon_kit::Env;
//!
//! let taken = Taken::new("example.test", Env::test().day_utc());
//! let name = generate(&Env::test(), &taken, &Words::builtin()).unwrap();
//! assert_eq!(name, generate(&Env::test(), &taken, &Words::builtin()).unwrap()); // one seed, one name
//! assert!(Words::builtin().made_of(&name));
//! ```

use std::collections::BTreeSet;

use pigeon_kit::env::uniform_below;
use pigeon_kit::{Day, Env, Problem, Problems};
use pigeon_spaces::Record;
use pigeon_web_routes::names::{in_zone, label as dns_label};
use serde::{Deserialize, Serialize};

use crate::codes;
use crate::ledger::Ledger;
use crate::reserved::is_reserved;
use crate::words::{MAX_THREE, MAX_TWO, Words};

/// Tries for a free name of each length before giving up.
pub const ATTEMPTS: usize = 64;
/// The label of the env's random stream names are drawn from.
pub const RNG_LABEL: &str = "spaces.names.generate";

/// Why a label cannot be given in a zone.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "why", rename_all = "snake_case")]
pub enum Why {
    /// Reserved everywhere, or in this zone (`extra`).
    Reserved,
    /// The lending space uses it: a route, a private path or the console's subdomain.
    Used,
    /// Lent already.
    Leased,
    /// Given back, kept aside until `free_from`.
    Aside { free_from: Day },
    /// Taken in the registry: a zone lender under a registry lends only labels free there
    /// too, so one label names one space across the federation.
    Registered,
}

/// What is taken in one lending zone, on one day.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Taken {
    pub zone: String,
    pub today: Day,
    reserved: BTreeSet<String>,
    used: BTreeSet<String>,
    leased: BTreeSet<String>,
    ledger: Ledger,
    /// The registry's taken labels, for a zone lender under one.
    registry: BTreeSet<String>,
}

/// The first-level label of `host` under `zone`: `b` for `a.b.example.test`.
pub fn first_label<'a>(host: &'a str, zone: &str) -> Option<&'a str> {
    if !in_zone(host, zone) || host == zone {
        return None;
    }
    host.strip_suffix(zone)?
        .strip_suffix('.')?
        .rsplit('.')
        .next()
}

impl Taken {
    /// Nothing taken but the labels reserved everywhere.
    pub fn new(zone: impl Into<String>, today: Day) -> Self {
        Taken {
            zone: zone.into(),
            today,
            reserved: BTreeSet::new(),
            used: BTreeSet::new(),
            leased: BTreeSet::new(),
            ledger: Ledger::default(),
            registry: BTreeSet::new(),
        }
    }

    /// The same, with the labels the registry says are taken (its reserved, used, lent and
    /// kept-aside labels, as its own [`Taken`] reads them): a zone lender under a registry
    /// generates and checks against both, so a label free in its zone but taken in the
    /// registry is refused.
    pub fn with_registry<S: AsRef<str>>(mut self, labels: impl IntoIterator<Item = S>) -> Self {
        self.registry
            .extend(labels.into_iter().map(|l| l.as_ref().to_ascii_lowercase()));
        self
    }

    /// What is taken in `zone` of the lending space `lender`: the reserved labels and
    /// `extra` (the platform's reserved labels, in its own zone), every first-level label its
    /// routes, private paths and console use, every name it lends there, and every name of
    /// the zone in `ledger` still kept aside on `today`.
    pub fn of(zone: &str, lender: &Record, ledger: &Ledger, extra: &[String], today: Day) -> Self {
        let mut t = Taken::new(zone, today);
        t.reserved
            .extend(extra.iter().map(|l| l.to_ascii_lowercase()));
        let routes = lender.routes.iter().flat_map(|r| r.hosts.iter());
        let access = lender.access.iter().flat_map(|a| a.hosts.iter());
        let console = pigeon_spaces::console(lender)
            .ok()
            .flatten()
            .and_then(|m| m.place(lender))
            .map(|(host, _)| host);
        for host in routes.chain(access).cloned().chain(console) {
            let host = host.to_ascii_lowercase();
            if let Some(l) = first_label(&host, zone) {
                t.used.insert(l.to_owned());
            }
        }
        let primary = lender.primary_zone();
        for l in &lender.lend {
            if l.zone.as_deref().or(primary) == Some(zone) {
                t.leased.insert(l.name.to_ascii_lowercase());
            }
        }
        t.ledger = Ledger {
            aside: ledger
                .aside
                .iter()
                .filter(|a| first_label(&a.host, zone).is_some())
                .cloned()
                .collect(),
        };
        t
    }

    /// Why `label` cannot be given, or `None` when it is free.
    pub fn why(&self, label: &str) -> Option<Why> {
        if is_reserved(label) || self.reserved.contains(label) {
            Some(Why::Reserved)
        } else if self.used.contains(label) {
            Some(Why::Used)
        } else if self.leased.contains(label) {
            Some(Why::Leased)
        } else if let Some(free_from) = self
            .ledger
            .kept(&format!("{label}.{}", self.zone), self.today)
        {
            Some(Why::Aside { free_from })
        } else if self.registry.contains(label) {
            Some(Why::Registered)
        } else {
            None
        }
    }

    /// How many taken labels are two-word names of `words`.
    fn two_word_count(&self, words: &Words) -> usize {
        let aside = self
            .ledger
            .aside
            .iter()
            .filter(|a| a.kept(self.today))
            .filter_map(|a| first_label(&a.host, &self.zone));
        self.used
            .iter()
            .chain(self.leased.iter())
            .map(String::as_str)
            .chain(aside)
            .filter(|l| l.matches('-').count() == 1 && words.made_of(l))
            .count()
    }
}

/// Whether `label` may be a lent name at all: one lowercase DNS label of letters, digits and
/// hyphens, not an IDN (`xn--`).
pub fn well_formed(label: &str) -> bool {
    dns_label(label) && !label.starts_with("xn--")
}

/// Whether `label` may be lent in `taken`'s zone, or the first reason it may not. The lender's
/// own view: it says why.
pub fn check(label: &str, taken: &Taken) -> Result<(), Problems> {
    let host = format!("{label}.{}", taken.zone);
    if !well_formed(label) {
        return Err(Problems::one(
            Problem::error(
                codes::LABEL,
                format!(
                    "`{label}` is not one lowercase DNS label: a lent name is first level only"
                ),
            )
            .at_path("name"),
        ));
    }
    let (code, message) = match taken.why(label) {
        None => return Ok(()),
        Some(Why::Reserved) => (codes::RESERVED, format!("{label} is a reserved label")),
        Some(Why::Used) => (
            codes::USED,
            format!("{host} is already used by the zone's space"),
        ),
        Some(Why::Leased) => (codes::LEASED, format!("{host} is lent already")),
        Some(Why::Aside { free_from }) => (
            codes::ASIDE,
            format!("{host} was given back and is kept aside until {free_from}"),
        ),
        Some(Why::Registered) => (
            codes::REGISTERED,
            format!("{label} is taken in the registry: a label names one space everywhere"),
        ),
    };
    Err(Problems::one(
        Problem::error(code, message)
            .at_path("name")
            .with("host", host.as_str()),
    ))
}

fn pick<'a>(rng: &mut impl pigeon_kit::env::RngCore, list: &'a [String]) -> &'a str {
    let n = u64::try_from(list.len()).unwrap_or(u64::MAX);
    let i = usize::try_from(uniform_below(rng, n)).unwrap_or(0);
    list.get(i).map_or("", String::as_str)
}

/// A new name for `taken`'s zone: two words, `first-second`, drawn from the env's entropy
/// (never from a space's id, a person or an order), tried again on a clash. When a zone is
/// close to full (half its two-word names taken) or [`ATTEMPTS`] tries all clash, a name gets
/// a second first word, `first-first-second`. One env, one name.
pub fn generate(env: &Env, taken: &Taken, words: &Words) -> Result<String, Problems> {
    let found = words.check();
    if found.has_errors() {
        return Err(found);
    }
    let mut rng = env.rng(RNG_LABEL);
    let free = |label: &str, max: usize| {
        label.len() <= max && !words.is_refused(label) && taken.why(label).is_none()
    };
    let crowded = taken.two_word_count(words).saturating_mul(2) >= words.two_word_names();
    if !crowded {
        for _ in 0..ATTEMPTS {
            let label = format!(
                "{}-{}",
                pick(&mut rng, &words.first),
                pick(&mut rng, &words.second)
            );
            if free(&label, MAX_TWO) {
                return Ok(label);
            }
        }
    }
    for _ in 0..ATTEMPTS {
        let a = pick(&mut rng, &words.first);
        let b = pick(&mut rng, &words.first);
        if a == b {
            continue;
        }
        let label = format!("{a}-{b}-{}", pick(&mut rng, &words.second));
        if free(&label, MAX_THREE) {
            return Ok(label);
        }
    }
    Err(Problems::one(
        Problem::error(
            codes::FULL,
            format!(
                "no free name was found in {} after {} tries",
                taken.zone,
                2 * ATTEMPTS
            ),
        )
        .with("zone", taken.zone.as_str()),
    ))
}
