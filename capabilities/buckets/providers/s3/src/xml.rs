//! Reading S3 answers: bucket and object listings, version listings, HEAD metadata, error
//! bodies, and a multipart upload's: its upload id, its part list and its completion.

use pigeon_buckets::{Bucket, Listing, Object};
use pigeon_kit::env::Day;
use pigeon_kit::{Problem, Problems};
use serde::{Deserialize, Serialize};

use crate::codes;

fn bad(why: &str) -> Problems {
    Problems::one(Problem::error(codes::ANSWER, why))
}

/// Text with XML's escapes undone: the five named entities and numeric character references
/// (`&#39;`, `&#x27;`), as S3-compatible providers write them in listings.
pub fn unescape(s: &str) -> String {
    decode_refs(s, true)
}

/// Text escaped for XML: `&`, `<`, `>`, `"` and `'` as their named entities.
pub fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c => out.push(c),
        }
    }
    out
}

/// `s` with only its numeric character references decoded: repairs a key recorded by a reader
/// that decoded the named entities but not these.
pub fn decode_numeric_refs(s: &str) -> String {
    decode_refs(s, false)
}

fn decode_refs(s: &str, named: bool) -> String {
    const NAMED: [(&str, char); 5] = [
        ("&amp;", '&'),
        ("&lt;", '<'),
        ("&gt;", '>'),
        ("&quot;", '"'),
        ("&apos;", '\''),
    ];
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        if named && let Some((e, c)) = NAMED.iter().find(|(e, _)| rest.starts_with(e)) {
            out.push(*c);
            rest = &rest[e.len()..];
            continue;
        }
        if let Some((c, len)) = numeric_ref(rest) {
            out.push(c);
            rest = &rest[len..];
            continue;
        }
        out.push('&');
        rest = &rest[1..];
    }
    out.push_str(rest);
    out
}

fn numeric_ref(s: &str) -> Option<(char, usize)> {
    let body = s.strip_prefix("&#")?;
    let end = body.find(';').filter(|&e| e > 0 && e <= 8)?;
    let digits = &body[..end];
    let code = match digits.strip_prefix(['x', 'X']) {
        Some(hex) if !hex.is_empty() && hex.bytes().all(|b| b.is_ascii_hexdigit()) => {
            u32::from_str_radix(hex, 16).ok()?
        }
        None if digits.bytes().all(|b| b.is_ascii_digit()) => digits.parse().ok()?,
        _ => return None,
    };
    Some((char::from_u32(code)?, end + 3))
}

fn blocks<'a>(xml: &'a str, tag: &str) -> Vec<&'a str> {
    let (open, close) = (format!("<{tag}>"), format!("</{tag}>"));
    let mut out = Vec::new();
    let mut rest = xml;
    while let Some(i) = rest.find(&open) {
        let after = &rest[i + open.len()..];
        match after.find(&close) {
            Some(j) => {
                out.push(&after[..j]);
                rest = &after[j + close.len()..];
            }
            None => break,
        }
    }
    out
}

fn first(xml: &str, tag: &str) -> Option<String> {
    blocks(xml, tag).first().map(|s| unescape(s))
}

/// Reads a `ListAllMyBucketsResult`.
pub fn parse_list_buckets(xml: &str) -> Result<Vec<Bucket>, Problems> {
    if !xml.contains("<ListAllMyBucketsResult") {
        return Err(bad("the answer is not a bucket list"));
    }
    Ok(blocks(xml, "Bucket")
        .into_iter()
        .filter_map(|b| {
            Some(Bucket {
                name: first(b, "Name")?,
                created: first(b, "CreationDate").unwrap_or_default(),
            })
        })
        .collect())
}

