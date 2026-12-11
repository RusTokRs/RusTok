use sea_orm::{
    ConnectionTrait, DatabaseConnection, DatabaseTransaction, DbBackend, Statement,
    TransactionTrait,
};
use uuid::Uuid;

use crate::{
    AuthError, AuthLifecycleMutationError, DEFAULT_MIN_PASSWORD_LENGTH_CHARS, hash_password_async,
    normalize_display_name, normalize_email, validate_password_policy,
};

fn bootstrap_validation_error(error: AuthError) -> AuthLifecycleMutationError {
    match error {
        AuthError::Validation(message) => AuthLifecycleMutationError::Validation(message),
        other => internal_bootstrap_error(other),
    }
}

fn internal_bootstrap_error<E>(error: E) -> AuthLifecycleMutationError
where
    E: std::fmt::Display,
{
    tracing::error!(
        error = %error,
        "Auth user bootstrap operation failed"
    );
    AuthLifecycleMutationError::Internal("Auth user bootstrap operation failed".to_string())
}

fn normalize_bootstrap_email(email: &str) -> String {
    email.trim().to_lowercase()
}

/// Narrow identity input for bootstrap and installer workflows.
///
/// Role assignment is deliberately excluded: it belongs to the RBAC owner and
/// is composed separately by the installer seed workflow.
#[derive(Clone, PartialEq, Eq)]
pub struct AuthUserBootstrapRequest {
    pub tenant_id: Uuid,
    pub email: String,
    pub name: String,
    pub password: String,
    /// True only for an operator-provisioned bootstrap identity.
    pub email_verified: bool,
}

impl std::fmt::Debug for AuthUserBootstrapRequest {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("AuthUserBootstrapRequest")
            .field("tenant_id", &self.tenant_id)
            .field("email", &"<redacted>")
            .field("name", &"<redacted>")
            .field("password", &"<redacted>")
            .field("email_verified", &self.email_verified)
            .finish()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuthUserBootstrapRecord {
    pub id: Uuid,
    pub email: String,
    pub created: bool,
}

/// Database-backed adapter for idempotent auth-user provisioning.
///
/// It keeps user persistence and credential hashing inside the auth owner while
/// allowing installer and standalone CLI composition without server models.
pub struct AuthUserBootstrapDbWriter {
    db: DatabaseConnection,
}

impl AuthUserBootstrapDbWriter {
    pub fn new(db: DatabaseConnection) -> Self {
        Self { db }
    }

    pub async fn ensure_user(
        &self,
        request: AuthUserBootstrapRequest,
    ) -> Result<AuthUserBootstrapRecord, AuthLifecycleMutationError> {
        let tx = self.db.begin().await.map_err(internal_bootstrap_error)?;
        match Self::ensure_user_on(&tx, request).await {
            Ok(record) => {
                tx.commit().await.map_err(internal_bootstrap_error)?;
                Ok(record)
            }
            Err(error) => {
                if let Err(rollback_error) = tx.rollback().await {
                    tracing::error!(
                        error = %rollback_error,
                        "Auth user bootstrap rollback failed"
                    );
                    return Err(internal_bootstrap_error(rollback_error));
                }
                Err(error)
            }
        }
    }

