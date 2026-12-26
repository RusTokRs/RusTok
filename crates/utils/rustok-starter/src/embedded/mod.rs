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
    default_starter_for_enabled_modules(&[
        "pages".into(),
        "page_builder".into(),
        "blog".into(),
        "forum".into(),
        "taxonomy".into(),
        "navigation".into(),
    ])
}

/// Project the built-in pack onto the effective module composition. This is
/// strictly subtractive: it cannot activate a module or change caller-authored
/// blueprints. The caller supplies the reviewed, tenant-authorized enablement.
pub fn default_starter_for_enabled_modules(enabled: &[String]) -> StarterBlueprint {
    let has = |slug: &str| enabled.iter().any(|module| module == slug);
    let pages = cfg!(feature = "mod-pages") && has("pages") && has("page_builder");
    let blog = cfg!(feature = "mod-blog") && has("blog") && has("taxonomy");
    let forum = cfg!(feature = "mod-forum") && has("forum") && has("taxonomy");
    let navigation = cfg!(feature = "mod-navigation") && has("navigation");
    let mut blueprint = default_starter();
    if !forum {
        blueprint.content.forum = None;
    }
    if !blog {
        blueprint.content.blog = None;
        blueprint.content.taxonomy = None;
    }
    if !pages {
        blueprint.content.pages = None;
    }
    if !navigation {
        blueprint.content.navigation = None;
    }
    let available_link = |href: &str| {
        // Localized Fly links and language-neutral Navigation entries point
        // to the same owner. Prune both forms when that owner is absent.
        let route = href
            .strip_prefix('/')
            .and_then(|path| path.split_once('/'))
            .filter(|(locale, route)| {
                route.starts_with("modules/")
                    && rustok_api::normalize_locale_tag(locale).as_deref() == Some(*locale)
            })
            .and_then(|(locale, _)| href.strip_prefix('/')?.strip_prefix(locale))
            .unwrap_or(href);
        match route {
            "/" => pages,
            "/modules/forum" => forum,
            "/modules/blog" => blog,
            _ => true,
        }
    };
    if let Some(pages) = &mut blueprint.content.pages {
        for page in pages {
            filter_unavailable_links(&mut page.body.document, &available_link);
            for translation in page.translations.values_mut() {
                filter_unavailable_links(&mut translation.body.document, &available_link);
            }
        }
    }
    if let Some(navigation) = &mut blueprint.content.navigation {
        for menu in &mut navigation.menus {
            menu.items.retain(|item| available_link(&item.url));
        }
        navigation.menus.retain(|menu| !menu.items.is_empty());
        if navigation.menus.is_empty() {
            blueprint.content.navigation = None;
        }
    }
    blueprint
}

// Built-in only: user-authored blueprints are not rewritten.
fn filter_unavailable_links(value: &mut serde_json::Value, available: &impl Fn(&str) -> bool) {
    match value {
        serde_json::Value::Array(items) => {
            items.retain(|item| {
                item.pointer("/attributes/href")
                    .and_then(serde_json::Value::as_str)
                    .is_none_or(available)
            });
            for item in items {
                filter_unavailable_links(item, available);
            }
        }
        serde_json::Value::Object(fields) => {
            for field in fields.values_mut() {
                filter_unavailable_links(field, available);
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
                && cfg!(any(
                    feature = "mod-pages",
                    feature = "mod-blog",
                    feature = "mod-forum"
                ))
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
    fn core_or_digital_without_content_owners_imports_no_content() {
        for enabled in [
            vec!["auth".into(), "tenant".into()],
            vec!["digital_keys".into(), "accounting".into()],
        ] {
            let content = default_starter_for_enabled_modules(&enabled).content;
            assert!(content.pages.is_none());
            assert!(content.taxonomy.is_none());
            assert!(content.blog.is_none());
            assert!(content.forum.is_none());
            assert!(content.navigation.is_none());
        }
    }

    #[test]
    fn partial_selection_never_resurrects_disabled_sections_or_links() {
        let enabled = ["pages", "page_builder", "navigation"].map(str::to_owned);
        let content = default_starter_for_enabled_modules(&enabled).content;
        assert!(content.blog.is_none());
        assert!(content.taxonomy.is_none());
        assert!(content.forum.is_none());
        if let Some(pages) = content.pages {
            for page in pages {
                for body in std::iter::once(page.body)
                    .chain(page.translations.into_values().map(|entry| entry.body))
                {
                    let json = body.document.to_string();
                    assert!(!json.contains("/modules/blog"));
                    assert!(!json.contains("/modules/forum"));
                }
            }
        }
        if let Some(navigation) = content.navigation {
            assert!(
                navigation
                    .menus
                    .iter()
                    .flat_map(|menu| &menu.items)
                    .all(|item| item.url == "/")
            );
        }
    }

    #[test]
    #[cfg(feature = "mod-pages")]
    fn localized_landing_links_follow_selected_section_owners() {
        for (selected, other, compiled) in [
            ("blog", "forum", cfg!(feature = "mod-blog")),
            ("forum", "blog", cfg!(feature = "mod-forum")),
        ] {
            let enabled = ["pages", "page_builder", "taxonomy", selected].map(str::to_owned);
            let blueprint = default_starter_for_enabled_modules(&enabled);
            for page in blueprint.content.pages.expect("starter page") {
                for (locale, body) in std::iter::once((blueprint.locale.as_str(), &page.body))
                    .chain(
                        page.translations
                            .iter()
                            .map(|(locale, translation)| (locale.as_str(), &translation.body)),
                    )
                {
                    let json = body.document.to_string();
                    let expected = format!("/{locale}/modules/{selected}");
                    assert_eq!(json.contains(&expected), compiled);
                    assert!(!json.contains(&format!("/modules/{other}")));
                }
            }
        }
    }

    #[test]
    #[cfg(feature = "mod-pages")]
    fn embedded_landing_and_partial_selection_pass_static_publish_policy() {
        use rustok_page_builder_ports::static_landing::PageBuilderStaticLandingPort;
        // Validate the exact authored documents, including the variant after
        // removing links for disabled owners. This is the same sanitizer
        // invoked by reviewed Pages publication, not a schema-only check.
        let partial = ["pages", "page_builder", "navigation"].map(str::to_owned);
        for blueprint in [
            default_starter(),
            default_starter_for_enabled_modules(&partial),
        ] {
            let pages = blueprint.content.pages.expect("starter page");
            for page in pages {
                for (locale, body) in std::iter::once((blueprint.locale.as_str(), &page.body))
                    .chain(
                        page.translations
                            .iter()
                            .map(|(locale, translation)| (locale.as_str(), &translation.body)),
                    )
                {
                    rustok_page_builder::static_landing::PageBuilderStaticLandingEngine
                        .sanitize_static_landing_project(&body.document)
                        .unwrap_or_else(|error| {
                            panic!("starter page {} ({locale}): {error:?}", page.slug)
                        });
                }
            }
        }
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
