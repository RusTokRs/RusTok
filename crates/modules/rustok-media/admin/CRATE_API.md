# rustok-media-admin / CRATE_API

## Platform Capability Bindings
- Implements Leptos FFA UI components for media library administration, file uploads, and asset details.
- Integrates with `rustok-ui-core`, `rustok-ui-transport`, `rustok-ui-i18n`, and `rustok-graphql`.

## Domain Collaborations
- Collaborates with `rustok-media` and `rustok-storage` for asset metadata, storage runtimes, and file transformations.
- Collaborates with `apps/admin` as a registered admin module package.

## Public surface
- `pub use model::{MediaImagePreview, MediaListItem, MediaListPayload}`
- `pub use transport::{MediaTransportError, fetch_media_image_preview, fetch_media_library, upload_media}`
- `pub use ui::{image_picker::MediaImagePicker, leptos::MediaAdmin}`
- `MediaImagePicker(on_pick: Callback<String>, disabled: Signal<bool>)` browses selectable images through the Media owner with server-side filename search and pagination. It returns only an asset UUID, never writes a consumer relation, and respects the current authenticated scope and disabled state.

- `fetch_media_image_preview(media_id, expected_tenant_id, token, tenant_slug)` reuses the selected Media admin detail transport and its Read permission. It returns only an exact asset and tenant match with a selectable owner-delivered image URL and filename; it does not list assets or write a relation.

## Minimum Contract Set

### Input DTOs/Commands
- Media upload request parameters (multipart file, MIME type, folder/collection tags).
- Media library query filters and pagination limits (`MediaListPayload`).

### Domain Invariants
- FFA boundary separation: `core/` contains no UI framework types.
- Native server functions consume host-provided `HostRuntimeContext` and `StorageRuntime`.
- Fallback preservation: GraphQL fallback for queries and REST for uploads.

### Events / Outbox Side Effects
- Uploads and deletions trigger media outbox lifecycle events via `rustok-media`.

### Errors / Failure Codes
- Network, validation, and storage errors are typed through `MediaTransportError`.
