# pigeon-architecture-scan

The model of the platform and what is read from its sources: the model's types (parts,
Workers, hostnames, links, outside services, resources, versions, route kinds and tool calls),
its allow-listed public view, the routes' declared checks (`// route: <kind>`) and the calls
between Workers' MCP tools at `dispatch(..)` sites.

Component `architecture.scan`, layer 2 (Part). Ported from the platform's architecture
capability: the model types and `public`/`public_drawable` from `architecture.rs`, `scan.rs`
whole, and the text helpers. Sources come in as `{path, text}`; a file's Worker is the one of
its longest matching path prefix, which the host gives.

Tools (read): `routes`, `tool_calls`, `public`.

## Deferred

- `describe` and `instance_model` (building the model from sources, wrangler files, the
  hosted capabilities and an instance's records), the inventory and the digest: they read the
  platform's own types and records; the host builds the model and these tools take it.
- `architecture.layout` and `architecture.draw` (about 2.6k lines): the next parts to port, on
  this crate's model.
