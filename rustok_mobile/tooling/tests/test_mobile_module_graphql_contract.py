"""Source-backed checks for the module GraphQL surfaces not covered by the cart verifier."""

import re
from pathlib import Path

import pytest

REPO_ROOT = Path(__file__).resolve().parents[3]


def read(path: str) -> str:
    return (REPO_ROOT / path).read_text(encoding="utf-8")


CATALOG = "rustok_mobile/apps/rustok_frontend_mobile/lib/data/storefront_catalog_repository.dart"
CHECKOUT = "rustok_mobile/apps/rustok_frontend_mobile/lib/data/storefront_checkout_repository.dart"
BLOG = "rustok_mobile/packages/rustok_blog_mobile/lib/src/repository.dart"
SEARCH = "rustok_mobile/packages/rustok_search_mobile/lib/src/repository.dart"
ORDER = "rustok_mobile/packages/rustok_order_mobile/lib/src/repository.dart"
AUTH = "rustok_mobile/packages/rustok_auth_mobile/lib/src/repository.dart"
NOTIFICATIONS = "rustok_mobile/packages/rustok_notifications_mobile/lib/src/repository.dart"
PROFILES = "rustok_mobile/packages/rustok_profiles_mobile/lib/src/repository.dart"
PRICING = "rustok_mobile/packages/rustok_pricing_mobile/lib/src/repository.dart"
FORUM = "rustok_mobile/packages/rustok_forum_mobile/lib/src/repository.dart"
PAGES = "rustok_mobile/packages/rustok_pages_mobile/lib/src/repository.dart"
COMMERCE_QUERY = "crates/modules/rustok-commerce/src/graphql/query.rs"
COMMERCE_TYPES = "crates/modules/rustok-commerce/src/graphql/types.rs"
COMMERCE_CHECKOUT = "crates/modules/rustok-commerce/src/graphql/mutations/checkout.rs"
COMMERCE_CART = "crates/modules/rustok-commerce/src/graphql/mutations/cart.rs"
BLOG_QUERY = "crates/modules/rustok-blog/src/graphql/query.rs"
BLOG_MUTATION = "crates/modules/rustok-blog/src/graphql/mutation.rs"
BLOG_TYPES = "crates/modules/rustok-blog/src/graphql/types.rs"
SEARCH_QUERY = "crates/modules/rustok-search/src/graphql/query.rs"
SEARCH_TYPES = "crates/modules/rustok-search/src/graphql/types.rs"
AUTH_QUERY = "crates/modules/rustok-auth/src/graphql/auth_query.rs"
AUTH_MUTATION = "crates/modules/rustok-auth/src/graphql/auth_mutation.rs"
AUTH_TYPES = "crates/modules/rustok-auth/src/graphql/auth_types.rs"
NOTIFICATIONS_GRAPHQL = "crates/modules/rustok-notifications/src/graphql.rs"
PROFILES_QUERY = "crates/modules/rustok-profiles/src/graphql/query.rs"
SOCIAL_GRAPH = "crates/modules/rustok-social-graph/src/graphql.rs"
COMMERCE_PRICING_QUERY = "crates/modules/rustok-commerce/src/graphql/query.rs"
FORUM_QUERY_RUNTIME = "crates/modules/rustok-forum/src/graphql/query_runtime.rs"
FORUM_AUDIENCE_TOPICS = "crates/modules/rustok-forum/src/graphql/storefront_audience_topics.rs"
FORUM_AUDIENCE_TOPIC = "crates/modules/rustok-forum/src/graphql/storefront_audience_topic.rs"
FORUM_MEMBER_CARDS = "crates/modules/rustok-forum/src/graphql/member_card_query.rs"
FORUM_CONTENT_COMMANDS = "crates/modules/rustok-forum/src/graphql/content_commands.rs"
FORUM_READ_STATE = "crates/modules/rustok-forum/src/graphql/storefront_read_state.rs"
PAGES_QUERY = "crates/modules/rustok-pages/src/graphql/query.rs"
PAGES_TYPES = "crates/modules/rustok-pages/src/graphql/types.rs"


