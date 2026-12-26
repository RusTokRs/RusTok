use std::io::{Cursor, Write};

use axum::body::Bytes;
use rustok_core::MigrationSource;
use sea_orm::{ConnectOptions, ConnectionTrait, Database, DatabaseConnection};
use sea_orm_migration::SchemaManager;
use uuid::Uuid;

use crate::{
    DigitalKeyModule,
    dto::{ImportFormat, ImportQuery, Invoice, InvoiceLine, StockQuery},
    error::DigitalKeyError,
    ports::StockOperation,
    services::{Crypto, Vault, statement},
};

async fn setup() -> (DatabaseConnection, Vault, Uuid, Uuid) {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    db.execute_unprepared("PRAGMA foreign_keys = ON")
        .await
        .unwrap();
    setup_on(db).await
}

pub(crate) async fn setup_on(db: DatabaseConnection) -> (DatabaseConnection, Vault, Uuid, Uuid) {
    db.execute_unprepared("CREATE TABLE IF NOT EXISTS tenants (id UUID PRIMARY KEY NOT NULL)")
        .await
        .unwrap();
    let tenants = [Uuid::new_v4(), Uuid::new_v4()];
    for tenant in tenants {
        db.execute_raw(statement(
            &db,
            "INSERT INTO tenants (id) VALUES ($1)",
            [tenant.into()],
        ))
        .await
        .unwrap();
    }
    for migration in DigitalKeyModule.migrations() {
        migration.up(&SchemaManager::new(&db)).await.unwrap();
    }
    (
        db.clone(),
        Vault::new(db, Some(Crypto::for_test())),
        tenants[0],
        tenants[1],
    )
}

fn batch(id: Uuid, format: ImportFormat) -> ImportQuery {
    ImportQuery {
        id,
        format,
        source: "Supplier A".into(),
        pool: "GAME-1".into(),
        location: "Digital warehouse".into(),
        currency: "USD".into(),
        unit_cost: "1.25".into(),
    }
}

fn invoice(id: &str, quantity: i32) -> Invoice {
    Invoice {
        invoice_id: id.into(),
        invoice_number: format!("N{id}"),
        order_id: format!("O{id}"),
        store_id: "1".into(),
        paid_at: None,
        lines: vec![InvoiceLine {
            line_id: "1".into(),
            pool: "GAME-1".into(),
            quantity,
        }],
    }
}

fn stock() -> StockQuery {
    StockQuery {
        pool: "GAME-1".into(),
        from_ms: None,
        until_ms: None,
        offset: None,
    }
}

#[tokio::test]
async fn reveal_requires_a_persisted_disclosure_audit() {
    let (db, vault, tenant, _) = setup().await;
    let actor = Uuid::new_v4();
    vault
        .import(
            tenant,
            actor,
            batch(Uuid::new_v4(), ImportFormat::Csv),
            Bytes::from_static(b"product_key\nDEMO-KEY\n"),
        )
        .await
        .unwrap();
    let page = vault.units(tenant, Default::default()).await.unwrap();
    db.execute_unprepared(
        "CREATE TRIGGER suppress_key_disclosure BEFORE INSERT ON digital_key_unit_disclosures
         BEGIN SELECT RAISE(IGNORE); END",
    )
    .await
    .unwrap();

    assert!(matches!(
        vault.reveal_unit(tenant, actor, page.units[0].id).await,
        Err(DigitalKeyError::Storage)
    ));
}

#[tokio::test]
async fn intake_and_delivery_require_complete_persisted_evidence() {
    let (db, vault, tenant, _) = setup().await;
    let actor = Uuid::new_v4();
    let client = Uuid::new_v4();
    db.execute_unprepared(
        "CREATE TRIGGER suppress_line BEFORE INSERT ON digital_key_lines BEGIN SELECT RAISE(IGNORE); END",
    ).await.unwrap();
    assert!(matches!(
        vault.submit(tenant, client, invoice("B", 2), None).await,
        Err(DigitalKeyError::Storage)
    ));
    assert!(matches!(
        vault
            .receipt_for_external_invoice(tenant, client, "B")
            .await,
        Err(DigitalKeyError::NotFound)
    ));
    db.execute_unprepared("DROP TRIGGER suppress_line")
        .await
        .unwrap();
    let batch_id = Uuid::new_v4();
    vault
        .import(
            tenant,
            actor,
            batch(batch_id, ImportFormat::Csv),
            Bytes::from_static(b"product_key\nTEST-1\nTEST-2\n"),
        )
        .await
        .unwrap();
    let id = vault
        .submit(tenant, client, invoice("B", 2), None)
        .await
        .unwrap()
        .id;
    vault.approve(tenant, actor, id).await.unwrap();
    db.execute_unprepared(
        "CREATE TRIGGER suppress_disclosure BEFORE INSERT ON digital_key_disclosures BEGIN SELECT RAISE(IGNORE); END",
    ).await.unwrap();
    assert!(matches!(
        vault.disclose(tenant, actor, id).await,
        Err(DigitalKeyError::Storage)
    ));
    assert!(matches!(
        vault.prepare_delivery(tenant, client, id, false).await,
        Err(DigitalKeyError::Storage)
    ));
    assert!(
        vault
            .invoice(tenant, id)
            .await
            .unwrap()
            .delivery_started_at
            .is_none()
    );
    assert!(matches!(
        vault.acknowledge_delivery(tenant, client, id).await,
        Err(DigitalKeyError::Pending)
    ));
    db.execute_unprepared("DROP TRIGGER suppress_disclosure")
        .await
        .unwrap();
    assert_eq!(
        vault
            .prepare_delivery(tenant, client, id, false)
            .await
            .unwrap()
            .len(),
        2
    );
    db.execute_unprepared(
        "DELETE FROM digital_key_units WHERE id=(SELECT id FROM digital_key_units LIMIT 1)",
    )
    .await
    .unwrap();
    assert!(matches!(
        vault.disclose(tenant, actor, id).await,
        Err(DigitalKeyError::Storage)
    ));
    for (operation, document) in [
        (StockOperation::Issue, id),
        (StockOperation::Receive, batch_id),
    ] {
        assert!(matches!(
            vault.posting_amounts(tenant, operation, document).await,
            Err(DigitalKeyError::Storage)
        ));
    }
    let rejected = vault
        .submit(tenant, client, invoice("C", 1), None)
        .await
        .unwrap()
        .id;
    vault.reject(tenant, actor, rejected).await.unwrap();
    assert!(matches!(
        vault.disclose(tenant, actor, rejected).await,
        Err(DigitalKeyError::Conflict)
    ));
}

