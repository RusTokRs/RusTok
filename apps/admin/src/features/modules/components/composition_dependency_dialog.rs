use crate::features::modules::transport::{ModuleDependencyAction, ModuleDependencyPreview};
use crate::use_admin_locale;
use leptos::prelude::*;
use rustok_ui_leptos::{
    Button, ButtonVariant, Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader,
    DialogTitle,
};

#[derive(Clone)]
pub(super) enum CompositionChange {
    Install(String, String),
    Uninstall(String),
}

impl CompositionChange {
    pub fn slug(&self) -> &str {
        match self {
            Self::Install(slug, _) | Self::Uninstall(slug) => slug,
        }
    }

    pub fn version(&self) -> Option<String> {
        match self {
            Self::Install(_, version) => Some(version.clone()),
            Self::Uninstall(_) => None,
        }
    }

    pub fn action(&self) -> ModuleDependencyAction {
        match self {
            Self::Install(..) => ModuleDependencyAction::Install,
            Self::Uninstall(..) => ModuleDependencyAction::Uninstall,
        }
    }
}

#[derive(Clone)]
pub(super) struct PendingCompositionChange {
    pub id: uuid::Uuid,
    pub change: CompositionChange,
    pub result: Option<Result<ModuleDependencyPreview, String>>,
}

impl PendingCompositionChange {
    pub fn revision_to_confirm(&self) -> Option<i64> {
        let plan = self.result.as_ref()?.as_ref().ok()?;
        (plan.blocking_dependents.is_empty() && plan.blocked_reason.is_none())
            .then_some(plan.revision)
    }
}

#[component]
pub(super) fn CompositionDependencyDialog(
    pending: RwSignal<Option<PendingCompositionChange>>,
    busy: Signal<bool>,
    on_confirm: Callback<()>,
) -> impl IntoView {
    let i18n = use_admin_locale();
    view! {
        <Dialog
            id="module-dependency-preview"
            open=Signal::derive(move || pending.with(Option::is_some))
            on_open_change=Callback::new(move |open: bool| {
                if !open {
                    pending.set(None);
                }
            })
        >
            <DialogContent class="max-h-[80vh] overflow-y-auto">
                <DialogHeader>
                    <DialogTitle>{move || i18n.translate("modules.dependency.preview")}</DialogTitle>
                    <DialogDescription>
                        {move || pending.with(|current| {
                            current.as_ref().map(|current| {
                                let key = match &current.change {
                                    CompositionChange::Install(..) => "modules.dependency.install",
                                    CompositionChange::Uninstall(..) => "modules.dependency.uninstall",
                                };
                                format!("{} · {}", i18n.translate(key), current.change.slug())
                            })
                        })}
                    </DialogDescription>
                </DialogHeader>
                {move || pending.get().map(|current| match current.result {
                    None => view! { <p role="status">{i18n.translate("modules.dependency.loading")}</p> }.into_any(),
                    Some(Err(message)) => view! { <p role="alert" class="text-destructive">{message}</p> }.into_any(),
                    Some(Ok(plan)) => {
                        let no_blockers = plan.blocking_dependents.is_empty() && plan.blocked_reason.is_none();
                        view! {
                            <div class="space-y-3 text-sm">
                                {no_blockers.then(|| view! { <p>{i18n.translate("modules.dependency.no_blockers")}</p> })}
                                <DependencyList label=i18n.translate("modules.dependency.missing") slugs=plan.missing_dependencies />
                                <DependencyList label=i18n.translate("modules.dependency.dependents") slugs=plan.blocking_dependents />
                                <DependencyList label=i18n.translate("modules.dependency.retained") slugs=plan.retained_dependencies />
                                <DependencyList label=i18n.translate("modules.dependency.added_connectors") slugs=plan.added_connectors />
                                <DependencyList label=i18n.translate("modules.dependency.removed_connectors") slugs=plan.removed_connectors />
                                {plan.blocked_reason.map(|reason| view! { <p role="alert" class="text-destructive">{reason}</p> })}
                                <p class="text-muted-foreground">{i18n.translate("modules.dependency.no_cascade")}</p>
                            </div>
                        }.into_any()
                    }
                })}
                <DialogFooter>
                    <Button variant=ButtonVariant::Outline on_click=Box::new(move || pending.set(None))>
                        {move || i18n.translate("modules.dependency.close")}
                    </Button>
                    <Button
                        disabled=Signal::derive(move || busy.get() || pending.with(|current| current.as_ref().and_then(PendingCompositionChange::revision_to_confirm).is_none()))
                        on_click=Box::new(move || on_confirm.run(()))
                    >
                        {move || i18n.translate("modules.dependency.confirm")}
                    </Button>
                </DialogFooter>
            </DialogContent>
        </Dialog>
    }
}

#[component]
fn DependencyList(label: String, slugs: Vec<String>) -> impl IntoView {
    (!slugs.is_empty()).then(|| {
        view! {
            <div>
                <p class="font-medium">{label}</p>
                <ul class="list-disc ps-5">
                    {slugs.into_iter().map(|slug| view! { <li>{slug}</li> }).collect_view()}
                </ul>
            </div>
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn install_with_missing_dependencies_can_be_confirmed_only_if_the_target_is_valid() {
        let mut pending = PendingCompositionChange {
            id: uuid::Uuid::new_v4(),
            change: CompositionChange::Install("blog".to_owned(), "0.1.0".to_owned()),
            result: Some(Ok(ModuleDependencyPreview {
                revision: 23,
                missing_dependencies: vec!["taxonomy".to_owned()],
                blocking_dependents: Vec::new(),
                retained_dependencies: Vec::new(),
                added_connectors: vec!["ai_blog_connector".to_owned()],
                removed_connectors: Vec::new(),
                blocked_reason: None,
            })),
        };
        assert_eq!(pending.revision_to_confirm(), Some(23));
        if let Some(Ok(plan)) = pending.result.as_mut() {
            plan.blocked_reason = Some("Incompatible dependency version".to_owned());
        }
        assert_eq!(pending.revision_to_confirm(), None);
    }

    #[test]
    fn only_a_clear_loaded_preview_can_supply_the_confirmation_revision() {
        let mut pending = PendingCompositionChange {
            id: uuid::Uuid::new_v4(),
            change: CompositionChange::Uninstall("taxonomy".to_owned()),
            result: None,
        };
        assert_eq!(pending.revision_to_confirm(), None);
        pending.result = Some(Ok(ModuleDependencyPreview {
            revision: 23,
            missing_dependencies: Vec::new(),
            blocking_dependents: vec!["forum".to_owned()],
            retained_dependencies: vec!["events".to_owned()],
            added_connectors: Vec::new(),
            removed_connectors: Vec::new(),
            blocked_reason: None,
        }));
        assert_eq!(pending.revision_to_confirm(), None);
        pending.result = Some(Ok(ModuleDependencyPreview {
            revision: 23,
            missing_dependencies: Vec::new(),
            blocking_dependents: Vec::new(),
            retained_dependencies: vec!["events".to_owned()],
            added_connectors: Vec::new(),
            removed_connectors: Vec::new(),
            blocked_reason: None,
        }));
        assert_eq!(pending.revision_to_confirm(), Some(23));
        if let Some(Ok(plan)) = pending.result.as_mut() {
            plan.blocked_reason = Some("Release co-requisite is not selected".to_owned());
        }
        assert_eq!(pending.revision_to_confirm(), None);
    }
}
