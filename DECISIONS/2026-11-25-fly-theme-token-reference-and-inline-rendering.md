# Fly theme-token reference and inline-rendering contract

- Date: 2026-11-25
- Decision status: Accepted
- Implementation status: In progress
- Owners: Fly
- Extends: [Fly token authoring and single backlog](./2026-10-14-fly-token-authoring-and-single-backlog.md)
- Supersedes: The unchanged-reference rename rule in [Fly token authoring and single backlog](./2026-10-14-fly-token-authoring-and-single-backlog.md).
- Superseded by: None

## Context

Fly design tokens are project-owned CSS custom properties. The editor exposes token usage
inspection and a rename command, while the renderer supports both generated style hooks and an
inline-only mode. These paths must agree on what constitutes a token reference and where token
values become available. A broad text replacement can corrupt authored content, and suppressing
all generated CSS can leave otherwise valid inline styles referencing undefined custom properties.

## Decision

1. A token name is stored without the CSS `--` prefix. Its CSS custom property is
   `--{name}`.
2. `ThemeCommand::Rename` and `find_token_usages` operate on actual CSS `var()` function
   arguments. They match the complete custom-property name, include nested fallback expressions,
   and ignore quoted strings, comments, and unrelated identifiers or custom-property text.
3. A malformed or escaped `var()` expression is not partially rewritten. Existing validation
   remains fail-closed for malformed CSS values.
4. With `RenderPolicy.emit_style_hooks=true`, theme custom properties are emitted in the
   generated root stylesheet and component style hooks are emitted as before.
5. With `RenderPolicy.emit_style_hooks=false`, generated project CSS and style identity hooks
   remain disabled. Validated theme custom properties are instead emitted on the rendered root
   element as inline custom properties, inheriting into descendants. Authored component styles,
   including embed component styles, use the inline style path.
6. Invalid theme-token definitions do not produce root custom properties. Inline declarations
   referencing unavailable tokens are filtered by the existing style admission path.

## Sources of truth and ownership

The Fly project owns its token definitions. The theme command and renderer share the structural
reference and admission rules.

## Invariants

A rename changes exact semantic var() references, including nested fallbacks. An inline-only
render exposes validated token values on the root element.

## Non-goals

The decision does not change editor panel ownership or introduce generated project CSS in inline
mode.

## Data, transaction, and concurrency boundary

Rename is one project command. Reference usage and rendered styles are computed from the
resulting project snapshot.

## Context dimensions

Apply the selected renderer policy to the current project and its token names. Embeds keep their
provider attributes.

## Events and projections

Usage inspection and generated or inline CSS are derived from the same project tokens, without
persisted usage state.

## Failure semantics

Malformed CSS or invalid token definitions fail the existing style admission. A rename does not
partially rewrite an invalid reference.

## Migration and cutover

Apply the structural rename rule in Fly with existing project snapshots. The single-backlog and
panel decisions in the previous ADR remain active.

## Alternatives considered

Replacing text by name can corrupt unrelated literals. Disabling all token output in inline mode
leaves valid downstream references unresolved.

## Consequences

- Renaming a token preserves references that are semantically CSS variable references without
  rewriting literal text that merely contains the same characters.
- Nested fallbacks remain renameable and discoverable by usage inspection.
- Inline-only rendering remains self-contained for validated theme tokens without reintroducing
  generated project CSS.
- Embed components obey the same inline-style policy as ordinary components while retaining
  their provider-controlled iframe attributes and aspect-ratio declaration.

## Verification

Unit coverage belongs beside the owning contracts: theme rename and usage tests in `theme.rs`,
CSS variable parsing and inline rendering tests in `render.rs`. Host-mounted iframe and browser
verification remain owned by the Page Builder integration.
