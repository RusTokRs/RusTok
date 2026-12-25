use std::time::Duration;

use rustok_api::{PortActor, PortErrorKind};
use rustok_core::MigrationSource;
use sea_orm::{ConnectOptions, Database, TransactionTrait};
use sea_orm_migration::SchemaManager;

use super::*;
use crate::{
    AccountType, AccountingBalanceReadPort, AccountingModule, PostingRuleAmount, TrialBalanceQuery,
};

async fn setup() -> (DatabaseConnection, Uuid, Uuid, AccountingJournalService) {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    db.execute_unprepared("PRAGMA foreign_keys=ON")
        .await
        .unwrap();
    setup_on(db).await
}

async fn setup_on(
    db: DatabaseConnection,
) -> (DatabaseConnection, Uuid, Uuid, AccountingJournalService) {
    db.execute_unprepared("CREATE TABLE tenants (id UUID PRIMARY KEY)")
        .await
        .unwrap();
    let manager = SchemaManager::new(&db);
    for migration in AccountingModule.migrations() {
        migration.up(&manager).await.unwrap();
    }
    let tenant = Uuid::new_v4();
    let other = Uuid::new_v4();
    for tenant_id in [tenant, other] {
        db.execute_raw(statement(
            &db,
            "INSERT INTO tenants (id) VALUES ($1)",
            [tenant_id.into()],
        ))
        .await
        .unwrap();
    }
    let service = AccountingJournalService::new(db.clone());
    (db, tenant, other, service)
}

fn context(tenant: Uuid, key: &str) -> PortContext {
    PortContext::new(
        tenant.to_string(),
        PortActor::service("tests"),
        "en",
        "test-correlation",
    )
    .with_idempotency_key(key)
    .with_deadline(Duration::from_secs(5))
}

async fn provision_chart(service: &AccountingJournalService, tenant: Uuid) {
    for (code, account_type) in [
        ("inventory", AccountType::Asset),
        ("clearing", AccountType::Liability),
    ] {
        let input = CreateAccountInput {
            code: code.into(),
            name: code.into(),
            account_type,
            currency_code: None,
            track_party: None,
            track_contract: None,
            track_item: Some(true),
            track_warehouse: None,
        };
        let key = format!("create-{code}");
        let created = service
            .create_account(context(tenant, &key), input.clone())
            .await
            .unwrap();
        assert_eq!(
            service
                .create_account(context(tenant, &key), input)
                .await
                .unwrap(),
            created,
        );
    }
}

fn journal() -> PostJournalTransactionInput {
    let item_id = Some(Uuid::new_v4());
    let lines = [("USD", 130), (" eur ", 60)]
        .into_iter()
        .flat_map(|(currency, amount)| {
            [
                ("inventory", PostingDirection::Debit),
                ("clearing", PostingDirection::Credit),
            ]
            .map(|(code, direction)| JournalPostingItem {
                account_code: code.to_owned(),
                direction,
                amount_minor: amount,
                currency_code: currency.to_owned(),
                party_id: None,
                contract_id: None,
                item_id,
                warehouse_id: None,
                description: None,
            })
        })
        .collect();
    PostJournalTransactionInput {
        transaction_number: Some("document-001".into()),
        document_type: "receipt".into(),
        document_id: Some(Uuid::new_v4()),
        description: Some("Stock receipt".into()),
        posted_at: None,
        lines,
    }
}

#[tokio::test]
async fn journal_replays_and_reverses_the_exact_tenant_entry() {
    let (db, tenant, other, service) = setup().await;
    provision_chart(&service, tenant).await;
    let input = journal();
    let result = service
        .post_transaction(context(tenant, "record"), input.clone())
        .await
        .unwrap();
    assert_eq!(result.postings.len(), 4);
    assert_eq!(result.postings[3].currency_code, "EUR");
    assert_eq!(
        service
            .post_transaction(context(tenant, "record"), input.clone())
            .await
            .unwrap(),
        result,
    );
    let mut changed = input.clone();
    changed.description = None;
    assert_eq!(
        service
            .post_transaction(context(tenant, "record"), changed)
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Conflict,
    );
    assert_eq!(
        service
            .post_transaction(context(tenant, "another"), input)
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Conflict,
    );
    assert_eq!(
        service
            .read_transaction(context(other, "read"), result.id)
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::NotFound,
    );

    let reversed = service
        .post_storno_reversal(context(tenant, "reverse"), result.id, Some("void".into()))
        .await
        .unwrap();
    assert!(reversed.is_storno);
    for (original, reversal) in result.postings.iter().zip(&reversed.postings) {
        assert_eq!(reversal.direction, original.direction.reverse());
        assert_eq!(reversal.item_id, original.item_id);
        assert_eq!(reversal.amount_minor, original.amount_minor);
    }
    assert_eq!(
        service
            .post_storno_reversal(context(tenant, "reverse"), result.id, Some("void".into()))
            .await
            .unwrap(),
        reversed,
    );
    assert_eq!(
        service
            .post_storno_reversal(context(tenant, "reverse-again"), result.id, None)
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Conflict,
    );
    assert_eq!(
        service
            .post_storno_reversal(context(tenant, "reverse-storno"), reversed.id, None)
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Conflict,
    );
    assert!(
        db.execute_unprepared("UPDATE accounting_journal_postings SET amount_minor = 1")
            .await
            .is_err()
    );
    assert!(
        db.execute_unprepared("DELETE FROM accounting_journal_transactions")
            .await
            .is_err()
    );
    let orphan_receipts = db
        .query_one_raw(statement(
            &db,
            "SELECT COUNT(*) AS count FROM accounting_journal_receipts",
            [],
        ))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(orphan_receipts.try_get_by::<i64, _>("count").unwrap(), 2);
}

