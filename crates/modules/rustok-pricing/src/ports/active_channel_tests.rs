use std::{sync::Arc, time::Duration};

use rustok_api::PortActor;
use rustok_channel_ports::{
    ActiveChannelSelection, ActiveChannelSelectionPort, CHANNEL_ACTIVE_SELECTION_CLAIM,
    ChannelSelection,
};
use sea_orm::{ActiveModelTrait, Set};

use super::*;

struct SelectedOwner {
    expected_tenant: Uuid,
    expected_selector: ChannelSelection,
    result: Result<ActiveChannelSelection, PortError>,
}

#[async_trait]
impl ActiveChannelSelectionPort for SelectedOwner {
    async fn resolve_active_selection(
        &self,
        context: PortContext,
        selector: ChannelSelection,
    ) -> Result<ActiveChannelSelection, PortError> {
        assert_eq!(context.tenant_id, self.expected_tenant.to_string());
        assert_eq!(context.actor, PortActor::service("pricing"));
        assert_eq!(context.claims, [CHANNEL_ACTIVE_SELECTION_CLAIM]);
        assert_eq!(context.correlation_id, "pricing-selection-test");
        assert!(context.channel.is_none() && context.roles.is_empty());
        assert!(context.idempotency_key.is_none());
        assert_eq!(selector, self.expected_selector);
        self.result.clone()
    }
}

#[tokio::test]
async fn selected_channel_provider_filters_active_price_lists_without_local_channel_storage() {
    use crate::entities::price_list;

    let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
    crate::ensure_pricing_tables(&db).await.unwrap();
    let tenant = Uuid::new_v4();
    let id = Uuid::new_v4();
    let scoped_list = Uuid::new_v4();
    let global_list = Uuid::new_v4();
    for (tenant_id, list, selected) in [
        (tenant, scoped_list, Some(id)),
        (tenant, global_list, None),
        (tenant, Uuid::new_v4(), Some(Uuid::new_v4())),
        (Uuid::new_v4(), Uuid::new_v4(), Some(id)),
    ] {
        let now = chrono::Utc::now().fixed_offset();
        price_list::ActiveModel {
            id: Set(list),
            tenant_id: Set(tenant_id),
            r#type: Set("sale".into()),
            status: Set("active".into()),
            channel_id: Set(selected),
            channel_slug: Set(selected.map(|channel| {
                if channel == id {
                    "web".into()
                } else {
                    "other".into()
                }
            })),
            created_at: Set(now),
            updated_at: Set(now),
            ..Default::default()
        }
        .insert(&db)
        .await
        .unwrap();
    }

    let context = PortContext::new(
        tenant.to_string(),
        PortActor::user("request-user"),
        "en",
        "pricing-selection-test",
    )
    .with_deadline(Duration::from_secs(2))
    .with_claim("ignored-user-claim")
    .with_idempotency_key("ignored-write-key");
    let request = ActivePriceListProjectionRequest {
        channel_id: Some(id),
        channel_slug: None,
        fallback_locale: None,
    };
    let identity = ActiveChannelSelection {
        tenant_id: tenant,
        id,
        slug: "web".into(),
    };
    let runtime = |answer: Option<Result<ActiveChannelSelection, PortError>>| {
        crate::tests::embedded_pricing_service(
            db.clone(),
            rustok_test_utils::mock_transactional_event_bus(),
        )
        .with_channel_runtime(Some(crate::PricingChannelRuntime::from(
            rustok_channel::ports::in_process_channel_reference_runtime(db.clone()),
        )))
        .with_channel_selection(answer.map(|result| {
            Arc::new(SelectedOwner {
                expected_tenant: tenant,
                expected_selector: ChannelSelection::Id(id),
                result,
            }) as Arc<dyn ActiveChannelSelectionPort>
        }))
    };

    let rows = runtime(Some(Ok(identity.clone())))
        .list_active_price_list_projections(context.clone(), request.clone())
        .await
        .unwrap();
    assert_eq!(
        rows.into_iter()
            .map(|row| row.price_list_id)
            .collect::<BTreeSet<_>>(),
        BTreeSet::from([global_list, scoped_list]),
    );

    for (answer, code) in [
        (None, "pricing.scope_unavailable"),
        (
            Some(Err(PortError::not_found("private-code", "private data"))),
            "pricing.channel_invalid",
        ),
        (
            Some(Ok(ActiveChannelSelection {
                tenant_id: Uuid::new_v4(),
                ..identity.clone()
            })),
            "pricing.channel_projection_invalid",
        ),
        (
            Some(Ok(ActiveChannelSelection {
                id: Uuid::new_v4(),
                ..identity.clone()
            })),
            "pricing.channel_projection_invalid",
        ),
    ] {
        let error = runtime(answer)
            .list_active_price_list_projections(context.clone(), request.clone())
            .await
            .unwrap_err();
        assert_eq!(error.code, code);
        assert!(!error.message.contains("private"));
    }
    let rows = runtime(None)
        .list_active_price_list_projections(
            context,
            ActivePriceListProjectionRequest {
                channel_id: None,
                ..request
            },
        )
        .await
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].price_list_id, global_list);
}
