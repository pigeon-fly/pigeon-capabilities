//! A slot cleared on the owner's page (plan.md F2): signed in is enough, since clearing only
//! narrows; the Worker's secret is deleted on a token minted for that alone, the slot reads
//! `not set`, and the clear is audited. A proposer key clears nothing.

use pigeon_web_console::host::secrets::{SecretSet, at as sat};

use super::*;

#[test]
fn the_owner_clears_a_slot_signed_in() {
    let cfg = config_of(SECRET_RECORD, SETTINGS);
    let (site, mail, audit, api) = (
        Memory::default(),
        Memory::default(),
        Memory::default(),
        Api::default(),
    );
    *site.now_ms.borrow_mut() = NOW;
    let mut console = Console::new(&cfg, &site, &mail, &api);
    console.mint_key = Some("parent".into());
    console.audit = Some(&audit);
    block(put_json(
        &site,
        &sat::secret("SOURCE_SECRET"),
        &SecretSet {
            name: "SOURCE_SECRET".into(),
            capability: "email.receive".into(),
            set_ms: NOW - 1,
            by: "owner".into(),
        },
    ))
    .unwrap();
    let body = json!({"capability": "email.receive", "slot": "SOURCE_SECRET"}).to_string();

    // Not on a proposer key, nor for a slot no selection names.
    let cli = block(console.route(
        &Who::Proposer { id: "cli".into() },
        &proposer_post(secrets::SECRET_CLEAR, body.as_bytes()),
        &env(),
    ));
    assert!(cli.is_none(), "{cli:?}");
    let who = Who::Owner(owner_session());
    let other = json!({"capability": "email.receive", "slot": "LEND_KEY"}).to_string();
    let (status, _) = json_of(block(console.route(
        &who,
        &post(&cfg, secrets::SECRET_CLEAR, other.as_bytes()),
        &env(),
    )));
    assert_eq!(status, 422);
    assert!(api.calls.borrow().is_empty());

    let (status, answer) = json_of(block(console.route(
        &who,
        &post(&cfg, secrets::SECRET_CLEAR, body.as_bytes()),
        &env(),
    )));
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["status"], "cleared");
    let calls = api.calls.borrow();
    assert!(
        calls.iter().any(
            |(w, t)| w == "DELETE /workers/scripts/space/secrets/SOURCE_SECRET" && t == "value-1"
        ),
        "{calls:?}"
    );
    assert!(
        calls
            .iter()
            .any(|(w, t)| w == "DELETE /tokens/tok-1" && t == "parent")
    );
    assert!(!block(site.has(&sat::secret("SOURCE_SECRET"))).unwrap());
    let audited = all_text(&audit);
    assert!(
        audited.contains("secret SOURCE_SECRET of email.receive cleared by owner"),
        "{audited}"
    );
    assert!(audited.contains("\"session\""), "{audited}");
}
