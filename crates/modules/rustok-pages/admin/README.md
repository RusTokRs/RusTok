# rustok-pages-admin

Create-page reads the Pages GraphQL starter catalog and instantiates the selected
built-in or tenant starter at its observed revision. Catalog, clone and revision
errors stop creation; no blank fallback is substituted. Page titles are metadata:
example text in a preset is editable in the builder and is not rewritten. The
starter's suggested layout is shown with exact-locale availability. **Use suggested
layout** sets the normal layout selector in the interactive create form only if
the current catalog allows the exact key. Changing starters does not overwrite the
operator's layout choice. **Preview starter** shows the selected
saved body before creation in the interactive form. The preview has no effects
on the draft, excludes layout chrome, and does not request external media. Layout catalog errors block creation; the selected key is rechecked
before create. The server independently checks every page locale on creation
(PostgreSQL/SQLite; non-default selection fails closed on MySQL). It validates
existence, not a layout revision. The page workspace can
create a new starter from a saved exact-locale working body and displays its revision;
unsaved editor changes are not included. Managers can edit tenant starter metadata
and confirm deletion at the observed revision; built-ins remain read-only, and the
starter document is not changed by metadata edits. **Cover image URL** sets a
public HTTPS cover for a tenant starter, **Remove cover** clears it on save, and
**Open cover** opens the saved link on request. **Copy starter**
in the interactive catalog copies a built-in or tenant starter's observed
snapshot to a new key and name. The original, its previously created pages and
shared definitions are unchanged. In the interactive page workspace,
**Replace starter content** copies the exact-locale saved body into the
selected tenant starter at its observed revision. It never writes to the
source or existing pages and preserves the starter's metadata, thumbnail
and suggested layout. **Edit in Fly** opens a tenant starter at the
observed revision in a separate workspace of the interactive (hydrate/CSR)
admin. Editors can use Fly's layers, components and styles while viewing the
active page of the blueprint in a sandboxed preview with no external media.
The selected language is only used to read and validate shared sections;
the starter itself is not locale-scoped. The preview does not load a layout.
A document save changes neither catalog metadata, shared definitions, nor pages.
Conflicting or uncertain saves keep the draft in the open workspace.
**Open saved version in a new tab** loads the current tenant starter at the
same shared-section locale and leaves the original workspace unchanged.
After a stale catalog link, the same action opens a fresh comparison tab
without relaxing the original revision check. The new tab uses the revision
returned with its own saved body; it never merges or imports the other tab's edits.
**Show saved starter JSON** exposes the body at the last revision opened or
acknowledged in this tab, even without edits. **Show draft JSON** separately
exposes the latest unsaved body before refreshing or closing the tab. Both
expose read-only compact JSON, with a **Download JSON** link for the same
body. The local file includes all blueprint pages and shared-section
references, but no section definitions or catalog settings. The download link
is released when the JSON panel closes or its body changes. Copying or
downloading does not write to the server or browser storage. A save
acknowledges only the submitted body; later edits still count as unsaved.
While a draft differs from the acknowledged body, Fly requests the browser's
leave confirmation on document reload or close. The JSON recovery form
requests the same confirmation while it holds pasted content that has not
been saved. The guard is removed once no unsaved changes remain, for example
after an acknowledged save or undoing every edit. This is a browser prompt,
not persistent recovery or an in-app route guard.
No-JavaScript admin builds do not provide this visual editor.

> **For contributors and AI agents — choose the relevant guide before modifying this package:**
> [Architecture](../../../../docs/UI/module-package-architecture.md) |
> [Implementation](../../../../docs/UI/module-package-implementation.md) |
> [Verification](../../../../docs/UI/module-package-verification.md) |
> [Public API Contract](CRATE_API.md)

## Purpose

`rustok-pages-admin` publishes the Leptos admin root page for the `rustok-pages` module.

## Responsibilities

