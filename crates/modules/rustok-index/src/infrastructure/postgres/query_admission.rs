use std::collections::BTreeMap;

use rustok_core::ModuleRuntimeExtensions;
use thiserror::Error;

use crate::{
    CompiledPostgresQuery, IndexQuery, PostgresQueryEntityAdmission,
    PostgresQueryEntityAdmissionApplyError, PostgresQueryEntityAdmissionError, SchemaFingerprint,
    SchemaRef, SchemaRegistry,
};

const ENTITY_ALIAS_TOKEN: &str = "{{entity}}";
const RUNTIME_PASSTHROUGH_OWNER: &str = "index";
const RUNTIME_PASSTHROUGH_RULE: &str = "{{entity}}.entity_id IS NOT NULL";
const ROOT_ALIAS: &str = "\"t0\"";
const ROOT_ANCHOR: &str = "\"t0\".is_deleted = FALSE";
const AVAILABILITY_LINK_ALIAS: &str = "availability_link";
const AVAILABILITY_TARGET_ALIAS: &str = "availability_target";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PostgresIndexQueryAdmissionDescriptor {
    owner_module: String,
    schema: SchemaRef,
    public_localized_browse: bool,
    rule: Option<PostgresQueryEntityAdmission>,
    admission: PostgresQueryEntityAdmission,
}

impl PostgresIndexQueryAdmissionDescriptor {
    pub fn owner_module(&self) -> &str {
        &self.owner_module
    }

    pub fn schema(&self) -> &SchemaRef {
        &self.schema
    }

    pub fn admission(&self) -> &PostgresQueryEntityAdmission {
        &self.admission
    }

    pub(super) fn allows_public_localized_browse(&self) -> bool {
        self.public_localized_browse
    }

    pub fn is_governed(&self) -> bool {
        self.rule.is_some()
    }
}

#[derive(Clone, Debug, Default)]
pub struct PostgresIndexQueryAdmissionCatalog {
    entries: BTreeMap<SchemaRef, PostgresIndexQueryAdmissionDescriptor>,
    required_link_targets: BTreeMap<SchemaRef, String>,
}

