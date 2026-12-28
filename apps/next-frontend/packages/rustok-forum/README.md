# @rustok/forum-frontend

Next.js storefront package for RusToK community forum discussions, topic feeds, thread navigation, rich text composer with quote tooltips, and category overviews.

## Features

A tagged feed can be narrowed by category or subcategory. Category links and
alias redirects retain the validated tag, search query, and selected tab. Clearing the tag
leaves the current category and search query intact.
The category route query sends `locale` and `slug`. The storefront gateway
provides the routed context for the backend to bind storage.

“Link to this search” reopens the query and retains the current category,
tag, and feed tab, if selected. The URL does not carry the reader's personal read state or
a page cursor. Results are filtered for the viewer who opens the link.
Clearing the link’s search filters removes them from the address and keeps
the selected category and tag. A filtered list with no matches offers to
clear the tag separately, leaving the other filters in place. Topic cards
show up to five localized tag links. Selecting a tag there replaces the current
tag while keeping the list's category, search, and tab. The topic still shows
all of its tags. Tags inside an open topic replace the tag in the destination
used by “Back to discussions”. A topic opened directly uses the forum-wide list.

A topic opened from a filtered list carries the category, tag, search, and
selected feed tab needed by “Back to discussions”. Unread state is resolved
for the signed-in viewer, not copied from the original reader. This return context does not select the
topic or a reply and is not included in the Next.js topic share action. Links
to a topic's category or ancestors switch to that category but keep the
originating tag, search, and tab.

- **Storefront Slot Registration:** Registers `forum-discussions` into `home:afterHero` slot (`order: 30`) via `@/modules/registry`.
- **Hierarchical Categories:** Recursive category hierarchy with section total aggregation, category rail, and overview cards (`CategoryOverview`, `CategoryRail`).
- **Topic Feeds & Read States:** Feeds (`TopicFeed`) supporting unread filtering, status badge labels (`TopicStatusLabel`), and automated read receipts (`markForumTopicRead`).
In both the topic page and the inline preview, “In reply to #…” jumps to
the parent in the current thread. The link only appears if that post has
already been returned for the current viewer.

- **Interactive Thread Panel:** Virtualized timeline scrolling (`TimelineScroller`), bidirectional cursor paging, and jump-to-reply deep linking (`?reply=<uuid>`).
- **Rich Text Composer & Quotes:** Multi-target rich text authoring (`Composer`) with quote tooltips (`QuoteTooltip`) that verify the ID delivered atomically with the rendered document against its exact published snapshot before creating a pinned relation; stale, inaccessible, missing or unsafe revision IDs safely fall back to a text-only quote. No latest-revision lookup is performed during selection quoting.
- **Topic tags:** Enter comma-separated tag names when creating a topic. Names stay with the viewer's category-scoped draft and are resolved by the Forum owner on submit.
- **Member Identity:** Hover member profiles and author badges (`AuthorBadge`, `MemberCardProvider`).


The localized topic route accepts exactly two owner route segments or the existing single-UUID compatibility path. A missing, hidden or gone owner decision is terminal and does not fall back to an ID read. Canonical path normalization and authorized redirects preserve the reply anchor; extra path segments are rejected.
The route query sends `locale`, `shortId` and `slug`. The storefront gateway
provides the routed context for the backend to bind storage.

On a topic card, a nonzero reply count opens the standalone topic at its
replies section. The ordinary title link still opens the opening post.

The Solved badge opens the accepted reply using the same viewer-scoped
reply navigation and preserves the originating feed filters.

The accepted reply carries a localized badge in the full thread and its
preview. The badge follows the reply owner's flag without changing chronology
or displaying a reply outside the current viewer's result page. Once loaded,
the accepted reply is also labeled in the full thread's table of contents. The
full topic and preview offer a shortcut near the opening post. Loaded solutions
use a page anchor; other solutions open the full topic and follow the existing
authorized reply cursor while preserving the original list filters.