    /// Ensure a bootstrap identity on a caller-owned transaction.
    ///
    /// The tenant admission fence is acquired before any identity write and
    /// remains held so the caller can compose RBAC assignment in the same
    /// atomic commit boundary. Argon2 runs before that fence is acquired.
    pub async fn ensure_user_on(
        db: &DatabaseTransaction,
        request: AuthUserBootstrapRequest,
    ) -> Result<AuthUserBootstrapRecord, AuthLifecycleMutationError> {
        let backend = db.get_database_backend();
        ensure_supported_backend(backend)?;
        if request.tenant_id.is_nil() {
            return Err(AuthLifecycleMutationError::Validation(
                "tenant_id must not be nil for user bootstrap".to_string(),
            ));
        }
        let email = normalize_email(&request.email).map_err(bootstrap_validation_error)?;
        tracing::debug!(tenant_id = %request.tenant_id, "Ensuring auth user bootstrap identity");

        if !tenant_is_active_on(db, request.tenant_id).await? {
            return Err(AuthLifecycleMutationError::TenantUnavailable);
        }

        // Idempotency is about the identity, not the unused replacement
        // password/name supplied by a repeated installer invocation.
        if Self::find_user_on(db, request.tenant_id, &email)
            .await?
            .is_some()
        {
            if !crate::lock_active_auth_tenant(db, request.tenant_id)
                .await
                .map_err(internal_bootstrap_error)?
            {
                return Err(AuthLifecycleMutationError::TenantUnavailable);
            }
            return Self::find_user_on(db, request.tenant_id, &email)
                .await?
                .ok_or_else(|| {
                    AuthLifecycleMutationError::Internal(
                        "bootstrap identity changed while acquiring tenant admission".to_string(),
                    )
                });
        }

        let name = match normalize_display_name(Some(&request.name))
            .map_err(bootstrap_validation_error)
            .and_then(|name| {
                name.ok_or_else(|| {
                    AuthLifecycleMutationError::Validation(
                        "name must not be empty for user bootstrap".to_string(),
                    )
                })
            }) {
            Ok(name) => name,
            Err(error) => {
                return existing_after_validation_failure(db, request.tenant_id, &email, error)
                    .await;
            }
        };

        // Installer bootstrap uses the platform floor. Runtime SuperAdmin
        // bootstrap uses the configured AuthConfig policy.
        if let Err(error) =
            validate_password_policy(&request.password, DEFAULT_MIN_PASSWORD_LENGTH_CHARS)
        {
            return existing_after_validation_failure(
                db,
                request.tenant_id,
                &email,
                bootstrap_validation_error(error),
            )
            .await;
        }

        let password_hash = match hash_password_async(request.password.clone()).await {
            Ok(hash) => hash,
            Err(error) => {
                return existing_after_validation_failure(
                    db,
                    request.tenant_id,
                    &email,
                    internal_bootstrap_error(error),
                )
                .await;
            }
        };

        if !crate::lock_active_auth_tenant(db, request.tenant_id)
            .await
            .map_err(internal_bootstrap_error)?
        {
            return Err(AuthLifecycleMutationError::TenantUnavailable);
        }
        if let Some(existing) = Self::find_user_on(db, request.tenant_id, &email).await? {
            return Ok(existing);
        }

        let user_id = rustok_core::generate_id();
        let sql = match backend {
            DbBackend::Sqlite => {
                "INSERT INTO users (id, tenant_id, email, password_hash, name, email_verified_at) VALUES (?1, ?2, ?3, ?4, ?5, CASE WHEN ?6 THEN STRFTIME('%Y-%m-%dT%H:%M:%f+00:00','now') ELSE NULL END) ON CONFLICT (tenant_id, email) DO NOTHING"
            }
            DbBackend::Postgres => {
                "INSERT INTO users (id, tenant_id, email, password_hash, name, email_verified_at) VALUES ($1, $2, $3, $4, $5, CASE WHEN $6 THEN CURRENT_TIMESTAMP ELSE NULL END) ON CONFLICT (tenant_id, email) DO NOTHING"
            }
            DbBackend::MySql => {
                return Err(AuthLifecycleMutationError::Internal(
                    "auth user bootstrap does not support mysql".to_string(),
                ));
            }
            _ => {
                return Err(AuthLifecycleMutationError::Internal(
                    "auth user bootstrap does not support this database backend".to_string(),
                ));
            }
        };
        let result = db
            .execute_raw(Statement::from_sql_and_values(
                backend,
                sql,
                vec![
                    user_id.into(),
                    request.tenant_id.into(),
                    email.clone().into(),
                    password_hash.clone().into(),
                    name.to_string().into(),
                    request.email_verified.into(),
                ],
            ))
            .await
            .map_err(internal_bootstrap_error)?;

        match result.rows_affected() {
            1 => {
                verify_inserted_user_on(
                    db,
                    request.tenant_id,
                    user_id,
                    &email,
                    &password_hash,
                    &name,
                    request.email_verified,
                )
                .await
            }
            0 => Self::find_user_on(db, request.tenant_id, &email)
                .await?
                .ok_or_else(|| {
                    AuthLifecycleMutationError::Internal(
                        "user bootstrap insert completed without a persisted identity".to_string(),
                    )
                }),
            _ => Err(AuthLifecycleMutationError::Internal(
                "user bootstrap insert affected an unexpected number of rows".to_string(),
            )),
        }
    }