#[tokio::test]
async fn configured_rules_resolve_accounts_and_failed_requests_do_not_consume_keys() {
    let (_db, tenant, other, service) = setup().await;
    provision_chart(&service, tenant).await;
    let mut request = PostingRuleRequest {
        document_type: "receipt".into(),
        operation_type: "recognize".into(),
        document_id: Uuid::new_v4(),
        amounts: vec![PostingRuleAmount {
            amount_minor: 986,
            currency_code: "USD".into(),
            party_id: None,
            contract_id: None,
            item_id: None,
            warehouse_id: None,
        }],
    };
    assert_eq!(
        service
            .post_document(context(tenant, "post"), request.clone(), None)
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::NotFound,
    );
    let rule = PostingRule {
        document_type: request.document_type.clone(),
        operation_type: request.operation_type.clone(),
        debit_account_code: "inventory".into(),
        credit_account_code: "clearing".into(),
        description_template: Some("Recognize stock receipt".into()),
    };
    assert_eq!(
        service
            .create_posting_rule(context(other, "create"), rule.clone())
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Validation,
    );
    service
        .create_posting_rule(context(tenant, "create"), rule)
        .await
        .unwrap();
    assert_eq!(
        service
            .post_document(context(tenant, "post"), request.clone(), None)
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Validation,
    );
    request.amounts[0].item_id = Some(Uuid::new_v4());
    let posted = service
        .post_document(context(tenant, "post"), request.clone(), None)
        .await
        .unwrap();
    assert_eq!(posted.document_id, Some(request.document_id));
    assert_eq!(posted.postings[0].account_code, "inventory");
    assert_eq!(posted.postings[1].account_code, "clearing");
    assert_eq!(
        posted.postings[1].description.as_deref(),
        Some("Recognize stock receipt")
    );
    assert_eq!(
        service
            .post_document(context(tenant, "post"), request, None)
            .await
            .unwrap(),
        posted,
    );
}

#[tokio::test]
async fn storage_rejects_an_unbalanced_header_and_orphan_receipt() {
    let (db, tenant, _, service) = setup().await;
    provision_chart(&service, tenant).await;
    let ctx = context(tenant, "raw-write");
    let tx = db.begin().await.unwrap();
    let JournalClaim::New(id) = claim(&tx, &ctx, tenant, "post", "digest".into(), None)
        .await
        .unwrap()
    else {
        panic!("receipt must be newly claimed");
    };
    let mut lines = vec![];
    for (index, line) in journal().lines.into_iter().enumerate() {
        lines.push(JournalPostingResponse {
            id: Uuid::new_v4(),
            line_number: i32::try_from(index + 1).unwrap(),
            account_code: line.account_code,
            direction: line.direction,
            amount_minor: line.amount_minor,
            currency_code: line.currency_code.trim().to_ascii_uppercase(),
            party_id: None,
            contract_id: None,
            item_id: line.item_id,
            warehouse_id: None,
            description: None,
        });
    }
    lines[1].amount_minor -= 1;
    lines[3].amount_minor += 1;
    insert_postings(&tx, tenant, id, &lines).await.unwrap();
    let result = tx.execute_raw(statement(&tx,
        "INSERT INTO accounting_journal_transactions (tenant_id, id, transaction_number, document_type, posted_at)
         VALUES ($1, $2, 'bypass', 'receipt', $3)",
        [tenant.into(), id.into(), Utc::now().into()],
    )).await;
    assert!(
        result
            .unwrap_err()
            .to_string()
            .contains("Invalid accounting journal")
    );
    assert!(tx.commit().await.is_err());
}

#[tokio::test]
async fn trial_balance_does_not_add_different_currencies() {
    let (_, tenant, _, service) = setup().await;
    provision_chart(&service, tenant).await;
    service
        .post_transaction(context(tenant, "post"), journal())
        .await
        .unwrap();
    let mut query = TrialBalanceQuery::default();
    assert_eq!(
        service
            .read_trial_balance(context(tenant, "read"), query.clone())
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Validation,
    );
    query.currency_code = Some("usd".into());
    let balance = service
        .read_trial_balance(context(tenant, "read"), query)
        .await
        .unwrap();
    assert_eq!(balance.total_debit_minor, 130);
    assert_eq!(balance.total_credit_minor, 130);
    assert_eq!(balance.lines.len(), 2);
    assert_eq!(
        service
            .read_account_balance(context(tenant, "read"), "clearing", "EUR")
            .await
            .unwrap(),
        60,
    );
}

