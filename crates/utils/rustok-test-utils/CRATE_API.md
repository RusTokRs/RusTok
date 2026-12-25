# CRATE_API: rustok-test-utils

## 1. Architectural Role & Boundary Enforcement

`rustok-test-utils` owns test harnesses, in-memory/Postgres database helpers, mock event infrastructure, and identity fixtures for built-in and independently authored RusToK modules:
- **Dev-Only Dependency:** Dev-only dependency; never linked into production server binaries or customer-facing runtime distributions.
- **Isolated Test Databases:** Database fixtures create fresh SQLite in-memory databases without owner schemas, or supervised exclusively acquired PostgreSQL test databases on disposable servers. Consumers supply migrations and concrete domain prerequisites.
- **Zero Raw Broker Requirements:** Tests record domain events via `MockEventTransport` without spinning up external message brokers (Iggy, RabbitMQ).
- **Owner-neutral foundation:** No dependency on a stock module implementation, host, broker, or storage adapter. Shared identity values (`UserFixture`, `TenantFixture`) are not persisted entities; consumers supply all domain schemas, aggregate fixtures and expectations. Foundation and public port contracts are allowed.

---

## 2. Public Surface & Data Structures

### Primary Modules
- `db`: Database setup, migration execution, and schema assertions.
  - `setup_test_db() -> DatabaseConnection` and
    `setup_test_db_with_migrations::<M>() -> DatabaseConnection`
  - `try_setup_test_db()`, `try_setup_test_db_with_migrations::<M>()`,
    `try_with_rollback(&db, callback)`: fallible forms of the corresponding
    setup/rollback helpers returning
    `DatabaseFixtureError` (Connect, PendingMigrations, ApplyMigrations,
    Begin, Rollback). Default Display/Debug and error chains are redacted;
    `driver_error()` exposes the original driver error deliberately.
    The convenience wrappers `setup_test_db`,
    `setup_test_db_with_migrations`, `with_test_transaction` and
    `with_rollback` fail the test on a fixture error.
    Callback output, including a returned owner rejection, is returned only
    after explicit rollback succeeds. Cancellation and callback unwind rely
    on the driver's transaction drop, not a successful explicit result.
  - `connect_postgres(...) -> Result<DatabaseConnection, DbErr>`
  - `create_postgres_database(...)` / `drop_postgres_database_if_exists(...)`
  - `unique_postgres_database_name(...)` / `postgres_database_url(...)`.
    URL replacement uses the parsed path and strips all decoded `dbname`
    overrides while preserving other connection settings; malformed URLs
    and fragments are rejected without including credentials.
  - `assert_postgres_table_missing(...)` / `assert_postgres_column_missing(...)`:
    exact raw names in the public catalog, independent of SQL identifier
    folding and observer grants. Dropped column slots are not live columns.
  - `assert_postgres_column_contract(...)` validates information-schema
    type/nullability; an inaccessible or missing row is a failed assertion.
  - `wait_for_postgres_blocked_statement(...)` requires a positive blocker
    PID and a nonblank statement fragment.
