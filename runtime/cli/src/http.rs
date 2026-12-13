//! The network: Cloudflare's API over reqwest ([`Api`]), a space's console on its own origin
//! ([`Console`]), and a released bundle's files ([`download`]).

use anyhow::{Context as _, Result, anyhow, bail};
use pigeon_cloud_cloudflare::{BASE, Body, Method, Request, Response};
use pigeon_runtime_transport::Http;
use pigeon_runtime_transport::console::PROPOSE_KEY_ENV;
use pigeon_web_console::host::CLI_COOKIE;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

fn client() -> Result<reqwest::Client> {
    reqwest::Client::builder()
        .user_agent("pigeon-runtime-cli")
        .build()
        .context("http client")
}

/// Cloudflare's API.
pub struct Api {
    client: reqwest::Client,
}

impl Api {
    pub fn new() -> Result<Self> {
        Ok(Api { client: client()? })
    }
}

impl Http for Api {
    async fn send(&self, req: &Request, token: &str) -> std::result::Result<Response, String> {
        let url = format!("{BASE}{}", req.path);
        let method = match req.method {
            Method::Get => reqwest::Method::GET,
            Method::Post => reqwest::Method::POST,
            Method::Put => reqwest::Method::PUT,
            Method::Delete => reqwest::Method::DELETE,
        };
        let mut b = self.client.request(method, &url).bearer_auth(token);
        b = match &req.body {
            Body::None => b,
            Body::Json(v) => b.json(v),
            Body::Bytes { bytes, headers } => {
                for (k, v) in headers {
                    b = b.header(k, v);
                }
                b.body(bytes.clone())
            }
            Body::Multipart(parts) => {
                let mut form = reqwest::multipart::Form::new();
                for p in parts {
                    let mut part = reqwest::multipart::Part::bytes(p.bytes.clone())
                        .mime_str(&p.content_type)
                        .map_err(|e| format!("a part's type: {e}"))?;
                    if let Some(f) = &p.filename {
                        part = part.file_name(f.clone());
                    }
                    form = form.part(p.name.clone(), part);
                }
                b.multipart(form)
            }
        };
        let r = b
            .send()
            .await
            .map_err(|e| format!("{}: {}", req.what(), e.without_url()))?;
        let status = r.status().as_u16();
        let body = r
            .bytes()
            .await
            .map_err(|e| format!("{}: reading the answer: {}", req.what(), e.without_url()))?
            .to_vec();
        Ok(Response { status, body })
    }

    async fn pause(&self, ms: u64) {
        tokio::time::sleep(std::time::Duration::from_millis(ms)).await;
    }
}

/// A space's console, on its origin (through the lender for a lent name).
pub struct Console {
    client: reqwest::Client,
    origin: String,
    key: Option<String>,
}

impl Console {
    pub fn new(origin: &str) -> Result<Self> {
        Ok(Console {
            client: client()?,
            origin: origin.trim_end_matches('/').to_owned(),
            key: std::env::var(PROPOSE_KEY_ENV)
                .ok()
                .filter(|k| !k.trim().is_empty()),
        })
    }

    pub fn origin(&self) -> &str {
        &self.origin
    }

    fn request(&self, method: reqwest::Method, path: &str) -> reqwest::RequestBuilder {
        let b = self
            .client
            .request(method, format!("{}{path}", self.origin))
            .header("cookie", format!("__Host-pigeon-gate={CLI_COOKIE}"));
        match &self.key {
            Some(k) => b.bearer_auth(k.trim()),
            None => b,
        }
    }

    async fn answer<R: DeserializeOwned>(
        &self,
        what: &str,
        r: reqwest::RequestBuilder,
    ) -> Result<R> {
        let (status, body) = self.json_answer(what, r).await?;
        if !(200..300).contains(&status) {
            bail!("{what}: HTTP {status}: {}", String::from_utf8_lossy(&body));
        }
        serde_json::from_slice(&body).with_context(|| format!("{what}: the answer does not read"))
    }

    /// The console's JSON answer, whatever its status, with that status; a gate's page (not
    /// JSON) refused.
    async fn json_answer(&self, what: &str, r: reqwest::RequestBuilder) -> Result<(u16, Vec<u8>)> {
        let r = r
            .send()
            .await
            .map_err(|e| anyhow!("{what}: {}", e.without_url()))?;
        let status = r.status().as_u16();
        let json = r
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.starts_with("application/json"));
        let body = r.bytes().await.context("reading the answer")?;
        if !json {
            bail!(
                "{what}: the Worker answered its gate (HTTP {status}): no proposer key was \
                 taken ({PROPOSE_KEY_ENV}, or the session's proxy for this host), or the lender \
                 does not forward this name"
            );
        }
        Ok((status, body.to_vec()))
    }

    /// `POST path` with `body`: the answer's status and JSON, a refusal included, for the
    /// caller to read (a proposal's 409 carries the plan the Worker made).
    pub async fn post_any<B: Serialize>(&self, path: &str, body: &B) -> Result<(u16, Value)> {
        let what = format!("POST {path}");
        let (status, bytes) = self
            .json_answer(&what, self.request(reqwest::Method::POST, path).json(body))
            .await?;
        let v = serde_json::from_slice(&bytes)
            .with_context(|| format!("{what}: HTTP {status}: the answer does not read"))?;
        Ok((status, v))
    }

    pub async fn get<R: DeserializeOwned>(&self, path: &str) -> Result<R> {
        self.answer(
            &format!("GET {path}"),
            self.request(reqwest::Method::GET, path),
        )
        .await
    }

    pub async fn post<B: Serialize, R: DeserializeOwned>(&self, path: &str, body: &B) -> Result<R> {
        self.answer(
            &format!("POST {path}"),
            self.request(reqwest::Method::POST, path).json(body),
        )
        .await
    }

    pub async fn post_bytes<R: DeserializeOwned>(&self, path: &str, bytes: Vec<u8>) -> Result<R> {
        self.answer(
            &format!("POST {path}"),
            self.request(reqwest::Method::POST, path)
                .header("content-type", "application/octet-stream")
                .body(bytes),
        )
        .await
    }
}

/// A file of a released bundle, from the repository's `runtime/releases/<version>/`.
/// [`download`], or nothing where the release holds no such file (404).
pub async fn download_if_there(url: &str) -> Result<Option<Vec<u8>>> {
    let r = client()?
        .get(url)
        .send()
        .await
        .map_err(|e| anyhow!("GET {url}: {}", e.without_url()))?;
    if r.status().as_u16() == 404 {
        return Ok(None);
    }
    if !r.status().is_success() {
        bail!("GET {url}: HTTP {}", r.status().as_u16());
    }
    Ok(Some(
        r.bytes().await.context("reading the release")?.to_vec(),
    ))
}

pub async fn download(url: &str) -> Result<Vec<u8>> {
    let r = client()?
        .get(url)
        .send()
        .await
        .map_err(|e| anyhow!("GET {url}: {}", e.without_url()))?;
    if !r.status().is_success() {
        bail!("GET {url}: HTTP {}", r.status().as_u16());
    }
    Ok(r.bytes().await.context("reading the release")?.to_vec())
}
