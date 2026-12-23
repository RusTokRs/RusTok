use super::ValidateSchemaInput;
mod translation;

use super::{
    AttributeValueType, CreateProductAttributeInput, CreateProductAttributeOptionInput,
    ProductAttributeListRecord, ProductAttributeListRow, ProductAttributeOptionListRecord,
    ProductAttributeOptionListRow, ProductAttributeOptionRecord, ProductAttributeRecord,
    ProductCatalogSchemaService, load_attribute_write_definition, map_schema_resolution_error,
    uuid_filter_values, validate_locale,
};
use rustok_api::PortError;
use rustok_outbox_storage::idempotency;
use sea_orm::{ConnectionTrait, FromQueryResult, Statement};
use serde::Serialize;
use std::collections::HashMap;
use tracing::instrument;
use uuid::Uuid;

use crate::error::{CommerceError, CommerceResult};
use crate::services::catalog::types::{
    group_product_attribute_filters, validate_product_attribute_filters,
};
use crate::services::catalog_attribute_terms::{
    ProductAttributeFilterValue, parse_product_attribute_filter_value,
};
use crate::services::write_transaction::{
    ProductWriteTransaction, current_product_operation_id, fail_product_operation_receipt,
    record_product_operation_result,
};
use crate::services::{
    ProductAttributeFilter, ProductAttributeTermError, ProductAttributeTermExpr,
    ProductResolvedAttributeFilter, product_attribute_boolean_term, product_attribute_date_term,
    product_attribute_datetime_term, product_attribute_decimal_term,
    product_attribute_integer_term, product_attribute_localized_text_expr,
    product_attribute_option_term, product_attribute_text_term,
};
use rustok_core::generate_id;
use rustok_events::DomainEvent;

const PRODUCT_SCHEMA_RECEIPT_OWNER: &str = "product";

impl ProductCatalogSchemaService {
    #[instrument(skip(self, input), fields(tenant_id = %tenant_id, %actor_id, code = %input.code))]
    pub async fn create_attribute(
        &self,
        tenant_id: Uuid,
        actor_id: Uuid,
        input: CreateProductAttributeInput,
    ) -> CommerceResult<ProductAttributeRecord> {
        input.validate()?;
        let attribute_id = current_product_operation_id().unwrap_or_else(generate_id);
        let txn = ProductWriteTransaction::begin(&self.db, self.event_bus.clone()).await?;
        super::policy::lock_schema_for_policy_write(&txn, tenant_id).await?;
        super::attribute_validation::validate_rule_option_references_in(
            &txn,
            tenant_id,
            attribute_id,
            &input.validation,
        )
        .await?;
        super::attribute_validation::validate_new_select_default_hint_in(
            &txn,
            tenant_id,
            attribute_id,
            input.value_type,
            input.default_value.as_ref(),
        )
        .await?;

        txn.execute_raw(Statement::from_sql_and_values(
            txn.get_database_backend(),
            r#"
            INSERT INTO product_attributes (
                id, tenant_id, code, value_type, scope, is_localized,
                is_filterable, is_searchable, is_sortable, is_comparable,
                show_on_storefront, show_in_admin_grid, search_weight,
                filter_display, facet_mode, position, validation, default_value, metadata
            ) VALUES (
                $1, $2, $3, $4, $5, $6,
                $7, $8, $9, $10,
                $11, $12, $13,
                $14, $15, $16, $17, $18, $19
            )
            "#,
            vec![
                attribute_id.into(),
                tenant_id.into(),
                input.code.clone().into(),
                input.value_type.as_str().into(),
                input.scope.clone().into(),
                input.is_localized.into(),
                input.is_filterable.into(),
                input.is_searchable.into(),
                input.is_sortable.into(),
                input.is_comparable.into(),
                input.show_on_storefront.into(),
                input.show_in_admin_grid.into(),
                input.search_weight.into(),
                input.filter_display.clone().into(),
                input.facet_mode.clone().into(),
                input.position.into(),
                input.validation.clone().into(),
                input.default_value.clone().into(),
                input.metadata.clone().into(),
            ],
        ))
        .await?;

        for translation in &input.translations {
            txn.execute_raw(Statement::from_sql_and_values(
                txn.get_database_backend(),
                r#"
                INSERT INTO product_attribute_translations (
                    id, attribute_id, locale, label, help_text, facet_label, seo_label
                ) VALUES ($1, $2, $3, $4, $5, $6, $7)
                "#,
                vec![
                    generate_id().into(),
                    attribute_id.into(),
                    translation.locale.clone().into(),
                    translation.label.clone().into(),
                    translation.help_text.clone().into(),
                    translation.facet_label.clone().into(),
                    translation.seo_label.clone().into(),
                ],
            ))
            .await?;
        }

        txn.publish_in_tx(
            tenant_id,
            Some(actor_id),
            DomainEvent::ProductAttributeCreated { attribute_id },
        )
        .await?;
        let result = ProductAttributeRecord {
            id: attribute_id,
            code: input.code,
            value_type: input.value_type,
        };
        record_product_operation_result(&result);
        txn.commit().await?;
        Ok(result)
    }

