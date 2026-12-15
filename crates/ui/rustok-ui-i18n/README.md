# rustok-ui-i18n

For full public interface and contract definitions, see [CRATE_API.md](CRATE_API.md).

## Purpose

`rustok-ui-i18n` provides framework-agnostic UI message catalog helpers for
RusToK module-owned UI packages and future UI adapters.

## Architecture & Modules

The crate is structured into focused domain modules:

- `locale`: complete Unicode locale normalization (`normalize_unicode_locale`), ICU4X/CLDR alias canonicalization, Fluent catalog-identity projection (`normalize_locale_tag`), locale directionality (`locale_text_direction`), canonical admin locale resolution (`normalize_admin_locale`), and structured fallback candidate chains (`locale_candidates`).
- `accept_language`: bounded, exact-q `Accept-Language` parsing and Unicode/catalog preference projections; host/runtime still owns precedence and tenant/user policy.
- `bundle`: Concurrent Project Fluent (`.ftl`) bundle (`build_fluent_bundle`) and catalog (`build_fluent_catalog`, `try_build_fluent_catalog`, `bundle::build_fluent_catalog_report`, `FluentCatalog`) construction with Unicode bidi isolation enabled for interpolated values.
- `messages`: Core thread-safe UI message facade (`UiMessages`), fail-closed prepared runtime (`PreparedUiMessages`), borrowed translator (`UiTranslator`), prepared per-locale translator (`UiLocaleTranslator`), source-locale provenance (`ResolvedMessage`), compound-message attribute lookup, transitive message/term schema validation, stack-buffered safe kebab-case key conversion (`with_kebab_key`), strict/lenient candidate resolution, and cached lazy-initialization diagnostics.
- `lazy`: Opt-in per-locale Fluent parsing (`LazyUiMessages`, `LazyUiLocaleTranslator`) for large embedded locale sets while preserving the same fallback, formatting, provenance, and validation contracts.
- `error`: Typed errors (`BundleBuildError`, `I18nError`) for locale, catalog, lookup, and formatting failures. Both public error enums are non-exhaustive; downstream matches must retain a wildcard arm so new diagnostics can be added compatibly.
- `macros`: Ergonomic macros (`declare_module_i18n!`, `fluent_args!`, `t!`, `module_t!`). `declare_module_i18n!` also generates a `#[cfg(test)]` contract module so every declaring package runs fail-closed catalog validation as part of its own test suite.

## Responsibilities

- Manage Project Fluent (`.ftl`) message catalogs with natural grammar, selectors, pluralization, and parameter interpolation.
- Provide thread-safe concurrent bundle management via `UiMessages` (`Send + Sync`).
- Preserve Project Fluent Unicode directional isolation around interpolated values so mixed LTR/RTL UI text renders safely.
- Resolve message values and attributes from the host-provided effective locale with stack buffering for dotted keys up to 128 bytes.
- Return the canonical source locale on provenance-aware lookup paths, so callers can observe parent/default fallback without duplicating resolver logic.
- Validate message IDs against Fluent's ASCII identifier grammar (with documented dotted aliases) and reject Unicode control characters before lookup.
- Accept arbitrary well-formed Unicode locale requests, canonicalize deprecated CLDR aliases, and safely project formatting/private-use extensions onto extension-free Fluent catalog identities.
- Apply a structured platform UI fallback chain (exact locale -> CLDR-equivalent regional spelling -> all variants removed as one layer with the same equivalence -> same-language regional parents -> likely-script parent -> region/script/language parents -> default locale -> `"en"` -> fallback string) without depending on Leptos, Dioxus, Next.js, or host routing.
- Expose CLDR writing direction instead of forcing hosts to maintain incomplete RTL language lists.
- Parse bounded `Accept-Language` field values once with exact thousandth q-values, stable ordering, wildcard/exclusion representation, and full-vs-catalog locale projections.
- Provide strict startup preparation (`UiMessages::prepare`) and fail-soft initialization diagnostics without rebuilding the lazy catalog.
- Keep request/catalog/default locale normalization bounded on raw input before trim/normalization work.
- Keep UI i18n catalog logic out of `rustok-api` and framework-specific crates.
- Maintain compile-time portability for `wasm32-unknown-unknown` (pure in-memory, zero runtime filesystem access).

