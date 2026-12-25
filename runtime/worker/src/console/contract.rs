//! The contract (docs/apps.md): the console's reads and its cards, as data, for a person's app
//! and for the owner's own page. `web.console::contract` has the shapes; here each call is
//! answered from the space.
//!
//! - **Panels** come from the `console.toml` of the capabilities linked here ([`linked`]). A
//!   panel's reads are pure tools, run in-process over what this console holds ([`context`]):
//!   nothing is fetched. One is listed only when every block of it is answered; it is read by
//!   its id, so a client names no tool and no argument.
//! - **Cards** are approved exactly as on the page ([`Console::ask_approval`],
//!   [`Console::take_approval`]), with a challenge made for that proposal, its digest and this
//!   client, taken once.
//! - Nobody gets `401` where the space's app signs in, and the console's one refusal elsewhere.

use pigeon_identity_passkeys::Assertion;
use pigeon_kit::console::{AREAS, Panel};
use pigeon_kit::{Declaration, Env, Problem, Problems, Pure};
use pigeon_runtime_transport::Http;
use pigeon_spaces_host::Space;
use pigeon_spaces_plan::host::Carries;
use pigeon_web_console::contract::{
    Answer, ApprovalBegin, Area, Card, Cards, Decided, Manifest, PanelRead, PanelRef, SpaceEntry,
    SpaceRef, VERSION, draw, drawn_problems, panel_id,
};
use pigeon_web_console::host::apps;
use pigeon_web_console::{codes, reads};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use super::oauth::signs_in;
use super::proposals::{Caller, Proposal, Status};
use super::{Config, Console, Reply, Req, Who};
use crate::store::Store;

/// The largest body a call takes: an assertion is a few KiB.
const MAX_BODY: usize = 16 * 1024;

/// The panel Settings draws through the contract too.
pub const RECORD_PANEL: &str = "spaces/the-record";

/// A capability linked here whose panels this console can answer.
struct Linked {
    declaration: fn() -> Declaration,
    schema: &'static str,
    call: fn(&Env, &str, &Value) -> Result<Value, Problems>,
    /// Shown only where the record selects it: the rest are the console's own.
    selected: bool,
}

/// The capabilities whose reads are pure over what this console holds. `web.console`'s own
/// panel is not one: it tells of a mount the record gives, and this console's is the host's.
fn linked() -> [Linked; 4] {
    [
        Linked {
            declaration: pigeon_spaces::Spaces::declaration,
            schema: include_str!("../../../../capabilities/spaces/core/console.toml"),
            call: pigeon_spaces::Spaces::call,
            selected: false,
        },
        Linked {
            declaration: pigeon_spaces_catalogue::Catalogue::declaration,
            schema: include_str!("../../../../capabilities/spaces/catalogue/console.toml"),
            call: pigeon_spaces_catalogue::Catalogue::call,
            selected: false,
        },
        Linked {
            declaration: pigeon_web_routes::Routes::declaration,
            schema: include_str!("../../../../capabilities/web/routes/console.toml"),
            call: pigeon_web_routes::Routes::call,
            selected: false,
        },
        Linked {
            declaration: pigeon_email_receive::Tools::declaration,
            schema: include_str!("../../../../capabilities/email/receive/console.toml"),
            call: pigeon_email_receive::Tools::call,
            selected: true,
        },
    ]
}

/// The route table `space` serves, as its routes are compiled from.
pub fn table(space: &Space) -> Option<pigeon_web_routes::Table> {
    let zones = match space.carries() {
        Carries::Borrower | Carries::BorrowerWithZone => space.borrowed().zones,
        Carries::Lender => vec![],
    };
    pigeon_spaces_plan::table(&space.record, &zones, None).ok()
}

