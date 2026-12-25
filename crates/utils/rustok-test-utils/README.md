# rustok-test-utils

For full public interface and operational contract definitions, see [CRATE_API.md](CRATE_API.md).

## Purpose

`rustok-test-utils` owns public test-time infrastructure for both built-in and independently authored RusToK modules. It does not require any concrete module runtime, database schema, or module catalog.

## Responsibilities

- Provide reusable test database setup helpers.
- Provide shared platform identity/tenant fixture values; each consumer owns its domain fixtures.
- Generate isolated RSA JWT key material under the opt-in `jwt` feature,
  without embedded private keys or a production runtime dependency.
- Provide mock event infrastructure and common test helpers.
- Keep cross-module test scaffolding out of production crates.

## Entry points

- `db`: fresh SQLite databases, caller-owned migrations and rollback helpers
  (`setup_test_db`, `setup_test_db_with_migrations`, `with_rollback` and
  their fallible `try_*` variants with typed redacted errors). Plain fixtures
  start without owner schema objects.
- `postgres_fixture`: `with_postgres_database`, `with_postgres_databases`,
  and `with_postgres_databases_from_template0` supervise exclusive database
  acquisition, registered sessions, subprocesses and cleanup on a disposable
  server. Raw URL/name/create/drop and catalog checks also live in `db`.
- `events`: `MockEventTransport`, `MockEventBus`, strict transactional-bus
  construction and explicitly opt-in non-durable fallback.
- `calls`: `ExpectedCalls` / `CallRecorder` for fixture-local typed port
  expectations.
- `response`: bounded HTTP and GraphQL assertions
  (`ResponseCheck`, `GraphqlCheck`); mounted Axum collection is opt-in.
- `fixtures` and `helpers`: platform identity values and authenticated test
  contexts, result macros, bounded polling and unique fixture identities.
- `jwt` and `translation`: opt-in RSA test material and owner-provided
  Translation conformance assertions respectively.

See [CRATE_API.md](CRATE_API.md) for exact method contracts, failure limits
and feature boundaries, and [the implementation plan](docs/implementation-plan.md)
for verified CI revisions and remaining limitations.

## Interactions

- Used by domain modules, support crates, and host applications for consistent test setup.
- Depends on foundational contracts only, never concrete module runtimes or storage adapters.
- Exists purely for test-time composition and should not absorb production runtime logic.

## Independent module usage

An independent Cargo project can use a pinned Git dependency without
checking out RusToK alongside its source. Replace `<full-sdk-commit>` with
one exact SDK revision, including in every direct RusToK contract dependency
and both foundational locale patches:

```toml
[dev-dependencies]
rustok-test-utils = { git = "https://github.com/RusTokRs/RusTok.git", rev = "<full-sdk-commit>" }

[patch.crates-io]
fluent-bundle = { git = "https://github.com/RusTokRs/RusTok.git", rev = "<full-sdk-commit>" }
fluent-syntax = { git = "https://github.com/RusTokRs/RusTok.git", rev = "<full-sdk-commit>" }
```

For a new edition-2024 project, set its `rust-version` to at least the SDK
revision's declared Rust version and use resolver 3 at the consumer workspace
root. Run `cargo generate-lockfile` once from that consumer; keep its own
`Cargo.lock` and run tests using `cargo test --locked`. The platform's lockfile
is not required for an external project. Do not mix Git and path identities of the same SDK contract: Rust treats
types from different package sources as different types. Cargo does not
inherit `[patch.crates-io]` from a dependency's workspace; the patches
belong at the consumer workspace root, even if the utility is dev-only.
For local SDK development, check out the same revision beside the consumer
and use the equivalent path recipe:

```toml
[dev-dependencies]
rustok-test-utils = { path = "../RusTok/crates/utils/rustok-test-utils" }

[patch.crates-io]
fluent-bundle = { path = "../RusTok/crates/utils/fluent-bundle-vendored" }
fluent-syntax = { path = "../RusTok/crates/utils/fluent-syntax-vendored" }
```

