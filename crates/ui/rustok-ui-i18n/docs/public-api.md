# Public API policy for `rustok-ui-i18n`

`rustok-ui-i18n` is still at workspace version `0.1.0`, but its public Rust surface is already consumed broadly enough that accidental removals should be treated as compatibility changes rather than ordinary cleanup.

This document classifies the current surface before 1.0. It does **not** remove any existing export.

## Preferred high-level surface

New module-owned UI code should prefer `rustok_ui_i18n::prelude::*` when a glob import is appropriate. The prelude intentionally contains only the consumer-facing runtime and macro layer:

- `UiMessages`
- `LazyUiMessages`
- `PreparedUiMessages`
- `UiTranslator`
- `UiLocaleTranslator`
- `LazyUiLocaleTranslator`
- `ResolvedMessage`
- `TextDirection` / `locale_text_direction`
- `BundleBuildError`
- `I18nError`
- `FluentArgs`
- `declare_module_i18n!`
- `fluent_args!` / `try_fluent_args!`
- `TryFluentValue` / `FluentArgumentError`
- `t!`
- `module_t!`
- `validate_message_key`
- `validate_message_attribute`
- `MAX_LOCALE_TAG_LEN` / `MAX_ACCEPT_LANGUAGE_LEN` / `MAX_ACCEPT_LANGUAGE_RANGES`
- `try_parse_accept_language` / `parse_accept_language` and the locale projections
- `FluentValue`
- `AcceptLanguagePreference` / `AcceptLanguageError`

`FluentArgs` is retained in this tier because argument-bearing public formatting methods accept it directly and the public macros construct it. `LazyUiMessages` is a high-level opt-in rather than a replacement for `UiMessages`: it keeps embedded bytes static but defers each locale's Fluent parse and bundle allocation until lookup reaches that locale. `declared_locales()` reports canonical declarations without claiming their unparsed FTL is usable; `loaded_locales()` reports successful loads. Its `validate()` and `prepare()` methods still inspect the complete catalog.
Both facades and the module macro expose `known_diagnostics()`: eager iteration reuses
the cached lenient report, while lazy iteration combines declaration errors with observed
resource errors and a missing-default error if its declared resource has failed.
Lazy `initialization_diagnostics()` remains declaration-only and
`loaded_bundle_diagnostics()` remains resource-only. No unused locale is loaded for
lazy diagnostics; concurrent iteration is not an atomic snapshot.

The prelude is additive. Existing crate-root imports remain valid.

Prefer `try_fluent_args!(count = count, name = name)` for checked numeric arguments. It returns
`Result<FluentArgs, FluentArgumentError>` and checks integer primitives before Fluent's lossy
`From` conversion. It supports strings, floats, integer references, optional values and explicit
Fluent values; custom types may implement `TryFluentValue`. Already-converted Fluent values and
floats cannot recover precision lost upstream. `fluent_args!`, `t!`, and `module_t!`
use the same checked conversion without changing their return types. On failure,
`fluent_args!` discards the partial set and returns a private invalid sentinel;
high-level strict resolution rejects it and lenient resolution returns its literal fallback.
Use `try_fluent_args!` for typed construction errors or arguments consumed by raw Fluent
APIs. A custom type previously using only an upstream `From` implementation must now
implement `TryFluentValue`. Direct `FluentArgs::set` remains an upstream escape hatch;
pass exact display text separately for values
outside the bounded numeric contract.

## Supported lower-level interoperability surface

The following APIs are intentionally available for callers that need catalog construction, explicit locale utilities, diagnostics, or direct resolution rather than the module facade:

