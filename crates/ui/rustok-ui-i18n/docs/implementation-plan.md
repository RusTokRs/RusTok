# Implementation Plan for `rustok-ui-i18n`

## Current state

`rustok-ui-i18n` is the framework-agnostic Project Fluent foundation for module-owned UI copy. The
crate owns catalog construction, bounded locale normalization, structured requested/default/platform
fallback, strict and lenient resolution, prepared startup/runtime facades, module macros, typed
initialization diagnostics, concurrent bundle storage and benchmark/test infrastructure.

All production resources are compile-time embedded/in-memory. The crate does not select the user's
locale and does not depend on a UI framework, router, HTTP stack, cookies, environment variables or
runtime filesystem discovery.

## FFA/FBA boundary

- FFA status: `active`
- FBA status: `not_started`
- Structural shape: `no_ui_boundary`
- This crate owns neither framework hooks nor module business copy, routing, transport, or locale selection policy.

## Completed foundations

1. **Project Fluent catalogs and grammar.**
   `.ftl` resources are parsed into concurrent `FluentBundle`s with Fluent selectors,
   pluralization and interpolation.

2. **Bidi-safe interpolation.**
   Fluent Unicode FSI/PDI isolation is enabled by default in Rust and `@rustok/next-fluent`, with
   RTL/LTR regression coverage and an explicit low-level opt-out only on the Next implementation.

3. **Strict catalog construction.**
   `try_build_fluent_catalog` fails closed on malformed/oversized locale input, malformed FTL,
   duplicate normalized locales and resource-add failures.

4. **Lenient catalog construction with inspectable diagnostics.**
   `build_fluent_catalog` keeps pure fail-soft first-input-wins rendering semantics; the report API
   retains diagnostics and `UiMessages` logs its cached diagnostics once.
   A parseable locale reserves its normalized identity before FTL parsing, so a malformed first payload
   cannot be silently replaced by a later duplicate. `bundle::build_fluent_catalog_report` returns the
   same usable catalog plus typed diagnostics for every skipped entry in input order.

5. **Bounded raw locale-input contract.**
   Runtime lookup, catalog construction, schema extraction and default-locale validation enforce the
   same 64-byte raw input bound before trimming or normalization work. Schema extraction reports its
   canonical locale identity, and schema validation rejects duplicate normalized locale identities
   and normalizes the configured default before lookup. Oversized Rust diagnostics retain only length
   metadata and never copy/log the full payload. `@rustok/next-fluent` applies the corresponding raw
   64-code-unit gate and also bounds oversized configuration error text.

6. **Prepared fail-closed runtime.**
   `UiMessages::prepare` validates once and returns `PreparedUiMessages` backed by the exact strict
   catalog that passed construction. Strict startup requires the normalized default locale to have an
   exact catalog entry.

7. **Inspectable lazy initialization.**
   Lazy `UiMessages` initialization caches one `FluentCatalogBuildReport` in `OnceLock` and preserves
   the existing `fluent_catalog() -> &FluentCatalog` API. `initialization_diagnostics()` exposes the
   same cached report without rebuilding and includes both skipped catalog entries and invalid,
   oversized or missing default-locale configuration.

8. **Prepared per-locale resolution.**
   `UiLocaleTranslator` precomputes one locale fallback chain per request/render scope and reuses it
   across repeated message lookups, avoiding per-key locale parsing/candidate allocation.

9. **Structured locale fallback.**
   Runtime requests are parsed as complete ICU4X Unicode locales and projected to Fluent's
   `LanguageIdentifier` catalog identity only after validation and CLDR alias canonicalization.
   Fallback operates on structure rather than serialized suffix chopping: exact locale -> equivalent
   regional spelling only when the explicit script matches the region's likely script -> all variants
   removed as one layer with the same equivalence -> same-language CLDR regional parents -> likely-script
   parent -> region removed -> script removed -> language. Region-only locales receive a likely-script
   candidate even when it matches the language default (`ru-RU -> ru-Cyrl-RU`); conflicting explicit
   scripts are never dropped (`az-Latn-IR` does not fall back through `az-IR`). This prevents canonical
   variant sorting from manufacturing arbitrary partial-variant parents and resolves cases such as `zh-TW`.

10. **Strict and lenient message resolution.**
    `try_resolve_fluent_message` / strict format APIs report missing keys and Fluent formatting errors;
    lenient rendering returns the caller's explicit literal fallback and never exposes partial malformed output.

11. **Catalog/key collision contract.**
    Dotted application keys and kebab Fluent IDs are explicitly one logical identity (`a.b` == `a-b`).
    Duplicate normalized locales are strict errors and lenient first-input-wins. Duplicate message IDs are
    rejected by Fluent resource validation.

12. **Safe dotted-key conversion.**
    `with_kebab_key` keeps the 128-byte stack path without `unsafe`; the stack slice is validated with
    safe UTF-8 conversion and an unexpected failure falls back to the allocating replacement path.

13. **Macro/public API contract coverage.**
    Exported macros have external-consumer rustdoc compile-pass/compile-fail coverage, including renamed
    crate `$crate` hygiene. Prepared runtime types are exposed from the crate root.

14. **Property and concurrency coverage.**
    Property tests cover locale normalization/candidate invariants and optimized dotted-key conversion.
    Native concurrency tests race first `OnceLock` initialization and steady-state Fluent plural lookup.

15. **Performance measurement infrastructure.**
    Criterion covers locale-candidate/prepared construction, direct/default/missing/interpolated lookup,
    22-locale catalog shape and 1,000-message catalog shape. Catalog construction parses each locale once.

16. **Next locale-boundary hardening.**
    `@rustok/next-fluent` performs `Accept-Language` negotiation in a single pass instead of allocating
    and sorting a request-sized candidate array. HTTP qvalues are validated against the RFC 9110
    `0..1` / maximum-three-fractional-digit grammar so malformed weights cannot gain permissive priority.

17. **Focused verification.**
    Path-filtered Rust and Next Fluent workflows provide package-level signals independent from unrelated
    monorepo baseline failures. Rust verification includes format, tests/doctests, Clippy and WASM check.

18. **WASM-friendly production boundary.**
    Production code is in-memory and has no runtime filesystem dependency; `wasm32-unknown-unknown`
    remains a supported compile target.

19. **Forward-compatible public error enums.**
    `BundleBuildError` and `I18nError` are non-exhaustive before 1.0. Downstream consumers can still
    inspect stable variants but must keep a wildcard arm, allowing new typed diagnostics to be added
    without turning every exhaustive match into a future semver blocker.

20. **Deterministic stress validation.**
    Integration stress tests cover a 1,000-message Fluent resource, a 64-locale strict catalog, and a
    mixed 128-entry lenient batch containing valid, invalid-locale, oversized-locale and malformed-FTL
    inputs. The batch contract verifies usable-entry preservation, typed diagnostic ordering, and
    payload-free `LocaleTooLong` metadata at scale.

21. **Preferred pre-1.0 public facade and API tiers.**
    `rustok_ui_i18n::prelude` provides the recommended high-level import surface for new consumers while
    preserving all existing crate-root and module exports. `docs/public-api.md` classifies the preferred,
    lower-level interoperability and compatibility-only surfaces, and an external integration contract
    prevents accidental erosion of the prelude. No existing export was narrowed without consumer evidence.

22. **Generated boundary validation with repository-standard tooling.**
    Bounded `proptest` coverage exercises arbitrary Unicode locale inputs across 256 generated cases per
    property. Successful normalization must remain parseable, canonical and idempotent; fallback chains
    must remain deduplicated, canonical, include platform `en`, and stay within the conservative
    32-entry regression ceiling accounting for regional parents. Oversized raw inputs remain fail-closed. No crate-local `cargo-fuzz` island was introduced.

