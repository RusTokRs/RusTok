//! Disposable PostgreSQL probe for the Product refresh ledger's tenant lock.
use std::time::Duration;

use sea_orm::TransactionTrait;

use super::*;

const OTHER_TENANT: Uuid = Uuid::from_u128(2);
const OTHER_PRODUCT: Uuid = Uuid::from_u128(104);
const SAME_VENDOR: &str = "same tenant refresh lock probe";
const OTHER_VENDOR: &str = "other tenant refresh lock probe";
const DEADLINE: Duration = Duration::from_secs(12);

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL evidence stand"]
async fn product_refresh_lock_serializes_only_the_same_tenant() -> TestResult<()> {
    // Unlike the general fixture, this evidence test never falls back to DATABASE_URL.
    env::var(DATABASE_ENV)?;
    let db = TestDatabase::setup()
        .await?
        .ok_or("the Product lock probe requires an explicit PostgreSQL URL")?;
    let outcome = observe(&db).await;
    let cleanup = db.cleanup().await;
    let evidence = outcome?;
    cleanup?;
    #[allow(clippy::print_stdout)]
    {
        println!("M91_PRODUCT_WRITE_LOCK {evidence}");
    }
    Ok(())
}

async fn observe(db: &TestDatabase) -> TestResult<serde_json::Value> {
    SysEventsMigration
        .up(&SchemaManager::new(&db.writer))
        .await?;
    db.writer
        .execute_unprepared(&format!(
            "INSERT INTO tenants (id) VALUES ('{OTHER_TENANT}');
             INSERT INTO products (id, tenant_id) VALUES ('{OTHER_PRODUCT}', '{OTHER_TENANT}');
             INSERT INTO product_translations (id, product_id, tenant_id, locale, title, handle)
             VALUES (gen_random_uuid(), '{OTHER_PRODUCT}', '{OTHER_TENANT}', 'en',
                     'Other lock tenant', 'other-lock-tenant');"
        ))
        .await?;

    let gate = db.mutation.begin().await?;
    let owner_pid: i32 = gate
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT pg_backend_pid() AS pid,
                    pg_advisory_xact_lock(hashtextextended('product:index-refresh:' || $1::uuid::text, 0))",
            [TENANT_ID.into()],
        ))
        .await?
        .ok_or("missing lock-holder backend")?
        .try_get("", "pid")?;
    let waiter_pid: i32 = db
        .writer
        .query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            "SELECT pg_backend_pid() AS pid",
        ))
        .await?
        .ok_or("missing writer backend")?
        .try_get("", "pid")?;

    let actor = Uuid::new_v4();
    let mut same = tokio::spawn(edit(
        db.writer.clone(),
        TENANT_ID,
        CONTROL_PRODUCT_ID,
        actor,
        SAME_VENDOR,
    ));
    // Always release the gate before joining the same-tenant edit, including on failed observation.
    let during = async {
        tokio::time::timeout(
            DEADLINE,
            wait_for_advisory_block(&db.source, waiter_pid, owner_pid),
        )
        .await??;
        let wait_observed = Instant::now();

        let other_us = tokio::time::timeout(
            DEADLINE,
            edit(
                db.query.clone(),
                OTHER_TENANT,
                OTHER_PRODUCT,
                actor,
                OTHER_VENDOR,
            ),
        )
        .await??;
        if !is_advisory_blocked(&db.source, waiter_pid, owner_pid).await?
            || edit_is_visible(&db.source, TENANT_ID, CONTROL_PRODUCT_ID, SAME_VENDOR).await?
        {
            return Err("same-tenant write escaped the held refresh lock".into());
        }
        verify_commit(&db.source, OTHER_TENANT, OTHER_PRODUCT, actor, OTHER_VENDOR).await?;
        Ok::<_, Box<dyn Error + Send + Sync>>((
            u64::try_from(wait_observed.elapsed().as_micros())?,
            other_us,
        ))
    }
    .await;
    let release = gate.rollback().await;
    let same_result = tokio::time::timeout(DEADLINE, &mut same).await;
    if same_result.is_err() {
        same.abort();
        let _ = same.await;
    }
    release?;
    let (observed_hold_us, other_us) = during?;
    let same_us = same_result???;
    verify_commit(
        &db.source,
        TENANT_ID,
        CONTROL_PRODUCT_ID,
        actor,
        SAME_VENDOR,
    )
    .await?;
    Ok(serde_json::json!({
        "profile": "product_refresh_tenant_lock_one_gate",
        "same_tenant_advisory_block_observed": true,
        "same_tenant_invisible_while_held": true,
        "other_tenant_committed_while_held": true,
        "same_tenant_command_us": same_us,
        "other_tenant_command_us": other_us,
        "observed_hold_at_least_us": observed_hold_us,
        "verified_commits": 2,
        "locale_rows_per_commit": 1,
        "variant_rows_per_commit": 0,
    }))
}

