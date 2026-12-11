//! The other side of a lease, as a host of one space sees it when it cannot read the other
//! space's record: stand-ins carrying only that side's half of each lease, so
//! [`lender_plan`](crate::lender_plan) and [`borrower_plan`](crate::borrower_plan) match the
//! halves as they would with the real records. Moved from the hosts' own space crates (plan.md,
//! "H: hosts as data", H1).

use std::collections::BTreeMap;

use pigeon_kit::{Problem, Problems};
use pigeon_spaces::Record;
use serde_json::{Value, json};

use crate::codes;

fn peer(message: String) -> Problems {
    Problems::one(Problem::error(codes::PEER, message))
}

/// Stand-ins for the borrowers of `lender`'s leases: each lease `held` says its borrower holds
/// (by its label and zone) is taken as a `[[borrow]]` of the lent host with the lease's face,
/// one record per borrowing space.
pub fn borrowers(
    lender: &Record,
    held: &dyn Fn(&str, &str) -> bool,
) -> Result<Vec<Record>, Problems> {
    let primary = lender.primary_zone();
    let mut by: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    for l in &lender.lend {
        let Some(zone) = l.zone.as_deref().or(primary) else {
            continue;
        };
        let Some(name) = lender.lent_host(l).filter(|_| held(&l.name, zone)) else {
            continue;
        };
        by.entry(l.to.clone()).or_default().push(json!({
            "name": name, "from": lender.id, "face": l.face,
        }));
    }
    by.into_iter()
        .map(|(id, borrow)| {
            serde_json::from_value(json!({
                "id": id, "title": id, "account": {"kind": "linked"}, "borrow": borrow,
            }))
            .map_err(|e| peer(format!("a borrower's stand-in: {e}")))
        })
        .collect()
}

/// A stand-in for the space `lender` that lends `borrower` the name `name` (in full,
/// `<label>.<zone>`) for `uses`: its id, the zone as its primary, and its one `[[lend]]` row.
pub fn lender(
    borrower: &Record,
    lender: &str,
    name: &str,
    uses: &[String],
) -> Result<Record, Problems> {
    let Some((label, zone)) = name
        .split_once('.')
        .filter(|(l, z)| !l.is_empty() && z.contains('.'))
    else {
        return Err(peer(format!("the lent name `{name}` is not <name>.<zone>")));
    };
    serde_json::from_value(json!({
        "id": lender,
        "title": lender,
        "account": {"kind": "linked"},
        "zone": [{"name": zone, "primary": true}],
        "lend": [{"name": label, "to": borrower.id, "for": uses}],
    }))
    .map_err(|e| peer(format!("the lender's stand-in: {e}")))
}