23. **Complete request locale with explicit catalog projection.**
    Runtime request identity is an ICU4X Unicode locale: Unicode (`-u-...`), transformed (`-t-...`), and
    private-use (`-x-...`) extensions are parsed and can be preserved with `normalize_unicode_locale`.
    Deprecated aliases are canonicalized using CLDR data. Fluent 0.16 still requires an extension-free
    `unic_langid::LanguageIdentifier`, so `normalize_locale_tag` explicitly returns that catalog
    projection. Catalog declarations/defaults reject extensions to prevent formatting preferences from
    creating duplicate message identities. Fail-soft lookup ignores invalid configured defaults but
    still projects valid extension-bearing request locales.

24. **Repository-owned public API consumer inventory.**
    `cargo xtask i18n-api-inventory` uses `cargo metadata --no-deps` to discover workspace packages that
    depend on `rustok-ui-i18n`, including dependency renames, and scans their Rust sources for conservative
    compatibility-only symbol/module evidence. Results are deterministic and sorted, with direct-path and
    same-file-candidate evidence kept distinct. `--json` provides machine-readable output. This removes
    dependency on GitHub code-search availability for pre-1.0 migration reviews without pretending a textual
    scan is compiler proof.

25. **Compound Fluent message support.**
    Value and attribute lookup now share the same strict/lenient fallback and formatting semantics. Missing
    attributes can fall through to a parent/default catalog independently from message values. Attribute IDs
    are bounded and validated as Fluent identifiers, and module macros expose an attribute formatter.

26. **Resolved-locale provenance and locale discovery.**
    `ResolvedMessage` reports the canonical catalog locale that supplied a formatted result. Provenance-aware
    APIs cover ordinary and prepared translators, while facade types expose deterministic `available_locales()`
    iterators. Host code no longer needs to duplicate fallback traversal for cache/diagnostic metadata.

27. **Reference-aware startup schema validation.**
    Every bundle admission path separates message-value and attribute contracts, follows message/term
    references, respects term-local argument scope and rejects unresolved/cyclic graphs using an
    explicit worklist. Strict preparation compares cross-locale schemas extracted from the same
    runtime AST, avoiding a second ordinary FTL parse. Cross-locale schema parity remains a strict
    validation/preparation policy, not a lenient lookup policy.

28. **Fluent identifier hardening.**
    Message keys now enforce Fluent's ASCII identifier grammar after allowing the documented dot-to-hyphen
    alias. Unicode control characters, non-Fluent punctuation, malformed leading characters, and invalid
    attribute IDs fail as bounded typed errors instead of becoming ambiguous cache misses.

29. **World-language request support.**
    ICU4X/CLDR data now owns locale aliases, likely scripts, and writing direction instead of hardcoded
    language lists. Representative integration coverage includes Latin, Cyrillic, Arabic, Hebrew, Persian,
    Urdu, Indic, Thai, Japanese, Korean, Chinese, and three-letter language codes, plus Arabic's six cardinal
    plural categories and a no-inflection Japanese selector.

30. **Explicit arbitrary-locale module declaration.**
    `declare_module_i18n!(default = "en", locales = [...])` embeds any checked-in locale set while preserving
    the existing no-argument `en`/`ru` compatibility form and custom source form. The engine does not pretend
    to manufacture translated product copy: module owners still provide and review every advertised FTL file.

31. **Opt-in per-locale lazy Fluent parsing.**
    `LazyUiMessages` and `declare_module_i18n!(lazy, ...)` index canonical locale declarations once but parse
    and retain only bundles reached by actual fallback chains. Per-locale `OnceLock` cells make concurrent first
    use deterministic, cache failures, and keep malformed resources fail-soft with inspectable diagnostics.
    Full `validate()`/`prepare()` remains eager and fail-closed. This addresses startup/resident-state scaling;
    compile-time `include_str!` bytes remain in the binary, so downloadable catalogs still require a host adapter.

32. **Shared bounded `Accept-Language` parsing.**
    The framework-neutral parser moved from duplicate host/module implementations into this crate. It enforces
    4096-byte/64-range bounds before parsing, represents q-values as exact thousandths, preserves stable ordering,
    wildcard and `q=0` semantics in the typed result, and offers separate full-Unicode and extension-free catalog
    projections. `rustok-api` keeps its old function name as a compatibility re-export, while Page Builder and the
    admin host consume the shared implementation. Host code still owns source precedence, allowlists and defaults.

33. **Unified cardinal and ordinal plural rules.**
    Vendored Fluent now uses the workspace ICU4X 2.2.0 / CLDR 48.2.1 data for both
    plural rule types. The baked provider's resolved locale is inspected to preserve
    the existing English fallback for unsupported languages. A pinned, private
    `RawPluralOperands` bridge preserves the 19-visible-fraction-digit contract
    that ICU4X's stable `FixedDecimal` conversion truncates to 18 digits.
    Regressions cover Arabic cardinal categories, Japanese no-inflection, English
    ordinals, regional language fallback, unknown-locale English fallback and the
    nineteenth fractional digit. Runtime verification remains open.

## Remaining engineering work

### 1. Public API / semver surface before 1.0

The crate is currently workspace version `0.1.0`. Its public surface is now explicitly tiered: new
module-owned code has an additive high-level `prelude`, while catalog/locale interoperability APIs and
older dependency-backed/module-path exports remain available for compatibility. The public error enums
are non-exhaustive. Existing low-level exports are therefore no longer an unclassified cleanup target.

The repository now owns a deterministic evidence command:

```text
cargo xtask i18n-api-inventory
cargo xtask i18n-api-inventory --json
```

Remaining work before a stable release:
- run and retain the inventory output when proposing any compatibility-only export for narrowing;
- review `same-file-candidate` findings rather than treating conservative textual matches as compiler proof;
- migrate every confirmed in-repository consumer before deprecating or wrapping such an export;
- decide, with that evidence, which dependency-backed types remain intentional interoperability contract;
- reserve actual removals/type wrapping for an explicit pre-1.0 breaking window rather than opportunistic cleanup.

### 2. Native fuzzing infrastructure

Generated boundary validation now exists through the repository-standard `proptest` dependency. The
repository does not currently provide a shared `cargo-fuzz` harness/corpus workflow for this crate, so
introducing a one-off local fuzz subsystem is not required to close the current hardening plan.

If project-wide native fuzz infrastructure is added later:
- add bounded targets for locale normalization/candidate construction and FTL/catalog ingestion;
- keep corpora/input sizes bounded so failures remain reproducible and diagnostics cannot amplify generated input;
- preserve every minimized finding that changes behavior as a deterministic regression test.

### 3. Retained benchmark evidence

The benchmark matrix exists, but optimization decisions should retain actual before/after numbers when a
hot-path change is proposed. Do not replace `BTreeMap`, Fluent storage, or candidate representation based
on intuition alone.

### 4. Locale-aware domain formatting

