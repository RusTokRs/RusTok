# AGENTS

This file is the canonical contributor and AI-agent governance contract for the RusToK repository.
It defines how changes are discovered, designed, implemented, verified, documented, and integrated.

The keywords MUST, MUST NOT, SHOULD, SHOULD NOT, and MAY are normative.
A repository-local rule may be stricter than this file but may not weaken it unless an accepted architecture decision explicitly changes the platform contract.
Current code, canonical documentation, and accepted ADRs define existing contracts; their authority does not establish that their design is optimal. Demonstrably flawed decisions MUST be corrected through the owning contract and ADR governance, not perpetuated merely because they are documented.

Do not create numbered, suffixed, legacy, or parallel variants of this governance file.
Update this canonical AGENTS.md in place.

## 1. Authority and source-of-truth hierarchy

RusToK distinguishes current implementation truth from accepted target architecture.

1. Current executable truth is the code, schema, manifests, and runtime wiring that actually exist.
2. Accepted target architecture is defined by active ADRs in DECISIONS/ and by canonical architecture documents linked from docs/index.md.
3. Component-local README.md and docs/ describe the live owner contract and must be synchronized with code.
4. An implementation plan describes sequencing, evidence, and remaining work. It MUST NOT silently redefine architecture.
5. Tests, fixtures, generated artifacts, comments, examples, and historical evidence are never authoritative over the canonical owner contract.

When sources disagree:
- do not choose the most convenient source;
- identify whether the discrepancy is current-runtime drift or unfinished accepted architecture;
- update the stale source in the same change when it is in scope;
- do not use stale documentation or stale code as justification for preserving an obsolete design.

Every important concept MUST have exactly one canonical owner and one canonical source of truth.
Other representations must be explicitly modeled as projections, adapters, overlays, caches, indexes, transport DTOs, or derived state.

An agent MUST NOT invent an exception to a platform rule.
If two mandatory rules genuinely conflict, surface the conflict and resolve it through the owning contract or an ADR rather than bypassing either rule.

## 2. Required start protocol

Full-stack (§2.1), cross-cutting (§2.1.1), architecture/documentation (§2.1.2), and GitNexus deep graph (§2.1.3) audit execution protocols are conditional. They apply only when the user explicitly requests execution or continuation of the corresponding audit plan, including its canonical trigger. Reading this file, requesting an ideal implementation, or performing ordinary development does not activate an audit protocol.

For ordinary features, bug fixes, and targeted refactoring, agents MUST NOT start or advance audit ledger phases, read audit-only ledgers or exhaustive audit runbooks solely because they are referenced here, or silently expand the task into an unrelated full-crate audit. The general start protocol below, all repository-wide engineering rules, root-cause investigation, affected-boundary completeness, and cross-client parity remain mandatory. Only audit-specific exhaustive *whole-crate* inspection, zero-known-defect remediation across unrelated crate functionality, and phase-completion requirements are conditional.

### 2.1 Full-Stack Audit Execution Contract

The canonical trigger for the repository-wide deep audit is the single instruction:

`реализуй план аудита`

When that instruction is given, the contributor or AI agent MUST:

1. Read this `AGENTS.md`, `docs/index.md`, `docs/CONTINUOUS_CODE_REVIEW.md`, and the active section of `docs/standards/continuous-review-ledger.md`. The ledger is the single living audit-progress record for sequential full-stack passes; do not create parallel audit plans.
2. Record the current `main` commit SHA before starting the next phase and refresh `main` again immediately before integration.
3. Execute audit phases strictly in ledger order unless an explicit dependency or an active ADR requires a different order. Do not skip a phase because a component was previously marked complete in an older review round.
4. **Exhaustive Crate Inspection (No Surface Skimming):** Read and analyze the **entire** in-scope crate/package end-to-end across all source files in `src/`, not merely 1-2 files flagged by an automated scanner. An agent MUST NOT fix a couple of superficial warnings and move on while leaving the rest of the crate uninspected.
5. **Mandatory Behavioral & Logical Verification:** Logic is not merely high-level business flows; logic MUST be verified in **every** module and library. For every component, systematically verify the 6 Universal Logic Dimensions:
   - *Preconditions & Bounds:* extreme values (0, negative, empty strings/slices, overflows, bounds checks, temporal skew).
   - *Branch Completeness & Anti-Swallowing:* no silent suppression (`let _ =`, dummy `Ok(())`/`None` masks); every failure path must propagate typed domain errors.
   - *State Transition Integrity:* validate lifecycle graphs; ensure no entity/task can transition to an invalid state or become permanently stranded in `processing`/`pending` upon mid-chain failure.
   - *Side-Effect Completeness:* atomic coupling of data mutations with cache invalidation, outbox events, balance/counter adjustments, and resource cleanup.
   - *Calculation & Algorithmic Correctness:* precision in money/currency math, pagination cursor logic (off-by-one `<` vs `<=`), cycle detection in graphs/trees.
   - *Order of Operations & Concurrency:* eliminate check-then-act (TOCTOU) races between condition verification and state mutation.
6. **Dual-Implementation UI & API Parity (Leptos ↔ Next.js):** When an in-scope domain module provides user or administration interfaces, the audit MUST verify BOTH Leptos (`crates/modules/<module>/admin`, `crates/modules/<module>/storefront`) and Next.js (`apps/next-admin/packages/<module>`, `apps/next-frontend/packages/<module>`) surfaces. An agent MUST NOT audit one frontend and leave the other desynchronized. Both implementations MUST maintain:
   - *Route & Page Parity:* Root module endpoints (e.g. `/dashboard/<module>` and `/[locale]/<module>`) must never 404 or be missing.
   - *Capability & Workspace Parity:* Moderation workspaces, status filters, taxonomy sidebars, thread previews, and action buttons present in one client must be implemented with equivalent capability in the other.
   - *API & GraphQL Hygiene:* GraphQL documents, variable types, and field selections must strictly match the backend schema without divergence, non-existent fields, or invalid variable requirements.
7. **Exhaustive Remediation to Zero Defects ("Косяков нет — теперь иду дальше"):** Remediate ALL discovered defects (logical, transactional, architectural, anti-slop, error handling, edge cases) within the crate in the same change set. An agent MUST NOT advance to the next ledger component while known defects or unverified files remain in the current crate.
8. Work on a dedicated phase branch created from the refreshed `main` (or directly on `main` when explicitly configured for single-agent direct repository management). When working via branches, commit the audit result and implementation cleanly on that branch, prepare the PR/integration evidence for the maintainer, and integrate to `main` before beginning the next phase. Never rewrite another agent's branch or force-update shared history.
9. Scoped verification vs full test suites: The AI agent MUST run local, scoped checks for the affected crate/package (e.g. `cargo check -p <crate>`, `cargo test -p <crate>`, linters, and type checks) to verify correctness and ensure changes compile and pass local invariants. When a non-trivial logical branch lacks a test, add a focused unit test to lock in the verified behavior. The AI agent MUST NOT run full workspace test suites or long-running E2E integration suites unless explicitly requested; those remain with the maintainer and CI. The agent must never claim runtime/test evidence it did not obtain.
10. Mark the phase complete in the canonical ledger only after all files are verified, all defects in the crate are resolved, and the commit has been integrated into `main`; record the specific verified logic chains and outstanding maintainer verification explicitly.
11. When an issue changes an architectural contract rather than merely implementing an existing one, stop implementation at the boundary and add/update the owning ADR before continuing.

### 2.1.1 Cross-Cutting Architectural Audit Contract (CCAR)

The canonical trigger for the horizontal, cross-cutting architectural audit across system-wide capabilities (Fluid Backend Architecture [FBA], Fluid Frontend Architecture [FFA], RBAC, caching, transactional outbox, API transports, multi-tenancy, database integrity, workers, observability, settings, and i18n) using CodeGraph is:

`реализуй план кроссфункционала`
*(or `реализуй план сквозного аудита` / `execute cross-cutting audit plan`)*

When that instruction is given, the contributor or AI agent MUST:
1. Verify that CodeGraph is available (`codegraph_explore` MCP tool or CLI). This horizontal cross-cutting audit is strictly reserved for CodeGraph-enabled environments; in environments without CodeGraph, the agent MUST NOT attempt CCAR and must instead fall back to the sequential full-stack audit (§2.1).
2. Read `docs/standards/cross-cutting-review-ledger.md`, the canonical living ledger for cross-cutting audits.
3. Identify the active cross-cutting phase (`CC-XX`) and its CodeGraph query targets.
4. Use `codegraph_explore` (or CodeGraph CLI) to trace blast radius and call flow across all modules and boundaries.
5. Follow the same atomic remediation, scoped verification, and ledger recording protocols as §2.1.

### 2.1.2 Architecture, Documentation & ADR Governance Audit Contract (DAR)

The canonical trigger for the deep audit, reconciliation, and hygiene of documentation, architecture maps, and ADRs is:

`реализуй план аудита документации`
*(or `реализуй план актуализации adr` / `execute documentation audit plan`)*

When that instruction is given, the contributor or AI agent MUST:
1. Read `docs/standards/docs-governance-ledger.md`, the canonical living ledger for architecture and documentation governance.
2. Identify the active phase (`DAR-XX`) and its target documentation scope.
3. **Deep Architectural Understanding (No Dogma, No Slop):** Contributors and agents MUST understand the domain semantics and actual executable code before editing documentation. An agent MUST NOT blindly enforce or copy obsolete rules, generate machine-stub filler, or preserve demonstrably flawed decisions merely because they were documented. Flawed or outdated decisions MUST be corrected or superseded under §11.
4. **Reconcile with Code Reality:** Verify documented types, ports, database tables, and configuration against the current code (`crates/`, `apps/`, and schemas).
5. **Consolidate and De-slop:** Consolidate redundant, fragmented, or machine-generated placeholder documents into high-signal specifications; archive or delete finished ephemeral implementation plans.
6. **Scoped Verification:** Run `npm run verify:docs`, `npm run verify:adrs`, `npm run verify:manifest`, and relevant scoped crate checks. Ensure zero documentation errors or broken links.
7. Mark the phase complete in `docs/standards/docs-governance-ledger.md` and record verified changes.

