# RusToK Brand Admin

Leptos FFA package for brand catalog and product brand relationship administration.

## Responsibilities

- Expose brand-owned admin routes and views.
- Consume the host-provided locale and route context.
- Keep native SSR and GraphQL-capable surfaces aligned.
- Manage brand lifecycle, metadata, localized presentation, and product associations.

## Interactions

The package calls Brand owner contracts and shared UI transport libraries. Admin hosts provide composition and authentication context.

## Entry points

- `src/lib.rs` — public admin package surface.
- `src/transport.rs` — owner transport adapters.
- `src/ui/leptos.rs` — Leptos UI components and `BrandAdmin` root view.

For the formal Rust API contract and guarantees, see [`CRATE_API.md`](CRATE_API.md).
See the [Brand documentation](../docs/README.md) and the [module UI guide](../../../../docs/UI/module-package-implementation.md).


The logo field accepts an existing public Media image UUID, not a URL. On edit, an
unchanged UUID is omitted and a cleared field removes the logo. Both native and GraphQL
writes use Brand's Media validation; a failed validation leaves the form open.

The logo field can open Media's paginated image picker. It fills the UUID without saving;
Brand still validates the assignment on submit. Manual UUID entry and clearing remain available.
