---
id: doc://crates/libs/rustok-settings/docs/implementation-plan.md
doc_type: implementation_plan
status: current
owner: platform-foundation
language: markdown
---
# Settings library implementation plan

**Package** · `rustok-settings` · **Current state** · Shared validation in use

The [coordination plan](../../../../docs/architecture/settings.md#settings-implementation-plan)
owns adoption, tenant administration and release order. The
[settings ADR](../../../../DECISIONS/2026-09-22-platform-module-settings-architecture.md)
defines Modules as the persistence and lifecycle owner for native settings.

## Public responsibilities

Modules, Distribution, the installer, and the server manifest adapter share
the schema and validation contract. Add reusable behavior when its
owner and observable inputs are known.

| Operation | Library responsibility | Caller responsibility |
| --- | --- | --- |
| Admit a schema | Check keys, nested types, bounds, defaults, supported keywords and field identities. | Bind the exact active package, schema digest and deployment evidence. |
| Normalize input | Produce a complete validated document or a typed error with the field path. | Choose first materialization, replacement, reset or explicit migration. Apply domain rules and permissions. |
| Present fields | Describe declared types and constraints. Verify localized field identities and sensitivity fences. | Project authorized fields, resolve Fluent messages and render controls in the client. |
| Read and change values | Normalize a candidate document and return typed validation failures. | Read a consistent snapshot and perform the authoritative database compare-and-set, receipt and event write. |

The dependency direction is from native owners and adapters to the library.
Keep storage drivers, host state, network clients, Cache implementations,
framework-specific forms and module runtimes outside the library. Reuse the
workspace dependency catalog and existing primitives. Do not create a module
manifest, registry entry for a runtime module, service binary or worker.

## Delivery sequence

### 1. Establish behavior before extraction

- [x] Capture accepted and rejected cases from [shared validation](../src/lib.rs),
  [manifest types](../../../../apps/server/src/modules/manifest/types.rs) and
  [the conversion adapter](../../../../apps/server/src/modules/manifest/validation.rs).
  Preserve the distinctions between invalid keys, schemas and values. Check
  transport redaction separately from internal diagnostics.
- [x] Compare real Blog, Forum and SEO declarations with the
  [compiled distribution schemas](../../../modules/rustok-distribution/src/static_settings.rs).
  Distinguish unavailable schema evidence, explicit empty schema, absence of
  a row and malformed persisted data. Record the current digest and receipt
  fingerprints. Any intentional change needs a migration decision.
- [x] Freeze the existing [numeric boundary](../../../modules/rustok-modules/docs/implementation-plan.md#numeric-setting-boundary-follow-up).
  Cover negative, fractional, overflowing and non-finite inputs, integer
  schema limits near 2^53, nested collections, unknown properties, payload
  and recursion limits. Test exact values through both Admin clients.

**Exit condition.** The same fixtures identify any divergence between package
admission, server parsing, normalized values and operator projections.

#### Baseline evidence

The [shared fixtures](../tests/fixtures/settings.json)
exercise owner normalization, host schema conversion and the exact nested
integer limits in both editors. Server metadata tests use the actual Blog,
Forum and SEO declarations, including Blog's homepage dependencies, Forum's
optional posting windows and SEO's nested templates. Keep internal schema
and value diagnostics separate from the existing GraphQL redaction tests.

The [Distribution test](../../../modules/rustok-distribution/src/static_settings.rs)
pins the current composition schema digests for Blog, Forum and SEO when
their features are selected. The [Modules tests](../../../modules/rustok-modules/src/lifecycle_writer.rs)
pin the synthetic Blog save's durable request fingerprint and verify the
receipt serializer depth boundary. These are fixture identities. Installed
rows and release-bound historical evidence are separate.

The numeric baseline includes the signed lower and unsigned upper integer
limits, rejected fractional and non-finite inputs, and the strict schema
bound inside 2^53. JSON parsing and receipt serialization have separate
depth limits. The owner validator currently accepts a 1 MiB string under an
unconstrained JSON field. A settings payload budget still needs an explicit
decision covering ingress and all native writers. Next Admin's raw editor
retains the token for an out-of-range integer until owner validation. The
Leptos scalar control rejects it before submission.

The initial numeric probe found two incompatibilities. The owner accepted
`-9223372036854775809` after JSON parsing rounds it to a float with the value
of `i64::MIN`. It also accepted and retained `1.0` for an integer field while
the Leptos generated form rejected that saved representation.

The [numeric contract](README.md) now checks original tokens in the GraphQL
module update and CAS inputs and the Leptos editor. The owner still normalizes
the same JSON values, so an integral float such as `1.0` keeps its identity.
For an unstable integral float the parser emits the exact integer. The
Modules fixture checks readback and receipt replay for both representations.
An overflowing original token cannot prove a prior command's
identity. It fails validation before receipt admission. A previously rounded
value cannot be recovered from the stored JSON alone.

The numeric checks passed 24 library tests and 56 selected Modules tests
including the PostgreSQL 16.16 fixtures. The SQLite replay fixture covered
both text and binary tenant keys, confirmed the stored values and revisions,
and counted one event per committed change. The original Blog request hash
still matches the pinned fixture. A separate probe checked 10,245 integers
and their decimal forms around zero, ±2^53, `i64::MIN` and `u64::MAX` with
and without `serde_json/float_roundtrip`. Five extracted Leptos form tests
ran against the real API types in a focused Rust harness.

At `a1bb74a9f5`, a Chromium run exercised the Leptos CSR Modules form against
the embedded GraphQL server and disposable PostgreSQL 18.7. The server used
`--no-default-features --features mod-content` and a temporary Content package
declaration with an integer field and an array of objects containing integers.
After saving and reloading, the form retained `1.0`, `i64::MIN`, `u64::MAX`,
and `9007199254740993`. The form rejected scalar overflow, a fraction that
rounds to an integer, and nested overflow before submission. Direct GraphQL
also rejected the nested overflow with `BAD_USER_INPUT`. Resending the exact
command with its original idempotency key returned the same receipt and
revision. The save, replay, and rejected inputs produced one `tenant.updated`
event in total.

The [inventory and cutover decisions](../../../../docs/architecture/settings.md#inventory-and-baseline-evidence)
track installed data, ownership, transport and performance evidence.

The scoped Modules suite at `9013e24b32` plus this change passed 72 Settings
tests. Its three separately executed PostgreSQL tests passed on 16.16 and
18.7. The local runtime reader used one SQL statement per lookup on SQLite,
including missing and malformed rows.
The server Settings service also passed the SQLite query-count fixture.
Distribution passed three tests with `mod-blog,mod-forum,mod-seo`. Focused Rust
runs also exercised server manifest conversion and presentation fields, plus
exact numeric submission through the Leptos serialization helpers. Redaction
checks covered the generic Settings query and mutation and the reviewed
module-settings CAS operation.
Next Admin passed six JSON tests and ten mounted dialog tests. The dialog test
mounts the component with test adapters. It establishes client behavior with
exact payloads and revisions. The [reference database results](../../../../docs/architecture/settings.md#inventory-and-baseline-evidence)
cover both engines at the service boundary. The Next Admin browser round trip,
Leptos SSR and hydration, and network request counts remain to be verified.

### 2. Extract the shared implementation

- [x] Move the canonical `ModuleSettingSpec`, `ModuleSettingsValidationError`,
  schema validation, `normalize_module_settings` and reusable localization
  checks together. Keep presentation-only DTOs in transport adapters where
  required. Remove duplicate semantic validation and obsolete conversions.
- [x] Update direct imports, Distribution, installer evidence, manifest
  tooling, tests and generator templates together. Preserve any independent
  public wire contract. Check the reduced build for accidental server or
  foreign owner dependencies.
- [x] Prove deterministic normalization and stable field IDs independent of
  map order. A changed package default must leave a previously materialized
  value intact. Reject unknown keys and invalid default values. Retain the
  existing sensitivity fence for localized fields.

Existing secret-bearing settings require the
[per-field reconciliation](../../../../docs/architecture/settings.md#platform-field-decisions)
of retained documents and receipts.

**Exit condition.** All existing writers still use the current lifecycle
transaction and replay path. This extraction changes no database ownership,
permissions or activation behavior.

#### Extraction verification

The [shared fixtures](../tests/fixtures/settings.json) run through the library,
Modules' compatibility guard, Distribution's compiled package parser and the
server's TOML adapter. Distribution also compares the Blog, Forum and SEO
digests against their pre-extraction values. The server keeps composition and
marketplace serialization in its wire projection, including omission of empty
nested schema fields. The Settings library has a normal dependency graph
rooted in Serde, Serde JSON and Thiserror.

On `9013e24b32` plus the extraction, the library passed 21 tests.
Distribution passed all four Settings tests with `mod-blog,mod-forum,mod-seo`.
Modules passed 53 Settings tests, including the same-fixture compatibility
guard, the pinned receipt fingerprint and the SQLite replay path. The three
separately run PostgreSQL 16.16 tests passed. Four focused server adapter tests
passed, covering TOML admission, typed field paths, wire JSON, compiled-schema
digest inputs and operator metadata. The focused server run compiled the
manifest adapter independently of the server application. The server package
test was stopped while waiting for the Cargo build lock.
`xtask scaffold` passed 105 tests with two ignored. Its embedded record fixture
checks that the generated Settings tests import the library as a dev dependency.

The follow-up review adds shared fixtures for nested default errors and
options outside declared bounds. The library passed 22 tests. Distribution
passed six Settings tests, including the existing Blog, Forum and SEO digest
checks. Both TOML input paths reject non-finite defaults and options.
Modules passed 59 selected tests covering Settings, native grants and
post-hook recovery on SQLite and disposable PostgreSQL 16.16. The grant
fixture verifies rollback after a settlement failure, exact retry, and
isolation from a second tenant.
The reduced server build passed nine selected tests covering manifest input,
Settings reads and writes, effective policy continuity, and Root authority
after direct-session revocation or expiry.

### 3. Prove reuse through the existing native settings contract

Server edits, reviewed writes, enables and enable-direction compensation use
the [registered package resolver](../../../modules/rustok-distribution/src/static_settings.rs).
It shares schema admission with the installer. A valid package can declare
zero settings. Fresh writes require valid package evidence even in a release
image that omits workspace files. Modules archives schemas for command replay
and records the digest on validated values. Mounted verification and the
active-release readiness projection remain open.

- [ ] Reuse the [host integration scenario](../../../../docs/architecture/settings.md#delivery-order-and-acceptance-gates)
  as evidence that the Modules writer and Blog's scoped reader agree on
  normalized values. Library fixtures cover schema and value semantics.
- [ ] Return scope, revision, schema identity and activation facts from one
  authorized read. Require expected revision, actor and operation identity
  on edits. Test a competing first insert, concurrent updates, exact replay,
  changed input under the same key, permission withdrawal and event failure.
  Verify persisted values and receipts after restart.
- [ ] Verify exact-locale values separately from UI copy and fallback.
  Exercise the shared form through the same Modules command in both clients.
  Cover a custom control where an owner already uses one. Check visibility,
  required dependencies, malformed responses, invalid draft retention,
  conflict recovery and no save after scope change.
- [ ] Use the [Cache checks](../../../modules/rustok-cache/docs/implementation-plan.md#settings-read-performance)
  for eligible reads. Keep authoritative policy and write preconditions
  inside the owner transaction. Prove a second real consumer before extracting
  further persistence or caching helpers.

**Exit condition.** A fresh generated module reuses the validator and the
existing native settings contract through composition. Its embedded reader
uses the local binding. Blog serves both tenant profiles through the same
settings and domain code.

## Evidence to record

Run these scoped commands after the package and its fixtures exist.

```sh
cargo check -p rustok-settings
cargo test -p rustok-settings --lib
cargo tree -p rustok-settings -e normal
cargo test -p rustok-modules --lib settings
cargo test -p rustok-distribution --no-default-features --features mod-blog,mod-forum,mod-seo --lib static_settings
cargo test -p rustok-server --no-default-features --features mod-blog,mod-forum,mod-seo --lib settings_baseline
cargo test -p xtask --bin xtask scaffold
```

Check that each filter selects the intended tests. Run the relevant scoped
consumer checks and the generated fixture checks from the
[scaffold plan](../../../../xtask/docs/implementation-plan.md#module-settings).
Record the revision, feature set, fixture, result and outstanding database,
remote and browser evidence in the local plan. Keep generated code and
compilation evidence distinct from runtime results.