`UiDecimalFormatter` now provides reusable exact decimal display formatting through ICU4X 2.2,
including grouping and supported Unicode numbering-system preferences. Its bounded decimal strings
preserve scale without a binary-float round trip; callers pass display text separately from numeric
plural selectors. Fluent numeric interpolation and the supported subset of `NUMBER` now use cached ICU4X
decimal formatters in the source catalog locale. Numeric arguments, literals and NUMBER options are
bounded before the vendored Fluent runtime's fallible ICU4X plural-operand conversion. Catalog admission also rejects
numeric literals whose decimal value changes through Fluent's f64 conversion, including numeric
selector keys and named function arguments. Integral DATETIME literals share the runtime
millisecond conversion (including trailing fractional zeroes). Explicit fraction and significant
digit rounding uses ICU4X half-expand semantics, normalizes the numeric selector and scale, and
reports unrepresentable results through scoped callback failure handling. Mixed fraction/significant
options are rejected; this is not the full ECMA-402 option model. Exact percentage and currency
presentation now use `UiPercentFormatter` and `UiCurrencyFormatter` behind a pinned ICU4X
experimental adapter. The public formatters display validated values without rounding.
NUMBER percent/currency styles now reuse the same per-catalog cached formatters; currency
requires an exact string and rejects precision overrides, percent scales a ratio before
optional half-expand fraction rounding. Both return display strings, and direct use as
a selector fails catalog admission. Accounting and full ECMA-402 parity remain pending. ICU4X date/time display is available via
`UiDateTimeFormatter` and `DATETIME` with bounded ISO and UTC millisecond inputs, a finite style
cache, and typed callback failures. An explicit IANA time zone now converts instants with bundled
chrono-tz transition rules and rejects ambiguous/nonexistent offset-free local times. Zoned input
supports explicit offsets and fractional seconds; existing unzoned behavior remains unchanged.
Localized zone names, fractional-second display and full ECMA-402 options remain outside this subset.
All resource admission and strict schema extraction reject unsupported function names, unsupported
options and discarded positional term arguments. String literals/options use the same Unicode
unescaping as runtime Fluent resolution. `try_fluent_args!` checks original Rust integer values
before conversion; compatibility macros and raw Fluent arguments remain available, and migration
of numeric consumers requires workspace inventory evidence. The patched Fluent 0.16 resolver
restores the caller's local arguments after nested term calls, including message indirection and
select branches. The previous scope-loss rejection and its separate static analysis are removed.
Schema extraction uses the same graph validator and rejects conflicts in Fluent's shared identifier namespace. High-level lookup
rejects explicit Fluent error sentinels.
Keep currency precision and
time-zone selection policy with their respective owners and framework/transport concerns outside
this crate.

## Verification matrix

Rust foundation:
- `cargo fmt -p rustok-ui-i18n -- --check`
- `cargo test -p rustok-ui-i18n --all-features`
- `cargo test -p rustok-ui-i18n --test decimal_format_tests --locked`
- `cargo test -p rustok-ui-i18n --test datetime_format_tests --locked`
- `cargo test -p rustok-ui-i18n --test dimension_format_tests --locked`
- `cargo clippy -p rustok-ui-i18n --all-targets --all-features -- -D warnings`
- `cargo check -p rustok-ui-i18n --all-features --target wasm32-unknown-unknown`
- optional measured work: `cargo bench -p rustok-ui-i18n --bench lookup`

Repository API evidence:
- `cargo xtask i18n-api-inventory`
- optional machine-readable evidence: `cargo xtask i18n-api-inventory --json`

Next.js Fluent parity surface:
- `https://github.com/RusTokRs/next-fluent` (`npm test`)

Future test work:
- native fuzz targets only after shared project fuzz infrastructure exists;
- retained benchmark evidence for any further hot-path optimization;
- parity tests in the separately versioned Next adapter for CLDR aliases, likely-script branches, and exact `Accept-Language` q-value behavior;
- reconcile the separate Next adapter's `CURRENCY` / `PERCENT` functions (currently coerce exact
  strings through JS Number, default missing currency to USD, and return successful fallback text
  after Intl option errors) with the Rust exact-display and typed-failure contracts; verify built-in
  NUMBER and DATETIME behavior and generated distribution artifacts there before claiming parity.

## Change rules

1. Keep Leptos, Dioxus, Axum, GraphQL, cookie, header, query and routing dependencies out of this crate.
2. Keep effective-locale source precedence, allowlists and defaults with the host/runtime contract; keep reusable locale/header parsing in this neutral crate.
3. Domain modules own their `.ftl` message files; this crate owns the engine and shared formatting boundary.
4. Do not silently weaken Unicode bidi safety for prettier serialized strings.
5. Keep complete Unicode locale identity distinct from the extension-free Fluent catalog projection; do not silently use calendar/number/collation preferences as message-catalog keys.
6. Keep request-controlled parsing/diagnostics bounded before allocation/logging where the API owns that input boundary.
7. Make performance changes from benchmark evidence rather than replacing simple structures speculatively.
8. Treat public enum/type changes as semver work even while the crate remains pre-1.0.

### Checked macro cutover

The infallible-shape `fluent_args!` and the argument-bearing `t!`/`module_t!`
forms now share `try_fluent_args!` admission. The first invalid value aborts
construction; a rejected set has no usable partial arguments and retains no
original numeric payload. High-level strict resolution keeps the existing
numeric/non-numeric error categories; lenient resolution retains its literal
fallback. Direct upstream `FluentArgs` and preconverted values remain outside
original-integer precision guarantees. Regression sources are authored, not run.

### Numeric selector dependency correction

The release-pinned Fluent 0.16.0 source used by the workspace corrects
exact numeric variant matching to compare values only. Retained source and
licenses are in `crates/utils/fluent-bundle-vendored`; the workspace lockfile
selects that package. Regression cases cover fraction scale, grouping, padding,
ordinal mode, nested rounding, signed zero and preservation of source order
and plural-category behavior. Runtime verification remains open. This correction can
be retired when the upstream compatible release passes the same tests.

### Select variant identity validation

Resource admission and standalone schema extraction reject repeated identifier
keys and numerically equivalent keys within a select expression (including
signed zero). The diagnostic is `BundleBuildError::DuplicateVariantKey`.
Distinct exact numeric and category keys retain Fluent source-order semantics.
Regression sources cover strict and lenient builders, attributes, and independent
select expressions. Runtime verification and cross-adapter parity remain open.

### Missing term interpolation diagnostics

The workspace-patched Fluent resolver now records a missing-variable error for
term-local interpolation, including interpolation through a message reference
or in the selected branch. Optional term selectors keep the default variant
behavior, and external arguments cannot fill term parameters. Strict lookup
returns the existing formatting error; lenient lookup uses its literal fallback.
Regression sources exercise raw Fluent and eager, lazy, prepared and locale-bound
facades, attributes, and optional selectors. Runtime and Next adapter parity
verification remain open.

### Fraction precision boundary consistency

Percent NUMBER now preserves the scaled exact or numeric ratio's visible
fractional scale up to maximumFractionDigits, while retaining half-expand
rounding and minimumFractionDigits as a padding floor. This also preserves
inherited literal/nested NUMBER scale. The shared integral option parser
accepts signed zero wherever zero is within the option's allowed bounds,
without weakening positive precision or negative-value checks. Regression
sources cover eager, lazy and prepared catalogs, rounding carry, zero,
negative amounts, exact strings, literals and nested numeric calls.
Runtime verification and cross-adapter parity remain open.

### Shared locale syntax and variant uniqueness

Request and extension-free declaration canonicalization now share the ICU path.
Repeated base variant subtags are rejected before parser deduplication, including
case and underscore aliases; malformed declarations cannot shadow valid catalog
identities or become usable defaults. Extension payload subtags are not subject to
base-variant uniqueness. Existing length bounds, extension-free declarations and
full request projection remain intact. Regression sources cover eager/lazy
catalog admission, strict preparation, schema extraction, fallback chains and
Accept-Language projections. Runtime verification remains open.

### Accept-Language parameter syntax and preferred-locale path

Malformed parameter names no longer silently promote a range to implicit q=1.
Unknown valid HTTP-token names remain ignored, preserving the tolerance contract.
The preferred-locale helpers share the whole-header bounds and select the first
highest-quality projected locale in a single pass without sorting or deduplicating
all preferences. Rust, Next admin and mobile Dart parser regressions cover the
same malformed-name and unknown-parameter cases. Runtime verification remains open.