/// What this console fills a read's `"$name"` arguments with, for capability `name`
/// (`web.console::reads::CONTEXT`). What it does not hold is left out, and a panel that asks
/// for it is not shown.
fn context(cfg: &Config, person: &str, name: &str) -> Map<String, Value> {
    let mut out = Map::new();
    let mut put = |k: &str, v: Option<Value>| {
        if let Some(v) = v {
            out.insert(k.to_owned(), v);
        }
    };
    put("space", Some(json!(cfg.space)));
    put("person", Some(json!(person)));
    put("record", serde_json::to_value(&cfg.record).ok());
    // The other spaces' records are theirs: none is here.
    put("records", Some(json!([])));
    put(
        "table",
        cfg.table
            .as_ref()
            .and_then(|t| serde_json::to_value(t).ok()),
    );
    put("offer", serde_json::to_value(&cfg.offer).ok());
    put(
        "options",
        cfg.record
            .selection(name)
            .map(|s| Value::Object(s.options.clone())),
    );
    put("primary_zone", Some(json!(cfg.record.primary_zone())));
    // Not read here: a panel says it does not know, never that an address is verified.
    put("destinations", Some(Value::Null));
    out
}

/// A panel this console may answer, and how.
struct Shown {
    id: String,
    capability: String,
    panel: Panel,
    context: Map<String, Value>,
    call: fn(&Env, &str, &Value) -> Result<Value, Problems>,
}

impl Shown {
    /// Block `i`'s answer: its source's tool, over the context.
    fn answer(&self, i: usize, env: &Env) -> Result<Value, Problems> {
        let source = self.panel.blocks[i].source();
        let input = reads::bind_args(source, &self.context)?;
        let tool = own_tool(&self.capability, &source.tool).unwrap_or_default();
        (self.call)(env, tool, &input)
    }

    /// Whether every block has an answer.
    fn answered(&self, env: &Env) -> bool {
        (0..self.panel.blocks.len()).all(|i| self.answer(i, env).is_ok())
    }

    /// Whether the host fills every argument: a panel that is not one of these is not there.
    fn bound(&self) -> bool {
        self.panel
            .blocks
            .iter()
            .all(|b| reads::bind_args(b.source(), &self.context).is_ok())
    }

    fn read(&self, space: &str, env: &Env) -> PanelRead {
        let blocks = self
            .panel
            .blocks
            .iter()
            .enumerate()
            .map(|(i, b)| match self.answer(i, env) {
                Ok(v) => draw(b, &v, env.now_ms),
                Err(p) => drawn_problems(&p),
            })
            .collect();
        PanelRead {
            space: space.to_owned(),
            panel: self.id.clone(),
            at_ms: env.now_ms,
            blocks,
        }
    }
}

/// The name in `capability` of the tool `full` (`spaces.validate`), if it is one of its own.
fn own_tool<'a>(capability: &str, full: &'a str) -> Option<&'a str> {
    full.strip_prefix(capability)?
        .strip_prefix('.')
        .filter(|t| !t.contains('.'))
}

/// Every panel of the capabilities linked here that `person` may see in this space, in order.
fn panels(cfg: &Config, person: &str) -> Vec<Shown> {
    let mut out = Vec::new();
    for l in linked() {
        let d = (l.declaration)();
        if l.selected && cfg.record.selection(&d.name).is_none() {
            continue;
        }
        // Checked by a test: a shipped schema reads.
        let Ok(schema) = pigeon_kit::console::parse(&d.name, l.schema) else {
            continue;
        };
        let context = context(cfg, person, &d.name);
        for panel in schema.panels {
            // Only this capability's own reads are linked here.
            let own = panel
                .blocks
                .iter()
                .all(|b| own_tool(&d.name, &b.source().tool).is_some());
            if own {
                out.push(Shown {
                    id: panel_id(&d.name, &panel.title),
                    capability: d.name.clone(),
                    panel,
                    context: context.clone(),
                    call: l.call,
                });
            }
        }
    }
    out
}

fn ok<T: Serialize>(value: T) -> Result<Reply, Reply> {
    serde_json::to_value(Answer::Ok(value))
        .map(|v| Reply::json(200, v))
        .map_err(|e| failed(&e.to_string()))
}

/// Problems as an answer of the contract.
pub(super) fn refused(status: u16, code: pigeon_kit::Code, message: impl Into<String>) -> Reply {
    let p = Problems::one(Problem::error(code, message.into()));
    let body = serde_json::to_value(Answer::<()>::problems(&p)).unwrap_or_else(|_| json!({}));
    Reply::json(status, body)
}

