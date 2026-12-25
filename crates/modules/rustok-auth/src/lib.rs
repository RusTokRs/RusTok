/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

#![doc = include_str!("../CRATE_API.md")]

//! # RusToK Auth Module
//!
//! Authentication and token lifecycle module for the RusToK platform.
//!
//! Provides JWT signing/decoding, credential hashing (Argon2), password reset,
//! user bootstrap/backfill, OAuth application authorization, and user administration.

mod access_activation;
pub mod admin_mutations;
pub mod application_clock;
pub mod backfill;
pub mod bootstrap;
pub mod config;
pub mod credentials;
mod crypto;
pub mod error;
#[cfg(feature = "graphql")]
pub mod graphql;
pub mod jwt;
mod jwt_clock;
mod jwt_fence;
pub mod jwt_keyring;
pub mod lifecycle;
pub mod migrations;
pub mod module;
pub mod oauth_app_translation;
mod oauth_reference;
pub use oauth_reference::{
    in_process_oauth_application_read_port, in_process_oauth_application_reference_port,
};
mod oauth_credentials;
pub mod recovery_email;
pub mod recovery_tokens;
pub mod rest;
pub mod retention;
pub mod tenant_admission;
pub mod user_flex;
pub mod validation;
mod verified_mailbox;
pub mod worker_context;

#[cfg(test)]
mod contract_tests;

#[cfg(test)]
#[path = "../tests/support/jwt_keyring.rs"]
mod jwt_fixture;

/// Maximum direct-session lineage lifetime, measured from its original birth.
pub const SESSION_ABSOLUTE_LIFETIME_DAYS: i64 = 90;

// Re-exports for convenience
pub use module::AuthModule;

