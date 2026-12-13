//! What the API's results read as, and what an upload names.

use serde::{Deserialize, Serialize};

use crate::http::Token;

/// An id that may be `null`.
fn id_or_none<'de, D>(d: D) -> Result<String, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(Option::<String>::deserialize(d)?.unwrap_or_default())
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct ZoneInfo {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub status: String,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct ScriptInfo {
    pub id: String,
    /// Its Durable Object migration tag, when it has one.
    #[serde(default)]
    pub migration_tag: Option<String>,
}

/// One rule of an R2 bucket's lock, as the API reads and writes it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LockRule {
    pub id: String,
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prefix: Option<String>,
    pub condition: LockCondition,
}

/// How long a lock rule holds.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum LockCondition {
    /// Each object for this long after it was written.
    Age {
        #[serde(rename = "maxAgeSeconds")]
        max_age_seconds: u64,
    },
    /// Until a date.
    Date { date: String },
    /// For ever.
    Indefinite,
}

impl LockCondition {
    /// Whole days for an age; none for ever. A date-bound rule counts as for ever: pigeon
    /// never writes one, and it is the stronger reading.
    pub fn days(&self) -> Option<u32> {
        match self {
            LockCondition::Age { max_age_seconds } => {
                Some(u32::try_from(max_age_seconds / 86_400).unwrap_or(u32::MAX))
            }
            LockCondition::Date { .. } | LockCondition::Indefinite => None,
        }
    }
}

/// One rule of an R2 bucket's object lifecycle, as the API reads and writes it (plan.md S5:
/// an imported bucket being removed).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LifecycleRule {
    pub id: String,
    pub enabled: bool,
    #[serde(default)]
    pub conditions: LifecycleConditions,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delete_objects_transition: Option<DeleteTransition>,
    /// When a multipart upload left unfinished is aborted (0.18.0: pigeon's tidy rule).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub abort_multipart_uploads_transition: Option<DeleteTransition>,
}

/// The keys a lifecycle rule covers: those under `prefix`, every key when empty.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LifecycleConditions {
    #[serde(default)]
    pub prefix: String,
}

/// When a lifecycle rule deletes an object.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeleteTransition {
    pub condition: Expiry,
}

/// An object's age past which it is deleted (`type` `Age`, in seconds), or a date.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Expiry {
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_age: Option<u64>,
}

impl LifecycleRule {
    /// Whether it deletes every object of the bucket by its age.
    pub fn expires_all(&self) -> bool {
        self.enabled
            && self.conditions.prefix.is_empty()
            && self
                .delete_objects_transition
                .as_ref()
                .is_some_and(|t| t.condition.kind == "Age" && t.condition.max_age.is_some())
    }
}

/// A bucket's lifecycle rules.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub(crate) struct LifecycleRules {
    #[serde(default)]
    pub rules: Vec<LifecycleRule>,
}

/// A bucket's lifecycle rules as the API answers them, every field kept (0.18.0): the
/// owner's are written back as they were read.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub(crate) struct RawLifecycleRules {
    #[serde(default)]
    pub rules: Vec<serde_json::Value>,
}

impl LifecycleRule {
    /// A rule over the keys under `prefix`: each object deleted `days` after it was written.
    pub fn delete_after(id: &str, prefix: &str, days: u64) -> Self {
        LifecycleRule {
            id: id.into(),
            enabled: true,
            conditions: LifecycleConditions {
                prefix: prefix.into(),
            },
            delete_objects_transition: Some(DeleteTransition::age(days)),
            abort_multipart_uploads_transition: None,
        }
    }

    /// A rule over every key: each multipart upload left unfinished aborted `days` after it
    /// began.
    pub fn abort_after(id: &str, days: u64) -> Self {
        LifecycleRule {
            id: id.into(),
            enabled: true,
            conditions: LifecycleConditions::default(),
            delete_objects_transition: None,
            abort_multipart_uploads_transition: Some(DeleteTransition::age(days)),
        }
    }
}

impl DeleteTransition {
    /// An age of `days`, in seconds.
    pub fn age(days: u64) -> Self {
        DeleteTransition {
            condition: Expiry {
                kind: "Age".into(),
                max_age: Some(days * 86_400),
            },
        }
    }
}

/// A bucket's lock rules.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub(crate) struct LockRules {
    #[serde(default)]
    pub rules: Vec<LockRule>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub(crate) struct SubdomainInfo {
    #[serde(default)]
    pub subdomain: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub(crate) struct ScriptSubdomain {
    #[serde(default)]
    pub enabled: bool,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub(crate) struct BucketInfo {
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub(crate) struct BucketList {
    #[serde(default)]
    pub buckets: Vec<BucketInfo>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct DomainInfo {
    pub id: String,
    pub hostname: String,
    pub service: String,
    #[serde(default)]
    pub zone_id: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DnsRecord {
    #[serde(default)]
    pub id: String,
    pub name: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub content: String,
    #[serde(default)]
    pub proxied: bool,
    #[serde(default)]
    pub priority: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct RouteInfo {
    pub id: String,
    pub pattern: String,
    #[serde(default)]
    pub script: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct RoutingSettings {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub status: Option<String>,
}

/// The records Email Routing needs: a list, or (newer answers) `{ record: [...] }`.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(untagged)]
pub(crate) enum RoutingDns {
    List(Vec<DnsRecord>),
    Wrapped {
        #[serde(default)]
        record: Vec<DnsRecord>,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Matcher {
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Action {
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub value: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct RuleInfo {
    /// Its id; read from `tag` when an answer carries only that.
    #[serde(default, deserialize_with = "id_or_none")]
    pub id: String,
    /// The older name for `id`; some answers carry both, some only this.
    #[serde(default)]
    pub tag: String,
    #[serde(default)]
    pub matchers: Vec<Matcher>,
    #[serde(default)]
    pub actions: Vec<Action>,
    #[serde(default)]
    pub enabled: bool,
}

impl RuleInfo {
    pub(crate) fn mend(r: &mut RuleInfo) {
        if r.id.is_empty() {
            r.id = r.tag.clone();
        }
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct AddressInfo {
    /// Its id; read from `tag` when an answer carries only that.
    #[serde(default, deserialize_with = "id_or_none")]
    pub id: String,
    /// The older name for `id`; some answers carry both, some only this.
    #[serde(default)]
    pub tag: String,
    pub email: String,
    /// When it was verified; none while it waits.
    #[serde(default)]
    pub verified: Option<String>,
}

impl AddressInfo {
    pub(crate) fn mend(a: &mut AddressInfo) {
        if a.id.is_empty() {
            a.id = a.tag.clone();
        }
    }
}

/// A Worker's binding, as the upload's metadata names it.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Binding {
    R2Bucket { name: String, bucket_name: String },
    PlainText { name: String, text: String },
    DurableObjectNamespace { name: String, class_name: String },
}

/// A Worker module to upload.
#[derive(Clone, Debug, PartialEq)]
pub struct Module {
    pub name: String,
    pub content_type: String,
    pub bytes: Vec<u8>,
}

#[derive(Deserialize)]
pub(crate) struct MintedRaw {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub expires_on: Option<String>,
    #[serde(default)]
    pub value: String,
}

/// A token just minted: its value is held in a [`Token`] and never printed.
#[derive(Debug)]
pub struct MintedToken {
    pub id: String,
    pub name: String,
    pub expires_on: Option<String>,
    pub value: Token,
}