    #[instrument(skip(self, input), fields(tenant_id = %tenant_id, %actor_id, attribute_id = %input.attribute_id, code = %input.code))]
    pub async fn create_attribute_option(
        &self,
        tenant_id: Uuid,
        actor_id: Uuid,
        input: CreateProductAttributeOptionInput,
    ) -> CommerceResult<ProductAttributeOptionRecord> {
        input.validate()?;
        let txn = ProductWriteTransaction::begin(&self.db, self.event_bus.clone()).await?;
        super::policy::lock_schema_for_policy_write(&txn, tenant_id).await?;
        let attribute =
            load_attribute_write_definition(&txn, tenant_id, input.attribute_id).await?;
        let value_type = AttributeValueType::from_storage(&attribute.value_type)
            .map_err(map_schema_resolution_error)?;
        if !matches!(
            value_type,
            AttributeValueType::Select | AttributeValueType::Multiselect
        ) {
            return Err(CommerceError::Validation(
                "options can only be created for select or multiselect attributes".into(),
            ));
        }

        let option_id = current_product_operation_id().unwrap_or_else(generate_id);
        txn.execute_raw(Statement::from_sql_and_values(
            txn.get_database_backend(),
            r#"
            INSERT INTO product_attribute_options (
                id, tenant_id, attribute_id, code, position, metadata
            ) VALUES ($1, $2, $3, $4, $5, $6)
            "#,
            vec![
                option_id.into(),
                tenant_id.into(),
                input.attribute_id.into(),
                input.code.clone().into(),
                input.position.into(),
                input.metadata.clone().into(),
            ],
        ))
        .await?;
        for translation in &input.translations {
            txn.execute_raw(Statement::from_sql_and_values(
                txn.get_database_backend(),
                r#"
                INSERT INTO product_attribute_option_translations (
                    id, option_id, locale, label
                ) VALUES ($1, $2, $3, $4)
                "#,
                vec![
                    generate_id().into(),
                    option_id.into(),
                    translation.locale.clone().into(),
                    translation.label.clone().into(),
                ],
            ))
            .await?;
        }
        txn.publish_in_tx(
            tenant_id,
            Some(actor_id),
            DomainEvent::ProductAttributeOptionCreated {
                option_id,
                attribute_id: input.attribute_id,
            },
        )
        .await?;
        let result = ProductAttributeOptionRecord {
            id: option_id,
            attribute_id: input.attribute_id,
            code: input.code,
        };
        record_product_operation_result(&result);
        txn.commit().await?;
        Ok(result)
    }

    pub(crate) async fn admit_schema_operation_receipt<T: Serialize>(
        &self,
        tenant_id: Uuid,
        idempotency_key: &str,
        operation: &str,
        request: &T,
    ) -> Result<idempotency::Admission, PortError> {
        idempotency::admit(
            &self.db,
            idempotency::OwnerOperationScope::Tenant(tenant_id),
            PRODUCT_SCHEMA_RECEIPT_OWNER,
            idempotency_key,
            operation,
            request,
        )
        .await
    }

