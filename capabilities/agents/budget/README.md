# pigeon-agents-budget

What an AI agent run may spend: budgets asked and extended, steps checked, estimates, limits
and preflight.

Component `agents.budget`, layer 2 (Part). Ported from the platform's AI agents crate:
`budget` (a run's budget, its spend, the check before each step, the last-turn and warning
rules, executor reserves and reconciliation with the gateway's costs), `estimate` (a cost
estimate from past runs of the same kind), `limits` (live-run caps and why a run waits),
`models` (the providers and models a run may use, per tier and slot) and `preflight` (the
paths a brief names). Prices come from `models.billing`.

Tools (all read): `budget`, `extend`, `check`, `estimate`, `queue`, `preflight`.

## Deferred

- A run's spend kept and reconciled, its queue and its sandbox: the host's (`object.rs`,
  `sandbox.rs`, `service.rs`).
