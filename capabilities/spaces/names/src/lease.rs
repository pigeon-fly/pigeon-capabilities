//! Leases: one subject, two approvers (design.md, "Leases: one approval, two parties").
//!
//! A lease is the lender's `[[lend]]` row and the borrower's `[[borrow]]` row, both written by
//! one approval that the owners of both spaces approve (`Approvers::BothSpaces`, its `peer` the
//! borrower). The lender ends it and the borrower releases it, each with one passkey: a
//! narrowing change. A lease past its `until` day is expired: it forwards nothing, and the host
//! ends it without a new approval, since its end was approved with it. A name returned goes
//! aside for 180 days ([`crate::Ledger`]).
//!
//! **No transfer**: a lent name never moves to another space. A lease names its borrower for
//! life; a renamed lease is a new name for the same borrower.
//!
//! **No enumeration**: [`lookup`] and [`leases_for`] answer only a lease's two parties. Anyone
//! else is told exactly what they would be told of a name never given.

use pigeon_kit::address::valid_space_id;
use pigeon_kit::change::Digest;
use pigeon_kit::{Address, Day, Env, Problem, Problems, Subject};
use pigeon_spaces::{Borrow, Lend, Record};
use pigeon_web_routes::Use;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::generate::{Taken, check, first_label, generate};
use crate::ledger::Ledger;
use crate::words::Words;
use crate::{NAME, codes};

/// One lease: a first-level name of the lender's zone, lent to the borrower for `uses`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Lease {
    /// The label: `rough-pear`.
    pub name: String,
    /// The lender's zone: `example.test`.
    pub zone: String,
    pub lender: String,
    pub borrower: String,
    /// What the borrower may serve there.
    #[serde(rename = "for")]
    pub uses: Vec<Use>,
    /// The day it ends at the start of; none, until ended or released.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until: Option<Day>,
}

impl Lease {
    /// `rough-pear.example.test`.
    pub fn host(&self) -> String {
        format!("{}.{}", self.name, self.zone)
    }

    /// Whether it has ended by `today`.
    pub fn expired(&self, today: Day) -> bool {
        self.until.is_some_and(|u| today >= u)
    }

    /// Whether it ends before the first millisecond after `now_ms`.
    pub fn expired_at(&self, now_ms: i64) -> bool {
        self.until.is_some_and(|u| now_ms >= u.start_ms())
    }

    /// Whether `space` is the lender or the borrower.
    pub fn party(&self, space: &str) -> bool {
        self.lender == space || self.borrower == space
    }

    /// The lender's row.
    pub fn lend_row(&self, primary: Option<&str>) -> Lend {
        Lend {
            name: self.name.clone(),
            zone: (primary != Some(self.zone.as_str())).then(|| self.zone.clone()),
            to: self.borrower.clone(),
            uses: self.uses.iter().map(|u| use_word(*u).to_owned()).collect(),
            until: self.until.map(|d| d.to_string()),
        }
    }

    /// The borrower's row.
    pub fn borrow_row(&self) -> Borrow {
        Borrow {
            name: self.host(),
            from: self.lender.clone(),
        }
    }

    /// The lease card's words: what both owners read before they approve (design.md, "What the
    /// borrower is told").
    pub fn terms(&self) -> Vec<String> {
        let host = self.host();
        let uses: Vec<&str> = self.uses.iter().map(|u| use_word(*u)).collect();
        let mut out = vec![
            format!(
                "{} lends {host} to {} for: {}.",
                self.lender,
                self.borrower,
                uses.join(", ")
            ),
            format!(
                "Visitors reach {host} through {}'s Worker: TLS ends at {}, so {} can see the \
                 traffic it forwards to {}.",
                self.lender, self.zone, self.lender, self.borrower
            ),
            format!(
                "{host} serves at its own name only: no names under it, no mail, and it is never \
                 lent onward or passed to another space."
            ),
            "Cookies stay apart: a cookie for the whole zone is never set or read through it."
                .to_owned(),
            "It grants no access to either space's tools: a name is not a share.".to_owned(),
            format!(
                "{} can end it, and {} can release it, at any time; the name is then kept aside \
                 for 180 days.",
                self.lender, self.borrower
            ),
        ];
        if uses.contains(&"console") {
            out.push(format!(
                "The console mounts at a path, {host}/console/, never on a name of its own."
            ));
        }
        if let Some(u) = self.until {
            out.push(format!("It ends on {u}."));
        }
        out
    }
}

