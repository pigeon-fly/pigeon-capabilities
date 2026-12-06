//! The console's two passkey-bound forms, as schemas and their static HTML (design.md, "The
//! three writes"): entering a secret into a capability's declared slot, and answering an
//! approval card. The HTML is script-free; the `console` variant's one runtime script (P4)
//! finds them by `data-pigeon-form`, runs the passkey ceremony over what each binds, and
//! posts. Without it, nothing is sent: the forms have no `action`.
//!
//! What is bound to the passkey: for a secret, the space, the capability, the slot and a hash
//! of the value (the value never leaves the page but to the host); for an approval, the card's
//! digest. Revoking a delegation is the third write and comes with delegation (P6).

use pigeon_kit::console::SecretSlot;
use pigeon_web::html::esc;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::data::tone;

/// A secret slot to fill, in one space.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SecretForm {
    pub space: String,
    /// The capability that declares the secret (`buckets.backblaze`).
    pub capability: String,
    pub slot: SecretSlot,
    /// The slot's state words (`set`, `missing`, `expires_soon`), never the value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
}

/// One change on a card: a dotted path, before and after. Sensitive fields arrive already
/// hidden (`approvals.cards`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CardChange {
    pub path: String,
    #[serde(default)]
    pub from: Value,
    #[serde(default)]
    pub to: Value,
}

/// An approval card, as `approvals.cards` words it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApprovalCard {
    pub id: String,
    pub space: String,
    pub title: String,
    /// The change in words, one line each.
    #[serde(default)]
    pub summary: Vec<String>,
    #[serde(default)]
    pub changes: Vec<CardChange>,
    /// What the passkey signs: the subject's digest (`v1:…`).
    pub digest: String,
    /// Whether anything it does is destructive (drawn as a warning).
    #[serde(default)]
    pub destructive: bool,
    /// For a two-party approval, the half this person answers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub half: Option<String>,
    /// The capability the change is for (`buckets.backblaze`), drawn as a tag.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capability: Option<String>,
    /// The slots a change needs filled (a landing's two, a share's two owners), in order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub approvers: Vec<Approver>,
    /// A delegate approved it under a grant: the card is held until it runs, and offers only
    /// Stop it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delegated: Option<Delegated>,
    /// The policy never lets a delegate answer this one.
    #[serde(default)]
    pub never_delegated: bool,
}

/// One approver's slot on a card.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Approver {
    /// Who fills it, in words (`the owner`, `home-b's owner`).
    pub who: String,
    /// Whether it is filled.
    #[serde(default)]
    pub done: bool,
}

/// How a delegate approved a held card.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Delegated {
    /// Who approved it (the delegate's name).
    pub by: String,
    /// The grant it approved under, in words.
    pub grant: String,
    /// When it runs, in words (`at 14:00`, `in 10 minutes`).
    pub runs: String,
}