async fn edit(
    db: DatabaseConnection,
    tenant: Uuid,
    product: Uuid,
    actor: Uuid,
    vendor: &'static str,
) -> TestResult<u64> {
    let bus = TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone())));
    let catalog = CatalogService::new(db, bus);
    let started = Instant::now();
    catalog
        .update_product(
            tenant,
            actor,
            product,
            UpdateProductInput {
                vendor: Patch::Set(vendor.to_owned()),
                ..Default::default()
            },
        )
        .await?;
    Ok(u64::try_from(started.elapsed().as_micros())?)
}

async fn wait_for_advisory_block(
    db: &DatabaseConnection,
    waiter: i32,
    owner: i32,
) -> TestResult<()> {
    loop {
        if is_advisory_blocked(db, waiter, owner).await? {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

async fn is_advisory_blocked(db: &DatabaseConnection, waiter: i32, owner: i32) -> TestResult<bool> {
    Ok(db
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT EXISTS (
            SELECT 1 FROM pg_locks WHERE pid = $1 AND locktype = 'advisory' AND NOT granted
        ) AND $2 = ANY(pg_blocking_pids($1)) AS blocked",
            [waiter.into(), owner.into()],
        ))
        .await?
        .ok_or("missing advisory-lock observation")?
        .try_get("", "blocked")?)
}

async fn edit_is_visible(
    db: &DatabaseConnection,
    tenant: Uuid,
    product: Uuid,
    vendor: &str,
) -> TestResult<bool> {
    Ok(db.query_one_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "SELECT EXISTS(SELECT 1 FROM products WHERE tenant_id = $1 AND id = $2 AND vendor = $3) AS visible",
        [tenant.into(), product.into(), vendor.into()],
    )).await?.ok_or("missing Product visibility observation")?.try_get("", "visible")?)
}

async fn verify_commit(
    db: &DatabaseConnection,
    tenant: Uuid,
    product: Uuid,
    actor: Uuid,
    vendor: &str,
) -> TestResult<()> {
    let rows = db.query_all_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "SELECT
            (SELECT count(*) FROM product_index_locale_refresh_ledger
             WHERE tenant_id = $1 AND product_id = $2 AND root_event_id = cause.root_event_id
               AND locale = 'en') AS english_rows,
            (SELECT count(*) FROM product_index_locale_refresh_ledger
             WHERE tenant_id = $1 AND product_id = $2 AND root_event_id = cause.root_event_id) AS locale_rows,
            (SELECT count(*) FROM product_variant_index_refresh_ledger
             WHERE tenant_id = $1 AND product_id = $2 AND root_event_id = cause.root_event_id) AS variant_rows
         FROM product_index_refresh_causes cause JOIN sys_events event ON event.id = cause.root_event_id
         WHERE cause.tenant_id = $1 AND cause.product_id = $2 AND cause.actor_id = $3
           AND event.event_type = 'product.updated'",
        [tenant.into(), product.into(), actor.into()],
    )).await?;
    let [row] = rows.as_slice() else {
        return Err("expected exactly one committed ProductUpdated cause".into());
    };
    let counts = (
        row.try_get::<i64>("", "english_rows")?,
        row.try_get::<i64>("", "locale_rows")?,
        row.try_get::<i64>("", "variant_rows")?,
    );
    if counts != (1, 1, 0) || !edit_is_visible(db, tenant, product, vendor).await? {
        return Err(format!(
            "unexpected committed Product projection or refresh counts {counts:?}"
        )
        .into());
    }
    Ok(())
}
