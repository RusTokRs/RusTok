use crate::static_landing::{
    StaticLandingCompiler, static_publish_resource_limits::validate_static_publish_resource_limits,
};
use crate::static_publish_policy::validate_static_publish_document;
use rustok_page_builder_ports::publish_sanitization::{
    PageBuilderSanitizedStaticLandingProject, PageBuilderStaticLandingSanitizationError,
};
use serde_json::Value;

/// Applies the authoritative public-artifact policy before runtime materialization.
///
/// The returned project is a compiler-owned clone. It contains deterministic stable component ids,
/// preserves current Fly extension fields and has passed structural validation, the complete
/// fail-closed static publish policy, secure-resource validation and bounded global resource limits.
/// The original editor source and runtime context remain untouched.
pub(crate) fn sanitize_static_landing_project(
    project_data: &Value,
) -> Result<PageBuilderSanitizedStaticLandingProject, PageBuilderStaticLandingSanitizationError> {
    let document = StaticLandingCompiler::default().prepare_document(project_data)?;
    let policy_evidence = validate_static_publish_document(&document)?;
    validate_static_publish_resource_limits(&document)?;
    let sanitized_project = serde_json::to_value(document.project())
        .map_err(|error| PageBuilderStaticLandingSanitizationError::Encode(error.to_string()))?;
    let result = PageBuilderSanitizedStaticLandingProject::from_policy_evidence(
        sanitized_project,
        policy_evidence,
    )?;
    verify_sanitized_static_landing_project(&result)?;
    Ok(result)
}

