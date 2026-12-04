# pigeon-policy-proxy

What the platform's proxies let through.

Component `policy.proxy`, layer 2 (Part). Ported from the platform's proxies (the pure parts
of `cf_proxy.rs`, `git_proxy.rs` and `proxy.rs`):

- `cf`: the Cloudflare API proxy's allowlist for `wrangler deploy` (`ALLOWED`, `allowed`,
  `query` rules, `body_ok` for images and container applications, `unlisted` for a recorded
  deploy, `deploy_scope`, `namespaces_of`, the `/cf/grant` answer), and the artifact lanes'
  calls (`artifact_call`, `artifact_key`, `create_bucket_ok`, `manifest_ok`). Artifact lanes
  now come from the workers map (`git.land`), not a fixed list.
- `git`: the git proxy's `route`, `refname_ok`, `update`, `may_rewrite`, `check` (given the
  policy's answers, not asking it), `outside_why` and `job_fetch_allowed`.
- `access`: `reaches`, `host_serves` and the audit line.

Tools (all read): `cf_call`, `artifact_call`, `unlisted`, `deploy_scope`, `git_route`,
`git_update`, `reaches`.

## Deferred

- The proxies' I/O: minting and revoking tokens, forwarding, the rate-limit replay cache
  (`lookup.rs`, `cache.rs`), streaming bodies; `moves_forward` and `fast_forward` (which need
  a pack walk: `git.rebase`'s merge base covers the check when the host ports it).
