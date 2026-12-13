//! Cloudflare's Super Slurper API, as data: the paths ([`Call`]), the body that creates a job
//! ([`CreateJob`]) and what each call answers ([`Envelope`], [`Created`], [`Job`],
//! [`Progress`], [`LogEntry`]). Pure: the host sends the calls, with the account's token.
//!
//! Field names are from Cloudflare's API reference (developers.cloudflare.com/api/resources/r2/
//! subresources/super_slurper/, 2026-12). Every field of an answer is optional there, so each
//! one defaults here. Where the reference is silent, the doc comment says so.

use std::fmt;

use pigeon_kit::{Problem, Problems};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::codes;

/// The most log entries one page of `…/logs` returns (`limit`'s maximum).
pub const LOG_PAGE_MAX: u32 = 50;

/// The status of `POST …/slurper/jobs` when the account already runs as many jobs as it may
/// ("Maximum number of concurrent jobs reached"): the start waits and asks again. The
/// reference does not say how many that is. (For `…/pause`, the reference names 409 "Job is
/// not paused"; it is not this.)
pub const CONCURRENT_LIMIT: u16 = 409;

/// An HTTP method.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum Method {
    Get,
    Post,
    Put,
}

/// One call: its method and path under `https://api.cloudflare.com/client/v4`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Call {
    pub method: Method,
    pub path: String,
}

/// The API's base URL.
pub const API: &str = "https://api.cloudflare.com/client/v4";

/// Whether `s` may stand in a path: an account id (32 lowercase hex) or a job id. The
/// reference does not say a job id's shape, so any of `A-Z a-z 0-9 - _` is taken.
fn segment_ok(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn segments(account: &str, job: Option<&str>) -> Result<(), Problems> {
    let mut out = Problems::new();
    let account_ok = account.len() == 32
        && account
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
    if !account_ok {
        out.push(
            Problem::error(
                codes::SLURPER,
                format!("`{account}` is not an account id: 32 lowercase hex digits"),
            )
            .with("account", account),
        );
    }
    if let Some(job) = job
        && !segment_ok(job)
    {
        out.push(
            Problem::error(
                codes::SLURPER,
                format!("`{job}` is not a job id: letters, digits, `-` and `_`"),
            )
            .with("job", job),
        );
    }
    out.into_result(())
}

impl Call {
    fn at(method: Method, account: &str, job: Option<&str>, tail: &str) -> Result<Call, Problems> {
        segments(account, job)?;
        let mut path = format!("/accounts/{account}/slurper/jobs");
        if let Some(job) = job {
            path.push('/');
            path.push_str(job);
        }
        path.push_str(tail);
        Ok(Call { method, path })
    }

    /// `POST /accounts/{account}/slurper/jobs`, with a [`CreateJob`] body: answered
    /// [`Created`], or [`CONCURRENT_LIMIT`].
    pub fn create(account: &str) -> Result<Call, Problems> {
        Call::at(Method::Post, account, None, "")
    }

    /// `GET …/jobs/{job}`: answered [`Job`].
    pub fn get(account: &str, job: &str) -> Result<Call, Problems> {
        Call::at(Method::Get, account, Some(job), "")
    }

    /// `GET …/jobs/{job}/progress`: answered [`Progress`].
    pub fn progress(account: &str, job: &str) -> Result<Call, Problems> {
        Call::at(Method::Get, account, Some(job), "/progress")
    }

    /// `GET …/jobs/{job}/logs?limit=…&offset=…`: answered a list of [`LogEntry`]. `limit` is
    /// kept to 1 to [`LOG_PAGE_MAX`]. The reference does not say what `offset` counts; it is
    /// taken as entries already read, oldest first.
    pub fn logs(account: &str, job: &str, offset: u64, limit: u32) -> Result<Call, Problems> {
        let limit = limit.clamp(1, LOG_PAGE_MAX);
        Call::at(
            Method::Get,
            account,
            Some(job),
            &format!("/logs?limit={limit}&offset={offset}"),
        )
    }

    /// `PUT …/jobs/{job}/pause`, no body.
    pub fn pause(account: &str, job: &str) -> Result<Call, Problems> {
        Call::at(Method::Put, account, Some(job), "/pause")
    }

    /// `PUT …/jobs/{job}/resume`, no body.
    pub fn resume(account: &str, job: &str) -> Result<Call, Problems> {
        Call::at(Method::Put, account, Some(job), "/resume")
    }

    /// `PUT …/jobs/{job}/abort`, no body.
    pub fn abort(account: &str, job: &str) -> Result<Call, Problems> {
        Call::at(Method::Put, account, Some(job), "/abort")
    }

    /// `PUT /accounts/{account}/slurper/{side}/connectivity-precheck`, with the side's body (a
    /// [`Target`], or a [`Source`]): answered [`Connectivity`]. Whether Super Slurper can use
    /// the side's credentials, before a job is created with them.
    pub fn precheck(account: &str, side: PrecheckSide) -> Result<Call, Problems> {
        segments(account, None)?;
        Ok(Call {
            method: Method::Put,
            path: format!(
                "/accounts/{account}/slurper/{}/connectivity-precheck",
                side.as_str()
            ),
        })
    }

    /// The full URL.
    pub fn url(&self) -> String {
        format!("{API}{}", self.path)
    }
}

/// An S3 or R2 key pair. Its `Debug` hides the secret; it is never kept in a run's state.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Secret {
    pub access_key_id: String,
    pub secret_access_key: String,
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Secret")
            .field("access_key_id", &self.access_key_id)
            .field("secret_access_key", &"<redacted>")
            .finish()
    }
}

