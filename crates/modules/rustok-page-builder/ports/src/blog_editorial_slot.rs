//! Inert presentation slots for the published Blog section homepage.

pub const BLOG_ARCHIVE_LABEL_ATTRIBUTE: &str = "data-rustok-blog-archive-label";
pub const BLOG_ARCHIVE_LABEL_MAX_LENGTH: usize = 80;

/// Keep customized CTA copy as bounded single-line text. Browsers measure
/// input maxlength in UTF-16 code units; use the same limit in both readers.
pub fn read_blog_archive_label(value: Option<&str>) -> Option<&str> {
    let label = value?.trim();
    (!label.is_empty()
        && label
            .encode_utf16()
            .take(BLOG_ARCHIVE_LABEL_MAX_LENGTH + 1)
            .count()
            <= BLOG_ARCHIVE_LABEL_MAX_LENGTH
        && !label.chars().any(char::is_control))
    .then_some(label)
}

pub const BLOG_EDITORIAL_ATTRIBUTE: &str = "data-rustok-blog-editorial";
pub const BLOG_STORY_BYLINE_ATTRIBUTE: &str = "data-rustok-blog-story-byline";
pub const BLOG_STORY_EXCERPT_ATTRIBUTE: &str = "data-rustok-blog-story-excerpt";
pub const BLOG_SEARCH_CATEGORY_ATTRIBUTE: &str = "data-rustok-blog-search-category";
pub const BLOG_TAG_LIMIT_ATTRIBUTE: &str = "data-rustok-blog-tag-limit";

/// Display cap for the Blog owner's ranked public tag directory.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum BlogTagLimit {
    Four,
    Eight,
    #[default]
    Twelve,
}

impl BlogTagLimit {
    pub const ALL: [Self; 3] = [Self::Four, Self::Eight, Self::Twelve];

    pub fn from_attribute(value: Option<&str>) -> Self {
        match value {
            Some("4") => Self::Four,
            Some("8") => Self::Eight,
            _ => Self::Twelve,
        }
    }

    pub const fn marker(self) -> &'static str {
        match self {
            Self::Four => "4",
            Self::Eight => "8",
            Self::Twelve => "12",
        }
    }

    pub const fn count(self) -> usize {
        match self {
            Self::Four => 4,
            Self::Eight => 8,
            Self::Twelve => 12,
        }
    }
}

pub const BLOG_LATEST_TAG_ATTRIBUTE: &str = "data-rustok-blog-latest-tag";
pub const BLOG_LATEST_CATEGORY_ATTRIBUTE: &str = "data-rustok-blog-latest-category";
pub const BLOG_LATEST_LIMIT_ATTRIBUTE: &str = "data-rustok-blog-latest-limit";
pub const BLOG_LATEST_LAYOUT_ATTRIBUTE: &str = "data-rustok-blog-latest-layout";

pub const BLOG_FEATURED_LAYOUT_ATTRIBUTE: &str = "data-rustok-blog-featured-layout";
pub const BLOG_FEATURED_SLUG_ATTRIBUTE: &str = "data-rustok-blog-featured-slug";
pub const BLOG_FEATURED_SOURCE_ATTRIBUTE: &str = "data-rustok-blog-featured-source";

/// Editorial card visibility; the Blog owner's stored excerpt is unchanged.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum BlogStoryExcerpt {
    #[default]
    Show,
    Hide,
}

impl BlogStoryExcerpt {
    pub const ALL: [Self; 2] = [Self::Show, Self::Hide];

    pub const fn marker(self) -> &'static str {
        match self {
            Self::Show => "show",
            Self::Hide => "hide",
        }
    }

    pub fn from_attribute(value: Option<&str>) -> Self {
        if value == Some("hide") {
            Self::Hide
        } else {
            Self::Show
        }
    }

    pub const fn is_hidden(self) -> bool {
        matches!(self, Self::Hide)
    }
}

/// Presentation of the featured story; the article and its image stay unchanged.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum BlogFeaturedLayout {
    #[default]
    Split,
    Wide,
}

impl BlogFeaturedLayout {
    pub const ALL: [Self; 2] = [Self::Split, Self::Wide];

    pub const fn marker(self) -> &'static str {
        match self {
            Self::Split => "split",
            Self::Wide => "wide",
        }
    }

    pub fn from_attribute(value: Option<&str>) -> Self {
        if value == Some("wide") {
            Self::Wide
        } else {
            Self::Split
        }
    }

    pub const fn is_wide(self) -> bool {
        matches!(self, Self::Wide)
    }
}