/// Reads a ListObjectsV2 `ListBucketResult`.
pub fn parse_list_objects(xml: &str) -> Result<Listing, Problems> {
    if !xml.contains("<ListBucketResult") {
        return Err(bad("the answer is not an object list"));
    }
    let objects = blocks(xml, "Contents")
        .into_iter()
        .filter_map(|c| {
            Some(Object {
                key: first(c, "Key")?,
                size: first(c, "Size").and_then(|s| s.trim().parse().ok())?,
                etag: first(c, "ETag").unwrap_or_default().replace('"', ""),
                last_modified: first(c, "LastModified").unwrap_or_default(),
            })
        })
        .collect();
    let prefixes = blocks(xml, "CommonPrefixes")
        .into_iter()
        .filter_map(|c| first(c, "Prefix"))
        .collect();
    let truncated = first(xml, "IsTruncated").is_some_and(|t| t.trim() == "true");
    let next = if truncated {
        first(xml, "NextContinuationToken")
    } else {
        None
    };
    Ok(Listing {
        objects,
        prefixes,
        next,
    })
}

/// Whether a `ListVersionsResult` holds no version and no delete marker.
pub fn versions_empty(xml: &str) -> Result<bool, Problems> {
    if !xml.contains("<ListVersionsResult") {
        return Err(bad("the answer is not a version list"));
    }
    Ok(!xml.contains("<Version>") && !xml.contains("<DeleteMarker>"))
}

/// `S3 {status} {Code}: {Message}` from an `<Error>` body, at most 200 characters.
pub fn parse_error(status: u16, xml: &str) -> String {
    let text = match (first(xml, "Code"), first(xml, "Message")) {
        (Some(c), Some(m)) => format!("S3 {status} {c}: {m}"),
        (Some(c), None) => format!("S3 {status} {c}"),
        _ => format!("S3 {status}"),
    };
    text.chars().take(200).collect()
}

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// Milliseconds since the epoch of an HTTP date (`Wed, 21 Oct 2015 07:28:00 GMT`, or with
/// `+0000`, as RFC 2822 allows).
pub fn parse_http_date(s: &str) -> Option<i64> {
    let s = s.trim();
    let rest = match s.split_once(',') {
        Some((_, r)) => r.trim(),
        None => s,
    };
    let mut parts = rest.split_ascii_whitespace();
    let day: u32 = parts.next()?.parse().ok()?;
    let month_name = parts.next()?;
    let month = MONTHS.iter().position(|m| *m == month_name)? as u32 + 1;
    let year: i64 = parts.next()?.parse().ok()?;
    let clock = parts.next()?;
    let zone = parts.next().unwrap_or("GMT");
    if parts.next().is_some() {
        return None;
    }
    let offset_min: i64 = match zone {
        "GMT" | "UT" | "UTC" | "Z" => 0,
        z if z.len() == 5 && (z.starts_with('+') || z.starts_with('-')) => {
            let h: i64 = z[1..3].parse().ok()?;
            let m: i64 = z[3..5].parse().ok()?;
            let v = h * 60 + m;
            if z.starts_with('-') { -v } else { v }
        }
        _ => return None,
    };
    let mut hms = clock.split(':');
    let h: i64 = hms.next()?.parse().ok()?;
    let m: i64 = hms.next()?.parse().ok()?;
    let sec: i64 = hms.next().unwrap_or("0").parse().ok()?;
    if hms.next().is_some()
        || !(1..=31).contains(&day)
        || !(1000..=9999).contains(&year)
        || h > 23
        || m > 59
        || sec > 60
    {
        return None;
    }
    let date = Day::from_ymd(year, month, day);
    if date.ymd() != (year, month, day) {
        return None;
    }
    Some(date.start_ms() + ((h * 60 + m - offset_min) * 60 + sec) * 1000)
}

/// `ms` as RFC 3339 in UTC with milliseconds: how HEAD times are written.
pub fn rfc3339_millis(ms: i64) -> String {
    let day = Day::of_ms(ms);
    let rem = ms - day.start_ms();
    format!(
        "{day}T{:02}:{:02}:{:02}.{:03}Z",
        rem / 3_600_000,
        rem % 3_600_000 / 60_000,
        rem % 60_000 / 1000,
        rem % 1000
    )
}

/// HEAD metadata in the same form as a listing's object. `content_length` is the stored size.
pub fn parse_head_object(
    key: &str,
    content_length: &str,
    etag: &str,
    last_modified: &str,
) -> Result<Object, Problems> {
    let invalid = || bad("the provider answered invalid object metadata");
    let size = content_length
        .parse::<u64>()
        .ok()
        .filter(|_| content_length.bytes().all(|b| b.is_ascii_digit()))
        .ok_or_else(invalid)?;
    let etag = etag.replace('"', "");
    if etag.is_empty() || etag.len() > 1024 {
        return Err(invalid());
    }
    let ms = parse_http_date(last_modified).ok_or_else(invalid)?;
    Ok(Object {
        key: key.into(),
        size,
        etag,
        last_modified: rfc3339_millis(ms),
    })
}

