//! What a lending space keeps beside its record: the names it gave back, each kept aside for
//! [`REUSE_DAYS`] before it can be given again, so links to an old borrower never reach a new
//! one (design.md, "Not reused"). Live leases are the records' own `[[lend]]` and `[[borrow]]`
//! rows; a returned name has no row left, so the ledger remembers it.

use pigeon_kit::change::Digest;
use pigeon_kit::{Day, Problems};
use serde::{Deserialize, Serialize};

/// Days a returned name is kept aside.
pub const REUSE_DAYS: i64 = 180;

/// A name given back: its full host and the day it was returned (ended, released, expired or
/// renamed).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Aside {
    /// `rough-pear.example.test`.
    pub host: String,
    pub returned: Day,
}

impl Aside {
    /// The first day it may be given again.
    pub fn free_from(&self) -> Day {
        Day(self.returned.0 + REUSE_DAYS)
    }

    /// Whether it is still kept aside on `today`.
    pub fn kept(&self, today: Day) -> bool {
        today < self.free_from()
    }
}

/// A lending space's names kept aside.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ledger {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub aside: Vec<Aside>,
}

/// The kind the ledger's digest is taken as.
pub const DIGEST_KIND: &str = "spaces.names.ledger";

impl Ledger {
    /// Puts `host` aside from `returned`; a name already aside keeps the later day.
    pub fn put_aside(&mut self, host: &str, returned: Day) {
        match self.aside.iter_mut().find(|a| a.host == host) {
            Some(a) => a.returned = a.returned.max(returned),
            None => self.aside.push(Aside {
                host: host.to_owned(),
                returned,
            }),
        }
        self.aside.sort();
    }

    /// Drops what is free again on `today`: what is kept no longer matters.
    pub fn prune(&mut self, today: Day) {
        self.aside.retain(|a| a.kept(today));
    }

    /// When `host` is kept aside on `today`, the first day it is free.
    pub fn kept(&self, host: &str, today: Day) -> Option<Day> {
        self.aside
            .iter()
            .filter(|a| a.host == host && a.kept(today))
            .map(Aside::free_from)
            .max()
    }

    /// Its digest, over its entries in order: a lease is proposed on it.
    pub fn digest(&self) -> Result<Digest, Problems> {
        let mut sorted = self.clone();
        sorted.aside.sort();
        Digest::of_typed(DIGEST_KIND, &sorted)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pigeon_kit::env::parse_date;

    #[test]
    fn a_name_is_kept_for_180_days() {
        let returned = parse_date("2026-06-01").unwrap();
        let mut l = Ledger::default();
        l.put_aside("rough-pear.example.test", returned);
        let free = parse_date("2026-11-28").unwrap();
        assert_eq!(l.kept("rough-pear.example.test", returned), Some(free));
        assert_eq!(
            l.kept("rough-pear.example.test", Day(free.0 - 1)),
            Some(free)
        );
        assert_eq!(l.kept("rough-pear.example.test", free), None);
        l.prune(free);
        assert!(l.aside.is_empty());
    }
}
