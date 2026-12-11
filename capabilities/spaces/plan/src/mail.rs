//! Mail in a space's plan (design.md, "A space's life": DNS is reviewed before mail).
//!
//! The record turns mail on with the `email.receive` capability, whose options this crate reads
//! as data, as that crate reads them: `domain` (default: the space's primary zone),
//! `addresses`, `catch_all` (on unless set), `forward_to` and `forward_scope` (`listed` or
//! `all`); and `domains`, each of the space's own zones that receives mail with what it sets of
//! its own (each unset value the top level's). Without `domains`, mail is received on the one
//! `domain` (or a name lent to the space for mail); with it, on exactly those zones, the
//! primary first ([`wanted`]: one [`Mail`] each). For each domain:
//!
//! - **Review the zone's mail DNS** first: a live MX that is not the provider's, or an SPF or
//!   DKIM record of the same name with other content than the provider needs, stops the plan.
//!   Nothing is overwritten.
//! - **Email Routing on** for the zone: the provider then writes its MX, SPF and DKIM records,
//!   which the step lists and observes. On already, with every record there: adopted.
//! - **The rules**: with `catch_all`, the zone's catch-all to the Worker that receives mail
//!   (the space's, or `email.receive`'s own); without it, one literal rule per address.
//! - **The forward destinations** (`forward_to`, of every domain, once each: they are the
//!   account's): added, then a notice until each is verified.
//! - What the ledger holds and the record no longer wants (a rule, a zone dropped from
//!   `domains` with its rules, a destination no domain forwards to) is removed, a step the
//!   person approves; a zone's Email Routing stays on and its records stay. A name lent for
//!   mail that is no longer has its Email Routing turned off, which removes the MX and SPF the
//!   provider wrote there (plan.md L, step 8).
//!
//! A conflict in one zone's mail DNS stops that zone's Email Routing, not another's.

use pigeon_kit::declare::Placement;
use pigeon_kit::{Problem, Problems};
use pigeon_spaces::Record;
use pigeon_spaces_catalogue::{Resolved, own_worker_name};
use pigeon_spaces_names::{Limits, MailName};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};

use crate::account::{Account, Ledger, SeenDns};
use crate::codes;
use crate::step::{Held, Step};

/// The component that receives mail.
pub const RECEIVE: &str = "email.receive";

/// The provider's Email Routing MX hosts end with this.
pub const PROVIDER_MX: &str = ".mx.cloudflare.net";

/// Which received mail is forwarded.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    /// Only the listed addresses' mail.
    #[default]
    Listed,
    /// Everything received.
    All,
}

/// `email.receive`'s options as the record gives them (unknown keys are that crate's).
#[derive(Clone, Debug, Deserialize)]
#[serde(default)]
struct Options {
    domain: Option<String>,
    addresses: Vec<String>,
    /// On unless set: `email.receive`'s default.
    catch_all: bool,
    forward_to: Option<String>,
    forward_scope: Scope,
    /// Each zone that receives mail, by name, with what it sets of its own; unset, the top
    /// level's. Absent or empty: the one `domain`.
    domains: BTreeMap<String, DomainOptions>,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            domain: None,
            addresses: Vec::new(),
            catch_all: true,
            forward_to: None,
            forward_scope: Scope::default(),
            domains: BTreeMap::new(),
        }
    }
}

/// One mail domain's own options (`domains.<name>`): each unset value is the top level's.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct DomainOptions {
    addresses: Option<Vec<String>>,
    catch_all: Option<bool>,
    forward_to: Option<String>,
    forward_scope: Option<Scope>,
}

/// What the record wants of mail, checked.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mail {
    /// The domain mail is received on: one of the space's zones, or a name lent to it for mail.
    pub domain: String,
    /// When `domain` is a name lent to the space: the lender, whose Email Routing receives the
    /// mail and whose Worker hands it over. The space's own plan then makes no Email Routing
    /// step and no rule: those are the lender's, in the lender's account.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lent_by: Option<String>,
    /// The listed local parts, lowercase.
    pub addresses: Vec<String>,
    pub catch_all: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forward_to: Option<String>,
    pub forward_scope: Scope,
}

impl Mail {
    /// What its rules match: `*@domain` for the catch-all, else each `local@domain`; none on a
    /// lent name, whose rules are the lender's.
    pub fn matchers(&self) -> Vec<String> {
        if self.lent_by.is_some() {
            Vec::new()
        } else if self.catch_all {
            vec![format!("*@{}", self.domain)]
        } else {
            self.addresses
                .iter()
                .map(|a| format!("{a}@{}", self.domain))
                .collect()
        }
    }

    /// The forward destinations it needs.
    pub fn destinations(&self) -> Vec<String> {
        self.forward_to.iter().cloned().collect()
    }
}

fn problem(message: impl Into<String>, field: &str) -> Problem {
    Problem::error(codes::MAIL, message).with("field", field)
}

/// Whether `local` can name an address: 1–64 of `a-z 0-9 . _ + -`, not starting or ending with
/// a dot.
pub fn valid_local(local: &str) -> bool {
    !local.is_empty()
        && local.len() <= 64
        && !local.starts_with('.')
        && !local.ends_with('.')
        && local
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "._+-".contains(c))
}

