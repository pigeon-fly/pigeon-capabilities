//! Storage accounts a space declares: which provider, where, and what they may do. Ported from
//! the platform's `capabilities/data_read.rs`.

use pigeon_kit::{Problem, Problems};
use serde::{Deserialize, Serialize};

use crate::codes;

/// An object storage provider.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    Scaleway,
    DigitalOcean,
    Backblaze,
}

impl Provider {
    /// The short lowercase name used in ids and binding names.
    pub fn slug(&self) -> &'static str {
        match self {
            Provider::Scaleway => "scaleway",
            Provider::DigitalOcean => "digitalocean",
            Provider::Backblaze => "backblaze",
        }
    }

    /// The provider of `slug`.
    pub fn of(slug: &str) -> Option<Provider> {
        Provider::ALL.into_iter().find(|p| p.slug() == slug)
    }

    /// Every provider.
    pub const ALL: [Provider; 3] = [
        Provider::Scaleway,
        Provider::DigitalOcean,
        Provider::Backblaze,
    ];
}

/// What an account may do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    ReadOnly,
    ReadWrite,
}

/// One storage account.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Account {
    pub provider: Provider,
    /// Such as `home-a`.
    pub name: String,
    /// The S3 endpoint, such as `https://s3.fr-par.scw.cloud`, with no trailing slash.
    pub endpoint: String,
    /// The region requests are signed for.
    pub region: String,
    pub mode: Mode,
    /// Empty: any bucket the key can see. Otherwise only these.
    #[serde(default)]
    pub buckets: Vec<String>,
}

impl Account {
    /// A Scaleway account in `region`, such as `fr-par`.
    pub fn scaleway(name: &str, region: &str) -> Self {
        Self::new(
            Provider::Scaleway,
            name,
            format!("https://s3.{region}.scw.cloud"),
            region,
            Mode::ReadWrite,
        )
    }

    /// A DigitalOcean Spaces account in `region`, such as `nyc3`. Read-only.
    pub fn digitalocean(name: &str, region: &str) -> Self {
        Self::new(
            Provider::DigitalOcean,
            name,
            format!("https://{region}.digitaloceanspaces.com"),
            region,
            Mode::ReadOnly,
        )
    }

    /// A Backblaze B2 account in `region`, such as `us-west-004`.
    pub fn backblaze(name: &str, region: &str) -> Self {
        Self::new(
            Provider::Backblaze,
            name,
            format!("https://s3.{region}.backblazeb2.com"),
            region,
            Mode::ReadWrite,
        )
    }

    fn new(provider: Provider, name: &str, endpoint: String, region: &str, mode: Mode) -> Self {
        Self {
            provider,
            name: name.into(),
            endpoint,
            region: region.into(),
            mode,
            buckets: Vec::new(),
        }
    }

    /// The id tools take, such as `scaleway:home-a`.
    pub fn id(&self) -> String {
        format!("{}:{}", self.provider.slug(), self.name)
    }

    /// The name of the secret that holds its key, such as `DATA_READ_SCALEWAY_HOME_A`.
    pub fn binding(&self) -> String {
        format!("DATA_READ_{}_{}", self.provider.slug(), self.name)
            .to_uppercase()
            .replace('-', "_")
    }

    /// Whether it may be used on `bucket`.
    pub fn bucket_allowed(&self, bucket: &str) -> bool {
        self.buckets.is_empty() || self.buckets.iter().any(|b| b == bucket)
    }
}

/// Whether `s` is of `a-z0-9-` and `extra`.
pub fn slug_chars(s: &str, extra: &[char]) -> bool {
    s.chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || extra.contains(&c))
}

/// Whether `bucket` is a plain S3 bucket name: 3 to 63 of `a-z0-9.-`.
pub fn valid_bucket(bucket: &str) -> bool {
    (3..=63).contains(&bucket.len()) && slug_chars(bucket, &['.'])
}

/// Whether `name` is an account name: 1 to 32 of `a-z0-9-`, no `-` at either end.
pub fn valid_account_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 32
        && slug_chars(name, &[])
        && !name.starts_with('-')
        && !name.ends_with('-')
}

/// Checks declared accounts: names, ids, regions, endpoints, buckets, and that DigitalOcean
/// accounts are read-only (`buckets.account`).
pub fn validate(accounts: &[Account]) -> Problems {
    let mut p = Problems::new();
    let mut seen: Vec<String> = Vec::new();
    for (i, a) in accounts.iter().enumerate() {
        let mut bad = |why: &str| {
            p.push(
                Problem::error(
                    codes::ACCOUNT,
                    format!("storage account `{}`: {why}", a.id()),
                )
                .at_path(format!("accounts.{i}")),
            );
        };
        if !valid_account_name(&a.name) {
            bad("the name must be 1 to 32 of a-z, 0-9 and `-`, not at either end");
        }
        if seen.contains(&a.id()) {
            bad("the id is used twice");
        }
        seen.push(a.id());
        if a.region.is_empty() || !slug_chars(&a.region, &[]) {
            bad("the region must be non-empty, of a-z, 0-9 and `-`");
        }
        if !a.endpoint.starts_with("https://") || a.endpoint.ends_with('/') {
            bad("the endpoint must start with https:// and have no trailing `/`");
        }
        if a.provider == Provider::DigitalOcean && a.mode != Mode::ReadOnly {
            bad("DigitalOcean accounts must be read-only");
        }
        if a.buckets.iter().any(|b| !valid_bucket(b)) {
            bad("a bucket name must be 3 to 63 of a-z, 0-9, `.` and `-`");
        }
    }
    p
}

/// The account with id `id`; an unknown id names the known ones (`buckets.unknown_account`).
pub fn find<'a>(accounts: &'a [Account], id: &str) -> Result<&'a Account, Problems> {
    accounts.iter().find(|a| a.id() == id).ok_or_else(|| {
        let known: Vec<String> = accounts.iter().map(Account::id).collect();
        let why = if known.is_empty() {
            "no storage account is set up: create a least-privilege key and declare the account"
                .to_string()
        } else {
            format!("no storage account `{id}`; known: {}", known.join(", "))
        };
        Problems::one(Problem::error(codes::UNKNOWN_ACCOUNT, why).with("known", known))
    })
}

/// The account `id` on `bucket`, if it may be used there (`buckets.bucket`).
pub fn find_for<'a>(
    accounts: &'a [Account],
    id: &str,
    bucket: &str,
) -> Result<&'a Account, Problems> {
    let a = find(accounts, id)?;
    if a.bucket_allowed(bucket) {
        Ok(a)
    } else {
        Err(Problems::one(Problem::error(
            codes::BUCKET,
            format!("`{}` may not be used on that bucket", a.id()),
        )))
    }
}
