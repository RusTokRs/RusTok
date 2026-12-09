use std::path::{Path, PathBuf};

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("apps/server should live under workspace root")
        .to_path_buf()
}

fn source(relative: &str) -> String {
    let path = repo_root().join(relative);
    std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("failed to read {}: {error}", path.display()))
}

#[test]
fn rbac_invalidation_startup_is_serialized_supervised_and_runtime_owned() {
    let rbac = source("apps/server/src/services/rbac_cache_invalidation.rs");
    let event_runtime = source("apps/server/src/services/event_transport_factory.rs");

    for required in [
        "RbacCacheInvalidationListenerStartLock",
        "shared_insert_if_absent(RbacCacheInvalidationListenerStartLock::default())",
        "await_worker_startup_or_stop(&stop, start_lock.0.lock()).await",
        "AbortOnDropInvalidationTask",
        "RbacCacheInvalidationRuntime",
        "task.abort();",
        "existing.is_running()",
        "existing.abort();",
        "if let Err(error) = listener.recover_generation_and_clear().await",
        "startup_recovery_deferred",
        "cache: &CacheService",
        "publish_rbac_invalidation(\n        cache,",
        "publish_durable(&record)",
        "spawn_supervised_rbac_invalidation_worker",
        "AssertUnwindSafe(worker_factory()).catch_unwind().await",
        "local_worker_restart",
        "redis_worker_restart",
        "reconcile_worker_restart",
        "listener_handle_reports_terminal_workers",
        "invalidation_worker_supervisor_restarts_after_panic",
        "let runtime = RbacCacheInvalidationListenerHandle::new(",
        "ctx.shared_insert(runtime);",
    ] {
        assert!(
            rbac.contains(required),
            "RBAC startup must retain {required}"
        );
    }

    let startup_fn = rbac
        .find("pub async fn start_rbac_cache_invalidation_listener")
        .expect("start_rbac_cache_invalidation_listener must be defined");
    let startup_slice = &rbac[startup_fn..];
    let early_subscription = startup_slice
        .find("let initial_local = cache")
        .expect("RBAC listener must subscribe locally before startup recovery");
    let recovery = startup_slice
        .find("if let Err(error) = listener.recover_generation_and_clear().await")
        .expect("RBAC listener must attempt recovery before becoming publishable");
    let runtime_commit = startup_slice
        .rfind("ctx.shared_insert(runtime);")
        .expect("supervised RBAC runtime must be installed");
    assert!(early_subscription < recovery);
    assert!(recovery < runtime_commit);
    assert!(!rbac.contains("RBAC_INVALIDATION_CACHE_SERVICE"));
    let listener = event_runtime
        .find("start_rbac_cache_invalidation_listener(ctx, cache.clone())")
        .expect("event startup must initialize the RBAC invalidation listener");
    let publish = event_runtime
        .find("if !publish_event_runtime(")
        .expect("event runtime must be published");
    assert!(listener < publish);
    assert!(event_runtime.contains("CacheService must be initialized before the event runtime"));
}

#[test]
fn rbac_invalidation_publishers_use_their_runtime_owned_cache_service() {
    let invalidation = source("apps/server/src/services/rbac_cache_invalidation.rs");
    let provider = source("apps/server/src/services/auth_admin_mutation_provider.rs");
    let dispatcher = source("apps/server/src/services/module_event_dispatcher.rs");
    let admin = source("apps/server/src/services/auth_admin_mutation_provider/user_admin.rs");
    let committed = source("apps/server/src/services/rbac_committed_mutations.rs");
    let repair = source("apps/server/src/services/rbac_repair.rs");
    let graphql = source("apps/server/src/graphql/rbac_runtime.rs");

    assert!(!invalidation.contains("RBAC_INVALIDATION_CACHE_SERVICE"));
    assert!(invalidation.contains("cache: &CacheService"));
    assert!(provider.contains("cache_service: CacheService"));
    assert!(dispatcher.contains("ensure_cache_service(runtime_ctx)"));
    assert!(admin.contains("publish_user_rbac_invalidation(cache_service,"));
    assert!(committed.contains("cache_service: &CacheService"));
    assert!(repair.contains("cache_service: &CacheService"));
    assert!(graphql.contains("publish_all_rbac_invalidation(&self.cache_service, generation)"));
}

