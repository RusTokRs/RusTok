use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    sync::Arc,
};

use rustok_core::ModuleRuntimeExtensions;
pub use rustok_index_ports::{
    IndexSource, IndexSourceCursor, IndexSourceError, IndexSourceFailure, IndexSourceFailureKind,
    IndexSourceLoadBatch, IndexSourceLoadRequest, IndexSourcePage, IndexSourceScanRequest,
};

use crate::domain::{SchemaIdentity, SchemaRef};

use super::IndexSchemaSourceCatalog;

const MAX_SOURCE_NAME_BYTES: usize = 128;

#[derive(Clone)]
pub struct IndexSourceDescriptor {
    owner_module: String,
    source_name: String,
    schemas: Vec<SchemaRef>,
    source: Arc<dyn IndexSource>,
}

impl IndexSourceDescriptor {
    pub fn owner_module(&self) -> &str {
        &self.owner_module
    }

    pub fn source_name(&self) -> &str {
        &self.source_name
    }

    pub fn schemas(&self) -> &[SchemaRef] {
        &self.schemas
    }
}

impl fmt::Debug for IndexSourceDescriptor {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("IndexSourceDescriptor")
            .field("owner_module", &self.owner_module)
            .field("source_name", &self.source_name)
            .field("schemas", &self.schemas)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Default)]
pub struct IndexSourceCatalog {
    sources: BTreeMap<String, IndexSourceDescriptor>,
    schema_sources: BTreeMap<SchemaRef, String>,
    identity_sources: BTreeMap<SchemaIdentity, (String, String)>,
}

impl fmt::Debug for IndexSourceCatalog {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("IndexSourceCatalog")
            .field("sources", &self.sources)
            .field("schema_sources", &self.schema_sources)
            .finish()
    }
}

impl IndexSourceCatalog {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.sources.len()
    }

    pub fn is_empty(&self) -> bool {
        self.sources.is_empty()
    }

    pub fn get(&self, source_name: &str) -> Option<&IndexSourceDescriptor> {
        self.sources.get(source_name)
    }

    pub fn source_for_schema(&self, schema: &SchemaRef) -> Option<&IndexSourceDescriptor> {
        self.schema_sources
            .get(schema)
            .and_then(|source_name| self.sources.get(source_name))
    }

    pub fn iter(&self) -> impl Iterator<Item = &IndexSourceDescriptor> {
        self.sources.values()
    }

    pub fn register<S>(
        &mut self,
        owner_module: impl Into<String>,
        source_name: impl Into<String>,
        schemas: impl IntoIterator<Item = SchemaRef>,
        source: S,
    ) -> Result<(), IndexSourceError>
    where
        S: IndexSource + 'static,
    {
        self.register_boxed(owner_module, source_name, schemas, Arc::new(source))
    }

    pub fn register_boxed(
        &mut self,
        owner_module: impl Into<String>,
        source_name: impl Into<String>,
        schemas: impl IntoIterator<Item = SchemaRef>,
        source: Arc<dyn IndexSource>,
    ) -> Result<(), IndexSourceError> {
        let owner_module = owner_module.into();
        let source_name = source_name.into();
        if !valid_owner_module(&owner_module) {
            return Err(IndexSourceError::InvalidOwnerModule(owner_module));
        }
        if !valid_machine_name(&source_name, MAX_SOURCE_NAME_BYTES) {
            return Err(IndexSourceError::InvalidSourceName(source_name));
        }
        if self.sources.contains_key(&source_name) {
            return Err(IndexSourceError::DuplicateSourceName(source_name));
        }

        let mut unique_schemas = BTreeSet::new();
        for schema in schemas {
            if !unique_schemas.insert(schema.clone()) {
                return Err(IndexSourceError::DuplicateSchemaDeclaration {
                    source_name,
                    schema,
                });
            }
        }
        if unique_schemas.is_empty() {
            return Err(IndexSourceError::EmptySchemaSet(source_name));
        }

        for schema in &unique_schemas {
            if let Some(existing_source) = self.schema_sources.get(schema) {
                return Err(IndexSourceError::SchemaSourceConflict {
                    schema: schema.clone(),
                    existing_source: existing_source.clone(),
                    incoming_source: source_name.clone(),
                });
            }
            if let Some((existing_owner, existing_source)) = self
                .identity_sources
                .get(&schema.identity())
                .filter(|(existing_owner, existing_source)| {
                    existing_owner.as_str() != owner_module.as_str()
                        || existing_source.as_str() != source_name.as_str()
                })
            {
                return Err(IndexSourceError::SchemaIdentitySourceConflict {
                    identity: schema.identity(),
                    existing_owner: existing_owner.clone(),
                    existing_source: existing_source.clone(),
                    incoming_owner: owner_module.clone(),
                    incoming_source: source_name.clone(),
                });
            }
        }

        let schemas = unique_schemas.into_iter().collect::<Vec<_>>();
        for schema in &schemas {
            self.schema_sources
                .insert(schema.clone(), source_name.clone());
            self.identity_sources.insert(
                schema.identity(),
                (owner_module.clone(), source_name.clone()),
            );
        }
        self.sources.insert(
            source_name.clone(),
            IndexSourceDescriptor {
                owner_module,
                source_name,
                schemas,
                source,
            },
        );
        Ok(())
    }

    pub fn materialize(
        &self,
        schema_catalog: &IndexSchemaSourceCatalog,
    ) -> Result<SharedIndexSourceRegistry, IndexSourceError> {
        for descriptor in self.sources.values() {
            for schema in &descriptor.schemas {
                let published = schema_catalog.get(schema).ok_or_else(|| {
                    IndexSourceError::UnpublishedSourceSchema {
                        source_name: descriptor.source_name.clone(),
                        schema: schema.clone(),
                    }
                })?;
                if published.owner_module != descriptor.owner_module {
                    return Err(IndexSourceError::SourceSchemaOwnerMismatch {
                        source_name: descriptor.source_name.clone(),
                        schema: schema.clone(),
                        schema_owner: published.owner_module.clone(),
                        source_owner: descriptor.owner_module.clone(),
                    });
                }
            }
        }

        Ok(SharedIndexSourceRegistry(Arc::new(IndexSourceRegistry {
            sources: self.sources.clone(),
            schema_sources: self.schema_sources.clone(),
        })))
    }
}