async fn verify_period_balance(service: &AccountingJournalService, tenant: Uuid) {
    provision_chart(service, tenant).await;
    let item = Uuid::new_v4();
    let contract = Uuid::new_v4();
    let from = chrono::DateTime::from_timestamp(1_767_225_600, 0).unwrap();
    let until = from + chrono::Duration::days(1);
    for (number, date, amount, item_id, contract_id) in [
        (
            "opening",
            from - chrono::Duration::milliseconds(1),
            100,
            item,
            contract,
        ),
        ("first", from, 25, item, contract),
        (
            "last",
            until - chrono::Duration::milliseconds(1),
            45,
            item,
            contract,
        ),
        ("next", until, 90, item, contract),
        ("another-item", from, 99, Uuid::new_v4(), contract),
        ("another-contract", from, 99, item, Uuid::new_v4()),
    ] {
        let mut input = journal();
        input.transaction_number = Some(number.into());
        input.posted_at = Some(date);
        input.lines.truncate(2);
        for line in &mut input.lines {
            line.amount_minor = amount;
            line.item_id = Some(item_id);
            line.contract_id = Some(contract_id);
        }
        service
            .post_transaction(context(tenant, number), input)
            .await
            .unwrap();
    }

    let query = TrialBalanceQuery {
        currency_code: Some("USD".into()),
        from: Some(from),
        until: Some(until),
        item_id: Some(item),
        contract_id: Some(contract),
        ..Default::default()
    };
    let report = service
        .read_trial_balance(context(tenant, "read-period"), query.clone())
        .await
        .unwrap();
    assert_eq!(report.total_debit_minor, 70);
    assert_eq!(report.total_credit_minor, 70);
    assert_eq!(report.lines.len(), 2);
    for line in report.lines {
        assert_eq!(line.opening_balance_minor, 100);
        assert_eq!(line.closing_balance_minor, 170);
    }
    let history = service
        .read_trial_balance(
            context(tenant, "read-until"),
            TrialBalanceQuery {
                from: None,
                ..query
            },
        )
        .await
        .unwrap();
    assert_eq!(history.total_debit_minor, 170);
    assert!(
        history
            .lines
            .iter()
            .all(|line| line.opening_balance_minor == 0)
    );
}

#[tokio::test]
async fn trial_balance_reports_opening_and_turnover_for_an_exact_period() {
    let (_, tenant, _, service) = setup().await;
    verify_period_balance(&service, tenant).await;
}

