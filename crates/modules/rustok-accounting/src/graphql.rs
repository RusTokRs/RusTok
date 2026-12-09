use std::time::Duration;

use async_graphql::{Context, FieldError, Object, Result, SimpleObject};
use rustok_api::{
    AuthContext, Permission, PortActor, PortContext, PortErrorKind, TenantContext,
    context::AuthPrincipalContext,
    graphql::{GraphQLError, require_module_enabled},
    has_effective_permission,
};
use sea_orm::DatabaseConnection;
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
pub struct AccountingJournalDocument {
    id: Uuid,
    transaction_number: String,
    document_type: String,
    document_id: Option<Uuid>,
    posted_at: String,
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
}