### 2.1.3 GitNexus Deep Graph Audit Contract (GDAC)

The canonical trigger for the exhaustive knowledge-graph audit across all 245 packages and 18 analysis vectors using GitNexus is:

`реализуй план gitnexus`
*(or `реализуй план аудита gitnexus` / `execute gitnexus audit plan`)*

When that instruction is given, the contributor or AI agent MUST:
1. Read this `AGENTS.md`, `docs/index.md`, `docs/standards/gitnexus-capabilities-reference.md`, and the active section of `docs/standards/gitnexus-deep-audit-plan.md`. The plan/ledger is the single living audit-progress record for GitNexus-driven passes; do not create parallel audit plans.
2. Identify the active cycle (`Cycle N`) and the next pending crate/component in `docs/standards/gitnexus-deep-audit-plan.md`.
3. Verify the target component across all 18 GitNexus analysis vectors (topology, database sovereignty, cohesion, processes, dead/WIP code, encapsulation, UI parity, shape drift, CDG guards, data flows, taint security, outbox events, impact, temporal coupling, agent tools, trait completeness, middleware wrappers, cross-repo contracts).
4. **Preserve Good WIP Logic (No Blind Deletions):** Follow the Decision Trees in §1 of the plan. Distinguish valuable unfinished or unwired features from obsolete legacy code. Wire up incomplete features into routes/processes; cover extension points with tests; delete only verified legacy dead code.
5. Remediate ALL discovered defects within the in-scope crate in the same change set ("Косяков нет — теперь иду дальше").
6. Run scoped checks: `cargo check -p <crate>`, `cargo test -p <crate>`, `node .gitnexus/run.cjs detect-changes --scope all --repo .`.
7. Mark all 18 vector checkboxes complete (`[x]`) for the component in the audit matrix and record verified logic chains.
8. **Perpetual Infinite Cycle Protocol ("Все стёрли — и всё заново"):** When all 245 packages in the cycle reach 100% completion:
   - Record the cycle completion summary (date, commit SHA, resolved defects).
   - Increment the active cycle: `Cycle N+1 (Fresh Pass from Scratch)`.
   - Reset all matrix checkboxes back to `[ ]` across all 245 packages so that agents do not skip previously audited code on future passes.
   - Run `node .gitnexus/run.cjs analyze --pdg --force` to refresh the graph for the fresh cycle.
   - Immediately begin auditing from the first pending component of the new cycle.


Before changing repository content, contributors and agents MUST:

1. Read docs/index.md, the canonical documentation map.
2. Read the relevant component README.md and local docs/README.md or implementation plan.
3. Before creating or renaming modules, crates, packages, folders, files, public types, query keys, config keys, or documentation, follow the Naming Contract in docs/standards/coding.md.
4. For new modules or major module refactors, read docs/modules/module-authoring.md before changing code.
5. Before frontend or client-application changes, read that application's `AI_AGENT_RULES.md` when present and the relevant module UI/client documentation.
6. Resolve ownership through docs/modules/registry.md and local component documentation.
7. Inspect active ADRs that govern the affected boundary before proposing a competing model.
8. Capture the current main commit SHA before starting work.
9. Identify the affected change surface before implementation.
10. For explicitly activated full-stack audit work, follow `docs/CONTINUOUS_CODE_REVIEW.md` and update `docs/standards/continuous-review-ledger.md`. Ordinary scoped quality improvements MUST follow the applicable engineering and verification rules without activating or advancing an audit ledger.
11. Consult `docs/standards/logic-hygiene-patterns.md` for known domain patterns, anti-patterns ("косяки"), and remediation techniques before implementing or refactoring.

The minimum change-surface review for a non-trivial change is:
- canonical owner and source of truth;
- domain model and invariants;
- persistence and migrations;
- all writers and mutation paths;
- all readers and projections;
- events, outbox, workers, caches, indexes, and search;
- public and internal transports;
- tenant, channel, locale, auth, policy, and trace context;
- UI and operator surfaces;
- fixtures, seeds, tests, scripts, generated/reference artifacts;
- current documentation and ADR impact.

Before implementing helpers, formatters, validators, data transformers, UI components, or new dependencies, inspect the target manifest and the workspace-level dependency catalog first (`Cargo.toml`, `package.json`, `pubspec.yaml`, or equivalent). Reuse an existing canonical internal library or already-approved dependency when it owns the required semantics; do not reinvent a local helper or add a redundant dependency merely because it is convenient.

Do not patch the first visible caller until the owning contract and affected surfaces are understood.

### 2.2 Optional codebase intelligence tooling (CodeGraph and GitNexus)

For ordinary codebase exploration, call tracing, and impact analysis, contributors and agents SHOULD prefer CodeGraph (`codegraph_explore` or the `codegraph` CLI). GitNexus (MCP or CLI) can cover the same workflow with its own graph. A tool is usable when its index covers the relevant checkout and can answer the required query. If either tool is unavailable, its index is missing or stale for the affected scope, or the required query fails, contributors and agents MUST use the other tool when it can cover the check. One usable tool is sufficient for the shared workflow.

Before editing shared symbols, inspect their callers and dependencies with the selected tool. Before committing, review the full diff and assess the impact of the changed files and symbols. With GitNexus, use `impact` and `detect_changes`. With CodeGraph, use `impact` or `callers` on the affected symbols and use the diff to identify the scope of the review. When neither graph covers a required check, continue through source, reference, dependency, and diff inspection. Record gaps in coverage and any unresolved impact. Installing a tool or rebuilding a failed index is optional for ordinary work.

The specialized audit protocols in §2.1.1 and §2.1.3 retain their own evidence requirements. The fallback tools may help investigate a finding, but evidence such as GitNexus PDG results must come from the capability required by the audit. Verify cross-service and event chains against their transport or registration code when the graph leaves a gap. This section governs all tool-specific instructions and skills for ordinary work, including generated GitNexus instructions in `AGENTS.md` and `CLAUDE.md`.

## 3. Multi-agent and Git concurrency protocol

RusToK is edited concurrently by multiple agents and contributors.
Stale-branch assumptions are therefore a correctness risk.

- For ordinary fixes, use the current working branch unless the user requests a different branch or base.
- Record the base SHA used for the task.
- Before opening or updating a PR after substantial work, refresh `main` and compare the recorded base with `main`.
- Before merge, refresh `main` again and inspect changes that landed after the recorded base.
- If concurrent changes touch the same owner, schema, migration chain, public contract, event contract, generated surface, or files in the task boundary, re-read and reconcile them before proceeding.
- If concurrent changes are independent and do not change the affected contract, do not create meaningless churn merely to make every file identical to the latest main.
- Never resurrect an older branch model after `main` has established a newer canonical contract.
- Never force-update shared branches or rewrite another contributor's published history.
- Merge conflict resolution must preserve the current canonical architecture, not mechanically preserve both sides.

A PR description SHOULD record the relevant base SHA when concurrent platform work is active.

### 3.1 Parallel agent execution for complex work

For non-trivial repository work, contributors and AI agents SHOULD use the strongest available parallel execution model when the tooling supports it. Parallelism is a quality mechanism for broader independent review, not a substitute for ownership, sequencing, or verification.

When parallel execution is used:

1. A lead agent MUST establish the task boundary, canonical owner, base `main` SHA, applicable ledger phase, and the write/integration boundary before delegating work.
2. Independent agents SHOULD be assigned orthogonal review dimensions where practical, such as domain/architecture invariants, persistence and migrations, concurrency/idempotency, tenant/auth/policy boundaries, public transports, UI/operator surfaces, tests/tooling, and documentation. Avoid assigning the same investigative scope to multiple agents unless deliberate independent review is desired.
3. Read-only investigation and evidence gathering SHOULD run concurrently whenever the work items do not depend on one another. Each agent MUST return concrete findings, affected paths, evidence, and explicit uncertainty rather than a generic "looks good" conclusion.
4. Code-writing agents MUST use dedicated branches. Two agents MUST NOT concurrently modify the same branch, and overlapping writes to the same file MUST be serialized through one designated owner/integrator.
5. Agents MUST NOT start a later ledger phase merely because a parallel subtask finished early. Parallel tasks remain inside the same phase until the lead agent reconciles their findings and the phase is integrated according to the normal PR/main sequence.
6. Before integration, the lead agent MUST reconcile all parallel findings against the refreshed `main`, re-read the combined affected change surface, resolve contradictions, remove duplicate or superseded implementations, and run the required scoped verification for the resulting change.
7. Stronger parallel agents MAY be used for architecture synthesis, adversarial review, and high-risk correctness analysis; narrower agents MAY be used for focused static checks and evidence collection. Agent specialization MUST NOT weaken the repository governance contract or verification requirements.
8. Parallel execution MUST increase coverage or reduce independent validation blind spots. It MUST NOT be used to split one ownership decision across multiple conflicting implementations, bypass the canonical owner, avoid a required ADR, or create untracked follow-up work.

The final integrated change is owned by the lead agent/contributor, regardless of which parallel agent discovered or implemented an individual part.

## 4. Ideal platform implementation standard

Design and implement the ideal solution for the task as part of a long-lived, production-grade platform.
Before implementing, reason through the intended behavior, the invariants that must hold, and what can go wrong across the affected boundary.
An ideal implementation is complete, correct, and maintainable.
Among designs that fully satisfy current requirements and preserve applicable invariants and accepted contracts, choose the simplest.
Justify each new layer, abstraction, or infrastructure component by identifying the current requirement a simpler design cannot meet.

