//! Tenant deletion must pre-admit the complete Auth child graph before native FK cascades.
use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::{ConnectionTrait, DatabaseBackend};

#[derive(DeriveMigrationName)]
pub struct Migration;

const POSTGRES: &str = r#"
CREATE FUNCTION rustok_auth_fence_tenant_parent_cascade() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    -- The tenant tuple is already locked by DELETE. Reserve all Auth child
    -- relation modes first, then exact parent rows, then nested children.
    -- Every row probe is NOWAIT: a tenant cascade must never wait while it
    -- owns the outer tenant row and a child owner may still need later fences.
    LOCK TABLE oauth_apps, users, sessions, session_refresh_history,
        auth_invites, auth_invite_consumptions, auth_email_change_requests,
        oauth_tokens, oauth_authorization_codes, oauth_consents,
        oauth_app_translations IN ROW EXCLUSIVE MODE NOWAIT;

    PERFORM rustok_auth_require_cascade_visibility(ARRAY[
        'oauth_apps'::regclass, 'users'::regclass, 'sessions'::regclass,
        'session_refresh_history'::regclass, 'auth_invites'::regclass,
        'auth_invite_consumptions'::regclass, 'auth_email_change_requests'::regclass,
        'oauth_tokens'::regclass, 'oauth_authorization_codes'::regclass,
        'oauth_consents'::regclass, 'oauth_app_translations'::regclass
    ]);

    -- Keep the established OAuth-app -> user -> credential-child order.
    PERFORM 1 FROM oauth_apps WHERE tenant_id = OLD.id
        ORDER BY id FOR UPDATE NOWAIT;
    PERFORM 1 FROM users WHERE tenant_id = OLD.id
        ORDER BY id FOR UPDATE NOWAIT;
    PERFORM 1 FROM sessions WHERE tenant_id = OLD.id
        ORDER BY id FOR UPDATE NOWAIT;
    PERFORM 1 FROM session_refresh_history h
        WHERE EXISTS (
            SELECT 1 FROM sessions s
            WHERE s.id = h.session_id AND s.tenant_id = OLD.id
        )
        ORDER BY h.session_id, h.token_hash FOR UPDATE OF h NOWAIT;
    PERFORM 1 FROM auth_invites WHERE tenant_id = OLD.id
        ORDER BY id FOR UPDATE NOWAIT;
    PERFORM 1 FROM auth_invite_consumptions WHERE tenant_id = OLD.id
        ORDER BY id FOR UPDATE NOWAIT;
    PERFORM 1 FROM auth_email_change_requests WHERE tenant_id = OLD.id
        ORDER BY id FOR UPDATE NOWAIT;
    PERFORM 1 FROM oauth_tokens WHERE tenant_id = OLD.id
        ORDER BY id FOR UPDATE NOWAIT;
    PERFORM 1 FROM oauth_authorization_codes WHERE tenant_id = OLD.id
        ORDER BY id FOR UPDATE NOWAIT;
    PERFORM 1 FROM oauth_consents WHERE tenant_id = OLD.id
        ORDER BY id FOR UPDATE NOWAIT;
    PERFORM 1 FROM oauth_app_translations WHERE tenant_id = OLD.id
        ORDER BY id FOR UPDATE NOWAIT;

    -- Native FK actions remain the only writers of the cascade effects.
    RETURN OLD;
EXCEPTION WHEN lock_not_available THEN
    RAISE EXCEPTION 'Auth tenant cascade child fence busy' USING ERRCODE = '55P03';
END; $$;

