data-table-move-column = Move column “{ $column }” by dragging or using the left and right arrow keys
data-table-reset-column-order = Reset column order
data-table-reset-layout = Reset table layout
data-table-empty = No results.
data-table-rows-per-page = Rows per page
data-table-page-of = Page { $page } of { $pages }
data-table-previous-page = Go to previous page
data-table-next-page = Go to next page
data-table-toggle-columns = Toggle columns
data-table-pagination = Pagination
# plural-exempt: this is a row index range and total.
data-table-range = Showing { $from }–{ $to } of { $total }
data-table-page-number = Page { $page }
data-table-page-jump-label = Page number
data-table-page-jump = Go
# plural-exempt: $pages is the maximum page number.
data-table-page-jump-error = Enter a page number from 1 to { $pages }.
data-table-resize-column = Resize column “{ $column }”
data-table-select-page = Select rows on this page
data-table-select-filtered =
    { $total ->
        [one] Select the matching row
       *[other] Select all { $total } matching rows
    }
data-table-clear-selection = Clear selection
data-table-export-csv = Export results as CSV
data-table-export-selection-csv = Export selected rows as CSV
data-table-pagination-mode = Navigation mode
data-table-paged-mode = Pages
data-table-infinite-mode = Infinite scrolling
data-table-load-previous = Load previous rows
data-table-load-more = Load more
data-table-bulk-error = The table action did not complete. Try again.
data-table-select-row = Select row
data-table-selected-rows =
    { $total ->
        [one] One row selected
       *[other] { $total } rows selected
    }

Storefront-eyebrow = RusToK Next.js
Storefront-title = Storefront skeleton that is easy to customize
Storefront-subtitle = Libraries and templates are ready — add pages, components, and integrations faster than a blank starter.
Storefront-primaryCta = Browse catalog
Storefront-secondaryCta = About the storefront
Storefront-sectionNavigation = Storefront sections
Storefront-features =
    .item0 = SSR + SEO out of the box
    .item1 = Fast access to GraphQL API
    .item2 = Composable storefronts for any segment

Storefront-cards-launchTitle = Fast launch
Storefront-cards-launchDescription = Next.js + Tailwind + SEO
Storefront-cards-flexTitle = Flexible storefronts
Storefront-cards-flexDescription = Catalogs, banners, promos
Storefront-cards-stackTitle = Included stack
Storefront-chips =
    .item0 = React Query
    .item1 = Zod
    .item2 = Next SEO
    .item3 = Lucide
    .item4 = Tailwind

Storefront-alertTitle = Localization
Storefront-alertDescription = The interface uses Project Fluent and ships in English, Russian, and French.
Blog-latest-title = Latest from the Blog
Blog-latest-subtitle = Recent posts and updates
Blog-comments-title = Comments & Discussion
Blog-comments-empty = No comments yet. Be the first to share your thoughts!
Blog-comments-emptyPage = There are no comments on this page. Go back to an earlier page to continue reading.
Blog-comments-unavailable = Comments are temporarily unavailable. The article is still readable.
Blog-comments-timeout = Comments request timed out. The article is still available.
Blog-comments-unavailableCached = Comments are temporarily unavailable. A saved snapshot exists, but it is hidden until its freshness can be verified. The article is still readable.
Blog-comments-timeoutCached = Comments request timed out. A saved snapshot exists, but it is hidden until its freshness can be verified. The article is still readable.
Comments-composer-title = Join the discussion
Comments-composer-editorLabel = Comment
Comments-composer-hint = Write a useful, respectful comment.
Comments-composer-submit = Submit comment
Comments-composer-submitting = Submitting...
Comments-composer-success = Your comment was submitted for moderation.
Comments-composer-signInRequired = Sign in to publish a comment.
Comments-composer-emptyError = Enter a comment before publishing.
Comments-composer-submitError = The comment could not be submitted.
richText-bold = Bold
richText-italic = Italic
richText-strike = Strikethrough
richText-code = Inline code
richText-heading = Heading
richText-bullet_list = Bulleted list
richText-ordered_list = Numbered list
richText-blockquote = Block quote
richText-code_block = Code block
richText-horizontal_rule = Horizontal rule
richText-link = Link
richText-link_url = Link URL
richText-apply_link = Apply link
richText-remove_link = Remove link
richText-clear_formatting = Clear formatting
richText-undo = Undo
richText-redo = Redo
richText-editor = Rich text editor

