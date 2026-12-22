//! Comparison-only continuity of an admitted, typed owner read.
//!
//! The digest binds the exact input and output to a document and the
//! original direct principal. It does not authorize a read, prove
//! transaction-time freshness, or replace Auth and Modules admission.

use serde::{Deserialize, Serialize};

/// Exact response of one admitted owner read, not a second projection.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DocumentReadProjection<T> {
    binding: String,
    value: T,
}

impl<T> DocumentReadProjection<T> {
    pub fn binding(&self) -> &str {
        &self.binding
    }

    pub fn value(&self) -> &T {
        &self.value
    }

    pub fn into_value(self) -> T {
        self.value
    }
}

impl<T: Serialize> DocumentReadProjection<T> {
    /// Compare a freshly admitted native read to both the original marker
    /// and the exact originally rendered wire value. Do not rely on a
    /// consumer's potentially narrower domain PartialEq implementation.
    /// No marker alone permits reuse of unrelated initial resource data.
    pub fn matches_initial(&self, expected_binding: &str, initial_value: &T) -> bool {
        if expected_binding.len() != 64
            || !expected_binding
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
            || self.binding != expected_binding
        {
            return false;
        }
        let Ok(initial) = crate::manifest_hash::canonical_json_bytes(initial_value) else {
            return false;
        };
        crate::manifest_hash::canonical_json_bytes(&self.value).is_ok_and(|fresh| fresh == initial)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum DocumentReadError {
    #[error("Invalid document read request")]
    InvalidRequest,
    #[error("Authentication required")]
    Unauthenticated,
    #[error("Document read requires a verified direct tenant")]
    PermissionDenied,
    #[error("Document read observation is unavailable")]
    Unavailable,
}

// This context is not a wire DTO. Only the native request boundary creates
// it from trusted request parts; the UUIDs and locale inputs are hashed,
// never serialized into the observation's public metadata.
#[cfg(any(feature = "server", test))]
pub(crate) struct DocumentReadContext<'a> {
    pub tenant_id: uuid::Uuid,
    pub actor_id: uuid::Uuid,
    pub session_id: uuid::Uuid,
    pub module_slug: &'a str,
    pub operation: &'a str,
    pub nonce: &'a str,
    pub locale: &'a str,
    pub fallback_locale: &'a str,
}

#[cfg(any(feature = "server", test))]
impl DocumentReadContext<'_> {
    pub(crate) fn validate(&self) -> Result<(), DocumentReadError> {
        if self.tenant_id.is_nil() || self.actor_id.is_nil() || self.session_id.is_nil() {
            return Err(DocumentReadError::PermissionDenied);
        }
        if !crate::is_valid_module_slug(self.module_slug)
            || self.operation.is_empty()
            || self.operation.len() > 128
            || !self.operation.bytes().all(|b| {
                b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'/' | b'-' | b'_')
            })
            || self.nonce.is_empty()
            || self.nonce.len() > 256
            || self.locale.is_empty()
            || self.fallback_locale.is_empty()
        {
            return Err(DocumentReadError::InvalidRequest);
        }
        Ok(())
    }

    pub(crate) fn project<I: Serialize, T: Serialize>(
        &self,
        input: &I,
        value: T,
    ) -> Result<DocumentReadProjection<T>, DocumentReadError> {
        use sha2::{Digest, Sha256};
        self.validate()?;
        // Canonical object keys; array order is significant. Hash the whole
        // typed response, not just its record ids or revision numbers.
        let payload = crate::manifest_hash::canonical_json_bytes(&(
            self.tenant_id,
            self.actor_id,
            self.session_id,
            self.module_slug,
            self.operation,
            self.nonce,
            self.locale,
            self.fallback_locale,
            input,
            &value,
        ))
        .map_err(|_| DocumentReadError::Unavailable)?;
        let mut digest = Sha256::new();
        digest.update(b"rustok/native/document-read\0");
        digest.update(payload);
        Ok(DocumentReadProjection {
            binding: hex::encode(digest.finalize()),
            value,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    use uuid::Uuid;

    fn scope() -> DocumentReadContext<'static> {
        DocumentReadContext {
            tenant_id: Uuid::new_v4(),
            actor_id: Uuid::new_v4(),
            session_id: Uuid::new_v4(),
            module_slug: "fixture",
            operation: "admin/records",
            nonce: "document",
            locale: "en",
            fallback_locale: "ru",
        }
    }

    fn result() -> Value {
        json!({
            "items": [
                {"id": "a", "revision": "1", "title": "first", "published": false, "requestedLocale": "en", "effectiveLocale": "en", "availableLocales": ["en", "ru"]},
                {"id": "b", "revision": "2", "title": "second", "published": true, "requestedLocale": "en", "effectiveLocale": "ru", "availableLocales": ["ru"]}
            ],
            "page": 1, "perPage": 2, "total": 2
        })
    }

    #[test]
    fn exact_read_projection_binds_all_fields_and_array_order() {
        let scope = scope();
        let query = json!({"page": 1, "perPage": 2, "order": "NEWEST_FIRST", "search": null, "publication": null});
        let first = scope.project(&query, result()).unwrap();
        assert!(
            scope
                .project(&query, result())
                .unwrap()
                .matches_initial(first.binding(), first.value())
        );
        for (field, changed) in [
            ("id", json!("c")),
            ("revision", json!("9")),
            ("title", json!("new")),
            ("published", json!(true)),
            ("requestedLocale", json!("ru")),
            ("effectiveLocale", json!("ru")),
            ("availableLocales", json!(["en"])),
        ] {
            let mut value = result();
            value["items"][0][field] = changed;
            assert!(
                !scope
                    .project(&query, value)
                    .unwrap()
                    .matches_initial(first.binding(), first.value()),
                "{field}"
            );
        }
        for (field, changed) in [
            ("total", json!(3)),
            ("page", json!(2)),
            ("perPage", json!(3)),
        ] {
            let mut value = result();
            value[field] = changed;
            assert!(
                !scope
                    .project(&query, value)
                    .unwrap()
                    .matches_initial(first.binding(), first.value()),
                "{field}"
            );
        }
        let mut reversed = result();
        reversed["items"].as_array_mut().unwrap().reverse();
        assert!(
            !scope
                .project(&query, reversed)
                .unwrap()
                .matches_initial(first.binding(), first.value())
        );
        for (field, changed) in [
            ("page", json!(2)),
            ("perPage", json!(1)),
            ("order", json!("OLDEST_FIRST")),
            ("search", json!("first")),
            ("publication", json!("DRAFT")),
        ] {
            let mut other = query.clone();
            other[field] = changed;
            assert!(
                !scope
                    .project(&other, result())
                    .unwrap()
                    .matches_initial(first.binding(), first.value()),
                "{field}"
            );
        }
    }

    #[test]
    fn document_comparison_does_not_inherit_lossy_domain_equality() {
        #[derive(Serialize)]
        struct IdOnlyEquality {
            id: u32,
            title: &'static str,
        }
        impl PartialEq for IdOnlyEquality {
            fn eq(&self, other: &Self) -> bool {
                self.id == other.id
            }
        }
        let first = IdOnlyEquality {
            id: 1,
            title: "owner title",
        };
        let stale = IdOnlyEquality {
            id: 1,
            title: "stale title",
        };
        assert!(first == stale);
        let fresh = scope().project(&(), first).unwrap();
        assert!(fresh.matches_initial(fresh.binding(), fresh.value()));
        assert!(!fresh.matches_initial(fresh.binding(), &stale));
    }

    #[test]
    fn document_read_projection_binds_context_even_on_empty_pages_and_hides_identity() {
        let scope = scope();
        let query = json!({"page": 1});
        let empty = json!({"items": [], "total": 0});
        let first = scope.project(&query, empty.clone()).unwrap();
        let wire = serde_json::to_string(&first).unwrap();
        for secret in [
            scope.tenant_id.to_string(),
            scope.actor_id.to_string(),
            scope.session_id.to_string(),
            scope.nonce.to_owned(),
        ] {
            assert!(!wire.contains(&secret));
        }
        assert_eq!(
            serde_json::from_str::<DocumentReadProjection<Value>>(&wire).unwrap(),
            first
        );
        for changed in [
            DocumentReadContext {
                tenant_id: Uuid::new_v4(),
                ..scope
            },
            DocumentReadContext {
                actor_id: Uuid::new_v4(),
                ..scope
            },
            DocumentReadContext {
                session_id: Uuid::new_v4(),
                ..scope
            },
            DocumentReadContext {
                module_slug: "other",
                ..scope
            },
            DocumentReadContext {
                operation: "admin/record",
                ..scope
            },
            DocumentReadContext {
                nonce: "other",
                ..scope
            },
            DocumentReadContext {
                locale: "ru",
                ..scope
            },
            DocumentReadContext {
                fallback_locale: "en",
                ..scope
            },
        ] {
            assert!(
                !changed
                    .project(&query, empty.clone())
                    .unwrap()
                    .matches_initial(first.binding(), first.value())
            );
        }
        assert_eq!(
            DocumentReadContext { nonce: "", ..scope }.project(&query, empty.clone()),
            Err(DocumentReadError::InvalidRequest)
        );
        assert_eq!(
            DocumentReadContext {
                session_id: Uuid::nil(),
                ..scope
            }
            .project(&query, empty.clone()),
            Err(DocumentReadError::PermissionDenied)
        );
        assert!(!first.matches_initial("invalid", first.value()));
        // A valid marker is insufficient if the serialized initial value
        // or the freshly received value does not match.
        assert!(!first.matches_initial(first.binding(), &result()));
        let mut malformed = serde_json::to_value(&first).unwrap();
        malformed["value"] = result();
        let malformed: DocumentReadProjection<Value> = serde_json::from_value(malformed).unwrap();
        assert!(!malformed.matches_initial(first.binding(), first.value()));
    }
}
