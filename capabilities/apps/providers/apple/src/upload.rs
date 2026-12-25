//! Sending a build: `buildUploads` holds one, `buildUploadFiles` reserves its archive and says
//! which parts to send where, a `PATCH` declares it whole, and the upload's state says how
//! App Store Connect gets on with it.

use pigeon_kit::Problems;
use serde_json::{Value, json};

use crate::api::{Ask, Method};
use crate::codes::{UPLOAD, no};

/// The most characters of App Store Connect's findings that are kept.
const FOUND_MAX: usize = 400;

/// The uploads of the app with this build number, so one whose answer was lost is found.
pub fn find_upload(app: &str, build_number: u64) -> Ask {
    Ask {
        method: Method::Get,
        path: format!(
            "/v1/apps/{app}/buildUploads?filter[cfBundleVersion]={build_number}&limit=50"
        ),
        body: None,
    }
}

/// [`find_upload`]'s answer: the one of this number and version.
pub fn read_uploads(v: &Value, version: &str, build_number: u64) -> Option<String> {
    let number = build_number.to_string();
    v["data"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|r| {
            r["attributes"]["cfBundleVersion"] == number.as_str()
                && r["attributes"]["cfBundleShortVersionString"] == version
        })
        .and_then(|r| crate::api::made_id(&json!({ "data": r }), "the upload").ok())
}

/// Makes an upload for the app.
pub fn create_upload(app: &str, version: &str, build_number: u64) -> Ask {
    Ask {
        method: Method::Post,
        path: "/v1/buildUploads".to_owned(),
        body: Some(json!({ "data": { "type": "buildUploads",
            "attributes": {
                "cfBundleShortVersionString": version,
                "cfBundleVersion": build_number.to_string(),
                "platform": "IOS",
            },
            "relationships": { "app": { "data": { "type": "apps", "id": app } } } } })),
    }
}

/// Reserves the archive's place in the upload; the answer says which parts to send.
pub fn create_file(upload: &str, size: u64) -> Ask {
    Ask {
        method: Method::Post,
        path: "/v1/buildUploadFiles".to_owned(),
        body: Some(json!({ "data": { "type": "buildUploadFiles",
            "attributes": {
                "assetType": "ASSET", "fileName": "app.ipa", "fileSize": size,
                "uti": "com.apple.ipa",
            },
            "relationships": {
                "buildUpload": { "data": { "type": "buildUploads", "id": upload } } } } })),
    }
}

/// The reserved file as it is now: its parts again, or that it was declared whole.
pub fn read_file(file: &str) -> Ask {
    Ask {
        method: Method::Get,
        path: format!("/v1/buildUploadFiles/{file}"),
        body: None,
    }
}

/// Whether a file's answer says every part arrived and it was declared whole.
pub fn file_whole(v: &Value) -> bool {
    matches!(
        v["data"]["attributes"]["assetDeliveryState"]["state"].as_str(),
        Some("UPLOAD_COMPLETE" | "COMPLETE")
    )
}

/// Declares the archive sent, whole.
pub fn commit_file(file: &str) -> Ask {
    Ask {
        method: Method::Patch,
        path: format!("/v1/buildUploadFiles/{file}"),
        body: Some(json!({ "data": { "type": "buildUploadFiles", "id": file,
            "attributes": { "uploaded": true } } })),
    }
}

/// One part to send: `offset` and `length` of the archive to `url`, with its own headers and
/// never the team's token. The url is a permission by itself: it is not logged.
#[derive(Clone, PartialEq, Eq)]
pub struct Part {
    pub method: String,
    pub url: String,
    pub offset: u64,
    pub length: u64,
    pub headers: Vec<(String, String)>,
}

impl std::fmt::Debug for Part {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Part({}+{})", self.offset, self.length)
    }
}

/// The parts of a file's answer: each an https `PUT` or `POST`, in order, together the whole
/// archive of `size` bytes exactly once.
pub fn parts(v: &Value, size: u64) -> Result<Vec<Part>, Problems> {
    let bad = |why: &str| no(UPLOAD, why);
    let ops = v["data"]["attributes"]["uploadOperations"]
        .as_array()
        .filter(|a| !a.is_empty())
        .ok_or_else(|| bad("App Store Connect asks for no part"))?;
    let mut out = Vec::new();
    for op in ops {
        let part = Part {
            method: op["method"].as_str().unwrap_or("").to_owned(),
            url: op["url"].as_str().unwrap_or("").to_owned(),
            offset: op["offset"]
                .as_u64()
                .ok_or_else(|| bad("a part has no offset"))?,
            length: op["length"]
                .as_u64()
                .ok_or_else(|| bad("a part has no length"))?,
            headers: op["requestHeaders"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|h| {
                    Some((
                        h["name"].as_str()?.to_owned(),
                        h["value"].as_str()?.to_owned(),
                    ))
                })
                .collect(),
        };
        if !matches!(part.method.as_str(), "PUT" | "POST") {
            return Err(bad("a part is sent with neither PUT nor POST"));
        }
        if !part.url.starts_with("https://") {
            return Err(bad("a part does not go over https"));
        }
        out.push(part);
    }
    out.sort_by_key(|p| p.offset);
    let mut at = 0u64;
    for p in &out {
        if p.offset != at || p.length == 0 {
            return Err(bad("the parts do not cover the archive once"));
        }
        at = at
            .checked_add(p.length)
            .ok_or_else(|| bad("the parts do not cover the archive once"))?;
    }
    if at != size {
        return Err(bad("the parts do not cover the archive once"));
    }
    Ok(out)
}

