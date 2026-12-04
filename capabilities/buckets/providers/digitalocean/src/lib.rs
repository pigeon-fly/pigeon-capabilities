//! `buckets.digitalocean`: DigitalOcean Spaces as a source (mapping.md,
//! `cloud/digitalocean_spaces.rs`). A connection names a region, a bucket and a prefix. Its
//! check proves, in two calls the host makes, that the Spaces key has only a read grant on that
//! bucket (the key lookup, with the team's token) and that it reads the prefix (a one-key
//! listing, signed here). No answer passed on holds a key id, payload or object name.
#![forbid(unsafe_code)]

use pigeon_buckets::Keys;
use pigeon_buckets_s3::{
    Endpoint, Request, Source as S3Source, list_objects, narrow, parse_list_objects,
    probe_in_scope, valid_prefix,
};
use pigeon_kit::declare::code;
use pigeon_kit::machine::{args, output, unknown_tool};
use pigeon_kit::problem::Code;
use pigeon_kit::{Declaration, Env, Placement, Problem, Problems, Pure, tool};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// A connection that is not well formed.
pub const SOURCE: Code = Code::new("buckets.digitalocean.source");
/// A key with more than a read grant on the bucket, or not the key asked about.
pub const KEY: Code = Code::new("buckets.digitalocean.key");
/// A check's answer that does not prove access to the approved scope.
pub const CHECK: Code = Code::new("buckets.digitalocean.check");

/// The Spaces key lookup, by id. The host adds `Authorization: Bearer` with the team's token.
pub const KEYS_API: &str = "https://api.digitalocean.com/v2/spaces/keys/";
const DOMAIN: &str = ".digitaloceanspaces.com";

/// Regions offering Spaces Standard Storage.
pub const REGIONS: &[&str] = &[
    "ams3", "atl1", "blr1", "fra1", "lon1", "mkc1", "nyc3", "ric1", "sfo2", "sfo3", "sgp1", "syd1",
    "tor1",
];

/// An approved Spaces source.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Source {
    pub region: String,
    pub bucket: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub prefix: String,
}