- `postgres_fixture::with_postgres_database(admin_url, name, work)`: supervised
  fixture lifecycle for explicitly disposable PostgreSQL servers. Only successful
  exclusive creation grants ownership. The callback receives `PostgresDatabase`,
  whose registered direct child processes are terminated and reaped before
  primary and replica pools close and the owned database is dropped.
  Use `PostgresDatabase::connect_single_session().await` for a registered
  one-connection pool with bounded connect/acquire timeouts when a lock
  witness needs connection-local identity; `connect().await` remains the
  general independent replica-pool API. Each primary/replica connection
  checks the actual current database against its exclusively owned name
  before it is exposed. Pool admissions seal before cleanup; in-flight
  openings settle or cancel while registered pools remain supervised,
  and escaped handles reject new connections even if the name is reused.
  The raw URL is not an ownership token and must not be reused after teardown.
  Use `PostgresDatabase::spawn_child(&mut tokio::process::Command)` rather than
  spawning detached children. The returned `PostgresChild` supports cancellable
  `wait`, non-exit-blocking `try_wait` status probes, explicit bounded
  `terminate` (including intentional service restart),
  and consuming `wait_with_output` with concurrent piped output collection.
  Direct children are the default. For a trusted command that owns descendants,
  `PostgresDatabase::spawn_child_with_completion_contract` requires explicit
  `confirm_descendant_completion().await` after successful exit and its own
  completion proof. Without confirmation, the supervisor reaps the direct
  child but retains all acquired databases and returns typed
  `CleanupFailure::UnconfirmedDescendantCompletion`. It never enumerates or
  kills unknown grandchildren. `require_external_completion()` provides
  the same fail-safe retention obligation for opaque owner-managed runtime
  operations; confirm only after verified drain/shutdown.
  `try_require_external_completion()` rejects closed admission; the existing
  infallible registration wrapper fails loudly for an expired fixture.
  Child spawn and external completion admission seal atomically before
  the supervisor drains registrations. A retained handle cannot register
  work behind the cleanup snapshot. Status/output observers release the
  process mutex while waiting, so termination can proceed; ordinary wait
  closes managed stdin to preserve EOF protocols.
  `wait_with_output_bounded(limit)` drains
  remaining pipes with a per-stream byte limit. Collection is single-use,
  including after overflow or cancellation; retries return `InvalidInput`
  rather than claim lost bytes were empty. Status and cleanup remain owned.
  `take_piped_io().await` transfers configured stdin/stdout handles to an
  interactive test without transferring registered process ownership.
  `take_stdin().await` takes only the configured control pipe, leaving stdout
  and stderr available to bounded output collection; `id().await` observes
  the registered process ID without granting external signal authority.
  If a child cannot be confirmed reaped, `CleanupFailure::ReapChild` retains
  the owned database for operator recovery rather than racing the process. Work errors, panics, and cleanup errors are retained separately.
  Default Display/Debug identify the fixture, stage and cleanup count without
  dumping driver or work payloads; typed primary and cleanup fields remain
  available for deliberate inspection.
  Cancellation aborts the worker and leaves the supervisor responsible for
  cleanup while the Tokio runtime remains alive. Caller cancellation does
  not interrupt an already submitted CREATE: the supervisor waits for
  acknowledgement, up to its independent 30-second budget. A
  `FixtureFailure::CreateTimedOut` means the outcome is uncertain, not
  successful acquisition or proof of absence. Such a name is excluded from
  confirmed ownership and automatic DROP; inspect it on the disposable
  server before any operator recovery. A successful CREATE is confirmed
  before caller cancellation can trigger cleanup. Whole-process/runtime failure
  can leave resources for operator recovery; the error identifies the fixture
  by name. Never drop a database to make room for creation.
- `postgres_fixture::with_postgres_databases(admin_url, [name_a, name_b, ...], work)`: one
  supervisor and one worker for a nonempty distinct-name group on the same explicitly
  disposable PostgreSQL server. The worker receives a fixed-size array of
  `PostgresDatabase` handles in requested order. Exclusive successful CREATEs are recorded
  separately; partial acquisition rolls back only confirmed names. All handles share a
  direct-child registry. Seal pool admission, reap every child, close all
  registered pools, then drop confirmed databases
  in reverse acquisition order. Unconfirmed child reaping retains every confirmed database.
  `PostgresFixtureGroupError` reports requested/confirmed names, failing acquisition name,
  typed primary and named cleanup errors with redacted default diagnostics. Do not nest
  independent supervisors for workloads spanning databases.
- `postgres_fixture::with_postgres_databases_from_template0(admin_url, names, work)`:
  the same group supervisor with an explicit fixed PostgreSQL `TEMPLATE template0`
  acquisition policy for migration comparisons. This excludes additions to the
  default template without accepting a caller-provided SQL template or weakening
  confirmed ownership, cancellation, process settlement or cleanup rules.
- `calls::ExpectedCalls`: owner-local port expectations, exact typed input
  and per-call result, shared cloneable recorder and fixture-local teardown.
  Unmatched calls fail before yielding a result; unused required expectations
  and ignored unmatched calls fail at teardown. Closing/dropping the owner
  closes escaped handles even during unwinding. A poisoned recorder fails
  closed with a typed redacted error; `remaining()`, `unexpected()`,
  `is_poisoned()` and `is_reentrant()` expose counts/state without
  formatting consumer data. Repeated identical inputs consume expectations
  in order. Comparisons serialize matching under the recorder lock;
  same-thread reentry (including a cycle through another recorder) rejects
  and closes the affected recorder, with every rejected invocation counted.
  Equality must not wait for another thread that needs the same recorder.
  Matched input destructors execute after releasing the lock. Never treats a matched call as a durable
  effect or intercepts clients that were not injected with the recorder.
