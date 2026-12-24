# rustok-doctor

`rustok-doctor` is a complementary repository hygiene and code-quality
tool for RusToK. It focuses on actionable violations of stable
platform-specific engineering contracts and agent-generated anti-patterns
not adequately covered by established Rust tools. The workspace `xtask` command and the standalone binary call the
same library.

```text
cargo xtask doctor coverage
cargo xtask doctor coverage --security --json
cargo xtask doctor security --all
cargo xtask doctor security --changed --only-new --strict
cargo xtask doctor hygiene --crate product
cargo xtask doctor hygiene --crate blog --rule P-RUST-CHAR-COUNT-FOR-LIMIT
cargo xtask doctor hygiene --changed
cargo xtask doctor hygiene --diff main --only-new --strict --suggest-fixes
cargo xtask doctor hygiene --staged --strict
cargo xtask doctor hotspots --all --top 20
```

The live [implementation plan](docs/implementation-plan.md) tracks
verification, stabilization and evidence-backed extensions. The behavior
below describes the current implementation.

## Relationship to the Rust ecosystem

Doctor is a supplement, not a replacement for the Rust compiler, Clippy,
Cargo Audit/Cargo Deny, CodeQL or other established analyzers and
verification tools. They may run independently; Doctor does not require
their output to be consolidated into its reports. It retains optional
compiler diagnostic imports where they add useful context. It is not a
general-purpose type checker, borrow checker, static analysis or security
engine.

