//! The console's objects in a bucket: JSON under `_pigeon/console/`, replaced only
//! conditionally (R2's `onlyIf` on the etag) when two requests could race. No other product:
//! the Worker's R2 bindings, through [`Store`], so the console runs natively in tests
//! ([`memory::Memory`]).

use serde::Serialize;
use serde::de::DeserializeOwned;

/// An object read, with its etag.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Got {
    pub bytes: Vec<u8>,
    pub etag: String,
}

/// An object listed: its key, when it was written, and its etag (as [`Got`]'s), which
/// changes with every write.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listed {
    pub key: String,
    pub uploaded_ms: i64,
    pub etag: String,
}

/// An object's metadata, as a page of a listing or a head answers it (`buckets.read`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Object {
    pub key: String,
    pub size: u64,
    pub etag: String,
    pub uploaded_ms: i64,
    pub content_type: Option<String>,
}

/// A page of a listing: its objects, the common prefixes past a delimiter, and the cursor of
/// the next page (none at the end).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Page {
    pub objects: Vec<Object>,
    pub prefixes: Vec<String>,
    pub cursor: Option<String>,
}

/// A bucket.
#[allow(async_fn_in_trait)]
pub trait Store {
    async fn get(&self, key: &str) -> Result<Option<Got>, String>;
    /// Whether an object is at `key`.
    async fn has(&self, key: &str) -> Result<bool, String>;
    async fn put(
        &self,
        key: &str,
        bytes: Vec<u8>,
        content_type: &str,
        cache_control: Option<&str>,
    ) -> Result<(), String>;
    /// Replaces the object at `key` only if its etag is still `etag`; false when it is not
    /// (or it is gone).
    async fn put_if(&self, key: &str, bytes: Vec<u8>, etag: &str) -> Result<bool, String>;
    async fn delete(&self, key: &str) -> Result<(), String>;
    /// Every object under `prefix`.
    async fn list(&self, prefix: &str) -> Result<Vec<Listed>, String>;
    /// How many objects are under `prefix`, counted to `cap` (one page of a listing, never
    /// every page): the count, and whether there are more.
    async fn count(&self, prefix: &str, cap: usize) -> Result<(usize, bool), String> {
        let n = self.list(prefix).await?.len();
        Ok((n.min(cap), n > cap))
    }
    /// How many operations this bucket has been asked for: what a console's answer reports
    /// (`server-timing`), and what tests count.
    fn ops(&self) -> usize {
        0
    }
    /// One page of at most `limit` keys under `prefix` after `cursor`, with their sizes; keys
    /// past `delimiter` rolled up into common prefixes. Here, from [`Store::list`] and
    /// [`Store::get`] (the cursor is the last key answered): a bucket that can list a page
    /// with sizes does it in one request.
    async fn page(
        &self,
        prefix: &str,
        delimiter: Option<&str>,
        cursor: Option<&str>,
        limit: u32,
    ) -> Result<Page, String> {
        let mut keys: Vec<String> = self
            .list(prefix)
            .await?
            .into_iter()
            .map(|l| l.key)
            .collect();
        keys.sort();
        let mut out = Page::default();
        let mut taken = 0u32;
        let mut last = None;
        for key in keys
            .into_iter()
            .filter(|k| cursor.is_none_or(|c| k.as_str() > c))
        {
            let rolled = delimiter.filter(|d| !d.is_empty()).and_then(|d| {
                let rest = &key[prefix.len()..];
                rest.find(d)
                    .map(|i| format!("{prefix}{}", &rest[..i + d.len()]))
            });
            if let Some(p) = &rolled
                && out.prefixes.last() == Some(p)
            {
                last = Some(key);
                continue;
            }
            if taken == limit {
                out.cursor = last;
                return Ok(out);
            }
            taken += 1;
            match rolled {
                Some(p) => out.prefixes.push(p),
                None => {
                    if let Some(o) = self.head(&key).await? {
                        out.objects.push(o);
                    }
                }
            }
            last = Some(key);
        }
        Ok(out)
    }
    /// The metadata of the object at `key`; none when absent.
    async fn head(&self, key: &str) -> Result<Option<Object>, String> {
        let Some(g) = self.get(key).await? else {
            return Ok(None);
        };
        Ok(Some(Object {
            key: key.to_owned(),
            size: g.bytes.len() as u64,
            etag: g.etag,
            uploaded_ms: 0,
            content_type: None,
        }))
    }
    /// The size of the object at `key`, and the SHA-256 the bucket checked its bytes by when
    /// they were put, if it did (R2 checks none of an object put in parts); none when absent.
    async fn sum(&self, key: &str) -> Result<Option<(u64, Option<String>)>, String> {
        Ok(self.head(key).await?.map(|o| (o.size, None)))
    }
    /// At most `length` bytes of the object at `key` from `offset`, and the object's size;
    /// none when absent.
    async fn range(
        &self,
        key: &str,
        offset: u64,
        length: u64,
    ) -> Result<Option<(Vec<u8>, u64)>, String> {
        let Some(g) = self.get(key).await? else {
            return Ok(None);
        };
        let size = g.bytes.len() as u64;
        let from = offset.min(size) as usize;
        let to = offset.saturating_add(length).min(size) as usize;
        Ok(Some((g.bytes[from..to].to_vec(), size)))
    }
}

