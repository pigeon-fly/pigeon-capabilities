//! `buckets`: object storage a space reads from (design.md, "Domains and roles"). Hosts do the I/O;
//! this crate says what may be read and checks what came back.
//!
//! - [`Account`], [`Provider`], [`Mode`], [`validate`], [`find`]: declared storage accounts.
//! - [`Profile`] and [`Scope`]: the bucket and prefix a space may read, space-relative paths,
//!   and [`PageScope`], continuation tokens bound to one space and listing.
//! - [`Listing`], [`Object`], [`Bucket`]: what listings answer, for every provider.
//! - [`Keys`] and [`parse_keys`]: a key pair that never shows its secret.
//! - [`valid_name`] and [`provider_refusal`]: connections and what a refusal may say.
//! - [`compare()`] and [`Merge`]: a copy's source and target compared by key and size, either
//!   way (`buckets.import`'s and the export's).
#![forbid(unsafe_code)]

pub mod account;
pub mod codes;
pub mod compare;
pub mod connection;
pub mod keys;
pub mod listing;
pub mod scope;

pub use account::{
    Account, Mode, Provider, find, find_for, slug_chars, valid_account_name, valid_bucket, validate,
};
pub use compare::{Comparison, KEYS_MAX, Listed, Merge, Side, SizeDiffers, compare};
pub use connection::{provider_refusal, valid_name};
pub use keys::{Keys, parse_keys};
pub use listing::{Bucket, Listing, Object};
pub use scope::{MAX_PATH, PageScope, Profile, Scope, relative_path};

use pigeon_kit::declare::code;
use pigeon_kit::machine::{args, output, unknown_tool};
use pigeon_kit::{Declaration, Env, Placement, Problem, Problems, Pure, tool};
use serde::Deserialize;
use serde_json::{Value, json};

/// What `buckets` is: its tools and problem codes.
pub fn declaration() -> Declaration {
    let mut d = Declaration::new(
        "buckets",
        "Storage accounts, their scopes, listings and keys: what a space may read from a bucket.",
        pigeon_kit::version!(),
    )
    .tool(
        tool("accounts")
            .read()
            .describe("Checks declared storage accounts and answers their ids.")
            .input(json!({
                "type": "object",
                "required": ["accounts"],
                "properties": { "accounts": { "type": "array", "items": { "type": "object" } } }
            })),
    )
    .tool(
        tool("scope")
            .read()
            .describe(
                "The key or listing prefix of a space-relative path, and a listing kept to it.",
            )
            .input(json!({
                "type": "object",
                "required": ["profile"],
                "properties": {
                    "profile": { "type": "object" },
                    "key": { "type": "string" },
                    "prefix": { "type": "string" },
                    "listing": { "type": "object" }
                }
            })),
    )
    .tool(
        tool("refusal")
            .read()
            .describe("What may be shown of a provider's refusal.")
            .input(json!({
                "type": "object",
                "required": ["status", "body"],
                "properties": {
                    "status": { "type": "integer" },
                    "body": { "type": "string" }
                }
            })),
    )
    .placement(Placement::Inline);
    for (c, summary) in codes::ALL {
        d = d.problem(code(c.clone()).summary(*summary));
    }
    d
}

/// `buckets`' tools.
pub struct Buckets;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AccountsArgs {
    accounts: Vec<Account>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ScopeArgs {
    profile: Profile,
    #[serde(default)]
    key: Option<String>,
    #[serde(default)]
    prefix: Option<String>,
    #[serde(default)]
    listing: Option<Listing>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RefusalArgs {
    status: u16,
    body: String,
}

impl Pure for Buckets {
    fn declaration() -> Declaration {
        declaration()
    }

    fn call(_env: &Env, tool: &str, input: &Value) -> Result<Value, Problems> {
        match tool {
            "accounts" => {
                let a: AccountsArgs = args(input)?;
                validate(&a.accounts).into_result(())?;
                let ids: Vec<String> = a.accounts.iter().map(Account::id).collect();
                output(&json!({ "ids": ids }))
            }
            "scope" => {
                let a: ScopeArgs = args(input)?;
                let scope = a.profile.scope()?;
                let mut out = json!({ "bucket": scope.bucket, "store": scope.store });
                if let Some(k) = &a.key {
                    out["key"] = json!(scope.key(k)?);
                }
                let requested = match &a.prefix {
                    Some(p) => {
                        let full = scope.listing_prefix(p)?;
                        out["prefix"] = json!(full);
                        Some(full)
                    }
                    None => None,
                };
                if let Some(mut listing) = a.listing {
                    let Some(requested) = requested else {
                        return Err(Problems::one(
                            Problem::error(codes::PATH, "a listing needs the prefix it is of")
                                .at_path("prefix"),
                        ));
                    };
                    scope.filter_listing(&requested, &mut listing);
                    out["listing"] = json!(listing);
                }
                Ok(out)
            }
            "refusal" => {
                let a: RefusalArgs = args(input)?;
                output(&json!({ "text": provider_refusal(a.status, &a.body) }))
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
