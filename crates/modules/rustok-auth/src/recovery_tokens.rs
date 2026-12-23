//! Auth-owned, account-bound recovery proofs. The host supplies the locked
//! identity snapshot and the previous password hash; this contract owns
//! the wire representation, canonical validation and credential binding.
use chrono::{DateTime, Utc};
use uuid::Uuid;

use crate::crypto::{
    AuthMacPurpose, auth_purpose_mac, is_canonical_auth_mac_tag, verify_auth_purpose_mac,
};
use crate::error::{AuthError, Result};
use crate::jwt::{
    RECOVERY_SUBJECT_SEPARATOR as SEP, decode_email_verification_token,
    decode_password_reset_token, issue_email_verification_token, issue_password_reset_token,
};
use crate::recovery_email::{EMAIL_VERIFICATION_TOKEN_TTL_SECS, PASSWORD_RESET_TOKEN_TTL_SECS};
use crate::{AuthConfig, normalize_email};

/// Projection of the concrete account observed by the trusted host.
#[derive(Clone, Copy)]
pub struct RecoveryIdentity<'a> {
    pub tenant_id: Uuid,
    pub user_id: Uuid,
    pub recovery_revision: i64,
    pub email: &'a str,
}

/// Signed reset authority bound to an account, revision and previous credential.
#[derive(Clone, PartialEq, Eq)]
pub struct BoundPasswordResetClaims {
    pub sub: String,
    pub tenant_id: Uuid,
    pub user_id: Uuid,
    pub recovery_revision: i64,
    pub credential_fingerprint: String,
    pub expires_at: DateTime<Utc>,
}

impl std::fmt::Debug for BoundPasswordResetClaims {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BoundPasswordResetClaims")
            .field("tenant_id", &self.tenant_id)
            .field("user_id", &self.user_id)
            .field("recovery_revision", &self.recovery_revision)
            .field("expires_at", &self.expires_at)
            .finish_non_exhaustive()
    }
}

/// Signed mailbox proof bound to exactly one account and recovery revision.
#[derive(Clone, PartialEq, Eq)]
pub struct BoundEmailVerificationClaims {
    pub sub: String,
    pub tenant_id: Uuid,
    pub user_id: Uuid,
    pub recovery_revision: i64,
    pub expires_at: DateTime<Utc>,
}

impl std::fmt::Debug for BoundEmailVerificationClaims {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BoundEmailVerificationClaims")
            .field("tenant_id", &self.tenant_id)
            .field("user_id", &self.user_id)
            .field("recovery_revision", &self.recovery_revision)
            .field("expires_at", &self.expires_at)
            .finish_non_exhaustive()
    }
}

fn recovery_subject(identity: RecoveryIdentity<'_>) -> Result<String> {
    let email = normalize_email(identity.email).map_err(|_| AuthError::TokenEncodingFailed)?;
    if identity.user_id.is_nil() || identity.tenant_id.is_nil() || identity.recovery_revision < 0 {
        return Err(AuthError::TokenEncodingFailed);
    }
    Ok(format!(
        "{}{SEP}{}{SEP}{email}",
        identity.user_id, identity.recovery_revision
    ))
}

fn parse_recovery_subject(subject: &str) -> Option<(Uuid, i64, &str)> {
    let mut fields = subject.split(SEP);
    let raw_id = fields.next()?;
    let raw_revision = fields.next()?;
    let email = fields.next()?;
    let user_id = Uuid::parse_str(raw_id).ok()?;
    let revision = raw_revision.parse::<i64>().ok()?;
    if user_id.is_nil()
        || user_id.to_string() != raw_id
        || revision < 0
        || revision.to_string() != raw_revision
        || !normalize_email(email).is_ok_and(|canonical| canonical == email)
        || fields.next().is_some()
    {
        return None;
    }
    Some((user_id, revision, email))
}

fn signed_recovery_expiry(exp: usize) -> Option<DateTime<Utc>> {
    DateTime::<Utc>::from_timestamp(i64::try_from(exp).ok()?, 0)
}

