# RusTok Blog Mobile

Module-owned Flutter storefront UI for published Blog posts, public
comments and the comment composer write path. The host provides
`BlogRepository`, effective locale and tenant UUID; GraphQL operations use
the existing Blog owner surfaces.

- `repository.dart`: cursor-paginated public posts, slug detail and public
  comment availability. Missing pagination fields and invalid comments
  states are errors, not empty results. The write path
  (`createBlogComment`) mirrors the Next `CREATE_BLOG_COMMENT_MUTATION`
  minus the rich `content { document html }` payload: bodies go through
  `blogPlainTextDocument` (the owner's `from_plain_text` port), an empty
  body fails before any request, and the caller supplies the submission
  identity from `BlogCommentSubmissionJournal`.
- `BlogCommentSubmissionJournal` ports the Next `submission-identity`
  journal: the same (scope, payload) reuses its command id until
  acknowledged, so a repeated tap with the same content never creates a
  second comment; the journal holds at most 32 entries and a full journal
  fails the submission. `blogNewCommandId()` is the Dart stand-in for
  `crypto.randomUUID()` (RFC 4122 v4 from `Random.secure()`).
- `blogAuthenticatedProvider` is the session gate for the composer; the
  host overrides it with its live storefront session exactly like the
  forum package's gate.
- `screens.dart`: refreshable list/detail, canonical slug redirects and
  comment pagination. A failed list refresh retains loaded posts and
  retries the first page without discarding the current cursor; only a
  successful refresh replaces the snapshot. The article and loaded
  comments remain visible during a comment-page failure; disabled,
  read-only, unavailable and timeout states are handled separately.
- The composer renders only when comments are `AVAILABLE` (the Next
  `canReplyToBlogComments` gate): a guest sees the verbatim
  `Sign in to publish a comment.` notice instead of the form, a signed-in
  viewer gets the `Join the discussion` box with `Comment` field, hint,
  `Submit comment` / `Submitting...` action, and verbatim
  success/empty/submit error copy. `Reply` on a comment selects the
  parent through the `Replying to comment` / `Cancel` banner and scrolls
  to the composer; a successful submit refreshes the thread like the Next
  `router.refresh()`.

Copy is verbatim from the `Comments.composer-*` and `Blog-comments-*`
fluent keys (`apps/next-frontend/messages/en.ftl`).

## Out of scope (v1)

Comment moderation, per-comment edit/delete, the raw GraphQL
`err.message` display (mobile surfaces the owner failure copy), quote
rich-text editing (plain text only through the `comment` profile) and
reactions.

Mounted at `/blog` by `rustok_frontend_mobile`; canonical search links
under `/modules/blog?slug=...` are redirected by the host.
