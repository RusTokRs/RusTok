//! Pure presentation of the first six live, published Blog posts.

use crate::model::BlogPostListItem;

#[derive(Default)]
pub struct EditorialPage {
    pub featured: Option<BlogPostListItem>,
    pub categories: Vec<(String, String)>,
    pub latest: Vec<BlogPostListItem>,
}

impl EditorialPage {
    pub fn from_posts(
        mut posts: Vec<BlogPostListItem>,
        show_featured: bool,
        latest_limit: Option<usize>,
    ) -> Self {
        posts.truncate(6);
        let mut categories = Vec::<(String, String)>::new();
        for post in &posts {
            if let (Some(id), Some(name)) = (&post.category_id, &post.category_name)
                && !categories.iter().any(|(existing, _)| existing == id)
            {
                categories.push((id.clone(), name.clone()));
            }
        }
        // The Blog owner already ranks pinned publications before the rest.
        let featured = (show_featured && !posts.is_empty()).then(|| posts.remove(0));
        if let Some(limit) = latest_limit {
            posts.truncate(limit);
        }
        Self {
            featured,
            categories,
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
    fn count_applies_only_to_recent_cards_after_reserving_featured() {
        let page = EditorialPage::from_posts(posts(), true, Some(3));
        assert_eq!(page.featured.map(|post| post.id).as_deref(), Some("1"));
        assert_eq!(
            page.latest
                .iter()
                .map(|post| post.id.as_str())
                .collect::<Vec<_>>(),
            ["2", "3", "4"]
        );
        assert_eq!(page.categories.len(), 6);

        let automatic = EditorialPage::from_posts(posts(), true, None);
        assert_eq!(automatic.latest.len(), 5);
        let unfeatured = EditorialPage::from_posts(posts(), false, None);
        assert_eq!(unfeatured.latest.len(), 6);
    }
}