/// A Google Cloud service account's key. Its `Debug` hides the private key.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GcsSecret {
    pub client_email: String,
    pub private_key: String,
}

impl fmt::Debug for GcsSecret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GcsSecret")
            .field("client_email", &self.client_email)
            .field("private_key", &"<redacted>")
            .finish()
    }
}

/// Where an R2 bucket lives.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Jurisdiction {
    #[default]
    Default,
    Eu,
    Us,
    Fedramp,
}

/// The vendor of a job's source.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Vendor {
    /// Amazon S3 or any S3-compatible store, by its `endpoint`. Backblaze B2 is taken as this
    /// with B2's S3 endpoint: Super Slurper's precheck refuses B2's
    /// `https://s3.<region>.backblazeb2.com` and takes the bucket in the host,
    /// `https://<bucket>.s3.<region>.backblazeb2.com` ([`Source::bucket_in_host`]; seen live,
    /// December 2026).
    S3,
    Gcs,
    R2,
}

impl Source {
    /// The same S3 source with its bucket in its endpoint's host
    /// (`https://<bucket>.<host>…`), which Super Slurper takes for Backblaze B2 where it
    /// refuses the bucket apart. None for another vendor, no endpoint, an endpoint whose host
    /// already starts with the bucket, or one that is not `https://`.
    pub fn bucket_in_host(&self) -> Option<Source> {
        let Source::S3 {
            bucket,
            endpoint: Some(endpoint),
            ..
        } = self
        else {
            return None;
        };
        let rest = endpoint.strip_prefix("https://")?;
        if rest.is_empty() || bucket.is_empty() || rest.starts_with(&format!("{bucket}.")) {
            return None;
        }
        let mut s = self.clone();
        if let Source::S3 { endpoint, .. } = &mut s {
            *endpoint = Some(format!("https://{bucket}.{rest}"));
        }
        Some(s)
    }
}

/// A job's source, as the create body sends it. On the wire: `{"vendor": "s3" | "gcs" | "r2",
/// …}`. `keys` copies only those keys; `pathPrefix` only keys under it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "vendor", rename_all = "lowercase")]
pub enum Source {
    #[serde(rename_all = "camelCase")]
    S3 {
        bucket: String,
        /// `https://` only. None is Amazon S3.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        endpoint: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        region: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path_prefix: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        keys: Option<Vec<String>>,
        secret: Secret,
    },
    #[serde(rename_all = "camelCase")]
    Gcs {
        bucket: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path_prefix: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        keys: Option<Vec<String>>,
        secret: GcsSecret,
    },
    #[serde(rename_all = "camelCase")]
    R2 {
        bucket: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        jurisdiction: Option<Jurisdiction>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path_prefix: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        keys: Option<Vec<String>>,
        secret: Secret,
    },
}

