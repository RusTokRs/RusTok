# Managed HTTP transport lifecycle

- Date: 2026-12-01
- Decision status: Accepted
- Implementation status: In progress
- Owners: `apps/server`
- Extends: None
- Supersedes: None
- Superseded by: None

## Context

Axum's convenience serving future does not expose its connection task handles.
Dropping it or timing out its await does not establish that request futures
have stopped. Handler concurrency limits also do not cap accepted TCP sockets.

## Decision

The executable owns the listener, socket admission, HTTP connection JoinSet and
Hyper executor task registry. Axum remains the sole routing and middleware
implementation. HTTP/1 and HTTP/2 auto negotiation and upgrades remain supported;
ConnectInfo is derived exclusively from the accepted peer address. Socket
permits follow the IO object into upgrades. Configured first-request and HTTP/1
header timers bound slow initial requests. Before polling Hyper for an
undispatched first request, enforce the monotonic deadline regardless of
which event woke the task. A first request already dispatched is not subject
to that gate. Stop admission before graceful connection drain and close sockets
that have not dispatched a request without waiting for protocol negotiation.
Preserve requests already dispatched when shutdown is observed. Continuously
reap both task sets and close executor
admission after connections finish or receive forced abort. Give residual
executor tasks the remaining shared drain budget; abort and bounded-join
remaining transport tasks only after expiry. An unexpected task join
failure stops admission and triggers drain. Report the first task or
deadline failure as a host error. Preserve separate WebSocket upgrade and worker
drains and the original JWT supervisor failure if both fail.

## Sources of truth and ownership

The host transport owns process-local sockets and tasks; request authority,
tenant policy and durable operations remain with existing owners. No new
persisted state or alternative API router exists.

## Invariants

A socket is accepted only with a permit; failed admission/accept and IO drop
release it. Shutdown closes the listener before joining connections. The
executor registry closes before its task snapshot and does not self-own.
The serving future is its single join consumer, including while idle.
Task join failure is terminal; normal peer protocol errors are not.
HTTP transport drain precedes worker teardown; a timeout cannot claim clean
shutdown. Runtime drain failures remain visible to the executable even
after repeated drain calls; intentionally cancelled read-only listeners
must be joined, and a forced cooperative-worker abort is not clean shutdown. Socket addresses never come from untrusted headers.

## Non-goals

TLS termination, OS backlog tuning, per-stream HTTP/2 header deadlines,
hard process termination, and exactly-once application mutation cancellation
are outside this boundary.

## Data, transaction, and concurrency boundary

No database changes. JoinSets own tasks and the semaphore owns connection
admission; aborted requests retain existing durable recovery requirements.

## Context dimensions

Peer identity is propagated unchanged; tenant, channel, locale, principal,
policy, tracing, timezone and currency retain their existing middleware
and owner semantics.

## Events and projections

No new events or projections. Existing producer/dispatcher/forwarder
ordering is retained after HTTP drain.

## Failure semantics

Malformed explicit transport settings or OS shutdown-handler registration
fail startup. A shutdown signal stream failure is a host error: drain
accepted work and preserve the original failure. Unix requires both SIGINT
and SIGTERM handlers. Accept errors retry with bounded backoff on the accept
branch only; both task registries and shutdown remain polled during the delay.
Connection-local Hyper protocol/IO errors remain isolated.
Unexpected connection/executor task panic or cancellation is terminal.
One graceful deadline covers connection and executor drain; expiry aborts
both remaining task groups and a separate abort-join deadline bounds
waiting for cooperative tasks. Later cleanup errors do not erase the first
transport failure.
A non-yielding task cannot be guaranteed to stop. Upgraded GraphQL and build-stream sockets use
the shared close and reservation drain, not the ordinary HTTP deadline.

## Migration and cutover

Replace the executable's convenience serving call directly. Reuse locked
Hyper dependencies; no persisted migration or compatibility transport.
Operators should size the shutdown grace for accepted uploads and coordinate
orchestrator termination grace with all runtime drain stages.

## Alternatives considered

Timeout around Axum serve was rejected because its connection tasks would
remain independently spawned. A socket-only cap would not establish drain
ownership.

## Verification

Verify socket admission/release, incomplete initial headers, real HTTP peer
identity, graceful completion, forced drain, HTTP/1 and HTTP/2 task panic
without further admission, residual executor task completion/timeout,
and GraphQL and build-stream upgrade compatibility, including shutdown
admission and drain. Focused regression sources are added; local
compilation, runtime and ADR gates remain pending.

## Consequences

The host owns a small Hyper adapter and configurable resource budgets.
A bounded forced shutdown can interrupt accepted work; no additional durable
completion guarantee is implied.
