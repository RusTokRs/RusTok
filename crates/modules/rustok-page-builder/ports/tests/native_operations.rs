use fly::{PageSelection, RenderPolicy};
use rustok_page_builder_ports::{
    forum_layout::{ForumLayoutIssue, ForumLayoutSurface, ForumWorkspacePlan},
    forum_workspace_slot::{ForumSlotPlacement, ForumWorkspaceSlot},
    locale::PageBuilderLocaleContext,
    render::{PageBuilderRenderRequest, PageBuilderRuntimeRenderRequest},
};
use serde_json::json;

#[test]
fn render_wire_defaults_and_locale_context_preserve_exact_business_input() {
    let project = json!({"pages": []});
    let request = PageBuilderRenderRequest {
        project_data: project.clone(),
        selection: PageSelection::First,
        policy: RenderPolicy::default(),
    };
    let mut wire = serde_json::to_value(&request).unwrap();
    wire.as_object_mut().unwrap().remove("policy");
    assert_eq!(
        serde_json::from_value::<PageBuilderRenderRequest>(wire.clone()).unwrap(),
        request
    );
    let input = serde_json::from_value::<PageBuilderRuntimeRenderRequest>(wire).unwrap();
    assert_eq!(input.project_data, project);
    assert_eq!(input.context, serde_json::Value::Null);
    let locale =
        PageBuilderLocaleContext::new(Some("iw_IL"), ["he-IL", "EN", "en", "invalid locale"]);
    assert_eq!(locale.locale.as_deref(), Some("he-IL"));
    assert_eq!(locale.fallback_locales, vec!["en"]);
    let input = PageBuilderRuntimeRenderRequest {
        context: json!({"customer": {"id": "fixture"}, "$locale": "de", "$fallback_locales": ["fr"]}),
        ..input
    }
    .with_locale(&locale);
    assert_eq!(
        input.context,
        json!({"customer": {"id": "fixture"}, "$locale": "he-IL", "$fallback_locales": ["en"]})
    );
    let input = input.with_locale(&PageBuilderLocaleContext::default());
    assert_eq!(input.context, json!({"customer": {"id": "fixture"}}));
    assert_eq!(
        serde_json::from_value::<PageBuilderRuntimeRenderRequest>(
            serde_json::to_value(&input).unwrap()
        )
        .unwrap(),
        input
    );
}

#[test]
fn forum_plan_has_closed_slot_membership_and_exact_route_placement() {
    use ForumLayoutSurface::{Listing, Topic};
    for slot in ForumWorkspaceSlot::ALL {
        let mut plan = ForumWorkspacePlan::default();
        assert!(!plan.any());
        plan.insert(slot);
        plan.insert(slot);
        assert!(plan.any());
        for candidate in ForumWorkspaceSlot::ALL {
            assert_eq!(plan.contains(candidate), candidate == slot);
        }
        let listing = plan.validate_surface(Listing);
        let topic = plan.validate_surface(Topic);
        match slot.placement() {
            ForumSlotPlacement::AnyForumPage => {
                assert!(listing.is_ok());
                assert!(topic.is_ok());
            }
            ForumSlotPlacement::Listing => {
                assert!(listing.is_ok());
                assert_eq!(topic, Err(ForumLayoutIssue::WrongSurface(slot)));
            }
            ForumSlotPlacement::Topic => {
                assert!(topic.is_ok());
                assert_eq!(listing, Err(ForumLayoutIssue::WrongSurface(slot)));
            }
        }
    }
}

#[cfg(feature = "forum-layout-analysis")]
#[test]
fn strict_forum_artifact_validation_is_independent_of_any_live_provider() {
    use ForumWorkspaceSlot::Topics;
    use rustok_page_builder_ports::forum_workspace_analysis::{
        discover_forum_workspace_slots, validate_forum_layout,
    };
    let marker = r#"<div data-rustok-forum-workspace="topics-v1"> <!-- empty --> </div>"#;
    assert!(validate_forum_layout(marker, ForumLayoutSurface::Listing).is_ok());
    assert_eq!(
        validate_forum_layout(marker, ForumLayoutSurface::Topic),
        Err(ForumLayoutIssue::WrongSurface(Topics))
    );
    let duplicate = format!("{marker}{marker}");
    assert!(discover_forum_workspace_slots(&duplicate).topics);
    assert_eq!(
        validate_forum_layout(&duplicate, ForumLayoutSurface::Listing),
        Err(ForumLayoutIssue::Duplicate(Topics))
    );
    assert_eq!(
        validate_forum_layout(
            r#"<div data-rustok-forum-workspace="topics-v1">authored</div>"#,
            ForumLayoutSurface::Listing
        ),
        Err(ForumLayoutIssue::Occupied(Topics))
    );
}
