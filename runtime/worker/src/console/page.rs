//! The console's page, rendered by `web.console::host` from what the console reads here (no
//! inline script or style: one `console.js` and one `console.css`, served under the content
//! policy `script-src 'self'`). The first passkey is enrolled from the gate page
//! (`web.routes::gate`). Every value is escaped.
//!
//! **What a load reads.** The first load reads a fixed number of objects, whatever the history:
//! the session, one listing of the proposals and their index ([`super::index`]), the
//! proposals that wait (at most `MAX_PENDING`) and the first page of Decided
//! (`host::DECIDED_PAGE`), read [`index::PARALLEL`] at a time. The rest is read when it is
//! opened, from the views under `host::VIEW`: an older page of Decided, the trusted spaces
//! (each peer at once, its reads at once, its token kept until near its end), and each section
//! of Settings. Stored mail is counted to one page of a listing, and when the account was read
//! is its own object (`host::at::READ_AT`), not the snapshot.

use crate::keys;
use futures_util::future::join;
use pigeon_cloud_tokens::proposal::Proposal;
use pigeon_cloud_tokens::used::TokenUse;
use pigeon_kit::Env;
use pigeon_runtime_transport::Http;
use serde::Deserialize;

use pigeon_web_console::host::{self, Paged, at};

use super::auth::SessionRecord;
use super::index::{self, Entry, ProposalHead, TokenHead};
use super::{Console, Reply, Req, internal};
use crate::store::{Store, get_json, put_json};

/// Where `email.receive` keeps a record per message.
pub const MAIL_RECORDS: &str = "index/records/";

/// How far stored mail is counted: one page of a listing. Past it, the page says `1000+`.
pub const MAIL_COUNTED: usize = 1000;

pub use pigeon_web_console::host::{SCRIPT, STYLE, css, esc, js};

/// When the account was last read, as kept apart from the snapshot.
#[derive(Debug, Deserialize, serde::Serialize)]
pub struct ReadAt {
    pub read_at_ms: i64,
}

/// A proposal as the page shows it, `by` who proposed it in words ([`Console::by_words`]).
fn proposal_view<'a>(p: &'a Proposal, by: &'a str, now_ms: i64) -> host::ProposalView<'a> {
    let held = held_view(p, now_ms);
    host::ProposalView {
        id: &p.id,
        status: if held.is_some() {
            "held"
        } else {
            p.word(now_ms)
        },
        created_ms: p.created_ms,
        by,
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
        open: p.open(now_ms),
        held,
    }
}

/// An approval a delegate made for the owner, while it is held (plan.md B7): who, under which
/// grant, why, and when it runs.
pub fn held_view(p: &Proposal, now_ms: i64) -> Option<host::grants::HeldView<'_>> {
    let a = p.write.as_ref().filter(|a| a.is_held(now_ms))?;
    let d = a.delegated().last()?;
    let pigeon_approvals::Via::Grant(grant) = &d.via else {
        return None;
    };
    let until_ms = a.held_until_ms?;
    Some(host::grants::HeldView {
        by: &d.by,
        grant,
        reason: &d.reason,
        until_ms,
        runs_in_min: (until_ms - now_ms + 59_999) / 60_000,
    })
}

fn keys_of(entries: &[&Entry]) -> Vec<String> {
    entries.iter().map(|e| e.key.clone()).collect()
}

/// Page `page` of `entries` (newest first), `size` to a page.
fn page_of<'e>(entries: &[&'e Entry], page: usize, size: usize) -> Vec<&'e Entry> {
    entries
        .iter()
        .skip(page * size)
        .take(size)
        .copied()
        .collect()
}

