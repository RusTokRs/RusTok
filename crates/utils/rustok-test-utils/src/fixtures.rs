//! Test fixtures for common data types
//!
//! Provides builders for shared platform identity and tenant fixture values.
//! Module-owned aggregate fixtures belong in the consumer, not here.

use chrono::{DateTime, Utc};
use rustok_core::{SecurityContext, UserRole};
use serde_json::Value;
use std::fmt;
use uuid::Uuid;

/// Fixture builder for creating test users.
///
/// # Example
///
/// ```rust
/// use rustok_test_utils::fixtures::UserFixture;
///
/// let admin = UserFixture::admin().build();
/// let customer = UserFixture::customer()
///     .with_email("test@example.com")
///     .build();
/// ```
pub struct UserFixture {
    id: Uuid,
    email: String,
    role: UserRole,
    status: String,
    email_verified: bool,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

impl UserFixture {
    /// Creates a new user fixture with default values.
    pub fn new() -> Self {
        let now = Utc::now();
        Self {
            id: Uuid::new_v4(),
            email: format!("user-{}@test.com", Uuid::new_v4()),
            role: UserRole::Customer,
            status: "active".to_string(),
            email_verified: true,
            created_at: now,
            updated_at: now,
        }
    }

    /// Creates an admin user fixture.
    pub fn admin() -> Self {
        let now = Utc::now();
        Self {
            id: Uuid::new_v4(),
            email: format!("admin-{}@test.com", Uuid::new_v4()),
            role: UserRole::Admin,
            status: "active".to_string(),
            email_verified: true,
            created_at: now,
            updated_at: now,
        }
    }

    /// Creates a super admin user fixture.
    pub fn super_admin() -> Self {
        let now = Utc::now();
        Self {
            id: Uuid::new_v4(),
            email: format!("superadmin-{}@test.com", Uuid::new_v4()),
            role: UserRole::SuperAdmin,
            status: "active".to_string(),
            email_verified: true,
            created_at: now,
            updated_at: now,
        }
    }

    /// Creates a customer user fixture.
    pub fn customer() -> Self {
        let now = Utc::now();
        Self {
            id: Uuid::new_v4(),
            email: format!("customer-{}@test.com", Uuid::new_v4()),
            role: UserRole::Customer,
            status: "active".to_string(),
            email_verified: true,
            created_at: now,
            updated_at: now,
        }
    }

    /// Creates a manager user fixture.
    pub fn manager() -> Self {
        let now = Utc::now();
        Self {
            id: Uuid::new_v4(),
            email: format!("manager-{}@test.com", Uuid::new_v4()),
            role: UserRole::Manager,
            status: "active".to_string(),
            email_verified: true,
            created_at: now,
            updated_at: now,
        }
    }

    /// Sets the user ID.
    pub fn with_id(mut self, id: Uuid) -> Self {
        self.id = id;
        self
    }

    /// Sets the email address.
    pub fn with_email(mut self, email: impl Into<String>) -> Self {
        self.email = email.into();
        self
    }

    /// Sets the user role.
    pub fn with_role(mut self, role: UserRole) -> Self {
        self.role = role;
        self
    }

    /// Sets the user status.
    pub fn with_status(mut self, status: impl Into<String>) -> Self {
        self.status = status.into();
        self
    }

    /// Sets whether the email is verified.
    pub fn with_email_verified(mut self, verified: bool) -> Self {
        self.email_verified = verified;
        self
    }