fn shown(v: &Value) -> String {
    match v {
        Value::Null => "–".into(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// The secret form: the slot's label, hint and state, a password field, and a button.
pub fn secret_form(f: &SecretForm) -> String {
    let id = format!("secret-{}-{}", f.capability.replace('.', "-"), f.slot.name);
    let mut o = format!(
        "<form class=\"block form secret-form\" data-pigeon-form=\"secret\" data-space=\"{}\" data-capability=\"{}\" data-slot=\"{}\" autocomplete=\"off\">\n",
        esc(&f.space),
        esc(&f.capability),
        esc(&f.slot.name)
    );
    o.push_str(&format!(
        "<label for=\"{}\">{}</label>\n",
        esc(&id),
        esc(&f.slot.label)
    ));
    if let Some(state) = &f.state {
        o.push_str(&format!(
            "<span class=\"state state-{}\">{}</span>\n",
            tone(state),
            esc(&state.replace('_', " "))
        ));
    }
    if !f.slot.hint.is_empty() {
        o.push_str(&format!(
            "<p class=\"hint muted\">{}</p>\n",
            esc(&f.slot.hint)
        ));
    }
    o.push_str(&format!(
        "<input id=\"{}\" name=\"value\" type=\"password\" required spellcheck=\"false\">\n",
        esc(&id)
    ));
    o.push_str(
        "<button type=\"submit\" class=\"button button-primary\">Save with passkey</button>\n",
    );
    o.push_str("</form>");
    o
}

/// The digest, short: its first seven and last four characters.
fn short(digest: &str) -> String {
    let n = digest.chars().count();
    if n <= 14 {
        return digest.to_owned();
    }
    let head: String = digest.chars().take(7).collect();
    let tail: String = digest.chars().skip(n - 4).collect();
    format!("{head}…{tail}")
}

/// The approval card, stacked: its space, title and capability; the change in words and as a
/// diff; the approvers' slots; the digest; and a last row for each state (`data-state`:
/// `waiting`, `signing`, `approved`, `refused`, `held`), of which CSS shows the card's. The
/// runtime script moves the state around the passkey's begin and finish.
pub fn approval_card(c: &ApprovalCard) -> String {
    let state = if c.delegated.is_some() {
        "held"
    } else {
        "waiting"
    };
    let mut o = format!(
        "<form class=\"block form approval-card{}\" data-pigeon-form=\"approval\" data-approval=\"{}\" data-space=\"{}\" data-digest=\"{}\" data-state=\"{state}\">\n",
        if c.destructive { " destructive" } else { "" },
        esc(&c.id),
        esc(&c.space),
        esc(&c.digest)
    );
    o.push_str(&format!(
        "<header class=\"card-head\"><span class=\"card-space\">{}</span> <h3>{}</h3>{}</header>\n",
        esc(&c.space),
        esc(&c.title),
        c.capability
            .as_ref()
            .map(|k| format!(" <span class=\"card-tag\">{}</span>", esc(k)))
            .unwrap_or_default()
    ));
    if let Some(h) = &c.half {
        o.push_str(&format!("<p class=\"muted\">{}</p>\n", esc(h)));
    }
    if c.destructive {
        o.push_str("<p class=\"state state-warn\">This removes or replaces something.</p>\n");
    }
    if !c.summary.is_empty() {
        o.push_str("<ul class=\"card-summary\">");
        for s in &c.summary {
            o.push_str(&format!("<li>{}</li>", esc(s)));
        }
        o.push_str("</ul>\n");
    }
    if !c.changes.is_empty() {
        o.push_str("<table class=\"card-diff\"><thead><tr><th scope=\"col\">What</th><th scope=\"col\">Before</th><th scope=\"col\">After</th></tr></thead><tbody>\n");
        for ch in &c.changes {
            o.push_str(&format!(
                "<tr><th scope=\"row\"><code>{}</code></th><td>{}</td><td>{}</td></tr>\n",
                esc(&ch.path),
                esc(&shown(&ch.from)),
                esc(&shown(&ch.to))
            ));
        }
        o.push_str("</tbody></table>\n");
    }
    if !c.approvers.is_empty() {
        o.push_str("<ul class=\"card-slots\">");
        for a in &c.approvers {
            o.push_str(&format!(
                "<li class=\"{}\">{}<span class=\"sr\">{}</span></li>",
                if a.done { "done" } else { "open" },
                esc(&a.who),
                if a.done { ": approved" } else { ": waiting" }
            ));
        }
        o.push_str("</ul>\n");
    }
    if c.never_delegated {
        o.push_str("<p class=\"muted\">Never delegated: a person approves this one.</p>\n");
    }
    o.push_str(&format!(
        "<div class=\"card-foot when-waiting\"><code class=\"digest\" title=\"{}\">{}</code><p class=\"actions\"><button type=\"submit\" name=\"answer\" value=\"refuse\" class=\"button button-ghost\">Refuse</button> <button type=\"submit\" name=\"answer\" value=\"approve\" class=\"button button-primary\">Approve with passkey</button></p></div>\n",
        esc(&c.digest),
        esc(&short(&c.digest))
    ));
    o.push_str(&format!(
        "<div class=\"card-foot when-signing\" role=\"status\"><span class=\"pulse\"></span><p><b>Confirm with your passkey</b> <span class=\"muted\">You sign <code>{}</code></span></p></div>\n",
        esc(&c.digest)
    ));
    o.push_str("<div class=\"card-foot when-approved\"><span class=\"card-chip ok\">Approved</span></div>\n");
    o.push_str("<div class=\"card-foot when-refused\"><span class=\"card-chip\">Refused, nothing changed</span></div>\n");
    if let Some(d) = &c.delegated {
        o.push_str(&format!(
            "<div class=\"card-foot when-held\"><p>Approved by {} under {}; it runs {}.</p><p class=\"actions\"><button type=\"submit\" name=\"answer\" value=\"refuse\" class=\"button button-ghost\">Stop it</button></p></div>\n",
            esc(&d.by),
            esc(&d.grant),
            esc(&d.runs)
        ));
    }
    o.push_str("</form>");
    o
}
