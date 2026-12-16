//! A grant as its host keeps it once approved, each read checked against the grants that
//! stand, and what each grant read, per day (UTC) for its limits and per hour for the record.

use pigeon_kit::env::DAY_MS;
use pigeon_kit::{Problem, Problems};
use serde::{Deserialize, Serialize};

use crate::codes;
use crate::deny::denied;
use crate::terms::{Action, Limits, Role, Terms, bytes_words};

/// An hour, in milliseconds.
pub const HOUR_MS: i64 = 3_600_000;

/// A grant approved: its terms, who approved it and when, when it ends, and whether it was
/// revoked.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Grant {
    pub terms: Terms,
    /// The console's proposal it was approved as.
    pub proposal: String,
    pub approved_by: String,
    pub approved_ms: i64,
    /// When it ends: its approval and its terms' minutes.
    pub ends_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revoked_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revoked_by: Option<String>,
}

impl Grant {
    /// `terms` approved by `by` at `at_ms`, as proposal `proposal`.
    pub fn approved(terms: Terms, proposal: &str, by: &str, at_ms: i64) -> Grant {
        let ends_ms = at_ms.saturating_add(terms.max_ms());
        Grant {
            terms,
            proposal: proposal.to_owned(),
            approved_by: by.to_owned(),
            approved_ms: at_ms,
            ends_ms,
            revoked_ms: None,
            revoked_by: None,
        }
    }

    /// Whether it stands at `now_ms`: not revoked, not ended.
    pub fn standing(&self, now_ms: i64) -> bool {
        self.revoked_ms.is_none() && now_ms < self.ends_ms
    }

    /// `standing`, `ended` or `revoked`.
    pub fn state(&self, now_ms: i64) -> &'static str {
        if self.revoked_ms.is_some() {
            "revoked"
        } else if now_ms >= self.ends_ms {
            "ended"
        } else {
            "standing"
        }
    }

    /// Revokes it, by `by` at `now_ms`: false when it was revoked before (it only narrows, so
    /// a second revocation changes nothing).
    pub fn revoke(&mut self, by: &str, now_ms: i64) -> bool {
        if self.revoked_ms.is_some() {
            return false;
        }
        self.revoked_ms = Some(now_ms);
        self.revoked_by = Some(by.to_owned());
        true
    }
}

/// A read asked: by which proposer key, of which bound bucket, doing what, at which key (or
/// a listing's prefix).
#[derive(Clone, Copy, Debug)]
pub struct Ask<'a> {
    pub key_id: &'a str,
    pub bucket: &'a str,
    pub role: Role,
    /// The bucket's mail prefix, when it holds the space's mail.
    pub mail: Option<&'a str>,
    pub action: Action,
    /// The key read, or the listing's prefix.
    pub path: &'a str,
}

/// The grant among `grants` that lets `ask` be done at `now_ms`; why not, if none does. A
/// denied key is refused whatever a grant says (`denied`), before any grant is looked at.
pub fn check<'g>(grants: &'g [Grant], ask: &Ask<'_>, now_ms: i64) -> Result<&'g Grant, Problems> {
    if let Some(why) = denied(ask.path, ask.mail) {
        return Err(Problems::one(
            Problem::error(
                codes::DENIED,
                format!("{} is under {why}: no grant reads it", show(ask.path)),
            )
            .with("bucket", ask.bucket),
        ));
    }
    let standing: Vec<&Grant> = grants
        .iter()
        .filter(|g| g.terms.key == ask.key_id && g.standing(now_ms))
        .collect();
    if standing.is_empty() {
        return Err(Problems::one(Problem::error(
            codes::NO_GRANT,
            format!(
                "no grant stands for proposer key {}: propose one (buckets.read.grant) for the \
                 owner's passkey",
                ask.key_id
            ),
        )));
    }
    let mut why = String::new();
    for g in &standing {
        let t = &g.terms;
        if !t.names(ask.bucket, ask.role) {
            why = format!("grant {} does not name bucket {}", t.grant, ask.bucket);
        } else if !t.allows(ask.action) {
            why = format!(
                "grant {} does not let its key {}",
                t.grant,
                ask.action.name()
            );
        } else if !t.covers(ask.path) {
            why = format!(
                "grant {} reads only under {}, not {}",
                t.grant,
                t.prefixes.join(", "),
                show(ask.path)
            );
        } else {
            return Ok(g);
        }
    }
    Err(Problems::one(
        Problem::error(codes::NOT_GRANTED, why).with("bucket", ask.bucket),
    ))
}

