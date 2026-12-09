//! Automatic native connector membership is derived, never a reverse dependency.

use std::collections::{BTreeMap, BTreeSet};

use crate::{ManifestError, Result};

#[derive(Debug, Default, PartialEq, Eq)]
pub struct ConnectorDelta {
    pub add: BTreeSet<String>,
    pub remove: BTreeSet<String>,
}

/// Resolve reviewed connectors against the proposed module membership. A
/// connector must never cause either owner to be added to that membership.
pub fn reconcile(
    rules: &BTreeMap<String, Vec<String>>,
    selected: &BTreeSet<String>,
) -> Result<ConnectorDelta> {
    let mut delta = ConnectorDelta::default();
    for (slug, owners) in rules {
        validate_owners(slug, owners)?;
        if owners.iter().any(|owner| rules.contains_key(owner)) {
            return Err(ManifestError::Validation(format!(
                "Automatic connector '{slug}' cannot use another automatic connector as an owner"
            )));
        }
        let eligible = owners.iter().all(|owner| selected.contains(owner));
        match (eligible, selected.contains(slug)) {
            (true, false) => {
                delta.add.insert(slug.clone());
            }
            (false, true) => {
                delta.remove.insert(slug.clone());
            }
            _ => {}
        }
    }
    Ok(delta)
}

pub(crate) fn validate_owners(slug: &str, owners: &[String]) -> Result<()> {
    match owners {
        [first, second]
            if first != second
                && first != slug
                && second != slug
                && crate::is_valid_module_slug(first)
                && crate::is_valid_module_slug(second) =>
        {
            Ok(())
        }
        _ => Err(ManifestError::Validation(format!(
            "Automatic connector '{slug}' requires two distinct module owners other than itself"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(items: &[&str]) -> BTreeSet<String> {
        items.iter().map(|item| (*item).to_owned()).collect()
    }

    #[test]
    fn one_pair_is_added_and_pruned_without_pulling_either_owner() {
        let rules = BTreeMap::from([(
            "ai_media_connector".into(),
            vec!["ai".into(), "media".into()],
        )]);
        assert_eq!(
            reconcile(&rules, &set(&["ai"])).unwrap(),
            ConnectorDelta::default()
        );
        assert_eq!(
            reconcile(&rules, &set(&["media"])).unwrap(),
            ConnectorDelta::default()
        );
        assert_eq!(
            reconcile(&rules, &set(&["ai", "media"])).unwrap().add,
            set(&["ai_media_connector"])
        );
        assert_eq!(
            reconcile(&rules, &set(&["ai", "media", "ai_media_connector"])).unwrap(),
            ConnectorDelta::default()
        );
        assert_eq!(
            reconcile(&rules, &set(&["media", "ai_media_connector"]))
                .unwrap()
                .remove,
            set(&["ai_media_connector"])
        );
        assert_eq!(
            reconcile(&rules, &set(&["ai", "ai_media_connector"]))
                .unwrap()
                .remove,
            set(&["ai_media_connector"])
        );
    }

    #[test]
    fn connectors_sharing_ai_follow_their_own_owner_pair() {
        let rules = BTreeMap::from([
            (
                "ai_media_connector".into(),
                vec!["ai".into(), "media".into()],
            ),
            (
                "ai_order_connector".into(),
                vec!["ai".into(), "order".into()],
            ),
        ]);
        let both = reconcile(&rules, &set(&["ai", "media", "order"])).unwrap();
        assert_eq!(both.add, set(&["ai_media_connector", "ai_order_connector"]));

        let order_removed = reconcile(
            &rules,
            &set(&["ai", "media", "ai_media_connector", "ai_order_connector"]),
        )
        .unwrap();
        assert!(order_removed.add.is_empty());
        assert_eq!(order_removed.remove, set(&["ai_order_connector"]));

        let ai_removed = reconcile(
            &rules,
            &set(&["media", "order", "ai_media_connector", "ai_order_connector"]),
        )
        .unwrap();
        assert!(ai_removed.add.is_empty());
        assert_eq!(
            ai_removed.remove,
            set(&["ai_media_connector", "ai_order_connector"])
        );
    }

    #[test]
    fn invalid_pair_and_connector_chains_fail_closed() {
        let selected = set(&["ai", "media"]);
        for owners in [
            vec!["ai".into()],
            vec!["ai".into(), "ai".into()],
            vec!["ai".into(), "bridge".into()],
        ] {
            let rules = BTreeMap::from([("bridge".into(), owners)]);
            assert!(reconcile(&rules, &selected).is_err());
        }
        let rules = BTreeMap::from([
            ("bridge".into(), vec!["ai".into(), "media".into()]),
            ("chain".into(), vec!["bridge".into(), "order".into()]),
        ]);
        assert!(reconcile(&rules, &selected).is_err());
    }
}
