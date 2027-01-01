# Outbox public ports

`rustok-outbox-ports` defines the storage-free, transport-neutral relay pass
contract (`OutboxRelayPort`), platform actor/deadline/key admission, bounded
request and exact outcome projection. A successful pass reports one durable
outcome per claimed row: processed = success + failure, failure = retry + DLQ.
Counters must fit the requested batch hint and the owner maximum. A failed or
timed-out pass may already have durable outcomes; it is not a replay receipt.

`OutboxRelayRuntimePort` is the selected in-process worker handle. Startup
route preflight, relay passes and lifetime metrics use the same configured
instance. The host lifecycle operations are not externally exposed operator
commands. `relay_poll_delay` is the canonical bounded jitter policy used by
both embedded and standalone workers. No SQL, claims, route persistence,
publishing or acknowledgement logic lives in this package.

The native `rustok-outbox` owner implements the contracts and continues to own
claim/lease/CAS, retry/DLQ, retained event identity and route checkpoints. The
Events delivery graph receives its local relay and retention from the selected
host factory, then supplies only runtime handles to worker supervision. Historical Iggy drain is selected through the separate native composition contract described below.

`OutboxRetentionPort` accepts the exact configured `OutboxRetentionConfig`
under platform service authority, a per-sweep invocation key and a deadline.
The returned `OutboxRetentionProjection` binds committed report counters to
that policy. Delivered, failed and receipt deletes each have their own batch
bound; disabled failed/receipt retention must report zero removals. Full
candidate batches may report fewer deleted rows. The same portable constants
bound shared storage receipt maintenance. The native owner retains all SQL
policy/registry/row fences, acknowledgement checks, permanent identity history
and retry-safe bounded deletion. A timeout or error is an unknown/partial sweep
outcome, not a guarantee of zero deletions or a replay receipt.

`RelayConfig` and its validation are portable. `OutboxRelayAdmissionPort`
accepts a caller-owned native transaction through an associated type (no
SeaORM dependency in the portable package). `RelayAdmissionBinding` selects
one policy and authority; absence or substituted policy/invalid cluster cap
fails closed. The adapter applies platform service/deadline/invocation policy,
then acquires and rechecks the existing durable execution-policy fence. The
local worker settings in evidence are the exact admitted request; the cluster
cap is the observed durable cap, not the local `max_concurrency`. Evidence is
valid only in the caller's transaction and is not a committed receipt or a
capacity reservation. The caller commits or rolls back; no remote/RPC or
second transaction can implement the borrowed capability.

`OutboxRuntimeFactory` is a trusted, synchronous native composition contract
with opaque database and acknowledged-target types, not a remote API. It
allocates handles only; SQL admission and worker start stay with the caller.
The local result binds the exact `LOCAL_OUTBOX_ROUTE` and admitted policy.
Withdrawal refuses graph preparation; no native local fallback exists.

`OutboxHistoricalFactory` constructs the relay and the selected
`OutboxHistoricalRoutePort` from one admitted broker. The opaque associated
types keep the database, broker, listener, target and stop receiver out of
the portable dependency graph. The route pair and policy are checked before
publication; the selected cursor proves exact route/group/topic/event scope
before use. `OutboxHistoricalCursorPort` exposes native cooperative receive,
reconcile and shutdown only. No broker topology, SQL, receipt state or remote
worker implementation is duplicated in the port crate.

`OutboxDlqPort` owns the tenant-qualified filter/page and replay command/
historical receipt. The host selects one native owner bound to its database.
Read evidence includes the effective tenant for each row and exact filter,
total, limit and order. Replay binds the UUID key, actor, tenant, client,
event and generation; the native `DlqReplayAuthority` associated transaction
type keeps credential locks/checks within the existing owner transaction.
The owner never cancels an admitted mutation: deadline expiry participates
in the same rollback and retryable receipt release protocol. Historical
success confirms its original generation, not the current event state.