## Locale Model

Runtime requests are parsed as complete Unicode locale identifiers with ICU4X. This accepts language,
script, region, variants, Unicode (`-u-`), transformed (`-t-`), and private-use (`-x-`) extensions and
canonicalizes deprecated aliases with CLDR data. `normalize_unicode_locale` preserves that complete
identity for host date/number/calendar/collation services. `normalize_locale_tag` deliberately projects
it to the extension-free language identifier required by Fluent 0.16 catalog lookup.

Catalog declarations and the configured default remain extension-free: invalid defaults are diagnosed
and ignored during fail-soft lookup rather than projected into a usable catalog identity. Formatting preferences must not
create duplicate message catalogs. They are canonicalized through the same alias data, so legacy and
modern spellings cannot silently become separate identities. Both request and declaration parsing
reject repeated base variant subtags (case-insensitively) before parser deduplication; malformed
declarations cannot reserve a valid catalog identity. Variant-shaped extension payloads remain
subject to extension grammar, not base-variant uniqueness. Region-qualified requests gain their
CLDR likely-script spelling even when it matches the language default
(`ru-RU -> ru-Cyrl-RU -> ru-Cyrl -> ru`). An explicit script is projected to its
scriptless regional equivalent only when CLDR assigns that same script to the region
(`en-Latn-GB -> en-GB -> en-001 -> en-Latn-001 -> en-Latn -> en`); conflicting scripts are never
discarded (`az-Latn-IR` does not fall back through `az-IR`). Same-language regional
parents from compiled CLDR data precede generic parents
(`es-MX -> es-Latn-MX -> es-419 -> es-Latn-419 -> es-Latn -> es`). Script-specific parent keys
take precedence. Each regional parent is followed by its equivalent script spelling
(`zh-Hant-HK -> zh-HK`) before broader candidates. A scriptless parent key applies
only when the request uses the region's likely script. Cross-language ICU data
inheritance is excluded from product message lookup; host defaults remain separate.
Unknown `Zzzz` script and `ZZ` region markers retain exact catalog priority but are
treated as absent for later fallback inference (`pa-Zzzz-PK -> pa-PK -> pa-Arab-PK`).
An undetermined language (`und`) contributes only its exact extension-free catalog
identity: `und-CA` never inherits `und` or a region's likely language. Configured
default and platform fallback are independent, matching the Next adapter's
structural lookup boundary.

The engine is not limited to English and Russian. The no-argument module macro remains a compatibility
shortcut for the current two-file modules; new multilingual modules can declare any checked-in set with
`declare_module_i18n!(default = "en", locales = ["en", "ar", "de", "ja", "zh-Hant"]);`.
The library supplies locale mechanics and CLDR plural selection, not translated product copy: every
advertised locale still needs an owned, reviewed `.ftl` catalog.

Large embedded catalogs can opt into `LazyUiMessages` directly or use
`declare_module_i18n!(lazy, default = "en", locales = [...])`. Locale declarations are canonicalized
and indexed together, while each concurrent Fluent bundle is parsed only when its locale first appears
in a lookup fallback chain. Failed bundles are cached, diagnosed once, and skipped using the same
fail-soft fallback semantics as `UiMessages`; `validate()` and `prepare()` remain complete fail-closed
checks. The shared `known_diagnostics()` accessor (also generated by the module macro)
includes observed load failures and a missing-default diagnostic after a declared default
fails to load, without forcing unattempted locale loads. The existing lazy
`initialization_diagnostics()` slice remains declaration-only; `loaded_bundle_diagnostics()`
reports resource failures only. Lazy diagnostic iteration is not an atomic snapshot. This reduces startup parsing and resident bundle state, but does **not** remove `include_str!`
bytes from native/WASM binaries. Truly downloadable catalogs require a host-owned storage adapter.

`try_parse_accept_language` centralizes the framework-neutral syntax mechanism that was previously
implemented separately in `rustok-api`, Page Builder, and host code. It bounds raw headers to 4096 bytes
and 64 ranges, uses integer thousandths rather than floats for q-values, preserves wildcard and `q=0`
entries in the typed result, and ignores malformed individual ranges without losing later valid values.
Unknown parameter names remain compatible HTTP tokens; malformed names (including malformed q
spellings such as `q 0`) reject the affected range instead of assigning implicit maximum quality.
The preferred-locale helpers use a bounded single pass without sorting all preferences.
`accept_language_locales` preserves full Unicode locale extensions; the explicitly named
`accept_language_catalog_locales` projects them to Fluent identities. This does not move effective-locale
policy into the crate: hosts still decide query/cookie/header priority, tenant allowlists, defaults, and
whether an absent or wildcard preference is acceptable.