/// Issue a reset link with the existing wire format and owner TTL ceiling.
/// The identity and previous credential must still be admitted by the host
/// under the recovery fence before the link is dispatched or consumed.
pub fn issue_bound_password_reset_token(
    config: &AuthConfig,
    identity: RecoveryIdentity<'_>,
    password_hash: &str,
    ttl_seconds: u64,
    deadline: Option<DateTime<Utc>>,
) -> Result<String> {
    let prefix = recovery_subject(identity)?;
    let tag = auth_purpose_mac(
        config,
        AuthMacPurpose::PasswordResetCredential,
        password_hash.as_bytes(),
    )?;
    let subject = format!("{prefix}{SEP}{}", hex::encode(tag));
    issue_password_reset_token(
        config,
        identity.tenant_id,
        &subject,
        ttl_seconds.min(PASSWORD_RESET_TOKEN_TTL_SECS),
        deadline,
    )
}

pub fn decode_bound_password_reset_token(
    config: &AuthConfig,
    token: &str,
) -> Result<BoundPasswordResetClaims> {
    let claims = decode_password_reset_token(config, token)?;
    let (prefix, fingerprint) = claims
        .sub
        .rsplit_once(SEP)
        .filter(|(_, tag)| is_canonical_auth_mac_tag(tag))
        .ok_or(AuthError::InvalidResetToken)?;
    let (user_id, recovery_revision, email) =
        parse_recovery_subject(prefix).ok_or(AuthError::InvalidResetToken)?;
    if claims
        .exp
        .checked_sub(claims.iat)
        .is_none_or(|ttl| ttl as u64 > PASSWORD_RESET_TOKEN_TTL_SECS)
    {
        return Err(AuthError::InvalidResetToken);
    }
    Ok(BoundPasswordResetClaims {
        sub: email.to_owned(),
        tenant_id: claims.tenant_id,
        user_id,
        recovery_revision,
        credential_fingerprint: fingerprint.to_owned(),
        expires_at: signed_recovery_expiry(claims.exp).ok_or(AuthError::InvalidResetToken)?,
    })
}

pub fn password_reset_credential_matches(
    config: &AuthConfig,
    password_hash: &str,
    expected_fingerprint: &str,
) -> bool {
    verify_auth_purpose_mac(
        config,
        AuthMacPurpose::PasswordResetCredential,
        password_hash.as_bytes(),
        expected_fingerprint,
    )
}

pub fn issue_bound_email_verification_token(
    config: &AuthConfig,
    identity: RecoveryIdentity<'_>,
    ttl_seconds: u64,
    deadline: Option<DateTime<Utc>>,
) -> Result<String> {
    let subject = recovery_subject(identity)?;
    issue_email_verification_token(
        config,
        identity.tenant_id,
        &subject,
        ttl_seconds.min(EMAIL_VERIFICATION_TOKEN_TTL_SECS),
        deadline,
    )
}

