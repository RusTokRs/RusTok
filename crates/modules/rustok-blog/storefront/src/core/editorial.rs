//! Pure presentation of the first six live, published Blog posts.

use crate::model::BlogPostListItem;

#[derive(Default)]
pub struct EditorialPage {
    pub featured: Option<BlogPostListItem>,
    pub categories: Vec<(String, String)>,
    pub latest: Vec<BlogPostListItem>,
}

impl EditorialPage {
    pub fn from_posts(mut posts: Vec<BlogPostListItem>, show_featured: bool) -> Self {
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
