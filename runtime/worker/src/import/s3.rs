//! The source, through its S3 API: `buckets.s3`'s signed requests sent by [`Fetch`]. The
//! request carries the signature, never the secret; the keys are the Worker secrets the
//! space's selection names, read for each run and held only in memory.

use pigeon_buckets::{Keys, Object};
use pigeon_buckets_s3::{EMPTY_SHA256, Source, codes, object_path, parse_error, signed};
use pigeon_kit::{Env, Problem, Problems};

use super::ports::Fetch;

/// The source of a run, with its keys when the Worker holds them.
pub struct S3<'a, F> {
    pub fetch: &'a F,
    pub keys: Option<&'a Keys>,
    /// Why there are no keys: the secrets the selection names that are not set.
    pub missing: &'a str,
}

fn problem(message: impl Into<String>) -> Problems {
    Problems::one(Problem::error(codes::ANSWER, message))
}

impl<F: Fetch> S3<'_, F> {
    fn keys(&self) -> Result<&Keys, Problems> {
        self.keys.ok_or_else(|| {
            problem(format!(
                "the source's key is not set: the owner sets {} with the passkey",
                self.missing
            ))
        })
    }

    /// One page of `ListObjectsV2` under the source's prefix: after `after` on the first page,
    /// from `token` on the next; with the bytes of the answer read.
    pub async fn list(
        &self,
        env: &Env,
        source: &Source,
        after: Option<&str>,
        token: Option<&str>,
        max_keys: u32,
    ) -> Result<(Vec<Object>, Option<String>, u64), Problems> {
        let keys = self.keys()?;
        let mut q =
            pigeon_buckets_s3::list_objects_query(Some(&source.prefix), None, max_keys, token);
        if let Some(a) = after.filter(|a| !a.is_empty() && token.is_none()) {
            q.push(("start-after".into(), a.to_owned()));
        }
        let path = object_path(&source.bucket, "");
        let req = signed(
            env,
            "GET",
            &source.endpoint(),
            &path,
            &q,
            &[],
            EMPTY_SHA256,
            keys,
        );
        let (status, body) = self.fetch.send(&req).await.map_err(problem)?;
        let text = String::from_utf8_lossy(&body);
        if !(200..300).contains(&status) {
            return Err(problem(parse_error(status, &text)));
        }
        let listing = pigeon_buckets_s3::parse_list_objects(&text)?;
        Ok((listing.objects, listing.next, body.len() as u64))
    }

    /// `length` bytes of `key` from `offset`; none when `offset` is at or past its end (`416`),
    /// so an object whose size is a multiple of the read ends cleanly.
    pub async fn read(
        &self,
        env: &Env,
        source: &Source,
        key: &str,
        offset: u64,
        length: u64,
    ) -> Result<Option<Vec<u8>>, Problems> {
        let keys = self.keys()?;
        let req = pigeon_buckets_s3::get_object(
            env,
            &source.endpoint(),
            &source.bucket,
            key,
            Some((offset, length)),
            keys,
        );
        let (status, body) = self.fetch.send(&req).await.map_err(problem)?;
        match status {
            // No range taken: the whole object, when it fits the read.
            200 if offset == 0 && body.len() as u64 <= length => Ok(Some(body)),
            200 => Err(problem("the source ignored the range asked for")),
            206 => {
                if body.len() as u64 > length {
                    return Err(problem(format!(
                        "the source answered {} bytes for a range of {length}",
                        body.len()
                    )));
                }
                Ok(Some(body))
            }
            416 => Ok(None),
            s => Err(problem(parse_error(s, &String::from_utf8_lossy(&body)))),
        }
    }
}
