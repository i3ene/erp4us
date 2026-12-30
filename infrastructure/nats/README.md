# NATS operations

`compose.delivery.yaml` runs one pinned NATS broker (config:
`infrastructure/compose/article-nats.conf`) with local password users, a private network and
persistent JetStream storage. NATS is not exposed to the host. Subjects and envelope are defined in
[docs/specifications/nats-messaging.md](../../docs/specifications/nats-messaging.md).

## Streams

`delivery-init` (`article-delivery init`) waits for JetStream, creates missing streams and the
article receipt durable, takes over a changed size, and refuses to start if an existing one has a
different subject, retention or ack policy.

| Stream | Subjects | Max age | Max size |
|---|---|---|---|
| `NABS_BUSINESS_EVENTS_V1` | `v1.business.*.*.event.*.*.*` | 30 days | what the broker allows |
| `NABS_BUSINESS_COMMANDS_V1` | `v1.business.*.*.command.*.*.*` | 7 days | 8 MiB |
| `NABS_CONFIG_EVENTS_V1` | `v1.config.*.*.event.*.*.*` | 14 days | 8 MiB |
| `NABS_DIAGNOSTICS_CRITICAL_V1` | `v1.diagnostics.*.*.event.*.critical.*` | 2 days | 4 MiB |

All use limits retention (each application has its own durable) and discard-new: a full stream takes
nothing more, and the services keep their events until there is room. The broker allows 1 GB
(`max_file_store`), about 600,000 business events.
Heartbeats and queries are not stored.

## Common commands

```sh
DC="docker compose -f compose.yaml -f compose.delivery.yaml"

# Start broker, init, relay and receipt consumer
$DC up -d

# Read the relay heartbeat setting, then change it (expected revision, seconds; 0 disables)
$DC run --rm --no-deps article-config-reader
$DC run --rm --no-deps article-relay set-heartbeat 0 30

# Replay a quarantined event by its stream sequence (operator profile)
$DC --profile operator run --rm article-replay replay <sequence>
```

Heartbeat: revision 0 uses `NABS_HEARTBEAT_SECONDS` (default 15). Each update needs the current
revision; a stale revision fails, so re-read before retrying. Valid values are 0–3600 seconds.

Quarantined receipts are stored in MongoDB keyed `NABS_BUSINESS_EVENTS_V1:<sequence>`. Replay
before the stream's retention expires, and never run two replays at once.

## Client configuration

| Variable | Meaning |
|---|---|
| `NATS_URL` | Broker URL (`tls://` in production, with the verified server name) |
| `NATS_USER`, `NATS_PASSWORD` | Local password identity |
| `NATS_CREDENTIALS_FILE` | JWT/NKey credentials file; requires TLS |
| `NATS_CA_FILE` | Additional private root CA |

## Production notes

There is no production deployment in this repository. For one: use TLS and credentials files from
a secret store, a separate operator identity for provisioning, scoped accounts per tenant,
protected volumes, capacity alerts and tested backup and restore (broker and MongoDB together, so
receipt/inbox state matches the stream). `article_replay` is privileged: raw stream reads see every
tenant on the stream.

## Tests

```sh
cargo build --locked -p article-delivery
sh tests/integration/nats_credentials.sh "$(command -v nsc)" target/debug/article-delivery
python3 tests/integration/config.py   # needs NABS_HEARTBEAT_SECONDS=2; stops the broker, use a disposable project
```
