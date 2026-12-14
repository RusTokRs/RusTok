//! Owner-side bridge. HTTP and embedded integrations use the same store and receipt guards.

use super::{
    Access, AuthContext, AuthPrincipalContext, BTreeMap, BTreeSet, DigitalKeyError, DisclosedKey,
    HostRuntimeContext, HttpError, HttpState, Invoice, Permission, Receipt, ReceiptStatus,
    TenantContext, Uuid, deny, error, http_state, label,
};
use crate::dto::InvoiceLine;

#[derive(Debug, thiserror::Error)]
pub enum SupplierError {
    #[error("digital key supplier access denied")]
    Forbidden,
    #[error(transparent)]
    Owner(#[from] DigitalKeyError),
}

impl SupplierError {
    pub(super) fn into_http(self) -> HttpError {
        match self {
            Self::Forbidden => deny(),
            Self::Owner(failure) => error(failure),
        }
    }
}

pub struct SupplierOrder<'a> {
    pub invoice_id: &'a str,
    pub line_id: &'a str,
    pub pool: &'a str,
    pub quantity: u32,
    pub paid_at: Option<i64>,
}

pub struct SupplierReceipt {
    pub id: Uuid,
    pub issued: bool,
}

// No Debug or Serialize: only the authorized supplier transport exposes the value.
pub struct SupplierKey {
    pub line_id: String,
    pub product_key: String,
}

/// In-process owner boundary. The host supplies a freshly authenticated OAuth
/// context; the owner rechecks tenant, permission, scope and store on each operation.
#[derive(Clone)]
pub struct SupplierBridge(HttpState);

impl SupplierBridge {
    pub fn from_host(runtime: &HostRuntimeContext) -> Result<Self, DigitalKeyError> {
        Ok(Self(http_state(runtime)?))
    }

    pub async fn availability(
        &self,
        tenant: &TenantContext,
        auth: &AuthContext,
        principal: AuthPrincipalContext,
        pool: &str,
    ) -> Result<i64, SupplierError> {
        let (actor, _) = self
            .0
            .authorize(
                tenant,
                auth,
                principal,
                Access::Bridge(Permission::DIGITAL_KEYS_READ),
            )
            .await?;
        self.0
            .availability_bridge(tenant.id, actor, Some(BTreeSet::from([pool.to_owned()])))
            .await?
            .remove(pool)
            .ok_or_else(|| DigitalKeyError::Storage.into())
    }

    pub async fn lookup(
        &self,
        tenant: &TenantContext,
        auth: &AuthContext,
        principal: AuthPrincipalContext,
        invoice_id: &str,
    ) -> Result<SupplierReceipt, SupplierError> {
        let (actor, _) = self
            .0
            .authorize(
                tenant,
                auth,
                principal,
                Access::Bridge(Permission::DIGITAL_KEYS_RESOLVE),
            )
            .await?;
        let receipt = self.0.lookup_bridge(tenant.id, actor, invoice_id).await?;
        Ok(SupplierReceipt {
            id: receipt.id,
            issued: receipt.issued,
        })
    }

    pub async fn submit(
        &self,
        tenant: &TenantContext,
        auth: &AuthContext,
        principal: AuthPrincipalContext,
        store_id: &str,
        order: SupplierOrder<'_>,
    ) -> Result<Uuid, SupplierError> {
        let (actor, _) = self
            .0
            .authorize(
                tenant,
                auth,
                principal,
                Access::Bridge(Permission::DIGITAL_KEYS_CREATE),
            )
            .await?;
        let quantity = i32::try_from(order.quantity)
            .map_err(|_| DigitalKeyError::Invalid("invalid invoice line"))?;
        let invoice = Invoice {
            invoice_id: order.invoice_id.to_owned(),
            invoice_number: order.invoice_id.to_owned(),
            order_id: order.invoice_id.to_owned(),
            store_id: store_id.to_owned(),
            paid_at: order.paid_at,
            lines: vec![InvoiceLine {
                line_id: order.line_id.to_owned(),
                pool: order.pool.to_owned(),
                quantity,
            }],
        };
        Ok(self.0.submit_bridge(tenant.id, actor, invoice).await?.id)
    }

