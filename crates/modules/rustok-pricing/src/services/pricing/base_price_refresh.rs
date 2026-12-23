//! Private Pricing storage operations for the trusted embedded Index reconciler.

use std::collections::{BTreeMap, BTreeSet};

use rustok_api::{PortActorKind, PortCallPolicy, PortContext, PortError};
use rustok_commerce_foundation::CommerceError;
use rustok_pricing_ports::{MAX_STOREFRONT_CARD_PRICE_PRODUCTS, STOREFRONT_CARD_PRICE_READ_CLAIM};
use rustok_product_ports::{
    PRODUCT_VARIANT_REPLAY_READ_CLAIM, ProductVariantReplayPort, ProductVariantReplayScan,
    ProductVariantReplayState,
};
use sea_orm::{ConnectionTrait, DatabaseBackend, DbErr, Statement, TransactionTrait};
use uuid::Uuid;

use super::{BasePriceSweepLease, PricingService, StorefrontVariantBasePriceSnapshot};

use crate::ports::{parse_port_tenant_id, pricing_error_to_port_error, read_with_deadline};

const DISCOVER: &str = "discover_pending_base_price_refreshes";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingBasePriceRefresh {
    pub variant_id: Uuid,
    /// A retained Product tombstone has no live parent. This is a discovery
    /// hint, not authority to apply or acknowledge a Pricing delete.
    pub product_id: Option<Uuid>,
    pub base_price_revision: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingBasePriceRefreshPage {
    pub items: Vec<PendingBasePriceRefresh>,
    /// Continuation of the Product owner scan, including pages without
    /// matching price work. This is not a change-stream checkpoint.
    pub next_after_variant_id: Option<Uuid>,
}

#[derive(Debug)]
pub struct BasePriceRefreshConfiguration {
    configuration_id: Uuid,
    index_storage_id: Uuid,
}

impl BasePriceRefreshConfiguration {
    pub fn configuration_id(&self) -> Uuid {
        self.configuration_id
    }

    pub fn index_storage_id(&self) -> Uuid {
        self.index_storage_id
    }
}

/// Tenant-bound proof for exact retired Price revisions; only Pricing can
/// construct it after reloading Product and checking its own base rows.
pub struct DeletedBasePriceProof {
    pub(super) tenant_id: Uuid,
    pub(super) revisions: BTreeMap<Uuid, i64>,
}

fn authorize_discovery(context: &PortContext, operation: &'static str) -> Result<Uuid, PortError> {
    context.require_policy(PortCallPolicy::read())?;
    let tenant_id = parse_port_tenant_id(context, operation)?;
    if context.actor.kind != PortActorKind::Service
        || ![
            STOREFRONT_CARD_PRICE_READ_CLAIM,
            PRODUCT_VARIANT_REPLAY_READ_CLAIM,
        ]
        .into_iter()
        .all(|required| context.claims.iter().any(|claim| claim == required))
    {
        return Err(PortError::forbidden(
            "pricing.base_price_discovery_forbidden",
            "base-price refresh requires delegated Pricing and Product reads",
        ));
    }
    Ok(tenant_id)
}

fn configuration_scope(
    snapshots: &[StorefrontVariantBasePriceSnapshot],
) -> Result<(Uuid, serde_json::Value), DbErr> {
    let tenant_id = snapshots
        .first()
        .ok_or_else(|| DbErr::Custom("Pricing refresh requires at least one price scope".into()))?
        .tenant_id();
    let scopes: BTreeSet<_> = snapshots
        .iter()
        .map(|s| (s.channel_id(), s.channel_slug(), s.currency_code()))
        .collect();
    if snapshots.len() != scopes.len()
        || scopes.len() > 8
        || snapshots.iter().any(|s| s.tenant_id() != tenant_id)
    {
        return Err(DbErr::Custom(
            "Pricing refresh scopes are inconsistent".into(),
        ));
    }
    Ok((tenant_id, serde_json::json!(scopes)))
}

impl PricingService {
    /// Discover one page of price work for the selected Product owner and
    /// delegated tenant. Start again at the beginning on a later sweep to
    /// pick up newly pending SKUs behind the previous cursor.
    pub async fn discover_pending_base_price_refreshes(
        &self,
        product: &dyn ProductVariantReplayPort,
        context: PortContext,
        request: ProductVariantReplayScan,
    ) -> Result<PendingBasePriceRefreshPage, PortError> {
        let tenant_id = authorize_discovery(&context, DISCOVER)?;
        if !(1..=MAX_STOREFRONT_CARD_PRICE_PRODUCTS).contains(&request.limit)
            || request.after_variant_id.is_some_and(|id| id.is_nil())
        {
            return Err(PortError::validation(
                "pricing.base_price_discovery_page_invalid",
                "provide a bounded Variant scan and a non-nil continuation",
            ));
        }
        if self.db.get_database_backend() != DatabaseBackend::Postgres {
            return Err(PortError::unavailable(
                "pricing.base_price_discovery_backend_unsupported",
                "base-price discovery requires PostgreSQL",
            ));
        }
        let map_db_error =
            |error| pricing_error_to_port_error(&context, DISCOVER, CommerceError::Database(error));
        read_with_deadline(&context, async {
            let configured = self
                .db
                .query_one_raw(Statement::from_sql_and_values(
                    DatabaseBackend::Postgres,
                    "SELECT 1 FROM pricing_base_price_refresh_config WHERE tenant_id = $1",
                    [tenant_id.into()],
                ))
                .await
                .map_err(map_db_error)?;
            if configured.is_none() {
                return Err(PortError::unavailable(
                    "pricing.base_price_discovery_unconfigured",
                    "base-price refresh is not configured for the selected tenant",
                ));
            }
            let page = product
                .scan_variant_replay(context.clone(), request.clone())
                .await?;
            let invalid_page = || {
                PortError::invariant_violation(
                    "pricing.base_price_discovery_owner_page_invalid",
                    "the selected Product owner returned an invalid Variant scan page",
                )
            };
            if page.entries.len() > request.limit
                || page.next_after_variant_id.is_some_and(|next| {
                    page.entries.len() != request.limit
                        || page.entries.last().map(|entry| entry.variant_id) != Some(next)
                })
            {
                return Err(invalid_page());
            }
            let mut previous = request.after_variant_id;
            let mut candidates = Vec::with_capacity(page.entries.len());
            for row in page.entries {
                if row.tenant_id != tenant_id
                    || row.variant_id.is_nil()
                    || row.source_version == 0
                    || previous.is_some_and(|id| row.variant_id <= id)
                {
                    return Err(invalid_page());
                }
                previous = Some(row.variant_id);
                let product_id = match row.state {
                    ProductVariantReplayState::Live(fields) if !fields.product_id.is_nil() => {
                        Some(fields.product_id)
                    }
                    ProductVariantReplayState::Deleted => None,
                    _ => return Err(invalid_page()),
                };
                candidates.push((row.variant_id, product_id));
            }

            let ids = candidates.iter().map(|(id, _)| *id).collect();
            let pending = self
                .pending_base_price_revisions(ids)
                .await
                .map_err(map_db_error)?;
            Ok(PendingBasePriceRefreshPage {
                items: candidates
                    .into_iter()
                    .filter_map(|(variant_id, product_id)| {
                        pending.get(&variant_id).map(|&base_price_revision| {
                            PendingBasePriceRefresh {
                                variant_id,
                                product_id,
                                base_price_revision,
                            }
                        })
                    })
                    .collect(),
                next_after_variant_id: page.next_after_variant_id,
            })
        })
        .await
    }

    /// Recheck a discovery hint before allowing Index to delete a Price key.
    /// Missing or live Product identities and still-present base rows stay
    /// pending. A changed Pricing revision must be rediscovered.
    pub async fn prove_deleted_base_price_refreshes(
        &self,
        product: &dyn ProductVariantReplayPort,
        context: PortContext,
        expected: &BTreeMap<Uuid, i64>,
    ) -> Result<DeletedBasePriceProof, PortError> {
        const OPERATION: &str = "prove_deleted_base_price_refreshes";
        let tenant_id = authorize_discovery(&context, OPERATION)?;
        if !(1..=MAX_STOREFRONT_CARD_PRICE_PRODUCTS).contains(&expected.len())
            || expected
                .iter()
                .any(|(id, revision)| id.is_nil() || *revision <= 0)
        {
            return Err(PortError::validation(
                "pricing.base_price_deletion_batch_invalid",
                "provide a bounded batch of Variant IDs and positive Pricing revisions",
            ));
        }
        if self.db.get_database_backend() != DatabaseBackend::Postgres {
            return Err(PortError::unavailable(
                "pricing.base_price_deletion_backend_unsupported",
                "versioned base-price deletion requires PostgreSQL",
            ));
        }
        read_with_deadline(&context, async {
            let rows = product.load_variant_replay(context.clone(), expected.keys().copied().collect()).await?;
            let mut seen = BTreeSet::new();
            let mut deleted = Vec::new();
            for row in rows {
                if row.tenant_id != tenant_id || row.source_version == 0
                    || !expected.contains_key(&row.variant_id) || !seen.insert(row.variant_id)
                {
                    return Err(PortError::invariant_violation(
                        "pricing.base_price_deletion_owner_result_invalid",
                        "the selected Product owner returned inconsistent Variant deletion identities",
                    ));
                }
                if matches!(row.state, ProductVariantReplayState::Deleted) {
                    deleted.push(row.variant_id);
                }
            }
            let mut revisions = BTreeMap::new();
            if !deleted.is_empty() {
                let map_db_error = |error| {
                    pricing_error_to_port_error(&context, OPERATION, CommerceError::Database(error))
                };
                let rows = self.db.query_all_raw(Statement::from_sql_and_values(
                    DatabaseBackend::Postgres,
                    "SELECT r.variant_id, r.revision FROM pricing_base_price_revisions r
                     WHERE r.variant_id = ANY($1::uuid[]) AND r.refreshed_revision < r.revision
                       AND NOT EXISTS (
                           SELECT 1 FROM prices p WHERE p.variant_id = r.variant_id
                             AND p.price_list_id IS NULL AND p.region_id IS NULL
                             AND p.min_quantity IS NULL AND p.max_quantity IS NULL
                       )",
                    [deleted.into()],
                )).await.map_err(map_db_error)?;
                for row in rows {
                    let id = row.try_get("", "variant_id").map_err(map_db_error)?;
                    let revision = row.try_get("", "revision").map_err(map_db_error)?;
                    if expected.get(&id) == Some(&revision) {
                        revisions.insert(id, revision);
                    }
                }
            }
            Ok(DeletedBasePriceProof { tenant_id, revisions })
        }).await
    }

    /// Require the complete, preprovisioned scope set. A refresh never installs
    /// or changes the configuration implicitly.
    pub async fn require_base_price_refresh_configuration(
        &self,
        snapshots: &[StorefrontVariantBasePriceSnapshot],
    ) -> Result<BasePriceRefreshConfiguration, DbErr> {
        let (tenant_id, scopes) = configuration_scope(snapshots)?;
        let row = self
            .db
            .query_one_raw(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "SELECT configuration_id, index_storage_id FROM pricing_base_price_refresh_config
             WHERE tenant_id = $1 AND scopes = $2 AND index_storage_id IS NOT NULL",
                [tenant_id.into(), scopes.into()],
            ))
            .await?
            .ok_or_else(|| {
                DbErr::Custom(
                    "Pricing refresh scopes do not match a configuration bound to Index storage"
                        .into(),
                )
            })?;
        Ok(BasePriceRefreshConfiguration {
            configuration_id: row.try_get("", "configuration_id")?,
            index_storage_id: row.try_get("", "index_storage_id")?,
        })
    }

    /// Intersect pending work with one owner-admitted snapshot. A newer SKU
    /// revision stays pending for a fresh batch; it cannot borrow this snapshot.
    pub async fn pending_storefront_base_price_refreshes(
        &self,
        snapshot: &StorefrontVariantBasePriceSnapshot,
    ) -> Result<BTreeSet<Uuid>, DbErr> {
        let expected: BTreeMap<_, _> = snapshot.revisions().collect();
        let pending = self
            .pending_base_price_revisions(expected.keys().copied().collect())
            .await?;
        Ok(pending
            .into_iter()
            .filter_map(|(id, revision)| (expected.get(&id) == Some(&revision)).then_some(id))
            .collect())
    }

    async fn pending_base_price_revisions(
        &self,
        ids: Vec<Uuid>,
    ) -> Result<BTreeMap<Uuid, i64>, DbErr> {
        if ids.is_empty() {
            return Ok(BTreeMap::new());
        }
        self.db
            .query_all_raw(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "SELECT variant_id, revision FROM pricing_base_price_revisions
                 WHERE refreshed_revision < revision AND variant_id = ANY($1::uuid[])",
                [ids.into()],
            ))
            .await?
            .into_iter()
            .map(|row| Ok((row.try_get("", "variant_id")?, row.try_get("", "revision")?)))
            .collect()
    }

    /// Call only from the trusted embedded reconciler, after every configured
    /// scope has durably applied these exact versions. The snapshot bounds the
    /// eligible IDs and gives the comparison values. A racing write wins.
    pub async fn complete_storefront_base_price_refreshes(
        &self,
        snapshots: &[StorefrontVariantBasePriceSnapshot],
        configuration: &BasePriceRefreshConfiguration,
        pending: &BTreeSet<Uuid>,
        lease: Option<&BasePriceSweepLease>,
    ) -> Result<usize, DbErr> {
        let (tenant_id, scopes) = configuration_scope(snapshots)?;
        let (ids, revisions): (Vec<_>, Vec<_>) = snapshots[0]
            .revisions()
            .filter(|(id, _)| pending.contains(id))
            .unzip();
        if ids.is_empty() {
            return Ok(0);
        }
        if lease.is_some_and(|lease| {
            lease.tenant_id != tenant_id || lease.configuration_id != configuration.configuration_id
        }) {
            return Err(DbErr::Custom(
                "Pricing sweep lease is not bound to this configuration".into(),
            ));
        }
        let lease_id = lease.map(|lease| lease.lease_id);
        let tx = self.db.begin().await?;
        let binding = tx
            .query_one_raw(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "SELECT 1 FROM pricing_base_price_refresh_config
             WHERE tenant_id = $1 AND configuration_id = $2 AND scopes = $3 AND index_storage_id = $4
               AND ($5::uuid IS NULL OR (
                   sweep_lease_id = $5 AND sweep_due_at IS NOT NULL AND sweep_lease_until > clock_timestamp()
               ))
             FOR SHARE",
                [tenant_id.into(), configuration.configuration_id.into(), scopes.into(), configuration.index_storage_id.into(), lease_id.into()],
            ))
            .await?;
        if binding.is_none() {
            tx.rollback().await?;
            return Err(DbErr::Custom(
                "Pricing refresh configuration changed before completion".into(),
            ));
        }
        let rows = tx
            .query_all_raw(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "SELECT pricing_complete_base_price_refresh(variant_id, revision) AS applied
                 FROM unnest($1::uuid[], $2::bigint[]) AS work(variant_id, revision)
                 ORDER BY variant_id",
                [ids.into(), revisions.into()],
            ))
            .await?;
        let mut completed = 0;
        for row in rows {
            completed += usize::from(row.try_get::<bool>("", "applied")?);
        }
        tx.commit().await?;
        Ok(completed)
    }
}