### Observed lazy catalog diagnostics

The shared known_diagnostics accessor on eager/lazy facades and the module
macro exposes cached lenient failures. Lazy diagnostics combine declarations
with observed resource failures in canonical locale order and report
MissingDefaultLocale after a declared default fails to load. The original
initialization_diagnostics slice remains declaration-only in lazy mode and
loaded_bundle_diagnostics remains resource-only. Unattempted locales are not
loaded or presumed missing, and a concurrent iterator is not an atomic snapshot.
Regression sources cover alias collisions, failure caching, valid/missing/failed
defaults and macro access. Strict full validation remains separate.
Runtime verification remains open.

### Regional fallback in the TypeScript adapter

The separate next-fluent repository now includes compact region-disambiguated
likely-script candidates, 145 same-language regional parent mappings from CLDR
48.2, and 64-byte raw/canonical locale limits. The admin dependency and its
product workspace pin reference the updated library commit. The adapter keeps
exact extension-bearing configured identities for compatibility. Rust now mirrors
Dart's symmetric regional-script equivalence and common-script branch behavior:
an explicit script is dropped only when it matches the region's CLDR likely script,
and scriptless regional requests may try that likely-script spelling.
Rust also probes each same-language regional parent's equivalent script spelling
before moving to broader parents, matching next-fluent. Regression sources cover
English, Spanish, Portuguese and Chinese parent ordering, conflicting scripts,
and eager, lazy and prepared catalog lookup. Scoped runtime checks remain unrun.
Undetermined-language structural lookup is exact-only in both runtimes; the
Rust caller's configured default and platform fallback still apply independently.
Mirrored header regressions cover malformed duplicate variants alongside ranked
aliases, wildcards and zero-quality exclusions. Runtime verification remains open.
Exact cross-runtime parity still depends on ICU/CLDR versions, alias data, and
the separate Next adapter's policy. Runtime and generated distribution
verification remain open.

### TypeScript formatting hardening

The separate next-fluent adapter preserves large integer arguments in its
CURRENCY/PERCENT helpers, including the existing option-error fallback text.
Its dateTime facade now inherits the configured time zone for undefined per-call
zones, diagnoses refused options without requiring an explicit time zone, and
ignores inherited named-format properties. This is a targeted adapter fix, not
complete parity of NUMBER/DATETIME, decimal scale, or time-zone policies.
Runtime and generated distribution verification remain open.

### TypeScript formatter cache identity

The next-fluent formatter facade now keys flat own-data option records by
primitive type and value, including non-enumerable properties. Inherited,
accessor, object-valued and oversized records bypass the cache rather than
aliasing a different Intl configuration. CURRENCY/PERCENT cache keys use
structured option identities instead of delimiter concatenation. The admin and
product dependency pins and lockfile reference the updated library. The dateTime
facade retains its existing option merging policy. Exact fractional-decimal
formatting, complete cross-runtime parity, runtime and generated distribution
verification remain open.

### Fluent resolver placeable-budget safety

The vendored 0.16 resolver now charges nested inline and pattern placeables
against one 100-placeable budget, records exhaustion once, and emits a bounded
non-recursive placeholder for nested/literal expressions on its error path.
Regression sources cover expansion through acyclic references, literal selectors,
attributes, eager/lazy/prepared lookup, caller fallback and the exact boundary.
Runtime verification remains open.

### Nested term argument frames

Term calls now restore their previous local argument frame rather than clear it.
The redundant scope-effect analysis is removed from schema extraction; transitive
message variables, isolated term parameters, unresolved references and cycle
validation remain unchanged. Regression sources cover nested scopes, selectors,
message indirection, attributes, missing parameters and external argument
isolation. The former public diagnostic variant remains for compatibility.
Runtime verification remains open.

### Runtime cycle identity and schema export

Raw Fluent cycle tracking now compares active AST pattern addresses without
structural traversal. Distinct identical term bodies with different local
arguments can resolve without a false cycle. Strict UI admission continues to
reject all static cycles. The schema worklist no longer clones a complete set
on every root validation or at export; it moves validated message variable sets
out of the memo after the full graph pass. Regression sources cover raw cycle
identity, true cycles, shared dependencies and isolated term parameters.
Runtime verification remains open.

### FTL parser nesting bound

The pinned fluent-syntax 0.12.0 source is patched workspace-wide to limit
combined active placeable and call-argument recursion to 64 frames before
recursive descent. Both parser modes share the bound, including attributes;
error recovery restores the counter. No dependency version changes. Regression
sources cover exact boundaries, large malformed input, recovered entries,
nested calls and select variants, flat siblings and literal/comment contents.
Cargo.lock source metadata is updated to the existing-version path patch.
Runtime, lockfile and build verification remain open.

### Bounded transitive schema materialization

The per-resource variable expansion budget charges every attempted insertion
before copying a name and merges repeated references to a target only once
per pattern. The budget is independent of graph depth, preserving deep chains
with small variable sets. A typed, payload-free SchemaExpansionLimit diagnostic
is propagated through admission and schema extraction. Regression sources
cover quadratic variable expansion, shared references, strict/lenient and lazy
catalog paths. The limit is a work proxy; raw input size and aggregate catalog
memory remain separate concerns. Runtime and performance verification remain open.

### Nested Fluent function diagnostics

Interpolation and selector function resolution now share a diagnostic-aware
callback path. Failed arguments or referenced patterns do not become successful
inputs to enclosing functions; unknown functions and failed registered callbacks
report raw resolver errors. Specific high-level NUMBER/DATETIME error variants
remain stable when the only resolver diagnostics are generic function failures.
Regression sources cover nested calls, reference arguments, selectors, missing
arguments and subsequent successful lookups. Runtime verification remains open.

### Bounded Fluent output and argument materialization

Each formatted buffer uses a bounded writer that rejects chunks before copying.
The single-text fast path and final transformed output are checked as well.
String arguments share a per-resolution byte budget, including cloned variable
values, decoded literals, intermediate references and callback string results.
Limit failures stop outer callbacks, preserve one typed resolver diagnostic and
discard raw formatted output; streaming writers can retain a bounded prefix.
The 1 MiB bound is a protective policy, not a measured memory cap. User callbacks
and transforms can allocate before their result length is checked. Regression
sources cover multibyte boundaries, repeated interpolation, raw writers,
function arguments and subsequent lookups. Runtime verification remains open.

### Source admission and argument-count bounds

Shared preflight checks bound individual FTL source bytes, total declared
source bytes and declaration count before indexing or parsing. Eager and lazy
admission reject an oversized envelope as a whole; the per-resource size check
preserves existing first-wins and fail-soft behavior within that envelope.
Both vendored parser modes reject the 65th positional/named argument before
recursive argument parsing, including attributes and error recovery. Limits
are protective policy, not measured heap bounds; aggregate expanded schemas
and externally constructed raw AST values are outside the source envelope.
Regression sources cover exact resource/argument boundaries, duplicate
catalog declarations and strict/lenient/lazy paths. Runtime verification remains open.

### UTF-8-safe Unicode escapes

Malformed hexadecimal escape diagnostics include a complete offending scalar
rather than a single byte, and attribute parsing retains the diagnostic.
The shared Unicode decoder consumes ASCII hexadecimal prefixes and complete
Unicode scalars, safely handles truncated/unknown escapes and supports the
parser-accepted escaped opening brace. Invalid scalar replacement is preserved;
plain strings retain the borrowed fast path. Regression sources cover owned
and borrowed parser input, both parser modes, error recovery, direct decoder
parity, writer failures and eager/lazy/prepared formatting. Runtime verification
remains open.

### Shared resolver work budget

