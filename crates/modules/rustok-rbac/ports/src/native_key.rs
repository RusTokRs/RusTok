//! Exact, namespaced keys for trusted native module permissions.

use std::{error::Error, fmt, str::FromStr};

use rustok_api::module_registry_contract::is_valid_module_slug;

const MAX_ACTION_BYTES: usize = 64;

/// Canonical key with no wildcard or platform-permission fallback.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct NativePermissionKey(String);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct InvalidNativePermissionKey;

impl fmt::Display for InvalidNativePermissionKey {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str("expected native:<module_slug>:<action>")
    }
}

impl Error for InvalidNativePermissionKey {}

impl NativePermissionKey {
    pub fn new(owner: &str, action: &str) -> Result<Self, InvalidNativePermissionKey> {
        validate(owner, action)?;
        Ok(Self(format!("native:{owner}:{action}")))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn owner(&self) -> &str {
        // The constructors only accept this exact three-component wire shape.
        self.0[7..].split_once(':').expect("validated native key").0
    }
}

impl FromStr for NativePermissionKey {
    type Err = InvalidNativePermissionKey;

    fn from_str(key: &str) -> Result<Self, Self::Err> {
        let (owner, action) = key
            .strip_prefix("native:")
            .and_then(|rest| rest.split_once(':'))
            .ok_or(InvalidNativePermissionKey)?;
        validate(owner, action)?;
        Ok(Self(key.to_owned()))
    }
}

fn validate(owner: &str, action: &str) -> Result<(), InvalidNativePermissionKey> {
    let valid_action = !action.is_empty()
        && action.len() <= MAX_ACTION_BYTES
        && action.split('-').all(|segment| {
            segment
                .as_bytes()
                .first()
                .is_some_and(u8::is_ascii_lowercase)
                && segment
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
        });
    if is_valid_module_slug(owner) && valid_action {
        Ok(())
    } else {
        Err(InvalidNativePermissionKey)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_key_keeps_exact_namespace_and_owner() {
        let wire = "native:partner_reports:approve-tier2";
        let key = wire.parse::<NativePermissionKey>().unwrap();
        assert_eq!(key.owner(), "partner_reports");
        assert_eq!(key.as_str(), wire);
        assert_eq!(
            key,
            NativePermissionKey::new("partner_reports", "approve-tier2").unwrap()
        );
    }

    #[test]
    fn no_aliases_wildcards_or_ambiguous_namespaces() {
        for key in [
            "pages:read",
            "native:partner_reports:Approve",
            "native:partner_reports:*",
            "native:partner_reports:approve ",
            "native:partner_reports::approve",
            "native:partner_reports:approve--report",
            "native:partner-reports:approve",
            "native::approve",
        ] {
            assert!(key.parse::<NativePermissionKey>().is_err(), "{key}");
        }
    }
}