The consumer provides its own migration, typed requests, port adapter and
expected results. No stock module needs to be enabled. Add `axum` or `jwt`
only when the corresponding adapter or RSA fixture material is needed.
The [external HTTP fixture](tests/external/axum_consumer.rs) supplies its own
router, request and header/body contracts; the [external key fixture](tests/external/jwt_consumer.rs)
supplies its own claim format and signing library. Both run from separately
resolved Cargo projects. Neither profile selects Translation or the
non-durable event fallback. The dependency check inspects the utility's
direct optional edges even when a foundation library transitively uses
the same package.
Enable `translation` only for a fixture testing the public
`TranslationTargetProvider` contract. Neither default nor strict fixture
profiles activate the Translation target contract. The caller provides
its own resource identities, expected ordered journal, progress facts and
patch-validation responses. The exact replay assertion checks caller-supplied
facts rather than merely agreeing page walks; provider calls respect the
supplied deadline. The caller defines its own key purposes and document format. Defaults reject
unsupported transaction writes. The mock transport additionally validates
both envelope kinds through the registered schema and any active dispatch
fence before recording; malformed, rejected or cancelled admission is not
accepted evidence. The mock reports `InMemory`, never Outbox or
a transactional writer.
Recorder `Debug` reports counts only, without
payloads, tenant/actor/event IDs or blocking on the recorder lock; use
explicit envelope accessors to inspect the full evidence. Only a test deliberately exercising non-durable
publication should add `features = ["test-transport-fallback"]`. A fallback
record can survive rollback; it is not evidence of committed delivery.
`mock_transactional_event_bus()` and `strict_mock_transactional_event_bus()`
always reject unsupported transactional writes, even when Cargo unifies
both compatibility features. Select `mock_non_durable_event_bus()` explicitly
with the utility dev feature only for a non-durable scenario. A caller-owned
strict recorder uses `TransactionalEventBus::new_strict(Arc::new(MockEventTransport::new()))`;
an explicit non-durable recorder uses the feature-gated
`TransactionalEventBus::new_with_test_fallback`. Keep actual commit/rollback proofs on a real transactional
writer. The existing Core `new` constructor remains feature-dependent
while historical non-durable callers migrate.
The Git and path recipes are distinct from publishing separate registry
packages. The two locale patches are foundation dependencies, not stock module
implementations. Registry publication is not supported yet: the workspace
dependencies on `rustok-api`, `rustok-core`, `rustok-events`, and optional
`rustok-translation-targets` are path-only, so Cargo rejects the utility's
registry package manifest. Versioned foundation packages and a locale
distribution decision must precede registry publication. This does not
prevent the Git dependency from resolving at a pinned repository revision.
The public boundary workflow checks three Git-source profiles: a seeded
strict/default consumer and two fresh consumers with no initial lock, using
declared version requirements and resolver 3. One fresh profile keeps the
strict/default feature set; the other combines Translation, Axum, JWT key
material and explicitly opted-in non-durable event mocks in one independent
project. All direct SDK dependencies and locale patches use the same Git
revision. Both fresh profiles retain their manifest, generated lock, checksum
and integration tests as separate CI artifacts. Reproduce the combined profile
with `cargo test --locked --features test-transport-fallback` in its extracted
project; strict fixtures must still reject non-durable transactional writes.
Successful fresh resolution is evidence for that revision and generated
graph, not a promise about all future registry versions, subsets of optional
features or runtime module composition.

The public boundary workflow runs for main-branch changes to the utility,
its resolved SDK foundation packages (including embedded locale assets),
workspace manifest/lock, Cargo configuration, pinned toolchain and its
verification inputs. It compares the exact trigger set against the union of
the nine resolved consumer profiles. The consumer invocation uses the
toolchain selected by the repository's `rust-toolchain.toml`, even outside
the workspace. Registry-only changes do not cause a repository push;
manually dispatch the same workflow to check fresh registry resolution.
The supervised database guarantees
assume a live runtime and explicitly disposable server, not whole-process
failure recovery or arbitrary external administrator actions.

## Docs

- [Module docs](./docs/README.md)
- [Platform docs index](../../../docs/index.md)
