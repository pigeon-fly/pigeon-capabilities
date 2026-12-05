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

/// An object listed: its key and when it was written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listed {
    pub key: String,
    pub uploaded_ms: i64,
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
    }

    impl Memory {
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
            Ok(self.objects.borrow().get(key).map(|(b, e, _)| Got {
                bytes: b.clone(),
                etag: e.to_string(),
            }))
        }

        async fn has(&self, key: &str) -> Result<bool, String> {
            Ok(self.objects.borrow().contains_key(key))
        }

        async fn put(
            &self,
            key: &str,
            bytes: Vec<u8>,
            _content_type: &str,
            _cache_control: Option<&str>,
        ) -> Result<(), String> {
            let e = self.next();
            let at = *self.now_ms.borrow();
            self.objects.borrow_mut().insert(key.into(), (bytes, e, at));
            Ok(())
        }

        async fn put_if(&self, key: &str, bytes: Vec<u8>, etag: &str) -> Result<bool, String> {
            let current = self
                .objects
                .borrow()
                .get(key)
                .map(|(_, e, _)| e.to_string());
            if current.as_deref() != Some(etag) {
                return Ok(false);
            }
            self.put(key, bytes, "", None).await?;
            Ok(true)
        }

        async fn delete(&self, key: &str) -> Result<(), String> {
            self.objects.borrow_mut().remove(key);
            Ok(())
        }

        async fn list(&self, prefix: &str) -> Result<Vec<Listed>, String> {
            Ok(self
                .objects
                .borrow()
                .iter()
                .filter(|(k, _)| k.starts_with(prefix))
                .map(|(k, (_, _, at))| Listed {
                    key: k.clone(),
                    uploaded_ms: *at,
                })
                .collect())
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