CREATE TRIGGER auth_tenant_cascade_fence BEFORE DELETE ON tenants
FOR EACH ROW EXECUTE FUNCTION rustok_auth_fence_tenant_parent_cascade();
"#;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        match manager.get_database_backend() {
            DatabaseBackend::Postgres => {
                manager
                    .get_connection()
                    .execute_unprepared(POSTGRES)
                    .await?;
                Ok(())
            }
            // SQLite serializes writers; its native FK cascade remains atomic.
            DatabaseBackend::Sqlite => Ok(()),
            _ => Err(DbErr::Migration(
                "unsupported Auth tenant cascade fence database".into(),
            )),
        }
    }

    async fn down(&self, _: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Migration(
            "Auth tenant cascade fence cannot be downgraded safely".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sea_orm_migration::sea_orm::{
        Database, DatabaseConnection, DatabaseTransaction, Statement, TransactionTrait,
    };
    use std::time::Duration;
    use uuid::Uuid;

    const T: &str = "10000000-0000-0000-0000-000000000001";
    const OTHER_TENANT: &str = "10000000-0000-0000-0000-000000000002";
    const U: &str = "20000000-0000-0000-0000-000000000001";
    const OTHER_USER: &str = "20000000-0000-0000-0000-000000000002";
    const A: &str = "30000000-0000-0000-0000-000000000001";
    const OTHER_APP: &str = "30000000-0000-0000-0000-000000000002";
    const S: &str = "40000000-0000-0000-0000-000000000001";
    const OTHER_SESSION: &str = "40000000-0000-0000-0000-000000000002";
    const TOKEN: &str = "50000000-0000-0000-0000-000000000001";
    const OTHER_TOKEN: &str = "50000000-0000-0000-0000-000000000002";
    const SERVICE_TOKEN: &str = "50000000-0000-0000-0000-000000000003";
    const RECEIPT: &str = "60000000-0000-0000-0000-000000000001";
    const OTHER_RECEIPT: &str = "60000000-0000-0000-0000-000000000002";

    async fn tx(db: &DatabaseConnection, schema: &str) -> DatabaseTransaction {
        let tx = db.begin().await.unwrap();
        tx.execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
            .await
            .unwrap();
        tx
    }

    async fn count(tx: &DatabaseTransaction, table: &str, condition: &str) -> i64 {
        tx.query_one_raw(Statement::from_string(
            DatabaseBackend::Postgres,
            format!("SELECT COUNT(*) AS count FROM {table} WHERE {condition}"),
        ))
        .await
        .unwrap()
        .unwrap()
        .try_get("", "count")
        .unwrap()
    }

    async fn reject_busy(db: &DatabaseConnection, schema: &str, lock: &str, deletion: &str) {
        let holder = tx(db, schema).await;
        holder.execute_unprepared(lock).await.unwrap();
        let writer = tx(db, schema).await;
        let error =
            tokio::time::timeout(Duration::from_secs(3), writer.execute_unprepared(deletion))
                .await
                .expect("tenant cascade admission must not wait")
                .expect_err("busy Auth descendant must reject tenant deletion");
        assert_eq!(
            rustok_core::resilience::retry::PostgresTransactionConflict::classify(
                DatabaseBackend::Postgres,
                &error,
            ),
            Some(rustok_core::resilience::retry::PostgresTransactionConflict::LockUnavailable),
        );
        writer.rollback().await.unwrap();
        holder.rollback().await.unwrap();
    }

    #[tokio::test]
    #[ignore = "requires RUSTOK_AUTH_TEST_DATABASE_URL and PostgreSQL schema creation privileges"]
    async fn postgres_tenant_cascade_prelocks_the_auth_graph_and_preserves_other_tenants() {
        let db = Database::connect(std::env::var("RUSTOK_AUTH_TEST_DATABASE_URL").unwrap())
            .await
            .unwrap();
        assert_eq!(db.get_database_backend(), DatabaseBackend::Postgres);
        let schema = format!("auth_tenant_cascade_{}", Uuid::new_v4().simple());
        db.execute_unprepared(&format!("CREATE SCHEMA {schema}"))
            .await
            .unwrap();

        let setup = tx(&db, &schema).await;
        setup.execute_unprepared(&format!(
            "CREATE TABLE tenants (id UUID PRIMARY KEY);
             CREATE TABLE users (
                 id UUID PRIMARY KEY, tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
                 UNIQUE (tenant_id,id)
             );
             CREATE TABLE oauth_apps (
                 id UUID PRIMARY KEY, tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
                 UNIQUE (tenant_id,id)
             );
             CREATE TABLE sessions (
                 id UUID PRIMARY KEY, tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
                 user_id UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE
             );
             CREATE TABLE session_refresh_history (
                 token_hash TEXT PRIMARY KEY, session_id UUID NOT NULL REFERENCES sessions(id) ON DELETE CASCADE
             );
             CREATE TABLE auth_invites (
                 id UUID PRIMARY KEY, tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
                 issued_by UUID REFERENCES users(id) ON DELETE SET NULL
             );
             CREATE TABLE auth_invite_consumptions (
                 id UUID PRIMARY KEY, tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
                 user_id UUID REFERENCES users(id) ON DELETE SET NULL
             );
             CREATE TABLE auth_email_change_requests (
                 id UUID PRIMARY KEY, tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
                 user_id UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE
             );
             CREATE TABLE oauth_tokens (
                 id UUID PRIMARY KEY,
                 family_id UUID NOT NULL REFERENCES oauth_tokens(id) DEFERRABLE INITIALLY DEFERRED,
                 tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
                 app_id UUID NOT NULL, user_id UUID,
                 FOREIGN KEY (tenant_id,app_id) REFERENCES oauth_apps(tenant_id,id) ON DELETE CASCADE,
                 FOREIGN KEY (tenant_id,user_id) REFERENCES users(tenant_id,id) ON DELETE CASCADE
             );
             CREATE TABLE oauth_authorization_codes (
                 id UUID PRIMARY KEY, tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
                 app_id UUID NOT NULL, user_id UUID NOT NULL,
                 FOREIGN KEY (tenant_id,app_id) REFERENCES oauth_apps(tenant_id,id) ON DELETE CASCADE,
                 FOREIGN KEY (tenant_id,user_id) REFERENCES users(tenant_id,id) ON DELETE CASCADE
             );
             CREATE TABLE oauth_consents (LIKE oauth_authorization_codes INCLUDING ALL);
             ALTER TABLE oauth_consents ADD FOREIGN KEY (tenant_id,app_id)
                 REFERENCES oauth_apps(tenant_id,id) ON DELETE CASCADE;
             ALTER TABLE oauth_consents ADD FOREIGN KEY (tenant_id,user_id)
                 REFERENCES users(tenant_id,id) ON DELETE CASCADE;
             CREATE TABLE oauth_app_translations (
                 id UUID PRIMARY KEY, tenant_id UUID NOT NULL, app_id UUID NOT NULL,
                 FOREIGN KEY (tenant_id,app_id) REFERENCES oauth_apps(tenant_id,id) ON DELETE CASCADE
             );
             INSERT INTO tenants VALUES ('{T}'), ('{OTHER_TENANT}');
             INSERT INTO users VALUES ('{U}','{T}'), ('{OTHER_USER}','{OTHER_TENANT}');
             INSERT INTO oauth_apps VALUES ('{A}','{T}'), ('{OTHER_APP}','{OTHER_TENANT}');
             INSERT INTO sessions VALUES ('{S}','{T}','{U}'), ('{OTHER_SESSION}','{OTHER_TENANT}','{OTHER_USER}');
             INSERT INTO session_refresh_history VALUES ('target-history','{S}'), ('other-history','{OTHER_SESSION}');
             INSERT INTO auth_invites VALUES ('{RECEIPT}','{T}','{U}'), ('{OTHER_RECEIPT}','{OTHER_TENANT}','{OTHER_USER}');
             INSERT INTO auth_invite_consumptions VALUES ('{RECEIPT}','{T}','{U}'), ('{OTHER_RECEIPT}','{OTHER_TENANT}','{OTHER_USER}');
             INSERT INTO auth_email_change_requests VALUES ('{RECEIPT}','{T}','{U}'), ('{OTHER_RECEIPT}','{OTHER_TENANT}','{OTHER_USER}');
             INSERT INTO oauth_tokens VALUES
                 ('{TOKEN}','{TOKEN}','{T}','{A}','{U}'),
                 ('{OTHER_TOKEN}','{OTHER_TOKEN}','{OTHER_TENANT}','{OTHER_APP}','{OTHER_USER}'),
                 ('{SERVICE_TOKEN}','{SERVICE_TOKEN}','{T}','{A}',NULL);
             INSERT INTO oauth_authorization_codes VALUES ('{RECEIPT}','{T}','{A}','{U}'),
                 ('{OTHER_RECEIPT}','{OTHER_TENANT}','{OTHER_APP}','{OTHER_USER}');
             INSERT INTO oauth_consents VALUES ('{RECEIPT}','{T}','{A}','{U}'),
                 ('{OTHER_RECEIPT}','{OTHER_TENANT}','{OTHER_APP}','{OTHER_USER}');
             INSERT INTO oauth_app_translations VALUES ('{RECEIPT}','{T}','{A}'),
                 ('{OTHER_RECEIPT}','{OTHER_TENANT}','{OTHER_APP}');"
        ))
        .await
        .unwrap();

        super::super::m20261127_000007_fence_auth_credential_parents::Migration
            .up(&SchemaManager::new(&setup))
            .await
            .unwrap();
        super::super::m20261128_000003_fence_auth_parent_cascades::Migration
            .up(&SchemaManager::new(&setup))
            .await
            .unwrap();
        Migration.up(&SchemaManager::new(&setup)).await.unwrap();
        setup.commit().await.unwrap();

        let delete_tenant = format!("DELETE FROM tenants WHERE id = '{T}'");
        for lock in [
            format!("SELECT id FROM oauth_apps WHERE id = '{A}' FOR UPDATE"),
            format!("SELECT id FROM users WHERE id = '{U}' FOR UPDATE"),
            format!("SELECT id FROM sessions WHERE id = '{S}' FOR UPDATE"),
            "SELECT token_hash FROM session_refresh_history WHERE token_hash = 'target-history' FOR UPDATE".to_string(),
            format!("SELECT id FROM auth_invites WHERE id = '{RECEIPT}' FOR UPDATE"),
            format!("SELECT id FROM auth_invite_consumptions WHERE id = '{RECEIPT}' FOR UPDATE"),
            format!("SELECT id FROM auth_email_change_requests WHERE id = '{RECEIPT}' FOR UPDATE"),
            format!("SELECT id FROM oauth_tokens WHERE id = '{TOKEN}' FOR UPDATE"),
            format!("SELECT id FROM oauth_authorization_codes WHERE id = '{RECEIPT}' FOR UPDATE"),
            format!("SELECT id FROM oauth_consents WHERE id = '{RECEIPT}' FOR UPDATE"),
            format!("SELECT id FROM oauth_app_translations WHERE id = '{RECEIPT}' FOR UPDATE"),
            "LOCK TABLE oauth_apps IN SHARE MODE".to_string(),
            "LOCK TABLE users IN SHARE MODE".to_string(),
            "LOCK TABLE oauth_tokens IN SHARE MODE".to_string(),
        ] {
            reject_busy(&db, &schema, &lock, &delete_tenant).await;
        }

        // The outer fence is tenant-scoped: a busy child in another tenant
        // must not block or be deleted by this tenant's cascade.
        let holder = tx(&db, &schema).await;
        holder
            .execute_unprepared(&format!(
                "SELECT id FROM sessions WHERE id = '{OTHER_SESSION}' FOR UPDATE"
            ))
            .await
            .unwrap();
        let writer = tx(&db, &schema).await;
        tokio::time::timeout(
            Duration::from_secs(3),
            writer.execute_unprepared(&delete_tenant),
        )
        .await
        .expect("unrelated tenant rows must not block deletion")
        .unwrap();
        assert_eq!(
            count(
                &writer,
                "users",
                "tenant_id = '10000000-0000-0000-0000-000000000001'"
            )
            .await,
            0
        );
        assert_eq!(
            count(
                &writer,
                "oauth_apps",
                "tenant_id = '10000000-0000-0000-0000-000000000001'"
            )
            .await,
            0
        );
        assert_eq!(count(&writer, "sessions", "TRUE").await, 1);
        assert_eq!(count(&writer, "session_refresh_history", "TRUE").await, 1);
        assert_eq!(count(&writer, "oauth_tokens", "TRUE").await, 1);
        assert_eq!(count(&writer, "oauth_app_translations", "TRUE").await, 1);
        writer.commit().await.unwrap();
        holder.rollback().await.unwrap();

        db.execute_unprepared(&format!("DROP SCHEMA {schema} CASCADE"))
            .await
            .unwrap();
    }
}
