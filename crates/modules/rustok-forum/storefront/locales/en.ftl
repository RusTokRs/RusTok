forum-badge = forum
forum-categories-label = Categories
forum-categories-noDescription = No description yet.
forum-categories-title = Community map
forum-categories-grid = Grid
forum-categories-openMatrix = Open category matrix with subcategories
forum-categories-allTopics = All topics
forum-categories-allTopicsHint = View discussions across all categories
forum-categories-total =
    { $count ->
        [one] { $count } section published from the forum module.
       *[other] { $count } sections published from the forum module.
    }
forum-composer-bodyPlaceholder = Write your post here. A blank line starts a new paragraph.
forum-composer-cancel = Cancel
forum-composer-categoryPlaceholder = Select a category
forum-composer-close = Close
forum-composer-draft = Draft
forum-composer-draftActive = Draft active
forum-composer-expand = Expand
forum-composer-minimize = Minimize
forum-composer-newTopicTitle = Create new topic
forum-composer-previewEmpty = Nothing to preview yet.
forum-composer-previewHint = Live preview
forum-composer-quotesLabel = Quotes
forum-composer-replyTitle = Reply
forum-composer-submitFailed = The forum rejected this post
forum-composer-submitReply = Post reply
forum-composer-submitTopic = Create topic
forum-composer-submitting = Posting...
forum-composer-tabPreview = Preview
forum-composer-tabWrite = Write
forum-composer-tagsLabel = Tags (optional, separated by commas)
forum-composer-topicTitlePlaceholder = Topic title...
forum-error-loadStorefront = Failed to load forum storefront data
forum-error-updateReadState = Failed to update forum read state
forum-feed-emptyBody = Publish a topic from the forum admin package to light up this storefront feed.
forum-feed-emptyTitle = No topics yet
forum-feed-label = Topic feed
# plural-exempt: adjectival 'N loaded' is invariant in English
forum-feed-loaded = { $count } loaded
forum-feed-loading = Loading…
forum-feed-loadMore = Load more topics
forum-feed-pageFailed = Could not load the next topic page
forum-feed-threads =
    { $count ->
        [one] { $count } thread
       *[other] { $count } threads
    }
forum-feed-title = Discussions
forum-member-replies = replies
forum-member-solutions = solutions
forum-member-topics = topics
forum-richContent-summary =
    { $count ->
        [one] Stored in `{ $format }` format. Raw content length: { $count } character.
       *[other] Stored in `{ $format }` format. Raw content length: { $count } characters.
    }
forum-subtitle = A NodeBB-inspired storefront surface that reads categories, topic feed, and thread replies through the forum module's public GraphQL contract.
# plural-exempt: adjectival 'N loaded' is invariant in English
forum-thread-loaded = { $count } loaded
forum-thread-loading = Loading…
forum-thread-loadMore = Load more replies
forum-thread-markRead = Mark topic read
forum-thread-markingRead = Marking read…
forum-thread-share = Copy topic link
forum-thread-shareCopied = Topic link copied
forum-thread-shareFailed = Could not copy the link
forum-thread-permalink = Open topic link
forum-thread-noReplies = No replies yet.
forum-thread-openBody = Pick a topic from the feed to read the opening post and latest replies.
forum-thread-openTitle = Open a thread
forum-thread-pageFailed = Could not load the next replies page
forum-thread-quote = Quote
forum-thread-quoteTitle = Quote this reply
forum-thread-report = Report
forum-thread-reportTitle = Report this content
forum-thread-reportReason = Reason
forum-thread-reportSubmit = Send report
forum-thread-reportPending = Sending…
forum-thread-reportDone = Report submitted
forum-thread-reportFailed = Could not submit the report
forum-thread-repliesTitle = Replies
# plural-exempt: adjectival 'N total' is invariant in English
forum-thread-repliesTotal = { $count } total
forum-thread-reply = Reply
forum-thread-replyClosed = Replies are closed for this topic.
forum-thread-slug = slug: { $slug }
forum-timeline-loaded =
    { $count ->
        [one] { $count } post loaded
       *[other] { $count } posts loaded
    }
forum-timeline-toEnd = Jump to end
forum-timeline-postNumber = Post number
forum-timeline-jumpToPost = Go to post
forum-timeline-continueToPost = Continue to post
forum-timeline-postUnavailable = That post number is not in this thread.
forum-timeline-toTop = Jump to the first post
forum-timeline-total =
    { $count ->
        [one] { $count } post in this thread
       *[other] { $count } posts in this thread
    }
