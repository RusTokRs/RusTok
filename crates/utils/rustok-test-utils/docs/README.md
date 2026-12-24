# rustok-test-utils documentation

`rustok-test-utils` provides shared fixtures, mocks, database setup, and
helpers for RusToK unit, integration, and contract tests. It is test-time
support only and must not contain production runtime or domain behavior.

Use it from test/dev dependencies for database, event/outbox, tenancy/RBAC, and
common fixture setup. The active migration and contract work is recorded in the
[implementation plan](./implementation-plan.md). The [HTTP and GraphQL test interface](./implementation-plan.md#mounted-consumer-tests)
is being implemented. The mounted fixture syntax is still planned.

For existing consumers, the transport-neutral `response::ResponseCheck`
validates supplied status, content type and bounded collected bytes before
decoding; it does not execute routes or authenticate requests. `response::GraphqlCheck` checks a supplied serialized
GraphQL envelope, separating errors from data and null from absence.

`db` also owns bounded PostgreSQL connections plus validated isolated-database
name, URL, create, force-drop, and information-schema assertion helpers for
module migration tests. Prefer `postgres_fixture::with_postgres_database` for
an explicit disposable server: it closes registered replica pools and drops
only an exclusively created database, including on failure or cancellation.
Do not use this helper against a production server. A whole-process or runtime
shutdown may leave database recovery to the maintainer.

The opt-in `jwt` feature provides `jwt::JwtKeyringFixture::generate()` for
four independent in-memory RSA-2048 key pairs and
`jwt::RsaKeyPairFixture::generate()` for additional rotation keys. Serialize
a complete generation-bearing document with `fixture.document(generation)`
and pass it to the Auth-owned document builder. Use
`fixture.document_with_access(generation, kid, pair, history)` to rotate the
access ring while keeping the other three purpose identities fixed. Generate a new fixture per
isolated security store; retain the fixture only when testing restart,
replication, or rotation within the same store. The helper does not provision
the MAC root, call OpenSSL as an external process, or write private keys.
It uses the same locked AWS-LC backend and PEM codec already present in the
workspace. Source regressions are authored; execution remains pending.


## Recipe for fixture-local port expectations

At a demonstrated owner port, create an `ExpectedCalls` owner and give its
recorder to a test-only adapter. Match the complete typed request and stable
operation identity; inject timeout or success as required. Reject unsupported
calls and call `finish()` after all test tasks complete. This only intercepts
calls to that explicit adapter and does not prove an external commit. See the
Digital Keys Accounting capture example in
[controller tests](../../../modules/rustok-digital-key/src/controllers/tests.rs).
This recipe is authored but must be verified before scaffold adoption.