/// Full native source revalidation. Never substitute envelope integrity for this gate.
pub(crate) fn verify_sanitized_static_landing_project(
    sanitized: &PageBuilderSanitizedStaticLandingProject,
) -> Result<(), PageBuilderStaticLandingSanitizationError> {
    sanitized.verify_envelope_integrity()?;
    let policy_evidence = sanitized.policy_evidence();
    let document = StaticLandingCompiler::default().prepare_document(sanitized.project_data())?;
    let verified_policy = validate_static_publish_document(&document)?;
    if verified_policy != policy_evidence {
        return Err(PageBuilderStaticLandingSanitizationError::Integrity(
            "sanitized static landing policy evidence mismatch".to_string(),
        ));
    }
    validate_static_publish_resource_limits(&document)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustok_page_builder_ports::landing_artifact::LandingProjectError;
    use rustok_page_builder_ports::static_publish_policy::{
        PAGE_BUILDER_STATIC_PUBLISH_POLICY_FORMAT, PageBuilderStaticPublishPolicy,
        PageBuilderStaticPublishPolicyEvidence,
    };
    use rustok_page_builder_ports::static_publish_resource_limits::PageBuilderStaticPublishResourceLimits;
    use serde_json::json;

    #[test]
    fn sanitization_assigns_stable_ids_and_hashes_policy_bound_project() {
        let project = json!({
            "pages": [{
                "id": "home",
                "flyPageMeta": {
                    "title": "Home",
                    "description": "Sanitized landing",
                    "slug": "home",
                    "canonical_url": "/home"
                },
                "component": {
                    "id": "root",
                    "type": "wrapper",
                    "components": [{
                        "type": "heading",
                        "tagName": "h1",
                        "content": "Welcome"
                    }]
                }
            }]
        });
        let first = sanitize_static_landing_project(&project).expect("sanitized project");
        let second = sanitize_static_landing_project(&project).expect("sanitized project");

        assert_eq!(first, second);
        assert_eq!(first.sanitized_hash.len(), 64);
        assert_eq!(
            first.policy_format,
            PAGE_BUILDER_STATIC_PUBLISH_POLICY_FORMAT
        );
        assert_eq!(first.policy_hash.len(), 64);
        assert_eq!(
            first.sanitized_hash,
            PageBuilderSanitizedStaticLandingProject::from_policy_evidence(
                first.sanitized_project.clone(),
                first.policy_evidence(),
            )
            .expect("policy-bound sanitization hash")
            .sanitized_hash
        );
        assert!(
            first.sanitized_project["pages"][0]["component"]["components"][0]["id"]
                .as_str()
                .is_some_and(|id| id.starts_with("fly-static-"))
        );
        verify_sanitized_static_landing_project(&first).expect("sanitization integrity");
    }

    #[test]
    fn sanitization_hash_ignores_recursive_json_object_key_order() {
        let first = json!({
            "z": { "b": 2, "a": 1 },
            "a": [{ "d": 4, "c": 3 }]
        });
        let second = json!({
            "a": [{ "c": 3, "d": 4 }],
            "z": { "a": 1, "b": 2 }
        });

        assert_eq!(first, second);
        let policy = PageBuilderStaticPublishPolicy::default();
        let evidence = PageBuilderStaticPublishPolicyEvidence {
            format: policy.format.clone(),
            policy_hash: policy.policy_hash().expect("policy"),
        };
        let first =
            PageBuilderSanitizedStaticLandingProject::from_policy_evidence(first, evidence.clone())
                .expect("first canonical envelope");
        let second =
            PageBuilderSanitizedStaticLandingProject::from_policy_evidence(second, evidence)
                .expect("second canonical envelope");
        assert_eq!(first.sanitized_hash(), second.sanitized_hash());
    }

    #[test]
    fn consistent_envelope_is_not_native_source_admission() {
        let policy = PageBuilderStaticPublishPolicy::default();
        let evidence = PageBuilderStaticPublishPolicyEvidence {
            format: policy.format.clone(),
            policy_hash: policy.policy_hash().expect("policy"),
        };
        let malformed = PageBuilderSanitizedStaticLandingProject::from_policy_evidence(
            json!({"pages": {}}),
            evidence,
        )
        .expect("hash-consistent envelope only");
        assert!(malformed.verify_envelope_integrity().is_ok());
        assert!(verify_sanitized_static_landing_project(&malformed).is_err());
    }

    #[test]
    fn sanitization_rejects_excess_global_resources() {
        let pages = (0..=PageBuilderStaticPublishResourceLimits::default().max_pages)
            .map(|index| {
                json!({
                    "id": format!("page-{index}"),
                    "component": {
                        "id": format!("root-{index}"),
                        "type": "wrapper",
                        "components": []
                    }
                })
            })
            .collect::<Vec<_>>();
        let project = json!({ "pages": pages });

        let error = sanitize_static_landing_project(&project).expect_err("resource rejection");
        let PageBuilderStaticLandingSanitizationError::Landing(LandingProjectError::Validation {
            diagnostics,
        }) = error
        else {
            panic!("expected compiler resource-limit validation error");
        };
        assert!(
            diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == "landing_page_count_exceeded")
        );
    }

    #[test]
    fn sanitization_rejects_insecure_public_resources() {
        let project = json!({
            "pages": [{
                "id": "home",
                "flyPageMeta": {
                    "title": "Home",
                    "description": "Sanitized landing",
                    "slug": "home"
                },
                "component": {
                    "id": "root",
                    "type": "wrapper",
                    "components": [{
                        "id": "hero",
                        "type": "image",
                        "attributes": { "src": "http://cdn.example.com/hero.webp" }
                    }]
                }
            }]
        });

        assert!(sanitize_static_landing_project(&project).is_err());
    }

    #[test]
    fn sanitization_rejects_renderer_dropped_attributes_and_css() {
        let project = json!({
            "pages": [{
                "id": "home",
                "flyPageMeta": { "title": "Home", "slug": "home" },
                "component": {
                    "id": "root",
                    "type": "wrapper",
                    "components": [{
                        "id": "hero",
                        "type": "link",
                        "tagName": "a",
                        "attributes": {
                            "onclick": "alert(1)",
                            "href": "javascript:alert(1)"
                        },
                        "style": { "background-image": "url(javascript:alert(1))" },
                        "content": "Unsafe"
                    }]
                }
            }]
        });

        let error = sanitize_static_landing_project(&project).expect_err("policy rejection");
        let PageBuilderStaticLandingSanitizationError::Landing(LandingProjectError::Validation {
            diagnostics,
        }) = error
        else {
            panic!("expected compiler policy validation error");
        };
        assert!(!diagnostics.is_empty());
    }
}
