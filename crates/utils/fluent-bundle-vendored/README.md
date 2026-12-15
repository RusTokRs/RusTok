# fluent-bundle (vendored)

A minimal local patch of the crates.io release **0.16.0**, pinned to upstream
[f22da4ea48328b4c617b7666c482634c49fbe0a7](https://github.com/projectfluent/fluent-rs/commit/f22da4ea48328b4c617b7666c482634c49fbe0a7)
(the release's .cargo_vcs_info.json). The source is distributed under its original
MIT OR Apache-2.0 licenses, retained alongside this file.

The local Rust 2024 port relies on implicit reference bindings when matching
borrowed AST nodes. This preserves the upstream borrow and lookup behavior
without the redundant explicit binding modifiers rejected by this edition.

The local functional corrections are:

- `src/types/mod.rs`: exact numeric select variant matching compares numerical
  values, not formatting options. Public `PartialEq`, selector order and plural
  category selection are unchanged. For example, `minimumFractionDigits: 2`
  no longer prevents matching `[1]`.
- `src/types/number.rs`: plural operand conversion is fallible, validates the
  finite numeric range and visible fraction scale, and uses checked arithmetic
  when restoring minimum fraction digits. Invalid operands become typed resolver
  errors instead of panics or silently selecting a default variant. The raw
  plural adapter also rejects unnormalized rounding/dimension options and
  large integers whose shortest decimal spelling differs from their stored
  value; the UI NUMBER callback owns normalization before selection.
- `src/types/number.rs`: plain number stringification bounds minimum-fraction
  padding to the resolver's 1 MiB output limit, avoids allocation amplification,
  and treats zero minimum fraction digits as no additional decimal point.
  Raw resolver interpolation and function results detect rejected padding
  before stringification, reporting the fatal output limit instead of
  silently returning the unpadded number. Direct `as_string()` retains its
  bounded, non-diagnostic compatibility behavior.
- `src/types/plural.rs`: cardinal and ordinal categories use ICU4X 2.2.0
  (CLDR 48.2.1), matching the workspace's locale/decimal data generation.
  The baked provider's actual fallback locale is inspected so unsupported
  languages retain Fluent's established English fallback instead of silently
  selecting ICU's generic `und` rules.
- `src/types/number.rs`: a narrowly isolated `RawPluralOperands` adapter
  preserves the existing 19-visible-fraction-digit contract. ICU4X's stable
  `FixedDecimal` conversion retains only 18 digits; the vendored dependency is
  pinned to 2.2.0 because this internal raw operand API is explicitly unstable.
- `src/resolver/inline_expression.rs`: interpolating a missing term-local
  variable records a resolver error instead of returning an unreported
  placeholder. Missing term-local selector variables still choose the default
  variant; external arguments do not populate term-local parameters.
  Explicit `FluentValue::Error` arguments now report an unresolved variable
  in both interpolation and selector evaluation instead of silently rendering
  an empty value or executing the default branch.
- `src/resolver/inline_expression.rs`: term calls save and restore the caller's
  local argument frame, including on failed nested references. Nested terms
  never inherit arguments implicitly, and returning from a term cannot expose
  external message arguments in place of the enclosing term's parameters.
- `src/resolver/{inline_expression,scope,pattern}.rs`: nested inline placeables
  consume the same 100-placeable budget as pattern placeables. Budget exhaustion
  reports `TooManyPlaceables` once; nested and literal error placeholders are
  non-recursive and cannot panic.
- `src/resolver/scope.rs`: cycle tracking compares active pattern identities,
  not structural AST equality. Identically authored distinct terms no longer
  produce false runtime cycle errors; revisiting the same node still fails.
- `src/resolver/{inline_expression,scope,errors}.rs`: interpolation and selector
  functions share one error-aware resolution path. Unknown functions and failed
  callbacks produce diagnostics; enclosing callbacks are not invoked with
  unresolved arguments or partially rendered references.
- `src/resolver/{scope,pattern,inline_expression,errors}.rs` and `src/bundle.rs`:
  bound each formatted buffer and cumulative materialized string arguments to
  1 MiB of UTF-8 bytes. Limit failures report `OutputLimitExceeded` once;
  `format_pattern` discards the result, and `write_pattern` returns a write error
  (already streamed bytes cannot be retracted). User callbacks/transforms can
  allocate their own results before the resolver checks their lengths.

The workspace patch selects this source for all consumers of fluent-bundle
0.16.0; it is excluded from workspace membership like other third-party
vendored dependencies. Regressions live in rustok-ui-i18n's decimal formatting and compound-message
integration tests. The ICU4X packages are already present in the workspace lockfile through the
shared locale/decimal stack; the vendored crate adds direct edges only. Retire
each correction once
a compatible upstream release includes it and passes the corresponding regressions.

## Upstream README

# Fluent Bundle

[![crates.io](https://img.shields.io/crates/v/fluent-bundle.svg)](https://crates.io/crates/fluent-bundle)
[![docs.rs](https://img.shields.io/docsrs/fluent-bundle)](https://docs.rs/fluent-bundle)
[![Build](https://github.com/projectfluent/fluent-rs/actions/workflows/test.yaml/badge.svg)](https://github.com/projectfluent/fluent-rs/actions/workflows/test.yaml)
[![Coverage Status](https://coveralls.io/repos/github/projectfluent/fluent-rs/badge.svg?branch=main)](https://coveralls.io/github/projectfluent/fluent-rs?branch=main)

The `fluent-rs` workspace is a collection of Rust crates implementing [Project Fluent][],
a localization system designed to unleash the entire expressive power of natural language translations.

This crate is a low-level implementation of a collection of localization messages for a single locale.

[Project Fluent]: https://projectfluent.org

Usage
-----

```rust
use fluent_bundle::{FluentBundle, FluentResource};
use unic_langid::langid;

fn main() {
    let ftl_string = "hello-world = Hello, world!".to_owned();
    let res = FluentResource::try_new(ftl_string)
        .expect("Could not parse an FTL string.");

    let langid_en = langid!("en");
    let mut bundle = FluentBundle::new(vec![langid_en]);

    bundle.add_resource(&res)
        .expect("Failed to add FTL resources to the bundle.");

    let msg = bundle.get_message("hello-world")
        .expect("Failed to retrieve a message.");
    let val = msg.value.expect("Message has no value.");

    let mut errors = vec![];
    let value = bundle.format_pattern(val, None, &mut errors);

    assert_eq!(&value, "Hello, world!");
}
```

Get Involved
------------

`fluent-rs` is open-source, licensed under both the Apache 2.0 and MIT licenses.  We
encourage everyone to take a look at our code and we'll listen to your
feedback.


Discuss
-------

We'd love to hear your thoughts on Project Fluent! Whether you're a localizer
looking for a better way to express yourself in your language, or a developer
trying to make your app localizable and multilingual, or a hacker looking for
a project to contribute to, please do get in touch on the mailing list and the
IRC channel.

 - Discourse: https://discourse.mozilla.org/c/fluent
 - Matrix channel: <a href="https://chat.mozilla.org/#/room/#fluent:mozilla.org">#fluent:mozilla.org</a>

The resolver also counts pattern elements, calls, call arguments, variant
comparisons/default scans and attribute comparisons against a shared 4096-step
budget. Exhaustion reports `ResolutionLimitExceeded` once and stops further
resolution; raw formatting discards the result and streaming returns an error.
This is a counted-work proxy, not a bound on arbitrary callback runtime.

The raw resolver now validates authored numeric literals before binary64
conversion can hide a decimal change. Numeric selectors are admitted before
any exact or category variant is compared, even when no plural categories are
present. The high-level UI catalog validator still checks all branches and
duplicate variants at catalog admission; the raw resolver checks evaluated
expressions and reached variant keys.

Reported selector failures no longer execute default branches. Unknown callees
are checked before their arguments; argument evaluation stops on the first
failure, and a term is never entered with a failed local parameter. Omitted
term-local selectors still choose their default. These are local evaluation
barriers; the raw resolver can still collect diagnostics from independent
placeables when no fatal limit is hit.

Term lookup now resolves the precise value/attribute target before evaluating
arguments, with the existing counted attribute scan. Failed attribute lookup
cannot invoke a callback supplied as an argument. Each successful nested term
still installs its own parameters and restores the caller's frame on return.

Placeable exhaustion is now fatal for raw formatting as well as facade
lookups: buffered output is discarded and streaming returns a write error
(already written bytes cannot be recalled). The same single-diagnostic and
fresh-per-resolution guarantees apply to all three resolver budgets.

Resolver error collection also bounds cumulative owned identifier payloads to
1 MiB per resolution. Repeated failed selectors cannot retain unbounded copies
of an authored identifier while producing little or no output. Exhaustion
stops resolution with the existing fatal output-limit diagnostic; prior errors
remain available.

Temporary argument buffers begin with the remaining cumulative argument budget,
not a fresh full output allowance. Numeric options' owned currency strings are
charged before resolver copies and when returned by callbacks. Opaque custom
values and allocations inside host callbacks remain outside this accounting.

A custom value formatter that declines a number (`None`) now follows the same
raw padding-limit check as a bundle without a formatter. A formatter that
handles the value still controls its display, subject to the output limit.
The resolver invokes the formatter only once per interpolation.

The public `FluentValue::matches` helper also rejects inadmissible numeric
operands on either side, including exact-value comparisons. Valid numbers
continue to match independently of presentation scale and signed zero.

Explicit `FluentValue::None` arguments now produce a missing-reference error
when read. Callback results of `None` are failures, not successful empty
interpolations or default selectors. Unused optional arguments, explicit
empty strings and omitted term-local selectors retain their distinct meanings.

- The resolver separately bounds active expression frames to 100 across
  reference and argument evaluation. Depth exhaustion is a fatal
  `ExpressionDepthLimitExceeded` diagnostic, independent of placeable,
  work and UTF-8 materialization budgets.