/// Presentation of the homepage's recent cards, independent of archive layouts.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum BlogLatestLayout {
    #[default]
    Grid,
    List,
}

impl BlogLatestLayout {
    pub const ALL: [Self; 2] = [Self::Grid, Self::List];

    pub const fn marker(self) -> &'static str {
        match self {
            Self::Grid => "grid",
            Self::List => "list",
        }
    }

    pub fn from_attribute(value: Option<&str>) -> Self {
        if value == Some("list") {
            Self::List
        } else {
            Self::Grid
        }
    }

    pub const fn is_list(self) -> bool {
        matches!(self, Self::List)
    }
}

/// Presentation only: neither the article corpus nor its publication date changes.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum BlogStoryByline {
    #[default]
    Both,
    Author,
    Date,
    Hidden,
}

impl BlogStoryByline {
    pub const ALL: [Self; 4] = [Self::Both, Self::Author, Self::Date, Self::Hidden];

    pub const fn marker(self) -> &'static str {
        match self {
            Self::Both => "both",
            Self::Author => "author",
            Self::Date => "date",
            Self::Hidden => "hidden",
        }
    }

    pub fn from_attribute(value: Option<&str>) -> Self {
        match value {
            Some("author") => Self::Author,
            Some("date") => Self::Date,
            Some("hidden") => Self::Hidden,
            _ => Self::Both,
        }
    }

    pub const fn show_author(self) -> bool {
        matches!(self, Self::Both | Self::Author)
    }

    pub const fn show_date(self) -> bool {
        matches!(self, Self::Both | Self::Date)
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum BlogFeaturedSource {
    #[default]
    Auto,
    Pinned,
}

impl BlogFeaturedSource {
    pub const fn marker(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Pinned => "pinned",
        }
    }

    pub fn from_attribute(value: Option<&str>) -> Self {
        match value {
            Some("pinned") => Self::Pinned,
            _ => Self::Auto,
        }
    }

    pub const fn pinned_only(self) -> bool {
        matches!(self, Self::Pinned)
    }
}

pub const BLOG_CATEGORY_DEPTH_ATTRIBUTE: &str = "data-rustok-blog-category-depth";
pub const BLOG_CATEGORY_LIMIT_ATTRIBUTE: &str = "data-rustok-blog-category-limit";
pub const BLOG_CATEGORY_CONTENT_ATTRIBUTE: &str = "data-rustok-blog-category-content";

/// Whether empty categories are included in the editorial directory.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum BlogCategoryContent {
    #[default]
    All,
    Published,
}

impl BlogCategoryContent {
    pub const ALL: [Self; 2] = [Self::All, Self::Published];

    pub fn from_attribute(value: Option<&str>) -> Self {
        if value == Some("published") {
            Self::Published
        } else {
            Self::All
        }
    }

    pub const fn marker(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Published => "published",
        }
    }

    pub const fn published_only(self) -> bool {
        matches!(self, Self::Published)
    }
}

/// A presentation limit applied after the Blog owner resolves category depth.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum BlogCategoryLimit {
    #[default]
    All,
    Three,
    Six,
    Nine,
}

impl BlogCategoryLimit {
    pub const ALL: [Self; 4] = [Self::All, Self::Three, Self::Six, Self::Nine];

    pub fn from_attribute(value: Option<&str>) -> Self {
        match value {
            Some("3") => Self::Three,
            Some("6") => Self::Six,
            Some("9") => Self::Nine,
            _ => Self::All,
        }
    }

    pub const fn marker(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Three => "3",
            Self::Six => "6",
            Self::Nine => "9",
        }
    }

    pub const fn count(self) -> Option<usize> {
        match self {
            Self::All => None,
            Self::Three => Some(3),
            Self::Six => Some(6),
            Self::Nine => Some(9),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum BlogCategoryDepth {
    #[default]
    All,
    Roots,
}

impl BlogCategoryDepth {
    pub const fn marker(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Roots => "roots",
        }
    }

    pub fn from_attribute(value: Option<&str>) -> Self {
        match value {
            Some("roots") => Self::Roots,
            _ => Self::All,
        }
    }

    pub const fn root_only(self) -> bool {
        matches!(self, Self::Roots)
    }
}

/// Bounded by the editorial feed (six published posts with one reserved
/// when a featured slot is present). Existing and unknown settings are Auto.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum BlogLatestLimit {
    #[default]
    Auto,
    One,
    Two,
    Three,
    Four,
    Five,
}

