//! Reparsing kept messages whose parse failed, as a pure plan: a page of the index's failed
//! messages (after a cursor) becomes, for each, a parse from the kept bytes or a reason it is
//! passed by. Ported from the Data Worker's `mail_reparse.rs` (`select`, `source`, the run's
//! counts) and `mail.rs` (`reparse_prepared`): a reparse writes the derived text and parsed
//! message and updates the record; it adds no sighting and forwards nothing.

use pigeon_content::Head;
use pigeon_email::{ContentRef, Source};
use pigeon_kit::{Problem, Problems};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::codes;
use crate::decide::{BUFFERED_MAX, Path};
use crate::store::{Arrival, Blob, Held, Plan, plan_with};

/// Messages examined per page.
pub const PAGE: usize = 4;
/// The largest kept message a reparse reads (`transfer`'s largest object).
pub const MAX_BYTES: u64 = pigeon_transfer::MAX_BYTES;

/// Whether `s` is 64 lowercase hex digits: an item id and a cursor.
pub fn valid_cursor(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Where the index saw a kept message first.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sighting {
    /// `email_routing`, `imap` or `proton_export`.
    pub source: String,
    /// The recipient, for `email_routing`.
    #[serde(default)]
    pub locator: String,
    /// The source as recorded, for the others.
    #[serde(default)]
    pub extra: Value,
}

/// One failed message of the page, as the host read it from the index and the bucket.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Failed {
    pub item_id: String,
    pub size: u64,
    /// The `HEAD` of its blob; none when it is gone.
    #[serde(default)]
    pub head: Option<Head>,
    #[serde(default)]
    pub sighting: Option<Sighting>,
}

/// Why a message is passed by.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Skip {
    /// Its blob, or its sighting, is gone.
    Missing,
    /// Its blob is not the bytes its id names.
    Mismatched,
    /// Larger than a reparse reads.
    OverLimit,
}

/// What a page does with one message.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum Step {
    /// Parse it again from its kept bytes: whole ([`reparse`]) or by the large path.
    Parse {
        item_id: String,
        key: String,
        size: u64,
        source: Source,
        path: Path,
    },
    Skip {
        item_id: String,
        why: Skip,
    },
}

/// The page's plan and counts.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PagePlan {
    pub steps: Vec<Step>,
    pub examined: u64,
    pub to_parse: u64,
    pub missing: u64,
    pub mismatched: u64,
    pub over_limit: u64,
    /// The cursor of the next page, when there are more messages.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<String>,
}

fn cursor_problem(at: &str) -> Problems {
    Problems::one(
        Problem::error(
            codes::CURSOR,
            "a reparse cursor or item id is 64 lowercase hex digits",
        )
        .at_path(at.to_owned()),
    )
}

/// The source a message was received or imported from, as the platform rebuilds it.
pub fn source_of(s: &Sighting) -> Option<Source> {
    if s.source == "email_routing" {
        // Older receipts keep only the recipient, which is what the parser uses.
        return Some(Source::EmailRouting {
            envelope_from: String::new(),
            envelope_to: s.locator.clone(),
        });
    }
    let extra = match &s.extra {
        Value::String(text) => serde_json::from_str(text).ok()?,
        other => other.clone(),
    };
    serde_json::from_value(extra).ok()
}

/// A page's plan: `items` are failed messages, in id order, after `after`. At most [`PAGE`]
/// are examined; `next` is set when more remain.
pub fn page(after: Option<&str>, items: &[Failed]) -> Result<PagePlan, Problems> {
    if let Some(a) = after
        && !valid_cursor(a)
    {
        return Err(cursor_problem("after"));
    }
    let mut out = PagePlan::default();
    let mut last: Option<&str> = after;
    for (i, item) in items.iter().enumerate() {
        if !valid_cursor(&item.item_id) {
            return Err(cursor_problem(&format!("items.{i}.item_id")));
        }
        if last.is_some_and(|l| item.item_id.as_str() <= l) {
            continue;
        }
        if out.examined as usize >= PAGE {
            out.next = last.map(str::to_owned);
            break;
        }
        out.examined += 1;
        last = Some(&item.item_id);
        let skip = |why| Step::Skip {
            item_id: item.item_id.clone(),
            why,
        };
        let content = ContentRef {
            sha256: item.item_id.clone(),
            size: item.size,
        };
        let step = if !(1..=MAX_BYTES).contains(&item.size) {
            out.over_limit += 1;
            skip(Skip::OverLimit)
        } else {
            match (&item.head, item.sighting.as_ref().and_then(source_of)) {
                (None, _) | (_, None) => {
                    out.missing += 1;
                    skip(Skip::Missing)
                }
                (Some(h), _) if !h.matches_bytes(item.size, &item.item_id, None) => {
                    out.mismatched += 1;
                    skip(Skip::Mismatched)
                }
                (Some(_), Some(source)) => {
                    out.to_parse += 1;
                    Step::Parse {
                        item_id: item.item_id.clone(),
                        key: content.key(),
                        size: item.size,
                        source,
                        path: if item.size > BUFFERED_MAX {
                            Path::Large
                        } else {
                            Path::Buffered
                        },
                    }
                }
            }
        };
        out.steps.push(step);
    }
    Ok(out)
}

/// Parses a kept message again from its bytes: `None` when it still does not parse (nothing
/// is written), else the writes, without lines (a reparse adds no sighting).
pub fn reparse(
    item_id: &str,
    raw: &[u8],
    source: Source,
    held: &Held,
) -> Result<Option<(Plan, Vec<Blob>)>, Problems> {
    let content = ContentRef::of(raw);
    if content.sha256 != item_id {
        return Err(Problems::one(
            Problem::error(codes::RAW, "the bytes are not those the item id names").at_path("raw"),
        ));
    }
    let to = match &source {
        Source::EmailRouting { envelope_to, .. } => envelope_to.to_ascii_lowercase(),
        _ => String::new(),
    };
    let arrival = Arrival {
        domain: String::new(),
        mailbox: String::new(),
        to,
        from: String::new(),
        at_ms: 0,
    };
    let parsed = pigeon_email::parse(raw, source);
    if parsed.is_err() {
        return Ok(None);
    }
    let mut held = held.clone();
    held.insert(
        content.sha256.clone(),
        Head {
            size: content.size,
            sha256: Some(content.sha256.clone()),
            blake3: None,
        },
    );
    let (mut plan, blobs) = plan_with(&arrival, &content, &held, parsed, true)?;
    plan.lines.clear();
    Ok(Some((plan, blobs)))
}