Numeric callback trees and large variant/attribute lists can perform substantial
work without exceeding byte or placeable budgets. Count pattern elements,
function/term calls, arguments, variant scans and attribute scans in a shared
4096-step budget, terminate on exhaustion and preserve one typed diagnostic.
Regression sources cover numeric-only callback trees, streaming, variant and
attribute searches, facade errors and subsequent successful resolutions.
This policy is not a wall-clock limit; runtime verification remains open.

### Fractional precision inheritance

An explicit minimum fractional precision is a padding floor for decimal NUMBER,
not an instruction to erase a literal or nested NUMBER's visible fractional
scale. Preserve inherited scale up to the explicit maximum before normalizing
the selector. Regression sources exercise eager, lazy and prepared lookup,
maximum clamping and plural selection. Runtime verification remains open.

### Targeted DateTime / TimeZone parity follow-up

IANA time-zone names now accept ASCII case variations in both the direct formatter
and Fluent DATETIME admission/runtime, matching Intl identifier comparison. The
bounded bundled chrono-tz database remains the authority; invalid zones and DST
ambiguities remain typed failures. Direct and catalog regressions were added.
Scoped Rust verification is pending maintainer execution.

The strict temporal input follow-up reuses the zoned ISO parser for unzoned
DATETIME strings: offset-bearing values are displayed in UTC, offset-free
wall times retain their fields, and fractional seconds share the same bounded
grammar. Catalog admission and runtime use the same resolver. The Rust tests
are pending execution.

The Fluent DATETIME runtime follow-up applies the existing safe-number admission
contract in the callback itself, including direct raw bundle formatting. Regression
sources cover malformed raw FluentNumber options, fallback source-catalog locale,
and terminal date/time errors in eager, lazy and prepared catalogs. No new host
context or cache owner is introduced. Scoped verification remains pending.

Calendar systems follow-up: direct date/time formatting now uses ICU4X's strict
preference conversion instead of silently discarding invalid known preference
values (this does not prove support for every syntactically valid numbering system). Calendar conversion and hour-cycle/numbering-system regression sources
were added. The catalog locale remains extension-free; Fluent calendar overrides
and exact cross-engine calendar/data parity are not implemented by this change.
Scoped verification is pending.

Fluent calendar preference follow-up: literal calendar, hourCycle and numberingSystem
options use ICU4X's typed preferences in admission and runtime. Overrides preserve the
source-catalog language. The default style cache is unchanged; an additional bounded
64-entry per-bundle preference cache releases its lock before ICU construction and
formatting. Exact supported data and runtime verification remain pending.

Plural rules follow-up: the vendored ICU4X raw operand adapter rejects
unnormalized rounding/dimension options and integer spellings that differ from
the stored binary64 integer. The UI NUMBER path continues to own rounding and
visible scale normalization. Regression sources cover signed operands, the
19-digit boundary, cardinal/ordinal categories across en/ru/ar/ja, and source
catalog fallback. Exact large decimal selection and compact/exponent operands
are outside the supported Fluent numeric contract. Verification is pending.

Exact numeric admission follow-up: raw vendored Fluent now rejects lossy
source literals when resolved and validates numeric selectors before any
variant matching, including exact-only/default-only selects. High-level
catalog admission continues to inspect all branches and detect duplicate
numeric variant keys. No new dependency or numeric engine is introduced.
Regression execution remains pending.

Resolver integrity follow-up: reported selector failures stop before variant
execution, unknown callees are rejected before arguments, and argument
resolution stops at the first failure. Failed term arguments never enter a
partial local scope. Missing optional term selectors keep their documented
default behavior. The vendored raw resolver retains independent-placeable
diagnostics; ordinary UI lookups remain terminal on formatting errors.
Scoped verification is pending.

Term scope isolation follow-up: raw term resolution finds the precise
attribute/value target before argument evaluation, charging each attribute
comparison only once. Missing attribute selectors cannot execute callbacks
through discarded arguments. Existing local-frame restoration remains intact;
regression sources cover parent-local and external values after failure and
successful attribute selection. Scoped verification is pending.

Resolver resource limit follow-up: placeable exhaustion now joins work and
UTF-8 output exhaustion in the common fatal-limit predicate. Buffered raw
formatting discards its partial result; streaming reports a write failure
without attempting subsequent callbacks. The regression source covers the
100/101 boundary, both raw paths and independent subsequent resolution.
Scoped verification is pending.

Catalog admission follow-up: the vendored runtime parser validates the same
comment prefixes and required separating space as the reference parser while
still discarding comments and avoiding comment allocations. Invalid comments
are diagnosed through ordinary parser recovery even in raw FluentResource.
The UI bundle builder no longer needs a second conditional full parse for
comment validation. Regression sources cover mixed valid/invalid comment
blocks, CRLF, EOF, recovery and schema/bundle admission. Verification pending.

### Explicit resolver error arguments

The vendored Fluent resolver diagnoses explicitly supplied `FluentValue::Error`
variables during interpolation and selector evaluation. They cannot enter a
selector's default branch. Omitted term-local selector parameters still use
that branch without inheriting external arguments. Low-level regression
sources cover both paths; scoped Rust verification remains pending.

### Private term graph validation without schema materialization

Term values and attributes remain in the complete reference graph, including
unreachable nodes and cycles. Their local variable sets are not inherited by
public message callers, so the graph completion memo no longer expands these
unused schemas. The public schema expansion budget and all public variable
unions remain unchanged. Regression sources cover thousands of shared term
references and unreachable missing/cyclic dependencies. Verification pending.

### Decimal NUMBER grouping parity

Decimal NUMBER accepts numeric boolean flags (0/1, including signed zero)
for useGrouping alongside the existing string booleans, matching next-fluent.
Admission and runtime share the bounded option validator; nested NUMBER calls
retain or override grouping without changing the numeric selector. Currency and
percent dimension option policies remain unchanged. Regression sources cover
English/German, eager/lazy/prepared lookup and invalid grouping flags.
Scoped verification remains pending.

### Raw number padding output limit

Raw resolver numeric interpolation and function output now reject requested
fraction padding beyond the 1 MiB output limit before stringification can
silently drop the requested precision. The public non-diagnostic number string
helper retains its bounded compatibility behavior; custom formatters keep their
own formatting contract. Regression sources exercise exact limit, over-limit,
streaming, callback output and fresh resolution. Verification pending.

### Exact dimension grouping and cross-runtime contract

Display-only currency and percent NUMBER accept numeric `useGrouping: 1`
like decimal NUMBER. Locale-default grouping remains mandatory; false, zero,
and non-boolean flags still fail admission. Exact money strings retain their
supplied scale and currency formatting never adds rounding. The Next adapter
uses CURRENCY/PERCENT and Intl precision options; matching explicit precision
can produce the same display, but defaults and invalid-input policies differ.
Regression sources cover both locales, exact large values, all catalog modes,
and rejected grouping flags. Scoped verification remains pending.

### Non-hour zone transitions and strict ISO boundaries

Added shared regression vectors for Lord Howe's 30-minute DST transitions,
Apia's skipped civil date, century leap years, nanosecond truncation at a date
boundary, unknown offsets and year rollover. Rust permits unambiguous wall
time in an explicitly chosen IANA zone; next-fluent requires an explicit
instant for zoned formatting. Both reject ambiguous/nonexistent wall times.
The difference remains intentional; no timezone algorithm or dependency was
changed. Rust verification remains pending.

### Reentrant initialization diagnostics

Eager and lazy catalogs publish their immutable results with OnceLock, then
claim diagnostic emission with an atomic flag before invoking external tracing
subscribers. No logging Once lock is held across subscriber callbacks, so
reentrant diagnostic reads or fallback lookups do not deadlock. Other threads
may read the complete report while the logging owner is still emitting it.
Regression sources cover eager, lazy declaration and lazy resource reentry
with a bounded test timeout. Verification pending.

