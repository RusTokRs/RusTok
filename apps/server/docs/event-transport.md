# Event delivery in `apps/server`

## Purpose

The server uses one global event-delivery profile for the whole process. It is
not a tenant setting: events and the outbox cross tenant boundaries, so a
tenant must never select its own broker or delivery semantics.

The profile is persisted in `event_delivery_settings` and takes effect only at
the next controlled server restart. This deliberately prevents a live swap of
the event transport while an outbox relay is processing records. Repeated
or concurrent initialization reuses the already published delivery graph,
including its listener bus and canonical transactional outbox transport.
The active profile is read from that graph; persisted desired state does
not replace it during bootstrap retries.

## Profiles

| Profile | Delivery path | Intended use |
| --- | --- | --- |
| `outbox` | transactional database outbox → process-local listeners | lightweight single-node production deployments, including stores |
| `outbox_iggy` | transactional database outbox → Iggy → local listeners | high-throughput or multi-process production deployments |

`outbox` is fully independent of Iggy. It is the production default for
a single server process and retains retries, backoff, DLQ handling, and
transactional event persistence.

There is no direct-Iggy profile and no relay fallback. If `outbox_iggy` cannot
initialize Iggy, startup fails with an actionable error instead of silently
delivering events locally.

## Operator workflow

1. Open the global Events and Outbox operator screen.
2. Select `outbox` or `outbox_iggy`.
3. If `outbox_iggy` is selected, the server validates its deployment Iggy
   configuration. When it is absent or invalid, the UI shows a configuration
   dialog and the API rejects the change.
4. Save the desired profile and restart the server through the deployment's
   normal controlled-restart mechanism.
5. Confirm the active profile and relay health on the same screen or through
   `eventsStatus`.

The screen never accepts Iggy passwords or endpoints. Those are deployment
secrets and remain in the server configuration or secret store.

## Deployment configuration

Bootstrap defaults and Iggy deployment details are under
`settings.rustok.events`:

```yaml
settings:
  rustok:
    events:
      delivery_profile: outbox
      relay_interval_ms: 1000
      iggy:
        mode: external # bundled or external
        external:
          addresses: ["iggy.example.net:8090"]
          protocol: tcp
          username: "iggy"
          password: "${IGGY_PASSWORD}"
```

`RUSTOK_EVENT_DELIVERY_PROFILE` may provide the bootstrap profile using one of
`outbox` or `outbox_iggy`. The persisted global setting has
priority when the server starts.

For `outbox_iggy`, `external` requires a TCP endpoint, a username, and a
password secret reference. The reference is persisted as resolver/key metadata;
the value is resolved through `rustok-secrets` only inside the server process.
`bundled` starts the module-installed native `iggy-server` on loopback with
durable data storage. Iggy upstream does not support Windows server hosts, so
Windows must use an external Iggy deployment. See the
[Iggy integration reference](../../../docs/references/iggy/README.md).

## Runtime path

1. A module writes its business state and outbox event in one transaction.
2. `rustok-outbox` claims and retries pending records.
3. The selected relay target receives the event.
4. Local module listeners acknowledge completion of every matching handler
   before the relay marks the outbox row dispatched. If local projection fails
   after Iggy accepts the event, the relay retries the same envelope; remote
   consumers must therefore be idempotent.

Settings and runtime locations:

- bootstrap settings: `apps/server/src/common/settings.rs`
- global profile storage and validation:
  `apps/server/src/services/event_delivery_settings_service.rs`
- connector-owned settings and readiness:
  `crates/modules/rustok-iggy-connector` with the server adapter in
  `apps/server/src/services/iggy_connector_settings_service.rs`
- transport assembly: `apps/server/src/services/event_transport_factory.rs`
- GraphQL control plane: `apps/server/src/graphql/settings/`

## Retention boundary

The generic outbox retention worker prunes delivered `sys_events` rows older
than its retention window (30 days by default). The optional notification outbox
intake independently scans supported `sys_events` rows until it records an
intake receipt or permanent rejection; generic outbox retention does not consult
those notification-owned receipts.

Consequently, when notification intake is enabled, it must keep up within the
outbox retention window. A prolonged intake outage or backlog can allow a
previously dispatched event to be pruned before notification intake sees it.
The current retention contract protects relay delivery, not every downstream
consumer that reads the outbox table directly. Do not assume notification
intake has an unbounded replay window.

A stronger guarantee requires a cross-owner retention contract, such as a
consumer watermark or retention hold owned by the outbox/notification modules.
The server must not query notification-owned tables directly to emulate that
contract. Until then, keep intake healthy and configure the retention window
above the maximum expected intake outage.