#[tokio::test]
async fn stock_stays_atomic_and_issued_keys_are_scoped() {
    let (db, vault, tenant, other_tenant) = setup().await;
    let actor = Uuid::new_v4();
    let client = Uuid::new_v4();
    let batch_id = Uuid::new_v4();
    let csv = Bytes::from_static(b"type,sku,product_key\nserial,GAME-1,001234\n");
    let intake = vault
        .submit(tenant, client, invoice("A", 2), Some("Magento"))
        .await
        .unwrap()
        .id;
    assert_eq!(
        vault
            .submit(tenant, client, invoice("A", 2), Some("Reconfigured"))
            .await
            .unwrap()
            .id,
        intake
    );
    assert_eq!(
        vault
            .invoice(tenant, intake)
            .await
            .unwrap()
            .sales_channel
            .as_deref(),
        Some("Magento")
    );
    assert!(matches!(
        vault.submit(tenant, client, invoice("A", 3), None).await,
        Err(DigitalKeyError::Conflict)
    ));
    vault
        .import(
            tenant,
            actor,
            batch(batch_id, ImportFormat::Csv),
            csv.clone(),
        )
        .await
        .unwrap();
    vault
        .import(
            tenant,
            actor,
            batch(batch_id, ImportFormat::Csv),
            csv.clone(),
        )
        .await
        .unwrap();
    assert!(matches!(
        vault
            .import(
                tenant,
                actor,
                batch(Uuid::new_v4(), ImportFormat::Csv),
                Bytes::from_static(b"product_key\n000000\n001234\n")
            )
            .await,
        Err(DigitalKeyError::Conflict)
    ));
    assert!(matches!(
        vault.approve(tenant, actor, intake).await,
        Err(DigitalKeyError::InsufficientStock)
    ));
    assert_eq!(vault.stock(tenant, stock()).await.unwrap()[0].available, 1);
    assert!(
        vault
            .invoice(tenant, intake)
            .await
            .unwrap()
            .approved_at
            .is_none()
    );
    assert!(matches!(
        vault.disclose(tenant, actor, intake).await,
        Err(DigitalKeyError::Pending)
    ));
    assert!(matches!(
        vault.approve(other_tenant, actor, intake).await,
        Err(DigitalKeyError::NotFound)
    ));

    vault
        .import(
            tenant,
            actor,
            batch(Uuid::new_v4(), ImportFormat::Xml),
            Bytes::from_static(b"<?xml version=\"1.0\"?><keys><key>0&amp;2</key></keys>"),
        )
        .await
        .unwrap();
    vault.approve(tenant, actor, intake).await.unwrap();
    vault.approve(tenant, actor, intake).await.unwrap();
    let mut keys: Vec<_> = vault
        .disclose(tenant, actor, intake)
        .await
        .unwrap()
        .into_iter()
        .map(|key| key.product_key)
        .collect();
    keys.sort();
    assert_eq!(keys, ["0&2", "001234"]);
    assert!(vault.stock(other_tenant, stock()).await.unwrap().is_empty());
    assert!(matches!(
        vault.disclose(other_tenant, actor, intake).await,
        Err(DigitalKeyError::NotFound)
    ));

    let stock = vault.stock(tenant, stock()).await.unwrap();
    assert_eq!(stock.len(), 2);
    assert!(
        stock
            .iter()
            .all(|row| row.available == 0 && row.issued_cost_in_period_minor == 125)
    );
    let audit = db
        .query_one_raw(statement(
            &db,
            "SELECT COUNT(*) AS n FROM digital_key_disclosures",
            [],
        ))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(audit.try_get_by::<i64, _>("n").unwrap(), 1);
    let sealed = db
        .query_one_raw(statement(
            &db,
            "SELECT ciphertext FROM digital_key_units WHERE batch_id=$1",
            [batch_id.into()],
        ))
        .await
        .unwrap()
        .unwrap();
    assert_ne!(
        sealed.try_get_by::<String, _>("ciphertext").unwrap(),
        "001234"
    );
}