/// `site`, `console`, `mail`.
pub fn use_word(u: Use) -> &'static str {
    match u {
        Use::Site => "site",
        Use::Console => "console",
        Use::Mail => "mail",
    }
}

fn use_of(word: &str) -> Option<Use> {
    match word {
        "site" => Some(Use::Site),
        "console" => Some(Use::Console),
        "mail" => Some(Use::Mail),
        _ => None,
    }
}

fn err(code: pigeon_kit::Code, at: &str, message: impl Into<String>) -> Problem {
    Problem::error(code, message).at_path(at)
}

/// The answer to anyone who is not a party, and to a name never given: the same words.
fn unknown(host: &str) -> Problems {
    Problems::one(
        Problem::error(
            codes::UNKNOWN,
            format!("no lease of {host} is yours to see"),
        )
        .at_path("host"),
    )
}

/// Every lease the lender's record makes, each with whether the borrower's record holds its
/// half (`[[borrow]]` naming the host and the lender). `borrowers` are the other spaces'
/// records; a lease whose borrower is not among them is a half.
pub fn leases_of(lender: &Record, borrowers: &[Record]) -> Vec<(Lease, bool)> {
    let primary = lender.primary_zone();
    lender
        .lend
        .iter()
        .filter_map(|l| {
            let zone = l.zone.as_deref().or(primary)?.to_ascii_lowercase();
            let lease = Lease {
                name: l.name.to_ascii_lowercase(),
                zone,
                lender: lender.id.clone(),
                borrower: l.to.clone(),
                uses: l.uses.iter().filter_map(|u| use_of(u)).collect(),
                until: l
                    .until
                    .as_deref()
                    .and_then(|d| pigeon_kit::env::parse_date(d).ok()),
            };
            let host = lease.host();
            let whole = borrowers.iter().any(|b| {
                b.id == lease.borrower
                    && b.borrow
                        .iter()
                        .any(|x| x.name.eq_ignore_ascii_case(&host) && x.from == lender.id)
            });
            Some((lease, whole))
        })
        .collect()
}

/// Every whole lease among `records` (each lender's rows matched with its borrower's).
pub fn all_leases(records: &[Record]) -> Vec<Lease> {
    let mut out: Vec<Lease> = records
        .iter()
        .flat_map(|r| leases_of(r, records))
        .filter(|(_, whole)| *whole)
        .map(|(l, _)| l)
        .collect();
    out.sort();
    out
}

/// The lease of `host`, for `asker`: answered only to its lender or borrower. Anyone else,
/// and any name never given, expired or given back, gets the same `spaces.names.unknown`.
pub fn lookup(asker: &str, host: &str, records: &[Record], today: Day) -> Result<Lease, Problems> {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    all_leases(records)
        .into_iter()
        .find(|l| l.host() == host && l.party(asker) && !l.expired(today))
        .ok_or_else(|| unknown(&host))
}

/// The leases `asker` is a party to, lent or borrowed: never anyone else's.
pub fn leases_for(asker: &str, records: &[Record]) -> Vec<Lease> {
    all_leases(records)
        .into_iter()
        .filter(|l| l.party(asker))
        .collect()
}

/// What a lender offers: the zone (the primary when unset), what the name is for, when it
/// ends, and the lease it renames, if any.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Offer {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zone: Option<String>,
    #[serde(rename = "for")]
    pub uses: Vec<Use>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until: Option<Day>,
    /// The host of a lease to the same borrower this one replaces: a rename.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replaces: Option<String>,
}

/// A lease proposed: the lease, its card's words, and the one subject both owners approve.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Proposed {
    pub lease: Lease,
    pub terms: Vec<String>,
    pub subject: Subject,
}

/// What the `lease` subject carries: the borrower as `peer` (so the policy asks both owners),
/// the lease, the words of its card, and the lease it replaces.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LeaseChange {
    pub peer: String,
    pub lease: Lease,
    pub terms: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replaces: Option<String>,
}

