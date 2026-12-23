use crate::browser_intent::{self, PagesBrowserIntentError, PagesBrowserIntentResponse};
use crate::builder::PagesBuilderSaveSnapshot;
use crate::contributions::{
    PAGES_BLOG_EDITORIAL_BLOCK_IDS, PAGES_FORUM_WORKSPACE_BLOCK_IDS, PAGES_SHOP_CATALOG_BLOCK_IDS,
    PagesSectionBlockAdmission, build_pages_admin_contribution_registry_with_sections,
    pages_admin_contribution_policy,
};
use fly_browser::BrowserIntentEnvelope;
use fly_ui::{CapabilityState, PaletteBlockAccess};
use rustok_page_builder_admin::{
    BrowserCapabilityAccessError, BrowserCapabilityDenial, BrowserIntentDispatchError,
    SsrDraftSessionStore, browser_capability_denial, browser_palette_block_id,
    validate_browser_capability_access, validate_browser_palette_access,
};

#[derive(Debug, thiserror::Error)]
pub enum PagesBrowserIntentAccessError {
    #[error(transparent)]
    Capability(#[from] BrowserCapabilityAccessError),
    #[error(transparent)]
    Pages(#[from] PagesBrowserIntentError),
}

impl PagesBrowserIntentAccessError {
    pub fn capability_denial(&self) -> Option<&BrowserCapabilityDenial> {
        match self {
            Self::Capability(error) => browser_capability_denial(error),
            Self::Pages(_) => None,
        }
    }
}

pub fn pages_palette_block_access() -> PaletteBlockAccess {
    palette_block_access(PagesSectionBlockAdmission::default())
}

fn palette_block_access(admission: PagesSectionBlockAdmission) -> PaletteBlockAccess {
    let assembly = build_pages_admin_contribution_registry_with_sections(
        &pages_admin_contribution_policy(),
        admission,
    );
    PaletteBlockAccess::from_assembly(&assembly)
}

pub fn pages_intent_uses_shop_catalog(envelope: &BrowserIntentEnvelope) -> bool {
    matches!(browser_palette_block_id(envelope), Ok(Some(id)) if PAGES_SHOP_CATALOG_BLOCK_IDS.contains(&id))
}

pub fn pages_intent_uses_blog_editorial(envelope: &BrowserIntentEnvelope) -> bool {
    matches!(browser_palette_block_id(envelope), Ok(Some(id)) if PAGES_BLOG_EDITORIAL_BLOCK_IDS.contains(&id))
}

pub fn pages_intent_uses_forum_workspace(envelope: &BrowserIntentEnvelope) -> bool {
    matches!(browser_palette_block_id(envelope), Ok(Some(id)) if PAGES_FORUM_WORKSPACE_BLOCK_IDS.contains(&id))
}

pub async fn dispatch_pages_browser_intent(
    snapshot: PagesBuilderSaveSnapshot,
    envelope: BrowserIntentEnvelope,
) -> Result<PagesBrowserIntentResponse, PagesBrowserIntentAccessError> {
    dispatch_pages_browser_intent_with_capabilities(snapshot, envelope, CapabilityState::full())
        .await
}

pub async fn dispatch_pages_browser_intent_with_capabilities(
    snapshot: PagesBuilderSaveSnapshot,
    envelope: BrowserIntentEnvelope,
    capabilities: CapabilityState,
) -> Result<PagesBrowserIntentResponse, PagesBrowserIntentAccessError> {
    dispatch_pages_browser_intent_with_sections(
        snapshot,
        envelope,
        capabilities,
        PagesSectionBlockAdmission::default(),
    )
    .await
}

/// The host supplies a fresh, verified module-admission decision. It is not
/// read from the browser envelope or from a previously opened draft.
pub async fn dispatch_pages_browser_intent_with_sections(
    snapshot: PagesBuilderSaveSnapshot,
    envelope: BrowserIntentEnvelope,
    capabilities: CapabilityState,
    admission: PagesSectionBlockAdmission,
) -> Result<PagesBrowserIntentResponse, PagesBrowserIntentAccessError> {
    let envelope = preflight_pages_intent_with_sections(envelope, capabilities, admission)?;
    Ok(browser_intent::dispatch_pages_browser_intent(snapshot, envelope, capabilities).await?)
}

pub async fn dispatch_pages_browser_intent_with_store(
    snapshot: PagesBuilderSaveSnapshot,
    envelope: BrowserIntentEnvelope,
    draft_store: &dyn SsrDraftSessionStore,
) -> Result<PagesBrowserIntentResponse, PagesBrowserIntentAccessError> {
    dispatch_pages_browser_intent_with_store_and_capabilities(
        snapshot,
        envelope,
        draft_store,
        CapabilityState::full(),
    )
    .await
}

pub async fn dispatch_pages_browser_intent_with_store_and_capabilities(
    snapshot: PagesBuilderSaveSnapshot,
    envelope: BrowserIntentEnvelope,
    draft_store: &dyn SsrDraftSessionStore,
    capabilities: CapabilityState,
) -> Result<PagesBrowserIntentResponse, PagesBrowserIntentAccessError> {
    let envelope = preflight_pages_intent(envelope, capabilities)?;
    Ok(browser_intent::dispatch_pages_browser_intent_with_store(
        snapshot,
        envelope,
        draft_store,
        capabilities,
    )
    .await?)
}

fn preflight_pages_intent(
    envelope: BrowserIntentEnvelope,
    capabilities: CapabilityState,
) -> Result<BrowserIntentEnvelope, PagesBrowserIntentAccessError> {
    preflight_pages_intent_with_sections(
        envelope,
        capabilities,
        PagesSectionBlockAdmission::default(),
    )
}

fn preflight_pages_intent_with_sections(
    envelope: BrowserIntentEnvelope,
    capabilities: CapabilityState,
    admission: PagesSectionBlockAdmission,
) -> Result<BrowserIntentEnvelope, PagesBrowserIntentAccessError> {
    let envelope = envelope
        .normalized()
        .map_err(BrowserIntentDispatchError::from)
        .map_err(PagesBrowserIntentError::from)?;
    validate_browser_palette_access(&envelope, &palette_block_access(admission))
        .map_err(PagesBrowserIntentError::from)?;
    validate_browser_capability_access(&envelope, capabilities)?;
    Ok(envelope)
}

#[cfg(test)]
mod tests {
    use super::*;
    use fly_browser::FLY_BROWSER_PROTOCOL;
    use fly_ui::EditorCapability;
    use serde_json::{Value, json};

    fn envelope(intent: &str, payload: Value) -> BrowserIntentEnvelope {
        BrowserIntentEnvelope {
            protocol: FLY_BROWSER_PROTOCOL.to_string(),
            instance_id: "pages-test".to_string(),
            intent: intent.to_string(),
            payload,
            sequence: Some(1),
            command_sequence: None,
            page_id: Some("home".to_string()),
            revision: Some("rev-1".to_string()),
            project_hash: None,
            draft_token: None,
            draft_generation: None,
            operation_id: None,
        }
    }

    #[test]
    fn pages_preflight_allows_primitives_and_declared_templates() {
        assert!(
            preflight_pages_intent(
                envelope("insert_block", json!({ "block_id": "text" })),
                CapabilityState::full(),
            )
            .is_ok()
        );
        assert!(
            preflight_pages_intent(
                envelope("insert_block", json!({ "block_id": "fly.hero" })),
                CapabilityState::full(),
            )
            .is_ok()
        );
    }

    #[test]
    fn forum_workspace_requires_forum_admission() {
        for &block_id in PAGES_FORUM_WORKSPACE_BLOCK_IDS {
            let intent = envelope("insert_block", json!({ "block_id": block_id }));
            assert!(pages_intent_uses_forum_workspace(&intent));
            assert!(preflight_pages_intent(intent.clone(), CapabilityState::full()).is_err());
            assert!(
                preflight_pages_intent_with_sections(
                    intent,
                    CapabilityState::full(),
                    PagesSectionBlockAdmission::from_enabled_modules(["pages", "forum"]),
                )
                .is_ok()
            );
        }
    }

    #[test]
    fn shop_catalog_insert_and_drop_require_admission() {
        for &block_id in PAGES_SHOP_CATALOG_BLOCK_IDS {
            for intent in [
                envelope("insert_block", json!({ "block_id": block_id })),
                envelope("begin_palette_drag", json!({ "block_id": block_id })),
                envelope(
                    "drop",
                    json!({
                        "source": { "kind": "block", "block_id": block_id },
                        "target_component_id": "root",
                        "position": "inside",
                    }),
                ),
            ] {
                assert!(pages_intent_uses_shop_catalog(&intent));
                assert!(preflight_pages_intent(intent.clone(), CapabilityState::full()).is_err());
                assert!(
                    preflight_pages_intent_with_sections(
                        intent,
                        CapabilityState::full(),
                        PagesSectionBlockAdmission {
                            shop_catalog: true,
                            ..Default::default()
                        },
                    )
                    .is_ok()
                );
            }
        }
    }

    #[test]
    fn editorial_insert_and_drop_require_blog_admission_and_edit_capability() {
        let shop_only = PagesSectionBlockAdmission {
            shop_catalog: true,
            ..Default::default()
        };
        let blog_only = PagesSectionBlockAdmission {
            blog_editorial: true,
            ..Default::default()
        };
        for &block_id in PAGES_BLOG_EDITORIAL_BLOCK_IDS {
            for intent in [
                envelope("insert_block", json!({ "block_id": block_id })),
                envelope("begin_palette_drag", json!({ "block_id": block_id })),
                envelope(
                    "drop",
                    json!({
                        "source": { "kind": "block", "block_id": block_id },
                        "target_component_id": "root",
                        "position": "inside"
                    }),
                ),
            ] {
                assert!(pages_intent_uses_blog_editorial(&intent));
                assert!(!pages_intent_uses_shop_catalog(&intent));
                assert!(preflight_pages_intent(intent.clone(), CapabilityState::full()).is_err());
                assert!(
                    preflight_pages_intent_with_sections(
                        intent.clone(),
                        CapabilityState::full(),
                        shop_only
                    )
                    .is_err()
                );
                assert!(
                    preflight_pages_intent_with_sections(
                        intent.clone(),
                        CapabilityState::full(),
                        blog_only
                    )
                    .is_ok()
                );
                let read_only = CapabilityState {
                    edit: false,
                    ..CapabilityState::full()
                };
                assert!(
                    preflight_pages_intent_with_sections(intent, read_only, blog_only).is_err()
                );
            }
        }
    }

    #[test]
    fn pages_preflight_rejects_uncontributed_namespaced_templates() {
        let error = preflight_pages_intent(
            envelope("insert_block", json!({ "block_id": "plugin.secret" })),
            CapabilityState::full(),
        )
        .expect_err("uncontributed block");
        assert!(matches!(
            error,
            PagesBrowserIntentAccessError::Pages(PagesBrowserIntentError::Dispatch(
                BrowserIntentDispatchError::Authoring(_)
            ))
        ));
    }

    #[test]
    fn pages_preflight_rejects_block_drop_bypass() {
        assert!(
            preflight_pages_intent(
                envelope(
                    "drop",
                    json!({
                        "source": { "kind": "block", "block_id": "fly.pricing" },
                        "target_component_id": "root",
                        "position": "inside"
                    }),
                ),
                CapabilityState::full(),
            )
            .is_err()
        );
    }

    #[test]
    fn pages_preflight_preserves_typed_capability_denial() {
        // Saving a draft is an authoring action: a manager-style profile
        // (authoring without publish) passes the save preflight…
        let author = CapabilityState {
            publish: false,
            ..CapabilityState::full()
        };
        assert!(
            preflight_pages_intent(envelope("save", json!({})), author).is_ok(),
            "authoring profiles must be able to save drafts"
        );

        // …while a profile without authoring receives the typed denial.
        let capabilities = CapabilityState {
            edit: false,
            ..CapabilityState::full()
        };
        let error = preflight_pages_intent(envelope("save", json!({})), capabilities)
            .expect_err("edit capability denial");
        assert_eq!(
            error.capability_denial().map(|denial| denial.capability),
            Some(EditorCapability::Edit)
        );
        assert!(matches!(
            error,
            PagesBrowserIntentAccessError::Capability(BrowserCapabilityAccessError::Denied(_))
        ));
        assert!(
            preflight_pages_intent(
                envelope("select", json!({ "component_id": "hero" })),
                capabilities,
            )
            .is_ok()
        );
    }

    #[test]
    fn pages_preflight_rejects_capability_bypass() {
        let capabilities = CapabilityState {
            properties: false,
            ..CapabilityState::full()
        };
        let error = preflight_pages_intent(
            envelope(
                "rename_page",
                json!({ "page_id": "home", "new_page_id": "landing" }),
            ),
            capabilities,
        )
        .expect_err("properties capability denial");
        assert_eq!(
            error.capability_denial().map(|denial| denial.capability),
            Some(EditorCapability::Properties)
        );
    }
}