#[test]
fn rbac_invalidation_uses_one_transactionally_reserved_generation_sequence() {
    let rbac = source("apps/server/src/services/rbac_cache_invalidation.rs");
    let generation = source("apps/server/src/services/rbac_invalidation_generation.rs");
    let generation_store = source("crates/modules/rustok-rbac/src/invalidation_generation.rs");
    let exports = source("crates/modules/rustok-rbac/src/lib.rs");
    let committed = source("apps/server/src/services/rbac_committed_mutations.rs");
    let admin = source("apps/server/src/services/auth_admin_mutation_provider/user_admin.rs");
    let repair = source("apps/server/src/services/rbac_repair.rs");
    let runtime = source("apps/server/src/services/rbac_runtime.rs");
    let tracker = source("crates/modules/rustok-cache/src/bounded_invalidation.rs");

    for required in [
        "read_rbac_invalidation_generation",
        "RbacInvalidationGenerationState",
        "durable_state.observe_applied(generation)",
        "contiguous_reused_generation_clears_actual_subject",
        "RBAC_PERMISSION_RECONCILE_INTERVAL",
        "RBAC_PERMISSION_INVALIDATE_ALL_KEY",
        "RbacInvalidationTarget::All",
        "cache: &CacheService,",
        "reconcile_generation_if_advanced",
        "MissedTickBehavior::Skip",
        "periodic_reconciliation",
        "fanout_deferred",
        "redis_publish_deferred",
        "local_publish_deferred",
        "durable generation reconciliation",
        "CacheInvalidationPayloadError::OffsetRegressed",
        "superseded_rbac_acknowledgements_are_safe_noops",
        "invalidate_all_user_permissions_cache().await",
    ] {
        assert!(
            rbac.contains(required),
            "RBAC invalidation recovery must retain {required}"
        );
    }

    for required in [
        "rustok_rbac::reserve_permission_invalidation_generation(db)",
        "rustok_rbac::read_permission_invalidation_generation(db)",
        "RbacInvalidationGenerationWatchdogStartLock",
        "RbacInvalidationGenerationWatchdogHandle::new(task)",
        "supervise_rbac_invalidation_generation_watchdog",
        "applied_generation_state_is_monotonic",
    ] {
        assert!(
            generation.contains(required),
            "server generation adapter must retain {required}"
        );
    }
    for required in [
        "pub async fn reserve_permission_invalidation_generation(",
        "db: &DatabaseTransaction",
        "UPDATE rbac_invalidation_state",
        "read_permission_invalidation_generation(db).await",
        "reservation_is_rolled_back_with_the_owner_transaction",
    ] {
        assert!(
            generation_store.contains(required),
            "shared generation store must retain {required}"
        );
    }
    assert!(exports.contains("reserve_permission_invalidation_generation"));
    assert!(exports.contains("flush_static_relation_invalidation_generation"));
    assert!(generation.contains("rustok_rbac::flush_static_relation_invalidation_generation(db)"));
    assert!(!committed.contains("reserve_rbac_invalidation_generation(&tx)"));
    assert!(exports.contains("read_permission_invalidation_generation"));

    assert!(!rbac.contains("bump_cache_backend_generation"));
    assert!(!rbac.contains("RBAC_PERMISSION_GENERATION_PREFIX"));
    assert!(!rbac.contains("must not be retried blindly"));
    assert!(rbac.contains("DurableCacheInvalidationRecord::new("));
    assert!(rbac.contains("            generation,"));

    for (mutation, watermark) in [
        (&committed, "flush_rbac_static_relation_generation(&tx)"),
        (&admin, "flush_rbac_static_relation_generation(&tx)"),
        (&admin, "reserve_rbac_invalidation_generation(&tx)"),
        (&repair, "reserve_rbac_invalidation_generation(&tx)"),
    ] {
        let reserve = mutation
            .find(watermark)
            .expect("committed RBAC mutation must establish a durable generation");
        let commit = mutation[reserve..]
            .find("tx.commit()")
            .map(|offset| reserve + offset)
            .expect("generation owner must commit after reservation");
        assert!(reserve < commit);
        assert!(
            mutation.contains("durable_generation reconciliation will recover")
                || mutation.contains("durable generation reconciliation will recover")
        );
    }

    assert!(committed.contains(
        "publish_user_rbac_invalidation(cache_service, tenant_id, user_id, durable_generation)"
    ));
    assert!(admin.contains(
        "publish_user_rbac_invalidation(cache_service, &tenant_id, &user_id, durable_generation)"
    ));
    assert!(repair.contains("publish_all_rbac_invalidation(cache_service, durable_generation)"));
    assert!(!repair.contains("publish_user_rbac_invalidation"));

    assert!(!rbac.contains("users::Entity::find()"));
    assert!(runtime.contains("pub(crate) async fn invalidate_all_user_permissions_cache()"));
    assert!(runtime.contains("USER_PERMISSION_CACHE.invalidate_all();"));
    assert!(runtime.contains("full_permission_cache_invalidation_removes_unknown_user_entries"));
    assert!(tracker.contains("if proposed < current"));
    assert!(
        tracker.contains("CacheInvalidationPayloadError::OffsetRegressed { current, proposed }")
    );
    assert!(
        tracker.contains("applied_acknowledgement_rejects_unseeded_skipped_or_regressed_offsets")
    );
}