    /// Builds the user fixture.
    pub fn build(self) -> TestUser {
        TestUser {
            id: self.id,
            email: self.email,
            role: self.role,
            status: self.status,
            email_verified: self.email_verified,
            created_at: self.created_at,
            updated_at: self.updated_at,
        }
    }
}

impl Default for UserFixture {
    fn default() -> Self {
        Self::new()
    }
}

/// A test user with all fields.
#[derive(Clone)]
pub struct TestUser {
    pub id: Uuid,
    pub email: String,
    pub role: UserRole,
    pub status: String,
    pub email_verified: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl fmt::Debug for TestUser {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TestUser")
            .field("role", &self.role)
            .field("email_verified", &self.email_verified)
            .finish_non_exhaustive()
    }
}

impl TestUser {
    /// Creates a security context for this user.
    pub fn security_context(&self) -> SecurityContext {
        SecurityContext::new(self.role.clone(), Some(self.id))
    }
}

/// Fixture builder for creating test tenants.
///
/// # Example
///
/// ```rust
/// use rustok_test_utils::fixtures::TenantFixture;
///
/// let tenant = TenantFixture::new()
///     .with_name("Test Tenant")
///     .with_slug("test-tenant")
///     .build();
/// ```
pub struct TenantFixture {
    id: Uuid,
    name: String,
    slug: String,
    status: String,
    settings: Value,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

impl TenantFixture {
    /// Creates a new tenant fixture with default values.
    pub fn new() -> Self {
        let now = Utc::now();
        let id = Uuid::new_v4();
        Self {
            id,
            name: "Test Tenant".to_string(),
            slug: format!("tenant-{}", id.simple()),
            status: "active".to_string(),
            settings: serde_json::json!({}),
            created_at: now,
            updated_at: now,
        }
    }

    /// Sets the tenant ID.
    pub fn with_id(mut self, id: Uuid) -> Self {
        self.id = id;
        self
    }

    /// Sets the tenant name.
    pub fn with_name(mut self, name: impl Into<String>) -> Self {
        self.name = name.into();
        self
    }

    /// Sets the tenant slug.
    pub fn with_slug(mut self, slug: impl Into<String>) -> Self {
        self.slug = slug.into();
        self
    }

    /// Sets the tenant status.
    pub fn with_status(mut self, status: impl Into<String>) -> Self {
        self.status = status.into();
        self
    }

    /// Sets the tenant settings.
    pub fn with_settings(mut self, settings: Value) -> Self {
        self.settings = settings;
        self
    }

    /// Builds the tenant fixture.
    pub fn build(self) -> TestTenant {
        TestTenant {
            id: self.id,
            name: self.name,
            slug: self.slug,
            status: self.status,
            settings: self.settings,
            created_at: self.created_at,
            updated_at: self.updated_at,
        }
    }
}

impl Default for TenantFixture {
    fn default() -> Self {
        Self::new()
    }
}

/// A test tenant with all fields.
#[derive(Clone)]
pub struct TestTenant {
    pub id: Uuid,
    pub name: String,
    pub slug: String,
    pub status: String,
    pub settings: Value,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl fmt::Debug for TestTenant {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TestTenant")
            .field("settings_is_object", &self.settings.is_object())
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_user_fixture() {
        let user = UserFixture::admin().with_email("admin@test.com").build();

        assert_eq!(user.email, "admin@test.com");
        assert!(matches!(user.role, UserRole::Admin));
    }

    #[test]
    fn test_tenant_fixture() {
        let tenant = TenantFixture::new()
            .with_name("My Tenant")
            .with_slug("my-tenant")
            .build();

        assert_eq!(tenant.name, "My Tenant");
        assert_eq!(tenant.slug, "my-tenant");
    }
    #[test]
    fn independent_tenant_fixtures_do_not_share_identity_or_settings() {
        let first = TenantFixture::new()
            .with_settings(serde_json::json!({"consumer": {"enabled": true}}))
            .build();
        let second = TenantFixture::new().build();
        assert_ne!(first.id, second.id);
        assert_ne!(first.slug, second.slug);
        assert_eq!(first.settings["consumer"]["enabled"], true);
        assert!(second.settings.get("consumer").is_none());
    }

    #[test]
    fn independent_actor_fixtures_keep_explicit_identity_and_role() {
        let actor = UserFixture::manager().build();
        let other = UserFixture::customer().build();
        assert_ne!(actor.id, other.id);
        assert_ne!(actor.email, other.email);
        assert_eq!(actor.security_context().user_id, Some(actor.id));
        assert_eq!(other.security_context().user_id, Some(other.id));
        assert!(matches!(actor.role, UserRole::Manager));
        assert!(matches!(other.role, UserRole::Customer));
    }
}
