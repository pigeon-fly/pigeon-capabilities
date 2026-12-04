//! `cargo xtask new <path>`: a crate scaffold, named from its path.

use std::path::Path;

use pigeon_kit_declare::{Names, Role, names_for_path};
use pigeon_kit_problem::Problems;

use crate::problem;

pub fn run(root: &Path, args: &[String]) -> Result<Problems, Problems> {
    let mut path = None;
    let mut summary = None;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--summary" => summary = it.next().cloned(),
            other if path.is_none() => path = Some(other.to_owned()),
            other => {
                return Err(Problems::one(problem(
                    "xtask.usage",
                    format!("new takes one path, not also `{other}`"),
                )));
            }
        }
    }
    let path = path.ok_or_else(|| {
        Problems::one(problem(
            "xtask.usage",
            "usage: cargo xtask new <path> [--summary <text>]",
        ))
    })?;
    let names = names_for_path(&path)?;
    let dir = root.join(&names.path);
    if dir.exists() {
        return Err(Problems::one(problem(
            "xtask.exists",
            format!("{} already exists", names.path),
        )));
    }
    let summary =
        summary.unwrap_or_else(|| format!("{}: say what it does in one line.", names.component));
    for (file, text) in files(&names, &summary) {
        let at = dir.join(file);
        if let Some(parent) = at.parent() {
            std::fs::create_dir_all(parent).map_err(|e| io(&names.path, &e))?;
        }
        std::fs::write(&at, text).map_err(|e| io(&names.path, &e))?;
    }
    println!(
        "made {} ({}, component {}, layer {}). The workspace glob includes it.",
        names.path,
        names.crate_name,
        names.component,
        names.layer()
    );
    if matches!(names.role, Role::Kit) {
        println!(
            "add it to [workspace.dependencies] and to the pigeon-kit facade:\n  {} = {{ path = \"{}\" }}",
            names.crate_name, names.path
        );
    }
    Ok(Problems::new())
}

fn io(path: &str, e: &std::io::Error) -> Problems {
    Problems::one(problem("xtask.read", format!("{path}: {e}")))
}

/// The scaffold's files, by path within the crate.
pub fn files(n: &Names, summary: &str) -> Vec<(&'static str, String)> {
    let kit = matches!(n.role, Role::Kit | Role::Facade);
    let (deps, dev) = if kit {
        (
            "pigeon-kit-problem.workspace = true\n".to_owned(),
            String::new(),
        )
    } else {
        (
            "pigeon-kit.workspace = true\nserde.workspace = true\nserde_json.workspace = true\n"
                .to_owned(),
            "\n[dev-dependencies]\npigeon-kit-testing.workspace = true\n".to_owned(),
        )
    };
    let cargo = format!(
        "[package]\nname = \"{name}\"\ndescription = \"{desc}\"\nversion = \"0.1.0\"\n\
         edition.workspace = true\nrust-version.workspace = true\nlicense.workspace = true\n\
         repository.workspace = true\npublish.workspace = true\n\n[dependencies]\n{deps}{dev}\n\
         [lints]\nworkspace = true\n",
        name = n.crate_name,
        desc = summary.replace('"', "'"),
    );
    let lib = if kit {
        format!("//! {summary}\n#![forbid(unsafe_code)]\n")
    } else {
        format!(
            "//! {summary}\n#![forbid(unsafe_code)]\n\nuse pigeon_kit::Declaration;\n\n\
             /// What `{component}` is: its tools, writes, options and problems.\n\
             pub fn declaration() -> Declaration {{\n    \
             Declaration::new(\"{component}\", \"{summary}\", pigeon_kit::version!())\n}}\n\n\
             #[cfg(test)]\nmod tests {{\n    #[test]\n    fn its_declaration_checks() {{\n        \
             let problems = pigeon_kit::declare::check(&super::declaration());\n        \
             assert!(problems.is_empty(), \"{{problems}}\");\n    }}\n}}\n",
            component = n.component,
            summary = summary.replace('"', "'"),
        )
    };
    let readme = format!(
        "# {name}\n\n{summary}\n\nComponent `{component}`, layer {layer} ({role:?}).\n\n\
         ## Deferred\n\n- Everything: this crate was just made.\n",
        name = n.crate_name,
        component = n.component,
        layer = n.layer(),
        role = n.role,
    );
    let changelog = "# Newest first. The top entry equals the crate's version; a breaking entry \
                     names its migration\n# and moves MAJOR (MINOR below 1.0.0).\n\n[[entry]]\n\
                     version = \"0.1.0\"\nsummary = \"Made.\"\n"
        .to_owned();
    vec![
        ("Cargo.toml", cargo),
        ("README.md", readme),
        ("CHANGELOG.toml", changelog),
        ("src/lib.rs", lib),
        (
            "fixtures/README.md",
            "Fixtures for this crate: see kit/fixtures for the formats.\n".to_owned(),
        ),
        ("tests/.gitkeep", String::new()),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scaffolds_from_the_path() {
        let n = names_for_path("capabilities/email/imap").expect("a crate path");
        let f = files(&n, "IMAP, as requests and replies.");
        let cargo = &f[0].1;
        assert!(cargo.contains("name = \"pigeon-email-imap\""));
        assert!(cargo.contains("pigeon-kit-testing"));
        assert!(f[3].1.contains("#![forbid(unsafe_code)]"));
        assert!(f[3].1.contains("Declaration::new(\"email.imap\""));
        let kit = files(&names_for_path("kit/clock").expect("a kit path"), "x");
        assert!(!kit[3].1.contains("declaration"));
    }
}
