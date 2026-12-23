//! The S3 API, both ways: a bucket as a source ([`Bucket`]: `ListObjectsV2` and ranged `GET`s,
//! as the Worker's `import::s3` sends them), and the space's content bucket on R2 (its data
//! bucket, or `[buckets] content`) as the destination ([`R2`]: `HEAD`, `GET`, create-only
//! `PUT`, multipart). Requests are signed with `buckets.s3`'s SigV4: a request carries the
//! signature and the key's id, never the secret, and no request is logged.
//!
//! Create-only: a single `PUT` carries `If-None-Match: *` (412 when something is there) and its
//! body's SHA-256 as the signed payload hash, which R2 checks; the blob's SHA-256 rides as
//! `x-amz-meta-sha256` and its BLAKE3 as `x-amz-meta-blake3` (on a multipart upload, both are
//! given when it is created). A multipart upload's completion carries the same condition
//! (`transfer.multipart`'s `completion_headers`); a bucket that does not take it there (501) is
//! completed without it, create-only then only up to the `HEAD` the host made before, as the
//! Worker's binding is.

use pigeon_buckets::{Keys, Object};
use pigeon_buckets_s3::{
    EMPTY_SHA256, Endpoint, Request, Source as S3Source, codes, object_path, parse_error, signed,
};
use pigeon_content::Head;
use pigeon_kit::{Env, Problem, Problems};
use pigeon_transfer_multipart::{Completion, completion_headers};

use super::ports::{Answer, Clock, Content, Http, Source};
use super::sha256_hex;

fn problem(message: impl Into<String>) -> Problems {
    Problems::one(Problem::error(codes::ANSWER, message))
}

fn ok(a: &Answer) -> bool {
    (200..300).contains(&a.status)
}

fn error_text(a: &Answer) -> String {
    parse_error(a.status, &String::from_utf8_lossy(&a.body))
}

/// The source's answer that is not the call's: a throttle (`503 SlowDown`, `429`) as
/// `buckets.s3.slow_down` with its `Retry-After`, which the run waits out; any other as
/// `buckets.s3.answer`.
fn refused(env: &Env, a: &Answer) -> Problems {
    Problems::one(pigeon_buckets_s3::answer_problem(
        a.status,
        &String::from_utf8_lossy(&a.body),
        a.header("retry-after"),
        env.now_ms,
    ))
}

/// An S3-compatible bucket as a source, with the person's key for it, held in memory only.
pub struct Bucket<'a, H> {
    pub http: &'a H,
    pub source: S3Source,
    pub keys: Option<Keys>,
}

impl<H: Http> Bucket<'_, H> {
    fn keys(&self) -> Result<&Keys, Problems> {
        self.keys.as_ref().ok_or_else(|| {
            problem("the source's key is not set: PIGEON_SOURCE_KEY_ID and PIGEON_SOURCE_SECRET")
        })
    }
}

impl<H: Http> Source for Bucket<'_, H> {
    async fn list(
        &self,
        env: &Env,
        prefix: &str,
        after: Option<&str>,
        token: Option<&str>,
        max_keys: u32,
    ) -> Result<(Vec<Object>, Option<String>), Problems> {
        let keys = self.keys()?;
        let mut q = pigeon_buckets_s3::list_objects_query(Some(prefix), None, max_keys, token);
        if let Some(a) = after.filter(|a| !a.is_empty() && token.is_none()) {
            q.push(("start-after".into(), a.to_owned()));
        }
        let path = object_path(&self.source.bucket, "");
        let req = signed(
            env,
            "GET",
            &self.source.endpoint(),
            &path,
            &q,
            &[],
            EMPTY_SHA256,
            keys,
        );
        let a = self.http.send(&req, Vec::new()).await.map_err(problem)?;
        if !ok(&a) {
            return Err(refused(env, &a));
        }
        let listing = pigeon_buckets_s3::parse_list_objects(&String::from_utf8_lossy(&a.body))?;
        Ok((listing.objects, listing.next))
    }

    async fn read(
        &self,
        env: &Env,
        key: &str,
        offset: u64,
        length: u64,
    ) -> Result<Option<Vec<u8>>, Problems> {
        let keys = self.keys()?;
        let req = pigeon_buckets_s3::get_object(
            env,
            &self.source.endpoint(),
            &self.source.bucket,
            key,
            Some((offset, length)),
            keys,
        );
        let a = self.http.send(&req, Vec::new()).await.map_err(problem)?;
        match a.status {
            200 if offset == 0 && a.body.len() as u64 <= length => Ok(Some(a.body)),
            200 => Err(problem("the source ignored the range asked for")),
            206 if a.body.len() as u64 > length => Err(problem(format!(
                "the source answered {} bytes for a range of {length}",
                a.body.len()
            ))),
            206 => Ok(Some(a.body)),
            416 => Ok(None),
            _ => Err(refused(env, &a)),
        }
    }

    fn local_path(&self, _key: &str) -> Option<std::path::PathBuf> {
        None
    }
}

