//! The console's page, rendered by `web.console::host` from what the console reads here (no
//! inline script or style: one `console.js` and one `console.css`, served under the content
//! policy `script-src 'self'`). The first passkey is enrolled from the gate page
//! (`web.routes::gate`). Every value is escaped.
//!
//! **What a load reads.** The first load reads a bounded number of objects, whatever the
//! proposals' history (the imports kept are each read, as the Imports view read them): the session, one listing of the proposals and their index ([`super::index`]); where
//! the space selects `buckets.hydrate`, one listing of the runs and the most recent
//! `RUNS_SHOWN` of them; where it selects `buckets.import`, the imports kept; then the
//! proposals that wait (at most `MAX_PENDING`) and those being applied, each run that moves
//! with its `status.json` and its shards, and the first page of Past activity
//! (`host::PAST_PAGE` items: proposals decided, runs ended with their `status.json`), read
//! [`index::PARALLEL`] at a time. The rest is read when it is opened, from the views under
//! `host::VIEW`: an older page of Past activity, a run's whole view, the trusted spaces (each
//! peer at once, its reads at once, its token kept until near its end), and each section of
//! Settings. Stored mail is counted to one page of a listing, and when the account was read
//! is its own object (`host::at::READ_AT`), not the snapshot.

use std::cmp::Reverse;
use std::collections::HashMap;

use crate::copy::Kept;
use crate::keys;
use futures_util::future::{join, join3};
use futures_util::stream::{self, StreamExt as _};
use pigeon_cloud_tokens::proposal::Proposal;
use pigeon_cloud_tokens::proposal::Status;
use pigeon_cloud_tokens::used::TokenUse;
use pigeon_kit::Env;
use pigeon_runtime_transport::Http;
use serde::Deserialize;

use pigeon_web_console::host::imports::{self as view, RunHead, manifest};
use pigeon_web_console::host::timeline::{self, NewRun, Past, PastItem, Running};
use pigeon_web_console::host::{self, Paged, at};

use super::auth::SessionRecord;
use super::index::{self, Entry, ProposalHead, TokenHead};
use super::runs::head;
use super::writes::import_start::Queued;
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

/// Whether a proposal is being applied: approved and queued, or running.
fn is_applying(e: &Entry) -> bool {
    matches!(e.status, Some(Status::Approved | Status::Running))
}

/// What the timeline is drawn from, read once ([`Console::activity`]).
pub struct Activity {
    /// The proposals' index, newest first.
    pub entries: Vec<Entry>,
    /// The runs kept, newest first (the most recent `RUNS_SHOWN`).
    pub runs: Vec<Queued>,
    /// The imports kept, newest first.
    pub copies: Vec<Kept>,
    /// Each hour's reads under a read grant, newest first (`buckets.read`, plan.md Q).
    pub reads: Vec<super::reads::ReadHour>,
}

