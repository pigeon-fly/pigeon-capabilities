# pigeon-models

Language model calls in a common shape: turns checked, requests built, answers and streams read.

Component `models`, layer 1 (Core). Ported from the platform's model gateway: the dialects
(Anthropic's Messages, OpenAI's Chat Completions and Responses) with their bodies and answers,
the model id rules, `turn` (a whole Messages request checked before it is queued), `stream`
(server-sent events folded into the reply, content blocks and usage), `capabilities` (what each
model takes) and `jobs` (a model job's states, lanes, limits, retries and expiry).

Tools: `turn`, `body`, `reply`, `stream`, `capabilities` (read); `submit` (write, effects
`Create` and `Spend`) and `cancel` (write, `Update`).

## Deferred

- The gateway's I/O (`runner.rs`, `platform_gateways.rs`, key checks with each provider, the
  Worker): the host's. Request translation lives in `models.anthropic` and `models.openai`;
  prices and usage in `models.billing`.
