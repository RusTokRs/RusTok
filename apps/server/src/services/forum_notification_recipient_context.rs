use std::{collections::BTreeMap, sync::Arc};

use async_trait::async_trait;
use rustok_api::{
    Permission, PortActor, PortActorKind, PortCallPolicy, PortContext, PortError, StorageScope,
};
use rustok_core::{ModuleRegistry, UserRole, UserStatus};
use rustok_forum::{
    ForumNotificationRecipientContextPort, ForumNotificationRecipientContextRequest,
    SharedForumNotificationRecipientContextPort,
    notification_recipient::MAX_FORUM_NOTIFICATION_RECIPIENT_PERMISSION_CLAIMS,
};
use sea_orm::{ColumnTrait, DatabaseConnection, QueryFilter};

use crate::models::_entities::users;
use crate::services::rbac_module_availability::{
    permission_ownership, resolve_authoritative_permission_availability,
};
use crate::services::rbac_service::RbacService;
use crate::services::server_runtime_context::ServerRuntimeContext;

const RECIPIENT_UNAVAILABLE_CODE: &str = "forum.notification_recipient_context.unavailable";
const RECIPIENT_DEPENDENCY_CODE: &str =
    "forum.notification_recipient_context.dependency_unavailable";

/// Server-owned adapter for the exact Forum notification-recipient principal
/// capability. Identity and RBAC state remain owned by the host; Forum receives
/// only one validated, tenant-bound `PortContext` snapshot.
#[derive(Clone)]
pub(crate) struct ServerForumNotificationRecipientContextPort {
    db: DatabaseConnection,
    registry: ModuleRegistry,
    permission_owners: Arc<BTreeMap<String, String>>,
}

impl ServerForumNotificationRecipientContextPort {
    pub(crate) fn shared(
        runtime_ctx: &ServerRuntimeContext,
        registry: &ModuleRegistry,
    ) -> crate::error::Result<SharedForumNotificationRecipientContextPort> {
        // The extension registry owns this adapter. Use the actual composed
        // registry even before it is published into the server context.
        Ok(Arc::new(Self {
            db: runtime_ctx.db_clone(),
            registry: registry.clone(),
            permission_owners: permission_ownership(runtime_ctx, registry)?,
        }))
    }
}

#[async_trait]
impl ForumNotificationRecipientContextPort for ServerForumNotificationRecipientContextPort {
    async fn resolve_forum_notification_recipient_context(
        &self,
        caller_context: PortContext,
        request: ForumNotificationRecipientContextRequest,
    ) -> Result<PortContext, PortError> {
        let storage = validate_request(&caller_context, &request)?;

        let db = &self.db;
        let availability = resolve_authoritative_permission_availability(
            db,
            &self.registry,
            &self.permission_owners,
            storage.for_adapter(),
        )
        .await
        .map_err(|_error| {
            tracing::error!(
                tenant_id = %request.tenant_id,
                recipient_id = %request.recipient_id,
                error_code = "forum_recipient_permission_availability_failed",
                "Forum recipient module permission availability failed"
            );
            dependency_unavailable()
        })?;

        // Identity status, persisted grants and role hierarchy must come
        // from the same DB observation, not separate read-committed snapshots.
        let tx = super::read_snapshot::begin_read_snapshot(db)
            .await
            .map_err(|_| dependency_unavailable())?;
        let result: Result<PortContext, PortError> = async {
            let active_recipient = storage
                .rows::<users::Entity>()
                .filter(users::Column::Id.eq(request.recipient_id))
                .filter(users::Column::Status.eq(UserStatus::Active))
                .one(&tx)
                .await
                .map_err(|_| dependency_unavailable())?;
            if active_recipient.is_none() {
                return Err(recipient_unavailable());
            }

            let permissions = RbacService::get_user_permissions_authoritative(
                &tx,
                &storage.for_adapter(),
                &request.recipient_id,
            )
            .await
            .map_err(|_| dependency_unavailable())?;
            let permissions = filter_active_permissions(permissions, Some(availability));
            // A custom role's hierarchy must be inferred from effective grants,
            // never grants that became dormant when the owning module was disabled.
            let role = rustok_rbac::resolve_role_hierarchy_with_permissions_on(
                &tx,
                storage.for_adapter(),
                request.recipient_id,
                &permissions,
            )
            .await
            .map_err(|_| dependency_unavailable())?;
            build_recipient_context(&caller_context, &request, role, permissions)
        }
        .await;
        match result {
            Ok(context) => {
                tx.commit().await.map_err(|_| dependency_unavailable())?;
                Ok(context)
            }
            Err(error) => {
                if tx.rollback().await.is_err() {
                    tracing::warn!("Forum recipient authority read snapshot rollback failed");
                }
                Err(error)
            }
        }
    }
}