fn show(path: &str) -> String {
    if path.is_empty() {
        "the bucket's root".into()
    } else {
        path.to_owned()
    }
}

/// What was read: list pages, heads, zip directories and bytes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Counts {
    pub list_pages: u64,
    pub heads: u64,
    pub zips: u64,
    pub bytes: u64,
}

impl Counts {
    fn add(&mut self, action: Action, bytes: u64) {
        match action {
            Action::List => self.list_pages += 1,
            Action::Head => self.heads += 1,
            Action::Zip => self.zips += 1,
            Action::Bytes => {}
        }
        self.bytes = self.bytes.saturating_add(bytes);
    }

    /// In words, for the record: `listed 12 pages, opened 40 zip directories and read 3 MiB`.
    pub fn words(&self) -> String {
        let mut parts = Vec::new();
        let n = |n: u64, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
        if self.list_pages > 0 {
            parts.push(format!("listed {}", n(self.list_pages, "page", "pages")));
        }
        if self.heads > 0 {
            parts.push(format!(
                "read the metadata of {}",
                n(self.heads, "object", "objects")
            ));
        }
        if self.zips > 0 {
            parts.push(format!(
                "opened {}",
                n(self.zips, "zip directory", "zip directories")
            ));
        }
        if self.bytes > 0 {
            parts.push(format!("read {}", bytes_words(self.bytes)));
        }
        match parts.len() {
            0 => "read nothing".into(),
            1 => parts.remove(0),
            _ => {
                let last = parts.pop().unwrap_or_default();
                format!("{} and {last}", parts.join(", "))
            }
        }
    }
}

/// One hour's reads of one bucket under a grant: what the record shows.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hour {
    /// The hour's start (Unix ms, UTC).
    pub hour_ms: i64,
    pub bucket: String,
    pub counts: Counts,
}

impl Hour {
    /// In words, for Past activity: `<who> listed 12 pages … from <bucket> under grant <id>`.
    pub fn words(&self, who: &str, grant: &str) -> String {
        format!(
            "{who} {} from {} under grant {grant}",
            self.counts.words(),
            self.bucket
        )
    }
}

/// What a grant read on one day (UTC): the day's counts, for its limits, and each hour's by
/// bucket, for the record.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Usage {
    pub grant: String,
    /// The day: Unix ms / [`DAY_MS`].
    pub day: i64,
    pub counts: Counts,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hours: Vec<Hour>,
}

/// The day (UTC) of `now_ms`.
pub fn day_of(now_ms: i64) -> i64 {
    now_ms.div_euclid(DAY_MS)
}

impl Usage {
    /// Grant `grant`'s usage on the day of `now_ms`, nothing read yet.
    pub fn of_day(grant: &str, now_ms: i64) -> Usage {
        Usage {
            grant: grant.to_owned(),
            day: day_of(now_ms),
            ..Usage::default()
        }
    }

