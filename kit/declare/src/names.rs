//! Names, from the path (design.md, "Names, from the path").
//!
//! | Path | Crate | Component |
//! |---|---|---|
//! | `capabilities/email/core` | `pigeon-email` | `email` |
//! | `capabilities/email/providers/imap` | `pigeon-email-imap` | `email.imap` |
//! | `capabilities/email/import` | `pigeon-email-import` | `email.import` |
//! | `capabilities/web/templates/site` | `pigeon-site` | `site` |
//! | `kit/env` | `pigeon-kit-env` | `kit.env` |
//! | `kit/kit` | `pigeon-kit` | `kit` |
//!
//! `core` takes the domain's bare name; `providers/` drops out; `templates/<name>` takes the
//! bare name; anything else is `<domain>.<folder>`. The crate is `pigeon-` and the same parts
//! joined with `-`. A release's tag is `<component>-v<version>`.

use pigeon_kit_problem::{Problem, Problems, codes};
use pigeon_kit_version::Version;
use serde::{Deserialize, Serialize};

/// The role folders that hold a whole job, as a machine (layer 4).
pub const JOBS: &[&str] = &["import", "hydrate", "export", "publish", "sync"];

/// Role folders that hold a whole job in one domain only, as `(domain, folder)`: elsewhere the
/// same folder is a part (`capabilities/buckets/dehydrate` is a machine, layer 4, while
/// `capabilities/content/dehydrate` is its rules, a part).
pub const DOMAIN_JOBS: &[(&str, &str)] = &[("buckets", "dehydrate"), ("media", "transcode")];

/// What a crate is, by where it sits.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    /// `kit/<name>`: layer 0.
    Kit,
    /// `kit/kit`, the facade re-exporting `kit`: layer 0.
    Facade,
    /// `capabilities/<domain>/core`: the domain's types and formats, layer 1.
    Core,
    /// `capabilities/<domain>/<part>`: a library part of the domain, layer 2.
    Part,
    /// `capabilities/<domain>/providers/<name>`: one service or protocol, layer 2 (protocol) or
    /// 3 (service); providers of one domain may use each other.
    Provider,
    /// `capabilities/<domain>/templates/<name>`: picked and pinned by name, layer 3.
    Template,
    /// `capabilities/<domain>/<job>` for a job in [`JOBS`] (or, in its domain only,
    /// [`DOMAIN_JOBS`]): a machine, layer 4.
    Job,
}

impl Role {
    /// Its layer: dependencies point to a lower layer (or, for parts and providers, the same).
    pub fn layer(&self) -> u8 {
        match self {
            Role::Kit | Role::Facade => 0,
            Role::Core => 1,
            Role::Part | Role::Provider => 2,
            Role::Template => 3,
            Role::Job => 4,
        }
    }
}

/// The names a crate's path gives it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Names {
    /// The path from the repository's root, without a trailing `/`.
    pub path: String,
    /// The domain; `None` in `kit`.
    pub domain: Option<String>,
    pub role: Role,
    /// What spaces pin: `email.imap`.
    pub component: String,
    /// The crate: `pigeon-email-imap`.
    pub crate_name: String,
}

impl Names {
    /// Its layer.
    pub fn layer(&self) -> u8 {
        self.role.layer()
    }

    /// The release tag for `version`: `email.imap-v1.0.0`.
    pub fn tag(&self, version: &Version) -> String {
        format!("{}-v{version}", self.component)
    }
}