- Export the module-owned `PagesAdmin` root component for `apps/admin`.
- Keep pages-specific admin UI inside the module boundary instead of `apps/admin`.
- Act as the canonical working admin vertical slice for module-owned page CRUD.
- Expose contract-safe page-builder capability surfaces (`preview/tree/properties/publish`) on top of the vendor-neutral `grapesjs` backend payload.
- Keep write-path error handling consistent (`validation/sanitize/runtime`) for page-builder flows.
- Own the page editor and its SEO mount under the [SEO authoring contract](../../rustok-seo/docs/README.md#entity-seo-authoring).

## Interactions

- Used by `apps/admin` through manifest-driven generated wiring.
- Uses the pages module GraphQL contract for list/create/edit/update/publish/delete flows.
- Writes the visual builder payload into the sole `body.document` field; Pages
  selects the Page Builder format server-side.
- Opens the editor and the revision history only for a page whose document the
  principal may read (`documentReadable`). Otherwise the workspace shows
  "Document not available", and builder requests for that page answer
  `403 DOCUMENT_UNAVAILABLE`; the starter document is never shown in its place.
  The notice is localized (`pages-document-*` in `locales/`); the text of the
  `403` problem is the English `DOCUMENT_UNAVAILABLE_MESSAGE`, like other
  problem texts of the endpoint.
- Offers "Restore" in the revision history only to a principal whose permission
  snapshot grants `pages:update` (`access::pages_can_restore_body_revision`).
  The history itself is readable with `pages:publish` as well. The Page Builder
  editor's Publish action saves the working copy through `save_document` and
  therefore requires `pages:update`; `pages:publish` alone does not grant that
  editor action. Actual publication remains a separate Pages workflow. The server
  remains the authority and also applies the ownership scope of the grant.
- The current metadata properties editor saves page-local values through
  Pages. Mounting the shared explicit SEO editor and applying its tenant
  availability gate are part of the [owner editor cutover](../../rustok-seo/docs/implementation-plan.md#owner-editor-cutover).
- Follows the generic host route contract `/modules/:module_slug`.

## Entry points

- `PagesAdmin`

During page creation, **Preview starter** renders the selected starter and
explicitly selected layout for the exact page language. It does not create a
page or apply the starter's suggested layout automatically. A changed
selection hides the previous preview; external media are not loaded.

## Changing an existing page layout

**Change page layout** opens a native form in a separate tab from the
Pages workspace or the Next Admin page row. It lists only alternatives
available in every exact language of that page. It does not silently
replace an unavailable legacy assignment, edit content, or publish.
The form binds the current page version and tenant, and requires the
standalone Rust admin's authenticated, CSRF-protected layout assignment
route. The general metadata panel no longer accepts a free-form layout
key. Reload the page workspace to see the new assignment; the open Fly
editor is not closed or modified by the form.

Before saving, choose a **Preview language** and use **Preview in a new tab**.
The server renders the selected layout and its current shared sections around
the saved body in that exact language (a saved draft takes precedence). It
rechecks the assignment permission, page version, and available languages and
layouts in one read snapshot. A missing Fly body is reported rather than
falling back to another language. The preview is static and noninteractive;
unsaved canvas edits, live runtime data, and remote media are not shown.
It never saves the assignment or publishes; use **Save layout assignment**
separately. The preview does not lock the page or catalog for a future save.

## Editorial Blog homepage blocks

In the Fly editor, the **Editorial Blog** palette offers **Editor’s pick**,
**Explore categories** and **Latest articles** when Blog is effectively enabled.
Insert or drag any of them onto an existing page; each adds an editable heading
and the same inert storefront slot as the **Editorial Blog** starter. The
authenticated intent rechecks module admission and normal edit permission.
The blocks do not read drafts or query Blog in the canvas. On a published
**Blog** homepage assignment, both storefronts fill them with public Blog
data. In the inspector, **Latest articles settings** lets authors select
**Automatic** or a maximum of 1–5 articles for each Latest articles block.
The setting is draft-only until publish; the first eligible block still wins
on the storefront. Automatic retains the existing behavior: at most six
articles, or five when a featured story is shown. Publication and the Blog
homepage assignment are still separate actions.

For **Editor’s pick**, the article suggestions use the shared native select.
Choose a published title explicitly before applying it to the draft; the
placeholder does not select or save an article.

The Next.js admin Pages list opens this same Fly editor through **Open in
builder**; it does not host a second palette.

## Shop homepage catalog blocks

The Page Builder Commerce palette offers **Categories**, **New arrivals**, and
the original combined **Live catalog**. Commerce and Product must be effectively
enabled for the tenant, including at the authenticated insert/drop intent. Each
block is a movable editor container without live buyer data. Publish the page and
assign it to Shop to activate these blocks on either storefront. Dedicated
blocks take precedence over the combined block. The classic inspector lets
authors set each dedicated New arrivals block's limit (4, 8, or 12) and
optional structural category. The directory is supplied by the admitted
Product owner, with Product Read and the document locale. A missing saved
category is shown explicitly. Applying or clearing the filter edits only the
Fly draft; save and publish before it reaches either storefront. Both
storefronts use the selected category and its descendants, and the catalog link
keeps that filter. The linked category name separately opens the category in
the regular catalog without imposing the newest sort. Clearing returns to all
categories. The combined block still
uses eight unfiltered arrivals.

## Shared symbol review list

The interactive symbol catalog shows affected saved pages after a successful save
and can refresh the list on demand. It fences delayed responses by request and
tenant/session/locale. The standalone SSR workbench exposes the same report via a
read-only GET form, without relying on hydration. Page titles come from the exact
document locale. On the standalone admin host the links open that exact locale's
saved working copy in a separate read-only preview. Pages checks the caller's
source access to that page, then composes its assigned layout and current shared
symbols for that locale. It does not grant access to the template catalog or the
arbitrary template preview, which still require `pages:manage`. It does not
recover an editor session, show another translation,
submit forms or publish. The report covers saved bodies, working copies and current
layout assignments, not historical published artifacts. “Open in Pages” uses
the reported document locale without carrying a draft from another translation.

## Editing translations

“Document translations” opens an existing translation in the same workspace.
The “With unpublished edits” list filter finds pages with a saved draft in any
translation you can review. Its pagination runs against the filtered result, not
just the current list page. It does not include unsaved browser sessions.
A badge marks each locale with saved, unpublished document edits on a
published page. It comes from the existing authorized working-copy read,
not from browser sessions, the selected locale or publication status guesses.
The standalone SSR editor binds the route, browser caches, pending operations,
peer-write notices, server draft, preview, conditional document save and save
receipt to that exact document locale. Changing the interface language or Fly
preview-language controls does not change what receives the save. A missing
translation does not open a fallback document. A revision conflict or an
unverified translation binding presents the owned draft as read-only JSON for
manual recovery. The source revision and review-before-publish rules still apply.

## Site symbol deletion

The Leptos catalog checks both page and template references for the captured
tenant and locale. It offers confirmation only after both reads succeed and
report no references. Dismissed or superseded checks do not alter the dialog.
The Pages server still validates all dependencies at deletion time. Save and
delete send the revision captured when the definition was opened or selected
for deletion. If it changed, the catalog refreshes but does not resubmit the
edit; copy any unsaved changes before opening the latest definition. Creating
a symbol cannot replace an existing ID. Changing account, tenant or locale
clears the symbol form and invalidates earlier responses. A mounted browser
regression for failed reads and scope switches remains open.

## SSR save attempt correlation

The Pages browser dispatcher retains the hash and command sequence emitted by
Fly's persistence effect, checks them before transport, starts a correlated save
attempt and uses that attempt for both success and failure. A stale effect cannot
start a save, and a late failure cannot retire a different attempt.

## SSR operation receipt recovery

Committed receipt replay loads the owner-scoped draft again after observing the
receipt. This prevents a concurrent commit between the initial draft read and
receipt lookup from pairing a committed acknowledgement with pre-commit draft
metadata. Unknown receipts remain read-only and do not resubmit operations.

## Known Limitations / Pending Implementation

- **Starter recovery never replaces an existing row.** Copy the exported JSON
  before leaving. **Recover starter from JSON** in either catalog opens the
  interactive Rust admin. Select a downloaded UTF-8 JSON file, or paste the
  text directly (up to 1 MiB). Selecting a file only fills the review field
  in this tab; a failed read does not replace existing text. **Preview page** sends
  the selected JSON, page number and language to Pages and renders an inert
  copy without external media or any writes. The first page is selected
  initially; after a valid preview, the form shows the total page count.
  Changing JSON, language or page clears the old preview. Only **Create separate starter** writes to the
  catalog. Recovery does not require the
  original starter. Choose the exact locale for shared sections and supply a new key,
  name and category; no original metadata, cover, or layout is carried over.
  There is no automatic browser backup, merge, or in-place reimport.

- **A failed draft save is not retried on its own.** When the save that follows an applied edit is
  rejected, the browser intent still succeeds: the response carries `save_failure` and asks for a
  reload, and the draft stays marked as unsaved. The builder saves again on an explicit save or on
  the next edit that changes the document. An intent that does not change the document (selecting,
  switching panels) does not retry, so after a transient outage the draft stays unsaved until one
  of those happens.
- **Stale-draft recovery is manual and unverified.** A mismatched saved revision no longer
  deletes or rebases the existing session: the route restores it, marks a conflict and exposes
  the entire project as copyable JSON. Copy it before the session expires or is evicted, then open
  the saved page in a private window at an address without `fly_draft` and merge manually. There
  is no automatic merge/import or permanent backup. The new paths and store concurrency have not
  been compiled or integration-tested here; verify all supported stores before release.
- **The shared active-page preview projection is not yet verified.** Both preview entrypoints now
  propagate a missing active page or encoding failure instead of substituting an empty project.
  Compilation and behavioral verification remain pending.
- **A draft that cannot be loaded is reported, not recovered.** A missing, expired or refused
  route draft stops the editor instead of opening a different document under that token. The intent
  endpoint returns `DRAFT_UNAVAILABLE` for a missing token, and draft preview fails closed too.
  If the exact translation has a saved visual document, the alert links to its authorized,
  read-only saved preview in a new tab. This needs no private window, starts no editing
  session, and leaves the original URL, draft and pending operation alone. Do not offer a
  fallback language, or keep backend store diagnostics in the user-facing alert. When the saved-page render
  finds a cached draft, the browser now stops editing and offers a route to restore it; first
  requests use the generation of the SSR-rendered snapshot. Page changes clear the previous
  route token in the same query update without deleting its session. Store outage/eviction
  recovery and browser/server integration still need verification. A request aborted after the
  server committed can lose its response token; simultaneous adapters for one page can also
  replace the single browser storage pointer. This is not durable draft discovery.
- **Server document CAS is not a complete multi-writer guarantee.** Timestamp revision reuse and
  the post-commit response read can associate an editor's project with another writer's revision;
  see `rustok-pages/README.md`. Resolve and test this before relying on stale-draft handling to
  prevent lost writes.
- **The save-failure message ages out.** It stays on screen, and across reloads, until a save
  succeeds, but the browser keeps it for at most 10 minutes; after that only the toolbar's unsaved
  state says that the draft is not stored.
- **The facade save path carries no draft owner, by design.** `PagesBuilderFacade` is built with
  `PagesBuilderSaveSnapshot { owner: None, .. }` (`src/composition.rs`). Attribution belongs to the
  intent endpoint: `dispatch_pages_browser_intent` takes the owner from the verified caller, and
  that is the only path that creates or commits a draft session. The facade's snapshot
  serves the capability and preview calls, which read no session. The editor's route draft is
  loaded separately with an owner built from the current user and the tenant
  (`load_route_draft(..., draft_owner.as_ref())`), so a session that belongs to another caller is
  not restored. Unattributed legacy records are not claimable by authenticated callers: the store
  cannot prove their original owner and fails closed rather than silently adopting the first
  current user. The server-preview route also re-fetches the page and checks its current
  document_readable authorization before loading any supplied draft token, so revocation or an
  ownership change cannot leave a stale preview read path. Do not thread the facade's snapshot
  owner into the store: it would add a second, unverified attribution without changing which
  sessions can be read or committed.

Strict SSR persistence checkpoints the post-command controller before Pages I/O.
An explicit retry uses the prepared controller and the Pages idempotency key
rather than reapplying the original command. Unknown outcomes keep preparation.

If the final revision observation or checkpoint completion fails, the transport
returns an unknown outcome instead of treating the original write as rejected.
The hydrated facade also preserves unknown outcomes for server-function
transport/decoding failures and for failed post-save observations. A save
acknowledgement must identify the requested readable page and its persisted
revision before the surrounding page state is updated. An explicit outer
save classification takes precedence over nested transport error text.

## Editing shared sections visually

In the hydrated Templates & Symbols catalog, open a Site Symbol and choose
**Edit in Fly**. The editor uses a single Fly section with a layer tree, palette,
property and style controls, and an isolated live preview. Nested symbols are
resolved from the same locale and remain references in the edited definition.
Save writes only that symbol through the existing revision-checked catalog
mutation; it neither changes the layout's slot order nor republishes pages.
Use **Return to JSON** to see the last valid document, or Undo in Fly to repair
an invalid edit before saving.

The standalone SSR workbench also offers **Edit shared section text**. Open a
locale and symbol, then choose a plain-text or heading layer. **Preview without
saving** opens the current form text in a sandboxed tab and leaves the form
open; **Save text** writes the change to the catalog. Both use the same Fly
patch and require a verified browser session, a valid CSRF token and the
current revision of the exact-locale symbol. A failed save after these browser
credentials and the edit target have been validated returns the submitted text
in a read-only recovery field. The editor opens the current version in a
separate tab for comparison; it does not retry or overwrite a concurrent
change. The recovery response is not cached, and the draft is not stored
separately. The multiline control preserves spaces and line breaks; the
existing Fly styles still control how whitespace
renders. Nested references and rich-text structures stay unchanged. Adding
blocks and editing styles still uses the hydrated Fly workspace.


## Managing layouts without JavaScript

In the standalone Pages workbench, open **Arrange layout sections**, choose
the document locale, then select a saved layout or **New layout**. Add, remove
and move build a
temporary draft above and below the fixed page-content slot. **Preview
unsaved layout** opens a separate preview. **Save layout** uses the Pages
catalog's revision-checked mutation. A stale revision blocks saving and the
draft remains visible for comparison with the current layout. Existing
published pages do not change automatically. **Create layout** admits only
an unused key in the selected locale; a detected key collision leaves the
chosen sections in the draft. **Save as new layout…**, available in the
standalone and interactive editors, opens the create form with the current
ordered draft, including edits that could not be saved against a stale source
revision. It does not write until the operator supplies a new key and chooses
**Create layout** in the same locale. It copies section references, not symbol
definitions; existing layouts, page assignments and artifacts are not changed.
After an unconfirmed create, **Reload catalog and keep draft** checks the key
without retrying the write or clearing the form. **Delete layout** opens a confirmation showing
the saved key and its exact locale. Cancel returns to the submitted draft.
Confirmed deletion checks the same saved revision, and Pages rejects it if
any page still uses the key, including drafts or pages in other locales.
Deletion neither reassigns pages nor republishes them.

The interactive **Templates & Symbols** catalog also asks for confirmation
before deleting. It shows the exact layout key and document locale, and
submits only the observed revision for that catalog row. Cancel leaves the
catalog and editor unchanged. The owner checks all page assignments, not just
the pages listed in the published-usage report. When the saved revision has
changed or the outcome is uncertain, the catalog reloads without retrying
the deletion or clearing the current editor draft.

**Find published pages** shows whether the retained published composition
matches the same body with today's assigned layout and shared sections.
Rows can match, require review and republication, be blocked by the current
catalog, or lack verifiable source evidence. No draft is read and no page
is automatically published. Next Admin opens the same report from a
published row's layout, using its displayed translation locale.

**Find pages blocking deletion** opens a read-only list in a separate tab
from either layout editor. Unlike **Find published pages**, it includes
current assignments to the exact key in every locale, including drafts and
archived pages. A translation in the selected locale supplies the title and
editor link if available; otherwise the report uses the first available
translation or links by page ID. The report never detaches a page and does
not replace the owner check at deletion.

## Homepages

**Pages → Homepages** scopes an assignment to a real channel, optional delivery
target, enabled site language and available section. Choose **Channel default**
to edit the shared assignment for that channel. Clearing a target override
inherits only its own channel’s default. The searchable picker shows published
pages by title and slug for the selected channel and exact language. Current
and inherited titles remain visible independently of search; an old ineligible
assignment is identified by UUID only when Pages confirms it cannot be chosen.
Saving binds the update to the observed revision, and an unconfirmed result
requires reloading before retry. Read-only targets do not get picker or URL
controls.

The **Web URLs** panel is available only on an actual Web target or channel
defaults with at least one Web target. It shows persisted effective and inherited
paths. Editing requires the backend routing permission; the Shop locale segment
also requires the Shop capability. The prefix policy has three explicit choices:
inherit, show, and hide. Blank Shop fields inherit for the selected locale only.
URL and homepage assignments share the channel revision; either save refreshes
the other view. No URL inputs appear on unsupported delivery targets.
