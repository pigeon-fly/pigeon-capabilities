# pigeon-policy

The policy: rules over declared attributes that allow, deny or ask for approver sets
(design.md, "Policy by declared attributes", "Approver sets"). Component `policy`, layer 1
(Core). Ported from the platform's `pigeon_core::{policy, policy_file}`; the tool-call gate,
`ACTIONS`' policy field and the Lander's path rules fold into one rule set.

- `Policy::parse(text)`: `.pigeon/policy.toml`, **version 2** (`file`): `[[rule]]` with `id`,
  `when` and `except` (`access`, `destructive`, `sensitive`, `effects`, `approvers`, `address`,
  `actor`, `paths`), `decision` (`allow`, the default, or `deny`), `need` (`person`/`passkey`,
  `delegate`, `person+delegate`, `both-spaces`) and `reason`. Anything unknown refuses the
  whole file; every problem is `policy.invalid`, at its rule's path or the file's line.
- `Policy::decide(&Request) -> Decision { verdict: allow | deny | approve, approvers, rule,
  reason }`: the first matching rule decides; none is deny, `not in policy`. A write that
  declares `PersonAndDelegate` or `BothSpaces` always waits for those approvers.
  `decide_all` decides a bundle (any deny denies; approvers are the union).
- `Policy::check_again(&[Request], filled)`: before running, with the parties that approved:
  `policy.denied` or `policy.needs_approval` naming what is missing.
- `Request`: actor, address, and what the tool and write declare (`Request::subject(actor,
  &Subject, &WriteSpec)`, `Request::tool`, `Request::read`). A landing's change carries
  `paths`; a two-space write's change carries `peer`.
- `party`: `Party` (`owner:<space>`, `delegate:<space>`), `ApproverSet` (`missing`, `met_by`:
  one approver per slot; the owner also meets their delegate's slot), `Need`.
- `pattern`: `AddressPattern` (`home-a:buckets.import.*`; a last `*` covers everything below,
  `**` any parts), `PathPattern` (`ci/**`), `NamePattern` (`ai-agent:*`), `glob`.
- `DEFAULT`: the policy a space starts with (`src/default.toml`).
- As a `Pure` capability (`PolicyCapability`): `parse`, `decide`, `check_again`, with fixtures
  in `fixtures/tools` (the old tool-call gate, landings by path, a card's bundle, federation's
  two owners, refusals).

## Deferred

- Reading today's version 1 file (actions and targets, `@session/`): the stand-up moves its
  rules to addresses (`git.land`, `agents.*`) and paths.
- The fixed floor (P6, in `approvals/core`): rules may add exclusions, never remove it.
- `policy/privacy` and `policy/proxy` are other crates (P7).
