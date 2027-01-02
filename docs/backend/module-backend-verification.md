# Backend Module Verification Guide

This guide lists verification paths for backend module work. Prefer the smallest check that
covers the changed boundary, but do not skip guardrails that protect the architecture.

## Fast Static Guardrails

Run these for Axum/FBA/API surface work:

```bash
node scripts/verify/verify-api-surface-contract.mjs
node scripts/verify/verify-axum-runtime.mjs
git diff --check
```

Use `verify-axum-runtime.mjs` to confirm that the server and standalone CLI
entrypoints retain their explicit target boundaries. If a file is intentionally
removed or split, update the marker list instead of preserving stale checks.

## Canonical source-layout verification

For every new native module or major native source refactor, run the
per-module structural lint:

```bash
cargo xtask module lint <slug>
node scripts/verify/verify-module-source-layout.mjs --module <slug>
```

The direct Node invocation uses the same runner as `module lint`. The structural
gate checks Blog's registered module, the embedded Tax provider, and the shared
validator fixtures. Run `cargo xtask module lint <slug> --fba` to check the
published ports package, declared runtime dependencies, and deployment layout.

Embedded native providers such as Tax use the same source checks with an
explicit selector. The CLI verifies the absence of a standalone composition
entry and the verifier checks the local manifest, canonical crate path and
package identity. Use the registered selector for entries in `modules.toml`.

```bash
cargo xtask module lint tax --embedded
```

For a module-local operational adapter, run `cargo xtask module lint <slug> --cli`.
The shared check covers the provider's package identity and source layout.
The default lint applies it when a module declares or contains a CLI package.
Use `npm run verify:cli-registry` for the generated registry and exercise the
actual commands through `rustok-cli` for runtime evidence.

```bash
npm run verify:module-source-layout
```

Both Blog entrypoints include the strict Blog profile and its retired-path
evidence. The shared lint follows out-of-line Rust module declarations from each
library or standalone service entrypoint and rejects missing, ambiguous, orphaned, and empty Rust
modules. It resolves conventional module paths, literal `#[path]` declarations,
and source files read by mounted facades.
It also checks canonical file responsibility,
thin crate facades, optional `runtime.rs` / `error.rs` wiring, private
entities, Rust path naming and file size under both `src/` and `tests/`,
transport-neutral DTO/port contracts, persistence and
service dependency direction, framework-independent FFA model/core, transport
facade boundaries, support-sub-crate identity, declaration-to-package
alignment, symlink safety, and suspicious scaffold placeholders. The crate facade
can export a public Leptos component composed in `ui/mod.rs` or an adapter
component wired through `ui::leptos`. Test-only dependency exemptions apply only
to test directories or Rust modules proven
to be declared under `#[cfg(test)]`; a filename suffix alone is not enough.
Shared integration fixtures belong under `tests/support/mod.rs`. The lint
rejects `tests/support.rs` and `tests/support/main.rs`, both of which Cargo
auto-discovers as a separate test target by default.
It also checks structural Next.js package identity, host-module registration,
and route-page imports for live UI surfaces. It cannot prove functional
Next.js/Leptos parity for data, authorization, locale, or transport behavior,
live FBA transport, or publish registration readiness.

Existing unconverted native modules may fail the canonical lint. These findings
are migration tasks. The scaffold runs the same source contract against each
generated native module before publish metadata validation.

## Post-scaffold verification

The [native scaffold owner plan](../../xtask/docs/implementation-plan.md)
lists the ordered production gates and retained local evidence. Required planned
registration is checked even with `--skip-validate`. Scoped `xtask` tests cover
partial writes, process contention, interruption and restart, conflicting edits,
and redirected paths. The current Bash matrix must run in a disposable checkout;
it mutates its checkout and does not verify distribution registry execution.

A non-dry-run `cargo xtask scaffold` registers the module, then runs static
architecture lint before publish-metadata validation. It prints
`SCAFFOLDED` only after both checks pass and the transaction commits. If architecture lint or publish
validation fails, the command returns a non-zero error and does not claim the
module is verified.

`--skip-validate` is an explicit development escape hatch: registration may
still have been written, but the command reports `REGISTERED BUT UNVERIFIED`
and prints the two checks the owner must run. `--dry-run` shows unified diffs
for all planned source and registration edits and lists their apply
preconditions. It leaves workspace files untouched and runs the same plan
preflight before skipping post-apply validation.