    /// Takes one `action` reading `bytes` of `bucket` at `now_ms` within `limits`: refused,
    /// counting nothing, when it would pass one (`buckets.read.limit`). A kept usage of an
    /// earlier day is started again.
    pub fn admit(
        &mut self,
        limits: &Limits,
        action: Action,
        bytes: u64,
        bucket: &str,
        now_ms: i64,
    ) -> Result<(), Problems> {
        if self.day != day_of(now_ms) {
            *self = Usage::of_day(&self.grant, now_ms);
        }
        let c = &self.counts;
        let over = |what: &str, max: u64| {
            Problems::one(Problem::error(
                codes::LIMIT,
                format!(
                    "grant {} has reached its {max} {what} today (UTC): it reads again tomorrow",
                    self.grant
                ),
            ))
        };
        match action {
            Action::List if c.list_pages >= limits.list_pages => {
                return Err(over("list pages", limits.list_pages));
            }
            Action::Head if c.heads >= limits.heads => return Err(over("heads", limits.heads)),
            Action::Zip if c.zips >= limits.zips => {
                return Err(over("zip directories", limits.zips));
            }
            _ => {}
        }
        if c.bytes.saturating_add(bytes) > limits.bytes {
            return Err(Problems::one(Problem::error(
                codes::LIMIT,
                format!(
                    "grant {} may read {} a day (UTC); {} read today, {} more asked",
                    self.grant,
                    bytes_words(limits.bytes),
                    bytes_words(c.bytes),
                    bytes_words(bytes)
                ),
            )));
        }
        self.counts.add(action, bytes);
        let hour_ms = now_ms - now_ms.rem_euclid(HOUR_MS);
        match self
            .hours
            .iter_mut()
            .find(|h| h.hour_ms == hour_ms && h.bucket == bucket)
        {
            Some(h) => h.counts.add(action, bytes),
            None => {
                let mut counts = Counts::default();
                counts.add(action, bytes);
                self.hours.push(Hour {
                    hour_ms,
                    bucket: bucket.to_owned(),
                    counts,
                });
            }
        }
        Ok(())
    }

