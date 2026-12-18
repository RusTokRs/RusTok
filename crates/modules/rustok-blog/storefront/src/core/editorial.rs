//! Pure presentation of the first six live, published Blog posts.

use crate::model::BlogPostListItem;

#[derive(Default)]
pub struct EditorialPage {
    pub featured: Option<BlogPostListItem>,
    pub latest: Vec<BlogPostListItem>,
}

impl EditorialPage {
    pub fn from_posts(
        mut posts: Vec<BlogPostListItem>,
        show_featured: bool,
        pinned_only: bool,
        latest_limit: Option<usize>,
    ) -> Self {
        posts.truncate(6);
        // The Blog owner already ranks pinned publications before the rest.
        let featured = (show_featured
            && posts
                .first()
                .is_some_and(|post| !pinned_only || post.is_pinned == Some(true)))
        .then(|| posts.remove(0));
        if let Some(limit) = latest_limit {
            posts.truncate(limit);
        }
        Self {
            featured,
            latest: posts,
        }
    }
}

pub fn archive_href(index: &str) -> String {
    format!("{index}?view=archive")
}

pub fn category_href(index: &str, id: &str) -> String {
    format!(
        "{index}?view=archive&category={}",
        super::percent_encode(id)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn posts() -> Vec<BlogPostListItem> {
        (1..=6)
            .map(|index| BlogPostListItem {
                id: index.to_string(),
                is_pinned: Some(false),
                title: format!("Article {index}"),
                effective_locale: "en".to_owned(),
                slug: Some(format!("article-{index}")),
                excerpt: None,
                status: "published".to_owned(),
                published_at: None,
                tags: Vec::new(),
                featured_image_url: None,
                author_profile: None,
                category_id: Some(index.to_string()),
                category_name: Some(format!("Category {index}")),
            })
            .collect()
    }

    #[test]
    fn pinned_only_does_not_reserve_a_card_without_a_confirmed_pin() {
        let mut feed = posts();
        feed[0].is_pinned = None;
        let no_pin = EditorialPage::from_posts(feed.clone(), true, true, None);
        assert!(no_pin.featured.is_none());
        assert_eq!(no_pin.latest.len(), 6);

        feed[0].is_pinned = Some(true);
        let pinned = EditorialPage::from_posts(feed, true, true, None);
        assert_eq!(pinned.featured.map(|post| post.id).as_deref(), Some("1"));
        assert_eq!(pinned.latest.len(), 5);
    }

    #[test]
    fn count_applies_only_to_recent_cards_after_reserving_featured() {
        let page = EditorialPage::from_posts(posts(), true, false, Some(3));
        assert_eq!(page.featured.map(|post| post.id).as_deref(), Some("1"));
        assert_eq!(
            page.latest
                .iter()
                .map(|post| post.id.as_str())
                .collect::<Vec<_>>(),
            ["2", "3", "4"]
        );

        let automatic = EditorialPage::from_posts(posts(), true, false, None);
        assert_eq!(automatic.latest.len(), 5);
        let unfeatured = EditorialPage::from_posts(posts(), false, false, None);
        assert_eq!(unfeatured.latest.len(), 6);
    }
}
