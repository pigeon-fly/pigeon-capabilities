# pigeon-cloud-apns

Apple push notifications, the pure parts: provider token input and reuse, hosts, headers,
payloads, what to do with each APNs answer and the send rate limit.

Component `cloud.apns`, layer 2 (Part). Ported from the platform core's `apns` module. Apps and
their bundle ids (topics) come from the space's records as an input, never from a table here.
The time is `Env`'s. The host signs the provider token with its key (ES256), keeps the devices
and sends.

Tools (read): `token`, `send_plan`, `answer`. Writes: `register` (Create), `unregister`
(Delete), `send` (Create), carried out by the host.

## Deferred

- Signing, the device rows, the send and the App Store Connect calls: the host's.