impl<S: Store, H: Http> Console<'_, S, H> {
    /// How many messages the mail bucket holds, counted to [`MAIL_COUNTED`], and whether
    /// there are more.
    pub async fn mail_count(&self) -> Result<(usize, bool), String> {
        self.mail.count(MAIL_RECORDS, MAIL_COUNTED).await
    }

    /// When the executor last read the account: its own object, or (on a console from before
    /// it) the snapshot's, kept apart from then on.
    pub async fn account_read_ms(&self) -> Result<Option<i64>, String> {
        if let Some((r, _)) = get_json::<S, ReadAt>(self.state, at::READ_AT).await? {
            return Ok(Some(r.read_at_ms));
        }
        let Some((r, _)) = get_json::<S, ReadAt>(self.state, keys::SNAPSHOT).await? else {
            return Ok(None);
        };
        put_json(self.state, at::READ_AT, &r).await?;
        Ok(Some(r.read_at_ms))
    }

    /// Keeps when the account was read, apart from what was read; a failure is logged.
    pub async fn keep_read_at(&self, at_ms: i64) {
        if let Err(e) = put_json(self.state, at::READ_AT, &ReadAt { read_at_ms: at_ms }).await {
            crate::log(&format!("when the account was read was not kept: {e}"));
        }
    }

    /// The proposals' index, fresh, newest first.
    pub async fn proposal_index(&self) -> Result<Vec<Entry>, String> {
        let (entries, mended) =
            index::fresh::<S, ProposalHead>(self.state, at::PROPOSALS, at::PROPOSALS_INDEX).await?;
        self.note("mended", mended.read);
        Ok(entries)
    }

    async fn proposals_at(&self, entries: &[&Entry]) -> Result<Vec<Proposal>, String> {
        Ok(index::values::<S, Proposal>(self.state, &keys_of(entries))
            .await?
            .into_iter()
            .map(|(_, p)| p)
            .collect())
    }

    /// Who proposed each of `ps`, in words: a proposer key by its label and id (plan.md I3).
    pub async fn by_words(&self, ps: &[Proposal]) -> Vec<String> {
        let labels = self.proposer_labels(ps.iter().map(|p| p.by.as_str())).await;
        ps.iter()
            .map(|p| host::proposer_words(&p.by, labels.get(&p.by).map(String::as_str)))
            .collect()
    }

    /// The console's page: what waits here and the first page of Decided.
    pub(super) async fn page(&self, env: &Env) -> Result<Reply, Reply> {
        let now = env.now_ms;
        let entries = self.proposal_index().await.map_err(internal)?;
        self.mark("index");
        let waiting: Vec<&Entry> = entries.iter().filter(|e| e.open(now)).collect();
        let decided: Vec<&Entry> = entries.iter().filter(|e| !e.open(now)).collect();
        let first = page_of(&decided, 0, host::DECIDED_PAGE);
        let (w, d) = join(self.proposals_at(&waiting), self.proposals_at(&first)).await;
        let (w, d) = (w.map_err(internal)?, d.map_err(internal)?);
        let (wb, db) = (self.by_words(&w).await, self.by_words(&d).await);
        self.mark("proposals");
        let page = host::page(&host::View {
            space: &self.cfg.space,
            name: &self.rp.id,
            waiting: w
                .iter()
                .zip(&wb)
                .map(|(p, b)| proposal_view(p, b, now))
                .collect(),
            decided: Paged {
                items: d
                    .iter()
                    .zip(&db)
                    .map(|(p, b)| proposal_view(p, b, now))
                    .collect(),
                page: 0,
                total: decided.len(),
                size: host::DECIDED_PAGE,
            },
            peers: self.federates(),
            imports: self.selects_imports(),
            copies: self.selects_copies(),
        });
        self.mark("render");
        Ok(page)
    }

    /// Whether this space selects `buckets.hydrate`: its Hydrations view then has a tab of its own
    /// (plan.md I1).
    pub fn selects_imports(&self) -> bool {
        self.cfg
            .record
            .selection(pigeon_spaces_host::HYDRATE)
            .is_some()
    }

    /// Whether the owner's page reads trusted spaces of other platforms.
    pub fn federates(&self) -> bool {
        self.cfg.settings.federation
            && !pigeon_web_console::host::federation::peers(&self.cfg.record).is_empty()
    }

    /// What the page reads after its first load (`host::VIEW`): a page of Decided, the
    /// trusted spaces (read before this, by the Worker: [`Console::peer_reads`]), or a
    /// section of Settings.
    pub(super) async fn view(
        &self,
        session: &SessionRecord,
        req: &Req<'_>,
        env: &Env,
    ) -> Result<Reply, Reply> {
        let now = env.now_ms;
        let n = host::page_number(req.path);
        let r = match req.bare() {
            host::DECIDED => {
                let entries = self.proposal_index().await.map_err(internal)?;
                let decided: Vec<&Entry> = entries.iter().filter(|e| !e.open(now)).collect();
                let ps = self
                    .proposals_at(&page_of(&decided, n, host::DECIDED_PAGE))
                    .await
                    .map_err(internal)?;
                let by = self.by_words(&ps).await;
                host::decided_view(
                    &self.cfg.space,
                    &Paged {
                        items: ps
                            .iter()
                            .zip(&by)
                            .map(|(p, b)| proposal_view(p, b, now))
                            .collect(),
                        page: n,
                        total: decided.len(),
                        size: host::DECIDED_PAGE,
                    },
                )
            }
            host::PEERS => host::peers_view(&self.peers, self.selects_imports()),
            host::SETTINGS_SPACE => {
                let (read, mail) = join(self.account_read_ms(), self.mail_count()).await;
                let site = self
                    .cfg
                    .offer
                    .entries
                    .iter()
                    .find(|o| o.declaration.name == "site")
                    .map(|o| o.declaration.version.to_string());
                host::section(
                    host::space_section(&host::SpaceView {
                        space: &self.cfg.space,
                        mint_key: self.mint_key.is_some(),
                        account_read_ms: read.map_err(internal)?,
                        mail: mail.map_err(internal)?,
                        runtime: env!("CARGO_PKG_VERSION"),
                        console: if self.cfg.headless() {
                            "headless"
                        } else {
                            "on"
                        },
                        site: site.as_deref(),
                    }),
                    None,
                )
            }
            host::SETTINGS_PASSKEYS => {
                let keys = self.passkeys().await.map_err(internal)?;
                host::section(
                    host::passkeys_section_on(&keys, &session.credential, &self.other_names()),
                    Some(keys.len()),
                )
            }
            host::SETTINGS_TOKENS => {
                let (entries, _) =
                    index::fresh::<S, TokenHead>(self.state, at::TOKENS, at::TOKENS_INDEX)
                        .await
                        .map_err(internal)?;
                let shown: Vec<&Entry> = entries.iter().take(host::TOKENS_SHOWN).collect();
                let n = n.min(shown.len().saturating_sub(1) / host::TOKENS_PAGE);
                let tokens: Vec<TokenUse> = index::values::<S, TokenUse>(
                    self.state,
                    &keys_of(&page_of(&shown, n, host::TOKENS_PAGE)),
                )
                .await
                .map_err(internal)?
                .into_iter()
                .map(|(_, t)| t)
                .collect();
                let views = tokens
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
                host::section(
                    host::tokens_section(&Paged {
                        items: views,
                        page: n,
                        total: shown.len(),
                        size: host::TOKENS_PAGE,
                    }),
                    Some(entries.len()),
                )
            }
            host::SETTINGS_PROPOSERS => {
                let ps = self.proposers().await.map_err(internal)?;
                host::section(
                    host::proposers_section(&ps, "pigeon propose"),
                    Some(ps.iter().filter(|(_, p)| !p.revoked).count()),
                )
            }
            super::secrets::SETTINGS_SECRETS => self.secrets_view(now).await?,
            super::runs::RUNS_VIEW => self.runs_view(req).await?,
            super::runs::RUN_VIEW => self.run_view(req).await?,
            host::copies::COPIES_VIEW => self.copies_view().await?,
            host::copies::COPY_VIEW => self.copy_view(req).await?,
            super::grants::SETTINGS_GRANTS => self.grants_view(now).await?,
            _ => Reply::error(404, "no such view"),
        };
        self.mark("view");
        Ok(r)
    }
}

/// What a request's answer reports in `server-timing`: each phase's time, and how many
/// bucket operations it took.
pub fn server_timing(
    phases: &[(&'static str, f64)],
    ops: usize,
    notes: &[(&str, usize)],
) -> String {
    let mut parts: Vec<String> = phases
        .iter()
        .map(|(n, ms)| format!("{n};dur={ms:.0}"))
        .collect();
    parts.push(format!("r2;desc=\"{ops} ops\""));
    for (n, v) in notes {
        parts.push(format!("{n};desc=\"{v}\""));
    }
    parts.join(", ")
}
