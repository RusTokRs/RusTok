# xtask

`xtask` is the workspace-owned operational CLI for RusToK. It keeps local platform and module contract checks in Rust so they are runnable on Windows without depending on Bash-only scripts.

## Purpose

The tool provides one stable entry point for repository maintenance tasks that are too project-specific for plain Cargo commands. Its primary job is to validate that `modules.toml`, per-module `rustok-module.toml` files, local module documentation, server wiring, UI wiring, permissions, and event-runtime contracts stay aligned with the actual code.

## Responsibilities

- Validate the central module composition contract in `modules.toml`.
- Validate each scoped path module from `modules.toml` against its publish, runtime, UI, documentation, dependency, permission, and server-wiring contracts.
- Run native architecture lint with `cargo xtask module lint <slug>`, using the existing source-layout verifier. This is a static gate, not compile/runtime evidence.
- Run repository hygiene diagnostics with `cargo xtask doctor hygiene` through the `rustok-doctor` library.
- Detect drift between `modules.toml` and central module documentation maps such as `docs/modules/registry.md`, `docs/modules/_index.md`, and UI package indexes.
- Run targeted local module checks and library tests through `cargo xtask module test <slug>`.
- Generate server module registry artifacts from `modules.toml`.
- Inventory workspace consumers of compatibility-only `rustok-ui-i18n` APIs before pre-1.0 semver migrations.
- Provide operator commands for module publishing, staging, governance follow-up actions, owner transfers, yanking, and remote runner execution.
- Keep mandatory local audit paths Windows-safe where possible and leave Bash-only scripts as optional perimeter checks.

## Entry Points

Run commands from the repository root:

```powershell
cargo xtask module new <slug> [--title <title>] [--description <desc>] [--category <cat>] [--with-db --entity <name> [--local-records]] [--ui <dual|admin|storefront|none>]
cargo xtask module lint <slug>
cargo xtask validate-manifest
cargo xtask module validate
cargo xtask module validate <slug>
cargo xtask module test <slug> [--test <target>] [--dry-run [--resolve-cargo-graph]]
cargo xtask module test <slug> --profile <unit|integration|database> --case <exact-test> [--dry-run [--resolve-cargo-graph]]
cargo xtask module test auth --profile browser --client leptos-admin --case core_admin_login [--dry-run]
cargo xtask module test auth --profile browser --client next-admin --case core_admin_session_recovery [--dry-run]
cargo xtask module test <slug> --profile platform --composition <core|content|digital-case> --dry-run
cargo xtask doctor hygiene --crate <slug>
cargo xtask doctor hotspots --all --top 20
cargo xtask install-dev --create-db
cargo xtask generate-registry
cargo xtask list-modules
cargo xtask i18n-api-inventory
```

### Exact REST and GraphQL checks

Use an operation for one or more reviewed integration cases. Without a
selector the runner executes every applicable case for **that operation**.
A selector chooses a single named test. No command in this mode selects
the library suite, UI packages, platform host or another operation.

```sh
cargo xtask module test blog --operation create_post --parity --dry-run --resolve-cargo-graph
cargo xtask module test blog --operation create_post --contract rest
cargo xtask module test blog --operation edit_post --contract graphql
cargo xtask module test blog --operation edit_post --cross-transport rest-to-graphql
cargo xtask module test blog --operation edit_post --cross-transport graphql-to-rest
cargo xtask module test blog --operation create_post --case create_post_parity
cargo xtask module test blog --operation create_post --json
cargo xtask module test blog --operation edit_post --profile database --dry-run
```

Integration is the default operation profile. It uses embedded fixtures and
in-memory SQLite. The optional database profile resolves an existing reviewed
`database-cases` entry with its own target, default features, migration selection
and disposable PostgreSQL supervisor. It accepts only the linked case. Blog
links both operations to one contention and rollback scenario. Never interpret
its result as a separate wire or directional check. `--test`, browser,
platform and unit options cannot be combined with an operation.

To generate an authenticated HTTP integration, opt in explicitly.

```sh
cargo xtask scaffold knowledge_base --with-db --entity article --admin-resource Posts --with-rest --no-ui
cargo tree -p rustok-knowledge-base --depth 0
cargo xtask module test knowledge_base --operation draft --parity --dry-run
cargo xtask module test knowledge_base --operation draft --parity
cargo xtask module test knowledge_base --operation public_record --contract graphql
```