/// The vendor of a job's target: R2 only.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TargetVendor {
    #[default]
    R2,
}

/// A job's target: an R2 bucket and S3 credentials that may write it (a bucket token's,
/// `cloud.tokens::s3_credentials`). The reference does not say whether the bucket must exist
/// first; the run creates it before the job, so it does.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Target {
    pub vendor: TargetVendor,
    pub bucket: String,
    pub secret: Secret,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jurisdiction: Option<Jurisdiction>,
}

/// The body of `POST /accounts/{account}/slurper/jobs`. `overwrite` defaults to `true` at
/// Cloudflare, so it is always sent; [`CreateJob::new`] sends `false`: an object already in the
/// target is skipped, never replaced.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreateJob {
    pub overwrite: bool,
    pub source: Source,
    pub target: Target,
}

impl CreateJob {
    /// A job that copies `source` into `target`, never overwriting. Refused: a source endpoint
    /// that is not `https://` (the reference requires it), an empty bucket, or an empty key.
    pub fn new(source: Source, target: Target) -> Result<CreateJob, Problems> {
        let mut out = Problems::new();
        let (bucket, endpoint, secret) = match &source {
            Source::S3 {
                bucket,
                endpoint,
                secret,
                ..
            } => (bucket, endpoint.as_deref(), Some(secret)),
            Source::Gcs { bucket, .. } => (bucket, None, None),
            Source::R2 { bucket, secret, .. } => (bucket, None, Some(secret)),
        };
        if bucket.is_empty() {
            out.push(
                Problem::error(codes::SLURPER, "the source names its bucket")
                    .at_path("source.bucket"),
            );
        }
        if let Some(e) = endpoint
            && !https(e)
        {
            out.push(
                Problem::error(codes::SLURPER, format!("`{e}` is not an https:// endpoint"))
                    .at_path("source.endpoint"),
            );
        }
        for (at, s) in [
            ("source.secret", secret),
            ("target.secret", Some(&target.secret)),
        ] {
            if s.is_some_and(|s| s.access_key_id.is_empty() || s.secret_access_key.is_empty()) {
                out.push(Problem::error(codes::SLURPER, "a key pair is empty").at_path(at));
            }
        }
        if target.bucket.is_empty() {
            out.push(
                Problem::error(codes::SLURPER, "the target names its bucket")
                    .at_path("target.bucket"),
            );
        }
        out.into_result(CreateJob {
            overwrite: false,
            source,
            target,
        })
    }
}

/// Whether `e` is an `https://` URL with a host.
pub fn https(e: &str) -> bool {
    e.strip_prefix("https://").is_some_and(|rest| {
        let host = rest.split('/').next().unwrap_or("");
        !host.is_empty() && !rest.bytes().any(|b| b.is_ascii_whitespace())
    })
}

/// One error of an answer.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiError {
    #[serde(default)]
    pub code: u32,
    #[serde(default)]
    pub message: String,
}

/// The side of a job a precheck tries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrecheckSide {
    Source,
    Target,
}

impl PrecheckSide {
    pub fn as_str(self) -> &'static str {
        match self {
            PrecheckSide::Source => "source",
            PrecheckSide::Target => "target",
        }
    }
}

/// A precheck's answer: `success` or `error`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Connectivity {
    #[serde(default)]
    pub connectivity_status: String,
}

impl Connectivity {
    pub fn ok(&self) -> bool {
        self.connectivity_status == "success"
    }
}

/// Every answer's envelope. Super Slurper answers some reads bare (a list of jobs as `[]`,
/// seen December 2026): [`Envelope::read`] takes those too.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Envelope<T> {
    #[serde(default)]
    pub success: bool,
    #[serde(default)]
    pub errors: Vec<ApiError>,
    #[serde(default)]
    pub messages: Vec<Value>,
    #[serde(default = "none")]
    pub result: Option<T>,
}

fn none<T>() -> Option<T> {
    None
}