The Rust locale-input policy rejects raw locale strings longer than 64 bytes before trimming or
underscore normalization. Runtime lookup, direct bundle construction, strict/lenient catalog
construction, and default-locale validation use the same bounded-input contract. Oversized diagnostics
retain only length metadata and never copy or log the full untrusted payload.
The canonical identity is also bounded to 64 bytes: CLDR alias expansion cannot
produce a locale that subsequent lookup rejects. HTTP language ranges containing
non-ASCII or forbidden control bytes are ignored; ordinary SP/HTAB remains valid.

## Key Identity and Catalog Collisions

Application-facing dotted keys are a convenience spelling for Fluent kebab IDs: `account.profile.title`
and `account-profile-title` intentionally resolve to the same message identity. Treat those spellings as aliases,
not as two independent keys; a module must not assign different semantics to the dotted and kebab forms.
Catalog admission enforces the same 256-byte limit as runtime message and attribute
lookup. Oversized public identifiers fail with `InvalidEntryIdentifier`; lenient
construction skips the invalid bundle with diagnostics. Rejected lookup identifiers
are represented by a bounded printable ASCII prefix in diagnostics; the lenient
error path does not copy the rejected input to produce an extra log field.

Catalog construction has three explicit modes:

- `try_build_fluent_catalog` is fail-closed: malformed/oversized locale input, invalid resources, and duplicate normalized locale keys are returned as typed errors.
- `build_fluent_catalog` is the pure lenient rendering convenience path: invalid catalog entries are skipped, while the first **parseable locale input** reserves each normalized locale identity before its FTL payload is parsed. Use the report API for diagnostics; `UiMessages` logs its cached report once. A malformed first payload therefore cannot be silently replaced by a later duplicate; the later duplicate is diagnosed and skipped.
- `bundle::build_fluent_catalog_report` uses the same lenient behavior but additionally returns typed diagnostics for every skipped entry so startup health code does not need to scrape logs. In a malformed-first collision this preserves both diagnostics in input order: the original bundle failure followed by `DuplicateLocale` for the shadowing entry.

`UiMessages` caches the lenient report once. Eager and lazy diagnostic logging
is claimed once without blocking concurrent or reentrant diagnostic readers;
subscriber execution does not hold a catalog initialization lock. `initialization_diagnostics()` exposes both skipped-entry
errors and invalid/oversized/missing default-locale configuration from that same initialization; it does
not rebuild the catalog solely to recover diagnostics.

Every bundle admission path validates its own reference graph and formatting contracts using
the runtime `FluentResource` AST. Invalid resources are skipped in fail-soft modes with typed
diagnostics. Strict `validate()` / `prepare()` compare the already-extracted schemas across
locales, without a second ordinary FTL parse; cross-locale parity remains separate from lenient
resolution. Suspicious comment declarations additionally use the full Fluent syntax parser
to preserve comment diagnostics, since the runtime parser strips comments.

Within an individual Fluent resource, message/resource conflicts are handled by Project Fluent's
`add_resource` validation and surface as `BundleBuildError::AddResource`; this crate does not silently invent
an override policy for Rust catalogs.

## Entry Points

