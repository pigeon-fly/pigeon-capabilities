//! The Worker every space runs. It reads the space's record and settings as data (the
//! plain-text binding `PIGEON_SPACE`, [`space`]) and is the same bundle for every space: a
//! release of the runtime.
//!
//! What it answers comes from the settings:
//!
//! - A lender (its own zones): `fetch` serves the site by the route table ([`serve::decide`]),
//!   previews it at its workers.dev address, answers `/_pigeon/version`, and forwards lent
//!   names to their borrowers, signed, by the lease table; `email` stores and forwards the
//!   mail of its zones, and hands over a lent name's mail, signed.
//! - A borrower (a lent name, `[lender]`): every request must be signed by the lender
//!   ([`lend`]); the face is the gate, signed in by the space's passkeys; behind it the console
//!   (proposals, approvals with a passkey, passkeys, minted tokens) and the site; `POST
//!   /_pigeon/mail` stores a message the lender hands over; `scheduled` runs the executor's
//!   cron ([`console::run`]).
//!
//! - A borrower with a zone of its own (plan.md E): its own zone's hosts and mail as a
//!   lender's, served directly; its lent name and its workers.dev address as a borrower's.
//!
//! - A space that owns a zone and lends (a lender, or a borrower with `[leases]`; plan.md L4):
//!   a name under its zone that no route serves is its own lease (served in process, the
//!   console and the gate as on a borrowed name), another space's lease (forwarded and its
//!   mail handed over, signed), or a name never given; under `[registry]` each lease is served
//!   only while the registry's delegation covers it ([`delegations`]).
//!
//! A space with `federation = true` also keeps the assertion ids it has seen ([`federation`]).
//!
//! A space that selects `buckets.hydrate` runs approved imports in its `Importer` object
//! ([`import`]): stepped in slices by its alarm, snapshots and the content index in its SQLite,
//! the bytes copied into the space's data bucket (`DATA`; `CONTENT` when the settings still
//! name a content bucket: plan.md B10).
//!
//! [`lend`], [`gate`], [`serve`], [`mail`], [`store`], [`console`] and [`import`] are written
//! against small traits so they run natively in tests; `runtime` (wasm32 only) binds them to
//! workers-rs.

pub mod apps;
pub mod console;
pub mod copy;
pub mod dehydrate;
pub mod delegations;
pub mod export;
pub mod federation;
pub mod gate;
pub mod import;
pub mod keys;
pub mod lend;
pub mod mail;
pub mod serve;
pub mod space;
pub mod store;
pub mod transcode;

#[cfg(target_arch = "wasm32")]
mod runtime;
#[cfg(target_arch = "wasm32")]
mod transcoder;

/// Now, in Unix milliseconds.
pub fn now() -> i64 {
    #[cfg(target_arch = "wasm32")]
    {
        worker::Date::now().as_millis() as i64
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or_default()
    }
}

/// A line in the Worker's log. Never a secret.
pub fn log(line: &str) {
    #[cfg(target_arch = "wasm32")]
    worker::console_log!("{line}");
    #[cfg(all(test, not(target_arch = "wasm32")))]
    LOGGED.with(|l| l.borrow_mut().push(line.to_owned()));
    #[cfg(not(any(test, target_arch = "wasm32")))]
    let _ = line;
}

#[cfg(all(test, not(target_arch = "wasm32")))]
thread_local! {
    /// The lines logged on this thread, for tests to look in.
    pub static LOGGED: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
}
