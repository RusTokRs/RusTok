pub const MIN_PROFILE_HANDLE_LENGTH: usize = 3;
pub const MAX_PROFILE_HANDLE_LENGTH: usize = 32;

const RESERVED_HANDLES: &[&str] = &["admin", "api", "me", "root", "support", "system"];

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ProfileHandleError {
    #[error("profile handle is empty")]
    Empty,
    #[error("profile handle is too short")]
    TooShort,
    #[error("profile handle is too long")]
    TooLong,
    #[error("profile handle has invalid characters")]
    InvalidCharacters,
    #[error("profile handle is reserved: {0}")]
    Reserved(String),
}

/// Normalize a profile handle at an input boundary without loading Profiles.
pub fn normalize_profile_handle(handle: &str) -> Result<String, ProfileHandleError> {
    let normalized = handle.trim().to_ascii_lowercase();
    if normalized.is_empty() {
        return Err(ProfileHandleError::Empty);
    }
    if normalized.len() < MIN_PROFILE_HANDLE_LENGTH {
        return Err(ProfileHandleError::TooShort);
    }
    if normalized.len() > MAX_PROFILE_HANDLE_LENGTH {
        return Err(ProfileHandleError::TooLong);
    }
    if !normalized
        .chars()
        .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '_' || ch == '-')
    {
        return Err(ProfileHandleError::InvalidCharacters);
    }
    if RESERVED_HANDLES.contains(&normalized.as_str()) {
        return Err(ProfileHandleError::Reserved(normalized));
    }
    Ok(normalized)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_canonical_handle_boundaries() {
        assert_eq!(
            normalize_profile_handle(" \tFoo-BAR_0\n"),
            Ok("foo-bar_0".into())
        );
        assert_eq!(
            normalize_profile_handle(" "),
            Err(ProfileHandleError::Empty)
        );
        assert_eq!(
            normalize_profile_handle("ab"),
            Err(ProfileHandleError::TooShort)
        );
        assert_eq!(normalize_profile_handle("abc"), Ok("abc".into()));
        assert_eq!(
            normalize_profile_handle(&"z".repeat(32)),
            Ok("z".repeat(32))
        );
        assert_eq!(
            normalize_profile_handle(&"z".repeat(33)),
            Err(ProfileHandleError::TooLong)
        );
        for invalid in ["abc.def", "a b", "@alice", "альфа"] {
            assert_eq!(
                normalize_profile_handle(invalid),
                Err(ProfileHandleError::InvalidCharacters)
            );
        }
        // Length validation precedes the reserved-name check.
        assert_eq!(
            normalize_profile_handle(" ME "),
            Err(ProfileHandleError::TooShort)
        );
        for handle in ["Admin", "API", "root", "Support", "system"] {
            assert_eq!(
                normalize_profile_handle(handle),
                Err(ProfileHandleError::Reserved(
                    handle.trim().to_ascii_lowercase()
                ))
            );
        }
    }
}