impl PostgresIndexQueryAdmissionCatalog {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty() && self.required_link_targets.is_empty()
    }

    pub fn link_availability_len(&self) -> usize {
        self.required_link_targets.len()
    }

    pub fn get(&self, schema: &SchemaRef) -> Option<&PostgresIndexQueryAdmissionDescriptor> {
        self.entries.get(schema)
    }

    pub(crate) fn entity_admission_for_query(
        &self,
        root: &SchemaRef,
    ) -> Option<&PostgresQueryEntityAdmission> {
        // All descriptors share the composite once any owner rule is registered.
        // A root without its own descriptor can still traverse governed targets.
        self.get(root)
            .or_else(|| self.entries.values().find(|entry| entry.is_governed()))
            .map(PostgresIndexQueryAdmissionDescriptor::admission)
    }

    pub fn iter(&self) -> impl Iterator<Item = &PostgresIndexQueryAdmissionDescriptor> {
        self.entries.values()
    }

    pub fn link_availability_iter(&self) -> impl Iterator<Item = (&SchemaRef, &str)> {
        self.required_link_targets
            .iter()
            .map(|(schema, owner)| (schema, owner.as_str()))
    }

    /// Publish the rule only if the combined owner predicate remains valid.
    pub fn register(
        &mut self,
        owner_module: impl Into<String>,
        schema: SchemaRef,
        admission: PostgresQueryEntityAdmission,
    ) -> Result<(), PostgresIndexQueryAdmissionError> {
        self.register_rule(owner_module.into(), schema, admission, false)
    }

    /// The caller attests that the rule checks exact-locale publication,
    /// owner revision and tenant discovery for this public title projection.
    pub fn register_public_localized_browse(
        &mut self,
        owner_module: impl Into<String>,
        schema: SchemaRef,
        admission: PostgresQueryEntityAdmission,
    ) -> Result<(), PostgresIndexQueryAdmissionError> {
        self.register_rule(owner_module.into(), schema, admission, true)
    }

    fn register_rule(
        &mut self,
        owner_module: String,
        schema: SchemaRef,
        admission: PostgresQueryEntityAdmission,
        public_localized_browse: bool,
    ) -> Result<(), PostgresIndexQueryAdmissionError> {
        validate_owner_module(&owner_module)?;
        if let Some(existing) = self.entries.get(&schema) {
            return Err(PostgresIndexQueryAdmissionError::DuplicateSchema {
                schema,
                existing_owner: existing.owner_module.clone(),
                incoming_owner: owner_module,
            });
        }
        self.insert_with_owner_composite(PostgresIndexQueryAdmissionDescriptor {
            owner_module,
            schema,
            public_localized_browse,
            rule: Some(admission.clone()),
            admission,
        })
    }

    pub fn require_current_link_targets(
        &mut self,
        owner_module: impl Into<String>,
        schema: SchemaRef,
    ) -> Result<(), PostgresIndexQueryAdmissionError> {
        let owner_module = owner_module.into();
        validate_owner_module(&owner_module)?;
        if let Some(existing_owner) = self.required_link_targets.get(&schema) {
            return Err(
                PostgresIndexQueryAdmissionError::DuplicateLinkAvailabilitySchema {
                    schema,
                    existing_owner: existing_owner.clone(),
                    incoming_owner: owner_module,
                },
            );
        }
        self.required_link_targets.insert(schema, owner_module);
        Ok(())
    }

    /// Applies owner admission and, for a governed root, availability for the linked paths used.
    /// Scalar-only queries therefore do not become dependent on unrelated linked target materialization.
    /// Every referenced hop must be current, even if some other child satisfies a filter.
    pub(crate) fn apply_query_admissions(
        &self,
        query: &IndexQuery,
        compiled: &mut CompiledPostgresQuery,
        registry: &SchemaRegistry,
    ) -> Result<(), PostgresIndexQueryAdmissionApplyError> {
        let owner = self.entity_admission_for_query(&query.schema);
        let targets = if self.required_link_targets.contains_key(&query.schema) {
            referenced_link_targets(query, registry)?
        } else {
            BTreeMap::new()
        };
        if targets.is_empty() {
            if let Some(admission) = owner {
                admission.apply(compiled)?;
            }
            return Ok(());
        }

        let owner_rules = self.owner_rules();
        let predicate =
            require_requested_link_targets_predicate(&targets, &owner_rules, ROOT_ALIAS, 1);
        compiled.rewrite_sql_atomically(|sql| apply_root_predicate(sql, &predicate, owner))
    }

    pub(crate) fn ensure_runtime_schema(
        &mut self,
        schema: SchemaRef,
    ) -> Result<(), PostgresIndexQueryAdmissionError> {
        if self.entries.contains_key(&schema) {
            return Ok(());
        }
        let admission = PostgresQueryEntityAdmission::new(RUNTIME_PASSTHROUGH_RULE)?;
        self.insert_with_owner_composite(PostgresIndexQueryAdmissionDescriptor {
            owner_module: RUNTIME_PASSTHROUGH_OWNER.to_owned(),
            schema,
            public_localized_browse: false,
            rule: None,
            admission,
        })
    }

    fn owner_rules(&self) -> BTreeMap<SchemaRef, String> {
        self.entries
            .values()
            .filter_map(|descriptor| {
                descriptor
                    .rule
                    .as_ref()
                    .map(|rule| (descriptor.schema.clone(), rule.template().to_owned()))
            })
            .collect()
    }

    fn insert_with_owner_composite(
        &mut self,
        mut incoming: PostgresIndexQueryAdmissionDescriptor,
    ) -> Result<(), PostgresIndexQueryAdmissionError> {
        let mut owner_rules = self.owner_rules();
        if let Some(rule) = &incoming.rule {
            owner_rules.insert(incoming.schema.clone(), rule.template().to_owned());
        }

        if !owner_rules.is_empty() {
            // Validate the prospective dispatch before changing the catalog:
            // a failed registration must not reserve a schema or affect link lookups.
            let composite = PostgresQueryEntityAdmission::new(owner_dispatch_for_alias(
                &owner_rules,
                ENTITY_ALIAS_TOKEN,
            ))?;
            for descriptor in self.entries.values_mut() {
                descriptor.admission = composite.clone();
            }
            incoming.admission = composite;
        }
        self.entries.insert(incoming.schema.clone(), incoming);
        Ok(())
    }
}