Catalog-title = Product Catalog
Catalog-shopTitle = Shop
Catalog-shopLanguages = Shop languages
Catalog-shopBrowseCategories = Shop by category
Catalog-shopOpenCategory = Category: { $category }
Catalog-shopCategoriesUnavailable = Categories are temporarily unavailable.
Catalog-shopEmpty = No products have been published for this shop yet.
Catalog-shopPublicationUnavailable = The published Shop page could not be loaded.
Catalog-shopRetry = Try again
Catalog-subtitle = Explore our collection of products, variants, and curated bundles
Catalog-viewAll = View all products
Catalog-searchPlaceholder = Search products in catalog...
Catalog-searchSubmit = Search catalog
Catalog-appliedSearchLabel = Search:
Catalog-clearSearch = Clear search
Catalog-appliedFilters = Active filters
Catalog-facetShowMore = Show more options
Catalog-facetShowFewer = Show fewer options
Catalog-filterDisclosure = Show filters
Catalog-activeTagFilter = Tag filter
Catalog-activeBrandFilter = Brand filter
Catalog-removeBrandFilter = Remove brand filter
Catalog-priceRangeTitle = Price
Catalog-priceRangeCurrency = Currency (ISO code)
Catalog-priceRangeMin = Minimum price
Catalog-priceRangeMax = Maximum price
Catalog-priceRangeApply = Apply price range
Catalog-priceRangeClear = Clear price range
Catalog-appliedPriceBetween = Price: { $min }–{ $max } { $currency }
Catalog-appliedPriceFrom = Price: from { $min } { $currency }
Catalog-appliedPriceThrough = Price: up to { $max } { $currency }
Catalog-removeAppliedPrice = Remove price filter: { $price }
Catalog-priceRangeInvalid = Enter a currency and at least one valid price. Minimum must not exceed maximum.
Catalog-priceRangeUnavailable = Price filtering is unavailable for this catalog.
Catalog-brandDirectoryTitle = Brands
Catalog-brandDirectorySearch = Find brands
Catalog-brandDirectoryEmpty = No matching brands.
Catalog-brandDirectoryMore = More brands are available. Narrow your search to see them.
Catalog-removeTagFilter = Remove tag filter
Catalog-removeAppliedFilter = Remove filter: { $attribute }: { $value }
Catalog-allCategories = All Categories
Catalog-categoryNavigation = Category navigation
Catalog-childCategories = Subcategories
Catalog-siblingCategories = Other categories in this section
Catalog-sortBy = Sort by
Catalog-sortNewest = Publication date: newest first
Catalog-sortOldest = Publication date: oldest first
Catalog-sortCreated = Creation date: newest first
Catalog-sortCreatedOldest = Creation date: oldest first
Catalog-viewMode = Catalog view
Catalog-viewGrid = Grid
Catalog-viewList = List
Catalog-empty = No products found matching your criteria.
Catalog-unavailable = The catalog is temporarily unavailable. Try again later.
Catalog-filtersUnavailable = Some catalog filters or their counts are temporarily unavailable.
Catalog-attributeFiltersLabel = Advanced attribute filters
Catalog-attributeFiltersHelp = Use attribute codes and values, for example: color=red;weight=12.5.
Catalog-applyAttributeFilters = Apply attribute filters
Catalog-resetFilters = Reset filters
Catalog-recoverEmptyResults = Reset search and filters
Catalog-inStock = In Stock
Catalog-outOfStock = Out of Stock
Catalog-bundleBadge = Bundle
Catalog-saleBadge = Sale
Catalog-fromPrice = from
Catalog-recentlyPublished = Recently published products
Catalog-emptyPage = No products on this page.
Catalog-firstPage = Back to the first page
Catalog-pageNavigation = Catalog pages
Catalog-pageSize = Products per page
Catalog-pageSizeOption = { $size } products per page
Catalog-resultsRegion = Catalog results
Catalog-pageNumber = Page { $page }
Catalog-previousPage = Previous page
Catalog-nextPage = Next page
Catalog-pageStatus = { $total ->
    [one] Showing { $first }–{ $last } of { $total } product
   *[other] Showing { $first }–{ $last } of { $total } products
}
PageBuilder-buyerHandoffError = This purchase link is incomplete or invalid. Please contact the store or open the product page.
PageBuilder-catalogHandoffError = This catalog link contains invalid filters.
PageBuilder-productHandoffError = This product link contains an invalid product or variant identifier.
PageBuilder-cartUnavailable = The shopping cart is not available on this storefront.
Product-addToCart = Add to Cart
Product-addedToCart = Added to cart!
Product-selectVariant = Select variant
Product-quantity = Quantity
Product-quantityDecrease = Decrease quantity
Product-quantityIncrease = Increase quantity
Product-sku = SKU
Product-vendor = Brand / Vendor
Product-description = Product Description
Product-details = Details & Specifications
Product-shipping = Delivery & Returns
Product-bundleIncludes = Items included in this bundle
Product-backToCatalog = Back to catalog
Product-breadcrumbHome = Home
Product-breadcrumbCatalog = Catalog
Product-breadcrumbLabel = Product breadcrumbs
Product-galleryTitle = Product photos
Product-relatedProducts = Related products
Product-sameBrandProducts = Same brand
Product-primaryBrandLabel = Brand:
Product-primaryCategoryLabel = Category:
Product-tagsLabel = Tags:
Product-productAccessories = Accessories
Product-shareCopy = Copy product link
Product-shareCopied = Product link copied.
Product-shareLabel = Product link
Product-shareManual = Automatic copying is unavailable. Copy the link below.
Product-shareUnavailable = Could not prepare the product link.
Product-galleryImage = Image { $number }
Product-galleryClose = Close product photos
Product-galleryZoom = 2× zoom
Product-galleryZoomViewport = Enlarged photo, scroll to pan
Product-galleryEnlarge = Enlarge product photo
# plural-exempt: gallery position indicator, not a count noun.
Product-galleryPosition = Photo { $number } of { $total }
Product-galleryOpenImage = Open full-size image in a new tab
Product-galleryPrevious = Previous image
Product-galleryNext = Next image
Product-galleryEmpty = No product photo
Product-pageSections = On this product page
Product-purchaseTitle = Product options and purchase
Product-untitled = Untitled product
Product-bundleBadge = Bundle

