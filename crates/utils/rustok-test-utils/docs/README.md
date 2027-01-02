# rustok-test-utils documentation

`rustok-test-utils` provides shared fixtures, mocks, database setup, and
helpers for built-in and independently authored RusToK module tests. It is
test-time support only: it must not contain production runtime or domain
behavior, depend on a concrete module implementation, or assume its schema.
Consumers own their domain fixtures and migrations. The generic helper
accepts those through public interfaces.

See the [independent Cargo setup](../README.md#independent-module-usage)
for pinned Git and local path recipes. Use one Git revision for the utility,
any direct SDK contract dependencies, and both consumer-root locale patches.
The independent test graph must not depend on a stock module implementation
or on the platform checkout being adjacent to the consumer. For a new
edition-2024 consumer, use resolver 3 and the SDK's declared minimum Rust
version; generate its own lock, then run `cargo test --locked`. The
public-boundary workflow includes strict/default and combined-opt-in
fresh-resolution profiles. Each retains its independently resolved manifest,
lock, checksum and tests as a separate artifact. Run the combined consumer
with `cargo test --locked --features test-transport-fallback` to select its
explicit mock fallback; the same graph must preserve strict fixture rejection.
This proves joint availability of the public adapters without a built-in
module implementation, not production registration or durability.
Registry publication requires separate foundation packaging work.

The [public boundary workflow](../../../../.github/workflows/test-utils-public-boundary.yml)
uses the union of its resolved external consumer graphs to verify its main
push path filters. Foundation changes, root Cargo inputs and the canonical
toolchain trigger the same scoped proof. The utility's plan-only evidence
edits do not recursively trigger those tests. Manual dispatch remains the
entry point for checking registry drift without a repository change.


Use it from test/dev dependencies for database, event/outbox, tenancy/RBAC, and
common fixture setup. The active migration and contract work is recorded in the
[implementation plan](./implementation-plan.md). The [HTTP and GraphQL test interface](./implementation-plan.md#mounted-consumer-tests)
is implemented through the bounded public response helpers and explicit
owner-provided mounted fixtures. The source-only planned fluent wrapper
is not a prerequisite for adoption.

For existing consumers, the transport-neutral `response::ResponseCheck`
validates supplied status, content type and bounded collected bytes before
decoding; it does not execute routes or authenticate requests. Status mismatch
diagnostics include the expected and actual numeric status, not payloads.
`response::GraphqlCheck` checks a supplied parsed JSON GraphQL response
value, separating errors from data and null from absence. If starting from
raw JSON bytes, first use `ResponseCheck::json::<serde_json::Value>()` to
reject duplicate members before parsing can erase their evidence.

### Mounted consumer recipe

Enable the shared crate's `axum` feature only as a dev dependency when the
owner test uses an already-mounted router. The owner fixture supplies the
actor, tenant, providers and request; assert the exact status and body contract:

```rust,ignore
let response = router.oneshot(request).await.unwrap();
let collected = rustok_test_utils::response::axum::collect(
    "create record", axum::http::StatusCode::CREATED, response, 1024,
).await.unwrap();
let id = collected.check().json::<uuid::Uuid>().unwrap();
```

For updates with no body, require `collected.check().empty()`; do not treat
invalid JSON as text. For native schema results, serialize the owner response
and separately use `GraphqlCheck::assert_no_errors()` and `data_at()`.
A mounted router with an injected auth context proves the owner transport,
not host authentication middleware. See the Blog
[edit tests](../../../modules/rustok-blog/tests/post_edit_transport.rs)
and Digital Keys [bridge tests](../../../modules/rustok-digital-key/src/controllers/tests.rs)
for actual fixture composition.

For [operation parity](../../../../docs/backend/module-backend-verification.md#api-parity-and-cross-transport-tests),
check each transport before comparing results. For example, the
[Blog edit](../../../modules/rustok-blog/docs/testing.md#operation-mapping)
requires an empty HTTP body and a true GraphQL field. The consuming module
asserts the shared revision and effects. Keep operation names, request
construction, policy, migrations and comparisons in that consumer.

| Consumer | Check at the owner boundary |
| --- | --- |
| [Navigation](../../../modules/rustok-navigation/docs/implementation-plan.md#public-menu-api-comparison) | Mount a public GET and execute the same GraphQL selection. Compare menu identities and fields. A hidden translation and a rejected channel have different error contracts. |
| [Commerce](../../../modules/rustok-commerce/docs/implementation-plan.md#storefront-cart-context-api-comparison) | Check the patch response, observe Cart through its owner service and read through the other API before the next patch. Repeat in reverse on a fresh store. |
| [Blog](../../../modules/rustok-blog/docs/testing.md#case-selection) | Separate a replayed acknowledgement from the current article. Check stored receipts, revisions and events, including confirmed refusals. |

For generated tests, start with a supported operation and a known
expectation. Use `response::axum::collect` with a body limit for routed HTTP
and `response::GraphqlCheck` for schema responses. Verify the wire status,
data shape and errors before checking the projected business values.
Keep explicit GraphQL field aliases, domain-specific null behavior,
authority and effects beside the consuming operation. Omit reverse writes
for a read-only operation and replay for a command without that guarantee.

The [independent HTTP fixture](../tests/external/axum_consumer.rs) executes its
own router without a listener, verifies typed data, null/absence and exact
headers, and rejects duplicate headers/content types, wrong status and body
overflow. This is a public adapter proof, not platform authentication or
host admission.

SQLite fixtures start empty: schema and data belong to the consuming
test. Use `db::try_setup_test_db`, `try_setup_test_db_with_migrations`
and `try_with_rollback` for typed redacted errors and deliberate
`driver_error()` inspection. The convenience wrappers fail the test on
fixture errors. Explicit rollback must complete before returning the
callback output; after cancellation or unwind, transaction Drop belongs
to the driver and no explicit success result exists.

`db` also owns bounded PostgreSQL connections plus validated isolated-database
names, URL replacement without `dbname` overrides, raw create/force-drop,
exact relation/column absence via catalogs, and column type/nullability
assertions via information-schema. Prefer `postgres_fixture::with_postgres_database` for
an explicit disposable server: it reaps registered direct children, closes
registered replica pools and drops only an exclusively created database,
including on failure or cancellation. For lock observations needing
a single physical session, use `PostgresDatabase::connect_single_session().await`
so even a retained pool clone is closed during supervised cleanup. The
supervisor verifies the connected database identity and seals replica pool
and child/runtime admission at teardown. Caller cancellation does not
interrupt an outstanding CREATE; a separate 30-second supervisor limit
reports typed uncertain creation and never force-drops an unconfirmed
name. Inspect uncertain outcomes on the disposable server before operator
recovery. Spawn subprocesses with
`PostgresDatabase::spawn_child`; use `PostgresChild::try_wait().await` for a
readiness-loop exit probe without relinquishing ownership. A failed reap retains the database and
reports a typed cleanup error. A trusted nested process may use the explicit
completion contract; missing successful exit and verified descendant
completion retains the owned database group even after direct-child reap.
The supervisor never promises to enumerate or kill unknown grandchildren.
Use `require_external_completion` before opaque owner-managed runtime work
(or `try_require_external_completion` for explicit closed-admission
rejection); only verified owner drain/shutdown permits confirmation,
otherwise databases are retained with a typed cleanup failure.
Bound captured streams using `wait_with_output_bounded`. Collection is
single-use; after an unsuccessful or cancelled collection, use status probes
or explicit termination rather than collecting again. Pending exit and
output observers release the process lock while waiting; cleanup retains
termination authority. Interactive tests
can take the configured stdin/stdout with `take_piped_io` without taking
ownership of the process. EOF-controlled hosts that retain bounded output
capture use `take_stdin`; `id` observes the registered direct process ID
for identity assertions, not arbitrary signalling. For a test using multiple databases or
processes across independent database owners, use `with_postgres_databases` with
a fixed array of distinct names, rather than nesting independent supervisors.
One worker and shared child registry prevent early deletion of a sibling database.
Use `with_postgres_databases_from_template0` for migration comparisons requiring
pristine PostgreSQL databases; it uses the identical acquisition and cleanup
supervisor, with only the fixed template changed.
Do not use this helper against a production server. A whole-process or runtime
shutdown may leave database recovery to the maintainer.

Use the empty default feature set for ordinary public fixtures. The mock
transport reports `InMemory` and no transactional-write capability. Owners
that deliberately test the non-durable publish-in-transaction fallback must
opt in on their dev dependency, forwarded to canonical Core (not Outbox).
The explicit fallback may leave records after rollback; strict append, root
writer and write-once still refuse the mock. The ordinary and explicitly
strict fixture helpers always reject unsupported transaction writes,
independent of both feature selections. Tests that intentionally use
non-durable publication call `mock_non_durable_event_bus()` and select
its dev-only feature. For caller-owned recorders, use Core's
`new_strict(transport)` or feature-gated `new_with_test_fallback(transport)`
explicitly. The historical Core `new` remains feature-dependent. A real owner writer is always needed
for commit/rollback proof.

The opt-in `jwt` feature provides `jwt::RsaKeyPairFixture::generate()` for
fresh RSA-2048 PEM pairs. It returns a redacted `KeyGenerationError` rather
than leaking a backend error or key bytes. Each consumer chooses its own
purpose/key identities, document format and rotation policy, with no fixed
purpose count or module-owned JSON in the utility. The caller can read the
public/private PEM only as explicit test material. Generate a fresh pair
per independent key identity; reuse a pair only for the same fixture identity.
No MAC-root provisioning, process invocation, implicit signing or key storage.
The Auth owner's four-purpose configuration has moved to its own private
test support, not a public utility API.
The [independent JWT fixture](../tests/external/jwt_consumer.rs) selects its own
claims and JOSE library as dev dependencies; its signature must verify with
the matching generated public key and reject another key, public-only
signing, malformed key material, changed signatures and disallowed
algorithms. Tests check RSA-2048 PKCS#8/SPKI correspondence. This does not
prescribe token policy or prove production key management or memory erasure.

## Optional public Translation target assertions

Enable `features = ["translation"]` on the dev dependency only when testing
a consumer implementation of the foundational `TranslationTargetProvider`
contract. Neither the default nor the strict database/event/response profile
loads that dependency. The owner supplies real or scripted provider values,
resource identities, cursor tokens, and text limits. The conformance assertion
does not assume a stock module or token encoding. It drains wide and one-row
pages (including advancing empty pages and terminal checkpoints), rejects
cycles, nonempty stalls, identity drift and page oversize, and compares
ordered facts without displaying resource data. Use
`assert_change_cursor_replay_exact` with the caller's independently seeded
facts so both walks cannot hide the same omission. `assert_progress_facts`
checks canonical counters and exact expected facts/checkpoint. Each provider
call is bounded by the supplied nonzero deadline; a late synchronous result
does not count as success (blocking code itself cannot be preempted). The
text check validates descriptor/context/patch admission, exact identity,
consistent validation evidence, required/optional Unicode boundaries and
refused apply with an exact issue-code token. Probe strings are limited to
2 MiB as a fixture resource bound. These assertions do not prove owner
transaction persistence or concurrent late commits; those require owner
integration tests.

## Recipe for fixture-local port expectations

At a demonstrated owner port, create an `ExpectedCalls` owner and give its
recorder to a test-only adapter. Match the complete typed request and stable
operation identity; inject timeout or success as required. Reject unsupported
calls and call `finish()` after all test tasks complete. Escaped handles
close; a same-thread comparison cycle is rejected with typed `CallError`
rather than deadlocking. Equality must not wait on another thread that
needs the same recorder. This only intercepts calls to that explicit
adapter and does not prove an external commit. See the
Digital Keys Accounting capture example in
[controller tests](../../../modules/rustok-digital-key/src/controllers/tests.rs).
The Digital Keys bridge and the shared port expectation checks passed on
`b2bda88`. The [scaffold plan](../../../../xtask/docs/implementation-plan.md#generated-api-tests)
can now adopt this tested recipe while retaining its independent generated
test acceptance gates.
