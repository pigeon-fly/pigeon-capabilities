# Apps: a space's own iOS app

A space can have an app of its own. The code is generic and lives here; the space holds only
data (its name, icon and ids). The app and the web console read one contract, so a capability's
panels appear in both with no code per client.

Status: **built** (runtime 0.22.0), and not yet run live: nothing here has spoken to Apple or
Buildkite. The shell is compiled, tested and opened in a simulator by `.github/workflows/ios.yml`.
Rollout is the owner's (see "Rollout").

## Parts

| Path | Component | What |
|---|---|---|
| `capabilities/apps/core` | `apps` | `.pigeon/app.toml`, the release record and its states, build numbers |
| `capabilities/apps/providers/apple` | `apps.apple` | App Store Connect requests and answers, its ES256 token, the certificate request's DER, export options, the association file |
| `capabilities/apps/templates/ios` | `ios` | The SwiftUI shell (`app/`), its CI scripts (`ci/`), and the files rendered per space (`ios@1`) |
| `capabilities/apps/publish` | `apps.publish` | The job: its writes, options, and the release as a machine |
| `capabilities/ci/providers/buildkite` | `ci.buildkite` | The build a release asks for, and the checks on a job's identity token |
| `capabilities/web/console` (`contract`) | `web.console` | The contract: manifest, drawn blocks, cards; its Swift types generated |
| `runtime/worker` | | OAuth, the contract's routes, the release's I/O, push |
| `runtime/cli` | | `pigeon app check|identity|propose|status` |

## What a space writes

The record (`.pigeon/space.toml`) holds identifiers and names secret slots:

```toml
[capabilities."apps.publish"]
pin = "^0.1"
placement = "inline"

[capabilities."apps.publish".options]
bundle_id = "test.example.app"
team_id = "0000000000"
asc_issuer_id = "00000000-0000-0000-0000-000000000000"
asc_key_id = "0000000000"
asc_key = "${APPLE_ASC_KEY}"
builder = "buildkite"
buildkite_org = "example"
buildkite_pipeline = "ios-release"
buildkite_token = "${BUILDKITE_TOKEN}"
sign_in = false               # true: the association file, OAuth and the contract for the app
push = false                  # true: also apns_key and apns_key_id
```

`.pigeon/app.toml` holds what the app shows:

```toml
name = "Example"
version = "0.1.0"
icon = "app/icon.png"         # 1024x1024 PNG, no alpha
accent = "#3366ff"            # optional
```

The distribution key is the Worker's own secret `APPLE_DIST_KEY` (PKCS#8 PEM), made by the
Worker, never entered by a person, never in a bucket, a log, an outcome or an audit record.

## A release