Cart-title = Shopping Cart
Cart-empty = Your cart is empty
Cart-emptySubtitle = Explore our catalog to find products and curated bundles
Cart-browseCatalog = Browse Catalog
Cart-subtotal = Subtotal
Cart-discount = Discount
Cart-shipping = Shipping
Cart-calculatedAtCheckout = Calculated at checkout
Cart-total = Total
Cart-proceedToCheckout = Proceed to Checkout
Cart-continueShopping = Continue Shopping
Cart-itemsCount =
    { $count ->
        [one] 1 item in order
       *[other] { $count } items in order
    }
Cart-currentlyEmpty = Currently empty
Cart-loading = Loading cart...
Cart-stateUnknown = Cart status unknown
Cart-disabledError = The shopping cart is not available on this storefront.
Cart-restoreError = The saved cart could not be read. Its contents are not known.
Cart-authError = The browser session is unavailable or belongs to another tenant.
Cart-unconfirmedError = The last cart operation could not be confirmed and may still finish. Inspection is only a snapshot; it does not cancel the operation.
Cart-inspect = Inspect and refresh cart
Cart-forgetReference = Forget local cart reference
Cart-forgetWarning = Forgetting only clears local state; it does not undo or cancel an operation.
Cart-remove = Remove
Cart-unitPrice = Price per unit
Cart-open = Open shopping cart
Cart-close = Close cart
Cart-quantity = Quantity
Cart-decrease = Decrease quantity
Cart-increase = Increase quantity
Cart-noReference = No cart is selected yet.

Checkout-title = Checkout
Checkout-receiptTitle = Order created
Checkout-receiptOrderId = Order number
Checkout-receiptOrderStatus = Order status
Checkout-receiptTotal = Order total
Checkout-receiptPaymentStatus = Payment status
Checkout-receiptPaymentPending = Awaiting payment
Checkout-receiptPaymentAuthorized = Payment authorized, not captured
Checkout-receiptPaymentCaptured = Payment marked as captured
Checkout-receiptPaymentCancelled = Payment cancelled
Checkout-receiptPaymentUnknown = Payment status not confirmed
Checkout-receiptTrack = View order
Checkout-receiptHome = Back to home
Checkout-subtitle = Enter your contact and delivery details to place the order.
Checkout-contactSection = Contact Information
Checkout-fullName = Full Name
Checkout-email = Email Address
Checkout-phone = Phone Number
Checkout-shippingSection = Delivery Address
Checkout-country = Country
Checkout-city = City
Checkout-address = Street Address & Apartment
Checkout-postalCode = Postal / ZIP Code
Checkout-notes = Order Notes
Checkout-shippingMethod = Delivery Method
Checkout-deliveryCountryCode = Delivery country (2-letter code)
Checkout-deliveryCountryApply = Update delivery
Checkout-deliveryCountryApplyHint = For example, US. Apply the country change before choosing delivery options.
Checkout-deliveryCountryUnconfirmed = The new delivery country has not been confirmed. Check the updated cart before trying again.
Checkout-deliveryGroupsUnavailable = Delivery groups could not be confirmed. Refresh checkout before choosing delivery.
Checkout-deliverySelectionExpired = The previous delivery option is no longer available. Choose another one.
Checkout-deliveryNoOptions = No delivery options are available for this group.
Checkout-free = Free
Checkout-paymentSection = Payment
Checkout-paymentStatusNote = This page does not ask for payment details. After you place the order, checkout shows the status reported by the store.
Checkout-orderSummary = Order Summary
Checkout-subtotal = Subtotal
Checkout-discount = Discount
Checkout-shipping = Shipping
Checkout-total = Total Amount
Checkout-placeOrder = Place Order
Checkout-processing = Processing Order...
Checkout-secure = Secure 256-bit SSL
Checkout-backToCatalog = Continue Shopping
Checkout-backToHome = Back to Home
Checkout-cartReferenceMismatch = This checkout link does not match your current cart. Open your cart and proceed again.
Checkout-emptyCart = Your cart is empty
Checkout-emptyCartSubtitle = Add products or bundles to your cart before proceeding to checkout
Checkout-successTitle = Thank You for Your Order!
Checkout-successBadge = Order Placed Successfully
Checkout-orderDetails = Order Details
Checkout-orderId = Order ID
Checkout-orderStatus = Status
Checkout-orderCustomer = Customer
Checkout-orderDestination = Shipping Destination
Checkout-orderTotal = Total Amount

