/// Validate one OAuth scope token, not a space-delimited scope parameter.
/// RFC 6749 section 3.3 permits visible ASCII except double quote and backslash.
pub fn is_oauth_scope_token(scope: &str) -> bool {
    !scope.is_empty()
        && scope
            .bytes()
            .all(|byte| byte.is_ascii_graphic() && !matches!(byte, 0x22 | 0x5c))
}

/// Parse the RFC 6749 section 3.3 wire value: one or more scope tokens
/// separated by exactly one ASCII space. An omitted value is handled by
/// the caller; an empty or malformed supplied value is not a default.
pub fn parse_oauth_scope_parameter(value: &str) -> Option<Vec<String>> {
    value
        .split(' ')
        .map(|scope| is_oauth_scope_token(scope).then(|| scope.to_owned()))
        .collect()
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
    use super::{is_oauth_scope_token, scope_matches};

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