#[derive(Clone)]
struct IndexSourceRegistry {
    sources: BTreeMap<String, IndexSourceDescriptor>,
    schema_sources: BTreeMap<SchemaRef, String>,
}

#[derive(Clone)]
pub struct SharedIndexSourceRegistry(Arc<IndexSourceRegistry>);

impl fmt::Debug for SharedIndexSourceRegistry {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SharedIndexSourceRegistry")
            .field("source_count", &self.len())
            .finish()
    }
}

impl SharedIndexSourceRegistry {
    pub fn len(&self) -> usize {
        self.0.sources.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.sources.is_empty()
    }

    pub fn get(&self, source_name: &str) -> Option<&IndexSourceDescriptor> {
        self.0.sources.get(source_name)
    }

    pub fn iter(&self) -> impl Iterator<Item = &IndexSourceDescriptor> {
        self.0.sources.values()
    }

    pub fn source_for_schema(&self, schema: &SchemaRef) -> Option<&IndexSourceDescriptor> {
        self.0
            .schema_sources
            .get(schema)
            .and_then(|source_name| self.0.sources.get(source_name))
    }

    pub async fn scan(
        &self,
        request: IndexSourceScanRequest,
    ) -> Result<IndexSourcePage, IndexSourceError> {
        let descriptor = self
            .source_for_schema(request.schema())
            .ok_or_else(|| IndexSourceError::UnknownSchemaSource(request.schema().clone()))?;
        let page = descriptor
            .source
            .scan(request.clone())
            .await
            .map_err(|failure| IndexSourceError::SourceFailure {
                source_name: descriptor.source_name.clone(),
                failure,
            })?;
        page.validate_for(&request)?;
        Ok(page)
    }

    pub async fn load(
        &self,
        request: IndexSourceLoadRequest,
    ) -> Result<IndexSourceLoadBatch, IndexSourceError> {
        let descriptor = self
            .source_for_schema(request.schema())
            .ok_or_else(|| IndexSourceError::UnknownSchemaSource(request.schema().clone()))?;
        let batch = descriptor
            .source
            .load(request.clone())
            .await
            .map_err(|failure| IndexSourceError::SourceFailure {
                source_name: descriptor.source_name.clone(),
                failure,
            })?;
        batch.validate_for(&request)?;
        Ok(batch)
    }
}

