# @rustok/blog-frontend

Next.js storefront package for RusToK Blog articles, rich editorial reading experiences, threaded comments, author cards, reactions, and taxonomy discovery.

## Features

- **Public layouts:** Grid, small thumbnails, left and right sidebars for the list;
  standard, featured cover, and sidebar articles. Visual variants use the
  `layout` query parameter; canonical content routes and comment authority
  are unchanged. The sidebars read the same unfiltered published Blog feed
  through the existing storefront GraphQL transport.

- **Storefront Slot Registration:** Automatically registers the `blog-latest-posts` widget into the `home:afterHero` slot via `@/modules/registry`.
- **Editorial Post View:** Renders rich text articles via `@rustok/richtext` with reading time estimation (`calculateReadingTime`), table of contents (`BlogTableOfContents`), and reading progress bars (`ReadingProgressBar`).
- **Threaded Commenting:** Full hierarchical comment rendering (`ThreadedCommentsList`) with deep tree traversal, cycle resilience, orphan promotion, and rich text comment composition (`BlogCommentComposer`).
- **Taxonomy & Search:** Full-text post searching (`searchPublishedPosts`) and complete dictionary pagination for categories (`fetchBlogCategories`) and tags (`fetchBlogTags`).
- **SEO & Social Sharing:** Native JSON-LD article structured data generation (`buildArticleJsonLd`) and share button toolbars (`BlogShareButtons`).

Public comment navigation accepts only positive integer page inputs, caps requests and navigation at 10,000, and lets readers return directly to the last existing page after moderation shrinks the thread. Retired-slug redirects retain the normalized comment page.

Full-text search accepts positive integer offsets up to page 100 in both storefronts; Next.js validates the Blog-owned projection instead of silently dropping malformed metadata.