/// A folder name: a lowercase letter, then lowercase letters, digits and `-`.
pub fn valid_segment(s: &str) -> bool {
    s.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
        && !s.ends_with('-')
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn bad_path(path: &str, why: &str) -> Problems {
    Problems::one(
        Problem::error(codes::declare::NAME, format!("`{path}`: {why}")).at_file(path, 0, 0),
    )
}

/// The names of the crate at `path`: `capabilities/<domain>/…` (or `<domain>/…` with the
/// `capabilities/` left out) or `kit/<name>`.
pub fn names_for_path(path: &str) -> Result<Names, Problems> {
    let clean = path.trim().trim_start_matches("./").trim_end_matches('/');
    let parts: Vec<&str> = clean.split('/').collect();
    let under_capabilities = parts.first() == Some(&"capabilities");
    let parts: &[&str] = if under_capabilities {
        &parts[1..]
    } else {
        &parts
    };
    if under_capabilities && parts.first() == Some(&"kit") {
        return Err(bad_path(
            clean,
            "`kit` is not a domain: kit crates sit at kit/<name>",
        ));
    }
    if let Some(bad) = parts.iter().find(|p| !valid_segment(p)) {
        return Err(bad_path(
            clean,
            &format!("`{bad}` is not a folder name: lowercase letters, digits and `-`"),
        ));
    }
    let (domain, role, component, crate_parts): (Option<&str>, Role, String, Vec<&str>) =
        match parts {
            ["kit", "kit"] => (None, Role::Facade, "kit".into(), vec!["kit"]),
            ["kit", name] => (None, Role::Kit, format!("kit.{name}"), vec!["kit", name]),
            [domain, "core"] => (Some(domain), Role::Core, (*domain).into(), vec![domain]),
            [domain, "providers", name] => (
                Some(domain),
                Role::Provider,
                format!("{domain}.{name}"),
                vec![domain, name],
            ),
            [domain, "templates", name] => {
                (Some(domain), Role::Template, (*name).into(), vec![name])
            }
            [_, "providers" | "templates"] => {
                return Err(bad_path(
                    clean,
                    "`providers/` and `templates/` hold crates in folders of their own",
                ));
            }
            [domain, folder]
                if JOBS.contains(folder) || DOMAIN_JOBS.contains(&(*domain, *folder)) =>
            {
                (
                    Some(domain),
                    Role::Job,
                    format!("{domain}.{folder}"),
                    vec![domain, folder],
                )
            }
            [domain, folder] => (
                Some(domain),
                Role::Part,
                format!("{domain}.{folder}"),
                vec![domain, folder],
            ),
            _ => {
                return Err(bad_path(
                    clean,
                    "a crate is at kit/<name>, capabilities/<domain>/<role>, \
                     capabilities/<domain>/providers/<name> or capabilities/<domain>/templates/<name>",
                ));
            }
        };
    if domain == Some("kit") {
        return Err(bad_path(
            clean,
            "`kit` is not a domain: kit crates sit at kit/<name>",
        ));
    }
    let full = if parts.first() == Some(&"kit") {
        clean.to_owned()
    } else {
        format!("capabilities/{}", parts.join("/"))
    };
    Ok(Names {
        path: full,
        domain: domain.map(str::to_owned),
        role,
        component,
        crate_name: format!("pigeon-{}", crate_parts.join("-")),
    })
}

/// Why `from` may not depend on `to`, if it may not: the layer rule.
///
/// - Anything may use `kit`; `kit` uses only `kit`.
/// - Any crate may use any domain's `core`.
/// - Parts, providers, templates and jobs may use any domain's parts (layer 2); a cycle is
///   refused separately (`xtask graph`).
/// - Providers are used only within their own domain, by its providers, templates and jobs.
/// - Templates are used only by their own domain's jobs.
/// - Jobs are never used.
pub fn dependency_problem(from: &Names, to: &Names) -> Option<Problem> {
    let same_domain = from.domain.is_some() && from.domain == to.domain;
    let refuse = |why: &str| {
        Some(
            Problem::error(
                codes::declare::LAYER,
                format!(
                    "{} may not depend on {}: {why}",
                    from.crate_name, to.crate_name
                ),
            )
            .with("from", from.crate_name.as_str())
            .with("to", to.crate_name.as_str()),
        )
    };
    match (from.role, to.role) {
        (_, Role::Kit | Role::Facade) => None,
        (Role::Kit | Role::Facade, _) => refuse("kit depends only on kit"),
        (_, Role::Core) => None,
        (Role::Core, _) => refuse("a domain's core depends only on kit and other cores"),
        (_, Role::Part) => None,
        (Role::Part, _) => refuse("a part depends only on kit, cores and parts"),
        (Role::Provider | Role::Template | Role::Job, Role::Provider) if same_domain => None,
        (_, Role::Provider) => refuse("providers are used only within their own domain"),
        (Role::Job, Role::Template) if same_domain => None,
        (_, Role::Template) => refuse("templates are used only by their own domain's jobs"),
        (_, Role::Job) => refuse("a job is never a dependency"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_design_table() {
        for (path, krate, component) in [
            ("capabilities/email/core", "pigeon-email", "email"),
            (
                "capabilities/email/providers/imap",
                "pigeon-email-imap",
                "email.imap",
            ),
            (
                "capabilities/email/providers/protonmail",
                "pigeon-email-protonmail",
                "email.protonmail",
            ),
            (
                "capabilities/email/import",
                "pigeon-email-import",
                "email.import",
            ),
            (
                "capabilities/buckets/providers/backblaze",
                "pigeon-buckets-backblaze",
                "buckets.backblaze",
            ),
            (
                "capabilities/buckets/hydrate",
                "pigeon-buckets-hydrate",
                "buckets.hydrate",
            ),
            ("capabilities/web/blocks", "pigeon-web-blocks", "web.blocks"),
            ("capabilities/web/templates/site", "pigeon-site", "site"),
            ("web/console", "pigeon-web-console", "web.console"),
            (
                "email/providers/gmail-api",
                "pigeon-email-gmail-api",
                "email.gmail-api",
            ),
            ("kit/env", "pigeon-kit-env", "kit.env"),
            ("kit/kit", "pigeon-kit", "kit"),
            ("./kit/testing/", "pigeon-kit-testing", "kit.testing"),
        ] {
            let n = names_for_path(path).unwrap();
            assert_eq!(
                (n.crate_name.as_str(), n.component.as_str()),
                (krate, component)
            );
        }
        let n = names_for_path("email/import").unwrap();
        assert_eq!(n.path, "capabilities/email/import");
        assert_eq!(n.role, Role::Job);
        assert_eq!(n.tag(&Version::new(1, 0, 0)), "email.import-v1.0.0");
        assert_eq!(names_for_path("buckets/hydrate").unwrap().role, Role::Job);
        // A job in one domain only: the same folder elsewhere is a part.
        assert_eq!(names_for_path("buckets/dehydrate").unwrap().role, Role::Job);
        assert_eq!(
            names_for_path("content/dehydrate").unwrap().role,
            Role::Part
        );
        assert_eq!(names_for_path("git/merge").unwrap().role, Role::Part);
    }

    #[test]
    fn bad_paths() {
        for bad in [
            "capabilities/email",
            "capabilities/email/providers",
            "capabilities/Email/core",
            "capabilities/email/core/extra/x",
            "capabilities/kit/core",
            "kit",
            "capabilities/email/my_part",
            "",
        ] {
            assert!(names_for_path(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn layers() {
        let n = |p: &str| names_for_path(p).unwrap();
        let ok = |a: &str, b: &str| dependency_problem(&n(a), &n(b)).is_none();
        assert!(ok("email/import", "kit/env"));
        assert!(ok("email/import", "content/core"));
        assert!(ok("email/import", "transfer/core"));
        assert!(ok("email/import", "email/providers/imap"));
        assert!(ok("spaces/federation", "identity/membership"));
        assert!(ok("buckets/providers/backblaze", "buckets/providers/s3"));
        assert!(ok("web/console", "web/blocks"));
        assert!(!ok("email/providers/protonmail", "buckets/providers/s3"));
        assert!(!ok("kit/env", "email/core"));
        assert!(!ok("email/core", "email/import"));
        assert!(!ok("content/core", "content/manifest"));
        assert!(!ok("web/blocks", "web/templates/site"));
        assert!(!ok("buckets/hydrate", "email/import"));
        assert!(!ok("email/import", "web/templates/site"));
    }
}