- `build_fluent_bundle`
- `build_fluent_catalog`
- `try_build_fluent_catalog`
- `bundle::build_fluent_catalog_report`
- `bundle::FluentCatalogBuildReport`
- `FluentCatalog`
- `normalize_admin_locale`
- `try_parse_accept_language` / `parse_accept_language`
- `accept_language_locales` / `accept_language_catalog_locales`
- `preferred_locale_from_accept_language` / `preferred_catalog_locale_from_accept_language`
- `AcceptLanguagePreference` / `AcceptLanguageError`
- `normalize_unicode_locale`
- `normalize_locale_tag`
- `locale_candidates`
- `resolve_fluent_message` / `resolve_fluent_message_with_locale`
- `try_resolve_fluent_message` / `try_resolve_fluent_message_with_locale`
- `resolve_fluent_attribute` / `resolve_fluent_attribute_with_locale`
- `try_resolve_fluent_attribute` / `try_resolve_fluent_attribute_with_locale`
- `with_kebab_key`
- `MessageSchema` / `MessageEntrySchema`
- `extract_locale_schemas` / `extract_locale_entry_schemas`
- `validate_catalog_schemas` / `validate_catalog_schemas_with_policy`
- `SchemaVariablePolicy`

Schema extraction applies the bounded locale-input policy and reports canonical locale
identities. Catalog schema validation uses the same normalized locale identity for the
configured default, rejects duplicate normalized locale entries and repeated authored base variants
before canonicalization, and compares variable
sets across non-default messages. `SchemaVariablePolicy::Exact` remains the default.
`AllowSubset` permits a localized public value or attribute to omit variables,
matching next-fluent's argument compatibility check. It is available through the
standalone validator and `UiMessages` / `LazyUiMessages` policy-aware validation
and preparation. Neither policy allows extra public patterns or invalid graphs.
Missing patterns still use fallback; repository completeness checks are separate.

The `Accept-Language` APIs own only bounded field syntax, exact q-value ordering, and locale
canonicalization/projection. Unknown HTTP-token parameter names are ignored, but malformed
parameter names reject the affected range. Preferred-locale helpers preserve the ordered
projections' result in a single pass. They deliberately do not encode host precedence, tenant allowlists,
or final default selection. They stay outside the prelude so module-owned UI packages consume an
effective locale instead of starting local negotiation chains.

These APIs are deliberately omitted from the prelude so normal module code does not couple itself to catalog internals by default.

## Compatibility-only surface pending migration evidence

The crate root and public modules also expose implementation-oriented or dependency-backed symbols that should not be copied into new code without a concrete need:

- public module paths: `bundle`, `error`, `locale`, `macros`, `messages`;
- dependency re-exports: `LanguageIdentifier`;

`FluentError` and `LanguageIdentifierError` are re-exported from the crate root because
`BundleBuildError` and `I18nError` name them in public variants. A consumer that matches those
variants must be able to spell the type without adding its own `fluent-bundle` / `unic-langid`
dependency and keeping the versions aligned by hand.
- low-level locale mutation helpers: `push_locale_candidate`, `push_unique`;
- the concrete `FluentCatalog` representation, which exposes `fluent-bundle` storage details.

They remain public today because removing or wrapping them without workspace consumer evidence would create an avoidable pre-1.0 migration surprise.

## Workspace consumer evidence

Use the repository-owned inventory instead of GitHub code-search when reviewing a compatibility-only export:

```text
cargo xtask i18n-api-inventory
cargo xtask i18n-api-inventory --json
```

The command uses `cargo metadata --no-deps` to discover workspace packages that actually declare a dependency on `rustok-ui-i18n`, including renamed dependencies. It then scans those packages' Rust sources for compatibility-only symbol/module candidates and emits deterministic, sorted findings.

Evidence is deliberately conservative:

- `direct-path` means the dependency alias and compatibility symbol occur on the same source line;
- `same-file-candidate` covers multiline use trees and other cases where the source file references the i18n dependency alias and the compatibility symbol, but the textual scanner cannot prove they belong to the same Rust path;
- the command excludes `target`, `node_modules`, `.next`, `output`, symlink traversal, and the `rustok-ui-i18n` package itself;
- a finding is migration evidence to inspect, not an automatic deprecation decision;
- zero findings are useful repository evidence but still do not authorize an automatic breaking removal without review of generated/external consumers.