    /// Reads an existing bootstrap identity without creating or updating it.
    ///
    /// Installer verification uses this owner-owned lookup instead of reaching
    /// into host user entities.
    pub async fn find_user(
        &self,
        tenant_id: Uuid,
        email: &str,
    ) -> Result<Option<AuthUserBootstrapRecord>, AuthLifecycleMutationError> {
        Self::find_user_on(&self.db, tenant_id, email).await
    }

    /// Read a bootstrap identity on a caller-owned connection or transaction.
    pub async fn find_user_on<C: ConnectionTrait>(
        db: &C,
        tenant_id: Uuid,
        email: &str,
    ) -> Result<Option<AuthUserBootstrapRecord>, AuthLifecycleMutationError> {
        Ok(Self::find_user_with_status_on(db, tenant_id, email)
            .await?
            .map(|(user, _)| user))
    }

    /// Read only an active bootstrap identity in the caller's snapshot, so
    /// the installer can check persisted role authority in that same snapshot.
    pub async fn find_active_user_on<C: ConnectionTrait>(
        db: &C,
        tenant_id: Uuid,
        email: &str,
    ) -> Result<Option<AuthUserBootstrapRecord>, AuthLifecycleMutationError> {
        let active = rustok_core::UserStatus::Active.to_string();
        Ok(Self::find_user_with_status_on(db, tenant_id, email)
            .await?
            .filter(|(_, status)| status == &active)
            .map(|(user, _)| user))
    }