/// The space's content bucket (its data bucket, or `[buckets] content`) through R2's S3 API (`https://<account>.r2.cloudflarestorage.com`,
/// region `auto`), with an R2 access key the person supplies, held in memory only.
pub struct R2<'a, H, K> {
    pub http: &'a H,
    pub clock: &'a K,
    pub endpoint: Endpoint,
    pub bucket: String,
    pub keys: Keys,
}

/// The region R2 signs for.
pub const R2_REGION: &str = "auto";

/// The metadata header that carries a blob's SHA-256 (`content::Head`'s `sha256`).
pub const META_SHA256: &str = "x-amz-meta-sha256";
/// The metadata header that carries a blob's BLAKE3, when a host computed one.
pub const META_BLAKE3: &str = "x-amz-meta-blake3";

/// The `UploadId` of a `CreateMultipartUpload` answer.
pub fn upload_id(xml: &str) -> Option<String> {
    let (_, rest) = xml.split_once("<UploadId>")?;
    let (id, _) = rest.split_once("</UploadId>")?;
    Some(pigeon_buckets_s3::unescape(id.trim())).filter(|i| !i.is_empty())
}

/// The body of a `CompleteMultipartUpload`.
pub fn completion_xml(parts: &[(u16, String)]) -> String {
    let mut out = String::from("<CompleteMultipartUpload>");
    for (n, etag) in parts {
        let etag = etag.trim_matches('"');
        out.push_str(&format!(
            "<Part><PartNumber>{n}</PartNumber><ETag>\"{etag}\"</ETag></Part>"
        ));
    }
    out.push_str("</CompleteMultipartUpload>");
    out
}

impl<H: Http, K: Clock> R2<'_, H, K> {
    async fn send(
        &self,
        method: &str,
        key: &str,
        query: &[(String, String)],
        headers: &[(String, String)],
        body: Vec<u8>,
    ) -> Result<Answer, String> {
        let path = object_path(&self.bucket, key);
        let payload = if body.is_empty() {
            EMPTY_SHA256.to_owned()
        } else {
            sha256_hex(&body)
        };
        let req: Request = signed(
            &self.clock.env(),
            method,
            &self.endpoint,
            &path,
            query,
            headers,
            &payload,
            &self.keys,
        );
        self.http
            .send(&req, body)
            .await
            .map_err(|e| format!("{method} {key}: {e}"))
    }

    fn failed(what: &str, key: &str, a: &Answer) -> String {
        format!("{what} {key}: {}", error_text(a))
    }
}

fn h(k: &str, v: &str) -> (String, String) {
    (k.to_owned(), v.to_owned())
}

/// The metadata headers of a blob: its SHA-256 and its BLAKE3, those given.
fn meta(sha256: Option<&str>, blake3: Option<&str>) -> Vec<(String, String)> {
    let sha = sha256.map(|s| h(META_SHA256, s));
    let b3 = blake3.map(|b| h(META_BLAKE3, b));
    sha.into_iter().chain(b3).collect()
}

