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
use pigeon_spaces::record::{LENT_MAIL_LOCAL, MAX_MAIL_DOMAINS};
use pigeon_spaces::{Account, Borrow, Lend, Record};
use pigeon_web_routes::{Face, Use};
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
    /// What the name shows, as the borrower's `[[borrow]]` says: the gate (the default), which
    /// the lender answers exactly as for a name never given, or the site.
    #[serde(default, skip_serializing_if = "Face::is_gate")]
    pub face: Face,
    /// The day it ends at the start of; none, until ended or released.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until: Option<Day>,
}

impl Lease {
    /// Whether it is lent for mail.
    pub fn mail(&self) -> bool {
        self.uses.contains(&Use::Mail)
    }

    /// The one address it receives mail at, when lent for mail: `mail@rough-pear.example.test`.
    pub fn mail_address(&self) -> Option<String> {
        self.mail()
            .then(|| format!("{LENT_MAIL_LOCAL}@{}", self.host()))
    }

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
            face: match self.face {
                Face::Gate => pigeon_spaces::Face::Gate,
                Face::Site => pigeon_spaces::Face::Site,
            },
            registry: None,
            delegate: Vec::new(),
        }
    }

    /// The borrower's row.
    pub fn borrow_row(&self) -> Borrow {
        Borrow {
            name: self.host(),
            from: self.lender.clone(),
            face: match self.face {
                Face::Gate => pigeon_spaces::Face::Gate,
                Face::Site => pigeon_spaces::Face::Site,
            },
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
            if self.mail() {
                format!(
                    "{host} serves at its own name only: no names under it, and it is never lent \
                     onward or passed to another space."
                )
            } else {
                format!(
                    "{host} serves at its own name only: no names under it, no mail, and it is \
                     never lent onward or passed to another space."
                )
            },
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
        if self.mail() {
            out.push(format!(
                "Mail to {} reaches {} through {}'s Email Routing and Worker, which can see it; \
                 {host} gets its own MX, SPF and DKIM records in {}, so a guess at the name can \
                 find it.",
                self.mail_address().unwrap_or_default(),
                self.borrower,
                self.lender,
                self.zone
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
/// records; a lease whose borrower is not among them is a half. The lender's own lease
/// ([`Lend::own_lease`]) has no other half: it is whole by itself.
pub fn leases_of(lender: &Record, borrowers: &[Record]) -> Vec<(Lease, bool)> {
    rows_of(lender, borrowers)
        .into_iter()
        .map(|(l, whole, _)| (l, whole))
        .collect()
}

/// [`leases_of`], each with the `[[lend]]` row it is read from.
pub(crate) fn rows_of<'a>(
    lender: &'a Record,
    borrowers: &[Record],
) -> Vec<(Lease, bool, &'a Lend)> {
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
                face: match l.face {
                    pigeon_spaces::Face::Gate => Face::Gate,
                    pigeon_spaces::Face::Site => Face::Site,
                },
                until: l
                    .until
                    .as_deref()
                    .and_then(|d| pigeon_kit::env::parse_date(d).ok()),
            };
            let host = lease.host();
            let half = borrowers
                .iter()
                .filter(|b| b.id == lease.borrower)
                .flat_map(|b| b.borrow.iter())
                .find(|x| x.name.eq_ignore_ascii_case(&host) && x.from == lender.id);
            // The lease carries the face; a borrower's row that says another is not its half.
            let whole = l.own_lease(&lender.id) || half.is_some_and(|x| x.face == l.face);
            Some((lease, whole, l))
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

/// Every problem with `offer` from `lender` to `borrower` (none: a space made for the name),
/// but the name's.
fn check_offer(
    lender: &Record,
    borrower: Option<&str>,
    offer: &Offer,
    today: Day,
) -> (Option<String>, Problems) {
    let mut out = Problems::new();
    let Some(borrower) = borrower else {
        let zone = check_terms(lender, offer, today, &mut out);
        return (zone, out);
    };
    if borrower == lender.id {
        out.push(err(
            codes::PEER,
            "borrower",
            "a space does not lend a name to itself",
        ));
    } else if let Some((_, platform)) = borrower.split_once('@') {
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
                format!("`{borrower}` is a space on {platform}: {why}"),
            )
            .with("platform", platform),
        );
    } else if !valid_space_id(borrower) {
        out.push(err(
            codes::PEER,
            "borrower",
            format!("`{borrower}` is not a space of this platform"),
        ));
    }
    let zone = check_terms(lender, offer, today, &mut out);
    (zone, out)
}

/// The offer's zone, use, addresses and end day, checked.
fn check_terms(lender: &Record, offer: &Offer, today: Day, out: &mut Problems) -> Option<String> {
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
            "a lease says what the borrower may serve: site, console, mail",
        ));
    }
    for (i, u) in offer.uses.iter().enumerate() {
        let at = format!("for.{i}");
        if offer.uses[..i].contains(u) {
            out.push(err(
                codes::USE,
                &at,
                format!("`{}` is listed twice", use_word(*u)),
            ));
        }
    }
    check_mail(lender, zone.as_deref(), offer, out);
    if let Some(u) = offer.until
        && u <= today
    {
        out.push(err(
            codes::UNTIL,
            "until",
            format!("{u} is not after today, {today}"),
        ));
    }
    zone
}

