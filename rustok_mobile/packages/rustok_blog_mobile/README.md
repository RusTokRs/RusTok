# RusTok Blog Mobile

Module-owned Flutter storefront UI for published Blog posts, public
comments and the comment composer write path. The host provides
`BlogRepository`, effective locale and tenant UUID; GraphQL operations use
the existing Blog owner surfaces.

- `repository.dart`: cursor-paginated public posts, slug detail and public
  comment availability. Missing pagination fields and invalid comments
  states are errors, not empty results. The write path
  (`createBlogComment`) mirrors the Next `CREATE_BLOG_COMMENT_MUTATION`
  minus the rich `content { document html }` payload: bodies go through the
  Comments-owned `plainTextCommentDocument` (the owner's `from_plain_text`
  port), an empty body fails before any request, and the caller supplies the
  submission identity produced by the comments composer.
- Comment authoring (draft, admission, submission journal, result copy)
  belongs to `rustok_comments_mobile`, exactly like `@rustok/comments-frontend`
  on web. Blog supplies only its target-bound command and renders the thread
  list; it must not re-implement a comment composer.
- `blogAuthenticatedProvider` is the session gate for the composer; the
  host overrides it with its live storefront session exactly like the
  forum package's gate.
- `screens.dart`: refreshable list/detail, canonical slug redirects and
  comment pagination. A failed list refresh retains loaded posts and
  retries the first page without discarding the current cursor; only a
  successful refresh replaces the snapshot. The article and loaded
  comments remain visible during a comment-page failure; disabled,
  read-only, unavailable and timeout states are handled separately.
- The `CommentComposer` mount renders only when comments are `AVAILABLE`
  (the Next `canReplyToBlogComments` gate). The composer is Comments-owned:
  it renders the verbatim sign-in notice for a guest, the `Join the
  discussion` box with `Comment` field, hint, `Submit comment` /
  `Submitting...` action, the success/empty/submit error copy, and the
  `Replying to comment` / `Cancel` banner. Blog passes the session gate, the
  scope (`<post-id>:<parent-or-root>`), the reply target and the target-bound
  `onSubmit` command; a successful submit refreshes the thread like the Next
  `router.refresh()`.

Copy is verbatim from the `Comments.composer-*` and `Blog-comments-*`
fluent keys (`apps/next-frontend/messages/en.ftl`); the composer constants are
declared by `rustok_comments_mobile`.

## Out of scope (v1)

Comment moderation, per-comment edit/delete, the raw GraphQL
`err.message` display (mobile surfaces the owner failure copy), quote
rich-text editing (plain text only through the `comment` profile) and
reactions.

Mounted at `/blog` by `rustok_frontend_mobile`; canonical search links
under `/modules/blog?slug=...` are redirected by the host.