- The default feature set is empty. Unsupported transactional writes reject
  by default. The explicit `test-transport-fallback` feature forwards to Core
  only for deliberately non-durable mock publication; a recorded envelope
  can survive transaction rollback. Strict append, root writer and write-once
  methods always reject a nontransactional transport. The default public
  helper is strict even when both features are unified. Only the explicit
  `mock_non_durable_event_bus` constructor permits the selected compatibility
  path. Real commit/rollback evidence always requires an actual transactional
  writer.
- `events`: Event bus mocking and assertion helpers.
  - `MockEventTransport`: Implements `rustok_core::EventTransport` with
    `ReliabilityLevel::InMemory` and no transactional-write capability.
    Both envelope kinds pass the canonical registered-schema validator
    and any active dispatch fence before recording. Invalid envelopes
    return redacted validation errors; rejected or cancelled admission
    leaves no recorded event. The inherited `publish_batch` is sequential
    and non-atomic: a failed batch retains the accepted prefix, not the
    rejected envelope or untouched suffix.
  - `MockEventBus`: Wraps the canonical in-memory `rustok_core::EventBus`.
    Attempts and accepted snapshots share attempt admission order, not
    necessarily concurrent subscriber receipt order. Join publishers before
    asserting final acceptance. Trace callbacks may inspect or clear the
    recorder; clearing removes pending attempts, not queued messages, and
    an old send cannot restore a cleared attempt. Domain fixture selectors
    accept canonical names and PascalCase derived from dot/underscore
    separators, retaining the earlier dot-only alias. Contract names remain exact.
    Channel capacity limits pending subscriber messages, not history.
    A lagged receiver can lose messages even when every send was accepted;
    history is retained until explicit clear or fixture drop.
  - Recorder `Debug` (compact and pretty) includes only stream/attempt/
    acceptance counts. Contended or poisoned recorder locks yield an
    unavailable marker without waiting or exposing partial records. Explicit
    envelope accessors still return full typed evidence for owner assertions.
    Core's no-subscriber trace records the canonical event type, not its
    payload.
  - `mock_event_bus() -> MockEventBus`
  - `mock_transactional_event_bus() -> TransactionalEventBus` is strict
    independently of Cargo features.
  - `strict_mock_transactional_event_bus() -> TransactionalEventBus` is the
    same strict API with explicit call-site intent. For caller-owned records,
    pass the transport to `TransactionalEventBus::new_strict`.
  - `mock_non_durable_event_bus() -> TransactionalEventBus` is available only
    with the utility compatibility feature, and explicitly chooses the
    Core test fallback. It is never commit evidence. The historical Core
    `new` constructor remains feature-dependent for other, unmigrated
    direct transport callers.
