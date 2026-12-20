mod cache;
mod consumer;
mod public_reader;
mod search;
mod source;

use rustok_api::{
    is_valid_module_slug,
    localized_index::{LocalizedIndexBinding, LocalizedIndexPublicReaders, LocalizedIndexSources},
};
use rustok_core::ModuleRuntimeExtensions;
use rustok_index::{
    DomainError, EntityName, FieldCardinality, FieldName, IndexField, IndexSchema, IndexValueType,
    LocaleMode, ModuleName, PostgresIndexQueryAdmissionCatalog, PostgresQueryEntityAdmission,
    SchemaRef, SchemaVersion, register_index_schema_source, register_postgres_index_source_factory,
};
use std::sync::Arc;

pub(super) fn register(extensions: &mut ModuleRuntimeExtensions) -> rustok_core::Result<()> {
    let Some(sources) = extensions.get::<LocalizedIndexSources>() else {
        return Ok(());
    };
    for source in sources.sources().to_vec() {
        if !is_valid_module_slug(source.module_slug) || !is_valid_module_slug(source.entity_type) {
            return Err(invalid("invalid source module or entity"));
        }
        let schema = schema(source.module_slug, source.entity_type).map_err(invalid)?;
        let reference = schema.reference.clone();
        let name = format!("{}-localized-records", source.module_slug);
        if let LocalizedIndexBinding::Remote {
            reader,
            discovery_key,
            storefront_route,
            public_cache,
        } = &source.binding
        {
            if !is_valid_module_slug(discovery_key) {
                return Err(invalid("invalid public discovery setting"));
            }
            if storefront_route.is_some_and(|route| route != source.module_slug.replace('_', "-")) {
                return Err(invalid("invalid localized storefront route"));
            }
            if *public_cache && storefront_route.is_none() {
                return Err(invalid("public detail cache requires a storefront route"));
            }
            search::register(
                extensions,
                search::Source {
                    module: source.module_slug,
                    entity: source.entity_type,
                    route: *storefront_route,
                    reader: reader.clone(),
                },
                discovery_key,
            )?;
            extensions
                .get_or_insert_with::<LocalizedIndexPublicReaders, _>(Default::default)
                .register(
                    source.module_slug,
                    Arc::new(public_reader::PublicReader {
                        reader: reader.clone(),
                        schema: reference.clone(),
                        module: source.module_slug,
                        discovery_key,
                        public_cache: *public_cache,
                    }),
                )
                .map_err(invalid)?;
        }
        let predicate = match &source.binding {
            LocalizedIndexBinding::Embedded {
                publication: Some(publication),
                ..
            } => {
                let tenants = rustok_modules::postgres_discovery_tenants(
                    source.module_slug,
                    publication.discovery_key,
                )
                .map_err(invalid)?;
                format!(
                    "({}) AND {{{{entity}}}}.tenant_id IN ({tenants})",
                    publication.postgres_freshness
                )
            }
            // Generic Index queries cannot perform a remote owner check.
            // The SQL admission contract requires the alias.
            _ => "FALSE AND {{entity}}.tenant_id IS NOT NULL".to_owned(),
        };
        let admission = PostgresQueryEntityAdmission::new(predicate).map_err(invalid)?;
        register_index_schema_source(extensions, source.module_slug, schema).map_err(invalid)?;
        let catalog = extensions
            .get_or_insert_with::<PostgresIndexQueryAdmissionCatalog, _>(Default::default);
        if matches!(
            &source.binding,
            LocalizedIndexBinding::Embedded {
                publication: Some(_),
                ..
            }
        ) {
            catalog.register_public_localized_browse(
                source.module_slug,
                reference.clone(),
                admission,
            )
        } else {
            catalog.register(source.module_slug, reference.clone(), admission)
        }
        .map_err(invalid)?;
        register_postgres_index_source_factory(
            extensions,
            source.module_slug,
            name.clone(),
            source::Factory {
                owner: source,
                reference,
                name,
            },
        )
        .map_err(invalid)?;
    }
    Ok(())
}

fn schema(slug: &str, entity: &str) -> Result<IndexSchema, DomainError> {
    let schema = IndexSchema {
        reference: SchemaRef {
            module: ModuleName::new(format!("rustok-{}", slug.replace('_', "-")))?,
            entity: EntityName::new(entity)?,
            version: SchemaVersion::INITIAL,
        },
        locale_mode: LocaleMode::Required,
        fields: [
            ("id", IndexValueType::Uuid),
            ("title", IndexValueType::String),
        ]
        .into_iter()
        .map(|(name, value_type)| {
            Ok(IndexField {
                name: FieldName::new(name)?,
                value_type,
                cardinality: FieldCardinality::One,
                nullable: false,
                selectable: true,
                filterable: true,
                sortable: true,
            })
        })
        .collect::<Result<_, DomainError>>()?,
        links: Vec::new(),
    };
    schema.validate()?;
    Ok(schema)
}

fn invalid(error: impl std::fmt::Display) -> rustok_core::Error {
    rustok_core::Error::Validation(format!(
        "Localized record Index registration failed: {error}"
    ))
}

async fn discovery_allowed(
    settings: &rustok_api::SharedStaticModuleSettingsReader,
    tenant: uuid::Uuid,
    module: &str,
    key: &str,
) -> Result<bool, rustok_api::PortError> {
    Ok(settings
        .settings(tenant, module)
        .await?
        .is_some_and(|state| {
            state.enabled == Some(true)
                && state.settings.get(key).and_then(serde_json::Value::as_bool) == Some(true)
        }))
}

#[cfg(test)]
mod tests;