- `UiMessages`
- `LazyUiMessages`
- `LazyUiLocaleTranslator`
- `PreparedUiMessages`
- `UiTranslator`
- `UiLocaleTranslator`
- `ResolvedMessage`
- `BundleBuildError`
- `I18nError`
- `declare_module_i18n!`
- `fluent_args!` / `try_fluent_args!`
- `TryFluentValue` / `FluentArgumentError`
- `t!`
- `module_t!`
- `normalize_admin_locale`
- `try_parse_accept_language` / `parse_accept_language`
- `accept_language_locales` / `accept_language_catalog_locales`
- `preferred_locale_from_accept_language` / `preferred_catalog_locale_from_accept_language`
- `normalize_unicode_locale`
- `normalize_locale_tag`
- `locale_text_direction` / `TextDirection`
- `locale_candidates`
- `build_fluent_bundle`
- `build_fluent_catalog`
- `try_build_fluent_catalog`
- `bundle::build_fluent_catalog_report`
- `bundle::FluentCatalogBuildReport`
- `resolve_fluent_message` / `resolve_fluent_message_with_locale`
- `try_resolve_fluent_message` / `try_resolve_fluent_message_with_locale`
- `resolve_fluent_attribute` / `try_resolve_fluent_attribute`
- `with_kebab_key`
- `MessageSchema` / `MessageEntrySchema`
- `extract_locale_schemas` / `extract_locale_entry_schemas`
- `validate_catalog_schemas`

Schema extraction validates and normalizes its locale argument through the same
64-byte-bounded locale parser used by catalog construction. Rich entry schemas keep
message values and attributes separate, resolve message/term references transitively,
respect term-local argument scope, and reject missing/cyclic references with an explicit worklist.
The patched Fluent 0.16 resolver saves and restores the enclosing term's local arguments
across nested calls, including transitive message references and select branches. Each nested
term still receives only its own call arguments; subsequent reads use the restored outer scope.
Missing term-local interpolation values produce resolver errors
through the workspace-patched Fluent dependency; strict lookup fails and lenient lookup
uses the literal fallback. Omitted term-local selectors may still select their default
branch, and external arguments never supply term-local values.
Public caller schemas are branch-independent: they include external selectors
and variables in every variant, including through message references. A missing
external selector is a runtime error, while a variable in an unselected branch
need not be read at runtime. The workspace key inventory checks the full declared
contract for statically known argument sets, matching next-fluent typegen rather
than attempting to predict which variant a call will select.
High-level lookup rejects explicit `FluentValue::Error` arguments before selection. Cross-locale
validation rejects duplicate normalized locale identities and normalizes the configured
default locale before comparing values and attributes with default-locale contracts.
The default `Exact` policy requires equal variable sets. Callers that need
next-fluent-compatible variable admission can explicitly select
`SchemaVariablePolicy::AllowSubset` with `validate_catalog_schemas_with_policy`,
`validate_with_schema_policy`, or `prepare_with_schema_policy`. Extra public
patterns and additional variables remain errors; missing patterns can fall back.
The workspace authoring gate retains its stricter completeness and exact-variable policy.

## Interactions

- Module-owned UI packages use this crate from local `i18n.rs` files via `declare_module_i18n!`; large locale sets may choose its explicit `lazy` form.
- Host/runtime code owns effective locale selection and tenant/user policy; it may use this crate's shared `Accept-Language` parser instead of reimplementing field syntax.
- `@rustok/next-fluent` uses the same Project Fluent bidi-safe default and bounded locale-input policy. Extension-aware canonicalization and CLDR likely-script fallback are now the reference behavior that the separately versioned Next adapter must mirror.

## Boundary Rules

- Do not add Leptos, Dioxus, Axum, GraphQL, cookie, header, query, or routing dependencies.
- Do not own the host's query/cookie/header/tenant precedence or supported-locale policy here; shared parsing and canonicalization primitives are allowed.
- Do not add runtime filesystem scanning or environment lookups in production paths.
- Do not add module-specific message keys or business copy to this crate.
- Treat exported dependency types and helper functions as compatibility surface until an explicit migration window narrows them; prefer additive facade APIs over silent removals.

## Known Limitations / Pending Implementation

These are tracked in [`docs/implementation-plan.md`](./docs/implementation-plan.md)
and are **not** implemented by the current runtime:

- **Fluent numeric/date formatting has a bounded subset.** Numeric interpolation and
  `NUMBER` use ICU4X decimal formatting in the source catalog locale, with grouping
  (`useGrouping: "true"`/`"false"` or numeric `1`/`0`),
  `minimumIntegerDigits` (1–21), minimum/maximum fraction digits (0–19),
  minimum/maximum significant digits (1–21), and cardinal/ordinal selection.
  Explicit rounding uses half-expand and updates the selector value and visible
  fraction scale before plural selection. An explicit maximum fraction precision
  clamps inherited literal/nested NUMBER scale instead of erasing it. An explicit minimum is a padding floor and retains inherited scale within the maximum. Fraction and significant digit options
  cannot be mixed in the same call. Nested calls can change precision mode after
  the inner value is normalized; sign is retained when a negative number rounds
  to zero, while exact selectors treat both zero signs equally.
  Rounded values must remain representable by
  Fluent's bounded f64/u64 plural contract. Decimal NUMBER additionally enforces
  the shared JavaScript safe-integer magnitude (2^53 - 1) before and after rounding,
  including directly authored NUMBER operands. Raw interpolation and dimension
  display retain their own existing bounds. Numeric FTL literals (including selector keys and
  function arguments) must preserve their decimal value through Fluent's f64 conversion;
  trailing fractional zeroes remain valid. Large integral f64 values whose shortest
  decimal differs from their exact binary integer are rejected as well; use exact
  decimal strings for display outside the supported numeric selector contract.
  Strict lookup reports callback failures
  instead of accepting partial output or a default branch. Direct caller-supplied
  FluentNumber options must not contain unprocessed rounding options. Unsupported
  options are rejected. Use `UiDecimalFormatter` for exact
  decimal display, large numbers, and full Unicode numbering-system preferences,
  separately from the numeric plural selector. Strict schema validation rejects
  unregistered functions before startup. Resource admission also rejects unregistered functions,
  including selectors that Fluent could otherwise silently route to their default branch. FTL
  string options and literals are decoded with Fluent's own Unicode escape semantics.
  Term calls accept named arguments only; positional arguments are rejected because Fluent discards them.
  All argument macros (`try_fluent_args!`, `fluent_args!`, `t!`, `module_t!`) check
  original integer values before upstream `From` conversions. The fallible macro returns
  a typed construction error; the infallible-shape macro emits an invalid sentinel set so
  strict high-level formatting rejects it and lenient formatting uses its literal fallback.
  Raw `FluentArgs::set` and already-converted numbers still cannot recover lost precision.
- **Exact percentage and currency display.** `UiPercentFormatter` accepts an exact
  decimal ratio (0.1250 → 12.50%); `UiCurrencyFormatter` accepts an exact major-unit
  amount and an explicit uppercase three-letter currency code. Both use locale-default
  grouping and ICU patterns without rounding or f64 conversion. Monetary validation,
  minor-unit conversion, and currency scale stay with the money domain. These are
  display strings for Fluent interpolation, not numeric selectors. `NUMBER` also
  supports display-only `style: "currency", currency: "USD"` (exact string only,
  no rounding) and `style: "percent"` (exact ratio string or bounded numeric ratio;
  optional minimum/maximum fraction digits 0–19 after scaling, half-expand).
  A percent maximum clamps the scaled input's visible fractional scale without
  discarding trailing zeroes that fit; a minimum is a padding floor. Numeric
  precision options treat signed zero as zero where zero is within their bounds.
  The direct FTL functions `CURRENCY($amount, currency: "USD")` and
  `PERCENT($ratio, maximumFractionDigits: 2)` share the same options, validation and
  cached display formatters. They do not accept a `style` override.
  Direct use of either style or display function as a Fluent selector is rejected.
  Percent supports locale-default or disabled grouping (`useGrouping: "false"`
  or `0`); currency retains locale-default grouping only.
  Both dimension styles accept `signDisplay` auto/always/never/exceptZero/negative,
  applied after any percent rounding; decimal NUMBER sign options remain unsupported.
  currency display supports `symbol`, `narrowSymbol` and `name` through
  ICU4X's native currency formatters, without rounding. Name formatting uses
  plural-sensitive data and fails if the requested currency name is unavailable.
  ICU4X 2.2's experimental formatters are pinned behind private adapters.
  Accounting patterns, currency code display, significant-digit percent
  rounding and full ECMA-402 parity remain pending.