pub fn register_index_source<S>(
    extensions: &mut ModuleRuntimeExtensions,
    owner_module: impl Into<String>,
    source_name: impl Into<String>,
    schemas: impl IntoIterator<Item = SchemaRef>,
    source: S,
) -> Result<(), IndexSourceError>
where
    S: IndexSource + 'static,
{
    extensions
        .get_or_insert_with::<IndexSourceCatalog, _>(IndexSourceCatalog::new)
        .register(owner_module, source_name, schemas, source)
}

pub fn materialize_index_source_registry(
    extensions: &ModuleRuntimeExtensions,
) -> Result<Option<SharedIndexSourceRegistry>, IndexSourceError> {
    let Some(catalog) = extensions.get::<IndexSourceCatalog>() else {
        return Ok(None);
    };
    if catalog.is_empty() {
        return Ok(None);
    }
    let schema_catalog = extensions
        .get::<IndexSchemaSourceCatalog>()
        .ok_or(IndexSourceError::MissingSchemaCatalog)?;
    catalog.materialize(schema_catalog).map(Some)
}

fn valid_owner_module(value: &str) -> bool {
    valid_bounded_ascii(value, MAX_SOURCE_NAME_BYTES, false)
}

fn valid_machine_name(value: &str, max_bytes: usize) -> bool {
    valid_bounded_ascii(value, max_bytes, true)
}

fn valid_bounded_ascii(value: &str, max_bytes: usize, allow_dot: bool) -> bool {
    !value.is_empty()
        && value.len() <= max_bytes
        && value.bytes().all(|byte| {
            byte.is_ascii_lowercase()
                || byte.is_ascii_digit()
                || matches!(byte, b'-' | b'_')
                || (allow_dot && byte == b'.')
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{
        EntityName, FieldCardinality, FieldName, IndexField, IndexSchema, IndexValueType,
        LocaleMode, ModuleName, SchemaVersion,
    };
    use async_trait::async_trait;

    struct NoopSource;

    #[async_trait]
    impl IndexSource for NoopSource {
        async fn scan(
            &self,
            request: IndexSourceScanRequest,
        ) -> Result<IndexSourcePage, IndexSourceFailure> {
            Ok(IndexSourcePage::new(&request, Vec::new(), None).expect("valid empty final page"))
        }

        async fn load(
            &self,
            request: IndexSourceLoadRequest,
        ) -> Result<IndexSourceLoadBatch, IndexSourceFailure> {
            Ok(IndexSourceLoadBatch::new(&request, Vec::new()).expect("valid empty load"))
        }
    }

    fn schema_ref(version: u32) -> SchemaRef {
        SchemaRef {
            module: ModuleName::new("rustok-product").unwrap(),
            entity: EntityName::new("product").unwrap(),
            version: SchemaVersion::new(version),
        }
    }

    fn schema(version: u32) -> IndexSchema {
        IndexSchema {
            reference: schema_ref(version),
            locale_mode: LocaleMode::None,
            fields: vec![IndexField {
                name: FieldName::new("id").unwrap(),
                value_type: IndexValueType::Uuid,
                cardinality: FieldCardinality::One,
                nullable: false,
                selectable: true,
                filterable: true,
                sortable: true,
            }],
            links: Vec::new(),
        }
    }

    #[test]
    fn source_materialization_requires_exact_schema_owner() {
        let mut schemas = IndexSchemaSourceCatalog::new();
        schemas.register("product", schema(1)).unwrap();

        let mut sources = IndexSourceCatalog::new();
        sources
            .register("product", "product-primary", [schema_ref(1)], NoopSource)
            .unwrap();
        let shared = sources.materialize(&schemas).unwrap();

        assert_eq!(shared.len(), 1);
        assert_eq!(
            shared
                .source_for_schema(&schema_ref(1))
                .expect("source")
                .source_name(),
            "product-primary"
        );
    }

    #[test]
    fn schema_identity_cannot_move_between_replay_sources() {
        let mut sources = IndexSourceCatalog::new();
        sources
            .register("product", "product-primary", [schema_ref(1)], NoopSource)
            .unwrap();
        let error = sources
            .register("product", "product-secondary", [schema_ref(2)], NoopSource)
            .expect_err("schema identity replay source must stay stable");

        assert!(matches!(
            error,
            IndexSourceError::SchemaIdentitySourceConflict { .. }
        ));
    }
}
