use super::{filter_query_href, percent_encode};

pub const LAYOUT_QUERY_KEY: &str = "layout";
pub const LIST_LAYOUTS: [BlogLayout; 4] = [
    BlogLayout::Grid,
    BlogLayout::Compact,
    BlogLayout::SidebarLeft,
    BlogLayout::SidebarRight,
];
pub const ARTICLE_LAYOUTS: [BlogLayout; 3] = [
    BlogLayout::Article,
    BlogLayout::Feature,
    BlogLayout::Sidebar,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlogLayout {
    Grid,
    Compact,
    SidebarLeft,
    SidebarRight,
    Article,
    Feature,
    Sidebar,
}

impl BlogLayout {
    pub fn from_query(value: Option<&str>, is_article: bool) -> Self {
        match (is_article, value) {
            (true, Some("article")) => Self::Article,
            (true, Some("feature")) => Self::Feature,
            (true, _) => Self::Sidebar,
            (false, Some("compact")) => Self::Compact,
            (false, Some("sidebar-left")) => Self::SidebarLeft,
            (false, Some("sidebar-right")) => Self::SidebarRight,
            (false, _) => Self::Grid,
        }
    }

    pub fn label(self) -> (&'static str, &'static str) {
        match self {
            Self::Grid => ("blog.layout.grid", "Grid"),
            Self::Compact => ("blog.layout.compact", "Small thumbnails"),
            Self::SidebarLeft => ("blog.layout.sidebar-left", "Left sidebar"),
            Self::SidebarRight => ("blog.layout.sidebar-right", "Right sidebar"),
            Self::Article => ("blog.layout.article", "Article"),
            Self::Feature => ("blog.layout.feature", "Featured image"),
            Self::Sidebar => ("blog.layout.sidebar", "Article with sidebar"),
        }
    }

    pub fn query_value(self) -> Option<&'static str> {
        match self {
            Self::Grid | Self::Sidebar => None,
            Self::Compact => Some("compact"),
            Self::SidebarLeft => Some("sidebar-left"),
            Self::SidebarRight => Some("sidebar-right"),
            Self::Article => Some("article"),
            Self::Feature => Some("feature"),
        }
    }

    pub fn is_article(self) -> bool {
        matches!(self, Self::Article | Self::Feature | Self::Sidebar)
    }

    pub fn listing_sidebar(self) -> bool {
        matches!(self, Self::Compact | Self::SidebarLeft | Self::SidebarRight)
    }
}

#[derive(Default)]
pub struct BlogLayoutQuery<'a> {
    pub slug: Option<&'a str>,
    pub tag: Option<&'a str>,
    pub category: Option<&'a str>,
    pub search: Option<&'a str>,
    pub posts_cursor: Option<&'a str>,
    pub search_page: Option<&'a str>,
    pub comments_page: Option<&'a str>,
}

impl BlogLayoutQuery<'_> {
    /// Listing navigation must stay in the archive even with no other query.
    pub fn archive_href(&self, layout: BlogLayout) -> String {
        let listing = self.href(layout);
        if listing == "?" {
            "?view=archive".to_string()
        } else {
            format!("?view=archive&{}", listing.trim_start_matches('?'))
        }
    }

    pub fn href(&self, layout: BlogLayout) -> String {
        let mut href = filter_query_href(self.slug, self.tag, self.category, self.search);
        for (key, value) in [
            (LAYOUT_QUERY_KEY, layout.query_value()),
            (super::POSTS_CURSOR_QUERY_KEY, self.posts_cursor),
            ("page", self.search_page),
            (
                super::comments_pagination::COMMENTS_PAGE_QUERY_KEY,
                self.comments_page,
            ),
        ] {
            if let Some(value) = value.filter(|value| !value.trim().is_empty()) {
                if href.len() > 1 {
                    href.push('&');
                }
                href.push_str(key);
                href.push('=');
                href.push_str(&percent_encode(value));
            }
        }
        href
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_values_are_scoped_to_the_page_kind() {
        assert_eq!(
            BlogLayout::from_query(Some("compact"), true),
            BlogLayout::Sidebar
        );
        assert_eq!(
            BlogLayout::from_query(Some("feature"), false),
            BlogLayout::Grid
        );
        assert_eq!(
            BlogLayout::from_query(Some("sidebar-left"), false),
            BlogLayout::SidebarLeft
        );
    }

    #[test]
    fn archive_links_keep_the_archive_when_clearing_the_last_filter_or_cursor() {
        let cleared = BlogLayoutQuery::default();
        assert_eq!(cleared.archive_href(BlogLayout::Grid), "?view=archive");
        let state = BlogLayoutQuery {
            search: Some("Rust & web"),
            search_page: Some("2"),
            ..cleared
        };
        assert_eq!(
            state.archive_href(BlogLayout::Compact),
            "?view=archive&q=Rust%20%26%20web&layout=compact&page=2"
        );
        assert_eq!(BlogLayoutQuery::default().href(BlogLayout::Sidebar), "?");
    }

    #[test]
    fn layout_links_keep_encoded_filters_and_page_state() {
        let query = BlogLayoutQuery {
            search: Some("news & views"),
            search_page: Some("2"),
            ..Default::default()
        };
        assert_eq!(
            query.href(BlogLayout::Compact),
            "?q=news%20%26%20views&layout=compact&page=2"
        );
        assert_eq!(query.href(BlogLayout::Grid), "?q=news%20%26%20views&page=2");
        assert_eq!(BlogLayoutQuery::default().href(BlogLayout::Grid), "?");
    }
}
