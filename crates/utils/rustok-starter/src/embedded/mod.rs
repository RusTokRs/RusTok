use crate::model::StarterBlueprint;

const DEFAULT_STARTER_JSON: &str = include_str!("default_starter.json");

/// Returns the embedded canonical default starter blueprint.
pub fn default_starter() -> StarterBlueprint {
    // INVARIANT: embedded default_starter.json must be valid according to StarterBlueprint schema
    serde_json::from_str(DEFAULT_STARTER_JSON).unwrap_or_default()
}

/// Built-in seed content supported by this binary. User-authored blueprints are
/// not rewritten; the importer rejects sections for unavailable drivers.
pub fn default_starter_for_build() -> StarterBlueprint {
    let mut blueprint = default_starter();
    if !cfg!(feature = "mod-forum") {
        blueprint.content.forum = None;
    }
    if !cfg!(feature = "mod-blog") {
        blueprint.content.blog = None;
        blueprint.content.taxonomy = None;
    }
    if !cfg!(feature = "mod-pages") {
        blueprint.content.pages = None;
    }
    if !cfg!(feature = "mod-navigation") {
        blueprint.content.navigation = None;
    }
    if let Some(pages) = &mut blueprint.content.pages {
        for page in pages {
            filter_unavailable_links(&mut page.body.document);
            for translation in page.translations.values_mut() {
                filter_unavailable_links(&mut translation.body.document);
            }
        }
    }
    if let Some(navigation) = &mut blueprint.content.navigation {
        for menu in &mut navigation.menus {
            menu.items.retain(|item| match item.url.as_str() {
                "/" => cfg!(feature = "mod-pages"),
                "/modules/forum" => cfg!(feature = "mod-forum"),
                "/modules/blog" => cfg!(feature = "mod-blog"),
                _ => true,
            });
        }
    }
    blueprint
}

// Built-in only: user-authored blueprints are not rewritten.
fn filter_unavailable_links(value: &mut serde_json::Value) {
    match value {
        serde_json::Value::Array(items) => {
            items.retain(|item| {
                match item
                    .pointer("/attributes/href")
                    .and_then(serde_json::Value::as_str)
                {
                    Some("/modules/blog") => cfg!(feature = "mod-blog"),
                    Some("/modules/forum") => cfg!(feature = "mod-forum"),
                    _ => true,
                }
            });
            for item in items {
                filter_unavailable_links(item);
            }
        }
        serde_json::Value::Object(fields) => {
            for field in fields.values_mut() {
                filter_unavailable_links(field);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_import_selection_matches_compiled_drivers() {
        let blueprint = default_starter_for_build();
        assert_eq!(
            blueprint.content.forum.is_some(),
            cfg!(feature = "mod-forum")
        );
        assert_eq!(
            blueprint.content.pages.is_some(),
            cfg!(feature = "mod-pages")
        );
        assert_eq!(
            blueprint.content.navigation.is_some(),
            cfg!(feature = "mod-navigation")
        );
        if let Some(navigation) = blueprint.content.navigation.as_ref() {
            for (link, enabled) in [
                ("/", cfg!(feature = "mod-pages")),
                ("/modules/forum", cfg!(feature = "mod-forum")),
                ("/modules/blog", cfg!(feature = "mod-blog")),
            ] {
                let present = navigation
                    .menus
                    .iter()
                    .flat_map(|menu| &menu.items)
                    .any(|item| item.url == link);
                assert_eq!(present, enabled);
            }
        }
        assert_eq!(blueprint.content.blog.is_some(), cfg!(feature = "mod-blog"));
        assert_eq!(
            blueprint.content.taxonomy.is_some(),
            cfg!(feature = "mod-blog"),
        );
    }

    #[test]
    fn parses_embedded_default_starter() {
        let blueprint = default_starter();
        assert_eq!(blueprint.id, "default-starter");
        assert_eq!(blueprint.schema_version, "1.0");
        assert_eq!(blueprint.locale, "ru");

        let content = blueprint.content;
        let taxonomy = content.taxonomy.expect("taxonomy should be present");
        assert_eq!(taxonomy.categories.len(), 3);
        assert_eq!(taxonomy.tags.len(), 6);

        let pages = content.pages.expect("pages should be present");
        assert_eq!(pages.len(), 1);
        assert_eq!(pages[0].slug, "home");
        assert!(pages[0].assign_as_homepage);
        assert!(pages[0].translations.contains_key("en"));

        let blog = content.blog.expect("blog should be present");
        assert_eq!(blog.posts.len(), 5);

        let forum = content.forum.expect("forum should be present");
        assert_eq!(forum.categories.len(), 4);
        assert_eq!(forum.topics.len(), 4);

        let navigation = content.navigation.expect("navigation should be present");
        assert_eq!(navigation.menus.len(), 1);
        assert_eq!(navigation.menus[0].items.len(), 3);
    }
}