struct RequiredLinkTarget {
    schema: SchemaRef,
    fingerprint: SchemaFingerprint,
    children: BTreeMap<String, RequiredLinkTarget>,
}

// Share common prefixes so each requested edge is checked only once per source row.
fn referenced_link_targets(
    query: &IndexQuery,
    registry: &SchemaRegistry,
) -> Result<BTreeMap<String, RequiredLinkTarget>, PostgresIndexQueryAdmissionApplyError> {
    let mut targets = BTreeMap::new();
    for path in query.referenced_paths() {
        let mut parent = &query.schema;
        let mut children = &mut targets;
        for name in path.links() {
            let target = registry
                .get(parent)
                .and_then(|source| source.schema.links.iter().find(|link| link.name == *name))
                .and_then(|link| registry.get(&link.target_schema))
                .ok_or(PostgresIndexQueryAdmissionApplyError::MissingLinkContract)?;
            parent = &target.schema.reference;
            children = &mut children
                .entry(name.as_str().to_owned())
                .or_insert_with(|| RequiredLinkTarget {
                    schema: parent.clone(),
                    fingerprint: target.fingerprint,
                    children: BTreeMap::new(),
                })
                .children;
        }
    }
    Ok(targets)
}

#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum PostgresIndexQueryAdmissionError {
    #[error("PostgreSQL Index query admission owner module is invalid: {0}")]
    InvalidOwnerModule(String),
    #[error(
        "PostgreSQL Index query admission for {schema} has multiple owners: existing={existing_owner}, incoming={incoming_owner}"
    )]
    DuplicateSchema {
        schema: SchemaRef,
        existing_owner: String,
        incoming_owner: String,
    },
    #[error(
        "PostgreSQL Index link-target availability for {schema} has multiple owners: existing={existing_owner}, incoming={incoming_owner}"
    )]
    DuplicateLinkAvailabilitySchema {
        schema: SchemaRef,
        existing_owner: String,
        incoming_owner: String,
    },
    #[error(transparent)]
    InvalidAdmission(#[from] PostgresQueryEntityAdmissionError),
}

#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub(crate) enum PostgresIndexQueryAdmissionApplyError {
    #[error(transparent)]
    OwnerAdmission(#[from] PostgresQueryEntityAdmissionApplyError),
    #[error("selected Index schema is missing a referenced link target contract")]
    MissingLinkContract,
    #[error(
        "compiled PostgreSQL query root admission anchor count is {actual}, expected exactly one"
    )]
    RootAnchorMismatch { actual: usize },
}

pub fn register_postgres_index_query_admission(
    extensions: &mut ModuleRuntimeExtensions,
    owner_module: impl Into<String>,
    schema: SchemaRef,
    admission: PostgresQueryEntityAdmission,
) -> Result<(), PostgresIndexQueryAdmissionError> {
    extensions
        .get_or_insert_with::<PostgresIndexQueryAdmissionCatalog, _>(
            PostgresIndexQueryAdmissionCatalog::new,
        )
        .register(owner_module, schema, admission)
}

