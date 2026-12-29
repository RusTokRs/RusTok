//! # rustok-migrations
//!
//! Neutral platform schema composition: the canonical platform migration
//! chain, the SQLite test migrator, installer-owned schema application, and
//! supplied-operation assessment, and independent PostgreSQL verification.

pub mod execution;
pub mod identity;
pub mod inventory;
pub use inventory::{
    MigrationDescriptor, MigrationEntry, MigrationInventory, MigrationInventoryError,
    MigrationOwner, ModuleMigrationSource,
};
pub mod schema_diff;
pub mod verification;
pub use schema_diff::{
    ColumnSummary, LockClassification, MigrationDiffError, MigrationDryRunReceipt, SchemaOperation,
    classify_operation, classify_operations, compute_migration_plan_digest,
    compute_schema_state_digest, generate_migration_dry_run_receipt,
};

#[cfg(feature = "composition-base")]
#[path = "."]
mod composition {

    use sea_orm_migration::prelude::{ConnectionTrait, DbErr, MigrationTrait, MigratorTrait};
    use sea_orm_migration::sea_orm::{
        ColumnTrait, DatabaseConnection, DbBackend, EntityTrait, PaginatorTrait, QueryFilter,
        QuerySelect,
    };
    use sea_orm_migration::{Migration, seaql_migrations::Entity as Journal};

    use super::execution::{CheckedMigrationPlan, InstallerSchemaPhase};

    // Platform-core migrations — tables that are always present regardless of which
    // optional modules are installed: tenants, users, sessions, roles, permissions,
    // tenant-module registry, tenant locales, builds/releases, platform settings.
    use super::identity::m20250101_000004_create_sessions;
    #[cfg(test)]
    use super::identity::{m20250101_000001_create_tenants, m20250101_000002_create_users};
    #[cfg(feature = "content-schema")]
    mod m20250201_000001_alter_status_to_enums;
    mod m20250212_000001_create_builds;
    mod m20260211_000001_add_event_versioning;
    mod m20260211_000002_create_sys_events;
    mod m20260315_000001_create_user_field_definitions;
    mod m20260316_000001_create_platform_settings;
    mod m20260317_000001_create_flex_standalone_tables;
    #[cfg(feature = "ai-schema")]
    mod m20260403_000001_create_ai_control_plane_tables;
    #[cfg(feature = "ai-schema")]
    mod m20260403_000003_expand_ai_control_plane_for_multiprovider;
    #[cfg(feature = "ai-schema")]
    mod m20260403_000004_expand_ai_control_plane_for_direct_locale;
    mod m20260403_000006_add_sessions_active_lookup_index;
    mod m20260405_000001_expand_locale_storage_columns;
    mod m20260405_000002_split_flex_schema_localized_fields;
    mod m20260405_000003_add_is_localized_to_server_field_definitions;
    mod m20260405_000004_create_flex_attached_localized_values;
    mod m20260407_000001_split_flex_entry_localized_values;
    mod m20260410_000001_cleanup_flex_attached_legacy_inline_metadata;
    mod m20260426_000001_create_install_sessions;
    mod m20260501_000001_create_platform_composition_state;
    mod m20260723_000001_create_event_delivery_settings;
    mod m20260803_000001_create_owner_operation_receipts;
    mod m20260928_000001_create_install_http_jobs;
    mod m20261007_000014_add_sys_events_claim_index;
    mod m20261007_000015_add_sys_events_retention_index;
    mod m20261007_000016_drop_sys_events_superseded_indexes;
    mod m20261025_000001_add_user_login_lockout;
    mod m20261025_000003_add_session_reuse_detection;
    mod m20261025_000005_add_oauth_token_family;
    mod m20261028_000001_enforce_single_running_install_http_job;
    mod m20261101_000001_add_user_password_changed_at;
    mod m20261118_000001_add_sys_event_consumer_retention;
    mod m20261118_000002_add_installer_attempt_fencing;
    mod m20261121_000001_add_sys_events_tenant_projection;
    mod m20261124_000001_quarantine_stale_installer_http_jobs;
    mod m20261125_000001_create_session_refresh_history;
    mod m20261126_000050_add_user_recovery_revision;
    mod m20261127_000010_fence_session_history_parents;
    mod m20261127_000011_session_evidence_integrity;
    mod m20261127_000200_create_outbox_temporal_clock;
    mod m20261127_000201_create_outbox_execution_policy;
    mod m20261127_000202_fence_outbox_execution_policy;
    mod m20261127_000203_fence_outbox_temporal_clock;
    mod m20261127_000204_create_outbox_dispatch_attempts;
    mod m20261127_000205_create_outbox_delivery_checkpoints;
    mod m20261128_000206_fence_outbox_delivery_history;
    mod m20261128_000207_fence_outbox_event_envelope;
    mod m20261128_000208_create_outbox_event_retention_policy;
    mod m20261128_000209_fence_outbox_event_state;
    mod m20261128_000210_fence_outbox_consumer_receipts;
    mod m20261128_000211_fence_outbox_owner_receipts;
    mod m20261128_000212_bind_outbox_retry_policy;
    mod m20261128_000213_reserve_outbox_event_identities;
    mod m20261201_000214_fence_outbox_replay_generation;
    mod m20261201_000215_create_outbox_dlq_replay_audit;
    mod m20261201_000217_fence_outbox_delete_locks;
    mod m20261201_000219_fence_outbox_relation_locks;
    mod m20261201_000220_fence_outbox_policy_relation_locks;
    mod m20261201_000221_fence_outbox_attempt_settlement;
    mod m20261201_000222_allow_outbox_broker_recovery;
    mod m20261201_000223_fence_outbox_delivery_time;
    mod m20261201_000225_fence_outbox_checkpoint_outcome;
    mod m20261201_000226_fence_outbox_attempt_accounting;
    mod m20261201_000227_fence_outbox_retry_deadline;
    mod m20261201_000228_bind_outbox_primary_attempt;
    mod m20261201_000229_create_outbox_admission_waiters;
    mod m20261201_000230_fence_outbox_admission_waiters;
    mod m20261201_000231_fence_outbox_live_claims;
    mod m20261201_000232_fence_outbox_ack_time;
    mod m20261201_000233_fence_outbox_replay_audit_time;
    mod m20261201_000234_fence_outbox_trigger_schema;
    mod m20261201_000235_fence_outbox_settlement_locks;
    mod m20261201_000236_fence_outbox_receipt_admission_clock;
    mod m20261201_000237_fence_outbox_event_clock;
    mod m20261201_000238_require_outbox_replay_audit;
    mod m20261203_000001_create_outbox_consumer_positions;
    mod m20261203_000002_create_outbox_iggy_cutovers;
    mod m20261203_000003_add_outbox_consumer_routes;
    mod m20261203_000004_create_outbox_consumer_completions;
    mod m20261213_000900_scrub_legacy_email_settings;

    #[cfg(test)]
    mod contract_tests;
    #[cfg(test)]
    mod rbac_system_role_repair_tests;

    pub struct Migrator;

    /// SQLite-only migrator for unit tests that exercise portable repository logic.
    ///
    /// Production schema changes are PostgreSQL-native. The entries omitted here
    /// create PostgreSQL functions, triggers, enums, or constraint semantics and
    /// must be verified by PostgreSQL integration tests instead of being silently
    /// approximated by SQLite. The retained schema remains sufficient for portable
    /// service tests and keeps their database setup explicit about that boundary.
    pub struct SqliteTestMigrator;

    const SQLITE_INCOMPATIBLE_MIGRATIONS: &[&str] = &[
        // Product Relations deliberately has a PostgreSQL-only migration chain.
        #[cfg(feature = "product-relations-schema")]
        "m20260914_000001_create_product_relations",
        #[cfg(feature = "product-relations-schema")]
        "m20260921_000002_enforce_product_foreign_keys",
        #[cfg(feature = "product-relations-schema")]
        "m20261017_000003_enforce_relation_positions",
        #[cfg(feature = "product-relations-schema")]
        "m20261017_000005_remove_redundant_product_tenant_key",
        #[cfg(feature = "catalog-schema")]
        "m20260711_000001_product_status_enum",
        #[cfg(feature = "catalog-schema")]
        "m20260711_000002_enforce_product_tenant_integrity",
        #[cfg(feature = "catalog-schema")]
        "m20260711_000003_enforce_catalog_value_invariants",
        #[cfg(feature = "catalog-schema")]
        "m20260711_000004_normalize_product_channel_visibility",
        #[cfg(feature = "catalog-schema")]
        "m20260725_000001_remove_product_image_media_foreign_key",
        #[cfg(feature = "catalog-schema")]
        "m20260725_000002_enforce_catalog_category_tree_invariants",
        #[cfg(feature = "catalog-schema")]
        "m20260725_000003_remove_transitional_catalog_columns",
        #[cfg(feature = "catalog-schema")]
        "m20260730_000001_add_product_index_revision",
        #[cfg(feature = "catalog-schema")]
        "m20260730_000002_add_product_variant_index_revision",
        "m20260730_000010_add_channel_index_revision",
        #[cfg(feature = "catalog-schema")]
        "m20260731_000003_bump_product_index_revision_for_variant_membership",
        #[cfg(feature = "catalog-schema")]
        "m20260731_000004_add_product_index_tombstones",
        "m20260731_000011_add_channel_index_tombstones",
        #[cfg(feature = "catalog-schema")]
        "m20260806_000005_add_product_index_locale_refresh_ledger",
        #[cfg(feature = "catalog-schema")]
        "m20260806_000006_add_product_variant_index_refresh_ledger",
        #[cfg(feature = "catalog-schema")]
        "m20260806_000007_add_product_index_refresh_relay_cursors",
        #[cfg(feature = "catalog-schema")]
        "m20260807_000008_add_product_sales_channel_index_relation_snapshots",
        #[cfg(feature = "catalog-schema")]
        "m20260807_000009_add_product_index_graph_v3_projection_snapshots",
        #[cfg(feature = "catalog-schema")]
        "m20260807_000010_canonicalize_product_index_graph_projection",
        #[cfg(feature = "catalog-schema")]
        "m20260807_000011_add_product_sales_channel_relation_freshness",
        "m20260807_000012_add_channel_index_identity_generation",
        #[cfg(feature = "catalog-schema")]
        "m20260807_000012_add_product_sales_channel_relation_convergence",
        #[cfg(feature = "catalog-schema")]
        "m20260813_000014_canonicalize_product_metadata_tags",
        #[cfg(feature = "catalog-schema")]
        "m20260907_000022_add_product_translation_change_journal",
        #[cfg(feature = "catalog-schema")]
        "m20260908_000023_add_product_variant_translation_change_journal",
        #[cfg(feature = "catalog-schema")]
        "m20260908_000024_add_product_option_translation_change_journal",
        #[cfg(feature = "checkout-schema")]
        "m20260909_000008_add_collection_translation_change_journal",
        #[cfg(feature = "catalog-schema")]
        "m20260909_000025_add_product_image_translation_change_journal",
        #[cfg(feature = "catalog-schema")]
        "m20260913_000026_add_product_attribute_translation_change_journal",
        #[cfg(feature = "catalog-schema")]
        "m20260913_000027_add_product_attribute_schema_translation_change_journal",
        #[cfg(feature = "catalog-schema")]
        "m20260913_000028_add_product_category_form_translation_change_journal",
        #[cfg(feature = "catalog-schema")]
        "m20260913_000029_add_product_attribute_value_translation_target",
        #[cfg(feature = "catalog-schema")]
        "m20260913_000030_add_product_variant_attribute_value_translation_target",
        #[cfg(feature = "catalog-schema")]
        "m20260913_000031_add_product_category_seo_translation_target",
        #[cfg(feature = "catalog-schema")]
        "m20260918_000033_create_variant_axes_and_invariants",
        #[cfg(feature = "catalog-schema")]
        "m20260927_000034_normalize_product_translation_locales",
        #[cfg(feature = "catalog-schema")]
        "m20261109_000040_fix_index_graph_update_trigger",
        #[cfg(feature = "catalog-schema")]
        "m20261116_000043_order_product_index_refresh_ledger_commits",
        #[cfg(feature = "catalog-schema")]
        "m20261117_000044_order_product_channel_convergence_commits",
        #[cfg(feature = "catalog-schema")]
        "m20261125_000045_fix_variant_attribute_translation_delete_revision",
        #[cfg(feature = "catalog-schema")]
        "m20261125_000046_fix_product_attribute_value_translation_delete_revision",
        #[cfg(feature = "catalog-schema")]
        "m20261126_000047_add_product_variant_revision",
        #[cfg(feature = "catalog-schema")]
        "m20261126_000048_bump_product_revision_for_variant_membership",
        #[cfg(feature = "catalog-schema")]
        "m20261126_000049_fix_variant_combination_identity_revision_updates",
        #[cfg(feature = "catalog-schema")]
        "m20261202_000050_enforce_product_channel_visibility",
        #[cfg(feature = "catalog-schema")]
        "m20261203_000051_create_product_index_refresh_causes",
        #[cfg(feature = "catalog-schema")]
        "m20261214_000055_add_variant_image_attachment",
        #[cfg(feature = "catalog-schema")]
        "m20261228_000056_create_product_publication_days",
    ];

