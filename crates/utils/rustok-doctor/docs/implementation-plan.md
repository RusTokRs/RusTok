# Implementation plan for `rustok-doctor`

Status: `in_progress` — data-flow and code-security redesign approved by the
maintainer on 2026-12-15. This is the single living implementation plan.
The [owner contract](README.md) describes shipped behavior; this plan describes
target work and evidence, not functionality that already exists.

## Resume here

- Active phase: **D00 — establish the verified baseline and migration inventory**.
- Next unchecked task: D00.1. Read the current source, inventory existing
  flow-dependent rules and their tests, and record the actual toolchain/check results.
- Starting main: `594220efc52c99271c9812c949a1847aa5bad048`.
- Last completed source slice: `0c9c539` (direct SQL string mutations).
- Implementation of the new common data-flow core and security selection has not
  started. Earlier stabilization changes are integrated, not fully verified here.
- Outstanding evidence: scoped build, tests, Clippy, remediation gate, and measured
  release-mode performance. A connector-only source review is not a passing test.

### Continuation protocol

For every new conversation about continuing Doctor, read root
[AGENTS.md](../../../../AGENTS.md), [docs/index.md](../../../../docs/index.md),
this plan, the local owner contract, the active phase's relevant source and tests,
and the [canonical rule catalog](../../../../docs/standards/logic-hygiene-patterns.md).
Refresh main before work and again before integrating. Work on the first
unchecked dependency-ready task; do not restart completed phases or invent
parallel plans. Use the graph tools when available and manual source/reference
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

Build a compact, shared, intraprocedural analysis core inside Doctor, and a
first-class code-security rule category and scan mode. A substantial rewrite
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

## Ordered work breakdown

### D00 — Verified baseline and migration inventory

- [ ] D00.1 — Run or record blockers for the scoped verification commands below.
  Reconcile existing failures, including recent regression fixtures, before
  attributing changes to the redesign. Capture source revision and environment.
- [ ] D00.2 — Inventory every rule that models binding identity, uses, writes,
  reachability, guard, async/loop/transaction state or taint. Record its current
  evidence, unsupported syntax, canonical ID, owning code, fixtures, and planned
  migration phase here or in a compact table in this plan. Inventory independent
  lexical rules separately; do not migrate syntax-only rules unnecessarily.
- [ ] D00.3 — Capture deterministic JSON/CSV/Markdown/annotations/patch and
  baseline/strict parity fixtures, including CLI/xtask paths, staged manifests,
  incomplete AST, and positive/negative owner exemptions. Capture a representative
  repository report without exposing secrets. Run the benchmark and record
  elapsed time, peak RSS, worker count, build profile, input and machine.
- [ ] D00.4 — Specify the core's supported subset, unknown/incomplete semantics,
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

### D03 — Shared data-flow facts and transfer engine

- [ ] D03.1 — Implement def-use/use-def links and reaching definitions over
  BindingId, including multiple possible definitions after joins.
- [ ] D03.2 — Implement a small fact lattice with explicit unknown, known and
  possible states, distinguishing may from must. Join only reachable paths;
  a proof of validation/authorization must survive every relevant predecessor.
- [ ] D03.3 — Add conservative constant propagation (literal values only,
  bounded simple operations when justified), direct local alias propagation
  and binding invalidation on replacement, compound assignment, mutation,
  mutable borrow, escaping aliases, unknown calls and scope exits.
- [ ] D03.4 — Implement bounded deterministic worklist/fixpoint over loops,
  with explicit node/edge/iteration/fact limits, convergence and conservative
  fallback. Never present exhausted analysis as proof of absence of defects.
- [ ] D03.5 — Retain bounded source-to-use evidence (definition, transfer,
  guard, invalidation and sink) only as needed by rules. Do not copy source
  strings per node or enumerate all execution paths.