Order-title = Order #{ $id }
Order-backToCatalog = Back to Catalog
Order-printReceipt = Print Receipt
Order-tracking = Tracking Number:
Order-copied = Copied!
Order-copy = Copy
Order-progressTitle = Order Progress Tracking
Order-itemsTitle = Ordered Items
Order-itemsCount =
    { $count ->
        [one] 1 item
       *[other] { $count } items
    }
Order-sku = SKU
Order-deliveryAddress = Delivery Address
Order-fulfillment = Fulfillment & Courier
Order-carrier = Carrier
Order-estimatedArrival = Estimated Arrival
Order-estimatedDays = 1–3 business days
Order-financialSummary = Payment Summary
Order-subtotal = Subtotal
Order-discount = Discount
Order-shipping = Shipping
Order-free = Free
Order-tax = Tax
Order-total = Total Amount
Order-paymentMethod = Payment Method
Order-paymentStatus = Payment Status
Order-paid = Paid
Order-pending = Pending
Order-supportHint = Have questions about your order? Support is available 24/7.
Order-guaranteeQuality = Authenticity and Quality Guarantee
Order-guaranteeReturn = 14-day hassle-free return policy
Order-notFoundTitle = Order Not Found
Order-notFoundSubtitle = Order with ID { $id } was not found or requires account authorization.
Order-browseCatalog = Browse Catalog
Order-statusPlaced = Order Placed
Order-statusPlacedDesc = Order received
Order-statusPaid = Payment Confirmed
Order-statusPaidDesc = Payment processed
Order-statusProcessing = Processing
Order-statusProcessingDesc = Packing items at warehouse
Order-statusShipped = In Transit
Order-statusShippedDesc = Handed to courier service
Order-statusDelivered = Delivered
Order-statusDeliveredDesc = Successfully delivered
Order-statusCancelled = Cancelled

Account-title = Customer Portal
Account-ordersTitle = Order History
Account-ordersSubtitle = Track active shipments, verify delivery status, and review past orders
Account-searchPlaceholder = Search orders or items...
Account-tabAll = All Orders
Account-tabActive = In Progress
Account-tabDelivered = Delivered
Account-tabCancelled = Cancelled
Account-tabLookup = Lookup by ID
Account-lookupTitle = Track Order by ID
Account-lookupSubtitle = Enter your order ID or UUID received in your confirmation email to open live tracking.
Account-lookupPlaceholder = e.g. a1b2c3d4-e5f6-7890-...
Account-lookupSubmit = Open Tracking Page
Account-lookupEmptyError = Please enter an order ID
Account-emptyOrders = No Orders Found
Account-emptyOrdersDesc = You haven't placed any orders yet. Browse our catalog to place your first order!
Account-emptySearch = No orders match your search criteria. Try a different keyword.
Account-trackOrder = Track Order

