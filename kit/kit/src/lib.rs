//! The kit, as one dependency (design.md, "Foundations in `kit`").
//!
//! Each kit crate is a module here (`pigeon_kit::env`, `pigeon_kit::wire`, …), and the types
//! nearly every capability names are at the root. A capability depends on `pigeon-kit` and,
//! for its tests, `pigeon-kit-testing`.
//!
//! ```
//! use pigeon_kit::{Declaration, Env, Placement, Problem, Problems, catalogue, codes};
//!
//! mod buckets {
//!     pub fn declaration() -> pigeon_kit::Declaration {
//!         pigeon_kit::Declaration::new("buckets", "Buckets of a space.", pigeon_kit::version!())
//!     }
//! }
//!
//! let offer = catalogue![buckets => Placement::Inline];
//! assert!(offer.check().is_empty());
//! let env = Env::test();
//! let p: Problems = Problem::error(codes::wire::UNKNOWN_TOOL, "no such tool").into();
//! assert_eq!(p.codes(), ["wire.unknown_tool"]);
//! # let _ = (env, Declaration::new("x", "y", pigeon_kit::Version::new(0, 1, 0)));
//! ```
#![forbid(unsafe_code)]

pub use pigeon_kit_address as address;
pub use pigeon_kit_change as change;
pub use pigeon_kit_console as console;
pub use pigeon_kit_declare as declare;
pub use pigeon_kit_env as env;
pub use pigeon_kit_fixtures as fixtures;
pub use pigeon_kit_machine as machine;
pub use pigeon_kit_options as options;
pub use pigeon_kit_problem as problem;
pub use pigeon_kit_version as version;
pub use pigeon_kit_wire as wire;

pub use pigeon_kit_address::{Address, SpaceRef};
pub use pigeon_kit_change::{Digest, Observed, Subject};
pub use pigeon_kit_declare::{
    Declaration, Offer, Placement, Placements, ToolSpec, WriteSpec, catalogue, tool, write,
};
pub use pigeon_kit_env::{Day, Duration, Env};
pub use pigeon_kit_machine::{Common, Machine, Pure, Reply, Run, SchemaRange, Snapshot, Step};
pub use pigeon_kit_options::OptionSpec;
pub use pigeon_kit_problem::{Code, Location, Next, Problem, Problems, Severity, codes};
pub use pigeon_kit_version::{Requirement, Version, version};

#[cfg(test)]
mod tests {
    #[test]
    fn every_module_is_reachable() {
        let env = crate::env::Env::test();
        let to = crate::address::Address::new("home-a", "buckets", "list");
        let mut call = crate::wire::Call::new(to.clone(), serde_json::json!({}));
        crate::wire::seal(b"k", &env, serde_json::Value::Null, None, &mut call);
        assert!(crate::wire::open(b"k", &call, env.now_ms, None).is_ok());
        let subject = crate::Subject::new(to, serde_json::json!({}));
        assert!(subject.digest().to_string().starts_with("v1:"));
        assert!(crate::console::find_area("buckets").is_some());
        assert!(crate::options::parse_bytes("1 MiB").is_some());
        assert!(
            crate::fixtures::contains(&serde_json::json!(1), &serde_json::json!(1), "").is_empty()
        );
        assert_eq!(crate::version!(), crate::Version::new(0, 1, 0));
    }
}
