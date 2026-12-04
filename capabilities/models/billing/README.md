# pigeon-models-billing

What model calls cost: prices, cost and estimates, cost per day and family, and a provider's
billed usage reconciled with the gateway's.

Component `models.billing`, layer 2 (Part). Ported from the platform's shared price table
(`model_prices`, with the cache cost of the gateway's cache rows), the gateway's daily sums
(`daily`: the window of days, families, the 7-day cost) and the Anthropic Admin API usage and
cost reports with their reconciliation (`billing`).

Tools (all read): `cost`, `daily`, `report`, `reconcile`, `admin_key`.

## Deferred

- The sums by AI agent run and by gateway (`daily_by_run`, `daily_by_gateways`) and the cache
  index rows and their merge (`cache.rs`'s `Row`, `merge`): they need the gateway's log and
  usage types, which stay with the host for now.
- Reading the logs and the reports: the host's.
