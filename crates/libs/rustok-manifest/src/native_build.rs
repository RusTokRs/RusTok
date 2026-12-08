//! Shared feature selection for queued and release builds of native candidates.
//! Only modules with verified optional backend and Leptos edges belong here.

struct ManagedModule {
    slug: &'static str,
    server_feature: &'static str,
    leptos_feature: &'static str,
}

const MANAGED_MODULES: &[ManagedModule] = &[
    ManagedModule {
        slug: "blog",
        server_feature: "mod-blog",
        leptos_feature: "ui-blog",
    },
    ManagedModule {
        slug: "forum",
        server_feature: "mod-forum",
        leptos_feature: "ui-forum",
    },
];

pub fn supports_native_membership_candidate(slug: &str) -> bool {
    MANAGED_MODULES.iter().any(|module| module.slug == slug)
}

pub fn leptos_features(mode: &str, installed: impl Fn(&str) -> bool) -> Vec<String> {
    std::iter::once(mode.to_owned())
        .chain(
            MANAGED_MODULES
                .iter()
                .filter(|module| installed(module.slug))
                .map(|module| module.leptos_feature.to_owned()),
        )
        .collect()
}

/// Preserve unrelated defaults. Embedding and additional deployment surfaces are
/// the caller's responsibility, independent of installed module membership.
pub fn server_features(
    defaults: &[String],
    installed: impl Fn(&str) -> bool,
) -> Result<Vec<String>, String> {
    for module in MANAGED_MODULES {
        if !defaults
            .iter()
            .any(|feature| feature == module.server_feature)
        {
            return Err(format!(
                "server default feature list must explicitly contain {}",
                module.server_feature
            ));
        }
    }

    Ok(defaults
        .iter()
        .filter(|feature| {
            MANAGED_MODULES
                .iter()
                .find(|module| module.server_feature == feature.as_str())
                .is_none_or(|module| installed(module.slug))
        })
        .cloned()
        .collect())
}
