# rustok-channel-admin

> **For contributors and AI agents — choose the relevant guide before modifying this package:**
> [Architecture](../../../../docs/UI/module-package-architecture.md) |
> [Implementation](../../../../docs/UI/module-package-implementation.md) |
> [Verification](../../../../docs/UI/module-package-verification.md)

Leptos admin UI package for the `rustok-channel` module.

## Responsibilities

- Exposes the channel admin root view used by `apps/admin`.
- Stays module-owned: channel-specific admin UI does not live in `apps/admin`.
- Participates in the manifest-driven UI composition path through `rustok-module.toml`.
- Owns the experimental channel-management operator flow: bootstrap, create channel, rename, activate/deactivate and a confirmed delete, attach targets, bind modules, bind OAuth apps.
- Ships package-owned `admin/locales/en.ftl` and `admin/locales/ru.ftl` bundles declared through `[provides.admin_ui.i18n]`.
- Renders only `rustok-ui-leptos` components (`Button`, `Input`, `Select`, `Checkbox`, `Alert`) — **zero** raw `<button>`/`<input>`/`<select>` in this package, which is what `verify-ui-ds-adoption` measures. A new raw control fails the ratchet instead of quietly re-introducing a third visual language.

## Entry Points

- `ChannelAdmin` — root admin page component for the module.
- `rustok-module.toml [provides.admin_ui]` advertises `leptos_crate`, `route_segment`, and `nav_label` for host composition.

## Interactions

- Consumed by `apps/admin` via manifest-driven `build.rs` code generation.
- Mounted by the Leptos admin host under `/modules/channels` through the generic module page route.
- Uses native Leptos `#[server]` functions through `HostRuntimeContext` for bootstrap, channel lifecycle (create/update/set-active/delete/default), target CRUD, OAuth app bindings, and policy-set/rule lifecycle operations (create/activate/update/reorder/delete).
- Has exactly **one** transport per build (`transport::dispatch`): server-side render and hydration call the server functions in-process, a browser build calls `/api/channels/*` on the origin that served the bundle. There is no cross-transport retry, so a rejected mutation is never replayed and no API base URL or loopback default exists.
- Shows the lifecycle transition from `core::channel_lifecycle_toggle`: the adapter binds the derived command and operator copy, it does not re-derive activation state.
- Owns no lifecycle write semantics. Rename goes through `core::channel_rename_command` (trim + blank-name rejection + the `UpdateChannelPayload` it becomes + its feedback copy) and delete reports `core::CHANNEL_DELETE_FEEDBACK`; the adapter keeps only view state (which form is open, busy flag) and calls the transport.
- Resolves the bootstrap with a Leptos `Resource` so SSR can render the loaded view. CSR and hydration keep the browser HTTP future on its originating JS thread via a WASM-only checked wrapper. The result carries a credential-free ready Auth generation and tenant; it is not rendered across an Auth/tenant transition, and an unready Auth scope does not fetch. Channel-create drafts and receipts are fenced by the observed Auth generation and tenant. The token is never serialized as part of the resource result.
- Success and error feedback is visible on all three workspaces, including Targets and Apps. Card commands check their local busy state at callback entry, not only on disabled controls. Policy-set creation snapshots its payload before spawning the async operation. All card and create commands now share the mounted workspace admission gate. The gate captures the exact ready catalog observation; it checks that observation before dispatch and before publishing a receipt. After success or failure it invalidates the catalog before releasing the gate, so an ambiguous transport response cannot trigger a blind replay from a stale snapshot. A remounted card cannot publish its predecessor's response; reconciliation still runs in the original authenticated tenant when the root survives. Catalog admission is memoized for all controls, and a failed catalog reload offers an explicit read-only retry without replaying a command. Source regressions are unrun; mounted browser verification remains open.
- Catalog and policy set cards have independent, server-backed 20-row pages in
  both transport profiles. Existing URL-selected records stay visible when off-page,
  and a stale page number is clamped after deletion. The Policy Workbench uses the
  lightweight channel selector, not the current page of channel cards.
- Switch the host language before creating or editing a localized name. Saving
  a channel or policy-set name writes only the current locale. A displayed
  fallback does not overwrite translations in any other language.
- For a migrated record, open the name editor to review its previous label,
  marked as language unknown. Switch the admin language to the intended locale,
  choose **Use as draft**, then save manually. Copying neither writes a
  translation nor modifies the preserved source text.
- Policy locale edits keep the exact observed catalog value, including invalid
  stored spellings, so the owner can distinguish stale edits from valid repairs.
- The target creation form suggests Primary only for a channel's first
  target. Additional targets default to non-primary; an operator can explicitly
  promote one. Editing preserves the selected target's stored flag.
  Both transports send the exact observed target and primary identity. The
  owner rejects stale target edits and primary promotions under its existing
  transaction fence; non-primary edits do not require an unchanged primary.
- Binding creation offers only unbound module/app identities from the loaded
  catalog. Editing is a separate explicit selection, preserving the existing
  key even if its descriptor is absent. The form rejects empty or stale local
  selections before dispatch. Both admin transports also submit an explicit
  missing/existing precondition; the owner compares the observed ID and state
  before mutating. An out-of-date form must reload rather than overwrite a
  newer binding. Legacy API callers retain the optional upsert contract.
- Removal of a target, module binding or OAuth binding submits the observed
  row state in both transports. The REST command is a required-body POST to
  the resource's `/remove` action; no unconditional DELETE fallback is used.
- Must keep API assumptions aligned with the `rustok-channel` module and server wiring.
- Reads the effective UI locale from `UiRouteContext.locale`; package-local translations must stay aligned with the host locale contract.

## Documentation

- See [CRATE_API.md](CRATE_API.md) for full contract specification.
- See [platform docs](../../../../docs/index.md).

### Module availability retirement

Channel administration connects frontend targets and OAuth applications.
Module activation belongs to Module Manager; tenant-local admission belongs
to Tenant. This admin no longer creates, edits or removes module bindings.
The old REST mutation routes answer 410; old native mutation routes are
unregistered. Bootstrap and detail responses have no module availability
fields. The migration preserves neutral historical rows in a read-only archive
and refuses unresolved legacy denials or settings.

The landing Channels workspace uses the shared DataGrid with one row per
Channel (name, slug, delivery targets, languages, default, status, edit). The
Languages cell exposes a compact revision-checked multi-select disclosure; the
existing URL-selected detail card handles lifecycle, bindings and targets.
The publication language editor allows operators to inherit
Tenant languages or choose enabled canonical locales and the Channel default.
Native and REST adapters invoke the selected owner command. Tenant-wide
authoring remains separate.