    async fn find_user_with_status_on<C: ConnectionTrait>(
        db: &C,
        tenant_id: Uuid,
        email: &str,
    ) -> Result<Option<(AuthUserBootstrapRecord, String)>, AuthLifecycleMutationError> {
        let backend = db.get_database_backend();
        ensure_supported_backend(backend)?;
        if tenant_id.is_nil() || email.trim().is_empty() {
            return Ok(None);
        }
        tracing::debug!(tenant_id = %tenant_id, "Looking up bootstrap auth user");
        let email = normalize_bootstrap_email(email);
        let sql = match backend {
            DbBackend::Sqlite => {
                "SELECT id, email, status FROM users WHERE tenant_id = ?1 AND email = ?2 LIMIT 2"
            }
            DbBackend::Postgres => {
                "SELECT id, email, status FROM users WHERE tenant_id = $1 AND email = $2 LIMIT 2"
            }
            DbBackend::MySql => {
                return Err(AuthLifecycleMutationError::Internal(
                    "auth user bootstrap does not support mysql".to_string(),
                ));
            }
            _ => {
                return Err(AuthLifecycleMutationError::Internal(
                    "auth user bootstrap does not support this database backend".to_string(),
                ));
            }
        };
        let rows = db
            .query_all_raw(Statement::from_sql_and_values(
                backend,
                sql,
                vec![tenant_id.into(), email.into()],
            ))
            .await
            .map_err(internal_bootstrap_error)?;

        match rows.as_slice() {
            [] => Ok(None),
            [row] => Ok(Some((
                AuthUserBootstrapRecord {
                    id: row.try_get("", "id").map_err(internal_bootstrap_error)?,
                    email: row.try_get("", "email").map_err(internal_bootstrap_error)?,
                    created: false,
                },
                row.try_get("", "status")
                    .map_err(internal_bootstrap_error)?,
            ))),
            _ => Err(AuthLifecycleMutationError::Internal(
                "duplicate tenant-scoped auth identities were found".to_string(),
            )),
        }
    }
}

async fn tenant_is_active_on(
    db: &DatabaseTransaction,
    tenant_id: Uuid,
) -> Result<bool, AuthLifecycleMutationError> {
    let backend = db.get_database_backend();
    let sql = match backend {
        DbBackend::Sqlite => "SELECT id FROM tenants WHERE id = ?1 AND is_active = 1",
        DbBackend::Postgres => "SELECT id FROM tenants WHERE id = $1 AND is_active = TRUE",
        _ => {
            return Err(AuthLifecycleMutationError::Internal(
                "auth user bootstrap does not support this database backend".to_string(),
            ));
        }
    };
    Ok(db
        .query_one_raw(Statement::from_sql_and_values(
            backend,
            sql,
            vec![tenant_id.into()],
        ))
        .await
        .map_err(internal_bootstrap_error)?
        .is_some())
}

async fn existing_after_validation_failure(
    db: &DatabaseTransaction,
    tenant_id: Uuid,
    email: &str,
    error: AuthLifecycleMutationError,
) -> Result<AuthUserBootstrapRecord, AuthLifecycleMutationError> {
    if !crate::lock_active_auth_tenant(db, tenant_id)
        .await
        .map_err(internal_bootstrap_error)?
    {
        return Err(AuthLifecycleMutationError::TenantUnavailable);
    }
    match AuthUserBootstrapDbWriter::find_user_on(db, tenant_id, email).await? {
        Some(existing) => Ok(existing),
        None => Err(error),
    }
}

async fn verify_inserted_user_on(
    db: &DatabaseTransaction,
    tenant_id: Uuid,
    user_id: Uuid,
    email: &str,
    password_hash: &str,
    name: &str,
    email_verified: bool,
) -> Result<AuthUserBootstrapRecord, AuthLifecycleMutationError> {
    let backend = db.get_database_backend();
    let sql = match backend {
        DbBackend::Sqlite => {
            "SELECT id, tenant_id, email, password_hash, name, status, recovery_revision, CAST(failed_login_count AS BIGINT) AS failed_login_count, (email_verified_at IS NOT NULL) AS email_verified, (password_changed_at IS NOT NULL) AS password_changed, (locked_until IS NOT NULL) AS locked FROM users WHERE tenant_id = ?1 AND email = ?2 LIMIT 2"
        }
        DbBackend::Postgres => {
            "SELECT id, tenant_id, email, password_hash, name, status, recovery_revision, CAST(failed_login_count AS BIGINT) AS failed_login_count, (email_verified_at IS NOT NULL) AS email_verified, (password_changed_at IS NOT NULL) AS password_changed, (locked_until IS NOT NULL) AS locked FROM users WHERE tenant_id = $1 AND email = $2 LIMIT 2"
        }
        _ => {
            return Err(AuthLifecycleMutationError::Internal(
                "auth user bootstrap does not support this database backend".to_string(),
            ));
        }
    };
    let rows = db
        .query_all_raw(Statement::from_sql_and_values(
            backend,
            sql,
            vec![tenant_id.into(), email.to_string().into()],
        ))
        .await
        .map_err(internal_bootstrap_error)?;
    if rows.len() != 1 {
        return Err(AuthLifecycleMutationError::Internal(
            "user bootstrap insert did not retain exactly one persisted identity".to_string(),
        ));
    }
    let row = &rows[0];
    let persisted_id: Uuid = row.try_get("", "id").map_err(internal_bootstrap_error)?;
    let persisted_tenant: Uuid = row
        .try_get("", "tenant_id")
        .map_err(internal_bootstrap_error)?;
    let persisted_email: String = row.try_get("", "email").map_err(internal_bootstrap_error)?;
    let persisted_hash: String = row
        .try_get("", "password_hash")
        .map_err(internal_bootstrap_error)?;
    let persisted_name: Option<String> =
        row.try_get("", "name").map_err(internal_bootstrap_error)?;
    let status: String = row
        .try_get("", "status")
        .map_err(internal_bootstrap_error)?;
    let recovery_revision: i64 = row
        .try_get("", "recovery_revision")
        .map_err(internal_bootstrap_error)?;
    let failed_login_count: i64 = row
        .try_get("", "failed_login_count")
        .map_err(internal_bootstrap_error)?;
    let persisted_email_verified: bool = row
        .try_get("", "email_verified")
        .map_err(internal_bootstrap_error)?;
    let password_changed: bool = row
        .try_get("", "password_changed")
        .map_err(internal_bootstrap_error)?;
    let locked: bool = row
        .try_get("", "locked")
        .map_err(internal_bootstrap_error)?;

    if persisted_id != user_id
        || persisted_tenant != tenant_id
        || persisted_email != email
        || persisted_hash != password_hash
        || persisted_name.as_deref() != Some(name)
        || status != "active"
        || recovery_revision != 0
        || failed_login_count != 0
        || persisted_email_verified != email_verified
        || password_changed
        || locked
    {
        return Err(AuthLifecycleMutationError::Internal(
            "user bootstrap insert did not retain the expected identity and credential state"
                .to_string(),
        ));
    }

    Ok(AuthUserBootstrapRecord {
        id: persisted_id,
        email: persisted_email,
        created: true,
    })
}

fn ensure_supported_backend(backend: DbBackend) -> Result<(), AuthLifecycleMutationError> {
    match backend {
        DbBackend::Postgres | DbBackend::Sqlite => Ok(()),
        DbBackend::MySql => Err(AuthLifecycleMutationError::Internal(
            "auth user bootstrap does not support mysql".to_string(),
        )),
        _ => Err(AuthLifecycleMutationError::Internal(
            "auth user bootstrap does not support this database backend".to_string(),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::{AuthUserBootstrapDbWriter, AuthUserBootstrapRequest, ensure_supported_backend};
    use crate::AuthLifecycleMutationError;
    use sea_orm::{ConnectionTrait, Database, DbBackend, Statement, TransactionTrait};
    use uuid::Uuid;

    async fn bootstrap_test_db(active: bool) -> (sea_orm::DatabaseConnection, Uuid) {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared(
            "CREATE TABLE tenants (
                id UUID PRIMARY KEY,
                is_active BOOLEAN NOT NULL,
                updated_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP
            )",
        )
        .await
        .unwrap();
        db.execute_unprepared(
            "CREATE TABLE users (
                id UUID PRIMARY KEY,
                tenant_id UUID NOT NULL,
                email TEXT NOT NULL,
                password_hash TEXT NOT NULL,
                name TEXT,
                email_verified_at DATETIME NULL,
                password_changed_at DATETIME NULL,
                status TEXT NOT NULL DEFAULT 'active',
                recovery_revision BIGINT NOT NULL DEFAULT 0,
                failed_login_count INTEGER NOT NULL DEFAULT 0,
                locked_until DATETIME NULL,
                UNIQUE (tenant_id, email)
            )",
        )
        .await
        .unwrap();
        let tenant_id = Uuid::new_v4();
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "INSERT INTO tenants (id, is_active, updated_at) VALUES (?1, ?2, CURRENT_TIMESTAMP)",
            vec![tenant_id.into(), active.into()],
        ))
        .await
        .unwrap();
        (db, tenant_id)
    }

