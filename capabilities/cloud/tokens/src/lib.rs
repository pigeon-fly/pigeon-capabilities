//! cloud.tokens: the short-lived Cloudflare tokens an executor mints for each approved plan.
//! What a plan's steps need ([`needs`], [`Needs::read`] for re-planning), the body that mints
//! it ([`mint_body`]), its name ([`name()`], [`parse`]), and the decisions over the account's
//! token list ([`sweep`], [`ceiling`]); a proposal as the executor keeps it and its lock
//! ([`proposal`]). A bucket token ([`bucket`]): object read and write on one R2 bucket for a
//! job's approved time, and the S3 credentials R2 derives from it. Pure: the host holds the
//! parent key, lists the permission groups and tokens, mints and revokes.
#![forbid(unsafe_code)]

pub mod bucket;
pub mod mint;
pub mod name;
pub mod needs;
pub mod proposal;
pub mod used;

use std::collections::BTreeSet;

use pigeon_kit::declare::code;
use pigeon_kit::machine::{args, output, unknown_tool};
use pigeon_kit::{Declaration, Digest, Env, Placement, Problem, Problems, Pure, tool};
use pigeon_spaces_plan::Step;
use pigeon_spaces_plan::account::SeenZone;
use serde::Deserialize;
use serde_json::{Value, json};

pub use bucket::{
    BUCKET_ITEM_WRITE, BUCKET_PREFIX, BUCKET_SCOPE, BUCKET_TTL_MAX_MS, BucketMinted,
    PURPOSE_BUCKET, S3Credentials, bucket_mint_body, bucket_name, bucket_resource, parse_bucket,
    s3_credentials, valid_bucket,
};
pub use mint::{Group, PermissionGroups, TTL_MAX_MS, TTL_MIN_MS, mint_body};
pub use name::{Listed, Minted, Room, SOFT_CEILING, ceiling, listed, name, parse, sweep};
pub use needs::{
    Needs, READ_ARTIFACTS, Scope, StepGroups, ZoneOf, artifacts_groups, group, needs, step_groups,
};
pub use used::{
    MINT_SKEW_MS, Outcome, READ_TTL_MS, Status, TokenUse, WRITE_TTL_MS, left_behind, parent_key,
    skewed,
};

/// The problem codes of `cloud.tokens`.
pub mod codes {
    use pigeon_kit::Code;

    /// An input is not what the tool takes.
    pub const INVALID: Code = Code::new("cloud.tokens.invalid");
    /// A permission group the account does not list.
    pub const GROUP: Code = Code::new("cloud.tokens.group");
    /// A time to live out of bounds.
    pub const TTL: Code = Code::new("cloud.tokens.ttl");
    /// A step's hostname is on no zone of the account.
    pub const ZONE: Code = Code::new("cloud.tokens.zone");
    /// Nothing to mint.
    pub const EMPTY: Code = Code::new("cloud.tokens.empty");
    /// The account is at its token ceiling.
    pub const CEILING: Code = Code::new("cloud.tokens.ceiling");
    /// The executor has no parent key to mint with.
    pub const PARENT: Code = Code::new("cloud.tokens.parent");
}

/// What `cloud.tokens` is: its tools and problems. It only computes.
pub fn declaration() -> Declaration {
    Declaration::new(
        "cloud.tokens",
        "Short-lived Cloudflare tokens per approved plan: what its steps need, the mint body, \
         names and the sweep.",
        pigeon_kit::version!(),
    )
    .tool(
        tool("needs")
            .read()
            .describe(
                "The permission groups and zones a plan's steps need, and what re-planning the \
                 space reads.",
            )
            .input(json!({
                "type": "object",
                "properties": {
                    "steps": {"type": "array"},
                    "account": {"type": "string"},
                    "zones": {"type": "array"}
                },
                "required": ["steps", "account"]
            })),
    )
    .tool(
        tool("mint_body")
            .read()
            .describe("The body of POST /accounts/{id}/tokens for what a plan needs.")
            .input(json!({
                "type": "object",
                "properties": {
                    "needs": {"type": "object"},
                    "groups": {},
                    "space": {"type": "string"},
                    "digest": {"type": "string"},
                    "ttl_ms": {"type": "integer"}
                },
                "required": ["needs", "groups", "space", "digest", "ttl_ms"]
            })),
    )
    .tool(
        tool("bucket_mint_body")
            .read()
            .describe(
                "The body of POST /accounts/{id}/tokens for a bucket token: object read and \
                 write on one R2 bucket, for a job's approved time.",
            )
            .input(json!({
                "type": "object",
                "properties": {
                    "account": {"type": "string"},
                    "bucket": {"type": "string"},
                    "jurisdiction": {"type": "string"},
                    "groups": {},
                    "space": {"type": "string"},
                    "ttl_ms": {"type": "integer"}
                },
                "required": ["account", "bucket", "groups", "space", "ttl_ms"]
            })),
    )
    .tool(
        tool("parse_name")
            .read()
            .describe("What a minted token's name says: its space, plan digest and time.")
            .input(json!({
                "type": "object",
                "properties": {"name": {"type": "string"}},
                "required": ["name"]
            })),
    )
    .tool(
        tool("sweep")
            .read()
            .describe("The ids of pigeon's minted tokens to revoke: expired, or too old.")
            .input(json!({
                "type": "object",
                "properties": {"tokens": {}},
                "required": ["tokens"]
            })),
    )
    .tool(
        tool("ceiling")
            .read()
            .describe("Whether the account has room for another token under the ceiling.")
            .input(json!({
                "type": "object",
                "properties": {
                    "tokens": {},
                    "ceiling": {"type": "integer"}
                },
                "required": ["tokens"]
            })),
    )
    .problem(code(codes::INVALID).summary("an input is not what the tool takes"))
    .problem(code(codes::GROUP).summary("a permission group the account does not list"))
    .problem(
        code(codes::TTL).summary(
            "a time to live under a minute or over 30 minutes (7 days for a bucket token)",
        ),
    )
    .problem(code(codes::ZONE).summary("a step's hostname is on no zone of the account"))
    .problem(code(codes::EMPTY).summary("the steps change nothing in the account"))
    .problem(code(codes::CEILING).summary("the account is at its token ceiling"))
    .problem(code(codes::PARENT).summary("the executor has no parent key to mint with"))
    .placement(Placement::Inline)
}