### Bounded resolver diagnostic retention

The raw Fluent resolver now budgets owned diagnostic identifiers separately
from formatted output and materialized arguments (1 MiB per resolution).
Repeated failed selectors can otherwise clone a long identifier without
writing its placeholder. The existing fatal output-limit diagnostic stops
resolution before retaining excess payload, while previously collected errors
remain inspectable. Regression sources cover buffered and streaming output
and a fresh successful resolution. Verification pending.

### Remaining argument capacity and numeric metadata

The resolver limits temporary literal/reference argument writers by the
remaining cumulative argument capacity at entry. Oversized chunks are rejected
before copying or evaluating subsequent placeables. Numeric currency metadata
is charged before cloning argument values and on callback return. The bound
covers known payloads, not arbitrary host callback allocations or opaque
custom types. Regression sources exercise exact capacity, over-limit metadata,
and early rejection before side effects in a temporary reference. Verification pending.

### Partial custom formatter fallback

Raw numeric interpolation checks padding when a custom formatter declines a
value, not only when the formatter is absent. Numeric literals, arguments and
function results use the checked fallback; successful custom formatting retains
its behavior. Regression sources cover buffered and streaming output, declined
and handled values, and subsequent valid interpolations. Verification pending.

### UTF-8-safe parser diagnostic ranges

Full and runtime parser diagnostics now expose source-sliceable UTF-8 ranges,
including EOF. Unknown escapes retain the full offending scalar and survive
attribute parsing; later entries remain recoverable. This is diagnostic-only
hardening, not a change to valid FTL escape syntax or user text sanitization.
Regression sources cover ASCII, multibyte, truncated and attribute escapes.
Verification pending.

### Leading BOM and catalog admission parity

Both Rust parser modes accept a single file-leading BOM without changing
original diagnostic offsets or source-byte accounting. Catalog construction
and schema extraction therefore share the Next adapter's leading-BOM policy.
Regression sources cover LF/CRLF, first-entry retention, empty/comment-only
resources, attributes and strict duplicate rejection. Next resource overrides
remain a distinct last-wins contract. Scoped verification pending.

### Select default marker admission

Both Fluent parser modes now reject dangling default markers instead of
accepting selects without an actual default variant. Valid default-only and
non-final default variants retain their syntax. Regression sources cover
recovery, messages, attributes, terms, and strict/lenient catalog admission.
Scoped verification pending.

### Direct numeric matching and cross-locale plural vectors

The public Fluent value matching helper now rejects invalid numeric operands
before exact comparison, consistent with runtime selector admission. Added
shared NUMBER-based CLDR vectors for English, Slovenian, Latvian, Welsh,
Polish and Portuguese regional rules. The Next adapter's unwrapped numeric
variables still use Intl's default fractional rounding; explicit NUMBER
preserves scale. That remaining parity gap needs a rebuilt Next resolver.
Scoped verification pending.

### Missing optional arguments and callback results

A supplied `None` remains representable by checked argument construction,
but reading it is a formatting failure, consistent with absent external
arguments and Next's null/undefined handling. A callback returning None is
also a failed call. Neither can silently select a default or invoke a parent
callback. Unused optional values, empty strings and omitted term-local
selectors retain their semantics. Added cross-facade alias, attribute and
terminal fallback regressions plus raw callback regressions. Verification pending.

### Aggregate retained schema budget

Strict catalog construction and schema parity validation charge retained public
value and attribute variable sets across locales against a 64 Mi-unit budget.
This supplements the independent per-resource expansion budget without adding
new error variants or changing lazy/lenient admission. Units are a retention
proxy, not an exact heap measurement. Verification pending.

### Retained schema structure accounting

The aggregate strict-catalog schema budget now charges public message owners,
value and attribute patterns, and each retained caller variable. Previously a
large collection of variable-free entries consumed no aggregate schema units.
The 64 Mi-unit limit, error variant and per-resource variable expansion
accounting remain unchanged. The structural charge is logical, not a measured
allocation size; lenient and lazy runtime loading still do not retain a global
schema map.

### Cross-runtime formatter parity: exact display vectors and outstanding contract gaps

Rust and the separately maintained `RusTokRs/next-fluent` package now have
matching English (en-US) regression vectors for exact currency strings beyond
the JavaScript safe-integer range, domain-supplied four-digit currency scale,
negative amounts, leading zeroes, percent half-expand ties on both signs,
carry into a whole percent, and explicit two-digit percent padding. The Rust
vectors cover eager, lazy and prepared resolution. The Next vectors exercise
the published runtime with explicit fraction options. These are authored
regressions, not executed verification evidence.

The remaining source-level differences must not be confused with verified parity:

| Surface | Rust | Next | Outstanding alignment |
| --- | --- | --- | --- |
| NUMBER | Decimal NUMBER safe-integer magnitude, ICU4X display; fraction 0–19, significant 1–21 | Safe JS integer selector, Intl display; same explicit precision bounds | Check inherited options, signed zero and invalid literal admission; raw interpolation retains separate contracts |
| DATETIME | Style-based ICU4X output; default medium date; explicit Fluent zone requires instant | Intl component/style options; explicit zone rejects civil input; default native Intl date | Align default date format and remaining option differences; direct Rust local-wall-time API remains separate |
| Currency | NUMBER style currency, explicit uppercase code and exact string; preserves domain scale, no catalog rounding | CURRENCY, defaults to USD and Intl currency precision; accepts coercible values | Shared FTL spelling, strict input/code admission and explicit money scale contract |
| Percent | NUMBER style percent; exact ratios, preserves scaled authored precision subject to explicit bounds | PERCENT; Intl default rounding, supports explicit fraction options | Shared FTL spelling, exact input admission and default precision |
| Invalid options and fallback | Strict catalog/schema admission and typed runtime formatting failure | NUMBER/DATETIME throw during resolution; CURRENCY/PERCENT may return fallback text or warn | Align validation and terminal error/fallback reporting without exposing partial output |

Do not add implicit currency rounding to the Rust money display adapter to
imitate Intl defaults. The domain owns currency choice and monetary scale.
Do not claim byte-for-byte locale parity across different CLDR/ICU versions
without cross-runtime evidence. Next source changes require regeneration of its
tracked `dist/`; no generated output was edited for this test-only continuation.
Scoped builds, tests, and parity verification remain pending.

### Direct currency and percent FTL functions

Rust registers `CURRENCY` and `PERCENT` alongside `NUMBER` and `DATETIME`.
The direct forms and NUMBER dimension styles share the same option parser,
strict catalog admission, numeric failure classification and per-catalog
formatter cache. They cannot override their style or serve as direct selectors.
Currency still requires a domain-scaled exact decimal string and explicit
uppercase currency; percent retains its exact ratio and bounded precision
contract. This closes the function-name mismatch without changing the money
domain or introducing a second implementation. The Next package still has
different default precision, input coercion and fallback semantics; complete
cross-runtime parity is not established. Scoped verification remains pending.

### Decimal NUMBER safe-integer boundary

Decimal NUMBER now applies the shared safe-integer magnitude (2^53 - 1)
to its input and normalized result, including direct numeric literals at
catalog admission. A value that rounds beyond the shared range fails rather
than becoming an unsafe selector. Exact strings, raw Fluent interpolation,
and currency/percent display retain their independent existing bounds.
The Next implementation already checks this boundary; matching runtime
vectors cover both signs, exact variant selection, nested rounding and the
19-digit fractional boundary. Rust admission still rejects unsafe literals
earlier than Next resolution. Scoped verification is pending.

