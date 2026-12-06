//! Mail in a space's plan (design.md, "A space's life": DNS is reviewed before mail; ported
//! from the platform's `capabilities/email.rs` and the instance plan's mail steps).
//!
//! The record turns mail on with the `email.receive` capability, whose options this crate reads
//! as data (flat keys): `domain` (default: the space's primary zone), `addresses`, `catch_all`,
//! `forward_to` and `forward_scope` (`listed` or `all`). The steps:
//!
//! - **Review the zone's mail DNS** first: a live MX that is not the provider's, or an SPF or
//!   DKIM record of the same name with other content than the provider needs, stops the plan.
//!   Nothing is overwritten.
//! - **Email Routing on** for the zone: the provider then writes its MX, SPF and DKIM records,
//!   which the step lists and observes. On already, with every record there: adopted.
//! - **The rules**: with `catch_all`, the zone's catch-all to the Worker that receives mail
//!   (the space's, or `email.receive`'s own); without it, one literal rule per address.
//! - **The forward destination** (`forward_to`): added, then a notice until it is verified.
//! - What the ledger holds and the record no longer wants (a rule, a destination) is removed,
//!   a step the person approves; Email Routing stays on and its records stay.

use pigeon_kit::declare::Placement;
use pigeon_kit::{Problem, Problems};
use pigeon_spaces::Record;
use pigeon_spaces_catalogue::{Resolved, own_worker_name};
use pigeon_spaces_names::{Limits, MailName};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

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
#[derive(Clone, Debug, Default, Deserialize)]
struct Options {
    #[serde(default)]
    domain: Option<String>,
    #[serde(default)]
    addresses: Vec<String>,
    #[serde(default)]
    catch_all: bool,
    #[serde(default)]
    forward_to: Option<String>,
    #[serde(default)]
    forward_scope: Scope,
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

/// What `record` wants of mail: none when it does not turn `email.receive` on;
/// `spaces.plan.mail` when its options do not hold (a domain that is not one of its zones nor
/// a name lent to it for mail, an address or destination that is not one, nothing that would
/// receive mail). `lent` are its borrowed names' limits: with no zone of its own, mail is
/// received on the first name lent to it for mail.
pub fn wanted(
    record: &Record,
    resolved: Option<&Resolved>,
    lent: &[Limits],
) -> Result<Option<Mail>, Problems> {
    let Some(raw) = options(record, resolved) else {
        return Ok(None);
    };
    let o: Options = serde_json::from_value(Value::Object(raw.clone())).map_err(|e| {
        Problems::one(problem(
            format!("{RECEIVE}'s options do not read: {e}"),
            "options",
        ))
    })?;
    let mut p = Problems::new();
    let first_lent = lent.iter().find(|l| l.mail).map(|l| l.host.as_str());
    let mut lent_by = None;
    let domain = match o.domain.as_deref().or(record.primary_zone()).or(first_lent) {
        None => {
            p.push(problem(
                "mail needs a domain, and the space has no zone",
                "domain",
            ));
            String::new()
        }
        Some(d) => {
            let d = d.trim_end_matches('.').to_ascii_lowercase();
            if let Some(l) = lent.iter().find(|l| l.host == d) {
                if l.mail {
                    lent_by = Some(l.lender.clone());
                } else {
                    p.push(problem(
                        format!("{d} is lent to the space, but not for mail"),
                        "domain",
                    ));
                }
            } else if !record.zones.iter().any(|z| z.name.eq_ignore_ascii_case(&d)) {
                p.push(problem(
                    format!("mail's domain {d} is not one of the space's zones"),
                    "domain",
                ));
            }
            d
        }
    };
    let mut addresses = Vec::new();
    for (i, a) in o.addresses.iter().enumerate() {
        let a = a.to_ascii_lowercase();
        if !valid_local(&a) {
            p.push(
                problem(
                    format!("\"{a}\" is not an address's local part"),
                    "addresses",
                )
                .with("index", i),
            );
        } else if !addresses.contains(&a) {
            addresses.push(a);
        }
    }
    addresses.sort();
    if lent_by.is_some() {
        // A lent name receives at one address, `mail@`, whatever is listed.
        addresses = vec![pigeon_spaces::record::LENT_MAIL_LOCAL.to_owned()];
    } else if !o.catch_all && o.addresses.is_empty() {
        p.push(problem(
            "mail is on but nothing receives it: list an address or turn the catch-all on",
            "addresses",
        ));
    }
    let forward_to = o.forward_to.map(|t| t.trim().to_ascii_lowercase());
    if let Some(t) = &forward_to
        && !valid_destination(t)
    {
        p.push(problem(
            format!("\"{t}\" is not a forward destination address"),
            "forward_to",
        ));
    }
    if forward_to
        .as_deref()
        .and_then(|t| t.rsplit_once('@'))
        .is_some_and(|(_, d)| d == domain)
    {
        p.push(problem(
            format!("forwarding mail of {domain} to an address of {domain} would loop"),
            "forward_to",
        ));
    }
    p.check()?;
    Ok(Some(Mail {
        domain,
        lent_by,
        addresses,
        catch_all: o.catch_all,
        forward_to,
        forward_scope: o.forward_scope,
    }))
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
/// lowercase and once each. Refused: one that is not an address, and one at the domain the
/// space's own mail is received on. A copy to another lent name is handed over to that name's
/// lease, as any mail for it; a copy to the lease's own name is refused with the settings.
pub fn copies(copies: &[String], mail: Option<&Mail>) -> Result<Vec<String>, Problems> {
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
        if mail.is_some_and(|m| m.lent_by.is_none() && m.domain == domain) {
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

/// The mail steps of `mail` (none: the record turned mail off) received by Worker `worker`,
/// and of the names the space lends for mail (`lent`: Email Routing on for each name and one
/// rule, `mail@<name>.<zone>`, to the space's Worker), and of the leases' copies (`copies`:
/// forward destinations each lease's mail is copied to), against the account and the ledger.
pub(crate) fn steps(
    mail: Option<&Mail>,
    worker: Option<&str>,
    lent: &[MailName],
    copies: &[String],
    a: &Account,
    ledger: &Ledger,
    out: &mut Vec<Step>,
) {
    let mut wanted_rules: Vec<String> = mail.map(Mail::matchers).unwrap_or_default();
    wanted_rules.extend(lent.iter().map(|n| n.rule.clone()));
    let mut wanted_dests: Vec<String> = mail.map(Mail::destinations).unwrap_or_default();
    let copies: Vec<String> = copies
        .iter()
        .filter(|c| !wanted_dests.contains(*c))
        .cloned()
        .collect();
    wanted_dests.extend(copies.iter().cloned());
    let mut wanted_routing: Vec<&str> = mail
        .filter(|m| m.lent_by.is_none())
        .map(|m| m.domain.as_str())
        .into_iter()
        .collect();
    wanted_routing.extend(lent.iter().map(|n| n.host.as_str()));

    if let Some(m) = mail {
        wanted_steps(m, worker, a, ledger, out);
    }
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
        .filter(|z| !wanted_routing.contains(&z.as_str()))
    {
        if a.routing_of(zone).is_some_and(|r| r.enabled) {
            out.push(keep(
                "Email Routing",
                zone,
                "it stays on, and its MX, SPF and DKIM records stay: no rule sends mail on",
            ));
        }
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

fn wanted_steps(m: &Mail, worker: Option<&str>, a: &Account, ledger: &Ledger, out: &mut Vec<Step>) {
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
            return;
        };
        let Some(worker) = worker else {
            out.push(Step::Blocked {
                why: format!("mail for {zone} is received by a Worker, and the space has none"),
            });
            return;
        };
        routing_steps(zone, &z.id, a, ledger, out);
        rule_steps(&m.matchers(), &z.id, worker, a, ledger, out);
    }
    destination_steps(&m.destinations(), a, ledger, out);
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
        let mail = Mail {
            domain: "example.test".into(),
            lent_by: None,
            addresses: vec![],
            catch_all: true,
            forward_to: None,
            forward_scope: Scope::All,
        };
        let c = |v: &[&str]| {
            let v: Vec<String> = v.iter().map(|s| s.to_string()).collect();
            copies(&v, Some(&mail))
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