Before adding a native check or analysis mechanism, demonstrate a concrete
RusToK witness and compare relevant existing tools on that witness and
negative controls. If a tool already provides the signal, use that tool
and avoid a competing rule or analysis engine. Keep Doctor-specific
checks narrow, verifiable and distinct from owner tests/audits.
The [ecosystem scope decision](docs/implementation-plan.md#scope-decision-complement-the-ecosystem--2026-12-24)
governs future work; candidate external tools are not claimed as shipped
integrations.

## Security review

```text
cargo xtask doctor security --crate product
cargo xtask doctor security --changed --only-new --json
cargo xtask doctor security --staged
cargo xtask doctor coverage --security --json
```

The security command projects the same existing diagnostics through an
explicit initial security-family classification in the executable catalog.
It includes classified contract-review advisories automatically. It is
not a new analyzer, vulnerability proof, or aggregator of CodeQL and other
external reports. Security coverage shows the rule counts for each primary
family and the source/compiler/owner-review counts outside the selection.
These counts are an inventory, not vulnerability or scanned-code coverage.
The ordinary hygiene command, reports and gate policy are unchanged. The security report retains stable IDs, rule names, impact,
confidence, evidence kind, displayed path and line; source snippets,
dynamic messages and suggestions are omitted deliberately. Each classified
rule supplies a fixed, reviewed description of the detected pattern and
specific verification/remediation guidance. A conservative evidence level
distinguishes a potential vulnerability from a hazardous-operation or
contract review candidate; neither confirms exploitability. Security JSON
includes a `security_rules` object keyed by reported rule ID, with the same
profile as security coverage. Use a local ordinary hygiene
report if full source evidence is needed and handle it as sensitive data.

The existing selectors and JSON, CSV, Markdown and text reports work in
security review. A manually requested `--strict` or `--fail-on` gates
only classified high-confidence code-quality findings and incomplete
analysis; contract-review findings remain nonblocking. It is not a
replacement for the full hygiene gate. Security review deliberately
rejects patches, suggestions and GitHub annotations. No scheduled CI
trigger or default gate is changed. See the [owner contract](docs/README.md#security-review-projection)
for report semantics and limitations.

## Current scope: code quality, not business contracts

While RusToK's owner contracts are still changing, Doctor development is
limited to implementation quality: findings a reviewer can assess from
the source, compiler evidence, or an established language or library
contract. Examples include unreachable or duplicated code, ignored errors
with evidence of an unused result, unnecessary work, and locally provable
arithmetic or resource-handling mistakes. Doctor explains the evidence;
it does not edit scanned code. Report exports refuse destinations tracked
by the current Git index, including non-Rust files and resolved aliases.
The active Git index, its lock and the primary object directory remain
protected when relocated outside the administrative directories, including
through Git environment variables. Use an untracked report path or a
location outside the checkout and its Git metadata.

Do not infer what a feature should do from a name, a familiar-looking
query, or a historical fix. Behavior that depends on a product policy,
permission, business state, or an evolving owner contract belongs in
owner review or owner tests, not in new Doctor diagnostics or gates.
New or broadened native checks also need a concrete RusToK witness and a
comparison with the pinned compiler, Clippy and relevant established
tools. Do not reimplement supplied analysis or lints. External tools can
run separately; imports are optional where useful. See the
[verified compiler overlap register](../../../docs/standards/logic-hygiene-patterns.md#verified-compiler-overlap)
for exact lint names, tested cases, and what Doctor still owns.
The ordinary `hygiene` report and its CI thresholds include only
code-quality rules. This selection also applies to the matching baseline,
all report formats, and patch/annotation output. No diagnostic IDs were
deleted. See the [scope decision](docs/implementation-plan.md#scope-decision-code-quality-only).

To inspect historic contract-dependent heuristics voluntarily, use
`cargo xtask doctor hygiene --path <path> --include-contract-review`.
That report mixes legacy advisories with quality findings, clearly labels
the scope, and cannot be combined with `--strict`, `--fail-on`,
`--patch`, `--suggest-fixes`, or `--github-annotations`. JSON exposes
`scope`; `coverage --json` lists the excluded IDs under
`contract_review_rules`. The library's raw scan functions retain all rule
IDs for explicit source inspection and historical comparisons; the report
filter is the CLI/xtask policy. `hotspots` and the explicit arithmetic-only
`pagination-review` command are unchanged.

## Shipped scanner behavior

The scanner combines lexical checks with a best-effort syn AST pass
for the rules in the [hygiene catalog](../../../docs/standards/logic-hygiene-patterns.md).
AST findings are heuristic: the scanner does not resolve Rust types, expand
macros, or follow interprocedural data flow. The CLI reports incomplete AST
coverage when parsing fails; strict and threshold gates fail closed in that
case, while lexical findings remain available. Before recursive Rust parsing,
the syntax view (with literals and comments masked) bounds physical delimiter
nesting, active recursive punctuation, and active recursive expression tokens
to 128 each. These cover long operator/method chains, nested angle-bracket
candidates, function-pointer return arrows, nested `@` binding patterns,
plain assignments and recursive `if`, `return`, `break`, `yield`, `as`,
`become` and `box` forms. The latter two include parser-supported syntax
that need not type-check on stable Rust. Expression budgets reset at independent statement/operand
boundaries; unmatched angle candidates are retained across commas because
generic arguments may nest. Whole keywords are distinguished from raw
identifiers, and compound assignment punctuation is already budgeted.
Attached macro token-tree contents retain the physical-group limit without
counting their flat punctuation or keywords as Rust expression chains.
Over-limit inputs report incomplete AST coverage instead of running the
recursive parser. These are conservative lexical limits, not a general
recursion, type-resolution or Rust-validity guarantee. Full-source hygiene
admits at most 2 MiB and 65,536 lexical line views per Rust file version.
Oversized inputs are not partially scanned: their incomplete coverage entry
has `lexical_skipped: true` (including compiler-source verification), while
other files retain normal findings and strict gates return exit 2. A
supplied Cargo capture also returns exit 2 if current source admission
prevents span verification, even without a gate. Relevant
Cargo manifests are limited to 1 MiB; an oversized required current or
baseline manifest is an operational error rather than a guessed context.
A separate 32 MiB accounted manifest-context budget covers retained
normalized dependency names, record slots and paths, including temporary
working-tree negative ancestor lookups. Current and baseline contexts share
this budget; the temporary working-tree negative cache borrows ancestor
paths directly from the selected source paths, charges only its reference
slots, and is released when that load completes. Git snapshot manifests are selected by component-wise
directory membership against borrowed, sorted target paths. They do not
materialize speculative ancestor-manifest paths or cache absent entries. Exhaustion
returns exit 2 before scanning or report output, not a partial dependency
context. This is not an allocator or RSS ceiling.
Native lexical/AST findings also have an independent 32 MiB accounted
materialization budget per source version, covering record slots and retained
path, content, message and fix bytes before copying full source lines. The
CLI rejects an exhausted version with exit 2 before writing any report,
including non-gated and summary-only runs, rather than truncating findings
or baseline identity. The optional Cargo import has separate observation
and expanded finding budgets. After scope, baseline cancellation and report filters, completed
hygiene results also share a 128 MiB accounted retention budget across
workers, including native/imported findings, coverage failures and selected
patch source snapshots. Exhaustion yields an operational exit 2 without
partial stdout or report files; source failures retain their original
selection-order priority. Neither budget is a hard process-memory or
serialized report-size ceiling.
Hotspots retains its independent streaming reader, with a bounded generated-file
header and fixed-size UTF-8-validated body chunks. Findings include both potential
impact and confidence, along with their evidence source. Only high-confidence
findings meet a failure threshold.
The worker pool claims the next selected file when idle instead of assigning
fixed contiguous path groups. Each worker retains its own lazy Git reader
and thread-local cloned regular-expression search caches, sharing compiled
read-only patterns. Each batch child uses an independent 8 MiB Git delta-base
cache setting (command-local, not a repository config edit). Results and
source failures are reconciled in original target order. Scans of up to
20 files remain serial; `--threads` is an upper bound with an effective
four-worker ceiling. Admitted source versions reserve a byte-weighted
512 KiB shared active-scan budget (16 KiB minimum weight; a larger source
reserves the whole budget). A separate shared source-buffer budget of four
maximum bounded reads (4 × (2 MiB + 1 byte)) reserves before read and
shrinks to the admitted size. At parallel worker counts, source versions
at least 256 KiB use one persistent heavy AST lane; the requesting worker
waits, so it does not add another simultaneous scan. Baseline evidence is
compacted into exact identity counts before the current version is read.
These limits reduce avoidable retention without changing report ordering
or source admission. Git's active delta reconstruction, mapped pack
windows, allocator costs, regex caches, active finding materialization and
retained report records have separate costs; none of these budgets is an
RSS/address-space cap.
Filesystem discovery for hygiene and hotspots uses an iterative directory
walk, retaining pending paths rather than an open directory handle per
ancestor. Descendant symlinks and `target`, `node_modules`, and `.git`
directories are not traversed; selected Rust paths remain sorted. Discovery
errors stop the command instead of emitting a partial selection.
Filesystem selection shares a 32 MiB accounted budget across all selected
roots, covering unique selected target records and their owned path bytes
plus pending/current directory paths. Directory reservations are released
after enumeration. Exhaustion fails before scanning or report output;
duplicates do not consume additional target budget. This is separate
from Git selection and is not a process-memory ceiling.
Git metadata queries admit up to 32 MiB of stdout and 1 MiB of stderr
per command. Both pipes are captured concurrently; an overflow terminates
and reaps the command and returns exit 2 without a partial selection or
report. A failed root-probe capture is not interpreted as a non-Git
directory. These are Doctor-side capture limits, not bounds on Git's own
memory or the expanded selected-path set. Working-tree Git selection
also shares a 32 MiB accounted path/record budget across tracked and
untracked responses, initially changed manifest paths, baseline path
pairs and selected targets from manifest expansion. Metadata streams
are consumed separately rather than concatenated. Over-limit selection
returns exit 2 before scanning or reports. Other expanded Git tree and
staged metadata allocations remain separate resource costs.
The scanner selects full files in Git modes and
reads staged content from Git index blobs. All hygiene Git selectors include otherwise unchanged Rust sources
when their manifest's development-only dependency context changes; hotspots
still selects changed Rust files only. Ordinary working-tree reports review
current findings without requiring old Rust bodies to parse.

Native Rust engineering checks are implemented in Doctor's own syn AST pass:
borrowed clone/owned-conversion candidates (including immediate
read-only view chains), narrow DeserializeOwned/borrowed-input zero-copy
opportunities, Box::leak lifetime escapes,
explicit temporary Vec collection, direct JSON serialization buffers, bounded named JSON size guards for to_vec/to_string whose remaining visible scope uses only encoded byte length, and narrow JSON buffers consumed only by SHA-256 at a return boundary, front-removal and shrinking inside loops,
a narrow contains_key/insert branch pattern,
redundant collection boxing, LinkedList use, packed struct/union layout
risks, and unsafe memory/pinning operations. These are heuristic candidates, not type-resolved proofs. The
native checks do not invoke Clippy. The existing explicit Cargo-diagnostics
input remains a separate optional adapter.

Six narrow JSON reviews (named stateful SHA-256 update, a named digest
result formatted at return, a direct file-local digest helper, defaulted
serialization used as an ordinary fingerprint, checked byte count,
and casted byte count compared with a field limit)
share selected-function binding, CFG and fixpoint analysis. Selection
matches exact file-level function and method bodies without descending
into unrelated bodies or inline modules. The selected root retains its
ordinary local limits, lexical and enclosing cfg/test context. This
prevents unrelated discovery depth from hiding independent findings.
The query indexes local occurrences once per root and charges bounded source/operand
walks only for selected sinks. This remains a bounded single-use check:
unknown effects, conditional or unsupported shapes and exhausted work
can withhold the corresponding advisory. The six families admit at most
64 candidates per file in deterministic traversal order; further candidates
are not assessed by this query, but do not erase findings for the admitted
prefix. Direct non-flow reviews remain independent of this admission limit.
It does not establish general type, alias or interprocedural semantics, and the wider D03 migration
is not complete. A file-local helper call must additionally have
an unbound callee in the root's lexical binding analysis, while the
rule independently verifies its private root definition and exact digest
body. This is not general call-graph or imported-item resolution.
Direct inline JSON update into a freshly constructed
SHA-256 hasher is reviewed by the same suffix recognizer without a local
flow pass, because there is no buffer binding to resolve.
Actual build scripts also use the common selected-root query to annotate
a defaulted standard file read when the same named buffer is passed to a
standard filesystem write. This strengthens the existing I/O observation
without activating unrelated production rules or adding a duplicate.
The ordinary error review identifies a configured reqwest builder's
immediate build().unwrap_or_default() fallback when timeout or redirect
controls may be discarded; it does not infer a production failure.
Direct qualified directory enumeration followed by `filter_map(Result::ok)`
is reviewed for silently discarded per-entry errors. Discarded call.ok()
statements are instead imported from opt-in rustc `unused_results` when
a supplied Cargo diagnostic confirms an unused Option at the exact
highlighted statement; the ordinary scanner does not duplicate this lint.

Native source review also covers locally read-only Rc/Arc ownership, nested owning pointers, explicit alignment of at least 64 bytes, local fixed-width primitive arrays of at least 64 KiB, Mutex-wrapped atomic-capable scalars, and narrow read-only owned String/Vec arguments in private synchronous functions. These are advisory candidates, not layout, stack placement, atomic ordering, or ownership proofs. False sharing and actual type layout require target-specific evidence.


Additional native candidates cover large SmallVec inline storage, repeated positive-capacity scratch-buffer construction, literal range Vec growth, qualified synchronous executor entry inside async bodies, immediately awaited Tokio tasks, and task handles accumulated in loops. They do not establish actual allocations, runtime bounds, or task cancellation equivalence.

Native API and synchronization review also covers adjacent positional boolean literals, direct map_err-to-string closures, private borrowed-string dispatch over finite literal alternatives, immediate scalar inspection through explicitly spelled Tokio Mutex guards, and nested format! arguments in qualified log/tracing macros inside loops. These source candidates do not establish domain intent, cross-caller lock semantics, or measured telemetry cost.

Native type-system review also detects exact repeated simple generic bounds (including repeated lifetimes), immediate Cow::Owned/into_owned, RefCell::new/into_inner and safe Pin::new/into_inner round trips, and primitive From calls on literals explicitly of the same type. These checks do not infer whether distinct bounds, dynamic dispatch, interior mutability, or pinning are necessary elsewhere.

Native concurrency review also detects qualified unbounded channel constructors, immediate PoisonError::into_inner recovery on qualified standard lock acquisitions, runtime and OS thread construction in repeated loop regions, empty or spin-only async loop bodies, and a narrow immediate Result retry loop. These candidates do not prove absent backpressure, invalid protected state, unbounded concurrency, or lack of an operation-internal retry budget.

Native lifecycle and failure review also recognizes qualified blocking calls and explicit panic/assertion sites in Drop bodies, direct abort or by-value timeout of a qualified spawn_blocking handle, and direct ok() conversion of qualified standard filesystem results. Direct std::fs read/read_to_string followed by unwrap_or_default also reports a lost read error, including explicit root imports and actual build.rs files; other production AST rules are not enabled for build scripts. Eager fallback evaluation is imported from Clippy when requested, not scanned natively. Incompatible String-taking `map_err` functions are likewise imported only when confirmed by rustc. These are local review candidates; deferred bodies, general cancellation ownership, external deadlines and error recovery require more context.

Native iterator and transformation review also recognizes cloning before filtering, count comparisons used only for existence or for a literal
Unicode scalar maximum (literal or simple named bound), adjacent same-receiver sorts, local typed Vec sorting immediately before endpoint consumption, direct serde_json round trips, and formatted string-prefix rebuilding in loops. Intermediate Vec collection review includes direct chain/zip arguments and
direct single-space joins of Unicode whitespace tokens. It also covers a
named delimiter split immediately checked for a small fixed number of
parts when the checked branch or predicate then reads the parts. The adapter rule
also detects exact empty-token filters or standard trimming that a
whitespace split already makes redundant. These are local
candidates; iterator effects, tie ordering, conversion validation and actual
costs must be preserved. Sorting review also follows one exact private
file-local String-producing key helper from direct sort statements. Repeated
lookup review recognizes a mapped optional ID resolved with a captured
collection's position search; preserve first matching index and missing keys
when considering an index. A separate string rule reports several consecutive
literal replacements with distinct outputs, without suggesting that their
order or cascading behavior can be changed. The filter-normalization rule reports
captured option text trimmed and lowercased anew for each row in a direct
`iter().filter` closure. Row-derived terms and already-normalized captures
are not reported by that rule. JSON clone-for-status review is limited to
qualified deserialization of an explicit clone where the result is
immediately reduced to `is_ok()` or `is_err()`. It does not assume that
borrowing is always cheaper or that custom visitors behave identically.
JSON clone review also covers qualified from_value(clone) followed by
map_err/ok when a decoded result is consumed, direct or adjacent named
cloning of a selected JSON field with a same-owner fallback, and a
leading typed Option<&serde_json::Value> clone before a pure JSON kind
filter. Cloned JSON arrays immediately collected into strings or
per-element decode results are intermediate-buffer review candidates. The
iterator-only eager-cloning shape remains with default Clippy; moving or
borrowing a JSON value is a review decision, not an automatic fix.

Native memory review also recognizes directly discarded Box/Rc/Arc into_raw results, immediately forgotten fresh owners, immediate raw ownership and ManuallyDrop round trips, repeated literal byte-array zero fills, and empty or literal-only unsafe blocks. The MaybeUninit proof rule distinguishes immediate uninit/assume_init from other initialization audit candidates. These checks do not resolve allocator contracts, pointer provenance, aliasing, type validity or arbitrary ownership flow.

Native numeric review also detects direct NaN comparisons, non-integral literal unsigned division cast to float, literal arithmetic that exercises wrapping or saturation, direct count-times-size_of allocation layout products, reversed literal forward ranges in for loops, and mismatched units in qualified Duration accessor/constructor pairs. General overflow, inferred types, financial semantics, target widths and numeric precision remain owner or compiler review topics.

Native I/O and timer review also detects repeated qualified literal regex compilation, qualified writer flush in loops, direct byte iteration over freshly opened standard files, repeated Tokio interval construction, and immediate full-body consumption of direct reqwest::get responses, and a returning Content-Length preflight immediately followed by a whole-body read of an explicitly typed reqwest response parameter. The preflight does not enforce the read budget for an unknown-length body. The existing client lifecycle rule includes qualified reqwest builders in loops. Actual I/O cost, response limits, independent await ordering and connection ownership require additional context.

Native abstraction review also recognizes attribute-free private argument-free constant async functions, immediately awaited non-move constant async blocks, directly awaited boxed concrete async blocks, identical literal/unit conditional branches, and private unit-result functions with explicitly ignored inputs and unconditional Ok(()). These candidates do not establish that a future contract, recursive boxing, condition evaluation or intentional no-op is unnecessary.

Native I/O review additionally recognizes adjacent literal-URL reqwest GET requests awaited into distinct bindings, fixed-path file reads or opens in loops, qualified file durability sync calls in loops, and direct full-buffer reads on freshly opened files or connected TCP streams. File-size preflight review also recognizes explicit root imports of standard fs, adjacent returning metadata guards and whole-file reads or fresh-file reads into an empty Vec. Metadata is not a read budget. Whole-object store reads through explicitly imported, file-local typed StorageRuntime fields are also reviewed; ranged and streamed reads are excluded. Direct synchronous filesystem calls through explicit root std::fs aliases in async functions/methods are reviewed without guessing deferred closures or local shadows. The client-reuse check also covers repeated reqwest convenience get calls. These candidates do not establish request independence, file immutability, actual byte budgets or the required durability contract.

Native algorithmic review additionally recognizes repeated as_slice().contains searches, direct iterator filters using another slice for membership, clone().into_iter() before search, item.to_string() sort-key closures including flat tuple field conversions, and a narrow contains-before-push deduplication loop. A repeated lookup rule flags first-statement key searches in iterator mappings and up to three leading key searches in an ordinary for loop, optionally after a returning rejection guard. The loop shape supports simple field keys and compound equalities through zero-argument accessors without assuming their purity. The same rule reviews a leading per-item any() key membership test in a direct iterator filter; the outer element and captured collection must be distinct, and arbitrary predicates or Option filters remain unassessed. The map double-lookup review requires a matching simple key and an immediate insertion with a stable syntactic receiver. These are cost and correctness review candidates, not type-resolved complexity or equivalence proofs.

The host-specific RBAC scope review additionally detects the canonical permission gate's direct legacy Option-returning request-scope read followed immediately by persisted authorization for the same selector (`P-RBAC-SCOPE-INVALIDITY-FALLBACK`). It is opt-in contract review: a matching invalidated scope is not absence, and the checked scope lookup must propagate errors. This narrow owner shape does not judge arbitrary `RbacService` calls, deny-only reads, or general tenant/RBAC policy.

The tenant cache payload review (`P-TENANT-CACHE-PAYLOAD-IDENTITY`) identifies two previously corrected direct conversions at the host tenant cache boundary: a newly loaded tenant context converted into a positive envelope without visible local validation, and a decoded cache value returned directly or through an immediate binding without visible validation of the selector and active state. It is narrowly scoped opt-in contract review, not a proof of general cache identity, tenant isolation or generation freshness.

The host Channel authority review (`P-CHANNEL-AUTH-FACT-TENANT-BINDING`) identifies the historical unchecked admitted OAuth app projection and the canonical Channel facts builder when its recognizable AuthContext, admitted HTTP scope, or admitted user tenant mismatch rejection is missing. The check is opt-in contract review with a narrow same-tenant/app delegation scope. It does not authorize requests, prove general guard dominance, or infer a failure in unfamiliar equivalent guard formulations.

Native contract review additionally recognizes constant boolean validation/admission predicates with explicitly ignored inputs, unconditional empty lookup results, and private direct forwarding functions. Error-discarding map_err closures are imported from Clippy, not scanned natively. Ignored-input unit success review also covers narrow operation-shaped implementation methods. Intentional no-op providers, redaction, adapter boundaries and owner contracts still require review.

Native logical review also recognizes direct self-comparisons, repeated and complementary simple predicates, repeated adjacent else-if conditions, same-name branch tails, discarded validation-like call results and arithmetic, opposite result guard outcomes, immediately shadowed configuration reads, and adjacent literal assignments to the same name. These remain heuristic: custom operators, intentional recovery, unit-returning validators, configuration precedence, and general state-transition ordering require owner evidence.

Native local data-flow review additionally recognizes immediately overwritten arithmetic results, named validation results followed by unit success, discarded or named mutation results followed by unit success, guard/target mismatches, mutation before a rejecting validation on the same argument, and adjacent identical fallible mutation calls. It examines neighboring statements and bounded literal-binding gaps only; it does not infer binding aliases, receiver types, transaction ownership, compensating effects, or general control-flow reachability. Multi-step atomicity and compensation remain owner-review topics.

Native lifecycle review additionally recognizes validation decisions replaced by boolean constants, stale checks before mutation, adjacent fallible mutations of one named target across distinct receivers, immediate reuse of a transaction-named receiver after finalization, direct retries on any error, and success-shaped fields set before fallible mutations. Existing overwritten-calculation and ignored-result-before-success checks also look across at most three unrelated literal bindings; all other intervening statements stop that scan. These patterns do not establish atomicity, compensation, idempotency, resolved types or actual external effects.

Native branch and invariant review additionally recognizes direct match error-to-default/success fallback, validation-like unwrap_or(true), constant all/any predicates, filter_map closures that always discard elements, a narrow exclusive-upper-bound indexing gap, a pre-mutation clone returned after mutation, and a two-statement loop that returns success after its first mutation. Intentional fallback, predecessor return, empty-collection behavior, custom indexing, and complete multi-field validation remain owner-review topics; the checks do not infer type or domain invariants.

Native domain-invariant review additionally recognizes rejecting guards that require two missing fields simultaneously, incompatible literal range rejection, same-field identity guards, explicit identity reset during named struct update, tenant_id initialized from another identity role, reciprocal field mappings, and inverted emptiness rejection followed by index zero. These checks do not establish mandatory fields, canonical identity types, tenant query isolation, domain-specific defaults or intentional adapter contracts.

Native numerical review additionally recognizes mixed conventional time/storage suffixes, minor-unit money float casts, percentage division before float conversion, money rounding before cents scaling, direct unscaled percentage amount calculations, remaining-stock addition of consumption, unusual pagination offset operators, reversed elapsed subtraction, and checked arithmetic failure mapped to zero/default. Named roles, actual types, currencies, sign conventions and rounding policies are unresolved; intentional display conversions, signed deltas and normalized rates remain valid.

Native asynchronous and state-consistency review additionally recognizes discarded explicit async blocks, discarded inner results after a singly propagated Tokio join, event publication before mutation, repeated event publication, cache invalidation before mutation, cached predecessor values returned after mutation, resource reuse after close, and opposite collection/counter updates. These checks use direct syntax and neighboring statements only; task supervision, cancellation protocols, cache coherence, delivery guarantees and resource types require owner evidence.

Native data-integrity review additionally recognizes patch defaults overwriting existing data, explicit data resets in struct updates, zero affected-row success, discarded affected-row counts, execution of an original query after filtering a clone, double JSON string encoding, conflict on equal expected/current versions, and constant deduplication keys. These patterns do not infer DTO schemas, omission/clear policy, query authorization, database cardinality, wire envelopes or optimistic-locking contracts.

Native component-contract review additionally recognizes omitted authority/query/ordinary parameters, configuration literals, reordered or duplicated inputs in a narrow single-statement same-named direct delegation, explicit access-error to NotFound mapping, and contrasting qualified tonic status mappings. The pass does not resolve callee signatures, types, receiver-bound authority or transport concealment policy; deliberate adapters and fail-closed disclosure policies remain valid.

Local sequence checks treat outer cfg/cfg_attr statements as conservative barriers, including lookahead and literal gaps; they do not combine facts across conditional compilation. Test-only expression blocks and match arms are excluded from the Rust-pattern traversal, while cfg(any(test, feature = ...)) remains eligible for production analysis. Direct delegation counts an explicit receiver parameter as used, and Syn 3 guarded patterns remain outside the unconditional error-mapping rules.

Nested conditional returns do not establish unconditional guards or first-item loop exits. Local Rc/Arc read-use review omits candidates whose complete remaining block exceeds 64 statements or contains an unresolved conditional boundary; it never reports from an incomplete suffix. Specific cache invalidation ordering takes precedence over the generic partial-mutation candidate for the same pair.

Use `--only-new` with a Git base to gate new source findings and keep the
ordinary diff report available for reviewing existing findings.

[Coverage](docs/README.md#checking-catalog-coverage) lists every pattern in the
catalog with its source, compiler, or owner review status.

Cargo capture admission bounds individual JSON records (4 MiB), retained
unique source-verification observations (100,000 and a 32 MiB evidence
budget), and cached alias paths. Exact duplicate witnesses are coalesced
before retention; conflicting source spans still fail verification. Expanded
compiler findings have a separate 32 MiB accounted budget per selected source,
including repeated report paths, full source content, messages, fixes and
compiler codes. Duplicate report locations are charged only once, after span
verification. Exhaustion rejects the entire report before output, including
summary-only and filtered runs.
Selected highlighted Rust fragments use the same bounded syntax admission
before parsing. Over-limit or malformed capture input returns exit 2,
without writing a partial report.

Pass `--cargo-diagnostics FILE` to include selected rustc and Clippy findings
from a Cargo JSON capture of the working tree. Selecting any compiler rule
with `--rule` requires that file. Doctor reads the capture without running
a build. Temporary format! appends are compiler-owned via the opt-in
`clippy::format_push_string` diagnostic. Scalar mutex review imports opt-in
`clippy::mutex_atomic` and `clippy::mutex_integer`; type-only declarations
are not a synchronization defect. See the [capture workflow](docs/README.md#importing-cargo-diagnostics).

`hotspots` ranks Rust files by line count and labels test files. Generated
and vendored files are counted separately in the exclusions. Use `--json`
for a machine-readable ranking. File size is a review signal. Only the first
20 physical lines are retained for generated-file classification, with a
2 MiB byte limit. An oversized header returns exit 2 without a partial
ranking. The remaining body has no full-source byte or line limit; its
UTF-8 is checked through EOF in fixed-size chunks, even for generated files.

The library exposes `scan_source`, `Finding`, `Severity`, `Confidence`, `Evidence`,
and the CLI entry point `run`. See [the local contract](docs/README.md) for
selection, reporting, and verification details.

## Opt-in pagination offset review

`pagination-review` examines one named inherent Rust method and returns
advisory evidence for unchecked pagination multiplication. It is separate
from `hygiene`, its finding catalog and its CI gates. For example:

```sh
cargo xtask doctor pagination-review \
  --path crates/modules/rustok-payment/src/services/payment.rs \
  --owner PaymentService::list_collections \
  --input input:ListPaymentCollectionsInput \
  --dto crates/modules/rustok-payment/ports/src/dto.rs \
  --json
```

Use in-workspace relative Rust file paths. For a method reading its own
pagination fields from `self`, omit both `--input` and `--dto`; the DTO
then must be in the same file as the method. Otherwise supply both and
verify that the named parameter actually refers to the supplied owner
declaration. The command does not resolve imports or infer Rust types.

The optional JSON includes the source line, zero-based byte range and
modeled factor bounds (decimal strings to retain full `u64` precision).
A `review-candidate` or `no-candidate` report exits successfully; invalid
input or unavailable analysis returns exit code 2. No candidate is not
proof of a safe offset. The command does not apply fixes, support patch
output or establish database range or endpoint reachability.

## Known Limitations / Pending Implementation

- Active worker, allocator, thread-stack and Git process costs remain outside
  the completed-report retention budget. The isolated 384 MiB address-space
  stress replay was controlled at one/four workers; the former higher-worker
  ceiling could exhaust that limit even on clean input. The current
  four-worker ceiling and command-local Git cache setting reduce measured
  memory pressure, but do not guarantee a particular address-space limit.
  Use lower `--threads` values in constrained environments; aggregate
  retention is not a hard process-memory quota.

Imported findings cover the selected files and the build's active targets,
features, and enabled lints. The input provides the lines of emitted diagnostics
only. Run a fresh capture from the exact working tree when gating changes.
Owner-aware data flow, dependency policy, API compatibility, and evidence from
runtime or mutation tests remain separate verification steps. The local ownership
checks do not resolve aliases, macro uses, caller contracts, or escaping borrows;
actual stack and cache behavior remain outside the AST scanner. General async
mutex guard lifetimes, generic abstraction cost, Deref intent, Default domain
invariants, dynamic dispatch hotness, CPU-bound workload cost, and error type
erasure across owner boundaries remain owner-review topics.