async fn verify_journal_search(service: &AccountingJournalService, tenant: Uuid, other: Uuid) {
    provision_chart(service, tenant).await;
    let source = Uuid::new_v4();
    let mut ids = Vec::new();
    for (number, document_id) in [
        ("search-one", source),
        ("search-two", source),
        ("other", Uuid::new_v4()),
    ] {
        let mut input = journal();
        input.transaction_number = Some(number.into());
        input.document_id = Some(document_id);
        input.posted_at = chrono::DateTime::from_timestamp(1_767_225_600, 0);
        ids.push(
            service
                .post_transaction(context(tenant, number), input)
                .await
                .unwrap()
                .id,
        );
    }
    let page = service
        .list_transactions(
            context(tenant, "search"),
            JournalListQuery {
                document_id: Some(source),
                limit: Some(1),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(page.entries.len(), 1);
    let first = page.entries[0].id;
    assert_eq!(page.next_before_id, Some(first));
    let second = service
        .list_transactions(
            context(tenant, "search"),
            JournalListQuery {
                document_id: Some(source),
                before_id: Some(first),
                limit: Some(1),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(second.entries.len(), 1);
    assert_eq!(second.next_before_id, None);
    assert_eq!(
        BTreeSet::from([first, second.entries[0].id]),
        BTreeSet::from([ids[0], ids[1]])
    );
    let by_number = service
        .list_transactions(
            context(tenant, "search"),
            JournalListQuery {
                transaction_number: Some("search-two".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(by_number.entries[0].id, ids[1]);
    let foreign = service
        .list_transactions(
            context(other, "search"),
            JournalListQuery {
                document_id: Some(source),
                before_id: Some(first),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert!(foreign.entries.is_empty());
}

#[tokio::test]
async fn journal_search_pages_tied_dates_and_keeps_source_identity() {
    let (_, tenant, other, service) = setup().await;
    verify_journal_search(&service, tenant, other).await;
}

#[tokio::test]
async fn graphql_workspace_lists_only_matching_tenant_documents() {
    use async_graphql::{EmptyMutation, EmptySubscription, Request, Schema};
    use rustok_api::{
        AuthContext, HostRuntimeContext, Permission, TenantContext,
        context::{AuthPrincipalContext, AuthPrincipalKind},
        graphql::GraphqlRuntimeInputs,
        module_policy::{
            ModuleEffectivePolicyDecisionView, ModuleEffectivePolicyReader,
            ModuleEffectivePolicyReaderError, ModuleEffectivePolicySelectionSource,
            ModuleEffectivePolicyView, SharedModuleEffectivePolicyReader,
        },
    };
    use std::sync::Arc;

    struct Enabled;
    #[async_trait::async_trait]
    impl ModuleEffectivePolicyReader for Enabled {
        async fn resolve(
            &self,
            _tenant: Uuid,
        ) -> Result<ModuleEffectivePolicyView, ModuleEffectivePolicyReaderError> {
            Ok(ModuleEffectivePolicyView {
                policy_revision: "test".into(),
                decisions: ["accounting", "flex", "digital_key"]
                    .into_iter()
                    .map(|slug| ModuleEffectivePolicyDecisionView {
                        module_slug: slug.into(),
                        enabled: true,
                        selection_source: ModuleEffectivePolicySelectionSource::ManifestDefault,
                        policy_revision: "test".into(),
                        denial_reasons: vec![],
                    })
                    .collect(),
            })
        }
    }

    let (db, tenant, other, service) = setup().await;
    let operator = Uuid::new_v4();
    let mut digital_journal = None;
    for (tenant_id, kind, number) in [
        (tenant, "digital_key", "digital-receipt"),
        (tenant, "physical_stock", "physical-receipt"),
        (other, "digital_key", "other-tenant"),
    ] {
        provision_chart(&service, tenant_id).await;
        let mut input = journal();
        input.transaction_number = Some(number.into());
        input.document_type = kind.into();
        let mut scope = context(tenant_id, number);
        if number == "digital-receipt" {
            scope.actor = PortActor::user(operator.to_string());
        }
        let transaction = service.post_transaction(scope, input).await.unwrap();
        if number == "digital-receipt" {
            digital_journal = Some(transaction.id);
        }
    }
    let host = HostRuntimeContext::new(db.clone())
        .with_shared_value(SharedModuleEffectivePolicyReader(Arc::new(Enabled)))
        .with_shared_value(crate::in_process_document_annotations_port(
            flex::in_process_generic_schema_transaction_port({
                let mut donors = flex_ports::FlexDonorRegistry::default();
                donors
                    .declare(flex_ports::FlexDonorDescriptor {
                        owner: "accounting",
                        entity_type: "accounting.document",
                        resource: Some(rustok_api::Resource::Accounting),
                        storage: flex_ports::FlexDonorStorage::OwnerAnnotations,
                        versioned: None,
                    })
                    .unwrap();
                donors
            }),
        ));
    let schema = Schema::build(
        crate::graphql::AccountingQuery,
        EmptyMutation,
        EmptySubscription,
    )
    .data(db)
    .data(GraphqlRuntimeInputs::new(host))
    .data(TenantContext {
        id: tenant,
        name: "Tenant".into(),
        slug: "tenant".into(),
        domain: None,
        settings: serde_json::Value::Null,
        default_locale: "en".into(),
        is_active: true,
    })
    .finish();
    let query = r#"{accountingJournal(documentType:"digital_key", limit:25) {
        entries { id transactionNumber documentId postedAt isStorno initiatedByUserId } nextBeforeId
    }}"#;
    for (actor, actual_tenant, permissions, allowed) in [
        (
            AuthPrincipalKind::DirectUser,
            tenant,
            vec![Permission::ACCOUNTING_READ],
            true,
        ),
        (
            AuthPrincipalKind::DirectUser,
            tenant,
            vec![Permission::FLEX_ENTRIES_READ],
            false,
        ),
        (
            AuthPrincipalKind::DirectUser,
            other,
            vec![Permission::ACCOUNTING_READ],
            false,
        ),
        (
            AuthPrincipalKind::Service,
            tenant,
            vec![Permission::ACCOUNTING_READ],
            false,
        ),
    ] {
        let response = schema
            .execute(
                Request::new(query)
                    .data(AuthPrincipalContext { kind: actor })
                    .data(AuthContext {
                        user_id: Uuid::new_v4(),
                        session_id: Uuid::new_v4(),
                        tenant_id: actual_tenant,
                        permissions,
                        client_id: None,
                        scopes: vec![],
                        grant_type: "direct".into(),
                    }),
            )
            .await;
        if allowed {
            assert!(response.errors.is_empty(), "{:?}", response.errors);
            let data = response.data.into_json().unwrap();
            let entries = data["accountingJournal"]["entries"].as_array().unwrap();
            assert_eq!(entries.len(), 1);
            assert_eq!(entries[0]["transactionNumber"], "digital-receipt");
            assert_eq!(entries[0]["initiatedByUserId"], operator.to_string());
        } else {
            assert_eq!(response.errors.len(), 1);
            assert_eq!(
                response.errors[0]
                    .extensions
                    .as_ref()
                    .and_then(|ext| ext.get("code")),
                Some(&async_graphql::Value::from("PERMISSION_DENIED")),
            );
        }
    }
    for (actor, actual_tenant, permissions, allowed) in [
        (
            AuthPrincipalKind::DirectUser,
            tenant,
            vec![Permission::ACCOUNTING_READ, Permission::DIGITAL_KEYS_READ],
            true,
        ),
        (
            AuthPrincipalKind::DirectUser,
            tenant,
            vec![Permission::ACCOUNTING_READ],
            false,
        ),
        (
            AuthPrincipalKind::DirectUser,
            tenant,
            vec![Permission::DIGITAL_KEYS_READ],
            false,
        ),
        (
            AuthPrincipalKind::DirectUser,
            other,
            vec![Permission::ACCOUNTING_READ, Permission::DIGITAL_KEYS_READ],
            false,
        ),
        (
            AuthPrincipalKind::Service,
            tenant,
            vec![Permission::ACCOUNTING_READ, Permission::DIGITAL_KEYS_READ],
            false,
        ),
    ] {
        let response = schema.execute(Request::new(
            "{ accountingDigitalKeyLinks(receiveIds:[],issueIds:[]) { receives { documentId } issues { documentId } } }"
        ).data(AuthPrincipalContext { kind: actor })
            .data(AuthContext {
                user_id: operator, session_id: Uuid::new_v4(), tenant_id: actual_tenant,
                permissions, client_id: None, scopes: vec![], grant_type: "direct".into(),
            })).await;
        assert_eq!(response.errors.is_empty(), allowed, "{:?}", response.errors);
    }
    let journal_id = digital_journal.unwrap();
    let query = format!("{{accountingDocumentAnnotationEditor(journalId:\"{journal_id}\")}}");
    for (permissions, allowed) in [
        (
            vec![Permission::ACCOUNTING_READ, Permission::FLEX_ENTRIES_READ],
            true,
        ),
        (vec![Permission::ACCOUNTING_READ], false),
        (vec![Permission::FLEX_ENTRIES_READ], false),
    ] {
        let response = schema
            .execute(
                Request::new(&query)
                    .data(AuthPrincipalContext {
                        kind: AuthPrincipalKind::DirectUser,
                    })
                    .data(AuthContext {
                        user_id: operator,
                        session_id: Uuid::new_v4(),
                        tenant_id: tenant,
                        permissions,
                        client_id: None,
                        scopes: vec![],
                        grant_type: "direct".into(),
                    }),
            )
            .await;
        if allowed {
            assert!(response.errors.is_empty(), "{:?}", response.errors);
            assert!(
                response.data.into_json().unwrap()["accountingDocumentAnnotationEditor"].is_null()
            );
        } else {
            assert_eq!(
                response.errors[0]
                    .extensions
                    .as_ref()
                    .and_then(|ext| ext.get("code")),
                Some(&async_graphql::Value::from("PERMISSION_DENIED"))
            );
        }
    }
}

#[tokio::test]
async fn retained_history_rejects_sqlite_replace_and_reuses_rolled_back_numbers() {
    let (db, tenant, _, service) = setup().await;
    provision_chart(&service, tenant).await;
    let mut input = journal();
    input.transaction_number = None;
    let posted = service
        .post_transaction(context(tenant, "post"), input.clone())
        .await
        .unwrap();
    assert_eq!(posted.transaction_number, "GL-1");
    assert!(
        db.execute_unprepared(
            "INSERT OR REPLACE INTO accounting_journal_receipts
             SELECT tenant_id, journal_id, actor_kind, actor_id, operation, operation_key, 'forged', initiated_by_user_id
             FROM accounting_journal_receipts"
        )
        .await
        .is_err()
    );
    assert!(
        db.execute_unprepared(
            "INSERT OR REPLACE INTO accounting_journal_transactions
             SELECT tenant_id, id, transaction_number, document_type, document_id, 'forged', posted_at, reverses_id
             FROM accounting_journal_transactions"
        ).await.is_err()
    );
    let storno = service
        .post_storno_reversal(context(tenant, "reverse"), posted.id, None)
        .await
        .unwrap();
    assert_eq!(storno.transaction_number, "GL-2");
    assert!(
        service
            .post_storno_reversal(context(tenant, "failed"), posted.id, None)
            .await
            .is_err()
    );
    let next = service
        .post_transaction(context(tenant, "next"), input)
        .await
        .unwrap();
    assert_eq!(next.transaction_number, "GL-3");
}

#[tokio::test]
#[ignore = "requires RUSTOK_ACCOUNTING_POSTGRES_TEST_URL and create schema privilege"]
async fn postgres_replays_concurrent_posts_and_retains_storno() {
    let url = std::env::var("RUSTOK_ACCOUNTING_POSTGRES_TEST_URL").unwrap();
    let admin = Database::connect(&url).await.unwrap();
    let schema = format!("accounting_test_{}", Uuid::new_v4().simple());
    admin
        .execute_unprepared(&format!("CREATE SCHEMA {schema}"))
        .await
        .unwrap();
    let mut options = ConnectOptions::new(url);
    options
        .set_schema_search_path(schema.clone())
        .max_connections(4);
    let (db, tenant, other, service) = setup_on(Database::connect(options).await.unwrap()).await;
    provision_chart(&service, tenant).await;
    let input = journal();
    let (left, right) = tokio::join!(
        service.post_transaction(context(tenant, "same"), input.clone()),
        service.post_transaction(context(tenant, "same"), input),
    );
    let posted = left.unwrap();
    assert_eq!(posted, right.unwrap());
    assert_eq!(
        service
            .read_transaction(context(other, "read"), posted.id)
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::NotFound
    );
    let reversal = service
        .post_storno_reversal(context(tenant, "reverse"), posted.id, None)
        .await
        .unwrap();
    assert!(reversal.is_storno);
    let ledger = service
        .read_trial_balance(
            context(tenant, "balance"),
            TrialBalanceQuery {
                currency_code: Some("USD".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(ledger.total_debit_minor, 260);
    assert_eq!(ledger.total_credit_minor, 260);
    assert!(
        ledger
            .lines
            .iter()
            .all(|line| line.closing_balance_minor == 0)
    );
    verify_period_balance(&service, other).await;
    verify_journal_search(&service, other, tenant).await;
    assert!(
        db.execute_unprepared("TRUNCATE accounting_journal_postings")
            .await
            .is_err()
    );
    drop(service);
    db.close().await.unwrap();
    admin
        .execute_unprepared(&format!("DROP SCHEMA {schema} CASCADE"))
        .await
        .unwrap();
}

#[tokio::test]
async fn stock_links_separate_same_uuid_operations_and_keep_reversals() {
    verify_stock_links(setup().await).await;
}

#[tokio::test]
#[ignore = "requires RUSTOK_ACCOUNTING_POSTGRES_TEST_URL and create schema privilege"]
async fn postgres_stock_links_separate_same_uuid_operations_and_keep_reversals() {
    let url = std::env::var("RUSTOK_ACCOUNTING_POSTGRES_TEST_URL").unwrap();
    let admin = Database::connect(&url).await.unwrap();
    let schema = format!("stock_links_{}", Uuid::new_v4().simple());
    admin
        .execute_unprepared(&format!("CREATE SCHEMA {schema}"))
        .await
        .unwrap();
    let mut options = ConnectOptions::new(url);
    options.set_schema_search_path(&schema);
    verify_stock_links(setup_on(Database::connect(options).await.unwrap()).await).await;
    admin
        .execute_unprepared(&format!("DROP SCHEMA {schema} CASCADE"))
        .await
        .unwrap();
}

async fn verify_stock_links(
    (db, tenant, other, service): (DatabaseConnection, Uuid, Uuid, AccountingJournalService),
) {
    provision_chart(&service, tenant).await;
    provision_chart(&service, other).await;
    let shared = Uuid::new_v4();
    let empty = Uuid::new_v4();
    let legacy = Uuid::new_v4();
    let unknown = Uuid::new_v4();
    for (tenant_id, operation) in [(tenant, "receive"), (tenant, "issue"), (other, "receive")] {
        service
            .create_posting_rule(
                context(tenant_id, operation),
                PostingRule {
                    document_type: "digital_key".into(),
                    operation_type: operation.into(),
                    debit_account_code: "inventory".into(),
                    credit_account_code: "clearing".into(),
                    description_template: None,
                },
            )
            .await
            .unwrap();
    }
    let post = |tenant_id, operation: &str, key: &str| {
        service.post_document(
            context(tenant_id, key),
            PostingRuleRequest {
                document_type: "digital_key".into(),
                operation_type: operation.into(),
                document_id: shared,
                amounts: vec![PostingRuleAmount {
                    amount_minor: 250,
                    currency_code: "USD".into(),
                    party_id: None,
                    contract_id: None,
                    item_id: Some(Uuid::new_v4()),
                    warehouse_id: None,
                }],
            },
            None,
        )
    };
    let receipt = post(tenant, "receive", "receipt").await.unwrap();
    let issue = post(tenant, "issue", "issue").await.unwrap();
    let foreign = post(other, "receive", "receipt").await.unwrap();
    let reversal = service
        .post_storno_reversal(context(tenant, "reverse"), issue.id, None)
        .await
        .unwrap();

    let mut entry = journal();
    entry.document_type = "digital_key".into();
    entry.document_id = Some(legacy);
    for line in &mut entry.lines {
        line.currency_code = currency(&line.currency_code).unwrap();
    }
    let mut old_context = context(tenant, &format!("digital_key:receive:{legacy}"));
    old_context.actor = PortActor::service("digital_key");
    let tx = db.begin().await.unwrap();
    let JournalClaim::New(legacy_id) = claim(
        &tx,
        &old_context,
        tenant,
        "document",
        request_digest(&entry).unwrap(),
        None,
    )
    .await
    .unwrap() else {
        panic!("expected fresh receipt");
    };
    write_journal(&tx, tenant, legacy_id, entry, None, None)
        .await
        .unwrap();
    tx.commit().await.unwrap();

    let mut unmapped = journal();
    unmapped.transaction_number = Some("unclassified".into());
    unmapped.document_type = "digital_key".into();
    unmapped.document_id = Some(unknown);
    service
        .post_transaction(context(tenant, "unclassified"), unmapped)
        .await
        .unwrap();

    let batch = service
        .digital_key_journal_links(
            context(tenant, "read"),
            vec![shared, shared, empty, legacy, unknown],
            vec![shared, unknown],
        )
        .await
        .unwrap();
    assert_eq!(batch.receives.len(), 4);
    assert_eq!(batch.receives[&shared].entries[0].id, receipt.id);
    assert!(!batch.receives[&shared].incomplete);
    assert!(
        !batch.receives[&shared]
            .entries
            .iter()
            .any(|entry| entry.id == foreign.id)
    );
    assert_eq!(
        batch.issues[&shared]
            .entries
            .iter()
            .map(|e| (e.id, e.is_storno))
            .collect::<Vec<_>>(),
        vec![(reversal.id, true), (issue.id, false)]
    );
    assert_eq!(batch.receives[&legacy].entries[0].id, legacy_id);
    assert!(batch.receives[&empty].entries.is_empty());
    assert!(!batch.receives[&empty].incomplete);
    for links in [&batch.receives[&unknown], &batch.issues[&unknown]] {
        assert!(links.incomplete);
        assert!(links.entries.is_empty());
    }
    for i in 0..8 {
        post(tenant, "receive", &format!("extra-{i}"))
            .await
            .unwrap();
    }
    let capped = service
        .digital_key_journal_links(context(tenant, "read"), vec![shared], vec![])
        .await
        .unwrap();
    assert_eq!(capped.receives[&shared].entries.len(), 8);
    assert!(capped.receives[&shared].incomplete);
    assert_eq!(
        service
            .digital_key_journal_links(context(tenant, "read"), vec![shared; 201], vec![])
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Validation
    );
}

#[tokio::test]
async fn stock_journal_query_budget_is_constant_for_one_and_full_page() {
    let mut options = ConnectOptions::new("sqlite::memory:");
    options.max_connections(1).sqlx_logging(false);
    let db = Database::connect(options).await.unwrap();
    db.execute_unprepared("PRAGMA foreign_keys=ON")
        .await
        .unwrap();
    verify_stock_journal_query_budget(db).await;
}

#[tokio::test]
#[ignore = "requires the disposable Digital Case query-budget PostgreSQL service"]
async fn postgres_stock_journal_query_budget_is_constant_for_one_and_full_page() {
    // This is a dedicated, fresh CI-owned database; never use an ambient URL.
    assert!(
        std::env::var("RUSTOK_DIGITAL_CASE_QUERY_BUDGET_POSTGRES")
            .ok()
            .as_deref()
            == Some("1"),
        "explicit disposable query-budget PostgreSQL opt-in required"
    );
    let mut options = ConnectOptions::new(
        "postgres://query_budget_fixture:query_budget_fixture_password@127.0.0.1:5432/rustok_query_budget",
    );
    options.max_connections(3).sqlx_logging(false);
    let db = Database::connect(options).await.unwrap();
    let pristine = db
        .query_one_raw(sea_orm::Statement::from_string(
            sea_orm::DbBackend::Postgres,
            "SELECT current_database() = 'rustok_query_budget'
               AND current_user = 'query_budget_fixture'
               AND current_schema() = 'public'
               AND NOT EXISTS (SELECT 1 FROM information_schema.tables WHERE table_schema = 'public')
               AS pristine",
        ))
        .await
        .unwrap()
        .unwrap();
    assert!(
        pristine.try_get_by::<bool, _>("pristine").unwrap(),
        "query-budget PostgreSQL fixture must be fresh and isolated"
    );
    verify_stock_journal_query_budget(db).await;
}

async fn verify_stock_journal_query_budget(db: DatabaseConnection) {
    use std::{
        sync::{Arc, Mutex},
        time::Instant,
    };

    const PAGE: usize = 100;
    let backend = match db.get_database_backend() {
        sea_orm::DbBackend::Sqlite => "sqlite",
        sea_orm::DbBackend::Postgres => "postgres",
        _ => panic!("unsupported query-budget fixture backend"),
    };
    let (db, tenant, other, service) = setup_on(db).await;
    provision_chart(&service, tenant).await;
    for operation in ["receive", "issue"] {
        service
            .create_posting_rule(
                context(tenant, operation),
                PostingRule {
                    document_type: "digital_key".into(),
                    operation_type: operation.into(),
                    debit_account_code: "inventory".into(),
                    credit_account_code: "clearing".into(),
                    description_template: None,
                },
            )
            .await
            .unwrap();
    }

    let mut receives = Vec::new();
    let mut issues = Vec::new();
    for index in 0..PAGE {
        for (operation, targets) in [("receive", &mut receives), ("issue", &mut issues)] {
            let source = Uuid::new_v4();
            let receipt = service
                .post_document(
                    context(tenant, &format!("budget-{operation}-{index}")),
                    PostingRuleRequest {
                        document_type: "digital_key".into(),
                        operation_type: operation.into(),
                        document_id: source,
                        amounts: vec![PostingRuleAmount {
                            amount_minor: 250,
                            currency_code: "USD".into(),
                            party_id: None,
                            contract_id: None,
                            item_id: Some(Uuid::new_v4()),
                            warehouse_id: None,
                        }],
                    },
                    None,
                )
                .await
                .unwrap();
            targets.push((source, receipt.id));
        }
    }

    // Each case is a complete owner read of the distinct page references.
    // Observe the actual query callback and never retain its statement or values.
    let samples = Arc::new(Mutex::new(Vec::<(Duration, bool)>::new()));
    let observed = samples.clone();
    let mut observed_db = db.clone();
    observed_db.set_metric_callback(move |info| {
        observed.lock().unwrap().push((info.elapsed, info.failed));
    });
    let reader = AccountingJournalService::new(observed_db);
    for (scope, size) in [("one", 1), ("full", PAGE)] {
        for round in ["first", "repeat"] {
            let start = Instant::now();
            let batch = reader
                .digital_key_journal_links(
                    context(tenant, "budget-read"),
                    receives[..size].iter().map(|(source, _)| *source).collect(),
                    issues[..size].iter().map(|(source, _)| *source).collect(),
                )
                .await
                .unwrap();
            let wall = start.elapsed();
            let measurements = std::mem::take(&mut *samples.lock().unwrap());
            assert_eq!(batch.receives.len(), size);
            assert_eq!(batch.issues.len(), size);
            for (links, targets) in [
                (&batch.receives, &receives[..size]),
                (&batch.issues, &issues[..size]),
            ] {
                for (source, journal) in targets {
                    let row = &links[source];
                    assert_eq!(row.entries.len(), 1);
                    assert!(row.entries[0].id == *journal, "journal identity differs");
                    assert!(!row.incomplete);
                }
            }
            assert_eq!(
                measurements.len(),
                1,
                "journal links must not query per reference"
            );
            assert!(!measurements[0].1);
            println!(
                "query-budget: backend={backend} owner=accounting scope={scope} round={round} references={} links={} queries={} sql_us={} wall_us={} errors=0",
                size * 2,
                size * 2,
                measurements.len(),
                measurements[0].0.as_micros(),
                wall.as_micros()
            );
        }
    }

    // The baseline reader retains its callback. Concurrent readers must get
    // separate observations, while the original handle remains unobserved.
    let first_calls = Arc::new(Mutex::new(Vec::<bool>::new()));
    let second_calls = Arc::new(Mutex::new(Vec::<bool>::new()));
    let mut first_db = db.clone();
    let first_observation = first_calls.clone();
    first_db.set_metric_callback(move |info| {
        first_observation.lock().unwrap().push(info.failed);
    });
    let mut second_db = db.clone();
    let second_observation = second_calls.clone();
    second_db.set_metric_callback(move |info| {
        second_observation.lock().unwrap().push(info.failed);
    });
    let first = AccountingJournalService::new(first_db);
    let second = AccountingJournalService::new(second_db);
    let unobserved = AccountingJournalService::new(db);
    tokio::join!(
        async {
            let batch = first
                .digital_key_journal_links(
                    context(tenant, "attribution-first"),
                    vec![receives[0].0],
                    vec![issues[0].0],
                )
                .await
                .unwrap();
            assert_eq!(batch.receives.len(), 1);
            assert_eq!(batch.issues.len(), 1);
            assert!(batch.receives[&receives[0].0].entries[0].id == receives[0].1);
            assert!(batch.issues[&issues[0].0].entries[0].id == issues[0].1);
        },
        async {
            for _ in 0..2 {
                let batch = second
                    .digital_key_journal_links(
                        context(tenant, "attribution-second"),
                        receives.iter().map(|(source, _)| *source).collect(),
                        issues.iter().map(|(source, _)| *source).collect(),
                    )
                    .await
                    .unwrap();
                assert_eq!(batch.receives.len(), PAGE);
                assert_eq!(batch.issues.len(), PAGE);
                for (links, targets) in [(&batch.receives, &receives), (&batch.issues, &issues)] {
                    for (source, journal) in targets {
                        let row = &links[source];
                        assert_eq!(row.entries.len(), 1);
                        assert!(row.entries[0].id == *journal);
                        assert!(!row.incomplete);
                    }
                }
            }
        },
        async {
            for _ in 0..3 {
                let batch = unobserved
                    .digital_key_journal_links(
                        context(other, "attribution-unobserved"),
                        vec![receives[0].0],
                        vec![issues[0].0],
                    )
                    .await
                    .unwrap();
                assert!(batch.receives[&receives[0].0].entries.is_empty());
                assert!(batch.issues[&issues[0].0].entries.is_empty());
            }
        },
    );
    let first = first_calls.lock().unwrap();
    let second = second_calls.lock().unwrap();
    assert_eq!(first.as_slice(), &[false], "first read attribution");
    assert_eq!(
        second.as_slice(),
        &[false, false],
        "second read attribution"
    );
    assert!(
        samples.lock().unwrap().is_empty(),
        "retired sequential observer received another read"
    );
    println!(
        "query-attribution: backend={backend} owner=accounting first_queries={} second_queries={} unobserved_reads=3 errors=0",
        first.len(),
        second.len()
    );
}
