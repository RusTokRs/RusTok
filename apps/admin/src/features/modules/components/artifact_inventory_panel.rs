use crate::{
    features::modules::{
        artifact_inventory::{
            InventoryAction, InventoryActivationState, InventoryCommand, inventory_actions,
            inventory_input_valid, rollback_target, valid_inventory,
        },
        transport,
    },
    use_admin_locale,
};
use leptos::{prelude::*, task::spawn_local};
use rustok_api::module_marketplace::ArtifactInstallationInventoryItem;
use rustok_auth_ui::ui::leptos::hooks::{use_auth, use_tenant, use_token};
use rustok_ui_leptos::{Button, ButtonVariant};

#[component]
pub(super) fn ArtifactInventoryPanel(
    visible: Signal<bool>,
    blocked: Signal<bool>,
    confirm_busy: RwSignal<bool>,
    on_settled: Callback<()>,
    refresh_epoch: RwSignal<u64>,
) -> impl IntoView {
    let i18n = use_admin_locale();
    let auth = use_auth();
    let token = use_token();
    let tenant = use_tenant();
    let auth_scope = Signal::derive(move || auth.client_scope());
    let scope = move || {
        let generation = auth_scope.try_get()?;
        let token = token
            .try_get()
            .flatten()
            .filter(|value| !value.is_empty())?;
        let tenant = tenant
            .try_get()
            .flatten()
            .filter(|value| !value.is_empty())?;
        generation
            .is_ready()
            .then_some((generation.generation, token, tenant))
    };
    let previous_scope = RwSignal::new(None::<(u64, String, String)>);
    let rows = RwSignal::new(None::<Vec<ArtifactInstallationInventoryItem>>);
    let read_error = RwSignal::new(None::<String>);
    let read_sequence = RwSignal::new(0_u64);
    let state = RwSignal::new(InventoryActivationState::Idle);
    let reason = RwSignal::new(String::new());
    let seconds = RwSignal::new("300".to_string());

    let refresh = move || {
        let Some(stamp) = scope() else {
            return;
        };
        let Some(sequence) = read_sequence
            .try_get_untracked()
            .and_then(|value| value.checked_add(1))
        else {
            return;
        };
        read_sequence.set(sequence);
        rows.set(None);
        read_error.set(None);
        spawn_local(async move {
            let result = transport::list_tenant_artifact_installations(
                Some(stamp.1.clone()),
                Some(stamp.2.clone()),
            )
            .await;
            if scope().as_ref() != Some(&stamp)
                || read_sequence.try_get_untracked() != Some(sequence)
            {
                return;
            }
            match result {
                Ok(items) if valid_inventory(&items) => rows.set(Some(items)),
                Ok(_) => read_error.set(Some(i18n.translate("modules.admission.invalid"))),
                Err(error) => read_error.set(Some(error.to_string())),
            }
        });
    };
    Effect::new(move |_| {
        let current = scope();
        refresh_epoch.track();
        if previous_scope.get_untracked() != current {
            previous_scope.set(current);
            state.set(InventoryActivationState::Idle);
            confirm_busy.set(false);
            reason.set(String::new());
            seconds.set("300".into());
            rows.set(None);
            read_error.set(None);
        }
        refresh();
    });

    let review = move |item: ArtifactInstallationInventoryItem, action: InventoryAction| {
        if scope().is_none()
            || blocked.get_untracked()
            || state.get_untracked() != InventoryActivationState::Idle
            || !rows.with_untracked(|rows| {
                rows.as_ref()
                    .is_some_and(|rows| inventory_actions(&item, rows).contains(&action))
            })
            || !rows.with_untracked(|rows| rows.as_ref().is_some_and(|rows| rows.contains(&item)))
        {
            return;
        }
        reason.set(String::new());
        seconds.set("300".into());
        state.set(InventoryActivationState::Review(
            item,
            action,
            read_sequence.get_untracked(),
        ));
    };

    let confirm = move || {
        let Some(stamp) = scope() else {
            return;
        };
        if blocked.get_untracked() {
            return;
        }
        let (item, command) = match state.get_untracked() {
            InventoryActivationState::Review(item, action, generation) => {
                if read_sequence.get_untracked() != generation {
                    return;
                }
                if !rows
                    .with_untracked(|rows| rows.as_ref().is_some_and(|rows| rows.contains(&item)))
                {
                    return;
                }
                let Some(command) = rows.with_untracked(|rows| {
                    InventoryCommand::freeze(
                        &item,
                        rows.as_deref()?,
                        action,
                        &reason.get_untracked(),
                        &seconds.get_untracked(),
                        uuid::Uuid::new_v4(),
                    )
                }) else {
                    return;
                };
                (item, command)
            }
            InventoryActivationState::Uncertain(item, command, _) => (item, command),
            _ => return,
        };
        confirm_busy.set(true);
        state.set(InventoryActivationState::Confirming(
            item.clone(),
            command.clone(),
        ));
        spawn_local(async move {
            let result = transport::execute_inventory_command(
                command.clone(),
                Some(stamp.1.clone()),
                Some(stamp.2.clone()),
            )
            .await;
            if scope().as_ref() != Some(&stamp)
                || state.try_get_untracked()
                    != Some(InventoryActivationState::Confirming(
                        item.clone(),
                        command.clone(),
                    ))
            {
                return;
            }
            state.set(match result {
                Ok(receipt) if command.validates(&receipt) => {
                    InventoryActivationState::Receipt(item, receipt)
                }
                Ok(_) => InventoryActivationState::Uncertain(
                    item,
                    command,
                    i18n.translate("modules.admission.invalid"),
                ),
                Err(error) => InventoryActivationState::Uncertain(item, command, error.to_string()),
            });
            on_settled.run(());
            confirm_busy.set(false);
        });
    };

    view! {
        <section hidden=move || !visible.get() class="rounded-xl border border-border bg-card p-6 shadow-sm">
            <div class="space-y-2">
                <h3 class="text-base font-semibold text-card-foreground">{move || i18n.translate("modules.inventory.title")}</h3>
                <p class="text-sm text-muted-foreground">{move || i18n.translate("modules.inventory.description")}</p>
            </div>
            <div class="mt-4 space-y-4">
                <Button variant=ButtonVariant::Outline disabled=Signal::derive(move || scope().is_none() || matches!(state.get(), InventoryActivationState::Confirming(..))) on_click=Box::new(refresh)>
                    {move || i18n.translate("modules.inventory.refresh")}
                </Button>
                {move || {
                    let current = scope();
                    if current.is_none() || current != previous_scope.get() {
                        return view! { <p role="status">{i18n.translate("modules.admission.scope_unavailable")}</p> }.into_any();
                    }
                    if let Some(error) = read_error.get() {
                        return view! { <p role="alert" class="text-destructive text-sm">{error}</p> }.into_any();
                    }
                    match rows.get() {
                        None => view! { <p role="status">{i18n.translate("modules.inventory.loading")}</p> }.into_any(),
                        Some(items) if items.is_empty() => view! { <p role="status">{i18n.translate("modules.inventory.empty")}</p> }.into_any(),
                        Some(items) => { let all = items.clone(); view! {
                            <div class="space-y-2">{items.into_iter().map(|item| {
                                let actions = inventory_actions(&item, &all);
                                let intent = item.tenant_intent.clone();
                                let choice = item.clone();
                                view! {
                                    <div class="rounded-md border p-3 space-y-1 text-sm break-all">
                                        <p class="font-semibold">{format!("{} · {}", item.slug, item.version)}</p>
                                        <p>{i18n.translate(if item.scope_kind == "platform" { "modules.inventory.platform_scope" } else { "modules.inventory.tenant_scope" })}</p>
                                        <p>{format!("{}: {} · {}: {}", i18n.translate("modules.inventory.status"), item.status, i18n.translate("modules.admission.registration"), item.permission_registration)}</p>
                                        <p class="font-mono text-xs">{format!("{} · r{}", item.installation_id, item.revision)}</p>
                                        <p class="font-mono text-xs">{format!("{}: {}", i18n.translate("modules.admission.manifest"), item.manifest_digest)}</p>
                                        <p class="font-mono text-xs">{format!("{}: {}", i18n.translate("modules.admission.payload"), item.payload_digest)}</p>
                                        {intent.map(|intent| view! { <p>{format!("{}: {} · r{}", i18n.translate("modules.inventory.intent"), i18n.translate(if intent.enabled { "modules.inventory.enabled" } else { "modules.inventory.disabled" }), intent.revision)}</p> })}
                                        <div class="flex flex-wrap gap-2">
                                        {actions.into_iter().map(|action| {
                                            let choice = choice.clone();
                                            view! {
                                                <Button variant=ButtonVariant::Outline disabled=Signal::derive(move || blocked.get() || state.get() != InventoryActivationState::Idle) on_click=Box::new(move || review(choice.clone(), action))>
                                                    {i18n.translate(action.label())}
                                                </Button>
                                            }
                                        }).collect_view()}
                                        </div>
                                    </div>
                                }
                            }).collect_view()}</div>
                        }.into_any() },
                    }
                }}
                {move || {
                    let current = scope();
                    if current.is_none() || current != previous_scope.get() {
                        return ().into_any();
                    }
                    let snapshot = state.get();
                    let Some(item) = snapshot.selected().cloned() else { return ().into_any(); };
                    let Some(action) = snapshot.action() else { return ().into_any(); };
                    let review_generation = match &snapshot { InventoryActivationState::Review(_, _, generation) => Some(*generation), _ => None };
                    let target = if action == InventoryAction::Rollback && review_generation == Some(read_sequence.get()) { rows.with(|rows| rows.as_ref().and_then(|rows| rollback_target(&item, rows).cloned())) } else { None };
                    let reviewing = matches!(&snapshot, InventoryActivationState::Review(..));
                    let confirming = matches!(&snapshot, InventoryActivationState::Confirming(..));
                    let uncertain = matches!(&snapshot, InventoryActivationState::Uncertain(..));
                    let receipt = match &snapshot { InventoryActivationState::Receipt(_, receipt) => Some(receipt.clone()), _ => None };
                    let command = match &snapshot { InventoryActivationState::Uncertain(_, command, _) | InventoryActivationState::Confirming(_, command) => Some(command.clone()), _ => None };
                    let error = match &snapshot { InventoryActivationState::Uncertain(_, _, error) => Some(error.clone()), _ => None };
                    let has_receipt = receipt.is_some();
                    let selected = item.clone();
                    view! {
                        <div class="space-y-3 rounded-md border p-4 text-sm">
                            <p class="font-semibold">{format!("{} · {} · r{}", item.slug, item.version, item.revision)}</p>
                            <p class="font-semibold">{i18n.translate(action.label())}</p>
                            {matches!(action, InventoryAction::Enable | InventoryAction::Disable).then(|| item.tenant_intent.as_ref().map(|intent| view! { <p>{format!("{}: r{}", i18n.translate("modules.inventory.intent_revision"), intent.expected_revision)}</p> }))}

                            {target.map(|target| view! { <p class="break-all">{format!("{}: {} · {} · {} · {} · {} · {}: {}", i18n.translate("modules.inventory.rollback_target"), target.slug, target.version, target.installation_id, target.manifest_digest, target.payload_digest, i18n.translate("modules.inventory.grant_revision"), target.capability_grant_revision)}</p> })}
                            {reviewing.then(|| view! {
                                <div class="space-y-2">
                                    <label for="governed-artifact-reason" class="font-medium">{i18n.translate("modules.inventory.reason")}</label>
                                    <input id="governed-artifact-reason" maxlength="512" class="flex w-full rounded-md border border-input bg-background px-3 py-2 text-sm" prop:value=move || reason.get() on:input=move |event| reason.set(event_target_value(&event)) />
                                    {(action == InventoryAction::Activate).then(|| view! {
                                    <label for="governed-artifact-seconds" class="font-medium">{i18n.translate("modules.inventory.seconds")}</label>
                                    <input id="governed-artifact-seconds" type="number" min="1" max="604800" class="flex w-full rounded-md border border-input bg-background px-3 py-2 text-sm" prop:value=move || seconds.get() on:input=move |event| seconds.set(event_target_value(&event)) />
                                    })}
                                    {move || (review_generation != Some(read_sequence.get()) || !rows.with(|rows| rows.as_ref().is_some_and(|rows| rows.contains(&selected)))).then(|| view! {
                                        <p role="alert">{i18n.translate("modules.inventory.stale")}</p>
                                    })}
                                </div>
                            })}
                            {command.map(|command| view! { <p class="font-mono break-all">{format!("{}: {}", i18n.translate("modules.admission.idempotency"), command.idempotency_key)}</p> })}
                            {error.map(|error| view! { <p role="alert" class="text-destructive">{format!("{} {}", i18n.translate("modules.admission.uncertain"), error)}</p> })}
                            {receipt.map(|receipt| view! { <div role="status"><p>{i18n.translate(if receipt.action() == InventoryAction::Activate { "modules.inventory.receipt" } else { "modules.inventory.operation_receipt" })}</p><p class="font-mono break-all">{receipt.identity()}</p></div> })}
                            <div class="flex flex-wrap gap-2">
                                {(!has_receipt).then(|| {
                                    let choice = item.clone();
                                    view! {
                                        <Button disabled=Signal::derive(move || blocked.get() || confirming ||
                                            (reviewing && (review_generation != Some(read_sequence.get()) || !rows.with(|rows| rows.as_ref().is_some_and(|rows| rows.contains(&choice))) ||
                                            !rows.with(|rows| rows.as_ref().is_some_and(|rows| inventory_input_valid(&choice, rows, action, &reason.get(), &seconds.get()))))))
                                            on_click=Box::new(confirm)>
                                            {i18n.translate(if confirming { if action == InventoryAction::Activate { "modules.inventory.confirming" } else { "modules.inventory.operation_confirming" } } else if uncertain { "modules.admission.retry" } else if action == InventoryAction::Activate { "modules.inventory.confirm" } else { "modules.inventory.operation_confirm" })}
                                        </Button>
                                    }
                                })}
                                <Button variant=ButtonVariant::Outline disabled=Signal::derive(move || confirming) on_click=Box::new(move || {
                                    if !matches!(state.get_untracked(), InventoryActivationState::Confirming(..)) { state.set(InventoryActivationState::Idle); }
                                })>{i18n.translate(if uncertain { "modules.admission.discard" } else { "modules.inventory.close" })}</Button>
                            </div>
                        </div>
                    }.into_any()
                }}
                <p class="text-muted-foreground text-xs">{move || i18n.translate("modules.inventory.operation_warning")}</p>
                <p class="text-muted-foreground text-xs">{move || i18n.translate("modules.inventory.not_rollout")}</p>
            </div>
        </section>
    }
}
