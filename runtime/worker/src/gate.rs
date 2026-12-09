//! The gate, as this Worker answers it (`web.routes::gate`): the face of the lent name.
//!
//! Without a session every path but the sign-in page's is refused ([`gate::page_for`]: the
//! page at `gate::PATH` and its script and style sheet, or else `gate::refused_page`), sent
//! with exactly the crate's headers. The gate's endpoints answer what a passkey
//! check answers ([`Passkeys`], the console's): a challenge is a fresh one with no credentials
//! to offer ([`gate::challenge`]); a verification, or an enrolment with a wrong, expired or
//! used code, fails as [`gate::refused`], exactly as the lender's decoy answers for a name
//! never given. [`NoPasskeys`] is the decoy itself.

use pigeon_kit::Env;
use pigeon_web_routes::gate;
use serde_json::Value;

/// A visitor signed in with a passkey.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Session {
    /// Who, as the space's passkeys name them.
    pub person: String,
}

/// A verification's outcome.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Signed in: the `Set-Cookie` value for [`gate::SESSION_COOKIE`].
    SignedIn { set_cookie: String },
    /// Every failure, one answer: [`gate::refused`].
    Refused,
}

/// What the gate asks of the space's passkeys.
#[allow(async_fn_in_trait)]
pub trait Passkeys {
    /// The session the request's `Cookie` header carries, if it is one this space issued and
    /// it is still good.
    async fn session(&self, cookie_header: Option<&str>) -> Option<Session>;
    /// A challenge for `host`: its WebAuthn request options (kept by the implementation until
    /// it is answered or times out).
    async fn challenge(&self, env: &Env, host: &str) -> Value;
    /// The verify endpoint's body (the assertion) for `host`.
    async fn verify(&self, env: &Env, host: &str, body: &[u8]) -> Verdict;
    /// [`gate::ENROL_OPTIONS`]'s body (`{"code"}`): creation options for the first passkey
    /// when the code is live and unused; `None` otherwise (answered [`gate::refused`]).
    async fn enrol_options(&self, env: &Env, body: &[u8]) -> Option<Value>;
    /// [`gate::ENROL`]'s body (`{"code", "registration"}`): the passkey kept, the code spent
    /// and a session begun; any failure [`Verdict::Refused`].
    async fn enrol(&self, env: &Env, body: &[u8]) -> Verdict;
}

/// No credentials: no session, a challenge that nothing can answer, every verify refused. The
/// same answers as the lender's decoy for a name it never gave.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoPasskeys;

impl Passkeys for NoPasskeys {
    async fn session(&self, _cookie_header: Option<&str>) -> Option<Session> {
        None
    }

    async fn challenge(&self, env: &Env, host: &str) -> Value {
        gate::challenge(env, host).0
    }

    async fn verify(&self, _env: &Env, _host: &str, _body: &[u8]) -> Verdict {
        Verdict::Refused
    }

    async fn enrol_options(&self, _env: &Env, _body: &[u8]) -> Option<Value> {
        None
    }

    async fn enrol(&self, _env: &Env, _body: &[u8]) -> Verdict {
        Verdict::Refused
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_passkeys_answers_as_the_decoy() {
        let env = Env::test();
        let p = NoPasskeys;
        assert_eq!(
            pollster::block_on(p.session(Some("__Host-pigeon-gate=forged"))),
            None
        );
        let o = pollster::block_on(p.challenge(&env, "borrower.example.test"));
        assert_eq!(o, gate::challenge(&env, "borrower.example.test").0);
        assert_eq!(o["allowCredentials"], serde_json::json!([]));
        assert_eq!(
            pollster::block_on(p.verify(&env, "borrower.example.test", b"{}")),
            Verdict::Refused
        );
        assert_eq!(pollster::block_on(p.enrol_options(&env, b"{}")), None);
        assert_eq!(pollster::block_on(p.enrol(&env, b"{}")), Verdict::Refused);
    }
}