    /// Returns whether a named migration is part of the portable SQLite unit-test schema.
    ///
    /// PostgreSQL-native migrations remain mandatory for production and PostgreSQL integration
    /// tests. SQLite-only component tests use this predicate when they intentionally compose a
    /// narrow subset of the platform schema.
    pub fn sqlite_test_migration_is_compatible(migration_name: &str) -> bool {
        !SQLITE_INCOMPATIBLE_MIGRATIONS.contains(&migration_name)
    }

    impl SqliteTestMigrator {
        fn checked_plan() -> Result<CheckedMigrationPlan, DbErr> {
            let mut plan = Migrator::checked_plan()?;
            plan.retain(sqlite_test_migration_is_compatible);
            Ok(plan)
        }
    }

    #[async_trait::async_trait]
    impl MigratorTrait for SqliteTestMigrator {
        fn migrations() -> Vec<Box<dyn MigrationTrait>> {
            Migrator::migrations()
                .into_iter()
                .filter(|migration| sqlite_test_migration_is_compatible(migration.name()))
                .collect()
        }

        async fn install<C: ConnectionTrait>(db: &C) -> Result<(), DbErr> {
            Migrator::install(db).await
        }

        async fn get_migration_with_status<C: ConnectionTrait>(
            db: &C,
        ) -> Result<Vec<Migration>, DbErr> {
            sea_orm_migration::MigratorTraitSelf::get_migration_with_status(
                &Self::checked_plan()?,
                db,
            )
            .await
        }

        async fn get_migration_with_status_read_only<C: ConnectionTrait>(
            db: &C,
        ) -> Result<Vec<Migration>, DbErr> {
            sea_orm_migration::MigratorTraitSelf::get_migration_with_status_read_only(
                &Self::checked_plan()?,
                db,
            )
            .await
        }
    }

    const INSTALLER_OWNER_SCHEMA: &[&str] = &[
        "m20250101_000001_create_tenants",
        "m20260403_000061_create_registry_publish_tables",
        "m20260426_000001_create_install_sessions",
        "m20260722_000034_static_promotions",
        "m20261118_000002_add_installer_attempt_fencing",
    ];

    fn validate_installer_owner_schema(
        inventory: &super::MigrationInventory,
        owner_steps: &[&str],
    ) -> Result<(), DbErr> {
        let selected: Vec<_> = inventory
            .entries()
            .iter()
            .filter(|entry| owner_steps.contains(&entry.migration.as_str()))
            .collect();
        if selected.len() != owner_steps.len() {
            return Err(DbErr::Migration(
                "compiled composition is missing required installer migrations".into(),
            ));
        }
        for (index, entry) in selected.iter().enumerate() {
            if entry.use_transaction == Some(false) {
                return Err(DbErr::Migration(format!(
                    "installer migration {} must support transactional execution",
                    entry.migration
                )));
            }
            for dependency in &entry.after {
                if !selected[..index]
                    .iter()
                    .any(|prior| &prior.migration == dependency)
                {
                    return Err(DbErr::Migration(format!(
                        "installer migration {} requires {dependency} before distribution import",
                        entry.migration
                    )));
                }
            }
        }
        Ok(())
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum InstallationSchema {
        Standard,
        Iggy,
    }

    const IGGY_SCHEMA_BINDING: &str = "m20250101_000000_bind_iggy_installation_schema";
    const STANDARD_BINDING_PREFIX: &str = "m20250101_000000_bind_standard_scope_";

    /// One normalized binding per executable Standard inventory, not one
    /// migration per omitted owner. Keep the historical full plan unmarked.
    fn standard_binding() -> Option<&'static str> {
        static BINDING: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
        BINDING
            .get_or_init(|| {
                use sha2::{Digest, Sha256};

                let mut absent = Vec::new();
                if !cfg!(feature = "accounting-schema") {
                    absent.push("accounting");
                }
                if !cfg!(feature = "ai-schema") {
                    absent.push("ai");
                }
                if !cfg!(feature = "alloy-schema") {
                    absent.push("alloy");
                }
                if !cfg!(feature = "blog-schema") {
                    absent.push("blog");
                }
                if !cfg!(feature = "catalog-schema") {
                    absent.extend(["pricing", "product", "product_bundles"]);
                }
                if !cfg!(feature = "checkout-schema") {
                    absent.extend([
                        "cart",
                        "commerce",
                        "fulfillment",
                        "inventory",
                        "order",
                        "payment",
                    ]);
                }
                if !cfg!(feature = "comments-schema") {
                    absent.push("comments");
                }
                if !cfg!(feature = "content-schema") {
                    absent.push("content");
                }
                if !cfg!(feature = "customer-schema") {
                    absent.push("customer");
                }
                if !cfg!(feature = "digital-key-schema") {
                    absent.push("digital_key");
                }
                if !cfg!(feature = "forms-schema") {
                    absent.push("forms");
                }
                if !cfg!(feature = "forum-schema") {
                    absent.push("forum");
                }
                if !cfg!(feature = "marketplace-allocation-schema") {
                    absent.push("marketplace_allocation");
                }
                if !cfg!(feature = "marketplace-commission-schema") {
                    absent.push("marketplace_commission");
                }
                if !cfg!(feature = "marketplace-balance-schema") {
                    absent.push("marketplace_balance");
                }
                if !cfg!(feature = "marketplace-listing-schema") {
                    absent.push("marketplace_listing");
                }
                if !cfg!(feature = "marketplace-seller-schema") {
                    absent.push("marketplace_seller");
                }
                if !cfg!(feature = "marketplace-payout-schema") {
                    absent.push("marketplace_payout");
                }
                if !cfg!(feature = "mcp-schema") {
                    absent.push("mcp");
                }
                if !cfg!(feature = "media-schema") {
                    absent.push("media");
                }
                if !cfg!(feature = "moderation-schema") {
                    absent.push("moderation");
                }
                if !cfg!(feature = "navigation-schema") {
                    absent.push("navigation");
                }
                if !cfg!(feature = "pages-schema") {
                    absent.push("pages");
                }
                if !cfg!(feature = "product-relations-schema") {
                    absent.push("product_relations");
                }
                if !cfg!(feature = "profiles-schema") {
                    absent.push("profiles");
                }
                if !cfg!(feature = "region-schema") {
                    absent.push("region");
                }
                if !cfg!(feature = "seo-schema") {
                    absent.push("seo");
                }
                if !cfg!(feature = "social-graph-schema") {
                    absent.push("social_graph");
                }
                if !cfg!(feature = "taxonomy-schema") {
                    absent.push("taxonomy");
                }
                if !cfg!(feature = "workflow-schema") {
                    absent.push("workflow");
                }
                if absent.is_empty() {
                    return None;
                }
                absent.sort_unstable();
                // Bounded journal identifier even when many more owners opt out.
                // Only stable owner slugs participate, not local paths or Cargo order.
                let digest = hex::encode(Sha256::digest(absent.join(",").as_bytes()));
                Some(format!("{STANDARD_BINDING_PREFIX}{digest}"))
            })
            .as_deref()
    }

    /// Whether the linked Standard inventory requires an explicit scoped marker.
    pub fn standard_plan_is_scoped() -> bool {
        standard_binding().is_some()
    }

    async fn journal_schema(db: &DatabaseConnection) -> Result<Option<InstallationSchema>, DbErr> {
        let manager = sea_orm_migration::prelude::SchemaManager::new(db);
        if !manager.has_table("seaql_migrations").await? {
            return Ok(None);
        }
        let iggy_bound = Journal::find_by_id(IGGY_SCHEMA_BINDING)
            .one(db)
            .await?
            .is_some();
        let markers = Journal::find()
            .filter(
                sea_orm_migration::seaql_migrations::Column::Version
                    .starts_with(STANDARD_BINDING_PREFIX),
            )
            .limit(2)
            .all(db)
            .await?;
        let binding = match markers.as_slice() {
            [] => None,
            [one] => Some(one.version.as_str()),
            _ => {
                return Err(DbErr::Migration(
                    "multiple Standard migration composition markers".into(),
                ));
            }
        };
        if iggy_bound {
            if binding.is_some() {
                return Err(DbErr::Migration(
                    "conflicting installation schema markers".into(),
                ));
            }
            return Ok(Some(InstallationSchema::Iggy));
        }
        let has_history = binding.is_some() || Journal::find().one(db).await?.is_some();
        check_standard_binding(has_history, binding)?;
        Ok(has_history.then_some(InstallationSchema::Standard))
    }

    fn check_standard_binding(has_history: bool, binding: Option<&str>) -> Result<(), DbErr> {
        if has_history && binding != standard_binding() {
            return Err(DbErr::Migration(
                "the database is bound to a different Standard migration composition".into(),
            ));
        }
        Ok(())
    }

    /// Without auto-migration, reject a Standard journal for another compiled
    /// profile while retaining the existing support for Iggy and empty journals.
    pub async fn validate_installed_host_journal_binding(
        db: &DatabaseConnection,
    ) -> Result<(), DbErr> {
        if db.get_database_backend() == DbBackend::Postgres {
            journal_schema(db).await?;
        }
        Ok(())
    }

    /// Check before the host's ordinary migrator can write anything.
    pub async fn validate_standard_host_journal_binding(
        db: &DatabaseConnection,
    ) -> Result<(), DbErr> {
        installation_schema(db, Some(InstallationSchema::Standard)).await?;
        Ok(())
    }

    /// Resolve the compiled plan for a database. Explicit schema selection is
    /// accepted for a new journal and must match an already bound journal.
    pub async fn installation_inventory(
        db: &DatabaseConnection,
        requested: Option<InstallationSchema>,
    ) -> Result<super::MigrationInventory, DbErr> {
        let schema = installation_schema(db, requested).await?;
        schema
            .inventory()
            .map_err(|error| DbErr::Migration(error.to_string()))
    }