### Signed zero and nested NUMBER precision

The Rust NUMBER normalizer explicitly preserves the original decimal sign
when applying rounding, including negative magnitudes that become zero.
Signed zero remains equal to zero for exact variant matching and does not
change CLDR plural operands. Shared regression vectors cover literal and
argument negative zero, half-expand ties, nested fraction/significant
precision transitions, retained integer padding and grouping, and plural
selection after normalization. These vectors are authored but unexecuted.
External FluentNumber option admission and TypeScript source/distribution
alignment remain separate work; no broad parity claim is made.

### Nested DATETIME values and option inheritance

Rust Fluent DATETIME now carries a bounded typed temporal value and its
explicit options alongside validated display text. Outer DATETIME calls
inherit explicit styles, preferences and zone, then override supplied keys.
Changing the zone converts the original instant, including a wall time
previously resolved in a zone. The default medium date remains implicit.
Direct DATETIME selectors are rejected instead of matching localized text.
The public direct Rust formatting API and its explicit local-wall-time
support remain intact. Next still rejects civil values with explicit zones
and has a different default date format; these are not claimed as parity.
Matching nested-instant, style and calendar vectors are pending execution.

### Shared Fluent DATETIME civil/instant policy

Supersedes the earlier Fluent local-wall-time difference: a catalog
DATETIME call with an explicit timeZone now requires an instant, including
nested calls. Offset-free date/time literals with an explicit zone fail
catalog admission, and runtime civil values fail with DateTimeFormattingFailed.
The direct Rust UiDateTimeFormatter::format_in_time_zone API retains explicit
resolution of unambiguous wall times and typed gap/overlap errors. This is an
intentional Fluent compatibility change; migrate zoned civil input by resolving
it in the domain first and passing an offset-bearing instant or Unix milliseconds.
The common regression vectors cover spring gaps, fall overlaps with both
offsets, civil values without a zone, leap/century boundaries, and year rollover.
Default date style and other ECMA-402 options remain separate parity work.
Scoped verification remains pending.

### Formatter defaults: portable subset and remaining policy differences

Decimal NUMBER preserves the admitted visible fraction (up to 19 digits)
unless an explicit precision ceiling or significant-digit mode changes it.
Do not substitute Intl's ordinary three-fraction-digit default. Rust PERCENT
also preserves the original sign after scaling and rounding, including zero.
The default regression vectors distinguish native defaults from portable
explicit options rather than pretending all defaults already match.

| Function | Rust default | Next default | Portable usage today |
| --- | --- | --- | --- |
| NUMBER | Preserve visible fraction and grouping | Preserve visible fraction and grouping | NUMBER with explicit precision if rounding is needed |
| DATETIME | Medium date; UTC | Native numeric date; configured zone or UTC | Explicit dateStyle and zone for instants; civil dates without zone |
| CURRENCY | Exact supplied scale; explicit currency | Currency minor-unit precision; USD if omitted | Explicit uppercase code and domain-scaled string; Next explicit matching precision |
| PERCENT | Exact scaled ratio; no rounding | Intl integer percent | Explicit matching minimum/maximum fraction digits when rounding is intended |

Keep the money domain's exact scale and separate numeric selectors. Do not
change the existing Rust defaults to simulate Intl's implicit money rounding.
Next runtime changes require its repository-prescribed build and dist check,
which are unavailable in this session. Matching vectors and separate
default-policy regressions are authored, not executed. Default date style,
currency admission and percent defaults still need Next implementation work.

### Strict formatter admission and terminal fallback

Rust rejects statically impossible direct compositions of built-in functions
before resolution: localized currency/percent display is not another
formatter's domain input, typed DATETIME is not a numeric operand, and
NUMBER is not an exact currency string. Valid NUMBER-to-NUMBER,
NUMBER-to-PERCENT, NUMBER-to-DATETIME and DATETIME-to-DATETIME compositions
remain supported. This is deliberately not a general expression type checker;
dynamic input still uses runtime validation.

Regression vectors distinguish a missing message (locale fallback allowed)
from a present message or attribute whose formatter fails (terminal error,
no partial output or fallback-locale substitution). Next's NUMBER/DATETIME
strict translation path already follows the terminal-error policy. Next's
legacy CURRENCY/PERCENT callbacks still coerce inputs and may return display
fallback text without a resolver error; catalog checking also does not yet
validate those two built-ins. NUMBER(DATETIME(...)) remains a separate
cross-runtime difference. Do not claim full strict parity until Next source
and generated artifacts can be rebuilt together. Tests remain unexecuted.

### Next strict dimension admission and generated-output status

Next source commit `758f2f50c0af551fea093198527165ee3c13fa74` replaces
CURRENCY/PERCENT's warning and text fallback with terminal resolver errors,
requires explicit uppercase currency codes, rejects malformed exact decimal
strings and unknown/contradictory options, and extends its catalog checker to
both direct display functions. This supersedes the earlier legacy
coercion/fallback finding at the **source** level. Existing valid Next-specific
numeric/bigint currency inputs, explicit currency rounding and alternate
currency display styles remain compatibility extensions. Default precision
and the narrower Rust currency operand/option contract are still different.