Forum-allTopics = All Topics
Forum-allTopicsHint = View discussions across all categories
Forum-backToDiscussions = Back to Discussions
Forum-browse = Browse
Forum-cancel = Cancel
Forum-categories = Categories
Forum-clearFilters = Clear filters
Forum-tagFilter = Filtered by tag
Forum-clearTag = Clear tag
Forum-clearSearch = Clear search
Forum-clear = Clear
Forum-close = Close
Forum-communityMap = Community map
Forum-copiedLink = Copied link!
Forum-createTopic = Create Topic
Forum-discussions = Discussions
Forum-draftRestoredForCategory = A saved draft for this category was restored. Your previous edits remain in the previous category.
Forum-draftSavedLocally = Draft saved locally
Forum-draftSaveFailed = This draft could not be saved on this device. Keep the editor open or copy your text.
Forum-draftSaving = Saving draft…
Forum-draftTitle = Draft: { $title }
Forum-errorDraftStorage = Could not save or restore this draft safely. The current editor has not been replaced; check your browser’s local storage.
Forum-draftCleanupFailed = Your message was posted, but its saved draft could not be deleted. Retry draft cleanup before reloading the page.
Forum-errorEmptyMessage = Please enter your message before posting.
Forum-errorGeneric = An error occurred while posting.
Forum-errorLoad = The forum could not be loaded right now.
Forum-errorMarkRead = Your read state could not be updated.
Forum-errorMissingCategory = Please select a category.
Forum-errorMissingTitle = Please provide a topic title.
Forum-errorReplyFailed = Failed to create reply.
Forum-errorTopicFailed = Failed to create topic.
Forum-expand = Expand
Forum-filterPlaceholder = Filter categories or subcategories…
Forum-forumIndex = Forum
Forum-fresh = New
Forum-grid = Grid
Forum-joinTheConversation = Join the conversation
Forum-joinTheConversationHint = Highlight text above to quote directly, or click reply below.
Forum-jumpToBeginning = Jump to beginning
Forum-morePostsToEnd = More posts remain. Use “Jump to end” again to continue loading the thread.
Forum-postNumber = Post number
Forum-jumpToPost = Go to post
Forum-continueToPost = Continue to post
Forum-postUnavailable = That post number is not in this thread.
Forum-jumpToEnd = Jump to end
Forum-latest = Latest
Forum-latestDiscussions = Latest discussions
Forum-linkedPostUnavailable = The linked reply is unavailable.
Forum-continueToLinkedPost = Continue to linked reply
Forum-replyPermalink = Link to reply
Forum-livePreview = Live preview of your post:
Forum-loading = Loading…
Forum-locked = Locked
Forum-markRead = Mark read
Forum-markingRead = Marking read…
Forum-minimize = Minimize
Forum-newReply = Reply
Forum-newTopic = New Topic
Forum-noMatchingCategories = No matching categories found
Forum-noMatchingCategoriesHint = Try searching with a different term or clear the filter.
Forum-noMatchingDiscussions = No matching discussions found
Forum-noMatchingDiscussionsHint = No topics match your current filter tab or search keyword.
Forum-noRepliesYet = No replies yet. Be the first to join the conversation!
Forum-noSectionDescription = No description provided for this section.
Forum-nothingToPreview = Nothing to preview yet.
Forum-noTopicsYet = No topics yet
Forum-noTopicsYetHint = Be the first to start a conversation in this section!
Forum-noUnreadTopics = All caught up
Forum-noUnreadTopicsHint = There are no unread discussions in this view.
Forum-openAThread = Open a thread
Forum-openAThreadHint = Pick a topic from the feed to read the opening post and latest replies.
Forum-openCategoryMatrix = Open category matrix with subcategories
Forum-openTopicFullPage = Open topic in full page
Forum-pinned = Pinned
Forum-postedOn = Posted on { $date }
Forum-postReply = Post Reply
Forum-preview = Preview
Forum-posting = Posting…
Forum-quote = Quote
Forum-quotedFrom = Quote from { $author }
Forum-replies = Replies
Forum-repliesClosed = New replies are not allowed in this discussion.
Forum-repliesCount = replies
Forum-replyContent = Reply content
Forum-reply = Reply
Forum-replyToMessage = Reply to this message
Forum-replyToTopic = Reply to this topic
Forum-retry = Try again
Forum-searchLink = Link to this search
Forum-searchPlaceholder = Search discussions...
Forum-share = Share
Forum-sectionDescription = A NodeBB-inspired storefront surface that reads categories, topic feed, and thread replies through the forum module's public GraphQL contract.
Forum-sectionSubtitle = Community threads from the module package
Forum-sectionsPublished = sections published from the forum module.
Forum-statusOpen = Open
Forum-statusClosed = Closed
Forum-statusArchived = Archived
Forum-statusPending = Pending
Forum-solved = Solved
Forum-jumpToSolution = Go to accepted answer
Forum-acceptedAnswer = Accepted answer
Forum-acceptSolution = Accept answer
Forum-removeSolution = Remove accepted answer
Forum-solutionChanged = The accepted answer changed. Reload the discussion to see it.
Forum-errorChangeSolution = Could not update the accepted answer.
Forum-reloadSolution = Reload discussion
Forum-startDiscussion = Start Discussion
Forum-subcategories = Subcategories
Forum-threads = threads
Forum-top = Top
Forum-topicContent = Topic content
Forum-topicFeed = Topic feed
Forum-topicNotFound = Topic not found
Forum-topicNotFoundHint = This discussion thread does not exist or may have been deleted.
Forum-composerTagsLabel = Tags (optional, separated by commas)
Forum-topicTitlePlaceholder = Topic title...
Forum-total = total
Forum-write = Write
Forum-totalTopics = Total Topics
Forum-categoryTotalsHint = Category totals include topics and replies that may not be visible to you.
Forum-categoryRootCount =
    { $count ->
        [one] Root category: { $count }
       *[other] Root categories: { $count }
    }