    #[test]
    fn bootstrap_request_debug_redacts_credentials() {
        let request = AuthUserBootstrapRequest {
            tenant_id: Uuid::new_v4(),
            email: "bootstrap-email-sentinel@example.com".to_string(),
            name: "bootstrap-name-sentinel".to_string(),
            password: "bootstrap-password-sentinel".to_string(),
            email_verified: true,
        };
        for formatted in [format!("{request:?}"), format!("{request:#?}")] {
            assert!(formatted.contains("<redacted>"));
            assert!(formatted.contains(request.tenant_id.to_string().as_str()));
            assert!(!formatted.contains(request.email.as_str()));
            assert!(!formatted.contains(request.name.as_str()));
            assert!(!formatted.contains(request.password.as_str()));
        }
    }

    #[test]
    fn bootstrap_email_lookup_is_case_normalized() {
        assert_eq!(
            super::normalize_bootstrap_email("Admin@Example.COM"),
            "admin@example.com"
        );
        assert_eq!(
            super::normalize_bootstrap_email("   Admin@Example.COM  \n"),
            "admin@example.com"
        );
    }

    #[test]
    fn internal_bootstrap_errors_are_redacted() {
        let error = super::internal_bootstrap_error("database password leaked");
        assert!(matches!(
            error,
            AuthLifecycleMutationError::Internal(message)
                if message == "Auth user bootstrap operation failed"
        ));
    }

    #[test]
    fn unsupported_backend_is_rejected_without_panicking() {
        assert!(ensure_supported_backend(DbBackend::MySql).is_err());
        assert!(ensure_supported_backend(DbBackend::Postgres).is_ok());
        assert!(ensure_supported_backend(DbBackend::Sqlite).is_ok());
    }

