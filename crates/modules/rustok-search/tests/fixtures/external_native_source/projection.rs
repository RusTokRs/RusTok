use chrono::{DateTime, Utc};
use rustok_search_ports::SearchProjectionDocument;
use serde_json::json;
use uuid::Uuid;

pub const SLUG: &str = "third_party_classifieds";
pub const ENTITY: &str = "classified_ad";

// The producer's mapping needs only the data contract and value types.
pub fn project(
    tenant: Uuid,
    id: Uuid,
    title: String,
    now: DateTime<Utc>,
) -> SearchProjectionDocument {
    SearchProjectionDocument {
        document_key: format!("{SLUG}:{tenant}:{id}:en"),
        tenant_id: tenant,
        document_id: id,
        source_module: SLUG.into(),
        entity_type: ENTITY.into(),
        locale: "en".into(),
        status: "published".into(),
        is_public: true,
        title,
        subtitle: None,
        slug: None,
        handle: None,
        body: String::new(),
        keywords_text: String::new(),
        facets: json!({}),
        payload: json!({
            "module_record": { "route": format!("/en/modules/third-party-classifieds?id={id}") }
        }),
        published_at: Some(now),
        created_at: now,
        updated_at: now,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustok_search_ports::SearchProjectionPage;

    #[test]
    fn independent_producer_emits_search_page() {
        let tenant = Uuid::from_u128(1);
        let id = Uuid::from_u128(2);
        let now = chrono::DateTime::from_timestamp(1_000, 0).unwrap();
        let page = SearchProjectionPage {
            documents: vec![project(tenant, id, "Owner title".into(), now)],
            next_cursor: Some(id.to_string()),
        };
        let serialized = serde_json::to_string(&page).unwrap();
        let decoded: SearchProjectionPage = serde_json::from_str(&serialized).unwrap();
        assert_eq!(decoded.next_cursor, Some(id.to_string()));
        let [doc] = decoded.documents.as_slice() else {
            panic!("one projected document expected");
        };
        assert_eq!(doc.tenant_id, tenant);
        assert_eq!(doc.document_id, id);
        assert_eq!(doc.source_module, SLUG);
        assert_eq!(doc.entity_type, ENTITY);
        assert_eq!(doc.document_key, format!("{SLUG}:{tenant}:{id}:en"));
        assert_eq!(doc.title, "Owner title");
        assert_eq!(doc.published_at, Some(now));
    }
}
