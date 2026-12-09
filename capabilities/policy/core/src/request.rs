//! What the policy decides: one call or one subject, by its declared attributes.

use pigeon_kit::address::{Address, SpaceRef};
use pigeon_kit::change::Subject;
use pigeon_kit::declare::{Access, Approvers, Effect, ToolSpec, WriteSpec};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// One request, described by what its tool and write declare, never by its name alone.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    /// Who asks: `person:…`, `ai-agent:planner`, `machine:email.backfill`. Rules may match it;
    /// audit lines keep it.
    pub actor: String,
    /// The space, capability and tool.
    #[serde(with = "pigeon_kit::address::as_text")]
    pub to: Address,
    /// What the tool declares it may do.
    #[serde(default)]
    pub access: Access,
    /// What its write declares it does.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub effects: Vec<Effect>,
    /// Whether its write declares sensitive fields.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub sensitive: bool,
    /// Who its write declares must approve.
    #[serde(default)]
    pub approvers: Approvers,
    /// Whether its write declares it changes who may do what (policy, grants, identity,
    /// trust between spaces).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub trust: bool,
    /// The repository paths it touches (a landing's changed files), when it touches any.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub paths: Vec<String>,
    /// The other space, for a write two spaces approve (federation's `share`, a lease).
    #[serde(default, skip_serializing_if = "Option::is_none", with = "space_text")]
    pub peer: Option<SpaceRef>,
}

/// An optional space written as its text (`tenant-a`, `tenant-a@platform-b.example.test`).
pub mod space_text {
    use pigeon_kit::address::SpaceRef;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(v: &Option<SpaceRef>, s: S) -> Result<S::Ok, S::Error> {
        match v {
            Some(space) => s.collect_str(space),
            None => s.serialize_none(),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<SpaceRef>, D::Error> {
        match Option::<String>::deserialize(d)? {
            Some(text) => SpaceRef::parse(&text)
                .map(Some)
                .map_err(serde::de::Error::custom),
            None => Ok(None),
        }
    }
}

impl Request {
    /// A read of `to`.
    pub fn read(actor: impl Into<String>, to: Address) -> Self {
        Request {
            actor: actor.into(),
            to,
            access: Access::Read,
            effects: Vec::new(),
            sensitive: false,
            approvers: Approvers::Person,
            trust: false,
            paths: Vec::new(),
            peer: None,
        }
    }

    /// A call of the tool `spec` at `to`, as it declares itself.
    pub fn tool(actor: impl Into<String>, to: Address, spec: &ToolSpec) -> Self {
        Request {
            access: spec.access,
            ..Request::read(actor, to)
        }
    }

    /// A subject of the write `spec`. Its paths are the change's `paths` (a list of text) and
    /// its peer the change's `peer` (a space), where the change has them: a write that
    /// touches repository paths or needs both spaces carries them there.
    pub fn subject(actor: impl Into<String>, subject: &Subject, spec: &WriteSpec) -> Self {
        Request {
            actor: actor.into(),
            to: subject.to.clone(),
            access: Access::Write,
            effects: spec.effects.clone(),
            sensitive: !spec.sensitive.is_empty(),
            approvers: spec.approvers,
            trust: spec.trust,
            paths: paths_of(&subject.change),
            peer: peer_of(&subject.change),
        }
    }

    /// Whether any declared effect is destructive.
    pub fn destructive(&self) -> bool {
        self.effects.iter().any(Effect::is_destructive)
    }
}

/// The change's `paths`, when it is a list of text.
pub fn paths_of(change: &Value) -> Vec<String> {
    change
        .get("paths")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

/// The change's `peer`, when it names a space.
pub fn peer_of(change: &Value) -> Option<SpaceRef> {
    change
        .get("peer")
        .and_then(Value::as_str)
        .and_then(|s| SpaceRef::parse(s).ok())
}
