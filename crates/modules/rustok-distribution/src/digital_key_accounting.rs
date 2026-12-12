use std::{collections::BTreeMap, sync::Arc};

use rustok_accounting::{AccountingJournalService, PostingRuleAmount, PostingRuleRequest};
use rustok_api::{PortContext, PortError};
use rustok_digital_key::ports::{StockOperation, StockPostingPort};
use sea_orm::DatabaseConnection;
use uuid::Uuid;

pub(super) fn posting_port(db: DatabaseConnection) -> Arc<dyn StockPostingPort> {
    Arc::new(DigitalKeyAccounting {
        journal: AccountingJournalService::new(db),
    })
}

struct DigitalKeyAccounting {
    journal: AccountingJournalService,
}

#[async_trait::async_trait]
impl StockPostingPort for DigitalKeyAccounting {
    async fn post(
        &self,
        context: PortContext,
        initiated_by: Uuid,
        operation: StockOperation,
        document_id: Uuid,
        amounts_by_currency: BTreeMap<String, i64>,
    ) -> Result<Uuid, PortError> {
        let request = PostingRuleRequest {
            document_type: "digital_key".into(),
            operation_type: operation.operation_type().into(),
            document_id,
            amounts: amounts_by_currency
                .into_iter()
                .map(|(currency_code, amount_minor)| PostingRuleAmount {
                    currency_code,
                    amount_minor,
                    party_id: None,
                    contract_id: None,
                    item_id: None,
                    warehouse_id: None,
                })
                .collect(),
        };
        Ok(self
            .journal
            .post_document(context, request, Some(initiated_by))
            .await?
            .id)
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use rustok_accounting::{
        AccountType, AccountingModule, CreateAccountInput, JournalListQuery, PostingRule,
    };
    use rustok_api::{PortActor, PortErrorKind};
    use rustok_core::MigrationSource;
    use sea_orm::{ConnectionTrait, Database, Statement};
    use sea_orm_migration::SchemaManager;

    use super::*;

    #[tokio::test]
    async fn posts_receipt_and_issue_through_tenant_rules_once() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared("PRAGMA foreign_keys = ON")
            .await
            .unwrap();
        db.execute_unprepared("CREATE TABLE tenants (id UUID PRIMARY KEY NOT NULL)")
            .await
            .unwrap();
        let tenant = Uuid::new_v4();
        db.execute_raw(Statement::from_sql_and_values(
            db.get_database_backend(),
            "INSERT INTO tenants (id) VALUES ($1)",
            [tenant.into()],
        ))
        .await
        .unwrap();
        for migration in AccountingModule.migrations() {
            migration.up(&SchemaManager::new(&db)).await.unwrap();
        }
        let journal = AccountingJournalService::new(db.clone());
        let provider = posting_port(db);
        let context = |key: &str| {
            PortContext::new(
                tenant.to_string(),
                PortActor::service("digital_key"),
                "en",
                key,
            )
            .with_idempotency_key(key)
            .with_deadline(Duration::from_secs(2))
        };

        let batch = Uuid::new_v4();
        let operator = Uuid::new_v4();
        let other_operator = Uuid::new_v4();
        let money = BTreeMap::from([("USD".to_owned(), 250)]);
        let failed = provider
            .post(
                context("receive"),
                operator,
                StockOperation::Receive,
                batch,
                money.clone(),
            )
            .await;
        assert_eq!(failed.unwrap_err().kind, PortErrorKind::NotFound);

        for (code, account_type) in [
            ("keys-stock", AccountType::Asset),
            ("vendor-payable", AccountType::Liability),
            ("keys-expense", AccountType::Expense),
        ] {
            journal
                .create_account(
                    context(code),
                    CreateAccountInput {
                        code: code.into(),
                        name: code.into(),
                        account_type,
                        currency_code: None,
                        track_party: None,
                        track_contract: None,
                        track_item: None,
                        track_warehouse: None,
                    },
                )
                .await
                .unwrap();
        }
        for (operation, debit, credit) in [
            ("receive", "keys-stock", "vendor-payable"),
            ("issue", "keys-expense", "keys-stock"),
        ] {
            journal
                .create_posting_rule(
                    context(operation),
                    PostingRule {
                        document_type: "digital_key".into(),
                        operation_type: operation.into(),
                        debit_account_code: debit.into(),
                        credit_account_code: credit.into(),
                        description_template: None,
                    },
                )
                .await
                .unwrap();
        }

        let receipt = provider
            .post(
                context("receive"),
                operator,
                StockOperation::Receive,
                batch,
                money.clone(),
            )
            .await
            .unwrap();
        assert_eq!(
            provider
                .post(
                    context("receive"),
                    other_operator,
                    StockOperation::Receive,
                    batch,
                    money.clone()
                )
                .await
                .unwrap(),
            receipt
        );
        let original = journal
            .read_transaction(context("read"), receipt)
            .await
            .unwrap();
        assert_eq!(original.document_id, Some(batch));
        assert_eq!(original.initiated_by_user_id, Some(operator));
        assert_eq!(original.postings.len(), 2);
        let summary = journal
            .list_transactions(
                context("list"),
                JournalListQuery {
                    document_id: Some(batch),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(summary.entries.len(), 1);
        assert_eq!(summary.entries[0].initiated_by_user_id, Some(operator));

        let invoice = Uuid::new_v4();
        let expense = provider
            .post(
                context("issue"),
                other_operator,
                StockOperation::Issue,
                invoice,
                money,
            )
            .await
            .unwrap();
        let issue = journal
            .read_transaction(context("read"), expense)
            .await
            .unwrap();
        assert_eq!(issue.document_id, Some(invoice));
        assert_eq!(issue.initiated_by_user_id, Some(other_operator));
        assert!(
            issue
                .postings
                .iter()
                .any(|line| line.account_code == "keys-expense")
        );
    }
}