    pub(crate) async fn fail_schema_operation_receipt(
        &self,
        lease: idempotency::Lease,
        error: &PortError,
    ) -> Result<(), PortError> {
        fail_product_operation_receipt(&self.db, lease, error).await
    }

    pub async fn list_attributes(
        &self,
        tenant_id: Uuid,
        locale: &str,
    ) -> CommerceResult<Vec<ProductAttributeListRecord>> {
        super::validate_locale(locale)?;
        ProductAttributeListRow::find_by_statement(Statement::from_sql_and_values(
            self.db.get_database_backend(),
            r#"
            SELECT
                a.id,
                a.code,
                a.value_type,
                a.scope,
                a.is_localized,
                a.is_filterable,
                a.is_searchable,
                a.is_sortable,
                a.show_on_storefront,
                COALESCE(t.label, a.code) AS label
            FROM product_attributes a
            LEFT JOIN product_attribute_translations t
                ON t.attribute_id = a.id AND t.locale = $2
            WHERE a.tenant_id = $1 AND a.archived_at IS NULL
            ORDER BY a.position ASC, a.code ASC
            LIMIT $3
            "#,
            vec![
                tenant_id.into(),
                locale.to_string().into(),
                ((super::MAX_SCHEMA_LIST_ROWS + 1) as i64).into(),
            ],
        ))
        .all(&self.db)
        .await
        .map_err(Into::into)
        .and_then(|rows| -> CommerceResult<Vec<ProductAttributeListRecord>> {
            super::ensure_schema_list_within_limit(rows.len(), "attribute")?;
            rows.into_iter().map(TryInto::try_into).collect()
        })
    }

    pub async fn list_attribute_options(
        &self,
        tenant_id: Uuid,
        attribute_ids: &[Uuid],
        locale: &str,
    ) -> CommerceResult<Vec<ProductAttributeOptionListRecord>> {
        validate_locale(locale)?;
        if attribute_ids.is_empty() {
            return Ok(Vec::new());
        }
        let (placeholders, mut values) = uuid_filter_values(tenant_id, attribute_ids);
        let locale_placeholder = format!("${}", values.len() + 1);
        values.push(locale.trim().to_string().into());
        ProductAttributeOptionListRow::find_by_statement(Statement::from_sql_and_values(
            self.db.get_database_backend(),
            format!(
                r#"
                SELECT o.id, o.attribute_id, o.code, o.position,
                       COALESCE(t.label, o.code) AS label
                FROM product_attribute_options o
                JOIN product_attributes a
                  ON a.tenant_id = o.tenant_id AND a.id = o.attribute_id
                 AND a.archived_at IS NULL
                LEFT JOIN product_attribute_option_translations t
                  ON t.option_id = o.id AND t.locale = {locale_placeholder}
                WHERE o.tenant_id = $1
                  AND o.archived_at IS NULL
                  AND o.attribute_id IN ({placeholders})
                ORDER BY o.attribute_id, o.position, o.code
                "#
            ),
            values,
        ))
        .all(&self.db)
        .await
        .map(|rows| rows.into_iter().map(Into::into).collect())
        .map_err(Into::into)
    }

    /// Resolve public Storefront attribute filters into the canonical Product-owned term grammar.
    ///
    /// This is an owner capability: consumers do not read Product attribute/option tables directly.
    /// Missing option codes resolve to `Never`, matching the existing owner SQL's empty-result
    /// behavior.
    ///
    /// The answer carries one entry per attribute code, in the caller's first-seen order: several
    /// selected values of one attribute become one [`ProductAttributeTermExpr::Or`], exactly like the
    /// SQL list path builds one `Condition::any()` per attribute, so the owner database read and the
    /// index shadow speak the same selection language.
    pub async fn resolve_storefront_attribute_filter_terms(
        &self,
        tenant_id: Uuid,
        requested_locale: &str,
        fallback_locale: &str,
        filters: &[ProductAttributeFilter],
    ) -> CommerceResult<Vec<ProductResolvedAttributeFilter>> {
        self.resolve_storefront_attribute_filter_terms_before(
            tenant_id,
            requested_locale,
            fallback_locale,
            filters,
            None,
        )
        .await
    }