/// Mail on a lent name (one address, `mail@<name>.<zone>`): room in the zone, which holds at
/// most [`MAX_MAIL_DOMAINS`] mail domains, its apex included when the lender receives mail
/// there.
fn check_mail(lender: &Record, zone: Option<&str>, offer: &Offer, out: &mut Problems) {
    if !offer.uses.contains(&Use::Mail) {
        return;
    }
    if let Some(z) = zone {
        let held = lender.mail_domains(z);
        if held + 1 > MAX_MAIL_DOMAINS {
            out.push(
                err(
                    codes::MAIL,
                    "for",
                    format!(
                        "{z} holds {held} mail domains, its apex included; a zone holds at most \
                         {MAX_MAIL_DOMAINS}"
                    ),
                )
                .with("zone", z),
            );
        }
    }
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
    let (zone, mut out) = check_offer(lender, Some(&borrower.id), offer, today);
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
    let lease = lease_of(name, zone, &lender.id, &borrower.id, offer);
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

fn lease_of(name: String, zone: String, lender: &str, borrower: &str, offer: &Offer) -> Lease {
    let mut uses = offer.uses.clone();
    uses.sort();
    Lease {
        name,
        zone,
        lender: lender.to_owned(),
        borrower: borrower.to_owned(),
        uses,
        face: Face::Gate,
        until: offer.until,
    }
}

/// The two rows of a new name lent by a zone lender under a registry (plan.md L, "A new
/// name"): the registry's registration, which holds the label and serves nothing itself
/// (`for = []`) and delegates it to the zone lender under `zone` for `uses`; and the zone
/// lender's own `[[lend]]`, which names the registry. Each goes in its own space's proposal;
/// the registry's applies first and checks the label against its [`Taken`] again.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pair {
    /// The registry's row (its primary zone).
    pub registration: Lend,
    /// The zone lender's row.
    pub lend: Lend,
}

/// The [`Pair`] for `label`, lent by `lender` under `zone` to `to` for `uses`, registered by
/// `registry`. The label is one the caller generated or checked against the zone lender's
/// [`Taken`] [`with_registry`](Taken::with_registry). `to` is another space, or the
/// lender's own id when the label is that id (its own lease); any other lend to itself is
/// refused.
pub fn register_pair(
    lender: &Record,
    registry: &str,
    label: &str,
    zone: &str,
    to: &str,
    uses: &[Use],
    face: Face,
) -> Result<Pair, Problems> {
    let mut out = Problems::new();
    let label = label.to_ascii_lowercase();
    let zone = zone.trim_end_matches('.').to_ascii_lowercase();
    if !crate::generate::well_formed(&label) {
        out.push(err(
            codes::LABEL,
            "name",
            format!("`{label}` is not one lowercase DNS label"),
        ));
    }
    if registry.eq_ignore_ascii_case(&lender.id) || !valid_space_id(registry) {
        out.push(err(
            codes::PEER,
            "registry",
            format!("`{registry}` is not another space of this platform"),
        ));
    }
    if to.eq_ignore_ascii_case(&lender.id) {
        if !label.eq_ignore_ascii_case(&lender.id) {
            out.push(err(
                codes::PEER,
                "to",
                "a space lends itself only its own id, under a registry",
            ));
        }
    } else if !valid_space_id(to) {
        out.push(err(
            codes::PEER,
            "to",
            format!("`{to}` is not a space of this platform"),
        ));
    }
    let offer = Offer {
        zone: Some(zone.clone()),
        uses: uses.to_vec(),
        until: None,
        replaces: None,
    };
    check_terms(lender, &offer, Day::from_ymd(1970, 1, 1), &mut out);
    out.check()?;
    let mut uses = uses.to_vec();
    uses.sort();
    let words: Vec<String> = uses.iter().map(|u| use_word(*u).to_owned()).collect();
    let lend_face = match face {
        Face::Gate => pigeon_spaces::Face::Gate,
        Face::Site => pigeon_spaces::Face::Site,
    };
    let registration = Lend {
        name: label.clone(),
        zone: None,
        to: to.to_owned(),
        uses: Vec::new(),
        until: None,
        face: pigeon_spaces::Face::Gate,
        registry: None,
        delegate: vec![pigeon_spaces::record::Delegate {
            lender: lender.id.clone(),
            zone: zone.clone(),
            uses: words.clone(),
        }],
    };
    let lend = Lend {
        name: label,
        zone: (lender.primary_zone() != Some(zone.as_str())).then_some(zone),
        to: to.to_owned(),
        uses: words,
        until: None,
        face: lend_face,
        registry: Some(registry.to_owned()),
        delegate: Vec::new(),
    };
    Ok(Pair { registration, lend })
}

