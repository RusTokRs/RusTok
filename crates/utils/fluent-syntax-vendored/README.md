# fluent-syntax (vendored)

Local patch of upstream **0.12.0**, sourced from
[f22da4ea48328b4c617b7666c482634c49fbe0a7](https://github.com/projectfluent/fluent-rs/commit/f22da4ea48328b4c617b7666c482634c49fbe0a7),
the same upstream revision used for the vendored fluent-bundle 0.16.0.
The original MIT and Apache-2.0 licenses are retained.

Both parser modes bound recursive grammar descent to 64 combined active
placeable and function/term argument-list frames. The parser rejects the
65th frame before descending, with `ErrorKind::NestingLimitExceeded`.
The counter is restored after errors, including attribute failures, so
normal error recovery remains available. Flat sibling expressions,
comments and quoted literal contents do not consume nesting frames.
This is separate from the runtime resolver's 100-placeable budget.

No new runtime dependency or version is introduced. The workspace patch
keeps the AST types shared across all Fluent consumers. Upstream
`serde` and `json` features remain available. The standalone manifest
omits upstream development-only benchmark/fixture targets.

## Upstream README

# Fluent Syntax

[![crates.io](https://img.shields.io/crates/v/fluent-syntax.svg)](https://crates.io/crates/fluent-syntax)
[![docs.rs](https://img.shields.io/docsrs/fluent-syntax)](https://docs.rs/fluent-syntax)
[![Build](https://github.com/projectfluent/fluent-rs/actions/workflows/test.yaml/badge.svg)](https://github.com/projectfluent/fluent-rs/actions/workflows/test.yaml)
[![Coverage Status](https://coveralls.io/repos/github/projectfluent/fluent-rs/badge.svg?branch=main)](https://coveralls.io/github/projectfluent/fluent-rs?branch=main)

The `fluent-rs` workspace is a collection of Rust crates implementing [Project Fluent][],
a localization system designed to unleash the entire expressive power of natural language translations.

This crate is a low-level parser, AST, and serializer API for the Fluent Syntax.

[Project Fluent]: https://projectfluent.org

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
a project to contribute to, please do get in touch on discourse and the IRC channel.

 - Discourse: https://discourse.mozilla.org/c/fluent
 - Matrix channel: <a href="https://chat.mozilla.org/#/room/#fluent:mozilla.org">#fluent:mozilla.org</a>

Call argument lists also accept at most 64 combined positional and named
arguments. The 65th argument produces `ErrorKind::TooManyCallArguments`
before parsing it. Both parser modes preserve that diagnostic in attributes
and recover subsequent entries.

Unicode escape diagnostics now preserve UTF-8 boundaries, including malformed
hexadecimal escapes in attributes. Both public Unicode decoding helpers handle
truncated/unknown escapes without panicking, decode the parser-supported `\{`
escape, and preserve non-hexadecimal text following incomplete hex escapes.
Invalid Unicode scalar values continue to decode to U+FFFD.

Both parser modes accept signed numeric literals in named arguments, including
`-0` and negative decimal term parameters. Named values remain literal-only:
term references and variable references in that position are rejected. Numeric
function-specific bounds are checked by the owning catalog validator rather
than by the syntax parser.

Call arguments require comma separators (including across lines); a trailing
comma is accepted. Named argument values are restricted to string and numeric
literals, including signed numbers. Bare message references, attribute
references and nested function calls cannot bypass the literal-only grammar.
Both full and runtime parsers enforce these rules.

Both public parser modes normalize reported byte ranges to complete UTF-8
scalars and clamp EOF diagnostics to the source length. Unknown escapes
retain the offending scalar rather than its first byte's decimal spelling;
attribute parsing preserves the same diagnostic and recovers later entries.

A single leading UTF-8 BOM is ignored in both parser modes. Diagnostic ranges
continue to refer to the original source, including the three BOM bytes.
Interior BOMs are not removed and ordinary text is not normalized.

A default variant marker (`*`) must immediately introduce a bracketed variant.
A dangling marker cannot satisfy the required-default check or produce a
select AST without a real default. Both parser modes reject it before runtime.
