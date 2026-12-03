# rustok-ui-i18n / CRATE_API

## Purpose

`rustok-ui-i18n` provides framework-agnostic Project Fluent message catalogs, BCP-47 / Unicode locale normalization, CLDR-aware structural fallback chains, bounded `Accept-Language` header parsing, and thread-safe UI message translation helpers for RusToK.

## Architecture & Responsibilities

- **Thread Safety & WASM Portability**: `UiMessages` and `PreparedUiMessages` implement `Send + Sync` and compile without filesystem access for WebAssembly targets.
- **Project Fluent Message Catalogs**: Wraps `fluent-bundle` into ergonomic catalog abstractions with lazy (`LazyUiMessages`) and pre-validated (`PreparedUiMessages`) runtime modes.
- **Bidirectional Unicode Isolation**: Preserves Unicode directional isolation characters (`\u{2068}` and `\u{2069}`) to prevent text injection and bidirectional formatting bleeding.
- **Fail-Soft Locale Fallback Hierarchy**: Implements CLDR candidate resolution: exact locale, equivalent regional spelling only when its script matches the region's likely script, all variants removed as one layer with the same equivalence, same-language CLDR regional parents, likely-script parent, structural region/script removal, valid configured default, `"en"`, then caller-provided literal fallback.
- **Header Parsing & Protection**: Parses and weights HTTP `Accept-Language` headers with bounded length and range limits to prevent algorithmic denial of service.

## Public Surface

### Modules
- `accept_language`: `Accept-Language` header parsing, q-factor sorting, and locale preference resolution.
- `bundle`: Project Fluent catalog and bundle builders (`build_fluent_bundle`, `build_fluent_catalog`).
- `error`: Typed error structures (`BundleBuildError`, `I18nError`, `MessageKeyError`, `AcceptLanguageError`).
- `locale`: Unicode locale normalization, canonicalization, candidate chains, and text direction (`TextDirection`).
- `messages`: Thread-safe runtime catalog (`UiMessages`), prepared translator (`UiLocaleTranslator`), and message resolution.
- `lazy`: On-demand parser and catalog facade (`LazyUiMessages`).
- `macros`: Diagnostic and lookup macros (`declare_module_i18n!`, `fluent_args!`, `try_fluent_args!`, `t!`, `module_t!`).
- `arguments`: Checked `TryFluentValue` conversion and `FluentArgumentError` before numeric argument admission.
- `prelude`: High-level consumer prelude.

### Primary Public Types & Enums
- `UiMessages`: Primary thread-safe container for multi-locale Fluent resources.
- `PreparedUiMessages`: Compiled and schema-verified catalog ready for concurrent lookup.
- `UiLocaleTranslator`: Bound translator instance for a specific resolved locale.
- `ResolvedMessage`: Translated string with canonical source-catalog locale.
- `TextDirection`: Directionality enum (`LeftToRight`, `RightToLeft`).
- `FluentCatalog`: Compiled fluent catalog map.
- `UiDecimalFormatter`: Reusable exact decimal display formatter with typed `DecimalFormatError` failures.
- `UiPercentFormatter`, `UiCurrencyFormatter`: Exact ratio and major-unit currency display, without domain rounding.
- `UiDateTimeFormatter`: Locale-aware date/time formatting with explicit IANA-zone conversion and typed errors.
- `AcceptLanguagePreference`: Structured header language preference entry.
- `I18nError`: Comprehensive translation and resolution error type.

### Methods & Helpers
- `locale_candidates(requested: Option<&str>, default_locale: &str) -> Vec<String>`: Calculates fallback search chain.
- `normalize_locale_tag(tag: &str) -> Option<String>`: Normalizes locale strings into BCP-47 canonical tags.
- `normalize_admin_locale(locale: Option<&str>) -> &'static str`: Maps admin dashboard locale to supported codes.
- `parse_accept_language(header: &str) -> Vec<AcceptLanguagePreference>`: Parses and sorts `Accept-Language` header.
- `preferred_locale_from_accept_language(header: Option<&str>) -> Option<String>`: Returns the highest-quality complete Unicode locale; host policy owns supported-locale matching.

## Invariants & Guarantees

1. **Thread Safety**: All public message catalog holders implement `Send + Sync`.
2. **Zero DOM or Framework Bindings**: No dependencies on Leptos, Dioxus, React, or browser global DOM objects.
3. **Bounded Header Processing**: `Accept-Language` header parsing is bounded by `MAX_ACCEPT_LANGUAGE_LEN` (4096 bytes) and `MAX_ACCEPT_LANGUAGE_RANGES` (64 ranges).
4. **BiDi Isolation**: Formatted variables are wrapped in bidirectional isolate marks preventing script direction tampering.
5. **Deterministic Fallback**: Missing keys never panic; they return the caller-provided literal fallback in lenient mode or a typed `I18nError` in strict mode.

## Dependencies & Boundaries

- **Upstream Dependencies**:
  - `icu_datetime`: Locale-aware dates and time, with caller-owned time-zone selection.
  - `chrono-tz`: Bundled IANA transition rules for explicit time-zone conversion.
  - `icu_decimal`: Exact locale-aware decimal display, grouping and supported numbering systems.
  - `icu_experimental`: Pinned private locale-aware currency and percentage display adapters.
  - `fluent-bundle`, `fluent-syntax`: Mozilla Project Fluent parsing and runtime formatting.
  - `icu_locale`: Unicode CLDR locale canonicalization and parsing.
  - `unic-langid`: Language identifier handling.
  - `tracing`: Structured logging and diagnostic spans.
- **Downstream Consumers**:
  - `rustok-ui-leptos`, `rustok-ui-dioxus`.
  - Admin dashboards, storefront applications, and module UI packages.
- **Boundary Rules**:
  - UI framework adapters (Leptos/Dioxus) provide reactive signal wrappers over `UiLocaleTranslator`.
  - Database persistence and backend localization are owned by their respective domain modules and host/runtime locale contracts, not this UI crate.
