# Live CLI system-role repair propagation evidence

Status: `source_ready_unvalidated`

This packet continues the active `cycle-001` `core/rbac` verification item. It
adds source coverage for the remaining P0 requirement to exercise canonical CLI
system-role repair while multiple server replicas remain live. It does not
advance the platform verification cursor or complete RBAC.

The machine-readable source packet intentionally remains
`source_ready_unvalidated`: retained runtime execution is recorded below rather
than rewriting source-shape provenance after the fact.

## Topology

The ignored integration test creates:

- one isolated PostgreSQL database migrated by the workspace migrator;
- two independent long-lived observer processes;
- one independent short-lived CLI process.

Each observer owns a separate process-local permission cache, server runtime
context, cache listener and durable-generation watchdog. Redis configuration is
explicitly removed from every child process. The previously added Redis harness
covers transport delivery and restart; this packet isolates CLI propagation so
the database generation watchdog is the only cross-process recovery path.

The parent records observer process identifiers before and after recovery.
Restarting an observer is not an accepted recovery path.

## Seed-only fixture

Two active users receive the Manager role with an additional tenant-owned
`settings:manage` grant. Other built-in roles remain missing. The listener
recovers to the actual post-fixture durable generation before each observer
warms an allowed decision and a denied moderation-override decision.

Repair seeds only missing roles. It must preserve existing grants and leave both
users' allow/deny decisions unchanged. The parent calculates the expected delta
from the missing role inventory and canonical seed grant sets; after repair it
checks the exact tenant-scoped persisted grant vocabulary.

## Canonical CLI path

The third process invokes:

```text
rustok-cli rbac repair-system-roles --apply --tenant-id <tenant UUID>
```

It uses `rustok_cli::run_with_runtime`, the selected distribution registry and
the registered `rustok-rbac-cli` command provider. The runtime contains only the
PostgreSQL connection and settings object. It does not receive a server cache
service, process-local invalidation bus or Redis handle.

The command result must report:

- exit code zero;
- applied mode;
- the expected missing roles and seed grant-link count;
- zero removed role-permission relations and zero affected users;
- durable generation equal to the baseline plus seed grant links;
- no runtime restart requirement.

The harness deliberately does not call the owner repair function, generation
allocator or server committed-repair facade directly.

## Live replica recovery

The CLI adapter seeds missing role definitions and flushes the trigger-owned
durable invalidation generation in the same database transaction. It does not publish a local or
Redis invalidation. Therefore each observer must independently detect generation
advance through the canonical five-second watchdog.

For both live replicas, the packet requires:

- the same process identifier before and after repair;
- durable and applied generation equal to the expected post-seed watermark;
- at least one `generation_advanced` recovery;
- at least one `generation_advanced` full clear;
- recovery within seven seconds;
- cached and authoritative final decisions preserve both the custom allow and
  the ungranted moderation-override deny;
- Redis remains unconfigured;
- cache-listener and watchdog tasks remain active.

This verifies the source shape for CLI repair propagation without server restart,
Redis delivery or same-process cache sharing.

## Forbidden shortcuts

The integration harness does not:

- call `apply_system_role_repair_in_transaction` directly;
- call `reserve_permission_invalidation_generation` directly;
- call `RbacService::repair_system_roles_committed`;
- manually clear user or global permission caches;
- update `rbac_invalidation_state` with test SQL;
- publish a synthetic invalidation message;
- configure Redis as an alternate recovery path;
- model replicas as two contexts in one process;
- terminate and replace observers after repair.

## Evidence boundary

The original source packet was added without Rust, PostgreSQL or subprocess
execution and therefore keeps its `source_ready_unvalidated` status. That status
is a source-provenance statement, not a claim that later retained execution is
absent.

The retained execution below is historical evidence for the earlier
drift-removal semantics. The revised seed-only harness is source-ready and
unvalidated; the earlier execution does not validate it. Neither closes:

- same-revision compile, lint, module validate or module test gates;
- retained execution of the incident trace packet;
- live negative HTTP, GraphQL, WebSocket and native transport requests;
- migration clean-apply, N-1, fixture and rollback proofs;
- the complete `core/rbac` verification item.

## Historical retained execution (pre-seed-only semantics)

PR #3590 run `31867710098` executed the permanent `RBAC Runtime Evidence`
workflow on exact head
`552b57e65c976b6d606a360e0d3c0382eb48e4c8` with
`CARGO_PROFILE_TEST_DEBUG=0`, PostgreSQL 16 and the repository-selected stable
Rust toolchain (`rustc 1.97.1`, `cargo 1.97.1`). Artifact `9242803437` retains
metadata and per-step logs; its workflow metadata records the same head SHA.

The same-revision packet passed:

- all four RBAC source-contract verifiers;
- the mutation architecture guard;
- PostgreSQL concurrency #2849;
- independent-process durable-watchdog recovery #2853;
- Redis available/outage/restart recovery #2856;
- registered-CLI repair propagation #2862;
- artifact archive and final RBAC evidence gate.

The focused outer #2862 test passed 1/1 in 8.58 seconds. Its canonical CLI child
completed successfully and both long-lived observer children completed without
restart after watchdog recovery. Because the harness requires the same process
identifier before and after repair, generation-one recovery, a
`generation_advanced` full clear, Redis-unconfigured state, and final cached plus
authoritative deny on both replicas before returning success, this retained pass
was live propagation evidence for that historical revision rather than a
source-only assertion. It does not establish a pass for the revised fixture.

Two preceding PR-head attempts failed only in stale documentation/handoff source
verifier markers and did not reach Rust execution. Those verifier regressions
were corrected before the successful packet; no production RBAC/cache/CLI runtime
semantics changed.

## Targeted execution

```bash
CARGO_PROFILE_TEST_DEBUG=0 cargo test --locked -p rustok-cli \
  --test rbac_live_repair_propagation \
  live_cli_system_role_repair_reaches_two_running_replicas_without_restart \
  -- --ignored --nocapture
node scripts/verify/verify-rbac-cli-live-repair-propagation-source.mjs
```

Required environment:

```text
RUSTOK_MIGRATION_SMOKE_ADMIN_URL=postgres://...
```


### Disposable fixture ownership follow-up (2026-12-24)

The parent harness now requires an explicit `RUSTOK_MIGRATION_SMOKE_ADMIN_URL`
and acquires its uniquely named database exclusively through
`rustok-test-utils::postgres_fixture::with_postgres_database`. A colliding
database is never pre-dropped. Both observer processes and the CLI process
are synchronously registered before any wait; cancellation, panic, or
timeout leaves the supervisor responsible for joining/reaping them before
closing registered pools and dropping only its acquired database. The
independent process identifiers, permissions, durable generation, and
watchdog bounds are unchanged. This is a fixture-only source change; repeat
the existing full runtime evidence command on a disposable PostgreSQL
server to certify it. No new RBAC runtime evidence is claimed.