/// What a lease is proposed on: both records and the lender's ledger.
pub fn basis(
    lender: &Record,
    borrower: &Record,
    ledger: &Ledger,
) -> Result<Vec<(String, Digest)>, Problems> {
    Ok(vec![
        (
            format!("record:{}", lender.id),
            pigeon_spaces::digest(lender)?,
        ),
        (
            format!("record:{}", borrower.id),
            pigeon_spaces::digest(borrower)?,
        ),
        (format!("names:{}", lender.id), ledger.digest()?),
    ])
}

/// Every problem with `offer` from `lender` to `borrower`, but the name's.
fn check_offer(
    lender: &Record,
    borrower: &Record,
    offer: &Offer,
    today: Day,
) -> (Option<String>, Problems) {
    let mut out = Problems::new();
    if borrower.id == lender.id {
        out.push(err(
            codes::PEER,
            "borrower",
            "a space does not lend a name to itself",
        ));
    } else if let Some((_, platform)) = borrower.id.split_once('@') {
        // Across platforms a lent name would be served by another platform's Worker, which
        // this platform's forwarding cannot reach: refused even when the home space trusts
        // that platform (open question 10).
        let why = if lender.trusts(platform).is_some() {
            "even trusted, another platform is not lent names"
        } else {
            "another platform is not lent names"
        };
        out.push(
            err(
                codes::PEER,
                "borrower",
                format!("`{}` is a space on {platform}: {why}", borrower.id),
            )
            .with("platform", platform),
        );
    } else if !valid_space_id(&borrower.id) {
        out.push(err(
            codes::PEER,
            "borrower",
            format!("`{}` is not a space of this platform", borrower.id),
        ));
    }
    let zone = offer
        .zone
        .clone()
        .or_else(|| lender.primary_zone().map(str::to_owned))
        .map(|z| z.to_ascii_lowercase());
    match &zone {
        None => out.push(err(
            codes::ZONE,
            "zone",
            "the space has no zone to lend a name of",
        )),
        Some(z)
            if lender
                .borrow
                .iter()
                .any(|b| pigeon_web_routes::names::in_zone(z, &b.name.to_ascii_lowercase())) =>
        {
            out.push(err(
                codes::ONWARD,
                "zone",
                format!("{z} is a borrowed name: it is never lent onward"),
            ));
        }
        Some(z) if !lender.zones.iter().any(|x| x.name.eq_ignore_ascii_case(z)) => out.push(err(
            codes::ZONE,
            "zone",
            format!("{z} is not one of the space's own zones"),
        )),
        Some(_) => {}
    }
    if offer.uses.is_empty() {
        out.push(err(
            codes::USE,
            "for",
            "a lease says what the borrower may serve: site, console",
        ));
    }
    for (i, u) in offer.uses.iter().enumerate() {
        let at = format!("for.{i}");
        if *u == Use::Mail {
            out.push(err(
                codes::USE,
                &at,
                "mail is not lent yet: it needs MX records in the lender's zone",
            ));
        } else if offer.uses[..i].contains(u) {
            out.push(err(
                codes::USE,
                &at,
                format!("`{}` is listed twice", use_word(*u)),
            ));
        }
    }
    if let Some(u) = offer.until
        && u <= today
    {
        out.push(err(
            codes::UNTIL,
            "until",
            format!("{u} is not after today, {today}"),
        ));
    }
    (zone, out)
}

/// The lease `replaces` names, checked: a whole lease from `lender` to `borrower`. A lease to
/// any other space is a transfer, refused.
fn replaced(lender: &Record, borrower: &Record, host: &str) -> Result<Lease, Problems> {
    let host = host.to_ascii_lowercase();
    let found = leases_of(lender, std::slice::from_ref(borrower))
        .into_iter()
        .find(|(l, _)| l.host() == host);
    match found {
        Some((l, true)) if l.borrower == borrower.id => Ok(l),
        Some((l, _)) if l.borrower != borrower.id => Err(Problems::one(err(
            codes::TRANSFER,
            "replaces",
            format!("{host} is lent to another space; a name is never passed on"),
        ))),
        _ => Err(Problems::one(err(
            codes::UNKNOWN,
            "replaces",
            format!("{host} is no lease of {} to {}", lender.id, borrower.id),
        ))),
    }
}

