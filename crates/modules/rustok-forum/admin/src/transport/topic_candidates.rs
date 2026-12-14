use std::collections::HashSet;

use crate::model::{ReplyListItem, TopicListItem};
use crate::topic_merge_model::ForumTopicMergeCandidate;

pub(super) const FORUM_ADMIN_CURSOR_PAGE_SIZE: i64 = 100;
pub(super) const FORUM_ADMIN_CURSOR_LOAD_LIMIT: usize = 5_000;

pub(super) trait ForumCursorItem {
    fn forum_cursor_item_id(&self) -> &str;
}

impl ForumCursorItem for TopicListItem {
    fn forum_cursor_item_id(&self) -> &str {
        &self.id
    }
}

impl ForumCursorItem for ReplyListItem {
    fn forum_cursor_item_id(&self) -> &str {
        &self.id
    }
}

impl ForumCursorItem for ForumTopicMergeCandidate {
    fn forum_cursor_item_id(&self) -> &str {
        &self.id
    }
}

pub(super) struct ForumCursorPageCollector<T> {
    resource: &'static str,
    items: Vec<T>,
    seen_item_ids: HashSet<String>,
    seen_cursors: HashSet<String>,
}

impl<T: ForumCursorItem> ForumCursorPageCollector<T> {
    pub fn new(resource: &'static str) -> Self {
        Self {
            resource,
            items: Vec::new(),
            seen_item_ids: HashSet::new(),
            seen_cursors: HashSet::new(),
        }
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn push_page(
        &mut self,
        items: Vec<T>,
        next_cursor: Option<String>,
    ) -> Result<Option<String>, String> {
        if items.len() > FORUM_ADMIN_CURSOR_PAGE_SIZE as usize {
            return Err(format!(
                "Forum {} page exceeded the owner page size",
                self.resource
            ));
        }

        let page_is_empty = items.is_empty();
        for item in items {
            let id = item.forum_cursor_item_id();
            if id.trim().is_empty() {
                return Err(format!(
                    "Forum {} page contains an invalid item identity",
                    self.resource
                ));
            }
            if !self.seen_item_ids.insert(id.to_string()) {
                return Err(format!(
                    "Forum {} pagination contains a duplicate item",
                    self.resource
                ));
            }
            self.items.push(item);
        }

        if self.items.len() > FORUM_ADMIN_CURSOR_LOAD_LIMIT {
            return Err(format!(
                "Forum {} count exceeds the owner limit of {}",
                self.resource, FORUM_ADMIN_CURSOR_LOAD_LIMIT
            ));
        }

        match next_cursor {
            None => Ok(None),
            Some(cursor)
                if cursor.trim().is_empty()
                    || page_is_empty
                    || !self.seen_cursors.insert(cursor.clone()) =>
            {
                Err(format!(
                    "Forum {} pagination did not advance",
                    self.resource
                ))
            }
            Some(cursor) => Ok(Some(cursor)),
        }
    }

    pub fn finish(self) -> Vec<T> {
        self.items
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, Eq, PartialEq)]
    struct Item(String);

    impl ForumCursorItem for Item {
        fn forum_cursor_item_id(&self) -> &str {
            &self.0
        }
    }

    fn item(id: impl Into<String>) -> Item {
        Item(id.into())
    }

    #[test]
    fn collects_all_pages_without_truncating() {
        let mut collector = ForumCursorPageCollector::new("topic");
        assert_eq!(
            collector
                .push_page(vec![item("one")], Some("next".to_string()))
                .expect("first page"),
            Some("next".to_string())
        );
        assert_eq!(
            collector
                .push_page(vec![item("two")], None)
                .expect("last page"),
            None
        );
        assert_eq!(collector.finish(), vec![item("one"), item("two")]);
    }

    #[test]
    fn rejects_duplicate_items_and_repeated_cursors() {
        let mut duplicate = ForumCursorPageCollector::new("topic");
        duplicate
            .push_page(vec![item("one")], Some("next".to_string()))
            .expect("first page");
        assert!(
            duplicate
                .push_page(vec![item("one")], None)
                .expect_err("duplicate item")
                .contains("duplicate")
        );

        let mut repeated = ForumCursorPageCollector::new("topic");
        repeated
            .push_page(vec![item("one")], Some("next".to_string()))
            .expect("first page");
        assert!(
            repeated
                .push_page(vec![item("two")], Some("next".to_string()))
                .expect_err("repeated cursor")
                .contains("did not advance")
        );
    }

    #[test]
    fn rejects_empty_intermediate_pages_and_oversized_pages() {
        let mut empty = ForumCursorPageCollector::new("reply");
        assert!(
            empty
                .push_page(Vec::new(), Some("next".to_string()))
                .expect_err("empty intermediate page")
                .contains("did not advance")
        );

        let mut oversized = ForumCursorPageCollector::new("topic");
        let page = (0..=FORUM_ADMIN_CURSOR_PAGE_SIZE)
            .map(|index| item(index.to_string()))
            .collect();
        assert!(
            oversized
                .push_page(page, None)
                .expect_err("oversized page")
                .contains("page exceeded")
        );
    }

    #[test]
    fn refuses_a_collection_above_the_owner_limit() {
        let mut collector = ForumCursorPageCollector::new("topic");
        for page_index in
            0..(FORUM_ADMIN_CURSOR_LOAD_LIMIT / FORUM_ADMIN_CURSOR_PAGE_SIZE as usize)
        {
            let items = (0..FORUM_ADMIN_CURSOR_PAGE_SIZE as usize)
                .map(|item_index| item(format!("{page_index}-{item_index}")))
                .collect();
            collector
                .push_page(items, Some(format!("cursor-{page_index}")))
                .expect("bounded page");
        }
        assert!(
            collector
                .push_page(vec![item("overflow")], None)
                .expect_err("limit must fail closed")
                .contains("owner limit")
        );
    }
}