- [ ] D03.6 — Test lattice joins, worklist order independence, loops, kills,
  conflicting facts, unsupported effects, branch-local writes and exhaustion.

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
- [ ] D04.4 — Remove superseded SQL maps/duplicated sequence helpers only
  after migration parity and scoped verification, retaining unsupported/parse
  fallback coverage and documenting its limits.

Exit: two production consumers use the shared engine end-to-end; regression
checks pass and no permanent parallel analysis path exists for the same facts.

### D05 — Migrate remaining flow-dependent analyses

- [ ] D05.1 — Authorization, fail-open, tenant identity/isolation, filtered
  query use and bounded owner facts: check final targets and all relevant
  paths, preserve independent defense-in-depth and explicit owner policy.
- [ ] D05.2 — Transaction lifetime/finalization, outbox, event and cache
  ordering, retries, state transitions and mutation/result propagation:
  distinguish deferred execution and changed identities; do not claim actual
  transaction atomicity or external side effects from syntax.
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
- [ ] D07.9 — Supply chain: classify existing dependency checks and establish
  optional offline/imported evidence contract for RustSec/cargo-audit,
  cargo-geiger, compiler diagnostics and Miri where appropriate. These are
  distinct tools with distinct coverage; never treat unsafe count, advisory
  absence or a passing Miri execution as universal safety proof. Do not run
  external tools implicitly, execute untrusted code or require a network/build
  for the native scanner.
- [ ] D07.10 — Reconcile every security family against canonical catalog and
  document native, compiler/external, owner-review and not-yet-covered cases.

Exit: security inventory has explicit dispositions, supported rules and
verified tests; uncovered semantics remain visible, not falsely marked safe.

### D08 — Bounded local taint analysis and security evidence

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

- [ ] D09.1 — Audit actual call sites for repeated AST walks, quadratic suffix
  scans, duplicate source/graph buffers, excessive fact clones, pathological
  regular expressions, unbounded recursion and resource exhaustion. Fix
  concrete defects; preserve precision when removing redundant work.
- [ ] D09.2 — Measure synthetic and real-repository release workloads against
  D00 with the same inputs, build profile and machine. Record one/two/four
  workers (and meaningful additional counts), throughput, wall time and peak
  RSS. Agree evidence-based budget before making it a regression threshold.
- [ ] D09.3 — Add stress fixtures for large functions, deeply nested/malformed
  source, dense CFGs, loops and branching, Unicode, generated/vendor exclusions,
  mixed feature cfg, and many findings. Check bounded failure/unknown handling
  and no panics on supported inputs.
- [ ] D09.4 — Re-run CLI/library/xtask parity, all report and baseline formats,
  security-only and inclusive hygiene results, all Git selectors and
  deterministic output across worker counts. Review report redaction and
  input/output safety. Verify optional compiler/external evidence semantics.
- [ ] D09.5 — Run scoped verification, catalog coverage and remediation gate.
  Resolve all known in-scope defects, record actual verification gaps rather
  than mark complete. Update local README and owner contract to match code,
  archive/remove obsolete implementation paths, and document remaining limits.

Exit: all required checks executed successfully, benchmark results recorded,
no known unresolved in-scope defects, all inventory entries accounted for, and
the maintainer can make a production-readiness decision based on evidence.
Do not keep adding rules indefinitely after the agreed scope is complete.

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

| Scope | Status | Evidence / next action |
| --- | --- | --- |
| Existing Doctor stabilization | Integrated, verification pending | Source history includes `b3c5cfa`, `ac83c88`, `23bdb2e`, `f8c40e6`, `0c659e2`, `1b08edb`, `3c80763`, `0c9c539`. Review current main, not historical snapshots. |
| D00 baseline | Not verified | Obtain scoped build/test/Clippy/gate and benchmark output; inventory consumers. |
| D01–D09 redesign | Not started | Follow ordered tasks above and update this checkpoint as slices land. |

No compiled/test/benchmark evidence was obtained while authoring this plan.
The GitHub connector permits source and diff review but the project toolchain
and checkout are unavailable in that execution context. Do not close pending
verification until actual execution or maintainer-provided results exist.