#[test]
fn rbac_permission_cache_rejects_fills_superseded_by_invalidation() {
    let core = source("crates/modules/rustok-rbac/src/services/relation_permission_resolver.rs");
    let exports = source("crates/modules/rustok-rbac/src/lib.rs");
    let runtime = source("apps/server/src/services/rbac_runtime.rs");
    let request_scope = source("apps/server/src/services/rbac_request_scope.rs");

    for required in [
        "pub struct PermissionCacheLookup",
        "MAX_PERMISSION_CACHE_RESOLUTION_ATTEMPTS",
        "async fn lookup(",
        "async fn insert_if_current(",
        ") -> bool {",
        "cache.lookup(tenant_id, user_id).await.into_parts()",
        "resolver_retries_generation_checked_cache_publication",
        "continuous_invalidation_fails_closed_with_typed_error",
        "revoked_final_read_is_not_returned_when_publication_is_rejected",
        "Err(PermissionCacheResolutionError::Invalidated)",
    ] {
        assert!(
            core.contains(required),
            "RBAC cache core must retain {required}"
        );
    }
    assert!(exports.contains("PermissionCacheLookup"));

    for required in [
        "RBAC_PERMISSION_CACHE_GLOBAL_EPOCH",
        "RBAC_PERMISSION_CACHE_KEY_EPOCHS",
        "RBAC_PERMISSION_CACHE_EPOCH_STRIPES",
        "CachedPermissionSnapshot",
        "RBAC_PERMISSION_CACHE_LOOKUP_ATTEMPTS",
        "current_permission_cache_token(&key)",
        "advance_permission_cache_key_epoch(&key);",
        "advance_permission_cache_global_epoch();",
        "return false;",
        "stale_permission_fill_is_rejected_after_invalidation",
        "targeted_invalidation_preserves_an_unrelated_epoch_stripe",
        "assert!(!published);",
        "invalidate_current_rbac_request_scope(tenant_id, user_id)",
        "database_rejects_cross_tenant_role_links_and_loader_keeps_local_role",
    ] {
        assert!(
            runtime.contains(required),
            "RBAC Moka adapter must retain {required}"
        );
    }
    assert!(!runtime.contains("static RBAC_PERMISSION_CACHE_EPOCH: AtomicU64"));

    for required in [
        "struct RbacRequestScopeState",
        "valid: AtomicBool",
        "invalidate_current_rbac_request_scope",
        "exact_actor_invalidation_expires_the_request_snapshot",
        "unrelated_actor_invalidation_preserves_the_request_snapshot",
    ] {
        assert!(
            request_scope.contains(required),
            "RBAC request scope must retain {required}"
        );
    }

    let invalidate_impl = runtime
        .find("async fn invalidate(&self, tenant_id: &uuid::Uuid, user_id: &uuid::Uuid)")
        .expect("Moka adapter must implement invalidation");
    let request_scope_expiry = runtime[invalidate_impl..]
        .find("invalidate_current_rbac_request_scope(tenant_id, user_id)")
        .expect("adapter invalidation must expire the matching request scope");
    let key_epoch_advance = runtime[invalidate_impl..]
        .find("advance_permission_cache_key_epoch(&key);")
        .expect("targeted invalidation must advance its bounded key epoch");
    let physical_invalidation = runtime[invalidate_impl..]
        .find("USER_PERMISSION_CACHE.invalidate(&key).await;")
        .expect("adapter invalidation must remove the physical entry");
    assert!(request_scope_expiry < key_epoch_advance);
    assert!(key_epoch_advance < physical_invalidation);

    let conditional_insert = runtime
        .find("async fn insert_if_current(")
        .expect("Moka adapter must implement conditional insert");
    let conditional_insert = &runtime[conditional_insert..];
    assert!(conditional_insert.contains(") -> bool {"));
    assert!(conditional_insert.contains("current_permission_cache_token(&key) != Some(token)"));
    assert!(conditional_insert.contains("return false;"));
    assert!(conditional_insert.contains("true\n    }"));
}