fn validate_request(
    caller_context: &PortContext,
    request: &ForumNotificationRecipientContextRequest,
) -> Result<StorageScope, PortError> {
    caller_context.require_policy(PortCallPolicy::read())?;
    if request.tenant_id.is_nil() || request.recipient_id.is_nil() {
        return Err(PortError::validation(
            "forum.notification_recipient_context.invalid_request",
            "Forum notification recipient identity must not be nil",
        ));
    }
    let storage = StorageScope::from_port(caller_context)?;
    if !storage.matches(request.tenant_id) {
        return Err(PortError::validation(
            "forum.notification_recipient_context.tenant_mismatch",
            "Forum notification recipient tenant does not match the caller context",
        ));
    }
    if !matches!(
        caller_context.actor.kind,
        PortActorKind::System | PortActorKind::Service
    ) || caller_context.actor.id.trim().is_empty()
    {
        return Err(PortError::forbidden(
            "forum.notification_recipient_context.caller_forbidden",
            "Forum notification recipient lookup requires a system or service caller",
        ));
    }
    Ok(storage)
}

fn filter_active_permissions(
    permissions: Vec<Permission>,
    availability: Option<rustok_rbac::PermissionAvailability>,
) -> Vec<Permission> {
    match availability {
        Some(snapshot) => snapshot.active_permissions(&permissions),
        None => permissions,
    }
}

fn build_recipient_context(
    caller_context: &PortContext,
    request: &ForumNotificationRecipientContextRequest,
    role: UserRole,
    permissions: Vec<Permission>,
) -> Result<PortContext, PortError> {
    if permissions.is_empty() {
        return Err(PortError::forbidden(
            RECIPIENT_UNAVAILABLE_CODE,
            "Forum notification recipient has no active permission snapshot",
        ));
    }
    if permissions.len() > MAX_FORUM_NOTIFICATION_RECIPIENT_PERMISSION_CLAIMS {
        return Err(PortError::invariant_violation(
            "forum.notification_recipient_context.permission_bound_exceeded",
            "Forum notification recipient permission snapshot exceeded its bound",
        ));
    }

    let mut recipient_context = PortContext::new(
        request.tenant_id.to_string(),
        PortActor::user(request.recipient_id.to_string()),
        caller_context.locale.clone(),
        caller_context.correlation_id.clone(),
    )
    .with_role(role.to_string());
    for permission in permissions {
        recipient_context = recipient_context.with_claim(permission.to_string());
    }

    recipient_context.channel = caller_context.channel.clone();
    recipient_context.causation_id = caller_context.causation_id.clone();
    recipient_context.traceparent = caller_context.traceparent.clone();
    recipient_context.deadline_ms = caller_context.deadline_ms;
    Ok(recipient_context)
}

fn recipient_unavailable() -> PortError {
    PortError::not_found(
        RECIPIENT_UNAVAILABLE_CODE,
        "Forum notification recipient is unavailable",
    )
}