1. `apps.publish.identity` (a write, the owner's passkey): the Worker makes an RSA 2048 key with
   Web Crypto, keeps it as `APPLE_DIST_KEY` through the executor's `PutSecret`, asks Apple for a
   distribution certificate and an App Store profile for the bundle id, and keeps both (no key) at
   `_pigeon/apps/identity.json`. It never revokes or deletes at Apple.
2. `apps.publish.start` (a write, the owner's passkey): its change holds the app's settings, the
   icon's SHA-256 (staged like a site's files), the source commit of this repository (40 hex) and
   the version. The Worker assigns the build number, one more than the highest of Apple's and its
   own, makes the build with Buildkite's API, and keeps the release at
   `_pigeon/apps/releases/<id>.json` with the build's id and number.
3. The Mac runs `capabilities/apps/templates/ios/ci/release.sh` at that commit. Environment:
   `PIGEON_ORIGIN`, `PIGEON_RELEASE`.
4. Its calls are below. The archive is built unsigned before the key is asked for.
5. The Worker uploads the IPA to App Store Connect and follows its processing.

States: `queued` → `building` → `signing` → `uploading` → `processing` → `ready`, or `failed`
from any. One release at a time; a release not moved for 2 hours is `failed`.

### The job's calls

`POST {origin}/_pigeon/apps/job/<step>`, with `Authorization: Bearer <the job's OIDC token>`
(audience `{origin}/_pigeon/apps/job`) and `X-Pigeon-Release: <id>`. The token is checked against
the issuer's keys (RS256), then its claims against the build the Worker itself made: organization,
pipeline, build number, commit. Any refusal is the console's one refusal (an empty 404).

| Step | Body | Answer (JSON) |
|---|---|---|
| `start` | none | `{"release","build_number","version","bundle_id","files":[{"path","base64"}]}`: files written over `capabilities/apps/templates/ios/app/` |
| `identity` | none | once per release, only after `start`: `{"team_id","bundle_id","profile_uuid","certificate" (DER, base64),"profile" (base64),"private_key" (PKCS#8 PEM),"export_options" (plist text)}` |
| `upload` | the IPA, `X-Pigeon-Sha256` | `{"state"}`, once, at most 32 MiB |
| `fail` | `{"why"}`, at most 500 characters | `{"state":"failed"}` |

## The contract

Version 1. JSON under `{origin}/_pigeon/app/v1/`. Every answer is `{"ok": …}` or
`{"problems": [{"code","message"}]}`. A caller is an app (`Authorization: Bearer`, `Who::App`) or
the console's own page (the session cookie, same origin for a POST). Without either: `401` with
problems when the space has `sign_in = true`, else the one refusal.

| Call | Answer |
|---|---|
| `GET manifest` | `Manifest` |
| `POST read` `{"space","panel"}` | `PanelRead` |
| `GET approvals` | `{"cards":[Card]}` |
| `POST approvals/begin` `{"id"}` | `{"challenge","rp_id","allow":[credential ids],"digest"}`, all base64url but `rp_id` and `digest` |
| `POST approvals/finish` `{"id","assertion":{"id","clientDataJSON","authenticatorData","signature"}}` | `{"status"}` |
| `POST approvals/reject` `{"id"}` | `{"status"}` |
| `POST devices` `{"token" (hex),"environment":"development"|"production"}` | `{"registered":true}` |
| `POST devices/remove` | `{"registered":false}` |

```
Manifest  { contract: 1, space: {id, title}, spaces: [{id, title, via}],
            areas: [{id, title, panels: [{id, title, description, propose?}]}], waiting: n }
PanelRead { space, panel, at_ms, blocks: [Drawn] }
Value     { text, tone?: "ok"|"warn"|"bad"|"info"|"muted", href?, at_ms?, code?: true }
Drawn     by "type":
  stat      {label, value: Value}
  status    {label, value: Value, detail?: Value}
  table     {columns: [{label, numeric}], rows: [[Value]], empty}
  list      {items: [{title: Value, detail?: Value}], empty}
  keyvalue  {rows: [{label, value: Value}]}
  diff      {before, after}
  chart     {kind: "line"|"bar", points: [{x, y, label}]}
  timeline  {items: [{at_ms?, title, detail?}]}
  problems  {items: [{code, message}]}
Card      { id, space, title, lines: [string], digest, status, asked_by, asked_ms, expires_ms }
```

- **The server formats, clients draw.** Swift and the web hold no formats, tones or field paths.
- A panel is named, never a tool or its arguments: the client cannot widen a read.
- A client shows an unknown block `type` as "Update the app to see this".
- Panels come from the capabilities' `console.toml`. A panel is listed only when the host can
  answer every one of its blocks in that space.
- The Swift types and the design tokens are generated by `cargo xtask swift` into
  `capabilities/apps/templates/ios/app/Pigeon/Generated/`; `cargo xtask swift --check` (and
  `cargo xtask check`) fail when they are out of date. Fixtures of each answer are in
  `capabilities/web/console/fixtures/contract/*.json`; the Swift tests decode the same files.

### Signing in

OAuth 2.1 with PKCE (S256), as `identity.oauth::server` decides it, under `/_pigeon/oauth/`
(`register`, `authorize`, `token`, `revoke`), served only with `sign_in = true`. The callback is
`{origin}/_pigeon/oauth/callback`, claimed by the app through
`/.well-known/apple-app-site-association` (`webcredentials` and `applinks` for that path alone).
`authorize` needs the owner's session (the gate, with `next`) and a click to allow. An access
token lives 1 hour, a refresh token 30 days and is used once. Tokens are kept by hash. A console's
Settings lists the apps, and revoking one ends its tokens and its devices.

An app's token never approves alone: each answer carries a passkey assertion made for that card's
digest, checked exactly as the page's is.

### The app's settings in its bundle

`Pigeon.json`: `{"contract":1,"space","name","version","build","source","origin"|null,"sign_in",
"push"}`. With `sign_in` false the app shows its name, icon, version and build, and makes no
network call.

## Push

`cloud.apns` decides; the Worker signs (ES256, `apns_key`) and sends. One event so far: a card
starts waiting ("Approval waiting", with the card's id, never its contents). Devices are kept by
client under `_pigeon/apps/devices/`; a token is never answered, logged or audited. An answer of
`Unregistered` or `BadDeviceToken` drops the device. A failed send never fails the proposal.

## Rollout

The owner's, in [the checklist](apps-rollout.md).