#[test]
fn invalidated_request_scope_blocks_unscoped_fallbacks() {
    let scope = source("apps/server/src/services/rbac_request_scope.rs");
    let runtime = source("apps/server/src/services/rbac_runtime.rs");
    let service = source("apps/server/src/services/rbac_service.rs");

    assert!(scope.contains("state.scope.matches(tenant_id, actor_id) && !state.is_valid()"));
    assert!(scope.contains("checked_scope_read_distinguishes_absence_from_invalidation"));
    assert!(scope.contains("invalidate_current_rbac_request_scope_for_all"));
    let full = runtime
        .split("pub(crate) async fn invalidate_all_user_permissions_cache()")
        .nth(1)
        .expect("full invalidation");
    assert!(
        full.find("invalidate_current_rbac_request_scope_for_all()")
            .unwrap()
            < full
                .find("advance_permission_cache_global_epoch()")
                .unwrap()
    );
    let request_resolver = runtime
        .split("impl PermissionResolver for RequestPermissionResolver")
        .nth(1)
        .unwrap()
        .split("#[derive(Clone, Copy)]")
        .next()
        .unwrap();
    assert!(
        request_resolver.find("checked_permissions_for").unwrap()
            < request_resolver
                .find("self.runtime.resolve_permissions")
                .unwrap()
    );
    for (method, next, fallback) in [
        (
            "pub async fn get_user_permissions(",
            "pub async fn get_user_role(",
            "Self::resolver(db)",
        ),
        (
            "pub async fn get_user_role(",
            "pub async fn get_user_ids_for_role(",
            "Self::get_user_role_authoritative",
        ),
    ] {
        let body = service
            .split(method)
            .nth(1)
            .unwrap()
            .split(next)
            .next()
            .unwrap();
        let checked = if method.contains("permissions") {
            "checked_permissions_for"
        } else {
            "checked_role_for"
        };
        assert!(body.find(checked).unwrap() < body.find(fallback).unwrap());
    }
    assert!(service.contains("invalidated_request_scope_never_falls_back_to_unscoped_grants"));
}

#[test]
fn authenticated_graphql_http_reads_revalidate_before_delivering_response_data() {
    let handler = source("apps/server/src/controllers/graphql.rs");
    let security = source("apps/server/src/graphql/security.rs");
    let execute = security
        .split("    async fn execute(")
        .nth(1)
        .unwrap()
        .split("#[cfg(test)]")
        .next()
        .unwrap();
    assert!(handler.contains(".data(AuthenticatedHttpQueryDelivery)"));
    assert!(execute.contains("data_opt::<SelectedQueryOperation>()"));
    assert!(
        execute.find("next.run(ctx, operation_name).await").unwrap()
            < execute.find("revalidate_graphql_scope(").unwrap()
    );
    assert!(execute.contains("return Response::from_errors"));
}

