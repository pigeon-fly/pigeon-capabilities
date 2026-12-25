//! An app's I/O in the Worker: `fetch`, the Worker's secrets and Web Crypto.

use pigeon_ci_buildkite::oidc::Key;
use worker::js_sys::{Array, Function, Object, Promise, Reflect, Uint8Array, global};
use worker::wasm_bindgen::{JsCast, JsValue};
use worker::wasm_bindgen_futures::JsFuture;
use worker::{Env, Fetch, Headers, Method, Request, RequestInit, RequestRedirect};

use super::work::Io;

/// The Worker itself.
pub struct Host<'a>(pub &'a Env);

const RSA: &str = "RSASSA-PKCS1-v1_5";

/// An error of Web Crypto: which call, and never what it was given.
fn no(what: &str) -> String {
    format!("Web Crypto did not {what}")
}

fn get(o: &JsValue, name: &str) -> Option<JsValue> {
    Reflect::get(o, &JsValue::from_str(name))
        .ok()
        .filter(|v| !v.is_undefined() && !v.is_null())
}

fn object(pairs: &[(&str, JsValue)]) -> Option<JsValue> {
    let o = Object::new();
    for (k, v) in pairs {
        Reflect::set(&o, &JsValue::from_str(k), v).ok()?;
    }
    Some(o.into())
}

/// `crypto.subtle.<name>(...args)`, awaited.
async fn subtle(name: &str, args: &[&JsValue]) -> Option<JsValue> {
    let subtle = get(&get(&global(), "crypto")?, "subtle")?;
    let f: Function = get(&subtle, name)?.dyn_into().ok()?;
    let list = Array::new();
    for a in args {
        list.push(a);
    }
    let p: Promise = Reflect::apply(&f, &subtle, &list).ok()?.dyn_into().ok()?;
    JsFuture::from(p).await.ok()
}

fn usages(of: &[&str]) -> JsValue {
    of.iter()
        .map(|u| JsValue::from_str(u))
        .collect::<Array>()
        .into()
}

fn algorithm() -> Option<JsValue> {
    object(&[("name", RSA.into()), ("hash", "SHA-256".into())])
}

async fn new_rsa() -> Option<Vec<u8>> {
    let algorithm = object(&[
        ("name", RSA.into()),
        ("hash", "SHA-256".into()),
        ("modulusLength", JsValue::from_f64(2048.0)),
        ("publicExponent", Uint8Array::from(&[1u8, 0, 1][..]).into()),
    ])?;
    let pair = subtle(
        "generateKey",
        &[&algorithm, &JsValue::TRUE, &usages(&["sign", "verify"])],
    )
    .await?;
    let key = get(&pair, "privateKey")?;
    let der = subtle("exportKey", &[&"pkcs8".into(), &key]).await?;
    Some(Uint8Array::new(&der).to_vec())
}

async fn sign(pkcs8: &[u8], data: &[u8]) -> Option<Vec<u8>> {
    let key = subtle(
        "importKey",
        &[
            &"pkcs8".into(),
            &Uint8Array::from(pkcs8).into(),
            &algorithm()?,
            &JsValue::FALSE,
            &usages(&["sign"]),
        ],
    )
    .await?;
    let signature = subtle("sign", &[&RSA.into(), &key, &Uint8Array::from(data).into()]).await?;
    Some(Uint8Array::new(&signature).to_vec())
}

async fn verify(key: &Key, signature: &[u8], data: &[u8]) -> Option<bool> {
    let jwk = object(&[
        ("kty", "RSA".into()),
        ("alg", "RS256".into()),
        ("n", key.n.as_str().into()),
        ("e", key.e.as_str().into()),
    ])?;
    let key = subtle(
        "importKey",
        &[
            &"jwk".into(),
            &jwk,
            &algorithm()?,
            &JsValue::FALSE,
            &usages(&["verify"]),
        ],
    )
    .await?;
    subtle(
        "verify",
        &[
            &RSA.into(),
            &key,
            &Uint8Array::from(signature).into(),
            &Uint8Array::from(data).into(),
        ],
    )
    .await?
    .as_bool()
}

impl Io for Host<'_> {
    async fn send(
        &self,
        method: &str,
        url: &str,
        headers: &[(String, String)],
        body: Option<Vec<u8>>,
    ) -> Result<(u16, Vec<u8>), String> {
        // Its host alone: a part's URL is a permission by itself, and an error may repeat it.
        let host = url.split('/').nth(2).unwrap_or("").to_owned();
        let e = |_: worker::Error| format!("no answer from {host}");
        let h = Headers::new();
        for (k, v) in headers {
            h.set(k, v).map_err(e)?;
        }
        let mut init = RequestInit::new();
        init.with_method(match method {
            "GET" => Method::Get,
            "POST" => Method::Post,
            "PUT" => Method::Put,
            "PATCH" => Method::Patch,
            other => return Err(format!("{other} is not sent")),
        })
        .with_headers(h)
        // Never followed: a token goes to the host it was made for.
        .with_redirect(RequestRedirect::Manual);
        if let Some(b) = body {
            init.with_body(Some(Uint8Array::from(b.as_slice()).into()));
        }
        let r = Request::new_with_init(url, &init).map_err(e)?;
        let mut answer = Fetch::Request(r).send().await.map_err(e)?;
        let status = answer.status_code();
        Ok((status, answer.bytes().await.map_err(e)?))
    }

    fn secret(&self, name: &str) -> Option<String> {
        self.0
            .secret(name)
            .ok()
            .map(|s| s.to_string())
            .filter(|s| !s.trim().is_empty())
    }

    async fn new_rsa(&self) -> Result<Vec<u8>, String> {
        new_rsa().await.ok_or_else(|| no("make a key"))
    }

    async fn sign_rsa(&self, pkcs8: &[u8], data: &[u8]) -> Result<Vec<u8>, String> {
        sign(pkcs8, data).await.ok_or_else(|| no("sign"))
    }

    async fn verify_rsa(&self, key: &Key, signature: &[u8], data: &[u8]) -> Result<bool, String> {
        verify(key, signature, data)
            .await
            .ok_or_else(|| no("check a signature"))
    }
}