    #[tokio::test]
    async fn bootstrap_user_on_rejects_nil_tenant_and_invalid_new_identity_fields() {
        let (db, tenant_id) = bootstrap_test_db(true).await;
        let tx = db.begin().await.unwrap();

        let req_nil_tenant = AuthUserBootstrapRequest {
            tenant_id: Uuid::nil(),
            email: "admin@example.com".to_string(),
            name: "Admin".to_string(),
            password: "password123".to_string(),
            email_verified: false,
        };
        assert!(matches!(
            AuthUserBootstrapDbWriter::ensure_user_on(&tx, req_nil_tenant).await,
            Err(AuthLifecycleMutationError::Validation(_))
        ));

        let req_empty_email = AuthUserBootstrapRequest {
            tenant_id,
            email: "   ".to_string(),
            name: "Admin".to_string(),
            password: "password123".to_string(),
            email_verified: false,
        };
        assert!(matches!(
            AuthUserBootstrapDbWriter::ensure_user_on(&tx, req_empty_email).await,
            Err(AuthLifecycleMutationError::Validation(_))
        ));

        let req_empty_password = AuthUserBootstrapRequest {
            tenant_id,
            email: "admin@example.com".to_string(),
            name: "Admin".to_string(),
            password: "".to_string(),
            email_verified: false,
        };
        assert!(matches!(
            AuthUserBootstrapDbWriter::ensure_user_on(&tx, req_empty_password).await,
            Err(AuthLifecycleMutationError::Validation(_))
        ));

        let req_empty_name = AuthUserBootstrapRequest {
            tenant_id,
            email: "admin@example.com".to_string(),
            name: "   ".to_string(),
            password: "password123".to_string(),
            email_verified: false,
        };
        assert!(matches!(
            AuthUserBootstrapDbWriter::ensure_user_on(&tx, req_empty_name).await,
            Err(AuthLifecycleMutationError::Validation(_))
        ));

        let req_invalid_email = AuthUserBootstrapRequest {
            tenant_id,
            email: "not-an-email".to_string(),
            name: "Admin".to_string(),
            password: "long-enough-password".to_string(),
            email_verified: false,
        };
        assert!(matches!(
            AuthUserBootstrapDbWriter::ensure_user_on(&tx, req_invalid_email).await,
            Err(AuthLifecycleMutationError::Validation(_))
        ));

        let req_weak_password = AuthUserBootstrapRequest {
            tenant_id,
            email: "admin@example.com".to_string(),
            name: "Admin".to_string(),
            password: "short".to_string(),
            email_verified: false,
        };
        assert!(matches!(
            AuthUserBootstrapDbWriter::ensure_user_on(&tx, req_weak_password).await,
            Err(AuthLifecycleMutationError::Validation(_))
        ));

        assert_eq!(
            AuthUserBootstrapDbWriter::find_user_on(&tx, Uuid::nil(), "admin@example.com")
                .await
                .unwrap(),
            None
        );
        assert_eq!(
            AuthUserBootstrapDbWriter::find_user_on(&tx, tenant_id, "   ")
                .await
                .unwrap(),
            None
        );
        tx.rollback().await.unwrap();
    }