MUST:
- understand the intended behavior and its invariants, trace how the affected paths work, and fix the root causes;
- thoroughly inspect the complete affected functional and architectural boundary and resolve every known defect or inconsistency within it before declaring the change complete. Follow the additional whole-crate inspection and remediation requirements in §2.1 for an explicitly activated full-stack audit;
- systematically verify the 6 Universal Logic Dimensions (preconditions & bounds, branch completeness & anti-swallowing, state transitions, side-effect completeness, algorithmic/calculation precision, order/concurrency) throughout the affected boundary, and throughout every in-scope component during an activated full-stack audit;
- preserve clear ownership and dependency direction;
- keep code, schema, callers, transports, tests, configuration, generated artifacts, and documentation consistent;
- implement required runtime wiring, not only source markers;
- verify observable behavior through normal entry points at the appropriate boundary, including applicable success, failure, and edge cases;
- run strictly crate-scoped verification: use `cargo check -p <crate>` or `cargo test -p <crate> --lib` targeted to the specific affected crate rather than workspace-wide builds.

MUST NOT:
- skim only surface files or scanner-reported warnings while leaving affected logic, callers, and contracts uninspected or broken ("верхоглядство"); during an activated full-stack audit, leaving any in-scope source files uninspected is also prohibited;
- advance an active audit ledger to another component while known defects or unverified source files remain in the audited crate;
- prioritize cosmetic/syntactic refactoring over behavioral and logical correctness;
- suppress errors silently via `let _ = ...` or fake `Ok(())` defaults that hide broken execution chains;
- introduce hidden coupling, special-case branches, fragile workarounds, or knowingly duplicated sources of truth;
- create speculative infrastructure, registries, providers, feature flags, abstractions, or config keys without a current canonical consumer or requirement;
- run workspace-wide compilation (bare `cargo check`, `cargo build`, `cargo test`, `cargo clippy`, or `--workspace`/`--all`) without explicit user instruction;
- compile `apps/server` (`-p rustok-server`) when working on an isolated domain module, as server default features pull all 40+ modules.

Prefer designs in which invalid states are unrepresentable through Rust types, database constraints, or both.

### Proactive engineering and architectural self-correction

Existing code, documentation, and ADRs describe prior implementations and decisions; they are not proof that those choices are optimal. Agents MUST critically evaluate relevant patterns and decisions rather than blindly copy a flawed, unnecessarily complex, or inferior design.

When a materially better approach is justified by concrete improvements in correctness, simplicity, maintainability, performance, or extensibility, agents MUST implement it within the assigned change boundary and synchronize affected code, tests, documentation, and architectural contracts. This includes correcting demonstrably flawed ADRs under §11; accepted decisions are subject to improvement, not unquestioning preservation.

Agents MUST explain the engineering rationale and material tradeoffs. If an improvement materially expands beyond the assigned boundary, agents MUST proactively propose it with its impact and verification needs rather than silently launch unrelated work. Speculative abstractions, stylistic preferences, and task-scope arguments MUST NOT justify churn or an incomplete implementation.

### Continuous discovery and cataloging of patterns and anti-patterns

Contributors and AI agents MUST NOT merely fix discovered architectural defects, crooked patterns ("косяки"), and AI slop locally, but MUST actively capture recurring findings in the platform standards.

When an agent identifies a recurring flawed pattern, anti-pattern, or a clean reusable remediation pattern across domain modules:
1. Cross-check whether the pattern is already cataloged in [`docs/standards/logic-hygiene-patterns.md`](docs/standards/logic-hygiene-patterns.md).
2. If it is a new or recurring defect (such as hidden TOCTOU races, N+1 transactional loops, panicking in production paths, database/code state desync, unvalidated DTO boundaries, or macro text-injection), the agent MUST update [`docs/standards/logic-hygiene-patterns.md`](docs/standards/logic-hygiene-patterns.md) in the same change set, adding:
   - A standardized pattern ID (`P-XXXX`), category, and affected logic dimension.
   - A concise description of the root cause and concrete failure mode ("косяк / антипаттерн").
   - The canonical correct implementation ("эталонное решение") with code snippets.
   - Fast detection command (`grep` / AST check).
3. Grounding in empirical reality: additions to the pattern catalog MUST reflect concrete empirical evidence from actual codebase inspections or remediation passes, not hypothetical abstractions.

## 5. Ownership, boundaries, and dependency direction

### Contract-first development

RusToK follows a [Contract-First, Embedded-First, Distributed-Capable Fluid Architecture](DECISIONS/2026-12-13-contract-first-fluid-architecture.md).
For changes to a real cross-owner boundary, contributors MUST:

1. Identify the operation, canonical owner, actual consumer and existing
   extension point. Define the supported inputs, results, errors, authority,
   consistency, failure and compatibility rules and observable tests before
   changing the implementation. Keep owner-local work simple.
2. Separate the public contract from its implementation, transport, trust
   and deployment profile. Use the same published path for built-in and
   independent providers in the same scope. Public means available to the
   declared audience. Enforce current authorization for every operation.