#[test]
fn graphql_root_authority_gate_precedes_followup_resolvers_and_membership_lookup() {
    let security = source("apps/server/src/graphql/security.rs");
    let schema = source("apps/server/src/graphql/schema.rs");
    let host = source("apps/server/src/graphql/rbac_runtime.rs");
    let owner = source("crates/modules/rustok-rbac/src/graphql/mutation.rs");

    assert!(schema.contains(".extension(GraphqlSecurityPolicy)"));
    assert!(schema.contains(".data(rbac_role_writer)"));
    let resolve = security
        .split("    async fn resolve(")
        .nth(1)
        .unwrap()
        .split("    async fn prepare_request(")
        .next()
        .unwrap();
    assert!(resolve.contains("info.path_node.parent.is_none()"));
    assert!(
        resolve.find("ensure_scope_authority").unwrap()
            < resolve.find("next.run(ctx, info).await").unwrap()
    );
    assert!(resolve.contains("ensure_graphql_scope_binding"));
    assert!(resolve.contains("SelectedMutationOperation"));
    assert!(resolve.contains("info.path_node.to_string_vec()"));
    assert!(security.contains("attached_scope_requires_matching_live_task_authority"));
    assert!(
        security.contains("invalidated_query_blocks_nested_read_even_with_immutable_auth_context")
    );
    assert!(security.contains("invalidated_scope_blocks_later_root_but_keeps_committed_receipt"));
    assert!(security.contains("unrelated_invalidation_does_not_block_later_root"));
    let invalidation = host
        .split("    async fn invalidate_role_users(")
        .nth(1)
        .unwrap()
        .split("fn map_auth_admin_error")
        .next()
        .unwrap();
    assert!(
        invalidation
            .find("invalidate_current_rbac_request_scope_for_all()")
            .unwrap()
            < invalidation.find("self.db.get_database_backend()").unwrap()
    );
    assert!(host.contains("role_membership_lookup_failure_still_invalidates_current_scope"));
    assert!(owner.contains("role_permissions_committed(&tenant.id, &role_id, generation)"));
}

#[test]
fn graphql_grant_replacement_reserves_generation_before_commit_and_notifies_after() {
    let owner = source("crates/modules/rustok-rbac/src/graphql/mutation.rs");
    let runtime = source("crates/modules/rustok-rbac/src/graphql/runtime.rs");
    let host = source("apps/server/src/graphql/rbac_runtime.rs");
    let tests = source("crates/modules/rustok-rbac/tests/role_crud_invariants.rs");
    let update = owner
        .split("    async fn update_role(")
        .nth(1)
        .unwrap()
        .split("    /// Delete a role.")
        .next()
        .unwrap();
    let grant_write = update
        .find("DELETE FROM role_permissions WHERE role_id = ?")
        .unwrap();
    let flush = update
        .find("crate::flush_static_relation_invalidation_generation(&tx)")
        .unwrap();
    let compare = update.find("if current_grants == desired").unwrap();
    let commit = update.find("tx.commit()").unwrap();
    let notify = update
        .find(".role_permissions_committed(&tenant.id, &role_id, generation)")
        .unwrap();
    assert!(compare < grant_write && grant_write < flush && flush < commit && commit < notify);
    assert!(update.contains("if permissions_updated"));
    assert!(update.contains("parsed_update_permissions.is_some() && unchanged_grants.is_none()"));
    assert!(!update.contains("crate::reserve_permission_invalidation_generation(&tx)"));
    assert!(runtime.contains("self.invalidate_role_users(tenant_id, role_id).await"));
    let notify_host = host
        .split("    async fn role_permissions_committed(")
        .nth(1)
        .unwrap()
        .split("    async fn invalidate_role_users(")
        .next()
        .unwrap();
    assert!(
        notify_host
            .find("invalidate_all_user_permissions_cache().await")
            .unwrap()
            < notify_host
                .find("publish_all_rbac_invalidation(&self.cache_service, generation)")
                .unwrap()
    );
    for required in [
        "role_grant_edit_commits_generation_and_notifies_after_commit",
        "role_grant_edit_rolls_back_if_generation_is_missing_or_exhausted",
        "role_grant_write_failure_rolls_back_without_advancing_generation",
        "suppressed_role_grant_insert_or_delete_rolls_back",
        "role_grant_edit_callback_failure_does_not_undo_commit",
        "generation_callback_defaults_to_legacy_membership_hook",
    ] {
        assert!(tests.contains(required));
    }
    assert!(host.contains("committed_grant_notification_clears_cache_and_calling_scope"));
}