@pytest.mark.parametrize(("mobile", "constant", "root", "evidence"), [
    (CATALOG, "storefrontMobileCatalogPageQuery", "storefrontProductCatalog", [("crates/modules/rustok-commerce/src/graphql/product_catalog.rs", "async fn storefront_product_catalog"), ("crates/modules/rustok-commerce/src/graphql/product_catalog.rs", "pub struct StorefrontProductCatalogFilter"), (COMMERCE_TYPES, "pub struct GqlProductList")]),
    (CATALOG, "storefrontMobileProductQuery", "storefrontProduct", [(COMMERCE_QUERY, "async fn storefront_product")]),
    (CHECKOUT, "storefrontMobileCheckoutCartQuery", "storefrontCart", [(COMMERCE_QUERY, "async fn storefront_cart")]),
    (CHECKOUT, "storefrontMobileCheckoutShippingMutation", "updateStorefrontCartContext", [(COMMERCE_CART, "async fn update_storefront_cart_context"), (COMMERCE_TYPES, "pub struct UpdateStorefrontCartContextInput")]),
    (CHECKOUT, "storefrontMobileCheckoutMutation", "completeStorefrontCheckout", [(COMMERCE_CHECKOUT, "async fn complete_storefront_checkout"), (COMMERCE_TYPES, "pub struct CompleteStorefrontCheckoutInput"), (COMMERCE_TYPES, "pub struct GqlCompleteCheckout")]),
    (BLOG, "blogPostsQuery", "publicBlogPosts", [(BLOG_QUERY, "async fn public_blog_posts"), (BLOG_TYPES, "pub struct PublicPostsFilter")]),
    (BLOG, "blogPostQuery", "postBySlug", [(BLOG_QUERY, "async fn post_by_slug"), (BLOG_TYPES, "async fn public_comments")]),
    (BLOG, "blogCreateCommentMutation", "createBlogComment", [(BLOG_MUTATION, "async fn create_blog_comment"), (BLOG_TYPES, "pub struct GqlCreateBlogCommentInput")]),
    (SEARCH, "mobileSearchQuery", "storefrontSearch", [(SEARCH_QUERY, "async fn storefront_search"), (SEARCH_TYPES, "pub struct SearchPreviewInput")]),
    (SEARCH, "mobileSearchSuggestionsQuery", "storefrontSearchSuggestions", [(SEARCH_QUERY, "async fn storefront_search_suggestions"), (SEARCH_TYPES, "pub struct SearchSuggestionsInput")]),
    (SEARCH, "mobileSearchPresetsQuery", "storefrontSearchFilterPresets", [(SEARCH_QUERY, "async fn storefront_search_filter_presets")]),
    (ORDER, "mobileStorefrontOrdersQuery", "storefrontOrders", [(COMMERCE_QUERY, "async fn storefront_orders")]),
    (ORDER, "mobileStorefrontOrderQuery", "storefrontOrder", [(COMMERCE_QUERY, "async fn storefront_order")]),
    (ORDER, "mobileAdminOrdersQuery", "orders", [(COMMERCE_QUERY, "async fn orders"), (COMMERCE_TYPES, "pub struct OrdersFilter")]),
    (ORDER, "mobileAdminOrderQuery", "order", [(COMMERCE_QUERY, "async fn order"), (COMMERCE_TYPES, "pub struct GqlAdminOrderDetail")]),
    (AUTH, "mobileSignInMutation", "signIn", [(AUTH_MUTATION, "async fn sign_in"), (AUTH_TYPES, "pub struct SignInInput"), (AUTH_TYPES, "pub struct AuthPayload")]),
    (AUTH, "mobileCurrentUserQuery", "me", [(AUTH_QUERY, "async fn me")]),
    (AUTH, "mobileLogoutMutation", "logout", [(AUTH_MUTATION, "async fn logout"), (AUTH_TYPES, "pub struct SignOutPayload")]),
    (NOTIFICATIONS, "mobileNotificationUnreadCountQuery", "notificationInboxUnreadCount", [(NOTIFICATIONS_GRAPHQL, "async fn notification_inbox_unread_count")]),
    (NOTIFICATIONS, "mobileNotificationGroupSummariesQuery", "notificationInboxGroupSummaries", [(NOTIFICATIONS_GRAPHQL, "async fn notification_inbox_group_summaries")]),
    (NOTIFICATIONS, "mobileNotificationGroupItemsQuery", "notificationInboxGroupItems", [(NOTIFICATIONS_GRAPHQL, "async fn notification_inbox_group_items")]),
    (NOTIFICATIONS, "mobileNotificationApplyGroupStateMutation", "notificationInboxApplyGroupState", [(NOTIFICATIONS_GRAPHQL, "async fn notification_inbox_apply_group_state")]),
    (NOTIFICATIONS, "mobileNotificationAuthorizeOpenQuery", "notificationInboxAuthorizeOpen", [(NOTIFICATIONS_GRAPHQL, "async fn notification_inbox_authorize_open")]),
    (PROFILES, "mobileProfilesProfileQuery", "profileByHandle", [(PROFILES_QUERY, "async fn profile_by_handle")]),
    (PROFILES, "mobileProfilesViewerQuery", "me", [(AUTH_QUERY, "async fn me")]),
    (PROFILES, "mobileProfilesFollowStateQuery", "followState", [(SOCIAL_GRAPH, "async fn follow_state")]),
    (PROFILES, "mobileProfilesFollowMutation", "followUser", [(SOCIAL_GRAPH, "async fn follow_user")]),
    (PROFILES, "mobileProfilesUnfollowMutation", "unfollowUser", [(SOCIAL_GRAPH, "async fn unfollow_user")]),
    (PRICING, "mobilePricingCatalogQuery", "storefrontPricingCatalog", [(COMMERCE_PRICING_QUERY, "async fn storefront_pricing_catalog")]),
    (PRICING, "mobilePricingCatalogQuery", "storefrontPricingChannels", [(COMMERCE_PRICING_QUERY, "async fn storefront_pricing_channels")]),
    (PRICING, "mobilePricingCatalogQuery", "storefrontActivePriceLists", [(COMMERCE_PRICING_QUERY, "async fn storefront_active_price_lists")]),
    (PRICING, "mobilePricingProductQuery", "storefrontPricingProduct", [(COMMERCE_PRICING_QUERY, "async fn storefront_pricing_product")]),
    (FORUM, "forumCategoriesQuery", "forumStorefrontCategories", [(FORUM_QUERY_RUNTIME, "async fn forum_storefront_categories")]),
    (FORUM, "forumTopicsQuery", "forumStorefrontAudienceTopics", [(FORUM_AUDIENCE_TOPICS, "async fn forum_storefront_audience_topics")]),
    (FORUM, "forumTopicQuery", "forumStorefrontAudienceTopic", [(FORUM_AUDIENCE_TOPIC, "async fn forum_storefront_audience_topic")]),
    (FORUM, "forumRepliesQuery", "forumStorefrontReplies", [(FORUM_QUERY_RUNTIME, "async fn forum_storefront_replies")]),
    (FORUM, "forumMemberCardsQuery", "forumMemberCards", [(FORUM_MEMBER_CARDS, "async fn forum_member_cards")]),
    (FORUM, "forumCreateTopicMutation", "createForumTopicWithQuotes", [(FORUM_CONTENT_COMMANDS, "async fn create_forum_topic_with_quotes"), (FORUM_CONTENT_COMMANDS, "pub struct CreateForumTopicWithQuotesInput")]),
    (FORUM, "forumCreateReplyMutation", "createForumReplyWithQuotes", [(FORUM_CONTENT_COMMANDS, "async fn create_forum_reply_with_quotes"), (FORUM_CONTENT_COMMANDS, "pub struct CreateForumReplyWithQuotesInput")]),
    (FORUM, "forumMarkTopicReadMutation", "markForumStorefrontTopicRead", [(FORUM_READ_STATE, "async fn mark_forum_storefront_topic_read")]),
    (PAGES, "pagesPageQuery", "pageBySlug", [(PAGES_QUERY, "async fn page_by_slug"), (PAGES_TYPES, "pub struct GqlPublishedLanding")]),
])
def test_module_graphql_documents_match_server_resolvers(mobile, constant, root, evidence):
    source = read(mobile)
    document = re.search(rf"const {constant} = r?'''(.*?)'''", source, re.S)
    assert document, constant
    assert re.search(rf"\b{root}\s*(?:\(|\{{)", document.group(1)), root
    for path, marker in evidence:
        assert marker in read(path), (path, marker)


