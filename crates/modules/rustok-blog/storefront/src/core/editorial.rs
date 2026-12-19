//! Presentation options and links for the owner-selected public Blog feed.

use crate::model::BlogPostListItem;
use rustok_ui_i18n::{UiDateStyle, UiDateTimeFormatter};

pub fn format_publication_date(value: &str, locale: &str) -> Option<String> {
    UiDateTimeFormatter::new(locale, Some(UiDateStyle::Medium), None)
        .ok()?
        .format(value)
        .ok()
}

#[derive(Clone, Copy)]
pub struct EditorialByline {
    pub show_author: bool,
    pub show_date: bool,
}

#[derive(Default)]
pub struct EditorialPage {
    pub featured: Option<BlogPostListItem>,
    pub latest: Vec<BlogPostListItem>,
}

impl EditorialPage {
    /// Use only a category confirmed by an article in the public owner feed.
    pub fn category_archive_href(&self, index: &str, selected: &str) -> Option<String> {
        self.latest
            .iter()
            .chain(self.featured.as_ref())
            .any(|post| post.category_id.as_deref() == Some(selected))
            .then(|| category_href(index, selected))
    }

    /// Tagged links require a recent card admitted by the exact owner query.
    /// The featured card is selected independently and cannot confirm its tag filter.
    pub fn latest_collection_archive_href(
        &self,
        index: &str,
        category: Option<&str>,
        tag: &str,
    ) -> Option<String> {
        if !self
            .latest
            .iter()
            .any(|post| category.is_none_or(|id| post.category_id.as_deref() == Some(id)))
        {
            return None;
        }
        let base = category.map_or_else(|| archive_href(index), |id| category_href(index, id));
        Some(format!("{base}&tag={}", super::percent_encode(tag)))
    }

    pub fn limit_latest(&mut self, latest_limit: Option<usize>) {
        if let Some(limit) = latest_limit {
            self.latest.truncate(limit);
        }
    }
}

/// A removed attribute is an unscoped form; malformed saved settings must not broaden it.
pub fn search_category_scope(value: Option<&str>) -> Result<Option<String>, &'static str> {
    let Some(value) = value else { return Ok(None) };
    let category = uuid::Uuid::try_parse(value)
        .map_err(|_| "Invalid search category")?
        .hyphenated()
        .to_string();
    if !category.eq_ignore_ascii_case(value) {
        return Err("Invalid search category");
    }
    Ok(Some(category))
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

pub fn tag_href(index: &str, slug: &str) -> String {
    format!("{index}?view=archive&tag={}", super::percent_encode(slug))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tag_filter_preserves_the_localized_archive_and_encodes_the_slug() {
        assert_eq!(
            tag_href("/ru/stati", "rust-2026"),
            "/ru/stati?view=archive&tag=rust-2026",
        );
        assert_eq!(tag_href("/blog", "a&b"), "/blog?view=archive&tag=a%26b");
    }

    #[test]
    fn archive_link_bypasses_the_editorial_home_on_a_localized_route() {
        assert_eq!(archive_href("/ru/stati"), "/ru/stati?view=archive");
        assert_eq!(archive_href("/articles"), "/articles?view=archive");
    }

    #[test]
    fn publication_date_uses_the_locale_and_the_utc_day() {
        let instant = "2026-12-18T00:10:00+03:00";
        assert_eq!(
            format_publication_date(instant, "en-US").as_deref(),
            Some("Dec 17, 2026")
        );
        assert_eq!(
            format_publication_date(instant, "de-DE").as_deref(),
            Some("17.12.2026")
        );
        assert!(format_publication_date("unknown", "en-US").is_none());
    }

    #[test]
    fn search_category_only_accepts_hyphenated_uuids() {
        assert_eq!(search_category_scope(None), Ok(None));
        assert_eq!(
            search_category_scope(Some("00000000-0000-4000-8000-0000000000AB")),
            Ok(Some("00000000-0000-4000-8000-0000000000ab".into())),
        );
        for value in ["", "not-a-category", "000000000000400080000000000000ab"] {
            assert!(search_category_scope(Some(value)).is_err());
        }
    }

    #[test]
    fn category_link_preserves_the_localized_archive() {
        assert_eq!(
            category_href("/ru/stati", "00000000-0000-4000-8000-000000000003"),
            "/ru/stati?view=archive&category=00000000-0000-4000-8000-000000000003",
        );
    }

    #[test]
    fn tagged_archive_retains_both_filters_only_when_latest_confirms_them() {
        let mut latest = posts();
        let featured = latest.remove(0);
        let page = EditorialPage {
            featured: Some(featured),
            latest,
        };
        assert_eq!(
            page.latest_collection_archive_href("/ru/stati", None, "rust & web")
                .as_deref(),
            Some("/ru/stati?view=archive&tag=rust%20%26%20web"),
        );
        assert_eq!(
            page.latest_collection_archive_href("/ru/stati", Some("2"), "rust & web")
                .as_deref(),
            Some("/ru/stati?view=archive&category=2&tag=rust%20%26%20web"),
        );
        assert!(
            page.latest_collection_archive_href("/ru/stati", Some("1"), "rust")
                .is_none(),
            "a separately selected featured article cannot confirm a tagged collection"
        );
        assert!(
            EditorialPage::default()
                .latest_collection_archive_href("/ru/stati", None, "rust")
                .is_none()
        );
    }

    #[test]
    fn category_archive_uses_only_the_saved_category_in_the_public_feed() {
        let mut latest = posts();
        let featured = latest.remove(0);
        let page = EditorialPage {
            featured: Some(featured),
            latest,
        };
        assert_eq!(
            page.category_archive_href("/ru/stati", "2").as_deref(),
            Some("/ru/stati?view=archive&category=2"),
        );
        // A sole matching story may already be displayed as Editor’s pick.
        assert_eq!(
            page.category_archive_href("/ru/stati", "1").as_deref(),
            Some("/ru/stati?view=archive&category=1"),
        );
        assert!(page.category_archive_href("/ru/stati", "9").is_none());
        assert!(
            EditorialPage::default()
                .category_archive_href("/ru/stati", "2")
                .is_none()
        );
    }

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
    fn count_applies_only_to_recent_cards_after_owner_selection() {
        let mut latest = posts();
        let featured = latest.remove(0);
        let mut page = EditorialPage {
            featured: Some(featured),
            latest,
        };
        page.limit_latest(None);
        assert_eq!(page.latest.len(), 5);
        page.limit_latest(Some(3));
        assert_eq!(page.featured.map(|post| post.id).as_deref(), Some("1"));
        assert_eq!(
            page.latest
                .iter()
                .map(|post| post.id.as_str())
                .collect::<Vec<_>>(),
            ["2", "3", "4"],
        );
    }
}
