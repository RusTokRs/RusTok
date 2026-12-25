use crate::{
    features::modules::{
        artifact_admission::{
            AdmissionReview, AdmissionState, choices, selection_key, valid_receipt,
        },
        transport,
    },
    use_admin_locale,
};
use leptos::{prelude::*, task::spawn_local};
use rustok_api::MarketplaceModule;
use rustok_auth_ui::ui::leptos::hooks::{use_auth, use_tenant, use_token};
use rustok_ui_leptos::{Button, ButtonVariant};

#[component]
pub(super) fn ArtifactAdmissionPanel(
    catalog: Signal<Vec<MarketplaceModule>>,
    visible: Signal<bool>,
    blocked: Signal<bool>,
    confirm_busy: RwSignal<bool>,
    on_settled: Callback<()>,
) -> impl IntoView {
    let i18n = use_admin_locale();
    let auth = use_auth();
    let token = use_token();
    let tenant = use_tenant();
    let auth_scope = Signal::derive(move || auth.client_scope());
    let scope = move || {
        let current = auth_scope.try_get()?;
        let token = token
            .try_get()
            .flatten()
            .filter(|value| !value.is_empty())?;
        let tenant = tenant
            .try_get()
            .flatten()
            .filter(|value| !value.is_empty())?;
        current
            .is_ready()
            .then_some((current.generation, token, tenant))
    };
    let state = RwSignal::new(AdmissionState::Idle);
    let selection = RwSignal::new(String::new());
    let reviewed_scope = RwSignal::new(None::<(u64, String, String)>);
    let previous_scope = RwSignal::new(None::<(u64, String, String)>);
    let options = Signal::derive(move || choices(&catalog.get()));
    Effect::new(move |_| {
        let current = scope();
        if previous_scope.get_untracked() != current {
            state.set(AdmissionState::Idle);
            selection.set(String::new());
            reviewed_scope.set(None);
            confirm_busy.set(false);
            previous_scope.set(current);
        }
    });

    let review = move || {
        let Some(stamp) = scope() else {
            return;
        };
        if blocked.get_untracked() || !state.with_untracked(AdmissionState::can_select) {
            return;
        }
        let Some(chosen) = options
            .get_untracked()
            .into_iter()
            .find(|choice| selection_key(choice) == selection.get_untracked())
        else {
            return;
        };
        reviewed_scope.set(Some(stamp.clone()));
        state.set(AdmissionState::Reviewing);
        spawn_local(async move {
            let result = transport::preview_artifact_admission(
                chosen.clone(),
                Some(stamp.1.clone()),
                Some(stamp.2.clone()),
            )
            .await;
            if scope().as_ref() != Some(&stamp)
                || reviewed_scope.try_get_untracked().flatten().as_ref() != Some(&stamp)
                || state.try_get_untracked() != Some(AdmissionState::Reviewing)
            {
                return;
            }
            state.set(match result {
                Ok(preview) => AdmissionReview::new(&chosen, preview, uuid::Uuid::new_v4())
                    .map(AdmissionState::Reviewed)
                    .unwrap_or_else(|| {
                        AdmissionState::PreviewError(i18n.translate("modules.admission.invalid"))
                    }),
                Err(error) => AdmissionState::PreviewError(error.to_string()),
            });
        });
    };

    let confirm = move || {
        let Some(stamp) = scope() else {
            return;
        };
        if blocked.get_untracked() || reviewed_scope.get_untracked().as_ref() != Some(&stamp) {
            return;
        }
        let Some(review) = state.with_untracked(|current| current.retryable().cloned()) else {
            return;
        };
        confirm_busy.set(true);
        state.set(AdmissionState::Confirming(review.clone()));
        spawn_local(async move {
            let result = transport::confirm_artifact_admission(
                review.command.clone(),
                Some(stamp.1.clone()),
                Some(stamp.2.clone()),
            )
            .await;
            if scope().as_ref() != Some(&stamp)
                || reviewed_scope.try_get_untracked().flatten().as_ref() != Some(&stamp)
                || state.try_get_untracked() != Some(AdmissionState::Confirming(review.clone()))
            {
                return;
            }
            state.set(match result {
                Ok(receipt) if valid_receipt(&receipt) => AdmissionState::Receipt(review, receipt),
                Ok(_) => {
                    AdmissionState::Uncertain(review, i18n.translate("modules.admission.invalid"))
                }
                Err(error) => AdmissionState::Uncertain(review, error.to_string()),
            });
            on_settled.run(());
            confirm_busy.set(false);
        });
    };
    let reset = move || {
        if !state.with_untracked(AdmissionState::busy) {
            state.set(AdmissionState::Idle);
            reviewed_scope.set(None);
        }
    };

    view! {
        <section hidden=move || !visible.get() class="rounded-xl border border-border bg-card p-6 shadow-sm">
            <div class="space-y-2">
                <h3 class="text-base font-semibold text-card-foreground">{move || i18n.translate("modules.admission.title")}</h3>
                <p class="text-sm text-muted-foreground">{move || i18n.translate("modules.admission.description")}</p>
            </div>
            <div class="mt-4 space-y-4">
                {move || {
                    // Hide old authority immediately, even before the scope-reset effect.
                    let current = scope();
                    let snapshot = state.get();
                    if current.is_none() || (!matches!(snapshot, AdmissionState::Idle) && reviewed_scope.get() != current) {
                        return view! { <p role="status" class="text-muted-foreground text-sm">{i18n.translate("modules.admission.scope_unavailable")}</p> }.into_any();
                    }
                    if let Some(reviewed) = snapshot.review().cloned() {
                        let preview = reviewed.preview;
                        let command = reviewed.command;
                        let retryable = snapshot.retryable().is_some();
                        let pending = matches!(&snapshot, AdmissionState::Receipt(_, receipt) if receipt.permission_registration == "pending");
                        let uncertain = matches!(snapshot, AdmissionState::Uncertain(_, _));
                        let error = match &snapshot {
                            AdmissionState::Uncertain(_, error) => Some(error.clone()),
                            _ => None,
                        };
                        let receipt = match &snapshot {
                            AdmissionState::Receipt(_, receipt) => Some(receipt.clone()),
                            _ => None,
                        };
                        let busy = snapshot.busy();
                        view! {
                            <div class="space-y-3 text-sm">
                                <p class="font-semibold">{format!("{} · {}", preview.slug, preview.version)}</p>
                                <dl class="space-y-2 break-all">
                                    <div><dt>{i18n.translate("modules.admission.manifest")}</dt><dd class="font-mono text-xs">{preview.manifest_digest}</dd></div>
                                    <div><dt>{i18n.translate("modules.admission.payload")}</dt><dd class="font-mono text-xs">{preview.payload_digest}</dd></div>
                                    <div><dt>{i18n.translate("modules.admission.confirmation")}</dt><dd class="font-mono text-xs">{command.confirmation_digest}</dd></div>
                                    <div><dt>{i18n.translate("modules.admission.idempotency")}</dt><dd class="font-mono text-xs">{command.idempotency_key.to_string()}</dd></div>
                                    <div><dt>{i18n.translate("modules.admission.policy")}</dt><dd class="font-mono">{format!("{} / {} / {}", preview.trust_policy_revision, preview.capability_policy_revision, preview.capability_grant_revision)}</dd></div>
                                </dl>
                                <div>
                                    <p class="font-semibold">{i18n.translate("modules.admission.dependencies")}</p>
                                    {if preview.dependencies.is_empty() {
                                        view! { <p>{i18n.translate("modules.admission.none")}</p> }.into_any()
                                    } else {
                                        view! { <ul class="list-disc space-y-2 pl-5">{preview.dependencies.into_iter().map(|node| view! {
                                            <li>
                                                {format!("{} · {}", node.slug, node.version)}
                                                <div class="font-mono text-xs break-all">{format!("{}: {}", i18n.translate("modules.admission.manifest"), node.manifest_digest)}</div>
                                                <div class="font-mono text-xs break-all">{format!("{}: {}", i18n.translate("modules.admission.payload"), node.payload_digest)}</div>
                                            </li>
                                        }).collect_view()}</ul> }.into_any()
                                    }}
                                </div>
                                <div>
                                    <p class="font-semibold">{i18n.translate("modules.admission.grants")}</p>
                                    {if preview.granted_capabilities.is_empty() {
                                        view! { <p>{i18n.translate("modules.admission.none")}</p> }.into_any()
                                    } else {
                                        view! { <ul class="list-disc pl-5">{preview.granted_capabilities.into_iter().map(|name| view! { <li>{name}</li> }).collect_view()}</ul> }.into_any()
                                    }}
                                </div>
                                {error.map(|error| view! { <p role="alert" class="text-destructive">{format!("{} {}", i18n.translate("modules.admission.uncertain"), error)}</p> })}
                                {receipt.map(|receipt| view! {
                                    <div role="status" class="space-y-2">
                                        <p>{i18n.translate(if receipt.created { "modules.admission.admitted" } else { "modules.admission.replayed" })}</p>
                                        <p class="font-mono break-all">{receipt.installation_id.to_string()}</p>
                                        <p>{format!("{}: {}", i18n.translate("modules.admission.registration"), receipt.permission_registration)}</p>
                                        {pending.then(|| view! { <p>{i18n.translate("modules.admission.pending")}</p> })}
                                    </div>
                                })}
                                <div class="flex flex-wrap gap-2">
                                    {(retryable || busy).then(|| view! {
                                        <Button disabled=Signal::derive(move || blocked.get() || busy) on_click=Box::new(confirm)>
                                            {i18n.translate(if busy { "modules.admission.confirming" } else if uncertain || pending { "modules.admission.retry" } else { "modules.admission.confirm" })}
                                        </Button>
                                    })}
                                    <Button variant=ButtonVariant::Outline disabled=Signal::derive(move || busy) on_click=Box::new(reset)>
                                        {i18n.translate(if uncertain || pending { "modules.admission.discard" } else { "modules.admission.reset" })}
                                    </Button>
                                </div>
                            </div>
                        }.into_any()
                    } else {
                        let can_select = snapshot.can_select();
                        let loading = snapshot.busy();
                        let error = match snapshot {
                            AdmissionState::PreviewError(error) => Some(error),
                            _ => None,
                        };
                        let available = options.get();
                        let no_options = available.is_empty();
                        view! {
                            <div class="space-y-3">
                                <label for="artifact-admission-release" class="text-sm font-medium">{i18n.translate("modules.admission.release")}</label>
                                <select id="artifact-admission-release" class="flex w-full rounded-md border border-input bg-background px-3 py-2 text-sm"
                                    prop:value=move || selection.get()
                                    disabled=move || blocked.get() || !can_select || no_options
                                    on:change=move |event| {
                                        if state.with_untracked(AdmissionState::can_select) {
                                            selection.set(event_target_value(&event));
                                            state.set(AdmissionState::Idle);
                                            reviewed_scope.set(None);
                                        }
                                    }>
                                    <option value="">{i18n.translate("modules.admission.select")}</option>
                                    {available.into_iter().map(|choice| {
                                        let key = selection_key(&choice);
                                        view! { <option value=key.clone() selected=move || selection.get() == key>{selection_key(&choice)}</option> }
                                    }).collect_view()}
                                </select>
                                {no_options.then(|| view! { <p role="status" class="text-muted-foreground text-sm">{i18n.translate("modules.admission.empty")}</p> })}
                                <Button disabled=Signal::derive(move || blocked.get() || !can_select || !options.with(|items| items.iter().any(|item| selection_key(item) == selection.get()))) on_click=Box::new(review)>
                                    {i18n.translate(if loading { "modules.admission.reviewing" } else { "modules.admission.review" })}
                                </Button>
                                {error.map(|error| view! { <p role="alert" class="text-destructive text-sm">{error}</p> })}
                            </div>
                        }.into_any()
                    }
                }}
                <p class="text-muted-foreground text-xs">{move || i18n.translate("modules.admission.not_activation")}</p>
            </div>
        </section>
    }
}