fn dependency_unavailable() -> PortError {
    PortError::unavailable(
        RECIPIENT_DEPENDENCY_CODE,
        "Forum notification recipient authority is temporarily unavailable",
    )
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use rustok_api::{PortErrorKind, Resource};

    use super::*;

    fn caller_context(tenant_id: uuid::Uuid) -> PortContext {
        PortContext::new(
            tenant_id.to_string(),
            PortActor::service("notifications"),
            "en",
            "recipient-context-test",
        )
        .with_channel("support")
        .with_causation_id("source-event")
        .with_traceparent("00-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa-bbbbbbbbbbbbbbbb-01")
        .with_deadline(Duration::from_secs(3))
    }

    #[test]
    fn published_recipient_provider_does_not_keep_runtime_alive() {
        let runtime = ServerRuntimeContext::new(
            DatabaseConnection::default(),
            crate::common::settings::RustokSettings::default(),
        );
        let marker = Arc::new(());
        let weak = Arc::downgrade(&marker);
        runtime.shared_insert(marker);
        let registry = ModuleRegistry::new();
        let provider = ServerForumNotificationRecipientContextPort::shared(&runtime, &registry)
            .expect("compose recipient provider");
        let mut extensions = rustok_core::ModuleRuntimeExtensions::default();
        extensions.insert(provider);
        runtime.shared_insert(Arc::new(extensions));

        drop(runtime);
        assert!(weak.upgrade().is_none());
    }

    #[test]
    fn recipient_context_preserves_bounded_read_metadata() {
        let tenant_id = uuid::Uuid::new_v4();
        let recipient_id = uuid::Uuid::new_v4();
        let caller = caller_context(tenant_id);
        let request = ForumNotificationRecipientContextRequest::new(
            StorageScope::try_from(tenant_id).unwrap(),
            recipient_id,
        )
        .expect("request should be valid");

        let result = build_recipient_context(
            &caller,
            &request,
            UserRole::Customer,
            vec![Permission::new(
                Resource::ForumTopics,
                rustok_api::Action::Read,
            )],
        )
        .expect("recipient context should be built");

        assert_eq!(result.tenant_id, tenant_id.to_string());
        assert_eq!(result.actor, PortActor::user(recipient_id.to_string()));
        assert_eq!(result.roles, vec!["customer"]);
        assert_eq!(result.claims, vec!["forum_topics:read"]);
        assert_eq!(result.locale, caller.locale);
        assert_eq!(result.channel, caller.channel);
        assert_eq!(result.correlation_id, caller.correlation_id);
        assert_eq!(result.causation_id, caller.causation_id);
        assert_eq!(result.traceparent, caller.traceparent);
        assert_eq!(result.deadline_ms, caller.deadline_ms);
        assert!(result.idempotency_key.is_none());
    }

    #[test]
    fn recipient_context_does_not_reactivate_disabled_forum_grants() {
        let tenant_id = uuid::Uuid::new_v4();
        let request = ForumNotificationRecipientContextRequest::new(
            StorageScope::try_from(tenant_id).unwrap(),
            uuid::Uuid::new_v4(),
        )
        .expect("request should be valid");
        let availability = rustok_rbac::PermissionAvailability::new(
            std::collections::BTreeMap::from([(
                "forum_topics:read".to_string(),
                "forum".to_string(),
            )]),
            std::collections::BTreeSet::new(),
        );
        let permissions =
            filter_active_permissions(vec![Permission::FORUM_TOPICS_READ], Some(availability));
        let error = build_recipient_context(
            &caller_context(tenant_id),
            &request,
            UserRole::Customer,
            permissions,
        )
        .expect_err("disabled module permissions must not authorize recipients");

        assert_eq!(error.kind, PortErrorKind::Forbidden);
    }

    #[test]
    fn recipient_context_does_not_preserve_disabled_moderation_grants() {
        let tenant_id = uuid::Uuid::new_v4();
        let recipient_id = uuid::Uuid::new_v4();
        let request = ForumNotificationRecipientContextRequest::new(
            StorageScope::try_from(tenant_id).unwrap(),
            recipient_id,
        )
        .expect("request should be valid");
        let availability = rustok_rbac::PermissionAvailability::new(
            std::collections::BTreeMap::from([(
                "forum_topics:moderate".to_string(),
                "forum".to_string(),
            )]),
            std::collections::BTreeSet::new(),
        );
        let permissions = filter_active_permissions(
            vec![Permission::FORUM_TOPICS_MODERATE, Permission::USERS_READ],
            Some(availability),
        );
        let result = build_recipient_context(
            &caller_context(tenant_id),
            &request,
            UserRole::Customer,
            permissions,
        )
        .expect("other active permissions may remain in the context");

        assert!(result.claims.contains(&Permission::USERS_READ.to_string()));
        assert!(
            !result
                .claims
                .contains(&Permission::FORUM_TOPICS_MODERATE.to_string())
        );
    }

    #[test]
    fn recipient_context_rejects_empty_authority() {
        let tenant_id = uuid::Uuid::new_v4();
        let request = ForumNotificationRecipientContextRequest::new(
            StorageScope::try_from(tenant_id).unwrap(),
            uuid::Uuid::new_v4(),
        )
        .expect("request should be valid");
        let error = build_recipient_context(
            &caller_context(tenant_id),
            &request,
            UserRole::Customer,
            Vec::new(),
        )
        .expect_err("empty authority must fail closed");

        assert_eq!(error.kind, PortErrorKind::Forbidden);
    }

    #[test]
    fn recipient_context_rejects_user_caller() {
        let tenant_id = uuid::Uuid::new_v4();
        let recipient_id = uuid::Uuid::new_v4();
        let caller = PortContext::new(
            tenant_id.to_string(),
            PortActor::user(uuid::Uuid::new_v4().to_string()),
            "en",
            "recipient-context-user-test",
        )
        .with_deadline(Duration::from_secs(3));
        let request = ForumNotificationRecipientContextRequest::new(
            StorageScope::try_from(tenant_id).unwrap(),
            recipient_id,
        )
        .expect("request should be valid");

        let error = validate_request(&caller, &request)
            .expect_err("user caller must not resolve another recipient authority");
        assert_eq!(error.kind, PortErrorKind::Forbidden);
    }
}
