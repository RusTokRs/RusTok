# RusTok Comments Mobile

Comments-owned Flutter storefront authoring surface.

Mirrors `apps/next-frontend/packages/rustok-comments` (`@rustok/comments-frontend`):
the composer owns the canonical draft, plain-text admission, busy state,
authentication gate, result copy and submission identity. A consuming module
supplies an exact owner-bound async submit callback. The package never accepts
`target_type`, `target_id`, tenant identity, a GraphQL client or a locale
fallback chain.

Blog is the first consumer. Product reviews and later commentable owners reuse
this package and implement only their target-bound backend command.

## Contract

- `CommentComposer` renders only what the consuming surface allows: a guest sees
  the verbatim sign-in notice instead of the form, a signed-in viewer gets the
  editor, hint, `Submit comment` / `Submitting...` action, and the verbatim
  success/empty/submit error copy. The reply banner (`Replying to comment` /
  `Cancel`) is driven by the `replyTo`/`onCancelReply` pair.
- `onSubmit` is called with a `CommentSubmission` carrying the admitted
  `plainTextCommentDocument` document, the typed plain text and a stable
  `commandId`. The composer performs no I/O, so the owner command stays
  module-owned.
- `CommentSubmissionJournal` ports the Next `submission-identity` journal: the
  same (scope, payload) reuses its command id until acknowledged, so a repeated
  tap with the same content never creates a second comment. A full 32-entry
  journal refuses the submission instead of evicting an uncertain write.
- `newCommentCommandId()` is the Dart stand-in for `crypto.randomUUID()`
  (RFC 4122 v4 from `Random.secure()`).
- `plainTextCommentDocument` / `commentDocumentHasContent` port the owner's
  `RichTextDocument::from_plain_text`; the result stays inside the `comment`
  profile the owner command enforces.

## Entry points

- `lib/rustok_comments_mobile.dart` — public exports.
- `lib/src/composer.dart` — `CommentComposer`, `CommentSubmission` and the
  verbatim `Comments.composer-*` copy.
- `lib/src/submission_identity.dart` — plain-text admission, command IDs and the
  submission journal.

## Consumers

- `rustok_blog_mobile` mounts `CommentComposer` in the article thread and passes
  `<post-id>:<parent-or-root>` as the scope plus its `createBlogComment`
  command; it keeps rendering the thread list.

## Out of scope (v1)

Rich-text editing above the `comment` profile, per-comment edit/delete,
reactions and quote content history.

## Documentation

- [Flutter plan](../../../docs/research/flutter.md)
- [Comments frontend contract](../../../apps/next-frontend/packages/rustok-comments/README.md)
