# @rustok/pages-admin

Module-owned admin UI of the Pages module for the classic Next admin. Following
the platform model (one GraphQL consumed by both admins; each module keeps its
own UI), this package registers the Pages navigation and provides the pages
management surface: list, create draft, unpublish, delete — all through the
`rustok-pages` GraphQL API (`pages`, `pageStarters`, `instantiatePageStarter`,
`savePageStarterFromPage`, `replacePageStarterFromPage`, `createPage`, `unpublishPage`, `archivePage`, `deletePage`). Create-page
uses the selected starter's observed revision and fails visibly when the catalog or clone fails.
Managers can create a starter from the exact-locale saved working copy; unsaved
builder changes are not included. They can edit tenant starter metadata and confirm
deletion at the observed revision. Built-ins remain read-only; metadata updates
preserve the document. Managers can set or clear a public HTTPS cover in the
metadata form. **Open cover** does not fetch anything until selected.
**Replace starter content** on the source
page uses its exact-locale saved working body and updates only the selected
tenant starter at its observed revision. No existing page or shared symbol is
changed. **Edit in Fly** opens the selected tenant starter revision in
the configured interactive Rust admin, in a new tab; Next does not
implement a parallel editor. Use **Show saved starter JSON** to copy the
saved body without editing, or **Show draft JSON** to copy unsaved starter
content before closing or reloading. Either JSON panel offers a local
**Download JSON** link. **Open saved
version in a new tab** lets you compare the saved version without closing
the draft. **Recover starter from JSON** uses the same Rust admin to create
a separate starter, even when the original has been deleted. Choose a local
JSON file or paste its text, preview any page by number without writing, then
submit to create a separate starter. It never writes over an existing key. The Rust workspace requests the browser's reload/close
warning for unsaved editor changes and unsaved recovery JSON. The create
form offers exact-locale layout keys and shows whether the starter's suggested key
is available, without applying it automatically. Catalog errors stop creation; a
preflight rechecks the choice, and the server independently checks all page
locales (PostgreSQL/SQLite; non-default assignment fails closed on MySQL).
**Preview starter** renders the selected saved starter with this exact-locale
layout; it never applies a suggestion or creates a page. Changing the context
or selection discards the old preview. If a linked section required by the starter
is unavailable for that exact locale, the form shows the missing keys instead of
a partial preview. The static sandbox omits external media.
Creation validates existence, not a layout revision. This integration has not yet
been verified against a running server or in a browser.

**Change page layout** opens the canonical native Pages picker in the
configured Rust admin for an eligible editor. The picker shows only
options available in every page language and never changes the body
or publishes the page.

Managers can open **Check published layout** from a published row to view the
canonical Pages report in the configured Rust admin. The report compares the
live composition to the same released body and today's layout and shared
sections in the displayed locale; the link neither saves nor republishes.

The create-page flow can include an initial document through `createPage`.
It sends a stable idempotency key; Next Admin persists the pending key in
tab-scoped `sessionStorage` when available (with an in-memory fallback)
before the mutation and clears it only after a successful acknowledgement. The Pages create receipt binds the key to the
actor and complete create request, including the initial document. Unpublish,
archive and delete likewise accept lifecycle keys; unpublish/delete also send
the observed list version so a stale row cannot mutate a newer page. A retry
reuses the exact operation key and the server replays the committed result
instead of repeating the side effect.

The visual page builder itself is **not** reimplemented here. The builder UI is
module-owned UI of the Rust FFA admin (`rustok-pages-admin`, Leptos connector);
this package links to it per page ("Open in builder", configured with
`NEXT_PUBLIC_RUST_ADMIN_URL` on the host). Publishing is also deliberately absent
from this surface: publish uses the builder's reviewed runtime flow, and the
GraphQL `createPage` mutation rejects `publish: true` by design.

The “With unpublished edits” filter uses the owner GraphQL list and applies to
all result pages and all translations the signed-in operator can review.

Host wiring (already done in `apps/next-admin`):

- `package.json`: `"@rustok/pages-admin": "file:./packages/pages"`
- `src/modules/index.ts`: `import '@rustok/pages-admin';` (registers nav)
- `src/app/dashboard/pages/page.tsx`: renders `PagesPage` with the session
  token/tenant, Rust admin origin (`builderBaseUrl`), and Storefront origin (`storefrontBaseUrl`).
- Provides deep links to visual editing (`builderUrlForPage`) and, for published pages, to the live storefront page (`storefrontUrlForPage`). Both use the effective locale of the list row rather than the UI language when the row falls back to another translation. A page that is not published has no storefront link; its working copy is previewed in the builder.

**Homepages** (`/dashboard/pages/homepages`) edits published page assignments
using the Pages owner workspace. Choose a channel, then its default assignment
or one of its actual targets. The searchable picker lists only pages published
and eligible for the selected channel and language. Choosing inheritance removes
a target override; choosing no page clears a channel default. An old assignment
that is no longer eligible shows its ID for identification. Saves use the
observed workspace revision; reload before repeating an uncertain save. Web
URL settings stay separate, and an assignment alone does not enable rendering
on a non-Web storefront.

**Web URLs** is shown only for Web targets and channel defaults that have a
Web target. It sets an optional Shop segment per enabled language and a
scope-wide optional language-prefix policy. A blank segment or **Inherit**
clears that override; **Show the language prefix** is an explicit override.
The default `/shop` address remains a compatibility redirect when a custom
Shop address is active. The Web controls share the channel revision with
homepage assignments: after either save the other panel reloads its revision.