    pub(crate) async fn resolve_storefront_attribute_filter_terms_before(
        &self,
        tenant_id: Uuid,
        requested_locale: &str,
        fallback_locale: &str,
        filters: &[ProductAttributeFilter],
        budget_ms: Option<u64>,
    ) -> CommerceResult<Vec<ProductResolvedAttributeFilter>> {
        use crate::services::catalog::helpers::{
            begin_catalog_read_snapshot, catalog_sql_deadline, configure_catalog_read_sql,
        };

        let deadline = catalog_sql_deadline(std::time::Instant::now(), budget_ms);
        validate_product_attribute_filters(filters)?;
        if filters.is_empty() {
            return Ok(Vec::new());
        }

        let selections = group_product_attribute_filters(filters);
        let tx = begin_catalog_read_snapshot(&self.db).await?;
        let result = async {
            configure_catalog_read_sql(&tx, deadline).await?;
            let definitions = load_storefront_filter_definitions(&tx, tenant_id, filters).await?;
            let mut resolved = Vec::with_capacity(selections.len());
            for selection in &selections {
                let definition = definitions
                    .get(&selection.code.to_ascii_lowercase())
                    .ok_or_else(|| {
                        CommerceError::Validation(format!(
                            "attribute {} is not available as a product filter",
                            selection.code
                        ))
                    })?;
                let value_type = AttributeValueType::from_storage(definition.value_type.as_str())
                    .map_err(|_| {
                    CommerceError::Validation(format!(
                        "attribute {} has an unsupported stored value type",
                        definition.code
                    ))
                })?;
                let mut predicates = Vec::with_capacity(selection.values.len());
                for raw_value in &selection.values {
                    configure_catalog_read_sql(&tx, deadline).await?;
                    let predicate = resolve_storefront_filter_predicate(
                        &tx,
                        tenant_id,
                        definition,
                        value_type,
                        raw_value.as_str(),
                        requested_locale,
                        fallback_locale,
                    )
                    .await?;
                    predicates.push(predicate);
                }
                let predicate = if predicates.len() == 1 {
                    predicates.remove(0)
                } else {
                    ProductAttributeTermExpr::Or(predicates)
                };
                resolved.push(ProductResolvedAttributeFilter {
                    code: selection.code.clone(),
                    predicate,
                });
            }
            Ok::<_, CommerceError>(resolved)
        }
        .await;
        match result {
            Ok(resolved) => {
                tx.commit().await?;
                Ok(resolved)
            }
            Err(error) => {
                if tx.rollback().await.is_err() {
                    tracing::warn!(
                        "Failed to roll back Product Storefront attribute filter snapshot"
                    );
                }
                Err(error)
            }
        }
    }
}

#[derive(Debug, FromQueryResult)]
struct StorefrontAttributeFilterDefinitionRow {
    id: Uuid,
    code: String,
    value_type: String,
    is_localized: bool,
}

#[derive(Debug, FromQueryResult)]
struct StorefrontAttributeFilterOptionRow {
    id: Uuid,
}

