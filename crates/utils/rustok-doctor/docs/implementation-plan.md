# Implementation plan for `rustok-doctor`

Status: `in_progress` — repository hygiene and RusToK-specific analysis,
with ecosystem-complement scope confirmed by the maintainer on 2026-12-24.
This is the single living implementation plan.
The [owner contract](README.md) describes shipped behavior; this plan describes
target work and evidence, not functionality that already exists.

## Current delivery roadmap — 2026-12-23

This is the current decision point; older implementation-slice and environment
blocker records below are historical evidence, not the live stage. There are
two separate milestones: a production-ready **internal code-quality tool**
and evidence-backed extensions for RusToK-specific gaps. The original
D00–D09 shared-analysis/security proposal is a conditional backlog, not
an obligation to build a general Rust static analyzer.

### Scope decision: complement the ecosystem — 2026-12-24

Maintainer decision: **Doctor complements the Rust analysis ecosystem; it
does not replace it.** The purpose is to report actionable RusToK-specific
implementation-quality gaps and violations of stable architecture contracts, including
agent-generated anti-patterns that established tools do not adequately
cover. Existing owner-review restrictions, evidence and strict-gate scope
remain in force; a platform-specific policy is not automatically a native
lint. This decision supersedes any unconditional general-purpose analyzer
or security-engine expansion in the older work breakdown and checkpoints.

- Keep `rustc` and Clippy responsible for compiler and type-aware language
  diagnostics, Cargo Audit/Cargo Deny for their supported dependency and
  policy checks, and established security/verification tools for their
  supported analysis. They may run independently in CI or locally;
  Doctor does not need to invoke, wrap or merge every report. Existing
  optional compiler evidence imports remain supported, not mandatory.
- Before implementing or broadening a native diagnostic, shared flow
  mechanism, or security analysis, record a concrete RusToK witness,
  applicable contract, negative controls and comparison against the pinned
  compiler/Clippy and relevant established tools on the same inputs.
  Check the canonical [compiler overlap register](../../../../docs/standards/logic-hygiene-patterns.md#verified-compiler-overlap).
  If an external tool already owns the signal, delegate to that tool;
  do not reimplement the rule or its generic analysis machinery. Record
  the decision, scope and evidence, not a duplicate executable rule.
- Evaluate [CodeQL for Rust](https://codeql.github.com/docs/codeql-language-guides/codeql-for-rust/)
  and its [query coverage](https://codeql.github.com/codeql-query-help/rust/)
  before investing in generalized CFG, cross-function data flow or taint
  analysis. CodeQL can model additional libraries and expose path evidence;
  verify actual workspace compatibility, framework models, positive and
  negative examples, coverage, time, peak RSS and licensing before adoption.
  [Semgrep](https://docs.semgrep.dev/semgrep-ce-languages) is another
  candidate for supported patterns; check edition-specific limitations.
  [Kani](https://model-checking.github.io/kani/) is a candidate for selective
  proof harnesses, not a substitute for ordinary linting. These are evaluation
  candidates, not integrations already shipped or claims of complete coverage.
- D09 stabilization of the shipped Doctor is now accepted at the
  [final tested revision](#d095-self-contained-acceptance-evidence--2026-12-24).
  Preserve that quality scope and evidence. D00 retains baseline/inventory evidence; D01–D03 may reuse the existing
  local core only for measured uncovered Doctor-owned witnesses, without
  rebuilding general parsing, type resolution, borrowing or interprocedural
  infrastructure. D04–D05 remain deferred and are not automatic bulk
  migrations. D06–D08 remain conditional on an external-tool comparison;
  postpone or retire overlapping work instead of creating a parallel
  general-purpose security analyzer. Independent external runs are a valid
  end state. No new external mandatory dependency, report adapter or CI
  gate is approved by this scope decision.
- For any remaining gap, choose the smallest adequate implementation:
  external configuration/model/query first; then a narrow Doctor rule
  or existing local analysis only when justified by measured distinct
  value. Confirm deduplication and false-positive controls, and preserve
  deterministic reports and resource budgets. If no justified native
  gap remains, stop native development for that family; document external
  coverage or owner verification instead of counting it as active Doctor
  coverage.

### Post-MVP security comparison — 2026-12-24

Maintainer accepted the shipped Doctor MVP and authorized the next security
development stage. D06–D08 are active **evaluation** work, not accepted
scanner capabilities. Keep the 691-test D09 acceptance separate. Start with
D07.1 (unsafe memory), then D07.3 (SQL/injection) and D07.4
(RusToK authorization and tenant authority) as the next high-value slices.
Retain independent scheduled tool runs and the current default Doctor gate.

Input main: `ab17f6cf884e22848657c2ab542c7e23063dbe0b`.
The existing CodeQL Advanced workflow runs Rust in build mode `none`,
with no query-suite override, at 03:17/15:17 UTC and on manual dispatch.
At this checkpoint its newly configured scheduled Rust run is not yet
evidenced. Do not treat old workflow results or a synthetic database as
workspace coverage.

**External analysis eligibility and version.** GitHub documents CodeQL code
scanning for public repositories ([availability](https://docs.github.com/en/code-security/concepts/code-scanning/codeql/codeql-code-scanning)).
The downloaded CLI's LICENSE.md separately restricts free local analysis
to an OSI-approved open-source codebase (or specified demonstration/query
testing uses); RusToK currently uses BSL 1.1, not an OSI-approved license.
Check entitlement/terms before a direct standalone analysis of RusToK.
This checkpoint ran only an independently authored synthetic query-test
crate, not the RusToK source with the CLI. The existing GitHub-managed
workflow is unchanged. See [CLI setup and license notice](https://docs.github.com/en/code-security/how-tos/find-and-fix-code-vulnerabilities/scan-from-the-command-line/set-up-codeql-cli).

Rust-only CodeQL bundle 2.27.7, SHA-256
`dd26c2b3ac35582b6001b67a55165fc335f4678ca01634bf050688d3f4ed5ed9`
([release](https://github.com/github/codeql-action/releases/tag/codeql-bundle-v2.27.7)),
contains `codeql/rust-queries@0.1.48` and
`codeql/rust-all@0.2.27`. Resolving bundled suites gave 38 default
queries (18 in security directories) versus 40 security-extended queries
(20 in security directories). The two additional query files are
`AccessAfterLifetime.ql` and `LogInjection.ql`. The default suite already
contains `AccessInvalidPointer.ql`, SQL injection, command and path
injection, TLS certificate disabling, and uncontrolled allocation size.
These are capabilities of this pinned pack, not evidence that the
scheduled workflow uses this exact pack or that its models cover RusToK.

**Initial ownership and gap map (not a complete D07 inventory):**

| Family | Existing native / owner evidence | Independent tool candidate and unresolved boundary |
| --- | --- | --- |
| D07.1 unsafe memory | `P-RUST-MAYBEUNINIT-PROOF`, `P-RUST-UNSAFE-BLOCK-INVARIANT`, `P-RUST-UNSAFE-SEND-SYNC-CONTRACT`, `P-UNSAFE-VEC-SETLEN`, raw ownership and layout review | Compiler/Clippy for resolved validity diagnostics; CodeQL invalid-pointer and lifetime queries; Miri/Kani selectively, not universal proof. |
| D07.2 FFI | `P-RUST-FFI-UNWIND-BOUNDARY` | No standalone dedicated FFI ABI contract query identified in the resolved suites. Foreign allocator, callback and ownership contracts remain owner review; compare before adding rules. |
| D07.3 injection | `P-RAW-SQL-INTERP`, historical static identifier allowlist false positive | SQL/command/path/XSS queries. Need to validate source, sink and parameter binding models for actual owner APIs. |
| D07.4 authorization / tenant | `P-FAIL-CLOSED`, `P-RUST-TENANT-FIELD-IDENTITY-MISMATCH`, `P-RUST-FORWARDING-AUTHORITY-OMITTED` (contract review), `P-TOKEN-CEILING` (owner review) | General data flow is not a tenant/RBAC policy proof. Require concrete owner authority, identity and effect contracts. |
| D07.5 secrets / crypto | `P-BOUNDED-OWNER-FACTS` (contract review) and owner security contracts | CodeQL hardcoded cryptographic value, weak crypto and sensitive logging queries; secret scanning separately. No actual secret values in examples or evidence. |
| D07.6 network / filesystem | `P-TLS-DANGER-BYPASS` | CodeQL SSRF, path and certificate queries; verify modeled builders and legitimate trust configuration. |
| D07.7 resources / concurrency | `P-UNBOUNDED-ALLOC-OOM`, `P-RUST-UNBOUNDED-CHANNEL`, `P-RUST-UNBOUNDED-TASK-FANOUT` | Allocation query and type-aware Clippy, owner runtime/admission and cancellation contracts. |
| D07.8 error security | `P-ANTI-SWALLOW`, `P-RUST-VALIDATION-FAIL-OPEN`, `P-RUST-AUTH-ERROR-AS-NOT-FOUND`, `P-RUST-CREDENTIAL-ERROR-AS-DENIAL`, `P-RUST-MATCH-ERROR-FALLBACK`, `P-RUST-OPERATION-ERROR-AS-NOT-FOUND`, `P-RUST-GRAPHQL-INTERNAL-ERROR-DISCLOSURE`, `P-RUST-HTTP-INTERNAL-ERROR-DISCLOSURE` (last seven contract review) | Clippy/compiler evidence and query-specific error flow; prove policy before treating error fallback as security failure. |
| D07.9 supply chain | independent Cargo and lockfile checks | Cargo Audit/Deny already configured. Do not copy advisories into a new native scanner. |

Source inspection of the pinned Rust model pack found explicit Axum remote
handler sources and SQLx SQL sinks, but no SeaORM or async-graphql model
entries by those library paths. RusToK uses SeaORM 2.0.2 and async-graphql
7.2.1 (workspace manifest). This is a model-inventory observation, not a
demonstration of missed alerts: interprocedural framework traversal or
other models may still cover a particular call. For D07.3 the next
comparative test should distinguish a modeled SQLx control from SeaORM
`ConnectionTrait::execute_unprepared`, parameterized statements, a static
identifier allowlist, and an actual owner witness. Do not convert the
historical parked SQL/validation corpus into vulnerabilities just because
a query name matches.

**D07.1 first controlled replay.** Create an independent Rust 2024 library
with no dependencies, named `doctor-codeql-smoke`, version 0.1.0, license
MIT. Its following source is deliberately unsafe static-analysis test data:
never execute the positive cases.

```rust
// SPDX-License-Identifier: MIT
// Synthetic static-analysis controls only; never execute positive cases.
pub fn null_across_call() -> u32 {
    read_value(std::ptr::null())
}

fn read_value(pointer: *const u32) -> u32 {
    // SAFETY: deliberately false claim to test that a comment is not proof.
    unsafe { *pointer }
}

pub fn checked_null() -> Option<u32> {
    let pointer = std::ptr::null::<u32>();
    if pointer.is_null() {
        return None;
    }
    // SAFETY: this branch cannot be reached for this known null pointer.
    Some(unsafe { *pointer })
}

pub fn live_pointer() -> u32 {
    let value = 13u32;
    let pointer = &raw const value;
    // SAFETY: value remains live and initialized.
    unsafe { *pointer }
}

pub fn lifetime_ended() -> u32 {
    let pointer = {
        let local = 42u32;
        &raw const local
    };
    // SAFETY: deliberately false claim to test scope/lifetime reasoning.
    unsafe { *pointer }
}

pub fn immediate_uninit() -> u32 {
    // SAFETY: deliberately false claim; this value is uninitialized.
    unsafe { std::mem::MaybeUninit::<u32>::uninit().assume_init() }
}

pub fn initialized() -> u32 {
    // SAFETY: initialized explicitly.
    unsafe { std::mem::MaybeUninit::new(42u32).assume_init() }
}
```

Run on Rust 1.100.1: `cargo clippy --locked --all-targets --message-format=json
-- --force-warn clippy::undocumented_unsafe_blocks`, and Doctor
`hygiene --path <fixture>/src/lib.rs --json` at the input commit.
Build a CodeQL database in `none` mode and analyze only
`queries/security/CWE-825/AccessInvalidPointer.ql` and
`queries/security/CWE-825/AccessAfterLifetime.ql` with the pinned bundle.
Use separate reports; do not merge or upload the synthetic results as
RusToK code-scanning alerts.

| Fixture observation | Doctor source | rustc/Clippy | CodeQL (two selected queries) |
| --- | --- | --- | --- |
| Null passed across a call, dereferenced (line 9) | no finding | no diagnostic | `rust/access-invalid-pointer`, path evidence |
| Null check with rejecting branch (line 18) | no finding | no diagnostic | no finding |
| Live initialized pointee (line 25) | no finding | no diagnostic | no finding |
| Pointee lifetime ended (line 34) | no finding | no diagnostic | `rust/access-after-lifetime-ended`, path evidence |
| Immediate uninitialized `u32` (line 39) | `P-RUST-MAYBEUNINIT-PROOF`, heuristic | `clippy::uninit_assumed_init` error and `invalid_value` warning | no finding from these two queries |
| Initialized `u32` (line 44) | same ID, general audit candidate, not a defect | no diagnostic | no finding |

Doctor scanned one file with zero parse failures; Clippy intentionally failed
on the uninitialized value (normal and test builds each reported it).
CodeQL database creation succeeded in 82.21 s, including first-time Rust
component installation; query analysis and SARIF export succeeded in
65.69 s, two threads, 2048 MiB requested RAM. SARIF contains exactly the
two expected pointer findings; both negative pointer controls are clean.
Sampled process-tree RSS was not reliable in this environment, so peak
RSS and repository-scale time/precision are unmeasured. The two query
results demonstrate actual extra signal beyond the current Doctor and
Clippy, even against misleading SAFETY comments. The compiler/Clippy
already owns the immediate invalid-value signal on this concrete type;
the native general initialization audit is not equivalent. Do not add
native generic pointer/taint machinery for the demonstrated external
coverage or infer an owner vulnerability from this synthetic test.

On unchanged real owner source
`crates/modules/rustok-modules/src/storage_process.rs`, Doctor scans one
file, zero AST parse failures, and two heuristic review findings at lines
54 (`P-RUST-ZEROED-INVALID-TYPE`) and 68 (`P-RUST-MAYBEUNINIT-PROOF`).
The source has a documented initialized writable buffer and successful
FFI return guard before the initialization assumption. This demonstrates
an existing audit candidate, not a confirmed owner defect. ABI and
platform-specific initialization validity require owner proof. No CodeQL
CLI run on this owner file was performed.

Next: review the existing scheduled Rust job and actual extraction/model
evidence; compare default versus extended on the relevant workload before
changing its query configuration. Then test explicit SeaORM/Axum and
async-graphql/tenant/RBAC boundaries. Keep uncovered cases visible, and
only implement a Doctor-owned diagnostic if a current or historical real
owner witness plus safe controls and tool comparison justify it.
No D06–D08 exit is closed by this checkpoint.

### D07.3: SQL injection comparison on actual framework versions — 2026-12-24

Input main: `976b69b86f34f0994f9bafd80e030d1b03fdb16c`.
The first CodeQL comparison established native ecosystem value for pointer
checks; this slice tests SQL model coverage instead of adding another
native taint engine. Use its same pinned CodeQL CLI 2.27.7, query pack
0.1.48 and Rust library pack 0.2.27. The fixture is an independently
authored MIT demonstration/query test, not a CLI scan of the BSL RusToK
codebase. Do not publish its synthetic alerts into the owner's security
dashboard.

Create a separate temporary Rust 2024 library using Rust 1.100.1 with
this manifest (exact direct versions taken from the workspace manifest
and lock; no database servers, migrations, or live HTTP requests):

```toml
[package]
name = "doctor-sql-smoke"
version = "0.1.0"
edition = "2024"
license = "MIT"

[dependencies]
axum = { version = "=0.8.9", default-features = false }
sea-orm = { version = "=2.0.2", default-features = false, features = ["mock"] }
sqlx = { version = "=0.9.1", default-features = false, features = ["postgres"] }
```

The generated lock contains 169 packages and SHA-256
`31e22ec42f4d07d22d451d5a0b58c69ee6e8af25a89b2a270c195596df346896`.
The following source has four positive and three negative cases. The
positive cases are static analysis controls only; never execute them.

```rust
// SPDX-License-Identifier: MIT
// Independent static analysis controls, never expose routes or execute queries.
use axum::{Router, extract::{Path, State}, routing::get};
use sea_orm::{ConnectionTrait, DatabaseConnection, DbBackend, Statement, Value};
use sqlx::{AssertSqlSafe, PgPool, Postgres};

pub fn sea_router() -> Router<DatabaseConnection> {
    Router::new()
        .route("/direct/{name}", get(sea_direct))
        .route("/helper/{name}", get(sea_helper))
        .route("/raw/{name}", get(sea_raw))
        .route("/bound/{name}", get(sea_bound))
        .route("/allow/{name}", get(sea_allowlist))
}

pub fn sqlx_router() -> Router<PgPool> {
    Router::new()
        .route("/dynamic/{name}", get(sqlx_dynamic))
        .route("/bound/{name}", get(sqlx_bound))
}

async fn sea_direct(State(db): State<DatabaseConnection>, Path(name): Path<String>) {
    drop(db.execute_unprepared(&format!("SELECT id FROM demo WHERE name = '{name}'")).await);
}

async fn sea_helper(State(db): State<DatabaseConnection>, Path(name): Path<String>) {
    let sql = build_query(&name);
    drop(db.execute_unprepared(&sql).await);
}

fn build_query(name: &str) -> String {
    format!("SELECT id FROM demo WHERE name = '{name}'")
}

async fn sea_raw(State(db): State<DatabaseConnection>, Path(name): Path<String>) {
    let stmt = Statement::from_string(DbBackend::Postgres, build_query(&name));
    drop(db.execute_raw(stmt).await);
}

async fn sea_bound(State(db): State<DatabaseConnection>, Path(name): Path<String>) {
    let stmt = Statement::from_sql_and_values(
        DbBackend::Postgres, "SELECT id FROM demo WHERE name = $1", [Value::from(name)],
    );
    drop(db.execute_raw(stmt).await);
}

async fn sea_allowlist(State(db): State<DatabaseConnection>, Path(name): Path<String>) {
    let table = match name.as_str() {
        "a" => "demo_a",
        "b" => "demo_b",
        _ => return,
    };
    drop(db.execute_unprepared(&format!("SELECT id FROM {table}")).await);
}

async fn sqlx_dynamic(State(pool): State<PgPool>, Path(name): Path<String>) {
    let sql = build_query(&name);
    drop(sqlx::query::<Postgres>(AssertSqlSafe(sql)).execute(&pool).await);
}

async fn sqlx_bound(State(pool): State<PgPool>, Path(name): Path<String>) {
    drop(sqlx::query::<Postgres>("SELECT id FROM demo WHERE name = $1").bind(name).execute(&pool).await);
}
```

`cargo check --locked --lib` and `cargo clippy --locked --lib -- -D warnings`
both succeeded. No route or query was executed, and no workspace-wide
build/test was started. Source inspection confirms SeaORM 2.0.2's
`execute_unprepared(&self, sql: &str)` and `Statement::from_string`
accept raw SQL strings, whereas `Statement::from_sql_and_values`
separates SQL text from the value list. SQLx 0.9.1 requires an
explicit `AssertSqlSafe` wrapper for this dynamic string control; the
wrapper is not escaping or validation. See [SeaORM raw SQL](https://www.sea-ql.org/SeaORM/docs/basic-crud/raw-sql/),
[SQLx parameter binding](https://docs.rs/sqlx/0.9.1/sqlx/query/struct.Query.html)
and [CodeQL Rust library modeling](https://codeql.github.com/docs/codeql-language-guides/customizing-library-models-for-rust/).

Baseline: Doctor scans one source with zero AST parse failures.
`P-RAW-SQL-INTERP` reports the direct formatted SQL at line 23 and the
closed identifier allowlist at line 53 (the latter is a review false
positive, not an injection). It misses cross-function construction at
line 28, raw Statement construction at line 36, and SQLx at line 58.
Clippy has no SQL findings; it is not a SQL taint checker.

CodeQL created a database from the fixture in 115.01 s and ran the
unmodified upstream `rust/sql-injection` query in 104.96 s, returning
**zero findings** with successful SARIF execution. All four synthetic
positive cases are missed in the default result; do not assume documented
SQLx model coverage means the actual dynamic string reaches the sink.

An experimental two-entry model added
`<sea_orm::database::connection::ConnectionTrait>::execute_unprepared`
argument 0 and `<sea_orm::database::statement::Statement>::from_string`
argument 1 as `sql-injection` sinks. On the exact same database it returned
**one finding, line 23**, with path evidence; no false positives on the
three negative cases. The SQL text produced in a helper remains missed.

A local diagnostic query enumerated resolved calls, SQL sources and SQL
sinks in that model run. Axum `get` resolves and creates sources for all
seven registered handlers. The raw SeaORM sink resolves at lines 23, 28
and 53; the trial Statement sink resolves at 36; the existing SQLx sinks
resolve at 58 and 62. Thus missing findings at 28, 36 and 58 are not
explained by missing source/sink declarations alone. They share the
helper-produced formatting path; the exact incomplete transfer is not
yet isolated. Do not add a name-based taint summary to paper over it.

| Control | Doctor | CodeQL default | Final opt-in model |
| --- | --- | --- | --- |
| Direct unprepared SQL (23) | finding | missed | finding |
| Helper-built unprepared SQL (28) | missed | missed | missed |
| Helper-built raw Statement (36) | missed | missed | missed |
| Bound values (41–44) | clean | clean | clean |
| Closed allowlist (53) | review false positive | clean | clean |
| SQLx helper with explicit assertion (58) | missed | missed | missed |
| SQLx bound value (62) | clean | clean | clean |

The narrowed, opt-in [model pack](../../../../.github/codeql/rust-security-models/README.md)
contains only the verified `execute_unprepared` sink entry and pins
`rust-all@0.2.27`; the unverified Statement model is not shipped. It is
not enabled in CI. The exact checked-in pack returned the same single finding at line 23
in a 25.09 s warm rerun (largest-child peak RSS 1,994,024 KiB).
CodeQL ran with two threads and 4096 MiB requested RAM; cold
database creation and query runs reported largest-child peak RSS of
2,181,100 KiB and 2,365,444 KiB respectively (not aggregate process-tree
RSS). This is a small synthetic database, not platform-scale performance.
Do not switch or combine tools at this point.

Real-owner controls, independently inspected and scanned with the shipped
Doctor: `crates/utils/rustok-migrations/src/verification.rs` (quoted
identifier constructions at lines 214–219 and 377), and
`crates/modules/rustok-modules/src/oci_admission.rs` (bound semantic
values and backend-specific placeholders at lines 249–263), both return
zero AST parse failures and no `P-RAW-SQL-INTERP` findings. These are
control shapes, not claims of general SQL safety or proof that every
caller is authorized. The CodeQL CLI did not analyze these owner files.
Rechecking the 21-file historical D04 source corpus with Doctor found
the same single SQL finding: `apps/server/src/services/oauth_token_service.rs:1450`,
where the loop destructures a fixed three-table list at lines 1440–1444.
This is the previously classified closed-identifier review false
positive; the independent synthetic allowlist reproduces that problem.
Keep it on the narrow precision backlog, with positive controls for
shadowing, mutable values and nonliteral entries before any suppression.
The previously parked D04 corpus provided no confirmed owner injection
defect. Do not make its advisory findings blocking, broaden blanket name
matching, or retire the existing Doctor review until real owner coverage
and precision have been verified.

Next: isolate cross-function format transfer and the SQLx assertion
wrapper with smaller controls; test a direct SQLx query and direct
Statement constructor separately before expanding models. Compare actual
scheduled extraction and qualified owner evidence when available; then
review RusToK tenant/RBAC authority contracts. D07.3 remains open.

### D07.3: isolate helper transfer and Statement SQL text — 2026-12-24

Input main: `e4fed9bb642e1d63d651c54fd477d072a5fb5c6f`.
Continue the seven-case comparison with a second independent, static-only
MIT fixture. This is not a direct CodeQL analysis of RusToK. Keep the
same exact direct dependency versions and features, Rust 1.100.1 and
CodeQL 2.27.7/`rust-queries@0.1.48`/`rust-all@0.2.27` from the previous
checkpoint. Rename the independent package to `doctor-sql-flow`.
Its generated 169-package lock SHA-256 is
`d35e6d81afd7a89683d2e2fa64b5b5ee994deb9acc663e367c2b853bcd6f4bc1`.
The fixture deliberately separates a direct SQL sink, implicit
`&String` to `&str` conversion, explicit conversion, owned and borrowed
helper arguments, identity returns, SQL text versus bound values, and
the SQLx 0.9.1 assertion wrapper. Do not expose these routes or execute
their SQL.

```rust
// SPDX-License-Identifier: MIT
// Independent static-analysis controls. Never serve routes or execute queries.
use axum::{Router, extract::{Path, State}, routing::get};
use sea_orm::{ConnectionTrait, DatabaseConnection, DbBackend, Statement, Value};
use sqlx::{AssertSqlSafe, PgPool, Postgres};

pub fn sea_routes() -> Router<DatabaseConnection> {
    Router::new()
        .route("/direct/{name}", get(sea_direct))
        .route("/implicit/{name}", get(sea_implicit))
        .route("/explicit/{name}", get(sea_explicit))
        .route("/owned/{name}", get(sea_owned))
        .route("/borrowed/{name}", get(sea_borrowed))
        .route("/identity/{name}", get(sea_identity))
        .route("/str-identity/{name}", get(sea_str_identity))
        .route("/statement/{name}", get(sea_statement))
        .route("/mixed/{name}", get(sea_mixed))
        .route("/bound/{name}", get(sea_bound))
        .route("/constant/{name}", get(sea_constant))
        .route("/allow/{name}", get(sea_allow))
}

pub fn sqlx_routes() -> Router<PgPool> {
    Router::new()
        .route("/direct/{name}", get(sqlx_direct))
        .route("/owned/{name}", get(sqlx_owned))
        .route("/helper/{name}", get(sqlx_helper))
        .route("/bound/{name}", get(sqlx_bound))
}

fn build_str(name: &str) -> String {
    format!("SELECT id FROM demo WHERE name = '{name}'")
}
fn build_owned(name: String) -> String {
    format!("SELECT id FROM demo WHERE name = '{name}'")
}
fn build_borrowed(name: &String) -> String {
    format!("SELECT id FROM demo WHERE name = '{name}'")
}
fn identity(name: String) -> String { name }
fn str_identity(name: &str) -> &str { name }
fn constant_query(_: String) -> String { "SELECT 1".to_owned() }

async fn sea_direct(State(db): State<DatabaseConnection>, Path(name): Path<String>) {
    drop(db.execute_unprepared(&format!("SELECT id FROM demo WHERE name = '{name}'")).await);
}
async fn sea_implicit(State(db): State<DatabaseConnection>, Path(name): Path<String>) {
    drop(db.execute_unprepared(&build_str(&name)).await);
}
async fn sea_explicit(State(db): State<DatabaseConnection>, Path(name): Path<String>) {
    drop(db.execute_unprepared(&build_str(name.as_str())).await);
}
async fn sea_owned(State(db): State<DatabaseConnection>, Path(name): Path<String>) {
    drop(db.execute_unprepared(&build_owned(name)).await);
}
async fn sea_borrowed(State(db): State<DatabaseConnection>, Path(name): Path<String>) {
    drop(db.execute_unprepared(&build_borrowed(&name)).await);
}
async fn sea_identity(State(db): State<DatabaseConnection>, Path(name): Path<String>) {
    let name = identity(name);
    drop(db.execute_unprepared(&format!("SELECT id FROM demo WHERE name = '{name}'")).await);
}
async fn sea_str_identity(State(db): State<DatabaseConnection>, Path(name): Path<String>) {
    let name = str_identity(name.as_str());
    drop(db.execute_unprepared(&format!("SELECT id FROM demo WHERE name = '{name}'")).await);
}
async fn sea_statement(State(db): State<DatabaseConnection>, Path(name): Path<String>) {
    let stmt = Statement::from_string(DbBackend::Postgres, format!("SELECT id FROM demo WHERE name = '{name}'"));
    drop(db.execute_raw(stmt).await);
}
async fn sea_mixed(State(db): State<DatabaseConnection>, Path(name): Path<String>) {
    let stmt = Statement::from_sql_and_values(
        DbBackend::Postgres, format!("SELECT id FROM demo WHERE name = '{name}' AND enabled = $1"),
        [Value::from(true)],
    );
    drop(db.execute_raw(stmt).await);
}
async fn sea_bound(State(db): State<DatabaseConnection>, Path(name): Path<String>) {
    let stmt = Statement::from_sql_and_values(
        DbBackend::Postgres, "SELECT id FROM demo WHERE name = $1", [Value::from(name)],
    );
    drop(db.execute_raw(stmt).await);
}
async fn sea_constant(State(db): State<DatabaseConnection>, Path(name): Path<String>) {
    drop(db.execute_unprepared(&constant_query(name)).await);
}
async fn sea_allow(State(db): State<DatabaseConnection>, Path(name): Path<String>) {
    let table = match name.as_str() { "a" => "demo_a", "b" => "demo_b", _ => return };
    drop(db.execute_unprepared(&format!("SELECT id FROM {table}")).await);
}
async fn sqlx_direct(State(pool): State<PgPool>, Path(name): Path<String>) {
    drop(sqlx::query::<Postgres>(AssertSqlSafe(format!("SELECT id FROM demo WHERE name = '{name}'"))).execute(&pool).await);
}
async fn sqlx_owned(State(pool): State<PgPool>, Path(name): Path<String>) {
    drop(sqlx::query::<Postgres>(AssertSqlSafe(name)).execute(&pool).await);
}
async fn sqlx_helper(State(pool): State<PgPool>, Path(name): Path<String>) {
    drop(sqlx::query::<Postgres>(AssertSqlSafe(build_str(&name))).execute(&pool).await);
}
async fn sqlx_bound(State(pool): State<PgPool>, Path(name): Path<String>) {
    drop(sqlx::query::<Postgres>("SELECT id FROM demo WHERE name = $1").bind(name).execute(&pool).await);
}
```

`cargo check --locked --lib --jobs 2` succeeded (42.69 s). Scoped Clippy
with `-D warnings -A clippy::ptr_arg` also succeeded; the single explicit
exception is intentional only in this test fixture so the borrowed
`&String` and `&str` controls can be contrasted. No workspace build/test,
route execution or database service was started.

Run `codeql database create` in Rust build-mode none. Analyze the
unchanged upstream `SqlInjection.ql` query first with the existing
opt-in model pack 0.0.1, then with the trial model extensions. Use
the same database and query each time, `--rerun`, and assert the exact
line set of successful SARIF results. No synthetic findings are uploaded.

The shipped Doctor at the input revision scanned this one source file
without AST parse failures and returned SQL review lines 45, 61, 65,
89. Line 89 is a closed identifier allowlist: advisory false positive,
not an injection. The original external pack sees a different subset.

| Static control | Expected | Doctor SQL review | Model 0.0.1 | Trial and final model 0.0.2 |
| --- | --- | --- | --- | --- |
| Direct SeaORM interpolation (45) | positive | yes | yes | yes |
| Helper, implicit `&String` → `&str` (48) | positive | no | no | no |
| Helper, explicit `as_str` (51) | positive | no | no | no |
| Helper, owned String (54) | positive | no | yes | yes |
| Helper, borrowed `&String` (57) | positive | no | no | no |
| Owned identity return (61) | positive | yes | yes | yes |
| Borrowed identity return (65) | positive | yes | no | no |
| Direct `Statement::from_string` (68) | positive | no | no | yes |
| Dynamic SQL text with separate bound value (73) | positive | no | no | yes |
| Static SQL with dynamic bound value (80) | negative | no | no | no |
| Helper returns constant despite tainted argument (85) | negative | no | no | no |
| Static identifier allowlist (89) | negative | review false positive | no | no |
| SQLx assertion wrapping formatted SQL (92) | positive | no | no | yes |
| SQLx assertion wrapping owned request string (95) | positive | no | no | yes |
| SQLx assertion wrapping borrowed helper output (98) | positive | no | no | no |
| SQLx static SQL plus bound value (101) | negative | no | no | no |

The model extension experiment separately added two SeaORM SQL text
sinks (argument 1 of `Statement::from_string` and
`Statement::from_sql_and_values`). Crucially it did not model the bound
value list as a SQL sink. It also tested a SQLx sink for
`Argument[0].Field[sqlx_core::sql_str::AssertSqlSafe(0)]` at the
existing canonical `sqlx_core::query::query` function. The tuple wrapper
field is meaningful SQL text; merely constructing an assertion does
not make it a sanitizer or a sink elsewhere. These are precise library
models, not a heuristic blessing of arbitrary wrappers or new queries.

The resulting [opt-in model pack](../../../../.github/codeql/rust-security-models/README.md)
0.0.2 contains those three additional rows. Baseline returned 3/12
expected positive findings, the trial and exact checked-in pack returned
7/12, with no findings at any of the four negative controls. The final
pack's expected SARIF result lines are exactly 45, 54, 61, 68, 73, 92,
95 (no duplicates). All selected queries succeeded. Creation took
114.52 s (largest child RSS 2,356,548 KiB); baseline query 126.57 s
(2,285,916 KiB); trial warm query 25.45 s (2,024,572 KiB).
The exact final pack rerun took 24.21 s (2,004,336 KiB largest-child RSS).
These are two-thread, 4096 MiB requested-RAM synthetic measurements,
not an aggregate RSS guarantee or full workspace timing. No workflow
configuration, native rule or production gate changed.

The differentiating controls show that global analysis is not categorically
broken: owned String transfer through both formatting and identity helpers
is detected. In the tested borrowed shapes, even explicit as_str and
&String without implicit String-to-str coercion are missed. This narrows
the remaining gap to reference-related transfer/formatting (not just an
absent SeaORM sink); the exact internal failed step is not proven by
these outcomes. Do not fabricate an entry for the demonstration helper,
globally force references to be tainted, infer that String ownership
changes security, or duplicate general CodeQL flow machinery in Doctor.
Report the narrowed upstream reference limitation for the pinned version,
keep the native heuristic in place, and require real owner evidence
before adding a specialized Doctor fallback. The three new model rows
solve independent sink/model gaps without resolving borrowed helpers.

A real control read in `crates/modules/rustok-modules/src/security_epoch.rs`
(lines 190–205) uses a backend-selected fixed SQL suffix in a raw
Statement constructor. Doctor scans it without AST failure or SQL
interpolation findings. This is a control shape, not proof of actual
CodeQL coverage; standalone CodeQL was not run on BSL owner source.
Next review actual scheduled Rust extraction/results, then prioritize
tenant/RBAC contract comparisons instead of indefinitely expanding a
generic reference analyzer. D07.3 remains open.

### D07.4: first native host RBAC authority contract — 2026-12-24

Input main: `0b657bdfffbc0dbf39856fc7090169451639b1b5`.
Start with the real security contract, not a generic search for
authorization method names. The historical Channel REST fix
[3e3c012](https://github.com/RusTokRs/RusTok/commit/3e3c0121fa9d817ca4c1001dcbcdde8684af1632)
replaced unscoped persisted permission resolution with a token-effective
gate. Current `apps/server/src/middleware/auth_context.rs` lines 222–244
and 284 now create and install an authenticated request scope around the
handler; `RbacService` validates the matching scope before resolving
persisted authority. The old detection proposal for
`P-TOKEN-CEILING` based on mere method use would therefore be inaccurate.
The hygiene catalog now explicitly distinguishes scope-aware calls from
unscoped re-resolution. Do not automate this older pattern by name.

**Evidence-backed distinct contract.** The accepted
[invalidated RBAC request-snapshot ADR](../../../../DECISIONS/2026-11-02-invalidated-rbac-request-scope.md)
distinguishes missing scope (`Ok(None)`) from invalid matching scope
(`Err`). The canonical host scope module exposes a checked lookup and
a legacy Option-returning lookup. The latter can be legitimate when
missing/invalid both deny; it is not a sound absent-scope sentinel
before the owner grants fallback. The relevant historical change
[580428f](https://github.com/RusTokRs/RusTok/commit/580428f69cc7c07cab2c4a30749a28f56aed00c5)
changes all three permission gates to the fallible lookup. On the exact
historical parent `f60aecb596ceeeff159b4f3c449000c6bbf83203`, the
same host service has a direct Option read followed immediately by
persisted authorization in `has_permission`, `has_any_permission`,
and `has_all_permissions`. This is an already-fixed source witness;
do not call the current platform vulnerable.

**Ecosystem comparison.** The pinned Rust 1.100.1 Clippy strict
(`-D warnings`) run on an independently authored minimal typed fixture
with the same Option-returning and fallible scope APIs plus the same
two alternative gate shapes passed without a diagnostic. This is
Rust-valid code; its safety depends on the owner-defined absence versus
invalidity contract. The previously resolved CodeQL Rust query inventory
does not contain this RusToK authority-state contract. No CodeQL or
Clippy run against the complete historical BSL server workspace is
claimed; no new generic data-flow engine or external requirement is
needed. Existing host lifecycle and authority source verifiers were
searched: none checks this exact lossy-lookup/adjacent-fallback shape.
They remain independent.

Added `P-RBAC-SCOPE-INVALIDITY-FALLBACK` as a **ContractReview**
native rule, High severity / heuristic confidence, using the existing
AST scanner and report pipeline only. Scope is the canonical host
`apps/server/src/services/rbac_service.rs` file and three permission
gate entrypoints. The lookup must resolve syntactically through an
explicit canonical import (including aliases) or qualified path; its
successful direct Option branch returns `Ok` and the immediately
following awaited, error-propagating persisted authorization call uses the same bare selector
arguments. Skip conditional/ambiguous local item shapes, name shadows,
unrelated imports, different selectors, checked lookup and nonadjacent
fallback. No claim is made about other functions, dynamic call
resolution, actual feasibility, or all possible authorization bypasses.
The rule remains opt-in; no strict default or CI trigger changes.

**Verified comparison:** shipped baseline (input main) on both exact
historical service snapshots returned zero findings, no AST failures.
Candidate reports three heuristic findings at lines 76, 140 and 205 on
the parent; zero on the fixed snapshot. All other finding objects
remain identical. Both versions on current `apps/server/src` scan 410
Rust files, 129 inclusive findings, zero parse failures, byte-identical
reports. The two focused Doctor tests passed (owner/alias/qualified paths,
all three gates, negative mismatched selector, conditional test,
shadowing, checked lookup, preceding guard, deny-only, unrelated file
and CLI scope behavior). Scoped Doctor Clippy, formatter,
documentation verification, remediation gate and strict new-finding
check (six changed Rust files, zero findings) passed. Catalog coverage:
834 = 219 native + 12 compiler + 603 owner review, including 71 native
contract-review IDs (148 ordinary source IDs).

The new diagnostic guards one historically demonstrated, current owner
contract; D07.4 remains open for additional tenant/identity and authority
boundaries. No full workspace tests, server/runtime authorization tests,
CodeQL workflow dispatch, or production owner source changes occurred.

### D07.4: tenant positive cache identity boundary — 2026-12-24

Input main: `497e4a0b13e38f32d4dc90368bb380a08ca4f718`.
The tenant isolation review first checked the historical Channel REST DTO
split [c04f05c](https://github.com/RusTokRs/RusTok/commit/c04f05c8e694ec8671f44c46be409a687508fb01).
Its before version already set the owner input's tenant from the admitted
`CurrentTenant`; the split improved structural isolation but did not
demonstrate a cross-tenant write on those bytes. Do not invent a rule
claiming the mere use of an owner DTO in a transport is a vulnerability.

**Real fixed witness:** [30a89cb](https://github.com/RusTokRs/RusTok/commit/30a89cb67454edeef7bb0cc48a868b8c886e4f2d)
added local selector and active-state validation to the positive tenant
cache path. The exact parent is
`497bc7cbe03243ddfa89c4647c8407688026f527`. Before the fix,
`TenantCacheInfrastructure::get_or_load_with_coalescing` converted the
fresh context into the cache envelope directly and returned the converted
cache result directly. A matching envelope schema/version and cache key
are not proof of its payload identity. The canonical fixed routine gates
the nonnil ID, requested UUID/slug/host and active state before a positive
fill and again before returning hit, filled or coalesced results. Current
owner documentation and implementation keep the cache generation freshness
checks as a separate obligation. See [tenant cache source catalog entry](../../../../docs/standards/logic-hygiene-patterns.md)
`P-TENANT-CACHE-PAYLOAD-IDENTITY`.

**Ecosystem and existing checks.** The independent Rust 1.100.1 typed
comparison on a minimal static-only crate with a toy cache envelope,
the same direct fill/return shapes and an explicit identity/activity
validator passed Clippy `-D warnings` entirely. Compiler validity and
cache payload authority are different questions. The previously resolved
CodeQL Rust query inventory has no RusToK-specific selector/positive
cache contract; no standalone analysis of BSL owner code is claimed.
The existing tenant FBA/cache architecture source verifiers already
check owner port wiring, schema/version, canonical cache composition,
typed envelopes and bounded generation operations, but do not check
these specific absent-validator conversion shapes. They remain independent.

Registered the existing owner catalog ID `P-TENANT-CACHE-PAYLOAD-IDENTITY`
as a narrow **ContractReview** source observation (High, heuristic).
Only the canonical `apps/server/src/middleware/tenant.rs` AST host
`TenantCacheInfrastructure::get_or_load_with_coalescing` method is
eligible. The first candidate must be the cache-service
`load_enveloped_or_fill` loader closure, directly reading the loader's
context and converting that binding into the positive envelope. The
second candidate must decode the same awaited cache receipt's value and
return it directly or via an immediate binding. Respect a visible local
canonical validation, skip unrelated owners, conditional/ambiguous
local structures, shadowing, different output bindings and other cache
paths. The two independent observations describe absent visible identity
admission, not exploitability or proof of faulty context at runtime.
The checker does not prove that a visible validator checks the right
value, propagates failure or is reachable; those remain owner concerns.
No change to native general data flow, owner runtime, automatic gates or
CI scheduling.

**Evidence:** Doctor at input revision returned zero observations with
zero AST failures on the before and fixed snapshots. The candidate
reported exactly two heuristic observations on the historical parent
(lines 645 and 678), zero on the fixed snapshot, with no other finding
changes. On temporary copies of current tenant middleware, removing
only the fill validation yields one fill observation; restoring the old
direct return yields one return observation; both changes yield both.
Removing only the current return-validation statement and retaining the
decoded-context binding is also covered. These are static regression
mutations, not modifications to production source. Actual current
`apps/server/src` inclusive reports remain byte-identical (410 Rust
files, 129 observations, zero parse failures).

Two focused tests (positive/negative forms, independent boundaries,
checked paths, path/owner/type controls, shadowed bindings and opt-in
CLI scope), scoped Doctor Clippy/fmt, docs, remediation gate,
catalog coverage and strict delta passed. Catalog remains 834 entries:
220 native, 12 compiler, 602 owner-review, 72 native contract-review
(148 default native IDs). Only the coverage disposition of this one
existing catalog entry changed; the broader policy remains owner review.
No full platform or server runtime tests were executed. D07.4 is still
open for additional tenant-bound authority witnesses.

### D07.4: Channel facts must preserve the admitted tenant — 2026-12-24

Input main: `3b80281d5df932a230d1adb32f24ec54cd8df82e`. This is the next
owner-specific authority boundary after RBAC snapshot invalidity and
positive tenant cache identity. Use the existing catalog contract
`P-CHANNEL-AUTH-FACT-TENANT-BINDING`; Channel routing is never a tenant
selector or an authentication provider.

**Historical witness:** [aa9abe8](https://github.com/RusTokRs/RusTok/commit/aa9abe8a7dbf45596049d153790c387439d47175),
parent `319a61c2673b11635ca378b795215c720db228b1`, replaces the direct
admitted-user OAuth app projection in
`apps/server/src/middleware/channel.rs::build_request_facts` with
rejections for a foreign AuthContext, a mismatched HTTP admission
tenant binding and a foreign admitted principal tenant. The admitted
tenant remains the source of routing scope. The current owner code
preserves those three checks before the Channel facts delegate and
before custom-router client-ID lookup/cache access. This is a fixed
historical witness, not a statement about an open exploit.

**Distinct signal.** The existing `verify-runtime-context-invariants.mjs`
checks the admitted app projection, current-tenant OAuth lookup, locale
and cache-key facts. It passes on current source and on temporary copies
where each of the three mismatch checks is removed individually or all
are removed together. The verifier experiment uses an isolated copy
overriding only the Channel-source input, not the production verifier or
owner source. The pinned Rust 1.100.1 Clippy strict pass on an
independent typed demonstration of the legacy projection and its checked
replacement also produces no diagnostic. These conditions are valid
Rust and specific RusToK identity policy, not a compiler error. The
previous CodeQL Rust query inventory does not define this owner
authority-binding contract; no standalone CLI scan of the BSL owner
sources is claimed. Keep the existing source verifier and general
security tools independent.

Registered the existing owner ID as a High/heuristic **ContractReview**
native AST observation (not a new default lint or a general analyzer).
It targets the canonical host `build_request_facts` function with a
selected tenant and Extensions input, the exact recognized admitted
OAuth projection and same tenant/app delegation to the fact builder.
The historical unchecked Option chain and the canonical authenticated
match-arm projection are supported. Report a missing preceding
AuthContext mismatch rejection separately from one or both missing
admission/principal tenant mismatch clauses. The direct recognized
rejecting checks, including either order of the comparison operands,
are accepted. Other equivalent guard formulations, preceding helper
calls, unrelated types, different delegation and ambiguous AST shapes
are deliberately not inferred. A source observation does not prove
guard dominance, actual identity compromise or exploitability.

**Verified evidence:** baseline Doctor returned two unrelated existing
findings on each exact historical service snapshot, with no parse
failures. Candidate returns two additional contract observations at
lines 315 and 320 on the parent and zero on the fixed snapshot; all
other finding objects in each snapshot are unchanged. On temporary
current-source mutations, deleting only the AuthContext guard returns
one AuthContext observation, deleting only the HTTP admission binding
or only the principal tenant check returns one admission observation
each, and deleting all returns two observations. No production source
was modified by these test mutations. On the current server source
corpus, inclusive reports remain byte-identical before/after (410 Rust
files, 129 findings, zero parse failures).

Focused hygiene/CLI scope tests passed, including the historical and
current shapes, three single-check deletions, reversed comparisons,
alternate guard/helper skip controls, different selectors/delegation,
unrelated files and test-scope exclusion. Scoped Doctor Clippy/fmt,
docs, remediation gate, catalog and strict delta passed (six changed
Rust sources, zero new strict findings and zero parse failures).
Catalog remains 834 = 221 native + 12 compiler + 601 owner review,
including 73 native contract-review IDs (148 ordinary source IDs).
No full workspace/server runtime or heavy CI tests were dispatched.

D07.4 now has three verified native owner-contract slices. Further
expansion should stay evidence-driven. A useful next step is D06's
security inventory/projection: separate existing native security
review from ordinary engineering findings without importing or
duplicating general ecosystem reports or expanding default gates.
D07.4 itself remains open; the three slices are not a proof of platform
tenant isolation.

### D06: initial executable security classification and redacted projection — 2026-12-24

Input main: `78af5be894f697490f74f6aea6c1fd2cb6aa6d09`.
Maintainer continued with a separate security view after three verified
native D07.4 authority checks. This is a selection of existing diagnostics,
not another scanner or an external-report merger. It does not activate
the experimental CodeQL model or change scheduled CI.

- The canonical executable catalog assigns one explicit primary
  `SecurityFamily` to 33 audited IDs (32 native, one optional compiler
  `P-RUST-STATIC-MUT-REFERENCE`, 12 of the 33 contract-review only).
  Authorization, memory safety, FFI, injection, network/filesystem,
  resource safety, error security, information exposure and deployment
  security are initial review families. Ordinary performance, redundant
  syntax, generic error/style patterns and unreviewed owner-only entries
  are **not selected**, not certified safe. No rule IDs were renumbered;
  confidence, impact, evidence and existing scope remain independent.
  The ordinary 834-entry coverage report is unchanged.
  `coverage --security [--json]` lists the executable selected rules
  with family, producer and contract-review status, and explicitly counts
  the 601 unclassified owner-review catalog entries. No claim of complete
  D07 family coverage, secret discovery, cryptographic proof or dependency
  scanning is made.
- `doctor security` (standalone, shared CLI library and xtask's existing
  dispatch) applies that catalog filter before comparison of Git baseline
  multiset identities. It automatically includes classified contract-review
  candidates. Same discovery/worker/source limits and rule/ignore,
  severity, confidence and optional cargo-diagnostics selectors; nonsecurity
  explicit `--rule` IDs are rejected. Existing staged/compiler and
  only-new/compiler constraints remain.
- Text, JSON (`scope: security_review`), summary, CSV and Markdown use the
  same report pipeline; redact source snippets, dynamic message/fix and
  incomplete-source details **after** comparing existing finding
  identities and before report retention. Preserve rule name, ID,
  severity/confidence, evidence kind, displayed location and line. Static
  family-labelled review message points to local source/catalog; displayed
  paths escape control/bidirectional characters and spreadsheet formula
  prefixes. Security execution errors do not expose source-derived
  details. Patches, suggestions and GitHub annotations are explicitly
  unavailable in this redacted projection. Source path/location metadata
  is retained; reports still need appropriate handling.
- Default security view is advisory. Explicit security `--strict` /
  `--fail-on` uses only high-confidence **code-quality-scope** classified
  findings and returns 2 for incomplete gated source analysis or failed
  imported compiler build. Classified contract advisories are visible but
  never blocking. Ordinary hygiene and its explicit inclusive advisory
  restrictions are unchanged. No candidate is declared a confirmed
  vulnerability by severity/confidence alone.

**Verification:** four new focused tests (three CLI, one path rendering)
and legacy catalog CLI test passed. The CLI tests cover selective mixed
scope, redaction with synthetic credential-shaped literals in JSON,
CSV, Markdown and text, strict/advisory separation, focused rules,
ignored findings, empty and incomplete source reports, one optional
compiler signal, nonsecurity compiler filter, sanitized capture error,
staged versus changed inputs, and exact `--only-new` identity comparison
before redaction. Scoped Clippy/fmt, docs, remediation and strict delta
passed without a full package/workspace test run. On the real server
scope, 410 Rust files / 129 inclusive findings / no parse failures,
legacy hygiene and ordinary catalog JSON are byte-for-byte unchanged.
The security projection reports 16 findings, exactly the classified
subset by original rule ID, title, severity, confidence, location and
evidence; reports at one/four workers are byte-identical. Nine are
information-exposure reviews, three authorization, two memory-safety,
one injection and one deployment-security review. These numbers are
source review observations, not a count of actual vulnerabilities. The
xtask entrypoint directly calls the shared library; it was not separately
rebuilt in this checkpoint.

D06.3's initial selectable projection is implemented. D06.1's complete
owner-review/family inventory, D06.2 richer evidence classification and
D06.4/5 any safe additional report formats and expanded acceptance
remain open. Do not reintroduce raw source into security outputs to
complete a checklist. D07–D08 remain evidence-driven; no blanket rule
count or new static-analysis engine is approved.

### D06: conservative evidence profiles and redacted review guidance — 2026-12-24

The initial 33 selected IDs now carry one static profile in their existing
executable registry declarations: primary family, conservative evidence
level, supported-pattern observation and owner verification/remediation
guidance. Eighteen are `potential_vulnerability` and fifteen are
`review_candidate`. None is a confirmed vulnerability verdict. This
classification is intentionally rule-level: multiple variants can share an
ID, and the original rule name, evidence producer and location remain the
finding-specific metadata. Confidence and impact retain their existing
meaning, independent of evidence level and contract-review scope.

Security text/CSV/Markdown/JSON messages use only these static observations
and recommendations; raw captured text, dynamic messages and suggested
fixes remain omitted. Security JSON adds a deterministic `security_rules`
map keyed only by IDs in the final filtered findings (empty if none).
Coverage security JSON and the library `security_profile` expose the same
profiles; ordinary hygiene/coverage serialization and detection are unchanged.
No new analyzer, new detector, gate, or CI trigger is introduced.

**Verification:** the three security CLI tests and legacy catalog test
passed with additional assertions for both evidence levels, per-ID profile
parity, source/credential redaction across existing formats, filtering,
empty results, compiler evidence and baseline identity. Scoped Clippy and
formatting passed. Exact previous and candidate binaries on 410 real
server Rust files produced byte-identical inclusive hygiene and ordinary
coverage JSON (129 inclusive findings), and identical security report
metadata and count (16 findings spanning five IDs, no parse failures).
Only the intentionally revised messages and new profile map differ;
candidate security JSON is identical at one and four workers. Eleven
observations have potential-vulnerability profiles, five have review
profiles; these are investigation leads, not verified vulnerabilities.
The full suite and separately rebuilt xtask remain maintainer verification.

D06.2 now has conservative classifications and review guidance for the
initial executable security subset. A confirmed-defect evidence level
requires individual proof and is deliberately not emitted. D06.1 broader
inventory, D06.4 further safe adapters, and D06.5 broader acceptance remain
open; do not infer security coverage or defect status from the labels.

### D07.5: configuration-owner Debug confidentiality review — 2026-12-24

Promoted the existing catalog ID `P-DEBUG-CONFIG-SECRET-REDACTION` from
owner-review inventory to a narrowly executable, nonblocking AST contract
review, with the `information_exposure` / `potential_vulnerability`
security profile. It checks recognized raw fields of the documented
host configuration, settings and Cache deployment owner declarations.
The historical CacheSettings location stays supported for Git baselines.
It reports an explicit Debug derive or direct raw field forwarding in
the canonical Debug formatter builder chain, even under a misleading
configured-state label. It does not infer arbitrary types from names,
redacted wrappers, conditional items, separate builder aliases, formatting
macros or reachable diagnostic sinks. No broad secret scanner is added.

**Actual defect evidence:** `b98bfcb8a21fa96aa2b9499ef7fa09059752c6b3`
removed five derived Debug configurations in server settings; its
parent had five matching native candidates. Host correction
`4122fe5722d6f44d70b900d7dadb2c8bbe6e43d4` removed two more, with two
matches on its parent. The previous Doctor returned zero for this ID;
the new rule matches all seven historical declarations, none in either
corrected file. The current server and Cache owner have no new matches.
Two deliberate current-source regressions (raw SMTP field in the
configured-state formatter and reinstated derived Debug of Cache
deployment settings) each yield exactly one candidate.

**Ecosystem boundary:** CodeQL's
[cleartext logging query](https://codeql.github.com/codeql-query-help/rust/rust-cleartext-logging/)
checks sensitive data reaching logging sinks. This owner contract concerns
what a config type's Debug implementation exposes before any particular
logging call exists. A standalone synthetic Rust control demonstrated
the derived implementation exposes sentinel data in compact and pretty
Debug while the allowlisted implementation does not; rustc and strict
standard Clippy accepted both. CodeQL was not run on RusToK in this
checkpoint; no statement about its actual alert count is made.
Existing external security scanners remain separate.

**Verification:** two focused new tests, three security CLI regressions,
scoped Clippy/fmt and docs passed. Existing strict hygiene scope is
unchanged; real 410-file server inclusive JSON remains byte-identical
(129 findings, no parse failures). Inventory at the refreshed input was
221 native / 12 compiler / 602 owner-review; after promotion it is
222 / 12 / 601. The security inventory is 34 executable IDs; the new
rule is advisory, including under security strict. Raw values remain
omitted from security output. Full tests/xtask acceptance are deferred
to maintainer. D07.5 still needs the remaining Iggy/Storage/connector/Auth
owner cases and external evidence; no general confidentiality proof.

### D07.5: more confidentiality owner boundaries — 2026-12-24

Extended the same `P-DEBUG-CONFIG-SECRET-REDACTION` AST contract-review ID
and security profile, rather than registering duplicate rules, to Iggy,
its connector, Storage and Auth GraphQL/bootstrap/REST. Only the documented
owner files/types and specific raw fields are selected, including string
vectors/maps and the opaque acknowledgement enum's historical consumer ID
and current delivery nonce. The shared single-expression formatter-chain
scanner now handles the exact unguarded enum-match binding as well as raw
struct fields. Conditional patterns, shadowed/multistatement builders,
unknown wrappers, macros, aliases and indirect formatting remain outside
the rule. Nested Iggy configurations are checked at the actual unsafe leaf,
not duplicated on the outer wrapper. Rule title/observation text now covers
credential DTOs as well as configurations.

**History:** compared unchanged previous Doctor with the candidate on
seven exact before/after pairs (the previous Doctor produced no matches for
these newly selected owners). Corrected direct exposures:

- `78878bee2` Iggy runtime: 2 leaf configurations (outer wrapper
  duplicates are not counted).
- `db1f47681` connector configuration: 2 (2 separate acknowledgement
  defects remained until the next fix).
- `f4a861a61` acknowledgement metadata/enum: 2.
- `368768a9b` S3 endpoint/public URL formatter: 2.
- `8e1b955f2` local storage base URL: 1 (also visible before the S3 fix;
  counted only here).
- `974e5fbe8` Auth credential inputs/bootstrap/browser authorization: 12.
- `59bf52f9e` Auth recovery input and OAuth redirect formatter: 2 (the
  two distinct observations that remained after the previous Auth fix).

Total: 23 distinct repaired findings, not an estimate of live
vulnerabilities. The final corrected owner versions are clean for this
rule. Six deliberate edits to current source copies (Iggy environment,
S3 endpoint, GraphQL recovery email, bootstrap password, OAuth redirect,
and acknowledgement match-arm nonce forwarding) each produce one review.
The ecosystem comparison from the preceding checkpoint still applies:
this is an owner-level Debug exposure contract, not a replacement for
CodeQL's source-to-log-sink analysis. No CodeQL run is claimed.

**Verification:** two focused source tests, two focused CLI tests, three
security CLI regressions, scoped Clippy and fmt pass. On nine actual owner
files, ordinary inclusive and security JSON are byte-identical before and
after (7 inclusive unrelated findings, zero security findings, zero parse
failures). On 410 real server files, inclusive JSON remains byte-identical
(129 findings, no parse failures). The ordinary catalog remains unchanged;
34 executable security IDs, no new gate or CI trigger. Full package tests
and xtask acceptance are left to the maintainer. D07.5 broader secret-flow,
crypto/randomness and owner-review gaps remain open.

### D07.5: credential-strength lifecycle and RNG failure — 2026-12-24

Added the `cryptography` primary security family and two narrow
nonblocking source contract reviews for the canonical Auth credentials
owner, without adding a cryptographic analyzer:

- Promoted existing `P-AUTH-PHC-REHASH-DIMENSIONS`. The recognized
  classifier admits the bounded PHC parser, canonical algorithm/version
  rejection, and exact OR-chain of cost, digest-length and salt-length
  predicates. The rule distinguishes missing salt, digest or both.
  Unknown alternative guard/control shapes abstain; a rehash decision
  is not the same as rejecting an otherwise verifiable legacy hash.
- Added `P-AUTH-REFRESH-RNG-FAILURE` for the historical direct
  `rand_core::OsRng.fill_bytes` call on the recognized 32-byte refresh
  buffer before hexadecimal encoding. It is a panic/failure-propagation
  review, not a claim of weak OS randomness or a generally complete
  entropy test. Other RNG APIs, aliases and control flow remain review.

**Historical and independent evidence:** owner correction
`7a0b75546b638fef50a9233161556a8597167aff` adds both missing rehash
dimensions, and `f148fa6f62e4c82e94822c4d3b68d9a5877d5c09` replaces
panic-capable RNG fill with typed failure propagation. The previous Doctor
had no observations for these IDs; the candidate reports exactly one
in each historical parent and zero in the corresponding corrected files.
Four mutations of current owner source (remove salt, remove digest, remove
both, restore direct infallible RNG fill) each yield one expected review.

A standalone control used the actual workspace Argon2 0.6.0 and
password-hash 0.6.1 parser/parameter types with the exact old and fixed
classifier bodies. Five synthetic PHC length combinations demonstrate
that three weaker admitted credentials were missed by the earlier
classifier and correctly selected for upgrade by the fixed one, while
two current/stronger combinations remain untouched. No password hashing
or real credentials were involved. The same control compiled the exact
historical RNG generator with rand_core 0.6.4; that release's OS RNG
implementation panics when its fallible fill returns an error. Strict
standard Clippy accepted both old implementations; no actual OS entropy
failure was induced. CodeQL's
[weak-sensitive-data-hashing query](https://codeql.github.com/codeql-query-help/rust/rust-weak-sensitive-data-hashing/)
covers weak algorithms for sensitive data, whereas these checks concern
Auth's established lifecycle and RNG failure contract. CodeQL was not
run on owner source in this checkpoint; no alert count is asserted.

**Verification:** focused library and CLI tests, four security CLI
regressions, scoped Clippy/fmt, and standalone synthetic classifier test
passed. Previous versus candidate inclusive hygiene reports remain
byte-identical on the actual Auth source (87 Rust files / 33 findings)
and server (410 Rust files / 129 findings), both without parse failures.
Catalog changes are precisely the existing owner-review promotion and
new RNG contract ID: 222 native / 12 compiler / 602 owner-review becomes
224 / 12 / 601. Security coverage is 36 IDs across ten families, no
new gate or CI trigger. Full package and xtask acceptance remain with
the maintainer. D07.5 still has broader cryptography/secret-flow and
owner-review gaps; neither a clean scan nor strong algorithm choice
proves complete credential safety.

### D07.6: mounted-secret containment and bounded descriptor reads — 2026-12-24

Added the owner-scoped advisory `P-MOUNTED-SECRET-READ-BOUNDARY` source
rule in the existing network/filesystem family. It recognizes only the
canonical mounted-file resolver and its current read helper, the supported
join/canonicalize/containment statements, and immediate path open or
descriptor-read operations. A single diagnostic ID distinguishes the
historical path reopen after containment, unbounded direct read of the
recognized opened descriptor, and a cap equal to the accepted maximum
(which cannot distinguish truncation from an exactly-at-limit value).
The existing owner requires root-relative descriptor opens without
substituted symlinks on Unix, regular-file validation, a maximum-plus-one
bounded read and oversize rejection. This rule is not an exhaustive proof
of those operations: unknown aliases, alternative control/data flow and
the separate non-Unix open fallback remain owner review. It does not
infer generic path injection or claim the current platform is safe.

**Actual evidence:** `5f81e9abb35fcfbb70e79ce37dc8fd0d6799b3df` (“Bound
mounted secret reads and fence filesystem replacement”) replaced the
historical canonicalize / starts_with / unbounded read-by-path with the
current checked descriptor owner. The previous Doctor returns zero
findings on either historical file. The candidate reports one exact
path reopen on the historical parent, zero on the fixed version.
Three independent mutations of current source copies (restore
read-by-path open, remove the reader's cap, change cap to exactly the
accepted maximum) each yield one appropriate owner-review finding.

**Independent control:** a standalone Linux synthetic-fixture test with
the real standard filesystem APIs and libc demonstrated that containment
of an observed pathname does not establish the identity of a subsequent
open; a no-follow open rejects the replaced final component in this
controlled case. A four-byte cap on a five-byte input appears to return
four bytes, whereas maximum plus one followed by rejection distinguishes
oversize and accepts the exactly-at-limit control. Strict standard Clippy
accepted the old read and bounded alternatives; the fixture contained no
real secrets and no external service. CodeQL's
[path-injection query](https://codeql.github.com/codeql-query-help/rust/rust-path-injection/)
addresses uncontrolled data reaching file paths; the owner rule concerns
the later open and the specific secret-read boundary even after path
containment. No CodeQL owner scan or alert count is claimed.

**Verification:** focused source and CLI tests, four security CLI
regressions, scoped Clippy and fmt passed. Previous versus candidate
inclusive JSON is byte-identical on the real Secret resolver source
(4 Rust files / 2 unrelated findings) and server (410 files / 129
findings), both without parse failures. Security inventory now contains
37 explicitly selected IDs; existing gate behavior remains unchanged.
Full package and separately rebuilt xtask acceptance remain with the
maintainer. D07.6 still needs network URL/redirect, other filesystem
owners and platform-specific evidence; no general TOCTOU proof.

### D07.6: direct artifact HTTP destination policy — 2026-12-24

Added owner-scoped advisory `P-ARTIFACT-HTTP-DIRECT-CLIENT` in the existing
network/filesystem family. The Modules `platform.http` owner requires direct,
DNS-pinned requests with both process/system proxies and redirects disabled.
A successful URL/address check does not imply either transport property.
The source rule recognizes the canonical `restricted_http_client_builder`
tail and direct builder chains at the shared constructor and pinned invoke
arm, including explicit overrides on the helper result. The last recognized
proxy/redirect policy wins. Unknown custom policies, aliases, alternate
control flow and the independent DNS/address/deadline checks remain owner
review; this is not general SSRF dataflow or proof of a safe URL.

**Actual evidence:** `b897f0ab36df1a5ecffa6a384425ecd39345267e` corrected the
previous shared and pinned client construction by applying a single restricted
builder. Previous Doctor reported zero security findings on both historical
versions; candidate finds the two missing no-proxy boundaries on the parent
(lines 52 and 251), zero on the fixed version and current source. Four
independent copies of current source (remove no-proxy, remove no-redirect,
remove both, explicitly add a proxy to the pinned caller) each generate one
appropriate advisory. Explicit custom redirect policies and a zero redirect
limit are not inferred to follow redirects.

**Independent control:** an isolated synthetic test using reqwest 0.13.5
with its system-proxy feature, three local loopback HTTP fixtures and a
synthetic hostname pinned to the origin demonstrated that the historical
builder reached the configured proxy rather than the pinned origin. Adding
no-proxy returned the origin's 302 without a follow-up; removing the
no-redirect policy instead caused a second request to the local redirect
target. All three variants passed strict standard Clippy. No external HTTP
destination, real credential or standalone CodeQL owner scan was exercised.

**Verification:** focused source and CLI regression tests, four existing
security CLI tests, scoped Clippy and fmt passed. Before/after inclusive
reports byte-match on Modules (410 files / 118 findings) and server (410
files / 129 findings), without AST parse failures. Security coverage now
lists 38 explicitly selected IDs (37 source and one compiler); the default
gate remains unchanged. Full package, xtask and owner-runtime integration
tests remain with the maintainer. Continue D07.6 against other concrete URL
owners (credential-bearing endpoints, callback policy) before broadening
filesystem or resource/concurrency review. No new generic URL analyzer.

### D07.6: OAuth current callback policy and secret URL construction — 2026-12-24

Two owner-scoped advisory IDs extend the network/filesystem family:

- `P-OAUTH-REGISTERED-CALLBACK-POLICY`: recognizes the old direct negated
  `redirect_uris_list().contains(...)` rejection at the authorize controller,
  locked code issuance, exchange admission, and locked exchange settlement.
  Exact registration is necessary but not sufficient when a persisted callback
  predates the current app-type/manifest policy. The current owner shares
  `registered_redirect_is_allowed` across the four boundaries. A direct
  matching current-policy guard alongside membership is not the witnessed
  regression; arbitrary control flow, helper correctness, callback bindings
  and transaction effects remain owner review.
- `P-REMOTE-SECRET-URL-CONSTRUCTION`: recognizes the three direct historical
  `self.client.get/post(format!(...))` owner templates for Vault Kubernetes
  login, Vault KV reads and Kubernetes Secrets reads. Their original raw
  path/mount/namespace/name interpolation is replaced by validated segments
  and the shared `append_url_path` helper. Unknown templates, aliases,
  injected clients, custom URL construction and endpoint-policy completeness
  are not inferred. This is not a general path-injection or SSRF analyzer.

**Actual evidence:** `5b4086949a2e6811a0524f3883331d4e7ad4216c` corrected the
four OAuth admission guards. The candidate reports the parent at controller
line 1182, app-service line 992 and token-service lines 640/2120; zero new
rule findings on its fixed version and current source.
`e4969ac86c0f1b69986ccf4dc699bf2e3a77cae2` corrected the three remote
request templates (parent lines 91/138/227); the exact historical
`crates/rustok-secrets/src/remote.rs` is placed at its current canonical
path in the fixture because the crate moved. Candidate reports all three
before, zero on the corrected and current source. Seven restored legacy
expressions/guards in copies of the four current owner files report all
seven; unrelated previously present findings remain unchanged.

**Independent control:** a local standalone fixture with url 2.5.9 and
the current owner validator/path-helper bodies (synthetic app and error
types, no networking or credentials) checks five registered callback
values: valid HTTPS with unrelated query is admitted, four policy-invalid
registered values are rejected. Three unsafe path inputs are parsed by the
old formatted URL but rejected by the segment validator, and the admitted
multi-segment input yields the intended path. Strict Clippy and all nine
controls passed. No standalone CodeQL owner scan or full owner/runtime
acceptance is claimed.

**Verification:** five focused source regressions and five security CLI
regressions, scoped Clippy and fmt passed. Previous versus candidate
inclusive reports byte-match for server (410 files / 129 findings) and
Secrets (4 files / 2 findings), with zero AST parse failures. Security
inventory now contains 40 explicitly selected IDs (39 source, one compiler).
Default hygiene gates are unchanged. Full package/xtask and owner
integration tests remain with the maintainer. Continue endpoint-policy
completeness and credential-bearing client redirect evidence where unique
owner contracts justify it, then D07.7: the existing
`P-RUST-HTTP-FULL-BODY-BUFFER` already flags the remote resolver's response
body materialization before size rejection; verify the actual streaming
cap without creating a duplicate diagnosis.

### D07.7: whole-response materialization at network byte-budget owners — 2026-12-24

Extended the existing `P-RUST-HTTP-FULL-BODY-BUFFER` producer rather than
adding a second network-resource diagnostic. The generic direct
`reqwest::get` and typed Content-Length preflight shapes are unchanged.
The new source branch recognizes three documented owners (Stripe
`post_form`, artifact HTTP `invoke`, Automation HTTP `execute`) whose
canonical local request builders produce a stored response. It reports a
direct awaited `bytes`, `text` or `json` read even after status, length or
header observations. The artifact's current built-request execute/Ok
binding is also supported. Unknown response uses, shadows or transfers
terminate the review; this is not generic reqwest type/alias resolution,
a proof of request provenance, or runtime resource reachability.

**Historical evidence:** the previous full-body rule missed all three
historical reads; the candidate detects each on the exact parent and
none on the fixed version:
- `c384003d74aa9866293755daa708f2cc1a246344`: Stripe line 196, unbounded
  successful-response JSON before the streaming 1 MiB ceiling.
- `4f2257f555c2ea39bd373fb231d75aa7e18d9e4c`: artifact HTTP line 232,
  header length and post-read size rejection without streaming. Its
  independent older direct-client policy findings are unchanged.
- `a0632ba4b81bb477cf4a520c2f06cbe21ff2e4ed`: Workflow HTTP line 104,
  whole JSON read and defaulted decode. Its historical source is placed
  at the current Automation owner path for the fixture.

Each current owner already streams its response. Three independent
current-source copies replacing the chunk loop with a full-body read
each produce one appropriate finding. On current, unchanged owners no
new finding is introduced. Remote Secrets' existing full-body diagnostic
is preserved (do not introduce a duplicate for its actual current
`read_bounded_json` helper). The owner still preflights Content-Length,
calls `response.bytes()`, then checks the size; a streaming remediation
there is a separate owner change, not a Doctor false positive.

**Independent control:** real reqwest 0.13.5, local HTTP/1.1 chunked responses
without Content-Length, synthetic 8 KiB cap. The old whole-body policy
materializes 16 KiB before its post-read test rejects; the streaming
policy rejects while retaining at most 8 KiB and accepts an exactly
8 KiB response. The fixture passed strict Clippy. The cap bounds retained
owner bytes, not every individual library read or aggregate process memory.
No external destination, secret, owner integration or standalone CodeQL
scan was used.

**Verification:** focused source and security CLI tests, scoped Clippy
and fmt passed. Inclusive previous/candidate reports are byte-identical
on Payment (70 files / 20 findings), Modules (410 / 118), Automation
(13 / 1), Secrets (4 / 2) and server (410 / 129), with zero AST parse
failures. The inventory remains 40 selected security IDs; existing gate
and report scope remain unchanged. Full package and xtask acceptance
remain with the maintainer. Next D07.7: scope of concurrency permits
and cancellation/deadline ownership; prefer proven incidents over
generic allocation-pattern proliferation.

### D07.7: Auth blocking work and OCI request permit lifetime — 2026-12-24

Two owner-local advisory rules extend resource safety, without a generic
lock graph or cancellation analyzer:

- `P-AUTH-CREDENTIAL-WORK-ADMISSION` recognizes the three historical
  host hash/verify/dummy wrappers dispatching directly to the blocking pool
  instead of using the Auth owner's bounded async admission. It also
  recognizes canonical `CredentialWorkBudget::run` forms that acquire a
  running permit but leave it outside the blocking closure, use a wildcard
  pattern or explicitly release it before `work()`. A guard bound in the
  blocking closure remains live until completion/unwind even if the
  awaiting request is cancelled. Alternative captures, helper/control
  flow, the independently documented queue deadline and sync admission
  are not proven by this rule.
- `P-OCI-REQUEST-PERMIT-REENTRY` recognizes the exact owner
  `push_blob` adjacent HEAD/empty NOT_FOUND/POST sequence when
  `OciResponse` visibly owns an `OwnedSemaphorePermit`. The response
  remains live while the next request initializes a shadowing binding;
  the one-slot transport cannot readmit its own request. Explicit release
  and unknown branch shapes are excluded. No general lock-cycle or
  arbitrary response-lifetime proof is claimed.

**Actual evidence:** `07fd9f805550060332728873f5e41486bb2be747` introduced
bounded shared credential admission before blocking dispatch; the previous
Doctor had zero relevant findings at the three historical host wrappers.
Candidate detects all three on the parent (lines 304/314/348), none on
the corrected and current source. The previous unrelated PHC rehash finding
is unchanged. `a5c958837c6ab48f186e018f281c51fe32f88531` corrected the
OCI HEAD 404 response release; previous Doctor missed it, candidate
reports parent line 555 and zero on fixed/current transport. Seven
restored/regressed current-source expressions across the three owners
(the three host dispatchers, missing/early-dropped/wildcard worker permit,
and OCI empty branch) each produce their relevant new advisory.

**Independent control:** actual Tokio 1.54.1, one-slot semaphore and
synthetic blocking work synchronized by channels (no password hashing,
credentials or OCI network). Aborting the awaiting task while a started
blocking job is held open frees the outer-only permit, explicit-drop
permit and wildcard permit, but does not free the permit bound inside the
job. Work completion releases it. A response retaining the only permit
prevents the second acquisition until dropped. The local fixture passed
strict Clippy; this demonstrates concrete ownership behavior, not
exhaustive integration coverage.

**Verification:** seven focused source and seven security CLI regressions,
scoped Clippy and fmt passed. Previous versus candidate inclusive reports
byte-match server (410 files / 129 findings), Auth (87 / 33) and Modules
(410 / 118), with zero AST parse failures. Security coverage now lists
42 explicitly selected IDs (41 source, one compiler); both new rules
are owner advisories and the default gate is unchanged. No full package,
xtask, OCI registry, Auth owner integration or standalone CodeQL scan.
Next D07.7: assess the Media response allocation's retained transport slot,
Auth's exclusive credential queue deadline, and credential broker's joined
pipe/exit deadline against independently reproduced behavior.

### D07.7: exclusive Auth queue deadline and retained Media response slot — 2026-12-24

Promoted the existing owner-review ID `P-AUTH-CREDENTIAL-QUEUE-DEADLINE`
to source ContractReview and introduced `P-MEDIA-IMAGE-RESPONSE-ADMISSION`
in the resource-safety family:

- The Auth rule recognizes the canonical saturated reserve tail that
  relied on relative `timeout` alone, and current `timeout_at` forms
  with an omitted recheck or strict greater-than rejection. A successful
  ready semaphore acquisition may win the timeout poll when observed at
  or after its deadline. Require one original monotonic deadline and
  reject at equality as well as later. Recognized waiting admission and
  returned running permit are part of the source shape; alternate guards,
  clock sources and arbitrary deadlines remain owner review.
- The Media rule recognizes the successful public-image response's direct
  raw `Body::from(image.bytes)` (including a direct clone) and the
  canonical `admitted_image_bytes` helper returning raw/clone bytes
  after dropping or retaining the slot only in its own scope. The
  process-wide admission must follow the backing allocation through the
  final transport clone; a validated bodyless 304 is not a finding.
  Arbitrary body wrappers, transfer paths, external buffering and the
  separate upload admission/deadline contract are not inferred.

**Actual evidence:** `0b895ab537a327d3729f5ec8148250b12fdabb85` corrected
the exclusive credential queue boundary: previous Doctor missed the
historical timeout tail, candidate finds it at line 75 and not on the
fixed/current owner. The unrelated historical PHC finding remains
unchanged. `6e32679d0917a9e7fe97a4aa8693839fb25393c5` corrected owner
image response admission and backing ownership; previous Doctor missed
the historical raw response, candidate reports line 421 and zero on
fixed/current. Six current-source copies (remove the deadline recheck,
change it to strict greater-than, return raw image response, return raw
bytes from the helper, drop the helper permit, bind it only in the
helper) each report one relevant finding.

**Independent control:** actual Tokio 1.54.1 with a paused clock and
one-slot semaphore demonstrates that the historical timeout admits a
ready acquisition observed at 1,999, 2,000 and 2,001 ms against a 2,000 ms
deadline. The current exclusive check accepts only 1,999 ms. Both
branches restore the slot after completion/rejection. Actual bytes
1.12.2 confirms raw returned bytes release a local permit while a
transport clone remains live, whereas `Bytes::from_owner` retains the
slot through the final clone drop. The synthetic fixture passes strict
Clippy; no credential or real image storage/transport was used.

**Verification:** nine focused source, eight security CLI regressions,
scoped Clippy and fmt passed. Previous versus candidate inclusive reports
byte-match Auth (87 files / 33 findings), Media (41 / 7), server (410 /
129), with zero AST parse failures. Security coverage now selects 44 IDs
(43 source and one compiler); the Auth promotion reduces owner-review
inventory by one. Both are advisory, with no default gate change.
No full package, xtask or owner integration, and no standalone CodeQL
owner scan. Continue D07.7 with the credential broker's joined pipe/exit
deadline and Media upload's overall multipart deadline only if the
evidence supports unique owner diagnostics.

### D07.7: whole credential broker exchange and multipart read deadlines — 2026-12-24

Two owner-local contracts extend resource-safety advisory coverage:

- `P-CREDENTIAL-BROKER-EXCHANGE-DEADLINE` recognizes the historical
  credential broker's adjacent spawned bounded stdout reader,
  child-wait-only timeout and subsequent reader join. A finite output
  cap does not ensure EOF or progress; the reader can also detach when
  its awaiting task is cancelled. The direct unbounded join of the
  canonical write/read/wait futures in the current helper is also
  recognized. Keep all three futures in one timeout and owner scope;
  this is not generic process/cancellation analysis or termination proof.
- `P-MEDIA-MULTIPART-READ-DEADLINE` recognizes raw awaited multipart
  field/body operations in the Media upload, profile upload and
  shared single-file reader. It also recognizes a relative constant
  timeout in the canonical helper or explicit new deadline per read.
  Use one original monotonic deadline across field/body/final envelope
  reads, leaving persistence outside it. Alternate wrappers and
  arbitrary deadline/control-flow proofs remain owner review.

**Actual evidence:** `485e22a45c97a1aa0f571f1ef8bc46cbba3fefb2`
corrected the broker's partial deadline; previous Doctor missed the
historical wait/reader sequence, candidate finds it at parent line
163, none on fixed/current source. `6e32679d0917a9e7fe97a4aa8693839fb25393c5`
corrected Media's five raw read sites (parent lines 233/247/307/317/318);
previous Doctor missed those sites, candidate reports all five before
and none on fixed/current source. Its separate public-image allocation
finding is unchanged. Five independent current-source copies yield
nine appropriate findings: restored historical acquisition and
unbounded canonical join (one each), raw or reset-deadline multipart
reads (three each), and the relative helper timeout (one). No owner
module code is altered.

**Independent control:** actual Tokio 1.54.1, synthetic bounded duplex
pipes and paused clock (no child process, credentials or real upload).
A blocked request write exceeds the old child-only deadline; the
joined exchange times out, and an old separately spawned stdout reader
remains alive when its outer waiter is cancelled. The joined read
instead drops its pipe on timeout. Two 60 ms synthetic multipart reads
each pass a fresh 100 ms timeout (observed 122 ms including timer
rounding); the original 100 ms shared deadline rejects the second.
The local fixture passed strict Clippy. This confirms the resource
ownership/temporal failure modes, not actual process termination or
whole Media ingress behavior.

**Verification:** eleven focused source and nine security CLI tests,
scoped Clippy and fmt passed. Previous/candidate inclusive reports
byte-match Build Publication (5 files / 2 findings), Media (41 / 7)
and server (410 / 129), without AST parse failures. Security inventory
now selects 46 IDs (45 source, one compiler); the two new advisories
leave default gating unchanged. Full package, xtask, actual owner
integration and standalone CodeQL scan remain unrun. Continue with
witness-based cancellation ownership, e.g. the Storage probe waiter
or shutdown/admission boundaries, and D07.8 error-security only where
existing diagnostics do not already cover the behavior.

### D07.7: Storage probe cancellation ownership and verified cleanup — 2026-12-24

Promoted the existing `P-STORAGE-PROBE-WAITER-CANCELLATION` owner review
and added `P-STORAGE-PROBE-CLEANUP-VERIFICATION` as resource-safety
source advisories:

- The former recognizes the historical caller-owned lock and direct
  same-method put/delete awaits in `probe_storage_backend`, and the
  canonical `run_owned_storage_probe` forms that await inline, spawn
  without retaining the admitted guard, discard it with a wildcard or
  explicitly drop it before the operation. Preserve the independently
  bounded task's guard through operation, cleanup and result observation.
  Arbitrary closure capture, shutdown composition and worker lifetime
  are not inferred.
- The latter recognizes the historical delete-only success guard of
  `probe_storage_io` and the current cleanup shape if its HEAD
  existing-object arm is changed to success. Only a NotFound observation
  within the cleanup budget establishes absence; a successful delete
  acknowledgement or an existing object must not be enough. Do not
  claim this proves remote crash-safe deletion or eventual consistency.

**Actual evidence:** `5fee481322fb5f51c89930d46cc8a1ea26b70282` corrected
the caller-owned storage probe. Previous Doctor missed the parent
defect, candidate reports line 69 and none on fixed/current owner.
`35a44459990ba75b84f394c9af7aba8d5a1c73f9` corrected delete acknowledgement
without absence verification. Previous Doctor missed it, candidate
reports parent line 113 and zero on fixed/current. Six independent
current-source copies (worker missing, early-drop or wildcard guard;
inline awaiting; delete-only acknowledgment; existing-object HEAD
treated as success) each yield one relevant new advisory.

**Independent control:** actual Tokio 1.54.1 and object_store 0.14.2
InMemory with a synthetic stable staging key and channel-controlled
cleanup. Cancel the caller after a real in-memory write: the old inline
guard becomes available while the object remains. When the guard is
retained in an independently spawned task, cancellation leaves the slot
held until cleanup removes the object; readmission follows that release.
An explicitly injected no-op deletion acknowledgement reports success
while actual HEAD still sees the object; a real InMemory delete then
returns NotFound on HEAD. Strict Clippy and all controls passed.
No actual remote backend, credential or owner integration was used.

**Verification:** thirteen focused source and ten security CLI
regressions, scoped Clippy and fmt passed. Inclusive previous/candidate
reports byte-match server (410 files / 129 findings) and Storage
(4 / 0), with no AST parse failures. Security coverage now selects 48
IDs (47 source and one compiler); the cancellation promotion reduces
unclassified owner-review inventory by one. Default gate unchanged.
No full package, separately rebuilt xtask, owner integration or
standalone CodeQL scan. D07.7 remains evidence-driven, not exhaustive;
next D07.8 error-security should distinguish rejected authentication,
authority/storage failures and proven fail-open decisions from ordinary
error classification, using existing owner identifiers where appropriate.

### D07.8: reusable fail-open classes and missing enforcement — 2026-12-24

**Maintainer direction:** retain the existing historical/owner review rules
rather than removing useful regression coverage. Continue development
toward reusable failure classes across owners. Historical defects are
evidence and regression fixtures, not by themselves a reason to introduce
one rule per old source fragment. Prefer extending stable IDs, and retain
owner-specific checks only for distinct documented owner invariants;
do not duplicate the general-purpose ecosystem or change the default
gate simply to increase detection count.

- Added cross-module `P-RUST-RATE-LIMITER-ABSENCE-BYPASS` (ContractReview,
  ErrorSecurity). In a syntactically identified async-graphql execution
  extension, an absent optional limiter extracted from the limiter field
  directly delegates to the next executor, despite a later awaited
  rate-limit check on that binding. The rule does not use a file/module
  allowlist. Non-limiter document-policy absence, a denial response,
  unrelated/custom extension types, unknown control flow and explicit
  limiter disablement are not inferred as bypasses. This is a review
  candidate, not evidence of deployment reachability.
- Extended the existing `P-RUST-VALIDATION-FAIL-OPEN` direct validation/
  admission call to equivalent true defaults: constant-true
  `unwrap_or_else` (Option/Result) and `map_or(true, identity)`. The
  original eager fallback remains unchanged. Share the shape selector
  with the experimental D05.1 fail-open provenance fixture so direct
  and local-alias evidence is consistent without activating a producer
  switch. Deliberate transformations, nonconstant closures, arbitrary
  receiver aliases in the native scanner and resolved policy semantics
  remain outside the supported source shape.

**Evidence:** `22208d9ea5c803a04c7dbbfbb4339e15ce1030da` corrected Auth's
historical missing GraphQL limiter path (parent line 233); the candidate
recognizes it and not the fixed/current Auth source. The same rule finds
an independent live review candidate in Blog
`src/graphql/rate_limit.rs:455` on current main. Host composition
normally publishes a limiter even if configuration explicitly disables
rate limiting; the absence branch still directly delegates. This is
an owner-contract review, not a reproduced deployed bypass, and the
Blog owner has not been modified by this Doctor change.

**Complementary-tool control:** a standalone Result/Option truth-table
fixture confirms that the eager, lazy and identity-map forms return true
even when validation is unavailable, unlike a false fallback. Standard
Clippy 1.100.1 recommends the eager syntactic simplification for the lazy
and identity forms (three warnings); its suggested simplification still
admits an unavailable decision. Doctor's advisory addresses the policy
risk, not the syntactic optimization. No standalone CodeQL owner scan
or claim of missing CodeQL alerts.

**Verification:** focused native rule tests, three D05 fail-open preview
tests and eleven security CLI regressions, scoped Clippy and fmt.
Inclusive prior/candidate corpus: 1,484 Rust files across server (410),
Auth (87), Blog (156), Forum (421) and Modules (410). Exactly one new
finding in Blog, 398 previous findings unchanged, no AST parse failures;
no current extra fallback witnesses on this corpus. Security inventory
now selects 49 IDs (48 source, one compiler), default gate unchanged.
Full package, xtask and Blog owner integration remain unrun. Continue
D07.8 with generic error classification and false-success boundaries;
distinguish backend unavailability from invalid credentials or missing
authority, and confirm a unique diagnostic class before adding a rule.

### D07.8: unavailable credential verification versus denial — 2026-12-24

- Added `P-RUST-CREDENTIAL-ERROR-AS-DENIAL` (ContractReview, ErrorSecurity,
  ReviewCandidate). The Auth owner contract returns `Result<bool>` from
  bounded synchronous and asynchronous password verification; the host
  OAuth secret verifier delegates to the same owner. A successful negative
  decision is distinct from credential-work admission or execution errors.
  Detect direct qualified or explicitly imported verifier calls with a
  constant denial mapping, false/default fallback, or false plus an identity
  map. This is one reusable class across those APIs, not an owner-file
  allowlist or a generic error-flow engine. Input decoding, classified
  errors, side-effecting recovery, unrelated methods, mismatched await
  shapes, conditional compilation, nested modules and ambiguous local
  bindings/imports are not inferred.
- Evidence: the parent of `07fd9f805550060332728873f5e41486bb2be747`
  in the host OAuth token service converted every verifier failure into
  `invalid_client` (line 437). The new rule detects it; the fixed and
  current versions preserve operational failure classification and do not
  trigger. Current Auth returns `Ok(false)` for negative verification
  and a typed error when bounded work is unavailable. Existing
  `P-RUST-AUTH-ERROR-AS-NOT-FOUND` concerns a different translation
  (explicit access denial into missing entity); it and the owner UI
  credential receipt rules remain unchanged.
- A standalone Rust 1.100.1 Result truth-table microtest distinguishes
  unavailable/executor failures from completed positive/negative decisions.
  The equivalent wildcard mapping and false/default fallbacks compile
  cleanly under pinned Clippy with warnings denied; this is outcome
  classification rather than a competing Clippy lint. No standalone
  CodeQL owner scan or claim about its alerts.
- Verification: one native fixture (eight positive adapter shapes plus
  negative/shadowing/test controls), twelve scoped security CLI tests,
  Clippy and fmt. Before/after inclusive scans of server, Auth, Blog,
  Forum and Modules: 2,104 files, all 631 existing finding records
  unchanged, zero new current findings and zero AST parse failures.
  Security coverage now selects 50 IDs (49 source and one compiler).
  The new AST walk is skipped when neither verifier identifier occurs in
  the source. The default gate is unchanged. Full workspace and owner
  integration tests remain unrun. Initial main lockfile was stale for
  unrelated Accounting/Marketplace dependencies; locally regenerated
  only for scoped verification, with no lockfile changes in this commit.

Continue D07.8 on reusable false-success and operational-error translation
boundaries only with independent owner evidence. Preserve intentional public
concealment and typed internal observability; no rule per historical defect.

### D07.8: successful absence is not an operational failure — 2026-12-24

- Extended the existing `P-RUST-MATCH-ERROR-FALLBACK` ID and classified
  it as ErrorSecurity / ReviewCandidate (still ContractReview). Two-arm
  Result matches with a direct `Ok(Some(...))` success and unconditional
  `Ok(None)` from `Err(_)` or an underscore-prefixed binding are recognized,
  including single-expression blocks and explicit returns. This is
  distinct from a bare Result-to-Option conversion. Existing literal/default
  findings retain their original identity, confidence and wording.
  Explicit NotFound variants with typed propagation, guarded matches,
  side-effecting recovery, and unknown return shapes remain outside the
  new selector. Neither resolved types nor the actual concealment policy
  are inferred; no new native rule or gate was introduced.
- **Live evidence:** Alloy `src/graphql/query.rs:106` and `:134` (script by
  ID and name) currently return successful absence for every storage
  error. The SeaORM storage implementations separately return
  `ScriptError::Storage` on query failure and `ScriptError::NotFound`
  on absence. The neighboring `deleted_evidence_retention` resolver
  already classifies the missing-entity case explicitly and is not
  flagged. Isolated copies of both current adapters matched; copies with
  an explicit missing-entity arm and other errors propagated matched zero.
  The owner has not been changed here; these are source review candidates,
  not a reproduced live outage or an authorization bypass.
- The Rust 1.100.1 Result truth-table microtest proves that a completed
  lookup and true NotFound are preserved by classification while the
  wildcard adapter loses storage unavailability. Pinned standard Clippy
  accepts both versions with warnings denied; this is an owner-contract
  distinction, not a competing style/type lint. No CodeQL absence claim.
- Verification: all 32 scoped logic tests, 13 security CLI tests,
  Clippy and fmt. Inclusive before/after: 2,563 files across server,
  Alloy, Auth, Blog, Forum, Modules, Outbox and Product, all 856 existing
  finding records unchanged, exactly two new Alloy candidates, no AST
  parse failures. Timeout-to-idle in Outbox remains outside the new
  shape. Security inventory selects 51 IDs (50 source, one compiler),
  default guard unchanged. As in the preceding checkpoint, temporary
  local Cargo.lock regeneration was needed for unrelated
  Accounting/Marketplace dependencies; not included in the change.
  Concurrent main commit `8ae7ac5d` synchronized those lock edges;
  scoped `cargo check --locked -p rustok-doctor` then passed on the refreshed
  parent without a local lock delta. Full workspace/owner integration
  and CodeQL remain unrun.

Next D07.8: consider an equally narrow error-to-absence adapter using
`.ok()` followed by an explicit successful absence return, with the
Product SEO correction `c64d7834702cf3de89265d7714c5019c66e6ef96` as
independent evidence. Compare actual tool coverage and require the visible
absence boundary; do not flag every intentional Result-to-Option conversion.

### D07.8: lookup error erased before successful absence — 2026-12-24

- Extended `P-RUST-MATCH-ERROR-FALLBACK` without another rule ID or
  changing its security profile. Detect direct conventional lookup-shaped
  calls (get/load/lookup/find/fetch/read/query and underscore suffixes,
  including await but excluding get-or-create-like operations) whose
  `.ok()` conversion is consumed by a single-binding Some let-else with
  an unconditional `return Ok(None)`, either directly or through one
  immediately adjacent named local. Also detect the equivalent direct
  `Ok(lookup(...).ok())` wrapper. The alias selector requires the exact
  visible binding and no intervening statements; no arbitrary dataflow,
  resolved return types or external policy inference. Bare Option results,
  input parsing, environment defaults, optional presentation, classified
  errors, recovery with an effect, nested patterns, unknown transformations
  and intervening writes are not flagged by the new shape. All established
  rule identities and default gate remain unchanged.
- **Concrete regression evidence:** Product SEO correction
  `c64d7834702cf3de89265d7714c5019c66e6ef96` replaced unclassified .ok()
  followed by successful absence with a typed missing-product helper.
  The old source in `src/seo_targets.rs` matched twice at lines 57 and
  214, the corrected source matched zero. The pinned Rust 1.100.1
  Result truth-table fixture preserves completed records and true absence
  but distinguishes StorageUnavailable from NotFound after classification.
  Pinned Clippy with warnings denied accepts both adapters, so the
  advisory is an outcome-contract check rather than a competing lint.
  No claim about CodeQL alerts.
- Verification: 33 logic tests, 14 security CLI regressions, scoped Clippy
  and fmt. Inclusive scans of server, Alloy, Auth, Blog, Forum, Modules,
  Outbox, Product and Commerce: 2,907 files, all 1,055 prior findings
  unchanged (including the two Alloy absence advisories), zero new current
  findings and no AST parse failures. Current Commerce's explicitly
  optional primary-brand presentation is outside the selector. Security
  inventory stays at 51 IDs (50 source, one compiler); no new gate or
  owner file changes. Full workspace/owner integration and CodeQL unrun.

Next D07.8: distinguish explicit typed access concealment from a whole
operational error being translated into NotFound. Evaluate the Blog
visibility correction `d61f39e0d1107fe07b102b5e0b6f7e7de39129fc` and
current negative controls before broadening any existing ID. Do not
treat deliberate privacy concealment or every is_err guard as a defect.

### D07.8: operational failure is not NotFound — 2026-12-24

- Added `P-RUST-OPERATION-ERROR-AS-NOT-FOUND` (ContractReview,
  ErrorSecurity, ReviewCandidate). Unlike the existing
  `P-RUST-AUTH-ERROR-AS-NOT-FOUND` explicit classified access-denial
  advisory, this reusable class concerns blanket translation of an
  unclassified operational failure. A direct lookup/visibility/admission
  call or recognized environment/path canonicalization operation maps
  every error to a qualified NotFound-shaped variant or constructor
  through a wildcard map_err closure. A single function-path Result::map
  transform preserves the original error. Also recognize a direct is_err
  check leading to a sole Err(NotFound-shaped) return, including an
  independently sufficient OR alternative in a bounded walk. Named error
  bindings, classified error mapping, ordinary input validation, unrelated
  methods, AND guards, observed recovery and intentional concealment are
  not inferred as unconditional loss. No general type/error-flow engine
  and no default gate change.
- **Current evidence:** `crates/utils/rustok-secrets/src/lib.rs:249`
  converts any `std::env::var` error into `SecretError::NotFound` after
  success-value conversion; line 296 translates every mounted-path
  canonicalization error into the same variant. The owner defines a
  distinct resolver-failure error. These are source review candidates,
  not reproduced failures against deployed secrets. No secret values,
  real mounted paths or resolver configuration were read or modified.
- **Independent history:** the parent of Blog correction
  `d61f39e0d1107fe07b102b5e0b6f7e7de39129fc` matched both the public
  visibility is_err guard (line 362) and the unclassified channel lookup
  map_err (line 762). The immediate correction removes the first signal
  and leaves the separate channel mapping (line 767); current main
  propagates typed channel availability failures and matches neither.
  The original access-concealment advisory and deliberate Media
  path-admission rejection and Modules release validation remain distinct.
- **Comparison:** synthetic Rust 1.100.1 process fixtures exercise missing
  versus non-Unicode environment values and missing path versus an
  intermediate regular file (non-NotFound OS error). The wildcard
  adapters classify both as NotFound; typed adapters preserve failures.
  A visibility truth-table separately confirms that deliberate disabled
  policy can remain NotFound without collapsing operational failure.
  Pinned Clippy accepts both implementations with warnings denied.
  This is not a competing lint or a claim about CodeQL alerts.
- Verification: 35 scoped logic tests, 15 security CLI regressions,
  Clippy and fmt. Inclusive before/after over server, Alloy, Auth, Blog,
  Forum, Modules, Outbox, Product, Commerce, Media and Secrets: 2,983
  files, all 1,072 earlier records unchanged, precisely two new Secrets
  findings, no AST parse failures. Security inventory selects 52 IDs
  (51 source, one compiler). No owner files or default gates changed;
  full workspace/owner integration and CodeQL remain unrun.

Next D07.8: evaluate public transport error messages versus internal
diagnostics, comparing actual owner error contracts and the existing
CodeQL/sensitive-information tooling. Do not flag every error-to-string
conversion or duplicate established checks. Then reassess the remaining
security families by evidence; dependency auditing remains independent.

### D07.8: GraphQL internal classification is not redaction — 2026-12-24

- Added `P-RUST-GRAPHQL-INTERNAL-ERROR-DISCLOSURE` (ContractReview,
  InformationExposure, PotentialVulnerability). The RusToK
  `GraphQLError::internal_error` implementation places its supplied
  message in `FieldError` plus a stable INTERNAL_ERROR extension.
  Detect direct raw error binding / to_string forwarding to an identified
  internal-error constructor in an error match or map_err. Standard
  async-graphql Error/FieldError constructors are selected only with
  visible conventional internal-error variant or SeaORM Entity read
  provenance. Syntactic fully-qualified paths or file-level imports,
  exact binding identity, bounded direct query chain, no unknown aliases
  or general dataflow. Explicitly public validation variants, generic
  unclassified owner-to-GraphQL adaptation without internal evidence,
  static messages, safe mapping helpers, local imports/shadowing and test
  scopes remain outside the selector. Default gate unchanged.
- **Evidence:** the parent of `702985eed0f6e0386bda2909ae16c451e1261239`
  (tenant name loader, direct SeaORM read) matched once, and the parent
  of `d92cfb761b3899d5d4a373d3e301f40d8f041f67` (GraphQL mutations)
  matched nine times; both corrected files matched zero. Current main
  yields eight review candidates in Content and Content Orchestration
  (Database/Core/Rich variants in both mappers) and SEO (Configuration
  and Database). Content's Database and SEO's Database variants wrap
  DbErr; RichError Display includes its diagnostic fields. The owner
  files are unchanged here; the rule does not prove the presence of
  sensitive values or reachable deployed error responses.
- **Runtime/control comparison:** a small standalone crate using
  async-graphql **7.2.1** and the unchanged RusToK GraphQLError helper
  executes real GraphQL schema queries. A synthetic internal diagnostic
  marker appears in the raw serialized error message with INTERNAL_ERROR;
  a fixed public message preserves that code without the marker.
  Both owner helper unit tests and the schema test passed (three tests),
  and pinned Clippy accepted the fixture with warnings denied.
  [Official CodeQL Rust query help](https://codeql.github.com/codeql-query-help/rust/)
  documents separate sensitive logging/transmission checks; neither the
  error code nor a generic type-erasure lint establishes the owner's
  public message policy. This rule is a narrow owner-boundary check,
  not generic sensitive-data taint analysis. No standalone CodeQL
  owner scan or claim about absence of alerts.
- Verification: targeted native source fixture covering both qualified
  and imported symbols, binding mismatch, custom/shadowed constructors,
  typed validation and generic owner sources; 16 security CLI
  regressions, Clippy and fmt. Inclusive before/after over 16 scopes
  (server, Alloy, Auth, Blog, Forum, Modules, Outbox, Product, Commerce,
  Media, Secrets, Content, Content Orchestration, SEO, AI, Profiles):
  3,277 files, all 1,175 earlier records unchanged, exactly eight new
  GraphQL candidates, zero AST parse failures. Security inventory selects
  53 IDs (52 source, one compiler). No owner file, default CI gate or
  full workspace test changed. Full owner integration and CodeQL remain
  unrun.

Next D07.8: evaluate the analogous HTTP internal-response message
boundary (e.g. historic installer correction
`3e5ceb5d870bee17e28b7b4340995db7298caf59` and current explicit
SEO HTTP error mapper). Require actual transport-specific error
classification; do not turn every format!/error.to_string/log into
an information-exposure rule.

### D07.8: the canonical HTTP 500 message boundary — 2026-12-24

- Added `P-RUST-HTTP-INTERNAL-ERROR-DISCLOSURE` (ContractReview,
  InformationExposure, PotentialVulnerability). Recognize the canonical
  `rustok_web::HttpError::internal` or `HttpError::new` with an identified
  explicit HTTP 500 status and raw error binding, direct to_string, or
  direct format! interpolation. A file-local one-argument helper is
  recognized only when its visible body forwards that argument to the
  canonical constructor, including the host's explicitly imported
  `crate::error::http_error` conversion (IntoResponse delegates the
  Http variant). Also recognize an immediately adjacent error.to_string
  alias followed by a match on the same named failure, used directly in
  a canonical 500 response. No arbitrary dataflow, type resolution,
  inferred custom status variable, generic logging, non-500 validation
  or conflict string rule. Replaced/shadowed aliases and intervening
  operations are outside the selector. Format arguments and literal capture
  inspection are bounded, and wrapper names are indexed rather than
  repeatedly searched. GraphQL and HTTP share the
  existing conventional typed-error pattern selector unchanged.
- **Evidence:** parent of installer correction
  `3e5ceb5d870bee17e28b7b4340995db7298caf59` matched all five raw HTTP
  error forwarding sites (lines 109, 137, 317, 356, 510), corrected
  file matched none. Current main yields eight review candidates:
  two in Navigation `src/controllers.rs:314,325`; six in Pages
  (`src/controllers/mod.rs:215,236,657`, `src/http.rs:220,230,254`).
  Navigation Database wraps DbErr; the Pages mappers forward whole
  error Display and two raw response-construction errors. The owner
  sources are not changed; actual sensitive contents and reachable
  failures require owner review. Code 500 alone is not evidence of a
  leak: Index's controlled static AdminError wire tuple, Pages' static
  preview error, and ordinary 400/409 responses are not selected.
- **Runtime/complementary-tool control:** standalone fixture uses the
  unchanged canonical HttpError and ErrorBody implementations from
  rustok-web and pinned Axum **0.8.9**, Tokio **1.54.1**. A synthetic raw
  diagnostic marker appears in the actual serialized JSON response at
  HTTP 500 with the internal_error code; fixed public message preserves
  status and code without the marker. The targeted response test passes
  and pinned Clippy accepts both adapters with warnings denied. This is
  a narrow transport contract, not a general sensitive-data taint or
  logging checker. Existing ecosystem checks remain separate; no
  standalone CodeQL owner-scan claim.
- Verification: two native source fixtures (GraphQL regression and HTTP
  source/control cases), 17 security CLI tests, scoped Clippy and fmt.
  Inclusive scans over 19 scopes (server, Alloy, Auth, Blog, Forum,
  Modules, Outbox, Product, Commerce, Media, Secrets, Content, Content
  Orchestration, SEO, AI, Profiles, Pages, Navigation, Index): 3,737 files,
  all 1,334 prior findings unchanged, exactly eight new candidates, no
  AST parse failures. Security inventory now selects 54 IDs (53 source,
  one compiler). No default gate, owner source or heavy CI changed;
  full workspace/owner integration remains unrun.

Next D07.8: review locally defined HTTP response carriers (the SEO
`SeoHttpError` 500 constructor and IntoResponse envelope are concrete
evidence) only when the visible forwarding/serialization contract is
established. Do not classify an arbitrary function named internal_error
or every 500-tuple formatting of a controlled public error.

### D07.8: file-local HTTP response carriers — 2026-12-24

- Extended the existing `P-RUST-HTTP-INTERNAL-ERROR-DISCLOSURE` ID,
  keeping ContractReview / InformationExposure and default gates unchanged.
  A local named-field error carrier must have a visible StatusCode status
  and String message, a direct storing constructor (or one transparent
  fixed-500 wrapper), and an identified Axum IntoResponse tuple converting
  that status and raw message to the response. Support a direct message
  body or Json of an explicitly derived Serde payload, including one
  visible nonmutating envelope method. Only direct message projection
  through local Serialize struct fields and bounded standard vec
  expressions is modeled. Serialized-field custom attributes, unknown
  serializer/macro imports, other constructors/transformations, static
  sanitized bodies, ambiguous types and shadowing generics are not inferred.
  Arbitrary IntoResponse wrappers, status variables and format strings
  remain outside this limited proof. Local methods are indexed only
  for candidate carriers; files without identified IntoResponse impls
  skip local discovery.
- **Live evidence:** SEO's local `SeoHttpError` retains a String message
  in its direct constructor, fixes INTERNAL_SERVER_ERROR in its
  internal_error method, and serializes the message via the local
  envelope and Json into an Axum response. Three source candidates are
  the artifact response builder error mapping (line 479), configuration
  error mapping (607) and database error mapping (613) in
  `crates/modules/rustok-seo/src/controllers/mod.rs`. The frontend or server-function presentation is not inferred. Non-500 status
  constructors and deliberately static/filtered public messages remain
  distinct. These are owner-review candidates, not proof of secrets in
  a live response. No owner source was changed.
- **Verification:** copied unchanged SEO carrier and the ErrorCode
  definition into the isolated Axum 0.8.9 / Tokio 1.54.1 fixture.
  A real serialized response contains the synthetic raw diagnostic with
  the INTERNAL_ERROR extension; the bounded response retains the same
  status/code without the marker. Three fixture tests (canonical and
  local boundary behavior) and pinned Clippy pass. Three targeted source
  tests (HTTP canonical/local and GraphQL preservation), eighteen
  security CLI tests, Doctor Clippy and fmt. Inclusive comparison across
  the same 19 scopes: 3,737 files, all 1,342 former finding records
  preserved, three new SEO candidates and no AST parse failures.
  Security coverage remains 54 IDs (53 source, one compiler).
  Full package/owner integration and CodeQL remain unrun.

Next: reconcile remaining D07.8 coverage and independent sensitive-data
analysis with the now verified transport boundaries. D07.9 supply-chain
checks remain independent; inspect actual configured tool evidence
before proposing any additional native security class. D08 remains
conditional on the prior CodeQL comparison; do not reopen a generic
taint analyzer merely because owner-specific source checks exist.

### D07.9–D07.10: executable coverage and independent evidence — 2026-12-24

Input main `4d7cf465364141b1f8e0b3cda2c239494f4940ee`. Reconciled
`doctor coverage --security --json` against the full canonical coverage
report. Security coverage now derives family totals and counts the
unclassified executable source/compiler rules alongside the already
reported owner-review remainder. No new pattern IDs or scanner behavior;
the individual profiles, ordinary catalog report, finding records and
gates are unchanged. Counts represent rule registrations, not defects,
checked source lines, risk or proof. The former initial ownership map
above is historical: notably `P-ANTI-SWALLOW` remains ordinary, broad
hygiene, not an explicitly security-classified rule; `P-TOKEN-CEILING`
remains owner review.

| Primary family (plan) | Source | Compiler | Contract review subset | Independent tool and unresolved/owner boundary |
| --- | ---: | ---: | ---: | --- |
| memory_safety (D07.1) | 10 | 1 | 0 | rustc/Clippy, CodeQL pointer/lifetime queries; allocator, lifetime, pinning and aliasing proof remain owner/selective Miri/Kani work. |
| ffi (D07.2) | 1 | 0 | 0 | Compiler ABI/type checks; foreign allocator pairing, pointer/length contracts and callback lifetimes not established by unwind review. |
| injection (D07.3) | 1 | 0 | 0 | CodeQL SQLx/Axum controls and the earlier SeaORM model gap; command, path, template and contextual escaping still require modeled sources/sinks or owner review. |
| authorization (D07.4) | 8 | 0 | 8 | Local authority contracts; no general cross-function tenant/RBAC dominance, runtime policy, session or revocation proof. |
| cryptography (D07.5) | 2 | 0 | 2 | CodeQL algorithm and cleartext queries; secret scanning, key management, entropy and protocol assurance independent/owner scope. |
| network_filesystem (D07.6) | 5 | 0 | 4 | CodeQL path/SSRF/certificate queries; DNS/redirect, symlink, permissions and actual trust configuration require owner verification. |
| resource_safety (D07.7) | 15 | 0 | 8 | Compiler/Clippy and allocation query; runtime cancellation, resource limits, races, deadlocks and backpressure are not comprehensively analyzed. |
| error_security (D07.8) | 6 | 0 | 6 | Clippy/compiler error-result checks; owner distinction between denial, absence, outage and intentional recovery. |
| information_exposure (D07.5/D07.8) | 4 | 0 | 4 | Debug/owner facts and visible HTTP/GraphQL message projections; CodeQL cleartext logging/transmission/storage and secret scanning independently own general sensitive-data flow. No arbitrary serialization, payload or cross-call taint proof. |
| deployment_security (cross-cutting) | 1 | 0 | 1 | Release-aware host settings; workflow policy and runtime configuration checks independently owned. |
| **Total classified** | **53** | **1** | **33** | All 54 explicit profiles present in the catalog. |

The ordinary catalog has 241 source, 12 compiler and 600 owner-review
records. Thus 188 executable source rules, 11 executable compiler rules
and 600 owner-review records are outside this security projection, not
certified safe. The executable report is authoritative for individual IDs
and the current rollup; this table is a dated comparison, not another
registry. D07.10 inventory reconciliation is distinct from D07 family
implementation or complete security coverage.

**Managed scan evidence.** The configured advanced workflow (ID 307423674)
has no December 24 run in the repository Actions listing as of 17:59 UTC;
its latest visible runs predate the current workflow. The prior managed
[setup run](https://github.com/RusTokRs/RusTok/actions/runs/51542374432)
on `38c086ce` failed the Rust job (159294158270): extraction reported
macro-expansion/OUT_DIR limitations and the final error was a runner
shutdown signal. Rust did not reach SARIF upload; the aggregate upload was
skipped. Do not infer OOM, successful extraction, actual query coverage
or a defect-free scan. The subsequent managed scanning run 51542522086
succeeded for Actions only. Separately, [Code Quality run
51638194595](https://github.com/RusTokRs/RusTok/actions/runs/51638194595)
on the input main ran JavaScript/TypeScript and Python on push; that
managed product is not the Rust security scan. The scheduled advanced
workflow and sensitive-data comparison remain unverified. D08 stays
conditional; no generic taint engine or duplicate scanner is approved.

**Independent dependency evidence.** The scheduled Dependencies workflow
checks the root Cargo.lock/Cargo.toml, including the existing advisory
exception policy and all-feature cargo-deny. It does not cover the two
separately tracked Cargo.lock roots: dormant Dioxus concept and standalone
Athanor. At the input SHA explicitly replayed pinned cargo-audit 0.22.2
(binary archive SHA-256
`ab28a1bdb54db4d5d8ad5981cf1f959410370b3d28250dbd35f6a44248620e39`)
against RustSec advisory database revision
`bc59f0e1a3b483937cc168f612e1fee83e0216ec`, without building packages
(`cargo audit --db <pinned-db> --no-fetch --file <lockfile> --json`;
root/Dioxus exit 0, Athanor exit 1):

| Lockfile | Dependencies | Vulnerability advisories | Warnings (unmaintained / unsound / yanked) |
| --- | ---: | ---: | --- |
| Cargo.lock | 1695 | 0 | 7 / 10 / 3 |
| apps/dioxus-admin/Cargo.lock | 47 | 0 | 0 / 0 / 4 |
| crates/modules/rustok-ai-athanor/Cargo.lock | 745 | 7 | 7 / 30 / incomplete |

Athanor has ammonia 4.2.5 (RUSTSEC-2026-0716), serde_json 1.0.154
(RUSTSEC-2026-0649/0650/0659), surrealdb 2.7.0 (RUSTSEC-2026-0453),
surrealdb-core 2.7.0 (RUSTSEC-2026-0454) and surrealkv 0.9.3
(RUSTSEC-2026-0452). These were reproduced in an explicitly advisory-only
run with `--no-yanked`; exit 1. The full Athanor run reported missing
crates in the local index during yanked checks, so its yanked count is
not complete. Neither result establishes activated features or runtime
reachability. Root cargo-deny's earlier failure on directly used
unmaintained chrono/chrono-tz remains separate, not waived or re-run
here. Independent npm audit [run 51624456136](https://github.com/RusTokRs/RusTok/actions/runs/51624456136)
on `26770e81` successfully discovered all six lockfiles, with four jobs
passing and two failed findings: Next Admin 11 (9 moderate, 2 high);
Next Frontend 9 (8 moderate, 1 high). Counts are from that run, not the
current main or a unique-advisory cross-root total.

**D07.9 evidence contract:** keep native Doctor independent of advisory
databases, network and builds. Retain independently generated reports
with source revision and lockfile/manifest identity, tool and advisory
database version/revision, exact invocation/profile and exit status,
and distinguish an incomplete run from a completed run with findings.
Record a CI run/job reference when available; keep sensitive evidence
under its owning tool's access rules. No mandatory import/aggregation or
new native rule needed for advisory coverage. Cargo-geiger can inventory
unsafe use (not soundness); Miri/Kani are selective executed-path/proof
harnesses, not dependency audits or universal proof. They remain optional
owner verification, not installed or executed here. Follow up separately
with the dependency-workflow owner on scheduled coverage for standalone
lockfiles and with Athanor/Next owners on advisory disposition; do not
apply automatic upgrades, change exceptions, enable dormant targets, or
duplicate the scanner inside Doctor. D07.9 remains open for this
independent coverage gap; no CI or owner source changes in this slice.
D07.8 remains open only for demonstrated residual security classes after
external comparison, including sensitive-data flows outside the explicit
transport proof. Do not add native rules to fill the matrix.

**Verification:** all 19 security CLI tests and the ordinary catalog CLI
test passed on pinned Rust. The ordinary coverage JSON is byte-identical;
all previous security coverage fields and 54 complete rule entries remain
equal, with three additive fields only. New coverage reconciliation test
derives the per-family and outside-projection counts independently from
the two public reports, and checks text output parity. Doctor fmt,
all-target Clippy, documentation links, staged remediation gate and
strict new-hygiene delta (two Rust files, zero findings) passed. Full
package/workspace/runtime tests and new CodeQL CI runs were not launched.

### D07.9: independent lockfile audit coverage — 2026-12-24

Input main `fd205bd78a417581884c348cb4a0e310b80bf839`. Addressed the
scheduled dependency coverage gap from the previous checkpoint without
adding a scanner, parser, import, compiler or build dependency to Doctor.
The existing Dependencies workflow retains Monday 04:00 UTC and manual
dispatch only. A small read-only discovery script enumerates Git-tracked
Cargo.lock roots, rejects missing/non-regular/symlink lockfiles and
manifests, and refuses new standalone audit configurations until their
exception scope is governed. The cargo-audit 0.22.2 matrix runs each
root independently with fail-fast disabled, immutable actions and a
15-minute job limit. The root's registered exception remains scoped
to its own audit; the standalone roots use the unmodified tool policy
rather than inheriting a root-only waiver. No dependency auto-fix,
compile, feature activation or new PR/push trigger. The root
cargo-deny/outdated and aggregate CI gates are unchanged.

Replay the actual shared wrapper in each discovered root using pinned
cargo-audit 0.22.2, online registry-index refresh and RustSec database
`bc59f0e1a3b483937cc168f612e1fee83e0216ec`. The wrapper logs source
revision, lockfile checksum, tool version, database revision and exit
status; an otherwise successful audit with a missing database revision
or explicit incomplete yanked-crate check does not pass. No separate
advisory processing is performed by Doctor.

| Root | Locked dependencies | Vulnerability advisories | Allowed warnings | Tool exit |
| --- | ---: | ---: | ---: | ---: |
| root | 1695 | 0 | 20 | 0 |
| apps/dioxus-admin | 47 | 0 | 4 | 0 |
| crates/modules/rustok-ai-athanor | 745 | 7 | 40 | 1 |

All three index refresh/scan operations completed with no incomplete
yanked-crate diagnostics; Athanor's three yanked warnings are now
observed in the completed check, distinct from seven advisories and 37
other informational warnings. The seven vulnerability advisories are
the same as the previous checkpoint; no dependency or exception was
changed, and runtime reachability remains an owner decision. Dioxus
remains dormant. Root Cargo Deny's existing policy result is distinct;
standalone source/license policy is not inferred from this RustSec
lockfile coverage (Athanor has its own pinned Git dependencies).

**Verification:** twelve focused discovery/orchestration tests cover
tracked/nested/ineligible roots, root vs standalone exception scope,
missing or symlink inputs, vulnerable exit status, operational failure,
database identity and incomplete index warnings. All three actual
lockfile audit wrapper invocations behaved as recorded above.
Actionlint 1.7.12 syntax/expressions, the three immutable-action verifier
tests, workflow pin check, advisory-exception verifier, shell syntax
and docs governance passed. The integrated scheduled GitHub matrix and
full workspace tests were not launched. See the
[verification owner contract](../../../../docs/verification/README.md).
D07.9 classification, independent evidence contract and tracked lockfile
coverage configuration are complete. The first scheduled/manual CI run
and owner disposition of dependency advisories remain operational
follow-ups, not grounds for duplicate native rules. D08 remains
conditional on actual CodeQL Rust evidence.

### D07.8: Leptos server-function error message boundary — 2026-12-24

Input main `8b5475d6`. The existing canonical HTTP/GraphQL checks do
not model Leptos' separate server-function transport. The concrete
remaining SEO witness is a typed `rustok_seo::SeoError::Configuration(msg)`
arm in `crates/modules/rustok-seo/admin/src/transport/native_server_adapter.rs`
(line 40): it passes the raw diagnostic to
`ServerFnError::new(format!("Configuration error: {msg}"))`.
The same mapper is returned directly through `.map_err(map_seo_error)`
by the explicit `/api/fn` sitemap-status and generate-sitemaps SSR
endpoints (with permission checks). The owner creates configuration
diagnostics from URL parsing / public-origin validation reasons in
`src/services/sitemaps.rs`, among other sites. These are operational
configuration failures rather than input validation by the owner's
`SeoError::failure_class`. The adjacent Database arm logs the error
internally and returns a bounded static message; Validation intentionally
returns its public message. Those controls remain excluded. This is a
review candidate, not a claim of actual secret content or unauthenticated
reachability. The two gRPC module-build serde serialization mappings were
not selected for this slice: they are mTLS worker contracts with separate
diagnostic policy; the presence of a raw .to_string() alone does not
establish a public error leak.

Extend the existing `P-RUST-HTTP-INTERNAL-ERROR-DISCLOSURE` ID instead
of adding a transport-count rule. For this additional producer require
canonical file-level `leptos::prelude::*`, a unique unshadowed local
error adapter with exactly one explicit qualified RusToK owner error type
and a matching direct internal variant of that same type, and a direct
`ServerFnError::new` or `ServerError` message carrying the raw binding
or its formatted text. Reuse the existing conventional backend-variant
and HTTP direct-format selectors. The mapper must be returned from an
identified default HTTP server endpoint's direct `.map_err(mapper)`
tail, including the exact `cfg(feature = "ssr")` and complementary
non-SSR tail blocks. An endpoint must have the default `Result<...,
ServerFnError>` contract; custom protocol/encoder settings, other
globs, ambiguous or shadowed names, guard patterns, unrelated types,
unreturned/intermediately redacted mappings, arbitrary server functions
and intentionally public validation variants remain unassessed. No
interprocedural graph, arbitrary type inference or default gate change.

**Comparison/evidence:** locked workspace `server_fn=0.8.13` defines
`new` as a ServerError message conversion and its standard
`FromServerFnError::ser` plus Axum `Res::error_response` preserves
that text in HTTP 500. Verified the crate archive against the workspace
checksum `be8559dd05af1b5b7e363a150616589d5a88af5187273f7f331ba0dae8922812`.
An isolated fixture using that exact server_fn release, Axum 0.8.9
and Tokio 1.54.1 uses the same Configuration arm and a fixed public
message. Both real response-construction tests passed: the raw
synthetic marker occurs in the encoded 500 body and the bounded
variant has the same status without the marker. Pinned Clippy accepts
both; it does not establish the owner message policy. This is testing
the actual encoder/response implementation, not a deployed endpoint
or full application composition. CodeQL's
[cleartext transmission](https://codeql.github.com/codeql-query-help/rust/rust-cleartext-transmission/)
and [sensitive logging](https://codeql.github.com/codeql-query-help/rust/rust-cleartext-logging/)
queries address sensitive-data flows, not the specific classification of
an owner Configuration error as an internal public-message contract.
No assertion is made about actual CodeQL alerts: the configured
Advanced workflow still has no December run observed, and the previous
managed Rust run failed. The generic sensitive-data and D08 comparison
remain independent and conditional; no new CodeQL configuration or
heavy job was launched.

**Verification:** four targeted HTTP/GraphQL source tests, twenty
security CLI tests and two isolated encoder/response tests passed,
including pinned Clippy on the fixture and Doctor; fmt, documentation
and staged remediation gate. Compare the original 19 scopes plus
apps/admin and apps/storefront: 3,864 parsed files, all 1,405 previous
full finding records retained, exactly one new SEO Leptos message
candidate and no AST parse failures. Security coverage remains 54 IDs
(53 source, one compiler). No owner source, CI or default gate changed.
Full workspace/package and actual owner SSR integration tests remain
with the maintainer. Further native work requires another distinct
live contract; do not clone generic data-flow checks merely because
other transports use an error constructor.

### D07.8: GraphQL classification without message redaction — 2026-12-24

Input main `d70e0ae6aa9e76a875eaad59c9e14dc9024527b9`.
Two Navigation GraphQL adapters (`src/graphql/mutation.rs:166` and
`src/graphql/query.rs:171`) explicitly classify the
`NavigationError::Database(_)` arm as INTERNAL_SERVER_ERROR and then
return `async_graphql::Error::new(error.to_string()).extend_with(...)`.
The owner error definition at `rustok-navigation/src/error.rs` wraps
SeaORM DbErr with `Database error: {0}`; the returned code does not
remove the nested diagnostic. The Navigation HTTP sibling is already
recognized by the independent HTTP selector. The actual message policy
and reachability are owner review, not proof that a production payload
contains a secret.

Extend the existing `P-RUST-GRAPHQL-INTERNAL-ERROR-DISCLOSURE` ID,
without adding a generic error-string rule. Require a non-generic
free-function adapter with one typed error parameter and the recognized
GraphQL error return type. Its two adjacent statements must (1) bind an
immutable code with a direct match on a borrow of that exact parameter,
with an unguarded same-type `Database(_)` arm selecting a literal
INTERNAL_ERROR/INTERNAL_SERVER_ERROR and (2) return a recognized
GraphQL message constructor fed by that original parameter's direct
`to_string()`, plus an explicitly imported standard ErrorExtensions
`extend_with` closure setting exactly the same bound code. No wildcard
classification, mutable/local reassignment, guard, intermediate effect,
extra extension behavior, arbitrary Display type, local namespace
shadow or code-only names inferred. That contract deliberately does not
promote other internal variants by whole-error formatting. Alloy's
similar `AlloyCronReviewError::Storage(DbErr)` Display is a fixed
"storage unavailable" message and only retains the inner error as a
source: it is a real negative control, not another vulnerability
candidate. The Pages preview MissingEnvelope has only a fixed unit
variant and the known MCP authority Internal constructor uses a static
message, so those superficially similar raw message projections were
not expanded in this slice. Generic Storage or other wrappers may be
public-safe; native detection of the underlying raw binding remains
separate.

**Comparison/evidence:** a standalone fixture using the pinned
async-graphql 7.2.1, SeaORM 2.0.2, thiserror 2.0.21 and Tokio 1.54.1
replayed the exact owner Display and code-extension shapes with a
synthetic `DbErr::Custom` marker. A real schema query returns the
marker in the Navigation database error message with
INTERNAL_SERVER_ERROR. A bounded message preserves the code without
the marker. Public validation and the Alloy static Display control
also behave as intended. Both tests and pinned Clippy pass. This
compares the actual library behavior and owner mapping contract, not
a deployed route or a reconstructed secret. CodeQL's independent
[cleartext transmission](https://codeql.github.com/codeql-query-help/rust/rust-cleartext-transmission/)
and [sensitive logging](https://codeql.github.com/codeql-query-help/rust/rust-cleartext-logging/)
queries remain distinct general sensitive-data analysis; no assertion is
made about actual CodeQL alerts or lack of capability. No standalone
CodeQL owner scan or new heavy workflow was launched.

**Verification:** five focused transport source tests, 21 security CLI
tests, two real schema fixture tests and pinned Clippy pass; fmt,
documentation and staged remediation gate. The 21-scope inclusive
comparison scans 3,864 files, preserves every one of 1,406 former
finding records, adds exactly two Navigation database message review
candidates and has zero AST parse failures. After preserving concurrent
PR #4943 (`1fa2ee52`), repeat that comparison on 3,865 files: the
same 1,406 prior records, two added candidates and no parse failures;
locked Doctor check, docs and strict new-hygiene delta pass again.
Security coverage remains
54 IDs, including one compiler diagnostic. No owner file, CI,
dependencies or default gate changed. Full package/workspace and
owner integration tests remain unrun. Reassess remaining security
families only where another concrete live witness and distinct owner
contract justify work; do not add broad message matching or general
taint machinery to fill D07/D08.

### D07.5/D07.6: explicit child environment is not an inheritance boundary — 2026-12-24

Input main `0a2cd699`. A new reusable, nonblocking security-review
class has a concrete live owner witness, distinct from the existing
Debug redaction and generic command-injection checks:
`P-RUST-MANAGED-CHILD-AMBIENT-ENVIRONMENT` (InformationExposure /
ReviewCandidate). In
`crates/modules/rustok-iggy-connector/src/lib.rs`,
`BundledConnector::start_process` constructs the configured executable,
supplies its explicit sibling environment map, removes the one obsolete
Iggy path variable, sets the broker's own root credential and other
configuration, then directly spawns (line 2532). The documented
`BundledConnectorConfig::environment` is explicit child configuration
but the current builder does not clear unrelated process environment.
The host may contain authority outside the broker contract. This is a
least-authority review candidate; actual host environment, whether
the process is deployed, whether it consumes other credentials and
whether some inherited inputs are intentionally required remain owner
questions. Do not automatically clear the environment or change
supported PATH-resolved executable behavior.

The selector uses an identified std/Tokio `Command::new` on an
explicit config parameter's executable field, an adjacent bounded
builder sequence with the sibling environment map and a corresponding
literal credential key and direct credential field of the same config,
then a directly visible `spawn` (including transparent map_err/try
wrappers). Simple conditional branches may only perform recognized
builder operations. It stops on unknown/escaping calls, aliases,
unrecognized macros/arguments, local item or binding shadow,
unresolved/competing command imports or clear operations. The
conditional Iggy import and function are matched by exactly identical
production cfg tokens, without evaluating target configuration or
inferring arbitrary equivalent predicates. Builder scanning has
eight-statement and 16-call bounds, bounded field/macro recognition,
one file-level import summary and at most one binding collection per
candidate body. No general effect analysis, global environment
enumeration or subprocess execution in the scanner.

**Distinct controls:** managed native role startup uses the canonical
`rustok-runtime::native_process::command` (cleared-environment helper);
module build/materializer/launcher, static distribution and Cosign
have visible environment clearing or a dedicated helper. Migrations'
pg_dump verifier also starts with a clear before constructing its
explicit libpq environment. These are not flagged. Operator backup
tools deliberately rely on ambient libpq connection inputs and local
developer build commands can need environment-provided toolchain
configuration; neither is an explicit configured credential child of
this shape. No historical-only pattern was added for recently fixed
Cosign or worker boundaries.

**Comparison/evidence:** the [standard Command documentation](https://doc.rust-lang.org/std/process/struct.Command.html)
distinguishes explicit additions from inherited variables.
`envs` and single-key `env_remove` leave other parent variables
inherited. Isolated two-process tests use pinned Tokio 1.54.1 and Rust
1.100.1, start the synthetic parent with an empty environment plus one
synthetic host-only marker, then launch a dedicated child with an
explicit map, a synthetic credential and unrelated env_remove. The
marker reaches the child without env_clear and does not with the clear;
the explicitly supplied child credential remains in both. Both tests
and pinned Clippy pass. No real host secret, actual broker, external
network service or user credential is exercised. CodeQL's
[uncontrolled command line](https://codeql.github.com/codeql-query-help/rust/rust-command-line-injection/)
targets untrusted command construction, not a requirement to constrain
ambient inputs on a separately configured managed process. General
sensitive-data flows remain independent. No standalone owner CodeQL
analysis or actual alert absence is claimed.

**Verification:** one focused source test with positive and negative
controls, 22 security CLI tests and two isolated process tests (25
total), pinned Clippy, fmt and documentation checks. Security coverage
now has 55 IDs (54 source, one compiler, 34 contract review), including
five InformationExposure rules (four potential-vulnerability and one
review-candidate profile); all former IDs and gate policies retained.
Expanded inclusive comparison across the previous 21 scopes plus Iggy,
its connector, workers, runtime, build/publication, backup and migrations:
4,220 files, all 1,570 previous full finding records unchanged, precisely
one new Iggy candidate, no AST parse failures. Staged remediation gate
and strict new-hygiene delta also pass.
Full package, owner runtime and workspace integration tests remain
with the maintainer. No owner or CI change. D08 is still conditional
on the actual managed Rust CodeQL comparison.

### D07.5/D07.6: credential form redirect replay — 2026-12-24

Input main `912a671f083e45da841c493ca94aa81dc6ed886e`. Reviewed
credential passage in managed process arguments first; the current
production search did not establish a distinct argv disclosure
witness (token-file path is not the token, PostgreSQL test fixtures
are not production, Redis command arguments are not OS process args).
Do not add a name-only argv diagnostic for those shapes.

A separate live confidentiality class exists in the Security HTTP
provider adapters. TurnstileVerifier and RecaptchaVerifier in
`crates/modules/rustok-security/src/adapters/captcha.rs` (client
construction lines 111 and 169) both store a configured secret key,
build a reqwest client with the standard redirect policy and a default
fallback, and POST a form carrying that secret to a fixed HTTPS
verification endpoint. The default `captcha-http` feature enables
these adapters. Fixed initial authority and HTTPS do not establish
the authority of a subsequent Location URL: a 307 or 308 can replay
the form body. This is a potential disclosure if a destination returns
such a redirect; no assertion of actual provider behavior, exploitability
or a deployed secret is made. The adapters themselves were not invoked.

Added `P-RUST-CREDENTIAL-FORM-REDIRECT`, ContractReview /
InformationExposure / PotentialVulnerability. The source selector
requires a file-local owner with a named qualified reqwest Client
field and configured String credential field, a visible direct
constructor returning Self, and a matching async method with a
literal form list containing the same owner's raw credential
(`secret` / `secret_key`, or the supported corresponding key/field
pairs). It follows only the directly awaited fixed HTTPS
POST/form/send operation, including the specific optional remote-IP
insertion into the same form. No generic URL taint, provider identity
inference, arbitrary transforms, unknown helper clients, custom
redirect policies or general interprocedural analysis. Reuses the
existing recognized reqwest redirect policy selector and honors last
explicit policy; an explicit non-redirecting client with no
permissive fallback remains distinct. The default-client fallback
is a separate possible path even after a configured no-redirect
builder. Existing generic error-fallback and artifact broker checks
are not duplicated or replaced. Nested inline production modules
are traversed with bounded depth and conventional test-only/cfg_attr
exclusions; competing local namespaces are not resolved.

**Comparison/evidence:** workspace reqwest 0.13.5 documents its
[default redirect policy](https://docs.rs/reqwest/0.13.5/reqwest/redirect/index.html).
A standalone fixture with that version, Axum 0.8.9 and Tokio 1.54.1,
two loopback HTTP listeners on different ephemeral ports and synthetic
form values demonstrates 307 and 308 replay to the second authority
when redirects are allowed. With Policy::none() the first response
is returned and the second listener receives zero requests. Both
fixture tests and pinned Clippy passed. No provider website, real
CAPTCHA, real token, credentials or external endpoint were accessed.
This demonstrates the library's redirect semantics, not a live
production attack. CodeQL's
[SSRF](https://codeql.github.com/codeql-query-help/rust/rust-request-forgery/)
and [cleartext transmission](https://codeql.github.com/codeql-query-help/rust/rust-cleartext-transmission/)
queries remain separate general data-flow and encryption analysis.
The specific owner form/destination-authority contract is not a
generic SSRF classifier. No absence of actual CodeQL alerts is
claimed; D08 remains conditional on managed Rust scan evidence.

**Verification:** one focused source test with distinct positive and
negative controls, 23 security CLI tests and two loopback fixture
tests (26 total). Pinned Clippy, fmt and documentation checks.
Security coverage now selects 56 IDs (55 source, one compiler, 35
contract review); no former diagnostic ID removed and gates unchanged.
Expanded inclusive comparison (previous 29 scopes plus Security,
Payment and Digiseller): 4,363 parsed files, all 1,607 former full
finding records preserved, exactly two new Security adapter candidates,
no AST parse failures. Remediation gate and strict new-hygiene delta
pass. No owner files, CI triggers, real provider integration or dependency
versions changed; full workspace/package/runtime tests remain with
the maintainer.

### D07.5: CAPTCHA policy Debug confidentiality — 2026-12-24

Input main `43973614da94be487028fd1fa92c031dde1d010e`. Reviewed
Security's CAPTCHA admission/configuration boundaries after the HTTP
form redirect review. `NoopCaptchaVerifier` is deliberately available,
but the source search did not establish a production configured-provider
path substituting that verifier. The persisted provider string fallback
and actual verifier policy wiring require a separate owner review;
no generic CAPTCHA bypass rule is justified by the name alone.

Three live raw credential formatting candidates are visible in the
Security policy domain, update input and persistence model:
`src/domain/mod.rs:109`, `src/dto/mod.rs:47` and
`src/entities/policy.rs:15` (all within rustok-security). Each derives
Debug and contains the same raw optional CAPTCHA secret key. The service
reads and writes that field through the owner layers. The site key is
intentionally public and is not selected. Both compact and pretty
derived Debug expose a synthetic optional string in an isolated Rust
fixture, whereas a configured-state formatter does not. Rustc and
Clippy accept both forms. No actual key, log record, runtime endpoint or
wire leak was accessed or established.

Extended the existing `P-DEBUG-CONFIG-SECRET-REDACTION` selector, not
the rule inventory: exact three owner paths, exact corresponding
struct names (including the single policy ORM Model), and the raw
`captcha_secret_key` field. Existing direct formatter recognition and
exclusions remain unchanged. Unknown wrappers, conditional fields,
unrelated Model types, public site keys, configured-state booleans
and other indirect flows do not form this candidate. The rule does not
classify Serde serialization or infer any actual reachable log sink.
The existing CodeQL cleartext-logging comparison still applies: general
source-to-log-sink analysis is an independent ecosystem responsibility.
No managed Rust CodeQL coverage is claimed.

**Verification:** three focused source tests, 25 distinct targeted CLI
tests (including security projection, ordinary strict gate and sentinel
redaction), one synthetic rustc fixture (29 distinct tests); scoped
Clippy and fmt passed. The before/after security coverage JSON is
byte-identical (56 executable security IDs unchanged). Across the same
32 selected scopes at this input snapshot, 4,365 Rust files parsed,
all 1,603 existing complete finding records preserved, exactly three new
advisory candidates and zero parse failures. No owner files, CI triggers,
dependency versions, strict gate thresholds or generic analyzers changed.
Full workspace/package/runtime tests remain with the maintainer.

### D07.4: distinguish transport admission from post-hoc row checks — 2026-12-24

Input main `4011af93a434a66da60583b3e50daba20b2de6dd`. Reviewed
explicit authority-success fallbacks. Forum's GraphQL
`forum_channel_enabled` permits absent HTTP context, but its
`validate_forum_read_context` explicitly supports this for GraphQL;
the host HTTP/WS adapter installs its trusted RequestContext and a
present foreign/partial channel context is independently rejected.
Do not label the documented contextless mode a bypass based on the
absence branch. The scoped Channel provider contract is separate from
the anonymous-read setting and tenant/module admission. Likewise,
the outbox receipt sentinel conversion and worker failure envelope
do not by themselves establish successful access with a nil tenant.
No new historical-defect-only rule added.

Three actual false-positive `Post-Hoc In-Memory Tenant Isolation`
observations from existing `P-TENANT-FALLBACK-LEAK` are visible in
Media admin `src/transport/native_server_adapter.rs:47`, Inventory admin
`src/transport/native_server_adapter.rs:339`, and Navigation
`src/services/menu_binding.rs:49`. Each guard rejects mismatched
tenant identity on a typed immutable incoming AuthContext or
RequestContext reference, before any data access/delegation. Navigation
also explicitly scopes the subsequent menu query to the tenant. The
previous lexical selector treats these as potential post-load row
checks even though the receiver is the transport input, not a row.

The existing advisory now distinguishes that narrow input-validation
shape using the already parsed AST. Recognize canonical API reference
and UUID parameter types through qualified or explicitly matching
imports, an inherent or free function's leading direct
error-return guards, and exactly the simple same-line inequality
against the tenant parameter. No local bindings or other statements may
precede the recognized guard. Unknown/competing imports, aliases,
mutable or generic inputs, unresolved glob imports (the observed
Leptos prelude is admitted), alternate attributes/condition shapes,
multiple lexical matches on a line and parse failure retain the
conservative legacy review. Type/import evidence is summarized once
per file; there is no repeated full-file walk per guard. This only
changes the post-hoc interpretation, not missing/default identity
observations, strict code-quality gating, caller validation, actual
row checks, or the owner source. It is not a Rust type-resolution
or authorization proof.

**Verification:** 5 focused source and 25 security CLI tests (30 total),
scoped Clippy and formatter passed. The 35-scope comparison at this
input includes the preceding 32 scopes plus Inventory, API and
Outbox Storage: 4,503 parsed files; precisely the three above
observations removed from 1,648 old complete finding records, all
other 1,645 records unchanged, zero new findings or parse failures.
The security coverage report is byte-identical; 56 executable IDs,
including the original tenant rule, remain. The ordinary strict
gate, complete tenant fallback and unscoped row candidate controls
remain intact. No owner runtime behavior, dependency, CI trigger or
general analyzer changed. Full suites remain with the maintainer.

### D07.7: bound CAPTCHA verification response materialization — 2026-12-24

Input main `ee0c2de43f2c48294da6c734c09a3fe43ee9c626`. The
Security HTTP adapters reviewed for credential redirect policy also
have a separate resource bound: Turnstile and reCAPTCHA both POST a
form using their typed reqwest client and decode the entire stored
response using `response.json().await` at
`crates/modules/rustok-security/src/adapters/captcha.rs:140,198`.
The default captcha-http feature enables these adapters. The configured
five-second timeout does not impose a response-byte limit, and the
owner response DTO itself is not a bound on raw body bytes. The previous
Doctor reported neither materialization. No actual provider response,
host memory usage, deployed key or exploit was assessed.

Extended the existing `P-RUST-HTTP-FULL-BODY-BUFFER` native producer and
preserved its CodeQuality / ResourceSafety / PotentialVulnerability
profile (no duplicate rule or new gate). The new branch requires the
exact Security owner file, canonical inline http_adapters module
(ordinary or captcha-http cfg), both recognized named verifier types
with an explicit file-local reqwest Client field, the
CaptchaVerifierPort::verify async method, fixed HTTPS self.client
POST/form/send, and the directly awaited whole-body consumption of the
same stored response. The established bounded response-use visitor
is reused; length/status/header observations do not constitute a
running byte cap. Unknown/competing module or client declarations,
unrecognized form/request shapes, response transfer/shadow, bounded
decoder and chunked read controls do not match. This is not a generic
network taint or protocol model. The existing Stripe, artifact HTTP,
Automation and typed header-preflight selectors remain unchanged.

**Independent evidence:** pinned reqwest 0.13.5 source implements
`Response::json` by awaiting full bytes before Serde deserialization.
Two isolated loopback HTTP fixture tests with Tokio 1.54.1 and
synthetic chunked bodies lacking Content-Length passed: whole JSON read
accepted a 16 KiB body despite the comparison's synthetic 8 KiB cap;
streaming rejects before appending excess bytes and accepts an exactly
8 KiB body. The cap describes retained application bytes, not the
library's chunk buffers or process RSS. Strict Clippy also passed.
No external destination or real provider credentials were accessed.
The 8 KiB cap is fixture-only, not a new owner production policy.

**Verification:** 2 focused source tests, 26 security CLI tests, 2
independent loopback tests (30 distinct tests). Pinned Clippy and fmt
passed. Inclusive before/after comparison of 36 scopes (preceding 35
plus Automation): 4,531 Rust files, all 1,648 complete existing
finding records retained, precisely two new Security candidates,
zero AST failures. Security coverage JSON byte-identical, 56 executable
security IDs unchanged. No owner source, dependency pins, external
scanner settings or workflow triggers modified; full package and
runtime tests remain with the maintainer. D08 remains conditional
on managed Rust CodeQL evidence.

### D07.7: reconcile independent Storage probe task and spawn-cost review — 2026-12-24

Input main `0c639469731b97894df569802dd57fed303566de`. The existing
Storage owner contract requires an independently spawned task to retain
its per-runtime staging-key guard through write, read-back, cleanup
and ordered health recording. The caller may be cancelled while the
task must continue. On the actual current
`apps/server/src/services/storage_health_probe.rs:173`, Doctor's
generic `P-RUST-UNNECESSARY-TASK-SPAWN` observation was contradictory
to the already recorded cancellation contract: replacing the immediate
join with inline await is not behaviorally equivalent at this boundary.

Reused the existing `storage_probe` owner selector and the shared
admitted-lock/task/result shapes to recognize **positive** evidence:
the single canonical async worker declaration, exact propagated timed
lock admission and stop gate, immutable incoming owner parameters,
one named binding moving the admitted guard into the async move task,
the operation await, ordered health recording and returned result.
The ordinary AST producer abstains only at the positively recognized
qualified spawn call's original line/column anchor (not by filename,
absence of another finding, or comment). Multiple/unresolved workers,
missing or non-propagated admission, missing/wildcard/early-released
guard, unknown transfer, changed publication and unrelated tasks still
receive the generic review. The existing independent
`P-STORAGE-PROBE-WAITER-CANCELLATION` and
`P-STORAGE-PROBE-CLEANUP-VERIFICATION` producers remain unchanged.
The shared generic occurrence observer follows the same anchor
decision; other calls on the same line are preserved. No general
task ownership analysis, real backend or process-death proof.

**Independent control:** Tokio 1.54.1 and object_store 0.14.2 using
InMemory, synthetic staging key and explicit cleanup gate. Aborting
the inline waiter releases the mutex while the object is still present;
aborting the waiter of the owned task keeps the mutex held until
cleanup removes the object. Both tests and strict Clippy passed.
A separate deliberately inconsistent synthetic GetResult stream
(range/metadata five bytes, actual stream ten bytes) confirmed that
the library's stream collection uses the range as a size hint, not a
hard collection limit. The native file branch separately reads a range;
no production backend length mismatch is established. The current
probe's metadata-check/whole-read shape merits independent backend
contract review before deciding on an additional source candidate;
no new size rule is asserted here.

**Verification:** four focused source tests, 27 security CLI tests,
one library occurrence-budget test and three independent storage
fixture tests (35 distinct tests). Scoped Clippy and fmt passed.
Across the same 36 selected scopes, 4,531 Rust files, exactly one
ordinary false-positive observation removed, all other 1,649 of the
1,650 original complete finding records preserved, zero new records
or parse failures. Security coverage remains byte-identical (56
selected IDs); no rule removed or gate threshold changed. No owner
source, dependency pins or CI triggers modified. Full workspace and
owner tests remain with the maintainer.

### D07.7: stored upload chunks must be bounded before materialization — 2026-12-24

Input main `f1ec8ccc0b1a0a8d4b2b219dffcdefd900e68d71`. Followed up
the Storage probe range question with pinned object_store 0.14.2.
Its local GetResult captures a file descriptor and selected range from
that descriptor's metadata, and bytes() reads that range even if the
file subsequently grows. The HTTP GET adapter requires Content-Length,
builds the initial full-object range from metadata, and verifies
Content-Range on ranged requests/retries. Its Stream collection uses
the range as an allocation hint, not a running limit on emitted body
bytes. A synthetic inconsistent stream alone does not establish that
the deployed S3 adapter returns such a mismatch. The Storage health
probe already checks the expected size on the same GET; no new
finding for that preflight was introduced based on conjecture.

A distinct current source witness does not require an inconsistent
provider. `SeaOrmArtifactDataObjectUploadService::complete` in
`crates/modules/rustok-modules/src/data/upload.rs:578` reads each
stored upload chunk using unrestricted GetResult::bytes() before
checking its recorded byte count/digest and the remaining total.
The owner already defines a 44 KiB incoming sandbox chunk ceiling
and a 32 MiB completed object ceiling. A valid larger stored object
can nevertheless be fully materialized before the integrity rejection;
the actual object may disagree with its original upload receipt.
No claim of user ability to replace a staging object or production
exploitability is made. The previous Doctor missed this exact loop.
Its two existing migration whole-object findings remain unchanged.
Governance's same-GET streaming checks and Translation's metadata,
range and running byte budget remain negative controls.

Extended the existing `P-RUST-FULL-STREAM-BUFFER` producer, no new ID.
File-root typed StorageRuntime methods can now review direct whole-
object local initializers in an immediate for-loop body. The exact
Modules upload source/owner/complete method additionally admits the
parent's documented, direct StorageRuntime and ObjectStoreExt
reexports (data/mod.rs), with explicit super::* and no competing
short names, unrelated wildcard or over-budget import tree. The
same qualified get/await/bytes chain and propagated error adapters
are reused; ranged requests, bounded decoder/streaming calls, local
items, nested/deferred bodies and unknown receivers remain outside
this selector. This is owner-specific source evidence, not generic
cross-module import/type resolution or a proof of runtime flow.

**Independent evidence:** three isolated object_store 0.14.2 / Tokio
1.54.1 tests, pinned Clippy. An honest InMemory GET for a synthetic
16 KiB stored chunk materializes all bytes before a late 8 KiB check;
same-GET metadata can reject this before accumulation. The native
local descriptor range stays at 8 KiB after the file grows, while
a fresh GET observes the growth. Deliberately inconsistent synthetic
stream metadata/range is additionally rejected by the running
stream budget before appending excess data. The 8 KiB comparison is
a fixture limit, not an owner policy; no real provider, credential
or external storage was accessed.

**Verification:** two focused source tests, 28 security CLI tests,
one focused library occurrence-budget test and three independent
storage tests (34 distinct tests); scoped Clippy and fmt pass.
The 38-scope comparison (preceding 36 plus Storage and Translation)
on this exact input has 4,622 Rust files, all 1,678 old full finding
records preserved and exactly one new Modules upload candidate,
no AST parse failures. Security coverage JSON is byte-identical
(56 selected IDs); no rule, threshold, owner source, workflow
trigger or dependency pin changed. Full package/runtime tests are
left to the maintainer.

### D07.6/D07.7: bound workload token and trust-file reads — 2026-12-24

Input main `d4bdcb5d9d083720fe08c6a9ead1b99f2d120ad3`. Followed
the mounted-file containment work to the remote resolver credential
boundary. AI deployment configuration constructs Vault's Kubernetes
auth using the configured service-account token path and invokes the
Kubernetes in-cluster constructor. These are process-selected paths,
not tenant-supplied file selectors. Do not apply a generic path
injection or no-symlink rule to projected Kubernetes volumes.

Four actual whole-file reads in
`crates/utils/rustok-secrets/src/remote.rs` have no enforced byte
limit at their visible read: bound Vault service-account token (97),
asynchronous CA file (196), synchronous CA file (215), Kubernetes
resolver service-account token (277). The previous Doctor emitted
neither file-size candidate. The mounted-file resolver's existing
4 MiB descriptor admission and path containment are independent;
the resolver's existing HTTP response observation at line 417 is
preserved. The token/CA inputs are small by intended use; a configured
path alone is not an application byte cap. No assertion about a
deployed oversized token, special file, compromised mount, or
caller ability to choose a path is made.

Extended `P-RUST-FULL-STREAM-BUFFER` (existing CodeQuality /
ResourceSafety / PotentialVulnerability), not the mounted-path
containment rule. The new source branch targets the exact remote
owner file and named Vault/Kubernetes inherent or resolver methods:
the Kubernetes auth variant's bound token path, direct
`tokio::fs::read_to_string` of the receiver's token_path, the fixed
CA path's async whole read, and the exact synchronous CA block
with standard Read import, File::open, fresh Vec, direct
read_to_end and returned buffer. Require the original mapped and
propagated error/await shape; unknown methods, alternate paths,
conditional/generic declarations, bounded helper or take-based
reads and other transforms are outside this selector. The new
diagnostic advises owner-approved descriptor/byte admission while
preserving projected-volume rotation and error/encoding semantics.
No generic dataflow, path traversal or provider protocol proof.

**Independent evidence:** pinned Tokio 1.54.1 and real standard
filesystem helpers on synthetic temporary files. Both Tokio full
file helpers and direct std File::read_to_end read 8 KiB against
a fixture-only comparison cap of 4 KiB; bounded maximum-plus-one
read rejects and accepts exactly-at-limit control. In a temporary
projected-link simulation, reopening a trusted symlink after changing
its target reads the new value and rejects a cap-plus-one target
rather than truncating. This tests regular-file byte behavior and
rotation, not secure opening of special files or containment against
an adversarial mount. Strict Clippy and both fixtures passed.
No real credential path, provider or secret accessed.

**Verification:** two focused source tests, 29 security CLI tests,
two independent filesystem tests (33 distinct tests), scoped Clippy
and formatter passed. Across the same 38 selected scopes at this
input, 4,623 parsed Rust files, all 1,680 previous complete findings
preserved and exactly four new remote credential/trust file
candidates; zero AST failures. Security coverage JSON is identical
(56 executable IDs). No owner files, dependency pins, CI triggers,
or strict gate settings changed. Full package/runtime tests remain
with the maintainer.

### D07.1: precise unsafe rationale label — 2026-12-24

Input main `b3727366bd1501c5fc3034fa0ae44d31b03161cc`.
The sandbox owner documents its bounded, process-private Wasmtime
serialized Component cache, keyed by engine version, host target,
runtime ABI and admitted digest. At
`crates/workers/rustok-sandbox/src/wasm.rs:378`, a real adjacent
`// Safety:` comment describes the provenance of the serialized
bytes. The previous Doctor rejected the label solely because of
letter case, despite that rationale. Conversely, arbitrary prose
containing `SAFETY:`, including `UNSAFETY:` and
`TODO: add SAFETY:`, could count as a rationale.

Corrected the existing `P-RUST-UNSAFE-BLOCK-INVARIANT` source-only
heuristic: recognize a leading ASCII case-insensitive label in the
lexically identified comment view, after a line/block comment
delimiter or conventional block-comment continuation. Preserve the
existing small vicinity and statement boundaries. Strings and
arbitrary prose do not satisfy the label. The rule is a candidate
for review of documentation, not proof of provenance, validity,
alignment, aliasing or soundness. No new rule or unsafe abstraction
is introduced; the owner code is unchanged.

**Independent comparison:** pinned Clippy's
`undocumented_unsafe_blocks` reports the omitted-comment control
and accepts the title-case rationale. On the same compile-only
fixture it also accepts the two misleading substrings. Doctor's
existing source-only check now reports those review candidates and
keeps the absent-comment finding, instead of rejecting title case.
The fixture uses pointer reads only for compilation, without running
them or claiming a sound API. Clippy remains the independent
compiler-backed lint; this change does not duplicate its analysis
or replace owner safety review.

**Verification:** four scoped unsafe-memory source tests and 29 security
CLI tests passed, as did strict scoped Clippy and formatter. At this
input, 38 selected scopes contain 4,624 Rust files without parse
failures; all 1,683 other complete diagnostics are identical and
only the identified Sandbox false positive is removed. Security
coverage JSON remains identical (56 executable IDs). Documentation
governance passed. Full package/runtime/CI suites remain with the
maintainer. D07.1 remains open for evidence-backed residual safety
contracts; D08 remains conditional on managed Rust CodeQL evidence.

### D07.6/D07.7: bound deployment and installer credential files — 2026-12-24

Input main `aebc0e82331ba374375de229e8e26256994507ba`.
The prior workload credential detector covers Rustok Secrets remote
resolver token/CA reads, not the AI deployment's configured static
Vault token or installer-local files. The AI owner contract makes
`RUSTOK_AI_SECRET_RESOLVERS_JSON` process-owned; tenant profiles
cannot choose its Vault token file. The installer owner contract
resolves operator-managed file/mounted-file/dotenv secret references
during apply, before validating the database URL and administrator
password. Three direct whole-file reads lack a visible enforced
byte budget: AI `runtime_extensions.rs:283`, installer
`secrets.rs:91` and `:115`. Trimming a token or parsing a selected
dotenv key after reading the complete file is not a byte limit.
No tenant-controlled path, actual oversized deployed input or
credential disclosure is asserted.

Reuse `P-RUST-FULL-STREAM-BUFFER` without changing its security
classification or catalog ID. Recognize the exact owner paths and
root functions, direct qualified std whole-file read with mapped
error propagation, AI token/file match and SecretString conversion,
installer direct path parameter or dotenv reference split before
reading. Unknown owners, conditional/generic functions, alternate
paths, bounded helpers and ambiguous std imports are outside the
selector. Reuse the existing bounded import-shadow guard, now
including grouped `self` imports of a name std. Keep the separate
mounted-path and remote projected-volume contracts unchanged.
The detector is not type resolution, generic file taint
analysis, or a numerical limit for all credential formats.

**Independent evidence:** real standard whole-file and bounded
File::take helpers on a synthetic dotenv file. Whole-file reading
materializes beyond a fixture-only 4 KiB comparison cap even when
the desired key appears first. Maximum-plus-one reading rejects
oversize and invalid UTF-8, accepts exactly the cap and rejects
cap-plus-one. Path selection, special-file admission and rotation
remain separately owned; no real secrets or external services used.

**Verification:** five focused hygiene tests (including independent
filesystem fixture and existing remote/stdlib-import regressions),
30 security CLI tests, strict scoped Clippy and rustfmt passed.
Across 39 selected scopes at input main, 4,637 Rust files, all
1,684 previous complete findings preserved, exactly three new
setup-file candidates, zero AST parse failures. Security coverage
JSON is identical (56 executable IDs). Documentation verified.
No owner code, dependency pins, or CI/gate changes; full package
and runtime suites remain with the maintainer. D07 families remain
open for residual evidence; D08 remains conditional on Rust CodeQL.

### D07.8: AI service errors forwarded to GraphQL — 2026-12-24

Input main `a699e6aa3deaf4adb1b9d2fc00ed6943bff766df`.
The AI owner publishes its GraphQL query, mutation and subscription
roots. Its AiResult is Result<T, AiError>; AiError::Runtime,
Provider, Serialization and Transport retain internal diagnostic
details. In particular, service/helpers.rs::db_err maps the actual
backend Display string into AiError::Runtime, whose Display embeds
that string. On input main, 29 direct calls to reviewed
AiManagementService methods return AiResult and immediately map the
whole error's to_string into the standard GraphQL message (19
mutation, nine query and one subscription sites). The previous
Doctor did not select those sites. This is evidence of a public
message projection, not proof that every error is sensitive or
that a real response contains a secret.

Extend the existing `P-RUST-GRAPHQL-INTERNAL-ERROR-DISCLOSURE`
contract-review ID, without classifying arbitrary service names or
introducing local/interprocedural taint. Require the exact owner
file, inherent AiQuery/AiMutation/AiSubscription implementation
with explicit async-graphql Object/Subscription import and
attribute, async method, direct awaited crate-qualified
AiManagementService call to an explicitly reviewed AiResult method
with the current argument count, and immediate raw bound error
mapping through the existing identified GraphQL sink. Unknown
methods/owners, unreturned deferred closures, local result aliases,
structured policy PortError.code projections, ordinary typed
input validation, static/redacted messages and explicit namespace
shadowing are excluded. The query's assigned match result for
model assignments remains outside this direct-source selector;
no generic assignment provenance is claimed. Existing GraphQL
database and explicit internal-message checks remain independent.

**Independent evidence:** pinned thiserror 2.0.21 fixture replicates
the actual AiError Runtime Display and db_err mapping using a
synthetic backend marker. A raw Display preserves that marker;
explicit Runtime redaction removes it while ordinary Validation
retains its message. Fixture and strict Clippy pass. This confirms
the owner projection; the prior pinned async-graphql 7.2.1 schema
fixture (GraphQL classification checkpoint above) already verified
that the same Error::new message reaches a schema response. No
deployed request, actual backend error, or provider credential was
accessed. General sensitive-data queries remain independent CodeQL
coverage; no new actual CodeQL result is claimed.

**Verification:** three focused GraphQL hygiene tests, 31 security
CLI tests (including strict nonblocking/redacted projection), one
isolated owner Display test, scoped Clippy and formatter passed.
Across 39 selected scopes at input main, 4,637 Rust files, all
1,687 prior complete findings preserved, exactly 29 new AI
GraphQL review candidates, zero AST parse failures. Security
coverage JSON is identical (56 IDs). Documentation passed.
No owner source, dependency pins, workflows or gate rules changed.
Full workspace/package and actual runtime integration tests remain
with the maintainer. D07.8 remains open for residual evidence;
D08 remains conditional on managed Rust CodeQL.

### D07.8: Messenger service errors forwarded to GraphQL — 2026-12-24

Input main `f4feb3797afcbf671d4e71f11d9046805590b03a`.
Messenger's typed MessengerResult carries MessengerError, whose
Database(SeaORM DbErr) and Internal(String) Display variants keep
the backend diagnostic. The same owner's existing From<MessengerError>
for rustok_web::HttpError deliberately logs these variants and returns
fixed, non-disclosing messages; validation and intentional public
refusals are distinct. Ten direct awaited MessengerService calls in
the canonical GraphQL roots instead map the entire error's to_string
into FieldError::new: mutation lines 64, 190, 238, 282, 320 and query
lines 37, 61, 126, 204, 219. The previous Doctor did not select them.
No real deployed backend payload, user message or credential was
queried. These are review candidates for the demonstrated transport
contract discrepancy, not ten proven sensitive disclosures.

Reuse `P-RUST-GRAPHQL-INTERNAL-ERROR-DISCLOSURE`. At exact Messenger
query/mutation owner Object implementations, share the existing
GraphQL sink and raw binding proof. Recognize only an immutable
visible MessengerService::new local with the canonical import or
qualification, or the typed MessengerGraphqlRuntimeData obtained
from the admitted GraphQL Context; its service field is declared as
MessengerService. Inspect the immediate next statement, permitting
the exact owner same-type device-key builder shadow (both branches
return MessengerService) and the direct pagination branch calls
inside that next statement. Match the ten reviewed MessengerResult
methods and arities; a rebind, macro reference to the receiver,
unknown owner, intervening statement, different builder, deferred
closure/async body, explicit public message and other receiver
are outside the selector. The two real E2EE DeviceKeyRegistry
projections are not selected: the inspected registration and prekey
claim paths return intentional validation/not-found outcomes,
not database diagnostics. Do not infer arbitrary errors solely from
the shared MessengerError alias or build a generic receiver engine.
Calculate file imports once; deduplicate against existing sink lines.

**Independent evidence:** pinned thiserror 2.0.21 fixture replicates
the declared Database and Internal Display formats with a synthetic
storage marker. Both raw strings preserve it; the owner's bounded
HTTP messages remove it, and validation stays meaningful. Fixture
and strict Clippy passed. The prior pinned async-graphql schema
fixture already verified the standard error constructor's public
message behavior; no real Messenger API or storage service was
called. General sensitive-data flow and external CodeQL evaluation
remain distinct.

**Verification:** five focused GraphQL hygiene tests including AI
and existing boundaries, 32 security CLI tests, one isolated Display
test (38 distinct tests), scoped strict Clippy and formatter passed.
Across 40 selected scopes at this input, 4,701 Rust files, every
one of 1,742 previous complete findings preserved and exactly ten
new Messenger review candidates, zero AST parse failures. Security
coverage JSON is identical (56 executable IDs). Documentation
governance and strict new-hygiene delta passed. No owner source,
dependency pin, workflows or default gate changed. Full package
and runtime tests remain with the maintainer. D07.8 remains open
for residual evidence; D08 remains conditional on managed Rust CodeQL.

### D07.8: generic Pages operation-failed code is not redaction — 2026-12-24

Input main `35dacb3a855dfa1ffb0557c3b037b33bf2537523`.
The Pages owner publishes page and starter GraphQL adapters. Both
`graphql/mutation.rs::map_pages_error` (465) and
`graphql/starters.rs::starter_error` (28) borrow PagesError to
select a stable code, ending in an unguarded wildcard
PAGES_OPERATION_FAILED. They then format the entire original
error into the GraphQL message. PagesError::Database(DbErr) has
a Display that includes the nested diagnostic; PageStarterService
list/list_summaries and PageService paths propagate their actual
database errors into this variant. The owner RichError conversion
already distinguishes a bounded public database message and
retains the source separately. The artifact audit and repair
GraphQL mappers use distinct fixed public messages and are
negative controls. Existing Pages HTTP findings stay independent.
This is evidence of two whole-error message projections, not
proof of actual deployed sensitive payloads.

Reuse the existing `P-RUST-GRAPHQL-INTERNAL-ERROR-DISCLOSURE`
classifier and two-statement raw-message/extension proof. In only
the exact named Pages mutation/starter functions and owner files,
admit the explicit imported or crate-qualified PagesError input
with the final unguarded literal wildcard PAGES_OPERATION_FAILED.
Require the same immutable code binding, borrowed error identity,
whole error to_string and recognized ErrorExtensions closure
setting the same code. Different types/owners, guarded wildcard,
unrelated codes, safe messages and different extension values
are excluded. The previous generic explicit Database-to-internal
classification and other owner scopes retain their original
semantics. In particular, the superficially similar Alloy cron
Storage error and FormsError::Database have static Display
messages and are not evidence for generic wildcard classification.

**Independent evidence:** pinned thiserror 2.0.21 fixture combines
the PagesError::Database Display format with the actual
PAGES_OPERATION_FAILED classification and a synthetic backend
marker. The stable code leaves the raw marker in the message;
an explicitly bounded database message removes it while ordinary
validation retains useful context. Fixture and strict Clippy
passed. The earlier pinned async-graphql schema fixture already
verified standard Error::new and code extension semantics;
no actual Pages GraphQL request, credential or backend payload
was accessed. General sensitive dataflow remains an independent
CodeQL responsibility.

**Verification:** six focused GraphQL hygiene tests, 33 security
CLI tests, one independent Display fixture (40 distinct tests),
scoped strict Clippy and formatter passed. At input main across
40 selected scopes, 4,701 Rust files, all 1,752 prior complete
finding records preserved, exactly two new Pages candidates and
zero AST parse failures. Security coverage JSON unchanged (56 IDs).
Documentation and strict new-hygiene delta passed. No owner source,
CI triggers, dependencies or default gates changed; full package
and runtime tests remain with the maintainer. D07.8 remains open
for residual evidence; D08 remains conditional on Rust CodeQL.

### D07.8: Alloy scoped storage errors forwarded to GraphQL — 2026-12-25

Input main `d882c03d69e2d8daf1467b073bcabe05c7f1fdf2`.
Alloy owns authoring, storage and execution history. Its canonical
`runtime_from_graphql_ctx` returns ScopedAlloyRuntime with typed
SeaOrmStorage and SeaOrmExecutionLog fields; reviewed methods
return ScriptResult. ScriptError::Storage(String) retains the
backing diagnostic (including concrete SeaORM error mappings),
whereas AlloyAuthoringError::Failed has a fixed public Display
and its conversion explicitly discards the underlying Storage
details. AlloyCronReviewError::Storage likewise has a fixed
message. Do not mistake those safe owner projections for the
raw storage result. At this input, 26 direct storage/execution
history error-to-GraphQL-message sites (17 mutation and nine query)
were not selected by the previous Doctor. The two existing
Alloy successful-absence fallback findings remain distinct.

Reuse `P-RUST-GRAPHQL-INTERNAL-ERROR-DISCLOSURE` without changing
its catalog ID or gate. Require the canonical AlloyQuery/Mutation
Object owner file, explicit GraphQL Context and owner runtime
helper, and a single root immutable runtime local constructed
through the identified fallible context helper. In the suffix
of that resolver, the exact storage or execution_log field and
reviewed ScriptResult method/arity are required. Accept a direct
awaited call, one direct success-only Result::map, or the two
fully recognized direct match alternatives of execution history;
also select a direct raw Err binding in a match of that result.
Unknown methods/fields, aliases, other roots, local bindings
shadowing the runtime/context, nested items, opaque macros
referencing them, deferred bodies, explicit known absence and
safe/static public messages remain outside the selector. Reuse
the same typed Context proof for Messenger and Alloy; preserve
the existing source rules. No generic local/interprocedural
provenance engine or tenant authorization inference.

**Independent evidence:** pinned thiserror 2.0.21 fixture replicates
ScriptError::Storage's actual Display and the AlloyAuthoringError
conversion. A synthetic backend marker survives the raw Display;
the authoring failure message omits it. Fixture and strict
Clippy passed. The earlier pinned async-graphql schema fixture
establishes the Error::new message projection. No actual database,
script, execution, credential or deployed response accessed;
the observations are candidates, not 26 confirmed leaks.
General sensitive-data flow remains independent CodeQL coverage.

**Verification:** seven focused GraphQL hygiene tests, 34 security
CLI tests, one independent Display test (42 distinct tests),
strict scoped Clippy and formatter passed. Across 40 selected
scopes at the input main, 4,701 Rust files, all 1,753 previous
complete findings preserved, exactly 26 new Alloy candidates
and zero AST parse failures. Security coverage JSON identical
(56 executable IDs). Documentation and strict new-hygiene delta
passed. No owner source, dependency pins, CI triggers or default
gates changed; full package and runtime tests remain with the
maintainer. D07.8 remains open for residual evidence; D08 remains
conditional on managed Rust CodeQL.

### D07.5: installer plaintext credentials in nested Debug — 2026-12-25

Input main `1e55afa07b15cb16da8c565e9e237a592833d9cc`.
Installer's canonical SecretValue enum in secrets.rs:48 derives
Debug and its Plaintext value is a raw String. InstallPlan derives
Debug and contains both DatabaseConfig.url and AdminBootstrap.password
as SecretValue, so ordinary compact or pretty formatting traverses
the unredacted nested value. Its explicit redact_secret and
redact_install_plan projections already omit the raw plaintext
value (while purposefully retaining the operator-owned reference
locator). The previous Doctor did not select that actual root
secret type. This is evidence of a diagnostic exposure surface,
not proof that a real log contains a password or database URL.
Owner serialization/intake obligations are separate.

Reuse the existing `P-DEBUG-CONFIG-SECRET-REDACTION` ID; share
the exact named-variant Debug check already used for
ConnectorAckToken::IggySdk. At the canonical installer secrets
file, select SecretValue::Plaintext.value only when visibly a raw
String and unconditional. Review the Debug derive or the
direct single-expression match-self formatter forwarding that
named binding into debug_struct.field.finish. Other variants,
reference locators, explicit omission/redaction, secret wrappers,
conditional declarations and unrelated owner names remain excluded.
Do not emit duplicate findings at outer InstallPlan wrappers.
Also register the two concrete seed request credential fields
(SeedUserRequest.password and SeedExecutionRequest.demo_customer_password)
under their existing owner rule: their current manually redacted
formatters and owner sentinel test are clean regression controls.
The registry credential lease and installer database target
retain their existing independent non-raw Debug policy.

**Independent evidence:** Rust 1.100.1 fixture with the actual
Plaintext/Reference and nested plan credential shapes, synthetic
unique database and admin markers. The derived compact and pretty
Debug both expose both markers, while the explicit variant
allowlist omits both and retains a non-secret reference locator.
The fixture and pinned Clippy with warnings denied passed: ordinary
Clippy does not diagnose the observed raw derived output, which
is why this platform owner rule adds separate evidence. No actual
credentials, installer execution or logging sink were accessed.

**Verification:** four targeted secret Debug hygiene tests including
the existing acknowledgement/policy controls, 35 security CLI tests,
one independent compact/pretty fixture (40 distinct tests), scoped
strict Clippy and formatter passed. Across 40 selected scopes at
this input, 4,701 Rust files, all 1,779 prior complete findings
preserved, exactly one new installer enum review candidate and
zero AST parse failures. Security coverage JSON identical
(56 executable IDs). Documentation and strict new-hygiene delta
passed. No owner source, dependency pins, CI triggers or gate
change; full package/runtime tests remain with the maintainer.
D07.5 remains open for additional demonstrated owner contracts;
D08 remains conditional on managed Rust CodeQL.

### D07.5: Auth client request and cookie response Debug — 2026-12-25

Input main `524d43b73b8add619e6683da6e66edcc9e479e1f`.
The canonical Auth admin Leptos-free form owner prepares LoginRequest,
RegisterRequest, PasswordResetRequest and ChangePasswordRequest
for real login, register, reset and security UI/transport paths.
Its documented credential helpers trim identifiers/tokens but pass
passwords through unchanged. All four request types derive Debug
while carrying raw credential or identity fields, at core.rs lines
188, 195, 203 and 226. The Auth UI cookie adapter's
CookieSessionResponse (cookie_adapter.rs:21) derives Debug with
the access_token field used to construct the short-lived browser
session. The refresh token remains HttpOnly by owner contract.
The previous Doctor did not recognize these five source sites.
This is diagnostic exposure potential, not evidence of a reachable
client or server log containing real credentials.

Reuse `P-DEBUG-CONFIG-SECRET-REDACTION` at those explicit owner
files. Cover the same login/register/reset identity boundaries as
existing Auth GraphQL checks and exact token/password fields.
PasswordConfirmationInput and EmailChangeRequest currently do
not derive Debug; they are clean same-owner controls. Separately
check the existing redacted CreateUserInput.password,
IssuedUserInvite.token, ApiRequestContext.token, and the shared
AuthSession.token, preserving their intentionally visible
non-secret metadata. All use the existing source shape rules:
unconditional top-level type, raw field, derive or direct raw
custom Debug builder. Unrelated types, safe explicit redaction,
wrappers, and other paths remain excluded. No browser storage,
serialization, cookie policy or real transport change.

**Independent evidence:** Rust 1.100.1 compile-only and compact/
pretty Debug fixture with representative actual request and cookie
response shapes, unique synthetic password, old/new password and
access token markers. Derived output includes them; a direct
redacted formatter keeps the token absent. Fixture and Clippy
with warnings denied pass. Clippy does not independently identify
that derived diagnostic exposure; this owner check is complementary,
not a replacement for sensitive-data analysis. No real session,
login, account or logging sink was accessed.

**Verification:** five focused secret Debug hygiene tests, 36
security CLI tests and one independent fixture (42 distinct tests),
scoped strict Clippy and formatter passed. Across 41 selected
scopes at input main, 4,703 Rust files, all 1,780 previous
complete findings preserved and exactly five new Auth client
candidates, zero AST parse failures. Security coverage JSON
identical (56 executable IDs). Documentation and strict new-hygiene
delta passed. Owner source, dependencies, CI/gate policy unchanged.
Full package/runtime tests remain with the maintainer. D07.5 is
open for additional demonstrated owner contracts; D08 remains
conditional on managed Rust CodeQL.

### D07.5: core SIEM webhook Debug confidentiality — 2026-12-25

Input main `ca26fb6871542827d91376999857c94e6d017fab`.
Core's SIEM webhook configuration derives Debug at
`crates/libs/rustok-core/src/security/audit.rs:44`. Its destination
URL, optional Authorization value and additional static HTTP headers
(e.g. DD-API-KEY) are actual fields used by the webhook exporter to
construct its request. The outer SiemConfig and SecurityConfig also
derive Debug. The default disables SIEM; this review did not establish
active host wiring or a reachable log sink for the derived Debug
output. No real credential or endpoint was accessed.

Reuse `P-DEBUG-CONFIG-SECRET-REDACTION` at the exact SiemWebhookConfig
owner and its url, auth_header and extra_headers fields. Extend the
recognized raw collection shape to HashMap<String, String> only
for extra_headers (short and std-qualified paths), rather than all
HashMap fields. Derived Debug and direct raw custom formatter fields
are reported, but the enclosing types are not duplicate findings.
Existing configured-state/length controls, unrelated types and paths,
wrapped secrets, conditional declarations and other map types remain
excluded. No inference about arbitrary header propagation, wire
serialization, network redirects or generalized secret taint.

**Independent evidence:** Rust 1.100.1 synthetic representative
configuration reproduces the three independent URL/auth/header markers
in compact and pretty nested and direct Debug output; explicit
configured-state and header-count formatting excludes every marker.
The isolated fixture passes rustc and Clippy with warnings denied;
Clippy alone emits no diagnostic for this derived exposure. No
requests were sent.

**Verification:** six targeted secret Debug hygiene tests, 37 security
CLI tests and the independent fixture (44 distinct tests) pass.
Scoped strict Clippy and formatting pass. Across 42 selected owner
scopes, 4,772 Rust files, all 1,793 previous complete findings are
preserved; exactly one new SIEM candidate, zero AST parse failures.
Security coverage JSON is unchanged (56 executable IDs). Strict
new-hygiene delta and documentation verification pass. No owner
runtime code, dependency or gate changes. Full package/runtime tests
remain with the maintainer; D07.5 remains open for demonstrated
remaining gaps, and D08 is conditional on managed Rust CodeQL evidence.

### D07.7: host deployment YAML byte admission — 2026-12-25

Input main `317b3e1da941a28a213764c0b91acaeac62ac389`.
The canonical configuration reference defines deployment YAML as
`{RUSTOK_CONFIG_DIR}/{environment}.yaml`. The executable host and offline
relay configuration entry points call load_config. In
`apps/server/src/host.rs:1650`, the selected YAML file is consumed using
Tokio read_to_string before parse_host_config. The schema denies unknown
fields and the parser deliberately suppresses secret-bearing diagnostics,
but this is after the file is materialized. Unlike this read, the same
owner's read_jwt_keyring_file uses a maximum-plus-one byte reader and
rejects oversized contents; it remains a clean comparison control.
The configuration directory is operator-selected; no tenant-controlled
path, deployed oversized file or YAML exploit is inferred.

Reuse `P-RUST-FULL-STREAM-BUFFER` for the exact async load_config
owner's adjacent immutable path, direct awaited read with mapped error
propagation, and raw/path parser arguments. Do not infer arbitrary
Tokio reads, unresolved helpers or alternate paths. Conditional/generic
functions, competing Tokio imports (including grouped self/aliases),
local item shadows and bounded helpers remain excluded. Generalize
the existing bounded import-shadow detection to the selected root;
preserve previous std behavior. No owner runtime change, new rule ID,
global size threshold or general flow engine. Review an owner-approved
actual byte limit before parsing; retain UTF-8 and existing fail-closed,
secret-redacted parsing behavior.

**Independent evidence:** separate fixture with Tokio 1.54.1 (the
workspace version) and Rust 1.100.1 shows the real whole-file helper
retains oversized synthetic YAML, while a maximum-plus-one reader
accepts exactly the cap, rejects cap+1, missing file and invalid
UTF-8 before interpretation. The fixture and strict Clippy pass;
Clippy alone emits no resource-bound diagnostic. No real host
configuration, credentials or network endpoints were accessed.
The fixture tests byte admission, not the host's complete parser.

**Verification:** 54 distinct targeted tests (host and credential
hygiene, blocking helper regression, security CLI and independent
Tokio fixture); strict Clippy/formatting pass. Across 42 owner
scopes, 4,772 Rust files, all 1,794 previous complete findings
preserved plus exactly one new host YAML candidate, no AST parse
failures. Security coverage JSON unchanged (56 executable IDs).
Documentation and strict new-hygiene delta pass. Full package/runtime
tests remain with maintainer. D07.7 remains open for demonstrated
owner gaps and D08 remains conditional on managed Rust CodeQL.

### D07.7: server composition and package manifest byte admission — 2026-12-25

Input main `7a4f43f741d76810b9cc7538a3fce56e3b99c0d2`.
The canonical modules manifest contract distinguishes the composition
root `modules.toml` and package-owned `rustok-module.toml`.
The server's ManifestManager loads these files for actual startup,
installer/registry operations, static settings and package version
assertions. Local per-package loaders also compute co-requisites,
UI surface flags and merge the authoritative package metadata; they
are not independent sources of module identity. Six direct whole-file
reads lack visible enforced byte admission: manifest/mod.rs:45,66,81
(sync package/composition and async composition), corequisites.rs:100,
validation.rs:859,933 (UI and required/optional package metadata).
The final reader's Result match handles missing files distinctly
from other errors; that does not cap bytes already materialized.
The CLI packaging path has explicit metadata preflights but that
is a distinct owner and does not prove enforced read bounds.

Reuse `P-RUST-FULL-STREAM-BUFFER` for these exact server manifest
owners, not general TOML parsing. Require the recognized path
binding, qualified std/Tokio direct read with mapped propagation
or direct Result match forwarding its own Ok(raw) value, and adjacent
same-raw parser. Admit only the canonical manager contract reexports
(plans, types, validation) and validation's sibling types import,
after confirming those modules do not export competing std, tokio,
toml or rustok_manifest roots. Other wildcard imports, root/local
shadows, conditional/generic declarations, unrelated owners,
different paths/values and bounded readers remain excluded.
Reuse existing syntax and bounded import checks; one explicit
read-shape enum avoids ambiguous boolean mode combinations.
Do not infer tenant-selected paths, current oversized files or
a TOML parser vulnerability. Owner remediation should preserve
package authority, required/optional NotFound distinctions,
UTF-8 and an owner-approved actual byte limit before interpretation.

**Independent evidence:** isolated Rust 1.100.1 fixture with Tokio
1.54.1 and TOML 1.2.3 (workspace versions) verifies that both standard
and Tokio whole-file helpers read a valid synthetic manifest exceeding
a 4 KiB illustrative cap (comment padding still parses). Maximum-plus-one
reads accept exactly the cap, reject cap+1 and invalid UTF-8, and
preserve NotFound. Fixture and strict Clippy pass; Clippy alone
does not identify the missing admission contract. No real manifest,
runtime package, network request or secret was used by the fixture.

**Verification:** 52 distinct targeted tests (manifest, earlier
credential/host hygiene, security CLI and independent fixture);
strict Clippy/formatting pass. Across 42 owner scopes, 4,772 Rust
files, all 1,795 previous complete findings preserved with exactly
six new manifest candidates and zero AST parse failures. Security
coverage JSON unchanged (56 executable IDs). Documentation and
strict new-hygiene delta pass. Owner runtime sources, dependencies
and gate policy are unchanged. Full package/runtime tests remain
with maintainer. D07.7 remains open for demonstrated owner gaps;
D08 remains conditional on managed Rust CodeQL evidence.

### D07.7: FileType preflight before Pages retained packet reads — 2026-12-25

Input main `fa63e7d2c944e18d45f1666f86461209733e1541`.
The Pages provider-health authority loads a retained owner-acceptance
packet from an operator-selected path when its current snapshot is
requested. In `crates/modules/rustok-pages/src/provider_health_binding.rs:251`
the existing two-MiB metadata preflight checks
`!metadata.file_type().is_file()`, symlink, nonempty and maximum
length, then uses fs::read. Its actual-length guard follows materialization.
This is a review candidate for file growth or replacement between
preflight and read, not evidence of a tenant-controlled file or a
deployed oversized packet. File type and file length are independent
facts. The earlier rule already reports Modules CLI reads at
lib.rs:1351/1368 and worker TLS reads at worker-transport lib.rs:485;
do not duplicate them. The Installer base-distribution receipt reader
uses a maximum-plus-one take adapter and remains a clean control.

Extend only the existing P-RUST-FULL-STREAM-BUFFER metadata predicate:
the same visible metadata binding's negated, argument-free
file_type().is_file() is admitted as a type guard (not an upper
size bound). Preserve the adjacent returning upper-limit requirement,
known standard/Tokio filesystem paths/imports, bounded predicate
walk and other existing exclusions. A different metadata binding,
unknown method/guard, alternate input path, no size guard or bounded
take/helper is not a match. No new rule ID, arbitrary data flow,
path attack assertion or owner runtime modification.

**Independent evidence:** Rust 1.100.1 synthetic regular-file fixture
checks a 4 KiB illustrative metadata limit, then deterministically
appends bytes before the whole-file helper. The returned Vec holds
12 KiB before the late length test; take(cap+1) reads only 4,097 bytes
for oversized-input rejection. Clippy with warnings denied and the
fixture test pass; Clippy emits no diagnostic for this contract.
No real packet, credentials, server or endpoint was accessed.

**Verification:** 46 distinct targeted tests (five metadata/HTTP
preflight hygiene, 40 security CLI, one independent fixture).
Strict Clippy and formatting pass. At input main across 42 owner
scopes, 4,772 Rust files, all 1,801 previous complete findings
preserved, exactly one new Pages candidate at line 251 and no
AST parse failures. Security coverage JSON unchanged (56 executable
IDs). Documentation and strict new-hygiene delta passed. Full
package/runtime tests remain with maintainer. D07.7 remains open
for demonstrated gaps; D08 is conditional on managed Rust CodeQL.

### D07.8: adjacent AI assignment Result join — 2026-12-25

Input main `913d4140a2e34dae5ab6d681da71dd975ba21911`.
The authorized AI assignment query (graphql/query.rs:66–95) selects
one of two database-backed AiManagementService calls based on the
optional principal: list_agent_model_assignments for a specified
principal or list_tenant_agent_model_assignments for the tenant catalog.
Both return AiResult<Vec<AiAgentModelAssignmentRecord>> and map
database failures via db_err to AiError::Runtime(raw Display).
The joined immutable assignments Result is immediately consumed
by the returned GraphQL collection; at line 90 the mapper forwards
error.to_string() to async_graphql::Error::new. Authorization does
not itself redact an internal diagnostic. The previous selector
recognized the direct service calls, but not this result join.
Other agent catalog calls construct static owner descriptors and
return validation errors; no database-backed error flow was shown
there, so they remain outside this extension.

Reuse P-RUST-GRAPHQL-INTERNAL-ERROR-DISCLOSURE, restricted to the
canonical AiQuery resolver and existing recognized GraphQL context.
Admit the two direct value-producing Some/None assignment-list
branches, with the principal binding and reviewed service arities;
the immutable joined value must be used in the immediately next
returned Ok success-collection chain and its raw error mapper.
Do not follow arbitrary local aliases, other match arms or deferred
bodies, unknown services, interposed work, rebinding, transformed
errors, static public messages or typed policy error codes.
Reuse the existing service and sink evidence; no general
interprocedural or control-flow engine or authorization assertion.

**Independent evidence:** thiserror 2.0.21 (workspace version),
Rust 1.100.1 fixture reproduces the raw Runtime display with separate
synthetic database markers in the specific/tenant branches and
shows a bounded static message omits both. The fixture and strict
Clippy pass, without a lint for this error-message contract.
The prior documented async-graphql 7.2.1 sink replay establishes
that its error constructor preserves the supplied message. No real
database, GraphQL endpoint, account or secret was accessed.

**Verification:** eight GraphQL-focused hygiene tests, 41 security
CLI tests and the independent fixture (50 distinct tests) passed.
Scoped strict Clippy and formatter pass. Across 42 selected
owner scopes, 4,772 Rust files, all 1,802 previous complete
findings preserved, exactly one new AI assignment candidate and
zero AST parse failures. Security coverage JSON unchanged (56
executable IDs). Documentation and strict new-hygiene delta pass.
No runtime owner changes, dependency changes or new gate.
Full package/runtime testing remains with the maintainer.
D07.8 remains open for evidenced remaining gaps; D08 is conditional
on managed Rust CodeQL evidence.

### D07.8: Newsletter GraphQL owner-local error-message boundary — 2026-12-25

Input main `b55fcf3e365d7b1b3aca2cd8066e5c664dc1472b`.
Newsletter's owner contract explicitly requires owner-safe GraphQL
error mapping. The public subscribe/confirm/unsubscribe operations
derive tenant identity from the host; the administrative queries and
mutations require tenant-scoped permissions. Neither admission
mechanism redacts errors. Both SubscriberService and CampaignService
operate on the typed runtime's database and return NewsletterResult;
NewsletterError::Database retains its wrapped SeaORM DbErr Display.
Thirteen current whole-error projections at graphql/query.rs:36,69,100,131
and graphql/mutation.rs:30,77,104,130,153,180,211,237,263 pass the raw
message to Error::new. This includes the public subscribe/unsubscribe
paths. The confirmation resolver instead retains only the static
InvalidConfirmation message and uses a fixed fallback for other
failures, and the campaign command port maps database failure to
a bounded unavailable message. They are deliberate negative controls.
The general port error adapter and unrelated owner flows are not
classified here; no exposed live database diagnostic is claimed.

Reuse P-RUST-GRAPHQL-INTERNAL-ERROR-DISCLOSURE at the exact
NewsletterQuery/NewsletterMutation GraphQL owner roots. Require the
typed Context and NewsletterGraphqlRuntimeData Arc, its database
clone in an immutable local service constructor, and immediately
adjacent awaited reviewed NewsletterResult method/arity and direct
raw mapper. The canonical async-graphql prelude and local DTO glob
are admitted after checking the actual DTO owner exports no
competing selected roots. Unknown globs/imports, local/runtime
shadowing, intervening statements, unknown services, transformed
or static public messages and deferred calls are excluded. Reuse
the common GraphQL finding/evidence and deduplicate by line with a
bounded ordered set. No generic type resolution or data-flow engine.

**Independent evidence:** Rust 1.100.1 with thiserror 2.0.21
(workspace version) synthetic backing-error Display fixture reproduces
the raw database marker; the confirmation mapping excludes it while
retaining the intended static invalid-confirmation message. Both
fixture and strict Clippy pass; no real SeaORM connection, database
diagnostic or GraphQL endpoint was accessed. Prior async-graphql
7.2.1 sink evidence establishes that its message constructor does
not redact the supplied string. The synthetic backing type does not
claim to exercise a real database driver.

**Verification:** nine GraphQL-focused hygiene tests, 42 security
CLI tests and the independent fixture (52 distinct tests) passed.
Scoped strict Clippy and formatting pass. Across 43 owner scopes
(adding Newsletter's 29 files), 4,801 Rust files, all 1,809 previous
complete findings preserved and exactly 13 new Newsletter candidates
(4 query, 9 mutation), zero AST parse failures. Security coverage
JSON unchanged (56 executable IDs). Documentation and strict
new-hygiene delta pass. Owner code, dependencies and gate policy
unchanged. Full package/runtime tests remain with maintainer.
D07.8 remains open for evidenced gaps; D08 is conditional on
managed Rust CodeQL evidence.

### D07.8: Pages authoring service error-message boundaries — 2026-12-25

Input main `a561fe2e801610e933a0d3c6665b45d9aeddd02c`.
The Pages authoring resolvers authorize tenant-scoped read/update
or manage operations, but the following direct projections bypass
a bounded public error message: scenario-baseline query/mutation
lines 192,215,236,243,284,308; site-symbol query lines 90,106;
layout-template query lines 141,179,195,323. Each reviewed method
returns PagesResult and performs actual database operations,
including baseline revision reads/writes, exact-locale symbol
and template reads and preview snapshot admission. PagesError::Database
retains DbErr in Display (with the separately handled publish
manifest DB error prefix). A success-value Result::map does not
redact the error. Navigation's two classified adapters are already
reported, and Pages' existing map_pages_error/starter_error adapters
already have their own source finding; do not duplicate those.
Unrelated JSON serialization or client validation messages and
other raw-looking owner projections are not classified merely by
name. No live backend error or exposure has been exercised.

Reuse P-RUST-GRAPHQL-INTERNAL-ERROR-DISCLOSURE at the exact three
Pages GraphQL files and the verified four authoring root names.
Require explicit service/context/database imports and a known
constructor from the typed GraphQL DatabaseConnection. For the
scenario owner require the immutable db binding and, for local
service calls, an immutable constructor binding before the
consumption. Admit the reviewed PagesResult methods and arities;
one direct success-only Result::map is permitted. Reject competing
imports, local shadows, deferred bodies, unknown constructors,
alternate db origins and transformed/static error messages.
Existing generic and owner-specific findings share the same source
rule and deduplicate by line. No general service/type resolution
or arbitrary receiver inference.

**Independent evidence:** representative thiserror 2.0.21 PagesError
fixture under Rust 1.100.1 demonstrates that Result::map followed by
raw Display preserves a synthetic backing database marker, while
variant-specific bounded public mapping removes it and preserves
success and validation behavior. Fixture and strict Clippy pass;
the fixture does not use a live SeaORM database. Prior actual
async-graphql 7.2.1 message-sink evidence remains applicable.
No real page contents, database diagnostic, credentials or
GraphQL endpoint were accessed.

**Verification:** ten GraphQL-focused hygiene tests, 43 security
CLI tests and one independent fixture (54 distinct tests) pass.
Strict Clippy/formatter pass. Across 43 selected owner scopes,
4,801 Rust files, all 1,822 previous complete findings preserved
and exactly 12 new Pages authoring candidates, no AST parse
failures. Security coverage JSON unchanged (56 executable IDs).
Documentation and strict new-hygiene delta pass. No owner runtime
changes, dependency or gate changes. Full tests remain with the
maintainer. D07.8 remains open for demonstrated remaining owner
gaps; D08 remains conditional on managed Rust CodeQL evidence.

### D07.8: Pages domain and public read error-message boundary — 2026-12-25

Input main `56095117ff977b90a3924a2b6f68345c457e5824`.
The same PagesError database-display contract now has eight
demonstrated unchecked projections in graphql/query.rs:179,321,403,
450,475,535,571,723. PageService methods get_with_locale_fallback,
get_by_slug_with_locale_fallback/get_public_by_slug_with_locale_fallback,
list, body_revision_history, site_symbol_usage, page_publish_schedule
and list_public_visible_with_locale_fallback all return PagesResult
and perform actual database reads. PageBuilderArtifactService's
load_public_bound_artifact_with_fallback begins and commits a
database transaction; its with_cache builder returns Self. The
page-by-ID match deliberately returns None for PageNotFound and
public Forbidden. Those concealment branches must remain intact;
only the unqualified Err binding carrying a raw message is
selected. The slug reader joins two direct PagesResult reads
before mapping the raw error; a public-channel selection is not
a message-redaction mechanism. No tenant bypass or actual live
backend exposure was exercised.

Extend the existing Pages service selector and reuse
P-RUST-GRAPHQL-INTERNAL-ERROR-DISCLOSURE. Admit only the exact
PagesQuery root, the typed DatabaseConnection/TransactionalEventBus
context origins, the same typed public-list helper parameters,
the recognized immutable local service or direct constructor,
and the canonical published_landing helper's typed artifact cache
builder. Review the known service methods/arities, one success
Result::map, direct case-specific slug conditional with the
public_channel_slug(ctx) binding, and raw Err catch-all. No
general cross-function flow, type-resolution or branch engine.
The canonical sibling DTO glob is admitted only for this read
owner; it exports no competing selected roots. Reject alternate
db/bus, imports, receiver, branch, service aliases, shadowed
bindings, transformed or bounded errors and deferred closure
bodies. Preserve the existing authoring and typed error-adapter
findings, and avoid duplicating calls to map_pages_error.

**Independent evidence:** representative thiserror 2.0.21 fixture
on Rust 1.100.1 demonstrates that the two raw slug branches and
unqualified PagesError database catch-all preserve distinct
synthetic diagnostic markers. Variant-specific bounded message
mapping removes the marker while preserving None for deliberate
PageNotFound/public Forbidden and a distinct non-public Forbidden
error. Fixture and strict Clippy pass. Prior actual async-graphql
7.2.1 message-sink replay establishes the unchanged constructor
behavior. No real page, database driver, tenant or network endpoint
was accessed by the fixture.

**Verification:** 11 GraphQL-focused hygiene tests, 44 security
CLI tests and the independent fixture (56 distinct tests) pass.
Strict Clippy/fmt pass. Across 43 owner scopes, 4,801 Rust files,
all 1,834 previous complete findings preserved and exactly eight
new Pages query candidates at the verified locations; zero AST
parse failures. Security coverage JSON unchanged (56 executable
IDs). Documentation and strict new-hygiene delta pass. Owner
implementation, dependencies and gate policy unchanged. Full
package/runtime tests remain with the maintainer. D07.8 remains
open for demonstrated residual gaps; D08 is conditional on
managed Rust CodeQL evidence.

### D07.8: Search admin native SSR whole core error — 2026-12-25

Input main `cc1854b10bb479b109a07f527915ca9eec53a6a8`.
Search's GraphQL map_search_module_error separately classifies
validation, not-found, forbidden and authentication failures and
uses the fixed SEARCH_INTERNAL_ERROR_MESSAGE for Database,
Serialization, Cache, Scripting, Internal and External.
The selected native SSR admin adapter instead defines
map_core_error(rustok_core::Error) at
`crates/modules/rustok-search/admin/src/transport/native_server_adapter.rs:1530`
as ServerFnError::new(error.to_string()). Core Error::Database
retains DbErr Display. Actual default HTTP server endpoints for
bootstrap, preview, lagging documents and analytics propagate
typed rustok_core::Result database-backed diagnostics/dictionary/
analytics reads through this mapper with ? at lines 348,415,547,627.
The response is not merely an intermediate local or discarded
diagnostic; a failed read exits the SSR branch. One mapper finding
is sufficient regardless of the number of its callers. The
unconnected split support.rs copy is not treated as a deployed
endpoint. The GraphQL sibling's fixed internal message is a
clean control. No actual leaked data or unauthenticated
reachability is claimed.

Reuse P-RUST-HTTP-INTERNAL-ERROR-DISCLOSURE. Restrict whole-error
mapping to this exact Search admin owner, its unique typed
map_core_error and default server endpoint contract. Require the
visible SSR branch and immediate ? propagation through the
reviewed qualified Search owner read methods and arities.
The file's explicit SSR mapping module path and DTO conversion
glob are admitted only at that owner; its exports were checked
for competing error/macro/owner names. Noncompeting explicit
local context imports are allowed. Unknown service, owner
roots, unreturned results, deferred bodies, shadowed bindings,
custom codecs and bounded public messages remain excluded.
Existing typed variant mapper and returned-tail checks remain
unchanged; the whole-error evidence is separately tagged within
the same rule, not a new transport or general flow analyzer.

**Independent evidence:** thiserror 2.0.21 and Rust 1.100.1
synthetic CoreError with a backing DB diagnostic demonstrates
that immediate map_err(mapper)? returns the diagnostic string
before the success projection. Variant-specific mapping removes
the synthetic marker while preserving validation and success.
Fixture and strict Clippy pass. The earlier locked server_fn
0.8.13/Axum response fixture demonstrated the default encoder
preserves such a supplied ServerFnError message in the HTTP 500
body. The new fixture uses synthetic backing errors and no
real driver, server, account or endpoint.

**Verification:** two targeted source hygiene tests, 45 security
CLI tests and the independent fixture (48 distinct tests) pass.
Scoped strict Clippy and formatting pass. Across 44 selected owner
scopes (including Search's 113 files), 4,914 Rust files, all 1,880
previous complete findings preserved with exactly one Search
admin mapper candidate and no AST parse failures. Security coverage
JSON unchanged (56 executable IDs). Documentation and strict
new-hygiene delta pass. Owner runtime code, dependencies and
default gate unchanged. Full package/runtime tests remain with
maintainer. D07.8 remains open for evidenced gaps, and D08
conditional on managed Rust CodeQL evidence.

### D07.8: Search settings and storefront SSR raw errors — 2026-12-25

Input main `f1f78aacd42ed2e7839a215b2e30dcb4ea200e26`.
The Search admin default server endpoints directly propagate
`rustok_search::SearchSettingsService::load_effective(...).await
.map_err(ServerFnError::new)?` at native_server_adapter.rs:340,419,495.
The reviewed service returns `Result<SearchSettingsRecord, DbErr>`
and forwards failures from SeaORM's tenant and global row reads
with ?. The locked server_fn 0.8.13 crate (checksum matched
Cargo.lock) implements new(msg: impl ToString) as
ServerError(msg.to_string()). The locked SeaORM 2.0.4 source
(checksum matched Cargo.lock) formats DbErr::Query, Exec and Conn
with their retained backing diagnostic. Thus a DB failure can
escape as a raw server-function error without a file-local mapper.

The storefront native adapter's server_error(impl std::fmt::Display)
at line 753 returns ServerFnError::new(error.to_string()).
The default storefront-search endpoint at line 219 propagates
the qualified execute_audience_eligible_search result via this
mapper. That owner returns CoreResult<SearchResult> and forwards
the actual scoped search execution errors (including database
errors) with ?. The earlier locked server_fn/Axum response fixture
established that the default encoder retains the supplied message
in the HTTP 500 body. No deployed leaked response or authorization
bypass is claimed. The generic mapper also handles validation:
only its evidenced owner-result path is admitted, not every caller.

Reuse P-RUST-HTTP-INTERNAL-ERROR-DISCLOSURE and the existing
explicit SSR block/immediate propagation scanner. Select only
the reviewed admin settings call/arity and canonical constructor,
or the exact storefront Display mapper with the qualified
five-argument audience search proof. Report direct calls as
individual sites and the shared mapper once. No inference about
unqualified imports, arbitrary Display errors, extractor errors,
validation, deferred or discarded results, shadowed bindings,
unknown globs, other owners, or custom encoders. Existing rule
IDs, severity, security projection and default gate are unchanged.

**Verification:** four focused source hygiene tests and 46
security CLI tests pass (50 targeted tests). Strict scoped Clippy
and formatting pass. On 44 owner scopes, 4,914 Rust files, all
1,881 previous findings retained, exactly four new Search
candidates, no AST parse failures. Security coverage JSON is
unchanged (56 IDs). Documentation and strict new-hygiene delta
pass. No owner runtime code/dependencies changed. Full workspace
and runtime tests remain with maintainer. D07.8 remains evidence-led;
D08 remains conditional on managed Rust CodeQL evidence.

### D07.8: AI admin native SSR whole management errors — 2026-12-25

Input main `4a12ba672e87479e410da30431b4e17bcd811422` (including concurrent build-worker changes).
At `crates/modules/rustok-ai/admin/src/transport/native_server_adapter.rs:1787`,
the unique server_error(error: impl std::fmt::Display) forwards
ServerFnError::new(error.to_string()). The session endpoint has a
direct qualified `AiManagementService::chat_session_detail` result
and immediate .await.map_err(server_error)? at line 665.
The owner returns AiResult<Option<AiChatSessionDetail>>; its first
tenant-scoped SeaORM lookup explicitly forwards db_err, which
constructs AiError::Runtime(error.to_string()). Provider creation,
update/deactivation and agent-assignment endpoints also propagate
reviewed AiResult calls. One shared mapper finding is appropriate,
not a finding per caller. Permission and tenant checks are present;
this is a potential disclosure to a receiving client, not a claim
of unauthorized access or observed deployed leakage.

The AI endpoints specify the canonical
`rustok_auth_ui::ui::leptos::AuthorizedBrowserClient`.
Its owner is BrowserAuthClient<true>, adds session and tenant request
metadata and delegates to BrowserClient with the standard response
wire type. The locked server_fn_macro 0.8.12 archive checksum
matched Cargo.lock; its generated ServerFn impl selects Client
separately from Server, Protocol and Error, and its default HTTP
protocol uses PostUrl/Json absent explicit overrides. The previously
verified locked server_fn 0.8.13 constructor and HTTP encoder retain
the supplied diagnostic. Thus the exact client option is not a
server response redaction boundary. Do not infer this for arbitrary
clients, input/output codec or protocol overrides.

Reuse P-RUST-HTTP-INTERNAL-ERROR-DISCLOSURE. Admit only the exact AI
native owner, unique raw Display mapper, visible default HTTP
endpoint (optionally with the exact reviewed client type) and
immediate qualified AiManagementService propagation through the
reviewed AiResult method/arity table. Move the existing AI method
arity table into the shared transport-error helper to keep GraphQL
and SSR synchronized without repeating owner signatures. Exclude
unknown owners, custom codecs/clients, competing imports and local
items, deferred/unpropagated results, fixed messages and arbitrary
generic mapper callers (including static catalog validation). The
previous Search and GraphQL selectors remain intact.

**Verification:** seven focused AI/Search source tests and 47
security CLI tests passed (54 targeted tests). Strict scoped Clippy,
formatting, documentation, remediation gate and strict new-hygiene
delta pass. Baseline refreshed for concurrent worker changes; on
44 owner scopes, 4,914 Rust files, all 1,885 previous findings
preserved with exactly one new AI mapper candidate; no AST parse
failures. Security coverage JSON unchanged (56 executable IDs).
No owner runtime changes, new dependencies or gate changes.
Full workspace/runtime tests remain with maintainer; D07.8 remains
evidence-led, D08 conditional on managed Rust CodeQL evidence.

### D07.8: Region native SSR database error propagation — 2026-12-25

Input main `a11dbfe02c0e0222bba1eb1f4635653f2aceeaa4`.
The Region admin native adapter directly propagates results from
RegionService::list_regions, create_region and update_region
via .await.map_err(ServerFnError::new)? (lines 310,420,492).
Each endpoint constructs its imported owner RegionService with
the host database. The list endpoint then projects successful
rows through into_iter/map(map_region_list_item)/collect. The
file-local load_region_detail helper at line 232 takes an explicit
&rustok_region::RegionService and propagates get_region via the
same constructor; the detail/create/update endpoints directly
return its awaited result. All four owner methods return
RegionResult and perform database reads or writes with ?.
RegionError::Database is transparent over DbErr, and the locked
server_fn constructor preserves the supplied Display text. The
Region read-port sibling explicitly classifies Database into a
fixed unavailable message; it is a clean control.

Reuse P-RUST-HTTP-INTERNAL-ERROR-DISCLOSURE. At this exact native
owner only, require the canonical owner import, immutable unique
local service constructor, visible SSR block, reviewed method and
arity plus immediate propagation to the standard ServerFnError
constructor. Recognize the exact successful list projection.
Review the shared detail helper only if its typed service parameter
is unshadowed and an admitted endpoint directly returns the helper
with that service. Deduplicate the helper, exclude unrelated
services, arbitrary chains, custom encoders, deferred or discarded
results and safe public messages. No general type resolution or
call graph is inferred. Forum's Database and Internal Display
variants intentionally emit static bounded public text, so
similarly named Forum storefront mappers are not added. MCP
persistence's conventional InternalServerError read path is also
bounded; generic MCP mapper names alone are not evidence.

**Verification:** one focused source hygiene test (positive,
shadowing, wrong owner/arity, uncalled helper, bounded mapping and
custom codec controls) and 48 security CLI tests passed (49 targeted
tests). Strict scoped Clippy, formatting, documentation, remediation
gate and strict new-hygiene delta pass. Expanded corpus with Region
(69 files, 13 prior findings) covers 45 owner scopes, 4,983 Rust
files; all 1,899 previous findings preserved plus four Region
candidates, zero AST parse failures. Security coverage JSON
unchanged (56 IDs). Owner code, dependencies and default gates
unchanged. Full workspace/runtime tests remain with maintainer.
D07.8 remains evidence-led; D08 conditional on Rust CodeQL evidence.

### D07.8: Brand native SSR raw error closures — 2026-12-25

Input main `947c9260ac5fae03c9a3f9572bc1a2fcc26b762b`.
The Brand admin native adapter at lines 89,146,257,301,326
propagates list_brands, get_brand, create_brand, update_brand and
delete_brand using .await.map_err(|e| ServerFnError::new(e.to_string()))?.
The read endpoints construct the imported BrandService; command
arms use the documented with_logo_provider and with_event_bus chain.
The explicit canonical BrandPort trait is implemented for BrandService
with BrandResult signatures, delegating to the owner methods. Those
methods forward database read/write failures with ?. BrandError::Database
formats the backing DbErr; the previously verified locked server_fn
constructor and default HTTP encoder retain the supplied message.
The public Brand port classifies Database and Outbox failures into
fixed unavailable messages, unlike this native adapter.

Reuse P-RUST-HTTP-INTERNAL-ERROR-DISCLOSURE. Factor the Region
local-service selector's immutable constructor/import and direct
propagation checks into a shared local_service module rather than
duplicate the proof. Brand admits only its exact owner file, canonical
BrandService plus BrandPort imports, known explicit context/DTO imports,
unique immutable local service and the reviewed basic constructor or
type-preserving logo/event-bus builder chain. Require the exact
BrandResult call/arity and a direct raw closure bound to the mapped
error. Review command calls only in the visible returned unguarded
Create/Update/Delete match arms, with corresponding method/arity.
Unknown traits/owners/builders, other branches or deferred bodies,
unpropagated results, custom codecs and safe message mappings are
excluded. No general call graph or arbitrary type inference.

**Verification:** two focused source hygiene tests (including Region
regression) and 49 security CLI tests passed (51 targeted tests).
Strict scoped Clippy, formatting, documentation, remediation gate
and strict new-hygiene delta pass. Expanded corpus with Brand
(39 files, 8 prior findings): 46 owner scopes, 5,022 Rust files,
all 1,911 previous findings preserved plus five Brand candidates,
zero AST parse failures. Security coverage JSON unchanged (56 IDs).
No owner runtime code, dependencies, or gate changes. Full
workspace/runtime tests remain with maintainer. D07.8 evidence-led;
D08 conditional on managed Rust CodeQL evidence.

### D07.8: Public Pages native route-decision raw errors — 2026-12-25

Input main `2a19031f52e38b9f1a3b0dedc4b9efcd0797ee43`.
The default public route-decision server function in
`crates/modules/rustok-pages/storefront/src/transport/host_route_adapter.rs`
has four distinct raw internal-error paths:

- Line 97: the selected fallback branch calls the owner
  TenantService::get_tenant_by_slug returning TenantResult. Its
  tenant metadata lookup forwards DbErr via ?, and TenantError::Database
  formats that backing diagnostic. The SSR branch propagates through
  ServerFnError::new.
- Line 171: PageRouteService::resolve returns PagesResult after a
  database snapshot and route lookup; its remaining unguarded Err(error)
  explicitly returns Err(ServerFnError::new(error.to_string())).
- Line 201: PageService::get_with_locale_fallback returns PagesResult
  after the same class of database snapshot/read; its remaining
  unguarded Err(error) similarly returns raw Display.
- Line 225: PageBuilderArtifactService::has_public_bound_artifact_with_fallback
  returns PagesResult after transaction/binding reads and propagates
  through a raw map_err closure with ?. PagesError::Database retains
  DbErr and Core retains the wrapped internal diagnostic.

Earlier fixed not-found/conflict route handling, PageNotFound and
Forbidden concealment, and the bounded module/channel messages
remain intentionally excluded. No bypass or observed deployed
secret disclosure is claimed; the verified default ServerFnError
HTTP encoder retains the supplied text.

Reuse P-RUST-HTTP-INTERNAL-ERROR-DISCLOSURE. Exact public Pages host
route owner only: require the canonical explicit imported services,
unambiguous roots and noncompeting bindings, unique immutable route
service constructor, reviewed inline constructor/method arities,
and the actual fallback/locale-loop statement shape. Admit the raw
unguarded Err(binding) arm only when it visibly returns the
canonical Err(ServerFnError::new(raw)) at the endpoint boundary.
Other calls require immediate ? propagation. Exclude guarded arms,
other owner roots, custom codec, shadowed or deferred bodies,
unmodeled loops and bounded messages. Share the existing raw closure
and awaited method helpers with Region/Brand. A match-only route
fixture exposed the previous map_err-only source prefilter; admit
this exact owner/function even without map_err, without widening
source traversal to arbitrary files.

**Verification:** three focused source tests (Pages, Region and
Brand) and 50 security CLI tests passed (53 targeted tests). Strict
scoped Clippy, formatting, documentation, remediation gate and strict
new-hygiene delta pass. Across 46 owner scopes, 5,022 Rust files,
all 1,916 previous findings retained plus four public Pages route
candidates; no AST parse failures. Security coverage JSON unchanged
(56 IDs). No owner runtime code, dependencies or gate changes.
Full workspace/runtime tests remain with maintainer. D07.8 remains
evidence-led; D08 conditional on managed Rust CodeQL evidence.

### D07.8: Public Profiles native presentation errors — 2026-12-25

Input main `e08adec4606de3e0bf73dd14ed0bf0a726b4a2bf`.
The public `profiles/storefront/profile` default SSR endpoint at
`crates/modules/rustok-profiles/storefront/src/transport/native_server_adapter.rs:451`
explicitly returns the remaining raw Err(error) via
ServerFnError::new(error.to_string()). The owner call is the
imported ProfilePresentationService::for_audience(db, audience)
followed by its type-preserving with_social_graph_runtime and
with_taxonomy_runtime methods, then the four-argument
get_profile_by_handle. Its ProfileResult<ProfileRecord> includes
the actual tenant/handle SeaORM lookup's DbErr forwarded by ?.
ProfileError::Database is transparent. The previously verified
default server-function constructor/HTTP encoder preserves Display.
The same endpoint deliberately returns no profile for
ProfileByHandleNotFound, including privacy denial concealed in
the owner. This is a clean control, not an authorization finding.
The authenticated wrapper delegates to the same endpoint; report
the shared source once. No deployed disclosure is claimed.

Reuse P-RUST-HTTP-INTERNAL-ERROR-DISCLOSURE and extract the prior
Pages returned-error match proof into the shared local-service
helper. Require the exact Profiles storefront file/function,
canonical owner import, unambiguous bindings, reviewed constructor,
builder chain and method arity; only visible direct SSR match
statements with unguarded explicit endpoint return are admitted.
Preserve absent/hidden-profile behavior and fixed public messages.
Reject other owners/builders, uncertain roots, guarded fallback,
deferred or local unreturned errors, custom codec. The match-only
source prefilter recognizes this exact owner too. The separately
observed GraphQL query/mutation map_profile_error adapters have a
different grouped classification/aliased Display shape; their
owner-specific review remains a follow-up, not claimed complete.

**Verification:** two focused source tests (Profiles and Pages
regression), 51 security CLI tests (53 targeted tests) pass.
Strict scoped Clippy, formatting, docs, remediation gate and strict
new-hygiene delta pass. Baseline freshly rebuilt from current main.
Across 46 owner scopes, 5,022 Rust files, all 1,920 previous
findings preserved plus one Profiles candidate, no AST parse
failures. Security coverage JSON unchanged (56 IDs).
Owner runtime code, dependencies and gates unchanged.
Full workspace/runtime tests remain with maintainer. D07.8 remains
evidence-led; D08 conditional on managed Rust CodeQL evidence.

### D07.8: Profiles classified GraphQL database error alias — 2026-12-25

Input main `1e22d110e8a45c6761c584ddc9a11382cdcb0ef7`.
The canonical Profiles query and mutation `map_profile_error`
adapters at `src/graphql/query.rs:211` and `src/graphql/mutation.rs:346`
both accept ProfileError, first materialize `let message = error.to_string()`,
then match the same error. The unguarded grouped internal arm explicitly
includes ProfileError::Database(_) and passes &message to
`<FieldError as GraphQLError>::internal_error`. ProfileError::Database
is transparent over DbErr. The actual rustok_api GraphQLError implementation
constructs FieldError::new(message) and sets INTERNAL_ERROR, without
redacting that message.

The query's profile_by_handle, me_profile and summary owner reads
return ProfileResult through this adapter; explicit absence/privacy
concealment remains separate. The mutation's observe_profile_write
has a real Future<Output = ProfileResult<ProfileRecord>> bound and
returns result.map_err(map_profile_error); the actual owner mutation
service calls (including upsert_profile_with_event) return that result.
Thus both adapters are live owner boundaries, not disconnected
arbitrary Display helpers. The native SSR path is already covered.
No unauthorized data access or deployed disclosure is claimed.

Reuse P-RUST-GRAPHQL-INTERNAL-ERROR-DISCLOSURE. At only these exact
Profiles query/mutation files, require canonical ProfileError,
FieldError and GraphQLError imports, the verified DTO glob when
present and no competing roots. Select the unique typed
map_profile_error with an immediately adjacent immutable whole-error
Display alias, same error in the direct match, explicit unguarded
Database(_) alternative (standalone or grouped) and canonical internal
sink consuming that alias. Preserve ordinary validation/absence arms,
fixed messages, transformed aliases, other owners, shadowing roots
and guarded patterns; no arbitrary error flow is inferred.

**Verification:** one focused source test (both exact owner paths,
standalone/grouped database alternatives and negative controls) and
52 security CLI tests pass (53 targeted tests). Strict scoped Clippy,
formatting, documentation, remediation gate and strict new-hygiene
delta pass. Across 46 owner scopes, 5,022 Rust files, all 1,921
previous findings preserved plus two Profiles GraphQL candidates;
no AST parse failures. Security coverage JSON unchanged (56 IDs).
No owner runtime code, dependencies or gate changes. Full package/
workspace/runtime tests remain with maintainer. D07.8 remains
evidence-led; D08 conditional on managed Rust CodeQL evidence.

### D07.8: Pages data and Navigation active-menu SSR — 2026-12-25

Input main `d85ddfe21d7bc620d09f66677b1187fac9656542`.
Two public storefront endpoints expose additional database-backed
owner diagnostic paths. The Pages data adapter
`crates/modules/rustok-pages/storefront/src/transport/native_server_adapter.rs`
propagates the TenantService fallback lookup (370), the PageService
public locale-fallback slug read (438), the cached public artifact
lookup inside the selected-page Some branch (459), and the public
visible list read (492) through .await.map_err(ServerFnError::new)?.
The three Pages methods return PagesResult and perform snapshot/DB
reads with ?, including the artifact binding transaction. The owner
Database wrapper retains DbErr. The artifact success-only map to
published_landing occurs after error propagation.

Navigation's `storefront/src/transport/native_server_adapter.rs`
propagates the same TenantService fallback at 64. At line 108 its
default endpoint tail matches the reviewed MenuBindingService::get_active
NavigationResult, returning Err(ServerFnError::new(error)) from the
remaining unguarded Err binding. The owner begins a DB snapshot,
reads the binding and menu, and propagates failures with ?; NavigationError
Database retains DbErr. TenantService::get_tenant_by_slug forwards DB
errors as previously verified. The pinned ServerFnError constructor
and HTTP encoder retain the supplied text, including without explicit
to_string. Explicit MenuNotFound and locale-not-found concealment,
bounded channel-admission messages, and request-only homepage
fallback behavior stay outside this review. No deployed leakage or
authorization bypass is claimed.

Reuse P-RUST-HTTP-INTERNAL-ERROR-DISCLOSURE. Factor the existing
Pages route canonical owner/import/local-binding and fallback lookup
proof into a shared bounded helper. At the exact two storefront
owners, require immediate propagation, reviewed method/arity and
type-preserving constructors/known cache chain. Admit the artifact
success projection solely inside the selected-page Some branch.
Navigation's direct returned tail match is distinguished from
an arbitrary match assigned to or discarded in a local. Preserve
the existing explicit-return match proof for Pages route/Profiles.
Reject unknown roots/builders, shadows, guarded or deferred code,
unmodeled branches, custom codecs and safe messages. Reviewed
Commerce query shims and the fixed Workflow/Translation/MCP
conventional internal projections are not treated as raw leakage.

**Verification:** three focused source tests (new two-owner fixture,
Pages route and Profiles regressions) and 53 security CLI tests passed
(56 targeted tests). Strict scoped Clippy, formatting, docs,
remediation gate and strict new-hygiene delta pass. Fresh baseline
on 46 owner scopes, 5,022 Rust files, all 1,923 previous findings
preserved with exactly six new candidates and no AST parse failures.
Security coverage JSON unchanged (56 IDs). No owner runtime code,
dependencies or default gates changed. Full workspace/runtime
tests remain with maintainer. D07.8 evidence-led; D08 conditional
on managed Rust CodeQL evidence.

### D07.5: SIEM webhook owner diagnostics — 2026-12-25

Input main `d24bb91651a93e0da106ffde718706b0ec9cb748`
(including concurrent build-worker changes).
The exact core security audit owner has four live diagnostic source
sites in `crates/libs/rustok-core/src/security/audit.rs`: startup
Webhook branch line 444 emits cfg.url with batch_size; send_batch
lines 123,130,138 emit self.config.url with event count for success,
non-success and request failure. The configuration accepts a plain
String destination plus authorization and static headers: the
destination may itself contain userinfo, signed parameters or API
keys. No actual configured URL was inspected. On the failure
branch, error = %e also formats the concrete Reqwest request error.
The locked reqwest 0.13.5 archive checksum
16a1cfa75cc186dd73d5818e510e042e40927bccc9c236b061cea97e1eb08029
matched Cargo.lock; Error Display writes the retained URL when
present. Removing only the separately logged URL is therefore not
sufficient at that site. SIEM is disabled by default; with_siem and
run contain the optional exporter workflow, but no active host
configuration or deployed disclosure is asserted.

Reuse P-BOUNDED-OWNER-FACTS, restricted here to the explicit
credential-bearing SIEM owner and its bounded batch/status facts.
Prove the configuration, webhook variant, exporter client/config
field types and SecurityAudit siem field; the startup Webhook
branch and direct reqwest post/json/send result are selected only
at the exact owner file. Accept canonical tracing macro paths or
verified unqualified tracing imports, direct named raw URL or
the unshadowed request-error binding, with the bounded sibling
count or batch-size fact. Keep one finding per log site.
The macro parser is bounded (top-level token cap, short shallow
field paths/zero-argument methods only); do not parse arbitrary
macro bodies. Redacted URL/error values, shadowed roots/bindings,
unrelated types/macros and arbitrary logging/taint are excluded.
Existing Debug redaction review is independent; no duplicate rule
or new general sensitive-logging analyzer is introduced. The
ecosystem CodeQL sensitive-logging comparison remains conditional.

**Verification:** two focused source tests (including SIEM Debug
regression) and 54 security CLI tests passed (56 targeted tests).
Strict scoped Clippy, formatting, docs, remediation gate and strict
new-hygiene delta pass. Concurrent worker source baseline refreshed:
46 owner scopes, 5,022 Rust files, all 1,937 previous findings
preserved plus exactly four SIEM candidates, no AST parse failures.
Security coverage JSON unchanged (56 IDs). No owner runtime
changes, dependencies or gate changes. Full workspace/runtime tests
remain with maintainer. D07.5 remains evidence-led; D08 conditional
on managed Rust CodeQL evidence.

### D07.7: SIEM batch allocation admission — 2026-12-25

Input main `2c7fa80e565a0df2485e1ba5be23ad37031a93af` (refreshed through `9bf301bb`, Next lockfiles only).
The core audit processor `crates/libs/rustok-core/src/security/audit.rs`
selects an unrestricted `SiemWebhookConfig::batch_size: usize` from
the Webhook variant (line 455), applies only `.max(1)`, and immediately
allocates `Vec<AuditEvent>::with_capacity(batch_size)` (line 459).
The disabled arm selects one. This value also controls accumulation
before flushing, so an arbitrary configured maximum is not a
bounded resource policy. A standalone Rust witness with the same
match and typed vector compiles under locked Clippy with warnings
denied; `try_reserve_exact(usize::MAX)` confirms capacity overflow
without intentionally requesting a large allocation. This is a
configuration admission candidate, not evidence of attacker control
or deployed SIEM use. The optional exporter remains disabled by default.

Reuse `P-UNBOUNDED-ALLOC-OOM` with the resource family and existing
gate policy. Match the exact SecurityAudit owner, typed configuration,
two-arm Webhook/Disabled match, immutable size binding, adjacent
typed event vector allocation, and the known optional preceding
exporter construction. The startup macro is bounded to literal/shallow
fields and still admits the URL-redacted form. Abstain on unrelated
types, shadowed roots, local items, intervening validation, upper
clamps, fixed capacities and other control flow. This covers the
owner-specific resource policy rather than duplicating a generalized
allocation or configuration analysis. No new executable rule ID,
runtime owner changes, dependencies or gate changes.

**Verification:** three focused SIEM source tests and 55 security CLI
tests passed (58 targeted tests). Strict scoped Clippy, fmt, docs,
remediation gate and strict new-hygiene delta pass. 46 owner scopes,
5,027 Rust files, all 1,938 previous findings preserved plus exactly
one SIEM allocation candidate, no AST parse failures. Security
coverage remains 56 IDs; the resource rule description now includes
the SIEM owner. Full workspace/runtime tests remain with maintainer.
D07.7 remains evidence-led; D08 conditional on managed Rust CodeQL.

### D07.5/D07.6: SIEM webhook redirect authority — 2026-12-25

Input main `1e7bd2ef04707230e86b4d0d0930c0cdc744b07c`.
The core optional `SiemWebhookExporter::new` (audit.rs line 84)
builds a reqwest client with the default redirect policy and
`unwrap_or_default()`. Its `send_batch` serializes AuditEvent
values and POSTs JSON to the configured webhook URL (line 110),
with optional Authorization and arbitrary configured headers
(lines 112–118). An initial destination is not a redirect
authority constraint. The actual enabled configuration was not
inspected; SIEM is disabled by default.

The locked reqwest 0.13.5 and tower-http 0.6.11 archives were
verified against Cargo.lock. Reqwest serializes JSON into
reusable body bytes, clones reusable bodies for redirect handling,
defaults to ten hops, and removes only its listed sensitive
headers when authority changes. Tower's 307/308 branch preserves
the method and reusable body. A standalone loopback fixture with
reqwest 0.13.5, tower-http 0.6.11 and Tokio 1.54.1 checked both
307/308 statuses: the second ephemeral listener receives the
synthetic JSON POST and nonstandard marker header under the
default client, but not the standard Authorization marker.
`Policy::none()` with no fallback returns the redirect response
and sends zero follow-up requests for both statuses.
The fixture passed strict Clippy and ran successfully. No real
endpoint, configured SIEM or credential was exercised. The
general CodeQL SSRF and transmission queries remain independent.

Reuse the stable `P-RUST-CREDENTIAL-FORM-REDIRECT` advisory ID
for this second concrete destination-authority witness, not a
new general JSON or URL-flow rule. Reuse the existing bounded
reqwest policy selector (including the independent default
fallback path and last known policy). At the exact owner, require
the typed exporter fields, immutable client local returned in
Self, typed audit event slice, success-preserving serialization,
same client POST/JSON request and immediately awaited send.
Admit only the observed optional standard/custom header builder
steps; unknown mutations, shadowed symbols, unrelated owner or
event types, explicit nonredirecting clients without fallback
and unknown/custom policies remain outside the proof. The
security report stays advisory and redacts source evidence.

**Verification:** five focused SIEM/form source tests and 56 security
CLI tests passed (61 targeted tests). Strict scoped Clippy, fmt,
docs, remediation gate and strict new-hygiene delta pass. In 46
owner scopes, 5,027 Rust files, all 1,939 previous findings were
preserved plus exactly one new SIEM candidate; no AST parse
failures. Security coverage stays at 56 IDs, with only this rule's
observation/remediation description extended. No runtime,
dependencies or gate changes; full workspace/runtime tests remain
with maintainer. D07 remains evidence-led, D08 conditional on
managed Rust CodeQL evidence.

### D07.7: retained audit sender prevents EOF and final SIEM flush — 2026-12-25

Input main `44a21f7321d3afbec7e416ed011f36a083e7cc9c` includes the
concurrent dependency lock update; it is retained. Refreshed through
`4b2d4b4a` (module build settlement and owner-review catalog);
affected server/modules scopes were rescanned on both binaries. The exact core
`AuditLogger::new` constructs one bounded Tokio mpsc pair (line 346);
the sender is stored in the logger, the receiver is returned.
`SecurityAudit::with_siem` stores both in the processor (lines
422–427). `run(mut self)` retains its logger while awaiting
`self.receiver.recv()` in the loop (line 461), and has a final
partial SIEM batch flush only after receiver EOF (lines 482–487).
The retained sender prevents producer-drop EOF, independently of
channel capacity, HTTP timeout or redirect policy. Ordinary log
admission uses try_send with local logging fallback, so this is
not a claim that producers block. SIEM is optional and no active
host use was established.

A standalone locked Tokio 1.54.1 fixture with the same paired
bounded channel and one buffered event observed a pending joined
task after external producers dropped, then aborted the test task.
Releasing the internal producer before waiting allowed the same
loop to return the remaining event. Both focused tests and
strict Clippy passed; no real sink or credentials were used.
The compiler and standard Clippy allow both ownership shapes.
Generic channel-capacity and task-spawn rules do not express
this owner EOF/flush contract. Managed CodeQL comparison remains
conditional rather than asserting its absence of alerts.

Add `P-SIEM-AUDIT-RETAINED-SENDER` (Source, ContractReview,
ResourceSafety, PotentialVulnerability) for this distinct
live owner witness. Admit only the exact file, canonical Tokio
mpsc import, typed paired sender and receiver, direct constructor
binding/store shapes, by-value async run, direct receive loop
and the post-loop flush guard and send. The prefix and loop
body must not contain another owner use that could release the
sender or close/delegate the receiver. Permit the known tracing
macros with bounded shallow tokens; abstain on unknown macros,
local items or alternative control flow. Explicit release,
closure, unrelated channel types or owners and changed drains
are clean controls. This is not generic channel liveness analysis
or evidence of an active deployment. Existing allocation and
redirect candidates are independent, not repeated findings.

**Verification:** five focused SIEM source tests and 57 security
CLI tests passed (62 targeted tests), plus two independent Tokio
probe tests. Strict scoped Clippy, fmt, docs, remediation gate and
strict new-hygiene delta pass. Across 46 owner scopes and 5,028
Rust files, all 1,940 previous findings preserved plus one new
candidate, with no AST parse failures. The security coverage
map is now 57 IDs (56 source, one compiler; 36 contract review);
all existing profiles remain byte-identical. Ordinary inventory
is 864 entries (244 native, 12 compiler, 608 owner-review).
No runtime or gate changes; full workspace/runtime tests remain
with maintainer. D07.7 evidence-led; D08 conditional on managed
Rust CodeQL evidence.

### D06.5/D09: consistent human-readable report display — 2026-12-25

Input main `86565be6a80b0ff698ff1bfefd33a40cf723fb95`. Ordinary text
and Markdown previously used different control-character policies from
the security location projection. Reuse a single display-control predicate
for these presentation boundaries, retaining existing Markdown separator
and prose escaping and ordinary JSON/CSV location identity. This is report
maintenance, not a new scanner rule, security profile or gate.

**Verification:** [Doctor Focused Tests run 51702024225](https://github.com/RusTokRs/RusTok/actions/runs/51702024225)
on `1b996b8b22838dfb4d3b55b476a9bf62eafaf67c` passed Doctor
formatting and exactly three tests (one test per invocation, zero failures):
`report::tests::human_report_values_escape_controls`,
`cli::security_display_tests::security_display_path_escapes_controls_and_formula_prefixes`,
and `markdown_escapes_unusual_source_paths` (CLI integration). The
new focused workflow uses a read-only runner, pinned Rust 1.100.1, an
eight-minute limit and exact-name matching; it rejects zero-test results.
Its bootstrap push runs the three regression tests above; manual dispatch
selects one exact library or CLI test. The existing Workflow Quality,
Repository Ruleset Contract and automatic Rust Formatting checks passed.
No full package/workspace test suite, Clippy, corpus run, local build or
external analyzer run is claimed. No general CI gate or scanner changed.

### D06.5: distinguish security report locations — 2026-12-25

Input main `4ce1d37f9df41302044131c528cbd4ad8e21721f`, refreshed
through `fa3f4dbd665efbcaa597c2a1f34b1cb94190d587`; concurrent changes
are outside the Doctor boundary and retained.
Security display uses escape markers and a leading spreadsheet
text prefix. Source names containing these literal markers could
previously collapse to the displayed location of a different file.
Escape literal backslashes and leading apostrophes before applying
the existing prefix policy. This only changes display metadata for
affected names; matching, rule selection, source evidence redaction,
ordinary report identity and gate semantics are unchanged.

The existing focused workflow now reads a small tracked selection file
(`tests/focused-tests.txt`) on push. It admits only one to three exact
library or CLI test names; manual dispatch still admits one. This keeps
per-slice verification short without repeatedly editing workflow code.
No general CI trigger or gate is changed.

**Verification:** [Doctor Focused Tests run 51703030744](https://github.com/RusTokRs/RusTok/actions/runs/51703030744)
on `bbcf333642bc4c462b7abbf5943fa207ac90816d` passed Doctor
formatting and exactly three tests: `cli::security_display_tests::security_display_path_escapes_controls_and_formula_prefixes`,
`security_report_keeps_distinct_display_locations`, and
`security_projection_compiler_and_baseline_identity`. Workflow Quality
and Rust Formatting passed; the separate Repository Ruleset Contract run
was cancelled. No full suite, local build, general CI or external tool
execution is claimed.

### D07.10/D09: bounded catalog coverage input — 2026-12-25

Input main `940febd961df020445d5862eb1afecab89ef52f9`.
The live hygiene catalog is approximately 0.96 MB and growing, but
both coverage projections formerly read its entire contents without
the input admission contract used by other Doctor readers. Use that
existing reader with an explicit 8 MiB catalog budget, leaving
headroom for the current document. Reject over-limit or invalid UTF-8
before parsing or writing any inventory. Ordinary coverage JSON now
streams through the same serializer entry point used by security
coverage, retaining its schema and formatting.

**Verification:** [Doctor Focused Tests run 51705138108](https://github.com/RusTokRs/RusTok/actions/runs/51705138108)
(job 159835636385) on `24c00797a6c820675174d3789b21142a87039564`
passed Doctor formatting and exactly three CLI tests, one test per
invocation and zero failures:
`coverage_catalog_admission_is_bounded_for_both_projections`,
`coverage_reports_the_repository_catalog_and_detects_missing_documentation`,
and `security_coverage_reconciles_every_rule_with_family_and_full_catalog`.
The three test commands completed in approximately 12 seconds, including
compilation. Repository Ruleset Contract passed; the separate automatic
Rust Formatting run was cancelled. No full package/workspace test suite,
local build, Clippy or external analyzer was run. No new diagnostic, rule
semantics, external tool integration, general CI trigger or scanner gate
is introduced.

### D07.10: catalog entries exclude fenced examples — 2026-12-25

Input main `60c6ea122c05cb99b4109f48688b734a19c76660`.
The catalog's existing line matcher treated heading-shaped and
first-column table-shaped examples inside fenced code as actual
inventory declarations. Track top-level backtick and tilde fences
before matching the same entry shapes, retaining their deliberate
duplicate-ID deduplication. Recognize matching closing delimiters
only; an unclosed fence remains example content to end of document.
No general Markdown parser, new diagnostic or gate is introduced.

A static comparison on the current catalog produced the same 866
distinct IDs before and after exclusion, with no change in membership.
**Verification:** [Doctor Focused Tests run 51706590857](https://github.com/RusTokRs/RusTok/actions/runs/51706590857)
(job 159840349548) on `acbe860f3eafd3abb2dbb7e7f98125570781e28a`
passed Doctor formatting and exactly three tests with zero failures:
`catalog::tests::catalog_entries_ignore_fenced_examples`,
`coverage_reports_the_repository_catalog_and_detects_missing_documentation`,
and `security_coverage_reconciles_every_rule_with_family_and_full_catalog`.
The tests cover fence width and delimiter kind, unclosed examples,
a missing active rule mentioned only inside a fence, and both
inventories. The three exact test commands took approximately 23 seconds
including compilation. Repository Ruleset Contract passed. No full test
suite, Clippy, local build or external analyzer was run.

### D09: bound complete Cargo diagnostic captures — 2026-12-25

Input main `71823686e57e719aaa030fd2ed658f0a824990d7`.
The optional Cargo importer bounded individual records and retained
unique witnesses, but did not bound the total number or bytes of
records it consumed. Even ignored or duplicate build-target records
still required input work. Admit at most 512 MiB and 1,000,000 physical
records to a capture, independently of existing per-record and
retention limits. Use regular-file metadata for early rejection and
enforce the remaining byte budget during reads. Blank and ignored
records count; a complete capture at the exact boundary is valid.
This is a bounded-input correctness change, not a new diagnostic or
external analyzer integration.

**Verification:** [Doctor Focused Tests run 51707443862](https://github.com/RusTokRs/RusTok/actions/runs/51707443862)
(job 159843209699) on `db33ec4651cadce9cba2a80dc20407acf7625dfb`
passed Doctor formatting and exactly three tests with zero failures:
`compiler::tests::cargo_import_caps_total_bytes_and_physical_records`,
`compiler::tests::cargo_import_budgets_unique_evidence_without_losing_conflicts`,
and `cargo_diagnostics_join_selected_sources_and_existing_reports`.
The new unit test covers exact admission, blank and ignored records,
regular-file preflight and streaming byte rejection independently.
The other controls verify retained-evidence deduplication and real CLI
provider integration. The three commands took approximately 25 seconds
including compilation. Repository Ruleset Contract and automatic Rust
Formatting passed. No full package/workspace tests, Clippy, local
build or external analyzer was run.

### D09: account for retained Cargo file groups — 2026-12-25

Input main `54379420f356d9d198fe27ced79be3e49314115f`.
The complete capture and per-observation budgets were bounded, but
the retained observation map also owns one path and map slot per
file. Include that separate storage in the existing 32 MiB
accounted evidence budget, once per file before insertion.
Borrow existing file keys during duplicate checks to avoid allocating
a new path for every repeated build-target diagnostic. Preserve
conflicting span verification and the separate expanded finding
and alias-cache budgets. This is accounting, not a hard RSS cap.

**Verification:** Initial [run 51707930858](https://github.com/RusTokRs/RusTok/actions/runs/51707930858)
on `a5cda0915767214c536d2685c821980dae812c6f` stopped at Doctor
formatting (one test-binding line needed wrapping); no tests ran.
After that formatting-only correction, [run 51708234199](https://github.com/RusTokRs/RusTok/actions/runs/51708234199)
(job 159845823558) on `99dcb71fb329018de8e933b2d843aa3c654c0860`
passed Doctor formatting and exactly three tests with zero failures:
`compiler::tests::cargo_import_budgets_unique_evidence_without_losing_conflicts`,
`compiler::tests::cargo_import_accounts_for_retained_file_groups_once`,
and `cargo_diagnostics_join_selected_sources_and_existing_reports`.
The new regression covers two observations in one file (including a
duplicate), exact and one-byte-below admission, and two distinct files.
The specific test commands took approximately 22 seconds including
compilation. Repository Ruleset Contract and automatic Rust Formatting
passed. No full package/workspace suite, Clippy, local build or external
analyzer was run.

### D09: require continuous Cargo statement highlights — 2026-12-25

Input main `59b6e39e45cfa7d40f352cfccd386dae73c9d153`.
The optional compiler-backed discarded-Option check already requires an
exact highlighted statement and matches retained compiler evidence against
the source. Its extraction previously concatenated independently supplied
line ranges without confirming their continuity or alignment with the
reported starting column. A contradictory highlight could therefore be
attributed to the wrong location, or disjoint fragments interpreted as
one statement. Require a continuous single-range highlight before the
existing bounded syntax check. Unrecognized highlight shapes do not
become imported findings; existing source-identity verification,
ordinary diagnostic imports and AST-budget failure behavior are unchanged.

**Verification:** [Doctor Focused Tests run 51708827325](https://github.com/RusTokRs/RusTok/actions/runs/51708827325)
(job 159847769716) on `d5ae852683a7d113ccbdfee19d2966c3daef9f9f`
passed Doctor formatting and exactly three tests with zero failures:
`compiler::tests::unused_results_import_requires_option_and_exact_discarded_ok_span`,
`cargo_diagnostics_require_contiguous_highlight_for_discarded_option`,
and `cargo_diagnostics_bound_highlight_parser_and_skip_unselected_fragments`.
They cover the CLI import with consistent versus inconsistent coordinates,
disjoint ranges, Unicode and multiline controls, and selected versus
unselected syntax admission. The three commands took approximately
24 seconds including compilation. Repository Ruleset Contract and
automatic Rust Formatting passed. No full package/workspace tests,
Clippy, local build or external analyzer was run.

### D09: regular-file admission for working-tree readers — 2026-12-25

Input main `03defa84e8e26dcffa1123e3b71ef07b2ae4d307`.
Discovery admits regular source files, but a selected path can change
before the reader opens it. The bounded reader previously checked only
the opened handle, and the streaming hotspots reader did not check its
type. Share a regular-file preflight and opened-handle validation between
both working-tree readers. An existing non-regular file is rejected
before opening or invoking the stream consumer, preserving explicit
paths to regular files and existing byte limits. This is not a lock
against concurrent replacements, and Git blob admission is unchanged.

**Verification:** [Doctor Focused Tests run 51737172416](https://github.com/RusTokRs/RusTok/actions/runs/51737172416)
(job 159939412577) on `2e8e6f24acdd903fa55478fb366461f20ead99e9`
passed Doctor formatting and exactly three tests with zero failures:
`discovery::tests::working_readers_require_regular_files_before_consuming`,
`hotspots_stream_long_body_lines_and_fail_closed_on_large_headers`,
and `hotspots_measure_staged_contents`. The regression covers a
regular file, a directory and (on Unix) a socket and an explicit symlink
to a regular file. The existing CLI tests preserve large-body streaming,
header admission and staged snapshot reads. The test commands took about
44 seconds including compilation. Repository Ruleset Contract and
automatic Rust Formatting passed. No full package/workspace tests,
Clippy, local build or external analyzer was run.

### D09: generated-file header comment boundaries — 2026-12-25

Input main `4ac635a02c4cf351aa9e1b552c7626dff6c99085`.
The hotspots marker prefilter previously required a comment delimiter
or asterisk at the start of each line. It missed ordinary block-comment
continuations and could misclassify a source line with a leading block
comment, code, then an unrelated trailing marker comment. Keep the
bounded first-20-line lexical header and inspect only actual comment text
before the first non-whitespace code on each physical line. The code view
preserves literals and masks comments, so marker-shaped literal content
and trailing comments remain ordinary source. Existing limits, line
counts, vendor filtering, and snapshot selection remain unchanged.

**Verification:** [Doctor Focused Tests run 51737887749](https://github.com/RusTokRs/RusTok/actions/runs/51737887749)
(job 159941718250) on `ba221db9dc3b2b8b0be119727c11b03b28512e11`
passed Doctor formatting and exactly three tests with zero failures:
`hotspots::tests::generated_markers_require_leading_lexical_comments`,
`hotspots_use_lexical_headers_with_the_selected_snapshot`, and
`hotspots::tests::complete_generated_header_is_required_within_byte_limit`.
The regression controls cover plain continuation lines, CRLF, BOM,
literal and trailing markers, the line-20 boundary, and ordinary versus
generated counts across filesystem and Git snapshot selection. The test
commands took about 18 seconds including compilation. Repository
Ruleset Contract and automatic Rust Formatting passed. No full
package/workspace tests, Clippy, local build or external analyzer ran.

### D09: bound Cargo workspace metadata capture — 2026-12-25

Input main `71d3e12599c65cbe239e1999db55b624941bf7a4`.
The crate-name selector used unbounded command output for offline
`cargo metadata --no-deps --format-version 1`. Reuse the existing
concurrent bounded stdout/stderr capture for this command, with independent
32 MiB stdout and 1 MiB stderr limits. Terminate and reap the child on
capture failure; no truncated JSON, unsuccessful command or over-limit
response establishes a partial crate list. Keep existing Cargo arguments,
Git selection behavior and Git batch cleanup. This bounds captured
output, not Cargo runtime or process RSS.

**Verification:** Initial [run 51739670205](https://github.com/RusTokRs/RusTok/actions/runs/51739670205)
on `9c2156879ee6835c52d5f53423f5093d8e3811c6` stopped at Doctor
formatting (two formatting differences); no tests ran. After the
formatting-only correction, [run 51739871613](https://github.com/RusTokRs/RusTok/actions/runs/51739871613)
(job 159948065252) on `1fea9d93594c86dbbec19937a0ee1f0fa301f063`
passed Doctor formatting and exactly three tests with zero failures:
`discovery::tests::git_command_capture_keeps_both_streams_and_stops_either_overflow`,
`discovery::tests::cargo_metadata_requires_complete_bounded_capture`, and
`crate_selection_uses_package_names_and_rejects_non_packages`.
The new test covers exact stdout admission, both overflow paths, malformed
metadata and a failing command. Existing controls verify concurrent pipe
capture/reaping and actual Cargo workspace package selection. The three
test commands took about 18 seconds including compilation. Repository
Ruleset Contract and automatic Rust Formatting passed. No full
package/workspace tests, Clippy, local build or external analyzer ran.

### D09: account for the retained crate inventory — 2026-12-25

Input main `63459fb65ace39f92dcea836da21be23f87b83a5`.
The bounded Cargo response does not bound the retained combined package
map, especially the separate discovery of standalone manifests. Apply a
32 MiB accounted inventory budget to package-directory paths, package
names and map-record slots from both sources before retaining each entry.
Identical records are charged once; conflicting names for one directory
or a budget violation reject selection before reading sources or emitting
reports. Keep package-name matching, standalone discovery and source
selection semantics unchanged for valid inputs. This inventory accounting
is distinct from the process-output and filesystem-selection budgets,
not an exact total allocation or RSS limit.

**Verification:** [Doctor Focused Tests run 51740969999](https://github.com/RusTokRs/RusTok/actions/runs/51740969999)
(job 159951546124) on `abce462d158c3d79ed0f8d3276c8b94c29fd6f2c`
passed Doctor formatting and exactly three tests with zero failures:
`discovery::tests::package_inventory_charges_unique_entries_and_rejects_conflicting_names`,
`crate_selection_uses_package_names_and_rejects_non_packages`, and
`crate_resolution_and_reports_use_the_same_findings`. The regression
covers exact and insufficient budgets, duplicate records and conflicting
identity without mutating the retained inventory. CLI controls cover
Cargo workspace and standalone crate lookup and existing report behavior.
The three commands took about 22 seconds including compilation. Repository
Ruleset Contract and automatic Rust Formatting passed. No full
package/workspace tests, Clippy, local build or external analyzer ran.

### D09: bound the text report's retained examples — 2026-12-25

Input main `f1c0ec93d4310b312fd8b982198e6241bb3440a1`.
The ordinary text report displays at most ten examples per pattern,
severity and rule-name group, yet grouping retained a reference to every
finding. Count every occurrence while retaining references only to the
first ten examples per group. Preserve the existing group keys, order,
occurrence counts and omitted-example message. Markdown uses the same
grouping with no example limit; machine-readable reports, underlying
findings, selection, and gates are unchanged.

**Verification:** [Doctor Focused Tests run 51741795563](https://github.com/RusTokRs/RusTok/actions/runs/51741795563)
(job 159954185122) on `08333e12ae6ac55243d693418c59fa13acd77b97`
passed Doctor formatting and exactly three tests with zero failures:
`report::tests::text_groups_retain_only_displayed_examples_and_exact_counts`,
`report_groups_do_not_mislabel_mixed_severity_for_one_pattern`, and
`text_reports_keep_untrusted_path_data_on_one_line`. The new test
verifies exact counts, first-ten order, omitted examples and all
thirteen Markdown rows. Existing CLI controls preserve mixed-severity
grouping and single-line human display. The three test commands took
about 23 seconds including compilation. Repository Ruleset Contract
and automatic Rust Formatting passed. No full package/workspace tests,
Clippy, local build or external analyzer ran.

### D09: stream human-readable AST status lines — 2026-12-25

Input main `a0e18d9e0b79b3a6690add3bf850ef3b39336793`.
AST failure records already belong to the retained report. The text and
Markdown renderers previously materialized a second vector of formatted
status messages, even though they consume individual lines in order.
Yield the existing header and format each failure on demand instead.
Preserve the baseline/current distinction, lexical-admission wording,
original order, display escaping, JSON schema, and gating behavior.
No failure record or report detail is omitted.

**Verification:** [Doctor Focused Tests run 51745129943](https://github.com/RusTokRs/RusTok/actions/runs/51745129943)
(job 159964901536) on `b25dcb70a5e150a3949b574a404d911a96437b3c`
passed Doctor formatting and exactly three tests with zero failures:
`report::tests::ast_status_iterates_all_failures_in_original_order`,
`incomplete_ast_scan_reports_lexical_findings_and_fails_gates`, and
`delimiter_depth_failure_distinguishes_git_baseline_and_staged_source`.
The regression verifies empty status, exact header variants, baseline and
current order, escaped multiline paths, and complete iteration. Existing
CLI tests preserve incomplete report and baseline/staged gate behavior.
The three commands took about 19 seconds including compilation.
Repository Ruleset Contract and automatic Rust Formatting passed.
No full package/workspace tests, Clippy, local build or external analyzer ran.

### D09: reuse admitted baseline target records — 2026-12-25

Input main `cf2f9cd04fd70d69d6c52bf27fa0838d636acaa2`.
The accounted baseline selection already owns its current target list
and historical target map. Execution previously cloned the current
list, and historical manifest-context loading cloned every previous
target into a temporary vector. Transfer the current list into execution
and accept borrowed target iterators in manifest loading, including the
existing historical map values. Preserve target order, prior source
identity, manifest admission and shared context budget. No resource
limit, selection rule, baseline comparison or report contract changes.

**Verification:** Initial [run 51746208793](https://github.com/RusTokRs/RusTok/actions/runs/51746208793)
on `55f6b1109a6f28232d0125225f976ab1df4b735a` passed Doctor
formatting and compiled, but the first selector named the wrong test
module (0 tests matched); subsequent tests did not run. After correcting
only the selector, [run 51746395430](https://github.com/RusTokRs/RusTok/actions/runs/51746395430)
(job 159968967875) on `24aaaa6f060da01fe6c2910911e6609424d685ae`
passed Doctor formatting and exactly three tests with zero failures:
`cli::scan_worker_tests::manifest_context_budget_shares_snapshots_and_releases_negative_cache`,
`only_new_follows_renames_and_uses_the_base_manifest`, and
`parallel_only_new_preserves_baseline_counts_filters_and_patch_bytes`.
The extended unit test uses the borrowed historical map iterator and
checks exact shared budget and negative-cache release; the CLI controls
exercise renamed sources, historical manifest context, and deterministic
baseline counts, filtering and patch bytes. The three commands took
about 24 seconds including compilation. Repository Ruleset Contract
passed on both commits; automatic Rust Formatting passed on the code
commit. No full package/workspace tests, Clippy, local build or external
analyzer ran.

### D07.10/D09: require complete catalog pattern IDs — 2026-12-25

Input main `9f0939683c0ef6bace1019da405fbf920ba432d2`.
Coverage's heading matcher previously admitted a valid-looking prefix
of a longer malformed hyphenated identifier, and its first-column
matcher independently accepted opening and closing backticks. Require
complete heading ID tokens and an exact first-column ID, either bare
or inside one balanced pair of backticks. Retain the existing limited
catalog convention and fenced-example exclusion. A static before/after
comparison on the input repository catalog preserves the same 867
distinct IDs; no rule membership or scanner behavior changes.

**Verification:** [Doctor Focused Tests run 51747121015](https://github.com/RusTokRs/RusTok/actions/runs/51747121015)
(job 159971274335) on `98dc68e3a0bf1c4f1884747e9b01d3d1c87eab5f`
passed Doctor formatting and exactly three tests with zero failures:
`catalog::tests::catalog_entries_require_complete_pattern_ids`,
`coverage_reports_the_repository_catalog_and_detects_missing_documentation`,
and `security_coverage_reconciles_every_rule_with_family_and_full_catalog`.
The regression covers partial heading IDs, unmatched backticks, bare
and balanced table IDs and prose references. Existing CLI controls
verify missing documentation detection and ordinary/security coverage
reconciliation. The three commands took about 16 seconds including
compilation. Repository Ruleset Contract and automatic Rust Formatting
passed. No full package/workspace tests, Clippy, local build or external
analyzer ran.

### D07.10/D09: recognize contiguous catalog tables — 2026-12-25

Input main `615b357d64d68865cbbc32ab7ec2ffb82bc4478c`.
The catalog's rule-summary table had a blank separating sixteen further
pipe-formatted rows from its header. Restore the contiguous table by
removing that blank, preserving every row and its review guidance.
Coverage now requires the repository's explicit outer-pipe convention,
a header followed by a matching delimiter row, and contiguous table
rows. Detached rows and fenced examples cannot establish documented
coverage; complete heading and cell IDs retain their existing semantics.
This is intentionally not a general Markdown parser. Static before/after
comparison preserves all 867 distinct IDs in the input catalog.

**Verification:** Initial [run 51750008922](https://github.com/RusTokRs/RusTok/actions/runs/51750008922)
on `fcd866caa0dcf6cd476aaf527655625738b625b9` stopped at formatting
(one method chain needed wrapping). After the formatting-only correction,
[run 51750221337](https://github.com/RusTokRs/RusTok/actions/runs/51750221337)
(job 159981178131) on `3f8f4ad74a7ec8f4f1bb75ee630db70c54196f67`
passed Doctor formatting and exactly three tests with zero failures:
`catalog::tests::catalog_entries_require_complete_pattern_ids`,
`catalog::tests::catalog_table_entries_require_contiguous_header_and_delimiter`,
and `coverage_reports_the_repository_catalog_and_detects_missing_documentation`.
The tests cover matching delimiters, detached rows, prose boundaries,
complete IDs and coverage rejection until an actual table documents
a missing rule. The test commands took about 19 seconds including
compilation. Repository Ruleset Contract and automatic Rust Formatting
passed. No full package/workspace tests, Clippy, local build or external
analyzer ran.

### D09: account for the compiler selected-path index — 2026-12-25

Input main `ee8374c5e8da47934447c7901ffb1e08c512580b`.
The Cargo diagnostic bridge builds an index of absolute selected paths
and their canonical aliases. Those retained keys can repeat a long
workspace root and are not covered by the existing observation or
original selection budgets. Admit up to 32 MiB of accounted distinct
path keys and map-record slots before processing capture records.
Charge each distinct key once, preserve exact-path priority and the
first canonical mapping, and reject an over-limit index before report
output. The separate alias cache, observation, expanded finding and
capture budgets remain unchanged; this is not an exact RSS limit.

**Verification:** [Doctor Focused Tests run 51755411684](https://github.com/RusTokRs/RusTok/actions/runs/51755411684)
(job 159997918281) on `0a8ba68005a5182d07ee00dabca8ff2cd9003a38`
passed Doctor formatting and exactly three tests with zero failures:
`compiler::tests::cargo_import_bounds_selected_path_index_and_preserves_exact_precedence`,
`cargo_diagnostics_normalize_aliases_and_preserve_parallel_report_order`,
and `cargo_diagnostics_join_selected_sources_and_existing_reports`.
The regression covers exact admission and one-byte-below rejection,
identical keys, canonical/explicit precedence and rejecting an extra key.
The CLI controls preserve alias normalization, deterministic ordering
and existing report joins. The test commands took about 40 seconds
including compilation. Repository Ruleset Contract and automatic Rust
Formatting passed. No full package/workspace tests, Clippy, local build
or external analyzer ran.

### D09: validate Git metadata record framing — 2026-12-25

Input main `cf09b40fe008e73dacb049a238edc613b1a55045`.
Git metadata consumers previously split NUL-delimited output and dropped
empty fields, so an incomplete final field or repeated delimiter could
be interpreted as a valid selection. Validate the complete framing once
before returning an iterator: empty output is valid; nonempty output
must end with NUL and must contain no empty records. Propagate errors
through working, index and tree selection rather than produce a partial
manifest. Preserve literal native path bytes, tabs and newlines.

**Verification:** [Doctor Focused Tests run 51761231448](https://github.com/RusTokRs/RusTok/actions/runs/51761231448)
(job 160016692404) on `98c9dee950a64fb0b8f84409937302e9b1898509`
tested the change from `9a92d5ea491c9b59c09dbe9a9e4b4729de1a5e0c`
after a formatting-only correction. Doctor formatting and exactly three
tests passed with zero failures:
`discovery::tests::git_nul_records_require_complete_nonempty_fields`,
`git_snapshot_reports_keep_rule_batches_and_baselines_in_sync`, and
`targeted_baseline_uses_the_old_manifest_for_literal_renamed_paths`.
The test commands took about 38 seconds including compilation.
Repository Ruleset Contract passed. Automatic workspace Rust Formatting
reported differences only in the unrelated rustok-modules settings.rs
file; those changes are outside this slice. No full package/workspace
tests, Clippy, local build or external analyzer ran.

### D09: exclude nonregular Git links from baseline sources — 2026-12-25

Input main `e7bef34203e0e502ac285de82c71a78e5165109b`.
A legitimate `160000 commit` tree entry with a Rust-looking name or
Cargo.toml basename previously failed baseline tree admission instead of
being excluded as a nonregular entry. Skip that exact mode/type pair,
like symlinks; keep malformed mode/type combinations operational errors.
Such links supply neither Rust source bytes nor manifest boundaries.
An ordinary file replacing one is selected without an old Rust blob.
No submodule content is fetched, no new scanner rules or owner changes.

**Verification:** [Doctor Focused Tests run 51762058900](https://github.com/RusTokRs/RusTok/actions/runs/51762058900)
(job 160019342101) on `1a1a7f9ea1cb328336ac7d906f195b61a7ee6d8d`
passed Doctor formatting and exactly three tests with zero failures:
`discovery::tests::baseline_tree_skips_nonregular_gitlinks_but_rejects_invalid_types`,
`baseline_ignores_gitlinks_named_like_rust_sources_or_manifests`, and
`manifest_only_baseline_stops_at_unchanged_nested_crates`.
The CLI fixture uses a real local Git tree with two gitlinks, verifies
manifest-only expansion and replacement with a regular Rust file. The
existing nested-manifest control still passes. Test commands took about
25 seconds including compilation. Repository Ruleset Contract passed.
Automatic workspace formatting did not pass; only Doctor formatting
is claimed here. No full package/workspace tests, Clippy, local build
or external analyzer ran.

### D09: replace pairwise baseline boundary discovery with ancestor lookup — 2026-12-25

Input main `f050c2d80aa8fea463af432838068f21afe5854c`.
Baseline manifest expansion previously iterated every affected directory
for each retained manifest directory, even when there was no common
ancestor. Check exact strict path ancestors against the existing ordered
set instead; retain the exclusion of a currently affected directory and
the existing working-file and budget checks. The lookup now scales with
path depth and ordered-set lookup cost rather than a scan of all affected
directories for each candidate. No new retained index, source-selection
semantics, rules or dependencies. This is an algorithmic improvement,
not a measured end-to-end speedup.

**Verification:** [Doctor Focused Tests run 51762996587](https://github.com/RusTokRs/RusTok/actions/runs/51762996587)
(job 160022341454) on `66ba127219f88f252730024cfaa371a5c6978511`
tested code from `6c392c9e455d7a05986bfabd0dcc60ea7acb3a35`
after a formatting-only correction. Doctor fmt and exactly three tests
passed with zero failures:
`discovery::tests::nested_manifest_boundary_lookup_uses_exact_ancestors`,
`manifest_only_baseline_stops_at_unchanged_nested_crates`, and
`manifest_only_baseline_skips_removed_directories_replaced_with_files`.
The unit control covers 1,024 unrelated directories, exact components,
nested affected roots, self exclusion and the empty root. Both CLI
controls preserve source selection. Test commands took about 18 seconds
including compilation. Repository Ruleset Contract passed; automatic
workspace formatting failed separately, outside the Doctor-only check.
No full package/workspace tests, Clippy, local build or external analyzer ran.

### D09: bound ambiguous crate selection previews — 2026-12-25

Input main `60ab7eb01ffb3c0ec8c76c8fd5f365f3c94f1b43`.
Crate resolution previously retained every matching path and formatted
every example into one ambiguity diagnostic. Count all matches at the
winning priority, keep at most ten borrowed paths in sorted inventory
order, and include the exact omitted count when there are more. Keep
exact and rustok-prefixed names ahead of substring matches, preserve
missing/ambiguous exit 2 and all-or-nothing selection. Deduplicate
selected borrowed paths before materializing the returned roots.
This bounds the number of examples, not the length of each path or
total process memory; no package inventory budget or rule changes.

**Verification:** [Doctor Focused Tests run 51763560649](https://github.com/RusTokRs/RusTok/actions/runs/51763560649)
(job 160024131744) on `a9393e3884d2885f4dbe2431f32471e2219678a9`
passed Doctor formatting and exactly three tests with zero failures:
`discovery::tests::crate_resolution_limits_ambiguity_examples_and_preserves_exact_priority`,
`ambiguous_crate_selection_reports_only_ten_examples`, and
`crate_selection_uses_package_names_and_rejects_non_packages`.
The fixture with twelve standalone packages checks exact-name selection,
ten ordered ambiguity examples, two omitted matches and no partial JSON.
Unit controls also check exact-name ambiguity and missing names; the
workspace/standalone selector regression remains green. Test commands
took about 20 seconds including compilation. Repository Ruleset Contract
passed; automatic workspace formatting failed separately. No full
package/workspace tests, Clippy, local build or external analyzer ran.

### D09: avoid unchanged Markdown value and snippet allocations — 2026-12-25

Input main `09e0a5bd554e140b79dc05edcc84c6dbc8107d1e`.
Markdown cells and prose previously allocated strings even when no
escaping was required; every snippet also allocated an intermediate
60-character string. Return borrowed values for unescaped inputs,
allocate only from the first character needing the existing escaping
policy, and select the snippet by its UTF-8 character boundary before
trimming. Keep the existing 60-scalar limit, all findings, control and
Markdown escaping, ordering and output schema. JSON and CSV are unchanged.
This eliminates specific temporary allocations; no measured throughput
or peak RSS improvement is claimed.

**Verification:** [Doctor Focused Tests run 51764193265](https://github.com/RusTokRs/RusTok/actions/runs/51764193265)
(job 160026147004) on `ec6a0fa8cddf555b1252c309fbf0d2cbde6208d1`
tested the change from `ec7097c1ee15cf7ebc0cad18e96c6db9632f24fc`
after a test-formatting correction. Doctor formatting and exactly three
tests passed with zero failures:
`report::tests::markdown_borrows_plain_values_and_truncates_snippets_at_character_boundaries`,
`report::tests::text_groups_retain_only_displayed_examples_and_exact_counts`,
and `markdown_escapes_unusual_source_paths`.
The new unit control distinguishes borrowed/owned values, preserves
escape behavior for Unicode, delimiters and controls, and checks both
sides of the 60-character boundary. The existing controls preserve
complete Markdown groups and path escaping. Test commands took about
23 seconds including compilation. Automatic Repository Ruleset Contract
was canceled and workspace Rust Formatting failed separately; neither
is claimed as passed. No full package/workspace tests, Clippy, local
build or external analyzer ran.

### D09: avoid rendering noncompetitive hotspots paths — 2026-12-25

Input main `73f1b39fcc36a78fb6786469cfa5bca355403cd6`.
After the top-N heap is full, a strictly shorter candidate cannot
replace its worst entry. Previously every admitted candidate still
allocated a rendered path and computed the source/test label. Compare
the line count first after complete source measurement and incrementing
the ranked-file count. Shorter entries bypass only rendering and label
classification; equal counts retain the full existing tuple comparison.
Keep generated/vendor exclusions, full UTF-8 validation, counts, stable
ordering and JSON schema. No RSS or wall-time improvement is claimed
without measurement.

**Verification:** [Doctor Focused Tests run 51764637379](https://github.com/RusTokRs/RusTok/actions/runs/51764637379)
(job 160027591135) on `3f680cc1de6ad6f400207927bd607a5ffc7e34c7`
passed Doctor formatting and exactly three tests with zero failures:
`hotspots::tests::top_rank_prefilter_preserves_ties_and_unfilled_heaps`,
`hotspots_keeps_only_the_requested_prefix_with_stable_ties`, and
`hotspots_rank_selected_files_and_exclude_generated_and_vendored`.
The unit control covers empty/unfilled/full heaps and lower/equal/higher
counts. The extended CLI control preserves all ranking limits and ties,
and rejects invalid UTF-8 in a later short file even with a much longer
leader already occupying the sole slot, without partial JSON. The
exclusion control remains green. Test commands took about 17 seconds
including compilation. Repository Ruleset Contract passed; automatic
workspace formatting failed separately. No full package/workspace tests,
Clippy, local build or external analyzer ran.

### D09: remove lowercase copies from hotspots generated-marker matching — 2026-12-25

Input main `4544d14bfbca4e476f8e0291eac54d335d9a748b`.
Generated-file classification previously allocated an ASCII-lowercased
copy of the entire retained header and each examined leading comment.
Scan original bytes for candidate marker prefixes and compare the
remaining fixed marker bytes with ASCII-insensitive equality. Preserve
the three existing substring markers, case semantics, Unicode behavior,
leading lexical-comment restriction, header limit and complete body
validation. Avoid those temporary lowercase copies; no end-to-end
throughput or RSS improvement is claimed without measurement.

**Verification:** [Doctor Focused Tests run 51766023089](https://github.com/RusTokRs/RusTok/actions/runs/51766023089)
(job 160032050071) on `2e0ff9d56d5d62b50398af5db3aec38ee9eb4484`
passed Doctor formatting and exactly three tests with zero failures:
`hotspots::tests::generated_marker_matches_ascii_folded_substrings_without_header_copy`,
`hotspots::tests::generated_markers_require_leading_lexical_comments`,
and `hotspots_use_lexical_headers_with_the_selected_snapshot`.
The unit control compares the former lowercase predicate across mixed
case, non-ASCII, partial and embedded markers, with a long absent/late
marker control; the existing lexical and working/index controls retain
their results. Test commands took about 25 seconds including compilation.
Repository Ruleset Contract passed; automatic workspace formatting
failed separately. No full package/workspace tests, Clippy, local build
or external analyzer ran.

### D09: validate tracked-output Git metadata framing — 2026-12-25

Input main `259e721ff25877148c377d908928a6549491a711`.
Use the same complete NUL-record framing validator for the bounded
tracked-file listing in report-output preflight as for source selection.
A complete empty response remains valid, a valid tracked path produces
the existing conflict diagnostic, and malformed metadata produces an
operational error before report output. Preserve literal path handling,
output identity checks and existing report selection semantics.

**Verification:** [Doctor Focused Tests run 51768158784](https://github.com/RusTokRs/RusTok/actions/runs/51768158784)
(job 160038940735) on `ebd78285bb81cb0d66d82af1bbc1bd5cac62ce41`
passed Doctor formatting and exactly three tests with zero failures:
`cli::scan_worker_tests::tracked_output_listing_requires_complete_git_records`,
`report_outputs_cannot_replace_tracked_non_rust_files`, and
`report_outputs_cannot_replace_tracked_files_through_aliases`.
The unit control covers valid and incomplete metadata, and both
existing CLI controls preserve report-output behavior. Test commands
took about 39 seconds including compilation. Repository Ruleset
Contract passed; automatic workspace formatting failed separately.
No full package/workspace tests, Clippy, local build or external
analyzer ran.

### D09: stream input identities during report-output preflight — 2026-12-25

Input main `6e4ce4b0cd955755230b5df6b9b5839fc38551c3`.
Report-output preflight previously retained a second set of canonical
selected-source paths. Retain only the requested output identities
(at most three), compare each resolved input identity in turn, then
release it. Preserve validation of selected sources, Cargo diagnostics,
duplicate destinations, tracked files and existing path protection
before report writing. This removes the duplicate input inventory;
no measured RSS improvement is claimed.

**Verification:** [Doctor Focused Tests run 51772353422](https://github.com/RusTokRs/RusTok/actions/runs/51772353422)
(job 160052500495) on `c948e939200f049df2d2ece3b8fa1d4a97508c95`
passed Doctor formatting and exactly three tests with zero failures:
`report_output_preflight_checks_capture_and_selected_inputs`,
`output_paths_cannot_overwrite_sources_or_each_other`, and
`cargo_diagnostics_join_selected_sources_and_existing_reports`.
The new control confirms that source and diagnostic inputs remain
unchanged when a report destination conflicts, with no partial output.
The existing duplicate-output and successful report controls pass.
Test commands took about 31 seconds including compilation.
Automatic workspace formatting and Repository Ruleset Contract runs
were canceled, not counted as passed. No full package/workspace
tests, Clippy, local build or external analyzer ran.

### D09: key loaded manifest contexts by directory — 2026-12-25

Input main `9d20c40a379680ff0379fbbe303f4e2b89146818`.
Previously each cached-context lookup constructed a Cargo.toml path
for every ancestor of every scanned target. Key successful contexts
by directory, look up borrowed ancestors and construct the manifest
filename only when it is needed for loading. Account the retained
directory key rather than the redundant filename in the same 32 MiB
context budget. Preserve nearest-manifest selection (including empty
dependency sets as boundaries), component-wise path identity, separate
current/baseline contexts, negative-cache accounting and errors naming
the actual manifest. No measured RSS or throughput improvement is claimed.

**Verification:** [Doctor Focused Tests run 51774401992](https://github.com/RusTokRs/RusTok/actions/runs/51774401992)
(job 160059133606) on `fe70a039431669f91e4ac276243f65bf4d5e76b2`
passed Doctor formatting and exactly three tests with zero failures:
`cli::scan_worker_tests::manifest_context_budget_shares_snapshots_and_releases_negative_cache`,
`staged_scan_uses_index_manifests`, and
`targeted_baseline_uses_the_old_manifest_for_literal_renamed_paths`.
The unit control checks updated exact accounting, root lookup, an empty
nested context and component-boundary siblings. CLI controls preserve
index and renamed-source baseline behavior. Test commands took about
47 seconds including compilation. Repository Ruleset Contract and
automatic Rust Formatting passed. No full package/workspace tests,
Clippy, local build or external analyzer ran.

### D09: reuse the temporary manifest lookup path — 2026-12-25

Input main `3e51c5e55e7694e22fc139721a01e9b4b5cbb7eb`.
Context loading still constructed a separate temporary Cargo.toml
PathBuf for each uncached ancestor, particularly for deep staged
paths. Clear and reuse one temporary path buffer within each snapshot
loader, preserving constructed paths, cached directory keys, exact
budget accounting and nearest-manifest/error behavior. The existing
retained context budget is unchanged; no throughput or RSS improvement
is claimed without measurement.

**Verification:** [Doctor Focused Tests run 51775839652](https://github.com/RusTokRs/RusTok/actions/runs/51775839652)
(job 160063643699) on `02f13d50ae0698f6bdcbac0d6791f7622f8ee068`
tested the change from `f1f71c2fbd0253c40d50a00fa77a769d56809511`
after a test-formatting correction. Doctor formatting and exactly three
tests passed with zero failures:
`cli::scan_worker_tests::manifest_context_budget_shares_snapshots_and_releases_negative_cache`,
`deep_staged_manifest_lookup_retains_only_actual_manifest_contexts`,
and `targeted_baseline_uses_the_old_manifest_for_literal_renamed_paths`.
The extended unit control checks switching between different directory
depths and distinct nearest contexts. The deep index-only control and
literal renamed-source baseline control preserve their results.
Test commands took about 22 seconds including compilation; the deep
staged control itself took 0.34 seconds. Repository Ruleset Contract
and automatic Rust Formatting passed. No full package/workspace tests,
Clippy, local build or external analyzer ran.

### D09: regular-file admission for Cargo diagnostics captures — 2026-12-25

Input main `6e506917fc8a2e58389ce9c4f9f421b15d455674`.
The diagnostic capture reader now shares the existing regular-file
preflight and opened-handle type validation with working source
readers. A nonregular capture is an operational error; explicit
aliases to regular files remain valid. Preserve the existing size,
record, evidence and streaming admission bounds for regular captures,
and source-reader diagnostics. This is a file-type check, not a lock
against concurrent filesystem replacements.

**Verification:** [Doctor Focused Tests run 51776675059](https://github.com/RusTokRs/RusTok/actions/runs/51776675059)
(job 160066319626) on `61a905fca66e791af48e8ce0c4164f807e82358b`
passed Doctor formatting and exactly three tests with zero failures:
`compiler::tests::cargo_import_requires_regular_capture_files`,
`discovery::tests::working_readers_require_regular_files_before_consuming`,
and `cargo_diagnostics_join_selected_sources_and_existing_reports`.
The new unit control validates regular captures, directory rejection and
Unix regular-file aliases and nonregular inputs. The existing source
reader and compiler-report controls preserve behavior.
Test commands took about 23 seconds including compilation.
Repository Ruleset Contract and automatic Rust Formatting passed.
Concurrent owner module changes were retained. No full package/workspace
tests, Clippy, local build or external analyzer ran.

### D09: emit verified compiler findings in existing observation order — 2026-12-25

Input main `18cf560b18af0c1234e73daefd193dc94a82dda0`.
The retained observation key already sorts by line, column and lint
code before range/text identity. Emit verified findings directly into
their final order, deduplicating adjacent report-location keys instead
of retaining a second ordered map. Keep validation of every observation
(including conflicting duplicates and observations after budget
exhaustion), distinct lint-code identity and exact evidence admission.
No changes to diagnostic classification, report schema or budgets.
No measured RSS or throughput improvement is claimed.

**Verification:** [Doctor Focused Tests run 51777348810](https://github.com/RusTokRs/RusTok/actions/runs/51777348810)
([job 160068465784](https://github.com/RusTokRs/RusTok/actions/runs/51777348810/job/160068465784))
on `5fbb044cd9f61220277d0122a327a820953cfefb` concluded successfully.
The exact-commit workflow and selection file require Doctor formatting
and one passing test for each of:
`compiler::tests::imported_finding_budget_charges_rendered_path_and_deduplicates_verified_spans`,
`compiler::tests::cargo_import_budgets_unique_evidence_without_losing_conflicts`,
and `cargo_diagnostics_join_selected_sources_and_existing_reports`.
The updated unit control covers multiple lint codes and columns in the
same sorted location series plus stale-span and budget controls.
The successful check ran for 51 seconds wall time, including setup and
cleanup; the job logs endpoint returned 404, so separate compilation/test
timings and individual log lines are unavailable. Repository Ruleset
Contract and automatic workspace Rust Formatting passed.
No full package/workspace test, Clippy, local build or external analyzer
was manually initiated.

### D09: account for Cargo alias-cache record slots — 2026-12-25

Input main `071161f1fcb5af0f028a433c254cf8f04b4c2e0c`.
The opportunistic span-path alias cache previously charged only path
bytes. Charge the owned path and logical map-record slot once, including
negative resolutions, within the existing 1 MiB and 4,096-record limits.
Exhaustion prevents additional caching without blocking uncached
resolution; exact selected-path precedence and evidence validation
remain unchanged. This is accounting rather than a process RSS ceiling.

**Verification:** [Doctor Focused Tests run 51778281308](https://github.com/RusTokRs/RusTok/actions/runs/51778281308)
(job 160071480863) on `535e3154cab6ef9ac2d3e0e417648cd50614c12b`
passed Doctor formatting and exactly three tests with zero failures:
`compiler::tests::cargo_alias_cache_accounts_paths_and_slots_without_changing_resolution`,
`compiler::tests::cargo_import_bounds_selected_path_index_and_preserves_exact_precedence`,
and `cargo_diagnostics_normalize_aliases_and_preserve_parallel_report_order`.
The new unit control checks exact and below-limit admission, duplicate
and negative entries, the count cap and equivalent verified findings
with caching disabled. The existing exact precedence and worker-order
controls pass. Test commands took about 19 seconds including compilation.
Repository Ruleset Contract and automatic Rust Formatting passed.
No full package/workspace tests, Clippy, local build or external analyzer
was manually initiated.

### D09: format GitHub annotation values in one pass — 2026-12-25

Input main `82e3fa567458ef206e05b6e15a07f1dfeeb504cb`.
GitHub annotation formatting previously cloned each message, appended
the optional recommendation and chained several replacements on both
message and path. Borrow values with no escaping, escape each changed
value in a single pass, and format the optional recommendation
separately. Preserve the existing distinction between file-property
encoding and message text, percent handling, line/column metadata,
severity/confidence and output ordering. This removes intermediate
string allocations, not a measured throughput or RSS improvement.

**Verification:** [Doctor Focused Tests run 51780909234](https://github.com/RusTokRs/RusTok/actions/runs/51780909234)
(job 160079905232) on `0806266da795779fb8dfd292d5c78187f6cff194`
passed Doctor formatting and exactly three tests with zero failures:
`report::tests::annotations_escape_values_in_one_pass_and_preserve_suggestions`,
`annotations_escape_file_properties`, and
`cargo_diagnostics_join_selected_sources_and_existing_reports`.
The new unit control checks borrowed plain strings, mixed Unicode,
property escaping, literal percent sequences, CRLF, compiler column
and exact output with and without suggestions. Both CLI controls pass.
Test commands took about 15 seconds including compilation. Automatic
checks at last inspection: Rust Formatting: success; Repository Ruleset Contract: queued.
Concurrent owner changes were retained. No full package/workspace
tests, Clippy, local build or external analyzer was manually initiated.

### D09: share validated catalog inventory counts — 2026-12-25

Input main `5b260de2ccc4cded64686bd4823ba2d557c607d3`.
Both coverage projections validate the same documented IDs and active
registry. Previously the classified coverage projection materialized a
full ordinary coverage report solely to read its counts. Separate
inventory validation from report construction. Calculate source and
compiler totals from validated distinct registry entries, and owner
review from the remaining documented inventory; release catalog text
before constructing the classified report. Ordinary coverage still
materializes its complete ordered pattern mapping. Preserve duplicate
registry and missing-documentation errors, counts, classifications
and JSON schemas. No scanner rules, profiles or gates are changed;
no measured RSS or throughput improvement is claimed.

**Verification:** [Doctor Focused Tests run 51781868947](https://github.com/RusTokRs/RusTok/actions/runs/51781868947)
(job 160082943738) on `3bb8be500df8af063afc57d81bc01dfa728c429e`
tested the change from `89ec3438452940158878c919ac01f7ffe845f449`
after a test-formatting correction. Doctor fmt and exactly three tests
passed with zero failures:
`catalog::tests::validated_inventory_counts_match_ordinary_report_and_reject_missing_rules`,
`coverage_reports_the_repository_catalog_and_detects_missing_documentation`,
and `security_coverage_reconciles_every_rule_with_family_and_full_catalog`.
The unit fixture checks complete registry coverage, duplicate documented
entries, owner-review counting and missing-rule rejection. Both
repository CLI coverage controls preserve reconciliation. Test commands
took about 20 seconds including compilation. Repository Ruleset Contract
and automatic Rust Formatting passed. No full package/workspace tests,
Clippy, local build or external analyzer was manually initiated.

### D09: bound the distinct catalog inventory — 2026-12-25

Input main `1641963b2385feb501a204da98ea16dac42b0735`.
The catalog's 8 MiB text admission limit does not separately limit
the number of retained inventory slots. Admit at most 100,000 distinct
accepted pattern IDs before coverage construction; valid duplicates
share a slot. Reject an over-limit inventory as an operational error
before either coverage projection writes output. Preserve Markdown
recognition, actual repository inventory, classifications and schemas.
This is a count bound, not a process RSS guarantee.

**Verification:** [Doctor Focused Tests run 51782270429](https://github.com/RusTokRs/RusTok/actions/runs/51782270429)
(job 160084207692) on `db2842ebd3cb515e2d275d4780441038cdb404fb`
passed Doctor formatting and exactly three tests with zero failures:
`catalog::tests::catalog_inventory_limit_counts_only_distinct_accepted_entries`,
`coverage_rejects_catalog_inventory_over_limit_in_both_projections`,
and `security_coverage_reconciles_every_rule_with_family_and_full_catalog`.
The unit control covers exact/above-limit admission, duplicate headings
and table rows, ignored fenced examples and zero budget. The CLI
fixture has 100,001 distinct entries below the text byte cap and both
projections reject it without partial JSON. Repository reconciliation
remains green. Test commands took about 17 seconds including compilation;
the over-limit control itself took 0.25 seconds. Repository Ruleset
Contract and automatic Rust Formatting passed. No full package/workspace
tests, Clippy, local build or external analyzer was manually initiated.

### D09: borrow baseline tree paths until retention — 2026-12-25

Input main `b14ce26bf9713f605922b98242ccb442db0f953a`.
Both baseline tree passes previously constructed an owned path for every
tree record, including unselected files. Borrow the path and blob ID
from the bounded capture, preserving native Unix path bytes and the
non-Unix UTF-8 admission contract. Allocate paths only for retained
manifest, requested old-source or expanded-baseline entries, after
selection and budget admission. Keep exact path filtering, nested
boundaries, rename associations and existing accounting unchanged.
No measured RSS or throughput improvement is claimed.

**Verification:** [Doctor Focused Tests run 51783981247](https://github.com/RusTokRs/RusTok/actions/runs/51783981247)
(job 160089727679) on `1b261fafbfab567bb57a53a5b63da66f02305ca4`
passed Doctor formatting and exactly three tests with zero failures:
`discovery::tests::baseline_tree_entries_borrow_paths_until_retained`,
`discovery::tests::baseline_manifest_map_accounts_only_retained_entries_and_supports_release`,
and `baseline_tree_selection_avoids_version_only_expansion_and_bounds_unshielded_sources`.
The new unit fixture verifies path borrowing by pointer identity on Unix,
literal non-UTF-8 path bytes, exact path filtering and irrelevant entries.
The existing controls preserve manifest accounting and both narrow and
wide baseline selection. Test commands took about 24 seconds including
compilation. Automatic Rust Formatting and Repository Ruleset Contract
passed. No full package/workspace tests, Clippy, local build or external
analyzer was manually initiated.

### D09: borrow staged index paths until retention — 2026-12-25

Input main `5cb71bf0c1e97ce7102416cbb47adec13d41fefa`.
Extend the baseline tree borrowing approach to staged raw diffs, index
expansion and staged manifest enumeration. Index metadata and paths
borrow each complete bounded capture, including literal Unix bytes.
Source and manifest inventory paths are copied only after their existing
selection and budget checks; temporary targets for old/new manifest
context reads are still constructed when required. Preserve ordering,
boundary lookup, metadata validation and accounting. No measured RSS or
throughput improvement is claimed.

**Verification:** [Doctor Focused Tests run 51784484174](https://github.com/RusTokRs/RusTok/actions/runs/51784484174)
(job 160091327989) on `30f757c03a2de51f5da7b42ae448c52009553a27`
passed Doctor formatting and exactly three tests with zero failures:
`discovery::index::tests::index_records_borrow_paths_and_preserve_literal_bytes`,
`discovery::index::tests::staged_budget_charges_owned_record_and_unique_boundaries_before_insertion`,
and `staged_manifest_only_review_uses_index_context_and_nested_boundaries`.
The unit control verifies borrowed metadata and Unix path pointer identity,
literal non-UTF-8 bytes and missing separator rejection. The existing
controls preserve exact budget admission and staged nested manifest
boundaries. Test commands took about 24 seconds including compilation.
Automatic Rust Formatting and Repository Ruleset Contract passed.
No full package/workspace tests, Clippy, local build or external analyzer
was manually initiated.

### D09: borrow working Git diff selections — 2026-12-25

Input main `a5308d2d763bbfa7ca6d926348b3b607169345db`.
Working-tree selectors and unmerged-path checks now borrow Git record
paths until retention, like baseline tree and staged index selection.
The name-status decoder no longer clones the old path for non-renames.
Only admitted selected paths, manifest paths and old/current pairs
are copied; rename and reintroduced untracked path associations, NUL
framing, selection order and existing budget accounting are unchanged.
No measured RSS or throughput improvement is claimed.

**Verification:** [Doctor Focused Tests run 51785039532](https://github.com/RusTokRs/RusTok/actions/runs/51785039532)
(job 160093137496) on `2cc26c5cf30c0eace50e34ff5b98a54e5aa4c7ad`
tested the change from `4dde7ad003641b2478520fb76993ea8f80e7888b` after a
test-formatting correction. Doctor formatting and exactly three tests
passed with zero failures:
`discovery::tests::working_diff_paths_borrow_rename_fields_and_reject_missing_path`,
`targeted_baseline_uses_the_old_manifest_for_literal_renamed_paths`,
and `baseline_skips_unused_history_without_losing_untracked_predecessors`.
The unit fixture verifies Unix pointer identity for both rename names,
normal change framing and missing-field rejection; the CLI controls
preserve literal rename and reintroduced untracked predecessor behavior.
Test commands took about 21 seconds including compilation. Automatic Rust
Formatting and Repository Ruleset Contract passed. No full package/workspace
tests, Clippy, local build or external analyzer was manually initiated.

### D09: retain only needed lexical views for hotspots headers — 2026-12-25

Input main `5863c0cc8dec74e6946f979311c5510e02756752`.
Generated-marker classification previously produced three full lexical
views and a line-record vector, although it needs only the code and
comment views. Share lexical recognition with ordinary hygiene but
omit the literal-masked syntax buffer for this caller and visit aligned
lines directly. Preserve the marker prefilter, first twenty physical
lines, lexical recognition (including strings, nested comments, BOM
and shebang), source offsets, and complete body validation. The normal
hygiene lexer still produces all three views. No measured RSS or
throughput improvement is claimed.

**Verification:** [Doctor Focused Tests run 51785704722](https://github.com/RusTokRs/RusTok/actions/runs/51785704722)
(job 160095212625) on `83c7ee5341c8e148d38b9e2aca90cb6302541948`
tested the change from `041b28c17bf5926656380afb94232e79309c5390` after a
test-formatting correction. Doctor formatting and exactly three tests
passed with zero failures:
`source::tests::leading_comment_views_match_full_lexical_views`,
`source::tests::views_preserve_byte_offsets_and_real_comments`,
and `hotspots_use_lexical_headers_with_the_selected_snapshot`.
The new unit control compares every leading-comment slice against the
full lexical view for empty, BOM/shebang, CRLF, Unicode, raw-string,
nested and unterminated-comment fixtures. The existing full-view and
snapshot controls remain green. Test commands took about 19 seconds
including compilation. Automatic Rust Formatting and Repository Ruleset
Contract passed. No full package/workspace tests, Clippy, local build
or external analyzer was manually initiated.

### D09: classify vendored path components without string copies — 2026-12-25

Input main `7caa175fa56c0da26a5c89fddc0164ff9d1202e4`.
Hotspots previously allocated a lowercase string for each examined
path component, using a lossy conversion for non-UTF-8 names. Compare the
native encoded bytes directly under the existing ASCII-only folding
policy. Preserve the four accepted forms (vendor, vendored, vendored-
and vendored_), suffix handling, exclusion counts, ranked-file ordering
and generated classification. No measured RSS or throughput improvement
is claimed.

**Verification:** [Doctor Focused Tests run 51786389293](https://github.com/RusTokRs/RusTok/actions/runs/51786389293)
(job 160097386962) on `27059f948f2cabfdd07fcdf683d93688aceb82e8`
passed Doctor formatting and exactly three tests with zero failures:
`hotspots::tests::vendor_component_matches_ascii_case_without_lossy_copy`,
`hotspots_rank_selected_files_and_exclude_generated_and_vendored`,
and `hotspots_json_keeps_the_existing_pretty_report_bytes`.
The unit control compares old and new classifications for exact,
mixed-case, prefixed, near-miss, Unicode and native non-UTF-8 component
names. The expanded CLI fixture checks upper-case and underscore
exclusions alongside an ordinarily ranked near-miss; exact pretty JSON
remains unchanged. Test commands took about 21 seconds including
compilation. Automatic Rust Formatting and Repository Ruleset Contract
passed. No full package/workspace tests, Clippy, local build or external
analyzer was manually initiated.

### D09: reuse bounded hotspots header scratch — 2026-12-25

Input main `0c090ab0182f4cd7962a94d5d370a4ee86efd8af`.
Hotspots previously allocated a new header buffer for each selected source.
Reuse its capacity between files, clearing the length before each read;
retain at most 64 KiB capacity from successful headers and release larger
allocations before body streaming. The complete header admission limit
remains 2 MiB, classification still uses the first twenty physical lines,
and complete UTF-8 body validation remains required even for generated
files. No partial ranking is emitted on an admission error. This is a
scratch-retention policy, not a measured RSS or throughput improvement.

**Verification:** [Doctor Focused Tests run 51786805282](https://github.com/RusTokRs/RusTok/actions/runs/51786805282)
(job 160098710617) on `ac39ed5441bc6c3c18148ada12c27bd6126789dc`
passed Doctor formatting and exactly three tests with zero failures:
`hotspots::tests::header_scratch_reuses_small_capacity_and_releases_large_headers`,
`hotspots_validate_working_file_bodies_and_count_physical_lines`,
and `hotspots_stream_long_body_lines_and_fail_closed_on_large_headers`.
The unit control verifies pointer and capacity reuse across generated,
ordinary and empty inputs, release above the retention threshold, and
subsequent fresh measurement. CLI controls preserve generated-body
validation, line counts, working/staged oversized header rejection and
long streaming bodies. Test commands took about 19 seconds including
compilation. Automatic Rust Formatting and Repository Ruleset Contract
passed. No full package/workspace tests, Clippy, local build or external
analyzer was manually initiated.

### D09: stream Git patch path formatting — 2026-12-25

Input main `28e34f63dd6621750ff314633a5e7f9b769be2b5`.
Patch headers previously allocated a prefixed path, then a quoted path
and a temporary formatted string for every octal-escaped byte. Write
borrowed paths directly to the report formatter, preserving the exact
distinction between plain paths and quoted byte escaping, including
Unicode, control characters, backslash and quotes. Patch selection,
source validation, contents and remediation ordering are unchanged.
No measured RSS or throughput improvement is claimed.

**Verification:** [Doctor Focused Tests run 51787540722](https://github.com/RusTokRs/RusTok/actions/runs/51787540722)
(job 160101058760) on `f03935b1fca745e9677996c4db659cf0dc49a763`
passed Doctor formatting and exactly three tests with zero failures:
`report::tests::patch_path_formatter_preserves_plain_and_octal_quoted_bytes`,
`patch_streams_quoted_unicode_paths_that_git_can_read`,
and `staged_scan_uses_index_blobs_and_patches_them`.
The new unit control checks exact ordinary and octal-quoted bytes for
Unicode, spaces, control characters and delimiters. A temporary Unix
repository fixture checks exact header bytes and successful git apply
--check for a quoted Unicode filename; the staged fixture preserves
index semantics and patch applicability. Test commands took about
18 seconds including compilation. Automatic Rust Formatting and
Repository Ruleset Contract passed. No full package/workspace tests,
Clippy, local build or external analyzer was manually initiated.

### D09: serialize CSV numeric fields without temporary strings — 2026-12-25

Input main `f38fba091558e77168767cf8bb680afa87f26b06`.
CSV output previously converted the line and optional compiler column
to owned decimal strings for every finding. Serialize the ordered row
directly using the existing CSV writer's numeric and optional field
support. Keep the explicit header even for an empty result, field order,
snippet trimming, quoting, absent-column representation and output
error propagation. No measured RSS or throughput improvement is claimed.

**Verification:** [Doctor Focused Tests run 51791006077](https://github.com/RusTokRs/RusTok/actions/runs/51791006077)
(job 160112118239) on `a478bfb301cb0ee665b2bf55e90d96bcd331b525`
passed Doctor formatting and exactly three tests with zero failures:
`report::tests::csv_numeric_fields_preserve_existing_record_bytes`,
`report::tests::csv_preserves_the_empty_header_and_reports_flush_errors`,
and `cargo_diagnostics_join_selected_sources_and_existing_reports`.
The new unit control compares the direct serializer to the prior
record-writing contract with absent and present columns, platform-maximum
line/column values, Unicode, quoted commas, newline and snippet trimming.
Existing empty-header, output-flush and compiler report parity controls
pass. Test commands took about 17 seconds including compilation. Automatic
Rust Formatting and Repository Ruleset Contract passed. Concurrent owner
changes were retained. No full package/workspace tests, Clippy, local
build or external analyzer was manually initiated.

### D09: format optional report columns directly — 2026-12-25

Input main `091ab61fba8505c1db10d5b10466e72eb189250f`.
Text, Markdown and GitHub annotations previously materialized decimal
strings for compiler columns. Format the optional number directly into
each destination, using the corresponding prefix only when present.
Preserve absent source-only columns, severity, ordering, existing
escaping and the complete CSV/JSON schema. No measured RSS or throughput
improvement is claimed.

**Verification:** [Doctor Focused Tests run 51793483813](https://github.com/RusTokRs/RusTok/actions/runs/51793483813)
(job 160120024920) on `e1da3098e943f76c8b1338071bed1f740a9f1491`
passed Doctor formatting and exactly three tests with zero failures:
`report::tests::report_columns_preserve_absence_and_format_specific_prefixes`,
`report::tests::annotations_escape_values_in_one_pass_and_preserve_suggestions`,
and `cargo_diagnostics_join_selected_sources_and_existing_reports`.
The unit control checks source-only and compiler rows with a maximum
platform-sized column in all three writers. Existing annotations and
compiler report integration controls pass. Test commands took about
42 seconds including compilation, excluding queue and cache cleanup.
Repository Ruleset Contract passed; automatic Rust Formatting was
still running at last inspection. No full package/workspace tests,
Clippy, local build or external analyzer was manually initiated.

### D09: limit imported diagnostic source-line indexing — 2026-12-25

Input main `654dff75f6b276acd0d194e4ce59feea72138d5c`.
Compiler evidence verification formerly indexed every line in a selected
source even when all retained observations ended near its beginning.
Index only through the maximum selected span end (not the end of the
last key in location order), or actual EOF if shorter. Preserve BOM and
CRLF normalization, complete source admission, overlapping multiline
verification, stale evidence rejection and finding-accounting behavior.
No measured RSS or throughput improvement is claimed.

**Verification:** [Doctor Focused Tests run 51794968161](https://github.com/RusTokRs/RusTok/actions/runs/51794968161)
(job 160124752778) on `c36f47bf89a0593d61d489c64efd09eeb7be278c`
passed Doctor formatting and exactly three tests with zero failures:
`compiler::tests::cargo_source_line_index_stops_at_furthest_observation_end`,
`compiler::tests::imported_finding_budget_charges_rendered_path_and_deduplicates_verified_spans`,
and `cargo_diagnostics_join_selected_sources_and_existing_reports`.
The new unit control indexes only three lines of a source with 10,000
unused trailing lines, verifies overlapping spans with BOM, CRLF and
Unicode, and rejects an end beyond EOF without allocating to that end.
Existing evidence budget/deduplication and integration controls pass.
Test commands took about 44 seconds including compilation, excluding
queue and cache cleanup. Automatic Rust Formatting and Repository
Ruleset Contract passed. Concurrent owner changes were retained.
No full package/workspace tests, Clippy, local build or external analyzer
was manually initiated.

### D09: admit Cargo inventory during package sequence decoding — 2026-12-25

Input main `298cfb81f59e14804c7f80e9c9f81bd1628527ae`.
Cargo metadata decoding previously materialized a full vector of package
records before building the bounded inventory. Deserialize the captured
package sequence one record at a time directly into the retained
directory/name map. Charge existing unique-record accounting before
insertion and carry the remaining 32 MiB budget into standalone package
discovery. Preserve duplicate/conflict handling, complete JSON and
capture validation, selection ordering and existing capture byte limits.
This removes the intermediate decoded array, not a measured RSS ceiling
or throughput improvement.

**Verification:** [Doctor Focused Tests run 51795533233](https://github.com/RusTokRs/RusTok/actions/runs/51795533233)
(job 160126559309) on `3ae9080d2b7a0bc92fd6aa0987aae6638708135f`
passed Doctor formatting and exactly three tests with zero failures:
`discovery::tests::cargo_metadata_admits_packages_during_sequence_decoding`,
`discovery::tests::cargo_metadata_requires_complete_bounded_capture`,
and `crate_selection_uses_package_names_and_rejects_non_packages`.
The new unit control verifies exact and below-budget sequence admission,
duplicate entries, conflicting names, malformed trailing data and
duplicate package fields. The existing capture control and crate
selection integration fixture pass. Test commands took about 20 seconds
including compilation. Automatic Rust Formatting and Repository Ruleset
Contract passed. No full package/workspace tests, Clippy, local build
or external analyzer was manually initiated.

### D09: borrow unescaped Cargo package metadata fields — 2026-12-25

Input main `b27e9d84aa6402a9012146e97d0cc7b19f8964c2`.
The bounded package-sequence decoder formerly allocated a temporary name
and manifest PathBuf for each record before inventory admission.
Borrow unescaped JSON strings from the bounded metadata capture; escaped
strings decode into owned text for the current record only. Resolve
manifest parent paths from the decoded string and retain only admitted
directory/name records. Preserve the shared inventory budget, duplicate
and conflict rules, path interpretation and full JSON validation.
No measured RSS or throughput improvement is claimed.

**Verification:** [Doctor Focused Tests run 51796495856](https://github.com/RusTokRs/RusTok/actions/runs/51796495856)
(job 160129615210) on `55a74a55d78089fe79916f99051b9a7e84905469`
passed Doctor formatting and exactly three tests with zero failures:
`discovery::tests::cargo_metadata_fields_borrow_plain_strings_and_decode_escaped_strings`,
`discovery::tests::cargo_metadata_admits_packages_during_sequence_decoding`,
and `crate_selection_uses_package_names_and_rejects_non_packages`.
The new control verifies borrowed plain names and paths, owned escaped
strings, equivalent decoded identities charging one inventory slot, and
malformed field-type rejection. Existing exact budget and crate selection
controls pass. Test commands took about 23 seconds including compilation.
Automatic Rust Formatting and Repository Ruleset Contract passed.
Concurrent owner changes were retained. No full package/workspace tests,
Clippy, local build or external analyzer was manually initiated.

### D09: reuse narrow baseline manifest path scratch — 2026-12-25

Input main `ca1738ce06a282fc1419d2908efcfb6389e7609a`.
Repeated source paths and shared ancestor manifests formerly allocated
owned path candidates even when already present in the narrow Git tree
query. Reuse one manifest path scratch buffer, look up borrowed source
and manifest paths, and admit each unique argument before copying it
into the retained set. Preserve sorted exact pathspecs, the 128-path
and 8 KiB argument-byte thresholds, the full-tree fallback, and existing
baseline selection semantics. No measured RSS or throughput improvement
is claimed.

**Verification:** [Doctor Focused Tests run 51798335801](https://github.com/RusTokRs/RusTok/actions/runs/51798335801)
(job 160135450846) on `ff9cd1dd87d92a68cc0d36c446cefbd12addfc1e`
passed Doctor formatting and exactly three tests with zero failures:
`discovery::tests::targeted_baseline_paths_charge_unique_shared_ancestors_at_exact_limits`,
`discovery::tests::targeted_baseline_paths_are_bounded_and_include_all_manifest_ancestors`,
and `targeted_baseline_uses_the_old_manifest_for_literal_renamed_paths`.
The new unit control checks repeated paths at exactly 128 distinct
arguments and the exact 8 KiB byte limit; crossing either limit still
selects the full-tree fallback. Existing nested ancestor and literal
rename/old manifest controls pass. Test commands took about 25 seconds
including compilation. Automatic Rust Formatting passed; Repository
Ruleset Contract was cancelled. No full package/workspace tests, Clippy,
local build or external analyzer was manually initiated.

### D09: borrow unescaped Cargo diagnostic span strings — 2026-12-25

Input main `00fd7a156c36410e195ac1ab67db74f6025ebc85`.
The per-record diagnostic decoder previously owned every span filename
and source line, including unselected and non-primary spans. Borrow plain
JSON strings from the current bounded record; escaped strings decode
into owned text. Convert selected verification lines to owned strings
when constructing their observation keys. Preserve complete record
validation, all import limits, source identity, duplicate/conflicting
witness handling and report schemas. No measured RSS or throughput
improvement is claimed.

**Verification:** [Doctor Focused Tests run 51799005981](https://github.com/RusTokRs/RusTok/actions/runs/51799005981)
(job 160137582215) on `7dcdabf8dba303e0947b4937ef22de360146604c`
passed Doctor formatting and exactly three tests with zero failures:
`compiler::tests::cargo_message_borrows_plain_span_strings_and_decodes_escaped_strings`,
`compiler::tests::cargo_import_budgets_unique_evidence_without_losing_conflicts`,
and `cargo_diagnostics_join_selected_sources_and_existing_reports`.
The new control checks borrowing through the tagged message decoder,
escaped decoding, owned evidence after dropping its input and rejection
of a non-string span line. Existing import-budget/conflict and joined
report controls pass. Test commands took about 26 seconds including
compilation. Repository Ruleset Contract passed; automatic workspace
Rust Formatting was cancelled. No full package/workspace tests, Clippy,
local build or external analyzer was manually initiated.

### D09: borrow Cargo diagnostic classification strings — 2026-12-25

Input main `97c8368abde971e237cb8dc8aec301c6ce736216`.
After borrowing span strings, the diagnostic decoder still owned the
message, severity level, lint code and child messages for each record,
including diagnostics discarded during classification. Borrow plain
strings from the current JSON record, decode escaped strings into
owned text, and preserve the owned exact lint code in retained
observation keys. Missing optional/defaulted fields, complete JSON
validation, typed matching, import limits and report schemas remain
unchanged. No measured RSS or throughput improvement is claimed.

**Verification:** [Doctor Focused Tests run 51799680413](https://github.com/RusTokRs/RusTok/actions/runs/51799680413)
(job 160139749997) on `e7c285e001d90170eedc692c3e2113942591e724`
passed Doctor formatting and exactly three tests with zero failures:
`compiler::tests::cargo_message_borrows_classification_strings_and_preserves_defaults`,
`compiler::tests::cargo_message_borrows_plain_span_strings_and_decodes_escaped_strings`,
and `cargo_diagnostics_join_selected_sources_and_existing_reports`.
The new control checks borrowed and escaped classification strings,
identical typed E0631 matching, absent optional/defaulted fields and
malformed field-type rejection. Existing span lifetime and report
integration controls pass. Test commands took about 24 seconds
including compilation. Automatic Rust Formatting and Repository
Ruleset Contract passed. Concurrent owner changes were retained.
No full package/workspace tests, Clippy, local build or external analyzer
was manually initiated.

### D09: reuse Cargo diagnostic path lookup storage — 2026-12-25

Input main `22cb4dca5f021f2a4f04415f4927185107763aee`.
Each primary diagnostic span previously allocated a joined PathBuf even
for exact paths and repeated cached aliases. Reuse one path scratch
buffer with the existing Path::join semantics. Look up exact paths and
cached aliases by borrowed path; copy a cache key only after its entry
and byte budgets admit it. Preserve exact/canonical precedence,
positive and negative alias resolution, import limits and findings.
No measured RSS or throughput improvement is claimed.

**Verification:** [Doctor Focused Tests run 51800798091](https://github.com/RusTokRs/RusTok/actions/runs/51800798091)
(job 160143305232) on `feb739f7cc6a9fe5346ae63a2c62a7a55d588e24`
passed Doctor formatting and exactly three tests with zero failures:
`compiler::tests::cargo_span_lookup_reuses_relative_storage_and_retains_only_cached_keys`,
`compiler::tests::cargo_alias_cache_accounts_paths_and_slots_without_changing_resolution`,
and `cargo_diagnostics_normalize_aliases_and_preserve_parallel_report_order`.
The new control verifies storage reuse for ordinary relative paths,
joining parity for absolute and empty paths and Unicode, and independence
of admitted alias keys from subsequent scratch changes. Existing cache
budget and parallel report-order controls pass. Test commands took about
24 seconds including compilation. Automatic Rust Formatting and Repository
Ruleset Contract passed. No full package/workspace tests, Clippy,
local build or external analyzer was manually initiated.

### D09: reuse bounded Git blob batch header storage — 2026-12-25

Input main `8dd13907bd7df9e94d17f56c688c067175e40385`.
Each Git blob batch request formerly allocated a fresh String for its
response header. Keep one 128-byte-capacity header buffer per lazy
reader and clear it before every bounded read. Preserve the existing
128-byte read limit, UTF-8 and object identity checks, size admission,
complete payload and separator validation, and child cleanup.
No measured RSS or throughput improvement is claimed.

**Verification:** [Doctor Focused Tests run 51802704763](https://github.com/RusTokRs/RusTok/actions/runs/51802704763)
(job 160149370589) on `9a6f80fbae72315ae8f9381ec6551388d2dc73ec`
passed Doctor formatting and exactly three tests with zero failures:
`discovery::tests::git_batch_reuses_bounded_header_storage_across_blob_frames`,
`discovery::tests::git_batch_consumer_error_aborts_unread_frame`,
and `staged_scan_uses_index_blobs_and_patches_them`.
The new real-Git control verifies unchanged buffer storage and correct
header identity across empty, normal and Unicode/CRLF blob frames.
Existing unread-frame cleanup and staged patch controls pass. Test
commands took about 18 seconds including compilation. Automatic Rust
Formatting and Repository Ruleset Contract passed. No full
package/workspace tests, Clippy, local build or external analyzer
was manually initiated.

### D09: reserve admitted Git blob payload size — 2026-12-25

Input main `2b4f691a8f57c3036d98f8e049f80d9731e78297`.
Bounded Git source reads previously grew an initially empty byte
vector despite knowing the declared blob size. Pass the admitted
size to the bounded consumer and use fallible exact reservation before
reading the complete frame. Streaming consumers still ignore the size
and retain their streaming behavior. Preserve the header and source
limits, incomplete-frame and separator checks, and cleanup/restart for
skipped oversized blobs. No measured RSS or throughput improvement is
claimed.

**Verification:** [Doctor Focused Tests run 51803327636](https://github.com/RusTokRs/RusTok/actions/runs/51803327636)
(job 160151368592) on `f0a53716fa8227395ddc4a327cf3cb9d74986633`
passed Doctor formatting and exactly three tests with zero failures:
`discovery::tests::git_batch_reuses_bounded_header_storage_across_blob_frames`,
`discovery::tests::bounded_git_blob_reads_reserve_declared_payload_and_recover_after_skip`,
and `oversized_git_blob_does_not_poison_following_index_or_baseline_reads`.
The real-Git control compares returned buffer capacity with a single
size-based reservation for empty, small and larger admitted payloads,
and checks that over-limit frames are skipped and later reads recover.
Existing header reuse and oversized snapshot controls pass. Initial
run 51803174184 stopped at formatting before compiling; a formatting-only
correction repeated the exact set. Test commands took about 22 seconds
including compilation. Repository Ruleset Contract passed; automatic
workspace Rust Formatting was cancelled. No full package/workspace
tests, Clippy, local build or external analyzer was manually initiated.

### D09: cap working-file buffer reservation during growth — 2026-12-25

Input main `c547ddf035d98b7b44339a00d4c838031f13d30a`.
Working-file admission previously bounded the bytes read, but generic
vector growth could request capacity beyond the payload limit. Reserve
the admitted metadata length as a hint, then grow with fallible exact
reservations capped at the input limit. Reject an over-limit metadata
length before consuming and read no more than the remaining limit plus
one byte if the file grows. Preserve regular-file admission, interrupted
read handling, exact-limit acceptance, and existing skip/error reporting.
This bounds requested capacity, not process RSS or independently measured
throughput.

**Verification:** [Doctor Focused Tests run 51803959109](https://github.com/RusTokRs/RusTok/actions/runs/51803959109)
(job 160153355615) on `335ff68a275a23a5d7f54d5477642db225c205c2`
passed Doctor formatting and exactly three tests with zero failures:
`discovery::tests::working_payload_bounds_growth_beyond_metadata_hint`,
`discovery::tests::working_readers_require_regular_files_before_consuming`,
and `oversized_inputs_preserve_other_findings_and_mark_lexical_skip`.
The new control checks complete payload and bounded capacity across
zero, smaller and exact size hints; over-limit growth consumes only
the permitted extra byte, oversized metadata consumes nothing, and
empty input requires no allocation. Existing regular-file and oversized
input/report-status controls pass. Test commands took about 24 seconds
including compilation. Automatic Rust Formatting and Repository Ruleset
Contract passed. No full package/workspace tests, Clippy, local build
or external analyzer was manually initiated.

### D09: bound Cargo physical-record buffer capacity — 2026-12-25

Input main `6bfbf550d36dcdf21e5e5d9b4eec353f75e6d93e`.
Cargo JSONL capture already limited physical records and total input,
but generic vector growth could request excess capacity and retained the
additional overflow probe byte. Read buffered chunks into the reusable
record vector with fallible exact reservations capped at the active
limit. Consume at most one extra byte for overflow detection without
retaining it. Preserve newline framing, exact-size unterminated final
records, ignored/blank record accounting, error priority, complete
capture validation and all retained evidence limits. This bounds
requested capacity, not measured RSS or throughput.

**Verification:** [Doctor Focused Tests run 51805760357](https://github.com/RusTokRs/RusTok/actions/runs/51805760357)
(job 160159063995) on `c527a975808833cde87b7e82c378e6b051ca0cb2`
passed Doctor formatting and exactly three tests with zero failures:
`compiler::tests::cargo_record_buffer_caps_growth_and_does_not_retain_probe_byte`,
`compiler::tests::cargo_import_caps_total_bytes_and_physical_records`,
and `cargo_diagnostics_reject_oversized_records_before_writing_reports`.
The new chunked-input control checks exact-limit, blank, overflow,
unterminated, empty and zero-limit records, reuse and bounded buffer
capacity, and consumption of only the extra probe byte. Existing total
capture and physical-record budget controls and no-partial-report
integration pass. Test commands took about 23 seconds including
compilation. Automatic Rust Formatting and Repository Ruleset Contract
passed. No full package/workspace tests, Clippy, local build or external
analyzer was manually initiated.

### D09: share bounded physical-line admission with hotspots — 2026-12-25

Input main `d02a4238b60f0a6c6621ddfb268952aeb474cc8a`.
Move bounded physical-line reading to discovery and reuse it for both
Cargo records (cleared individually) and the accumulated hotspots
header. Cap requested buffer capacity at the existing 2 MiB header
limit without retaining the overflow probe byte. An exact-size header
ending at the twentieth newline still permits streaming the body.
Preserve UTF-8 validation, complete header admission, generated-file
classification, line counts, Cargo record limits and error reporting.
No measured RSS or throughput improvement is claimed.

**Verification:** [Doctor Focused Tests run 51806605263](https://github.com/RusTokRs/RusTok/actions/runs/51806605263)
(job 160161753874) on `7cacf535c4dab8a9dc77e31851e9d6ed4fe76023`
passed Doctor formatting and exactly three tests with zero failures:
`hotspots::tests::complete_generated_header_is_required_within_byte_limit`,
`compiler::tests::cargo_record_buffer_caps_growth_and_does_not_retain_probe_byte`,
and `hotspots_stream_long_body_lines_and_fail_closed_on_large_headers`.
The header control checks bounded capacity and consumption of the probe,
an exact-size twenty-line header followed by a streamed body, and
rejection of an oversized header. Existing Cargo framing and hotspots
long-body controls pass. Test commands took about 18 seconds including
compilation, excluding runner queue time. Automatic Rust Formatting
passed; Repository Ruleset Contract was still pending at verification.
Concurrent owner changes were retained. No full package/workspace tests,
Clippy, local build or external analyzer was manually initiated.

### D09: account retained source buffer capacity — 2026-12-25

Input main `edfaaba52619901b1af961c431e312fbb1553f5b`.
After source admission the read/wait permit formerly shrank to the
text length, even if a short read or buffer growth left additional
allocated capacity. Shrink to the owned String capacity instead.
Lexical/AST work remains weighted by admitted text length; the
four-read admission envelope, floor, release order and findings
remain unchanged. This is logical buffer accounting, not measured
RSS or throughput.

**Verification:** [Doctor Focused Tests run 51809445144](https://github.com/RusTokRs/RusTok/actions/runs/51809445144)
(job 160170774421) on `393b6ba804b8e59e5ca839bcb8070214384e9d7c`
passed Doctor formatting and exactly three tests with zero failures:
`cli::scan_worker_tests::buffered_source_admission_charges_retained_capacity_not_short_read_length`,
`cli::scan_worker_tests::buffered_source_admission_reserves_before_read_and_releases_unused_payload`,
and `weighted_admission_preserves_heavy_index_and_baseline_reports`.
The new control checks a short string with 256 KiB allocated capacity,
the independent parsing floor, and reservation release. Existing
wait/release and heavy staged/baseline report parity controls pass.
Test commands took about 46 seconds including compilation, excluding
runner queue time. Automatic Rust Formatting passed; Repository
Ruleset Contract was cancelled. No full package/workspace tests,
Clippy, local build or external analyzer was manually initiated.

### D09: retain patch source buffer capacity in report accounting — 2026-12-25

Input main `e416598c54557a790b49340d98537676c8e5d250`.
Source buffers retained for advisory patch generation are moved from
the read/wait permit to aggregate report retention. The report budget
formerly charged only the text length, dropping the spare-capacity
charge while the allocation was still owned. Account its String
capacity and the existing copied path charge before releasing the
read/wait reservation. Preserve findings, patch bytes and existing
aggregate budget semantics. This is logical buffer accounting, not
measured RSS or throughput.

**Verification:** [Doctor Focused Tests run 51810423379](https://github.com/RusTokRs/RusTok/actions/runs/51810423379)
(job 160173921463) on `27992c5d5d828c46650da22c06deadc75c484c0b`
passed Doctor formatting and exactly three tests with zero failures:
`cli::scan_worker_tests::retained_report_accounts_compiler_evidence_patch_source_and_failures`,
`cli::scan_worker_tests::retained_report_budget_accepts_exact_concurrent_total_and_stays_exhausted`,
and `parallel_only_new_preserves_baseline_counts_filters_and_patch_bytes`.
The expanded unit control checks a short source with 256 KiB capacity,
exact retained report budget admission and rejection at one byte less;
existing compiler evidence, failure accounting, concurrent admission,
baseline and patch parity controls pass. Test commands took about
24 seconds including compilation. Automatic Rust Formatting and Repository
Ruleset Contract passed. No full package/workspace tests, Clippy,
local build or external analyzer was manually initiated.

### D09: account retained finding slots and owned text capacities — 2026-12-25

Input main `01eb6e06225bb820cb709e0a0d108e6f93994ab6`.
Aggregate report retention formerly charged only initialized finding
slots and text lengths. Charge spare vector slots after filtering, the
owned capacity of finding strings (including optional fixes and compiler
codes) and AST failure strings. The pre-materialization native/compiler
finding estimates remain length-based; the aggregate limit and sticky
rejection behavior remain unchanged. Preserve diagnostic content and
report schemas. This is logical retained-buffer accounting, not measured
RSS or throughput.

**Verification:** [Doctor Focused Tests run 51811416870](https://github.com/RusTokRs/RusTok/actions/runs/51811416870)
(job 160177073806) on `762781b616a093530ae0b686fca5c3ec2652fc62`
passed Doctor formatting and exactly three tests with zero failures:
`cli::scan_worker_tests::retained_report_accounts_spare_finding_slots_and_owned_text_capacity`,
`cli::scan_worker_tests::retained_report_accounts_compiler_evidence_patch_source_and_failures`,
and `parallel_only_new_preserves_baseline_counts_filters_and_patch_bytes`.
The new control checks spare finding slots, strings including compiler
code and failure details with excess capacity, exact budget acceptance
and rejection one byte below. Existing patch source and evidence
accounting, baseline/patch output parity pass. Test commands took about
42 seconds including compilation. Automatic Rust Formatting and
Repository Ruleset Contract passed. No full package/workspace tests,
Clippy, local build or external analyzer was manually initiated.

### D09: account retained Cargo observation capacities — 2026-12-25

Input main `af92b4ba6c910c3f5e96b692347db6040c8a6216`.
Charge the owned capacities of observation lint codes, retained source
line strings and their vector slots, using saturating arithmetic.
Observation identity remains content-based. The initial focused run
(51811903719) on `653fbb0623080b63a38e550c062729de4ae6645c`
passed formatting and the new capacity unit but the exact file-group
budget control exposed spare slots inherited from the transient
SpanLine vector. Allocate the retained String slots explicitly instead
of reusing that larger temporary allocation. Preserve existing
observation/file-group limits, duplicate/conflict identity and reports.
No measured RSS or throughput improvement is claimed.

**Verification:** [Doctor Focused Tests run 51812186979](https://github.com/RusTokRs/RusTok/actions/runs/51812186979)
(job 160179542055) on `83076d996ad0115e429cb1bd2fa42dd90e63c0c9`
passed Doctor formatting and exactly three tests with zero failures:
`compiler::tests::cargo_import_accounts_for_retained_file_groups_once`,
`compiler::tests::cargo_observation_evidence_charges_spare_slots_and_string_capacity`,
and `cargo_diagnostics_join_selected_sources_and_existing_reports`.
The controls check actual spare slots and string capacities without
changing observation equality, exact file-group budget admission and
compact retained line slots, and joined diagnostic reports.
Test commands took about 16 seconds including compilation, excluding
queue time. Repository Ruleset Contract passed; automatic workspace
Rust Formatting was pending at verification. Concurrent owner changes
were retained. No full package/workspace tests, Clippy, local build
or external analyzer was manually initiated.

### D09: reuse and reserve aggregate finding storage — 2026-12-25

Input main `6c5d198c56b1fa5e7c84b45c9e69c6a8f16cbf0f`.
The final report formerly appended per-file findings to an empty
geometrically growing vector. Compute the admitted total with checked
arithmetic, reuse the first nonempty per-file vector (earlier groups
are empty), and fallibly reserve the exact remaining slots if needed.
Preserve original report order, finding identity, error and patch
source handling. No measured RSS or throughput improvement is claimed.

**Verification:** [Doctor Focused Tests run 51813380912](https://github.com/RusTokRs/RusTok/actions/runs/51813380912)
(job 160183333875) on `5f00900b5594083401e006515ede19888521890b`
passed Doctor formatting and exactly three tests with zero failures:
`cli::scan_worker_tests::aggregate_findings_reuses_first_nonempty_storage_and_preserves_order`,
`cli::scan_worker_tests::retained_report_accounts_spare_finding_slots_and_owned_text_capacity`,
and `parallel_only_new_preserves_baseline_counts_filters_and_patch_bytes`.
The new unit checks leading empty groups, reuse of preallocated storage,
reservation of remaining slots, an empty aggregate and stable ordering.
Existing report-capacity and baseline/patch parity controls pass.
Test commands took about 52 seconds including compilation, excluding
runner queue time. Automatic workspace Rust Formatting failed on existing
non-Doctor files in server, distribution and search; Repository Ruleset
Contract was cancelled. No full package/workspace tests, Clippy,
local build or external analyzer was manually initiated.

### D09: collect AST failures in one reserved buffer — 2026-12-25

Input main `e92662cc7538365abb8d051a77ab936993ac8925`.
The CLI previously built separate baseline and current failure vectors,
then extended one with the other. Count admitted failures, fallibly
reserve their total slots, and move baseline failures first and current
failures second, preserving each snapshot's target order. Track only
unadmitted current sources for the imported Cargo report gate. Preserve
failure messages, report schemas, exit semantics and patch handling.
No measured RSS or throughput improvement is claimed.

**Verification:** [Doctor Focused Tests run 51815871910](https://github.com/RusTokRs/RusTok/actions/runs/51815871910)
(job 160191304741) on `7694e6f15d4c5ad069787ddf9e2b38372ea0a1a8`
passed Doctor formatting and exactly three tests with zero failures:
`cli::scan_worker_tests::ast_failures_preserve_baseline_first_order_and_current_admission_flag`,
`delimiter_depth_failure_distinguishes_git_baseline_and_staged_source`,
and `cargo_diagnostics_fail_closed_for_unadmitted_source`.
The new control checks baseline-first order, exact reserved capacity,
ownership transfer, no failures and the current-only admission flag.
Existing staged/baseline differentiation and incomplete Cargo source
controls pass. Test commands took about 25 seconds including
compilation. Repository Ruleset Contract passed; automatic workspace
Rust Formatting failed while scoped Doctor formatting passed. Concurrent
owner changes were retained. No full package/workspace tests, Clippy,
local build or external analyzer was manually initiated.

### D09: share a compact patch suggestion index — 2026-12-25

Input main `c767840905f3568ec36b89aab1605b71199e2f7b`.
Patch preparation previously retained a map of separately grown
per-file suggestion vectors. Build one fallibly reserved borrowed
suggestion index, sort stably by file and line, and reference contiguous
ranges from the prepared file records. Keep original order within
equal locations, full preflight before report writes, working/staged
path checks and the existing patch bytes. No measured RSS or
throughput improvement is claimed.

**Verification:** [Doctor Focused Tests run 51817145702](https://github.com/RusTokRs/RusTok/actions/runs/51817145702)
(job 160195384526) on `9ca35dc67c7f8f395789a7f2d993e84f64986efb`
passed Doctor formatting and exactly three tests with zero failures:
`report::tests::patch_groups_share_index_and_preserve_interleaved_same_line_order`,
`patch_rejects_working_tree_symlinks_but_preserves_staged_blob_semantics`,
and `parallel_only_new_preserves_baseline_counts_filters_and_patch_bytes`.
The new control checks interleaved files, tied lines, omission of a
finding without a suggestion, shared index ranges and exact patch
bytes. Existing working/staged preflight and baseline/patch parity
controls pass. Test commands took about 16 seconds including
compilation. Repository Ruleset Contract passed; automatic workspace
Rust Formatting was still running at inspection. No full
package/workspace tests, Clippy, local build or external analyzer was
manually initiated.

### D09: use one ordered Markdown finding index — 2026-12-25

Input main `9e6ca7dd5002b886628b16476cda814d50195d62`.
Markdown reports every finding and formerly built a separate owned
reference vector for each pattern group. Reserve a single borrowed
index and stably sort by the existing group key (pattern, severity,
rule name). Write adjacent groups while preserving original row order
within each group and exact occurrence counts. The text projection
still retains only its ten displayed examples per group. No measured
RSS or throughput improvement is claimed.

**Verification:** [Doctor Focused Tests run 51817753583](https://github.com/RusTokRs/RusTok/actions/runs/51817753583)
(job 160197320012) on `6cfec42eadb05f8685b0e5a9ab2ac4d4fda9a966`
passed Doctor formatting and exactly three tests with zero failures:
`report::tests::text_groups_retain_only_displayed_examples_and_exact_counts`,
`report::tests::markdown_index_preserves_group_order_and_original_tied_rows`,
and `markdown_and_csv_include_every_json_finding_in_a_dense_parallel_scan`.
The new control compares the flat index with the previous grouping
contract for interleaved patterns, severities and rule names, and
verifies row ordering and occurrence counts. The dense 1,536-finding
serial/parallel report parity and bounded text examples controls pass.
Initial run 51817588139 stopped at rustfmt before compilation; the
formatting-only correction repeated the exact set. Test commands
took about 18 seconds including compilation. Repository Ruleset
Contract passed; automatic workspace Rust Formatting failed while
scoped Doctor formatting passed. No full package/workspace tests,
Clippy, local build or external analyzer was manually initiated.

### D09: reuse working-file path storage in source readers — 2026-12-25

Input main `2658aec82ca22234a6a45a32161b3408f319d1f6`.
Working source readers previously allocated a joined PathBuf for each
bounded or streaming read. Move the existing diagnostic path scratch
helper into discovery and keep one reusable scratch path per source
reader. Preserve relative and absolute Path::join semantics, regular
file checks, source limits, lazy Git batch handling and diagnostic
alias-cache ownership. No measured RSS or throughput improvement
is claimed.

**Verification:** [Doctor Focused Tests run 51818667760](https://github.com/RusTokRs/RusTok/actions/runs/51818667760)
(job 160200238195) on `9459a1c45f1749b6cfa41eba0ca3d3173871418f`
passed Doctor formatting and exactly three tests with zero failures:
`discovery::tests::source_reader_reuses_working_path_across_bounded_and_streaming_reads`,
`compiler::tests::cargo_span_lookup_reuses_relative_storage_and_retains_only_cached_keys`,
and `hotspots_validate_working_file_bodies_and_count_physical_lines`.
The real-file unit verifies reused storage between bounded and streaming
reads, absolute path parity, correct read contents and no Git batch
for working files. Existing diagnostic alias identity and streaming
hotspots validation controls pass. Test commands took about 21 seconds
including compilation. Repository Ruleset Contract passed; automatic
workspace Rust Formatting failed while scoped Doctor formatting passed.
No full package/workspace tests, Clippy, local build or external
analyzer was manually initiated.

### D09: reuse source readers for working manifest lookup — 2026-12-25

Input main `f9457bcae4e2cef58be30b4c7ff83bd24817f58b`.
Working Cargo.toml lookups formerly constructed a temporary Target
and SourceReader and joined the same path for regular-file admission
and reading. Use the existing SourceReader across each manifest
inventory pass and its joined path for both operations. Share UTF-8
decoding with other bounded source reads. Preserve missing/nonregular
manifest behavior, symlink handling, input limits, error context,
manifest identity and lazy Git snapshot reading. No measured RSS
or throughput improvement is claimed.

**Verification:** [Doctor Focused Tests run 51819397903](https://github.com/RusTokRs/RusTok/actions/runs/51819397903)
(job 160202554607) on `30ef02fb880a315511e46a634d44167167d95f4c`
passed Doctor formatting and exactly three tests with zero failures:
`discovery::tests::working_manifest_reader_reuses_paths_and_preserves_admission`,
`deep_working_manifest_lookup_does_not_copy_missing_ancestor_paths`,
and `crate_selection_uses_package_names_and_rejects_non_packages`.
The real-file control checks reused path storage, missing and directory
paths, Unix symlink absence, invalid UTF-8 and no working-file Git batch.
Existing deep ancestor and crate selection controls pass. Test commands
took about 26 seconds including compilation. Repository Ruleset Contract
passed; automatic workspace Rust Formatting failed while scoped Doctor
formatting passed. Concurrent owner changes were retained. No full
package/workspace tests, Clippy, local build or external analyzer
was manually initiated.

### D09: reuse working-file probe paths during Git selection — 2026-12-25

Input main `a7f7511bee29737f58ce7a34ab7b470eb2d95c93`.
Working-tree Git selections previously joined a new PathBuf for each
regular-file check. Reuse one transient joined path during changed
selection and baseline expansion, without caching filesystem metadata.
Preserve working-file and symlink semantics, missing/not-a-directory
handling, literal path identities, manifest boundaries and Git
selection budgets. No measured RSS or throughput improvement is
claimed.

**Verification:** [Doctor Focused Tests run 51820137866](https://github.com/RusTokRs/RusTok/actions/runs/51820137866)
(job 160204928603) on `01ce7084aad3c33dcf7cb5b7cf544960a782012f`
passed Doctor formatting and exactly three tests with zero failures:
`discovery::tests::working_file_probe_reuses_paths_without_caching_file_state`,
`manifest_only_baseline_skips_removed_directories_replaced_with_files`,
and `baseline_skips_unused_history_without_losing_untracked_predecessors`.
The real-file control verifies scratch storage reuse, absolute joining,
missing/nonregular and not-a-directory paths, refreshed file state
and Unix symlink exclusion. Existing manifest expansion and untracked
predecessor controls pass. Test commands took about 24 seconds
including compilation. Repository Ruleset Contract passed; automatic
workspace Rust Formatting failed while scoped Doctor formatting passed.
No full package/workspace tests, Clippy, local build or external
analyzer was manually initiated.

### D09: defer joining paths in filesystem walks — 2026-12-25

Input main `7fae601b0e33d34151f8fff071c2861b942bfcae`.
Filesystem discovery previously built a complete PathBuf for every
directory entry, including irrelevant files and excluded directories.
Inspect file type and final name first; join only admitted directory
paths and use shared scratch storage for candidate Rust paths. Retain
owned paths only through the existing selection budget. Preserve
explicit-path behavior, exact extension and excluded-directory names,
nonregular entry handling and sorted target identity. No measured
RSS or throughput improvement is claimed.

**Verification:** [Doctor Focused Tests run 51820786406](https://github.com/RusTokRs/RusTok/actions/runs/51820786406)
(job 160207007500) on `55bf5cd732fb2a757dc224d59a21aac5afdfcadb`
passed Doctor formatting and exactly three tests with zero failures:
`discovery::tests::filesystem_walk_preserves_extension_and_directory_selection`,
`discovery::tests::filesystem_selection_budget_charges_unique_targets_and_pending_directories`,
and `hotspots_rank_selected_files_and_exclude_generated_and_vendored`.
The new real-tree control checks nested directories, exact extension
case, dot files, Unicode, excluded directory names, nonexcluded
similarly named directories and Unix symlinks. Existing path budget
and hotspots ranking controls pass. Test commands took about 25 seconds
including compilation. Repository Ruleset Contract passed; automatic
workspace Rust Formatting was cancelled. No full package/workspace
tests, Clippy, local build or external analyzer was manually initiated.

### D09: reuse standalone package inventory paths — 2026-12-25

Input main `87c4901d716933a3a16e7b902ce28e6405ca799c`.
Standalone package inventory previously joined each directory entry path
before checking its type, then allocated another path for each manifest.
Check entry type first; reuse candidate and manifest path buffers across
the inventory, retaining owned package paths only through the existing
inventory budget. Preserve workspace metadata precedence, manifest
admission and parsing, symlink directory exclusion, exact package name
resolution and error paths. No measured RSS or throughput improvement
is claimed.

**Verification:** [Doctor Focused Tests run 51821488682](https://github.com/RusTokRs/RusTok/actions/runs/51821488682)
(job 160209238619) on `4c6f53f76ad733b02ee36735aa402f3b98215ec1`
passed Doctor formatting and exactly three tests with zero failures:
`standalone_crate_inventory_preserves_directory_and_manifest_selection`,
`crate_selection_uses_package_names_and_rejects_non_packages`,
and `ambiguous_crate_selection_reports_only_ten_examples`.
The new CLI fixture covers standalone packages across inventory bases,
long and short paths, files, missing manifests, manifests without
package names and Unix symlink directories. Workspace and ambiguity
controls pass. Test commands took about 10 seconds including compilation.
Automatic workspace Rust Formatting and Repository Ruleset Contract
were cancelled. Concurrent owner changes were retained. No full
package/workspace tests, Clippy, local build or external analyzer
was manually initiated.

### D09: reduce crate resolution temporary allocations — 2026-12-25

Input main `5ee28714272627ef5559ed8115549ddb25d77179`.
Compare the optional rustok- prefix by borrowing package name text,
hold the first ten matching paths in fixed-size stack storage, and
append their displayed values directly to the ambiguity message.
Preserve exact/prefixed match precedence, sorted examples, exact
omitted count and missing-name errors. No measured RSS or throughput
improvement is claimed.

**Verification:** [Doctor Focused Tests run 51821921142](https://github.com/RusTokRs/RusTok/actions/runs/51821921142)
(job 160210639095) on `ed750562faaa893f6fa8928a7211931fd6b0fcf2`
passed Doctor formatting and exactly three tests with zero failures:
`discovery::tests::crate_resolution_limits_ambiguity_examples_and_preserves_exact_priority`,
`ambiguous_crate_selection_reports_only_ten_examples`, and
`standalone_crate_inventory_preserves_directory_and_manifest_selection`.
The extended unit control checks exactly ten examples without an omitted
suffix, Unicode names and nested rustok- prefixes. CLI ambiguity and
standalone inventory controls pass. Test commands took about 24 seconds
including compilation. Automatic workspace Rust Formatting and Repository
Ruleset Contract were cancelled. No full package/workspace tests, Clippy,
local build or external analyzer was manually initiated.

### D09: copy ordinary text report prefixes directly — 2026-12-25

Input main `4dcda5d4a3b3dc1784703894aaef12b8999054d4`.
Text report escaping previously scanned the ordinary prefix a second
time when a display control occurred. Locate the first control at a
UTF-8 boundary, copy the unchanged prefix as a slice, and escape only
the remaining characters. Keep plain strings borrowed and preserve
the shared display-control predicate, exact rendered text and
machine-readable report semantics. No measured throughput improvement
is claimed.

**Verification:** [Doctor Focused Tests run 51823050003](https://github.com/RusTokRs/RusTok/actions/runs/51823050003)
(job 160214220711) on `99b04eebd7edb0b974bc3279f0bafd4cee753864`
passed Doctor formatting and exactly three tests with zero failures:
`report::tests::human_report_values_escape_controls`,
`text_reports_keep_untrusted_path_data_on_one_line`, and
`markdown_escapes_unusual_source_paths`.
The extended unit control covers empty values, leading and trailing
controls, and a long multibyte prefix containing ordinary punctuation.
CLI text and Markdown rendering controls pass. Test commands took about
18 seconds including compilation. Automatic workspace Rust Formatting
and Repository Ruleset Contract were cancelled. No full package/workspace
tests, Clippy, local build or external analyzer was manually initiated.

### D09: account retained manifest dependency string capacity — 2026-12-25

Input main `9e4542a360c26d4f8943f81b5441e6fcbd919ab4`.
Dependency normalization previously allocated a replacement string even
when its owned name contained no hyphens. Retain already normalized
keys directly, and charge their actual string capacity rather than
length to the existing 32 MiB manifest context accounting envelope.
Preserve hyphen normalization, target-specific dependency merging,
normal dependency precedence, shared snapshot budget and negative
lookup release. This is retained storage accounting, not an RSS cap.

**Verification:** [Doctor Focused Tests run 51823660397](https://github.com/RusTokRs/RusTok/actions/runs/51823660397)
(job 160216182155) on `c1743d8c3aa56883a07e6b3dac7af5be7241a01a`
passed Doctor formatting and exactly three tests with zero failures:
`cli::scan_worker_tests::manifest_context_accounts_retained_dependency_capacity`,
`cli::scan_worker_tests::manifest_context_budget_shares_snapshots_and_releases_negative_cache`,
and `strict_dev_dependency_gate_distinguishes_grouped_imports_from_nested_modules`.
The new control checks an overallocated dependency name, exact and
one-byte-insufficient budgets, duplicate normalized dependency names
and target-specific dev dependencies. Existing snapshot and CLI controls
pass. Test commands took about 19 seconds including compilation. Automatic
workspace Rust Formatting and Repository Ruleset Contract were cancelled.
No full package/workspace tests, Clippy, local build or external analyzer
was manually initiated.

### D09: eliminate the intermediate normal dependency set — 2026-12-25

Input main `8b18f258cf0ecbdadc36c9d8311431c49042b487`.
Manifest parsing previously built two normalized dependency sets before
taking their difference. Collect all dev names first, then remove normal
names directly across the root and every target-specific table. Return
early when the dev inventory is empty, after complete manifest parsing.
Preserve aliases by local key, normalization, deduplication and normal
dependency precedence regardless of table order. No measured RSS or
throughput improvement is claimed.

**Verification:** [Doctor Focused Tests run 51824233922](https://github.com/RusTokRs/RusTok/actions/runs/51824233922)
(job 160217989032) on `925dca98441fa97be032b412b661d711b6d38e19`
passed Doctor formatting and exactly three tests with zero failures:
`hygiene::manifest_tests::normal_dependencies_remove_dev_names_across_all_target_tables`,
`cli::scan_worker_tests::manifest_context_accounts_retained_dependency_capacity`,
and `strict_dev_dependency_gate_distinguishes_grouped_imports_from_nested_modules`.
The new fixture verifies cross-target and root precedence, normalized
duplicates, renamed dependencies, normal-only and fully shared manifests.
Existing capacity and CLI controls pass. Test commands took about 19 seconds
including compilation. Repository Ruleset Contract passed; automatic
workspace Rust Formatting failed while Doctor formatting passed.
Concurrent owner changes were retained. No full package/workspace tests,
Clippy, local build or external analyzer was manually initiated.

### D09: aggregate scorecard by consecutive file findings — 2026-12-25

Input main `d2533b4bbc936f5abd716d8da8fc35c2058057f3`.
The text scorecard previously resolved the module and count map entry
for every finding. Reuse that entry for each consecutive run of the
same file; interleaved files remain valid and counts merge by module.
Use in-place unstable ranking because the module name is a unique final
tie breaker. Preserve all severity and confidence counts and exact
ranking order. No measured RSS or throughput improvement is claimed.

**Verification:** [Doctor Focused Tests run 51824704941](https://github.com/RusTokRs/RusTok/actions/runs/51824704941)
(job 160219477412) on `89decc38903e836c29f25dbc88383859436a1080`
passed Doctor formatting and exactly three tests with zero failures:
`report::tests::scorecard_groups_consecutive_files_and_preserves_rank_order`,
`report::tests::text_groups_retain_only_displayed_examples_and_exact_counts`,
and `report_groups_do_not_mislabel_mixed_severity_for_one_pattern`.
The new control covers consecutive and interleaved files, different files
in one module, root fallback, severity/confidence counts, lexical tie
order, reversed and empty input. Existing text grouping and mixed
severity controls pass. Test commands took about 26 seconds including
compilation. Automatic workspace Rust Formatting and Repository Ruleset
Contract were cancelled. No full package/workspace tests, Clippy, local
build or external analyzer was manually initiated.

### D09: aggregate contiguous text report finding groups — 2026-12-25

Input main `83ea9e145284164e27eb05469a09aa5d46266101`.
Text report aggregation previously looked up the same group map entry
for every finding. Aggregate contiguous runs of the complete group key,
count every occurrence, and append only enough examples to fill the
existing display limit. Interleaved groups retain original example
order, distinct pattern/severity/rule names, exact counts and omission
messages. No measured RSS or throughput improvement is claimed.

**Verification:** [Doctor Focused Tests run 51825019296](https://github.com/RusTokRs/RusTok/actions/runs/51825019296)
(job 160220480995) on `63d7b200fd73c2d7231ca5dccb3941b67f073f88`
passed Doctor formatting and exactly three tests with zero failures:
`report::tests::text_groups_retain_only_displayed_examples_and_exact_counts`,
`report::tests::markdown_index_preserves_group_order_and_original_tied_rows`,
and `report_groups_do_not_mislabel_mixed_severity_for_one_pattern`.
The extended control covers interleaved complete keys, partial and zero
example limits, exact counts and source order. Markdown and mixed severity
controls pass. Test commands took about 19 seconds including compilation.
Repository Ruleset Contract passed; automatic workspace Rust Formatting
was still running at verification. Concurrent owner changes were retained.
No full package/workspace tests, Clippy, local build or external analyzer
was manually initiated.

### D09: borrow unchanged report paths in hotspots ranking — 2026-12-25

Input main `8951d3507996b4bef360b72b4c160b8444fa06f5`.
Hotspots previously duplicated each ranked path even when its report
spelling was already available in the selected target. Share a borrowing
path renderer that owns text only when lossy or platform separator
conversion is required; keep the existing owned renderer for other
consumers. Retain ranked paths as Cow values, preserving complete input
validation, heap ordering, selection and exact JSON/text spelling.
No measured RSS or throughput improvement is claimed.

**Verification:** [Doctor Focused Tests run 51825371737](https://github.com/RusTokRs/RusTok/actions/runs/51825371737)
(job 160221610880) on `f39d11741facab65ff30b5ed608dcc41fbe9ace0`
passed Doctor formatting and exactly three tests with zero failures:
`source::tests::report_path_cow_borrows_and_preserves_platform_separators`,
`hotspots_keeps_only_the_requested_prefix_with_stable_ties`,
and `hotspots_json_keeps_the_existing_pretty_report_bytes`.
The unit control checks borrowed Unicode, platform-specific separator
spelling and Unix lossy paths. Existing ranking and JSON byte controls
pass. Test commands took about 24 seconds including compilation.
Repository Ruleset Contract passed; automatic workspace Rust Formatting
failed while Doctor formatting passed. No full package/workspace tests,
Clippy, local build or external analyzer was manually initiated.

### D09: skip classification for lower-ranked hotspot path ties — 2026-12-25

Input main `3256020b2635b50686b15d8b25d0bf9e599a061f`.
Hotspots already rejects strictly shorter candidates before rendering
their paths. After path rendering, compare the first two ranking keys
(line count and reported path) before source/test classification. Only
a strictly worse pair can be rejected; exact ties still reach the full
tuple comparison. Preserve complete source validation before ranking,
exclusion counts and exact JSON/text ordering. No measured RSS or
throughput improvement is claimed.

**Verification:** [Doctor Focused Tests run 51826506209](https://github.com/RusTokRs/RusTok/actions/runs/51826506209)
(job 160225213446) on `aaa1e4c6cdcdda0d49a233337ad7f74cfad51130`
passed Doctor formatting and exactly three tests with zero failures:
`hotspots::tests::top_rank_prefilter_preserves_ties_and_unfilled_heaps`,
`hotspots_keeps_only_the_requested_prefix_with_stable_ties`,
and `hotspots_json_keeps_the_existing_pretty_report_bytes`.
The extended unit control covers shorter and longer entries, earlier,
equal and later paths, unfilled and zero-sized heaps. Existing CLI
ranking and exact JSON bytes pass. Test commands took about 24 seconds
including compilation. Automatic workspace Rust Formatting failed while
Doctor formatting passed; Repository Ruleset Contract was queued at
verification. No full package/workspace tests, Clippy, local build or
external analyzer was manually initiated.

### D09: count patch lines and detect newline convention together — 2026-12-25

Input main `405521f136ff14cd577ece5973b5c400b2b818ce`.
Patch rendering previously scanned the source separately for CRLF and
physical line count before emitting the header. Determine both from the
same split-inclusive line enumeration. Preserve the existing choice of
CRLF when any complete CRLF occurs, LF otherwise, exact physical counts,
missing final newline handling, and streamed advisory patch bytes.
No measured throughput improvement is claimed.

**Verification:** [Doctor Focused Tests run 51827896024](https://github.com/RusTokRs/RusTok/actions/runs/51827896024)
(job 160229662468) on `428ca34ac934094dbd4398fa208c7d11a8f141e4`
passed Doctor formatting and exactly three tests with zero failures:
`report::tests::patch_line_shape_preserves_physical_counts_and_newline_choice`,
`report::tests::patch_groups_share_index_and_preserve_interleaved_same_line_order`,
and `patch_preserves_crlf_and_missing_final_newline`.
The new control covers empty, LF, CRLF, mixed endings, lone CR and
Unicode with and without final newline. Existing exact patch bytes and
isolated Git apply controls pass. Test commands took about 24 seconds
including compilation. Repository Ruleset Contract passed; automatic
workspace Rust Formatting was still running at verification.
Concurrent owner changes were retained. No full package/workspace tests,
Clippy, local build or external analyzer was manually initiated.

### D09: reuse working patch preflight path storage — 2026-12-25

Input main `a1bb74a9f570bc0c663e45d054bd7675f45d2f66`.
Working-tree patch preparation previously allocated a fresh root path
for every file group. Reuse one transient path buffer, reset to the
repository root for each file. Every component is still checked with
fresh filesystem metadata; do not cache or relax admission checks.
Preserve staged blob semantics, missing file error paths, sorting
and advisory patch bytes. No measured RSS or throughput improvement
is claimed.

**Verification:** [Doctor Focused Tests run 51828520432](https://github.com/RusTokRs/RusTok/actions/runs/51828520432)
(job 160231667764) on `b5e575a48ae762a2aa39cc34191468b3c3638883`
passed Doctor formatting and exactly three tests with zero failures:
`report::tests::working_patch_preflight_reuses_path_across_distinct_files`,
`patch_rejects_working_tree_symlinks_but_preserves_staged_blob_semantics`,
and `patch_preserves_crlf_and_missing_final_newline`.
The new real-file control verifies nested and shorter paths, refreshed
missing-file admission and independent staged data. Existing symlink
checks and isolated Git apply controls pass. Test commands took about
16 seconds including compilation. Repository Ruleset Contract passed;
automatic workspace Rust Formatting was queued at verification.
No full package/workspace tests, Clippy, local build or external analyzer
was manually initiated.

### D09: standalone reacceptance after maintenance — 2026-12-25

At the maintainer's request, freeze speculative and isolated polish and
verify the shipped quality-scope acceptance again. The one-time
[Doctor Acceptance run 51830690829](https://github.com/RusTokRs/RusTok/actions/runs/51830690829)
(job 160238594438) on `3d05109ea9b1c1cb8e97bd515fdfa5be434e99c4`
passed scoped formatting but stopped at strict Clippy:
`clippy::byte_char_slices` in `report.rs`'s DiffPath separator.
Full package, corpus, PR-base and catalog steps were skipped, so this
run is not fresh acceptance evidence.

The correction `586dbeeda56b827940d290f3e86658b28fab5450` uses the
suggested equivalent byte string without suppressing the lint or
changing patch output. [Doctor Focused Tests run 51830980051](https://github.com/RusTokRs/RusTok/actions/runs/51830980051)
(job 160239497751) passed scoped formatting and exactly two tests:
`report::tests::patch_path_formatter_preserves_plain_and_octal_quoted_bytes`
and `patch_streams_quoted_unicode_paths_that_git_can_read`, both
one passed and zero failed. Test commands took about 41 seconds
including compilation. Repository Ruleset Contract passed; automatic
workspace Rust Formatting failed while Doctor formatting passed.
Strict Clippy and the full acceptance packet remain to be rerun with
maintainer approval. No workspace build or general CI was dispatched.

### D09: refresh moved owner controls after standalone acceptance — 2026-12-25

The approved second [Doctor Acceptance run 51831603059](https://github.com/RusTokRs/RusTok/actions/runs/51831603059)
(job 160241480788) on `e93f395b02a71d2e485ada4eda89f688f8269c3a`
passed Doctor formatting and strict Clippy. The library suite returned
432 passed / 3 failed / 5 ignored (440 tests); remaining package targets,
corpus, PR-base and catalog stages did not run. The three failures refer
to changed live owner source shapes: TenantLocaleCache migrated from
LocalCache::get to SnapshotCache::try_get_with inside get_or_load_with,
and the build worker materializer removed collect_materializer_output
in favor of its consolidated process runner. These are stale test-only
control assumptions, not evidence of defects in those owner modules.

`0cb3e7db1a01b2aa157b35bc3a6d1e2baf01742d` retains the historical
locale declaration/method and materializer join helper from accepted
revision `f0ba9d7f3af93b9a6609025779de66a01ddcae6c` as fixed
source excerpts. It preserves their previous assertions, checks
the current locale observer's explicit out-of-scope boundary, and
updates live negative controls to get_or_load_with and materialize,
retaining settle_for_shutdown. The executable scanner, rule set,
owner sources, and existing negative-control assertions are not modified.
An initial focused run stopped at formatting; the formatting-only
correction is included in the verified revision below.

**Verification:** [Doctor Focused Tests run 51832267961](https://github.com/RusTokRs/RusTok/actions/runs/51832267961)
(job 160243590934) on `5945ca021d6803c9d0d443835c8a1f9a7fb741b7` passed Doctor
formatting and exactly three tests with zero failures:
`hygiene::join_result_preview::join_result_retains_the_live_materializer_and_shutdown_controls`,
`hygiene::parity_preview::state_effect_owner_controls_do_not_report_documented_operations`,
and `hygiene::cache_generation_preview::locale_filter_observes_the_historical_immediate_option_filter`.
The test commands took about 15 seconds including compilation. Repository
Ruleset Contract passed; automatic workspace formatting was cancelled.
A fresh full acceptance is still outstanding. No other module, general
workspace build or external analyzer was initiated.

### D09: align CLI assertion with the existing baseline admission contract — 2026-12-25

The approved third [Doctor Acceptance run 51832987155](https://github.com/RusTokRs/RusTok/actions/runs/51832987155)
(job 160245917301) on `3909171aca7f7e25378df740676a7b0c0fba6073`
passed scoped formatting, strict Clippy and the full library suite:
435 passed / 0 failed / 5 ignored. CLI returned 199 passed / 1 failed /
1 ignored. The failing test expected the obsolete diagnostic
"requires hygiene with --diff REF or --changed"; the actual fixed
diagnostic includes both hygiene and security, consistent with the
documented selection contract. Exit status remained 2 and stdout empty.
Remaining integration targets, selected corpus, PR-base and catalog
checks were not reached.

Correction `af4e59f3b99913d7bf8e98ea60b11203884b5004` changes only the two stale expected diagnostic
strings and checks empty stdout; no CLI behavior or scanner rule changes.
[Doctor Focused Tests run 51833381051](https://github.com/RusTokRs/RusTok/actions/runs/51833381051)
(job 160247136776) passed scoped formatting and exactly
`only_new_requires_a_git_base_and_rejects_unpaired_compiler_diagnostics`
(1 passed / 0 failed, about 11 seconds including compilation).
Automatic workspace formatting failed while Doctor formatting passed;
Repository Ruleset Contract was cancelled. Full acceptance remains
outstanding. No general workspace build or other module changes.

### Verified state

- The first internal release was accepted on 2026-12-20 at `f2fb4367`.
  The standalone CLI, library and xtask share the default scanner. Git
  snapshot selection, new-finding baselines, report formats and deterministic
  worker behavior have focused acceptance evidence. PR gates distinguish
  high-confidence new findings from advisory or incomplete results. Doctor
  reports evidence and suggested review actions, never rewrites source.
- Historical main reference `5a9883dff48a77b0044180c8b49bb6dfdef66928`:
  actual coverage of its catalog reports **824 entries** (220 native source,
  10 compiler imports, 594 owner review). Seventy source IDs are deferred
  contract review, so 150 source IDs are eligible in ordinary quality
  reports. Compiler imports require appropriate evidence. Counts are
  inventory, not independent validation; owner-review entries are not a
  backlog of additional automated rules.
- [PR #4922](https://github.com/RusTokRs/RusTok/pull/4922) was manually
  integrated as `a36cedc1`; its Doctor job was 569 passed / 0 failed /
  6 ignored. [PR #4923](https://github.com/RusTokRs/RusTok/pull/4923),
  protecting Cargo.lock and Git metadata from report output, was
  merged normally as `5207d3a725d654b2a521cc0c9c14518e2ffaf563`. The
  [Doctor job on its prior head](https://github.com/RusTokRs/RusTok/actions/runs/51294060194/job/158452265297)
  passed **572 / 0 / 6**, including 108 named dataflow unit tests, and
  strict PR review found zero new findings. This is Doctor evidence,
  not overall repository CI or a new release decision.
- The next sequential batch, prepared at
  `d16824c518979dc179bdf9de74f729ea46c77f3b`, is integrated in main
  via [PR #4924](https://github.com/RusTokRs/RusTok/pull/4924) as
  `0590131b29c074d02c0d0287cbcae1aec4e1ec92`: three existing-rule
  maintenance changes, nine actual source-review observations
  (three metadata-only reads, four blocking helper calls, two
  quadratic Vec dedup paths), with typed negative/Clippy controls.
  Combined targeted run on that exact executable source passed five
  fixtures. Strict comparison against `3e8b2c71` checked four Rust
  files, omitted one existing finding, found zero new findings and
  parse failures, and returned identical JSON at one and four workers.
  Candidate catalog coverage: 220 source, 10 compiler, 592 owner review
  (older base). No new executable IDs, Product edits or manual full
  CI dispatch; earlier candidate counts above are historical.

### Integrated maintenance tranche and freeze — 2026-12-23

The maintainer approved integration and starting a fresh PR.
[PR #4925](https://github.com/RusTokRs/RusTok/pull/4925) was merged
normally as `924fbd161add7aa20deda6ffc82f17774d541223` with first parent
`414a57cf4d4b5c7ecd8b5c72b91e2723753df04e` and PR head
`b4bcfd7df16c76eaa8fc56b00fb310e2041d09de`. GitHub reports the merge
complete. The Doctor sources/tests, manifests, lock, toolchain, xtask and
Doctor workflow of the integrated revision match the final PR head.
The 24-file delta contains only Doctor, its CI helper/job, and the
canonical pattern catalog. Concurrent main owner changes were retained.

The last completed Doctor package evidence before integration is
[run 51384587086, job 158765091317](https://github.com/RusTokRs/RusTok/actions/runs/51384587086/job/158765091317):
actual shallow merge checkout `669ba5447cc1e528576060037f450f6b65f8d9ec`,
head `7eea2a1e5fff221688de438cb26e9fc4d4019316`, base
`a72648e438bc2732633e06a78853fcef936f7a27`. The locked package suite
passed **591 / 0 / 6** (331 library, 87 CLI, 143 hygiene, 30 logic);
the corrected PR-parent verifier and strict new-findings gate both passed.
This is exact earlier-head evidence, not a package suite on the final
`b4bcfd7` or the integrated revision. Automatic main CI on `924fbd1`
(run 51390066788, Doctor job 158783850457) was canceled as main advanced.
The latest main `887b9ade4b1eb1f6ccec21bf5642499f59161d54` has identical
Doctor, dependency, toolchain, xtask, workflow and selected Blog/Worker
corpus inputs; its automatic CI run 51390627836 was pending. No manual
workspace CI or package-wide test was dispatched.

Freeze the quality rule set for acceptance: 832 catalog entries,
219 native source rules (149 ordinary quality; 70 contract review),
11 compiler imports and 602 owner-review records. These are inventory
counts, not independent proof of defects. The old native format-append
matcher is owned by opt-in Clippy; no ID deleted. The maintenance tranche
retains reproducible witness/negative-control evidence, including the
Pages build-read failure and the confirmed compiler-overlap register.

**Current integrated local acceptance packet.** On exact
`924fbd161add7aa20deda6ffc82f17774d541223` use Rust/Cargo 1.100.1,
locked offline standalone release build and debug xtask build. Both
entry points produce byte-identical coverage JSON (832/219/11/602),
strict delta JSON against the actual first parent, and a representative
Module Build Worker scan (9 files; 14 findings; zero parse failures).
Workers 1/4 and xtask worker 4 agree; the strict delta returns **0**
for 17 Rust files, 14 matching baseline findings omitted, zero AST
failures and zero blocking findings. It retains three already documented
P2 heuristic `P-RUST-ERROR-TYPE-ERASURE` notices at
`src/discovery/index.rs:42/115/177`; these text-error boundary observations
are not newly inferred defects and do not require a blind conversion.
A fresh isolated Git fixture returns 0/1/2 for clean/advisory,
new high-confidence include, and malformed source, with identical
annotations at both entry points. A second isolated 24-file CRLF/
Unicode staged fixture produces 192 findings and zero AST failures,
identical JSON/CSV/Markdown/advisory patch at 1/4 workers and xtask,
successful `git apply --cached --check`, and leaves the intentionally
different working-tree file unchanged. No patch was applied.

Fresh isolated release timing on the current non-Product Blog source
(291 Rust files, 31 findings, zero AST failures), three runs per
worker count, byte-identical JSON across all nine runs. Wall-time
seconds and peak RSS KiB medians using monotonic time and wait4:

| Workers | Median wall seconds | Median peak RSS KiB |
| --- | ---: | ---: |
| 1 | 1.856 | 25,884 |
| 2 | 1.823 | 30,136 |
| 4 | 0.913 | 38,280 |

Sample range 0.747–2.502 s; cloud allocation and corpus changed since
the earlier rehearsal, so these are current measurements, not a
claimed improvement factor or a hard throughput gate. No Product
scan, app edits, package-wide test or manual full CI.

Immediately before the new PR, refreshed main to
`8285174345689edcf75f2d1370333fd1c1731902`; the relevant Doctor,
dependency, workflow/CI, xtask and selected Blog/Worker inputs are
unchanged from the tested integrated revision. Automatically triggered
CI run 51390869574 remained pending. Local quality acceptance is
recorded; exact integrated/equivalent package result remains
outstanding (D00.3 / quality-scope D09), without blocking maintenance
as the maintainer previously decided. Record a completed matching
Doctor job when available, not an unrelated workspace job or a
canceled run.

The next PR records integration and current quality-scope acceptance
without adding rules or rewriting application sources. Continue D01–D03
shared-flow adoption only through concrete high-value witnessed gaps
and two real consumers; D04–D05 remain evidence/deferred migrations, and
D06–D08 are a separate security initiative. Do not reopen parked
no-signal screens. The 2026-12-20 internal release decision remains
historical; this is an acceptance record, not a claim the full redesign
is finished.

### D03: shared single-use origins with two real rule consumers — 2026-12-23

[PR #4926](https://github.com/RusTokRs/RusTok/pull/4926) initial head
`9d47f371477fce3ddd8de3e6ab9624b824f032d2`; refreshed main
`7bec2fb3702ad433c44c56cc272ef8e4da2d6c4d`. Doctor, dependency/toolchain,
workflow and the three selected owner source files match the initial base.
The quality rule set is still frozen: no public producer or rule ID changed.
Start the next shared-flow slice with real evidence rather than re-running
the parked SQL/validation, event/cache or join-result discovery.

The existing strict named-origin preview cannot establish the local
serialized buffer across the unknown call at SHA-256 initialization
(the first actual Installer replay returned no pairs and incomplete).
The digest and domain-prefix operations are independent of that buffer
in these particular owner functions, but the generic engine must not
globally mark arbitrary calls transparent.

Add a **test-only** bounded single-modeled-use origin query using the
existing file/root discovery, CFG, reaching definitions and solver
reachability. A consumer selects a sink operand, classifies its source,
and supplies at most 128 exact live AST call identities whose effects
it independently accounts for. A per-query barrier vector recognizes
only those exact Call nodes; the ordinary reverse links, lattice,
transfer, unknown call handling and production scan are unchanged.
Require a direct local value use, a single declaration origin, exactly
one modeled occurrence of that binding in its root, definition/use/sink
dominance, no unresolved reaching origin or hidden consumer on the
route, and no optional/conditional evidence. Bound aggregate query
work; exhaustion is incomplete, not success. This establishes local
pre-sink provenance, not global liveness, alias/type inference, or an
absence of opaque post-sink/deferred effects.

Two distinct rule consumers exercise the same generic mechanism:

| Consumer | Actual owner evidence | Outcome |
| --- | --- | --- |
| Existing JSON-buffer/SHA-256 materialization review | Installer receipt.rs:160→162, Sandbox harness.rs:125→128 | Each has one complete origin-to-update witness; without the owner-selected constructor/prefix effects both remain incomplete and emit no pair. |
| Existing I/O-error discard review | Pages build.rs:22→23 | One complete origin-to-write witness without excluding any calls; propagated-error, extra read, and shadowed-value controls are clean. |

The stateful digest preview considers only explicit root SHA-256 imports
and the selected real method, fresh constructor, and byte-string
domain-prefix call. The rule-owned evidence identifies exact calls;
the generic query contains no SHA/JSON/filesystem logic. Explicit
unknown calls, modeled repeated reads, hidden macro consumers, shadowing,
branch replacement, cfg-conditional root and over-budget effect list
remain excluded. These are two **test-only rule consumers** over three
real owner locations, not two published production consumers or D03
exit acceptance. In particular the Pages defect is already reported
by the shipped source scanner; this replay checks the independently
useful origin-to-write chain. Owner methods were not edited.

Typed Rust 1.100.1, serde_json 1.0.157, sha2 0.11.3 reduced replay
preserves the exact SHA-256 with and without the Sandbox domain prefix
and the error after a deliberately partial failing Serialize; finalize
only after successful serialization. 13,931,501 encoded bytes, three
isolated release runs per combination: median peak RSS KiB
28,432 → 14,644 (plain), 28,432 → 14,608 (domain prefix).
This is isolated ~13.5 MiB avoided output materialization with identical
digest/error, not a measured production RSS or an unconditional rewrite.
Pinned Clippy all/pedantic/nursery emitted no warning.

Six targeted regressions passed: three shared-flow tests (including
actual corpus and uncertainty/budget controls), two existing native
JSON digest / file-read-default tests and the CLI catalog test. Strict
Doctor Clippy, fmt, staged remediation and architecture checks passed.
Strict delta five Rust files, zero findings / parse failures, exit 0;
1/4-worker JSON identical. Existing standalone release from integrated
main and newly built standalone debug reports were byte-identical on
the three selected owner files (Installer 0, Sandbox 1, Pages 1
findings; zero parse failures). No owner code or Product edits/scans,
no manual full CI. D03 production cutover and complete exit remain open.

The next slice must evaluate production eligibility on the complete
selected roots, prove absence of independently used bytes including
hidden/deferred effects, preserve domain prefix and error semantics,
and measure added analysis cost before enabling a rule-owned
production adapter. Keep the current default scanner and all existing
diagnostics unchanged until then.

### D03: first selected-root production consumer — 2026-12-23

Enable the existing code-quality advisory P-RUST-INTERMEDIATE-COLLECT
for the witnessed stateful JSON SHA-256 suffix (no new IDs). The adapter
requires an immutable propagated JSON buffer, fresh imported SHA-256
constructor, at most one literal/root byte-string constant prefix, direct
move into the same hasher and exact finalization/return wrappers. Unknown
post-sink code, conditional/test roots, a borrowed or reused buffer,
prefix shadowing, arbitrary prefix calls and hidden format capture do not
qualify. It checks exact initializer/sink AST identities through the
shared single-use origin query; ordinary unknown effects remain intact.
No owner rewrite or automatic patch application.

A prefilter admits at most 64 exact function/method bodies per file;
the common discovery keeps enclosing cfg/test context, but bindings,
CFG, reaching links and fixpoints are built only for selected bodies.
The 128 exact-call and shared query budgets remain, and a file without
a suffix candidate incurs no shared flow analysis. This is a narrowly
integrated production consumer, not a global D03 migration or type
proof. Direct inline digest-update expressions in migrations remain
unassessed; do not duplicate the existing direct digest or JSON-size
rules. Pages read-to-write remains a test-only shared-flow consumer;
its existing native warning is unchanged.

Six focused tests cover the two owner shapes through the public source
scanner, existing direct digest parity, selected-root cfg/identity,
hidden/extra use, shadowing, unknown effects and budget boundaries.
Strict Doctor-only Clippy and fmt passed. The prior typed plain/domain
digest replay (13,931,501 bytes, ~13.5 MiB avoided peak allocation)
remains applicable because no owner byte or error contract changed.

Exact previous PR head `93981b1` versus selected-root candidate,
locked debug binaries, five interleaved runs per file, workers=1:
Installer receipt 0→1 (line 160), Sandbox harness 1→2 (line 125);
Migration schema_diff 0→0 and Pages build script 1→1. All previous
findings are byte-identical as JSON objects, no AST failures. Median
wall ms before→after: 148.6→125.4, 144.0→133.7, 184.7→161.1,
52.5→46.5 respectively. These noisy small-file measurements show no
measurable added latency, not a claimed scanner speedup or release
performance gate. No Product scan, no owner edits, no manual full CI.

### D03: second selected-root consumer — failure-to-fingerprint review — 2026-12-23

The shared single-use query now also accepts an explicitly selected shared
reference to a direct local, requiring the matching SharedBorrow access;
mutable/indirect places, additional occurrences, ambiguous origins and
unaccounted effects remain excluded. The existing stateful digest consumer
still selects the moved bytes. Both consumers share one selected-root
discovery/binding/CFG/fixpoint pass even for a mixed file, with the same
64 body/128 exact-call limits rather than one budget per shape.

Extend existing P-ANTI-SWALLOW (no new rule IDs) for the historical Fly
baseline/snapshot return shape: qualified `serde_json::to_vec(...)`
defaulted to empty bytes, immutable local, exact imported
`ProjectHash::from_bytes(&bytes).hex()` tail. The rule requires the local
declaration identity and single shared borrow; it does not infer that a
specific Serialize implementation can fail. This is an advisory, not a
rewrite, and intentional explicit rejection or propagated errors stay out.

Actual historical corpus: `61654c5ed3deca722896cb96f71efd8f362c091e`
(before `aa857dc06c128effc62516ee900f350cfcca2bea`) at
`crates/ui/fly/src/runtime_scenario_release.rs:45` and
`runtime_scenario_snapshot.rs:328` changed 0→1 each; both corrected
full files 0→0. Current Page Builder release/snapshot 0→0 and AI
policy's concrete serde_json::Value digest 0→0; the latter typed
already-parsed value is not evidence of a reachable encoding failure.
Do not rescan these clean sites without new evidence. The historical
third baseline predicate, involving a separate short-circuit guard and
field comparison, and the older GrapesJsCodec multi-fallback path remain
unassessed: no general hash-name matcher or unknown-call exclusions were
introduced. Installer/Sandbox/Pages existing warnings unchanged in replay.
A pinned Rust 1.100.1 / serde_json 1.0.157 reduced typed replay used
the same ProjectHash calculation and two distinct maps with non-string
keys; both serializers failed and the old shape returned the same
nonempty fingerprint. The explicit rejection produced empty sentinels,
and the successful string-key map kept its exact fingerprint. Clippy
all/pedantic/nursery emitted four unrelated literal/control/assert style
warnings, none on the error-to-fingerprint path. This is a reproducible
mechanism, not proof that these historical domain types encountered a
serialization failure in production.

Seven focused tests passed (three hygiene, four shared-flow/root),
including a mixed file yielding both the new warning and previous
stateful digest advisory. Strict Doctor Clippy and fmt passed. Ten
before/after/current file replays used exact prior PR head `6b7ab31`
and candidate binaries: no existing JSON finding changed, no AST
failure. No Product or owner edits, no full CI.

### D03: third selected-root consumer — checked JSON byte count — 2026-12-23

Existing P-RUST-INTERMEDIATE-COLLECT now detects the witnessed named
`serde_json::to_vec/to_string(...)?` buffer consumed only by
`u64::try_from(buffer.len()).map_err(...)` at a direct function/method
tail or adjacent propagated local declaration (including a direct for
loop). The result is an integer length, not the encoded data. The common
selected-root single-use query verifies the exact declaration→len use
and shared budgets. The existing lexical LengthUses review is reused
with a separate checked-count mode: 32 statements/512 units, plain
typed bindings, type-only generic arguments, explicit local closure
bodies, simple optional patterns, and bounded conventional vec! tokens.
Unknown/deferred execution outside that admitted syntax, raw-spelling
reuse, extra reads, independent byte consumers, unknown/nested macros,
conditional roots and exhausted work withhold the advisory. Ordinary
size-guard behavior and its old budget are unchanged.

All three consumer families now share one selected-root discovery,
bindings, CFG and fixpoint pass per file; deduplicate roots and retain
64 candidates/128 accounted-call limits. Files without a qualified
serializer and explicit checked u64 signature are not admitted to the
new flow work. No new rule IDs; no owner source change.

Exact previous PR head `710babf` versus candidate on eleven real
non-Product files: two new source review locations:
`rustok-modules/src/data/validation.rs:61` (size helper),
`rustok-modules/src/data_copier.rs:717` (inside record-copy loop).
The existing data copier observation at 625 is unchanged. Nine controls
remain byte-identical as individual JSON finding objects: Modules
principal history, Pages cache, backup archive, release overlay, AI
agent safety, Worker artifact descriptor, Page Builder publish runtime,
Sandbox harness and Installer receipt. Zero AST failures. No
independently retained buffers were newly reported on this corpus.

Ten targeted regressions (six hygiene and four shared-flow/root tests)
passed, including all three selected consumers in one mixed file and
post-count reuse/hidden macro/conditional controls. Doctor-only strict
Clippy and fmt passed. A freshly typed locked Rust 1.100.1 /
serde_json 1.0.157 reduced replay kept `u64::try_from` in both variants:
20,006,011 encoded bytes and identical encoding error on a non-string-key
map. Three isolated debug process runs per variant, median peak RSS
KiB 52,088 → 32,572 (~19 MiB avoided). Clippy all/pedantic/nursery
reported no warning. This is an isolated allocation measurement,
not a production RSS prediction or a mandatory fix.

Complete Modules src scoped source scan (workers=4): 402 files,
77→79 findings, exactly those two additions, no lost finding or AST
failure. No Product scan, no owner edits, no manually dispatched full CI.

### D03: shared-query batch completeness — 2026-12-23

The three selected-root JSON consumers reuse a single-use provenance
query. Its previous batch projection charged 129 work units for every
CFG node, even when no sink was selected, and repeatedly scanned all
local uses for each candidate. A reproducible scanner stress fixture
(48 separate checked JSON length functions, 100 unrelated literal
statements per function) returned only the first 30 of 48 valid
advisories on exact PR head `d6f5331`; no AST parse failure was reported.
This is a Doctor batch-coverage defect, not 18 new defects in owner code.

The common projection now indexes paths and saturated (0/1/multiple)
occurrence counts by root-local binding identity in one pass. Writes,
detached reads, shared borrows and separate shadowed bindings retain
their previous meanings. It charges a node visit once and charges
bounded operand/origin walks only for selected, reachable sinks.
A shared reference has an additional bounded walk charge. All dominance,
reaching, hidden-effect, conditional-root, candidate and accounted-call
bounds remain unchanged; no budget ceiling is raised. Exhausted projection
still returns incomplete. The query does not claim full Rust liveness.

A focused shared-query stress case with 5,184 CFG nodes would previously
consume at least 668,736 units from node visits alone (500,000 ceiling);
the revised projection completed 48 outputs at 100,704 charged work
units. A one-unit budget still returns incomplete without findings.
A standalone CLI replay of the 48-function fixture returns all 48
advisories (previous 30 preserved, no parse failure). This work-unit
comparison is not a measured production latency improvement. Exact
before/after ordinary JSON reports on all 402 Modules source files
(79 findings), Installer receipt and Sandbox harness are byte-identical;
no new rule IDs, owner findings or owner modifications.

Thirteen focused tests (six shared-flow/root and seven hygiene) passed,
including the public scanner's late-candidate regression. Strict
Doctor Clippy, fmt, architecture/remediation gates passed. Strict
two-Rust-file delta: zero new findings or AST failures, exit 0, identical
one/four-worker JSON. The 48-function report is likewise byte-identical
at one and four workers. No Product scan or manually dispatched full CI.

### D02/D03: relational operand evaluation and casted JSON size guards — 2026-12-23

The previously unassessed Modules dispatcher witness is now assessed:
`crates/modules/rustok-modules/src/dispatcher.rs:605,631` serializes
request/response values to complete temporary buffers solely to compare
their byte lengths against field limits. The previous graph treated
ordering operators and casts as wholly opaque, hiding the inner len()
call. Lower the operands of <, <=, >, >= in Rust evaluation order and
lower a cast's operand before retaining an opaque conversion node.
Overloaded operator/conversion effects and unknown exits remain opaque;
both branch possibilities, early returns, question-mark residuals and
resource ceilings remain intact. No ordering/type inference added.

Existing P-RUST-INTERMEDIATE-COLLECT now admits a narrow fourth
selected-root consumer: propagated JSON local, adjacent returning
`buffer.len() as u64 > local.field` guard, exact single-use provenance
and bounded suffix review. The existing shared 64/128 and 32/512
candidate/lexical bounds apply. Only the new suffix accepts explicit
qualified `serde_json::json!` tokens without possible binding capture
or nested macros, including the dispatcher's request envelope after the
first guard. Unknown calls before the selected use, writes, additional
reads, retained bytes, custom/nested macros, conditional roots and
unsupported casts withhold the advisory. Existing plain length guards
and checked conversions are not broadened. Keep operator and macro
semantics conservative, no application edits or auto-repair.

Exact b43b4f5 versus candidate on 402 Modules src files: 79→81, exactly
the two dispatcher locations; no lost or modified finding objects or
AST failures. Blog src (156 files, 16 findings) remained identical.
A separate pinned typed Rust 1.100.1 / serde_json 1.0.157 reduced
replay serializes 18,000,011 bytes, compares limit below/equal/above
and zero, and tests a non-string-key map's serialization error. Counting
writer retains the same cast and guard result/error. Three isolated
debug processes per variant median peak RSS 38,664→24,632 KiB
(~13.7 MiB avoided); Clippy all/pedantic/nursery reported only two
unrelated needless_bool suggestions in the reduced bool-return control.
These are allocation observations, not production latency/contract proof.
Do not switch to early rejection if that changes serialization errors.

51 scoped tests passed: 43 graph/solver/shared-flow/root and
8 hygiene fixtures, including all four consumers in one file, both
guard witnesses, multiline cast spelling and retained/hidden-use controls.
Strict Doctor Clippy, fmt, architecture/remediation passed. Strict
five-Rust-file delta: one baseline match, zero new findings/AST failures,
exit 0, one/four-worker JSON equal. Dispatcher also has worker parity;
Installer receipt, Sandbox harness, Pages build script and the refreshed
main Modules reconciliation file remain byte-identical between binaries.

The Fly symbol loop/match suffix and direct inline migration digest
updates are still unassessed by this shape. No reason to repeat the
previous exploration without a separate supported witness. No new IDs,
Product scan, owner-code edit or manual full CI.

### D03: stateful and named-result digest review — 2026-12-23

Resolve the previously unassessed direct inline migration digest
updates and a separate current Pages browser-intent fingerprint.
`rustok-migrations/src/schema_diff.rs:296,307` materializes a JSON
Vec immediately inside `hasher.update(serde_json::to_vec(...)?)`;
`rustok-pages/admin/src/browser_intent.rs:936` binds a JSON Vec,
moves it into `Sha256::digest`, then binds/formats that digest at the
return boundary. Review both forms under existing
P-RUST-INTERMEDIATE-COLLECT, no new IDs or owner edits.

The stateful suffix recognizer now shares constructor, optional
literal/root-constant domain prefix, exact update and return
finalization checks between inline and named buffers. Inline
serialization needs no flow work; the named stateful shape retains
its exact shared single-use proof. The named digest-result adapter
reuses the existing return wrapper traversal and the same bounded
selected-root origin query (fifth production consumer family).
The direct and flow findings remain separately attributed, no
additional CFG pass, no higher bounds. Borrowed or reused buffers,
arbitrary prefix calls, independent code after the update,
conditional roots, local-item shadows and unsupported tails
remain outside the admitted shape.

Exact bf07664 vs candidate: Migrations src 99 files, 28→30;
Pages admin src 44 files, 36→37; Modules src 402 files, 81→81.
Exactly three additions at the locations above, no lost/changed
finding objects or AST failures. Nine real-file replays also preserve
Installer receipt, Sandbox harness, Auth's conditional Option digest,
Modules publication smoke (fixed tiny scenario), transition receipt
expect/borrow and authoring concatenation, and AI policy. The latter
expect/borrow/concat/conditional variants are not evidence of safety;
no broader case was activated. Do not re-search without new evidence.

Pinned typed Rust 1.100.1 / serde_json 1.0.157 / sha2 0.11.3:
15,000,019 serialized bytes, equal plain and domain-prefixed SHA-256
formats, identical serialization error on invalid non-string-key map.
Median debug peak RSS KiB (three isolated processes per mode):
inline 33,828→20,708; plain named result 33,824→20,760 (~12.8 MiB).
Clippy all/pedantic/nursery reports only opt-in format_collect for
formatting the fixed-size digest; no warning on full JSON materialization.
Do not duplicate that formatting lint or claim production latency.

15 focused tests (6 shared-flow/root, 9 hygiene) passed, including
all five shared consumers in one source, inline prefix/no-prefix,
borrowed/reused/custom/conditional/tail controls. Strict Doctor
Clippy, fmt, architecture/remediation passed; strict three-Rust-file
delta one baseline match, zero new findings/AST failures, exit 0,
1/4-worker report parity including both real owner files.
No Product scan or manually dispatched full CI.

### D03: exact file-local digest helper and callee binding — 2026-12-23

The sixth selected-root consumer extends existing
P-RUST-INTERMEDIATE-COLLECT across one proven private file-root call,
not a guessed function name. Three current Page Builder helpers
serialize a value into an otherwise unused Vec, then immediately
return the digest via a direct local helper taking `&[u8]`:
`static_publish_policy.rs:1546`,
`static_landing_materialization.rs:263` and
`domain/landing_contract.rs:741`. Their callers hash policy,
runtime snapshots and document/registry/pages representations;
these are real source-review locations, not measured production
latency or contract failures.

The exact helper owner must be private, unconditional, synchronous,
non-generic, one byte-slice parameter and String result, and one
direct SHA-256/hex expression (qualified hex encode or exact
lowercase byte iterator formatting). No arbitrary callbacks,
other statements, qualified/cross-file calls, recursion or
transitive inference. The existing shared single-use query now
accepts a selected operand with an optional requirement that the
bare callee is lexically unbound. The rule independently admits the
root helper; the query rejects resolved local callables, parameters,
conditional or unknown bindings and checks the original single shared
borrow, exact declaration, dominance and pre-sink barriers. Unbound
is not global name resolution. All six consumers still use one
selected-root pass with unchanged candidate/call/solver ceilings.

Exact 7b8f705 versus candidate: Page Builder src 49 files,
11→14 (only the three named locations), Modules src 402 files
81→81, Groups src 63 files 21→21. All prior finding objects
preserved, no AST failures. Separate real controls: Worker
native_admin imported helper, Groups qualified helper, Modules
authoring concat and Page Builder non-tail section snapshot
(`:286`) remain unassessed by this narrow shape. The concat
exploration found a two-slice concat on authoring request identity
metadata (not scenario/archive content) and Groups' bounded
16+160-byte key; no demonstrated high-scale case for a new concat
detector. Do not repeat or broaden that search without material
new evidence.

Pinned typed one-level helper replay on the previous 15,000,019
JSON bytes preserves exact digest and serialization error behavior;
Clippy all/pedantic/nursery gives only two format_collect warnings
for the fixed-size digest, not the encoded JSON allocation.
Reuse the previous plain hash isolated peak RSS evidence
(33,824→20,760 KiB); no new memory benchmark and no production
performance claim. 17 focused tests (7 shared-flow/root, 10 hygiene)
passed, all six shared consumers in one file, including caller
parameter/local/conditional/macro shadows and helper body negative
controls. Strict Doctor Clippy, fmt, architecture/remediation passed;
strict six-Rust-file delta one baseline match, no new finding or
AST failure, exit 0, 1/4 JSON parity; Page Builder corpus also
identical across worker counts. No new IDs, Product scans, owner-code
edits or manually dispatched full CI.

### Failure propagation: configured HTTP clients and build-script write evidence — 2026-12-23

Return to error-preservation review outside JSON buffers. Historical
Modules change `ffff950c8` replaced a configured HTTP capability
client's build().unwrap_or_default() with a propagated construction
error. The old builder specified a timeout and redirect policy; a
default client is not equivalent to the configured one. Exact historical
parent/repaired capability_http.rs replay changes 0→1 / 0→0 with
the new scanner. This is a source-level unsafe fallback, not proof of a
real deployed construction failure.

Existing P-ANTI-SWALLOW now recognizes explicitly configured reqwest
Client::builder (qualified or direct unrenamed module/root Client import),
one or more witnessed timeout/redirect steps, build and immediate
unwrap_or_default. Bounded lexical module/function traversal includes
real non-test feature-gated constructors. It excludes unconfigured,
unrelated/custom/unknown chains, local items, shadowing generics,
renamed conflicting imports, conditional syntax and deferred bodies.
No blanket builder-name warning, no automatic remediation or new ID.
The pinned reqwest 0.13.5 implementation confirms that timeout is
optional by default and Client::default uses Client::new, which constructs
from fresh defaults and can panic if initialization fails again.

Exact 870d28c vs candidate on Core src 56 files 7→8,
Security src 21 files 2→4, Modules src 402 files 81→81:
only three current review sites, Core security/audit.rs:87 and
Security adapters/captcha.rs:114,172. All other JSON finding objects
preserved; 0 AST failures. The prior Modules fix stays clean;
no changes to owner code or business policy.

The build-script-only P-RUST-IO-ERROR-DISCARDED producer now also
uses the shared bounded selected-root query to annotate exact
read→write consequence. The actual Pages build.rs finding remains
one advisory at line 22, additionally demonstrates the same defaulted
local buffer reaching the standard write at line 23; the preceding
runtime reproduction (empty derived file on missing read) is reused,
not repeated. If binding, flow or work is uncertain the ordinary read
warning remains. Ordinary library scans and other build-script rules
are unchanged, no whole-file flow when no selected read candidate.

Pinned typed reqwest 0.13.5 reduced control (default features disabled,
no network request) forces a builder error with an invalid header:
the failed configured build is an Err; the fallback Debug
configuration equals an ordinary default and differs from the valid
client with timeout/redirect configured. Clippy all/pedantic/nursery
does not report the fallback. This deterministic control does not
assert that the exact production timeout-only constructors fail
under ordinary conditions. Fifteen focused tests (7 shared
flow/root, 8 hygiene), strict Doctor Clippy/fmt and staged
architecture/remediation passed. Strict five-Rust-file delta:
one existing finding omitted, 0 new/0 parse, exit 0, worker 1/4
JSON equal; Security corpus also byte-identical between worker counts.
No Product scan, owner-code edits, new IDs or manual full CI.

### Failure propagation: directory entries and compiler-owned discarded options — 2026-12-23

Historical runtime layout change `551b39098` corrected an inventory
that silently filtered per-entry errors from `std::fs::read_dir`.
A successful directory open does not imply every iterator item succeeds.
Existing P-RUST-IO-ERROR-DISCARDED now reviews that exact qualified
iterator with propagated opening error (optional map_err) and
immediate filter_map(Result::ok). No generic iterator inference,
unqualified aliases, closure variants, flatten, or new ID.
Historical parent layout.rs 2→3 (line 481 only), repaired 1→1;
typed pinned read_dir control and a Result-entry replay preserve the
observed distinction between missing an item and returning its error.
Clippy all/pedantic/nursery and opt-in unused_results did not flag this
inventory shape.

Four actual Docs source-review locations
`rustok-docs/src/domain/document.rs:26,142,145,146` discard
the results of setting a peer ID and deleting text/metadata with .ok().
Pinned Loro 1.19.1 APIs return Result:
[peer ID](https://docs.rs/loro/1.19.1/loro/struct.LoroDoc.html#method.set_peer_id),
[text deletion](https://docs.rs/loro/1.19.1/loro/struct.LoroText.html#method.delete),
[map deletion](https://docs.rs/loro/1.19.1/loro/struct.LoroMap.html#method.delete).
Historical telemetry `ea5f3a523` fixed the same discarded .ok() on
metrics encoding. These are reviewable loss-of-error paths, not
assertions that all concrete operations fail in production.

The exploratory source matcher did detect four current sites and one
historical telemetry site. However, actual pinned rustc
`-W unused-results` already identifies the ignored Option
(default and Clippy all/pedantic/nursery did not). Following compiler
ownership, do not ship this duplicate native matcher. The supplemental
Cargo-diagnostic adapter under existing P-ANTI-SWALLOW imports
`unused_results` only with the unused Option diagnostic and exact
bounded highlighted call.ok() statement. Other result types, used
Options, non-statement spans, wildcard bindings, and existing specialized
transaction/event/qualified filesystem source shapes are not imported.
Source matching is validated by the existing stale-span guard.
Actual Cargo JSON replay on typed operation control: zero native,
one imported Rustc observation at the exact line, exit 0. Local Docs
package was not compiled; source-signature review and typed control are
distinct from package diagnostics. To exercise the import on Docs,
capture selected production Cargo checking with `-W unused-results`
and use the existing `--cargo-diagnostics` input. No new rule ID.

Current scoped scans: Docs 23 files/6 findings, Runtime 10/1,
Telemetry 11/5, Core 56/8 and Page Builder admin 71/17 are unchanged
by the final ordinary scanner. Historical telemetry has no native
addition, since compiler owns this fact. Current read_dir discovery
found no non-test native witness beyond the historical fix; do not
repeat without new evidence. Current .ok().flatten() uses include
explicit fail-closed authority and best-effort timeout controls
(host context, cart, Blog, Auth). No blanket rule; Pages historical
draft-load failure depends on the caller's error/absence behavior,
and general contract-dependent inference remains deferred.

Seven focused tests passed (six hygiene and one compiler span/selection
test), strict Doctor Clippy/fmt and architecture/remediation passed.
Actual compiler import also matched at workers 1 and 4; modifying the
captured source line rejected the stale diagnostic with exit 2.
Strict three-Rust-file source delta one baseline match, zero new
findings/AST failures, exit 0, worker 1/4 JSON equal. No Product scan,
owner edits or manually dispatched full CI.

### D03: bounded candidate admission without batch-wide loss — 2026-12-23

The six selected-root JSON consumers previously collected candidates
before the admission test. A file with precisely 64 eligible named
byte-count roots reported all 64, but appending a 65th caused the
entire batch to return no observations. This is a reproducible Doctor
reliability defect, not a newly discovered owner-code defect. Multiple
consumer families also shared this failure boundary.

The common admission container now retains at most 64 candidates in
existing traversal order. All six families use it, and count/guard
selection stops when full. Named stateful selection is also bounded at
admission; direct non-flow digest/update reviews still run after the
limit. The same single selected-root query, 64-root/128-accounted-call
ceilings, 500,000 work ceiling, and source proof requirements remain
unchanged. This is intentionally partial advisory coverage: candidates
after the admitted prefix are not assessed, and other work or semantic
limits can still withhold an advisory. It is not a claim of exhaustive
data-flow coverage or an activation of any new rule.

The regression compares the exact 64 supported roots before and after
adding additional checked-count and named-digest candidates, followed by
a direct inline digest. On `f457654` the over-limit fixture lost all
64 selected-root findings; the candidate preserves all 64 plus the
independent inline observation. The previous 48-root / unrelated-node
work-budget regression remains intact.

Standalone CLI replay of 65 checked-count functions plus a direct digest:
1→65 findings (64 recovered checked-count advisories, one unchanged
direct digest), zero parse failures, byte-identical candidate JSON at
workers 1 and 4. Actual previous-head corpus comparison on 1,170 Rust
files in Modules, Page Builder, Pages, Blog, Sandbox, Installer and Docs:
274 findings on both versions, every JSON report byte-identical, no AST
failures. Eight refreshed Pages/Page Builder Rust files from captured
main `363bd463` were also compared (two unchanged findings, zero AST
failures). Doctor's 61-package dependency closure is identical between
previous head and captured main.

Nine targeted hygiene tests and seven targeted common-flow tests passed;
strict Doctor Clippy, format, remediation/architecture checks passed.
Strict two-Rust-file delta: zero baseline matches, zero new findings or
parse failures, exit 0, worker 1/4 JSON equal. No Product scan, owner code
edit, new executable ID, or manual full CI run. This closes the observed
batch-admission regression; further coverage work requires a new witness.

### D03: isolate selected top-level roots from unrelated discovery — 2026-12-23

The shared single-use query already limited binding, CFG and fixpoint
analysis to exact selected roots, but its initial discovery still traversed
every execution root. An unrelated function with 50 nested blocks preceding
a supported checked-count function exhausted discovery nesting and hid the
later advisory. Inserting the same independent function before the real
Pages build script likewise removed the existing read-to-write consequence
while keeping the original I/O review. Both reproduce on `7ac1b8f`; the
ordinary standalone scans have zero AST parse failures.

All six JSON consumers and the build-script consumer select exact file-root
functions or direct methods of file-level implementations. Selected-root
discovery now uses an identity set and visits only top-level item/member
headers, preserving file/item/member cfg and test context. It registers the
requested root without recursively discovering its body or inline modules.
The selected body still receives ordinary bounded binding, CFG, fixpoint
and opaque-effect checks. Full-file discovery is unchanged, including
its depth and resource failure status. Unsupported nested, detached,
and test-only identities are not admitted; no new rule or proof shape.
The 64-root/128-accounted-call and 500,000 work ceilings are unchanged.

Standalone CLI replay: checked-count advisory 0→1 at line 3; augmented
Pages build script retains one original file-read observation and recovers
its exact write consequence (read line 23, write line 24). Both after
reports byte-identical at workers 1/4, no parse failures. The real
unmodified Pages owner file and corrected/reuse/shadow controls remain
covered by the existing focused shared-flow fixture. This is analyzer
reliability evidence, not a new owner defect.

Current real corpus on exact previous head `7ac1b8f` (main parent
`363bd463`): 1,172 Rust files in Modules, Page Builder, Pages, Blog,
Sandbox, Installer and Docs; all seven reports byte-identical (274
findings), zero AST parse failures. Nine focused hygiene tests and ten
common binding/flow tests passed, including the selected-root local-depth
failure and independent later root, conditional/test identity, full-file
aggregate budget and real owner build-script controls. Strict source
delta on five Rust files: three baseline matches omitted, zero new
findings or parse failures, exit 0, identical worker 1/4 JSON.
No new IDs, owner edits, Product scan or manually dispatched full CI.

### Integrated selected-root tranche and D09 input safety — 2026-12-23

[PR #4926](https://github.com/RusTokRs/RusTok/pull/4926) was manually
merged at the maintainer's direction as
`60f717367e0fa7636331c123ef5353e3faf43cf3`, first parent
`ee8ac4713cc2b902ba7166eedb7efb21fe541b3a`, final PR head
`05bb0f7d737f9730999288fad110119aa3782c89`. The integrated Doctor
source/test/contract, dependency, toolchain, xtask and workflow inputs
match the final PR head. No unrelated owner changes were reverted.
The latest completed known Doctor package result before this integration
was [run 51421303970, job 158894909290](https://github.com/RusTokRs/RusTok/actions/runs/51421303970/job/158894909290)
on actual merge checkout `872395ce` of `c232c92` into `419b80d8`:
609 passed, zero failed, six ignored; strict actual-parent gate scanned
11 Rust files with zero new findings. This is earlier-head evidence;
not an exact package run on the integrated revision. The six JSON and
one build-script selected-root consumers are shipped; wider D03 and
contract-dependent stages are not declared complete.

Input resilience defect on the integrated `60f7173` local Debug binary:
a syntactically balanced source with 512 nested block expressions aborts
the Doctor worker process with a stack overflow, losing the entire
report. 1,024 nested parenthesis, block and array expressions also
abort. Local 32/64/96/128/192/256-nesting fixtures of all three kinds
completed; 512 parentheses/arrays also completed. This is a reproducible
analyzer defect, not a claim about a current owner failure or a new
quality rule.

Use the already built lexical syntax mask before recursive parsing and
a fixed stack of 128 physical delimiters, tracking matching closes.
An excessive group reports the first offending line as incomplete AST
coverage and leaves ordinary lexical findings intact. Literal strings,
raw strings, character literals and comments do not consume this
budget. This is a deliberately conservative syntactic admission bound,
not general parser stack-safety, Rust validity or an angle-bracket/
operator-chain recursion proof. The same owner-selected pagination
entry point uses this guard for both source and DTO, returning an error
instead of a partial owner verdict. No new dependency or executable
rule ID.

CLI replay of all four previously aborting fixtures now returns
exit 2 under strict mode, with one preserved lexical include finding,
one AST coverage error at line 2, and no abort. The exact 128 physical
group boundary (127 nested groups plus the function body) still parses
for parentheses, blocks and arrays; the lexical high-confidence
include produces its normal exit 1. A 22-file serial/parallel comparison
retains other files and identical JSON, including the raw-string and
comment controls. Both staged-source and baseline-only depth failures
return exit 2 with the correct baseline flag. The pagination command
rejects both over-limit source and DTO. Sixteen focused CLI/lexical/
pagination tests passed, one historical archive test ignored.
Actual integrated corpus: 1,172 Rust files, 274 findings, seven
byte-identical reports before/after, zero parse failures. Eight refreshed
Pages/Page Builder Rust files from main `14bb8024` retain three findings,
zero AST failures. Doctor/dependency/toolchain/workflow inputs are
unchanged. Strict changed-file gate (four Rust files) returns 0, no
baseline matches, new findings or parse failures, 1/4 JSON equal.
Remediation and architecture checks passed. No Product scan, owner code
edits or manual full CI.

### D09: bound recursive punctuation without physical-group nesting — 2026-12-23

On `c01ad6e` (first #4927 candidate), the physical-delimiter bound
still allowed a worker stack overflow in five distinct balanced syntax
fixtures: 256 nested Option type parameters, 512 nested Result types
with commas, 512 postfix method calls, 2,048 unary negations and 8,192
binary boolean operations. These are local source-analysis failures,
not demonstrated owner-code defects. Controls at 128 and 256 postfix,
128 nested Option types, 1,024 unary and 2,048 binary operations
completed; mixed physical-group and angle/operator controls within the
separate 128 limits also completed on the baseline.

The common preflight now tracks two independent ceilings over the
existing comment/literal-masked view: physical depth and active
recursive punctuation, each 128. A fixed frame stack accounts for
operator/method-chain punctuation and unmatched angle candidates.
Commas reset sibling operator counts but retain angles (generic
argument lists can be recursive); semicolons and independent braces
followed by an identifier/attribute (excluding `as` and `else`)
reset sequence counts. Matched group closes release the child counter;
nested frames share the active punctuation budget. Arrow punctuation
and matched angle candidates do not consume artificial recursion work.
Attached identifier! macro token trees remain physically bounded but
do not count their flat punctuation as Rust expression recursion.
Postfix/operators and `as`/`else` after a block preserve the parent
counter. No new AST parser, crate dependency,
or pattern ID. This is conservative lexical admission, not a type
or grammar resolver: comparisons and other ambiguous angle tokens
can contribute to the budget. It does not claim to cover all possible
Rust recursion. Ordinary reports preserve lexical findings and mark
AST coverage incomplete, with the same gate/only-new contract;
pagination-review rejects the corresponding source or DTO with exit 2.

The first exploratory counter wrongly marked six real files incomplete:
Modules distribution_bootstrap/governance commands, Pages provider_health_binding
(adjacent guard blocks), and Blog/Page Builder/Pages Leptos view macro
token trees. Three existing findings in Pages were lost by that rough
version. It is not a shipping candidate. The common boundary refinement
preserves independent adjacent guards and treats the opaque macro groups
as token trees, while retaining flat chain and physical delimiter bounds.
The corresponding local synthetic controls cover long independent guard
sequences, view-like macro markup, deeply nested macro groups, and a
postfix chain continuing after a block.

Final standalone CLI replay: all five previously fatal shapes return
exit 2 under strict mode with the correct line and retained lexical
include findings; 25 files serial versus parallel (including 20 clean
neighbors) produce byte-identical JSON. Both pagination source/DTO
guards reject with exit 2; earlier delimiter, lexical, staged and
baseline failure regressions still pass. The exact 128 angle-candidate
boundary parses, 129 reports incomplete. Seven CLI tests and nine
focused unit/pagination tests passed, one historical replay ignored;
strict Doctor Clippy/fmt, remediation and architecture passed.
The refined version restored all six real source controls and all
three previously lost Pages findings: 1,172 Rust files, 274 total
findings, seven byte-identical reports against `c01ad6e`, zero AST
failures. Eight refreshed Pages/Page Builder Rust files from captured
main `c54a3818` retain three findings, zero parse failures.
Strict delta on three Rust files: exit 0, zero baseline matches,
new findings and parse failures, worker 1/4 JSON identical.
No owner code changes, Product scan or manual full CI.

### D09: bound whole-source and manifest admission — 2026-12-23

The integrated input limits bounded recursion but the CLI still read
entire working-tree files or Git blob payloads before allocating three
lexical buffers and one line view per physical line. On `483b0de`,
an 8 MiB comment-only file consumed 51,024 KiB peak RSS, a 1 MiB
newline-only file consumed 97,020 KiB, and staged review of both plus a
small Rust source consumed 114,496 KiB (local Debug executable and
wait4 child-process peak RSS). All returned ordinary exit 0 without
any admission limit. These are Doctor resource replays, not owner defects.
The selected real corpus plus Doctor/xtask sources had 1,317 Rust files;
the largest was 430,918 bytes, well below the chosen envelope.

Full-source hygiene now caps each Rust snapshot version at 2 MiB and
65,536 lexical lines, before creating lexical views or parsing. Working
files check open-file metadata then read at most cap+1 bytes, so growth
after metadata cannot allocate an unbounded input. The existing Git
batch header supplies the declared blob size before Doctor reads its
body. An over-limit frame is stopped and reaped without reading the
payload; the next accepted blob starts a new lazy batch. Normal accepted
blobs still share the batch. This bounds Doctor's payload allocation;
it is not a claim about Git's internal implementation memory or all
downstream AST/diagnostic allocations. The line cap prevents tiny lines
from amplifying the lexical line-view index. Direct finding-only library
entry points use the same input admission check; the CLI carries the
explicit status.

Rejected Rust versions produce an incomplete coverage entry, with
optional `lexical_skipped: true` in the existing JSON array, not
partial lexical or compiler findings from truncated source. Other
versions continue, strict/threshold gates return exit 2, and normal
reports retain the previous policy for incomplete coverage. In explicit
Cargo-diagnostic mode an unadmitted current version is an operational
exit 2 even without a gate, since imported spans cannot be verified;
admitted files retain their valid diagnostics. Baseline
and staged flags reflect their selected versions, not the working
copy. Required current/baseline Cargo manifests use a 1 MiB bound; an
over-limit required manifest returns an operational error, while
invalid/over-limit old context in current-only selection cannot prove
unchanged dependencies. The independent streaming hotspots path is
unchanged. No new rule or dependency.

Local same-input replay with the admitted-source guard: 8 MiB comment
file 51,024→7,508 KiB peak RSS; 1 MiB newline file
97,020→8,252 KiB; staged selection 114,496→15,244 KiB. All three now
produce an explicit strict exit 2 and coverage failures, with the
small staged file's include finding preserved. Measured local Debug
elapsed time 3.90→0.09 s, 5.78→0.11 s, 8.44→0.70 s respectively:
one replay each, not a general throughput benchmark.
The initial 23-file serial/parallel working-source regression, oversized
index/current-versus-baseline and required-manifest tests passed. Corpus
on the exact previous PR head: 1,172 real Rust files, 274 findings,
seven byte-identical reports, no AST failures. The final compiler-import
guard additionally handles source admission failure without silently
accepting unverified spans. Targeted regression coverage also keeps
invalid staged UTF-8, malformed/changed manifest contexts, patch/index
selection, streaming hotspots and Cargo diagnostic joins operational.
The initial source delta exposed three internal P2 text-conversion
advisories in the new working-tree reader; the filesystem operations now
retain typed `io::Result` through admission and convert once at the
existing operator-report boundary with explicit context, rather than
erasing each error prematurely. Final focused checks: 20 distinct CLI
tests (including four new input-admission regressions) and 11 source/
discovery unit tests passed; the four new tests were replayed after the
typed-reader refinement. Strict Doctor Clippy, fmt, remediation and
architecture passed. Final strict delta on six Rust files (eight baseline
matches omitted) returned exit 0 with no new findings or AST failures,
byte-identical worker 1/4 JSON. The six refreshed Pages/Page Builder Rust
files from captured main `25e3238c` retain three identical findings
and zero parse failures. Latest main `085c8ab7` changes no relevant
Rust, Doctor dependency, workflow or toolchain input. No Product scan,
owner edits or manual full CI.

The previous #4927 head `c01ad6e` has a subsequently verified
[Doctor package job 158926263469, run 51431772783](https://github.com/RusTokRs/RusTok/actions/runs/51431772783/job/158926263469)
on actual merge checkout `5da78589` into `14bb8024`:
619 passed, zero failed, six ignored; strict actual-parent gate passed.
This is earlier-head evidence, not a package run on this candidate.

### D09: bounded Cargo record and diagnostic evidence import — 2026-12-24

On `2924e68` the compiler bridge parsed the optional rustc
`unused_results` highlighted statement before checking whether the
diagnostic belonged to a selected source, bypassing the shared AST
admission bound. A synthetic selected highlight of 3,500 nested braces
(under the existing 8,192-byte fragment cap) aborts the main process
with stack overflow. A 16 MiB single Cargo artifact record was also
read and accepted (23,688 KiB peak RSS), and 100,000 exact duplicate
selected compiler messages retained repeated span objects until final
finding deduplication (49,172 KiB peak RSS). This is local capture
replay evidence, not a current owner-code defect.

Bound record read to 4 MiB plus a one-byte over-limit probe before
JSON/UTF-8 parsing; preserve Cargo stream/BOM/finished-record checks.
The compiler bridge resolves and selects a source path before invoking
the narrow highlighted-statement matcher, which now shares the original
source lexical syntax admission before recursive fragment parsing.
An admitted selected highlight exceeding the syntax budget returns
a capture error before any partial report instead of aborting or
silently treating it as a successful import. Unselected highlights
do not spend fragment parsing work.

Exact verification witnesses are coalesced on normalized selected path,
lint code, line range, column and source text before retention. Distinct
or conflicting text/ranges at the same output key are not coalesced:
all must pass existing stale-source verification. Bound the retained
unique observations (100,000) and accounted evidence storage (32 MiB,
including text vector slots so empty lines cannot bypass the budget).
Cap canonical path alias cache to 4,096 paths and 1 MiB of path bytes;
uncached resolutions still use ordinary canonicalization and do not
drop diagnostics. These are admission/accounting bounds, not exact
heap usage or a total capture duration bound. No new lint, dependency,
owner or Product change.

Same-input local Debug replay: the 100,000-message duplicate capture
peaked at 49,172→15,280 KiB RSS with identical finding JSON; the 16 MiB
record now exits 2 at the record admission boundary (23,688→11,284 KiB),
and the formerly aborting 3,500-brace selected fragment exits 2 with its
capture line and the nesting limit (17,860→7,960 KiB).
These one-run wait4 peak-RSS values are local resource evidence, not
general throughput or aggregate memory claims. No partial output is
written for either rejected capture. An unselected deep fragment is
ignored and a subsequent selected valid diagnostic is retained.
A real pinned Cargo/rustc capture of an opt-in `unused_results`
diagnostic on a typed Result converted through `.ok();` retains the
same one imported P-ANTI-SWALLOW finding and byte-identical JSON.
Small injected evidence-limit tests verify exact-duplicate coalescing,
retention of conflicting text, stale-span rejection, and separate record,
observation and storage ceilings.

Six targeted CLI and nine compiler/source unit tests passed (no
failures); strict source delta on three Rust files is worker 1/4
byte-identical, exit 0, no new findings or AST failures, zero baseline
matches. Remediation and architecture passed. Ordinary scanner comparison
on 1,172 real Rust files: all 274 findings preserved, seven byte-identical
reports and zero AST failures. No Product scan or manually dispatched
full CI. Main refreshed to `ebc04fa6`; no relevant owner, Doctor
dependency, toolchain or workflow source changed from the previous
captured base.

### D09: distribute heterogeneous files without losing report order — 2026-12-24

On `f2c05d3`, source workers were assigned contiguous equal-count
chunks of sorted paths. A 48-file local replay containing twelve
copies of real Modules `distribution_rollout.rs` (430,918 bytes each)
followed by 36 small valid sources gave the first of four workers the
entire heavy workload and the other three only tiny files. The
baseline Debug scanner completed in 10.64/11.08 seconds at one worker
group's effective workload (four requested workers). This is a
controlled analyzer workload, not a new Modules defect.

Workers now claim an atomic target index when idle and retain the
same per-worker lazy Git reader and shared immutable manifest/diagnostic
inputs. Output carries target indices and is reconciled in original
selection order; the count and index sequence must be complete before
reporting. For source errors, a shared cutoff prevents claiming
higher-index work unnecessarily while letting earlier claimed files
finish. The earliest target error by selection order is returned
rather than whichever worker happened to finish first, with cleanup
context retained. Worker infrastructure errors and reader cleanup
remain explicit, without partial successful reports. Small scans
(up to twenty files) stay serial. Larger scans use the requested
worker upper bound with a ceiling of 32 concurrent hygiene workers;
the same source/manifest/AST/report ownership and limits are unchanged.
No new rule, owner or Product change.

Dynamic claiming alone was not a performance improvement in the
controlled replay (old 13.445/11.971 s versus dynamic
13.339/11.730 s, same four workers). A separate paired replay observed
12.63 s CPU / 12.31 s elapsed in the old scanner versus 53.24 s CPU /
14.19 s elapsed with dynamic claims. The pinned regex library documents
contention on shared search caches for many short haystacks; its
read-only compiled automata remain shared when a Regex is cloned.
The common hygiene/SQL pattern macro now compiles each existing
pattern once and lazily clones its search state once per scanner thread.
Local Rc handles reuse the thread-local clone, not a global mutable
search cache. Pattern text, captures and output rules are unchanged.

The same four-worker replay after both changes completes in
8.313/7.683 s (30.41/28.98 CPU seconds), approximately 1.5–1.7 times
faster than the prior paired four-worker baseline. All report bytes
match including the original capture. Single-worker controls:
8.743 s before versus 8.816 s afterward, comparable at this sample
size. This is local Debug timing, not a general throughput claim;
the dynamic-only CPU amplification is observed, and the regex-cache
change reduces it but does not prove it was the sole cause. Parallel
heavy work also raises measured peak RSS from roughly 46 MiB to
99–102 MiB on this skewed case; the worker/source caps bound admission,
and serial execution retains its previous memory profile. This is
the explicit memory/concurrency tradeoff.

Final real-source regression against `f2c05d3` (owner Rust inputs
unchanged from the preceding capture): 1,172 files and 274 findings,
seven byte-identical reports, zero AST failures. Strict delta on four
Rust files, three baseline matches omitted, zero new findings and
parse failures, exit 0 at workers 1 and 4 with identical JSON.
Remediation/architecture passed. Eight focused CLI regressions, four
hygiene/SQL fixtures and two worker/cache unit tests passed (14 total),
including a 48-file uneven workload,
the worker-request ceiling, staged/baseline/patch parity and a
deliberately later fast input error that must not supersede an earlier
stale diagnostic. Main `d4eb30fc` refreshed with no relevant Doctor,
owner Rust, dependency, toolchain or workflow changes from the
previous base. No Product or owner code edits, no manual full CI.

### D09: pinned release workload and CLI acceptance — 2026-12-24

Compare the first PR #4927 source revision `c01ad6e` and the complete
candidate `1612d75`, independently compiled with the pinned Rust
1.100.1 toolchain and locked Cargo release profile. Both binaries scan
exactly the same checked-out owner inputs at `1612d75`; this is an
incremental D09 comparison, not the original D00 benchmark. Seven
separate owner scans (Modules, Page Builder, Pages, Blog, Sandbox,
Installer, Docs) total 1,172 files, 274 findings, zero AST failures.
Two paired observations per worker count, alternating old/new order,
no concurrent builds or other scanner workload. Wall and CPU seconds
are medians across the two summed seven-process runs; RSS is the
largest individual process peak across both repetitions. Outputs
are byte-identical in all twelve runs.

| Requested workers | Old wall s | New wall s | Old CPU s | New CPU s | Old peak KiB | New peak KiB |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 16.649 | 16.088 | 16.078 | 15.969 | 41,652 | 42,008 |
| 2 | 16.134 | 15.790 | 26.919 | 30.139 | 58,740 | 57,468 |
| 4 | 15.607 | 13.117 | 42.362 | 47.446 | 75,740 | 83,104 |

The observed four-worker ordinary workload is about 16% shorter
in elapsed time (about 1.19x throughput) at the cost of about 10%
higher peak RSS and 12% more CPU. One/two-worker time differences
are small; two measurements do not justify a universal budget.
The same 48-file deliberately skewed fixture (12 heavy real file
copies, 36 tiny files) retains all 12 findings and byte-identical
reports. Release results expose a tradeoff not visible from the
earlier Debug speedup:

| Requested workers | Old wall s | New wall s | Old CPU s | New CPU s | Old peak KiB | New peak KiB |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 3.950 | 3.615 | 3.895 | 3.585 | 40,232 | 40,476 |
| 2 | 3.397 | 3.149 | 3.526 | 6.112 | 41,400 | 60,948 |
| 4 | 3.532 | 3.609 | 3.654 | 13.328 | 42,632 | 97,776 |

The four-worker skew case has no elapsed improvement in release
and substantially higher simultaneous memory/CPU cost. Do not
interpret the earlier Debug replay as a release guarantee; prefer
lower worker counts for memory-constrained or heavy-file-heavy
workloads until a resource-weighted admission improvement is
measured on both real and skewed inputs. No new detector or
performance threshold is introduced.

Independent current-source Debug standalone/xtask replay used 30
tracked changed Rust files and one untracked file (so true parallel
scanning is exercised). All five Git selectors (staged, diff,
changed, diff-only-new, changed-only-new) preserve exact JSON,
CSV, Markdown and patch bytes at 1/2/4 workers across both entry
points; findings counts 31/31/32/30/31 respectively. Index and
source bytes remain unchanged. Inclusive contract advisory JSON,
CSV and Markdown also match at workers 1/4. The independently
compiled release binary retains the deep recursive syntax failure,
lexical evidence and strict exit 2 byte-identical to Debug. Coverage
output is identical from Release, Debug and xtask: 832 catalog
entries, 219 native source IDs (70 contract-review), 11 compiler
imports and 602 owner-review entries. No owner or Product code
changes and no manual full CI.

Refreshed main `20573bcf`: Doctor sources, workflows, toolchain,
xtask and the 61-package locked Doctor closure are unchanged; eight
changed Page Builder/Pages Rust files replayed with both release
binaries yield three identical findings and no parse failures.
D09.2/D09.4 now have additional pinned evidence, but remain open
for the original D00-equivalent benchmark, wider stress corpus,
resource-weighted scheduling measurements, agreed resource budget,
and exact-head automatic package acceptance. The scope is frozen
for maintainer integration rather than adding speculative rules.

### D09: bound concurrent heavy AST allocation — 2026-12-24

The pinned release acceptance above showed that four workers on a
skewed 48-file workload increased peak RSS from 42,632 to 97,776 KiB
and CPU from 3.654 to 13.328 s without improving elapsed time.
Keep dynamic claims and ordered reports, but admit lexical/AST work
against the actual successfully read source length (no extra Git size
query or filesystem metadata guess). A shared 512 KiB active-work
weight budget uses a 16 KiB floor and clamps a larger admitted source
to the full budget so it can always run exclusively. The permit is
released after each source version, including baseline, successful
analysis, propagated import error and unwinding; baseline/current
versions never hold two permits. Input admission and Git cleanup are
unchanged. This is a weight heuristic, not a process RSS cap.

The first Debug experiment with weight admission alone lowered CPU
on the skewed workload (44.566/32.810 to 16.011/12.835 s), but peak
RSS barely changed (99,388/99,628 to 94,484/99,032 KiB). Serializing
large trees alone cannot avoid per-thread allocator/search-cache
retention when different threads take successive large sources.
Therefore versions at least 256 KiB use one persistent heavy AST
lane in parallel mode. The requesting worker waits for its owned
result, keeping its own Git reader and permit; the extra helper
does not increase the number of simultaneous source scans. Waiting
bounded source buffers and retained findings/patch data are outside
the active-weight budget. The lane is joined explicitly after all
worker senders have closed. Transport/worker failures remain
operational; errors with a target retain its original selection
index. No new source rejection or rule, and no automatic repair.

In a paired Debug experiment, the combined design on the same
four-worker skewed fixture reduced peak RSS from 101,712/99,320
to 45,844/45,236 KiB and CPU from 45.110/41.286 to 16.365/15.984 s,
with higher elapsed time (12.419/10.674 to 15.979/15.682 s).
This is a deliberate resource-vs-wall-time tradeoff, not a speed
claim for Debug.

Pinned Rust 1.100.1 locked release comparison, previous `1612d75`
source vs the new candidate; identical owner checkout used in the
preceding acceptance. Two paired repetitions, alternating execution
order, no other local compiler/scanner workload; wall/CPU medians,
peak RSS is maximum individual process RSS. The ordinary four-worker
case has a third paired repetition to check timing variability.

| Requested workers | Old wall s | New wall s | Old CPU s | New CPU s | Old peak KiB | New peak KiB |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Ordinary 1 | 21.826 | 21.404 | 21.047 | 21.230 | 41,952 | 42,020 |
| Ordinary 2 | 17.294 | 15.422 | 32.642 | 28.806 | 59,188 | 71,560 |
| Ordinary 4 (3 pairs) | 13.208 | 13.603 | 45.725 | 46.807 | 83,872 | 90,488 |
| Skew 1 | 4.271 | 3.684 | 4.233 | 3.631 | 40,420 | 40,524 |
| Skew 2 | 3.435 | 3.625 | 6.518 | 3.625 | 61,352 | 40,604 |
| Skew 4 | 2.992 | 3.208 | 10.128 | 3.185 | 98,124 | 41,940 |

On skewed four-worker release input, peak RSS fell about 57% and
CPU time about 69% at approximately 7% longer elapsed time. Ordinary
four-worker elapsed samples were 13.247/13.204/13.208 versus
13.603/16.365/11.609 s; median about 3% slower, peak RSS about 8%
higher, so no universal speed or memory improvement is claimed.
Ordinary two-worker peak RSS rose; one-worker memory is comparable.
The dedicated lane confines heavy allocations and provides a concrete
resource guardrail, with an explicit ordinary-workload tradeoff.
Further admission tuning needs evidence rather than more arbitrary
limits. All 1,172 real files, 274 findings, and 48 skewed files,
12 findings, have byte-identical JSON across variants/1/2/4 workers
and all repetitions, with no AST failures.

Focused verification: three scanner unit tests and eight CLI tests
passed, including large current/index/baseline versions, exclusive
oversize-weight admission, waiting/RAII cleanup, earliest target
stale-span error via the heavy lane despite later fast invalid UTF-8,
Git batch recovery, and report/patch order. Strict Clippy and fmt
passed. Strict delta of two Rust files at 1/4 workers and Release
matches Debug: exit 0, no blocking findings/parse failures, three
baseline matches and one visible heuristic advisory
P-RUST-LOCK-FOR-ATOMIC. The scalar mutex is intentional here because
the condition-variable wait/recheck and weight reservation must
share the same lock; replacing it with a standalone atomic would
not implement that coordination. The advisory is not hidden or
suppressed. Coverage output remains 832 catalog entries. Main
refreshed to `11898715`: no Doctor/dependency/xtask/toolchain/workflow
changes; 19 newly changed owner Rust files yielded four byte-identical
findings without AST failures. Product and owner code untouched;
full CI not manually dispatched. Broader D09 acceptance remains open.

### Scalar mutex compiler ownership — 2026-12-24

Start from integrated PR #4927, main `15de809e` (merge parents
`11898715` and `ad73f928`). The previous Doctor delta produced a
visible P-RUST-LOCK-FOR-ATOMIC advisory on its new admission counter.
Inspection reproduces three current production type-only advisories:
Doctor `src/cli.rs:596` and Core `events/bus.rs:21,29`. The former
coordinates reservation with Condvar::wait_while and notification;
the Core lock couples receiver ownership/subscription and the
publication check with the send operation. Simply replacing these
fields with atomic scalars would not preserve their invariants.
No owner code change. A tracked-source search of conventional
scalar Mutex declarations/constructors outside Product found
test-oriented examples and these coordinated production fields;
no confirmed actionable independent scalar-lock defect was
established by the type-only check. Do not repeat this search
without new evidence.

Pinned Rust/Clippy 1.100.1 on the type-correct
`tests/fixtures/clippy_scalar_mutex.rs` replay: the default scoped
Cargo capture contains no relevant diagnostics; explicit
`-W clippy::mutex_atomic -W clippy::mutex_integer` produces three
typed observations at local constructions (bool/usize/u32,
lines 55–57). Coordinated Condvar and check-and-send fields and a
custom Mutex control produce none. Clippy intentionally does not
cover all field/parameter or async/custom lock shapes; their
synchronization remains owner review. The old native type matcher
also warns about the three independent typed locals, duplicating
the opt-in compiler observation; it cannot establish real
synchronization semantics for the other types.

Retire this native source-only matcher rather than build a second
partial Mutex lint or suppress the valid locks with allow attributes.
The existing ID remains compiler-owned with the two explicit Clippy
codes, P2 heuristic only. Ordinary native scans no longer warn from
Mutex type declarations; explicit rule selection requires a Cargo
capture. A real Cargo JSON import returns exactly the three opt-in
findings with original lint codes and columns, zero from the default
capture, and strict exit 0. Compiler diagnostics are still review
evidence, not an automatic invitation to replace a lock.

Current catalog 832/218 native (148 ordinary; 70 contract review)/
12 compiler imports/602 owner review; no IDs added or deleted.
Nine bounded current-source replay selections (1,174 files) report
280 before / 277 after, all other observations and metadata equal
after removing only these three coordinated-lock advisories;
the seven previously measured owner selections preserve all 274
findings on 1,172 files, zero AST parse failures. The strict six-Rust
file delta is byte-identical at worker counts 1/4, exit 0, no new
findings or parse failures, one matching baseline omitted. Five focused CLI tests and two hygiene tests (including the established
JSON snapshot) passed; strict Clippy, fmt, remediation and architecture
passed. The compiler overlap register and fixture snapshots record the
retirement. Main refreshed to `fead1b08`; no relevant Doctor, dependencies,
toolchain, xtask, workflow or replayed owner inputs changed.
No Product scan, owner edits or manually dispatched full CI.

### JSON clone before filter and decode — 2026-12-24

Input PR #4928 `b273666` (main `fead1b08`). Pages
`src/services/page/helpers.rs:369` clones the typed
`Option<&serde_json::Value>` before rejecting non-object metadata.
The rejected input can be an allocated large array or string.
PageBuilder admin `src/browser_intent.rs:142` clones its borrowed
JSON payload before deserializing the existing
`SsrLocalePolicyRequest` and mapping the error; unconsumed fields
are copied too. Pages generic artifact decoder `from_json` and
Core API `TenantContext::get_setting` contain the same qualified
from_value(clone) cost. These are source review candidates, not
claims about current runtime payload size or a change to contracts.

Expand two existing native IDs, no new rules:

- P-RUST-ZERO-COPY-OPPORTUNITY recognizes only an explicit,
  qualified serde_json::from_value supplied with a zero-argument
  clone of a simple local, one local dereference, or one field on
  a local, followed directly by map_err(...) or ok(). The existing
  P-RUST-JSON-CLONE-FOR-STATUS remains the sole direct is_ok/is_err
  owner. Computed/indexed clone receivers, unqualified/custom
  deserializers, other consumers and already borrowed deserialization
  stay out of this extension. Moving a no-longer-needed original
  can also be correct; a borrowed Value deserializer may allocate
  for output or call different custom visitor callbacks, so measure
  and compare output/error behavior before changing the implementation.
- P-RUST-CLONE-BEFORE-FILTER now reports a leading local initializer
  using an explicit Option<&serde_json::Value> function/method parameter,
  cloned before a pure is_object/is_array/is_string predicate on its
  closure binding, optionally followed by unwrap_or_else. This narrow
  leading initializer avoids local shadowing; cheap null-only rejection
  (real SEO snapshot at meta.rs:838–839), unknown types/predicates,
  and already-filtered input remain clean. Native direct iterator
  iter().cloned().filter is removed: pinned Clippy default
  iter_overeager_cloned reports the typed String iterator, corrected
  filter-before-cloned control is clean, and no direct real production
  matches were found in the explored non-Product paths. Leave that
  form to Clippy instead of importing another duplicate. Record the
  negative search and verified overlap.

Typed control: exact PageBuilder locale-policy DTO fields and Pages
metadata helper body are reproduced in
`tests/fixtures/json_clone_ownership.rs`. With project-pinned
serde 1.0.229 / serde_json 1.0.157 and Rust 1.100.1, independent
borrowed implementations equal the owned implementations for
accepted output, rejection error text, empty/null inputs and
accepted/rejected metadata. Normal and opt-in Clippy
redundant_clone/clone_on_copy/iter_overeager_cloned/
unnecessary_to_owned do not flag these actual borrowed JSON
clone/decode or Option shape expressions (the opt-in replay did
flag unrelated fixture input construction clones). Default Clippy
does catch the iterator-only case above.

Separate locked Release allocation-counter replay uses 50,000
128-byte strings in an ignored input field or rejected array,
ten invocations per variant, source construction outside the
measurement, two repeated runs with identical allocation counts.
Total requested allocation bytes, not RSS or live bytes:

| Case | Old allocations / bytes | Borrowed or filtered allocations / bytes |
| --- | ---: | ---: |
| Accepted DTO, large ignored field | 500,070 / 80,006,770 | 20 / 70 |
| Rejected DTO, wrong field type | 500,080 / 80,008,330 | 40 / 1,800 |
| Rejected metadata array | 500,040 / 80,006,440 | 30 / 6,440 |
| Accepted small metadata object | 90 / 12,940 | 90 / 12,940 |

The cost here is material (about 8 MB of allocation requests per call
on the deliberately large ignored/rejected value); the accepted-object
control shows why there is no universal zero-copy claim. No owner
implementation was changed. Do not extrapolate these measurements
to ordinary input sizes or to every reported DTO.

Nine real owner selections (Modules, Page Builder, Pages, Blog,
Sandbox, Installer, Docs, SEO, Core API), 1,298 Rust files,
302→348 findings: 45 direct cloned-decode review locations and
one Pages shape-filter location, all other findings identical,
no AST failures. Examples include capability decoding in Sandbox,
event/schedule delivery in Modules, and bulk decode in SEO.
No native iterator-only warning removed on this corpus; new
findings are source-level candidates, not runtime-proven defects
or blanket speedup promises. Six targeted hygiene tests (typed
replay, exact source boundaries, existing status and ownership
fixtures, iterator overlap and snapshot) plus two scoped CLI tests
passed. Strict Clippy/fmt and strict three-Rust-file delta (1/4
byte-identical, exit 0, one baseline match, zero new/parse) passed.
Current catalog remains 832/218/12/602. Refreshed main
`fc036c5f`: Doctor's 61-package locked dependency closure,
toolchain, workflow and xtask unchanged; changed PageBuilder Rust
file replayed with zero findings, byte-identical. Product not
scanned, owner code untouched, no manually dispatched full CI.

### JSON selected-field fallback and cloned array projection — 2026-12-24

Input PR #4928 `72a2a41`. Six actual source-review locations extend
the preceding deep JSON clone work. PageBuilder admin
`browser_intent.rs:131,441` and `capability_access.rs:227` select
a nested patch/stroke, clone it, or clone the same entire payload
when that field is absent, then decode it. Two named stroke owners
are immediately consumed by the adjacent from_value(...).map_err
initializer. Avoiding the input clone must not turn a present null
or malformed nested field into the whole-payload fallback.

SEO `services/meta.rs:844` clones the array of translation snapshot
values before per-item deserialization; Search `dictionaries.rs:681`
and Modules `governance/upload.rs:341` clone a whole JSON array before
collecting string projections. The latter two can recursively copy
even non-string entries that will be discarded. Blog discussion's
non-JSON child collection clone is a negative control, not evidence
for this rule.

Expand the existing P-RUST-ZERO-COPY-OPPORTUNITY for exactly
`local.get("literal").cloned().unwrap_or_else(|| local.clone())`
feeding qualified from_value with direct map_err/ok, or the adjacent
named local consumed in the next local initializer. Require the
same simple receiver, literal key, no intervening statement or
general binding inference. The existing direct clone/status
boundaries stay unchanged.

Expand P-RUST-INTERMEDIATE-COLLECT for immediately collected
filter_map projections of a cloned JSON array through
unwrap_or_default().into_iter(). Three bounded forms: explicitly
typed serde_json::Value row read and as_array, qualified parsed JSON
followed by a direct local as_array().cloned() callback (strings
only), and Value::as_array followed by a direct qualified per-item
from_value match (decode only). The string consumer must be the
exact as_str().map(ToOwned::to_owned or ToString::to_string) shape.
No general clone/iterator inference or lazy uncollected iterator,
unknown input/projection or already borrowed traversal; the typed
controls preserve missing/non-array behavior, ordering, invalid
entries and decoded output/error semantics. No owner implementation
change or automatic repair.

Pinned Rust/Clippy 1.100.1, serde 1.0.229 / serde_json 1.0.157:
type-correct controls using the actual KeyStroke/ModifierState
fields, the SEO translation input DTO fields, and Search/Modules
string projection are retained in
`tests/fixtures/json_selected_copy.rs`. Present null/invalid stroke
is rejected even when a valid whole payload is available; absent
stroke falls back to the root. Array replay compares accepted
strings (including repeated values) and records the ordered
per-entry decode successes/errors instead of logging, to verify
both accepted and rejected outcomes. Default Clippy plus explicit
redundant_clone, clone_on_copy, iter_overeager_cloned,
unnecessary_to_owned and needless_collect emitted no diagnostics
on the typed replay. The earlier iterator-only overlap remains
owned by Clippy.

Independent Release allocation-counter replay with large ignored
or rejected input (50,000 x 128-byte strings), ten calls per variant,
two repetitions with identical counts; total requested allocation
bytes, not live bytes or peak RSS. Input construction is outside
measurement. No wall-time claim (local build contention varied).

| Case | Old allocations / requested bytes | Borrowed allocations / requested bytes |
| --- | ---: | ---: |
| KeyStroke present nested field | 500,150 / 80,013,290 | 20 / 50 |
| KeyStroke root fallback | 500,150 / 80,013,290 | 20 / 50 |
| Strings, rejected nested array | 500,090 / 80,003,100 | 40 / 990 |
| Strings, only accepted small strings | 70 / 1,020 | 40 / 990 |
| Translation accepted/rejected entries, large ignored fields | 1,000,210 / 160,027,300 | 80 / 8,580 |

This deliberately large replay demonstrates material copy cost,
not a runtime payload-size claim or a universal speedup. Output
ownership, error logging, malformed-present vs missing behavior and
custom Deserialize contracts must be checked by the owner.

Ten current real selections (previous nine plus Search), 1,411 Rust
files, 385→391 findings: three selected decodes and three array
projection locations, no other changes or AST parse failures. Seven
focused tests (six hygiene, one CLI), strict Clippy, fmt, remediation
and architecture passed. Strict four-Rust-file delta exit 0 at 1/4
workers, byte-identical, no new findings/parse failures, one baseline
match. Catalog unchanged 832/218/12/602. Refreshed main
`70adc6da`: relevant Doctor source, dependency, toolchain, xtask
and workflow inputs unchanged; 29 changed Blog/Pages Rust files
replay with 12 identical findings and zero parse failures. Product
not scanned, owner code untouched and full CI not manually dispatched.

### File-local repeated sorting keys and optional position lookups — 2026-12-24

Input PR #4928 `fbce6f8` (main `70adc6da`). Real witnesses:
Marketplace Balance `reversal.rs:271,685` sorts through the
same private file-local `entry_sort_key` that returns
`(Uuid, Uuid, String, String)`, materializing account and direction
labels. Existing direct sort-key checks missed both a bare helper
function reference and the callback forwarding a borrowed field.
Commerce `checkout_plan_builder.rs:672,689` and
`checkout.rs:1279,1296` map adjustments/tax lines into result
records whose optional line item ID triggers a linear position
search of the captured cart line items. This can multiply outer and
inner collection sizes. No owner or Product code change.

Expand two existing native IDs. P-RUST-ALLOCATING-SORT-KEY follows
only a unique attribute-free private file-root helper with a single
immutable reference argument, explicit String or flat tuple
(including the String-returning converted component), expression-only
body and the already supported direct conversion shape. Direct
sort_by_key/sort_unstable_by_key statements in root free functions
or direct impl methods receive either the bare function reference
or a unary callback forwarding the item or its borrowed named
field. Exclude cached keys, computed arguments, helper shadowing by
parameters/generics/preceding local patterns, unknown macro binding
or local items and nested modules. First identify possible allocating
helpers; files without them do not get a binding/body scan. No
transitive call analysis. The clone-only balance.currency_code
case remains owner review rather than assuming an arbitrary clone
allocates; the real Channel predicate position sort handles at
most five constructed predicates, so do not add a generic sort
linear-lookup rule on that small bounded case.

P-RUST-REPEATED-LINEAR-LOOKUP adds direct iter/into_iter mappings
whose struct result leading field resolves an optional named
outer field with and_then. The unshadowed callback key is compared
with an inner item's named field in a captured local/one-field
collection's direct iter().position predicate. Allow its
expression-only block wrapper. Other predicates, row-local lists,
computed or different keys, index lookups, preceding field effects
and nonleading arbitrary searches remain out. Preserve absent or
missing keys, first-match semantics for duplicates and outer
order; measure actual collection sizes. Report advice, not rewrite.

Pinned Rust 1.100.1 `clippy-driver` default plus explicit
unnecessary_sort_by/redundant_clone/map_entry emitted no diagnostics
for the typed old or control shapes. Release typed replay models the
real Marketplace field ordering with u128 identity components
(equivalent ordered identity test inputs) and the actual
account/direction enum labels, 10,000 deliberately mixed rows;
stable old, cached-key and borrowed tuple comparator produce exactly
the same row order including ties. Two repeated allocation-counter
runs, input setup outside the measurement (total requested allocation
bytes, not RSS):

| Sort | Allocations | Requested bytes | Two wall observations (ms) |
| --- | ---: | ---: | ---: |
| Owned helper key | 577,685 | 8,036,679 | 14.012 / 25.723 |
| Cached owned keys | 20,001 | 1,218,333 | 3.801 / 5.941 |
| Borrowed comparator | 1 | 480,000 | 1.210 / 3.066 |

Commerce replay uses 5,001 line items (including a duplicate)
and 5,000 optional references, including missing and absent IDs.
Identical first-match positions and outer order. Linear
12,826,677 equality comparisons vs 5,001 indexed construction
attempts and 4,705 present-key lookups (operation counts, not an
equivalent raw hash-comparison count). Linear requested allocation
80,000 bytes vs indexed 350,352 bytes; measured 11.964/17.687 ms
vs 0.527/0.454 ms. An index consumes more memory and may not help
small carts; no extrapolation to actual production cardinalities.
The typed test replay retains tie order and missing/duplicate key
controls; no business logic is changed.

Thirteen non-Product selections (previous ten plus Commerce,
Marketplace Balance and Channel): 1,879 Rust files, 523→529
findings, exactly four optional-position and two helper-sort
advisories, all prior observations identical, zero AST parse
failures. Five focused hygiene and one CLI test passed, strict
Clippy/fmt/remediation/architecture passed, strict four-Rust-file
delta exit 0, matching baseline one, no new findings or parse
failures and byte-identical at 1/4 workers. Catalog unchanged
832/218/12/602. Main refreshed to `19de1133`: no relevant Doctor
source/dependency/toolchain/workflow/xtask changes; ten updated
non-Product Channel/Search Rust files yield 12 byte-identical
findings (two Product-named Search sources not replayed). No Product
changes or manual full CI. These are six source-level review
locations; the measured costs are controlled typed replays, not
runtime-reproduced business defects.

### D09: tracked report destination safety and package evidence — 2026-12-24

Automatic Doctor acceptance of the previous scope has now completed.
[PR #4928, run 51463321122/job 159043045861](https://github.com/RusTokRs/RusTok/actions/runs/51463321122/job/159043045861)
checked the exact synthetic merge `ea11481f7d6fd017414e7e2f5f1fa9903b311574`
of head `0557d065aaf93c8afdd6ebe9a1d9fc2a68a29d58` into
`19de1133a8b04d02f031f83990fe2ce1a5c8d51e`; its tree has no file
delta against that head. Locked package tests passed **644 / 0 / 6**
(349 library, 103 CLI, 162 hygiene, 30 logic); strict review of 11 Rust
files found zero new findings, one baseline match. The earlier
[final #4927 Doctor job](https://github.com/RusTokRs/RusTok/actions/runs/51451712136/job/159000115828)
checked `8cfbed36bdb04118549f8a45b7088fee3991c51d`, the synthetic
merge of `ad73f928` into `11898715` before integration as `15de809`;
637 / 0 / 6 package tests passed and the strict gate passed with one
P2 scalar-mutex advisory subsequently retired by #4928.
These are version-specific package results, not all-workspace CI.

The report preflight already rejects Rust sources, Cargo inputs, Git
metadata and hard-link aliases, but could still truncate tracked non-Rust
content. On an isolated Git checkout using the actual Doctor README and
main.rs copied from `0557d06`, with an uncommitted documentation addition,
`hygiene --path source.rs --markdown-report README.md --json` returned
0 and overwrote the README (its SHA-256 changed). The new binary returns
2, emits no report/JSON, and preserves its bytes and Git index.

Check requested entries and resolved destinations against the current
checkout's index with one literal-pathspec Git query for up to six
relative paths. Tracked staged additions and missing files are refused
before any report is written. A symlink to a tracked target and a
tracked symlink to an external report are both refused; an ordinary
untracked report, including a literal glob-like name, can still be
created or updated, and an untracked external alias is supported.
The guard is not a concurrent filesystem/index lock. Explicitly export
to an untracked path first if a versioned report is desired.

No rule IDs or scanner producers change. Seven focused CLI tests
passed, including two new regressions, Git snapshot report parity,
existing Git metadata safeguards and untracked output controls.
Strict Clippy and formatting passed. Captured main
`d9416d5d73c34c8c56be1e737fcc341e1472b744` retains identical Doctor,
catalog, dependency, toolchain, CI and xtask inputs. On 35 refreshed
non-Product Rust files from the prior selections (14 manifests,
one Product-named source excluded), old worker-1 and new worker-4
JSON/CSV/Markdown/patch are byte-identical, with 23 findings and
zero parse failures; rebuilt xtask matches every format and refuses the
same tracked README with exit 2. Strict two-file delta exits 0 with
three matching baseline findings, no new findings or parse failures,
byte-identical at one/four workers. Remediation and architecture gates
passed. No owner or Product edits, no manual full CI.
The newest package run remains automatic after publication.
### D09: integrated #4927 evidence and bounded hotspots streaming — 2026-12-24

[PR #4927](https://github.com/RusTokRs/RusTok/pull/4927) was integrated
as `15de809e4be403a84745aa3f47249e9046a4f718`. The completed
[Doctor job 159000115828, run 51451712136](https://github.com/RusTokRs/RusTok/actions/runs/51451712136/job/159000115828)
checked out `8cfbed36bdb04118549f8a45b7088fee3991c51d`, the merge of
`ad73f928c9f39f42f13a64c3e1547d649aff572c` into `11898715`.
Both checkout and integrated commit resolve to the same Git tree
`f1bf09de9d2fd494d030984fc711401b1cd8b428`; `git diff --exit-code`
confirmed identical contents. The locked Doctor package suite passed
637 tests (349 library, 102 CLI, 156 hygiene and 30 logic), zero failed,
six ignored. The actual-parent strict gate passed with the expected
nonblocking scalar mutex/condition-variable advisory. This is exact
integrated Doctor evidence, not a green overall workflow or a test of
later main, whose Cargo inputs changed.

At input main `579014d00481aed6bfbd9ba6ed7618ddea3e3427`, hotspots' separate
streaming reader still accumulated each entire physical line (and the
first 20 lines for lexical generated-file classification). A single large
line could grow its allocation proportionally to source length; a large
header could also multiply allocations in the lexical mask. These are
Doctor input-resource defects, not owner-code findings.

The body now counts physical lines in fixed 8 KiB chunks, retaining only
the at-most-three-byte incomplete UTF-8 suffix between chunks. All bytes
are validated, including excluded generated-file bodies; malformed or
truncated UTF-8 remains an operational failure. Newline accounting is
checked, counts a nonempty unterminated final line exactly once, and
preserves CRLF and empty-file behavior. The generated-file decision still
uses the full lexical first 20 physical lines (or EOF if shorter); its
retained input is bounded to the existing 2 MiB lexical byte envelope,
with a one-byte overflow probe. An oversized header fails with exit 2
and no ranking rather than guessing from a truncated marker. No full-body
byte/line cap, independent lexer, new dependency, diagnostic ID, or report
schema change. Staged reads preserve the existing Git framing and cleanup.

Locked Debug standalone replays on the same fixtures (one fresh child
per measurement, wait4 peak RSS): a 32 MiB body line ending in CRLF
followed by an unterminated final line returns identical JSON
(22 physical lines) and exit 0, working tree 40,064→8,832 KiB and staged
40,320→8,832 KiB. The 16 MiB generated-header fixture now returns exit 2
without partial stdout (89,208→9,400 KiB). Observed body wall times rose
from 0.079→0.273 s working tree and 0.089→0.401 s staged in Debug; this
is a bounded-memory tradeoff, not a general release throughput claim.
The ordinary Doctor source hotspots JSON remained byte-identical.

Scoped Rust 1.100.1 evidence: locked `cargo check -p rustok-doctor`,
strict package Clippy, format check, diff remediation/architecture gate,
two new unit cases and seven filtered hotspots CLI cases passed. The
strict changed-only-new source delta scanned two Rust files with zero
findings or parse failures, exit 0 and identical JSON at requested
workers 1/4 (small selection remains serial). Coverage includes the exact header limit/overflow, split
four-byte UTF-8 and invalid tails, long body, generated/late markers,
working-tree/index separation, and existing report bytes. Full workspace
and package test runs remain with the maintainer/automatic CI. No Product
or owner edits/scans, no manual full CI, and no broader D09 completion.
Main refreshed to `3bb797f236197c7b8fa81c0f09e272f36291a243`; Doctor,
workspace manifests/lock, toolchain, xtask and CI inputs are unchanged.

### D09: integrated #4928 and relocated Git metadata safety — 2026-12-24

[PR #4928](https://github.com/RusTokRs/RusTok/pull/4928) is integrated as
`e83f4ae82c28481c32df303af861403a5dfa63b5` (final PR head
`8aacb91a1bc1096492924a84510ba386cdae1519`). The scalar-mutex compiler
ownership, deep JSON clone and selected-field/array reviews, file-local
sort/position reviews, and tracked-report protection are retained. The
preceding direct-main hotspots streaming change is also present. At the
start of this slice, automatic final-head CI run `51515500428` and
integrated main CI run `51515543600` were pending. The earlier 644-test
Doctor job remains prior-head evidence, not a test of this merge.

On the integrated `e83f4ae8` standalone Debug binary, a selected-source
report with `GIT_INDEX_FILE` set to an existing alternate index outside
`.git` returned 0 and replaced its Git index bytes with CSV. With
`GIT_OBJECT_DIRECTORY` pointing to a separate primary object store, a
writable real loose blob in that store was likewise overwritten by CSV.
A report to the alternate index's initially absent `.lock` path returned
0 and created a bogus lock, which can prevent subsequent Git writes.
These are isolated Git fixture replays, not changes to the real checkout.
The earlier tracked-file and Git administrative-directory checks were
insufficient because these paths need not be tracked or under `.git`.

The shared report preflight now additionally resolves the actual index
and primary object directory through `git rev-parse --path-format=absolute
--git-path`. Protect the index identity and its `.lock` spelling, including
missing files and resolved aliases, and all descendants of the actual
primary object directory. A missing alternate index parent is allowed
because a destination there cannot pass existing output-parent admission.
An unrelated untracked report is still writable. This is a read-only
metadata lookup, not an index/filesystem lock or a survey of other Git
repositories and external alternate object stores. Existing report schema,
source producers, catalog and all input selection remain unchanged.

The same three isolated replays now exit 2 before stdout/reports: index
and blob bytes preserved, no false lock created, original blob readable by
Git. The ordinary untracked report exports byte-identical JSON, CSV,
Markdown and patch; on the real Doctor src selection (48 files, 19 total
findings, zero AST failures) all four formats remain byte-identical.
The catalog output remains identical (832/218/12/602). Three new
regressions cover relative/absolute relocated paths, object/index symlink
aliases, absent locks and indexes, missing index parent, all output modes,
preflight ordering and normal untracked control. All 13 filtered report
output CLI tests passed (Rust 1.100.1 locked). Strict package Clippy,
formatting, diff remediation and architecture checks passed. The
strict only-new delta on two Rust files returned 0 with three baseline
matches, no new findings or AST failures and equal JSON at requested
workers 1/4 (small selection is serial). No new diagnostic IDs, owner or
Product modifications/scans, nor full test or manual CI dispatch.
Broader D09 remains open.

### D09: flat recursive expression-token admission — 2026-12-24

Input main `1324891f6f3939b02a3592490b4c5e99a8ff73c7` retains #4928,
the bounded hotspots reader and relocated Git metadata protection. The
integrated #4928 automatic CI run `51515543600` was subsequently canceled;
retain the earlier exact-head 644-test Doctor evidence separately.

The common parser guard bounded physical groups and punctuation, but seven
balanced source fixtures still aborted the scanner worker with stack
overflow on the locked Debug baseline (Rust 1.100.1, no core dump):

- 1,024 chained `return` keywords;
- 512 chained `break` keywords;
- 1,024 chained `yield` keywords;
- 1,024 right-associative plain assignments;
- 1,024 nested `if` conditions without enclosing groups;
- 8,192 flat `else if` clauses;
- 8,192 chained `as` casts.

These are reproduced analyzer failures, not owner-code defects or claims
that the fixtures type-check. Each contains an independent lexical include
observation; the process previously aborted instead of returning a report.
The ordinary baseline completed shallower controls (128 for all witnessed
shapes). Deep boolean/method/angle chains remain covered by the existing
punctuation guard.

Add a third independent active-expression token budget of 128 to the same
masked, fixed-frame lexical preflight. It recognizes plain `=` and exact
`if`, `return`, `break`, `yield` and `as` keywords, not substrings of names,
raw identifiers, equality, match arrows or compound assignment punctuation
already covered by the existing guard. Child frames contribute to the
active total; closing groups, independent statement/brace boundaries and
sibling commas retire the corresponding costs. `else` and `as` after a
brace keep the outer chain active. Attached opaque macro token trees,
comments and literals remain outside the flat token counts. The original
physical/punctuation budgets and diagnostics are unchanged. This remains a
conservative syntax admission envelope, not type checking or a guarantee
against every possible parser/visitor recursion shape.

Hygiene reports the new token-limit error at its original line with lexical
findings intact; strict gates exit 2. Both selected pagination inputs and
the optional Cargo highlighted-statement parser reuse the same admission.
A selected abusive highlight fails before capture acceptance; unselected
fragments do not consume parser work. No rule, dependency, producer,
source mutation, or report schema change.

Focused tests on pinned locked Rust: three source guard tests, three
filtered CLI recursion tests (including 27-file serial/parallel regression
with all seven formerly fatal sources), and the Cargo highlight regression
passed. Both source and DTO reject the new shape in pagination review.
The separate 128-token exact boundary, independent guard statements,
raw identifier/marker/opaque macro controls, match arrows, and accumulated
nested-frame cost are covered. Strict package Clippy, formatting, diff
remediation and architecture checks passed. The strict changed-only-new gate (three Rust files) returned 0, no new/matching
findings or parse failures; JSON equal at requested workers 1/4 (small
selection remains serial). The same 1,172 real Rust files across Modules,
Page Builder, Pages, Blog, Sandbox, Installer and Docs retain 319 total
findings, seven byte-identical worker-4 reports and zero AST failures.
No Product scan, owner edit, package-wide test or manual full CI dispatch;
D09 remains open.

### D09: bounded native finding evidence materialization — 2026-12-24

Input main `9046f0bd0f4c125f6aff77cfc6becbd326ab608d`. The per-version
source admission and syntax bounds did not bound repeated diagnostic
payloads: every native occurrence cloned its full physical source line.
A single admitted line containing 5,000 `include!("local.rs");` occurrences
(105,001 source bytes with newline) caused an allocation abort even in
summary-only mode under a 384 MiB process address-space limit (isolated
Debug standalone, locked Rust 1.100.1). At 1,000 and 2,000 occurrences the
baseline returned strict exit 1, with 38,532 and 101,936 KiB maximum RSS;
the 5,000-occurrence process aborted at 383,556 KiB. A separate admitted
AST fixture containing 2,000 same-line unsafe Send implementation statements
also emitted 2,000 observations. These are synthetic analyzer amplification
replays, not new findings in owner code or Rust type-validity claims.

Bound native finding materialization independently to 32 MiB accounted
bytes per current/staged/baseline source version. Charge the `Finding`
record slot and actual path/content/message/fix byte lengths before copying
full source evidence. Lexical and AST findings share the same budget; the
comment-marker rules charge and preserve their original (unmasked) lines
without first materializing a different line. No content truncation,
occurrence deduplication, changed rule IDs, or weakened baseline equality.
The cap is applied to raw native findings before report selection/filtering.

Exhaustion is a typed scan failure: discard that incomplete native record
set and fail the CLI operation with exit 2, naming the target, snapshot
phase and line before writing stdout or any requested report. The existing
ordered worker failure path handles parallel scans; an exhausted baseline
cannot silently establish a comparison. The finding-only library entry
point returns no record set for this rejected version, consistent with its
existing best-effort source admission behavior. The optional compiler
capture keeps its independent evidence budget; this cap is neither a
process-wide RSS bound nor an aggregate report storage limit, and does not
claim every AST intermediate or preview allocation is bounded.

Same-input Debug replay under the same 384 MiB limit: the 1,000-occurrence
case remains strict exit 1, with byte-identical summary (38,532→38,688 KiB).
The 2,000- and 5,000-occurrence cases now return exit 2 before stdout,
101,936→47,204 KiB and 383,556→51,380 KiB peak RSS respectively. These are
single wait4 observations, not portable memory or throughput thresholds.
The ordinary seven-source-selection corpus (1,172 Rust files in Modules,
Page Builder, Pages, Blog, Sandbox, Installer and Docs) retains 319 findings,
zero AST failures and byte-identical JSON at four workers.

Two focused unit tests and two CLI tests cover lexical and AST rejection,
1,000 retained same-line observations with exact full content, comment
markers, serial/parallel deterministic error, prior report preservation,
summary-only, and staged/current versus baseline snapshots. Existing
malformed-source parity and recursive-token CLI controls passed. Strict
package Clippy, formatting, diff remediation and architecture checks passed.
Strict changed-only-new delta on four Rust files returned 0 with three
matching baseline findings, zero new findings or parse failures, and
identical JSON at requested workers 1/4 (small selection remains serial).
No new dependency, diagnostic ID, owner or Product edit/scan, or manual
full CI dispatch. Main refreshed to `ac4f83655d0fab3319e85409e7413b3ca30c91bb`;
Doctor, pinned build inputs, verification configuration and selected owner
inputs are unchanged. D09 remains open.

### D09: aggregate retained-report admission — 2026-12-24

Input main `f900fd1adec0a8e9d2a079637952e76089b340d6`. The prior 32 MiB
native finding budget independently bounded each source version but not the
completed results retained for a single report. In an isolated Debug replay
with 21 files of 1,000 same-line include occurrences each (441,021 source
bytes total), every file fits the native finding envelope individually.
Under a 384 MiB process address-space cap the baseline still aborted from
allocation failure with one and four requested workers. The smaller five-
and twelve-file fixtures completed but retained the full accumulated result.
This is an analyzer resource defect, not a new owner code finding.

Introduce a 128 MiB shared accounted completed-report budget, separate from
active source admission and per-version native/optional import bounds. A
worker first filters scope, cancels matching baseline occurrences and
applies report filters. Charge retained result slots, full native/imported
finding record and payload lengths (including compiler evidence-code text),
current/baseline coverage failure text, and patch source snapshots and path
keys if retained. Reuse the native finding byte-accounting helper so both
paths preserve the same full evidence semantics. Atomic reservation either
admits the entire result or marks the report budget irreversibly exhausted.
Workers discard retained successes and continue remaining source checks
without accumulating more report payloads so the same earliest target
error and Git reader cleanup semantics survive an exhaustion race. An
otherwise successful scan returns operational exit 2 before any report or
stdout; no partial aggregate, content shortening, new ID or report schema
change. Canceled baseline and filtered-out findings do not consume this
completed-report budget.

Same-input, one-run locked Debug replays with the same 384 MiB virtual
address-space limit and wait4 peak RSS (KiB):

| Files / requested workers | Baseline exit / peak | Candidate exit / peak |
| --- | ---: | ---: |
| 5 / 1 | 1 / 124,656 | 1 / 124,528 |
| 5 / 4 (serial) | 1 / 124,720 | 1 / 124,584 |
| 12 / 1 | 1 / 274,920 | 2 / 167,356 |
| 12 / 4 (serial) | 1 / 274,944 | 2 / 167,032 |
| 21 / 1 | abort / 383,936 | 2 / 168,640 |
| 21 / 4 | abort / 312,580 | 2 / 240,852 |

Admitted five-file summaries are byte-identical. Both over-limit workloads
return the same explicit resource error and no partial report at 1/4
workers. These observed bounds concern accounted retained results, not a
portable RSS limit, throughput threshold or guarantee against arbitrary
process limits. Additional probes at 8/16/32 requested workers under that
same artificial address-space cap still abort on the 21-file stress case;
32 requested workers (21 actually used) can also fail on 21 clean files.
Transient finding/source work, allocator arenas, regex state and thread
stacks are not controlled by the aggregate retained-result budget. Record
this unresolved high-concurrency limitation separately; do not claim all
D09 resource exhaustion resolved. Use lower worker counts for tightly
constrained environments pending further measured active-work admission.

Two new scoped unit tests verify exact-limit concurrent reservation, sticky
exhaustion, and accounting of compiler/patch/failure data. Two new CLI tests
verify real over-limit report rejection and existing report preservation,
filter/baseline-cancellation controls, and identical earliest source error
at workers 1/4 despite concurrent accumulation. The two prior per-source
finding budget controls and weighted source/index/baseline control also
passed (seven focused tests total). Strict Doctor package Clippy,
formatting, diff remediation and architecture checks passed. Strict three-file delta returned 0, three baseline matches, zero new
findings/AST failures, byte-identical worker 1/4 JSON (small scan serial).
Seven non-Product real selections (1,172 Rust files, 319 findings, 257,960
JSON bytes) remain byte-identical at workers 4 without AST failures.
No rule/owner/Product change, manual full CI or package-wide tests. D09 stays
open; this is a completed retention slice, not overall resource acceptance.
Main refreshed to `67bb17cfda8e240fd0c94bd3b507f95050bcf8e5`; Doctor,
pinned build/verification inputs and selected owner inputs are unchanged.

### D09: bound expanded compiler finding evidence — 2026-12-24

Input main `a05051a2f4d30b9619d34bc3fdc6da0c8a3848f6`. The Cargo
capture's retained observation budget pays for code, source span text and
record slots, not the repeated selected report path or the rendered lint
message/fix in each final finding. The prior 128 MiB completed-report
budget is too late to prevent this per-version amplification. Reproduce
with a selected 225,000-byte Rust comment-only source, 45,000 unique
synthetic Clippy observations and a 2,961-byte relative path. The
144,697,831-byte line-delimited capture fits the individual record and
retained observation limits. This is a bounded-import stress fixture,
not a claim that Clippy emits these observations for comments.

Introduce an independent 32 MiB per-source budget on expanded compiler
findings, before cloning the full path, source content, lint message,
fix and code. Use the same accounted payload function used by native and
completed-report admission. Only unique report identities (line, column,
compiler code) are charged, and only after exact source-span validation.
After exhaustion, continue validating additional span identities without
materializing another finding; a stale conflicting span still takes
precedence over the budget failure. Otherwise return operational exit 2
before stdout or any report write, independent of report filtering or
summary mode. Neither the source-verification observation budget nor the
native materialization budget is changed.

One-run locked Debug stress replay (virtual address-space cap, wait4
peak RSS in KiB, single worker):

| Address-space cap | Baseline exit / peak | Candidate exit / peak |
| --- | ---: | ---: |
| 192 MiB | abort / 188,860 | 2 / 67,136 |
| 384 MiB | 2 aggregate budget / 212,944 | 2 import expansion / 67,268 |

The exact-limit unit covers repeated path/code cost, duplicate span
identities and stale evidence after budget exhaustion; the Linux CLI
fixture covers an expanded budget violation with all destinations still
untouched. Two compiler units and seven targeted Cargo-diagnostics CLI
tests passed. The strict three-file delta has zero new findings, zero
baseline matches or parse failures and byte-identical worker 1/4 JSON.
The seven previous non-Product selections still produce identical
reports (1,172 files, 319 findings, 257,960 JSON bytes). Locked Doctor
Clippy all-targets with warnings denied passed.

High worker-count active allocation remains open. Under the previous
384 MiB cap, constraining the test process's glibc arenas externally
(`MALLOC_ARENA_MAX=2`, not a production requirement) allowed clean
input at 32 requested workers and the 21-file stress replay at eight,
but the stress replay still aborted at 16/32. A trial quadratic
line-length admission weight controlled the stress case at 16/32 with
the external arena setting, but regressed the existing four-worker
default-allocator replay. Reject that change rather than trading one
failure for another. No new diagnostic ID, dependency, owner or Product
scan/change, manual full CI, or full package/workspace test. D09 remains
open; this slice bounds a distinct compiler evidence expansion path.

### D09: close ancestor directory descriptors during discovery — 2026-12-24

Input main `4defbe83f0287766d0f45242342957b8d25953bf`. The shared
filesystem selector recursively called itself while iterating each
ancestor's `ReadDir`. A valid selection only 128 directories deep
therefore exhausted the process open-file limit before either hygiene
or hotspots could read its Rust sources. Reproduce with two Rust files
(one deep and one at the root), excluded child directories and an
ancestor directory symlink. Both commands returned operational exit 2
with `Too many open files` at 32 and 64 available descriptors; both
succeeded at 1,024. This is a discovery/resource defect independent of
the earlier per-source, compiler and completed-report budgets.

Replace recursive descent with a depth-first pending path worklist.
Enumerate one directory at a time; no ancestor `ReadDir`, `DirEntry`
or recursive stack frame remains while opening the next directory.
Preserve explicit file selection and skip descendant symlinks and
`target`, `node_modules`, `.git` directories exactly as before.
The shared target set still sorts and deduplicates all paths. Propagate
directory enumeration and entry metadata errors with path context; no
partial selection is emitted. Git index/diff selection remains separate
and unchanged. The worklist is not a bound on the number or total bytes
of selected/pending paths, nor on all process file descriptors.

With the same fixtures and caps (32, 64, 1,024), the locked Debug
candidate returns exit 0 for both commands, with JSON byte-identical to
the baseline at 1,024. The Linux CLI regression exercises a 128-deep
selection with a limit of 32 descriptors, a sibling branch, excluded
directories, symlink cycle and file alias, explicit file selection, and
complete hygiene/hotspots report parity against the uncapped invocation.
The new regression, seven hotspots controls, and two crate-selection
controls passed (ten focused tests). Locked warnings-denied Doctor
Clippy all-targets, formatting, strict delta and remediation/architecture
checks passed. The two-file strict delta returned zero new findings,
three baseline matches, zero parse failures and identical 1/4-worker JSON.
Seven previous non-Product selections give identical reports at both
entry points: 1,172 scanned/ranked files, 319 hygiene findings and
257,960/165,150 hygiene/hotspots JSON bytes respectively.

No new rule, dependency or owner/Product scan/change, full package or
workspace test, or manual full CI dispatch. D09 stays open: high worker
active allocation and total discovery/report input bounds remain
separate resource questions; the directory-depth descriptor defect is
resolved.

### D09: bound retained manifest dependency context — 2026-12-24

Input main `a09dbe3ffbc8582cd2ee33c62bb7ace520925fcb`. The previous
1 MiB manifest input bound limits individual files but not the
normalised dev-only dependency sets or missing ancestor paths retained
throughout one source selection. Reproduce with 120 clean Rust files
in separate directories, each with an admitted 984,019-byte synthetic
manifest containing 4,800 long, unique dependency keys. Identical
manifest contents are deliberately reused across the directories; the
Rust inputs themselves are only 14 bytes each. The baseline aborts at
a 128 MiB process address-space cap before source analysis; it succeeds
at 384 MiB while retaining the expanded context. This is a metadata
retention defect, not a new owner code finding.

Introduce a shared 32 MiB accounted manifest-context budget for current
and baseline snapshots. Charge retained manifest map record slots, paths,
normalized dependency-name slots and bytes after bounded per-manifest
parsing, before retaining the context. Charge each absent lookup path
and record slot once while its snapshot's negative cache is live; release
that cache before loading the other snapshot. Positive contexts remain
charged across both loads because both are needed for baseline comparison.
A budget violation returns operational exit 2 before workers or any
report destination is opened, rather than guessing a dev-only context or
truncating its dependency set. Finish the lazy Git reader on both
successful and failed loads; preserve the primary error and report any
cleanup failure. This limits accounted cached metadata, not the transient
TOML parser, Git selection, allocator capacity, or total process memory.

Same-input locked Debug single-worker replay (virtual address-space cap,
wait4 peak RSS in KiB):

| Address-space cap | Baseline exit / peak | Candidate exit / peak |
| --- | ---: | ---: |
| 128 MiB | abort / 118,136 | 2 / 50,112 |
| 384 MiB | 0 / 164,492 | 2 / 50,052 |

The candidate reports the same manifest-context budget exhaustion at
`crate_031/Cargo.toml` under both caps, with no partial stdout. The unit
test exercises exact combined snapshot accounting, duplicate context
lookup and release of missing-path reservations, including negative-cache
exhaustion. A CLI fixture admits 18 current contexts alone, rejects
combined current and baseline contexts without altering report files,
and rejects the staged-only expanded context. One unit and 15 targeted
manifest-related CLI tests passed, including malformed and oversized
manifests, staged context, manifest-only scope changes, rename and nested
boundaries. Locked warnings-denied Doctor Clippy, formatting and
remediation/architecture checks passed. The strict two-file delta reports
three baseline matches, no new findings or parse failures, identical
worker 1/4 JSON. Seven previous non-Product selections preserve all
1,172 files, 319 findings and 257,960 report bytes. No new diagnostic ID,
dependency, owner/Product edits or scans, manual full CI dispatch, or
full package/workspace tests. D09 remains open for active high-worker
costs and other total selection/metadata input bounds.

### D09: bounded Git metadata command capture — 2026-12-24

Input main `39102818e4d4b0efffa5694b0990293e02a07057`. Non-batch
Git queries used `Command::output()` and held complete, unbounded stdout
and stderr before applying Rust path selection. Reproduce with a real
Git index containing 45,000 long index-only non-Rust paths (one shared
blob and no working-tree copies). The staged raw metadata stream is
115,785,000 bytes; the previous Doctor successfully returned an empty
Rust selection at a 384 MiB virtual address-space limit despite
collecting all metadata. At a 128 MiB limit Git itself ran out of memory
loading the index, before Doctor could receive the selection. No owner
code finding is implied by either stress result.

Replace unbounded capture for the shared non-batch Git command entry
point with independently admitted 32 MiB stdout and 1 MiB stderr.
Retain byte-exact output (including native path bytes and NUL records)
up to the limit, including exact-limit EOF. Drain both pipes concurrently
with bounded buffers and a two-result channel; a failure on either stream
terminates and reaps the child before joining the readers. Preserve
primary errors, including a cleanup failure if present, and reject the
entire command response rather than interpreting a truncated prefix.
The root probe distinguishes a capture/operational failure from the
existing non-Git fallback; missing executable and ordinary nonzero Git
status still permit standalone filesystem selection. Framed batch blob
reads retain their existing independent admission and cleanup contracts.

Final same-input locked Debug replay at the 384 MiB cap: baseline exit
0, sampled Doctor-only /proc VmHWM 121,736 KiB; candidate exit 2 (explicit
stdout budget error), sampled Doctor-only VmHWM 40,280 KiB, no report
stdout. Git child memory remains separate: the earlier wait4 maximum
including child cost was 346,752 KiB for both, and the 128 MiB case still
returns Git's existing out-of-memory error. These are per-command
capture guards, not a limit on total Git selection, aggregate expanded
path/record structures, the Git process's own memory or execution time.
A previous high-worker stress control at 384 MiB still returned the
same aggregate-retention exit 2 at one/four workers on 21 finding-heavy
files; clean input still returned exit 0 at those counts.

Two new discovery units verify exact binary-stream boundaries, admitted
large output on both pipes, termination/reaping on either overflow, and
four existing discovery controls pass. Two new Linux CLI regressions
exercise actual oversized index metadata and root-probe stderr overflow,
with report destinations unchanged. Six discovery units, 13 focused
Git CLI tests and the changed/diff selector control passed (20 focused
tests). Locked warnings-denied Doctor Clippy, formatting, strict delta
and remediation/architecture checks passed. The strict three-file delta
has six existing baseline matches, zero new findings or parse failures
and identical worker 1/4 JSON. Seven previous non-Product real
selections preserve 1,172 files, 319 findings and 257,960 JSON bytes.
No new rule, dependency, owner/Product scan/change, manual full CI
dispatch, or full package/workspace test. D09 remains open on aggregate
selection and high-worker resource costs.

Main advanced to `9a0cda3c5f89f9bbeed88f28de17553c58596332` during
integration, changing only Page Builder resource-limit code/documentation.
Preserve that change and refresh the affected selection: 138 files,
56 findings, 48,431 JSON bytes, identical baseline/candidate reports
without AST failures. Doctor, pinned build and verification inputs
are unchanged; strict three-file delta against the refreshed parent
still has six baseline matches, no new findings/failures and identical
1/4-worker JSON.

### D09: remove staged ancestor-path amplification — 2026-12-24

Input main `49b66943fd3b4378ed44075e34586c8d776b9443`. The per-command
Git capture limit did not bound the ancestor-manifest path set constructed
by staged discovery. For every selected source, the selector cloned every
ancestor plus `Cargo.toml`, even when no manifest existed. One path of
depth d could retain quadratic path bytes; a subsequent snapshot-context
loader independently cached missing ancestor paths despite having the
complete immutable manifest map. Reproduce with 120 actual index-only
Rust paths, each in a distinct branch with 1,000 nested one-character
directory components, one shared clean source blob and no manifests.
Git's staged raw response is only 254,400 bytes; the baseline aborts
at 96/128 MiB virtual address-space limits, and even at 384 MiB returns
the manifest-context budget error without scanning the valid selection.

Use component-wise sorted borrowed target paths to query strict descendants
of directories of actual staged manifest records. A binary partition
lookup finds the first possible descendant; path-component prefix checking
prevents selecting a similarly named sibling. This retains linear borrowed
target slots and actual manifest records, rather than copied speculative
ancestor paths. Immutable staged/baseline manifest maps already establish
absence via lookup, so omit their redundant negative cache; an empty map
immediately establishes empty context. Keep the working-tree negative
cache and shared accounted positive-context admission, nearest-manifest
boundaries, source ordering, Git errors and exact blob identity unchanged.

Same-input locked Debug single-worker replay (process virtual address-space
cap, wait4 peak RSS KiB):

| Cap | Baseline exit / peak | Candidate exit / peak |
| --- | ---: | ---: |
| 96 MiB | abort / 86,276 | 0 / 55,860 |
| 128 MiB | abort / 119,304 | 0 / 55,976 |
| 384 MiB | 2 / 279,892 | 0 / 16,356 |

The candidate scans all 120 files with zero findings/failures under all
three caps. With actual root and nearer nested manifests the candidate
also succeeds (peak 64,892 KiB at 96 MiB); a separate Linux CLI fixture
uses a dev-only root dependency and a normal dependency in one nested
manifest, preserving exactly 119 findings and the shielded branch after
scanning all 120 staged sources. Two focused units cover component-prefix
and strict-descendant boundaries, and exact positive-only snapshot
budget including empty-map admission. Sixteen manifest-related CLI
tests including deep staged coverage and existing malformed, rename,
baseline, and nested boundary controls passed (18 focused tests total).
Locked warnings-denied Doctor Clippy, formatting and remediation/
architecture checks pass. Strict three-file delta has six baseline
matches, zero new findings or parse failures and identical 1/4-worker
JSON. Seven previous non-Product selections preserve all 1,172 files,
319 findings and 257,960 report bytes. No new dependency, rule, owner
or Product scan/change, full package/workspace tests or manual full
CI. D09 remains open for other aggregate path/metadata storage and
high-worker allocation; this removes a measured expansion rather than
adding an arbitrary depth cap.

### D09: borrow working-tree negative manifest keys — 2026-12-24

Input main `a87eaa72b8797a2531232f05762c4cc6d49ffe2e`. The earlier
staged/baseline fix removes speculative ancestor path copies for immutable
Git snapshots. Working-tree discovery still needs an absence cache to
avoid checking the filesystem repeatedly, but each entry owned a newly
constructed path to a nonexistent Cargo.toml. Reproduce with 100 clean
working-tree Rust files in separate branches, each 256 directories deep
(12-character directory components, path length approximately 3,340
bytes). No manifests exist and each source is only 14 bytes. The baseline
rejects this valid selection at the 32 MiB manifest-context cache budget
without scanning sources.

Retain borrowed directory slices from the already-owned selected target
paths in the working-tree negative cache. The absent manifest is uniquely
identified by its containing directory; positive manifest contexts
continue to use their existing owned manifest path keys. Check known
absence before constructing another path or touching the filesystem.
Charge the borrowed reference slot once per missing directory, not copied
ancestor path bytes; release its reservation on completion of the load.
The shared manifest budget, positive dependency-set accounting, immutable
Git snapshot semantics, nearest-manifest boundary and errors remain
unchanged. This removes quadratic cloned path bytes without dropping the
cache or imposing an arbitrary depth limit. It does not bound the
number of selected input paths, the work of checking distinct ancestors,
or allocator capacity.

Same-input locked Debug one-worker replay (virtual address-space cap,
wait4 peak RSS KiB):

| Cap | Baseline exit / peak | Candidate exit / peak |
| --- | ---: | ---: |
| 128 MiB | 2 / 74,288 | 0 / 31,788 |
| 384 MiB | 2 / 74,152 | 0 / 17,112 |

The candidate scans all 100 files with zero findings or parse failures
under both caps. The Linux CLI regression uses the same depth/branch
shape and then introduces a real root dev-only dependency context plus
one nearest nested manifest with a production dependency; the resulting
99 findings are retained with the shielded branch omitted. The unit
covers exact borrowed slot accounting and duplicate lookups, positive
context sharing across snapshots, negative-cache release, and exact
snapshot admission. One focused unit and 17 manifest-related CLI tests
passed, including staged, baseline, malformed, oversized and nested
controls. Locked warnings-denied Doctor Clippy, formatting and
remediation/architecture checks passed. The strict two-file delta has
three baseline matches, zero new findings or parse failures and
identical 1/4-worker JSON. Seven previous non-Product selections still
preserve all 1,172 files, 319 findings and 257,960 JSON bytes. No new
rule, dependency, owner/Product scan/change, full package/workspace tests
or manual full CI dispatch. D09 remains open for aggregate selection
storage and high-worker active allocation costs.

### D09: bound filesystem selection retention — 2026-12-24

Input main `0e0de3033471bff7dbe75be2a996c1997735334d`. Source and
completed-report budgets run after filesystem discovery. A wide
selection of tiny or empty Rust files below a long shared directory
prefix could consume memory retaining path text before any source
admission. Reproduce with 15,000 empty Rust files below one directory
of roughly 3,250 bytes. The old hotspots entry point attempts to retain
all selected paths and aborts at a 64 MiB virtual address-space cap;
at larger limits it completes. This is a selection/resource defect,
not an owner code finding.

Introduce shared 32 MiB filesystem selection accounting across explicit
paths, default/module, multi-crate and workspace roots. Charge each
unique selected path and target record slot before retaining it; also
charge pending/current directory path bytes and slots until enumeration
finishes. Release directory reservations after enumeration, preserve
deduplication, sorted output, descendant exclusions and the prior
single-directory descriptor contract. A rejected admission exits 2
before source reading or opening any report destination, with no
partial selection. The accounted payload model does not bound exact
allocator overhead, temporary conversion, Git selection/metadata or
process RSS.

Same-input locked Debug hotspots replay (virtual address-space cap and
wait4 peak RSS KiB):

| Cap | Baseline exit / peak | Candidate exit / peak |
| --- | ---: | ---: |
| 64 MiB | abort / 53,804 | 2 / 41,144 |
| 96 MiB | 0 / 57,444 | 2 / 41,276 |
| 128 MiB | 0 / 57,432 | 2 / 41,040 |
| 384 MiB | 0 / 57,432 | 2 / 40,984 |

The candidate consistently rejects the over-limit selection with an
explicit budget error and no stdout, even for summary/ranking modes.
A Linux CLI regression uses 5,400 files each under two roots: one root
alone fits and ranks successfully, while the combined workspace
selection rejects on both hygiene and hotspots with existing report
destinations untouched. A unit test covers exact-limit admission,
pending-directory accounting and release, deduplication, and multiple
roots sharing one budget. Those two new tests, seven hotspots controls,
deep-directory descriptor control and two crate-selection controls
passed (12 targeted tests). Locked warnings-denied Doctor Clippy,
formatting, remediation/architecture checks and strict delta pass.
Three changed Rust files, six baseline matches, zero new findings or
parse failures, identical 1/4-worker JSON. Seven earlier non-Product
selections preserve 1,172 scanned/ranked files, 319 hygiene findings,
and 257,960/165,150 hygiene/hotspots JSON bytes. No new dependency, rule,
owner/Product scan/change, manual full CI or full package/workspace
tests. D09 remains open for aggregate Git selection and high-worker
active costs.

### D09: bound combined working-tree Git selection — 2026-12-24

Input main `798076858abc98a733f61a5354352a9888e5dfd7`. The previous
32 MiB per-command Git capture budget did not bound combined working
selection. Hotspots concatenated tracked and untracked byte streams
before decoding; hygiene retained unique paths and baseline pairs
without aggregate admission. Reproduce on a local Git worktree with
8,000 modified tracked and 8,000 untracked small Rust files under a long
shared directory prefix: tracked name-only output 17,848,000 bytes and
untracked output 17,864,000 bytes. Disable Git index preload and use
one index thread in this fixture to isolate Doctor-side allocation
from Git's threaded lstat resource requirements. The individual
responses fit, but the old hotspots command aborts under 96/128 MiB.

Reuse the filesystem path-set accounting with a separately instantiated
32 MiB Git working-selection budget and distinct error label. Charge
unique selected targets once; both working selectors process separate
Git responses, releasing the first raw capture before the second.
Hygiene also charges changed manifest paths and owned current/base
path-pair slots and bytes before retaining them; keep their charge
through baseline mapping and charge additional selected targets and
baseline pairs during manifest expansion. Preserve sorting, dedup,
rename association, the untracked/removed-index control and stage
ownership. Reject exhaustion before any source scan or report output.
This is not yet a bound on all expanded baseline tree/maps, staged
index metadata, or total RSS. Prior Git capture and filesystem
selection admission remain independent.

Same-input locked Debug hotspots stress replay (virtual address-space
limit and wait4 peak KiB):

| Cap | Baseline exit / peak | Candidate exit / peak |
| --- | ---: | ---: |
| 96 MiB | abort / 57,600 | 2 / 58,276 |
| 128 MiB | abort / 57,600 | 2 / 58,488 |
| 384 MiB | 0 / 79,240 | 2 / 58,496 |

Candidate emits the same explicit Git selection error and no partial
stdout at each cap. A Linux CLI regression proves that the tracked-only
ranking is admitted, combined tracked/untracked selection fails closed
in both hygiene and hotspots, and the tracked-only baseline pair
expansion also rejects without changing requested report files.
Two new focused tests (unit exact deduplicated accounting and actual
Git CLI stress), changed/diff selector control, 17 manifest related CLI
controls and filesystem selection unit pass (21 focused tests).
Locked warnings-denied Doctor Clippy passed. Seven non-Product
selections on the input main produce byte-identical 1,172/319 reports
and 257,960 JSON bytes with zero AST failures. Three modified Rust
files: strict comparison has six old matches, no new findings or
parse failures and identical requested 1/4-worker JSON.

Verification boundary: current workspace Cargo loading fails on
duplicate identical `tokio` dependency keys in `rustok-forum` and
`rustok-navigation` manifests. An isolated local omission of one
duplicate exposes the next; restore the unmodified owner manifest and
do not include owner changes. Build and test both Doctor revisions
in a separate valid pinned workspace at `448e6101938a2ce71f2127746c8ffa9d68929212`,
with the exact same Doctor inputs and relevant dependency versions
(the intervening workspace/lock changes add only other owner
members/dependencies). The candidate Doctor and tests are copied
there for scoped verification; no main-wide package run or claim is
made. Main refreshed to `540b974a67a5ee86ad3fb6871121e789890229a9`;
retained unrelated Modules and Installer changes. Replayed both changed
owner selections, preserving 435/102 and 12/1 findings respectively,
and strict delta against the refreshed main. Diff/style/docs checks
on main and remediation/architecture checks in the valid isolated
workspace are separate evidence; the exact main Cargo verification
remains blocked by the unrelated manifests. No new rule, dependency,
owner/Product scan/change or manual full CI. D09 remains open for
expanded baseline/staged metadata and high-worker allocation.

### D09: bound staged index selection and manifest expansion — 2026-12-24

Input main `afb32556ccd1513ed0903ff11bc146c0dcbf5f03`. The earlier
per-command Git capture cap and working-tree selection budgets did not
bound staged target retention. The staged raw diff materialized a record
vector, then retained each source path twice as a sorted map key and target.
Manifest expansion further retained candidates before learning which nested
manifest boundaries shielded them. Reproduce with 8,000 index-only Rust
files below a 2,213-byte shared prefix. The raw staged diff is 18,616,000
bytes, and the index listing is 18,224,000 bytes: both individual streams
fit the established 32 MiB capture cap.

Refactor the selection budget accounting into a shared payload/slot
budget. Staged map keys become the final target paths; positional metadata
is consumed without a record vector, and the raw diff is dropped before
index expansion. Charge unique current target slots/paths/blob IDs,
affected directories and actual manifest boundaries before retaining
them. Read the staged index once, enumerate manifest boundaries before
source admission and admit only unshielded targets in the second pass.
Charge staged manifest lookup's live target vector, borrowed sort slots
and map key/target/blob records independently. Keep the 32 MiB selection
limit, distinct operational failure messages, Git blob/metadata limits,
existing mode/stage rejection, ordering and staged versus working-tree
ownership. UTF-8 metadata errors retain Git index context.

Same-input locked Debug hotspots replay; virtual address-space caps:

| Cap | Baseline exit / observed peak KiB | Candidate exit / observed peak KiB |
| --- | ---: | ---: |
| 64 MiB | abort / 57,472 | abort / 57,472 |
| 72 MiB | abort / 57,472 | 0 / 57,472 |
| 80 MiB | abort / 57,472 | 0 / 57,472 |
| 96 MiB | 0 / 63,404 | 0 / 57,472 |
| 128 MiB | 0 / 63,380 | 0 / 57,472 |
| 384 MiB | 0 / 63,780 | 0 / 57,472 |

Successful reports are byte-identical (2,452 JSON bytes); observed peak
RSS has a common measurement floor, not a universal allocation claim.
The 64 MiB cap still aborts and is not a supported process-memory limit.
A Linux CLI fixture also expands to 14,600 indexed Rust files under a
nested manifest. The shielded root-manifest change scans zero sources;
removing the nested manifest rejects the expanded selection with exit 2
before report writes, leaving the existing CSV unchanged. Manifest-only
hotspots still selects zero Rust files. Exact-slot unit tests prove
pre-insertion failure, deduplicated boundaries and manifest-map charging.

The two new focused tests, seven staged/working Git selector controls
and two shared-path budget controls passed, as did locked warnings-denied
Doctor Clippy. The final candidate replay at 72 and 96 MiB retained exact
JSON. Formatting, documentation governance, remediation/architecture
checks (Cargo verified separately) and strict delta against input main
passed: three Rust files, three matching baseline findings, zero new
findings/AST failures, byte-identical requested 1/4-worker JSON.
No new rule, external tool, owner/Product scan, dependency
or full package/workspace test execution. This slice does not yet bound
expanded comparison-tree maps or high-worker aggregate active memory.
Continue D09 with that specific residual, not general-purpose analysis.

### D09: bound expanded Git baseline selection — 2026-12-24

Input main `cad05867e34919479c178862bd0d5a8c983bf918`. Any changed
Cargo.toml previously forced a full baseline tree listing before the
dependency-context comparison. Even a root version-only edit failed
with exit 2 and no report on 15,000 Rust files below a long shared path:
34,217,342-byte tree output exceeded the 32 MiB capture limit, although
the exact changed manifest response was 64 bytes.

Use the existing bounded exact pathspec for changed manifests as well as
old source paths/ancestors. Compare the old/current dev-only context
before deciding whether a broad listing is required. If expansion is
needed, release the narrow capture and its accounted manifest entries
before the full query. Retain actual manifests, explicitly requested old
source blobs and unshielded affected targets only; no full map duplicates
every Rust path as both key and target. Borrow the requested old paths and
nested boundaries; charge their slots, map/target/blob bytes and affected
directories against the shared 32 MiB working selection budget. Move old
blobs to previous targets in original pair order, preserving the
rename/reintroduced-path case. Keep the existing raw capture and exact
pathspec limits, git mode/symlink checks and malformed manifest policy.
A necessary wider response can still exceed the existing raw capture
limit; this is bounded admission, not a guarantee for unlimited trees.

The 15,000-file version-only fixture now returns exit 0, a 164-byte JSON
report with zero scanned files (old: exit 2/no stdout). An 8,000-file
real working tree with an unchanged nested manifest and a changed root
dev dependency produces 18,250,342 raw tree bytes. Both binaries on
successful runs emit byte-identical 341-byte strict baseline JSON:

| Virtual cap | Baseline exit / observed peak KiB | Candidate exit / observed peak KiB |
| --- | ---: | ---: |
| 64 MiB | abort / 39,220 | 0 / 38,168 |
| 72 MiB | abort / 47,132 | 0 / 38,168 |
| 80 MiB | abort / 55,456 | 0 / 38,168 |
| 96 MiB | 0 / 62,384 | 0 / 38,168 |
| 128 MiB | 0 / 62,388 | 0 / 38,168 |
| 384 MiB | 0 / 62,632 | 0 / 38,168 |

The measured peak is about 39% smaller at the 384 MiB cap for this
shielded workload, not a general hard process-memory bound. A real Git
CLI regression proves version-only admission, nested shielding, explicit
aggregate budget rejection on removing that boundary without writing
partial reports, and unchanged manifest-only hotspots behavior. An
exact-slot unit test covers retained manifests, release and narrow
path filtering. Both new tests and 13 targeted regression controls passed
(rename, removed/reintroduced sources, nested/replaced directories,
changed/diff selection, baseline/report parity, staged and prior budgets,
bounded pathspecs). Locked Doctor Clippy with warnings denied,
formatting, remediation/architecture checks, documentation and strict
delta passed: three Rust files, two matching old findings, zero new
findings or AST failures, identical requested 1/4-worker JSON.

No new rule/dependency, owner/Product scan/change, package-wide or
workspace-wide test run. D09 still requires measuring and bounding the
aggregate active source/worker cost and final acceptance; do not
generalize this selection budget into an RSS guarantee.

### D09: bound read/wait source payload and measured worker ceiling — 2026-12-24

Input main `d071ec83c8873fd526bed8607232b59c4fb2084e`. The existing
512 KiB active lexical/AST weight is acquired only after reading a Rust
source, so the previous 32-worker ceiling could leave 32 independently
admitted 2 MiB buffers waiting outside that budget. The heavy lane confines
AST allocations but does not control read buffers or every thread-local
allocator/cache.

Reuse the admission mutex/condition-variable mechanism for an independent
read-buffer budget of four maximum bounded read envelopes (4 ×
(2 MiB + one byte for detecting growth)). Reserve before opening a file
or reading a Git blob, shrink to admitted source bytes with the existing
16 KiB floor, and keep that reservation until the baseline buffer is
discarded or the current source is discarded/handed to retained report
accounting. Never hold a baseline source reservation during the current
version's read. The active lexical/AST weights and single heavy lane are
unchanged. An early skip/error or worker unwind releases by RAII, and no
new diagnostic, input rejection or external dependency is added.

Measured pinned locked release experiments on the same cloud machine:
32 synthetic 1.5 MiB files (one short include finding each) plus eight
small files; 24 copies of the actual Doctor rust-pattern source (248,381
bytes) padded by a comment to 1.5 MiB plus twenty small files; and the
Doctor's own source tree. Initial paired 1/4/8/16/32-worker runs retained
byte-identical reports. The intermediate independently buffered
implementation with the old 32-worker cap reduced the modeled waiting
payload but did **not** reduce all actual RSS. In particular:

| Fixture | Previous 32 peak KiB | Intermediate 32 peak KiB | Intermediate 8 peak KiB | Intermediate 4 peak KiB |
| --- | ---: | ---: | ---: | ---: |
| Synthetic | 73,576 | 108,344 | 78,844 | 70,676 |
| Skewed actual source | 79,616 | 105,796 | 87,472 | 76,420 |
| Ordinary Doctor source | 119,368 | 125,312 | 76,312 | 59,916 |

Intermediate 16-worker peaks were 94,024/99,948/92,400 KiB. The ordinary
source wall observations at 4/8/16/32 were 0.251/0.202/0.254/0.381 s;
the skewed case 2.243/2.645/2.513/2.600 s. These are individual
measurements, not a universal speed/RSS prediction. Eight workers had a
small ordinary-workload wall-time gain at extra retained memory, while
four beat higher counts on the measured heavy input. Adopt a conservative
four-worker ceiling for the current quality implementation: `--threads`
remains an upper bound, and the separate buffer-payload budget is an
invariant independent of the ceiling. Do not claim the first intermediate
change improved RSS, or extrapolate this machine's throughput to all
platforms. Revisit the ceiling using evidence on substantially different
real workloads rather than silently increasing it.

Final exact candidate replay, same pinned release build profile and
same paired inputs (the Doctor-source input includes this slice, so
compare within this final pair). Both binaries requested 32; effective
worker counts are old up to 32 and new four:

| Fixture | Old wall s / peak KiB | Final wall s / peak KiB |
| --- | ---: | ---: |
| Synthetic | 1.426 / 73,568 | 0.981 / 70,792 |
| Skewed actual source | 2.495 / 80,512 | 3.591 / 76,504 |
| Ordinary Doctor source | 0.705 / 111,956 | 0.239 / 59,008 |

The final 1/4/32-request reports match the baseline byte-for-byte
(16,180/17,428/9,509 JSON bytes respectively, not finding counts).
At 4 explicitly requested workers the final skew wall observation
was 2.915 s, so its wall cost is variable and there is a real
memory/latency tradeoff; no universal acceleration is claimed.
At 32 requested on the ordinary Doctor corpus peak RSS was about
47% lower on this paired run. This is a per-process RSS observation,
not a bound on child Git processes, thread stacks or allocator
overhead.

The new source-buffer reservation unit test verifies blocking before a
fifth full reservation, shrinking, floor accounting, refusal to grow
and RAII release. The worker-cap, active-weight/cleanup, high-request
staged/changed-baseline parity, earliest target-error order, skew,
oversized Git recovery and baseline/report/patch-order controls passed
(9 targeted tests total). Locked warnings-denied Doctor Clippy,
formatting, remediation/architecture checks and documentation passed.
Strict delta of two Rust files at 1/32 requested workers matches:
three baseline findings, zero new findings and zero AST failures.
No new rule, dependency, owner/Product edit or full package/workspace
tests. D09 remains open for measured transient baseline/current finding
evidence and Git-reader/allocator costs, broader real-corpus release
acceptance and any resulting concrete defects. The payload invariants
are deliberately not an RSS guarantee.

### D09: compact baseline identities before current scans — 2026-12-24

Input main `a061d489165db2e9bcb456d597b416423643d9b9`. The per-version
native limit caps accounted finding evidence at 32 MiB, but the worker
previously kept all baseline report records alive while materializing
the current version; only then did it build borrowed multiset counts.
This is unnecessary retention even for a completely canceled report.
Consume scoped baseline findings into the same exact multiset before
reading the current version. Move the owned strings used for equality,
share duplicate source/cause keys, retain the existing lexical guard
normalization and include invocation identity, and discard file, line,
fix and other report-only evidence. Current findings are unchanged.
Scope selection, multiplicity, post-match filters, earliest failure
selection, per-version limits and aggregate report admission are
unchanged. No hash-based approximation or new dynamic global rejection
is introduced. The map is not a separate RSS quota. Compiler diagnostics
cannot be paired with `--only-new`; the existing independent import
and expansion limits remain in force.

Paired locked release replay on the cloud computer, 1/4 workers and the
same exact Git inputs in each pair. Each synthetic fixture contains 24
changed files (parallel threshold exceeded), baseline and current differ
only in an added blank line. Repeated include has 1,150 invocations on
one line per file; distinct include has 900 unique invocations on one
line; ordinary distinct lines have 3,000 unwrap observations per file.
The actual Doctor-source corpus has 48 changed Rust files. Peak RSS is
the Doctor process only, not child Git/total host memory.

| Fixture | Existing matches | Old 1 / 4 peak KiB | New 1 / 4 peak KiB | Old / new 4 wall s |
| --- | ---: | ---: | ---: | ---: |
| Repeated include | 27,600 | 85,604 / 262,832 | 57,592 / 149,996 | 0.254 / 0.282 |
| Distinct include | 21,600 | 69,504 / 210,348 | 47,940 / 123,640 | 0.198 / 0.191 |
| Distinct source lines | 72,000 | 23,704 / 48,164 | 24,064 / 49,860 | 0.505 / 0.487 |
| Actual Doctor source | 18 | 31,960 / 64,352 | 31,800 / 62,924 | 0.413 / 0.429 |

All four report pairs and 1/4 worker comparisons are byte-identical,
zero new findings and zero parse failures. The repeated and distinct
include peak reductions at four workers are about 43% and 41%; the
distinct-source-line control instead has a small RSS increase (~3.5%),
so this is not universal memory improvement. Timings are individual
observations. The new unit test inspects the compact distinct baseline
key counts and verifies exact multiplicity when surrounding source,
path and position differ. Eight targeted CLI controls cover canceled
aggregate findings, native rejection in staged/baseline, shifted and
added occurrences, exact include identity, distinct manifest causes,
guard normalization, parallel filters/patch and contract-review
scope. Locked Doctor warnings-denied Clippy (all targets, no dependencies),
format, remediation/architecture gate and documentation verification passed.
Strict delta against input main (one changed Rust file) matches at 1/4
requested workers: three existing, zero new and zero parse failures.
Graph index unavailable; manually traced the only baseline matcher
call site in the private scan pipeline and reviewed the full diff.
No new diagnostic, dependency, owner change or full package/workspace
tests. D09 remains open for Git reader/allocator costs and final
real-corpus acceptance.

### D09: tune per-child Git delta-base cache — 2026-12-24

Input main `559972c3dd4a138b01531c15796b420e4b4b4ddd`. The preceding
measurements excluded Git children. A worker's persistent `cat-file
--batch` process also retains the Git pack delta-base cache (the normal
default is 96 MiB), independently of source-buffer, active AST and
report budgets. On a packed comparison it can retain substantial
memory even when every finding cancels. Set Git's
`core.deltaBaseCacheLimit=8m` for each batch invocation only. This
also applies to the same reader used by manifest admission and
streaming hotspots. No repository/global config is changed, no
additional Git source queries are introduced, and the existing frame
validation, rejected-frame stop/reap, lazy reuse and error ordering
remain unchanged. Git's active object reconstruction, mapped pack
windows, allocator and other metadata command costs are not constrained
by this cache setting; do not treat it as a child RSS quota.

Measured Git 2.56.1 on the same cloud machine, pinned locked release
binaries. A synthetic packed comparison has 80 independent 1.3 MiB
comment-heavy Rust bases and their changed versions, a 58.48 MiB pack
with 80 delta blobs. A second has 48 files from four related base
groups, 5.86 MiB pack with 88 delta blobs. The actual Doctor source
comparison has 48 changed Rust files, a 407.98 KiB pack and 49 delta
blobs. Initial command-environment experiments on the unchanged binary
at four workers tested default, 8 MiB and 1 MiB settings. Independent
group batch peak sums were 183,144 / 112,492 / 85,808 KiB; the related
group sums were 129,632 / 72,480 / 44,768 KiB. Choose 8 MiB as a
conservative multiple of the admitted 2 MiB Rust version size, permitting
reuse of large bases rather than potentially evicting each such base.
The 1 MiB experiment used less memory, but no universal throughput
conclusion is justified. This is a command-local tuning decision,
not an additional per-source rejection or a regression threshold.

Final exact candidate paired replay: sample the parent and live
`cat-file --batch` children approximately every 10 ms. Sum their
RSS at each sample; this may double-count shared mappings, excludes
short-lived metadata children, is not PSS and may miss between-sample
peaks. Batch peak sum and combined peak are sampled separately.

| Fixture | Workers | Old / new batch RSS sum KiB | Old / new combined RSS KiB | Old / new wall s |
| --- | ---: | ---: | ---: | ---: |
| Independent packed groups | 1 | 161,720 / 72,344 | 400,416 / 311,048 | 4.117 / 3.662 |
| Independent packed groups | 4 | 183,596 / 113,040 | 424,368 / 353,272 | 2.678 / 2.719 |
| Related packed groups | 1 | 72,360 / 18,460 | 222,292 / 167,096 | 1.834 / 1.910 |
| Related packed groups | 4 | 127,616 / 70,884 | 277,748 / 220,860 | 1.956 / 2.287 |
| Actual Doctor source | 1 | 4,328 / 4,344 | 36,648 / 36,748 | 1.572 / 1.213 |
| Actual Doctor source | 4 | 11,300 / 11,360 | 73,396 / 76,364 | 0.717 / 0.451 |

At four workers the synthetic child sums fell by about 38% and 44%,
and the observed combined sums by 17% and 20%. The related-group
wall time increased in this replay and the actual small pack showed
no meaningful child-memory saving; combined RSS was slightly higher.
All report bytes match old/new and 1/4 workers on all three inputs,
zero new findings/parse failures. These are paired observations, not
a universal memory or throughput guarantee.

The packed-delta integration fixture reads 24 staged and baseline
versions, compares loose versus packed reports at one/four workers
and staged hotspots, verifies actual packed delta objects and confirms
the repository cache config remains unchanged. Seven other targeted
tests pass (batch cleanup/reap/consumer errors, oversized Git recovery,
all snapshot/report parity, streamed hotspots and weighted admission).
Locked Doctor Clippy (all targets, no deps), formatting, scoped
remediation/architecture and documentation verification pass. Strict
delta of two Rust files against input main gives two existing, zero
new and zero parse failures, identical at 1/4 requested workers.
Corrected the crate README's stale former 32-worker description and
documented the buffer and compact baseline bounds. Manually traced all SourceReader
callers (graph index unavailable). No new rule, dependency, owner change
or full package/workspace tests. D09 remains open for real-corpus
final acceptance and any defects revealed there.

### D09: replay original D00 and close delegated Clippy profile gap — 2026-12-24

Input main `81d215e7c25e5e25f818f99af9d8fc3e4c873914`. The original
D00 source `f515659394bbe869b49c595f04a0a37f1c10cf9c` now has an actual
locked release build on the same Linux x86_64 cloud machine and Rust
1.100.1 as the input-main release build. Each binary uses its own
revision's lockfile (not an artificial dependency substitution); the
actual source inputs are identical in every run. The seven historical
non-Product owner selections (Modules, Page Builder, Pages, Blog,
Sandbox, Installer, Docs) now contain **1,176** Rust files as the owners
have evolved. The separate skew fixture uses 12 copies of the actual
Doctor rust-pattern source padded by a comment to about 1.5 MiB, plus
36 tiny clean files. No owner changes or Product scan.

The historical D00 default contains legacy contract-review rules.
Compare its output to current inclusive scope, and separately record
current default quality scope. Sum wall and CPU seconds for each
seven-process real run; peak RSS is the highest individual Doctor
process (excludes Git children). One observation per mode/count,
without concurrent compiler jobs; order alternates between old and
inclusive for two workers. These are measured tradeoffs, not a
throughput guarantee or regression threshold.

| Corpus / scope | Workers | Wall s | CPU s | Peak KiB | Files / findings |
| --- | ---: | ---: | ---: | ---: | ---: |
| Real D00 default | 1 | 5.265 | 5.187 | 40,504 | 1,176 / 487 |
| Real D00 default | 2 | 3.261 | 5.297 | 56,376 | 1,176 / 487 |
| Real D00 default | 4 | 2.511 | 5.689 | 71,772 | 1,176 / 487 |
| Real current inclusive | 1 | 5.068 | 5.007 | 42,096 | 1,176 / 369 |
| Real current inclusive | 2 | 3.507 | 6.499 | 71,804 | 1,176 / 369 |
| Real current inclusive | 4 | 2.077 | 7.063 | 90,680 | 1,176 / 369 |
| Real current quality | 1 | 5.125 | 5.065 | 42,200 | 1,176 / 319 |
| Real current quality | 2 | 2.396 | 4.417 | 71,372 | 1,176 / 319 |
| Real current quality | 4 | 1.527 | 5.207 | 90,464 | 1,176 / 319 |
| Skew D00 default | 1 | 1.028 | 1.014 | 49,184 | 48 / 12 |
| Skew D00 default | 2 | 1.025 | 1.031 | 50,152 | 48 / 12 |
| Skew D00 default | 4 | 1.096 | 1.101 | 51,796 | 48 / 12 |
| Skew current inclusive | 1 | 1.356 | 1.350 | 52,596 | 48 / 12 |
| Skew current inclusive | 2 | 1.055 | 1.068 | 54,020 | 48 / 12 |
| Skew current inclusive | 4 | 0.999 | 1.017 | 56,932 | 48 / 12 |
| Skew current quality | 1 | 1.122 | 1.115 | 52,860 | 48 / 12 |
| Skew current quality | 2 | 1.150 | 1.164 | 54,332 | 48 / 12 |
| Skew current quality | 4 | 1.037 | 1.039 | 57,148 | 48 / 12 |

Every process exits 0, every report has zero AST failures, and within
each mode the report bytes are identical across 1/2/4 workers on
each selection. The cross-version counts are **not** identical by
design. Current inclusive has 118 fewer observations: two
compiler-owned native families disappeared (228
`P-RUST-ERROR-CAUSE-DISCARDED`, 25
`P-RUST-STRING-FORMAT-ALLOCATION`), while other native patterns net 135
additional observations, principally intermediate collect (+44),
zero-copy (+40), char-count limits (+18) and blocking I/O (+17).
These are occurrence counts, not validated defects; current quality
excludes 50 legacy advisory occurrences. All other old pattern
totals are equal or higher on the same inputs. The earlier recorded
compiler ownership decisions explain the two reductions; no rule is
silently restored to inflate counts.

This replay exposed an independent coverage gap: the scheduled
`scripts/ci/clippy-review.sh` had 13 review flags but omitted the
opt-in Clippy checks which own several native-retired shapes. Enable
six already-verified delegated lints in the existing scheduled/manual
review profile: `map_err_ignore`, `format_push_string`,
`mutex_atomic`, `mutex_integer`, `or_fun_call`, `needless_collect`.
No new workflow, event trigger, strict policy downgrade, mandatory
merged evidence or native rule. Keep these as individually selected
warnings, not unconditional fixes; intentional redaction and
synchronization require code-owner review. Broad `unused_results`
and `let_underscore_must_use` remain explicit opt-in rather than
workspace-wide review noise. The pinned typed microfixture exercised
all 19 flags from the actual script: default strict profile passed
without the six opt-in warnings; expanded profile emitted all six
without failing; a separate unrelated `result_unit_err` still failed.
Full scheduled workspace review is not manually dispatched, and the
old 253 observations are not claimed as current Clippy results.

Historical D00 standalone now also has an actual parallel report
matrix on 30 tracked changed Rust files (and one untracked): staged,
diff, changed, diff-only-new and changed-only-new, JSON/CSV/Markdown/
annotations/patch byte-identical across 1/2/4 workers; finding counts
60/90/91/60/61 with 30 baseline matches in both new-only modes.
Current locked Debug xtask and locked Release standalone replay the
same five cases at 1/2/4 workers: identical JSON/CSV/Markdown/
annotations/patch in all 30 invocations and identical finding and
baseline counts to the historical fixture. Staged hotspots and
inclusive changed JSON agree. Both entry points return 0/1/2 and
identical strict JSON for clean/new high-confidence/malformed source.
Source and Git index hashes remain unchanged. Coverage runs at each
revision's own repository root: D00 798 entries (217 source, 7 compiler,
574 owner review); current 833 (218 source, 12 compiler, 603 owner
review; 70 native contract-review). Current standalone and xtask
coverage JSON match. Eight focused CLI tests (the four delegated
import families, compiler join, recursive failure, packed delta,
relocated Git output protection) and two focused library tests
(baseline multiplicity, batch recovery) pass; locked scoped Clippy,
shell syntax, remediation/architecture and documentation checks pass.
No Rust code, rule IDs, dependency or workflow trigger changed.
This establishes the original D00-equivalent benchmark and current
quality-scope report/entrypoint parity. D09.2 and D09.4 now have
recorded acceptance evidence; do not retroactively call the
source-only D00 record a successful test run or set an unapproved
RSS budget. Remaining D09 acceptance is deliberately not marked
complete: reconcile the maintainer's actual full Doctor package
result, the broader stress/inventory checklist and any resulting
in-scope defects. Independent scheduled Clippy and CodeQL results
are separate; no manual full tests or CI dispatch were made.

### D09: independent package acceptance CI — 2026-12-24

Input main `71694c88c08a5360a246d8048c392b94f41eb443`. The maintainer
authorized the outstanding full Doctor package verification in CI
without running the full workspace. Extract the existing Doctor job
from aggregate CI into
[Doctor Acceptance](../../../../.github/workflows/doctor-acceptance.yml).
It runs the entire locked package suite with the same pinned Rust
toolchain and warnings-denied environment; the observation-only corpus
runs on main and the PR-base tests remain required. Aggregate CI calls
the same implementation and its `needs.doctor.result` success gate
is unchanged. Standalone manual dispatch is available, and a change to
the new workflow definition on main validates the workflow itself;
ordinary source pushes and PRs do not start the package suite. The
separate new-finding PR hygiene gate is unchanged. Pinned Actionlint,
action-pin verifier (three tests and repository check), four PR-base
microtests, remediation/architecture gate, and documentation verification
pass. The package suite itself is intentionally left to the new CI run.
Record the exact run/commit and actual test results after execution.
Do not claim acceptance merely because this workflow exists.

**Verified package result:** [Doctor Acceptance run 51566708103](https://github.com/RusTokRs/RusTok/actions/runs/51566708103/job/159375021829)
completed successfully on exact checked-out main
`b6dd566351fbab52c7b6035a821d64907cf34244` (2026-12-24).
The normal locked package suite reports 367 library, 126 CLI, 162
examples and 30 logic tests passed: **685 passed / 0 failed / 6
ignored** in total. The explicitly invoked selected repository corpus
then passed separately (1 passed in 21.09 s; 21 files), as did four
PR-base selector tests. This is the Doctor package result, not full
platform CI; the ignored historical replays, discovery and manual
benchmark were not run by the normal suite. The corpus output
remains observation-only: SQL interpolation (1 non-control shared
positive) and ignored validation result (37) are ready for review;
seven other families lack a non-control shared positive. No incomplete
files, full-record handoff deltas, legacy-only or preview-only
observations in the nine corpus summaries. This is not authorization
to migrate producers or add a duplicate analyzer.

The result resolves the deferred package-test evidence for D00.3 and
the shipped quality-scope D09 acceptance at the tested revision.
At documentation refresh `9c11a1d71f77359310ee7c8b3d55ece01ee6a467`,
Doctor sources/tests, its workflow, root manifests and lockfile,
catalog, PR-base scripts and the 21 corpus sources are unchanged.
Other owners and their manifests have changed; the result is recorded
only for the checked-out SHA, not as proof of later workspace changes.
D09.1/D09.3/D09.5 remain open for the final stress/inventory
reconciliation, concrete in-scope defects and the maintainer's
release decision.

### D09: stress reconciliation — flat return types and patterns — 2026-12-24

Input main `061fbc19e52fdf2725cc09ee5ea303c17c1f0cff` records the
green 685-test package run. Reconciliation of the parser's actual
recursive call sites exposed four further balanced-source crashes
on the pinned locked Release binary (Git snapshot/working hygiene
share the same guard). Syn's function-pointer output calls type
parsing recursively, binding subpatterns and box patterns call
`Pat::parse_single`, and `become` recursively parses its expression.
The original guard ignored return arrows and binding `@`, and did
not count the two parser-supported keywords.

| Flat shape | Repeated tokens | Before (strict) | After (strict) |
| --- | ---: | --- | --- |
| Function pointer return type `fn() -> ...` | 1,024 | SIGABRT, stack overflow, no JSON | 2, line 2 punctuation limit |
| Binding subpattern `name @ ...` | 4,096 | SIGABRT, stack overflow, no JSON | 2, line 2 punctuation limit |
| Box pattern `box ...` | 4,096 | SIGABRT, stack overflow, no JSON | 2, line 2 token limit |
| Tail-call expression `become ...` | 1,024 | SIGABRT, stack overflow, no JSON | 2, line 2 token limit |

These are parser/visitor robustness witnesses, not claims that the
inputs type-check. Reuse the existing 128-unit active punctuation
and token budgets. Count `->` exactly once (the `-` token), retain
the uncharged `=>` match arrow, count `@` binding punctuation, and
extend whole-keyword recognition to `box` and `become` with the same
raw-identifier exclusions. The existing diagnostic text, masks,
sibling comma and statement boundaries, and opaque macro behavior
remain stable. All four 128-unit controls remain admitted, with
their independent lexical include finding; 1,024/4,096/20,000-unit
candidate cases reject before parsing with exit 2 and the same
lexical observation. Source-level tests exercise exact 128/129
boundaries, separate callback types and match arms, strings, macro
tokens and raw identifiers. The 28-file CLI fixture exercises
working-tree, staged and previous-version reads at one/four workers,
preserving identical reports and lexical findings where applicable.
The shared pagination and Cargo highlight guards retain their prior
failure behavior. No native rule or dependency change.

Remaining D09.3 stress checklist was reconciled against actual
fixtures, with a new default-limit graph stress rather than another
tiny artificial limit. Examples of coverage (the full earlier CI
run remains exact-revision evidence):

| Stress dimension | Executable coverage |
| --- | --- |
| Large function/long source and report amplification | `reactive_boundaries_keep_all_discarded_reads_in_a_large_component`; `native_evidence_budget_rejects_overflow_before_any_partial_report`, `aggregate_report_budget_is_deterministic_and_preserves_earliest_source_error` |
| Deep/malformed groups and flat recursive syntax | `delimiter_depth_failure_distinguishes_git_baseline_and_staged_source`, both prior recursive-chain CLI cases, new `flat_recursive_types_and_patterns_fail_closed_in_every_snapshot` |
| Dense CFG, loops and branches | new `large_branch_and_loop_graphs_obey_production_limits`: 128 cfg-conditional branch/loop regions with reachable after/exit, 128 backedges, >1,000 nodes; 1,024 regions fail at the real node ceiling with no partial graph. `root_limits_return_errors_not_partial_proofs`, `worklist_order_agrees_for_branches_loops_and_alias_widening` |
| UTF-8/CRLF/BOM and generated/vendor scope | `maps_unicode_bom_shebang_and_crlf_to_original_bytes`, `patch_preserves_crlf_and_missing_final_newline`, `hotspots_rank_selected_files_and_exclude_generated_and_vendored`, `vendored_paths_only_suppress_unfinished_markers` |
| Mixed feature/test cfg | `cfg_has_enabled_and_bypass_edges_and_excludes_test_only_code`, `cfg_optional_assignment_is_not_an_unconditional_transfer`, existing CFG and reaching-facts controls |
| Many files/findings, admission and cleanup | staged/baseline/working selection budgets, compiler span/expanded evidence budgets, source read/worker/retention and Git cleanup tests recorded in the earlier D09 slices |

The nine real non-Product source selections (the prior seven owners,
plus libraries and Doctor itself) preserve all **1,469** scanned files,
**377** findings, zero AST failures and byte-identical JSON before/after
at four requested workers. Eighteen distinct focused tests, locked
warnings-denied Doctor Clippy (all targets, no dependencies), Rustfmt,
remediation/architecture and documentation checks pass. Strict delta
of three Rust files matches at requested 1/4 workers: zero findings
and zero AST failures. Manual caller/reference review covers all
three shared parser admission consumers; graph index unavailable.
This is measured coverage on the selected inputs, not proof against
arbitrary recursive Rust constructs. Refreshed main
`45b7b4f70fe02fa0c7b6cfea2b3175248b5f6e92` changes Page Builder/Pages
owner inputs but no Doctor files or root manifest/lock. Replayed both
changed owner selections: 383 files, 162 findings, zero AST failures,
identical JSON; refreshed strict delta still has zero findings.
D09.3 is now recorded for the shipped quality scope; broader not-yet-shipped
redesign/security workloads remain conditioned by the ecosystem scope
decision. D09.1/D09.5 final reconciliation and fresh package evidence
for this change remain distinct from the earlier green run.

### D09: index repeated native lookup and avoid unused parity records — 2026-12-24

Input main `e6e9f70096e9f9999d6fec8bfae33559bceb3248`. Final
call-site reconciliation of the shipped quality scanner found two
quadratic loops even when no finding is produced:

- `check_logic_struct` searched every remaining field for the inverse
  of each explicitly renamed mapping. Index the last eligible
  position by borrowed (source identifier, destination, source field)
  identity. An inverse is a match only if its last position is later
  than the current field; report in original forward order. Do not
  iterate the hash table or conflate different source objects,
  attributes, same-name mappings or raw identifier identity.
- `visit_generics` rescanned all declared parameters for each simple
  where-clause type predicate. Index the already inspected type names
  once (only when a where clause exists); keep the existing bound
  comparison, exclusions, occurrence ordering and messages.

Also avoid collecting the auxiliary, pre-deduplication AST occurrence
vector on the ordinary finding-only path. Only the explicit parity
consumer requests it together with AST byte-position mapping. The
normal finding set, line deduplication, witness messages and preview
multiplicity/anchors remain unchanged. This removes avoidable storage
and work, not an external API or diagnostic ID.

Paired same-machine locked Release fixtures containing 2,000 through
32,000 independent renamed fields without reciprocal partners, and
2,000 through 32,000 declared generic types with one unique where
bound each. Both fit the existing source limits and report zero
findings/parse failures. Every old/new inclusive report matches
byte-for-byte. Initial index-only 32,000-case timings were 5.485 →
0.306 s (fields) and 7.348 → 0.419 s (generics), about 18x in those
observations. Final candidate replay below includes removal of unused
occurrence records; single paired observations, no concurrent build.

| Fixture | Count | Old / new wall s | Old / new peak KiB |
| --- | ---: | ---: | ---: |
| Fields | 2,000 | 0.097 / 0.041 | 13,436 / 13,796 |
| Fields | 4,000 | 0.153 / 0.064 | 15,644 / 15,980 |
| Fields | 8,000 | 0.305 / 0.094 | 19,620 / 20,692 |
| Fields | 16,000 | 1.031 / 0.156 | 29,568 / 29,556 |
| Fields | 32,000 | 4.699 / 0.735 | 54,252 / 54,536 |
| Generics | 2,000 | 0.088 / 0.044 | 15,128 / 15,612 |
| Generics | 4,000 | 0.132 / 0.070 | 19,172 / 19,836 |
| Generics | 8,000 | 0.359 / 0.078 | 27,284 / 28,236 |
| Generics | 16,000 | 1.096 / 0.560 | 43,388 / 44,952 |
| Generics | 32,000 | 5.944 / 0.451 | 75,592 / 78,528 |

The measured index allocation modestly increases generic peak RSS
at the largest count; the final largest paired wall reductions are
about 6.4x and 13.2x, rather than claiming the earlier 18x result
is universal. No timing threshold or new rejection is introduced.
Separate 8,000/32,000/64,000 repeated boolean-call occurrences on
one line retain one identical finding per source; final 64,000
peak RSS 193,568 → 193,596 KiB and wall 0.773 → 1.243 s. The
ordinary scan no longer retains that extra occurrence vector, but
there is **no measured total RSS gain** on the largest fixture and
the timing sample is worse. Retain the simple no-consumer storage
elimination because it is an exact ownership correction, not on a
claim of reduced whole-process RSS. Explicit observation retains
both pre-dedup records for a two-occurrence unit control.

The prior D09 slices cover the other concrete shipped resource
paths: borrowed lexical windows and shared regex compilation,
bounded recursive groups/flat operators/keywords, source/line and
manifest admission, report/expanded compiler evidence, compact
baseline matching, staged/working/tree selection, descriptor and
Git command cleanup, worker/source-buffer admission and Git delta
cache. CFG traversal, reachability and local facts retain their
separate explicit work/entry/nesting limits and fail-closed
incomplete states; final stress fixtures exercised those limits.
This is targeted inspection and remediation of the executable
quality path, not proof of arbitrary parser recursion or every
possible quadratic semantic query in future preview redesigns.
Do not raise the measured worker ceiling or add generic analyzer
machinery on this basis.

Nine focused tests (the two wide lookup controls, prior mapping and
generic-bound controls, ordinary/observed AST parity and two migration
parity fixtures) passed. All nine real source selections at four workers
return byte-identical old/new quality and inclusive JSON: **1,470**
files, 377 quality and 434 inclusive findings, zero AST failures.
Strict delta of six Rust files matches at requested 1/4 workers:
four existing observations, zero new and zero AST failures. Catalog:
833 total, 218 source (70 contract review), 12 compiler, 603 owner
review. Locked scoped Clippy, Rustfmt, remediation/architecture and
documentation checks passed. Manual source and caller review used
because graph index unavailable. Refreshed main
`660b2b9a992c0bcff1c37fd5c2492c6c5fd5ab27` contains unrelated owner
changes, no Doctor/root manifest/lock changes. The three changed
owner selections replay at 675 files, 195 quality and 214 inclusive
findings, zero AST failures, all report bytes identical. Refreshed
strict delta still has zero new findings. No new rule, dependency
or owner change. D09.1 is accepted for current quality scope; D09.5 must still
reconcile the fresh full Doctor CI suite on this revision before the
maintainer's release decision. The earlier green run certifies only
its tested SHA.

### D09.5: self-contained acceptance evidence — 2026-12-24

Input main `fa918d19d5025afe55dcbcefa78cdd1aa26de1ab`. The
standalone acceptance workflow previously verified the package suite
and corpus, but still relied on separate local/whole-workspace checks
for formatting, Clippy and catalog evidence. Make it independently
sufficient for the shipped quality-scope release check: scoped format
and strict locked Doctor Clippy, full locked package and selected corpus
on main, the PR-base checks, and a revision-bound summary and JSON
artifact of the reconciled catalog inventory. The scheduled aggregate
CI calls the same workflow with scoped formatting/Clippy skipped only
because its existing required workspace jobs already perform them.
Neither gate is weakened. No new workflow trigger or scheduled/PR
package-suite frequency is added. The existing workflow-definition
change path starts this one fresh acceptance run. Record the actual
result against its checked-out commit after execution; do not
automatically mark the entire future redesign accepted. Local Actionlint
and immutable action-pin checks (three verifier tests), scoped format,
four PR-base microtests, positive and rejected inventory-summary
microfixtures, remediation/architecture and documentation checks pass.
The full package and strict CI Clippy remain for the actual run.

**Final acceptance result:** [Doctor Acceptance run 51578086255](https://github.com/RusTokRs/RusTok/actions/runs/51578086255/job/159413014766)
completed successfully on exact checked-out main
`f0ba9d7f3af93b9a6609025779de66a01ddcae6c` (2026-12-24).
Both standalone scoped formatting and warnings-denied Clippy steps
executed and succeeded (neither skipped). Normal locked Doctor tests:
370 library, 127 CLI, 163 hygiene examples, 31 logic tests;
**691 passed / 0 failed / 6 ignored**. Explicit selected corpus:
1 passed in 19.09 seconds (21 sources, no incomplete files or
full-record handoff deltas); four PR-base selector tests passed.
The nine corpus comparison rows remain observation-only: raw SQL
interpolation (one non-control shared positive) and ignored validation
result (37) are ready for owner review; the other seven lack a
non-control shared positive. This does not authorize producer
migration or assert runtime defect coverage. Catalog reconciliation
passed: **833 = 218 native + 12 compiler + 603 owner review**,
including 70 contract-review native IDs (148 ordinary source IDs).
The uploaded `doctor-catalog-coverage` JSON artifact
(id 17765485824, SHA-256
`1876793dbaf939715cc97d266c42b46ee093296f3cff0c8f13dce418ab28f580`)
belongs to this exact run/head. No workspace-wide CI dispatch or
external publication was performed.

The previous D09.1–D09.4 work and the recorded local remediation,
architecture, documentation and benchmark evidence, plus all
successful independent acceptance steps above, close **D09.5 and
D09 for the shipped quality scope** at the tested revision. No
known unresolved defects within the tested stabilization slice
remain; this is not a universal resource, parser, or analysis
coverage guarantee. The crate's documented resource/coverage
limitations and conditional owner-review advisories remain in force.
On refresh `16e4fbbb646267a159ae2906a78b19c3d142aee7` the Doctor
source/tests/workflow, root manifest/lock, catalog, PR-base scripts,
and fixed 21-source comparison corpus are unchanged. Separate
registry/Modules work landed; no claims are made about unrelated
owner code or overall platform CI. Maintainer publication/release
decision is distinct; no version bump or external release is made.
Continue ordinary evidence-driven maintenance and external-tool
comparison before any expansion of D01–D08.

### Reconciled PR candidate — 2026-12-23

Refreshed main `ece29069dc0463f5d3684d24a0433713ab165e6e` was merged
without conflicts into the prepared batch at `538ff31e71e472f5ae660bfa0b86a045c481e57b`.
The six-file candidate delta contains only Doctor source/tests/plan and
the canonical hygiene catalog; the four changed Rust files match the
prepared branch exactly. The merged catalog preserves concurrent entries:
830 total (220 native, 10 compiler, 600 owner review), 70 contract-review
native IDs, 150 native IDs in the ordinary quality scope. No executable
rule IDs were added.

On this reconciled source, locked offline Rust 1.100.1: five focused
hygiene regressions and nine report-destination/Git-snapshot CLI tests
passed, strict Doctor-only Clippy and formatting passed. Strict ordinary
quality comparison against the refreshed main scanned four Rust files,
omitted one matching baseline finding, found zero new findings and zero
AST failures, exited 0, and emitted identical JSON at one and four workers.
Scoped remediation diff and architecture dependency checks passed.
The prior integrated performance and parity rehearsal below remains
revision-specific evidence (the pinned Cargo inputs, Doctor/xtask executable
sources and measured corpus inputs match); this is not a new full package
test or performance measurement. The candidate still requires normal PR
integration and acceptance evidence on its actual final revision. No Product
edits/scans and no manually dispatched full CI.

### PR #4924 freshness and focused acceptance — 2026-12-23

[PR #4924](https://github.com/RusTokRs/RusTok/pull/4924) opened at
`bb1e7b1e99476a403c952b65f45c22aaca6f6fd0`. On that head, both required
repository checks (Migration harness approval and Repository ruleset contract)
passed, while the Doctor package job was still queued. Concurrent main
`66d5db0db1c229760cb21d8e8d77ce2c0de2a26e` was merged locally without
conflict. Its Cargo manifest/lock updates affect other workspace owners;
the four changed Doctor Rust files and their exact dependency versions
are unchanged. The merged catalog preserves the concurrent owner pattern:
831 total (220 native, 10 compiler, 601 owner review), 70 contract-review
native IDs. No new executable ID.

Twenty-two focused tests on the reconciled, locked Rust 1.100.1 checkout
passed (nine hygiene, thirteen CLI), including the previously missing
positive/negative canonical settings-owner and test/vendor exemptions,
staged-manifest vs working-tree separation, malformed baseline failure,
generated/vendor hotspots boundaries, and a 24-file Unicode/CRLF patch
with at least 1,536 suggestions, identical output at one/four workers
and a successful index-only patch applicability check. Strict diff against
the refreshed main checked four Rust files, zero new findings, zero AST
failures, one existing finding omitted; identical JSON at one/four workers.
No Product edits or manually dispatched full CI. Full package and final
integrated-revision acceptance remain separate; do not infer them from
the focused results. Previous unrelated workspace CI failures do not
constitute Doctor regressions or permission to modify other owners.

### Actual integrated quality-scope acceptance candidate — 2026-12-23

The maintainer integrated #4924 into main as
`0590131b29c074d02c0d0287cbcae1aec4e1ec92` (parents
`ccd7835e9603dbcaa207f3f2a6479ceea9f51584` and
`8a86f59e2fdb61487e705c928ac7b4da9378f41a`).
Its Doctor executable and test inputs, Cargo manifest/lock, xtask,
toolchain and Doctor CI workflow match the tested PR head. The catalog
has one concurrent owner-guidance text edit, verified by coverage.
Retain the 22/22 focused tests and strict fmt/Clippy/remediation results
as exact-input pre-merge evidence, not a new package-suite run.

On the integrated SHA, locked offline Rust 1.100.1 builds of standalone
Doctor and xtask succeeded. Actual entry points agree byte-for-byte
on catalog JSON (831 entries: 220 native, 10 compiler imports, 601 owner
review; 70 native contract-review-only), strict PR delta against the
first parent (4 Rust files, 0 new findings, 0 AST failures, exit 0),
and the Module Build Worker source report (9 files, 9 findings, 0 AST
failures). Standalone one/four-worker and xtask four-worker output
match. In a fresh temporary Git fixture, both entry points returned
0/1/2 for clean, added high-confidence include and malformed source.
A staged 80-finding Unicode/CRLF fixture produced byte-identical JSON,
CSV, Markdown and advisory patch across the same three runs, passed
`git apply --cached --check`, and preserved the different working-tree
file. A 3,501-line source retained the last-line finding with identical
JSON and GitHub annotation output. No patch applied, Product scanned or
manual full CI dispatched.

The prior locked release measurement below remains applicable evidence:
all 61 resolved Doctor lock package records (including development
dependencies) match the rehearsal main, the tested detector/CLI blobs
match the two integrated PR heads, build profile/toolchain and xtask
source were retained, and the measured Blog/Module Build Worker/Core
Rust corpus is unchanged (only Blog migration README differs).
Reuse the measured numbers and their noise caveat rather than claiming
a fresh release measurement. No new executable IDs or production
performance claims.

**Outstanding acceptance:** the maintainer's locked Doctor package suite
on the integrated revision, or the automatically triggered equivalent
Doctor job on that exact commit. The [existing main CI run](https://github.com/RusTokRs/RusTok/actions/runs/51335877069)
had no jobs reported when checked. No new full CI was dispatched. The
maintainer decided on 2026-12-23 to continue ordinary development without
waiting for overall CI or the package result. Preserve this packet now;
add the exact package result later without repeating the already verified
matrix. D00.3 and the quality-scope D09 package acceptance remain explicitly
outstanding, not falsely passed; the wider redesign and stress/security
exit criteria remain open. Retain the original internal release pin
`f2fb4367` and freeze new speculative checks.

### Staged manifest context coverage — 2026-12-23

After the maintainer deferred the package result, resumed ordinary reliability
maintenance from main `c33e2e4155b5ba78d4ce8e34db6d484b05c105c5`.
Reproduced an actual CLI false-success with an isolated Git index: staging
only manifest changes (normal-to-dev dependency, added owner manifest and
removed nested manifest) left unchanged Rust uses unscanned. The old
`--staged --strict --json` returned exit 0, zero files and zero findings.
The new index selector returns exit 1, three files and three existing-rule
`P-DEV-DEP-PROD-LEAK` findings. Different working-tree source and manifests
are ignored. An unchanged nested manifest shields its malformed Rust
control, and an unrelated version-only manifest change adds no files.
Staged hotspots retains its changed-Rust-only scope. Explicitly staged
source changes remain selected separately. The new index module owns staged
selection and manifest discovery; no new rule, dependencies or Product edits.

The second control confirms staged malformed UTF-8 manifests fail closed
(exit 2) even when the working manifest is valid, fixing an invalid old
manifest succeeds (exit 0, one checked source), and version-only changes
select zero files. Seven focused CLI regressions passed (five manifest-only
controls, staged manifest snapshots, Git snapshot report/baseline parity),
strict Doctor Clippy, fmt and staged remediation/dependency guard passed.
A separate 24-file index-only manifest change returned 24 findings and
exit 1, with byte-identical JSON at standalone one/four workers and actual
xtask four workers; the different working file remained untouched.
Strict Doctor delta against `c33e2e41` checked four Rust files with no AST
failures or blocking findings (exit 0); 12 baseline findings omitted and
three advisory text-error-boundary observations in the index module, two
relocated from discovery plus one on the new index record reader. The CLI
boundary still returns contextual string errors; no error is suppressed.
Actual package acceptance remains separate; no manual full CI was dispatched.

### HTTP response length is not a read budget — 2026-12-23

Continued maintenance on PR #4925 head `f4d6b5fe371701e28a087631ff5b46ddf3868f40`
from main `846a2a192094dbe668d5dedd2ed64cdb24a85230`. A real missed source
review candidate is `crates/utils/rustok-secrets/src/remote.rs:417`:
`read_bounded_json` checks a 1 MiB limit using `content_length().is_some_and`
and then fully materializes `response.bytes().await`; its post-read length
guard cannot limit materialization when the header length is unknown.
Old Doctor produced zero selected-rule findings; the existing advisory
`P-RUST-HTTP-FULL-BODY-BUFFER` now produces one, at the body read.

Typed reduced replay with pinned Rust/Clippy 1.100.1, reqwest 0.13.5 and
Tokio 1.54.1, local loopback HTTP/1.1 chunked body (256 × 16 KiB chunks,
no Content-Length): reqwest reported `None`; the preflight allowed all
4,194,304 bytes to be materialized. A chunked reader checking accumulated
bytes before append retained 1,048,576 bytes and rejected the next 16,384
byte chunk. These are observed body/accumulator lengths, not RSS, network
throughput or production exploit/latency claims. Clippy all/pedantic/nursery
on the typed reduced probe emitted no warnings. The original owner code was
not changed. Review independently established response limits at the owner.

The other four actual Content-Length preflight examples found in scoped
non-Product Rust search (Automation HTTP, Stripe provider, module capability
HTTP, server marketplace registry cache) stream with running byte checks;
all four stay at zero selected-rule findings and zero parse failures. The
new shape requires an explicitly spelled reqwest Response parameter in
an async root, initial returning `is_some_and` upper-bound guard, adjacent
awaited whole-body read into a local (with optional map_err before `?`).
No broad stored-response or alias inference, no new ID. The regression
fixture formerly found zero of three free/method/default-trait positives;
now finds all three, with streaming, different receiver, custom type,
intervening shadow and test-context controls clean. This disproves the
miss on the actual source but does not establish a general absence of
response resource bounds. Do not repeat the same five-site search absent
new source evidence. Two targeted hygiene tests, strict Doctor Clippy, fmt
and staged remediation/dependency checks passed. Strict comparison against
`f4d6b5fe` scanned three Rust files, omitted one baseline finding, found
zero new findings and zero AST failures, returned exit 0 with identical
JSON at worker settings 1/4. No Product edits, manual full CI or dependency
changes.

### JSON serialization purely to measure encoded length — 2026-12-23

Continued PR #4925 at `f41481a137f7a6eab738d84898ca22485b750d04`, with
main advanced independently from `846a2a19` to
`bc19f401c9b0adb0345edcb3f1ab154ab64e79da`; relevant owner sources and
Doctor inputs unchanged. Existing `P-RUST-INTERMEDIATE-COLLECT` now reviews
qualified `serde_json::to_vec` immediately consumed by a one-argument
`map(|bytes| bytes.len())`, two-argument `map_or(fallback, |bytes| bytes.len())`,
or `?.len()` with optional preceding `map_err`. The closure must directly
read its own argument length with no other work. This uses the existing
advisory ID and one AST visit, not an additional scanner. No automatic change.

Exact before/after standalone selected-rule review of 17 tracked non-Product
Rust files: 0 → 14 observations across 13 positive files, no AST failures.
Three server cache weights (channel middleware:190, field definition cache:273,
marketplace catalog:259); AI ports:489; Index PostgreSQL query result:59;
Fly rich text:133; Content richtext validation:50; Tenant settings schema:24;
Accounting document fields:166; Page Builder draft session:402; Modules MCP:130
and migration checkpoint:402; Translation interchange:231/309. Four controls
remain clean: Fly command model counts via `serde_json::to_writer`; Pages cache
invalidation, Comments TCP transport, and Translation exchange retain bytes
for subsequent writes or returns. No named-buffer lifetime inference is
claimed; the broader stored-buffer cases need separate def-use evidence,
not a blanket warning on every `to_vec` before `len`.

Typed replay (Rust/Clippy 1.100.1, serde_json 1.0.157) using a Value containing
2 million repetitions of an escapable Unicode text sequence produced exactly
14,000,035 encoded bytes with both methods. The full Vec had capacity
16,777,216 bytes; a checked counting writer had 8 bytes of counter state and
no encoded-output Vec. Both methods returned the same serialization error
for a map with non-string tuple keys. Three alternating debug processes on
one executor measured peak RSS (KiB) 32,620/32,752/32,752 for materialization
and 20,548/20,572/20,604 for counting; median difference about 11.9 MiB.
These are representative probe lengths and process RSS, not application
throughput or memory guarantees. Clippy all/pedantic/nursery emitted no
warnings on the typed reduced probe, distinct from the iterator
`needless_collect` overlap recorded elsewhere. Three targeted hygiene
fixtures passed, plus strict Doctor Clippy, formatting and staged remediation/
dependency guard. Strict comparison against `f41481a` scanned two Rust files,
omitted one baseline finding, found zero new findings and zero AST failures,
exit 0 with identical JSON at worker settings 1/4. No Product scans/edits,
owner rewrites, new IDs, dependencies or manual full CI dispatch.

### Named JSON buffers used only for a size guard — 2026-12-23

Follow-up to direct JSON byte-count evidence on PR #4925 head
`d65c3c432afc5624ff78b0d168d3fa2f4a502268`. Main refreshed to
`9e22a324f745aa8ac5066285dc3619238c3ff155`; affected sources and Doctor inputs
unchanged. Existing advisory
`P-RUST-INTERMEDIATE-COLLECT` now recognizes an immutable named `to_vec`
result propagated with `?` (optional `map_err`), immediately followed by a
returning upper-size guard on the same binding. The guard can be a direct
operand of `||`. Review the entire remaining lexical block at most 32
statements / 512 visit units, with bounded child lists and conservative
unsupported-expression rejection. The buffer must be read only via direct
`len()`; moves, other methods, aliases, shadowing, deferred roots, unknown
macros, conditional scope or exhaustion cancel the candidate. Literal-only
conventional `format!` error messages are accepted only when the decoded
literal does not contain the binding name; explicit formatting arguments
and other macros remain unknown. Separate `json_size` analysis owns both
old direct and new guarded shapes, preserving source evidence and rule ID.

Actual before/after 16 non-Product Rust files: zero → seven observations,
no AST failures. Payment providers:464, payment metadata:1186, provider
event metadata:938; Events guest payload validation:1911; Moderation
object validation:580; Page Builder publish runtime:51; Automation HTTP
request size:137. Seven real controls retaining bytes for output, transport,
cache or archive stay quiet (Pages cache, Comments TCP, Translation exchange,
Backup archive, Athanor, Blog public comments snapshot, Build release overlay).
Fly symbol and Modules dispatcher also remain unreported but are **unassessed**
for this narrower shape (explicit format arguments and cast/field-based
size guards respectively); do not infer their buffers are justified or
re-run the same corpus without a new supported shape.

The prior typed serde_json 1.0.157 counting-writer replay is relevant to this
same materialization cost: exact byte count and encoding error parity,
16 MiB output Vec avoided and approximately 11.9 MiB lower median process
peak RSS on the isolated 14,000,035-byte example; Clippy all/pedantic/nursery
reported no warning. Reuse this evidence, not a new measurement or blanket
runtime claim. A bounded early-stop writer may change error precedence, so
review whether the owner needs the complete serialization outcome rather
than blindly replacing it. Three targeted hygiene fixtures passed (the named
fixture went from zero of two initial positive cases to three with additional
combined-guard, explicit capture and statement/child-budget controls), strict
Doctor Clippy, fmt and staged remediation/dependency checks passed. Strict
comparison against `d65c3c4` scanned three Rust files, omitted one baseline
finding, found zero new findings and zero AST failures, exit 0 and identical
JSON at worker settings 1/4. No owner changes, new rule IDs, Product scans,
manual full CI or automatic source rewrite.

### Automatically executed Doctor package evidence — 2026-12-23

[Doctor job 158636524868](https://github.com/RusTokRs/RusTok/actions/runs/51347775405/job/158636524868)
completed successfully on PR #4925's previous exact head `d65c3c4`, using
GitHub merge checkout `32287b63a7c48b2e1036d4177208030d21474028` against
`bc19f401c9b0adb0345edcb3f1ab154ab64e79da`. The test logs report
331 + 86 + 133 + 30 = **580 passed, 0 failed, 6 ignored**. The strict gate
passed with three already documented index error-text advisories and 13
matching baseline findings omitted. This is actual Doctor package evidence
on the predecessor of the named JSON guard, not a full workspace CI pass,
not integration of the PR, and not a package run on the subsequent head.
The maintainer's decision to continue without waiting remains in force;
retain the result and targeted verification without rerunning the full suite.

### Per-item repeated linear searches in for loops — 2026-12-23

Continued PR #4925 at `326ce92aa2aafe09f8c94e1b49e91d2de2aa284c`;
main advanced to `37127f0e01d72e011cab538accbdee473534e42a`. The scoped
Doctor sources, catalog, owner witness sources and all 61 resolved Doctor
transitive lock records (including dev dependencies) match the tested inputs;
concurrent workspace Cargo changes are unrelated to Doctor. Existing
`P-RUST-REPEATED-LINEAR-LOOKUP` now covers leading for-loop searches in
addition to the existing mapping-closure shape. One shared private matcher
recognizes a short result consumption chain and the comparison. The old
mapping shape retains its original limits. The loop shape admits up to three
consecutive leading local bindings, optionally after a returning rejection
guard, a plain iteration source, a captured local or one named collection
field, and inner/outer equality keys up to two named fields or one no-argument
accessor, including two direct equalities joined by `&&`. Earlier introduced
locals cannot become captured collections; no nonleading search, unknown
predicate, indexing, or proof of type, purity, invariance or cardinality.

Selected-rule before/after on 13 actual non-Product files: 1 → 20 findings,
exactly 19 additions across five files; the existing observation remains
unchanged and there are no AST failures. Migration verification:153/154;
Translation workflow:2936/2972; Forum topic route:443; Pages artifact
set:224/247; Events runtime:621/623/625/857/865/977/986/1095/1287/1295/1419/1430.
The last group repeatedly resolves the same owner predecessor/successor
identity; the Iggy boundary getters return borrowed strings, while owner
trait accessors remain unresolved by syntax. Actual collection sizes and
call frequencies were not measured, so the advisories are not application
latency claims. Small locale lists may justify linear search. Eight other
files gained no findings: Flex and Pages/Modules locale fallback use
non-equality predicates, Media derives a key within a nested path, restore
fence uses index expressions, Forum range move searches within a nested
binding, read-model owner has indexed summaries, and Modules governance has
an indexed path with an owner-specific fallback. The unsupported shapes
are not established as efficient; do not replay this same corpus absent
new source evidence.

Typed Rust 1.100.1 release-mode reduced replay of the composite key shape:
5,001 rows including a repeated key and 5,000 queries (half misses), seven
runs with the same inputs per method. Median linear 79,073 us, indexed
1,665 us including building the first-match BTreeMap (about 47.5× in this
synthetic workload); output order, duplicate first match and misses match.
The measured probe is not actual owner throughput or a mandate to index
small collections. Clippy 1.100.1 with all/pedantic/nursery and explicit
manual_find/manual_contains/search_is_some/filter_next emitted no findings
on the typed probe; retain the separate existing iterator overlap controls.
Two targeted lookup regressions passed: the existing mapping controls and
the new for-loop fixture (initially zero of eight expected observations).
Strict Doctor Clippy, fmt and staged remediation/dependency checks passed.
Strict comparison against `326ce92` scanned three Rust files, omitted one
baseline finding, found zero new findings and zero AST failures, exit 0 and
identical JSON at worker settings 1/4. No new IDs, Product work, owner edits
or manual full CI.

### JSON buffers materialized solely for SHA-256 — 2026-12-23

Continued PR #4925 at `9399240e3d43f9539ac1b7db2cdb46284460f87f`. Main
refreshed to `2e3b001f36594b09493f35ac32eddaacad75ab66`; affected owner sources,
Doctor inputs and all 61 resolved Doctor lock package records unchanged.
The existing
`P-RUST-INTERMEDIATE-COLLECT` advisory now recognizes a qualified propagated
`serde_json::to_vec` directly consumed by SHA-256, or an adjacent immutable
local moved to SHA-256 at a visible root function/impl-method return. The
SHA name must be explicitly qualified or directly imported from `sha2` in
the root file. Local item shadows, shadowing generics, test/conditional roots,
unknown aliases, nested roots, borrowed buffers, `expect`/fallback encoders
and separately used bytes are not promoted. The supported return wrappers
are bounded to eight steps; conventional literal/two-argument `format!`
uses a 64-token ceiling. A top-level item/tail check, gated on `Sha256` and
`to_vec` source tokens, does not add another full AST traversal. The existing
serialization source matcher is shared with the byte-count rule.

Exact selected-rule before/after on 30 non-Product Rust files: 2 → 26,
24 additional observations in 22 files, zero removed and zero AST failures.
Page Builder static resource limits:317, publish runtime:120, sanitization:163;
server moderation recovery:407; Outbox idempotency:1272 and consumer
positions:375; Migration verification:190; Marketplace balance:72,
payout:63, commission:63, allocation:62 receipts; Payment refund:263;
Order receipts:54; Tenant service:1323; Alloy generation:191, deletion:56,
evolution:84/147/203, review:80, retention:63; Media image:141; Pages
rollback:489; Moderation:591. Eight other files have no new observations.
Modules upload and Media public image keep bytes for additional operations;
Workflow continuation, Events schema, transition receipts, Modules policy,
AI policy and API manifest hash have nested, expect/fallback, borrowed,
canonical assembly or helper-owned forms outside this review. These are
unassessed shapes, not evidence of their efficiency; don't repeat the same
scan without new supported evidence.

Typed local replay on pinned Rust 1.100.1, serde_json 1.0.157, sha2 0.11.3,
using the same representative Unicode JSON value as the count probe: both
whole-buffer and streaming `serde_json::to_writer` into a digest-updating
writer produced identical SHA-256 on 14,000,035 encoded bytes and additional
small values; both returned the same serialization error for non-string
tuple map keys, without returning a digest. Buffer capacity 16,777,216
bytes versus 104-byte digest writer state (no output Vec). Three alternating
debug processes measured peak RSS KiB 32,804/32,676/32,924 versus
20,720/20,696/20,700; median difference about 11.8 MiB. Timings are noisy and
not a production throughput claim. Typed Clippy all/pedantic/nursery emitted
no warnings. Preserve the exact byte/digest and error contract, especially
receipt hashes, rather than blindly changing canonicalization or ordering.
Three targeted hygiene tests passed (the new five-case digest regression
previously returned zero, existing direct/named byte-count controls unchanged).
Strict Doctor Clippy, fmt and staged remediation/dependency checks passed.
Strict comparison against `9399240` scanned four Rust files, omitted one
baseline finding, found zero new findings and zero AST failures, exit 0 with
identical JSON at worker settings 1/4. No new rule ID, owner edits, Product
scans or manual full CI dispatch.

### Imported filesystem size preflights before unbounded reads — 2026-12-23

Continued PR #4925 at `552a6ceb1e8cdd2ba743361e20dd29596c44f60b`;
main refreshed to `ee5fa220b34374b85930a277e31045c9c98b9901` with unchanged
witness files, Doctor source/toolchain and dependency inputs. Extend existing
`P-RUST-FULL-STREAM-BUFFER` to file-root functions/methods with an explicit
standard fs import (including grouped self), using the existing bounded
metadata predicate/path comparison. A returned or propagated whole-file
read, or adjacent fresh imported File / empty Vec / `read_to_end` method
is now reviewed. Accept simple `u64` bound casts, and the witnessed metadata
`Result` match with unchanged success identity and returning every error arm.
Root local item shadows and unresolved names are excluded; local constants
can supply a size limit. No general stored reader, nested-scope alias, opaque
preflight predicate or `take` inference. The blocking-helper alias mode keeps
its previous contract, with focused metadata regression coverage.

Exact selected-rule before/after on 15 actual non-Product files: 0 → 9
observations in six files, zero AST failures. Static Distribution Worker
job:533, workspace:549, executor:600; Module Build Worker policy:505 and
artifact:391/531/693/839; Worker Transport TLS read:485. Nine actual controls
with a `take` read budget stay clean (Static Distribution publisher/native
server, installer receipt/update launch, host update boot, mounted secrets,
journal rebind preflight, artifact CAS and migration runner stdout). These
are source-level budget reviews, not confirmed production races. Do not
re-run the same corpus without new source evidence.

Deterministic typed Rust 1.100.1 replay on an isolated regular file: a 1 MiB
preflight passed and equal bounded/unbounded reads initially agreed. Appending
3 MiB after the accepted preflight and before consumption let the old whole
reader load 4,194,304 bytes. `take(limit + 1)` instead read 1,048,577 bytes
and detected overflow. Clippy all/pedantic/nursery emitted no warning on this
reduced probe. This measures bytes consumed, not RSS or production latency;
review actual immutability and owner error/verification semantics before
changing code. Five focused hygiene fixtures passed: the imported-shape
regression (old zero of four initial positives, final five including local
constant), two qualified metadata controls and both blocking-helper alias
controls. Strict Doctor Clippy, fmt and staged remediation/dependency checks
passed. Strict comparison against `552a6ce` scanned four Rust files, omitted
one baseline finding, found zero new findings and zero AST failures, exit 0
with identical JSON at worker settings 1/4. No Product scans/edits, new IDs,
owner fixes or manual full CI.

### Working-tree manifest context coverage — 2026-12-23

Continued PR #4925 from `77c116e77de4a76d8eff036b4db7a911fbf13d66`,
refreshed main to `046d4e3cf129d2bd6ad80c25a6945b793ad7a1f3` with Doctor,
lockfile, toolchain and witness inputs unchanged. The earlier staged fix did not cover ordinary `--changed` and `--diff REF`
hygiene reports without `--only-new`: a manifest-only normal-to-dev dependency
change left the strict gate green without reading any Rust sources. Reproduced
the failure with the existing nested-manifest CLI fixture (old exit 0, zero
files, versus expected exit 1).

Share working-tree selection with the baseline path, without creating old
source pairs or reading prior Rust bodies for an ordinary report. Scan only
the affected tracked Rust sources and explicitly changed sources, including
untracked sources/manifests for `--changed` as before. Unchanged nested
manifest boundaries remain shields. Old malformed context cannot suppress
current-only expansion; current invalid manifests fail closed, and
`--only-new` retains its stricter baseline validation. Version-only changes
select zero additional sources. Hotspots retains the changed-source selector.
Source-only ordinary reports do not request the base tree; old manifest
context reading is shared with staged selection.

Actual-source replay: isolated copy of `crates/utils/rustok-storage`'s four
Rust source files and manifest, moving its existing `object_store.workspace`
entry to dev-dependencies (not a repository owner edit). Old ordinary
`--changed` and `--diff HEAD` each returned exit 0, zero files and findings;
new both return exit 1, four files and 50 existing-rule
`P-DEV-DEP-PROD-LEAK` observations, no AST failures. The `--only-new`
comparison already returned the same 50, remains unchanged, and the staged
selector agrees. Ordinary and delta JSON are individually byte-identical at
worker settings 1/4. These are a deliberately changed dependency placement
in a real-source replay, not 50 defects in the current storage owner.

Eight focused CLI tests passed (six manifest-only cases, the Git unmerged
selector and rename baseline). Strict Doctor Clippy, fmt and staged
remediation/architecture dependency guard passed.
Strict scoped delta against `77c116e`:
four changed Rust files, 15 matching baseline findings omitted, zero new
findings, zero AST failures, exit 0; identical JSON settings 1/4.
No new rule IDs, owner changes, Product scans or manual full CI.

Separate reconnaissance: Modules data-object migration source/target reads
and chunk upload assembly use ObjectStore GetResult whole-body consumption
before size verification (three source locations in two owner files).
Existing CAS, snapshot and upload streaming controls use running bounds.
No production warning added: a typed, bounded receiver-provenance matcher
and a pinned object-store replay are still needed; do not infer ObjectStore
identity from field/method names or repeat the same discovery sweep absent
new evidence.

### Typed ObjectStore whole-body consumption — 2026-12-23

Continued PR #4925 at `269975a9da2689e9de4fb3ab596a8f83f04bc840`;
refreshed main `32ee196f30fe177bfcc97aa3e7f8feb2859971db` with unchanged
Doctor and witness sources and all resolved package lock records for Doctor
(61), Storage (251) and Modules (841). Close the previous reconnaissance for file-root typed receivers: extend
existing `P-RUST-FULL-STREAM-BUFFER` to an explicit StorageRuntime field
on an inherent async method's owner struct (root `rustok_storage` direct
import or qualified type, and direct `object_store::ObjectStoreExt` import).
Recognize only a root local initializer with the exact
`self.<field>.objects.get(key).await?.bytes().await?` chain, including
the witnessed propagated map_err on each call. No arbitrary method-name
inference, nested roots, local item shadows, conditional declarations,
generic shadows, ranged get_opts or stream adapter inference. This is
a review advisory, not a proof of missing external bounds.

Actual selected-rule replay on ten non-Product files: old 0 → new 2
observations, both in
`crates/modules/rustok-modules/src/data_object_migration.rs:409/490`;
source and target copies call verify_bytes only after materialization.
Seven actual streaming controls remain clean (CAS, snapshot, governance
upload, Media service and storage inventory, Translation interchange,
Backup restoration, which hashes chunks without retaining the full body);
storage contract tests are also clean. No AST failures.
The third reconnaissance location, `data/upload.rs:578`, remains unassessed:
its StorageRuntime and ObjectStoreExt provenance relies on parent glob
imports and the read is nested in a loop. Do not interpret its zero as safe,
and do not widen the detector based solely on names.

Pinned Rust/Clippy 1.100.1, object_store 0.14.2 (archive matched the
workspace lock checksum), Tokio 1.54.1, actual LocalFileSystem experiment:
a 4,194,304-byte object returned via GetResult::bytes is materialized
before the 1 MiB caller limit can reject it. The equivalent stream consumer
retains 1,048,576 bytes, rejects the next chunk before appending, and
returns byte-identical data for a 25,600-byte in-limit object. This measures
materialized/retained bytes, not RSS or a production incident. Typed
Clippy all/pedantic/nursery emitted no warning. Independent storage bounds
and exact version/digest semantics remain owner review.

The focused hygiene regression failed on the old scanner (0 of 2)
and passes on the new scanner, including lookalike receiver, range,
stream, nested context, conditional test, generic shadow and nonmatching
imports. Three prior file metadata controls also passed. Strict Doctor Clippy,
fmt and staged remediation/architecture dependency guard passed. Strict
scoped delta against `269975a`: 3 Rust files, one existing finding omitted,
zero new findings/AST failures, exit 0; equal JSON at worker settings 1/4.
No new rule IDs, dependency changes, owner edits, Product scans or manual
full CI.

### Allocation-only sort keys and JSON string size checks — 2026-12-23

Continued PR #4925 at `967675358aa2909f29916df0a24a69286bb96f78`;
refreshed main to `e3898e1f4a4822629690d30c1f9aa617144f4a3d` with unchanged
Doctor sources, lockfile, toolchain and all selected witness files.
Two existing rule IDs extended in one maintenance batch:

- `P-RUST-ALLOCATING-SORT-KEY`: direct named item field to_string,
  including field.as_str().to_string(), or its presence in a flat key
  tuple of at most eight elements. A single-expression closure block is
  supported. Cached keys, arbitrary computed receivers, nested tuples,
  multi-statement closures and clone-only keys remain outside the matcher.
  Old direct item.to_string findings keep their original diagnostic identity.
- `P-RUST-INTERMEDIATE-COLLECT`: qualified serde_json::to_string
  has the same encoded-byte counting forms (direct propagated len, map,
  map_or and bounded named length-only guard) as the prior to_vec
  review. This does not expand digest-only or character-count matching;
  retained/transmitted text, unknown uses and errors remain distinguished.
  Original to_vec findings retain their exact messages.

Selected-rule comparison on 18 actual non-Product files: 1 → 5 findings,
four additions in four files and zero AST failures/removals. Sort keys:
Marketplace Balance service:398 and balance_transfer:715, whose enum
accessors return static strings. The previous RBAC observation is unchanged;
three nonallocating sort controls are clean. The clone-only currency key
(balance.rs:229) remains unassessed because a field clone is not proof of
an allocation at an unresolved type. JSON string size checks: Forms
services/mod.rs:428 and Modules operational_maintenance.rs:184.
Nine actual controls retaining the encoded text remain clean (Translation,
Auth ledger/checkpoint, Comments, Pages symbol/inline edit, Modules
principal history and Fly runtime/peer write). No owner-code defect count
or runtime latency claim follows from these source observations.

Pinned Rust/Clippy 1.100.1, typed 500-entry release sort replay with
the witnessed direction accessor and four-part key, including tied
values: identical stable sorted output, 10,346 calls to the allocating
string conversion vs zero in the borrowed-static-key version. Counts
are key conversions, not allocator instrumentation or application time.
Typed serde_json 1.0.157 replay of the actual Forms scalar shape (50 fields,
per-field byte limit 4096 and total limit 16 KiB): 50 strings of 32 NUL
bytes encode to 10,241 bytes and pass; 50 strings of 4096 NUL bytes encode
to 1,229,441 bytes and fail after the old String reaches capacity
2,097,152 bytes. A checked counting writer serializing the borrowed map
returns the exact same byte count and decision without materializing an
output String or cloning the map. These are isolated output capacities,
not RSS. Clippy all/pedantic/nursery on both typed probes emitted no warning.

Both focused regressions failed on the old scanner (zero of three each)
and pass after the extensions. Four adjacent JSON count, named guard,
digest and sorting controls also passed; strict Doctor Clippy, fmt and
staged remediation/architecture dependency guard passed. Strict delta
against `9676753`: three Rust files, one matching baseline finding omitted,
zero new findings/AST failures, exit 0, byte-identical JSON at 1/4 worker
settings. No new IDs, owner fixes, Product scans or manual full CI.

### Pull-request baseline identity and imported blocking filesystem I/O — 2026-12-23

Continued PR #4925 at `3d4a23fdc5dab27ad6d754299964883bc3c57d38`;
refreshed main to `cd42601410bde3687f64f1651c8cd5f7fe1e42b5`. Doctor,
workflow, dependency lock/toolchain and witness source inputs were unchanged.

The automatically started [Doctor job 158725715447](https://github.com/RusTokRs/RusTok/actions/runs/51373451622/job/158725715447)
on merge checkout `60435094441845af0f47123f842b8cefedd6486c`
(PR head `3d4a23fd`, actual base `56e441f4`) passed all package tests:
331 library + 87 CLI + 140 hygiene + 30 logic = **588 passed, 0 failed,
6 ignored**. This is package-test evidence for that exact checkout, not a
successful overall job or integrated-main acceptance. The subsequent
strict gate failed with exit 2: event base `e3898e1f` was missing from
the depth-2 checkout of a newer merge.

Fix the Doctor job only: `scripts/ci/doctor-pr-base.sh` resolves the
actual first parent of the checked-out two-parent merge, checks the
expected GitHub merge SHA and event PR head as the second parent, and
requires both parent objects. No network fetch, full history expansion,
generic CLI fallback, threshold weakening or workflow rerun. Unexpected
merge/head/depth fails closed rather than choosing some other commit.
The existing Doctor job runs four small Python Git-fixture regressions;
all pass. An isolated depth-2 Git replay using the actual Doctor CLI
reproduced the stale-event-base exit 2, then the verified first parent
returned exit 1 for exactly one high-confidence PR-only
`P-DEV-DEP-PROD-LEAK` finding; a separate already-on-main finding was not
reported as new. Incorrect head/merge, depth 1 and nonmerge checkout
are rejected. Bash syntax and action-pin verification scoped to ci.yml
passed. The repository-wide pin check still reports the pre-existing
`native-deployment-windows.yml:74` mutable checkout action; that unrelated
workflow is not changed in this Doctor maintenance slice.

In the same batch, extend existing `P-BLOCKING-IO-IN-ASYNC` for direct
calls through explicit root std::fs module imports, including renamed or
grouped-self imports. Reuse the 4,096-visit scope budget, excluding local
items/imports, root glob/std or generic shadows, conditional syntax,
nested/deferred closures and async blocks, and explicitly annotated
runtime entrypoints (which need not execute on a worker). Qualified-call
and one-private-helper behaviors/messages are unchanged. No runtime,
receiver-type or transitive inference.

Exact 12-file non-Product selected-rule replay: 16 → 22, six additional
findings, no removals or AST failures. Alloy evolution submit:94/98;
Modules CLI build/init cleanup:252/442/443; CLI Platform database baseline
report:23. Existing findings retained; nine other files have no additions,
including corrected blocking helper/streaming and Tokio fs controls and
the annotated migration executable entrypoint. The formerly unrecognized
import fixture failed old (zero of four) and passes now with explicit
shadow, deferred, test, runtime-main and Tokio import controls.

Typed Rust/Clippy 1.100.1 and Tokio 1.54.1 reduced current-thread replay:
after a genuine async yield, synchronously removing 4,096 tiny temporary
files delayed a 1 ms sibling timer to 18.82/24.73/25.12 ms (three runs);
the same removal through tokio::fs delayed it to 2.14/2.62/2.77 ms.
Both removed exactly the fixture tree. Isolated timer latency, not
production throughput or a claim that any caller has stalled. Clippy
all/pedantic/nursery emitted no warning on the awaited probe (an earlier
no-await variant was covered by unused_async). Five focused Doctor tests,
strict Doctor Clippy and fmt passed. Strict delta against `3d4a23f`:
3 Rust files, one matching baseline finding omitted, zero new findings
or AST failures, exit 0, byte-identical JSON at worker settings 1/4.
No new rule IDs, owner edits, Product scans or manual full CI.

### Per-item captured-collection membership filters — 2026-12-23

Continued PR #4925 at `2c4690ada35af202fe7b3834ba01bfd49f219536`;
refreshed main from `57312271` to `c9d64dd8be42b874abe63d51a88f9a1263dec58b`.
Doctor, workflow, dependency/toolchain and selected witness sources are unchanged.
Extend the existing `P-RUST-REPEATED-LINEAR-LOOKUP` without a new ID.
A direct iterator iter/into_iter/keys filter can repeat an any() key
search over a captured collection for every outer item. Match only an
expression-only leading positive/negated search or the first side of &&,
a paired equality with simple field/deref keys, and a distinct captured
local. Option filters, row-independent keys or row-owned collections, arbitrary
predicates, same-collection searches, effects before the search and
unprojected same-reference scalar comparisons remain unassessed.

Actual selected 14-file non-Product replay: zero to three findings, no
removals or AST failures. AI router:270 scans its growing-selected
candidate snapshot in the remaining-provider filter; RBAC ports:76
searches its Vec<String> of matched permissions for each requested
permission; Modules settings:619 scans declared_object_keys (Vec<String>)
for each JSON object key. Eleven other files show no additions: Pages
native_layout/homepage_admin/core/route, PageBuilder scenario selector,
Translation machine operations, Pricing storefront core, Index
postgres_query_sql, Inventory ports, MCP access and API request.
The set-backed Inventory and Pages controls remain clean; Option filters,
row-owned collections and non-key predicates remain outside the shape.
MCP direct contains and API Option filtering are not proven by this
matcher; do not treat no addition as proof of optimality or repeat this
screen without new evidence.

A typed Rust 1.100.1 optimized replay used 5,000 input items and 5,000
membership items, preserving duplicates, rejection, order and exact
output. Median linear vs indexed BTreeSet (including construction):
AI 5.884 vs 0.265 ms, RBAC 53.922 vs 0.573 ms, Modules 60.450 vs
0.724 ms. The replay uses reduced numeric IDs and string keys, not a
production benchmark or a guarantee for small inputs. Clippy
all/pedantic/nursery emitted no warning on the three search shapes;
only unrelated benchmark formatting/naming observations. The old
fixture reported zero of four findings; three focused repeated-lookup
tests now pass, including original mappings and for-loop regressions.
Strict Doctor Clippy, fmt and staged remediation/architecture guard passed;
strict delta over three changed Rust files: zero new findings or AST failures,
one matching baseline finding omitted, exit 0, byte-identical JSON at worker
settings 1/4.
No owner edits, Product scans, new native rules or manual full CI.

### Build input read failure concealed by empty data — 2026-12-23

Continued PR #4925 at `d03a7d73576735a15f18bffd09fb2f038b5a17a7`;
refreshed main `f095c7a6` → `a72648e438bc2732633e06a78853fcef936f7a27`.
Doctor, workflow, lock/toolchain and selected witness inputs are unchanged.
A concrete witness is `crates/modules/rustok-pages/build.rs:22`:
`fs::read(&src).unwrap_or_default()` writes the resulting bytes to
the inline-edit bootstrap file. The ordinary source detector did not
visit build.rs production AST and also did not recognize the read-error
default. This is not a style finding.

Compile and run the actual unchanged build.rs with Rust 1.100.1, the
inline-edit-assets feature environment and an isolated checkout-shaped
temporary directory. The tracked bootstrap is 706 bytes under
`apps/storefront/public/assets`; the script's manifest-relative
`../..` points to `crates`, so its computed source is absent and the
build exits 0 while creating a zero-byte bootstrap under crates/target.
Adding the source at the computed path and rerunning still exits 0
and leaves the zero-byte artifact (the existence guard skips the read).
A reduced control replacing only unwrap_or_default with ? exits 1
with NotFound and creates no bootstrap. The actual owner script was
not modified; the owner must review the path and asset contract,
including its separate stub outputs. This demonstrates the concealed
failure and persisted empty output, not a production deployment failure.
Pinned Clippy all/pedantic/nursery found no warning in the actual script.

Extend the existing `P-RUST-IO-ERROR-DISCARDED` without introducing
a rule ID. Review immediate standard fs::read/read_to_string defaults
with the same bounded 4,096-visit explicit module-import/root scope
scan as imported blocking filesystem calls; exclude deferred bodies,
local items, root glob/std and generic shadows, conditional syntax,
custom/Tokio imports, and test/example paths. Add only this read-error
review to actual build.rs files; do not enable unrelated production
AST checks there. Existing qualified ok() observations remain unchanged.

Selected non-Product replay of I/O discard, async blocking and Drop
blocking across 14 files: 17 → 18 observations, one new Pages build
warning; zero removals or parse failures. Thirteen other files have
no additions, including Blog/Forum/Pages admin build scripts that
fail explicitly on input errors, the Sandbox worker and Modules CLI
existing findings, PageBuilder intentional metadata checks, the
installer and Content Portability, three xtask canonicalization
helpers, UI i18n and an artifact-agent test. Those different error
policies are not proven by the new matcher; do not repeat this screen
without new evidence. The old fixture reported zero of four expected
observations. New tests include ordinary and build-script parity,
example/test exclusions, local/qualified shadowing and unrelated
production-rule exclusions. Six focused regressions, strict Doctor Clippy
and fmt passed. Staged remediation and architecture guard passed; strict
delta: five Rust files, four existing findings omitted, zero new findings
or parse failures, exit 0 and byte-identical JSON at worker settings 1/4.
No new IDs, owner edits, Product scans or manual CI.

### Format append compiler ownership

Continued PR #4925 at `7eea2a1e5fff221688de438cb26e9fc4d4019316`;
refreshed main from `0b1f99e5` to `2b974b64035334339642cdc34b8bf27e48c440b1`.
Preserved concurrent catalog additions with a three-way reconciliation;
all 61 Doctor lock records and witness source inputs are unchanged.
One remaining duplicate category is temporary `format!` appended to
a String. Pinned Rust/Clippy 1.100.1 proves that opt-in
`clippy::format_push_string` covers both push_str(&format!(...)) and
String += &format!(...), including qualified std::format. The ordinary
Clippy profile emits no such observations unless the lint is enabled.

A type-correct Cargo replay in `tests/fixtures/clippy_format_append.rs`
uses the PageBuilder percent-encoding and hex loop, Fly CSS escaping
and the reduced ComponentIndex diagnostic path inputs, plus direct,
add-assign and qualified controls. Old Doctor identified exactly seven
locations (12, 22, 34, 44, 50, 51, 52); default Clippy zero, opt-in
Clippy seven at the same locations, retained format result and direct
write! clean. Actual Cargo JSON (not a generated diagnostic) imports
the seven matching lines into Doctor with heuristic confidence and
Clippy evidence; default capture imports zero. The CLI rejects an
explicit rule selection without a capture (exit 2), and tests cover
duplicate imported records.

Transfer `P-RUST-STRING-FORMAT-ALLOCATION` from native Source to
Compiler ownership, keeping its ID and advisory confidence. Remove
both AST append matchers, not the independent growing-prefix
rebuild or other allocation rules. Do not apply Clippy suggestions or
assume arbitrary custom append receivers have String semantics.
To include it, capture scoped Cargo JSON with
`-W clippy::format_push_string`, then select the same source and
`--cargo-diagnostics FILE`.

Exact source-only replay of 39 non-Product files selected by append
shape: 119 → 6 total observations. The 113 retired AST records across
33 files belong to the now compiler-owned category; the remaining six
are byte-for-byte identical finding objects. Six files had no native
append observation (test/build or other exclusions). This is a
source replay plus the seven-location typed Clippy witness, not a
claim that Clippy was run on all 39 packages. On the previous catalog the total stays 831: 219 source (149 ordinary
quality, 70 contract-review), 11 compiler imports and 601 owner review.
Refreshed main adds one unrelated owner-review entry
(P-MANIFEST-DEPENDENCY-DRIFT), so the merged total is 832, with 602 owner
review entries. No IDs deleted. Direct constant-regex
compilation in loops, clone-before-filter and redundant collection
boxing were also screened by source shape: no new applicable current
non-Product witness for a separate transfer; do not repeat without
new evidence or broaden by synthetic cases.

Seven focused tests passed (two native regression and five CLI
coverage/import/capture checks), as did strict Doctor Clippy and fmt.
Staged remediation and architecture guard passed. Strict delta of six
Rust files: zero new findings or AST failures, one matching baseline
finding omitted, exit 0 and byte-identical JSON at worker settings 1/4.
No owner code or CI workflow edits,
Product scans or manually dispatched full CI.

### Plan status and release boundary

| Phase | Current status |
| --- | --- |
| D00 | Baseline and inventory recorded; D00.3 quality-scope benchmark, report parity and full package evidence now recorded in the [Doctor acceptance result](#d09-independent-package-acceptance-ci--2026-12-24). |
| D01 / D02 | Binding and execution-root identity, source provenance, bounded CFG and reachability implementation slices exist and have package-test evidence. Complete phase/real-consumer acceptance is not recorded. |
| D03 | Local definitions, May/Must facts, transfer, bounded fixpoint and evidence slices exist; package tests run, but general production replacement and the two-real-consumer exit are not accepted. |
| D04 | SQL/validation previews and comparisons exist; recorded corpus found no confirmed new defect. Park the migrations rather than replaying the same inputs or switching producers without evidence. |
| D05 | Existing source-quality checks maintained in production; broader semantic migration and event/cache/authority experiments deferred pending real owner evidence and stabilized contracts. |
| D06–D08 | Separate Code Security classification, family coverage and taint analysis initiative; not enabled as a new production scanner. |
| D09 | D09.1–D09.5 shipped quality scope accepted at `f0ba9d7`: [final CI](#d095-self-contained-acceptance-evidence--2026-12-24) 691 passed/0 failed/6 ignored, corpus, scoped fmt/Clippy, PR-base and catalog receipt passed. Maintainer release decision is separate; future-redesign stress/security remains conditional. |

### Next actions, in order

1. #4923, #4924 and #4925 are integrated. Preserve concurrent catalog, source
   and dependency changes. Reuse verification only where the relevant
   exact inputs match; no additional parallel PR workflows, Product scans
   or full manual workspace CI.
2. Keep the active quality rule set frozen for the recorded acceptance revision.
   The named, reproducible packet above already covers catalog and compiler
   overlap accounting;
   scoped format/Clippy and remediation gate (final Doctor package suite
   passed at `f0ba9d7`);
   standalone/xtask/library and Git selector parity; JSON/CSV/Markdown/
   annotations/advisory-patch behavior, PR 0/1/2 outcomes, positive/negative
   controls, malformed and large-source cases, plus release wall time and peak
   RSS on representative non-Product inputs at 1/2/4 workers. Preserve evidence
   on matching inputs.
   Reuse existing fixtures, not the parked discovery sweeps.
3. Quality-scope D09 acceptance is recorded at `f0ba9d7`; retain
   the independent CI and exact-revision evidence. Do not equate this
   result with the full redesign. The next investigation is the external
   analysis coverage comparison (especially the configured Rust CodeQL
   run): compare concrete Rustok witnesses and controls, record tool
   ownership and gaps, and prioritize only Doctor-specific uncovered
   contracts. Ordinary maintenance continues for confirmed misses, false
   positives, reliability and measured performance cases; no duplicated
   rustc/Clippy/formatting checks or unproven domain assumptions.
4. Resume D01–D03 common flow acceptance and specific D04/D05 migrations
   only for concrete high-value cases the shipped scanner cannot handle,
   with two real consumers, equivalent behavior/precision evidence and
   controlled cutover. Code Security D06–D08 remains a separately scoped
   decision. Do not mark the full redesign complete based on the quality
   release.

### Provisional combined quality-scope acceptance — 2026-12-23

This is a local integration rehearsal, **not a merge, a full CI run or a
new release decision**. Main input `edab06929eda3a6185ad9772582aee7c7db10660`,
#4923 head `5897b643b59ec21fe122802fcaf5523577774820` and prepared batch head
`8db2e49af592a2e2d5333431239c2c25f57a7e5e` merged locally without conflicts
into trial tree `efe5a8da3934447f17e55cf28a4b211f6a5e4050` (local commit
`853401436d5df927ea27b5f719b3bafbf8bbb849`). Only nine Doctor-owned/catalog
files differ from the base; the tested executable source/test changes from
both branches and the latest main Cargo inputs, AGENTS and workflow are
retained exactly. No Product code or remote ref was edited for the trial.

Pinned Rust/Cargo 1.100.1, locked offline release builds of only
`rustok-doctor --bin rustok-doctor` on baseline and trial (same build profile,
cloud executor with nine visible CPUs). Alternating before/after on the same
real non-Product inputs, three repetitions per combination; the median elapsed
milliseconds and peak RSS KiB (process wait4) were:

| Scope / workers | Main ms / KiB | Trial ms / KiB |
| --- | ---: | ---: |
| Blog 289 files / 1 | 3808.9 / 25572 | 3154.8 / 25668 |
| Blog / 2 | 3209.4 / 30036 | 2755.0 / 29968 |
| Blog / 4 | 3326.4 / 37928 | 2837.8 / 38192 |
| Module Build Worker 9 files / 1 | 277.0 / 17180 | 353.8 / 17328 |
| Worker / 2 | 329.9 / 17252 | 609.1 / 17352 |
| Worker / 4 | 433.8 / 17252 | 434.0 / 17348 |

The short Worker timings varied substantially, so deliberately repeated seven
alternating runs per combination: wall ms main/trial 385.8/308.9 (1),
383.9/253.9 (2), 259.0/304.6 (4); corresponding median CPU ms
381.2/300.7, 369.4/244.8, 255.5/301.5. RSS remained within about 1%.
This does not establish a stable throughput regression or prove a general
speedup. The larger Blog sample showed no observed regression on this run.
Do not create a hard performance gate from these noisy, machine-specific
numbers. All repeated JSON reports were byte-identical within each binary
across worker counts. Blog findings 32→33, Worker 2→9, zero removed findings
and zero AST failures: exactly the previously documented eight additions.
The Core utility separately reproduced the ninth (0→1, no parse failures).

The exact trial release strict diff against the captured main checked six
Rust files and omitted six existing findings; zero new findings, zero parse
failures, exit 0, byte-identical JSON at 1/4 workers. Coverage: 220 source,
10 compiler, 594 owner-review, 70 source contract-review IDs. In an isolated
Git fixture, both binaries passed clean/positive/malformed PR outcomes 0/1/2;
JSON, CSV, Markdown and advisory patch bytes agreed across 1/4 workers,
annotations included the exact finding, staged findings were unchanged
by a different working-tree source, and a 3,501-line source retained
its last-line finding. No patch was applied or application source modified.

The actual locked debug xtask also built successfully on the same trial
source; its Doctor subcommand returned byte-identical JSON/exit outcomes
for the malformed, staged and large fixtures, and identical coverage and
strict combined-diff JSON to the release standalone executable. This checks
the actual entry point, not a substitute implementation.

Ten focused CLI regressions passed on the same trial source: eight
report-destination controls (unscanned Rust, manifests, Cargo.lock, Git
metadata, symlink/hardlink/dangling alias handling), failed compiler
diagnostics fail-closed, and Git snapshot report/baseline parity.
The full package suite remains the maintainer's check on the actual
integrated revision. No manual full CI dispatch.

At this checkpoint #4923 still has the successful Doctor job but fails
the independent migration-compatibility job (three pre-existing missing
backfill plan entries); do not bypass checks or edit another owner's
migrations. Keep this rehearsal as evidence, not an accepted main
revision. Integrate normally or have the maintainer resolve that
integration blocker, refresh main and recheck actual relevant inputs.
D00.3 and quality-scope D09 final acceptance remain open pending that
integrated revision, the maintainer's package result, and any fresh
owner-exemption/stress evidence needed by the agreed release scope.

## First internal release: code quality only

The shipped scanner and the long-term redesign have separate exit criteria.
The first internal release means a reproducible code-quality report and the
existing PR gate. It does not mean finishing all D00–D09, shipping Code
Security, or publishing to an external package registry. The existing
[scope decision](#scope-decision-code-quality-only) still governs.

### What Doctor is for

Doctor finds costly or risky shortcuts in code changes, including agent-written
changes, that make a build or a review look clean without solving the underlying
problem. Review any code, regardless of how polished it looks or whether it
already runs. Style alone is neither a reason to flag it nor a reason to
exempt it. Hold Doctor itself to the same correctness, safety and cost
standard. Prioritize three kinds of evidence:

- **Correctness:** a change discards an error or meaningful result, substitutes
  a success or default value for a failure, or removes a check the surrounding
  code relies on. Show the lost behavior, not just the presence of
  `unwrap`, `let _`, a fallback, or a lint allowance.
- **Performance:** a change shifts avoidable work into a hot path, repeats
  I/O or computation, or materializes much more data than the caller uses.
  Look for needless order-of-magnitude slowdowns (including 10–100× cases),
  not style polish or an assumed multiplier. Claim a slowdown only from a
  representative before/after measurement with the same inputs and equivalent
  required behavior. Without that measurement, report the extra work as a
  review lead, not as a timing claim.
- **Safety:** flag concrete, locally supported evidence that an existing
  protection or language/library guarantee was lost. Do not infer business
  policy, claim an application is safe from a clean report, or make the separate
  Code Security redesign a prerequisite for this release.

Report what changed, where it matters, and the supporting evidence. The
reviewer decides what to fix. Do not auto-rewrite scanned code or duplicate
what pinned rustc, Clippy, or formatting already report.

### What already works

- Standalone, library and xtask use the same scanner. The default CLI reports
  code-quality findings without editing source. Existing CI checks new findings
  on PRs: high-confidence blockers, advisory findings and incomplete scans
  have separate outcomes.
- The [historical PR replay](#production-rollout-replay-actual-pr-shaped-diffs)
  covered 16 diffs. The [snapshot and report matrix](#production-rollout-verify-report-parity-across-git-snapshots)
  covered staged and working sources, baseline filtering, report formats and
  entry-point parity. The [batch checkpoint](#production-rollout-verify-rule-batches-not-every-catalog-entry)
  distinguishes executable checks from owner guidance and records worker parity.
  Those results are evidence for their recorded revisions, not a release pass
  on the latest revision. No fresh Product run is required for this cut.
- The original verification and redesign notes below are historical. The
  toolchain subsequently ran both package suites and local focused checks.
  Do not read old environment blockers as the current status.

### Release gate, in order

1. **Freeze the default rule set.** Stop adding speculative checks, duplicates
   of Clippy and formatting, and isolated polish. Until the release decision,
   fix only confirmed defects that materially affect finding accuracy,
   reporting, reliability or a repeatedly observed performance bottleneck.
2. **Collect one acceptance packet on a named revision.** The maintainer runs
   the Doctor package suite; do not trigger full repository CI for this.
   Run a small Doctor-only or synthetic smoke covering catalog coverage,
   CLI/xtask parity, one- versus multi-worker output, Git selection and PR
   exit codes (0/1/2), malformed input and a representative wide source.
   Reuse existing fixtures and historical evidence instead of replaying every
   case or touching Product. Replay a small batch of real historical changes
   outside Product: pair a confirmed shortcut with an equivalent valid fix or
   intentional exception. Record what Doctor caught or missed beyond pinned
   rustc/Clippy, what it left alone, and which claims are unverified. Keep
   no-signal results in the plan rather than repeating the same search.
   Record the scoped format/Clippy/remediation
   results required by the [verification contract](#verification-contract) or
   the exact outstanding gap. Record one comparable release-build measurement
   (wall time and peak RSS by worker count); set a threshold only if supported
   by the data. Keep work at the level of release blockers.
3. **Make the go/no-go decision.** If the package suite and smoke pass, there
   is no known blocker in scope and remaining limits are explicit, mark the
   code-quality cut ready for internal use. Keep the existing PR gate; no
   automatic fixes or new blocking rules. Do not mark the full redesign done.

### First acceptance packet — 2026-12-20

Input main: `8d5622911d0432ae06d76224215cc65bd482ed59`. Rust 1.100.1 /
Clippy 0.1.100. This is a scoped acceptance step, not a release pass.

- **Real findings beyond Clippy:** in Forms `validation.rs` at
  `e34e8cd836c16f17b124d0d1e7872bca8981c698` the release scanner reports
  four fixed-arity validators that collect an unbounded split first. In
  Index admin `src/core.rs` at `8c065f548eaceb4e581e0989fcce0409afe0b639`
  it reports two filters that normalize the same search term inside the
  row predicate. No AST failures. The typed replay preserves the exact
  Forms date validator and Index table filter, with only the error and
  table-filter surroundings stubbed. Doctor reports both original shapes
  and neither paired control (bounded split and hoisted normalization).
  Default Clippy and the expanded `all/pedantic/nursery` profile with
  `needless_collect`, `manual_split_once`, `iter_count`,
  `manual_ignore_case_cmp`, `unnecessary_to_owned` and
  `iter_overeager_cloned` did not report the same costs. The length-only
  split/collect control still reports in Doctor and in expanded Clippy;
  that is the [already recorded overlap](../../../../docs/standards/logic-hygiene-patterns.md#verified-compiler-overlap),
  not new signal. No application files were edited.
- **Cost, not style:** both pairs returned identical results for the
  sampled inputs. Release-mode isolated medians (nine interleaved rounds)
  on date input with 32 delimiters: 0.749 → 0.145 µs; with 4,096:
  76.796 → 0.143 µs. A 5,000-row Index fixture with no query matches:
  672 → 429 µs. These are local input-specific measurements, not
  whole-application speedups. No new correctness or safety rule was
  validated by this cost-only replay.
- **Doctor itself:** release catalog coverage passed (220 source, 10 compiler,
  579 owner-review entries). A synthetic 72-file, 25,200-finding report
  produced identical JSON and Markdown with 1, 2 and 4 workers. Three runs
  per setting recorded Doctor-only median wall time / peak RSS of
  1.10 s / 34.7 MiB, 1.05 s / 38.0 MiB and 1.48 s / 44.5 MiB.
  Timing varied on the shared machine; these are observations, not a
  performance budget or evidence that more workers are slower in general.
- **Targeted smoke:** four CLI regressions passed: PR exit codes (0/1/2),
  Git snapshot and report parity, malformed staged UTF-8, and catalog
  completeness. Standalone and xtask JSON matched for the typed replay.
  The docs change passed the remediation diff and dependency checks with
  Cargo test/Clippy steps skipped. This is not a full package-suite result.
- **Release blockers:** Doctor-only fmt passed, but scoped Clippy with
  warnings denied returned five errors in `discovery.rs`: four ignored
  Git child-process cleanup results and one byte-slice lint. Review failure
  cleanup and preserve the primary error; do not make the gate green by
  disguising ignored results. The maintainer's full Doctor package suite
  on the release revision is unconfirmed. Keep the rule set frozen; this
  is a no-go for declaring acceptance complete.

### Acceptance follow-up: Git batch cleanup

Input main: `6e3edfb7ecb1dd26cbff74fe5f6712389d74f4ff`. Read and UTF-8 errors keep the source path and
original cause. The failed batch is discarded; a cleanup error augments
rather than replaces the primary error. Doctor stops the child before a
blocking wait so that unread stdout cannot stall the failure path. If
termination fails, a nonblocking exit check distinguishes an already
exited child from a process that could not be stopped. Normal completion
still closes stdin and checks the exit status before publishing a report.
No rule, gate, application code or CI workflow changed.

The five scoped Clippy failures in the packet above are resolved without
lint suppressions. Three unit tests check live/already-exited subprocesses,
a consumer error with a partially unread frame and preservation of the
primary error. Three CLI regressions check staged invalid UTF-8 (no partial
report), snapshot/report parity and staged hotspots. At this checkpoint
the full Doctor package suite still needed verification; see the
[release decision](#first-internal-release-decision--2026-12-20) below.

### First internal release decision — 2026-12-20

**Ready for internal use: code-quality scope only.** Accepted source:
`f2fb4367c634e0893f7e6d0e08abb3f0411d60d8`. The [existing RusToK Doctor job](https://github.com/RusTokRs/RusTok/actions/runs/50614113440/job/156177052225)
passed the full `cargo test --locked -p rustok-doctor` step and the
separate observation-only corpus step. No workflow was triggered for this
decision. The PR-only step was skipped on this push as expected; its
0/1/2 behavior was exercised by the targeted PR fixture above.

The accepted source contains the tested Git cleanup change
`59fcb338aff2125895682e2b8d41b933bd9c80e2`. Between those revisions,
Doctor, Cargo.toml, Cargo.lock, the toolchain and workflow files were
unchanged. The scoped Clippy and smoke evidence therefore applies to
this cut. Keep the existing PR gate and recorded rule limits; no auto-fixes,
new rules, external publication or claim of full D00–D09 acceptance.

### Post-release: leave literal split length-only to Clippy

The first acceptance packet recorded this overlap, not new native signal.
A typed replay on pinned Rust 1.100.1 / Clippy 0.1.100 confirmed the two
direct `split(...).collect::<Vec<_>>().len()` calls with a character and
a nonempty string delimiter. The default profile did not report them;
the expanded profile reported both as `clippy::needless_collect`. Neither
profile reported the fixed-arity split with separate part reads or the
whitespace join in the same fixture.

Doctor no longer duplicates those two literal length-only shapes under
`P-RUST-INTERMEDIATE-COLLECT`. Keep the condition narrow: it does not
remove other consumers or the fixed-arity and whitespace shapes. In a
standalone JSON replay the original four rows became exactly two: the
fixed-arity and whitespace findings remained at their original lines.
Four targeted tests passed. No new compiler adapter, lint level, gate,
application change or workflow.

### Maintenance: a multiline N+1 read missed by the lexical scanner

Input main: `d5f3ad09062b620315d5c7c0ed8704317d85cf03`. In the real
[Workflow fix `32a05230`](https://github.com/RusTokRs/RusTok/commit/32a052304040f9fef647313b956f3335e10d5890),
step history was loaded inside the execution loop via `.all(&self.db)` on
one line and `.await?` on the next. The original `P-BATCH-QUERY` line regex
missed this rustfmt shape. The fixed query batches execution IDs outside the
loop (N reads become one for nonempty input; this is a source-level I/O count,
not a measured latency multiplier). On the exact historical file the amended
scanner reports line 446; the corrected file and the explicit bounded
[SEO batch `0e476cc2`](https://github.com/RusTokRs/RusTok/commit/0e476cc24ee40ec7883bbd2e0ec9979e766fdb47)
are clean for this rule, with no AST failures. A typed reduced query-builder
replay compiled under pinned Rust, and default plus all/pedantic/nursery
Clippy did not report the repeated read (unrelated stub and documentation
warnings only). This does not claim measured database latency.

Extend the existing rule, not the catalog count or gate: use the existing
AST repeated-body boundary, a bounded 16-step query-chain walk, an explicit
qualified entity constructor, equality filters and a directly named database
handle. The terminal `.all` and `.await` must be split across lines to avoid
replacing or duplicating the existing single-line lexical check. Unknown
shapes, explicit IN batches, deferred async bodies and migrations stay out
of this new advisory. During exploration, broader `.one()` matching surfaced
`rustok-forum/src/services/topic_fork/implementation.rs:1099` and
`rustok-seo/src/services/meta.rs:210`; neither establishes avoidable I/O
because the reads are part of transaction-local mutation flows. Do not promote
that shape without a concrete owner-reviewed witness. The final scoped
Workflow/Forum/SEO scan covered 60/662/82 Rust files respectively, no AST
failures and no `P-BATCH-QUERY` findings; keep that negative result recorded
rather than reopening the same sweep. Two focused regressions, strict
Doctor Clippy, formatting and remediation diff/dependency checks passed.
No Product scan or application edit; no new blocking rule or helper-call
inference.

### Post-release: distinguish propagated errors from discarded values

Input main: `ccb141408606ef46e0f8c74ad3348ba04f2a9090`. A compiled Rust fixture reproduced two false
`P-ANTI-SWALLOW` findings: an unlabeled block whose tail propagates
a parse error and a parenthesized propagating expression. Project the
exact wildcard statement's offset from the AST, then recognize a tail
`?` through only transparent wrappers. An earlier `?` followed by
a separate fallible tail still reports. So do the first discarded call
when a second statement shares its line, closure calls, and labeled
blocks with alternative exits. This is not type resolution or general
flow analysis; the malformed-source lexical fallback is unchanged.

Pinned Clippy with `let_underscore_must_use` enabled reported the four
actual `Result` discards, not the two propagating tails. That typed
overlap is recorded in the catalog; the purpose of this change is to
remove misleading reports, not to claim an uncovered typed check.
Standalone JSON went from six to four findings. Six targeted tests
(including BOM/CRLF and shared-line controls), Doctor-only formatting,
and strict Doctor Clippy passed.

### Post-release verification checkpoint — 2026-12-20

The [existing Doctor job](https://github.com/RusTokRs/RusTok/actions/runs/50617831803/job/156188721614)
ran on `d249c0cc60bacd94cfb0da5792dd5e527ad81994` after both post-release fixes above.
The full package suite passed: **562 passed, zero failed, six ignored**.
Both new regressions passed by name, and the separate selected-corpus
step passed. The PR-only step was skipped on push; this verifies the
Doctor package, not the overall repository workflow. Nothing was rerun
for this checkpoint. The original internal release decision remains
pinned to `f2fb4367`.

**Next step: maintain the released scope.** Reuse this evidence when the
Doctor sources, dependency inputs and workflow are unchanged. Fix confirmed
wrong findings, missed material findings, or reliability regressions in
batches, each with a concrete case and a negative control. For uncovered
performance candidates, compare equivalent behavior under pinned Clippy
and measure representative input; do not introduce a new native rule on
a synthetic-only witness. Do not reopen known compiler overlaps, no-signal
checks, or deferred contract migrations. No fresh Product run is needed.

### Maintenance: preserve the branch boundary in discard review

Input main: `9ea75e4ccebeb74d628df19320d2e1882e7d1a42`. A compiled Rust
replay showed false `P-ANTI-SWALLOW` findings on `if/else`, `match`,
and nested mixed branches whose every tail propagates. Apply the existing
syntax-backed tail check to every explicit branch, with a shared budget
of 64 expression visits; absent else branches, unsupported or attributed
shapes, and exhausted budgets do not suppress a finding. If one branch
returns a separate unhandled `Result`, the finding stays. The existing
malformed-source fallback, compiler-overlap decision and report gates are
unchanged. JSON went from five findings to the two actual typed discards,
which opt-in Clippy already reports. Six targeted tests passed, including
the shared-budget case. No application source or CI configuration changed.

### Maintenance: keep report destinations out of Rust source paths

Input main: `b6bcc728c6784ff55b12dcd516e49a6036a8d8c2`. A focused CLI
regression demonstrated that a narrow `--path` scan accepted an unselected
`.rs` file as a CSV destination and returned success, both directly and
through a symlink. A report must not create or replace Rust source merely
because it was outside the selected targets. Validate the supplied and
resolved destination extensions before any report is opened, preserving
existing manifest, source-identity and output-alias checks. Normal report
paths remain supported. Both new CLI regressions failed on the input source
and passed after the correction; five existing report controls passed as
well. Doctor-only strict Clippy and formatting passed. No rule, gate,
application source or CI workflow is changed.

### Deferred, not release blockers

The D01–D03 binding/CFG/data-flow machinery has internal slices and focused
evidence, not a complete replacement for the shipped scanner. D04–D05 rule
migrations and product-contract checks remain deferred absent the required
evidence and stable owner contracts. D06–D08 Code Security is a separate
initiative. D00.3 and D09 track broader acceptance and performance evidence;
close only the parts actually verified, not the entire phases by implication.

### Maintenance: distinguish metadata preflight from a streaming byte bound

Input main: `8dd275f343755cabce489f25f9e6777cea8b7d79`. The real
[Modules fix `962c5c70`](https://github.com/RusTokRs/RusTok/commit/962c5c7040e40fb85ef94a249952b92e6821c941)
added a running byte-count check before appending each chunk to a source-object
buffer, rather than relying on the earlier metadata length check (the explicit
64 MiB owner ceiling). The existing direct `read_to_end` scanner did not report
the manual loop. In the exact historical files, `P-RUST-FULL-STREAM-BUFFER`
changed from zero to one at the old append (line 677); the corrected file
retains zero and both parse. A reduced typed file-reader replay compiled on
pinned Rust; default and all/pedantic/nursery Clippy report no missing running
bound. Expanded Clippy reports unrelated Result docs and integer-conversion
warnings on both versions. This is a bound check, not a timing claim.

Add a narrow advisory to the existing rule: same metadata/reader/Vec binding,
explicit preflight return, capacity derived from the checked length, immediate
awaited read, EOF break and slice append; optional checksum update only. A
bounded local statement window and the strict loop shape exclude unknown
intervening operations, a different reader, streaming digest-only paths and
loops with extra guard/state statements. No general stored-reader or limit
inference. On the current Modules snapshot, 429 Rust files parsed without
failure and yielded zero findings for this rule; do not repeat that sweep
without new evidence. Two focused regressions (new shape and existing stream
checks), scoped strict Clippy, formatting and remediation diff/dependency
checks passed on the recorded input. No Product scan or application edits,
no new blocking rule or Code Security expansion.

### Maintenance: metadata preflight before a qualified whole-file read

Input main: `3e8b2c7136ad8b8a1b559b75c8c128475c820d3a`. In the current
`crates/workers/rustok-module-build-worker/src/runner.rs`, three independent
read paths enforce a metadata size ceiling but subsequently read to EOF:
isolation attestation (919, 16 KiB, fresh local standard file plus UFCS
read), OCI receipt (955, 8 KiB, qualified Tokio read), and scenario (1016,
512 KiB, qualified Tokio read). These are concrete source-review leads, not claims of a
currently reachable race or runtime failure under owner isolation. The
scanner rebuilt from the exact input source reports zero for this file;
the new observation reports exactly those three lines with no parse
failures. The new targeted regression fails against the exact input
scanner (zero instead of four expected fixture observations).

A reduced typed standard-file replay reproduces the distinction without
depending on a race schedule: after checking a one-byte file against a
1 KiB ceiling, grow it to 2 MiB, then read it. The whole-file helper reads
2,097,152 bytes; a reader limited to ceiling plus one consumes 1,025 bytes
and rejects the extra byte. Pinned default Clippy produced no diagnostics,
and expanded all/pedantic/nursery Clippy produced only two unrelated Result
documentation warnings. No latency or production exploit claim is made.

Reuse `P-RUST-FULL-STREAM-BUFFER` as an advisory: the same simple path
binding, qualified std/Tokio metadata and whole-file read (or exact
standard File::open / empty Vec / UFCS read_to_end), immediate error
propagation and one to three adjacent returning metadata guards with
a visible size ceiling. Bound the condition walk to 16 nodes across
guards. Unknown/intervening operations, distinct paths, non-returning
conditions, arbitrary stored readers and bounded take adapters are not
promoted. Direct helper calls without an explicit preflight are not
newly reported. No new rule, automatic fix or gate change.

On the current input, the complete build-worker scope (9 Rust files)
yielded precisely the three observations above; the Secrets scope (4 files,
including the bounded reader introduced by `5f81e9ab`) yielded none.
Both scopes parsed without failures. Record that negative result; do not
reopen the other whole-file helper calls without a new witness. No Product
scan or application code changes. The new fixture checks both sync and
async forms, including a taken reader, different path, unknown operation,
absent limit and opaque condition as controls. The prior manual-loop
regression remains green. Scoped formatting and strict Doctor Clippy
passed, as did the staged remediation diff/dependency guard. The strict
new-findings scan of the three touched Rust files returned zero findings
and zero parse failures.

### Maintenance: review blocking I/O hidden one call away

Input prepared branch: `1f7d868cfb39dd0a2272d73f8ddc5f2a1205be3c`
(main input `3e8b2c71`, refreshed main `350d4e56`). The current
Module Build Worker calls synchronous private helpers from asynchronous
methods and a destructor. The new observations are at these actual call sites:

- `materializer.rs:75`: `prepare_empty_cache` performs synchronous file creation.
- `materializer.rs:168`: `validate_materialized_cache` walks a directory tree,
  checks metadata of up to 65,536 entries, then returns to the async worker.
- `policy.rs:137`: `inspect_metadata_document` performs synchronous filesystem
  checks while inspecting Cargo metadata.
- `source.rs:95`: `remove_owned_job_directory` may recursively remove a
  workspace from Drop; the owning thread and cleanup cost need review.

These are source-level review leads, not a claim that any particular worker
has stalled in production. In a reduced typed replay on pinned Rust, one
poll of an async function synchronously traversed 4,096 temporary file
entries before yielding control (about 70 ms in that single isolated run,
not a production latency or general multiplier). Default Clippy emitted
nothing; expanded all/pedantic/nursery Clippy emitted only an unrelated Result
documentation warning. No new rule: extend `P-BLOCKING-IO-IN-ASYNC` and
`P-RUST-DROP-BLOCKING` with the same heuristic AST confidence.

Restrict the analysis to a direct, unqualified invocation of one private
synchronous root-file helper, with matching argument count and an explicit
standard filesystem call (qualified std::fs or a visible root std::fs import).
Exclude local items/imports, potential binding shadows, conditional
statements, unresolved import paths, nested/deferred closures or async
blocks, and transitive calls. Limit each scope to 4,096 visits and skip
files without a filesystem spelling. The message identifies the helper
without embedding unstable source line numbers. No general call graph,
receiver type or business contract inference.

The exact input scanner produces zero findings on Module Build Worker
(9 Rust files), and fails the new fixture (no async helper observations).
The amended scanner yields exactly the four observations above, all
heuristic AST. Three negative controls:
Secrets (4 files, corrected mounted-secret blocking boundary),
artifact-runtime source (1 file, corrected fingerprint blocking boundary)
and Content Portability (12 files, tokio::fs import) produce none for
the two rules. All files parsed. Do not repeat these clean checks without
new evidence. Two new focused regressions and three existing async/Drop
controls passed, and the strict new-findings scan of three touched Rust
files returned zero new findings and parse failures. Scoped strict Clippy, fmt and staged
remediation diff/dependency checks passed. Main advanced to `5fa79b77`
with catalog additions and a Cargo.lock change; the worker evidence and
Doctor executable sources remain unchanged. Reconcile and verify those
inputs when the sequential integration branch is refreshed. Product
untouched; no automatic fixes, rule IDs or gate thresholds added.

### Maintenance: review quadratic ordered Vec deduplication

Input prepared branch: `0f38d2ae6ee153da65fe40e81ffd677d0efa7edc`;
current source reference `82edc81718e35b43b7560c08a7bde546ff9dc12a`.
Two real code paths use linear membership over a growing Vec:
`crates/libs/rustok-core/src/utils/mod.rs:252` (generic ordered dedup
also clones accepted values into a second Vec) and
`crates/modules/rustok-blog/admin/src/core/commands.rs:31` (ordered tag
dedup after CSV parsing). The Blog admin caller parses the tag string
before sending it to the owner. The generic helper's Eq + Clone
contract does not guarantee Hash; do not blindly change its public
bounds or Clone semantics. No current hot-path caller of that generic
helper was established in the inspected references.

A pinned optimized typed replay of the actual Blog CSV normalization
(trim, skip empty, first occurrence order) compared the original loop
and a borrowed string membership index, asserting equal ordered outputs
including empty, repeated and Unicode inputs. Median of nine runs on
distinct synthetic tags: 10 tags, 610 ns vs 824 ns (index slower);
1,000 tags, 12.01 ms vs 0.153 ms (~78x);
8,000 tags, 284.25 ms vs 7.16 ms (~40x). The original performs up to
499,500 and 31,996,000 equality checks respectively. These are local
replays of equal outputs, not a production latency or typical tag-list
claim. Default pinned Clippy was silent; expanded all/pedantic/nursery
Clippy produced only three unrelated must-use suggestions.

Extend the existing `P-RUST-SLICE-MEMBERSHIP-IN-LOOP` advisory. Admit only
an adjacent fresh mutable Vec and a direct for loop over a local input
or simple call result, with exactly the negated membership guard and
the push of that same item. Also admit the witnessed two fresh Vecs
with a clone into the membership Vec and move into ordered output.
Exclude fixed arrays/ranges, conventional constant names, indexed
collections, different operands, additional loop work or a visible
running bound. Do not infer input cardinality or mandate hashing.
The separate slice and captured-lookup shapes are unchanged.

The exact input scanner reports zero on both witness files and fails the
new regression (zero rather than two expected observations). Core utils
(1 Rust file) and Blog admin (45 files) each produced exactly one new
heuristic AST observation. Profiles (37 files), RBAC GraphQL
(7 files) and Modules governance (42 files) produced none, with no
parse failures; examples with bounded handle/permission/stage
normalization and fixed fallback input were not expanded. This is a
negative scoped result, not a reason to repeat those searches. The new
fixture and two existing algorithm/lookup controls passed; scoped
strict Clippy, fmt and staged remediation diff/dependency checks passed. Strict new-findings over two changed Rust
files returned zero new findings and no parse failures. Main advanced
to `3fade78d` without changes to the relevant source, evidence, catalog
or toolchain/dependency files since `82edc817`; recheck on integration.
No Product scan or application code edits, no new rule, gate or
automatic rewrite.

### Maintenance: distinguish an encoding failure from an empty JSON entry

Input branch: `e48863190ecf3800618e2dac21618a5e5f0c0c7e` (the prepared stream
maintenance commit). In real [Fly change `032dc7e9`](https://github.com/RusTokRs/RusTok/commit/032dc7e975ee2356fd03c28ad331b900441e0e62),
two schema-mirror entries formerly fell back to empty arrays when
`serde_json::to_value` failed. The corrected export retains explicit diagnostics.
The exact old file went from zero to two `P-ANTI-SWALLOW` observations (84/88);
the corrected file stays clean for the rule. A pinned typed replay using an
intentionally error-returning `Serialize` implementation verifies that the
fallback inserts null/empty array and the propagated result retains the error.
Default and expanded all/pedantic/nursery plus `or_fun_call` Clippy reported
only an unrelated vector-initialization idiom, not this discarded failure.
The replay does not establish that the historical concrete serializer failed
at runtime.

Extend the existing advisory only for qualified `serde_json::to_value` directly
inserted/pushed with `.unwrap_or_default()`, `Value::Null`, or
`Value::Array(Vec::new())` (including a flat tuple entry of at most four
members). Do not infer handling inside other calls, arbitrary `unwrap_or`
values or diagnostic closures; do not revive the compiler-owned eager fallback
allocation lint or the deferred decode/business-contract checks. On main
`275354f2673a42dcccf5ed2a2e4cdf94cf193a59`, two source review locations remain in
`crates/ui/fly/src/snapshot/diff.rs:56,71`: encoded page/component entries can
be replaced by null. Their derived serializers use ordinary JSON-compatible
field shapes; runtime reachability of an encoding failure was not established.
The existing `model.rs` String fallback control stays quiet, as does typed
`Value` presentation through `to_string`. No app edits or automatic fixes;
report for owner review, not as a confirmed runtime failure. Leave the separate
Modules row-decoding and other owner-contract fallbacks out of the rule.
The new focused regression, six existing discard controls, scoped strict
Clippy, formatting and remediation diff/dependency guard passed.

### Combined maintenance candidate — 2026-12-23

Tested main input: `c437c675e25bffb964890ba47ebc32c9f95861b9`. Rather than
open another independently queued full PR workflow for each fix, compose the
four already-reviewed Doctor changes in a separate candidate branch:
[report destination guard](https://github.com/RusTokRs/RusTok/pull/4920)
(`0ed817f8`), [multiline per-item query](https://github.com/RusTokRs/RusTok/pull/4921)
(`78c51d1d`), metadata-only stream accumulation (`e4886319`) and discarded
JSON entry encoding (`74f8b8e5`). All four cleanly cherry-picked onto the
refreshed main with no conflict; concurrent catalog additions were retained.
The tested change boundary is the Doctor crate and the canonical catalog,
not Product, other owner code, workflow, or dependency changes.

- Existing PR job evidence is independent: #4920 Doctor 566 passed / 0 failed /
  6 ignored, #4921 Doctor 565 passed / 0 failed / 6 ignored. Both strict PR
  checks found zero new findings. At the time of the original candidate, both PRs were open and their separate
  migration compatibility checks failed because Blog backfill contracts 15, 35
  and 36 refer to absent plan entries. The same three entries still appear in
  the current contract; do not change migration history or bypass approval in
  a Doctor patch.
- Combined local strict PR-equivalent command against the exact base saw seven
  changed Rust files, nine baseline findings omitted, zero new findings and
  exit 0. JSON with one and four workers matched byte for byte; no AST parse
  failures. Catalog coverage exited 0: 220 native source rules, 10 compiler
  imports, and 590 owner-review entries. No new executable rule IDs.
- Focused combined regression results: nine CLI cases and eleven hygiene
  cases (20 total) passed, including all four new regressions, source/report
  safety controls, snapshot parity, strict outcomes and existing discard
  controls. Combined scoped strict Clippy, formatting and staged remediation
diff/dependency guard passed. This is not the full Doctor suite or overall
CI status.

Integration result: [PR #4922](https://github.com/RusTokRs/RusTok/pull/4922)
superseded #4920 and #4921 (closed without individual merges).
The consolidated [Doctor CI job](https://github.com/RusTokRs/RusTok/actions/runs/51286322049/job/158426102602)
on head `d12a3c45643f1211b632b008967b221a5b62f25e` passed 569 tests with
0 failures and 6 ignored; the strict PR scan returned zero new findings.
Independent repository checks failed, including the same three Blog migration
contracts. The maintainer manually merged #4922 as
`a36cedc1b21fc462e7583bcc58801cd597a61f25` and removed its head branch.
The merge retains the tested Doctor source; concurrent Cargo.lock and catalog
changes mean the job is evidence for its recorded SHA, not a fresh run on
the merge. The first internal release remains pinned to `f2fb4367`.
Existing no-signal and Clippy-overlap results remain parked.

### Maintenance: preserve Git metadata and Cargo lockfiles during reports

Input main: `a36cedc1b21fc462e7583bcc58801cd597a61f25`. A reproduction
in an isolated Git repository showed a successful CSV report overwriting
Cargo.lock and the Git index; subsequent Git status failed with a corrupt
index. The three focused CLI regressions fail against the input Doctor
binary (exit 0 instead of 2). Complete the existing report destination
preflight rather than adding an application diagnostic: reject lockfile
names, .git paths and destinations within the resolved per-worktree and
common Git directories before any report is opened. Cover direct names,
symlink aliases, separately located Git directories, a linked worktree's
shared configuration, missing destinations and normal reports. Preserve the
existing manifest, Rust-source, hard-link and output-alias checks. All
eight targeted report-output regressions and four existing output/snapshot
controls passed (12 total). Refreshed against main
`5ed698766e40aa72b05d697fddc9e914e125b034`; Doctor, catalog, dependency,
toolchain and workflow inputs were unchanged from the tested base. Local
strict new-findings scan: two Rust files, five matching baseline findings
omitted, zero new findings or parse failures, exit 0. Scoped strict Clippy,
formatting, and staged remediation diff/dependency checks passed. No
application code, new diagnostic, gate threshold, workflow or dependency
change.

## Resume here

- Active scope: **code quality only**. Apply the
  [current scope decision](#scope-decision-code-quality-only) before choosing
  work from this plan. The default scanner is in internal maintenance;
  start with the [post-release verification checkpoint](#post-release-verification-checkpoint--2026-12-20).
  Contract-dependent migrations and experiments remain deferred.
- D00.1, D00.2 and D00.4 are recorded. The internal release has scoped
  parity and benchmark evidence above, but the wider D00.3 acceptance
  remains incomplete. The older execution-environment blockers below are
  historical; they are not the current release status.
- D01.1 implementation slice: binding table and bounded single-root Syn
  traversal implemented with unit fixtures (not executed). Local paths,
  parameters, receiver, let/let-else, for/match/if-let/while-let and conditional
  or opaque shadows are modeled conservatively.
- D01.2 implementation slice: syntactic value/read-or-move, direct write,
  compound read/write, borrow and projected-place occurrences plus direct
  local transfer candidates are recorded; focused tests added, not executed.
- D01.3 implementation slice: independent root discovery, conservative
  capture provenance and aggregate traversal/pattern budgets implemented;
  four focused fixtures added (not executed).
- D01.4 implementation slice: shared cfg policy, test-only root/statement
  exclusion, optional access/root provenance, checked source byte mapping
  (BOM/shebang/Unicode/CRLF), with four new fixtures (not executed).
- D01.5 focused review: corrected cfg-local scope identity and bounded
  test-only predicate descent; three regression fixtures added, not executed.
- D02.1 initial implementation slice: bounded graph representation, entry/exit,
  normal/cfg/unknown-exit edges and straight-line AST lowering; four fixtures
  added, not executed. No external graph dependency.
- D02.2 implementation slice: explicit if/else, short-circuit conditions,
  let chains, match/guards, let-else, return and question-mark edges;
  five regression fixtures added (not executed).
- D02.3 implementation slice: loop/while/while-let/for, labeled blocks,
  break/continue, literal conditions, backedges and iterator alternatives;
  five regression fixtures added (not executed).
- D02.4 implementation slice: forward/reverse adjacency, budgeted reachability
  and focused structural dominance queries; four regression fixtures added
  (not executed). Existing CFG tests now use the common traversal.
- D02.5 source review: calls/method calls lower operands before unknown call
  effects; direct syntactic assignment lowers RHS before write; lowering work
  includes skipped statements/arms. Four regression fixtures added, not executed.
- D03.1 implementation slice: root-local AST identity links between binding
  occurrences/declarations and CFG nodes, bidirectional definition/use indices,
  bounded reverse reaching-definition queries, explicit unreachable, unmapped,
  unresolved and unknown-effect outcomes. Six fixtures authored, not executed.
  Input main: `e72e51cf05246cacf4c92baabb77cd1e9b4d8a3d`.
- D03.1 file integration: reuse the discovered binding roots and their AST
  bodies without a second binding pass; preserve root metadata and typed
  failures. Shared file-wide lowering/node/edge/query budget complements the
  existing binding traversal budget. Three additional regression fixtures
  authored, not executed. Input main: `5712ba36765862275b923f8ffa186aee69d70f9d`.
- D03.2 implementation slice: sparse reachable/unreachable states, bounded
  origin alternatives with absorbing widening, flat constant lattice and
  definition-keyed may/must evidence; unknown reachable inputs weaken must
  proofs without discarding positive may evidence. Reaching-definition links
  project into the origin domain. Six new fixtures and one extended D03.1
  fixture authored, not executed. Input main: `1efd5cda0b71ad4525c1ea60bcb4af9adcab0866`.
- D03.3 initial transfer slice: bounded syntactic literals, direct local
  copy, conservative clone candidates, local may-alias facts and mutation/
  escape/scope-exit transfer primitives. Seven focused fixtures authored, unrun.
  Input main: `c70968145d9a9f23b80ce1cfd28dffc9d5ce6815`.
- D03.3 CFG adapter slice: precomputed definition-to-transfer mapping,
  direct local borrows and shared AST scope identities; edge-local cleanup
  for fallthrough, break, continue and return. Unknown calls and unsupported
  mutations conservatively widen facts; precise escape/call summaries remain
  unsupported. Five focused fixtures authored, unrun. Input main: `7cb4beb1024e7d14f875551e3a659e314bbd1851`.
- D03.4 initial solver slice: deterministic deduplicated forward worklist,
  incoming sparse states, node/edge transfer application, root/file visit and
  abstract fact-work budgets, aggregate retained-entry ceiling and atomic
  failure results. Five focused fixtures authored, unrun. Input main: `8a5f71856296666504b9811000007f0141cb1781`.
- D03.4 review slice: assignment kills no longer depend on sparse entry
  presence; widened or missing alias observers propagate invalidation to
  dependent aliases. Alternate LIFO fixture compares completed states with
  FIFO. File result retention bounded to 524,288 entries in addition to
  per-root ceilings; unavailable roots consume file work. Four regression
  fixtures authored, unrun. Input main: `fed3b3b529d757e0f9710f3392d04ceaa8508bc2`.
- D03.5 initial evidence slice: on-demand root-local definition and direct
  transfer sites, possible invalidation barriers, rule-selected structural
  guard candidates and sink byte ranges. Eight supporting sites maximum;
  ambiguity, unknown provenance, truncation and query exhaustion are explicit.
  Six fixtures authored, unrun. Input main: `a5a7e58060ce01ebbd112db7fab7beff3cf6ab0e`.
- D03.5 integration slice: file solutions borrow their exact analysis owner;
  evidence requests require a completed root, preserve optional and incomplete
  file coverage, and reconcile syntactic sites with bounded solver origins.
  Widened origins remain explicit; unavailable and unexamined roots do not
  produce evidence. Four fixtures authored, unrun. Input main: `96e658b78a73db2dc387a062a43649c1efe55985`.
- D03.6 initial stabilization slice: opaque replacements retain bounded
  positive candidates as May; local copies preserve unknown provenance,
  borrows preserve possible target evidence, and aggregate joins charge
  property growth against the remaining allowance. Scope metadata lowering
  charges before allocation. Five regression fixtures authored, unrun.
  Input main: `bb3406a0371a85a343fa0a24e1c7c416cdbefaf1`.
- D03.6 follow-up stabilization slice: one root-local barrier classification
  is reused by reverse links, forward transfers and diagnostic provenance;
  unmapped patterns and unresolved writes cannot silently preserve facts.
  Parenthesized direct local assignments use the same AST identity in both
  lowering and binding links. Four fixtures authored, unrun. Input main:
  `912c4f1a6a603406e70ac2afc940d372b8b90933`.
- D04.1 initial implementation slice: a neutral completed-call projection
  feeds a fixture-only SQL producer for direct format macro arguments to
  execute_unprepared. It reuses the lexical format classifier and rule ID,
  preserves original sink/format byte ranges, and excludes detached CFG calls.
  Five fixtures authored, unrun. Public findings still come only from the
  lexical producer. Input main: `24dd8a9d63cac4a1e96438bdd44c10418f9fa3f0`.
- D04.1 value-facts slice: generic rule-owned RHS classifiers seed May
  properties on existing definition IDs before fixpoint iteration; direct
  selected call arguments query the exact resolved operand state. SQL format
  origin ranges survive assignments, copies, borrows, clone candidates and
  branch/loop joins, and literal replacement resets the destination. Four
  regression fixtures authored, unrun. Input main: `6540b4f85fc897aa361577edc2a212735bc12c35`.
- D04.1 append slice: rule-selected direct push_str and += candidates
  add positive properties to the resolved receiver. Direct format seeds use
  separate root-local mutation-site identities (never Must or reaching
  definitions); local fragments retain their original property origins.
  Compound assignments preserve opaque control-flow/effect boundaries.
  Four regression fixtures authored, unrun. Input main: `3f3a256ff62d885260cb85f9523b0aabb23f75b1`.
- D04.1 alias-append slice: bounded positive syntactic reference edges
  survive precise-alias weakening and join across modeled branches. Selected
  appends propagate May evidence across the observed local reference
  component, with metered work, atomic failure on component limits, and
  pruning on scope exit/replacement. This is not a complete alias model or
  permission for strong updates. Five regression fixtures authored, unrun.
  Input main: `05bf5f9d84a4578268135c7ab35b77f475535c2d`.
- D04.1 clear/format slice: a rule-owned reset contract admits direct
  locals explicitly annotated with absolute std/alloc String types for
  clear(), including qualified clear(&mut local). Other clears preserve May
  evidence; branch joins retain uncleared alternatives. The preview parses
  format arguments with Syn and examines decoded templates, escaped braces,
  captured names and named width/precision. Unsupported templates mark the
  preview incomplete. Five regression fixtures authored, unrun. Input main:
  `2db346e27b5f02753d28001b0877b1cab0492d00`.
- D04.1 static-replacement/parity slice: rule-owned classification
  distinguishes opaque, positive and independent RHS results. Absolute
  std/alloc format macros replace destination candidates without importing
  unrelated local evidence; shadowable macros remain conservative. The
  fixture comparison uses the actual legacy finding pipeline and reports
  shared/legacy-only/preview-only lines, preview sink multiplicity and
  incomplete status, without publishing preview diagnostics. Six fixtures
  authored, unrun. Input main: `297ff79e79de6179ff5a7f8846553b65f16a7fd4`.
- D04.1 parity coverage slice: the existing production scan exposes
  SQL scope eligibility to the fixture comparison through a no-op-by-default
  observer; path/test/migration filtering is shared without changing public
  findings. Excluded preview lines, optional roots and split dot/method
  anchors are reported separately; skipped optional local operands mark
  projection incomplete. Five regression fixtures authored, unrun. Input
  main: `3eada3e3b62a92e70edd78daf0cf48170f40968f`.
- D04.1 conditional reconciliation slice: exact resolved operand identities
  remain usable on CFG-enabled paths; unresolved selected local operands mark
  the projection incomplete instead of implying absence. Append/reset and
  assignment sources use the same resolved identities. Root-local optional
  call identities distinguish nested cfg calls from unconditional ones.
  Four new regression fixtures and one revised fixture, unrun. Input main:
  `be7ca0117ae0027e8aa6fb0b9e83147f025672bf`.
- D04.2 initial check-then-unwrap slice: a neutral completed-root
  guard/receiver projection compares exact root-local binding and singleton
  candidate definition identities at operand nodes, requires structural
  condition dominance, and distinguishes true/false/merged branch outcomes.
  Fixture-only P-CHECK-THEN-UNWRAP candidates retain guard/sink source ranges
  and uncertainty. Changed definitions and shadowing do not pair; unresolved
  or ambiguous receiver provenance marks incomplete. Five regression
  fixtures authored, unrun. Input main: `bfaf5a1ab1be4e40bc41465a8d2aad828cfe6fb4`.
- D04.2 predicate/outcome slice: lower the operand of Not before its opaque
  operator effect; recognize conventional is_some/is_none/is_ok/is_err and
  bounded negation syntax in the rule-owned selector. Branch outcome uses
  exact edge exclusion dominance, not shared-successor dominance. Explicit
  return nodes retain AST identity; fixture-only inverted-result candidates
  compare conventional predicate polarity with Ok(())/Err returns on
  dominated paths and the checked local's candidate definition at exit.
  Six regression fixtures authored, unrun. Input main: `734bb1385a9855ce31ec0b3b0d562914b2f96575`.
- D04.2 result lifecycle slice: root-local semicolon expression identities
  and wildcard binding nodes distinguish direct discard from nested operands,
  propagation and returned values. Await lowers its operand before an opaque
  suspension boundary. A fixture-only named-validation projection checks
  definition identity, dominance and modeled consumers on routes to explicit
  or direct root-tail unit success. The existing predicate-name classifier is
  reused; no type/return-contract or enforced-validation proof is asserted.
  Six fixtures authored, unrun. Input main: `130111b962e8168aac755c8e585aa6c01106e017`.
- D04.2 target identity slice: if false continuations and propagated Try
  sites retain exact AST identities. The fixture projection pairs narrow
  rejecting guards and operation operands using local identities,
  singleton definition candidates and structural dominance; directly
  observed reference overlap suppresses mismatch candidates. Different
  bindings do not prove distinct objects, and operation ordering does not
  determine precondition versus postcondition semantics. Six fixtures
  authored, unrun. Input main: `3683103c18b04e9d5bb323fc7ca3a78dec97579c`.
- D04.2 invalidation slice: root traversal records direct unconditional
  same-scope shadow predecessors. Fixture-only validation-result replacement
  pairs a selected declaration with a boolean replacement using incoming
  definition identity and suppresses candidates with possible intervening
  reads. Direct rejecting guards pair with explicit literal or different-local
  target replacements dominating a propagated mutation; possible fresh
  checks suppress stale candidates. Five fixtures authored, unrun.
  Input main: `4d70d6c2d86523b9b4a4c05ed0262b50a448b6f6`.
- D04.2 reconciliation slice: named rejecting decisions recover the
  selected declaration and original validated operand via definition identity;
  the old version must precede the explicit replacement and the rejecting
  continuation must dominate the mutation. Fixture comparison projects all
  eight rule IDs to legacy-oriented line anchors, preserves multiple
  witnesses and separate exclusions, and retains parse/coverage failure.
  Existing scanner eligibility is observed independently for SQL, lexical
  guard and AST file rules. Five fixtures authored, unrun.
  Input main: `0aa30197ccd79a023dd05bd46700d06317774ad8`.
- D04.2 hardening slice: reject same-static-definition guard/operation
  pairs when a modeled path can reexecute that definition without revisiting
  the relevant check; keep rechecked loop candidates advisory. Hidden
  consumer boundaries on routes from a validation declaration to a
  replacement or success now suppress narrow unconsumed candidates and
  mark coverage incomplete. Unit tuples are explicit non-opaque evaluation
  nodes. Five regression fixtures authored, unrun. Input main: `325d5c1b3d9ef0ff9927a6965aac90cf5a933a02`.
- D04.3 first comparison slice: shared test-only legacy observation for
  SQL and all eight validation rules; deterministic rule/line keys,
  partitioned legacy coverage, excluded candidates, witness multiplicity,
  SQL conditional and split-anchor metadata. Missing legacy keys in an
  incomplete producer are unassessed rather than confirmed differences.
  Three focused fixtures and an explicit ignored selected-corpus runner
  authored, unrun. Input main: `9c425e0ad1ed734e6b61edb7314064c426807ff3`.
- D04.3 evidence/baseline slice: retain original source/sink byte ranges
  with projected rule/line keys and exclusions. Possible anchor-only
  pairings remain review hints, never merge missing/added diagnostics.
  Lexical sync-lock-across-await baseline identity excludes only its
  recognized acquisition-line provenance, retains guard name and existing
  occurrence accounting; public message and other rule causes unchanged.
  Add Auth lifecycle, Outbox migration and Taxonomy owner sync to fixed
  corpus (eight files; production positives not yet measured). Three
  regression fixtures authored, unrun. Input main: `9cef45cb75742e6bb3c038fccf6ee1e8cd18fa35`.
- D04.3 SQL semantic reconciliation slice: explicit positional/named
  argument accounting, implicit capture and width/precision references,
  bounded standard specification grammar, missing/unused/duplicate
  argument rejection and conservative unsupported-template coverage.
  Only absolute owned plain static formats opt into evidence reset;
  borrowed or nonplain static expressions retain possible prior evidence.
  Four regression fixtures authored, unrun. Input main: `2d41425a66bbf45d943438029a42a7239934079d`.
- D04.3 validation scope slice: preserve conditional root and selected
  expression identity in validation candidates and the unified report,
  separately from uncertainty and excluded paths. Existing SQL call
  metadata uses the same bounded traversal index. Test-only roots remain
  excluded; endpoint metadata is not complete conditional provenance.
  Three fixtures authored, unrun. Input main: `57bb92e308924b340ed0d3284cb1cc00f213cea5`.
- D04.3 fallback rehearsal slice: guard queries check dominance before
  return-state lookup and continue after unavailable origins. Replacement
  candidates retain statement-start anchors separately from RHS evidence.
  Test-only per-rule producer rehearsal requires explicit approval, exact
  observed parity, complete coverage and no conditional or multiple
  witnesses; otherwise legacy owns the entire rule for the file. Four
  regression fixtures authored, unrun. Input main: `2f3007da4ef6a1f303526f173e4641c7ab83057b`.
- D04.3 final corpus reconciliation slice: preserve direct if-token anchors
  for inverted Result guards and outer parenthesized discarded-statement
  anchors without replacing underlying expression evidence. Two regression
  fixtures authored, unrun. Extend fixed corpus to twelve files with Outbox
  consumer, drain, receipt and replay sources (including test-scope and
  static SQL controls); known production positives are not yet measured.
  Print a deterministic nine-rule summary alongside per-file witnesses;
  counts are observations, not approvals. Input main: `f69ffa7f7d4e5d444ed29d581ed62044799354b1`.
- D04.3 positive coverage and acceptance-gate slice: add one exact shared
  legacy-positive fixture per migrated rule (nine cases with non-excluded
  original witnesses and deterministic reports). Distinguish corpus shared
  positives outside the explicit test-path control from control-only coverage;
  per-rule review blockers include absent positives, deltas, unassessed keys,
  conditional/multiple witnesses and incomplete files. Exclusions remain
  visible for manual review. Three regression tests authored, unrun. No
  evidence of real production positives or approval yet. Input main:
  `508298d799541ce6b507725186ae5df85aeaaf18`.
- D04.3 negative coverage and semantic reconciliation slice: nine rule-level
  negative controls require no legacy/preview key or witness for the selected
  rule. A clean control never establishes positive coverage; incomplete
  analysis still blocks review. Guard-target mismatch now ignores an earlier
  different-target guard when a compatible rejecting guard checks the actual
  current target definition and dominates the operation without a repeated
  definition. Branch-local checks and different kinds do not discharge the
  candidate. Compatibility is restricted to matching direct admission
  function names or matching Option/Result predicate and polarity; distinct
  admission functions and unresolved method receivers cannot discharge it.
  Four regression tests authored, unrun. Input main:
  `8a7e6745f396cb37af2f750ffc0354b98e9bf189`.
- D04.3 evidence integrity slice: preserve projected anchor byte offset,
  conditional status and guarded-receiver uncertainty on each witness.
  Assert original UTF-8 ranges and exact key/conditional partitions in the
  comparison runner. Preserve raw legacy same-line multiplicity and
  distinguish multiple SQL origins from multiple sinks. Block corpus review
  and per-rule rehearsal on unresolved guard uncertainty, legacy multiplicity
  or multiple SQL origins. Three regression tests authored, unrun. Input main:
  `9367a2eea40b0c5c07cb3f939823a11baa5e30fd`.
- D04.3 resource budget and fallback slice: charge bounded SQL operand
  wrapper walks to the shared projection budget and treat a failed shared
  reference peel as incomplete. Separate completed-call projection for a
  deterministic small-budget regression; exercise format classification
  exhaustion and a real oversized traversal root with retained earlier
  witnesses and legacy fallback. Three regression tests authored, unrun.
  Input main: `94a4819a1824d803219b643fef3dabc496487d8c`.
- D04.3 final diagnostic-coordinate slice: retain the outer parenthesized
  root-tail anchor separately from the inner successful constructor evidence;
  recognize transparent outer parentheses around an explicit returned
  constructor. Two regression tests authored, unrun. Add Auth validation and
  RBAC permission authorizer/policy sources to the fixed corpus (15 files);
  these are production-path review inputs, not verified positive findings.
  Input main: `d77f9483ad43f41152cb5bde6f629cb5a8531596`.
- D04.3 public-contract verification slice: add an end-to-end CLI regression
  for migrated SQL and ignored-validation rules, covering shifted baseline
  identity, added identical occurrences, original lexical/AST provenance,
  JSON/CSV/Markdown and strict exit status. Authored, unrun. Existing CI
  Doctor job already runs the crate test suite; the explicitly ignored
  corpus runner still requires a separate invocation. No new workflow or
  scheduled checks introduced. Input main: `b8aa0b361dca0a32ebcdd738faae5dd6a47d7791`.
- D04.3 compiler remediation: maintainer reported cargo exit 101 with seven
  compile errors before the corpus ran. Qualify Regex in the SQL macro at
  expansion sites, adapt guarded match arms to syn 3 Pat::Guard using the
  same inner pattern identity in CFG and binding traversal, and end the
  graph borrow before attaching a borrow occurrence. Add a guarded-match
  reaching-definition regression. Source fixes authored; compilation and
  tests must be rerun. Input main: `eb7a5a859eca12c3e246014f1202f245ab9d02a2`.
- D04.3 regression remediation: maintainer reported six failures after the
  syn 3 compiler fix. Follow-up changes: make the guarded-match fixture use an
  explicit `ref` binding (the resolver intentionally leaves ambiguous bare
  refutable identifiers unknown); record lexical shadow predecessors across
  nested scopes; suppress a later compatible same-binding guard when an
  earlier successful guard already dominates the operation; retain per-call
  AST occurrence multiplicity separately from deduplicated public findings;
  remove unused CFG pattern payload and root-origin metadata that failed CI
  under `-Dwarnings`; and require a direct top-level `if` predicate anchor so
  short-circuit operands (for example the right side of `||`) are not treated
  as independent result guards. Changes are in commits `8e3fbd03`, `4d82615a`
  and `0dfc4c2a`. The reported cases remain unverified: Doctor CI jobs were
  repeatedly cancelled by later parallel pushes to `main`, and no local Rust
  toolchain is available in this environment. The six regression tests need
  a completed run before acceptance. Input main: `f91c5c1f45c1b7c649f48f2982d69100daf7e66f`.
- D04.3 follow-up source reconciliation: keep compound-condition receiver
  witnesses and negated condition identities; apply the direct-if anchor
  restriction only to Result return polarity. Separate nested lexical shadows
  from same-scope decision replacement, charge prior-guard queries, and
  recognize matching direct validation functions in redundant-order review.
  Use a type-valid explicit match binding and separate migration-only from
  migration/test-path exclusion fixtures. Added two focused regressions.
  Authored, not executed. Input main: `23bc723b42b439dac079eed22510aa4df16bcc1d`.
- D04.3 direct-return ownership reconciliation: pair Result polarity only
  with the exact sole explicit then-return AST node of its owning direct
  if predicate, rather than every dominated later return. Preserve
  compound-condition receiver review and the existing origin/CFG checks.
  Add a cross-branch and later-return regression and require exact
  multiplicity for the existing polarity fixture. Authored, unrun;
  prior CI cancelled and current CI queued. Input main: `f53d32cdf125ee7102803d465fd7b4bd64d1cf15`.
- D04.3 exact AST primary-anchor slice: retain original byte anchors for
  the seven migrated AST rules before legacy line deduplication; compare
  eligible preview anchor multisets on shared keys. Missing or different
  anchors block rehearsal and corpus readiness independently of line parity.
  Public diagnostics and lexical comparison are unchanged. Unicode/same-line
  regression authored, unrun. Input main: `8fe9155881633000e4a118b41b22f70fa8516ec1`.
- D04.3 lexical primary-anchor slice: observe the actual matched SQL call
  dot and lexical guard predicate (including negation) in the existing scan.
  Extend shared-key anchor reconciliation to all nine rules; repeated SQL
  origin witnesses do not duplicate a lexical call anchor, while multiple
  origins/sinks still block review. Preserve first-positive lexical reporting
  and existing public findings. Two regression fixtures authored, unrun.
  Input main: `5f5325a900e75673e203f2658feb63a272fdf23a`.
- D04.3 AST endpoint reconciliation slice: capture source and sink spans
  at the seven migrated AST reporting sites. Compare both endpoints of
  eligible shared occurrences; missing, incompatible or ambiguous pairs
  block rehearsal and corpus readiness. Scope containment is not semantic
  proof; lexical rules still have primary-anchor comparison only. One
  regression authored, unrun. Input main: `92a5b9306ef66b98efc8e3f751c58acec6ee2793`.
- D04.3 lexical endpoint reconciliation slice: preserve one original SQL
  format origin through lexical assignments, aliases and appends; multiple
  possible origins are explicit ambiguity, retaining the previous positive
  reporting policy. Capture the actual SQL method and unique unwrap/expect
  match in the existing guard window. Apply endpoint compatibility to all
  nine rules; missing or ambiguous evidence blocks readiness. Two regression
  fixtures authored, unrun. Input main: `5deb426b8dec2beb4968fa36057197d1b6b23903`.
- D04.3 full-record handoff rehearsal: retain the original complete public
  Finding stream from the single legacy observation. Associate preview
  witnesses only for approved rules with an exact one-to-one match of
  selected keys, public occurrences and eligible witnesses; otherwise keep
  the whole rule on legacy. Preserve order, unrelated findings, metadata
  and multiplicity. JSON/CSV and missing/duplicate handoff fixtures authored,
  unrun. Test-only; no production selector or producer switch. Input main:
  `1c5f1bcabbcc64a7846142cceec769989ef66bec`.
- D04.3 independent SQL record projection: build public Finding records
  from eligible dataflow witnesses, original masked source and the existing
  SQL rule contract, without cloning legacy records. Test-only handoff
  compares all fields, preserves order/unselected rules and falls back on
  mismatch, invalid evidence or multiplicity. Retain the current public
  lexical evidence label pending schema review. Two regression fixtures
  authored, unrun. Input main: `81fddc0f21320166e1fa3607a362fe8a93e29186`.
- D04.3 independent validation record projection: build all eight public
  rule contracts from preview witnesses and original source; distinguish
  the two guard-target mismatch variants and derive lexical receiver text
  from the predicate. Generalize full-record handoff to all nine rules,
  with per-rule atomic fallback on invalid evidence or metadata drift.
  Extend known-positive fixtures and add two regressions; unrun. The
  selector remains test-only and preserves existing evidence labels.
  Input main: `d29ebb6f136b50c3f645edb337b623697b8f7851`.
- D04.3 dormant production wiring: compile private dataflow and its two
  consumers in the normal build. Route the existing scanner through a
  private approval list (empty by default); the default path does not run
  dataflow or construct its AST position map. Preserve crate dev-dependency
  context and parse status on the gated path. Invalid comparison evidence
  now fails closed instead of asserting in production selection. No CLI
  switch, no approved rules and no legacy removal. Two regression fixtures
  authored, unrun; input main: `05a014afa01e6e9e024ecea76d785c9f7b9cd736`.
- D04.3 diagnostic contract consolidation (D04.4 preparation): share the
  existing public IDs, titles, severity, messages and fixes between legacy
  and dataflow, including separate guard-target mismatch variants and
  dynamic receiver messages. Detection/evidence remain independent; the
  common metadata is no longer an independent parity oracle, so pin rule
  IDs, titles, severity and lexical interpolation in a regression fixture.
  No rule activation or detector removal. Fixture authored, unrun.
  Input main: `6d5e046a2fea92d59561c33ac98ab07805300f7e`.
- Percentage-before-float follow-up resolved in `33b1e28`: explicit
  float suffixes such as `100f32` are excluded while integer divisors remain
  covered. The expanded corpus run on `273db4a` passed but exposed one
  production incomplete-analysis control in `translation_target.rs`; it is
  now tested separately so it cannot block unrelated parity totals. Rerun
  Doctor CI before accepting the SQL or ignored-validation rule. D04.1/D04.2
  scoped verification and D03 real-consumer exit evidence remain outstanding.
  No rule is approved for cutover.
- Starting main: `594220efc52c99271c9812c949a1847aa5bad048`.
- Maintainer decision (2026-12-19): prioritize a replay of known real
  defects over additional narrow previews. Read [Evidence-first continuation and parked checks](#evidence-first-continuation-and-parked-checks)
  before choosing the next task. The D04/D05.2 acceptance gates and the
  legacy producer remain in place. Doctor reports for review and does not
  apply fixes to scanned code.
- Initial binding core exists, compiled only in unit-test builds until the
  traversal consumer is ready. Production diagnostics and security selection
  are unchanged. Earlier stabilization remains unverified here.
- Outstanding evidence: scoped build, tests, Clippy, remediation gate, and measured
  release-mode performance. A connector-only source review is not a passing test.

### Scope decision: code quality only

Maintainer decision, 2026-12-19. Until owner contracts stabilize, focus on
what is wrong with the implementation, not what the feature ought to do.
This scope takes priority over older migration and replay tasks below.

- **In scope:** clear source or compiler evidence of dead/duplicated
  code, unintended dropped results, avoidable operations or allocations,
  and local arithmetic or resource-handling mistakes whose meaning is
  established by Rust, a library contract, or the immediate code. Keep
  uncertainty visible. No automatic changes to scanned source.
- **Out of scope for new diagnostics:** correctness that depends on an
  evolving domain contract: eligibility for a page, authorization and
  validation policy, transaction/event/cache order, and business units,
  amounts or state transitions. If two reasonable owner contracts can
  make the same code right or wrong, the evidence is not a Doctor
  finding. Use owner review or owner tests instead.
- **Deferred:** do not expand, enable or turn the Media/Forum page-membership
  comparisons into public checks. Preserve their historical evidence and
  regression fixtures. Apply the same restriction to other owner-dependent
  D04/D05 work; don't reopen parked tracks merely to keep the plan moving.
  The existing opt-in pagination arithmetic report is not a membership
  check; no new default producer or gate is approved here.
- **Transition from existing output:** at the scope split, we classified all 224 executable
  IDs in the catalog independently of coverage or confidence. The 70
  contract-review IDs are removed from default `hygiene` output and its
  baseline counts before report, patch, annotation and gate decisions.
  The other 154 remain eligible for ordinary quality reports; this is
  not a high-confidence claim about every finding. For example,
  remaining-amount direction relies on owner meaning, unlike a discarded
  arithmetic expression found in local code. Historical IDs and raw
  library scans remain intact. Explicit `--include-contract-review`
  preserves advisory review output without allowing gates, patches or
  annotations. `coverage --json` records the classified IDs.
  Next, work only on source-quality checks with actionable evidence and
  real positive and negative controls.

#### Production rollout: verify rule batches, not every catalog entry

Checkpoint 2026-12-19, input main
`ac0860d75bfbf5db2fc58c48873cd9833e733e2f`. The first usable scope
is the shipped code-quality report and the existing PR check for
new source findings. Do not wait for the full redesign, or treat
owner guidance as a detector backlog. `coverage --json` counted 809
catalog entries: 220 source, 10 compiler, 579 owner-review. Seventy
source rules are contract-review only, so 150 source rules are
eligible for an ordinary quality report without a compiler capture.
These are catalog sizes, not claims of independent validation.

Use a rule family per review batch. Run the exact IDs together via
`--rule` and compare against individual reports only in release
smoke tests. Source rule batches may use `--changed --only-new` for
a focused advisory. A compiler batch requires a scoped capture.
Keep owner checks in the owner's own review and tests. The
[overlap register](../../../../docs/standards/logic-hygiene-patterns.md#verified-compiler-overlap)
is the first check before widening any family.

**First release-shaped smoke.** Build only Doctor with
`cargo build --locked --release -p rustok-doctor --bin rustok-doctor`
on Rust 1.100.1. Use the
[seven-rule batch](README.md#checking-a-rule-batch-before-release)
on Blog, Navigation and Product Bundles. Release JSON was byte-identical
at 1/2/4 workers and the combined findings exactly matched the union
of the individual reports for each crate. No selected file had a
parse failure. Times are one local wall-clock measurement per worker
setting, including Cargo metadata, not a budget or a production SLO.

| Crate | Selected Rust files | Findings to review | Seconds at 1 / 2 / 4 workers |
| --- | ---: | ---: | --- |
| Blog | 289 | 10 | 1.848 / 0.979 / 0.788 |
| Navigation | 45 | 3 | 0.377 / 0.329 / 0.420 |
| Product Bundles | 28 | 2 | 0.307 / 0.492 / 0.352 |

Peak RSS across these invocations was about 47 MiB. Separate smoke on
six positive source files in Forms, Pages, Fly, Search, Blog admin
and Product admin exercised all seven rule IDs (16 observations).
Neither set was a triage of every finding or a full repository scan.

**Gate check.** The current PR workflow already runs source-only
`hygiene --diff BASE --only-new --strict --suggest-fixes
--github-annotations`, independently of the advisory batches. Its
local command passed against `b2da3473dcfb4efe4aba9f93736754994fd65e7b`
on the real Product Relations diff (one Rust file, zero new
findings or parse failures). Three focused CLI tests verified
parallel baseline/patch stability, rejection of a newly flagged
include and a non-green exit on incomplete AST. No workflow was
changed or dispatched and no full test suite was run.

**Next release work, by batch:** (1) review high-confidence P0/P1
findings and baseline false positives on a bounded set of recent
real PR diffs; (2) recheck the release CLI and xtask entry point,
output stability and failure behavior on a larger corpus under the
same build and machine; (3) record remaining limits and require
maintainer agreement before changing required checks or expanding
gate scope. Keep traces, compiler observations and contract review
opt-in. This checkpoint does not close D09 or enable a new gate.

#### Production rollout: replay actual PR-shaped diffs

Check the existing gate before adding any rule to a broader rollout.
On input main `404cab5745788f4ef5ce2da61721db1c4febf7e8`, the
current release scanner ran both JSON and the actual
`--diff BASE --only-new --strict --suggest-fixes --github-annotations`
invocation in isolated worktrees. For each sample use the historical
commit as the checkout and its first parent as BASE:

```text
f616023e 65b67627 94805587 eca4357e e24ee294 45179347 28e87c05 ba9f3790
1570be79 1872bae6 94b1e3a6 c9a55066 f81de17b 966a2cfa 42a339ee 4be80a6d
```

All 16 exits were zero. There were 191 Rust file selections counting
repeated files across diffs, zero incomplete AST results, and 50
matched pre-existing findings. The only two new findings were
heuristic `P-LINT-SUPPRESSION` notices on unexplained
`clippy::too_many_arguments` allowances in Product
(`c9a55066`, `src/services/catalog/queries.rs:729,834`). They were
reported as notices, not blocks. This is a bounded low-noise sample,
not a false-positive estimate for all future PRs.

The focused `pr_gate_keeps_notices_visible_and_separates_blockers_from_incomplete_results`
regression exercises the workflow's flags together: a shifted existing
finding remains omitted, a new heuristic stays visible with exit zero,
a new high-confidence finding exits one, and an incomplete parse exits
two. Keep this distinction; do not make heuristic notices blocking to
force a nonempty gate. No CI workflow, application code or rule policy
changed.

**Entry point parity.** Built only `xtask` in the pinned workspace
and compared its Doctor subcommand with the standalone release binary.
Coverage JSON, a mixed source-rule review, the real annotated gate
for `c9a55066`, and the missing-capture failure had identical stdout,
stderr and exit status. `cargo xtask doctor coverage --json` also
matched the standalone output. The new targeted CLI regression
passed. Full CI, exhaustive corpus parity, and a production
performance budget remain unverified.

#### Production rollout: avoid the unused reactive delimiter pass

Input main: `ae29538f8b3eea463de19aedde83b2dc154780bd`. D09.1 call-site
review found that the lexical scanner indexed every delimiter for
`P-LEPTOS-DEAD-SIGNAL` even though only its discarded-signal branch reads
that index. Build it on the first qualifying read and reuse it for the
rest of that file. Keep the same masked source, delimiter traversal,
statement offset and finding policy. No rule IDs, behavior or application
sources changed.

Compared standalone `--release` binaries on the same host with Rust
1.100.1, using `hygiene --path PATH --threads N --json`. Blog and Product
use their `crates/modules/rustok-{blog,product}` directories. The synthetic
directory has 32 UTF-8 Rust files, each with a function containing 900
`total = total.saturating_add(1);` statements and Unicode comments, without
a qualifying read. Each cell compares medians of three subprocesses per
binary (wall time, files/second and peak process RSS). These measurements
compare this change against its immediate base, not against D00; they
are not a regression budget or a production SLO.

| Workload | Workers | Seconds before → after | Files/s before → after | Peak MiB before → after |
| --- | ---: | ---: | ---: | ---: |
| Blog | 1 | 0.990 → 0.839 | 292 → 344 | 24.8 → 24.9 |
| Blog | 2 | 0.519 → 0.518 | 556 → 558 | 29.1 → 28.8 |
| Blog | 4 | 0.489 → 0.374 | 591 → 772 | 36.8 → 36.4 |
| Product | 1 | 1.666 → 1.679 | 192 → 190 | 35.1 → 34.8 |
| Product | 2 | 1.424 → 1.428 | 224 → 223 | 42.4 → 42.1 |
| Product | 4 | 1.043 → 0.886 | 306 → 360 | 59.2 → 58.8 |
| Generated | 1 | 0.492 → 0.469 | 65 → 68 | 16.6 → 16.4 |
| Generated | 2 | 0.495 → 0.289 | 65 → 111 | 20.4 → 20.0 |
| Generated | 4 | 0.318 → 0.448 | 101 → 71 | 27.8 → 27.6 |

The generated four-worker case was slower in the initial sample. A
second run with ten pairs and alternating execution order did not
repeat that result: median wall time 0.438 → 0.349 s and process CPU
time 1.228 → 1.038 s. Do not treat either sample as a stable
multithreaded speedup or slowdown.

The report was byte-identical across versions and worker counts for each
cohort: Blog 289 files / 30 findings, Product 319 / 163, and generated
32 / 0. No selected file had incomplete AST coverage. The large-component
regression checks inside/outside reactive reads with CRLF, Unicode
literals and nested macros. Scoped tests: the new regression, the
established hygiene examples and the PR gate exit-status regression.
Full CI, the wider D09 stress corpus and an agreed performance budget
remain open.

#### Production rollout: stream Git snapshot reads per worker

Input main: `86881041a96c87649d8c68282eff56028fc5c312`. The D09 hot-path review found that
`hygiene --only-new` and `hygiene --staged` started a new Git process for
each source blob. Reuse one lazy [batch reader](https://git-scm.com/docs/git-cat-file#_batch_output)
per active scan worker. It reads one object at a time by exact ID and byte
length; it does not cache a batch of source files or substitute working
tree contents for staged or baseline bytes. Missing, truncated or non-UTF-8
input fails the scan. Normal working-tree reads, manifest discovery and
`hotspots` keep their previous paths.

Compared pinned Rust 1.100.1 release binaries on the same host. The
real replay used `hygiene --diff 4be80a6d92050dabd6adec01b1ad084b149f6b09 --only-new --json` on
the input main checkout. The staged control used 160 one-line files
with eight local `include!` findings. JSON matched byte-for-byte before
and after and across worker counts. The real replay kept 4 new and
36 matching baseline findings; neither workload had incomplete AST
coverage. Counts include manifest-only `cat-file` calls (which still
run individually). Timings are local medians of three untraced runs.

| Workload | Files | Workers | Git cat-file processes | Seconds before → after |
| --- | ---: | ---: | ---: | ---: |
| RusToK baseline | 98 | 1 | 112 → 18 (1 batched) | 4.508 → 3.786 |
| RusToK baseline | 98 | 4 | 112 → 21 (4 batched) | 4.234 → 4.233 |
| Staged fixture | 160 | 1 | 160 → 1 (1 batched) | 1.227 → 0.194 |
| Staged fixture | 160 | 4 | 160 → 4 (4 batched) | 1.073 → 0.308 |

The staged fixture covers an empty blob, CRLF, UTF-8, no final newline,
duplicate blob IDs and an index-only path. Invalid UTF-8 returns exit 2
without a partial report. Both CLI regressions, the parallel baseline
and patch-bytes regression, and the incomplete-baseline gate regression
passed. Full CI and broader D09 acceptance remain open.

#### Production rollout: stream large Markdown reports

Input main: `57ff9e390fd95594511837cdb04da2d1b14dbd32`. Previously
the Markdown formatter kept each rendered line and then joined the
entire report into a second allocation. Write through a buffered file
handle and explicitly surface a final flush failure. Keep the existing
finding groups, escaping, output validation and patch preflight. JSON,
CSV, terminal summaries, report paths and gating policy are unchanged.

Compared standalone release binaries with Rust 1.100.1 using
`hygiene --path PATH --threads N --json --markdown-report FILE`.
Product is `crates/modules/rustok-product`; the generated cohort is
72 Rust files with 350 direct `Option::expect` review candidates each
and UTF-8 snippets. Its Markdown report is 7.2 MiB.
Both Markdown and JSON were byte-identical across versions and worker
counts for each cohort, with no incomplete AST results. Three samples
per build and worker count; these are local medians, not a budget.

| Workload | Files | Findings | Workers | Peak RSS MiB before → after | Seconds before → after |
| --- | ---: | ---: | ---: | ---: | ---: |
| Product | 319 | 163 | 1 | 34.9 → 35.0 | 2.990 → 2.695 |
| Product | 319 | 163 | 4 | 58.8 → 58.8 | 1.566 → 1.832 |
| Generated | 72 | 25200 | 1 | 54.6 → 34.6 | 1.043 → 1.097 |
| Generated | 72 | 25200 | 4 | 64.7 → 44.5 | 0.889 → 0.940 |

The focused dense CLI test compares full CSV, JSON and Markdown across
one and four workers and checks every finding location. Markdown prose,
incomplete AST reporting and failed final flush were verified separately.
Full CI and broader D09 acceptance remain open.

#### Production rollout: stream large CSV reports

Input main: `4a3e04f0878de33d9fa0d7fd3220a2603914bce3`. CSV previously
encoded every row into an in-memory byte vector before writing the file.
Use the CSV encoder's buffered writer directly and propagate final
flush errors. Destination validation and CSV bytes (including an empty
report's header) are unchanged; findings are still held for sorting and
other output formats.

A synthetic workspace with 72 Rust files, each containing 350 functions
with one `Option::expect` finding, produced 25,200 rows and 8,174,401 bytes.
On the same machine and pinned debug toolchain, three interleaved runs
per build and worker count gave byte-identical CSV and console summaries.
Median peak RSS went from 46.4 to 38.8 MiB with one worker and from 56.4
to 48.8 MiB with four. This validates the memory effect on the fixture,
not a release performance budget; no latency claim was made. Six
targeted tests covered output bytes, Git snapshot/report parity,
finding projection and final flush errors. No application source or CI
configuration changed.

#### Production rollout: stream advisory patches after preflight

Input main: `9c9681ccdf71d8f440fbc2cf7ccc358beb590a20`. The advisory
patch now keeps references to the scanned source and sorted findings,
then writes through a buffered file handle instead of building a second
whole-source copy. It validates every patch source before opening any output,
as before. Patch context, file ordering, path quoting, line endings and
comment placement are unchanged. Doctor still does not apply the patch.

Compared Rust 1.100.1 release binaries with `hygiene --json --patch FILE`
using a Product path scan and a generated staged scan of 24 Rust files
with UTF-8, LF/CRLF and files without a final newline. Both JSON and patch
bytes matched across builds and worker counts. Git preflight accepted
both builds' worktree patches with `git apply --check` and staged patches
with `git apply --cached --check`. The numbers are local medians of three
processes per build and worker count, not a release budget.

| Workload | Files | Findings | Patch MiB | Workers | Peak RSS MiB before → after | Seconds before → after |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Product | 319 | 163 | 2.9 | 1 | 41.0 → 37.8 | 1.709 → 1.991 |
| Product | 319 | 163 | 2.9 | 4 | 63.4 → 60.4 | 0.751 → 0.715 |
| Generated staged | 24 | 1536 | 7.0 | 1 | 39.5 → 31.7 | 0.188 → 0.174 |
| Generated staged | 24 | 1536 | 7.0 | 4 | 44.7 → 36.8 | 0.153 → 0.113 |

The new regression checks every staged suggestion, deterministic bytes
across one and four workers, and unchanged working-tree contents. The
existing scoped tests also passed for CRLF/no final newline, path rejection
before reports, symlink versus index behavior, parallel baseline and
empty output files. Full CI and broader D09 acceptance remain open.

#### Production rollout: verify generated headers and Git snapshots

Input main: `01b71605e0e0af6472d17460cbef0f86502ea0a9`. In
`hotspots`, a raw string containing a line that looked like
`// @generated` could hide handwritten Rust, while a UTF-8 BOM could hide
a real leading comment. Check lexical comments only in the first 20
physical lines, and build lexical views only when that prefix has a
candidate. Target discovery, vendor boundaries and hygiene rules are
unchanged.

Reproduced both failures with a two-file synthetic control. The expanded
CLI regression covers raw and multiline strings, BOM/CRLF, block comments,
line 20 versus line 21, trailing comments, vendor directory boundaries,
and build-cache exclusions. `--path`, `--changed`, and `--diff HEAD`
read the working tree; `--staged` uses the index. The test deliberately
gives the same paths different header classes in those two snapshots.

The old and new release binaries produced byte-identical complete
`hotspots --all` JSON on 7,723 selected RusToK files: 7,720 ranked,
three generated exclusions and no vendored files in that selection.
Explicit scans confirmed the SeaORM OAuth translations entity, server
module registry and CLI registry remained excluded. The false exclusion
and BOM defects were reproduced in fixtures, not found in those real
headers. Three targeted CLI tests passed; the wider D09 corpus and
full CI remain open.

#### Production rollout: respect nested manifests in a PR baseline

Input main: `f508565a9ce4ee448d173ad35281c301f33e175f`. A development-only
dependency change caused `--only-new` to rescan all Rust below the enclosing
manifest, including nested crates with unchanged own manifest contexts. In
a two-crate fixture this returned exit 2 for an unrelated old parse failure
in both snapshots, hiding the distinction from a new blocking dependency
finding. Stop manifest-only expansion at the nearest unchanged nested
manifest. Still scan directly changed Rust and scopes whose own manifest
context changes, including added or removed manifests.

The focused fixture now returns exit 1 for the same
`P-DEV-DEP-PROD-LEAK` without the unrelated AST errors. Regression coverage
checks both `--diff HEAD` and `--changed`, added and removed nested
manifests, an independently changed crate below an unchanged manifest,
and a directly modified Rust file with an incomplete baseline. Rename and
baseline-cause regressions also passed (four targeted CLI tests total).

In a disposable copy of Product, add `pretty_assertions = "1"` to the
outer `[dev-dependencies]` only and run the pinned release CLI with
`--diff HEAD --only-new --strict --json --threads 4`. The real source
selection fell from 319 to 213 files,
with no new findings or incomplete parses in either run. Existing
baseline matches fell from 163 to
62 because unchanged inner crates no longer
participated. The manifest edit was a selection probe, not an application
change. No rule IDs, gate thresholds or CI workflow changed; broader D09
acceptance remains open.

#### Production rollout: handle removed directories replaced by files

Input main: `08b8333b73c4fcd7f61c932bc17baac5f81c1565`. A directory
present in the base but replaced by a regular file made metadata
lookups for its old Cargo manifest or Rust files fail with
`NotADirectory`. A manifest-only `--only-new` scan stopped before
reporting still-relevant source findings. Treat that lookup result as
an absent path, as with `NotFound`. Other I/O errors and malformed
manifests still stop the scan.

The regression checks an old nested manifest and a manifest-less
subdirectory in the same change. The surviving file still triggers
`P-DEV-DEP-PROD-LEAK` (exit 1, previously exit 2). It checks
`--changed` and `--diff HEAD` before and after staging, and
`--diff HEAD^` after commit. Five targeted CLI tests passed.

In an isolated snapshot of the real Product sources, add
`pretty_assertions = "1"` to the outer `[dev-dependencies]` and
replace `admin/` and `examples/` with plain files. Under
`--diff HEAD --only-new --strict --json`, the prior binary stopped on
the retired admin manifest (exit 2). The new report covers 212 Rust
files, omits 60 baseline matches and reports no new findings or
incomplete parses (exit 0). JSON matches across one and four workers
and against the ordinary directory deletion control. No product
files, rules, gate thresholds or CI workflow changed.

#### Production rollout: verify report parity across Git snapshots

Input main: `0e6583916c5fc290d3873a43ed3a92e3a0af36a8`. A temporary
repository puts different findings at the same path in the index and
working tree, retains one old finding with a shifted line, and adds an
untracked finding. The fixture runs `--staged`, `--diff HEAD`, and
`--changed`, including `--only-new` for both working-tree selectors.
A blocking include and an advisory lint suppression exercise both
severity paths in the same report. The test checks exact findings in
JSON and CSV, Markdown row locations, one advisory patch note per
suggestion, and byte equality of all four outputs with one and four
workers. Patches are checked against the selected snapshots with
`git apply --check` (and `--cached` for the index) without applying them.

In a separate isolated fixture, the standalone binary and `xtask doctor`
returned identical exit status, stdout, stderr and output files for all
five selections, both in structured-report mode and with GitHub
annotations. The new fixture and three related CLI regressions passed.
No application source was scanned or changed. Rules, gates and CI
configuration are unchanged; broader D09 acceptance remains open.

#### Production rollout: distinguish the builtin include from named macros

Input main: `af6b1ad026ebfb2837cb6f6d99fece155a53d4a7`. A standalone
Rust fixture exports `local::include!` that records a label rather than
reading a file. The pinned compiler accepted it, but Doctor matched the
last segment of its path and returned exit 1 in strict mode. Match the
whole qualifier in the lexical view. Keep bare and standard-qualified
literal includes; skip other explicit namespaces. This does not resolve
imports or local names and does not add a lint.

The fixture now returns exit 0 for the local macro and exit 1 for the
builtin. Tests cover comments and newlines in qualified paths, Unicode
and raw identifiers, nested namespaces, and the previous positive
controls. Seven targeted tests passed. A comparison over Doctor's own
38 Rust source files was byte-identical (28 findings, none for this rule,
zero incomplete parses). No application source was scanned or changed,
and full CI was not run.

#### Production rollout: match literal include occurrences, not surrounding code

Input main: `28662a214dd5865dbde274711a3f310896f48939`. In an isolated
Git fixture an unchanged literal `include!` appeared new to
`--only-new --strict` after a helper was added on the same line. Adding
another include on that line also reported both invocations as new.
For lexical `P-ZERO-INCLUDE` only, compare the exact invocation already
in the diagnostic message rather than also comparing its surrounding
source line. Keep the existing per-file occurrence counts, diagnostic
identity and displayed source snippet.

The fixture verifies both `--changed` and `--diff HEAD`: an unrelated
edit now exits 0; a different or additional invocation exits 1 with
exactly one finding. Adding an identical invocation also produces one
new occurrence. Advisory patches carry only the new note, apply in
check-only mode, and leave the source untouched. Five targeted CLI
tests passed. No rules, gate thresholds, application code or CI
workflow changed; full CI was not run.

#### Production rollout: match dev dependencies at the root of simple paths

Input main: `480c1161592cdbfdb8f986f98e8c27dc370aafaf`. In an isolated
fixture, the pinned Rust compiler accepts `crate::wiremock::Local`
without an external dependency, but Doctor matched the nested
`wiremock` segment against a same-named dev dependency and blocked the
scan. Inspect the root of each simple same-line qualifier chain, not
every segment. Direct `use` and `extern crate` declarations still count,
as do absolute external paths. This remains a lexical check, not name
resolution for grouped imports or multiline paths.

The fixture separates five nested local/qualified paths from actual
dependency path roots, including a real use on a line that also contains
a local lookalike. The manifest-only strict gate now reports no blocker
for local code, while adding an external reference still produces one.
Seven targeted tests passed. A comparison of this rule over Doctor's
38 Rust source files was byte-identical with no findings or parse
failures. No application source was scanned or changed. No new rule,
gate threshold or CI workflow was added.

#### Production rollout: read grouped and multiline import roots from the AST

Input main: `fd88f1a148018edb529d1f985c74c80541870988`. On an isolated
fixture, the line-based check reported a local module in
`use crate::local::{ helper::Local };` but missed a real dependency in
`use { helper as genuine };`. Use the parsed import tree to recognize
roots of each top-level branch, and exclude verified import ranges
from the older lexical pass. The original source map supplies byte
ranges, so a nearby reference on the same line remains eligible.
Malformed source and non-import paths keep their existing fallback.

Regressions cover nested groups, aliases, multiline paths, test-only
and feature-enabled imports, BOM, shebang, Unicode and CRLF. Strict
mode accepts the local-only fixture and reports only the external
alias when it is added. Seven targeted tests passed. Doctor's own
38 Rust source files produced no findings for this rule and no AST
failures. No application source or CI configuration changed.

#### Production rollout: skip unused Git baseline trees

Input main: `63f9c12270c3e19367c29ba077bb415352e83898`. In
`--only-new`, classify the delta before loading the baseline tree.
Documentation-only changes and known Rust additions with no changed
Cargo manifest need no baseline tree; current files still use their
working-tree manifests. Modified and renamed Rust, relevant manifest
changes, and paths made untracked again can still need old snapshots.
Unmerged-index checks run before this optimization.

On a synthetic repository with 19,200 tracked Rust files, five
interleaved debug runs per build preserved exact JSON. Median
`--diff HEAD --only-new --strict --threads 1` time was 135 to 22 ms
for a documentation edit and 166 to 63 ms for a staged Rust addition.
In both cases Git tracing confirmed the base-tree listing went from
one call to zero. A modified-file control still listed the tree and
gave the same report. These are local fixture measurements, not
release targets. Six targeted CLI tests passed; no application source
was scanned or changed and full CI was not run.

#### Production rollout: look up only the necessary base paths for small diffs

Input main: `636993e083f3ab4c031accda938dfc3cf98470b4`. For
`--only-new` with no changed Cargo manifest, a bounded request reads
only the prior Rust paths and their ancestor manifests from Git. The
lookup uses literal paths and filters results to the exact requested
entries. Renames use the old path and its manifest for the base scan.
Changes with altered manifests or more than 128 paths or 8 KiB of path
arguments retain the existing full-tree listing.

On the synthetic repository with 19,200 tracked Rust files, five
interleaved debug runs on the same machine preserved byte-identical
JSON. The median for a one-file modification fell from 319 to 118 ms,
and for ten files from 341 to 97 ms. The tree listing for one file fell
from 1,536,127 to 144 bytes. Git tracing verified targeted lookup for
the small cases and full-tree fallback for 130 files; output matched
for that fallback too. Seven focused tests passed, including a rename
from a nested crate with brackets, spaces and Unicode in the path. No
application source was scanned or changed, and full CI was not run.

#### Production rollout: batch staged hotspot reads

Input main: `23b6054f7dc7fec508d1c81dc084034d7389b4b5`. The
`hotspots --staged` path started a separate `git cat-file` for each
source. Reuse the existing lazy source reader and finish the batch
before rendering. Vendored paths are still excluded before reads.
The ranking, selected snapshot, and working-tree I/O remain unchanged.

On an isolated fixture with 320 staged Rust files and one vendored
exclusion, Git tracing showed 320 blob readers reduced to one.
Five interleaved debug runs on the same machine reduced median
`hotspots --staged --top 1000 --json` time from 1,162 to 85 ms.
JSON was byte-identical before and after in `--staged`, `--changed`,
`--diff HEAD`, and `--path` modes. Five targeted CLI tests covered
identical blobs, empty files, CRLF and missing final newline,
index-only files, generated and vendored exclusions, and unreadable
UTF-8 returning exit 2 without a partial ranking. Neither application
source nor CI configuration changed.

#### Production rollout: batch reads of Cargo manifests from Git

Input main: `526093ca5f279b25ede9ba75e2d822b04e681d44`. Source files
already shared Git batch readers, but staged and base manifests still
started one process per blob. Reuse a lazy batch when loading manifest
contexts and when comparing changed manifests to the base. Current
working-tree manifests are still read directly. Each batch is finished
before scanning with the resulting dependency context.

In an isolated 96-crate fixture, JSON was byte-identical for staged
changes, source-only baseline comparisons, and manifest-only baseline
comparisons. With one worker, Git tracing counted 97 to 2 `cat-file`
processes for staged and source-only scans, and 193 to 3 for
manifest-only scans. Three interleaved debug runs per case gave median
staged times of 805 and 389 ms, and manifest-only times of 1,777 and
453 ms. These are fixture observations, not a release budget. Seven
focused tests passed, including opposite staged and working manifests
in two crates and an invalid staged manifest that emits no partial
report. Application sources and CI configuration were not changed.

#### Production rollout: stream working-tree files in hotspots

Input main: `73e8411be6afa2302182fdb4d55cd1e5b36b5af1`. The ranking
used to load complete working-tree files into memory. Keep the first
20 physical lines for generated-header detection, then reuse a line
buffer for the remaining UTF-8 input. Even a generated file is
validated through EOF before reporting. The staged Git batch reader
and ranking rules are unchanged.

On an isolated 40,894,483-byte Rust fixture (524,289 physical lines
with CRLF and no final newline), five interleaved debug runs produced
byte-identical JSON. Median peak RSS fell from 46.6 to 8.0 MiB and
median wall time from 128 to 69 ms in this fixture. Five focused CLI
tests passed. The added regression verifies empty files and rejects
invalid UTF-8 after a generated header without publishing a partial
ranking. No application sources were scanned or changed.

#### Production rollout: stream staged blobs in hotspots

Input main: `5491a429eab4ed67f4cb31b9935946be953f37f8`. Reuse the
working-tree line counter for staged blobs, passing it a buffered
reader capped at the declared blob length. A read must consume the
whole blob before verifying its separator and moving on. The other
callers still read full strings using the same Git framing checks.

An isolated staged snapshot contained a 40,894,483-byte Rust file
with CRLF and no final newline, an empty file, and a short file.
The large working-tree file had been replaced with a one-line file.
Five interleaved debug runs produced identical JSON. Doctor's
median peak RSS fell from 46.9 to 8.0 MiB and median wall time went
from 152 to 126 ms; the RSS figures do not include the Git child.
Seven focused CLI tests passed, including frame boundaries,
invalid UTF-8 before any report, and unchanged staged and baseline
hygiene output. No application source or CI configuration changed.

#### Production rollout: bound ranking entries by the hotspot limit

Input main: `dbcbb56238d05eccb1fd68cf25f843ae0af575da`. For a capped
ranking, retain at most `--top` entries while still reading and
counting every eligible file. Preserve ties by path. For requests
covering the whole selection, keep the direct sort. Read errors and
generated/vendor totals are unchanged.

On the synthetic 19,200-file repository, JSON matched before and
after at limits of 20, 1,000 and 20,000, and text matched at 20.
Five interleaved debug runs at the default limit used 20 retained
ranking records instead of 19,200; median peak RSS was 11.5 versus
10.5 MiB. The ranking still performs all selected filesystem reads;
these measurements do not establish a general latency improvement.
Six focused CLI tests passed, including ties at the cutoff and a
limit larger than the available list. No application source or CI
configuration changed.

#### Production rollout: stream hotspot JSON to stdout

Input main: `035d2b76e3792cd9fd59053aa773e5da29bb0273`. Serialize
the existing ranking to the buffered output using borrowed records.
Do not build a second JSON object for every file or a complete JSON
string. Keep field order, escaping, indentation and the final newline.

On the synthetic 19,200-file repository, JSON matched byte-for-byte
at limits of 20, 1,000 and 20,000. For the full ranking, five
interleaved debug runs reduced median peak RSS from 44.2 to 11.3 MiB
and median time from 398 to 296 ms on this fixture. Seven targeted
CLI tests passed, including exact JSON bytes and output-write errors.
No application code was scanned or changed and full CI was not run.

#### Production rollout: bound lexical test module context

A valid Rust fixture reproduced two misses in existing source checks: a
`mod tests` reachable via an ordinary feature, and a production module
opening on the same line as a preceding empty `mod test {}`. The old
name-led brace counter collected zero panic findings. Use parsed module
bounds for the line-oriented checks and require positive test evidence for
a conditionally compiled module, rather than relying on its name. The
conventional unconditioned name heuristic and malformed-source fallback
remain. A shared physical line stays conservative; this is not a
per-occurrence or full Cargo feature evaluator. The fixture returned three
findings at the expected lines, with identical standalone and xtask JSON.
Verification was synthetic only; no new rule, product scan, or full CI run.

#### Production rollout: bound lexical test function context

Extend parsed test-item bounds to free functions, impl methods and trait
methods. In the regression fixture the old brace heuristic interpreted
the semicolon in a multiline array return type as the end of the item,
reporting three test-only unwraps. Two adjacent production bodies went
unreported when they started on the same line as the preceding test's
closing brace. The corrected report contains only the two production
findings. The fixture compiles in normal and test modes; the coverage
remains line-level, with no change to malformed-source fallbacks.

#### Executable report scope

Input main: `3fc25e59bb93bfe083804efeff789d448ce272d4`. Default working
tree and baseline reports use the same explicit code-quality selection.
The legacy comparison path is opt-in and does not change file discovery or
evidence producers. Regressions cover mixed reports, ignored contract
occurrences in baseline counts, real quality gate failures, and rejection
of gate or patch options in advisory mode. No workflow, application
source, rule ID or confidence classification changed.

#### Code quality: eager JSON fallback allocation

Input main: `18817477c7022ae19126f24f938febfe91ab5670`. The default
`hygiene` report previously missed `crates/ui/fly/src/model.rs:213`,
where `set_document_kind` copies a nonempty string literal into
a fallback JSON value even when `serde_json::to_value` succeeds. The existing
`P-RUST-EAGER-FALLBACK-ALLOCATION` rule now reports that line. The scoped CLI
comparison showed zero → one findings for this ID in Fly and zero → zero in
`crates/workers/rustok-sandbox/src/wasm.rs`, where the fallback moves an
already owned string. Both scans had complete AST coverage. The new focused
regression and existing lifecycle/fallback test passed. The rule remains
heuristic guidance; no application code, fallback policy, or gate changed.

#### Code quality: eager canonical-path fallback

Input main: `75af7a5adc6c237dd0a52b45d50b47dca8e0f40a`. Extend the same
allocation rule to a direct standard `canonicalize(&local)` result when
`unwrap_or` clones that exact local. The default CLI gains one occurrence at
`xtask/src/ui_wiring_contracts.rs:32`. The two sibling inventory validators,
which move an already owned fallback path, stay clean for this rule. The
existing Fly finding is retained. The comparison used the same files before
and after with no AST parse failures. The new path and existing JSON
regressions passed. The rule does not infer a clone cost for unrelated types
or prescribe how to handle a filesystem error.

#### Code quality: full character count for a literal maximum

Input main: `7a4600ec04a0db3948e0d15f212697eb03a9b45d`. The heuristic
`P-RUST-CHAR-COUNT-FOR-LIMIT` reports a direct, unbounded `chars().count()`
used only to decide whether text exceeds a positive literal maximum. The
default report adds findings in Blog `services/post/mod.rs:315`, Auth CLI
`src/lib.rs:519`, and Brand `services/brand/commands.rs:429,439`. Media
`src/service.rs:116` already uses a bounded `take` and remains clear for
this rule. The same four files had complete AST coverage before and after.
The focused detector and catalog coverage tests passed.

A standalone optimized Rust probe at a limit of 512 checked equivalent
outcomes on one- to four-byte scalars below, at, and above the limit.
It observed about 48 us for a full count on 512 KiB of two-byte scalars
and sub-microsecond rejection with a byte-length guard. Near the limit,
`nth` alone was slower than `count`. This is not a workload benchmark or
a blanket replacement recommendation. The rule does not modify limits or
the scanned source.

#### Focused reports for evidence review

Input main: `10708c5bb7051242f706ee72864e63851e9f349b`. Use `--rule IDS`
to compare one or more exact executable rule IDs without editing the
catalog or filtering JSON externally. Apply the same selection to current
and baseline findings before matching; preserve file selection, AST
coverage reporting, and the code-quality/contract-review boundary.
Focused reports cannot drive gates, generate patches, or emit CI
annotations. The default report is unchanged.

On Blog, the normal report returned 45 findings and the focused
`P-RUST-CHAR-COUNT-FOR-LIMIT` report returned the matching 3, with identical
289-file selection and no parse failures. Two focused CLI tests and two
existing scope/gate tests passed.

#### Code quality: temporary token Vec during whitespace normalization

Input main: `2f4fb4ac2a3e1550e1b9a3413193c9ad02ebfb4d`. Extend
`P-RUST-INTERMEDIATE-COLLECT` to a direct
`split_whitespace().collect::<Vec<_>>().join(" ")` chain and anchor the
finding at `collect`, including for multiline chains. Use the same rule
ID and advisory confidence; do not make a blanket claim about runtime
cost or joins through other token transformations.

The focused, identical-file CLI comparison added eight occurrences in
Blog, Forum, Pages (two), Product, Fly, Modules and Translation, with
no AST parse failures. The separately used schedule field Vec in Modules
was not flagged. Two transformed token chains in Search remained outside
the matcher. Both the new and existing intermediate-collection tests
passed. A standalone output comparison checked seven cases including
empty text, CRLF and Unicode whitespace. No scanned application code was
modified.

#### Code quality: redundant whitespace-token adapters

Input main: `7cb35ace816dc2dffea5bde617ff9f3637c63a8d`. The heuristic
`P-RUST-REDUNDANT-WHITESPACE-ADAPTER` only matches an exact nonempty
predicate immediately after a standard Unicode or ASCII whitespace split,
or a direct `map(str::trim)` after the Unicode split. It does not infer a
custom method's types, follow mapped tokens, or treat ASCII-only splitting
as equivalent to Unicode trimming.

The default report adds three findings in Search
(`analytics.rs:366`, `dictionaries.rs:881`, `suggestions.rs:492`).
The delimiter splits in Translation, Page Builder and xtask stayed clear;
other findings in the six files were identical, with complete AST coverage.
The focused detector and catalog coverage tests passed. A standalone Rust
comparison checked Unicode and ASCII input, including a non-breaking space
that the ASCII split leaves in a token. No application source was changed.

#### Native diagnostics must add signal beyond compiler lints

The December 24 [ecosystem scope decision](#scope-decision-complement-the-ecosystem--2026-12-24)
extends this rule to all relevant established tools. Independent external
execution is sufficient; importing an observation into Doctor is optional.

Keep the [verified compiler overlap register](../../../../docs/standards/logic-hygiene-patterns.md#verified-compiler-overlap)
and the corresponding catalog rule entry current. The register is the
first lookup for duplicate shapes; this plan retains the witnesses and
replay details. Do not rediscover a recorded overlap from scratch.


Maintainer clarification, 2026-12-19, input main
`5832e9d678a087bd9476856c26faffc3730c6a3c`. For a new or broadened native
diagnostic, record a concrete RusToK witness (revision, file and anchor), a
comparable intentional control, and a type-correct comparison against the
repository-pinned compiler and Clippy. Check default lint settings and
explicitly enable relevant opt-in lints when assessing overlap. Compare
the actionable issue at the same source anchor, not merely lint names or
the absence of default warnings. Record the version and options. When an
existing compiler lint covers the issue, leave detection to that lint;
Doctor may import its observation without implementing a second detector.
Leave formatting to formatters. Synthetic-only evidence or a failed
comparison does not qualify a rule for default reporting.

**First overlap check.** Use `tests/fixtures/clippy_overlap.rs` as
`src/lib.rs` in an isolated edition-2024 crate with
`serde_json = "=1.0.157"`. Rust 1.100.1 / Clippy 0.1.100 produced no
matching default warning at the sampled fallback expressions. With
`-W clippy::all -W clippy::pedantic -W clippy::nursery -W clippy::or_fun_call`,
`or_fun_call` covered the eager path clone in xtask, the eager JSON string
fallback in Fly, and the format/Vec/String fallback controls. The positive
`filter_next` control fired in both profiles. The same probe did not
produce a corresponding Clippy warning on the Blog scalar count or the
Blog/Search whitespace join, filter and trim expressions. This is bounded
to those inputs and profiles, not a catalog-wide absence claim.

The existing `P-RUST-EAGER-FALLBACK-ALLOCATION` ID is now compiler-owned
and imported only from an explicit Cargo capture. The default scanner
stopped duplicating the xtask and Fly witnesses. A real expanded capture
imported the five `or_fun_call` observations once each, while the four
native findings on the uncovered expressions remained. No workspace lint
level, CI workflow, or application source was changed.

#### Code quality: repeated whole-string literal replacements

Input main: `e576bc47982b9746833f4ca2d8d1894cf03f5665`. The heuristic
`P-RUST-LITERAL-REPLACE-CHAIN` identifies repeated whole-string work at
`crates/modules/rustok-pages/src/search_projection.rs:431` and
`crates/ui/rustok-ui/src/contracts.rs:254`. These chains use six distinct
literal rewrites. A standard-library-only optimized Rust probe using
the same chain made six allocation calls on 66,000 unchanged bytes.
That establishes extra work on the sampled input, not a workload speedup.

Clippy 0.1.100 / Rust 1.100.1 did not flag the real replacement expression
under default settings or with `clippy::all`, `clippy::pedantic`,
`clippy::nursery` and `clippy::collapsible_str_replace` enabled. The
positive control `value.replace('-', "_").replace(' ', "_")` drew
`collapsible_str_replace` in both configurations and remains outside
Doctor's rule. The Pages SEO chain with a shared output and the shorter
Page Builder chain also stayed unmarked. Existing findings in the four
scanned files were unchanged, with complete AST coverage. Both focused
tests passed. The warning is about repeated allocations, never a proof
that changing the order or combining the passes preserves the output.

#### Code quality: per-row normalization of a captured search term

At input `8c065f548eaceb4e581e0989fcce0409afe0b639`, the Blog
admin's `filter_blog_posts` (`crates/modules/rustok-blog/admin/src/core/presentation.rs:938`),
Index's `filter_index_tables` (`crates/modules/rustok-index/admin/src/core.rs:714`),
and Product's `filter_attribute_schemas` (`crates/modules/rustok-product/admin/src/core.rs:2739`)
all normalize a stable `Option<&str>` search query inside the predicate,
once per tested row with a query. Brand's `filter_brands` and Billing's
`filter_rows` are already-hoisted controls. This does not judge which
rows should match, change the filter, or recommend ASCII folding in
place of Unicode folding.

The isolated Clippy replay copied those three filter functions verbatim,
using `String`-typed row fields and stubs only for the downstream column
filter helpers. With Rust 1.100.1, compile that edition-2024 fixture using
`clippy-driver --crate-type=lib --emit=metadata --edition=2024`, first at
defaults and then with `-W clippy::all -W clippy::pedantic -W clippy::nursery
-W clippy::manual_ignore_case_cmp -W clippy::unnecessary_to_owned
-W clippy::iter_overeager_cloned`. Neither profile diagnosed query
normalization. A local ASCII equality control
`a.to_ascii_lowercase() == b.to_ascii_lowercase()` emitted
`manual_ignore_case_cmp` in both profiles.
In an optimized standalone Index replay with 5,000 rows and a nonempty
absent term, the original made 15,000 allocation calls versus 10,001
when only the query normalization was lazily cached. Both returned an
empty result. The same fixture checked equivalent output for empty
input, missing, blank, ASCII and non-ASCII queries; this is a local
allocation measurement, not an application performance benchmark.

`P-RUST-REPEATED-FILTER-NORMALIZATION` reports a review candidate at the
lowercasing call only for the leading initializer of a leading
`if let Some(..)` in a direct filter over a named iterable. It excludes
normalization of the row or a row field, and branches that perform other
work before normalization. It does not resolve custom iterator/string
methods or prove capture stability. No automatic application edits.

The scoped CLI replay of the Blog, Index, Product, Search and Translation
admin sources plus the two
controls reports 18 new candidates: Blog 1, Index 2, Product 4,
Search 7 and Translation 4. Replay with `hygiene --path <admin-source>
--rule P-RUST-REPEATED-FILTER-NORMALIZATION --json`: all seven files
parse, and Brand/Billing have no candidates. The preceding default
diagnostics are unchanged. The focused matcher and catalog tests pass.

#### Code quality: a cloned JSON tree used only for parse status

At `42a339ee15365ae4f06cbb649e6089d68b059144`, Fly checks whether
runtime catalog entries decode successfully after cloning their JSON in
`crates/ui/fly/src/fragment.rs:509,512,515,564,567,570` and
`crates/ui/fly/src/id_reference.rs:371,374,377`. The current value stays
available to the caller. SEO tests the same shape on a borrowed job's
`input_payload` at `crates/modules/rustok-seo/src/services/bulk.rs:4261`.
Fly's `binding.rs:84` consumes the actual decoded value, not just its
status; similarly, the conversions at `fragment.rs:596,609,620` retain
their decoded values. None are candidates for this check.

Reproduce the compiler comparison by copying the three Fly runtime
types and their Serde derives from `binding.rs` and `dynamic.rs` into an
isolated edition-2024 package. Wrap the exact calls with
`entry: &mut Value` or `entry: &&Value` as in the repository. For SEO,
retain the borrowed struct field of type `serde_json::Value` and use the
same Serde-derived payload shape (`SeoTargetSlug` stubbed as a string).
Seed the probe's lockfile from the workspace to retain Serde 1.0.229
and serde_json 1.0.157. Run `cargo clippy --lib --message-format=json`
with Rust 1.100.1, then repeat with `-W clippy::all -W clippy::pedantic
-W clippy::nursery -W clippy::redundant_clone -W clippy::clone_on_copy
-W clippy::unnecessary_to_owned`. Neither profile diagnosed the JSON
clones. A direct `filter().next()` control establishes that Clippy ran;
`value.clone().len()` on an owned string emits `redundant_clone` in the
expanded profile.

A release-mode allocator probe used the copied `RuntimeBinding` type
and a valid fixture containing an extension with 1,000 strings. Both
paths accepted it; clone + owned deserialization made 3,039 allocation
calls, and deserializing the borrowed value made 1,023. Both rejected
the missing-required-field case and a large scalar string. JSON null
had the same cost on both paths. This is not a performance result for
all valid payloads, nor evidence that all custom visitors are equivalent.

`P-RUST-JSON-CLONE-FOR-STATUS` retains only this direct AST shape:
the qualified call consumes a clone of a local, a dereferenced local,
or a direct local field; the result is immediately reduced to
`is_ok()` or `is_err()`. The finding points to the clone method.
It does not replace decoding with weaker shape validation or edit
application code.

The default CLI gained exactly ten findings across the selected files:
six in Fly's fragment handling, three in its ID remapping, and one in
SEO bulk import. The existing diagnostics and AST coverage did not
change. Repeat with `hygiene --path <file> --rule
P-RUST-JSON-CLONE-FOR-STATUS --json`. The two focused matcher and
catalog regressions passed.

#### Code quality: unbounded split work before a fixed part count

At `e34e8cd836c16f17b124d0d1e7872bca8981c698` the Forms validators
in `crates/ui/rustok-ui-forms/src/validation.rs:421,449,477,506`
collect all delimiter-separated parts before testing an exact small
count. Forum admin's `looks_like_uuid` helper uses the same pattern
in the slug rename, merge, split, fork and reply-range models. This
is a collection cost check, not an opinion about what values these
validators should accept.

An isolated Rust 1.100.1 edition-2024 probe copied the four Forms
functions and the Forum slug helper verbatim, stubbing only
`FieldError::new`. Run `clippy-driver --edition=2024 --crate-type=lib
--emit=metadata --error-format=json` with defaults, then with
`-W clippy::all -W clippy::pedantic -W clippy::nursery
-W clippy::needless_collect -W clippy::manual_split_once
-W clippy::iter_count`. No diagnostic addressed the split
materialization; several addressed unrelated nested if statements.
The direct length-only `value.split('-').collect::<Vec<_>>().len()`
control emitted `needless_collect` in the expanded profile.

On a synthetic input of 100,000 separators, an optimized replay of
the Forms date parser made 16 allocation calls requesting 4,194,240
bytes cumulatively (not peak live memory), then rejected the string.
A scratch bounded parser that read at most four parts rejected it
with no allocation. Both versions agreed on the sampled valid and
invalid values, including leading/trailing whitespace, extra and
empty segments and non-ASCII input. The scratch parser is not an
application change or a general validation equivalence proof.

Existing `P-RUST-INTERMEDIATE-COLLECT` now recognizes an adjacent
explicit Vec binding created by a direct literal-delimiter split,
followed by a leading exact count (1–16, or two accepted counts)
and a separate indexing or iteration use of those parts in the
checked expression or branch. Bounded `splitn`, dynamic counts,
length-only users and shadowed bindings are excluded from the new
shape. The application code is untouched.

The scoped CLI comparison across eight files found nine new findings:
four in Forms and five in the Forum admin models. Fly's variable-arity
locale parser stayed quiet and Pages retained its existing whitespace
join finding unchanged. All eight parsed, and the previous findings
were unchanged. Run `hygiene --path <file> --rule
P-RUST-INTERMEDIATE-COLLECT --json` to reproduce. Both the new matcher
test and existing whitespace-join regression passed.

#### Code quality: a captured collection searched for each mapped key

At `ff4785566b95f4dd7168268d2940c6bc204b13ba`, Product's axis
label helpers in `crates/modules/rustok-product/admin/src/core/variant_axes.rs:247`
and `combinations.rs:143` search a slice for each mapped value.
The same cost shape appears in Pages' required-locale lookup
(`crates/modules/rustok-pages/src/services/page/artifact_set.rs:393`),
Storefront section links (`apps/storefront/src/section_routes.rs:88`)
and Admin's installed-module lookup
(`apps/admin/src/features/modules/components/modules_list.rs:2495`).
Indexed overrides in Product's
`crates/modules/rustok-product/src/services/catalog/storefront_attributes.rs:154`
and indexed summaries in Forum's
`crates/modules/rustok-forum/src/services/read_model_owner.rs:346`
are negative controls.

The isolated compiler probe preserved the expressions and used typed
string keys, standard slice/Vec iterators and small row structs.
With Rust 1.100.1, run `clippy-driver --edition=2024 --crate-type=lib
--emit=metadata --error-format=json` at defaults and then with
`-W clippy::all -W clippy::pedantic -W clippy::nursery -W clippy::manual_find
-W clippy::manual_contains -W clippy::search_is_some -W clippy::filter_next`.
Both profiles report `manual_contains` for the
`items.iter().any(|item| *item == key)` control. Neither reports the
repeated linear search; some report unrelated projection style in
the reduced fixture.

A synthetic two-sided scaling probe used the Product key-comparison
pattern with 2,000 rows and 2,000 misses. It counted 4,000,000 equality
calls; a first-match BTreeMap replay took 89,360 ordering comparisons
including index construction. It also checked repeated keys, misses
and output order. Comparison counts are not end-to-end timings; the
result does not imply a benefit for small input or changing the code
automatically.

`P-RUST-REPEATED-LINEAR-LOOKUP` currently admits only direct
iter/into_iter mapping or filter-mapping, with a leading local
initializer searching a captured local through iter().find() and
a simple equality of the two items or their fields. Short chains
consuming the found item may wrap the initializer. The rule does not
resolve custom iterators, infer cardinality or change app logic.

The scoped CLI comparison gained exactly five findings across the
seven witness/control files above. All previous diagnostics were
unchanged and every file parsed. Reproduce with `hygiene --path <file>
--rule P-RUST-REPEATED-LINEAR-LOOKUP --json`. Matcher and catalog
regressions passed.

#### Code quality: remove name-only warnings for error mapping

At input `7e5f2c785214bcfb57c7a4910233a446b4d4e7b0` the lexical
matcher reported `.map_err(Constructor)` based on a handful of names.
The four live matches examined were all well typed: Events
`event_dlq_duplicate_alert_observer.rs:422,460` maps parsers returning
`Result<_, String>` into `Error::Validation(String)`; Server
`module_lifecycle.rs:461` and `app_runtime.rs:886` also map producers
whose declared error is `String`. The match is not a type error
merely because the call occurs behind a feature. The copied Events
parsers and mappings compiled in an isolated edition-2024 package.
Pinned Clippy reported nothing on those mappings at defaults or
with `clippy::all`, `pedantic`, `nursery` and `redundant_closure`.

Keep the existing `P-MAP-ERR-STRING-CONVERSION-MISMATCH` ID, but
only import typed Rust diagnostics. Rust 1.100.1 JSON uses E0631
with child notes naming the bound in `Result::<T, E>::map_err`
and the found function signature. Require both the bound and a
single by-value `String` parameter in that signature. Other E0631
sites, non-String mapper parameters and missing detail are not
classified. Other compiler errors, including conversion-bound
failures, stay with Cargo; the adapter does not invent a finding
if they do not carry the specific evidence. No compiler invocation,
lint-level change, CI change or application edit was added to Doctor.

The default CLI loses exactly four findings in the three witness
files, with other diagnostics and AST coverage unchanged. A real
`cargo check --message-format=json` capture with five E0631 errors
produces exactly two Doctor findings: single-line and multiline
`map_err` calls with incompatible String constructors. The unrelated
`Result::map`, an `Option::map` on the same line as a valid
`map_err`, and the numeric constructor are not classified. The
focused import and catalog regressions passed; no full CI was run.

#### Report correctness: compiler-only rules require their input

At input `c7cba49c56a8a170651df07812a76466ca8ff5a7`, a focused
`P-MAP-ERR-STRING-CONVERSION-MISMATCH` report on the isolated bad
mapping fixture returned success and zero findings without a capture.
Importing the actual Cargo JSON for the same file returned two E0631
findings and a failed-build exit. A missing capture is not a clean
result for a selected compiler rule.

Explicit `--rule` selections now consult the catalog and require
`--cargo-diagnostics` whenever they contain a compiler ID. This includes
mixed source/compiler selections, which must not silently return
partial results. The command lists the missing compiler IDs and does
not write a report. A compiler-focused report cannot be combined with
`--staged` or `--only-new`. Doctor still does not start Cargo and cannot
infer coverage from a capture without diagnostics for a file. Default
source-only scans, source-only selectors, and existing CI gates are
unchanged.

The replay now exits 2 without a report when the capture is missing.
With the same real Cargo capture, the report and two findings are
unchanged. Three ordinary Server, Events and Blog reports are
byte-identical to the baseline. Four focused CLI regressions passed.

#### Code quality: Unicode maximum comparisons using named bounds

The initial check covered literal upper bounds only. At
`cf37ea7a624311008e0eb52b5ddf56b5f2283470`, Forms
(`crates/ui/rustok-ui-forms/src/validation.rs:43`) compares a
full Unicode scalar count with its `max: usize` parameter, while
Navigation (`crates/modules/rustok-navigation/src/services/menu.rs:733,748`)
uses named constants for the same computation. The Bundle checks,
Blog's qualified tag limit, and the Core table search guard
use the same direct comparison. The rule does not decide which
numeric limit is correct.

Replay the copied Forms `max_length` and Navigation name/title
functions in an edition-2024 freestanding fixture with the original
string and limit types and stub error constructors. Rust 1.100.1
Clippy did not report their full scalar counts at defaults or with
`-W clippy::all -W clippy::pedantic -W clippy::nursery
-W clippy::bytes_count_to_len -W clippy::iter_count`. A separate
`str.bytes().count()` control emitted `bytes_count_to_len` in both
profiles. Media's bounded filename scan and Forms' exact count
used for both bounds are real negative controls.

With 512 KiB of two-byte scalars and a runtime maximum of 255, one
optimized standalone run observed about 48 us for the full count
and 0.56 us for `chars().nth(max).is_some()`. At exactly 255 scalars,
the full count took about 32 ns and the bounded probe about 110 ns.
The probe agreed on empty, ASCII, multibyte and combining text at
limits including 0 and `usize::MAX`. This is not an application
benchmark or a blanket prescription to replace `count`.

The existing rule now includes plain paths and simple
`crate::`/`self::`/`super::`-relative paths alongside literals.
It does not infer the bound's value or report casts, field reads,
calls, associated constants on an arbitrary type, or a previously
bounded iterator. No production validator is changed.

The scoped CLI comparison across nine files gained 17 named-bound
findings: Forms 1, Navigation 2, Bundles 2, Blog 4, Core 1, Pages 1,
and Order 6. Media's bounded scan stayed unflagged. Existing finding
locations and all other diagnostics were retained, with no AST parse
failures. The focused matcher and CLI rule-filter tests passed.

#### Code quality: let Clippy own discarded map_err causes

At `eca4357e33b38ea02c04488537d6555a00ca1acb`, Doctor's native
`P-RUST-ERROR-CAUSE-DISCARDED` reported wildcard map_err closures
returning literal strings or qualified fieldless variants. Translation
uses such a variant at `crates/modules/rustok-translation/src/progress.rs:925`;
Tenant uses a literal at
`crates/modules/rustok-tenant/admin/src/transport/locale_policy.rs:106`.

Use `tests/fixtures/clippy_error_cause.rs` as `src/lib.rs` in an
isolated edition-2024 package. It preserves those typed call shapes with
minimal local types and includes an error-preserving conversion as a
negative control. With Rust/Clippy 1.100.1, the default capture has no
`map_err_ignore`; explicitly enabling it with `clippy::all`,
`pedantic` and `nursery` reports both variants and the literal,
but not the negative control. Doctor now imports those actual
diagnostics under the existing ID and no longer repeats the source
pattern. Default package lint levels, production error mappings and
redaction are not changed.

Also sampled the standalone scan of files ending in `_evidence.rs`.
That basename still acts as a legacy test hint even for some production
files. Temporarily scanning nine such production files under normal
names uncovered only the publication validation wildcard mapping
(`crates/modules/rustok-modules/src/publication_evidence.rs:101`),
also covered by opt-in Clippy in the isolated probe. No unique native
finding justified changing test-fixture eligibility in this slice.
Leave that cleanup parked until a distinct missed diagnostic warrants it.

The scoped CLI comparison removed nine native warnings across
Translation progress, Tenant locale transport and Cache invalidation;
all other findings in the four checked files were unchanged. A real
default Clippy capture imported zero such observations, and the
explicitly enabled capture imported exactly three. The focused
import, catalog and neighboring AST regressions passed.

### Evidence-first continuation and parked checks

Decision recorded at input main `fd53c388c307978e77c598cc70a891029b06a513`.
These are bounded negative results, **not** a claim that the affected
subsystems or bug classes have no defects. Keep the existing rules, fixtures,
and CI regression coverage. Do not spend another development slice rerunning
the same discovery or extending these exact checks without new evidence:

| Check | What was already observed | When to reopen |
| --- | --- | --- |
| D04 SQL and validation parity | [Doctor CI](https://github.com/RusTokRs/RusTok/actions/runs/50478559693/job/155755604914) reproduced 38 shared findings and zero preview-only findings on the selected corpus. Owner review classified the static SQL identifier allowlist and 37 unit-returning validation calls as false positives. No confirmed defect in that set. | A historical before/after pair or current owner-confirmed defect, or a proposed precision change with real positive controls to show no loss. Do not keep resampling the same corpus for new defects. |
| D05.2 event/cache ordering and cached predecessor | The nine fixed inputs yielded no findings for the compared shapes. Discovery inventoried 6,099 eligible paths and parsed 1,678 candidates with no errors; none had the required starting shape. The Build fan-out, transactional Outbox, and generation-aware cache examples are controls, not defects. | A changed owner contract or a concrete production or historical witness within the intended scope. Do not loosen a name/shape match just to produce warnings. |
| D05.2 tenant-locale cache filter | The owner search found seven `LocalCache<...>` files (owner plus six consumers), no explicit `u64` payload, and no return of the unfiltered value in the locale method. The method returns the filtered `Arc` result. The preview-only copy case was synthetic. | A real pre-filter return or a materially changed cache contract that creates one. Do not repeat the same type inventory. |
| D05.2 spawned inner result | The materializer returns the inner result; event-init shutdown distinguishes a join failure from an ordinary startup rejection. Neither was a loss. The new separated wildcard case was synthetic, not a bug in either owner. | A concrete, unintended discard in a new or historical input with owner evidence; show what Doctor contributes beyond the compiler or an intentional best-effort discard. |

Start with one class of historical behavior defects, not with a new visitor.
Use exact source snapshots of the fixes and their parents, plus comparable
current source. Run the existing producer and any candidate on the same
inputs; record the revision, rule ID, source anchor, parse/incomplete status,
findings before/after, false alarms, and compiler overlap where relevant.
Judge by confirmed misses recovered or false alarms removed without losing
known positives, not by fixture count or total warnings. When neither gain is
demonstrated, leave the production rule alone and choose another defect class.
Use report-only comparison; do not activate a new producer or edit scanned
source as part of this exercise.

#### First replay: pagination offset arithmetic

Built the unchanged baseline Doctor from `fd53c388` with
`cargo build --locked -p rustok-doctor`. Replayed whole-file blobs under
their original paths in disposable directories with
`rustok-doctor hygiene --path <path> --json`, with default source rules
and no imported compiler diagnostics. The baseline uses the legacy producer.
All nine scans had zero AST parse failures. None reported a finding on or
within two lines of the selected offset anchors, or a pagination,
overflow, or checked-arithmetic finding elsewhere in those files.

| Input | Offset anchors | Baseline result |
| --- | --- | --- |
| [Server pagination repair](https://github.com/RusTokRs/RusTok/commit/87725d2f9d665bd8ffd5e6b88ec7903430bd7209) | Parent `e40c50397fd8` line 22; fix line 33; main line 36 | Historical miss; neither fixed input warned. |
| [Fulfillment list repair](https://github.com/RusTokRs/RusTok/commit/b0b67a08886537291e2712ec29d8f6a1061a83bc) | Parent `4842c410415f` line 612; fix lines 612/1257; main lines 956/2592 | Historical miss; neither fixed input warned. |
| [Payment lists](../../../../crates/modules/rustok-payment/src/services/payment.rs) and [shipping profiles](../../../../crates/modules/rustok-commerce/src/services/shipping_profile.rs) at `fd53c388` | `payment.rs:361,476`; `shipping_profile.rs:114` | Three analogous unchecked offset calculations with no baseline warning. The owner DTOs use `u64` and the services clamp page size, but do not establish an upper page bound before multiplying. This is source-level evidence, not an exercised endpoint. |
| [Product catalog control](../../../../crates/modules/rustok-product/src/services/catalog/queries.rs) at `fd53c388` | `queries.rs:12` | No warning against the checked multiplication and signed database-range guard. |

This is a demonstrated coverage gap, not an issue with the existing
`P-RUST-PAGINATION-OFFSET-OPERATOR` contract: the existing rule checks
unusual operators, not the range of ordinary multiplication. Compare one
report-only candidate against these same inputs next. Require it to catch
both historical misses, stay quiet on the fixed/checked controls, and
explain the relevant bound on current owner inputs. Test bounded offsets
as additional negatives. Keep the existing rule unchanged; no candidate
was run here and no scanner, CI workflow, or scanned source was changed.
No suite or endpoint tests were run locally.

#### Candidate replay: bounded page-offset review

Input main: `e849482ddbb5758edc342f21a5e215e73b5aa2f6`. The candidate is
test-only. It compares with the unchanged legacy producer and returns a
source range and the two factor bounds, not a public rule, fix, or warning.
Its harness pairs an explicit owner method with a separately reviewed DTO
declaration. It requires primitive `u64` fields and a direct product:
either the receiver's tail calculation or three adjacent immutable
pagination bindings. The bounded calculation supports literal
`min`/`max`/`clamp` and saturating subtraction; it emits evidence only
when multiplying the modeled maxima cannot fit in `u64`. A bounded page
or checked/saturating product is not a candidate. Earlier relevant owner
access, shadowing, and opaque syntax block the local proof rather than
inviting a guess. This is not a type resolver, a general range analysis,
a database-range rule, a proof of endpoint reachability, or automatic
analysis of all DTOs.

The regular suite pairs original arithmetic excerpts from both historical
before/after repairs with whole-file current Payment, Commerce, Server and
Fulfillment observations and bounded/unsupported controls. The checked
Product calculation is outside this candidate's reviewed inherent-method
shape. For a full historical replay rather than the pinned excerpts, with
the four cited Git objects available locally:

```text
cargo test --locked -p rustok-doctor pagination_replay_exact_historical_blobs -- --ignored --nocapture
```

**Verified outcome (2026-12-19).** Integration `7cdb78697d01`:
[Doctor CI](https://github.com/RusTokRs/RusTok/actions/runs/50480169315/job/155760431170)
passed 507 tests (four ignored) and the separate corpus observation. All
three pagination cases passed; the optional Git-history test was not
run in CI. The locked test-target compile and staged remediation gate
(including scoped Clippy) passed before integration.

A direct report-only replay ran the same candidate and span mapper on the
four exact historical blobs and five current owner methods at
`7339257c51fe8de50a4837f02cd0bc52b63ff70c`. The scanned input files and
Doctor sources in scope are unchanged from the baseline and integration
revisions respectively. The candidate recovered both legacy misses: Server
parent `e40c50397fd8`, line 22, and Fulfillment parent `4842c410415f`,
line 612. Neither repaired blob nor their two current copies produced a
candidate. Three current review items remain:

| Owner method | Arithmetic anchor | Query use |
| --- | --- | --- |
| Payment `list_collections` | [payment.rs:361](../../../../crates/modules/rustok-payment/src/services/payment.rs#L361) | `.offset(offset)` at line 384 |
| Payment `list_refunds` | [payment.rs:476](../../../../crates/modules/rustok-payment/src/services/payment.rs#L476) | `.offset(offset)` at line 518 |
| Commerce `list_shipping_profiles` | [shipping_profile.rs:114](../../../../crates/modules/rustok-commerce/src/services/shipping_profile.rs#L114) | `.offset(offset)` at line 140 |

The page-size clamp does not bound the page factor in these three methods,
and the multiplication is ordinary `u64` arithmetic. This is a source-backed
review finding, not a reproduced endpoint failure. The owner should choose
the out-of-range behavior before changing it. Compare the existing Product
checked-offset path when the offset will be bound as a signed value; do
not copy the Fulfillment saturation policy without reviewing that contract.

The pilot has demonstrated incremental review value. Do not repeat its
discovery or add another shape-only prototype for the same sites. Keep the
existing wrong-operator rule and default scanner unchanged. The next
product decision is whether to expose this evidence as opt-in advisory
output and how to resolve the DTO owner without relying on a hand-picked
test roster. No scanned source, workflow or default CLI was changed.

#### Opt-in pagination review command

Input main: `b6924f01e5e2f58fbca25466853a4e009be0212e`. The verified
pagination calculation is available only through
`cargo xtask doctor pagination-review` (and the equivalent standalone
subcommand). The reviewer selects a single inherent method and supplies
the reviewed DTO file for an external input. No hard-coded owner
roster, automatic type resolution, workspace scan, default hygiene
finding, CI failure threshold, or source change is introduced. The
command reports the evidence and its scope; unsupported calculations
are not presented as safe, and unavailable input or invalid options
are operational errors. The checked and saturating policies remain
owner decisions. See the [owner contract](../README.md#opt-in-pagination-offset-review)
for invocation and exit status. New CLI regressions cover a live
Payment observation, a bounded no-candidate result, incompatible DTO
evidence, out-of-scope inputs, and rejection of write/gate options.

Integration `f4ff5409094c`: [Doctor CI](https://github.com/RusTokRs/RusTok/actions/runs/50481959324/job/155765929032)
passed 510 tests (four ignored), including all three new CLI scenarios,
and the separate selected-corpus observation. The locked test-target
compile, staged remediation gate with Clippy, and diff check passed.
A direct standalone CLI run reported the two Payment candidates and the
Commerce shipping-profile candidate; it returned no candidate on the
fixed Server calculation. No local test suite or endpoint was run.
Do not rescan these same files to rediscover the three report entries;
the command is now available to reviewers. Any default rule or automated
DTO ownership inference is a separate change, requiring independent
evidence of justified scope and precision.

#### Second replay: Chrono expiry and lease arithmetic

Input main: `1faced49fd676b1de43c7047adc019ade1c702b2`. Built Doctor with
`cargo build --locked -p rustok-doctor` and ran the default
`hygiene --path <path> --json` on ten whole-file blobs in disposable
directories, retaining the original paths. No compiler diagnostics were
imported. All ten blobs parsed. No finding was reported on or within two lines of any checked anchor. Both pre-fix operations were silent; fixed versions and current controls were silent at their anchors as well.

| Historical repair | Before | After | Current checked control |
| --- | --- | --- | --- |
| [Installer lock expiry](https://github.com/RusTokRs/RusTok/commit/d72a5cde8ab2bdf217eefff086d8569c371996cc) | `dacf2eea:383`: unchecked addition of a Chrono TTL with a lower bound but no upper bound at the old entry point | `d72a5cde:381`: checked addition returns a typed error before the write | [persistence.rs:650](../../../../crates/utils/rustok-installer-persistence/src/persistence.rs#L650) |
| [Session expiry cap](https://github.com/RusTokRs/RusTok/commit/8f7bcd774030faa531a25344271f7a0710820dcf) | `bca48931:1348`: a checked proposed expiry still evaluated an unchecked cap from a supplied date | `8f7bcd77:1349`: choose the bounded duration before checked addition | [sessions.rs:840](../../../../apps/server/src/services/auth_lifecycle/sessions.rs#L840) |

These are different from literal integer overflow and from Tokio's
monotonic timeout contract. [Pinned Chrono 0.4.45](https://docs.rs/chrono/0.4.45/src/chrono/datetime/mod.rs.html#1525-1537)
makes plain `DateTime + TimeDelta` panic when the result is out of range;
a small duration by itself does not prove safe addition to an arbitrary
supplied date. Do not flag the operator indiscriminately:

- **Contrast controls:** Payment claims cap the duration at 300 seconds;
  Moderation normalizes lease and retry delays to explicit maxima; and
  Commerce return completion validates the lease range. In these exact
  branches the base comes from the local clock, not a general caller
  timestamp. The unchecked spelling alone did not establish a defect.
- **One current API review candidate:** [Alloy's exported lease helper](../../../../crates/modules/alloy/src/model/test_run.rs#L152-L154)
  accepts a caller-supplied `DateTime<Utc>` and adds a fixed lease duration
  without a range check. The four in-repository calls in memory and SeaORM
  storage pass a current clock reading, so this is a boundary contract
  finding, not an observed production failure. Confirm whether external
  callers may supply arbitrary timestamps before broadening the detector
  or changing the helper's contract.

Retain the two historical positive pairs and the owner controls. A future
report-only check must distinguish a supplied timestamp or insufficiently
bounded duration from a local clock plus an owner-bounded duration.
Do not blanket-warn on dates or rerun the same source review for more hits.
No new rule or scanner/runtime change; no local test suite or endpoint run.

#### Candidate replay: unchecked Chrono expiry

Input main: `a9d715d662e90d6223958c906c76d7acb478c7e3`. This test-only
comparison selects one owner routine at a time and records the exact source
range and origin class. A candidate must be an ordinary addition with a
locally evidenced Chrono type or local Chrono clock: either a supplied date
with a Chrono duration, or a local clock with a supplied Chrono duration.
A separate checked addition does not bless an unchecked cap. Earlier relevant
uses or shadowing can block the local proof. The comparison does not infer
named-constant values across owners, resolve types through aliases, infer
endpoint reachability, or traverse nested branches and deferred bodies for
findings. No spelling-based warning is emitted for local clock arithmetic
with a locally constructed duration. That absence is not a range proof.

The package suite compares excerpts from both historical fixes with whole
current owner sources, including Alloy's supplied-date API and the bounded
Payment, Moderation, and Commerce lease controls. An optional test replays
the exact historical Git blobs when available:

```text
cargo test --locked -p rustok-doctor chrono_expiry_replay_exact_historical_blobs -- --ignored
```

A direct read-only replay of the exact historical files with this candidate
and the same source mapper recovered the Installer addition at parent
`dacf2eea:383` and the session cap at parent `bca48931:1348`. The two
repaired files and current Installer emitted no candidate. At the current
checkout, Alloy emitted one candidate at `test_run.rs:153`; the sampled
Payment, Moderation, and Commerce lease methods emitted none. These are
source observations, not an execution of expiry behavior. Locked test-target
compilation, the staged remediation gate including Clippy, and diff check
passed; local test suites were not run.

Integration `9298054cd134`: [Doctor CI](https://github.com/RusTokRs/RusTok/actions/runs/50483858137/job/155771616146)
passed 513 tests (five ignored) and the separate selected-corpus observation.
All three Chrono regressions passed. The optional exact Git-history test
was not run in CI; the separate read-only full-blob replay above supplies
that evidence. Leave the rule test-only while the only current candidate
is a public API boundary and its repository callers are controlled. Do
not repeat this replay unless the owner contract, candidate semantics, or
inputs materially change.

Keep the Alloy result scoped to API review: the known repository callers
supply their clock reading, not an arbitrary timestamp. No default Doctor
rule, application source, or workflow changed.

#### Third replay: eligible rows before the page boundary

Input main: `a9c9ee9650504c26cead78aa13276e9801ab6f67`. Ran unchanged
Doctor using `hygiene --path <path> --json` against ten whole-file blobs
at their original relative paths, without imported compiler diagnostics.
Built with `cargo build --locked -p rustok-doctor`. All ten blobs parsed;
none reported a finding within two lines of a selected count, limit,
row-drop, or cursor anchor. The historical misses remained silent.

| Historical repair | What the old code missed | What the repair does |
| --- | --- | --- |
| [Media list and module list](https://github.com/RusTokRs/RusTok/commit/90debeb1482ab5650c47ae73a6826d9e9189a217) | Parent `6d34632c` counts and pages a broader set, then drops rows without an active blob when mapping the page (lines 2210 and 2282). This can diverge from the returned total. | The active-blob admission predicate is in the shared count/page query before either operation (`90debeb1:2190,2271`). The later `filter_map` remains (`2211,2287`), including on current main. It is not proof that the page was filtered incorrectly. |
| [Forum topic/unread cursor](https://github.com/RusTokRs/RusTok/commit/82c6b8c30a0448e26c0b19e25d136309177c62d9) | Parent `8733706b:644–648` sets lookahead and page size from the candidate rows rather than the admitted sequence. | The repair admits rows as it scans bounded batches and derives continuation from the last returned row only after finding an admitted lookahead (`82c6b8c3:638,645,657`). A SQL batch limit remains and is not a final page boundary. |

These are distinct mechanisms. Do not fold them into the pagination
offset arithmetic rule. The catalog already describes
`P-UNREAD-AUDIENCE-PARITY` and Product's `P-PRODUCT-PAGED-FILTER-PUSHDOWN`
as owner review. This replay is about page completeness, not a new
access-control analysis.

Targeted current contrasts:

- [Brand directory](../../../../crates/modules/rustok-brand/src/services/brand/queries.rs#L89-L99)
  counts its lookahead before dropping empty display names. The ordinary
  [owner writes](../../../../crates/modules/rustok-brand/src/services/brand/commands.rs#L394-L452)
  trim and reject empty slugs and translated names, while the original
  [schema](../../../../crates/modules/rustok-brand/src/migrations/m20260915_000001_create_brands.rs)
  defines non-null strings, not that non-empty invariant. A review question
  for historical or imported data, not a confirmed current defect.
- [Blog tags](../../../../crates/modules/rustok-blog/src/services/post/queries/public_feed.rs#L241-L317)
  return a bounded directory without a page total or continuation.
  [Translation memory](../../../../crates/modules/rustok-translation/src/memory.rs#L243-L311)
  applies a deliberate candidate budget before fuzzy ranking, not a page
  contract. [AI recent runs](../../../../crates/modules/rustok-ai/src/service/profiles.rs#L237-L260)
  filters enrichment IDs, not the selected run page itself. Those nearby
  filters are not equivalent to the Media miss.

A useful comparison must be owner-backed: in Media, trace whether the
eligibility predicate actually governs both count and page, and keep the
repaired same-`filter_map` source as a negative control. Treat Forum's
cursor/lookahead as a separate contract rather than inferring missing
admission from a method name. Do not add a blanket limit-then-filter
warning or repeat the same shortlist. No new rule, workflow or scanned
source changed, and no database test or local test suite was run.

#### Candidate replay: Media count/page eligibility

Input main: `545249998a000777b0ae5ae14c8d5654bca3a338`. The test-only Media
comparison reports three source ranges for the known gap: the count, the
bounded fetch, and the mapping that can discard a row. It requires the same
local query at both read boundaries and checks whether active-blob eligibility
is attached before either read. It recognizes the reviewed owner predicate
body, including the active reference and asset/tenant correlation; a helper
name alone is not sufficient. Historical ready-only admission is conditional
and does not cover the general list. An unchanged `filter_map` behind the
fixed owner query is not a warning. A replaced query, an unreviewed predicate,
or unsupported mapping is unassessed rather than a finding or a proof.

Regular CI covers both historical owner excerpts, whole current Media files
and adverse changes to the query and guard. The optional whole-blob test can
be used when the historical objects are present:

```text
cargo test --locked -p rustok-doctor media_page_replay_exact_historical_blobs -- --ignored
```

In a direct read-only replay of the same candidate on whole source blobs,
parent `6d34632c` produced two witnesses: count/page/drop at
`2201/2202/2210` for the general list and `2273/2274/2282` for the module
list. Only the general-list case had a conditional ready-only predicate.
Both methods were prequalified in `90debeb1` and the current input main;
the mapping that can discard a missing association remains in both. No
database or local test suite was executed.

Integration `3c6f4dc85c81`: locked test-target compilation, scoped
Clippy/remediation gate, and the staged diff check passed. The first CI
run (`50484874015`) was canceled before tests. Its descendant
`b7a06d0d0730` touched only RichText; the ancestor comparison had no
changes to Doctor, its workflow, or these owner inputs.
[Doctor CI on that descendant](https://github.com/RusTokRs/RusTok/actions/runs/50484955438/job/155775034703)
passed 516 tests (six ignored), including the three Media cases and
the separate selected-corpus observation. The optional Git-history test
was not run there; the whole-blob replay above is separate evidence.

The proof is deliberately owner-selected. It does not resolve SeaORM types,
prove SQL equivalence or snapshot consistency, classify Brand as a defect,
or model Forum's admitted cursor/lookahead. No default rule, workflow or
application source changed.

### Continuation protocol

For every new conversation about continuing Doctor, read root
[AGENTS.md](../../../../AGENTS.md), [docs/index.md](../../../../docs/index.md),
this plan, the local owner contract, the active phase's relevant source and tests,
and the [canonical rule catalog](../../../../docs/standards/logic-hygiene-patterns.md).
Refresh main before work and again before integrating. Work on the first
unchecked dependency-ready task within the active scope above; do not restart
completed or deferred phases or invent parallel plans. Use the graph tools when available and manual source/reference
inspection otherwise. This is component development, not activation of the
repository-wide audit ledgers.

Each slice must:
- Resolve the root cause and inspect callers/consumers, not add a duplicate
  workaround. Fix verified defects in its affected surface.
- Add positive, negative and adversarial regression fixtures, preserve existing
  useful tests, and synchronize contract/catalog documentation with behavior.
- Review the diff, run available scoped checks, then commit directly to main
  without force or overwriting concurrent agents' work (maintainer's instruction).
- Update this plan in the same change: task status, completed scope, exact
  evidence and missing verification, remaining defects, and next task.
  Reference the input main SHA and, when known, the integrated commit SHA;
  do not require a self-referential commit hash.
- Mark a task implemented only when its code and tests exist. Mark verified
  only when relevant checks have actually passed. Use explicit pending
  verification or blocked status, never silently check off unexecuted checks.
  Independent tasks may proceed while verification is pending, but do not
  remove an old analyzer or declare a phase complete without its required
  parity and verification evidence.
- Keep this resume block current and compact. In the final response identify
  the integrated commit, actual checks, remaining blockers, and next task.
  Keep the plan's live checkpoint rather than an ever-growing commit diary.

## Current implementation and unresolved risks

Doctor is a standalone repository diagnostic tool and library; xtask delegates
to the same CLI. Current source analysis combines masked lexical views in
`source.rs`, lexical rules in `hygiene/mod.rs` and `hygiene/sql.rs`, Syn AST
visitors in `hygiene/ast.rs` and `hygiene/ast/rust_patterns.rs`, local sequence
rules in `hygiene/ast/rust_patterns/logic.rs`, and suppression review.
`catalog.rs` owns rule IDs and source/compiler/owner-review coverage.
`compiler.rs` imports optional Cargo JSON diagnostics; discovery and reporting
are separate. No resolved Rust types, macro expansion, MIR or general
interprocedural analysis is available.

Previous stabilization addressed Git selection and conflict rejection, per-version
manifests, baseline matching and counts, compiler path aliases, report outputs,
stdout/stderr failures, advisory patches, lexical masks/literal includes, AST
execution contexts, cfg barriers, and local SQL aliases/append/clear. Existing
tests cover many cases but must be run with the project toolchain. SQL still
uses a line/depth heuristic; other analyses independently implement bounded
statement windows and name-based facts. These are migration inputs, not a
reason to keep duplicating flow logic. The current manual benchmark exists but
its timing and peak RSS are not established.

## Target and boundaries

The longer-term target is a compact, shared, intraprocedural analysis core
inside Doctor and a first-class code-security rule category and scan mode.
The active scope above constrains which parts can move forward now. A substantial rewrite
of the existing flow-dependent internals is explicitly in scope, up to replacing
them completely where the new core establishes better evidence. Migrate by
verified vertical slices, not an unverified big-bang rewrite.

- Preserve the standalone binary, reusable library and xtask parity, current
  rule IDs, selection modes, baseline semantics, reports, confidence/impact
  separation, exit codes and owner catalog. Explicitly design and document any
  necessary compatibility change before implementing it.
- Keep Syn as the syntax parser; reuse existing source masks and position
  mapping. Prefer small std-based structures. Consider petgraph only if a
  measured CFG/dominator/graph-algorithm need justifies it after checking the
  workspace dependency catalog. A graph library is not Rust semantic analysis.
- Do not introduce rustc_private/MIR dataflow or rust-analyzer HIR dependencies,
  a mandatory build, compiler plugin, external network service, database,
  runtime/security-module coupling, or separate analysis crate. Revisit an
  external dependency or crate extraction only with documented consumers,
  measured benefits, and applicable architecture governance.
- No full Rust compiler, borrow checker, general pointer/heap alias model,
  arbitrary macro expansion, whole-program/interprocedural fixpoint, full
  symbolic execution, or guaranteed vulnerability detection in this plan.
  Optional narrowly modeled call summaries require evidence and a bounded
  contract. Never imply type resolution or actual runtime proof from syntax.
- Preserve deliberate no-op providers, adapters, error redaction/concealment,
  defensive checks, safe unsafe abstractions and owner-specific invariants.
  Review candidates are not proven defects. Do not loosen gates, suppress
  diagnostics or delete tests to make migration look successful.
- No changes to unrelated domain modules, CI workflow policy or platform
  architecture merely to implement Doctor. If an accepted architecture
  boundary would change, resolve it via the owning ADR before proceeding.

Target organization (names may be refined under the Naming Contract):

```text
src/
  dataflow/                 # shared local bindings, CFG, facts and evidence
  hygiene/                  # existing lexical and AST diagnostics
    ast/                    # AST traversal and migrated rule consumers
    security/               # security-specific source rules where useful
  catalog.rs               # canonical executable rule metadata
  compiler.rs              # optional compiler evidence adapter
  discovery.rs
  report.rs
  cli.rs
  source.rs
```

Do not create empty files or relocate all rules merely to match this sketch.
The neutral core must not depend on SQL, authorization, security rule IDs,
reports, or CLI options. Domain rule consumers own fact meaning and diagnostic
messages; common transfer/merge mechanics have one implementation.

## D00 baseline evidence and rule migration inventory

Source revision: `f515659394bbe869b49c595f04a0a37f1c10cf9c`. Inventory is a source-reference
inspection, not a successful compilation, execution, or proof of correctness.

### D00.1 — Available verification

The execution environment was inspected on 2026-12-15: Linux x86_64,
`pwd` returned `/`; `command -v` found Git and Python 3, but not cargo,
rustc, rustfmt, CodeGraph or GitNexus; `git rev-parse --show-toplevel` did not
resolve a checkout. GitHub file/tree/commit access is available. The following
checks are **blocked, not passed**: cargo check/test/clippy/fmt, xtask coverage
and self-scan/strict parity, remediation gate, documentation verifier and
release benchmark. No runtime baseline, throughput or peak RSS is available.
Record maintainer-provided or local execution results when obtained; resolve
actual baseline failures before claiming parity or removing old code. Do not
repeat environment-only checks on every conversation when the environment
has not changed.

### D00.2 — Source-rule inventory

The executable catalog at the recorded revision has 217 native
source rules and 7 compiler/owner-review rules.
All native IDs below are accounted for exactly once by their primary planned
disposition. D05.5 reviews retained rules before cutover; D06/D07 may also
classify any rule for security without changing its ID. D08 builds on SQL
and security consumers rather than creating a second producer.

Owner keys: L = `src/hygiene/mod.rs` (lexical; SQL delegates to
`src/hygiene/sql.rs`); A = `src/hygiene/ast.rs`; R =
`src/hygiene/ast/rust_patterns.rs`; F =
`src/hygiene/ast/rust_patterns/logic.rs`; S =
`src/hygiene/ast/suppressions.rs`. Function references are source-token
references, including helper/de-duplication sites, not guaranteed exclusive
emission sites. Fixture keys: logic = `tests/logic.rs`; examples =
`tests/hygiene_examples.rs`; cli = `tests/cli.rs`; JSON = one-based entry
in `tests/hygiene_examples.json`. Named test references were obtained from
literal rule-ID mentions; they may assert positive or negative behavior.
An absent direct match is an inventory gap, not proof that no test exists.
Review exact assertions and add missing positive/negative fixtures during
migration. No fixture was executed in this environment.

#### D04.1 — SQL direct local flow (1)

Line/depth maps, format/alias/append/clear evidence; same-line ordering, branch merges and unknown calls unresolved.

| Rule ID | Current source references | Existing fixture references (up to two named tests; JSON entries) |
| --- | --- | --- |
| `P-RAW-SQL-INTERP` | `L::check_rules` | `examples::sql_interpolation_tracks_direct_appends_and_scope_sensitive_clears`; `examples::sql_interpolation_follows_direct_aliases_and_nearest_shadow`; +1 named references; JSON 30, 31, 44 |

D04.1 migration fixture acceptance matrix (authored, not executed):

| Boundary | Required regression evidence / known difference |
| --- | --- |
| Direct format | Literal, raw, captures, named width/precision, escaped braces and unsupported templates; no change to rule identity |
| Local values | Exact binding, replacement, borrow/clone, shadowing, independent absolute format replacement |
| Control flow | Branch join, zero-iteration loop, detached calls, optional enabled/disabled paths; unreachable candidates may differ from lexical findings |
| Mutation | Direct append, local fragments, bounded possible alias component, typed clear, conditional clear; arbitrary receiver semantics remain unresolved |
| Coverage | Test/migration scope eligibility, optional roots and nested calls, ambiguous/unmapped operands, unsupported templates and resource limits |
| Reporting | Original byte ranges; compare legacy dot-line against preview method range, preserve same-line multiplicity; one public producer |

Verification gate: run `cargo check -p rustok-doctor`, `cargo test -p rustok-doctor`
(including the SQL flow preview and existing lexical/JSON/CLI regressions),
scoped Clippy and the repository remediation gate. Review the D04.3 selected
corpus differences individually, including unsupported syntax and fallback
coverage. No unchecked absence is a safety proof; no switch or removal of the
lexical producer before the required evidence. These are acceptance criteria,
not results. D04.1 remains unchecked; D04.2 fixture development can proceed
without enabling either new production consumer.

#### D04.2 — Validation and value identity (8)

Adjacent statement/name guards and bounded windows; no reaching definitions or dominance.

| Rule ID | Current source references | Existing fixture references (up to two named tests; JSON entries) |
| --- | --- | --- |
| `P-CHECK-THEN-UNWRAP` | `L::check_rules` | `examples::identifies_check_then_unwrap_pattern`; `examples::identifies_check_then_expect_pattern`; +1 named references |
| `P-RUST-INVERTED-RESULT-GUARD` | `F::check_logic_if` | `logic::reports_narrow_logic_candidates`; `logic::preserves_distinct_effectful_and_handled_expressions` |
| `P-RUST-IGNORED-VALIDATION-RESULT` | `F::check_logic_statement` | `logic::reports_narrow_logic_candidates`; `logic::preserves_distinct_effectful_and_handled_expressions` |
| `P-RUST-VALIDATION-BEFORE-SUCCESS` | `F::check_flow_pair` | `logic::reports_local_data_flow_and_ordering_candidates`; `logic::local_flow_rules_preserve_consumers_and_explicit_propagation`; +4 named references |
| `P-RUST-GUARD-TARGET-MISMATCH` | `F::check_flow_pair` | `logic::reports_local_data_flow_and_ordering_candidates`; `logic::local_flow_rules_preserve_consumers_and_explicit_propagation` |
| `P-RUST-MUTATION-BEFORE-VALIDATION` | `F::check_flow_pair` | `logic::reports_local_data_flow_and_ordering_candidates`; `logic::local_flow_rules_preserve_consumers_and_explicit_propagation` |
| `P-RUST-VALIDATION-RESULT-REPLACED` | `F::check_effect_pair` | `logic::detects_bounded_flow_and_effect_lifecycle_candidates`; `logic::bounded_flow_stops_at_uses_unknown_effects_and_new_validation` |
| `P-RUST-STALE-VALIDATION` | `F::check_stale_validation` | `logic::detects_bounded_flow_and_effect_lifecycle_candidates`; `logic::bounded_flow_stops_at_uses_unknown_effects_and_new_validation`; +2 named references |

D04.2 fixture acceptance matrix (authored, not executed):

| Rule | Required comparison and boundary evidence |
| --- | --- |
| P-CHECK-THEN-UNWRAP | Direct and negated predicates, true/false/merged outcomes, short circuit, unreachable sites, same-binding shadow/reassignment, repeat-definition paths; no safety proof |
| P-RUST-INVERTED-RESULT-GUARD | Conventional Result polarity, explicit return, false continuation, changed origins, unknown effects, deliberate recovery |
| P-RUST-IGNORED-VALIDATION-RESULT | Semicolon, wildcard, await; exclude propagated, returned, nested operands; no inferred return contract |
| P-RUST-VALIDATION-BEFORE-SUCCESS | Named decision, direct root-tail and explicit unit success, intervening reads, hidden consumers and detached paths |
| P-RUST-GUARD-TARGET-MISMATCH | Rejecting continuation, different local identity, observed reference overlap, stale checked version |
| P-RUST-MUTATION-BEFORE-VALIDATION | Propagated operation, same definition, dominance, branch bypass, root separation and repeated definition boundary |
| P-RUST-VALIDATION-RESULT-REPLACED | Boolean assignment and same-scope shadow, visible/hidden consumers, unrelated scopes and unreachable replacement |
| P-RUST-STALE-VALIDATION | Direct/named rejecting decisions, explicit replacement, fresh check, self assignment, ambiguous versions |

Compare by rule ID and legacy-oriented anchor, retain original byte ranges
and witness multiplicity. Scope exclusions, incomplete coverage and
legacy-only/preview-only differences must remain distinct. A positive
candidate is advisory; absence is not proof of a safe operation. Run
`cargo check -p rustok-doctor`, `cargo test -p rustok-doctor`, scoped
Clippy and the repository remediation gate; review selected D04.3 corpus
deltas and CLI/JSON contracts. No production producer switch or legacy
removal before evidence is recorded.

D04.2 validation-pair parity follow-up: legacy and CFG preview now share
the same syntactic pair selectors for VALIDATION-RESULT-REPLACED and
STALE-VALIDATION. Preview candidates are additionally restricted to the
legacy statement windows; benign intervening statements, nested-scope
shadows, detached replacements and receiver/target identity exclusions
remain negative controls. Positive parity fixtures cover assignment,
same-scope shadow, direct replacement and named decisions. Fixtures
authored, unrun. Negative parity assertions cover fresh revalidation,
self-assignment, named-decision recomputation, unknown effects and detached
replacement. The former `--locked` blocker is resolved on main: the
`icu_list` entry in `Cargo.lock` now includes its missing `serde`
dependency (lock update `aaa5bae8`). CI run `49729960695` compiled the
Doctor crate, passed all 276 unit tests and the CLI suite (50 passed, one
ignored), and passed the other 108 integration tests. One logic integration
test still exposes a false positive for a `100f32` percentage divisor.
No producer switch. D04.2 remains unchecked pending a clean rerun.

#### D05.1 — Authority, identity and guarded query facts (13)

Named roles, guard/fallback shapes and adjacent query use; owner policy, actual types and path coverage unresolved.

| Rule ID | Current source references | Existing fixture references (up to two named tests; JSON entries) |
| --- | --- | --- |
| `P-BOUNDED-OWNER-FACTS` | `L::check_rules` | `examples::identifies_raw_owner_fields_alongside_bounded_facts` |
| `P-FAIL-CLOSED` | `L::check_rules` | `cli::invalid_ref_and_thresholds_preserve_exit_codes`; JSON 32, 33, 34, 35, 40 |
| `P-NIL-IDENTITY-FALLBACK` | `L::check_rules` | `examples::tenant_fallback_prefers_specific_diagnostic_without_hiding_independent_identity`; JSON 51 |
| `P-NIL-UUID-COMPARE` | `L::check_rules` | `examples::nil_uuid_comparison_is_an_idiom_review_not_a_proven_defect` |
| `P-RELEASE-SECURITY-MODE-DRIFT` | `L::check_rules` | `examples::identifies_debug_assertions_outside_canonical_settings_owner` |
| `P-RUST-VALIDATION-FAIL-OPEN` | `F::check_logic_method` | `logic::detects_local_branch_and_invariant_candidates`; `logic::branch_and_invariant_rules_preserve_distinct_behaviors` |
| `P-RUST-IDENTITY-FIELD-SELF-CHECK` | `F::check_domain_guard` | `logic::detects_local_domain_invariant_candidates`; `logic::domain_invariant_rules_preserve_independent_checks_and_mappings` |
| `P-RUST-TENANT-FIELD-IDENTITY-MISMATCH` | `F::check_logic_struct` | `logic::detects_local_domain_invariant_candidates`; `logic::domain_invariant_rules_preserve_independent_checks_and_mappings`; +1 named references |
| `P-RUST-FILTERED-QUERY-NOT-EXECUTED` | `F::check_data_sequence` | `logic::detects_local_data_integrity_candidates`; `logic::data_integrity_rules_preserve_explicit_update_and_boundary_contracts` |
| `P-RUST-FORWARDING-AUTHORITY-OMITTED` | `F::check_logic_forwarding` | `logic::detects_direct_delegation_and_error_boundary_candidates`; `logic::component_rules_preserve_distinct_calls_and_explicit_error_contracts`; +1 named references |
| `P-RUST-FORWARDING-QUERY-PARAMETER-OMITTED` | `F::check_logic_forwarding` | `logic::detects_direct_delegation_and_error_boundary_candidates`; `logic::component_rules_preserve_distinct_calls_and_explicit_error_contracts` |
| `P-RUST-AUTH-ERROR-AS-NOT-FOUND` | `F::check_error_mapping` | `logic::detects_direct_delegation_and_error_boundary_candidates`; `logic::component_rules_preserve_distinct_calls_and_explicit_error_contracts`; +1 named references |
| `P-TENANT-FALLBACK-LEAK` | `L::check_rules` | `examples::identifies_post_hoc_in_memory_tenant_checks`; `examples::tenant_fallback_prefers_specific_diagnostic_without_hiding_independent_identity`; JSON 51, 52, 53, 54, 55 |

D05.1 compiler compatibility follow-up: the shared mapping-arm collector now
recognizes Syn 3 guarded patterns (`Pat::Guard`) instead of the removed
`Arm::guard` field. Guarded denial and permission-scope arms remain outside
the unconditional mapping preview. The focused collector regression was
authored, not executed. Input main: `0a5aac39cb29480990d9ec02ec34f7dfbbec77f7`.
The D04 verification gates and production producer selection are unchanged.

#### D05.2 — Mutation, lifecycle and effect ordering (22)

Adjacent effects, local transaction evidence and call names; external effects, resource identity, compensation, and deferred execution unresolved.

| Rule ID | Current source references | Existing fixture references (up to two named tests; JSON entries) |
| --- | --- | --- |
| `P-OUTBOX-DETACHED` | `L::check_rules`, `R::finish_transaction_scope` | `examples::transactional_publications_respect_deferred_execution_scopes`; JSON 29 |
| `P-RUST-MUTATION-BEFORE-SUCCESS` | `F::check_flow_pair` | `logic::reports_local_data_flow_and_ordering_candidates`; `logic::local_flow_rules_preserve_consumers_and_explicit_propagation`; +3 named references |
| `P-RUST-REPEATED-MUTATION` | `F::check_flow_pair` | `logic::reports_local_data_flow_and_ordering_candidates`; `logic::local_flow_rules_preserve_consumers_and_explicit_propagation`; +2 named references |
| `P-RUST-PARTIAL-MUTATION-SEQUENCE` | `F::check_effect_pair` | `logic::detects_bounded_flow_and_effect_lifecycle_candidates`; `logic::bounded_flow_stops_at_uses_unknown_effects_and_new_validation`; +1 named references |
| `P-RUST-TRANSACTION-AFTER-FINALIZATION` | `F::check_effect_pair` | `logic::detects_bounded_flow_and_effect_lifecycle_candidates`; `logic::bounded_flow_stops_at_uses_unknown_effects_and_new_validation` |
| `P-RUST-RETRY-UNCLASSIFIED-MUTATION` | `F::check_effect_pair` | `logic::detects_bounded_flow_and_effect_lifecycle_candidates`; `logic::bounded_flow_stops_at_uses_unknown_effects_and_new_validation`; +1 named references |
| `P-RUST-SUCCESS-BEFORE-MUTATION` | `F::check_effect_pair` | `logic::detects_bounded_flow_and_effect_lifecycle_candidates`; `logic::bounded_flow_stops_at_uses_unknown_effects_and_new_validation` |
| `P-RUST-PRE-MUTATION-SNAPSHOT-RETURNED` | `F::check_invariant_sequence` | `logic::detects_local_branch_and_invariant_candidates`; `logic::branch_and_invariant_rules_preserve_distinct_behaviors`; +1 named references |
| `P-RUST-LOOP-FIRST-SUCCESS` | `F::check_logic_for` | `logic::detects_local_branch_and_invariant_candidates`; `logic::branch_and_invariant_rules_preserve_distinct_behaviors`; +1 named references |
| `P-RUST-JOIN-INNER-RESULT-DISCARDED` | `F::check_async_state_sequence` | `logic::detects_local_async_and_state_consistency_candidates`; `logic::async_state_rules_preserve_propagation_order_and_distinct_effects`; +1 named references |
| `P-RUST-EVENT-BEFORE-MUTATION` | `F::check_async_state_sequence` | `logic::detects_local_async_and_state_consistency_candidates`; `logic::async_state_rules_preserve_propagation_order_and_distinct_effects` |
| `P-RUST-REPEATED-EVENT-PUBLICATION` | `F::check_async_state_sequence` | `logic::detects_local_async_and_state_consistency_candidates`; `logic::async_state_rules_preserve_propagation_order_and_distinct_effects` |
| `P-RUST-CACHE-INVALIDATION-BEFORE-MUTATION` | `F::check_async_state_sequence` | `logic::detects_local_async_and_state_consistency_candidates`; `logic::async_state_rules_preserve_propagation_order_and_distinct_effects`; +1 named references |
| `P-RUST-CACHED-PRE-MUTATION-RETURNED` | `F::check_async_state_sequence` | `logic::detects_local_async_and_state_consistency_candidates`; `logic::async_state_rules_preserve_propagation_order_and_distinct_effects` |
| `P-RUST-RESOURCE-USED-AFTER-CLOSE` | `F::check_async_state_sequence` | `logic::detects_local_async_and_state_consistency_candidates`; `logic::async_state_rules_preserve_propagation_order_and_distinct_effects` |
| `P-RUST-COLLECTION-COUNTER-DIRECTION` | `F::check_async_state_sequence` | `logic::detects_local_async_and_state_consistency_candidates`; `logic::async_state_rules_preserve_propagation_order_and_distinct_effects` |
| `P-RUST-ZERO-AFFECTED-ROWS-SUCCESS` | `F::check_data_sequence` | `logic::detects_local_data_integrity_candidates`; `logic::data_integrity_rules_preserve_explicit_update_and_boundary_contracts` |
| `P-RUST-AFFECTED-ROWS-DISCARDED` | `F::check_data_sequence` | `logic::detects_local_data_integrity_candidates`; `logic::data_integrity_rules_preserve_explicit_update_and_boundary_contracts` |
| `P-RUST-VERSION-CONFLICT-ON-EQUALITY` | `F::check_version_guard` | `logic::detects_local_data_integrity_candidates`; `logic::data_integrity_rules_preserve_explicit_update_and_boundary_contracts` |
| `P-RUST-RETRY-WITHOUT-BOUND` | `R::visit_expr_loop` | `examples::ast_rust_engineering_reviews_concurrency_and_resource_bounds`; `cli::coverage_reports_the_repository_catalog_and_detects_missing_documentation` |
| `P-SILENT-EVENT-DISCARD` | `L::check_rules` | `examples::event_discard_is_advisory_and_excludes_propagated_results` |
| `P-TXN-ROLLBACK-SWALLOW` | `L::check_rules` | `examples::identifies_transaction_error_to_option_without_duplicate_let_findings`; `examples::propagated_errors_are_not_reported_as_discarded`; JSON 5, 58 |

  Fifth implementation slice: singleton origin consumers now reject a tracked
  candidate when the same fact also contains an unknown alternative. Applied
  to result lifecycle, ordered validation targets, replaced validation
  results and derivation queries; unknown is not silently treated as a
  one-definition proof. Two preview regressions cover unknown effects between
  validation/replacement and mutation. Fixtures authored, unrun; no activation.
  Input main: `f49dcfc03ba892e77a0166a22dfa2d02caebf6c3`.
  Sixth implementation slice: direct named-field assignments through a local
  base now have an explicit CFG node and a bounded place-mutation transfer.
  The test-only success-before-mutation preview links a true success-shaped
  field write to a later ?-propagated mutation only when the write dominates,
  the base is not rebound, any method receiver remains the same singleton
  local definition with a known disjoint local alias set, and no
  intervening call, await, fallible operation, opaque effect or field write
  exists. Unknown aliases suppress candidates. Direct free-function and awaited
  method forms are covered. Four regression fixtures plus a CFG residual-edge
  fixture authored, unrun;
  preview is not activated. Input main: `3a6ba8a87822e0a55137b36d0e29340bc2d9433e`.
#### D05.3 — Lost values and branch invariants (26)

Adjacent statements, bounded literal gaps and syntactic predicates; reaching definitions, side effects, aliasing and path coverage unresolved.

| Rule ID | Current source references | Existing fixture references (up to two named tests; JSON entries) |
| --- | --- | --- |
| `P-ANTI-SWALLOW` | `L::check_rules` | `examples::propagated_errors_are_not_reported_as_discarded`; `examples::identifies_unsupervised_task_spawns_without_flagging_supervised_or_tail_returns`; JSON 1, 8, 59 |
| `P-RUST-SELF-COMPARISON` | `F::check_logic_binary` | `logic::reports_narrow_logic_candidates`; `logic::preserves_distinct_effectful_and_handled_expressions` |
| `P-RUST-REPEATED-CONDITION` | `F::check_logic_binary`, `F::check_logic_if` | `logic::reports_narrow_logic_candidates`; `logic::preserves_distinct_effectful_and_handled_expressions`; +1 named references |
| `P-RUST-CONTRADICTORY-CONDITION` | `F::check_logic_binary` | `logic::reports_narrow_logic_candidates`; `logic::preserves_distinct_effectful_and_handled_expressions`; +1 named references |
| `P-RUST-IDENTICAL-VALUE-BRANCHES` | `F::check_logic_if` | `logic::reports_narrow_logic_candidates`; `logic::preserves_distinct_effectful_and_handled_expressions` |
| `P-RUST-DISCARDED-CALCULATION` | `F::check_logic_statement` | `logic::reports_narrow_logic_candidates`; `logic::preserves_distinct_effectful_and_handled_expressions` |
| `P-RUST-CONFIG-SHADOWED-BY-LITERAL` | `F::check_logic_block` | `logic::reports_narrow_logic_candidates`; `logic::preserves_distinct_effectful_and_handled_expressions`; +1 named references |
| `P-RUST-IMMEDIATE-STATE-OVERWRITE` | `F::check_logic_block` | `logic::reports_narrow_logic_candidates`; `logic::preserves_distinct_effectful_and_handled_expressions` |
| `P-RUST-CALCULATION-OVERWRITTEN` | `F::check_flow_pair` | `logic::reports_local_data_flow_and_ordering_candidates`; `logic::local_flow_rules_preserve_consumers_and_explicit_propagation`; +2 named references |
| `P-RUST-INDEX-UPPER-BOUND-GAP` | `F::check_invariant_sequence` | `logic::detects_local_branch_and_invariant_candidates`; `logic::branch_and_invariant_rules_preserve_distinct_behaviors` |
| `P-RUST-REQUIRED-FIELDS-CONJUNCTION` | `F::check_domain_guard` | `logic::detects_local_domain_invariant_candidates`; `logic::domain_invariant_rules_preserve_independent_checks_and_mappings` |
| `P-RUST-IMPOSSIBLE-RANGE-REJECTION` | `F::check_domain_guard` | `logic::detects_local_domain_invariant_candidates`; `logic::domain_invariant_rules_preserve_independent_checks_and_mappings`; +1 named references |
| `P-RUST-IDENTITY-RESET-ON-UPDATE` | `F::check_logic_struct` | `logic::detects_local_domain_invariant_candidates`; `logic::domain_invariant_rules_preserve_independent_checks_and_mappings`; +1 named references |
| `P-RUST-RECIPROCAL-FIELD-MAPPING` | `F::check_logic_struct` | `logic::detects_local_domain_invariant_candidates`; `logic::domain_invariant_rules_preserve_independent_checks_and_mappings` |
| `P-RUST-INVERTED-EMPTY-GUARD` | `F::check_domain_sequence` | `logic::detects_local_domain_invariant_candidates`; `logic::domain_invariant_rules_preserve_independent_checks_and_mappings` |
| `P-RUST-PATCH-ABSENCE-DEFAULT-OVERWRITE` | `F::check_patch_assignment` | `logic::detects_local_data_integrity_candidates`; `logic::data_integrity_rules_preserve_explicit_update_and_boundary_contracts` |
| `P-RUST-DATA-FIELD-RESET-ON-UPDATE` | `F::check_logic_struct` | `logic::detects_local_data_integrity_candidates`; `logic::data_integrity_rules_preserve_explicit_update_and_boundary_contracts` |
| `P-RUST-JSON-STRING-DOUBLE-ENCODING` | `F::check_data_sequence` | `logic::detects_local_data_integrity_candidates`; `logic::data_integrity_rules_preserve_explicit_update_and_boundary_contracts` |
| `P-RUST-FORWARDING-CONFIG-LITERAL` | `F::check_logic_forwarding` | `logic::detects_direct_delegation_and_error_boundary_candidates`; `logic::component_rules_preserve_distinct_calls_and_explicit_error_contracts` |
| `P-RUST-FORWARDING-INPUT-OMITTED` | `F::check_logic_forwarding` | `logic::detects_direct_delegation_and_error_boundary_candidates`; `logic::component_rules_preserve_distinct_calls_and_explicit_error_contracts`; +1 named references |
| `P-RUST-FORWARDING-ARGUMENT-ORDER` | `F::check_logic_forwarding` | `logic::detects_direct_delegation_and_error_boundary_candidates`; `logic::component_rules_preserve_distinct_calls_and_explicit_error_contracts`; +1 named references |
| `P-RUST-FORWARDING-DUPLICATE-ARGUMENT` | `F::check_logic_forwarding` | `logic::detects_direct_delegation_and_error_boundary_candidates`; `logic::component_rules_preserve_distinct_calls_and_explicit_error_contracts`; +1 named references |
| `P-RUST-IDENTICAL-CONSTANT-BRANCHES` | `R::visit_expr_if` | `examples::ast_rust_engineering_reviews_trivial_abstraction_boundaries`; `cli::coverage_reports_the_repository_catalog_and_detects_missing_documentation` |
| `P-RUST-REDUNDANT-ZERO-FILL` | `R::visit_block` | `examples::ast_rust_engineering_reviews_raw_ownership_and_initialization`; `cli::coverage_reports_the_repository_catalog_and_detects_missing_documentation` |
| `P-RUST-REPEATED-SORT` | `R::visit_block` | `examples::ast_rust_engineering_reviews_iterator_and_conversion_candidates`; `cli::coverage_reports_the_repository_catalog_and_detects_missing_documentation` |
| `P-RUST-SORT-FOR-EXTREMUM` | `R::visit_block` | `examples::ast_rust_engineering_reviews_iterator_and_conversion_candidates`; `cli::coverage_reports_the_repository_catalog_and_detects_missing_documentation` |

#### D05.4 — Execution contexts, ownership and resource facts (39)

Lexical depth and AST visitor context, bounded local read-use and direct receiver shapes; precise captures, suspension, liveness and types unresolved.

| Rule ID | Current source references | Existing fixture references (up to two named tests; JSON entries) |
| --- | --- | --- |
| `P-ATOMIC-BACKPRESSURE` | `L::check_rules` | No direct ID match; review fixtures |
| `P-BATCH-QUERY` | `L::check_rules` | `examples::detects_queries_after_an_inner_loop`; JSON 3, 4 |
| `P-BLOCKING-IO-IN-ASYNC` | `L::scan_crate_source_with_status`, `R::visit_expr_method_call`, `R::visit_expr_call` | `examples::identifies_blocking_io_in_async_code`; `examples::identifies_sync_process_command_in_async_fn`; +3 named references |
| `P-CLIENT-PER-REQUEST` | `L::check_rules`, `R::visit_expr_call` | `examples::identifies_client_per_request_allocation_in_async_or_loops`; `examples::detects_real_channel_admin_client_per_request`; +2 named references |
| `P-HOTPATH-ALLOC` | `L::check_rules` | JSON 10, 41 |
| `P-LEPTOS-DEAD-SIGNAL` | `L::check_rules` | JSON 15, 16, 17, 18, 19, 20 |
| `P-LOOP-HELPER-AWAIT` | `L::check_rules` | No direct ID match; review fixtures |
| `P-ORPHAN-SPAWN` | `L::check_rules` | `examples::identifies_unsupervised_task_spawns_without_flagging_supervised_or_tail_returns` |
| `P-RUST-ALLOCATING-TELEMETRY-HOTPATH` | `R::visit_macro` | `examples::ast_rust_engineering_reviews_api_and_async_mutex_candidates`; `cli::coverage_reports_the_repository_catalog_and_detects_missing_documentation` |
| `P-RUST-ASYNC-BUSY-WAIT` | `R::report_async_spin` | `examples::ast_rust_engineering_reviews_concurrency_and_resource_bounds`; `cli::coverage_reports_the_repository_catalog_and_detects_missing_documentation` |
| `P-RUST-ASYNC-MUTEX-OVERUSE` | `R::report_short_async_lock` | `examples::ast_rust_engineering_reviews_api_and_async_mutex_candidates`; `cli::coverage_reports_the_repository_catalog_and_detects_missing_documentation` |
| `P-RUST-BLOCKING-TASK-CANCELLATION` | `R::report_blocking_task_cancellation` | `examples::ast_rust_engineering_reviews_drop_cancellation_and_io_failure`; `cli::coverage_reports_the_repository_catalog_and_detects_missing_documentation` |
| `P-RUST-BLOCK-ON-IN-ASYNC` | `R::visit_expr_call` | `examples::ast_rust_engineering_reviews_capacity_and_async_boundaries`; `cli::coverage_reports_the_repository_catalog_and_detects_missing_documentation` |
| `P-RUST-DROP-BLOCKING` | `R::visit_item_impl` | `examples::ast_rust_engineering_reviews_drop_cancellation_and_io_failure`; `examples::production_ast_visitors_exclude_nested_test_only_expressions`; +1 named references |
| `P-RUST-DROP-PANIC` | `R::visit_item_impl` | `examples::ast_rust_engineering_reviews_drop_cancellation_and_io_failure`; `examples::production_ast_visitors_exclude_nested_test_only_expressions`; +1 named references |
| `P-RUST-FFI-UNWIND-BOUNDARY` | `A::check_ffi_boundary` | `examples::ast_ffi_rule_only_flags_panic_risks_at_non_unwinding_boundaries`; `examples::production_ast_visitors_exclude_nested_test_only_expressions` |
| `P-RUST-FILE-SYNC-IN-LOOP` | `R::visit_expr_call` | `examples::ast_rust_engineering_reviews_stream_limits_and_repeated_io`; `cli::coverage_reports_the_repository_catalog_and_detects_missing_documentation` |
| `P-RUST-FLUSH-IN-LOOP` | `R::visit_expr_call` | `examples::ast_rust_engineering_reviews_io_and_timer_boundaries`; `cli::coverage_reports_the_repository_catalog_and_detects_missing_documentation` |
| `P-RUST-HASHMAP-DOUBLE-LOOKUP` | `R::visit_expr_if` | `examples::ast_rust_engineering_reports_negated_contains_key_then_same_map_insert`; `examples::ast_rust_engineering_reviews_algorithmic_cost_and_same_key_lookup` |
| `P-RUST-INTERVAL-RECREATED-IN-LOOP` | `R::visit_expr_call` | `examples::ast_rust_engineering_reviews_io_and_timer_boundaries`; `cli::coverage_reports_the_repository_catalog_and_detects_missing_documentation` |
| `P-RUST-LINEAR-DEDUP-LOOP` | `R::visit_expr_for_loop` | `examples::ast_rust_engineering_reviews_algorithmic_cost_and_same_key_lookup`; `cli::coverage_reports_the_repository_catalog_and_detects_missing_documentation` |
| `P-RUST-OWNED-ARGUMENT-NOT-CONSUMED` | `R::visit_item_fn` | `examples::ast_rust_engineering_reviews_local_ownership_layout_and_scalar_locks`; `cli::coverage_reports_the_repository_catalog_and_detects_missing_documentation` |
| `P-RUST-REFERENCE-COUNTING-OVERUSE` | `R::report_reference_counting` | `examples::ast_rust_engineering_reviews_local_ownership_layout_and_scalar_locks`; `examples::reference_counting_review_stops_on_shadowing_conditional_and_incomplete_uses`; +1 named references |
| `P-RUST-REGEX-COMPILE-IN-LOOP` | `R::visit_expr_call` | `examples::ast_rust_engineering_reviews_io_and_timer_boundaries`; `cli::coverage_reports_the_repository_catalog_and_detects_missing_documentation` |
| `P-RUST-REPEATED-FILE-READ` | `R::visit_expr_call` | `examples::ast_rust_engineering_reviews_stream_limits_and_repeated_io`; `cli::coverage_reports_the_repository_catalog_and_detects_missing_documentation` |
| `P-RUST-REPEATED-SHRINK-TO-FIT` | `R::visit_expr_method_call` | `examples::ast_rust_engineering_tracks_only_repeated_loop_regions` |
| `P-RUST-REUSE-HOT-ALLOCATIONS` | `R::visit_local` | `examples::ast_rust_engineering_reviews_capacity_and_async_boundaries`; `examples::ast_execution_context_does_not_leak_into_nested_const_or_static_items`; +1 named references |
| `P-RUST-RUNTIME-CREATION-IN-LOOP` | `R::visit_expr_call` | `examples::ast_rust_engineering_reviews_concurrency_and_resource_bounds`; `cli::coverage_reports_the_repository_catalog_and_detects_missing_documentation` |
| `P-RUST-SEQUENTIAL-HTTP-GET` | `R::visit_block` | `examples::ast_rust_engineering_reviews_stream_limits_and_repeated_io`; `cli::coverage_reports_the_repository_catalog_and_detects_missing_documentation` |
| `P-RUST-SLICE-MEMBERSHIP-IN-LOOP` | `R::visit_expr_method_call` | `examples::ast_rust_engineering_reviews_algorithmic_cost_and_same_key_lookup`; `cli::coverage_reports_the_repository_catalog_and_detects_missing_documentation` |
| `P-RUST-STRING-REBUILD-IN-LOOP` | `R::visit_expr_assign` | `examples::ast_rust_engineering_reviews_iterator_and_conversion_candidates`; `cli::coverage_reports_the_repository_catalog_and_detects_missing_documentation` |
| `P-RUST-THREAD-SPAWN-IN-LOOP` | `R::visit_expr_call` | `examples::ast_rust_engineering_reviews_concurrency_and_resource_bounds`; `cli::coverage_reports_the_repository_catalog_and_detects_missing_documentation` |
| `P-RUST-UNBOUNDED-TASK-FANOUT` | `R::visit_expr_method_call` | `examples::ast_rust_engineering_reviews_capacity_and_async_boundaries`; `cli::coverage_reports_the_repository_catalog_and_detects_missing_documentation` |
| `P-RUST-UNPLANNED-COLLECTION-GROWTH` | `R::visit_block` | `examples::ast_rust_engineering_reviews_capacity_and_async_boundaries`; `cli::coverage_reports_the_repository_catalog_and_detects_missing_documentation` |
| `P-RUST-VEC-FRONT-REMOVE` | `R::visit_expr_method_call` | `examples::ast_rust_engineering_reports_front_removal_only_inside_loops`; `examples::ast_rust_engineering_tracks_only_repeated_loop_regions` |
| `P-RUST-LOCK-ORDER-CYCLE` | `A::check_lock_order` | `examples::ast_lock_order_rule_requires_opposite_live_guard_order`; `examples::lock_order_index_uses_earlier_methods_and_respects_conditional_barriers`; +1 named references |
| `P-SYNC-LOCK-AWAIT` | `L::scan_crate_source_with_status` | `examples::lock_order_requires_direct_lock_shaped_acquisition`; JSON 2, 48 |
| `P-SYNC-SLEEP-AWAIT` | `L::scan_crate_source_with_status`, `R::visit_expr_call` | `examples::ast_execution_context_does_not_leak_into_nested_const_or_static_items`; `examples::ast_test_only_array_and_repeat_expressions_do_not_leak_into_production`; +1 named references; JSON 21, 22, 23, 24, 25, 26, 50 |
| `P-UNBOUNDED-ALLOC-OOM` | `L::check_rules` | `examples::identifies_unbounded_network_buffer_allocation_and_respects_guards`; `examples::unrelated_checks_do_not_suppress_network_allocation_candidates` |

#### D07 review — Security-specific shapes; retain native checks unless better local flow is demonstrated (30)

Direct syntax or narrow safety contract; compiler/type/owner evidence needed for stronger claims. Revisit in security inventory, not a reason to rewrite syntax-only checks.

| Rule ID | Current source references | Existing fixture references (up to two named tests; JSON entries) |
| --- | --- | --- |
| `P-BYTE-SLICE-PANIC` | `L::check_rules` | No direct ID match; review fixtures |
| `P-ID-ENTROPY` | `L::check_rules` | JSON 12, 42 |
| `P-LOG-RAW-PRINT` | `L::check_rules` | `examples::identifies_direct_print_in_production_code`; `examples::allows_direct_print_in_cli_and_tests` |
| `P-PTR-ARG` | `L::scan_crate_source_with_status` | `examples::identifies_overly_restrictive_pointer_arguments`; `examples::detects_pointer_argument_in_fulfillment_fixture` |
| `P-RUST-DISCARDED-RAW-OWNER` | `R::visit_stmt` | `examples::ast_rust_engineering_reviews_raw_ownership_and_initialization`; `cli::coverage_reports_the_repository_catalog_and_detects_missing_documentation` |
| `P-RUST-ERROR-CAUSE-DISCARDED` | Cargo diagnostic adapter: `clippy::map_err_ignore` | `cli::ignored_error_cause_is_imported_without_a_native_duplicate`; `cli::coverage_reports_the_repository_catalog_and_detects_missing_documentation` |
| `P-RUST-FORGOTTEN-FRESH-OWNER` | `R::visit_expr_call` | `examples::ast_rust_engineering_reviews_raw_ownership_and_initialization`; `cli::coverage_reports_the_repository_catalog_and_detects_missing_documentation` |
| `P-RUST-FULL-STREAM-BUFFER` | `R::report_full_stream_buffer` | `examples::ast_rust_engineering_reviews_stream_limits_and_repeated_io`; `cli::coverage_reports_the_repository_catalog_and_detects_missing_documentation` |
| `P-RUST-HTTP-FULL-BODY-BUFFER` | `R::visit_expr_method_call` | `examples::ast_rust_engineering_reviews_io_and_timer_boundaries`; `examples::ast_rust_engineering_reviews_stream_limits_and_repeated_io`; +1 named references |
| `P-RUST-IO-ERROR-DISCARDED` | `R::visit_expr_method_call`, bounded direct read-default review (including build.rs) | `examples::ast_rust_engineering_reviews_drop_cancellation_and_io_failure`; `examples::file_read_defaults_preserve_error_review_for_explicit_std_imports`; `cli::coverage_reports_the_repository_catalog_and_detects_missing_documentation` |
| `P-RUST-LIFETIME-ESCAPE-HACK` | `R::visit_expr_call` | `examples::ast_rust_engineering_reports_box_leak_but_not_other_box_ownership_transfers` |
| `P-RUST-MAYBEUNINIT-PROOF` | `R::report_immediate_assume_init`, `R::visit_expr_method_call`, `R::visit_expr_call` | `examples::ast_rust_engineering_reviews_unsafe_memory_operations_and_safety_comments`; `examples::ast_rust_engineering_reviews_raw_ownership_and_initialization` |
| `P-RUST-PIN-UNSAFE-PROJECTION` | `R::visit_expr_method_call`, `R::visit_expr_call` | `examples::ast_rust_engineering_reviews_unsafe_memory_operations_and_safety_comments`; `examples::ast_rust_engineering_does_not_treat_slice_get_unchecked_mut_as_pin_projection` |
| `P-RUST-PACKED-LAYOUT-MISUSE` | `R::visit_item_struct`, `R::visit_item_union` | `examples::ast_rust_engineering_reports_packed_structs_and_unions_only` |
| `P-RUST-POISON-RECOVERY` | `R::visit_expr_method_call` | `examples::ast_rust_engineering_reviews_concurrency_and_resource_bounds`; `cli::coverage_reports_the_repository_catalog_and_detects_missing_documentation` |
| `P-RUST-RAW-OWNER-ROUND-TRIP` | `R::visit_expr_call` | `examples::ast_rust_engineering_reviews_raw_ownership_and_initialization`; `cli::coverage_reports_the_repository_catalog_and_detects_missing_documentation` |
| `P-RUST-REDUNDANT-UNSAFE-BLOCK` | `R::visit_expr_unsafe` | `examples::ast_rust_engineering_reviews_raw_ownership_and_initialization`; `cli::coverage_reports_the_repository_catalog_and_detects_missing_documentation` |
| `P-RUST-TRANSMUTE-OVERUSE` | `R::visit_expr_call` | `examples::ast_rust_engineering_reviews_unsafe_memory_operations_and_safety_comments` |
| `P-RUST-UNBOUNDED-CHANNEL` | `R::visit_expr_call` | `examples::ast_rust_engineering_reviews_concurrency_and_resource_bounds`; `cli::coverage_reports_the_repository_catalog_and_detects_missing_documentation` |
| `P-RUST-UNCHECKED-ALLOCATION-SIZE` | `R::visit_expr_call` | `examples::ast_rust_engineering_reviews_numeric_integrity`; `cli::coverage_reports_the_repository_catalog_and_detects_missing_documentation` |
| `P-RUST-UNSAFE-BLOCK-INVARIANT` | `R::visit_expr_unsafe` | `examples::ast_rust_engineering_reviews_unsafe_memory_operations_and_safety_comments`; `examples::ast_rust_engineering_accepts_safety_comments_inside_unsafe_blocks`; +1 named references |
| `P-RUST-ZEROED-INVALID-TYPE` | `R::visit_expr_call` | `examples::ast_rust_engineering_reviews_unsafe_memory_operations_and_safety_comments`; `examples::ast_rust_engineering_skips_test_only_scopes_and_ignores_comments_and_strings` |
| `P-RUST-SELECT-CANCEL-UNSAFE` | `A::visit_macro` | `examples::ast_select_rule_only_checks_cancelled_branch_futures`; `examples::production_ast_visitors_exclude_nested_test_only_expressions`; +1 named references |
| `P-RUST-UNSAFE-SEND-SYNC-CONTRACT` | `A::check_unsafe_send_sync` | `examples::ast_unsafe_send_sync_rule_skips_test_only_impls` |
| `P-SQLITE-UNLOCKED-RACE` | `L::check_rules` | No direct ID match; review fixtures |
| `P-STRUCTURED-TRACE` | `L::scan_crate_source_with_status` | JSON 41, 46, 48, 49 |
| `P-TLS-DANGER-BYPASS` | `L::check_rules` | `examples::identifies_tls_danger_bypass` |
| `P-TRY-FROM-LEN-PANIC` | `L::check_rules` | `examples::length_conversion_advice_preserves_the_target_type` |
| `P-UNSAFE-VEC-SETLEN` | `L::check_rules` | `examples::identifies_unchecked_vec_set_len` |
| `P-ZERO-PANIC-PROD` | `L::check_rules` | `examples::conventional_test_support_files_do_not_report_test_only_panics`; `examples::completed_constants_do_not_hide_panics_in_later_functions`; +4 named references; JSON 9, 27, 48, 49, 62 |

#### Retain / D05.5 review — Independent syntax, local expression or catalog checks (78)

Current lexical/AST evidence is shape-based, not type or whole-program proof. Preserve the producer; migrate only shared execution/identity mechanics if a concrete dependency is found.

| Rule ID | Current source references | Existing fixture references (up to two named tests; JSON entries) |
| --- | --- | --- |
| `P-DEAD-TWIN` | `S::check_lint_level` | `examples::detects_lint_suppressions_by_scope_and_reason`; JSON 7 |
| `P-DEV-DEP-PROD-LEAK` | `L::add`, `L::check_rules` | `examples::identifies_dev_dependency_leak_and_allows_cfg_test_usage`; `examples::honors_file_level_test_cfg_in_lexical_and_ast_checks`; +3 named references |
| `P-DISTRIBUTED-LEASE-OWNER` | `L::check_rules` | `examples::lease_owner_format_is_a_review_candidate_not_proof_of_collision` |
| `P-FILTER-DROPPED-ERROR` | `L::check_rules` | `examples::identifies_filter_map_that_converts_errors_to_none` |
| `P-GRPC-DEADLINE-STATUS` | `L::check_rules` | `examples::identifies_grpc_deadline_exceeded_without_cancelled` |
| `P-JSON-DECODE-DEFAULT` | `L::check_rules` | `examples::detects_direct_json_decode_defaults_without_flagging_handled_errors` |
| `P-LINT-SUPPRESSION` | `S::check_lint_level` | `examples::detects_lint_suppressions_by_scope_and_reason`; `examples::reports_test_skips_that_exit_successfully`; +2 named references |
| `P-LOSSY-JSON-NUMBER` | `L::check_rules` | No direct ID match; review fixtures |
| `P-MAP-ERR-STRING-CONVERSION-MISMATCH` | Cargo diagnostic adapter: rustc E0631 with map_err/String notes | `cli::string_map_err_reports_only_compiler_confirmed_mismatches` |
| `P-MIGRATION-PANIC` | `L::add`, `L::scan_crate_source_with_status` | No direct ID match; review fixtures |
| `P-RUST-ALLOCATING-SORT-KEY` | `R::visit_expr_method_call`, `sort_keys::scan` | `examples::ast_rust_engineering_reviews_algorithmic_cost_and_same_key_lookup`; `examples::file_local_sort_key_helpers_and_optional_position_maps_keep_boundaries`; typed replay |
| `P-RUST-BOOLEAN-PARAMETER-TRAP` | `R::check_boolean_arguments` | `examples::ast_rust_engineering_reviews_api_and_async_mutex_candidates`; `cli::coverage_reports_the_repository_catalog_and_detects_missing_documentation` |
| `P-RUST-BOXED-ASYNC-IMMEDIATE-AWAIT` | `R::visit_expr_await` | `examples::ast_rust_engineering_reviews_trivial_abstraction_boundaries`; `cli::coverage_reports_the_repository_catalog_and_detects_missing_documentation` |
| `P-RUST-CLONE-BEFORE-FILTER` | `R::visit_item_fn/visit_impl_item_fn`, `json_option_clone_before_shape_filter` | `examples::borrowed_json_decode_and_shape_filter_review_only_bounded_shapes`; typed replay; default Clippy owns iterator-only shape |
| `P-RUST-CLONE-BEFORE-SEARCH` | `R::visit_expr_method_call` | `examples::ast_rust_engineering_reviews_algorithmic_cost_and_same_key_lookup`; `cli::coverage_reports_the_repository_catalog_and_detects_missing_documentation` |
| `P-RUST-CONSTANT-ASYNC-FUNCTION` | `R::visit_item_fn` | `examples::ast_rust_engineering_reviews_trivial_abstraction_boundaries`; `cli::coverage_reports_the_repository_catalog_and_detects_missing_documentation` |
| `P-RUST-CONSTANT-VALIDATION` | `R::check_input_independent_contract` | `examples::ast_rust_engineering_reviews_input_independent_contracts_and_forwarding`; `cli::coverage_reports_the_repository_catalog_and_detects_missing_documentation` |
| `P-RUST-MATCH-ERROR-FALLBACK` | `F::check_logic_match` | `logic::detects_local_branch_and_invariant_candidates`; `logic::branch_and_invariant_rules_preserve_distinct_behaviors`; +1 named references |
| `P-RUST-CONSTANT-QUANTIFIER` | `F::check_logic_method` | `logic::detects_local_branch_and_invariant_candidates`; `logic::branch_and_invariant_rules_preserve_distinct_behaviors`; +1 named references |
| `P-RUST-FILTER-MAP-ALWAYS-NONE` | `F::check_logic_method` | `logic::detects_local_branch_and_invariant_candidates`; `logic::branch_and_invariant_rules_preserve_distinct_behaviors`; +1 named references |
| `P-RUST-MIXED-NAMED-UNITS` | `F::check_numeric_binary` | `logic::detects_local_numeric_business_candidates`; `logic::numeric_business_rules_preserve_explicit_conversions_and_error_handling` |
| `P-RUST-MONEY-MINOR-UNITS-FLOAT` | `F::check_logic_cast` | `logic::detects_local_numeric_business_candidates`; `logic::numeric_business_rules_preserve_explicit_conversions_and_error_handling` |
| `P-RUST-PERCENT-DIVISION-BEFORE-FLOAT` | `F::check_logic_cast` | `logic::detects_local_numeric_business_candidates`; `logic::numeric_business_rules_preserve_explicit_conversions_and_error_handling` |
| `P-RUST-MONEY-ROUNDED-BEFORE-SCALING` | `F::check_numeric_binding` | `logic::detects_local_numeric_business_candidates`; `logic::numeric_business_rules_preserve_explicit_conversions_and_error_handling` |
| `P-RUST-PERCENT-SCALE-OMITTED` | `F::check_numeric_binding` | `logic::detects_local_numeric_business_candidates`; `logic::numeric_business_rules_preserve_explicit_conversions_and_error_handling` |
| `P-RUST-REMAINING-ADDS-CONSUMPTION` | `F::check_numeric_binding` | `logic::detects_local_numeric_business_candidates`; `logic::numeric_business_rules_preserve_explicit_conversions_and_error_handling` |
| `P-RUST-PAGINATION-OFFSET-OPERATOR` | `F::check_numeric_binding` | `logic::detects_local_numeric_business_candidates`; `logic::numeric_business_rules_preserve_explicit_conversions_and_error_handling` |
| `P-RUST-REVERSED-ELAPSED-SUBTRACTION` | `F::check_numeric_binding` | `logic::detects_local_numeric_business_candidates`; `logic::numeric_business_rules_preserve_explicit_conversions_and_error_handling` |
| `P-RUST-CHECKED-ARITHMETIC-ZERO-FALLBACK` | `F::check_logic_method` | `logic::detects_local_numeric_business_candidates`; `logic::numeric_business_rules_preserve_explicit_conversions_and_error_handling` |
| `P-RUST-DISCARDED-ASYNC-BLOCK` | `F::check_logic_statement` | `logic::detects_local_async_and_state_consistency_candidates`; `logic::async_state_rules_preserve_propagation_order_and_distinct_effects` |
| `P-RUST-CONSTANT-DEDUP-KEY` | `F::check_logic_method` | `logic::detects_local_data_integrity_candidates`; `logic::data_integrity_rules_preserve_explicit_update_and_boundary_contracts`; +1 named references |
| `P-RUST-GRPC-ERROR-STATUS-MISMATCH` | `F::check_error_mapping` | `logic::detects_direct_delegation_and_error_boundary_candidates`; `logic::component_rules_preserve_distinct_calls_and_explicit_error_contracts` |
| `P-RUST-COUNT-FOR-EXISTENCE` | `R::visit_expr_binary` | `examples::ast_rust_engineering_reviews_iterator_and_conversion_candidates`; `cli::coverage_reports_the_repository_catalog_and_detects_missing_documentation` |
| `P-RUST-LITERAL-REPLACE-CHAIN` | `R::visit_expr_method_call` | `examples::literal_replace_chain_reports_once_at_first_replacement_and_avoids_clippy_overlap`; `cli::coverage_reports_the_repository_catalog_and_detects_missing_documentation` |
| `P-RUST-REDUNDANT-WHITESPACE-ADAPTER` | `R::visit_expr_method_call` | `examples::whitespace_adapters_only_match_locally_redundant_operations`; `cli::coverage_reports_the_repository_catalog_and_detects_missing_documentation` |
| `P-RUST-CHAR-COUNT-FOR-LIMIT` | `R::visit_expr_binary` | `examples::char_count_for_limit_only_reports_unbounded_strict_maximum_checks`; `cli::coverage_reports_the_repository_catalog_and_detects_missing_documentation` |
| `P-RUST-DURATION-UNIT-MISMATCH` | `R::visit_expr_call` | `examples::ast_rust_engineering_reviews_numeric_integrity`; `cli::coverage_reports_the_repository_catalog_and_detects_missing_documentation` |
| `P-RUST-EAGER-FALLBACK-ALLOCATION` | Cargo diagnostic adapter: `clippy::or_fun_call` | `cli::eager_fallback_is_imported_from_clippy_without_a_native_duplicate`; `cli::coverage_reports_the_repository_catalog_and_detects_missing_documentation` |
| `P-RUST-EMPTY-LOOKUP-CONTRACT` | `R::check_input_independent_contract` | `examples::ast_rust_engineering_reviews_input_independent_contracts_and_forwarding`; `cli::coverage_reports_the_repository_catalog_and_detects_missing_documentation` |
| `P-RUST-ERROR-TYPE-ERASURE` | `R::visit_expr_method_call` | `examples::ast_rust_engineering_reviews_api_and_async_mutex_candidates`; `cli::coverage_reports_the_repository_catalog_and_detects_missing_documentation` |
| `P-RUST-IDENTITY-CONVERSION` | `R::visit_expr_call` | `examples::ast_rust_engineering_reviews_duplicate_bounds_and_identity_wrappers`; `cli::coverage_reports_the_repository_catalog_and_detects_missing_documentation` |
| `P-RUST-IGNORED-ARGUMENT-SUCCESS` | `R::report_ignored_argument_success` | `examples::ast_rust_engineering_reviews_trivial_abstraction_boundaries`; `examples::ast_rust_engineering_reviews_input_independent_contracts_and_forwarding`; +1 named references |
| `P-RUST-IMMEDIATE-CONSTANT-ASYNC` | `R::visit_expr_await` | `examples::ast_rust_engineering_reviews_trivial_abstraction_boundaries`; `cli::coverage_reports_the_repository_catalog_and_detects_missing_documentation` |
| `P-RUST-INTEGER-DIVISION-BEFORE-FLOAT` | `R::visit_expr_cast` | `examples::ast_rust_engineering_reviews_numeric_integrity`; `cli::coverage_reports_the_repository_catalog_and_detects_missing_documentation` |
| `P-RUST-INTERMEDIATE-COLLECT` | `R::report_intermediate_collect`, `json_copy::cloned_array_projection` | `examples::ast_rust_engineering_reviews_explicit_temporary_vec_collects`; `examples::ast_rust_engineering_reviews_iterator_and_conversion_candidates`; `examples::json_copy_projection_reviews_selected_decode_and_collected_arrays` |
| `P-RUST-JSON-ROUND-TRIP` | `R::visit_expr_call` | `examples::ast_rust_engineering_reviews_iterator_and_conversion_candidates`; `cli::coverage_reports_the_repository_catalog_and_detects_missing_documentation` |
| `P-RUST-LARGE-STACK-ALLOCATION` | `R::visit_local` | `examples::ast_rust_engineering_reviews_local_ownership_layout_and_scalar_locks`; `cli::coverage_reports_the_repository_catalog_and_detects_missing_documentation` |
| `P-RUST-LINEAR-MEMBERSHIP-FILTER` | `R::visit_expr_method_call` | `examples::ast_rust_engineering_reviews_algorithmic_cost_and_same_key_lookup`; `cli::coverage_reports_the_repository_catalog_and_detects_missing_documentation` |
| `P-RUST-LINKEDLIST-LOCALITY` | `R::visit_expr_call`, `R::visit_type_path` | `examples::ast_rust_engineering_reports_redundant_collection_indirection_and_linked_lists` |
| `P-RUST-LITERAL-OVERFLOW-POLICY` | `R::visit_expr_method_call` | `examples::ast_rust_engineering_reviews_numeric_integrity`; `cli::coverage_reports_the_repository_catalog_and_detects_missing_documentation` |
| `P-RUST-LOCK-FOR-ATOMIC` | Cargo diagnostic adapter: clippy::mutex_atomic, clippy::mutex_integer | `cli::scalar_mutex_diagnostics_are_imported_without_type_only_warning`; typed fixture and real synchronization controls |
| `P-RUST-NAN-COMPARISON` | `R::visit_expr_binary` | `examples::ast_rust_engineering_reviews_numeric_integrity`; `cli::coverage_reports_the_repository_catalog_and_detects_missing_documentation` |
| `P-RUST-OVERALIGNMENT` | `R::check_alignment` | `examples::ast_rust_engineering_reviews_local_ownership_layout_and_scalar_locks`; `cli::coverage_reports_the_repository_catalog_and_detects_missing_documentation` |
| `P-RUST-OVERGENERALIZED-GENERICS` | `R::visit_generics` | `examples::ast_rust_engineering_reviews_duplicate_bounds_and_identity_wrappers`; `cli::coverage_reports_the_repository_catalog_and_detects_missing_documentation` |
| `P-RUST-PASSTHROUGH-FUNCTION` | `R::visit_item_fn` | `examples::ast_rust_engineering_reviews_input_independent_contracts_and_forwarding`; `cli::coverage_reports_the_repository_catalog_and_detects_missing_documentation` |
| `P-RUST-REDUNDANT-COW` | `R::visit_expr_method_call` | `examples::ast_rust_engineering_reviews_duplicate_bounds_and_identity_wrappers`; `cli::coverage_reports_the_repository_catalog_and_detects_missing_documentation` |
| `P-RUST-REDUNDANT-MANUALLYDROP` | `R::visit_expr_call` | `examples::ast_rust_engineering_reviews_raw_ownership_and_initialization`; `cli::coverage_reports_the_repository_catalog_and_detects_missing_documentation` |
| `P-RUST-REDUNDANT-PIN` | `R::visit_expr_call` | `examples::ast_rust_engineering_reviews_duplicate_bounds_and_identity_wrappers`; `cli::coverage_reports_the_repository_catalog_and_detects_missing_documentation` |
| `P-RUST-REDUNDANT-REFCELL` | `R::report_redundant_refcell` | `examples::ast_rust_engineering_reviews_duplicate_bounds_and_identity_wrappers`; `cli::coverage_reports_the_repository_catalog_and_detects_missing_documentation` |
| `P-RUST-REVERSED-LITERAL-RANGE` | `R::visit_expr_for_loop` | `examples::ast_rust_engineering_reviews_numeric_integrity`; `cli::coverage_reports_the_repository_catalog_and_detects_missing_documentation` |
| `P-RUST-SMALLVEC-OVERUSE` | `R::visit_type_path` | `examples::ast_rust_engineering_reviews_capacity_and_async_boundaries`; `cli::coverage_reports_the_repository_catalog_and_detects_missing_documentation` |
| `P-RUST-STRINGLY-TYPED-API` | `R::check_string_dispatch` | `examples::ast_rust_engineering_reviews_api_and_async_mutex_candidates`; `cli::coverage_reports_the_repository_catalog_and_detects_missing_documentation` |
| `P-RUST-STRING-FORMAT-ALLOCATION` | Compiler import: `clippy::format_push_string` (native matcher retired) | `examples::temporary_format_append_is_owned_by_clippy`; `cli::format_append_is_imported_from_clippy_without_a_native_duplicate` |
| `P-RUST-UNBUFFERED-FILE-BYTES` | `R::visit_expr_method_call`, `R::visit_expr_call` | `examples::ast_rust_engineering_reviews_io_and_timer_boundaries`; `cli::coverage_reports_the_repository_catalog_and_detects_missing_documentation` |
| `P-RUST-UNNECESSARY-BOXING` | `R::check_boxed_collection`, `R::visit_type_path` | `examples::ast_rust_engineering_reports_redundant_collection_indirection_and_linked_lists` |
| `P-RUST-UNNECESSARY-CLONE` | `R::check_borrowed_conversion` | `examples::ast_rust_engineering_reports_borrowed_clone_and_owned_conversion_candidates`; `examples::ast_rust_engineering_skips_test_only_scopes_and_ignores_comments_and_strings`; +3 named references |
| `P-RUST-UNNECESSARY-NESTED-INDIRECTION` | `R::visit_type_path` | `examples::ast_rust_engineering_reviews_local_ownership_layout_and_scalar_locks`; `cli::coverage_reports_the_repository_catalog_and_detects_missing_documentation` |
| `P-RUST-UNNECESSARY-OWNED-CONVERSION` | `R::check_borrowed_conversion` | `examples::ast_rust_engineering_reports_borrowed_clone_and_owned_conversion_candidates` |
| `P-RUST-UNNECESSARY-TASK-SPAWN` | `R::visit_expr_await` | `examples::ast_rust_engineering_reviews_capacity_and_async_boundaries`; `cli::coverage_reports_the_repository_catalog_and_detects_missing_documentation` |
| `P-RUST-ZERO-COPY-OPPORTUNITY` | `R::check_zero_copy_deserialization`, `R::visit_expr_method_call`, `json_copy::adjacent_selected_decode` | `examples::ast_rust_engineering_reports_owned_deserialization_with_borrowed_input`; `examples::borrowed_json_decode_and_shape_filter_review_only_bounded_shapes`; `examples::json_copy_projection_reviews_selected_decode_and_collected_arrays`; typed replays |
| `P-SHADOW-MACRO-HIJACK` | `L::check_rules` | `examples::include_scan_preserves_all_occurrences_on_the_same_line`; `examples::include_scan_preserves_multiline_positions_and_ignores_literal_text` |
| `P-SLOP-COMMENT` | `L::scan_crate_source_with_status` | `examples::identifies_slop_comments_while_allowing_rationale_and_docs` |
| `P-SPLIT-INHERENT-IMPL-HACK` | `A::check_split_inherent_impl` | `examples::detects_multiple_rust_includes_in_one_inherent_impl` |
| `P-SQLSTATE-DISCRIM` | `L::check_rules` | JSON 43 |
| `P-STALE-ALLOW-LINT` | `S::check_lint_level` | `examples::identifies_bare_allow_dead_code`; `examples::identifies_bare_allow_unused_imports_and_mut`; +2 named references; JSON 6, 7 |
| `P-TEST-SKIP-AS-PASS` | `S::check_test_branch` | `examples::reports_test_skips_that_exit_successfully`; `examples::test_skip_requires_unconditional_log_and_success_shaped_return` |
| `P-THISERROR-SOURCE-FIELD-COLLISION` | `A::check_thiserror_fields` | `examples::thiserror_sources_follow_field_selection_not_textual_proximity` |
| `P-TRIGGER-ROW-CHANGE` | `L::scan_crate_source_with_status` | `examples::reviews_column_filtered_triggers_in_migration_literals`; `examples::reports_historical_and_rollback_trigger_definitions_as_candidates` |
| `P-TYPED-DOMAIN-ERROR` | `L::check_rules` | `examples::identifies_bare_string_error_in_result`; `examples::identifies_bare_str_slice_error_in_result`; +2 named references |
| `P-UNFINISHED-CODE` | `L::scan_crate_source_with_status` | `examples::vendored_paths_only_suppress_unfinished_markers`; `examples::incomplete_markers_in_inline_tests_are_excluded`; +1 named references; JSON 14 |
| `P-ZERO-INCLUDE` | `L::add`, `L::check_rules` | `examples::vendored_paths_only_suppress_unfinished_markers`; `examples::detects_multiline_include_without_flagging_generated_sources`; +8 named references; JSON 13, 61 |

#### Non-native coverage (preserve separate adapters/owner review)

- `P-RUST-ARC-NONSEND-SYNC` — Compiler
- `P-RUST-AWAIT-HOLDING-REFCELL` — Compiler
- `P-RUST-LET-UNDERSCORE-FUTURE` — Compiler
- `P-RUST-LET-UNDERSCORE-LOCK` — Compiler
- `P-RUST-LOSSY-NUMERIC-CAST` — Compiler
- `P-RUST-STATIC-MUT-REFERENCE` — Compiler
- `P-RUST-UNUSED-IO-AMOUNT` — Compiler

D06/D07 will classify the relevant external/owner-review evidence separately;
native source coverage must not be inferred from imported or owner-only rules.

### D00.3 — Parity evidence still pending

Historical initial status only; the [original D00 replay](#d09-replay-original-d00-and-close-delegated-clippy-profile-gap--2026-12-24)
and [successful package result](#d09-independent-package-acceptance-ci--2026-12-24)
now supply actual quality-scope evidence.

Existing CLI fixtures cover baseline counts and renamed files, staged blobs and
manifests, deterministic parallel reports, incomplete AST, patch application,
compiler diagnostic path aliases, report destinations and exit codes.
`benchmark_parallel_hygiene` is available as an ignored release-mode test.
These are source-level inventory references only. Capture actual report bytes,
representative corpus output, owner exemption cases and performance numbers
when the project checkout/toolchain is available. D00.4 can proceed independently
without claiming those measurements.

### D00.4 — Internal data-flow contract (approved target, not shipped behavior)

The December 24 complementary-scope decision above restricts this historical
design to justified Doctor-owned residual analysis. It does not authorize
a general-purpose flow engine or duplicate external capabilities.

Source review revision: `0e5f59db2b40bdac4b2d0c8deb0b5ba185e825cb`. The core is private to
Doctor; start with binding resolution in D01 and introduce the graph and
solver only when their respective tasks need them. Do not publish a generic
framework API or build speculative extensibility. Keep analysis per execution
root, reusing one parsed Syn file and the existing source views.

**Identity and supported syntax.** A binding has a deterministic dense local
ID scoped to its execution root, not a name or line number. Each definition
has a separate identity (including initial parameter values and subsequent
writes). Record scope entry/exit, reads/writes and source origin. A use resolves
to the innermost visible binding only for a simple unqualified local path;
qualified paths, fields, indexing, unresolved names and indirect writes are
not assumed to identify that binding. Handle parameters including self,
ordinary let/pattern bindings, destructuring, match/for/if-let/while-let
bindings, and let-else. Evaluate the initializer before adding its new
bindings; bindings from a let-else exist only on its successful continuation.
Alternative patterns share an identity only when their binding sets agree.
Conditional declarations preserve alternatives: an optional shadow cannot
hide an outer binding on every configuration. Unsupported binding constructs
must not accidentally resolve to a same-named outer binding.

**Execution and control flow.** Functions, methods, closures, async and
const/static bodies are separate execution roots. Discover nested roots once,
not on every solver iteration. Captures have conservative external/unknown
provenance until a supported capture model exists; future/closure construction
does not execute their bodies. Scope exit removes local bindings but not writes
to an outer binding. Respect evaluation order, including same-line statements,
assignment RHS before its write, short-circuit conditions, match guards and
possible early exit through ?. Model zero-iteration loops where applicable,
break/continue to the correct label, return, and reachable branch joins.
Do not assume arbitrary calls return normally, diverge, or preserve mutable
state; the supported normal continuation is a may-path. No branch is discarded
because of a name-shaped condition. Only supported literal facts may prune a
path. Treat cfg/cfg_attr as unknown alternatives unless the existing test-only
contract excludes that code from production review; do not evaluate Cargo
features or claim that macro-generated paths have been resolved.

**Facts and uncertainty.** Keep reachability separate from data facts.
Unreachable means no modeled predecessor path; unknown means insufficient
knowledge on a reachable path. For each tracked fact distinguish:

| Domain | Transfer and join contract |
| --- | --- |
| Reaching definitions | Strong write to a resolved local replaces its previous definitions; join unions reaching definition IDs. Unknown definitions are explicit, not an empty set. |
| Constant value | Known literal survives a join only if all reachable inputs agree; differing or unknown input produces unknown. No arithmetic/type inference beyond explicitly supported operations. |
| Must property (e.g. validated value) | Established only on relevant successful edges; retain only if every reachable predecessor establishes it for the same value/definition, or equivalent supported proof. |
| May property (e.g. dynamic SQL) | Union supported positive evidence across paths; unknown is not a negative proof. Keep possible-positive evidence distinct from unknown-only state. |
| Aliases | Direct local transfers can copy value facts; shared references may alias a tracked place. Clone is a modeled operation only for a rule's supported contract, not general alias proof. Unknown/escaping mutable aliases conservatively invalidate dependent must/constant facts. |

A strong reset requires a resolved destination and supported replacement.
Unknown assignment, compound write, mutable borrow, indirect mutation or
call with potential access to a tracked place kills stale must/constant facts;
it must not establish clean/sanitized data. Preserve possible hazard evidence
where it can still reach the sink, and mark uncertain origins. Do not
invalidate unrelated locals solely because an unrelated call exists; if the
affected set cannot be bounded, widen the relevant facts or abandon the proof.
Unknown macro semantics are an opaque effect, not an empty block. Rules own
semantic source/sink/guard/sanitizer recognition and must not treat a spelling
such as validate, clone, or clear as a universal type-resolved contract.

**Initial deterministic resource budgets.** These are conservative engineering
starting limits for D01–D03, not measured performance targets. Keep centralized
private constants, allow lower limits in tests, and tune only with D09 evidence.

| Resource (per execution root unless noted) | Initial ceiling |
| --- | ---: |
| Tracked bindings / scopes | 4,096 / 4,096 |
| AST traversal nesting | 128 |
| Lowered CFG nodes / edges | 8,192 / 32,768 |
| Reaching definitions retained per binding fact | 32 |
| Stored non-default fact entries across program points | 131,072 |
| Worklist node visits / total transfer-and-join fact operations | 65,536 / 2,000,000 |
| Evidence origins retained per reported fact | 8 |
| Aggregate flow work per file | 500,000 node visits and 10,000,000 fact operations |

Use checked accounting before allocations, growth or recursion; avoid a dense
nodes-times-bindings matrix and cloned AST/source buffers. Stable traversal,
ordered IDs/sets and a deduplicated worklist must yield deterministic results
regardless of worker count. Per-file limits include nested roots. Bound the
core's traversal independently of Syn parsing (parser recursion remains a
separate D09 robustness concern). Widen a saturated individual fact to an
explicit unknown/possible state. If an analysis cannot finish within a budget,
stop that root, retain unrelated completed results and record incomplete
coverage; never use a partial fixpoint to establish a must property, a
definitely clean sink, or a high-confidence absence claim. Do not silently
truncate graph edges or binding definitions and continue as if complete.

**Evidence and integration.** Carry compact references to original source
locations (root, definition, guard, transfer/invalidation and use/sink as
needed), not copied source text or enumerated paths. Validate Syn location
conversion against original UTF-8 source, including Unicode, BOM and CRLF;
do not assume span column units without tests. Preserve diagnostic IDs and
existing source/impact/confidence fields. Incomplete flow coverage is distinct
from an ordinary unsupported local expression and from AST parse failure:
surface it in text/JSON/Markdown and gate status when required by a selected
flow rule. When integrated, a strict/threshold run that requires incomplete
current or baseline flow analysis must return operational exit code 2, not
a clean pass or a misleading new-finding count; non-gating scans can report
completed findings alongside explicit coverage gaps. Preserve existing
public library signatures through an internal status-bearing scan result
where possible; document any additive report fields before shipping them.
Do not include absolute source line numbers, local IDs, or unstable evidence
paths in baseline diagnostic identity. Keep stable cause identity separate
from human-readable provenance when migrating rules.

**Tests and migration acceptance.** Unit-test binding resolution, transfer
and join semantics independently, plus table-driven supported/unknown cases
with exact IDs, spans and facts. Test evaluation order, lexical scope versus
execution roots, conditional shadows, may/must joins, early exits, loops,
opaque effects, failed parsing and each low injected budget. Verify monotone
joins (commutative, associative, idempotent), convergence and order
independence; use small hand-checked graph fixtures rather than requiring a
new property-testing dependency. Then compare rule-level positive/negative
fixtures, old/new corpus differences, baseline identity and serial/parallel
report bytes. Do not remove an old producer until actual parity evidence
exists. Document justified precision improvements instead of freezing every
old false positive or false negative.

**Known migration defects from source inspection (not runtime-tested).**

- D04.1: SQL updates only the leading declaration/assignment/mutation of a
  physical line and conflates unknown with false. Later writes on the same
  line, conditional alternatives and unknown calls can lose or retain stale
  evidence. Regressions must include same-line set/clear/execute ordering,
  unknown RHS, and a clean-versus-dynamic branch merge.
- D04.2/D05: neighboring-statement/name comparisons and lexical depth cannot
  establish definition identity or dominance. Cover rebinds, intervening
  mutations and partially terminating branches before claiming higher confidence.
- D04.3/D09: baseline matching currently includes the full diagnostic message;
  the lexical guard-across-await message includes a source line number.
  A line shift may therefore change baseline identity without changing the
  cause. D04.3 source remediation separates this specific recognized
  acquisition-line provenance from the guard name; shifted/different-name
  baseline regression authored, unrun. Other message causes remain intact.
- D05.5/D09: AST pattern visitors currently deduplicate by rule and line.
  Repeated independent same-line findings require an explicit stable
  occurrence policy, not a blanket deduplication removal.

These are explicit migration acceptance cases, not new standalone heuristic
projects. D00.3 remains pending actual toolchain execution; the contract
permits D01 implementation and focused tests while that independent evidence
is blocked, but not verified cutover.

## Ordered work breakdown

The December 24 [scope decision](#scope-decision-complement-the-ecosystem--2026-12-24)
governs this original checklist. D00 records baseline/inventory and D09
stabilizes the shipped Doctor. D01–D08 are conditional proposals: evaluate
external tools first, mark overlapping tasks delegated or superseded with
evidence, and pursue only uncovered platform-specific work. A checkbox
remaining open is not by itself authorization to implement a duplicate
analyzer or demand an external-result adapter.

### D00 — Verified baseline and migration inventory

- [x] D00.1 — Run or record blockers for the scoped verification commands below.
  Reconcile existing failures, including recent regression fixtures, before
  attributing changes to the redesign. Capture source revision and environment.
- [x] D00.2 — Inventory every rule that models binding identity, uses, writes,
  reachability, guard, async/loop/transaction state or taint. Record its current
  evidence, unsupported syntax, canonical ID, owning code, fixtures, and planned
  migration phase here or in a compact table in this plan. Inventory independent
  lexical rules separately; do not migrate syntax-only rules unnecessarily.
- [x] D00.3 — Capture deterministic JSON/CSV/Markdown/annotations/patch and
  baseline/strict parity fixtures, including CLI/xtask paths, staged manifests,
  incomplete AST, and positive/negative owner exemptions. Capture a representative
  repository report without exposing secrets. Run the benchmark and record
  elapsed time, peak RSS, worker count, build profile, input and machine.
- [x] D00.4 — Specify the core's supported subset, unknown/incomplete semantics,
  resource budgets, test strategy and evidence contract. Identify known bugs
  and intentional report differences so later comparisons are explainable.

Exit: baseline and migration inventory documented; failing baseline checks
resolved or explicitly blocked with no false verification claim.

### D01 — Binding identity, execution scopes and source provenance

- [ ] D01.1 — Implement private binding IDs independent of variable spelling,
  source spans/locations and scope stack. Resolve parameters, receiver,
  local declarations, let-else, destructuring, for patterns, match arms, if/while
  let and shadowing; classify unsupported patterns as unknown.
- [ ] D01.2 — Resolve reads, writes, moves, borrows and direct aliases at the
  proper evaluation point: initializer before binding introduction, nearest
  binding for assignments, scope exit, reused names and nested declarations.
  Never assume an unknown call or alias preserves a fact.
- [ ] D01.3 — Model independent execution roots (functions, impl/trait methods,
  closures, async blocks, const/static and inline const bodies); do not leak
  transaction, loop or async context into deferred or independent execution.
  Preserve conservative captured-variable handling.
- [ ] D01.4 — Use existing Syn/source spans to retain deterministic file/line
  evidence and exact UTF-8 byte boundaries. Handle cfg/cfg_attr as conservative
  alternatives; distinguish test-only from potentially production code.
- [ ] D01.5 — Test same-line statements, Unicode, patterns, shadowing, nested
  scopes, use-before-bind, captured names and unknown expressions.

Exit: stable local identity and scope APIs; tests demonstrate no spelling-based
identity conflation or context leaks.

D01.1 slice note: the private table assigns IDs within one execution root,
retains declaration origins, never reuses IDs after scope exit, treats opaque
patterns as scope barriers, and checks declaration and scope limits before
mutation. An optional shadow is conservatively unknown; precise alternatives
belong to subsequent traversal/CFG work. Pattern names are syntactic
candidates; ambiguous refutable PatIdent must not be promoted to proven
binding identity by the future traversal. The module remains test-compiled only until a real production consumer
exists, avoiding dead-code suppressions and changes to existing findings.
The single-root traversal now records local path occurrences in evaluation
order, including parameters/self, successful pattern scopes and let-else
initializers; unsupported/refutable ambiguous names resolve conservatively.
Nested items, closure/async bodies and unsupported expressions are recorded
as opaque boundaries, not visited with the outer root's bindings. Statement
macros invalidate visible identities in the current scope. Root discovery,
aggregate budgets, shared test-only cfg handling, span conversion and actual
verification remain open. D01.2 records ordered syntactic accesses and local
value/borrow/clone-shaped transfers with both binding IDs; it does not infer
Copy versus move, clone semantics, projected writes, alias lifetime or the
type-dependent compound-assignment evaluation order. The latter and indirect
places are opaque effects. Future CFG/solver work owns mutation invalidation
and fact propagation, not this traversal. D01.1 is not checked
off until its acceptance tests can be verified.

D01.3 adds a bounded file discovery pass in deterministic preorder, with
separate binding tables for functions, methods, closures, async blocks,
const/static initializers and inline consts. Closure/async unresolved names
have unknown external provenance, not parent IDs. Discovery and all root
analyses charge one file budget, including pattern nodes; exhausted roots
return errors rather than partial binding tables. Type-level/pattern const
expressions and macro expansion are outside this supported subset. The
shared cfg contract and production status integration are still pending.

D01.4 shares the existing AST test-only and conditional-attribute policy in
src/syntax.rs (including inline const expression attributes). Discovery
excludes test-only roots and retains optional cfg provenance; traversal
excludes test-only statements and records optional accesses, withholding
unconditional transfer candidates in optional subtrees. Source mapping uses
proc-macro2 byte ranges plus the exact BOM/shebang prefix stripped by Syn;
UTF-8 boundaries and source text are checked on demand. This is not Cargo
feature evaluation, macro expansion or a production report-format change.

D01.5 source review distinguishes conditional execution provenance from
conditional shadowing within an entered lexical scope. Optional arms and
blocks retain their local identities while optional declarations within that
scope remain unknown. The shared cfg test-only predicate is bounded to 64
levels; malformed or unresolved predicates cannot establish exclusion. The
source review does not close D01 acceptance: cargo check/test/clippy/fmt,
remediation gate and measured baseline are still blocked. Proceed with D02
implementation without removing existing diagnostics or claiming parity.

### D02 — Control-flow graph and reachability

- [ ] D02.1 — Lower supported statements and expressions into a small internal
  CFG with stable node IDs, entry/exit and explicit normal/branch edges; retain
  source origin without cloning the entire AST. Decide on std vs petgraph based
  on actual need, not upfront dependency expansion.
- [ ] D02.2 — Model if/else, match and guards, short-circuit boolean operators,
  let-else and early return; handle ? as a possible early exit. Represent
  unknown effects and conditional compilation explicitly.
- [ ] D02.3 — Model loop headers/backedges, while/for/loop, break/continue
  (including labels), zero-iteration paths and nested scopes. Deferred bodies
  get their own graph; do not assume a future or closure executes when built.
- [ ] D02.4 — Provide reachability, predecessor/successor queries and only
  needed dominance/path queries for consumers. Bound graph size and traversal.
- [ ] D02.5 — Test unreachable statements, rejecting guards, partially
  terminating branches, nested loops, match guards and cfg alternatives.

Exit: supported control flow represented without unsound unconditional
reachability claims; unknown constructs degrade conservatively.

D02.1 initial slice: src/dataflow/cfg.rs uses standard-library adjacency
vectors, dense root-local IDs, entry/exit and borrowed AST origins. Node,
edge and nesting budgets fail without returning a partial graph. Basic
blocks, simple path/literal evaluations, locals and cfg enabled/bypass
edges are lowered. Deferred bodies are not executed; unsupported control
flow, including early exit and loop syntax, remains opaque with an unknown
exit and a possible normal continuation. Consumers must not treat such
nodes as must-fact evidence. D02.2/D02.3 replace these conservative boundaries
with explicit control flow; D02.4 adds queries. Integrating per-file CFG
budgets, binding/effect correspondence and production status is still open.
The graph is test-compiled only and no verification has been claimed.

D02.2 adds explicit if/else, short-circuit conditions and let chains,
ordered match pattern and guard alternatives, let-else success/failure,
return and question-mark residual edges. A terminator has no edge to its
detached source continuation; unreachable nodes may remain in the graph.
Only a plain wildcard is treated as an irrefutable match pattern. A failed
let-else continuation cannot enter its successful binding. Opaque nested
expression effects, type-dependent exhaustiveness, cfg condition removal and
loop/label semantics remain conservative. Five fixtures cover these paths;
actual Rust verification is pending. No production scanner change.

D02.3 models loop headers and backedges, while/while-let conditions, and
for iterator item/exhaustion paths (iterable evaluation is outside the loop).
Break/continue resolve through a bounded lexical target stack, including
labeled blocks; unresolved transfers have unknown exit. Direct literal bool
conditions prune only the impossible alternative. Opaque subtrees conservatively
allow unknown transfers to enclosing targets, so omitted syntax cannot prove
infinite execution. Iterator effects remain unknown, not pure. Deferred bodies
are not traversed. Explicit scope/definition mapping for the solver and aggregate
CFG accounting remain open. Five regression fixtures added; not executed.

D02.4 adds reverse adjacency alongside existing successors; the edge limit
bounds logical edges, each stored in both directions. Reachability marks
nodes on enqueue and includes opaque/unknown-exit and cfg alternatives.
Focused dominance excludes a candidate and checks whether a reachable use
can still be reached from entry; unreachable uses are not vacuously dominated.
This establishes structural domination only, not a guard result or a fact
preserved through mutation. Queries share an initial 500,000-unit root budget
(charging vector initialization, node visits and edge inspections), fail
explicitly on exhaustion and return no partial proof. Aggregate file budget
integration and actual verification remain pending. No dense dominator matrix.

D02.5 review fixes opaque call lowering that previously hid explicit
argument-level returns and residual exits. Calls/method calls evaluate their
operands before an unknown call effect; a callee cannot lexically jump to
its caller's loop labels. Simple unqualified assignment places get an
explicit write node after RHS evaluation; qualified/projected/compound places
remain opaque. Lowering work has a separate 65,536-unit ceiling, including
skipped statements and match arms. The new write/call nodes are syntactic,
not resolved types or proof of purity. Remaining work includes mapping these
nodes to root-local bindings, scope exits, aggregate budgets and production
status. Four focused fixtures added, not executed; D02 acceptance remains
open, but D03 implementation can begin.

### D03 — Shared data-flow facts and transfer engine

- [ ] D03.1 — Implement def-use/use-def links and reaching definitions over
  BindingId, including multiple possible definitions after joins.
  Implementation present; verification pending. File root discovery is reused
  with independent binding traversal and shared graph/query budgets. Completed
  roots retain local evidence; incomplete discovery and flow budget exhaustion
  remain explicit. Uses are linked by identity within one live AST, not by spans or
  names. Parameters, initialized/uninitialized declarations, pattern binds and
  direct writes generate definitions; reverse traversal stops at the most
  recent whole-binding definition on each reachable path, handles cycles and
  excludes detached nodes. Unknown effects preserve possible syntactic origins
  but mark uncertainty. Unsupported/unmapped reads do not establish evidence.
  No general mutation, alias, drop, move or type semantics are inferred; D03.2–4
  own fact preservation, invalidation and the shared fixpoint. Nine regression
  fixtures are authored, unrun.
- [ ] D03.2 — Implement a small fact lattice with explicit unknown, known and
  possible states, distinguishing may from must. Join only reachable paths;
  a proof of validation/authorization must survive every relevant predecessor.
  Implementation present, verification pending. `facts.rs` owns sparse states,
  bounded origin alternatives (32, absorbing widening on overflow), flat
  constants, definition-keyed positive evidence and atomic bounded state joins.
  Missing reachable facts are unknown; unreachable is the join identity.
  Must requires the same established definition on all reachable inputs;
  equivalent proofs across different definitions are not yet modeled.
  May evidence is retained across unknown inputs. D03.1 use links project into
  the origin domain without truncating the original links. The per-state
  entry ceiling is 131,072; aggregate accounting across program points and
  worklist operations belongs to D03.4. Six new fixtures and one extended
  reaching-definition fixture are authored, unrun.
- [ ] D03.3 — Add conservative constant propagation (literal values only,
  bounded simple operations when justified), direct local alias propagation
  and binding invalidation on replacement, compound assignment, mutation,
  mutable borrow, escaping aliases, unknown calls and scope exits.
  Initial transfer primitives present in `facts/transfer.rs`: bounded literal
  recognition, conservative local value copies, local may-alias sets and
  positive-evidence-preserving invalidation. Unsupported clone semantics
  remain unknown; no type/ownership/lifetime or arbitrary arithmetic proof.
  CFG adapter maps definitions to literal/local/borrow/clone/unknown transfers
  once per root, and applies scope-exit cleanup on edges using shared lexical
  AST identities. Unknown calls, compound/indirect mutations, deferred
  construction and unsupported effects widen conservatively; no precise escape
  summaries or Drop semantics are established. Twelve fixtures authored, unrun.
  D03.4 connects the adapter to the worklist and accounts for total work.
- [ ] D03.4 — Implement bounded deterministic worklist/fixpoint over loops,
  with explicit node/edge/iteration/fact limits, convergence and conservative
  fallback. Never present exhausted analysis as proof of absence of defects.
  Initial forward solver implemented in `cfg/reaching/solver.rs`: deterministic
  deduplicated FIFO, reachable incoming states only, bounded node/edge
  transfers and joins, root/file visit and abstract fact-work budgets,
  retained-entry ceiling across incoming states, no partial solution on failure.
  File results preserve completed roots and explicit incomplete coverage.
  Source review corrected sparse-kill and transitive unknown-alias
  invalidation. FIFO/LIFO comparison, alias regression and file retention
  fixtures authored; nine fixtures across the solver and transfer review
  are unrun. File result storage has an additional conservative ceiling
  of 524,288 entries (four root ceilings), not a measured tuning target.
  Abstract work charges are engineering bounds, not measured timings.
  Implementation present; verification pending; no production integration.
- [ ] D03.5 — Retain bounded source-to-use evidence (definition, transfer,
  guard, invalidation and sink) only as needed by rules. Do not copy source
  strings per node or enumerate all execution paths.
  Initial on-demand collector in `cfg/reaching/evidence.rs` records up to
  eight supporting sites plus the sink, using existing definition/use links,
  bounded reverse walks and checked source ranges. Guards are rule-selected
  structural candidates, never semantic proofs. Alternatives, unknown
  provenance and truncation are separate; query exhaustion returns an error.
  File solution evidence is restricted to its own completed roots and
  reconciles syntactic sites with solver origins at every traced use.
  Optional root, incomplete file, widened origins and failed/unexamined
  roots remain distinct; no safety proof is inferred from provenance.
  Ten fixtures authored, unrun. Implementation present; verification pending.
  Public diagnostic output and stable IDs remain unchanged.
- [ ] D03.6 — Test lattice joins, worklist order independence, loops, kills,
  conflicting facts, unsupported effects, branch-local writes and exhaustion.
  Initial stabilization review corrected unknown replacement losing possible
  evidence and local copies losing unknown provenance. Opaque RHS candidates
  conservatively include all tracked positive evidence as May; literal
  replacements still reset old evidence. Borrow transfers retain possible
  target evidence. Property union uses remaining retained allowance and
  scope metadata growth consumes lowering work before allocation.
  Follow-up review aligned the uncertainty barriers of reverse reaching
  definitions, forward facts and diagnostic evidence, including unresolved
  assignments and missing pattern identity. Transparent parenthesized
  local places are handled as whole-binding writes. Nine additional fixtures
  authored, unrun across D03.6. Unknown arbitrary call/Drop semantics remain
  conservative and type/ownership inference unsupported. Actual scoped
  test execution and real-consumer exit evidence remain pending.

Exit: common mechanics can serve at least two real consumers without
domain-specific logic in the engine. Resource and uncertainty behavior is tested.

### D04 — Migrate SQL and validation first

- [ ] D04.1 — Migrate SQL interpolation from line/depth maps to local binding
  and control-flow facts. Cover literal/raw formats, positional/named captures,
  direct assignment, borrow/clone, append/clear, branch joins, same-line order,
  nested scopes and shadowing. Preserve existing lexical behavior on failed AST
  only as explicitly limited fallback; never report both producers as duplicates.
- [ ] D04.2 — Migrate checked-value, stale validation, guard/target mismatch,
  validation-result replacement/discard and check-then-unwrap candidates.
  Differentiate current value identity from variable name; a changed value
  invalidates an earlier check. Do not infer validator semantics from its name
  alone or mistake postcondition checks for missing preconditions.
- [ ] D04.3 — Compare old and new behavior over fixtures and the selected
  repository corpus. Account for every intentional added/removed finding;
  preserve rule IDs and actionable evidence. Test no loss of known positives.
  Initial fixed corpus: Outbox Storage transactional source, Taxonomy
  category delete/presentation, route-key migration and Doctor logic tests
  (test-path scope control), plus Auth lifecycle and Outbox consumers, drain,
  idempotency and replay audit, Auth validation and RBAC permission
  authorizer/policy (15 inputs). See `src/hygiene/parity_preview.rs` for exact
  paths and size limits. Run explicitly with
  `cargo test -p rustok-doctor compare_selected_repository_corpus -- --ignored --nocapture`
  in a checkout and retain revision plus per-file output. This runner reports
  observations; a passing runner is not a parity approval. Review all
  shared/legacy-only/preview-only/unassessed keys, exclusions and multiplicity.
  The nine-rule summary counts file-local keys, conditional and multiple
  evidence and incomplete files. The explicit Doctor test-path control does
  not establish non-control positive coverage. Rows with no non-control
  shared positives or unresolved evidence are blocked; a ready-for-review
  row is not approval and its exclusions/semantics still require review.
  The separate `every_migrated_rule_retains_a_known_legacy_positive` unit
  fixture pins a shared rule/line and original evidence for all nine rules;
  synthetic positives do not count as production corpus evidence.
  The paired negative-control test pins the absence of selected-rule keys
  and witnesses without upgrading incomplete analysis to a safety proof.
  Retain original anchor offsets, guarded-receiver uncertainty, raw legacy
  multiplicity and SQL-origin multiplicity separately from sink counts;
  unresolved evidence blocks review and test-only rehearsal.
  Expand the selected corpus with representative known production positives
  before acceptance. Executed observations and outstanding evidence are
  recorded in the dated checkpoints below; none authorizes cutover.
  Cutover contract (proposed, test-only rehearsal): one producer owns each
  migrated rule for a file; preserve legacy on parse failure, incomplete
  group coverage, unreviewed differences or absent explicit approval.
  Do not merge diagnostics from both producers. Conditional candidates,
  multiplicity and anchor deltas require review; the first rehearsal blocks
  conditional/multiple evidence and all nonidentical keys even when an
  operator supplies approval. A matching rule/line is not proof of semantic
  equivalence. Before enabling a production selector, record per-rule
  corpus decisions (including justified additions/removals), scoped
  verification, baseline/report/exit-code regressions and fallback behavior
  for unsupported syntax/budgets. Preserve unselected rules and original
  public findings; never count rehearsal keys as published diagnostics.
- [ ] D04.4 — Remove superseded SQL maps/duplicated sequence helpers only
  after migration parity and scoped verification, retaining unsupported/parse
  fallback coverage and documenting its limits.

Exit: two production consumers use the shared engine end-to-end; regression
checks pass and no permanent parallel analysis path exists for the same facts.

### D05 — Migrate remaining flow-dependent analyses

- [ ] D05.1 — Authorization, fail-open, tenant identity/isolation, filtered
  query use and bounded owner facts: check final targets and all relevant
  paths, preserve independent defense-in-depth and explicit owner policy.
  First implementation slice (in parallel with pending D04 verification):
  test-only `fail_open_preview` reuses completed-call property propagation
  for `P-RUST-VALIDATION-FAIL-OPEN`, retaining original validation origin
  and fallback method spans through local bindings/aliases. Direct legacy
  positive and newly proposed indirect candidates remain distinct; false
  fallback, unrelated receiver, optional cfg and test-path controls are
  covered by authored, unrun fixtures. May-origins are not resolved types
  or a proof of unauthorized access. No production activation or D04
  approval-set expansion. Input main: `7c4cd742d31bd539eca7506239988b10b43c8a22`.
  Second implementation slice: test-only `visit_unused_derivation` queries
  completed root-local definitions, dominance, repetition and potential
  consumers for `P-RUST-FILTERED-QUERY-NOT-EXECUTED`. The consumer retains
  original clone/filter and propagated query execution spans; legacy
  adjacency and nonadjacent candidates are compared without assuming clone
  purity, query type or tenant-policy semantics. Shadow/reassignment,
  filtered-copy consumption, different roots and non-dominating branches
  are negative controls. Three regression fixtures authored, unrun. No
  production activation or D04 approval-set expansion. Input main:
  `cbb2fb555d29a118f85a72ecc202be5d173ca9ca`.
  Third implementation slice: test-only `visit_unread_delegation_inputs`
  projects root-local unread parameter identities at reachable same-named
  delegations. The two authority/query omission rules accept only narrow
  local preparation (direct values, references, clone-shaped expressions)
  and suppress candidates on modeled reads; unknown transformations are
  outside coverage. This is not proof that a read forwards a value or that
  an omitted value violates the owner contract. Three authored regression
  fixtures, unrun; no production activation. Input main: `1b852857cb04a3328db98ef2341f0005ff81e1e0`.
  Fourth implementation slice: test-only auth-error mapping projects explicit
  denial match-arm tails/returns through exact singleton reaching definitions
  of local Err operands. Pattern and sink must belong to the same completed
  root and the selected arm must dominate the call. Shadowing, alternative
  definitions, unrelated arms, optional/test paths have authored regressions.
  No type resolution or concealment-policy verdict; ambiguous and opaque
  origins remain unassessed. Three fixtures authored, unrun; no production
  activation. Input main: `119cc658fce19a058a9f808ef556946941884edb`.
  Fifth implementation slice: test-only identity fallback provenance traces
  narrow tenant/identity receiver roles through singleton reaching local
  aliases, including nil/default fallback syntax and UI exemptions. Unknown
  effects, merges and replacements do not establish alias identity. The
  destination-binding lexical variant and independent post-hoc tenant
  isolation review remain on legacy; no claim of missing owner-query scope.
  Three regression fixtures authored, unrun; no production activation.
  Input main: `df8479d008868ea708500be5670f6bd838cad57c`.
  Sixth implementation slice: fail-closed preview reuses the bounded
  match-arm collector and generalizes matched operand provenance to
  reachable evaluated values as well as calls. PermissionScope::None
  literal true/Ok success and arm-local aliases are candidates; false,
  unrelated arms, ambiguous definitions, optional and test paths have
  authored regressions. No owner-policy or actual authorization proof.
  BOUNDED-OWNER-FACTS remains lexical for its present raw tracing-field
  shape: CFG currently treats macro contents as opaque, so moving that
  check would not improve coverage. Revisit raw-value alias provenance
  only with bounded macro argument contracts; not counted as a migrated
  rule. Three fixtures authored, unrun; no production activation.
  Input main: `64de5e3a9592041a246a1eb160d2de78988010ba`.
  Seventh implementation slice: preserve equality and struct operand
  evaluation in the existing CFG while retaining the opaque operation
  boundary. Test-only identity-field preview supplements (does not replace)
  direct AST shape checks for IDENTITY-FIELD-SELF-CHECK and
  TENANT-FIELD-IDENTITY-MISMATCH. Exact local aliases must trace to the
  same field-read expression for self-check; different reads are not
  equated. Tenant destination candidates require a distinct named role.
  RELEASE-SECURITY-MODE-DRIFT remains lexical: its present contract is
  an owner-location restriction on cfg!(debug_assertions), not a local
  value-flow claim. Three regression fixtures authored, unrun; no rule
  activation or resolved-type claims. Input main: `9500bfe10b94dec10753704770799c76c039879f`.
  Eighth implementation slice: NIL-UUID-COMPARE remains lexical because
  its current contract is direct idiom review, not an identity or value-flow
  guarantee. The initial inventory of 13 D05.1 rules is reviewed: ten have
  preview consumers (some partial), three retain independent checks. No
  activation or acceptance claimed; tenant post-hoc/destination-binding
  coverage and corpus reconciliation remain outstanding.
- [ ] D05.2 — Transaction lifetime/finalization, outbox, event and cache
  ordering, retries, state transitions and mutation/result propagation:
  distinguish deferred execution and changed identities; do not claim actual
  transaction atomicity or external side effects from syntax.
  First implementation slice: test-only mutation-before-success preview
  reuses result lifecycle projection, adding an opt-in discarded-result
  pairing with dominated successful exits. Existing D04 behavior remains
  unchanged. Named results retain the existing consumer checks. Propagated
  errors, inspected results, failure-only paths, nondominating branches,
  deferred roots and cfg/test scope are regression controls. Three fixtures
  authored, unrun; no activation. Input main: `bacc46fbaa913404829152b373c20dd2983f287f`.
  Second implementation slice: test-only ordered-mutation query pairs
  propagated operations using root-local target/receiver definitions,
  dominance and bounded route checks. REPEATED-MUTATION and
  PARTIAL-MUTATION-SEQUENCE retain separate shape contracts; changed
  definitions, intervening effects, cyclic order, reference overlap and
  transaction-named receivers (partial sequence) limit candidates.
  Singleton syntactic origins across the selected effect are may-identity,
  not value preservation, actual I/O or proof of absent atomicity. Three
  regression fixtures authored, unrun; no activation. Input main:
  `0d39913753638859decbd1af0374b1291f2f1f23`.
  Third implementation slice: test-only transaction-after-finalization
  preview reuses ordered mutation projection with the transaction binding
  as the selected target. It finds non-adjacent `?`-propagated commit/rollback
  followed by another finalization or a mutation on the same singleton local
  definition. Shadowing, intervening fallible effects, unrelated receivers,
  branch-only finalization and cfg/test scope have authored regressions.
  Transaction-named identifiers remain heuristics, not resolved SQLx/DB
  transaction types. Three fixtures authored, unrun; no activation. Input
  main: `aba955611190e570b53adcd72d210f21002575a6`.
  Fourth implementation slice: test-only retry-on-unclassified-error preview
  links a mutation result declaration to a direct `is_err()` guard and a
  same-operation retry in that guard's then branch. The result binding,
  mutation target and receiver must retain singleton root-local identities;
  extra reads, changed operands, unknown origins and non-dominating paths
  suppress candidates. Three fixtures authored, unrun; no activation. Input
  main: `5579005a1bf7926404e4dae552b095704936364f`.
  Ordered state-effect slice: reuse the existing bounded ordered-operation
  query for event-before-mutation, repeated-event-publication, and
  cache-invalidation-before-mutation. The preview shares the legacy
  propagated-call shape classifiers but uses root-local target identity,
  dominance and intervening-effect checks rather than statement adjacency.
  Repeated publication also requires the same receiver, method and await
  shape. Outbox publication remains outside the selector; this does not
  prove delivery, transaction ownership, alias identity or cache coherence.
  Three regression fixtures cover legacy retention, separated/awaited
  effects, exact evidence, changed bindings, alternate paths, intervening
  calls, and cfg/test scope. `cargo check --locked -p rustok-doctor --tests`,
  the scoped remediation gate (including all-targets Clippy), and
  `git diff --check` passed. This includes fixing pre-existing Doctor
  lint failures without suppressing lints or changing the report content.
  No tests or corpus runners were executed locally. CI run `50470078133`
  (Doctor job `155729103330`, integration `eb5f65df`) passed the locked
  Doctor suite and the selected repository corpus observation. The
  new-hygiene gate was skipped, and per-rule acceptance remains pending.
  No public producer or D04 approval change.
  Input main: `56a0292e4eaf51525e68b08dd97a416b3a3c3655`;
  refreshed base: `61d5b95803ea42348fd1a51041b1c62781a27f8d`.
  Cached-predecessor slice: the test-only
  `P-RUST-CACHED-PRE-MUTATION-RETURNED` preview reuses the bounded
  ordered-operation query. A recognized lookup must initialize the exact
  declaration reaching a direct `Ok(local)` tail or explicit return.
  The successful related mutation must dominate that return and the
  lookup declaration must dominate the mutation; different definitions,
  observed receiver overlap, cycles and unmodeled intervening effects
  block the candidate. A singleton local origin is syntactic evidence,
  not a freshness proof or a verdict on predecessor-return policy.
  Three regression fixtures cover adjacent and separated/awaited effects,
  rebinding, unrelated keys, receiver aliasing, skipped mutation,
  intervening opaque effects and cfg/test scope. The locked compile check
  for Doctor test targets, scoped remediation gate (all-targets Clippy),
  and diff check passed. Tests were not run locally; scoped execution and
  parity review are pending. The legacy producer, rule catalog and D04
  approval set are unchanged.
  Input main: `eb5f65df87fcd10a9f0ceccc3d5b374766c6b375`.
  CI run `50470751943` (Doctor job `155731266502`, integration
  `cd15d9ad`) passed all three cached-predecessor regressions and the
  Doctor suite (484 passed, three ignored). The separate D04 corpus
  observation passed; the new-hygiene gate was skipped.
  Event/cache comparison slice: the existing observation-only
  `compare_selected_repository_corpus` now also compares the four D05.2
  event/cache rule IDs on a separate fixed corpus of build event fan-out,
  cache invalidation, committed mutation, duplicate observation and an
  outbox test-path control. It reuses one legacy scan per file and reports
  shared line keys, legacy-only and preview-only keys, unresolved legacy
  observations, exclusions, cfg and multiplicity. Original UTF-8 byte
  ranges remain in the report. An incomplete projection does not turn a
  missing legacy key into an intentional removal. The three comparison
  regressions include positive, excluded, conditional same-line and
  invalid/incomplete controls. No CI workflow, D04 approval set, or
  published analyzer was changed. The built legacy CLI found zero public
  findings for the four rule IDs in its `hygiene --all --json --threads 4`
  scan (7,707 files, one AST parse failure). This baseline is neither a
  guarantee of absence nor a substitute for the paired observation. The
  locked Doctor test-target compile check, scoped remediation gate
  (all-targets Clippy), and diff check passed. Tests were not run locally.
  Input main: `d9e8bb602e0c75412f5e47344c766fd15823c63f`.
  CI run `50471671740` (Doctor job `155734149682`, integration
  `97501d31`) passed the locked Doctor suite (487 passed, three ignored)
  and the paired corpus observation. Both analyzers reported zero findings
  across the six inputs (five production files and one test-path control).
  All 12 file/group comparisons had complete modeled analysis, no parse
  failure and no invalid evidence. All three new fixture regressions
  passed; the new-hygiene gate was skipped. The corpus confirms negative
  observations only; no production positive, semantic parity or cutover.
  Production witness discovery slice: the same observation-only runner
  inventories tracked Rust source paths under `crates/` and `apps/`,
  excluding Doctor's own code and conventional test/support paths. A
  text hint only controls parsing. The shortlist then requires an AST
  source shape from the existing event/cache rule policy and two distinct
  selected operations in the file; that is not proof of same-root flow or
  a finding. Reuse the paired analyzers for at most 64 extra files, without
  changing either analyzer, the fixed corpus, or the CI workflow. Report
  scope/parse/oversize/deferred counts and isolated source shapes. The
  discovery fixture guards against comment text, test-only source, and a
  single dual-purpose cache removal manufacturing a pair. The locked
  Doctor test-target compile check, scoped remediation gate (all-targets
  Clippy), and diff check passed. Tests were left to CI.
  Input main: `c6781ecacac1a4f88314604d93a836fc8ee33e83`.
  CI run `50472610994` (Doctor job `155736936256`, integration
  `d69354bc`) passed 488 Doctor tests (three ignored) and the separate
  corpus observation. Discovery inventoried 6,099 eligible source paths
  and parsed 1,678 text candidates with zero parse failures. None contained
  an admitted starting operation, so no extra pairs were compared and no
  files were deferred. This is a result for the current shapes and scope,
  not evidence that the underlying defects do not exist. The new-hygiene
  gate was skipped. Real near misses include deliberate fan-out through
  `publisher.publish(event.clone()).await?` in `build_event_hub.rs`, and
  the awaited, infallible `self.cache.invalidate(key)` in `cache_atomic.rs`.
  Neither is evidence of a defect. Before extending the preview, map the
  owner-backed receiver, input and effect contracts and keep these
  non-matches as controls; do not broaden from method names alone.
  Owner-contract slice: six live method controls exercise the differences
  below without changing either diagnostic producer. The fixed observations
  now also include transactional Outbox storage and both generation-aware
  cache paths. These are negative controls, not production-positive evidence.

  - **Build publication/fan-out.** The
    [build owner port](../../../../crates/utils/rustok-build/src/events.rs)
    accepts a typed `BuildEvent`. The [server composition](../../../../apps/server/src/graphql/mutations.rs)
    configures both a local hub and an EventBus adapter; the latter maps
    `BuildRequested` to an envelope. The
    [hub implementation](../../../../apps/server/src/services/build_event_hub.rs)
    broadcasts locally and the composite intentionally sends a clone to
    each adapter. Repetition in that loop does not establish duplicate
    delivery to one destination, and the same method name does not
    establish a transactional writer.
  - **Durable Events.** The
    [event flow contract](../../../../docs/architecture/event-flow-contract.md)
    separates owner-transaction staging from delivery after commit.
    [OutboxEventWriter](../../../../crates/libs/rustok-outbox-storage/src/transactional.rs)
    validates and writes the envelope using the caller's transaction.
    Ordering analysis must distinguish such staging from direct publication,
    and bind any future pair to the actual event identity, transaction and
    owner mutation. Do not add a generic field-receiver or clone exemption.
  - **Cache operation vs. owner mutation.** The
    [CacheBackend port](../../../../crates/modules/rustok-cache/ports/src/lib.rs)
    returns a typed result, but the
    [local atomic adapter](../../../../crates/libs/rustok-core/src/cache_atomic.rs)
    awaits its local invalidation under a write lock, while the
    [generation-aware adapter](../../../../crates/modules/rustok-cache/src/backend_generation.rs)
    re-derives a physical key and checks the namespace snapshot on each
    bounded invalidation attempt. An identical logical key is not proof
    of the same physical effect. The
    [write fencing ADR](../../../../DECISIONS/2026-12-12-cache-namespace-write-fencing.md)
    also excludes unobserved remote rotations from its guarantees.
  - **Versioned cache return.** The
    [tenant locale cache](../../../../apps/server/src/middleware/locale.rs)
    admits a hit only after comparing its original generation with the
    current one after the awaited lookup. This is separate from the
    local predecessor-after-mutation rule. A test-only observation can
    first track an explicitly identified token, the keyed read and the
    dominating comparison; unsupported aliases, deferred roots and
    missing ownership remain unassessed. Do not infer a reportable defect
    from a method spelling or broaden the current rule ID.

  The six controls assert absence of legacy and preview findings within
  named owner methods using original source spans. They do not prove
  analyzer parity, contract conformance, or completeness of a file scan.
  The locked Doctor test-target compile check, scoped remediation gate
  (all-targets Clippy), and diff check passed. Tests were left to CI.
  Input main: `803f99d44c2465d4b0e5cca333547f8045c97568`.
  CI run `50473215564` (Doctor job `155738845042`, integration
  `f4b5b7d9`) passed 489 Doctor tests (three ignored), including all six
  owner method controls, and the separate nine-file corpus observation.
  The three added files had no legacy or preview hits, parse failures,
  incomplete modeled observations, or invalid evidence. Production
  discovery still shortlisted zero files; the new-hygiene gate was
  skipped. No production parity or producer switch is approved.
  Generation-read slice: a test-only projection links the two distinct
  bindings of the same `key_snapshot` tuple declaration to the borrowed
  physical key of `self.inner.get(&key).await` and the token used by a
  direct `if self.snapshot_is_current(token)`. The generic query consumes
  the existing root-local definitions and check/read dominance, then
  bounds the search for effects to the last selected await and first token
  use. A subsequent loop iteration must not be mistaken for an intervening
  effect. The shape adapter does not resolve receiver types or infer that
  other returns are guarded, that aliases preserve values, or that a
  remote namespace is current. The locale filter closure remains outside
  this slice. No public catalog entry or finding is emitted.
  Three regressions cover the real `GenerationAwareCacheBackend::get`
  retry loop, changed or wrong tuple slots, unrelated aliases, order and
  intervening effects, cfg/test scope and deferred checks. The locked
  Doctor test-target compile check, scoped remediation gate (all-targets
  Clippy) and diff check passed. Tests were left to CI.
  Input main: `576ccdb76165fcef61a872dbf062c78d552af7e4`.
  CI run `50473923957` (Doctor job `155740975984`, integration
  `af86e8a6`) passed 492 Doctor tests (three ignored), including all three
  generation-read regressions. The live backend test confirmed one mapped
  capture/read/recheck triplet and verified its original source ranges.
  The existing paired corpus observation passed; the new-hygiene gate
  was skipped. No production detector was enabled.
  Locale filter slice: the [locale owner](../../../../apps/server/src/middleware/locale.rs)
  explicitly imports the [LocalCache native capability](../../../../crates/modules/rustok-cache/embedded/src/local.rs),
  which returns an `Option` from its awaited `get`. Under that fixed owner
  contract, the [immediate filter](https://doc.rust-lang.org/std/option/enum.Option.html#method.filter)
  runs the predicate only for a hit. The prototype admits only three
  consecutive owner locals: a successful `Some(version)` capture, a read
  keyed by that tenant and version, and a direct `filter(|_| ...)` on its
  result. Scoped lexical checks reject shadowed captures and a separate
  reaching-definition query verifies the filter receiver resolves to that
  exact awaited read. The closure root stays separate and no facts are
  imported from a stored, async, or arbitrary filter closure. It does not
  prove that the filtered result reaches every return or that the tenant
  cache is globally fresh. Three test-only regressions cover the live
  owner method, shadow/deferred cases and path, owner and cfg controls.
  No rule IDs, warnings, or automatic changes to scanned source were added.
  The locked Doctor test-target compile check, scoped remediation gate
  (all-targets Clippy), and diff check passed. Tests were left to CI.
  Input main: `4c140947a702a377f19b4cf75fc32a0f5f4c4ced`.
  Integration `8a6c1cce` was verified on descendant `f29ee988`, with no
  intervening Doctor or locale source changes. CI run `50475533600`
  (Doctor job `155746117536`) passed 495 tests (three ignored), including
  all three locale regressions, and the separate selected-corpus run.
  The live owner test confirmed the original capture, awaited lookup
  and equality-check ranges. The new-hygiene gate was skipped.
  Locale-return slice: a test-only query traces direct tail expressions
  and explicit returns reached after the verified filter invocation.
  The selected call must dominate the returned local use and the local
  must have a single reaching declaration; the two original AST
  initializer identities distinguish the filtered result from the raw
  awaited read. Replacements, aliases, merged or indirect returns and
  bypassed paths are unassessed; deferred roots remain separate.
  Unknown CFG effects are retained as uncertainty even when the static
  declaration is identified. In particular, the live locale method's
  counter calls are not assumed pure. This records the declaration that
  reaches a return, not proof of cache freshness, runtime value
  preservation, or a defect. The live owner test and three fixture
  regressions cover both return forms, opaque effects, replaced values
  and closure boundaries. No new public finding or automatic fix.
  The locked Doctor test-target compile check, scoped remediation gate
  (all-targets Clippy), and diff check passed. Tests were left to CI.
  Input main: `75e074209379e6b5fffff69d2de06173120edf68`.
  CI run `50476207142` (Doctor job `155748212214`, integration `77796781`)
  logged 498 passing Doctor tests (three ignored) and a successful
  selected-corpus step, including the live method and the three new
  return regressions. GitHub marked the overall run cancelled; the cited
  Doctor steps had already completed successfully. The new-hygiene gate
  was skipped. No production parity or activation is implied.
  Review-threshold slice: an internal review candidate must return the
  exact pre-filter declaration after the verified filter, be in a complete
  non-conditional observation, and have an unobstructed modeled path from
  that call to the returned use. The initial typed control requires an
  explicit `::core::primitive::u64` payload in both the owner's LocalCache
  field and the fully qualified Option return type; no Copy traits, type
  aliases or compiler resolution are inferred. This admits a by-value
  Option copy for the exact immediate-filter shape, not unknown effects
  after it. Later calls, awaits and field writes block review even when the
  declaration identity remains known. Filtered results are not candidates;
  unresolved origins, missing type evidence and partial paths have
  explicit blockers. The real locale owner still returns an `Arc`
  snapshot and remains a negative control. The positive is a fixture only:
  original read, filter and return byte ranges are preserved for review,
  but there is no production witness, rule ID, warning or autofix.
  The locked Doctor test-target compile check, scoped remediation gate
  (all-targets Clippy), and diff check passed. Tests were left to CI.
  Input main: `a0c4ac8d591bb4c484ffa359318c22b3e514cf18`.
  CI run `50476976560` (Doctor job `155750575820`, integration `7f31f392`)
  passed 500 Doctor tests (three ignored), including the explicit-copy
  evidence and uncertainty controls, plus the separate selected-corpus
  run. The real locale return remains a non-candidate and D05.2 discovery
  still found no production shortlist. The new-hygiene gate was skipped;
  no public rule or cutover was enabled.

  Owner-backed positive search (main `935ea977eb8d0e9f723fa7228e27c0c917ec0740`):
  enumerate tracked Rust source paths under `apps/` and `crates/` with the
  D05.2 production-path filter, then inspect textual `LocalCache<...>`
  type applications and the corresponding owner call flow. The inventory
  covered 6,099 eligible files. Seven files mentioned the generic type:
  its own implementation and six application files. No explicit
  `u64` payload was found. This is a bounded source inventory of the
  current shape, not Rust type resolution, a proof of absence across
  aliases and adapters, or a full repository audit.

  - [Tenant locale](../../../../apps/server/src/middleware/locale.rs)
    returns the filtered binding and stores `Arc<TenantLocaleSnapshot>`.
    The return is not a bypass, and the payload is outside the explicit
    Copy shape required by the experimental review threshold.
  - [Channel resolution](../../../../apps/server/src/middleware/channel.rs)
    rechecks its version after awaiting resolution and retries if it
    changed. [Field definitions](../../../../apps/server/src/services/field_definition_cache_base.rs)
    admit rows only on an entry-generation match; this is a projection
    from a structured entry, not a return of a Copy value before filtering.
    [Permissions](../../../../apps/server/src/services/rbac_runtime.rs)
    compare the post-await token and the cached snapshot token before
    returning a matching snapshot. The two Marketplace providers use
    `Arc` payloads and coalesced loads, not the locale filter.
  - No owner-backed positive met the threshold. Keep the locale prototype
    test-only without making the existing cache rules looser or adding a
    warning. No scanner, rule catalog, workflow, or runtime source changed
    in this checkpoint.

  The completed independent D05.2 review started with
  `P-RUST-JOIN-INNER-RESULT-DISCARDED`. In
  [materializer output collection](../../../../crates/workers/rustok-module-build-worker/src/materializer.rs),
  a singly propagated join is the tail result, so the inner result is
  returned, not discarded. In
  [event initialization shutdown](../../../../apps/server/src/services/event_transport_factory.rs),
  the owner deliberately distinguishes a failed join from an ordinary
  startup rejection during shutdown. Use those contracts as separate
  controls; do not infer a lost task error from the count of question marks.
  Spawned-result slice: a test-only preview for
  `P-RUST-JOIN-INNER-RESULT-DISCARDED` links a singly propagated
  `handle.await?` in a discarded statement or wildcard local to the exact
  root-local `tokio::spawn` declaration with a Result-shaped async tail.
  It shares the legacy source and join shape policy, but allows intervening
  statements only when the reaching definition remains unique and known
  and dominates the join. Replacement, shadowing, opaque effects and
  deferred roots do not establish provenance. Double propagation, returning
  or consuming the inner result, and non-Result-shaped or unrecognized
  spawns are outside the candidate shape. A returned inner result and an
  intentionally ignored startup rejection remain live owner controls.
  This is syntactic evidence, not type resolution or a judgment on task
  cancellation or shutdown policy. A wildcard discard can be deliberate;
  compare the reviewer value against rustc's existing unused-result
  diagnostics before proposing any public changes. Four regressions cover the legacy
  adjacent positive, new separated wildcard, negative paths and the two
  owner controls. The locked Doctor test-target compile check, scoped
  remediation gate (all-targets Clippy), and diff check passed. Tests were
  left to CI. No production producer, rule catalog or autofix changed.
  Input main: `8e69b058248bb9d0445ed0e24a8af4f18551c39c`.
  CI run `50478559693` (Doctor job `155755604914`, integration `82c32bfc`)
  passed 504 Doctor tests (three ignored), including all four join-result
  regressions, and the separate selected-corpus run. The two live owner
  methods remained non-findings; the non-adjacent discard is a fixture,
  not a confirmed production defect. The new-hygiene gate was skipped.
- [ ] D05.3 — Calculation overwrite, configuration shadowing, discarded
  results, loss-of-value, guard/reachability and branch-completeness rules.
  Preserve intentional defaults, recovery and side-effect evaluation.
- [ ] D05.4 — Ownership/read-only-use and local resource/guard facts:
  conservative moves/borrows/escapes, explicit drop and shadowing, async
  suspension, lock order and loop cost contexts. Do not become a borrow checker.
- [ ] D05.5 — Audit remaining inventory from D00; migrate every genuinely
  flow-dependent rule or document a reason to retain independent syntax
  analysis. Remove obsolete code, avoid duplicate finding producers.
- [ ] D05.6 — Re-run parity, determinism, strict/baseline and resource tests.
  Update per-rule evidence limitations in the owner contract/catalog.

Exit: one local flow implementation for supported shared semantics, existing
useful diagnostics preserved, verified defects fixed, no unnecessary new layers.

### D06 — Code Security classification and reporting

The initial redacted security projection is implemented after the
ecosystem comparison above. Classification is incremental; report adapters
remain optional and do not need to reproduce or consolidate external
scanner output.

- [ ] D06.1 — Inventory existing source/compiler/owner-review security rules;
  classify them in the canonical executable catalog without renumbering IDs
  or duplicating rule definitions. Keep category orthogonal to severity,
  confidence, and evidence. Define a deterministic primary category (and
  additional tags only if useful), catalog coverage and compatibility tests.
- [ ] D06.2 — Define evidence levels: confirmed defect only when the
  applicable contract and evidence establish it; potential vulnerability
  candidate when context is unresolved; review candidate for legitimate
  hazardous operations needing owner verification. High confidence is not
  automatically confirmed exploitability. Preserve existing confidence/impact
  gate behavior; do not introduce a second competing severity model.
- [ ] D06.3 — Add security selection in the shared CLI/library pipeline and
  xtask adapter: target `doctor security --all`, `--changed --strict`,
  `--crate product`, and compatible staged/diff/only-new selectors. Keep
  hygiene inclusive; security is a filtered projection of the same findings,
  not another scanner. Define behavior of coverage, ignore and other filters.
- [ ] D06.4 — Extend text, JSON, CSV, Markdown, annotations and patch/report
  consumers compatibly; preserve baseline identity and count semantics,
  deterministic order, exit codes and incomplete analysis signaling. Ensure
  secrets, untrusted control characters and source evidence are safely
  rendered; never reproduce actual credential values in security findings,
  suggestions, patches or logs. Use synthetic secret fixtures.
- [ ] D06.5 — Test filtering parity with hygiene, mixed categories, empty
  results, compiler adapters, legacy consumers and strict/baseline behavior.
  Document security scope and gaps without claiming a clean scan proves safety.

Exit: independently selectable security category, one diagnostic pipeline,
stable rule IDs, verified compatibility and catalog completeness.

### D07 — Security rules and coverage matrix

Inventory coverage from the ecosystem before considering native rules.
Use separately run established security tools for covered families; native
work is conditional on a concrete uncovered RusToK-specific contract.

For each family below: inventory existing rules, map their IDs and coverage,
identify actual missing checks, add bounded evidence-backed rules only where
justified, provide positive/negative/boundary fixtures and remediation advice.
Do not duplicate compiler or owner review, invent broad high-confidence rules
from names, or add a rule solely to fill a matrix cell.

- [ ] D07.1 — Memory safety and Unsafe Rust: raw pointer lifetime,
  use-after-free/double-free candidates, raw ownership transfer, bounds and
  capacity, MaybeUninit, pinning, transmute/layout/alignment, unsafe Send/Sync,
  documented safety invariants. Unsafe itself is not a defect.
- [ ] D07.2 — FFI safety: ABI/unwinding, foreign ownership and pointer/length
  contracts, allocator pairing, null/bounds and callback lifetimes.
- [ ] D07.3 — Injection: SQL, command, path, template/HTML injection; distinguish
  parameterization, structured arguments, contextual escaping and untrusted data.
- [ ] D07.4 — Authorization, authentication and tenant isolation: fail-open
  decisions, missing or stale guard candidates, scope/identity confusion,
  credential/session and token validation misuse. Do not infer owner access
  policy without evidence.
- [ ] D07.5 — Cryptography and secrets: weak algorithms for security uses,
  unsafe randomness, embedded credentials, secret logging/Debug/error exposure.
  No scanning external services or testing real credentials.
- [ ] D07.6 — Network and filesystem: SSRF candidates, TLS verification bypass,
  untrusted URLs/redirects, path traversal, symlink/temp-file/permission risks.
- [ ] D07.7 — Resource and concurrency safety: unbounded input/allocation,
  denial-of-service, backpressure, deadlock/race/TOCTOU candidates, cancellation
  and timeout behavior; actual runtime limits and schedules need owner evidence.
- [ ] D07.8 — Error security: fail-open fallback, error swallowing, information
  leakage; deliberate redaction, concealment and fail-closed policies stay valid.
- [x] D07.9 — Supply chain: classify existing dependency checks and establish
  optional offline/imported evidence contract for RustSec/cargo-audit,
  cargo-geiger, compiler diagnostics and Miri where appropriate. These are
  distinct tools with distinct coverage; never treat unsafe count, advisory
  absence or a passing Miri execution as universal safety proof. Do not run
  external tools implicitly, execute untrusted code or require a network/build
  for the native scanner. See the [independent lockfile audit checkpoint](#d079-independent-lockfile-audit-coverage--2026-12-24).
  Independent evidence is sufficient; optional report consolidation is not required.
- [x] D07.10 — Reconcile every security family against canonical catalog and
  document native, compiler/external, owner-review and not-yet-covered cases.
  See the [dated reconciliation](#d079d0710-executable-coverage-and-independent-evidence--2026-12-24).
  Inventory completion is not closure of the individual security families.

Exit: security inventory has explicit dispositions, supported rules and
verified tests; uncovered semantics remain visible, not falsely marked safe.

### D08 — Bounded local taint analysis and security evidence

Deferred pending evaluation of existing Rust data-flow and taint engines
(e.g. CodeQL). Use external queries or models when they adequately cover
the witness; do not build a competing generic taint engine. Existing
bounded local analysis remains an option only for an evidenced residual
Doctor-owned gap.

- [ ] D08.1 — Introduce rule-owned source/sink/sanitizer models over D03's
  shared facts: explicit untrusted request/argument/input boundaries, sinks
  for SQL/process/path/network/template operations, contextual validation
  and transformations. Avoid declaring every argument untrusted or every
  method named sanitize safe.
- [ ] D08.2 — Track origin through direct assignments, local aliases, known
  string operations and branch merges; distinguish unknown, possibly tainted
  and established taint. Invalidate on mutations, unknown effects and escapes.
  Preserve conservative may-flow; a must-sanitization proof must cover every
  feasible relevant path. Bound provenance and loop convergence.
- [ ] D08.3 — Implement SQL source-to-sink as the first vertical security
  consumer, then extend only to narrowly supported command, path, SSRF and
  template sinks where existing rule contracts/evidence justify it.
  Parameter binding is not generic sanitization; escaping is context-specific.
- [ ] D08.4 — Provide concise source/transfer/sink evidence without sensitive
  payloads; report review candidates for unresolved types, call targets,
  aliasing and macro semantics. Preserve existing lexical coverage on
  unsupported/failed AST where explicitly contracted.
- [ ] D08.5 — Test source/sink pairs, safe parameterization, different
  contextual sanitizers, shadowing, partial branch sanitization, early exit,
  unknown calls, aliases, nested/deferred execution and budget exhaustion.
  Compare against D04/D07 results and eliminate competing SQL flow producers.

Exit: bounded local taint analysis integrated into the existing pipeline with
auditable evidence, negative fixtures, and no whole-program proof claims.

### D09 — Performance, robustness and release stabilization

- [x] D09.1 — Audit actual call sites for repeated AST walks, quadratic suffix
  scans, duplicate source/graph buffers, excessive fact clones, pathological
  regular expressions, unbounded recursion and resource exhaustion. Fix
  concrete defects; preserve precision when removing redundant work.
  [Final quality-scope reconciliation](#d09-index-repeated-native-lookup-and-avoid-unused-parity-records--2026-12-24)
  records the actual paths and measured controls.
- [x] D09.2 — Measure synthetic and real-repository release workloads against
  D00 with the same inputs, build profile and machine. Record one/two/four
  workers (and meaningful additional counts), throughput, wall time and peak
  RSS. The [original D00 replay](#d09-replay-original-d00-and-close-delegated-clippy-profile-gap--2026-12-24)
  records this for the quality scope; no regression threshold is approved.
- [x] D09.3 — Add stress fixtures for large functions, deeply nested/malformed
  source, dense CFGs, loops and branching, Unicode, generated/vendor exclusions,
  mixed feature cfg, and many findings. Check bounded failure/unknown handling
  and no panics on supported inputs. The [stress reconciliation](#d09-stress-reconciliation--flat-return-types-and-patterns--2026-12-24)
  records shipped quality-scope coverage; not a universal parser guarantee.
- [x] D09.4 — Re-run CLI/library/xtask parity, all report and baseline formats,
  security-only results only if a Doctor security mode is actually shipped,
  inclusive hygiene results, all Git selectors and deterministic output
  across worker counts. Review report redaction and
  input/output safety. Verify optional compiler/external evidence semantics.
  Accepted for the shipped quality scope by the recorded report matrix and
  focused controls; no new security mode is shipped.
- [x] D09.5 — Run scoped verification, catalog coverage and remediation gate.
  Resolve all known in-scope defects, record actual verification gaps rather
  than mark complete. Update local README and owner contract to match code,
  archive/remove obsolete implementation paths, and document remaining limits.
  [Final independent CI evidence](#d095-self-contained-acceptance-evidence--2026-12-24)
  closes this item for shipped quality scope.

Exit (shipped quality scope, accepted at `f0ba9d7`): all required checks executed successfully, benchmark results recorded,
no known unresolved in-scope defects, all inventory entries accounted for, and
the maintainer can make a production-readiness decision based on evidence.
Do not keep adding rules indefinitely after the agreed scope is complete.

## Proposed module boundary diagnostics

This proposal sits outside D00–D09. It adds no active rule, scan mode or
CI requirement. The question for each finding is which published operation
the consumer bypassed and what evidence supports that conclusion.

Start with the [SEO and Media import case](../../../../docs/standards/logic-hygiene-patterns.md#p-optional-owner-port-edge--keep-optional-provider-implementations-out-of-consumers).
Keep a fixture where SEO depends on `rustok-media-ports` alone. Pair it
with the former re-export through `rustok-media` that forced the runtime
into a build intended to omit Media. A text match on `media` flags both.

Use the existing [dependency guard](../../../../scripts/architecture_dependency_guard.py)
and its `--fba-inventory` output to locate candidates. Compare the selected
normal/build Cargo tree with the owner's contract and a build omitting the
provider. The inventory includes optional and target-specific declarations.
It cannot establish what ran. Reuse manifest validation for dependency
closure and cycles. Keep ownership and dependency policy with their
existing authorities.

Include a fixture with incomplete profile coverage. For example,
[Marketplace Listing](../../../../crates/modules/rustok-marketplace-listing/rustok-module.toml)
declares its admin UI in a package selected by the
[Marketplace composition](../../../../modules.marketplace.toml). An inventory
that omits that profile cannot conclude that the package lacks a declaration.
Report which manifests were examined. Check whether a particular build
should link that UI separately.

| Review question | Evidence to investigate | Valid case to protect |
| --- | --- | --- |
| Did a consumer reach into another owner? | Trace a private repository, entity, SQL statement or object key to its owner and caller. | A published port or [owner-supplied SQL in an authorized Index snapshot](../../../../DECISIONS/2026-11-08-distribution-index-owner-read-contracts.md). |
| Is a requirement hidden or cyclic? | Show the missing mandatory declaration or the closed path of required activation edges in the selected manifest. | A typed contract dependency, event subscription or callback can exist without a lifecycle edge. |
| Does a contribution break its extension point? | Compare the actual binding with declared versions, cardinality, selection and behavior when absent. Check for supplier-specific dispatch in a shared host. | Generated composition, a named owner adapter or multiple contributors where the owner allows them. |
| Can a disabled or unauthorized caller still act? | Trace the protected effect and the enforcement point. Check stale grants, cross-tenant cache reuse and queued work with [consumer tests](../../../../docs/architecture/overview.md#optional-capabilities-by-operation). | Enforcement may happen in an owner port. Recovery of a committed receipt can be legitimate under current authority. |

Report the consumer, owner, operation, profile, source location, evidence,
confidence and remaining verification. Unresolved macros, indirect calls
and unknown configuration leave the relevant question open. A missing
local guard alone cannot prove an authorization bypass. Keep the existing
incomplete-scan exit rules. Default to reporting. A reviewer decides on
remediation after inspecting the owner contract. Never rewrite business
logic, grants or lifecycle dependencies automatically.

Before proposing enforcement, run a confirmed violation, a permitted
counterexample and an unresolved case for each supported check. Record
detected and missed violations, false positives and unresolved cases
separately. Require detection of every confirmed fixture, zero false
positives on permitted fixtures and zero definitive verdicts on unresolved
fixtures. Report gaps in runtime coverage independently of static results.

## Verification contract

Use the workspace toolchain and root directory. At minimum for affected code:

```sh
cargo check -p rustok-doctor
cargo test -p rustok-doctor
cargo clippy -p rustok-doctor --all-targets -- -D warnings
cargo fmt --check -p rustok-doctor
cargo xtask doctor coverage
cargo xtask doctor hygiene --path crates/utils/rustok-doctor/src --json
cargo xtask doctor hygiene --diff <base-sha> --only-new --strict
python scripts/verify/verify-remediation-gate.py --files <changed-paths>
```

Replace placeholders with real inputs. Check xtask/standalone parity for any
CLI changes; add security-mode invocations once implemented. Run repository
documentation verification for plan/index updates as available. Full workspace
tests and lengthy integration suites remain maintainer/CI work unless
requested. A self-scan finding is not automatically a verified defect; assess
the rule, evidence and contract, fix actual defects, document candidates.

Manual performance procedure: see [owner contract](README.md#manual-performance-check).
Record measurements, do not fabricate timing thresholds or claim speedups
without comparable runs. All claims of tests, Clippy, gate or benchmarks must
be grounded in actual command output.

## Live evidence and blockers

**Historical authoring checkpoint.** The initial unavailable-toolchain and
untested-slice statuses in this table describe that original session. Use
the [current delivery roadmap](#current-delivery-roadmap--2026-12-23) and
later dated verification checkpoints for current execution evidence; do not
interpret this as a current environment or package-test blocker.

| Scope | Status | Evidence / next action |
| --- | --- | --- |
| Existing Doctor stabilization | Integrated, verification pending | Source history includes `b3c5cfa`, `ac83c88`, `23bdb2e`, `f8c40e6`, `0c659e2`, `1b08edb`, `3c80763`, `0c9c539`. Review current main, not historical snapshots. |
| D00.1–D00.2 | Source inventory complete; verification blocked | Environment inspected; 217 native rule dispositions and fixture references recorded above. No Rust checks run. |
| D00.3 | Pending execution | Capture actual parity and benchmark evidence when toolchain is available. |
| D00.4 | Contract recorded | Supported semantics, initial resource ceilings, uncertainty, evidence and migration regressions specified; no code shipped. |
| D01.1 | Implementation slice integrated; verification pending | Input main 8eff8026728a59bab92554dcf41681b54f9ba152. Single-root Syn traversal and conservative refutable/conditional pattern resolution added to binding table; fixtures cover evaluation order and scope isolation. No production cutover; Rust checks remain blocked. |
| D01.2 | Implementation slice integrated; verification pending | Direct local access and transfer candidates recorded; three focused fixtures. Copy/move and alias semantics unresolved; opaque effects preserved. |
| D01.3 | Implementation slice integrated; verification pending | Input main a02072b47e593671d1dbe9cd2338407675c8bc2a. File-root discovery, root-local bindings, unknown capture provenance, bounded aggregate traversal and pattern accounting; four fixtures. Type/pattern const expressions and macro expansions remain outside discovery; shared cfg handling D01.4. |
| D01.4 | Implementation slice integrated; verification pending | Input main 4b630fe0a63de2b5da5db05799f02437d038ca60. Shared syntax policy, conditional subtree provenance and checked original UTF-8 range mapping; four fixtures. Span mapping is on-demand, not yet consumed by production reports. |
| D01.5 | Source review slice integrated; verification pending | Input main abc889534410c06047543f2687b18a2c48f6541b. Corrected optional scope-local binding resolution; shared cfg predicate recursion is bounded and malformed multi-predicate cfg is not treated as test-only. Three regression fixtures. Environment rechecked: no cargo/rustc/rustfmt or checkout; tests/gates not run. |
| D02.1 | Initial implementation slice; verification pending | Input main f8422522157968c58d2d266387049cc73a259bf7. Dense root-local graph IDs, bounded adjacency, source spans/borrowed AST, straight-line lowering and explicit cfg bypass; unsupported flow has unknown exit. Four fixtures; no runtime checks. |
| D02.2 | Implementation slice; verification pending | Input main 3c1ecd27da036901ded6e13d89178b85f302280f. Explicit conditional/guard/pattern/return/residual paths and detached continuations; five fixtures. No type-based exhaustiveness or nested opaque expression semantics. |
| D02.3 | Implementation slice; verification pending | Input main 00bc112b2ad34d2917d1b944d6efc874b8fc8306. Loop/iterator paths, labeled targets, detached control transfers and conservative opaque transfers; five fixtures. No compiler evidence. |
| D02.4 | Implementation slice; verification pending | Input main 0f72cb29f4d901f35874734b7ee32223f6e63b39. Reverse adjacency, bounded may-reach and non-vacuous structural domination, including opaque/cfg paths. Four fixtures; no compiler evidence. |
| D02.5 | Source review slice; verification pending | Input main 5fff2ad4c0796d53b3603aee91a20b105d7b71ec. Explicit operand ordering, direct assignment nodes, call effects distinct from lexical transfers, and bounded lowering work; four fixtures. No Rust execution evidence. |
| D03.1 | Next implementation task | Integrate binding/CFG correspondence and reaching definitions. |
| D03–D09 redesign | Implementation pending | Follow ordered tasks above; D01/D02 execution evidence remains pending. |

No compiled/test/benchmark evidence was obtained while authoring this plan.
The GitHub connector permits source and diff review but the project toolchain
and checkout are unavailable in that execution context. Do not close pending
verification until actual execution or maintainer-provided results exist.

## Latest verification checkpoint — 2026-12-16

- CI run `49729960695` on `2836a2a1` ran
  `cargo test --locked -p rustok-doctor`. The unit suite passed:
  **276 passed, 0 failed, 1 ignored**. CLI integration passed
  **50 passed, 0 failed, 1 ignored**; the other integration target passed
  **108 tests**. The logic integration target passed 29 tests and exposed
  one false positive in `numeric_business_rules_preserve_explicit_conversions_and_error_handling`.
- The false positive is `P-RUST-PERCENT-DIVISION-BEFORE-FLOAT` on
  `(discount_percent / 100f32) as f64`. The rule currently discards the
  numeric literal suffix returned by `unsigned_literal`, so a floating
  divisor is treated like integer `100`. Preserve the suffix and reject
  `f32`/`f64` divisors; keep integer-suffix divisors eligible.
- The former Cargo.lock drift is resolved: the `icu_list` lock entry now
  includes `serde` (commit `aaa5bae8`). The Syn 3 guarded-pattern collector
  and its regression are included in the passing unit suite; no Syn 3 API
  compile error surfaced in the Doctor build.
- The two CLI fixture corrections are now verified: strict mode only fails
  high-confidence findings, and invalid `--diff` reference coverage runs
  inside a Git repository.
- Workspace-wide Formatting failed with **818 distinct paths**, including
  27 Doctor paths. This is not a scoped formatting result; do not mass-format
  unrelated workspace code. No scoped Doctor-only formatting result exists.
- At the last poll, Clippy and both workspace Cargo Check jobs were still
  running. Cargo Deny failed in the prior run on current RustSec advisories
  and yanked packages, independently of Cargo.lock resolution.
- No local `cargo`, `rustc`, or `rustfmt` is installed in this execution
  environment. The separate selected-corpus run and D03 real-consumer exit
  evidence remain outstanding.
- Next: fix the floating-divisor false positive, rerun the Doctor suite, then
  collect the remaining scoped Clippy/check and corpus evidence.

## Numeric literal follow-up — 2026-12-16

- CI run `49729960695` on `2836a2a` completed the Doctor test binaries
  with: library **276 passed, 0 failed, 1 ignored**; CLI **50 passed,
  0 failed, 1 ignored**; hygiene examples **108 passed, 0 failed**; logic
  **29 passed, 1 failed**.
- The remaining logic failure is a false positive from
  `P-RUST-PERCENT-DIVISION-BEFORE-FLOAT` on
  `discount_percent / 100f32`. The AST literal helper accepted the numeric
  value while ignoring its `f32` suffix; suffix-only float literals can be
  represented through the integer-literal node. `unsigned_literal` now
  rejects float suffixes, preserving integer-only divisor detection. The
  existing regression test remains unchanged.
- The earlier CLI integration failures are resolved: strict mode intentionally
  gates only high-confidence findings, and the invalid-revision fixture now
  initializes a temporary Git repository before testing `rev-parse`.
- The selected-corpus runner
  `compare_selected_repository_corpus` remains unexecuted and is still the
  next acceptance step after the complete package suite is green.
- Workspace Formatting continues to report 7,676 rustfmt diff hunks. Stable,
  Rust 1.100.1 and Clippy jobs from this run were still executing at this
  checkpoint; no result is claimed.

## Selected corpus CI invocation — 2026-12-16

- The complete package suite is green on `33b1e28`: library **276 passed,
  0 failed, 1 ignored**; CLI **50 passed, 0 failed, 1 ignored**; hygiene
  examples **108 passed, 0 failed**; logic **30 passed, 0 failed**.
- The ignored `compare_selected_repository_corpus` test is now invoked as a
  separate step in the existing Doctor CI job on pushes to `main` only.
  Ordinary pull-request CI retains its existing runtime. No new workflow or
  dependency is introduced.
- This corpus run is observation-only: inspect per-file findings, blockers,
  and per-rule parity deltas in its log before accepting D04.3. A successful
  process exit alone does not complete the stage.
- Formatting remains blocked by 7,676 repository-wide rustfmt diffs; no
  mass-formatting was applied. Stable, Rust 1.100.1, and Clippy checks from
  run `49730510090` were still in progress at this checkpoint.

## Selected corpus results and Syn 3 verification — 2026-12-16

- CI run `49731012495` on `fbd0b6a8` completed the dedicated RusToK Doctor job
  successfully under Rust `1.100.1` with `RUSTFLAGS=-Dwarnings`.
  Library tests: **276 passed, 0 failed, 1 ignored**; CLI: **50 passed,
  0 failed, 1 ignored**; hygiene examples: **108 passed, 0 failed**;
  logic: **30 passed, 0 failed**.
- `cargo test --locked -p rustok-doctor` compiles the crate against workspace
  Syn `3.0.10`. The guarded-pattern collector using `syn::Pat::Guard` and
  its regression test are included in this passing build. No remaining Syn 3
  compile incompatibility was observed in the Doctor package.
- The former lockfile drift is resolved and verified by the same
  `--locked` build: the `icu_list` entry in `Cargo.lock` includes its
  `serde` dependency (lock update `aaa5bae8`).
- The observation-only `compare_selected_repository_corpus` run completed
  for all 15 selected files. No file had a parse failure or invalid comparison.
  Across the nine D04 rules (eight validation and one SQL) there were no shared, legacy-only, unassessed, or
  preview-only keys. The SQL migration file had 25 excluded SQL occurrences.
- Coverage is not ready for acceptance: validation preview is incomplete in
  `consumers.rs`, `idempotency.rs`, `migration.rs`,
  `category_presentation.rs`, and `owner_category_sync.rs`; SQL preview is
  incomplete in `migration.rs`. Every one of the nine rules remains blocked
  by the absence of a non-control shared positive. The validation rules also
  remain blocked by five incomplete files; SQL remains blocked by the one
  incomplete migration file. This is not evidence of parity or production
  readiness. No producer switch or production activation is approved.
- D04.2 remains unchecked: the package tests are green, but a separate
  `cargo check -p rustok-doctor`, scoped Doctor Clippy, and the repository
  remediation gate have not been confirmed. Workspace-wide check and Clippy
  failures are not substitutes: the observed failures include an unused
  `TransactionTrait` import in `rustok-channel` and a
  `collapsible_if` lint in `rustok-notifications`, outside this task.
- Workspace Formatting still reports 818 paths, including 27 Doctor paths;
  this is not a scoped Doctor formatting result. Do not mass-format the
  workspace or unrelated modules.
- Next: expose stage-level reasons for validation/SQL incompleteness in the
  observation report, then add representative non-control source files with
  real legacy positives. Review every delta before changing any resource limit,
  approving a rule, or changing the production producer.

## Incompleteness attribution — 2026-12-16

- The internal comparison report now retains stage labels for each incomplete
  validation or SQL observation; the selected-corpus report aggregates them by
  rule. Labels identify the existing failing stage, not a confirmed root cause
  within the solver. Source-map and span failures remain separately visible.
- Existing fail-closed group-level completeness, corpus acceptance blockers,
  resource limits, and production producer selection remain unchanged.
- Regression assertions cover guarded receivers, result lifecycle, replaced
  results, malformed source, unsupported format analysis and format budget
  exhaustion. These changes require a fresh scoped test and corpus run; no
  execution result is claimed here. D04.2 and D04.3 remain open.

## Coverage projection relevance — 2026-12-17

- CI run `50018829566`, Doctor job `154186746942` on `1ca415d`,
  passed the locked package suite (277 library, 50 CLI, 108 hygiene and
  30 logic tests; 465 total, two ignored) and the separate 15-file corpus
  observation. The new-hygiene gate was skipped, not verified.
- All five incomplete validation files reported unresolved condition
  receivers. The migration additionally reported ordered-target and
  lifecycle incompleteness; SQL reported unresolved local-path arguments.
  No solver exhaustion was reported by the two instrumented consumers.
  All nine rules still lack non-control shared positives.
- An unresolved guard used to mark the entire file incomplete even when
  no modeled, structurally eligible sink existed in its execution root.
  The guarded projection now checks dominance and direct-return ownership
  before attributing unresolved guard incompleteness. Unresolved receiver
  sinks, possible pairs, graph errors and solver/discovery failures remain
  conservative. No field identity, alias or value proof is inferred.
- New regression cases cover isolated guards, non-dominating guards, a
  detached return and a direct return with unresolved receiver. The existing
  unresolved guard/unwrap pair remains incomplete. Fresh CI/corpus evidence
  is required before reporting a coverage improvement; D04.2 and D04.3
  remain open. No production switch or budget change is approved.

## Guard exit relevance — 2026-12-17

- CI run `50021079935` on `8607ace`, Doctor job `154194694592`, passed
  the locked package suite: library 279, CLI 50, hygiene 108 and logic 30
  tests passed (467 total; two ignored). The selected 15-file corpus
  observation also completed. The new-hygiene gate was skipped.
- The guarded-validation incomplete-file count fell from five to four after
  the previous change. Remaining validation stages are all
  `guarded-condition-receiver-unresolved` in consumers, idempotency,
  migration and owner-category-sync; SQL still reports one unresolved local
  path in migration. All nine D04 rules remain blocked by no non-control
  shared positive.
- Inspection found that the generic guarded-receiver visitor treated every
  direct Result-return sink as relevant to every Option/Result predicate,
  while the consumer emits inverted-result findings only for `is_ok` and
  `is_err`. The guard contract now carries explicit direct-exit eligibility;
  `is_some`/`is_none` remain eligible for unwrap/expect receiver pairing,
  but cannot create irrelevant direct-return incompleteness.
- Added regression coverage for unresolved field guards followed by direct
  `Err` returns under `is_some` and `is_none`; the existing direct
  `is_err`/return pair remains incomplete. No field identity, type, alias or
  value proof is inferred. Await fresh CI and corpus output before claiming
  further coverage improvement. D04.2 and D04.3 remain open; no production
  producer switch is approved.

## Query budget accounting — 2026-12-17

- CI run `50038573957`, Doctor job `154254492155`, passed on
  `a864edd`: library 279, CLI 50, hygiene 108 and logic 30 tests passed
  (467 total; two ignored). The selected corpus reduced validation
  incompleteness to one file. Only `migration.rs` remains incomplete for
  `ordered-targets` and `result-lifecycle`; SQL retains one
  `completed-call-unresolved-local-path` stage in the same file. The
  new-hygiene gate was skipped.
- Both ordered-target and result-lifecycle projections charged 129 units for
  every CFG node, including nodes on which no rule selector or bounded AST
  peel was called. Their shared query budget is 500,000; this blanket charge
  can exhaust on a large migration file before meaningful pair queries.
- Refined accounting to charge one unit for node traversal and charge the
  bounded 128-unit allowance only when a selector, pattern walk, or selected
  call-expression walk actually runs. Compatible-guard callbacks retain a
  separate bounded allowance. No budget ceiling was raised or analysis path
  skipped. The first regression fixture used too many local declarations and
  hit the separate retained-fact cap; it has been replaced with discarded
  literal statements to isolate query accounting without retained facts.
  Fresh CI and corpus evidence is required to confirm the migration stages
  clear; SQL's unresolved local path remains separate.

## SQL local-origin diagnosis — 2026-12-17

- CI run `50041049120`, Doctor job `154263239994`, passed on
  `3b487b0`: library 280, CLI 50, hygiene 108 and logic 30 tests passed
  (468 total; two ignored). The selected corpus now reports zero validation
  incomplete files. SQL still has one `completed-call-unresolved-local-path`
  stage in `migration.rs`; the new-hygiene gate was skipped.
- The remaining SQL blocker has not been attributed to a specific sink yet.
  Added focused probes for a tuple-destructured static SQL literal and a
  static string-array loop. These distinguish safe literal origins from
  genuinely unresolved dynamic SQL before changing the SQL selector or
  weakening fail-closed behavior.
- The first probe-only CI attempt caught test-harness issues (the preview
  type is intentionally not `Debug`, and the second tuple field is unused);
  assertions now use fixed messages and the unused binding is underscored.
- The tuple-destructuring and named static-array probes passed on CI. A
  minimal `&str` function-parameter probe did not reproduce the incomplete
  stage; the earlier attribution to `postgres_table_lock` was incorrect and
  is withdrawn. The migration also contains direct literal-array loops, so a
  focused probe now isolates that shape. Keep the SQL stage fail-closed until
  the actual source is identified; do not suppress unresolved local paths.
- The named static-array and direct literal-array probes passed in synchronous
  snippets, but the migration uses async calls with `.await?`. The probes now
  mirror that async call shape. A minimal `unreachable!()` match fallback did
  not reproduce the blocker and its probe was removed. The actual unresolved
  path is still unidentified; no suppression or behavior change is justified.

## SQL unresolved-path locations — 2026-12-17

- Added a diagnostic-only source-location channel for unresolved direct SQL
  path operands. It records verified original line numbers alongside the
  existing `completed-call-unresolved-local-path` stage; it does not change
  candidate selection, completeness, budgets, or fail-closed behavior.
- The selected-corpus report now prints the unresolved SQL line numbers so
  the remaining migration blocker can be attributed to its exact call site
  before any semantic or resource-limit change is considered.
- The first diagnostic CI compile exposed two missed internal re-exports and
  the existing validation-preview caller of `visit_completed_calls`. Restored
  that compatibility wrapper and re-exported both visitor variants; SQL alone
  uses the detailed source-span variant.

## Test-only completed-call compatibility — 2026-12-17

- The latest Doctor job on `34621cd` stopped at compile time before tests
  or corpus comparison: the legacy `visit_completed_calls` wrapper and its
  re-exports were unused in the production library build. Its only remaining
  consumer is the `cfg(test)` validation-preview fixture; the production SQL
  path uses `visit_completed_calls_with_unresolved`.
- Restricted the compatibility wrapper and both internal re-exports to
  `cfg(test)`. This preserves the validation fixture while removing an
  unused production API; SQL selection, unresolved-path reporting, budgets
  and fail-closed completeness are unchanged.
- Await the next scoped Doctor CI run before treating the diagnostic corpus
  output as verified.

## SQL module-constant attribution — 2026-12-17

- CI on `eb98e7f` passed the Doctor package tests (284 library, 50 CLI,
  108 hygiene and 30 logic tests; 472 passed, two ignored) and completed the
  selected 15-file corpus observation. Validation has zero incomplete files.
  SQL remains incomplete only in `migration.rs`, with one
  `completed-call-unresolved-local-path` stage and 36 reported source lines.
  The new-hygiene gate was skipped.
- Inspection of all 36 lines found that every operand is a direct reference
  to a file-level `const NAME: &str` initialized by a string literal. These
  are immutable static SQL definitions, not unresolved local variables.
  The current path diagnostic conflates them with unknown/captured operands.
- Added a narrow rule-owned unbound-path proof: only an exact single-segment
  reference to a file-local, attribute-free `const &str` with a direct string
  literal initializer can be treated as known, and only when the root-local
  binding resolver reports `Unbound`. Local shadows still use their local
  data-flow facts; captured or conditional/unknown paths remain incomplete.
  No aliases, imported constants, type inference or runtime values are
  inferred. Added regression coverage for static constants, a dynamic local
  shadow with the same name, a local item shadow, and a captured shadow.
  Local block `const`/`static` declarations and `use` aliases with matching
  names disable the exemption; inline modules and wildcard imports also
  retain fail-closed behavior.
- Expanded-corpus Doctor CI run `50111069312`, job `154507866600`,
  on `273db4a` passed. `P-RAW-SQL-INTERP` produced one shared production
  witness in `oauth_token_service.rs` (anchor byte 56647; sink
  56648..56666; source 56668..56726), with no legacy-only, preview-only,
  unassessed or incomplete evidence. The fixed table-name list makes this a
  semantic false positive, but it is a clean parity witness.
- `P-RUST-IGNORED-VALIDATION-RESULT` produced 37 shared production witnesses:
  12 in `widget_contract.rs` and 25 in `publish_validation.rs`. Both files
  have zero legacy-only/preview-only findings and zero anchor/endpoint deltas.
  The calls are unit-returning accumulator validators, so they are semantic
  false positives that preserve legacy behavior. These 37 distinct witnesses
  exercise multi-match and source-byte-anchor reconciliation.
- The same run found one incomplete production control:
  `translation_target.rs` uses `HashMap::insert(...).is_some()` for duplicate
  detection. Preview reports `guarded-sink-receiver-unresolved`; the file has
  no findings, parse failure or invalid comparison. It is removed from the
  aggregate parity corpus and covered by a dedicated test asserting that
  incompleteness is explicit. The existing malformed-source test continues
  to cover legacy fallback as unassessed.
- The aggregate corpus is now 19 files (18 production sources plus one test
  control). `auth_email_verification.rs` remains as a compound-guard negative
  control. The remaining seven rules have no production-positive witness yet;
  continue targeted search without synthetic substitutions. No producer
  switch or production activation is approved.

## Remaining-rule production discovery — 2026-12-18

- Input main `b837ec1691fac43160357b66cb617fb520d97ae9`. A targeted
  source-text search examined 1,503 Rust source files in the selected
  platform/library/owner scope and 553 utility, worker and UI sources.
  This preliminary search found no explicit legacy-positive candidates for
  the remaining seven rules. It is not an AST scan, a complete repository
  census, or proof that those defects are absent. Existing confirmed
  production witnesses remain one SQL and 37 ignored-validation findings;
  the semantic false-positive classifications in the previous checkpoint
  remain distinct from producer agreement.
- Fixed corpus expanded from 19 to 21 files. Two unchanged production
  sources provide negative controls for propagated validation immediately
  before unit success: `crates/ui/fly/src/rich_text.rs` (line 146,
  `validate_node(document, 0, &mut nodes)?;`) and
  `crates/workers/rustok-sandbox/src/capability/data.rs` (line 91,
  `self.validate_write(call, input)?;`). The targeted test locates the
  original call and following success line, rejects lost-result findings
  from either producer and retains file-level incompleteness in the corpus
  summary. These are not additional positive witnesses.
- The selected-corpus test now also rehearses the full public-record
  handoff per rule, asserts that the complete legacy output is preserved
  and reports key-level versus full-record producer decisions. An
  otherwise eligible key handoff rejected at record level is an explicit
  corpus blocker. The existing production incomplete-analysis control
  additionally checks that explicit test-only approval retains legacy
  ownership for every validation rule and preserves the public findings.
- The separate ignored discovery runner searches a fixed set of tracked
  source roots using the actual legacy observation, not a regular-expression
  approximation. It compares files with legacy D04 candidates and reports
  rule/line counts, original anchors, exclusions, incompleteness and
  per-file deltas. Parse failures and oversized sources are reported
  independently. Discovery results are candidates for manual review,
  not an acceptance corpus, and files without legacy keys are not
  compared by this discovery runner. Run from a Git checkout:

  ```text
  cargo test --locked -p rustok-doctor discover_repository_corpus_candidates -- --ignored --nocapture
  cargo test --locked -p rustok-doctor compare_selected_repository_corpus -- --ignored --nocapture
  ```

- The updated tests and both runners are authored but unexecuted: this
  environment has no Rust toolchain or usable local repository checkout.
  The scoped Cargo checks, Clippy and remediation gate remain outstanding.
  D04.3 remains blocked pending actual additional witnesses, per-rule
  semantic review (including false negatives), and fresh corpus results.
  No changes to production producers, resource bounds, dependencies, CI,
  or Commerce owner files.

## Direct-return polarity relevance — 2026-12-18

- CI run `50227940999`, Doctor job `154910985249` on `de1b979`
  passed the locked package suite (290 library, 50 CLI, 108 hygiene and
  30 logic tests; 478 passed, three ignored). The separate 21-file corpus
  observation passed in 14.43 seconds. The new-hygiene gate was skipped;
  the new ignored discovery test was not executed.
- The corpus retained one SQL and 37 ignored-validation shared production
  findings, with no legacy-only, preview-only or unassessed keys, anchor or
  endpoint differences, multiplicity blockers, or full-record handoff
  rejections. SQL had zero incomplete files (25 excluded migration hits).
  The seven other validation rules still have no shared production witness.
  All eight validation rows remain blocked by one incomplete file:
  `crates/workers/rustok-sandbox/src/capability/data.rs`, stage
  `guarded-condition-receiver-unresolved`. The Fly negative control was
  complete. Both new propagated-validation controls passed their targeted
  tests. This is diagnostic parity evidence, not a defect or cutover verdict.
- The Sandbox source contains two direct `Uuid::parse_str(...).is_err()`
  checks (lines 166 and 278) that correctly return `Err`. The visitor
  previously only distinguished Result from Option predicates before
  requesting receiver identity. It marked correct-polarity returns
  incomplete even though the rule's opposite-status predicate could
  never emit a witness for them.
- The validation selector now supplies the specific direct-return status
  that can form an inversion candidate. The generic guard visitor compares
  the selected status class before attribution for both resolved and
  unresolved receivers. It still requires exact direct-if ownership and
  graph dominance, retains unresolved unwrap/expect pairs and
  opposite-status returns as incomplete, and preserves all solver and
  query failures. The existing diagnostic callback still validates the
  graph outcome and original spans. No types, custom predicate semantics,
  aliases, or safe unwraps are inferred; no resource limit is raised.
- Extended regression coverage for both matching and opposite Result
  polarity, including negated predicates, unresolved field receivers and
  direct call-result receivers. The two real propagated-validation files
  now require complete validation analysis in addition to no lost-result
  findings. Their fresh execution remains pending.
- A further source-text search at `9d091d67` covered 1,014 Rust files
  across 27 additional non-Commerce module roots and three application UI
  roots. It found no explicit candidate for the seven uncovered rules.
  This is not an executed analyzer search or proof of absence; the ignored
  legacy discovery runner now includes these roots so the search can be
  reproduced with the actual analyzers in a checkout.
- Input main: `9d091d67d671427cc1ffbcfb216194b11956bad2`. Scoped
  Cargo, Clippy, the remediation gate and the new corpus run remain
  outstanding for this change (no local Rust toolchain). D04.3 remains
  open; no production approval, producer switch, Commerce or CI change.