/// Proposes a lease of a new name in `offer.zone` from `lender` to `borrower`: checks the
/// offer, generates the name from the env, and answers the one `spaces.names.lease` subject,
/// in the lender's space, with the borrower as its `peer` and both records and the ledger as
/// its basis. `extra` are labels reserved in that zone beyond the usual (the platform's, in
/// its own zone).
pub fn propose(
    env: &Env,
    lender: &Record,
    borrower: &Record,
    ledger: &Ledger,
    offer: &Offer,
    extra: &[String],
    words: &Words,
) -> Result<Proposed, Problems> {
    let today = env.day_utc();
    let (zone, mut out) = check_offer(lender, borrower, offer, today);
    let replaces = match &offer.replaces {
        Some(h) => match replaced(lender, borrower, h) {
            Ok(l) => Some(l.host()),
            Err(p) => {
                out.extend(p);
                None
            }
        },
        None => None,
    };
    let Some(zone) = zone else {
        return Err(out);
    };
    out.check()?;
    let taken = Taken::of(&zone, lender, ledger, extra, today);
    let name = generate(env, &taken, words)?;
    let mut uses = offer.uses.clone();
    uses.sort();
    let lease = Lease {
        name,
        zone,
        lender: lender.id.clone(),
        borrower: borrower.id.clone(),
        uses,
        until: offer.until,
    };
    let terms = lease.terms();
    let change = LeaseChange {
        peer: borrower.id.clone(),
        lease: lease.clone(),
        terms: terms.clone(),
        replaces,
    };
    let mut subject = Subject::typed(Address::new(lender.id.as_str(), NAME, "lease"), &change)?;
    for (what, d) in basis(lender, borrower, ledger)? {
        subject = subject.observed(what, d.to_string());
    }
    Ok(Proposed {
        lease,
        terms,
        subject,
    })
}

/// The records and ledger after an approved lease: the lender's `[[lend]]` and the borrower's
/// `[[borrow]]` added (and, for a rename, the old rows gone and the old name aside from
/// `today`). The name is checked again: it must still be free.
pub fn grant(
    change: &LeaseChange,
    lender: &Record,
    borrower: &Record,
    ledger: &Ledger,
    extra: &[String],
    today: Day,
) -> Result<(Record, Record, Ledger), Problems> {
    let lease = &change.lease;
    if lease.lender != lender.id || lease.borrower != borrower.id || change.peer != borrower.id {
        return Err(Problems::one(err(
            codes::PEER,
            "lease",
            "the lease names other spaces than the records given",
        )));
    }
    let mut lender = lender.clone();
    let mut borrower = borrower.clone();
    let mut ledger = ledger.clone();
    if let Some(old) = &change.replaces {
        let old = replaced(&lender, &borrower, old)?;
        remove(&mut lender, &mut borrower, &old);
        ledger.put_aside(&old.host(), today);
    }
    let taken = Taken::of(&lease.zone, &lender, &ledger, extra, today);
    check(&lease.name, &taken)?;
    let primary = lender.primary_zone().map(str::to_owned);
    lender.lend.push(lease.lend_row(primary.as_deref()));
    borrower.borrow.push(lease.borrow_row());
    Ok((lender, borrower, ledger))
}

fn remove(lender: &mut Record, borrower: &mut Record, lease: &Lease) {
    let host = lease.host();
    let primary = lender.primary_zone().map(str::to_owned);
    lender.lend.retain(|l| {
        let zone = l.zone.as_deref().or(primary.as_deref()).unwrap_or_default();
        !(l.name.eq_ignore_ascii_case(&lease.name) && zone.eq_ignore_ascii_case(&lease.zone))
    });
    borrower
        .borrow
        .retain(|b| !(b.name.eq_ignore_ascii_case(&host) && b.from == lease.lender));
}

/// The lease of `host` between `lender` and `borrower`, for `asker`, a party; else
/// `spaces.names.unknown`.
fn party_lease(
    asker: &str,
    host: &str,
    lender: &Record,
    borrower: &Record,
) -> Result<Lease, Problems> {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    leases_of(lender, std::slice::from_ref(borrower))
        .into_iter()
        .map(|(l, _)| l)
        .find(|l| l.host() == host && l.borrower == borrower.id && l.party(asker))
        .ok_or_else(|| unknown(&host))
}