#[tokio::test]
async fn excel_preserves_text_and_rejects_numbers_and_formulas() {
    let (_, vault, tenant, _) = setup().await;
    let actor = Uuid::new_v4();
    vault
        .import(
            tenant,
            actor,
            batch(Uuid::new_v4(), ImportFormat::Xlsx),
            xlsx(r#"<c r="A2" t="inlineStr"><is><t>007300</t></is></c>"#),
        )
        .await
        .unwrap();
    let oversized = format!(
        r#"<c r="A2" t="inlineStr"><is><t>{}</t></is></c>"#,
        "x".repeat(1025)
    );
    for cell in [
        oversized.as_str(),
        r#"<c r="A2"><v>007301</v></c>"#,
        r#"<c r="A2" t="str"><f>CONCAT("0",7)</f><v>07</v></c>"#,
    ] {
        assert!(matches!(
            vault
                .import(
                    tenant,
                    actor,
                    batch(Uuid::new_v4(), ImportFormat::Xlsx),
                    xlsx(cell)
                )
                .await,
            Err(DigitalKeyError::Invalid(_))
        ));
    }
    assert!(matches!(
        vault
            .import(
                tenant,
                actor,
                batch(Uuid::new_v4(), ImportFormat::Xml),
                Bytes::from_static(
                    b"<!DOCTYPE keys [<!ENTITY x 'test'>]><keys><key>&x;</key></keys>"
                )
            )
            .await,
        Err(DigitalKeyError::Invalid(_))
    ));
    let receipt = vault
        .submit(tenant, Uuid::new_v4(), invoice("B", 1), None)
        .await
        .unwrap()
        .id;
    vault.approve(tenant, actor, receipt).await.unwrap();
    let inventory = vault
        .units(tenant, crate::dto::UnitsQuery::default())
        .await
        .unwrap();
    let sale = inventory.units[0].sale.as_ref().unwrap();
    assert_eq!(sale.channel, None);
    assert_eq!(sale.order_id, "OB");
    assert_eq!(sale.receipt_id, receipt);
    assert_eq!(sale.invoice_id, "B");
    assert_eq!(sale.line_id, "1");
    assert_eq!(
        vault.disclose(tenant, actor, receipt).await.unwrap()[0].product_key,
        "007300"
    );
}

#[tokio::test]
async fn magento_gets_only_its_assigned_keys_until_acknowledgement() {
    let (_, vault, tenant, other_tenant) = setup().await;
    let actor = Uuid::new_v4();
    let client = Uuid::new_v4();
    let receipt = vault
        .submit(tenant, client, invoice("M", 1), None)
        .await
        .unwrap()
        .id;
    let foreign_client = Uuid::new_v4();
    assert!(matches!(
        vault
            .prepare_delivery(tenant, foreign_client, receipt, true)
            .await,
        Err(DigitalKeyError::NotFound)
    ));
    assert!(matches!(
        vault
            .prepare_delivery(other_tenant, client, receipt, true)
            .await,
        Err(DigitalKeyError::NotFound)
    ));
    assert!(matches!(
        vault.prepare_delivery(tenant, client, receipt, false).await,
        Err(DigitalKeyError::Pending)
    ));
    assert!(matches!(
        vault.prepare_delivery(tenant, client, receipt, true).await,
        Err(DigitalKeyError::InsufficientStock)
    ));

    vault
        .import(
            tenant,
            actor,
            batch(Uuid::new_v4(), ImportFormat::Csv),
            Bytes::from_static(
                b"product_key
009000
",
            ),
        )
        .await
        .unwrap();
    let pools = ["GAME-1".to_string(), "UNUSED".to_string()]
        .into_iter()
        .collect();
    let available = vault.availability(tenant, pools).await.unwrap();
    assert_eq!(available["GAME-1"], 1);
    assert_eq!(available["UNUSED"], 0);
    vault.approve(tenant, actor, receipt).await.unwrap();
    assert!(matches!(
        vault.acknowledge_delivery(tenant, client, receipt).await,
        Err(DigitalKeyError::Pending)
    ));
    for _ in 0..2 {
        let keys = vault
            .prepare_delivery(tenant, client, receipt, false)
            .await
            .unwrap();
        assert_eq!(keys[0].product_key, "009000");
    }
    for _ in 0..2 {
        assert_eq!(
            vault
                .acknowledge_delivery(tenant, client, receipt)
                .await
                .unwrap()
                .id,
            receipt
        );
    }
    assert!(matches!(
        vault.prepare_delivery(tenant, client, receipt, true).await,
        Err(DigitalKeyError::Conflict)
    ));
    let detail = vault.invoice(tenant, receipt).await.unwrap();
    assert!(detail.delivered_at.is_some());
    assert_eq!(detail.allocations[0].unit_cost_minor, 125);
}

#[tokio::test]
#[ignore = "requires an empty, disposable PostgreSQL database"]
async fn postgres_competing_invoices_allocate_distinct_keys() {
    let url = std::env::var("RUSTOK_DIGITAL_KEYS_TEST_DATABASE_URL").unwrap();
    let admin = Database::connect(&url).await.unwrap();
    let schema = format!("digital_key_test_{}", Uuid::new_v4().simple());
    admin
        .execute_unprepared(&format!("CREATE SCHEMA {schema}"))
        .await
        .unwrap();
    let mut options = ConnectOptions::new(url);
    options.set_schema_search_path(&schema);
    let db = Database::connect(options.clone()).await.unwrap();
    let (_, vault, tenant, _) = setup_on(db).await;
    let independent = Vault::new(
        Database::connect(options).await.unwrap(),
        Some(Crypto::for_test()),
    );
    let actor = Uuid::new_v4();
    let client = Uuid::new_v4();
    let batch_id = Uuid::new_v4();
    vault
        .import(
            tenant,
            actor,
            batch(batch_id, ImportFormat::Csv),
            Bytes::from_static(b"product_key\nPG-DEMO-1\nPG-DEMO-2\n"),
        )
        .await
        .unwrap();
    let first = vault
        .submit(tenant, client, invoice("PG-1", 1), None)
        .await
        .unwrap()
        .id;
    let second = vault
        .submit(tenant, client, invoice("PG-2", 1), None)
        .await
        .unwrap()
        .id;
    assert_eq!(
        independent
            .receipt_for_external_invoice(tenant, client, "PG-1")
            .await
            .unwrap()
            .id,
        first
    );
    let (a, b) = tokio::join!(
        vault.approve(tenant, actor, first),
        independent.approve(tenant, actor, second)
    );
    a.unwrap();
    b.unwrap();
    let a = vault.disclose(tenant, actor, first).await.unwrap();
    let b = independent.disclose(tenant, actor, second).await.unwrap();
    assert_ne!(a[0].product_key, b[0].product_key);
    assert_eq!(vault.stock(tenant, stock()).await.unwrap()[0].available, 0);
    let rows = vault
        .pool_report(
            tenant,
            client,
            &invoice("PG-1", 1).store_id,
            &std::collections::BTreeSet::from([stock().pool, "EMPTY".to_owned()]),
            crate::dto::PoolReportQuery {
                from_ms: None,
                until_ms: None,
            },
        )
        .await
        .unwrap();
    let pool = rows.iter().find(|row| row.pool == stock().pool).unwrap();
    assert_eq!((pool.received, pool.sold, pool.available), (2, 2, 0));
    let empty = rows.iter().find(|row| row.pool == "EMPTY").unwrap();
    assert_eq!((empty.received, empty.sold, empty.available), (0, 0, 0));
    assert_eq!(
        vault
            .posting_amounts(tenant, StockOperation::Receive, batch_id)
            .await
            .unwrap()["USD"],
        250
    );
    assert_eq!(
        vault
            .posting_amounts(tenant, StockOperation::Issue, first)
            .await
            .unwrap()["USD"],
        125
    );
    admin
        .execute_unprepared(&format!("DROP SCHEMA {schema} CASCADE"))
        .await
        .unwrap();
}

pub(crate) fn xlsx(cell: &str) -> Bytes {
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let files = [
        ("[Content_Types].xml", r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/><Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/></Types>"#.to_string()),
        ("_rels/.rels", r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/></Relationships>"#.to_string()),
        ("xl/workbook.xml", r#"<workbook xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="Keys" sheetId="1" r:id="rId1"/></sheets></workbook>"#.to_string()),
        ("xl/_rels/workbook.xml.rels", r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/></Relationships>"#.to_string()),
        ("xl/worksheets/sheet1.xml", format!(r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>product_key</t></is></c></row><row r="2">{cell}</row></sheetData></worksheet>"#)),
    ];
    for (name, data) in files {
        writer
            .start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        writer.write_all(data.as_bytes()).unwrap();
    }
    Bytes::from(writer.finish().unwrap().into_inner())
}

struct TestPostingSetting;

#[async_trait::async_trait]
impl rustok_api::StaticModuleSettingsTransactionReader for TestPostingSetting {
    async fn settings_in_tx(
        &self,
        _: &sea_orm::DatabaseTransaction,
        _: Uuid,
        slug: &str,
    ) -> Result<Option<rustok_api::StaticModuleSettingsSnapshot>, rustok_api::PortError> {
        assert_eq!(slug, "digital_key");
        Ok(Some(rustok_api::StaticModuleSettingsSnapshot {
            enabled: None,
            settings: serde_json::json!({"auto_post_stock": true}),
        }))
    }
}

#[tokio::test]
async fn opted_stock_and_posting_intent_commit_together() {
    let (db, vault, tenant, _) = setup().await;
    let vault = vault.with_posting_settings(Some(
        rustok_api::SharedStaticModuleSettingsTransactionReader(std::sync::Arc::new(
            TestPostingSetting,
        )),
    ));
    let operator = Uuid::new_v4();
    let batch_id = Uuid::new_v4();
    let input = || batch(batch_id, ImportFormat::Csv);
    let csv = || {
        Bytes::from_static(
            b"product_key
FIXTURE-KEY
",
        )
    };
    db.execute_unprepared(
        "CREATE TRIGGER reject_test_intent BEFORE INSERT ON digital_key_posting_queue
         BEGIN SELECT RAISE(ABORT, 'fixture rejected stock intent'); END",
    )
    .await
    .unwrap();
    assert!(matches!(
        vault.import(tenant, operator, input(), csv()).await,
        Err(DigitalKeyError::Storage)
    ));
    assert!(
        vault
            .units(tenant, Default::default())
            .await
            .unwrap()
            .units
            .is_empty()
    );
    db.execute_unprepared("DROP TRIGGER reject_test_intent")
        .await
        .unwrap();
    assert_eq!(
        vault
            .import(tenant, operator, input(), csv())
            .await
            .unwrap()
            .id,
        batch_id
    );
    assert_eq!(
        vault
            .import(tenant, operator, input(), csv())
            .await
            .unwrap()
            .id,
        batch_id
    );

    let client = Uuid::new_v4();
    let order = vault
        .submit(tenant, client, invoice("pending-auto", 1), None)
        .await
        .unwrap()
        .id;
    db.execute_unprepared(
        "CREATE TRIGGER reject_test_issue BEFORE INSERT ON digital_key_posting_queue
         WHEN NEW.operation='issue'
         BEGIN SELECT RAISE(ABORT, 'fixture rejected issue intent'); END",
    )
    .await
    .unwrap();
    assert!(matches!(
        vault.approve(tenant, operator, order).await,
        Err(DigitalKeyError::Storage)
    ));
    assert!(
        vault.units(tenant, Default::default()).await.unwrap().units[0]
            .issued_at
            .is_none()
    );
    db.execute_unprepared("DROP TRIGGER reject_test_issue")
        .await
        .unwrap();
    // In the bridge path the client identifies the service, not a human initiator.
    vault
        .prepare_delivery(tenant, client, order, true)
        .await
        .unwrap();

    let rows = db.query_all_raw(statement(&db,
        "SELECT operation,document_id,initiated_by FROM digital_key_posting_queue WHERE tenant_id=$1 ORDER BY operation",
        [tenant.into()],
    )).await.unwrap();
    assert_eq!(rows.len(), 2);
    for (row, operation, document, actor) in [
        (&rows[0], "issue", order, None),
        (&rows[1], "receive", batch_id, Some(operator)),
    ] {
        assert_eq!(row.try_get_by::<String, _>("operation").unwrap(), operation);
        assert_eq!(row.try_get_by::<Uuid, _>("document_id").unwrap(), document);
        assert_eq!(
            row.try_get_by::<Option<Uuid>, _>("initiated_by").unwrap(),
            actor
        );
    }
}

#[tokio::test]
async fn financial_evidence_is_tied_to_one_line_and_refunds_cannot_overspend_it() {
    check_financial_evidence(setup().await).await;
}

#[tokio::test]
#[ignore = "requires an empty, disposable PostgreSQL database"]
async fn postgres_financial_evidence_is_tied_to_one_line_and_refunds_cannot_overspend_it() {
    let url = std::env::var("RUSTOK_DIGITAL_KEYS_TEST_DATABASE_URL")
        .expect("disposable PostgreSQL required");
    let db = Database::connect(url).await.unwrap();
    assert_eq!(db.get_database_backend(), sea_orm::DbBackend::Postgres);
    check_financial_evidence(setup_on(db).await).await;
}

async fn check_financial_evidence(
    (db, vault, tenant, other): (DatabaseConnection, Vault, Uuid, Uuid),
) {
    use crate::services::financial_evidence::{
        FinancialEvidence, FinancialEvidenceQuery, FinancialKind,
    };
    let client = Uuid::new_v4();
    let now = chrono::Utc::now().timestamp_millis();
    let mut request = invoice("mixed", 2);
    request.lines.push(InvoiceLine {
        line_id: "2".into(),
        pool: "GAME-2".into(),
        quantity: 1,
    });
    let receipt = vault
        .submit(tenant, client, request, None)
        .await
        .unwrap()
        .id;
    let capture = FinancialEvidence {
        kind: FinancialKind::Capture,
        line_id: "1".into(),
        source_event: "capture-1".into(),
        source_line: "invoice-item-1".into(),
        occurred_at: now,
        currency: " usd ".into(),
        amount_minor: 100,
        quantity: Some(2),
        capture_id: None,
    };
    let record = |evidence| vault.record_financial_evidence(tenant, client, "1", receipt, evidence);
    assert!(
        matches!(
            record(capture.clone()).await,
            Err(DigitalKeyError::Conflict)
        ),
        "unpaid receipt"
    );
    let mut paid = invoice("mixed", 2);
    paid.lines.push(InvoiceLine {
        line_id: "2".into(),
        pool: "GAME-2".into(),
        quantity: 1,
    });
    paid.paid_at = Some(now);
    assert_eq!(
        vault.submit(tenant, client, paid, None).await.unwrap().id,
        receipt
    );
    for (actor_tenant, actor_client, store) in [
        (other, client, "1"),
        (tenant, Uuid::new_v4(), "1"),
        (tenant, client, "wrong"),
    ] {
        assert!(matches!(
            vault
                .record_financial_evidence(
                    actor_tenant,
                    actor_client,
                    store,
                    receipt,
                    capture.clone()
                )
                .await,
            Err(DigitalKeyError::NotFound)
        ));
    }
    assert!(matches!(
        record(FinancialEvidence {
            quantity: Some(1),
            ..capture.clone()
        })
        .await,
        Err(DigitalKeyError::Conflict)
    ));
    let capture_id = record(capture.clone()).await.unwrap();
    assert_eq!(
        record(FinancialEvidence {
            currency: "USD".into(),
            ..capture.clone()
        })
        .await
        .unwrap(),
        capture_id
    );
    assert!(matches!(
        record(FinancialEvidence {
            amount_minor: 101,
            ..capture.clone()
        })
        .await,
        Err(DigitalKeyError::Conflict)
    ));
    assert!(matches!(
        record(FinancialEvidence {
            source_event: "another-capture".into(),
            ..capture.clone()
        })
        .await,
        Err(DigitalKeyError::Conflict)
    ));
    let other_line = record(FinancialEvidence {
        line_id: "2".into(),
        source_line: "invoice-item-2".into(),
        quantity: Some(1),
        amount_minor: 900,
        ..capture.clone()
    })
    .await
    .unwrap();
    assert_ne!(other_line, capture_id);
    let refund = FinancialEvidence {
        kind: FinancialKind::Refund,
        source_event: "refund-1".into(),
        source_line: "memo-item-1".into(),
        currency: "USD".into(),
        amount_minor: 60,
        quantity: None,
        capture_id: Some(capture_id),
        ..capture.clone()
    };
    for invalid in [
        FinancialEvidence {
            capture_id: Some(other_line),
            ..refund.clone()
        },
        FinancialEvidence {
            currency: "EUR".into(),
            ..refund.clone()
        },
        FinancialEvidence {
            occurred_at: now - 1,
            ..refund.clone()
        },
    ] {
        assert!(matches!(
            record(invalid).await,
            Err(DigitalKeyError::Conflict)
        ));
    }
    let refund_two = FinancialEvidence {
        source_event: "refund-2".into(),
        ..refund.clone()
    };
    let (a, b) = if db.get_database_backend() == sea_orm::DbBackend::Postgres {
        tokio::join!(record(refund.clone()), record(refund_two.clone()))
    } else {
        (
            record(refund.clone()).await,
            record(refund_two.clone()).await,
        )
    };
    let (recorded, losing, refund_id) = match (a, b) {
        (Ok(id), Err(DigitalKeyError::Conflict)) => (refund, refund_two, id),
        (Err(DigitalKeyError::Conflict), Ok(id)) => (refund_two, refund, id),
        other => panic!("expected exactly one 60-minor-unit refund: {other:?}"),
    };
    assert_eq!(record(recorded.clone()).await.unwrap(), refund_id);
    assert_eq!(
        vault
            .read_financial_evidence(tenant, receipt, capture_id)
            .await
            .unwrap()
            .refunded_minor,
        60
    );
    record(FinancialEvidence {
        amount_minor: 40,
        ..losing
    })
    .await
    .unwrap();
    assert!(matches!(
        record(FinancialEvidence {
            source_event: "refund-overflow".into(),
            amount_minor: 1,
            ..recorded
        })
        .await,
        Err(DigitalKeyError::Conflict)
    ));
    assert_eq!(
        vault
            .read_financial_evidence(tenant, receipt, capture_id)
            .await
            .unwrap()
            .refunded_minor,
        100
    );
    assert_eq!(
        vault
            .read_financial_evidence(tenant, receipt, other_line)
            .await
            .unwrap()
            .refunded_minor,
        0
    );
    assert!(matches!(
        vault
            .read_financial_evidence(other, receipt, capture_id)
            .await,
        Err(DigitalKeyError::NotFound)
    ));
    let first = vault
        .list_financial_evidence(
            tenant,
            receipt,
            FinancialEvidenceQuery {
                before_id: None,
                limit: Some(2),
            },
        )
        .await
        .unwrap();
    let next = vault
        .list_financial_evidence(
            tenant,
            receipt,
            FinancialEvidenceQuery {
                before_id: first.next_before_id,
                limit: Some(2),
            },
        )
        .await
        .unwrap();
    assert_eq!(first.facts.len(), 2);
    assert_eq!(next.facts.len(), 2);
    assert!(next.next_before_id.is_none());
    assert!(
        first
            .facts
            .iter()
            .all(|row| row.recorded_at >= now && next.facts.iter().all(|old| old.id != row.id))
    );
    assert!(
        vault
            .list_financial_evidence(other, receipt, Default::default())
            .await
            .unwrap()
            .facts
            .is_empty()
    );
    let row = db
        .query_one_raw(statement(
            &db,
            "SELECT COUNT(*) AS count FROM digital_key_posting_queue",
            [],
        ))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.try_get_by::<i64, _>("count").unwrap(), 0);
}

#[tokio::test]
async fn settlement_reconciles_exactly_one_confirmed_capture_allocation() {
    check_settlement(setup().await).await;
}

#[tokio::test]
#[ignore = "requires an empty, disposable PostgreSQL database"]
async fn postgres_settlement_reconciles_exactly_one_confirmed_capture_allocation() {
    let url = std::env::var("RUSTOK_DIGITAL_KEYS_TEST_DATABASE_URL")
        .expect("disposable PostgreSQL required");
    let db = Database::connect(url).await.unwrap();
    assert_eq!(db.get_database_backend(), sea_orm::DbBackend::Postgres);
    check_settlement(setup_on(db).await).await;
}

async fn check_settlement((db, vault, tenant, other): (DatabaseConnection, Vault, Uuid, Uuid)) {
    use crate::services::{
        financial_evidence::{FinancialEvidence, FinancialKind},
        settlements::SettlementEvidence,
    };

    let client = Uuid::new_v4();
    let now = chrono::Utc::now().timestamp_millis();
    let mut paid = invoice("settlement", 1);
    paid.paid_at = Some(now);
    paid.lines.extend(["2", "3"].map(|line| InvoiceLine {
        line_id: line.into(),
        pool: "GAME-1".into(),
        quantity: 1,
    }));
    let receipt = vault.submit(tenant, client, paid, None).await.unwrap().id;
    let capture = |line: &'static str| {
        vault.record_financial_evidence(
            tenant,
            client,
            "1",
            receipt,
            FinancialEvidence {
                kind: FinancialKind::Capture,
                line_id: line.into(),
                source_event: "payment-1".into(),
                source_line: line.into(),
                occurred_at: now,
                currency: "USD".into(),
                amount_minor: 100,
                quantity: Some(1),
                capture_id: None,
            },
        )
    };
    let first = capture("1").await.unwrap();
    let second = capture("2").await.unwrap();
    let third = capture("3").await.unwrap();
    let refund_id = vault
        .record_financial_evidence(
            tenant,
            client,
            "1",
            receipt,
            FinancialEvidence {
                kind: FinancialKind::Refund,
                line_id: "1".into(),
                source_event: "refund-1".into(),
                source_line: "1".into(),
                occurred_at: now + 2,
                currency: "USD".into(),
                amount_minor: 10,
                quantity: None,
                capture_id: Some(first),
            },
        )
        .await
        .unwrap();
    let evidence = SettlementEvidence {
        payout_id: "statement-34".into(),
        payout_line: "1".into(),
        settled_at: now + 1,
        currency: " usd ".into(),
        gross_minor: 100,
        provider_fee_minor: 5,
        marketplace_fee_minor: 6,
        net_minor: 89,
    };
    let post = |capture, evidence| {
        vault.record_settlement(tenant, client, "1", receipt, capture, evidence)
    };
    for invalid in [
        SettlementEvidence {
            net_minor: 90,
            ..evidence.clone()
        },
        SettlementEvidence {
            provider_fee_minor: -1,
            ..evidence.clone()
        },
        SettlementEvidence {
            provider_fee_minor: i64::MAX,
            ..evidence.clone()
        },
        SettlementEvidence {
            settled_at: now + 400_000,
            ..evidence.clone()
        },
    ] {
        assert!(matches!(
            post(first, invalid).await,
            Err(DigitalKeyError::Invalid(_))
        ));
    }
    for incompatible in [
        SettlementEvidence {
            gross_minor: 99,
            net_minor: 88,
            ..evidence.clone()
        },
        SettlementEvidence {
            currency: "EUR".into(),
            ..evidence.clone()
        },
        SettlementEvidence {
            settled_at: now - 1,
            ..evidence.clone()
        },
    ] {
        assert!(matches!(
            post(first, incompatible).await,
            Err(DigitalKeyError::Conflict)
        ));
    }
    for (scope_tenant, scope_client, store, invoice) in [
        (other, client, "1", receipt),
        (tenant, Uuid::new_v4(), "1", receipt),
        (tenant, client, "wrong", receipt),
        (tenant, client, "1", Uuid::new_v4()),
    ] {
        assert!(matches!(
            vault
                .record_settlement(
                    scope_tenant,
                    scope_client,
                    store,
                    invoice,
                    first,
                    evidence.clone()
                )
                .await,
            Err(DigitalKeyError::NotFound)
        ));
    }
    assert!(matches!(
        vault.read_settlement(tenant, receipt, first).await,
        Err(DigitalKeyError::NotFound)
    ));
    let postgres = db.get_database_backend() == sea_orm::DbBackend::Postgres;
    assert!(matches!(
        post(refund_id, evidence.clone()).await,
        Err(DigitalKeyError::NotFound)
    ));
    let accepted = if postgres {
        let (a, b) = tokio::join!(post(first, evidence.clone()), post(first, evidence.clone()));
        let accepted = a.unwrap();
        assert_eq!(accepted, b.unwrap());
        accepted
    } else {
        post(first, evidence.clone()).await.unwrap()
    };
    assert_eq!(accepted.evidence.currency, "USD");
    assert_eq!(accepted.evidence.net_minor, 89);
    assert_eq!(accepted, post(first, evidence.clone()).await.unwrap());
    assert_eq!(
        accepted,
        vault.read_settlement(tenant, receipt, first).await.unwrap()
    );
    assert!(matches!(
        vault.read_settlement(other, receipt, first).await,
        Err(DigitalKeyError::NotFound)
    ));
    assert!(matches!(
        post(
            first,
            SettlementEvidence {
                payout_id: "another-payout".into(),
                ..evidence.clone()
            }
        )
        .await,
        Err(DigitalKeyError::Conflict)
    ));
    assert!(matches!(
        post(
            first,
            SettlementEvidence {
                provider_fee_minor: 6,
                net_minor: 88,
                ..evidence.clone()
            }
        )
        .await,
        Err(DigitalKeyError::Conflict)
    ));
    assert!(matches!(
        post(second, evidence.clone()).await,
        Err(DigitalKeyError::Conflict)
    ));

    // A real batch can include distinct source lines, but one source line
    // cannot be assigned to two different captures, even concurrently.
    let shared_line = SettlementEvidence {
        payout_line: "2".into(),
        ..evidence.clone()
    };
    let a = post(second, shared_line.clone());
    let b = post(third, shared_line);
    let (a, b) = if postgres {
        tokio::join!(a, b)
    } else {
        (a.await, b.await)
    };
    let rejected = match (a, b) {
        (Ok(_), Err(DigitalKeyError::Conflict)) => third,
        (Err(DigitalKeyError::Conflict), Ok(_)) => second,
        _ => panic!("a source line must have exactly one capture"),
    };
    assert!(matches!(
        vault.read_settlement(tenant, receipt, rejected).await,
        Err(DigitalKeyError::NotFound)
    ));
    post(
        rejected,
        SettlementEvidence {
            payout_line: "3".into(),
            ..evidence
        },
    )
    .await
    .unwrap();

    let jobs = db
        .query_one_raw(statement(
            &db,
            "SELECT COUNT(*) AS n FROM digital_key_posting_queue",
            [],
        ))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(jobs.try_get_by::<i64, _>("n").unwrap(), 0);
}

#[tokio::test]
async fn chargeback_and_refund_share_the_captured_principal() {
    check_chargebacks(setup().await).await;
}

#[tokio::test]
#[ignore = "requires an empty, disposable PostgreSQL database"]
async fn postgres_chargeback_and_refund_share_the_captured_principal() {
    let url = std::env::var("RUSTOK_DIGITAL_KEYS_TEST_DATABASE_URL")
        .expect("disposable PostgreSQL required");
    let db = Database::connect(url).await.unwrap();
    assert_eq!(db.get_database_backend(), sea_orm::DbBackend::Postgres);
    check_chargebacks(setup_on(db).await).await;
}

async fn check_chargebacks((db, vault, tenant, other): (DatabaseConnection, Vault, Uuid, Uuid)) {
    use crate::services::{
        chargebacks::ConfirmedChargeback,
        financial_evidence::{FinancialEvidence, FinancialKind},
    };

    let client = Uuid::new_v4();
    let now = chrono::Utc::now().timestamp_millis();
    let mut paid = invoice("chargebacks", 1);
    paid.paid_at = Some(now);
    paid.lines.push(InvoiceLine {
        line_id: "2".into(),
        pool: "GAME-2".into(),
        quantity: 1,
    });
    let receipt = vault.submit(tenant, client, paid, None).await.unwrap().id;
    let capture = |line: &'static str| {
        vault.record_financial_evidence(
            tenant,
            client,
            "1",
            receipt,
            FinancialEvidence {
                kind: FinancialKind::Capture,
                line_id: line.into(),
                source_event: "payment-1".into(),
                source_line: line.into(),
                occurred_at: now,
                currency: "USD".into(),
                amount_minor: 100,
                quantity: Some(1),
                capture_id: None,
            },
        )
    };
    let first = capture("1").await.unwrap();
    let second = capture("2").await.unwrap();
    let cb = ConfirmedChargeback {
        dispute_id: "dispute-1".into(),
        source_line: "digital-1".into(),
        debited_at: now + 1,
        currency: " usd ".into(),
        principal_minor: 65,
    };
    let post = |capture, evidence| {
        vault.record_chargeback(tenant, client, "1", receipt, capture, evidence)
    };
    let refund = |amount_minor| {
        vault.record_financial_evidence(
            tenant,
            client,
            "1",
            receipt,
            FinancialEvidence {
                kind: FinancialKind::Refund,
                line_id: "1".into(),
                source_event: "refund-1".into(),
                source_line: "digital-1".into(),
                occurred_at: now + 2,
                currency: "USD".into(),
                amount_minor,
                quantity: None,
                capture_id: Some(first),
            },
        )
    };
    for (scope_tenant, scope_client, store, invoice) in [
        (other, client, "1", receipt),
        (tenant, Uuid::new_v4(), "1", receipt),
        (tenant, client, "wrong", receipt),
        (tenant, client, "1", Uuid::new_v4()),
    ] {
        assert!(matches!(
            vault
                .record_chargeback(
                    scope_tenant,
                    scope_client,
                    store,
                    invoice,
                    first,
                    cb.clone()
                )
                .await,
            Err(DigitalKeyError::NotFound)
        ));
    }
    for incompatible in [
        ConfirmedChargeback {
            currency: "EUR".into(),
            ..cb.clone()
        },
        ConfirmedChargeback {
            debited_at: now - 1,
            ..cb.clone()
        },
        ConfirmedChargeback {
            principal_minor: i64::MAX,
            ..cb.clone()
        },
    ] {
        assert!(matches!(
            post(first, incompatible).await,
            Err(DigitalKeyError::Conflict)
        ));
    }
    let postgres = db.get_database_backend() == sea_orm::DbBackend::Postgres;
    let (a, b) = if postgres {
        tokio::join!(post(first, cb.clone()), refund(65))
    } else {
        (post(first, cb.clone()).await, refund(65).await)
    };
    let accepted = match (a, b) {
        (Ok(accepted), Err(DigitalKeyError::Conflict)) => {
            refund(35).await.unwrap();
            accepted
        }
        (Err(DigitalKeyError::Conflict), Ok(_)) => post(
            first,
            ConfirmedChargeback {
                principal_minor: 35,
                ..cb.clone()
            },
        )
        .await
        .unwrap(),
        results => panic!("a refund and chargeback cannot both consume 65 of 100: {results:?}"),
    };
    let capture = vault
        .read_financial_evidence(tenant, receipt, first)
        .await
        .unwrap();
    assert_eq!(capture.charged_back_minor + capture.refunded_minor, 100);
    assert_eq!(
        capture.charged_back_minor,
        accepted.evidence.principal_minor
    );
    assert_eq!(accepted.evidence.currency, "USD");
    assert_eq!(
        accepted,
        post(first, accepted.evidence.clone()).await.unwrap()
    );
    assert_eq!(
        accepted,
        vault
            .read_chargeback(tenant, receipt, first, accepted.id)
            .await
            .unwrap()
    );
    assert!(matches!(
        vault
            .read_chargeback(other, receipt, first, accepted.id)
            .await,
        Err(DigitalKeyError::NotFound)
    ));
    assert!(matches!(
        vault
            .read_chargeback(tenant, receipt, second, accepted.id)
            .await,
        Err(DigitalKeyError::NotFound)
    ));
    assert!(matches!(
        post(second, accepted.evidence.clone()).await,
        Err(DigitalKeyError::Conflict)
    ));
    assert!(matches!(
        post(
            first,
            ConfirmedChargeback {
                dispute_id: "another".into(),
                principal_minor: 1,
                ..cb.clone()
            }
        )
        .await,
        Err(DigitalKeyError::Conflict)
    ));
    let next_line = ConfirmedChargeback {
        source_line: "digital-2".into(),
        principal_minor: 40,
        ..cb
    };
    let next = if postgres {
        let (a, b) = tokio::join!(
            post(second, next_line.clone()),
            post(second, next_line.clone())
        );
        let a = a.unwrap();
        assert_eq!(a, b.unwrap());
        a
    } else {
        post(second, next_line.clone()).await.unwrap()
    };
    assert!(matches!(
        post(
            second,
            ConfirmedChargeback {
                source_line: "changed".into(),
                ..next_line.clone()
            }
        )
        .await,
        Err(DigitalKeyError::Conflict)
    ));
    assert!(matches!(
        post(
            second,
            ConfirmedChargeback {
                principal_minor: 50,
                ..next_line
            }
        )
        .await,
        Err(DigitalKeyError::Conflict)
    ));
    assert_eq!(
        next,
        vault
            .read_chargeback(tenant, receipt, second, next.id)
            .await
            .unwrap()
    );
    let row = db
        .query_one_raw(statement(
            &db,
            "SELECT (SELECT COUNT(*) FROM digital_key_chargebacks) AS facts,
                (SELECT COUNT(*) FROM digital_key_posting_queue) AS jobs",
            [],
        ))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.try_get_by::<i64, _>("facts").unwrap(), 2);
    check_chargeback_recoveries(
        &db,
        &vault,
        tenant,
        other,
        client,
        receipt,
        (first, accepted.id),
        (second, next.id),
        now,
    )
    .await;
    assert_eq!(row.try_get_by::<i64, _>("jobs").unwrap(), 0);
}

#[allow(clippy::too_many_arguments)]
async fn check_chargeback_recoveries(
    db: &DatabaseConnection,
    vault: &Vault,
    tenant: Uuid,
    other: Uuid,
    client: Uuid,
    invoice: Uuid,
    other_debit: (Uuid, Uuid),
    debit: (Uuid, Uuid),
    now: i64,
) {
    use crate::services::chargeback_recoveries::ConfirmedRecovery;
    let recovery = ConfirmedRecovery {
        source_event: "credit-10".into(),
        source_line: "digital-2".into(),
        credited_at: now + 5,
        currency: " usd ".into(),
        principal_minor: 25,
    };
    let post = |parent, evidence| {
        vault.record_chargeback_recovery(tenant, client, "1", invoice, parent, evidence)
    };
    for (scope_tenant, scope_client, store, scoped_invoice, parent) in [
        (other, client, "1", invoice, debit),
        (tenant, Uuid::new_v4(), "1", invoice, debit),
        (tenant, client, "other-store", invoice, debit),
        (tenant, client, "1", Uuid::new_v4(), debit),
        (tenant, client, "1", invoice, (other_debit.0, debit.1)),
    ] {
        assert!(matches!(
            vault
                .record_chargeback_recovery(
                    scope_tenant,
                    scope_client,
                    store,
                    scoped_invoice,
                    parent,
                    recovery.clone()
                )
                .await,
            Err(DigitalKeyError::NotFound)
        ));
    }
    for incompatible in [
        ConfirmedRecovery {
            currency: "EUR".into(),
            ..recovery.clone()
        },
        ConfirmedRecovery {
            credited_at: now,
            ..recovery.clone()
        },
        ConfirmedRecovery {
            principal_minor: 41,
            ..recovery.clone()
        },
    ] {
        assert!(matches!(
            post(debit, incompatible).await,
            Err(DigitalKeyError::Conflict)
        ));
    }
    let competing = ConfirmedRecovery {
        source_event: "credit-11".into(),
        ..recovery.clone()
    };
    let (a, b) = if db.get_database_backend() == sea_orm::DbBackend::Postgres {
        tokio::join!(
            post(debit, recovery.clone()),
            post(debit, competing.clone())
        )
    } else {
        (
            post(debit, recovery.clone()).await,
            post(debit, competing.clone()).await,
        )
    };
    let (accepted, rejected) = match (a, b) {
        (Ok(accepted), Err(DigitalKeyError::Conflict)) => (accepted, competing),
        (Err(DigitalKeyError::Conflict), Ok(accepted)) => (accepted, recovery),
        other => panic!("exactly one credit may consume 25 of the original 40: {other:?}"),
    };
    assert_eq!(accepted.evidence.currency, "USD");
    assert_eq!(
        accepted,
        post(debit, accepted.evidence.clone()).await.unwrap()
    );
    assert!(matches!(
        post(other_debit, accepted.evidence.clone()).await,
        Err(DigitalKeyError::Conflict)
    ));
    assert!(matches!(
        post(
            debit,
            ConfirmedRecovery {
                principal_minor: 24,
                ..accepted.evidence.clone()
            }
        )
        .await,
        Err(DigitalKeyError::Conflict)
    ));
    assert_eq!(
        accepted,
        vault
            .read_chargeback_recovery(tenant, invoice, debit.0, debit.1, accepted.id)
            .await
            .unwrap()
    );
    assert!(matches!(
        vault
            .read_chargeback_recovery(other, invoice, debit.0, debit.1, accepted.id)
            .await,
        Err(DigitalKeyError::NotFound)
    ));
    let remainder = post(
        debit,
        ConfirmedRecovery {
            principal_minor: 15,
            ..rejected
        },
    )
    .await
    .unwrap();
    assert_eq!(remainder.evidence.principal_minor, 15);
    assert!(matches!(
        post(
            debit,
            ConfirmedRecovery {
                source_event: "credit-extra".into(),
                principal_minor: 1,
                ..accepted.evidence
            }
        )
        .await,
        Err(DigitalKeyError::Conflict)
    ));
    let capture = vault
        .read_financial_evidence(tenant, invoice, debit.0)
        .await
        .unwrap();
    assert_eq!(capture.charged_back_minor, 40);
    let row = db.query_one_raw(statement(db,
        "SELECT recovered_minor,(SELECT COUNT(*) FROM digital_key_chargeback_recoveries) AS records
         FROM digital_key_chargebacks WHERE tenant_id=$1 AND id=$2", [tenant.into(), debit.1.into()],
    )).await.unwrap().unwrap();
    assert_eq!(row.try_get_by::<i64, _>("recovered_minor").unwrap(), 40);
    assert_eq!(row.try_get_by::<i64, _>("records").unwrap(), 2);
}

#[tokio::test]
async fn inventory_query_budget_is_constant_for_one_and_full_page() {
    let mut options = ConnectOptions::new("sqlite::memory:");
    options.max_connections(1).sqlx_logging(false);
    let db = Database::connect(options).await.unwrap();
    db.execute_unprepared("PRAGMA foreign_keys = ON")
        .await
        .unwrap();
    verify_inventory_query_budget(db).await;
}

#[tokio::test]
#[ignore = "requires the disposable Digital Case query-budget PostgreSQL service"]
async fn postgres_inventory_query_budget_is_constant_for_one_and_full_page() {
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
    verify_inventory_query_budget(db).await;
}

async fn verify_inventory_query_budget(db: DatabaseConnection) {
    use std::{
        collections::BTreeSet,
        sync::{Arc, Mutex},
        time::{Duration, Instant},
    };

    const PAGE: usize = 100;
    let backend = match db.get_database_backend() {
        sea_orm::DbBackend::Sqlite => "sqlite",
        sea_orm::DbBackend::Postgres => "postgres",
        _ => panic!("unsupported query-budget fixture backend"),
    };
    let (db, vault, tenant, other) = setup_on(db).await;
    let actor = Uuid::new_v4();
    let client = Uuid::new_v4();
    let mut expected_units = Vec::new();
    for index in 0..PAGE {
        let id = Uuid::new_v4();
        vault
            .import(
                tenant,
                actor,
                batch(id, ImportFormat::Csv),
                format!("product_key\nQUERY-BUDGET-{index:03}\n").into_bytes(),
            )
            .await
            .unwrap();
        let receipt = vault
            .submit(
                tenant,
                client,
                invoice(&format!("budget-{index}"), 1),
                Some("budget"),
            )
            .await
            .unwrap();
        vault.approve(tenant, actor, receipt.id).await.unwrap();
        expected_units.push((id, receipt.id));
    }

    // Measure only the read boundary, after all fixture mutations. SeaORM's
    // callback observes executed statements; never inspect its SQL or values.
    let samples = Arc::new(Mutex::new(Vec::<(Duration, bool)>::new()));
    let observed = samples.clone();
    let mut observed_db = db.clone();
    observed_db.set_metric_callback(move |info| {
        observed.lock().unwrap().push((info.elapsed, info.failed));
    });
    let reader = Vault::new(observed_db, None);
    for (scope, batch_id, expected) in [("one", Some(expected_units[0].0), 1), ("full", None, PAGE)]
    {
        for round in ["first", "repeat"] {
            let start = Instant::now();
            let page = reader
                .units(
                    tenant,
                    crate::dto::UnitsQuery {
                        batch_id,
                        ..Default::default()
                    },
                )
                .await
                .unwrap();
            let wall = start.elapsed();
            let measurements = std::mem::take(&mut *samples.lock().unwrap());
            assert_eq!(page.units.len(), expected);
            assert!(page.next_before_id.is_none());
            let returned = page
                .units
                .iter()
                .map(|unit| (unit.batch_id, unit.sale.as_ref().unwrap().receipt_id))
                .collect::<BTreeSet<_>>();
            assert!(
                returned
                    == expected_units[..expected]
                        .iter()
                        .copied()
                        .collect::<BTreeSet<_>>(),
                "inventory batch/receipt identities differ"
            );
            assert_eq!(measurements.len(), 1, "inventory must not query per row");
            assert!(!measurements[0].1);
            println!(
                "query-budget: backend={backend} owner=digital_key scope={scope} round={round} rows={expected} queries={} sql_us={} wall_us={} errors=0",
                measurements.len(),
                measurements[0].0.as_micros(),
                wall.as_micros()
            );
        }
    }

    // Clone the original unobserved handle, not the instrumented reader.
    // Distinct expected counts reveal misattribution even if all reads succeed.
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
    let first = Vault::new(first_db, None);
    let second = Vault::new(second_db, None);
    let unobserved = Vault::new(db, None);
    tokio::join!(
        async {
            let row = first
                .units(
                    tenant,
                    crate::dto::UnitsQuery {
                        batch_id: Some(expected_units[0].0),
                        ..Default::default()
                    },
                )
                .await
                .unwrap();
            assert_eq!(row.units.len(), 1);
            assert!(row.units[0].batch_id == expected_units[0].0);
            assert!(row.units[0].sale.as_ref().unwrap().receipt_id == expected_units[0].1);
        },
        async {
            for _ in 0..2 {
                let page = second.units(tenant, Default::default()).await.unwrap();
                assert_eq!(page.units.len(), PAGE);
                let actual = page
                    .units
                    .iter()
                    .map(|unit| (unit.batch_id, unit.sale.as_ref().unwrap().receipt_id))
                    .collect::<BTreeSet<_>>();
                assert!(actual == expected_units.iter().copied().collect::<BTreeSet<_>>());
            }
        },
        async {
            for _ in 0..3 {
                let page = unobserved.units(other, Default::default()).await.unwrap();
                assert!(page.units.is_empty());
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
        "query-attribution: backend={backend} owner=digital_key first_queries={} second_queries={} unobserved_reads=3 errors=0",
        first.len(),
        second.len()
    );
}