/// The pure tools of `cloud.tokens`.
pub struct Tokens;

#[derive(Deserialize)]
struct NeedsArgs {
    steps: Vec<Step>,
    account: String,
    #[serde(default)]
    zones: Vec<SeenZone>,
}

#[derive(Deserialize)]
struct MintArgs {
    needs: Needs,
    groups: Value,
    space: String,
    digest: String,
    ttl_ms: i64,
}

#[derive(Deserialize)]
struct BucketArgs {
    account: String,
    bucket: String,
    #[serde(default = "default_jurisdiction")]
    jurisdiction: String,
    groups: Value,
    space: String,
    ttl_ms: i64,
}

fn default_jurisdiction() -> String {
    "default".into()
}

#[derive(Deserialize)]
struct NameArgs {
    name: String,
}

#[derive(Deserialize)]
struct TokensArgs {
    tokens: Value,
    #[serde(default)]
    ceiling: Option<usize>,
}

fn digest(s: &str) -> Result<Digest, Problems> {
    Digest::parse(s).map_err(|_| {
        Problems::one(
            Problem::error(
                codes::INVALID,
                format!("`{s}` is not a plan digest: v1: and 64 lowercase hex digits"),
            )
            .with("digest", s),
        )
    })
}

impl Pure for Tokens {
    fn declaration() -> Declaration {
        declaration()
    }

    fn call(env: &Env, name: &str, input: &Value) -> Result<Value, Problems> {
        match name {
            "needs" => {
                let a: NeedsArgs = args(input)?;
                let n = needs(&a.steps, &a.account, &a.zones)?;
                let zones: BTreeSet<&str> = n
                    .zone_ids()
                    .chain(a.zones.iter().map(|z| z.id.as_str()))
                    .collect();
                let read = Needs::read_for(&a.account, zones);
                let problems = read.check();
                if problems.has_errors() {
                    return Err(problems);
                }
                output(&json!({ "needs": n, "read": read }))
            }
            "mint_body" => {
                let a: MintArgs = args(input)?;
                let groups = PermissionGroups::parse(&a.groups)?;
                let d = digest(&a.digest)?;
                mint_body(&a.needs, &groups, &a.space, &d, a.ttl_ms, env)
            }
            "bucket_mint_body" => {
                let a: BucketArgs = args(input)?;
                let groups = PermissionGroups::parse(&a.groups)?;
                bucket_mint_body(
                    &a.account,
                    &a.bucket,
                    &a.jurisdiction,
                    &groups,
                    &a.space,
                    a.ttl_ms,
                    env,
                )
            }
            "parse_name" => {
                let a: NameArgs = args(input)?;
                output(&parse(&a.name))
            }
            "sweep" => {
                let a: TokensArgs = args(input)?;
                output(&json!({ "revoke": sweep(&listed(&a.tokens)?, env.now_ms) }))
            }
            "ceiling" => {
                let a: TokensArgs = args(input)?;
                let tokens = listed(&a.tokens)?;
                output(&ceiling(
                    &tokens,
                    env.now_ms,
                    a.ceiling.unwrap_or(SOFT_CEILING),
                )?)
            }
            other => Err(unknown_tool(&declaration(), other)),
        }
    }
}

#[cfg(test)]
mod tests;
