import { registerStorefrontModule } from "@/modules/registry";
import { BlogSection } from "./components/blog-section";

export type {
  BlogCommentDetail,
  BlogPostAuthorProfile,
  BlogPostDetail,
  BlogPostListResponse,
  BlogPostSummary,
  BlogRssPost,
  BlogPreviewPostDetail,
  BlogPublicComment,
  BlogCategorySummary,
  BlogCategoryDirectoryEntry,
} from "./api/posts";
export {
  createBlogComment,
  fetchPublishedPost,
  fetchPublishedPosts,
  fetchPostByPreviewToken,
  searchPublishedPosts,
  fetchBlogCategories,
  fetchBlogCategoryDirectory,
  fetchBlogEditorialFeed,
  fetchBlogRssPosts,
  fetchBlogTags,
  fetchBlogTagDirectory,
} from "./api/posts";
export { BlogSection } from "./components/blog-section";
export { BlogListingView, type BlogListingViewProps } from "./components/blog-listing";
export { BlogEditorialArchive, BlogEditorialRss, BlogEditorialSearch, BlogEditorialSection, BlogEditorialTags } from "./components/editorial-sections";
export { BlogPostDetailView, type BlogPostDetailViewProps } from "./components/blog-detail";
export { PostCard } from "./components/post-card";
export { BlogCommentComposer } from "./components/blog-comment-composer";
export { ThreadedCommentsList } from "./components/threaded-comments";
export { BlogCommentsSection } from "./components/blog-comments-section";
export { ReactionBar } from "./components/reaction-bar";
export { BlogTableOfContents, TableOfContents } from "./components/blog-toc";
export { AuthorMiniBadge } from "./components/author-mini-badge";
export { AuthorBioCard } from "./components/author-card";
export { CommentsPagination } from "./components/comments-pagination";
export { parseCommentsPage } from "./utils/comments-pagination";
export { parseSearchPage } from "./utils/search";
export { BlogPagination } from "./components/blog-pagination";
export { BlogShareButtons } from "./components/blog-share-buttons";
export { ReadingProgressBar } from "./components/reading-progress-bar";
export { BlogDraftPreview } from "./components/draft-preview";
export { calculateReadingTime, formatReadingTime } from "./utils/reading-time";
export { buildArticleJsonLd, serializeJsonLd } from "./utils/seo-json-ld";

registerStorefrontModule({
  id: "blog-latest-posts",
  moduleSlug: "blog",
  slot: "home:afterHero",
  order: 20,
  render: ({ tenantId, tenantSlug, locale, searchParams, sectionIndexHrefs }) => (
    <BlogSection
      tenantId={tenantId}
      tenantSlug={tenantSlug}
      locale={locale}
      indexHref={sectionIndexHrefs?.blog}
      selectedSlug={typeof searchParams.slug === 'string' ? searchParams.slug : null}
    />
  ),
});

export { blogFeedHref } from "./utils/feed";
export { blogArchiveHref, blogLayoutHref, parseBlogListingLayout, parseBlogArticleLayout, type BlogListingLayout } from "./utils/layout";