    #[tokio::test]
    async fn existing_bootstrap_identity_is_idempotent_before_new_credential_validation() {
        let (db, tenant_id) = bootstrap_test_db(true).await;
        let existing_id = Uuid::new_v4();
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "INSERT INTO users (id, tenant_id, email, password_hash, name) VALUES (?1, ?2, ?3, ?4, ?5)",
            vec![
                existing_id.into(),
                tenant_id.into(),
                "admin@example.com".to_string().into(),
                "existing-password-hash".to_string().into(),
                "Existing Admin".to_string().into(),
            ],
        ))
        .await
        .unwrap();

        let tx = db.begin().await.unwrap();
        let record = AuthUserBootstrapDbWriter::ensure_user_on(
            &tx,
            AuthUserBootstrapRequest {
                tenant_id,
                email: " ADMIN@EXAMPLE.COM ".to_string(),
                name: " ".to_string(),
                password: "short".to_string(),
                email_verified: true,
            },
        )
        .await
        .unwrap();
        assert_eq!(record.id, existing_id);
        assert_eq!(record.email, "admin@example.com");
        assert!(!record.created);

        let row = tx
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                "SELECT password_hash, name, (email_verified_at IS NOT NULL) AS email_verified FROM users WHERE id = ?1",
                vec![existing_id.into()],
            ))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            row.try_get::<String>("", "password_hash").unwrap(),
            "existing-password-hash"
        );
        assert_eq!(
            row.try_get::<Option<String>>("", "name")
                .unwrap()
                .as_deref(),
            Some("Existing Admin")
        );
        assert!(!row.try_get::<bool>("", "email_verified").unwrap());
        tx.commit().await.unwrap();
    }

    #[tokio::test]
    async fn bootstrap_writer_creates_exact_verified_identity() {
        let (db, tenant_id) = bootstrap_test_db(true).await;
        let record = AuthUserBootstrapDbWriter::new(db.clone())
            .ensure_user(AuthUserBootstrapRequest {
                tenant_id,
                email: "admin@example.com".to_string(),
                name: "Super Admin".to_string(),
                password: "a-strong-bootstrap-password".to_string(),
                email_verified: true,
            })
            .await
            .unwrap();

        assert!(record.created);
        let row = db
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                "SELECT (email_verified_at IS NOT NULL) AS email_verified, status, recovery_revision FROM users WHERE id = ?1",
                vec![record.id.into()],
            ))
            .await
            .unwrap()
            .unwrap();
        assert!(row.try_get::<bool>("", "email_verified").unwrap());
        assert_eq!(row.try_get::<String>("", "status").unwrap(), "active");
        assert_eq!(row.try_get::<i64>("", "recovery_revision").unwrap(), 0);
    }

    #[tokio::test]
    async fn bootstrap_writer_rolls_back_unexpected_persisted_credential_rewrite() {
        let (db, tenant_id) = bootstrap_test_db(true).await;
        db.execute_unprepared(
            "CREATE TRIGGER rewrite_bootstrap_password AFTER INSERT ON users
             BEGIN
                 UPDATE users SET password_hash = 'rewritten-by-trigger' WHERE id = NEW.id;
             END;",
        )
        .await
        .unwrap();

        let result = AuthUserBootstrapDbWriter::new(db.clone())
            .ensure_user(AuthUserBootstrapRequest {
                tenant_id,
                email: "admin@example.com".to_string(),
                name: "Super Admin".to_string(),
                password: "a-strong-bootstrap-password".to_string(),
                email_verified: true,
            })
            .await;
        assert!(matches!(
            result,
            Err(AuthLifecycleMutationError::Internal(_))
        ));
        assert_eq!(
            AuthUserBootstrapDbWriter::find_user_on(&db, tenant_id, "admin@example.com")
                .await
                .unwrap(),
            None
        );
    }

    #[tokio::test]
    async fn bootstrap_writer_refuses_inactive_tenant_even_for_existing_identity() {
        let (db, tenant_id) = bootstrap_test_db(false).await;
        let result = AuthUserBootstrapDbWriter::new(db.clone())
            .ensure_user(AuthUserBootstrapRequest {
                tenant_id,
                email: "admin@example.com".to_string(),
                name: "Super Admin".to_string(),
                password: "a-strong-bootstrap-password".to_string(),
                email_verified: true,
            })
            .await;
        assert!(matches!(
            result,
            Err(AuthLifecycleMutationError::TenantUnavailable)
        ));
        assert_eq!(
            AuthUserBootstrapDbWriter::find_user_on(&db, tenant_id, "admin@example.com")
                .await
                .unwrap(),
            None
        );

        let existing_id = Uuid::new_v4();
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "INSERT INTO users (id, tenant_id, email, password_hash, name) VALUES (?1, ?2, ?3, ?4, ?5)",
            vec![
                existing_id.into(),
                tenant_id.into(),
                "admin@example.com".to_string().into(),
                "existing-password-hash".to_string().into(),
                "Existing Admin".to_string().into(),
            ],
        ))
        .await
        .unwrap();

        // An existing identity is not an idempotent success when its tenant
        // has been deactivated, even with malformed replacement credentials.
        let existing = AuthUserBootstrapDbWriter::new(db.clone())
            .ensure_user(AuthUserBootstrapRequest {
                tenant_id,
                email: " ADMIN@EXAMPLE.COM ".to_string(),
                name: " ".to_string(),
                password: "short".to_string(),
                email_verified: true,
            })
            .await;
        assert!(matches!(
            existing,
            Err(AuthLifecycleMutationError::TenantUnavailable)
        ));
        let retained = AuthUserBootstrapDbWriter::find_user_on(&db, tenant_id, "admin@example.com")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(retained.id, existing_id);
    }
}