async fn load_storefront_filter_definitions(
    db: &impl ConnectionTrait,
    tenant_id: Uuid,
    filters: &[ProductAttributeFilter],
) -> CommerceResult<HashMap<String, StorefrontAttributeFilterDefinitionRow>> {
    let backend = db.get_database_backend();
    let mut values = Vec::<sea_orm::Value>::with_capacity(filters.len() + 1);
    values.push(tenant_id.into());
    let placeholders = filters
        .iter()
        .enumerate()
        .map(|(index, filter)| {
            values.push(filter.code.to_ascii_lowercase().into());
            crate::services::catalog::helpers::sql_placeholder(backend, index + 2)
        })
        .collect::<Vec<_>>()
        .join(", ");
    let tenant_placeholder = crate::services::catalog::helpers::sql_placeholder(backend, 1);
    StorefrontAttributeFilterDefinitionRow::find_by_statement(Statement::from_sql_and_values(
        backend,
        format!(
            r#"
            SELECT id, code, value_type, is_localized
            FROM product_attributes
            WHERE tenant_id = {tenant_placeholder}
              AND archived_at IS NULL
              AND is_filterable = TRUE
              AND scope IN ('product', 'both')
              AND LOWER(code) IN ({placeholders})
            "#
        ),
        values,
    ))
    .all(db)
    .await
    .map(|rows| {
        rows.into_iter()
            .map(|definition| (definition.code.to_ascii_lowercase(), definition))
            .collect()
    })
    .map_err(Into::into)
}

async fn resolve_storefront_filter_predicate(
    db: &impl ConnectionTrait,
    tenant_id: Uuid,
    definition: &StorefrontAttributeFilterDefinitionRow,
    value_type: AttributeValueType,
    raw_value: &str,
    requested_locale: &str,
    fallback_locale: &str,
) -> CommerceResult<ProductAttributeTermExpr> {
    let value =
        parse_product_attribute_filter_value(definition.code.as_str(), value_type, raw_value)?;
    let term = match value {
        ProductAttributeFilterValue::Text(value) if definition.is_localized => {
            return product_attribute_localized_text_expr(
                definition.id,
                requested_locale,
                fallback_locale,
                value.as_str(),
            )
            .map_err(|error| map_term_error(definition.code.as_str(), error));
        }
        ProductAttributeFilterValue::Text(value) => {
            product_attribute_text_term(definition.id, value.as_str())
        }
        ProductAttributeFilterValue::Integer(value) => {
            product_attribute_integer_term(definition.id, value)
        }
        ProductAttributeFilterValue::Decimal(value) => {
            product_attribute_decimal_term(definition.id, value)
        }
        ProductAttributeFilterValue::Boolean(value) => {
            product_attribute_boolean_term(definition.id, value)
        }
        ProductAttributeFilterValue::Date(value) => {
            product_attribute_date_term(definition.id, value)
        }
        ProductAttributeFilterValue::Datetime(value) => {
            product_attribute_datetime_term(definition.id, value)
        }
        ProductAttributeFilterValue::Option(raw_value) => {
            // UUID and stable-code selectors require the same live dictionary proof
            // as the direct SQL catalog filter; an ID is not proof of ownership.
            let Some(option_id) =
                load_active_option_id(db, tenant_id, definition.id, raw_value.as_str()).await?
            else {
                return Ok(ProductAttributeTermExpr::Never);
            };
            product_attribute_option_term(definition.id, option_id)
        }
    }
    .map_err(|error| map_term_error(definition.code.as_str(), error))?;

    Ok(ProductAttributeTermExpr::Term(term))
}

async fn load_active_option_id(
    db: &impl ConnectionTrait,
    tenant_id: Uuid,
    attribute_id: Uuid,
    selector: &str,
) -> CommerceResult<Option<Uuid>> {
    let (column, value): (&str, sea_orm::Value) = match Uuid::parse_str(selector) {
        Ok(id) if id.is_nil() => return Ok(None),
        Ok(id) => ("o.id", id.into()),
        Err(_) => ("o.code", selector.to_owned().into()),
    };
    let backend = db.get_database_backend();
    let tenant = crate::services::catalog::helpers::sql_placeholder(backend, 1);
    let attribute = crate::services::catalog::helpers::sql_placeholder(backend, 2);
    let selector_placeholder = crate::services::catalog::helpers::sql_placeholder(backend, 3);
    let row =
        StorefrontAttributeFilterOptionRow::find_by_statement(Statement::from_sql_and_values(
            backend,
            format!(
                r#"
            SELECT o.id
            FROM product_attribute_options o
            JOIN product_attributes a
              ON a.tenant_id = o.tenant_id AND a.id = o.attribute_id
             AND a.archived_at IS NULL
            WHERE o.tenant_id = {tenant}
              AND o.attribute_id = {attribute}
              AND o.archived_at IS NULL
              AND {column} = {selector_placeholder}
            LIMIT 1
            "#
            ),
            vec![tenant_id.into(), attribute_id.into(), value],
        ))
        .one(db)
        .await?;
    Ok(row.map(|row| row.id))
}