## Module-owned listeners

Modules publish their event handlers through
`RusToKModule::register_event_listeners(...)`. The host collects and registers
them into one shared dispatcher. Cron jobs and other long-running maintenance
workers are separate runtime paths.

Worker hosts keep the dispatcher and its listener registry active even when the
composed module set has no handlers. An explicit empty registry lets remote-only
sealed event families reach the configured broker while required local families
still fail closed. It also lets the single-node outbox target distinguish an
intentionally empty registry from an uninitialized dispatcher, so root events
without a matching local handler can be acknowledged without a broadcast receiver.
The canonical Core dispatcher closes direct delivery admission on stop and
joins outstanding acknowledged root/sealed delivery guards, not only its
broadcast dispatch tasks. A closed binding cannot be replaced while these
guards are held, including cancellation cleanup of spawned root handlers.
A delivery racing closure retains the original Outbox identity for retry.
The host's existing bounded forced-abort fallback remains; independent
publisher cancellation is not guaranteed by dispatcher abort. Source regressions unrun.


Broadcast dispatch remains best-effort. The Core dispatcher releases admitted
broadcast slots through a shared RAII guard, even on predicate/handler panic
or pre-poll cancellation. A child panic is retained across dispatches and
propagated through the dispatcher join after admitted peers have drained;
host shutdown therefore records it as incomplete. This does not promise
delivery of unread broadcast messages or durable replay. Regressions unrun.

Acknowledged root/sealed callback panics return delivery errors rather than
unwinding the relay pass. No inline panic retry is added; the original row
follows existing durable retry/DLQ rules. Concurrent root delivery waits
for admitted peers before returning failure. Sealed preflight refuses a
panicking predicate even after an earlier match. Source regressions unrun.

## Event forwarder reliability

The in-process event forwarder is a bridge into the durable outbox. It retries
the exact same envelope with bounded exponential delay until the transport
accepts it, rather than consuming and discarding the event on a transient
database error. Root OutboxTransport publication is idempotent by envelope ID:
a retry is accepted only when the stored canonical envelope exactly matches
the retry payload.

A hard admission bound is always installed at the broadcast channel capacity,
even when `events.backpressure.enabled = false`. Disabling that option only
disables the configurable early warning/critical thresholds; it never permits
Tokio's broadcast ring to overwrite an event that the publisher was told it
accepted. When enabled, the configured queue depth is capped at the ring
capacity. Permits are released after persistence, for explicitly reported
lagged messages, and when queued messages are discarded during task teardown.
Core serializes owner-checked slot release with primary/fallback ownership
changes; a stale consumer cannot decrement depth after the successor claims
ownership. Batched lag release uses one saturating atomic update. This is
release-authority fencing, not a replay or per-envelope handoff protocol.
The outbound bus additionally requires a primary subscription from construction.
The listener bus remains separate and best-effort broadcast semantics are unchanged.
Primary subscription and send admission share a synchronous gate; observers alone
cannot accept a publication. The forwarder closes that gate before checking its
shutdown tail, and teardown records unread loss and releases exactly that tail.
Replacement is refused until the previous claim and its in-flight slot guards
are gone. A new receiver begins at a clean subscription boundary rather than
inheriting historical reservations. Source regressions unrun.
A defensive lag observation records monotonic runtime shutdown failure evidence
before releasing permits. Successfully persisting the remaining tail does not
erase the lost prefix. Unexpected supervisor unwinds outside the per-envelope
transport retry boundary likewise record possible loss, as does replacing a
terminated forwarder. The same receiver is retained through restart and a final
drain is attempted; a second unwind during that drain reaches the host joiner.
Transport errors and panics inside the per-envelope retry boundary continue
retrying the original identity and do not by themselves mark a loss.
Repeated runtime drains preserve the recorded failure even after the queue
is empty. Source regressions cover live and shutdown lag paths; unrun.

The receiver is subscribed before `event_bus_from_context` returns the bus to
publishers, avoiding a first-publish startup race. Graceful shutdown is
two-phase: the global stop signal first quiesces and joins producers; only
after the other registered worker drains complete does the server signal the
forwarder to drain its remaining accepted events. The server allows up to
30 seconds for this final drain before a forced abort.

This bridge is still process-local until the first outbox insert. A process
crash or forced abort before persistence can lose an in-memory publication;
business mutations that require atomic state/event durability must publish
through `TransactionalEventBus`, not this compatibility bridge.


The event forwarder is included in worker readiness once it has been started.
A terminated supervisor therefore cannot leave the host reporting ready while
the in-memory-to-outbox bridge is absent.