/// The console's own failure: said in the log, never to a client.
fn failed(why: &str) -> Reply {
    crate::log(&format!("contract: {why}"));
    refused(
        500,
        codes::REQUEST,
        "the console could not answer: try again",
    )
}

/// A reply of the page's as problems: its words, unless it is a failure of the console's own.
fn as_problems(r: Reply) -> Reply {
    let status = r.status();
    let why = match &r {
        Reply::Json { body, .. } => body["error"].as_str().unwrap_or("not done").to_owned(),
        _ => "not done".to_owned(),
    };
    if status >= 500 {
        return failed(&why);
    }
    refused(status, codes::APPROVAL, why)
}

/// A call's body.
fn body<T: for<'de> Deserialize<'de>>(req: &Req<'_>) -> Result<T, Reply> {
    serde_json::from_slice(req.body)
        .map_err(|_| refused(400, codes::REQUEST, "the body does not read"))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadBody {
    space: String,
    panel: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CardBody {
    id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FinishBody {
    id: String,
    assertion: Assertion,
}

/// A proposal's title: what it asks for, in a few words.
fn title(space: &str, p: &Proposal) -> String {
    if let Some(g) = &p.git_token {
        return format!("A git write token for {}", g.repo);
    }
    match (p.write_tool(), p.lines.len()) {
        (Some(tool), _) => tool,
        (None, 1) => format!("1 change to {space}"),
        (None, n) => format!("{n} changes to {space}"),
    }
}

impl<S: Store, H: Http> Console<'_, S, H> {
    /// The contract's answer to a call under [`apps::API`]; none for any other path, on a
    /// headless console, or for nobody where no app signs in: then the request is refused as
    /// today.
    pub(super) async fn contract_route(
        &self,
        who: &Who,
        req: &Req<'_>,
        env: &Env,
    ) -> Option<Reply> {
        let call = req.bare().strip_prefix(apps::API)?;
        if self.cfg.headless() {
            return None;
        }
        let (person, client) = match who {
            Who::Owner(s) => (s.person.as_str(), None),
            Who::App { person, client } => (person.as_str(), Some(client.as_str())),
            Who::Nobody | Who::Proposer { .. } => {
                signs_in(self.cfg)?;
                return Some(refused(401, codes::SIGN_IN, "sign in to this console"));
            }
        };
        // A cookie goes with any site's form: the page's own origin alone may post with it.
        if client.is_none() && req.method == "POST" && !self.same_origin(req) {
            return Some(refused(
                403,
                codes::REQUEST,
                "not from the console's origin",
            ));
        }
        Some(
            self.contract_call(call, person, client, req, env)
                .await
                .unwrap_or_else(|r| r),
        )
    }

    async fn contract_call(
        &self,
        call: &str,
        person: &str,
        client: Option<&str>,
        req: &Req<'_>,
        env: &Env,
    ) -> Result<Reply, Reply> {
        if req.body.len() > MAX_BODY {
            return Err(refused(413, codes::REQUEST, "the body is too large"));
        }
        let get = matches!(req.method, "GET" | "HEAD");
        let post = req.method == "POST";
        let caller = client.map_or(Caller::Page, Caller::App);
        match (call, client) {
            ("manifest", _) if get => self.manifest(person, env).await,
            ("read", _) if post => {
                let b: ReadBody = body(req)?;
                let none = || {
                    refused(
                        404,
                        codes::READ,
                        "this console does not show that panel in that space",
                    )
                };
                if b.space != self.cfg.space {
                    return Err(none());
                }
                let shown = panels(self.cfg, person)
                    .into_iter()
                    .find(|p| p.id == b.panel && p.bound())
                    .ok_or_else(none)?;
                ok(shown.read(&self.cfg.space, env))
            }
            ("approvals", _) if get => self.cards(env).await,
            ("approvals/begin", _) if post => {
                let b: CardBody = body(req)?;
                let asked = self
                    .ask_approval(person, caller, &b.id, env)
                    .await
                    .map_err(as_problems)?;
                ok(ApprovalBegin {
                    challenge: asked.challenge.challenge,
                    rp_id: self.rp.id.clone(),
                    allow: asked.passkeys,
                    digest: asked.digest,
                })
            }
            ("approvals/finish", _) if post => {
                let b: FinishBody = body(req)?;
                self.take_approval(person, caller, &b.id, &b.assertion, env)
                    .await
                    .map_err(as_problems)?;
                ok(Decided {
                    status: "approved".into(),
                })
            }
            ("approvals/reject", _) if post => {
                let b: CardBody = body(req)?;
                self.reject_as(person, caller, &b.id, env)
                    .await
                    .map_err(as_problems)?;
                ok(Decided {
                    status: Status::Rejected.word().into(),
                })
            }
            // A device is an app's: the page has none.
            ("devices", Some(client)) if post => {
                self.device_register(person, client, req, env).await
            }
            ("devices/remove", Some(client)) if post => self.device_remove(client).await,
            _ => Err(refused(404, codes::REQUEST, "no such call")),
        }
    }

    async fn manifest(&self, person: &str, env: &Env) -> Result<Reply, Reply> {
        let shown: Vec<Shown> = panels(self.cfg, person)
            .into_iter()
            .filter(|p| p.answered(env))
            .collect();
        let areas = AREAS
            .iter()
            .filter_map(|a| {
                let panels: Vec<PanelRef> = shown
                    .iter()
                    .filter(|p| p.panel.area == a.id)
                    .map(|p| PanelRef {
                        id: p.id.clone(),
                        title: p.panel.title.clone(),
                        description: p.panel.description.clone(),
                        propose: p.panel.propose.clone(),
                    })
                    .collect();
                (!panels.is_empty()).then(|| Area {
                    id: a.id.to_owned(),
                    title: a.title.to_owned(),
                    panels,
                })
            })
            .collect();
        let waiting = self
            .proposal_index()
            .await
            .map_err(|e| failed(&e))?
            .iter()
            .filter(|e| e.open(env.now_ms))
            .count();
        let (id, title) = (self.cfg.space.clone(), self.cfg.record.title.clone());
        ok(Manifest {
            contract: VERSION,
            space: SpaceRef {
                id: id.clone(),
                title: title.clone(),
            },
            spaces: vec![SpaceEntry {
                id,
                title,
                via: "this console".into(),
            }],
            areas,
            waiting: u32::try_from(waiting).unwrap_or(u32::MAX),
        })
    }

    /// The proposals that wait, newest first.
    async fn cards(&self, env: &Env) -> Result<Reply, Reply> {
        let index = self.proposal_index().await.map_err(|e| failed(&e))?;
        let open: Vec<_> = index.iter().filter(|e| e.open(env.now_ms)).collect();
        let ps: Vec<Proposal> = self
            .proposals_at(&open)
            .await
            .map_err(|e| failed(&e))?
            .into_iter()
            .filter(|p| p.open(env.now_ms))
            .collect();
        let by = self.by_words(&ps).await;
        ok(Cards {
            cards: ps
                .into_iter()
                .zip(by)
                .map(|(p, asked_by)| Card {
                    title: title(&self.cfg.space, &p),
                    status: p.word(env.now_ms).to_owned(),
                    space: self.cfg.space.clone(),
                    asked_by,
                    asked_ms: p.created_ms,
                    expires_ms: p.expires_ms,
                    id: p.id,
                    lines: p.lines,
                    digest: p.digest,
                })
                .collect(),
        })
    }

    /// Panel `id` as the page draws it, from what an app is sent; none unless it is answered.
    pub(super) fn drawn_panel(&self, id: &str, person: &str, env: &Env) -> Option<String> {
        let shown = panels(self.cfg, person)
            .into_iter()
            .find(|p| p.id == id && p.answered(env))?;
        let area = AREAS
            .iter()
            .find(|a| a.id == shown.panel.area)
            .map_or("", |a| a.title);
        Some(apps::panel_section(
            area,
            &shown.panel.title,
            &shown.panel.description,
            &shown.read(&self.cfg.space, env).blocks,
        ))
    }
}
