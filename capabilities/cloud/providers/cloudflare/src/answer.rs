//! How an answer reads: the API's envelope, one call ([`Call`]) and a paged list ([`List`]).
//! A host sends a call's request and hands the answer to its reader; for a list, it sends
//! [`List::request`] for each page [`List::read`] names until there is none.

use pigeon_kit::Problems;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::http::{Request, Response};

/// Reads an answer into `R`.
pub type Reader<R> = Box<dyn Fn(&Response) -> Result<R, Problems>>;

/// One request and how its answer reads.
pub struct Call<R> {
    pub request: Request,
    pub read: Reader<R>,
}

impl<R: 'static> Call<R> {
    pub fn new(
        request: Request,
        read: impl Fn(&Response) -> Result<R, Problems> + 'static,
    ) -> Self {
        Call {
            request,
            read: Box::new(read),
        }
    }

    /// The same request, its answer read on into `S`.
    pub fn map<S: 'static>(self, f: impl Fn(R) -> S + 'static) -> Call<S> {
        let read = self.read;
        Call {
            request: self.request,
            read: Box::new(move |r| read(r).map(&f)),
        }
    }
}

/// Some endpoints answer `"errors": null`; read it as none.
fn null_as_empty<'de, D, T>(d: D) -> Result<Vec<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Ok(Option::<Vec<T>>::deserialize(d)?.unwrap_or_default())
}

#[derive(Debug, Deserialize)]
struct Envelope {
    #[serde(default)]
    success: bool,
    #[serde(default, deserialize_with = "null_as_empty")]
    errors: Vec<ApiError>,
    #[serde(default)]
    result: Option<Value>,
    #[serde(default)]
    result_info: Option<ResultInfo>,
}

#[derive(Debug, Deserialize)]
struct ApiError {
    #[serde(default)]
    code: i64,
    #[serde(default)]
    message: String,
}

/// Where a paged answer says the list stands.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct ResultInfo {
    #[serde(default)]
    pub page: Option<u32>,
    #[serde(default)]
    pub total_pages: Option<u32>,
    #[serde(default)]
    pub cursor: Option<String>,
}

/// An answer's result and paging, once its status and `success` say it succeeded. `what` names
/// the request in messages (`METHOD path`, redacted).
pub fn envelope(what: &str, r: &Response) -> Result<(Option<Value>, Option<ResultInfo>), Problems> {
    let env: Envelope = serde_json::from_slice(&r.body).map_err(|_| {
        crate::answer(format!(
            "{what}: HTTP {} with an answer that does not read",
            r.status
        ))
    })?;
    if !env.success || !(200..300).contains(&r.status) {
        let errs: Vec<String> = env
            .errors
            .iter()
            .map(|e| format!("{} {}", e.code, e.message))
            .collect();
        return Err(crate::answer(format!(
            "{what}: HTTP {}: {}",
            r.status,
            errs.join("; ")
        )));
    }
    Ok((env.result, env.result_info))
}

/// A result read into `R`.
pub fn result<R: DeserializeOwned>(what: &str, v: Value) -> Result<R, Problems> {
    serde_json::from_value(v)
        .map_err(|e| crate::answer(format!("{what}: the result does not read: {e}")))
}

/// A call whose answer must carry a result.
pub fn required<R: DeserializeOwned + 'static>(request: Request) -> Call<R> {
    let what = request.what();
    Call::new(request, move |r| {
        let (v, _) = envelope(&what, r)?;
        let v = v.ok_or_else(|| crate::answer(format!("{what}: no result")))?;
        result(&what, v)
    })
}

/// A call whose answer may carry a result, and where a 404 means there is none.
pub fn optional<R: DeserializeOwned + 'static>(request: Request) -> Call<Option<R>> {
    let what = request.what();
    Call::new(request, move |r| {
        if r.status == 404 {
            return Ok(None);
        }
        match envelope(&what, r)?.0 {
            None | Some(Value::Null) => Ok(None),
            Some(v) => result(&what, v).map(Some),
        }
    })
}

