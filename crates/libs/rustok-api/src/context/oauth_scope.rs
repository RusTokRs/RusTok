/// Keep OAuth scope parsing and matching bounded independently of the
/// transport's body limit. The aggregate budget leaves room for signed JWT
/// metadata and Base64 expansion within Auth's 16 KiB credential limit.
pub const MAX_OAUTH_SCOPE_BYTES: usize = 8192;
pub const MAX_OAUTH_SCOPE_COUNT: usize = 256;
pub const MAX_OAUTH_SCOPE_TOKEN_BYTES: usize = 512;

/// Validate one OAuth scope token, not a space-delimited scope parameter.
/// RFC 6749 section 3.3 permits visible ASCII except double quote and backslash.
pub fn is_oauth_scope_token(scope: &str) -> bool {
    !scope.is_empty()
        && scope.len() <= MAX_OAUTH_SCOPE_TOKEN_BYTES
        && scope
            .bytes()
            .all(|byte| byte.is_ascii_graphic() && !matches!(byte, 0x22 | 0x5c))
}

/// Validate the same budget for a parsed list or persisted policy. An empty
/// list carries no authority; flows that require scopes reject it separately.
pub fn oauth_scope_list_is_bounded(scopes: &[String]) -> bool {
    if scopes.len() > MAX_OAUTH_SCOPE_COUNT {
        return false;
    }
    let mut bytes = scopes.len().saturating_sub(1);
    for scope in scopes {
        if !is_oauth_scope_token(scope) {
            return false;
        }
        let Some(next) = bytes.checked_add(scope.len()) else {
            return false;
        };
        if next > MAX_OAUTH_SCOPE_BYTES {
            return false;
        }
        bytes = next;
    }
    true
}

/// Parse the RFC 6749 section 3.3 wire value: one or more scope tokens
/// separated by exactly one ASCII space. An omitted value is handled by
/// the caller; an empty or malformed supplied value is not a default.
pub fn parse_oauth_scope_parameter(value: &str) -> Option<Vec<String>> {
    if value.len() > MAX_OAUTH_SCOPE_BYTES {
        return None;
    }
    let mut scopes = Vec::new();
    for scope in value.split(' ') {
        if scopes.len() == MAX_OAUTH_SCOPE_COUNT || !is_oauth_scope_token(scope) {
            return None;
        }
        scopes.push(scope.to_owned());
    }
    Some(scopes)
}

/// Check whether a requested OAuth scope is admitted by an allowed scope list.
///
/// Wildcards are namespace-aware: `ai:*` admits `ai:providers:read`, while
/// `ai:providers:*` admits only scopes below the `ai:providers` namespace. A
/// textual prefix such as `ai2` never matches `ai`.
pub fn scope_matches(allowed: &[String], requested: &str) -> bool {
    if !is_oauth_scope_token(requested) {
        return false;
    }

    allowed.iter().any(|allowed_scope| {
        if !is_oauth_scope_token(allowed_scope) {
            return false;
        }
        if allowed_scope == "*:*" || allowed_scope == requested {
            return true;
        }

        let Some(namespace) = allowed_scope.strip_suffix(":*") else {
            return false;
        };
        !namespace.is_empty()
            && requested
                .strip_prefix(namespace)
                .is_some_and(|remainder| remainder.starts_with(':'))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wire_and_list_share_token_count_and_aggregate_limits() {
        let scopes = vec!["x".to_string(); MAX_OAUTH_SCOPE_COUNT];
        assert!(oauth_scope_list_is_bounded(&scopes));
        assert_eq!(
            parse_oauth_scope_parameter(&scopes.join(" ")),
            Some(scopes.clone())
        );
        let mut too_many = scopes;
        too_many.push("x".into());
        assert!(!oauth_scope_list_is_bounded(&too_many));
        assert!(parse_oauth_scope_parameter(&too_many.join(" ")).is_none());
        let overlong = "x".repeat(MAX_OAUTH_SCOPE_TOKEN_BYTES + 1);
        assert!(!is_oauth_scope_token(&overlong));
        assert!(parse_oauth_scope_parameter(&overlong).is_none());
        let oversized = vec!["x".repeat(MAX_OAUTH_SCOPE_TOKEN_BYTES); 17];
        assert!(!oauth_scope_list_is_bounded(&oversized));
        assert!(parse_oauth_scope_parameter(&oversized.join(" ")).is_none());
        assert!(parse_oauth_scope_parameter("").is_none());
        assert!(parse_oauth_scope_parameter("read  write").is_none());
    }

    #[test]
    fn nested_namespace_wildcard_matches_only_its_descendants() {
        let allowed = vec!["ai:providers:*".to_string()];

        assert!(scope_matches(&allowed, "ai:providers:read"));
        assert!(scope_matches(&allowed, "ai:providers:write"));
        assert!(!scope_matches(&allowed, "ai:tasks:read"));
        assert!(!scope_matches(&allowed, "ai2:providers:read"));
    }

    #[test]
    fn top_level_namespace_wildcard_supports_nested_scopes() {
        let allowed = vec!["ai:*".to_string(), "catalog:*".to_string()];

        assert!(scope_matches(&allowed, "ai:providers:read"));
        assert!(scope_matches(&allowed, "catalog:read"));
        assert!(!scope_matches(&allowed, "catalogue:read"));
    }

    #[test]
    fn malformed_scope_elements_never_match_even_under_a_wildcard() {
        for invalid in [
            "",
            " profile",
            "profile ",
            "profile email",
            "a\tb",
            "профиль",
            "a\\b",
            "a\"b",
        ] {
            assert!(!is_oauth_scope_token(invalid), "{invalid:?}");
            assert!(!scope_matches(&["*:*".to_string()], invalid));
            assert!(!scope_matches(&[invalid.to_string()], invalid));
        }
        assert!(!scope_matches(
            &[" catalog:read ".to_string()],
            "catalog:read"
        ));
        assert!(is_oauth_scope_token("openid"));
        assert!(is_oauth_scope_token("catalog:read"));
        assert!(is_oauth_scope_token("ai:providers:*"));
        assert!(is_oauth_scope_token("https://api.example.test/read"));
    }

    #[test]
    fn empty_or_malformed_values_do_not_match() {
        assert!(!scope_matches(&["ai:*".to_string()], ""));
        assert!(!scope_matches(&[":*".to_string()], ":read"));
    }
}
