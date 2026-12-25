use std::sync::Arc;

use sea_orm::{ActiveModelTrait, ConnectOptions, Database, Set};

use super::*;

struct SelectedChannelWriter {
    tenant: Uuid,
    channel: Uuid,
    conflict: bool,
}

#[async_trait::async_trait]
impl ChannelWriteReferencePort<sea_orm::DatabaseTransaction, sea_orm::DbErr>
    for SelectedChannelWriter
{
    async fn lock_channel_reference(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        selector: ChannelSelection,
    ) -> Result<ChannelIdentity, ChannelWriteReferenceError<sea_orm::DbErr>> {
        assert_eq!(tenant_id, self.tenant);
        assert_eq!(selector, ChannelSelection::Slug("web".into()));
        // This table exists only to observe transaction identity, not as part
        // of the production locking protocol.
        txn.execute_unprepared("INSERT INTO write_reference_probe VALUES (1)")
            .await
            .map_err(ChannelWriteReferenceError::Storage)?;
        if self.conflict {
            return Err(ChannelWriteReferenceError::RetryTransaction(
                "concurrent change".into(),
            ));
        }
        Ok(ChannelIdentity {
            id: self.channel,
            slug: "web".into(),
        })
    }
}

#[tokio::test]
async fn price_list_scope_uses_selected_write_reference_in_the_same_transaction() {
    let mut options = ConnectOptions::new("sqlite::memory:");
    options.max_connections(1);
    let db = Database::connect(options).await.unwrap();
    crate::ensure_pricing_tables(&db).await.unwrap();
    db.execute_unprepared("CREATE TABLE write_reference_probe (marker INT)")
        .await
        .unwrap();
    let tenant = Uuid::new_v4();
    let actor = Uuid::new_v4();
    let channel = Uuid::new_v4();
    let list = Uuid::new_v4();
    let now = Utc::now().fixed_offset();
    entities::price_list::ActiveModel {
        id: Set(list),
        tenant_id: Set(tenant),
        r#type: Set("sale".into()),
        status: Set("active".into()),
        created_at: Set(now),
        updated_at: Set(now),
        ..Default::default()
    }
    .insert(&db)
    .await
    .unwrap();
    let service = |conflict| {
        crate::tests::embedded_pricing_service(
            db.clone(),
            rustok_test_utils::mock_non_durable_event_bus(),
        )
        .with_channel_runtime(Some(crate::PricingChannelRuntime::from(
            rustok_channel::ports::in_process_channel_reference_runtime(db.clone()),
        )))
        .with_channel_write_reference(Arc::new(SelectedChannelWriter {
            tenant,
            channel,
            conflict,
        }))
    };
    let count_query = || {
        Statement::from_string(
            DatabaseBackend::Sqlite,
            "SELECT COUNT(*) AS n FROM write_reference_probe",
        )
    };

    // No native fallback: the same scoped request must fail without a chosen
    // Channel writer and leave the owner row unchanged.
    let unbound = crate::tests::embedded_pricing_service(
        db.clone(),
        rustok_test_utils::mock_non_durable_event_bus(),
    );
    let absent = unbound
        .set_price_list_scope(tenant, actor, list, None, Some("web".into()))
        .await
        .unwrap_err();
    let CommerceError::Rich(absent) = absent else {
        panic!("{absent:?}")
    };
    assert_eq!(
        absent.error_code.as_deref(),
        Some("PRICING_CHANNEL_WRITE_REFERENCE_UNAVAILABLE")
    );
    assert!(
        entities::price_list::Entity::find_by_id(list)
            .one(&db)
            .await
            .unwrap()
            .unwrap()
            .channel_id
            .is_none()
    );

    let error = service(true)
        .set_price_list_scope(tenant, actor, list, None, Some(" WEB ".into()))
        .await
        .unwrap_err();
    let CommerceError::Rich(error) = error else {
        panic!("{error:?}")
    };
    assert_eq!(
        error.error_code.as_deref(),
        Some("PRICING_CHANNEL_WRITE_CONFLICT")
    );
    let count: i64 = db
        .query_one_raw(count_query())
        .await
        .unwrap()
        .unwrap()
        .try_get("", "n")
        .unwrap();
    assert_eq!(count, 0);
    let saved = entities::price_list::Entity::find_by_id(list)
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    assert!(saved.channel_id.is_none() && saved.channel_slug.is_none());

    let scope = service(false)
        .set_price_list_scope(tenant, actor, list, None, Some("web".into()))
        .await
        .unwrap();
    assert_eq!(scope.channel_id, Some(channel));
    assert_eq!(scope.channel_slug.as_deref(), Some("web"));
    let saved = entities::price_list::Entity::find_by_id(list)
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(saved.channel_id, Some(channel));
    let count: i64 = db
        .query_one_raw(count_query())
        .await
        .unwrap()
        .unwrap()
        .try_get("", "n")
        .unwrap();
    assert_eq!(count, 1);

    service(true)
        .set_price_list_scope(tenant, actor, list, None, None)
        .await
        .unwrap();
    let count: i64 = db
        .query_one_raw(count_query())
        .await
        .unwrap()
        .unwrap()
        .try_get("", "n")
        .unwrap();
    assert_eq!(count, 1, "an unscoped write must not call Channel");
}