Forum-categoryTotalCount =
    { $count ->
        [one] Total: { $count } category
       *[other] All categories: { $count }
    }
Forum-categorySubcategoryCount =
    { $count ->
        [one] Subcategory: { $count }
       *[other] Subcategories: { $count }
    }
Forum-categoryTopicCount =
    { $count ->
        [one] Topic: { $count }
       *[other] Topics: { $count }
    }
Forum-categoryReplyCount =
    { $count ->
        [one] Reply: { $count }
       *[other] Replies: { $count }
    }
Forum-categoryLanguage = Language
Forum-categoryTopicsLabel = topics
Forum-categoryTopicsTotal = Total topics in category (may include hidden topics)
Forum-categoryRepliesTotal = Total replies in category (may include hidden replies)
Forum-unknownAuthor = author
Forum-unread = unread

Forum-errorMemberCards = Member profiles could not be loaded. Discussions are still available.
Forum-loadMoreReplies = Load more replies
Forum-loadMoreTopics = Load more topics
Forum-loadedThreads =
    { $count ->
        [one] { $count } loaded discussion
       *[other] { $count } loaded discussions
    }
Forum-quoteTextOnly = Quote added as text; the source revision could not be pinned.
Forum-signInForUnread = Sign in to view your unread discussions.
Forum-signInRequired = Sign in to publish in the forum.

Forum-draftNotSaved = Drafts are not saved until you sign in with a known account.

Forum-replyingTo = Replying to: { $title }
Forum-quotes = Quotes
Forum-topic = Topic
Blog-comments-readOnly = Comments are closed for new replies.

Product-pricingUnavailable = Pricing could not be resolved. Check the price context or try again.
Product-pricingUnpriced = No price is configured for this context.
Pricing-currentChannel = Current channel
Pricing-resetContext = Reset price context
Pricing-invalidRequest = The price context in this link is invalid. Reset it before requesting prices.
Pricing-badge = Pricing
Pricing-title = Public pricing atlas from the pricing module
Pricing-subtitle = This storefront route reads pricing visibility, currency coverage and sale markers through the pricing-owned package.
Pricing-selectedProductDetail = Selected Product Detail
Pricing-clearSelection = ✕ Clear selection
Pricing-productPricingCatalog = Product Pricing Catalog
# plural-exempt: label form 'Total products: N' needs no agreement
Pricing-totalProducts = Total products: { $total }
Pricing-noProductsFound = No products found
Pricing-failedToLoad = Failed to load pricing data

Product-buyerProjectionError = This catalog selection is inconsistent or exceeds the supported size. Ask the store to repair the product.
Product-buyerRequestError = This selection link or request is invalid. Reset it before continuing.
Product-buyerReset = Reset selection and price context
Product-buyerInvalidQuantity = Enter a whole quantity from 1 to 2147483647.
Product-buyerChooseAxes = Choose a value for every option to select a real SKU.
Product-buyerMissingTuple = This combination does not exist. Change or clear an option; no other SKU was selected.
Product-buyerChooseCurrency = Choose a currency to request a price.
Product-buyerLoading = Requesting the current price for this SKU, quantity and context…
Product-buyerPreview = Price-list preview only. Customer eligibility is not established, so this context cannot be added to a cart.
Product-buyerStock = Stock is checked again when adding to cart.
Product-availabilityInStock = In stock
Product-availabilityToOrder = Available to order
Product-availabilityOutOfStock = Out of stock
Product-availabilityQuantityUnavailable = Requested quantity unavailable
Product-buyerReady = Price is an observation, not a reservation. The cart will request its own price.
Product-buyerNotSelected = Not selected
Product-buyerCurrency = Price currency
Product-buyerObservation = Price observed at
Product-buyerCartRestore = The saved cart could not be read. Inspect it or explicitly forget its local reference before adding anything.
Product-buyerCartContext = The cart has a different currency, region, channel or locale. Use its context and request a new quote before adding. A global cart may be incompatible with a channel-bound storefront.
Product-buyerCartUnconfirmed = The cart operation could not be confirmed and may still finish. Inspection is only a snapshot; it does not cancel the operation.
Product-buyerInspectCart = Inspect and refresh cart
Product-buyerResetCartReference = Forget local cart reference
Product-buyerAdding = Adding…
Product-buyerRetry = Request price again
Product-buyerUseCartContext = Quote using cart context
Product-buyerOrdinaryQuote = Request ordinary price
Product-buyerSelectionLink = Link to this selection