This inventory exists specifically so pre-1.0 API decisions do not depend on the availability or freshness of an external code-search index.

## Change policy before 1.0

1. Prefer additive facade APIs over removing existing exports.
2. Treat public dependency types, module paths, helper functions and enum variants as compatibility surface.
3. Keep public error enums non-exhaustive so typed diagnostics can evolve without forcing exhaustive downstream matches.
4. Before narrowing an existing export, run `cargo xtask i18n-api-inventory`, inspect every candidate finding, and migrate every in-repository consumer first.
5. If an export still needs removal after migration, deprecate it first when practical and perform the removal only in an explicit pre-1.0 breaking window.
6. Do not move framework, transport, routing, cookie/header or locale-selection policy into this crate merely to make the facade look smaller.

## Review checklist for new public items

Before adding another `pub` item, answer all of the following:

- Is the capability needed by module/application consumers rather than only by this crate?
- Can the behavior be expressed through an existing facade type instead?
- Does the signature expose a third-party type that becomes part of RusTok's compatibility contract?
- Does the item preserve the framework-agnostic, in-memory boundary?
- Is strict/fail-closed versus lenient/fail-soft behavior explicit?
- Is request-controlled input bounded where this crate owns the parsing boundary?

If the answer reveals an implementation detail rather than a consumer contract, prefer `pub(crate)` from the start.

The `t!` macro accepts unbound facades with an explicit locale and locale-bound
translators without a locale argument. Both forms support identifier and string
argument names. Message schema variables include transitive message references
but do not leak term-local parameters into the external argument contract. The patched Fluent
0.16 resolver restores the enclosing term's arguments after nested calls, so subsequent local
reads are supported across all admission and rendering paths. `BundleBuildError::UnsafeTermScope`
is retained for API compatibility but no longer emitted by admission. Missing and cyclic
references still fail admission. During rendering, a missing term-local interpolation
produces `I18nError::FormattingFailed` via the patched Fluent resolver rather than a
successful placeholder. Lenient lookup returns the literal fallback. Optional missing
term-local selectors retain their default-variant behavior; external arguments cannot
satisfy local term parameters. Strict preparation reuses the runtime AST schemas for cross-locale
parity; lenient initialization skips invalid resources with diagnostics. Explicit raw
`FluentValue::Error` arguments are rejected by high-level resolution as `I18nError::InvalidArgument`.


### Exact decimal display

`UiDecimalFormatter::new(locale, use_grouping)` binds ICU4X formatting preferences to a reusable
formatter; `format("1234.50")` returns localized display text without rounding through `f64`.
`DecimalFormatError` reports bounded, payload-free failures. The input accepts ASCII decimal digits,
an optional minus and fractional part, but not exponent notation. Keep a separate numeric argument
for Fluent plural selection. The formatter does not select a host locale or own monetary precision.

### Date/time display

