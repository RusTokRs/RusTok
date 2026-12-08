//! Non-persistent layout projection for an exact localized Fly body.
//!
//! Template headers and footers are thin symbol references. Resolve them from
//! the Pages catalog *after* composing the body's single root so that the
//! existing symbol cycle, identifier and publish sanitization checks still run.
use std::collections::BTreeSet;

use fly::{ComponentNode, ComponentObject, GrapesJsCodec};
use serde_json::Value;

use crate::error::{PagesError, PagesResult};

use super::symbols::{apply_site_symbols_to_content, replace_symbol_block};

pub(crate) fn compose_layout_document(
    content: &str,
    header: &[String],
    footer: &[String],
    symbols: &[Value],
) -> PagesResult<String> {
    if header.is_empty() && footer.is_empty() {
        return apply_site_symbols_to_content(content, symbols);
    }
    // The store, not an embedded authoring copy, is authoritative even when
    // the caller supplies a stale flySymbols block.
    let source = replace_symbol_block(content, symbols.to_vec())?;
    let mut document = GrapesJsCodec::decode_str(&source)
        .map_err(|error| PagesError::validation(format!("Invalid layout document: {error}")))?;
    if document.project().pages.len() != 1 {
        return Err(PagesError::validation(
            "A template layout requires exactly one Fly page",
        ));
    }
    let mut used = fly::project_identity_ids(&document);
    let root = document.project_mut().pages[0]
        .component
        .as_mut()
        .and_then(ComponentNode::as_object_mut)
        .ok_or_else(|| PagesError::validation("A template layout requires an object page root"))?;
    let children = root.children_mut().ok_or_else(|| {
        PagesError::validation("A template layout cannot wrap opaque page children")
    })?;
    let mut combined = Vec::with_capacity(header.len() + children.len() + footer.len());
    for (index, symbol_id) in header.iter().enumerate() {
        combined.push(reference_node("header", index, symbol_id, &mut used)?);
    }
    combined.append(children);
    for (index, symbol_id) in footer.iter().enumerate() {
        combined.push(reference_node("footer", index, symbol_id, &mut used)?);
    }
    *children = combined;
    let value = GrapesJsCodec::encode_value(&document).map_err(|error| {
        PagesError::validation(format!("Cannot encode template layout: {error}"))
    })?;
    let content = serde_json::to_string(&value).map_err(|error| {
        PagesError::validation(format!("Cannot serialize template layout: {error}"))
    })?;
    apply_site_symbols_to_content(&content, symbols)
}

fn reference_node(
    slot: &str,
    index: usize,
    symbol_id: &str,
    used: &mut BTreeSet<String>,
) -> PagesResult<ComponentNode> {
    fly::validate_identifier(symbol_id).map_err(PagesError::validation)?;
    let base = format!("layout-{slot}-{}", index + 1);
    let mut id = base.clone();
    let mut suffix = 2usize;
    while used.contains(&id) {
        id = format!("{base}-{suffix}");
        suffix += 1;
        fly::validate_identifier(&id).map_err(PagesError::validation)?;
    }
    used.insert(id.clone());
    let mut attributes = serde_json::Map::new();
    attributes.insert(
        "data-fly-layout-slot".to_string(),
        Value::String(slot.to_string()),
    );
    attributes.insert(
        "data-fly-locked".to_string(),
        Value::String("true".to_string()),
    );
    Ok(ComponentNode::Object(Box::new(ComponentObject {
        id: Some(id),
        component_type: Some("symbol".to_string()),
        tag_name: Some(slot.to_string()),
        symbol_id: Some(symbol_id.to_string()),
        attributes,
        ..ComponentObject::default()
    })))
}

