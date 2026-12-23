//! A provider that asks for fewer requests (0.1.4): Backblaze B2's `503 SlowDown: Your account
//! has made too many requests`, S3's `SlowDown`, any `503` or `429`, and the codes
//! `ServiceUnavailable`, `TooManyRequests`, `Throttling`, `ThrottlingException`,
//! `RequestLimitExceeded` and `RequestThrottled` whatever their status. Such an answer is a
//! throttle, not a failure: [`answer_problem`] makes it a [`codes::SLOW_DOWN`] problem, with the
//! answer's `Retry-After` as its retry hint when it sends one ([`retry_after_ms`]), so a run
//! tells it from a failure ([`throttled`]) and waits patiently instead of counting it.

use pigeon_kit::problem::Next;
use pigeon_kit::{Env, Problem, Problems};

use crate::codes;
use crate::xml::{parse_error, parse_http_date};

/// The error codes that mean "fewer requests", whatever the status they come with.
pub const THROTTLE_CODES: &[&str] = &[
    "SlowDown",
    "ServiceUnavailable",
    "TooManyRequests",
    "Throttling",
    "ThrottlingException",
    "RequestLimitExceeded",
    "RequestThrottled",
];

/// The longest `Retry-After` taken as it is, in milliseconds (a day): a longer one is read as
/// this, so a wrong header never parks a run for longer.
pub const RETRY_AFTER_MAX_MS: u64 = 86_400_000;

/// The first throttled try's longest wait ([`throttle_wait`]); each next one's doubles, to
/// [`THROTTLE_CAP_MS`].
pub const THROTTLE_BASE_MS: u64 = 2_000;
/// The longest wait of the backoff itself.
pub const THROTTLE_CAP_MS: u64 = 120_000;
/// The longest wait a provider's `Retry-After` is taken for: a longer one waits this.
pub const THROTTLE_HINT_MAX_MS: u64 = 300_000;
/// The shortest wait after a throttle: half the base, so a jittered wait is never immediate.
pub const THROTTLE_MIN_MS: u64 = THROTTLE_BASE_MS / 2;

/// The wait before throttled try `tries` (from 1) is asked again: exponential backoff with
/// full jitter, uniform in [`THROTTLE_MIN_MS`] to `THROTTLE_BASE_MS × 2^(tries-1)` (at most
/// [`THROTTLE_CAP_MS`]), drawn from `env`'s randomness for `label` (the same label, the same
/// wait); never shorter than the provider's own `Retry-After` (`hint_ms`, at most
/// [`THROTTLE_HINT_MAX_MS`]).
pub fn throttle_wait(env: &Env, label: &str, tries: u32, hint_ms: u64) -> u64 {
    let doublings = tries.max(1).saturating_sub(1).min(20);
    let ceiling = THROTTLE_BASE_MS
        .saturating_mul(1u64 << doublings)
        .min(THROTTLE_CAP_MS);
    let jittered = THROTTLE_MIN_MS + env.below(label, ceiling - THROTTLE_MIN_MS + 1);
    jittered.max(hint_ms.min(THROTTLE_HINT_MAX_MS))
}

/// Whether an answer of `status` with error code `code` (an `<Error>`'s `<Code>`, or a HEAD's
/// `x-amz-error-code` header) asks for fewer requests.
pub fn is_throttle(status: u16, code: Option<&str>) -> bool {
    status == 429 || status == 503 || code.is_some_and(|c| THROTTLE_CODES.contains(&c.trim()))
}

/// The milliseconds a `Retry-After` header asks to wait: delay-seconds (`120`), or an HTTP date
/// (`Wed, 21 Oct 2015 07:28:00 GMT`) less `now_ms`. None when it does not read; at most
/// [`RETRY_AFTER_MAX_MS`].
pub fn retry_after_ms(header: &str, now_ms: i64) -> Option<u64> {
    let h = header.trim();
    let ms = if let Ok(s) = h.parse::<u64>() {
        s.saturating_mul(1000)
    } else if let Ok(s) = h.parse::<f64>() {
        if !(s.is_finite() && s >= 0.0) {
            return None;
        }
        (s * 1000.0).min(RETRY_AFTER_MAX_MS as f64) as u64
    } else {
        let at = parse_http_date(h)?;
        u64::try_from(at.saturating_sub(now_ms)).unwrap_or(0)
    };
    Some(ms.min(RETRY_AFTER_MAX_MS))
}

/// The `<Code>` of an `<Error>` body, if it has one.
fn error_code(xml: &str) -> Option<String> {
    let start = xml.find("<Code>")? + "<Code>".len();
    let end = xml[start..].find("</Code>")? + start;
    Some(xml[start..end].trim().to_owned())
}

