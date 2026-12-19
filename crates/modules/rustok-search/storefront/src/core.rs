pub use rustok_ui_core::{normalize_ui_text as optional_text, parse_ui_csv as parse_csv};

use crate::model::{
    SearchFacetGroup, SearchFilterPreset, SearchPreviewFilters, SearchPreviewPayload,
    SearchSuggestion,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchRouteFilters {
    pub channel_id: Option<String>,
    pub entity_types: Vec<String>,
    pub source_modules: Vec<String>,
    pub statuses: Vec<String>,
    pub category_ids: Vec<String>,
    pub attribute_code: Option<String>,
    pub attribute_values: Vec<String>,
    pub attribute_min: Option<String>,
    pub attribute_max: Option<String>,
    pub sort_attribute_code: Option<String>,
    pub sort_desc: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SearchRouteFilterQuery {
    pub channel_id: Option<String>,
    pub entity_types: Option<String>,
    pub source_modules: Option<String>,
    pub statuses: Option<String>,
    pub category_ids: Option<String>,
    pub attribute_code: Option<String>,
    pub attribute_values: Option<String>,
    pub attribute_min: Option<String>,
    pub attribute_max: Option<String>,
    pub sort_attribute_code: Option<String>,
    pub sort_desc: Option<String>,
}

pub fn parse_search_route_filters(query: SearchRouteFilterQuery) -> SearchRouteFilters {
    SearchRouteFilters {
        channel_id: optional_text(query.channel_id.as_deref().unwrap_or_default()),
        entity_types: parse_csv(query.entity_types.as_deref().unwrap_or_default()),
        source_modules: parse_csv(query.source_modules.as_deref().unwrap_or_default()),
        statuses: parse_csv(query.statuses.as_deref().unwrap_or_default()),
        category_ids: parse_csv(query.category_ids.as_deref().unwrap_or_default()),
        attribute_code: optional_text(query.attribute_code.as_deref().unwrap_or_default()),
        attribute_values: parse_csv(query.attribute_values.as_deref().unwrap_or_default()),
        attribute_min: optional_text(query.attribute_min.as_deref().unwrap_or_default()),
        attribute_max: optional_text(query.attribute_max.as_deref().unwrap_or_default()),
        sort_attribute_code: optional_text(
            query.sort_attribute_code.as_deref().unwrap_or_default(),
        ),
        sort_desc: matches!(
            query
                .sort_desc
                .as_deref()
                .unwrap_or_default()
                .trim()
                .to_ascii_lowercase()
                .as_str(),
            "1" | "true" | "desc"
        ),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StorefrontSearchFetchRequest {
    pub query: String,
    pub locale: Option<String>,
    pub preset_key: Option<String>,
    pub filters: SearchPreviewFilters,
}

pub fn search_preview_filters_from_route(
    route_filters: SearchRouteFilters,
) -> SearchPreviewFilters {
    let attribute_filters = route_filters
        .attribute_code
        .map(|attribute_code| {
            vec![crate::model::SearchAttributeFilter {
                attribute_code,
                values: route_filters.attribute_values,
                min: route_filters.attribute_min,
                max: route_filters.attribute_max,
            }]
        })
        .unwrap_or_default();

    SearchPreviewFilters {
        channel_id: route_filters.channel_id,
        entity_types: route_filters.entity_types,
        source_modules: route_filters.source_modules,
        statuses: route_filters.statuses,
        category_ids: route_filters.category_ids,
        attribute_filters,
        sort_attribute_code: route_filters.sort_attribute_code,
        sort_desc: route_filters.sort_desc,
    }
}

pub fn build_storefront_search_fetch_request(
    query: &str,
    locale: Option<String>,
    preset_key: &str,
    filters: SearchPreviewFilters,
) -> Option<StorefrontSearchFetchRequest> {
    normalized_search_query(query).map(|query| StorefrontSearchFetchRequest {
        query,
        locale,
        preset_key: optional_text(preset_key),
        filters,
    })
}

pub fn facet_display_name(raw_name: &str) -> String {
    raw_name.replace('_', " ")
}

pub fn facet_bucket_label(value: &str, count: u64) -> String {
    format!("{} ({})", value, count)
}

pub fn facet_bucket_display_label(value: &str, label: Option<&str>, count: u64) -> String {
    facet_bucket_label(
        label.filter(|label| !label.is_empty()).unwrap_or(value),
        count,
    )
}

pub fn snippet_or_fallback(snippet: Option<String>, fallback: &str) -> String {
    snippet.unwrap_or_else(|| fallback.to_string())
}

pub fn score_label(score: f64) -> String {
    format!("score {:.3}", score)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_csv_trims_and_skips_empty_segments() {
        assert_eq!(
            parse_csv(" products, blog ,, pages "),
            vec![
                "products".to_string(),
                "blog".to_string(),
                "pages".to_string()
            ]
        );
    }

    #[test]
    fn optional_text_returns_none_for_blank() {
        assert_eq!(
            optional_text(
                "   
	"
            ),
            None
        );
    }

    #[test]
    fn optional_text_returns_trimmed_value() {
        assert_eq!(optional_text("  abc  "), Some("abc".to_string()));
    }

    #[test]
    fn formatting_helpers_are_stable() {
        assert_eq!(facet_display_name("source_module"), "source module");
        assert_eq!(facet_bucket_label("product", 42), "product (42)");
        assert_eq!(
            facet_bucket_display_label("product", Some("Товар"), 42),
            "Товар (42)"
        );
        assert_eq!(score_label(0.12345), "score 0.123");
        assert_eq!(
            snippet_or_fallback(None, "fallback"),
            "fallback".to_string()
        );
        assert_eq!(
            error_with_context("load failed", "timeout"),
            "load failed: timeout"
        );
    }

    #[test]
    fn parse_search_route_filters_handles_missing_and_csv_values() {
        let parsed = parse_search_route_filters(SearchRouteFilterQuery {
            channel_id: Some("a0f903ea-7bd8-4e01-ae11-4fc58faac647".to_string()),
            entity_types: Some(" product , pages ".to_string()),
            source_modules: None,
            statuses: Some(" published, draft ,".to_string()),
            category_ids: Some("9d76985c-7500-4ad7-a101-860b8f40d5a0".to_string()),
            attribute_code: Some("color".to_string()),
            attribute_values: Some("red,blue".to_string()),
            attribute_min: None,
            attribute_max: None,
            sort_attribute_code: Some("price".to_string()),
            sort_desc: Some("desc".to_string()),
        });

        assert_eq!(
            parsed,
            SearchRouteFilters {
                channel_id: Some("a0f903ea-7bd8-4e01-ae11-4fc58faac647".to_string()),
                entity_types: vec!["product".to_string(), "pages".to_string()],
                source_modules: Vec::new(),
                statuses: vec!["published".to_string(), "draft".to_string()],
                category_ids: vec!["9d76985c-7500-4ad7-a101-860b8f40d5a0".to_string()],
                attribute_code: Some("color".to_string()),
                attribute_values: vec!["red".to_string(), "blue".to_string()],
                attribute_min: None,
                attribute_max: None,
                sort_attribute_code: Some("price".to_string()),
                sort_desc: true,
            }
        );

        let filters = search_preview_filters_from_route(parsed);
        assert_eq!(
            filters.entity_types,
            vec!["product".to_string(), "pages".to_string()]
        );
        assert!(filters.source_modules.is_empty());
        assert_eq!(
            filters.statuses,
            vec!["published".to_string(), "draft".to_string()]
        );
        assert_eq!(
            filters.category_ids,
            vec!["9d76985c-7500-4ad7-a101-860b8f40d5a0".to_string()]
        );
        assert_eq!(filters.sort_attribute_code, Some("price".to_string()));
        assert!(filters.sort_desc);
        assert_eq!(filters.attribute_filters.len(), 1);
        assert_eq!(filters.attribute_filters[0].attribute_code, "color");
    }

    #[test]
    fn storefront_search_fetch_request_normalizes_payload_policy() {
        let filters = SearchPreviewFilters {
            entity_types: vec!["product".to_string()],
            source_modules: Vec::new(),
            statuses: vec!["published".to_string()],
            ..SearchPreviewFilters::default()
        };

        assert_eq!(
            build_storefront_search_fetch_request(
                "   ",
                Some("ru".to_string()),
                "featured",
                filters.clone()
            ),
            None
        );

        let request = build_storefront_search_fetch_request(
            "  boots  ",
            Some("ru".to_string()),
            " featured ",
            filters,
        )
        .expect("non-empty query should build request");

        assert_eq!(request.query, "boots");
        assert_eq!(request.locale, Some("ru".to_string()));
        assert_eq!(request.preset_key, Some("featured".to_string()));
        assert_eq!(request.filters.entity_types, vec!["product".to_string()]);
        assert_eq!(request.filters.statuses, vec!["published".to_string()]);
    }

    #[test]
    fn query_normalization_helpers_are_consistent() {
        assert_eq!(normalized_search_query("   "), None);
        assert_eq!(
            normalized_search_query("  phone  "),
            Some("phone".to_string())
        );
        assert_eq!(suggestion_query(" a ", 2), None);
        assert_eq!(suggestion_query("  rustok ", 2), Some("rustok".to_string()));
        assert_eq!(
            build_storefront_suggestion_fetch_request(" a ", Some("ru".to_string())),
            None
        );
        assert_eq!(
            build_storefront_suggestion_fetch_request("  rustok ", Some("ru".to_string())),
            Some(StorefrontSuggestionFetchRequest {
                query: "rustok".to_string(),
                locale: Some("ru".to_string()),
            })
        );
        assert_eq!(
            suggestion_kind_with_locale("document", Some("ru")),
            "document • ru".to_string()
        );
        assert_eq!(
            suggestion_kind_with_locale("query", None),
            "query".to_string()
        );
        assert_eq!(locale_or_all(None), "all".to_string());
        assert_eq!(
            applied_preset_or_selected(Some("featured".to_string()), "", "none"),
            "featured".to_string()
        );
        assert_eq!(
            applied_preset_or_selected(None, "manual", "none"),
            "manual".to_string()
        );
        assert_eq!(
            applied_preset_or_selected(None, "", "none"),
            "none".to_string()
        );
        assert_eq!(
            render_results_summary(
                "{count} results in {took_ms}ms via {engine}/{ranking_profile}",
                10,
                34,
                "pg",
                "default",
            ),
            "10 results in 34ms via pg/default".to_string()
        );
        assert_eq!(
            render_locale_label("locale: {locale}", "ru"),
            "locale: ru".to_string()
        );
        assert_eq!(
            render_preset_label("preset: {preset}", "featured"),
            "preset: featured".to_string()
        );
        assert!(is_document_suggestion("document"));
        assert_eq!(
            suggestion_action_label("document", "Open", "Search"),
            "Open".to_string()
        );
        assert_eq!(
            suggestion_action_label("query", "Open", "Search"),
            "Search".to_string()
        );
        assert_eq!(next_preset_selection("featured", "featured"), "");
        assert_eq!(next_preset_selection("", "featured"), "featured");
    }

    #[test]
    fn native_search_navigation_preserves_unedited_scope_without_duplicate_fields() {
        let route = rustok_ui_core::UiRouteContext {
            locale: Some("fr-CA".into()),
            query: std::collections::BTreeMap::from([
                ("q".into(), "old".into()),
                ("preset".into(), "featured".into()),
                ("category_ids".into(), "one".into()),
                ("sort_desc".into(), "true".into()),
                ("source_modules".into(), "blog".into()),
                ("custom".into(), "".into()),
            ]),
            ..Default::default()
        };
        assert_eq!(
            retained_search_form_pairs(&route.query),
            [
                ("custom".to_string(), "".to_string()),
                ("source_modules".to_string(), "blog".to_string())
            ]
        );
        let href = search_suggestion_href(
            &route,
            SearchSuggestionNavigation::SearchQuery("a & b".into()),
        )
        .unwrap();
        assert_eq!(
            href,
            "/fr-CA/modules/search?category_ids=one&custom=&q=a+%26+b&sort_desc=true&source_modules=blog"
        );
        assert!(
            search_suggestion_href(
                &route,
                SearchSuggestionNavigation::SearchQuery("x".repeat(16 * 1024))
            )
            .is_none()
        );
    }

    #[test]
    fn storefront_search_route_intent_normalizes_query_params() {
        assert_eq!(
            build_storefront_search_route_intent("  boots  ", Some(" featured ")),
            StorefrontSearchRouteIntent {
                query: Some("boots".to_string()),
                preset_key: Some("featured".to_string()),
            }
        );
        assert_eq!(
            build_storefront_search_route_intent("   ", Some("   ")),
            StorefrontSearchRouteIntent {
                query: None,
                preset_key: None,
            }
        );
        assert_eq!(
            build_storefront_search_route_intent(" coats ", None),
            StorefrontSearchRouteIntent {
                query: Some("coats".to_string()),
                preset_key: None,
            }
        );
    }

    #[test]
    fn search_results_view_model_prepares_render_ready_fields() {
        let payload = SearchPreviewPayload {
            query_log_id: Some("log-1".to_string()),
            preset_key: None,
            items: vec![crate::model::SearchPreviewResultItem {
                id: "doc-1".to_string(),
                entity_type: "product".to_string(),
                source_module: "catalog".to_string(),
                title: "Boots".to_string(),
                snippet: None,
                score: 0.98765,
                locale: Some("ru".to_string()),
                url: Some("/products/boots".to_string()),
                payload: "{}".to_string(),
            }],
            total: 1,
            took_ms: 12,
            engine: "postgres".to_string(),
            ranking_profile: "balanced".to_string(),
            facets: vec![SearchFacetGroup {
                name: "entity_type".to_string(),
                buckets: vec![crate::model::SearchFacetBucket {
                    value: "product".to_string(),
                    label: None,
                    count: 2,
                }],
            }],
        };
        let labels = SearchResultsLabels {
            summary_template: "{count} results in {took_ms}ms via {engine}/{ranking_profile}"
                .to_string(),
            preset_template: "preset: {preset}".to_string(),
            none_label: "none".to_string(),
            locale_template: "locale: {locale}".to_string(),
            query_label: "Query".to_string(),
            no_snippet: "No snippet returned.".to_string(),
            no_target_label: "No target".to_string(),
            open_result_label: "Open result".to_string(),
            no_results_title: "No results".to_string(),
            no_results_body: "Try again".to_string(),
            engine_title: "Engine".to_string(),
            engine_body: "Uses FTS".to_string(),
            facet_title: "Facets".to_string(),
            facet_body: "Facet details".to_string(),
        };

        let view_model = build_search_results_view_model(payload, "manual", "boots", &labels);

        assert_eq!(view_model.header.query_label, "Query");
        assert_eq!(view_model.header.query, "boots");
        assert_eq!(
            view_model.header.summary,
            "1 results in 12ms via postgres/balanced"
        );
        assert_eq!(view_model.header.preset, "preset: manual");
        assert_eq!(view_model.header.locale, "locale: ru");
        assert!(view_model.has_items);
        assert_eq!(view_model.items[0].id, "doc-1");
        assert_eq!(view_model.items[0].source_label, "product | catalog");
        assert_eq!(view_model.items[0].score_label, "score 0.988");
        assert_eq!(view_model.items[0].snippet, "No snippet returned.");
        assert_eq!(
            view_model.items[0].action,
            SearchResultActionViewModel::Open {
                label: "Open result".to_string(),
                href: "/products/boots".to_string(),
                query_log_id: Some("log-1".to_string()),
                document_id: "doc-1".to_string(),
                position: 1,
            }
        );
        assert_eq!(view_model.facets.len(), 1);
        assert_eq!(view_model.facets[0].display_name, "entity type");
        assert_eq!(view_model.facets[0].buckets[0].label, "product (2)");
        assert_eq!(view_model.no_results_empty_state.title, "No results");
        assert_eq!(view_model.feature_cards.len(), 2);
        assert_eq!(view_model.feature_cards[0].title, "Engine");
    }

    #[test]
    fn search_suggestion_view_models_prepare_labels_and_navigation() {
        let suggestions = vec![
            crate::model::SearchSuggestion {
                text: "Boots".to_string(),
                kind: "document".to_string(),
                document_id: Some("doc-1".to_string()),
                entity_type: Some("product".to_string()),
                source_module: Some("catalog".to_string()),
                locale: Some("ru".to_string()),
                url: Some("/products/boots".to_string()),
                score: 0.9,
            },
            crate::model::SearchSuggestion {
                text: "sneakers".to_string(),
                kind: "query".to_string(),
                document_id: None,
                entity_type: None,
                source_module: None,
                locale: None,
                url: None,
                score: 0.8,
            },
            crate::model::SearchSuggestion {
                text: "Fallback document".to_string(),
                kind: "document".to_string(),
                document_id: Some("doc-2".to_string()),
                entity_type: Some("blog".to_string()),
                source_module: Some("blog".to_string()),
                locale: None,
                url: None,
                score: 0.7,
            },
        ];

        let view_models = build_search_suggestion_view_models(
            suggestions,
            &SearchSuggestionsLabels {
                open_label: "Open".to_string(),
                search_label: "Search".to_string(),
            },
        );

        assert_eq!(view_models.len(), 3);
        assert_eq!(view_models[0].text, "Boots");
        assert_eq!(view_models[0].kind_label, "document • ru");
        assert_eq!(view_models[0].action_label, "Open");
        assert_eq!(
            view_models[0].navigation,
            SearchSuggestionNavigation::Href("/products/boots".to_string())
        );
        assert_eq!(view_models[1].kind_label, "query");
        assert_eq!(view_models[1].action_label, "Search");
        assert_eq!(
            view_models[1].navigation,
            SearchSuggestionNavigation::SearchQuery("sneakers".to_string())
        );
        assert_eq!(
            view_models[2].navigation,
            SearchSuggestionNavigation::SearchQuery("Fallback document".to_string())
        );
    }

    #[test]
    fn preset_chip_view_models_prepare_state_and_next_selection() {
        let presets = vec![
            crate::model::SearchFilterPreset {
                key: "featured".to_string(),
                label: "Featured".to_string(),
                entity_types: vec!["product".to_string()],
                source_modules: Vec::new(),
                statuses: vec!["published".to_string()],
                ranking_profile: Some("default".to_string()),
            },
            crate::model::SearchFilterPreset {
                key: "content".to_string(),
                label: "Content".to_string(),
                entity_types: vec!["page".to_string()],
                source_modules: vec!["pages".to_string()],
                statuses: vec!["published".to_string()],
                ranking_profile: None,
            },
        ];

        let view_models = build_search_preset_chip_view_models(presets, "featured");

        assert_eq!(view_models.len(), 2);
        assert_eq!(view_models[0].key, "featured");
        assert_eq!(view_models[0].label, "Featured");
        assert!(view_models[0].is_selected);
        assert_eq!(view_models[0].class_name, PRESET_CHIP_SELECTED_CLASS);
        assert_eq!(view_models[0].next_selection, "");
        assert!(!view_models[1].is_selected);
        assert_eq!(view_models[1].class_name, PRESET_CHIP_IDLE_CLASS);
        assert_eq!(view_models[1].next_selection, "content");
        assert_eq!(
            preset_chip_class("content", "content"),
            PRESET_CHIP_SELECTED_CLASS
        );
        assert_eq!(preset_chip_class("", "content"), PRESET_CHIP_IDLE_CLASS);
    }

    #[test]
    fn facet_view_models_prepare_display_names_and_bucket_labels() {
        let facets = build_search_facet_view_models(vec![SearchFacetGroup {
            name: "source_module".to_string(),
            buckets: vec![
                crate::model::SearchFacetBucket {
                    value: "catalog".to_string(),
                    label: Some("Каталог".to_string()),
                    count: 7,
                },
                crate::model::SearchFacetBucket {
                    value: "pages".to_string(),
                    label: None,
                    count: 3,
                },
            ],
        }]);

        assert_eq!(facets.len(), 1);
        assert_eq!(facets[0].display_name, "source module");
        assert_eq!(facets[0].buckets[0].label, "Каталог (7)");
        assert_eq!(facets[0].buckets[1].label, "pages (3)");
    }

    #[test]
    fn result_action_view_model_prepares_open_and_no_target_states() {
        let labels = SearchResultsLabels {
            summary_template: String::new(),
            preset_template: String::new(),
            none_label: String::new(),
            locale_template: String::new(),
            query_label: String::new(),
            no_snippet: String::new(),
            no_target_label: "No target".to_string(),
            open_result_label: "Open result".to_string(),
            no_results_title: "No results".to_string(),
            no_results_body: "Try again".to_string(),
            engine_title: "Engine".to_string(),
            engine_body: "Uses FTS".to_string(),
            facet_title: "Facets".to_string(),
            facet_body: "Facet details".to_string(),
        };

        assert_eq!(
            build_search_result_action_view_model(
                Some("log-1".to_string()),
                "doc-1".to_string(),
                Some("/products/boots".to_string()),
                2,
                &labels,
            ),
            SearchResultActionViewModel::Open {
                label: "Open result".to_string(),
                href: "/products/boots".to_string(),
                query_log_id: Some("log-1".to_string()),
                document_id: "doc-1".to_string(),
                position: 2,
            }
        );
        assert_eq!(
            build_search_result_action_view_model(None, "doc-2".to_string(), None, 1, &labels),
            SearchResultActionViewModel::NoTarget {
                label: "No target".to_string(),
            }
        );
    }

    #[test]
    fn empty_state_and_feature_card_view_models_prepare_render_ready_copy() {
        let empty = build_search_empty_state_view_model(
            "No results".to_string(),
            "Try a different query".to_string(),
        );
        assert_eq!(empty.title, "No results");
        assert_eq!(empty.body, "Try a different query");

        let labels = SearchResultsLabels {
            summary_template: String::new(),
            preset_template: String::new(),
            none_label: String::new(),
            locale_template: String::new(),
            query_label: String::new(),
            no_snippet: String::new(),
            no_target_label: String::new(),
            open_result_label: String::new(),
            no_results_title: String::new(),
            no_results_body: String::new(),
            engine_title: "Engine".to_string(),
            engine_body: "Uses FTS".to_string(),
            facet_title: "Facet model".to_string(),
            facet_body: "Facet details".to_string(),
        };
        let cards = build_search_results_feature_cards(&labels);
        assert_eq!(cards.len(), 2);
        assert_eq!(cards[0].title, "Engine");
        assert_eq!(cards[0].body, "Uses FTS");
        assert_eq!(cards[1].title, "Facet model");
        assert_eq!(cards[1].body, "Facet details");
    }
}

pub fn entity_source_label(entity_type: &str, source_module: &str) -> String {
    format!("{} | {}", entity_type, source_module)
}

pub fn error_with_context(context: &str, error: &str) -> String {
    format!("{}: {}", context, error)
}

pub fn normalized_search_query(query: &str) -> Option<String> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StorefrontSearchRouteIntent {
    pub query: Option<String>,
    pub preset_key: Option<String>,
}

pub fn build_storefront_search_route_intent(
    query: &str,
    preset_key: Option<&str>,
) -> StorefrontSearchRouteIntent {
    StorefrontSearchRouteIntent {
        query: normalized_search_query(query),
        preset_key: preset_key.and_then(optional_text),
    }
}

/// GET forms replace the query string. Preserve selectors that are not
/// represented by editable form fields, including the header's source scope.
pub fn retained_search_form_pairs(
    query: &std::collections::BTreeMap<String, String>,
) -> Vec<(String, String)> {
    const FORM_FIELDS: &[&str] = &[
        "q",
        "preset",
        "channel_id",
        "category_ids",
        "attribute_code",
        "attribute_values",
        "attribute_min",
        "attribute_max",
        "sort_attribute_code",
        "sort_desc",
    ];
    query
        .iter()
        .filter(|(key, _)| !FORM_FIELDS.contains(&key.as_str()))
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect()
}

pub fn search_suggestion_href(
    route: &rustok_ui_core::UiRouteContext,
    navigation: SearchSuggestionNavigation,
) -> Option<String> {
    match navigation {
        SearchSuggestionNavigation::Href(href) => Some(href),
        SearchSuggestionNavigation::SearchQuery(query) => {
            let mut pairs = route.query.clone();
            pairs.remove("preset");
            match normalized_search_query(&query) {
                Some(query) => {
                    pairs.insert("q".to_string(), query);
                }
                None => {
                    pairs.remove("q");
                }
            }
            let borrowed = pairs
                .iter()
                .map(|(k, v)| (k.as_str(), v.as_str()))
                .collect::<Vec<_>>();
            let encoded = rustok_ui_core::encode_ui_query_pairs(&borrowed);
            rustok_ui_core::decode_single_value_ui_query(&encoded).ok()?;
            let base = route.module_route_base("search");
            Some(if encoded.is_empty() {
                base
            } else {
                format!("{base}?{encoded}")
            })
        }
    }
}

pub const DEFAULT_SUGGESTION_MIN_LEN: usize = 2;

pub fn suggestion_query(query: &str, min_len: usize) -> Option<String> {
    let trimmed = query.trim();
    if trimmed.len() < min_len {
        None
    } else {
        Some(trimmed.to_string())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StorefrontSuggestionFetchRequest {
    pub query: String,
    pub locale: Option<String>,
}

pub fn build_storefront_suggestion_fetch_request(
    query: &str,
    locale: Option<String>,
) -> Option<StorefrontSuggestionFetchRequest> {
    suggestion_query(query, DEFAULT_SUGGESTION_MIN_LEN)
        .map(|query| StorefrontSuggestionFetchRequest { query, locale })
}

pub fn suggestion_kind_with_locale(kind: &str, locale: Option<&str>) -> String {
    locale
        .map(|locale| format!("{kind} • {locale}"))
        .unwrap_or_else(|| kind.to_string())
}

pub fn locale_or_all(locale: Option<String>) -> String {
    locale.unwrap_or_else(|| "all".to_string())
}

pub fn applied_preset_or_selected(
    applied_preset_key: Option<String>,
    selected_preset: &str,
    none_label: &str,
) -> String {
    applied_preset_key
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| {
            if selected_preset.is_empty() {
                none_label.to_string()
            } else {
                selected_preset.to_string()
            }
        })
}

pub fn render_results_summary(
    template: &str,
    count: u64,
    took_ms: u64,
    engine: &str,
    ranking_profile: &str,
) -> String {
    template
        .replace("{count}", count.to_string().as_str())
        .replace("{took_ms}", took_ms.to_string().as_str())
        .replace("{engine}", engine)
        .replace("{ranking_profile}", ranking_profile)
}

pub fn render_locale_label(template: &str, locale: &str) -> String {
    template.replace("{locale}", locale)
}

pub fn render_preset_label(template: &str, preset: &str) -> String {
    template.replace("{preset}", preset)
}

pub fn is_document_suggestion(kind: &str) -> bool {
    kind == "document"
}

pub fn suggestion_action_label(kind: &str, open_label: &str, search_label: &str) -> String {
    if is_document_suggestion(kind) {
        open_label.to_string()
    } else {
        search_label.to_string()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchSuggestionsLabels {
    pub open_label: String,
    pub search_label: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SearchSuggestionNavigation {
    Href(String),
    SearchQuery(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct SearchSuggestionItemViewModel {
    pub text: String,
    pub kind_label: String,
    pub action_label: String,
    pub navigation: SearchSuggestionNavigation,
}

pub fn build_search_suggestion_view_models(
    suggestions: Vec<SearchSuggestion>,
    labels: &SearchSuggestionsLabels,
) -> Vec<SearchSuggestionItemViewModel> {
    suggestions
        .into_iter()
        .map(|suggestion| {
            let navigation = if is_document_suggestion(suggestion.kind.as_str()) {
                suggestion
                    .url
                    .clone()
                    .map(SearchSuggestionNavigation::Href)
                    .unwrap_or_else(|| {
                        SearchSuggestionNavigation::SearchQuery(suggestion.text.clone())
                    })
            } else {
                SearchSuggestionNavigation::SearchQuery(suggestion.text.clone())
            };

            SearchSuggestionItemViewModel {
                kind_label: suggestion_kind_with_locale(
                    suggestion.kind.as_str(),
                    suggestion.locale.as_deref(),
                ),
                action_label: suggestion_action_label(
                    suggestion.kind.as_str(),
                    labels.open_label.as_str(),
                    labels.search_label.as_str(),
                ),
                text: suggestion.text,
                navigation,
            }
        })
        .collect()
}

pub fn next_preset_selection(current: &str, selected_key: &str) -> String {
    if current == selected_key {
        String::new()
    } else {
        selected_key.to_string()
    }
}

pub const PRESET_CHIP_SELECTED_CLASS: &str = "inline-flex items-center rounded-full border border-primary bg-primary/10 px-3 py-1 text-xs font-medium text-primary";
pub const PRESET_CHIP_IDLE_CLASS: &str = "inline-flex items-center rounded-full border border-border px-3 py-1 text-xs font-medium text-muted-foreground";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchPresetChipViewModel {
    pub key: String,
    pub label: String,
    pub is_selected: bool,
    pub class_name: &'static str,
    pub next_selection: String,
}

pub fn preset_chip_class(current: &str, preset_key: &str) -> &'static str {
    if current == preset_key {
        PRESET_CHIP_SELECTED_CLASS
    } else {
        PRESET_CHIP_IDLE_CLASS
    }
}

pub fn build_search_preset_chip_view_models(
    presets: Vec<SearchFilterPreset>,
    selected_preset: &str,
) -> Vec<SearchPresetChipViewModel> {
    presets
        .into_iter()
        .map(|preset| {
            let is_selected = selected_preset == preset.key;
            SearchPresetChipViewModel {
                next_selection: next_preset_selection(selected_preset, preset.key.as_str()),
                class_name: preset_chip_class(selected_preset, preset.key.as_str()),
                is_selected,
                key: preset.key,
                label: preset.label,
            }
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchFacetBucketViewModel {
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchFacetGroupViewModel {
    pub display_name: String,
    pub buckets: Vec<SearchFacetBucketViewModel>,
}

pub fn build_search_facet_view_models(
    facets: Vec<SearchFacetGroup>,
) -> Vec<SearchFacetGroupViewModel> {
    facets
        .into_iter()
        .map(|facet| SearchFacetGroupViewModel {
            display_name: facet_display_name(facet.name.as_str()),
            buckets: facet
                .buckets
                .into_iter()
                .map(|bucket| SearchFacetBucketViewModel {
                    label: facet_bucket_display_label(
                        bucket.value.as_str(),
                        bucket.label.as_deref(),
                        bucket.count,
                    ),
                })
                .collect(),
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchEmptyStateViewModel {
    pub title: String,
    pub body: String,
}

pub fn build_search_empty_state_view_model(
    title: String,
    body: String,
) -> SearchEmptyStateViewModel {
    SearchEmptyStateViewModel { title, body }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchFeatureCardViewModel {
    pub title: String,
    pub body: String,
}

pub fn build_search_results_feature_cards(
    labels: &SearchResultsLabels,
) -> Vec<SearchFeatureCardViewModel> {
    vec![
        SearchFeatureCardViewModel {
            title: labels.engine_title.clone(),
            body: labels.engine_body.clone(),
        },
        SearchFeatureCardViewModel {
            title: labels.facet_title.clone(),
            body: labels.facet_body.clone(),
        },
    ]
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchResultsLabels {
    pub summary_template: String,
    pub preset_template: String,
    pub none_label: String,
    pub locale_template: String,
    pub query_label: String,
    pub no_snippet: String,
    pub no_target_label: String,
    pub open_result_label: String,
    pub no_results_title: String,
    pub no_results_body: String,
    pub engine_title: String,
    pub engine_body: String,
    pub facet_title: String,
    pub facet_body: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SearchResultItemViewModel {
    pub id: String,
    pub source_label: String,
    pub score_label: String,
    pub title: String,
    pub snippet: String,
    pub action: SearchResultActionViewModel,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SearchResultActionViewModel {
    Open {
        label: String,
        href: String,
        query_log_id: Option<String>,
        document_id: String,
        position: i32,
    },
    NoTarget {
        label: String,
    },
}

pub fn build_search_result_action_view_model(
    query_log_id: Option<String>,
    document_id: String,
    href: Option<String>,
    position: i32,
    labels: &SearchResultsLabels,
) -> SearchResultActionViewModel {
    href.map(|href| SearchResultActionViewModel::Open {
        label: labels.open_result_label.clone(),
        href,
        query_log_id,
        document_id,
        position,
    })
    .unwrap_or_else(|| SearchResultActionViewModel::NoTarget {
        label: labels.no_target_label.clone(),
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchResultsHeaderViewModel {
    pub query_label: String,
    pub query: String,
    pub summary: String,
    pub preset: String,
    pub locale: String,
}

#[derive(Debug, Clone)]
pub struct SearchResultsViewModel {
    pub header: SearchResultsHeaderViewModel,
    pub has_items: bool,
    pub items: Vec<SearchResultItemViewModel>,
    pub facets: Vec<SearchFacetGroupViewModel>,
    pub no_results_empty_state: SearchEmptyStateViewModel,
    pub feature_cards: Vec<SearchFeatureCardViewModel>,
}

pub fn build_search_results_view_model(
    payload: SearchPreviewPayload,
    selected_preset: &str,
    query: &str,
    labels: &SearchResultsLabels,
) -> SearchResultsViewModel {
    let locale = locale_or_all(payload.items.first().and_then(|item| item.locale.clone()));
    let SearchPreviewPayload {
        query_log_id,
        preset_key,
        items,
        total,
        took_ms,
        engine,
        ranking_profile,
        facets,
    } = payload;

    let has_items = has_items(items.as_slice());
    let items = items
        .into_iter()
        .enumerate()
        .map(|(index, item)| {
            let id = item.id;
            let action = build_search_result_action_view_model(
                query_log_id.clone(),
                id.clone(),
                item.url,
                (index + 1) as i32,
                labels,
            );

            SearchResultItemViewModel {
                id,
                source_label: entity_source_label(&item.entity_type, &item.source_module),
                score_label: score_label(item.score),
                title: item.title,
                snippet: snippet_or_fallback(item.snippet, labels.no_snippet.as_str()),
                action,
            }
        })
        .collect();

    SearchResultsViewModel {
        header: SearchResultsHeaderViewModel {
            query_label: labels.query_label.clone(),
            query: query.to_string(),
            summary: render_results_summary(
                labels.summary_template.as_str(),
                total,
                took_ms,
                engine.as_str(),
                ranking_profile.as_str(),
            ),
            preset: render_preset_label(
                labels.preset_template.as_str(),
                applied_preset_or_selected(preset_key, selected_preset, labels.none_label.as_str())
                    .as_str(),
            ),
            locale: render_locale_label(labels.locale_template.as_str(), locale.as_str()),
        },
        has_items,
        items,
        facets: build_search_facet_view_models(facets),
        no_results_empty_state: build_search_empty_state_view_model(
            labels.no_results_title.clone(),
            labels.no_results_body.clone(),
        ),
        feature_cards: build_search_results_feature_cards(labels),
    }
}

pub fn has_items<T>(items: &[T]) -> bool {
    !items.is_empty()
}

const PRODUCT_CATALOG_PAGE_SIZE: i32 = 12;
const PRODUCT_CATALOG_MAX_PAGE: i32 = 10_000 / PRODUCT_CATALOG_PAGE_SIZE + 1;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProductCatalogRoute {
    pub query: String,
    pub page: i32,
    pub in_stock_only: bool,
    pub facet_axes: Vec<String>,
    pub axis_values: Vec<(String, String)>,
}

impl ProductCatalogRoute {
    pub fn parse(
        query: &str,
        page: &str,
        in_stock: &str,
        facet_axes: &str,
        axis_values: &str,
    ) -> Self {
        let page = if page.len() <= 4
            && !page.starts_with('0')
            && page.bytes().all(|b| b.is_ascii_digit())
        {
            page.parse::<i32>()
                .unwrap_or(1)
                .min(PRODUCT_CATALOG_MAX_PAGE)
        } else {
            1
        };
        Self {
            query: query.trim().to_owned(),
            page,
            in_stock_only: in_stock == "true",
            facet_axes: parse_csv(facet_axes),
            axis_values: parse_csv(axis_values)
                .into_iter()
                .map(|term| {
                    let (attribute_id, option_id) = term.split_once(':').unwrap_or((&term, ""));
                    (attribute_id.to_owned(), option_id.to_owned())
                })
                .collect(),
        }
    }

    pub fn request(&self) -> Option<crate::model::ProductCatalogSearchInput> {
        if self.query.is_empty() {
            return None;
        }
        Some(crate::model::ProductCatalogSearchInput {
            query: self.query.clone(),
            limit: Some(PRODUCT_CATALOG_PAGE_SIZE),
            offset: Some((self.page - 1) * PRODUCT_CATALOG_PAGE_SIZE),
            axis_values: self
                .axis_values
                .iter()
                .map(
                    |(attribute_id, option_id)| crate::model::ProductCatalogAxisInput {
                        attribute_id: attribute_id.clone(),
                        option_id: option_id.clone(),
                    },
                )
                .collect(),
            facet_axes: self.facet_axes.clone(),
            in_stock_only: self.in_stock_only,
        })
    }

    pub fn axis_terms(&self) -> String {
        self.axis_values
            .iter()
            .map(|(axis, option)| format!("{axis}:{option}"))
            .collect::<Vec<_>>()
            .join(",")
    }

    pub fn href(&self, base: &str) -> String {
        let page = self.page.to_string();
        let facets = self.facet_axes.join(",");
        let axes = self.axis_terms();
        let mut query = vec![("scope", "catalog"), ("q", &self.query)];
        if self.in_stock_only {
            query.push(("in_stock", "true"));
        }
        if !facets.is_empty() {
            query.push(("sku_facets", &facets));
        }
        if !axes.is_empty() {
            query.push(("sku_axes", &axes));
        }
        if self.page > 1 {
            query.push(("page", &page));
        }
        format!("{base}?{}", rustok_ui_core::encode_ui_query_pairs(&query))
    }

    pub fn toggle_axis(&self, axis: &str, option: &str) -> Self {
        let mut route = self.clone();
        let pair = (axis.to_owned(), option.to_owned());
        if route.axis_values.contains(&pair) {
            route.axis_values.retain(|value| value != &pair);
        } else {
            route.axis_values.push(pair);
        }
        route.page = 1;
        route
    }

    pub fn previous_href(&self, base: &str) -> Option<String> {
        (self.page > 1).then(|| {
            Self {
                page: self.page - 1,
                ..self.clone()
            }
            .href(base)
        })
    }

    pub fn next_href(&self, base: &str, total: u64) -> Option<String> {
        (self.page < PRODUCT_CATALOG_MAX_PAGE
            && ((self.page * PRODUCT_CATALOG_PAGE_SIZE) as u64) < total)
            .then(|| {
                Self {
                    page: self.page + 1,
                    ..self.clone()
                }
                .href(base)
            })
    }
}

#[cfg(test)]
mod product_catalog_tests {
    use super::*;

    #[test]
    fn catalog_links_retain_only_catalog_filters_and_reset_page_on_axis_changes() {
        let route =
            ProductCatalogRoute::parse(" chair & lamp ", "2", "true", "color,size", "color:red");
        let input = route.request().unwrap();
        assert_eq!(
            (input.query.as_str(), input.limit, input.offset),
            ("chair & lamp", Some(12), Some(12))
        );
        assert!(input.in_stock_only);
        let base = "/en/modules/search";
        assert!(route.next_href(base, 24).is_none());
        assert!(route.next_href(base, 25).unwrap().ends_with("page=3"));
        let toggled = route.toggle_axis("color", "red");
        let href = toggled.href(base);
        assert!(href.starts_with("/en/modules/search?scope=catalog&q=chair+%26+lamp"));
        assert!(href.contains("sku_facets=color%2Csize"));
        assert!(!href.contains("sku_axes"));
        assert!(!href.contains("page="));
        assert!(
            ProductCatalogRoute::parse(" ", "0", "", "", "")
                .request()
                .is_none()
        );
    }
}
