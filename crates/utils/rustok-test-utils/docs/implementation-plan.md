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
The opt-in JWT module generates fresh caller-selected in-memory RSA key
material; each consumer owns purpose identities, document assembly and
validation. The opt-in [Translation](../src/translation.rs) adapter provides
reusable cursor replay and trimmed text boundary checks. Owners select the
feature explicitly; other fixtures do not activate the target SPI.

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
- Public utility for both built-in and third-party modules: never depend on
  a concrete module runtime or host, import a module's persistence adapter,
  embed module slugs, register a stock schema, or define its aggregate fixture.
  Consumer-owned migrations, typed requests, data and expected effects enter
  through explicit generic/public contracts. Use Core's canonical transactional
  event bus; a real Outbox adapter belongs only in the selecting consumer.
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

## Reuse across API transports

The [API delivery sequence](../../../../docs/roadmaps/platform-delivery.md#api-delivery-sequence)
starts in Blog. The public response checks, scoped call recorder and
database fixtures remain available to each owner.

- [x] Compare the [Blog draft](../../../modules/rustok-blog/docs/implementation-plan.md#rest-and-graphql-pilot),
  [Navigation menu](../../../modules/rustok-navigation/docs/implementation-plan.md#public-menu-api-comparison)
  and [Commerce cart](../../../modules/rustok-commerce/docs/implementation-plan.md#storefront-cart-context-api-comparison)
  cases. Each uses bounded Axum collection and GraphQL response checks.
  The existing public helpers already cover the common mechanics.
- [x] Keep comparisons local. A menu translation miss, an unchanged
  guest cart and a replayed Blog receipt require different observations.
  The two write fixtures only share a choice of starting interface.
  No new shared helper or dependency is justified. The independent
  consumer verification step for a changed public API does not apply.
- [x] Hand the [consumer recipe](README.md#mounted-consumer-recipe) to
  the [generator owner](../../../../xtask/docs/implementation-plan.md#operation-parity-in-generated-modules).
  Generate checks only for an operation with an actual matching pair.
  Generation, runner selection and generated consumer verification remain
  in the generator plan.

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

- [x] Apply the assertions to the [Blog edit tests](../../../modules/rustok-blog/docs/testing.md#first-test).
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


## Direct-child output evidence (2026-12-25)

- [x] Reinspect existing supervised child output callers from main
  `86565be6a80b0ff698ff1bfefd33a40cf723fb95`. Modules can first take
  interactive stdout and then collect remaining stderr; retain this behavior.
  No owner retries an already-attempted output collection.
- [x] Prevent repeated output collection from reporting successful empty
  streams after the original bytes have been taken. Claim collection under
  the child lock, keep the claim after failure/cancellation, and allow
  subsequent status inspection and reap. Add synthetic tests for success,
  overflow and cancellation; synchronize API and owner documentation.
- [x] Execute the exact child-output regressions via scoped GitHub Actions.
  The main-only [child output workflow](../../../../.github/workflows/test-utils-child-output.yml)
  runs the child registry suite, not the full workspace or live services.
  Do not infer native acceptance or PostgreSQL runtime evidence from it.

Pinned rustfmt 1.100.1, locked Cargo metadata (29 direct consumers, all dev),
architecture dependency guard, diff invariants and diff whitespace checks
passed locally. Exact [child-output run 51702469190](https://github.com/RusTokRs/RusTok/actions/runs/51702469190)
on `58c067993db19e5b98208b7b3843d8df619998b8` passed all 11 selected
child registry tests (0 failed, 0 ignored, 22 filtered). The five named
regression witnesses ran successfully, including repeated output rejection after
success, cancellation and overflow. Strict library clippy with `-D warnings`
and the pinned rustfmt check also passed. No PostgreSQL or native owner runtime
was executed by this run. Main
advanced to `1b996b8b22838dfb4d3b55b476a9bf62eafaf67c`; the affected crate,
plan and original workflow are unchanged between those base revisions.

The final [PR #4943 Test utilities run 51644514569](https://github.com/RusTokRs/RusTok/actions/runs/51644514569)
on `72fe62e3be53c82bf469806e22d836822e38541c` passed all eight jobs;
its disposable PostgreSQL job ran eight actual fixture tests, the migration
observer and the exact database-only Modules drain test. Subsequent merged
PR #4944 [run 51654314665](https://github.com/RusTokRs/RusTok/actions/runs/51654314665)
on `d3282d3` passed all eight jobs including the Content selector, the
1/2/3-store group and the database-only drain after the stack correction.
This is earlier-head evidence, not a linked Content server run. Native/TLS and
server-owned runtime remain separate. The current direct-main source scan
still identifies specialized migration role/template harnesses and an
independent Outbox owner supervisor; do not change protected migration
infrastructure or claim they are shared-supervisor adopters. PR #4945 owns
the concurrent Forum/Moderation migration; do not duplicate those changes.

## Forum tenant-child fixture ownership (2026-12-25)

- [x] Migrate the existing `tenant_child_integrity_postgres` owner test to
  the shared exclusive template0 supervisor. Admit only an explicit disposable
  PostgreSQL URL; normal test runs ignore the live case, while the owner
  baseline explicitly executes it. Preserve all three cross-tenant checks.
- [x] Strengthen the negative controls: require SQLSTATE `23503` and the
  named composite FK for each child row (topic translation, reply body,
  channel access). Require identical rows with only tenant corrected to insert;
  a missing-column error must not satisfy the assertion. No migration changes.
- [x] Run the exact Forum tenant-child job through GitHub Actions, record
  the executed count and evidence. The remaining core/relation and other
  legacy Forum schema fixtures remain separate owner work.

This follows the PR #4945 owner migration, now merged into main, without
replaying or rerunning the entire Forum/Moderation matrix. The existing scoped
workflow selects only this new exact owner job for relevant main pushes.
Base `137233977224c1ed502e39130461aea23bd6cc02`: pinned rustfmt, locked
metadata (31 direct dev-only consumers), architecture dependency and diff
guards, Forum baseline source validation, all 21 scope selector regressions,
workflow YAML/shell syntax passed. Exact [run 51704407200](https://github.com/RusTokRs/RusTok/actions/runs/51704407200)
on `8696b9d1c9f8ac2787306f7e96ccd8b3d56835e8` passed the named PostgreSQL
contract: 1 executed, 0 failed, 0 ignored, 0 filtered (0.81 s), including
all three precise FK/positive-row cases and the malformed-SQL control.
The job confirmed its checkout and rustfmt check, used the disposable
PostgreSQL service and completed cleanup. Eight unrelated jobs were skipped.

## Forum tenant-relation fixture ownership (2026-12-25)

- [x] Migrate the existing vote, subscription, solution and taxonomy-tag
  relation test to an independent, explicitly admitted template0 fixture.
  Seed real tenant/user identifiers, reply authors and current Taxonomy term
  revision (not the removed status column). Preserve all eight denial cases
  and all six valid relation inserts; isolate the topic and term FK probes.
- [x] Check exact `23503` named foreign keys and `P0001` owner trigger
  diagnostics for solutions, which refuse before FK evaluation. Verify denied
  rows leave all six relation tables and the Outbox unchanged. Generic SQL
  execution failure is not evidence. Keep the child assertion wrapper intact.
- [x] Execute both exact tenant child/relation targets in the scoped Forum
  owner CI job. Record evidence separately from the previous child-only run.

The general Forum core constraint and other legacy Forum fixtures remain
open. Base `940febd961df020445d5862eb1afecab89ef52f9`; no production migrations
or runtime contracts changed. The prior child-only run remains independent.
Pinned rustfmt, locked Cargo metadata (31 dev-only consumers), architecture
checker, diff guards, Forum baseline source check, 21 routing tests, YAML and
shell syntax passed locally. Exact [run 51705312400](https://github.com/RusTokRs/RusTok/actions/runs/51705312400)
on `022a75044de133b0717b8cb4d80fb8c6af5d1116` passed both selected targets:
`postgres_rejects_cross_tenant_forum_child_rows` (0.88 s) and
`postgres_rejects_cross_tenant_forum_relation_rows` (0.97 s), each 1 passed,
0 failed, 0 ignored and 0 filtered. The latter exercised all eight precise
rejections, unchanged relation/Outbox counts, and all six valid inserts.
Checkout identity, scoped rustfmt, and disposable PostgreSQL service/cleanup
steps succeeded. Eight unrelated jobs were skipped. The earlier child-only
run is recorded above; this is the combined exact-head execution.

## Forum core tenant fixture and Taxonomy owner defect (2026-12-25)

- [x] Move the existing Forum `tenant_integrity` target to an explicitly
  disposable template0 fixture. Preserve all five cross-tenant denials with
  named composite FKs or precise owner-trigger diagnostics and paired valid
  inserts. Compare owner row, Outbox and position-allocation counts on rejection.
- [x] Repair an actual owner schema gap discovered by the old test: Taxonomy
  translations and aliases had only single-column `term_id` foreign keys;
  the separately stored `tenant_id` was not enforced. Add a forward-only
  migration in Taxonomy, not a change to published history or shared migration
  infrastructure. Clean upgrades retain rows, dirty upgrades refuse without
  rewriting data. PostgreSQL composite FKs and SQLite equivalent guards plus
  entity relation parity prevent mismatched identity while retaining cascades.
- [x] Verify the exact Forum child/relation/core targets and both Taxonomy
  minimal localized-schema upgrade contracts (SQLite and disposable PostgreSQL)
  in CI; the Forum target uses the full owner schema.
  Record exact-head execution counts and failures. Other legacy fixtures and
  heavy native acceptance remain separate.

The earlier Forum child/relation results remain valid for their exact heads.
No production database was contacted or changed. The owner migration can
require reviewed data reconciliation if an installation already has mismatches.
Base `54379420f356d9d198fe27ced79be3e49314115f`: pinned rustfmt, locked
metadata (31 direct dev-only consumers), architecture dependency guard,
diff checks, Forum baseline source validation, 21 routing tests and
workflow YAML/shell syntax passed. Exact [run 51708410762](https://github.com/RusTokRs/RusTok/actions/runs/51708410762)
on `6bb8ef911c6f3bae92e0baaf8624a7e17733bdc6` passed all five filtered
invocations (each 1 passed, 0 failed, 0 ignored):

| Target | Filtered out | Runtime |
| --- | ---: | ---: |
| Forum tenant-child FK contract | 0 | 0.47 s |
| Forum tenant-relation contract | 0 | 0.48 s |
| Taxonomy localized tenant upgrade on SQLite | 1 | 0.00 s |
| Taxonomy localized tenant upgrade on disposable PostgreSQL | 1 | 0.16 s |
| Forum core tenant-integrity contract (full owner schema) | 0 | 0.59 s |

The strict storage rejection and positive-row controls, dirty/clean upgrade,
retained data, referenced-term identity guard and deletion cascade witnesses
passed. Checkout, rustfmt and disposable PostgreSQL lifecycle succeeded;
eight unrelated jobs were skipped. Automatically triggered
[Taxonomy lookup](https://github.com/RusTokRs/RusTok/actions/runs/51708410870),
[ownership boundary](https://github.com/RusTokRs/RusTok/actions/runs/51708410804),
[formatting](https://github.com/RusTokRs/RusTok/actions/runs/51708411001), and
[workflow quality](https://github.com/RusTokRs/RusTok/actions/runs/51708410846)
jobs also passed. [Taxonomy source evidence](https://github.com/RusTokRs/RusTok/actions/runs/51708410810)
passed its source job; its separate PostgreSQL runtime/gate jobs were skipped.
These results do not certify a full workspace or production deployment.

## Forum atomic counters and reply-position fixture ownership (2026-12-25)

- [x] Migrate the three existing counter/position cases to explicit disposable
  PostgreSQL template0 fixtures with registered independent single sessions.
  Require real tenant/user prerequisites, the existing strict transaction-bound
  Taxonomy test read provider, and real Forum commands and Outbox transport.
- [x] Replace sleep-based overlap and detached tasks with eight command
  futures under the fixture worker, bounded completion and actual PostgreSQL
  blocker edges behind the existing category-tree lock. Verify persisted
  owner rows, counters and publication events; verify allocator continuity,
  exact duplicate/positive-position constraint errors and post-rejection
  successful allocation.
- [x] Wire focused ignored cases into the explicit PostgreSQL baseline and
  owner GitHub Actions job without running the full workspace.
- [x] Record exact GitHub Actions results for the three cases and shared
  rejection helper regression contracts.

Exact [run 51737604469](https://github.com/RusTokRs/RusTok/actions/runs/51737604469)
on `4ac635a02c4cf351aa9e1b552c7626dff6c99085` passed all eight exact
invocations (each 1 passed, 0 failed, 0 ignored). Forum tenant-child (0.72 s),
relation (0.64 s), core (0.59 s), Taxonomy SQLite (0.00 s, 1 filtered) and
PostgreSQL (0.08 s, 1 filtered) passed. Concurrent reply counters (1.24 s,
1 filtered), topic counters (0.94 s, 1 filtered), and reply positions
(0.87 s, 0 filtered) passed with actual PostgreSQL blocker witnesses, exact
constraint rejection and allocation continuity. Eight unrelated jobs skipped;
checkout identity, rustfmt and disposable service cleanup succeeded. The
independent formatting, workflow quality, repository ruleset and Taxonomy
ownership boundary jobs also passed. Full workspace execution not claimed.

Base `03defa84e8e26dcffa1123e3b71ef07b2ae4d307`: pinned rustfmt,
locked Cargo metadata, 22 owner routing regressions, Forum baseline source
validation, remediation diff/dependency gate, workflow YAML and shell syntax,
and diff checks passed. No local Rust runtime suite or graph index was used;
source and caller inspection covered this fixture change.

Other legacy Forum targets still use schema-scoped fixtures; this slice does
not claim their migration or native Taxonomy composition evidence.

## Forum posting cooldown fixture ownership (2026-12-25)

- [x] Replace the legacy posting-rate schema fixture and obsolete Category
  create composition with an explicitly disposable template0 database,
  tenant/user/category prerequisites and the strict existing Taxonomy
  transaction-bound read provider.
- [x] Generalize the registered-session contention witness to handle the
  two-writer typed refusal without changing the eight-writer positive contract.
  Observe both real PostgreSQL blocker edges before releasing the owner lock.
- [x] Verify one successful topic or reply create and one typed bounded
  cooldown, exact persisted rows, localized content, user/category/topic
  counters, publication events and reply allocator; verify a different
  author's successful write and independent topic/reply cooldowns.
- [x] Wire both cases into the explicit PostgreSQL baseline and focused
  owner Actions job. The shared helper's existing eight exact contracts are
  included as regression coverage.
- [x] Record successful exact CI evidence for the two cooldown cases and
  shared-helper regressions.

Exact [run 51740070287](https://github.com/RusTokRs/RusTok/actions/runs/51740070287)
on `b44be5851cd95d968eb9d361b86c7292d680b963` passed all ten exact
invocations (each 1 passed, 0 failed, 0 ignored). The topic cooldown race
passed in 1.13 s and reply cooldown race in 0.93 s (one filtered out per
invocation). All eight prior Forum and Taxonomy integrity/counter/position
contracts passed against the changed shared fixture (0.01–1.11 s). Eight
unrelated jobs skipped. Checkout identity, rustfmt and disposable PostgreSQL
service cleanup succeeded. Independent Rust Formatting, Workflow Quality and
Taxonomy Ownership Boundary succeeded. Repository Ruleset Contract was
cancelled; Forum Posting Policy was pending when checked. Full workspace
execution not claimed.

Base `71d3e12599c65cbe239e1999db55b624941bf7a4`: pinned rustfmt, locked
Cargo metadata, 22 scope-routing regressions, Forum baseline source
validation, remediation diff/dependency guard, workflow YAML/shell syntax
and diff checks passed. Source and caller inspection were used without a
graph index. No local runtime test suite or production database was used.

## Forum read-state fixture ownership (2026-12-25)

- [x] Move the two existing read-state PostgreSQL proof cases to the explicit
  physical template0 supervisor and seed actual tenant/user prerequisites.
- [x] Observe both registered command-session blockers on the actual
  read-state advisory scope before release; require the component-wise
  maximum, exact independent trigger diagnoses, unchanged rejected state,
  stale-device replay and refused future high-water marks.
- [x] Keep all 128 topics, 8,192 approved replies, 512 revisions and the
  100-topic summary; compose the strict Taxonomy read provider for current
  exact owner admission. Check exact cardinality, identity/order and all
  unread partitions. Align the proof SQL with the owner non-deleted predicate
  and emit both actual JSON plans after bounded/index capability assertions.
- [x] Update the existing machine contract, source verifier and Forum owner
  documentation instead of preserving the skip-on-missing-URL proof. Wire the
  explicit ignored tests into the owner Actions job and PostgreSQL baseline.
- [x] Record executed exact GitHub Actions counts and JSON plan evidence.

Initial [run 51741460568](https://github.com/RusTokRs/RusTok/actions/runs/51741460568)
passed 11 exact cases including the independent-device high-water proof; the
aggregate failed. The owner-local diagnostic [run 51742987968](https://github.com/RusTokRs/RusTok/actions/runs/51742987968)
on `c3f8de37e6c60dd158fbb1f4cdfba62d455c1597` identified a persistence
failure during the owner summary. Inspection of locked SeaORM 2.0.4's
raw statement constructor (verbatim SQL) and SeaQuery 1.0.2's custom-expression
binding contract established the dialect mismatch: SQLite question marks
were used against PostgreSQL. Correct both the aggregate and unread-list
bound predicate in the Forum owner, preserving all predicates and typed
bindings. Two query construction regressions assert PostgreSQL renumbering
and unchanged SQLite binding order. The real PostgreSQL and JSON-plan
proof remain required; no new owner logic enters the shared utility.

The corrected owner path in [run 51744844192](https://github.com/RusTokRs/RusTok/actions/runs/51744844192)
on `518ef14c7ca6bf548323a29875f4a44abab60876` passed both dialect-binding
unit cases, eleven prior exact invocations and actual 100-topic owner
aggregates with natural EXPLAIN root 100. The final assertion was too
specific: at 100/128 topics PostgreSQL chose a tenant/user read-state index
and broad tenant reply index, rather than three exact lookup paths.
Keep the captured aggregate plan, then prove actual selective index
capability with three analyzed lookups. Require each to return one seeded
row using the named suitable index and bound tenant/topic/actor or position
conditions. This preserves the bounded aggregate proof and strengthens
the access witnesses rather than accepting arbitrary index names. The
stale Taxonomy/Content source guard was corrected in
`a0e18d9e0b79b3a6690add3bf850ef3b39336793`
and [run 51745067626](https://github.com/RusTokRs/RusTok/actions/runs/51745067626)
passed its current owner-port source job.

Final exact [run 51746468290](https://github.com/RusTokRs/RusTok/actions/runs/51746468290)
on `2523bd029d9838f4576936afb935a449e06b3025` passed all 12 separately
filtered owner integration invocations (each 1 passed, 0 failed, 0 ignored)
and both dialect-binding unit cases (2 passed, 0 failed, 0 ignored), for
14 executed Rust cases in total. The two new read-state cases took 1.23 s
and 4.06 s respectively. Eight unrelated jobs were skipped, not executed.
The exact natural JSON plan has root Actual Rows 100, all four required
relations (topics, replies, topic revisions, topic read states), no SubPlan.
The forced broad index plan recorded the tenant-level reply, revision,
category/topical and tenant/user read-state indexes; the three actual
selective JSON probes each returned one row using:

- `forum_topic_read_states_pkey`: tenant/topic/user Index Cond;
- `uq_forum_replies_tenant_topic_position`: tenant/topic/position
  (position > 63) Index Cond;
- `idx_forum_topic_revisions_tenant_topic_created`: tenant/topic/id
  (id > 0) Index Cond.

The distinct plans establish bounded aggregate cardinality and selective
access capability without assuming the planner must choose narrow indexes
for a broad aggregate. Exact checked-out SHA, formatting
([51746468317](https://github.com/RusTokRs/RusTok/actions/runs/51746468317)),
workflow quality ([51746468306](https://github.com/RusTokRs/RusTok/actions/runs/51746468306))
and ruleset ([51746468262](https://github.com/RusTokRs/RusTok/actions/runs/51746468262))
passed. This is targeted owner PostgreSQL/SQLite fixture evidence, not
host or production admission.

Base `63459fb65ace39f92dcea836da21be23f87b83a5`: pinned rustfmt,
locked metadata, Forum read-state proof verifier, Forum baseline source
validation, 22 scope-routing regressions, remediation diff/dependency guard,
workflow YAML/shell syntax and diff checks passed. Source and caller
inspection were used without a graph index; runtime Rust and PostgreSQL
evidence is confined to the scoped CI invocation.

## Independent public utility boundary (2026-12-25)

- [x] Inspect the normal/build and optional dependency graph and all fixture
  references. Remove the concrete Outbox dependency and its feature pass-through
  in favor of the canonical Core event bus. Preserve strict and explicit
  compatibility profiles, without pulling a storage implementation.
- [x] Delete unconsumed legacy product/content aggregate fixture builders.
  Repository-wide reference checks found only self-tests/docs; preserve
  meaningful explicit/invalid identity and tenant fixture assertions. Actual
  aggregate fixtures remain the responsibility of their owner.
- [x] Enforce the boundary using Cargo metadata: reject direct non-foundation
  RusToK dependencies, transitive module/host implementations (shared ports
  contracts are allowed), and any non-dev consumer edge. Demonstrate guard
  refusals for aliases, optional/target/build and transitive edges.
- [x] Add an independent-consumer public integration test with its own
  invented request, schema, expectations, rollback and response shape. Run
  that same test in a separate Cargo project outside the workspace, with the
  utility solely as a dev dependency and exact SDK lock versions. Document a
  pinned SDK checkout dev-dependency recipe for external module authors.
- [x] Prove the strict/default/opt-in profiles, owner-neutral dependency
  closure, independent consumer test and guard in focused GitHub Actions.

Corrected exact [run 51744923876](https://github.com/RusTokRs/RusTok/actions/runs/51744923876)
on `e54094c534687d0bd9cc90531142b6febe3233ff` succeeded: 61 strict Rust
cases (33 library, 3 calls, 1 contract surface, 3 events, 14 fixtures,
1 independent consumer, 6 response); separate out-of-workspace Cargo
consumer 1/1 with the pinned SDK locale patches, exact lock subset and
foundation/public-ports-only resolved graph; default and explicit fallback
1/1 each; 24 doctests. All executed Rust cases passed (88 total, 0 failed,
0 ignored). Six guard Python cases, strict/opt-in feature graph, formatting,
all-feature library Clippy and checkout identity passed. This proves the
pinned SDK checkout path without stock runtime dependencies, not registry
publication.

Initial [run 51742796157](https://github.com/RusTokRs/RusTok/actions/runs/51742796157)
on `16829cbe4f7c723ea1d2fc7fc6f83cc2092b34c4` passed 61 strict Rust cases
and six guard regressions, including the independent integration test and
foundation graph. The separate Cargo project failed before execution:
Cargo does not inherit the dependency workspace's `[patch.crates-io]` and
its offline resolver could not locate the patched `fluent-bundle`. Replicate
only the required pinned locale patches from the SDK checkout, resolve the
independent lock online once, reject any dependency drift or module runtime,
then execute with `--locked`. A registry-ready SDK distribution remains
separate work; the external checkout recipe now makes the patch requirement
explicit. Default/explicit fallback, docs and Clippy were skipped by that run.

Base `08333e12ae6ac55243d693418c59fa13acd77b97`: repository-wide fixture
caller search, pinned rustfmt, locked metadata, the architecture dependency
guard (including six focused Python tests), remediation diff/dependency
guard, workflow YAML/Python/shell syntax and diff checks passed. Local Rust
runtime suites were not run by request.

The owner-specific JWT composition cutover is tracked in the next section.
Do not add new owner-specific templates to this utility. The existing shared
Translation target provider is a public, owner-neutral
platform contract, not a Translation runtime dependency. The registered
platform Events contract is sealed; generic test helpers do not imply that
arbitrary third-party events can bypass platform registration. Registry
publication of the SDK packages is separate from Git-dependency consumption.

## Owner-neutral key material (2026-12-25)

- [x] Remove the fixed four-purpose JWT fixture, named access-rotation API
  and Auth document-shaped ring encoding from the public test utility.
  Expose only fresh RSA PEM pairs and a redacted fixture-generation error.
- [x] Keep one Auth-owned test-only keyring composition in its own support
  source. Auth unit tests and host adapter/native fixture tests include that
  owner source only in test builds. Preserve document shape and all existing
  rotation/validation scenarios without introducing a production dependency
  or a compatibility alias in the utility.
- [x] Prove the reusable generator with fresh independent pairs and a public
  third-party integration case selecting arbitrary purposes and its own
  document shape. Move the existing four-purpose and rotation assertions to
  Auth and require its real document builder to admit both generations.
- [x] Update live API/README contracts, verify all repository call sites
  are cut over, and add scoped public/owner CI checks.
- [x] Record exact public key-material, Auth fixture and existing focused
  authentication contracts from GitHub Actions. Host runtime and heavyweight
  native integration suites are separate admission evidence; the shared
  owner test source is compiled by the Auth fixture, and host test paths are
  checked statically.

Exact [key-material run 51746052809](https://github.com/RusTokRs/RusTok/actions/runs/51746052809)
on `32a07b1ab70423ed306636ee4d2166d4fcb91463` succeeded: six
separately filtered Rust invocations (two generic RSA cases, Auth-owned
fixture, complete document round-trip/reuse rejection, retirement/rotation,
independent purpose ring), each 1 passed, 0 failed, 0 ignored. Exact SHA,
formatting, dependency boundary and owner test import path checks, and
reusable RSA Clippy passed. The separate [public boundary run 51746052785](https://github.com/RusTokRs/RusTok/actions/runs/51746052785)
on the same commit independently repeated all 88 Rust cases (61 strict,
one independent Cargo consumer, one default and one explicit opt-in,
24 doctests), six architecture guard regressions, locked dependency
closure, formatting and all-feature library Clippy without failures.
Host runtime/native integration was not executed; only its test-source
import paths were verified.

Base `b25dcb70a5e150a3949b574a404d911a96437b3c`: pinned rustfmt,
locked metadata, dependency guard, owner test-import path checks, no shared
fixed-purpose symbols or remaining legacy imports, workflow YAML/Python/shell
syntax, remediation diff/dependency guard and diff checks passed. Runtime Rust
tests are run only through the scoped CI workflow.

## Optional public Translation target adapter (2026-12-25)

- [x] Gate the existing public Translation assertions and foundational target
  dependency behind the explicit `translation` feature; preserve all six
  actual direct dev-dependency consumers (five independent modules and host),
  without touching their runtime code or registering a stock module.
- [x] Preserve opaque checkpoint semantics and typed provider failures.
  Compare against the original descriptor; fail closed on inconsistent
  validation acceptance/severity and avoid dumping owner change data or
  provider diagnostic payloads in assertion failures.
- [x] Add independent scripted-provider conformance tests with invented
  owner/resource/field identities, sparse and terminal cursor pages,
  order/size/scope/cycle/stall negative controls, propagated timeout, required
  and optional Unicode text bounds, and redacted negative diagnostics.
- [x] Record exact scoped public and out-of-workspace CI results, feature
  graphs, and dev-only consumer selection. Existing real owner/host
  PostgreSQL integration remains separate evidence.

Exact [run 51750583345](https://github.com/RusTokRs/RusTok/actions/runs/51750583345)
on `348d731e4dd91337da81e09b7be754fb6ce29335` succeeded. Actual
execution: 61 strict Rust cases (33 library, three calls, one contract
surface, three events, 14 fixtures, one independent consumer, six
response); seven opt-in Translation provider conformance cases; one
external minimal Cargo consumer and seven external opt-in Translation
provider cases; one default and one explicit mock-fallback case; 24
doctests. Total: 102 passed, zero failed, zero ignored. Six Python
guard regressions, architecture guard, exact checked-out SHA, formatting
and all-feature library Clippy passed. Default and strict dependency trees
excluded the Translation target SPI; the explicit feature activated it.
The 25 actual owner import paths across six dev consumers passed the
feature-selection guard. Both distinct external manifests used the locked
SDK foundation/public ports and locale patches without a concrete module
runtime; their resolved graphs confirmed absence/presence of the optional
contract as selected. Workflow quality and repository ruleset checks
also passed. This verifies the public assertions and independent checkout
consumer, not real owner/host PostgreSQL integration or registry publication.

Base `615b357d64d68865cbbc32ab7ec2ffb82bc4478c`: source inventory
found 25 direct import files across six dev consumers. Pinned rustfmt,
locked no-deps metadata, six dependency-guard regression cases, architecture
and remediation dependency/diff gates, workflow YAML/shell/Python syntax,
generated independent manifests and consumer-feature source checks passed.
Shared APIs and affected owners were compared against refreshed main
`3f8f4ad74a7ec8f4f1bb75ee630db70c54196f67`; no overlapping changes.
Rust runtime tests are reserved for the scoped GitHub Actions run.

## Strict public event profile by default (2026-12-25)

- [x] Make the public default feature set empty and keep the workspace
  declaration strict. The explicit compatibility feature forwards to Core
  only; existing non-durable publication consumers select it in dev
  dependencies, not in production or in generated public module recipes.
  Read-only/database-only users remain strict. Inventory all direct
  consumers and require separate runtime/test feature graphs in CI.
- [x] Make the in-memory recorder report its actual reliability rather than
  Outbox capability. Keep the Taxonomy read-only consumer fixture read-only.
  Exercise root and contract publication, recorded envelope identities,
  strict append/root/write-once refusals, and the fact that an opt-in
  in-memory record is not undone by database rollback.
- [x] Add a regression rejecting any nonempty public default feature set.
  Use independently resolved Cargo default, Translation and explicitly
  fallback-enabled manifests, preserving the SDK lock and public graph.
- [x] Record exact public boundary and targeted owner checks: Order create,
  Pages non-durable publication and unpublished edit, Taxonomy remote read
  fixture, real Outbox commit, rollback and nontransactional rejection.
  Full owner/host integration remains separate evidence.

Initial exact [public run 51756510234](https://github.com/RusTokRs/RusTok/actions/runs/51756510234)
on `cf09b40fe008e73dacb049a238edc613b1a55045` succeeded: 104 Rust
cases passed (61 strict, seven opt-in Translation, two independent default
cases, seven independent Translation, one independent explicit fallback,
one workspace default and one opt-in fallback, 24 doctests); zero failed
or ignored. Seven Python guard cases, feature closure and the 11 explicit
owner dev selections, three independent locked profiles, formatting and
all-feature Clippy passed. The separate
[owner run 51756510052](https://github.com/RusTokRs/RusTok/actions/runs/51756510052)
executed five exact passing tests (Pages, Taxonomy and three Outbox cases);
Order failed at compilation before its selected test because
`HostRuntimeContext` is gated by `rustok-api/runtime`. Fix the owning
Order `server` feature rather than adding a dependency to the shared
utility or enabling an unrelated API web server. The retry checks the
Order normal/build feature graph and the migration-only profile as well
as the original exact owner tests.

Corrected exact [owner run 51758562164](https://github.com/RusTokRs/RusTok/actions/runs/51758562164)
on `9e04e9938965010c2be65d9ef010a2bf35bfc705` succeeded across all
four jobs: six separately filtered tests, each 1 passed, 0 failed,
0 ignored (Order create/persist snapshot and total, Pages unpublished
save/restore, Taxonomy published tenant read, real Outbox rejection,
commit and rollback). The actual feature trees confirmed the Core mock
fallback only in Order/Pages test graphs, not Taxonomy/Outbox. Order's
normal/build server graph selected the API runtime without the API web
server; its migration-only graph rejected the runtime feature. This
fixes the owner specification without changing the public utility.
Workflow Quality ([51758562087](https://github.com/RusTokRs/RusTok/actions/runs/51758562087))
and ruleset ([51758562070](https://github.com/RusTokRs/RusTok/actions/runs/51758562070))
passed. The retry's repository-wide formatting
([51758562067](https://github.com/RusTokRs/RusTok/actions/runs/51758562067))
failed on formatting-only changes in concurrently edited
`rustok-modules/src/settings.rs` and `rustok-doctor/src/discovery.rs`,
outside the affected Order and test-utility files; the original scoped
public run's formatting passed. Locked metadata, seven architecture guard
regressions, remediation gates and workflow syntax passed locally for the
Order fix. No full owner or host suites were run. The evidence for this
slice is 104 public Rust passes and six exact owner Rust passes, not
workspace-wide or production admission.

Cargo features are additive within a resolved test graph, so a strict
rejection/commit proof must not use any fallback-enabled dependency.
The 11 explicit opt-ins retain existing non-durable fixture use in the
host and commerce, Blog, Distribution, Order, Pages, Payment, Pricing,
Pricing Admin, Product and migration tests, without enabling fallback
for other direct consumers. The shared utility still owns no module
identities or durable storage adapter.

Base `ee8374c5e8da47934447c7901ffb1e08c512580b`: direct dev-consumer
source inventory and transaction-transport call paths inspected. Pinned
rustfmt, locked no-deps metadata, seven Python architecture regressions,
architecture and remediation dependency/diff gates, workflow YAML,
shell and Python syntax, generated external manifests and a local
dependency-only feature-resolution witness passed. No local Rust runtime
suites were run; runtime evidence remains in the targeted CI jobs.
Refreshed main `43e4b8b52488bae37aa12b5fbc7bf2e8e7ffccf3` had no
overlap with the affected dependency, owner, workflow or contract files.

## Independent HTTP and key-material adapters (2026-12-25)

- [x] Extend the public fixture proof to distinct external Cargo projects
  selecting only `axum` or `jwt`, pinning the SDK lock and locale patches.
  Keep consumer-only HTTP/JOSE libraries in the generated dev manifests;
  add no utility dependency, production wiring or module identity.
- [x] Inspect the resolved utility feature set and direct optional
  dependency edges across all five independent profiles (minimal,
  Translation, explicit event fallback, Axum and JWT). A transitive
  foundation library using the same package is not adapter activation.
- [x] Add an independent router with typed JSON, explicit null and absence,
  exact header checking, duplicate header/media-type refusal, status
  mismatch, oversize refusal and redacted diagnostics. Add consumer-chosen
  RS256 claims and prove the generated key pair can sign/verify, while a
  different generated public key rejects the same signature.
- [x] Record targeted Actions results for the existing Axum response/RSA
  cases and both new external profiles, including the prior independent
  minimal, Translation and fallback regressions and exact feature evidence.

This extends the tested pinned checkout recipe without implying
crates.io publication, full host authentication, owner module admission
or production signing policy.

Base `98c9dee950a64fb0b8f84409937302e9b1898509`: pinned rustfmt,
locked workspace no-deps metadata, architecture guard and seven Python
regressions, remediation dependency/diff gates, workflow YAML/shell/Python
syntax passed. All five independently generated manifests were resolved
locally with Cargo metadata only: their lock subsets, adapter direct edges,
Core fallback state, and absence of any concrete owner runtime matched the
selected profiles. No Rust runtime tests were run locally; the behavioral
proof is the exact scoped CI invocation below.

Exact [run 51761855056](https://github.com/RusTokRs/RusTok/actions/runs/51761855056)
on `e7bef34203e0e502ac285de82c71a78e5165109b` succeeded: 117 Rust
cases passed, zero failed or ignored. The prior 104 cases were repeated;
seven additional Axum response tests, one RSA library test, one public
key-material test, three external mounted Axum cases and one external
JWT signature case (including exact wrong-key rejection) passed. All five
independent resolved Cargo profiles selected only their intended direct
optional adapter edges (Axum, JWT's AWS-LC and PEM, Translation, or none);
Core fallback was enabled only for the explicit fallback profile. The
resolved lock subset and absence of concrete owner runtimes passed.
Seven Python regressions, dependency guard, scoped formatting including
external fixtures, all-feature library Clippy, exact checkout,
[workflow quality](https://github.com/RusTokRs/RusTok/actions/runs/51761855015)
and [ruleset](https://github.com/RusTokRs/RusTok/actions/runs/51761855047)
passed. The [repository-wide formatting run](https://github.com/RusTokRs/RusTok/actions/runs/51761855055)
reported unrelated concurrent formatting in `rustok-modules/src/settings.rs`;
no test utility files were implicated. Full host/owner authentication,
registry publication and module admission were not executed.

## Redacted event recorder diagnostics (2026-12-25)

- [x] Replace derived `Debug` on both public recorders and their private
  record containers with count-only allowlists. Compact and pretty
  diagnostics omit payloads and tenant, actor, aggregate and event
  identities. Inspect the lock without waiting; a busy or poisoned
  recorder reports unavailable, not an invented zero count.
- [x] Correct the canonical Core no-subscriber trace, which formatted the
  domain payload before returning a rejection, to report the registered
  event type only. Preserve the real failure, counters, subscriber
  semantics and explicit full typed envelope APIs.
- [x] Add public recorder regressions for accepted, rejected, domain and
  contract data; test the same public redaction case in an independent
  Cargo consumer. Exercise both busy and poisoned locks and capture the
  actual rejected publication trace with a test-local subscriber.
- [x] Record exact CI counts, trace/lock/public independent fixture proof,
  format and feature isolation. No production/host audit is implied.

Base `f050c2d80aa8fea463af432838068f21afe5854c`: repository-wide
recorder reference and Core trace caller inspection, pinned rustfmt, locked
no-deps metadata, seven architecture regressions, architecture and
remediation dependency/diff guards, and workflow YAML/shell/Python syntax
passed. No local Rust runtime tests were run; targeted CI is the runtime
proof. This changes diagnostics, not runtime admission or delivery.

Exact [public run 51762838367](https://github.com/RusTokRs/RusTok/actions/runs/51762838367)
on `a9be231d1124cb8f32b767beabce620a4c5148a1` succeeded: 121 Rust
cases passed, zero failed or ignored. The two new library tests
`debug_does_not_wait_for_busy_or_poisoned_recorders` and
`rejected_publication_trace_does_not_format_payload` passed, as did the
public recorder Debug test in both the workspace and the independent
minimal Cargo consumer. The previous 117 cases were repeated. Seven
Python regressions, all five independently resolved dependency profiles,
scoped formatting, all-feature library Clippy, lock and checkout checks
passed. The separate [owner run 51762838517](https://github.com/RusTokRs/RusTok/actions/runs/51762838517)
on the same revision completed all six exact tests (Order creation,
Pages unpublished save/restore, Taxonomy read, and Outbox nontransactional
rejection/commit/rollback), each 1 passed, 0 failed, 0 ignored; graph
guards confirmed the intended strict/opt-in profiles. Workflow Quality
([51762838507](https://github.com/RusTokRs/RusTok/actions/runs/51762838507))
and repository ruleset ([51762838380](https://github.com/RusTokRs/RusTok/actions/runs/51762838380))
passed. Repository-wide [formatting 51762838335](https://github.com/RusTokRs/RusTok/actions/runs/51762838335)
failed only on unrelated concurrent edits in `rustok-modules/src/settings.rs`
and `rustok-doctor/src/discovery.rs`. Pinned formatting for the changed
Core and utility Rust files passed. No full owner/host/production suite
was run.

## Instance-level strict event profile (2026-12-25)

- [x] Add a canonical per-instance strict Core constructor that cannot
  use the compatibility fallback through root, typed or caused publication
  even after Cargo feature unification. Cloning preserves the restriction;
  real transactional transports and deliberate outside-transaction
  publication still work.
- [x] Make the default public helper refuse unsupported writes when only
  Core's compatibility feature is enabled by another dependency. Expose
  an unconditional strict fixture and caller-owned strict recorder recipe
  when the utility feature itself is unified on. Preserve existing
  explicitly opted-in callers without adding owner-specific dependencies.
- [x] Prove all transaction entry paths under strict and compatibility
  graphs, and add a sixth independent Cargo profile that enables Core
  fallback without the utility feature. The external test requires a
  positive compatibility witness and verifies both strict helpers refuse.
- [x] Exercise real Outbox commit, rollback, rejection and wrapped
  root/caused typed writes with the strict constructor under both graph
  selections. Keep the ordinary owner compatibility cases intact.
- [x] Record exact CI counts, independent graph evidence, strict rejection
  and actual transactional writer evidence for both feature selections.

The historical Core `new` still honors the global test feature for existing
non-durable test consumers; it is not an unconditional strict constructor.
Repository inventory found 555 constructor references and 70 files using
the public mock helper, including explicitly opted-in older owners. A
complete cutover to an explicit non-durable constructor requires migration
and verification of those owner-local call sites; this slice establishes
the safe per-instance path and the default utility's Core-only isolation
without silently changing existing opted-in owners. Do not treat the
historical constructor or a compatibility mock as durable proof.

Base `5fc975470216ad84919e8e15a1e0a8ce53475b01`: pinned rustfmt,
locked no-deps metadata, architecture guard, seven Python regressions,
remediation diff/dependency gates, workflow YAML/shell/Python syntax and
all six generated manifest shapes passed. The actual sixth independent
manifest was resolved locally with Cargo metadata: Core fallback true,
utility fallback false, locked foundation/public-port closure and no
other optional adapter selected. No local Rust test was executed;
the behavioral and real-writer proof is the exact targeted CI below.

Exact [public run 51765613043](https://github.com/RusTokRs/RusTok/actions/runs/51765613043)
on `4544d14bfbca4e476f8e0291eac54d335d9a748b` succeeded: 126 Rust
cases passed, zero failed or ignored. The prior 121 cases repeated plus
four strict constructor cases (workspace default and opt-in, external
minimal and fallback), and the independent Core-only mixed graph case
passed. Six separately resolved profiles verified the exact lock, direct
optional edges, and dependency closure: Core fallback true and utility
fallback false only for mixed-core; both true only for explicit fallback;
both false for minimal, Translation, Axum and JWT. The public default
refused transaction writes in the Core-only graph; the explicitly strict
constructor refused in both opt-in graphs. Seven Python regressions,
scoped formatting, all-feature library Clippy and exact checkout passed.
Separate [owner run 51765612948](https://github.com/RusTokRs/RusTok/actions/runs/51765612948)
passed eleven exact tests: Order, Pages and Taxonomy once each, and
Outbox rejection, commit, rollback, wrapped root/caused contract rollback
in both fallback-disabled and fallback-enabled graphs. Each invocation
was 1 passed, 0 failed, 0 ignored. Workflow quality and repository ruleset
passed; [repository-wide formatting](https://github.com/RusTokRs/RusTok/actions/runs/51765612990)
reported unrelated concurrent formatting in `rustok-modules/src/settings.rs`.
No full host or production tests were run. Historical Core `new` remains
separate cutover work.

## Explicit non-durable fixture selection (2026-12-25)

- [x] Make the ordinary public mock transaction bus unconditionally strict
  in the resolved graph. Keep the explicit strict spelling equivalent.
  Expose the feature-gated `mock_non_durable_event_bus` and canonical Core
  `new_with_test_fallback` for tests intentionally selecting non-durable
  publication with no rollback guarantee. No new runtime or owner dependency.
- [x] Inventory 67 existing consumer source files using the former
  feature-dependent helper. Cut over 62 write-capable fixture files to the
  explicit spelling, preserving assertions and existing feature selections;
  five verified read-only/composition-only files and the Pages read-side
  fixture retain the now-strict ordinary helper. The Commerce Admin SSR
  test source had no direct utility dev dependency; declare it explicitly
  and update the lock. All existing utility-call imports remain test-only.
- [x] Enforce explicit dev feature selection at every opting-in Rust
  consumer in the public boundary workflow; test both strict constructors
  in a feature-unified graph and the non-durable constructor positive
  witness. Retain the six external Cargo profile checks.
- [x] Record exact public/owner CI evidence, including targeted representative
  cases for the migrated Commerce, Commerce Admin, Distribution, Payment,
  Pricing, Pricing Admin, Product and Migrations consumers. Order and Pages
  are included in the existing owner profile. Host source paths and all
  nonselected owner tests remain static/unrun by request.

Initial exact [public run 51767256308](https://github.com/RusTokRs/RusTok/actions/runs/51767256308)
on `259e721ff25877148c377d908928a6549491a711` passed all 126 Rust
cases, including both strict spellings in the fallback-enabled graph,
the explicit non-durable constructor, the six independent profiles,
seven Python guard cases, scoped formatting, checkout and all-feature
Clippy. The [owner event run 51767256531](https://github.com/RusTokRs/RusTok/actions/runs/51767256531)
passed all eleven exact Order/Pages/Taxonomy/Outbox invocations.
The [consumer cutover run 51767256419](https://github.com/RusTokRs/RusTok/actions/runs/51767256419)
passed five independently selected owner cases (Payment, Distribution,
Commerce, Product, Pricing) but exposed three owner-local verification
gaps: Commerce Admin's former SSR test was in the alternative non-SSR
source file (zero tests, correctly rejected by the count guard);
Pricing Admin's included Commerce test support had no direct Flex or
Tax dev dependency; Migrations' Ecommerce smoke imported services from
migration-only owner profiles. Port the selected lifecycle test to the
active SSR source using the actual Order test schema/runtime, declare
the two Pricing Admin fixture dependencies, and select the Ecommerce
owner runtime features solely through Migrations dev dependencies.
The fixture also explicitly composes the current Order native Flex
runtime instead of a bare service. No shared test-utility dependency
or normal runtime graph is widened. That initial run left the final checkbox
open pending the focused retry.
Initial workflow quality and ruleset checks passed; repository-wide
[formatting](https://github.com/RusTokRs/RusTok/actions/runs/51767256395)
failed only on unrelated concurrent `rustok-modules/src/settings.rs`
formatting. Scoped formatting passed. Retry base
`ebd78285bb81cb0d66d82af1bbc1bd5cac62ce41`: pinned rustfmt, locked
no-deps metadata, direct dev dependency/feature assertions, seven Python
architecture regressions, remediation gates and workflow syntax passed.
The lock adds only six consumer dev edges; no registry version changed.
Runtime verification is reserved for the exact CI retry.

The [first retry 51769471246](https://github.com/RusTokRs/RusTok/actions/runs/51769471246)
on `a902b43a765c7539336bc270643058ed8b60bfc9` passed six of the eight
exact cases (including Pricing Admin). Commerce Admin reached the current
SSR test compilation and identified the required draft idempotency key.
The Migrations case actually ran but the full SQLite setup rejected the
PostgreSQL-native Product variant image attachment migration. The portable
inventory now explicitly excludes that published PostgreSQL-only step.
The selected Order lifecycle case instead uses the production checkout
composition in a uniquely owned PostgreSQL database, with actual tenant
and customer rows and the step runner; no migration DDL is changed.
At that revision, final verification remained pending the retry; the other
SQLite service smokes are not claimed. Base `9a738486497267f9f71ed68f99ccec5b19b70849`:
pinned scoped rustfmt, locked no-deps metadata, the architecture guard,
seven Python guard regressions, remediation gates and workflow YAML/shell
syntax passed. No local Rust tests were run.

The [final exact retry 51771612276](https://github.com/RusTokRs/RusTok/actions/runs/51771612276)
on `6e4ce4b0cd955755230b5df6b9b5839fc38551c3` passed all eight
representative cases (Commerce, Commerce Admin SSR, Distribution, Payment,
Pricing, Pricing Admin SSR, Product, and Migrations), each with exactly
one passed, zero failed, and zero ignored. All eight passed the runtime
graph rejection and explicit dev feature checks before executing the selected
test. The Migrations [PostgreSQL job](https://github.com/RusTokRs/RusTok/actions/runs/51771612276/job/160050059406)
applied the real checkout composition on its isolated database and executed
the complete Order lifecycle with `--exact --ignored` (one passed, zero
failed, zero ignored, nine filtered out). The active Commerce Admin SSR
job executed one actual lifecycle test. Workflow Quality
[passed](https://github.com/RusTokRs/RusTok/actions/runs/51771612020);
the separate repository-wide [formatting](https://github.com/RusTokRs/RusTok/actions/runs/51771612155)
and [ruleset](https://github.com/RusTokRs/RusTok/actions/runs/51771612067)
runs were cancelled (not success evidence). Scoped pinned formatting and
the earlier exact public checks remain verified.

Final scoped evidence: 126 public Rust cases + 11 owner event invocations
+ 8 representative cases = 145 successful test invocations across the
three identified revisions/runs, with no failures or ignored tests in those
successful runs. Earlier partial consumer runs are historical evidence and
are not counted again. All eight representative runtime graph guards passed.
No full host, nonselected owner/SQLite, or local Rust suites are claimed.

This removes hidden fallback from the public utility while preserving the
behavior of explicitly migrated older tests. It does not claim global
Core cleanup: direct `TransactionalEventBus::new` still retains historical
feature-dependent semantics. Migrate non-durable direct transport consumers
to the explicit Core constructor before making that constructor strict
universally. Real Outbox proofs continue to use strict construction.

Base `4544d14bfbca4e476f8e0291eac54d335d9a748b`: direct caller and
manifest inventory, pinned rustfmt for all changed Rust files, locked
workspace no-deps metadata (one owner dev edge added to the lock),
architecture and seven Python regressions, remediation diff/dependency
gates, workflow YAML/shell/Python syntax and the executable owner-feature
inventory passed. The latter identified twelve explicit dev-only feature
consumers after correcting the Commerce Admin manifest. No local Rust
test was executed; exact runtime evidence is reserved for GitHub Actions.

### Strict composed runtime event writers (2026-12-25)

The public test utility is already strict. The remaining Core constructor
migration proceeds in vertical slices, starting at the production host and
Events database publisher boundary. The user-facing test utility remains
owner-neutral; no dependency or public utility API is added.

- [x] Inventory direct host and Events publisher construction, including the
  function-item `map(TransactionalEventBus::new)` in host request/provider
  resolution. Make bootstrap, registry/full-host accessor and the selected
  database publisher explicitly strict. Keep the admitted transport, existing
  read-only behavior, profile checks and outside-transaction publish semantics.
- [x] Add an actual mixed-feature host accessor regression covering standalone
  and full graph selection, typed rejection without recording, explicit
  non-durable positive witness and outside-transaction delivery. Update the
  bootstrap ordering guard. Exercise the real database publisher and runtime
  resolver against the owner Outbox schema with commit/rollback evidence.
- [x] Confirm exact host and Events owner CI in both scoped feature profiles.
  Core's remaining historical direct test transport consumers are a separate
  cutover; do not claim global constructor cleanup yet.

Base `dddc212c28433eaf524aa6a944959705a16deff4`, refreshed
`6a4ab073bab48ccadad23a3885153f6fc6dbbbf6` with no affected paths changed.
Pinned scoped rustfmt, locked workspace no-deps metadata, seven Python
architecture regressions, dependency and remediation gates, Events host
storage/admission boundary, workflow YAML/Bash syntax and diff checks passed.
No local Rust tests were executed; exact runtime evidence is reserved for CI.

The [first composed writer run 51777145564](https://github.com/RusTokRs/RusTok/actions/runs/51777145564)
on `18cf560b18af0c1234e73daefd193dc94a82dda0` passed both Events
database publisher invocations (one passed, zero failed, zero ignored in each
feature profile), workflow quality, repository ruleset and formatting.
The minimal server job failed before running either host test: twelve strict
compiler diagnostics identified Flex write-only definitions and Category
authority imported/compiled without their owning features. Align those
imports, write admission functions, Category runtime parameters and GraphQL
composition with `mod-flex` and `mod-taxonomy`. Core-only User custom-field
reads remain available, while optional Category read/write/delete composition
is retained only in its owner graph. No lint suppression, dependency changes,
or owner selection changes. Retry the original exact host tests and compile
the selected Flex + Taxonomy host with warnings denied to cover the opposite
feature boundary. Base `8a62b2ab21e80ee9ee9182c6e170a35ff19ac6f6`:
pinned scoped formatting, locked no-deps metadata, seven Python architecture
regressions, dependency and remediation gate, Category Flex donor source
contract, Events host storage/admission source contract, and workflow YAML
and Bash syntax passed. No local Rust tests were run.

The [second composed writer run 51779297214](https://github.com/RusTokRs/RusTok/actions/runs/51779297214)
on `6fede777c64ab30fa29319201bc47a1622cadbc0` passed both Events
publisher invocations (one passed, zero failed, zero ignored in each profile)
and the strict `mod-flex,mod-taxonomy` host library build. The minimal host
now reports only one remaining compiler diagnostic: `TransactionTrait`
was still imported even though its sole `DatabaseConnection::begin` caller
was gated with the Flex write adapter. Gate that import alongside
`ActiveModelTrait` in `34a4fd20fbad8d8b835774eb3f84b229ac6f354c`.
No lint setting, dependency, tested behavior, or admission contract changes.
That revision left final verification open pending the exact retry.

The [final composed writer retry 51780830841](https://github.com/RusTokRs/RusTok/actions/runs/51780830841)
on `34a4fd20fbad8d8b835774eb3f84b229ac6f354c` passed all three exact
jobs. The [minimal host](https://github.com/RusTokRs/RusTok/actions/runs/51780830841/job/160079655406)
executed `runtime_writer_is_strict_in_feature_unified_test_graph` and
`configured_event_runtime_is_published_before_dispatcher_startup` (each
one passed, zero failed, zero ignored; six filtered out). The normal/build
graph rejects test fallback and the dev graph admits it explicitly; the
runtime test proves the positive non-durable witness, both strict selected
writer routes, no recorded event on rejection and explicit publication
outside a transaction. The [Events owner job](https://github.com/RusTokRs/RusTok/actions/runs/51780830841/job/160079655854)
executed the database publisher commit/rollback case once per profile
(`outbox-publisher` and explicit mixed Core fallback), each one passed,
zero failed, zero ignored; fourteen filtered out. The normal Events graph
and mixed feature selection guards passed. The [Flex/Taxonomy host](https://github.com/RusTokRs/RusTok/actions/runs/51780830841/job/160079655755)
compiled with `--no-default-features --features mod-flex,mod-taxonomy --lib`
and warnings denied. Repository-wide [formatting](https://github.com/RusTokRs/RusTok/actions/runs/51780830675)
and [Category Flex source contract](https://github.com/RusTokRs/RusTok/actions/runs/51780830692)
passed; the separate [ruleset run](https://github.com/RusTokRs/RusTok/actions/runs/51780830679)
was cancelled, and the Category Rust/PostgreSQL jobs were skipped by their
own schedule gates. Earlier workflow quality and ruleset success remains
historical evidence. Four exact Rust invocations and one targeted compilation
passed in the final retry, with no failure, ignored or zero-match case.
No full host suite, Iggy integration suite, or unselected owner tests claimed.

## Adversarial public SDK correctness review (2026-12-25)

The user requested deeper behavioral verification, not new stock-module
fixtures. Reopen the public surface in scoped slices. Prior exact delivery
evidence is historical; passing existing tests is not a global defect-free
claim. Check failure/admission, boundaries, resource and concurrency
ownership, false-success controls, redaction and independent consumer usage.

### Slice A: malformed response, identity and call recorder failures

- [x] Inspect all direct consumers of public result assertions, UUID slug/email
  helpers, GraphqlCheck and ExpectedCalls. Fix the four source-confirmed
  defects: raw Debug of failed assertion values, truncated 32-bit random
  suffix collision risk, malformed GraphQL success (empty error lists,
  null data without errors and invalid metadata), and escaped/poisoned call
  recorder behavior following panic or failed teardown.
- [x] Add deterministic negative controls and real concurrent calls: full UUID
  shape (not a probabilistic collision run), opaque typed values and redacted
  failed macros, malformed versus valid partial/error-only envelopes, closure
  on unwind, typed poison refusal, non-poisoning teardown, and exactly one
  response consumed by eight simultaneous callers.
- [x] Verify the exact new shared/public cases, six independent profiles and
  selected existing GraphQL (Blog), typed-port (Digital Keys) and slug
  (Commerce) owner cases through scoped GitHub Actions. No workspace suite.

Base `2cc26c5cf30c0eace50e34ff5b98a54e5aa4c7ad`, refreshed
`83c7ee5341c8e148d38b9e2aca90cb6302541948` with no affected paths changed:
pinned scoped
rustfmt, locked no-deps metadata, seven Python architecture regressions,
dependency and remediation guards, diff, YAML and Bash syntax passed.
The GraphQL structural contract follows the
[September 2025 specification](https://spec.graphql.org/September2025/#sec-Response).
No local Rust test is claimed; the seven new public regressions and real
consumer compatibility required exact CI evidence.

Exact [public run 51785861120](https://github.com/RusTokRs/RusTok/actions/runs/51785861120)
on `8a597c6e3a684a2c4dd94077e480297511887c96` passed **134** Rust
invocations, zero failed or ignored, including all seven new regressions
and the repeated GraphQL case in the Axum profile, six independent
Cargo profiles, seven Python architecture cases, feature/isolation
checks, formatting and all-feature Clippy. The [selected owner run
51785861084](https://github.com/RusTokRs/RusTok/actions/runs/51785861084)
passed each exact Blog, Digital Keys and Commerce representative case
(one passed, zero failed, zero ignored each), including the actual
GraphQL consumer, typed-call retry, and longer UUID slug consumer.
Repository-wide [formatting](https://github.com/RusTokRs/RusTok/actions/runs/51785861093)
and [workflow quality](https://github.com/RusTokRs/RusTok/actions/runs/51785861161)
passed; [ruleset](https://github.com/RusTokRs/RusTok/actions/runs/51785861098)
was cancelled (not success evidence). This closes Slice A only.

### Slice B: strict response and identity boundaries

- [x] Inspect HTTP/JSON pointer admission, raw JSON parsing, time polling,
  actor matrices and built fixture diagnostics. Reject duplicate decoded
  member names at every object nesting level before serde_json can collapse
  evidence; reject malformed array indexes and scalar/null traversal instead
  of treating them as missing. Keep GraphQL error-only/null-root semantics
  and canonical absent indexes. Validate one concrete media type and
  parameters without a required HTTP stack, reject invalid/equal statuses
  outside 100–599 and coalesced/repeated Content-Type values.
- [x] Check successful predicate completion against nonzero deadline
  (including predicate execution); zero timeout remains one immediate check.
  Reject empty role matrices; preserve separate authenticated actors.
  Redact serialization errors, built fixture Debug, and sample each
  fixture's timestamps once. Keep explicit values available to consumers.
- [x] Add ten negative/positive regressions, including recursive decoded-key
  collisions, array/object path controls, valid and invalid media types,
  invalid equal status, mounted repeated headers and zero/multi-chunk limit,
  synthetic secret diagnostics, two deadline overshoots and role matrices.
- [x] Verify the exact public/default/optional HTTP cases and existing
  three owner consumers through scoped Actions. Re-evaluate ordinary
  content/header admission separately from transport/event receipt.

Base `273c31c9af455e70c670718755d837daaf24479c`, refreshed unchanged.
Pinned scoped formatting, locked no-deps metadata, seven Python regressions,
architecture and remediation guards, workflow YAML/Bash and diff checks
passed. No dependency added to default or opt-in graph. No local Rust test
execution is claimed. The wire contracts reference
[RFC 8259](https://www.rfc-editor.org/rfc/rfc8259.html#section-4),
[RFC 6901](https://www.rfc-editor.org/rfc/rfc6901.html#section-4) and
[RFC 9110](https://www.rfc-editor.org/rfc/rfc9110.html#section-8.3).
The exact semantic acceptance policies are intentionally strict for test
assertions; caller-parsed JSON cannot recover erased duplicate-member evidence.

The [first Slice B public run 51788696604](https://github.com/RusTokRs/RusTok/actions/runs/51788696604)
on `24d35c271eb807f9abc5a2ebbd9c2e510acad412` stopped in the parallel
library suite (34 passed, one failed) when the older thread-local tracing
test captured no required rejection message. The unchanged Core trace
still logs only the canonical event type. The three exact
[owner cases 51788696596](https://github.com/RusTokRs/RusTok/actions/runs/51788696596)
all passed (one each, zero failed or ignored). Move the trace regression to a
dedicated integration-test process owning the global subscriber, eliminating
parallel suite callsite/dispatcher interference. Require the message and
canonical type in the same observed event, no captured payload, exact
rejection and recorder counts; execute it once in the ordinary target set
and twice more in fresh processes. No logger/runtime semantics or exposure
policy changes. The final Slice B public acceptance remains open until the
entire exact retry passes. Base
`24d35c271eb807f9abc5a2ebbd9c2e510acad412` refreshed unchanged; scoped
pinned formatting, locked metadata, seven Python architecture regressions,
relocation-aware staged remediation/dependency gate and YAML/Bash syntax
passed. No local Rust tests executed.

The [final public retry 51790270021](https://github.com/RusTokRs/RusTok/actions/runs/51790270021)
on `cc4c9b78533ba6078d168f0b2deaab20ddb624fb` passed **150** Rust
test invocations (zero failed or ignored), including the ten new regressions,
13 Axum response tests, three separate trace-process witnesses, six independent
consumer profiles, seven Python architecture cases, format and all-feature
Clippy. The earlier three exact owner cases in run 51788696596 passed.
[Formatting](https://github.com/RusTokRs/RusTok/actions/runs/51790270010),
[workflow quality](https://github.com/RusTokRs/RusTok/actions/runs/51790270023)
and [ruleset](https://github.com/RusTokRs/RusTok/actions/runs/51790270139)
also passed. This closes Slice B, not all repository tests.

### Slice C: call/event admission and callback boundaries

- [x] Inspect typed recorder closure, caller-owned key destructors, the canonical
  envelope admission path and mock event callback/clear ordering. Reject
  malformed root and contract envelopes with redacted diagnostics through
  the existing registered-schema validator; honor task-local dispatch fences
  before recording. Do not hold the mock bus lock across Core publication
  (which invokes synchronous tracing/metrics callbacks); bind acceptance
  to an exact attempt so a clear during send cannot restore old evidence.
  Preserve historical aliases and support compound canonical names.
- [x] Add seven exact regressions: malformed root/contract schema and identity,
  revoked/cancelled/allowed dispatch admission, compound selectors, eight
  concurrent publishers with actual receipt identity, closure during comparison,
  stale handles after finish and key destructor reentry. Extend the dedicated
  trace process to inspect during rejection and clear during successful send;
  use bounded witnesses so deadlock fails rather than hangs indefinitely.
- [x] Verify the new regressions, default/fallback independent consumers and
  real owner event/transaction scenarios via targeted Actions.
- [x] Review remaining same-thread comparison reentry and event capacity
  boundaries. Close and reject reentry into an active recorder before taking
  its lock, including cycles across independent recorders and owner finish.
  Count rejected operations and expose a typed redacted reentry diagnostic.
  Permit unrelated nested recorders and preserve generic keys with no new
  bounds. Prove actual channel lag (accepted history is not delivery) and
  sequential batch failure retaining only its admitted prefix.
- [x] Verify the five additional call/reentry and event history regressions
  through exact public Actions and selected typed-port owner cases.

Base `f38fba091558e77168767cf8bb680afa87f26b06`, refreshed
`c876841dda71bc03d5a630e5555132e22bc8599a` with no affected paths changed.
Pinned scoped rustfmt, locked no-deps Cargo metadata, seven Python
architecture regressions, dependency and staged remediation gates, workflow
YAML/Bash syntax and diff checks passed. Source tracing found
that mock transport publication previously appended arbitrary envelope
metadata without the same canonical validation used by Core and durable
storage, and that the mock bus held its recorder mutex across Core
synchronous tracing/metrics. The canonical `rustok-events` validators
and Core's task-local dispatch admission are reused, with no new owner
dependencies or storage semantics. Existing non-durable acceptance is
not evidence of owner commit. Actual subscriber delivery remains separately
observable. The shared recorder is not a bounded streaming sink; its
history lasts until caller clear/drop. No local Rust tests are claimed.

The [first Slice C public run 51791533668](https://github.com/RusTokRs/RusTok/actions/runs/51791533668)
on `091ab61fba8505c1db10d5b10466e72eb189250f` passed **160**
Rust invocations, zero failed or ignored, including all seven new cases,
three trace-process witnesses, six external profiles, seven Python
architecture regressions and all-feature Clippy.
[Formatting](https://github.com/RusTokRs/RusTok/actions/runs/51791533708),
[workflow quality](https://github.com/RusTokRs/RusTok/actions/runs/51791533765)
and [ruleset](https://github.com/RusTokRs/RusTok/actions/runs/51791533689)
passed. The [owner event profiles](https://github.com/RusTokRs/RusTok/actions/runs/51791533656),
[explicit non-durable consumers](https://github.com/RusTokRs/RusTok/actions/runs/51791533726)
and [selected public consumers](https://github.com/RusTokRs/RusTok/actions/runs/51791533787)
are still running/queued; the corresponding verification checkbox stays open.

Follow-up source review found that arbitrary `PartialEq` code can synchronously
reenter a recorder via a clone, through another recorder, or by consuming its
owner. The already-held non-reentrant mutex would block indefinitely. A
fixture-address-local comparison stack detects the cycle before locking,
closes the affected recorder and counts rejection without exposing keys,
responses or addresses in diagnostics. Unrelated nested comparisons still
work; cross-thread equality callbacks must not wait on a caller needing the
same lock. The event history proofs exercise the actual broadcast channel's
lag error and the transport trait's sequential, non-atomic batch implementation;
history is not constrained by subscriber capacity or evidence of receipt.
No dependency or owner adapter is added. Base
`e1da3098e943f76c8b1338071bed1f740a9f1491`, refreshed
`e80d2c48e1e88dcfd83383412b5c2572a0aa9997` with no overlapping paths.
Pinned scoped rustfmt, locked no-deps metadata, seven Python architecture
regressions, staged remediation/dependency gates, workflow YAML/Bash syntax,
and diff checks passed. No local Rust tests executed.

The [first reentry/capacity retry 51794025652](https://github.com/RusTokRs/RusTok/actions/runs/51794025652)
on `1061726b4af7025e9f46655cb592d353ac375523` stopped before any Rust
tests: pinned Rust 1.100.1 with warnings denied rejects the deprecated
`AtomicUsize::fetch_update` name (renamed to `try_update`). The
[Blog owner job](https://github.com/RusTokRs/RusTok/actions/runs/51794025640/job/160121761504)
reported the identical compiler diagnostic. Use the current atomic API with
the same saturating closure and memory ordering, without suppressing any
warning or changing the tests. Exact retry stays open.
Formatting, workflow quality and ruleset passed on 1061726.

The earlier [event owner profiles 51791533656](https://github.com/RusTokRs/RusTok/actions/runs/51791533656)
on `091ab61fba8505c1db10d5b10466e72eb189250f` are all green:
Pages, Order and Taxonomy one invocation each; Outbox eight invocations
across strict rejection, real commit/rollback and wrapped transport in both
feature profiles. All eleven passed, zero failed or ignored. The
[explicit consumer matrix 51791533726](https://github.com/RusTokRs/RusTok/actions/runs/51791533726)
still has pending jobs; do not close the full owner verification yet.

The [final atomic-API public retry 51794911213](https://github.com/RusTokRs/RusTok/actions/runs/51794911213)
on `654dff75f6b276acd0d194e4ce59feea72138d5c` passed **165** Rust
invocations, zero failed or ignored, including all five new regressions,
six independent profiles, three trace-process witnesses, seven Python
architecture regressions, formatting within the public job, and all-feature
Clippy. The [original selected owner cases 51791533787](https://github.com/RusTokRs/RusTok/actions/runs/51791533787)
are all green (Blog, Commerce, Digital Keys). The corrected revision's
[owner retry 51794911185](https://github.com/RusTokRs/RusTok/actions/runs/51794911185)
has two successful jobs (Digital Keys and Blog); Commerce is still pending.
[Ruleset](https://github.com/RusTokRs/RusTok/actions/runs/51794911202)
passed; the separate [formatting run](https://github.com/RusTokRs/RusTok/actions/runs/51794911180)
was cancelled (not success evidence). Both owner verification checkboxes
remain open until all exact required jobs settle.

The remaining [first Slice C explicit consumer matrix 51791533726](https://github.com/RusTokRs/RusTok/actions/runs/51791533726)
completed all eight jobs, each exactly one passed, zero failed or ignored
(Distribution, Commerce Admin, Pricing Admin, Pricing, Product, Migrations,
Payment and Commerce). The [first selected public owner run 51791533787](https://github.com/RusTokRs/RusTok/actions/runs/51791533787)
also passed each of Blog, Commerce and Digital Keys (one each).
Together with the 160 public and eleven actual owner event/transaction
invocations, this closes the first Slice C verification; the follow-up
reentry/capacity verification still awaits its corrected Commerce job.

The corrected [selected owner retry 51794911185](https://github.com/RusTokRs/RusTok/actions/runs/51794911185)
on `654dff75f6b276acd0d194e4ce59feea72138d5c` is now fully green:
Blog, Digital Keys and Commerce each passed exactly one case, zero
failed and zero ignored, confirmed from job logs. This closes Slice C.

### Slice D: PostgreSQL identity and pool admission

- [x] Inspect the database URL builder and canonical SQLx parsing, primary
  and replica acquisition, escaped handles, catalog absence, lock-witness
  preconditions. Remove all decoded `dbname` query overrides from the
  replaced database URL, preserve other options, and check actual current
  database identity before use. Seal replica admission before cleanup so
  late clones cannot connect to a subsequently recreated name, and register
  pools before any cancellable identity query. Use exact raw catalog names
  rather than identifier parsing or privilege-filtered column visibility;
  reject blank lock fragments and non-positive blocker PIDs.
- [x] Add independent URL parsing regression and three disposable PostgreSQL
  regressions: actual primary/replica name despite query override, stale
  retained handle against a newly created same-name sentinel, and exact
  mixed-case/dotted relation names, non-visible columns under a restricted
  observer, dropped columns and schema isolation. Negative lock-witness
  preconditions fail immediately. Preserve all eight prior fixture tests.
- [x] Verify exact public and 11 supervised fixture tests on job-local
  PostgreSQL 16 through the dedicated scoped Actions workflow.
- [x] Review late child admission and status/output observer locks.
  Seal child and opaque-runtime completion registration together before
  cleanup snapshots. Reject post-seal child and external work on escaped
  handles; preserve current infallible compatibility wrapper plus a typed
  fallible completion registration. Release the child mutex across pending
  exit and pipe observations while preserving managed stdin EOF behavior.
- [x] Review SQLite setup and rollback error reporting. Provide typed
  fallible setup/migration/rollback variants; convenience wrappers fail
  with redacted stage/count, and original driver errors remain available
  only through deliberate inspection. Add actual panic/cancel rollback
  and callback rejection/closed-pool negative witnesses.
- [x] Add three child-registry and three SQLite regressions; strengthen
  existing stale PostgreSQL handle witness to also reject child spawn and
  opaque-runtime completion, plus an already-pending status observer
  during caller cancellation. Retain all previous positive/negative tests,
  using fresh registries for separate lifecycles.
- [x] Verify the exact child registry, public SQLite and existing disposable
  PostgreSQL fixture tests through scoped Actions.
- [x] Review remaining CREATE and cancellation boundaries, bounded cleanup,
  resource/overflow and operator recovery. Caller cancellation never abandons
  a submitted CREATE prematurely, but an independently bounded 30-second
  supervisor wait prevents indefinitely blocked acquisition. Report typed
  `CreateTimedOut` with uncertain outcome and exclude the failed name from
  confirmed ownership/automatic DROP; stop later group admission.
- [x] Author two serial disposable PostgreSQL superuser cases that obtain
  a real catalog SHARE lock and observe the exact blocked CREATE via its
  blocker PID: timeout must not claim or drop the uncertain name; cancelling
  while blocked and then releasing the lock must settle the acknowledged
  creation, close supervisor sessions, and never acquire a later group member
  or invoke the work callback. Keep all prior fixture and child tests intact.
- [x] Verify the blocked-acquisition cases, existing 11 PostgreSQL fixture
  cases and public boundary through scoped Actions; document remaining
  whole-runtime/external-administrator limitations.

Base `654dff75f6b276acd0d194e4ce59feea72138d5c`, refreshed
`3ae9080d2b7a0bc92fd6aa0987aae6638708135f` with no overlapping paths.
Pinned scoped rustfmt, locked no-deps Cargo metadata, seven Python architecture
regressions, staged dependency/remediation gates, workflow YAML/Bash syntax
and diff checks passed. SQLx 0.9.1
(locked registry source checksum verified) applies `dbname` query values
after the URL path, so previous manual path replacement could connect to
the admin database despite confirmed creation of a different fixture.
Use the existing workspace `url` library (already present in the SDK
foundation graph) and actual `pg_catalog.current_database()` witness.
Compare decoded query keys while preserving the raw retained URI query
encoding (including percent-encoded spaces for libpq clients).
The pool admission gate is shared per database, supports concurrent
replica opens, and seals/extracts registered pools before child reap and
pool close; no arbitrary external process cleanup is added. Raw URL use
outside supervised acquisition remains caller-owned. The catalog
assertions use exact server relation/attribute identity instead of SQL
identifier folding or permission-filtered information_schema absence.
No local Rust tests are claimed.

The [public boundary run 51795803419](https://github.com/RusTokRs/RusTok/actions/runs/51795803419)
on `413a36be679e9680e0d01fa2495da841843ae79c` passed **166**
Rust invocations, zero failed or ignored, including the new decoded
database override/URI encoding case, six independent consumer profiles,
seven Python architecture cases, three trace process witnesses and
all-feature Clippy. The [exact PostgreSQL fixture run 51795803327](https://github.com/RusTokRs/RusTok/actions/runs/51795803327)
on the same revision passed all **11/11** supervised fixture tests
on the job-local PostgreSQL 16 server, including all three new cases,
with zero failed or ignored. [Formatting](https://github.com/RusTokRs/RusTok/actions/runs/51795803395),
[workflow quality](https://github.com/RusTokRs/RusTok/actions/runs/51795803305)
and [ruleset](https://github.com/RusTokRs/RusTok/actions/runs/51795803402)
passed. The automatically triggered owner profile run 51795803372
was not yet complete at verification time; its separate results do not
replace the exact disposal evidence above. Further cancellation and
SQLite rollback/diagnostic review remains open.

Second Slice D source review: child registrations and opaque runtime
completion obligations formerly had separate unsealed vectors. A clone
could spawn or register work after the supervisor's final snapshot, and
a pending child/output observer held the process mutex through process
exit, preventing supervisor termination. Close registration on one lock
before drain, and observe exit with bounded-interval nonblocking status
probes. Existing terminate/reap remains the single process authority.
Cancellation still discards partial output and collection is single-use.
For SQLite failures, owner-supplied migration names and driver values were
formatted by panic diagnostics. Typed fallible helpers preserve the driver
error without accidental formatting; normal rollback returns only after
explicit settlement. On cancellation/unwind the driver's transaction drop
has no explicit result; the regression must demonstrate subsequent real
single-session schema reuse. No new registry dependency or module fixture.
Base `55a74a55d78089fe79916f99051b9a7e84905469`, refreshed
`4b59bdf882493cecc183f60d91773be2484c9df0` with no overlapping paths.
Pinned scoped rustfmt, locked no-deps metadata, seven Python regressions,
dependency and staged remediation gates, workflow YAML/Bash syntax and
diff checks passed. No local Rust tests executed.

The [second Slice D public run 51797227422](https://github.com/RusTokRs/RusTok/actions/runs/51797227422)
on `ca1738ce06a282fc1419d2908efcfb6389e7609a` passed **172** Rust
invocations, zero failed or ignored, including all six new cases,
six external profiles, seven Python architecture cases, three dedicated
trace witnesses, formatting and all-feature Clippy. The [child-only run
51797227349](https://github.com/RusTokRs/RusTok/actions/runs/51797227349)
passed **14/14** cases, including all three new observer/admission/EOF
regressions and strict library Clippy. The [job-local PostgreSQL run
51797227398](https://github.com/RusTokRs/RusTok/actions/runs/51797227398)
passed **11/11**, including the strengthened caller-cancellation and
stale-handle witnesses, zero failed or ignored.
[Formatting](https://github.com/RusTokRs/RusTok/actions/runs/51797227442),
[workflow quality](https://github.com/RusTokRs/RusTok/actions/runs/51797227393)
and [ruleset](https://github.com/RusTokRs/RusTok/actions/runs/51797227444)
passed. The prior automatically triggered [owner event profile
51795803372](https://github.com/RusTokRs/RusTok/actions/runs/51795803372)
on `413a36be679e9680e0d01fa2495da841843ae79c` subsequently completed
four jobs and all eleven exact cases (one each Pages, Order and Taxonomy;
eight Outbox), zero failed or ignored. This closes the second Slice D
verification, leaving only its final bounded-acquisition and recovery review.

Third Slice D source review: connect/acquire, identity and close/drop
already had bounded waits, but exclusive CREATE had no independent deadline
and an indefinitely blocked server command could strand the supervisor after
the caller was cancelled. Keep caller cancellation and the supervisor budget
separate, add a typed uncertain-create timeout, and emit the existing
redacted operator recovery diagnostic if the waiting caller is gone. No
automatic retry or deletion of the ambiguous name. The timeout cases hold a
real catalog lock only in a dedicated serial job-local PostgreSQL service;
if server-side CREATE finishes after transport timeout, the whole service
is disposable and the test never claims authority to delete that name.
Existing child bounds, overflow, one-use capture, registry seal and explicit
retention checks remain independently verified. This is lifecycle evidence,
not a guarantee against whole-process death, server/network uncertainty or
uncoordinated external administrators reusing names while a fixture is live.
Base `622d90e334a929245dcbacd51d42ad8d905dbc04`, refreshed
`00fd7a156c36410e195ac1ab67db74f6025ebc85` with no overlapping paths.
Pinned scoped rustfmt, locked no-deps metadata, seven Python architecture
regressions, staged dependency/remediation gate, workflow YAML/Bash syntax
and diff checks passed. No local Rust tests executed.

The [third Slice D public run 51799072855](https://github.com/RusTokRs/RusTok/actions/runs/51799072855)
on `15b9da051a295d8e2d0d42aecbafb8d3a1574e95` passed **172**
Rust invocations, zero failed or ignored, six independent profiles,
seven Python architecture cases and all-feature Clippy. The [exact
PostgreSQL run 51799072827](https://github.com/RusTokRs/RusTok/actions/runs/51799072827)
passed **13/13** (eleven fixture tests and two serial blocked-acquisition
tests), zero failed or ignored. Both new tests observed the actual
blocked CREATE: bounded failure returned uncertain ownership, and after
caller cancellation and unlock the supervisor settled its sessions and
did not acquire the later member. [Formatting](https://github.com/RusTokRs/RusTok/actions/runs/51799072842),
[workflow quality](https://github.com/RusTokRs/RusTok/actions/runs/51799072872)
and [ruleset](https://github.com/RusTokRs/RusTok/actions/runs/51799072897)
passed. Slice D is closed for the scoped live runtime/disposable-server
contract, not a guarantee against whole-runtime failure or arbitrary
external administration. Independent owner workloads remain responsible
for their own external completion evidence.

### Slice E: optional Translation and RSA adapter conformance

- [x] Inspect canonical descriptor, context, patch, cursor and progress contracts.
  Validate descriptor/capability, exact patch identity/shape, required write
  idempotency/deadline and bounded probe allocation before owner calls.
  Enforce the supplied per-call deadline including synchronously late
  responses; require exact overlong issue-code token rather than substring.
  Redact assertion diagnostics. Preserve two-walk replay equivalence,
  additionally offer an exact owner-supplied ordered-journal assertion and
  exact validated progress facts with opaque cursor identity.
- [x] Add six independent Translation regressions (equally truncated walks,
  pending/late deadline, invalid descriptor/context, malformed patch and
  probe bounds, deceptive apply issue token, incorrect/overflow progress).
  Adopt exact seeded replay in existing Taxonomy/Pages owner tests and exact
  operational-no-op progress in Region owner tests, preserving their
  original assertions and real transaction evidence.
- [x] Author RSA verification of actual PKCS#8 and SPKI public-key correspondence,
  RSA-2048 modulus size, rejects public SPKI/truncated DER as private input,
  and external JOSE invalid key format, public-only signing, modified
  signature and disallowed algorithm. No crypto/owner dependency added.
- [x] Verify exact added Translation and RSA cases in default/opt-in and
  independent Cargo profiles plus selected real owner cases through scoped
  Actions. No workspace or full-host suite.

The source review found equal wide/narrow walks can both hide the same
missing fact; the exact expected journal is supplied by the independent
consumer, not guessed from cursor tokens. Provider calls previously had
no actual per-call deadline despite the caller's typed context.
Patch helper had no pre-admission shape/identity check and accepted
substring error-code collisions; synthetic negative cases exercise these
failures. Progress facts are validated via the canonical SPI and compared
with the owner's seeded expectation. RSA fixture generation already
delegates to AWS-LC; the new proofs exercise actual DER admission and
independent signing policy rather than inventing new keyring semantics.
No production key storage/zeroization promise. Locked AWS-LC and
jsonwebtoken crate source checksums verified for test APIs/error kinds.
No dependency changes or local Rust tests.

The [Slice E public run 51800881478](https://github.com/RusTokRs/RusTok/actions/runs/51800881478)
on `96456e94363fa681930d1bf64b44ce6d68100b4c` passed **186 Rust
invocations**, zero failed or ignored, including thirteen workspace and
thirteen independent Translation checks, two key-material and two external
JWT checks, six separately resolved profiles, seven Python cases, and
all-feature Clippy. The [selected Translation owner run 51800881437](https://github.com/RusTokRs/RusTok/actions/runs/51800881437)
passed **3/3** exact cases on real job-local PostgreSQL: Taxonomy and Pages
commit-order evidence and the Region registered-provider multi-replica
scenario (including text bounds and exact progress after operational
no-op). Each ran one test, zero failed or ignored. The [RSA/Auth run
51800881444](https://github.com/RusTokRs/RusTok/actions/runs/51800881444)
passed **6/6** exact cases (shared generic material, independent document,
Auth private purpose composition, key reuse and rotation); zero failed or
ignored. [Formatting](https://github.com/RusTokRs/RusTok/actions/runs/51800881472),
[workflow quality](https://github.com/RusTokRs/RusTok/actions/runs/51800881433)
and [ruleset](https://github.com/RusTokRs/RusTok/actions/runs/51800881406)
passed. Slice E is closed for the tested opt-in contracts.

### Final public boundary reconciliation

- [x] Reconcile README, module documentation and CRATE_API with actual exports,
  feature selections, typed fallible DB helpers, HTTP/GraphQL representation,
  bounded lifecycle, in-memory recorder/typed calls, RSA and exact Translation
  expectations. Keep the historical evidence labeled by actual revisions.
- [x] Audit concrete schema dependencies in public source. Remove the remaining
  detached SQLite field-generation schema helper from `db` and move its exact
  owner-local setup to the only repository consumer's Payment/Order test
  support, alongside its other schema composition. Add a generic blank-schema
  regression and a public CI source guard against the retired owner helper.
  No concrete native schema fixture, module/runtime dependency or owner key
  purpose remains in the public utility.
- [x] Verify the final boundary cleanup through exact public, disposable
  PostgreSQL and selected Payment owner Actions. Record the final revision
  and precise invocation counts (not distinct test counts).

Final reconciliation base `9a6f80fbae72315ae8f9381ec6551388d2dc73ec`,
refreshed `16694f696603f21470e24c9016e59cfc141d46af` with no overlapping
paths. Pinned scoped rustfmt, locked no-deps Cargo metadata, seven Python
architecture regressions, dependency and staged remediation gates,
workflow YAML/Bash syntax, documentation-relative link destinations,
public source scan and diff checks passed. No local Rust tests executed.
No new dependencies or module production code were added.

The [final public CI 51803436232](https://github.com/RusTokRs/RusTok/actions/runs/51803436232)
on `a4e209c8ee79637ebc3028ade7f5a36c2b067614` passed **187 Rust
invocations**, zero failed or ignored; the new generic blank-schema case
executed and passed, and the retired native fixture source guard, all six
independent Cargo profiles, seven Python architecture checks, formatting
and all-feature Clippy passed. The [final job-local PostgreSQL run
51803436323](https://github.com/RusTokRs/RusTok/actions/runs/51803436323)
passed **13/13** (eleven fixture tests plus two serial blocked-acquisition
tests). The [exact detached Payment owner run 51803436376](https://github.com/RusTokRs/RusTok/actions/runs/51803436376)
passed the one previously selected real refund-list scenario with the
relocated schema setup (one passed, zero failed or ignored).
[Formatting](https://github.com/RusTokRs/RusTok/actions/runs/51803436326),
[workflow quality](https://github.com/RusTokRs/RusTok/actions/runs/51803436269)
and [ruleset](https://github.com/RusTokRs/RusTok/actions/runs/51803436294)
passed on the same code revision. All 105 plan checklist items are closed
for this scoped implementation and adversarial review. This final plan
update is documentation only; runtime results refer to the tested code
revisions below, not to the documentation commit.

#### Scoped verification and deliberate limits

| Scope | Verified code revision | Evidence |
| --- | --- | --- |
| Public SDK and independent consumer profiles, direct/default/strict/optional feature graph, redaction, error and concurrency contracts | `a4e209c8ee79637ebc3028ade7f5a36c2b067614` | [187 pass, 0 failed/ignored](https://github.com/RusTokRs/RusTok/actions/runs/51803436232) |
| Child subprocess supervision, cancellation, output, EOF, sealed admission | `ca1738ce06a282fc1419d2908efcfb6389e7609a` | [14 pass](https://github.com/RusTokRs/RusTok/actions/runs/51797227349) |
| Real PostgreSQL fixture ownership, cleanup, blocked CREATE and cancellation | `a4e209c8ee79637ebc3028ade7f5a36c2b067614` | [13 pass](https://github.com/RusTokRs/RusTok/actions/runs/51803436323) |
| Detached Payment/Order owner schema compatibility | `a4e209c8ee79637ebc3028ade7f5a36c2b067614` | [1 exact pass](https://github.com/RusTokRs/RusTok/actions/runs/51803436376) |
| Translation owner compatibility | `96456e94363fa681930d1bf64b44ce6d68100b4c` | [3 exact cases](https://github.com/RusTokRs/RusTok/actions/runs/51800881437) |
| RSA/Auth fixture composition | `96456e94363fa681930d1bf64b44ce6d68100b4c` | [6 exact cases](https://github.com/RusTokRs/RusTok/actions/runs/51800881444) |
| Event owner profile, actual commit/rollback, strict vs explicit fallback | `413a36be679e9680e0d01fa2495da841843ae79c` | [11 exact cases](https://github.com/RusTokRs/RusTok/actions/runs/51795803372) |
| Explicit non-durable consumers | `091ab61fba8505c1db10d5b10466e72eb189250f` | [8 exact cases](https://github.com/RusTokRs/RusTok/actions/runs/51791533726) |
| Strict production writer profile and composed Events publisher | `34a4fd20fbad8d8b835774eb3f84b229ac6f354c` | [4 exact cases and Flex/Taxonomy host compile](https://github.com/RusTokRs/RusTok/actions/runs/51780830841) |

All these are successful invocations on the stated revisions (overlapping
cases are not unique tests). The final boundary cleanup is verified above.
No full workspace, all-host feature graph, external
Iggy/Redis, production load or browser E2E verification is claimed.
The SDK checkout recipe works for independently resolved Cargo projects;
separate registry publication and foundational locale patch packaging are
not part of this implementation. Historical feature-dependent direct Core
`TransactionalEventBus::new` consumers are a separate cutover.
Fixtures cannot create arbitrary owner schemas or new event-family runtime
registration, replace host authentication, prove durability from in-memory
recordings, guarantee cleanup after whole-process/runtime failure or
uncoordinated external administrator interference, or preempt synchronous
user callbacks that block the thread. External owner runtime completion,
private-key copy handling and owner-specific validation and persistence
remain caller responsibilities.


## Follow-up: pinned Git-source consumer (2026-12-25)

The original 105-item implementation and behavioral review remains complete.
The separate distribution follow-up verifies use without an adjacent checkout
or a consumer path dependency. Publication to a package registry is deliberately
out of scope.

- [x] Resolve an independent manifest from the public Git repository at one full
  revision, using the same source for the two foundation locale patches; preserve
  locked registry versions and reject local package substitutions.
- [x] Document one-revision Git and path usage, the consumer-root patch
  requirement, and concrete registry packaging blockers.
- [x] Execute the Git-only external consumer profile through the targeted public
  boundary GitHub Actions workflow, confirm the resolved source identities,
  owner-neutral package graph and all six exact runtime test invocations, and
  record the tested revision and result.

Local metadata resolved at `6bfbf550d36dcdf21e5e5d9b4eec353f75e6d93e` from a
fresh Git dependency checkout outside the SDK workspace, including patched
`fluent-bundle` and `fluent-syntax` and the SDK foundation. After refreshing
main, the final workflow's manifest generator and graph checks also passed
against `c5bc21e86f4056da229c8b696c2f178c350ce8c2`, followed by locked
metadata resolution. The copied SDK lock
is only a reproducible version seed: its path identities are translated to
the one Git source and the independently resolved consumer lock is checked
before tests. The new CI profile repeats the existing private-schema,
typed request, response and strict event evidence with direct Core and Events
contracts from the same Git revision. No Rust test execution is inferred
from metadata. Local `cargo package --offline --no-verify -p rustok-test-utils`
rejected the manifest because `rustok-api` has no version requirement. The
other three direct foundation paths likewise omit versions. Enabling registry
publication requires a coordinated foundation release and compatible locale
distribution; neither version-only manifest edits nor a publish command are
part of this follow-up.

The targeted [public boundary run 51806454408](https://github.com/RusTokRs/RusTok/actions/runs/51806454408)
on `d02a4238b60f0a6c6621ddfb268952aeb474cc8a` passed **193 Rust
test invocations**, zero failed or ignored. All seven independently resolved
Cargo profiles passed, including the six exact Git-only cases:

- default transaction fallback rejection;
- recorder diagnostic redaction;
- dispatch fence rejection and cancellation;
- malformed envelope rejection;
- strict fixture transaction fallback rejection;
- caller-owned private schema, typed requests, rollback and response evidence.

The job log confirmed the utility, Core, Events, API and both Fluent patches
resolved and compiled from the exact pinned Git source, no stock module
implementation or unapproved registry version entered the graph, and both
Core and utility fallback features were disabled. Scoped formatting, seven
Python architecture regressions, dependency and feature graphs, doctests
and all-feature library Clippy passed. [Workflow Quality](https://github.com/RusTokRs/RusTok/actions/runs/51806454394)
passed; the separate [repository ruleset run](https://github.com/RusTokRs/RusTok/actions/runs/51806454382)
was cancelled, not counted as verified. The original 105-item plan and all
three distribution follow-up items are complete (108 checked items).
Registry publication and other untested integration scopes remain separate.
This final plan update is documentation only; the runtime evidence refers to
the code revision above.

## Follow-up: first-time Git dependency resolution (2026-12-25)

The 108 completed implementation and pinned-distribution checks are retained.
The additional scope is a new edition-2024 external project that has none of
the SDK's resolved dependency versions. Registry publication remains separate.

- [x] Resolve a new consumer manifest with resolver 3 and the SDK's declared
  minimum Rust version, without copying or rewriting the platform Cargo.lock.
  Inspect the selected Git source and both foundational locale patches.
- [x] Extend the targeted public-boundary workflow with a separate
  `git-fresh` profile, keeping the seeded profile's exact registry version
  guard intact, and provide a consumer lock/manifest/test artifact for
  reproducibility. Document the first-use recipe and limits.
- [x] Verify the fresh profile's six exact runtime cases through GitHub
  Actions, unchanged lock checksum after all six tests, uploaded reproducible
  consumer and all existing public profiles. Record the tested revision,
  fresh lock identity and counts.

Local fresh metadata resolution at `edfaaba52619901b1af961c431e312fbb1553f5b`
selected 458 lockfile packages (398 host-resolved packages), with 63 registry
package/version pairs not present in the platform lock. This is real
resolution evidence for an independent project, not a successful compilation
or runtime claim. The fresh profile consumes the manifest's semver
requirements, asserts lock absence before resolution, admits the exact Git
source and crates.io checksummed packages, verifies the owner-neutral host
dependency graph and strict/default feature selection, then runs with
`--locked`. The generated manifest, lock, lock checksum and public integration
test sources are retained as an Actions artifact with 14 days requested
(subject to GitHub's actual retention). The source
workflow still preserves locked-version admission in the seven seeded
profiles. No registry package has been published, no new dependency versions have
been forcibly pinned for third-party consumers, and no future registry
compatibility or full feature-matrix claim follows from a single fresh graph.

The [public boundary run 51809891782](https://github.com/RusTokRs/RusTok/actions/runs/51809891782)
on `a197faea9973cef323058806294304fc98fa7214` passed **199 Rust test
invocations**, zero failed or ignored, including the seven seeded profiles
and all six exact fresh Git cases. The job confirmed an absent initial lock,
458 resolved lock entries, the exact pinned Git source including both Fluent
patches, owner-neutral host dependency closure, and strict/default features
with both utility and Core fallback disabled. All five event probes and the
private-schema/typed request/rollback/response case passed on the freshly
resolved graph. The generated consumer lock's SHA-256 was
`a682354a75aca9258966b887f8021d2dabcbe63fe7b5782c4a52d41b9fe3530c`;
the checksum check passed after the tests.

The [reproducible consumer ZIP](https://github.com/RusTokRs/RusTok/actions/runs/51809891782/artifacts/17859380008)
(artifact ID `17859380008`) uploaded five files successfully: Cargo.toml,
Cargo.lock, lock.sha256 and the two integration test sources. Artifact ZIP
SHA-256: `542c9d19b72a109b4efa0a5b34e4f02eda0f34a71b6fc0c383dd7b734b0d0da8`.
Although the workflow requests 14 days, GitHub reports that this specific
artifact expires at 2026-12-28 15:50:27 UTC. It is temporary evidence and
a reproducible example, not a permanent release.

Scoped formatting, seven Python architecture regressions, dependency/feature
guards, doctests and all-feature library Clippy passed.
[Workflow Quality](https://github.com/RusTokRs/RusTok/actions/runs/51809891664)
and the [repository ruleset contract](https://github.com/RusTokRs/RusTok/actions/runs/51809891634)
also passed. All 111 plan checklist items are closed for the scoped work.
Registry publication and untested integration/feature scopes remain separate.
This last plan update is documentation only; the runtime evidence refers to
the exact revision above.

## Follow-up: public SDK CI trigger coverage (2026-12-25)

The previous 111 implementation, verification and distribution items remain
complete. This follow-up covers automatic scheduling of the existing scoped
public verification when its own source inputs change, not every repository
workflow or a registry release.

- [x] Compare the utility's transitive local SDK dependency closure with the
  public boundary workflow's push paths; include workspace manifest/lock,
  toolchain/config, both Fluent patch packages, all resolved foundation package
  directories, public contract source and relevant verification inputs.
- [x] Remove the duplicate hard-coded workflow toolchain selection, derive it
  from `rust-toolchain.toml`, pass it explicitly in detached consumers, and
  add the six positive/negative regression cases for the trigger contract.
- [x] Confirm the eight actual resolved consumer profiles cover exactly the
  intended push paths, the six trigger regressions and 199 scoped Rust test
  invocations pass, and record the exact GitHub Actions evidence.

The prior trigger list named only parts of Core plus utility source/tests and
some checks. It could miss a foundation manifest, source or embedded locale
change, a root dependency update, or a toolchain change. The new trigger
guard derives the exact directory union from actual Cargo metadata across
all eight detached profiles rather than assuming all packages in the
workspace are SDK dependencies. In particular, only the published Cache port
is included, not its owner's implementation or other module runtimes. It
fails on missing or unjustified paths, including broad module globs and
plan-only evidence paths that would recursively trigger this workflow.
The utility's `CRATE_API.md` is included because the contract test reads it.
The other SDK roots have directory-wide patterns so build scripts and embedded
assets are not lost; workspace lock changes deliberately trigger the seeded
version checks. Toolchain selection is now sourced from the exact checked-out
file and explicitly applied outside the checkout.

Local static manifest traversal identified ten SDK package directories
(including the utility) and 24 exact trigger paths; all six new Python
regressions, seven architecture regressions, canonical toolchain extraction
and workflow shell syntax passed. The local manifest traversal is not actual
Cargo-resolved graph or GitHub dispatch evidence. A workflow-file push
naturally launches the affected scoped job; the trigger contract verifies
matching dependency paths without making artificial production-source commits.
Registry-only changes still require manual dispatch; the job does not promise
continuous registry drift polling or all-platform runtime coverage.

The [public boundary run 51813714511](https://github.com/RusTokRs/RusTok/actions/runs/51813714511)
at `c34460293602ba388dc30f85510758dc8735a669` passed **199 Rust test
invocations**, zero failed or ignored, six trigger-contract and seven
architecture Python regressions, the dependency/feature checks, formatting,
doctests and all-feature library Clippy. The actual metadata union reported
`Public SDK trigger coverage: 24 exact paths across 8 resolved consumer profiles.`
The pinned toolchain was Rust 1.100.1; the fresh consumer started without a
lock, generated 458 lock entries and passed the post-test checksum check
(SHA-256 `eabac18e4bcd19d5db855e10a637b77550cc999a005e6e703801ec756dbed25d`).
Its [artifact](https://github.com/RusTokRs/RusTok/actions/runs/51813714511/artifacts/17859488482)
(ID `17859488482`, 33,900 bytes, ZIP SHA-256
`3a4b418beea3ce853561010680e07183dec23bb009c51af7ac35fcbd4aa64b9c`)
is retained until 2026-12-28 16:21:19 UTC according to GitHub.
[Workflow Quality](https://github.com/RusTokRs/RusTok/actions/runs/51813714566)
and the [repository ruleset contract](https://github.com/RusTokRs/RusTok/actions/runs/51813714529)
passed. All 114 plan items are now closed at this scope. This evidence update
is documentation only; the tests ran on the exact code revision above.

## Follow-up: fresh combined Git consumer (2026-12-25)

The earlier 114 items remain complete. Individually verified opt-ins and a
fresh default Git resolution do not prove that a third-party project can
activate every optional adapter on a single independently resolved graph.

- [x] Add a ninth detached profile, `git-fresh-all`, with resolver 3,
  the declared Rust minimum, semver requirements, the exact remote SDK
  source and both locale patches. Require all four public opt-ins and
  reject unintended feature/source identities, concrete owner dependencies
  and compare the prior eight generated manifests and lock seeds unchanged.
- [x] Configure all 28 existing external contract cases to execute on that one graph:
  13 Translation, three Axum, two RSA/JOSE, nine event contracts (including
  explicit fallback acceptance and strict fixture rejection), and one
  owner-private schema/typed request/rollback/response case. Require exact
  per-target counts and lock checksum stability; retain a separate artifact.
- [x] Verify the nine-profile graph union, all 28 combined cases and the
  entire scoped workflow on GitHub Actions, including the separate artifact
  and existing strict/default and seeded profiles. Record exact evidence.

The combined consumer is test-only, with no inherited Cargo.lock or local
SDK paths. The local consumer feature explicitly forwards
`test-transport-fallback` so its event tests exercise the opt-in branch.
The workflow validates the utility's complete feature set and checks the
optional adapter edges, including the Git identity of the Translation
contract. The other eight profiles remain independent; enabling fallback in
this ninth graph must not weaken the strict fixture's semantics. No new
production dependency, public fixture type or module-specific schema is
introduced. Local source verification confirmed the eight prior manifests
and lock seeds were byte-identical to their previous generated versions.
The ninth manifest generated without a lock and declared all intended
same-revision Git dependencies, patches and mapped features. Workflow YAML,
shell and Python syntax, the six trigger-contract and seven architecture
regressions, locked workspace metadata, architecture dependency guard and
staged remediation gate (without local Rust tests) passed. Actual combined
resolution and execution are verified below.
This is one pinned Git revision and one fresh combined graph,
not an exhaustive feature powerset, registry publication or a real broker
integration.

The [public boundary run 51817392111](https://github.com/RusTokRs/RusTok/actions/runs/51817392111)
on `9e6ca7dd5002b886628b16476cda814d50195d62` passed **227 Rust test
invocations**, zero failed or ignored, including all 28 combined cases
with exact counts of 13 Translation, three Axum, two RSA/JOSE, nine event
contracts and one private-schema consumer. The job verified the explicit
fallback acceptance and strict fixture rejection in the same graph, wrong-key
and malformed/tampered signing rejection, exact adapter edges and pinned
Git identities (including Translation and both locale patches), and the
owner-neutral dependency closure. The fresh default consumer continued
to reject unsupported writes without either fallback feature. The actual
metadata union reported `Public SDK trigger coverage: 24 exact paths across 9 resolved consumer profiles.`
All six trigger regressions, seven architecture regressions, formatting,
doctests and all-feature library Clippy passed.
[Workflow Quality](https://github.com/RusTokRs/RusTok/actions/runs/51817392088)
and [repository ruleset contract](https://github.com/RusTokRs/RusTok/actions/runs/51817392079)
passed.

Both fresh consumers started without Cargo.lock; both generated locks passed
the post-test checksum validation:

| Profile | Lock entries | Lock SHA-256 | Reproducible artifact |
| --- | ---: | --- | --- |
| Strict/default | 458 | `3b8bb97376c71cbcb4fea3527298f726ea964da467e9620d84bbfbd9d566be66` | [17861591236](https://github.com/RusTokRs/RusTok/actions/runs/51817392111/artifacts/17861591236) |
| All four opt-ins | 478 | `ccff4c082a910f052a2eafbcbb777254620ae845ca2674da1104f53df7f65469` | [17861197500](https://github.com/RusTokRs/RusTok/actions/runs/51817392111/artifacts/17861197500) |

The default ZIP is 33,896 bytes (SHA-256
`4b189d166b3c507f0fd5814136caa76223a487ee072145e631cc1f57af8a9a81`);
the combined ZIP is 43,214 bytes (SHA-256
`ccc3d7d4a7d0135d48d4ed1cb800e54fc6fa71b6ba1745ce5bf877d3dfa31db3`).
GitHub reports both artifacts expire on 2026-12-28 16:51:11 UTC.
All 117 scoped plan items are now closed. This final evidence update is
documentation only; the runtime proof refers to the exact code revision above.

## Verification

Run focused Rust checks through GitHub Actions at the exact tested checkout;
local static metadata, formatting and boundary gates are separate evidence.
Record revision, features, command, executed count, skips and failures per
step. A filter matching zero tests or an unavailable service leaves the
corresponding check open.

| When | Scoped checks |
| --- | --- |
| Shared crate | `cargo test --locked -p rustok-test-utils --lib --test contract_surface`, then `cargo test --locked -p rustok-test-utils --doc`. Include new integration targets explicitly: `--test response --test fixtures --test events --test event_trace --test calls`. |
| Feature isolation | `cargo test --locked -p rustok-test-utils --lib --features jwt`. Compare the default and opt-in dependency graphs. |
| SQLite baseline | `cargo test --locked -p rustok-test-utils --lib test_setup_test_db -- --include-ignored`. After resolving the skip, require it in the ordinary run. |
| Blog | `cargo test --locked -p rustok-blog --test post_edit_transport` |
| Digital Keys | `cargo test --locked -p rustok-digital-key --lib bridge_router_bounds_receipt_and_delivery_to_the_authenticated_oauth_client` plus the new replay cases |
| PostgreSQL fixture | `cargo test --locked -p rustok-test-utils --test postgres_fixture -- --ignored` and the serial `--test postgres_acquisition -- --ignored --test-threads=1` on an explicitly disposable job-local server only. |
| Child process fixture | `cargo test --locked -p rustok-test-utils --lib postgres_fixture::child::tests::` in the targeted child-output workflow. |
| Public adapter profile | Use `test-utils-public-boundary.yml` for separately resolved path, seeded Git and fresh Git consumers and exact default/opt-in Translation, RSA and Axum targets. |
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