/// How a lease ends early.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Ending {
    /// The lender ends it.
    End,
    /// The borrower releases it.
    Release,
}

/// Proposes ending the lease of `host`: `end` in the lender's space when `asker` is the
/// lender, `release` in the borrower's when it is the borrower. One passkey: it only narrows,
/// so the subject names no peer. Anyone else gets `spaces.names.unknown`; a party asking for
/// the other's ending gets `spaces.names.party`.
pub fn propose_end(
    ending: Ending,
    asker: &str,
    host: &str,
    lender: &Record,
    borrower: &Record,
) -> Result<Subject, Problems> {
    let lease = party_lease(asker, host, lender, borrower)?;
    let (space, record) = match ending {
        Ending::End => (&lease.lender, lender),
        Ending::Release => (&lease.borrower, borrower),
    };
    if asker != space {
        return Err(Problems::one(err(
            codes::PARTY,
            "asker",
            match ending {
                Ending::End => "the lender ends a lease; the borrower releases it",
                Ending::Release => "the borrower releases a lease; the lender ends it",
            },
        )));
    }
    let tool = match ending {
        Ending::End => "end",
        Ending::Release => "release",
    };
    Ok(Subject::new(
        Address::new(space.as_str(), NAME, tool),
        json!({ "host": lease.host() }),
    )
    .observed(
        format!("record:{}", record.id),
        pigeon_spaces::digest(record)?.to_string(),
    ))
}

/// The records and ledger once the lease of `host` has ended (ended, released or expired):
/// both rows gone, the name aside from `returned`.
pub fn finish(
    host: &str,
    lender: &Record,
    borrower: &Record,
    ledger: &Ledger,
    returned: Day,
) -> Result<(Record, Record, Ledger), Problems> {
    let lease = party_lease(&lender.id, host, lender, borrower)?;
    let mut lender = lender.clone();
    let mut borrower = borrower.clone();
    let mut ledger = ledger.clone();
    remove(&mut lender, &mut borrower, &lease);
    ledger.put_aside(&lease.host(), returned);
    Ok((lender, borrower, ledger))
}

/// The leases of `lender` that have expired by `today`, each with the day it ended: what the
/// host [`finish`]es without a new approval, the name aside from its `until`.
pub fn expired(lender: &Record, today: Day) -> Vec<(Lease, Day)> {
    leases_of(lender, &[])
        .into_iter()
        .filter_map(|(l, _)| match l.until {
            Some(u) if today >= u => Some((l, u)),
            _ => None,
        })
        .collect()
}

/// Problems with a change of a record's leases outside a lease approval (`spaces.set`):
/// a lent name moved to another space (`spaces.names.transfer`), and a borrowed name lent
/// onward (`spaces.names.onward`).
pub fn check_change(current: Option<&Record>, next: &Record) -> Problems {
    let mut out = Problems::new();
    let primary = |r: &Record, l: &Lend| {
        l.zone
            .as_deref()
            .or(r.primary_zone())
            .map(|z| format!("{}.{}", l.name, z).to_ascii_lowercase())
    };
    if let Some(cur) = current {
        for (i, l) in next.lend.iter().enumerate() {
            let host = primary(next, l);
            let before = cur
                .lend
                .iter()
                .find(|c| primary(cur, c) == host && host.is_some());
            if let Some(b) = before
                && b.to != l.to
            {
                out.push(err(
                    codes::TRANSFER,
                    &format!("lend.{i}.to"),
                    format!(
                        "{} is lent to {}; a lent name never moves to another space",
                        host.unwrap_or_default(),
                        b.to
                    ),
                ));
            }
        }
    }
    for (i, l) in next.lend.iter().enumerate() {
        let host = primary(next, l).unwrap_or_default();
        let zone = l.zone.as_deref().map(str::to_ascii_lowercase);
        let onward = next.borrow.iter().any(|b| {
            let b = b.name.to_ascii_lowercase();
            zone.as_deref()
                .is_some_and(|z| pigeon_web_routes::names::in_zone(z, &b))
                || first_label(&host, &b).is_some()
        });
        if onward {
            out.push(err(
                codes::ONWARD,
                &format!("lend.{i}"),
                format!("{host} is under a borrowed name: it is never lent onward"),
            ));
        }
    }
    out
}