fn map_term_error(code: &str, error: ProductAttributeTermError) -> CommerceError {
    CommerceError::Validation(format!(
        "attribute filter {code} cannot be represented as a canonical term: {error}"
    ))
}

#[cfg(test)]
mod tests {
    use super::ProductCatalogSchemaService;
    use rustok_api::PortError;
    use rustok_outbox_storage::{SysEventsMigration, idempotency};
    use rustok_test_utils::mock_transactional_event_bus;
    use sea_orm::{ConnectionTrait, Database, DatabaseBackend, DatabaseConnection, Statement};
    use sea_orm_migration::{MigrationTrait, SchemaManager};
    use serde_json::json;
    use uuid::Uuid;

    async fn receipt_test_service() -> (ProductCatalogSchemaService, DatabaseConnection) {
        let database = Database::connect("sqlite::memory:")
            .await
            .expect("database should connect");
        SysEventsMigration
            .up(&SchemaManager::new(&database))
            .await
            .expect("outbox migration should apply");
        let service =
            ProductCatalogSchemaService::new(database.clone(), mock_transactional_event_bus());
        (service, database)
    }

    async fn receipt_status(database: &DatabaseConnection, operation_id: Uuid) -> String {
        let row = database
            .query_one_raw(Statement::from_sql_and_values(
                DatabaseBackend::Sqlite,
                "SELECT status FROM owner_operation_receipts WHERE id = $1".to_owned(),
                vec![operation_id.into()],
            ))
            .await
            .expect("receipt status should query")
            .expect("receipt row should exist");
        row.try_get("", "status")
            .expect("receipt status should decode")
    }

    #[tokio::test]
    async fn active_option_reads_and_index_terms_share_dictionary_ownership() {
        use super::{ProductAttributeFilter, ProductAttributeTermExpr};

        let (service, db) = receipt_test_service().await;
        db.execute_unprepared(
            "CREATE TABLE product_attributes (
                 id TEXT, tenant_id TEXT, code TEXT, value_type TEXT,
                 is_localized BOOLEAN, is_filterable BOOLEAN, scope TEXT, archived_at TEXT
             );
             CREATE TABLE product_attribute_options (
                 id TEXT, tenant_id TEXT, attribute_id TEXT, code TEXT,
                 position INTEGER, archived_at TEXT
             );
             CREATE TABLE product_attribute_option_translations (
                 option_id TEXT, locale TEXT, label TEXT
             );",
        )
        .await
        .unwrap();
        let tenant = Uuid::new_v4();
        let other_tenant = Uuid::new_v4();
        let color = Uuid::new_v4();
        let size = Uuid::new_v4();
        let archived_parent = Uuid::new_v4();
        let foreign_parent = Uuid::new_v4();
        for (id, owner, code, archived) in [
            (color, tenant, "color", None),
            (size, tenant, "size", None),
            (archived_parent, tenant, "retired", Some("2026-01-01")),
            (foreign_parent, other_tenant, "color", None),
        ] {
            db.execute_raw(Statement::from_sql_and_values(
                DatabaseBackend::Sqlite,
                "INSERT INTO product_attributes VALUES ($1, $2, $3, 'select', FALSE, TRUE, 'product', $4)",
                vec![id.into(), owner.into(), code.into(), archived.map(str::to_owned).into()],
            ))
            .await
            .unwrap();
        }
        let red = Uuid::new_v4();
        let archived = Uuid::new_v4();
        let wrong_attribute = Uuid::new_v4();
        let hidden_child = Uuid::new_v4();
        let foreign = Uuid::new_v4();
        for (id, owner, attribute, code, archived_at) in [
            (red, tenant, color, "red", None),
            (archived, tenant, color, "blue", Some("2026-01-01")),
            (wrong_attribute, tenant, size, "large", None),
            (hidden_child, tenant, archived_parent, "old", None),
            (foreign, other_tenant, foreign_parent, "red", None),
        ] {
            db.execute_raw(Statement::from_sql_and_values(
                DatabaseBackend::Sqlite,
                "INSERT INTO product_attribute_options VALUES ($1, $2, $3, $4, 0, $5)",
                vec![
                    id.into(),
                    owner.into(),
                    attribute.into(),
                    code.into(),
                    archived_at.map(str::to_owned).into(),
                ],
            ))
            .await
            .unwrap();
        }