def test_checkout_confirmation_and_product_prices_match_owner_shapes():
    checkout = read(CHECKOUT)
    next_cart = read("apps/next-frontend/packages/rustok-cart/src/api/cart.ts")
    rust_types = read(COMMERCE_TYPES)
    for selection in ("cart { id }", "order { id status }", "paymentCollection { id status }"):
        assert selection in checkout
    for selection in ("cart {", "order {", "paymentCollection {"):
        assert selection in next_cart
    assert "final cartId = _text(cart['id']).trim()" in checkout
    assert "cartId.toLowerCase() != input.cartId.trim().toLowerCase()" in checkout
    assert "final id = _text(order['id']).trim()" in checkout
    assert "final status = _text(order['status']).trim()" in checkout
    assert "pub cart: GqlCart" in rust_types
    assert "pub order: GqlOrder" in rust_types
    assert "pub payment_collection: GqlPaymentCollection" in rust_types
    catalog = read(CATALOG)
    assert "prices { currencyCode amount }" in catalog
    assert "pub prices: Vec<GqlPrice>" in rust_types
    assert "pub currency_code: String" in rust_types
    assert "pub amount: String" in rust_types


def test_search_result_and_seller_normalization_match_next_and_rust():
    router = read("rustok_mobile/apps/rustok_frontend_mobile/lib/routes/storefront_router.dart")
    engine = read("crates/modules/rustok-search/src/engine.rs")
    next_cart = read("apps/next-frontend/packages/rustok-cart/src/core.ts")
    checkout = read("rustok_mobile/packages/rustok_catalog_mobile/lib/src/checkout.dart")
    assert '"/store/products/{}"' in engine
    assert '"/modules/blog"' in engine
    assert "segments.first == 'store' || segments.first == 'modules'" in router
    assert "uri.queryParametersAll['slug']" in router
    assert "pathId.toLowerCase() != knownId.toLowerCase()" in router
    assert "GoRoute(path: '/store/products/:slug', builder: _productPage)" in router
    assert "GoRoute(path: '/:locale/modules/blog'" in router
    assert "sellerId?.trim() || null" in next_cart
    assert "sellerId?.trim().isEmpty == true ? null : sellerId?.trim()" in checkout
    assert "sellerId: group.normalizedSeller" in checkout
