# pigeon-cloud

Cloud providers' APIs as data: a change planned as data and the subject it is approved as, how
a provider's state differs from a plan, one redactor for provider errors, and Scaleway IAM's
requests and answers.

Component `cloud`, layer 1 (Core). Ported from the platform's cloud crate: `provider.rs`'s plan
types and `differences` (`plan`), `redact.rs` (`redact`) and `iam.rs` (`iam`). A plan's
approval is a `space:cloud.apply` subject. IAM requests come without their auth header: the host
adds `X-Auth-Token` from its secret slot, so no secret passes through here; a new key's secret
is held in a `SecretKey` whose `Debug` hides it, and the `iam_read` tool answers only that it
came.

Tools (read): `plan_subject`, `differences`, `redact`, `iam_request`, `iam_read`. Write: `apply`
(Create, Delete), carried out by the host.

## Deferred

- The `Provider` trait and its ports (transport, slots, approvals, sink), the providers' list,
  plan and apply calls, S3 signing (`buckets/providers/s3`) and compute: the host's.