forum-title = Community threads from the module package
forum-topic-locked = Locked
forum-topic-statusOpen = Open
forum-topic-statusClosed = Closed
forum-topic-statusArchived = Archived
forum-topic-statusPending = Pending
forum-topic-statusApproved = Approved
forum-topic-statusRejected = Rejected
forum-topic-statusFlagged = Flagged
forum-topic-statusHidden = Hidden
forum-topic-statusDeleted = Deleted
forum-topic-pinned = Pinned
forum-topic-replies = Replies
forum-topic-slug = thread slug: { $slug }
# plural-exempt: adjectival 'N unread' is invariant in English
forum-topic-unreadCount = { $count } unread
forum-topic-updatedUnread = Updated
forum-view-categories = Categories
forum-view-discussions = Discussions

# Owner-selected topic feeds
forum-feed-latest = Latest
forum-feed-top = Top
forum-feed-unread = Unread
forum-feed-solved = Solved
forum-feed-backToDiscussions = Back to discussions
forum-feed-searchLink = Link to this search
forum-feed-search = Search discussions
forum-feed-clear = Clear filters
forum-feed-tagFilter = Filtered by tag
forum-feed-clearTag = Clear tag
forum-feed-noMatches = No matching discussions found
forum-feed-noMatchesBody = No topics match the selected feed or search.
forum-feed-newTopic = New topic
forum-topic-solved = Solved
forum-topic-jumpToSolution = Go to accepted answer
forum-reply-acceptedAnswer = Accepted answer
forum-reply-acceptSolution = Accept answer
forum-reply-removeSolution = Remove accepted answer
forum-topic-solutionChanged = The accepted answer changed. Reload the discussion to see it.
forum-topic-errorChangeSolution = Could not update the accepted answer.
forum-topic-reloadSolution = Reload discussion

forum-thread-openHistoricalQuote = Open historical quote
forum-thread-closeHistoricalQuote = Close historical quote
forum-thread-loadingHistoricalQuote = Loading historical quote…
forum-thread-historicalQuoteUnavailable = Historical quote unavailable

forum-categories-subcategories = Subcategories
forum-categories-overviewRootCount =
    { $count ->
        [one] Root category: { $count }
       *[other] Root categories: { $count }
    }
forum-categories-overviewTotalCount =
    { $count ->
        [one] Total: { $count } category
       *[other] All categories: { $count }
    }
forum-categories-overviewSubcategoryCount =
    { $count ->
        [one] Subcategory: { $count }
       *[other] Subcategories: { $count }
    }
forum-categories-overviewTopicCount =
    { $count ->
        [one] Topic: { $count }
       *[other] Topics: { $count }
    }
forum-categories-overviewReplyCount =
    { $count ->
        [one] Reply: { $count }
       *[other] Replies: { $count }
    }
forum-categories-overviewLanguage = Language
forum-categories-overviewFilter = Filter categories or subcategories…
forum-categories-overviewClear = Clear
forum-categories-overviewEmpty = No matching categories found
forum-categories-overviewEmptyHint = Try searching with a different term or clear the filter.
forum-categories-overviewBrowse = Browse
forum-categories-overviewTotalsHint = Category totals include topics and replies that may not be visible to you.
forum-thread-contents = In this discussion
forum-thread-relatedTopics = Other topics in this category
forum-thread-inReplyToPost = In reply to post #{ $number }
forum-thread-jumpIncomplete = More replies remain. Use Jump to end again to keep going.
forum-thread-linkedReplyUnavailable = The linked reply is unavailable.
forum-thread-continueToReply = Continue to linked reply
forum-thread-replyPermalink = Link to reply
forum-thread-cursorStalled = The replies cursor did not advance.

forum-cover-edit = Edit topic cover
forum-cover-image = Image
forum-cover-none = No cover
forum-cover-current = Current cover
forum-cover-save = Save cover
forum-cover-reload = Reload cover editor
forum-cover-loading = Loading…
forum-cover-unavailable = Cover unavailable or changed. Reload before trying again.
forum-cover-upload = Upload an image
forum-cover-uploadHint = PNG, JPEG or WebP up to 2 MiB. Media create permission is required.
forum-cover-uploaded = Image uploaded and selected. Save the cover to apply it.
forum-cover-uploadPending = Image uploaded but not ready yet. Reload the editor to check again.
forum-cover-uploadFailed = Could not confirm the image upload. Reload before trying again.
