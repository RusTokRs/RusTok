# Next IU

Next.js (React) component implementation, aligned with IU tokens and API contracts.


## Data tables

`StaticGrid.tsx` contains the shared React table primitives and the static grid
renderer. Next Admin and the storefront provide typed rows, stable identities,
column renderers and accessible names. Use `renderRowDetails` for optional
content across the columns of an expanded row. Next Admin owns route state
and server pagination through its table shell.

Run `npm --prefix apps/next-admin run test:grid` for the shared renderer tests.
