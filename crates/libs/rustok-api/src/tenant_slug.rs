//! Pure tenant identifier policy shared by owner contracts and the runtime.
//! No database or host context is required.

use thiserror::Error;

/// Reserved slugs that cannot be used as tenant identifiers
const RESERVED_SLUGS: &[&str] = &[
    // System endpoints
    "api",
    "admin",
    "www",
    "app",
    "cdn",
    "assets",
    "static",
    "health",
    "metrics",
    "docs",
    "swagger",
    // Common subdomains
    "mail",
    "smtp",
    "pop",
    "imap",
    "ftp",
    "sftp",
    "ssh",
    "vpn",
    // Security-related
    "auth",
    "login",
    "logout",
    "register",
    "signup",
    "signin",
    // Development
    "dev",
    "test",
    "staging",
    "prod",
    "production",
    "localhost",
    // Database/cache
    "db",
    "database",
    "cache",
    "redis",
    "postgres",
    // Special
    "root",
    "system",
    "internal",
    "private",
    "public",
];

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum TenantSlugError {
    #[error("Identifier cannot be empty")]
    Empty,
    #[error("Identifier is too long (max 64 characters)")]
    TooLong,
    #[error(
        "Identifier contains invalid characters (only lowercase alphanumeric and hyphens allowed)"
    )]
    InvalidCharacters,
    #[error("Identifier '{0}' is reserved and cannot be used")]
    Reserved(String),
}

/// Canonical slug validation. Preserves the established distinction between
/// length above 64 and the 1–63 byte slug grammar.
pub fn validate_tenant_slug(raw: &str) -> Result<String, TenantSlugError> {
    let slug = raw.trim().to_lowercase();
    if slug.is_empty() {
        return Err(TenantSlugError::Empty);
    }
    if slug.len() > 64 {
        return Err(TenantSlugError::TooLong);
    }
    let bytes = slug.as_bytes();
    if bytes.len() > 63
        || !bytes[0].is_ascii_alphanumeric()
        || !bytes
            .iter()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || *byte == b'-')
    {
        return Err(TenantSlugError::InvalidCharacters);
    }
    if RESERVED_SLUGS.contains(&slug.as_str()) {
        return Err(TenantSlugError::Reserved(slug));
    }
    Ok(slug)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn slug_policy_preserves_bounds_reserved_keywords_and_case() {
        assert_eq!(validate_tenant_slug("  My-Tenant  ").unwrap(), "my-tenant");
        assert_eq!(validate_tenant_slug(&"a".repeat(63)).unwrap().len(), 63);
        assert_eq!(
            validate_tenant_slug(&"a".repeat(64)),
            Err(TenantSlugError::InvalidCharacters)
        );
        assert_eq!(
            validate_tenant_slug(&"a".repeat(65)),
            Err(TenantSlugError::TooLong)
        );
        for reserved in RESERVED_SLUGS {
            assert_eq!(
                validate_tenant_slug(reserved),
                Err(TenantSlugError::Reserved((*reserved).into()))
            );
        }
        for invalid in ["", "a/b", "é", "-bad", "a b", "a_2"] {
            assert!(validate_tenant_slug(invalid).is_err());
        }
    }
}
