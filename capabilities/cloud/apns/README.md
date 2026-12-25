# pigeon-cloud-apns

Apple push notifications, the pure parts: provider token input and reuse, hosts, headers,
payloads, what to do with each APNs answer and the send rate limit; and one push whole, a card
waiting for approval.

Component `cloud.apns`, layer 2 (Part). Apps and their bundle ids (topics) come from the space's
records as an input, never from a table here. The time is `Env`'s. The host holds the key and
passes it in, keeps the devices and sends.

`waiting` (docs/apps.md, "Push"), as functions, never tools: they take a key or a device token.

- `provider_token`: the `.p8` text (PKCS#8 PEM, its line breaks kept or lost) to an ES256 token,
  signed deterministically. `token_issued_at` is the start of the current half hour, so every
  host makes the same token until the next one: nothing is cached, and APNs sees a new token at
  most every 30 minutes.
- `approval_waiting`: the push for one card. Its payload is
  `{"aps":{"alert":{"title":"Approval waiting","body":"Open the app to review it."}},"card":"<id>"}`:
  the card's id, never its contents.
- `after`: what comes of an answer: `Sent`, `Drop`, `Retry`, `Stop` or `Leave`.

Tools (read): `token`, `send_plan`, `answer`. Writes: `register` (Create), `unregister`
(Delete), `send` (Create), carried out by the host.

## Deferred

- The device rows, the send and the App Store Connect calls: the host's.
