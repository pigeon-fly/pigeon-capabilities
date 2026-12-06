//! The console's page, rendered by `web.console::host` from what the console reads here (no inline script or style: one `console.js` and one
//! `console.css`, served under the content policy `script-src 'self'`). The first passkey is
//! enrolled from the gate page (`web.routes::gate`). Every value is escaped.

use crate::keys;
use pigeon_kit::Env;
use pigeon_runtime_transport::Http;
use pigeon_runtime_transport::console::Snapshot;

use pigeon_web_console::host;

use super::{Console, Reply, internal};
use crate::store::{Store, get_json};

/// Where `email.receive` keeps a record per message.
pub const MAIL_RECORDS: &str = "index/records/";

pub use pigeon_web_console::host::{SCRIPT, STYLE, css, esc, js};

impl<S: Store, H: Http> Console<'_, S, H> {
    /// How many messages the mail bucket holds (counted to 10 000).
    pub async fn mail_count(&self) -> Result<usize, String> {
        Ok(self.mail.list(MAIL_RECORDS).await?.len())
    }

    /// The console's page.
    pub(super) async fn page(&self, env: &Env) -> Result<Reply, Reply> {
        let now = env.now_ms;
        let proposals = self.proposals().await.map_err(internal)?;
        let passkeys = self.passkeys().await.map_err(internal)?;
        let tokens = self.tokens().await.map_err(internal)?;
        let proposers = self.proposers().await.map_err(internal)?;
        let mail = self.mail_count().await.map_err(internal)?;
        let snapshot = get_json::<S, Snapshot>(self.state, keys::SNAPSHOT)
            .await
            .map_err(internal)?
            .map(|(s, _)| s.read_at_ms);

        let proposals = proposals
            .iter()
            .map(|p| host::ProposalView {
                id: &p.id,
                status: p.word(now),
                created_ms: p.created_ms,
                by: &p.by,
                expires_ms: p.expires_ms,
                digest: &p.digest,
                lines: &p.lines,
                kinds: &p.kinds,
                approval: p
                    .approval
                    .as_ref()
                    .map(|a| (a.at_ms, a.credential.as_str())),
                outcome: p
                    .outcome
                    .as_ref()
                    .map(|o| (o.at_ms, format!("{:?}", o.status), o.reason.as_deref())),
                open: p.open(now),
            })
            .collect();
        let tokens = tokens
            .iter()
            .map(|t| host::TokenView {
                id: &t.id,
                purpose: &t.purpose,
                proposal: t.proposal.as_deref(),
                minted_ms: t.minted_ms,
                expires_on: t.expires_on.as_deref(),
                revoked: t.revoked,
            })
            .collect();
        Ok(host::page(&host::View {
            space: &self.cfg.space,
            name: &self.cfg.rp.id,
            mint_key: self.mint_key.is_some(),
            account_read_ms: snapshot,
            mail,
            proposals,
            passkeys: &passkeys,
            tokens,
            proposers: &proposers,
            propose_command: "pigeon propose",
            peers: &self.peers,
        }))
    }
}