/// What a new space named by a lent name holds besides its id and the name: its title and
/// account (linked: a space of its own account, never the home space).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewSpace {
    pub title: String,
    pub account: Account,
    /// What the name shows: the gate (the default) or the site.
    #[serde(default, skip_serializing_if = "Face::is_gate")]
    pub face: Face,
}

/// A space created for a lent name: the lease, its card's words, both records after the grant
/// (the lender's `[[lend]]`; the new space's record, its id the name, with its `[[borrow]]`),
/// and the one subject the lender's owner approves (`<lender>:spaces.names:create`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Created {
    pub lease: Lease,
    pub terms: Vec<String>,
    pub lender: Record,
    pub borrower: Record,
    pub subject: Subject,
}

/// What the `create` subject carries: the lease, its card's words and the new space's record.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateChange {
    pub lease: Lease,
    pub terms: Vec<String>,
    pub borrower: Record,
}

/// Creates a space whose id is a lent name, in one step with its lease: checks the offer,
/// generates a name in `offer.zone` (the lender's primary when unset) that is free there and
/// is no space's id (`ids`, the platform's spaces), and writes the lender's `[[lend]]` and the
/// new record (`id` the name, `[[borrow]]` the name). The new space owns no zone: its only
/// zone is the borrowed name, which `web.routes` plans as its primary until it adds one of its
/// own; its id never changes then. `extra` are labels reserved in that zone beyond the usual.
#[allow(clippy::too_many_arguments)]
pub fn create(
    env: &Env,
    lender: &Record,
    space: &NewSpace,
    ledger: &Ledger,
    offer: &Offer,
    extra: &[String],
    ids: &[String],
    words: &Words,
) -> Result<Created, Problems> {
    let today = env.day_utc();
    let (zone, mut out) = check_offer(lender, None, offer, today);
    if offer.replaces.is_some() {
        out.push(err(
            codes::TRANSFER,
            "replaces",
            "a new space takes a new name; a lent name never moves to another space",
        ));
    }
    if !matches!(space.account, Account::Linked { .. }) {
        out.push(err(
            codes::PEER,
            "space.account",
            "a space named by a lent name lives in an account of its own (linked)",
        ));
    }
    let Some(zone) = zone else {
        return Err(out);
    };
    out.check()?;
    let mut reserved = extra.to_vec();
    reserved.extend(ids.iter().map(|i| i.to_ascii_lowercase()));
    let taken = Taken::of(&zone, lender, ledger, &reserved, today);
    let name = generate(env, &taken, words)?;
    let mut lease = lease_of(name.clone(), zone, &lender.id, &name, offer);
    lease.face = space.face;
    let mut borrower = Record::new(name, space.title.clone(), space.account.clone());
    borrower.borrow.push(lease.borrow_row());
    let mut next = lender.clone();
    let primary = next.primary_zone().map(str::to_owned);
    next.lend.push(lease.lend_row(primary.as_deref()));
    let terms = lease.terms();
    let change = CreateChange {
        lease: lease.clone(),
        terms: terms.clone(),
        borrower: borrower.clone(),
    };
    let subject = Subject::typed(Address::new(lender.id.as_str(), NAME, "create"), &change)?
        .observed(
            format!("record:{}", lender.id),
            pigeon_spaces::digest(lender)?.to_string(),
        )
        .observed(format!("names:{}", lender.id), ledger.digest()?.to_string());
    Ok(Created {
        lease,
        terms,
        lender: next,
        borrower,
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
    if lender.id == borrower.id {
        return Err(Problems::one(err(
            codes::PEER,
            "lease",
            "a space does not lend a name to itself: its own name is a registry's to delegate",
        )));
    }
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