    /// Compare the installed journal with its compiled inventory, without
    /// invoking SeaORM's install path or taking a migration writer lock.
    pub async fn verify_installed_journal_read_only(db: &DatabaseConnection) -> Result<(), DbErr> {
        use sea_orm_migration::sea_orm::{AccessMode, IsolationLevel, Statement, TransactionTrait};

        if db.get_database_backend() != DbBackend::Postgres {
            return Err(DbErr::Migration(
                "candidate journal verification requires PostgreSQL".into(),
            ));
        }
        let tx = db
            .begin_with_config(
                Some(IsolationLevel::RepeatableRead),
                Some(AccessMode::ReadOnly),
            )
            .await?;
        let standard = InstallationSchema::Standard
            .inventory()
            .map_err(|error| DbErr::Migration(error.to_string()))?;
        let iggy = if InstallationSchema::Iggy.is_compiled() {
            Some(
                InstallationSchema::Iggy
                    .inventory()
                    .map_err(|error| DbErr::Migration(error.to_string()))?,
            )
        } else {
            None
        };
        // Bound materialization even if the journal contains unexpected entries.
        let limit = standard.migrations().len().max(
            iggy.as_ref()
                .map_or(0, |inventory| inventory.migrations().len()),
        ) + 1;
        let versions = tx
            .query_all_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT version FROM public.seaql_migrations LIMIT $1",
                [i64::try_from(limit)
                    .map_err(|_| {
                        DbErr::Migration("migration inventory exceeds query bounds".into())
                    })?
                    .into()],
            ))
            .await?
            .into_iter()
            .map(|row| row.try_get::<String>("", "version"))
            .collect::<Result<Vec<_>, _>>()?;
        let inventory = if versions.iter().any(|name| name == IGGY_SCHEMA_BINDING) {
            iggy.as_ref().ok_or_else(|| {
                DbErr::Migration("Iggy installation schema is not compiled".into())
            })?
        } else {
            &standard
        };
        super::verification::validate_journal(&versions, inventory.migrations())
            .map_err(|error| DbErr::Migration(error.to_string()))?;
        // A matching journal does not by itself prove even the base relations
        // are visible to this candidate's database identity.
        tx.execute_unprepared("SELECT 1 FROM public.tenants LIMIT 1")
            .await?;
        tx.execute_unprepared("SELECT 1 FROM public.users LIMIT 1")
            .await?;
        tx.rollback().await?;
        Ok(())
    }

    async fn installation_schema(
        db: &DatabaseConnection,
        requested: Option<InstallationSchema>,
    ) -> Result<InstallationSchema, DbErr> {
        if db.get_database_backend() != DbBackend::Postgres {
            if requested == Some(InstallationSchema::Iggy) {
                return Err(DbErr::Migration("fresh Iggy requires PostgreSQL".into()));
            }
            return Ok(InstallationSchema::Standard);
        }

        let bound = journal_schema(db).await?;
        if let (Some(requested), Some(bound)) = (requested, bound)
            && requested != bound
        {
            return Err(DbErr::Migration(
                "the database is already bound to another migration plan".into(),
            ));
        }
        Ok(bound.or(requested).unwrap_or(InstallationSchema::Standard))
    }

    /// Apply the owner bootstrap using the bound or default layout.
    pub async fn apply_installer_owner_schema(db: &DatabaseConnection) -> Result<(), DbErr> {
        apply_installer_owner_schema_for(db, None).await
    }

    /// Select a schema at the start of installation. Iggy binds that selection
    /// in the migration journal in the same transaction as the owner bootstrap.
    pub async fn apply_installer_owner_schema_for(
        db: &DatabaseConnection,
        requested: Option<InstallationSchema>,
    ) -> Result<(), DbErr> {
        let schema = installation_schema(db, requested).await?;
        apply_installer_schema(db, InstallerSchemaPhase::Owner, schema).await
    }

    /// Resume the plan identified by the target database's journal.
    pub async fn apply_installer_remaining_schema(db: &DatabaseConnection) -> Result<(), DbErr> {
        if db.get_database_backend() != DbBackend::Postgres {
            return Migrator::up(db, None).await;
        }
        let schema = installation_schema(db, None).await?;
        apply_installer_schema(db, InstallerSchemaPhase::Remaining, schema).await
    }

    pub async fn pending_installation_migrations(
        db: &DatabaseConnection,
    ) -> Result<Vec<Migration>, DbErr> {
        let inventory = installation_inventory(db, None).await?;
        let plan = CheckedMigrationPlan::from_inventory(Ok(inventory))?;
        sea_orm_migration::MigratorTraitSelf::get_pending_migrations_read_only(&plan, db).await
    }

    async fn apply_installer_schema(
        db: &DatabaseConnection,
        phase: InstallerSchemaPhase,
        schema: InstallationSchema,
    ) -> Result<(), DbErr> {
        let inventory = schema
            .inventory()
            .map_err(|error| DbErr::Migration(error.to_string()))?;
        let owner_schema = schema.owner_steps();
        validate_installer_owner_schema(&inventory, &owner_schema)?;
        CheckedMigrationPlan::from_inventory(Ok(inventory))?
            .apply_installer_schema(db, &owner_schema, phase)
            .await
    }

    impl InstallationSchema {
        /// Compile-time schema capability, independent of database state.
        pub const fn is_compiled(self) -> bool {
            match self {
                Self::Standard => true,
                Self::Iggy => cfg!(feature = "iggy-schema"),
            }
        }

        fn owner_steps(self) -> Vec<&'static str> {
            match self {
                Self::Standard => standard_binding()
                    .into_iter()
                    .chain(INSTALLER_OWNER_SCHEMA.iter().copied())
                    .collect(),
                Self::Iggy => IGGY_INSTALLER_OWNER_SCHEMA.to_vec(),
            }
        }

        pub fn inventory(
            self,
        ) -> Result<super::MigrationInventory, super::MigrationInventoryError> {
            if !self.is_compiled() {
                return Err(super::MigrationInventoryError::SchemaUnavailable("iggy"));
            }
            super::MigrationInventory::compose(
                platform_migrations(self),
                &module_migration_sources(self),
            )
        }
    }

    #[cfg(test)]
    #[test]
    fn iggy_schema_requires_opt_in() {
        const OUTBOX_TABLE: &str = "m20260211_000002_create_sys_events";
        let standard = Migrator::inventory().unwrap();
        assert!(
            standard
                .migrations()
                .iter()
                .any(|name| name == OUTBOX_TABLE)
        );

        let iggy = InstallationSchema::Iggy.inventory();
        if cfg!(feature = "iggy-schema") {
            let iggy = iggy.unwrap();
            assert_eq!(iggy.migrations()[0], IGGY_SCHEMA_BINDING);
            assert!(!iggy.migrations().iter().any(|name| name == OUTBOX_TABLE));
        } else {
            assert!(matches!(
                iggy,
                Err(super::MigrationInventoryError::SchemaUnavailable("iggy"))
            ));
        }
    }

    const IGGY_INSTALLER_OWNER_SCHEMA: &[&str] = {
        let [first, second, third, fourth, fifth] = *INSTALLER_OWNER_SCHEMA else {
            panic!("update the Iggy owner phase when the standard owner phase changes");
        };
        &[IGGY_SCHEMA_BINDING, first, second, third, fourth, fifth]
    };

    struct BindStandardComposition(&'static str);
    impl sea_orm_migration::MigrationName for BindStandardComposition {
        fn name(&self) -> &str {
            self.0
        }
    }

    #[async_trait::async_trait]
    impl MigrationTrait for BindStandardComposition {
        fn use_transaction(&self) -> Option<bool> {
            Some(true)
        }

        async fn up(&self, manager: &sea_orm_migration::SchemaManager) -> Result<(), DbErr> {
            if Journal::find().count(manager.get_connection()).await? != 0
                || manager.has_table("tenants").await?
                || manager.has_table("sys_events").await?
            {
                return Err(DbErr::Migration(
                    "a scoped Standard plan can only be bound to a fresh installation".into(),
                ));
            }
            Ok(())
        }
    }

    struct BindIggyInstallation;
    impl sea_orm_migration::MigrationName for BindIggyInstallation {
        fn name(&self) -> &str {
            IGGY_SCHEMA_BINDING
        }
    }

    #[async_trait::async_trait]
    impl MigrationTrait for BindIggyInstallation {
        fn use_transaction(&self) -> Option<bool> {
            Some(true)
        }

        async fn up(&self, manager: &sea_orm_migration::SchemaManager) -> Result<(), DbErr> {
            let database = manager.get_connection();
            if database.get_database_backend() != DbBackend::Postgres {
                return Err(DbErr::Migration("fresh Iggy requires PostgreSQL".into()));
            }
            if Journal::find().count(database).await? != 0
                || manager.has_table("tenants").await?
                || manager.has_table("sys_events").await?
            {
                return Err(DbErr::Migration(
                    "an Iggy plan can only be bound to a fresh installation".into(),
                ));
            }
            Ok(())
        }
    }

    struct IggyOwnerReceipts;
    impl sea_orm_migration::MigrationName for IggyOwnerReceipts {
        fn name(&self) -> &str {
            "m20261127_000200_prepare_iggy_owner_operation_receipts"
        }
    }

    #[async_trait::async_trait]
    impl MigrationTrait for IggyOwnerReceipts {
        async fn up(&self, manager: &sea_orm_migration::SchemaManager) -> Result<(), DbErr> {
            rustok_outbox::migration::prepare_owner_operation_receipt_schema(manager).await
        }
    }

    const IGGY_EXCLUDED_OUTBOX_STEPS: &[&str] = &[
        "m20260211_000001_add_event_versioning",
        "m20260211_000002_create_sys_events",
        "m20261007_000014_add_sys_events_claim_index",
        "m20261007_000015_add_sys_events_retention_index",
        "m20261007_000016_drop_sys_events_superseded_indexes",
        "m20261118_000001_add_sys_event_consumer_retention",
        "m20261121_000001_add_sys_events_tenant_projection",
        "m20261127_000200_create_outbox_temporal_clock",
        "m20261127_000201_create_outbox_execution_policy",
        "m20261127_000202_fence_outbox_execution_policy",
        "m20261127_000203_fence_outbox_temporal_clock",
        "m20261127_000204_create_outbox_dispatch_attempts",
        "m20261127_000205_create_outbox_delivery_checkpoints",
        "m20261128_000206_fence_outbox_delivery_history",
        "m20261128_000207_fence_outbox_event_envelope",
        "m20261128_000208_create_outbox_event_retention_policy",
        "m20261128_000209_fence_outbox_event_state",
        "m20261128_000210_fence_outbox_consumer_receipts",
        "m20261128_000211_fence_outbox_owner_receipts",
        "m20261128_000212_bind_outbox_retry_policy",
        "m20261128_000213_reserve_outbox_event_identities",
        "m20261201_000214_fence_outbox_replay_generation",
        "m20261201_000215_create_outbox_dlq_replay_audit",
        "m20261201_000217_fence_outbox_delete_locks",
        "m20261201_000219_fence_outbox_relation_locks",
        "m20261201_000220_fence_outbox_policy_relation_locks",
        "m20261201_000221_fence_outbox_attempt_settlement",
        "m20261201_000222_allow_outbox_broker_recovery",
        "m20261201_000223_fence_outbox_delivery_time",
        "m20261201_000225_fence_outbox_checkpoint_outcome",
        "m20261201_000226_fence_outbox_attempt_accounting",
        "m20261201_000227_fence_outbox_retry_deadline",
        "m20261201_000228_bind_outbox_primary_attempt",
        "m20261201_000229_create_outbox_admission_waiters",
        "m20261201_000230_fence_outbox_admission_waiters",
        "m20261201_000231_fence_outbox_live_claims",
        "m20261201_000232_fence_outbox_ack_time",
        "m20261201_000233_fence_outbox_replay_audit_time",
        "m20261201_000234_fence_outbox_trigger_schema",
        "m20261201_000235_fence_outbox_settlement_locks",
        "m20261201_000236_fence_outbox_receipt_admission_clock",
        "m20261201_000237_fence_outbox_event_clock",
        "m20261201_000238_require_outbox_replay_audit",
        "m20261203_000001_create_outbox_consumer_positions",
        "m20261203_000002_create_outbox_iggy_cutovers",
        "m20261203_000003_add_outbox_consumer_routes",
        "m20261203_000004_create_outbox_consumer_completions",
    ];

    fn module_migration_sources(
        _schema: InstallationSchema,
    ) -> Vec<super::ModuleMigrationSource<'static>> {
        #[cfg(feature = "forum-schema")]
        let forum: &'static dyn rustok_core::MigrationSource = match _schema {
            InstallationSchema::Standard => &rustok_forum::migrations::ForumMigrationSource,
            InstallationSchema::Iggy => &rustok_forum::migrations::FreshIggyForumMigrationSource,
        };
        #[cfg(feature = "moderation-schema")]
        let moderation = if cfg!(feature = "checkout-schema") {
            &rustok_moderation::migrations::ModerationMigrationSource::WithCheckoutHistory
        } else {
            &rustok_moderation::migrations::ModerationMigrationSource::Independent
        };
        vec![
            super::ModuleMigrationSource::new(&rustok_modules::ModulesModule),
            super::ModuleMigrationSource::new(&rustok_tenant::TenantModule),
            #[cfg(feature = "alloy-schema")]
            super::ModuleMigrationSource::from_source(
                alloy::migrations::MODULE_SLUG,
                &alloy::migrations::AlloyMigrationSource,
            ),
            super::ModuleMigrationSource::from_source(
                flex::migrations::MODULE_SLUG,
                &flex::migrations::FlexMigrationSource,
            ),
            super::ModuleMigrationSource::new(&rustok_auth::AuthModule),
            super::ModuleMigrationSource::new(&rustok_rbac::RbacModule),
            super::ModuleMigrationSource::new(&rustok_channel::ChannelModule),
            #[cfg(feature = "navigation-schema")]
            super::ModuleMigrationSource::from_source(
                rustok_navigation::migrations::MODULE_SLUG,
                &rustok_navigation::migrations::NavigationMigrationSource,
            ),
            #[cfg(feature = "checkout-schema")]
            super::ModuleMigrationSource::from_source(
                rustok_cart::migrations::MODULE_SLUG,
                &rustok_cart::migrations::CartMigrationSource,
            ),
            #[cfg(feature = "customer-schema")]
            super::ModuleMigrationSource::from_source(
                rustok_customer::migrations::MODULE_SLUG,
                &rustok_customer::migrations::CustomerMigrationSource,
            ),
            #[cfg(feature = "catalog-schema")]
            super::ModuleMigrationSource::from_source(
                rustok_product::migrations::MODULE_SLUG,
                &rustok_product::migrations::ProductMigrationSource,
            ),
            #[cfg(feature = "product-relations-schema")]
            super::ModuleMigrationSource::from_source(
                rustok_product_relations::migrations::MODULE_SLUG,
                &rustok_product_relations::migrations::ProductRelationsMigrationSource,
            ),
            #[cfg(feature = "catalog-schema")]
            super::ModuleMigrationSource::from_source(
                rustok_product_bundles::migrations::MODULE_SLUG,
                &rustok_product_bundles::migrations::ProductBundlesMigrationSource,
            ),
            #[cfg(feature = "region-schema")]
            super::ModuleMigrationSource::from_source(
                rustok_region::migrations::MODULE_SLUG,
                &rustok_region::migrations::RegionMigrationSource,
            ),
            #[cfg(feature = "catalog-schema")]
            super::ModuleMigrationSource::from_source(
                rustok_pricing::migrations::MODULE_SLUG,
                &rustok_pricing::migrations::PricingMigrationSource,
            ),
            #[cfg(feature = "checkout-schema")]
            super::ModuleMigrationSource::from_source(
                rustok_inventory::migrations::MODULE_SLUG,
                &rustok_inventory::migrations::InventoryMigrationSource,
            ),
            #[cfg(feature = "accounting-schema")]
            super::ModuleMigrationSource::from_source(
                rustok_accounting::migrations::MODULE_SLUG,
                &rustok_accounting::migrations::AccountingMigrationSource,
            ),
            #[cfg(feature = "checkout-schema")]
            super::ModuleMigrationSource::from_source(
                rustok_order::migrations::MODULE_SLUG,
                &rustok_order::migrations::OrderMigrationSource,
            ),
            #[cfg(feature = "checkout-schema")]
            super::ModuleMigrationSource::from_source(
                rustok_payment::migrations::MODULE_SLUG,
                &rustok_payment::migrations::PaymentMigrationSource,
            ),
            #[cfg(feature = "checkout-schema")]
            super::ModuleMigrationSource::from_source(
                rustok_fulfillment::migrations::MODULE_SLUG,
                &rustok_fulfillment::migrations::FulfillmentMigrationSource,
            ),
            #[cfg(feature = "checkout-schema")]
            super::ModuleMigrationSource::from_source(
                rustok_commerce::migrations::MODULE_SLUG,
                &rustok_commerce::migrations::CommerceMigrationSource,
            ),
            #[cfg(feature = "marketplace-seller-schema")]
            super::ModuleMigrationSource::from_source(
                rustok_marketplace_seller::migrations::MODULE_SLUG,
                &rustok_marketplace_seller::migrations::MarketplaceSellerMigrationSource,
            ),
            #[cfg(feature = "marketplace-listing-schema")]
            super::ModuleMigrationSource::from_source(
                rustok_marketplace_listing::migrations::MODULE_SLUG,
                &rustok_marketplace_listing::migrations::MarketplaceListingMigrationSource,
            ),
            #[cfg(feature = "marketplace-allocation-schema")]
            super::ModuleMigrationSource::from_source(
                rustok_marketplace_allocation::migrations::MODULE_SLUG,
                &rustok_marketplace_allocation::migrations::MarketplaceAllocationMigrationSource,
            ),
            #[cfg(feature = "marketplace-commission-schema")]
            super::ModuleMigrationSource::from_source(
                rustok_marketplace_commission::migrations::MODULE_SLUG,
                &rustok_marketplace_commission::migrations::MarketplaceCommissionMigrationSource,
            ),
            #[cfg(feature = "marketplace-balance-schema")]
            super::ModuleMigrationSource::from_source(
                rustok_marketplace_balance::migrations::MODULE_SLUG,
                &rustok_marketplace_balance::migrations::MarketplaceBalanceMigrationSource,
            ),
            #[cfg(feature = "marketplace-payout-schema")]
            super::ModuleMigrationSource::from_source(
                rustok_marketplace_payout::migrations::MODULE_SLUG,
                &rustok_marketplace_payout::migrations::MarketplacePayoutMigrationSource,
            ),
            #[cfg(feature = "moderation-schema")]
            super::ModuleMigrationSource::from_source(
                rustok_moderation::migrations::MODULE_SLUG,
                moderation,
            ),
            #[cfg(feature = "content-schema")]
            super::ModuleMigrationSource::from_source(
                rustok_content::migrations::MODULE_SLUG,
                &rustok_content::migrations::ContentMigrationSource,
            ),
            #[cfg(feature = "blog-schema")]
            super::ModuleMigrationSource::from_source(
                rustok_blog::migrations::MODULE_SLUG,
                &rustok_blog::migrations::BlogMigrationSource,
            ),
            #[cfg(feature = "digital-key-schema")]
            super::ModuleMigrationSource::from_source(
                "digital_key",
                &rustok_digital_key::migrations::DigitalKeyMigrationSource,
            ),
            #[cfg(feature = "comments-schema")]
            super::ModuleMigrationSource::from_source(
                rustok_comments::migrations::MODULE_SLUG,
                &rustok_comments::migrations::CommentsMigrationSource,
            ),
            #[cfg(feature = "pages-schema")]
            super::ModuleMigrationSource::from_source(
                rustok_pages::migrations::MODULE_SLUG,
                &rustok_pages::migrations::PagesMigrationSource,
            ),
            #[cfg(feature = "seo-schema")]
            super::ModuleMigrationSource::from_source(
                rustok_seo::migrations::MODULE_SLUG,
                &rustok_seo::migrations::SeoMigrationSource,
            ),
            #[cfg(feature = "forum-schema")]
            super::ModuleMigrationSource::from_source(rustok_forum::migrations::MODULE_SLUG, forum),
            super::ModuleMigrationSource::new(&rustok_index::IndexModule),
            super::ModuleMigrationSource::new(&rustok_search::SearchModule),
            #[cfg(feature = "taxonomy-schema")]
            super::ModuleMigrationSource::from_source(
                rustok_taxonomy::migrations::MODULE_SLUG,
                &rustok_taxonomy::migrations::TaxonomyMigrationSource,
            ),
            #[cfg(feature = "workflow-schema")]
            super::ModuleMigrationSource::from_source(
                rustok_workflow::migrations::MODULE_SLUG,
                &rustok_workflow::migrations::WorkflowMigrationSource,
            ),
            #[cfg(feature = "media-schema")]
            super::ModuleMigrationSource::from_source(
                rustok_media::migrations::MODULE_SLUG,
                &rustok_media::migrations::MediaMigrationSource,
            ),
            #[cfg(feature = "profiles-schema")]
            super::ModuleMigrationSource::from_source(
                rustok_profiles::migrations::MODULE_SLUG,
                &rustok_profiles::migrations::ProfilesMigrationSource,
            ),
            #[cfg(feature = "social-graph-schema")]
            super::ModuleMigrationSource::from_source(
                rustok_social_graph::migrations::MODULE_SLUG,
                &rustok_social_graph::migrations::SocialGraphMigrationSource,
            ),
            super::ModuleMigrationSource::new(&rustok_translation::TranslationModule),
            #[cfg(feature = "ai-schema")]
            super::ModuleMigrationSource::from_source(
                rustok_ai::migrations::MODULE_SLUG,
                &rustok_ai::AiMigrationSource,
            ),
            super::ModuleMigrationSource::new(&rustok_iggy_connector::IggyConnectorModule),
            #[cfg(feature = "mcp-schema")]
            super::ModuleMigrationSource::new(&rustok_mcp::McpModule),
            #[cfg(feature = "forms-schema")]
            super::ModuleMigrationSource::from_source(
                rustok_forms::migrations::MODULE_SLUG,
                &rustok_forms::migrations::FormsMigrationSource,
            ),
            // This newly admitted leaf owner is additive to existing journals;
            // it must not redefine the historical Standard binding marker.
            #[cfg(feature = "newsletter-schema")]
            super::ModuleMigrationSource::from_source(
                rustok_newsletter::migrations::MODULE_SLUG,
                &rustok_newsletter::migrations::NewsletterMigrationSource,
            ),
        ]
    }

    #[cfg(test)]
    use super::MigrationDescriptor;
    #[cfg(test)]
    use super::inventory::sort_migrations_by_dependencies;

    #[cfg(test)]
    fn collect_migration_descriptors() -> Vec<MigrationDescriptor> {
        module_migration_sources(InstallationSchema::Standard)
            .iter()
            .flat_map(|module| module.source().migration_dependencies())
            .map(MigrationDescriptor::from)
            .collect()
    }

    impl Migrator {
        /// The same compiled composition used by execution, with owner declarations.
        /// This diagnostic inventory grants no release or production authority.
        pub fn inventory() -> Result<super::MigrationInventory, super::MigrationInventoryError> {
            InstallationSchema::Standard.inventory()
        }

        fn checked_plan() -> Result<CheckedMigrationPlan, DbErr> {
            CheckedMigrationPlan::from_inventory(Self::inventory())
        }
    }

    #[async_trait::async_trait]
    impl MigratorTrait for Migrator {
        fn migrations() -> Vec<Box<dyn MigrationTrait>> {
            // SeaORM's static factory cannot return a composition error. Its
            // database entrypoints validate through install or the read-only path.
            Self::inventory()
                .map(|inv| inv.into_migrations())
                .unwrap_or_default()
        }

        async fn install<C: ConnectionTrait>(db: &C) -> Result<(), DbErr> {
            sea_orm_migration::MigratorTraitSelf::install(&Self::checked_plan()?, db).await
        }

        async fn get_migration_with_status<C: ConnectionTrait>(
            db: &C,
        ) -> Result<Vec<Migration>, DbErr> {
            sea_orm_migration::MigratorTraitSelf::get_migration_with_status(
                &Self::checked_plan()?,
                db,
            )
            .await
        }

        async fn get_migration_with_status_read_only<C: ConnectionTrait>(
            db: &C,
        ) -> Result<Vec<Migration>, DbErr> {
            sea_orm_migration::MigratorTraitSelf::get_migration_with_status_read_only(
                &Self::checked_plan()?,
                db,
            )
            .await
        }
    }

    fn platform_migrations(schema: InstallationSchema) -> Vec<Box<dyn MigrationTrait>> {
        let mut all = super::identity::migrations();
        all.extend::<Vec<Box<dyn MigrationTrait>>>(vec![
            #[cfg(feature = "content-schema")]
            Box::new(m20250201_000001_alter_status_to_enums::Migration),
            Box::new(m20250212_000001_create_builds::Migration),
            Box::new(m20260211_000001_add_event_versioning::Migration),
            Box::new(m20260211_000002_create_sys_events::Migration),
            Box::new(m20260315_000001_create_user_field_definitions::Migration),
            Box::new(m20260316_000001_create_platform_settings::Migration),
            Box::new(m20260317_000001_create_flex_standalone_tables::Migration),
            #[cfg(feature = "ai-schema")]
            Box::new(m20260403_000001_create_ai_control_plane_tables::Migration),
            #[cfg(feature = "ai-schema")]
            Box::new(m20260403_000003_expand_ai_control_plane_for_multiprovider::Migration),
            #[cfg(feature = "ai-schema")]
            Box::new(m20260403_000004_expand_ai_control_plane_for_direct_locale::Migration),
            Box::new(m20260403_000006_add_sessions_active_lookup_index::Migration),
            Box::new(m20260405_000001_expand_locale_storage_columns::Migration),
            Box::new(m20260405_000002_split_flex_schema_localized_fields::Migration),
            Box::new(m20260405_000003_add_is_localized_to_server_field_definitions::Migration),
            Box::new(m20260405_000004_create_flex_attached_localized_values::Migration),
            Box::new(m20260407_000001_split_flex_entry_localized_values::Migration),
            Box::new(m20260410_000001_cleanup_flex_attached_legacy_inline_metadata::Migration),
            Box::new(m20260426_000001_create_install_sessions::Migration),
            Box::new(m20260723_000001_create_event_delivery_settings::Migration),
            Box::new(m20260803_000001_create_owner_operation_receipts::Migration),
            Box::new(m20260928_000001_create_install_http_jobs::Migration),
        ]);

        all.push(Box::new(
            m20260501_000001_create_platform_composition_state::Migration,
        ));
        all.push(Box::new(
            m20261007_000014_add_sys_events_claim_index::Migration,
        ));
        all.push(Box::new(
            m20261007_000015_add_sys_events_retention_index::Migration,
        ));
        all.push(Box::new(
            m20261007_000016_drop_sys_events_superseded_indexes::Migration,
        ));
        all.push(Box::new(m20261025_000001_add_user_login_lockout::Migration));
        all.push(Box::new(
            m20261025_000003_add_session_reuse_detection::Migration,
        ));
        all.push(Box::new(m20261025_000005_add_oauth_token_family::Migration));
        all.push(Box::new(
            m20261028_000001_enforce_single_running_install_http_job::Migration,
        ));
        all.push(Box::new(
            m20261101_000001_add_user_password_changed_at::Migration,
        ));
        all.push(Box::new(
            m20261118_000001_add_sys_event_consumer_retention::Migration,
        ));
        all.push(Box::new(
            m20261118_000002_add_installer_attempt_fencing::Migration,
        ));
        all.push(Box::new(
            m20261121_000001_add_sys_events_tenant_projection::Migration,
        ));
        all.push(Box::new(
            m20261124_000001_quarantine_stale_installer_http_jobs::Migration,
        ));
        all.push(Box::new(
            m20261125_000001_create_session_refresh_history::Migration,
        ));
        all.push(Box::new(
            m20261126_000050_add_user_recovery_revision::Migration,
        ));
        all.push(Box::new(
            m20261127_000010_fence_session_history_parents::Migration,
        ));
        all.push(Box::new(
            m20261127_000011_session_evidence_integrity::Migration,
        ));
        all.push(Box::new(
            m20261127_000200_create_outbox_temporal_clock::Migration,
        ));
        all.push(Box::new(
            m20261127_000201_create_outbox_execution_policy::Migration,
        ));
        all.push(Box::new(
            m20261127_000202_fence_outbox_execution_policy::Migration,
        ));
        all.push(Box::new(
            m20261127_000203_fence_outbox_temporal_clock::Migration,
        ));
        all.push(Box::new(
            m20261127_000204_create_outbox_dispatch_attempts::Migration,
        ));
        all.push(Box::new(
            m20261127_000205_create_outbox_delivery_checkpoints::Migration,
        ));
        all.push(Box::new(
            m20261128_000206_fence_outbox_delivery_history::Migration,
        ));
        all.push(Box::new(
            m20261128_000207_fence_outbox_event_envelope::Migration,
        ));
        all.push(Box::new(
            m20261128_000208_create_outbox_event_retention_policy::Migration,
        ));
        all.push(Box::new(
            m20261128_000209_fence_outbox_event_state::Migration,
        ));
        all.push(Box::new(
            m20261128_000210_fence_outbox_consumer_receipts::Migration,
        ));
        all.push(Box::new(
            m20261128_000211_fence_outbox_owner_receipts::Migration,
        ));
        all.push(Box::new(
            m20261128_000212_bind_outbox_retry_policy::Migration,
        ));
        all.push(Box::new(
            m20261128_000213_reserve_outbox_event_identities::Migration,
        ));
        all.push(Box::new(
            m20261201_000214_fence_outbox_replay_generation::Migration,
        ));
        all.push(Box::new(
            m20261201_000215_create_outbox_dlq_replay_audit::Migration,
        ));
        all.push(Box::new(
            m20261201_000217_fence_outbox_delete_locks::Migration,
        ));
        all.push(Box::new(
            m20261201_000219_fence_outbox_relation_locks::Migration,
        ));
        all.push(Box::new(
            m20261201_000220_fence_outbox_policy_relation_locks::Migration,
        ));
        all.push(Box::new(
            m20261201_000221_fence_outbox_attempt_settlement::Migration,
        ));
        all.push(Box::new(
            m20261201_000222_allow_outbox_broker_recovery::Migration,
        ));
        all.push(Box::new(
            m20261201_000223_fence_outbox_delivery_time::Migration,
        ));
        all.push(Box::new(
            m20261201_000225_fence_outbox_checkpoint_outcome::Migration,
        ));
        all.push(Box::new(
            m20261201_000226_fence_outbox_attempt_accounting::Migration,
        ));
        all.push(Box::new(
            m20261201_000227_fence_outbox_retry_deadline::Migration,
        ));
        all.push(Box::new(
            m20261201_000228_bind_outbox_primary_attempt::Migration,
        ));
        all.push(Box::new(
            m20261201_000229_create_outbox_admission_waiters::Migration,
        ));
        all.push(Box::new(
            m20261201_000230_fence_outbox_admission_waiters::Migration,
        ));
        all.push(Box::new(
            m20261201_000231_fence_outbox_live_claims::Migration,
        ));
        all.push(Box::new(m20261201_000232_fence_outbox_ack_time::Migration));
        all.push(Box::new(
            m20261201_000233_fence_outbox_replay_audit_time::Migration,
        ));
        all.push(Box::new(
            m20261201_000234_fence_outbox_trigger_schema::Migration,
        ));
        all.push(Box::new(
            m20261201_000235_fence_outbox_settlement_locks::Migration,
        ));
        all.push(Box::new(
            m20261201_000236_fence_outbox_receipt_admission_clock::Migration,
        ));
        all.push(Box::new(
            m20261201_000237_fence_outbox_event_clock::Migration,
        ));
        all.push(Box::new(
            m20261201_000238_require_outbox_replay_audit::Migration,
        ));
        all.push(Box::new(
            m20261203_000001_create_outbox_consumer_positions::Migration,
        ));
        all.push(Box::new(
            m20261203_000002_create_outbox_iggy_cutovers::Migration,
        ));
        all.push(Box::new(
            m20261203_000003_add_outbox_consumer_routes::Migration,
        ));
        all.push(Box::new(
            m20261203_000004_create_outbox_consumer_completions::Migration,
        ));
        all.push(Box::new(
            m20261213_000900_scrub_legacy_email_settings::Migration,
        ));
        all.extend(rustok_iggy::migrations::journal_migrations());
        if schema == InstallationSchema::Iggy {
            all.retain(|step| !IGGY_EXCLUDED_OUTBOX_STEPS.contains(&step.name()));
            all.push(Box::new(BindIggyInstallation));
            all.push(Box::new(IggyOwnerReceipts));
        } else if let Some(binding) = standard_binding() {
            all.push(Box::new(BindStandardComposition(binding)));
        }
        all
    }

    #[cfg(test)]
    mod sqlite_test_migrator_tests {
        use super::{Migrator, SQLITE_INCOMPATIBLE_MIGRATIONS, SqliteTestMigrator};
        use sea_orm_migration::MigratorTrait;

        #[test]
        fn invalid_composition_is_rejected_before_creating_an_execution_plan() {
            let inventory = crate::MigrationInventory::compose(Vec::new(), &[]);
            assert!(matches!(
                super::CheckedMigrationPlan::from_inventory(inventory),
                Err(sea_orm_migration::DbErr::Migration(message))
                    if message == crate::MigrationInventoryError::EmptyPlan.to_string()
            ));
        }

        #[test]
        fn sqlite_test_migrator_omits_only_declared_production_migrations() {
            let production_names = Migrator::migrations()
                .into_iter()
                .map(|migration| migration.name().to_owned())
                .collect::<std::collections::BTreeSet<_>>();
            let sqlite_names = SqliteTestMigrator::migrations()
                .into_iter()
                .map(|migration| migration.name().to_owned())
                .collect::<std::collections::BTreeSet<_>>();

            for migration_name in SQLITE_INCOMPATIBLE_MIGRATIONS {
                assert!(
                    production_names.contains(*migration_name),
                    "SQLite test migration exclusion must name an existing production migration: {migration_name}"
                );
                assert!(
                    !sqlite_names.contains(*migration_name),
                    "SQLite test migrator must exclude {migration_name}"
                );
            }
            assert_eq!(
                production_names.len() - sqlite_names.len(),
                SQLITE_INCOMPATIBLE_MIGRATIONS.len(),
                "SQLite test migrator must retain every migration not declared PostgreSQL-only"
            );

            for migration_name in [
                #[cfg(feature = "product-relations-schema")]
                "m20260914_000001_create_product_relations",
                #[cfg(feature = "product-relations-schema")]
                "m20260921_000002_enforce_product_foreign_keys",
                #[cfg(feature = "product-relations-schema")]
                "m20261017_000003_enforce_relation_positions",
                #[cfg(feature = "product-relations-schema")]
                "m20261017_000005_remove_redundant_product_tenant_key",
                "m20261116_000043_order_product_index_refresh_ledger_commits",
                "m20261117_000044_order_product_channel_convergence_commits",
                "m20261125_000045_fix_variant_attribute_translation_delete_revision",
                "m20261125_000046_fix_product_attribute_value_translation_delete_revision",
                "m20261126_000047_add_product_variant_revision",
                "m20261126_000048_bump_product_revision_for_variant_membership",
                "m20261126_000049_fix_variant_combination_identity_revision_updates",
                "m20261202_000050_enforce_product_channel_visibility",
                "m20261203_000051_create_product_index_refresh_causes",
                "m20261214_000055_add_variant_image_attachment",
                "m20261228_000056_create_product_publication_days",
            ] {
                assert!(
                    !sqlite_names.contains(migration_name),
                    "PostgreSQL-only migration {migration_name} must not enter SQLite tests"
                );
            }
            #[cfg(feature = "catalog-schema")]
            for migration_name in [
                "m20261017_000036_add_sqlite_tenant_identity_keys",
                "m20260916_000001_create_bundles",
                "m20261017_000002_normalize_bundle_translation_locales",
                "m20261017_000004_enforce_bundle_tenant_integrity",
            ] {
                assert!(
                    sqlite_names.contains(migration_name),
                    "the portable SQLite schema must include {migration_name}"
                );
            }
        }

        #[tokio::test]
        async fn sqlite_test_migrator_applies_the_portable_schema() {
            let db = rustok_test_utils::db::setup_test_db().await;
            let expected: Vec<_> = Migrator::inventory()
                .expect("valid compiled composition")
                .migrations()
                .iter()
                .filter(|name| super::sqlite_test_migration_is_compatible(name))
                .cloned()
                .collect();
            let pending: Vec<_> = SqliteTestMigrator::get_pending_migrations_read_only(&db)
                .await
                .expect("portable inventory can be read on an empty database")
                .into_iter()
                .map(|migration| migration.name().to_owned())
                .collect();
            assert_eq!(pending, expected);
            assert!(
                !sea_orm_migration::SchemaManager::new(&db)
                    .has_table("seaql_migrations")
                    .await
                    .expect("journal table can be inspected")
            );

            SqliteTestMigrator::up(&db, None)
                .await
                .expect("SQLite test migrator must apply its declared portable schema");
            let applied: Vec<_> = SqliteTestMigrator::get_applied_migrations_read_only(&db)
                .await
                .expect("portable migrations can be read after execution")
                .into_iter()
                .map(|migration| migration.name().to_owned())
                .collect();
            assert_eq!(applied, expected);
        }
    }

    #[cfg(test)]
    mod tests {
        use super::{MigrationDescriptor, Migrator, sort_migrations_by_dependencies};
        use rustok_test_utils::setup_test_db;
        use sea_orm_migration::MigratorTrait;

        #[tokio::test]
        async fn installer_owner_schema_is_a_minimal_restart_safe_bootstrap() {
            let db = setup_test_db().await;

            super::apply_installer_owner_schema(&db)
                .await
                .expect("owner bootstrap applies");
            super::apply_installer_owner_schema(&db)
                .await
                .expect("owner bootstrap replays exactly");

            let manager = sea_orm_migration::SchemaManager::new(&db);
            for table in [
                "tenants",
                "registry_publish_requests",
                "registry_module_releases",
                "install_sessions",
                "module_static_distribution_builds",
                "module_static_distribution_release_state",
            ] {
                assert!(manager.has_table(table).await.unwrap(), "missing {table}");
            }
            assert!(
                manager
                    .has_column("install_sessions", "attempt_generation")
                    .await
                    .unwrap(),
                "installer attempt generation must exist before the owner import boundary"
            );
            assert!(
                manager
                    .has_column("install_step_receipts", "attempt_generation")
                    .await
                    .unwrap(),
                "installer receipts must persist their attempt generation"
            );
            assert!(
                !manager.has_table("users").await.unwrap(),
                "tenant/runtime schema must remain untouched before owner import"
            );
            assert!(
                !manager
                    .has_table("module_artifact_installations")
                    .await
                    .unwrap(),
                "dynamic module schema must remain after the owner-import boundary"
            );
        }

        #[cfg(feature = "forum-schema")]
        #[test]
        fn forum_schema_only_source_keeps_journal_identity_and_safety() {
            const MIGRATION: &str = "m20261203_000048_retire_forum_outbox_reply_guard";
            let inventory =
                super::Migrator::inventory().expect("valid platform migration inventory");
            let latest = inventory
                .entries()
                .iter()
                .find(|entry| entry.migration == MIGRATION)
                .expect("Forum migration must remain in the installer inventory");
            assert_eq!(
                latest.owner,
                crate::MigrationOwner::Module {
                    slug: "forum".to_owned(),
                },
            );
            assert_eq!(
                latest.after,
                ["m20261126_000047_allow_topic_solution_snapshot_replay"],
            );
            assert_eq!(
                latest.safety,
                Some(rustok_core::MigrationSafetyMetadata::new(
                    MIGRATION,
                    rustok_core::MigrationSafetyClass::MaintenanceOnly,
                    rustok_core::MigrationPhaseConstraint::MaintenanceWindow,
                )),
            );
        }

        #[test]
        fn module_migration_sources_cover_server_module_crates() {
            let slugs = super::module_migration_sources(super::InstallationSchema::Standard)
                .iter()
                .map(|module| module.slug())
                .collect::<Vec<_>>();

            assert!(
                slugs.starts_with(&[
                    "modules",
                    "tenant",
                    #[cfg(feature = "alloy-schema")]
                    "alloy",
                    "flex",
                    "auth",
                    "rbac",
                    "channel",
                    #[cfg(feature = "navigation-schema")]
                    "navigation",
                    #[cfg(feature = "checkout-schema")]
                    "cart",
                    #[cfg(feature = "customer-schema")]
                    "customer",
                    #[cfg(feature = "catalog-schema")]
                    "product",
                    #[cfg(feature = "product-relations-schema")]
                    "product_relations",
                    #[cfg(feature = "catalog-schema")]
                    "product_bundles",
                    #[cfg(feature = "region-schema")]
                    "region",
                    #[cfg(feature = "catalog-schema")]
                    "pricing",
                    #[cfg(feature = "checkout-schema")]
                    "inventory",
                    #[cfg(feature = "accounting-schema")]
                    "accounting",
                    #[cfg(feature = "checkout-schema")]
                    "order",
                    #[cfg(feature = "checkout-schema")]
                    "payment",
                    #[cfg(feature = "checkout-schema")]
                    "fulfillment",
                    #[cfg(feature = "checkout-schema")]
                    "commerce",
                    #[cfg(feature = "marketplace-seller-schema")]
                    "marketplace_seller",
                    #[cfg(feature = "marketplace-listing-schema")]
                    "marketplace_listing",
                    #[cfg(feature = "marketplace-allocation-schema")]
                    "marketplace_allocation",
                    #[cfg(feature = "marketplace-commission-schema")]
                    "marketplace_commission",
                    #[cfg(feature = "marketplace-balance-schema")]
                    "marketplace_balance",
                    #[cfg(feature = "marketplace-payout-schema")]
                    "marketplace_payout",
                    #[cfg(feature = "moderation-schema")]
                    "moderation",
                    #[cfg(feature = "content-schema")]
                    "content",
                    #[cfg(feature = "blog-schema")]
                    "blog",
                    #[cfg(feature = "digital-key-schema")]
                    "digital_key",
                    #[cfg(feature = "comments-schema")]
                    "comments",
                    #[cfg(feature = "pages-schema")]
                    "pages",
                    #[cfg(feature = "seo-schema")]
                    "seo",
                    #[cfg(feature = "forum-schema")]
                    "forum",
                    "index",
                    "search",
                    #[cfg(feature = "taxonomy-schema")]
                    "taxonomy",
                    #[cfg(feature = "workflow-schema")]
                    "workflow",
                    #[cfg(feature = "media-schema")]
                    "media",
                    #[cfg(feature = "profiles-schema")]
                    "profiles",
                    #[cfg(feature = "social-graph-schema")]
                    "social_graph",
                    "translation",
                    #[cfg(feature = "ai-schema")]
                    "ai",
                    "iggy_connector",
                    #[cfg(feature = "mcp-schema")]
                    "mcp",
                    #[cfg(feature = "forms-schema")]
                    "forms",
                ]),
                "descriptor aggregation must cover every module crate whose migrations are included in the server migrator"
            );
        }

        #[test]
        fn composed_flex_migrations_keep_owner_dependencies_and_safety_metadata() {
            use super::super::MigrationOwner;
            use rustok_core::MigrationSource;

            let inventory = Migrator::inventory().unwrap();
            let source = flex::migrations::FlexMigrationSource;
            let expected = source.migrations();
            let owner = MigrationOwner::Module {
                slug: "flex".to_owned(),
            };
            let entries: Vec<_> = inventory
                .entries()
                .iter()
                .filter(|entry| entry.owner == owner)
                .collect();
            assert_eq!(entries.len(), 9);
            assert_eq!(
                entries
                    .iter()
                    .map(|entry| entry.migration.as_str())
                    .collect::<Vec<_>>(),
                expected
                    .iter()
                    .map(|migration| migration.name())
                    .collect::<Vec<_>>(),
            );
            let dependencies = source.migration_dependencies();
            let safety = source.migration_safety_metadata();
            for (entry, migration) in entries.iter().zip(&expected) {
                let after = dependencies
                    .iter()
                    .find(|value| value.migration == entry.migration)
                    .map(|value| value.after.as_slice())
                    .unwrap_or_default();
                assert_eq!(
                    entry.after.iter().map(String::as_str).collect::<Vec<_>>(),
                    after,
                );
                assert_eq!(
                    entry.safety.as_ref(),
                    safety
                        .iter()
                        .find(|value| value.migration == entry.migration),
                );
                assert_eq!(entry.use_transaction, migration.use_transaction());
            }
        }

        #[cfg(feature = "alloy-schema")]
        #[test]
        fn composed_alloy_migrations_keep_the_owner_and_executable_identities() {
            use super::super::MigrationOwner;
            use rustok_core::MigrationSource;

            let inventory = Migrator::inventory().unwrap();
            let expected = alloy::migrations::AlloyMigrationSource.migrations();
            let owner = MigrationOwner::Module {
                slug: alloy::migrations::MODULE_SLUG.to_owned(),
            };
            let entries: Vec<_> = inventory
                .entries()
                .iter()
                .filter(|entry| entry.owner == owner)
                .collect();
            assert_eq!(entries.len(), 11);
            assert_eq!(
                entries
                    .iter()
                    .map(|entry| entry.migration.as_str())
                    .collect::<Vec<_>>(),
                expected
                    .iter()
                    .map(|migration| migration.name())
                    .collect::<Vec<_>>(),
            );
            assert_eq!(
                entries
                    .iter()
                    .map(|entry| entry.use_transaction)
                    .collect::<Vec<_>>(),
                expected
                    .iter()
                    .map(|migration| migration.use_transaction())
                    .collect::<Vec<_>>(),
            );
            assert!(
                entries
                    .iter()
                    .all(|entry| entry.after.is_empty() && entry.safety.is_none())
            );
        }

        #[cfg(any(feature = "media-schema", feature = "profiles-schema"))]
        #[test]
        fn composed_media_and_profiles_schema_preserves_history_without_runtime() {
            use super::super::MigrationOwner;

            #[cfg(feature = "media-schema")]
            let media: &[(&str, &[&str])] = &[
                (
                    "m20260722_000001_create_media_lifecycle",
                    &[
                        "m20250101_000001_create_tenants",
                        "m20250101_000002_create_users",
                    ],
                ),
                ("m20260726_000002_add_media_translation_revision", &[]),
                ("m20260727_000003_create_media_translation_changes", &[]),
                ("m20260916_000004_add_media_owner_module", &[]),
                ("m20260924_000005_add_media_asset_reference_holds", &[]),
                ("m20261208_000006_order_media_translation_changes", &[]),
            ];
            #[cfg(feature = "profiles-schema")]
            let profiles: &[(&str, &[&str])] = &[
                ("m20260326_000001_create_profiles_tables", &[]),
                ("m20260330_000002_create_profile_tags", &[]),
                (
                    "m20260721_000009_expand_profile_locale_storage_columns",
                    &[],
                ),
                (
                    "m20260721_000010_move_profile_display_name_to_translations",
                    &[],
                ),
                (
                    "m20260813_000011_enforce_profile_tag_tenant_integrity",
                    &["m20260711_000001_add_tenant_identity_key"],
                ),
            ];

            let standard = Migrator::inventory().unwrap();
            let mut inventories = vec![standard];
            if cfg!(feature = "iggy-schema") {
                inventories.push(super::InstallationSchema::Iggy.inventory().unwrap());
            }
            for inventory in inventories {
                for (slug, history) in [
                    #[cfg(feature = "media-schema")]
                    ("media", media),
                    #[cfg(feature = "profiles-schema")]
                    ("profiles", profiles),
                ] {
                    let owner = MigrationOwner::Module { slug: slug.into() };
                    let actual: Vec<_> = inventory
                        .entries()
                        .iter()
                        .filter(|entry| entry.owner == owner)
                        .collect();
                    assert_eq!(actual.len(), history.len());
                    for (entry, &(name, after)) in actual.iter().zip(history) {
                        assert_eq!(entry.migration, name);
                        assert_eq!(entry.after, after);
                        assert!(entry.safety.is_none());
                        assert_eq!(entry.use_transaction, None);
                    }
                }
            }
        }

        #[test]
        fn ai_platform_history_matches_the_selected_schema() {
            let names = Migrator::inventory().unwrap();
            for legacy in [
                "m20260403_000001_create_ai_control_plane_tables",
                "m20260403_000003_expand_ai_control_plane_for_multiprovider",
                "m20260403_000004_expand_ai_control_plane_for_direct_locale",
            ] {
                assert_eq!(
                    names
                        .migrations()
                        .iter()
                        .any(|migration| migration == legacy),
                    cfg!(feature = "ai-schema"),
                    "unexpected scope for {legacy}"
                );
            }
        }

        #[cfg(feature = "ai-schema")]
        #[test]
        fn composed_ai_migrations_keep_the_owner_and_executable_identities() {
            use super::super::MigrationOwner;
            use rustok_core::MigrationSource;

            let inventory = Migrator::inventory().unwrap();
            let expected = rustok_ai::AiMigrationSource.migrations();
            let ai_owner = MigrationOwner::Module {
                slug: rustok_ai::migrations::MODULE_SLUG.to_owned(),
            };
            let entries: Vec<_> = inventory
                .entries()
                .iter()
                .filter(|entry| entry.owner == ai_owner)
                .collect();
            assert_eq!(entries.len(), 6);
            assert_eq!(
                entries
                    .iter()
                    .map(|entry| entry.migration.as_str())
                    .collect::<Vec<_>>(),
                expected
                    .iter()
                    .map(|migration| migration.name())
                    .collect::<Vec<_>>(),
            );
            assert_eq!(
                entries
                    .iter()
                    .map(|entry| entry.use_transaction)
                    .collect::<Vec<_>>(),
                expected
                    .iter()
                    .map(|migration| migration.use_transaction())
                    .collect::<Vec<_>>(),
            );
            assert!(
                entries
                    .iter()
                    .all(|entry| entry.after.is_empty() && entry.safety.is_none())
            );
        }

        #[cfg(feature = "taxonomy-schema")]
        #[test]
        fn migrator_keeps_taxonomy_owner_migrations_in_canonical_order() {
            let names = Migrator::migrations()
                .into_iter()
                .map(|migration| migration.name().to_string())
                .collect::<Vec<_>>();
            let translation_target = names
                .iter()
                .position(|name| name == "m20260803_000007_add_translation_target_support")
                .expect("taxonomy translation-target migration must exist");
            let remove_term_status = names
                .iter()
                .position(|name| name == "m20260813_000009_remove_term_status")
                .expect("taxonomy term-status removal migration must exist");

            assert!(
                translation_target < remove_term_status,
                "taxonomy translation-change storage must exist before term-status removal updates it"
            );
        }

        #[test]
        fn migrator_places_flex_generation_before_every_owner_trigger() {
            let names = Migrator::migrations()
                .into_iter()
                .map(|migration| migration.name().to_string())
                .collect::<Vec<_>>();
            let generation = names
                .iter()
                .position(|name| {
                    name == "m20260716_000000_create_field_definition_cache_generation"
                })
                .expect("Flex-owned generation migration must exist");

            for trigger in [
                "m20260716_000001_create_flex_field_definition_cache_generation",
                #[cfg(feature = "catalog-schema")]
                "m20260716_000002_add_product_field_cache_generation_trigger",
                #[cfg(feature = "checkout-schema")]
                "m20260716_000003_add_order_field_cache_generation_trigger",
                #[cfg(feature = "forum-schema")]
                "m20260716_000004_add_topic_field_cache_generation_trigger",
            ] {
                let trigger_index = names
                    .iter()
                    .position(|name| name == trigger)
                    .unwrap_or_else(|| panic!("owner trigger migration {trigger} must exist"));
                assert!(
                    generation < trigger_index,
                    "Flex generation must exist before owner trigger {trigger}"
                );
            }
        }

        #[test]
        fn migrator_uses_unique_canonical_migration_names() {
            let mut names = std::collections::BTreeSet::new();
            for migration in Migrator::migrations() {
                let name = migration.name().to_string();
                assert_ne!(name, "mod", "migration identity must not come from mod.rs");
                assert!(
                    names.insert(name.clone()),
                    "migration identity must be unique: {name}"
                );
            }
        }

        #[cfg(feature = "checkout-schema")]
        #[test]
        fn historical_checkout_plan_cannot_omit_customer_schema() {
            const CUSTOMER: &str = "m20260325_000103_create_customers_table";
            const LEGACY_GUARD: &str = "m20260713_000109_enforce_fulfillment_integrity";
            const ORDER_GUARD: &str = "m20261218_000123_bind_fulfillment_buyer_to_order";

            let inventory = Migrator::inventory().expect("valid checkout migration plan");
            let position = |name| {
                inventory
                    .migrations()
                    .iter()
                    .position(|entry| entry == name)
                    .unwrap_or_else(|| panic!("missing migration {name}"))
            };
            assert!(position(CUSTOMER) < position(LEGACY_GUARD));
            assert!(position(LEGACY_GUARD) < position(ORDER_GUARD));

            let schema = super::InstallationSchema::Standard;
            let mut sources = super::module_migration_sources(schema);
            sources.retain(|source| source.slug() != "customer");
            let result =
                crate::MigrationInventory::compose(super::platform_migrations(schema), &sources);
            match result {
                Err(crate::MigrationInventoryError::MissingDependency {
                    migration,
                    dependency,
                }) => {
                    assert_eq!(migration, LEGACY_GUARD);
                    assert_eq!(dependency, CUSTOMER);
                }
                Err(error) => panic!("unexpected checkout composition error: {error}"),
                Ok(_) => panic!("checkout history cannot omit the Customer prerequisite"),
            }
        }

        #[test]
        fn dependency_sort_rejects_missing_dependency() {
            let mut migrations: Vec<Box<dyn sea_orm_migration::MigrationTrait>> = vec![
                Box::new(super::m20250101_000001_create_tenants::Migration),
                Box::new(super::m20250101_000002_create_users::Migration),
            ];
            let descriptors = vec![MigrationDescriptor::new(
                "m20250101_000002_create_users",
                ["m99999999_000001_missing_dep"],
            )];

            let err = sort_migrations_by_dependencies(&mut migrations, &descriptors)
                .expect_err("missing dependency must fail");
            assert!(
                matches!(
                    err,
                    crate::MigrationInventoryError::MissingDependency { .. }
                ),
                "unexpected error: {err}"
            );
        }

        #[test]
        fn dependency_sort_rejects_cycle() {
            let mut migrations: Vec<Box<dyn sea_orm_migration::MigrationTrait>> = vec![
                Box::new(super::m20250101_000001_create_tenants::Migration),
                Box::new(super::m20250101_000002_create_users::Migration),
            ];
            let descriptors = vec![
                MigrationDescriptor::new(
                    "m20250101_000001_create_tenants",
                    ["m20250101_000002_create_users"],
                ),
                MigrationDescriptor::new(
                    "m20250101_000002_create_users",
                    ["m20250101_000001_create_tenants"],
                ),
            ];

            let err =
                sort_migrations_by_dependencies(&mut migrations, &descriptors).expect_err("cycle");
            assert!(
                matches!(err, crate::MigrationInventoryError::DependencyCycle(_)),
                "unexpected error: {err}"
            );
        }

        #[test]
        fn dependency_sort_rejects_duplicate_descriptor_for_same_migration() {
            let mut migrations: Vec<Box<dyn sea_orm_migration::MigrationTrait>> = vec![
                Box::new(super::m20250101_000001_create_tenants::Migration),
                Box::new(super::m20250101_000002_create_users::Migration),
            ];
            let descriptors = vec![
                MigrationDescriptor::new(
                    "m20250101_000002_create_users",
                    ["m20250101_000001_create_tenants"],
                ),
                MigrationDescriptor::new("m20250101_000002_create_users", [] as [&str; 0]),
            ];

            let err = sort_migrations_by_dependencies(&mut migrations, &descriptors)
                .expect_err("duplicate descriptor must fail");
            assert!(
                matches!(
                    err,
                    crate::MigrationInventoryError::DuplicateDeclaration { .. }
                ),
                "unexpected error: {err}"
            );
        }

        #[test]
        fn dependency_sort_keeps_lexical_order_without_descriptors() {
            let mut migrations: Vec<Box<dyn sea_orm_migration::MigrationTrait>> = vec![
                Box::new(super::m20250101_000002_create_users::Migration),
                Box::new(super::m20250101_000001_create_tenants::Migration),
            ];
            let descriptors: Vec<MigrationDescriptor> = Vec::new();

            sort_migrations_by_dependencies(&mut migrations, &descriptors)
                .expect("empty descriptors must preserve lexical default");

            let names = migrations
                .iter()
                .map(|migration| migration.name().to_string())
                .collect::<Vec<_>>();
            assert_eq!(
                names,
                vec![
                    "m20250101_000002_create_users".to_string(),
                    "m20250101_000001_create_tenants".to_string(),
                ],
                "sorting helper must not reorder migrations when no dependency metadata is provided"
            );
        }

        #[test]
        fn dependency_sort_reconsiders_earlier_migration_after_each_unlock() {
            let mut migrations: Vec<Box<dyn sea_orm_migration::MigrationTrait>> = vec![
                Box::new(super::m20250101_000002_create_users::Migration),
                Box::new(super::m20250101_000004_create_sessions::Migration),
                Box::new(super::m20250101_000001_create_tenants::Migration),
            ];
            let descriptors = vec![MigrationDescriptor::new(
                "m20250101_000002_create_users",
                ["m20250101_000001_create_tenants"],
            )];

            sort_migrations_by_dependencies(&mut migrations, &descriptors)
                .expect("dependency chain must sort");

            let names = migrations
                .iter()
                .map(|migration| migration.name().to_string())
                .collect::<Vec<_>>();
            assert_eq!(
                names,
                vec![
                    "m20250101_000004_create_sessions",
                    "m20250101_000001_create_tenants",
                    "m20250101_000002_create_users",
                ],
                "an earlier blocked migration must run immediately after its dependency becomes available"
            );
        }

        #[test]
        fn migrator_includes_auth_migrations_in_sorted_order() {
            let names: Vec<String> = Migrator::migrations()
                .into_iter()
                .map(|migration| migration.name().to_string())
                .collect();

            assert!(
                names.contains(&"m20260308_000001_create_oauth_apps".to_string()),
                "server migrator must include oauth app migration"
            );
            assert!(
                names.contains(&"m20260308_000002_create_oauth_tokens".to_string()),
                "server migrator must include oauth token migration"
            );

            for name in &names {
                let migration_index = names
                    .iter()
                    .position(|candidate| candidate == name)
                    .expect("migration exists");
                for dependency in super::collect_migration_descriptors()
                    .into_iter()
                    .filter(|descriptor| descriptor.migration == *name)
                    .flat_map(|descriptor| descriptor.after.into_iter())
                {
                    let dependency_index = names
                        .iter()
                        .position(|candidate| candidate == &dependency)
                        .expect("dependency migration exists");
                    assert!(
                        dependency_index < migration_index,
                        "migration {name} must run after dependency {dependency}"
                    );
                }
            }
        }

        #[cfg(feature = "product-relations-schema")]
        #[test]
        fn migrator_includes_product_relation_and_bundle_migrations() {
            let names = Migrator::migrations()
                .into_iter()
                .map(|migration| migration.name().to_string())
                .collect::<Vec<_>>();

            for migration in [
                "m20260914_000001_create_product_relations",
                "m20260921_000002_enforce_product_foreign_keys",
                "m20261017_000003_enforce_relation_positions",
                "m20261017_000005_remove_redundant_product_tenant_key",
                "m20260916_000001_create_bundles",
                "m20261017_000002_normalize_bundle_translation_locales",
                "m20261017_000004_enforce_bundle_tenant_integrity",
            ] {
                assert!(
                    names.iter().any(|name| name == migration),
                    "server migrator must include Product-family migration {migration}"
                );
            }

            let position = |migration: &str| {
                names
                    .iter()
                    .position(|name| name == migration)
                    .expect("required Product-family migration must be present")
            };
            assert!(
                position("m20250130_000012_create_commerce_products")
                    < position("m20260914_000001_create_product_relations"),
                "Product Relations must run after the Product schema exists"
            );
            assert!(
                position("m20260701_000002_add_product_catalog_tenant_consistency_constraints")
                    < position("m20260916_000001_create_bundles"),
                "Product Bundles must run after PostgreSQL tenant-scoped Product keys exist"
            );
            assert!(
                position("m20260916_000001_create_bundles")
                    < position("m20261017_000002_normalize_bundle_translation_locales"),
                "Product Bundle locale normalization must run after the Bundle schema exists"
            );
            assert!(
                position("m20261017_000002_normalize_bundle_translation_locales")
                    < position("m20261017_000004_enforce_bundle_tenant_integrity"),
                "Product Bundle tenant integrity must run after locale normalization"
            );
            assert!(
                position("m20261017_000036_add_sqlite_tenant_identity_keys")
                    < position("m20261017_000004_enforce_bundle_tenant_integrity"),
                "Product Bundle tenant integrity must run after portable parent identity keys"
            );
            assert!(
                position("m20260914_000001_create_product_relations")
                    < position("m20260921_000002_enforce_product_foreign_keys"),
                "Product Relation foreign keys must run after their table exists"
            );
            assert!(
                position("m20261017_000003_enforce_relation_positions")
                    < position("m20261017_000005_remove_redundant_product_tenant_key"),
                "Product Relation tenant-key cleanup must run after Relation constraints"
            );
        }

        #[cfg(feature = "product-relations-schema")]
        #[test]
        fn migrator_collects_product_family_migration_sources() {
            let sources = super::module_migration_sources(super::InstallationSchema::Standard);
            for slug in ["product_relations", "product_bundles"] {
                assert!(
                    sources.iter().any(|source| source.slug() == slug),
                    "server migrator must collect migration dependencies for {slug}"
                );
            }
        }

        #[test]
        fn newsletter_schema_selects_the_existing_owner_migration_once() {
            const NAME: &str = "m20261009_000040_create_newsletter_tables";
            let inventory = Migrator::inventory().unwrap();
            let entries: Vec<_> = inventory
                .entries()
                .iter()
                .filter(|entry| entry.migration == NAME)
                .collect();
            assert_eq!(
                entries.len(),
                usize::from(cfg!(feature = "newsletter-schema"))
            );
            if let [entry] = entries.as_slice() {
                assert!(
                    matches!(&entry.owner, crate::MigrationOwner::Module { slug } if slug == "newsletter")
                );
            }
        }

        #[cfg(feature = "moderation-schema")]
        #[test]
        fn moderation_inventory_matches_checkout_selection() {
            use rustok_core::MigrationSource;
            use rustok_moderation::migrations::ModerationMigrationSource;

            const FIRST: &str = "m20260720_000001_create_moderation_core";
            const LEGACY: &str = "m20260713_000117_enforce_checkout_fulfillment_identity";
            let independent = ModerationMigrationSource::Independent.migration_dependencies();
            let combined = ModerationMigrationSource::WithCheckoutHistory.migration_dependencies();
            assert_eq!(independent.len(), 4);
            assert_eq!(combined.len(), 4);
            assert_eq!(independent[0].migration, FIRST);
            assert!(independent[0].after.is_empty());
            assert_eq!(combined[0].after, vec![LEGACY]);
            assert_eq!(independent[1..], combined[1..]);

            let inventory = Migrator::inventory().expect("valid Standard inventory");
            let moderation: Vec<_> = inventory
                .entries()
                .iter()
                .filter(|entry| {
                    matches!(&entry.owner, crate::MigrationOwner::Module { slug } if slug == "moderation")
                })
                .collect();
            let expected = if cfg!(feature = "checkout-schema") {
                &combined
            } else {
                &independent
            };
            assert_eq!(moderation.len(), expected.len());
            for (entry, descriptor) in moderation.iter().zip(expected) {
                assert_eq!(entry.migration, descriptor.migration);
                assert_eq!(entry.after, descriptor.after);
            }
            assert_eq!(
                inventory.migrations().iter().any(|name| name == LEGACY),
                cfg!(feature = "checkout-schema")
            );
        }

        // CI selects this exact test with moderation-schema alone. If the
        // feature accidentally activates Checkout, the test must not exist and
        // the CI's one-test assertion fails rather than reporting a false pass.
        #[cfg(all(feature = "moderation-schema", not(feature = "checkout-schema")))]
        #[tokio::test]
        async fn moderation_inventory_is_independent_without_checkout() {
            moderation_inventory_matches_checkout_selection();
            let inventory = Migrator::inventory().expect("valid independent plan");
            let checkout_owners = [
                "cart",
                "commerce",
                "fulfillment",
                "inventory",
                "order",
                "payment",
            ];
            assert!(!inventory.entries().iter().any(|entry| {
                matches!(&entry.owner, crate::MigrationOwner::Module { slug } if checkout_owners.contains(&slug.as_str()))
            }));

            // Apply the actual four owner DDL steps without creating foreign
            // owner tables. The historical ordering edge is not a DDL need.
            let db = setup_test_db().await;
            let manager = sea_orm_migration::SchemaManager::new(&db);
            for migration in rustok_moderation::migrations::migrations() {
                migration.up(&manager).await.unwrap();
            }
            for table in [
                "moderation_reports",
                "moderation_cases",
                "moderation_decisions",
                "moderation_application_operations",
            ] {
                assert!(manager.has_table(table).await.unwrap(), "missing {table}");
            }
            assert!(!manager.has_table("customers").await.unwrap());
            assert!(!manager.has_table("orders").await.unwrap());
            assert_eq!(
                inventory.entries().iter().any(|entry| {
                    matches!(&entry.owner, crate::MigrationOwner::Module { slug } if slug == "digital_key")
                }),
                cfg!(feature = "digital-key-schema")
            );
            db.close().await.unwrap();
        }

        #[test]
        fn standard_journal_binding_rejects_other_optional_owners() {
            let expected = super::standard_binding();
            let different = expected
                .is_none()
                .then_some("m20250101_000000_bind_standard_scope_fixture_mismatch");
            assert!(super::check_standard_binding(false, None).is_ok());
            assert!(super::check_standard_binding(true, expected).is_ok());
            assert!(super::check_standard_binding(true, different).is_err());

            let inventory = Migrator::inventory().expect("valid Standard inventory");
            let bindings: Vec<_> = inventory
                .migrations()
                .iter()
                .filter(|name| name.starts_with(super::STANDARD_BINDING_PREFIX))
                .map(String::as_str)
                .collect();
            assert_eq!(bindings, expected.into_iter().collect::<Vec<_>>());
            if let Some(binding) = expected {
                assert_eq!(inventory.migrations()[0], binding);
                assert_eq!(
                    super::InstallationSchema::Standard.owner_steps()[0],
                    binding
                );
            }
            let has_workflow = inventory.entries().iter().any(|entry| {
                matches!(&entry.owner, crate::MigrationOwner::Module { slug } if slug == "workflow")
            });
            assert_eq!(has_workflow, cfg!(feature = "workflow-schema"));
            let has_navigation = inventory.entries().iter().any(|entry| {
                matches!(&entry.owner, crate::MigrationOwner::Module { slug } if slug == "navigation")
            });
            assert_eq!(has_navigation, cfg!(feature = "navigation-schema"));
            let has_product_relations = inventory.entries().iter().any(|entry| {
                matches!(&entry.owner, crate::MigrationOwner::Module { slug } if slug == "product_relations")
            });
            assert_eq!(
                has_product_relations,
                cfg!(feature = "product-relations-schema")
            );
            let has_payout = inventory.entries().iter().any(|entry| {
                matches!(&entry.owner, crate::MigrationOwner::Module { slug } if slug == "marketplace_payout")
            });
            assert_eq!(has_payout, cfg!(feature = "marketplace-payout-schema"));
            for (owner, enabled) in [
                ("ai", cfg!(feature = "ai-schema")),
                ("content", cfg!(feature = "content-schema")),
                ("customer", cfg!(feature = "customer-schema")),
                ("digital_key", cfg!(feature = "digital-key-schema")),
                ("region", cfg!(feature = "region-schema")),
                ("profiles", cfg!(feature = "profiles-schema")),
                ("social_graph", cfg!(feature = "social-graph-schema")),
                ("accounting", cfg!(feature = "accounting-schema")),
                ("media", cfg!(feature = "media-schema")),
                ("alloy", cfg!(feature = "alloy-schema")),
                ("taxonomy", cfg!(feature = "taxonomy-schema")),
                ("forms", cfg!(feature = "forms-schema")),
                ("forum", cfg!(feature = "forum-schema")),
                ("pricing", cfg!(feature = "catalog-schema")),
                ("product", cfg!(feature = "catalog-schema")),
                ("product_bundles", cfg!(feature = "catalog-schema")),
                ("cart", cfg!(feature = "checkout-schema")),
                ("commerce", cfg!(feature = "checkout-schema")),
                ("fulfillment", cfg!(feature = "checkout-schema")),
                ("inventory", cfg!(feature = "checkout-schema")),
                ("order", cfg!(feature = "checkout-schema")),
                ("payment", cfg!(feature = "checkout-schema")),
                ("moderation", cfg!(feature = "moderation-schema")),
                ("seo", cfg!(feature = "seo-schema")),
                (
                    "marketplace_seller",
                    cfg!(feature = "marketplace-seller-schema"),
                ),
                (
                    "marketplace_listing",
                    cfg!(feature = "marketplace-listing-schema"),
                ),
                (
                    "marketplace_allocation",
                    cfg!(feature = "marketplace-allocation-schema"),
                ),
                (
                    "marketplace_commission",
                    cfg!(feature = "marketplace-commission-schema"),
                ),
                (
                    "marketplace_balance",
                    cfg!(feature = "marketplace-balance-schema"),
                ),
            ] {
                let present = inventory.entries().iter().any(|entry| {
                    matches!(&entry.owner, crate::MigrationOwner::Module { slug } if slug == owner)
                });
                assert_eq!(present, enabled, "wrong schema membership for {owner}");
            }
            if let Some(binding) = expected {
                assert_eq!(binding.len(), super::STANDARD_BINDING_PREFIX.len() + 64);
            }
        }

        #[tokio::test]
        async fn mcp_journal_marker_cannot_be_reinterpreted_as_another_standard_plan() {
            use sea_orm_migration::prelude::ConnectionTrait;

            let db = sea_orm_migration::sea_orm::Database::connect("sqlite::memory:")
                .await
                .unwrap();
            db.execute_unprepared(
                "CREATE TABLE seaql_migrations(version TEXT PRIMARY KEY, applied_at BIGINT NOT NULL)",
            )
            .await
            .unwrap();
            assert_eq!(super::journal_schema(&db).await.unwrap(), None);
            let insert = |version| format!("INSERT INTO seaql_migrations VALUES ('{version}', 1)");
            let legacy = "m20250101_000001_create_tenants";
            let expected = super::standard_binding();
            let foreign = if expected.is_some() {
                legacy
            } else {
                "m20250101_000000_bind_standard_scope_fixture_mismatch"
            };
            db.execute_unprepared(&insert(foreign)).await.unwrap();
            assert!(super::journal_schema(&db).await.is_err());
            db.execute_unprepared("DELETE FROM seaql_migrations")
                .await
                .unwrap();
            db.execute_unprepared(&insert(expected.unwrap_or(legacy)))
                .await
                .unwrap();
            assert_eq!(
                super::journal_schema(&db).await.unwrap(),
                Some(super::InstallationSchema::Standard)
            );
            db.execute_unprepared(&insert("m20250101_000000_bind_standard_scope_unknown"))
                .await
                .unwrap();
            assert!(super::journal_schema(&db).await.is_err());
        }

        #[cfg(not(feature = "mcp-schema"))]
        #[test]
        fn migrator_without_mcp_does_not_register_mcp_schema() {
            let inventory = Migrator::inventory().expect("valid base migration inventory");
            assert!(inventory.entries().iter().all(|entry| {
                entry.owner
                    != crate::MigrationOwner::Module {
                        slug: "mcp".to_owned(),
                    }
                    && entry.migration != "m20260319_000001_create_mcp_management_tables"
                    && entry.migration != "m20260320_000001_create_mcp_scaffold_drafts"
            }));
        }

        #[cfg(feature = "mcp-schema")]
        #[test]
        fn migrator_retains_mcp_names_and_order_from_the_owner() {
            const MANAGEMENT: &str = "m20260319_000001_create_mcp_management_tables";
            const SCAFFOLD_DRAFTS: &str = "m20260320_000001_create_mcp_scaffold_drafts";

            let inventory = Migrator::inventory().expect("valid migration inventory");
            let position = |name| {
                inventory
                    .entries()
                    .iter()
                    .position(|entry| entry.migration == name)
                    .expect("published migration ID must be present")
            };
            let management_position = position(MANAGEMENT);
            let drafts_position = position(SCAFFOLD_DRAFTS);
            assert!(position("m20250101_000001_create_tenants") < management_position);
            assert!(position("m20250101_000002_create_users") < management_position);
            assert!(management_position < drafts_position);

            let owner = crate::MigrationOwner::Module {
                slug: "mcp".to_owned(),
            };
            assert_eq!(inventory.entries()[management_position].owner, owner);
            assert_eq!(inventory.entries()[drafts_position].owner, owner);
        }

        #[test]
        fn migrator_includes_rbac_artifact_permission_catalog_migration() {
            let names = Migrator::migrations()
                .into_iter()
                .map(|migration| migration.name().to_string())
                .collect::<Vec<_>>();
            assert!(
                names
                    .iter()
                    .any(|name| name == "m20260716_000001_artifact_permission_catalog"),
                "RBAC-owned artifact permission catalog migration must run through the platform migrator"
            );
        }

        #[cfg(feature = "catalog-schema")]
        #[test]
        fn migrator_orders_taxonomy_before_product_tags() {
            let names: Vec<String> = Migrator::migrations()
                .into_iter()
                .map(|migration| migration.name().to_string())
                .collect();

            let taxonomy = names
                .iter()
                .position(|name| name == "m20260329_000001_create_taxonomy_tables")
                .expect("taxonomy migration must be present");
            let product_tags = names
                .iter()
                .position(|name| name == "m20260329_000001_create_product_tags")
                .expect("product tags migration must be present");

            assert!(
                taxonomy < product_tags,
                "taxonomy_terms must exist before product_tags adds its FK"
            );
        }

        #[test]
        fn collected_descriptors_reference_existing_migrations() {
            let names = Migrator::migrations()
                .into_iter()
                .map(|migration| migration.name().to_string())
                .collect::<std::collections::BTreeSet<_>>();

            for descriptor in super::collect_migration_descriptors() {
                assert!(
                    names.contains(&descriptor.migration),
                    "descriptor migration '{}' must exist in migrator list",
                    descriptor.migration
                );
                for dependency in descriptor.after {
                    assert!(
                        names.contains(&dependency),
                        "descriptor dependency '{}' must exist in migrator list",
                        dependency
                    );
                }
            }
        }

        #[test]
        fn collected_descriptors_have_unique_migration_keys() {
            let mut seen = std::collections::BTreeSet::new();
            for descriptor in super::collect_migration_descriptors() {
                assert!(
                    seen.insert(descriptor.migration.clone()),
                    "duplicate collected descriptor key '{}'",
                    descriptor.migration
                );
            }
        }

        #[test]
        fn collected_descriptors_include_module_cross_boundaries() {
            let descriptors = super::collect_migration_descriptors();

            for (migration, dependency) in [
                (
                    "m20260325_000004_create_channel_oauth_apps",
                    "m20260308_000001_create_oauth_apps",
                ),
                #[cfg(feature = "catalog-schema")]
                (
                    "m20250130_000015_create_commerce_prices",
                    "m20250130_000014_create_commerce_variants",
                ),
                #[cfg(feature = "checkout-schema")]
                (
                    "m20250130_000016_create_commerce_inventory",
                    "m20250130_000014_create_commerce_variants",
                ),
                #[cfg(feature = "checkout-schema")]
                (
                    "m20250130_000017_create_commerce_collections",
                    "m20250130_000012_create_commerce_products",
                ),
                #[cfg(feature = "checkout-schema")]
                (
                    "m20250130_000018_create_commerce_categories",
                    "m20250130_000012_create_commerce_products",
                ),
                #[cfg(feature = "blog-schema")]
                (
                    "m20261029_000001_create_blog_schema",
                    "m20260329_000001_create_taxonomy_tables",
                ),
                #[cfg(feature = "forum-schema")]
                (
                    "m20260329_000005_create_forum_topic_tags",
                    "m20260329_000001_create_taxonomy_tables",
                ),
            ] {
                assert!(
                    descriptors
                        .iter()
                        .any(|descriptor| descriptor.migration == migration
                            && descriptor.after.iter().any(|after| after == dependency)),
                    "descriptor {migration} -> {dependency} must be collected by server migrator"
                );
            }
        }

        #[test]
        fn migrator_includes_search_storage_migrations() {
            let names: Vec<String> = Migrator::migrations()
                .into_iter()
                .map(|migration| migration.name().to_string())
                .collect();

            assert!(
                names.contains(&"m20260324_000001_create_search_settings".to_string()),
                "server migrator must include search settings migration"
            );
            assert!(
                names.contains(&"m20260324_000002_create_search_documents".to_string()),
                "server migrator must include search documents migration"
            );
            assert!(
                names.contains(&"m20260325_000006_add_search_typo_tolerance_indexes".to_string()),
                "server migrator must include search typo-tolerance indexes migration"
            );
        }
        #[test]
        fn migrator_includes_single_running_installer_job_constraint() {
            let names = Migrator::migrations()
                .into_iter()
                .map(|migration| migration.name().to_string())
                .collect::<Vec<_>>();
            assert!(names.iter().any(|name| {
                name == "m20261028_000001_enforce_single_running_install_http_job"
            }));
        }

        #[test]
        fn migrator_includes_durable_http_installer_jobs() {
            let names = Migrator::migrations()
                .into_iter()
                .map(|migration| migration.name().to_string())
                .collect::<Vec<_>>();
            assert!(
                names
                    .iter()
                    .any(|name| name == "m20260928_000001_create_install_http_jobs"),
                "server migrator must include durable HTTP installer job storage"
            );
        }

        #[test]
        fn migrator_includes_iggy_connector_settings() {
            let names: Vec<String> = Migrator::migrations()
                .into_iter()
                .map(|migration| migration.name().to_string())
                .collect();

            assert!(
                names.contains(&"m20260723_000002_create_iggy_connector_settings".to_string()),
                "server migrator must include the module-owned Iggy connector settings migration"
            );
        }

        #[test]
        fn migrator_includes_content_module_migrations() {
            let names: Vec<String> = Migrator::migrations()
                .into_iter()
                .map(|migration| migration.name().to_string())
                .collect();

            for migration in [
                "m20250130_000005_create_nodes",
                "m20250130_000008_create_meta",
                "m20250201_000001_alter_status_to_enums",
            ] {
                assert_eq!(
                    names.iter().any(|name| name == migration),
                    cfg!(feature = "content-schema"),
                    "unexpected scope for {migration}"
                );
            }

            assert_eq!(
                names
                    .iter()
                    .any(|name| name == "m20261029_000001_create_blog_schema"),
                cfg!(feature = "blog-schema"),
                "Blog tables must match the selected schema scope"
            );
            assert_eq!(
                names
                    .iter()
                    .any(|name| name == "m20260328_000001_create_pages_tables"),
                cfg!(feature = "pages-schema"),
                "Pages tables must match the selected schema scope"
            );
            assert_eq!(
                names
                    .iter()
                    .any(|name| name == "m20260328_000001_create_comments_tables"),
                cfg!(feature = "comments-schema"),
                "Comments tables must match the selected schema scope"
            );
        }

        #[test]
        fn migrator_includes_foundation_locale_and_flex_multilingual_migrations() {
            let names: Vec<String> = Migrator::migrations()
                .into_iter()
                .map(|migration| migration.name().to_string())
                .collect();

            assert!(
                names.contains(&"m20260317_000001_create_flex_standalone_tables".to_string()),
                "server migrator must include flex standalone tables migration"
            );
            assert_eq!(
                names
                    .iter()
                    .any(|name| name == "m20260316_000004_create_topic_field_definitions"),
                cfg!(feature = "forum-schema"),
                "Topic field definitions must match the selected schema scope"
            );
            assert!(
                names.contains(&"m20260405_000001_expand_locale_storage_columns".to_string()),
                "server migrator must include locale storage widening migration"
            );
            assert!(
                names.contains(&"m20260405_000002_split_flex_schema_localized_fields".to_string()),
                "server migrator must include flex schema translation split migration"
            );
            assert!(
                names.contains(
                    &"m20260405_000003_add_is_localized_to_server_field_definitions".to_string()
                ),
                "server migrator must include attached-mode field definition localization semantics migration"
            );
            assert!(
                names.contains(
                    &"m20260405_000004_create_flex_attached_localized_values".to_string()
                ),
                "server migrator must include attached localized value storage migration"
            );
            assert!(
                names.contains(
                    &"m20260410_000001_cleanup_flex_attached_legacy_inline_metadata".to_string()
                ),
                "server migrator must include attached legacy metadata cleanup migration"
            );
        }

        #[test]
        fn migration_dependency_sort_rejects_missing_dependency() {
            let mut migrations = Migrator::migrations();
            let error = super::sort_migrations_by_dependencies(
                &mut migrations,
                &[MigrationDescriptor::new(
                    "m20260308_000001_create_oauth_apps",
                    vec!["m20990101_000001_missing"],
                )],
            )
            .expect_err("missing dependency must be rejected");

            assert!(
                error.to_string().contains("depends on missing migration"),
                "unexpected error: {error}"
            );
        }

        #[test]
        fn migration_dependency_sort_rejects_cycles() {
            let mut migrations = Migrator::migrations();
            let error = super::sort_migrations_by_dependencies(
                &mut migrations,
                &[
                    MigrationDescriptor::new(
                        "m20260308_000001_create_oauth_apps",
                        vec!["m20250101_000001_create_tenants"],
                    ),
                    MigrationDescriptor::new(
                        "m20250101_000001_create_tenants",
                        vec!["m20260308_000001_create_oauth_apps"],
                    ),
                ],
            )
            .expect_err("cycle must be rejected");

            assert!(
                error
                    .to_string()
                    .contains("cycle or unsatisfied dependency"),
                "unexpected error: {error}"
            );
        }

        #[tokio::test]
        #[ignore = "diagnostic helper for pinpointing the first SQLite-incompatible migration"]
        #[allow(clippy::print_stdout)]
        async fn sqlite_migrations_apply_incrementally() {
            let db = setup_test_db().await;

            loop {
                let pending = Migrator::get_pending_migrations(&db)
                    .await
                    .expect("pending migrations should load");
                if pending.is_empty() {
                    break;
                }

                let next = pending[0].name().to_string();
                println!("applying {next}");
                if let Err(error) = Migrator::up(&db, Some(1)).await {
                    panic!("sqlite incremental migrator failed at {next}: {error:?}");
                }
            }
        }
    }
}

#[cfg(feature = "composition-base")]
pub use composition::*;
