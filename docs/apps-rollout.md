# Rolling out a space's app: the owner's checklist

For the owner of a space (here `home-a`, at `console.example.test`) who wants the app of
[apps.md](apps.md) on their phone. These steps make accounts, keys and a build machine that no
code here may make. **None of them was run live when this was written**: where a service's page
says otherwise, follow the page and correct this one.

Do the parts in order. Each step says what to check, and how to undo it. Never put a key in the
record, a commit, a chat or a build's settings: the record names a secret's slot, and the value
is entered as in part 4.

First, two choices:

- **The bundle id** (`test.example.app` here): the app's name for good. Apple never lets an app
  change it, nor another app take it.
- **A console with a page, or headless.** Building and releasing works with either. Signing the
  app in, and so push, needs a console with a page on the space itself: a headless space has no
  passkeys of its own.

## 1. Apple

| # | Do | Check | Undo |
|---|---|---|---|
| 1.1 | Join the Apple Developer Program (paid, yearly). Note the **team id**, 10 letters and digits, in the membership details. | The account shows the membership as active. | Let it lapse: TestFlight and the app stop with it. |
| 1.2 | In Certificates, Identifiers & Profiles, register an **App ID** for the bundle id, explicit, not a wildcard. If you already mean to sign in and push (parts 7 and 8), turn on Associated Domains and Push Notifications now: turning them on later needs a new profile. | It is listed under Identifiers. | Remove it there, while no app record uses it. |
| 1.3 | In App Store Connect, make the **app record**: a new iOS app, its name, that bundle id, any SKU. Apple's API cannot make it, so the Worker cannot either. | The app's page opens, with a TestFlight tab. | Remove the app there. |
| 1.4 | In App Store Connect, Users and Access, make a **team API key** (not an individual one) with the role **App Manager** and access to **Certificates, Identifiers & Profiles**. Note its **key id** and the **issuer id**. Download the `.p8` file: Apple gives it once. | The key is listed as active with that role. | Revoke it there: the Worker can then ask Apple for nothing. |
| 1.5 | Only for push (part 8), now or later: under Keys in Certificates, Identifiers & Profiles, make an **APNs key**. Note its key id; download its `.p8`, given once. | It is listed with Apple Push Notifications service. | Revoke it there: pushes stop, nothing else does. |

Keep the `.p8` files off shared disks, and delete them once part 4 is done. A lost one is not
recovered: revoke it and make another.

## 2. Buildkite

| # | Do | Check | Undo |
|---|---|---|---|
| 2.1 | Make or choose an organization with **hosted macOS agents**, and a hosted macOS queue whose image has **Xcode 26**. | The queue shows that image. Hosted Mac minutes cost money: look at the plan and its limits. | Delete the queue. |
| 2.2 | Make a **pipeline** (`ios-release` here) in the cluster of that queue. Its repository is this public one, over https, so it needs no deploy key. Its one step runs on that queue and uploads the steps kept in the repository: `buildkite-agent pipeline upload capabilities/apps/templates/ios/ci/pipeline.yml`. | The settings show the https address and that step. | Delete the pipeline. |
| 2.3 | Leave its triggers off (pushes, pull requests, schedules): only the Worker starts a build. Put no secret in its settings; it needs none. | A push here starts nothing. | |
| 2.4 | Make an **API access token** for that organization alone, with the scopes **`write_builds`** and **`read_builds`** and no other. The Worker reads builds to find one whose answer was lost, and to notice one that died. | The token's page shows one organization and two scopes. | Revoke it: no new release starts. |

The build gets the signing key from the Worker, once a release, by proving which build it is.
Whoever may edit the pipeline can change what runs before that, so keep its editors to yourself.

## 3. The space's repository

One proposal, four changes:

1. **The runtime pin** in `.pigeon/host.toml`: a runtime release that carries `apps.publish`
   (its changelog says so), `runtime` and `bundle` as that release gives them.
2. **The selection** in `.pigeon/space.toml`: the `[capabilities."apps.publish"]` block of
   [apps.md](apps.md), "What a space writes", with `sign_in = false` and `push = false`. Fill in
   the bundle id, the team id, the API key's issuer id and key id, and the Buildkite organization
   and pipeline by their slugs. `asc_key` and `buildkite_token` stay `"${APPLE_ASC_KEY}"` and
   `"${BUILDKITE_TOKEN}"`, written so: names, not values.
3. **`.pigeon/app.toml`**: the app's name, version, icon and accent.
4. **The icon** it names: a 1024x1024 PNG without an alpha channel.

Then:

| # | Do | Check | Undo |
|---|---|---|---|
| 3.1 | `pigeon check`, then `pigeon app check`. | Both report no problems. | |
| 3.2 | `pigeon plan`, and read it. | It changes the Worker, and nothing you did not mean to change. | |
| 3.3 | Commit, `pigeon propose`, and approve the card with your passkey. | `pigeon status` shows the proposal applied and the new runtime answering. | Propose the commit before. |