/// The value at `key`, with its etag; none when absent. One that does not read is an error.
pub async fn get_json<S: Store, T: DeserializeOwned>(
    s: &S,
    key: &str,
) -> Result<Option<(T, String)>, String> {
    match s.get(key).await? {
        None => Ok(None),
        Some(g) => serde_json::from_slice(&g.bytes)
            .map(|v| Some((v, g.etag)))
            .map_err(|e| format!("{key} does not read: {e}")),
    }
}

/// Writes `value` at `key`.
pub async fn put_json<S: Store, T: Serialize>(s: &S, key: &str, value: &T) -> Result<(), String> {
    let bytes = serde_json::to_vec(value).map_err(|e| e.to_string())?;
    s.put(key, bytes, "application/json", Some("no-store"))
        .await
}

/// Replaces `value` at `key` if it is still at `etag`.
pub async fn put_json_if<S: Store, T: Serialize>(
    s: &S,
    key: &str,
    value: &T,
    etag: &str,
) -> Result<bool, String> {
    let bytes = serde_json::to_vec(value).map_err(|e| e.to_string())?;
    s.put_if(key, bytes, etag).await
}

/// Changes the value at `key` with `f`, conditionally, trying again when another write came
/// between; `f` answers false to leave it. Answers the value as written (or left), none when
/// there is nothing at `key`.
pub async fn update<S, T, F>(s: &S, key: &str, mut f: F) -> Result<Option<T>, String>
where
    S: Store,
    T: Serialize + DeserializeOwned,
    F: FnMut(&mut T) -> Result<bool, String>,
{
    for _ in 0..5 {
        let Some((mut v, etag)) = get_json::<S, T>(s, key).await? else {
            return Ok(None);
        };
        if !f(&mut v)? {
            return Ok(Some(v));
        }
        if put_json_if(s, key, &v, &etag).await? {
            return Ok(Some(v));
        }
    }
    Err(format!("{key} kept changing"))
}

/// Takes the object at `key` once: of two requests that read it, only the one whose
/// conditional write lands has it. It is gone after.
pub async fn take<S: Store>(s: &S, key: &str) -> Result<Option<Vec<u8>>, String> {
    let Some(g) = s.get(key).await? else {
        return Ok(None);
    };
    if !s.put_if(key, b"{\"taken\":true}".to_vec(), &g.etag).await? {
        return Ok(None);
    }
    s.delete(key).await?;
    Ok(Some(g.bytes))
}

/// A bucket in memory, for tests.
#[cfg(test)]
pub mod memory {
    use super::*;
    use std::cell::RefCell;
    use std::collections::BTreeMap;

    /// Key to `(bytes, etag, uploaded_ms)`.
    pub type Objects = BTreeMap<String, (Vec<u8>, u64, i64)>;