impl<T: serde::de::DeserializeOwned> Envelope<T> {
    /// An answer read: its `result` when it succeeded, else its errors as problems.
    pub fn read(value: &Value) -> Result<T, Problems> {
        let enveloped = value
            .as_object()
            .is_some_and(|o| o.contains_key("success") || o.contains_key("errors"));
        if !enveloped && let Ok(bare) = serde_json::from_value::<T>(value.clone()) {
            return Ok(bare);
        }
        let e: Envelope<T> = serde_json::from_value(value.clone()).map_err(|e| {
            Problems::one(Problem::error(
                codes::SLURPER,
                format!("Super Slurper's answer does not read: {e}"),
            ))
        })?;
        match (e.success, e.result) {
            (true, Some(r)) => Ok(r),
            _ => {
                let said: Vec<String> = e
                    .errors
                    .iter()
                    .map(|x| format!("{} ({})", x.message, x.code))
                    .collect();
                Err(Problems::one(Problem::error(
                    codes::SLURPER,
                    if said.is_empty() {
                        "Super Slurper answered without a result".to_owned()
                    } else {
                        format!("Super Slurper refused: {}", said.join("; "))
                    },
                )))
            }
        }
    }
}

/// What a job's create answers.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Created {
    #[serde(default)]
    pub id: String,
}

/// A job's status.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    #[default]
    Running,
    Paused,
    Aborted,
    Completed,
}

impl Status {
    /// Whether the job has ended and will not move again.
    pub fn ended(self) -> bool {
        matches!(self, Status::Aborted | Status::Completed)
    }
}

/// A job's source as `GET …/jobs/{job}` shows it: no secret. `region` is not in the
/// reference's answer.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JobSource {
    #[serde(default = "none")]
    pub vendor: Option<Vendor>,
    #[serde(default)]
    pub bucket: String,
    #[serde(default)]
    pub endpoint: Option<String>,
    #[serde(default)]
    pub path_prefix: Option<String>,
    #[serde(default)]
    pub keys: Option<Vec<String>>,
    #[serde(default)]
    pub jurisdiction: Option<Jurisdiction>,
}

/// A job's target as `GET …/jobs/{job}` shows it: no secret.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobTarget {
    #[serde(default)]
    pub vendor: TargetVendor,
    #[serde(default)]
    pub bucket: String,
    #[serde(default)]
    pub jurisdiction: Option<Jurisdiction>,
}

/// `GET …/jobs/{job}`. Times are strings; the reference does not give their format.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Job {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub finished_at: Option<String>,
    #[serde(default)]
    pub overwrite: bool,
    #[serde(default)]
    pub status: Status,
    #[serde(default)]
    pub source: JobSource,
    #[serde(default)]
    pub target: JobTarget,
}

/// `GET …/jobs/{job}/progress`: the job's counts. `objects` is taken as the objects found so
/// far in the source; the reference does not say whether it is final before the job completes.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Progress {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub status: Status,
    #[serde(default)]
    pub objects: u64,
    #[serde(default)]
    pub transferred_objects: u64,
    #[serde(default)]
    pub skipped_objects: u64,
    #[serde(default)]
    pub failed_objects: u64,
}

/// What a log entry says.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LogType {
    MigrationStart,
    MigrationComplete,
    MigrationAbort,
    MigrationError,
    MigrationPause,
    MigrationResume,
    MigrationErrorFailedContinuation,
    ImportErrorRetryExhaustion,
    ImportSkippedStorageClass,
    ImportSkippedOversized,
    ImportSkippedEmptyObject,
    ImportSkippedUnsupportedContentType,
    ImportSkippedExcludedContentType,
    ImportSkippedInvalidMedia,
    ImportSkippedRequiresRetrieval,
    /// A type this version does not know.
    #[serde(other)]
    Other,
}

/// What a log entry means for the run.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Means {
    /// An object was not copied: its retries ran out.
    Failed,
    /// An object was skipped (its storage class, size, emptiness, content type or media).
    Skipped,
    /// The job itself went wrong.
    JobError,
    /// The job started, paused, resumed, completed or was aborted.
    JobEvent,
}

impl LogType {
    /// What it means for the run. A type this version does not know is a job event, kept
    /// with its message.
    pub fn means(self) -> Means {
        use LogType::*;
        match self {
            ImportErrorRetryExhaustion => Means::Failed,
            ImportSkippedStorageClass
            | ImportSkippedOversized
            | ImportSkippedEmptyObject
            | ImportSkippedUnsupportedContentType
            | ImportSkippedExcludedContentType
            | ImportSkippedInvalidMedia
            | ImportSkippedRequiresRetrieval => Means::Skipped,
            MigrationError | MigrationErrorFailedContinuation => Means::JobError,
            MigrationStart | MigrationComplete | MigrationAbort | MigrationPause
            | MigrationResume | Other => Means::JobEvent,
        }
    }
}

