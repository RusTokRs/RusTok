//! Compose exact native owner subscription requirements with deployment declarations.
//! This is configuration evidence only, not physical group or worker admission.
use crate::EventModuleSelection;
use rustok_core::{Error, ModuleRegistry, Result};
use rustok_events::{ConsumerEnableFlag, PersistentEventConsumerDeclaration};
use std::collections::{BTreeMap, BTreeSet};

pub fn persistent_consumer_enabled(
    declaration: PersistentEventConsumerDeclaration,
) -> Result<bool> {
    match declaration.enable {
        ConsumerEnableFlag::Always => Ok(true),
        ConsumerEnableFlag::DefaultOff { name, .. } => match std::env::var(name) {
            Ok(value) => declaration.enable.parse(&value).map_err(Error::Validation),
            Err(std::env::VarError::NotPresent) => Ok(false),
            Err(error) => Err(Error::Validation(format!("failed to read {name}: {error}"))),
        },
    }
}

/// For route preparation, pass the selected deployment. For historical
/// retirement, pass None: no owner presence requirement may discard history.
/// The journal independently verifies the persisted group incarnations.
pub fn compose_required_consumer_groups(
    registry: &ModuleRegistry,
    selection: Option<&EventModuleSelection>,
    deployment: &BTreeMap<String, Vec<String>>,
) -> Result<BTreeMap<String, Vec<String>>> {
    compose(
        registry.list().into_iter().flat_map(|module| {
            module
                .persistent_event_consumers()
                .iter()
                .copied()
                .map(move |declaration| (module.slug(), declaration))
        }),
        selection,
        deployment,
        persistent_consumer_enabled,
    )
}

fn compose<'a>(
    declarations: impl IntoIterator<Item = (&'a str, PersistentEventConsumerDeclaration)>,
    selection: Option<&EventModuleSelection>,
    deployment: &BTreeMap<String, Vec<String>>,
    enabled: impl Fn(PersistentEventConsumerDeclaration) -> Result<bool>,
) -> Result<BTreeMap<String, Vec<String>>> {
    let mut groups: BTreeMap<String, BTreeSet<String>> = deployment
        .iter()
        .map(|(topic, groups)| (topic.clone(), groups.iter().cloned().collect()))
        .collect();
    let known_topics: BTreeSet<_> = rustok_events::event_schemas()
        .map(|schema| rustok_iggy::producer::event_topic(schema.event_type))
        .collect();
    let valid = |topic: &str, group: &str| {
        known_topics.contains(topic)
            && !group.trim().is_empty()
            && group != rustok_iggy::postgres_journal::JOURNAL_MODULE_GROUP
    };
    if deployment.iter().any(|(topic, groups)| {
        !known_topics.contains(topic.as_str()) || groups.iter().any(|group| !valid(topic, group))
    }) {
        return Err(Error::Validation(
            "invalid deployment persistent subscription declaration".into(),
        ));
    }
    let mut claims = BTreeSet::new();
    for (owner, declaration) in declarations {
        if !valid(declaration.topic, declaration.group)
            || !claims.insert((declaration.topic, declaration.group))
        {
            return Err(Error::Validation(
                "invalid or duplicate native persistent subscription declaration".into(),
            ));
        }
        if !enabled(declaration)? {
            continue;
        }
        if selection.is_some_and(|selection| !selection.contains(owner)) {
            return Err(Error::Validation(format!(
                "{} requires the selected {owner} module",
                declaration.worker
            )));
        }
        groups
            .entry(declaration.topic.to_owned())
            .or_default()
            .insert(declaration.group.to_owned());
    }
    Ok(groups
        .into_iter()
        .map(|(topic, groups)| (topic, groups.into_iter().collect()))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    const THIRD_PARTY: PersistentEventConsumerDeclaration = PersistentEventConsumerDeclaration {
        worker: "External native owner",
        topic: "domain",
        group: "third-party.contract",
        enable: ConsumerEnableFlag::Always,
    };

    #[test]
    fn generic_inventory_deduplicates_deployment_and_requires_selected_native_owner() {
        let deployment = BTreeMap::from([(
            "domain".into(),
            vec![
                "external".into(),
                THIRD_PARTY.group.into(),
                "external".into(),
            ],
        )]);
        let selected = EventModuleSelection::from_slugs(["third-party"]);
        let declarations = [("third-party", THIRD_PARTY)];
        let groups = compose(declarations, Some(&selected), &deployment, |_| Ok(true)).unwrap();
        assert_eq!(groups["domain"], vec!["external", THIRD_PARTY.group]);
        assert!(
            compose(
                declarations,
                Some(&EventModuleSelection::default()),
                &deployment,
                |_| Ok(true)
            )
            .is_err()
        );
        assert_eq!(
            compose(declarations, None, &deployment, |_| Ok(true)).unwrap(),
            groups
        );
        assert!(
            compose(
                [("third-party", THIRD_PARTY), ("other", THIRD_PARTY)],
                None,
                &deployment,
                |_| Ok(true)
            )
            .is_err()
        );
        assert_eq!(
            compose(
                declarations,
                Some(&EventModuleSelection::default()),
                &deployment,
                |_| Ok(false)
            )
            .unwrap(),
            groups
        );
    }
}