impl<H: Http, K: Clock> Content for R2<'_, H, K> {
    async fn head(&self, key: &str) -> Result<Option<Head>, String> {
        let a = self.send("HEAD", key, &[], &[], Vec::new()).await?;
        match a.status {
            404 => Ok(None),
            s if (200..300).contains(&s) => {
                let size = a
                    .header("content-length")
                    .and_then(|l| l.trim().parse().ok())
                    .ok_or_else(|| format!("HEAD {key}: no content-length"))?;
                Ok(Some(Head {
                    size,
                    sha256: a.header(META_SHA256).map(str::to_owned),
                    blake3: a.header(META_BLAKE3).map(str::to_owned),
                }))
            }
            _ => Err(Self::failed("HEAD", key, &a)),
        }
    }

    async fn get(&self, key: &str) -> Result<Option<Vec<u8>>, String> {
        let a = self.send("GET", key, &[], &[], Vec::new()).await?;
        match a.status {
            404 => Ok(None),
            s if (200..300).contains(&s) => Ok(Some(a.body)),
            _ => Err(Self::failed("GET", key, &a)),
        }
    }

    async fn read(&self, key: &str, offset: u64, length: u64) -> Result<Vec<u8>, String> {
        if length == 0 {
            return Ok(Vec::new());
        }
        let range = format!("bytes={offset}-{}", offset + length - 1);
        let a = self
            .send("GET", key, &[], &[h("range", &range)], Vec::new())
            .await?;
        match a.status {
            206 if a.body.len() as u64 <= length => Ok(a.body),
            200 if offset == 0 => Ok(a.body.into_iter().take(length as usize).collect()),
            416 => Ok(Vec::new()),
            _ => Err(Self::failed("GET", key, &a)),
        }
    }

    async fn create(
        &self,
        key: &str,
        bytes: Vec<u8>,
        content_type: &str,
        sha256: Option<&str>,
        blake3: Option<&str>,
    ) -> Result<bool, String> {
        if let Some(s) = sha256
            && sha256_hex(&bytes) != s
        {
            return Err(format!("PUT {key}: the bytes are not the SHA-256 given"));
        }
        let mut headers = vec![h("content-type", content_type), h("if-none-match", "*")];
        headers.extend(meta(sha256, blake3));
        let a = self.send("PUT", key, &[], &headers, bytes).await?;
        match a.status {
            412 => Ok(false),
            _ if ok(&a) => Ok(true),
            _ => Err(Self::failed("PUT", key, &a)),
        }
    }

    async fn put(&self, key: &str, bytes: Vec<u8>, content_type: &str) -> Result<(), String> {
        let a = self
            .send("PUT", key, &[], &[h("content-type", content_type)], bytes)
            .await?;
        if ok(&a) {
            Ok(())
        } else {
            Err(Self::failed("PUT", key, &a))
        }
    }

    async fn start_multipart(
        &self,
        key: &str,
        content_type: &str,
        sha256: Option<&str>,
        blake3: Option<&str>,
    ) -> Result<String, String> {
        let mut headers = vec![h("content-type", content_type)];
        headers.extend(meta(sha256, blake3));
        let q = [h("uploads", "")];
        let a = self.send("POST", key, &q, &headers, Vec::new()).await?;
        if !ok(&a) {
            return Err(Self::failed("CreateMultipartUpload", key, &a));
        }
        upload_id(&String::from_utf8_lossy(&a.body))
            .ok_or_else(|| format!("CreateMultipartUpload {key}: no UploadId"))
    }

    async fn upload_part(
        &self,
        key: &str,
        upload: &str,
        number: u16,
        bytes: Vec<u8>,
    ) -> Result<String, String> {
        let q = [h("partNumber", &number.to_string()), h("uploadId", upload)];
        let a = self.send("PUT", key, &q, &[], bytes).await?;
        if !ok(&a) {
            return Err(Self::failed("UploadPart", key, &a));
        }
        a.header("etag")
            .map(|e| e.trim_matches('"').to_owned())
            .filter(|e| !e.is_empty())
            .ok_or_else(|| format!("UploadPart {key}: no ETag"))
    }

    async fn complete_multipart(
        &self,
        key: &str,
        upload: &str,
        parts: Vec<(u16, String)>,
    ) -> Result<(), String> {
        let q = [h("uploadId", upload)];
        let body = completion_xml(&parts).into_bytes();
        let a = self
            .send("POST", key, &q, &completion_headers(), body.clone())
            .await?;
        if a.status == 501 {
            // The bucket takes no condition on a completion: the host's HEAD was the check.
            let a = self
                .send(
                    "POST",
                    key,
                    &q,
                    &[h("content-type", "application/xml")],
                    body,
                )
                .await?;
            return match Completion::of(a.status, &String::from_utf8_lossy(&a.body)) {
                Completion::Completed => Ok(()),
                c => Err(format!("CompleteMultipartUpload {key}: {}", c.detail())),
            };
        }
        match Completion::of(a.status, &String::from_utf8_lossy(&a.body)) {
            // Something was there first: the host's check after says whether it is these bytes.
            Completion::Completed | Completion::PreconditionFailed => Ok(()),
            c => Err(format!("CompleteMultipartUpload {key}: {}", c.detail())),
        }
    }

    async fn abort_multipart(&self, key: &str, upload: &str) -> Result<(), String> {
        let q = [h("uploadId", upload)];
        let a = self.send("DELETE", key, &q, &[], Vec::new()).await?;
        if ok(&a) || a.status == 404 {
            Ok(())
        } else {
            Err(Self::failed("AbortMultipartUpload", key, &a))
        }
    }
}