3. Reuse [existing registration and composition](docs/modules/module-authoring.md#select-an-extension-profile).
   A new participant in a supported extension point MUST NOT require a
   supplier-specific branch in shared code or handwritten Distribution wiring.
   Reviewed selection, generated native composition and rebuilds are valid.
   If the point lacks an operation, record the gap and change the owning
   contract first. Never turn a guest declaration into an ambient grant.
4. Verify preset intent, the running build and actual binding, deployment
   readiness, tenant enablement, settings and caller authority separately.
   Classify [dependencies by operation](docs/architecture/overview.md#optional-capabilities-by-operation)
   before adding a lifecycle edge. Use an optional binding for a pair with
   no independent responsibility. Test absence, revocation, incompatibility,
   failure and safe recovery. For tenant-scoped withdrawal, verify that
   unrelated operations and a second authorized tenant keep working. Test
   module grant withdrawal at the platform integration boundary and each
   domain owner's data isolation at its own boundary.
5. Record the [evidence for each claimed profile](docs/backend/module-backend-verification.md#external-contract-evidence)
   in the owner docs. A static `boundary_ready` rating alone cannot establish
   execution. The [unified plan](docs/research/fluid-backend-architecture-unified-plan.md#contract-first-delivery)
   coordinates migration. Ordinary changes do not activate a platform audit.

### Ownership and dependencies

Ownership is semantic, not merely directory-based.

- Platform foundation: crates/libs/*, apps/server composition, and shared infrastructure.
- Domain modules: crates/modules/*.
- Frontends: apps/admin, apps/storefront, apps/next-admin, apps/next-frontend.
- Operational tooling: scripts/, deployment/configuration files, observability tooling.
- Detailed ownership is defined in docs/modules/registry.md and component-local docs.

Rules:
- apps/server is a host and composition root, not a domain-logic dumping ground.
- A consumer MUST NOT read another module's private tables, repositories, entities, or implementation-only types merely because direct access is convenient.
- Cross-module behavior MUST use an owner-defined contract: port, event, provider seam, public transport contract, or another documented boundary.
- Shared libraries MUST have a clear owner, stable responsibility, and dependency direction.
- Common platform kernel primitives (e.g. money/currency types, temporal utilities, pagination structures, canonical tenant context, and base error traits) MUST reside in canonical platform foundation libraries (`crates/libs/*`) without cross-module duplication.
- Domain-specific business logic and entities MUST NOT be moved into shared crates (`rustok-core`, `rustok-api`, etc.) merely because multiple consumers need to read them; module boundaries remain sovereign.
- Host applications compose owner-owned entrypoints; they do not absorb module-owned business rules.
- Native domain and capability owners MUST target embedded and independent execution through owner ports and events. Deployment selects the actual topology. New and converted owners use the same [FBA layout](docs/backend/module-backend-implementation.md#remote-fba-module-layout): one module identity, published contracts and optional gRPC adapters in the nested `<owner-package>-ports` package, implementation and feature-gated `src/bin/service.rs` in the root owner. Runtime crates depend on contracts. Existing foreign runtime dependencies, shared transaction seams and former transport packages are migration work.
- Schema and policy definitions belong to the owner that defines them. The owner of a domain aggregate owns its attached values and atomic writes. Extensions read or mutate a donor through the donor's ports. See the [storage and transactions contract](docs/backend/module-backend-architecture.md#storage-and-transactions).
- Cross-crate dependencies and imports MUST comply with `scripts/architecture_rules.toml`. When a change touches crate/layer boundaries, run `python scripts/architecture_dependency_guard.py` or the current canonical replacement documented by the verification runbook.
- New native modules and major native-module source refactors MUST follow the canonical physical layout in `docs/backend/module-backend-implementation.md`. `rustok-blog` is the initial strict reference; enrolled reference modules MUST pass `npm run verify:module-source-layout`. Do not treat historical per-module layout as an alternate convention.

### Choosing owner-local operations and justified infrastructure

The default is the simplest operation that preserves the owner contract. Do not copy
the transaction, event, queue, indexing or projection machinery of Orders, Payments,
Accounting or Inventory into ordinary content and collaboration features unless
the same durability, audit, concurrency or regulatory requirement actually exists.
This policy is normative; see the accepted [Owner-Local Operations and Justified Derived Infrastructure ADR](DECISIONS/2026-12-04-owner-local-operations-and-justified-derived-infrastructure.md) for its rationale and cutover constraints.

| Requirement | Canonical mechanism | Do not substitute |
| --- | --- | --- |
| Read or mutate state owned by this module | Owner query/service and one database transaction where needed | An event round-trip, a local outbox, or a read-side projection |
| Read another module's state | Its typed owner port, with explicit tenant/policy/context | SQL against its private tables or waiting for an event projection |
| Command another owner and require an immediate result | The owner's request/response port contract | Fire-and-forget event followed by polling |
| Durable asynchronous effect for a named external consumer | A typed event through the host-selected transactional Events writer, committed with the owner mutation | Best-effort callback, synchronous side-effect chain, or a second queue |
| Repeated expensive read with a proven latency/throughput need | One owner-owned, rebuildable projection with explicit freshness and reconciliation | A projection added merely to avoid writing a straightforward owner query |
| Relational lookup/sort/pagination | An evidence-backed database index for the exact query shape | One index per column, foreign key, filter or sort field by habit |
| Ranked discovery | Search with owner publication, channel and audience checks | Ad-hoc search tables or raw trusted ports exposed to a storefront |
| Structured cross-owner selection | A typed operation with one admitted Query Graph plan in Index | Mandatory copies, a second public query language or access to private tables |

#### Events admission and delivery ownership

An event is justified only when all of the following are true:

1. There is at least one named, current consumer outside the producer's owner boundary.
2. The consumer needs a committed domain fact asynchronously, independently of the
   producer request, with durable retry/replay or independent deployment semantics.
3. The fact cannot be more simply and correctly obtained through an owner read port
   at the time it is needed.
4. The event has a stable typed contract, tenant/target identity, explicit version
   or causal semantics where ordering matters, and an idempotent consumer.
5. Publication is atomic with the owner mutation through the host-selected
   `rustok_core::events::TransactionalEventBus`.

MUST NOT publish events for reads, validation steps, SQL statements, position
allocation, intermediate state inside one owner transaction, or no-op commands.
A local counter or revision change MUST NOT by itself trigger an event; include
that value in an event only when a named external consumer needs the committed
domain fact. Publish only after a real domain mutation and only for the external
fact the consumer needs. One committed domain fact is not one event per changed
column or internal helper call.

A cross-owner query is a port read, not an event. A request/response command whose
contract requires an immediate answer is a port command. Use asynchronous events
for effects that genuinely need independent durable delivery; do not make a
synchronous HTTP/RPC chain stand in for that delivery.

Domain modules MUST NOT create module-specific Outbox tables, relay workers,
retry queues, parallel transport-delivery ledgers or direct `sys_events` readers
when the canonical Events runtime already owns delivery. Inject and use the
neutral transactional Events capability. Events selects one deployment-wide
profile; Outbox and Iggy are backend implementations, not independent entry
points. The host MUST only compose and supervise the admitted route. New
backends (e.g. RabbitMQ) MUST integrate behind Events and preserve atomic
publication, stable identity, acknowledgement, retry/replay and cutover.
Unimplemented backends MUST NOT be selectable. Remaining direct host backend
dependencies and mandatory Outbox installation are composition debt, not the
target architecture. See [Event Flow Contract](docs/architecture/event-flow-contract.md).
A consumer-owned projection receipt/frontier ledger is allowed only when it is
necessary for idempotent projection/replay or causal state, has named current
consumers, and does not duplicate broker transport-delivery state. Command
idempotency receipts are a separate owner capability and MUST NOT be removed or
conflated with event delivery merely to reduce dependencies.

Before adding an event, record its producer, concrete consumers, exact fact,
failure/retry semantics, retention/replay requirements and removal/cutover plan.
If any item has no current answer, do not add the event yet. An accepted event
contract is not deleted until all consumers have been migrated and a coordinated
ADR cutover is complete.

#### Projection and cache admission

A projection, denormalized counter, cache generation, invalidation ledger or
retention worker MUST have a concrete current read/availability requirement that
cannot be met acceptably by the owner query/port. Its documentation MUST identify:

- the canonical owner and source fields;
- every actual consumer and the query/latency/availability requirement;
- permitted staleness and visibility/privacy constraints;
- deterministic rebuild or authoritative reconciliation;
- idempotency, causal revision, replay and retention semantics;
- behavior when the owner or projection is unavailable.

A projection is never a substitute for the owner's live read when that read is
available and meets the contract. Do not use event UUIDs, timestamps, delivery
order or process-local counters as causal revisions. Do not add a second
invalidation index, cache-key scanner, or parallel ledger/event stream that
duplicates an existing owner or projection capability to repair a projection
that should instead use the owner's existing generation or a direct owner read. Cache invalidation MUST use the canonical cache
capability and one documented owner generation/tag strategy.

#### Database and search index admission

Every new relational index MUST name the exact production query it serves:
tenant predicate, filters, sort direction, keyset/cursor columns, limit, and any
partial/unique predicate. Review existing primary/unique/foreign-key and
composite indexes first, including leading-prefix overlap. A foreign key,
`tenant_id`, status, timestamp or sort field does NOT automatically justify a
standalone index.

Before adding an index, obtain a representative PostgreSQL query plan
(`EXPLAIN (ANALYZE, BUFFERS)` on a disposable representative dataset where safe)
and explain the expected improvement, selectivity, read/write tradeoff, storage
cost, migration lock/build impact and rollback. SQLite schema tests do not prove
PostgreSQL index usefulness. If the plan cannot be measured, record the missing
evidence and defer the index instead of presenting a guess as an optimization.
Do not retain a narrower duplicate index merely because it existed historically;
prove that it serves a distinct query or remove it in a safe migration.

A Search document/index is a separate derived product, not a relational index.
Use Search for a real discovery requirement. Index owns structured planning
and optional materialized execution. Both require explicit owner contracts.
A [published SQL projection](DECISIONS/2026-11-08-distribution-index-owner-read-contracts.md)
can participate in an approved shared snapshot. Independent reads MUST
preserve required completeness and consistency or reject the operation.

#### Canonical implementation examples

The following is the reference decision flow. Owner-specific entity and command
names are illustrative; the transaction and publication ordering are normative.

Owner-local mutation (no external consumer, therefore no event):

```rust
let txn = db.begin().await?;
let current = load_owner_row_for_update(&txn, tenant_id, entity_id).await?;
let change = validate_and_apply_owner_command(&txn, current, command).await?;

if change.is_changed() {
    change.persist(&txn).await?;
    // Local counters, revisions and dependent rows stay in this transaction.
    // No event is created merely because these rows changed.
}

txn.commit().await?;
```

Cross-owner read (request/response through the authoritative port):

```rust
let (items, total) = comments_port
    .list_public_comments_for_target(
        port_context,
        "blog_post".to_owned(),
        post_id,
        filter,
        fallback_locale,
    )
    .await?;
```

Real cross-owner asynchronous effect (only after a real mutation and only when
a named consumer exists):

```rust
let txn = db.begin().await?;
let change = apply_and_persist_owner_command(&txn, tenant_id, command).await?;

if change.is_changed() && change.requires_external_delivery() {
    event_bus
        .publish_contract_in_tx(&txn, tenant_id, actor_id, change.typed_event())
        .await?;
}

txn.commit().await?;
```

The event write MUST be inside the same transaction as the state it describes.
The example does not authorize inventing a generic event type or publishing when
`requires_external_delivery()` has no concrete consumer.

### Frontend and UI architecture (Fluid Frontend Architecture — FFA)

Follow the [UI architecture](docs/UI/module-package-architecture.md).
Rules 1–3 below govern Rust UI packages and their Leptos hosts. Next.js
implements React surfaces separately through GraphQL or REST. Apply the
same owner contracts, routes, supported actions, access restrictions and
locale behavior across clients. Check frontend and backend placement
independently. An admitted artifact UI descriptor grants no authority to
execute arbitrary client code.

1. **Symmetric FFA boundary (Zero domain logic in UI adapters):**
   - **`core/` is framework-agnostic:** It MUST contain zero imports of UI framework types (`leptos::*`, `dioxus::*`, etc.). Client-side validation, command/DTO construction, computable view-models, status/badge resolution and presentation state transitions MUST live in the pure core/model layer and be verified with pure Rust unit tests (`#[test]`) without any UI runtime.
   - **`ui/<framework>` is strictly a render/binding adapter:** An agent or contributor MUST NOT implement validation rules, state machines, request mutations, data calculations, or domain condition branches inside framework components, signals, or templates (`view!`, `rsx!`).
   - **Verification invariant:** If a piece of logic can be tested with `assert_eq!` on pure Rust data without a UI runtime, it MUST live in the pure core/model layer. Authoritative domain rules and authorization stay with the backend owner.

2. **Transport boundary:**
   - UI adapters MUST NOT call raw API endpoints or backend server functions directly. They MUST access backend capabilities strictly through the module-owned `transport/` facade.
   - Dual-path transport (monolith server functions + headless GraphQL) MUST be preserved in accordance with `docs/UI/graphql-architecture.md`.

3. **Canonical Platform UI Stack (`crates/ui/*`):**
   Module UI MUST reuse canonical visual primitives and design tokens. Inventing ad-hoc controls or duplicating platform UI components is an architectural defect. RusToK UI libraries follow the strict FFA model (framework-agnostic core + framework-specific render adapters):
   - **`rustok-ui`** (`rustok-ui`, `rustok-ui-leptos`, `rustok-ui-dioxus`): Canonical visual primitives (`Button`, `Input`, `Select`, `Dialog`/Modal, `Badge`, `Card`, `Alert`, `Tabs`, `Switch`, `Avatar`, `Skeleton`, `Spinner`, `Separator`).
     *Invariants:* MUST NOT write raw `<button>` or `<input>` with custom styling, hand-roll modal dialogs, or build ad-hoc alerts.
   - **`rustok-grid`** (`rustok-grid`, `rustok-grid-leptos`, `rustok-grid-dioxus`): Data grids, paginated tables, column sorting, filtering, row selection.
     *Invariants:* MUST NOT build manual `<table>` loops or custom table pagination in module UI.
   - **`rustok-ui-forms`** (`rustok-ui-forms`, `rustok-forms-leptos`, `rustok-forms-dioxus`): Schema-driven form state, validation rule engine, field descriptors, and dirty tracking.
     *Invariants:* MUST NOT hand-roll form validation logic or manual form error bindings.
   - **`rustok-ui-core`**: Framework-agnostic route context (`UiRouteContext`), route query params, and navigation breadcrumbs with framework route adapters.
   - **`rustok-ui-auth` & `rustok-auth-ui`**: Framework-neutral client authentication values/expiry models (`rustok-ui-auth`) and Auth module-owned client lifecycle (`rustok-auth-ui`).
   - **`rustok-ui-transport`**: Framework-agnostic transport evidence and build-profile selected transport orchestration (`execute_selected_transport`).
   - **`rustok-ui-i18n`**: Framework-agnostic UI message catalog, locale normalization, and Project Fluent (.ftl) key resolution.
   - **`rustok-graphql`**: Framework-agnostic client-side GraphQL transport for headless mode.
   - **`fly`**: Cross-framework rendering engine and UI action registry.

4. **Approved External UI Libraries and Conventions:**
   - **Frameworks:** `Leptos` (SSR + Hydrate) is the primary web framework for `apps/admin` and `apps/storefront`; `Dioxus` is the cross-platform desktop/mobile target; `Next.js` (React / TypeScript) is the reference headless client in `apps/next-*`. MUST NOT introduce other UI frameworks (Yew, Svelte, Vue, Solid).
   - **Styling:** Tailwind CSS utility classes with `shadcn/ui`-compatible design tokens and CSS variables. MUST NOT use hardcoded hex colors (`style="color: #..."`), inline styles, or custom ad-hoc `.css`/`.scss` files outside the design token contract.
   - **Reactive Utilities:** `leptos-use` is the canonical reactive utility library (clipboard, event listeners, resize, timers). MUST NOT write custom JS snippets or raw WASM bindings for standard browser capabilities supported by `leptos-use`.
   - **Icons:** Canonical Lucide-based icon set exposed via `rustok-ui`. MUST NOT pull third-party icon crates/packages or paste raw inline `<svg>` blocks.

5. **UI Workbench and Design System Parity (Storybook Alternative):**
   RusToK rejects classic Storybook (due to zero WASM/Rust support, heavy dependency bloat, and lack of runtime autonomy) in favor of the native **UI Workbench** (`docs/UI/ui-workbench-architecture.md`):
   - **Isolated Showcase Routes:** Reusable UI components and composite recipes MUST be showcased in native host galleries: `/design-system` in `apps/admin` (Leptos WASM playground) and `/dashboard/design-system` in `apps/next-admin`.
   - **Single Source of Design Tokens:** Tokens originate strictly in `UI/tokens/tokens.json` and `UI/tokens/base.css`.
   - **Cross-Framework Parity Gate:** When modifying or introducing design tokens or UI primitives, agents MUST run `npm run verify:ui:parity` to ensure parity across Rust, Next.js, and mobile targets. Introducing external Storybook configurations or standalone synthetic dev servers is forbidden.

6. **Dual-Implementation UI Parity & Contract Synchronization (Leptos & Next.js):**
   RusToK maintains two first-class frontend ecosystems: Rust/WASM (`apps/admin`, `apps/storefront` via Leptos) and TypeScript/React (`apps/next-admin`, `apps/next-frontend` via Next.js). They are equal canonical consumer surfaces of the platform.
   - **Route & Surface Parity:** Any domain capability or navigation destination present in one implementation MUST have a corresponding functional route in the other. A module registered in navigation (e.g. `/dashboard/<module>` or `/[locale]/<module>`) MUST NOT return a 404 or be an empty placeholder.
   - **Workspace & Interaction Parity:** Full-featured operational experiences (e.g. moderation workspaces, taxonomy trees, status filtering tabs, detail thread previews, action toolbars) present in Leptos admin MUST have equivalent functional depth in Next.js admin, and vice-versa.
   - **GraphQL Schema Conformance:** Frontend GraphQL queries and mutations across both Leptos and Next.js MUST strictly conform to the canonical backend schema:
     - Nullability of query variables MUST match the backend resolver contract (e.g. optional tenant context `$tenantId: UUID` vs non-null `$tenantId: UUID!`).
     - Connection selections MUST respect the backend pagination structure (e.g. `pageInfo { totalCount, hasNextPage, ... }` rather than non-existent root `total` fields).
     - Field naming, scalar types, and mutation inputs MUST be identical across both client transports.
   - **Navigation & Breadcrumb Integrity:** Storefront and Admin link routes MUST resolve to canonical public paths (e.g. `/[locale]/<module>` instead of internal `/[locale]/modules/<module>`) and maintain valid breadcrumb hierarchies.

### Reuse and abstraction

Reuse is driven by shared semantics and ownership, not textual similarity.

- Common foundational primitives MUST NOT be copy-pasted across modules. If a primitive represents a shared platform invariant (e.g. money, address primitives, idempotency handles), place it in the appropriate `crates/libs/*` owner.
- Bounded-context business logic remains owner-local. Two similar domain concepts in different modules (e.g. "Customer" vs "Subscriber") trigger an abstraction review, not hasty extraction into core.
- Extract a shared abstraction when consumers genuinely share the same stable contract, lifecycle, and dependency direction.
- Keep owner-local implementations separate when similar code represents different bounded-context semantics.
- Before adding reusable code, inspect existing canonical libraries and their documented responsibilities.
- Do not create a shared helper that forces one owner to depend on another owner's implementation details.

### Canonical platform stack and zero-reinvention contract

For each operation, a domain module MUST reuse the applicable canonical platform contract. The catalog below identifies the owner of each capability. Add a dependency only when a concrete operation consumes it.

#### Layer 0: Platform Foundation Libraries (`crates/libs/*`)
- **`rustok-core`**: Module lifecycle (`RusToKModule`, `ModuleRegistry`), migrations (`ModuleMigration`, `MigrationSource`), money/currency types (`Money`, `Currency`), error infrastructure (`RusToKError`), validation.
  *Invariants:* MUST NOT use raw `f64` or `Decimal` for currency/money; MUST NOT define custom module lifecycle or migration traits.
- **`rustok-api`**: Resolved request context (`TenantContext`), shared `PortContext`, `PortCallPolicy` and `PortError` primitives, standard API response envelopes, error descriptors (`ErrorCode`, `ErrorDetail`), server traits, unified pagination DTOs (`PaginationInput`, `PageInfo`).
  *Invariants:* MUST NOT invent custom API error envelopes or ad-hoc pagination DTOs.
- **`rustok-events`**: Canonical event envelope, event contract traits (`EventContract`, `ValidateEvent`), event serialization.
  *Invariants:* MUST NOT emit untyped raw `jsonb` payloads without an event contract.
- **`rustok-telemetry`**: OpenTelemetry tracing and metrics instrumentation.
  *Invariants:* MUST NOT use `println!` or uninstrumented ad-hoc logging.
- **`rustok-manifest`**: RusToK module manifest (`modules.toml`) parser, dependency graph, and metadata.
- **`rustok-fba`** supplies capability, provider, consumer, topology and transport metadata. Composition roots select providers and supply actual bindings.
- **`rustok-runtime`** supplies executable runtime helpers. Published domain operations belong to their owners.

#### Layer 1: Core Platform Modules (`crates/modules/*` — Always Active)
- **`rustok-modules`** owns module lifecycle, package admission and effective module policy. Distribution assembles the selected native registry. Hosts compose admitted runtime extensions.
  *Invariants:* MUST NOT invent ad-hoc feature-flags or local module-enabled checks; use canonical module state.
- **`rustok-tenant`** is a [required core module](DECISIONS/2026-12-26-core-tenant-isolation.md) in both single-tenant and multi-tenant deployments. Tenant owns tenant identity and lifecycle. Keep its contracts inside the platform boundary.
- **`rustok-auth`**: Authentication, tokens, session claims, JWT lifecycle.
  *Invariants:* MUST NOT create local token or password verification logic.
- **`rustok-rbac`**: Role-based access control, permissions, and policy checks.
  *Invariants:* MUST NOT hardcode role checks (`if role == "admin"`) or local permission tables.
- **`rustok-events-module` (Events)**: Required platform delivery capability, deployment-wide profile authority and publisher resolver. Outbox and Iggy are alternative delivery implementations behind Events; `rustok-events` owns transport-neutral event contracts.
  *Invariants:* MUST NOT use synchronous cross-module HTTP/RPC chains to emulate asynchronous side-effects. Durable asynchronous cross-module effects MUST use the host-selected transactional Events writer. Owner-local CRUD, reads, counters, revisions and validation MUST remain owner-local; cross-owner reads and request/response commands use owner ports. Events are not a generic history of every SQL mutation, and domain modules MUST NOT select or instantiate a concrete Outbox/Iggy transport.
- **`rustok-cache`** owns backend lifecycle, bounded degradation and invalidation. A local value cannot confer distributed authority.
  *Invariants:* MUST NOT directly instantiate Redis or in-memory cache clients inside domain modules.
- **`rustok-search`** owns ranked discovery, search documents and audience-aware results. MUST NOT execute heavy `WHERE ... ILIKE %...%` queries across catalog/content tables for search.
- **`rustok-index`** owns Query Graph and the optional materialized engine. A new schema does not authorize a query or a new copy.
- **`rustok-channel`**: Multi-channel distribution and channel scoping.
- **`rustok-email`**: Transactional email templates and delivery.

#### Layer 2: Attached Platform Capabilities (`crates/modules/*` — Extensions)
- **`flex`**: Dynamic EAV attributes and custom schema-driven entity fields.
  *Invariants:* MUST NOT use unconstrained `metadata: jsonb` or `extra: jsonb` columns for business attributes; attach via `flex`. Every actual opt-in donor MUST follow the [uniform attached donor standard](crates/modules/flex/docs/README.md#uniform-attached-donor-standard): selected backend contracts, common schema/validation/locale semantics, owner-atomic values and lifecycle, bounded verified reads. MUST NOT create per-donor definition CRUD, an implicit local Flex provider, or call GraphQL for backend-to-backend access. New donors reuse the generic definition control plane; historical DDL is not a serving exception.
- **`rustok-media`**: Binary asset delivery, image transformations, storage/CDN.
  *Invariants:* MUST NOT store raw file paths or `image_url: String` columns; attach media assets via `rustok-media`.
- **`rustok-taxonomy`**: Taxons, hierarchies, categories, tags, vocabularies.
  *Invariants:* MUST NOT create local `*_tags`, `*_categories` tables or `tags: Vec<String>` columns; attach via `rustok-taxonomy`.
- **`rustok-profiles` & `rustok-social-graph`**: Public member identity, directory, author bios, avatars, and follower relations.
  *Invariants:* MUST NOT create local author/profile tables (`*_profiles`, `authors`, `user_bio`); `rustok-profiles` is the sole canonical member identity owner.
- **`rustok-translation`**: Multi-language localization and translation entity targets.
  *Invariants:* MUST NOT add localized columns (`title_en`, `title_ru`) or ad-hoc JSON translation dictionaries.
- **`rustok-seo` & `rustok-slug`**: SEO metadata, OpenGraph tags, canonical URLs, deterministic URL slug generation.
  *Invariants:* MUST NOT create local regex slugifiers or duplicate meta-tag tables.
- **`rustok-comments`**: Polymorphic comment threads and moderation bindings.
  *Invariants:* MUST NOT create local comment/review tables for content or catalog entities.
- **`rustok-reactions`**: Polymorphic likes, upvotes, and emoji reactions.
  *Invariants:* MUST NOT create local counters (`likes_count`) decoupled from the reaction engine.
- **`rustok-notifications`**: User notification inbox and delivery dispatch.
  *Invariants:* MUST NOT create local notification tables in domain modules.
- **`rustok-moderation`**: Content moderation cases, reports, review workflows.
  *Invariants:* MUST NOT implement local moderation flags without integrating with `rustok-moderation`.
- **`rustok-forms`**: Form submission intake, abuse controls, rate limiting, and lead triage inbox.
- **`rustok-workflow`**: Workflow automation, orchestration, and state machine transitions.
  *Invariants:* MUST NOT implement ad-hoc custom state machine execution runners.
- **`rustok-ai`**: Universal AI provider orchestration, embeddings, and generative agents.
  *Invariants:* MUST NOT make raw third-party LLM API calls inside domain modules; route through `rustok-ai`.
- **`alloy`**: Rhai scripting runtime, workflow automation, and custom handlers.
- **`rustok-iggy` & `rustok-iggy-connector`**: High-throughput distributed message streaming.

#### Crate Contract Documentation (`CRATE_API.md`)
Every domain crate's public contract file (`CRATE_API.md`) and root `lib.rs` rustdoc (`#![doc = include_str!("../CRATE_API.md")]`) MUST explicitly declare:
1. `## Platform Capability Bindings`: Positive list of all Layer 1 and Layer 2 platform capabilities consumed by the crate (or `None (autonomous domain model)` if strictly isolated).
2. `## Domain Collaborations`: Positive list of peer business modules interacting with this crate via ports or events.

## 6. Canonical vocabulary

One concept SHOULD use one canonical term across schema, domain types, APIs, events, UI, tests, and current documentation.

- Do not introduce casual synonyms for the same domain concept when no boundary-specific distinction exists.
- A boundary-specific name is allowed only when it communicates a real difference in semantics.
- Names MUST follow docs/standards/coding.md.
- Do not encode implementation status, waves, temporary state, or replacement history into canonical internal names.

## 7. Data and write-side correctness

Write-side correctness takes priority over convenience.

### Database invariants and domain invariants

The platform separates relational integrity from domain business logic:

1. **Relational and identity integrity belongs in PostgreSQL:**
   - primary, unique, and foreign keys (including tenant-scoped composite foreign keys);
   - NOT NULL constraints;
   - schema-level CHECK constraints for column-level value validity;
   - row-level concurrency tokens or advisory locks where part of canonical concurrency design.
   Do not rely on service-layer discipline alone for tenant ownership, uniqueness, referential integrity, or physical identity constraints.

2. **Complex business invariants belong in the Rust domain model:**
   - Multi-row domain rules, state transition validations, workflow guards, and cross-aggregate invariants MUST be owned and validated by typed Rust domain entities and services inside a transaction boundary.
   - Do NOT implement complex business rules, cascading side-effects, or cross-row business validations inside PL/pgSQL constraint triggers. Domain rules expressed in Rust ensure testability, portability, rich error reporting, and prevent split-brain logic.

### Schema and entity parity

Database schema, migrations, ORM/entity definitions, typed DTOs, and generated schema artifacts MUST describe one canonical model.

- When a table or column changes, update its owning entity/model and affected typed contracts atomically.
- For unpublished schema work, amend the canonical pending migration instead of adding a compatibility fixup solely to preserve repository history.
- Every stable release, including a patch release or an independently published native module, freezes its published migration identities, source inputs and execution contracts. Consolidate only unpublished migrations between releases, with verified schema, data and execution effects under the [migration consolidation guide](docs/guides/safe-database-migrations-and-squashing.md). Preserve necessary dependency, activation and recovery boundaries.
- Prereleases run only on disposable development/test databases. Valuable persisted state requires an explicit preservation/transfer plan regardless of the installation's release label. Consolidation never authorizes silent data loss.
- Do not manually edit files marked `@generated`, `DO NOT EDIT`, or equivalent. Change the owning schema/source and run the canonical generator.

### Atomicity

A domain mutation that changes mutually dependent state MUST commit atomically.

This includes, when applicable:
- aggregate state;
- configuration that changes aggregate validity;
- revision or change cursors;
- durable outbox/event records;
- idempotency receipts;
- projection-invalidating facts;
- dependent rows required for the new invariant.

Do not implement required atomicity as a sequence of best-effort writes with later cleanup.

### Derived state

Derived state is not a second source of truth.

Caches, denormalized projections, search documents, computed identity, summaries, counters, and materialized read models MUST:
- declare their canonical source;
- be deterministically rebuildable or reconcilable;
- have explicit invalidation/revision semantics;
- never silently become the authoritative write model.

If derived state participates in correctness or uniqueness, its synchronization MUST be guaranteed by the database or transaction boundary rather than by caller convention alone.

### Tenant and effective-context integrity

Tenant, channel, locale, principal, policy, and other result-affecting dimensions MUST be resolved through canonical typed context and carried explicitly to the boundaries that use them. Keep domain functions limited to the inputs that affect their result.

- Follow [core Tenant isolation](DECISIONS/2026-12-26-core-tenant-isolation.md). An ordinary module MUST work unchanged across single-tenant and multi-tenant deployments. No Tenant dependency, tenant selector, tenant-specific schema, filter, grant check, special command callback or renamed workspace identifier may be required of a module author. Apply this to generated code and both clients.
- Platform composition binds isolated storage and infrastructure before dispatch. Keep Tenant registered in core throughout the migration. Preserve current checks, isolation predicates and constraints until the platform replacement has equivalent evidence. A configured provider failure MUST NOT activate single-installation access.

- Do not reconstruct effective context independently inside downstream packages.
- Do not introduce package-local header/query/cookie fallback chains after canonical resolution.
- Cache keys, idempotency keys, projections, and policy decisions MUST include every effective dimension that changes their meaning.
- Cross-tenant references MUST be impossible by schema or canonical authorization rules, preferably both.

### Destructive and invalidating mutations

A configuration or schema change MUST NOT silently destroy business-owned data merely to restore consistency.

When a requested change conflicts with existing canonical data:
- reject with actionable diagnostics; or
- execute an explicit destructive/reconciliation operation whose consequences are part of the command contract.

Cascade deletion is appropriate only where ownership semantics truly mean the child has no independent business lifetime.

### Concurrency

For mutable state with revision, ordering, reservation, or optimistic-concurrency semantics:
- define lost-update behavior explicitly;
- do not bypass revision checks with last-write-wins unless that behavior is the accepted contract;
- preserve monotonic revisions/cursors where the platform relies on them.

### Retry safety and idempotency

Any operation that infrastructure may repeat SHOULD be naturally idempotent or protected by a stable idempotency identity/receipt.

This especially applies to:
- workers;
- webhook consumers;
- outbox/event consumers;
- imports;
- external integrations;
- long-running reconciliation commands.

### Time, money, quantities, and units

- Persist machine timestamps in UTC unless a domain contract explicitly requires another representation.
- User-facing calendar semantics MUST carry an explicit timezone where timezone changes meaning.
- Time-sensitive domain logic SHOULD use an injectable clock for deterministic tests.
- Money MUST NOT use binary floating-point.
- Currency and rounding semantics belong to the owning contract.
- Physical quantities SHOULD use typed units when unit ambiguity can affect correctness.

## 8. Events, projections, and read-side correctness

- Domain state and its events have one canonical owner.
- Do not create module-local parallel event buses or outbox mechanisms when the platform event/outbox path owns the responsibility.
- Where write + event durability must be atomic, use the canonical transactional event path.
- Event payloads SHOULD carry stable contract facts, not become full duplicate domain models.
- Read models may be denormalized for performance but MUST preserve domain semantics.
- Search and indexing MUST NOT flatten correlated domain state into combinations that do not exist.
- Projection updates MUST have deterministic rebuild/reconciliation and revision/cursor semantics appropriate to the owner contract.

## 9. Security, privacy, and failure behavior

Security-sensitive behavior MUST fail closed unless an explicitly documented degraded mode says otherwise.

- Missing authorization, policy, capability, or tenant context must not silently become permissive.
- Do not authorize from display labels, untrusted strings, or ad-hoc header conventions.
- Secrets, credentials, private keys, tokens, and sensitive personal values MUST NOT be emitted to logs, metrics, events, traces, audit payloads, fixtures, or error messages.
- Use canonical secret owners/handles rather than duplicating secret material.
- Errors at public or operator boundaries SHOULD be actionable without exposing sensitive internals.
- Security-relevant denials and degraded states SHOULD be observable through structured logs/metrics/traces where appropriate.

## 10. Performance and operational behavior

Correctness and ownership come first, but obvious scalability hazards are not acceptable.

- Avoid N+1 IO on hot or unbounded paths.
- Potentially unbounded collections MUST have explicit pagination, streaming, or bounded batch semantics.
- Database indexes SHOULD follow real query contracts and measured access patterns.
- Do not create a cache or duplicated read model solely to hide a broken ownership/query design.
- Optimization MUST NOT create a competing source of truth.

Observability is part of the runtime contract for important failure modes.
New asynchronous, external, or operational boundaries SHOULD define the structured logs, metrics, traces, and correlation identifiers needed to diagnose failure without leaking secrets.

Production code MUST use the platform logging/telemetry facilities. Do not commit ad-hoc `println!`, `dbg!`, or `console.log` diagnostics in runtime paths.

## 11. Architecture decisions and implementation plans

Non-trivial architecture changes MUST be captured in DECISIONS/ using an ADR.

An ADR SHOULD state:
- problem and scope;
- canonical owner and source of truth;
- accepted vocabulary;
- allowed and forbidden states;
- persistence and database invariants;
- atomicity/concurrency boundary;
- tenant/channel/locale/auth dimensions;
- event and projection effects;
- failure and destructive-change behavior;
- migration/cutover implications;
- alternatives and rationale;
- verification requirements.

ADR history is preserved by supersession, not by silently rewriting architectural history.
A later decision may supersede an earlier one; current architecture docs should point to the active decision.
Agents MUST correct demonstrably incorrect or suboptimal ADR guidance within the affected task boundary, with a concrete technical rationale and synchronization of affected contracts. Factual corrections and clarifications MAY be made in place; replacing an accepted architectural decision MUST preserve its history through a superseding ADR. An agent does not need a separate request merely to correct an ADR within its assigned scope. Substantial unrelated redesigns MUST be proposed rather than silently added to the task.

Implementation plans answer how and in what sequence accepted architecture is delivered.
They MUST NOT introduce a competing architecture merely because it is easier to implement.

Do not create a new document when a suitable canonical document already exists.
Extend the existing document instead.

## 12. Documentation policy

All repository artifacts are English-only, including code, comments, documentation, commit messages, examples, fixtures intended as documentation, and generated text artifacts.
README.ru.md is the sole repository-document exception.

### Module developer documentation

Use the [Blog developer guide](crates/modules/rustok-blog/docs/README.md) as the
worked example. Keep the English sources in the module and link to platform
decisions and shared operating procedures at their owners.

- Root `README.md` MUST explain purpose, responsibilities, entry points,
  interactions and known limitations briefly. Link directly to the public API,
  developer guide and testing instructions.
- `docs/README.md` MUST give readers a table of contents organized by task.
  Cover architecture, supported features, integration and verification at the
  depth the module needs. Keep instructions with the code they describe.
- Include the public crate contract from `lib.rs` as specified in §5. Document
  individual Rust calls with `///`, including inputs, errors and a runnable
  example where it helps. Keep cross-component workflows in the guide.
- Each change MUST update the page whose answer changed. On completion, move
  durable knowledge to its owner, retain open acceptance gates and required
  readiness/evidence in the single live plan, and remove superseded progress
  notes. Preserve historical evidence with its revision and scope. Verification
  SHOULD exercise behavior and documentation links. Avoid coupling tests to
  incidental prose, completion dates or numbered implementation steps.
- During a monthly module documentation review, follow a first-use, failure or
  recovery, and verification scenario from the README to the running entry
  point or owning code. Check links and anchors, render the affected package
  with Cargo and run its doctests. Repair inaccurate pages, record any unrun
  profile in the live plan and close verified gaps. This review is scoped to
  the selected module; §2.1 audit protocols retain their explicit triggers.

Platform-wide documentation lives in docs/.
Component documentation lives with the component.

When changing architecture, APIs, events, modules, tenancy, routing, UI contracts, persistence contracts, or observability:
- update the affected local component docs;
- update related central docs;
- update docs/index.md when the documentation map changes;
- update docs/modules/registry.md when module ownership/composition changes;
- update verification documentation when the verification contract changes;
- delete superseded current-state guidance once replacement is canonical.

Documentation MUST describe the actual current state and, where relevant, clearly distinguish unfinished accepted target work from already implemented behavior.
Agents MUST evaluate documentation critically. When current guidance is demonstrably wrong, stale, unnecessarily complex, or inferior, agents MUST correct it in the affected scope instead of repeating a known bad design. Update the owning source of truth and all affected projections consistently; changes to accepted ADR decisions follow §11. Documentation authority does not prohibit evidence-based architectural improvement.

## 13. Initial implementation and zero-legacy policy

RusToK is a pre-release initial implementation.
Internal repository code has no legacy consumers that justify compatibility layers.

Implement the canonical target architecture directly.

- Bold refactoring with zero backward-compatibility baggage: break bad, obsolete, or non-compliant implementations completely rather than accumulating adapter debt.
- In `main`, only the canonical implementation survives: do not retain compatibility wrappers, deprecated aliases, dual read/write paths, fallback-to-legacy behavior, old/new adapters, or parallel implementations of the same internal contract.
- Do not create internal numbered/version-family routes, types, modules, GraphQL fields, storage envelopes, or package exports to avoid completing a cutover. The surviving internal implementation uses the canonical unversioned name.
- Unreleased tokens, cursors, envelopes, and other repository-owned serialized values MUST use the single current unversioned continuation envelope. Delete prior-format readers, writers, version bytes/tags, compatibility fixtures, and other transition scaffolding with the cutover. Do not introduce `V1`/`V2` claim structs or other internal version families.
- Existing legacy encountered inside the task boundary must be removed cleanly, not extended or hidden behind another facade.
- Phased execution of large refactorings: when a systemic change spans across dozens of modules and frontends, decompose the work into sequential, reviewable vertical phases (tracked in the audit ledger/plan). Each phase MUST leave the codebase compiling and valid, completely eliminating legacy within its completed slice, without postponing cleanup to an untracked future.
- For unpublished schema work, amend or consolidate pending migrations instead of stacking corrective migrations solely to preserve repository history. Published stable migration history remains immutable under §7.
- Before declaring completion, search for removed names and verify that remaining occurrences are explicitly preserved historical evidence rather than executable code or current guidance.

Zero-legacy does not authorize silent data loss.
Deleting an obsolete API/model and transforming or discarding persisted data are separate decisions.
A change MUST determine whether persisted state is disposable development/fixture state, canonical data requiring deterministic transformation, or externally preserved history.

A temporary compatibility bridge is allowed only when the user explicitly requires staged compatibility for an external consumer.
It must have a named removal owner, deadline, and deletion task in the owning module plan.

Version identifiers are allowed only at genuine independently deployed external boundaries such as published package releases, immutable migration ordering, or public wire/event contracts consumed outside this repository.
Boundary versioning MUST map immediately to the single canonical internal model and MUST NOT fork internal domain logic.

## 14. No stubs, fake completion, or suppression

A warning, unused symbol, failing test, missing caller, missing runtime registration, or missing transport is evidence to investigate, not something to silence.

Do not use:
- todo or unimplemented placeholders as delivered functionality;
- no-op handlers;
- unconditional success;
- production dummy persistence or production fake adapters masquerading as durable implementations;
- in-memory fallbacks in production runtime as substitutes for required durable behavior;
- broad dead-code or unused lint suppression to make incomplete code appear clean.

Test doubles (such as in-memory repository implementations) are explicitly permitted and encouraged in test scopes (`#[cfg(test)]` or test utilities) to isolate domain unit tests according to Clean Architecture / Ports-and-Adapters principles. They MUST NOT be wired into production runtime composition.

### Mandatory documentation of production gaps (Explicit Incompleteness)

Any unfinished functionality, deferred boundary, partial implementation, or known limitation in production runtime MUST be explicitly documented in the owning component's `README.md` (under a dedicated "Known Limitations / Pending Implementation" section) and tracked in the relevant active implementation plan or existing task record. Audit ledgers are updated only when the corresponding audit protocol is active. 
Leaving an undocumented gap, hiding incomplete runtime behavior behind silent fallbacks, or claiming completion for a partial implementation is strictly forbidden. An unrecorded incompleteness in production is treated as a defect.

If required target behavior exists but is unwired, either:
1. Wire it through the real owner, composition, transport, and UI path and verify observable behavior; or
2. If deliberately deferred to a subsequent planned phase, explicitly document the unwired boundary and gap in the component documentation.

If the code is not part of the target architecture, delete it and its stale tests, fixtures, configuration, and documentation.

Generated code and genuinely externally-invoked symbols that static analysis cannot observe may use the narrowest justified expectation/suppression with an explicit reason and evidence of the external entry path.

Production Rust code MUST use typed error propagation. `.unwrap()`, `.expect()`, and `panic!` are prohibited in non-test runtime/domain/library code unless the condition is a physically guaranteed invariant and the call site carries an inline reason explaining that guarantee.

Source-marker and compile-only checks MAY supplement behavior tests but MUST NOT substitute for missing runtime functionality.

## 15. Verification strategy

Verification is change-driven.

Contributors and agents MUST identify the affected boundaries and run or request the canonical checks for those boundaries rather than relying only on a full workspace run or only on a narrow unit test.

Use docs/verification/README.md and component verification guides as the canonical command source.

Typical hierarchy:
1. type/unit checks for local pure logic;
2. database/integration tests for persistence invariants and transactional behavior;
3. transport contract tests for API mapping, auth, and error semantics;
4. composition/runtime tests for registration and real entrypaths;
5. projection/search/outbox/worker evidence when those boundaries changed;
6. targeted UI evidence when UI changed;
7. broader platform checks when composition or shared contracts changed.

Never bypass or disable pre-commit/pre-push hooks.
Fix the root cause of failures.
Automated remediations and code cleanup sweeps MUST pass the pre-commit gatekeeper: `python scripts/verify/verify-remediation-gate.py --files <paths>`.

Do not edit CI/CD workflow files unless the user explicitly requests CI/CD changes.

When diagnosing GitHub Actions failures, follow the current runbook in docs/verification/README.md and use the repository-provided failed-log tooling before reasoning from stale logs.

Verification responsibilities:
- Agents MUST run scoped, local verification for the affected crates/modules (`cargo check -p <crate>`, `cargo test -p <crate>`, targeted linter runs).
- Full workspace test runs, long E2E tests, and deployment checks are reserved for CI and the maintainer.
- When reporting results, an agent MUST state exactly which local checks were run and passed, and explicitly report which broader checks were left to CI/maintainer. Never describe unexecuted checks as green.

## 16. Definition of Done

For ordinary development, completion covers the entire affected functional and architectural boundary, including applicable persistence, events, APIs, Leptos and Next.js implementations, tests, and documentation; it is not limited to the initial files or symptoms. The absence of an active audit plan is never grounds to leave a known defect or inconsistency within that boundary. For an explicitly activated audit, completion additionally requires the exhaustive whole-component inspection, remediation, and ledger integration evidence defined by the audit protocol.

A task is complete only when every applicable item below is true:

- one canonical implementation remains;
- the canonical owner and source of truth are clear;
- repository-owned callers are migrated;
- old implementations and stale aliases are removed;
- required database invariants are enforced at the correct layer;
- tenant/context integrity is preserved;
- transaction, concurrency, retry, and destructive-change semantics are correct;
- events/outbox/projections/indexes are consistent with the mutation;
- public/internal transports are synchronized with the owner contract;
- affected consumer paths, admission and evidence are documented per supported profile, including independent provider tests for externally supported extension points;
- UI/operator surfaces are synchronized where applicable;
- fixtures, seeds, tests, scripts, generated/reference artifacts, and configuration match the new contract;
- current documentation matches implementation;
- architecture changes have the required ADR;
- removed names and obsolete concepts have been searched repository-wide;
- no task-local placeholder, hidden fallback, unexplained suppression, or known inconsistent path remains;
- any consciously deferred production boundary is explicitly documented in the component's `README.md` and applicable active implementation plan or task record (and in the audit ledger when that audit is active), rather than left hidden or reported as complete;
- applicable verification has passed, or unrun checks and blockers are reported explicitly.

A partially implemented target MUST be described as incomplete.
Do not report completion merely because the edited files compile.

## 17. Specialized mandatory rules

The following documents contain mandatory specialized contracts and are part of this governance model:

- docs/index.md — canonical documentation map;
- docs/standards/coding.md — naming and code-quality contract;
- docs/modules/module-authoring.md — module creation/refactor contract;
- docs/modules/registry.md — module ownership and readiness registry;
- docs/architecture/principles.md — platform architecture principles;
- docs/architecture/api.md — API and transport contracts;
- docs/architecture/database.md — database contract;
- docs/architecture/i18n.md — localization contract;
- docs/verification/README.md — canonical verification entrypoint;
- frontend-local AI_AGENT_RULES.md files — mandatory rules for their owning frontend.

Specialized documents SHOULD carry detailed, fast-changing operational instructions.
This root file SHOULD remain focused on stable repository-wide invariants and point to specialized runbooks rather than duplicating them.

## 18. AI-agent operating rules

All automated agents MUST follow the complete repository governance above and additionally:

1. Read docs/index.md before repository work.
2. Read local AI_AGENT_RULES.md before frontend modifications.
3. Follow the branch and integration rules in §3.
4. Do not create a new documentation file when an existing canonical document is suitable.
5. Do not modify another agent's branch.
6. Do not bypass hooks, policy checks, or verification by editing generated outputs only.
7. Do not invent package-local auth, tenant, channel, locale, i18n, event, storage, or observability contracts where a platform contract already exists.
8. Keep module-owned UI and transport boundaries aligned with docs/modules/module-authoring.md, FFA rules in §5, and frontend-local rules. In particular, never leak domain logic, state machines, or validation into UI framework templates, components, and signals.
9. Do not treat required parallel platform surfaces as legacy merely because more than one transport or host exists; distinguish intentional target surfaces from obsolete duplicate implementations.
10. Communicate concrete blockers and unverified checks explicitly rather than hiding them with stubs, fallbacks, compatibility layers, or optimistic completion claims.

<!-- gitnexus:start -->
# GitNexus — Code Intelligence

GitNexus commands below apply when its **RusTok** index is usable for the required check. Follow §2.2 to select a tool and handle unavailable or stale indexes.

## Always Do

Use these graph-specific instructions when working with GitNexus. Section 2.2 defines the equivalent review with CodeGraph and the manual inspection path.

- **When available, MUST run impact before editing.** Use `impact({target: "symbolName", direction: "upstream"})` or `node .gitnexus/run.cjs impact "symbolName" --direction upstream --repo .`; report callers, processes, and risk. Do not substitute grep for available graph analysis; use manual inspection when the graph is unavailable under §2.2. For unified PDG impact, add `mode: "pdg"` with optional `line: <N>` — it returns statement-level `affectedStatements` over CDG + REACHING_DEF and inter-procedural symbols in `interproceduralByDepth`/`byDepth`; no-layer/degraded PDG results are UNKNOWN-risk notes (`--pdg` layer). CLI equivalent: `node .gitnexus/run.cjs impact "symbolName" --direction upstream --mode pdg --line <N> --repo .`.
- **When available, MUST analyze graph changes before committing.** Use `detect_changes({scope: "all"})` (MCP) or `node .gitnexus/run.cjs detect-changes --scope all --repo .` (CLI fallback). `partial: true` or `truncated: true` is not a clean check — a zero means unseen, not unaffected; re-run it. For regression review: `detect_changes({scope: "compare", base_ref: "main"})` or `node .gitnexus/run.cjs detect-changes --scope compare --base-ref "main" --repo .`.
- MUST warn on HIGH/CRITICAL `risk` pre-edit; never use `riskSharedAxes` to waive a HIGH/CRITICAL `risk` warning. Compare File/symbol: MCP File omits axes; Graph-RAG expands File.
- **MUST treat `risk: UNKNOWN` as unresolved, not as low.** An empty caller set is not evidence the symbol is unused — it can also mean the callers are not resolvable by the index (plain-object property access, dynamic dispatch, cross-language calls). `impact` pairs `UNKNOWN` with a `riskNote` saying so. Confirm with a text search before treating the symbol as safe to change or delete; do not proceed on the strength of a zero.
- **MUST use `query({search_query: "concept"})` for concepts/flows, `context({name: "symbolName"})` for a named symbol, or `impact` for blast radius, on read-only callers, dependencies, imports, or execution flow.** Graph first when available; text search for empty/`UNKNOWN`/literals or when graph tooling is unavailable.
- For security review, `explain({target: "fileOrSymbol"})` lists taint findings (source→sink flows; needs `analyze --pdg`).
- For control/data dependence, `pdg_query({mode: "controls", target: "fileOrSymbol"})` answers "under what condition does X run?" (CDG, incl. guard clauses) and `pdg_query({mode: "flows", target, variable})` traces "where does variable Y flow?" (REACHING_DEF). `--pdg` layer.

## Never Do

- NEVER edit a function, class, or method before impact analysis (MCP/CLI when available, manual analysis otherwise).
- NEVER ignore HIGH or CRITICAL risk warnings from impact analysis, and never read `UNKNOWN` as an all-clear — it means the walk could not answer, which is the one verdict that requires confirming by other means.
- NEVER blindly rename symbols with find-and-replace — use graph-aware `rename` when available; otherwise inspect all references and verify the complete rename manually.
- NEVER commit before reviewing the affected changes (MCP/CLI graph analysis when available, manual diff and dependency review otherwise).

## Resources

| Resource | Use for |
| --- | --- |
| `gitnexus://repo/RusTok/context` | Codebase overview, check index freshness |
| `gitnexus://repo/RusTok/clusters` | All functional areas |
| `gitnexus://repo/RusTok/processes` | All execution flows |
| `gitnexus://repo/RusTok/process/{name}` | Step-by-step execution trace |

## CLI

| Task | Read this skill file |
| --- | --- |
| Understand architecture / "How does X work?" | `.claude/skills/gitnexus-exploring/SKILL.md` |
| Blast radius / "What breaks if I change X?" | `.claude/skills/gitnexus-impact-analysis/SKILL.md` |
| Trace bugs / "Why is X failing?" | `.claude/skills/gitnexus-debugging/SKILL.md` |
| Rename / extract / split / refactor | `.claude/skills/gitnexus-refactoring/SKILL.md` |
| Tools, resources, schema reference | `.claude/skills/gitnexus-guide/SKILL.md` |
| Index, status, clean, wiki CLI commands | `.claude/skills/gitnexus-cli/SKILL.md` |

<!-- gitnexus:end -->
