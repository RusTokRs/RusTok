use std::{error::Error, time::Duration};

use rustok_api::{PortActor, PortContext, PortErrorKind, TenantLocale};
use rustok_channel::{
    ChannelBootstrapRequest, ChannelNameEdit, ChannelService, CreateChannelInput,
    CreateChannelResolutionPolicySetInput, UpdateChannelInput,
    translation_target::register_channel_translation_target_provider,
};
use rustok_core::ModuleRuntimeExtensions;
use rustok_outbox_storage::migration::prepare_owner_operation_receipt_schema;
use rustok_translation_targets::{
    ListTranslationResourcesRequest, OwnerSlug, ReadTranslationResourceRequest, ResourceKind,
    TranslationFieldPatch, TranslationPatchRequest, TranslationResourceLifecycle,
    TranslationTargetChangesRequest, TranslationTargetProgressRequest, translation_target_registry,
};
use sea_orm::{ConnectionTrait, DatabaseConnection, Statement};
use sea_orm_migration::SchemaManager;
use uuid::Uuid;

pub async fn round_trip(
    db: &DatabaseConnection,
    tenant: Uuid,
    other_tenant: Uuid,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    prepare_owner_operation_receipt_schema(&SchemaManager::new(db)).await?;
    let owner = ChannelService::new(db.clone());
    let english = owner
        .clone()
        .with_effective_locale(TenantLocale::new("en")?.into());
    let channel_input = CreateChannelInput {
        tenant_id: tenant,
        slug: "translated-channel".into(),
        name: "Online shop".into(),
        settings: None,
    };
    let policy_input = CreateChannelResolutionPolicySetInput {
        tenant_id: tenant,
        slug: "translated-policy".into(),
        name: "Default policy".into(),
        is_active: false,
    };
    assert!(matches!(
        english.create_channel_with_name_locale(channel_input.clone(), Some("fr")).await,
        Err(error) if error.is_stale_name_edit()
    ));
    assert!(matches!(
        english.create_resolution_policy_set_with_name_locale(
            CreateChannelResolutionPolicySetInput { is_active: true, ..policy_input.clone() },
            Some("fr-CA"),
        ).await,
        Err(error) if error.is_stale_name_edit()
    ));
    // No parent, default, active policy, or journal row is created on mismatch.
    // Reusing the same slugs after rejection verifies that the owner inserted nothing.
    let catalog = owner
        .read_admin_catalog(tenant, ChannelBootstrapRequest::default())
        .await?;
    assert!(catalog.channels.is_empty());
    assert!(catalog.policy_sets.is_empty());
    let channel = english
        .create_channel_with_name_locale(channel_input, Some("en"))
        .await?;
    let policy = english
        .create_resolution_policy_set_with_name_locale(policy_input, Some("en"))
        .await?;
    let mut extensions = ModuleRuntimeExtensions::default();
    register_channel_translation_target_provider(&mut extensions, owner.clone())?;
    let registry = translation_target_registry(&extensions).expect("Translation target registry");
    let provider = registry
        .get(
            &OwnerSlug::new("channel")?,
            &ResourceKind::new("control_plane_copy")?,
        )
        .expect("registered Channel provider");
    let context = |tenant: Uuid, key: &str| {
        PortContext::new(
            tenant.to_string(),
            PortActor::system(),
            "en",
            Uuid::new_v4().to_string(),
        )
        .with_deadline(Duration::from_secs(30))
        .with_idempotency_key(key)
    };
    let en = TenantLocale::new("en")?;
    let fr = TenantLocale::new("fr")?;
    let fr_ca = TenantLocale::new("fr-CA")?;
    assert!(TenantLocale::new("und").is_err());
    let list = ListTranslationResourcesRequest {
        source_locale: en.clone(),
        target_locale: fr.clone(),
        cursor: None,
        limit: 1,
    };

    let first = provider
        .list_resources(context(tenant, "listing"), list.clone())
        .await?;
    assert_eq!(first.resources.len(), 1);
    let second = provider
        .list_resources(
            context(tenant, "listing"),
            ListTranslationResourcesRequest {
                cursor: first.next_cursor.clone(),
                ..list.clone()
            },
        )
        .await?;
    assert_eq!(second.resources.len(), 1);
    assert!(second.next_cursor.is_none());

    let fr_listing = ListTranslationResourcesRequest {
        source_locale: fr.clone(),
        target_locale: en.clone(),
        ..list.clone()
    };
    assert!(
        provider
            .list_resources(context(tenant, "listing"), fr_listing.clone())
            .await?
            .resources
            .is_empty()
    );
    assert_eq!(
        provider
            .list_inventory_resources(context(tenant, "listing"), fr_listing)
            .await?
            .changes
            .len(),
        1
    );

    let french = owner.clone().with_effective_locale(fr.clone().into());
    let fallback = french
        .read_admin_catalog(tenant, ChannelBootstrapRequest::default())
        .await?;
    assert_eq!(fallback.channels[0].channel.name, "Online shop");
    assert_eq!(fallback.policy_sets[0].policy_set.name, "Default policy");
    let mut linked: Vec<_> = [
        fallback.channels[0]
            .translation_resource
            .as_ref()
            .expect("Channel workflow identity"),
        fallback.policy_sets[0]
            .translation_resource
            .as_ref()
            .expect("policy workflow identity"),
    ]
    .into_iter()
    .map(|target| target.resource_id.as_str())
    .collect();
    let mut published = vec![
        first.resources[0].identity.resource_id.as_str(),
        second.resources[0].identity.resource_id.as_str(),
    ];
    linked.sort_unstable();
    published.sort_unstable();
    assert_eq!(linked, published);
    assert_eq!(fallback.exact_names.locale, "fr");
    assert!(fallback.exact_names.channels.is_empty());
    assert!(fallback.exact_names.policy_sets.is_empty());

    let progress_request = TranslationTargetProgressRequest {
        source_locale: en.clone(),
        target_locale: fr.clone(),
    };
    let before = provider
        .read_progress(context(tenant, "progress"), progress_request.clone())
        .await?;
    assert_eq!((before.resources, before.complete_resources), (2, 0));
    let checkpoint = provider
        .read_changes(
            context(tenant, "changes"),
            TranslationTargetChangesRequest {
                after: None,
                limit: 1,
            },
        )
        .await?;
    assert_eq!(checkpoint.changes.len(), 1);

    let mut channel_patch = None;
    for (resource, name) in [
        (first.resources[0].clone(), "Boutique"),
        (second.resources[0].clone(), "Règles"),
    ] {
        let read = ReadTranslationResourceRequest {
            identity: resource.identity,
            source_locale: en.clone(),
            target_locale: fr.clone(),
        };
        let snapshot = provider
            .read_resource(context(tenant, "read"), read.clone())
            .await?;
        assert_eq!(snapshot.fields.len(), 1);
        assert!(snapshot.fields[0].exact_target_value.is_none());
        assert!(!snapshot.fields[0].descriptor.ai_export_allowed);
        assert!(
            provider
                .read_resource(context(other_tenant, "read"), read.clone())
                .await
                .is_err_and(|error| error.kind == PortErrorKind::NotFound)
        );
        let applied = TranslationPatchRequest {
            identity: read.identity.clone(),
            source_locale: en.clone(),
            target_locale: fr.clone(),
            expected_resource_revision: snapshot.summary.resource_revision,
            expected_source_revision: snapshot.source_revision,
            expected_target_revision: None,
            fields: vec![TranslationFieldPatch {
                key: snapshot.fields[0].descriptor.key.clone(),
                value: name.into(),
                expected_source_hash: snapshot.fields[0].source_hash.clone(),
            }],
            proposal_id: Uuid::new_v4().to_string(),
            approval_receipt_id: Uuid::new_v4().to_string(),
        };
        let operation = format!("apply-{}", read.identity.resource_id.as_str());
        let validation = provider
            .validate_patch(context(tenant, "validate"), applied.clone())
            .await?;
        assert!(validation.accepted);
        if db.get_database_backend() == sea_orm::DbBackend::Sqlite
            && read.identity.resource_id.as_str().starts_with("1:")
        {
            // A storage failure after receipt admission must roll back the
            // owner write and let an exact retry immediately reclaim the lease.
            db.execute_unprepared(
                "CREATE TRIGGER channel_translation_test_failure BEFORE INSERT ON channel_translations                  WHEN NEW.locale = 'fr' BEGIN SELECT RAISE(ABORT, 'test forced translation failure'); END",
            )
            .await?;
            let failure = provider
                .apply_patch(context(tenant, &operation), applied.clone())
                .await;
            db.execute_unprepared("DROP TRIGGER channel_translation_test_failure")
                .await?;
            assert!(failure.is_err_and(|error| error.retryable));
            let unchanged = provider
                .read_resource(context(tenant, "read"), read.clone())
                .await?;
            assert!(unchanged.fields[0].exact_target_value.is_none());
            assert_eq!(
                unchanged.summary.resource_revision,
                applied.expected_resource_revision
            );
        }
        let receipt = provider
            .apply_patch(context(tenant, &operation), applied.clone())
            .await?;
        assert_eq!(
            provider
                .apply_patch(context(tenant, &operation), applied.clone())
                .await?,
            receipt
        );
        assert!(
            provider
                .apply_patch(
                    context(tenant, &format!("{operation}-stale")),
                    applied.clone()
                )
                .await
                .is_err_and(|error| error.kind == PortErrorKind::Conflict)
        );
        let other_actor = PortContext::new(
            tenant.to_string(),
            PortActor::user(Uuid::new_v4().to_string()),
            "en",
            "another-authorized-actor",
        )
        .with_role("admin")
        .with_claim("settings:manage")
        .with_deadline(Duration::from_secs(30))
        .with_idempotency_key(&operation);
        let rejected = provider
            .apply_patch(other_actor, applied.clone())
            .await
            .unwrap_err();
        assert_eq!(rejected.kind, PortErrorKind::Conflict);
        assert_eq!(rejected.code, "channel.translation_receipt_actor_conflict");
        let mut changed_request = applied.clone();
        changed_request.fields[0].value = "Mismatched replay".into();
        assert!(
            provider
                .apply_patch(context(tenant, &operation), changed_request)
                .await
                .is_err_and(|error| error.kind == PortErrorKind::Conflict)
        );
        let denied = PortContext::new(
            tenant.to_string(),
            PortActor::user(Uuid::new_v4().to_string()),
            "en",
            "denied",
        )
        .with_role("customer")
        .with_claim("settings:read")
        .with_deadline(Duration::from_secs(30))
        .with_idempotency_key(&operation);
        assert!(provider.apply_patch(denied, applied.clone()).await.is_err());
        let exact = provider
            .read_resource(context(tenant, "read"), read.clone())
            .await?;
        assert_eq!(exact.fields[0].exact_target_value.as_deref(), Some(name));
        assert!(
            provider
                .read_resource(
                    context(tenant, "read"),
                    ReadTranslationResourceRequest {
                        source_locale: fr_ca.clone(),
                        target_locale: en.clone(),
                        ..read
                    }
                )
                .await
                .is_err_and(|error| error.kind == PortErrorKind::NotFound)
        );
        if name == "Boutique" {
            channel_patch = Some(applied);
        }
    }

    assert_eq!(
        french
            .get_channel_for_tenant(tenant, channel.id)
            .await?
            .name,
        "Boutique"
    );
    assert_eq!(
        french.get_resolution_policy_set(policy.id).await?.name,
        "Règles"
    );
    let exact = french
        .read_admin_catalog(tenant, ChannelBootstrapRequest::default())
        .await?;
    assert_eq!(
        exact.exact_names.channels[&channel.id.to_string()],
        "Boutique"
    );
    assert_eq!(
        exact.exact_names.policy_sets[&policy.id.to_string()],
        "Règles"
    );

    // A draft bound to another locale must not create a mislabeled row.
    let wrong_language = ChannelNameEdit {
        locale: "fr-CA".into(),
        revision: None,
    };
    let patch = |name: &str| UpdateChannelInput {
        name: Some(name.into()),
        settings: None,
    };
    assert!(matches!(
        french
            .update_channel_with_name_edit(
                tenant,
                channel.id,
                patch("Wrong language"),
                Some(&wrong_language)
            )
            .await,
        Err(error) if error.is_stale_name_edit()
    ));
    assert!(matches!(
        french
            .rename_resolution_policy_set_with_name_edit(
                tenant,
                policy.id,
                "Wrong language",
                Some(&wrong_language)
            )
            .await,
        Err(error) if error.is_stale_name_edit()
    ));

    // The form was opened before Translation created the exact French names.
    let before_translation = ChannelNameEdit {
        locale: "fr".into(),
        revision: None,
    };
    assert!(matches!(
        french
            .update_channel_with_name_edit(
                tenant,
                channel.id,
                patch("Stale draft"),
                Some(&before_translation)
            )
            .await,
        Err(error) if error.is_stale_name_edit()
    ));
    assert!(matches!(
        french
            .rename_resolution_policy_set_with_name_edit(
                tenant,
                policy.id,
                "Stale draft",
                Some(&before_translation)
            )
            .await,
        Err(error) if error.is_stale_name_edit()
    ));

    // A refreshed form can save. An older non-empty revision is rejected, too.
    let current = ChannelNameEdit {
        locale: exact.exact_names.locale,
        revision: exact
            .exact_names
            .channel_revisions
            .get(&channel.id.to_string())
            .cloned(),
    };
    assert!(current.revision.is_some());
    french
        .update_channel_with_name_edit(
            tenant,
            channel.id,
            patch("Boutique en ligne"),
            Some(&current),
        )
        .await?;
    assert!(matches!(
        french
            .update_channel_with_name_edit(
                tenant,
                channel.id,
                patch("Older exact draft"),
                Some(&current)
            )
            .await,
        Err(error) if error.is_stale_name_edit()
    ));
    assert_eq!(
        french
            .get_channel_for_tenant(tenant, channel.id)
            .await?
            .name,
        "Boutique en ligne"
    );

    owner
        .update_channel(
            tenant,
            channel.id,
            UpdateChannelInput {
                name: Some("Changed source".into()),
                settings: None,
            },
        )
        .await?;
    let mut stale = channel_patch.expect("channel patch");
    stale.fields[0].value = "Must not overwrite".into();
    assert!(
        provider
            .apply_patch(context(tenant, "edited-source"), stale)
            .await
            .is_err_and(|error| error.kind == PortErrorKind::Conflict)
    );
    let after = provider
        .read_progress(context(tenant, "progress"), progress_request)
        .await?;
    assert_eq!((after.resources, after.complete_resources), (2, 2));
    assert_ne!(before.owner_change_cursor, after.owner_change_cursor);

    // The old window is frozen even though two translations and a rename committed.
    let old_window = provider
        .read_changes(
            context(tenant, "changes"),
            TranslationTargetChangesRequest {
                after: checkpoint.next_cursor,
                limit: 20,
            },
        )
        .await?;
    assert_eq!(old_window.changes.len(), 1);
    owner.delete_channel(tenant, channel.id).await?;
    let new_window = provider
        .read_changes(
            context(tenant, "changes"),
            TranslationTargetChangesRequest {
                after: old_window.next_cursor,
                limit: 20,
            },
        )
        .await?;
    assert_eq!(new_window.changes.len(), 5);
    assert_eq!(
        new_window.changes.last().map(|change| change.lifecycle),
        Some(TranslationResourceLifecycle::Deleted)
    );
    assert!(
        provider
            .read_changes(
                context(other_tenant, "changes"),
                TranslationTargetChangesRequest {
                    after: None,
                    limit: 20
                }
            )
            .await?
            .changes
            .is_empty()
    );

    owner
        .delete_resolution_policy_set(tenant, policy.id)
        .await?;
    let policy_deleted = provider
        .read_changes(
            context(tenant, "policy-deleted"),
            TranslationTargetChangesRequest {
                after: new_window.next_cursor,
                limit: 20,
            },
        )
        .await?;
    assert_eq!(policy_deleted.changes.len(), 1);
    assert_eq!(
        policy_deleted.changes[0].lifecycle,
        TranslationResourceLifecycle::Deleted
    );
    assert_eq!(
        policy_deleted.changes[0].identity.resource_id.as_str(),
        format!("2:{}", policy.id)
    );
    assert!(
        owner
            .get_resolution_policy_set_for_tenant(tenant, policy.id)
            .await
            .is_err()
    );

    // A corrupt journal must not be acknowledged by a later cursor. Delete
    // an interior position to exercise the same regression on both backends.
    let backend = db.get_database_backend();
    let sql = if backend == sea_orm::DbBackend::Postgres {
        "DELETE FROM channel_translation_changes WHERE tenant_id = $1 AND position = 2"
    } else {
        "DELETE FROM channel_translation_changes WHERE tenant_id = ? AND position = 2"
    };
    db.execute_raw(Statement::from_sql_and_values(
        backend,
        sql,
        [tenant.into()],
    ))
    .await?;
    let error = provider
        .read_changes(
            context(tenant, "corrupt-journal"),
            TranslationTargetChangesRequest {
                after: None,
                limit: 20,
            },
        )
        .await
        .unwrap_err();
    assert_eq!(error.kind, PortErrorKind::InvariantViolation);
    assert_eq!(error.code, "channel.translation_storage_invalid");
    Ok(())
}