    pub async fn disclose(
        &self,
        tenant: &TenantContext,
        auth: &AuthContext,
        principal: AuthPrincipalContext,
        id: Uuid,
    ) -> Result<Vec<SupplierKey>, SupplierError> {
        let (actor, _) = self
            .0
            .authorize(
                tenant,
                auth,
                principal,
                Access::Bridge(Permission::DIGITAL_KEYS_RESOLVE),
            )
            .await?;
        let keys = self.0.delivery_bridge(tenant.id, actor, id).await?;
        Ok(keys
            .into_iter()
            .map(|key| SupplierKey {
                line_id: key.line_id,
                product_key: key.product_key,
            })
            .collect())
    }

    /// Keep lookup/replay tied to the exact store configured for this OAuth client.
    pub fn validate_store(&self, client: Uuid, store_id: &str) -> Result<(), SupplierError> {
        self.0
            .stores
            .get(&client)
            .filter(|binding| binding.store_id == store_id)
            .map(|_| ())
            .ok_or(SupplierError::Forbidden)
    }
}

impl HttpState {
    pub(super) async fn submit_bridge(
        &self,
        tenant: Uuid,
        actor: Uuid,
        invoice: Invoice,
    ) -> Result<Receipt, SupplierError> {
        let binding = self.stores.get(&actor).ok_or(SupplierError::Forbidden)?;
        if binding.store_id != invoice.store_id
            || invoice
                .lines
                .iter()
                .any(|line| !binding.pools.contains(&line.pool))
        {
            return Err(SupplierError::Forbidden);
        }
        Ok(self
            .vault
            .submit(tenant, actor, invoice, binding.sales_channel.as_deref())
            .await?)
    }

    pub(super) async fn availability_bridge(
        &self,
        tenant: Uuid,
        actor: Uuid,
        pools: Option<BTreeSet<String>>,
    ) -> Result<BTreeMap<String, i64>, SupplierError> {
        let binding = self.stores.get(&actor).ok_or(SupplierError::Forbidden)?;
        let pools = match pools {
            Some(pools) if !pools.is_empty() && pools.is_subset(&binding.pools) => pools,
            Some(_) => return Err(SupplierError::Forbidden),
            None => binding.pools.clone(),
        };
        Ok(self.vault.availability(tenant, pools).await?)
    }

    pub(super) async fn lookup_bridge(
        &self,
        tenant: Uuid,
        actor: Uuid,
        invoice_id: &str,
    ) -> Result<ReceiptStatus, SupplierError> {
        if !label(invoice_id) {
            return Err(DigitalKeyError::Invalid("invalid invoice lookup").into());
        }
        let binding = self.stores.get(&actor).ok_or(SupplierError::Forbidden)?;
        let receipt = self
            .vault
            .receipt_for_external_invoice(tenant, actor, invoice_id)
            .await?;
        self.vault
            .validate_delivery_scope(tenant, actor, receipt.id, &binding.store_id, &binding.pools)
            .await?;
        Ok(receipt)
    }

    pub(super) async fn delivery_bridge(
        &self,
        tenant: Uuid,
        actor: Uuid,
        id: Uuid,
    ) -> Result<Vec<DisclosedKey>, SupplierError> {
        let binding = self.stores.get(&actor).ok_or(SupplierError::Forbidden)?;
        self.vault
            .validate_delivery_scope(tenant, actor, id, &binding.store_id, &binding.pools)
            .await?;
        Ok(self
            .vault
            .prepare_delivery(tenant, actor, id, binding.issue_on_delivery)
            .await?)
    }
}