/// An upload and the build it became.
pub fn upload_state(upload: &str) -> Ask {
    Ask {
        method: Method::Get,
        path: format!(
            "/v1/buildUploads/{upload}?include=build&fields[builds]=version,processingState"
        ),
        body: None,
    }
}

/// How far App Store Connect is with an upload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Processing {
    /// Its own word for it, such as `PROCESSING`.
    Going(String),
    /// In TestFlight.
    Done,
    /// Refused, with its findings.
    Refused(String),
}

/// [`upload_state`]'s answer.
pub fn read_state(v: &Value) -> Processing {
    let state = &v["data"]["attributes"]["state"];
    let word = state["state"].as_str().or(state.as_str()).unwrap_or("");
    let build = v["included"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|r| r["type"] == "builds")
        .and_then(|b| b["attributes"]["processingState"].as_str());
    let found = |kinds: &[&str]| -> String {
        let all: Vec<String> = kinds
            .iter()
            .flat_map(|k| state[*k].as_array().into_iter().flatten())
            .map(|d| {
                let t = |k: &str| d[k].as_str().unwrap_or("");
                format!("{} {}{}", t("code"), t("description"), t("message"))
                    .trim()
                    .to_owned()
            })
            .collect();
        all.join("; ").chars().take(FOUND_MAX).collect()
    };
    match (word, build) {
        ("FAILED", _) | (_, Some("FAILED" | "INVALID")) => {
            Processing::Refused(found(&["errors", "warnings"]))
        }
        (_, Some("VALID")) | ("COMPLETE", None) => Processing::Done,
        (w, b) => Processing::Going(b.unwrap_or(w).to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn op(offset: u64, length: u64) -> Value {
        json!({"method": "PUT", "url": "https://upload.example.test/p?sig=x", "offset": offset,
            "length": length, "requestHeaders": [{"name": "Content-Type", "value": "application/octet-stream"}]})
    }

    fn file(ops: Vec<Value>) -> Value {
        json!({"data": {"attributes": {"uploadOperations": ops}}})
    }

    #[test]
    fn the_parts_cover_the_archive_once_in_order() {
        let p = parts(&file(vec![op(5, 5), op(0, 5)]), 10).expect("reads");
        assert_eq!(p.iter().map(|p| p.offset).collect::<Vec<_>>(), [0, 5]);
        assert_eq!(p[0].headers[0].1, "application/octet-stream");
        assert!(
            !format!("{p:?}").contains("sig="),
            "a part's url is not shown"
        );
    }

    #[test]
    fn parts_that_do_not_are_refused() {
        let mut http = op(0, 10);
        http["url"] = json!("http://upload.example.test/p");
        let mut del = op(0, 10);
        del["method"] = json!("DELETE");
        for ops in [
            vec![],
            vec![op(0, 5)],
            vec![op(0, 5), op(6, 4)],
            vec![op(0, 6), op(5, 5)],
            vec![op(0, 0), op(0, 10)],
            vec![op(0, 11)],
            vec![op(0, u64::MAX), op(u64::MAX, 2)],
            vec![http],
            vec![del],
        ] {
            assert_eq!(
                parts(&file(ops), 10).expect_err("refused").codes(),
                ["apps.apple.upload"]
            );
        }
    }

    #[test]
    fn processing_ends_with_the_builds_word() {
        let v = |state: Value, build: Option<&str>| {
            json!({"data": {"attributes": {"state": state}},
            "included": build.map(|b| vec![json!({"type": "builds", "attributes": {"processingState": b}})])})
        };
        assert_eq!(
            read_state(&v(json!({"state": "PROCESSING"}), None)),
            Processing::Going("PROCESSING".into())
        );
        assert_eq!(
            read_state(&v(json!({"state": "COMPLETE"}), Some("PROCESSING"))),
            Processing::Going("PROCESSING".into())
        );
        assert_eq!(
            read_state(&v(json!({"state": "COMPLETE"}), Some("VALID"))),
            Processing::Done
        );
        assert_eq!(read_state(&v(json!("COMPLETE"), None)), Processing::Done);
        assert_eq!(
            read_state(&v(
                json!({"state": "FAILED", "errors": [{"code": "90683", "description": "Missing purpose string"}]}),
                None
            )),
            Processing::Refused("90683 Missing purpose string".into())
        );
    }

    #[test]
    fn an_upload_is_found_by_its_number_and_version() {
        let v = json!({"data": [
            {"id": "u1", "attributes": {"cfBundleVersion": "8", "cfBundleShortVersionString": "0.1.0"}},
            {"id": "u2", "attributes": {"cfBundleVersion": "8", "cfBundleShortVersionString": "0.2.0"}}]});
        assert_eq!(read_uploads(&v, "0.2.0", 8), Some("u2".into()));
        assert_eq!(read_uploads(&v, "0.2.0", 9), None);
    }
}
