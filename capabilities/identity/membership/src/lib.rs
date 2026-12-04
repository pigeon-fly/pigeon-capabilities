//! Who belongs to a space, and with which role (design.md, "Federation: every call names a
//! space"; mapping.md, `users`: `membership.rs` roles).
//!
//! Identity stays platform-level: one sign-in and one set of passkeys per person. What a person
//! may do in a space is their [`Role`] there: `viewer`, `operator` or `owner`, kept by the host
//! by (space, person), never in the space's record, so a record's digest never changes with who
//! belongs to it. A platform admin is `owner` everywhere without a row.
//!
//! - **Reads** need `viewer` or above on the space they are about.
//! - **Writes**, and approving or denying a change to a space, need `operator`.
//! - **Managing members** needs `owner` there, or a platform admin; the last owner stays one
//!   unless the platform has an admin ([`member_change`]).
//! - **Calls across spaces** ask [`Access::exact_role`]: a role the person really holds, never
//!   the admin's implied one, so an admin who wants to federate is a member like anyone else.
//!
//! The host reads a person's [`Access`] now, on every request; this crate only decides.
//!
//! ```
//! use pigeon_identity_membership::{Access, Role};
//!
//! let access = Access::new("person-b", Some("home-a"))
//!     .space("home-a", Some(Role::Owner))
//!     .space("tenant-a", Some(Role::Viewer));
//! assert!(access.check(Some("tenant-a"), Role::Viewer).is_ok());
//! assert_eq!(
//!     access.check(Some("tenant-a"), Role::Operator).unwrap_err().codes(),
//!     ["identity.membership.role"]
//! );
//! ```
#![forbid(unsafe_code)]

use std::collections::BTreeMap;

use pigeon_kit::declare::{Access as ToolAccess, code};
use pigeon_kit::machine::{args, output, unknown_tool};
use pigeon_kit::{Code, Declaration, Env, Problem, Problems, Pure, tool};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// The component's name.
pub const NAME: &str = "identity.membership";

/// This crate's problem codes.
pub mod codes {
    use pigeon_kit::Code;

    /// The person is not a member of the space at all.
    pub const NOT_MEMBER: Code = Code::new("identity.membership.not_member");
    /// The person is a member, but with too weak a role.
    pub const ROLE: Code = Code::new("identity.membership.role");
    /// There is no home space yet, so only an admin may act platform-wide.
    pub const NO_HOME: Code = Code::new("identity.membership.no_home");
    /// The space named is not one the platform holds.
    pub const UNKNOWN_SPACE: Code = Code::new("identity.membership.unknown_space");
    /// The last owner stays one unless the platform has an admin.
    pub const LAST_OWNER: Code = Code::new("identity.membership.last_owner");
    /// A role does not parse.
    pub const INVALID_ROLE: Code = Code::new("identity.membership.invalid_role");
}

/// A person's role in one space, weakest first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    /// Reads the space.
    Viewer,
    /// Reads, writes and approves changes to the space.
    Operator,
    /// As an operator, and manages who belongs to the space.
    Owner,
}

impl Role {
    /// Every role, weakest first.
    pub const ALL: [Role; 3] = [Role::Viewer, Role::Operator, Role::Owner];

    /// Its name, as the host keeps it.
    pub fn name(self) -> &'static str {
        match self {
            Role::Viewer => "viewer",
            Role::Operator => "operator",
            Role::Owner => "owner",
        }
    }

    /// The role named `s`.
    pub fn parse(s: &str) -> Option<Role> {
        Role::ALL.into_iter().find(|r| r.name() == s)
    }

    /// The role a tool of this access needs: `viewer` to read, `operator` to write or approve.
    pub fn needed_for(access: ToolAccess) -> Role {
        match access {
            ToolAccess::Read => Role::Viewer,
            ToolAccess::Write | ToolAccess::Approve => Role::Operator,
        }
    }
}

/// A role to set, or `none` to remove a person from a space: what a member change takes.
pub fn parse_setting(s: &str) -> Result<Option<Role>, Problems> {
    match s.trim() {
        "none" => Ok(None),
        t => Role::parse(t).map(Some).ok_or_else(|| {
            Problems::one(
                Problem::error(
                    codes::INVALID_ROLE,
                    format!("`{t}` is not a role: write owner, operator, viewer or none"),
                )
                .with("role", t),
            )
        }),
    }
}

/// What a person may do across spaces, as the host reads it now.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Access {
    /// The person's id.
    pub person: String,
    /// Whether they are a platform admin: `owner` everywhere, but never a member by that alone.
    pub admin: bool,
    /// Their role in each space they belong to.
    pub roles: BTreeMap<String, Role>,
    /// The home space's id, when there is one.
    pub home: Option<String>,
    /// Every space's id on the platform.
    pub spaces: Vec<String>,
}

