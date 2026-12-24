//! Pure presentation and revision-admission rules for the mounted module workspace.
use std::collections::{HashMap, HashSet};

pub(crate) fn build_empty_message(active_known: bool, history_known: bool) -> &'static str {
    if !active_known {
        "Active platform build is unavailable."
    } else if !history_known {
        "No active build. Build history is unavailable."
    } else {
        "No platform builds yet. The first install, uninstall, or upgrade will queue one."
    }
}

/// Both projections carry the same owner lifecycle revision. A mutation receipt
/// pins its minimum revision for the mount; a missing override is legitimate
/// after compensation back to inheritance. A missing registry row is only
/// sufficient when the installed projection confirms removal.
pub(crate) fn lifecycle_observations_current<'a>(
    registry: impl IntoIterator<Item = (&'a str, i64)>,
    tenant_modules: impl IntoIterator<Item = (&'a str, i64)>,
    installed: Option<&HashSet<&str>>,
    acknowledged: &HashMap<String, i64>,
) -> bool {
    let revisions: HashMap<_, _> = registry.into_iter().collect();
    if revisions.values().any(|revision| *revision < 0)
        || tenant_modules.into_iter().any(|(slug, revision)| {
            revision < 0
                || revisions
                    .get(slug)
                    .is_some_and(|registry_revision| *registry_revision != revision)
        })
    {
        return false;
    }
    acknowledged
        .iter()
        .all(|(slug, floor)| match revisions.get(slug.as_str()) {
            Some(revision) => *revision >= *floor,
            None => installed.is_some_and(|rows| !rows.contains(slug.as_str())),
        })
}

pub(crate) fn remember_lifecycle_receipt(
    revisions: &mut HashMap<String, i64>,
    slug: &str,
    revision: i64,
) {
    revisions
        .entry(slug.to_owned())
        .and_modify(|known| *known = (*known).max(revision))
        .or_insert(revision);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_build_reads_never_claim_that_builds_are_absent() {
        assert_eq!(
            build_empty_message(false, false),
            "Active platform build is unavailable."
        );
        assert_eq!(
            build_empty_message(false, true),
            "Active platform build is unavailable."
        );
        assert_eq!(
            build_empty_message(true, false),
            "No active build. Build history is unavailable."
        );
        assert!(build_empty_message(true, true).starts_with("No platform builds yet."));
    }

    #[test]
    fn receipt_floor_rejects_stale_or_split_tenant_projections() {
        let mut floors = HashMap::new();
        remember_lifecycle_receipt(&mut floors, "example", 8);
        remember_lifecycle_receipt(&mut floors, "example", 7);
        assert_eq!(floors["example"], 8);
        let installed = HashSet::from(["example"]);
        let current = |registry, tenant| {
            lifecycle_observations_current(
                [("example", registry)],
                [("example", tenant)],
                Some(&installed),
                &floors,
            )
        };
        assert!(!current(7, 7));
        assert!(!current(8, 7));
        assert!(!current(7, 8));
        assert!(current(8, 8));
        assert!(
            !current(7, 7),
            "a later stale response cannot regress an acknowledged write"
        );
        assert!(current(9, 9));
        // Compensation may restore inherited policy without a tenant override.
        assert!(lifecycle_observations_current(
            [("example", 8)],
            [],
            Some(&installed),
            &floors
        ));
    }

    #[test]
    fn missing_acknowledged_module_requires_confirmed_platform_removal() {
        let floors = HashMap::from([("example".to_string(), 8)]);
        assert!(!lifecycle_observations_current([], [], None, &floors));
        assert!(!lifecycle_observations_current(
            [],
            [],
            Some(&HashSet::from(["example"])),
            &floors
        ));
        assert!(lifecycle_observations_current(
            [],
            [],
            Some(&HashSet::new()),
            &floors
        ));
    }

    #[test]
    fn unrelated_tenant_projection_must_match_registry_even_without_receipt() {
        let floors = HashMap::new();
        assert!(!lifecycle_observations_current(
            [("example", -1)],
            [],
            None,
            &floors
        ));
        assert!(!lifecycle_observations_current(
            [("example", 3)],
            [("example", 4)],
            None,
            &floors
        ));
        assert!(lifecycle_observations_current(
            [("example", 4)],
            [("example", 4)],
            None,
            &floors
        ));
    }
}