pub fn decode_bound_email_verification_token(
    config: &AuthConfig,
    token: &str,
) -> Result<BoundEmailVerificationClaims> {
    let claims = decode_email_verification_token(config, token)?;
    let (user_id, recovery_revision, email) =
        parse_recovery_subject(&claims.sub).ok_or(AuthError::InvalidVerificationToken)?;
    if claims
        .exp
        .checked_sub(claims.iat)
        .is_none_or(|ttl| ttl as u64 > EMAIL_VERIFICATION_TOKEN_TTL_SECS)
    {
        return Err(AuthError::InvalidVerificationToken);
    }
    Ok(BoundEmailVerificationClaims {
        sub: email.to_owned(),
        tenant_id: claims.tenant_id,
        user_id,
        recovery_revision,
        expires_at: signed_recovery_expiry(claims.exp)
            .ok_or(AuthError::InvalidVerificationToken)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration;
    use rustok_test_utils::jwt::JwtKeyringFixture;

    fn config() -> AuthConfig {
        let fixture = JwtKeyringFixture::generate().unwrap();
        crate::build_auth_config_from_document(
            "test-secret-key-for-unit-tests-only-32bytes!".into(),
            900,
            Default::default(),
            fixture.document(1).to_string().as_bytes(),
        )
        .unwrap()
        .1
    }

    #[test]
    fn bound_proofs_preserve_wire_identity_and_owner_deadline() {
        let config = config();
        let identity = RecoveryIdentity {
            tenant_id: Uuid::new_v4(),
            user_id: Uuid::new_v4(),
            recovery_revision: 7,
            email: " User@Example.com ",
        };
        let cap = Utc::now() + Duration::seconds(60);
        let reset =
            issue_bound_password_reset_token(&config, identity, "previous-hash", 900, Some(cap))
                .unwrap();
        let claims = decode_bound_password_reset_token(&config, &reset).unwrap();
        assert_eq!(claims.sub, "user@example.com");
        assert_eq!(claims.tenant_id, identity.tenant_id);
        assert_eq!(claims.user_id, identity.user_id);
        assert_eq!(claims.recovery_revision, 7);
        assert_eq!(claims.expires_at.timestamp(), cap.timestamp());
        assert!(password_reset_credential_matches(
            &config,
            "previous-hash",
            &claims.credential_fingerprint
        ));
        assert!(!password_reset_credential_matches(
            &config,
            "new-hash",
            &claims.credential_fingerprint
        ));
        assert!(!format!("{claims:?}").contains(&claims.credential_fingerprint));

        let too_long = format!(
            "{}{SEP}{}",
            recovery_subject(identity).unwrap(),
            claims.credential_fingerprint
        );
        let oversized = crate::encode_password_reset_token(
            &config,
            identity.tenant_id,
            &too_long,
            PASSWORD_RESET_TOKEN_TTL_SECS + 1,
        )
        .unwrap();
        assert!(decode_bound_password_reset_token(&config, &oversized).is_err());
        let verify = issue_bound_email_verification_token(
            &config,
            identity,
            EMAIL_VERIFICATION_TOKEN_TTL_SECS + 1,
            None,
        )
        .unwrap();
        let raw = crate::decode_email_verification_token(&config, &verify).unwrap();
        assert_eq!(
            (raw.exp - raw.iat) as u64,
            EMAIL_VERIFICATION_TOKEN_TTL_SECS
        );
        assert!(decode_bound_email_verification_token(&config, &verify).is_ok());
        assert!(decode_bound_email_verification_token(&config, &reset).is_err());
    }

    #[test]
    fn structured_claims_are_never_silently_lowercased() {
        let config = config();
        let tenant = Uuid::new_v4();
        let user = Uuid::parse_str("aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee").unwrap();
        let tag = "ab".repeat(32);
        for subject in [
            format!(
                "{user}{SEP}0{SEP}user@example.com{SEP}{}",
                tag.to_uppercase()
            ),
            format!(
                "{}{SEP}0{SEP}user@example.com{SEP}{tag}",
                user.to_string().to_uppercase()
            ),
            format!("{user}{SEP}0{SEP}USER@example.com{SEP}{tag}"),
            format!("{user}{SEP}01{SEP}user@example.com{SEP}{tag}"),
            format!("{user}{SEP}0{SEP}user@example.com{SEP}{tag}{SEP}extra"),
        ] {
            let token = crate::encode_password_reset_token(&config, tenant, &subject, 900).unwrap();
            assert_eq!(
                crate::decode_password_reset_token(&config, &token)
                    .unwrap()
                    .sub,
                subject
            );
            assert!(decode_bound_password_reset_token(&config, &token).is_err());
        }
        let raw = crate::encode_email_verification_token(&config, tenant, "USER@example.com", 900)
            .unwrap();
        assert_eq!(
            crate::decode_email_verification_token(&config, &raw)
                .unwrap()
                .sub,
            "user@example.com"
        );
        assert!(decode_bound_email_verification_token(&config, &raw).is_err());
    }
}