impl Access {
    /// A person with no roles, on a platform whose home space is `home`.
    pub fn new(person: impl Into<String>, home: Option<&str>) -> Self {
        let home = home.map(str::to_owned);
        Access {
            person: person.into(),
            admin: false,
            roles: BTreeMap::new(),
            spaces: home.iter().cloned().collect(),
            home,
        }
    }

    /// With space `id` on the platform, and the person's role there (`None`: not a member).
    pub fn space(mut self, id: &str, role: Option<Role>) -> Self {
        if !self.knows(id) {
            self.spaces.push(id.to_owned());
        }
        match role {
            Some(r) => {
                self.roles.insert(id.to_owned(), r);
            }
            None => {
                self.roles.remove(id);
            }
        }
        self
    }

    /// As a platform admin.
    pub fn admin(mut self) -> Self {
        self.admin = true;
        self
    }

    /// Whether the platform holds space `id`.
    pub fn knows(&self, id: &str) -> bool {
        self.spaces.iter().any(|s| s == id)
    }

    /// The space a request naming `space` is about: that one when it exists, else the home space
    /// (a platform-wide request, or a space being made).
    pub fn concerned(&self, space: Option<&str>) -> Option<String> {
        match space {
            Some(id) if self.knows(id) => Some(id.to_owned()),
            _ => self.home.clone(),
        }
    }

    /// The person's role in `space`: `owner` for an admin.
    pub fn role(&self, space: &str) -> Option<Role> {
        if self.admin {
            Some(Role::Owner)
        } else {
            self.roles.get(space).copied()
        }
    }

    /// The role the person really holds in `space`, an admin's implied one left out: what calls
    /// across spaces ask.
    pub fn exact_role(&self, space: &str) -> Option<Role> {
        if self.knows(space) {
            self.roles.get(space).copied()
        } else {
            None
        }
    }

    /// Whether the person has `need` or above in the space a request naming `space` is about
    /// ([`Access::concerned`]).
    pub fn check(&self, space: Option<&str>, need: Role) -> Result<(), Problems> {
        if self.admin {
            return Ok(());
        }
        let Some(id) = self.concerned(space) else {
            return Err(Problems::one(
                Problem::error(
                    codes::NO_HOME,
                    "there is no home space yet, so only an admin can do this",
                )
                .ask_person(),
            ));
        };
        match self.role(&id) {
            Some(have) if have >= need => Ok(()),
            have => Err(Problems::one(refusal(&id, need, have))),
        }
    }

    /// Of `ids`, the spaces the person may see: all for an admin, else those they have a role
    /// in.
    pub fn visible<'a>(&self, ids: impl IntoIterator<Item = &'a str>) -> Vec<&'a str> {
        ids.into_iter()
            .filter(|id| self.role(id).is_some())
            .collect()
    }

    /// Whether the person may change who belongs to `space`: an admin, or its owner.
    pub fn may_manage(&self, space: &str) -> Result<(), Problems> {
        if !self.knows(space) {
            return Err(Problems::one(
                Problem::error(codes::UNKNOWN_SPACE, format!("there is no space `{space}`"))
                    .with("space", space),
            ));
        }
        match self.role(space) {
            Some(Role::Owner) => Ok(()),
            have => Err(Problems::one(
                refusal(space, Role::Owner, have)
                    .with("why", "only an owner or a platform admin manages members"),
            )),
        }
    }
}

/// Why a person without `need` in `space` is refused: `identity.membership.not_member`, or
/// `identity.membership.role` naming the role they have.
pub fn refusal(space: &str, need: Role, have: Option<Role>) -> Problem {
    let (code, you): (Code, String) = match have {
        None => (codes::NOT_MEMBER, "not a member".into()),
        Some(r) => (codes::ROLE, format!("a {}", r.name())),
    };
    let mut p = Problem::error(
        code,
        format!(
            "this needs {} or above in space {space}; you are {you} there",
            need.name()
        ),
    )
    .with("space", space)
    .with("need", need.name());
    if let Some(r) = have {
        p = p.with("have", r.name());
    }
    p
}

/// Whether `target` may get `role` (or be removed, `None`) in a space whose owners are
/// `owners`, on a platform with `admins` admins: the last owner stays one unless the platform
/// has an admin, who is owner everywhere. Who asks is checked by [`Access::may_manage`].
pub fn member_change(
    owners: &[String],
    admins: usize,
    target: &str,
    role: Option<Role>,
) -> Result<(), Problems> {
    let last = owners.len() <= 1 && owners.iter().any(|o| o == target);
    if last && role != Some(Role::Owner) && admins == 0 {
        return Err(Problems::one(
            Problem::error(
                codes::LAST_OWNER,
                "this is the space's last owner and the platform has no admin; make another \
                 person owner first",
            )
            .with("person", target),
        ));
    }
    Ok(())
}