- **Date/time formatting is a bounded ICU4X subset.** `UiDateTimeFormatter` and
  Fluent `DATETIME` support ISO dates, ISO wall times (optionally UTC Z), and UTC Unix
  milliseconds (integral numeric literals such as `0.0` are also accepted), with date styles
  short/medium/long/full and time styles short/medium.
  Literal Fluent options `calendar`, `hourCycle` and `numberingSystem` override the
  corresponding source-catalog preferences; the input remains ISO Gregorian.
  A bounded per-bundle preference/style cache isolates these overrides.
  No options means medium date. Nested DATETIME calls retain the original
  typed temporal value and explicit style/preferences rather than reparsing
  localized text. Outer options override matching inner options; a resolved
  instant remains an instant when its zone changes. Direct DATETIME selectors
  are rejected; use a separate selector argument.
  Without a zone, offset-free wall times retain
  their fields and offset-bearing timestamps are converted to UTC, like Unix
  milliseconds. Both paths accept 1–9 fractional digits. An explicit IANA `timeZone` or Rust
  `format_in_time_zone` / `format_unix_millis_in_time_zone` uses bundled chrono-tz
  rules, including DST and historical offsets. IANA identifiers are ASCII case-insensitive.
  Zoned Fluent DATETIME requires an instant (Unix milliseconds or an ISO
  timestamp with Z or ±HH:MM); offset-free civil values cannot be zoned,
  including through nested calls. ISO strings accept 1–9 fractional digits.
  The direct Rust API additionally resolves unambiguous local wall times
  in a chosen zone and rejects gaps or overlaps. The host chooses the zone.
  Fluent DATETIME also supports explicit time-only components: `hour` (numeric or
  2-digit), `minute: "2-digit"`, optional `second: "2-digit"`, and optional
  integer `fractionalSecondDigits` from 1 to 3 when seconds are selected. These
  options inherit across nested calls and cannot be mixed with style shortcuts.
  Date-only component formatting supports numeric year, numeric/2-digit/short/long
  month, numeric/2-digit day, short/long weekday and an abbreviated era with a
  numeric year. Only ICU4X-representable combinations are admitted; incompatible
  field widths, unsupported combinations and mixtures with time components or
  style shortcuts are rejected. See the public API guide for the exact subset.
  Time-only components also accept `timeZoneName: "shortOffset"` or
  `"longOffset"` with an instant. Offsets are derived from the original instant
  using chrono-tz and localized by ICU4X. Zero-offset names differ from Intl:
  ICU4X 2.2 renders `GMT+0` for en-US shortOffset; Intl can render `GMT`
  or `GMT+0` depending on the runtime's ICU data.
  Specific (`short`, `long`) and
  generic (`shortGeneric`, `longGeneric`) names are available for the same
  time-only field sets. ICU4X owns localized name selection and fallback;
  historical names before 1970 may differ from Intl because ICU4X's name
  timestamps cannot represent earlier metazone transitions.
  Remaining ECMA-402 field widths, mixed date/time
  components and time styles long/full remain unsupported. The explicit formatter
  honors complete Unicode locale preferences, while Fluent uses the source catalog locale.
  Malformed or unrecognized values rejected by ICU4X's strict preference parser
  return a typed error instead of being silently discarded. Unknown unrelated locale keys
  and ordinary CLDR language fallback remain governed by ICU4X.
- **`normalize_admin_locale` is host policy inside this crate.** It collapses
  every request to `ru` or `en` and exists only for packages that have not yet
  migrated to a Fluent catalog. Do not use it in new code.

## Docs

- [Crate docs](./docs/README.md)
- [Implementation plan](./docs/implementation-plan.md)
- [Platform docs index](../../../docs/index.md)
- [Module UI package implementation guide](../../../docs/UI/module-package-implementation.md)

### Exact numeric select variants

The workspace uses a minimal, release-pinned [fluent-bundle 0.16.0 patch](../../utils/fluent-bundle-vendored/README.md).
Exact numeric variant keys compare numeric value independently of presentation
options such as grouping, padding, scale or ordinal mode. Ordinary plural
categories still see the visible fraction scale. Within a single select expression,
repeated identifier keys and numerically equivalent keys (including signed zero)
are rejected at resource admission and standalone schema extraction with
`BundleBuildError::DuplicateVariantKey`. Distinct exact and plural-category keys
remain valid. Variant source order and the
existing NUMBER rounding contract remain unchanged. This is not a replacement
of Fluent's plural-rule data or resolver. Raw upstream consumers outside this
workspace must use the patched dependency to obtain these exact numeric matching and
missing term interpolation diagnostics.