/// Whether `name` is a DNS name of at least two labels.
fn dns_name(name: &str) -> bool {
    let labels: Vec<&str> = name.split('.').collect();
    labels.len() >= 2
        && labels.iter().all(|l| {
            !l.is_empty()
                && l.len() <= 63
                && !l.starts_with('-')
                && !l.ends_with('-')
                && l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        })
}

/// Whether `address` looks like a mailbox the provider can verify as a destination.
pub fn valid_destination(address: &str) -> bool {
    let Some((local, domain)) = address.rsplit_once('@') else {
        return false;
    };
    !local.is_empty()
        && local.len() <= 64
        && !local
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || c == '@')
        && dns_name(&domain.to_ascii_lowercase())
}

/// `email.receive`'s options: the resolved entry's (checked, defaults filled), else the
/// record's selection.
fn options<'a>(
    record: &'a Record,
    resolved: Option<&'a Resolved>,
) -> Option<&'a Map<String, Value>> {
    resolved
        .and_then(|r| r.entry(RECEIVE))
        .map(|e| &e.options)
        .or_else(|| record.selection(RECEIVE).map(|s| &s.options))
}

/// A domain name as the options key it: lowercase, no trailing dot.
fn domain_key(name: &str) -> String {
    name.trim().trim_end_matches('.').to_ascii_lowercase()
}

/// Problems, each once: a top-level value every domain inherits is refused once, not per
/// domain.
#[derive(Default)]
struct Found {
    problems: Problems,
    seen: BTreeSet<(String, String, Option<usize>)>,
}

impl Found {
    fn push(&mut self, message: String, field: &str, index: Option<usize>) {
        if self.seen.insert((field.to_owned(), message.clone(), index)) {
            let p = problem(message, field);
            self.problems
                .push(index.map_or(p.clone(), |i| p.with("index", i)));
        }
    }
}