Should a release be refused with the record's new block, take the runtime pin first, in a
proposal of its own, then the rest.

## 4. The secrets

Entered one at a time, after part 3 is applied: a slot is there once the record names it.

| Slot | Value |
|---|---|
| `APPLE_ASC_KEY` | the whole text of the `.p8` of 1.4, its `BEGIN` and `END` lines too |
| `BUILDKITE_TOKEN` | the token of 2.4 |

- **A console with a page**: Settings, Secrets, the slot's row: paste, then Set with passkey.
- **A headless space**: `pigeon secret set apps.publish <slot>` in its repository, with the value
  on standard input; the approver compares the hash and approves it in their console.

*Check*: the slot reads `set`, and by whom. No value is ever shown again. *Undo*: Clear on the
slot's row; revoke the key at Apple or Buildkite too.

`APPLE_DIST_KEY` is not yours to enter: the Worker makes it in part 5.

## 5. The signing identity

| # | Do | Check | Undo |
|---|---|---|---|
| 5.1 | `pigeon app identity`: proposes `apps.publish.identity`. | The card names this space and the bundle id. | Reject the card. |
| 5.2 | Approve it with your passkey. | `pigeon app status` shows the identity. At Apple, under Certificates and under Profiles, one new distribution certificate and one App Store profile. | Revoke the certificate and delete the profile **at Apple**: the Worker never does. Then do 5.1 again. |

Apple allows a team few distribution certificates. If it refuses one more, look at who uses the
ones there before you revoke any: revoking one stops builds signed with it from being uploaded.
A certificate lasts a year: do this part again before it ends.

## 6. The first release

| # | Do | Check | Undo |
|---|---|---|---|
| 6.1 | Choose a commit of **this** repository, all 40 characters, that is on `main` there and that you have reason to trust: its code is what is built and signed. | It is on GitHub. | |
| 6.2 | `pigeon app propose --source <sha>`. | The card shows that commit, the version and the icon's hash. | Reject the card. |
| 6.3 | Approve it with your passkey. | `pigeon app status` moves through `queued`, `building`, `signing`, `uploading` and `processing` to `ready`; Buildkite shows one build of that commit. | Cancel the build in Buildkite: a release that stops moving is `failed` after 2 hours. |
| 6.4 | In App Store Connect, TestFlight: make an **internal group**, add yourself, and give it the build. Answer the encryption question if it asks. | The build is listed for the group. | Expire the build, or remove the group. |
| 6.5 | Install it on the phone from the TestFlight app. | It opens and shows the name, icon, version and build. It makes no network call yet. | Delete it from the phone. |

If a release fails, `pigeon app status` says why, and Buildkite's log says the rest. Nothing needs
cleaning up: propose again, and it has a new build number. A TestFlight build lasts 90 days.

## 7. Later: signing in

Needs a console with a page.

1. If 1.2 did not turn on **Associated Domains** for the App ID, turn it on. That makes the
   profile invalid: do part 5 again.
2. Set `sign_in = true` in the record, propose, approve.
3. *Check*: `https://console.example.test/.well-known/apple-app-site-association` answers JSON
   that names your team id and bundle id.
4. Release again (part 6): the setting is in the app's bundle, so an older build does not have it.
5. Open the app, sign in with your passkey, and allow it. *Check*: the console's Settings lists
   the app. Propose something small and approve it from the phone: it asks for the passkey for
   that card.

*Undo*: revoke the app in Settings, which ends its tokens and its device; or set
`sign_in = false`, which stops serving it at all. A lost phone: revoke it there first.

## 8. Later: push

Needs part 7.

1. If 1.2 did not turn on **Push Notifications** for the App ID, turn it on, then do part 5 again.
2. Make the APNs key (1.5) if there is none.
3. In the record set `push = true`, `apns_key_id` to its key id and
   `apns_key = "${APPLE_APNS_KEY}"`; propose, approve.
4. Enter `APPLE_APNS_KEY` as in part 4: the whole text of that `.p8`.
5. Release again (part 6), open the app and allow notifications.
6. *Check*: propose something small. The phone shows "Approval waiting" and nothing of what it is;
   the Worker's log has a line `push: card … sent to 1 of 1`. The proposal is filed the same
   whether or not the push arrives.

If none comes, the Worker's log says why: `the secret APPLE_APNS_KEY is not set`; `403` for a
wrong key, key id or team; `400 BadTopic` or `400 DeviceTokenNotForTopic` for a wrong bundle id;
no line at all when no device is registered, `push` is off, or the same change was pushed within
the last day.

*Undo*: `push = false`, propose, approve; clear the slot; revoke the APNs key at Apple.

## To stop altogether

1. Take the `[capabilities."apps.publish"]` block out of the record, propose, approve.
2. Revoke the Buildkite token and delete the pipeline.
3. At Apple, revoke the API key, the APNs key and the distribution certificate, and expire the
   TestFlight builds. The bundle id stays used.
