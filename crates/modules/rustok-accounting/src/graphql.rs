use std::time::Duration;

use async_graphql::{Context, FieldError, Object, Result, SimpleObject};
use rustok_accounting_ports::{AccountingAnnotationScope, SharedAccountingDocumentAnnotationsPort};
use rustok_api::{
    AuthContext, Permission, PortActor, PortContext, PortErrorKind, TenantContext,
    context::AuthPrincipalContext,
    graphql::{
        GraphQLError, GraphqlRuntimeInputs, require_module_enabled, require_modules_enabled,
    },
    has_effective_permission,
};
use sea_orm::{DatabaseConnection, DatabaseTransaction, TransactionTrait};
use uuid::Uuid;

use crate::{AccountingJournalService, JournalListQuery, JournalSummary};

#[derive(Default)]
pub struct AccountingQuery;

#[derive(SimpleObject)]
pub struct AccountingJournalPage {
    entries: Vec<AccountingJournalDocument>,
    next_before_id: Option<Uuid>,
}

#[derive(SimpleObject)]
struct AccountingStockJournalLinks {
    receives: Vec<AccountingStockSourceLinks>,
    issues: Vec<AccountingStockSourceLinks>,
}

#[derive(SimpleObject)]
struct AccountingStockSourceLinks {
    document_id: Uuid,
    entries: Vec<AccountingStockJournalLink>,
    incomplete: bool,
}

#[derive(SimpleObject)]
struct AccountingStockJournalLink {
    id: Uuid,
    transaction_number: String,
    is_storno: bool,
}

impl From<(Uuid, crate::services::stock_links::StockJournalLinks)> for AccountingStockSourceLinks {
    fn from((document_id, links): (Uuid, crate::services::stock_links::StockJournalLinks)) -> Self {
        Self {
            document_id,
            entries: links
                .entries
                .into_iter()
                .map(|entry| AccountingStockJournalLink {
                    id: entry.id,
                    transaction_number: entry.transaction_number,
                    is_storno: entry.is_storno,
                })
                .collect(),
            incomplete: links.incomplete,
        }
    }
}

#[derive(SimpleObject)]
pub struct AccountingJournalDocument {
    id: Uuid,
    transaction_number: String,
    document_type: String,
    document_id: Option<Uuid>,
    posted_at: String,
    initiated_by_user_id: Option<Uuid>,
    is_storno: bool,
}

impl From<JournalSummary> for AccountingJournalDocument {
    fn from(entry: JournalSummary) -> Self {
        Self {
            id: entry.id,
            transaction_number: entry.transaction_number,
            document_type: entry.document_type,
            document_id: entry.document_id,
            posted_at: entry.posted_at.to_rfc3339(),
            initiated_by_user_id: entry.initiated_by_user_id,
            is_storno: entry.is_storno,
        }
    }
}

#[Object]
impl AccountingQuery {
    /// Find posted documents available to the current Accounting operator.
    async fn accounting_journal(
        &self,
        ctx: &Context<'_>,
        document_type: Option<String>,
        document_id: Option<Uuid>,
        transaction_number: Option<String>,
        before_id: Option<Uuid>,
        limit: Option<u32>,
    ) -> Result<AccountingJournalPage> {
        let (auth, tenant) = require_accounting_reader(ctx)?;
        require_module_enabled(ctx, "accounting").await?;
        let context = PortContext::new(
            tenant.id.to_string(),
            PortActor::user(auth.user_id.to_string()),
            &tenant.default_locale,
            Uuid::new_v4().to_string(),
        )
        .with_deadline(Duration::from_secs(5));
        let page = AccountingJournalService::new(ctx.data::<DatabaseConnection>()?.clone())
            .list_transactions(
                context,
                JournalListQuery {
                    document_type,
                    document_id,
                    transaction_number,
                    before_id,
                    limit,
                },
            )
            .await
            .map_err(|error| {
                if error.kind == PortErrorKind::Validation {
                    FieldError::bad_user_input(&error.message)
                } else {
                    FieldError::internal_error("Accounting journal is unavailable")
                }
            })?;
        Ok(AccountingJournalPage {
            entries: page.entries.into_iter().map(Into::into).collect(),
            next_before_id: page.next_before_id,
        })
    }

