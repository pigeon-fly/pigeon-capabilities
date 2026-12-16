//! `buckets.read` (plan.md Q): reads of a space's bound buckets for a proposer key, under a
//! grant its owner approved with the passkey. Reads, never writes; never the runtime's own
//! keys, mail or a site's private pages, whatever a grant says ([`deny`]).
//!
//! - [`Terms`]: the grant (the write `grant`, effect `create`): which proposer key, which
//!   buckets (by role, `imported`, `content` or `site`, or by name), which prefixes, which
//!   actions (`list`, `head`, `zip`, and `bytes` only when named), for how long (a day
//!   unless set, at most 7) and within which per-day limits (at most 2,000 list pages,
//!   20,000 heads, 5,000 zip directories and 1 GiB read).
//! - [`Revoke`]: the write `revoke` (effect `update`): it only narrows, so a host also takes
//!   it from the owner's session or any of the space's proposer keys, without a proposal.
//! - [`Grant`] and [`check`]: a grant as approved, and each read checked against the grants
//!   that stand: a denied key first, then the key's standing grants, then the bucket, the
//!   action and the prefix. [`Usage`]: what a grant read today, for its limits, and each
//!   hour's by bucket, for the record.
//! - [`zip`]: a zip's directory read in two ranges and counted ([`zip::census`]), with the
//!   verdict hydrate would give it ([`verdict::hydrate`], from hydrate's own constants).
#![forbid(unsafe_code)]

pub mod codes;
pub mod deny;
pub mod grant;
pub mod terms;
pub mod verdict;
pub mod zip;

pub use grant::{Ask, Counts, Grant, HOUR_MS, Hour, Usage, check, day_of};
pub use terms::{
    Action, BYTES_MAX, DEFAULT_MINUTES, HEADS_MAX, LIST_PAGES_MAX, Limits, MAX_MINUTES, Named,
    RANGE_MAX, Revoke, Role, Terms, ZIPS_MAX, bytes_words, minutes_words, valid_bucket, valid_id,
};
pub use verdict::{ARCHIVE_SCRATCH, MEMBERS_MAX, SINGLE_MAX, Verdict};
pub use zip::{Census, DIRECTORY_MAX, End, TAIL, Tail, census};

use pigeon_kit::address::Address;
use pigeon_kit::change::Subject;
use pigeon_kit::declare::{Effect as Does, code, write};
use pigeon_kit::machine::{args, output, unknown_tool};
use pigeon_kit::{Declaration, Env, Pure, tool};
use serde::Deserialize;
use serde_json::{Value, json};

/// The component's name.
pub const NAME: &str = "buckets.read";

/// What `buckets.read` is: its tools, writes and problem codes.
pub fn declaration() -> Declaration {
    let obj = |required: &[&str]| json!({ "type": "object", "required": required });
    let mut d = Declaration::new(
        NAME,
        "Reads of a space's bound buckets for a proposer key, under a grant its owner approved: list, head, a zip's directory, and bytes when named; never the runtime's own keys, mail or private pages.",
        pigeon_kit::version!(),
    )
    .tool(
        tool("check")
            .read()
            .describe("Checks a grant's terms: what is wrong, and when it would end if approved now.")
            .input(obj(&["terms"])),
    )
    .tool(
        tool("grant")
            .write()
            .describe("Let a proposer key read the space's bound buckets, within the terms, until they end.")
            .input(obj(&["terms"])),
    )
    .tool(
        tool("revoke")
            .write()
            .describe("End a read grant at once.")
            .input(obj(&["space", "grant"])),
    )
    .write(
        write("grant")
            .summary("Let a proposer key read the space's buckets, within the terms, until they end")
            .effects(&[Does::Create]),
    )
    .write(
        write("revoke")
            .summary("End a read grant at once")
            .effects(&[Does::Update]),
    );
    for (c, summary) in codes::ALL {
        d = d.problem(code(c.clone()).summary(*summary));
    }
    d
}

/// `buckets.read`'s tools.
pub struct Tools;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TermsArgs {
    terms: Terms,
    #[serde(default)]
    approved_ms: Option<i64>,
}

impl Pure for Tools {
    fn declaration() -> Declaration {
        declaration()
    }

    fn call(env: &Env, name: &str, input: &Value) -> Result<Value, pigeon_kit::Problems> {
        match name {
            "check" => {
                let a: TermsArgs = args(input)?;
                a.terms.check().into_result(())?;
                let from = a.approved_ms.unwrap_or(env.now_ms);
                output(&json!({
                    "ok": true,
                    "ends_ms": from.saturating_add(a.terms.max_ms()),
                    "lines": a.terms.lines(),
                }))
            }
            "grant" => {
                let a: TermsArgs = args(input)?;
                a.terms.check().into_result(())?;
                let subject =
                    Subject::typed(Address::new(&a.terms.space, NAME, "grant"), &a.terms)?;
                output(&json!({ "subjects": [subject] }))
            }
            "revoke" => {
                let a: Revoke = args(input)?;
                a.check().into_result(())?;
                let subject = Subject::typed(Address::new(&a.space, NAME, "revoke"), &a)?;
                output(&json!({ "subjects": [subject] }))
            }
            _ => Err(unknown_tool(&declaration(), name)),
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn its_declaration_checks() {
        let problems = pigeon_kit::declare::check(&super::declaration());
        assert!(problems.is_empty(), "{problems}");
    }

    #[test]
    fn grant_creates_and_revoke_only_narrows() {
        let d = super::declaration();
        let grant = d.writes.iter().find(|w| w.name == "grant").expect("grant");
        assert_eq!(grant.effects, [pigeon_kit::declare::Effect::Create]);
        assert!(!grant.destructive());
        let revoke = d
            .writes
            .iter()
            .find(|w| w.name == "revoke")
            .expect("revoke");
        assert_eq!(revoke.effects, [pigeon_kit::declare::Effect::Update]);
        assert!(!revoke.destructive());
    }
}