pub fn register_postgres_index_query_link_target_availability(
    extensions: &mut ModuleRuntimeExtensions,
    owner_module: impl Into<String>,
    schema: SchemaRef,
) -> Result<(), PostgresIndexQueryAdmissionError> {
    extensions
        .get_or_insert_with::<PostgresIndexQueryAdmissionCatalog, _>(
            PostgresIndexQueryAdmissionCatalog::new,
        )
        .require_current_link_targets(owner_module, schema)
}

fn apply_root_predicate(
    sql: &mut String,
    predicate: &str,
    owner: Option<&PostgresQueryEntityAdmission>,
) -> Result<(), PostgresIndexQueryAdmissionApplyError> {
    let actual = sql.matches(ROOT_ANCHOR).count();
    if actual != 1 {
        return Err(PostgresIndexQueryAdmissionApplyError::RootAnchorMismatch { actual });
    }
    if let Some(owner) = owner {
        owner.apply_to_statement_with_root_predicate(sql, predicate)?;
    } else {
        *sql = sql.replacen(ROOT_ANCHOR, &format!("{ROOT_ANCHOR} AND ({predicate})"), 1);
    }
    Ok(())
}

fn require_requested_link_targets_predicate(
    targets: &BTreeMap<String, RequiredLinkTarget>,
    owner_rules: &BTreeMap<SchemaRef, String>,
    root: &str,
    depth: usize,
) -> String {
    let alias = |prefix: &str| {
        if depth == 1 {
            prefix.to_owned()
        } else {
            format!("{prefix}_{depth}")
        }
    };
    let link = alias(AVAILABILITY_LINK_ALIAS);
    let target = alias(AVAILABILITY_TARGET_ALIAS);
    let requested_links = targets
        .keys()
        .map(|name| format!("'{}'", sql_literal(name)))
        .collect::<Vec<_>>()
        .join(", ");
    let target_contracts = targets
        .iter()
        .map(|(name, contract)| {
            let guard = schema_guard_for_alias(&contract.schema, &target);
            let mut predicate = format!(
                "{link}.link_name = '{}' AND {guard} AND {target}.schema_fingerprint = '{}'",
                sql_literal(name),
                contract.fingerprint
            );
            if !contract.children.is_empty() {
                let children = require_requested_link_targets_predicate(
                    &contract.children,
                    owner_rules,
                    &target,
                    depth + 1,
                );
                predicate.push_str(&format!(" AND {children}"));
            }
            format!("({predicate})")
        })
        .collect::<Vec<_>>()
        .join(" OR ");
    let target_owner_admission = owner_dispatch_for_alias(owner_rules, &target);
    format!(
        "NOT EXISTS (SELECT 1 FROM index_links AS {link} WHERE {link}.tenant_id = {root}.tenant_id AND {link}.source_module = {root}.module_name AND {link}.source_entity = {root}.entity_name AND {link}.source_schema_version = {root}.schema_version AND {link}.source_entity_id = {root}.entity_id AND {link}.source_locale_key = {root}.locale_key AND {link}.source_version = {root}.source_version AND {link}.link_name IN ({requested_links}) AND NOT EXISTS (SELECT 1 FROM index_entities AS {target} WHERE {target}.tenant_id = {link}.tenant_id AND {target}.module_name = {link}.target_module AND {target}.entity_name = {link}.target_entity AND {target}.schema_version = {link}.target_schema_version AND {target}.entity_id = {link}.target_entity_id AND {target}.locale_key = {link}.target_locale_key AND {target}.is_deleted = FALSE AND ({target_contracts}) AND ({target_owner_admission})))",
    )
}

