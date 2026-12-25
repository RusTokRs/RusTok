# rustok-test-utils documentation

`rustok-test-utils` provides shared fixtures, mocks, database setup, and
helpers for built-in and independently authored RusToK module tests. It is
test-time support only: it must not contain production runtime or domain
behavior, depend on a concrete module implementation, or assume its schema.
Consumers own their domain fixtures and migrations. The generic helper
accepts those through public interfaces.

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
`response::GraphqlCheck` checks a supplied serialized GraphQL envelope,
separating errors from data and null from absence.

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
The [independent HTTP fixture](../tests/external/axum_consumer.rs) executes its
own router without a listener, verifies typed data, null/absence and exact
headers, and rejects duplicate headers/content types, wrong status and body
overflow. This is a public adapter proof, not platform authentication or
host admission.

`db` also owns bounded PostgreSQL connections plus validated isolated-database
name, URL, create, force-drop, and information-schema assertion helpers for
module migration tests. Prefer `postgres_fixture::with_postgres_database` for
an explicit disposable server: it reaps registered direct children, closes
registered replica pools and drops only an exclusively created database,
including on failure or cancellation. For lock observations needing
a single physical session, use `PostgresDatabase::connect_single_session().await`
so even a retained pool clone is closed during supervised cleanup. Spawn subprocesses with
`PostgresDatabase::spawn_child`; use `PostgresChild::try_wait().await` for a
readiness-loop exit probe without relinquishing ownership. A failed reap retains the database and
reports a typed cleanup error. A trusted nested process may use the explicit
completion contract; missing successful exit and verified descendant
completion retains the owned database group even after direct-child reap.
The supervisor never promises to enumerate or kill unknown grandchildren.
Use `require_external_completion` before opaque owner-managed runtime work;
only verified owner drain/shutdown permits confirmation, otherwise databases
are retained with a typed cleanup failure.
Bound captured streams using `wait_with_output_bounded`. Collection is
single-use; after an unsuccessful or cancelled collection, use status probes
or explicit termination rather than collecting again. Interactive tests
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
the matching generated public key and be rejected with another key. This
does not prescribe token policy or prove production key management.

## Optional public Translation target assertions

Enable `features = ["translation"]` on the dev dependency only when testing
a consumer implementation of the foundational `TranslationTargetProvider`
contract. Neither the default nor the strict database/event/response profile
loads that dependency. The owner supplies real or scripted provider values,
resource identities, cursor tokens, and text limits. The conformance assertion
does not assume a stock module or token encoding. It drains wide and one-row
pages (including advancing empty pages and terminal checkpoints), rejects
cycles, stalls, identity drift and page oversize, and compares ordered facts
without displaying resource data. The text check validates consistent
typed validation evidence, required/optional Unicode boundaries, and refused
apply. These assertions do not prove owner transaction persistence or
concurrent late commits; those require owner integration tests.

## Recipe for fixture-local port expectations

At a demonstrated owner port, create an `ExpectedCalls` owner and give its
recorder to a test-only adapter. Match the complete typed request and stable
operation identity; inject timeout or success as required. Reject unsupported
calls and call `finish()` after all test tasks complete. This only intercepts
calls to that explicit adapter and does not prove an external commit. See the
Digital Keys Accounting capture example in
[controller tests](../../../modules/rustok-digital-key/src/controllers/tests.rs).
The Digital Keys bridge and the shared port expectation checks passed on
`b2bda88`. The [scaffold plan](../../../../xtask/docs/implementation-plan.md#generated-api-tests)
can now adopt this tested recipe while retaining its independent generated
test acceptance gates.