Nested Fluent placeables share the resolver's 100-placeable budget. Exhaustion
returns a typed `I18nError::FormattingFailed` (with `TooManyPlaceables`) rather
than panicking while writing diagnostic placeholders. Lenient rendering uses
its caller fallback, not partial output or another locale.

Schema graph validation resolves each node once and moves its completed variable
set into the exported message schema. The patched raw Fluent resolver detects
cycles by active AST node identity rather than structural equality; strict UI
catalog admission still rejects all static reference cycles, including unselected
branches.

The workspace-patched `fluent-syntax` parser limits combined recursive
placeable and function/term argument-list nesting to 64 active frames in both
full and runtime parsing. Excessive nesting fails admission as `FluentParse`
with a `NestingLimitExceeded` parser diagnostic before a deeply recursive AST
can be constructed. Flat sibling expressions, comments and quoted literals
are unaffected; the separate runtime resolver limit remains 100 placeables.

Expanded variable schemas are bounded per FTL resource by
`MAX_SCHEMA_EXPANSION_UNITS` (16,777,216). Each attempted insertion during
transitive public message schema materialization and each variable in the retained
public schema charges 64 units plus the variable name's UTF-8 length. This is
logical accounting, matching next-fluent checker/typegen for acyclic graphs even
when Rust moves a set rather than cloning it. Repeated references to one target in
a pattern create one exact graph edge and merge its variables once, without
queuing repeated copies during validation. The iterative traversal holds one
cursor per active path node rather than queuing pending siblings. Value and attribute targets remain
independent. Private term values and attributes still
participate in missing-reference and cycle validation, but their local variable
sets are not materialized or charged as public caller schemas. Exceeding the budget produces
`BundleBuildError::SchemaExpansionLimit`; it is not a measured memory cap or
a limit on reference depth, catalog count, or raw FTL source size. Strict
multi-locale validation and construction also share a 67,108,864-unit budget
for retained public entries, value/attribute patterns and variable sets across all
locale schemas. Each entry, pattern and variable costs 64 logical units plus
its retained identifier length (a value pattern has no separate identifier).
Empty variable sets therefore cannot bypass the aggregate budget. The per-resource expansion budget remains
independent; lazy and lenient construction do not retain all locale schemas.

The patched Fluent resolver reports failed registered functions as
`ResolverError::FunctionFailed` even through raw bundle interpolation and
selectors. Failed argument resolution prevents enclosing callbacks from
running with error sentinels or partially rendered references. UI lookup
preserves specific NUMBER/DATETIME errors when no independent resolver error
is present; ordinary missing term-local selectors still choose their default.

`MAX_FORMATTED_BYTES` (1,048,576 UTF-8 bytes) bounds each final or temporary
formatted buffer and the cumulative materialization of string arguments per
resolution. Exceeding either limit reports `ResolverError::OutputLimitExceeded`
through `I18nError::FormattingFailed`. Lenient rendering uses the caller fallback.
Raw `format_pattern` discards oversized results; streaming `write_pattern`
returns `fmt::Error` and may have written a bounded prefix. The limit does not
bound arbitrary allocation inside user-provided callbacks or transforms.

Source admission checks `MAX_FTL_RESOURCE_BYTES` (4 MiB) before parsing or
copying an individual FTL resource. The complete catalog declaration envelope
is limited to `MAX_FTL_CATALOG_BYTES` (32 MiB of raw source) and
`MAX_CATALOG_DECLARATIONS` (512 pairs), including duplicates and invalid
entries. An oversized envelope rejects the whole catalog in both eager and
lazy mode; a single oversized resource within a valid envelope is skipped by
lenient loading. These limits do not measure aggregate AST or heap allocation.
The patched syntax parser also caps positional plus named arguments at 64 per
call, before parsing an additional argument.

Malformed Unicode hexadecimal escapes now return parser diagnostics without
slicing through UTF-8 code points. Both Unicode decoding helpers support the
parser-accepted escaped opening brace (`\{`), preserve valid text after
incomplete hexadecimal escapes, and replace malformed escapes or invalid
scalar values with U+FFFD. Strict FTL parsing continues to reject malformed
hexadecimal syntax before rendering.