        let options = service
            .list_attribute_options(tenant, &[color, archived_parent, foreign_parent], "en")
            .await
            .unwrap();
        assert_eq!(
            options.iter().map(|option| option.id).collect::<Vec<_>>(),
            vec![red]
        );

        for (selector, expected) in [
            ("red".to_owned(), Some(red)),
            (red.to_string(), Some(red)),
            ("blue".to_owned(), None),
            (archived.to_string(), None),
            (wrong_attribute.to_string(), None),
            (hidden_child.to_string(), None),
            (foreign.to_string(), None),
            (Uuid::new_v4().to_string(), None),
            (Uuid::nil().to_string(), None),
        ] {
            let resolved = service
                .resolve_storefront_attribute_filter_terms(
                    tenant,
                    "en",
                    "en",
                    &[ProductAttributeFilter {
                        code: "color".to_owned(),
                        value: selector,
                    }],
                )
                .await
                .unwrap();
            assert_eq!(resolved.len(), 1);
            match expected {
                Some(id) => assert_eq!(
                    resolved[0].predicate,
                    ProductAttributeTermExpr::Term(
                        super::product_attribute_option_term(color, id).unwrap()
                    ),
                ),
                None => assert!(matches!(
                    &resolved[0].predicate,
                    ProductAttributeTermExpr::Never
                )),
            }
        }
    }

    #[tokio::test]
    async fn retryable_schema_failure_keeps_receipt_processing() {
        let (service, database) = receipt_test_service().await;
        let tenant_id = Uuid::new_v4();
        let request = json!({"test": "retryable"});
        let lease = match service
            .admit_schema_operation_receipt(tenant_id, "retryable", "test", &request)
            .await
            .expect("receipt admission should succeed")
        {
            idempotency::Admission::Run(lease) => lease,
            _ => panic!("fresh receipt admission must run"),
        };

        service
            .fail_schema_operation_receipt(
                lease,
                &PortError::unavailable("product.test_unavailable", "temporary storage outage"),
            )
            .await
            .expect("retryable failure must not write a terminal receipt");

        assert_eq!(
            receipt_status(&database, lease.operation_id).await,
            "processing",
            "retryable owner failures must leave the receipt reclaimable"
        );
    }

    #[tokio::test]
    async fn terminal_schema_failure_is_persisted() {
        let (service, database) = receipt_test_service().await;
        let tenant_id = Uuid::new_v4();
        let request = json!({"test": "terminal"});
        let lease = match service
            .admit_schema_operation_receipt(tenant_id, "terminal", "test", &request)
            .await
            .expect("receipt admission should succeed")
        {
            idempotency::Admission::Run(lease) => lease,
            _ => panic!("fresh receipt admission must run"),
        };

        service
            .fail_schema_operation_receipt(
                lease,
                &PortError::validation("product.test_invalid", "deterministic request failure"),
            )
            .await
            .expect("terminal failure receipt should persist");

        assert_eq!(
            receipt_status(&database, lease.operation_id).await,
            "failed",
            "deterministic owner failures must remain replayable"
        );
    }
}