/// A provider's answer of `status` that is not the call's: a [`codes::SLOW_DOWN`] problem when
/// it asks for fewer requests ([`is_throttle`]), with its `Retry-After` (`retry_after`, read at
/// `now_ms`) as the problem's retry hint (`Next::Retry`, 0 when it sends none); else a
/// [`codes::ANSWER`] problem. Its message is [`parse_error`]'s either way.
pub fn answer_problem(status: u16, xml: &str, retry_after: Option<&str>, now_ms: i64) -> Problem {
    let code = error_code(xml);
    throttle_or_answer(
        status,
        code.as_deref(),
        parse_error(status, xml),
        retry_after,
        now_ms,
    )
}

/// [`answer_problem`] for an answer read already: its error `code`, when it has one, and the
/// message to give.
pub fn throttle_or_answer(
    status: u16,
    code: Option<&str>,
    message: impl Into<String>,
    retry_after: Option<&str>,
    now_ms: i64,
) -> Problem {
    if is_throttle(status, code) {
        let after_ms = retry_after
            .and_then(|h| retry_after_ms(h, now_ms))
            .unwrap_or(0);
        Problem::error(codes::SLOW_DOWN, message)
            .retry(after_ms)
            .with("status", status)
    } else {
        Problem::error(codes::ANSWER, message)
    }
}

/// Whether `problems` hold a throttle ([`codes::SLOW_DOWN`]): with the longest wait they ask
/// (their `Retry-After`, 0 when none sent one).
pub fn throttled(problems: &Problems) -> Option<u64> {
    let mut found = None;
    for p in problems.iter().filter(|p| p.code == codes::SLOW_DOWN) {
        let after = match p.next {
            Some(Next::Retry { after_ms }) => after_ms,
            _ => 0,
        };
        found = Some(found.map_or(after, |f: u64| f.max(after)));
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    const B2: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<Error>\n    <Code>SlowDown</Code>\n    <Message>Your account has made too many requests; try again later.</Message>\n</Error>";

    #[test]
    fn b2s_slow_down_is_a_throttle_with_its_message() {
        let p = answer_problem(503, B2, None, 0);
        assert_eq!(p.code, codes::SLOW_DOWN);
        assert_eq!(
            p.message,
            "S3 503 SlowDown: Your account has made too many requests; try again later."
        );
        assert_eq!(p.next, Some(Next::Retry { after_ms: 0 }));
        assert_eq!(throttled(&Problems::one(p)), Some(0));
    }

    #[test]
    fn every_throttle_is_told_from_a_failure() {
        for (status, body) in [
            (503, ""),
            (429, ""),
            (400, "<Error><Code>TooManyRequests</Code></Error>"),
            (500, "<Error><Code>ServiceUnavailable</Code></Error>"),
            (400, "<Error><Code>RequestLimitExceeded</Code></Error>"),
        ] {
            let p = answer_problem(status, body, None, 0);
            assert_eq!(p.code, codes::SLOW_DOWN, "{status} {body}");
        }
        for (status, body) in [
            (500, "<Error><Code>InternalError</Code></Error>"),
            (403, "<Error><Code>SignatureDoesNotMatch</Code></Error>"),
            (404, "<Error><Code>NoSuchKey</Code></Error>"),
        ] {
            let p = answer_problem(status, body, None, 0);
            assert_eq!(p.code, codes::ANSWER, "{status} {body}");
            assert_eq!(p.next, None);
            assert_eq!(throttled(&Problems::one(p)), None);
        }
    }

    #[test]
    fn retry_after_reads_as_seconds_or_a_date() {
        assert_eq!(retry_after_ms("120", 0), Some(120_000));
        assert_eq!(retry_after_ms(" 7 ", 0), Some(7_000));
        assert_eq!(retry_after_ms("1.5", 0), Some(1_500));
        assert_eq!(retry_after_ms("never", 0), None);
        assert_eq!(retry_after_ms("-3", 0), None);
        assert_eq!(retry_after_ms("99999999", 0), Some(RETRY_AFTER_MAX_MS));
        let at = parse_http_date("Wed, 21 Oct 2015 07:28:00 GMT").unwrap();
        assert_eq!(
            retry_after_ms("Wed, 21 Oct 2015 07:28:00 GMT", at - 30_000),
            Some(30_000)
        );
        assert_eq!(
            retry_after_ms("Wed, 21 Oct 2015 07:28:00 GMT", at + 1),
            Some(0)
        );
        let p = answer_problem(503, B2, Some("45"), 0);
        assert_eq!(p.next, Some(Next::Retry { after_ms: 45_000 }));
        let mut ps = Problems::one(p);
        ps.push(answer_problem(429, "", Some("90"), 0));
        assert_eq!(throttled(&ps), Some(90_000));
    }
}
