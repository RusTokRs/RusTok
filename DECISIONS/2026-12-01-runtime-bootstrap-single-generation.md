# Single-generation runtime bootstrap

- Date: 2026-12-01
- Decision status: Accepted
- Implementation status: In progress
- Owners: `apps/server`
- Extends: None
- Supersedes: None
- Superseded by: None

## Context

The bootstrap mutex serializes router callers but cannot prevent sequential
recomposition. Rebuilding storage, module registries and runtime extensions
while a cached schema and existing workers retain prior providers creates
inconsistent service identity. Standalone application bootstrap could also
bypass the outer mutex. Failure after publication cannot be treated as an
unpublished, safely retryable operation.

## Decision

One runtime context is one bootstrap generation. Serialize context
initialization and both application bootstrap entrypoints with the existing
shutdown-aware bootstrap lock. Admit context initialization at most once;
admit either standalone runtime bootstrap or complete router bootstrap at
most once, after context initialization or directly for existing lower-level
callers. Router composition uses the internal runtime operation under its
own phase claim. A phase claim is terminal on cancellation or error;
successful phases cannot be repeated. Rejected replay does not poison the
successful owner. Validate manifest before application service publication. Both application
entrypoints configure deployment-selected Product and Profile Media
providers in the internal runtime operation before provider-dependent
composition. Finalize the Profiles public-image port before any consumer
captures the extension registry; GraphQL reads that published identity.
Readiness rejects observed incomplete or failed generation state.
Registry-only hosts do not compose a host capability snapshot or GraphQL
schema. Worker hosts compose the shared capability snapshot but do not
compose GraphQL or GraphQL-owned cache workers. Serving routers require the
composed schema. The shared worker inventory marks Flex cache reconciliation
required only for HTTP-serving modes.

After provider selection and extension finalization, the host composes one
`SharedHostRuntimeContext` containing Commerce, Media, Storage, Alloy,
Profiles, marketplace and the module extension values. Module-work
registration, GraphQL and native server functions consume clones of this
snapshot. Native server-function routing adds only transport-specific
adapters to a clone; it does not rebuild or replace provider registries.

## Sources of truth and ownership

The host context owns its process-local bootstrap progress and shared
service identities. A cached GraphQL schema and runtime workers must not
be paired with freshly replaced boot-owned registries/providers.
Domain data and durable operation recovery remain with their existing owners.

## Invariants

Fresh -> context initialization -> context ready -> application bootstrap
-> runtime ready or router ready. Direct application bootstrap from fresh
is supported. A claimed phase that fails or is dropped transitions to failed.
A failed or completed application generation rejects all further top-level
bootstrap attempts. Shutdown remains terminal. Concurrent calls cannot claim
or replace an existing generation.

## Non-goals

Hot reload, transactional rollback of all shared values, distributed
bootstrap coordination and automatic durable side-effect compensation.
Individual safe worker startup retries retain their existing contracts.

## Data, transaction, and concurrency boundary

No persisted schema changes. The outer async mutex serializes bootstrap
and shutdown admission; a short synchronous progress mutex publishes phase
state and supports cancellation cleanup. No progress mutex crosses an await.
Shutdown retains its bounded publication barrier and ordered worker drains.

## Context dimensions

A context retains its original immutable effective settings Arc and
associated application service generation. Explicit router settings
arguments assert consistency before startup rather than supplying a second
authority. Authentication context and rate-limit trust policy must agree
with the composing runtime. The raw host document is bound once per runtime
for CORS and native adapter settings; environment override precedence is
unchanged. Shared typed settings and context extractors reuse one Arc. Tenant, channel, locale, principal, policy, trace and
other request context dimensions retain existing owner semantics.

## Events and projections

No new event or projection. A failed bootstrap does not erase durable
effects or worker handles; the existing shutdown owner drains the context.

## Failure semantics

Return the original startup error. Reject replay with a fresh-context
diagnostic. Host lifecycle drains on error/cancellation; lower-level callers
retain responsibility for shutdown. Readiness reports incomplete and failed
observed bootstrap state; contexts with no claim remain supported.

## Migration and cutover

Replace the existing top-level bootstrap admission behavior in place.
No persistent data migration. Callers must not use repeated top-level
bootstrap as an in-process reload mechanism.

## Alternatives considered

Returning a cached router would silently ignore caller router/auth inputs.
Rebuilding only selected providers cannot establish identity consistency.
A fully staged transactional runtime graph would require a wider redesign
and cannot undo existing durable initialization effects.

## Verification

Focused regressions for phase replay, cancellation, independent contexts,
and real registry-only repeated bootstrap preserving extension identity
and proving schema/capability/cache-worker absence, plus worker-host provider
snapshot publication without GraphQL or serving-only cache workers, shared
provider identity across GraphQL/native server functions/module work, common deployment selection ordering and Profiles provider
registration before host snapshots, mismatched effective settings rejection,
and stable raw snapshot/typed settings identity across clones. Scoped build, tests and ADR
verification remain pending.

## Consequences

Recovery from partially published bootstrap requires a fresh context and
explicit drain of the failed generation. Startup readiness is fail-closed
for observed incomplete attempts.
