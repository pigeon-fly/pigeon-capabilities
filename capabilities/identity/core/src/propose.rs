//! Each write as its subject, once its rule holds. Every write but `rename` changes who may
//! sign in, approve or act, so is declared `trust`: the floor keeps it the person's own, never a
//! grant's. The subjects are made in the home space, where the platform's people live.

use pigeon_kit::change::Digest;
use pigeon_kit::{Address, Problem, Problems, Subject};
use serde_json::{Value, json};

use crate::issue::{self, LinkRequest};
use crate::people::{Linked, Removal, removal_lines};
use crate::user::{self, Caller, Kind, User, person_of};
use crate::{NAME, codes};

/// The writes.
pub const INVITE: &str = "invite";
pub const BOOTSTRAP: &str = "bootstrap";
pub const LINK: &str = "link";
pub const UNLINK: &str = "unlink";
pub const REMOVE: &str = "remove";
pub const SET_ADMIN: &str = "set_admin";
pub const REMOVE_PASSKEY: &str = "remove_passkey";
pub const RENAME: &str = "rename";

fn no(code: pigeon_kit::Code, msg: impl Into<String>) -> Problems {
    Problems::one(Problem::error(code, msg))
}

/// The person `actor` acts as; `identity.not_person` for a service user acting for no one or
/// a site visitor.
pub fn acting(actor: &Caller) -> Result<&User, Problems> {
    person_of(actor).ok_or_else(|| {
        no(
            codes::NOT_PERSON,
            "only a person, or an agent acting for one, does this",
        )
    })
}

fn subject(home: &str, tool: &str, change: Value) -> Subject {
    Subject::new(Address::new(home, NAME, tool), change)
}

fn admins_digest(admins: &[String]) -> Result<String, Problems> {
    let mut a = admins.to_vec();
    a.sort();
    Ok(Digest::of_typed("identity.admins", &a)?.to_string())
}

fn user_digest(u: &User) -> Result<String, Problems> {
    Ok(Digest::of_typed("identity.user", u)?.to_string())
}

fn person(target: &User) -> Result<(), Problems> {
    if target.is_person() {
        Ok(())
    } else {
        Err(no(codes::KIND, format!("{} is not a person", target.id)))
    }
}

/// Invite a person by name: an admin's.
pub fn invite(home: &str, actor: &Caller, admin: bool, name: &str) -> Result<Subject, Problems> {
    acting(actor)?;
    user::admin_only(admin, "invite a person")?;
    let name = user::name(name)?;
    Ok(subject(
        home,
        INVITE,
        json!({"name": name, "kind": Kind::Standard}),
    ))
}

/// Make the platform's first person, its first admin, when it has no person yet.
pub fn bootstrap(home: &str, name: &str, people: usize) -> Result<Subject, Problems> {
    user::create(&Kind::Standard, true, people, None)?;
    let name = user::name(name)?;
    Ok(
        subject(home, BOOTSTRAP, json!({"name": name, "admin": true}))
            .observed("people", people.to_string()),
    )
}

/// Let a service user act for the person who approves its request.
pub fn link(
    home: &str,
    request: &LinkRequest,
    approver: &User,
    passkey_id: &str,
    now_ms: i64,
) -> Result<Subject, Problems> {
    let l = issue::approve_link(request, approver, passkey_id, now_ms)?;
    Ok(subject(
        home,
        LINK,
        json!({"service_user_id": l.service_user_id, "standard_user_id": l.standard_user_id}),
    )
    .observed(
        format!("link_request:{}", request.id),
        request.expires_ms.to_string(),
    ))
}

/// Stop a service user acting for a person: the person themselves, or an admin.
pub fn unlink(home: &str, actor: &Caller, admin: bool, link: &Linked) -> Result<Subject, Problems> {
    let me = acting(actor)?;
    if me.id != link.standard_user_id {
        user::admin_only(admin, "disconnect an app acting for another person")?;
    }
    Ok(subject(
        home,
        UNLINK,
        json!({"service_user_id": link.service_user_id, "standard_user_id": link.standard_user_id}),
    )
    .observed(
        format!("link:{}", link.service_user_id),
        link.standard_user_id.clone(),
    ))
}

/// Remove a person and all that is theirs: an admin's, never their own, never the last admin.
pub fn remove(
    home: &str,
    actor: &Caller,
    admin: bool,
    admins: &[String],
    removal: &Removal,
) -> Result<Subject, Problems> {
    let me = acting(actor)?;
    person(&removal.user)?;
    user::person_removal(&me.id, admin, admins, &removal.user.id)?;
    Ok(subject(
        home,
        REMOVE,
        json!({"user_id": removal.user.id, "name": removal.user.name, "lines": removal_lines(removal)}),
    )
    .observed(format!("user:{}", removal.user.id), user_digest(&removal.user)?)
    .observed("admins", admins_digest(admins)?))
}

/// Make a person an admin, or a member again: an admin's; the last admin stays one.
pub fn set_admin(
    home: &str,
    actor: &Caller,
    admin: bool,
    admins: &[String],
    target: &User,
    make: bool,
) -> Result<Subject, Problems> {
    acting(actor)?;
    person(target)?;
    user::admin_only(admin, "change who is an admin")?;
    user::role_change(admins, &target.id, make)?;
    Ok(subject(
        home,
        SET_ADMIN,
        json!({"user_id": target.id, "admin": make}),
    )
    .observed("admins", admins_digest(admins)?))
}

/// Remove a passkey: one's own, or anyone's as an admin; never anyone's last.
pub fn remove_passkey(
    home: &str,
    actor: &Caller,
    admin: bool,
    owner: &str,
    owner_keys: usize,
    passkey_id: &str,
) -> Result<Subject, Problems> {
    let me = acting(actor)?;
    user::passkey_removal(&me.id, admin, owner, owner_keys)?;
    Ok(subject(
        home,
        REMOVE_PASSKEY,
        json!({"user_id": owner, "passkey_id": passkey_id}),
    )
    .observed(format!("passkeys:{owner}"), owner_keys.to_string()))
}

/// Rename a user: themselves, or anyone as an admin.
pub fn rename(
    home: &str,
    actor: &Caller,
    admin: bool,
    target: &User,
    name: &str,
) -> Result<Subject, Problems> {
    let me = acting(actor)?;
    if me.id != target.id {
        user::admin_only(admin, "rename another user")?;
    }
    let name = user::name(name)?;
    Ok(
        subject(home, RENAME, json!({"user_id": target.id, "name": name}))
            .observed(format!("user:{}", target.id), user_digest(target)?),
    )
}