`UiDateTimeFormatter::new(locale, date_style, time_style)` accepts at least one `UiDateStyle`
(short, medium, long, full) or `UiTimeStyle` (short, medium). `format` accepts bounded ISO dates
and wall times, plus offset-bearing timestamps converted to UTC. Both datetime paths accept
1–9 fractional digits. `format_unix_millis` displays UTC instants. `DateTimeFormatError` carries no raw
input. Fluent `DATETIME($date, dateStyle: "long", timeStyle: "short")` uses the source catalog
locale, with numeric values interpreted as UTC milliseconds. No machine time-zone inference.
Invalid recognized Unicode date/time preferences return `DateTimeFormatError::InvalidPreference`
from the direct formatter constructor; normal CLDR locale fallback remains engine-owned.
Fluent DATETIME also accepts literal `calendar`, `hourCycle` and `numberingSystem`
preferences, for example `DATETIME($instant, dateStyle: "long", calendar: "buddhist")`.
For portable Rust/Next catalogs, specify these preferences explicitly: Rust catalog
identity removes Unicode locale extensions, whereas Next bundle locales retain them.
They override only the corresponding source-catalog preferences, not the input calendar
or catalog language. Nested DATETIME calls inherit explicit options and the
underlying date, wall time or instant; a new time zone converts the instant,
rather than reparsing the inner localized output. The implicit medium date
default is not an inherited explicit style. DATETIME is not a direct selector.
For time-only component formatting, use `DATETIME($instant, hour: "2-digit", minute: "2-digit", second: "2-digit", fractionalSecondDigits: 3, hourCycle: "h23")`.
The hour may also be `numeric`; minutes are required, seconds are optional,
and fractional digits require seconds and an integer from 1 to 3. Component
options inherit across nested calls, cannot mix with date/time styles, and
reject date-only input. ICU4X supplies localized patterns and truncates subseconds.
Date-only components also use localized ICU4X patterns, not concatenated fields.
The admitted field sets are year, month, year/month, day, weekday, day/weekday,
month/day, month/day/weekday, year/month/day and year/month/day/weekday.
Use numeric year, numeric or 2-digit day, numeric/2-digit/short/long month,
short or long weekday, and short era with numeric year alone or numeric
year/month[/day]. A numeric month and day must request matching padding;
when both month and weekday appear, long weekday requires long month, and
short weekday requires a non-long month. Other combinations, year 2-digit,
narrow names, independent era widths, and mixed date/time components are not
admitted. Widths are mapped to ICU4X length and alignment; locale-specific
patterns may differ from Intl. Date-only components accept civil dates without
a zone, inherit explicit options and follow the existing instant/zone policy.

Explicit time-only components can also include `timeZoneName: "shortOffset"`
or `"longOffset"`. These require an instant, even when the zone defaults to UTC.
The effective IANA offset is calculated from the original instant, including
DST overlaps and gaps; ICU4X owns localized offset text and layout. The
pinned ICU4X 2.2 formatter uses a numeric zero offset (en-US `GMT+0` for
shortOffset); Intl can render `GMT` or `GMT+0` depending on its ICU data.
The regression suite
records this explicit engine difference; localized output is not rewritten. The
formatter cache includes the offset display style, not the date or zone.
The same time-only field sets support `short`, `long`, `shortGeneric`
and `longGeneric` zone names. ICU4X receives the IANA identity and the
instant-derived offset and reference time, and owns CLDR name fallback.
Historical metazone name changes before 1970 are outside ICU4X's name
timestamp range; identical text across CLDR versions is not guaranteed.
Zone display with other field sets remains pending.

The style cache remains finite (14 default combinations plus at most
64 explicit preference/style/component combinations per bundle). ICU4X owns data availability.

For an explicit IANA zone (ASCII case-insensitive identifier), use `format_in_time_zone(value, zone)` or
`format_unix_millis_in_time_zone(millis, zone)`, or `DATETIME($instant, timeZone: "Europe/Paris")`.
The latter takes a catalog-literal zone; dynamically chosen user zones use the Rust API.
Zoned Fluent DATETIME requires an explicit instant: a Unix millisecond value or a timestamp
with Z or ±HH:MM. Civil values, including nested civil DATETIME results, are rejected with an
explicit zone. ISO timestamps accept 1–9 fractional digits. The direct Rust API additionally
interprets offset-free wall time in the supplied zone and rejects DST gaps or overlaps with
typed `DateTimeFormatError` variants. Fluent reports
`DateTimeFormattingFailed` for runtime failures. Conversion uses the bundled IANA rules, never
an OS zone database or system default. Date/time styles do not display the zone name or fraction.

### Exact percent and currency display

