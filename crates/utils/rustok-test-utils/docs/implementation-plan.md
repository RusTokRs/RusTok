# rustok-test-utils implementation plan

## Start here

This work runs alongside [public contract migration](../../../../docs/roadmaps/platform-delivery.md#1-public-contracts-for-every-module).
The first deliverable is a strict response check that fails on malformed
JSON even when the status is correct. Build it with synthetic responses
inside this crate. Work on the [fixture safeguards](#fixture-safeguards)
before using shared databases or claiming rollback coverage.

Keep the first changes local to `rustok-test-utils`. Use the existing Blog
and Digital Keys tests as input. Coordinate consumer edits with their
owners once the helpers pass. Leave production ports, Doctor, product
builds and generator changes with their owners. No running platform,
broker, external credentials or PostgreSQL instance is needed to start.

## Current state

`rustok-test-utils` is the shared test-time composition crate. It provides
SQLite setup and transactions, validated isolated PostgreSQL database helpers
and schema assertions, event-bus/transport doubles, fixtures, identity
helpers, and common assertions. It is used by the server and multiple domain
modules and must remain confined to test dependencies; it owns no production
runtime or domain behavior.
The opt-in JWT module creates in-memory keyring fixtures. Auth owns
validation. [Translation](../src/translation.rs) already provides reusable
cursor replay and trimmed text boundary checks. Keep those checks with
their existing consumers.

Planning snapshot on 2026-12-23 at `1a419676bf`. Local Cargo metadata
listed 27 direct consumers, all dev dependencies. The [contract surface
test](../tests/contract_surface.rs) checks a plan marker and the [library
contract test](../src/contract_tests.rs) checks documentation headings.
Neither exercises a helper. Refresh this baseline in the execution
checkout and record test results there. The checkboxes below are open.

## Boundary

- Owner: platform testing foundation.
- Consumers use it only from test or dev dependencies. Production crates must
  not gain a `rustok-test-utils` dependency.
- `rustok-core`, `rustok-events`, and `rustok-api` contracts remain canonical;
  test utilities provide fixtures and doubles rather than replacement runtime
  semantics.
- Keep domain setup and decisions with the owner. Reuse the [existing
  dependencies](../Cargo.toml), including the test-only Outbox adapter.
  Keep new HTTP and GraphQL dependencies out of unrelated test builds.
  Prefer testing values supplied by the consumer before adding adapters.

## Next results

1. [x] **Lock the public mock and fixture contract.** Add executable
   tests through the crate's public imports. Preserve existing consumers.
   Cover [response failures](#acceptance-cases), identity, database
   isolation, event recording and time. Keep optional features isolated.
2. [x] **Prove the helpers in two consumers.** Follow the [adoption order](#adoption-order).
   Keep the same business assertions and run the existing tests before
   and after migration. Demonstrate a failure the original check missed.
   **Post-migration proof passed in both owners;** the maintainer explicitly
   deferred pre-migration runs, so historical baseline execution is not
   claimed. Before/after behavior is compared from source and the negative
   controls in the shared suite.
3. [x] **Publish the tested recipe.** Synchronize [CRATE_API.md](../CRATE_API.md),
   examples and owner evidence. Inventory actual server fixture callers
   before proposing replacements. Remove duplication only after equivalent
   coverage passes. The tested recipe and handoff link have been published;
   the original 25 direct pre-drop server sites were subsequently migrated.
   Remaining specialized fixtures and unexecuted owner gates are separate
   verification boundaries.

## Fixture safeguards

### Database isolation

- [x] **PostgreSQL ownership first.** [Name generation](../src/db.rs) initially used
  a truncated prefix, milliseconds and process ID, permitting collisions
  in one process. It now uses a fresh UUID suffix. A standalone local probe of those functions produced only
  four distinct names in 1,000 same-prefix calls. This demonstrates the
  naming risk without accessing PostgreSQL. Use a fresh unique suffix
  within 63 bytes and treat successful exclusive creation as ownership.
  A collision must fail or retry with a new name. Never drop a database
  to make room for a test.
- [x] Trace existing drop-before-create callers, including [product images](../../../../apps/server/tests/product_image_translation_target_postgres.rs)
  and [static settings](../../../../apps/server/tests/static_settings_translation_target_postgres.rs).
  Coordinate their migration with the owners. Test duplicate names, common
  long prefixes, invalid identifiers and URL query preservation locally.
  On an explicitly disposable PostgreSQL target, verify that a pre-existing
  sentinel survives a collision. Test cleanup after success, migration
  failure, panic and cancellation. Close connections, preserve both primary
  and cleanup failures and identify any resources left for recovery.
  Follow [fixture ownership](../../../../docs/standards/logic-hygiene-patterns.md#pattern-26-clean-up-only-created-fixtures-p-fixture-ownership).
- [x] **SQLite.** Plain setup currently allows five connections. Migrated
  setup allows one. Check schema visibility and isolation under concurrent
  use of both helpers. Cover migration errors and verify rollback from
  a subsequent read. Exercise a real awaited query in `with_test_transaction`.
  Revisit the ignored SQLite smoke test because the manifest enables the
  driver. Reconcile the single-connection claim in the API reference.

### Identity, time and effects

- [x] Verify [context helpers](../src/helpers.rs) against [Core authority](../../../libs/rustok-core/src/rbac.rs).
  `super_admin_context()` initially returned system authority without a
  user ID; it now creates an authenticated super-admin. Test an authenticated administrator, system, anonymous and
  service actors separately. Preserve explicit fixture IDs, distinguish
  permissions from service scopes and check revocation on a later request.
- [x] Cover [fixture defaults and overrides](../src/fixtures.rs), including
  linked IDs and deliberately invalid inputs. Document which builders only
  construct values. Keep domain validation in the owning module.
- [x] `wait_for` previously mixed `std::time::Instant` and Tokio sleeps.
  It now uses one Tokio time source for local deadlines. Exercise
  immediate success, zero timeout, the deadline boundary, expiry and
  cancellation under controlled time. Keep database time and lease tests
  on the real integration path.
- [x] Separate attempted publication, accepted publication, durable
  commit and delivery. [MockEventBus](../src/events.rs) records before
  forwarding. The mock transport counts both domain and contract events
  but `events_of_type` returns domain events only. Test both kinds, tenant
  filtering, per-stream ordering, clone visibility, clear and independent
  recorders. Document the difference between a shared clone and a fresh bus.
- [x] The [test fallback](../../../libs/rustok-core/src/events/transactional.rs)
  can publish to an in-memory recorder before commit. Use the real
  [transactional Outbox tests](../../../modules/rustok-outbox/tests/transactional_events_integration_test.rs)
  to prove commit and rollback. Verify rejection of a non-transactional
  transport separately with the fallback disabled. Never infer delivery
  or a committed business effect from a mock count.

## Mounted consumer tests

**Planned interface.** Let a module fixture supply its existing router,
schema, database and providers. Reuse test-scoped identity and event
[helpers](../src/lib.rs). Keep route registration, permissions and expected
domain outcomes in the consumer. A module name alone must never start the
full application or give a caller administrator rights.

The following illustrates the intended test syntax for two independent
Blog fixtures. The helper names are proposals. The [current tests](../../../modules/rustok-blog/tests/post_edit_transport.rs)
supply the actual request bodies and mutation.

```rust,ignore
let created = rest.as_actor(&editor).post_json("/api/blog/posts", payload).await?;
let post_id = created.assert_created().json::<Uuid>()?;

let result = schema.as_actor(&editor).graphql(create_post, variables).await?;
let other_id = result.assert_no_errors().data_at::<Uuid>("createPost")?;
```

### Acceptance cases

| Boundary | Positive check | Failure the helper must catch |
| --- | --- | --- |
| Request context | Scope actor, tenant, locale, channel and request identity to a single request. Include public and service callers. | A grant or tenant leaks into a parallel test or a later anonymous request. |
| HTTP | Check status, relevant headers, content type and bounded body against the declared format. Support scalar JSON, typed paths, empty responses and explicit text or binary contracts. | Wrong type, missing field, unexpected null, invalid JSON, oversized body or a body on an empty response passes on status alone. |
| GraphQL | Pass documents and variables to the selected schema. Check data paths, expected errors, codes and paths independently. Exercise the HTTP envelope through a mounted host when claimed. | HTTP 200 hides errors, partial data leaks a denied field or the resolver returns an unexpected error. Distinguish omitted values from null. |
| Persistence and events | Compare owner state before and after commit. Check required and forbidden events by type, tenant, identity, payload and count with the [existing transport](../src/events.rs). | Denial or rollback leaves a write or durable event. Replay creates an extra effect. Verify delivery separately from staging in Outbox. |
| External effects | Match expected calls and counts at explicit public ports. Assert queued work and completion separately. | An unexpected outbound request reaches a real provider or a missing expected call passes silently. |

For each negative control, deliberately corrupt one expectation and prove
the helper reports the operation, failed assertion and safe field path.
Exclude bodies, tokens, redeemable keys and personal data from diagnostics.
Use synthetic markers and inspect the failure text, including nested
decoding errors. Check the exact body limit and one byte over it, failures
while reading a body, arrays, missing paths and explicit null. Keep schema
execution distinct from HTTP authentication and middleware coverage.

### Adoption order

- [x] Apply the assertions to the [Blog edit tests](../../../modules/rustok-blog/docs/implementation-plan.md#api-test-reference).
  Prove that replacing the former `raw_body` fallback catches invalid JSON.
  Keep successful, denied and conflicting requests in the fixture.
- [x] Reuse the same helpers with the [Digital Keys service client](../../../modules/rustok-digital-key/docs/implementation-plan.md#invoice-api-tests).
  Verify the second module needs no Blog dependency or domain-specific
  branch in the shared crate.
- [x] Reject unexpected outbound calls in isolated tests. Scope doubles,
  recorded calls and controllable clocks to each test. Prove parallel
  isolation, retry deadlines and expiry without sleeping. Add mail, payment,
  storage, notification or AI doubles only at a demonstrated consumer port.
  Exercise timeout, cancellation and retry with one stable operation ID.
  Fail on an unmatched call before network access and on unused required
  expectations at teardown. State which clients the double intercepts.
- [x] Publish the proven recipe for [generated checks](../../../../xtask/docs/implementation-plan.md#generated-api-tests).
  Keep separate real PostgreSQL clock, locking, restart, delivery and
  explicitly configured external adapter checks.

## Execution evidence

Initial implementation based on main `7ff3260a70ffce8b0848e3ba86e6720a5c3439b4`:

- Added public transport-neutral response assertions and synthetic negative
  controls. No new HTTP or GraphQL dependencies. Stream collection is still the
  consumer's responsibility. Mounted and GraphQL adoption remains open.
- Added UUID-suffixed PostgreSQL names, aligned plain SQLite setup with migrated
  single-connection setup, and enabled the SQLite smoke test. Added local fixture
  contract tests; real PostgreSQL collision, cleanup, and rollback evidence is pending.
- Distinguished authenticated SuperAdmin from system authority; changed polling
  to Tokio time and a bounded remaining sleep. Authored paused-time tests
  for success, deadline, expiry, zero timeout and cancellation. Event tests
  remain open.
- A manifest scan with Python TOML parsing (including nested manifests and target
  dependencies) found 27 direct declarations, all dev dependencies. Cargo
  metadata and feature graph verification remain required.
- Cargo and rustfmt were not installed in the initial execution environment.
  Tests authored but not executed there; CI evidence must be recorded against
  the integrated revision before checking any acceptance item.

Second implementation pass (main base `e83f4ae82c28481c32df303af861403a5dfa63b5`):

- Authored serialized GraphQL response checks and partial-data negative controls
  without adding schema-engine dependencies. Invalid JSON pointers cannot pass
  absence checks. No mounted host coverage claimed.
- Transport recording retains full domain and contract envelopes and supports
  per-tenant filtering, canonical event names and independent stream snapshots.
  The mock bus now distinguishes attempts, accepted sends and subscriber receipt.
- Restored the plain SQLite fixture's existing multi-connection profile after
  tracing concurrent consumers. Both helpers have a unique shared-memory name;
  migrated fixtures retain one connection. Added migration-error, independent
  schema, explicit rollback and fixture/actor snapshot regressions.
- Maintainer direction: do not wait for main CI (new pushes cancel preceding
  runs); implement on main, then verify the integrated work on a separate
  development branch refreshed from main. All tests in this pass are authored,
  not executed. Leave acceptance boxes open until evidence exists.

Third implementation pass (main base `141908f553984f29d2f957eebabadabed13148fc`):

- Supervised exclusive PostgreSQL acquisition and cleanup implemented with
  registered primary and replica pools, cancellation, join failure, and separate
  typed work/cleanup errors. Unknown or failed creation never authorizes a drop.
- Migrated the two named Product image and Static Settings server fixture
  boundaries to the supervisor without changing owner business assertions.
  A source inventory found 27 server test files with direct drop-before-create
  sequences (including those two); the remaining 25 need owner-coordinated
  migration. This source inventory is not a proof of safe resource ownership.
- Authored ignored integration cases for a colliding sentinel, failure, panic,
  cancellation and successful cleanup. Requires an explicit disposable
  `RUSTOK_TEST_UTILS_POSTGRES_ADMIN_URL`; no server was contacted.
  Integration and cleanup-failure evidence are still pending.

Fourth implementation pass (main base `9cc06e1be1b9aeda1a5978fe9ca647d99c3ab271`):

- Authored an opt-in bounded Axum body collector with exact status, explicit
  JSON/text/empty contracts, header checks, and synthetic stream-failure and
  byte-limit controls. No schema-engine dependency.
- Blog's shared fixture no longer substitutes a raw body for invalid JSON.
  Creation, edit and widget callers use the collector; edit explicitly checks
  empty successful PUT responses, denied JSON and malformed-request text.
  Native GraphQL edit checks typed scalar data and rejection extensions.
- Digital Keys uses the same test-only feature, preserves receipt and grant
  assertions, and adds receipt and delivery replay checks without printing
  key material. No new production dependency or authentication claim.
- Replaced the shell dev-only scan with Cargo metadata checking workspace
  members, including nested, renamed and target-specific declarations.
  The lockfile dependency entries were updated for the added test-only feature.
- Per maintainer instruction, these changes are source-only; Rust checks,
  metadata guard, before/after consumer tests and all acceptance results
  await the separate development-branch verification. Scaffold generation
  remains with its owner.

Fifth implementation pass (main base `ffa88640f517fc64d54ba9b9b5672de786669a3c`):

- Added fixture-local typed call expectations with exact input matching,
  independent recorders, stable retry identity, and mandatory teardown
  accounting. The Digital Keys capture path exercises the actual Accounting
  published port with a synthetic timeout followed by replay. The port
  response is simulated; it is not evidence of an Accounting journal commit.
- Authored tenant isolation controls in the same database for Blog and Digital
  Keys; Blog additionally reads draft state and the edited owner state through
  its authorized REST entry point and checks denial after grants are removed.
- The port and mounted recipes are documented for scaffold ownership review.
  No generated code changed. The Outbox integration test already contains
  explicit commit, rollback and non-transactional transport rejection cases;
  run the latter without the test fallback feature and in its own invocation.
- No Rust tests or CI re-runs initiated in this pass, in line with the
  maintainer's instruction to verify later on a separate refreshed branch.
  Unfinished or unproven acceptance items remain open.

## Development branch verification

The maintainer requested subsequent work in a separate PR. Branch
`test-utils/verification-2026-12-24` starts from main
`1324891f6f3939b02a3592490b4c5e99a8ff73c7`. Reconcile later main changes
before integrating; never replace the branch history.

- Installed the repository-pinned Rust 1.100.1 toolchain for scoped checks.
- `cargo metadata --locked --no-deps --format-version 1` passed: 28
  declarations of this crate, all dev dependencies, including the new
  Digital Keys consumer. Normal and build feature graph evidence is still
  pending.
- Rustfmt applied to directly affected Rust sources and the same scoped
  `rustfmt --check` passed; `git diff --check` passed.
- On this branch, `cargo check --locked -p rustok-test-utils --all-targets
  --features axum,jwt` and the corresponding `--no-default-features` check
  passed with Rust 1.100.1. Both modes were checked again after hardening
  cancellation during primary connection and bounding the owned database drop.
- `cargo check --locked -p rustok-digital-key --tests` initially found a
  missing `to_bytes` import in the nested legacy matrix after migration of
  the parent bridge response collector. Restored the import at the actual
  consumer. Re-running the same command passed. No test execution claimed.
- Cargo tree verified that Blog and Digital Keys include test-utils only in
  their dev graphs, not normal/build graphs. Direct Axum, AWS-LC and PEM
  dependencies join test-utils only through the corresponding opt-in
  features; the isolated Outbox graph excludes test-transport-fallback.
- With explicit maintainer approval, added the [scoped CI workflow](../../../../.github/workflows/test-utils-contract.yml)
  on the PR: shared default/feature/doc/serial checks, Blog mounted edit,
  creation and widgets, one Digital Keys bridge test, independent Outbox
  rejection and a disposable PostgreSQL service for the three small fixture
  ownership tests. No full workspace or server-wide test invocation.
- Runtime test results must be recorded against the exact PR head before
  acceptance boxes can close. Integrate later main changes as a normal merge
  and rerun scoped verification on the resulting head.

### First scoped CI run on the development branch

[Run 51519398073](https://github.com/RusTokRs/RusTok/actions/runs/51519398073)
checked out exactly `3d46093b16dccd3a70f824b42516dbdb455bf390`. Four of the
five jobs passed; the Blog target failed compilation under `-Dwarnings`
before running tests.

- Shared default unit and public integration targets: **42 passed, zero
  ignored**. Serial isolation rerun: 19 passed. Doctests: 23 passed and three
  explicitly ignored examples (migrated setup, transaction and polling).
  JWT feature: 17 passed; opt-in Axum response tests: 7 passed.
  The dependency and formatting guards also passed.
- Digital Keys exact mounted bridge filter: one passed, 20 filtered out.
- Outbox without test transport fallback: seven transactional tests passed.
  The separate exact rejection case ran and passed (six filtered out).
- Job-local disposable PostgreSQL: all three collision, failure/panic and
  cancellation scenarios passed, zero ignored.
- Blog: `postgres_database_url` was declared in the common support module
  even in the SQLite/native-schema-only edit test target. Moved the URL
  helper unchanged to a dedicated support module and import it only from
  the ten integration targets that use it. No warning suppression or
  environment fallback was added. Rerun on the next PR head is required.

This evidence applies to the checked-out SHA, not to subsequent branch
commits. A fresh scoped run after integration of the current main and the
Blog correction is required before closing the PR verification gates.

### Second scoped CI run on the development branch

[Run 51524362235](https://github.com/RusTokRs/RusTok/actions/runs/51524362235)
checked out exactly `727ae2895cec8530562c50bb04926ee65156e594`. The shared,
Digital Keys, Outbox and disposable PostgreSQL jobs passed again with
the same executed counts and explicitly ignored/filtered cases as the
first run. Blog compiled successfully. Its creation target ran four
cases: two passed, one failed, and the explicitly opt-in PostgreSQL case
was ignored. Subsequent Blog targets were not executed after that failure.

The failure was an incorrect exact HTTP expectation introduced when
the previous broad server-error assertion was migrated: the missing
Channel write provider is a canonical `ExternalService` error (503),
not an internal 500. The corrected owner test checks 503 and the exact
`blog.channel_write_provider_unavailable` error code. The shared response
diagnostic now includes the expected and actual status numbers without
including response bodies or headers; both value and mounted adapter
negative controls cover redaction.

The next pass also converts the three explicitly ignored helper doc examples
(migration setup, borrowed transaction, and controlled-time polling) to
runnable synthetic examples. Their execution remains unverified until the
next scoped run. The scaffold recipe uses verified public helpers rather
than proposed fluent fixture syntax.

### Third scoped CI run: the shared and mounted recipes passed

[Run 51527714532](https://github.com/RusTokRs/RusTok/actions/runs/51527714532)
checked out exactly `b2bda88352ebe517b8cbf88b6b73d61db67dadaa` and passed
all five scoped jobs:

| Check | Executed result |
| --- | --- |
| Shared default unit/public contracts | 42 passed; zero failed or ignored |
| Serial fixture/call/event isolation rerun | 19 passed; zero ignored |
| Shared doctests | 26 passed; zero ignored (all three repaired examples ran) |
| JWT opt-in library | 17 passed; zero ignored |
| Axum opt-in bounded response | 7 passed; zero ignored |
| Blog creation, edit and widgets | 3 + 2 + 4 passed; two owner PostgreSQL cases explicitly ignored |
| Digital Keys exact mounted bridge | 1 passed, 20 intentionally filtered out |
| Outbox, no fallback feature | 7 passed; separate exact rejection rerun 1 passed, 6 filtered out |
| Disposable PostgreSQL fixture ownership | 3 passed; zero ignored |

The actual first and second Blog failures and fixes are recorded above.
The third-run runtime and scoped checks substantiate the checked fixture,
time, mock and owner-adoption items. This is not a pre-migration baseline
run or a claim about the whole platform. The separate automatic
[Settings PostgreSQL job](https://github.com/RusTokRs/RusTok/actions/runs/51527714414)
checked out the same SHA and passed both locale-fence and multi-replica
translation/replay cases. The Product image owner case and the two ignored
Blog PostgreSQL cases still need their dedicated owner verification.

The remaining automatic broad gates were not manually initiated. On the
same PR revision, Repository Hardening reported reference-rule violations
in Blog production `integrations/reaction_subject.rs`; Ecommerce Hardening
reported a storefront error-envelope mismatch and an unused import in
Commerce production GraphQL; Browser E2E had nine Next.js storefront
smoke failures. These files are outside the test-utils PR diff and the
results are not attributed to the scoped fixtures. They remain owner issues;
the scoped green result is not a statement that all PR checks passed.

### Remaining server fixture ownership migration

The direct pre-drop-before-exclusive-create inventory was refreshed on
`b2bda88`: 25 server test files remain. The initial two migrated examples
are Product image and Static Settings; only Settings has owner evidence
above. Names below are relative to `apps/server/tests/`:

- Single-contract translation families (20):
  `alloy_script_presentation_translation_target_postgres.rs`,
  `commerce_collection_translation_target_postgres.rs`,
  `flex_schema_translation_target_postgres.rs`,
  `flex_standalone_translation_policy_rbac_postgres.rs`,
  `flex_standalone_translation_target_postgres.rs`,
  `fulfillment_shipping_option_translation_target_postgres.rs`,
  `inventory_stock_location_translation_target_postgres.rs`,
  `marketplace_seller_translation_target_postgres.rs`,
  `oauth_app_translation_target_postgres.rs`,
  `pricing_price_list_translation_target_postgres.rs`,
  `product_attribute_schema_translation_target_postgres.rs`,
  `product_attribute_translation_target_postgres.rs`,
  `product_attribute_value_translation_target_postgres.rs`,
  `product_category_form_translation_target_postgres.rs`,
  `product_product_translation_target_postgres.rs`,
  `product_variant_translation_target_postgres.rs`,
  `region_translation_target_postgres.rs`,
  `seo_translation_target_postgres.rs`,
  `taxonomy_category_flex_translation_policy_rbac_postgres.rs`,
  `taxonomy_category_flex_translation_target_postgres.rs`.
- Cross-process/concurrency owners (5):
  `blog_comments_schedule_audit_postgres.rs`,
  `blog_comments_schedule_audit_postgres_faults.rs`,
  `rbac_postgres_concurrency.rs`,
  `rbac_two_process_durable_recovery.rs`,
  `rbac_two_process_redis_restart.rs`.

Inventory method: trace a direct `drop_postgres_database_if_exists(...).await?;`
then `create_postgres_database(...).await?;` in Rust under the server test
directory. This finds the exact direct sequence and is not an exhaustive
proof of all resource ownership paths. Migrate single-contract families in
owner batches using the tested owned fixture, then address cross-process
cases separately (child-process completion/cancellation, previously
registered pools and real recovery must remain intact). Never pre-drop a
collision. Keep the owner-specific PostgreSQL commands and record equivalent
coverage before removing their original fixture setup. Do not run the broad
server suite as part of shared-crate verification.

A follow-up synthetic unit test covers retaining the primary and multiple
cleanup failures together and redacting default fixture-error diagnostics.
It is source-only until the next scoped run.

### Direct subprocess ownership follow-up

The three remaining cross-process consumers require explicit process ownership,
not merely a database URL. The fixture now registers direct child processes
synchronously at spawn; cancelling a borrowed wait or consuming output wait
does not relinquish the process. After joining/cancelling work, the supervisor
terminates and reaps children before pools and database cleanup. Uncertain
reaping reports a typed cleanup failure and retains the database. Detached
descendants remain unsupported; owner-specific in-process tasks must be scoped
and joined separately.

Authored Unix small tests exercise output collection, cancellation, handle drop
and intentional service restart, plus the disposable PostgreSQL cancellation
case now includes a real registered sleeping child. Runtime evidence and the
three owner migrations remain pending.

### Multi-database fixture follow-up

Independent Product/Channel service evidence uses two separate owned databases,
and Product/Channel/HTTP host chains use three. Nested independent supervisors
can clean one database while another worker is still shutting down. The same
fixture supervisor now accepts a nonempty fixed-size group of distinct names,
acquires each exclusively, and registers all pools and direct children under
one worker. On partial acquisition failure only confirmed CREATEs are dropped;
uncertain child termination retains all confirmed databases. Named cleanup
errors retain exact ownership information and default diagnostics redact payloads.

Authored tests cover invalid group admission and safe diagnostics; the existing
disposable PostgreSQL job expands from three to six cases, including partial
acquisition with a surviving foreign sentinel, ordered group success, and group
cancellation with real registered children. Product/Channel owner adoption and runtime evidence remain
pending.

## Integrated verification and remaining owner gates (2026-12-24)

All fourteen original PRs have been resolved: eleven superseded tips remain
ancestors of the three integrated PRs. No pre-migration baseline or broad
workspace pass is claimed.

| Integration | Exact verified head | Executed scoped evidence |
| --- | --- | --- |
| [#4941](https://github.com/RusTokRs/RusTok/pull/4941), merge `fa22995bc11a` | `7ceecc7d31e0cf4e3eef9811cda773687677bd54` | [Run 51571257443](https://github.com/RusTokRs/RusTok/actions/runs/51571257443): 51 default, 19 serial repeat, 26 doc, 26 JWT, seven Axum, nine Blog (two PostgreSQL-only skips), one Digital Keys, seven Outbox plus one exact rejection, six real disposable PostgreSQL tests. |
| [#4942](https://github.com/RusTokRs/RusTok/pull/4942), merge `330014c7e843` | `fa9ffbc2de515f78d969c7c3d46d6e12c57da21e` | [Test utilities 51578048581](https://github.com/RusTokRs/RusTok/actions/runs/51578048581): all six jobs, including two real Blog owner PostgreSQL tests; [Product PG 51578048562](https://github.com/RusTokRs/RusTok/actions/runs/51578048562): 15 actual cases (one observation, seven facet, seven migration; million-row scale excluded), standalone Channel convergence type-check; [Product attached 51578048588](https://github.com/RusTokRs/RusTok/actions/runs/51578048588): five SQLite, two real PostgreSQL tests. RBAC source contract passed, heavy runtime intentionally skipped. |
| [#4939](https://github.com/RusTokRs/RusTok/pull/4939), maintainer merge `a6f7e2c7946e` | `871df28cf0bf1613dfef13ee9efb38730ac5285b` | [CAT-34 51583771077](https://github.com/RusTokRs/RusTok/actions/runs/51583771077): one actual PostgreSQL test, no skips, including foreign sentinel SQLSTATE 42P04, migration up/down/up, retained SQL cycle rejection and rollback, Product formatting and compilation. CAT-32's stale source guard and unrelated workspace formatting remained separate failures. |

The original 25 remaining direct pre-drop server sites were migrated in
#4942; #4939 additionally protected the CAT-34 named lifecycle. The six
shared PostgreSQL regressions include collision/partial acquisition, panic
and cancellation, group success and registered subprocess cleanup. Remaining
heavy owner suites (server, Redis, Iggy, million-row scale and external
adapters) stay with the maintainer, including any unexecuted owner-specific
equivalence gates. Historical baseline execution was expressly deferred;
source comparison and negative controls are not a substitute for execution.

A fresh inventory on main `0b657bdfffbc0dbf39856fc7090169451639b1b5` found a
direct pre-drop in the CLI RBAC live-repair harness beyond the original
server scope. The follow-up replaces its implicit localhost fallback and
pre-drop with explicit disposable admission and the shared supervisor,
including direct observer/CLI process registration. The source guard now
requires these ownership paths. The live RBAC runtime command remains
maintainer evidence. Other manual lifecycle paths remain candidates for
owner-coordinated review; notably Outbox's external Iggy relay fixture
has unconditional cleanup even if exclusive creation fails. It must not
depend on test-utils directly: test-utils already depends on Outbox with
the test transport fallback, and adding the inverse would contaminate the
independent no-fallback proof. Treat that as a separate owner boundary
rather than claiming a global ownership audit. The Outbox follow-up now owns
exclusive database acquisition in its independent relay harness, with private
credential-file ownership, cancellation/panic-aware work and cleanup, and
typed primary/cleanup outcomes. Five synthetic regressions run in the
no-fallback transactional target, and scoped CI type-checks the service
fixture without invoking the external broker. Real relay runtime remains open.


A further owner adoption migrates the standalone Product/Channel/HTTP-host
Index chain to the tested three-database supervisor. All four direct service
processes (Channel, Product, HTTP host, Outbox relay) are registered before
readiness polling. A shared `PostgresChild::try_wait` probe and focused
synthetic child regression preserve liveness checks and cached exit status
without transferring ownership. No external broker or full host execution
is claimed; the existing manual command remains the gate.

On exact PR #4943 head `0c595c917c5a90f869fbb0ce1046bc2b41f8828b`,
[Test utilities 51595245496](https://github.com/RusTokRs/RusTok/actions/runs/51595245496)
passed all six jobs, including 52 default tests, 27 JWT tests, six real
disposable PostgreSQL ownership cases, 12 independent Outbox tests (five new
ownership regressions) and the exact no-fallback rejection; the standalone
Outbox service fixture type-check and both feature graph guards passed.
[Product PostgreSQL 51595245494](https://github.com/RusTokRs/RusTok/actions/runs/51595245494)
passed 15 actual owner cases and standalone type-check. Full external relay,
host, RBAC and scale runtime remain maintainer evidence.

The same PR also adopts the shared supervisor for Taxonomy's isolated
late-commit journal regression and updates its source-verifier assertions
from the retired UUID cursor and runtime migration adapter to the current
tenant-position journal and schema-only owner source. The canonical server
CAS/cursor tests are kept separate; historical runtime evidence fingerprints
are not rewritten. A focused job-local PostgreSQL invocation is added for
the isolated late-commit case. Exact-head [run 51598283650](https://github.com/RusTokRs/RusTok/actions/runs/51598283650)
on `269f261b4bfbf901453f61072943859e7385fc5d` passed all six scoped jobs,
including the actual Taxonomy late-commit case (one passed, no ignored, two
filtered) and all six shared disposable PostgreSQL ownership tests.
Both Taxonomy PostgreSQL source contracts passed; their historical full owner
runtime fingerprints remain stale until a fresh manual/scheduled run.

The CAT-4 host attached-Flex fixture now uses exclusive supervised ownership
and the selected canonical server migrator rather than partial table probes
or handwritten prerequisite storage. Its existing localization, wrong-kind,
cross-tenant denial and Category hard-delete cleanup assertions are retained.
The CAT-4 source guard now requires the transaction-bound owner cleanup
ordering, current governed host admission, and canonical fixture migrations;
the historical manual/scheduled host runtime remains maintainer evidence.


Exact [CAT-4 source run 51601291935](https://github.com/RusTokRs/RusTok/actions/runs/51601291935)
and [Rust Formatting 51601291864](https://github.com/RusTokRs/RusTok/actions/runs/51601291864)
passed on `e816959fcc98738e02d1d89a872d55fa746917c4`, as did all six
[Test utilities jobs](https://github.com/RusTokRs/RusTok/actions/runs/51601291934)
and both Product owner workflows. Nineteen of twenty workflows passed;
Migration Compatibility passed preflight, append-only, fresh incremental,
apply-all and preserved N-1 upgrade. Its latest rollback failed on unchanged
registry migration 000351's intentional refusal to discard command receipt
evidence. Resolving that mismatch requires an approved migration-harness
contract change, not deleting receipts or changing published owner migrations.

Channel adopts exclusive supervisor ownership for four lifecycle databases
and its standalone Index identity database. Every spawned lock contender uses
an abort-on-drop JoinSet; the service process is registered before readiness
polling and reaped before database cleanup. Scope, historical migration
boundary and business assertions are retained. The existing scoped CI now
executes a synthetic task cancellation regression and three exact real
PostgreSQL cases (historical rollback, consumer write fence, translation),
plus the SQLite translation case and standalone compile-only check. Full
combined lifecycle and live service evidence remain manual. Fresh CI pending.

Blog's remaining seven manual database-cleanup calls across six files are replaced by
supervised ownership (thirteen actual owner scenarios across integration and
library tests). Registered `connect_single_session` supports connection-local
application-name/PID lock witnesses with one physical session and bounded
timeouts, without an arbitrary database URL. Its real fixture tests check
session identity and retained pool closure after cancellation. Blog lock
contenders use abort-on-drop JoinSets; competing edits retain each writer's
identity regardless of join order. The existing CI runs the eleven ignored
integration cases and two exact library cases, with strict count assertions.
New revision CI pending.

Exact [Channel run 51608902208](https://github.com/RusTokRs/RusTok/actions/runs/51608902208)
on `93a2b9be0e57fc921b494f95233f8ea4278bcbe7` passed all six utility jobs:
one cancellation regression, three real Channel PostgreSQL cases, one
SQLite translation case, and standalone compile passed. On `3f5a4b6e`,
the next CI passed five scoped jobs including the same Channel/Taxonomy
and shared single-session PostgreSQL witnesses; Blog's extended job
exposed a stale test using the production fail-closed Noop Category cleanup
as success. Four of five database profiles and explicit admission passed.
The test now requires Noop rejection, writes/deletes a test-only attached
witness inside the actual callback transaction, checks rollback and foreign
tenant isolation, and preserves the original Blog membership assertions.
Full extended Blog CI rerun pending.

Region's remaining manual database cleanup and Pricing's two standalone
storefront scopes use the shared supervisor. Pricing registers all three
direct child launches and socket/SQL lock tasks; explicit outage termination
is preserved. Scoped CI executes one real Region PostgreSQL scenario and
type-checks the Pricing service harness; full Product/Pricing process
runtime remains maintainer work.

On exact `f67291d1b310af185f94fa42cdfa8b0c4c1393fe`,
[Blog owner PostgreSQL CI 51612555691](https://github.com/RusTokRs/RusTok/actions/runs/51612555691)
passed all eleven integration cases, prior two owner cases, explicit admission
and localized filter library case. The scheduler filter matched zero tests
because its module is runtime-gated; the workflow now selects the `runtime`
feature and retains strict one-test count verification. No unexecuted scheduler
case is claimed passed. Workspace formatting drift from main is corrected
with the pinned toolchain, without changing behavior.

Distribution's independent display-tag federation and Variant replay now use
grouped exclusive Product and Index database ownership. Federation retains
independent one-session pools and an abort-on-drop in-process gRPC task;
replay registers the standalone Product child before readiness. The scoped
CI runs one exact real PostgreSQL federation case and compiles the external
replay harness without launching its binary. Fresh CI pending.

Inventory's combined baseline-to-Index channel projection fixture now
acquires the source and destination databases under one exclusive group,
retains the source's generated schema and registered single-session pools
for lock contenders, and does not manually delete either database.
The isolated migration writer retry test also adopts exclusive ownership
without changing StepRunner's independent advisory-lock session or
published migration/rollback policy. Scoped CI adds its exact PostgreSQL
case without full composition and compiles the Inventory lifecycle library
harness without running the heavy scenario. The existing Inventory source
guard currently reports identical preexisting host-authority and historical
fingerprint drift before/after this change; no historical evidence is rewritten.
The i18n source guard now follows the canonical Tenant portable ports package
and requires an exact read-only locale method plus native reexport. Both
i18n/Fly source verifiers and three negative controls passed.

Exact [Blog run 51615844772](https://github.com/RusTokRs/RusTok/actions/runs/51615844772)
on `9c2b3be913f9dc14d2bbf9aaafe52f256bce3262` passed all thirteen new actual
PostgreSQL owner cases, including one scheduled cursor CAS with runtime
feature (zero ignored, 256 filtered), prior two owner cases and explicit
admission. The previous zero-match issue is resolved.

The remaining manual two-store Commerce/Index comparison now uses one
exclusive group; registered one-session pools preserve generated Index
schema and application-name witnesses, and Marketplace lock contenders
use registered owner pools. The schema-only tests can still operate against
their explicitly supplied external database without granting ownership.
Distribution's small federation test and compile-only targets now sit in
a separate job of the same scoped workflow to prevent a slow compilation
from blocking shared ownership, Taxonomy, Channel, Region and migration
writer verification. The full Commerce/Index comparison remains manual. The linked-target
source guard currently rejects an existing bare task spawn in an unrelated
scenario; identical diagnostics were verified before and after this change.
Remaining raw PostgreSQL cleanup calls are in server SMTP acceptance,
server browser pilot, installer native/controller tests, and Product Flex
projection with optional mounted browser descendants. These need explicit
child/runtime lifetime contracts; they are not evidence of completed adoption.

Product/Flex projection's independent stores now use grouped exclusive
ownership; register the two consecutive Product launches, optional Taxonomy
and mounted HTTP host before readiness probing, and abort the embedded Flex
gRPC task on unwind. The optional browser/probe subprocess path has a trusted
completion contract: the supervisor reaps its direct child, but retains both
databases unless a successful exit and mounted transport/trace evidence
explicitly confirm descendant settlement. This is fail-safe retention, not
a claim to kill unknown grandchildren. Captured stdout/stderr are bounded
per stream. New regressions exercise overflow, missing/confirmed completion
and retention of both actually acquired PostgreSQL databases, followed by
explicit synthetic-fixture-only cleanup. Existing scoped CI now verifies
seven real PostgreSQL ownership cases; existing Product Flex workflow runs
its owner service case. Heavy mounted browser runtime remains manual. The preexisting storefront
parity source verifier currently rejects an unchanged catalog query marker;
the Product refresh source verifier passes. No source evidence is falsified.

Exact [Test utilities 51615844772](https://github.com/RusTokRs/RusTok/actions/runs/51615844772)
on `9c2b3be913f9dc14d2bbf9aaafe52f256bce3262` passed all six jobs including
the actual separate Product/Index federation case (one passed, zero ignored,
106 filtered). The previously recorded Blog scheduler, Region, Pricing,
Channel, Taxonomy and shared ownership checks all passed on that head.

Installer signed-base and prepared-Core fixtures now use exclusive single or
group database ownership. Archive, restore, direct controller and stock CLI
processes are registered, with bounded capture and existing deadline/denial
assertions. Native readiness/managed agent work has an explicit opaque
completion obligation: if graceful owner drain or successful fixture
settlement cannot be confirmed after failure, timeout or cancellation,
the databases are retained rather than deleted. The controller's local
gRPC task is abort-on-drop. The externally supplied managed Core pilot
remains borrowed, never dropped by this fixture. Synthetic external
completion and real group retention regressions extend the supervisor
contract; the existing scoped workflow has a separate compile-only
Installer target, not live native/TLS/backup/restore evidence.

Exact [Product Flex owner workflow 51620816507](https://github.com/RusTokRs/RusTok/actions/runs/51620816507)
on `9dc3f3a23bc0d6696055d87eced3e03d6c98c36b` passed 334 unit tests
(two explicit ignores), one SQLite and one actual standalone PostgreSQL
service case (zero ignored, one filtered). The [disposable PostgreSQL job
51620816301](https://github.com/RusTokRs/RusTok/actions/runs/51620816301)
passed all seven real ownership tests including retained group evidence,
actual migration writer retry, Taxonomy, Channel and Region cases plus
Pricing type-check. Optional mounted host/browser remains manual.

The remaining server-owned direct database scopes now use exclusive
supervision: Product Search pilot host and recovery-email acceptance.
The host registers its interactive Next browser child before exposing
its stdin/stdout, checks successful browser and HTTP-listener completion,
and requires runtime drain confirmation. Recovery email preserves the
externally prepared database branch as borrowed (no migration/drop);
the owned branch registers primary/reader pools, direct SMTP loss child
and opaque runtime completion. A cancellation or failed drain cannot
authorize deleting the owned DB. These sources are not claimed server
compile/runtime evidence; heavy server and SMTP/Next verification remain
maintainer-owned (server can compile the host integration target with
`cargo check --locked -p rustok-server --features mod-commerce,embed-storefront --test product_search_pilot_host_postgres`; the SMTP cases are server library acceptance tests). A new interactive child regression covers pipe ownership.
All remaining raw `drop_postgres_database_if_exists` calls in Rust are
the shared helper/supervisor and deliberate exact-confirmed synthetic
retention cleanup. The i18n key inventory flagged two stale legacy
Channel admin interpolation entries already removed by the owner; only
those obsolete baseline entries are removed.


Exact [Test utilities 51620816301](https://github.com/RusTokRs/RusTok/actions/runs/51620816301)
on `9dc3f3a23bc0d6696055d87eced3e03d6c98c36b` subsequently completed all seven
jobs. The independent Distribution job ran the actual separate Product/Index
federation case (one passed, zero ignored, 106 filtered), compiled the
Inventory/Index lifecycle and type-checked the feature-complete Commerce/Index
comparison. Blog passed the prior two owner cases, explicit admission and
all thirteen extended cases (including the runtime-gated scheduler).
No heavy external runtime is implied by the compile-only checks.

On exact `6631d2363685efb088e88f5f8832b842aedf1cfb`,
[disposable PostgreSQL job 159566737856](https://github.com/RusTokRs/RusTok/actions/runs/51623879796/job/159566737856)
passed all seven ownership cases again, Taxonomy, Channel (three PostgreSQL,
one cancellation and one SQLite), Region, Pricing type-check and the real
migration writer retry. The Installer compile-only job reached the intended
integration target and reported E0505 for the prepared Core restore name
captured while the group acquisition borrows it. Build the evidence string
before registering the callback; no change to the actual restore, ownership
or authorization assertions. Rerun the same compile-only job to confirm.
The UI inventory passed (4151 references; zero uncataloged), but a later
data-table negative control mutated an obsolete exact sequence in the Workflow
manifest. It now removes each of the three adapter forwards independently
and requires an actual mutation and exact diagnostic. All fifteen local
source tests and the unmodified source rule pass, as does pinned rustfmt for
the independent Content demo test formatting drift.

The remaining direct SQL inventory is distinct from the completed migration
of raw helper call sites. Native Modules rollout and rollback rehearsal
fixtures create their own UUID databases before dropping them; those still
need an owner-aware process/drain and cleanup review. Migration observation
fixtures use explicit `TEMPLATE template0`; the two-store observation probe
currently attempts cleanup for both requested names even on partial creation
failure. Its exclusive acquisition evidence needs repair without changing
migration comparison semantics or the protected migration harness. Specialized
migration roles/templates and deliberately retained owner databases remain
separate verification boundaries. Do not claim that every test-owned
PostgreSQL database has adopted the supervisor merely from a helper call scan.

The two-store migration observation regression now acquires both pristine
`template0` databases through the same group supervisor via the fixed
`with_postgres_databases_from_template0` entrypoint. The original observer,
comparison, change/restore cases and published migrations remain unchanged.
Each bounded owner observation registers an opaque completion obligation:
successful observation proves settlement; an unresolved pg_dump or reader
failure retains the acquired group for recovery. A new actual PostgreSQL
regression requires partial acquisition to remove only its first database
while retaining a foreign sentinel, then proves both template0 acquisitions
are independent and are cleaned after success. Scoped CI requires eight
actual ownership cases and the existing real PostgreSQL 16/pg_dump
observation regression. Both historical owner source guards now require the
same exclusive acquisition call with the explicit template policy.
The protected migration infrastructure files are unchanged. Modules native
rollout/rehearsal remain a separate owner-process lifetime review.

The branch synchronized main `354536d3f7af4642101e76ae3ab4e23762dc9f72`
after broad CI (Doctor, dependency advisory, Product Flex, Starter and server)
on `274fea8a` failed before testing because Cargo refused the stale workspace
lock with `--locked`. Pinned Cargo resolution reproduced the lock error
after the merge and refreshed only missing dependency edges for the current
Accounting ports and Marketplace Balance manifests; no package versions
changed. Cargo metadata enumerates 281 packages, including 28 direct
test-utils uses, all dev-only. Pinned formatting, both owner source guards,
the data-table source suite (15 of 15) and strict i18n inventory passed locally.
New scoped CI must prove the template0 cases and all compilation again.

Exact `7cd96a517dbd633dc638387d0eb6019d35d1b190`
passed Doctor, Dependency Advisory Reachability, Rust Formatting, Product
PostgreSQL/Flex/owner contracts, and server runtime regression workflows.
UI i18n inventory and fifteen data-table tests passed, but the later
[design-system adoption ratchet](https://github.com/RusTokRs/RusTok/actions/runs/51627379530/job/159577940244)
reported one extra native Admin raw control, three extra Forum raw controls
and missing Automation admin registration. The Installer refresh and six
Forum reply moderation actions now use the shared Button without altering
their handlers, status gating or identifiers. The affected ratchet entries
only preserve or lower raw controls (Admin 117, Forum 79 to 76);
Automation has zero raw controls, zero SVG and one design-system import.
No baseline exemption was added. The Forum boundary negative control
now expects the current exact stale-placement diagnosis, rather than the
obsolete wording. Local source gates pass; owner runtime and full CI await
the new revision.

Exact `7cd96a517dbd633dc638387d0eb6019d35d1b190`
[disposable PostgreSQL job 159581642706](https://github.com/RusTokRs/RusTok/actions/runs/51627379652/job/159581642706)
ran all eight actual ownership tests (zero ignored/failed), including the
template0 foreign sentinel; Taxonomy, Channel, Region, Pricing type-check
and the real migration writer retry also passed. The final observation
step failed before running its test because the GitHub runner did not
have `/usr/lib/postgresql/16/bin/pg_dump`. The targeted job now uses the
matching PostgreSQL 16 client from its already running, disposable service
container. The generated owner-only wrapper forwards the exact libpq
environment names, not their values in process arguments, preserves the
snapshot arguments, and verifies the client major version. A synthetic
wrapper test with cleared environment and space-bearing test credentials
passed locally; actual PostgreSQL observation evidence still requires CI.

Exact `78e72f947e3005def97b8a31457751d782e6ea5f`
[UI job 159586546238](https://github.com/RusTokRs/RusTok/actions/runs/51629948838/job/159586546238)
passed the design-system ratchet and then failed an obsolete physical-left
class marker in the Forum storefront CSP guard. The owner already uses
logical `start-0` for RTL/LTR parity. Require the three current logical
class paths and forbid the previous physical-left marker; do not add any
inline-style exception or change the policy. The actual CSP source scan is
green (zero sites/zero registered files); two synthetic negatives rejected
both physical-left placement and inline style. Downstream Tailwind source
coverage and all five source tests also passed locally. Full consumer
integration and converted package compilation remain CI evidence.

Modules database-only native drain scenarios now acquire one exclusively owned
database per case. Preserve the original schema and its registered single-session
search_path, and retain the public migration journal in the active-worker case.
The same shared supervisor closes pools and cleans confirmed databases on
success, panic or cancellation. Modules uses the existing test-utils path
with defaults disabled: the existing mock compatibility fallback is now an
explicit default feature, preserving current consumers while permitting this
owner to reject unsupported transactional transports. CI checks the Modules
feature graph and executes one exact test covering the maintenance-window and
active-worker database-only scenarios, without native binaries; a shared
synthetic event test separately proves strict and opt-in feature behavior.
Pinned Cargo metadata confirms this new dependency is dev-only with defaults
disabled. The locked inverse feature graphs for Modules, Outbox and the
strict test-utils profile omit the core fallback; the explicit opt-in profile
resolves the core fallback through Outbox. Formatting and diff review passed.
Stock successor boot and rollback rehearsal remain distinct external process
ownership work, not covered by this database-only step.

On exact `cabe1b5751d1813b58e39832ce145c6bbf41f3b0`, the UI workflow
passed the CSP and Tailwind checks, then the Notifications storefront
source test rejected the line-wrapped auth/nonce predicate. The actual
open and pagination callbacks also validate the exact expanded group.
The source test now normalizes whitespace and verifies each complete
auth, nonce and group fence before its own post-await state publication.
The separate navigation fence remains unchanged. No owner UI/runtime
semantics were modified; rerun the existing Consumer integration test.


### Native stock boot / rehearsal ownership group

PR #4943 was integrated into main. Its exact 09bdf9c scoped run
[51639268995](https://github.com/RusTokRs/RusTok/actions/runs/51639268995)
completed all eight jobs, including the actual migration observation using
PostgreSQL 16.16, the two native drain database-only cases and strict/opt-in
event fallback profiles. Forum WASM and UI I18n also passed; the published
migration rollback refusal is a distinct protected owner contract.

The opt-in stock successor fixture now acquires the primary database plus
only the required update rehearsal, and a distinct recovery rehearsal when
Recovery CLI is enabled, as a single exclusive ownership group. All acquired
stores precede native launch; the owner continues to exercise its actual
maintenance, incompatible journal denial, recovery and account assertions.
The backup and restore client processes and controller are registered with
the group; explicit controller termination preserves the previous lifetime.
Native managed processes retain their owner-specific drain and wait evidence,
with an opaque completion obligation before the first native launch; failure
or cancellation before that settlement retains the group rather than deleting
a database underneath a potentially live native process. No raw database
CREATE/DROP remains in these two stock paths. The rehearsal stores remain
separate and are deleted together only after the owner completes.

The targeted Modules job builds one strict no-default-features library test
artifact, then executes exactly the existing DB-only owner contract and the
new 1/2/3-store isolation and cleanup contract directly from that artifact.
For native compatible update/rehearsal use the Content build, not all three
server distributions. The fixture resolves one canonical manifest path at
construction; all managed children use that same input. Digital Case remains
the default only for the specialized incompatible Channel migration case,
and an explicit manifest selects a different matching prebuilt pair. The
same Modules test binary also checks those profile defaults without
starting or compiling a server. The actual canonical installer plan
resolver was run with `modules.content.toml` and `--plan-only`: it resolved
30 selected owners, one `content` CLI feature, 19 server features, Linux
release and no embedded browser packages. No Content server was linked or
executed by this planning check.
Direct native fixture processes now register before any wait: keyring,
baseline, wrong database denial, managed successor with its exact PID and
worker/traffic pipes, migration rehearsal, and restart of the retained
artifact. EOF-only processes take stdin without taking the output handles;
only one take is permitted and bounded output capture remains intact.
Synthetic regressions cover the single-pipe contract, redirected stdout,
cancellation of a wait and actual reap. All stock CLI calls now use one owner-local registered bounded-output
adapter; no chained argument configuration can bypass the process registry.
The existing exact Modules group test exercises chained environment/argument
configuration, both output streams and a nonzero exit through that adapter.
Real predecessor and paused/cutover successor agent subprocesses are
registered with successful-exit completion contracts. Recovery boot uses
an explicit opaque witness because the controller-loss negative case
expects an unsuccessful agent exit; it confirms only after the expected
status, exact booted PID absence and closed listener. Stock agent/bridge
owner settlement remains an explicit opaque obligation; direct
registration does not imply unknown descendants have exited.
The first scoped run of this PR compiled Modules but the database-only
native drain test overflowed its default test thread stack. The owner now
boxes the large gate future and runs all three drain entrypoints on a
fixture-local current-thread Tokio runtime with a 16 MiB stack. The thread
is joined, failures propagate, and the original exact checks stay enabled.
The scoped job runs the independent group contract before the heavier drain
contract from the same binary; actual rerun evidence is still pending.

The real stock binaries, TLS/controller, predecessor version mismatch and
Recovery/SMTP runtime remain maintainer-owned acceptance evidence. Do not
treat the synthetic group cases or compilation alone as proof of those flows.


### Integrated native ownership and Content boundary (2026-12-25)

[#4944](https://github.com/RusTokRs/RusTok/pull/4944) was merged by the
maintainer as `d314dc03be1438320d83fc975e0b5faa6500231e`. The exact
[scoped Test utilities run 51654314665](https://github.com/RusTokRs/RusTok/actions/runs/51654314665)
on `d3282d3` passed 8/8 jobs, including all three exact Modules cases
(Content selector, 1/2/3 store group, database-only drain) and both new shared
stdin/PID/reap regressions. On exact `d52a9cd`, [Test utilities 51661930564](https://github.com/RusTokRs/RusTok/actions/runs/51661930564)
and [Starter Demo 51661930545](https://github.com/RusTokRs/RusTok/actions/runs/51661930545)
both passed. Exact merged main [Starter Demo 51662921013](https://github.com/RusTokRs/RusTok/actions/runs/51662921013)
confirmed both Content owner dependency graphs and the actual independent
Moderation migration and optional Profiles enrichment tests (5/5 jobs).
No linked stock Content/Recovery/TLS runtime execution is implied. The
maintainer closed the Content dependency work; return to fixture adoption.

### Moderation owner PostgreSQL follow-up

A refreshed source inventory on `524d43b` finds no direct pre-drop use of
the raw database helper outside the supervisor and intentional confirmed
retention cleanup. The specialized Migration role/template fixtures and
independent Outbox relay remain distinct owner boundaries. Schema-only
fixture lifecycle is not covered by that raw database-helper scan.

Six Moderation PostgreSQL contract entrypoints previously created and dropped
schemas manually, with implicit fallback to the generic database environment.
Migrate these to a common owner-local wrapper of the shared
`with_postgres_databases_from_template0` supervisor. Owner migration DDL and
all of the original claim/deduplication, revision CAS, dispatcher routing,
recovery, scheduler and migration-upgrade business assertions remain intact.
Each test requires an explicit disposable PostgreSQL admin URL and is ignored
by default; there is no silent success on missing configuration. Registered
one-session pools retain application labels; clean/upgrade cases acquire two
independent databases together and recheck the clean store after upgrade.
No detached task is introduced. Six focused source verifiers now inspect the
shared ownership path while retaining all business markers; the scheduler
stop marker belongs to the existing shared Runtime scheduler, not its
domain adapter. Targeted CI compiles only Moderation and its dependencies
and requires six real PostgreSQL cases plus two SQLite migration cases and
one admission negative. The first scoped run [51670907326](https://github.com/RusTokRs/RusTok/actions/runs/51670907326)
passed eight of nine jobs; a stale recovery test import failed strict
`-D warnings`. The corrected exact `a6fc054` Moderation job
[159734591503](https://github.com/RusTokRs/RusTok/actions/runs/51674470770/job/159734591503)
passed all nine tests, including six real PostgreSQL contracts, two SQLite
migration controls and explicit admission (zero failed/ignored). The
remaining automatically triggered owner jobs are unrelated to the Moderation
change.

### Owner-scoped CI routing

The maintainer requested avoiding unrelated compilation. The existing
non-cancelling workflow now first compares the exact PR head with its merge
base. Proven owner-local test changes select only their existing contract
jobs; adding the strict dev-only test-utils dependency and its exact lock
edge follows the same owner. Changes to commands in a workflow job select
that job; selector-only wiring does not make unrelated jobs run. Shared
implementation, root/production manifest changes, unclassified files,
unresolved comparisons and lock version/other edges conservatively select
the complete existing matrix. Manual workflow_dispatch remains a full
contract run. The selector has no Rust build; source regression tests verify
routing, mixed owners, workflow changes, shared fallback and concurrent main
advances. The actual #4945 diff selects only `moderation-postgres`.

The exact `4458f58` [run 51675676227](https://github.com/RusTokRs/RusTok/actions/runs/51675676227)
confirmed the lightweight selection job and nine real Moderation cases,
with all five unrelated Rust jobs skipped.

### Forum / Moderation cross-owner receipt replay

The existing Distribution contract deliberately exercises a real Forum
mutation committed before Moderation finalization. Replace the manual
schema lifecycle and generic URL fallback with one template0-owned physical
database and independently registered single-session pools. Preserve the
canonical owner migrations, real Outbox transport, receipt-first replay,
exactly-once counters/events and stale revision fence. Provision the minimal
tenant/user prerequisite tables and identities consumed by current Forum
migrations. A separate admission negative prevents silent success when
PostgreSQL is missing. A distinct selected Distribution job builds only
`mod-forum,mod-moderation` and their dependencies, not the Commerce/Index
test profiles or stock server. Locked graph inspection found no Product,
Cart, Checkout, Order, Payment, Fulfillment, Inventory, Pricing,
Marketplace, Commerce or Digital Key runtime owner. Existing mock-only
Distribution consumers retain the dev fallback; both actual Outbox writers
assert transactional capability in this specific test. Exact runtime
evidence is pending. The first exact [run 51678708732](https://github.com/RusTokRs/RusTok/actions/runs/51678708732)
passed Moderation 9/9, selected only the two expected jobs, and compiled the
Forum/Moderation target. Its admission case passed; runtime seed failed
because the preexisting raw INSERT referenced the retired Forum category
position column. Use the actual Category, Topic and Reply services with the
native Taxonomy owner port and real Outbox bus; retain the same exactly-once
assertions and require zero status-change events before the first effect.
Static stage-only diagnostics complement the supervisor's redacted error.
Corrected exact `48e88fc` [run 51681570384](https://github.com/RusTokRs/RusTok/actions/runs/51681570384)
passed Forum 2/2 and Moderation 9/9, with all five unrelated jobs skipped.
The real receipt replay case and explicit URL admission both executed.

### Forum revision migration grouped ownership

The historical revision-clock migration contract now takes its clean and
upgrade databases together through the shared template0 supervisor, instead
of creating and dropping schemas manually. Each has a registered single
session; the live clean store is rechecked after the historical upgrade and
the exact clock assertions stay enabled on PostgreSQL and SQLite. SQLite
uses one connection for its explicit historical migration sequence. Require
the explicit disposable admin URL; no implicit generic database fallback.
The current minimal tenant prerequisite is included. No production migration
source changes. Add only the strict dev-only test-utils edge to Forum.
The existing Forum/Moderation CI job compiles both exact test targets in one
Cargo invocation and checks the combined graph excludes unrelated domains.
Exact [51683881285](https://github.com/RusTokRs/RusTok/actions/runs/51683881285)
compiled both targets together; receipt replay 2/2, Moderation 9/9, revision
admission and both SQLite cases green. The real PostgreSQL upgrade exposed
a pre-existing SQL alias collision in the historical relation-copy trigger:
PL/pgSQL resolves `old` to its implicit trigger record. Cleanup succeeded.
Apply a forward owner migration changing only those relation aliases and
retaining previous predicates and evidence. Preserve exact historical
backfill evidence, then advance the upgraded fixture through all remaining
owner migrations before checking the same trigger assertions; historical
production migration source is unchanged. The exact [51686039475](https://github.com/RusTokRs/RusTok/actions/runs/51686039475)
run on `0d4489f` then passed all 15 actual cases, including the grouped
PostgreSQL upgrade and full trigger assertions; unrelated scoped jobs skipped.

### Native Forum Taxonomy ownership guard repair

The additional legacy Category binding workflow exposed four removed
service paths. Reconcile its source guard with the canonical Forum
category persistence, facade, command/lifecycle services, Forum-owned port
and Distribution-native adapter. Retired staging paths must remain absent;
direct Taxonomy persistence must still fail the guard. Update the stale
scheduled runtime target to the current native PostgreSQL Category
placement contract, reusing the existing supervised fixture and narrow
Forum/Moderation build. It covers insertion shift, reorder, move,
independent reader locale fallback, actual owner hierarchy row and
cross-tenant denial. Correct the adjacent stale mention reader source
marker to the explicit Profiles port and retain its existing negatives.
No additional production change. Exact `b256996`
[51687959606](https://github.com/RusTokRs/RusTok/actions/runs/51687959606)
passed 16/16 actual cases including the new native placement contract.
[Taxonomy binding source 51687959713](https://github.com/RusTokRs/RusTok/actions/runs/51687959713)
also passed.

### Forum concurrency ownership

Move the two adjacent moderation concurrency targets to exclusive shared
template0 ownership and registered independent single-session pools. The
owner bootstrap is extracted once and reused by the still-unmigrated Forum
schema fixtures; their legacy lifecycle remains explicitly open. Both new
entrypoints fail on missing explicit disposable admin configuration when
selected. The moderation operation is a pinned future driven by the same
supervised worker, rather than a detached child task. Observe the admitted
receipt and actual exact editing PID in the PostgreSQL blocker graph before
releasing the edit. Keep the stale revision conflict, untouched visibility,
counter, solution and tenant event assertions, plus exact translation lock
checks. The two additional real PostgreSQL targets are run in the existing
single scoped Cargo invocation. Exact `3b45a06`
[51689617708](https://github.com/RusTokRs/RusTok/actions/runs/51689617708)
passed 18/18, including actual revision and terminal concurrency cases, with
five unrelated scoped jobs skipped.

### Background source verification and current main

The additional Forum browser-evidence guard referenced a retired direct
Taxonomy reader in the tree service; verify the current Forum-owned
scoped read port and Distribution-native strict Taxonomy implementation
instead, retaining the original locale/placement, no-leakage and manual
mounted evidence checks. The global Translation surface inventory is not
the selected default build: validate owner identity across the checked-in
default, Content, Digital Case and manual extended Marketplace compositions.
Keep duplicate/conflicting owner identity and malformed declarations
fail-closed. No distribution manifest, ownership record or runtime provider
changes; specifically Marketplace is not added to Core/Content. Their
dedicated source workflows retain the separate checks. The Taxonomy
formatting issue was on the merge checkout, and current main already
contains the formatted implementation. Synchronize current main into the
PR before integration; no direct main write.

### Forum moderation effects ownership

After the refreshed-main scoped CI passed, split the trusted PostgreSQL
moderation effect contract into three independently supervised template0
databases: rejection/replay/no-op, accepted-solution tombstone/replay and
unsupported Unpublished fail-closed behavior. Seed the required platform
tenant and user identities, assert the real transactional Outbox capability
and count status changes using the canonical tenant column. Preserve the
original accounting, body, revision and owner-receipt assertions. All
three cases are explicitly selected by the same narrow Forum/Moderation
CI job; no other owner graph expands. Exact `2303adb`
[51697247303](https://github.com/RusTokRs/RusTok/actions/runs/51697247303)
passed all 21 actual tests, including all three effect scenarios; five
unrelated scoped jobs skipped. The
remaining legacy Forum schema fixtures, including the shared SQLite/PG
effects matrix, are not migrated by this step.

### Forum reply publication ownership

Split the previously schema-scoped publication target into two independent
supervised PostgreSQL databases. The locked-topic case requires the exact
TopicLocked domain error, proving no reply, body, counter or outbox side
effect. The pending-reply case verifies the owner status at every
approve/hide/reject/reapprove transition, counts public topic/category/user
state and exactly one tenant-scoped first-publication event, and checks the
same reply remains. Use the existing explicit read-only Taxonomy test
provider with transactional parent projection; the actual native
Taxonomy composition is separately tested by Distribution. Both cases
use real Forum service and transactional Outbox; explicit disposable
database admission and actual executed names are required in the same
scoped CI. The manual runtime baseline selects these two ignored cases
only for its explicit PostgreSQL profile, and requires the owner URL.
Exact `ae9af74`
[51699312636](https://github.com/RusTokRs/RusTok/actions/runs/51699312636)
passed 23 actual cases including both publication scenarios; five unrelated
scoped jobs skipped.

### Forum posting-policy index proofs

Move the approved-post partial index and exact author/create-window index
proofs off the manual schema fixture into independently supervised physical
template0 databases. Preserve both owner SQL mirrors and the exact index
names and predicates. Force sequential scans off only in the proof's
transaction with SET LOCAL, roll it back and verify the session setting is
restored. The checks establish index eligibility and migration definitions,
not live throughput or production optimizer choices. Explicit disposable
admin URL required when selected. Update the source checks to enforce these
invariants and validate the current shared migration bootstrap rather than
its retired comment. Both proof targets run in the existing narrow
Forum/Moderation job; runtime evidence pending.

## Verification

Run in the agent's checkout. Record revision, features, command, executed
count, skips and failures per step. A filter matching zero tests or an
unavailable service leaves the corresponding check open.

| When | Scoped checks |
| --- | --- |
| Shared crate | `cargo test --locked -p rustok-test-utils --lib --test contract_surface`, then `cargo test --locked -p rustok-test-utils --doc`. Include new integration targets explicitly: `--test response --test fixtures --test events --test calls`. |
| Feature isolation | `cargo test --locked -p rustok-test-utils --lib --features jwt`. Compare the default and opt-in dependency graphs. |
| SQLite baseline | `cargo test --locked -p rustok-test-utils --lib test_setup_test_db -- --include-ignored`. After resolving the skip, require it in the ordinary run. |
| Blog | `cargo test --locked -p rustok-blog --test post_edit_transport` |
| Digital Keys | `cargo test --locked -p rustok-digital-key --lib bridge_router_bounds_receipt_and_delivery_to_the_authenticated_oauth_client` plus the new replay cases |
| PostgreSQL fixture | `cargo test --locked -p rustok-test-utils --test postgres_fixture -- --ignored` on an explicitly disposable server only |
| Transaction evidence | `cargo test --locked -p rustok-outbox --test transactional_events_integration_test` in a separate invocation. Confirm the rejection case actually runs: `cargo test --locked -p rustok-outbox --no-default-features --test transactional_events_integration_test test_transactional_publish_rejects_non_transactional_transport -- --exact`. |

Use `cargo metadata --locked --no-deps --format-version 1` to check every
workspace consumer by package name and dependency kind, including renamed,
target-specific and build dependencies. Require dev-only use. The updated
[shell check](../../../../scripts/verify/verify-code-quality.sh) uses Cargo
metadata for nested workspace members and aliases. Compare normal and build graphs of affected consumers
with their test graphs to rule out runtime activation of test features.
Repeat isolation cases concurrently and serially. Record disposable
PostgreSQL evidence separately from the local suite.

## References

- [Crate README](../README.md)
- [Module documentation](./README.md)
- [Testing guide](../../../../docs/guides/testing.md)
- [Axum runtime and operations CLI boundary](../../../../DECISIONS/2026-07-02-axum-runtime-and-ops-cli-boundary.md)