fn bucket_name(name: &str) -> bool {
    (3..=63).contains(&name.len())
        && name
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphanumeric)
        && name
            .as_bytes()
            .last()
            .is_some_and(u8::is_ascii_alphanumeric)
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// Whether `id` may be a Spaces key id.
pub fn valid_key_id(id: &str) -> bool {
    (1..=128).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

fn problem(code: Code, why: &str) -> Problems {
    Problems::one(Problem::error(code, why))
}

impl Source {
    /// Checks the connection (`buckets.digitalocean.source`).
    pub fn validate(&self) -> Result<(), Problems> {
        if !REGIONS.contains(&self.region.as_str()) {
            return Err(problem(SOURCE, "select a supported Spaces region"));
        }
        if !bucket_name(&self.bucket) {
            return Err(problem(SOURCE, "enter a valid Spaces bucket name"));
        }
        if !valid_prefix(&self.prefix) {
            return Err(problem(
                SOURCE,
                "a Spaces prefix is at most 1024 bytes, with no control characters",
            ));
        }
        Ok(())
    }

    /// Its endpoint.
    pub fn endpoint(&self) -> Endpoint {
        Endpoint {
            base: format!("https://{}{DOMAIN}", self.region),
            region: self.region.clone(),
        }
    }

    /// The run's source for account `name`, narrowed to `narrowed` within the approved prefix.
    pub fn bind(&self, name: &str, narrowed: Option<&str>) -> Result<S3Source, Problems> {
        self.validate()?;
        let prefix = narrow(&self.prefix, narrowed)?;
        let e = self.endpoint();
        Ok(S3Source {
            account: format!("digitalocean:{name}"),
            endpoint: e.base,
            region: e.region,
            bucket: self.bucket.clone(),
            prefix: prefix.into(),
        })
    }
}

/// The key lookup's URL for `keys`' id (`buckets.digitalocean.key` for an id that is not one).
pub fn key_lookup_url(keys: &Keys) -> Result<String, Problems> {
    if !valid_key_id(&keys.access_key_id)
        || !(1..=512).contains(&keys.secret_access_key.len())
        || !keys.secret_access_key.bytes().all(|b| b.is_ascii_graphic())
    {
        return Err(problem(KEY, "invalid Spaces credential"));
    }
    Ok(format!("{KEYS_API}{}", keys.access_key_id))
}

/// Checks the key lookup's answer: the key asked about, with exactly one grant, `read` on the
/// approved bucket (`buckets.digitalocean.key`, `buckets.digitalocean.check`).
pub fn check_key(source: &Source, keys: &Keys, status: u16, body: &str) -> Result<(), Problems> {
    if status != 200 {
        return Err(problem(
            CHECK,
            &format!(
                "the Spaces key lookup returned HTTP {status}; check the team and the \
                 spaces_key:read scope"
            ),
        ));
    }
    let v: Value = serde_json::from_str(body)
        .map_err(|_| problem(CHECK, "the Spaces key lookup returned invalid JSON"))?;
    let key = &v["key"];
    let read_only = key["grants"].as_array().is_some_and(|grants| {
        matches!(grants.as_slice(), [grant]
            if grant["bucket"].as_str() == Some(source.bucket.as_str())
                && grant["permission"].as_str() == Some("read"))
    });
    if key["access_key"].as_str() != Some(keys.access_key_id.as_str()) || !read_only {
        return Err(problem(
            KEY,
            "use a Spaces key with only a read grant for the approved bucket",
        ));
    }
    Ok(())
}

/// The signed one-key listing of the approved prefix.
pub fn probe(env: &Env, source: &Source, keys: &Keys) -> Result<Request, Problems> {
    source.validate()?;
    let prefix = Some(source.prefix.as_str()).filter(|p| !p.is_empty());
    Ok(list_objects(
        env,
        &source.endpoint(),
        &source.bucket,
        prefix,
        None,
        1,
        None,
        keys,
    ))
}

/// Checks the probe's answer: a listing within the approved prefix.
pub fn check_probe(source: &Source, status: u16, body: &str) -> Result<(), Problems> {
    if status != 200 {
        return Err(problem(
            CHECK,
            &format!("the Spaces listing returned HTTP {status}"),
        ));
    }
    let listing = parse_list_objects(body)
        .map_err(|_| problem(CHECK, "Spaces returned an invalid object listing"))?;
    probe_in_scope(&listing, &source.prefix)
}

/// What `buckets.digitalocean` is: its tools and problem codes.
pub fn declaration() -> Declaration {
    let src = |extra: Value| {
        let mut s = json!({
            "type": "object",
            "required": ["source"],
            "properties": { "source": { "type": "object" } }
        });
        if let (Some(p), Some(e)) = (s["properties"].as_object_mut(), extra.as_object()) {
            p.extend(e.clone());
        }
        s
    };
    Declaration::new(
        "buckets.digitalocean",
        "DigitalOcean Spaces as a source: connections, their read-only check, and the run's source.",
        pigeon_kit::version!(),
    )
    .depends("buckets", "^0.1")
    .depends("buckets.s3", "^0.1")
    .tool(
        tool("bind")
            .read()
            .describe("Checks a connection and answers the run's source.")
            .input(src(json!({ "name": { "type": "string" }, "prefix": { "type": "string" } }))),
    )
    .tool(
        tool("probe")
            .read()
            .describe("The connection check's two requests: the key lookup and a signed listing.")
            .input(src(json!({ "keys": { "type": "object" } }))),
    )
    .tool(
        tool("check")
            .read()
            .describe("Whether the check's answers prove a read-only key that reads the prefix.")
            .input(src(json!({
                "keys": { "type": "object" },
                "lookup": { "type": "object" },
                "listing": { "type": "object" }
            }))),
    )
    .placement(Placement::Inline)
    .problem(code(SOURCE).summary("A Spaces connection that is not well formed."))
    .problem(code(KEY).summary("A Spaces key with more than a read grant on the bucket."))
    .problem(code(CHECK).summary("A check's answer that does not prove access."))
}

/// `buckets.digitalocean`'s tools.
pub struct DigitalOcean;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BindArgs {
    source: Source,
    #[serde(default = "default_name")]
    name: String,
    #[serde(default)]
    prefix: Option<String>,
}

fn default_name() -> String {
    "spaces".into()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProbeArgs {
    source: Source,
    keys: Keys,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Answer {
    status: u16,
    body: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CheckArgs {
    source: Source,
    keys: Keys,
    lookup: Answer,
    listing: Answer,
}

impl Pure for DigitalOcean {
    fn declaration() -> Declaration {
        declaration()
    }

    fn call(env: &Env, tool: &str, input: &Value) -> Result<Value, Problems> {
        match tool {
            "bind" => {
                let a: BindArgs = args(input)?;
                output(&a.source.bind(&a.name, a.prefix.as_deref())?)
            }
            "probe" => {
                let a: ProbeArgs = args(input)?;
                a.source.validate()?;
                output(&json!({
                    "lookup": { "method": "GET", "url": key_lookup_url(&a.keys)?, "auth": "bearer" },
                    "listing": probe(env, &a.source, &a.keys)?,
                }))
            }
            "check" => {
                let a: CheckArgs = args(input)?;
                a.source.validate()?;
                check_key(&a.source, &a.keys, a.lookup.status, &a.lookup.body)?;
                check_probe(&a.source, a.listing.status, &a.listing.body)?;
                output(&json!({ "ok": true }))
            }
            other => Err(unknown_tool(&declaration(), other)),
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn its_declaration_checks() {
        let problems = pigeon_kit::declare::check(&super::declaration());
        assert!(problems.is_empty(), "{problems}");
    }
}