The generator retains originals before apply and restores them after validation
failure or uncommitted process interruption when recovery finds no conflicts.
Run `cargo xtask scaffold --recover` or use the
[retained recovery CLI](../../xtask/README.md#recovering-an-interrupted-scaffold).
The generated-crate compilation/test matrix remains a separate gate.


## Native scaffold golden and generated-crate matrix

The scaffold renderer has golden snapshots for the complete planned file tree
in headless, admin-only, storefront-only and dual-surface modes, plus focused
content snapshots for the native module manifest and the generated Leptos UI
package contracts. Run the unit tests with:

```bash
cargo test -p xtask
```

The dedicated CI workflow performs actual generation in a disposable checkout.
It requires each generated module to pass architecture lint and publish
metadata validation, then compiles and runs tests for all generated backend
and UI crates. It also checks the admin and storefront adapters with CSR,
hydrate and SSR feature selections:

```bash
bash scripts/ci/verify-scaffold-matrix.sh
```

The matrix covers generated structure and compilation only. It does not
establish domain behavior, production runtime integration, or functional
Next.js/Leptos parity. The local matrix additionally generates a persisted
module through `--with-db --entity <name>` and runs the generated service
tests after applying platform identity and owner migrations. Its record
integration entrypoint declares separate lifecycle, rollback and fixture
modules, following Blog's capability-oriented integration suite.

```bash
cargo xtask module verify-scaffold --offline
```

## Canonical reference-contract verification

For a module that is used as a migration/reference template, run both guards:

```bash
npm run verify:module-source-layout
npm run verify:module-reference-contract
```

The first guard checks physical ownership and file/layer boundaries. The second
checks semantic reference invariants such as truthful locale writes, explicit
nullable patches, predecessor CAS, tenant authority, lifecycle enforcement,
derived-revision isolation, safe public errors, private persistence entities,
owner-service integration seams, and FBA write command identity.

The reference-contract command also runs its positive/negative fixture suite.
It snapshots current owner sources and rejects deliberate CAS, Patch, locale,
tenant, projection-revision, public-error, private-entity, listener-registration
and unresolved-export regressions. Mutation admission is checked per resolver
rather than satisfied by a marker in a different method. These remain source
checks, not a Rust parser or proof of runtime authorization and readiness.

A clean layout with a failing reference-contract guard is not a canonical module.

### Applicable reference evidence

Reference readiness is assessed by owner behavior and executed scenarios, not
by test counts or the presence of test directories. The module owner records
each applicable family below in its existing implementation plan, with scenario
names, exact commands, revision, profile/database, prerequisites and results.
An inapplicable family requires an owner-contract reason. Missing infrastructure
leaves applicable evidence pending; it does not make the family inapplicable.

| Test family | Required behavior when applicable |
| --- | --- |
| Domain unit and property | Bounds, invalid inputs, complete lifecycle graph, explicit Patch semantics, calculations, deterministic ordering and serialization round trips |
| Persistence and migrations | Real owner migrations, fresh install and upgrade, schema/entity parity, tenant/composite constraints, persisted-value decoding, supported rollback or explicit safe refusal |
| Database portability | The same owner invariant scenarios on PostgreSQL and SQLite within their supported deployment profiles; dialect-specific constraints preserve the same business meaning |
| Concurrency and retry | Stale CAS, simultaneous writes, duplicate/reordered delivery, principal-bound idempotency and recovery after partial failure |
| Security and context | Tenant/principal/channel isolation, permission denial, anonymous public-read authority, missing/invalid context and safe public errors |
| Events and derived state | Durable mutation/outbox commit and rollback, worker redelivery/restart, cache/search invalidation, independent projection revisions and stale-event handling |
| Transport contracts | Real native/GraphQL and any declared REST/port entrypoints share commands, authorization, context, nullability, pagination and failure semantics |
| FBA composition | Selected consumer/provider/worker is actually invoked, missing provider fails explicitly, timeouts/cancellation/retry identity and any documented degraded mode behave as contracted |
| FFA core and bindings | Pure command/view-model/validation tests without a UI runtime; component loading, empty/error, retry, conflict and success behavior through the owner transport facade |
| UI and content localization | Host effective locale, Fluent key/variable/plural behavior and formatting; requested/effective/available content locales, explicit localized writes and read-only fallback |
| Browser and client parity | Critical owner workflows in both declared Leptos and Next.js admin/storefront surfaces, canonical routes/navigation, locale switching, permission and conflict/error handling |
| Accessibility and design system | Keyboard/focus/labels and error announcements for interactive workflows; token/primitive parity and relevant UI Workbench examples when shared primitives change |
| Performance and robustness | Representative bounded-query/pagination and N+1 checks; measured budgets for performance-sensitive operations; fuzzing or fault injection for applicable parsers, untrusted inputs and recovery boundaries |
| Generator and publication | Deterministic preview/goldens, registration, supported feature profiles, rejected requests, interruption/recovery and truthful readiness metadata |

Reuse the [canonical backend foundations](./module-backend-architecture.md#foundation-crate-responsibilities),
[FFA packages](../UI/module-package-architecture.md),
[UI verification](../UI/module-package-verification.md) and
[i18n contract](../architecture/i18n.md). Add library dependencies only when an
implemented owner operation consumes them. A stateless identity does not need
fabricated database, event, port or browser tests. Property/fuzz/performance
techniques are selected for concrete invariants and risks rather than added as
empty universal suites.

### Database-portability evidence

Database independence means transport/framework-independent domain rules and
equivalent owner invariants on supported database profiles. The current
[deployment contract](../architecture/database.md#installer-storage) requires
PostgreSQL for production; SQLite is local/demo/test. It does not imply support
for arbitrary engines or SQLite production deployments.

For a persistent reference capability:

- Run shared owner-service scenarios against both databases, creating schema
  through real owner migrations and declared prerequisites. A manually recreated
  table or a harness that skips prerequisite migrations is narrower evidence.
- Check tenant uniqueness/foreign keys, null/Patch/CAS behavior, cursor ordering,
  UUID/time/JSON/Unicode boundaries and durable mutation/outbox atomicity.
- Verify PostgreSQL locking/isolation and any declared RLS separately. SQLite
  cannot establish PostgreSQL row-lock behavior.
- Exercise fresh install, upgrade with existing data, supported rollback/refusal
  and restart. Preserve the platform rule against narrowing widened locale
  columns during rollback.
- A required database execution gate must fail when its prerequisite is absent.
  Optional local nonexecution must be reported as skipped/unverified. An early
  successful return without connecting is not database execution evidence.

Blog's current executable example is `tests/database_profiles.rs`, backed by
`tests/support/schema.rs` in `crates/modules/rustok-blog`. It shares one owner
scenario across both database profiles and composes real module migrations,
including every Channel migration. Foundation identity creation comes from
`rustok_migrations::identity::migrations()` with default features disabled;
consumers still compose subsequent owner migrations and declared prerequisites.
Use the Blog owner plan for exact commands and the limits of the retained
execution evidence. This scoped fixture is not an alternate production migrator.

Reuse SeaORM, `MigrationSource` and existing `rustok-test-utils` facilities.
The public utility has no default test adapter features. Its in-memory event
recorder is not a transactional writer; use an actual owner-selected writer
for commit/rollback evidence. Use `TransactionalEventBus::new_strict` or the
public `mock_transactional_event_bus` (also
`strict_mock_transactional_event_bus`) for rejection tests even in mixed
Cargo graphs enabling the non-durable `test-transport-fallback` feature.
Select the feature-gated `mock_non_durable_event_bus` only for a deliberate
non-durable test composition. The historical Core `new` remains
feature-dependent; keep its commit/rejection proofs isolated until migrated.
Dialect SQL belongs in owner persistence/migration adapters; do not introduce
repository interfaces or a database-provider registry without a real consumer.

## Database Schema and Migration Parity Verification

When creating, altering, or consolidating module migrations, use the existing
source scanner as a bounded diagnostic alongside scoped Rust and PostgreSQL
verification.

```bash
# Verify schema parity for a specific module:
npm run verify:schema-parity -- --module <module-slug>

# Verify across all modules:
npm run verify:schema-parity:all

# Run the test suite for the parity engine:
npm run test:verify:schema-parity
```

The scanner recognizes only a subset of table/column/nullability declarations
and registry/reference patterns. It misses nested layouts and several schema
properties. A successful scan does not certify complete parity or data safety.
Published stable migrations remain immutable. Consolidating unpublished steps
requires real schema/data comparison and preservation of dependency, activation
and recovery boundaries. The proposed admission mechanism is unimplemented.
See the [canonical guide](../guides/safe-database-migrations-and-squashing.md)
for current defects, the required protocol and implementation gates.

## Module Validation

For module manifest or ownership changes:

```bash
cargo xtask module validate <slug>
```

For FFA/FBA status changes, update both:

- module-local `docs/implementation-plan.md`;
- central readiness board in `docs/modules/registry.md`.

For backend layout changes, also inspect the physical placement:

```bash
rg -n "clap|std::process::exit|println!|eprintln!" crates/modules/rustok-MODULE/src -g "*.rs"
rg -n "apps::server|ServerRuntimeContext|HostRuntimeContext" crates/modules/rustok-MODULE -g "*.rs"
```

Expected result:

- domain/application code is in `src/`;
- evidence artifacts are in `contracts/`;
- local FFA/FBA status is in `docs/implementation-plan.md`;
- CLI command adapters, when present, are in module-local `cli/`;
- `apps/server` only mounts and composes owner-owned entrypoints.

## Targeted Rust Checks

For an owner implementation change select the affected package and test target.
For example, use these commands for library checks:

```bash
cargo check -p <module-crate>
cargo test -p <module-crate> --lib
```

Reserve host builds for evidence that requires the host. Select the minimum
required features with `--no-default-features`. Owner tests and document
reviews do not require the server, UI builds or a workspace check.

## Transport Contract Checks

For a published schema or route change, include the following in the
appropriate host verification job. Export can compile the composed host.

```bash
node scripts/verify/export-reference-artifacts.mjs artifacts/reference
node scripts/verify/verify-reference-artifacts.mjs artifacts/reference
```

When only a static boundary changed, document why reference artifacts were not regenerated.

### API parity and cross-transport tests

Use the [owner contract](./module-backend-architecture.md#publishing-a-contract)
as the expected behavior. The unit of comparison is **one operation for one
audience in one supported composition**. Start with its real consumer. Name
the owning module, the exposing adapter if different, and the guarantees
shared by the selected entry points. Keep the executable cases with the
owner or the composing consumer that can exercise them.

#### Choose the comparison

1. Find each public entry point in the selected build. Check the router and
   method, the GraphQL root field and variables, and any applicable native
   or RPC binding. A manifest names potential surfaces. It cannot tell
   whether two operations mean the same thing.
2. Match the audience, data scope, command identity, read consistency and
   promised result. Document the shared subset and any intentional
   differences beside the owner contract. For example, a caller may receive
   an acknowledgement on write and need separate authority to read details.
3. For a single-interface operation, keep its contract tests and record the
   reason a comparison does not apply. Webhook delivery, binary downloads
   and a UI-only query can have different purposes. An absent **required**
   interface is a gap. Do not create an API to make a matrix symmetrical.
4. Keep the operation definition in one place. Derive reports from owner
   cases and observed bindings. Do not infer pairs by spelling or maintain
   a parallel production registry. A Leptos server function under
   `/api/fn/` has a different protocol from a module REST route.

#### Three independent checks

| Check | Setup | Required observation |
| --- | --- | --- |
| Contract | Send a real request through each applicable entry point. | Match the transport's own success and failure contract before extracting any common values. |
| Parity | Give each transport an independent fixture with equivalent initial facts and caller authority. | Compare **each** outcome with an independently specified expectation, then compare the shared results and effects. Two identical mistakes must fail. |
| Cross-transport | Use one store and the same resource. Write through A, observe through B, then reverse the roles from a known state. | Verify visibility, version, authority and effects after each step. Include same-command retry only if the owner shares replay identity. |

For REST verify the exact status, headers, media type, size limit and body
shape, including an intentionally empty response. Reject broken JSON on a
JSON path. For GraphQL verify the selected data, null versus missing fields,
error count, paths, typed extensions and permitted partial data. A successful
HTTP status alone says nothing about field errors. A direct schema execution
cannot prove HTTP headers, middleware or login.

Use [typed response checks](../../crates/utils/rustok-test-utils/docs/README.md#mounted-consumer-recipe).
Keep the request encoders independent of the production decoder. Compare
typed domain values after checking each wire format. For independent
fixtures verify generated IDs and timestamps against their own records and
expected bounds. On a shared store compare the exact persisted identities.
Never discard arbitrary differences, sort away ordering bugs or use a
response from one transport as the sole expected value for another.

#### Scenario matrix

Select the applicable rows for each operation. Explain exclusions in the
owner case. Use small fixtures that distinguish correct behavior from an
implementation accidentally returning a default.

| Dimension | Evidence to collect |
| --- | --- |
| Business result | Valid transition and forbidden transition, original acknowledgement and separately authorized read-back. |
| Data | IDs, relations, revision, units, currency and exact precision, timestamps, locale fallback, missing versus null and omitted versus cleared patch fields. |
| Validation | Missing, empty, malformed, boundary and excessive values. Compare where rejection occurs and which effects are forbidden. |
| Authority | Anonymous, permitted, insufficient and revoked callers, including revocation between write and retry. Check actual principal, delegation and audience. |
| Isolation | Second authorized project on the same database, foreign resource and relation, restricted channel, locale and cached reads. Check both disclosure and modification. |
| Errors | Map public codes to owner outcomes. Distinguish admission failure, hidden resource, durable rejection, conflict and uncertain completion. Check redaction and retry advice. |
| Transactions | Observe committed state from a fresh read. Inject failure inside the transaction and prove rollback of related data, balances, revisions, receipts and event writes as applicable. |
| Effects | Assert expected event type, count, subject, actor, scope and revision. Verify cache invalidation, search or downstream processing against their own guarantees. |
| Queries | Same supported filters, defaults, stable ordering including ties, empty results, page boundaries, total and cursor continuation. Compare logical results within the documented snapshot. |
| Replay | Same intent, changed input under the same key, stale revision with a fresh key, lost response, repeat after later changes and concurrent contenders. |

For write failures, check for unexpected changes even when both errors look
correct. A terminal refusal may record a rejection receipt where the owner
specifies it. A timeout alone cannot establish rollback. Reconcile with the
original command identity. Never retry an uncertain external effect through
another transport unless the owner explicitly supports that recovery.

Use distinct connections and a coordinated start on disposable PostgreSQL
for contention. Assert the allowed winner and loser outcomes and final
invariant regardless of ordering. Examples include one accepted revision
for two conflicting edits and one reservation for the last unit. Replaying
one identical command can acknowledge both requests with one effect.
SQLite and serial calls cannot prove these properties.

Check immediately consistent reads immediately. For asynchronous projections
name the source revision and wait up to a declared deadline for that revision.
Record timeout as failure. Separate the committed Outbox row, broker delivery,
consumer acknowledgement and projected result. A mock call proves only the
observed call. Use public ports or receipts for foreign owners.

#### Evidence and scope

Record revision, owner, operation, audience, transport pair and direction,
fixture and database, binding and authority source, exact command and case,
expected versus observed outcome and effects, and untested boundaries.
Keep secrets, identity tokens and raw customer payloads out of reports.
Include a negative control for the comparator, such as a deliberately wrong
version or duplicate event count. It must fail at the intended assertion.

Keep contract, parity and each applicable cross-transport direction separate.
Use **passed** for an executed matching case, **failed** for an observed
mismatch, **missing** for a required entry point or case, **unverified** for
unrun, ignored, filtered, blocked or stale evidence, and **not applicable**
only with an owner rationale. An empty selection never passes. Report the
denominator and exclusions before computing coverage. These are test results
and do not grant FFA or FBA readiness.

Start with the [Blog example](../../crates/modules/rustok-blog/docs/testing.md#rest-and-graphql-comparison).
Test project data isolation locally. Verify actual module grant withdrawal,
current session identity, unrelated work and the second project's continued
access at the [platform boundary](../../DECISIONS/2026-12-26-core-tenant-isolation.md#verification).
Keep installed-client, broker and independent service claims scoped to their
own runs. See the [acceptance checklist](../verification/platform-api-surfaces-verification-plan.md#operation-acceptance).

## FBA Evidence

Use the [FBA contract](./module-backend-architecture.md#fba-contracts) to name the
profile being verified. FBA statuses are `not_started`, `in_progress`,
`boundary_ready` and `transport_verified`; `parity_verified` is an FFA status.
The local owner plan and central readiness board must identify the scope and remaining
gates. Under the central 2026-07-13 policy, `boundary_ready` may have static evidence
without local Cargo execution. It is not runtime or whole-module remote certification.

| Evidence | What it can establish | What it does not establish |
|---|---|---|
| Source/registry checks | Metadata shape, selected source paths and expected policy markers. | Compilation, database effects or real provider invocation. |
| Compiled embedded cases | Actual owner behavior for executed operations and fixtures. | Network mapping or another process's lifecycle. |
| Loopback conformance | Embedded/remote contract comparison for tested RPCs, context, errors and failure cases. | Standalone production configuration, isolated storage or all mounted business paths. |
| Separate-process startup and probe | Provider readiness, authenticated tested RPCs and selected consumer startup. | Commerce checkout or AI business requests unless they were actually sent through that consumer. |
| Profile business/recovery tests | Executed mounted consumer paths and documented restart/failure/data behavior. | Unlisted capabilities, another revision or automatic whole-module readiness. |

Before `transport_verified`, execute the declared provider/consumer operations,
context/authorization/deadline/error cases and applicable failure/degraded behavior.
Whole-module isolated-service claims additionally require complete entrypoint/background/
lifecycle coverage, actual process and storage placement, migrations, event/outbox replay,
retry/restart, recovery and operational evidence. Do not replace those with a smoke marker.

Preserve historical attestations with their revision/date and limitations. Recompile and
rerun affected cases after contract changes; a past pass without current source identity
does not certify the current tree. A stale fixture is a defect even if its metadata gate
still passes. For owners adopting the [canonical ports layout](./module-backend-implementation.md#remote-fba-module-layout),
run the layout lint and inspect the resolved base and `grpc-client` Cargo graphs
separately with `cargo tree -p <owner-package>-ports --no-default-features -e normal,build`
and the same command with `--features grpc-client` for an RPC provider. Verify
that the graphs exclude owner runtimes, host runtimes and database drivers.
Compile the embedded owner and any claimed `service` target separately.
Run the same business contract cases through both modes when supported.
[Product](../../crates/modules/rustok-product/ports/Cargo.toml) and
[Media](../../crates/modules/rustok-media/ports/Cargo.toml) package their
gRPC adapters in `ports/`. Check the [owner layout and resolved client
graphs](../research/fluid-backend-architecture-unified-plan.md#contract-package-layout-checks)
separately. A feature excluded from the client can still affect layout lint.

Use module-local verifier scripts for source consistency and list their actual results.
The shared `verify:owner:fba-runtime-order` source check reads the provider
implementation from `in_process_provider_impl.source` in the owner registry.
Update that entry with source moves so the check follows the implementation.
For the existing Product read slice, the owner plan also lists conformance and process
capture commands. Runtime capture requires migrated databases, authenticated fixtures and
explicit operator configuration; do not manufacture a passing evidence packet.

No status is promoted merely because this documentation is clarified. See
[Product open results](../../crates/modules/rustok-product/docs/implementation-plan.md#open-results)
and the [central policy](../modules/registry.md#ffafba-readiness-board-module-owned-ui).

## External contract evidence

Use one independently developed package from a separate repository for one
[declared profile](../modules/module-authoring.md#select-an-extension-profile).
Start with a trusted native supplier for [Index M9.6](../../crates/modules/rustok-index/docs/implementation-plan.md#public-index-and-query-graph-contracts).
Its success covers only the tested native operations. Qualify a guest, a
remote provider and a UI contribution with separate runs when claimed.

1. Pin the package, contract inputs, platform revision, build features,
   grants, data and expected operations. Build the consumer independently
   with the documented dependencies. Inspect its dependency tree and
   compare the public schema, generated wire surface and behavior against
   the last supported release when one exists.
2. Start from a clean installation and record the change list. Permit
   selection inputs, approved package contents and generated composition.
   Require **zero** manual supplier-specific edits to shared libraries,
   permission enums, Events, Search, Index, host dispatch or Distribution.
   Report gaps even if a local patch makes the fixture pass.
3. Verify publication, origin and digest, required versions, trust review,
   installation, provider binding and activation. Try conflicting names,
   missing dependencies, disallowed cycles, a tampered package, ambiguous
   slots and unsupported operations. Reject before serving.
4. Drive a real caller through the same positive, empty, denied, bounded
   and failure cases as the built-in implementation. Include two tenants,
   disabled owners, a changed grant, deadline, concurrent retry and replay.
   Check actual data and effects. An error response alone cannot establish
   that a write did not commit.
5. Upgrade while work is pending. Stop admission, drain or fence requests,
   jobs and subscriptions, rotate credentials and revoke grants. Exercise
   restart and rollback or refusal. Remove the package, verify retained
   data and reject a different publisher attempting to reuse its storage.
6. Record commands, counts, failures, omissions, resource measurements
   and actual bindings in the owner plan. Require all mandatory cases run,
   zero unauthorized observations or effects and zero incompatible
   activations. A claim with missing evidence remains open.

For guests include denied host calls, invalid imports, loss of worker,
memory and time limits. For services include peer replacement and uncertain
commit. For UI exercise the actual route after revocation. See the
[platform scenarios](../research/fluid-backend-architecture-unified-plan.md#acceptance-scenarios).

## Documentation Checks

Before completing a backend documentation or contract change:

```bash
rg -n "rustok-web|rustok-runtime|rustok-fba|rustok-cli-core|Axum" docs apps crates -g "*.md"
```

Confirm that active docs point to the target architecture and describe only
current contracts.
