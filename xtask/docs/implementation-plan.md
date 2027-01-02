# Native module scaffolding implementation plan

Status: `in_progress`. Owner: platform tooling (`xtask`). Review date: 2026-11-03.
Base `main`: `0993260f923fbe63f829bdefdc377adcc1f7b1d2`.

## Scope and source of truth

The [native pair decision](../../DECISIONS/2026-12-08-module-presets.md#automatic-native-connectors)
retired `--connector`. Keep the [negative matrix case](../src/scaffold/matrix.rs).
Distribution binds optional owner pairs through published contracts. A module
with its own protocol and lifecycle follows the ordinary authoring process.

This is the single delivery plan for `cargo xtask scaffold` and
`cargo xtask module new`. The accepted generation contract remains in the
[backend implementation guide](../../docs/backend/module-backend-implementation.md#scaffold-profiles-and-generation-contract).
Native source layout follows the
[accepted ADR](../../DECISIONS/2026-09-18-canonical-native-module-source-layout.md).
The plan sequences that contract; it does not define a competing module model.

Generated native Admin handlers require the host-selected effective module
policy and matching authenticated scope. The fixture supplies a scoped policy.
A module generated from the template never needs to select a Root Tenant or
read a grant table to check its availability.

`xtask/src/scaffold` owns native generation and registration. `modules.toml`
owns platform composition, each module's `rustok-module.toml` owns its published
identity/surfaces, and local owner plans own readiness. Documentation indexes
are projections. Server/distribution files compose native runtime entrypoints.

Generated owner plans point to the [canonical FBA layout](../../docs/backend/module-backend-implementation.md#remote-fba-module-layout).
The same packaging lint runs for an existing owner. The native renderer creates
the owner and its plan. Published ports, wire adapters and standalone composition
are added when their real operations are implemented.

Alloy MCP drafts are a separate reviewed design-assistance flow owned by
[`rustok-mcp`](../../crates/modules/rustok-mcp/docs/implementation-plan.md).
Standalone Component Model guests remain owned by
[`rustok-module-template`](../../crates/utils/rustok-module-template/docs/implementation-plan.md).
Neither is a second implementation of native registration; this plan does not
silently change their apply, authorization or packaging contracts.

No repository-wide audit protocol or audit ledger is activated by this review.
No database, outbox, tenant policy, API or live client contract is added by the
current stateless identity generator.

## Isolated module checks

First tooling deliverable for the [platform roadmap](../../docs/roadmaps/platform-delivery.md).
Today `cargo xtask module test <slug> --dry-run` prints validation, package
checks including declared Rust UIs, and library tests. `--test <target>`
adds an integration target. Preserve this path and the registry review
stage that reuses [the planner](../src/validation_plans.rs).

### Restore the baseline

Local observations on 2026-12-23 using `target/debug/xtask` on the
`c6a85ef09b` checkout. The Blog dry run listed five commands. It did
not execute them. Resolve two failures before relying on these checks.

- [x] `module test accounting --dry-run` reported `Accounting` as the slug.
  The [owner](../../crates/modules/rustok-accounting/src/module.rs)
  returns [a constant](../../crates/modules/rustok-accounting/src/migrations/mod.rs)
  with value `accounting`. The [source reader](../src/runtime_parsing_helpers.rs)
  scans into the next method and picks up the display name. Verify constant
  and literal identities without reading outside the method. Reject real
  mismatches and report unresolved expressions explicitly.
  The reader now parses the actual trait method and resolves direct
  crate-root and child-module string constants; unresolved expressions
  cannot read another method. [Focused metadata CI](../../.github/workflows/xtask-runtime-metadata.yml)
  covers Accounting, literal escaping and mismatch/refusal controls, then
  exercises the Accounting and Blog dry runs. [Run 51821682845](https://github.com/RusTokRs/RusTok/actions/runs/51821682845)
  on `5c6566af52bad34e1df04baa82c369b7d34b9859` passed all five exact
  regressions, both dry runs and scoped xtask formatting.
- [x] `validate-manifest` rejected `rustok-marketplace-listing-admin`.
  The [UI declaration](../../crates/modules/rustok-marketplace-listing/rustok-module.toml)
  exists in a package selected by [Marketplace](../../modules.marketplace.toml).
  Reconcile the [package inventory](../src/root_commands.rs) with shipped
  profiles. Test conflicting declarations and genuinely undeclared UI.
  Inventory membership must never activate the package in Core or Digital Case.
  The inventory now includes Content and Marketplace alongside the other
  tracked profiles. The [focused CI](../../.github/workflows/xtask-inventory.yml)
  checks the shipped host UI and central registry, absence from stock and
  Digital Case, conflicts, and the existing undeclared-UI control.
  [Run 51820862626](https://github.com/RusTokRs/RusTok/actions/runs/51820862626)
  on `0b3305a571c090b761e1dc4a5b8756f847017248` passed all three exact
  regressions and scoped xtask formatting. The same metadata CI also passed
  `validate-manifest`. This does not establish build or runtime acceptance.
- [x] Exercise [module semantics](../src/module_semantics.rs) with each
  checked-in project manifest. [Manifest loading](../src/manifest_io.rs)
  defaults to stock. The inventory also reads browser-smoke, Digital Case,
  runtime-local and the example. Include Content and Marketplace. Check
  ignored local overrides only when supplied explicitly.
  Compare each project's required edges to its own packages before merging
  facts. Cover a missing DigiSeller prerequisite, a spurious dependency and
  a version mismatch. Each tracked profile now validates the selected local
  package identity, semantics, mandatory edges and declared provider versions
  before contributing to the package inventory. The new exact Digital Case
  regression covers missing providers, missing/spurious edges and version
  mismatch. [Run 51822094010](https://github.com/RusTokRs/RusTok/actions/runs/51822094010)
  on `26f32ce539e5c42282ad3d5b99b712c1df6195d2` passed four exact
  regressions, the stock CLI validation and scoped formatting.
  `cargo xtask validate-manifest --manifest modules.local.toml` now checks
  only the explicitly named project's graph, local package semantics and
  provider versions; the default inventory still ignores local overrides.
  [Run 51822828333](https://github.com/RusTokRs/RusTok/actions/runs/51822828333)
  on `06a3b0dcf6c80fd50dad4723e3d673e4d4a0f063` passed all four exact
  tests, explicit valid/invalid local override controls, the default stock
  validation with an invalid ignored override, and scoped xtask formatting.
  All-local inputs now share the release deployment validator, including
  selected co-requisites independent of tenant defaults. Mixed-source inputs
  retain declared version checks but cannot establish native package evidence
  without materialization. The focused Product and mixed-source controls are
  CI [run 51826227187](https://github.com/RusTokRs/RusTok/actions/runs/51826227187)
  passed all six exact regressions and explicit/stock CLI checks; the
  formatting correction subsequently passed via the scoped planner CI
  [run 51827846120](https://github.com/RusTokRs/RusTok/actions/runs/51827846120). See the [profile results](../../docs/modules/module-presets-plan.md#module-interaction-review).

### Extend the planner

- [ ] Baseline headless Accounting and dual-surface Blog. Extend the same dry run to report
  selected owners, required dependencies, actual package/features, services,
  migrations, UI host, WASM and commands. Report unresolved requirements.
  Compare preview with execution. Reject incompatible or unknown selections
  before writes, builds or service startup.
  The dry-run scope now follows the selected root's declared owner edges
  and deployment co-requisites using the shared package gate, reports
  the actual command target crates with declared Cargo default feature
  roots, and lists observed migration source files. It explicitly reports
  that host/service startup and WASM are not requested by these commands;
  the resolved Cargo graph, test-specific services, migration execution
  and mounted UI/WASM are still unresolved. The execution path derives
  the same scope before starting commands. The Accounting/Blog focused
  CLI evidence passed in [run 51826930769](https://github.com/RusTokRs/RusTok/actions/runs/51826930769), both exact tests and both dry runs. The formatting-only correction is in `405521f136ff14cd577ece5973b5c400b2b818ce`; [rerun 51827846120](https://github.com/RusTokRs/RusTok/actions/runs/51827846120) passed both exact tests, the Accounting/Blog previews and scoped formatting.
- [ ] Extend [the existing profiles](../README.md) beyond their first
  registered cases. The table gives target coverage. Browser selection
  currently covers two Core Auth cases. Platform is a preview and CI handoff.

| Profile | Acceptance |
| --- | --- |
| Unit | Select owner-only cases with no host, database or external services. Library tests can include SQLite, so prove isolation case by case. |
| Integration | Exercise a named transport or port through its required providers. Show prerequisites and refuse an unavailable target. |
| Database | Create a disposable PostgreSQL database, run the selected migrations and exercise commit, rollback and replay. Verify cleanup on failure. |
| Browser | Start a selected host with real login and one requested client, Leptos or Next.js. Exercise an allowed and denied action. |
| Platform | Require explicit full composition and separate CI or maintainer execution. No implicit escalation from a narrower profile. |

The first explicit unit profile uses `--profile unit --case <exact>` and the
owner's Cargo metadata reviewed-case list. Accounting's in-memory balanced
and unbalanced postings call the portable checked validator without storage
or services. The unit plan targets only the selected owner, not the deployable
owner closure; no UI checks, migration execution or host startup. Default
Cargo features are still compiled and their resolved graph remains open.
Unknown, partial, combined integration and stale zero-test selections fail.
[Run 51828269259](https://github.com/RusTokRs/RusTok/actions/runs/51828269259)
passed four exact xtask tests, the original Accounting/Blog previews,
unknown/mixed/implicit rejection controls, and both named Accounting unit
cases through the actual CLI (one passed each, 39 filtered out). Only
scoped formatting failed; the [format-only rerun 51829310998](https://github.com/RusTokRs/RusTok/actions/runs/51829310998)
passed all exact tests, previews, CLI cases and scoped formatting.

The first explicit Integration profile accepts a separate reviewed owner
case with a named transport, fixture database, migration owner, provider
declarations and external services. Accounting's mounted Axum controller
case uses in-memory SQLite, owner migrations, one tenant and injected
principal/policy fixtures. The profile refuses unsupported databases,
external services and migration owners before execution, and refuses
a transport case in the Unit profile. It does not mount a platform host
or prove production authentication. [Run 51829632445](https://github.com/RusTokRs/RusTok/actions/runs/51829632445)
passed all five exact xtask regressions, both original previews, both Unit
cases, the mounted Integration case (one passed, 39 filtered out), and the
explicit profile/fixture refusal controls. Only scoped formatting failed.
After the format-only correction `6e8d73afc31b74c15e27c5e431d8546bf0edf9b3`,
[rerun 51830679253](https://github.com/RusTokRs/RusTok/actions/runs/51830679253)
passed all exact cases, previews and scoped formatting.

The first explicit Database profile selects one reviewed, ignored owner Cargo
integration case. Blog's existing PostgreSQL Outbox rollback/replay test
applies the fixture's real identity, Outbox, selected Auth OAuth prerequisites,
Content, Taxonomy, Channel and Blog migrations in an exclusive database using
the existing shared supervisor; there is no new fixture lifecycle implementation.
Dry-run reports the exact target, migration owners and foundation prerequisites.
Execution requires an explicitly supplied disposable loopback control URL
(`RUSTOK_XTASK_DISPOSABLE_POSTGRES_URL`), forwards it only to the selected
owner fixture variable and never substitutes runtime `DATABASE_URL`.
The CLI refuses unsupported targets and missing migration owners before
running Cargo. The dedicated CI covers successful cleanup and an intentionally
failing assertion on the disposable checkout, not production schema or
deployment evidence. [Database run 51831401315](https://github.com/RusTokRs/RusTok/actions/runs/51831401315)
on `0e874a6f79ebd0e77ddeb641d727cc82760176e4` passed the explicit
preview/refusal controls, the one exact Blog PostgreSQL rollback/commit/replay
case, and the intentional assertion failure control. The disposable server's
exact database catalog was restored after both successful execution and failed
assertion; no full owner or workspace suite ran.
The first Database-profile planner CI [run 51831401345](https://github.com/RusTokRs/RusTok/actions/runs/51831401345)
passed seven exact xtask cases plus the existing dry-runs and Unit/Integration
CLI controls; only scoped formatting failed. The dedicated PostgreSQL runtime
run remains separate.

An explicit `--dry-run --resolve-cargo-graph` now derives a locked Cargo tree
for each actual owner-target check/test command, with normal/build vs dev
edges, package identities and feature variants. It explicitly excludes the
xtask validation command, reports other selected-project owners resolved
outside the declared fixture and refuses platform composition packages.
This is resolution evidence, not compiled units, peak build memory, mounted
UI/WASM, or measured clean/incremental build time.
[Graph CI run 51832359080](https://github.com/RusTokRs/RusTok/actions/runs/51832359080)
on `f74059882bdca76ad5240eda25332912cdd0975f` passed two exact parser/command
cases, the explicit flag refusal and the live locked tree observations:

| Command target | Edges | Package instances | Feature variants | Additional selected-project owners |
| --- | --- | ---: | ---: | --- |
| Accounting unit | normal/build/dev | 404 | 412 | Flex |
| Blog check | normal/build | 416 | 424 | None |
| Blog Admin check | normal/build | 353 | 364 | None |
| Blog Storefront check | normal/build | 275 | 280 | None |
| Blog test | normal/build/dev | 511 | 523 | Auth, Comments, Flex, Modules, Outbox |
| Blog database test | normal/build/dev | 511 | 523 | Comments, Flex, Modules, Outbox (Auth explicitly selected as migration prerequisite) |

The three host packages and Distribution were absent from every tree; the
Blog test tree contained test-utils while the Blog check did not. The two
Blog test profiles resolved the same package/feature variants. The named
scenarios are isolated execution cases, not proof that their compiled graphs
contain only their owner. [Module plan run 51832359175](https://github.com/RusTokRs/RusTok/actions/runs/51832359175)
and [inventory run 51832359100](https://github.com/RusTokRs/RusTok/actions/runs/51832359100)
passed their exact cases and CLI checks too. All three runs only failed scoped
formatting in the new graph source; fix `a347355f07c8bc64980ac47dacd4cf67ebc74abe`
addresses the reported hunks. [Graph rerun 51832973547](https://github.com/RusTokRs/RusTok/actions/runs/51832973547)
passed both exact cases, all live owner-tree controls and scoped xtask formatting.
The exact graph source also passed local Rust 1.100.1 `rustfmt --check --edition 2024`.
The separate workspace-wide formatting run still reports pre-existing Search,
server metrics and Distribution test formatting; those concurrent owner paths
are not changed by this increment.

The first Browser profile explicitly selects `auth --profile browser --client
leptos-admin --case core_admin_login`. It derives one Core embedded Admin
fixture from the existing required-owner browser manifest, disables embedded
Storefront and declares the exact Linux server/Admin feature roots. It accepts
only the reviewed client and case. The [scoped browser workflow](../../.github/workflows/xtask-browser-profile.yml)
uses the existing Rust-host fixture lifecycle to apply the exact compiled
migration selection, build the selected Admin and Core host, provision a
disposable fixture credential and run one Chromium test through the CLI.
The case denies an invalid credential and protected document, signs in the
real fixture operator, and rechecks the mounted Profile after reload. No
other client or browser matrix is selected. The CLI requires an explicitly
prepared loopback host and fixture credentials; dry-run does not start or
contact a host. Planner and browser runtime evidence are tracked separately. [Browser plan run 51834828121](https://github.com/RusTokRs/RusTok/actions/runs/51834828121)
on `34b9dc721dbe7557881b9a6461aea13645a681f6` passed two exact xtask
regressions, plan/refusal CLI controls and scoped formatting. Its live job
also passed selection parity for server and Leptos Admin feature roots,
applied the exact PostgreSQL migrations, built embedded Admin assets and the
monolith, started the host, and completed the exact Chromium case: 1 passed,
0 failed, 0 skipped. Disposable credentials, database and role were cleaned
up. This is a mounted Leptos Admin authentication result for that isolated
Core fixture, not evidence for Next.js, Storefront or installed-release
lifecycle acceptance.

The second reviewed Browser profile selects
`auth --profile browser --client next-admin --case core_admin_session_recovery`.
It derives the same exact Core required owners and a separate external Next
Admin topology, with both embedded surfaces disabled and no Leptos Admin
feature roots. The workflow proves the Rust server and selected migration
roots, starts the disposable backend on port 5150, and invokes the existing
Next auth runner on port 3517 (with its loopback proxy on 3516). The single
reviewed case removes the access cookie, drops a successful owner refresh
response, checks both real authenticated reads and the unchanged lineage,
then confirms logout. Its test worker receives disposable credentials; the
Next child is not given the password aliases. It uploads bounded pass counts
rather than raw auth reports. Plan/refusal and actual Chromium verification
are separate. [Run 51843452665](https://github.com/RusTokRs/RusTok/actions/runs/51843452665)
passed all three planner tests and CLI refusals on
`77ac965fbf536cf285c274aa5ae4dc6e58fadf0d`; the real Next case reached
logout after both recovered reads but did not confirm the exit. The
[Next Admin owner notes](../../apps/next-admin/docs/README.md#two-tab-session-regression)
and [focused logout workflow](../../.github/workflows/next-admin-logout-cookie.yml)
track the raw cookie staging correction and exact rerun. [Run 51847889524](https://github.com/RusTokRs/RusTok/actions/runs/51847889524)
passed two targeted cookie staging cases against locked Next classes and
scoped lint on `720cc903f4584cc383515c38ded80a48f8b9bf3c`; the actual
Next rerun reached HTTP 200 on logout, then failed the receipt JSON
read/assertion. The existing browser fixture now observes the exact real
fetch response before UI navigation can release the Playwright response
body and preserves the same status, receipt, expiration and both-tab
sign-out assertions. [Run 51851591118](https://github.com/RusTokRs/RusTok/actions/runs/51851591118)
on `16cb7af0a81117c7cce99169553d3c0d9b49d9eb` passed the three
exact planner/refusal tests and scoped formatting. The separate external
Next job (160306643522) applied the exact Core migrations, built and
started the selected monolith, and completed the reviewed Chromium case:
1 passed, 0 failed, 0 skipped. The job uploaded bounded outcome evidence
and cleaned up the disposable credentials, database and role. This closes
the selected mounted two-tab recovery case, not the broader Auth suite.
The independent Leptos job in
[run 51843452665](https://github.com/RusTokRs/RusTok/actions/runs/51843452665)
completed one passing Chromium case with zero failures/skips on
`77ac965fbf536cf285c274aa5ae4dc6e58fadf0d`. The repeat embedded Leptos job
(160306643477) in [run 51851591118](https://github.com/RusTokRs/RusTok/actions/runs/51851591118)
also completed one passing Chromium case with zero failures/skips on
`16cb7af0a81117c7cce99169553d3c0d9b49d9eb`; both reviewed clients passed
independently at that revision. [Run 51857757101](https://github.com/RusTokRs/RusTok/actions/runs/51857757101)
on `e4b60fcca2fde763fd20ba3f20f1ccb2592edbd1` passed the planner and
both independent browser jobs again (one passing case, zero failures/skips
per client) after the Platform command handoff change. The external Next
case is one live development-server fixture, not a release-built Next artifact, generalized
browser matrix, cross-replica Auth, or proof of omitted frontend packages.
[Module Plan 51834828152](https://github.com/RusTokRs/RusTok/actions/runs/51834828152),
[Inventory 51834828097](https://github.com/RusTokRs/RusTok/actions/runs/51834828097),
[Cargo Graph 51834828069](https://github.com/RusTokRs/RusTok/actions/runs/51834828069)
and [Database 51834828096](https://github.com/RusTokRs/RusTok/actions/runs/51834828096)
passed their complete scoped checks on the same revision.

- [ ] Compare clean and incremental elapsed time, peak memory and package
  counts on the same machine and revision. Inspect [server features](../../apps/server/Cargo.toml),
  [Leptos dependencies](../../apps/admin/Cargo.toml) and Next.js route imports
  together. Prove actual omissions in built packages, mounted surfaces and
  migrations. Explain migration-only edges separately. Fail a narrow run
  that silently selects the default platform.

  First measured baseline: [Xtask Isolated Build Cost](../../.github/workflows/xtask-isolated-build-cost.yml)
  derives the reviewed Accounting balanced-posting unit command and observed
  graph from the live planner. It executes that one exact service-free case
  on the same Linux CI runner with two Cargo jobs and incremental enabled:
  a fresh Cargo target, an unchanged repeat, and a disposable comment-only
  owner edit that must invalidate the test artifact. The source is restored
  in the runner even on failure. Registry/source caches may be warm, but the
  measurement target is separate from the planner and compiler wrappers
  are disabled. The [measurement script](../../scripts/ci/measure-isolated-cargo.py)
  collects elapsed and CPU time, GNU time maximum RSS (KiB; not simultaneous
  aggregate process-tree memory), and actual Cargo compiler-artifact
  records with package IDs, feature sets and freshness. It rejects forbidden
  platform packages, wrong command/owner scope, missing build/test evidence
  or an unexpected owner cache hit after the edit. It does not treat fresh
  records as recompiled artifacts, graph variants as compiled units,
  incremental-enabled rebuilding as proof of rustc CGU reuse, or one owner
  sample as a platform-wide speedup. Its independent parser/refusal tests
  and actual measurement run through the focused workflow. The numeric
  baseline, actual linked artifacts and wider comparative profiles remain
  separate evidence.

  [Run 51846012318](https://github.com/RusTokRs/RusTok/actions/runs/51846012318)
  on `0f2924d5e44464b27c2e2c1d41402f324a0fb8b5` passed all three parser
  controls and all three exact owner executions (one passed, zero failed,
  39 filtered out each). The normalized archive records 4 logical CPUs,
  two Cargo jobs, Rust 1.100.1, one fresh target and the restored source.
  The planner graph resolved 404 package instances and 412 feature variants;
  actual compiler-artifact observations covered 402 package IDs and 411
  package/feature variants on each phase.

  | Phase | Elapsed seconds | GNU time max RSS KiB | Artifact records | Nonfresh records / packages |
  | --- | ---: | ---: | ---: | ---: |
  | Cold target | 381.110 | 3,311,736 | 477 | 477 / 402 |
  | Unchanged repeat | 0.624 | 218,336 | 477 | 0 / 0 |
  | Incremental-enabled owner comment edit | 1.597 | 678,380 | 477 | 1 / 1 |

  The owner test artifact was fresh on the unchanged repeat and nonfresh
  after the edit; the exact test still ran and passed each time. No host or
  Distribution artifact was observed. These are measured scoped values,
  not full-platform performance ratios, linked-artifact proof or aggregate
  process-tree peak memory.

  [Xtask Blog Check Evidence](../../.github/workflows/xtask-blog-check-evidence.yml)
  extends the same normalized Cargo artifact observation to the three
  existing plan-only Blog check commands. Each isolated Linux job uses
  the live owner's exact required scope, the existing resolved graph and
  an independent fresh Cargo target. The current static plan declares
  `cargo check -p <package>`; execution adds only `--locked` (matching
  the graph) and `--message-format=json` instrumentation. It never executes
  the plan's broad library test or other commands. Backend, Leptos Admin
  and Leptos Storefront checks must observe their own nonfresh package,
  reject the platform hosts/Distribution and exclude the other UI
  package(s) as applicable. The shared artifact reader keeps build records,
  cache freshness and declared graph separate. The two UI checks use the
  existing declared default feature sets on the host target; this is not
  CSR/SSR/hydrate or WASM acceptance, a linked release artifact, mounted
  client evidence, or a comparison of timings across identical machines.
  [Run 51849644793](https://github.com/RusTokRs/RusTok/actions/runs/51849644793)
  on `967a875e6f8a32bdd05bc70fcfa3881b302035f5` passed the backend and
  Admin checks and all independent parser/refusal cases, without tests or
  forbidden host/sibling UI packages. Their observed compiler-artifact
  records were all nonfresh: backend 509 records, 414 package IDs and 423
  feature variants (graph 416/424; root `default,migrations,server`);
  Admin 465 records, 353 IDs and 364 variants (graph 353/364; root
  `default`). The separate Storefront check failed with E0433 because its
  normal selected-post card called an SSR-gated editorial archive link.
  The pure archive/category/tag link builders and their tests now live in the
  feature-neutral storefront routing core; owner feed and editorial
  presentation remain SSR-only.
  [Run 51851355908](https://github.com/RusTokRs/RusTok/actions/runs/51851355908)
  on `06e2535b933a16489686ec20a8250036f2d02d42` passed all three
  independent package checks and parser/refusal controls. Observed
  compiler-artifact records were all nonfresh: backend 509 records
  (414 package IDs/423 feature variants, 280.572 s), Admin 465
  (353/364, 247.540 s), and Storefront 355 (275/283, root `default`,
  179.953 s). Each of the three exact localized routing cases passed
  with no default features (one passed, zero failed per invocation).
  [Run 51851355758](https://github.com/RusTokRs/RusTok/actions/runs/51851355758)
  passed the separate mounted native Content storefront SQLite fixture
  with demo off/on at the same revision. This is scoped observed evidence,
  not a full suite, linked release, WASM or broader client acceptance.

### Explicit Platform handoff

The Platform profile accepts only
`cargo xtask module test <slug> --profile platform --composition <core|content|digital-case> --dry-run`.
It selects exactly one existing reviewed manifest (not a closure inferred
from the owner), checks the canonical package deployment requirements and
refuses an absent owner. The preview carries the manifest-byte SHA-256,
complete selected owners and declared target/profile. It releases no local
commands, does not resolve or compile Cargo roots, and never dispatches CI.
All narrower profile options and non-dry-run execution are refused before
planning. A separate maintainer or CI invocation of
[Selected Composition CI](../../.github/workflows/selected-composition-ci.yml)
at the reviewed revision must use the same named input and manifest digest.
Its existing canonical installer planner derives the selected server and CLI
features. The Core manifest describes a Windows dev build; the CI check
remains Linux feedback, not a Windows release. The module-plan workflow
compares the three real CLI previews with the existing installer
`--plan-only` output and checks explicit refusal controls; no full tests,
host lifecycle or release admission are run by this step.
[Run 51857757028](https://github.com/RusTokRs/RusTok/actions/runs/51857757028)
on `e4b60fcca2fde763fd20ba3f20f1ccb2592edbd1` passed the eight exact
planner/runner regressions (including required-owner drift), the three real
Platform previews and canonical installer plan comparisons (Core 13,
Content 30, Digital Case 18 owners), all Platform refusal controls,
the existing exact Accounting cases and scoped formatting. The preview
workflow executed no platform suite or selected release build. Installed
Platform acceptance remains open.

### Generated API tests

#### Operation parity in generated modules

This work follows the [Blog pilot](../../crates/modules/rustok-blog/docs/implementation-plan.md#rest-and-graphql-pilot)
and [reuse checks](../../docs/roadmaps/platform-delivery.md#api-delivery-sequence).
The module owns each comparison. The generator owns emitted test structure
and the runner owns selection and result reporting. The
[operation rules](../../docs/backend/module-backend-verification.md#api-parity-and-cross-transport-tests)
define the expected evidence.

Use the [three tested owner examples](../../crates/utils/rustok-test-utils/docs/README.md#mounted-consumer-recipe)
to select the smallest applicable case. Navigation covers public reads,
Commerce adds read-back after each write, and Blog adds durable replay.
Reuse the public response helpers through dev dependencies. Keep the
expected business data and effects in the generated owner tests.

The [operation runner](../README.md#exact-rest-and-graphql-checks) selects
owner integration tests by operation and fixture. The embedded
[REST adapter](../src/scaffold/persistence/controllers.rs.in) is opt-in.
It shares the draft and detail service with the [GraphQL contract](../src/scaffold/persistence/tests/graphql.rs.in).
The [remote Admin fixture](../src/scaffold/matrix/selected_fba_admin_fixture.rs.in)
compares GraphQL with mounted native JSON separately. Its server functions
do not count as REST.

| Generated surface | Required output |
| --- | --- |
| Identity only | Keep registration and absence checks. Emit no storage or API placeholders. |
| Single published interface | Generate its consumer contract cases and the applicable denial paths. No invented peer, endpoint or unused adapter dependency. |
| Comparable reads | Generate separate wire checks and a common expected projection with deterministic ordering, scope and missing-resource behavior. |
| Comparable writes | Also generate isolated effects checks, shared-store read-back in each supported direction and owner-authorized replay cases. |
| Native, remote or client adapter | Name the actual binding and provider. Retain separate evidence per protocol and process placement. |

Implementation order for the scaffold maintainer:

1. [x] Identify a real emitted operation with two comparable surfaces.
   Derive the selection from the existing generation plan, owner fixtures
   and published contracts. If a template has no REST operation, retain
   the supported pair and report REST as inapplicable. Keep required
   but unwired adapters visible as missing. Preserve owner edits on reruns.
2. [x] Emit the corresponding cases beside the existing consumer tests.
   Reuse public test utilities through dev dependencies only. Keep
   domain-specific DTOs, expected outcomes, ports and migrations in the
   generated package. Compare preview, emitted files and deterministic
   golden trees. Run a consumer outside the generator's own crate.
3. [x] Exercise positive and negative controls in disposable output.
   Change a response field, admission decision or effect count in one
   adapter and require the named assertion to fail. A compilation error,
   empty selection or unrelated failure cannot satisfy this control.
   Prove a headless and single-interface profile still omit the other
   transport, unrelated services and UI hosts.
4. [x] Extend the existing planner for exact owner integration targets
   when required. Keep the existing library-case interface available.
   Blog uses Cargo integration targets. Keep execution profile (fixtures
   and resources) separate from comparison kind (contract, parity or
   shared-state direction). Select by owner, operation and applicable
   pair. Accept PostgreSQL only via the reviewed disposable path.
5. [x] Make preview and execution use the same resolved selection.
   Show target, exact cases, features, migration owners, provider choices,
   services, client/host requirements and reasons for omissions before
   running. Reject unknown, conflicting or unsupported choices before
   starting a process. Never silently widen to a module suite or platform.
6. [x] Emit a readable summary and JSON from the same case results.
   Include [revision and scope](../../docs/backend/module-backend-verification.md#evidence-and-scope),
   per-operation results for each direction, expected and observed safe
   values, exclusions and totals. Keep a failed comparison distinct from
   two passing wire contracts. Fail a required selection on missing,
   unverified or failed cases, including stale names and duplicate matches.
7. [x] After local acceptance, specify the affected-case CI selection for
   owner contract, adapter, test utility and template changes. Run the
   emitted cases and their controls, retain redacted results and verify
   omissions. Any CI workflow edits require a separate request.

**Exit condition.** A maintainer can preview one generated comparison,
execute exactly that case and identify a deliberate disagreement from its
report without building the platform. Record the generated fixture revision,
test name and command, actual graph, result and omitted profiles here.

**Executed generated draft parity and omission controls, 2027-01-02.**
PR [#4981](https://github.com/RusTokRs/RusTok/pull/4981) tested code head
`59a1b53149b51bd8033289951d9ecf878ec19137` (tree
`e46bac23ff1de4c9411b94f5ce00c8717def1b17`) with Rust 1.100.1.
Four exact xtask cases passed: reviewed result/duplicate controls, ambiguous
result classification, command preview, and deterministic emitted API
profiles. The initial build identified an existing invalid JSON macro
expression in the draft preview; it was corrected before the successful
execution.

`cargo xtask module verify-scaffold --generated-api-tests-only --dry-run`
and the same selected profile without `--dry-run` exited successfully.
Disposable source snapshot SHA-256
`bedb0955c52e117aadb6a789ffafd64cec1ab5554f34659cbe00c1ac5999a4f3`
generated the headless persisted owner `scaffold_matrix_localized`
with `--with-rest` and owner revision
`62e3326d9aec86c9fc212e682f2f7c7f17d1f933dc6c52caf002c155b2692f20`.
The selected `module test scaffold_matrix_localized --operation draft --json`
preview and execution selected the same five exact cases, commands, and
revision; report totals 5 selected, 5 passed, zero failed/missing/unverified:

- GraphQL wire: `graphql::admin_graphql_uses_the_tenant_settings_and_owner_commands`
- REST wire: `graphql::rest::rest_contract`
- Independent comparison: `graphql::rest::draft_parity`
- Shared-state directions: `graphql::rest::rest_to_graphql` and
  `graphql::rest::graphql_to_rest`

The selected Cargo graph (`normal,build,dev`, features `graphql,rest`)
omitted the default server, Distribution, UI hosts and unrelated owners.
Owner rows/translations and zero draft-event effects matched their explicit
expected counts; the fixture documents the absence of a replay key and
HTTP list operation. The disposable GraphQL title mutation selected only
`draft_parity` and returned exactly one failed comparison with
`response field mismatch`, not a build failure or zero tests. Restoration
returned 1/1 on the original owner revision. The generated public GraphQL
contract passed 1/1 and the independent title-response control failed at
its intended assertion.

The emitted identity-only owner carried no API recipe or REST/GraphQL
record adapter. The generated headless GraphQL-only owner (revision
`d7b92eaf83728529a14cb2d6f25980fcf1d0f1ae5ebc7e3bcde8baeb3c2f4c7d`)
omitted REST source, registration, Cargo feature and direct Axum dependency;
its selected GraphQL graph omitted platform/UI hosts, and draft GraphQL
passed 1/1. Explicit REST, parity and both cross-transport selections were
refused without changing the disposable source. Thus the positive/negative
and omission gate (step 3) is executed, and this is concrete local evidence
for steps 1, 2, 4–6 without closing their remaining requirements. No
PostgreSQL, remote or UI host, full workspace/matrix, or new CI workflow
was selected. Affected-case CI wiring remains separately authorized work.

**Executed generated API golden plan and edited-owner rerun, 2027-01-02.**
PR [#4982](https://github.com/RusTokRs/RusTok/pull/4982), tested code head
`86b206d7abae34d0c8957a534ee0072466d6334b` (tree
`1b8223dd49d164db6e2da325b328589fb695bbb7`), passed two exact xtask
cases on Rust 1.100.1:
`scaffold::tests::generated_draft_api_preview_and_apply_match_reviewed_golden_tree`
and
`scaffold::matrix::generated_api_tests::generated_api_preview_selects_only_named_target_and_same_negative_command`.
The reviewed headless persisted REST/GraphQL golden has 75 generated and
registration paths with a fixed migration-name anchor. Two dry-run previews
match the complete planned bytes without writing; transactional application
matches every planned file byte-for-byte. Actual owner validation and
execution are separate from this renderer test.

The exact `cargo xtask module verify-scaffold --generated-api-tests-only`
SQLite profile and its dry-run passed from disposable snapshot SHA-256
`f971b4eb75804adc8e82ea6e5d9774dbc5cc1eaa1d93340bde91c935efecb102`.
The generated comparable draft operation again passed all five reviewed
REST, GraphQL, parity and bidirectional cases; the response-field mutation
failed exactly as intended and restored parity passed 1/1. An appended
handwritten test deliberately panics if an unreviewed case runs; a
maintainer's Cargo.toml note is also retained. This changed owner revision
`62e3326d9aec86c9fc212e682f2f7c7f17d1f933dc6c52caf002c155b2692f20`
to `412e5179a35838199428862f008a65920b745a5d986d2b8430b70a9734ac925f`.
Both scaffold aliases refused dry-run and actual application over the
edited owner (4/4 unchanged workspace controls). Direct selection of the
handwritten case refused preview and execution (2/2 unchanged controls).
The edited owner's reviewed parity still passed exactly 1/1, proving the
runner did not widen to a suite; restoring fixture bytes reproduced the
original revision and selection. The identity and GraphQL-only omissions,
GraphQL-only 1/1 and four unsupported choices, public GraphQL 1/1 and
independent title negative all remained green. The selected graph again
omitted the server, Distribution, UI hosts and unrelated owners. Steps
1–2 are closed from this and the preceding generated consumer evidence;
steps 4–7 were open at that checkpoint. No PostgreSQL, general matrix,
or CI workflow changes were selected.

##### Exact operation runner acceptance

On 2027-01-02, the working tree on `95309a2ebb` passed 53 scoped
xtask tests. These covered operation selection, existing library cases,
fixture planning, graph resolution, redacted reporting, generated files
and refusal paths. The FBA GraphQL preview selects only `graphql` for both
the dependency graph and test command. A binary from a different checkout
was refused before test execution.

The disposable consumer was generated with
`cargo xtask scaffold scaffold_checks --with-db --entity article --admin-resource Posts --no-ui --with-rest`.
Owner SHA-256 was
`08d3ea71a343259dd5fcd3285abe2719ae0336c2bea47329c1064aa8ab20b293`.
The locked `normal,build,dev` graph for
`cargo xtask module test scaffold_checks --operation draft --parity --dry-run --resolve-cargo-graph`
contained 479 package instances, including Cache and Search dependencies.
The fixture selected the generated owner and Modules migrations, plus
identity and outbox foundation migrations. No server, Distribution,
admin or storefront host appeared in the graph.

`cargo xtask module test scaffold_checks --operation draft --json`
matched the dry-run selection and passed the five SQLite cases listed
above, including revoked read access and REST error envelopes. Changing
only the GraphQL title failed `graphql::rest::draft_parity` with
`response field mismatch`. Restoring the source restored the digest and
passed 1/1. The runner did not forward the changed title in JSON.

Selecting a stale case name in the disposable recipe returned one
`missing` result and a nonzero exit. For `public_record`, the GraphQL
contract passed 1/1 using only `graphql`. REST, parity and both directions
were refused before execution.

On Blog owner SHA-256
`9b8fdfcb63dd9ff50098a216233e85d6da4fb479223f42b58589df5a1ab7eba8`,
`cargo xtask module test blog --operation create_post --json` and the
equivalent `edit_post` command matched their previews and passed 5/5
each. The creation parity graph contained 517 package instances without
a platform or UI host. Both operations link to the same reviewed
PostgreSQL case. The database preview selected that case alone. With
no disposable URL the runner exited unsuccessfully with one `unverified`
result. No live PostgreSQL, remote provider, login, UI or CI run was
performed for this acceptance.

##### Affected-case CI selection

Use the checked-out revision and the reviewed owner recipes. Do not
infer operations from similar route or field names.

| Changed input | Required selection |
| --- | --- |
| Owner contract, migration, admission, command or shared service | Select each affected operation with no check filter. Run its linked disposable database case once if storage, replay or contention semantics changed. |
| REST router, GraphQL resolver, serializer or consumer document | Run the affected operation including its independent contracts, parity and both supported directions. For single-interface operations run the declared contract and verify the unsupported pair is refused. |
| Public test response utility or fixture | Run its scoped utility tests, affected mounted consumers and the generated API profile. Include Blog creation and editing if response parsing or effect checks changed. |
| Template, command selection, Cargo graph or report parser | Run scoped xtask tests including the golden tree and runner rejection cases. Execute `cargo xtask module verify-scaffold --generated-api-tests-only` and its dry-run. Add the selected FBA profile when that binding changes. |

Archive the checkout revision, locked graph preview and redacted execution
JSON per selection. Compare operation, owner digest, selected names, command
vectors and fixture before accepting results. Require exactly one passing
test per command. Missing, skipped, duplicate, stale and unexpected cases
fail the job. The disposable response mutation must fail only at the named
assertion and the restored case must pass on the original digest. Verify
identity and GraphQL-only omissions and preservation of owner edits.
Retain only the redacted reports. The policy does not authorize a workflow
change, a platform build or automatic fallback to a broader suite.

##### Executable affected-case selector and retained evidence

The reviewed policy above is executable through
[`scripts/ci/generated-api-selection.py`](../../scripts/ci/generated-api-selection.py).
From the exact, clean checked-out head, preview the changed-path selection:

```bash
python3 -B scripts/ci/generated-api-selection.py --base "$BASE_SHA" --head "$HEAD_SHA"
```

For each returned job ID, execute only that selected job and retain a new
redacted packet outside the source checkout, for example:

```bash
python3 -B scripts/ci/generated-api-selection.py --base "$BASE_SHA" --head "$HEAD_SHA" \
  --run-job generated-sqlite --output "$RUNNER_TEMP/generated-api-sqlite.json"
```

Owner contracts/adapters and shared owner files select the reviewed Blog
create/edit cases and shared PostgreSQL aggregate as applicable; native
templates select the isolated generated SQLite and PostgreSQL parity profiles.
A changed FBA binding selects its existing embedded admin API profile;
shared response/fixture utilities select known exact utility cases and
reviewed affected consumer jobs. Shared selection/graph changes select
reviewed operations, never a general suite. Navigation/Commerce examples
without reviewed operation recipes and unrelated UI changes are recorded
as omissions, not silently broadened. PostgreSQL jobs require the already
reviewed disposable fixture URL. The original selector change did not
modify workflows. With explicit maintainer authorization, the separate
[Generated API affected cases workflow](../../.github/workflows/generated-api-affected.yml)
now previews every PR to main on the exact event head against its merge
base, without a second path-filter table or a broad fallback. The preview
exports only reviewed job IDs and fixture requirements as a dynamic
matrix. Unrelated PRs retain the omission report and skip the runtime jobs;
a change to the wiring itself selects the SQLite, PostgreSQL and embedded
FBA smoke profiles. Only disposable database jobs provision a pinned
loopback PostgreSQL container; both successful and failed execution
check the catalog and remove the container. Each job reselects from the
same base/head and uploads only its redacted result packet, and the
selection report records the exact base/head, reasons and omissions.
The separately scheduled full scaffold matrix is unchanged.

**Executed selector acceptance, 2027-01-02.** PR
[#4989](https://github.com/RusTokRs/RusTok/pull/4989), refreshed against
`47977e3f499ec410d8b914b9d557e11c1a02e60b`, tested remote code head
`5e4949a87df665f76cb704efc3d14d1251764726` with identical local checkout
tree `c9b8c7ac4ee6018f6f74add09b0fd600fdccb221` (local revision
`418517a836981d57b625cdba4fafd17b96bbf125`). Seven exact Python selector
tests passed, along with three exact xtask preview tests. Refresh exposed
two obsolete references to a removed graph-argument constant in the
PostgreSQL profile; both use the current reviewed graph helper now.

The selector diff chose exactly three jobs: generated SQLite, generated
PostgreSQL parity and generated embedded FBA. Blog creation, editing and
aggregate PostgreSQL, response utility and supervisor utility jobs were
omitted for this diff; their routing and exact-result acceptance were
checked by selector tests. No owner module suite or platform/UI host was
selected. All three emitted job commands executed successfully from
snapshot SHA-256
`a3eb1a44f2e8b5e4fa7d7ff6d15b921a30e3f3d9c24c7fb30995923afbd2cf65`.
SQLite retained nine redacted operation reports (5/5 draft cases, fresh
negative and restored selection, failed comparison despite passing wires,
missing/duplicate unverified, restored direction and edited/GraphQL-only
profiles). PostgreSQL 17.12 retained three redacted reports (1/1 positive,
one intentional mismatch, 1/1 restored), with the 46 directional facts
and clean catalog after all temporary databases were reaped. The selected
FBA exact admin receipt case passed with the deliberate title mismatch
and independent Channel-authoring-coupling controls rejected.

The [retained redacted selection and execution packet](evidence/generated-api-affected-selection-2027-01-02.json)
contains the actual selection, omitted jobs, checkout revision and tree,
operation revisions, per-direction expected/observed safe values, case
statuses and counts, selection hashes, graph instance counts and database
cleanup evidence, without raw test logs or fixture URLs. Packet SHA-256
`d87453d4db30e0062015d820cae29d3cd4994a885e6ab88660ea1f09d6e3c828`.
The Generated API operation-parity checklist is 7/7 complete for the
reviewed local acceptance scope and executable affected-case selection.
Automatic CI workflow wiring was authorized separately and is described above.

**Executed exact generated PostgreSQL draft parity, 2027-01-02.**
PR [#4984](https://github.com/RusTokRs/RusTok/pull/4984) tested code head
`751fbbf91e66195a1ebe72425ad25bdecf7afbab` (tree
`8c59e2cd0e9c0f8bd8cf1819d5dc97ae466c167b`), Rust 1.100.1.
Six exact xtask unit cases passed: PostgreSQL preview, emitted API profile
metadata, existing Blog database fixture selection, invalid option refusal,
loopback disposable URL restriction and the golden preview/application
contract. The generated comparable draft recipe binds database execution
to the independent comparison kind `parity`, with qualified case
`graphql::rest::postgres_draft_parity` in directory integration target
`record`, explicit features `graphql,rest`, owner-specific fixture URL,
canonical supervisor and migration selections. The prior Blog aggregate
database selection remains available; no new independent PostgreSQL Blog
operation coverage is claimed.

`cargo xtask module verify-scaffold --generated-api-postgres-parity-only`
with `--dry-run` succeeded without a fixture after the server stopped;
execution without the dedicated URL was refused before generation. Actual execution with
`--postgres` selected only that one reviewed operation through
`module test scaffold_matrix_localized --operation draft --profile database --parity --json`.
The equivalent exact command on the disposable owner is
`cargo test --locked -p rustok-scaffold-matrix-localized --no-default-features --features graphql,rest --test record graphql::rest::postgres_draft_parity -- --ignored --exact --show-output`.
Source snapshot SHA-256
`c1d142d84aaa8f417fb5c89dc96d7422067f101f826b11a9f0abcda579b9aaf2`;
owner revision
`88b5189a64cbfa32bf7161fb04061907c56a9c74a5b3e3805f77ffdfb5da67a5`.
Private PostgreSQL 17.12 used four independent, exclusively created
databases with identity, Outbox, generated owner and the three reviewed
Modules migrations. Both wire contracts and both cross-transport read-back
directions run inside the one named parity case, with exact projection,
denials, tenant isolation and row/translation/event counts checked by the
owner. The report selected parity 1/1, with equal preview and execution
plan/revision. Unsupported separate REST, GraphQL, REST-to-GraphQL and
SQLite case selections refused without source mutation (4/4). They are
not separate reviewed PostgreSQL cases. The disposable GraphQL title
regression returned one failed comparison of category
`response field mismatch`, not an unavailable fixture or empty match;
the restored identical case passed 1/1 at the original revision. The
canonical supervisor cleaned all test databases; final catalog contained
only postgres, template0 and template1, then the private server stopped.

The shared fixture change was also exercised by the selected
`--generated-api-tests-only` SQLite regression: five draft cases 5/5,
negative/restored parity, edited-owner controls, identity/GraphQL-only
omissions, GraphQL-only 1/1, public GraphQL 1/1, and independent title
negative passed. Both selected graphs omitted default server, Distribution,
UI hosts and unrelated owners. Step 4 is closed; remaining preview/report
requirements and separately authorized affected-case CI (steps 5–7)
remain open. No overall scaffold matrix, full workspace tests, or CI
workflow edits were performed.

**Executed resolved operation preview and execution, 2027-01-02.**
PR [#4986](https://github.com/RusTokRs/RusTok/pull/4986) tested code head
`fb6758145ba12f95d4fc5579fb23fa6af0b676ef` (tree
`fb271a22be71d2284208f787ae6d961bf53ce4b0`), Rust 1.100.1. Six exact
xtask tests passed, covering selection digest and invalid choices,
reviewed case/result drift, preview commands, emitted profiles and the
Cargo graph command feature boundary.

Operation preview and execution now both resolve the locked narrow
Cargo graph only after validating the reviewed operation/target/filter.
The stable `selection_sha256` binds exact cases and commands, selected
migration owners/foundations, fixture/providers, features, external
services, host/client requirements, omitted checks and reasons, owner
revision, project manifest and lock SHA-256, and observed package/feature
graph (excluding transient resolution timing). The graph is an observation,
not a claim of linked package units. Use
`module test <slug> --operation <name> --parity --dry-run --json` to review
a comparison and the same selection without `--dry-run`, with
`--expect-selection <selection_sha256>`, to reject stale selection before
the test child is launched. With `--json` the initial selection is emitted
on stderr before execution; stdout retains the final result JSON. The
matrix verifies that the initial selection is identical to the final
report without result/totals fields.

Both `--generated-api-tests-only` and the isolated
`--generated-api-postgres-parity-only --postgres` executed successfully
from disposable source snapshot SHA-256
`2d0fb9404a233117da551887c98574cb82c56ad6688cf2ab541642b2c6ab88db`.
The generated draft owner revision was
`1b5357c21553ad631616708d65306c48b4441b38085b9f2ab0eb9b2a7536afd0`.
The SQLite all-five comparison preview and final execution shared selection
`d1fbefe3966a84c2df353582d7d7bbf1eb6f706f758b4ff5ccd2c9ddc80f5fb9`
and 479 unique package instances per exact command: 5 selected, 5 passed,
zero failed/missing/unverified. The source mutation refused the old
selection without changing the workspace; a fresh preview selected the
negative case and reported the intended response-field mismatch, and
restored parity passed 1/1. The edited-owner and GraphQL-only cases also
passed 1/1 with pinned selections; the latter observed 478 package
instances and the four unselected choices were refused. Identity omission,
public GraphQL and independent title assertion controls remained green.

On private PostgreSQL 17.12, the database/parity profile had an identical
preview and execution selection
`a27add23c1d230448e3694033b0ca5c102a279ee969a9efd38439dd5cb56d4e0`
and 479 package instances. All four fixture databases and the two
cross-transport directions ran inside the exact selected case, 1/1.
Four incompatible selections refused. The same selection digest was
rejected on edited owner source; fresh negative selection
`1f619fa236aae9ab77a71d85c6497cce93220aab8f17bd2d076c65afe7c5a336`
reported exactly one response-field mismatch. Restoration passed and
recovered the original selection digest; final catalog contained only
postgres, template0 and template1 and the server stopped. Both graphs
omitted the default server, Distribution, UI hosts and unrelated owners;
fixture report distinguished SQLite with no external service from the
disposable loopback PostgreSQL dependency. Step 5 is closed. Step 6
(report completeness and per-direction evidence) and separately authorized
affected-case CI (step 7) remain open. No general workspace/matrix or new
CI workflow was run.

**Executed per-direction API evidence and incomplete-report controls,
2027-01-02.** PR [#4988](https://github.com/RusTokRs/RusTok/pull/4988)
tested code head `2de7722fa22f4729c549f5f8c96135b3971cbeec` (tree
`962657d701ececea6791f97e5996491ed6d437f8`) with Rust 1.100.1.
Seven exact xtask unit cases passed, covering directional result validation,
zero/duplicate exact case results, existing Blog recipe validation,
reviewed case/report completeness, preview, emitted profiles and golden
preview/application. The generated draft metadata declares each required
direction, phase, safe measure and expected value per exact case. The
owner assertions emit only fixed labels and integer counts or projection
match (0/1), never response values, IDs or fixture URLs. The readable
summary and JSON use the same direction/check results. Missing, duplicate,
malformed and unreviewed directional observations cannot satisfy a nominal
libtest pass; the required selection exits incomplete. Existing handwritten
unscoped counts are identified as such, not claimed as directional results.

Both selected profiles
`cargo xtask module verify-scaffold --generated-api-tests-only` and
`cargo xtask module verify-scaffold --generated-api-postgres-parity-only --postgres`
passed from snapshot SHA-256
`c1c126409521443b0e6c3453a4d08cf5ebc0f6e1dd2813a972c88ccd194052b0`,
owner revision
`d5403195d2a43fedd438eb3274b41ed6ffb4c4365f7de886da361f7ec6737e44`.
SQLite selected five exact cases (5/5): standalone REST and GraphQL
11 observations each; parity 23 (two 11-observation directions and a
separate comparison); shared-state REST-to-GraphQL and GraphQL-to-REST
11 each. All observations matched their reviewed expected values: initial
rows/translations/events 0/0/0; after creation and read-back 1/1/0;
creation/read-back projection match 1/1. Selection SHA-256
`8e6290b64c3650c971a4f82954ed7164045d95410a2e3cf252bee9c3bdf9506a`.
The independent response mutation reported GraphQL failed, REST passed and
comparison unverified; restored parity passed. A second mutation changed
only the comparison's expected normalized projection: both REST and
GraphQL directions passed their 11 checks, while `wire-comparison` was
failed with expected 1, observed 0 (selection
`ffc49d3a8a56adfc3ce8d072ab24f470a7f8c5090f69d49a57275005242f7f49`).
Removing or duplicating exactly one read-back observation left the
selected REST-to-GraphQL owner test passing but the required result
unverified, with zero passed and one unverified; restoring the observation
yielded 1/1 and all 11 checks. Stale digest, owner edit/refusal,
identity/GraphQL-only and public contract controls remained green.

Private PostgreSQL 17.12 parity passed 1/1 with 46 reviewed observations:
four separate 11-observation directions and distinct wire and cross
comparisons. All six direction/comparison results passed, selection
`565a43a666cb9383610821f9780a96d24da244457080a0ecc72111e96e19424d`.
The disposable title mutation reported the observed directional mismatch
and did not mark unexecuted directions as passing; the restored exact
case returned 1/1 and all 46 observations at the original selection.
All four test databases were removed (catalog postgres/template0/template1)
and the private server stopped. No general workspace, platform matrix
or new CI workflow was run. Step 6 is closed for the generated operation
contract; step 7's affected-case CI selection and any separately
authorized workflow wiring remain.

#### Existing generated API evidence


Shared fixture handoff: [rustok-test-utils recipe](../../crates/utils/rustok-test-utils/docs/README.md#mounted-consumer-recipe)
and [exact-head test evidence](../../crates/utils/rustok-test-utils/docs/implementation-plan.md#third-scoped-ci-run-the-shared-and-mounted-recipes-passed)
are available. On `b2bda88`, Blog and Digital Keys post-migration mounted
consumers passed the scoped suite. Generate from the actual public helpers
with explicit owner-supplied fixtures and declared status/media/body
contracts; do not generate the earlier illustrative fluent wrapper.
The scaffold owner records the generator implementation and acceptance
runs below.

Native admin GraphQL increment: the generated migrated record test adopts
`GraphqlCheck` with independent, typed response shapes and verifies denied and
foreign writes, stale-revision replay rejection, unchanged record/outbox
effects and publication. The dedicated `--generated-api-tests-only` matrix
runs the named admin and public SQLite cases unchanged, excludes the platform host graph and
requires a deliberate disposable response regression to fail at its title
assertion. Its non-mutating `--dry-run` previews the same named commands,
explicit fixtures, providers and lack of external services before execution.
The first generated-owner build exposed the retired Channel module-admission
port in the native public reader and fixtures. Follow the current Channel
active identity selection contract plus the host's effective module policy
and owner discovery settings; do not recreate the retired Channel module
binding. The fixture-local policy is explicit and is not host policy evidence.
This is not mounted HTTP, FBA receipt replay or PostgreSQL evidence; those
gates remain open. Record execution results separately.

**Native generated GraphQL evidence, 2026-12-25.** On implementation
head `f8129d0c1dfef226c45dde13b71ea3b826a2cfe5`, the dedicated
`cargo xtask module verify-scaffold --generated-api-tests-only` exited
successfully from disposable source snapshot
`9be05caef06cd5a71e848538bd5d8b1eee91af306b41c7cfff179f6c2183bc36`.
Both scaffold aliases agreed; generated native lint and publish metadata
passed. The dependency graph excluded the default server, Distribution,
UI hosts and the named unrelated owner controls. Both named native SQLite
GraphQL integration tests passed unchanged (2/2). Changing only the
disposable generated response title made the admin case fail at the
specified assertion (1/1 expected failure). Two narrowly filtered xtask
renderer/preview unit tests passed separately. No mounted HTTP, FBA
receipt replay, PostgreSQL, full scaffold matrix or workspace result is
claimed.

**Native GraphQL database profile.** The dedicated generated API matrix
accepts explicit `--postgres` with `RUSTOK_SCAFFOLD_TEST_POSTGRES_URL`.
The two independent ignored cases execute the same generated admin and
public schema contract functions as SQLite, each against an exclusively
created, supervised disposable database. Dry-run describes both commands,
the required service and the fixture-local Channel selection and module
policy providers without reading the actual connection URL. This profile is
native schema evidence only, not mounted HTTP, external provider or FBA
receipt replay evidence. Record execution results separately.

**Native GraphQL PostgreSQL evidence, 2026-12-25.** On PR
[#4946](https://github.com/RusTokRs/RusTok/pull/4946) code head
`174e5362335b10d4a4ab001f03128152039d7d91`, the targeted
`cargo xtask module verify-scaffold --generated-api-tests-only --postgres`
exited 0 (snapshot
`026a88bd60479a2ffead321898def6aa57066c076084039818095575f32e70c1`).
All four unchanged SQLite/PostgreSQL 18.7 cases and the intentional
response-title failure passed; three filtered xtask unit tests and dry-run
passed. The PR integrated as `fcd3a82173ae1da72ad72dd3c90cebe6baa08ae6`.

**Generated FBA admin GraphQL increment.** Generate an integration test
only for the wired FBA admin profile. It uses actual module registration,
the embedded owner port, explicit fixture-local host delegation and static
settings, independent typed response shapes from generated documents, and
the owner receipt observation API to check create/edit/publication replay,
revocation, foreign tenant denial and exact Outbox effects. A dedicated
`--generated-fba-api-tests-only` profile previews and runs the named SQLite
case and, only with explicit `--postgres`, the same case against a supervised
PostgreSQL fixture. Its negative control changes a disposable response title
mapping; the graph excludes host, UI and unrelated owners. This does not
claim mounted HTTP, real host RBAC/middleware, remote gRPC or public Index
read evidence. The embedded graph also checks the generated owner and ports
feature selection: Tonic is legitimately linked by the platform telemetry
stack, so a package-name ban would reject the embedded profile even without
the generated gRPC client/server. Record executable acceptance separately.

**Generated FBA admin GraphQL evidence, 2026-12-25.** On PR
[#4947](https://github.com/RusTokRs/RusTok/pull/4947) head
`4676f40781c1be4875a4d147600d2c1826dba669`,
`cargo xtask module verify-scaffold --generated-fba-api-tests-only --postgres`
exited 0: two SQLite/PostgreSQL 18.7 cases passed and the disposable title
regression failed at the intended assertion. The prior native GraphQL
SQLite profile also passed both unchanged cases and its negative control.
Both used source snapshot
`84fee72f26269e8f27884497759ba89f005d1c33401d240c3fdb164d57d64651`.
Five focused renderer/preview unit tests passed. The PR merged as
`f2d9be9d5caa5f1cbb727471d41d203793d4cfa1`.

**Generated independent owner authoring increment.** Under the accepted
Channel-owned language decision, the generated baseline record owner stores
tenant-wide translations and publication state, not per-Channel grants.
Use neutral `RuntimeLocale` syntax for its explicit operation locale and
do not couple the owner to a Tenant language whitelist or unrelated
Channel display policy. The named native and FBA admin GraphQL fixtures
attach a valid exact Channel projection excluding the explicitly written
translation. Verify independent write/read, exact locale and revision,
invalid locale refusal without a business effect, native stale CAS, and
FBA exact UUID receipt replay after a Channel policy revision/default
change (including a durable failed invalid-locale receipt). Preserve
tenant/actor reauthorization and Outbox evidence. A disposable mistaken
FBA gateway coupling of owner write and display locale must fail at the
independent authoring assertion. This does not create a new Channel-scoped
write API or certify a borrowed Channel transaction participant; genuine
Channel-scoped authoring belongs to its selected owner operation. Record
execution evidence separately.

**Generated independent owner authoring evidence, 2027-01-02.** PR
[#4973](https://github.com/RusTokRs/RusTok/pull/4973), base `1619bcdd`,
code head `bb2a4b5e8b9bf08e857502ac4bea2a8f8341773d`, source snapshot
`1715a8753a6dd9e7b7af0639904ad8f7817feefc9334ac4e71378fc23c6ac88f`.
Both `--generated-fba-api-tests-only --postgres` and
`--generated-api-tests-only --postgres` exited 0 on the same source snapshot
and private PostgreSQL 17.12: embedded FBA receipts (SQLite/PostgreSQL 2/2),
native admin/public GraphQL (SQLite/PostgreSQL 4/4), and three expected
negative controls (two title mutations and deliberate FBA coupling of
independent write locale to Channel display locale). Native exact edit and
CAS, FBA explicit script/region locale, exact completed receipt replay after
policy changes, malformed locale refusal and stable failed receipt, unchanged
owner effects, and existing public Channel admission controls passed.
Three exact xtask preview tests, both CLI dry-runs and selected dependency/
feature guards, architecture and publish metadata passed. Database catalog
contained only `postgres`, `template0`, `template1`; server stopped. Latest
main remained `1619bcdd`. No general suite or production Channel-scoped
write/borrowed transaction participant acceptance is claimed. This evidence
record is documentation only.

**Actual Channel-scoped authoring boundary.** Unlike the generated
independent record API, a fresh Channel-scoped Order uses its selected
transaction-aware Channel policy. The
[Order PostgreSQL live authoring transaction case](../../crates/modules/rustok-order/docs/implementation-plan.md#postgresql-live-authoring-transaction-acceptance)
verifies real concurrent policy CAS ordering and rollback with actual
Order and Outbox effects, separate from the generic scaffold's independent
translation/replay proofs. This is a selected owner-contract follow-up, not
a new generated Channel write surface or production host middleware claim.

**Executed selected Channel-scoped authoring evidence, 2027-01-02.** PR
[#4974](https://github.com/RusTokRs/RusTok/pull/4974) passed the exact live
PostgreSQL Order case (1/1), the disposable wrong-lock mutation and restored
positive, and two existing targeted SQLite authoring/replay cases. The
[owner evidence](../../crates/modules/rustok-order/docs/implementation-plan.md#postgresql-live-authoring-transaction-acceptance)
records the actual same-Channel CAS blocking, independent Channel, rollback
and historical copy results. Production host admission remains separate.

**Executed selected host Channel locale and cache evidence, 2027-01-02.** PR
[#4975](https://github.com/RusTokRs/RusTok/pull/4975), code head
`36d07ac8105a9ebc030d7f0c2bddb33f931184a5` (tree
`66efec910e2b8eb03e313ddc4d940c39ca77ac4d`), passed the
[exact host evidence CI](https://github.com/RusTokRs/RusTok/actions/runs/53276674333)
on SQLite and Rust 1.100.1. Two exact `rustok-server --no-default-features --lib`
cases passed independently (1/1 each):
`controllers::channel::tests::channel_locale_rest_update_reopens_warm_host_admission_and_fences_ws`
and `middleware::locale::tests::selected_channel_locale_runtime_avoids_tenant_language_reads_and_binds_ws_lease`.
The real Channel and locale HTTP middleware resolves two native web-domain
targets in one tenant without an injected admission, warms their resolution
keys, and then uses the actual REST locale-policy handler with an already
admitted test operator. Successful CAS advances the durable generation and
publishes invalidation; an unchanged French request now delivers exact
Japanese admission for the changed host, while the Serbian-Latin neighbor
retains its own projection. Old WS policy leases are locally fenced; fresh
authoritative re-admission and stale CAS rejection preserve the respective
scopes. Tenant language reads remain zero. The disposable negative control
removed only the local fence, retaining publication, and failed at
`HTTP Content-Language must use the current selected policy` (actual
`fr-FR`, expected `ja`); restoring the original source yielded 1/1 again.
No general test suite, credential extraction, actual WebSocket socket,
remote replica, or PostgreSQL deployment acceptance is claimed.

**Executed real GraphQL WebSocket Channel locale evidence, 2027-01-02.**
PR [#4976](https://github.com/RusTokRs/RusTok/pull/4976), tested code head
`e83bee1aa946cf034eaaba2446a53a2862d85a7e` (tree
`d624b6ff014b60dea8db6061ff5139325f124594`), passed the
[exact transport CI](https://github.com/RusTokRs/RusTok/actions/runs/53284569274)
on SQLite and Rust 1.100.1. The exact
`controllers::graphql::ws_channel_locale_tests::real_graphql_ws_channel_policy_change_closes_and_readmits`
case passed 1/1 with `rustok-server --no-default-features --lib`. Private
loopback TCP sockets exercise production GraphQL upgrade, signed direct-user
JWT/session/RBAC connection initialization and both GraphQL WebSocket
subprotocols, using a test-built merged schema and native Channel owner.
Two same-tenant host routes return their exact and disjoint language
selections. Native policy CAS for the French host advances the durable
generation without a local notification; both old sockets close with 4401
and reconnect reason rather than emit stale data. Fresh connections return
Japanese and unchanged Serbian-Latin respectively, with no Tenant language
reads; rejected stale CAS preserves fresh admission and shutdown drains.
The disposable negative control removed durable Channel generation and
locale revalidation while keeping authentication and local checks. The
identical test failed at the intended socket assertion, observing an
actual `next` frame for `after-cas` with stale `fr-FR`. Restoring the
original source yielded 1/1 again. No general suite, full deployment,
HTTP credential middleware, or cross-replica listener acceptance claimed.

**Executed cross-runtime Channel locale Redis evidence, 2027-01-02.**
PR [#4978](https://github.com/RusTokRs/RusTok/pull/4978), tested code head
`29544d56e1baa2c950b1eb7cfe5e98dd3930ddbe` (tree
`2a463389a2ac08e0067f12bffd4111a7ac1a1e71`), passed the
[exact Redis CI](https://github.com/RusTokRs/RusTok/actions/runs/53293212404)
on Rust 1.100.1, real Redis and shared migrated SQLite. The exact
`services::channel_cache_invalidation_resolved_value_tests::redis_channel_locale_cas_refreshes_two_warm_hosts_and_recovers_missed_publication`
case passed 1/1 with `rustok-server --no-default-features --lib` and
`--exact --ignored`. Two independent runtime caches and local buses
warm selected French and Serbian-Latin host keys after the actual Redis
subscribers become ready. Native Channel CAS and the production local
invalidation/durable publication path refresh the remote HTTP language,
exact admission candidates and revision to Japanese before the first
five-second durable reconciliation poll; the neighboring Channel stays
unchanged. A second actual CAS with publication omitted converges to German
on both runtimes through durable polling, with zero Tenant language reads
and bounded listener shutdown. Disposable omission of the Redis delivery
handler caused the identical case to fail at the intended assertion, with
actual remote `fr-FR` revision 1 instead of `ja` revision 2. Restoring the
handler passed the same case 1/1. No general suite, multi-process
deployment, or PostgreSQL acceptance is claimed.

**Generated mounted native HTTP increment.** The generated Leptos admin
SSR tests use the registered server function handler, real owner migrations,
explicit injected fixture tenant and actor, and the shared bounded Axum
response collector. Independent wire response shapes assert exact declared
success and rejection status/media, tenant and permission denial, stale
revision rejection, and actual publication effects. The embedded FBA
profile also replays create, edit and publication operation UUIDs and denies
revoked authority. A focused
`--generated-mounted-api-tests-only` matrix previews and executes three
named cases on disposable SQLite, checks the graph excludes the explicit
non-durable event fixture fallback, and proves that an isolated native response
title mutation fails at its intended assertion. This is owner transport
evidence, not production host credential/RBAC middleware, browser,
PostgreSQL or remote service evidence. Record execution evidence separately.

**Generated mounted native HTTP evidence, 2026-12-25.** PR
[#4948](https://github.com/RusTokRs/RusTok/pull/4948) head
`bfb07ed9cda9ce854d0848329eeaf969d7b26050` (tree
`9a35f32def8502ec15a5a8b558fb2d272f9fc39e`) passed
`cargo xtask module verify-scaffold --generated-mounted-api-tests-only`
on snapshot
`9971d984e0b437c8c6d8547b5a2c7e244ad14caa4217cd779d63adf1003e88d0`.
All three named SQLite cases passed: native mounted HTTP, embedded FBA
mounted HTTP and FBA receipt replay/reauthorization. The intentional native
title regression failed at the intended assertion. Both aliases, native
lint, publish metadata, dependency and strict feature checks passed;
six filtered xtask unit tests and both selected dry runs passed.
The PR merged as `d7e5e575c3972c9633a98b05430bf3962fc7d365`.
No PostgreSQL or real host middleware evidence is claimed.

**Generated port-only API increment.** The existing independent ports-only
build merely constructed an operation without invoking the port. Extract
the actual consumer scenario into a generated portable source file that
uses only the published `RecordPort` and foundational context and identity
types. Compile that exact source in the independent graph and execute it
unchanged against the embedded migrated owner in the named integration
test. Observe the durable owner create receipt, exact stored revision and
localized copies, and the absence of publication events for a local-only
owner, after replay and denied writes. The dedicated
`--generated-port-api-tests-only` preview/matrix excludes HTTP/GraphQL
registration, external services, default host and unrelated owner crates;
a disposable title-response regression must fail at the consumer's exact
assertion. The existing record-ports matrix uses the same consumer instead
of a separate compile-only DTO constructor. Record actual acceptance
separately; no remote/network or PostgreSQL evidence follows from this
SQLite run.

**Mounted and port-only PostgreSQL increment.** Both dedicated profiles
accept explicit `--postgres` using the same disposable
`RUSTOK_SCAFFOLD_TEST_POSTGRES_URL` with CREATE DATABASE permission. Native
mounted HTTP, embedded FBA mounted HTTP, FBA replay/reauthorization and the
portable RecordPort consumer execute the exact existing contract functions
with owner migrations on independently acquired PostgreSQL databases. Use
the canonical Rustok Test Utils supervisor for exclusive acquisition,
worker completion and cleanup; no credentials enter previews. Each
ignored test is named individually; default execution and negative controls
remain SQLite, and no server/remote service is selected. Record executable
acceptance separately; do not infer PostgreSQL coverage from SQLite.

**Generated native public mounted detail increment.** Generate a storefront
SSR test for the native embedded-publication profile. It invokes the actual
registered server function with its form-encoded request, independently
decodes the public wire response, and uses real owner migrations and
publication/withdrawal commands. Deliberately provide valid independent
tenant/Channel authorities, then verify foreign isolation, missing and
wrong Channel, denied effective policy, missing trusted context, locale
fallback and no read-side Outbox effects. Reuse the existing explicit
fixture-local Channel selection and effective policy helpers from native
GraphQL/Search, now emitted in a shared test-only file. The dedicated
`--generated-public-mounted-api-tests-only` matrix verifies graph isolation,
named SQLite and opt-in supervised PostgreSQL cases, the existing exact
public GraphQL admission case for the shared fixture, and a disposable
title-response regression. It is detail-only, not FBA storefront,
remote Index/Search or production host policy/middleware evidence. Record
actual acceptance separately.

**Generated native public Channel locale admission increment.** Apply the
same accepted [Channel-owned language policy](../../DECISIONS/2027-01-01-channel-owned-language-policy.md)
to the emitted native GraphQL and mounted JSON adapters. Both forward the
host's neutral Channel-bound projection and untrusted display preference to
the shared reader. The reader refuses missing, foreign, unbound or inconsistent
projection before dispatch, selects only an admitted effective/preferred
locale for browse and ranked search, and reads detail through the configured
exact fallback candidate chain rather than the owner-local lexical fallback.
The optional host cache can reuse a current exact locale copy but must reject
an owner-local cached fallback under that candidate's key. This leaves the
owner-local administration/read semantics unchanged. The existing selected
native mounted profile now opts into cache and explicitly witnesses both
missing/no-cache and cached exact-read paths. Reuse its two named real
SQLite consumers (and opt-in PostgreSQL detail), retain the title negative
control, and deliberately bypass locale selection and exact-cache validation
in disposable copies. Update the existing native direct/search/discovery
fixtures to supply the exact Channel projection; actual independent
projection engines and production admission remain separate gates. Record
execution evidence separately.

**Executed native Channel locale evidence, 2027-01-02.** PR
[#4964](https://github.com/RusTokRs/RusTok/pull/4964), base `6887e87d`.
The selected `--generated-public-mounted-api-tests-only` SQLite run on
`6f59a277eb5754de529db7ba999df7694b6f50d8` (source snapshot
`520cb24e4cd4fd1df7a5e97979e9756043a4167fc43cb1f50523314a9dc18572`)
passed both named real GraphQL and mounted HTTP cases (2/2), including the
title-response negative control. The raw-locale bypass returned null; the
typed response decoder failed before the expected assertion and the matrix
exited nonzero. On fixture-only head
`83dbc338c63ec534c7fd29b218470871beb0df89`, the exact GraphQL case was rerun
against the preserved generated snapshot with only the corresponding wire
assertion amendment: positive passed, both disposable bypasses failed at
their named assertions, and the restored original positive passed again.
Four selected xtask renderer/preview/golden tests and two CLI preview
controls passed. This is split exact-case evidence, not a successful rerun
of the complete selected matrix on the amended head. PostgreSQL, independent
remote projection engines, production host admission and general workspace
suites were not run.

**Generated FBA public mounted and independent remote increments.** The
generated FBA storefront SSR detail case invokes the real Leptos server
function and verifies exact localized response, publication/withdrawal,
missing trusted scope/provider, independent tenant and Channel admission,
effective policy and read-side Outbox invariance. It resolves the owner’s
actual registered embedded localized Index reader through a deliberately
detail-only fixture-local public reader. This does not certify production
Distribution, Index/Search runtime or public FBA remote binding. A dedicated
`--generated-fba-public-mounted-api-tests-only` profile selects only the
named SQLite and explicit PostgreSQL cases plus a disposable title regression.

The remote RecordPort profile
`--generated-remote-port-api-tests-only --postgres` uses the published
gRPC client binding and unchanged portable scenario, independently compiles
both consumer sources with client-only features, provisions an exclusively
created PostgreSQL database and runs the actual generated service as a
supervised child on loopback. It checks separate-process authority and
tenant isolation, revision conflicts, transport errors, restart recovery,
durable owner receipt and no duplicate record; the deliberately wrong
decoded gRPC title must fail at the portable consumer. This does not claim
TLS deployment or remote publication projection evidence. Preview and
execution explicitly distinguish this profile’s required disposable PostgreSQL
and service from the default embedded profiles.

**FBA public GraphQL and collection transport increment.** Generate the
public GraphQL consumer from the emitted detail/list documents and the
mounted HTTP browse/search consumer using one shared test-only FBA owner
fixture. The owner executes real publication commands and the registered
exact Index reader resolves every fixture-selected candidate; fixture cursor
windows and ranked candidates only witness the public adapter contract.
Verify first/continuation, term and page forwarding, exact locale and
transport, tenant and effective policy, GraphQL quota before dispatch,
missing provider, drafts and no read-side Outbox effects. Use explicit JSON
for both generated storefront server functions: the Leptos default PostUrl
codec with serde_qs 0.15 omits the empty `Browse { after: None }` variant
entirely (reproduced as `locale=fr` with missing route). This corrects the
first-page transport rather than masking it in the fixture. The dedicated
`--generated-fba-public-collection-api-tests-only` profile selects only
the two new SQLite and opt-in PostgreSQL contracts, two affected SQLite
detail/codec regressions and independent GraphQL/HTTP title mutations.
Actual production Index and Search relevance, cursor signing, remote
projection readers and host admission remain distinct acceptance gates.

**Generated FBA public Channel locale admission increment.** The accepted
[Channel-owned language policy](../../DECISIONS/2027-01-01-channel-owned-language-policy.md)
now supplies the neutral host `SiteLocaleAdmission`. Both emitted FBA public
GraphQL and mounted JSON adapters forward that exact projection and the
client preference to the same generated reader. The reader refuses absent,
unbound, foreign/mismatched or inconsistent Channel policy before provider
dispatch; an unadmitted display preference cannot select a stored copy and
uses the already admitted effective locale instead. The standalone generated
owner's transport and record storage are unchanged. The selected fixture
explicitly supplies matching language projections (including the independent
remote/Next harness helpers), not production host middleware. The existing
collection API profile checks disabled preference, missing/foreign scope,
public detail/browse/search, no new owner effects and deliberately bypasses
the disposable locale resolution to require the exact consumer assertion.
Native public transport and channel-scoped editing remain separate cutover
gates; record execution evidence separately.

**Generated FBA Channel locale evidence, 2027-01-02 (MSK).** PR
[#4963](https://github.com/RusTokRs/RusTok/pull/4963), base `7f98b5d7`,
code head `406b4ac2268e89ace30a05e034b948e3af7f1157`, disposable snapshot
`eb57c5fd244f1f0d9f51cdb4e8f94e3e9002ef66a1263528252728fe3266b64b`.
The exact `--generated-fba-public-collection-api-tests-only` profile exited
0: FBA GraphQL, mounted collection/detail and existing native codec detail
**4/4 PASS** on SQLite. Both title mutations and the deliberately bypassed
Channel locale selector failed at their specified consumer assertions
**3/3 expected failures**. The first mounted compile detected a test-local
response helper shadowing error; correcting that fixture did not change
production code. The selected composite external Iggy harness also compiled
with `--generated-selected-fba-broker-api-tests-only --compile-only`, exit 0,
using the same snapshot and no runtime services. Matching scaffold previews,
architecture/publish metadata and selected dependency/feature isolation
checks passed. Five exact xtask renderer/preview cases, the fixture-only
renderer rerun and the CLI preview passed. This evidence is FBA public
locale selection plus existing codec coverage, not native locale ownership,
new live PostgreSQL/Iggy, external Next browser or full platform evidence.
Main `36a98623` advanced during the run; its additive `select_exact` and
`matches_publication` helpers do not change the exact request-match,
admission or locale-resolution methods used here. No overlapping scaffold
files changed. Refresh and reconcile main again before integration.

**Selected native public projection transport increment.** Compose the
generated native owner through the actual selected Distribution in an
external PostgreSQL integration crate, without the default host or
Distribution dev-dependencies. Use real Index and Search projection
providers and their registered listeners with the genuine persisted owner
publication facts, actual Channel and database settings. Assert the emitted
GraphQL documents and mounted JSON consumer agree on visible localized
rows and continuation, ranked search pagination, tenant and channel
boundaries, stale projection exclusion, withdrawal and refreshed visibility.
Native generated Search now records the owner revision in its projection
payload and uses the same exact localized owner reader as Index to reject
stale revision/title copies. ID-only candidates cannot grant read authority,
matching the existing remote localized Search contract.
The profile `--generated-selected-public-projection-api-tests-only --postgres`
previews and executes only this contract and its mounted title negative
control. Fixture effective policy and direct delivery of durable envelopes
are explicit boundaries: broker acknowledgement/retry, full host middleware,
remote projection readers and FBA actual-provider composition remain separate.

**Selected native projection Channel locale increment.** Extend the real
PostgreSQL Index/Search consumer with a separately published English copy
alongside the existing French records. A narrowed, fixture-local Channel
projection admits only English while both transports still request French:
browse and ranked search must return the exact English result, and must
return no results for missing, unbound or foreign locale projections despite
valid independent tenant/Channel and module authorities. A French continuation
is invalid after the effective selection changes to English. Preserve the
existing owner effect count and exact publication/revision controls, and
require a disposable raw-locale-selector bypass to fail at the actual Index
assertion, in addition to the mounted title control. This is selected-provider
evidence, not production host locale middleware; record execution separately.

**Selected native projection Channel locale evidence, 2027-01-02 (MSK).**
PR [#4966](https://github.com/RusTokRs/RusTok/pull/4966), base `d28ae0ec`,
code head `6cc459c56f9f77144759a1f73834eb714fac8e4f`, source snapshot
`ee1f598bc720e2e5c29b5e36504cf85eddfee327be5d15841197ca53da35fe64`.
`--generated-selected-public-projection-api-tests-only --postgres` exited
0 on private PostgreSQL 17.12 with `pg_trgm`: the exact named
`postgres_generated_selected_public_projection_contract` passed (1/1), and
both the disposable mounted title mutation and the raw Channel locale
bypass failed at their specified actual Index assertions (2/2). The
unchanged publication/replay, stale revision/title, withdrawal and no
read-side Outbox controls passed, as did the English-only real Index/Search
results, missing/unbound/foreign policy denial and cross-locale cursor
refusal in both transports. Matching scaffold previews, architecture and
publish metadata, selected dependency/feature isolation, two exact xtask
unit tests and both profile CLI dry-runs passed. The post-run database
catalog contained only `postgres`, `template0`, `template1`; the server
was stopped. The latest main was checked at `d28ae0ec`. No general suite,
production host middleware, broker or remote projection runtime was run.
This evidence record is documentation only.

**Selected remote FBA administration increment.** The dedicated
`--generated-selected-fba-admin-api-tests-only --postgres` profile compiles
an external selected Distribution and the actual generated owner service,
with separate disposable host and owner PostgreSQL databases. GraphQL and
mounted JSON share the production Remote AdminGateway. Write in one protocol
and replay the same UUID through the other; the owner must persist one
delegated receipt per operation and exactly one sealed publication fact with
the delegated user, not the service identity. Check live tenant allowance
and permissions before replay, foreign tenant denial, revision conflicts,
credential separation, exact list settings, and process outage/restart.
The fixture uses actual database settings and explicit fixture delegation
and request authority; does not claim production authentication middleware.
The mounted title mutation is an independent negative control.

**Generated Next Admin live client increment.** After the selected
remote administration fixture, the dedicated
`--generated-selected-next-admin-api-tests-only --postgres` profile runs the
actual emitted Next Admin TypeScript transport and the existing host Apollo
GraphQL executor in a supervised Node process. Install only the locked
mandatory Apollo dependency closure, not a full Next host. A loopback
test-only HTTP bridge executes the actual generated GraphQL schema on the
selected host against the independently supervised gRPC owner and separate
PostgreSQL databases. Discard a successful create response after owner
commit, verify the client repeats the exact operation UUID and variables,
observe one durable receipt, then repeat with authority revoked before the
retry and require a typed denial without another owner write. Check
localized read/edit/publication, settings-driven pagination, foreign tenant
denial, and the real mounted Leptos read of the same owner result. Prove an
isolated generated client title mutation fails the actual consumer
assertion. This is a real Node/HTTP/client/owner contract with explicit
fixture request authority, not a mounted Next browser or production RBAC.
Record exact executable evidence separately.

**Uncertain FBA admin command outcome correction.** The live Next
Admin case established that a lost committed reply followed by a denied
retry retains the original receipt. Previously the generated client could
report only that second denial and let the editor generate a new UUID;
its retry allowlist also named `INTERNAL_SERVER_ERROR`, while the real
generated Rust schema emits `INTERNAL_ERROR`. The FBA admin GraphQL
adapter now annotates ambiguous port failures with the existing
`outcome: unknown` and actual `retryable` metadata while retaining canonical
error codes. The Next adapter snapshots identity, intent and session scope,
retries eligible uncertainty once with that exact UUID, never resends a
known refusal or explicitly nonretryable failure, and presents unresolved
prior outcome separately from a retry's denial. The editor therefore
requires reconciliation before another write. The generated Leptos adapter
likewise preserves the original transport uncertainty when its one retry
fails. Extend the same live Next profile with an actual gRPC owner outage:
the real GraphQL INTERNAL_ERROR is returned after recovery; the existing
gateway then accepts the same operation UUID. Assert committed-then-revoked
remains unknown, typed nonretryable/gateway refusal guards do not resend,
and an exact generated Leptos retry unit. No persistent browser journal or
production authentication/BFF claim.

**Generated Next Storefront live client increment.** The separate
`--generated-selected-next-storefront-api-tests-only --postgres` profile
runs the actual emitted Next storefront route model and GraphQL transport
with the existing host Apollo executor and Web-binding/header helpers.
Install only the locked mandatory frontend Apollo closure. A test-only
loopback HTTP bridge maps the admitted Web/tenant scope to the real
generated schema and selected remote owner/Index/Search composition.
Publish 27 localized records in the primary tenant and one foreign copy,
deliver actual sealed facts through the normal acknowledged Outbox relay,
then exercise real 25-item continuation, ranked second page, detail and
missing locale, forged/cross-Web/tenant/locale cursor denial, same-provider
mounted Leptos page parity, stale projection fencing before refresh,
withdrawal and allowance revocation. The client does not append owner facts.
An isolated emitted Next result-title mutation must fail at the real client
assertion. This is an executable Node/GraphQL/Web-binding-helper contract
with explicit request/policy fixtures, not full Next browser middleware.

**Generated Next Storefront Channel locale increment.** Retain the 27
French records and publish a separate English record through the real FBA
owner. After projection delivery, narrow only the primary Web-bound
Channel's fixture language projection to English, while the emitted Node
client still sends the French preference. Actual Index, ranked Search and
exact remote detail must expose English only; the original French cursor
from the same Channel must fail, and an alternate Channel in the same
tenant must still expose French. Compare independently mounted Leptos
pages under the same narrowed projection, then restore the primary policy
without changing projection rows or owner facts. Retain the existing
title mutation and add a disposable bypass of the shared locale selector
that must fail at the named Next client assertion. The fixture does not
claim production Next middleware or browser verification. Record actual
execution evidence separately.

**Generated Next Storefront Channel locale evidence, 2027-01-02.** PR
[#4972](https://github.com/RusTokRs/RusTok/pull/4972), base `3045f9f5`,
code head `4a26a1f7cff8ad244e18fe1b88b1fc1602b795b3`, source snapshot
`839ca0d6262164b8026ffff89d871c4a3fe0d0bf42d37ead6036a2f9f45eebed`.
`--generated-selected-next-storefront-api-tests-only --postgres` exited 0:
exact `postgres_selected_next_storefront_graphql_client` passed (1/1)
with PostgreSQL 17.12, actual gRPC owner and Node 24.24.0/npm 11.21.3.
The two disposable title and raw-locale-selector mutations were rejected
at their specified actual client assertions (2/2). English-only browse,
ranked Search and exact detail, rejection of the same Channel's prior
French cursor, independent alternate Channel and mounted Leptos parity
passed. Re-admitting French restored the same view with unchanged
projection rows and owner Outbox count. Existing pagination, foreign
isolation, withdrawal, stale and allowance checks passed. The exact
xtask manifest/preview test, CLI dry-run, JavaScript syntax, formatting,
selected graph, architecture and publish metadata passed. Only the locked
mandatory Apollo closure was installed. The post-run database catalog
contained only `postgres`, `template0`, `template1`; server stopped.
Latest main remained `3045f9f5`. Do not infer production Next middleware,
full browser, host admission or general workspace coverage. This evidence
record is documentation only.

**Generated Next FBA retained-write increment.** The generated Next record
editor now stores the exact create/title/publication intent, operation UUID,
expected revision and desired publication state in same-tab session storage
before dispatch. Scope keys include module, actor, tenant and record/new route,
not credentials. An unresolved operation blocks a new write, and explicit
retry replays the retained intent through current admission even after the
editor is reconstructed. Initial definitive refusal can clear the journal;
refusal of a later attempt cannot determine whether the first committed.
Storage failure fails closed. The existing selected Next client profile
reconstructs the emitted journal over a fixture store and replays all three
operations against the actual remote owner, with exact receipt and Outbox
checks. This does not claim full browser, cross-tab, durable offline or
Leptos journal evidence. Record runtime acceptance separately.

**Generated Leptos FBA retained-write increment.** The generated hydrated
administrator uses a same-tab journal before any record create, title edit
or publication dispatch, addressed by the verified projected actor UUID,
tenant UUID and record/new selection. It retains exact command and UUID;
explicit replay verifies the predecessor and uses fresh authorization.
The mounted native endpoint checks optional retained actor/tenant scope
against trusted request context, including on automatic retries. The
GraphQL adapter uses its existing frozen admitted bearer and tenant. Scope
generation changes discard stale UI results; an unsuccessful resumed
operation never clears an earlier uncertain write. A focused journal unit
and the existing mounted FBA receipt scenario exercise reconstructed
commands, actor/tenant retarget rejection, reauthorization and one Outbox
fact. Browser storage is not authorization or cross-tab durable evidence.
Record executable acceptance separately.

**Generated standalone record form replay increment.** The plain HTML
record form now pins the verified projected actor and tenant UUIDs and
submits the original expected revision, locale and explicit publish/withdraw
intent. The host still admits same-origin navigation with a verified cookie
session; the submitted scope is only a precondition, never authority.
Reconstruct the command from the original form fields before dispatch instead
of loading the current owner revision or toggling the current publication
state. Native revision checks still belong to the owner; FBA permits exact
receipt replay of the original UUID after a lost response, including
publication replay after a later withdrawal. A form with an unsaved title
cannot publish. The focused mounted profile adds native/FBA form render and
command/admission checks, and the FBA owner scenario reconstructs the same
form command against the actual owner and checks the final state and Outbox.
This is not full standalone browser cookie verification or a durable form
journal across newly rendered pages. Record settings form replay is a separate
contract.

**Selected standalone form owner transport increment.** The separate
`--generated-selected-standalone-form-api-tests-only --postgres` profile
exercises the actual emitted HTML record server function with independent
URL-encoded browser form fields and HTML redirects. A supervised child test
uses the canonical Rust GraphQL HTTP transport against an isolated HTTP
bridge executing the actual selected remote administration schema and
independent gRPC owner on distinct PostgreSQL databases. Inject the explicit
fixture-verified Auth projection, without claiming production login or
cookie exchange. Discard both committed create/edit responses, then submit
the identical body through fresh admission; revoked, foreign, cross-origin
and dirty-title operations may not create effects. Check exact original
revision and UUID, durable receipts, a historical publication replay after
withdrawal, one stored record and two sealed publication/withdrawal facts.
Flip only the generated publication command in the disposable source and
require the actual owner intent assertion to fail. Preview the service,
worker, selected graph, named commands and negative control before execution.
This does not claim a deployed browser or full host middleware acceptance.
Record exact executable evidence separately.

**Live standalone FBA browser form increment.** Add a reduced
`standalone-form` profile to the existing isolated live browser launcher.
Select only Core and the freshly generated wired admin-only FBA owner,
with no embedded host, Next process or public projection test. Run the
actual standalone Leptos Admin and selected backend binaries, private
PostgreSQL and Chromium with JavaScript disabled; authenticate via the
real login form and verify the HttpOnly cookie. Submit actual generated
HTML controls for create/edit/publication/withdrawal, capture original
form body and UUID, compare owner GraphQL state, and replay the unchanged
body using the real browser context cookie jar. Observe exactly one
record, expected revisions and historical replay without resurrection.
Current module admission, actor precondition, cross-origin metadata
and missing cookie must reject the captured form. Restore allowance
before confirming replay. The dependency preparation copies only the
three lock-matched Playwright runner packages. Distinguish actual
browser DOM navigation from explicit HTTP resubmission, and embedded
owner execution from the independent remote provider acceptance.
The first real-browser run signed in, created and replayed a record, then
exposed a product defect: FBA default-page-size resolution treated a missing
static settings row or inherited enablement as a denied module, despite
the real canonical delegated authority admitting record writes and reads.
Static settings project tri-state intent and are not effective admission.
The FBA gateway now uses the default page size when no settings row exists
and leaves the existing live delegated authorization before dispatch as
the authoritative module decision. Persisted valid page sizes remain exact;
invalid data/reader failure stays unavailable. The browser's independent
list request omits perPage and asserts the declared default; the disable
gate still must deny replay.

**Live standalone FBA browser evidence, 2026-12-26.** The isolated
`--profile standalone-form` completed one Chromium 159/Playwright 1.65.1
case (1/1) on private PostgreSQL 18.7 and real selected Core + generated
FBA backend and standalone Leptos Admin. Both binaries built from the
reviewed source tree `d8e5d50692803162f00a27370c66bf2691938eff`
with matching scaffold alias previews; the backend was rebuilt after
applying the exact generated gateway correction above. The scriptless
Admin client binary was unchanged (it invokes GraphQL, not its native
gateway). Verified actual HttpOnly login, generated HTML create/edit/
publish/withdraw redirects, same-form UUID and scope, title revisions
1→2→3→4, one record, inherited default list page size 25, stale
publication replay after withdrawal, wrong actor/cross-origin/no-cookie
refusals, live disabled-module rejection and authorized replay after
re-enablement. Captured HTTP form resubmission shares the actual browser
cookie jar; it is not a second DOM navigation. Launcher lock-closure
tests 2/2. The first run exposed the inherited settings defect described
above; the corrected run completed 1/1. No Next or hydrated browser
session, external deployment or general platform test is claimed.

**Live Next FBA browser increment.** Extend the existing isolated live
launcher with a `next-fba-admin` profile using Core plus one freshly
generated wired FBA admin owner and actual Next Admin/Auth.js/BFF, not the
standalone Leptos host or a mock API. The named Playwright case forwards
each selected write to its real owner before dropping two successful
responses; reconstruct the actual same-tab sessionStorage journal after
reload, then simulate cookie loss and perform real reauthentication.
Reject a stale session fence before forwarding, resume with the new
admitted session but identical command UUID/variables, and verify real
owner state. Cover create/title/publication replay, later withdrawal,
historical publication replay without resurrection, wrong tenant and
cross-origin BFF requests, current module disable/re-enable, and a single
stored record with four distinct operation identities. The browser runs
against an embedded FBA owner; external gRPC, hydrated Leptos and
production deployment are distinct gates.

**Live Next FBA browser evidence, 2026-12-26.** On source tree
`3f6eeb2fb66edd20dbab54aae5d09750bb3c2469`, synchronized with main
`918ce55e2756447947889dfe150ba857b606c2b7`, the actual selected backend
built successfully from matching scaffold alias previews. The fresh
`--profile next-fba-admin` execution exited 0: Chromium 159, locked
Next 16.4.6 and Playwright 1.65.1, one private PostgreSQL 18.7 cluster,
one actual Next dev host with real Auth.js/Rustok login and BFF.
The one browser case passed (1/1, 1.4 minutes). For create, title and
publish, the actual host forwarded and observed two committed replies
before each was deliberately dropped; the journal survived same-tab
reload and real cookie-loss/relogin, reused the exact original UUID
and variables under updated session identity, and cleared only after
the owner response. An old session fence, foreign tenant header and
cross-origin request were refused before forwarding. Withdrawal left
revision 4 and one record; historical publication receipt returned the
original result without reviving current state, including after actual
module disable/restore. Scoped TypeScript 7.0.2 check and the launcher
tests (2/2) passed. This was not a general Next suite, full hydrated
Leptos browser, or deployed remote TLS acceptance.

**Embedded hydrated FBA Admin browser increment.** Add the dedicated
`hydrated-fba-admin` live launcher profile, limited to Core, Content and
one generated wired FBA admin owner. It stages the actual hydration bundle,
requires the original SSR login and protected record DOM to survive after
Auth, policy and owner-read comparison, and drives only the generated native
server-function writes. Drop both genuine committed replies of create,
title and publication, then require explicit same-tab journal recovery across
new documents and real same-actor reauthentication. Check exact UUID/payload
replay, no scriptless or owner GraphQL browser fallback, current actor,
tenant and module admission, historical publication replay after withdrawal,
four completed owner receipts and two durable refresh facts. The debug
embedded provider case is distinct from separate deployed TLS or release
asset qualification. Runtime evidence is recorded separately after execution. The host's fixed
Admin UI packages and schema features (including Product schema) remain
compiled even when their owners are absent from the selected runtime
composition; this is not the isolated RecordPort consumer graph.

**Hydrated FBA harness preparation, 2026-12-26.** The two canonical
scaffold previews agree; generated architecture and publish metadata pass.
With the selected manifest the actual hydration WASM library compiled,
including the generated FBA Admin package, and the exact-lockfile
wasm-bindgen 0.2.130 staged the JS/WASM assets. The host graph was unchanged
for the WASM rebuild on main `298648d6`; the later `5de08c03` sync changes
documentation only. Strict TypeScript 7.0.2 passes and the isolated
Playwright collection contains one case. The six focused Python launcher
tests pass. PostgreSQL 18.7 with psql executed the receipt/fact witness
against a disposable synthetic witness table and rejected a deliberately
duplicated fact; that does not claim real owner or browser evidence.
The actual selected server/browser case is still separate runtime evidence.
The initial selected native host build exposed an inherited
`E0599`: embedded document admission used the removed
`HttpUserAdmission::current_user` accessor. Keep canonical
`validate_native_http_admission` first, then read the same
`Authenticated` request-local user explicitly. Never re-resolve a new
identity or skip the bearer, tenant, scope and signing-authority checks.
The changed server file passes scoped rustfmt and the corrected selected
server builds. Cold startup on the actual private PostgreSQL cluster then
exposed a second independent composition defect in the documented recipe:
the manifest selected Content, but `embed-admin-hydrate` only implied
richtext/schema features and did not register Content as a native module.
Both embedded Admin build commands explicitly select `mod-content` rather
than hiding the missing registry entry or using the default full server.

**Live embedded hydrated FBA browser evidence, 2026-12-26.** The selected
actual server with `embed-admin-hydrate,mod-content,mod-translation,mod-scaffold_matrix_localized`
built successfully on main `43d3e708` after the admission-accessor and
explicit Content registration corrections. The actual 0.2.130 bindgen
JS/WASM assets and selected host ran on a newly created PostgreSQL
18.7 cluster, Chromium 159.0.8154.6 and Playwright 1.65.1. The first
browser execution reached the genuine hydrated login DOM but a JWT
generation-fence failure terminated the debug host. Preserve the existing
fence; reserve CPU headroom for the database/host by running Chromium
at lower priority on a subset of the fixture computer's CPUs. The
subsequent run reached all four owner writes and correctly rejected the
disabled module through the current tenant-wide permission check rather
than the later availability code. Require the documented authority
denial and confirm actual module state before and after this replay.
The unchanged selected server and emitted WASM, with that narrow
test assertion correction, completed `--profile hydrated-fba-admin`
**1/1 PASS (1.2 minutes), exit 0**. The original server login and
protected record DOM survived Auth, Modules and owner-read comparison;
genuine create/edit/publish replies were withheld twice each. Same-tab
journal recovery after full document loads and a real same-actor login
used an updated session ID with the exact original native JSON and UUID,
then withdrawal retained one record at revision 4. Wrong actor/tenant,
anonymous and disabled-module replay were refused, re-enabled historical
publication replay did not resurrect the withdrawn record, and no
scriptless or owner GraphQL browser fallback occurred. The independent
real database witness passed: exactly four completed generated-owner
receipts and two durable localized refresh facts at revisions 3 and 4.
Strict TypeScript, six focused launcher tests and scoped server rustfmt
passed; the SQL witness independently rejects deliberately duplicated facts.
The final main sync `1e6118c7` changes only docs, workflows, tests and
CLI/worker code outside the resolved host and WASM graphs; no Cargo
manifest, lockfile or selected runtime source changed. No platform-wide
suite, deployed TLS, separate broker or release host qualification is
claimed.

**Selected remote FBA projection transport increment.** Generate an
external selected Distribution profile with the actual gRPC owner
entrypoint and two separately provisioned PostgreSQL databases. The
production Remote localized Index binding registers the public reader and
Search source; the actual owner Outbox relay delivers the same genuine sealed
publication envelope to both registered consumers using acknowledged in-process
dispatch. Exercise the emitted GraphQL and mounted JSON
contracts, encrypted continuation scope and tamper rejection, ranking,
owner revision freshness, withdrawal, remote outage and recovery, and
tenant allowance revocation without rewriting publication intent.
`--generated-selected-fba-public-projection-api-tests-only --postgres`
is dedicated to this case and a mounted response regression. It deliberately
uses explicit effective-policy and cursor-key fixtures, not full host middleware
or a separate broker. The relay must leave a fact pending after the actual
remote owner is stopped, persist a scheduled retry, settle it only after
recovery, and drain all original and later edit/withdrawal facts. Redelivery
of original sealed publication facts after withdrawal must leave stored Index
revisions/tombstones and Search copies unchanged; GraphQL and mounted HTTP
still enforce current owner authority. This is an acknowledged relay/API
contract, not a separate broker deployment. Native selected projection and
existing database settings fixtures use the current control-plane grants
and intent-generation migrations instead of an outdated tenant_modules shape.

**Selected remote FBA projection Channel locale increment.** Extend the same
acknowledged relay fixture with an independently published English copy in
the real gRPC owner. After all five sealed publication facts settle, both
public transports must expose exactly the English Index/Search result for
an English-only host projection despite the French wire preference, and
the exact remote detail must return only an English copy or null. A missing,
unbound or foreign language projection denies collection reads despite
independently valid Channel/module admission; the French encrypted cursor
cannot be reused after selection becomes English. Retain the retry,
duplicate/withdrawal, restart, allowance and no read-effect controls with
the updated explicit fact counts. The selected loopback profile requires
both the existing mounted title and raw-locale-selector mutation to fail at
their named consumer assertions. The shared TLS contract retains its
separate trust controls. Fixture language admission is not production host
middleware; record actual evidence separately.

**Selected remote FBA projection Channel locale evidence, 2027-01-02 (MSK).**
PR [#4968](https://github.com/RusTokRs/RusTok/pull/4968), base `b092e52c`,
code head `2792c0513f9bb9a47874a0a8899ea10011098da9`, source snapshot
`cf512fd573fa4687290243448a041711c984cc01987f8be6f5caee17c0578068`.
`--generated-selected-fba-public-projection-api-tests-only --postgres`
exited 0 on private PostgreSQL 17.12 with `pg_trgm`: the exact
`postgres_generated_selected_fba_public_projection_contract` passed (1/1)
with actual gRPC owner, two databases, real Index/Search and acknowledged
Outbox relay. Both disposable mounted-title and locale-selector mutations
failed at their specified real remote Index assertions (2/2). English-only
collection/detail selection, missing/unbound/foreign policy refusal and
cross-locale encrypted continuation refusal passed in the real consumers,
as did the retained retry, duplicate, stale, withdrawal, restart, allowance
and no-read-effect checks. On the same preserved pristine generated source
and after forcing rebuild of restored owner/adapter files, the exact
`postgres_generated_selected_fba_public_tls_projection_contract` also passed
(1/1, 4.74s) with its actual private-CA owner and trust rotation. This was
a direct named TLS test recheck, not an end-to-end rerun of the TLS matrix.
The selected xtask manifest/preview test, both CLI previews, architecture,
publish metadata and dependency/feature isolation checks passed. Both
post-run database catalogs contained only `postgres`, `template0`,
`template1`, and both PostgreSQL runs were stopped. Latest main remained
`b092e52c`. No general test suite, separate broker or production host
middleware was run. This evidence record is documentation only.

After [two consumers](../../crates/utils/rustok-test-utils/docs/implementation-plan.md#mounted-consumer-tests)
verify the shared helpers, extend the current scaffold and integration profile.

- [x] Generate a real operation through each selected transport, with its
  declared result, denied request and tenant boundary. Exercise writes
  through replay and inspect their documented effects. Generate a port
  consumer for a published port without an HTTP or GraphQL surface.
  Keep private modules on owner-local tests.
- [x] Include test-only dependencies, setup and a runnable example. Preview
  the named target, fixtures, selected providers and required services
  before execution. Keep real external adapters opt-in.
- [x] Run the generated checks unchanged in a disposable checkout. Break
  the response shape or authorization in a disposable fixture and require
  the test to fail for that reason. Verify no unrelated owner or default
  server build enters the test graph.

**Contract-level closeout.** The named generated API, mounted HTTP,
port-only and separately supervised gRPC/Distribution cases above meet
the selected transport and dependency-graph criteria; the P1 private/local
record control below supplies owner-local evidence without published
ports or endpoints. Both native and FBA selected integrations exercise
the declared read/write contracts with independent authority, response and
effect assertions; the disposable negative controls and explicit previews
witness the runner requirements. The supplementary real Next, scriptless
Leptos and hydrated Leptos cases prove browser recovery, not isolation of
the existing embedded host's mandatory schema/UI packages. External TLS,
separate broker, independent package lifecycle and production release-host
qualification remain distinct gates rather than implicit claims of this
generated API checklist.

### Generated remote TLS transport acceptance

The next transport gate builds on the completed generated API checklist.
Use a separate opt-in `--generated-remote-tls-api-tests-only --postgres`
profile and the same real generated compact RecordPort owner and
independent client sources. Provision ephemeral OpenSSL CA/leaf identities
inside a private disposable fixture; do not require a deployment credential
or fall back to plaintext. Require TLS startup with both certificate and
key; test missing/partial identity, explicit plaintext guard and actual
wire downgrade refusal, unknown CA, mismatched host identity, public-root
fallback, and incorrect service token with no owner receipt/write effects.
Then reuse the portable owner scenario over actual TLS and restart the
service with a newly issued certificate from a different CA. The previous
trust root cannot write; new trust permits the same durable UUID replay and
preserves exactly one owner record at revision 2. Compile the client-only
graph independently without storage, owner, GraphQL or default server.
Preview required OpenSSL and PostgreSQL fixture services without
accessing credentials. This is local real TLS with controlled trust
replacement, not external deployment, mTLS or ingress qualification.
Record execution evidence separately.

The first actual TLS owner startup exposed a provider-selection panic:
Tonic's TLS server expects a process-level rustls CryptoProvider but the
resolved service graph enables both ring and aws-lc-rs. The generated
standalone service now explicitly installs the workspace's AWS-LC
provider before either Database::connect or Tonic TLS setup. The initial
ring provider correction was deprecated by the current rustls build; the
workspace provider avoids that downgrade and remains explicit.
The rustls dependency remains optional and service-only; the consumer
library does not mutate process-global state. No trust or hostname
validation is weakened. A Tonic handshake or HTTP/2 mismatch can return
an unstructured status, mapped by the generated client to non-retryable
`record.remote_failed`. The TLS case distinguishes that conservative
transport refusal from owner permission, conflict or other errors and
still inspects the database for denied-write and receipt invariance.

**Generated remote TLS evidence, 2026-12-26.** The exact
`cargo xtask module verify-scaffold --generated-remote-tls-api-tests-only --postgres`
run exited 0 on disposable source snapshot
`4c1998db9db73811f40fef05a8c5456d19f5c288a0cc4a2eb0ec34d1c6745181`
from main `dd89cdb2`: matching canonical scaffold previews, architecture
lint and publish metadata passed, and independent consumer compilation and
strict client-only feature graph excluded owner/storage/host packages.
The selected owner test graph excluded the default server, Distribution,
GraphQL, Leptos, unrelated owners and Index/Search. The one actual
supervised TLS case `postgres_generated_remote_tls_contract` passed
**1/1** on disposable PostgreSQL 18.7 with OpenSSL 3.5.10. Real missing and
partial TLS startup settings were rejected; unknown CA, wrong IP/SAN
identity, plaintext to the TLS listener, default public trust and wrong
service credential were refused before creating an owner record/receipt.
The unchanged portable create/edit/tenant/actor/conflict contract ran over
trusted TLS. Restarting the real process with a different CA/leaf rejected
the retired trust root and returned the same durable create UUID, response
and one stored record at revision 2 via the replacement root; no duplicate
receipt or publication fact. The generated standalone service explicitly
selects AWS-LC instead of relying on ambiguous unified rustls defaults.
The three narrowly filtered generator/preview assertions and changed-file
Rustfmt checks passed. Final main `686f20bc` adds documentation only relative
to the verified snapshot's base. No external ingress, production PKI,
mTLS, selected Distribution TLS or general test suite is claimed. The
selected remote Index/Admin composition currently uses public-root defaults;
explicit private-CA configuration and its real selected host acceptance
remain a distinct follow-up.

### Selected Distribution private-CA transport acceptance

Extend the generated publication owner's production remote Index and
Admin provider composition with one explicit `INDEX_CA_CERT_PATH`
configuration. Read and validate a bounded regular PEM CA bundle with no
implicit public-root or plaintext fallback; absent configuration retains
the existing public-root HTTPS policy. Both remote bindings share one
immutable endpoint/trust snapshot per module runtime extension generation,
with independent credentials and unchanged owner authority. Hostname/SAN
verification remains enabled. Changing the file does not alter existing
channels; a new host composition deliberately adopts new trust.

The distinct `--generated-selected-fba-tls-api-tests-only --postgres`
profile requires OpenSSL, two separately provisioned disposable PostgreSQL
databases, and the actual generated owner binary. Reject missing, malformed,
empty and oversized explicit CA settings at composition; exercise actual
selected Distribution GraphQL/mounted Admin writes and native remote Index
reads through the configured private CA, then change the configured root
and prove the existing and newly composed providers differ in trust.
Restart the real owner with the replacement CA/leaf, deny the retired root,
and replay the original publication UUID under new trust without another
receipt or sealed fact. The client uses real TLS, not an owner mock,
separate ingress, production deployment or full platform test suite.
Record scoped runtime evidence separately.

**Selected Distribution private-CA evidence, 2026-12-26.** The exact
`cargo xtask module verify-scaffold --generated-selected-fba-tls-api-tests-only --postgres`
run exited 0, disposable snapshot
`91a8e4c168e70767bf5b1034b708cc42ede5f2beb7ad4b4c79fb08e216cabf0a`
on main `985df3a4`. Both scaffold aliases, generated native architecture,
publish metadata and selected dependency/feature guards passed; the graph
contains the generated owner/Admin/ports, Distribution and Modules with
explicit gRPC client/server features and excludes the default server, full
UI hosts and unrelated named owners. The first build exposed an independent
harness linkage defect inherited from the new service's explicit AWS-LC
selection: external harnesses compiling the actual generated service source
must also declare rustls directly. Fixed the shared FBA harness manifest
rather than replacing the real executable or weakening TLS.

The named `postgres_selected_remote_admin_tls_transport` case
**PASS 1/1** with two private PostgreSQL 18.7 databases, generated real
gRPC TLS owner and OpenSSL 3.5.10 ephemeral identities. Missing, empty,
malformed text/DER and oversized explicit CA files rejected composition;
explicit CA plus plaintext rejected even with loopback opt-in. Actual
selected Distribution GraphQL create and mounted native replay retained
the identical owner receipt; native publication and the registered remote
Index reader agreed on the exact locale, title and revision. Foreign
tenant Index lookup did not expose the record. Overwriting the CA file
retained existing Index/Admin channels' original trust; a new composition
with the new, then-untrusted root refused both native/GraphQL writes and
Index reads without an extra owner receipt or event. The actual process
restarted with the replacement CA/leaf. Retired trust refused access,
fresh composition recovered the original UUID publication receipt and
exact Index revision; exactly two owner receipts and one sealed fact
remained. Focused selected manifest/preview tests 2/2 and changed Rust
formatting passed. Final main `63de8306` adds only backup-archive
code/manifest/lock entries, workflow and docs outside this selected
dependency graph. This is selected owner/Index/Admin transport acceptance
with explicit fixture delegation: real external ingress, production PKI,
and the full Index/Search/Outbox relay over TLS are separate gates.

### Selected public Index/Search and acknowledged relay TLS acceptance

Use `--generated-selected-fba-public-tls-projection-api-tests-only --postgres`
to exercise the complete selected remote FBA public projection contract through
the configured private CA, with actual PostgreSQL Index/Search and the generated
owner service. The fixture composes an untrusted host against a live TLS owner:
its GraphQL/mounted reads fail closed, its Outbox relay leaves exactly one
scheduled retry pending, and neither projection is materialized. Correct trust
and owner restart allow the actual scheduled relay to settle both handlers.
Verify encrypted continuation scope, ranked pages, stale revision refusal,
withdrawal, duplicate envelope delivery and allowance revocation. After
replacing the owner CA/leaf, existing host channels must refuse the live
owner despite persistent projections; explicit recomposition recovers the
same current publication view without any additional owner fact or changed
projection rows. The relay is acknowledged in-process delivery with TLS
exact-owner reads, not a TLS broker or production ingress. Record execution
evidence separately.

**Selected public projection TLS evidence, 2026-12-26.** The exact
`cargo xtask module verify-scaffold --generated-selected-fba-public-tls-projection-api-tests-only --postgres`
run exited 0 on disposable source snapshot
`4d73b2561d26e6bbce73fcdfcc11840ac9e6e7ee5a6796d6abb88579861b38b7`
from main `43183b26`. Both scaffold aliases, architecture lint, publish
metadata and selected dependency/feature guards passed; actual Index/Search,
the generated owner/Storefront/ports and acknowledged Outbox were selected
without default host or unrelated owners. The named
`postgres_generated_selected_fba_public_tls_projection_contract` case
**PASS 1/1** with PostgreSQL 18.7, pg_trgm and OpenSSL 3.5.10. Wrong private
CA denied actual live owner reads and persisted one pending relay retry with
zero Index/Search rows. After restarting under valid trust, scheduled retry
settled all four original and two later edit/withdrawal facts; exactly six
facts dispatched, one retry, no stale or duplicate copies on redelivery.
GraphQL and mounted HTTP enforced cursor scope, ranking, owner revision,
withdrawal, tenant/channel boundaries and control-plane grant revocation.
After owner CA/leaf rotation, retired channels refused detail and public
projection reads despite retained rows; only explicit recomposition recovered
current authority with unchanged rows and facts. Scoped preview/manifest
tests passed 3/3; no broad tests. The final main sync `26bf1484` contains
only formatting of selected runtime code, unbuilt tests/docs, and code or
lock/manifest changes in packages absent from the exact resolved graph
(including Blog, Content Orchestration, Test Host, Page Builder and Backup
Archive). The run proves TLS exact owner reads during acknowledged relay
and public API use, not a separately deployed broker, external ingress,
mTLS or production release-host qualification. Total: 32 named executable
runtime contracts.

### Separate broker delivery acceptance

The opt-in `--generated-selected-fba-broker-api-tests-only --postgres`
profile moves the selected remote owner's sealed publication facts through
the real broker-only Outbox relay and a separately running Iggy process to
the actual registered Index/Search module listeners. Admit the route and
persistent consumer group before owner writes. Keep the owner DB (including
source and handler/cursor completion receipts) separate from the host
projection DB. The broker producer checkpoint is not module completion:
stop the actual TLS owner before consumption, require the persistent cursor
and both obligations to remain outstanding without projecting any row or
allowing source retention, then reopen the group after owner recovery.
Exercise a later edit and withdrawal, preserve the tombstone and reject
stale GraphQL/mounted browse and ranked search. After the three durable
completions permit source retention, redeliver the genuine sealed original
envelope through the broker; the cursor advances without resurrecting the
record or duplicating completion evidence. This is isolated external-process
broker acceptance, not production deployment or broker TLS/PKI qualification.
Use explicit disposable PostgreSQL, Iggy socket/credentials and OpenSSL.
`--compile-only` checks the exact harness and graph with no services and
must never report a runtime pass. Select it instead of `--postgres`: the
runtime-only database, broker and TLS prerequisites are not checked or
listed by the compile preview, and its only test command is the named
harness with `--no-run`. Contradictory mode flags fail before any writes
or builds. A dedicated path-scoped PR workflow runs this profile with the same
pinned Iggy and PostgreSQL images as existing RusToK evidence workflows,
without changing kernel or sandbox privileges. Existing workflows remain
unchanged.
**Broker compile-mode regression verification, 2027-01-01.** PR
[#4960](https://github.com/RusTokRs/RusTok/pull/4960): the previous CLI
incorrectly required `--postgres` for compile-only and advertised three
runtime service prerequisites. The corrected `--compile-only` command
exited 0 without fixture credentials, PostgreSQL or Iggy, after compiling
only `broker_transport` with `--no-run`; the selected graph excluded the
default host and unrelated owners. Initial implementation head
`dadddb98cc008673e74370c208d42def985791dd`, snapshot
`20a46b5dfe517d28d87ed45016e662a55d67e34a3bd4afc4ccd78db392d3ac81`.
After synchronizing the changed Channel/locale main `b3432ce8`, the same
isolated compile-only command passed again on
`e66d6736ece30660e7f28b07c1a8c7793d200b9e`, snapshot
`31b017bccab713493056ff0d1afb1854df19d087c036de1599f5013539c2014a`.
Six exact broker/native xtask unit tests and sixteen CLI preview,
refusal and no-services preflight controls passed after the sync. The
preflight control uses an empty executable search path and a deliberately
blocked build target. The actual compile-only result remains compilation
only; no new live Iggy/PostgreSQL runtime evidence or general test suite.

**Restricted local runner, 2026-12-26.** The pinned Iggy 0.10.0 release
binary was extracted and digest-verified from the existing CI image.
Its local startup returned exit 101 because io_uring is prohibited
(`Operation not permitted`). Neither sandbox privileges nor the broker
implementation were changed. The selected manifest/preview assertion
passed 1/1; the actual broker case remains pending on the dedicated
isolated PR runner. Do not count compilation alone as runtime evidence.

**Separate broker runtime evidence, 2026-12-26.** The dedicated
[real broker run 51972088194](https://github.com/RusTokRs/RusTok/actions/runs/51972088194/job/160689069799)
passed the exact `postgres_generated_selected_fba_broker_projection_contract`
case **1/1** on head `cf3e38d8`, source snapshot
`205670aadffd013e6c316fd516377682925c3a63c7fdd0dc092c83c6c10ca419`.
The actual pinned Iggy server 0.10.0, PostgreSQL 16.16, OpenSSL 3.0.13,
selected graph and scaffold architecture passed. The owner outage left
both handler/cursor obligations pending with no projection rows and no
offset advancement; source retention was held until recovery. Three sealed
facts completed, all three sources were then pruned, and redelivery of the
original envelope through actual Iggy advanced the cursor 2→3 without
new completion evidence or resurrecting the tombstone/Search row.
The true separate broker and remote TLS owner are proven; external ingress,
real release-host deployment and broker TLS are not claimed. Total:
33 named executable runtime contracts.

**Separate broker Channel locale increment.** The actual TLS owner has a
French-only published copy. After the broker consumer settles both
obligations, read that same physical Index/Search projection and remote
detail with an English-only, missing, unbound or foreign fixture Channel
language projection. Neither GraphQL nor mounted HTTP may expose the
French record. Re-admit French and require the unchanged public result
without another owner write or message; the exact projection rows, source
count, completion count, acknowledgements and persistent broker offset
must remain unchanged. Preserve the existing interrupted delivery,
withdrawal, retention and duplicate-redelivery assertions. The scoped
Iggy CI profile executes the new contract; service-free compile-only
remains compilation evidence only. Record runtime evidence separately.

**Separate broker Channel locale evidence, 2027-01-02.** PR
[#4970](https://github.com/RusTokRs/RusTok/pull/4970), base `24192ab8`,
code head `0765d88fc5f7c22bc224326d2012f38d7404da26`, source snapshot
`51715e5804f9e47fcf8c690339b84e9880dbea9636188c0bca8e7d05f72d685e`.
The dedicated [real broker run 53268111460](https://github.com/RusTokRs/RusTok/actions/runs/53268111460/job/164962160692)
passed the exact `postgres_generated_selected_fba_broker_projection_contract`
(1/1) on actual Iggy 0.10.0, PostgreSQL 16.16 and OpenSSL 3.0.13.
After real handler/cursor completion, persisted French-only Index/Search
and exact remote detail refused the English-only, absent, unbound and
foreign Channel projections in GraphQL and mounted HTTP. Re-admitting
French restored the same read; exact projection rows, owner source count,
completion count and persistent offset remained unchanged. Existing
outage, recovery, withdrawal, source retention and duplicate redelivery
controls passed. Locally the exact service-free `--compile-only` profile
exited 0 on the identical source snapshot, with no live runtime claim.
Three targeted xtask tests, both CLI previews, scaffold architecture,
publish metadata and dependency/feature graph checks passed. Latest main
remained `24192ab8`. No general tests, production host middleware or broker
TLS deployment were run. This evidence record is documentation only.

### Independent remote release artifact acceptance

Use `--generated-remote-release-api-tests-only --postgres` with a generated
compact owner. Build the actual service-only owner and a separate external
client-only package from its published port with `cargo build --locked
--release`; exclude owner/storage/host crates from the consumer graph and
the client transport feature from the owner's production graph. Stage the
exact named Cargo executable artifacts with byte length and SHA-256, and
verify each copied artifact before spawn. A tampered same-length copy must
be refused. The supervisor alone provisions the disposable owner database:
an actual release service must refuse an unmigrated schema rather than
creating it. Run the real executables from independent fresh deployment
directories with a cleared inherited environment; the consumer never
receives the owner database URL. After create/edit with durable UUID
receipts, redeploy both exact release artifacts to different directories
and rotate CA/leaf and record credential. The retired CA and credential
must refuse writes; fresh trust must return both original receipts and
exact current revision without new records, receipts or Outbox facts.
This is a repeatable independent binary deployment stand, not a claim of a
signed registry package lifecycle, production external network, public
ingress, release orchestrator or real-world PKI. Record actual execution
evidence separately.

**Independent release artifact evidence, 2026-12-26.** The exact
`cargo xtask module verify-scaffold --generated-remote-release-api-tests-only --postgres`
run exited 0 on source snapshot
`7d55dddc0e131e74886d9075689f216bd4ffe5691aabc8cb8194d0637fde0db6`
from synced main `e8ef75ba`, PostgreSQL 18.7 and OpenSSL 3.5.10.
Canonical scaffold previews, architecture lint, package metadata and
independent graphs passed. The initial feature-edge graph check incorrectly
assumed root feature forwarding was printed as a forward edge; the
corrected production normal/build graph reads the actual resolved feature
set, confirming owner `default,grpc-server` only and consumer
`grpc-client` only. Both exact executables were built with Cargo
`--locked --release`:
- Owner 22,670,288 bytes, SHA-256
  `29520d9c01342f23f07fed98080a451039a145d7be3ca94dc0947e68b002b5fa`.
- Independent consumer 5,672,904 bytes, SHA-256
  `8d6a966a2b5e1215f7a295a2345d74e882f9fece0a5e7dab5aa3f3029c2c5405`.

The named `postgres_generated_remote_release_artifact_contract`
**PASS 1/1** verifies same-length tampering refusal, actual owner
unmigrated-schema startup refusal, real fixture provisioning, two distinct
release executable locations per role, cleared inherited environment,
separate client without database credentials, true TLS create/edit and
redeployment under a replacement CA/leaf and credential. The retired CA
and token fail; the new client replays both original UUID receipts
unchanged. Exactly one owner record at revision 2, two completed receipts,
and zero Outbox facts remain. Scoped manifest/preview 1/1 passed;
changed Rust/templates formatted and independent supervisor graph excluded
unrelated owners or default host. **34 named executable runtime contracts**.
A disposable binary deployment stands proven; signed package publication,
production external deployment/ingress and real-world PKI remain separate.

### Independent Cargo source package lifecycle acceptance

Use `--generated-remote-package-api-tests-only --postgres` for the separate
generated compact RecordPort package lifecycle. Materialize workspace-inherited
package/dependency metadata in disposable standalone source copies, including
the actual workspace-patched Fluent crates, RusToK UI locale foundation and
API contract. Build real Cargo `.crate` archives and index checksums in a
private local `file://` Git registry; no registry publishing API or external
publication is used. The installed consumer manifest and lockfile must
contain only registry dependencies, including the exact published RecordPort,
with no source checkout patches, owner, storage, or host graph.

Verify an initial package, an additive patch-version release, a yanked old
version that refuses fresh selection but preserves the existing locked
consumer, explicit patch update, and Cargo's rejection of a tampered archive
whose digest still points to the original bytes. Expose the actual
compile-time RecordPort package version (distinct from owner service version)
in the independent test executable. Both versions must execute the actual
TLS owner over separately deployed binaries: old consumer writes, upgraded
consumer replays both original UUID receipts after owner restarted and
rotated its trust and token, proving compatible contract behavior and no
duplicate data. Record actual execution evidence separately. This is local
Cargo package lifecycle qualification, not signed production registry
publication, RusToK module control-plane installation or external ingress.

**Independent Cargo package evidence, 2026-12-26.** The exact
`cargo xtask module verify-scaffold --generated-remote-package-api-tests-only --postgres`
run exited 0 on disposable source snapshot
`757967b6e42d1d0da453ac91426164cb068d189dc416d0ba750f5fc3b6db976d`
from main `2616ef3b`, PostgreSQL 18.7 and OpenSSL 3.5.10. Both scaffold
aliases, architecture lint and publish metadata passed. Cargo produced
actual `.crate` archives of the two vendored Fluent dependencies,
`rustok-ui-i18n`, `rustok-api` and the generated ports package versions:
- 0.1.0: `1cc2976685f8f99495fda341301aa60c3c71416bbb76d5bb5f0ef1692f440822`
- 0.1.1: `1a7af68dc4704bc1e3e5255f3c389742d49fad68eb9040bbcb4525ce43ae3cf0`
- 0.1.2: expected original checksum
  `447c022750bf0fc7dc5c10c932e367afd516cb6b87868084c9ea9ac265d896e1`;
  deliberately corrupted download rejected by Cargo before use.

The private file registry was the sole source for all five local packages,
including patched Fluent. The installed client graph had only gRPC client
admission, no checkout paths/owner/storage/host. Fresh exact yanked 0.1.0
selection was rejected; the old lockfile and executable remained unchanged.
Explicit update to 0.1.1 produced a different lock and independent binary.
The named `postgres_generated_remote_registry_package_contract`
**PASS 1/1** after correcting a supervisor closure lifetime at compilation.
Actual 0.1.0 client wrote create/edit against real migrated TLS owner; after
owner redeployment and CA/token rotation the 0.1.1 client attested its package
version and replayed both exact original UUID receipts, without added receipts,
records or events. Old trust and token refused writes; one record revision 2,
two completed receipts, zero Outbox facts. Initial scoped registry/manifest/
release preview assertions passed 3/3; the corrected supervisor preview
assertion passed again. File formatting and selected graph checks passed;
no general tests. Final main sync `9a8e71ae` changes backup/restore and
migration execution/recovery (not the identity or owner migrations invoked
by this fixture), docs/workflows, not the generated package or consumer
sources. **35 named executable runtime contracts**. Isolated real Cargo
package lifecycle, not production registry signing/module control-plane
install or an external production deployment.

### Generated native control-plane candidate qualification

Use `--generated-native-control-plane-api-tests-only --postgres` on a
disposable database. The generated FBA backend is a statically selected
native Rust module, not a sandbox payload. Read its real generated package
metadata, translate identity into an unsigned static-promoted declaration
for the metadata-only registry bundle, and exercise the actual governance
owner's request/upload/claim/result receipts for 0.1.0 and 0.1.1. A
request for 0.1.2 carrying 0.1.1 bytes must fail validation. Reject bad
checksum and unauthorized upload, and report the absence of actual
publication evidence rather than synthesizing supply-chain approval. The
owner must refuse publication of these rejected requests. The first actual
PostgreSQL run exposed that the deterministic 68-character request identity
exceeded the historical VARCHAR(64) schema. The forward Modules migration
widens the seven bounded request-identity columns without changing the
request hash or existing receipt identifiers. PostgreSQL requires the four
column-specific owner guards to be transactionally suspended and restored
during the type change; their original definitions and enabled modes must
survive. An empty rollback/reapply succeeded on PostgreSQL 18.7. The actual
enqueue path also exposed an INT4/INT8 mismatch in attempt-number aggregates;
cast the aggregate to BIGINT before applying the checked i32 successor.
The claim query must project JSONB metadata and warnings as TEXT for the
shared row decoder. Select each of the two reviewed cases by its full name
and `--exact`, rather than a prefix that can collect additional tests. The
preview and execution use the same commands; a failed governance case does
not prevent the independent candidate case from reporting its own verdict.
The publication profile likewise executes only its exact reviewed case.
On current main the populated-publication rollback fixture must remove
empty dependent install-grant, bundle-intent and admission ledgers in
reverse order before asserting the specific immutable server signing-intent
and publication migration refusals. An unrelated foreign-key error cannot
count as a successful negative control. Rolling back the enclosing
transaction restores the empty ledgers and preserves the exact receipt and
signing intent.

Exercise the separate native path with real generated source archived into
the private, integrity-checked source CAS and a selected composition manifest.
The portable source copy excludes checkout-local Cargo configuration, which
the source CAS explicitly forbids; the generated package is not modified.
Queue an initial membership proposal and a distinct default-enable proposal
against the same serving base. Read the immutable candidate input and
publish its exact overlay; admit it only under explicit fixture review
authority, then check unauthorized reads and claims, exact replay,
conflicting intake and competing worker lease. The serving base and
registry releases must remain unchanged. A signed native release, verified
deployment and serving activation are intentionally separate, outstanding
qualification steps; registry metadata and admission receipts cannot stand
in for those outcomes.


### Verified native server publication handoff

Use `--generated-native-server-publication-tests-only --postgres` for the
native candidate's next qualification gate. The worker signs a canonical OCI
inventory with the full candidate source/overlay, request/base/target hashes,
worker/lease, reviewed Cargo lock, toolchain, publisher policy, target, Admin
asset digest and ordered executable layer digests. The Modules publication
owner verifies the digest-pinned manifest/config against an independently
configured signature verifier and authorized deployment policy; recheck the
current candidate and live lease at the write boundary, then record one
immutable receipt. Use the actual generated source and real owner transactions
with a local cryptographic fixture signature on a local executable. Do not
label this fixture as a production KMS/Cosign artifact or a commissioned
Core build. Repeat verification, wrong signed binding, invalid signature,
layer mismatch, revoked authority, conflicting receipt, and rollback with
existing evidence must refuse. Signed complete role-bundle admission, SBOM,
provenance, actual Core tests, deployment readiness and serving activation
remain separate gates.


**Executed native server publication evidence, 2026-12-26.** On disposable
PostgreSQL 18.7, the exact named
`postgres_generated_native_server_publication_contract` **PASS 1/1**
(109.71s). The external harness was generated from the merged main
`228b1314` and reused for the single isolated case. Production receipt,
inventory, migration and fixture bytes match the proposed code. The selected
graph excluded full server/admin/storefront and unrelated product/blog/forum/
accounting owners. Source CAS
`sha256:213fcda39b9886d666b1415be42b6c3e178d5f0d3f6ca4644b5a5a250bc1199a`;
fixture OCI manifest
`sha256:e4ae274b4caa0b3805e041288c38e8f12f9e872b50e30b9f44bac161ba2ca625`;
local signature hash
`sha256:09f9492d58b9ab5a6b160a08eeed065616bda0684ca386f192bbcb7578c6ac57`.
One immutable verified publication, repeat cryptographic verification,
rejected signed wrong source/lease/toolchain/layer/signer, stale lease,
authority revoked during verification, duplicate-conflict and direct mutation
refused. Empty migration rollback/reapply passed; rollback with the receipt
refused. Two queued candidates and the original serving composition remained
unchanged. This is a local signature fixture, not production KMS/Cosign
evidence or activation. No general tests or old-format compatibility path.

**Scoped exact-case regression verification, 2027-01-01.** PR
[#4960](https://github.com/RusTokRs/RusTok/pull/4960), base `8031f223`:
`--generated-native-control-plane-api-tests-only --postgres` passed both
exact governance and candidate cases (2/2) on implementation head
`4efed105d4bee10b591b6f872c2d43ab0ade6b4e`, snapshot
`d4066b0dc754d18cc9e106eeb35e0aa44d3ceb1a43d2b9c2ed64037d417656f0`.
The first publication run reproduced PostgreSQL `2BP01` at the populated
rollback fixture because the newer install-grant table references admissions.
After correcting the fixture order and asserting the exact nonempty intent
and receipt migration errors, the unchanged named
`--generated-native-server-publication-tests-only --postgres` case passed
(1/1) on `db9af72127bfa1310b73c38e7ed8c3d79d2819bd`, snapshot
`1e39c0df91a3b1e9c23a987818e3cef9bb7e706aca473e07bce1b8fd82378a0b`.
Both runs exited 0 on private PostgreSQL 17.12; the final database catalog
contained only `postgres`, `template0` and `template1`, and the server was
stopped. The three exact xtask regressions, six CLI preview/refusal controls,
changed-file formatting and fixture syntax rerun passed. The change between
the two tested heads affects only the publication fixture and documentation;
no production migrations, workspace tests, full scaffold matrix or release
activation were run. This evidence record is documentation only.


### Native signature verification of an exact OCI referrer

The native worker signs the canonical domain-separated OCI reference with
Cosign's KMS blob-signing command, publishes its keyed Sigstore bundle as an
immutable OCI referrer, and passes that digest to the publication owner.
The current native format has no version variant or mutable-tag fallback.
The registry reader checks both raw manifest digests, exact subject, canonical
empty config, and a single bounded signature layer. The independently
configured native signature verifier checks the bundle against the policy's
digest-pinned KMS public key and trusted root, exact authority, and explicitly
selected transparency/timestamp policy using actual Cosign. Ordinary module
attestations retain their separate trust boundary. Qualify with the named
`native_signature::tests::native_server_signature_actual_cosign_bundle`
integration under a disposable key and actual digest-pinned Cosign executable;
no production credentials, no broad test run. Complete release admission,
Core role-bundle evidence and activation remain downstream.


**Executed exact-signature evidence, 2026-12-26.** The two selected worker
tests passed: `native_server_signature_actual_cosign_bundle` and
`native_server_signature_inventory_covers_only_verified_server_and_explicit_broker_bytes`.
Both tests were rerun after bounded asynchronous filesystem staging and
policy re-read changes against main `a4358b92`; final sync `0830b083`
contains only unrelated backup/restore workflow, implementation and docs.
Log SHA-256
`96a72b9324a32abfc36e973c1a4fb931c00430aed0e84e27531492229d9df2e4`.
The actual Cosign binary (official release digest
`sha256:51c91de4d1a42872db0067b48518175e8cb08f6c1d53c21bdc8cb1c552f53afe`)
signed and verified the canonical payload under a pinned disposable local
public key and trust root. Fixture artifact
`sha256:94f3028b14725dbd76774f9611dd2be761bd63de2fb3a64210170a8da6031d71`,
signature manifest
`sha256:d612ecf8fe359b1e279e388abdd5d7135a178739ed6daabd01278a217782e87b`
and bundle
`sha256:57baa7eb459cdcb933771af1fafe4a8dbfc1c9e852d4b18831eeecbfa5bb4b3a`.
Exact replay verified; wrong key, forged signature, changed referrer,
different repository/policy, changed pinned public key and stricter log
requirement rejected. Real worker code including the KMS-only signing
boundary compiled; no live KMS credential or registry contacted. The
migration 000356 is an empty receipt ledger, not a data backfill; its
missing mode-none registration (previous CI failure) was corrected and
the targeted backfill-contract validator passed. No general platform tests.


### Native server worker handoff and complete executable proof

The native worker now composes the real candidate-lease and publication
owners through `NativeServerHandoff`. Reserve a private attempt directory,
claim the exact admitted source, keep the lease live through materialization,
compilation and publication, and recheck it before signing and settlement.
Persist the signed OCI artifact and referrer coordinates with the original
publication UUID before the owner call. Replay reuses that exact signed
command under the same live lease, not the build or signer; partial journals,
foreign worker/lease, conflicting requests and authority loss refuse
progression. A renewal may contend with an owner transaction, so the
operation must continue to poll during the bounded renewal.

The Modules owner now requires independently verified ordered layer
descriptors in addition to the raw manifest/config and verified signature.
The production registry adapter hashes each full layer in a bounded stream,
with separate strict metadata and binary-transfer budgets. Missing, short,
oversized, altered or unverified bytes do not establish a publication
receipt. The generated PostgreSQL fixture also independently hashes its
actual local executable and refuses a valid signed inventory without file
proof. This is not evidence of deployed Core or a complete role bundle.
External worker transport/launcher, required Storefront and Core release-test
evidence, SBOM/provenance, full role-bundle admission, deployment and serving
activation remain open. No alternative format or general test suite.

**Executed handoff/byte verification, 2026-12-26.** The exact worker command
`cargo test --locked -p rustok-static-distribution-worker --lib native_server_handoff -- --nocapture`
passed 5/5 (34 filtered), log SHA-256
`a3b9d129bcf06309905522aeeb452fb0cd7eb2b7198ef2e9ed6a9c881130ed9d`.
Tests covered exact durable replay, torn/foreign journals, monotonic owner
renewal, refusal and a real Linux fixed-child cancellation on revoked
authority, and progress during renewal contending for an owner fence. The
separate `cargo test --locked -p rustok-modules --lib native_server_layer_stream -- --nocapture`
passed 1/1 (761 filtered; no other cases executed), log SHA-256
`94609c976271b69866e14dd7452179071e38b2a33764c4b4da9029c9ceb97b3f`.
Exact chunked bytes accepted; altered, short, long, missing and interrupted
streams rejected. Source synchronized to main `4e5bb099`; the incoming
main changes are backup/restore migration execution and docs, not the
selected native worker/Modules code. Final sync `0c2423b3` adds the
backup-only package and migration scope-execution dependency; the generated
PostgreSQL 18.7 profile was started from the earlier `4e5bb099` snapshot
with the changed native fixture. After the first compiled harness was unable to connect to the separately stopped local daemon, the exact generated test was retried with disposable PostgreSQL in the same execution session: **PASS 1/1**, 70.91s, log SHA-256 b178b384dc5758566c403d69645c29e6aa79465420edfad3de805b75dd285263. Missing file proof refused without a receipt; exact artifact reverified, serving unchanged. This requalifies the prior named case (38 historical cases), not a new Core release. No general tests, live KMS or activation.


### Native selected Cargo build evidence and signed referrer

The native worker captures the actual successful fixed Cargo invocation's
bounded JSON compiler stream under the same owned process group and deadline.
A missing root executable, failed or incomplete compiler completion, changed
lock, unsupported source identity, missing reviewed feature or default
feature activation must fail closed. Derive the CycloneDX build-input SBOM
from observed compiler-artifact package IDs joined to the reviewed lock,
rather than describing every workspace lock entry as built; include the
observed features and registry checksums. Retain the private compiler
transcript and bind its digest into SLSA provenance with the server reference,
executable digest, source, overlay, approved lock, toolchain, candidate lease
and actual fixed Cargo arguments. Built package evidence does not attest
runtime linkage or passing tests.

Publish a separate immutable evidence referrer of the exact server, signed
over its own OCI reference by the native KMS-only signing protocol. Persist
evidence and signature coordinates in the same durable native handoff
journal before owner settlement. Independently verify the separate
signature binding, exact referrer subject/config/layer, full bounded payload,
the existing verified server receipt and owner-approved command plan. Neither
the signed evidence nor a valid signature over the server substitutes for
actual Core tests, dependency policy, selected role-set admission or
deployment activation. No fallback to an old journal or custom versioned
contract. Qualify the actual local Cargo fixture with one selected and one
unselected workspace dependency, altered/missing evidence and bounded
process output; no general suite, production registry or production KMS.



**Executed build-evidence qualification, 2026-12-27 (MSK).** Targeted
worker profile `cargo test --locked -p rustok-static-distribution-worker --lib native_build_evidence -- --nocapture`
**PASS 5/5** (36 filtered, no general suite), log SHA-256
`550377dd2bfa4baccf9572553f87bbaf61c9d12a672ab3f3c493efb45fdc5e2c`.
The first compile exposed stale fixture manifests without materialized package
evidence; fixed the local fixtures, not the production gate. Real offline
Cargo compiled the selected fixture dependency and not the unused lock entry.
Exact executable, command, compiler transcript, receipt/plan, SBOM and
provenance bindings accepted; changed subject, shipped file, overlay, command,
signature coordinate, missing components and incomplete compiler output
rejected. Actual bounded child output overflow terminated the process group;
journal replay retained both evidence coordinates.

The selected actual Cosign integration
`native_signature::tests::native_server_signature_actual_cosign_bundle`
**PASS 1/1** after synchronizing main `148fa993` (38 other verifier tests
filtered; no static worker test selected by this exact filter). Log SHA-256
`b2be59b0a694febad41a35185cb7345da1a22ccefb4d04c60a4781ebcfe81c53`.
Official Cosign SHA-256
`51c91de4d1a42872db0067b48518175e8cb08f6c1d53c21bdc8cb1c552f53afe`.
Actual disposable key signed the separate fixture evidence OCI manifest
`sha256:167c6276764d71244110f2bf33b27417b1f5c5ebdd15804e7abc68ed1082fb74`;
signature referrer
`sha256:993c05c79d1a0d13a03603422f85a3071887d0efa57fc3b41e8897bf34bbb0d4`;
bundle
`sha256:25ceb8510afaf210661fcc9dc264828f1c0865a3e39e07a1fd2296a91287948c`.
A real valid signature over the server substituted for the evidence signature
was rejected even with an exact referrer for the evidence. This uses a
synthetic OCI fixture (not a deployed registry), not actual production KMS
or actual Core/Storefront release admission. Doctor 0 new findings.


### Native selected release-test evidence and code-contract role coverage

Before the native publisher may acquire KMS/registry authority, the live
candidate worker runs the exact compiled server's bounded, nonce-challenged
offline startup probe, then the fixed selected Cargo library cases under
the same reviewed manifest, feature roots, target, release profile and lock.
Use Cargo's exact case filters (one libtest invocation, no general workspace
suite). Require precisely every expected success line and one complete
successful summary: zero matches, ignored, extra/duplicate cases, malformed
stdout, timeout, command failure or changed executable/lock/embedded Admin
assets fail closed. The native worker records the actual nonce/probe response,
tested code-contract roles with the executable digest and canonical role-set
digest, exact argv/cases, and bounded successful transcript/digest. Included
Core role cases exercise application/worker/registry host routing and readiness
contracts; embedded Admin and Storefront add actual compiled router surface
checks only if the reviewed feature selection contains them. This is scoped
code-contract coverage and offline process start, not listener readiness,
browser hydration, a production database rehearsal or a deployment topology.

Publish one separate signed test-evidence OCI referrer of the exact native
server, referencing its signature and the already signed build-evidence
coordinates. The journal requires all three artifact/signature pairs and
rejects aliasing; exact replay cannot recreate evidence or sign again.
The independent verifier under current policy checks both evidence
referrers and signatures, rechecks the owner-approved plan and exact server
receipt/role digests, replays the strict transcript grammar, and refuses
missing or substituted evidence. No activation, dependency-policy decision or
complete installable release is implied. The release owner still must record
a separately authorized full role selection and complete independent admission
before installer rollout. The evidence verifier can derive exact digests for an independently selected, canonical covered-role subset; an absent, duplicate or unordered role is refused. This is not an admitted install binding. No old journal compatibility and no general tests.

Executed scoped worker evidence on the selected source against main
`6099701a`: `cargo test --locked -p rustok-static-distribution-worker --lib
native_release_test -- --nocapture` (4 passed, 39 filtered). The disposable
minimal Cargo fixture executed the real release-mode library test process
and compiled-binary nonce probe; omitted, extra, ignored, duplicated and
forged test results and torn journal/replayed evidence were rejected.
Transcript log SHA-256
`84269a54f6b59ddd8a5918af9a51130ce6d55c7f4b5f2dcd619fe9ee79b22ff7`.
This verifies the worker gate, not a qualified production server release or
the real Core/Storefront role bundle. Actual selected platform surface
tests and independent release admission remain separate evidence gates.

### Independent native role-bundle qualification and admission

The Modules release owner now accepts only the candidate/publication IDs and
immutable build/test evidence coordinates. It reads the existing server
publication receipt and reviewed build plan itself, checks the live lease
and source overlay, re-verifies the original server signature and full layer
bytes plus both signed evidence subjects under current trust, and reconstructs
the observed Cargo dependency input set from the verified SBOM. Whitelist
identity is the canonical exact reviewed set (package identity, source,
registry checksum and selected features), pinned to the reviewed source/lock
by host policy; an unreviewed extra/absent/changed input fails. This narrowly
covers observed Cargo inputs, not frontend or broker dependency review.
The current independent authorizer chooses the canonical required deployment
roles and reviewed input-set digest; never accept a worker's proposed
selection or success boolean. Recheck authority, original receipt, candidate
base, exact plan and live lease after external verification.

A sealed owner qualification creates the canonical complete selected role
manifest: server and full shipped inventory, server/build/test signatures
and references, independent policy/reviewer, role set digest, input-set
digest and exact qualification evidence digest. A fourth distinct signed
OCI referrer is required. The separate admission authority is checked before
verification and at settlement; the owner requalifies, checks the exact
signed manifest bytes and all eight distinct immutable coordinates; policy
loss, incomplete role set, substituted signature or stale candidate refuses
admission. The immutable native release admission ledger stores one receipt
per build/publication/idempotency key; replay re-verifies without a new row.
Empty rollback is permitted; history cannot be discarded or rewritten.
This is an admitted deployment candidate, not an installation or active
composition. Production publishing of the complete signed referrer, external
launch/transport, actual selected Core/UI release qualification, and
installer/deployment verification remain open. No synthetic platform pass.

Fresh-main integration also adopts the deployment-pinned repository and
signing mode. The native path requires private-key-only mode before build
and credential acquisition and fixes the Cosign blob command to explicit
empty service signing and trust documents with ambient OIDC disabled,
rather than relying on a default public TUF signing configuration.
The fresh selected worker profile passed 4/4 (39 filtered), log SHA-256
`785cd5dc1e75685b25fdba4f95bba735c9bfc470118414007fe6ac9abee88234`.
A disposable local key with actual pinned Cosign 3.1.7 signed and verified
a fixture blob with these empty Sigstore service documents; only public-key
verification material was present. This is actual CLI behavior, not a live
production KMS or OCI publication. Sign/verify log SHA-256:
`a3fc2b85de42d5f5e10e408baafd395cf6056600ca55f2e8d42ea4e7389ee36c`,
`b680f07e29cddf7e0d407b1c1c25dd59e11081640e66caa9f6078cb560b1e069`.

Executed focused owner qualification/admission tests: Modules 4/4 (762
filtered), including the same owner transaction, actual SQLite and actual
PostgreSQL 18.7 disposable databases and actual Ed25519 signatures over
synthetic fixture documents, exact dependency-set/referrer negatives and
one immutable admission receipt. The independent owner rejects a different
authentic component set, missing/unordered roles, foreign publication,
forbidden actor, aliased/incomplete signed bundle, revoked authority during
verification, stale serving base and conflicting admission. Empty migration
down/up succeeds; admitted history resists mutation and rollback on both
backends. Serving revision/hash remain unchanged. Build-publication signer
command gate 1/1 (36 filtered); no general tests. The combined invocation
selected `native_release_qualification` with `--include-ignored` on the
explicit disposable PostgreSQL instance; the worker package executed zero
matching tests in that invocation (43 filtered; the separate worker run
above executed four). Log SHA-256:
`1862fa58a0ce6d77330ee1714391103f1b0bdb8826a783d5ed52ea69f47d6ef1`.
This is owner transaction and local cryptographic fixture evidence; not a
claim that actual Core/UI release tests, production KMS/registry, or external
deployment were executed.

The focused owner/signer execution used main `5fea8b4c` (worker run
started on the preceding `5d3a8e63`, backup-only delta). Final integration
with fresh main `5b338eb5` adds separate owner module splits, workspace lock
and additive bound-table APIs; no native qualification, publication or
admission code changed from that incoming main diff. The exact selected
locked offline Cargo dependency tree is byte-identical before/after
(SHA-256 `1bb4aff1aeb52d4793a9d5e67f744cef89d6dd6393831b07e308fdeed535a4bf`).
Actual targeted execution is therefore reported against its tested base,
not claimed as re-executed after the final main sync. Doctor and scoped
formatting/diff checks run on the final integration.

### Live native complete-bundle publication handoff

The owner now issues a sealed ephemeral complete-bundle publication permit
only after a distinct publisher action authorization, independent release
qualification, and a current source/receipt/lease/policy fence. Qualification
alone is neither signing authority nor permission to admit. The publication
permit cannot be constructed or deserialized from worker-provided bytes. The
concrete native publisher reads the exact receipt-pinned configuration,
requires the reviewed repository and private-key-only KMS mode, and encodes
only the owner-selected canonical manifest. Before acquiring credentials,
before publishing that manifest as a fourth server-attached OCI referrer,
before KMS signing that exact distinct manifest, before publishing its
signature referrer, and before returning coordinates, recheck the independent
owner publication grant, original receipt/plan/base and live lease plus
credential/deadline fences. Reject an aliased prior server/evidence subject
before signing, and all eight coordinate aliases at settlement. Neither an
already in-flight external action nor an orphaned artifact is an admission.

`NativeServerHandoff::run_release` composes the real server handoff, owner
qualification/publication/admission services, complete-bundle OCI/KMS
producer and same live lease heartbeat. The independent release operation
context supplies no role or policy verdict. A separate create-new fsynced
marker commits the canonical payload digest and exact server/lease/release
context before external signing work. A second create-new fsynced record
stores the exact fourth manifest/signature and original admission command.
After a lost admission response the same attempt reuses the signed intent,
re-verifies the server and independently admits/replays without recompiling,
republishing or resigning. An incomplete marker, torn or orphaned signed
record, foreign identity or digest fails closed and requires reconciliation.
An already recorded release admission prevents acquiring/reusing a new
publication permit, even if the local journal is lost; a durable signed
journal goes directly through exact owner admission replay. The private
attempt directory is the worker's serialization point before admission.
The owner still requalifies, verifies the signed complete bundle, and checks
separate admission permission before an immutable admission receipt. No
installer/activation action occurs. The in-process deployment-host
composition now has a concrete full handoff; the external native worker
transport/launcher and actual production registry/KMS/selected Core/UI and
installer/deployment evidence remain separate gates.

To preserve the previously interrupted real Core/Storefront experiment when
a local executor resets, the path-filtered Native Release Core Storefront
Contract workflow checks out the exact PR head. It resolves the existing
13-required-owner Core fixture with the selected Linux release and embedded
Leptos Storefront topology, extracts the same closed case constants from the
production Rust contract (fails on unknown declaration shape), primes only
the selected library graph without running tests, builds the actual server,
issues the nonce startup probe and runs only the ten exact release library
cases offline. It requires every expected success line, no extra or ignored
case, unchanged binary/manifest/lock, and outputs the unsigned fixture
identity/transcript/probe hashes. It is explicitly not a production
candidate qualification or deployment receipt. A local fixture-only check
selected ten cases, manifest SHA-256
`a2e30061609d070899bf5a6b3e5eef54263e18d4de494621419f8deb1ab36ecf`;
synthetic transcript parser rejected wrong count, ignored, substituted and
missing case lines. The actual reviewed manifest plan resolver selected all
13 required Core modules and precisely `redis-cache,mod-translation,embed-storefront`
on the Linux release target. The workflow retains a running exact-head
verification during continued PR work and skips unrelated synchronize diffs
instead of repeatedly canceling/restarting the same profile. Actual
Core/Storefront execution remains pending CI.

Focused verification: actual SQLite and PostgreSQL 18.7 owner tests 2/2
(764 filtered). A qualification-only actor is denied before evidence I/O;
revoked publication authority during qualification, revocation and changed
policy after permit issuance, stale serving base and already-admitted release
all reject publication. Repeated per-side-effect authority checks do not
re-download evidence. Local signed fixture admission tests still settle one
immutable receipt with separate admission permission. Log SHA-256
`f2d037d6b69c187f1708639f075f20f66c324388594c5bc2d8e186e07893913b`
contains these successful owner results and three originally refused
test-only non-private attempt directories. Corrected the fixtures to mode
0700, without relaxing the production journal gate. Final worker selected
profile 7/7 (43 filtered): replay no new qualification/signing, refused
qualification leaves no marker, incomplete signing is never repeated,
torn/orphaned/foreign or aliased records and every authorization fence
refusal fail closed. Log SHA-256
`6c513d3cbea0bcb39965a5905b1a0ba6d95aa2af7c4b10205a63a79ed7dd5c4b`.
Owner tests were not repeated in the worker-only retest. The worker
sequencing fixture does not contact production registry or KMS. Actual plan
resolver log SHA-256
`faea347cee0ed0ba8e4eee8b7f109d433953d09468bccb6fab9c12ca33c55448`.
The focused run began at main `4fc31cb9` and synced `715dfbbc` (backup-only
changes); no general tests. The separate Core/Storefront CI job is pending.


### Separate native owner/worker transport

The native owner has a separate current mTLS gRPC surface for claim, renewal,
server receipt, complete bundle preparation, bundle authorization recheck,
and admission. Its worker DTO contains only the exact lease, CAS overlay
binding/digest, manifest and fixed execution plan; the receiver independently
checks the manifest hash and plan and compares the bytes of the pinned
overlay before materializing the source. The existing native server build
and release-test runner accept that checked descriptor without manufacturing
an owner-side source/authorization object. No platform actor, policy verdict,
role selection, signing credentials or database access are issued to the
worker over the wire.

On the owner host only, a configured resolver maps the actual authenticated
TLS leaf certificate fingerprint to a worker identity and transactional
authorizer, and resolves the release assignment into the owner-selected
operation context. The wrapper checks that the authorization actually
returns that worker in every transaction before a write. CA trust alone
is not a worker grant. Long owner operations and lease renewals have
independent bounded admission lanes; the channel is cloned per operation
and does not serialize heartbeat behind evidence verification. Requests
and responses are bounded and checked, with no plaintext fallback.

The sealed publication permit stays in the owner process, in a bounded
short-lived ticket cache. A remote ticket is an opaque handle and exact
canonical payload, not a portable permission or a signing credential.
Every recheck verifies the exact assigned operation, peer, ticket and
payload digest against the current owner grant and lease. A host restart
or expired ticket invalidates a recheck; the cache is not a durable signing
reservation. The signing attempt journal remains the worker's independent
fail-closed serialization point. Admission does not trust the ticket as
evidence: it independently re-verifies the signed references and uses the
owner admission permission, allowing exact saved-command replay without
requiring an old ticket. No installer or serving activation is performed.

This introduces the owner-host adapter and remote worker-side client/build
inputs, not yet an independent production worker executable or complete
external signing orchestration. The next step is wiring the remote client
into the lease heartbeat/journal and publication fences in a separate
launcher, with explicit CAS access and actual remote registry/KMS evidence.

Focused execution, 2026-12-27, on fresh main `8c8610b6`:
`cargo test --locked -p rustok-module-build-transport -p rustok-static-distribution-worker --features rustok-module-build-transport/native-owner-host --lib native_owner -- --test-threads=1 --nocapture`
passed transport 2/2 (8 filtered) and worker 1/1 (50 filtered), log SHA-256
`36dcf27bf70955fb979b3f77bcce44bb4bfda3e83d40e5b9ff463bb1df29ab8c`.
Actual mutually authenticated loopback TLS with ephemeral CA/server/two
worker certificates and the production owner services on SQLite verified
claim/replay, distinct certificate and foreign assignment refusal, server
publication/replay, independent signing grant, concurrent lease renewal
while verifier stalled, ticket replay/peer/substitution/revocation fencing,
separate admission grant and exact replay with one durable admission and
unchanged serving revision. The worker-facing admission receipt omits owner
actor/audit context. The wire parser rejects injected authority fields and
oversize payloads; worker materialization rejects a real CAS archive with
a foreign binding and a changed manifest before creating a build workspace.
Signed artifact bytes are local Ed25519 fixtures, not actual compiled
candidate binaries or production registry/KMS execution. No general suite.


### External native worker launcher

`rustok-native-release-worker --config /absolute/launcher.json --config-digest sha256:...`
is now a concrete one-shot worker entry point. The deployment pins the
launcher configuration, job/publisher and optional embedded Admin tools
separately, provisions a private dedicated attempt directory, explicitly
mounts the admitted source/overlay CAS, and sets the mTLS client material
and owner domain. The assigned build, lease request, server publication
and release request UUIDs plus expected worker identity are exact inputs.
The launcher rejects plaintext, a different worker, unpinned config or
injected actor/policy/role fields. The owner remains responsible for policy
and assignment resolution. Neither database settings nor platform actor
context are needed in the external process.

The in-process and gRPC paths use the same server journal, CAS descriptor
materialization, fixed compilation and exact selected release test runner,
lease heartbeat and owner receipt settlement. The native server producer
checks the live lease before credentials and each registry/KMS operation,
not merely at periodic heartbeat; the owner independently authorizes and
verifies the final server publication. The complete-bundle producer shares
one concrete OCI/KMS pipeline, with a host sealed-permit fence in-process
or an authenticated remote ticket recheck before acquiring credentials,
every write/signature and return. The remote worker checks the exact
independently receipted server and lease/worker identities before a signing
attempt. The owner retains the sealed permit; the ticket is not serialized
as an authorization in the worker journal.

There is one current complete-bundle journal format: the immutable
assignment/evidence request, assignment digest, original publication/lease/
worker identity and canonical payload digest, then the signed bundle
references and exact admission request. The in-process caller binds its
audit context digest; the remote worker has only the host-assigned request
identity. No historical journal parser or fallback is included. A lost
admission response replays the same signed intent and re-verifies it on the
owner; an incomplete, foreign or torn signing attempt stops for explicit
reconciliation. Recovery under a live lease uses the same UUIDs, with no
recompilation or repeated signing. The worker prints the authenticated
admission receipt (without owner audit context), and never installs or
activates the candidate.

The launcher and concrete stage orchestration are implemented. A deployment
still needs the trusted owner host's actual peer/assignment resolver and
listener wiring, scoped CAS mount and immutable tool/credential provisions,
then an end-to-end remote fresh build with actual production registry/KMS
and installer/deployment evidence. These are not implied by the worker
entry point or local journal/transport fixtures.

Focused verification, 2026-12-27, tested with fresh main `7f7fedd` (initial
compilation from `27970294`; incoming changes limited to Backup and its
verification documentation/workflow). `cargo build --locked -p
rustok-static-distribution-worker --bin rustok-native-release-worker`
produced the standalone executable, SHA-256
`67bd7652dc61c47eb1169041b488acf8091f9c6cb6e497b7b6be528aaf7bea73`.
The precise worker profile `cargo test --locked -p rustok-static-distribution-worker
--lib -- native_remote native_release_handoff native_server_handoff
native_release_test_handoff --test-threads=2 --nocapture` passed **17/17**
(39 filtered, separate executable test ignored in this invocation).
Log SHA-256 `fbc4f03aac62b1bff9d6cc72cb71405a5c20bdb9cd44a9aa610e1a89b1f56dd2`.
Five newly selected cases cover real loopback mTLS owner-fixture replay after
lost admission response, changed receipt despite valid ticket digest,
incomplete signing refusal, pinned config/HTTPS/actor refusal, and foreign
or prior subject refusal before signing. The existing twelve journal,
heartbeat, cancellation and per-stage publisher fences also passed after
the shared-path changes.

Run the explicitly ignored process profile with the separately built binary:
set `RUSTOK_NATIVE_TEST_EXECUTABLE` to its absolute path and execute
`cargo test --locked -p rustok-static-distribution-worker --lib
native_remote_launcher_process_replays_without_local_build_tools -- --ignored --nocapture`.
**1/1 PASS** (56 filtered), log SHA-256
`fea539601e5b44ad03774a4d3ca94db491a0b28697f498f7df82235c660f5374`.
Two real executable invocations over mTLS with the same pinned launcher
file and seeded durable signed intent: the first loses the fixture's committed
owner response; the second returns the exact admitted bundle with zero
new preparation or signing, even with absent Cargo/Rustc/CAS/publisher files.
Fresh build stages still validate all runtime inputs. This is an actual
separate process and local durable journal + TLS transport witness, with
synthetic signed coordinates and fixture owner, not production signing or
a fresh Core build. Scoped rustfmt/diff and Doctor 0 new findings.

The earlier isolated Core/Storefront release CI run
[52065847708](https://github.com/RusTokRs/RusTok/actions/runs/52065847708)
on exact head `430e8ed9` was cancelled at its 60-minute limit during the
actual server binary compile (library no-run compile had completed). The
nonce probe and ten selected case executions have no verdict. A later
unchanged-profile job skipped the execution step; no pass is transferred.
No broad suite or manual broad rerun was initiated.



### Deployment-owned native owner host

The trusted owner now has a deployable separate
`rustok-native-owner-host` entry point behind the `native-owner-host`
feature. The default worker client does not build this executable or get
the database/verification configuration. It uses a pinned owner config,
explicit mTLS listener settings and one reviewed registry/repository/key
policy with the real strict OCI layer/referrer verifier and digest-pinned
public-key Cosign adapter. Private signing/KMS keys and provider
credentials are not needed by the owner verifier. Registry credentials
(if required) are read-only deployment-owned secret files; anonymous access
must be selected explicitly. No plaintext fallback, automatic migration
or permission provisioning at listener startup. Independent bounded
operation and renewal lanes and bounded tonic framing are retained.

A new owner-only authorization registry holds one current certificate
fingerprint per worker UUID and one immutable assignment per admitted build,
with exact lease-request/publication/release UUIDs, owner-selected audit
context, reviewed signature/role/input policy, database-clock expiry and
distinct lease, server-receipt, qualification, complete-bundle-publication
and admission grants. Existing candidate/publication records imply no
grant; the migration creates empty tables and does not backfill. The
separate trusted operator command `authorize` accepts a digest-pinned
current provisioning operation (register peer, assign, compare-and-set
peer, compare-and-set grants); it never runs from a worker request or on
listener startup. Exact provision replay never reenables withdrawn
permissions or extends an assignment. Peer rotation requires the expected
current binding; assignment identity/policy/expiry cannot be overwritten.
A new independent review requires a new admitted candidate, not a parallel
or legacy contract.

Preliminary leaf-to-worker and release-context resolution is not a grant.
Every actual owner transaction rechecks and holds the current peer then
assignment lock, matching the exact request/context/worker and independent
action grant and owner wall-clock expiry, before the existing serving/source/
lease fences. PostgreSQL row locks serialize concurrent revocation through
settlement; SQLite acquires its writer reservation before the same read.
An already authenticated channel does not survive leaf revocation/rotation
as authority. An issued ticket is rejected after a signing withdrawal or
peer change; a correctly signed existing bundle may still be independently
admitted only with the live expected worker/assignment/qualification and
separate admission grant. A lease grant withdrawal stops all operations.
The immutable receipt, current policy and serving guards remain in force.
The server publication action is independently authorized at the owner
receipt boundary; the existing worker-side live lease checks gate external
server publication stages. This does not imply installation or activation.

The operator must provision real reviewed assignments and TLS/registry trust
scopes in the trusted environment. Actual external fresh candidate
compilation, production OCI/KMS signing and installation/serving change
are distinct pending deployment gates.

Focused verification, 2026-12-27, synchronized fresh main `deda7cbc`
(initial build began at `7f7fedd`, incoming Backup-only diff). The host
binary built with
`cargo build --locked -p rustok-module-build-transport --features native-owner-host --bin rustok-native-owner-host`;
executable SHA-256
`827c2cdcdb0dccd39ca5e50585facb85eb62f4fbf08b81fa9463531b5c691172`.
`cargo test --locked -p rustok-module-build-transport --features native-owner-host --lib native_owner -- --test-threads=1 --nocapture`
passed 3/3 (8 filtered, two explicit fixture profiles ignored in this
invocation), SHA-256 log
`cc2f3ac6055071cabae16506f2f39b0fc43d8b7bfc05faaea7fcc3927e289e7e`.
The real SQLite mTLS owner-registry fixture exercised absent grants,
exact assignment replay, refusal of wrong certificate/request/publication/
release identity, independent permission withdrawal/restoration, exact
ticket invalidation, certificate rotation on existing connections, admission/
replay using the same worker, one immutable admission with unchanged
serving composition, lease revocation, forbidden identity replacement/delete,
empty downgrade/reapply and nonempty rollback refusal.

Explicit disposable PostgreSQL 18.7 profile
`native_owner_registry_real_mtls_current_peer_assignment_and_revocation_postgres -- --ignored --nocapture`
passed **1/1** (12 filtered), with `RUSTOK_NATIVE_OWNER_TEST_POSTGRES`
set to the disposable database. Log SHA-256
`3859ef835ed0e8ab112733f6aaa3fbf760af7523bf9d8c659013079efeffe02d`.
Same actual owner services and signed local fixture; the additionally held
authorization transaction blocked a concurrent grant withdrawal until
commit, after which the exact claim was denied until explicitly restored.
Both real database dialects verified empty migration rollback/reapply and
nonempty rollback refusal. PostgreSQL shut down after the test.

Explicit executable profile
`native_owner_registry_actual_owner_host_process_and_operator_revocation -- --ignored --nocapture`
passed **1/1** (12 filtered), with actual built host, real Cosign v3.0.2
(verified release SHA-256
`46dbdcb5467a3dfec2526923d0b3365e40c8d9dc00ec23d5aca3437449e8cbfd`),
disposable generated public key/trusted root, SQLite and actual separate
operator/serve processes. Set `RUSTOK_NATIVE_OWNER_TEST_EXECUTABLE`,
`RUSTOK_NATIVE_OWNER_TEST_COSIGN`, and
`RUSTOK_NATIVE_OWNER_TEST_COSIGN_DIGEST` explicitly for that fixture.
Log SHA-256
`cc7d7c65b93caba6ce99a887caef5472727bc5609195a695d29a289c2bb28e22`.
Separate administrator processes registered/assigned, real host opened its
mTLS endpoint and served exact claim/renewal; explicit peer revocation
denied renewal on the existing connection, and provisioning replay could
not restore access. Real strict OCI/Cosign verifier is composed at startup
but no external artifact/registry signing or verification is claimed by
this process test. Owner full admission fixture used local synthetic signed
bytes; production credentials, compilation and installation remain pending.
Migration-harness structural check, scoped rustfmt/diff and Doctor 0 new
findings passed. No general suite.


### Durable native server signing intent

The worker must reserve one immutable signing attempt at the publication
owner **before** it can obtain registry/KMS broker credentials. The owner
requires the exact admitted build, current lease and assigned server
publication grant, then pins the unique attempt UUID, approved registry,
repository and policy, and canonical inventory (including actual executable
digests, source/overlay, worker, publisher/toolchain and lockfile). The
current mTLS owner protocol exposes `ReserveServer` and `CheckServer`.
Both confirmations bind the exact intent digest; a check cannot create a
reservation. The owner rechecks the live assignment and lease at each
external publisher boundary while renewal remains independent.

The worker durably writes its attempt UUID before signing. A separate
journal or changed inventory cannot reuse the reservation. Recovery after
signed coordinates are durable submits only the original record command;
an incomplete attempt fails closed. An owner restart retains the immutable
reservation. The final publication owner independently verifies signed
inventory and executable layers, and requires the exact attempt and
reservation in the settlement transaction. Missing, mismatched or settled
reservations refuse new signing; withdrawing the server grant denies
further checks even if renewal remains permitted. Database triggers prohibit
reservation mutation/deletion and reject receipts without matching intent.
The new table starts empty; there is no parallel legacy wire or journal
shape. This gates the trusted worker's orchestrated external actions; it
does not revoke credentials already issued by a provider or cancel an
external operation already in flight.


Focused verification, 2026-12-27, synchronized main `04dff628` (incoming
Backup-only changes). The combined exact transport/worker library profiles
passed **22/22** (3 transport, 19 worker), including the real mTLS SQLite
owner, restart and intent persistence, rival attempt, mismatched inventory,
authority withdrawal, independent renewal, database mutation/rollback
guards, exact signed replay, and a real local broker process whose marker
cannot be touched before owner reservation and recheck. Log SHA-256
`dfbab2802c57f730d0030a9300c75fb7349ec2eb2b9c45bb04245b9cbf9d5d30`.
Explicit PostgreSQL 18.7 fixture **1/1** (same owner contract with real
transactional locking), log
`88689167e17758c3e205493a09cfcf12d138531a9bcc3390b1ec28b897b2d122`.
The actual independently built host/operator **1/1** and worker launcher
**1/1** process profiles passed; logs
`9106cd0f3762b4069660d457b2c391946474778cec775cb514be6586fcc225ed`
and
`f9628dbcaf39299d40ea1f0501930b13c907fe650799f8659551c48bd15814fb`.
The owner process uses the strict real Cosign public-key verifier
composition and denies a check after actual operator grant withdrawal;
the worker process exercises exact signed recovery. No production OCI/KMS
signing, installation or serving activation was exercised. Scoped rustfmt,
migration-harness structural check and Doctor (0 new findings) passed.
No general suite.


### Durable complete native release bundle signing intent

The final complete-role manifest has its own freshly generated attempt UUID,
separate from the server signing attempt and stable release admission ID.
The owner binds it to the exact independently qualified command, reviewed
authority, current receipted server/lease and canonical complete-role
payload digest. The attempt UUID is itself part of the signed manifest and
qualification commitment. A qualification-only operation does not reserve
signing permission. The existing prepare/recheck owner RPCs now require the
durable reservation as well as the independently granted live publication
permission before credential/OCI/KMS stages. The bounded process-local
ticket is only a transport witness; losing or replacing that cache does not
allow a rival attempt. An exact request may reacquire a current ticket
without changing the immutable owner reservation; an already admitted
release cannot reacquire signing permission.

A fresh worker journal uses a new attempt UUID, while a complete signed
journal retains the original exact UUID and admits without preparing or
signing again. An incomplete marker still refuses replay. Separate fresh
directories cannot acquire signing rights for the same build. The owner
independently requalifies the receipt and verifies signed complete-role
bytes, requiring the exact saved attempt, authority and payload before
admission. The immutable database table starts empty and its admission
trigger requires that exact intent; no old wire/manifest/journal format
or automatic backfill exists. Empty rollback/reapply is allowed; nonempty
intent history cannot be erased. These gates constrain the trusted
orchestration, not credentials already issued or in-flight external I/O;
neither a successful reservation nor admission installs or activates
the artifact.


Focused verification, 2026-12-27, synchronized main `24c87420` (incoming
Backup-only changes, initial compile from `04dff628`). Actual transport
and worker library profiles **23/23 PASS** (3 + 20); log SHA-256
`d296a3b3efcf1a06315eb9fbec411191bcb3026e9d01b74aa5a9ab7605e2eeb9`.
The actual SQLite owner refuses a locally signed complete manifest without
reservation even through raw admission insertion; mTLS owner-registry
restart loses its original ticket but retains the immutable attempt,
rejects a rival UUID, permits only the same requalified payload and blocks
altered admission, mutation/delete/replace and nonempty rollback. The
separate worker remote fixture tests two fresh directories and proves the
rival cannot enter its publisher; exact signed journal recovery never
prepares anew. Actual PostgreSQL 18.7 owner-registry profile **1/1 PASS**,
log `e61c16e4facd6be25a7196d172da6c98430caf4c4a653d3419a5f6141785787d`;
same durable owner restart, mutation/truncate refusal, rollback/reapply,
independent grant and unchanged serving. Both standalone binaries built;
actual owner/operator process **1/1 PASS**, log
`63b15315bf3fe77a889532b5b75dceee921090ae556ff7ce05ffe8f3f16e3c10`,
actual worker launcher signed recovery **1/1 PASS**, log
`ebb555ff18e14ad1b36170c6ff4bb786998da6d3c19e182b62db284d11580f5a`.
The owner process uses pinned real Cosign v3.0.2 public-key verifier
composition; no external OCI/KMS signing was executed. Exact generated
publication code only needed rollback ordering for the new empty ledger;
this increment does not claim a second generated profile run. Scoped
rustfmt/diff, migration structural check and Doctor (0 findings) passed.
No general suite or serving activation.

### Independent native release installation preflight

A fully signed and admitted native role bundle is a candidate, not authority
to install it. The trusted deployment operator explicitly approves one
installation request with a distinct platform command/idempotency UUID,
actor, target UUID, exact admitted build/admission and signed payload digest,
reviewed authority and database-clock expiry. The new current owner grant
ledger is empty by default; neither worker lease nor candidate admission
provisions installation permission. Exact approval replay cannot re-enable
a revoked grant. Withdrawal locks the current grant and is irreversible
for that reviewed request.

The owner-owned `NativeReleaseInstallService::prepare` resolves the actual
immutable admission and bundle intent, source/serving base, historic server
lease identity and current independent installation review; it intentionally
does not require a builder to keep a lease live after completed admission.
Source and all four signed OCI subjects (server, build evidence, test
evidence, complete-role bundle) are independently verified, including full
ordered executable layer hashes, role selection, dependency policy and
exact canonical payload. The same owner-clock deadline and bounded live
grant monitor used by the later transfer and process-only checks now cover
source and signed-evidence preflight itself, before a sealed selection exists.
No owner transaction is held across external I/O, and a stalled verifier
cannot delay withdrawal or expiry. The owner reacquires the target-bound
grant and stored coordinates after external I/O to refuse revoked, expired
or changed inputs. Only the sealed selection is a proof; `check_current` fences each
later consumer action. A JSON description cannot reconstruct the proof.

The trusted host binary uses the existing operator `authorize` entry point
with `approve_install` / `revoke_install`, and a separately pinned
`prepare-install` configuration referencing the existing strict public-key
OCI/Cosign trust configuration and exact request. No worker RPC builds
this selection or writes grants. This is a read-only installation
preflight/descriptor for the existing installer adapter, not a migration/seed,
role rollout, health observation or serving activation. Native executable digests must not be
misrepresented as container-image digests in the existing distribution
installer. No additional installer state machine or historical contract
is introduced.


Focused verification, 2026-12-27, synchronized main `73f3e978`
(initial test compile from `24c87420`, incoming Backup-only diff).
The exact native owner library profile **3/3 PASS**, actual mTLS/SQLite
qualification and installation owner, log SHA-256
`2b31f43c0026bc6bb3ab7b7e272fcce327bde39bef69ac18f004adf7b6227668`.
Real PostgreSQL 18.7 owner registry **1/1 PASS**, log
`8c41b213a48b758c011dc28edba4628cf6b344e7cabb5a2cd2bdefd57501b378`.
Both dialects exercised explicit install permission after builder grant
withdrawal, rejection of absent/expired grant, wrong actor/target/digest/
review, substituted executable bytes, exact restart/reverification, revoked
authorization during external verification, refusal of regrant and database
mutation/replace/delete/truncate, empty rollback/reapply and nonempty refusal.
One actual admitted bundle and unchanged serving composition remain. The
separate built owner executable SHA-256
`3c3d3c059f0300967cae031d9006dc0c8b9546d38bff3a1deeca781a1b9ae0df`
passed explicit host/operator process **1/1**, log
`038bc64ee1d513821df596482dfff5ff698a9587717877a7b4a4f9dfc3baf41c`:
real pinned Cosign v3.0.2 public-key verifier, actual CLI refusing
`approve_install` without admission and `prepare-install` without grant,
before any external artifact request. Positive preflight uses the local
cryptographically signed fixture, not production registry or KMS.
Scoped rustfmt/diff, migration structural contract, Doctor (0 new findings)
passed. Only exact owner profiles were run; no broad suite, no worker or
generated test rerun (generated rollback order updated for the empty ledger).

## Module authoring sequence

1. In parallel with isolation, close applicable [registration and consumer
   gates](#public-contract-migration) for one generated localized record.
   Run in a disposable checkout without hand edits. Generate tests and
   documentation from the selected capabilities once the
   [shared recipe](../../crates/utils/rustok-test-utils/docs/implementation-plan.md#mounted-consumer-tests)
   passes in two owners. Measure hand edits and time to first passing test.
2. Summarize capabilities, storage, dependencies, transports, clients,
   checks and files before the existing diff. Feed optional interactive
   answers and unattended input into the same validated plan. Compare
   both aliases, invalid combinations and reproducibility before apply.
3. For existing owners, begin with a read-only comparison against current
   conventions. Propose additive changes only for identifiable generated
   sections. Show conflicts and refuse ambiguous, stale or overlapping edits
   before writing. Prove preservation of handwritten code, interruption
   recovery and an empty repeat diff. Never regenerate over an owner.

## Module settings

Follow the [settings rollout](../../docs/architecture/settings.md#delivery-order-and-acceptance-gates)
and [library plan](../../crates/libs/rustok-settings/docs/implementation-plan.md).
Generate settings declarations for native modules with a consumer.
`rustok-settings` is a foundation package and has no module scaffold,
Core registration, runtime feature or standalone service.

The [current fixture](../src/scaffold/persistence/tests/settings.rs.in) uses
`rustok-settings` for normalization and Modules for revision checks and replay. The
[generated reader](../src/scaffold/persistence/settings.rs.in) and
[Admin gateway](../src/scaffold/fba/admin_gateway.rs.in) consume a shared
static reader. The [page list](../src/scaffold/ui.rs) already supplies
Settings and record settings routes. Keep the Modules lifecycle transaction
as the writer for native settings.

- [ ] During library extraction update imports, schema parsing and fixtures
  with the shared implementation. Keep the same persistence behavior.
  Compare the generated schema with the compiled distribution and both
  installers. Reject unknown keys and unavailable schema evidence.
  Scaffold now writes one native registration with the package declaration.
  The compiled installer schema and composition digest use that evidence,
  including a declaration with an empty settings schema.
- [ ] Generate settings declarations only for a selected profile with
  declared fields and a real consumer. Use the same validated inputs for
  both command aliases. Reuse Modules for revisions, receipts and events,
  and register the native module once through existing composition.
- [ ] Verify that generated page size and public discovery use the existing
  scoped reader. Exercise enablement and effective policy on cold and warm
  reads, denial, withdrawal and isolation in local and supported independent
  profiles. Reuse the local binding on the embedded path.
- [ ] Project approved placement metadata to both Admin hosts. Cover a
  General Settings contribution, an owner submenu and no UI. Emit localized
  labels, permissions, routes, form validation and transport tests together.
  Avoid duplicate contextual links and hidden unauthorized direct routes.
  Emit no table, dependency or UI for an owner without settings.
- [ ] Rehearse preview, apply, lint, validation and interrupted recovery in
  disposable checkouts. Assert no unexpected edits outside the diff. Run
  `cargo test -p xtask --bin xtask scaffold` and scoped generated-owner tests.
  Prove a save changes the list or discovery result, replay is stable,
  stale saves conflict, disable retains values and a second tenant is
  unchanged. Record PostgreSQL, SQLite, both browser and transport evidence
  separately under the [existing verification gates](#verification-and-evidence).

## Current implementation and review findings


### Target-bound native executable cache staging

The trusted `stage-install` operator action reuses the exact pinned installation
request, strict OCI/Cosign verifier and sealed selection. It requires an existing
committed instance marker matching the target UUID. For each signed inventory
file it checks the independent grant and serving base, reuses only a rehashed
exact cache entry or streams the pinned OCI blob into a private non-executable
pending file. Length, size limit and SHA-256 must match; no new cache entry is
published until all downloads verify. Every live transfer is now bounded by
the independently approved database-clock deadline and the same bounded
grant-withdrawal monitor used by the offline process probe. An unresponsive
registry cannot continue a download after the owner detects withdrawal or
expiry; the private staging guard drops without publishing. The owner
rechecks authority before each publication and before returning. Atomic no-replace publication converges on
an exact existing cache entry, rejects unexpected bytes/links, and never
replaces them. On interruption, unfinished private bytes are not cache hits.
The existing node-local role materializer remains the only role staging path.
No worker RPC, serving state, new lifecycle, migration/seed or process launch
is introduced. An immutable cache entry is never an installation grant.

Focused verification on 2026-12-27: runtime staging **2/2 PASS**
(`6d9d402879e4c227663d7cd721cac748734ce93d71c74d530d4fa9b78de8959d`),
including short, oversized and substituted input, exact atomic replay, managed
links and marker mismatch, invalid cache refusal and the existing role
materializer consuming the digest cache entry. Actual owner/mTLS SQLite and
real disposable PostgreSQL 16.16 **2/2 PASS**
(`6688745082b7122a4f8174e380b273c55c2feedd228eb63f9951d95f4a5afc01`,
`0cbb3d94186dfa926584c19f0b3dc041f6887996751a8249d9563bc36ecd95fe`):
local Ed25519 signed fixture server and Iggy companion bytes, exact cache
replay, wrong target, second-layer substitution with neither new file
published, grant revocation during transfer and refusal to regrant. Existing
mTLS claim/publication/admission contract **1/1 PASS**. Concrete host executable
and real pinned public-key Cosign 3.0.2 process test **1/1 PASS**
(`b94a286235552890d0726b6d992610fea83d5ef484adf0a1f1195aaed159603b`),
including `stage-install` refused without a grant. Positive materialization
uses the signed local fixture reader, not a production OCI registry or KMS;
no serving activation has been proved. Native checks ran from main
`461dccd2` plus the current PR; fresh-main Backup changes do not overlap the
native owners. No general suite was run.



### Exact local native role preparation

After staging, the trusted `materialize-install` action reuses the pinned
installation request, current sealed selection and target UUID. It rejects
missing/corrupt signed server or companion cache entries before creating a
role. The owner derives every role request only from the signed selected
role set: canonical signed payload digest for the existing local bundle
namespace, installation idempotency UUID for the operation journal, and the
exact reviewed executable digest. It invokes the existing `materialize_role`
primitive with the exact role; there is no alternate role layout or new
journal. Owner authority is checked around each blocking copy and every exact
role artifact and operation journal is independently reread (64 KiB receipt bound) before returning
the aggregate local receipts. A rejected or interrupted operation may leave
inert immutable bytes, never a serving or installation credential. A valid
replay converges without rewriting existing evidence; tampered role/journal
or unselected role cannot be reported as prepared.

This establishes actual local role preparation from the native owner grant;
it does not register a `ModuleStaticDistributionRelease`, launch a rollout,
observe health, seed/migrate the target, or activate serving. Existing rollout
admission still owns those transitions. The OCI manifest digest is never
used as the executable or local bundle payload identity.

Focused verification, 2026-12-27: runtime cache and journal **2/2 PASS**
(`6d9d402879e4c227663d7cd721cac748734ce93d71c74d530d4fa9b78de8959d`),
including exact read-only journal verification, missing/foreign/oversized
journal refusal without creation, role byte tamper refusal and cache replay.
Actual owner/mTLS SQLite and disposable PostgreSQL 16.16 **2/2 PASS**
(`59b4b555e1713765c255526012650c9d65f5ad79b51d57ce044d24369ea9bfea`,
`102c51777811028e70f0c7132cc58ff6c2ceb456b4bde12b8843267efc97aff1`):
three reviewed roles Api/Worker/Registry prepared from the exact signed
fixture server bytes; unselected Monolith/Admin are absent, optional Iggy
cache integrity required, exact restart replay, journal substitution refusal,
wrong target, missing cache and revoked grant denied. Existing one-layer
mTLS owner **1/1 PASS**. Real built owner binary and checksum-verified Cosign
3.0.2 process fixture **1/1 PASS**
(`220506b28a4f8d3d763f9125cfa6d44d1b9e7248de553b4c6dcf5a7d891179a6`):
`materialize-install` without independent grant refuses before registry I/O
and creates no role path. Binary SHA-256
`6c6e8d2ca0d7ebd155bb5885bcca5789b9cebf2f546267c4ad698342de72f452`.
Native checks use the reviewed local signed fixture, not production OCI,
KMS, actual process activation or a distribution rollout. Targeted tests only.


### Target-bound offline native startup observation

The explicit trusted `probe-install` operation consumes the same pinned
installation configuration, sealed independent target grant and already
materialized role set. It does not derive authority from serialized receipts.
Every selected role and companion is rehashed and each exact operation
journal is checked before any executable starts. Because the reviewed
current roles share one identical server binary, one private verified
snapshot is sufficient for the process-only observation, not for per-role
service readiness. The runtime and node-agent now share one bounded,
nonce-bound offline startup verifier and owned-child cleanup implementation.
The owner compares the observed composition revision/hash with the
independently reverified signed release-test document, rather than merely
validating their syntax. It bounds the child with a conservative monotonic
deadline derived from the owner database clock, polls the live grant
during observation, and checks the exact target, files, journals and grant
again after confirmed child settlement. A grant withdrawal, tampered
journal, changed composition or failed/uncertain cleanup cannot yield a
successful response.

This step only observes a trusted candidate's offline execution, using an
operations-account-owned private directory and a cleared environment. It
does not prove application startup/readiness or role binding, perform
migration/seed, register a distribution release, mutate rollout or serving
state, or authorize workers or ingress. The existing distribution owner
still owns those transitions.

Focused verification, 2026-12-27: shared runtime actual child test **1/1
PASS**, including matching/mismatched nonce, cancellation and confirmed
private snapshot cleanup (`08c0dfc16d25fefca5e9e0841c5c7ebe0ea5cbe1c36fe239b66171e026886ba9`).
The actual mTLS owner using locally signed executable fixture on SQLite and
disposable PostgreSQL 16.16 **2/2 PASS**
(`0cb4b1beef2007a10cc5398462e4d87a1030825527ddeab99b4d17f01ebb86e5`,
`adac5128ee8a51e8ac761adf56f29593e2767f3044140f5fa9ba5c26a826ea48`):
matching signed composition, all selected role journals, wrong target
and tampered journal refusal, actual child witnessed before independent
grant withdrawal, forced settlement and no leftover private snapshot.
A separately signed inconsistent composition fixture **1/1 PASS**
(`7878d8a242cd94f97b6b4573eab2a559db62c460c9dc2963b867ad8525ce92ab`):
valid signature and challenge response alone cannot admit the different
composition. Prior one-layer mTLS **1/1 PASS**
(`d88caed577cdfe7450a9d044ecf90776ecbb9ddcb3ffe67d8ce219acb0037bab`).
Actual compiled owner CLI and pinned real Cosign 3.0.2 **1/1 PASS**
(`e7853ac7432c840b8adc6a6d6eee13e08a65d70001880cd6f016d79798332c22`);
`probe-install` without independent grant refuses before registry I/O or
role creation. Executable SHA-256
`316dd7c4769a133d4ce51f704be94fc16b74ece9fd291b82d167ad63ef8eabe5`.
The successful process was a small reviewed synthetic executable fixture,
not a production Core server or KMS/OCI deployment. Targeted checks only.

Shared node-agent adapter targeted startup-probe cases **3/3 PASS**,
with the separately built actual Core binary case explicitly ignored (not
a pass), log SHA-256 `cccdacaaaea56df9ffc5fbad9e5ad12d1ad8c57a3da404d68b15ab482811d365`. Both consumers use the same
owned-child runner. Total nine executed targeted cases, zero failures.

### Complete local native release preparation

The explicit trusted `prepare-local-install` action takes the same pinned
operator configuration and exact existing instance marker. It obtains one
sealed independently reviewed selection and composes the current cache stage,
role materializer and offline probe, in that order. The sole descriptive
aggregate returns the binding, existing role receipts and fresh process-only
observation only after every selected role, companion and journal has been
verified again and the live grant checked after child settlement. The
operation adds neither a second journal nor another release format. Failed
or interrupted preparation returns no aggregate, and exact replay converges
on the existing inert immutable cache and journals with a fresh probe nonce.
Unsupported probe platforms refuse before local writes. This is an actual
local preparation entrypoint, not migration/seed, application health,
distribution rollout or serving activation; those remain separate gates.

Focused verification, 2026-12-28: actual signed local fixture and independent
owner with SQLite and disposable PostgreSQL 17.12 **2/2 PASS**, log SHA-256
`a4dcc00bd4ed4941f64987d767cc568ea73ef8603efce3e92bce0e436ef6f6ab` and
`43320089bcf70c56f21a3253d6b95e578a08169148397490697f667b2c603251`.
Both started from a clean exact target, refused second-layer substitution
without publishing either cache or creating roles, prepared the signed role
set, and repeated after re-verification using the same operation journals
and fresh child nonce. Foreign/revoked grant refused; serving composition
unchanged. Actual separately signed inconsistent composition **1/1 PASS**
(`49793254b8edb524506a8280f7f04da6cc2dd05f457e5cfee40d66d95ca2df07`):
valid cache and role copies cannot yield an aggregate after incorrect
process composition. Actual built owner CLI with checksum-pinned real
Cosign 3.0.2 **1/1 PASS**
(`4486c5c857a0fc29dbf12ef31a88448e182b6ec68f1aaade4f9a35629322dabb`):
`prepare-local-install` without independent grant refused before any role or
cache write; binary SHA-256
`443440eb476787bdbebfcecb25375e578ca392bddf1c019d53bf12df81cebfe7`.
Positive chain uses the actual owner, runtime materializer and local signed
fixture executable. Production registry/KMS, live application health and
serving activation are not demonstrated. Targeted tests only; a direct
PostgreSQL test binary initially omitted the repository's 8 MiB
`RUST_MIN_STACK`, then passed on a fresh database with the configured value.

### Native preparation to existing signed bootstrap handoff

The current `prepare-local-install` aggregate projects actual reverified
bundle and role coordinates into the existing
`ModuleStaticDistributionBuildEvidence` schema. Its root uses the immutable
OCI bundle manifest digest (as the static publisher does), distinct from
the native local payload digest and executable digests. Both existing SBOM
and provenance field pairs refer to the one signed combined build-evidence
artifact; no fictitious standalone references are made. The independent
supervisor may use that evidence to construct its existing signed bootstrap
receipt, with its own distribution IDs, promotion items and migration/data
review. The native owner does not construct or sign those facts.

The explicit trusted `verify-bootstrap-install` action consumes the existing
installer receipt path and independently provisioned public key. It checks
the actual existing bootstrap signature and DB-clock validity, exact
reference/role set, source, toolchain, target and signed host composition
against the already independently admitted native selection. It re-observes
the prepared target with the existing offline probe and fences both the
receipt and live installation grant again. It returns only the existing
receipt digest; neither the bootstrap ledger nor the serving state is
mutated. Migration and data identity are still owned and verified by the
existing installer/supervisor. No production deployment or readiness is
claimed.

Focused verification, 2026-12-28: real native owner and existing independent
Ed25519-signed bootstrap receipt on SQLite and disposable PostgreSQL 17.12
**2/2 PASS**, log SHA-256
`7f50ed2eeafa0d24622c5a56483b6ccd3c2b13d8b99dd21c76ae547579b66886` and
`a2ba828a5a5afed3ebf627342be9d2217e027dcc0a2f633026cd0e5642dfec48`.
Both verify the actual prepared exact target and independently signed
receipt, deny valid signatures on substituted payload root, evidence and
host composition, wrong signer/target, and expiry during the offline
probe. The local cryptographic fixture now signs OCI-shaped manifests
that bind and rehash their exact payload layers: receipt root and payload
digests are distinct. Actual separate mismatch/qualification heartbeat
**2/2 PASS**
(`54748bc25f3b16927f0234d147f62bbab1099f203ff5a1bf501aafb165c9c94c`,
`23cf062184b7681f94221fc026087a7f097f673745fbfd39cdaf4fa9252541d8`).
Actual built owner CLI with pinned real Cosign 3.0.2 **1/1 PASS**
(`e952534962143892117935bad205fcb83715c3f6cfe9b3ca05d33c5775598c14`),
binary SHA-256 `f50317bf03f13a8ee35f86422f1eab61870061edcbe84e1147dfe15a8afae1f3`:
the new command refuses absent independent grant without cache/role
creation. The positive test uses local signed fixture bytes, verifies the
existing signature contract, and does not import the distribution ledger
or validate real migration/recovery evidence. Targeted checks only.

### Readback from the existing imported bootstrap ledger

The explicit trusted `verify-imported-bootstrap-install` action additionally
connects to the independently provisioned target owner database. It requires
the existing installer to have imported the exact signed first-install
receipt under the instance UUID actor. The static bootstrap owner reuses its
current release binding resolver and exact immutable import-replay
comparison of build, release, admission, actor and stored receipt digest;
it verifies the independent receipt signature/time and resolves the actual
existing `ModuleStaticDistributionInstallBinding`. The native owner reads
the binding before and after a fresh offline probe, compares the observations
and checks the live target-bound installation grant again. An unimported
receipt or newly signed different receipt with coincident IDs and artifact
digests is not evidence of installation. No new ledger, record import,
migration/seed, rollout, application-health or activation is performed by
this read-only handoff. The existing installer still independently
authorizes and executes those transitions.

Focused verification, 2026-12-28: actual local signed fixture with the
existing bootstrap owner writer and real static-distribution migrations,
SQLite and disposable PostgreSQL 17.12 **2/2 PASS**, log SHA-256
`1de7953d63bda69d4f49e2c6ce46c9650dbf6d0af187b1fd6da24c426eae5d7f` and
`30469123241900fa5bf633bb752d3c4cebf0a83b9eba12b27f028a3dd9978474`.
Both refuse signed-but-unimported evidence, import through the existing
owner under the instance UUID, resolve exactly the normal owner binding,
refuse a foreign actor and a differently signed receipt with identical
native artifact coordinates, and observe no serving activation. Actual
signed-composition mismatch and mTLS qualification/heartbeat **2/2 PASS**
(`a42e48df677e3cc02722fe2d947bbf1871ce215ccddde553acf5766ff8580d17`,
`427cd6cecfcc87ed5a13bc13dff691a15d7200f252aea5968e9158156352c7c6`).
The test invokes real owner import only on disposable databases; there is
no new writer, actual production deployment, migration or readiness claim.

### Fresh-install admission through the existing installer executor

The existing CLI and server HTTP adapters now use the same install-apply
executor to authenticate the independent signed bootstrap receipt before
any target mutation, and again after the separately verified preparation
before the first layout/database write. The existing single import remains
the only writer. Its acknowledgement must match the signed plan before the
remaining schema is applied. After that schema, the actual static
distribution owner resolves the current imported binding (exact signed
receipt digest, admitting instance, complete immutable role/bundle
coordinates); the existing preflight receipt records this descriptive
binding. Before submitting the existing rollout, the executor re-reads the
same owner through the same port. A missing, expired, replaced or different
receipt prevents seed/rollout at the corresponding boundary; mutations that
have already occurred require recovery rather than a success or clean
restart. Already admitted owner-ledger plans have no bootstrap import or
readback; their existing separate admission/rollout checks remain unchanged.

Target verification covers the installer state machine (including no target
mutation on missing key, invalid/expired signature or expiry during staging,
no remaining schema after a missing import acknowledgement, and refusal of
missing/changed readback) and the PostgreSQL owner adapter's real signed
receipt import/readback across schema completion. Actual scoped executor
**14/14 PASS** (3.19s,
`77e71220b4d4243cdc61042b3639523edc78fd00e7a66f3eb0fa956a2a6bd302`);
actual PostgreSQL 17.12 signed base-distribution owner test **1/1 PASS**
(7.48s, `8347a4faf2653a8a7e5798b3fb14e2d7044a048312b4dac68fdcdb02eebb5712`).
The latter applied actual owner and remaining Core migrations, confirmed
the exact binding before/after schema and refused unimported acknowledgement,
wrong actor, wrong receipt digest, missing key and missing acknowledgement.
Build transcript `b1885f5a5691e63de56f191d63a49541b9bba15f95c7de978a90a0ea8f1a34ec`.
No new deployment writer, production KMS or live serving activation is claimed.

### Prepared Core's actual native image before schema and rollout

The existing signed Core preparation provider now runs the exact staged
monolith in the shared runtime's isolated, credential-free startup probe
before target reservation and again before rollout. The pre-layout snapshot
uses the same private digest-verified image creation and owned process
supervisor as materialized roles, without inventing a materialization
journal or deployment state before the instance layout exists. The signed
topology fixes expected linked composition, and the actual child must return
the fresh challenge and exact identity. The independent preparation expiry
bounds observation and child settlement precedes acceptance; confirmation
before owner schema rehashes the staged monolith and retained recovery
archive, as does rollout. Actual scoped prepared Core PostgreSQL 17.12
profile **1/1 PASS** (9.65s,
`e3fd36116c3dc6ed2d8231668369d2f63b79a1b477e441e6ed107db24009c81a`),
using the built real mTLS artifact controller (SHA-256
`5d031b71b65a6cf67b1d90f390f9fd629beb0bf76b5c682c0f059737513f3330`),
real dump/restore rehearsal and a process-only signed executable fixture.
A separately signed contradictory composition was refused; an actual
hung child was killed and reaped after supervisor expiry, no instance
layout or owner schema was created, tampered bytes were refused before
migration and rollout, independent DB target denial and exclusive
reservation held, and the actual owner submitted only one Preparing
rollout with no observed serving. Shared native runtime tests **2/2 PASS**
(0.11s, `6a11816e65c2274083bb74214c1ec730b43ab5126cd210a0e8b0b122e216aae1`)
including source replacement after private snapshot, symlink refusal,
exact challenge and confirmed cancellation. This is not a production Core
executable or readiness claim.

The bounded Prepared Core case now also accepts the genuine linked monolith
through the existing `RUSTOK_NATIVE_STARTUP_PROBE_TEST_BINARY` selector,
without selecting the stock CLI/serving pilot. It copies the image to private
staging before deliberate tampering; the original artifact remains unchanged.
The existing PostgreSQL owner must retain one Preparing monolith assignment
with precisely that artifact digest, no health evidence and no observed
serving. This is the same provider and owner path, not a second deployment
writer.

Actual Linux x86_64 Core development build from locked source on base
`34c0707a2447a2590c549d9efc3a89d9b57a2918`, with
`modules.browser-smoke.toml` (SHA-256
`cc3f6ffc86308f9f620410939a8a497ccdbf96417f9e223450f26e45e3e81590`),
`cargo build --locked -p rustok-server --bin rustok-server
--no-default-features --features redis-cache,mod-translation`:
386 MiB ELF SHA-256
`8ae082b6db1ffc8357cbb66f9425444121be6cc48d8ae7f7f0d8c5b631e5fd87`;
locked build transcript
`d9567ab80a3c9985cb45ea2318d068a5c180633eabc0188be725f04b71ac62b8`.
Actual credential-free nonce probe returned `rustok-distribution@0.1.0`
and composition SHA-256
`fe4ea9affe216d375b05ef8464eab2b84a70e8651ed662a88f3671edf9138c7c`.
The exact Prepared Core PostgreSQL 17.12 case ran against this image and an
independently built mTLS controller (SHA-256
`f88d4c600a1a734b4b49920721064c6d8a30ed53cb7a71d26b702fe3dfa15a13`),
**1/1 PASS** (31.99s, runtime log SHA-256
`99ce47cf8c36cee73e292cd59d5153ce0f51d8ad14974b6fb63efdb36f37db69`).
This includes the actual native identity at both preparation and rollout,
wrong signed composition and target rejection, expiry settlement, recovery
archive rehearsal, tamper rejection, exclusive reservation, exact assignment
digest and no second rollout. The original Core file hash was rechecked
after the run. Only Preparing is proven: this is not an optimized release
artifact, production admission, actual serving activation or a production
KMS/OCI deployment. The full stock CLI/native-agent serving pilot remains
separate. The subsequent main refresh `59332deb79af09937113cffb1c53a9aa70278eea`
changed only unrelated documentation.

### Prepared Core hands its verified image to the independent native agent

The actual Prepared Core provider now bridges the signed staged artifact and
the canonical deployment cache consumed by the native role agent, rather
than relying on a separate fixture/operator copy. After the shared executor
has committed the exact signed instance layout and confirmed the empty
PostgreSQL target and its reservation, it checks any existing cache entry
and otherwise streams the exact source through the existing bounded,
digest-verified, no-replace `NativeArtifactStage`. The local transfer is
bounded by preparation expiry and 300 seconds; authority, recovery archive,
source bytes, cache, connected target and reservation are rechecked before the
first owner schema mutation. An invalid cache entry is never overwritten.
Missing or tampered cache after schema completion denies rollout, rather than
repairing it after the target has changed. This is inert byte publication,
not a new owner receipt, role materialization or serving authority.

Actual targeted PostgreSQL 17.12 acceptance on fresh main
`27c25a36d7d09d83785e37cae9db32736a397680`:
`prepared_core_submits_only_for_the_verified_postgres_target`
**1/1 PASS** (10.66s, runtime log SHA-256
`c473b7b0ad1c0d466229655f3f59a9855b07040bd4c239c89e2ee19459822df5`).
Locked exact-head test build transcript
`d4fe0c92613afac37236ac3c6658165d9a76549e994e138fa6b56982ac757c53`.
The real separately built artifact controller SHA-256
`f88d4c600a1a734b4b49920721064c6d8a30ed53cb7a71d26b702fe3dfa15a13`
authenticated the installer; the real native gRPC service and
`NativeRolePreparer` authenticated a distinct executor certificate and denied
the installer certificate's attempt to claim. Before the first schema write,
an unprepared layout and conflicting cache were refused and the foreign bytes
preserved; exact re-confirmation reused the file without a pending entry.
Missing and tampered cache blocked the initial rollout. The agent then
claimed the single actual Modules owner assignment, materialized the cache
bytes, exercised the offline startup challenge, verified its exact local
journal, and durably reported Prepared once, with the same digest and
observation revision. The owner retained one rollout, with neither health
evidence nor observed serving. The new increment used the bounded
process-only executable fixture (no stock CLI or actual Core serving
process); the prior real Core binary evidence remains scoped to the
Preparing acceptance above. Live Core health, convergence, stock CLI/agent
serving and production admission remain separate.

### First-install authority cannot outlive either independently signed grant

The Prepared Core provider authenticates the signed operations-tool release at
construction in addition to the existing exact-file and mTLS checks at the
public deployment entry points. It uses the intersection of the supervisor
preparation and tool release validity intervals for staged probes, bounded
cache transfer and no-replace publication, target reservation/confirmation,
and the Modules owner's transaction-clock first-install authorization. Once
the owner accepts a rollout, subsequent agent reconciliation remains the
separate owner-managed lifecycle, not a new installer authority.
The shared installer also re-authenticates the signed base receipt after
target confirmation and before owner schema creation; if it expired while
confirming the prepared layout/database, return recovery-required without
writing schema/session or importing a release.

Actual targeted verification on fresh main
`5bbb6316736a0769f7199bae75f654432359947b`:
- `signed_bootstrap_authority_and_exact_owner_evidence_are_mandatory`
  **1/1 PASS** (6.29s, nine cases including expiry during confirmation;
  SHA-256 transcript
  `af916a375fe9ca7d79e334990fa24617336dc70a44ae254e3bea75a7b6ffb564`).
- `prepared_core_submits_only_for_the_verified_postgres_target`
  **1/1 PASS** (27.65s, PostgreSQL 17.12,
  SHA-256 transcript
  `18c96b4c1773fce9cb97dd558336e11fe5d9bebd0b60da530eed58376423ff91`).
  The actual separate mTLS controller executable
  `a7fa31f9f14fae49f271ec2393e2bc684d3c6ca8a4f682dff37360051b74b6b1`
  authenticated both independently signed release identities. Extending the
  release expiry without signing was refused. The two independently expired
  authority scenarios both settled the running private process before schema
  or layout; the second supervisor remained valid after the operations
  release expired. The regular path still produced one exact durable
  Prepared assignment over mTLS, without health or serving evidence.
- Scoped locked combined build of the two exact test targets and actual
  controller binary passed (initial transcript
  `59e165e0a4297e637fec395cb440cf813ff019685ff28067be4fac26d6c93abd`,
  final transcript
  `0897e3e26ecb2f717a4f0d9fe1d9c1e2e492d0ad10355e8a54d0dea60cfd2531`);
  scoped formatting, locked metadata, staged diff and architecture guard
  passed. The bounded process-only fixture is not real Core serving or
  production admission; workspace-wide checks were left to CI.

### Stock native Core: installer-produced cache, independent Backup, and Active

The stock installation fixture no longer seeds the native deployment cache
on behalf of the installer. It starts with no cache entry, lets the actual
stock CLI stage the signed monolith, and requires the independent executor's
exact materialization and the durable Active assignment/health/deployment
receipt, HTTP and administrator login. Agent-only scenarios explicitly stage
their own cache at their own call site. The runner requires that witness in
addition to the existing no-mutation repeat-apply refusal.

The real pilot exposed a missing mandatory Backup handoff: the managed
serving child could never report Healthy because its control database
configuration was excluded by the launch allowlist. The first-install and
successor/recovery supervisors now allow the exact complete four-field
Backup control binding; diagnostic candidates still receive none of those
credentials. Backup itself authenticates the pinned database and schema.
No worker, vault or recovery authority is transferred. The stock pilot
initializes the actual Backup owner in a physically separate PostgreSQL
cluster with a dedicated non-superuser owner and no PUBLIC CONNECT; it
uses authenticated IPv4 loopback, without Unix sockets or ambient libpq
configuration. The readiness aggregate is unchanged: degraded is not
Healthy or Active. A repeat apply now checks the canonical CLI's redacted
structured refusal (no deployment receipt) and the unchanged incumbent
owner/database, not an obsolete empty-stdout convention.

Actual single-profile Linux stock Core acceptance on fresh main
`d6bd956922d56e1dcad3b1bbe1dad06772b859f0`: **PASS**. The exact
`modules.browser-smoke.toml` (SHA-256
`cc3f6ffc86308f9f620410939a8a497ccdbf96417f9e223450f26e45e3e81590`)
and no-default Core server features `redis-cache,mod-translation` produced
matching CLI/server composition
`rustok-distribution@0.1.0` /
`fe4ea9affe216d375b05ef8464eab2b84a70e8651ed662a88f3671edf9138c7c`
with 14 linked Core modules. Actual PostgreSQL 17.12 and distinct physical
application/Backup clusters, actual separate controller/agent mTLS, real
stock CLI and native-server executables:
- Core server
  `a957c9ba15f4a5594de008d6f8fa9c2ecab67c9c02c9c2646539a8758624f266`;
  CLI
  `4d0f4c63f61286bf27c36d3d5ada23fcb32802ab6ac8e5f8baa6aa4350144dbe`.
- Controller
  `efe9e2163d681c46d4419a8113812c8fdaa2b0d84005e8a1ab9c81d14bb39ada`;
  agent
  `b359948a8a1df0db46e6db6e9a1678cc6a418d43e399999b195cbfdf4bc18efd`.
- Exact PostgreSQL fixture
  `983e573029f635641feb59aa77f19da8e373a58a4fbf1697c6dedbcef626e9e8`;
  stock pilot log SHA-256
  `d95588ba8295f8a03eb4fea710ed09cb289fad209da90730c42eeb0b97e2d6c7`.
  The actual Backup owner initializer and stock install case both passed.
  The single Active monolith had the exact signed artifact/cache/
  materialization and durable owner health/deploy receipt; loopback HTTP
  and administrator authentication passed after CLI exit. Repeat apply
  returned an exact redacted refusal with no session/deploy receipt and no
  migration/session/receipt count or owner state change; the incumbent
  stayed serving and its 14-module catalog matched. Graceful drain closed
  both listeners. Initial failed runs proved missing Backup readiness and
  obsolete stdout assertions, not a reason to weaken admission.
- Exact locked fresh-main build log
  `c1003e5f7f5facb0cb7c830c2a7f8464385e3ebbc4bfa2aae67aa656679fd078`;
  final scoped test build
  `314be9018eaeb355b822cec0b75b705774b67e278f4b9a35b21e036608709608`.
  Pilot-runner contract tests **16/16 PASS** (SHA-256
  `1fa1ef80e6d2d4b9690a5eb6a2bad2ef9a93f48810102617ae5b8e192937fdaa`).
  These are genuine dev-profile Linux binaries and disposable fixtures, not
  optimized release, production KMS/OCI, external production deployment,
  Digital Case/Content serving, or successor/recovery activation proof.

### Flex donor profile (opt-in, conformity gate)

The generated owner integration guide now points to the
[uniform attached donor standard](../../crates/modules/flex/docs/README.md#uniform-attached-donor-standard).
Do not generate Flex dependency, registration, permissions or an endpoint for a
module without an actual extension entity. The explicit native profile uses --with-flex <Resource> together with
--local-records --with-db --entity <name>; it generates native owner operations
and selected generic storage/admission bindings, not a copied historical table.
The default remains Flex-free. The generated donor acceptance must prove it can
register, create/read/edit exact localized and shared values, reject absent or
foreign providers, roll back owner writes, clean up on delete, and drive
GraphQL only as an FFA adapter. Verify generated source in the normal
`target/` and reference it in the owner's plan. Until then, the guide is an
authoring rule, not an executable generated Flex profile.

### Public contract migration

**Open.** This section owns the generator work for the
[unified FBA plan](../../docs/research/fluid-backend-architecture-unified-plan.md#native-scaffolding-and-public-contracts).
For each operation, first define and stabilize the public contract in the
owning module, including authority, errors, consistency and supported
profiles. Verify that contract before changing the template. Then generate a
new consumer, execute the operation through the selected binding without
manual repairs, and record the two results separately in this plan. A
pinned external package fixture is separate evidence when claiming P8.
Use the existing planner, registration transaction and disposable matrix.
Apply the following checks within gates 2–4 as affected contracts change.

| Profile | Observed output at `42a339ee15` | Work and acceptance |
| --- | --- | --- |
| Identity and `--local-records` | Neither preview creates a ports package or a service. | Keep these controls minimal. No fictitious consumer, permission, endpoint or empty contract. |
| Embedded owner publishing a typed operation | At this baseline, the [renderer](../src/scaffold/fba.rs) emitted the record contract together with the service. | P1 localized records: `--local-records --fba-resource <Variant> --fba-embedded` emits only the portable contract and embedded adapter. DTOs, errors, checks and owner logic are shared with the service profile. No duplicate module identity. |
| Embedded publication | The [manifest renderer](../src/scaffold/backend.rs) previously linked the Cache, Search and Index runtimes. | The [public reader](../src/scaffold/persistence/public_list.rs.in) uses the Index port for exact-locale title pages (1/1 PostgreSQL profile) and the Search port for ranked pages (1/1 PostgreSQL profile, plus SSR compilation). Public detail uses the [Cache-owned port](../../crates/modules/rustok-cache/ports/README.md#embedded-public-record-cache); the explicit opt-in controls storefront use without changing owner admission (2/2 SQLite and PostgreSQL profiles). |
| Transactional publication | At the baseline the [template](../src/scaffold/persistence/publication.rs.in) called `OutboxEventWriter` directly. | The embedded publication profile now receives the [selected Events writer](../../docs/architecture/event-flow-contract.md) from the host and appends the distinct Index and Search refreshes in the owner transaction. The generated embedded owner passed 1/1 PostgreSQL/Iggy profile, including atomic rollback, retry and zero new `sys_events` rows. Standalone publication selects Outbox explicitly and passed its separate SQLite and two-database PostgreSQL checks below. Keep operation receipts distinct. |
| Existing `--fba-resource` profiles | Local records and publication both generate `ports/`, opt-in gRPC adapters and `src/bin/service.rs`. | The publication service passed 2/2 SQLite and PostgreSQL cases: actor and tenant denial, revision conflicts, remote outage, restart and receipt replay. A remote deadline while a row is locked leaves the revision unchanged; the distinct lost-response check below verifies replay after commit in both service profiles. No silent local retry on remote failure. |

**P1 scope.** The affected fixtures are private local records (control),
embedded `RecordPort` and the existing record service (regression).
Run `cargo xtask module verify-scaffold --record-ports-only` to verify
alias previews, validated apply, the localized record service scenarios
and a distinct consumer that resolves only the portable contract. The
private profile does not publish ports. The service and embedded profiles
use the same actor, tenant, deadline, revision and retry checks. The
fixture is not independent package release or publication evidence.
The capability-specific fixtures below are separate from P1 RecordPort
evidence. Broader lifecycle composition and independent package gates
remain open.

**Local P1 evidence, 2026-12-19.** `cargo xtask module verify-scaffold
--offline --record-ports-only` passed 3/3 affected profiles in disposable
source snapshot `0b520de1e642ed46a4384ade53d6be56d080183234761a3b65422bc84ab38348`.
Both aliases produced identical previews. The generated private and embedded
owners passed permission, tenant, locale and revision checks; the published
port also passed write replay and conflict checks. The existing service
profile built with gRPC and passed its embedded SQLite scenario. A separate
Cargo workspace compiled against only the ports package with the repository's
pinned Fluent inputs; the resolved dependency tree excluded the owner runtime,
the listed storage drivers and gRPC. No generated source required manual repair.
The separate-process PostgreSQL RPC case was skipped (two empty disposable
PostgreSQL databases required). This is not a full matrix or deployment result.

**P1 compact PostgreSQL/gRPC evidence, 2026-12-21.**
The opt-in `--record-ports-only` matrix ran the separate-process case from
source snapshot `61fa7ce00d84e478651fd5111bcfaf927c30a85c59098a2c0b8711db2b33e876`.
The embedded and gRPC providers used distinct PostgreSQL 18.7 databases;
the generated service ran as a separate loopback process. The same compact
read/create/edit scenario preserved locale fallback, tenant and actor
denial, revision conflicts and operation receipts. The remote case
rejected a wrong credential and the other database's record. A deadline
while the owner row was locked left the revision unchanged. Stopping the
service made the remote call unavailable; after restart, replay returned
the original record ID and revision. Both scaffold aliases agreed and no
generated files were edited. The compact ports-only and `grpc-client`
normal/build dependency graphs excluded the owner runtime, host runtime
and storage drivers; only the client profile linked gRPC. This is not
publication, a simulated lost reply after commit, or package release evidence.

**P2 remote RecordPort: deadline after commit, 2026-12-21.**
The `--record-ports-only` matrix passed 3/3 local profiles, the independent
ports-only consumer build and the separate-process PostgreSQL 18.7 case
from source snapshot
`a5ad7e4dd2d790f141cc7879963d778c74d429c17db47d7f1f002b1127ca094d`.
The loopback fixture forwards the request but drops replies after the gRPC
connection is ready. A second connection observes the committed title and
the incremented revision while the original call is still pending. The
original call times out. Repeating the same edit with the same operation
key returns the committed result; a fresh key with the old revision is
rejected and the stored revision stays unchanged. The same snapshot passed
`--standalone-outbox-only` on SQLite and a fresh PostgreSQL 18.7 pair,
including the same lost-response case on the publication-capable service.
No generated files were edited. This covers the record edit, not broker redelivery, projection
application or the lifecycle of an external package.

**Public localized Index browse.** The
[owner contract](../../crates/modules/rustok-index/ports/README.md#embedded-public-localized-browse)
admits only explicitly public localized schemas and preserves exact-locale
freshness under the tenant discovery predicate. It does not expose a generic
Index query or authorize the Channel on the caller's behalf. The
`--public-index-only` matrix mode uses real PostgreSQL and a newly generated
dual storefront owner; it never certifies Search, Cache, WASM or an
independent deployment.

**Index owner-contract evidence, 2026-12-20.** The focused Index runtime,
query window and cursor suites passed 43 tests. A regular query registration
does not publish the public port; an unmarked schema or an invalid page is
refused before touching storage. PostgreSQL-specific cursor tests outside the
scaffold case were not run.

**Generated Index consumer evidence, 2026-12-20.** `cargo xtask module
verify-scaffold --offline --public-index-only` passed 1/1 selected PostgreSQL
18 profile (source snapshot
`2c8ceecb53391be60a234a974e4b4de0415afa9a3c56911374d8bce9b6d17acc`).
Both aliases produced identical, non-mutating previews. Native and publish
validation passed after apply. Cargo confirmed the generated storefront's
direct normal dependency on `rustok-index-ports`, not `rustok-index`. The real
Distribution registration and generated GraphQL operation passed without
manual changes to the generated module. The scenario checked exact locale,
foreign tenant isolation, disabled Channel, invalid cursor, no Index
provider, delayed refresh, and tombstones with the selected transactional
writer. The broader scaffold and independent package gates stay open.

**Public ranked Search.** Use the [Search-owned ranked port](../../crates/modules/rustok-search/ports/README.md#embedded-public-ranked-queries).
The generated owner selects the host provider without constructing a
PostgreSQL engine or dictionary service; the generated SSR adapter imports
the transport tag from the owner. GraphQL uses the existing host quota guard.
The focused `--public-search-only` matrix mode uses a new generated module
and disposable PostgreSQL. It does not cover external package release, Cache
migration or client deployment.

**Search owner-contract evidence, 2026-12-21.** All 122 Search library tests
passed, including the two opt-in PostgreSQL scenarios for stable ranking ties
and isolation of module-local projection rows. The new port checks window
bounds, tenant/Channel authority and missing supported runtime. The
`public-query` feature has no direct storage-driver dependency.

**Generated Search consumer evidence, 2026-12-21.** The focused matrix
passed 1/1 profile against PostgreSQL 18 from snapshot
`bd5982122e4b82771906e499785b50c086ee40eb9c1f2480f1e5914bab373ad2`.
Both aliases produced identical previews. The generated owner used
`rustok-search-ports`; the owner and Leptos SSR adapter had no direct
normal dependency on the Search runtime. All eight generated record tests
passed, including the real GraphQL search, denied Channel, missing provider,
host quota refusal and page exhaustion. The projection lifecycle also
checked visibility changes and Search refresh rollback. The Leptos
`ssr` configuration passed `cargo check`; no browser run or full production
server run is claimed. No generated source was edited.

**Public record Cache.** Native and GraphQL detail still admit Channel and
tenant policy, then probe current owner publication/revision before loading
the optional cache. The [Cache owner port](../../crates/modules/rustok-cache/ports/README.md#embedded-public-record-cache)
binds the scoped key and fill revision. The generated owner checks the
returned view and reads its database directly when the provider is absent
or unavailable. The separate-process publication profile retains its
existing host binding and is not qualified by this embedded check.

**Cache owner-contract evidence, 2026-12-21.** The library passed 277 tests
with four live Redis tests left opt-in. The new port tests cover key
separation by deployment, module, tenant, record, revision, requested and
fallback locale, and refuse a fill for a different revision. The portable
crate's dependency graph contains no Cache runtime or storage driver.

**Generated Cache consumer evidence, 2026-12-21.** The focused
`--public-cache-only` matrix passed both opt-in and opt-out profiles with
SQLite and PostgreSQL 18 from snapshot
`832603c0ae234ba33736c1a4a419369dd0503a7766eef877d4c063bdd8ebdbf0`.
Both aliases produced the same preview for each profile. Each new module
passed eight record tests without manual edits, and its normal dependencies
contained `rustok-cache-ports`, not the Cache runtime. Native detail warmed
the shared cache only for the opted-in storefront; GraphQL reused it once
admitted. Missing and unusable cache providers preserved the owner read.
Denied Channel, tenant opt-out and withdrawal withheld the result despite
warm data, and an edited revision replaced the old view. The verification
used the host's in-memory cache; it does not certify Redis or deployment.

**Events owner-contract evidence, 2026-12-19.**
`cargo test --locked --offline -p rustok-core --lib --features
test-transport-fallback strict_append` passed (1 executed). The public
`TransactionalEventBus::append_contract_in_tx` rejects missing and
non-transactional writers without taking the fallback. The generated owner
uses this for the sealed Index refresh and the existing strict root writer
for the Search refresh. This is separate from generated consumer evidence.

**Generated Events consumer evidence, 2026-12-19.** Both scaffold aliases
produced identical previews. The disposable dual UI fixture
`scaffold_matrix_localized` passed native and publish metadata validation
without manual source repairs. Its direct normal dependency tree excludes
`rustok-outbox-storage`. With `--features graphql --test record`, 7 tests
passed and the PostgreSQL Search case was skipped. SQLite proved the
selected writer commits both distinct refresh facts, a repeated publication
adds none, and a rejected second append rolls back the record and first
append. A non-transactional writer cannot commit publication. The generated
Leptos admin package passed all 16 tests with `--features ssr --lib`,
including its native HTTP owner commands and authority checks. This does
not certify downstream PostgreSQL Search, PostgreSQL Iggy, external package
release, or the standalone delivery profile.

**Generated PostgreSQL/Iggy evidence, 2026-12-21.** The
`--public-events-only` matrix generated and built the owner from source
snapshot `648b401fd72cc80746a06ea2f59cd930be44b583cafd02ff6bf43a3d3315568d`.
The two CLI previews agreed, and no generated files were edited. The
generated owner compiled with default features and no direct delivery-backend
dependencies. That build exposed an undeclared server dependency in the ranked
Search port; the shared `RequestContext` data is now neutral, with trusted
HTTP extraction still server-only and the old import path preserved.

The compiled fixture passed 1/1 on PostgreSQL 18.7 and Apache Iggy 0.10.0
after restarting the temporary broker. The host selected the Iggy journal
with an Outbox table present. Failure on the second append rolled back
publication and the first append. Retry committed exactly two distinct
events; repeating the successful command added none. The publisher reopened
and the Iggy cursor received and acknowledged both the sealed Index refresh
and the Search refresh. `sys_events` stayed empty. This checks publication
to the broker, not projection-handler application, a standalone Outbox
deployment, or independent package release.

**Iggy to generated Index and Search, 2026-12-22.** The extended
`--public-events-only` matrix passed 1/1 on PostgreSQL 18.7 and Apache Iggy
0.10.0 from source snapshot
`fdf71cee626bef328fec8b99cca7e01691a6254033a69815fa051e837b27c459`.
Both CLI previews agreed, and no generated files were edited. Distribution
bound the generated embedded source; the regular journal worker dispatched
to real Index and Search handlers. A failed second append still rolled back
publication and the first append. A successful retry published English and
French copies. With the consumer stopped, the broker offset and both
projections stayed at the published revision despite a committed French
title edit. Restart applied the edit; withdrawal left two Index tombstones
and no Search documents. The committed offset advanced through all six
events and `sys_events` stayed empty. This covers the embedded owner and live
separate broker, not a gRPC owner on Iggy, public serving, or package lifecycle.

**Generated standalone Outbox evidence, 2026-12-21.**
`--standalone-outbox-only` passed two cases (SQLite and two PostgreSQL 18.7
databases) from source snapshot
`1a67a49985aee972c0ccc5dca564843139d5f8916bec1273f171263e3c2527bd`.
Both aliases produced identical previews. The standalone owner was generated
and built without manual edits, with service, gRPC client and GraphQL features.
Its public reader did not import the embedded Search transport or add a Search
dependency. The separate gRPC process and local provider preserved credential
and tenant admission, revision checks, and exact-locale Index replay.
Publish, edit and withdrawal appended one sealed refresh each. The real relay
drained all three to a recording sink and had nothing to deliver on the second
drain. A forced Outbox write failure left the draft and event count unchanged
both on SQLite and through the remote gRPC admin port on PostgreSQL. Retrying
with the same key committed one event, and replay returned its saved result
without another event. This does not certify projection execution, mounted UI
or independent package release.

**Standalone Outbox to Index and Search, 2026-12-21.**
`--standalone-projections-only` passed 1/1 from source snapshot
`61a9e2a7c0050439fcd0566d595750f7e5805210ffbd5c89c51a53ee94bfe9bf`
on two PostgreSQL 18.7 databases. The CLI previews agreed, and no generated
owner files were edited. Distribution selected its gRPC reader; the host
had no owner tables. With the service down, the real relay left the event
pending for a scheduled retry and neither projection changed. Once the
service started, acknowledged delivery wrote two exact-locale Index
copies and two Search documents. An edit advanced both Index revisions
and replaced the French Search title. Withdrawal left only Index
tombstones and no Search documents, even after redelivery of the original
publication. All three Outbox facts settled. This verifies the actual
handlers, not a separate broker, public serving, or package lifecycle.

**P5 generated build-selection evidence, 2026-12-21.**
`--composition-only` passed 2/2 Distribution builds from source snapshot
`146a47c5f9919004bfa044d2956a550d79a44066a8fed8ac11015d5cff3f1472`.
Both aliases produced identical previews without changing source. Standard
apply populated the module registry, docs index and owner-plan rows. With
Distribution defaults disabled, the generated owner appeared exactly once
when selected and was absent from the normal Cargo graph when omitted.
Composition identity, the registry migration list, the Index schema and
the Search source followed the same selection; unrelated Core owners
remained registered. No generated sources or shared registration code
needed manual edits. A separate injected post-apply validation failure
proved that every touched file was restored or removed. This is build-time
selection and runtime registration evidence, not per-tenant activation,
revocation in flight, incompatible provider handling or projection execution.

**P5 generated tenant-admission evidence, 2026-12-21.**
The embedded public reader rechecks current tenant discovery and Channel
admission after the provider finishes, before returning its result or
continuation. The owner's direct public detail also checks tenant discovery
again after its read. The `--public-cache-only` matrix passed both generated
modules without manual changes (16 tests, SQLite and PostgreSQL 18.7),
source snapshot `5d7d4fedc0406d32d5cdb3b8350fdf91727500e9f01396891abc873fd264cd8a`.
The fixture paused the Index, Search and opted-in Cache results, disabled
one tenant through the Modules lifecycle owner, then released the results.
The affected storefront returned no records, pagination flag or cursor.
New reads for that tenant did not call the provider; the other tenant's
public reads and the original tenant's authorized owner reads still worked.
The pause uses embedded provider fixtures and a real tenant settings reader.
This does not cover standalone admission, a mounted client, or mandatory
and incompatible provider selection.

**P5 generated required-provider evidence, 2026-12-21.**
`--composition-only` passed five tests across both Distribution builds
from source snapshot
`90a493c23e68945f952b0971cd2f4596ae0ba884ab817f08352d2b5dd023de23`.
A fixture consumer declares a mandatory versioned dependency on the
unmodified generated owner. The [native startup gate](../../apps/server/src/services/app_runtime.rs)
uses the same Modules topology validator. With the owner omitted it
returns a missing-dependency error. With the actual compiled version
`0.1.0`, it refuses `^2.0.0` and accepts `^0.1.0`. Tenant enablement policy
also refuses a linked but disabled provider, and only accepts a compatible,
enabled one. The catalog refuses a second definition of the same provider
without replacing the first. These checks exercise the existing owner
validators, not a running HTTP host, tenant-state writes or package release.

**Acceptance for newly generated modules**

- [ ] Gate 2. Compare both CLI aliases and their dry-run diffs. Apply the
  same inputs in a disposable workspace. Check Cargo membership, module
  identity, registration and owner documentation. Retain the rejection of
  unknown flags, missing entities and mismatched permission resources.
  Prove failed validation rolls back every generated change.
- [x] Gate 2. Include the new module in the FBA inventory refresh. The
  [full contract inventory](../../docs/research/fluid-backend-architecture-unified-plan.md#refreshing-the-inventory)
  derives owner rows, package identity, profile membership and dependency
  totals from local manifests and locked Cargo metadata. The actual
  generated localized owner maps to the four published Cache, Channel,
  Index and Search contracts, with no direct foreign runtime imports.
  The second fresh headless `--local-records --fba-resource Posts
  --fba-embedded` owner published its own nested ports package, giving 71
  owners and 22 ports in the disposable inventory. Both aliases agreed,
  validated apply and FBA lint passed, and four owner tests covered local
  authority/revision and embedded replay. Its base ports tree contains no
  owner runtime, Core, storage driver or gRPC. The scoped scaffold suite
  passed 97 tests with two ignored, and the four FBA layout regressions
  passed. The inventory does not infer execution from registration or claim
  independent package evidence.
- [ ] Gate 3. Extend [the existing matrix](../src/scaffold/matrix.rs) with
  an embedded provider and a distinct consumer. Run ordinary validation
  for all fixtures and `cargo xtask module lint <slug> --fba` for each
  published owner. Select this check by contract presence even when no
  service was requested. Preview and skipped validation confer no evidence
  of a successful apply.
  Check base, selected and client-only dependency trees separately. Reject
  foreign runtimes in consumers, storage drivers in portable contracts
  and unwanted service or gRPC dependencies in the embedded-only fixture.
- [ ] Gate 3. Exercise an optional binding enabled, omitted from the build,
  disabled for one tenant and revoked during a call. Verify the other
  tenant and unrelated owner actions still work. Test missing mandatory
  providers and incompatible versions before serving.
- [ ] Gate 4. Exercise each advertised operation through its normal caller.
  Include CLI where attached and Leptos and Next.js where mounted. Record
  selected features, commands, results, skips and remaining gaps. Require
  zero manual repairs to generated source and zero supplier-specific
  hand edits to shared composition for a supported extension point.

**P7 generated admin-client evidence, 2026-12-22.** Both scaffold
aliases agreed and a fresh dual module was generated without manual repairs
from snapshot
`421a90003763ae1a9c6ed48fac947baeda3d41214b84c158ec8d06e865fce877`.
The focused `--admin-clients-only` profile combines the generated Leptos
SSR library tests with a Next Admin browser fixture. The original matrix
attempt hit a React runtime mismatch with a linked dependency directory.
After copying dependencies into the disposable workspace and using the normal
Next development host, the final fixture passed 1/1 in Chromium. It followed
the unauthenticated record deep link through sign-in, edited and published
through the session-bound BFF with exact revision values, switched to Russian,
displayed a typed permission refusal, and refused the disabled route without
another owner read. The API was a local fixture, not a live owner server.
Separately, the same generated Leptos SSR package passed 16/16 tests, including
native HTTP owner operations and settings, foreign and disabled tenant refusal,
revision conflicts, localized render and non-hydrated forms. The corrected
fixture and Rust test commands passed individually; the complete corrected
matrix invocation was not rerun. Mounted Leptos and Next against the same
live owner, storefront, hydration/browser parity and external lifecycle remain
open. No generated sources or product functionality changed.

**P7 generated Next storefront evidence, 2026-12-22.** The server route
template previously bypassed the canonical Web-bound GraphQL executor. It now
injects the same server adapter as the existing storefront routes; the
generated package still consumes only the owner's operation documents. The
complete `--storefront-browser-only` matrix passed 1/1 from snapshot
`ccefd5ad4edfb036a69a34b2a3b52026837518090dfdd70331b510e044e9339f`.
Both aliases produced the same preview and the fresh dual module passed
architecture and publish metadata checks without manual edits. Chromium with
JavaScript disabled opened the real Next development host against a local
fixture API. It verified the exact Index cursor, independent ranked Search
page state, detail and invalid ID, English/Russian content and interface,
two Web hosts with different Channel contents, rejection of forged forwarding
and tenant claims, HTTP 404 when the alternate Channel disabled the module
while the primary remained visible, typed read errors distinct from empty
results, and withdrawal from list, Search and detail. The fixture models
owner responses; this is not live Index/Search or publication evidence.
The generator's scoped scaffold tests passed 96 (2 ignored), and the Next
GraphQL/Auth/Web host policy and module tests passed 11 and 8 respectively.
Incidental requests for the host's missing favicon sometimes returned 500
with an invalid-locale error; that host-level routing defect is separate from
the generated module reads and remains open. Mounted Leptos and Next against
the same live owner/PostgreSQL and hydration parity remain outstanding.

**P7 reduced native composition migration registration, 2026-12-22.**
Building a fresh dual module with the selected server feature and without
default features exposed an unresolved migration-owner reference: the
generator had appended an unconditional source and activated the dependency
only in full `composition`. Persisted wired modules now generate a dedicated
`<module>-schema` feature, gate the migration source on it, forward it
through the server's `mod-<slug>` feature and include it in full composition.
Private unwired profiles remain unchanged. The generator validator rejects
a missing or incorrect cfg guard. A fresh generation from the corrected
templates passed the matching alias previews, architecture and metadata
validation; 96 scaffold tests passed (2 ignored). The reduced migration
dependency tree omitted the generated owner for `composition-base` and
included it only when its schema feature was selected. The corrected owner,
migration crate and storefront compiled in the selected server build, which
linked successfully and applied the generated owner migration on PostgreSQL
18.7. No owner migration history or product functionality was changed.

**P7 shared live storefront evidence, 2026-12-22.** The
[live launcher](../../scripts/verify/verify-scaffold-live-storefront.py)
and [preparation procedure](../README.md#mounted-live-storefront-acceptance-linux)
passed 1/1 in Chromium (43.3 seconds). The fixture generated a new dual
module with public Cache, used matching CLI alias previews and applied
architecture and publish metadata checks. The reduced native server built
with Core, the selected generated owner and the existing SSR host features
from base `ddaa397156` plus the migration registration correction
`f65e394b81`; the linked binary SHA-256 was
`4d6d27fc6f0b286469286cbb14a7af1ad2be4a466e839441e9f2a4dadaa8e670`.
The launcher started its own PostgreSQL 18.7 instance and applied the real
composed migrations, including
`m20261222_000001_create_scaffold_matrix_localized_records`. It booted the
real embedded Leptos storefront and Next development host against that
same server. The test used the bootstrap operator and the generated owner
GraphQL commands, explicit tenant enablement, Channel and discovery setting
contracts, not private SQL writes or a simulated API.

Both anonymous storefronts without JavaScript denied the draft, displayed
published Index browse, ranked Search and detail, kept exact English and
Russian titles, and showed the revised title without the stale Search
result. Channel disable returned HTTP 404 in both hosts; re-enable restored
the result. Public discovery disable hid public records while retaining
the route, and re-enable restored them. Withdrawal hid browse, Search and
detail in English and the Russian browse on both hosts. Read-only PostgreSQL checks confirmed two applied
localized Index deletion receipts, two tombstones and no Search documents
left for the generated source. Earlier fixture attempts exposed transient
bootstrap RBAC read refusal, the distinction between inherited and explicit
public enablement, and an ambiguous Search button locator; the final run
used bounded refused-read retry, explicit enablement and form-local controls
without modifying generated owner source. The previously noted favicon
routing error and reduced-host SEO configuration warning are outside this
record contract. Live mounted Admin parity, browser hydration and a separate
independent package lifecycle remain unverified.

**P7 live Next Admin evidence, 2026-12-22.** The same unedited
generated dual owner from the shared storefront acceptance ran with
the real Next Admin application and a new private PostgreSQL 18.7 host.
The [Admin profile procedure](../README.md#mounted-live-admin-acceptance-linux)
passed 1/1 in Chromium (36.1 seconds), including real credential login,
editing, publication, exact revision acknowledgement, a concurrent stale
editor rejected without changing the owner record, English/Russian UI,
settings persistence and tenant-local module disable/re-enable. The run
used public GraphQL for fixture preparation and authoritative readback,
not simulated routes or direct database writes.

**P7 shared live Admin evidence, 2026-12-22.** The same generated
owner and selected manifest built the actual standalone `rustok-admin`
host with `--no-default-features --features ssr` (13 minutes 49 seconds,
binary SHA-256
`234af6915d9def1d7b7f70b63f940909daff3c23dcf31700c6fa71fc769c32a3`).
The combined Admin live profile passed 1/1 in Chromium (30.7 seconds;
51.8 seconds including Next startup) against one new private PostgreSQL
18.7 owner. Next performed the real credential login, edit, stale-revision
rejection, publication, Russian route and settings write. Standalone
Leptos signed in through its actual document form with JavaScript disabled,
read that same record, edited it, withdrew publication, read Next's page-size
setting and changed it. Next then read the updated title and setting.
Leptos changed its native interface language preference to Russian and
back, and both mounted routes hid the record on tenant module disable and
showed it after re-enable. The owner GraphQL readbacks confirmed the
record and setting revisions. No generated module files were manually
repaired. A Next dev startup timeout was resolved with a fresh disposable
build cache; the first Leptos attempt used the wrong accessible name for
the native Edit link, corrected in the test fixture only.

This verifies the standalone document GraphQL path and Next browser UI,
not a hydrated embedded Admin or the appearance of release assets. The
standalone host emitted the existing enabled-module resource/Suspense
warning; the embedded hydration gate remains open and must address or
verify that behavior. Independent package lifecycle remains separate.

**P7 embedded Admin CSR boundary, 2026-12-22.** Inspection of
`build_admin_router`, the native release planner and the browser entry
confirmed that the current embedded Admin is a CSR/WASM document served under
`/admin`: the release selects `csr` and the browser uses `mount_to_body`.
Standalone SSR deliberately omits hydration. The target SSR/hydrate
document, nonce and client ownership tests remain open; the presence of
native `/api/fn/*` handlers does not close them.

The [embedded browser fixture procedure](../README.md#mounted-embedded-admin-csr-acceptance-linux)
built the newly generated WASM and staged exact lock-matched
wasm-bindgen 0.2.130 browser assets using the canonical index and CSS hook.
A selected embedded Admin server including Content for richtext assets
built and booted against a new PostgreSQL 18.7 owner. The first configured
browser run needed the fixture's tenant header on the document itself.
The corrected fixture logged in, edited and published through observed
GraphQL, then called the actual native HTTP record endpoints with valid
authority. The native read returned the same record as GraphQL; a native
edit advanced the revision, a stale write and an unauthenticated read
were refused, and the CSR browser read the updated title. The run then
detected that the generated Settings link omitted the `/admin` mount.
The generator now uses the existing `mounted_href` contract and the
scaffold rendering test asserts it. A fresh CLI generation passed native
architecture and publish metadata checks; all generated owner files were
identical except the corrected Settings source. Scaffold tests passed
96, two ignored. The corrected WASM was rebuilt from the exact regenerated
owner source and staged in the same disposable workspace. The debug
embedded server (SHA-256
`9ed31b7996ac26d6fcd4563ffe7c03db22d152d5abacefebd42c9cfa39fdd5b0`)
served the rebuilt assets (WASM SHA-256
`add440fc588827fefd93afb55de18918f39451f3507cf50351997daa9f0c1217`);
the native endpoint implementation and owner contract source files were
byte-identical between generations, so the existing debug server binary
was reused for the presentation-only correction.
The final combined Chromium run passed 1/1 in 38.5 seconds (39.5 seconds
total). In addition to the GraphQL/native transport and revision checks,
the generated settings link stayed under `/admin`, the setting persisted
with the next revision, Russian UI displayed the owner record after reload,
and tenant disable/re-enable hid and restored it while the disabled native
endpoint refused access. This is live embedded CSR and direct native
HTTP evidence; neither the debug asset stage nor these calls certifies
release packaging or a hydrated SSR document.

**P7 explicit embedded hydration bootstrap, 2026-12-22.** The opt-in
`embed-admin-hydrate` host now renders the real guest login route, reuses
the request's CSP nonce in Leptos, and serves the distinct library
`hydrate` entrypoint. The [bounded hydration procedure](../README.md#opt-in-embedded-admin-hydration-bootstrap-linux)
built the existing generated owner without any edits to its source. The
first document revealed that the embedded route had not initialized the
Leptos executor, unlike the standalone route-list builder. Startup now
initializes the existing Tokio executor before serving documents. The
browser also exposed the enabled-module Resource/Suspense warning after
hydration; hydrated browsers now resolve the owner policy via a local
resource with the same scope and refresh fences. Server-rendered and CSR
policy readers retain their existing resource path.

The final Chromium run passed 1/1 on a fresh PostgreSQL 18.7 owner
(14.4 seconds; 15.1 seconds total). It blocked the WASM bundle until the
SSR form was observed, verified the nonce from the enforced CSP, then
confirmed that the original login input DOM node survived hydration and
the inert boundary was removed. HEAD was private/no-store and bodyless;
a missing script request returned 404. Native browser Auth issued the
session, the mounted generated owner read, edited and published the
record via its native server functions, verified exact owner revisions,
and recovered from tenant module disable/re-enable without direct owner
GraphQL fallback. No browser hydration errors were observed in the final
run. The pre-existing GraphQL path was used only for fixture setup and
authoritative readback. The debug host binary SHA-256 was
`93818122c81c95e30517e4910fee546614fc88f4db8d94de7877f112d2f3e557`;
the final hydration WASM SHA-256 was
`7a11ce116285c16a48af17402c3f27526e8df5a267c723d81e39a02541b8452d`.
The native binary was reused for the browser-only resource correction.

The protected SSR document intentionally contains only a non-secret
bootstrap until browser Auth verifies its cookie, not an SSR user or
record projection. A fully authenticated SSR/hydrate document, its
authority-preserving data handoff and release asset packaging remain open.
The default CSR release and standalone scriptless SSR were not switched.
The storefront's classic SSR contract does not require whole-page
hydration. No independent package lifecycle is inferred.

**P7 Auth-owned protected document comparison, 2026-12-22.** Before
mounting protected SSR data, establish continuity with the existing Auth
provider rather than reconstructing a second identity from HTML. The
[Auth owner contract](../../crates/modules/rustok-auth/ui/CRATE_API.md#protected-ssr-document-comparison-ssrhydrate)
derives a document-specific, comparison-only SHA-256 marker with the
existing document nonce, resolved tenant UUID/slug, direct session lineage,
actor and canonicalized projected user state. The marker contains no raw
access/refresh credential, lineage UUID or profile. A rotated usable
bearer for the same lineage may match; foreign identity, tenant, permission
or account changes and unusable projections do not. Browser admission
captures the existing provider's current generation and retires permanently
on any invalid observation. The marker neither verifies the cookie nor
authorizes owner operations. Module/record admission and freshness are
independent gates; the host must discard retired data.

The locked offline Auth SSR suite passed 88/88 unit tests and 4/4
external-consumer contract tests, including actual Leptos HTML rendering
of the comparison marker, independent request owners, generation
transitions, disposal and no raw credential/profile serialization.
The default Auth profile also passed 61/61 unit and 2/2 consumer tests.
Both WASM `hydrate` and `csr` checks passed; the selected dependency tree
adds only SHA-256/hex to hydrate, not the native credential-generation/MAC
or backend runtime dependencies. The pure CSR profile remains unchanged.
These were locked offline scoped `cargo test -p rustok-auth-ui` (default
and `--features ssr`) and `cargo check -p rustok-auth-ui --target
wasm32-unknown-unknown --no-default-features --features` (each of
`hydrate` and `csr`). Docs, ADR, FFA and architecture dependency gates
passed. The native disjoint-consumer fixture initially failed because it used
different SSR signal arenas; it now uses sibling consumers under one
logical request owner. Real browser shared-root behavior is not inferred
from this fixture. The explicit Auth contract is available, but the
embedded protected document remains deferred: the native request
authority bridge, actual protected SSR rendering, initial-data policy/
revision verification and live hydrated handoff are still required.
No generated module, default release, domain functionality or cookie
rotation protocol changed.

**P7 embedded native document request authority, 2026-12-22.** The
selected mounted Admin fallback now prepares a tenant-bound cookie
projection only for a protected non-speculative top-level navigation.
It does not authenticate explicit API routes with ambient cookies. Guest
Auth routes, assets, HEAD, frames, cross-origin navigations, explicit
bearer and ambiguous/foreign refresh cookies are excluded. The host
reuses the canonical Auth cookie exchange, then the original mounted
path through fresh canonical HTTP auth middleware and native request
authority validation. Identity/lineage mismatch refuses; profile and
effective-grant mismatch defers without any protected initial data. The
request-scoped Auth snapshot/runtime is exposed to SSR only on an exact
match, using the native credential deadline. All output chunks for that
admitted document are collected under the same scope (8 MiB bound)
and authority is revalidated before releasing the private/no-store
response. A completed owner cookie exchange still propagates its rotated
cookie if later admission/response validation refuses. The nonce-bound
Auth marker is the only handoff data at this stage. No protected owner
record HTML, browser marker admission or async native-resource scope
propagation is inferred from this source wiring. See
[server document authority](../../apps/server/docs/README.md#embedded-admin-native-document-authority).

The first live marker check correctly refused projection equality: the
fresh browser Auth receipt advertised 62 permission values, but the
native current-user query admitted 60. The two dormant grants were
`blog_posts:manage` and `forum_topics:manage` (not selected in the reduced
fixture). The owner publication path now narrows the transaction-issued
static grants using the same current Modules-owned policy as native
admission, resolves the display role from that active set, and checks
the committed session and observed policy before publication. Shared
REST bearer, direct-cookie and GraphQL token receipt publication uses
this function; no persisted grants, signed JWT claim or refresh
rotation/recovery protocol is changed. The SSR comparison remains
strict, rather than accepting the wider static grant profile.

The corrected live PostgreSQL 18.7 / Chromium run passed 1/1 (19.0
seconds; 20.1 seconds total). REST bearer, GraphQL and direct-cookie
login/refresh each matched native `/api/auth/me` active grants/role
and omitted both dormant permissions; BFF login matched too. The
protected navigation rotated exactly one HttpOnly cookie and emitted
the per-document marker without token, seed, user profile or record
content. Guest, malformed/foreign/duplicate/revoked cookies, guest
Auth routes, HEAD, prefetch, cross-origin, iframe, subresource and
explicit bearer requests received no marker and no competing BFF cookie
rotation. Browser navigation produced a different nonce-bound marker;
the pre-existing guest SSR DOM hydration and native owner title/revision,
publication and module disable/recovery remained green. Native browser
logout and replay of the revoked cookie refused the marker. No generated
owner was edited. The debug server SHA-256 was
`cd6c9c16c16ae85a7df7f26c33311071b80101ffb8c9cdbc271acd28adb432d8`;
the previously accepted guest hydration WASM bundle was reused (no
browser source/wire change in this slice). This is live document
authority and Auth projection parity, not protected-content hydration.
Registration receipt paths use the shared publication function but
registration itself was not exercised in this matrix.
Two targeted host unit regressions were also authored (navigation and
exact identity/projection comparison). A separate server lib-test build
started recompiling the test-feature database/runtime dependency graph;
it was stopped before test execution to preserve the remaining 18 GiB
of local disk. The mounted test above exercised the real host entrypoint
and is the completed verification; no server unit-test result is claimed.
Docs, ADR, FFA and architecture dependency checks passed.

**P7 async native read authority, 2026-12-22.** Leptos
`Resource` starts its asynchronous computation on the configured executor;
the Tokio task-local RBAC state is not inherited just by cloning the
Leptos request parts. The shared server-only
`rustok_api::request::NativeReadScope` requires an explicit host admission:
a canonical native HTTP POST or an admitted document GET continuation.
The latter restores the original direct request scope using the same
non-renewable lifetime/invalidation state as artifact callback captures,
masks host-global authority and reuses the canonical native HTTP validator
against the actual request both before and after the operation. Refusal
discards even the computed result. It cannot grant permissions, create a
new request, authorize a mutation or replace the outer buffered response
check. See the [server document boundary](../../apps/server/docs/README.md#embedded-admin-native-document-authority)
and [API contract](../../crates/libs/rustok-api/docs/README.md).

The new generated local and FBA native list, detail and settings adapters
use the host's scope around their existing owner read, as does embedded
Admin module navigation. The normal native HTTP and standalone GraphQL
paths retain their original selection; no failed protected read switches
transport. The server-feature API suite passed 159/159, including
missing/crossed admission, detached task execution and post-read result
discard. The generated test adds real owner record list/detail reads from
a Leptos async resource with a test continuation; admitted HTML includes
the record and refused/missing authority must exclude it from both HTML
and serialized resource data. The production host regression uses the
actual original canonical scope and durable session revocation. These
are separate verification levels; the protected mounted document remains
deferred until the Auth marker, owner policy/revision and browser handoff
can be verified together.

Both generated packages were produced without manual edits from the same
source snapshot, with matching `scaffold` and `module new` previews.
The local and FBA native/SSR suites passed 17/17 and 18/18 respectively
(SQLite). The async resource test deliberately suspends the eagerly polled
future before verifying executor-task execution; both list and detail read
the real generated owner, and both the missing-provider and post-read-refused
cases exclude the protected title from the complete response, including
Leptos serialized resource chunks. The positive case renders both titles.
The host continuation in these generated tests is a fixture, not the
production credential validator. The scaffold suite passed 97 tests,
two ignored. The verification exposed a reused `xtask` executable
pointing at an earlier disposable checkout because the binary embeds
`CARGO_MANIFEST_DIR`. The matrix now builds its CLI in a scratch-scoped
target and reuses the shared target only for owner builds/tests; a regression
checks that the CLI build and execution select the same isolated location.
The Next Admin route/browser scenario for the local record owner passed
1/1 against the fixture API with both generated packages present.
The real server was also built and its 24 focused tests passed on the
reduced `redis-cache,mod-translation` profile: the direct credential
regression restored the exact scope in an independent Tokio task, refused
a changed bearer before polling, revoked the real SQLite session during
a read and discarded its computed result, and refused use after completion.
Native HTTP admission/marker dispatch and all 20 request-scope tests
passed, including detached cancellation, credential substitution and
grant drift. Two additional durable checks passed for uncovered static
grants and inactive tenants. Docs, ADR, FFA, dependency guard and CodeGraph
call-path review passed. The broad API-surface verifier still reports the
pre-existing Commerce Shipping `error.retryable` mapping discrepancy, which
is outside this slice. This is not a new mounted PostgreSQL or protected
browser-hydration run.

**P7 browser document Auth handoff, 2026-12-22.** The server's
nonce-bound Auth marker now has an actual browser consumer. The
Auth-owned `DocumentAuthHandoff` observes the canonical bootstrap provider
after independent cookie restoration. The nested interactive App reuses
that provider. Pending restoration is not admission; comparison occurs
only at a settled initial observation. Failure/mismatch or subsequent
scope generation/projection invalidation permanently retires the handoff,
and owner-policy/data consumers can retire it explicitly. A later valid
credential may fetch fresh owner data but cannot revive data from the old
document. Malformed markers refuse. The body diagnostic indicates only
the comparison result and is never an authorization input.

The Auth owner tests passed 89/89 (SSR) with 4/4 external consumers and
61/61 default with 2/2 consumers. This includes a real one-shot pending
transition, admission, explicit policy retirement, malformed/wrong-nonce
refusal and later generation retirement/reappearance. The generated
embedded hydration WASM library compiled with the current Auth owner and
initial document bootstrap. Its diagnostic run against the previously
accepted native document host (PostgreSQL 18.7, Chromium) passed 1/1
(40.1 seconds), including one browser refresh, guest DOM identity,
real same-actor cookie lineage replacement while the bundle was paused,
terminal retirement followed by fresh authorized native reads, admission
of a genuinely new document, and sign-out invalidation. A clean current native host rebuild with both scaffold
profiles generated and only the local-record owner selected passed the same
live PostgreSQL 18.7 / Chromium scenario 1/1 (32.3 seconds; 32.9 total).
The current `NativeReadScope`-wrapped list/detail and existing native
edit/publication and module disable/recovery all passed. Both builds used
the actual generated owner without manual edits. The debug server SHA-256
was `6c1c2066302aed222a346cfa9a8314bf46889e2f90b9a562ec1137a68a4adfe0`
and staged hydration WASM SHA-256 was
`e88e1f84981be2e4f20d611b119967d32429b85b5ee73245a813beca651ba763`.
The shared Cargo target initially reused a stale API artifact from an
older generated workspace; a targeted clean of API/Auth UI artifacts and
rebuild corrected the verification input. One initial live attempt
refused the bootstrap toggle while the durable RBAC generation watchdog
invalidated its snapshot, before hydration. A new disposable database and
complete scenario passed; no mutation retry or weakened authorization was
introduced. Docs, ADR, FFA, dependency guard and CodeGraph call-path
checks passed. The protected SSR record content remains
deferred: the next handoff must compare the exact revisioned Modules
policy and owner read projection (record/list identity, membership,
order, locale and revisions), and may hydrate the protected DOM only
after those checks. A successful Auth comparison alone does not permit
reuse of protected initial data. This is a prerequisite of P7, not a
claim that protected record hydration has been completed.

**P7 Modules document-policy observation, 2026-12-22.** The
`ModuleEffectivePolicyReader::resolve_document_policy` contract
returns a minimal `ModuleDocumentPolicyProjection`: sorted enabled slugs
and an opaque tenant/nonce-bound digest of the same owner policy revision
and bracketed durable composition, lifecycle cursor and static intent
generation. A provider with only the ordinary view or cached availability
cannot supply this observation. Neither the raw owner evidence, disabled
identities nor denial reasons are published. The mounted server obtains
the projection inside the admitted document request; the browser reads it
independently after Auth handoff through the direct-only native
`admin/document-module-policy` function, with a private/no-store result.
No ambient cookie or marker provides native read authority. An unavailable
or changed response retires the handoff without changing the current
session. The matched projection is point-in-time evidence under the
still-current Auth observation and is not authorization for owner data.

The API tests passed 162/162 with server features and 94/94 without them,
including tenant/nonce/revision separation, canonical ordering, malformed
projection refusal and unsupported provider refusal. The reduced server
passed 9/9 effective-policy tests, including a real SQLite Modules owner
with durable disable/re-enable, a previously filled TTL cache, stable
repeated observations, separate tenants and corrupted/missing composition
refusal. The rebuilt embedded server and WASM passed the mounted
PostgreSQL 18.7 / Chromium matrix 1/1 (49.9 seconds; 51.6 total) against
the previously generated, unedited local-record module selected in the
composition. The browser independently matched the original policy once;
the response contained only the opaque binding and enabled slugs with
no-store. An ambient cookie and an oversized nonce were refused. Replacing
the same actor's session prevented even starting the policy read. With the
same direct session and browser assets paused, owner disable/re-enable
restored the exact enabled set but the now-different owner marker retired
the original document. The next genuine document matched. A deliberately
injected 503 on the comparison request retired the observation without
automatic replay after recovery; fresh authorized owner reads still
worked, and a new document matched. Guest DOM identity, native editing/
publication, owner disable/recovery, sign-out and revoked-cookie rejection
remained green. The initial browser compilation exposed the same shared
Cargo target stale-API artifact from an earlier workspace; a targeted
WASM API clean and full rebuild fixed the test input (6m30s). The native
server build succeeded (18m05s), SHA-256
`a242297cc4307aa9dd9aa263bb0abefa666d9469b7e986b9da985b8017b2a0a7`;
staged WASM SHA-256
`ecce0e74c5af6241d7d1e10b575c68ecbdfaf6ae11475971d1ff8562d8926107`.
The protected record HTML and serialized owner resources remain deferred;
the exact owner read projection and actual protected SSR hydration are
still required.

**P7 exact native owner read projection, 2026-12-22.** The
browser-safe `DocumentReadProjection<T>` and server-only
`NativeReadScope::observe_document_read` bind the actual typed input and
complete ordered owner response to the original nonce, trusted direct
tenant/actor/session, module operation, requested and fallback locale.
The observer calls the existing owner read once, inside the original
scope; a refusal after the read discards the entire projection. The
binding is comparison-only and no raw identity metadata is returned.
The fresh result must match both the original binding and exact initial
typed value, with independent Auth and Modules continuity. The
generated local and FBA Admin facade now offers native-only no-store
list/detail comparison operations using the same ordinary owner reads,
without a new storage model or transport fallback. The full response
covers membership, order, count, actual page size, ids, revisions,
publication, titles and localized copies. The generated owner list already
loads count, membership and copies under a single snapshot (PostgreSQL
repeatable-read, SQLite transaction).

Final API tests passed 166/166 with server features and 97/97 without them.
Scaffold unit tests passed 102 with two ignored. The initial focused
Next Admin browser fixture passed 1/1; Rust compilation found a test
name-shadowing error (Leptos Action versus the platform permission Action)
and the scaffold source was corrected. The final focused matrix used
freshly generated, unedited local and FBA Admin packages (source snapshot
`3787f4605f73934c3a13719c40ab0a1156e8f713c7f831b6f0c83b3d15cbb7eb`).
It passed 19/19 local and 20/20 FBA SSR/native tests on SQLite; both
opt-in PostgreSQL 18.7 tests also passed (2/2 profiles, two disposable
databases per profile for native and async SSR observations).
A fresh read by the same actor with a changed session refused initial
reuse; foreign tenant, non-direct OAuth, missing scope, invalid nonce,
owner denial and disabled module refused the read. The list's unchanged
visible record with increased total,
different membership/page, changed query/locale and restored title with
a newer revision did not match. The real owner HTTP page/detail matched
the exact async SSR result, and a fixture scope's post-read refusal
omitted both the protected title and binding from HTML/resource chunks.
The Next Admin fixture browser passed 1/1 again (28.6 seconds; 1.3 minutes
total), exercising its existing GraphQL/BFF client, not native protected
hydration. The comparator was tightened to use canonical serialized wire
equality, not a consumer's potentially lossy `PartialEq`; a custom
identity-only equality regression proved that changed payload fields
cannot be accepted. Only the shared API was updated in the retained
generated workspace. Both unedited packages then rebuilt and passed the
same 39 SQLite and 2 PostgreSQL profile tests again (four isolated
PostgreSQL databases); both final `wasm32-unknown-unknown` hydrate
packages compiled, and their normal browser dependency trees contained
neither owner runtime nor SeaORM/SQLx. The disposable PostgreSQL servers
were stopped. Docs/ADR/FFA/dependency gates and CodeGraph scope/call-path
checks passed.
Mounted protected SSR remains deferred until the host consumes the
admitted policy and actual owner projection, rejects stale initial HTML
and resource payloads, and demonstrably hydrates the original protected
DOM.

**P7 protected document composition, 2026-12-22.** The generated
Admin record owner declares `protected_document_subpath = "records"`
and exports its document read from the transport facade. The selected
host registers that exact child path through the existing module manifest
and registry, not a hardcoded fixture slug or a parallel Admin page. A
prepared document is limited to the exact child URL without a query
string; other documents keep the non-secret deferred shell. The server
performs the read using the original request Parts, admitted direct
Auth snapshot, uncached Modules decision and existing
`NativeReadScope`. The real App uses the exact policy and request-local typed
owner projection to render the existing owner workspace, without a
second owner query or Leptos serializing a protected Resource. The server
refuses release if the exact owner route did not consume the seed.

The initial authorized protected HTML is inert and hidden. Browser
preflight retains one canonical Auth owner across the disjoint reactive
roots; after independent Auth restoration it compares the Modules
projection, the exact typed owner read and then rechecks the Modules
projection (to refuse lifecycle ABA during the read). Only the matched
document can hydrate the original App DOM. Failure clears the initial HTML
and serialized owner data and mounts a normal fresh interactive App under
the same Auth owner rather than hydrating stale data. Subsequent
filter/refresh/scope changes retire the one-shot seed and use fresh owner
reads. No default protected routes are opted in.

The initial UI Core (54), manifest (21) and scaffold (102, two ignored)
tests passed. The first generation correctly refused owner preparation
in the FFA library facade; moving it to the owner transport layer and
regenerating both profiles passed the architecture check. The real
embedded server/WASM and protected DOM identity/retirement matrix passed
two consecutive unmodified Chromium runs on PostgreSQL 18.7 (1/1 each,
each approximately 1.3 minutes), after generating the localized dual
owner from scratch. The server-side read seed now allows exact request-local
replay during Leptos resource discovery; the browser seed remains one-shot.
The 55 UI Core unit tests passed. A genuinely reduced binary also exposed
unselected domain grants being classified as core: the RBAC owner now
completes ownership for absent legacy resources and binds Content's
orchestration permissions to Blog/Forum. All eight scoped RBAC
module-availability unit tests passed. REST, GraphQL and direct-cookie
login/refresh receipts matched the native active projection. The actual
SSR login field and protected record node retained their DOM identity
under hydration; ordinary owner requests were not substituted for the
initial exact comparison. Interactive filters, tampered initial value,
same-actor replaced session, policy disable/re-enable ABA (including
during the owner read), unavailable comparison, and changed owner
revision all exercised fresh reads or terminal retirement. Native
edit/publication, module disable/re-enable and revoked cookie refusals
passed. One earlier replacement-session run retired correctly but failed
to reload records; the subsequent diagnostic run and two unmodified
runs passed all original assertions. The intermittent load failure was
not reproduced or explained. The subsequent two-process `--replica` profile passed 1/1 on PostgreSQL
18.7. An actual protected SSR GET committed a successor cookie on one host;
discarding that response and replaying the original envelope on the other
host returned the same successor, with a new nonce-bound marker and the
real owner record. A BFF refresh and lost-response retry in the reverse
direction also returned the same successor and verified actor/lineage.
The ordinary Chromium hydration/retirement matrix remained green.
This is HTTP/BFF retry evidence on identical builds, not browser-process
failover, mixed-version rolling deployment or late cookie delivery.
Default CSR changes and independent-package lifecycle acceptance remain
separate.

**P7 opt-in embedded Admin release client assets, 2026-12-22.** Fresh
localized dual-owner generation exposed that registration did not add its
native feature to the release opt-ins. Registration now validates that
entry and the manifest/worker release planners refuse omitted declared
modules. Manifest tests passed 31/31, the scaffold suite passed 102 with
two ignored, and native worker plan tests passed 5/5. The digest-checked
composition selected the generated owner for both `admin-hydrate` and
`server-hydrate`; the normal CSR recipe and offline checks remain intact.
The offline locked WASM release, exact wasm-bindgen 0.2.130 and digest-pinned
Binaryen 131 packer produced a 35,043,150-byte WASM, with JS and snippets
under one SHA-256 fingerprint. The optimized native server compiled after
aligning document admission with the same package validator; its focused
complete-fingerprint regression passed 1/1. When invoked
with the local browser-smoke database, it correctly refused production
startup. No security controls were relaxed. The actual optimized client
bundle then passed the full `--release-assets --replica` Chromium matrix
1/1 (1.2 minutes) against two real debug native hosts on PostgreSQL 18.7:
fingerprinted JS/WASM paths, immutable cache/ETag/304, CSS no-cache, unknown
fingerprint 404, protected and guest DOM identity, stale session/policy/data
retirement, native owner operations and exact committed SSR/BFF cookie
retry. This closes the packaged-client evidence for the explicit records
profile, not a production runtime or general rollout qualification. The
latter requires a migration-prepared nonlocal database, independent JWT
authority and rollback witness, HTTPS and enabled rate limits. Mixed-version
routing, browser-process failover and late cookie delivery remain open.

**Preview evidence, 2026-12-19.** Both commands produced matching previews
for headless identity, local records, embedded publication (headless and
dual), local records with service and publication with service (storefront
and dual). Both rejected `--connector`, a missing entity for `--fba-resource`
and mismatched admin and service resources. The scoped options and backend
renderer suites passed 17 and 11 tests respectively. These checks cover
planning and rendering only. The new acceptance cases above remain open.

### Blog reference transfer assessment

The intended result is a reusable native-module engineering standard derived
from Blog. A minimal compiling identity is only its starting point. Generator
unit counts and generated-crate compilation do not establish transfer of Blog's
domain, persistence, localization or FBA guarantees.

The semantic source contract is the
[native reference ADR](../../DECISIONS/2026-09-18-canonical-native-module-reference-contract.md).
Blog itself remains a bounded source reference with pending execution evidence,
as stated by its [owner plan](../../crates/modules/rustok-blog/docs/implementation-plan.md).
Its comments-consumer registry is `boundary_ready`, not `transport_verified`.

| Reference dimension | Transferred today | Required before claiming the reusable standard |
| --- | --- | --- |
| Responsibility layout and ownership | Thin facade, runtime module, internal tests, optional pure core/model/transport/UI; unused slots omitted | Keep private persistence and owner boundaries checked as actual responsibilities are added |
| Database independence | The identity profile omits storage. The localized record profile generates schema and migrations. | Test owner invariants with real migrations on PostgreSQL and SQLite, including separate PostgreSQL contention evidence. |
| Semantic invariants | Documented platform rules; the semantic verifier is still Blog-specific | Apply tenant authority, explicit Patch, mandatory edit CAS, lifecycle, safe errors, deterministic pagination and derived-revision rules to each applicable owner operation |
| FFA | Source separation, explicit transport selection, executable unavailable-path tests | Real command/view-model tests, functional owner transports, mounted routes and Leptos/Next capability parity |
| UI localization | Shared Fluent declaration and generated catalog/variable-parity tests | Host effective locale, parameter-bearing message behavior, no hardcoded language branches and actual localized UI evidence |
| Content localization | The record profiles supply localized titles and fallback. Identity alone has no schema. | Verify requested, effective and available locales, read-only fallback and tenant content languages independent of interface catalogs. |
| FBA | The record service profile emits published ports and adapters. | Verify each real consumer, context, error, retry and fallback case under the [public contract migration](#public-contract-migration). |
| Test coverage | Generator fault tests, goldens, metadata/docs, catalog and unavailable-facade tests | Applicable domain/property, SQL/migration, tenant/security, concurrency, atomic-event, transport, runtime and browser/client tests with retained execution evidence |

Do not mechanically copy Blog's posts, categories, permission names, migration
history or Comments integrations. Extract the invariant and test contract into
the existing tooling/owner boundaries, then instantiate it for real module
requirements. Empty layers and passing placeholder tests remain forbidden.

Library reuse follows the existing owners, not a mandatory dependency bundle.
The minimal identity's direct backend dependencies are `rustok-core`, `async-trait` and
`sea-orm-migration`; each generated UI package directly uses `leptos`,
`rustok-ui-i18n` and `rustok-ui-transport`. Real capabilities then reuse:

| Implemented concern | Canonical library boundary |
| --- | --- |
| Persistence and tests | SeaORM / SeaORM Migration, `MigrationSource`, existing `rustok-test-utils` facilities; owner-private mappings and dialect adapters |
| Backend contracts and runtime | `rustok-api` for typed context/errors/ports, `rustok-runtime` for runtime composition, `rustok-web` only at HTTP adapters, `rustok-fba` for descriptors |
| Events and observability | `rustok-events` contracts, selected transactional writer and `rustok-telemetry` |
| FFA commands, routes and transport | Pure owner core/model, `rustok-ui-core`, `leptos-ui-routing`, `rustok-ui-transport`, `rustok-graphql` for an implemented headless adapter |
| Visual controls, forms and tables | Canonical `rustok-ui`/`rustok-ui-leptos`, grid and forms libraries, design tokens and UI Workbench |
| Localization | `rustok-ui-i18n` for interface catalogs; `rustok-api` locale types and tenant-owned locale policy for runtime/content provenance |

The [backend foundations](../../docs/backend/module-backend-architecture.md),
[FFA/UI contract](../../docs/UI/module-package-architecture.md) and
[i18n contract](../../docs/architecture/i18n.md) remain authoritative. No unused
library, repository abstraction, UI control or provider registry is generated
solely to populate this table.

The bounded reference recheck on 2026-11-03 found:

- Both Blog layout entrypoints run the same generic lint and strict reference
  profile. The generic lint recognizes the public root composed in `ui/mod.rs`.
  Its fixture suite passed 55 tests with two Windows symlink-privilege skips.
- The reference and FBA verifiers share the Comments projection wiring check.
  It verifies that registration injects the transactional outbox bus and that
  restart and replay create a bus against the correct connection. This replaced
  stale markers for the one-argument constructor. `verify:module-reference-contract`
  and the `verify:blog:fba` static chain passed.
- Some Blog PostgreSQL tests return without exercising PostgreSQL when
  `RUSTOK_BLOG_TEST_DATABASE_URL` is absent. Green ordinary test output must not
  be recorded as configured database/concurrency/restart execution evidence.
- Blog has nonreference examples that must not propagate: hardcoded Russian/
  English grid labels in `admin/src/core/presentation.rs`, hardcoded Next form
  labels, and Search page/filter/offset construction in
  `storefront/src/ui/leptos.rs` instead of the pure core/transport boundary.
- Fallback-text editor hydration retains the requested locale in the inspected
  UI source chain. A focused native/GraphQL/client regression is required to
  determine whether saving can relabel fallback text; this review did not
  reproduce a database/browser failure and does not treat the risk as proven.

This comparison records static checks and verifier fixtures. The Blog and
reference-tooling owners track execution of the Rust, database and browser
suites and the remaining semantic gaps.

The [2026-11-05 Blog acceptance review](https://github.com/RusTokRs/RusTok/blob/9369ab056d95b0c2d10a506ad2b968a4f8cb0645/crates/modules/rustok-blog/docs/implementation-plan.md#reference-readiness-review-2026-11-05)
is the current prerequisite for full Blog-derived scaffold extraction. It
confirmed source-layout/reference guards but found executable locale-filter,
category response-atomicity and long-locale event/rollback defects. The owner
has corrected those bounded paths and records exact tests separately. Actual
prerequisite migrations and PostgreSQL contention/restart scenarios have passed.
Fly owner ports, localized canonical UI controls, partial editor commands and
both reaction surfaces are implemented; their scoped execution record remains
with Blog. Mounted editor/browser/accessibility parity, shared Page Builder
admission and version policy, and creation replay after a lost acknowledgement
still block complete reference acceptance. Do not copy
the complete Blog or promote generated capability readiness until those gates
are closed. The existing generic file-layout lint remains reusable now.

The same source-layout lint was run against the existing `pages` module.
Publish metadata validation passed. Layout lint reported 41 diagnostics,
including follow-on errors from missing files. The main gaps were exposed
SeaORM entities consumed by `rustok-starter`, noncanonical backend source slots,
Leptos admin composition in the crate facade, legacy contract test wiring, and
missing `next_package` declarations for existing Next.js packages. The Pages
owner's locale, revision and restart harnesses provide a second use case for
the planned capability-based semantic checks. The Next.js owner suites passed
nine admin tests and eight storefront tests. Database and browser evidence
remain separate verification gates.

### Native generator implementation

| Boundary | Current implementation | Remaining gap |
| --- | --- | --- |
| Input | Native profile; normalized slug; unknown, repeated and conflicting flags rejected; metadata escaped; typed composition identity and Cargo key collisions rejected | Extend systematic boundary/size and identity collision cases to the remaining registration surfaces |
| Backend | Minimal `RusToKModule`/`MigrationSource`, contract tests and owner docs; no invented domain operations | Generated source and selected composition must compile in isolated verification |
| Persistence | `--with-db --entity <name>` selects a tenant-owned record and localized titles; `--no-db` emits no schema | Extend the executable example to lifecycle, authorization and durable projection effects |
| UI | Identity drafts stay unmounted. Persisted profiles can mount record operations in Leptos and Next.js. | Verify effective locale, denial, withdrawal and action parity for each claimed profile. |
| Planning | Parse TOML keys, Markdown sections and Rust registry syntax before inserting only new bytes. Verify required entries and show unified diffs with apply preconditions in dry-run | Extend negative coverage for remaining input boundaries |
| Apply | Workspace-wide lock, versioned journal, original backups before apply, and no-clobber source writes. Recovery verified on Windows and Linux. | External writers can still race |
| Recovery | New process resumes rollback or finishes committed cleanup; changed targets and foreign files are preserved; a retained CLI runs without Cargo | Ambiguous claims and conflicting edits require manual reconciliation |
| Governance | Crate rustdoc includes owner API; plans declare FFA/FBA and release/data readiness; central plan and readiness indexes updated | Indexes must remain tested as projections; a new identity has no verified release/rollback execution |
| Verification | Unit and negative tests, four file-tree goldens, and shared source lint on each rendered mode in a temporary workspace | The full matrix compiles the generated packages in a disposable checkout. See the profile evidence below for runtime and distribution coverage. |

The initial Windows baseline was 175 passing and three failing `xtask` tests.
All failures were LF renderer output compared with CRLF golden files.
Golden files now have an explicit LF Git attribute. This is a portability fix,
not evidence that generated business functionality exists.

This change also fixes suffix/comment module-key collisions, missing registration
anchors/files returning false success, omitted owner documentation/indexes,
stale-plan overwrites, unconditional recursive rollback deletion, and restoration
after an injected partial write. The shared docs validator also parses padded
table headers/alignment as presentation rather than duplicate module identities.
Source and test evidence do not establish full
production readiness.

The obsolete host-UI mount helpers and their three helper-only tests were removed:
they had no runtime caller and contradicted the accepted unmounted-draft contract.
Current tests exercise the actual planner, registration and rollback boundaries.

### Blog structure extraction

The persisted record integration suite now follows the reference suite's thin
entrypoint. `tests/record/main.rs` declares lifecycle, rollback, migration fixtures
and capability scenarios. Each case still executes through the same `record`
Cargo target. The optional PostgreSQL case is selected as
`lifecycle::postgres_localized_publication_reaches_search`.

The [Blog file review](https://github.com/RusTokRs/RusTok/blob/9369ab056d95b0c2d10a506ad2b968a4f8cb0645/crates/modules/rustok-blog/docs/implementation-plan.md#file-by-file-structure-review-2026-12-01)
records the reference findings and remaining behavior gates. The scaffold source
inventory checked all 113 current generator files, including all 86 templates.
Each template has a renderer reference. The headless profile retains its minimal
runtime and adds files when an actual responsibility requires them.

`cargo test -p xtask --locked --offline` passed 259 tests with four ignored.
The persisted admin scaffold applied in an isolated source copy and passed the
shared architecture lint and publish metadata checks. The generated `record`
test build reached the same existing SeaORM errors in
`rustok-modules/src/security_epoch.rs` as the Blog library test build.

## Ordered work and acceptance gates

Complete each gate with retained commands/results before promoting its status.
Each increment must preserve one native generator and leave generated identities
explicitly incomplete until their owner functionality is implemented.

### 1. Safe filesystem mutation — P0, verified

Owner: platform tooling. Prerequisite: the current preflight/rollback fixes.

- [x] Capture the exact original registration bytes in the plan and reject stale targets.
- [x] Claim the module directory exclusively and create source files with create-new semantics.
- [x] Restore only our writes; preserve external edits and files, report incomplete rollback.
- [x] Keep injected partial writes private and verify that recovery cleans staging.
- [x] Define the [workspace lock and process-interruption contract](../../DECISIONS/2026-11-03-native-scaffold-recovery.md).
- [x] Implement workspace-wide exclusion, versioned recovery state, and standalone
  recovery. Verify contention across slugs, interrupted apply/validation/rollback/
  commit, conflict preservation, read-only targets, junction rejection, and retry
  after Windows denies replacement of an open manifest.
- [x] Run the process recovery suite on Linux and verify apply and recovery on a
  filesystem that runs out of space during the operation.

Exit: an interrupted or repeated operation either preserves/restores all original
bytes or leaves a durable actionable recovery state. No foreign file is deleted
and no incomplete attempt reports success. This gate blocks production approval.

### 2. Complete, reviewable registration — P1, in progress

Owner: platform tooling with server/distribution composition owners.

- [x] Resolve existing module identities through parsed TOML keys.
- [x] Require server/distribution inputs when default composition is requested.
- [x] Check planned workspace membership/dependency, module identity,
  server/distribution features and registry entry even with `--skip-validate`.
- [x] Generate required owner readiness blocks and both central readiness/plan projections.
- [x] Replace TOML anchors with parser-backed insertions. Support quoted keys,
  dotted and inline tables, reordered sections, mixed line endings, EOF tables
  and comments without rewriting existing bytes. Reject occupied feature and
  dependency keys, conflicting composition identities and excluded workspace
  paths. Verify exact planned host feature edges before apply.
- Windows TOML evidence. The `xtask` suite passed 212 tests with one subprocess
  entrypoint ignored by the top-level runner. The regression fixtures compare
  exact output bytes across all four edited TOML files and verify that rejected
  plans preserve every registration input. A disposable Cargo workspace verified
  literal exclusions, explicit member precedence and case-sensitive glob matching
  with `cargo metadata --no-deps`.
  Headless and dual CLI previews were repeatable, matched the original file
  hashes and passed `git apply --check`. Tests and CLI used cached locked
  dependencies because a concurrent Cargo run held the shared build lock.
- [x] Locate Markdown tables by section and column names and UI entries by
  section and link identity. Use the same GFM parser for inventory and
  navigation checks. Find the distribution registry function and promotion
  tail in Rust syntax and verify the feature-gated statement before apply.
- Windows Markdown and Rust evidence. `cargo test -p xtask --locked --offline`
  passed 213 tests with the subprocess entrypoint ignored by the top-level
  runner. Regression fixtures cover fenced examples, HTML comments, duplicate
  sections and identities, mixed line endings, BOM and shebang prefixes, and
  a multiline promotion call. The existing rollback and recovery tests passed.
  The central registry and domain index now render the formerly detached rows
  inside their tables. `validate-manifest` passed for all
  65 modules, and `module validate blog` passed with the shared parser.
  Headless and dual previews passed `git apply --check` and matched the
  original file hashes.
- [x] Preview actual content changes and preconditions. Verify repeated preview
  stability and byte-for-byte workspace immutability.
- Windows evidence for preview. All 207 `xtask` tests passed. Repeated headless
  and dual CLI previews produced identical bytes and passed `git apply --check`.
  Each reported SHA-256 matched its current registration file. The preview
  left source files and scaffold control state untouched.
- Preview and apply now reject occupied native crate, Next Admin package and
  mounted dashboard route directories and report missing parents. A dual draft
  still allows an existing dashboard route because it generates no route files
  there. The transaction rechecks directory prerequisites and claims directories
  exclusively to protect changes made after planning.
- Linux evidence. `cargo test -p xtask --locked --offline` passed 257 tests
  with four ignored. The mounted admin fixture rejects each missing
  registration input even with `--skip-validate`, and applies and rolls back
  the full generated plan with byte-for-byte recovery of host files.
  The `--skip-server-wire` fixture verifies all four UI selections without
  server or distribution registration inputs. Repeated CLI previews were
  byte-identical and passed `git apply --check` for all four UI selections and
  the mounted record admin profile. `xtask validate-manifest` passed for all 65
  module manifests.
- Next Admin TypeScript registration now inserts both aliases into the parsed
  `compilerOptions.paths` object and preserves the surrounding source bytes.
  Linux regression tests cover an unrelated `paths` object, empty and compact
  objects, CRLF, both alias collisions, duplicate fields and invalid mappings.
  `cargo test -p xtask --locked --offline` passed 259 tests with four ignored.
  The mounted Next Admin CLI preview was repeatable and passed `git apply --check`.
- [ ] Finish negative coverage for conflicting identities and malformed content
  across the registration files.

Exit: either every requested registration is present exactly once and matches
the owner identity, or planning fails without modifying repository files.
Neither skip flag may turn an incomplete plan into successful registration.

### 3. Reproducible generated-source verification — P1, in progress

Owner: platform tooling. Prerequisites: gates 1 and 2 for production sign-off;
read-only and disposable-fixture verification can proceed earlier.

The [executable scaffold decision](../../DECISIONS/2026-11-26-executable-native-module-scaffolding.md)
extends the identity generator with explicit working capabilities. The first
persisted mode is `--with-db --entity <name>`. It emits private tenant-scoped
tables, a registered migration, locale provenance and a revision-checked write
service. A write failure rolls back the base revision and localized copy together.

On 2026-11-26 an isolated Windows checkout generated
`scaffold_localized_proof` with `--with-db --entity reference_item --no-ui`.
The live scaffold passed canonical layout and publish metadata checks.
`cargo test -p rustok-scaffold-localized-proof --locked --offline --lib --test record`
passed the two owner package checks and both SQLite service scenarios.
The opt-in owner contract test passed on a disposable PostgreSQL 16.13 cluster.
The PostgreSQL case was rendered from the same scenario template into the
generated package after adding that platform-independent test entrypoint.
`cargo test -p xtask --locked --offline scaffold::` passed 77 tests and ignored
the subprocess harness entrypoint.

The persisted mode now generates draft creation, tenant-wide owner
authorization, publication and withdrawal, a localized Search source and an
optional host cache adapter. The owner writes its Search refresh request
through the platform Outbox in the transaction for the published change.

The isolated `scaffold_ready_proof` generation passed module lint and manifest
validation. Its two library checks and three SQLite scenarios passed. The
generated `postgres_localized_publication_reaches_search` scenario passed on
PostgreSQL 16.13. It replays persisted envelopes through the actual Search
listener and queries through the storefront audience executor. It covers denied
undeclared scope, tenant isolation, a locale longer than 16 characters, edited
and removed Search results, and live-revision cache invalidation. The cache runs
against the canonical in-memory backend in this fixture.
The isolated `scaffold_product_kind_proof` run repeated the PostgreSQL scenario
with `--entity product` to prove owner-local entity names stay separate from
Commerce facet, channel and link ownership.

The GitHub workflow invokes the same matrix with a PostgreSQL service. Live host
module and channel admission, relational Index, and executable external command
and UI adapters remain to be integrated. Independent FBA deployment follows the
embedded capabilities.

The Windows `cargo xtask module verify-scaffold --offline` run passed with a
private PostgreSQL 16.13 cluster. It exercised the four scaffold modes, CLI
attachment, the localized publication contract, CSR/hydrate/SSR UI package
tests, and selected distribution registration with defaults disabled. The
entity-name collision and scoped source rebuild were also verified separately
against the newly generated PostgreSQL owner.

#### Executable admin reference

Generate a knowledge-base owner in a disposable workspace and mount its
admin package in both Leptos and Next Admin. Use Blog for module composition,
navigation and editor boundaries. The reference is complete when an operator
can manage localized records and module settings in the running admin hosts.

| Surface | Generated behavior | Required verification |
| --- | --- | --- |
| Sidebar and routes | Declare the root and work-page subentries through the [module manifest](../../docs/modules/manifest.md#what-cargo-xtask-module-validate-checks). Mount the package through each host's registry. Provide entries for records and settings in the module menu. Show settings to an authorized operator through the host's settings navigation. | Enable the module, open each entry, follow deep links and switch language. Verify tenant-disabled and unauthorized navigation and direct-route admission in both hosts. |
| Work page | Use `rustok-grid` in Leptos and `DataTableShell` in Next. The owner list query filters, sorts and counts the full tenant-scoped result before paging. The page provides text and publication filters, stable sort, pagination, row actions and loading, empty, failure and forbidden states. | Seed several pages. Verify filter and sort changes, totals, URL restoration, tenant isolation and result refresh after mutation. |
| Record editor | Use platform form controls and owner validation for creation, explicit-locale edit, publication and withdrawal. Show the requested and effective content locales when fallback applies. | Create a record, add a translation, reload, publish and withdraw through native and GraphQL entrypoints. Verify stale revisions and denied or failed writes surface consistently in both clients. |
| Settings page and submenu | Give the module a settings route with named sections backed by the [native settings contract](../../docs/architecture/settings.md#staticnative-module-settings). Generate a typed list default and a public discovery policy backed by their real consumers. Use the shared settings owner for revision-checked saves and scope access per tenant and actor. | Save a list default and observe a changed default page size. Change discovery policy and observe the public read path. Reload to verify persisted values, then exercise validation, conflicting revisions and insufficient permissions. |
| Localization | Use the host's effective UI locale and module-owned Fluent catalogs for menu and submenu labels, breadcrumbs, table headings, state messages, form help and settings. Keep localized record titles on the owner translation path. A selected localized setting value uses the platform setting-value translation contract. | Switch between English and Russian, follow the same route, and independently select and save a record translation. For localized setting values, verify their read and write locale independently of UI language. |

Build the owner list query and mounted admin flow before certifying the
reference. Its verification must launch both hosts and exercise the generated
routes as an operator. The current render-only Leptos profiles establish package
shape and compilation. Relational Index and the operational CLI are also part of
the complete rich reference. Independent FBA deployment follows the embedded
reference. The compact profile keeps its existing identity and selected
capabilities.

The owner list query is implemented in the persisted profile. It authorizes
`List`, applies Search-owned title matching across stored translations and publication
filters before pagination, and returns the count and localized rows from one
database snapshot. The manifest declares `admin_page_size`; the owner reads
its tenant value through the platform settings-reader port when the request
omits a page size.

The generated `scaffold_table_proof` owner passed manifest and source-layout
validation, the SQLite record suite, and its PostgreSQL 16.13 contract. The
list scenario tests multiple pages, literal `%`, Cyrillic title matching,
fallback display, tenant and permission scope, and default page size changes
through a test implementation of the settings port. The later P7 shared live Admin evidence above verifies the real settings
write flow and both mounted document/browser hosts; embedded hydration
remains separate.

The generated `scaffold_search_table_proof` compiled with GraphQL and ran the
owner list scenario on SQLite and PostgreSQL 18.6. This also exercised the
standalone Outbox and owner migrations on a fresh PostgreSQL database. The
list scenario ran independently of the generated full `record` suite, whose
`rustok-modules` test dependency failed to compile in `security_epoch.rs`.

### Executable storefront reference

A persisted `--ui storefront` generates both public UI packages and their
host registrations. With `--admin-resource`, `--ui dual` mounts all four
packages. The public route is `/{locale}/modules/<segment>` in both hosts. It
uses real GET navigation with independent ranked Search pages and Index cursors.
The module-owned native and GraphQL adapters share the public record reader and
its tenant, publication, discovery and Channel checks. Selecting a result loads
the current record. The module renderer emits one pair of public GraphQL
documents and projects the Leptos message keys into the Next catalogs.

The scaffold matrix now builds the persisted storefront with the admin package
and includes the public GraphQL scenario in the PostgreSQL publication test.
The generated dual workspace passed native layout and manifest validation,
Leptos SSR package tests, Next type checking, and the PostgreSQL publication and
public Search scenario. The PostgreSQL case exercises the generated operation
documents with a fixture Channel port that allows one channel and denies the
others. Full browser sessions through both deployed hosts remain separate.

The persisted profile can now publish the authenticated admin GraphQL
contribution with `--admin-resource <Variant>`. The generator checks the
resource against the platform permission catalog, forwards the GraphQL
feature from the selected server module, and emits namespaced operation documents
with a shared record fragment for the admin clients. The contribution exposes list, detail, draft
creation, localized edit, publication and withdrawal. It derives authority
from the authenticated tenant and actor and keeps edit revisions as decimal
strings across the client boundary.

The generated `scaffold_admin_api_proof` passed layout and manifest validation,
two library checks, five SQLite scenarios, and the PostgreSQL 16.13 scenario.
The GraphQL test executed the generated operation document with the actual
database-backed static module settings reader. It verified default page size,
locale fallback, publication filters, stale revision, missing permissions,
disabled modules and isolation between two enabled tenants. The server build
script independently emitted both GraphQL roots and the runtime factory from
the generated manifest.

The initial persisted admin profile generated a Leptos workspace with
tenant-scoped `rustok-grid` rows, server pagination, and English and Russian
catalogs. The server's configured default page size applies until the
operator explicitly selects a size. The UI facade uses the native server
functions for SSR and hydrate and GraphQL for CSR. Both use the same owner
service, tenant authority and revision parser. The matrix includes the
generated record admin package alongside the four open-ended UI scaffold
profiles.

The generated `scaffold_record_workspace_proof` passed five admin SSR tests.
The native HTTP scenario used the Leptos Axum handler, owner migrations and
database-backed module settings. It exercised default page size, locale
fallback, draft creation, translation, publication, withdrawal, revision
conflict and access denial across tenants. The owner test executed the
corresponding GraphQL documents on SQLite. This fixture also passed layout
and publish metadata checks with a persisted admin and draft storefront,
an owner build without default features, and CSR and hydrate compilation
on `wasm32-unknown-unknown`.

The generated Leptos editor uses platform form controls, tracks unsaved
titles and constructs commands in the framework-neutral core. It opens a
record and its selected translation, creates a draft, saves the title and
toggles publication. It shows requested, effective and available locales.
Creating a missing translation starts with an empty title field and displays
fallback copy as a read-only reference. Known owner refusals use the same
localized messages through both transports. Revision conflicts and
unconfirmed writes require a fresh read before another write.

The generated `scaffold_admin_forms_proof` passed ten SSR-profile tests.
They cover canonical form rendering in Russian, selection of a missing
translation, revisioned command construction, response scope and recovery
after a refused or unconfirmed write. The native HTTP scenario also passed
with the new transport facade present. The generated crate checked with
both WASM profiles, and the scaffold suite passed 79 tests with one ignored.
Interactive host navigation and browser verification remain open.

The static settings owner now exposes an exact module settings projection.
Its settings and revision share the same database snapshot, which also
applies to the existing collection used by operator screens. The generated
contract loads the declared schema from the generated manifest and verifies
that a revisioned settings save reaches the record list through the
database-backed settings reader. The dedicated page and the public
discovery and localized settings sections are pending.

The generated `scaffold_settings_roundtrip` passed the owner and GraphQL
tests on SQLite and the combined PostgreSQL 16.13 scenario. Normalization
used the generated manifest schema. The scenario checked replay, rejected
a stale revision, confirmed tenant-specific page sizes, and overlapped
settings writes with exact and collection reads on PostgreSQL.

The generated Leptos root supports the `settings/records` subpath with a
localized page-size form. Native and GraphQL reads use the same host
settings operator reader and require `modules:manage`. The form submits the
existing `updateModuleSettings` contract for both Leptos profiles. It retains unrelated
settings fields and sends the revision associated with the loaded document.
It disables repeat submission on a stale revision or an unconfirmed write.

The generated `scaffold_admin_settings_ui_proof` passed layout validation,
12 SSR-profile tests and WASM compilation for CSR and hydrate. The
native test called the Leptos HTTP handler with an owner-backed settings
reader and checked missing authentication, missing permission, and the
selected tenant's exact value and revision. The host library checked
with default features disabled.

The persisted admin profile now generates the independent Next Admin
package. It renders a server-paginated table with title and publication
filters, ordering, and URL-backed edit selection. The localized editor and
page-size settings form call GraphQL through the host executor. The
generator projects the same operation documents and UI messages into both
clients.

The generated `scaffold_next_workspace_proof` passed the scoped TypeScript
check. Its operation documents matched the owner documents byte for byte.
The Node checks parsed the record operations and both Fluent projections
and exercised URL filters and localized editor initialization. The
scaffold rollback test verified restoration of the original catalog and
removal of both generated package trees.

The persisted `--ui admin` profile now declares `admin_only` and installs both
host bindings in the same transaction. The sidebar exposes Records, Settings,
and Record settings from the owner Fluent messages in English and Russian.
The settings index links to the page-size form after the shared settings read
succeeds. Both hosts use the existing tenant availability policy. The draft
storefront in `--ui dual` keeps that profile in `future_ui`.

`scaffold_mounted_labels_proof` passed native layout and publish metadata
validation. The scoped TypeScript check covered its package, dashboard routes
and the Next module registry. A Node check executed the generated navigation
registration and resolved all three labels against both host Fluent catalogs.
Actual host build scripts generated the Leptos Admin binding and excluded the
draft packages and the admin-only module from Storefront. The scaffold rollback
test covers the generated route and TypeScript alias file in addition to both
packages and the catalog.

The scaffold derives the Leptos manifest child pages, Next Admin navigation
entries and Next Fluent navigation keys from one page list. Module availability
controls both sidebars, and the settings operation checks `modules:manage`
against the current principal. The generated Leptos package separates route
dispatch, the record workspace and the shared-grid binding, following the Blog
layout. Generated source comments show how to add a sidebar page, a display
column and a typed settings field across both clients.

On Linux, `scaffold_admin_probe` passed native layout verification and its
generated Leptos package checked with `--lib --features ssr`. The Next Admin
registry and navigation hook displayed all three generated entries for the
enabled module and removed the group when disabled. This used controlled
tenant availability and session inputs. All 16 generated Next TypeScript
files parsed. Authenticated browser interaction and hydration-independent
Leptos actions remain separate verification gates.

Both generated settings forms now edit `public_discovery_enabled` together
with the page-size default, using the shared revision-checked settings route.
The owner resolves the discovery flag and explicit module activation from one
tenant settings snapshot before it reads a published record or consults the
cache. The persisted contract exercises permission to read, cache reuse, tenant
isolation and revocation.

The `scaffold_discovery_proof` fixture passed six SQLite tests and the scoped
PostgreSQL scenario. Its lifecycle writer used the production transactional
event writer and the active manifest schema. The fixture changed the tenant's
policy while a published record had a warm cache entry and verified the next
public read was denied.

The generated module now contributes a gated Search publication policy via
`rustok-api::search_publication`. The server folds the owner contribution into
its existing audience registry. Search verifies request identity and supplies
bounded batches of matching record IDs. The owner uses the same static policy
as direct reads and checks current publication in one query. The PostgreSQL
scenario checks enablement and revocation with already-indexed rows, including
authenticated storefront requests and withdrawal before the relay runs. Browser
flows, breadcrumb parity and localized setting values remain open.

`scaffold_search_audience_proof` passed layout validation, publish metadata,
six SQLite tests and the PostgreSQL owner/Search scenario. The PostgreSQL
run read already-indexed records across setting changes and verified empty
results and totals for anonymous and authenticated storefront requests after
revocation. Withdrawal also removed the record from current results before
the publication event was replayed. The Search library and server host both
passed scoped checks with default features disabled. The generated Leptos
admin package passed all 12 SSR-profile tests and `xtask` passed 81 scaffold tests.

The persisted owner contributes a localized relational Index source.
`src/integrations/index.rs` owns tenant-scoped keyset scans, exact-locale point
reads and a single-snapshot read of all copies for one record. Distribution
registers the schema, source factory and live listener through the Index
catalogs. Publication, published title changes and withdrawal enqueue a sealed
Index refresh in the same transaction as the owner state and the Search
invalidation. Replay and refresh share per-copy revision identity and return
deletion mutations for withdrawn or unpublished copies. The embedded query
runtime combines the owner publication and revision predicate with explicit
tenant module enablement and the boolean public discovery opt-in before
pagination and exact count. For the persisted GraphQL profile, the manifest
mounts the owner query alongside the admin fields. The public field passes
the resolved request to the owner service, which checks the Channel binding
and serves a cursor page in the request's exact locale through Index.

The selected Distribution fixture passed schema registration and the live
Outbox relay and Index scenario on disposable PostgreSQL. A forced failure on
the Russian copy left the event pending after the English copy committed.
Redelivery completed both copies. The scenario exercised published title
changes, withdrawal, late delivery, stale replay, foreign tenants, missing
locales and cross-locale cursor rejection. All seven record tests passed with
GraphQL enabled, including the PostgreSQL Search path and SQLite rollback when
the second Outbox insert fails. The current Distribution library passed
`cargo check -p rustok-distribution --no-default-features --lib`.

A freshly generated admin owner passed the selected Distribution PostgreSQL
query scenario. Page contents and exact counts stayed empty for a missing
setting, inherited or disabled intent, boolean false and string true. Another
tenant's opt-in did not open the scope. Exact copies and an explicit locale
fallback became visible after opt-in. Editing or withdrawing a record fenced
the previous revision before Outbox delivered the refresh. The scaffold tests
and the generated owner's source layout check passed.

The generated public GraphQL document ran against the merged owner schema,
the Channel owner port and the PostgreSQL Index runtime. The allowed channel
received the Russian copy. Missing, foreign, inactive and explicitly disabled
channels returned empty pages. The scenario also exercised an absent
provider, conflicting tenant contexts, a locale without a copy and an invalid
continuation cursor.

The scaffold matrix builds the generated Leptos package for both CSR and
hydration on `wasm32-unknown-unknown`. Both builds passed on Windows for a
freshly generated persisted admin module. This exercises code generation of
the actual table and editor, which can fail after `cargo check` succeeds.
The generated package declares a crate-local recursion limit for Leptos
hydration view code generation.

The Next.js dev host served its sign-in page and preserved the generated
records route as the callback for an unauthenticated browser request.
The embedded Leptos host build, including the generated module, reached the
Page Builder and Product admin packages. Page Builder subsequently passed
its scoped WASM hydration check and all 20 browser-intent unit tests.
The Product package passed its WASM hydration check after routing Variant
editing through the mounted editor and aligning the draft's typed values. A
focused native test confirmed that mutation recovery retains Variant
attributes and rejects a changed value for the same pending request.
The next Trunk build passed the earlier Product and Pages type errors and
reached a hydration code-generation depth limit in Groups. After the Groups
fix, Trunk reached the host and identified three outdated showcase props,
which were aligned with the shared UI components. Cargo then emitted the
host's WASM. Trunk's offline asset step required the exact wasm-bindgen CLI
version from the lockfile. For the same compiled host and module selection,
`data-no-demangle` reduced the packaged debug WASM from 1,635,214,115 to
513,575,429 bytes. Chromium rejected the original at its 1 GiB module limit
and compiled the compact bundle over HTTP. The bundle contains the generated
module identity and route. Chromium opened that route in both packaged Leptos
browser profiles and reached the login form. Authenticated navigation, table
and settings interactions still need both mounted hosts.

The Next.js host resolves the locale once and forwards it under both the
RusToK request header and the header read by next-fluent. The module can
keep using the shared Fluent provider and server translation calls. A
middleware check exercised explicit selection, the saved cookie and the
default locale. The Chromium smoke passed against the live Next.js host. It
opened the Russian sign-in page, switched to English in the real selector,
and confirmed the language after reload.

The shared Next table now uses the owner total for its counter and Fluent
for its empty state, pagination, filter and column controls. A focused render
used a page size of 7 and an owner total of 41. It displayed page 3 of 6 and
the full total in both languages. The generated table uses the page and size
returned by the owner, including the tenant default when the URL size is
invalid. A focused check with the actual TanStack table confirmed that a
next-page action only changes the page parameter, while a size change updates
the size. The live authenticated scenario still needs to verify the
settings-to-table flow.

The generated Leptos list now uses the shared route-query reader and writer.
It restores title search, publication filter, sort order and pagination from
the URL. Applying filters resets the page and retains the tenant's default
size unless the operator selected a size. The generated owner and both
clients use the same title length bound. The fresh `scaffold_filters_proof`
module passed layout and publish metadata validation and its Leptos CSR
and hydrate profiles checked on `wasm32-unknown-unknown`. A focused native
render test used the generated filter code, platform forms and both Fluent
catalogs. It verified the localized form, restoration of the selected
status and the typed query changes for search and pagination.

The standalone Leptos SSR shell uses progressive enhancement under the
[standalone admin delivery ADR](../../DECISIONS/2026-11-13-standalone-admin-editor-delivery.md).
The standalone host selects the owner GraphQL transport for module availability
and generated record and settings reads. Generated routes provide ordinary
links, GET filters and POST forms for standalone navigation and mutations.
They require a verified cookie session and same-origin browser metadata for
mutations. The owner still checks permissions and current revisions. CSR and
hydrate keep the GraphQL and embedded native paths respectively. The mounted
browser scenario remains the acceptance gate for standalone SSR. A fresh
generated Leptos admin package passed 16 SSR tests, including rendered form
values, actions, publication controls and revision fields without hydration.
Chromium sign-in against a backend configured for slug routing exposed an Auth
header mismatch and a nested-route render panic. The Auth transport now sends
the slug header for sign-in and refresh. The standalone host uses Tokio's local
runtime and waits for the module policy before rendering the shell.

`--with-public-cache` enables the bounded host Cache service for detail reads
on both storefronts. The common reader checks live tenant discovery, Channel
and record revision before cache lookup. The generated GraphQL and direct
reader scenario verified a shared cache hit and denied a foreign channel.
The generated owner scenario passed against PostgreSQL 18 as well as SQLite.

The Next Admin workspace uses the host's GraphQL BFF for list, detail, settings
and edits after the Auth.js session stops exposing an access token. Reads and
writes bind tenant and session lineage, and the route guard consumes the same
effective module policy as the sidebar. The focused host policy tests and
Next Storefront type check passed. The full Next Admin type check still finds
existing callers outside the generated module using the removed browser token
or the removed auth API module.
In a disposable PostgreSQL-backed browser run, the Next Admin owner signed in,
saw the module's sidebar entries, saved settings, created a draft and published
it. Both storefronts displayed the record in the Index listing and in ranked
Search and opened its detail. The Index inbox settled as applied with the
owner's current revision. That run applied the owner migrations directly. A
separate fresh scaffold added exactly
one owner migration after all 711 entries in the exported base inventory.
The composed `rustok-migrate up` applied the resulting plan to an empty
PostgreSQL 18 database and created the record and translation tables.
A separate Chromium run with JavaScript disabled exercised standalone Leptos
sign-in with slug resolution, expanded the module in the sidebar, saved its
settings, filtered the record table and withdrew the published record. Both
storefronts then hid it from Index browsing, Search results and the detail
route.

The `--local-records` profile generates a headless persisted owner. It reuses
the localized record schema templates, tenant and permission checks, revision
update and locale resolution. The generator selects publication code and
dependencies before writing the files. The local profile contributes the owner
migration and embedded create/read/edit service and has no publication
columns, transport/UI package, settings declaration or projection adapter.
A fresh compact owner passed architecture lint, publish validation and its
generated SQLite tests. The same owner scenario ran on a disposable PostgreSQL
18 database and verified that the schema contains both owner tables without a
publication field. The full profile's generated SQLite tests and PostgreSQL
publication and Search scenario passed after the shared template changes.

The optional `--fba-resource <Resource>` profile adds a contract-only ports
package and the owner's feature-gated service. Its consumer binds the same
`RecordPort` to `RecordDeployment::Embedded` or `RecordDeployment::Grpc`.
The remote profile never resolves the local database callback on failure.
The owner checks the configured actor and tenant, enforces a deadline and
completes its operation receipt in the same transaction as create or edit.
The standalone process checks schema prerequisites before listening.

The generated fixture exercises both providers against separate empty
PostgreSQL databases. Set `RUSTOK_SCAFFOLD_FBA_EMBEDDED_POSTGRES_URL` and
`RUSTOK_SCAFFOLD_FBA_REMOTE_POSTGRES_URL` to dedicated disposable databases
before running the ignored test:

```sh
cargo test -p rustok-scaffold-fba-checked --features service,grpc-client --test fba -- \
  --ignored --exact separate_process_and_embedded_share_the_record_contract
```

The generated `scaffold_fba_checked` passed strict FBA lint, the standalone-only
build, the embedded SQLite contract and the separate-process PostgreSQL 18.6
contract. PostgreSQL evidence covers nonmatching credentials and tenants,
revision and request-key conflicts, forced row-lock timeout, explicit outage
and replay of the original write after a process restart. The resolved ports
graphs for contracts-only and gRPC client exclude the owner, host, SeaORM and
SQLx. Freshly generated publication regression tests passed on SQLite and
PostgreSQL after extracting the shared transactional write methods.

With `--fba-resource` and no `--local-records`, the headless publication owner
adds publish, withdrawal, published detail and exact batch admission. The
standalone owner depends on the event and receipt storage libraries. Search,
Index and Cache runtimes are composed on the host's side. The generated
`scaffold_publication_checked` passed strict FBA lint, SQLite and the same
two-database PostgreSQL 18.6 fixture. That version emitted separate Search
and Index refresh events. The fixture verified that publish, published edit
and withdrawal committed both events and that duplicate commands did not
append a second pair. The real Outbox relay drained the six envelopes from
the owner database into a recording transport. The shared refresh contract
described below supersedes that event pair for standalone owners.
Batch admission rejects a draft, a stale revision, a missing locale and a
withdrawn record, before projection refresh. Published detail is denied
after withdrawal.

The standalone publication owner now also exposes exact Index replay for
live refresh and recovery. Distribution selects its gRPC reader through
the owner runtime registration. The generated `scaffold_index_replay`
passed SQLite and the two-database PostgreSQL fixture for credential
separation, tenant scoping, locale cursors, exact batch reads, current
revisions and withdrawal tombstones.

A scoped Distribution run used separate PostgreSQL databases for the owner
and Index. The real Outbox relay retained the event while the owner process
was unavailable. On its scheduled retry, the Index consumer persisted
both exact locale copies. Replay returned two cursor pages. Subsequent
edit and withdrawal events advanced both copies, and public Index queries
returned an empty page and count with discovery explicitly enabled.
The embedded PostgreSQL scenario also passed with the same replay reader,
including a partial delivery recovered through the Outbox retry schedule.

The standalone publication profile now contributes public GraphQL browse
and detail. Browse selects exact-locale candidates from the host Index and
confirms matching revisions with the owner. Detail reads the current exact
copy directly. Both enforce tenant and Channel policy. A scoped encrypted
cursor can continue after a bounded window of stale candidates. Generic Index
queries still exclude remote rows.

The generated `scaffold_public_remote` GraphQL schema passed against
PostgreSQL 18 with the owner and Index in separate databases and a standalone
owner process. The fixture covered publication via Outbox, exact locale,
inactive Channel, tenant opt-out, cross-Channel and cross-locale cursor
rejection, two result pages and continuation after 256 stale entries. It also
verified that detail reflected edits and withdrawals before Index refresh and
that an owner outage failed the public query.

The optional `--ui storefront` profile now mounts the generated Leptos and
Next.js routes. The Leptos native server function and the public GraphQL fields
share one reader. Browse, detail and continuation use the same request scope
and page contract. The generated package passed SSR tests and CSR/hydrate
checks. The generated Next.js application passed type checking and a focused
continuation and transport test. A two-database PostgreSQL fixture exercised
the Leptos server-function HTTP endpoint beside GraphQL. Both returned the
published French copy, hid the absent German copy and hid the record after
withdrawal.

The standalone profile now projects ranked Search from the sealed localized
refresh fact. Search acquires its host-side write scope before reading the
owner and requires at least the revision carried by the event. The public
reader checks current tenant and Channel policy and only admits exact
owner-confirmed copies. The final ranked query binds those copies across
results, totals and facets. Next.js and Leptos use matching Search page
parameters.

The generated `scaffold_remote_search` passed a two-database PostgreSQL 18
run with an independent gRPC owner, the real Outbox relay and acknowledged
in-process dispatch. The shared event stayed pending during an outage and
updated both projections after the owner started. The generated owner test
also verified on PostgreSQL that publish, edit and withdrawal each commit one
sealed event, duplicate writes append no events and the relay drains all
three. GraphQL and the native Leptos HTTP handler returned exact French
results and empty lists for the
second page, an inactive Channel and a withdrawn record. GraphQL also rejected
the previous title before refresh and returned the new title after delivery.
Next.js passed type checking and a focused test for GraphQL variables and
Search page links. Browser navigation and deployment through a separate
broker remain unverified.

The standalone storefront's `--with-public-cache` binding caches titles in
the host's Cache runtime and asks the owner for the current published revision
before lookup. The owner reads one exact locale through the dedicated gRPC
replay credential. A fill checks that revision again when it reads the
payload. Edits and withdrawals take effect before the next Outbox delivery.
Browse and ranked Search keep their normal owner admission paths.

The generated `scaffold_remote_cache` passed FBA layout and publish metadata
checks. The generated owner scenario passed on SQLite and with separate
PostgreSQL 18 databases, covering draft, exact locale, credential and tenant
denial, revision changes and withdrawal. A separate two-database fixture used
the standalone owner process and the host's in-memory Cache backend. It
verified a GraphQL hit on a title filled by the Leptos HTTP handler, direct
reads when the cache runtime is absent, Channel isolation and tenant opt-out.
It also checked edited and withdrawn records before projection refresh and
rejected a warm-cache request during an owner outage. Distribution tests
cover cross-tenant, Channel and locale key isolation and a revision change
between probe and fill. The fixture did not exercise Redis.

### Delegated administration for the standalone owner

The owner list now uses the same repository query in both deployment
profiles. `rustok_core::table_search::TableSearch` shares the ranked engine's
PostgreSQL text query syntax without importing the Search runtime into the
owner. The list requires tenant-wide `List`, checks current owner rows
including drafts, and reads the total, page and localized views from one
snapshot. The compact profile omits this capability.

Generated `scaffold_fba_list` passed native and FBA layout checks. The same
list contract passed for the generated embedded owner on SQLite and for the
standalone owner package on SQLite and PostgreSQL. It exercised draft and
publication filtering, literal punctuation, PostgreSQL full-text matching,
distinct records across translations, locale fallback, tenant isolation and
separate Read and List permissions.

The generated `RecordAdminPort` now serves list, detail, create, edit and
publication in the embedded provider and through the standalone
`ExecuteAdmin` RPC. The optional gateway credential is separate from the
service and replay credentials. The owner narrows the request to one exact
permission on its configured resource, checks its tenant allowlist before
admission or receipt replay and scopes the receipt key to the user. Outbox
facts carry that user's UUID. A retryable failure after confirmed rollback
releases the original receipt without freeing the operation key for new
input. See the [scaffold decision](../../DECISIONS/2026-11-26-executable-native-module-scaffolding.md#context-dimensions)
for the trusted gateway and cross-database revocation semantics.

The generated `scaffold_rbac_delegate` passed strict FBA layout and the
embedded SQLite and separate-process PostgreSQL 18 fixtures. The fixtures
cover list and detail scope, create and edit, publish, duplicate command
replay, command-key separation by actor, mismatched permission, foreign
tenant, credential isolation and user attribution in Outbox. SQLite also
forced an Outbox write failure and verified both rollback and a successful
retry with the original operation UUID. The compact standalone fixture
continued to pass its service-to-service scenario.

The generated FBA administration profile mounts the existing table, editor,
settings and navigation packages for Leptos and Next.js. The GraphQL and
native Leptos adapters share the owner gateway. It uses the resolved tenant,
principal and locale, checks current module enablement and revalidates the
original credential and tenant-wide permission through the
[host request scope](../../apps/server/src/services/rbac_request_scope.rs).
The host resolves the embedded or gRPC provider at startup. Interactive write
clients retry an uncertain call once with the same operation UUID. The
selected provider remains authoritative through failure. Verify real
credentials, revocation and uncertain-response recovery through the mounted
hosts before promoting the profile.

The generated dual profile passed strict FBA layout and 20 scoped Rust
tests. The native HTTP fixture exercised module and tenant admission, list
and detail, settings, writes and receipt replay. A two-database PostgreSQL
fixture drove the generated GraphQL create mutation through the selected
gRPC owner. It verified one owner write across an exact replay, no host
database write and denial of the same retry after the fixture authority was
revoked. Both fixtures used test authority providers. The focused Next.js
transport tests covered an exact replay and a terminal permission denial.
The full server check is blocked by the Media receipt transaction mismatch.
The full Next Admin type check still reports unrelated auth migration errors.

- [ ] Retain live Blog reference execution before certifying it for propagation.
  The current source-layout, admin and storefront boundaries, Next GraphQL client
  documents, Comments ports and projection, Search projection and category
  reindex checks pass. The Blog library passed 193 tests, and the separately
  selected title-filter and locale-storage contract passed on PostgreSQL 16.13.
  The mounted operator scenarios still need runtime evidence.
- [ ] Generalize the existing reference validation by module and implemented
  responsibility. For every invariant, record applicability or an explicit
  reason it is absent, its negative behavior test, runtime preconditions and
  evidence status. A new blueprint input/schema requires an owning contract
  decision before implementation; this plan does not invent a parallel registry.
  The shared FFA layout check now resolves adapters under `transport/` for
  both facade entry points. Generated Blog-style directories and the Product
  admin facade use the same rule. Fixtures cover misplaced and ambiguous
  module declarations.
- [ ] Prove transfer with one second real module/use case. Require zero Blog
  names/permissions/schema assumptions and the same applicable invariant gates.
  Generated code and test bodies must follow the actual owner operation.
- [ ] Demonstrate all four [storage and Page Builder reference variants](../../docs/backend/module-backend-implementation.md#storage-and-page-builder-reference-variants)
  using the [shared file placement rules](../../docs/backend/module-backend-implementation.md#file-placement-for-reference-capabilities).
  Start with a real stateless operation and a real persisted owner command/query.
  Extend these references with independently verified Fly contributions. Retain
  file inventories, build and runtime evidence for each case. Check that omitted
  capabilities have no registration, dependencies or runtime requirements.
  Tax calculation supplies the embedded reference without owner storage or Fly.
  The [Tax owner file map](../../crates/modules/rustok-tax/docs/README.md#file-map)
  documents the actual domain, DTO, service and port split. For storage without
  Fly, assess the [Region](../../crates/modules/rustok-region/README.md) tenant
  region create/read slice next. Verify its ownership, shipped migrations,
  locale behavior, and applicable runtime bindings before enrolling it.
  Region's backend and Leptos layout now meet the structural checks. Full
  enrollment still requires real Next.js packages and manifest bindings.
  The [Region owner plan](../../crates/modules/rustok-region/docs/implementation-plan.md#scaffold-reference-candidate)
  records the command/query slice and the native Cart tax projection. The
  Region mappings are private, and Cart and Commerce fixtures use owner APIs.
  The 2026-11-05 continuation passed 19 scoped Region tests and the shared
  tax-policy scenario on PostgreSQL 16.13. The owner plan records the remaining
  transport, client parity, and Next.js binding gates. The storage results
  establish the persisted owner slice of the candidate.
  Cart passed 94 existing scoped tests and the added no-Region-schema test.
  Five Commerce context tests passed against the shared Region fixture after
  aligning the missing/foreign Region assertion with its owner port contract.
  The separate older Commerce Pricing target still fails compilation against
  private Pricing mappings and the current Product input. Its tests and full
  module/client parity remain open in the owner records.
  Keep Brand as [layout and migration evidence only](../../crates/modules/rustok-brand/docs/implementation-plan.md#product-ownership-review)
  while its Product boundary is unresolved. Use the Blog widget contribution as
  the candidate with both storage and Fly. A no-owner-storage Fly pilot needs a
  real read-only widget and a host binding that exercises it without an owner store.
- [ ] After the reference examples pass, define explicit input for the actual
  owner operation, schema and builder contribution before enabling capability
  generation. Reuse the existing native plan, preview and recovery path.
- [x] Add [module-local CLI generation](#module-local-cli-generation) for a real
  owner operation and prove discovery and execution through `rustok-cli`.
- [ ] Use the same file placement and applicable evidence when normalizing an
  existing module. Extend `module lint` with precise diagnostics for provable
  paths and wiring; use owner review for semantic moves, preserved API behavior,
  transaction boundaries and migration safety. Validate one existing capability
  alongside the generated examples before applying the standard more broadly.
- [ ] Establish shared PostgreSQL/SQLite owner-invariant scenarios through real
  migrations, including prerequisites, upgrade/rollback safety and durable
  mutation/outbox effects. Run PostgreSQL lock/isolation cases separately;
  missing required database configuration must not produce passing evidence.
- [ ] Close Blog's reference verification gaps in its
  [current owner plan](../../crates/modules/rustok-blog/docs/implementation-plan.md#verification-record),
  including functional client/i18n evidence, before transferring those patterns.

- [ ] Provide one Windows/Linux verification entrypoint through `xtask`, using a
  disposable checkout and canonical dependency catalog. Keep the current matrix
  as the existing CI consumer until that replacement is authorized and verified.
- [ ] Automate headless, admin, storefront and dual identities on Windows/Linux; prove default
  lint/metadata checks pass, rejection writes nothing, and second generation
  refuses existing targets without altering them.
- [x] Run the four modes in an isolated Windows checkout, with their default
  lint/metadata checks, eight generated crate suites, and explicit rejected
  persistence/duplicate-generation immutability checks. An automated cross-OS
  retained matrix remains the preceding task's deliverable.
- [ ] Test every generated backend/UI crate and supported default/CSR/hydrate/SSR
  profile. Retain resolved dependency/lockfile evidence and docs.rs build evidence.
- [ ] Compile the selected `rustok-distribution` features with defaults disabled
  and assert each generated module is registered exactly once. Do not compile
  `rustok-server` merely to verify an isolated generated identity.
- [x] Generate executable facade failure tests for both explicit paths and the
  selected build path. Expose the owner facade as the UI package's deliberate
  public transport boundary, instead of leaving private unreachable adapters.
- [ ] Retain generated transport test execution for each supported build
  feature profile. Tests cover both explicit paths and each
  feature-selected path: unavailable errors remain typed, with no fallback or
  false success; enum-label assertions alone are insufficient.
- [x] Execute both dual UI packages under CSR, hydrate and SSR on the native
  Windows target: twelve tests per profile, including selected-path failures.
  Browser/WASM execution and the single-surface packages' full feature matrix
  remain separate evidence.

Exit: repeatable scoped compile, unit, static and composition results for all four
modes, with clean source checkout and explicit evidence of any missing dependency
or environment requirement. CI workflow edits require the repository's explicit
CI authorization; this review makes none.

The reusable test contract is the canonical
[applicable reference evidence matrix](../../docs/backend/module-backend-verification.md#applicable-reference-evidence).
It covers domain/property, persistence/migrations, database portability,
concurrency/retry, security/context, events/derived state, transports, FBA,
FFA, UI/content localization, browser/client parity, accessibility/design system,
performance/robustness and generator/publication behavior.

Generated owner plans link to this matrix and require concrete scenarios,
commands, revision/profile, prerequisites and results. Each inapplicable family
needs an owner-contract reason; missing infrastructure leaves applicable evidence
pending. This reference is not permission to create empty test suites or to claim
that the identity scaffold already implements these capabilities.

#### Pilot for localized read and write provenance

Blog and Pages exercise the same invariant against their owner services on
SQLite. Start with content stored only in the source locale. Read a missing
locale with fallback and assert the requested, effective, and available locales.
Try to write to the requested locale with its required localized data missing.
Require the owner's validation error, unchanged source content and revision,
and no new locale. Then supply the exact-locale data and verify that the new
locale can be read independently.

Blog applies this contract to a post update with missing title or body. Pages
applies it to saving a document before its exact-locale metadata exists. The
Pages test also checks that the rejected write creates no body revision.

```powershell
cargo test -p rustok-blog --locked --offline --test integration posts::test_post_read_paths_normalize_requested_and_fallback_locale -- --exact
cargo test -p rustok-pages --locked --offline --test page_language_agnostic_contract document_locale_requires_matching_translation -- --exact
```

On 2026-11-03, Windows execution passed the exact Blog scenario and all nine
tests in the Pages `page_locale_fallback` and `page_language_agnostic_contract`
targets. The checks ran against isolated in-memory SQLite databases.

The pilot covers owner service and storage behavior. UI form hydration,
transport parity, and PostgreSQL are separate evidence for the same contract.

#### Module-local CLI generation

Module-specific operational commands use the existing
[CLI adapter boundary](../../docs/backend/module-backend-implementation.md#cli-adapters).
CLI is optional and independent of UI, storage and Page Builder. Start with an
explicit owner operation, its typed input and result, and the runtime and
authority it requires. The identity scaffold leaves out `cli/` until a command
can call that operation. `cargo xtask module scaffold-cli` accepts the adapter
and its contract tests for an existing registered native owner. Usage and
execution checks are in the [CLI scaffold guide](../README.md#attach-a-module-local-cli).

- Generate `cli/` as the separate `rustok-<module>-cli` package with a thin
  `src/lib.rs` exporting `command_provider`, a `src/provider.rs` for descriptors
  and dispatch, and `src/commands/<operation>.rs` for each implemented command.
  Put adapter contract tests in `src/tests/` and keep business rules and
  persistence in the owner API. Use `rustok-cli-core` for the command contract.
  Reuse `cargo xtask module lint <slug> --cli` for the generated package. The
  same check covers the existing Blog adapter and generic layout fixtures.
  The built platform CLI listed `blog cleanup-tokens` and `blog publish-scheduled`
  through `list --namespace blog --json` before the Blog read-port migration.
- CLI scaffold plans Cargo registration, the module's `[provides.cli]`
  metadata and generated registry changes together. It uses the existing
  registry generator and recoverable apply. The scaffold tests exercise
  unchanged preview bytes, successful registration, refusal to replace an
  existing CLI, placeholder rejection, rollback after validation fails and
  recovery in a fresh process after an interrupted apply.
- The matrix attaches a real `public-discovery` command to the generated
  localized module. The CLI passes the explicit tenant ID to the owner's
  discovery operation and returns its decision as structured output.
  The supplied tests use the module control plane's settings reader and
  migrations. Test-only workspace dependencies are declared separately.
  In the generated module, both CLI provider tests passed against SQLite.
  They exercised setting changes, tenant isolation, invalid input and the
  missing database path. The generated registry matched its source declaration.
- Use the [Blog CLI source layout](../../crates/modules/rustok-blog/cli/README.md#source-layout)
  as the existing reference and prove generation in a disposable checkout.
  Verify command discovery, a real owner call, typed failure and structured
  output through `rustok-cli`. For a command declaring dry-run support, verify
  that its preview leaves owner state and events unchanged. Check the workspace
  without the CLI capability for the absence of its package and provider wiring.

On 2026-11-26, a disposable Windows checkout exercised the scaffold against
Blog's existing `canonical_post_route` owner API. Preview left the owner tree
untouched. Apply passed module source lint, publish metadata and registry
validation. The generated adapter's Rust contract test passed. The platform
CLI built with the generated registry and listed `blog canonical-post-route`.
The command returned `{"route":"/modules/blog?slug=release-notes"}` as structured
output. Invalid input and unsupported command `--dry-run` returned nonzero
results with the expected typed errors.

### 4. Owner implementation and optional publication — P2, per module

Owner: the generated module owner; tooling owns reusable generation defects only.
Prerequisites: owner service/context/error contracts before transports or live UI.

- [ ] Select a real module capability and specify preconditions, transitions,
  concurrency/idempotency, tenant/auth/channel/locale context and failure behavior.
- [ ] Add only required platform capability bindings. If persistence is needed,
  specify the actual schema, tenant constraints, transaction/outbox/cache effects,
  migration safety and release/recovery tests before generating persistence code.
  Follow the [platform integration guide](../../docs/backend/module-backend-implementation.md#connecting-platform-capabilities)
  to record the owner operation, canonical provider, binding and failure tests.
  Put binding-specific ordering and authority comments beside the real code.
- [ ] Implement native/GraphQL owner adapters and verify equivalent authorization,
  nullability, pagination, errors and mutations through the real entrypoints.
- [ ] Before publishing UI, bind the canonical effective locale and implement
  functional Leptos and Next.js routes, navigation and interaction parity.
  Draft locale files and `t(None, ...)` are not live locale integration.
- [ ] Promote manifest surfaces and FBA/FFA/release board statuses only from
  retained owner evidence; remove `MissingOwnerContract` from any live adapter.

Exit: the owner capability is observably functional and its applicable runtime,
data/release and client parity gates pass. A generic stateless scaffold can be
production-quality tooling without claiming to implement arbitrary businesses.

## Verification and evidence

Run scoped generator checks from the repository root:

```powershell
cargo test -p xtask --offline
cargo check -p xtask --offline
rustfmt --edition 2021 --check xtask/src/scaffold/mod.rs xtask/src/scaffold/registration.rs xtask/src/scaffold/backend.rs xtask/src/scaffold/ui.rs xtask/src/docs_registry_contracts.rs xtask/src/tests/commands.rs
python scripts/verify/verify-remediation-gate.py --crate xtask --files xtask/src/scaffold/mod.rs xtask/src/scaffold/registration.rs xtask/src/scaffold/backend.rs xtask/src/scaffold/ui.rs xtask/src/docs_registry_contracts.rs xtask/src/tests/commands.rs
git diff --check
```

`--offline` requires cached dependencies. Use the normal command when dependency
download is required; do not weaken TLS verification to obtain a green result.

On Linux, run the storage-failure test on a dedicated 4 MiB `tmpfs`. The test
fills that mount and refuses to run on an ordinary workspace directory.

```bash
(
  set -e
  storage=$(mktemp -d)
  sudo mount -t tmpfs -o "size=4m,uid=$(id -u),gid=$(id -g),mode=0700" tmpfs "$storage"
  trap 'sudo umount "$storage" && rmdir "$storage"' EXIT
  RUSTOK_SCAFFOLD_TEST_STORAGE="$storage" cargo test -p xtask --locked -- \
    --ignored --exact scaffold::transaction::tests::full_filesystem_preserves_scaffold_recovery
)
```

Run the existing `scripts/ci/verify-scaffold-matrix.sh` only in a disposable
checkout: it changes manifests/docs and creates fixture crates. It does not
provide local isolation or cleanup itself. Full workspace suites and long E2E
remain CI/maintainer responsibilities.

Local evidence on 2026-11-03 (Windows, Rust 1.97.1):

| Check | Result |
| --- | --- |
| `cargo test -p xtask --offline --quiet` | 187 passed, zero failed after the final renderer changes |
| `cargo check -p xtask --offline` | Passed; final source also passes the gatekeeper's all-target Clippy check |
| Scoped `rustfmt --check`, `git diff --check`, plan-link resolution | Passed |
| `verify-remediation-gate.py --crate xtask --files <changed paths>` | Passed, including architecture dependency guard and Clippy |
| Isolated `scaffold_checked_none/admin/storefront/dual` generation | All four passed default architecture lint and publish-metadata validation |
| `cargo test --offline --lib` selecting all eight `rustok-scaffold-checked-*` backend/UI packages | 32 passed: two tests per backend and six per requested UI package, including catalog and actual facade failure behavior |
| `cargo test --offline --lib -p rustok-scaffold-checked-dual-admin -p rustok-scaffold-checked-dual-storefront --features <csr/hydrate/ssr>` | All three profiles passed, twelve tests per profile on the native target |
| Unsupported `--with-db` and duplicate generation | Both rejected; manifest/document diff and existing source hashes unchanged |

The initial isolated validation failure also proved the default rollback path:
the padded table header was rejected, and generation restored its source and
registration files before the parser correction and successful rerun.

The native linker emitted informational messages and dependencies emitted an
existing `proc-macro-error2` future-incompatibility warning. No generated private
transport dead-code warnings remain after exposing and testing the owner facade.
This does not certify the dependency tree for future Rust releases.

Windows recovery increment on 2026-11-03:

| Check | Result |
| --- | --- |
| `cargo test -p xtask --offline --quiet` | 202 passed; the subprocess entrypoint is ignored by the top-level test runner and invoked by the process tests |
| Separate-process recovery tests | Passed for contention, interruption across the write/validation/recovery/commit boundaries, conflicts, invalid state, junctions and a Windows sharing violation |
| Retained production CLI with no Cargo workspace | Recovered an interrupted write; a second invocation left the same restored state |
| Live `--ui dual` in a disposable worktree | Preview created no control state; apply passed lint and metadata validation, retired its journal, and survived an invocation of the retained CLI |
| Staged remediation, ADR governance and Blog source-layout checks | Passed; the source-layout fixture runner skipped two symlink cases requiring Windows privileges |
| `npm run verify:docs` | Failed on the unchanged topology table and 20 existing missing targets in the continuous audit ledger |

Linux recovery was verified on 2026-11-03 using x86-64 Linux 6.18 and Rust
1.96.0 in a disposable Docker checkout with networking disabled.

| Check | Result |
| --- | --- |
| `cargo test -p xtask --locked --offline --quiet` | 201 passed and zero failed. The top-level runner ignored the subprocess entrypoint and the dedicated storage test. |
| Dedicated 4 MiB `tmpfs` storage test above, with `--offline` | Passed. The kernel returned `ENOSPC` during staging and restoration. Staging left the original manifest intact. Failed restoration retained the journal and exact backup. After freeing space, a fresh process restored the original bytes and cleaned the interrupted transaction. |
| Windows regression run, Rust 1.97.1 | `cargo test -p xtask --offline --quiet` passed with 202 tests and the subprocess entrypoint ignored by the top-level runner |

Selected distribution registry execution, docs.rs builds, actual browser/WASM
mounts, power-loss recovery, noncooperating-writer isolation, live business/client
parity and production deployment remain unverified. The full Bash CI script,
workspace suites and long E2E were not executed in this review. Temporary
generated fixtures are kept outside the source checkout and removed after use.
`origin/main` was refreshed again before local integration and remains at the
recorded base SHA. The user requested handoff to local `main` on 2026-11-03;
subsequent scaffolding work continues there.