    /// Read compact Accounting links for the currently visible stock page.
    async fn accounting_digital_key_links(
        &self,
        ctx: &Context<'_>,
        receive_ids: Vec<Uuid>,
        issue_ids: Vec<Uuid>,
    ) -> Result<AccountingStockJournalLinks> {
        let (auth, tenant) = require_accounting_reader(ctx)?;
        if !has_effective_permission(&auth.permissions, &Permission::DIGITAL_KEYS_READ) {
            return Err(FieldError::permission_denied(
                "Digital Keys read access required",
            ));
        }
        require_modules_enabled(ctx, &["accounting", "digital_key"]).await?;
        let context = PortContext::new(
            tenant.id.to_string(),
            PortActor::user(auth.user_id.to_string()),
            &tenant.default_locale,
            Uuid::new_v4().to_string(),
        )
        .with_deadline(Duration::from_secs(5));
        let links = AccountingJournalService::new(ctx.data::<DatabaseConnection>()?.clone())
            .digital_key_journal_links(context, receive_ids, issue_ids)
            .await
            .map_err(|error| {
                if error.kind == PortErrorKind::Validation {
                    FieldError::bad_user_input(&error.message)
                } else {
                    FieldError::internal_error("Stock journal links are unavailable")
                }
            })?;
        Ok(AccountingStockJournalLinks {
            receives: links.receives.into_iter().map(Into::into).collect(),
            issues: links.issues.into_iter().map(Into::into).collect(),
        })
    }

    /// Read the last editor of a tenant-local Accounting document's Flex annotations.
    async fn accounting_document_annotation_editor(
        &self,
        ctx: &Context<'_>,
        journal_id: Uuid,
    ) -> Result<Option<Uuid>> {
        let (auth, tenant) = require_accounting_reader(ctx)?;
        if !has_effective_permission(&auth.permissions, &Permission::FLEX_ENTRIES_READ) {
            return Err(FieldError::permission_denied(
                "Flex annotation read access required",
            ));
        }
        require_modules_enabled(ctx, &["accounting", "flex"]).await?;
        let scope = AccountingAnnotationScope {
            tenant_id: tenant.id,
            journal_id,
        };
        let inputs = ctx.data::<GraphqlRuntimeInputs>()?;
        let provider = inputs
            .shared_get::<Option<SharedAccountingDocumentAnnotationsPort<DatabaseTransaction>>>()
            .unwrap_or_else(|| {
                inputs.shared_get::<SharedAccountingDocumentAnnotationsPort<DatabaseTransaction>>()
            })
            .ok_or_else(|| {
                FieldError::internal_error("Selected Accounting annotation provider is unavailable")
            })?;
        let tx = ctx
            .data::<DatabaseConnection>()?
            .begin()
            .await
            .map_err(|_| {
                FieldError::internal_error("Accounting document attribution is unavailable")
            })?;
        let actor = provider
            .last_editor_on(&tx, scope)
            .await
            .and_then(|proof| proof.verify(scope))
            .map_err(|error| match error.kind {
                PortErrorKind::NotFound => {
                    FieldError::not_found("Accounting document was not found")
                }
                _ => FieldError::internal_error("Accounting document attribution is unavailable"),
            })?;
        tx.commit().await.map_err(|_| {
            FieldError::internal_error("Accounting document attribution is unavailable")
        })?;
        Ok(actor)
    }
}

fn require_accounting_reader<'ctx>(
    ctx: &'ctx Context<'_>,
) -> Result<(&'ctx AuthContext, &'ctx TenantContext)> {
    let auth = ctx.data::<AuthContext>()?;
    let tenant = ctx.data::<TenantContext>()?;
    let principal = ctx.data::<AuthPrincipalContext>()?;
    if !tenant.is_active
        || auth.tenant_id != tenant.id
        || auth.user_id.is_nil()
        || !principal.kind.is_direct_user()
        || !has_effective_permission(&auth.permissions, &Permission::ACCOUNTING_READ)
    {
        return Err(FieldError::permission_denied(
            "Accounting read access required",
        ));
    }
    Ok((auth, tenant))
}
