//! The people list, and what removing one takes away, in words.

use serde::{Deserialize, Serialize};

use crate::user::{Kind, User, initials};

/// A passkey as the list shows it: no key material.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Passkey {
    pub id: String,
    pub user_id: String,
    pub name: String,
    #[serde(default)]
    pub created_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_used_ms: Option<i64>,
}

/// Which service user acts for which person.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Linked {
    pub service_user_id: String,
    pub standard_user_id: String,
}

/// A service user acting for a person.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Acting {
    pub id: String,
    pub name: String,
    /// `app` when it has an OAuth client, else `service`.
    pub kind: String,
    pub added_ms: i64,
}

/// One person, as the list shows them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Person {
    pub id: String,
    pub name: String,
    pub initials: String,
    /// `Admin` or `Person`.
    pub role: String,
    pub admin: bool,
    pub added_ms: i64,
    pub passkeys: Vec<Passkey>,
    pub acting_for_me: Vec<Acting>,
}

/// The people list.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct People {
    pub people: Vec<Person>,
    /// Service users linked to no one.
    pub unlinked: usize,
}

/// The people among `users`, oldest first, each with their passkeys and the service users
/// acting for them (`app` when among `clients`); service users linked to no one are counted.
pub fn people(
    users: &[User],
    links: &[Linked],
    passkeys: &[Passkey],
    clients: &[String],
    admins: &[String],
) -> People {
    let linked_to = |service: &str| {
        links
            .iter()
            .find(|l| l.service_user_id == service)
            .map(|l| l.standard_user_id.as_str())
    };
    let mut persons: Vec<&User> = users.iter().filter(|u| u.is_person()).collect();
    persons.sort_by(|a, b| (a.created_ms, &a.id).cmp(&(b.created_ms, &b.id)));
    let list = persons
        .iter()
        .map(|p| {
            let admin = admins.contains(&p.id);
            Person {
                id: p.id.clone(),
                name: p.name.clone(),
                initials: initials(&p.name),
                role: if admin { "Admin" } else { "Person" }.into(),
                admin,
                added_ms: p.created_ms,
                passkeys: passkeys
                    .iter()
                    .filter(|k| k.user_id == p.id)
                    .cloned()
                    .collect(),
                acting_for_me: users
                    .iter()
                    .filter(|u| u.kind == Kind::Service && linked_to(&u.id) == Some(p.id.as_str()))
                    .map(|u| Acting {
                        id: u.id.clone(),
                        name: u.name.clone(),
                        kind: if clients.contains(&u.id) {
                            "app"
                        } else {
                            "service"
                        }
                        .into(),
                        added_ms: u.created_ms,
                    })
                    .collect(),
            }
        })
        .collect();
    People {
        people: list,
        unlinked: users
            .iter()
            .filter(|u| u.kind == Kind::Service && linked_to(&u.id).is_none())
            .count(),
    }
}

/// A role a person holds in a space.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SpaceRole {
    pub space: String,
    pub role: String,
}

/// What removing a person takes away, as the host counts it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Removal {
    pub user: User,
    #[serde(default)]
    pub passkeys: u64,
    #[serde(default)]
    pub sessions: u64,
    #[serde(default)]
    pub admin: bool,
    #[serde(default)]
    pub roles: Vec<SpaceRole>,
    /// The spaces they are the last owner of.
    #[serde(default)]
    pub last_owner_of: Vec<String>,
    /// The apps acting for them, by name.
    #[serde(default)]
    pub apps: Vec<String>,
    /// The tokens they hold.
    #[serde(default)]
    pub tokens: u64,
}

fn counted(n: u64, noun: &str) -> String {
    if n == 1 {
        format!("1 {noun}")
    } else {
        format!("{n} {noun}s")
    }
}

/// What removing a person takes away, in plain words, and that it cannot be undone.
pub fn removal_lines(r: &Removal) -> Vec<String> {
    let mut lines = vec![
        format!(
            "{} is removed and can no longer sign in or approve.",
            r.user.name
        ),
        format!("Deletes {}.", counted(r.passkeys, "passkey")),
        format!("Ends {}.", counted(r.sessions, "console session")),
    ];
    if r.admin {
        lines.push("Ends their admin role.".into());
    }
    if r.roles.is_empty() {
        lines.push("Removes no space roles.".into());
    } else {
        let roles: Vec<String> = r
            .roles
            .iter()
            .map(|x| format!("{} ({})", x.space, x.role))
            .collect();
        lines.push(format!("Removes their roles: {}.", roles.join(", ")));
    }
    if !r.last_owner_of.is_empty() {
        lines.push(format!(
            "They are the last owner of {}; admins stay owners there.",
            r.last_owner_of.join(", ")
        ));
    }
    if r.apps.is_empty() {
        lines.push("No apps act for them.".into());
    } else {
        lines.push(format!(
            "Disconnects {} acting for them, revoking their tokens: {}.",
            counted(r.apps.len() as u64, "app"),
            r.apps.join(", ")
        ));
    }
    if r.tokens > 0 {
        lines.push(format!("Revokes {} they hold.", counted(r.tokens, "token")));
    }
    lines.push("This cannot be undone.".into());
    lines
}
