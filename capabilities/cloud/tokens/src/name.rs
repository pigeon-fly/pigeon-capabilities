//! Names of minted tokens, `pigeon:<space>:<plan digest short>:<YYYY-MM-DDTHH:MM:SSZ>`
//! ([`name`], [`parse`]), and the decisions over the account's token list: which to revoke
//! ([`sweep`]) and whether another may be minted ([`ceiling`]).

use pigeon_kit::env::{format_time, parse_time};
use pigeon_kit::{Digest, Problem, Problems};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::bucket::{BUCKET_TTL_MAX_MS, parse_bucket};
use crate::codes;
use crate::mint::TTL_MAX_MS;

/// The start of every name pigeon gives a token it mints.
pub const PREFIX: &str = "pigeon:";

/// How many hex digits of the plan's digest a name keeps.
pub const DIGEST_SHORT: usize = 12;

/// The longest space id a name takes.
pub const SPACE_MAX: usize = 64;

/// The soft ceiling: at this many tokens in the account, a new mint waits (the API's hard cap
/// is 500; work in flight keeps the room between).
pub const SOFT_CEILING: usize = 300;

/// The length of a name's time part, `YYYY-MM-DDTHH:MM:SSZ`.
const TIME_LEN: usize = 20;

/// What a minted token's name says.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Minted {
    /// The space whose plan it applies.
    pub space: String,
    /// The plan digest's first [`DIGEST_SHORT`] hex digits.
    pub digest: String,
    /// When it was minted, UTC milliseconds (whole seconds).
    pub at_ms: i64,
}

pub(crate) fn space_ok(space: &str) -> bool {
    !space.is_empty()
        && space.len() <= SPACE_MAX
        && space
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_'))
}

/// The name of a token minted for `space`'s plan `digest` at `at_ms`. Refused for a space id
/// that is empty, longer than [`SPACE_MAX`], or holds anything but letters, digits, `-`, `.`
/// and `_`.
pub fn name(space: &str, digest: &Digest, at_ms: i64) -> Result<String, Problems> {
    if !space_ok(space) {
        return Err(Problems::one(
            Problem::error(
                codes::INVALID,
                format!(
                    "`{space}` cannot name a token: a space id of 1 to {SPACE_MAX} letters, \
                     digits, `-`, `.` or `_`"
                ),
            )
            .with("space", space),
        ));
    }
    let short = &digest.hex()[..DIGEST_SHORT];
    let at = format_time(at_ms - at_ms.rem_euclid(1000));
    Ok(format!("{PREFIX}{space}:{short}:{at}"))
}

/// Whether `t` has the shape `YYYY-MM-DDTHH:MM:SSZ`.
pub(crate) fn is_time(t: &str) -> bool {
    t.len() == TIME_LEN
        && t.bytes().enumerate().all(|(i, b)| match i {
            4 | 7 => b == b'-',
            10 => b == b'T',
            13 | 16 => b == b':',
            19 => b == b'Z',
            _ => b.is_ascii_digit(),
        })
}

/// What a name of exactly [`name`]'s shape says; `None` for any other name (the parent key, a
/// person's token, an older `pigeon:<purpose>:<time>`).
pub fn parse(name: &str) -> Option<Minted> {
    let rest = name.strip_prefix(PREFIX)?;
    let split = rest.len().checked_sub(TIME_LEN + 1)?;
    let (head, time) = (rest.get(..split)?, rest.get(split + 1..)?);
    if rest.as_bytes()[split] != b':' || !is_time(time) {
        return None;
    }
    let (space, digest) = head.rsplit_once(':')?;
    let hex = |d: &str| {
        d.len() == DIGEST_SHORT
            && d.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    };
    if !space_ok(space) || !hex(digest) {
        return None;
    }
    Some(Minted {
        space: space.to_owned(),
        digest: digest.to_owned(),
        at_ms: parse_time(time).ok()?,
    })
}

/// One token as the account's token list shows it. Never holds the token's value.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Listed {
    pub id: String,
    #[serde(default)]
    pub name: String,
    /// When it expires, RFC 3339; absent for a token that never expires.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_on: Option<String>,
    /// Cloudflare's status: `active`, `expired`, `disabled`.
    #[serde(default)]
    pub status: String,
}

/// The tokens of `GET /accounts/{id}/tokens`: its envelope (`{"result": [...]}`) or the bare
/// list (the host joins the pages).
pub fn listed(value: &Value) -> Result<Vec<Listed>, Problems> {
    let list = value.get("result").unwrap_or(value);
    serde_json::from_value(list.clone()).map_err(|e| {
        Problems::one(Problem::error(
            codes::INVALID,
            format!("the token list does not parse: {e}"),
        ))
    })
}

fn expired(t: &Listed, now_ms: i64) -> bool {
    t.status == "expired"
        || t.expires_on
            .as_deref()
            .and_then(|e| parse_time(e).ok())
            .is_some_and(|at| at <= now_ms)
}

/// When a token pigeon minted was minted, and the longest it may live: a plan token
/// ([`parse`], [`TTL_MAX_MS`]) or a bucket token ([`parse_bucket`], [`BUCKET_TTL_MAX_MS`]).
/// `None` for a token of any other name.
fn ours(name: &str) -> Option<(i64, i64)> {
    parse(name)
        .map(|m| (m.at_ms, TTL_MAX_MS))
        .or_else(|| parse_bucket(name).map(|m| (m.at_ms, BUCKET_TTL_MAX_MS)))
}

/// The ids to revoke: tokens named by [`parse`] or [`parse_bucket`] that have expired (status
/// `expired`, or an `expires_on` at or before `now_ms`) or were minted their kind's longest
/// life or more ago ([`TTL_MAX_MS`], [`BUCKET_TTL_MAX_MS`]), so none outlives its ceiling
/// whatever its expiry says. A token of any other name is never in it.
pub fn sweep(tokens: &[Listed], now_ms: i64) -> Vec<String> {
    tokens
        .iter()
        .filter(|t| {
            ours(&t.name)
                .is_some_and(|(at, max)| expired(t, now_ms) || at.saturating_add(max) <= now_ms)
        })
        .map(|t| t.id.clone())
        .collect()
}

/// How full the account is.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Room {
    /// Tokens the account holds, of any name, less those [`sweep`] revokes.
    pub held: usize,
    /// Pigeon's own among them, plan and bucket tokens.
    pub minted: usize,
    /// The ceiling.
    pub ceiling: usize,
    /// Mints left under it.
    pub left: usize,
}

/// Whether another token may be minted: the account's records count, of any name (the API's
/// cap counts them all), less those [`sweep`] revokes now. Refused at or over `ceiling`
/// ([`SOFT_CEILING`] unless stored otherwise): the host sweeps, lists again and asks once more.
pub fn ceiling(tokens: &[Listed], now_ms: i64, ceiling: usize) -> Result<Room, Problems> {
    let swept = sweep(tokens, now_ms);
    let held: Vec<&Listed> = tokens.iter().filter(|t| !swept.contains(&t.id)).collect();
    let minted = held.iter().filter(|t| ours(&t.name).is_some()).count();
    let room = Room {
        held: held.len(),
        minted,
        ceiling,
        left: ceiling.saturating_sub(held.len()),
    };
    if room.left == 0 {
        return Err(Problems::one(
            Problem::error(
                codes::CEILING,
                format!(
                    "the account holds {} tokens, at its ceiling of {ceiling}: sweep and try \
                     again",
                    room.held
                ),
            )
            .with("held", room.held)
            .with("ceiling", ceiling),
        ));
    }
    Ok(room)
}