The Next repository already has a CI-generated-dist artifact and a guarded
Sync generated dist workflow for main. No generated file was edited by hand.
At the time of this entry, the source commit is on main and its CI run
[49549271321](https://github.com/RusTokRs/next-fluent/actions/runs/49549271321)
is pending; artifact synchronization, scoped build checks and all regression
results are unverified. Do not report the published dist runtime or full
cross-runtime parity as verified until those gates are observed.

### Exact display defaults aligned in Next source

Next source commit `89695f42e41c91ac26fd1a9ae66e007f27864ee3`
now preserves supplied currency scale and scaled percent precision by default,
instead of using Intl minor-unit/integer defaults. An explicit minimum is a
padding floor; an explicit maximum is a rounding ceiling. Shared Rust/Next
regressions cover exact strings, trailing zeroes, literal and nested percent
operands, and the 100-fraction-digit common output boundary. Rust preserves
wider exact scales (within its input bound); Next rejects output scales above
100 unless explicit rounding makes them representable. The Next-specific
currency precision options, alternate display styles and numeric/bigint
currency inputs remain extensions, not part of the portable FTL subset.
Next generated output and scoped verification remain pending. No Rust
runtime change is needed for these default-scale semantics.

### Next default DATETIME presentation and direct composition checks

Next source commit `6e85a4fcf2dfd4fa1925a265d2be6ee0ba8eaefa` aligns
the implicit Fluent DATETIME default with Rust medium date presentation,
retains explicit options separately for nested calls, and rejects
date operands and irrelevant currency/unit display options in decimal
NUMBER. Its catalog checker now diagnoses direct incompatible built-in
compositions and direct display selectors, respecting application overrides.
Standalone Next dateTime() is unchanged. Explicit Intl component options,
currency numeric inputs and rounding extensions, exact-output scale limits,
locale data differences, and admission timing remain distinct. This is a
source-level alignment, not a verified generated distribution or complete
parity claim. Regression and build verification remain pending.

### Shared percent numeric operand boundary

Fluent PERCENT and NUMBER style percent now use the same safe numeric
operand boundary as decimal NUMBER, before scaling. Quoted exact decimal
ratios and direct domain formatting retain their independent wider
precision contract. This deliberately rejects numeric ratios outside the
safe ECMAScript integer range; callers needing larger exact values must
pass decimal strings. Regression cases distinguish input admission from
large, exact scaled display output. Verification remains pending.

### External numeric metadata and shared plural categories

Next source commit `e37594b021144ccf3e0468f5a9071a4d0477d967` rejects
unsupported inherited numeric options and prevents display helpers from
silently ignoring pending rounding on external FluentNumber operands.
Rust's checked decimal domain now also rejects non-default currency display
metadata. Next still supports explicit inherited rounding on NUMBER itself;
Rust requires caller-owned numbers to be normalized first. This difference
is retained rather than claiming identical external wrapper APIs.

The shared cardinal corpus now includes Russian and Arabic rounded and
scaled operands in addition to English, Slovenian, Latvian, Welsh, Polish,
and regional Portuguese. Ten new vectors cover zero, one, two, few, many
and other categories after numeric normalization. These are pinned expected
results, not proof of identical ICU4X/Intl CLDR data across all locales.
Build, generated output and regression verification remain outstanding.

### Explicit calendar and numbering-system parity vectors

Next source commit `875fdfff82a15023b6f6c0bcb5af28b26a044901` validates
inherited DATETIME option names and presentation types before Intl
coercion. Both repositories pin explicit Gregorian, Buddhist, Japanese
and Islamic-civil calendar vectors, four numbering systems (latn, arab,
arabext, deva), nested preference overrides and repeated formatting.

Rust intentionally separates extension-free Fluent catalog identity from
complete Unicode formatting locales; Next bundle locales retain Unicode
extensions. Portable FTL therefore specifies calendar, numberingSystem
and hourCycle explicitly rather than relying on request locale extensions.
Calendar year markers and localized time digits are shared expectations;
calendar punctuation and era strings are compared against each runtime's
own formatter, not asserted byte-identical across CLDR versions.
Next's preceding generated-output sync reached main at
`68fa3d1f2d6071846e3f15467847eca588c98095`; the new source changes and
regression corpus still require build and test verification.

### Portable NUMBER dimension style syntax

Next source commit `27b5c55fbb527e4590c091ed8a47dbadd4efba98` adds
NUMBER style currency and percent using its existing direct display
formatters. The checker now recognizes these styles for operand probing,
direct composition checks and display-only selector diagnostics, preserving
custom-function overrides. The corresponding Rust runtime already supports
both aliases; a matching corpus covers exact large currency strings,
leading/trailing zeroes, percent rounding, nested numeric precision and
decimal NUMBER. The shared subset retains domain-scaled currency strings
and bounded percent options; Next-specific numeric currency operands,
currency rounding and alternate currency display options remain extensions.
This is source-level functional alignment. Generated Next output is owned
by its build/sync workflow; scoped runtime verification is pending.

### Explicit time components and fractional-second display

Rust Fluent DATETIME now admits a bounded time-only component subset: numeric or
2-digit hour, 2-digit minute, optional 2-digit second, and 1–3 fractional-second
digits with seconds. ICU4X formats the components using localized patterns;
explicit options survive nested calls and zone conversion. Style shortcuts and
component options are mutually exclusive. Component combinations share the
existing bounded preference cache. The direct Rust style API is unchanged.
The matching Next component syntax is already supported in source. Shared
regression vectors are authored; local Rust compilation, tests and Next runtime
verification remain pending. Date components, localized zone names and the
remaining number/unit/relative/list formatting extensions are not delivered here.

### Explicit date-only components

Rust Fluent DATETIME now uses ICU4X date and calendar-period field sets for
standalone year/month/day/weekday and the supported combined date fields,
including numeric-year and abbreviated-era display. Widths follow ICU4X
length/alignment/year-style options; impossible combinations are rejected
rather than synthesized from separate localized strings. The bounded cache
keys include the authored date components. Matching Next regression vectors
cover civil dates, nested options and zone rollover; Next retains broader
Intl component options. This is a bounded source-level extension, not full
ECMA-402 parity. Compilation, tests, and distribution verification are pending.

### Localized UTC offset components

Rust time-only component formatting accepts shortOffset and longOffset via
ICU4X localized offset field sets, using chrono-tz's offset at the original
instant rather than an ambiguous wall time. Both styles require an instant,
even without an explicit zone. Nested calls retain display options and
recompute the offset after a zone override. Shared DST/offset vectors are
added to both runtimes; Next's specific/generic names remain extensions.
Local compilation and runtime verification remain pending.

### Specific and generic zone names

The existing time-only component path now accepts all six ECMA-402 zone-name
styles, using ICU4X's specific/generic field sets with the IANA identity and
chrono-tz offset at the source instant. No new dependency or manually composed
zone label is needed. CLDR name fallback and the pre-1970 metazone timestamp
limitation remain engine-owned. Shared tests cover winter/summer names, DST
overlap, and nested zone changes. Full compilation and tests remain pending.

### Currency display modes

Rust adds native ICU4X narrow-symbol and localized currency-name modes to
CURRENCY and NUMBER currency aliases, with a public UiCurrencyDisplay option.
The exact decimal input and domain-owned precision contract remain unchanged.
Named currency data is loaded on demand without a currency-keyed retained
cache; unavailable names fail explicitly. Code display remains a Next-only
option because the pinned ICU4X currency width API does not expose it.
Shared regression vectors cover symbol width, singular/plural names and
amounts beyond binary64 exact integer range. Compilation and tests pending.

### Dimension grouping and signs

Percent now uses ICU4X's configurable decimal formatter for grouping and
its signed percent pattern for explicit plus. Both dimension styles apply
fixed_decimal's sign display strategy after precision normalization without
changing exact currency scale. Fixed cache slots separate grouping modes;
no input-driven cache keys are introduced. Currency grouping and accounting
patterns are not exposed by the pinned formatter API. Decimal NUMBER must
retain numeric selector identity; arbitrary sign metadata remains pending.
Shared regression vectors exercise rounded negative zero and grouping.
Compilation and full runtime verification remain pending.

### Measurement unit display

UNIT and NUMBER unit aliases use the pinned ICU4X unit formatter with a
shared simple-unit allowlist and three widths. Exact scale and plural forms
are preserved; sign modes reuse fixed_decimal. Admission rejects unsupported
options, direct selectors and incompatible compositions. No new dependency
or unbounded unit cache is introduced. Compound units, conversion and unit
rounding remain outside this first portable subset. Tests pending.

### Relative time display

RELATIVETIME uses native ICU4X data for eight units, three widths and two
numeric modes. The caller supplies the signed relative offset; no clock is
read. The shared bounded numeric contract ignores authored trailing zeroes
and admits at most three meaningful fractional digits. No retained input-keyed
cache or dependency is added. Static validation and runtime failure paths
reuse existing display-only number contracts. Shared tests pending execution.

### Localized list display

LIST uses the already locked ICU4X list formatter through an explicit
workspace dependency. A bounded variadic string argument contract avoids
custom list carriers in Fluent. All three list kinds and widths are exposed;
static admission and runtime validation reject unsupported options and
numeric operands. Shared vectors cover empty, singleton and contextual
Spanish conjunctions. Runtime verification remains pending.

### Verification: zero-offset presentation

UI I18n Verify run 49584434277 compiled the crate and passed 34 of 35
DATETIME tests. The remaining vector exposed ICU4X 2.2's numeric zero-offset
presentation (en-US GMT+0), unlike Intl's GMT. Keep separate expected
strings for this documented engine difference rather than rewriting localized
text. The offset and instant semantics still agree; exact text parity does not.
Full verification must continue through the remaining test binaries.

### Verification: argument admission and runtime ICU versions

Run 49585911231 passed all 35 datetime tests and 27 of 28 dimension tests.
The remaining failure concerned an overprecision numeric argument rejected
before the percent callback. Assert InvalidNumericArgument at that boundary
and NumericFormattingFailed for otherwise admitted but unsafe shared
operands. Preserve both validation layers. Node CI also produced GMT+0,
so the zero-offset textual difference depends on the Intl runtime version.
