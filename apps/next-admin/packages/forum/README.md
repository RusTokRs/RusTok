# @rustok/forum-admin

Next.js admin UI package for community forum management, category hierarchies, topic moderation, and reply restructuring.

The host composes the Forum workspaces. Topic move, merge, split, fork, reply-range move and slug rename use the
same-origin GraphQL gateway with the expected session. The gateway supplies
the routing context from the authenticated session. After an acknowledged
command, the workspace reloads the affected Forum data.
Category create and update use the same gateway and expected session. The
category commands send business inputs and the existing category ID for updates.

## Responsibilities

- **Category Hierarchy Management**: Full administrative tree workspace for the complete owner-supported depth (0–16, up to 2048 nodes), with paginated category selectors, reordering, nesting, transactionally saved topic policy toggles, and archival/restoration (`CategoryTreeAdmin`, `CategoryEditorDialog`).
- **Topic & Reply Composition**: Rich-text authoring interfaces for editorial forum topics and discussion replies with draft protection and validation (`ForumTopicEditor`, `ForumReplyEditor`).
- **Topic Lifecycle Moderation**: Pinned status toggles, locking, closing, reopening, deletion, and restoration actions.
- **Advanced Discussion Restructuring**:
  - **Topic Move**: Move a thread to another category while preserving topic and reply identities (`ForumTopicMove`).
  - **Topic Merge**: Merge replies and metadata from a source topic into a target topic (`ForumTopicMerge`).
  - **Branch Fork**: Extract a reply subtree into an independent new topic (`ForumTopicFork`).
  - **Range Move**: Transfer a contiguous range of replies from one topic to another (`ForumTopicReplyRange`).
  - **Topic Split**: Split an existing thread into multiple topic branches (`ForumTopicSplit`).
  - **Slug Rename**: Safely rename topic routing slugs with redirect preservation (`ForumTopicSlugRename`).
- **Fluid Frontend Architecture (FFA)**: Domain validation and command builders isolated in `src/core/` with zero UI framework dependencies.

## Editor frame lifecycle

Topic and reply editors invalidate the prior frame synchronously whenever the
owner replaces a document (locale reload, save reconciliation, reply clear).
A keyed frame remount removes its old document and undo history; queued callbacks
from the old epoch cannot change the replacement. Topic updates retain newer
richtext input already delivered during the save. Reply success clears only the
submitted document. Unmount fences obsolete async completions. These are UI
lifecycle checks, not transport authorization or a guarantee of delivery of
frame messages that were still in flight at submit time.

## Known Limitations / Pending Implementation

The cross-domain reports/cases queue is owned by `rustok-moderation`; this package intentionally does not duplicate that workflow. The moderation owner currently lists broader module-owned admin UI as pending.

Topic editing separates the active content locale from a candidate locale. Switching reloads the requested translation only after a clean-draft check; fallback text and tag labels are never writable as the requested translation. Unchanged tag attachments are omitted from ordinary updates. A late rich-text frame update blocks a locale switch. Topic saves now carry the loaded exact localized source revision, without numeric conversion; conflicts preserve the draft. The topic editor lists saved reference metadata and allows selecting individual references for removal on save or undoing the selection before save. A selection blocks locale switching; untouched references stay owner-preserved. Saved reference previews load the exact historical title and plain text through the authenticated owner GraphQL query on each open, discard state on close, session/source changes, pending removal, writes or window blur, and reject mismatched responses. New quote composition, reply-editor revision fencing/removal, live revocation of already-open previews, localization of the new controls, category locale-switch parity, reply locale draft protection and mounted browser verification remain pending.