/// An item of Past activity, as read from [`Activity`].
#[derive(Clone, Copy)]
enum Slot<'a> {
    Proposal(&'a Entry),
    Run(&'a Queued),
    Copy(&'a Kept),
    Reads(&'a super::reads::ReadHour),
}

impl Activity {
    /// Past activity, newest first: the proposals decided (by when they were made), the runs
    /// that no longer move and the imports ended (by when they last moved).
    fn past(&self, now_ms: i64) -> Vec<(i64, Slot<'_>)> {
        let mut out: Vec<(i64, Slot<'_>)> = Vec::new();
        for e in &self.entries {
            if !e.open(now_ms) && !is_applying(e) {
                out.push((e.at_ms, Slot::Proposal(e)));
            }
        }
        for q in &self.runs {
            if !view::moving(&q.status) {
                out.push((q.updated_ms.unwrap_or(q.queued_ms), Slot::Run(q)));
            }
        }
        for k in &self.copies {
            if k.ended() {
                out.push((k.updated_ms.unwrap_or(k.queued_ms), Slot::Copy(k)));
            }
        }
        for r in &self.reads {
            out.push((r.hour.hour_ms, Slot::Reads(r)));
        }
        out.sort_by_key(|(at, _)| Reverse(*at));
        out
    }
}

/// What a page of Past activity read ([`Console::past_read`]).
struct PastRead {
    /// Each proposal's key, the proposal, and who proposed it in words.
    keys: Vec<String>,
    proposals: Vec<Proposal>,
    by: Vec<String>,
    /// Each run's `status.json`, by run.
    files: HashMap<String, Option<manifest::Status>>,
}

impl PastRead {
    /// `slots` as Past activity's items; a proposal not read is left out.
    fn items<'a>(
        &'a self,
        slots: &[(i64, Slot<'a>)],
        kept: &[RunHead<'_>],
        now_ms: i64,
    ) -> Vec<PastItem<'a>> {
        slots
            .iter()
            .filter_map(|(at_ms, s)| {
                let item = match s {
                    Slot::Proposal(e) => {
                        let i = self.keys.iter().position(|k| *k == e.key)?;
                        Past::Proposal(proposal_view(&self.proposals[i], &self.by[i], now_ms))
                    }
                    Slot::Run(q) => {
                        let st = self.files.get(&q.run).and_then(Option::as_ref);
                        let mut r = view::row(head(q), st, None);
                        view::with_eta(&mut r, kept);
                        Past::Run(Box::new(r))
                    }
                    Slot::Copy(k) => Past::Copy(k.row()),
                    Slot::Reads(r) => Past::Reads(timeline::ReadsRow {
                        grant: &r.grant,
                        key: &r.key,
                        bucket: &r.hour.bucket,
                        words: r.hour.counts.words(),
                    }),
                };
                Some(PastItem {
                    at_ms: *at_ms,
                    item,
                })
            })
            .collect()
    }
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

    pub(super) async fn proposals_at(&self, entries: &[&Entry]) -> Result<Vec<Proposal>, String> {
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

    /// What the timeline is drawn from: the proposals' index, the runs kept (where the space
    /// selects `buckets.hydrate`) and the imports kept (where it selects `buckets.import`),
    /// read together.
    pub async fn activity(&self, now_ms: i64) -> Result<Activity, String> {
        let runs = async {
            if self.selects_imports() {
                self.runs().await.map(|(r, _)| r)
            } else {
                Ok(Vec::new())
            }
        };
        let copies = async {
            if self.selects_copies() {
                self.copies_kept().await
            } else {
                Ok(Vec::new())
            }
        };
        let (entries, runs, copies) = join3(self.proposal_index(), runs, copies).await;
        // Reads under a read grant, where the Worker binds a bucket beyond its site's to read.
        let reads = if self.imported.is_empty() && self.content.is_none() {
            Vec::new()
        } else {
            super::reads::hours(self.state, now_ms).await?
        };
        Ok(Activity {
            entries: entries?,
            runs: runs?,
            copies: copies?,
            reads,
        })
    }

    /// What a page of Past activity shows of `slots`: their proposals, who proposed them, and
    /// their runs' status files.
    async fn past_read(&self, slots: &[(i64, Slot<'_>)]) -> Result<PastRead, String> {
        let entries: Vec<&Entry> = slots
            .iter()
            .filter_map(|(_, s)| match s {
                Slot::Proposal(e) => Some(*e),
                _ => None,
            })
            .collect();
        let runs: Vec<&Queued> = slots
            .iter()
            .filter_map(|(_, s)| match s {
                Slot::Run(q) => Some(*q),
                _ => None,
            })
            .collect();
        let (got, files) = join(
            index::values::<S, Proposal>(self.state, &keys_of(&entries)),
            stream::iter(&runs)
                .map(|q| async move { (q.run.clone(), self.status_of(q).await) })
                .buffered(index::PARALLEL)
                .collect::<Vec<_>>(),
        )
        .await;
        let (keys, proposals): (Vec<String>, Vec<Proposal>) = got?.into_iter().unzip();
        let by = self.by_words(&proposals).await;
        Ok(PastRead {
            keys,
            proposals,
            by,
            files: files.into_iter().collect(),
        })
    }

    /// The console's page: the timeline (what waits here, what runs now, and the first page of
    /// Past activity) and New run.
    pub(super) async fn page(&self, env: &Env) -> Result<Reply, Reply> {
        let now = env.now_ms;
        let act = self.activity(now).await.map_err(internal)?;
        self.mark("index");
        let waiting: Vec<&Entry> = act.entries.iter().filter(|e| e.open(now)).collect();
        let applying: Vec<&Entry> = act.entries.iter().filter(|e| is_applying(e)).collect();
        let slots = act.past(now);
        let first = &slots[..slots.len().min(host::PAST_PAGE)];
        let moving: Vec<&Queued> = act
            .runs
            .iter()
            .filter(|q| view::moving(&q.status))
            .collect();
        let ((w, a), (past, moved)) = join(
            join(self.proposals_at(&waiting), self.proposals_at(&applying)),
            join(
                self.past_read(first),
                stream::iter(&moving)
                    .map(|q| join(self.status_of(q), self.shards_of(q)))
                    .buffered(index::PARALLEL)
                    .collect::<Vec<_>>(),
            ),
        )
        .await;
        let (w, a, past) = (
            w.map_err(internal)?,
            a.map_err(internal)?,
            past.map_err(internal)?,
        );
        let (wb, ab) = (self.by_words(&w).await, self.by_words(&a).await);
        self.mark("proposals");
        let kept: Vec<RunHead<'_>> = act.runs.iter().map(head).collect();
        let runs = moving
            .iter()
            .zip(&moved)
            .map(|(q, (st, shards))| {
                let mut r = view::row(head(q), st.as_ref(), None);
                r.shards = shards
                    .iter()
                    .map(|(s, st)| view::row(head(s), st.as_ref(), None))
                    .collect();
                view::with_eta(&mut r, &kept);
                r
            })
            .collect();
        let source = self
            .selects_copies()
            .then(|| pigeon_runtime_transport::copies::source_view(&self.cfg.record));
        let page = host::page(&host::View {
            space: &self.cfg.space,
            name: &self.rp.id,
            now_ms: now,
            waiting: w
                .iter()
                .zip(&wb)
                .map(|(p, b)| proposal_view(p, b, now))
                .collect(),
            running: Running {
                proposals: a
                    .iter()
                    .zip(&ab)
                    .map(|(p, b)| proposal_view(p, b, now))
                    .collect(),
                runs,
                copies: act
                    .copies
                    .iter()
                    .filter(|k| !k.ended())
                    .map(Kept::row)
                    .collect(),
            },
            past: Paged {
                items: past.items(first, &kept, now),
                page: 0,
                total: slots.len(),
                size: host::PAST_PAGE,
            },
            peers: self.federates(),
            apps: super::oauth::signs_in(self.cfg).is_some(),
            new_run: NewRun {
                hydrate: self.start_defaults(),
                // The newest run's large-object read rate guides `skip_over` (0.13.3).
                rate: act
                    .runs
                    .iter()
                    .find_map(|q| q.timings.as_ref().and_then(view::large_read_rate)),
                import: source.as_ref().map(|s| match s {
                    Ok(s) => Ok(s),
                    Err(e) => Err(e.as_str()),
                }),
            },
        });
        self.mark("render");
        Ok(page)
    }

    /// A page of Past activity (`host::PAST`, `?page=N` from 1).
    async fn past_view(&self, n: usize, now: i64) -> Result<Reply, Reply> {
        let act = self.activity(now).await.map_err(internal)?;
        let slots = act.past(now);
        let pages = slots.len().div_ceil(host::PAST_PAGE).max(1);
        let n = n.min(pages - 1);
        let shown = &slots
            [(n * host::PAST_PAGE).min(slots.len())..((n + 1) * host::PAST_PAGE).min(slots.len())];
        let read = self.past_read(shown).await.map_err(internal)?;
        let kept: Vec<RunHead<'_>> = act.runs.iter().map(head).collect();
        Ok(timeline::past_view(
            &self.cfg.space,
            &Paged {
                items: read.items(shown, &kept, now),
                page: n,
                total: slots.len(),
                size: host::PAST_PAGE,
            },
            now,
        ))
    }

    /// Whether this space selects `buckets.hydrate`: its hydrations are then on the timeline,
    /// and New run offers one (plan.md I1).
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

    /// What the page reads after its first load (`host::VIEW`): a page of Past activity, the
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
            host::PAST => self.past_view(n, now).await?,
            host::PEERS => host::peers_view(&self.peers, now),
            host::SETTINGS_SPACE => {
                let (read, mail) = join(self.account_read_ms(), self.mail_count()).await;
                let site = self
                    .cfg
                    .offer
                    .entries
                    .iter()
                    .find(|o| o.declaration.name == "site")
                    .map(|o| o.declaration.version.to_string());
                let mut html = host::space_section(&host::SpaceView {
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
                    now_ms: now,
                });
                // The record's panel, as an app is sent it (docs/apps.md).
                if let Some(p) =
                    self.drawn_panel(super::contract::RECORD_PANEL, &session.person, env)
                {
                    html.push_str(&p);
                }
                host::section(html, None)
            }
            host::SETTINGS_PASSKEYS => {
                let keys = self.passkeys().await.map_err(internal)?;
                host::section(
                    host::passkeys_section_on(&keys, &session.credential, &self.other_names(), now),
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
                    host::tokens_section(
                        &Paged {
                            items: views,
                            page: n,
                            total: shown.len(),
                            size: host::TOKENS_PAGE,
                        },
                        now,
                    ),
                    Some(entries.len()),
                )
            }
            host::SETTINGS_PROPOSERS => {
                let ps = self.proposers().await.map_err(internal)?;
                host::section(
                    host::proposers_section(&self.cfg.space, &ps, "pigeon propose", now),
                    Some(ps.iter().filter(|(_, p)| !p.revoked).count()),
                )
            }
            super::secrets::SETTINGS_SECRETS => self.secrets_view(now).await?,
            super::runs::RUNS_VIEW => self.runs_view(req, now).await?,
            super::runs::RUN_VIEW => self.run_view(req, now).await?,
            host::copies::COPIES_VIEW => self.copies_view().await?,
            host::copies::COPY_VIEW => self.copy_view(req, now).await?,
            host::exports::EXPORTS_VIEW => self.exports_view().await?,
            host::exports::EXPORT_VIEW => self.export_view(req, now).await?,
            host::dehydrate::DEHYDRATES_VIEW => self.dehydrates_view().await?,
            host::dehydrate::DEHYDRATE_VIEW => self.dehydrate_view(req, now).await?,
            host::transcodes::TRANSCODES_VIEW => self.transcodes_view().await?,
            host::transcodes::TRANSCODE_VIEW => self.transcode_view(req, now).await?,
            host::apps::SETTINGS_APPS => self.apps_view(now).await?,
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