fn owner_dispatch_for_alias(owner_rules: &BTreeMap<SchemaRef, String>, alias: &str) -> String {
    if owner_rules.is_empty() {
        return "TRUE".to_owned();
    }
    let guards = owner_rules
        .keys()
        .map(|schema| schema_guard_for_alias(schema, alias))
        .collect::<Vec<_>>();
    let allowed = owner_rules
        .iter()
        .map(|(schema, rule)| {
            format!(
                "({} AND ({}))",
                schema_guard_for_alias(schema, alias),
                rule.replace(ENTITY_ALIAS_TOKEN, alias)
            )
        })
        .collect::<Vec<_>>();
    format!(
        "(NOT ({}) OR {})",
        guards.join(" OR "),
        allowed.join(" OR ")
    )
}

fn schema_guard_for_alias(schema: &SchemaRef, alias: &str) -> String {
    format!(
        "({alias}.module_name = '{}' AND {alias}.entity_name = '{}' AND {alias}.schema_version = {})",
        sql_literal(schema.module.as_str()),
        sql_literal(schema.entity.as_str()),
        schema.version.get(),
    )
}

fn sql_literal(value: &str) -> String {
    value.replace('\'', "''")
}

fn validate_owner_module(value: &str) -> Result<(), PostgresIndexQueryAdmissionError> {
    let valid = !value.is_empty()
        && value.len() <= 128
        && value.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'-' | b'_')
        });
    if valid {
        Ok(())
    } else {
        Err(PostgresIndexQueryAdmissionError::InvalidOwnerModule(
            value.to_owned(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        EntityName, FieldName, FieldPath, FilterExpr, IndexQueryScope, IndexValue, LinkName,
        LocaleKey, ModuleName, OrderDirection, OrderExpr, Pagination, SchemaVersion,
    };
    use uuid::Uuid;

    fn schema(entity: &str) -> SchemaRef {
        SchemaRef {
            module: ModuleName::new("catalog").unwrap(),
            entity: EntityName::new(entity).unwrap(),
            version: SchemaVersion::INITIAL,
        }
    }

    fn query_with_fields(fields: Vec<FieldPath>) -> IndexQuery {
        IndexQuery {
            scope: IndexQueryScope {
                tenant_id: Uuid::new_v4(),
                locale: Some(LocaleKey::new("en").unwrap()),
            },
            schema: schema("product"),
            fields,
            filter: None,
            order_by: Vec::new(),
            pagination: Pagination::Offset {
                limit: 10,
                offset: 0,
            },
            include_exact_count: true,
        }
    }

    fn registry() -> SchemaRegistry {
        use crate::{
            FieldCardinality, IndexField, IndexLink, IndexSchema, IndexValueType, LinkCardinality,
            LocaleMode,
        };
        let field = FieldName::new("sku").unwrap();
        let mut target = IndexSchema {
            reference: schema("product_variant"),
            locale_mode: LocaleMode::Required,
            fields: vec![IndexField {
                name: field.clone(),
                value_type: IndexValueType::String,
                cardinality: FieldCardinality::One,
                nullable: false,
                selectable: true,
                sortable: true,
                filterable: true,
            }],
            links: vec![],
        };
        let details = IndexSchema {
            reference: schema("details"),
            locale_mode: LocaleMode::Required,
            fields: target.fields.clone(),
            links: vec![],
        };
        target.links.push(IndexLink {
            name: LinkName::new("details").unwrap(),
            source_fields: vec![field.clone()],
            target_schema: details.reference.clone(),
            target_fields: vec![field.clone()],
            cardinality: LinkCardinality::One,
        });
        let root = IndexSchema {
            reference: schema("product"),
            locale_mode: LocaleMode::Required,
            fields: target.fields.clone(),
            links: vec![IndexLink {
                name: LinkName::new("variants").unwrap(),
                source_fields: vec![field.clone()],
                target_schema: target.reference.clone(),
                target_fields: vec![field],
                cardinality: LinkCardinality::Many,
            }],
        };
        let mut registry = SchemaRegistry::new();
        registry.register_batch([root, target, details]).unwrap();
        registry
    }

    fn compiled() -> CompiledPostgresQuery {
        CompiledPostgresQuery {
            sql: "SELECT 1 FROM index_entities AS \"t0\" WHERE \"t0\".is_deleted = FALSE"
                .to_owned(),
            binds: Vec::new(),
            columns: Vec::new(),
            many_relations: Vec::new(),
            exact_count: Some(crate::CompiledPostgresCount {
                sql:
                    "SELECT COUNT(*) FROM index_entities AS \"t0\" WHERE \"t0\".is_deleted = FALSE"
                        .to_owned(),
                binds: Vec::new(),
            }),
            plan_fingerprint: serde_json::from_value(serde_json::to_value([0_u8; 32]).unwrap())
                .unwrap(),
        }
    }

    #[test]
    fn exact_schema_has_one_query_admission_owner() {
        let admission = PostgresQueryEntityAdmission::new("{{entity}}.source_version > 0").unwrap();
        let mut catalog = PostgresIndexQueryAdmissionCatalog::new();
        catalog
            .register("product", schema("product"), admission.clone())
            .unwrap();
        assert_eq!(catalog.len(), 1);
        assert!(matches!(
            catalog.register("other", schema("product"), admission),
            Err(PostgresIndexQueryAdmissionError::DuplicateSchema { .. })
        ));
    }

    #[test]
    fn rejected_owner_registration_keeps_the_catalog_unchanged_and_can_retry() {
        // Each rule fits alone; together the owner dispatch exceeds the SQL limit.
        let large_rule = PostgresQueryEntityAdmission::new(format!(
            "{{{{entity}}}}.source_version > 10{}",
            " ".repeat(16 * 1024),
        ))
        .unwrap();
        let product = schema("product");
        let variant = schema("product_variant");
        let other = schema("unrelated");
        let mut catalog = PostgresIndexQueryAdmissionCatalog::new();
        catalog
            .register("product", product.clone(), large_rule.clone())
            .unwrap();
        catalog.ensure_runtime_schema(other.clone()).unwrap();
        let before = catalog.get(&product).unwrap().admission().clone();

        assert_eq!(
            catalog.register("product", variant.clone(), large_rule),
            Err(PostgresIndexQueryAdmissionError::InvalidAdmission(
                PostgresQueryEntityAdmissionError::TooLarge,
            ))
        );
        assert_eq!(catalog.len(), 2);
        assert!(catalog.get(&variant).is_none());
        assert!(!catalog.owner_rules().contains_key(&variant));
        for root in [&product, &other] {
            assert_eq!(catalog.get(root).unwrap().admission(), &before);
        }

        let retry = PostgresQueryEntityAdmission::new("{{entity}}.source_version > 20").unwrap();
        catalog.register("product", variant.clone(), retry).unwrap();
        let after = catalog.get(&variant).unwrap().admission();
        assert!(after.render("t0").contains(r#""t0".source_version > 20"#));
        for root in [&product, &other] {
            assert_eq!(catalog.get(root).unwrap().admission(), after);
        }
    }

    #[test]
    fn every_runtime_root_receives_the_same_owner_entity_dispatch() {
        let mut catalog = PostgresIndexQueryAdmissionCatalog::new();
        catalog
            .register(
                "product",
                schema("product"),
                PostgresQueryEntityAdmission::new("{{entity}}.source_version > 10").unwrap(),
            )
            .unwrap();
        catalog
            .register(
                "product",
                schema("product_variant"),
                PostgresQueryEntityAdmission::new("{{entity}}.source_version > 20").unwrap(),
            )
            .unwrap();
        let unrelated = SchemaRef {
            module: ModuleName::new("other").unwrap(),
            entity: EntityName::new("item").unwrap(),
            version: SchemaVersion::INITIAL,
        };
        catalog.ensure_runtime_schema(unrelated.clone()).unwrap();
        assert_eq!(
            catalog.get(&schema("product")).unwrap().admission(),
            catalog.get(&unrelated).unwrap().admission()
        );
    }

    #[test]
    fn scalar_only_query_does_not_require_unreferenced_link_targets() {
        let mut catalog = PostgresIndexQueryAdmissionCatalog::new();
        catalog
            .register(
                "product",
                schema("product"),
                PostgresQueryEntityAdmission::new("{{entity}}.source_version > 10").unwrap(),
            )
            .unwrap();
        catalog
            .require_current_link_targets("product", schema("product"))
            .unwrap();
        let query = query_with_fields(vec![FieldPath::new(FieldName::new("title").unwrap())]);
        let mut compiled = compiled();
        catalog
            .apply_query_admissions(&query, &mut compiled, &registry())
            .unwrap();
        assert!(!compiled.sql.contains("availability_link"));
        assert!(
            !compiled
                .exact_count
                .unwrap()
                .sql
                .contains("availability_link")
        );
    }

    #[test]
    fn queried_link_requires_current_owner_admitted_target_in_page_and_count() {
        let mut catalog = PostgresIndexQueryAdmissionCatalog::new();
        catalog
            .register(
                "product",
                schema("product"),
                PostgresQueryEntityAdmission::new("{{entity}}.source_version > 10").unwrap(),
            )
            .unwrap();
        catalog
            .register(
                "product",
                schema("product_variant"),
                PostgresQueryEntityAdmission::new("{{entity}}.source_version > 20").unwrap(),
            )
            .unwrap();
        catalog
            .require_current_link_targets("product", schema("product"))
            .unwrap();
        let query = query_with_fields(vec![FieldPath::linked(
            [LinkName::new("variants").unwrap()],
            FieldName::new("sku").unwrap(),
        )]);
        let mut compiled = compiled();
        catalog
            .apply_query_admissions(&query, &mut compiled, &registry())
            .unwrap();
        for sql in [
            compiled.sql.as_str(),
            compiled.exact_count.as_ref().unwrap().sql.as_str(),
        ] {
            for marker in [
                "FROM index_links AS availability_link",
                "availability_link.source_version = \"t0\".source_version",
                "availability_link.link_name IN ('variants')",
                "FROM index_entities AS availability_target",
                "availability_target.entity_id = availability_link.target_entity_id",
                "availability_target.source_version > 20",
            ] {
                assert!(sql.contains(marker), "missing {marker}");
            }
        }
    }

    #[test]
    fn scalar_only_query_has_no_referenced_link_targets() {
        let query = query_with_fields(vec![FieldPath::new(FieldName::new("title").unwrap())]);
        assert!(
            referenced_link_targets(&query, &registry())
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn governed_nested_paths_check_each_hop_in_page_and_count_sql() {
        let nested = FieldPath::linked(
            [
                LinkName::new("variants").unwrap(),
                LinkName::new("details").unwrap(),
            ],
            FieldName::new("sku").unwrap(),
        );
        let registry = registry();
        let mut governed = PostgresIndexQueryAdmissionCatalog::new();
        governed
            .require_current_link_targets("product", schema("product"))
            .unwrap();

        let select = query_with_fields(vec![nested.clone()]);
        let mut filter = query_with_fields(vec![FieldPath::new(FieldName::new("sku").unwrap())]);
        filter.filter = Some(FilterExpr::Eq(
            nested.clone(),
            IndexValue::String("sku-1".to_owned()),
        ));
        let mut order = query_with_fields(filter.fields.clone());
        order.order_by.push(OrderExpr {
            field: nested.clone(),
            direction: OrderDirection::MinAsc,
        });
        for query in [select, filter, order] {
            let mut compiled = registry
                .compile_postgres_page_query(&query)
                .unwrap()
                .into_compiled();
            governed
                .apply_query_admissions(&query, &mut compiled, &registry)
                .unwrap();
            for sql in [
                compiled.sql.as_str(),
                compiled.exact_count.as_ref().unwrap().sql.as_str(),
            ] {
                assert!(sql.contains("availability_link.source_version = \"t0\".source_version"));
                assert!(sql.contains(
                    "availability_link_2.source_version = availability_target.source_version"
                ));
                assert!(sql.contains(
                    "availability_link_2.source_locale_key = availability_target.locale_key"
                ));
                assert!(sql.contains("availability_link_2.link_name IN ('details')"));
                assert!(sql.contains(
                    "availability_target_2.locale_key = availability_link_2.target_locale_key"
                ));
            }
        }
    }

    #[test]
    fn availability_predicate_uses_current_source_link_and_owner_admitted_target() {
        let registry = registry();
        let variant = schema("product_variant");
        let fingerprint = registry.get(&variant).unwrap().fingerprint;
        let owner_rules =
            BTreeMap::from([(variant.clone(), "{{entity}}.active = TRUE".to_owned())]);
        let targets = BTreeMap::from([(
            "variants".to_owned(),
            RequiredLinkTarget {
                schema: variant,
                fingerprint,
                children: BTreeMap::new(),
            },
        )]);
        let sql = require_requested_link_targets_predicate(&targets, &owner_rules, ROOT_ALIAS, 1);
        assert!(sql.contains(&format!(
            "availability_target.schema_fingerprint = '{fingerprint}'"
        )));
        assert!(sql.contains("availability_link.source_version = \"t0\".source_version"));
        assert!(sql.contains("availability_link.link_name IN ('variants')"));
        assert!(sql.contains("availability_target.active = TRUE"));
    }

    #[test]
    fn failed_link_admission_preserves_compiled_sql() {
        let mut catalog = PostgresIndexQueryAdmissionCatalog::new();
        catalog
            .require_current_link_targets("product", schema("product"))
            .unwrap();
        let query = query_with_fields(vec![FieldPath::linked(
            [LinkName::new("variants").unwrap()],
            FieldName::new("sku").unwrap(),
        )]);
        let mut compiled = compiled();
        compiled.exact_count.as_mut().unwrap().sql =
            r#"SELECT COUNT(*) FROM index_entities AS "t0""#.to_owned();
        let original = compiled.clone();
        assert_eq!(
            catalog.apply_query_admissions(&query, &mut compiled, &registry()),
            Err(PostgresIndexQueryAdmissionApplyError::RootAnchorMismatch { actual: 0 }),
        );
        assert_eq!(compiled, original);
    }

    #[test]
    fn root_availability_predicate_applies_to_page_and_count_anchor_shape() {
        let mut catalog = PostgresIndexQueryAdmissionCatalog::new();
        catalog
            .register(
                "product",
                schema("product"),
                PostgresQueryEntityAdmission::new("{{entity}}.source_version > 10").unwrap(),
            )
            .unwrap();
        catalog
            .register(
                "product",
                schema("product_variant"),
                PostgresQueryEntityAdmission::new("{{entity}}.source_version > 20").unwrap(),
            )
            .unwrap();
        catalog
            .require_current_link_targets("product", schema("product"))
            .unwrap();
        let query = query_with_fields(vec![FieldPath::linked(
            [LinkName::new("variants").unwrap()],
            FieldName::new("sku").unwrap(),
        )]);
        let mut compiled = compiled();
        catalog
            .apply_query_admissions(&query, &mut compiled, &registry())
            .unwrap();
        assert!(compiled.sql.contains("availability_link"));
        assert!(
            compiled
                .exact_count
                .unwrap()
                .sql
                .contains("availability_link")
        );
    }

    #[test]
    fn duplicate_link_target_availability_owner_fails_closed() {
        let mut catalog = PostgresIndexQueryAdmissionCatalog::new();
        catalog
            .require_current_link_targets("product", schema("product"))
            .unwrap();
        assert!(matches!(
            catalog.require_current_link_targets("other", schema("product")),
            Err(PostgresIndexQueryAdmissionError::DuplicateLinkAvailabilitySchema { .. })
        ));
    }
}
