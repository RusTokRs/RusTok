# Blog implementation plan

Blog is the native source-layout reference. Complete runtime certification
requires the open results below. The [developer guide](README.md) describes
current behavior. The [backend verification contract](../../../../docs/backend/module-backend-verification.md#applicable-reference-evidence)
defines acceptable evidence for each profile.

## Current state

### FFA/FBA status

- FFA status: `in_progress`
- FBA status: `boundary_ready`
- Structural shape: `core_transport_ui`
- Owner: Blog maintainers.
- Evidence: [consumer registry](../contracts/blog-fba-registry.json), [embedded read ports](../ports/README.md), [admin](../admin/README.md) and [storefront](../storefront/README.md).
- Last verified at (UTC): see the execution links in the verification record for the individual profiles. Mounted parity and independent transport remain open.

### REST and GraphQL pilot

Blog maintainers own the first paired cases in the
[platform sequence](../../../../docs/roadmaps/platform-delivery.md#api-delivery-sequence).
Follow the [operation map and fixture recipe](testing.md#rest-and-graphql-comparison).
Keep the initial implementation in the existing Blog integration targets.
No server, browser, queue worker or new shared package is required for
the first local cases.

- [x] Identify the [creation](../tests/post_creation.rs) and
  [edit](../tests/post_edit_transport.rs) entry points and their independent
  expectations. Historical [consumer evidence](../../../utils/rustok-test-utils/docs/implementation-plan.md#third-scoped-ci-run-the-shared-and-mounted-recipes-passed)
  applies only to the recorded cases and revision.
- [x] **Create and read.** Recover the stored draft ID after a lost response
  and verify the original post, author, project, version and creation event.
- [x] **Edit and replay.** Verify omitted, cleared and replaced excerpts,
  successful replay after later changes, conflicting reuse, stale revision
  and replay of a confirmed refusal. Keep the negative control independent.
- [x] **Authority and scope.** Check missing identity, invalid commands,
  permission withdrawal, tenant binding, module disablement and recovery,
  restricted publication, locale fallback and provider restoration.
- [x] **PostgreSQL.** Exercise the [routed owner case](../tests/post_creation_postgres.rs)
  through separate sessions with controlled row and table locks, failed
  Outbox inserts and fresh observers.
- [x] **Blog handoff.** Record the local results below. Keep operation
  inputs, authorization and effect assertions in Blog. Review response
  decoding and scenario selection with Navigation and Commerce in the
  [next stage](../../../../docs/roadmaps/platform-delivery.md#api-delivery-sequence)
  before extracting shared code or changing the generator.

## Verification

### Local execution on 2027-01-02

Base `main` at `a8af0e44dcd52254782c5b35edadb45714f082e1` plus the
Blog pilot changes in this working tree. The [case list](testing.md#case-selection)
maps each test to its expectations. The fixture mounts Blog's Axum routes
and executes the Blog GraphQL schema in process with injected tenant and
actor contexts. No deployment credentials are used.

| Scope | Observed result |
| --- | --- |
| SQLite, REST to REST and GraphQL to GraphQL | Passed on fresh stores, including replay, validation and read-back. |
| SQLite, REST to GraphQL | Passed. GraphQL recovered the created UUID and read or replayed the REST edit. Metadata loss caused a conflict. |
| SQLite, GraphQL to REST | Passed. REST recovered the UUID and acknowledged the edit with an empty 200. Both directions kept the original acknowledgement after a later edit and preserved the latest state. |
| Scope and reads | Passed. A foreign draft returned REST 404 and GraphQL null. A conflicting tenant hint returned a permission error and null root data. The second tenant remained active during local disablement. Both cursor directions, channel selection and French fallback passed. |
| Failure control | Passed. The deliberate revision mismatch failed specifically at the REST version assertion. |
| PostgreSQL 18.7 | Passed. GraphQL creation and REST edit rolled back on Outbox failure. Opposite-interface retries succeeded. In-flight duplicates returned 503. Two contenders at revision 2 yielded one success and one durable 409. A fresh connection saw revision 3, one post, three events and four receipts including the refusal. |

The following scoped commands ran with unoptimized dependencies. The
[disposable profile](testing.md#disposable-database-profile) supplied a
local control database through the owner variable for PostgreSQL.

```sh
cargo --config 'profile.test.package."*".opt-level=0' test -j 4 --offline --locked -p rustok-blog --test post_creation --test post_edit_transport --no-fail-fast -- --test-threads=2
cargo --config 'profile.test.package."*".opt-level=0' test -j 4 --offline --locked -p rustok-blog --test post_creation_postgres -- --ignored --exact creation_outbox_failure_rolls_back_and_allows_the_same_command routed_commands_survive_rollback_and_revision_races --test-threads=1
```

All 13 selected SQLite tests and both registered PostgreSQL tests passed.
Each of the eight new SQLite cases also passed alone in the compiled test
binary with `--exact`. The new routed PostgreSQL case passed alone with
`--ignored --exact`. The unregistered `postgres_graphql_creation_contract`
and `concurrent_creation_retries_commit_one_identity_and_one_event` were
excluded. This run does not certify installed login, native module grant
withdrawal, browser clients, downstream projections or independent processes.

### Remaining acceptance gates

| Boundary | Required result |
| --- | --- |
| Storage and admission | Exercise two stores sharing a retired slug, cross-store preview denial, module withdrawal, receipt replay and competing scheduled publishers on SQLite and PostgreSQL. Verify both RSS routes and both admin transports on the mounted host. |
| API and load protection | Run the installed HTTP GraphQL route with host authentication and tenant middleware. Exercise the PostgreSQL creation/widget cases and Redis-backed throttling; match HTTP `Retry-After` with the GraphQL response. [API test recipe](testing.md#first-test) |
| Article and Search | Start from clean SQLite and PostgreSQL migrations. Persist an article through Next, Leptos and the AI draft port. Verify Search reindex and follow its canonical URL. Audit older metadata-only tag attachments and exercise concurrent tag changes. Resolve any change to the Taxonomy permission ceiling with its owner. |
| Authoring and Builder | On both mounted admin clients exercise stale revisions, fallback locale, save and reload, lost responses, browser storage failure, principal switch and rejection after acknowledgement. Load, validate and preview real Blog widgets in the mounted Page Builder, including denied access. |
| Storefront and moderation | Exercise real comment-island assets, submission/reload, approved-only reads, pagination, owner outage, lost moderation responses and exact replay, including stale revision and target removal. Check reaction uncertainty, reply identity and keyboard/third-locale behavior on both clients. |
| Operations | Reconcile all tenant counts, observe recovery and benchmark delivery retention. Independent proof requires process restart, naturally contended transactions, production features and the selected transport. |

### Comment projection causal ordering

Run the current PostgreSQL scenarios for reordered events, duplicates, restart,
retention, races with reconciliation and transaction rollback. Older runs used
a previous projection fence. Repair and compare counts for every tenant.
Measure ledger/index usage and remove the temporary snapshot writer after the
fail-closed transition has been observed. Preserve durable command receipts
and comment revisions used for moderation and REST edit/delete admission.
Exercise the selected Comments TCP profile and its audit handoff/recovery
before changing source retention. [Repair procedure](comments.md#repairing-a-count)

### First standalone Blog capability

Prove the published article read across process and database boundaries. Check
tenant/channel denial, publication state, historical slug and exact/fallback
locale against the embedded provider. Channel reference writes still require
a participant in the owner's transaction. Inventory remaining embedded
dependencies and implement the independent service and transport profile
before promoting readiness. [Published contract](../ports/README.md)

## Release and Data Rollback Readiness

| Field | Blog profile |
| --- | --- |
| Runtime kind / rollback unit | Optional / Component. Coordinate a stateful schema transition with its data and deployed consumers. |
| Data boundary owner | Blog posts, translations, category membership, routes, post/tag/channel links, usage and comment projections, preview tokens and scheduler cursors. See [registered migrations](../src/migrations/mod.rs). |
| Native migrations / supported migration policy | The [central board](../../../../docs/modules/registry.md#module-release-rollback-and-transition-readiness-board) records additive intent. The migration source lacks per-migration safety declarations. Classify and verify them before authorizing a release rollback. |
| Predecessor standby strategy / rollback eligibility | Standby DB + Slot / AutomaticSingleAttempt is the board's target profile. Obtain transition-specific admission and recovery evidence. |
| Recovery invariants | Preserve the deployment epoch, command receipts and monotonic projection fences. Old and upgraded projection writers must not overlap during cutover. |

### Verification record

| Evidence | What it establishes |
| --- | --- |
| [Owner transport run at b2bda88](https://github.com/RusTokRs/RusTok/actions/runs/51527714532) | Nine creation/edit/widget tests exercised strict response handling. Two separately configured PostgreSQL cases were ignored in that run. |
| [Scoped workflow](../../../../.github/workflows/xtask-blog-check-evidence.yml) and [storefront build run](https://github.com/RusTokRs/RusTok/actions/runs/51851355908) | Package and fixture evidence applies to the selected artifact, revision and profile. A WASM build alone does not exercise mounted comment submission. |
| [Projection evidence](../contracts/evidence/blog-comments-event-projection.json) and [consumer smoke evidence](../contracts/evidence/blog-comments-runtime-fallback-smoke.json) | Consult each record's execution status before claiming a live result. |
| [Scaffold plan](../../../../xtask/docs/implementation-plan.md) | Extract a verified operation only after proving it with a second owner. Keep Blog-specific identities and routes out of generator defaults. |


#### Supporting evidence by boundary

| Boundary | Source and test records |
| --- | --- |
| Editor and storefront | [Admin editor](../contracts/evidence/blog-admin-richtext-boundary.json) · [Storefront rendering](../contracts/evidence/blog-storefront-richtext-view.json) · [Comment submission](../contracts/evidence/blog-comments-storefront-write-surface.json) |
| Article integration | [AI draft](../contracts/evidence/blog-ai-richtext-boundary.json) · [Category reindex](../contracts/evidence/blog-category-search-reindex-contract.json) · [Rate limits](../contracts/evidence/blog-graphql-rate-limit-runtime-harness.json) |
| Comment reads and delivery | [Consumer matrix](../contracts/evidence/blog-comments-consumer-static-matrix.json) · [Duplicate delivery](../contracts/evidence/blog-comments-dispatcher-duplicate-delivery.json) |
| Host-selected Comments adapters | [HTTP](../contracts/evidence/blog-comments-http-port-injection.json) · [GraphQL](../contracts/evidence/blog-comments-graphql-port-injection.json) · [Native storefront](../contracts/evidence/blog-comments-storefront-native-port-injection.json) · [Native admin](../contracts/evidence/blog-comments-admin-native-port-injection.json) |

## Channel-owned SEO public route language selection (2027-01-01)

Public SEO by ID and slug select the verified neutral request-local publication
policy before owner reads. The same Blog post response mapper selects the
first exact translation in the configured chain; a missing admitted copy
is a public miss, not a lexical or platform fallback. Disabled translations
are omitted from alternate links while authoring inventory remains intact.
Both pre-read and post-read public visibility checks use the selected active
Channel ID and slug, preserving existing publication-stamp/version fences.

244 scoped Blog cases passed (one ignored; stale cross-project route fixture corrected and focused rerun successful). The scoped SQLite regression exercises configured fallback, exact active Channel identity, withdrawn proof and independent authoring.