/// A call that only has to succeed.
pub fn done(request: Request) -> Call<()> {
    let what = request.what();
    Call::new(request, move |r| envelope(&what, r).map(drop))
}

/// A call that has to succeed, or answer 404 (already gone).
pub fn done_or_gone(request: Request) -> Call<()> {
    let what = request.what();
    Call::new(request, move |r| {
        if r.status == 404 {
            return Ok(());
        }
        envelope(&what, r).map(drop)
    })
}

/// How a list pages.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum At {
    /// A page number, from 1.
    Page(u32),
    /// A cursor; none for the first page.
    Cursor(Option<String>),
}

/// The items in one page's result.
pub type Items<R> = Box<dyn Fn(Value) -> Result<Vec<R>, serde_json::Error>>;

/// A paged list: the path, how it pages and how a page's result holds its items.
pub struct List<R> {
    path: String,
    cursor: bool,
    per_page: u32,
    max_pages: u32,
    items: Items<R>,
    fix: fn(&mut R),
}

fn untouched<R>(_: &mut R) {}

impl<R: DeserializeOwned + 'static> List<R> {
    /// A list paged by number, its result an array.
    pub fn pages(path: impl Into<String>, per_page: u32) -> Self {
        List {
            path: path.into(),
            cursor: false,
            per_page,
            max_pages: u32::MAX,
            items: Box::new(serde_json::from_value),
            fix: untouched,
        }
    }

    /// A list paged by cursor, its result read by `items`.
    pub fn cursor(
        path: impl Into<String>,
        per_page: u32,
        items: impl Fn(Value) -> Result<Vec<R>, serde_json::Error> + 'static,
    ) -> Self {
        List {
            path: path.into(),
            cursor: true,
            per_page,
            max_pages: u32::MAX,
            items: Box::new(items),
            fix: untouched,
        }
    }
}

impl<R> List<R> {
    /// At most `n` pages are read.
    pub fn at_most(mut self, n: u32) -> Self {
        self.max_pages = n;
        self
    }

    /// Each item is mended by `f` as it is read.
    pub fn fixed(mut self, f: fn(&mut R)) -> Self {
        self.fix = f;
        self
    }

    /// Where the list starts.
    pub fn first(&self) -> At {
        if self.cursor {
            At::Cursor(None)
        } else {
            At::Page(1)
        }
    }

    /// The request for the page at `at`.
    pub fn request(&self, at: &At) -> Request {
        let sep = if self.path.contains('?') { '&' } else { '?' };
        let query = match at {
            At::Page(n) => format!("page={n}&per_page={}", self.per_page),
            At::Cursor(None) => format!("per_page={}", self.per_page),
            At::Cursor(Some(c)) => format!("per_page={}&cursor={}", self.per_page, crate::seg(c)),
        };
        Request::new(
            crate::Method::Get,
            format!("{}{sep}{query}", self.path),
            crate::Body::None,
        )
    }

    /// The page at `at`, read: its items, and where the next page is (none at the end).
    pub fn read(&self, at: &At, r: &Response) -> Result<(Vec<R>, Option<At>), Problems> {
        let what = self.request(at).what();
        let (v, info) = envelope(&what, r)?;
        let mut items = match v {
            None | Some(Value::Null) => Vec::new(),
            Some(v) => (self.items)(v)
                .map_err(|e| crate::answer(format!("{what}: the result does not read: {e}")))?,
        };
        for i in &mut items {
            (self.fix)(i);
        }
        let info = info.unwrap_or_default();
        let next = match at {
            At::Page(page) => {
                let total = info.total_pages.unwrap_or(1);
                let here = info.page.unwrap_or(*page);
                (!items.is_empty() && here < total && here < self.max_pages)
                    .then(|| At::Page(here + 1))
            }
            At::Cursor(c) => match info.cursor.filter(|n| !n.is_empty()) {
                Some(n) if Some(&n) != c.as_ref() => Some(At::Cursor(Some(n))),
                _ => None,
            },
        };
        Ok((items, next))
    }
}
