//! What the other spaces look like once a retire plan's peer steps are done: the leases ended
//! with their names put aside (`spaces.names::finish`), and the peers' federation rows naming
//! the space gone. The host writes these records and ledgers as it runs those steps.

use std::collections::BTreeMap;

use pigeon_kit::{Day, Problems};
use pigeon_spaces::Record;
use pigeon_spaces_names::Ledger as Names;
use serde::{Deserialize, Serialize};

use crate::step::Step;

/// The other spaces' records and the lenders' name ledgers that change.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct After {
    /// Each record that changes, as it is after.
    pub records: Vec<Record>,
    /// Each lender's names ledger that changes, by lender.
    pub names: BTreeMap<String, Names>,
}

/// `others` and the lenders' `names` once `steps` (a retire plan of `record`) have run on
/// `returned`. Only what changes is answered.
pub fn after(
    record: &Record,
    others: &[Record],
    names: &BTreeMap<String, Names>,
    steps: &[Step],
    returned: Day,
) -> Result<After, Problems> {
    let mut records: BTreeMap<String, Record> = others
        .iter()
        .filter(|o| o.id != record.id)
        .map(|o| (o.id.clone(), o.clone()))
        .collect();
    let mut changed: Vec<String> = Vec::new();
    let mut ledgers: BTreeMap<String, Names> = BTreeMap::new();
    let touch = |id: &str, changed: &mut Vec<String>| {
        if !changed.iter().any(|c| c == id) {
            changed.push(id.to_owned());
        }
    };
    for step in steps {
        match step {
            Step::EndLease { host, borrower, .. } => {
                let Some(b) = records.get(borrower) else {
                    continue;
                };
                let (_, b, _) =
                    pigeon_spaces_names::finish(host, record, b, &Names::default(), returned)?;
                records.insert(borrower.clone(), b);
                touch(borrower, &mut changed);
            }
            Step::ReleaseLease { host, lender, .. } => {
                let Some(l) = records.get(lender) else {
                    continue;
                };
                let ledger = ledgers
                    .get(lender)
                    .or_else(|| names.get(lender))
                    .cloned()
                    .unwrap_or_default();
                // A lender that no longer lends the name has nothing to give back.
                let Ok((l, _, ledger)) =
                    pigeon_spaces_names::finish(host, l, record, &ledger, returned)
                else {
                    continue;
                };
                records.insert(lender.clone(), l);
                ledgers.insert(lender.clone(), ledger);
                touch(lender, &mut changed);
            }
            Step::RevokeFederation { peer, theirs, .. } if *theirs > 0 => {
                let Some(p) = records.get_mut(peer) else {
                    continue;
                };
                p.share.retain(|s| s.peer != record.id);
                p.accept.retain(|a| a.peer != record.id);
                touch(peer, &mut changed);
            }
            _ => {}
        }
    }
    changed.sort();
    Ok(After {
        records: changed
            .iter()
            .filter_map(|id| records.get(id).cloned())
            .collect(),
        names: ledgers,
    })
}
