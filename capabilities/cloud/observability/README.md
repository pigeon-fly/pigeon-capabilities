# pigeon-cloud-observability

How the platform's Workers are doing: the metrics and logs queries to send, and how their
answers, the deploys and billable usage fold into a per-Worker summary, error lists and error
spikes after deploys.

Component `cloud.observability`, layer 2 (Part). Extracted from the platform's observability
capability (`observability.rs`): the GraphQL invocations query and its folds (per script and
per hour), spikes after deploys, the logs queries and their folds, `observability_errors`'
arguments and answer, the log-line redactor, billable usage kept to whitelisted FOCUS fields
and the Workers list-price estimate. It only reads.

Tools (read): `metrics_query`, `logs_query`, `summary`, `errors`, `redact`.

## Deferred

- Monitors (available types, filters, billing alerts, plans and updates, the email mechanism):
  the `observability_monitors_plan` and `_apply` pair, about 1.2k lines, is the next part to
  port, with its write.
- Agent-run, CI-job and container costs, the cost summary across sources, `cloudflare_calls`,
  `containers_images` and per-instance metrics.
- Minting and revoking tokens, sending queries and reading records: the host's.