Resolve the new package in Cargo.lock before the first locked command.
`--with-rest` requires a wired embedded publication owner and an explicit
permission resource. Use a resource appropriate to the actual domain.
The mounted Axum router supports POST draft creation and GET detail under
`/api/<slug>/admin/records`. The generated tests supply authenticated
request extensions. They check HTTP status, body bounds, headers, typed
JSON, schema data and errors, tenant isolation, loss of permissions,
locale fallback, revision, rows and absence of draft events. Two isolated
stores support parity. Each cross-transport direction uses a new shared
store. There is no shared retry key for this generated operation.
[Blog](../crates/modules/rustok-blog/docs/testing.md#case-selection) covers replay.

An identity or local-only profile emits no API test recipe. A generated
storefront exposes `public_record` through GraphQL. An admin profile adds
`draft`. Without `--with-rest`, admin GraphQL remains independently selectable.
The FBA recipes target embedded providers. Native server functions and gRPC
have separate verification commands. A missing required binding or an
inapplicable comparison fails selection.

The owner records its test choices in
`[package.metadata.rustok.api-tests.<operation>]`. Use the
[Blog recipes](../crates/modules/rustok-blog/Cargo.toml) as examples. The
target, features, module and foundation migrations, providers, audience,
authority and exclusions describe the test fixture. The `cases` table binds
each published protocol to an exact libtest name. A pair requires `parity`.
A comparable write also requires `rest-to-graphql` and `graphql-to-rest`.
The owner manifest and source still define the operations. No endpoint is
inferred from a test name. Regeneration refuses an occupied owner directory.

`--dry-run` returns JSON with the exact argument vectors. Add
`--resolve-cargo-graph` to inspect locked dependency and feature resolution.
`--json` on execution includes the same selection, owner source digest,
results and totals. Only allowlisted numeric effect observations and fixed
failure categories are retained. The process exits unsuccessfully on a
missing test, an unverified run (including a build failure, skip or duplicate),
or a failed assertion. The digest covers the owner manifests, source, tests
and contracts. Record the checkout revision separately for dependencies.
See the [selection and CI policy](docs/implementation-plan.md#operation-parity-in-generated-modules).

### Other module test profiles

The explicit unit profile requires an exact, reviewed, service-free library case
listed in the owner's Cargo.toml under `package.metadata.rustok.unit-cases`.
It runs only that owner library case, never UI builds or all library tests.
A zero-test, ignored-test or multi-test result is rejected. Dry-run shows
the same command, owner target and declared default features; the resolved
transitive Cargo graph is reported only with explicit graph resolution. Without an operation the integration profile uses a
separate reviewed case table under
`package.metadata.rustok.integration-cases`, which declares transport,
in-memory SQLite fixture, migration owners, injected fixture providers and
external services. It accepts only owner-local migrations and no external
services; unavailable fixture requirements fail before a Cargo command.
The dry-run exposes these declarations, not live host middleware evidence.
The Database profile selects one reviewed ignored Cargo integration case
with owner-specific URL environment name, explicit migration owners and
foundation migrations, providers and canonical disposable fixture supervisor.
Dry-run does not read the URL. Execution requires
`RUSTOK_XTASK_DISPOSABLE_POSTGRES_URL` for a disposable loopback PostgreSQL
server's `postgres` control database; the owner fixture creates and cleans
its exclusive database. Runtime `DATABASE_URL` is never substituted.
Add `--resolve-cargo-graph` to a dry-run to observe the locked Cargo tree
for every owner-target check or test command. Check graphs use normal/build
edges; test graphs add dev edges. The output reports package identities,
enabled feature variants, elapsed resolution time and additional owners from
the selected project. It refuses unexpected platform host/Distribution
packages and never runs the planned checks or tests. Cargo tree is not the
actual compiler/linker artifact graph.
The explicit Browser profile accepts two reviewed Core client/case pairs:
`auth --profile browser --client leptos-admin --case core_admin_login` and
`auth --profile browser --client next-admin --case core_admin_session_recovery`.
Dry-run derives the same required-owner backend fixture, the native feature
roots, exact Chromium test and required disposable host inputs. The embedded
Leptos case includes Admin assets; the external Next case omits embedded
Admin and Storefront, and the existing auth runner starts its own loopback
Next Admin (3517) and session fault proxy (3516) against the prepared backend
(5150). Set `RUSTOK_XTASK_BROWSER_BASE_URL` to the exact selected browser
origin, `RUSTOK_XTASK_BROWSER_DISPOSABLE=1`, and both fixture credential
variables named by the plan. The [browser workflow](../.github/workflows/xtask-browser-profile.yml)
prepares each isolated PostgreSQL database and one monolith; each invocation
verifies exactly one passing, unskipped case. No platform deployment or
production Next.js bundle is inferred from these fixtures.
The Platform profile is an explicit preview and handoff only. Select one
reviewed full product composition (`core`, `content`, or `digital-case`)
and an owner actually present in it. The preview validates selected package
identities, required owners, dependency and co-requisite evidence, reports
the exact manifest SHA-256 and full owner set, and returns no local commands.
It refuses execution without `--dry-run`, unknown or omitted owners and
mixed narrower-profile options. Dispatch the existing
[Selected Composition CI](../.github/workflows/selected-composition-ci.yml)
at the reviewed revision with the named input, and compare its manifest
digest. CI owns canonical feature derivation and scoped Linux checks;
this preview does not link, start, install, or run a platform suite.
Broader installed-platform execution and acceptance remain open.
The existing smoke command and registry diagnostic keep their existing behavior.

Registry/operator flows use the same binary:

```powershell
cargo xtask module publish <slug> --dry-run
cargo xtask module stage-run <slug> <request-id> <stage> --dry-run
cargo xtask module runner <runner-id> --dry-run --once
cargo xtask module request-changes <request-id> --dry-run --auth-token <token> --reason <text> --reason-code <code>
cargo xtask module hold <request-id> --dry-run --auth-token <token> --reason <text> --reason-code <code>
cargo xtask module resume <request-id> --dry-run --auth-token <token> --reason <text> --reason-code <code>
cargo xtask module owner-transfer <slug> <new-owner-user-id> --dry-run --auth-token <token> --reason <text> --reason-code <code>
cargo xtask module yank <slug> <version> --dry-run --auth-token <token> --reason <text> --reason-code <code>
```

`module stage-run` is a local diagnostic: it does not contact the registry or report publication evidence. Current origin-selected validation gates require owner evidence; `module publish --auto-approve` cannot mark those gates passed using a local review. A historical manual report retry uses `module stage` with the original `--expected-revision` and `--idempotency-key` and structured reason code, not free-text detail.

Use `--dry-run` first for commands that would contact the registry or mutate publish lifecycle state. For live `request-changes`, `hold` and `resume`, inspect the exact request status with `GET /v2/catalog/publish/{request_id}`, then supply `--expected-revision <reviewed-revision>` and `--idempotency-key <non-nil-uuid>`. Retain both values for an uncertain retry of the same decision; a new review must use a new key. The CLI does not substitute a newly fetched revision.
The live publish orchestration supplies distinct idempotency UUIDs to creation,
artifact upload, validation and approval. The CLI reads the exact authorized
draft, submits its revision in the raw upload header, checks the attachment
receipt against the byte digest, length, media type and reviewed revision,
and requires the same attachment generation in the subsequent validation
status. An uncertain upload reports the request, reviewed revision and key.
To upload a revision to an existing changes-requested request, use the raw
PUT endpoint with the binary body and `X-RusTok-Expected-Request-Revision`,
`Idempotency-Key` and bearer headers; invoking `module publish` creates a
new request rather than changing the existing one. Validation forwards the
reviewed request revision; it does not retry a
rejected request implicitly. By default live publish stops at review-ready,
even when the publisher cannot approve. Live `--auto-approve` requires a
separate independent reviewer credential via `--approve-auth-token` or
`RUSTOK_MODULE_APPROVE_AUTH_TOKEN`; the owner verifies principal independence.
The CLI forwards the revision and effective publisher ID observed by that reviewer and includes override
inputs only for the owner-advertised incomplete-stage policy. On an ambiguous HTTP result, the CLI reports the
operation key and available request identity for manual reconciliation.

For live `module yank` and `module owner-transfer`, obtain the current
reviewed `revision` from the exact registry lifecycle, then supply
`--expected-revision <reviewed-revision>` and `--idempotency-key <non-nil-uuid>`.
Retain both on an uncertain retry; a new review requires a new key. The
operator detail exposes the latest release witness and owner-binding revision.
The CLI does not silently fetch a replacement revision.

The live remote runner consumes the canonical camelCase claim contract and
reconstructs the local publish bundle before every executable stage. It refuses
the claim unless the bundle SHA-256 and crate identity match the owner-issued
artifact identity; the claim's artifact URL is neither executed nor copied into
durable validation detail. It can claim only stages explicitly owned by a
`remote` runner. Platform compile/test gates are owner-evidence stages and can
be completed only by a verified durable platform build result; `module publish`
does not translate local Cargo execution into that evidence.

## Scaffolding (FBA / FFA / i18n / docs.rs)

The [native scaffolding plan](./docs/implementation-plan.md) records the current
review, remaining production blockers, owners and ordered acceptance gates.
See [public contract migration](./docs/implementation-plan.md#public-contract-migration)
for the current embedded dependency gaps. A private record has no ports package.
A headless record owner with a consumer can publish only the portable port;
the service profile adds opt-in gRPC adapters to the same contract.

`cargo xtask scaffold <slug>` (or `cargo xtask module new <slug>`) **improves the existing native module scaffolding**. The default creates a draft native runtime identity, not a production-ready FBA/FFA implementation. The target contract is in [Backend Module Implementation Guide](../docs/backend/module-backend-implementation.md#scaffold-profiles-and-generation-contract).

The command:
- By default creates a **headless, no-DB native runtime identity**. Select the localized record contract with `--with-db --entity <name>`. `--ui admin|storefront|dual` selects module-owned surfaces in both frameworks. Admin needs an explicit `--admin-resource`. Identity-only UI drafts use `future_ui`. Use `--dry-run` to preview without writing.
- Accepts `--profile native` (default); `--profile support` and `--profile wasi` fail explicitly because support crates and standalone Component Model guests have different owners and templates.
- Rejects unknown or repeated CLI options, missing option values and conflicting `--title`/`--name` aliases before writing anything. Free-form title, description and category metadata must be single-line text without control characters or Markdown table `|` delimiters, since the generator publishes them in module documentation and the central registry.
- Generates the baseline backend facade, runtime registration, and contract tests. The localized record additionally ships tenant-scoped migrations, locale-aware reads and revision-checked writes, and a migrated integration fixture.
- The `admin/` and `storefront/` templates contain `core/mod.rs`, `model.rs`, a dual-path `transport/` facade, the `ui/leptos/mod.rs` render adapter, a thin `lib.rs`, i18n bundles, contract docs and tests. Identity-only draft adapters report an unavailable owner contract. Persisted profiles supply live operations and corresponding Next.js packages in the host.
- Includes docs.rs metadata (`[package.metadata.docs.rs]` with `all-features = true`) and crate doc headers.
- Automatically registers the new module in:
  - `Cargo.toml` (`[workspace.dependencies]` and any members not already covered by workspace paths or globs);
  - `modules.toml` (`[modules.<slug>]`);
  - `apps/server/Cargo.toml` (`mod-<slug>` feature and dependency wiring);
  - `crates/modules/rustok-distribution/Cargo.toml` & `src/lib.rs` (`build_registry()` wiring);
  - `crates/utils/rustok-migrations/Cargo.toml` & `src/lib.rs` for a wired persisted owner. The new migration follows the latest dated migration in the workspace and enters the canonical CLI and server plan.
  - Central docs: `docs/modules/registry.md`, `docs/modules/_index.md`, and `docs/modules/UI_PACKAGES_INDEX.md`.
  - Owner plans: `docs/modules/implementation-plans-registry.md`; generated plans
    include FFA/FBA and release/data readiness, with `data boundary: none` and
    no automatic rollback approval for the unverified identity.
- After applying the complete plan, runs `cargo xtask module lint <slug>` and then `cargo xtask module validate <slug>`, unless `--skip-validate` is explicitly supplied. A failure returns a non-zero result and starts recovery.

**Verification and remaining limitations:** The generator builds a complete
source/registration plan before writing. `--dry-run` prints unified diffs for
all planned files, including complete content for newly created files. Updates
show the SHA-256 of the original bytes and creates require an absent path.
The preview leaves workspace source and registration files untouched.
Both preview and apply reject occupied directories for the native crate and any
Next package or route the selected profile creates. Each new
directory requires an existing parent directory.
TOML edits resolve exact keys and preserve existing comments, order, whitespace
and line endings. Planning rejects occupied dependency and feature keys,
conflicting module identities and excluded workspace paths.
Next Admin alias edits resolve the parsed `compilerOptions.paths` object in
`tsconfig.json`, preserve the surrounding bytes, and reject existing aliases or
malformed path mappings.
Markdown entries go into the parsed tables and lists for their owning sections.
The distribution entry is placed before the parsed promotion call in
`build_registry`. Planning checks occupied identities and verifies each entry
after insertion while preserving the existing file bytes.
Required registration postconditions run
even with `--skip-validate`. A live run holds one workspace lock from recovery
and planning through validation and commit. It saves original registration bytes
and complete payloads before publishing any workspace changes. Recovery can
resume after process termination and preserves changed targets and foreign files.
`--skip-server-wire` leaves the server, distribution and composed migration registration
unchanged, while the workspace, module manifest and docs are still registered.
`--skip-validate` explicitly leaves the module registered but unverified.
Passing lint and metadata validation still does not prove compilation, behavior,
FBA runtime readiness or functional FFA/Next.js parity. Identity-only UI crates
are unmounted drafts. Persisted UI packages mount the selected routes and use
the owner operations. Golden plan-tree and renderer snapshots run in
`cargo test -p xtask`. The dedicated
`scripts/ci/verify-scaffold-matrix.sh` workflow generates headless, admin,
storefront and dual modules, runs the scaffold's lint/metadata validation,
tests every generated crate, and checks both UI surfaces under CSR, hydrate
and SSR features. This proves generated-source compilation, not business
behavior or functional cross-client parity. Persistence still requires a
real owner schema.
Classic Next.js packages remain Next-host owned; live UI wiring is checked by
the generic native-module lint, while functional cross-client parity needs
separate evidence.

### Generate a localized record owner

For a compact, headless owner, use the embedded localized record profile:

```powershell
cargo xtask scaffold warehouse_notes --with-db --entity note --local-records
cargo test -p rustok-warehouse-notes --lib --test record
```

#### Optional native Flex donor

~~~bash
cargo xtask scaffold warehouse_notes --with-db --entity note --local-records --with-flex Posts
~~~

The switch explicitly selects the platform permission Resource (Posts in
this example). Without the switch, no Flex dependency, registration or
storage integration is emitted. The selected headless profile registers
warehouse_notes.note, uses only flex-ports in its normal dependencies,
and receives the owner-selected transaction admission and value participant.
Its owner revision, exact locale field edits, clear and hard-delete cleanup
share the owner transaction. The generated record tests exercise both
SQLite and disposable PostgreSQL. The targeted matrix selector is
`cargo xtask module verify-scaffold --offline --flex-donor-only`; it also
compiles the generated opt-in server profile. Native FFA/publication/standalone
combinations are currently rejected rather than emitting a nonfunctional
adapter. See the [Flex donor conformity queue](../crates/modules/flex/docs/implementation-plan.md#uniform-donor-conformity-queue).


It generates the schema, a service with typed permissions, localized create,
read and title edits, and a migrated test fixture. The owner uses revision
checks and the platform locale fallback. The profile omits publication,
Outbox, public Search and Index, Cache, GraphQL and UI packages. Connect a
capability when the owner has a consumer for it.

For one real embedded consumer, add `--fba-resource Posts --fba-embedded`:

```sh
cargo xtask module new warehouse_notes --with-db --entity note --local-records --fba-resource Posts --fba-embedded
cargo test -p rustok-warehouse-notes --test embedded_record_port
```

The host binds `EmbeddedRecords` to a dedicated service actor and tenant
allowlist. The consumer imports only `rustok-warehouse-notes-ports`; the
owner alone owns persistence and durable operation receipts. The generated
package has no gRPC, protobuf build or service target. The two scaffold
aliases accept the same flags.

Use `cargo xtask module verify-scaffold --record-ports-only` for the
disposable private, embedded and service fixtures plus the separate Cargo
consumer. To also run the separate-process gRPC case, set both
`RUSTOK_SCAFFOLD_FBA_EMBEDDED_POSTGRES_URL` and
`RUSTOK_SCAFFOLD_FBA_REMOTE_POSTGRES_URL` to distinct, empty, disposable
PostgreSQL databases. Set neither for the SQLite-only run. This verifies the
compact localized record fixture, not publication or tenant lifecycle.

Use `--fba-resource Posts` without `--fba-embedded` to generate the separate-process record capability.
The selected resource grants the configured service actor read, create and
update operations in the explicitly configured tenants. The ports package
offers a contract-only and a `grpc-client` build. An embedding consumer binds
`RecordDeployment::Embedded` or `RecordDeployment::Grpc` at startup.

```sh
cargo xtask scaffold warehouse_notes --with-db --entity note --local-records --fba-resource Posts
cargo xtask module lint warehouse_notes --fba
cargo run -p rustok-warehouse-notes --bin rustok-warehouse-notes-service --features service
```

Before starting the service, apply the migration plan to its PostgreSQL
database. Set `WAREHOUSE_NOTES_DATABASE_URL`, `WAREHOUSE_NOTES_GRPC_BIND`,
`WAREHOUSE_NOTES_GRPC_ACTOR` (non-nil UUID), `WAREHOUSE_NOTES_GRPC_TENANTS`
(allowed UUIDs separated by commas), and `WAREHOUSE_NOTES_GRPC_TOKEN`
(dedicated high-entropy bearer). Configure `WAREHOUSE_NOTES_TLS_CERT` and
`WAREHOUSE_NOTES_TLS_KEY`. Local fixtures can set
`WAREHOUSE_NOTES_ALLOW_INSECURE_LOOPBACK=true` with a loopback address.
The module uses durable operation receipts for port writes.

Omit `--local-records` to generate a standalone publication owner:

```sh
cargo xtask scaffold knowledge_base --with-db --entity article --fba-resource Posts --ui storefront
```

The service adds publish and withdrawal commands, published detail, and exact
publication checks for batches of up to 128 record/locale/revision keys.
Publication and edits to published records commit a sealed refresh event in
the owner database. Run the platform Outbox relay on that database. The host
acknowledges delivery after Search and Index update their projections.

For a split deployment, enable the module in the host build. Set
`KNOWLEDGE_BASE_INDEX_TOKEN` on both the owner and the host to a dedicated
high-entropy credential distinct from `KNOWLEDGE_BASE_GRPC_TOKEN`.
On the host set `KNOWLEDGE_BASE_INDEX_PROVIDER=grpc`,
`KNOWLEDGE_BASE_INDEX_ENDPOINT` to the owner's HTTPS origin, and
`KNOWLEDGE_BASE_GRPC_ACTOR` to the owner's configured actor UUID.
The owner limits replay to `KNOWLEDGE_BASE_GRPC_TENANTS`. A local fixture
can enable `KNOWLEDGE_BASE_INDEX_ALLOW_INSECURE_LOOPBACK=true` on the host
alongside the owner's loopback setting. For privately issued HTTPS
certificates set `KNOWLEDGE_BASE_INDEX_CA_CERT_PATH` to a regular PEM CA
certificate bundle (maximum 1 MiB). An explicit bundle replaces public
roots; malformed, empty, oversized or unreadable files reject composition,
never silently fall back to public trust. The endpoint identity is still
verified against the certificate SAN, and a CA bundle cannot be used with
plaintext. Index and Admin share one endpoint/TLS policy snapshot per
runtime extension composition. Replace the root file and recompose the
host to adopt new trust; existing channels retain their previous trust.
With no CA file configured HTTPS retains the standard public roots.
The host uses the remote reader for live Index refresh and replay. An
unset provider selects embedded replay.

The host exposes `storefrontKnowledgeBaseRecords` and
`storefrontKnowledgeBaseRecord` for the remote profile. Enable the module
and its `public_discovery_enabled` setting for the tenant, allow it on the
resolved Channel, and configure the host's Index continuation keyring for
pagination. [Keyring configuration](../crates/modules/rustok-index/docs/m6-source-continuation-server-keyring.md)
Request up to 256 items per page. Keep following `nextCursor` on an empty
page when `hasMore` is true.
The owner checks the exact locale and publication revision before a list
item is returned. Generic Index queries keep remote rows hidden.
The optional `--ui storefront` registers the module route in Leptos and
Next.js. Leptos uses the native reader when mounted in `apps/server`. Next.js
uses the generated GraphQL documents, which are also used by the Leptos CSR
adapter. Search consumes the owner Outbox events and verifies publication
against the same read-only owner endpoint. The storefront search form uses
numbered Search pages. Browse uses Index cursors.

The standalone publication owner provides an administrative list with
tenant-wide `List` permission. Independent owner translation writes accept
an explicit neutral runtime locale, even when a selected Channel's display
policy excludes it; owner-wide publication is not a Channel grant. The
generated admin GraphQL verification checks that boundary and FBA exact
receipt replay across policy changes. The administrative list searches live
drafts and published records through the shared table predicate. A trusted gateway can use the separate
`RecordAdminPort` and its `ExecuteAdmin` RPC for list, detail, create, edit
and publication. Configure `KNOWLEDGE_BASE_ADMIN_TOKEN` on the owner only
when such a gateway is deployed. Use an independent secret for administration,
Index replay and service operations. The gateway must check live Auth and RBAC
for every delegated call or retry. Pass an exact permission, actor UUID and,
for writes, a non-nil operation UUID. The generated platform admin routes
use the same gateway for GraphQL and Leptos native requests. Generate both
admin packages with `--admin-resource Posts --ui admin` or `--ui dual`
alongside `--fba-resource Posts`. The resources must match. The host selects
the embedded owner by default. For an independent owner, the host uses the
same `KNOWLEDGE_BASE_INDEX_PROVIDER` and `KNOWLEDGE_BASE_INDEX_ENDPOINT`
as replay and uses `KNOWLEDGE_BASE_ADMIN_TOKEN` for the gateway credential.
Plaintext requires the explicit loopback fixture setting on both ends.
Each write sends an operation UUID and both interactive clients
reuse it for one retry when the response outcome is uncertain.

Add `--with-public-cache` to this standalone storefront to cache public detail
on the host. Each lookup first checks publication and the exact-locale revision
through the dedicated read-only gRPC port. A miss fetches the title from the
owner. Edits and withdrawals take effect even before the next Outbox delivery.
If Cache is unavailable, the reader uses the owner directly. This flag adds no
Cache runtime dependency to the standalone service.

```powershell
cargo xtask scaffold knowledge_base --with-db --entity article --no-ui
cargo test -p rustok-knowledge-base --lib --test record
```

This scaffold provides an embedded service that creates records, saves explicit
locale copies using a required revision, and reads the effective locale with
fallback. The service takes a typed permission resource at composition. It
creates drafts without refresh events. Publication, edits to published copy,
and withdrawal append separate Index and Search refreshes in the owner
transaction through the Events writer selected by the host.
The module registers the localized Search projection through the neutral owner
source contract. Storefront corpus admission belongs to the host.
For the embedded profile, add `--with-public-cache` to a mounted storefront to cache record
details through the host's Cache service. Native and GraphQL use the same
reader. It checks Channel, tenant discovery and the live owner revision before
lookup. Missing cache infrastructure or a failed cache read falls back to the
owner repository. Embedded callers may use `with_public_cache` to supply a
backend explicitly.
The admin list uses `rustok_core::table_search::TableSearch` over the current owner titles,
including drafts and all translations. PostgreSQL supports the platform's
full-text syntax and literal substrings. SQLite supports literal substrings.
Publication filters, a distinct record count and stable sorting apply before
paging. An embedding host can attach the platform
settings reader to apply the tenant's `admin_page_size`.

The generated `tests/record/main.rs` suite declares separate fixtures, lifecycle,
rollback, list, Search and settings modules. Its tests apply the platform and
owner migrations, check permissions and transaction rollback, and on PostgreSQL
replay persisted events through
the Search listener and queries the resulting index through explicit storefront
audience admission.
Set `RUSTOK_SCAFFOLD_TEST_POSTGRES_URL` to a dedicated PostgreSQL test instance
and run `cargo test -p rustok-knowledge-base --test record
lifecycle::postgres_localized_publication_reaches_search -- --ignored --exact`. The test
creates and drops its private database.

Run `cargo xtask module verify-scaffold --generated-api-tests-only` for the
disposable embedded profile. It verifies all five draft cases, the public
GraphQL contract, response mutations and recovery, preservation of handwritten
edits, identity-only omissions and the GraphQL-only consumer. No external
service or UI host is needed. The optional PostgreSQL extension executes
the admin and public GraphQL cases only.
Append `--dry-run` to print the fixture, provider and service requirements,
dependency-graph command, named positive tests and expected negative assertion
without creating a disposable checkout or building the generated packages.
For the same two native schema contracts on PostgreSQL as well, explicitly
add `--postgres` and set `RUSTOK_SCAFFOLD_TEST_POSTGRES_URL` to a disposable
PostgreSQL server with permission to create databases. Each named ignored
test creates its own database through the shared supervised fixture and
drops only that database; no external service is selected by default. The
`--postgres --dry-run` preview lists both exact ignored test commands and
the name of the required environment variable, never its value. The
intentional response regression still executes only the SQLite case.

For the generated FBA admin GraphQL contract, use
`cargo xtask module verify-scaffold --generated-fba-api-tests-only`.
This tests only the generated `fba_graphql` integration target against the
actual registered embedded administration provider with explicit fixture-local
delegation and static settings. The generated documents carry the caller
operation UUID: create, edit and publication must replay their completed
owner receipt without duplicating records or Outbox facts, and permission
revocation must deny the replay. A foreign tenant cannot read or edit the
record. The profile rejects default server, unrelated owner and UI host
dependencies and checks a disposable response mutation fails at its title
assertion. Append `--postgres` with the same explicitly disposable
`RUSTOK_SCAFFOLD_TEST_POSTGRES_URL` for a supervised PostgreSQL database;
`--dry-run` previews both commands without printing any credential.
This is native GraphQL with an embedded FBA provider, not mounted HTTP,
production credential revalidation or remote gRPC evidence. The feature
graph explicitly excludes generated service/client features rather than
the shared telemetry stack's Tonic dependency.

For generated native HTTP use
`cargo xtask module verify-scaffold --generated-mounted-api-tests-only`.
`--dry-run` previews the two named generated SSR packages, three exact
owner contracts, one FBA retained journal check and four standalone form
render/admission checks, dependency and feature graphs and disposable
SQLite fixtures; no browser, host, non-durable event fallback or external
service is selected. Actual
registered Leptos server functions are exercised through their HTTP handler with explicit fixture admission.
The independent JSON and typed rejection checks cover tenant isolation,
revision conflicts, publication effects and embedded FBA receipt replay.
The generated HTML forms carry the actor/tenant precondition, original
revision and explicit publication intent; the actual form handler denies
retargeted and cross-origin submissions. The FBA owner fixture verifies
reconstruction and replay of that intent even after a later withdrawal.
A disposable native title mapping must fail at its named assertion.
Add `--postgres` with an explicitly disposable
`RUSTOK_SCAFFOLD_TEST_POSTGRES_URL` with CREATE DATABASE; the matrix then runs
the same native mounted, FBA mounted and FBA replay contracts against three
independently supervised PostgreSQL databases. The dry-run lists these
ignored cases only when explicitly selected and never reads the URL.

For a real standalone HTML form through the remote FBA GraphQL owner use
`cargo xtask module verify-scaffold --generated-selected-standalone-form-api-tests-only --postgres`
with the explicit disposable PostgreSQL URL. It supervises the selected
remote owner and a loopback GraphQL schema, and mounts the unmodified emitted
URL-encoded server function in an exact child test. Check HTML redirects,
discarded committed responses, exact body/UUID replay, restored authority,
durable receipts and Outbox; invert the emitted publication intention to
prove the owner assertion rejects it. The request-local verified session is
a fixture projection, not production cookie verification or browser runtime.
`--dry-run` previews the same named case, graph and negative control.

For a native public SSR storefront run
`cargo xtask module verify-scaffold --generated-public-mounted-api-tests-only`.
It sends an independent JSON detail request through the registered
Leptos handler and checks the exact wire response, publication visibility,
locale fallback, tenant isolation, Channel selection and effective policy
denials, missing authority and the absence of read-side Outbox writes. The
real owner command produces the publication; no Index or Search runtime,
host or unrelated owner is selected for this detail-only fixture.
Use `--postgres` for the same contract on an explicitly disposable
supervised PostgreSQL database, or `--dry-run` to preview the named
commands. The existing named public GraphQL admission case also runs to verify the shared fixture. The fixture selects public cache and supplies the exact Channel-bound language projection: a disabled transport preference uses the admitted effective language, and detail follows only the policy's exact fallback candidates. Missing, foreign or inconsistent policy refuses provider dispatch; an owner-local cached fallback cannot satisfy an exact Channel candidate. Three disposable controls (storefront title, raw preference and wrong cached copy) must fail at their named assertions. FBA storefront, real browse/search provider and production host middleware evidence are separate gates.

For the FBA storefront use
`cargo xtask module verify-scaffold --generated-fba-public-mounted-api-tests-only`.
The real HTTP detail request exercises the owner’s registered exact localized
Index reader through an explicit fixture-local public reader and real
RecordPort publication/withdrawal commands; wrong tenant, Channel or policy,
unavailable reader, exact locale and no read-side Outbox writes are checked.
Add `--postgres` for the same ignored case on supervised PostgreSQL.
The profile excludes the Distribution, real browse/Search and remote service
runtime and must reject a disposable FBA storefront title regression.

Use `cargo xtask module verify-scaffold --generated-fba-public-collection-api-tests-only`
for generated FBA public GraphQL and mounted HTTP detail/browse/search wire
contracts. Add `--postgres` for the two new named supervised database cases.
The fixture uses actual owner publication and exact localized Index reads
for every selected candidate; its continuation and ranked candidates are
explicit fixture witnesses, not production Index/Search evidence. Assert
opaque cursor forwarding, search term/page/limit/transport, quota denial
before provider dispatch, tenant/Channel/policy denial and no read-side
Outbox writes. Both generated FBA public transports forward the matching
host Channel language projection; a disabled display preference falls back
to the admitted effective locale, and a missing or mismatched projection
cannot dispatch. Two disposable title-response regressions and one bypass
of the shared Channel locale selector must fail at the corresponding named
consumer assertions.
Both storefront server functions explicitly select the JSON input codec:
the default form codec serializes `Browse { after: None }` without a route,
so a fresh browse could fail before dispatch. The focused matrix also runs
the two affected detail/codec cases once on SQLite, not the general suite.

For real selected native public projections use
`cargo xtask module verify-scaffold --generated-selected-public-projection-api-tests-only --postgres`.
This creates an external integration crate with the generated owner selected
in the actual Distribution and its native storefront SSR, not the default
host. It uses actual PostgreSQL Index, Search and Channel query providers
and delivers the persisted owner publication facts to their registered
listeners directly. The named GraphQL and mounted JSON contract covers
real continuation, ranked pages, tenant/Channel admission, stale projection
visibility, withdrawal and replay, with explicit fixture effective policy.
The native generated Search source carries the owner revision and verifies
locale, revision and title through its exact owner reader before exposing a
projection hit; ID-only candidates cannot establish visibility.
The dependency graph excludes unrelated owners and non-durable test fallback.
The selected fixture also narrows its exact Channel language projection:
a disabled French preference must select the real English Index/Search
rows, missing or foreign projections must refuse, and a French continuation
must not be accepted for English. The two negative controls change the
mounted title mapping and bypass Channel locale selection before provider
dispatch.
Use `--dry-run` to inspect the exact test, dependency graph and disposable
PostgreSQL requirements (`pg_trgm`). This does not test broker
delivery, host middleware or remote projection providers.

Use `cargo xtask module verify-scaffold --generated-remote-release-api-tests-only --postgres`
for independent compact FBA release executable acceptance. The runner builds
the generated server-only owner and separate client-only consumer crate
with `cargo build --locked --release`, stages the exact Cargo executable
artifacts with byte counts and SHA-256, then starts only deployed copies in
fresh runtime directories with cleared inherited environment. Actual owner
schema preflight, explicit private CA and credentials, independent process
redeployment and durable receipt replay are required; a modified artifact
must be rejected before execution. Requires the disposable PostgreSQL URL
and OpenSSL. This does not publish a registry package, deploy to a public
network, or certify production ingress/PKI.

Use `cargo xtask module verify-scaffold --generated-remote-package-api-tests-only --postgres`
for the independent Cargo source package lifecycle. It builds actual Cargo
archives for the generated ports and their required foundational packages
(including the workspace-patched Fluent crates), exposes them only through
a disposable `file://` Git registry index, and builds an external consumer
with registry versions and no checkout paths or patches. A compatible patch
upgrade, a yanked version, a locked consumer and a corrupt archive are
verified using Cargo's own resolution/checksum enforcement. The old and
updated registry consumers separately execute the real TLS owner contract
against disposable PostgreSQL and must replay the original UUID receipts.
Requires Git, OpenSSL, registry dependency resolution, and explicit PostgreSQL;
a fresh registry cannot use `--offline`. No public registry publication,
production module control-plane installation or external deployment is made.

Use `cargo xtask module verify-scaffold --generated-native-control-plane-api-tests-only --postgres`
to qualify the generated native owner's **control-plane preparation**. On a
disposable PostgreSQL instance with the selected composition-base migrations,
derive portable registry metadata from the actual generated module, upload
it to private filesystem storage, claim and independently reverify the
exact stored bytes for two versions, and reject mismatched version/checksum
and missing canonical publication evidence. The static fixture declaration
contains no executable artifact digest. Separately package the actual
generated source into a private CAS, create and read two immutable native
composition build candidates, verify intake/lease replay and authorization,
and prove the serving snapshot has not changed. This is the native candidate
boundary, not dynamic module installation, a signed native release, or
production deployment. The dry-run lists two separate fully qualified Cargo
commands with `--exact --ignored`; execution attempts both individually even
if one fails. No full server compilation or general suite is needed.

Use `cargo xtask module verify-scaffold --generated-native-server-publication-tests-only --postgres`
for the next isolated native publication boundary. It creates a real generated
source/candidate and lease, constructs the signed OCI inventory from an
actual local fixture executable, verifies the manifest digest and a local
Ed25519 signature, and settles/reverifies the real owner receipt against
disposable PostgreSQL. Wrong code, lease, toolchain, signer, layer, revoked
authority, receipt conflicts and immutable-row mutations fail closed. This
does not compile production Core, contact a registry, use KMS/Cosign, authorize
installation, or change serving state. Its preview and execution select only
the exact named publication case.

The publication profile also exercises the mandatory owner reservation and
exact signing attempt, refusal before reservation, checks of the same
inventory and authority, and immutable settlement. Its populated rollback
control removes empty later ledgers in reverse dependency order, requires
the specific nonempty intent/publication migration errors, and rolls back
the transaction to preserve the receipt, intent and dependent ledgers.

Use `cargo xtask module verify-scaffold --generated-selected-fba-public-projection-api-tests-only --postgres`
for the actual selected **remote FBA** public projection composition. A
supervised generated service on loopback owns one PostgreSQL database and
the host Index/Search projections and Channel/settings own a second, with
no generated owner table in the host. Record writes and exact owner reads
use their distinct gRPC credentials. The real registered Index and Search
listeners consume the same sealed persisted publication facts through the
actual owner Outbox relay and acknowledged in-process dispatcher. Failure
while the gRPC owner is stopped leaves the fact pending with a persisted
retry; recovery settles it, and duplicate publication delivery after
withdrawal cannot restore obsolete projection copies.
The generated GraphQL and mounted JSON consumers check encrypted cursor
continuations (tenant, Channel, locale and tamper boundaries), ranking,
stale revisions and withdrawal, remote failure/restart and independent
module allowance revocation. The same actual remote owner and both
projection readers also check an English-only Channel projection with a
disabled French preference, exact remote detail, denied locale projection
and cross-locale cursor refusal. Disposable mounted title and locale
selection mutations must fail at their exact assertions. External
PostgreSQL, selected gRPC service and explicit fixture policy/key material
are visible in the dry run; this
does not certify a separate broker deployment or production host middleware.

Use `cargo xtask module verify-scaffold --generated-selected-fba-public-tls-projection-api-tests-only --postgres`
to exercise the same selected public GraphQL/HTTP and acknowledged relay
contract through a real TLS owner with an ephemeral private CA. OpenSSL
is required; the dry run lists the named test and external prerequisites.
A host composed with the wrong CA must refuse a live owner and leave the
relay fact pending without materializing either projection. Correct trust
allows the scheduled retry to settle; after certificate rotation, existing
channels fail closed until explicitly recomposed. The case checks stale
projection/withdrawal, redelivery and both public transports, not a separate
broker, ingress, or production PKI deployment.

Use `cargo xtask module verify-scaffold --generated-selected-fba-broker-api-tests-only --postgres`
for the separate Iggy broker route. Supply a disposable PostgreSQL URL,
a separately running loopback Iggy socket through
`RUSTOK_SCAFFOLD_TEST_IGGY_ADDRESS`, and explicit fixture username/password
through `RUSTOK_SCAFFOLD_TEST_IGGY_USERNAME` and
`RUSTOK_SCAFFOLD_TEST_IGGY_PASSWORD`. The actual generated TLS owner,
broker-only relay, registered persistent group and real Index/Search check
independent broker acceptance, handler/cursor obligations, retention holds,
redelivery after owner recovery and replay after source retention. Once
settled, a French-only projection must not expose a record to an
English-only, absent, unbound or foreign Channel language projection in
GraphQL or mounted HTTP. Re-admitting French must leave owner facts,
projection rows, completion receipts and broker offsets unchanged. A
restricted computer may use `cargo xtask module verify-scaffold
--generated-selected-fba-broker-api-tests-only --compile-only` (without
`--postgres`) to compile the same named harness without PostgreSQL, Iggy,
OpenSSL or fixture credentials. The dry-run lists no runtime service
requirements or runtime assertions; the two modes are mutually exclusive.
Compilation is not runtime evidence. The dedicated Generated FBA broker evidence workflow executes only this
profile on a pinned Iggy release and disposable PostgreSQL, not the general
platform suite.

Use `cargo xtask module verify-scaffold --generated-selected-next-storefront-api-tests-only --postgres`
for the actual generated Next Storefront TypeScript route/model and transport,
existing Apollo executor and Web-binding helpers, on the selected remote
FBA owner and live Index/Search with acknowledged Outbox delivery. A
27-French-record primary tenant exercises real 25-item cursor continuation
and ranked paging; a foreign record, tampered/scoped cursor, withdrawal
before replay and allowance revocation verify fail-closed behavior. A
separate English record witnesses narrowing one Web-bound Channel while
the raw client preference stays French, including detail, cursor refusal,
the unchanged alternate Channel and restoration without owner effects.
Compare actual mounted Leptos first pages and require both title and locale
selector mutations to fail. Only the mandatory pinned frontend npm closure
is installed; no full browser or default platform host is started.

Use `cargo xtask module verify-scaffold --generated-selected-next-admin-api-tests-only --postgres`
for the actual generated Next Admin TypeScript transport with the existing
host Apollo executor, supervised Node 24+ and two disposable PostgreSQL DBs.
The fixture's loopback GraphQL bridge deliberately discards a committed reply,
then observes exact UUID replay; reauthorization denial on a retry must not
create another receipt. It also checks edit/publication and mounted Leptos
read parity. Install only the pinned mandatory Apollo closure from the
host lock. No full Next browser host, default platform or production
authentication middleware is exercised.
It also checks a genuine retryable INTERNAL_ERROR from an unavailable
gRPC owner and recovery using the same command UUID, terminal refusal
without resend, and preservation of prior uncertainty after a revoked
retry. One exact generated Leptos retry unit checks parity; no full UI
suite.


Use `cargo xtask module verify-scaffold --generated-selected-fba-admin-api-tests-only --postgres`
for actual generated remote FBA administration through GraphQL and mounted
JSON. Two separately provisioned PostgreSQL databases and a supervised
generated gRPC service keep owner data outside the selected host. A shared
operation UUID must replay across transports, preserve the delegated user
in the durable receipt and publication fact, and recheck current allowance
and permissions. The isolated service also exercises credential boundaries,
conflicts and restart; dependencies exclude the default host and unrelated
owners. Fixture delegation is not production RBAC or middleware.

Use `cargo xtask module verify-scaffold --generated-selected-fba-tls-api-tests-only --postgres`
for the separate selected Distribution private-CA profile. The actual
generated owner service is supervised on loopback TLS with ephemeral
OpenSSL CA and leaf identities. The selected Admin and Index registrations
must share the same explicit trust policy; the actual GraphQL and mounted
native writes, exact Index reads, wrong trust refusals, and owner receipt/
fact invariance are checked against separate disposable PostgreSQL databases.
Changing the CA file leaves existing providers unchanged, new composition
adopts the new root, and replacing the owner's TLS identity during a real
restart permits authorized replay only after trust is updated. Missing,
malformed, empty and oversized explicit CA files refuse composition.
`--dry-run` previews the named test. This profile is not deployed ingress
or production PKI evidence.

Use `cargo xtask module verify-scaffold --generated-remote-port-api-tests-only --postgres`
for the portable generated RecordPort consumer bound through its real
published gRPC client, using an independently acquired disposable PostgreSQL
database and a supervised generated service on loopback only. Set
`RUSTOK_SCAFFOLD_TEST_POSTGRES_URL` with CREATE DATABASE permission.
The owner receipt survives service termination and restart, and wrong credentials,
actor and tenant, including an admitted foreign tenant, cannot access or mutate
the record. The independent client builds without owner, storage or host
dependencies and with client, not server, features. A deliberate gRPC decoded
title mutation must fail at the portable consumer assertion.
`--dry-run` shows commands and external requirements without reading secrets.

Use `cargo xtask module verify-scaffold --generated-remote-tls-api-tests-only --postgres`
for the separate authenticated TLS RecordPort profile. It generates a fresh
owner and independently compiles the published client, uses a private
disposable PostgreSQL database and the actual generated gRPC service on
loopback. OpenSSL `req` and `x509` must be installed; the fixture creates
two private, short-lived CA/leaf pairs and removes their private keys after
the test. No deployment keys or public service are involved.
`--dry-run` previews exactly one named PostgreSQL case and all negative
controls before provisioning anything.

The service refuses absent or incomplete TLS configuration when insecure
loopback is not explicitly enabled. A trusted CA and matching IP SAN grant
transport admission; an unknown CA, wrong identity, plaintext, default
public roots, and wrong service credential cannot write or create an
owner receipt. Restart the actual service with a different root and leaf:
the retired root must fail, the new root permits the same original UUID
to replay from the durable receipt, and one owner record remains at its
committed revision. The portable owner contract still checks actor/tenant
isolation and conflict replay. This loopback TLS profile does not claim
external TLS deployment, production PKI management, mTLS or real ingress
qualification.

Use `cargo xtask module verify-scaffold --generated-port-api-tests-only`
for an embedded **port-only** profile without an HTTP or GraphQL surface.
The portable generated `tests/record/port_consumer.rs` is compiled unchanged
as an independent crate using only the published ports package and its
foundational argument types; the actual generated owner integration test
calls that same consumer through the real embedded `RecordPort` against
migrated SQLite. It checks typed replies, actor and foreign tenant refusal,
stale revision, receipt replay, persisted copies and zero publication facts
for this local-only owner. The matrix excludes unrelated owners and verifies
that the independent graph contains no host, owner, database or network
adapters. A deliberate disposable owner-title regression must fail at the
consumer assertion. Append `--dry-run` to preview the exact named commands,
fixture, providers and absence of external services by default. Add
`--postgres` with the same disposable test URL to run the identical
embedded consumer/receipt/state assertions against a supervised PostgreSQL
database. The independent consumer dependency contract remains unchanged.

To verify the generated, embedded Index browse profile separately, set
`RUSTOK_SCAFFOLD_TEST_POSTGRES_URL` to a disposable PostgreSQL role/database
that can create a test database, then run
`cargo xtask module verify-scaffold --offline --public-index-only`. This
compares both aliases, applies the scaffold, checks the normal dependencies
and exercises the generated storefront GraphQL query. Use `--public-search-only`
for the generated ranked Search lifecycle and native storefront SSR build.
Both profiles require the disposable PostgreSQL URL. Use `--public-cache-only`
for both generated public detail profiles, with and without the mounted cache.
It runs SQLite coverage by default and adds PostgreSQL coverage when the URL
is set. Its host cache backend is in memory.

Use `cargo xtask module verify-scaffold --offline --public-events-only` for the
embedded publication contract through a live Iggy broker. Set
`RUSTOK_SCAFFOLD_TEST_POSTGRES_URL` to an isolated PostgreSQL TCP instance with
`wal_level=logical` and a role allowed to create databases and replication slots.
For password authentication also set
`RUSTOK_SCAFFOLD_TEST_POSTGRES_REPLICATION_PASSWORD`. Set
`RUSTOK_SCAFFOLD_TEST_IGGY_ADDRESS` to an isolated TCP broker using the fixture
credentials (`iggy` / `iggy`). The fixture creates a private database and broker
stream. It checks rollback after a failed second journal append, then drives
publish, edit and withdrawal through the journal, broker and real Index/Search
handlers. It checks locale copies and broker offsets across consumer restarts,
with no fallback rows in `sys_events`.
Use disposable instances; the test does not remove its broker stream.

For standalone Outbox publication, run
`cargo xtask module verify-scaffold --offline --standalone-outbox-only`.
Set `RUSTOK_SCAFFOLD_FBA_EMBEDDED_POSTGRES_URL` and
`RUSTOK_SCAFFOLD_FBA_REMOTE_POSTGRES_URL` to two distinct, empty, disposable
PostgreSQL databases; the test applies owner and Outbox migrations. The matrix
also runs the SQLite case, launches the generated gRPC owner, and checks
publication, revision replay, rollback, and relay delivery to a recording sink.
It does not run a broker or qualify a deployed projection consumer.

For acknowledged delivery to the real Index and Search handlers, run
`cargo xtask module verify-scaffold --offline --standalone-projections-only`.
Use a fresh disposable PostgreSQL pair for this run: the embedded URL holds
only the projection host and the remote URL holds the generated owner and its
Outbox. The fixture checks scheduled retry after an owner outage, exact-locale
projection after publication and edit, withdrawal, and late redelivery.
It uses in-process delivery acknowledgement, not a separate broker or mounted UI.

Run `cargo xtask module verify-scaffold --offline --composition-only` for the
P5 build-selection check. Both scaffold aliases are compared before apply.
Distribution is compiled twice with defaults disabled: with the generated
owner selected and with it omitted. The check compares the Cargo graph,
runtime registry, composition identity, migration inventory and Index/Search
source registrations. The native topology gate and tenant enablement validator
also check a fixture consumer's required provider version: absence, disabled
provider, incompatible and compatible versions, and a duplicate definition.
The test does not boot the HTTP server or write tenant state.

For a focused P7 admin-client check, run
`cargo xtask module verify-scaffold --offline --admin-clients-only` with
`RUSTOK_SCAFFOLD_NEXT_ADMIN_NODE_MODULES` set to an installed Next Admin
dependency directory. The dependencies are copied into the disposable
workspace, preserving relative package links. Install Chromium for Playwright
or set `PLAYWRIGHT_CHROMIUM_EXECUTABLE` to an existing executable. The fixture
uses local TCP ports 3275 and 3276. It drives the generated Next route through
the real development host, session and BFF against a test API, then runs the
generated Leptos SSR packages' native HTTP and render tests for both the
local-record and FBA Admin profiles. Their document-resource test reads
real owner data with the test host's `NativeReadScope` continuation and
checks that missing admission or refusal after the read cannot serialize
the record. Exact document projections compare the real SSR resource with
an independently admitted native HTTP read, including the complete list
and detail, scope and locale. Set the disposable
`RUSTOK_SCAFFOLD_TEST_POSTGRES_URL` (CREATE DATABASE permission) to additionally
exercise both generated Admin projections on PostgreSQL as well as SQLite.
It does not boot a production owner server or a mounted Leptos host.

`cargo xtask module verify-scaffold --offline --storefront-browser-only` with
`RUSTOK_SCAFFOLD_NEXT_STOREFRONT_NODE_MODULES` set to the installed Next
Storefront dependency directory runs a fresh dual module's actual Next
storefront route in Chromium without JavaScript. It uses ports 3277 and 3278
and two admitted local Web hosts at one fixture API, checking trusted domain
and tenant binding, independent Index cursors and Search pages, locale,
detail, disabled Channel and withdrawal. It is client contract evidence,
not a real owner/Index/Search execution or a mounted Leptos test.

### Mounted live storefront acceptance (Linux)

The [live browser launcher](../scripts/verify/verify-scaffold-live-storefront.py)
uses an empty, private PostgreSQL instance and the same real embedded server
for Next.js and Leptos. It needs PostgreSQL server/client binaries, installed
Next Storefront dependencies and Chromium. Do not point it at a serving
installation. Prepare an isolated snapshot from the current committed source
(the generator, not the test, writes the new module):

```bash
root="$PWD"
mkdir -p "$root/target"
work=$(mktemp -d "$root/target/scaffold-live.XXXXXX")
mkdir "$work/ws"
git archive HEAD | tar -xf - -C "$work/ws"
cd "$work/ws"
export CARGO_TARGET_DIR="$root/target" CARGO_INCREMENTAL=0 SQLX_OFFLINE=true
# The CLI embeds its workspace path. Keep its artifacts separate from the
# root and other disposable checkouts; only share owner/server build artifacts.
CARGO_TARGET_DIR="$work/cli-target" cargo build --offline --locked -p xtask
args=(scaffold_matrix_localized --with-db --entity product --admin-resource Posts --ui dual --with-public-cache)
"$work/cli-target/debug/xtask" scaffold "${args[@]}" --dry-run > "$work/preview-1"
"$work/cli-target/debug/xtask" module new "${args[@]}" --dry-run > "$work/preview-2"
cmp "$work/preview-1" "$work/preview-2"
"$work/cli-target/debug/xtask" module new "${args[@]}"
python3 - <<'PYTHON'
from pathlib import Path
import tomllib
source = Path("modules.toml").read_text()
modules = tomllib.loads(source)["modules"]
keep = {slug for slug, spec in modules.items() if spec.get("required")} | {"scaffold_matrix_localized"}
lines = []
for line in source.splitlines():
    key = line.split(" = ", 1)[0]
    if key in modules and key not in keep:
        continue
    line = {
        "embed_admin": "embed_admin = false",
        "integration_defaults": "integration_defaults = {}",
        "default_enabled": 'default_enabled = ["scaffold_matrix_localized"]',
    }.get(key, line)
    lines.append(line)
Path("modules.scaffold-live.toml").write_text("\n".join(lines) + "\n")
PYTHON
cargo tree --offline -p rustok-migrations --no-default-features \
  --features composition-base --prefix none > "$work/migrations-omitted.tree"
if grep -q '^rustok-scaffold-matrix-localized ' "$work/migrations-omitted.tree"; then
  echo "Unselected owner leaked into migration graph" >&2; exit 1
fi
cargo tree --offline --locked -p rustok-migrations --no-default-features \
  --features scaffold-matrix-localized-schema --prefix none > "$work/migrations-selected.tree"
grep '^rustok-scaffold-matrix-localized ' "$work/migrations-selected.tree"
export RUSTOK_MODULES_MANIFEST="$PWD/modules.scaffold-live.toml"
cargo build --offline --locked -p rustok-server --bin rustok-server --no-default-features \
  --features redis-cache,embed-storefront,mod-translation,mod-scaffold_matrix_localized
```

The generated workspace updates only its own lockfile with offline inputs.
Do not build another server into this target directory during acceptance.
Supply the actual PostgreSQL binary directory in `PG_BIN` (and its library
path if using extracted packages) and an installed browser in `CHROMIUM`:

```bash
python3 "$root/scripts/verify/verify-scaffold-live-storefront.py" \
  --workspace "$work/ws" --server "$CARGO_TARGET_DIR/debug/rustok-server" \
  --manifest "$RUSTOK_MODULES_MANIFEST" --pg-bin "$PG_BIN" \
  --next-dependencies "$root/apps/next-frontend/node_modules" \
  --chromium "$CHROMIUM" --log-dir "$work/logs"
```

The launcher creates and removes its database and signing keys, starts the
real server and Next dev host, drives both routes without JavaScript and
waits for the Index deletion and Search projection after withdrawal. The
operator mutations use the generated GraphQL operation documents and the
existing settings and Channel contracts. This is a reduced native owner
profile, not an external package lifecycle or browser hydration test.

### Mounted live Admin acceptance (Linux)

Reuse the same freshly generated disposable workspace and selected owner
server binary from the preceding procedure. Standalone Leptos Admin uses
the GraphQL transport, not the embedded native server-function adapter.
Build its actual document host with the same selected manifest:

```bash
cd "$work/ws"
cargo build --offline --locked -p rustok-admin --no-default-features --features ssr
python3 "$root/scripts/verify/verify-scaffold-live-storefront.py" \
  --profile admin --leptos-admin "$CARGO_TARGET_DIR/debug/rustok-admin" \
  --workspace "$work/ws" --server "$CARGO_TARGET_DIR/debug/rustok-server" \
  --manifest "$RUSTOK_MODULES_MANIFEST" --pg-bin "$PG_BIN" \
  --next-dependencies "$root/apps/next-admin/node_modules" \
  --chromium "$CHROMIUM" --log-dir "$work/admin-logs"
```

The Admin profile starts a new isolated PostgreSQL owner, Next Admin and
standalone Leptos Admin against that owner. It logs in through the real
browser forms, uses the generated record and settings routes and checks the
acknowledged values against the owner's public GraphQL documents. The
scriptless Leptos document does not establish embedded hydration parity.
Use `--next-admin-only` instead of `--leptos-admin` only for the narrower
Next Admin live gate; it does not certify both hosts.

### Standalone FBA browser form acceptance (Linux)

For the scriptless FBA record form gate, prepare the disposable source and
Core-plus-one manifest as in mounted live Admin acceptance, but generate
the **wired FBA admin-only** owner instead of the native dual fixture:

```bash
args=(scaffold_matrix_localized --with-db --entity product --fba-resource Posts --admin-resource Posts --ui admin)
"$work/cli-target/debug/xtask" scaffold "${args[@]}" --dry-run > "$work/preview-1"
"$work/cli-target/debug/xtask" module new "${args[@]}" --dry-run > "$work/preview-2"
cmp "$work/preview-1" "$work/preview-2"
"$work/cli-target/debug/xtask" module new "${args[@]}"
# Construct the selected manifest as above; embed_admin and embed_storefront
# must both be false. Resolve only the disposable generated lockfile.
export RUSTOK_MODULES_MANIFEST="$PWD/modules.scaffold-live.toml"
cargo tree -p rustok-server --no-default-features \
  --features redis-cache,mod-translation,mod-scaffold_matrix_localized --prefix none
cargo build --locked -p rustok-server --bin rustok-server --no-default-features \
  --features redis-cache,mod-translation,mod-scaffold_matrix_localized
cargo build --locked -p rustok-admin --bin rustok-admin --no-default-features --features ssr
python3 "$root/scripts/verify/verify-scaffold-live-storefront.py" \
  --profile standalone-form --leptos-admin "$CARGO_TARGET_DIR/debug/rustok-admin" \
  --workspace "$work/ws" --server "$CARGO_TARGET_DIR/debug/rustok-server" \
  --manifest "$RUSTOK_MODULES_MANIFEST" --pg-bin "$PG_BIN" \
  --next-dependencies "$root/apps/next-admin/node_modules" \
  --chromium "$CHROMIUM" --log-dir "$work/standalone-form-logs"
```

For this profile the dependency path may contain only the installed
lock-matched `@playwright/test`, `playwright`, and `playwright-core` packages;
the launcher checks their versions and copies only those packages. It
starts no Next process, no embedded client or projection check, uses a
fresh private PostgreSQL database and real Auth/RBAC/Modules host services.
The browser has JavaScript disabled. The generated form submissions prove
real cookie login, actual HTML redirects and the original operation UUID.
Resubmit the captured complete form POST from the authenticated browser
context, without reconstructing it from current data. Historical
publication receipts must not resurrect a withdrawn record; current
module admission, wrong actor, unauthenticated and cross-origin submissions
must fail. The HTTP resubmission is distinguished from DOM navigation.
This case does not certify a separate remote gRPC provider or hydrated
browser; those are independent profiles.

### Live Next FBA browser acceptance (Linux)

Reuse the same Core-plus-one freshly generated wired FBA admin-only owner
and selected backend build from standalone form acceptance. Install the
actual Next Admin dependencies from its lockfile in the disposable source:
no standalone Leptos binary, embedded host, public projection test, or
full Next test suite is required.

```bash
cd "$work/ws/apps/next-admin"
npm ci --ignore-scripts --no-audit --no-fund --cache "$work/npm-cache"
python3 "$root/scripts/verify/verify-scaffold-live-storefront.py" \
  --profile next-fba-admin --workspace "$work/ws" \
  --server "$CARGO_TARGET_DIR/debug/rustok-server" \
  --manifest "$RUSTOK_MODULES_MANIFEST" --pg-bin "$PG_BIN" \
  --next-dependencies "$work/ws/apps/next-admin/node_modules" \
  --chromium "$CHROMIUM" --log-dir "$work/next-fba-admin-logs"
```

This single browser case logs in through real Auth.js/Rustok credentials
and the Next BFF. Intercept only the selected generated create/title/
publication requests, forward each to its actual host, verify the committed
owner response, then discard two replies to exercise the same-tab journal
and explicit resend after reload. Clear browser cookies in the same tab
and log in again as the original actor; a stale BFF session fence must be
rejected before dispatch, while explicit resume uses the new admitted
session and the original UUID. Assert retained exact data, one owner
record, unchanged historical publication replay after withdrawal, current
tenant and module admission and four unique operation identities. The
test deliberately loses responses; it does not mock the GraphQL owner.
It uses an embedded FBA provider, not a separate deployed remote service.

### Mounted embedded Admin CSR acceptance (Linux)

The current embedded Admin host serves a WASM CSR document at `/admin`.
It is not the target SSR/hydrate document. For the focused browser fixture
reuse the fresh generated workspace, add the existing Content capability
to the selected manifest (required by the server's richtext-assets feature)
and explicitly enable the corresponding native `mod-content` server feature,
set `embed_admin = true` and `embed_storefront = false`, and use the exact
same manifest for both builds. Set `RUSTOK_MODULES_MANIFEST` to this snapshot.

```bash
cd "$work/ws"
RUSTOK_ADMIN_ROUTE_BASE=/admin/ cargo build --offline --locked \
  -p rustok-admin --bin rustok-admin --target wasm32-unknown-unknown \
  --no-default-features --features csr
npm ci --prefix apps/admin --offline --ignore-scripts --no-audit --no-fund
python3 "$root/scripts/verify/prepare-scaffold-embedded-admin.py" \
  --workspace "$PWD" --wasm "$CARGO_TARGET_DIR/wasm32-unknown-unknown/debug/rustok-admin.wasm" \
  --wasm-bindgen "$WASM_BINDGEN"
cargo build --offline --locked -p rustok-server --bin rustok-server \
  --no-default-features --features redis-cache,embed-admin,mod-content,mod-translation,mod-scaffold_matrix_localized
python3 "$root/scripts/verify/verify-scaffold-live-storefront.py" \
  --profile embedded-admin --workspace "$work/ws" \
  --server "$CARGO_TARGET_DIR/debug/rustok-server" \
  --manifest "$RUSTOK_MODULES_MANIFEST" --pg-bin "$PG_BIN" \
  --next-dependencies "$root/apps/next-admin/node_modules" \
  --chromium "$CHROMIUM" --log-dir "$work/embedded-admin-logs"
```

The bindgen CLI must match the generated workspace's lockfile exactly.
The fixture asset staging uses the actual app binary, canonical document
and CSS hook, but does not certify release Trunk/wasm-opt packaging. The
test sends the fixture's tenant header to the loopback host, follows the
real mounted browser routes and observes the selected GraphQL operation.
It also exercises the same owner's existing native HTTP server functions
separately; that is transport evidence, not proof of hydration.

### Opt-in embedded Admin hydration bootstrap (Linux)

The existing embedded CSR profile remains the release selection. The
explicit experimental host feature `embed-admin-hydrate` uses the real
server-rendered login route and the exact declared generated `records`
child URL with no query string. The owner route must explicitly export its
document read via manifest metadata. The host prepares the native owner
projection under admitted request authority, and keeps protected HTML
hidden/inert until independent browser Auth, Modules and owner data
comparison (including a second Modules observation) succeeds. Other
documents retain the non-secret deferred shell. A refused comparison
discards the old HTML and mounts fresh rather than claiming hydration.

Reuse the generated owner and selected Content/admin-only manifest from
the embedded CSR procedure. Build the client library (not the CSR binary)
and stage the hydration assets before compiling the native server:

```bash
cd "$work/ws"
RUSTOK_ADMIN_ROUTE_BASE=/admin/ cargo build --offline --locked \
  -p rustok-admin --lib --target wasm32-unknown-unknown \
  --no-default-features --features hydrate
python3 "$root/scripts/verify/prepare-scaffold-embedded-admin.py" \
  --hydrate --workspace "$PWD" \
  --wasm "$CARGO_TARGET_DIR/wasm32-unknown-unknown/debug/rustok_admin.wasm" \
  --wasm-bindgen "$WASM_BINDGEN"
cargo build --offline --locked -p rustok-server --bin rustok-server \
  --no-default-features --features redis-cache,embed-admin-hydrate,mod-content,mod-translation,mod-scaffold_matrix_localized
python3 "$root/scripts/verify/verify-scaffold-live-storefront.py" \
  --profile hydrated-admin --workspace "$work/ws" \
  --server "$CARGO_TARGET_DIR/debug/rustok-server" \
  --manifest "$RUSTOK_MODULES_MANIFEST" --pg-bin "$PG_BIN" \
  --next-dependencies "$root/apps/next-admin/node_modules" \
  --chromium "$CHROMIUM" --log-dir "$work/hydrated-admin-logs"
```

The browser delays the hydration bundle, inspects the actual response's
CSP nonce and server-rendered login input, and checks that the same DOM
element survives hydration. The owner-route scenario also retains the
actual server-rendered protected record node and compares its original
projection with the independently authorized native response. It refuses
replaced Auth, policy ABA before/during comparison, altered serialized
data, and a changed owner revision; discarded DOM is not hydrated.
Subsequent native reads and mutations use the real host without direct
owner GraphQL fallback.
The server must work from a cold start without a preliminary server-function
call. Add `--replica` to the same runner to start a second real server process
with the shared PostgreSQL database/keyring and a separate node/listener.
The independent test session deliberately discards the first SSR GET
cookie response and replays the original envelope on the other process,
then repeats a BFF refresh response in the opposite direction. It requires
the exact successor cookie, distinct private document markers and genuine
owner data, then runs the unchanged single-origin browser matrix. No
credentials are printed. Production deployment remains outside this debug fixture.

### Embedded hydrated FBA Admin acceptance (Linux)

For the retained FBA write journal use the **wired FBA admin-only**
generator arguments in standalone form acceptance, then construct the
Core + Content + generated-owner embedded Admin manifest from the hydration
procedure above. Resolve the generated lockfile and build/stage the same
actual hydrated WASM and selected `embed-admin-hydrate` server. Install the
lock-matched Tailwind dependencies in the disposable Leptos Admin app for
asset staging. Only the three lock-matched Playwright packages are required
from Next Admin; no Next process is started. PostgreSQL server tools and
`psql` are required for the private owner database and effect witness.

```bash
python3 "$root/scripts/verify/verify-scaffold-live-storefront.py" \
  --profile hydrated-fba-admin --workspace "$work/ws" \
  --server "$CARGO_TARGET_DIR/debug/rustok-server" \
  --manifest "$RUSTOK_MODULES_MANIFEST" --pg-bin "$PG_BIN" \
  --next-dependencies "$root/apps/next-admin/node_modules" \
  --chromium "$CHROMIUM" --log-dir "$work/hydrated-fba-admin-logs"
```

This distinct browser case requires actual SSR login and protected-record
DOM identity after hydration, independent Auth, Modules and owner-read
comparison. The test forwards each native generated FBA write to the real
host before dropping **both** committed replies (original and immediate
retry), then explicitly reopens its journal slot in the same browser tab
after a full document load and real same-actor login. Exact native payload
and UUID replay, current authority, historical publication receipt without
resurrection, and one record at revision 4 are checked independently.
The launcher additionally inspects four completed generated-owner receipts
and two durable localized refresh facts at revisions 3 and 4 in the
disposable database. A scriptless record-form or owner GraphQL browser
fallback is a failure. This is opt-in debug hydration acceptance, not
packaged release assets, replica, production HTTPS or deployed remote TLS.

### Packaged embedded hydration assets acceptance (Linux)

For the explicit release-assets gate (not a promotion of the default),
use the same digest-checked composition and the main target directory.
Native registration puts generated features under
`native-composition-opt-ins`; the shared planner rejects a reviewed
declared module missing from the effective feature set.

```bash
cd "$work/ws"
export RUSTOK_MODULES_MANIFEST_SHA256=$(sha256sum < "$RUSTOK_MODULES_MANIFEST" | cut -d' ' -f1)
bash scripts/build/build-embedded-admin.sh --hydrate --offline \
  --wasm-bindgen "$WASM_BINDGEN" --wasm-opt "$WASM_OPT" \
  --wasm-opt-sha256 "$WASM_OPT_SHA256" --target-dir "$CARGO_TARGET_DIR"
server_features=$(cargo run --offline --locked --quiet -p rustok-manifest \
  --bin rustok-release-composition -- server-hydrate \
  "$RUSTOK_MODULES_MANIFEST" apps/server/Cargo.toml)
env -u LEPTOS_OUTPUT_NAME cargo build --release --offline --locked -p rustok-server --bin rustok-server \
  --no-default-features --features "$server_features"
# Exercise the exact packaged client assets in the isolated browser fixture.
# Release binaries enforce production security even under browser-smoke.
env -u LEPTOS_OUTPUT_NAME cargo build --offline --locked -p rustok-server --bin rustok-server \
  --no-default-features --features "$server_features"
python3 "$root/scripts/verify/verify-scaffold-live-storefront.py" \
  --profile hydrated-admin --release-assets --replica --workspace "$work/ws" \
  --server "$CARGO_TARGET_DIR/debug/rustok-server" \
  --manifest "$RUSTOK_MODULES_MANIFEST" --pg-bin "$PG_BIN" \
  --next-dependencies "$root/apps/next-admin/node_modules" \
  --chromium "$CHROMIUM" --log-dir "$work/hydrated-admin-release-logs"
```

The packaged-client gate additionally requires matching fingerprinted JS and
WASM paths, immutable caching, ETag revalidation, and a 404 for an unknown
bundle. A native optimized build is a separate compilation gate; running it
against the loopback browser-smoke database is intentionally refused. A
production runtime rehearsal must provision a migration-prepared nonlocal
PostgreSQL endpoint, independent JWT authority and rollback witness, HTTPS
and enabled rate limits. Do not relax production security for this fixture.
Neither gate qualifies mixed-version traffic routing.


`cargo xtask module verify-scaffold --offline` builds from a disposable copy of
the current Git-tracked and non-ignored source. It exercises the four UI modes,
the localized record admin API, CLI attachment, and selected distribution registration.
The browser profile checks require the `wasm32-unknown-unknown` Rust target.
When the PostgreSQL test URL is set, it also exercises the generated Search lifecycle.

To add the authenticated admin GraphQL contribution, select the platform
permission resource that owns the records:

```powershell
cargo xtask scaffold knowledge_base --with-db --entity article --admin-resource Posts --no-ui
cargo test -p rustok-knowledge-base --features graphql --test record
```

The resource is an explicit example input. The server feature for the generated
module selects its GraphQL roots. This provides the namespaced list, detail,
draft creation, localized edit and publication operations. Request tenant,
principal and fallback locale come from the host. Revisions travel as decimal
strings so clients can echo them without precision loss.

Select `--ui admin` to register the Leptos and Next Admin record workspaces
with the same owner contract. The Leptos table uses `rustok-grid`, keeps pagination on the server
and uses the host's effective locale with English and Russian UI catalogs.
SSR and hydrate select authenticated native server functions. CSR selects
the generated GraphQL operations.

```powershell
cargo xtask scaffold knowledge_base --with-db --entity article --admin-resource Posts --ui admin
cargo test -p rustok-knowledge-base-admin --features ssr --lib
```

Select `--ui storefront` for public Leptos and Next.js pages, or `--ui dual`
with `--admin-resource` to register all four packages. Both storefront hosts
serve `/{locale}/modules/<route>` for an enabled tenant module. The same owner
operations serve the published Index feed, ranked Search and the record view
selected by `?id=<uuid>`. A GET search form stores `q` and `page` in the URL.
Ordinary browsing uses the opaque `after` cursor. The public Index and ranked
Search reference use PostgreSQL. Channel admission and the tenant discovery
setting apply to the feed, Search and record reads.

```powershell
cargo xtask scaffold knowledge_base --with-db --entity article --admin-resource Posts --ui dual
cargo test -p rustok-knowledge-base-storefront --features ssr --lib
```

The generated editor creates drafts, opens and saves a translation, and
publishes or withdraws a record. It shows read fallback separately and
requires a fresh record read after a revision conflict.

The persisted administration profile also writes the independent Next Admin
package in `apps/next-admin/packages/<module>` and appends its scoped English
and Russian messages to the host catalogs. The package exports a record
workspace, a settings index and a record settings form. The generator
registers the sidebar entries and both hosts use their existing enabled-module
gate. The settings form updates the default record page size and public
discovery flag using the platform's revision-checked settings operation.
The same generated page list supplies both sidebar registrations. The module
group appears when the current tenant enables the module. Settings reads and
writes are subject to the platform's `modules:manage` permission. The
manifest, route and navigation entrypoints, grid column definitions and
settings save commands contain commented examples for extending the workspace.
The owner requires an explicitly enabled tenant and a true discovery flag
before a public read, including a cache hit. Search installs a gated audience
from the same owner contribution and checks that policy and current publication
at query time. Both clients use the same
generated GraphQL documents. The server distribution must compile the module's
`mod-<slug>` feature and the tenant must enable the module.

The persisted profile also contributes a localized-record schema and replay
source to the relational Index. The owner supplies exact locale reads and
revisioned publication state. Distribution binds those reads to Index on
PostgreSQL. Index operators can replay the source. Publication changes also
refresh exact copies through Outbox. The persisted GraphQL profile registers
a public record query that checks the host-resolved Channel and reads the
current published revision in the request locale.

### Attach a module-local CLI

For a registered native module with an implemented operational command, supply
its Rust adapter and contract tests:

```powershell
cargo xtask module scaffold-cli <slug> --name <command> --summary "<summary>" --adapter <adapter.rs> --tests <contract.rs> --dependency serde_json --dry-run
```

The adapter exports `pub(crate) async fn execute(&RuntimeComposition, CommandRequest)
-> CliCoreResult<CommandOutcome>` and calls the module's owner API. The test file
becomes `cli/src/tests/contract.rs`. Repeat `--dependency` for adapter dependencies
and `--dev-dependency` for fixture dependencies. Both resolve keys in
`workspace.dependencies`. Use `--supports-dry-run` only when the adapter
implements that command behavior and the supplied tests cover it.

The preview includes the CLI package, workspace membership and dependencies, the
module's `[provides.cli]` declaration, and the generated registry. Apply by
omitting the scaffold's `--dry-run`. Live scaffold uses the same lock and
`scaffold --recover` path as native module generation. Existing CLI packages
remain under their owners' control.

Run `cargo test -p <owner-package>-cli --lib` to compile the adapter, resolve its
Cargo lock entries and exercise the supplied tests. Use
`cargo run -p rustok-cli --bin rustok-cli -- list --namespace <slug> --json`
to verify distribution discovery. See the
[CLI adapter contract](../docs/backend/module-backend-implementation.md#cli-adapters).

The scaffold matrix attaches `public-discovery --tenant-id <uuid>` to the
localized records module. The command reads current tenant settings through
the owner API and returns `public_discovery_allowed` in its structured output.

### Recovering an interrupted scaffold

The next live scaffold recovers first. To recover without generating a module,
run `cargo xtask scaffold --recover`. If Cargo cannot load the workspace, run the
retained CLI from the affected workspace:

- Windows: `./.rustok/scaffold/recover.exe scaffold --recover`
- Unix: `./.rustok/scaffold/recover scaffold --recover`

If recovery reports a conflict, preserve `.rustok/scaffold/active/plan.json`
and `active/backup/`. Review the reported path against the original and intended
contents before reconciling the conflict and retrying. Leave `.rustok/scaffold/lock`
in place. If a claimed directory is ambiguous, verify ownership before moving
or removing it. If recovery fails because the filesystem is full, free space on
that filesystem before retrying. Dry-run reports pending recovery and leaves it
untouched.
See the [recovery ADR](../DECISIONS/2026-11-03-native-scaffold-recovery.md)
for state transitions and filesystem requirements.

### Known Limitations / Pending Implementation

Recovery covers process termination by cooperating writers on supported local
filesystems. Power loss, network mounts and concurrent external edits fall
outside that contract. Run the Bash matrix in a disposable checkout.
Identity-only UI drafts exercise typed unavailability. Executable record
profiles have separate owner APIs and client tests. Check the [owner plan](./docs/implementation-plan.md)
for the exact profiles, mounted client evidence and outstanding cases.

Blog's physical layout has transferred further than its semantic reference
contract. The generated record tests cover selected examples. Each owner
still verifies its own tenant, revision, locale, event and port semantics. The
[reference transfer assessment](./docs/implementation-plan.md#blog-reference-transfer-assessment)
records the missing coverage and Blog's own remaining verification limitations.

Generated owner plans link to the canonical
[reference evidence matrix](../docs/backend/module-backend-verification.md#applicable-reference-evidence),
including supported database portability, FFA/FBA, UI/i18n, security, concurrency,
accessibility and risk-based performance/robustness checks. Persistence reference
evidence requires real PostgreSQL and SQLite migrations and owner behavior;
the current identity generator still creates no database schema. PostgreSQL is
the production profile and SQLite is local/demo/test.

### Examples

```powershell
# Create the minimal native runtime identity (no business CRUD or storage):
cargo xtask scaffold calls --title "WebRTC Calls & Conferencing" --category collaboration

# Create a headless/no-ui ERP module:
cargo xtask scaffold finance --title "Operational Finance & Banking" --category erp --no-ui

# Create unmounted admin/storefront Leptos FFA development crates:
cargo xtask scaffold party --ui dual

# Preview the same development files without writing:
cargo xtask scaffold party --ui dual --dry-run

# Preview the default headless module:
cargo xtask scaffold party --dry-run
```

## I18n Public API Inventory

`cargo xtask i18n-api-inventory` is the repository-owned evidence path for pre-1.0 `rustok-ui-i18n` API review. It does not mutate code and does not decide that an export is safe to remove.

The command:

- runs `cargo metadata --no-deps --format-version 1` to discover workspace packages that declare `rustok-ui-i18n`, including renamed dependencies;
- scans only those packages' Rust source trees;
- excludes symlinks and generated/build-heavy directories such as `target`, `node_modules`, `.next`, and `output`;
- reports compatibility-only dependency types, low-level helpers, concrete catalog representation, and public module-path candidates;
- distinguishes `direct-path` evidence from conservative `same-file-candidate` evidence caused by multiline use trees or other textual ambiguity;
- sorts packages and findings so repeated runs produce reviewable output;
- supports `--json` for retaining machine-readable migration evidence.

Use it before narrowing any compatibility-only export:

```powershell
cargo xtask i18n-api-inventory
cargo xtask i18n-api-inventory --json
```

A finding means “inspect and migrate before narrowing”, not “this symbol is definitely resolved through the i18n crate”. Conversely, zero findings are repository evidence only; generated or external consumers still require an explicit release decision.

## Local Non-Docker Install

`cargo xtask install-dev` is the canonical local bootstrap path when Docker Compose is not available. It prepares a reproducible development install instead of relying on manual SQL snippets or ad-hoc environment variables.

```powershell
cargo xtask install-dev --create-db --pg-admin-url postgres://postgres:postgres@localhost:5432/postgres
```

The command:

- checks local tools (`cargo`, `npm`, `trunk`) and PostgreSQL reachability;
- optionally creates the `rustok` PostgreSQL role and `rustok_dev` database;
- writes `.env.dev` and `apps/next-admin/.env.local` with local API/auth paths;
- creates `modules.local.toml` with standalone frontend surfaces so the server does not require embedded UI features;
- runs server migrations and the dev seed through the compiled `target/debug/rustok-cli` command runner.

Because `cargo xtask` itself is launched by Cargo, `install-dev` intentionally does not call nested `cargo run` during bootstrap. If `target/debug/rustok-cli` is missing, build it once:

```powershell
cargo build -p rustok-cli --bin rustok-cli
cargo xtask install-dev
```

Use `--no-bootstrap` to only prepare env files, or `--dry-run` to inspect the actions without writing files or running migrations.

## Review retired AI integration settings

`cargo xtask ai-cutover-preview <source.toml> <target.toml> <tenant-snapshot.json>`
reads three local files and prints a review-only JSON report. It does not
connect to a database, edit files, migrate tenant settings, or approve a
release. The source is the exact old composition; the target is the proposed
composition with the old pairs removed and the same AI defaults declared in
`settings.integration_defaults`. See the
[cutover checklist](../docs/modules/module-presets-plan.md#87-cutover-checklist-for-each-pair)
for the required review and recovery gates.

Supply a consistent, authorized read-only snapshot of the affected tenants.
Use the exact source file SHA-256 (including line endings), the Modules
lifecycle revisions and the raw stored enablement intent, not effective
availability. `ai_revision` is the AI settings/lifecycle revision (zero when
there is no revision). Use `ai_settings: null` if there is no AI settings
row. Include every retired row; do not omit its `enabled` field when it is
null. An omitted row carries no explicit tenant choice. Keep the export
private; the report does not echo unrelated settings.

```json
{
  "source_manifest_sha256": "sha256:<digest of source.toml>",
  "tenants": [
    {
      "tenant_id": "4ad22d55-6cbc-42e3-a6a7-a98ace83d61c",
      "ai_revision": 4,
      "ai_settings": {"media_images": "inherit"},
      "retired_rows": [
        {"slug": "ai_media_connector", "revision": 2, "enabled": null, "settings": {}}
      ]
    }
  ]
}
```

The preview distinguishes explicit on, explicit off, and inheritance. It
fails if a profile default changes, an ordinary module still depends on a
retired pair, or a row is stale relative to the supplied source, ambiguous,
or in conflict with existing AI settings. A successful report pins the
three input digests and captured revisions for review. It cannot prove the
export is complete or still current, and there is no apply command.

Before using the review, check it against fresh offline exports and the
candidate files under review:

```sh
cargo xtask ai-cutover-preview old.toml new.toml snapshot.json > reviewed.json
# Review the report. Export a fresh snapshot from the same installation.
cargo xtask ai-cutover-preview old.toml new.toml fresh-snapshot.json --verify reviewed.json
```

Use the same export format and ordering for the fresh snapshot. Verification
recomputes the complete report and requires a byte-for-byte match against
the saved review. A changed manifest, tenant revision, export, or edited
decision requires new review. Keep the original report unformatted. A match
only confirms the supplied files; it does not authenticate an approval or
lock a running installation. Both modes are read-only.

## Module Coverage

`xtask` does not auto-discover platform modules from `crates/`. The source of truth is the `[modules]` table in `modules.toml`.

- `cargo xtask validate-manifest` validates the central composition contract for every module declared in `modules.toml`.
  It expands local Cargo feature groups before checking the default server.
  Ordinary consumers require their dependency closure. Optional owner bindings
  do not create another module or Cargo feature.
  The host UI and central documentation checks use the union of the stock,
  browser smoke, Digital Case, runtime-local and example package declarations.
  Conflicting declarations fail validation. This inventory never changes
  stock membership or tenant defaults.
- `cargo xtask module validate` validates every local `source = "path"` module declared in `modules.toml`.
- `cargo xtask module validate <slug>` validates one declared module.
- `cargo xtask module lint <slug>` checks the native source tree, FFA packages, live Next.js package and route wiring, and any module-local CLI. Add `--cli` to require a CLI package. The scaffold command runs the same lint before publish-metadata validation unless `--skip-validate` is supplied.
- `cargo xtask module lint <slug> --fba` requires and checks the [owner ports package](../docs/backend/module-backend-implementation.md#remote-fba-module-layout), declared runtime dependencies, and any present gRPC and standalone source. New and converted modules share the same layout. The native generator records it in the owner plan.
- `cargo xtask module test <slug>` validates one declared module, checks its
  Rust package and any declared Leptos UI packages, then runs
  `cargo test -p <module-package> --lib`. `--dry-run` prints the plan as JSON.
  Add `--test <target>` to run a named integration fixture alongside the
  library tests. Set up any database or services required by that fixture.
- Central docs drift is part of the contract: `validate-manifest` checks `docs/modules/registry.md`, and `module validate <slug>` checks that the module's row and dependency bucket stay aligned with `modules.toml`.
- A crate under `crates/` is treated as a support/capability crate until it is added to `modules.toml`.

Unknown slugs fail fast with `Unknown module slug`. Local path modules fail validation if `rustok-module.toml` is missing.

## Adding A Platform Module

To make a new crate visible to `xtask` as a platform module:

1. Create the crate, normally under `crates/modules/rustok-<slug>/`, and ensure it is a Cargo workspace member.
2. Add the local module docs minimum: `README.md`, `docs/README.md`, and `docs/implementation-plan.md`.
3. Add `rustok-module.toml` with matching `module.slug`, `module.version`, `module.ui_classification`, dependency metadata, and `[crate].entry_type` when the crate implements `RusToKModule`.
4. Add the module to `[modules]` in `modules.toml`; use `required = true` only for core modules, otherwise keep it optional.
5. Keep dependencies synchronized across `modules.toml.depends_on`, `rustok-module.toml [dependencies]`, and `RusToKModule::dependencies()`.
6. For optional runtime modules, add the matching `mod-<slug>` feature and server wiring in `apps/server/Cargo.toml`.
   Regular optional modules wire `mod-<slug>` to `dep:<crate>`, while `capability_only` ghost modules may use an empty feature guard when the crate is already always linked as a shared server capability dependency.
7. For required runtime modules, register the module in `apps/server/src/modules/mod.rs`.
8. For module-owned UI, declare `[provides.admin_ui]` and/or `[provides.storefront_ui]` only when the corresponding UI sub-crate exists and is wired into the host.
9. Update central navigation docs: `docs/modules/_index.md`, `docs/modules/registry.md`, and UI package indexes when applicable.
10. Run the local preflight commands:

```powershell
cargo xtask validate-manifest
cargo xtask module validate <slug>
cargo xtask module test <slug>
```

## Interactions

- Reads `modules.toml` as the central composition source of truth.
- Reads Cargo metadata for the non-mutating i18n compatibility API inventory.
- Reads each path module's `Cargo.toml`, `rustok-module.toml`, `README.md`, `docs/README.md`, and `docs/implementation-plan.md`.
- Scans module source files for declared runtime entry types, permissions, transports, and event-listener registration paths.
- Checks server-side feature flags, generated module registry wiring, controller shims, and default-enabled module closure.
- Checks admin/storefront UI host wiring against module-owned `provides.admin_ui` and `provides.storefront_ui` metadata.
- Writes `apps/server/src/modules/generated.rs` only through `cargo xtask generate-registry`.
- Contacts registry HTTP endpoints only for live operator commands when `--dry-run` is not used.
- Live registry operator commands target the clean V2 contract only: bearer auth via `--auth-token` / `RUSTOK_MODULE_AUTH_TOKEN`, `new_owner_user_id` for owner transfer, owner-issued digest/crate identity for remote runner claims, and no legacy actor/publisher header path.

## Migration consolidation commands

The [migration consolidation decision](../DECISIONS/2026-11-03-migration-consolidation.md)
uses Rust with `cargo xtask migrations` as the repository workflow entrypoint.
Command parsing, source snapshots, candidate previews, orchestration and reports
belong to `xtask`. Database observation, canonical migration execution and
schema/data comparison belong to `rustok-migrations`. `xtask` invokes the scoped
owner tools as processes so ordinary tooling does not acquire all domain-module
dependencies.

Run the migration commands from the intended Git checkout or one of its
subdirectories. The commands resolve the active worktree from that location,
including when Cargo reuses an `xtask` executable compiled in another
checkout. Reference builds use disposable source snapshots.

```powershell
cargo build --locked -p rustok-migrations --no-default-features --bin verify-migrations
cargo xtask migrations plan --reference <original-commit> --output target/migrations/review
$env:RUSTOK_MIGRATION_VERIFY_ADMIN_URL = 'postgres://verifier@localhost:5432/postgres'
cargo xtask migrations verify-fresh --plan target/migrations/review/plan.json --verifier target/debug/verify-migrations.exe --pg-dump 'C:/Program Files/PostgreSQL/16/bin/pg_dump.exe' --admin-url-env RUSTOK_MIGRATION_VERIFY_ADMIN_URL
```

On Unix, omit the verifier's `.exe` suffix and provide the installed `pg_dump`
file path. The administrator must create/drop fixture roles and databases.
Use a dedicated disposable PostgreSQL 16 cluster. Source builds run reviewed
Rust code on the local machine; this command is not an untrusted-code sandbox.

`plan` copies the exact Git blobs of the original chain and all current tracked
and nonignored untracked candidate files, including nested helpers and SQL.
It binds paths, file modes, deletions and bytes. Checkout conversions such as
`eol=crlf` can produce byte differences between Git blobs and working files
even when Git reports a clean file. The snapshot retains the exact bytes that
each build will use. Symlinks, reparse points, submodules and unresolved index
conflicts fail. The original reference is a local comparison input, not a
trusted release boundary.

`plan.json` is published after both snapshots are written and the working
source, `main`, and `HEAD` are rechecked. If preparation fails, it removes its
incomplete output so the same path can be retried. A path that already exists
belongs to its original run and is rejected.

`source-inputs` fingerprints declared migration files from an exact Git
commit. Each entry reports a SHA-256 covering the paths, Git file modes and
raw blob hashes. Shared files are read once per commit and contribute to every
migration that declares them. Worktree bytes and Git replacement refs are
ignored. A missing path, symlink or submodule fails the check.

Use a reviewed input file with schema version 1.

```json
{
  "schema_version": 1,
  "entries": [
    {
      "migration": "m20261029_000001_create_blog_schema",
      "files": [
        "crates/modules/rustok-blog/src/migrations/m20261029_000001_create_blog_schema.rs",
        "crates/modules/rustok-blog/src/migrations/m20261029_000001_create_blog_schema/schema/postgres.rs"
      ]
    }
  ]
}
```

The example selects two files for a bounded check. Include every relevant
file when collecting broader evidence. Use `--compare` to fingerprint the
same paths in a second exact commit. The JSON report identifies changed files
by migration, and a difference gives the command a nonzero exit status.

```sh
cargo xtask migrations source-inputs --commit <reference-sha> --inputs source-inputs.json --compare <candidate-sha>
```

Add an `entrypoints` array to a migration declaration to check its local
Rust source links. List each conventionally mounted migration module file
in both `entrypoints` and `files`. The check reads the same Git blobs that
are fingerprinted and follows ordinary modules, literal `#[path]`, and
literal `include!`, `include_str!` and `include_bytes!` links. The result
lists reached files as `checked_local_sources`. The check runs on both
commits when comparing.

An undeclared linked file, ambiguous module path or computed include path
fails the check. This scan inspects visible syntax across `cfg` branches.
Conditional `#[path]`, includes inside macro definitions, and module
declarations inside `include!` fragments are unsupported. Imported Rust
helpers, macro expansion, and generated or
external inputs still require separate build evidence. Declarations without
entrypoints produce hashes without a local link report.

`bind-inventory` combines this source evidence with the executable inventory
from a completed `verify-fresh` run. Pass the original `plan.json` and the
reviewed source declarations. The command reads the selected inventory and
both reports from the sibling `fresh` directory and verifies their hashes.
The selected build snapshot must match the exact committed Git tree. The
reference is selected by default. `--side candidate` checks the candidate
export and rejects snapshots built with changes outside the specified commit.

```sh
cargo xtask migrations bind-inventory --plan target/migrations/review/plan.json --inputs source-inputs.json
```

The JSON report preserves the executable order, owner, dependency, safety
and transaction declarations. A step without declared files has `source: null`.
Unknown migration names fail the check. The report binds the source declaration
file and records declared and locally checked coverage separately. It reports
transitive build-input coverage as unverified and carries local evidence only.

`discover-source-inputs` prepares the declaration input from an executable
export and the saved `export-migration-plan.d` Cargo dep-info file. Give it
the full source commit and the original absolute build source root recorded
in the `.d` file, even if the root has been cleaned up. The tool matches
observed paths to regular Git blobs. It associates `DeriveMigrationName`
and literal `MigrationName` implementations with the exported steps, then
uses the local link check to collect nested files and literal assets.

```sh
cargo xtask migrations discover-source-inputs --commit SHA --inventory fresh/reference-plan.json --dep-info path/to/export-migration-plan.d --build-root path/to/original/source > source-inputs.json
```

Unknown or ambiguous names and unsupported links produce diagnostics and a
nonzero status. The output can contain partial declarations for review. A
file seen by Cargo contributes only to this build's observed paths. Package
imports, external and generated inputs, alternate build configurations and
exact attribution of shared dependency code still require separate evidence.
New `verify-fresh` reports also record the Cargo dep-info file digests for
the runner and exporter alongside their build artifacts.

To check that the declarations use paths from the verified exporter build,
pass the retained exporter `.d` file and its original build root to
`bind-inventory`.

```sh
cargo xtask migrations bind-inventory --plan target/migrations/review/plan.json --inputs source-inputs.json --dep-info path/to/export-migration-plan.d --build-root path/to/original/source
```

`verify-fresh` records the exporter `.d` digest and the normalized workspace
path-list digest in the selected build's identity. `bind-inventory` verifies
both and requires every declared file in that path list. The result includes
`compiler_sources` only when this comparison ran successfully. An older
report can still be used for inventory and Git source binding. Requesting
compiler-source comparison with an older report fails if its build identity
lacks the recorded observation.

### Bind one observed Standard backup composition

For backup recovery between different module selections, no consolidation
or fresh-install equivalence report is needed. Build each intended
`rustok-cli` selection with Cargo in a clean exact Git checkout, retaining
its adjacent Cargo binary `.d` file. Bind the actual linked Standard CLI
before changing the checkout or rebuilding that executable:

```sh
cargo build --locked -p rustok-cli --no-default-features --bin rustok-cli
cargo xtask migrations bind-observed-inventory --commit "$(git rev-parse HEAD)" \
  --cli target/debug/rustok-cli > target/core-source-report.json
```

Use a separate target directory for another selection (for example
`--no-default-features --features digital-case`) so it cannot overwrite
the first evidence. The command runs the explicit offline composition
observer with an isolated process environment, compares the inventory and
registry hashes, checks that the adjacent dep-info describes the selected
binary, discovers a unique local Rust source and checked links for every
migration, fingerprints exact Git blobs, compares compiler-observed tracked file bytes
and modes against the checkout, and rechecks clean Git status, selected
source bytes, executable and dep-info before publishing. Unrelated
checkout line-ending conversions are not compiled source evidence. The feature-derived
Standard marker is attributed only to the compiled platform
`standard_binding.rs` implementation; it is not inferred from a preset.
Unknown, ambiguous, malformed or unchecked declarations refuse the whole
report. The original `bind-inventory` consolidation gate is unchanged.

The output includes the same ordered local-source report consumed by the
[archive reader](../crates/utils/rustok-backup-archive/README.md), with
`evidence_kind: "observed-standard-cli"`, the executable/dep-info hashes,
and the exact inventory and registry strings under `observation`. Extract
the strings byte-for-byte into the archive evidence files. The recorded
checkout and compiler source list are local endpoint observations,
not authenticated historical compiler reads or transitive build-input
verification. The operator must build from the selected clean revision;
the report is not a signed release, fresh-install equivalence, actual
database capture or restore authorization. All authority flags are false.
Iggy and composition changes across event layouts remain outside this
command. Targeted stock-to-stock CI is pending.

`registry-inputs` reuses the selected build's recorded Cargo resolution and
verifies package bytes in a supplied Cargo registry cache. It checks the
committed `Cargo.lock` against the build identity and each selected crates.io
archive against its locked SHA-256. It also compares the regular files in the
archive with the paired `registry/src` directory and rejects changed, missing
or extra source files. Cargo's own `.cargo-ok` marker is outside the packaged
file set. Results carry an archive digest and a path-and-bytes digest per
package. External packages from other sources are reported as unverified.

```sh
cargo xtask migrations registry-inputs --plan target/migrations/review/plan.json --registry-cache path/to/cargo/registry/cache/INDEX
```

The command reads the current cache without building packages or starting
PostgreSQL. Its report is tied to the completed build's dependency selection.
A retrospective check establishes the bytes present in the supplied cache at
verification time. Historical compiler reads, generated outputs and native
or filesystem metadata require separate evidence.

For a new run, pass the same `--registry-cache` option to `verify-fresh`.
It checks the selected crates.io archives and extracted source trees before
and after each side's build. Each manifest path reported by Cargo must point
to the inspected extraction. The build identity records matching verification
results under `registry_sources`. This optional check measures both endpoints
and leaves transient changes, generated outputs and non-crates.io sources
outside its verified coverage.

`verify-fresh` validates the snapshots against Git and current files, builds
both canonical migration runners/exporters with `--locked --offline`, and runs
them on new fixture databases. Both runners must support stepwise confirmation.
The verifier checks each confirmation sequence and the final journals against
their respective plans. The database report records any accepted fresh bootstrap
clock differences under the [migration consolidation decision](../DECISIONS/2026-11-03-migration-consolidation.md#data-and-behavioral-comparison).
Each isolated build has a two-hour deadline to
allow for compiling the composed module graph with a cold build cache. Build
sources are copied outside the active Git and Cargo ancestor tree.
Global and ancestor Cargo configuration is rejected. Builds use a bounded
environment that includes `SystemDrive` on Windows for MSVC linker discovery.
The command records Cargo and Rust versions, executable artifact paths,
source/plan/tool/binary digests and the observed database result. Builds reuse
the local Cargo cache. Source inputs are verified again after execution, including the build
copies used as migration working directories. Failed runs retain a failure
record; temporary build sources, fixture databases and roles are cleaned up.

New `verify-fresh` reports also record `generated_build_outputs` in each
build identity. The verifier takes each `OUT_DIR` reported by Cargo, matches
its package to the resolved graph and hashes the regular files under it,
including their relative paths and modes. It checks the directory contents
again before publishing the report. Changes, added files and missing files
fail verification. The output observations apply to the reported directories
after compilation. `generated_dependencies` records, for each executable,
which of these files appear in Cargo's dep-info and which reported paths
inside the build target lack a corresponding `OUT_DIR` capture. The report
records dependency files listed by Cargo. Exact reads, proc-macro expansion
and writes outside the reported directories still require separate evidence.

Each side's build evidence binds the existing source snapshot, lockfile,
repository Cargo/toolchain configuration, normalized Cargo dependency resolution,
tool versions and build arguments to the actual runner, exporter and exported
inventory digests. Builds explicitly target the reported native Rust host;
Cargo metadata uses the same platform filter. Package IDs and target paths are
normalized independently of scratch and registry-cache locations. Local normal
and build dependencies and their selected source targets must be captured by
the snapshot. Unbuilt dependency examples, tests, benches and binaries are not
required. Resolution is checked before and after each build.

### Known Limitations / Pending Implementation

Build resolution evidence remains partial. Cargo workspace metadata can unify
features from unbuilt workspace and development consumers; this is not an exact
compilation-unit graph. External bytes outside the recorded registry checks,
generated inputs outside the recorded output directories, build-script
and proc-macro effects, ambient native/toolchain inputs and complete per-migration
source attribution are explicitly unverified. A module archive's `source_digest` is not
the composed migrator's workspace/build identity. Source/input declarations do
not grant release authority or replace the existing source-store/publication
owners. All 15 tests in the migration command group passed with
`--include-ignored`, including ten build-input regressions, real Cargo metadata
collection on an isolated fixture, and a read-only probe of the current RusToK
workspace (1084 resolved packages, 75 captured path packages). The isolated
MSVC linker probe passed on Windows. The Blog pilot ran the complete
`verify-fresh` workflow with two separately built migration plans on PostgreSQL
16.13. See the [consolidation guide](../docs/guides/safe-database-migrations-and-squashing.md#implementation-gates)
for the source boundary and remaining gates.

Scoped verification for this command group:

```powershell
cargo test --locked --offline -p xtask --bin xtask migrations
# Also read and resolve the current repository snapshot without compiling it:
cargo test --locked --offline -p xtask --bin xtask migrations -- --include-ignored
```

For the separate backup source-binding increment, run the following exact
regressions through the focused CI profile (not the full migration group):

```sh
cargo test --locked -p xtask --bin xtask migrations::source_inputs::discovery::tests::observes_only_selected_cli_dep_info -- --exact
cargo test --locked -p xtask --bin xtask migrations::source_inputs::discovery::tests::standard_binding_requires_real_compiled_owner_source -- --exact
cargo test --locked -p xtask --bin xtask migrations::source_inputs::observed::tests::rejects_mismatched_observation_and_authority -- --exact
cargo test --locked -p xtask --bin xtask migrations::source_inputs::observed::tests::refuses_changed_compiler_observed_source_bytes -- --exact
```

These are not the actual two-stock-executable acceptance case. Run the
binder on freshly built Core and Digital Case and compare their retained
migration owner/source fingerprints before physical recovery. This profile
has not yet run.

The consolidation scope is **fresh-install equivalence**. A matching result keeps
`replacement_admission` blocked. Release seals, supported-predecessor fixtures,
installer/activation and recovery checks are required before replacing history.
Existing CI append-only admission remains in force. These commands do not
automatically rewrite or remove migration files.

The [canonical guide](../docs/guides/safe-database-migrations-and-squashing.md)
owns the implementation sequence and acceptance gates.

## Verification

Use targeted checks when editing `xtask`:

```powershell
cargo check -p xtask
cargo test -p xtask
cargo xtask i18n-api-inventory
cargo xtask validate-manifest
cargo xtask module validate <slug>
```

For module work, run `cargo xtask module validate <slug>` before broader workspace checks. Run `cargo xtask module test <slug>` when the module's compile or targeted runtime smoke plan is part of the change.

## Related Documentation

- [Module manifest contract](../docs/modules/manifest.md)
- [Module authoring guide](../docs/modules/module-authoring.md)
- [Verification guide](../docs/verification/README.md)