/// One entry of `GET …/jobs/{job}/logs`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LogEntry {
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub job: String,
    pub log_type: LogType,
    #[serde(default)]
    pub message: Option<String>,
    #[serde(default)]
    pub object_key: Option<String>,
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const ACCOUNT: &str = "00000000000000000000000000000001";

    fn secret(id: &str) -> Secret {
        Secret {
            access_key_id: id.into(),
            secret_access_key: "s".into(),
        }
    }

    #[test]
    fn a_source_takes_its_bucket_into_its_host() {
        let s3 = |endpoint: Option<&str>| Source::S3 {
            bucket: "photos-a".into(),
            endpoint: endpoint.map(str::to_owned),
            region: Some("eu-central-003".into()),
            path_prefix: None,
            keys: None,
            secret: secret("k"),
        };
        let b = s3(Some("https://s3.eu-central-003.example.test"))
            .bucket_in_host()
            .expect("moved");
        let Source::S3 {
            endpoint, bucket, ..
        } = &b
        else {
            panic!("{b:?}")
        };
        assert_eq!(
            endpoint.as_deref(),
            Some("https://photos-a.s3.eu-central-003.example.test")
        );
        assert_eq!(bucket, "photos-a");
        assert_eq!(b.bucket_in_host(), None);
        assert_eq!(s3(None).bucket_in_host(), None);
        assert_eq!(s3(Some("http://s3.example.test")).bucket_in_host(), None);
    }

    #[test]
    fn a_precheck_tries_one_side() {
        let c = Call::precheck(ACCOUNT, PrecheckSide::Target).expect("a call");
        assert_eq!(c.method, Method::Put);
        assert_eq!(
            c.path,
            format!("/accounts/{ACCOUNT}/slurper/target/connectivity-precheck")
        );
        let c = Call::precheck(ACCOUNT, PrecheckSide::Source).expect("a call");
        assert!(c.path.ends_with("/slurper/source/connectivity-precheck"));
        assert!(Call::precheck("nope", PrecheckSide::Source).is_err());
        let ok: Connectivity =
            Envelope::read(&json!({"success": true, "result": {"connectivityStatus": "success"}}))
                .expect("reads");
        assert!(ok.ok());
        let no: Connectivity =
            Envelope::read(&json!({"connectivityStatus": "error"})).expect("reads");
        assert!(!no.ok());
    }

    #[test]
    fn a_bare_answer_reads_and_a_refusal_says_why() {
        let jobs: Vec<Value> = Envelope::read(&json!([])).expect("a bare list reads");
        assert!(jobs.is_empty());
        let e = Envelope::<Created>::read(&json!({"success": false, "errors": [{"code": 10000, "message": "Authentication error"}]}))
            .expect_err("refused");
        assert!(
            e.to_string().contains("Authentication error (10000)"),
            "{e}"
        );
    }

    #[test]
    fn the_paths() {
        let base = format!("/accounts/{ACCOUNT}/slurper/jobs");
        let call = |c: Result<Call, Problems>| {
            let c = c.expect("a call");
            (c.method, c.path)
        };
        assert_eq!(call(Call::create(ACCOUNT)), (Method::Post, base.clone()));
        assert_eq!(
            call(Call::get(ACCOUNT, "j-1")),
            (Method::Get, format!("{base}/j-1"))
        );
        assert_eq!(
            call(Call::progress(ACCOUNT, "j-1")),
            (Method::Get, format!("{base}/j-1/progress"))
        );
        assert_eq!(
            call(Call::logs(ACCOUNT, "j-1", 100, 500)),
            (Method::Get, format!("{base}/j-1/logs?limit=50&offset=100"))
        );
        assert_eq!(
            call(Call::logs(ACCOUNT, "j-1", 0, 0)),
            (Method::Get, format!("{base}/j-1/logs?limit=1&offset=0"))
        );
        for (c, tail) in [
            (Call::pause(ACCOUNT, "j-1"), "pause"),
            (Call::resume(ACCOUNT, "j-1"), "resume"),
            (Call::abort(ACCOUNT, "j-1"), "abort"),
        ] {
            assert_eq!(call(c), (Method::Put, format!("{base}/j-1/{tail}")));
        }
        assert_eq!(
            Call::create(ACCOUNT).expect("call").url(),
            format!("https://api.cloudflare.com/client/v4{base}")
        );
        assert_eq!(
            serde_json::to_value(Method::Put).expect("json"),
            json!("PUT")
        );
    }

    #[test]
    fn a_path_takes_no_stray_segment() {
        assert!(Call::create("ACCOUNT").is_err());
        assert!(Call::create(&ACCOUNT.replace('0', "/")).is_err());
        for bad in ["", "../x", "a/b", "a?b", "a b"] {
            assert!(Call::progress(ACCOUNT, bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_create_body_from_b2_never_overwrites() {
        let body = CreateJob::new(
            Source::S3 {
                bucket: "photos-a".into(),
                endpoint: Some("https://s3.eu-central-003.backblazeb2.com".into()),
                region: Some("eu-central-003".into()),
                path_prefix: Some("2026/".into()),
                keys: None,
                secret: secret("b2-key"),
            },
            Target {
                vendor: TargetVendor::R2,
                bucket: "home-a-temp-photos-a-2026-12-13".into(),
                secret: secret("token-id"),
                jurisdiction: None,
            },
        )
        .expect("a body");
        assert_eq!(
            serde_json::to_value(&body).expect("json"),
            json!({
                "overwrite": false,
                "source": {
                    "vendor": "s3",
                    "bucket": "photos-a",
                    "endpoint": "https://s3.eu-central-003.backblazeb2.com",
                    "region": "eu-central-003",
                    "pathPrefix": "2026/",
                    "secret": {"accessKeyId": "b2-key", "secretAccessKey": "s"}
                },
                "target": {
                    "vendor": "r2",
                    "bucket": "home-a-temp-photos-a-2026-12-13",
                    "secret": {"accessKeyId": "token-id", "secretAccessKey": "s"}
                }
            })
        );
        let back: CreateJob =
            serde_json::from_value(serde_json::to_value(&body).expect("json")).expect("reads");
        assert_eq!(back, body);
        assert!(!format!("{body:?}").contains("secretAccessKey: \"s\""));
        assert!(format!("{:?}", secret("x")).contains("<redacted>"));
    }

    #[test]
    fn gcs_and_r2_sources_and_a_jurisdiction() {
        let gcs: Source = serde_json::from_value(json!({
            "vendor": "gcs", "bucket": "b", "pathPrefix": "p/",
            "secret": {"clientEmail": "svc@example.test", "privateKey": "k"}
        }))
        .expect("gcs");
        assert!(
            matches!(gcs, Source::Gcs { ref path_prefix, .. } if path_prefix.as_deref() == Some("p/"))
        );
        assert!(!format!("{gcs:?}").contains("\"k\""));
        let r2: Source = serde_json::from_value(json!({
            "vendor": "r2", "bucket": "b", "jurisdiction": "eu", "keys": ["a", "b"],
            "secret": {"accessKeyId": "i", "secretAccessKey": "s"}
        }))
        .expect("r2");
        assert!(
            matches!(r2, Source::R2 { jurisdiction: Some(Jurisdiction::Eu), ref keys, .. } if keys.as_ref().map(Vec::len) == Some(2))
        );
    }

    #[test]
    fn a_create_body_is_checked() {
        let target = |b: &str| Target {
            vendor: TargetVendor::R2,
            bucket: b.into(),
            secret: secret("t"),
            jurisdiction: None,
        };
        let s3 = |endpoint: &str, bucket: &str, key: &str| Source::S3 {
            bucket: bucket.into(),
            endpoint: Some(endpoint.into()),
            region: None,
            path_prefix: None,
            keys: None,
            secret: secret(key),
        };
        let paths = |r: Result<CreateJob, Problems>| {
            r.expect_err("refused")
                .iter()
                .filter_map(|p| match &p.at {
                    Some(pigeon_kit::Location::Path(path)) => Some(path.clone()),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(
            paths(CreateJob::new(
                s3("http://s3.example.test", "b", "k"),
                target("t")
            )),
            ["source.endpoint"]
        );
        assert_eq!(
            paths(CreateJob::new(s3("https://", "", ""), target(""))),
            [
                "source.bucket",
                "source.endpoint",
                "source.secret",
                "target.bucket"
            ]
        );
        assert!(https("https://s3.example.test/path"));
        assert!(!https("https://a b"));
    }

    #[test]
    fn answers_read() {
        let created: Created = Envelope::read(&json!({
            "success": true, "errors": [], "messages": [], "result": {"id": "j-1"}
        }))
        .expect("created");
        assert_eq!(created.id, "j-1");
        let busy = Envelope::<Created>::read(&json!({
            "success": false,
            "errors": [{"code": 10001, "message": "Maximum number of concurrent jobs reached"}]
        }))
        .expect_err("busy");
        assert!(
            busy.iter().any(|p| p.message.contains("concurrent")),
            "{busy}"
        );
        let job: Job = Envelope::read(&json!({"success": true, "result": {
            "id": "j-1", "createdAt": "2026-12-13T10:00:00Z", "finishedAt": null,
            "overwrite": false, "status": "running",
            "source": {"vendor": "s3", "bucket": "photos-a", "endpoint": "https://s3.example.test", "pathPrefix": null},
            "target": {"vendor": "r2", "bucket": "home-a-temp-photos-a-2026-12-13", "jurisdiction": "default"}
        }}))
        .expect("job");
        assert_eq!(job.status, Status::Running);
        assert_eq!(job.source.vendor, Some(Vendor::S3));
        assert_eq!(job.target.jurisdiction, Some(Jurisdiction::Default));
        let p: Progress = Envelope::read(&json!({"success": true, "result": {
            "id": "j-1", "createdAt": "x", "status": "completed",
            "objects": 10, "transferredObjects": 7, "skippedObjects": 2, "failedObjects": 1
        }}))
        .expect("progress");
        assert_eq!(
            (
                p.status,
                p.objects,
                p.transferred_objects,
                p.skipped_objects,
                p.failed_objects
            ),
            (Status::Completed, 10, 7, 2, 1)
        );
        assert!(p.status.ended() && Status::Aborted.ended() && !Status::Paused.ended());
        let logs: Vec<LogEntry> = Envelope::read(&json!({"success": true, "result": [
            {"createdAt": "x", "job": "j-1", "logType": "importErrorRetryExhaustion", "message": "503", "objectKey": "a/1.jpg"},
            {"createdAt": "x", "job": "j-1", "logType": "importSkippedOversized", "message": null, "objectKey": "big.bin"},
            {"createdAt": "x", "job": "j-1", "logType": "migrationErrorFailedContinuation", "message": "m", "objectKey": null},
            {"createdAt": "x", "job": "j-1", "logType": "somethingNew", "message": null, "objectKey": null}
        ]}))
        .expect("logs");
        let means: Vec<Means> = logs.iter().map(|l| l.log_type.means()).collect();
        assert_eq!(
            means,
            [
                Means::Failed,
                Means::Skipped,
                Means::JobError,
                Means::JobEvent
            ]
        );
        assert_eq!(logs[3].log_type, LogType::Other);
    }

    #[test]
    fn every_log_type_has_a_meaning() {
        let types = [
            "migrationStart",
            "migrationComplete",
            "migrationAbort",
            "migrationError",
            "migrationPause",
            "migrationResume",
            "migrationErrorFailedContinuation",
            "importErrorRetryExhaustion",
            "importSkippedStorageClass",
            "importSkippedOversized",
            "importSkippedEmptyObject",
            "importSkippedUnsupportedContentType",
            "importSkippedExcludedContentType",
            "importSkippedInvalidMedia",
            "importSkippedRequiresRetrieval",
        ];
        let skipped = types
            .iter()
            .map(|t| serde_json::from_value::<LogType>(json!(t)).expect("a type"))
            .inspect(|t| assert_ne!(*t, LogType::Other))
            .filter(|t| t.means() == Means::Skipped)
            .count();
        assert_eq!(skipped, 7);
    }
}
