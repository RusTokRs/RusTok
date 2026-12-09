use std::io::{Cursor, Write};

use axum::body::Bytes;
use rustok_core::MigrationSource;
use sea_orm::{ConnectionTrait, Database, DatabaseConnection};
use sea_orm_migration::SchemaManager;
use uuid::Uuid;

use crate::{
    DigitalKeyModule,
    dto::{ImportFormat, ImportQuery, Invoice, InvoiceLine, StockQuery},
    error::DigitalKeyError,
    services::{Crypto, Vault, statement},
};

async fn setup() -> (DatabaseConnection, Vault, Uuid, Uuid) {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    db.execute_unprepared("PRAGMA foreign_keys = ON")
        .await
        .unwrap();
    db.execute_unprepared("CREATE TABLE tenants (id UUID PRIMARY KEY NOT NULL)")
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
async fn stock_stays_atomic_and_issued_keys_are_scoped() {
    let (db, vault, tenant, other_tenant) = setup().await;
    let actor = Uuid::new_v4();
    let client = Uuid::new_v4();
    let batch_id = Uuid::new_v4();
    let csv = Bytes::from_static(b"type,sku,product_key\nserial,GAME-1,001234\n");
    let intake = vault
        .submit(tenant, client, invoice("A", 2))
        .await
        .unwrap()
        .id;
    assert_eq!(
        vault
            .submit(tenant, client, invoice("A", 2))
            .await
            .unwrap()
            .id,
        intake
    );
    assert!(matches!(
        vault.submit(tenant, client, invoice("A", 3)).await,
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
    for cell in [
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
        .submit(tenant, Uuid::new_v4(), invoice("B", 1))
        .await
        .unwrap()
        .id;
    vault.approve(tenant, actor, receipt).await.unwrap();
    assert_eq!(
        vault.disclose(tenant, actor, receipt).await.unwrap()[0].product_key,
        "007300"
    );
}

fn xlsx(cell: &str) -> Bytes {
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let files = [
        ("[Content_Types].xml", r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/><Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/></Types>"#.to_string()),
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