impl BlogLatestLimit {
    pub const ALL: [Self; 6] = [
        Self::Auto,
        Self::One,
        Self::Two,
        Self::Three,
        Self::Four,
        Self::Five,
    ];

    pub const fn marker(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::One => "1",
            Self::Two => "2",
            Self::Three => "3",
            Self::Four => "4",
            Self::Five => "5",
        }
    }

    pub const fn count(self) -> Option<usize> {
        match self {
            Self::Auto => None,
            Self::One => Some(1),
            Self::Two => Some(2),
            Self::Three => Some(3),
            Self::Four => Some(4),
            Self::Five => Some(5),
        }
    }

    pub fn from_attribute(value: Option<&str>) -> Self {
        value
            .and_then(|value| Self::ALL.into_iter().find(|limit| limit.marker() == value))
            .unwrap_or_default()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BlogEditorialSlot {
    Featured,
    Categories,
    Latest,
    Search,
    Rss,
    Tags,
    Archive,
}

impl BlogEditorialSlot {
    pub const ALL: [Self; 7] = [
        Self::Featured,
        Self::Categories,
        Self::Latest,
        Self::Search,
        Self::Rss,
        Self::Tags,
        Self::Archive,
    ];

    pub const fn marker(self) -> &'static str {
        match self {
            Self::Featured => "featured-v1",
            Self::Categories => "categories-v1",
            Self::Latest => "latest-v1",
            Self::Search => "search-v1",
            Self::Rss => "rss-v1",
            Self::Tags => "tags-v1",
            Self::Archive => "archive-v1",
        }
    }

    pub fn from_marker(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|slot| slot.marker() == value)
    }

    pub const fn default_title(self) -> &'static str {
        match self {
            Self::Featured => "Editor’s pick",
            Self::Categories => "Explore categories",
            Self::Latest => "Latest articles",
            Self::Search => "Search the blog",
            Self::Rss => "Subscribe via RSS",
            Self::Tags => "Blog tags",
            Self::Archive => "All articles",
        }
    }

    /// One editable section definition for the starter and the Pages palette.
    /// Omit IDs for a palette block so Fly can allocate fresh component identities.
    pub fn section(self, id: Option<&str>, title: &str) -> fly::ComponentNode {
        use fly::{ComponentChildren, ComponentNode, ComponentObject};
        use serde_json::{Map, Value, json};

        let heading = ComponentNode::Object(Box::new(ComponentObject {
            id: id.map(|id| format!("{id}-title")),
            component_type: Some("heading".to_owned()),
            tag_name: Some("h2".to_owned()),
            style: Some(json!({ "font-size": "clamp(22px, 4vw, 34px)", "margin": "0 0 16px" })),
            extensions: Map::from_iter([("content".to_owned(), Value::String(title.to_owned()))]),
            ..Default::default()
        }));
        let slot = self.placeholder(id.map(|id| format!("{id}-data")), title);
        ComponentNode::Object(Box::new(ComponentObject {
            id: id.map(str::to_owned),
            component_type: Some("section".to_owned()),
            tag_name: Some("section".to_owned()),
            style: Some(json!({ "padding": "clamp(20px, 4vw, 52px) 0" })),
            extensions: Map::from_iter([("name".to_owned(), Value::String(title.to_owned()))]),
            components: ComponentChildren::Nodes(vec![heading, slot]),
            ..Default::default()
        }))
    }

    fn placeholder(self, id: Option<String>, name: &str) -> fly::ComponentNode {
        fly::ComponentNode::Object(Box::new(fly::ComponentObject {
            id,
            component_type: Some("container".to_owned()),
            tag_name: Some("div".to_owned()),
            attributes: serde_json::Map::from_iter([(
                BLOG_EDITORIAL_ATTRIBUTE.to_owned(),
                serde_json::Value::String(self.marker().to_owned()),
            )]),
            extensions: serde_json::Map::from_iter([(
                "name".to_owned(),
                serde_json::Value::String(name.to_owned()),
            )]),
            ..Default::default()
        }))
    }
}