Product-buyerLinkError = The selection link could not be saved. Purchases are disabled; reload the page before continuing.
Product-buyerCartLocale = The cart uses an unsupported or unverified locale. Inspect it or explicitly forget its local reference; no locale is silently substituted.

Product-buyerAuthRefused = The browser session is unavailable or belongs to another tenant. Open this storefront with the correct session before changing the cart.

Blog-author-profile = View Profile
Blog-comments-totalSuffix = total comments
Blog-article-back = Back to all articles
Blog-article-related = Related Articles
Blog-listing-badge = Project Blog
Blog-listing-title = Stories & Announcements
Blog-listing-description = Read about platform updates, engineering notes, and best practices.
Blog-listing-feed = Blog RSS Feed
Blog-listing-search = Search articles and tags...
Blog-listing-categories = Categories:
Blog-listing-allCategories = All Categories
Blog-listing-allPosts = All Posts
Blog-listing-activeFilters = Active filters:
Blog-listing-category = Category
Blog-listing-removeCategory = Remove category filter
Blog-listing-removeTag = Remove tag filter
Blog-listing-searchLabel = Search: "{ $searchQuery }"
Blog-listing-clearSearch = Clear search
Blog-listing-clearFilters = Clear all
Blog-pagination-previous = Previous
Blog-listing-searchResults = { $searchTotal ->
    [one] Page { $searchPage } · { $searchTotal } result
   *[other] Page { $searchPage } · { $searchTotal } results
    }
Blog-pagination-next = Next
Blog-listing-searchPages = Search pages
Blog-listing-emptyTitle = No articles found
Blog-listing-emptyQuery = No articles found matching "{ $searchQuery }"
Blog-listing-emptyBody = Check back later or clear the selected filter.
Blog-listing-emptySearch = Try different search terms or clear active filters.
Blog-listing-firstResults = Back to first results
Blog-listing-resetFilters = Reset all filters
Blog-pagination-first = First page
Blog-pagination-posts = Posts pagination
Blog-share-title = Share:
Blog-share-copy = Copy link
Blog-share-copied = Copied!
Blog-pagination-position = Page { $currentPage } of { $totalPages }
Blog-pagination-comments = Comments pagination
Blog-preview-loadError = Failed to load the draft
Blog-preview-title = Draft preview
Blog-preview-banner = This article is not published yet. The link stops working once the post is published, archived or the token expires.
Blog-preview-hint = Paste a preview token, or open the link containing the #token=… fragment.
Blog-preview-open = Open preview
Blog-preview-loading = Loading…
Blog-preview-invalid = The token is invalid, expired or has been revoked.
Blog-article-read = Read →
Blog-article-scrollTop = Scroll to top
Blog-comments-user = User
Blog-comments-reply = Reply

Blog-readingTime = { $minutes } min read

Blog-reactions-title = Reactions
Blog-reactions-like = Like
Blog-reactions-signIn = Sign in to react.
Blog-reactions-loading = Loading reactions...
Blog-reactions-unavailable = Reactions are temporarily unavailable.
Blog-reactions-updateError = Could not update this reaction.

ModulePolicy-title = Module availability could not be verified
ModulePolicy-description = The store is temporarily unavailable. Please try again.
ModulePolicy-retry = Try again