pub use access_activation::{
    AccessActivationOutcome, AccessActivationPort, AccessActivationSelection,
    SharedAccessActivation,
};
pub use admin_mutations::{
    AdminCredentialRequest, AuthAdminCredentialResolver, AuthAdminCredentialResolverHandle,
    AuthAdminMutationContext, AuthAdminMutationError, AuthorizedOAuthAppRecord,
    CreateOAuthAppCommand, CreateUserCommand, CredentialAuthority, IssueUserInviteCommand,
    IssuedUserInviteResult, OAuthAdminCredentialEvidence, OAuthAdminPort, OAuthAdminRuntime,
    OAuthAppCreationResult, OAuthAppMutationRecord, OAuthAppSecretResult, UpdateOAuthAppCommand,
    UpdateUserCommand, UserAdminMutationPort, UserAdminMutationRuntime, UserInviteLedgerPage,
    UserInviteLedgerQuery, UserInviteRecord, UserInviteStatus, UserMutationRecord, UserRoleChoice,
    UserRoleTarget, require_auth_admin_tenant_match,
};
pub use backfill::AuthUserBackfillDbReader;
pub use bootstrap::{AuthUserBootstrapDbWriter, AuthUserBootstrapRecord, AuthUserBootstrapRequest};
pub use config::{
    AuthConfig, AuthSettingsOverrides, JwtAccessSignerObservation, JwtAccessSigningObservation,
    JwtAccessVerifierObservation, JwtKeyringPublisher, JwtLeaseReadiness,
    MAX_JWT_KEYRING_DOCUMENT_BYTES, build_auth_config_from_document, validate_auth_config,
};
pub use credentials::{
    DEFAULT_MIN_PASSWORD_LENGTH_CHARS, MAX_MIN_PASSWORD_LENGTH_CHARS, MAX_PASSWORD_LENGTH_BYTES,
    MAX_PRESENTED_REFRESH_TOKEN_BYTES, MIN_PASSWORD_LENGTH_FLOOR_CHARS, dummy_password_hash,
    dummy_password_hash_async, generate_refresh_token, hash_password, hash_password_async,
    hash_presented_refresh_token, hash_refresh_token, is_canonical_opaque_credential,
    mask_auth_lookup_timing, password_hash_needs_rehash, validate_password_policy, verify_password,
    verify_password_async,
};
pub use crypto::{
    AuthMacPurpose, AuthRefreshCookie, AuthRefreshRetryKey, EXPECTED_SESSION_ID_HEADER,
    REFRESH_RETRY_KEY_HEADER, auth_purpose_mac, is_canonical_auth_mac_tag,
    parse_expected_session_id, verify_auth_purpose_mac,
};
pub use error::AuthError;
pub use jwt::{
    Claims, EmailVerificationClaims, InviteClaims, IssuedAccessToken, IssuedOauthAccessToken,
    MAX_AUTH_JWT_BYTES, OauthAccessTokenInput, PasswordResetClaims, decode_access_token,
    decode_email_verification_token, decode_invite_token, decode_password_reset_token,
    encode_access_token, encode_email_verification_token, encode_invite_token,
    encode_oauth_access_token, encode_password_reset_token, issue_direct_access_token,
    issue_email_verification_token, issue_oauth_access_token, issue_password_reset_token,
};
pub use jwt_fence::{
    JwtAdmission, JwtAuthorityConfig, JwtClusterObservation, JwtGenerationFence,
    JwtOperationalMetrics, JwtReloadOutcome, JwtRevocationReceipt,
};
pub use lifecycle::{
    AcceptInviteRecord, AuthLifecycleContext, AuthLifecycleMutationError, AuthLifecyclePort,
    AuthLifecycleRuntime, AuthSessionRecord, AuthTokenRecord, AuthUserBackfillReadPort,
    AuthUserBackfillReadRequest, AuthUserBackfillRecord, AuthUserBackfillRuntime, AuthUserRecord,
};
pub use oauth_app_translation::{
    OAuthAppTranslationLifecycle, oauth_app_translation_lifecycle,
    oauth_app_translation_locale_revision, oauth_app_translation_resource_revision,
};
pub use oauth_credentials::{
    MAX_OAUTH_BASIC_CREDENTIAL_BYTES, generate_oauth_authorization_code,
    hash_presented_oauth_authorization_code, hash_presented_oauth_revocation_token,
    is_valid_s256_challenge, verify_pkce_s256,
};
pub use recovery_tokens::{
    BoundEmailVerificationClaims, BoundPasswordResetClaims, RecoveryIdentity,
    decode_bound_email_verification_token, decode_bound_password_reset_token,
    issue_bound_email_verification_token, issue_bound_password_reset_token,
    password_reset_credential_matches,
};
pub use rest::{
    AcceptInviteParams, ActiveSessionListParams, AuthResponse, AuthorizeRequest,
    BrowserAuthorizeRequest, BrowserSessionResponse, ChangePasswordParams, ConfirmResetParams,
    ConfirmVerificationParams, ConsentRequest, CookieSessionResponse, GenericStatusResponse,
    InviteAcceptResponse, LoginParams, LogoutResponse, RefreshRequest, RegisterParams,
    RequestResetParams, RequestVerificationParams, ResetRequestResponse, RevokeRequest,
    SessionItem, SessionListParams, SessionsResponse, TokenErrorResponse, TokenRequest,
    TokenResponse, UpdateProfileParams, UserInfo, UserItem, UserResponse, UsersListParams,
    UsersResponse, VerificationRequestResponse,
};
pub use tenant_admission::{lock_active_auth_tenant, verify_sqlite_lock_observation};
pub use verified_mailbox::{VerifiedMailbox, VerifiedMailboxReader};
pub use worker_context::{
    WorkerServiceContextPort, WorkerServiceContextRequest, WorkerServiceContextRuntime,
};

pub use validation::{
    MAX_DISPLAY_NAME_CHARS, MAX_EMAIL_LENGTH_CHARS, normalize_display_name, normalize_email,
};

use rustok_api::Permission;

/// Canonical auth-owned RBAC surface published by the module.
///
/// Keep this list in sync with server integration tests and docs whenever
/// the `users:*` runtime contract changes.
pub const AUTH_USER_PERMISSIONS: [Permission; 6] = [
    Permission::USERS_CREATE,
    Permission::USERS_READ,
    Permission::USERS_UPDATE,
    Permission::USERS_DELETE,
    Permission::USERS_LIST,
    Permission::USERS_MANAGE,
];

#[cfg(test)]
mod tests {
    use super::{AUTH_USER_PERMISSIONS, AuthModule};
    use rustok_api::Permission;
    use rustok_core::module::{ModuleKind, RusToKModule};

    #[test]
    fn auth_module_publishes_exact_users_permission_surface() {
        let module = AuthModule;

        assert_eq!(
            module.permissions(),
            vec![
                Permission::USERS_CREATE,
                Permission::USERS_READ,
                Permission::USERS_UPDATE,
                Permission::USERS_DELETE,
                Permission::USERS_LIST,
                Permission::USERS_MANAGE,
            ]
        );
        assert_eq!(module.permissions(), AUTH_USER_PERMISSIONS.to_vec());
    }

    #[test]
    fn auth_module_contract_stays_core_capability_only() {
        let module = AuthModule;

        assert_eq!(module.slug(), "auth");
        assert_eq!(module.kind(), ModuleKind::Core);
        assert!(module.dependencies().is_empty());
    }
}
