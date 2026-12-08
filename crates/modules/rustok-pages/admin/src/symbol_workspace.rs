//! Translate a Pages catalog definition to an in-memory Fly section and back.
//! Only the selected root's children, styles and assets belong to the symbol.

use fly::{DocumentKind, GrapesJsCodec, ProjectDocument, SequentialIdGenerator, SymbolDescriptor};
use serde_json::{Value, json};

use crate::model::SiteSymbolSummary;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug)]
pub(crate) struct SymbolWorkspace {
    source: Value,
    root_id: String,
    document: ProjectDocument,
}

impl SymbolWorkspace {
    pub(crate) fn open(
        symbol_id: &str,
        content_json: &str,
        catalog: &[SiteSymbolSummary],
    ) -> Result<Self, String> {
        if content_json.len() > fly::MAX_SYMBOL_DEFINITION_BYTES {
            return Err("Site symbol exceeds its size limit".into());
        }
        let mut source: Value =
            serde_json::from_str(content_json).map_err(|error| error.to_string())?;
        let source_object = source
            .as_object_mut()
            .ok_or("Site symbol must be an object")?;
        source_object.insert("id".into(), Value::String(symbol_id.into()));
        let descriptor = SymbolDescriptor::from_value(&source).ok_or("Invalid Fly site symbol")?;

        let by_id: BTreeMap<_, _> = catalog
            .iter()
            .map(|symbol| (symbol.symbol_id.as_str(), symbol.content_json.as_str()))
            .collect();
        let mut visited = BTreeSet::new();
        let mut pending = fly::symbol_references(&descriptor.components);
        let mut dependencies = Vec::new();
        while let Some(id) = pending.pop() {
            if id == symbol_id {
                return Err("A site symbol cannot include itself".into());
            }
            if !visited.insert(id.clone()) {
                continue;
            }
            let raw = by_id
                .get(id.as_str())
                .ok_or_else(|| format!("Missing site symbol: {id}"))?;
            let value: Value = serde_json::from_str(raw).map_err(|error| error.to_string())?;
            let dependency = SymbolDescriptor::from_value(&value)
                .filter(|definition| definition.id == id)
                .ok_or_else(|| format!("Invalid site symbol: {id}"))?;
            pending.extend(fly::symbol_references(&dependency.components));
            dependencies.push(value);
        }

        let mut document = GrapesJsCodec::decode_value(json!({
            "pages": [{
                "component": {"type": "wrapper", "components": descriptor.components}
            }],
            "styles": descriptor.styles,
            "assets": descriptor.assets,
        }))
        .map_err(|error| error.to_string())?;
        document.set_document_kind(DocumentKind::SectionSymbol);
        fly::set_symbol_descriptors(&mut document, dependencies);
        document.ensure_stable_ids(&mut SequentialIdGenerator::new("symbol-editor"));
        let [page] = document.project().pages.as_slice() else {
            return Err("Expected one Fly section".into());
        };
        let root_id = page
            .component
            .as_ref()
            .and_then(|root| root.id())
            .ok_or("Fly section root has no ID")?
            .to_owned();
        fly::resolve_symbol_instances(&document).map_err(|error| error.to_string())?;
        Ok(Self {
            source,
            root_id,
            document,
        })
    }

    pub(crate) fn document(&self) -> ProjectDocument {
        self.document.clone()
    }

    pub(crate) fn encode(&self, document: &ProjectDocument) -> Result<String, String> {
        let project = document.project();
        let [page] = project.pages.as_slice() else {
            return Err("A site symbol must contain exactly one Fly section".into());
        };
        let root = page
            .component
            .as_ref()
            .and_then(|root| root.as_object())
            .filter(|root| root.id() == Some(&self.root_id))
            .ok_or("Fly section root was replaced")?;
        if document.document_kind() != DocumentKind::SectionSymbol {
            return Err("This Fly document is not a site symbol".into());
        }
        let report = fly::validate_project(
            document,
            &fly::RegistrySet::with_builtins(),
            fly::ValidationLimits::default(),
        );
        if let Some(error) = report.errors().next() {
            return Err(error.message.clone());
        }
        let mut contents = self
            .source
            .as_object()
            .cloned()
            .ok_or("Site symbol must be an object")?;
        contents.insert("components".into(), json!(root.children()));
        contents.insert("styles".into(), json!(project.styles));
        contents.insert("assets".into(), json!(project.assets));
        let encoded = serde_json::to_string(&contents).map_err(|error| error.to_string())?;
        if encoded.len() > fly::MAX_SYMBOL_DEFINITION_BYTES {
            return Err("Site symbol exceeds its size limit".into());
        }
        Ok(encoded)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn section_round_trip_keeps_instances_thin_and_does_not_store_the_preview_catalog() {
        let source = json!({
            "id": "header", "custom": {"keep": true},
            "components": [{"id": "logo-instance", "type": "symbol", "symbolId": "logo"}],
            "styles": [], "assets": []
        });
        let logo = SiteSymbolSummary {
            symbol_id: "logo".into(),
            locale: "en".into(),
            name: None,
            revision: "logo-revision".into(),
            content_json: json!({"id": "logo", "components": [
                {"id": "logo-copy", "type": "text", "content": "Brand"}
            ]})
            .to_string(),
            created_at: String::new(),
            updated_at: String::new(),
        };
        let workspace = SymbolWorkspace::open("header", &source.to_string(), &[logo]).unwrap();
        let document = workspace.document();
        assert_eq!(document.document_kind(), DocumentKind::SectionSymbol);
        assert_eq!(
            fly::resolve_symbol_instances(&document)
                .unwrap()
                .project()
                .pages
                .len(),
            1
        );
        let saved: Value = serde_json::from_str(&workspace.encode(&document).unwrap()).unwrap();
        assert_eq!(saved["custom"], source["custom"]);
        assert_eq!(saved["components"][0]["symbolId"], "logo");
        assert!(
            saved["components"][0]["components"]
                .as_array()
                .is_none_or(Vec::is_empty)
        );
        assert!(saved.get("flySymbols").is_none());
        assert!(saved.get("pages").is_none());
    }

    #[test]
    fn section_rejects_missing_dependencies_and_refuses_to_save_replaced_roots() {
        let missing = json!({"components": [{"type": "symbol", "symbolId": "absent"}]});
        assert!(SymbolWorkspace::open("header", &missing.to_string(), &[]).is_err());
        let workspace = SymbolWorkspace::open("header", r#"{"components":[]}"#, &[]).unwrap();
        let mut wrong = workspace.document();
        wrong.project_mut().pages.clear();
        assert!(workspace.encode(&wrong).is_err());
    }
}