`UiPercentFormatter::new(locale)?.format("0.1250")` displays a ratio as a percentage without
rounding. `UiCurrencyFormatter::new(locale)?.format("1234.50", "EUR")` displays a major-unit
amount with locale-default grouping and standard currency symbol, preserving its scale. The
currency identifier must be three uppercase ASCII letters; syntactic acceptance is not business
validation. Use the canonical money owner for validation, minor-unit conversion and precision.
Both return display strings. Use them directly or use
`NUMBER($amount, style: "currency", currency: "EUR")` and
`NUMBER($ratio, style: "percent", maximumFractionDigits: 2)` in FTL.
Both spellings are supported in the Next Fluent source as well. For portable
catalogs use exact currency strings with domain-supplied scale and the common
percent precision options; Next-specific currency rounding is not portable.
The direct forms `CURRENCY($amount, currency: "EUR")` and
`PERCENT($ratio, maximumFractionDigits: 2)` use the same implementation and options,
except that an explicit `style` option is rejected.
Currency requires an exact decimal string and rejects rounding options.
Both Fluent forms accept `currencyDisplay: "symbol"`, `"narrowSymbol"` or
`"name"`. The direct Rust API offers
`UiCurrencyFormatter::new_with_display(locale, UiCurrencyDisplay::Name)`
(and Symbol/NarrowSymbol). Name formatting uses ICU4X plural-sensitive
currency data; missing name data is a formatting failure, not a fabricated
label. Only fixed display-mode slots are retained per catalog; currency
specific name formatters are constructed on demand. The code-only display
mode remains a Next extension.
Percent accepts
an exact ratio string or a bounded Fluent numeric ratio (absolute value at most
9,007,199,254,740,991 and at most 19 fractional digits); optional fraction precision
applies after scaling. The maximum clamps the scaled input's visible fractional
scale without stripping in-range trailing zeroes; the minimum is a padding floor.
Signed zero is accepted for precision options that permit zero. Percent retains the
negative sign when a negative ratio rounds to zero after scaling.
Both use the source catalog locale. Percent accepts `useGrouping: "false"`
or numeric 0 to disable grouping, including through the direct Rust constructor
`UiPercentFormatter::new_with_grouping`. Currency retains default grouping.
Both dimension styles support `signDisplay` auto/always/never/exceptZero/negative.
Signs are applied to the exact decimal after percent rounding; negative zero
is hidden by negative and exceptZero. Decimal NUMBER sign options and
accounting patterns remain unsupported.
Both return strings and must not be direct selectors. Use a separate numeric argument
for plural selection. For a runtime-selected currency use the explicit Rust formatter.

### Shared admission boundaries

Public Fluent message and attribute identifiers are limited to 256 bytes at both
catalog admission and lookup. Admission reports `BundleBuildError::InvalidEntryIdentifier`
with a bounded identifier and a `MessageKeyError` reason. Locale identities must fit
the 64-byte bound after canonicalization as well as before parsing; oversized aliases
cannot become unreachable catalog keys. Malformed non-ASCII or control-byte HTTP
language ranges are ignored without discarding valid ranges.

Checked numeric arguments and FTL literals reject integral f64 values whose shortest
decimal representation differs from the exact represented integer. Use exact decimal
strings and the explicit display formatters for larger amounts.

Exact numeric variants use value equality in the workspace-patched Fluent
resolver. For example, `NUMBER($n, minimumFractionDigits: 2)` with a value of
1 can select `[1]` or `[1.00]`, irrespective of display options. The first
matching authored variant still wins; category variants retain Fluent plural
operand behavior. Repeated identifiers or numerically equivalent keys within
one select expression are rejected as `BundleBuildError::DuplicateVariantKey`
by both bundle admission and schema extraction. The patch does not change public FluentValue equality.

Resolver budget exhaustion includes nested inline placeables and retains the
upstream `TooManyPlaceables` diagnostic in `I18nError::FormattingFailed`.
The limit remains 100 per resolution; failure does not affect later lookups.

Raw Fluent runtime cycle tracking uses the identity of an active pattern, not its
contents. UI catalog admission remains deliberately stricter: every static
message/term reference cycle is rejected, whether or not a branch is selected.

