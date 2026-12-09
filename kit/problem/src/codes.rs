//! The common code families `kit` owns. Capabilities declare their own codes under their
//! component name (`email.backfill.uidvalidity_changed`), never in these families.
//!
//! Codes are contract: a code here is never removed or given another meaning within a major.

use crate::Code;

macro_rules! family {
    ($(#[$doc:meta])* $module:ident { $($(#[$cdoc:meta])* $name:ident = $code:literal;)* }) => {
        $(#[$doc])*
        pub mod $module {
            use crate::Code;
            $($(#[$cdoc])* pub const $name: Code = Code::new($code);)*
            /// Every code of the family.
            pub const ALL: &[Code] = &[$($name),*];
        }
    };
}

family! {
    /// Settings checked against a declaration's `OptionSpec`s (`kit::options`).
    options {
        /// A required option has no value.
        REQUIRED = "options.required";
        /// The value is of the wrong type (text where a number was wanted).
        TYPE = "options.type";
        /// Text does not match the option's pattern.
        PATTERN = "options.pattern";
        /// Text is longer than allowed.
        TOO_LONG = "options.too_long";
        /// A number, size or duration is below the minimum.
        MIN = "options.min";
        /// A number, size or duration is above the maximum.
        MAX = "options.max";
        /// The value is not one of the choices.
        CHOICE = "options.choice";
        /// No option of that name is declared.
        UNKNOWN = "options.unknown";
        /// A row's key appears more than once.
        DUPLICATE = "options.duplicate";
        /// More rows or items than allowed.
        TOO_MANY = "options.too_many";
        /// The declaration of an option is itself wrong (a bad pattern, a default out of range).
        SPEC = "options.spec";
    }
}

family! {
    /// The policy: rules over declared attributes (`policy/core`).
    policy {
        /// The policy refuses it outright.
        DENIED = "policy.denied";
        /// It needs approvers first.
        NEEDS_APPROVAL = "policy.needs_approval";
        /// The policy file is not valid.
        INVALID = "policy.invalid";
    }
}

family! {
    /// Approvals (`approvals/*`).
    approval {
        /// What was observed when it was proposed is no longer so.
        STALE = "approval.stale";
        /// It expired before it ran.
        EXPIRED = "approval.expired";
        /// It was already used: every approval runs once.
        USED = "approval.used";
        /// The fixed floor keeps it with the person: a delegate cannot approve it.
        FLOOR = "approval.floor";
        /// An approver refused it.
        DENIED = "approval.denied";
        /// It still waits for an approver.
        PENDING = "approval.pending";
        /// No such approval.
        NOT_FOUND = "approval.not_found";
        /// The approval is for another digest.
        DIGEST = "approval.digest";
        /// This approver is not one the set asks for.
        APPROVER = "approval.approver";
        /// A delegation grant does not cover it, or its limits are spent.
        GRANT = "approval.grant";
        /// A delegation grant was revoked.
        REVOKED = "approval.revoked";
    }
}

family! {
    /// Calls across spaces (`spaces/federation`).
    federation {
        /// No `share`/`accept` pair grants this call.
        NOT_GRANTED = "federation.not_granted";
        /// The caller is not a member of a space it needs, or not with that role.
        NOT_MEMBER = "federation.not_member";
        /// The tool is not declared shareable.
        NOT_SHAREABLE = "federation.not_shareable";
        /// The app is outside the grant.
        APP = "federation.app";
        /// No such space reachable.
        UNKNOWN_SPACE = "federation.unknown_space";
        /// Another platform's trust is not established.
        PLATFORM = "federation.platform";
    }
}

family! {
    /// Machine snapshots (`kit::machine`).
    snapshot {
        /// The digest does not match the snapshot.
        CORRUPT = "snapshot.corrupt";
        /// The schema is not one this version resumes.
        SCHEMA = "snapshot.schema";
        /// The snapshot is of another component.
        COMPONENT = "snapshot.component";
        /// It was idle longer than the machine's `max_idle`.
        IDLE = "snapshot.idle";
        /// No migration step from its schema.
        NO_MIGRATION = "snapshot.no_migration";
        /// No offered version can resume it.
        STRANDED = "snapshot.stranded";
        /// The state does not decode.
        STATE = "snapshot.state";
    }
}

family! {
    /// The contract between Workers (`kit::wire`).
    wire {
        /// There was no signed caller.
        MISSING = "wire.missing";
        /// The signed caller could not be read.
        MALFORMED = "wire.malformed";
        /// The signature does not match.
        BAD_SIGNATURE = "wire.bad_signature";
        /// The signature has expired.
        EXPIRED = "wire.expired";
        /// The signature is dated in the future.
        FROM_THE_FUTURE = "wire.from_the_future";
        /// The signed Worker context is invalid.
        BAD_CONTEXT = "wire.bad_context";
        /// The signed recipient is another Worker.
        WRONG_RECIPIENT = "wire.wrong_recipient";
        /// The request does not match the signed space.
        SPACE_MISMATCH = "wire.space_mismatch";
        /// The peer speaks a contract this build does not accept.
        CONTRACT = "wire.contract";
        /// The peer does not serve this operation.
        UNKNOWN_OP = "wire.unknown_op";
        /// The peer has no such tool.
        UNKNOWN_TOOL = "wire.unknown_tool";
        /// The caller was refused.
        UNAUTHORIZED = "wire.unauthorized";
        /// The request was malformed.
        BAD_REQUEST = "wire.bad_request";
        /// It ran and failed, for a reason the peer did not code.
        FAILED = "wire.failed";
    }
}

family! {
    /// Time and randomness (`kit::env`).
    env {
        /// A duration does not parse.
        DURATION = "env.duration";
        /// A time does not parse.
        TIME = "env.time";
        /// A seed does not parse.
        SEED = "env.seed";
    }
}

family! {
    /// The host's own failures, as hosts report them.
    host {
        /// Reading or writing failed.
        IO = "host.io";
        /// It took too long.
        TIMEOUT = "host.timeout";
        /// A service the host needs is not available.
        UNAVAILABLE = "host.unavailable";
        /// The host does not carry this.
        UNSUPPORTED = "host.unsupported";
        /// The host lacks a credential it needs.
        CREDENTIAL = "host.credential";
    }
}

family! {
    /// Zones and routes (`web/routes`).
    routes {
        /// Two routes on one host overlap other than by prefix.
        OVERLAP = "routes.overlap";
        /// A host both redirects and serves.
        REDIRECT_AND_SERVE = "routes.redirect_and_serve";
        /// A route takes a reserved path.
        RESERVED = "routes.reserved";
        /// A route names a zone the space does not own.
        ZONE = "routes.zone";
    }
}

family! {
    /// Console schemas (`kit::console`) and the console capability.
    console {
        /// The schema does not parse.
        PARSE = "console.parse";
        /// The area is not a known one.
        AREA = "console.area";
        /// A source names no tool of the capability.
        SOURCE = "console.source";
        /// A source names a tool that is not declared `read`.
        NOT_READ = "console.not_read";
        /// A secret slot names no secret the capability declares.
        SECRET = "console.secret";
        /// A block is missing what it needs (a table without columns).
        BLOCK = "console.block";
        /// The console's subdomain is not a valid label in one of the space's zones.
        ZONE = "console.zone";
        /// The console's path clashes with another route.
        PATH_TAKEN = "console.path_taken";
        /// A path mount shares an origin with a site that has scripts.
        SHARED_ORIGIN_SCRIPTS = "console.shared_origin_scripts";
    }
}

family! {
    /// Declarations (`kit::declare`) and names from the path.
    declare {
        /// A name is not well formed, or does not match the crate's path.
        NAME = "declare.name";
        /// Something is declared twice.
        DUPLICATE = "declare.duplicate";
        /// A dependency's requirement does not parse.
        REQUIREMENT = "declare.requirement";
        /// The versions served do not include the version.
        SERVES = "declare.serves";
        /// A write is not declared as a write tool, or a write tool has no write.
        WRITE = "declare.write";
        /// A tool is declared in a way that cannot hold (a shareable write).
        TOOL = "declare.tool";
        /// A problem code is not under the capability's name.
        CODE = "declare.code";
        /// Something required is empty (a summary).
        EMPTY = "declare.empty";
        /// The offer lists one component twice, or none.
        OFFER = "declare.offer";
        /// A dependency breaks the layer rule (design.md, "Purity, enforced").
        LAYER = "declare.layer";
        /// A placement is offered that the declaration does not allow.
        PLACEMENT = "declare.placement";
    }
}

family! {
    /// Versions, requirements and changelogs (`kit::version`).
    version {
        /// A version does not parse.
        INVALID = "version.invalid";
        /// A requirement does not parse.
        REQUIREMENT = "version.requirement";
        /// A changelog breaks the rules.
        CHANGELOG = "version.changelog";
        /// A pin names nothing declared.
        UNKNOWN = "version.unknown";
    }
}

family! {
    /// Addresses (`kit::address`).
    address {
        /// An address does not parse.
        INVALID = "address.invalid";
    }
}

family! {
    /// Changes and digests (`kit::change`).
    change {
        /// A value cannot be encoded canonically.
        ENCODING = "change.encoding";
        /// A digest does not parse, or is of a schema not known.
        DIGEST = "change.digest";
    }
}

family! {
    /// Fixtures (`kit::fixtures`).
    fixtures {
        /// A fixture does not parse.
        PARSE = "fixtures.parse";
        /// The answer differs from the fixture's.
        MISMATCH = "fixtures.mismatch";
    }
}

/// Every code `kit` owns, family by family.
pub fn all() -> Vec<Code> {
    [
        options::ALL,
        policy::ALL,
        approval::ALL,
        federation::ALL,
        snapshot::ALL,
        wire::ALL,
        env::ALL,
        host::ALL,
        routes::ALL,
        console::ALL,
        declare::ALL,
        version::ALL,
        address::ALL,
        change::ALL,
        fixtures::ALL,
    ]
    .concat()
}

/// The families `kit` owns: a capability's own codes may not start with one of these.
pub const FAMILIES: &[&str] = &[
    "options",
    "policy",
    "approval",
    "federation",
    "snapshot",
    "wire",
    "env",
    "host",
    "routes",
    "console",
    "declare",
    "version",
    "address",
    "change",
    "fixtures",
];

/// Whether `code` is in a family `kit` owns.
pub fn is_kit_code(code: &Code) -> bool {
    FAMILIES.contains(&code.family())
}
