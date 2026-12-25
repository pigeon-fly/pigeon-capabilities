# pigeon-ci-buildkite

Buildkite as a CI connector: its setup planned against what is there, and the iOS pipelines.

Component `ci.buildkite`, layer 2 (Provider): `setup` (the cluster, hosted queues, pipeline, webhook
and MCP portal server wanted, compared with what Buildkite shows and pigeon recorded; nothing not
pigeon's is adopted, changed or deleted) and its iOS pipelines (`ios`: steps, checks, YAML and a
shape check).

- **A build asked for** (`builds`): the requests to make a build at a commit with its environment
  and meta-data, to find it again by that meta-data (when the answer was lost: never a second
  build) and to read it. The host sends them to `builds::HOST` with an API token (`read_builds`,
  `write_builds`). A build's environment is readable by anyone who sees the build: never a
  secret.
- **A job's identity** (`oidc`): the token `buildkite-agent oidc request-token` gives a job.
  `read` takes RS256 alone and every claim this uses (`iss`, `aud`, `exp`, `nbf`, `iat`,
  `organization_slug`, `pipeline_slug`, `build_number`, `build_commit`, `build_branch`,
  `job_id`); `Claims::check` holds them to the build expected, the audience and the clock (60 s
  apart, at most an hour long); `key` finds the signer's key. The signature over `Token::signed`
  is the host's to check, with that key: until then nothing in a token is proven. `step_key` is
  read and not checked: a step need not have one.

Tools: `setup_plan`, `ios_pipelines` (read); `setup_apply` (write, effects `Create` and
`Update`).

## Deferred

- The Buildkite API calls, the webhook's signature check and the connector's dispatch: the
  host's I/O.