FTL resource admission and standalone schema extraction both use the patched
`fluent-syntax` parser with a 64-frame combined expression nesting bound.
Excessive nesting is reported via `BundleBuildError::FluentParse` with a
`NestingLimitExceeded` diagnostic; ordinary sibling expressions do not count
against this depth bound. The runtime placeable budget is independent.

`MAX_SCHEMA_EXPANSION_UNITS` bounds per-resource expanded variable schema work
(64 units plus UTF-8 name length per attempted insertion). All admission and
schema extraction paths report `BundleBuildError::SchemaExpansionLimit` when
the budget is exhausted. Lenient loading skips that resource and retains the
diagnostic; other resources have independent budgets. Units are an explicit
work/allocation proxy, not measured memory bytes.

Raw Fluent bundle callers receive `ResolverError::FunctionFailed` for failed
registered callbacks; nested callbacks do not receive unresolved arguments.
The high-level facade retains `NumericFormattingFailed` and
`DateTimeFormattingFailed` for specific formatter failures, and preserves
other resolver diagnostics as `FormattingFailed`.

The exported `MAX_FORMATTED_BYTES` limits final/temporary formatted buffers
and cumulative string argument materialization independently to 1 MiB of UTF-8
bytes. Exceeding the limit produces a raw `OutputLimitExceeded` diagnostic and
high-level `FormattingFailed`; streaming output can retain an already-written
prefix. This is not a general process-memory or callback allocation limit.

Resource and catalog declaration limits are exported as `MAX_FTL_RESOURCE_BYTES`,
`MAX_FTL_CATALOG_BYTES` and `MAX_CATALOG_DECLARATIONS`. They report
`ResourceTooLarge`, `CatalogTooLarge` or `TooManyCatalogDeclarations` without
retaining source text. Oversized catalog envelopes reject all declarations,
independent of lazy lookup order. Oversized individual resources within an
accepted envelope retain normal strict/lenient semantics. Both FTL parser
modes reject calls with over 64 combined arguments as `TooManyCallArguments`
(reported by i18n as `FluentParse`).

Unicode escape diagnostics use complete UTF-8 scalar ranges (empty at EOF).
The patched Fluent decoder handles malformed direct helper inputs without
panicking and preserves the existing replacement-character policy for invalid
scalar values. The accepted escaped opening brace decodes to a literal brace.

`MAX_RESOLUTION_STEPS` is a separate 4096-step resolver budget. Exhaustion
produces `ResolverError::ResolutionLimitExceeded`; raw formatting discards the
result, streaming returns an error, and strict UI rendering reports
`FormattingFailed`. The count is a work proxy, not a timing guarantee.

### Unit display

Use `UNIT($value, unit: "meter", unitDisplay: "long")` or
`NUMBER($value, style: "unit", unit: "meter")`. The shared bounded unit
set is documented in the README. `unitDisplay` accepts long/short/narrow;
`signDisplay` accepts the five dimension modes. Exact decimal strings and
safe Fluent numbers preserve scale without rounding or conversion. Missing
data produces the numeric formatting error. Unit output is display-only
and cannot be used as a direct selector or nested numeric operand.

### Relative time display

Use `RELATIVETIME($offset, unit: "day", numeric: "auto", style: "long")`.
The signed numeric offset and chosen unit are provided by the caller. All eight
ECMA-402 relative-time units and three widths are supported. `numeric` accepts
always/auto. Safe numeric operands with at most three meaningful fractional
digits are admitted; authored scale is ignored, strings and selectors are
rejected. ICU4X owns locale-specific phrases and plural patterns.

### List display

Use `LIST($first, $second, type: "conjunction", style: "long")`.
The bounded variadic string contract admits zero to 32 items and at most
16 KiB of total UTF-8 item text. Options are literal strings; types are
conjunction/disjunction/unit and styles long/short/narrow. Defaults are
conjunction and long. It uses the existing display-function error channel;
no numeric selector or implicit array coercion is supported.
