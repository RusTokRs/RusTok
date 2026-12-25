# RusToK Doctor contract

`rustok-doctor` owns complementary RusToK-specific hygiene diagnostics
and their finding model. It provides a reusable library and a standalone
binary. `xtask` delegates its `doctor` command to the same library.
Doctor supplements the Rust analysis ecosystem; it is not a replacement
compiler, general-purpose static analyzer, or exhaustive security
verification tool. Established tools (rustc, Clippy, dependency checkers,
security scanners and verifiers) can run independently; importing their
reports is optional and not a requirement for Doctor operation.

The [implementation plan](implementation-plan.md) owns the conditional
work sequence, current checkpoint and remaining verification. Its
[ecosystem scope decision](implementation-plan.md#scope-decision-complement-the-ecosystem--2026-12-24)
requires demonstrated gaps in relevant existing tools before native
extensions. This contract describes shipped behavior only; proposed
broader data-flow and security-engine capabilities or external integrations
are not yet active. The security review described below is a filtered
projection of existing diagnostics, not a new analyzer.

## Checking catalog coverage

Run `cargo xtask doctor coverage` from the repository. Use `--json` for
a mapping by pattern ID and counts for source checks, Cargo diagnostics, and
owner review. Coverage reads the working-tree hygiene catalog and reports
whether every implemented diagnostic has a heading or a first-column pattern
ID in a catalog table; a prose reference alone is not an entry. Headings
require complete pattern-ID tokens; a first-column ID must be bare or
enclosed in a balanced pair of inline-code backticks. Partial IDs and
unmatched table-cell backticks do not count. Headings and table rows
inside top-level fenced code examples do not register entries. Catalog
table rows require the repository's explicit outer pipes and a contiguous
header and matching delimiter row; detached rows after blank lines or
prose do not count. This is a narrow catalog convention, not a general
Markdown parser. A missing catalog entry
for an active rule returns exit code 2. Both ordinary and security coverage
admit at most 8 MiB of working-tree catalog text through Doctor's bounded
regular-file reader and at most 100,000 distinct documented pattern IDs.
Repeated valid IDs count once; the inventory limit is separate from the text
byte limit. An oversized, over-limit or invalid UTF-8 catalog returns exit 2
before report output; no truncated inventory is reported. Both projections
validate the same inventory and derive their counts from it; the classified
coverage report does not materialize a second full ordinary report.
Source and compiler
findings still require the evidence applicable to their actual scope.

The [verified compiler overlap register](../../../../docs/standards/logic-hygiene-patterns.md#verified-compiler-overlap)
records which source shapes Clippy or rustc already check and links to the
RusToK replays. Check it and relevant independent tools before adding or
expanding a native rule. Do not duplicate a finding already owned by
another tool.

## Security review projection

`doctor security` (standalone or `cargo xtask doctor security`) selects
the explicit primary security families in the executable rule catalog.
The current map contains 56 source diagnostics and one optional compiler
diagnostic. `doctor coverage --security [--json]` lists classified IDs,
source/compiler ownership, primary family, conservative evidence level,
static observed-pattern description, review guidance, and whether they
are contract-review only. The security coverage report also includes a
deterministic primary-family summary: source, compiler, contract-review,
potential-vulnerability and review-candidate rule counts. JSON exposes
these as `families` and the excluded executable counts as
`unclassified_source_rules` and `unclassified_compiler_rules`, alongside
`unclassified_owner_review_patterns`. The selected and excluded counts
reconcile exactly with the ordinary catalog. These are counts of rules,
not findings, risks, proof or code coverage. All other executable and
owner-review entries remain outside the selection, not certified safe. Library callers
can use `security_family(pattern_id)` or `security_profile(pattern_id)` on
existing findings; nothing changes the core scanner or findings returned
by the library.

Security uses the same file/crate/all-modules/all, staged/changed/diff,
`--only-new`, threading and selection pipeline. It includes classified
contract-review observations even without `--include-contract-review`.
The existing `--rule` and `--ignore-rule` behavior intersects the
classification; a selected rule outside the security map is rejected.
Optional compiler evidence can be imported with `--cargo-diagnostics`,
subject to existing source verification and snapshot restrictions.
`--rule` remains focused advisory reporting only. The security command
defaults to the ordinary hygiene target when no selector is supplied.

JSON output has `scope: "security_review"`; its finding metadata, ordering,
severity/confidence, evidence and baseline multiset comparison retain the
existing contracts. Baseline matching uses the original evidence before
redaction. Text, JSON, CSV and Markdown are supported; the security
projection replaces source snippets and dynamic cause/fix text with a
fixed omission marker and a static, rule-specific review message. The
profile's `evidence_level` is a conservative rule-level classification:
`potential_vulnerability` when the recognized pattern could indicate a
defect if unresolved context confirms it, and `review_candidate` for
hazardous operations, ambiguous or potentially intentional contracts.
It is not a finding-specific proof: a rule can emit multiple variants,
and the unchanged finding name, location and producer distinguish them.
No current profile asserts confirmed defect or exploitability. The static
`observation` and `review` describe the recognized rule and the owner
verification/remediation to perform, not captured source or an automatic
fix. Security JSON additionally provides a `security_rules` object keyed
by the distinct IDs in the final filtered findings (empty when none);
the values match the profiles in `coverage --security --json`.
Ordinary hygiene and coverage JSON omit these new fields. Displayed
paths keep location metadata while escaping control/bidirectional
characters and spreadsheet formula prefixes. Literal backslashes and
leading apostrophes are escaped too, so different source names do not
collapse to the same displayed location; incomplete analysis messages
are also redacted. Execution failures do not echo potentially
sensitive scanner details in security mode. No raw source excerpts,
compiler message strings or patches are emitted by this projection.
Paths are still location metadata, so protect reports appropriately.
`--suggest-fixes`, `--patch` and `--github-annotations` are unavailable
for security review.

By default the projection is advisory, so findings alone return 0. An
explicit `--strict` or `--fail-on` gates only high-confidence classified
code-quality findings at the selected threshold (exit 1); contract-review
findings remain visible but nonblocking. An incomplete gated scan or
failed imported build returns 2; ordinary operational error semantics
are preserved. Existing hygiene without security is byte-compatible,
including the legacy coverage report and its separate contract-review
gate restrictions. A clean security review does not demonstrate absence
of vulnerability. Neither security evidence level establishes exploitability,
regardless of severity or confidence.

The `P-RUST-CREDENTIAL-ERROR-AS-DENIAL` advisory distinguishes a
completed negative credential match from unavailable verification. It
recognizes direct adapters of RusToK's fallible password and OAuth
client-secret verification APIs that collapse every error into a fixed
denial or negative boolean. Explicitly classified operational errors,
legitimate input parsing and unrelated verifiers are outside this source
shape. Keep internal error classification without disclosing sensitive
authentication information; the rule does not prove a deployed defect.

The existing `P-RUST-MATCH-ERROR-FALLBACK` advisory is also selected by
security review. In addition to its established literal/default fallback
shapes, it detects a direct `Ok(Some(...))` success arm paired with
`Ok(None)` from an unclassified error (including direct returns).
It also recognizes a lookup-shaped call converted via `.ok()` at a direct
or immediately adjacent `let Some(...) ... else { return Ok(None); }`
boundary, or in a direct `Ok(...)` wrapper. Standalone Option conversion,
input parsing, explicit error propagation, and intervening operations are
not treated as successful absence by this selector.
An operational failure is not proof of an absent entity; explicit
missing-entity handling, typed error propagation and intentional
observed recovery remain distinct. It is nonblocking and does not
establish that any particular error is reachable in production.

The `P-RUST-OPERATION-ERROR-AS-NOT-FOUND` advisory addresses a
different error translation from the existing explicit access-denial
concealment advisory. A direct lookup, visibility or recognized I/O
operation may fail for reasons unrelated to absence; mapping every
failure to a missing-entity error can erase operational evidence.
Only narrow direct mappings or a sole explicit missing-entity return
after an unclassified error check are selected. Actual types, reachable
failures and owner privacy policy remain subject to review. It is
nonblocking and does not require publicly exposing error details.

The `P-RUST-GRAPHQL-INTERNAL-ERROR-DISCLOSURE` review recognizes a
direct raw error binding in the public message of the RusToK
`GraphQLError::internal_error` helper, or a standard GraphQL error
constructor with a visible internal error variant or conventional
SeaORM query source. The INTERNAL_ERROR extension is a classification,
not a redaction mechanism. A stable user message, a classified
error adapter or a generic domain error without visible internal
provenance is not selected by this shape. Review the actual response
contract rather than assuming that every error string is sensitive.
The same ID also reviews a two-statement GraphQL adapter that explicitly
classifies a matching typed `Database(_)` variant as INTERNAL_ERROR or
INTERNAL_SERVER_ERROR, then returns an identified error constructor
using the whole original error's `to_string()` and an identified
`ErrorExtensions::extend_with` closure setting exactly that code.
An immutable adjacent code binding and the same error identity are
required. Dynamic code selection, additional transformations, unrelated
constructors and generic Storage or other owner Display policies are not
inferred by this whole-error selector.
At the exact Profiles GraphQL query/mutation owners, the typed
`map_profile_error` adapter also materializes the whole Display into
an adjacent immutable alias and classifies `ProfileError::Database(_)`
in a direct match arm (including an unguarded grouped OR pattern).
Forwarding that alias to the canonical `GraphQLError::internal_error`
still exposes the backing diagnostic. Require canonical owner imports,
unambiguous types and the explicit database alternative. Fixed messages,
ordinary validation/absence classification, guarded cases and other
owners are excluded.
The exact Pages `map_pages_error` and `starter_error` adapters additionally
match the typed PagesError's literal wildcard `PAGES_OPERATION_FAILED`
code and the same raw-message plus code-extension structure. Its Database
Display retains the backend diagnostic. This exception is restricted to
those verified owner adapters, not all wildcard operation-failed codes;
the artifact audit and repair adapters with fixed public messages remain
outside the selector. The Pages scenario-baseline, site-symbol and layout-template GraphQL owners additionally review direct or explicitly bound services constructed from the typed context database. A success-only Result::map does not redact PagesError; arbitrary aliases, unrelated services, JSON serialization and transformed messages are excluded. The Pages domain query also checks the typed PageService database/event-bus constructor, public-list helper parameters, the two canonical slug-read alternatives, the raw page lookup catch-all and the typed published-artifact cache builder. Explicit not-found/public-forbidden concealment remains distinct from raw backing failures.
At the canonical AI query, mutation and subscription owner roots, the
same ID also recognizes direct awaited `crate::AiManagementService`
calls to the reviewed AiResult-returning methods, with their visible
argument counts, immediately mapped to an error message from the raw
bound failure. AiError can retain database, runtime, provider and
transport diagnostics. The structured policy PortError code, explicit
bounded messages, unrelated validation calls and deferred closures
remain distinct. The exact AI assignment query also admits the adjacent immutable Result of the two assignment-list branches, immediately forwarded to the same raw error constructor before its success-value collection. No general call-target or local-result flow is inferred.
At Newsletter's canonical query and mutation roots, the same rule reviews the explicitly typed NewsletterGraphqlRuntimeData Arc, owner-local SubscriberService/CampaignService construction and immediately following reviewed NewsletterResult call. The exact GraphQL prelude and DTO owner glob are admitted; arbitrary imports, shadows, other services and deferred or interposed work are excluded. The confirmation mapper retains only the static InvalidConfirmation message and uses a fixed fallback for backing failures; it remains a clean control.
At Messenger's canonical GraphQL query and mutation roots, the same
review separately recognizes the immediate next statement after a
visible MessengerService constructor or the typed GraphQL runtime-data
service binding, including the exact same-type device-key builder
branch and the direct message-pagination alternatives. Reviewed
MessengerResult methods must have the expected argument counts and
receiver; the raw GraphQL message conflicts with the sibling HTTP
adapter's bounded Database/Internal messages. Unknown or shadowed
receivers, intervening statements, deferred bodies, E2EE registry
validation and explicitly safe messages remain outside that selector.
The canonical Alloy query and mutation roots also select direct
storage/execution-log operations returning ScriptResult through the
single immutable scoped runtime local, with the explicit GraphQL
context and owner helper. A direct success-only Result::map or the
two direct execution-history match branches can preserve that error
source; the explicit Err binding of a direct storage result is also
reviewed. Unknown calls, ambiguous local bindings, deferred bodies,
the redacted AlloyAuthoringError/cron review error and statically safe
messages are not inferred as this owner flow.

The `P-RUST-HTTP-INTERNAL-ERROR-DISCLOSURE` advisory applies the same
public-message distinction to the canonical `rustok_web::HttpError`
internal/explicit HTTP 500 constructors and visibly transparent local
wrappers. It checks direct error bindings, direct format interpolation
and an adjacent string alias of the matched failure. The 500 status and
code do not redact the JSON message. File-local Axum response types
are also selected when their visible constructor stores the explicit 500
status and raw message and the IntoResponse implementation passes the
message directly or through a single envelope with identified Serde
serialized fields. The same ID also covers a file-local typed RusToK
backend error mapper returning Leptos `ServerFnError`, if an identified
default HTTP `#[server]` endpoint returns that mapper through a direct
`.map_err` tail (including an explicit SSR/non-SSR branch pair). The
standard server-function error encoder retains the raw message in the
HTTP 500 body. Only a matching conventional internal variant, a direct
raw argument or its formatted diagnostic, and the canonical Leptos
prelude are selected; generic `ServerFnError` and custom encoders,
unreturned intermediates, ordinary validation and classified messages
remain outside the selector. Custom redaction, unmodeled carrier
projections, ordinary non-500 validation/conflict responses and
arbitrary strings are not inferred.
The exact Search admin SSR owner also reviews its whole rustok_core::Error mapper when the default server endpoint immediately propagates a reviewed direct database-backed Search result with ?. Only the canonical local DTO mapping glob and noncompeting explicit context imports are admitted; unknown services, discarded or deferred results and safe mapped messages remain excluded. The same exact admin owner reviews direct `.map_err(ServerFnError::new)?` on qualified `SearchSettingsService::load_effective` (`DbErr`). The exact Search storefront SSR owner reviews its shared `server_error(impl std::fmt::Display)` only when a qualified `execute_audience_eligible_search` CoreResult immediately propagates through it. Neither generic Display mappers nor arbitrary extractor/validation errors are inferred. The exact AI admin SSR owner likewise reviews its shared Display mapper only when a reviewed qualified `AiManagementService` AiResult immediately propagates. Its canonical `rustok_auth_ui::ui::leptos::AuthorizedBrowserClient` is admitted as client-side request metadata, not a change to the default HTTP error encoder. GraphQL and SSR share the reviewed service-method arity table; arbitrary client/codec overrides remain excluded. The exact Region admin owner also reviews direct `ServerFnError::new` on database-backed `RegionService` calls through the verified local immutable service constructor and, for detail, its typed file-local helper directly returned by a default SSR endpoint. The known list success-projection chain preserves immediate error propagation. No arbitrary local type inference or call graph is implied. The exact Brand admin owner reuses the local immutable service proof, requires the canonical `BrandPort` import returning BrandResult (not the sanitized public port), and reviews raw `map_err` closures on direct reads or the three visible returned command-match arms. Only the documented constructor/builder chain and reviewed method arities are admitted. The exact public Pages host-route SSR adapter additionally reviews four database-backed owner-result paths: the Tenant fallback lookup, explicit route/page match fallback returning raw errors, and artifact-existence closure. The local route service and imported constructor/arity proofs are bounded to the visible locale loop and fallback block; deliberate not-found/conflict/forbidden projections are not flagged. The exact public Profiles SSR adapter reuses the explicit raw returned-error match selector when the canonical ProfilePresentationService audience constructor, social/taxonomy builder chain and reviewed handle-lookup arity establish the owner result. Intentional not-found/privacy concealment is not a raw-error finding. The exact public Pages data and Navigation active-menu SSR adapters additionally reuse the canonical tenant fallback proof. Pages reviews its immutable PageService public slug/list reads and the published artifact cache builder in the visible selected-page branch. Navigation reviews the returned active-menu match's raw remaining error, not the deliberate missing-menu/locale projection. All calls require reviewed imports, constructor/arity and visible immediate propagation.

The `P-RUST-CREDENTIAL-FORM-REDIRECT` review recognizes a visibly
configured reqwest client on a file-local typed owner whose fixed HTTPS
POST sends a configured authentication credential in a direct form.
The default redirect policy may replay form bytes on HTTP 307/308;
a default-client fallback can also drop an otherwise explicit policy.
Only bounded direct construction, field/form bindings and standard
redirect policy shapes are considered. An explicitly non-redirecting
client without permissive fallback, unknown/custom policies, arbitrary
URLs and transformed forms are outside this selector.

The stable rule ID also covers the exact core SIEM JSON webhook owner
as a second destination-authority witness. Its typed exporter stores a
visible reqwest client and serializes the typed AuditEvent batch before
the direct POST/JSON/send; only the recognized optional authorization
and extra-header builder steps may intervene. Redirect replay can carry
the JSON body and nonstandard credential headers to another authority
even though reqwest removes standard Authorization on authority changes.
An explicit no-redirect policy without a default fallback, unknown
client or payload flows, and unrelated JSON senders are not candidates.
The rule does not infer deployed SIEM or arbitrary URL taint.

The `P-RUST-MANAGED-CHILD-AMBIENT-ENVIRONMENT` advisory recognizes
a directly constructed std/Tokio managed child whose executable and
explicit environment map are sibling fields of a config parameter, and
whose builder sets a matching configured credential before a visible
direct spawn. Only bounded non-escaping builder steps and simple
builder-only conditional branches are considered. Clearing the
environment, ambiguous command identity, unknown helpers, aliases,
unrelated command configuration or mismatched cfg predicates stop the
proof. An explicit map alone does not clear the parent's environment;
verify the owner deployment and allowed inputs rather than treating
every ordinary subprocess as a security failure.

The `P-DEBUG-CONFIG-SECRET-REDACTION` review checks documented host
settings/database/JWT, Cache deployment settings, Iggy runtime and connector
settings, Storage configuration, Auth GraphQL/bootstrap/REST credential
types, and Security policy domain, update input and persistence model
CAPTCHA secret fields (including historical owner shapes for baseline scans).
The public CAPTCHA site key is not selected. Auth's client-side form
request DTOs and the cookie session response are also selected at their
explicit source owners. The client session, admin API request context,
create-user password and issued invite token have existing redacted
formatter controls; the rule checks those fields without warning on
their intentionally visible non-secret metadata. No browser logging or
wire serialization is inferred. It detects
direct Debug derives on recognized raw fields and direct raw forwarding in
the single-expression formatter builder chain. The connector's opaque
acknowledgement enum also checks its historical consumer ID/current
delivery nonce, including direct forwarding from a recognized match arm.
The core SIEM webhook configuration is reviewed at its exact owner for
raw destination URL, authorization header and static extra headers
(including `HashMap<String, String>` for that field only). Outer
SecurityConfig/SiemConfig wrappers are not separate findings.
Installer's `SecretValue::Plaintext.value` is now reviewed at the
direct enum owner, including direct custom match-arm forwarding.
It carries database URL or administrator password material nested in
the installer plan. Reference locators and outer plan wrappers are
not separate findings. The owner seed request password and optional
demo customer password fields are also checked; existing static or
configured-state redaction remains valid.
This is an advisory owner-contract check before any actual log sink, not
a general diagnostic taint detector. Nested redacting owners are checked
independently rather than warning on an outer wrapper. Redacting wrappers,
unrelated types, conditional declarations, aliases, shadowed/multi-statement
builders and other formatter flows remain outside this narrow source review.
See the canonical catalog for precise owner contracts and limitations.

Separately, `P-BOUNDED-OWNER-FACTS` reviews the exact core SIEM
webhook diagnostic owner: raw configured URL in the startup and
send-result logs, and the direct request error retained by reqwest
alongside batch counts. Require the owner configuration/exporter
types and visible match/source shape, canonical tracing macro, and
short direct field expressions. URL-redacted and bounded error
facts are clean. This does not infer generic secret logging or
whether SIEM is enabled in a deployment.

The existing `P-UNBOUNDED-ALLOC-OOM` resource check additionally
recognizes the SIEM audit processor's configured batch length:
`SiemWebhookConfig::batch_size: usize`, selected from the Webhook
variant with only `.max(1)`, immediately used for a typed
`Vec<AuditEvent>` capacity. Require that exact owner and local
allocation shape (including the known exporter initialization).
A bounded clamp, intervening validation, unrelated vector or
noncanonical owner is outside this candidate. This does not infer
generic configuration taint or a deployed denial of service.

The distinct `P-SIEM-AUDIT-RETAINED-SENDER` advisory reviews the
same audit processor's channel ownership, not allocation. It requires
the canonical bounded Tokio channel's paired typed logger/receiver
constructors and the by-value receive loop preceding final batch
flush. Its owned logger keeps a sender alive, so producer-drop EOF
cannot arrive without explicit release or closure. Alternate shutdown
flows, opaque macros or owner uses and unrelated channels are excluded.
The check does not infer a deployed SIEM configuration.

The cryptography family includes two advisory Auth owner contracts:
`P-AUTH-PHC-REHASH-DIMENSIONS` detects the recognized password rehash
classifier when its canonical cost predicate omits the salt or digest
strength target. `P-AUTH-REFRESH-RNG-FAILURE` detects the historical
panic-capable OS RNG operation in the canonical 32-byte refresh-token
generator. Both recognize narrow supported owner shapes and abstain
on alternate control/data flow. No general cryptographic safety,
entropy or password strength proof is claimed; established ecosystem
scanners continue to run separately.

The filesystem family includes `P-MOUNTED-SECRET-READ-BOUNDARY`, a
nonblocking review of the canonical mounted-secret owner. It recognizes
a direct path reopen following the known canonicalization/containment
sequence, or a direct owner descriptor read without its enforced
maximum-plus-one boundary (including a cap exactly equal to the accepted
maximum, which cannot distinguish truncation). It does not prove path
containment, special-file safety or platform-specific descriptor behavior.
Alternative flows and the separate non-Unix open fallback remain owner
review. This complements independent generic path-injection and resource
analysis.

## Selecting files

Run commands from the repository root. With no target option, Doctor inspects
`crates/modules`. When invoked from a subdirectory, it inspects that directory.
Select a single Rust file or directory with `--path`, one
or more comma-separated crate names with `--crate`, all modules with
`--all-modules`, or `crates/`, `apps/`, `ops/`, and `xtask/` with `--all`.
Unknown and ambiguous crate names return exit code 2. Ambiguity diagnostics
list at most ten sorted paths and the exact number of additional matches;
exact and rustok-prefixed names still take priority over substring matches.
Cargo workspace
resolution runs offline metadata without dependencies, admitting at most
32 MiB of stdout and 1 MiB of stderr. Both streams are drained concurrently;
a failed or over-limit capture rejects crate selection before reporting.
These limits bound captured output, not Cargo runtime or process memory.
The combined package inventory, including standalone manifests outside
the workspace, admits at most 32 MiB of accounted package-directory
paths, names and record slots. Decode Cargo package records directly into
the bounded inventory rather than a separate decoded array; plain package
names and manifest paths borrow the capture, and escaped JSON strings are
decoded only for the current record. Standalone packages share the remaining
budget. Identical entries are charged once;
conflicting names for one directory or an over-limit inventory fail
crate selection before source reading.
Filesystem discovery
shared by hygiene and hotspots walks pending directory paths iteratively,
closing each directory before opening the next. It does not follow
descendant symlinks or descend into `target`, `node_modules` or `.git`.
Explicitly selected roots keep their existing semantics. Results are
deduplicated and sorted by path; directory and entry errors are operational
failures with path context, not omissions. Directory depth no longer
multiplies open directory handles or recursive call frames. A shared
32 MiB filesystem selection budget charges each unique selected relative
(or explicitly absolute) path and target record, as well as each pending
directory path and slot until enumeration finishes. The budget spans every
root of `--all` and multi-crate scans. Over-limit selections return exit 2
before source reading or report writes, not an incomplete selection.
These are accounted path/slot sizes rather than exact allocator overhead;
Git selection and expanded Git metadata have separate admission concerns.
Hygiene workers dynamically claim the next file when idle, using a lazy Git
batch reader per worker and thread-local cloned regex handles that share
compiled read-only patterns but avoid contended search state. Reports preserve the selected target order, and
a target-specific failure is chosen by that order rather than completion
timing. Up to 20 files are scanned serially; larger selections use at most
the requested `--threads N` and a four-worker ceiling. Actual admitted byte
length chooses the active source weight (minimum 16 KiB, total budget
512 KiB; larger sources occupy it exclusively). Versions at least 256 KiB
use a single persistent heavy AST lane in parallel mode; the requesting
worker remains blocked on that result. This limits simultaneous lexical/AST
work and confines heavy thread-local allocations without extra Git size
queries. An independent shared buffer-payload budget reserves four maximum
bounded source reads (4 × (2 MiB + 1 byte)) before any worker opens a file or
reads a Git blob. Successful reads shrink their reservation to the admitted
source length with a 16 KiB floor. The reservation remains held while
waiting for AST admission, scanning and handing off a result; the baseline
buffer is discarded before reading the current version, and any retained
patch source transfers to the separate report-retention budget before
releasing its buffer reservation. Skipped inputs and errors release by RAII.
The active AST admission is unchanged; small reads can release unused
capacity immediately. D09 measured higher per-thread memory at 8/16/32
workers and selected the conservative four-worker ceiling for this
quality-scope implementation. A requested count is an upper bound. These are payload/work
bounds, not a hard process-memory ceiling: allocator capacity, regex caches,
Git child processes, thread stacks, transient findings during baseline
comparison and retained report evidence remain separate costs. Serial mode
does not create a heavy lane.
Target options are mutually exclusive: combining selectors returns exit code 2
instead of silently choosing one. `--strict` and `--fail-on` are also exclusive.

The Git selectors examine full files. `--changed` selects tracked changes
relative to HEAD and untracked files. `--diff REF` selects tracked changes
relative to a commit and `--staged` reads the staged blobs, even if the
working-tree files have since changed. Staged hygiene also selects unchanged
index Rust sources whose nearest manifest context may have changed through a
staged Cargo.toml addition, removal or dev-only dependency change. An unchanged
nested manifest shields its sources; version-only dependency edits do not
expand the scan. Staged hotspots still ranks only changed Rust files. Git
selectors require Git. Each non-batch Git metadata command admits up to
32 MiB of stdout and 1 MiB of stderr, including NUL-delimited path records.
Capture both streams concurrently to avoid pipe backpressure deadlocks;
overflow stops and reaps the command, returning an operational error
without parsing a partial response. NUL-delimited metadata must contain
complete nonempty records; a missing terminator or empty field rejects
the response rather than shifting or silently dropping fields. Report-output
preflight applies the same framing check to the tracked-file listing.
An empty response is valid and literal path bytes are preserved. Baseline tree selection
ignores symlinks and Git links to submodule commits, even at Rust source or
Cargo.toml paths; they cannot supply old source or manifest blobs.
Baseline tree, staged index and working diff record paths borrow their
bounded captures during selection; retained entries and rename pairs are
copied after admission. Staged manifest changes
still read the necessary old and new manifest blobs to compare context.
A root probe can fall back to the
working directory when Git is unavailable or returns a nonzero status,
but not when its output capture failed. Each lazy `cat-file --batch`
child sets `core.deltaBaseCacheLimit=8m` for that command only, including
readers used for manifests and hotspots. This bounds Git's configured
delta-base cache allowance per child without modifying repository or
global settings. It is not a limit on Git's active reconstruction,
mapped pack windows, process RSS or unbounded streaming hotspots body
size. Aggregate selection storage and expanded metadata structures are
separate costs; Git blob reads retain their existing independent framed
limits.
Working-tree `--changed` and `--diff` selections admit up to 32 MiB
of accounted paths and records across tracked and untracked observations.
The hygiene comparison also charges initially changed manifest paths,
baseline current/previous path pairs and additional selected targets
during manifest expansion. Unique target paths are charged once, and
the initial pair charges remain through baseline mapping. Both working
selectors release the first raw response before requesting untracked
paths; no concatenated Git output is retained. Exhaustion returns exit 2
before source scanning or report writes. Small baseline selections first query the exact old source paths, their
manifest ancestors and changed manifests (up to the existing 128-path/8 KiB
pathspec bound). A version-only manifest edit does not trigger a full-tree
lookup. A broader listing is needed when dependency context changes or
the pathspec bound is exceeded; the narrow capture and retained manifest
records are released before the wider query. Within a listing, retain
actual baseline manifest records, explicitly requested old source blobs and
unshielded expanded sources only, rather than building a full duplicate Rust
path/target map. Nested baseline manifest boundaries are checked against
actual path ancestors with set lookups, not by comparing each directory
against every affected manifest directory. The same working selection budget
charges those records,
affected directories, borrowed requested/boundary slots and additional
baseline pair/map allocations before retention. The per-command raw Git
capture limit still applies to a necessary broad listing; it is not a
promise that arbitrarily large Git trees are admissible.
Staged selection uses the same 32 MiB
accounting limit for unique final target slots, paths, blob identities,
affected directories and actual manifest boundaries. It retains each source
path only once while sorting and deduplicating; the path key becomes the
final target. Raw staged diff records are consumed without an intermediate
record vector and released before independent index enumeration. For staged
manifest expansion, enumerate the actual boundaries first and admit only
unshielded source targets during a second pass over the same captured index.
There is no retained vector of shielded source candidates. The staged
manifest-context lookup separately accounts the live target vector, borrowed
sort slots and retained manifest-key/target records. Exhaustion is an
operational error (exit 2) before source scanning or report writes, not a
partial selection. These limits account payload and record sizes rather than
all allocator overhead, Git subprocess or process RSS.
All Git selectors reject unresolved index stages for Rust sources and Cargo manifests
with exit code 2, even when the working file matches the comparison commit.
Resolving the file content alone is not sufficient; the index must be resolved.

Before recursive Rust parsing, a common input guard caps physical
delimiter nesting, active recursive punctuation and active recursive
expression tokens at 128 each outside masked comments and literals. The
second budget covers visible nested angle candidates, operator/method
chains, recursive function-pointer return types (one count per `->`) and
nested binding patterns (`@`); it conservatively counts ambiguous angle
tokens without resolving Rust types. The third covers plain `=` assignments
and exact `if`, `return`, `break`, `yield`, `as`, `become` and `box`
keywords, including flat else-if, cast, tail-call and box-pattern chains.
Parser-supported unstable syntax is not a validity claim. Compound assignments
are already accounted for by punctuation; equality, match arrows (`=>`)
and raw identifiers are not plain assignment/keyword tokens.
Independent statement and operand boundaries reset their respective
counters, while unmatched angles persist across commas. Attached identifier!
macro token trees remain subject to the physical depth limit, not the flat
expression punctuation or keyword count. Ordinary hygiene retains lexical observations
and reports the file as incomplete; strict/threshold gates return exit 2.
The selected pagination review applies the same guard to both source and DTO
files and rejects an over-limit review with exit 2. This does not prove all
forms of Rust parser recursion bounded.

Hygiene full-source admission caps each current, staged or baseline Rust
version at 2 MiB and 65,536 lexical lines (including a trailing empty line).
A rejected version is not parsed, partially scanned or used to validate
compiler diagnostics. JSON `ast_parse_failures` retains its existing
schema and marks this case with the optional `lexical_skipped: true`;
strict and threshold gates return exit 2 and the remaining selected files
retain their normal findings. Cargo-diagnostic import also returns exit 2
when an unadmitted current file prevents span verification, without
discarding valid imports from admitted files. Source-read I/O and invalid UTF-8 errors
remain operational failures. Required Cargo manifests use a 1 MiB read
limit and cannot establish dependency context when over limit. A malformed
or over-limit historical manifest in a current-only comparison still
selects affected sources for review. Hotspots uses its separate streaming
source reader without the hygiene full-source cap; only the retained
generated-file header is byte-bounded. Both working-tree readers check for
a regular file before opening it and validate the opened handle. This
preflight preserves explicit paths to regular files and does not lock
the filesystem against concurrent replacements.

Loaded manifest contexts are keyed by their directory, so nearest-context
lookups borrow existing ancestor paths without constructing manifest filenames.
During context loading, uncached ancestor paths reuse a single temporary
manifest-path buffer rather than allocating a new path for every lookup.
The required manifest context cache admits at most 32 MiB of accounted
records and owned text across current and baseline loading. Charge each
manifest directory key, dependency-set slot and normalized dependency name once
per snapshot; charge borrowed directory-reference slots for missing
working-tree ancestors while the negative cache is live. The ancestor
path bytes already belong to the selected targets and are not cloned
into the cache. Release its reservations before loading the other
snapshot. Execution takes ownership of the accounted current baseline
selection rather than cloning it; historical manifest loading borrows
target records directly from the baseline map. Staged manifest discovery checks actual Git manifest records
against sorted borrowed target paths, using component-wise descendant ranges
rather than expanding an owned ancestor path for each source. The staged
and baseline maps already establish absence without extra filesystem I/O,
so they do not retain negative entries. An empty snapshot immediately
establishes empty dependency context.
A context that cannot fit is an operational error before worker startup or
report output, not a guessed or truncated dependency set. The independent
1 MiB per-manifest input bound remains in force.

The shipped native lexical and AST producers independently admit at most
32 MiB of accounted finding records per selected source version. Account
record slots plus path, full content, message and fix lengths before
materializing the source evidence, prior to any report or baseline filters.
This prevents one long source line with many occurrences from multiplying
its allocation without a bound. The ordinary native AST scan does not
retain the pre-deduplication occurrence buffer used by explicit migration
parity comparisons; public finding order and per-rule/line identity are
unchanged. If a record does not fit, the entire native
finding set for that version is rejected; the CLI returns operational exit 2
with the target, current/baseline phase and offending line, before writing
stdout or any requested report. There is no truncated content or silently
successful partial report. The finding-only library API returns no findings
for a rejected version, just as with source admission; it does not establish
complete coverage. Compiler import has separate record, retained observation
and expanded finding limits.

The CLI also admits completed hygiene results against a shared 128 MiB
accounted report retention budget, after scope selection, baseline matching
and all report filters. Charge result slots, native and imported finding
records (including compiler evidence codes), coverage-failure text, and
selected patch source/path bytes before retaining a result. An exhausted
budget is sticky across workers; successful result records are discarded,
and remaining source checks establish the same earliest target-specific
failure independent of worker completion order. If source processing
otherwise succeeds, exhaustion returns exit 2 before any stdout or report
write, including summary-only mode. No partial report is emitted. Neither
this nor the per-version budget accounts for total process RSS, allocator
caches, transient current/baseline scans, thread stacks or serialized report
size. In a memory-constrained environment use smaller requested worker
counts; the aggregate bound does not guarantee arbitrary address-space
limits are sufficient.

For parsed Rust, line-oriented checks use the bounds of test-only modules,
functions, and methods. A `test` or `tests` module without conditional
attributes retains its conventional test treatment. With `cfg` or `cfg_attr`,
the name alone does not establish a test-only declaration. A line shared
with a test item still uses line-level suppression, but independent lines
of a sibling item are not part of that test scope.

## Reviewing specific rules

```text
cargo xtask doctor hygiene --crate blog --rule P-RUST-CHAR-COUNT-FOR-LIMIT
cargo xtask doctor hygiene --changed --only-new --rule P-RUST-CHAR-COUNT-FOR-LIMIT,P-ZERO-INCLUDE --json
```

`--rule` accepts a comma-separated list of exact executable IDs from
`coverage`. It filters reports and both sides of any baseline comparison;
it does not change file selection, AST coverage, or the default rule scope.
A focused JSON report includes `rule_filter` with the selected IDs.
Contract-dependent IDs still need `--include-contract-review`.
If any selected ID is cataloged as `compiler`, including in a mixed
selection, provide `--cargo-diagnostics FILE`. Without it Doctor exits
with code 2 and lists the compiler IDs instead of emitting an empty or
partial report. Compiler rules cannot be selected with `--staged` or
`--only-new`; use a working-tree report. Source-only selections and
ordinary reports without a rule filter are unchanged.

`--rule` is for review, not for gating or patch output: it cannot be combined
with `--strict`, `--fail-on`, `--patch`, `--github-annotations`, or
`--ignore-rule`.

### Checking a rule batch before release

The first source-quality batch covers string traversal, intermediate
collections, JSON cloning and repeated lookup. Run it as a single scan
per crate (not a loop over rule IDs). The same allowance and current
source scope apply as in the normal report.

```sh
rules=P-RUST-CHAR-COUNT-FOR-LIMIT,P-RUST-INTERMEDIATE-COLLECT,P-RUST-JSON-CLONE-FOR-STATUS,P-RUST-LITERAL-REPLACE-CHAIN,P-RUST-REDUNDANT-WHITESPACE-ADAPTER,P-RUST-REPEATED-FILTER-NORMALIZATION,P-RUST-REPEATED-LINEAR-LOOKUP
for package in blog navigation product-bundles; do
  cargo xtask doctor hygiene --crate "$package" --rule "$rules" --threads 2 --json
done
```

Omit `--rule` for the whole default code-quality report on the chosen
crate. Keep the existing PR gate separate; a focused review is not a
gate. The [rollout checkpoint](implementation-plan.md#production-rollout-verify-rule-batches-not-every-catalog-entry)
records the batch replay and remaining release work.

## Checking new findings

```text
cargo xtask doctor hygiene --diff main --only-new --strict --suggest-fixes
cargo xtask doctor hygiene --changed --only-new --json
```

`--only-new` runs the same source rules on both versions of each selected
Rust file. It finds Git-detected renames and uses the matching Cargo manifest
from each version. The `--changed` selection compares against HEAD and includes
untracked files. `--diff REF` compares directly with the specified commit and
selects tracked changes. In both ordinary and `--only-new` hygiene reports,
a change to the development-only dependency set also checks otherwise unchanged
Rust files governed by the affected manifest. Ordinary reports read current
source bodies only; they can review a repaired old malformed manifest, while
a comparison of new findings needs a valid baseline. A malformed current
manifest fails the scan. Version-only changes do not expand the selection.
Hotspots keeps the changed-Rust-only selection.
A nested crate with the same manifest dependency context in both snapshots
is not pulled in by its parent's change. Changes to its own development-only
dependency set or source files still trigger a scan in their own right.
Paths from the base tree whose directory was replaced by a file count as
deleted, not as scan errors.

The scanner compares the two versions of each file in the same worker.
After admitting and scanning the baseline version in full, it consumes
the scoped baseline findings into exact identity counts before reading the
current version. Only distinct matching source/cause text and multiplicities
survive; report-only file, line, fix and other evidence are discarded.
This does not shorten current report text, change baseline equality, or
bypass the per-version native finding budget. The compact identity map and
current-version evidence still incur transient memory and allocator costs.
Severity, confidence, and ignore filters happen after baseline matching, so
those hidden findings still count toward the baseline's existing-findings total.
The default code-quality scope and an explicit `--rule` selection apply before
matching. Patch source snapshots are kept
only for files with selected findings that have remediation suggestions.

Each baseline occurrence offsets one finding with the same rule, diagnostic
name, displayed source text, diagnostic message, severity, and confidence in the
corresponding file. Distinct diagnostic causes on the same source line do not
cancel each other, including when a manifest changes or a file moves between crates.
Line number shifts preserve matches. For the lexical sync-lock-across-await
diagnostic, the acquisition line embedded in the message is display
provenance; the guard name is retained in the baseline cause. For
`P-ZERO-INCLUDE`, the message already contains the matched invocation, so
unrelated code on its line is not part of the match. A changed invocation
still counts as new. Displayed snippets and messages are unchanged.
Identical repeated occurrences are interchangeable for this comparison.
With `--json`, `baseline.commit` identifies
the exact comparison commit and `baseline.existing_findings` counts the matches
omitted before severity and ignore filters. Ordinary diff mode lists the full
findings for the selected files.

Strict mode gates newly reported high-confidence findings. Heuristic findings
remain visible for review. The focused [Doctor PR Hygiene workflow](../../../../.github/workflows/doctor-pr.yml) verifies its default synthetic merge checkout
and the event PR head, then compares against the actual first parent of that
merge, not the potentially stale webhook base SHA. Both parents must be
available; unexpected or insufficient checkouts fail closed. Cargo diagnostic
import is available on regular hygiene
scans. Comparing those diagnostics requires a capture of both builds.

## Hygiene findings

The hygiene catalog owns the meaning and confidence of rules. The scanner
combines lexical checks with a best-effort syn AST pass and reports candidates
for owner review. It does not resolve Rust types, expand macros, run rustc, or
follow interprocedural data flow. If a file cannot be parsed as a complete Rust
source file, AST-only checks are skipped and lexical checks continue. The
console and Markdown reports identify incomplete AST coverage; JSON exposes
`ast_parse_failures` with the file, parser message and whether the failure
occurred in the baseline. Advisory scans still emit findings normally, but
`--strict` and `--fail-on` return operational exit code 2 if current or
baseline AST coverage is incomplete. This does not add a diagnostic rule.
The finding-only library API remains best effort. Length conversion findings
preserve the target type; widening advice is conditional on the source type
and target width. Lease-owner formats, identity defaults, SQLite lock arms,
local include shims and Error-derived source fields remain heuristic because
owner contracts, types and name resolution are not established by syntax. Direct equality with
`Uuid::nil()` is an idiom review (P2 heuristic), not proof of incorrect
identity handling or a measured performance regression.

The central hygiene catalog also includes a curated Rust engineering inventory covering ownership and borrowing, zero-copy boundaries, allocations and collections, cache locality and layout, async/concurrency, API design, and unsafe invariants. These catalog-only entries are reported as `owner_review`; they do not imply an automatic source detector. Upstream Clippy names are reference candidates, not automatically enabled Doctor diagnostics.

The native Rust-engineering AST pass additionally checks borrowed clone and owned-conversion candidates (including immediate read-only view chains), narrow DeserializeOwned/borrowed-input zero-copy opportunities, Box::leak lifetime escapes, explicit temporary Vec collection, direct JSON serialization buffers, bounded named JSON size guards for to_vec/to_string whose remaining visible scope uses only encoded byte length, and narrow JSON buffers consumed only by SHA-256 at a return boundary, front removal and shrinking inside repeatedly evaluated loop regions, a narrow negated contains_key/insert pattern, redundant collection boxing, LinkedList usage, packed struct/union layout, transmute/MaybeUninit/zeroed calls, unchecked Pin operations, and unsafe blocks without a nearby leading case-insensitive SAFETY: comment label (not merely a mention in arbitrary comment prose). The zero-copy check only inspects typed immutable inputs; it does not infer an impl receiver's concrete self type. These checks do not run Clippy and remain heuristic because Doctor does not resolve Rust types or interprocedural flow. See the Native Doctor AST detector scope in the central catalog for exact boundaries.

Native source review also covers locally read-only Rc/Arc ownership, nested owning pointers, explicit alignment of at least 64 bytes, local fixed-width primitive arrays of at least 64 KiB, Mutex-wrapped atomic-capable scalars, and narrow read-only owned String/Vec arguments in private synchronous functions. These are advisory candidates, not layout, stack placement, atomic ordering, or ownership proofs. False sharing and actual type layout require target-specific evidence.

Additional native candidates cover large SmallVec inline storage, repeated positive-capacity scratch-buffer construction, literal range Vec growth, qualified synchronous executor entry inside async bodies, immediately awaited Tokio tasks, and task handles accumulated in loops. They do not establish actual allocations, runtime bounds, or task cancellation equivalence. For the documented Storage health probe, the ordinary immediately-awaited-spawn cost review now abstains on the exact owner task anchor when successful bounded lock admission is propagated, the named guard moves into the task and remains through the operation and health recording. The separate Storage cancellation rule continues to review missing/early-released guards. Unknown shapes and unrelated spawns remain candidates. This narrow positive owner contract is not general cancellation analysis.

Native API and synchronization review also covers adjacent positional boolean literals, direct map_err-to-string closures, private borrowed-string dispatch over finite literal alternatives, immediate scalar inspection through explicitly spelled Tokio Mutex guards, and nested format! arguments in qualified log/tracing macros inside loops. These source candidates do not establish domain intent, cross-caller lock semantics, or measured telemetry cost.

Native type-system review also detects exact repeated simple generic bounds (including repeated lifetimes), immediate Cow::Owned/into_owned, RefCell::new/into_inner and safe Pin::new/into_inner round trips, and primitive From calls on literals explicitly of the same type. These checks do not infer whether distinct bounds, dynamic dispatch, interior mutability, or pinning are necessary elsewhere.

Native concurrency review also detects qualified unbounded channel constructors, immediate PoisonError::into_inner recovery on qualified standard lock acquisitions, runtime and OS thread construction in repeated loop regions, empty or spin-only async loop bodies, and a narrow immediate Result retry loop. These candidates do not prove absent backpressure, invalid protected state, unbounded concurrency, or lack of an operation-internal retry budget.

Qualified blocking sleep and filesystem calls in parsed production code use AST execution scopes, including nested async blocks; synchronous closures and nested synchronous functions are not treated as executing directly in the enclosing async body. Direct standard process builder chains are reviewed at status/output/spawn rather than construction. Lexical fallback remains for incomplete or excluded AST scans; this is not interprocedural execution analysis. The network allocation heuristic requires an exact length name in the allocation and recognizes only narrow direct upper-bound rejection or propagated ensure_frame_size shapes, not arbitrary validation or MAX_ mentions. Native lifecycle and failure review also recognizes qualified blocking calls and explicit panic/assertion sites in Drop bodies, direct abort or by-value timeout of a qualified spawn_blocking handle, direct ok() conversion of qualified standard filesystem results, and direct std::fs read/read_to_string defaulting to empty data through unwrap_or_default (including explicit root imports and actual build.rs files). Other production AST rules remain excluded from build scripts. Eager allocating unwrap_or fallbacks are imported from Clippy. These are local review candidates; deferred bodies, general cancellation ownership, external deadlines and error recovery require more context.

Native iterator and transformation review also recognizes cloning before filtering, count comparisons used only for existence, adjacent same-receiver sorts, local typed Vec sorting immediately before endpoint consumption, direct serde_json round trips, and formatted string-prefix rebuilding in loops. Intermediate Vec collection review includes direct chain/zip arguments. These are local candidates; iterator effects, tie ordering, conversion validation and actual costs must be preserved.

Native memory review also recognizes directly discarded Box/Rc/Arc into_raw results, immediately forgotten fresh owners, immediate raw ownership and ManuallyDrop round trips, repeated literal byte-array zero fills, and empty or literal-only unsafe blocks. The MaybeUninit proof rule distinguishes immediate uninit/assume_init from other initialization audit candidates. These checks do not resolve allocator contracts, pointer provenance, aliasing, type validity or arbitrary ownership flow.

Native numeric review also detects direct NaN comparisons, non-integral literal unsigned division cast to float, literal arithmetic that exercises wrapping or saturation, direct count-times-size_of allocation layout products, reversed literal forward ranges in for loops, and mismatched units in qualified Duration accessor/constructor pairs. For unsigned binary division and ranges either operand can supply the explicit fixed-width type, but overflowing method calls require an explicitly typed receiver. Out-of-range and conflicting literal types are not treated as valid numeric evidence. General overflow, inferred types, financial semantics, target widths and numeric precision remain owner or compiler review topics.

Native I/O and timer review also detects repeated qualified literal regex compilation, qualified writer flush in loops, direct byte iteration over freshly opened standard files, repeated Tokio interval construction, and immediate full-body consumption of direct reqwest::get responses, and a returning Content-Length preflight immediately followed by a whole-body read of an explicitly typed reqwest response parameter. The preflight does not enforce the read budget for an unknown-length body. The same whole-body rule recognizes the documented Stripe, artifact HTTP and Automation stored responses and the two Security CAPTCHA adapters when the latter send a direct fixed HTTPS form POST from their file-local typed reqwest client and materialize the response. A configured timeout is not a byte cap; use a streaming budget or a separately established enforceable limit. Noncanonical or unknown response ownership remains unassessed. The existing client lifecycle rule includes qualified reqwest builders in loops. Actual I/O cost, response limits, independent await ordering and connection ownership require additional context.

Native abstraction review also recognizes attribute-free private argument-free constant async functions, immediately awaited non-move constant async blocks, directly awaited boxed concrete async blocks, identical literal/unit conditional branches, and private unit-result functions with explicitly ignored inputs and unconditional Ok(()). These candidates do not establish that a future contract, recursive boxing, condition evaluation or intentional no-op is unnecessary.

Native I/O review additionally recognizes adjacent literal-URL reqwest GET requests awaited into distinct bindings, fixed-path file reads or opens in loops, qualified file durability sync calls in loops, and direct full-buffer reads on freshly opened files or connected TCP streams. File-size preflight review also recognizes explicit root imports of standard fs, adjacent returning metadata guards and whole-file reads or fresh-file reads into an empty Vec. Metadata is not a read budget. Equivalent visible regular-file predicates using metadata.file_type().is_file() are admitted with the same returning size guard, including the Pages retained provider-health packet before its late byte-length check. The same source rule reviews the documented Vault/Kubernetes workload token and CA whole-file reads at their exact owner methods; it does not infer arbitrary file paths or prohibit projected-volume symlink rotation. The same rule also reviews the AI deployment Vault token file and the installer local secret/dotenv reads at their explicit setup owners; validating a credential or selecting a dotenv key after reading is not an input-byte limit. The host deployment YAML reader is also reviewed at its exact async load_config path/read/parser chain; strict schema parsing and redacted errors do not enforce a byte budget. The existing bounded JWT keyring reader remains a clean control. The server composition and package manifest loaders are reviewed at their exact manager, co-requisite and validation owners, including the optional-package Result match that preserves missing versus other I/O errors. Manifest parsing and availability checks do not cap consumed bytes. Bounded helper reads, other paths and unproven std/Tokio bindings remain outside these selectors. Whole-object store reads through file-local typed StorageRuntime fields are also reviewed, including direct locals in an immediate for-loop body. Canonical Modules upload completion is recognized through the documented parent reexports; unrelated wildcard imports, nested/deferred bodies, ranged and streamed reads remain excluded. A backend's own enforced range is distinct from the caller's authorized chunk or object size. Direct synchronous filesystem calls through explicit root std::fs aliases in async functions/methods are reviewed without guessing deferred closures or local shadows. The client-reuse check also covers repeated reqwest convenience get calls. These candidates do not establish request independence, file immutability, actual byte budgets or the required durability contract.

Native algorithmic review additionally recognizes repeated as_slice().contains searches, direct iterator filters using another slice for membership, clone().into_iter() before search, item.to_string() sort-key closures including flat tuple field conversions, and a narrow contains-before-push deduplication loop. Repeated key lookup review covers the leading mapping-closure search and up to three leading for-loop searches, optionally after a returning rejection guard. Field and zero-argument accessor equality in the loop is structural evidence, not proof the accessor is pure or the collection stable. The same rule reviews a leading per-item any() key membership test in a direct iterator filter; the outer element and captured collection must be distinct, and arbitrary predicates or Option filters remain unassessed. The map double-lookup review requires a matching simple key and an immediate insertion with a stable syntactic receiver. These are cost and correctness review candidates, not type-resolved complexity or equivalence proofs.

Native contract review additionally recognizes constant boolean validation/admission predicates with explicitly ignored inputs, unconditional empty lookup results, and private direct forwarding functions. Error-discarding map_err closures are imported from Clippy, not scanned natively. Ignored-input unit success review also covers narrow operation-shaped implementation methods. Intentional no-op providers, redaction, adapter boundaries and owner contracts still require review.

Native logical review also recognizes direct self-comparisons, repeated and complementary simple predicates, repeated adjacent else-if conditions, same-name branch tails, discarded validation-like call results and arithmetic, opposite result guard outcomes, immediately shadowed configuration reads, and adjacent literal assignments to the same name. These remain heuristic: custom operators, intentional recovery, unit-returning validators, configuration precedence, and general state-transition ordering require owner evidence.

Native local data-flow review additionally recognizes immediately overwritten arithmetic results, named validation results followed by unit success, discarded or named mutation results followed by unit success, guard/target mismatches, mutation before a rejecting validation on the same argument, and adjacent identical fallible mutation calls. It examines neighboring statements and bounded literal-binding gaps only; it does not infer binding aliases, receiver types, transaction ownership, compensating effects, or general control-flow reachability. Multi-step atomicity and compensation remain owner-review topics.

Native lifecycle review additionally recognizes validation decisions replaced by boolean constants, stale checks before mutation, adjacent fallible mutations of one named target across distinct receivers, immediate reuse of a transaction-named receiver after finalization, direct retries on any error, and success-shaped fields set before fallible mutations. Existing overwritten-calculation and ignored-result-before-success checks also look across at most three unrelated literal bindings; all other intervening statements stop that scan. These patterns do not establish atomicity, compensation, idempotency, resolved types or actual external effects.

Native branch and invariant review additionally recognizes direct match error-to-default/success fallback, validation-like unwrap_or(true), constant all/any predicates, filter_map closures that always discard elements, a narrow exclusive-upper-bound indexing gap, a pre-mutation clone returned after mutation, and a two-statement loop that returns success after its first mutation. Intentional fallback, predecessor return, empty-collection behavior, custom indexing, and complete multi-field validation remain owner-review topics; the checks do not infer type or domain invariants.

Native domain-invariant review additionally recognizes rejecting guards that require two missing fields simultaneously, incompatible literal range rejection, same-field identity guards, explicit identity reset during named struct update, tenant_id initialized from another identity role, reciprocal field mappings, and inverted emptiness rejection followed by index zero. These checks do not establish mandatory fields, canonical identity types, tenant query isolation, domain-specific defaults or intentional adapter contracts.

Native numerical review additionally recognizes mixed conventional time/storage suffixes, minor-unit money float casts, percentage division by an integer literal before float conversion, money rounding before cents scaling, direct unscaled percentage amount calculations, remaining-stock addition of consumption, unusual pagination offset operators, reversed elapsed subtraction, and checked arithmetic failure mapped to zero/default. Named roles, actual types, currencies, sign conventions and rounding policies are unresolved; intentional display conversions, signed deltas and normalized rates remain valid.

Native asynchronous and state-consistency review additionally recognizes discarded explicit async blocks, discarded inner results after a singly propagated Tokio join, event publication before mutation, repeated event publication, cache invalidation before mutation, cached predecessor values returned after mutation, resource reuse after close, and opposite collection/counter updates. These checks use direct syntax and neighboring statements only; task supervision, cancellation protocols, cache coherence, delivery guarantees and resource types require owner evidence.

Native data-integrity review additionally recognizes patch defaults overwriting existing data, explicit data resets in struct updates, zero affected-row success, discarded affected-row counts, execution of an original query after filtering a clone, double JSON string encoding, conflict on equal expected/current versions, and constant deduplication keys. These patterns do not infer DTO schemas, omission/clear policy, query authorization, database cardinality, wire envelopes or optimistic-locking contracts.

Native component-contract review additionally recognizes omitted authority/query/ordinary parameters, configuration literals, reordered or duplicated inputs in a narrow single-statement same-named direct delegation, explicit access-error to NotFound mapping, and contrasting qualified tonic status mappings. The pass does not resolve callee signatures, types, receiver-bound authority or transport concealment policy; deliberate adapters and fail-closed disclosure policies remain valid.

Local sequence checks treat outer cfg/cfg_attr statements as conservative barriers, including lookahead and literal gaps; they do not combine facts across conditional compilation. Nested conditional retry statements and conditional async result tails are excluded from unconditional evidence. Constant collection predicate and key checks require a synchronous closure; an async closure returns a future rather than its body value. Direct delegation distinguishes repeated named inputs from repeated literals. Test-only expression blocks, arrays, repeats, ranges, break/continue/let expressions and match arms are excluded from the Rust-pattern traversal, while cfg(any(test, feature = ...)) remains eligible for production analysis. Nested const and static items do not inherit the surrounding function's async, loop or transaction context. Direct delegation counts an explicit receiver parameter as used, and Syn 3 guarded patterns remain outside the unconditional error-mapping rules.

Nested conditional returns do not establish unconditional guards or first-item loop exits. Local Rc/Arc read-use review omits candidates whose complete remaining block exceeds 64 statements or contains an unresolved conditional boundary; it never reports from an incomplete suffix. Specific cache invalidation ordering takes precedence over the generic partial-mutation candidate for the same pair.

The AST pass checks thiserror source-field selection within each struct or enum variant (including explicit source/from fields and the raw-identifier opt-out in thiserror 2). Conditional field sets are left to owner/compiler review. The AST pass currently emits heuristic findings for cancellation-unsafe method
calls in bare or Tokio-qualified select! branch futures (requiring call syntax, excluding generic read/write names because
those also identify cancellation-safe I/O methods), manual unsafe Send/Sync
impls, panic-capable operations in non-unwinding extern functions, and reversed
self-field lock acquisition order across methods in one impl.

Transaction/outbox review uses AST execution scopes in parsed production code: a named transaction parameter or direct begin call and a direct event_bus/event_publisher (including self fields) publish must occur in the same function, closure or async body. Deferred bodies do not inherit transaction evidence. This is a local candidate, not transaction-lifetime or event-ownership analysis; lexical fallback remains for excluded or failed AST scans. Sync-lock-across-await lexical acquisition requires a zero-argument lock/read/write call, and recognizes core::mem::drop at the same depth.

The lock-order check only models direct top-level local guard bindings and explicit
drop(guard); it does not prove lock types or overlapping lifetimes. It indexes
opposite directed edges from earlier methods instead of comparing every
method pair. Conditional statements and ambiguous binding shadowing stop the
current guard sequence, and cfg/cfg_attr methods are excluded from cross-method
comparison because their coexistence is not established. Test-only files,
build scripts, vendored files, and inline test scopes (including nested
expression blocks and match arms in FFI/destructor visitors) are excluded from
these production findings.

The lint exception rules inspect Rust `allow` and `expect` attributes, including
multiline lists and nested `cfg_attr`, in production, CLI, build, and test files.
They report broad scopes and groups and local exceptions without a reason. Invariant comments cannot suppress the next statement when attached to an already completed statement; unfinished method chains can still carry a rationale.
The test skip rule reports the skip log line and successful return, with a
command template for checking the harness without its external dependency. Conditional skip logs or conditional returns do not establish an unconditional skip, and conventional Result/Option constructor paths are required.
These rules emit heuristic findings. Feature evaluation, macro
expansion, Cargo lint configuration, and cross-function skip propagation are
outside the source check.

Masked source views own one buffer each; per-line records borrow those buffers, and full-file checks reuse the original masks without rejoining them. Bounded multiline SQL and lexical checks also borrow byte-offset windows, preserving the former newline-join boundaries. Tenant fallback review prefers the specific tenant diagnostic for a single directly assigned fallback, recognizes qualified UUID/default constructors, and preserves separate identity candidates on the same line. An in-memory tenant check is a review candidate, not proof of an unscoped query; keep defensive checks and verify the actual database boundary. A direct leading mismatch guard that returns `Err` on the immutable input `&rustok_api::AuthContext` or `&rustok_api::RequestContext` and typed `uuid::Uuid` tenant parameter is instead recognized as input admission, not a post-hoc database-row check. The scanner requires explicit qualified or matching imported type names and an unambiguous same-line comparison; only leading error-return guards may precede it. Unknown aliases/imports, generic parameters, shadowing, other statements, compound predicates and incomplete AST analysis retain the legacy review. This does not suppress any fallback finding or prove complete authorization.

Unprepared SQL interpolation tracks direct formatted local bindings and propagates their known state through direct name, borrow, and clone aliases, resolving the nearest visible source binding before any destination shadowing. Direct leading push_str and += operations can propagate dynamic format or tracked alias evidence into the destination; a direct same-scope clear resets that evidence, whereas a nested clear cannot prove the outer value is cleared. Arbitrary transformations and calls are not followed. Nested assignment updates the nearest tracked binding; a nested literal assignment does not erase potential dynamic evidence on an unproven path. Equality comparisons do not change binding state, and multiple execution calls on one line are all considered. String arguments must parse as single Rust string literals, not merely start and end with quotes. This remains a bounded lexical heuristic, not SQL taint analysis.

The column-filtered update-trigger heuristic inspects migration SQL literals.
It cannot establish which migrations are active, whether a BEFORE trigger
changes a watched column, or whether a rollback definition is currently in use.
Review the owner migration chain and database dialect before classifying a match.
The literal-include rule (`P-ZERO-INCLUDE`) checks bare `include!("file.rs")` and
the `std::include!`/`core::include!` spellings outside test and build contexts.
It does not treat `local::include!` or other explicitly qualified macros as
the builtin, and does not resolve macro names. It still reports the contracted
mounted-facade family (`graphql/mutations/safe_cart.rs`,
`graphql/mutations/safe_legacy_helpers.rs`,
`graphql/mutations/safe_checkout.rs`, `graphql/safe_query/source.rs`,
`storefront_checkout_runtime_mounted.rs`,
`services/checkout_compensation_error_safe.rs`, and `rustok-payment`'s
`checkout_execution.rs`). In that family a verify contract pins the include as
the terminal state of a mounted-copy cutover, so the finding is a known false
positive; see the mounted-facade exemption boundary under `P-ZERO-INCLUDE` and
`P-COPY-DRIFT-MOUNT` in the hygiene catalog. The scanner does not yet model
that boundary, and no path-based exemption is hardcoded.
Discarding a success value after `?` does not by itself discard the error;
the ignored-result heuristic excludes that syntactic form.
Files named `test_support.rs` or ending in `_test_support.rs` follow the same
test-file convention as files in `tests/`: production-only rules are skipped.
The `rustok-test-utils` crate is also treated as test-only, as its owner
contract defines it exclusively as test fixtures and helpers.
The scanner does not resolve a file's module declarations or feature gates.
JSON decoding followed directly by `unwrap_or_default()` is reported for review:
the scanner cannot determine whether a compatibility fallback is appropriate.
It also recognizes direct transaction finalization followed by `.await.ok()`;
it cannot establish database-driver recovery behavior.
`filter_map` with `Result::ok` or a nested `.ok()` is a candidate for silently
dropping failed items; partial-result policies remain with the owning component.
These JSON and `filter_map` checks inspect at most 16 source lines from the
start of the call and do not follow values across intermediate bindings.

Selection supports a crate, a path, all modules, the workspace, staged Git
blobs, modified and untracked working-tree files, and files changed relative to
a Git commit. Target selection and source-reading failures exit with code 2.
High-confidence findings meeting the requested threshold exit with code 1.

Text, JSON, CSV, Markdown, GitHub annotations, and advisory patches report the
same selected findings. The console summary lists up to ten examples per diagnostic group;
JSON, CSV, Markdown, annotations, and patches include every selected finding.
Console and Markdown group by pattern, severity and diagnostic name so one
pattern cannot mislabel a different impact or diagnostic variant. The lexical
views preserve byte offsets and distinguish real line/block comments from
literals. Ordinary comments after a leading `#!` do not hide inner attributes,
and all recognized literal `include!` occurrences on a line are reported.
The syntax view masks complete byte, C-string, and character literals, preserving
lifetimes and labels. Literal include paths support raw and escaped Rust strings,
all three macro delimiter pairs, and an optional trailing comma.
Nearby unsafe rationale is accepted only from real comments, not
string content or comments on later lines outside the block.
JSON includes an `evidence` object on each finding. Its `kind` is `lexical`, `ast`,
`rustc`, or `clippy`. Compiler findings also include the lint `code` and the
one-based, character-counted primary `column`. Text, CSV, Markdown, and GitHub
annotations display the source-check kind or lint code and the compiler column
when available. CSV writes numeric line and column fields directly, preserving
empty columns for source-only findings and the existing CSV field order.
Text, Markdown and GitHub annotations also format optional columns directly,
without adding a delimiter when the column is absent.
Git selections examine full files. Patches preserve
the scanned content and append comments with the original line numbers.
Git patch paths format directly into the output, preserving plain paths and
octal byte quoting for paths requiring it.
Patch generation refuses absolute paths, parent traversal, Git metadata paths,
and working-tree symlink paths. Staged patches continue to target index blobs.
Invalid patch source paths return code 2 before writing any requested report.
Requested report files are written even for an empty result and alongside JSON
output. Report paths must be distinct from each other, scanned files, and the
imported diagnostics file. Report destinations named Cargo.toml, Cargo.lock,
or ending in `.rs` (including aliases resolving to those paths) are refused,
even if the file does not yet exist or is outside the selected scan. Paths
within Git metadata are also refused, including the worktree's administrative
directory, shared Git directory, and the .git pointer file. Resolve the
active index and primary object directory using Git's path lookup, including
`GIT_INDEX_FILE`, `GIT_OBJECT_DIRECTORY` and filesystem aliases. The resolved
index and its `.lock` path are protected even before either file exists;
the primary object directory and its descendants are protected even when
outside both administrative directories. An alternate index whose parent
has not yet been created does not prevent a report in an existing, unrelated
location. This guard is not a census of every other repository or external
alternate object store. In a Git checkout, report destinations and resolved
aliases tracked by its current
index are also refused, including staged additions and missing tracked
files. This protects non-Rust code, configuration and uncommitted
documentation changes. Write reports to an untracked destination (existing
untracked reports can still be updated) or outside the checkout, then
review and explicitly copy any report intended for version control.
These conflicts return exit code 2 before any report is written. Preflight
retains only the requested output identities and compares each resolved
input identity in turn, without retaining a duplicate inventory of selected
source paths. The preflight is not a lock against concurrent filesystem or
index changes.
Existing destinations must be regular files; dangling output symlinks and multiply linked destinations on Unix are rejected before reports are written. Markdown escapes table separators and display-control characters in source paths and content, while machine-readable reports retain the original values.
The ordinary text report counts all findings in each pattern/severity/name
group but retains references only to its first ten displayed examples.
Markdown continues to include all findings. Human-readable AST
incompleteness details are formatted one line at a time without retaining
a second list of rendered failure messages.
Markdown borrows values that require no escaping and clips snippets at 60
Unicode characters before escaping, without materializing a separate snippet.
Markdown includes the diagnostic message separately from its recommendation,
with prose escaped for literal display. Text and Markdown use the same control,
Unicode line/paragraph separator and bidirectional character classification as
security location displays. Ordinary JSON and CSV retain original values. GitHub annotations include
remediation guidance when used with `--suggest-fixes`.
GitHub annotations escape each field once, borrowing strings without escaped
characters and preserving the existing workflow-command encoding.
GitHub annotations and JSON use separate invocations. Unknown or ambiguous
crate selectors return an operational error.

Use `--severity P0|P1|P2` to filter by cumulative impact threshold,
`--confidence high|heuristic` to select an evidence confidence, `--ignore-rule`
for a comma-separated list of pattern IDs, and `--suggest-fixes` for guidance.
Doctor reports findings for review; it does not automatically edit scanned
sources or apply fixes.
`--suggest-fixes` provides advice, and `--patch` writes an advisory patch
without applying it. CI gates can fail the check, not rewrite program logic.
A reviewer should confirm the owning contract and intended behavior before
changing code.
`--strict` fails on high-confidence findings at any severity and `--fail-on`
accepts the same cumulative severity thresholds. A severity filter narrower
than the requested failure threshold, or a heuristic-only filter combined
with either gate, is rejected with exit code 2. Explicit rule exclusions
still apply to both reports and the gate. Impact and confidence are independent.
Event publication discard candidates are heuristic: the scanner cannot
resolve the result type or delivery policy and excludes directly propagated
results when the wildcard statement is complete within its bounded scan.

```text
cargo xtask doctor hygiene --crate product --json
cargo xtask doctor hygiene --changed --markdown-report hygiene.md
cargo xtask doctor hygiene --staged --patch hygiene.patch
git apply --cached --check hygiene.patch
```

## Importing Cargo diagnostics

Run a scoped Cargo command in a trusted checkout and capture its JSON stdout
as UTF-8. Import that capture with the same checkout and desired Doctor
selection. For example, from the repository root with `target/` present:

```sh
cargo clippy --locked -p rustok-doctor --message-format=json -- -W let_underscore_lock -W static_mut_refs -W 'clippy::let_underscore_future' -W 'clippy::unused_io_amount' -W 'clippy::await_holding_refcell_ref' -W 'clippy::arc_with_non_send_sync' > target/doctor-cargo.jsonl
cargo run --quiet --locked -p rustok-doctor -- hygiene --crate rustok-doctor --cargo-diagnostics target/doctor-cargo.jsonl --json --fail-on P1
```

To include eager fallback diagnostics, enable `-W clippy::or_fun_call`
in the scoped capture. Doctor reports those observations under
`P-RUST-EAGER-FALLBACK-ALLOCATION`; a source-only report does not
duplicate them.

For a focused report, add e.g.
`--rule P-MAP-ERR-STRING-CONVERSION-MISMATCH --cargo-diagnostics FILE`.
The capture is produced separately with the intended Cargo command,
crate, target, features and lint flags. An empty imported result is
not proof that those files or lints were evaluated.

For temporary formatting before appending to a String, enable
`-W clippy::format_push_string` in the scoped capture. Doctor imports
`P-RUST-STRING-FORMAT-ALLOCATION`; the source-only scan no longer
duplicates either push_str(&format!(...)) or String += &format!(...).
Review the actual formatting semantics before replacing either form.

For scalar mutex review, enable `-W clippy::mutex_atomic -W clippy::mutex_integer`
in the scoped capture. Doctor imports `P-RUST-LOCK-FOR-ATOMIC` as a
heuristic advisory. Type-only source matching is retired: do not
replace a mutex that coordinates waiting, check-and-act operations,
or multiple state transitions. Async/custom lock types and other
shapes outside the lint's coverage remain owner-review decisions.

For error-discard review, enable `-W clippy::map_err_ignore` in the
scoped capture. Doctor reports it as `P-RUST-ERROR-CAUSE-DISCARDED`.
Review deliberate redaction in context; discarding the internal error
does not by itself justify exposing it publicly.

The option accepts one complete Cargo JSON stream. Use a fresh capture of
the working tree before running a gate. `--changed` and `--diff REF` select
working-tree files. `--staged` selects index blobs and cannot accept a
working-tree capture.

Doctor imports the [cataloged lint codes](../../../../docs/standards/logic-hygiene-patterns.md#rustc-and-clippy-diagnostics)
from warning or error diagnostics at primary spans. It matches source paths
against the current selection, resolving existing filesystem path aliases when
an exact path does not match. The selected-path index has a separate
32 MiB accounted budget for distinct absolute and canonical path keys
and map-record slots. An exact path takes precedence over canonical
aliases; duplicate keys are charged once. An over-limit index fails
before importing records. It checks reported lines against current source and
deduplicates the same lint at the same file, line, and column across build targets.
Individual JSON records are admitted up to 4 MiB (including line ending);
oversized records are rejected without deserializing a prefix. The complete
capture also admits at most 512 MiB and 1,000,000 physical records, including
blank, ignored and duplicate records. Exceeding either limit fails the import
before any report output. The diagnostics capture must be a regular file;
preflight and opened-handle type checks preserve explicit aliases to regular
files. Files larger than the byte budget are rejected before streaming,
and reads enforce the remaining budget even if a file grows. These are input processing limits, not a hard runtime or RSS cap.
Exact
selected-source verification witnesses (normalized path, lint, span range,
column and text) are deduplicated before retention, so repeated build-target
messages do not multiply memory. Conflicting text/ranges are still retained
and checked. The retained evidence budget is 100,000 observations and 32 MiB
of accounted observation/text storage plus the owned path and map slot of
each retained file group. A group's storage is charged once, before insertion;
duplicate witnesses do not create extra file keys. Alias caching is bounded to 4,096
paths and 1 MiB of accounted path and map-record storage, including positive
and negative resolutions. Uncached resolution remains available.
Each selected source also admits at most 32 MiB of expanded compiler finding
records using the same accounted payload model as native findings, plus the
compiler code bytes. Repeating a long selected path or adding rendered lint
text cannot bypass the observation budget. Charge only unique verified report
locations before cloning; ordered observations are emitted directly with
adjacent location deduplication, without a second ordered finding map.
Index only the source-line prefix through the furthest selected span end,
without indexing unused trailing lines. Validate even duplicate or over-budget
span identities so stale capture
evidence is still rejected. Exhaustion returns exit 2 with the
selected path before writing any report, regardless of report filtering.
The optional highlighted-statement import requires a continuous highlight:
the first highlight begins at the reported start column, each intermediate
line reaches the end of that line, and subsequent highlights begin at
the start of their lines. Inconsistent highlights are not statement
evidence. The import uses the shared syntax admission guard on selected
fragments before its AST parse. A budget violation returns
exit 2 with a capture line for capture admission failures and does not write a partial report. These are
admission/accounting limits, not an exact process-memory guarantee.
Normal profile selection determines whether tests, examples, build scripts, or
feature-gated code were compiled. Keep Cargo's stderr for its full error messages.

A stream ending in `build-finished` with `success: false` produces findings from
the available diagnostics, marks the build as failed in text, Markdown, and
`cargo_diagnostics.build_succeeded` in JSON, and exits with code 2. Invalid or
truncated captures and stale spans in selected files exit with code 2 before
writing a report. When Cargo reports success, ordinary severity, confidence,
and exit-code behavior apply. A successful build covers only its selected
configuration. The span match checks location and text, so the caller remains
responsible for capture provenance and freshness.

Use the [catalog's diagnostic table](../../../../docs/standards/logic-hygiene-patterns.md#rustc-and-clippy-diagnostics)
to choose the lint options for the pattern you are verifying. A cast can produce
more than one diagnostic at the same location. Doctor preserves each distinct
lint code and deduplicates replayed diagnostics from multiple targets.

See the [Cargo JSON message contract](https://doc.rust-lang.org/cargo/reference/external-tools.html)
and [rustc span format](https://doc.rust-lang.org/rustc/json.html#diagnostics).

## Large files

`doctor hotspots` ranks the selected Rust files by physical line count.
It accepts the same target selection options as hygiene, plus `--top N` and
`--json`. The default limit is 20. Test files are labeled in the result.
Files under `vendor`, `vendored`, `vendored-*`, or `vendored_*` directories
are counted as vendored exclusions. Component matching is ASCII
case-insensitive without allocating lowercase path copies. A leading Rust comment on one of the
first 20 physical lines marks a file as generated when it contains
`@generated`, `do not edit`, or `automatically generated`. A UTF-8 BOM does
not hide the comment. Marker matching is ASCII case-insensitive without
copying the entire header or comment to lowercase. Generated-header checks
share the lexical recognition with hygiene, but retain only code and comment
views and visit lines without allocating a separate line index.
Block-comment continuation
lines do not require a
leading asterisk. Only comment text before the first code on that
physical line counts; a trailing comment after code does not count even
when an unrelated block comment precedes that code. Text in a string
literal or a marker after line 20 does not count. The check uses the selected
snapshot, including index blobs for `--staged`. Classification requires the
complete first 20 physical lines (or EOF if shorter) within 2 MiB. An
over-limit header is an operational exit 2, not a guessed classification.
Header buffer capacity is reused across files up to 64 KiB; larger
successful header allocations are released before body streaming.
The body is streamed in fixed 8 KiB chunks, carrying at most three pending
UTF-8 bytes across chunks, and has no full-source byte or line cap. Physical
line counts include a nonempty unterminated last line, and invalid UTF-8
anywhere, including a generated file body, remains an error. Staged reads
share one Git batch; a read failure stops the command before it emits a ranking.
JSON reports include the
selected and ranked file counts, exclusion
counts, and each returned file's path, line count, and source or test label.
For a filled top-N ranking, shorter files are counted and validated but do not
need rendered paths or source/test labels. Equal line counts still use the full
stable tie-break. The ranking is advisory and exits with 0 on successful inspection.

## Verification

The [Doctor Acceptance workflow](../../../../.github/workflows/doctor-acceptance.yml)
runs scoped format/strict Clippy, full locked package tests, selected
repository corpus on main, and PR-base selector tests independently of
platform CI. The job summary identifies the exact revision and catalog
counts; the coverage JSON is available as an artifact. Use manual dispatch
on main for release acceptance; ordinary source commits and PRs do not start
this package suite. Full scheduled CI calls the same workflow without repeating
its workspace formatting and Clippy jobs.

```text
cargo test -p rustok-doctor
cargo xtask doctor hygiene --path crates/modules/rustok-product/src
cargo xtask doctor hygiene --staged --strict
cargo xtask doctor hotspots --all --top 20 --json
```

To verify Git snapshots and report parity without scanning any application
sources, run the focused integration fixture:

```sh
cargo test --locked -p rustok-doctor --test cli git_snapshot_reports_keep_rule_batches_and_baselines_in_sync -- --exact
```

## Manual performance check

From the repository root, run the ignored release-mode integration benchmark:

```sh
cargo test -p rustok-doctor --release --test cli benchmark_parallel_hygiene -- --ignored --nocapture
```

It creates a temporary deterministic workload (128 files, 8,192 functions),
runs the standalone CLI three times each with one, two and four requested
workers, prints elapsed milliseconds, and asserts identical JSON bytes.
It includes CLI startup, source discovery, scanning and JSON output; it is
not a microbenchmark or a memory measurement. Compare repeated runs on the
same machine and release build; no timing threshold is enforced in CI.
For real-repository throughput, build with `cargo build -p rustok-doctor --release`
and time `target/release/rustok-doctor hygiene --all --threads N --json` with
output redirected to a file outside the scanned tree. On Linux with GNU time,
`/usr/bin/time -v` also reports peak resident memory; record the commit, machine,
worker count, selected files and build profile when comparing results. JSON
reports serialize directly to buffered stdout; object key ordering is not
part of the report contract. All CLI stdout modes propagate write and flush
failures as operational exit code 2, including help, coverage, hotspots and
GitHub annotations. Failure to write the error to stderr does not change that
exit code.