/// What `identity.membership` is: its tools and problems.
pub fn declaration() -> Declaration {
    Declaration::new(
        NAME,
        "Who belongs to a space, and with which role",
        pigeon_kit::version!(),
    )
    .tool(
        tool("check")
            .read()
            .describe("Whether a person has a role or above in the space a request is about.")
            .input(json!({
                "type": "object",
                "required": ["access", "need"],
                "properties": {
                    "access": {"type": "object"},
                    "space": {"type": "string"},
                    "need": {"enum": ["viewer", "operator", "owner"]}
                }
            })),
    )
    .tool(
        tool("visible")
            .read()
            .describe("Of the spaces given, those the person may see.")
            .input(json!({
                "type": "object",
                "required": ["access", "spaces"],
                "properties": {"access": {"type": "object"}, "spaces": {"type": "array"}}
            })),
    )
    .tool(
        tool("member_change")
            .read()
            .describe("Whether a member change may be made: who asks, and the last owner rule.")
            .input(json!({
                "type": "object",
                "required": ["access", "space", "target", "role", "owners"],
                "properties": {
                    "access": {"type": "object"},
                    "space": {"type": "string"},
                    "target": {"type": "string"},
                    "role": {"enum": ["viewer", "operator", "owner", "none"]},
                    "owners": {"type": "array"},
                    "admins": {"type": "integer"}
                }
            })),
    )
    .problem(code(codes::NOT_MEMBER).summary("Not a member of the space."))
    .problem(code(codes::ROLE).summary("A member, with too weak a role."))
    .problem(code(codes::NO_HOME).summary("No home space yet: only an admin may act."))
    .problem(code(codes::UNKNOWN_SPACE).summary("No such space."))
    .problem(code(codes::LAST_OWNER).summary("The last owner stays one."))
    .problem(code(codes::INVALID_ROLE).summary("A role does not parse."))
}

/// `identity.membership` as a pure capability.
pub struct Membership;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CheckArgs {
    access: Access,
    #[serde(default)]
    space: Option<String>,
    need: Role,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct VisibleArgs {
    access: Access,
    spaces: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ChangeArgs {
    access: Access,
    space: String,
    target: String,
    role: String,
    owners: Vec<String>,
    #[serde(default)]
    admins: usize,
}

impl Pure for Membership {
    fn declaration() -> Declaration {
        declaration()
    }

    fn call(_env: &Env, name: &str, input: &Value) -> Result<Value, Problems> {
        match name {
            "check" => {
                let a: CheckArgs = args(input)?;
                a.access.check(a.space.as_deref(), a.need)?;
                let about = a.access.concerned(a.space.as_deref());
                let role = about.as_deref().and_then(|s| a.access.role(s));
                output(&json!({"allowed": true, "space": about, "role": role}))
            }
            "visible" => {
                let a: VisibleArgs = args(input)?;
                let seen = a.access.visible(a.spaces.iter().map(String::as_str));
                output(&json!({ "spaces": seen }))
            }
            "member_change" => {
                let a: ChangeArgs = args(input)?;
                let role = parse_setting(&a.role)?;
                a.access.may_manage(&a.space)?;
                member_change(&a.owners, a.admins, &a.target, role)?;
                output(&json!({"allowed": true, "role": role}))
            }
            other => Err(unknown_tool(&declaration(), other)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn its_declaration_checks() {
        let problems = pigeon_kit::declare::check(&declaration());
        assert!(problems.is_empty(), "{problems}");
    }

    #[test]
    fn roles_order_and_parse() {
        assert!(Role::Viewer < Role::Operator && Role::Operator < Role::Owner);
        for r in Role::ALL {
            assert_eq!(Role::parse(r.name()), Some(r));
        }
        assert_eq!(parse_setting(" none ").unwrap(), None);
        assert_eq!(
            parse_setting("admin").unwrap_err().codes(),
            ["identity.membership.invalid_role"]
        );
        assert_eq!(Role::needed_for(ToolAccess::Approve), Role::Operator);
    }

    #[test]
    fn exact_roles_leave_the_admin_out() {
        let a = Access::new("person-b", Some("home-a"))
            .space("tenant-a", None)
            .admin();
        assert_eq!(a.role("tenant-a"), Some(Role::Owner));
        assert_eq!(a.exact_role("tenant-a"), None);
        assert!(a.check(Some("tenant-a"), Role::Owner).is_ok());
        let b = Access::new("person-b", None);
        assert_eq!(
            b.check(None, Role::Viewer).unwrap_err().codes(),
            ["identity.membership.no_home"]
        );
    }
}
