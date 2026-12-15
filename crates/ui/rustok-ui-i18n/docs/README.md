# `rustok-ui-i18n` Documentation

`rustok-ui-i18n` is the framework-agnostic UI message catalog boundary for RusToK.

## Purpose

- provide shared Project Fluent catalog construction and key resolution;
- support Leptos and future UI adapters through the same non-reactive API;
- keep effective-locale policy in the host/runtime layer while centralizing reusable locale/header syntax primitives;
- preserve Fluent's Unicode bidi isolation around interpolated values by default.

## Responsibility Zone

- compile embedded `.ftl` resources into concurrent Fluent bundles, either eagerly as one catalog or lazily per locale;
- parse complete Unicode locales, canonicalize CLDR aliases, and project them to Fluent catalog identities;
- parse bounded `Accept-Language` values with exact q-values and full/catalog projections;
- expose CLDR directionality, likely-script-aware fallback, and same-language regional inheritance without host-maintained language lists;
- resolve requested, default, platform and literal fallback paths;
- resolve compound-message values/attributes and report the catalog locale that supplied them;
- validate value/attribute schemas, transitive Fluent references, and supported function names before strict startup;
- expose lenient UI rendering and strict validation/resolution APIs with typed diagnostics;
- provide module declaration and argument-construction macros without framework dependencies.

Runtime requests use ICU4X Unicode locale parsing and CLDR canonicalization. The complete identity,
including extensions, is available through `normalize_unicode_locale`; Fluent catalog selection uses
its language/script/region/variant projection through `normalize_locale_tag`. Catalog declarations
remain extension-free by design. The crate owns reusable `Accept-Language` field parsing and quality
ordering; the host still owns query/cookie/header precedence, supported-locale filtering, user/tenant
policy, and final effective-locale selection.

`UiMessages` retains the compatibility behavior of constructing one complete catalog on first access.
For large embedded language sets, `LazyUiMessages` indexes canonical declarations once and parses only
locale bundles reached by actual fallback chains. Complete `validate()`/`prepare()` calls remain eager
and fail closed for CI/startup assurance. `known_diagnostics()` exposes declaration errors and
observed resource/default failures without parsing additional lazy resources; the module
macro exposes the same accessor. Lazy parsing saves startup work and resident bundle state, not
embedded binary bytes; external/downloadable resources remain an adapter concern.

## Integration

- Module-owned UI packages use `UiMessages` directly from local `i18n.rs` files without framework adapter crates.
- `rustok-api` owns request-policy composition and keeps only a compatibility re-export of the shared catalog-oriented `Accept-Language` preference helper.
- Host applications pass the effective locale; this crate does not inspect cookies, headers,
  route query parameters or framework context.
- `@rustok/next-fluent` uses the same bidi-safe interpolation default so Rust and Next.js render
  mixed-direction arguments consistently.

## Verification

- `cargo test -p rustok-ui-i18n`
- `cargo clippy -p rustok-ui-i18n -- -D warnings`
- `cargo check -p rustok-ui-i18n --target wasm32-unknown-unknown`

## Related Documents

- [Root README](../README.md)
- [Public API Reference](./public-api.md)
- [Implementation Plan](./implementation-plan.md)
- [Module UI Package Implementation Guide](../../../../docs/UI/module-package-implementation.md)
- [Platform Documentation Map](../../../../docs/index.md)


For exact numeric display use `UiDecimalFormatter`; reuse it for a render scope. Preserve the numeric
selector separately from the localized display value. Currency rounding and time-zone choices remain
host/domain responsibilities. Fluent numeric interpolation and the supported subset of `NUMBER`
use cached ICU4X formatters bound to the source catalog locale. Request Unicode extensions are only
honored by the explicit exact formatter; catalog declarations remain extension-free.

Explicit NUMBER rounding normalizes its numeric selector before plural selection. A fractional minimum retains the source literal or nested NUMBER scale, bounded by the explicit maximum. The bounded subset
supports fraction or significant digit precision, not mixed precision priorities. High-level lookup
reports NUMBER callback failures even when upstream Fluent records no resolver diagnostic.
Decimal NUMBER rejects operands and rounded results outside the shared safe-integer
magnitude (2^53 - 1); plain numeric interpolation retains the wider exact Rust range.

Date/time display uses ICU4X `UiDateTimeFormatter` and Fluent `DATETIME`. The explicit formatter
honors complete Unicode calendar/hour-cycle preferences. Fluent uses the source catalog locale
and caches a finite set of date/time styles. Explicit IANA time-zone conversion uses bundled
chrono-tz data, without adding a zone to the formatter cache key. Hosts select the zone;
Fluent DATETIME requires an explicit instant when a zone is supplied. The direct Rust API
also accepts unambiguous wall times and rejects gaps/overlaps instead of silently disambiguating.

Exact percentage and currency display uses `UiPercentFormatter` and `UiCurrencyFormatter`,
with the experimental ICU dependency pinned and private. Preserve the domain's supplied scale;
never send monetary values through Fluent's f64 numeric argument path.

Fluent NUMBER currency and percent styles and the direct CURRENCY/PERCENT functions
use the same exact display adapters with a finite
per-catalog cache. Currency accepts strings only, while percent accepts strings or bounded
numeric ratios and optional fractional rounding after scaling. The percent maximum
preserves the input's scaled fractional zeroes up to that maximum, and the minimum
sets a padding floor. Signed zero is valid where zero precision is allowed.
They produce display text;
use a separate numeric selector. Direct display-function and dimension-style selectors fail catalog validation.
