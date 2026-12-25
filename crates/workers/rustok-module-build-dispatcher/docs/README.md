# Module build dispatcher

`ModuleBuildDeliveryConsumer` defines the durable delivery boundary between an
external broker adapter and the owner-owned module build queue.
`IggyModuleBuildDeliverySource` uses the `rustok-module-build-dispatcher`
consumer group on the dedicated `module-build` topic. It holds an opaque Events
`ContractConsumer` across receive and acknowledgement, so `process_and_acknowledge`
commits an offset only after remote worker delivery and owner result persistence
succeed. A completed replay must validate the exact owner record and result
digest. The owner retains the exact original claim and revision on newly completed rows; claim-bearing result replay cannot substitute another claim. Historical completed read evidence does not certify a missing claim identity. An active execution claim is not completion evidence; it leaves the
offset uncommitted until the exact original claim is settled. Expiry alone
never grants replay authority. Redelivery calls read-only recovery; if no
matching receipt is available, the cursor remains blocked.
Before it exposes a delivery, the adapter verifies every envelope
identity, event type/schema version, and queued-event payload, then requires
the payload tenant to equal the envelope tenant. The owner also checks the
exact project and attempt before granting a claim. A processing failure leaves
the offset uncommitted; an uncertain ACK must be resolved by broker redelivery
and exact owner-result replay.

Events admits the independent subscription using the shared database's
route authority. The dispatcher does not inspect journal tables or manage
broker ACK tokens. A retired journal and a non-broker profile refuse this
adapter; a different backend requires its own Events delivery implementation.
For the standalone journal, the captured generation is checked on both sides
of every receive. The exact publication check is held in a SQL transaction
through broker acknowledgement so offline settlement and retirement cannot
race the ACK. The transaction does not span a remote build or idle polling.
A confirmed broker ACK followed by fence commit failure is surfaced separately
from a refused ACK. The shared PostgreSQL fence regression includes the exact
publication path; full live Module Build handover evidence remains pending.

The platform's broker provisioning must create the `module-build` topic before
this dispatcher starts. There is no server-local polling or Cargo fallback.

## Deployment configuration

The `rustok-module-build-dispatcher` binary requires these deployment-owned
variables:

- `RUSTOK_MODULE_BUILD_DISPATCHER_DATABASE_URL`;
- `RUSTOK_MODULE_BUILD_DISPATCHER_WORKER_ENDPOINT` (`https://` only);
- `RUSTOK_MODULE_BUILD_DISPATCHER_IGGY_ADDRESSES`,
  `RUSTOK_MODULE_BUILD_DISPATCHER_IGGY_USERNAME`,
  `RUSTOK_MODULE_BUILD_DISPATCHER_IGGY_PASSWORD`, and
  `RUSTOK_MODULE_BUILD_DISPATCHER_IGGY_TLS_ENABLED=true`;
- client mTLS material under `RUSTOK_MODULE_BUILD_CLIENT_CERT_PEM`,
  `RUSTOK_MODULE_BUILD_CLIENT_KEY_PEM`, `RUSTOK_MODULE_BUILD_SERVER_CA_PEM`,
  and `RUSTOK_MODULE_BUILD_SERVER_DOMAIN`.

`RUSTOK_MODULE_BUILD_DISPATCHER_IDLE_POLL_DELAY_MS` is optional and bounded to
one minute. The external broker TLS setting is mandatory and cannot be disabled;
the dispatcher carries broker credentials and has no plaintext transport mode.
The binary validates worker readiness before it begins consuming.
Processing, worker or owner-persistence errors occur before acknowledgement.
An acknowledgement error can leave the broker outcome uncertain; the dispatcher
stops, and any redelivery must recover the exact terminal owner result. The dispatcher leaves its
consumer group before closing the broker transport on a controlled exit,
including an exit after a delivery failure. Its deployment supervisor must
restart it with bounded backoff so the replacement can receive that exact offset.

The server's ignored `module_build_owner_rebind_preserves_terminal_results`
scenario composes this crate through its public delivery source, consumer and
cursor shutdown API with the actual Module Build owner and global settlement
adapter. It uses a deterministic terminal-result worker port rather than a
remote build process. See the [event transport operator guide](../../../../apps/server/docs/event-transport.md)
for fixture setup and the scoped command. Compilation and execution pending.