    /// Takes `bytes` more read by an action already admitted (a zip's directory, once its size
    /// is known), as [`Usage::admit`] does for bytes.
    pub fn charge(
        &mut self,
        limits: &Limits,
        bytes: u64,
        bucket: &str,
        now_ms: i64,
    ) -> Result<(), Problems> {
        self.admit(limits, Action::Bytes, bytes, bucket, now_ms)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terms::Named;
    use crate::terms::tests::terms;

    const NOW: i64 = 1_797_400_000_000;

    fn ask<'a>(key: &'a str, bucket: &'a str, action: Action, path: &'a str) -> Ask<'a> {
        Ask {
            key_id: key,
            bucket,
            role: Role::Imported,
            mail: None,
            action,
            path,
        }
    }

    fn grant() -> Grant {
        Grant::approved(terms(), "p1", "owner", NOW - 1000)
    }

    #[test]
    fn no_grant_is_refused() {
        let e =
            check(&[], &ask("a2f2545dfc56", "t-temp", Action::List, ""), NOW).expect_err("refused");
        assert!(e.iter().all(|p| p.code == codes::NO_GRANT));
    }

    #[test]
    fn a_grant_for_another_key_is_refused() {
        let g = [grant()];
        let e = check(&g, &ask("other", "t-temp", Action::List, ""), NOW).expect_err("refused");
        assert!(e.iter().all(|p| p.code == codes::NO_GRANT));
        assert!(check(&g, &ask("a2f2545dfc56", "t-temp", Action::List, ""), NOW).is_ok());
    }

    #[test]
    fn a_denied_key_is_refused_even_when_granted() {
        let mut t = terms();
        t.buckets = vec![Named::Role(Role::Content)];
        let g = [Grant::approved(t, "p1", "owner", NOW - 1000)];
        for path in ["_pigeon/ledger.json", "_pigeon/console/", "_private/a.html"] {
            let mut a = ask("a2f2545dfc56", "data", Action::Head, path);
            a.role = Role::Content;
            let e = check(&g, &a, NOW).expect_err(path);
            assert!(e.iter().all(|p| p.code == codes::DENIED), "{path}");
        }
        let mut a = ask("a2f2545dfc56", "data", Action::List, "mail/2026/");
        a.role = Role::Content;
        a.mail = Some("mail/");
        assert!(
            check(&g, &a, NOW)
                .expect_err("mail")
                .iter()
                .all(|p| p.code == codes::DENIED)
        );
        // Denied before any grant is looked at: also for a key with none.
        let e =
            check(&[], &ask("nobody", "data", Action::Head, "_pigeon/x"), NOW).expect_err("denied");
        assert!(e.iter().all(|p| p.code == codes::DENIED));
    }

    #[test]
    fn a_revoked_or_ended_grant_is_refused_at_once() {
        let mut g = grant();
        assert_eq!(g.state(NOW), "standing");
        assert!(g.revoke("owner", NOW));
        assert!(!g.revoke("owner", NOW + 1), "once");
        assert_eq!(g.state(NOW), "revoked");
        let e = check(&[g], &ask("a2f2545dfc56", "t", Action::List, ""), NOW).expect_err("x");
        assert!(e.iter().all(|p| p.code == codes::NO_GRANT));
        let g = grant();
        let after = g.ends_ms;
        assert_eq!(g.state(after), "ended");
        assert!(check(&[g], &ask("a2f2545dfc56", "t", Action::List, ""), after).is_err());
    }

    #[test]
    fn a_grant_reads_only_what_it_names() {
        let mut t = terms();
        t.prefixes = vec!["zips/".into()];
        let g = [Grant::approved(t, "p1", "owner", NOW - 1000)];
        let k = "a2f2545dfc56";
        let e = check(&g, &ask(k, "t", Action::Bytes, "zips/a.zip"), NOW).expect_err("bytes");
        assert!(e.iter().all(|p| p.code == codes::NOT_GRANTED));
        assert!(e.to_string().contains("bytes"), "{e}");
        let e = check(&g, &ask(k, "t", Action::Zip, "a.zip"), NOW).expect_err("prefix");
        assert!(e.to_string().contains("only under zips/"), "{e}");
        let mut other = ask(k, "data", Action::Zip, "zips/a.zip");
        other.role = Role::Content;
        assert!(
            check(&g, &other, NOW).is_err(),
            "the content bucket is not named"
        );
        assert!(check(&g, &ask(k, "t", Action::Zip, "zips/a.zip"), NOW).is_ok());
    }

    #[test]
    fn each_per_day_limit_is_kept_and_a_new_day_starts_again() {
        let limits = Limits {
            list_pages: 2,
            heads: 1,
            zips: 1,
            bytes: 100,
        };
        let mut u = Usage::of_day("read-1", NOW);
        assert!(u.admit(&limits, Action::List, 0, "b", NOW).is_ok());
        assert!(u.admit(&limits, Action::List, 0, "b", NOW).is_ok());
        let e = u
            .admit(&limits, Action::List, 0, "b", NOW)
            .expect_err("pages");
        assert!(e.iter().all(|p| p.code == codes::LIMIT));
        assert!(u.admit(&limits, Action::Head, 0, "b", NOW).is_ok());
        assert!(u.admit(&limits, Action::Head, 0, "b", NOW).is_err());
        assert!(u.admit(&limits, Action::Zip, 60, "b", NOW).is_ok());
        assert!(u.admit(&limits, Action::Zip, 0, "b", NOW).is_err());
        assert!(u.charge(&limits, 41, "b", NOW).is_err(), "101 bytes");
        assert!(u.charge(&limits, 40, "b", NOW).is_ok());
        assert_eq!(u.counts.bytes, 100);
        let tomorrow = NOW + DAY_MS;
        assert!(u.admit(&limits, Action::List, 0, "b", tomorrow).is_ok());
        assert_eq!(u.counts.list_pages, 1);
        assert_eq!(u.day, day_of(tomorrow));
    }

    #[test]
    fn hours_are_summed_by_bucket_in_words() {
        let limits = Limits::default();
        let mut u = Usage::of_day("read-1", NOW);
        for _ in 0..12 {
            u.admit(&limits, Action::List, 0, "t-4", NOW)
                .unwrap_or_default();
        }
        for _ in 0..40 {
            u.admit(&limits, Action::Zip, 0, "t-4", NOW)
                .unwrap_or_default();
        }
        u.charge(&limits, 3 << 20, "t-4", NOW).unwrap_or_default();
        u.admit(&limits, Action::Head, 0, "t-5", NOW)
            .unwrap_or_default();
        u.admit(&limits, Action::Head, 0, "t-4", NOW + HOUR_MS)
            .unwrap_or_default();
        assert_eq!(u.hours.len(), 3);
        assert_eq!(
            u.hours[0].words("agent-a", "read-1"),
            "agent-a listed 12 pages, opened 40 zip directories and read 3 MiB from t-4 under \
             grant read-1"
        );
        assert_eq!(u.hours[1].counts.words(), "read the metadata of 1 object");
    }
}