/// One part of a multipart upload, as ListParts gives it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Part {
    pub number: u32,
    /// As the provider gave it, quotes and all: what [`crate::complete_body`] sends back.
    pub etag: String,
    pub size: u64,
}

/// A page of ListParts: its parts, and the marker of the next page when it is truncated.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Parts {
    pub parts: Vec<Part>,
    pub next: Option<u32>,
}

/// The `UploadId` of an `InitiateMultipartUploadResult`.
pub fn parse_initiate_multipart(xml: &str) -> Result<String, Problems> {
    if !xml.contains("<InitiateMultipartUploadResult") {
        return Err(bad("the answer is not a started multipart upload"));
    }
    first(xml, "UploadId")
        .map(|u| u.trim().to_string())
        .filter(|u| !u.is_empty())
        .ok_or_else(|| bad("the started multipart upload has no upload id"))
}

/// The ETag of a `CompleteMultipartUploadResult`, its quotes removed as a listing's are. S3
/// can answer status 200 and then an `<Error>` body when completing fails late: that is an
/// error too (`buckets.s3.answer`, its text [`parse_error`]'s, its S3 code in `data.s3_code`).
pub fn parse_complete_multipart(xml: &str) -> Result<String, Problems> {
    if xml.contains("<Error>") {
        let mut p = Problem::error(codes::ANSWER, parse_error(200, xml));
        if let Some(c) = first(xml, "Code") {
            p = p.with("s3_code", c);
        }
        return Err(Problems::one(p));
    }
    if !xml.contains("<CompleteMultipartUploadResult") {
        return Err(bad("the answer is not a completed multipart upload"));
    }
    first(xml, "ETag")
        .map(|e| e.replace('"', "").trim().to_string())
        .filter(|e| !e.is_empty())
        .ok_or_else(|| bad("the completed multipart upload has no ETag"))
}

/// Reads a `ListPartsResult`. A part without a number (1 to 10000), an ETag or a size is
/// refused, as is a truncated page without a `NextPartNumberMarker` (it would be read again
/// and again).
pub fn parse_list_parts(xml: &str) -> Result<Parts, Problems> {
    if !xml.contains("<ListPartsResult") {
        return Err(bad("the answer is not a part list"));
    }
    let invalid = || bad("the provider answered an invalid part");
    let mut parts = Vec::new();
    for b in blocks(xml, "Part") {
        let number = first(b, "PartNumber")
            .and_then(|n| n.trim().parse::<u32>().ok())
            .filter(|n| (1..=10_000).contains(n))
            .ok_or_else(invalid)?;
        let etag = first(b, "ETag")
            .map(|e| e.trim().to_string())
            .filter(|e| !e.is_empty())
            .ok_or_else(invalid)?;
        let size = first(b, "Size")
            .and_then(|s| s.trim().parse::<u64>().ok())
            .ok_or_else(invalid)?;
        parts.push(Part { number, etag, size });
    }
    let truncated = first(xml, "IsTruncated").is_some_and(|t| t.trim() == "true");
    let next = if truncated {
        Some(
            first(xml, "NextPartNumberMarker")
                .and_then(|n| n.trim().parse::<u32>().ok())
                .ok_or_else(|| bad("a truncated part list has no next marker"))?,
        )
    } else {
        None
    };
    Ok(Parts { parts, next })
}

/// The `etag` of an answer's headers (any case), trimmed and as given, quotes and all: what
/// an UploadPart answers and [`crate::complete_body`] sends back. Missing or empty is
/// `buckets.s3.answer`.
pub fn etag_of(headers: &[(String, String)]) -> Result<String, Problems> {
    headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("etag"))
        .map(|(_, v)| v.trim().to_string())
        .filter(|v| !v.is_empty() && v != "\"\"")
        .ok_or_else(|| bad("the answer has no ETag"))
}
