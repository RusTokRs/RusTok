# RBAC source of truth and decision engine

- Date: 2026-02-26
- Decision status: Accepted
- Implementation status: Implemented
- Owners: rustok-rbac
- Extends: None
- Supersedes: None
- Superseded by: None

## Context

The platform has migrated to a relation-derived RBAC graph as the sole source
of permission data. This decision records both that data model and the runtime
decision engine that evaluates it. An earlier revision of this document
planned a staged rollout to an external policy engine; that track was never
implemented and is removed — the implemented engine below is the target
architecture, not a migration stage.

The key architectural goal: `crates/modules/rustok-rbac` remains the policy
host, while `apps/server` is limited to adapter/wiring responsibilities.

## Decision

1. **Source of truth for RBAC data — only the relation model.**
   - Canonical tables: `roles`, `permissions`, `user_roles`, `role_permissions`.
   - The legacy column-based role path is absent from the authorization decision.
   - Dual-read and legacy-role paths are not a valid part of the target
     architecture; their presence in runtime/docs/scripts is cleanup debt.

2. **The decision engine is the platform's own set-based evaluator.**
   - The tenant-scoped relation graph is resolved to a typed permission set
     (`Resource` × `Action` in `rustok-api`).
   - `rustok-rbac::services::permission_policy` is the single canonical
     evaluator (`check_permission` / `check_any_permission` /
     `check_all_permissions`); the only wildcard rule is that a `manage`
     grant covers every action on its resource
     (`rustok_api::has_effective_permission`).
   - No external policy engine, policy-file model, or shadow/parity mode is
     part of the architecture. `AuthzEngine::Policy` names this engine in
     authorization decision telemetry.

3. **Roles are tenant database records.**
   - Every tenant is seeded with four default roles (`super_admin`, `admin`,
     `manager`, `customer`) as persisted records, seeded from bootstrap
     defaults; after seeding, persisted grants are the truth and may diverge
     from the defaults.
   - The super administrator role can never be deleted, and its grant set is
     immutable through the GraphQL control plane (break-glass protection).
     Ordinary database DML enforces the corresponding role lifecycle boundary:
     the canonical `super_admin` row cannot be deleted or re-keyed, system-role
     tenant/slug identity and the `is_system` flag are immutable, and no role
     can be deleted while it has a user membership. Every other role — defaults
     and custom roles alike — can be edited within the actor's authority
     ceiling and deleted while unassigned.
   - Role and permission natural-key inserts cannot silently replace an
     existing parent with a different UUID. SQLite aborts the entire
     conflicting statement before REPLACE can delete the parent; PostgreSQL's
     BEFORE INSERT guard returns no row. Exact same-ID reuse remains rejected
     by the permanent identity witnesses. An explicit delete and later insert
     is a separate operation governed by the role deletion and grant-revision
     contracts.

4. **Module-first boundary is mandatory.**
   - `rustok-rbac` owns evaluator/runtime semantics.
   - `apps/server` owns DB/cache/logging/metrics adapters.

## Consequences

### Positive

- Data and runtime are separated cleanly and predictably.
- One evaluator implementation: permission semantics change in exactly one
  place.
- Long-term RBAC maintenance is simplified; there is no external policy
  engine to keep in parity with the relation graph.

### Trade-offs

- Platform-specific permission semantics (the `manage` wildcard, `Own`
  scopes) are owned and tested in-tree rather than delegated to a library.

## Current owner persistence boundary (2026-09-13)

The canonical owner now reads persisted role-mutation facts and enforces active
administrator continuity inside host-supplied transactions. Target authority
and tenant system-role locks belong to `rustok-rbac`; the server supplies
authenticated actor evidence and composes user writes, commit, outbox delivery,
cache integration, and telemetry. Ordinary committed replacement shares the
same owner exact-assignment and continuity implementation as user administration.
SQLite runtime regressions are bounded evidence; PostgreSQL concurrency,
transport parity, and transaction-spanning revocation fences remain separate
completion gates.

## Module availability closure (2026-12-01)

Module availability filtering must be closed under the existing same-resource
`manage` implication. Treating every unregistered permission key as core
allowed an undeclared `messages:manage` to survive disabling Messenger,
which declares concrete message actions. Explicit concrete keys retain their
canonical owner. Undeclared actions inherit availability from declarations
on the exact resource; any disabled owner blocks an undeclared action or a
manage wildcard. No implicit prefix inheritance between resources is allowed.
When all matching owners are enabled, prefer the exact owner, otherwise use
the first deterministic matching owner for annotation; on denial report a
blocking owner. This conservatively drops a partially unavailable wildcard
rather than changing its meaning or synthesizing grants. Persisted role grants
remain unchanged and reactivate on policy re-enablement. Existing active
concrete grants remain usable. This is snapshot filtering and control-plane
validation, not a new global revocation fence. Regression sources are unrun.


## Reduced-composition availability (2026-12-22)

Static built-in roles retain the full typed vocabulary on disk. A reduced host
must not infer platform-core authority from an absent optional owner's
declaration. RBAC completes the composed registry's ownership with legacy
built-in resource reservations only where a registered resource owner is
absent. The generic scaffold and actual legacy host resources have no fixed
owner and remain subject to registered module declarations. Content is a
consumer of Blog and Forum permissions for cross-domain orchestration, not a
substitute for either domain's availability. Preserve each domain's ownership
even where Content declares a concrete action. This is a narrowing of the
active projection only: persisted role grants and the signed credential
contract do not change. No supplier-specific registration is needed.
Eight availability unit tests and two unmodified reduced-host Chromium
matrices passed on PostgreSQL 18.7.