- `response::ResponseCheck`: dependency-neutral HTTP response assertions. Supply
  the expected and actual status, content type, bounded body collection result
  and byte limit. Check scalar/typed JSON, JSON pointers, explicit null or
  absence, empty bodies, UTF-8 text and binary media types. Diagnostics contain
  only static operation labels, assertions and expected pointers, never decoder
  messages or response bytes. Enforce HTTP status 100–599, parse one concrete
  media type and validate parameters (including quoted values; reject duplicate
  names and combined fields). Reject duplicate object member names recursively
  before materializing a parsed value; exact JSON pointers distinguish absent
  members/indices from invalid array index syntax and traversing a scalar/null.
  Collection must enforce the limit before buffering. This is a strict test
  admission policy for [JSON interoperability](https://www.rfc-editor.org/rfc/rfc8259.html#section-4),
  [JSON Pointer](https://www.rfc-editor.org/rfc/rfc6901.html#section-4) and
  [HTTP media types](https://www.rfc-editor.org/rfc/rfc9110.html#section-8.3).
  For a raw GraphQL response, first use `ResponseCheck::json::<Value>()`;
  a caller-supplied already parsed Value cannot recover duplicate member evidence.
- `response::axum::collect` (opt-in `axum` feature): bounded stream collection
  against the exact HTTP status, explicit media types and header assertions.
  Enable this test dependency only for a consumer that uses Axum.
  The external mounted-router contract exercises the public API in a
  separately resolved Axum-only adapter profile.
- `response::GraphqlCheck`: accepts a serialized single GraphQL envelope from
  the consumer's schema or HTTP host; validates response members, nonempty
  errors when present, missing/null data only with errors, and error metadata
  shape before assertions (see [GraphQL response contract](https://spec.graphql.org/September2025/#sec-Response)).
  Asserts error counts, codes and paths independently from typed data,
  null and absence. This helper does not mount
  a schema or host and does not establish authentication coverage.
- `fixtures`: Builder patterns for shared identity and tenancy values.
  - `UserFixture`: Creates test users (`admin`, `super_admin`, `customer`, `manager`).
  - `TenantFixture`: Creates multi-tenant workspace records.
- `jwt` (opt-in feature): Fresh owner-neutral RSA-2048 PEM key material.
  - `RsaKeyPairFixture::generate() -> Result<Self, KeyGenerationError>`,
    `public_pem()` and `private_pem()` (test material only).
  - The consumer chooses purpose identities, key IDs, document encoding and
    rotation expectations. No fixed ring schema, embedded private keys,
    global signer cache, production wiring or external executable.
  - A separate external JWT-only profile signs and verifies the consumer's
    own claims using its own JOSE dev dependency; mismatched keys, tampered
    signatures, malformed PEM, public-only signing and unapproved algorithms
    must reject. The utility verifies RSA-2048 PKCS#8/SPKI round-trip and
    matching public identity in its tests. This is in-memory test material,
    not a production key store, private-memory erasure guarantee or policy
    for caller-created copies. No signing library is added to the utility.
- `translation` (opt-in feature): Shared change-feed and text-bound conformance
  assertions for seeded, quiescent public Translation target provider fixtures.
  The base profiles do not activate `rustok-translation-targets`.
  - `assert_change_cursor_replay(provider, context)` checks page bounds,
    provider descriptor/identity, cross-page ordered replay and terminal
    checkpoints. It cannot discover an omission duplicated in both walks
    without independent expected data. `assert_change_cursor_replay_exact`
    also compares both walks with the caller-supplied ordered facts.
  - `assert_progress_facts(provider, context, request, expected)` checks
    canonical counter invariants and exact seeded facts, including an
    opaque checkpoint when supplied by the owner.
  - `assert_trimmed_patch_text_bounds(provider, context, patch, field_key,
    max_characters, required)` verifies Unicode trim, required/optional blanks,
    internally consistent validation evidence with exact error severity and
    field, and apply rejection with an exact issue-code token. Invalid
    descriptor, patch, identity or required context is rejected before the
    call. Boundary probe allocation is limited to 2 MiB (not owner policy).
    Assertion failures do not dump change identities, cursor tokens, owner
    validation messages or successful apply receipts.
  - Each awaited provider call has the caller's nonzero per-call deadline;
    pending or late results cannot claim success. Provider-returned typed
    port failures within the deadline propagate unchanged. Owner-specific
    tests still stage real concurrent transactions and verify late commits.
- `helpers`: Security context generators, test IDs, and assertion macros.
  - `super_admin_context()`, `admin_context()`, `manager_context()`, `customer_context()`, `user_context(role, id)`
  - `unique_test_id()`, `unique_email()`, `unique_slug()`: full UUID v4 suffixes, not truncated random prefixes. The consumer owns domain length constraints; TenantFixture also uses the complete UUID for its default slug.
  - `wait_for(condition, timeout)`: one check for zero timeout; for nonzero
    timeout the successful observation must complete by the Tokio deadline.
    Synchronous predicates must be nonblocking; they cannot be interrupted.
  - `with_roles`: an empty matrix fails rather than falsely passing; each
    selected role receives a fresh authenticated User actor.
  - `json_payload` and default Debug on built identity fixtures omit caller
    serialization errors, identifiers and arbitrary supplied settings/strings.
  - Macros: `assert_ok!`, `assert_err!`, `assert_error_type!`, `assert_permission_scope!`. Result assertions return typed payloads without imposing Debug or printing unexpected values. `with_roles` is an async function.

---

## 3. Error Contracts & Edge Case Guarantees

- **Migration Isolation:** Migrated SQLite fixtures use one connection. Plain fixtures keep up to five connections with a UUID-named shared memory database for existing concurrent callers. Each fixture has a separate schema; `with_rollback(&db, async |txn| ...)` explicitly rolls back before a subsequent read.
- **PostgreSQL Fixture Ownership:** Names use fresh UUID suffixes within the 63-byte identifier limit. Exclusive successful creation establishes ownership; force-drop only an owned database. Do not drop before creation.
- **Deterministic Event History:** `MockEventTransport` preserves insertion order within each stream under its recorder lock. `MockEventBus` snapshots preserve attempt admission order, not necessarily concurrent subscriber receipt order.

---

## 4. Concurrency & Concurrency Models

- **Mutex-Protected Recorders:** Clones of a recorder share one lock and ordered stream snapshots; fresh recorders are independent. The transport exposes full domain and contract envelopes, including tenant and actor metadata.
- **Independent SQLite Fixtures:** Separate in-memory names isolate migration state without a process-wide setup lock.

---

## 5. Audit History & Verification Evidence

- **Phase FS-09 Component Audit (2026-10-31):**
  - Standardized `Cargo.toml` (`version.workspace = true`, `edition.workspace = true`, `license.workspace = true`, `rust-version.workspace = true`, `readme = "README.md"`, `repository.workspace = true`, `[package.metadata.docs.rs]`).
  - Verified 6 Universal Logic Dimensions across database utilities, mock event bus, and fixtures.
  - Standardized `CRATE_API.md` and verified contract tests:
    - `cargo test -p rustok-test-utils --lib`: 15 passed, 1 ignored (requires sqlite feature in seaorm).
    - `cargo test -p rustok-test-utils --test contract_surface`: 1 passed.
    - 23 passed doctests.
  - Clippy verification: 0 warnings with `-D warnings`.

---

### Historical 2026-12-24 scoped contract verification

[Run 51527714532](https://github.com/RusTokRs/RusTok/actions/runs/51527714532)
at `b2bda88352ebe517b8cbf88b6b73d61db67dadaa` passed all five scoped
jobs: 42 default shared tests, 19 serial reruns, all 26 doctests, 17 JWT
library tests, seven Axum tests, nine Blog and one exact Digital Keys
mounted test, seven Outbox tests plus the separate fallback-disabled
rejection rerun, and three disposable PostgreSQL tests. The two Blog
PostgreSQL owner cases were explicitly ignored in that run. The
[implementation plan](docs/implementation-plan.md#third-scoped-ci-run-the-shared-and-mounted-recipes-passed)
records exact scope and remaining owner evidence. Not a full-workspace
verification claim.

### 2026-12-25 adversarial public SDK verification

The exact revisions, counts and limitations are maintained in
[the implementation plan](docs/implementation-plan.md#final-public-boundary-reconciliation).
The latest completed optional-adapter code revision
`96456e94363fa681930d1bf64b44ce6d68100b4c` passed 186 public Rust
invocations across default, strict and opt-in profiles (including separately
resolved independent Cargo projects), three selected real Translation
owner cases, and six RSA/Auth fixture/owner cases. The separately verified
PostgreSQL and direct-child suites exercise the real disposable server
and process lifecycle; see the precise revisions in the plan. These are
scoped results, not a claim of a workspace-wide defect-free state.

A pinned Git-source consumer must resolve the utility and any direct public
RusToK contracts from the same revision; the consumer-root Fluent patches use
that revision as well. See the [consumer manifest recipes](README.md#independent-module-usage).
Registry packaging remains blocked by the path-only SDK dependencies. The
fresh Git profile resolves with the SDK's declared minimum Rust version,
resolver 3 and no seed lock; the seeded Git profile separately checks exact
SDK-locked registry versions. Both use the generated consumer lock for
runtime tests. A Git resolution is not evidence of published crates or
unrestricted compatibility with newer registry dependencies.

## Minimum Contract Set

### Input DTOs/Commands
- Fixture builders construct values, including explicit overrides for negative tests. The owning domain validates them.
- User-role helpers construct authenticated actor contexts; `super_admin_context()` has a fresh user ID. Use Core’s `SecurityContext::system()` or `public_read()` for distinct trusted-system or anonymous authority.

### Domain Invariants
- Identity/role helpers construct independent test actors and tenant values; they do not prove a real owner authorization decision or tenant-integrity constraint. Those require owner tests.
- No fixture produces invalid UUIDs (e.g. nil UUID) unless explicitly requested for negative test scenarios.

### Events / Outbox Side Effects
- Mock transport implements the canonical Core transport contract and validates platform Events envelopes, not the Outbox implementation. The separate `MockEventBus` wraps Core's in-memory bus. Neither invents a runtime registration mechanism for third-party event families.
- Mock transport accepts and records envelopes in memory. This is not evidence of a durable commit or delivery; the real Outbox adapter owns transaction semantics.
- Transport counts include both streams; domain-only `events_of_type` is retained for existing consumers. `MockEventBus::event_count` counts attempts (including rejections), while `accepted_envelopes` records successful sends. Assert actual subscriber receipt separately.

### Errors / Failure Codes
- Assertion macros preserve typed domain error classes without loss of error metadata.