/// One domain's settings, each with the field it was read from (`addresses`, or
/// `domains.<name>.addresses` when the domain sets its own).
struct Wants<'a> {
    domain: String,
    lent_by: Option<String>,
    addresses: (&'a [String], String),
    catch_all: (bool, String),
    forward_to: (Option<&'a str>, String),
    forward_scope: Scope,
}

/// One domain's mail, checked: its addresses, that something receives its mail, its forward
/// destination. Returned with the field its destination was read from.
fn one(w: Wants<'_>, found: &mut Found) -> (Mail, String) {
    let (raw, addresses_field) = w.addresses;
    let mut addresses = Vec::new();
    for (i, a) in raw.iter().enumerate() {
        let a = a.to_ascii_lowercase();
        if !valid_local(&a) {
            found.push(
                format!("\"{a}\" is not an address's local part"),
                &addresses_field,
                Some(i),
            );
        } else if !addresses.contains(&a) {
            addresses.push(a);
        }
    }
    addresses.sort();
    let (catch_all, catch_all_field) = w.catch_all;
    if w.lent_by.is_some() {
        // A lent name receives at one address, `mail@`, whatever is listed.
        addresses = vec![pigeon_spaces::record::LENT_MAIL_LOCAL.to_owned()];
    } else if !catch_all && raw.is_empty() {
        // Said where the domain sets either of its own, else at the top level's addresses.
        let field = if addresses_field.starts_with("domains.") {
            addresses_field.as_str()
        } else {
            catch_all_field.as_str()
        };
        found.push(
            "mail is on but nothing receives it: list an address or turn the catch-all on".into(),
            field,
            None,
        );
    }
    let (forward_to, forward_field) = w.forward_to;
    let forward_to = forward_to.map(|t| t.trim().to_ascii_lowercase());
    if let Some(t) = &forward_to
        && !valid_destination(t)
    {
        found.push(
            format!("\"{t}\" is not a forward destination address"),
            &forward_field,
            None,
        );
    }
    let mail = Mail {
        domain: w.domain,
        lent_by: w.lent_by,
        addresses,
        catch_all,
        forward_to,
        forward_scope: w.forward_scope,
    };
    (mail, forward_field)
}

/// What `record` wants of mail: one [`Mail`] per domain it receives mail on, the primary zone
/// first, then by name; none when it does not turn `email.receive` on. `spaces.plan.mail` when
/// its options do not hold: a domain that is not one of its zones nor a name lent to it for
/// mail, a `domains` key that is not one of its own zones, `domain` beside `domains`, an
/// address or destination that is not one, a destination on one of its mail domains (it would
/// loop), a domain where nothing would receive mail. `lent` are its borrowed names' limits:
/// with no zone of its own and no `domains`, mail is received on the first name lent to it for
/// mail.
pub fn wanted(
    record: &Record,
    resolved: Option<&Resolved>,
    lent: &[Limits],
) -> Result<Vec<Mail>, Problems> {
    let Some(raw) = options(record, resolved) else {
        return Ok(Vec::new());
    };
    let o: Options = serde_json::from_value(Value::Object(raw.clone())).map_err(|e| {
        Problems::one(problem(
            format!("{RECEIVE}'s options do not read: {e}"),
            "options",
        ))
    })?;
    let mut found = Found::default();
    let mut mails: Vec<(Mail, String)> = Vec::new();
    let top = |key: &str| key.to_owned();
    if o.domains.is_empty() {
        // One domain: `domain`, else the primary zone, else the first name lent for mail.
        let first_lent = lent.iter().find(|l| l.mail).map(|l| l.host.as_str());
        let mut lent_by = None;
        let domain = match o.domain.as_deref().or(record.primary_zone()).or(first_lent) {
            None => {
                found.push(
                    "mail needs a domain, and the space has no zone".into(),
                    "domain",
                    None,
                );
                String::new()
            }
            Some(d) => {
                let d = domain_key(d);
                if let Some(l) = lent.iter().find(|l| l.host == d) {
                    if l.mail {
                        lent_by = Some(l.lender.clone());
                    } else {
                        found.push(
                            format!("{d} is lent to the space, but not for mail"),
                            "domain",
                            None,
                        );
                    }
                } else if !record.zones.iter().any(|z| z.name.eq_ignore_ascii_case(&d)) {
                    found.push(
                        format!("mail's domain {d} is not one of the space's zones"),
                        "domain",
                        None,
                    );
                }
                d
            }
        };
        mails.push(one(
            Wants {
                domain,
                lent_by,
                addresses: (&o.addresses, top("addresses")),
                catch_all: (o.catch_all, top("catch_all")),
                forward_to: (o.forward_to.as_deref(), top("forward_to")),
                forward_scope: o.forward_scope,
            },
            &mut found,
        ));
    } else {
        if o.domain.is_some() {
            found.push(
                "give either `domain` or `domains`, not both".into(),
                "domain",
                None,
            );
        }
        let mut names: BTreeSet<String> = BTreeSet::new();
        for (key, d) in &o.domains {
            let name = domain_key(key);
            let at = format!("domains.{name}");
            if !names.insert(name.clone()) {
                found.push(format!("{name} is given twice in `domains`"), &at, None);
                continue;
            }
            if !record.zones.iter().any(|z| domain_key(&z.name) == name) {
                let why = if lent.iter().any(|l| l.host == name) || record.borrows(&name) {
                    "a name lent to the space receives its mail through the lender's handover"
                } else {
                    "mail is received on the space's own zones"
                };
                found.push(
                    format!("{name} is not one of the space's own zones: {why}"),
                    &at,
                    None,
                );
                continue;
            }
            let field = |key: &str, own: bool| {
                if own { format!("{at}.{key}") } else { top(key) }
            };
            mails.push(one(
                Wants {
                    domain: name.clone(),
                    lent_by: None,
                    addresses: (
                        d.addresses.as_deref().unwrap_or(&o.addresses),
                        field("addresses", d.addresses.is_some()),
                    ),
                    catch_all: (
                        d.catch_all.unwrap_or(o.catch_all),
                        field("catch_all", d.catch_all.is_some()),
                    ),
                    forward_to: (
                        d.forward_to.as_deref().or(o.forward_to.as_deref()),
                        field("forward_to", d.forward_to.is_some()),
                    ),
                    forward_scope: d.forward_scope.unwrap_or(o.forward_scope),
                },
                &mut found,
            ));
        }
        // The primary zone first, then by name (the map's order).
        let primary = record.primary_zone().map(domain_key);
        mails.sort_by_key(|(m, _)| Some(&m.domain) != primary.as_ref());
    }
    // A destination on any of the space's mail domains comes back to it.
    let domains: Vec<String> = mails.iter().map(|(m, _)| m.domain.clone()).collect();
    for (m, field) in &mails {
        let Some(to) = m.forward_to.as_deref().and_then(|t| t.rsplit_once('@')) else {
            continue;
        };
        let to = to.1;
        if to == m.domain {
            found.push(
                format!(
                    "forwarding mail of {0} to an address of {0} would loop",
                    m.domain
                ),
                field,
                None,
            );
        } else if domains.iter().any(|d| d == to) {
            found.push(
                format!(
                    "forwarding mail of {} to an address of {to} would loop: the space receives \
                     {to}'s mail too",
                    m.domain
                ),
                field,
                None,
            );
        }
    }
    found.problems.check()?;
    Ok(mails.into_iter().map(|(m, _)| m).collect())
}

/// What `mail` (as [`wanted`] gives it) refuses nothing with but is worth saying, as warnings:
/// a forward destination at `mail@` one of the space's borrowed names comes back to the space
/// by the lender's handover, so each message forwarded there is stored twice.
pub fn notes(record: &Record, mail: &[Mail]) -> Problems {
    let mut out = Problems::new();
    let mut said: Vec<&str> = Vec::new();
    for m in mail {
        let Some(to) = m.forward_to.as_deref() else {
            continue;
        };
        let Some((local, host)) = to.rsplit_once('@') else {
            continue;
        };
        let borrowed = record.borrow.iter().any(|b| domain_key(&b.name) == host);
        if !borrowed
            || local != pigeon_spaces::record::LENT_MAIL_LOCAL
            || mail.iter().any(|m| m.domain == host)
            || said.contains(&to)
        {
            continue;
        }
        said.push(to);
        out.push(
            Problem::warning(
                codes::MAIL,
                format!(
                    "forwarding mail of {} to {to}: {host} is a name the space borrows, so the \
                     lender hands that mail back to this space, and it is stored twice",
                    m.domain
                ),
            )
            .with("field", "forward_to"),
        );
    }
    out
}

/// The Worker that receives mail: `email.receive`'s own when it is placed in one, else the
/// space's.
pub fn receiver(
    record: &Record,
    resolved: &Resolved,
    space_worker: Option<&str>,
) -> Option<String> {
    match resolved.entry(RECEIVE) {
        Some(e) if e.placement == Placement::OwnWorker => Some(
            e.worker
                .clone()
                .unwrap_or_else(|| own_worker_name(&record.id, RECEIVE)),
        ),
        _ => space_worker.map(str::to_owned),
    }
}

/// Whether mail runs in the space's own Worker (so it must be uploaded even with no site).
pub fn inline(resolved: &Resolved) -> bool {
    resolved
        .entry(RECEIVE)
        .is_none_or(|e| e.placement != Placement::OwnWorker)
}

fn norm(s: &str) -> String {
    s.trim()
        .trim_matches('"')
        .trim_end_matches('.')
        .to_ascii_lowercase()
}

/// Whether `d` is one of `zone`'s mail records: an MX or an SPF at its apex, or a DKIM key.
pub fn is_mail_record(zone: &str, d: &SeenDns) -> bool {
    let name = norm(&d.name);
    let zone = norm(zone);
    let kind = d.kind.to_ascii_uppercase();
    (name == zone && (kind == "MX" || (kind == "TXT" && is_spf(d))))
        || name.ends_with(&format!("._domainkey.{zone}"))
}

fn is_spf(d: &SeenDns) -> bool {
    norm(&d.content).starts_with("v=spf1")
}

/// A record in a few stable words: `MX example.test route1.mx…`.
pub fn record_line(d: &SeenDns) -> String {
    format!(
        "{} {} {}",
        d.kind.to_ascii_uppercase(),
        norm(&d.name),
        d.content.trim().trim_matches('"')
    )
}

pub(crate) fn same(a: &SeenDns, b: &SeenDns) -> bool {
    a.kind.eq_ignore_ascii_case(&b.kind)
        && norm(&a.name) == norm(&b.name)
        && norm(&txt_value(&a.content)) == norm(&txt_value(&b.content))
}

/// A TXT record's value as one string: DNS keeps a value over 255 bytes as several quoted
/// strings (`"v=DKIM1; … p=MIIB…" "…AQAB"`), which the provider may give back joined or split.
pub(crate) fn txt_value(content: &str) -> String {
    let t = content.trim();
    if !t.starts_with('"') {
        return t.to_string();
    }
    let mut out = String::new();
    let mut chars = t.chars();
    let mut inside = false;
    while let Some(c) = chars.next() {
        match (inside, c) {
            (false, '"') | (true, '"') => inside = !inside,
            (true, '\\') => {
                if let Some(n) = chars.next() {
                    out.push(n);
                }
            }
            (true, c) => out.push(c),
            (false, _) => {}
        }
    }
    out
}

/// Whether `have` holds the place `want` needs with something else: an MX of the apex, an SPF
/// of the same name, or a DKIM key of the same selector.
fn holds_place(want: &SeenDns, have: &SeenDns) -> bool {
    if !want.kind.eq_ignore_ascii_case(&have.kind) || norm(&want.name) != norm(&have.name) {
        return false;
    }
    match want.kind.to_ascii_uppercase().as_str() {
        "TXT" if is_spf(want) => is_spf(have),
        "TXT" | "CNAME" => norm(&want.name).contains("._domainkey."),
        _ => false,
    }
}

/// The zone's mail DNS, reviewed before mail: each a conflict that stops the plan.
fn review(zone: &str, a: &Account, needs: &[SeenDns]) -> Vec<Step> {
    let mut out = Vec::new();
    let mut foreign: Vec<String> = a
        .mail_dns(zone)
        .into_iter()
        .filter(|d| d.kind.eq_ignore_ascii_case("MX") && !norm(&d.content).ends_with(PROVIDER_MX))
        .map(|d| norm(&d.content))
        .collect();
    foreign.sort();
    if !foreign.is_empty() {
        out.push(Step::Conflict {
            what: "MX".into(),
            name: zone.into(),
            why: format!(
                "a live MX that is not the provider's is there ({}): another provider still \
                 receives this zone's mail; remove it by hand first, if that is what you want",
                foreign.join(", ")
            ),
        });
    }
    for want in needs {
        let beside: Vec<&SeenDns> = a.dns.iter().filter(|h| holds_place(want, h)).collect();
        if !beside.is_empty() && !beside.iter().any(|h| same(want, h)) {
            out.push(Step::Conflict {
                what: format!("{} record", want.kind.to_ascii_uppercase()),
                name: norm(&want.name),
                why: format!(
                    "Email Routing needs \"{}\", and \"{}\" is there: change it by hand, pigeon \
                     never overwrites it",
                    txt_value(&want.content),
                    txt_value(&beside[0].content)
                ),
            });
        }
    }
    out
}

/// The leases' copy destinations (`copies`, each lease's `forward_to` resolved): trimmed,
/// lowercase and once each. Refused: one that is not an address, and one at a domain the
/// space's own mail is received on (any of `mail`'s, a lent name's aside). A copy to another
/// lent name is handed over to that name's lease, as any mail for it; a copy to the lease's own
/// name is refused with the settings.
pub fn copies(copies: &[String], mail: &[Mail]) -> Result<Vec<String>, Problems> {
    let mut p = Problems::new();
    let mut out: Vec<String> = Vec::new();
    for c in copies {
        let c = c.trim().to_ascii_lowercase();
        if !valid_destination(&c) {
            p.push(problem(
                format!("\"{c}\" is not a forward destination address"),
                "lend.forward_to",
            ));
            continue;
        }
        let domain = c.rsplit_once('@').map_or("", |(_, d)| d);
        if mail
            .iter()
            .any(|m| m.lent_by.is_none() && m.domain == domain)
        {
            p.push(problem(
                format!("copying a lease's mail to an address of {domain} would loop"),
                "lend.forward_to",
            ));
            continue;
        }
        if !out.contains(&c) {
            out.push(c);
        }
    }
    p.check()?;
    Ok(out)
}

/// The mail steps of `mail` (one per domain the space receives mail on; none: the record
/// turned mail off) received by Worker `worker`, and of the names the space lends for mail
/// (`lent`: Email Routing on for each name and one rule, `mail@<name>.<zone>`, to the space's
/// Worker), and of the leases' copies (`copies`: forward destinations each lease's mail is
/// copied to), against the account and the ledger. Each domain's mail DNS is reviewed on its
/// own: a conflict on one stops that domain's Email Routing, not another's. The forward
/// destinations are the account's, once each whichever domains forward to them.
pub(crate) fn steps(
    mail: &[Mail],
    worker: Option<&str>,
    lent: &[MailName],
    copies: &[String],
    a: &Account,
    ledger: &Ledger,
    out: &mut Vec<Step>,
) {
    let mut wanted_rules: Vec<String> = mail.iter().flat_map(Mail::matchers).collect();
    wanted_rules.extend(lent.iter().map(|n| n.rule.clone()));
    let mut wanted_dests: Vec<String> = Vec::new();
    for d in mail.iter().flat_map(Mail::destinations) {
        if !wanted_dests.contains(&d) {
            wanted_dests.push(d);
        }
    }
    let copies: Vec<String> = copies
        .iter()
        .filter(|c| !wanted_dests.contains(*c))
        .cloned()
        .collect();
    wanted_dests.extend(copies.iter().cloned());
    let mut wanted_routing: Vec<&str> = mail
        .iter()
        .filter(|m| m.lent_by.is_none())
        .map(|m| m.domain.as_str())
        .collect();
    wanted_routing.extend(lent.iter().map(|n| n.host.as_str()));

    // The destinations of the domains whose steps went that far, once each.
    let mut mail_dests: Vec<String> = Vec::new();
    for m in mail {
        if wanted_steps(m, worker, a, ledger, out) {
            for d in m.destinations() {
                if !mail_dests.contains(&d) {
                    mail_dests.push(d);
                }
            }
        }
    }
    destination_steps(&mail_dests, a, ledger, out);
    for n in lent {
        lent_steps(n, a, ledger, out);
    }
    destination_steps(&copies, a, ledger, out);

    // What pigeon set and the record no longer wants.
    for matches in ledger
        .mail_rules
        .iter()
        .filter(|m| !wanted_rules.contains(*m))
    {
        let Some(rule) = a.rule(matches).filter(|r| !r.idle()) else {
            continue;
        };
        let zone = matches.rsplit_once('@').map_or("", |(_, z)| z);
        out.push(match a.zone_of(zone) {
            Some(z) => Step::RemoveMailRule {
                zone_id: z.id.clone(),
                matches: matches.clone(),
                action: rule.action(),
            },
            None => keep("mail rule", matches, "its zone is no longer in the account"),
        });
    }
    for email in ledger
        .destinations
        .iter()
        .filter(|d| !wanted_dests.contains(*d))
    {
        if a.destination(email).is_some() {
            out.push(Step::RemoveDestination {
                email: email.clone(),
            });
        }
    }
    for zone in ledger
        .email_routing
        .iter()
        .filter(|z| !wanted_routing.iter().any(|w| w.eq_ignore_ascii_case(z)))
    {
        out.extend(unwanted_routing(zone, a));
    }
}

/// Email Routing that pigeon turned on for `name` (the ledger holds it) and nothing wants any
/// more. On a zone's apex it stays on, and its records stay: the zone may receive mail again,
/// and its catch-all is the zone's. On a name under a zone (a name lent for mail, no longer
/// lent for mail) it is turned off, and the provider removes the MX and SPF it wrote there:
/// a name that does not receive mail answers no mail lookup. It is on when the read says so or
/// the name still holds those records; the read names a lent name's routing only while it is
/// lent for mail.
fn unwanted_routing(name: &str, a: &Account) -> Option<Step> {
    let on = a.routing_of(name).is_some_and(|r| r.enabled);
    if a.zones.iter().any(|z| z.name.eq_ignore_ascii_case(name)) {
        return on.then(|| {
            keep(
                "Email Routing",
                name,
                "it stays on, and its MX, SPF and DKIM records stay: no rule sends mail on",
            )
        });
    }
    let removes: Vec<SeenDns> = a
        .dns
        .iter()
        .filter(|d| {
            pigeon_spaces_names::plan::DnsRecord::mail(name)
                .iter()
                .any(|w| same(&seen(w), d))
        })
        .cloned()
        .collect();
    if !on && removes.is_empty() {
        return None;
    }
    Some(match a.zone_of(name) {
        Some(z) => Step::DisableEmailRouting {
            zone: name.to_ascii_lowercase(),
            zone_id: z.id.clone(),
            removes,
        },
        None => keep(
            "Email Routing",
            name,
            "its zone is no longer in the account",
        ),
    })
}

fn seen(d: &pigeon_spaces_names::plan::DnsRecord) -> SeenDns {
    SeenDns {
        name: d.name.clone(),
        kind: d.kind.clone(),
        content: d.content.clone(),
        proxied: d.proxied,
    }
}

fn keep(what: &str, name: &str, why: &str) -> Step {
    Step::Keep {
        what: what.into(),
        name: name.into(),
        why: why.into(),
    }
}

fn ok(what: &str, name: &str) -> Step {
    Step::Ok {
        what: what.into(),
        name: name.into(),
    }
}

fn adopt(what: Held, name: &str) -> Step {
    Step::Adopt {
        what,
        name: name.into(),
    }
}

/// Domain `m`'s steps: whether it went as far as its destinations (a zone not live, or no
/// Worker to receive its mail, stops it before them, as before mail had several domains).
fn wanted_steps(
    m: &Mail,
    worker: Option<&str>,
    a: &Account,
    ledger: &Ledger,
    out: &mut Vec<Step>,
) -> bool {
    let zone = m.domain.as_str();
    if m.lent_by.is_some() {
        // Received by the lender's Email Routing and handed over: only the destination here.
        if worker.is_none() {
            out.push(Step::Blocked {
                why: format!("mail for {zone} is handed over to a Worker, and the space has none"),
            });
        }
    } else {
        // A zone not in the account, or not live, is blocked with the zones.
        let Some(z) = a
            .zones
            .iter()
            .find(|z| z.name.eq_ignore_ascii_case(zone) && z.active)
        else {
            return false;
        };
        let Some(worker) = worker else {
            out.push(Step::Blocked {
                why: format!("mail for {zone} is received by a Worker, and the space has none"),
            });
            return false;
        };
        routing_steps(zone, &z.id, a, ledger, out);
        rule_steps(&m.matchers(), &z.id, worker, a, ledger, out);
    }
    true
}

/// A name the space lends for mail: Email Routing on for it, and its one rule (`mail@`).
fn lent_steps(n: &MailName, a: &Account, ledger: &Ledger, out: &mut Vec<Step>) {
    let Some(z) = a
        .zones
        .iter()
        .find(|z| z.name.eq_ignore_ascii_case(&n.zone) && z.active)
    else {
        return; // blocked with the zones
    };
    routing_steps(&n.host, &z.id, a, ledger, out);
    rule_steps(
        std::slice::from_ref(&n.rule),
        &z.id,
        &n.worker,
        a,
        ledger,
        out,
    );
}

/// Email Routing on for mail domain `zone` (a zone, or a name of zone `zone_id`), after its
/// mail DNS is reviewed.
fn routing_steps(zone: &str, zone_id: &str, a: &Account, ledger: &Ledger, out: &mut Vec<Step>) {
    let routing = a.routing_of(zone);
    let needs: &[SeenDns] = routing.map_or(&[], |r| r.records.as_slice());
    let conflicts = review(zone, a, needs);
    let stopped = !conflicts.is_empty();
    out.extend(conflicts);
    if stopped {
        return;
    }
    let missing: Vec<SeenDns> = needs
        .iter()
        .filter(|w| !a.dns.iter().any(|h| same(w, h)))
        .cloned()
        .collect();
    out.push(match routing {
        Some(r) if r.enabled && !missing.is_empty() => Step::Blocked {
            why: format!(
                "Email Routing is on for {zone}, but records it needs are not there ({}): \
                 repair them in the provider's Email Routing settings",
                missing
                    .iter()
                    .map(record_line)
                    .collect::<Vec<_>>()
                    .join("; ")
            ),
        },
        Some(r) if r.enabled && ledger.email_routing.iter().any(|x| x == zone) => {
            ok("Email Routing", zone)
        }
        Some(r) if r.enabled => adopt(Held::EmailRouting, zone),
        _ => Step::EnableEmailRouting {
            zone: zone.into(),
            zone_id: zone_id.into(),
            adds: missing,
        },
    });
}

/// One rule per matcher to `worker`.
fn rule_steps(
    matchers: &[String],
    zone_id: &str,
    worker: &str,
    a: &Account,
    ledger: &Ledger,
    out: &mut Vec<Step>,
) {
    for matches in matchers {
        let ours = ledger.mail_rules.contains(matches);
        let catch_all = matches.starts_with("*@");
        out.push(match a.rule(matches) {
            Some(r) if r.sends_to(worker) && ours => ok("mail rule", matches),
            Some(r) if r.sends_to(worker) => adopt(Held::MailRule, matches),
            Some(r) if ours || (catch_all && r.idle()) => Step::SetMailRule {
                zone_id: zone_id.into(),
                matches: matches.clone(),
                worker: worker.into(),
                replaces: ours,
            },
            Some(r) => Step::Conflict {
                what: "mail rule".into(),
                name: matches.clone(),
                why: format!(
                    "a rule pigeon did not set is there ({}): change or remove it by hand first",
                    r.action()
                ),
            },
            None => Step::SetMailRule {
                zone_id: zone_id.into(),
                matches: matches.clone(),
                worker: worker.into(),
                replaces: false,
            },
        });
    }
}

fn destination_steps(emails: &[String], a: &Account, ledger: &Ledger, out: &mut Vec<Step>) {
    // The forward destinations, and their verification.
    let waits = |email: &str, why: &str| Step::Pending {
        what: "forward destination".into(),
        name: email.into(),
        why: why.into(),
    };
    for email in emails {
        let email = email.clone();
        let ours = ledger.destinations.contains(&email);
        match a.destination(&email) {
            Some(d) => {
                out.push(if ours {
                    ok("forward destination", &email)
                } else {
                    adopt(Held::Destination, &email)
                });
                if !d.verified {
                    out.push(waits(
                        &email,
                        "not verified yet: open the link the provider emailed to it; mail meant \
                         for it is kept, and forwarding waits until then",
                    ));
                }
            }
            None => {
                out.push(Step::AddDestination {
                    email: email.clone(),
                });
                out.push(waits(
                    &email,
                    "the provider emails it a link once it is added; forwarding waits until it \
                     is verified",
                ));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_copy_is_once_lowercase_and_never_back_to_the_space() {
        let mail = [Mail {
            domain: "example.test".into(),
            lent_by: None,
            addresses: vec![],
            catch_all: true,
            forward_to: None,
            forward_scope: Scope::All,
        }];
        let c = |v: &[&str]| {
            let v: Vec<String> = v.iter().map(|s| s.to_string()).collect();
            copies(&v, &mail)
        };
        assert_eq!(
            c(&[" A@Example.org", "a@example.org"]).unwrap(),
            ["a@example.org"]
        );
        let e = c(&["someone@example.test"]).unwrap_err().to_string();
        assert!(e.contains("would loop"), "{e}");
        let e = c(&["nobody"]).unwrap_err().to_string();
        assert!(e.contains("not a forward destination address"), "{e}");
    }

    fn record(zones: &[&str], options: Value) -> Record {
        let zones: Vec<Value> = zones
            .iter()
            .enumerate()
            .map(|(i, z)| serde_json::json!({"name": z, "primary": i == 0}))
            .collect();
        serde_json::from_value(serde_json::json!({
            "id": "tenant-a",
            "title": "Tenant A",
            "account": {"kind": "linked"},
            "zone": zones,
            "borrow": [{"name": "rough-pear.example-z.test", "from": "tenant-z"}],
            "capabilities": {"email.receive": {"options": options}},
        }))
        .unwrap()
    }

    fn fields(p: &Problems) -> Vec<String> {
        p.iter()
            .map(|p| p.data["field"].as_str().unwrap_or_default().to_owned())
            .collect()
    }

    #[test]
    fn several_domains_inherit_the_top_level_primary_first() {
        let r = record(
            &["example.test", "example-b.test", "example-c.test"],
            serde_json::json!({
                "addresses": ["Hello"],
                "forward_to": "a@example.org",
                "domains": {
                    "example-c.test": {"catch_all": false, "forward_to": "b@example.org"},
                    "EXAMPLE-B.test.": {},
                    "example.test": {"forward_scope": "all"},
                },
            }),
        );
        let m = wanted(&r, None, &[]).unwrap();
        let domains: Vec<&str> = m.iter().map(|m| m.domain.as_str()).collect();
        assert_eq!(
            domains,
            ["example.test", "example-b.test", "example-c.test"]
        );
        assert!(m[0].catch_all && m[1].catch_all && !m[2].catch_all);
        assert_eq!(m[0].forward_scope, Scope::All);
        assert_eq!(m[1].forward_scope, Scope::Listed);
        assert_eq!(m[2].matchers(), ["hello@example-c.test"]);
        assert_eq!(m[1].forward_to.as_deref(), Some("a@example.org"));
        assert_eq!(m[2].forward_to.as_deref(), Some("b@example.org"));
    }

    #[test]
    fn the_catch_all_is_on_unless_set() {
        let r = record(&["example.test"], serde_json::json!({}));
        let m = wanted(&r, None, &[]).unwrap();
        assert_eq!(m.len(), 1);
        assert_eq!(m[0].matchers(), ["*@example.test"]);
        let r = record(&["example.test"], serde_json::json!({"catch_all": false}));
        let e = wanted(&r, None, &[]).unwrap_err();
        assert_eq!(fields(&e), ["catch_all"]);
    }

    #[test]
    fn several_domains_refuse_what_does_not_hold_once_each_where_it_is_set() {
        let r = record(
            &["example.test", "example-b.test"],
            serde_json::json!({
                "domain": "example.test",
                "addresses": ["no way"],
                "domains": {
                    "example.test": {},
                    "example-b.test": {"forward_to": "x@example.test"},
                    "rough-pear.example-z.test": {},
                    "example-c.test": {"catch_all": false, "addresses": []},
                },
            }),
        );
        let e = wanted(&r, None, &[]).unwrap_err();
        assert_eq!(
            fields(&e),
            [
                "domain",
                "addresses",
                "domains.example-c.test",
                "domains.rough-pear.example-z.test",
                "domains.example-b.test.forward_to",
            ],
            "{e}"
        );
    }

    #[test]
    fn a_destination_at_a_borrowed_name_is_a_warning() {
        let r = record(
            &["example.test"],
            serde_json::json!({"forward_to": "mail@rough-pear.example-z.test"}),
        );
        let m = wanted(&r, None, &[]).unwrap();
        let n = notes(&r, &m);
        assert_eq!(n.len(), 1);
        assert!(!n.has_errors());
        let r = record(
            &["example.test"],
            serde_json::json!({"forward_to": "someone@example.org"}),
        );
        assert!(notes(&r, &wanted(&r, None, &[]).unwrap()).is_empty());
    }

    #[test]
    fn steps_add_a_shared_destination_once() {
        let r = record(
            &["example.test", "example-b.test"],
            serde_json::json!({
                "forward_to": "a@example.org",
                "domains": {"example.test": {}, "example-b.test": {}},
            }),
        );
        let m = wanted(&r, None, &[]).unwrap();
        let a: Account = serde_json::from_value(serde_json::json!({
            "zones": [
                {"name": "example.test", "id": "zone-a", "active": true},
                {"name": "example-b.test", "id": "zone-b", "active": true},
            ],
        }))
        .unwrap();
        let mut out = Vec::new();
        steps(&m, Some("w"), &[], &[], &a, &Ledger::default(), &mut out);
        let adds = out
            .iter()
            .filter(|s| matches!(s, Step::AddDestination { .. }))
            .count();
        let routing = out
            .iter()
            .filter(|s| matches!(s, Step::EnableEmailRouting { .. }))
            .count();
        assert_eq!((adds, routing), (1, 2));
    }

    #[test]
    fn email_routing_nothing_wants_goes_off_only_on_a_name_under_a_zone() {
        let name = "rough-pear.example.test";
        let mut dns: Vec<Value> = pigeon_spaces_names::plan::DnsRecord::mail(name)
            .iter()
            .map(|d| serde_json::json!({"name": d.name, "type": d.kind, "content": d.content}))
            .collect();
        dns.push(serde_json::json!({"name": "example.test", "type": "MX",
            "content": "route1.mx.cloudflare.net"}));
        let a: Account = serde_json::from_value(serde_json::json!({
            "zones": [{"name": "example.test", "id": "zone-a", "active": true}],
            "dns": dns,
            "routing": [{"zone": "example.test", "enabled": true}],
            "rules": [{"matches": "*@example.test", "worker": "w", "enabled": true}],
        }))
        .unwrap();
        let ledger = Ledger {
            email_routing: vec![
                "example.test".into(),
                name.into(),
                "gone.example.org".into(),
            ],
            ..Ledger::default()
        };
        let mut out = Vec::new();
        steps(&[], Some("w"), &[], &[], &a, &ledger, &mut out);
        // The apex stays on; the name goes off with its MX and SPF; a name with nothing there
        // and no zone read is left alone.
        assert_eq!(out.len(), 2, "{out:#?}");
        assert!(matches!(&out[0], Step::Keep { name: n, .. } if n == "example.test"));
        match &out[1] {
            Step::DisableEmailRouting {
                zone,
                zone_id,
                removes,
            } => {
                assert_eq!((zone.as_str(), zone_id.as_str()), (name, "zone-a"));
                assert_eq!(removes.len(), 4, "{removes:#?}");
                assert!(removes.iter().all(|d| d.name == name));
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(
            Ledger::default().after(&out[1]),
            Ledger::default(),
            "nothing to drop"
        );
        assert_eq!(
            ledger.after(&out[1]).email_routing,
            ["example.test", "gone.example.org"]
        );
    }

    #[test]
    fn a_split_txt_value_is_the_joined_one() {
        let joined = "\"v=DKIM1; p=ABCDEF\"";
        let split = "\"v=DKIM1; p=ABC\" \"DEF\"";
        assert_eq!(txt_value(joined), txt_value(split));
        assert_eq!(txt_value(split), "v=DKIM1; p=ABCDEF");
        assert_eq!(txt_value("plain"), "plain");
        assert_eq!(txt_value("\"a\\\"b\""), "a\"b");
    }
}