ProfilesSettings-label = Preferred profile language
ProfilesSettings-hint = Use a language tag, e.g. en or pt-BR. Leave blank for the workspace default.
ProfilesSettings-save = Save language
ProfilesSettings-saved = Profile language saved.
ProfilesSettings-invalid = Enter one language tag.
ProfilesSettings-failed = Profile language could not be confirmed.
ProfilesSettings-unavailable = Profile settings are unavailable.
ProfilesSettings-avatarLabel = Profile avatar
ProfilesSettings-avatarHint = Choose from your 50 most recent ready images.
ProfilesSettings-avatarClear = No avatar
ProfilesSettings-avatarCurrent = Current avatar
ProfilesSettings-avatarSave = Save avatar
ProfilesSettings-avatarSaved = Avatar saved.
ProfilesSettings-avatarInvalid = Choose one of your images or remove the avatar.
ProfilesSettings-avatarFailed = Avatar change could not be confirmed.
ProfilesSettings-avatarUnavailable = Your images could not be loaded.
ProfilesSettings-avatarUpload = Upload an image
ProfilesSettings-avatarUploadHint = PNG, JPEG or WebP, up to 512 KiB. Media create permission is required.
ProfilesSettings-avatarUploaded = Image uploaded. Save the avatar to use it.
ProfilesSettings-avatarUploadInvalid = Choose a PNG, JPEG or WebP image up to 512 KiB.
ProfilesSettings-avatarUploadFailed = Image upload could not be confirmed.

Forum-openHistoricalQuote = Open historical quote
Forum-closeHistoricalQuote = Close historical quote
Forum-loadingHistoricalQuote = Loading historical quote…
Forum-historicalQuoteUnavailable = Historical quote unavailable

SectionIndex-languages = Available languages

Search-scopeLabel = Search scope
Search-scopeAll = Entire site
Search-scopeProducts = Products
Search-scopeBlog = Blog
Search-scopeForum = Forum
Search-scopeUnavailable = This search scope is unavailable. Choose another scope in the header.
Search-siteTitle = Search the site
Search-headerPlaceholder = Find products, articles and discussions
Search-headerSubmit = Find
Search-siteDescription = Search products and published content across the site.
Search-unavailableTitle = Search is temporarily unavailable
Search-unavailableBody = Try again in a moment.
Search-loading = Searching…
Search-noResults = No results

Search-catalogTitle = Search products
Search-catalogQuery = Product query
Search-catalogInStock = In stock
Search-catalogSubmit = Search
Search-catalogTotal = Products found
Search-catalogOptions = Product options
Search-catalogPrevious = Previous page
Search-catalogNext = Next page

Blog-layout-label = Blog layout
Blog-layout-grid = Grid
Blog-layout-compact = Small thumbnails
Blog-layout-sidebar-left = Left sidebar
Blog-layout-sidebar-right = Right sidebar
Blog-layout-article = Article
Blog-layout-feature = Featured image
Blog-layout-sidebar = Article with sidebar
Blog-layout-recent = Recent articles
Blog-layout-recentUnavailable = Recent articles are temporarily unavailable.

Blog-editorial-categoriesEmpty = No blog categories yet.
Blog-editorial-categoriesUnavailable = Blog categories are temporarily unavailable.
Blog-editorial-manualUnavailable = The selected article is not available here.
Blog-editorial-categoryArchive = All articles in this category
Blog-editorial-openArchive = Open the archive
Blog-editorial-collectionArchive = All articles in this selection
Blog-editorial-tagsEmpty = No tags on published articles yet.
Blog-editorial-tagsUnavailable = Blog tags are temporarily unavailable.
Blog-editorial-rssHelp = Add the feed address to your RSS reader to receive new articles.
Blog-editorial-rssOpen = Open RSS feed
Blog-editorial-noPinned = No pinned articles yet.
Blog-editorial-unavailable = Blog articles are temporarily unavailable.

Forum-tags = Tags
Forum-threadContents = In this discussion
Forum-relatedTopics = Other topics in this category
Forum-inReplyToPost = In reply to post #{ $number }
Forum-previewTopic = Preview topic

Forum-editTopicCover = Edit topic cover
Forum-topicCoverImage = Image
Forum-topicCoverNone = No cover
Forum-topicCoverCurrent = Current cover
Forum-saveTopicCover = Save cover
Forum-reloadTopicCover = Reload cover editor
Forum-topicCoverLoading = Loading…
Forum-topicCoverUnavailable = Cover unavailable or changed. Reload before trying again.
Forum-topicCoverUpload = Upload an image
Forum-topicCoverUploadHint = PNG, JPEG or WebP up to 2 MiB. Media create permission is required.
Forum-topicCoverUploaded = Image uploaded and selected. Save the cover to apply it.
Forum-topicCoverUploadPending = Image uploaded but not ready yet. Reload the editor to check again.
Forum-topicCoverUploadFailed = Could not confirm the image upload. Reload before trying again.