`MAX_RESOLUTION_STEPS` (4096) bounds counted resolver work per formatting
operation, independently of string bytes and placeables. Pattern elements,
function/term calls, argument evaluation, variant scans and attribute scans
consume steps. Exhaustion returns `ResolutionLimitExceeded` via the existing
`FormattingFailed` facade diagnostic. Arbitrary callback execution time and
individual operation cost are not bounded by this counter.

Plural category selection for Fluent cardinal and ordinal selectors now uses the
same ICU4X 2.2.0 / CLDR 48.2.1 data generation as the locale and decimal stack.
The vendored Fluent adapter preserves its 19-visible-fraction-digit operand
contract through a private, version-pinned ICU4X raw-operands bridge; unsupported
plural locales continue to use English rules rather than the generic `und`
fallback. Arabic six-category cardinal and English ordinal behavior are covered
by integration regressions.

FTL resources may start with one UTF-8 BOM; LF and CRLF files are supported.
The leading BOM counts toward the original source-byte limit, and parser
error offsets retain their original positions. Duplicate-entry rejection is
unchanged.

### Value aliases and explicit attribute fallback

Rust dotted message keys are aliases of kebab-case value identifiers, not
implicit attribute paths. Use the explicit attribute APIs to address a message
attribute, even when its spelling collides with a dashed value identifier.
Each requested pattern follows the locale fallback chain independently. Missing
patterns permit fallback; formatting failures in an existing pattern terminate
the lookup. Eager and lazy facades share this rule. Unlike Rust's value-only
aliases, next-fluent additionally supports dotted attribute paths, with value
precedence within a bundle and bundle precedence across locales.

### Active resolver depth

The vendored Rust resolver also limits the combined active message/term pattern
references and call-argument evaluation frames to 100. This is independent of
the cumulative placeable and operation budgets, so a chain of nested function
calls spanning otherwise shallow messages cannot exhaust the native stack
before the resolver stops. Exhaustion is fatal for buffered and streaming
formatting and reports `ResolverError::ResolutionDepthExceeded`. The counter
is local to a resolution. The next-fluent resolver limits active expression
frames to 100; the two implementations do not count identical frame types.

`MAX_EXPRESSION_DEPTH` (100 active resolver frames) bounds nested expression
evaluation across message references and call arguments, separately from the
parser's per-source nesting limit, counted steps and expanded placeables.
Exhaustion produces `ExpressionDepthLimitExceeded`, aborts buffered and
streaming resolution, and does not carry state into subsequent formatting calls.

Raw Rust function calls reject non-finite numeric arguments and results with
`ResolverError::InvalidNumber` before evaluating later arguments, invoking
an enclosing callback or selecting a default variant. This also applies to
raw bundle use outside the checked UI facade. Finite custom numeric values
retain the existing formatting and selector-specific admission rules.

### Measurement units in Fluent

`UNIT($amount, unit: "meter", unitDisplay: "long")` and the display-only
`NUMBER($amount, style: "unit", unit: "meter")` alias use ICU4X unit data.
The shared simple-unit set is byte, celsius, centimeter, day, fahrenheit,
gigabyte, gram, hour, kilobyte, kilogram, kilometer, liter, megabyte, meter,
milliliter, millimeter, millisecond, minute, second and week. Widths are
long/short/narrow (default short). Exact decimal strings and bounded numeric
operands preserve scale; `signDisplay` is supported. Unit display does not
convert units, round, disable grouping, or serve as a selector. Unit data
is loaded on demand without a retained unit-keyed cache.

### Relative time in Fluent

`RELATIVETIME($offset, unit: "day", numeric: "auto")` formats a signed
numeric offset relative to a caller-selected reference time. Units: second,
minute, hour, day, week, month, quarter, year. Style: long (default), short,
narrow. Numeric: always (default), auto. The portable numeric operand is a
safe Fluent number with at most three meaningful fractional digits; string
inputs are rejected and authored trailing zeroes are not significant. No host
clock or automatic unit selection is used. The result is display-only.

### Localized lists in Fluent

`LIST($first, $second, type: "conjunction", style: "long")` joins 0–32
string arguments (up to 16 KiB of item text in total) through ICU4X list data.
Types: conjunction (default), disjunction, unit. Styles: long (default), short,
narrow. Numeric operands, direct nested built-ins and direct selectors are
rejected. Use preformatted string variables for list items; no delimiter
splitting or implicit array coercion is performed.
