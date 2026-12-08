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
    let blueprint = default_starter();
    #[cfg(not(feature = "mod-forum"))]
    let blueprint = {
        let mut blueprint = blueprint;
        blueprint.content.forum = None;
        if let Some(navigation) = &mut blueprint.content.navigation {
            for menu in &mut navigation.menus {
                menu.items.retain(|item| item.url != "/modules/forum");
            }
        }
        blueprint
    };
    blueprint
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_import_selection_matches_forum_driver() {
        let blueprint = default_starter_for_build();
        assert_eq!(
            blueprint.content.forum.is_some(),
            cfg!(feature = "mod-forum")
        );
        let has_forum_menu_link = blueprint
            .content
            .navigation
            .unwrap()
            .menus
            .iter()
            .flat_map(|menu| &menu.items)
            .any(|item| item.url == "/modules/forum");
        assert_eq!(has_forum_menu_link, cfg!(feature = "mod-forum"));
        assert!(blueprint.content.blog.is_some());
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