/// Strips layout-injected nodes (`data-fly-layout-slot`) from a document, ensuring
/// that only authored page body components are saved to persistence.
pub(crate) fn strip_layout_nodes(content: &str) -> PagesResult<String> {
    if !content.contains("data-fly-layout-slot") {
        return Ok(content.to_string());
    }
    let mut document = GrapesJsCodec::decode_str(content)
        .map_err(|error| PagesError::validation(format!("Invalid document: {error}")))?;
    for page in &mut document.project_mut().pages {
        if let Some(children) = page
            .component
            .as_mut()
            .and_then(ComponentNode::as_object_mut)
            .and_then(ComponentObject::children_mut)
        {
            children.retain(|node| {
                node.as_object()
                    .is_none_or(|obj| !obj.attributes.contains_key("data-fly-layout-slot"))
            });
        }
    }
    let value = GrapesJsCodec::encode_value(&document)
        .map_err(|error| PagesError::validation(format!("Cannot encode document: {error}")))?;
    serde_json::to_string(&value)
        .map_err(|error| PagesError::validation(format!("Cannot serialize document: {error}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn body() -> String {
        json!({"pages": [{"id": "landing", "component": {"id": "root", "type": "wrapper", "components": [
            {"id": "layout-header-1", "type": "text", "content": "Body"}
        ]}}]}).to_string()
    }

    fn symbols() -> Vec<Value> {
        vec![
            json!({"id": "site-header", "components": [{"id": "heading", "type": "text", "content": "Header"}]}),
            json!({"id": "site-footer", "components": [{"id": "copyright", "type": "text", "content": "Footer"}]}),
        ]
    }

    #[test]
    fn layout_wraps_body_without_mutating_it_or_leaking_authoring_state() {
        let source = body();
        let result = compose_layout_document(
            &source,
            &["site-header".into()],
            &["site-footer".into()],
            &symbols(),
        )
        .expect("valid symbols and one page");
        assert_eq!(source, body());
        assert_eq!(
            result,
            compose_layout_document(
                &source,
                &["site-header".into()],
                &["site-footer".into()],
                &symbols()
            )
            .unwrap()
        );
        let project: Value = serde_json::from_str(&result).unwrap();
        assert!(project.get("flySymbols").is_none());
        assert!(project.get("flySymbolsRevision").is_none());
        let nodes = project["pages"][0]["component"]["components"]
            .as_array()
            .unwrap();
        assert_eq!(nodes.len(), 3);
        assert_eq!(nodes[0]["tagName"], "header");
        assert_eq!(nodes[1]["content"], "Body");
        assert_eq!(nodes[2]["tagName"], "footer");
        assert_eq!(nodes[0]["components"][0]["content"], "Header");
        assert_eq!(nodes[2]["components"][0]["content"], "Footer");
        assert!(nodes[0].get("symbolId").is_none());
        assert_ne!(
            nodes[0]["id"], nodes[1]["id"],
            "generated IDs cannot shadow body IDs"
        );
    }

    #[test]
    fn layout_ids_do_not_shadow_opaque_components_html_anchors_or_forms() {
        let authored = json!([
            {"id": "opaque-host", "type": "wrapper", "components": {"id": "layout-header-1", "type": "text"}},
            {"id": "section", "type": "text", "attributes": {"id": "layout-header-1-2"}, "content": "Anchor"},
            {"id": "form-node", "type": "form", "flyForm": {"id": "layout-header-1-3", "action_url": "/signup"}},
            {"id": "link", "type": "link", "attributes": {"href": "#layout-header-1-2", "id": "layout-footer-1"}}
        ]);
        let source = json!({"pages": [{"id": "landing", "component": {
            "id": "root",
            "type": "wrapper",
            "components": authored.clone()
        }}]})
        .to_string();
        let source_document = GrapesJsCodec::decode_str(&source).expect("authored project");
        let canonical_source = GrapesJsCodec::encode_value(&source_document).expect("Fly encoding");
        let authored = &canonical_source["pages"][0]["component"]["components"];
        let compose = || {
            compose_layout_document(
                &source,
                &["site-header".into()],
                &["site-footer".into()],
                &symbols(),
            )
            .expect("layout projection")
        };
        let composed = compose();
        assert_eq!(composed, compose(), "slot identities must be deterministic");
        let project: Value = serde_json::from_str(&composed).expect("Fly projection");
        let nodes = project["pages"][0]["component"]["components"]
            .as_array()
            .expect("root children");
        assert_eq!(nodes[0]["id"], "layout-header-1-4");
        assert_eq!(nodes[5]["id"], "layout-footer-1-2");
        assert_eq!(&nodes[1..5], authored.as_array().expect("authored nodes"));
        let restored: Value =
            serde_json::from_str(&strip_layout_nodes(&composed).expect("remove projected slots"))
                .expect("authored body");
        assert_eq!(&restored["pages"][0]["component"]["components"], authored);
    }

    #[test]
    fn missing_symbol_and_multiple_pages_fail_closed() {
        assert!(compose_layout_document(&body(), &["absent".into()], &[], &symbols()).is_err());
        let many = json!({"pages": [{"component": {"id":"one", "type":"wrapper"}}, {"component": {"id":"two", "type":"wrapper"}}]}).to_string();
        assert!(compose_layout_document(&many, &["site-header".into()], &[], &symbols()).is_err());
    }

    #[test]
    fn strip_layout_nodes_removes_injected_slots_and_preserves_body() {
        let source = body();
        let composed = compose_layout_document(
            &source,
            &["site-header".into()],
            &["site-footer".into()],
            &symbols(),
        )
        .expect("composed layout");
        assert!(composed.contains("data-fly-layout-slot"));
        let stripped = strip_layout_nodes(&composed).expect("strip layout nodes");
        assert!(!stripped.contains("data-fly-layout-slot"));
        let doc: Value = serde_json::from_str(&stripped).unwrap();
        let components = doc["pages"][0]["component"]["components"]
            .as_array()
            .unwrap();
        assert_eq!(components.len(), 1);
        assert_eq!(components[0]["content"], "Body");
    }
}