    #[derive(Default)]
    pub struct Memory {
        pub objects: RefCell<Objects>,
        pub serial: RefCell<u64>,
        pub now_ms: RefCell<i64>,
        /// Keys whose SHA-256 the bucket checked when they were put ([`Store::sum`]).
        pub summed: RefCell<std::collections::BTreeSet<String>>,
        /// Every operation asked for, by its name (`get`, `list`, …), in turn.
        pub asked: RefCell<Vec<&'static str>>,
    }

    impl Memory {
        fn ask(&self, op: &'static str) {
            self.asked.borrow_mut().push(op);
        }

        /// How many of the operations asked for were `op`.
        pub fn asked(&self, op: &str) -> usize {
            self.asked.borrow().iter().filter(|o| **o == op).count()
        }

        fn insert(&self, key: &str, bytes: Vec<u8>) {
            let e = self.next();
            let at = *self.now_ms.borrow();
            self.objects.borrow_mut().insert(key.into(), (bytes, e, at));
        }

        fn next(&self) -> u64 {
            let mut n = self.serial.borrow_mut();
            *n += 1;
            *n
        }

        pub fn keys(&self, prefix: &str) -> Vec<String> {
            self.objects
                .borrow()
                .keys()
                .filter(|k| k.starts_with(prefix))
                .cloned()
                .collect()
        }
    }

    impl Store for Memory {
        async fn get(&self, key: &str) -> Result<Option<Got>, String> {
            self.ask("get");
            Ok(self.objects.borrow().get(key).map(|(b, e, _)| Got {
                bytes: b.clone(),
                etag: e.to_string(),
            }))
        }

        async fn has(&self, key: &str) -> Result<bool, String> {
            self.ask("has");
            Ok(self.objects.borrow().contains_key(key))
        }

        async fn put(
            &self,
            key: &str,
            bytes: Vec<u8>,
            _content_type: &str,
            _cache_control: Option<&str>,
        ) -> Result<(), String> {
            self.ask("put");
            self.insert(key, bytes);
            Ok(())
        }

        async fn put_if(&self, key: &str, bytes: Vec<u8>, etag: &str) -> Result<bool, String> {
            self.ask("put");
            let current = self
                .objects
                .borrow()
                .get(key)
                .map(|(_, e, _)| e.to_string());
            if current.as_deref() != Some(etag) {
                return Ok(false);
            }
            self.insert(key, bytes);
            Ok(true)
        }

        async fn delete(&self, key: &str) -> Result<(), String> {
            self.ask("delete");
            self.objects.borrow_mut().remove(key);
            Ok(())
        }

        async fn list(&self, prefix: &str) -> Result<Vec<Listed>, String> {
            self.ask("list");
            Ok(self
                .objects
                .borrow()
                .iter()
                .filter(|(k, _)| k.starts_with(prefix))
                .map(|(k, (_, e, at))| Listed {
                    key: k.clone(),
                    uploaded_ms: *at,
                    etag: e.to_string(),
                })
                .collect())
        }

        async fn sum(&self, key: &str) -> Result<Option<(u64, Option<String>)>, String> {
            self.ask("sum");
            Ok(self.objects.borrow().get(key).map(|(b, _, _)| {
                let known = self.summed.borrow().contains(key);
                let sum = known.then(|| pigeon_buckets_s3::sha256_hex(b));
                (b.len() as u64, sum)
            }))
        }

        fn ops(&self) -> usize {
            self.asked.borrow().len()
        }
    }

    #[test]
    fn a_conditional_write_loses_to_one_between() {
        let m = Memory::default();
        pollster::block_on(async {
            put_json(&m, "k", &1).await.expect("put");
            let (_, etag) = get_json::<_, i32>(&m, "k")
                .await
                .expect("get")
                .expect("there");
            put_json(&m, "k", &2).await.expect("between");
            assert!(!put_json_if(&m, "k", &3, &etag).await.expect("refused"));
            assert_eq!(
                take(&m, "k").await.expect("take").as_deref(),
                Some(&b"2"[..])
            );
            assert_eq!(take(&m, "k").await.expect("gone"), None);
        });
    }
}
