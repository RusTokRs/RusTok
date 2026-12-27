use crate::{
    i18n::t,
    manual::{ManualAction, ManualOperation, ManualView},
    transport,
};
use leptos::prelude::*;
use rustok_auth_ui::ui::leptos::hooks::{use_tenant, use_token};
use rustok_backup_ports::{BackupManualCaptureError, ManualCaptureState};
use rustok_ui_leptos::{Button, Card, CardContent, CardHeader, CardTitle, Input, Label};
use rustok_ui_transport::UiTransportPath;
use uuid::Uuid;

fn state_text(locale: Option<&str>, state: ManualCaptureState) -> String {
    let (key, fallback) = match state {
        ManualCaptureState::Pending => (
            "backup-manual-pending",
            "Waiting for the independent worker",
        ),
        ManualCaptureState::Claimed => ("backup-manual-claimed", "Claimed by the worker"),
        ManualCaptureState::Published => ("backup-manual-published", "Archive published"),
        ManualCaptureState::Abandoned => (
            "backup-manual-abandoned",
            "Abandoned; operator reconciliation required",
        ),
        ManualCaptureState::Cancelled => ("backup-manual-cancelled", "Cancelled"),
        ManualCaptureState::Expired => ("backup-manual-expired", "Expired before worker claim"),
    };
    t(locale, key, fallback)
}

fn error_text(locale: Option<&str>, error: BackupManualCaptureError) -> String {
    let (key, fallback) = match error {
        BackupManualCaptureError::Forbidden => (
            "backup-schedule-forbidden",
            "Host Manage authority required.",
        ),
        BackupManualCaptureError::InvalidRequest => (
            "backup-manual-invalid",
            "Invalid request or configured destination.",
        ),
        BackupManualCaptureError::NotFound => {
            ("backup-manual-not-found", "Exact request not found.")
        }
        BackupManualCaptureError::Conflict => (
            "backup-manual-conflict",
            "Request conflicts with current state. Check status.",
        ),
        BackupManualCaptureError::Unavailable => (
            "backup-manual-unavailable",
            "Manual backup admission or control is unavailable. Check the exact request before retrying.",
        ),
    };
    t(locale, key, fallback)
}

#[component]
pub fn ManualCapturePanel(
    scope: Memo<Option<u64>>,
    path: UiTransportPath,
    locale: Option<String>,
    on_published: Callback<()>,
) -> impl IntoView {
    let locale = StoredValue::new(locale);
    let text = move |key: &str, fallback: &str| t(locale.get_value().as_deref(), key, fallback);
    let token = use_token();
    let tenant = use_tenant();
    let state = RwSignal::new(ManualView::default());
    let busy = RwSignal::new(false);
    let view_scope = RwSignal::new(None::<u64>);
    Effect::new(move |_| {
        let key = scope.get();
        state.set(ManualView::default());
        busy.set(false);
        view_scope.set(key);
    });
    let perform = move |action: ManualAction| {
        let Some(key) = scope.get_untracked() else {
            return;
        };
        if busy.get_untracked() || view_scope.get_untracked() != Some(key) {
            return;
        }
        let mut current = state.get_untracked();
        let Some(operation) = current.begin(
            action,
            if action == ManualAction::Submit && current.attempt.is_none() {
                Uuid::new_v4()
            } else {
                Uuid::nil()
            },
        ) else {
            return;
        };
        state.set(current);
        busy.set(true);
        let token = token.get_untracked();
        let tenant = tenant.get_untracked();
        let locale = locale.get_value();
        leptos::task::spawn_local(async move {
            let mut observed = None;
            let mut settings = None;
            let outcome = match &operation {
                ManualOperation::Load => {
                    transport::fetch_manual_settings(path, token, tenant, locale)
                        .await
                        .map(|value| settings = Some(value))
                }
                ManualOperation::Submit { request, .. } => {
                    transport::request_manual(path, request.clone(), token, tenant, locale)
                        .await
                        .map(|value| observed = Some(value))
                }
                ManualOperation::Observe { id, vault } => {
                    transport::fetch_manual_status(path, *id, *vault, token, tenant, locale)
                        .await
                        .map(|value| observed = Some(value))
                }
                ManualOperation::Cancel { id, vault } => {
                    transport::cancel_manual(path, *id, *vault, token, tenant, locale)
                        .await
                        .map(|value| observed = Some(value))
                }
            };
            if scope.try_get_untracked() != Some(Some(key)) {
                return;
            }
            let mut next = state.get_untracked();
            let mut published = false;
            match outcome {
                Ok(()) => {
                    if let Some(settings) = settings {
                        next.accept_settings(settings);
                    }
                    if let Some(observed) = observed {
                        match next.accept_status(observed) {
                            Ok(value) => published = value,
                            Err(error) => next.fail(&operation, error),
                        }
                    }
                }
                Err(error) => next.fail(&operation, error),
            }
            state.set(next);
            busy.set(false);
            if published {
                on_published.run(());
            }
        });
    };
    let blocked = move || busy.get() || scope.get().is_none() || view_scope.get() != scope.get();
    // Prevent stale privileged values from being displayed even before the
    // reset effect runs on a changed authenticated session generation.
    let live = move || {
        let key = scope.get();
        if key.is_some() && view_scope.get() == key {
            state.get()
        } else {
            ManualView::default()
        }
    };
    view! {
        <Card>
            <CardHeader><CardTitle>{text("backup-manual-title","Manual backup")}</CardTitle></CardHeader>
            <CardContent>
                <div class="space-y-3">
                    <p class="text-sm text-muted-foreground">{text("backup-manual-note","A request waits up to five minutes for the independent worker to claim it. Keep the request ID and check status. An accepted request is not a completed archive.")}</p>
                    <Button variant=rustok_ui_leptos::ButtonVariant::Outline disabled=Signal::derive(blocked) on_click=Box::new(move || perform(ManualAction::Load))>{text("backup-manual-load","Load manual backup settings")}</Button>
                    {move || live().settings.map(|settings| view!{
                        <p class="text-sm break-all">{text("backup-manual-vault","Configured destination")}{": "}{settings.vault_id.to_string()}</p>
                    })}
                    <div class="space-y-1">
                        <Label r#for="backup-manual-request-id">{text("backup-manual-id","Request ID")}</Label>
                        <Input id="backup-manual-request-id"
                            derived_value=Signal::derive(move || live().input)
                            disabled=Signal::derive(move || blocked() || !live().can_edit())
                            on_change=Callback::new(move |value| {if !busy.get_untracked() && view_scope.get_untracked()==scope.get_untracked(){state.update(|s|s.edit(value));}})
                        />
                    </div>
                    {move || {
                        let current=live();
                        if current.id().is_none(){return ().into_any();}
                        view!{<p class="text-sm break-all">{text("backup-manual-keep-id","Keep this request ID")}{": "}<code>{current.input}</code></p>}.into_any()
                    }}
                    {move || live().attempt.filter(|_|!busy.get()).map(|_| view!{
                        <p role="alert">{text("backup-manual-uncertain","Result uncertain. Check the exact request or retry the same request. Do not start another backup.")}</p>
                    })}
                    {move || live().error.map(|error| view!{
                        <p role="alert" class="text-destructive">{error_text(locale.get_value().as_deref(),error)}</p>
                    })}
                    {move || live().observed().cloned().map(|observed| view!{
                        <dl class="grid grid-cols-[1fr_auto] gap-2 text-sm">
                            <dt>{text("backup-status","Status")}</dt><dd>{state_text(locale.get_value().as_deref(),observed.state)}</dd>
                            <dt>{text("backup-manual-vault","Configured destination")}</dt><dd class="break-all">{observed.vault_id.to_string()}</dd>
                            <dt>{text("backup-manual-accepted","Accepted (UTC epoch seconds)")}</dt><dd>{observed.accepted_epoch}</dd>
                            <dt>{text("backup-manual-expires","Claim deadline (UTC epoch seconds)")}</dt><dd>{observed.expires_epoch}</dd>
                            {observed.claim_id.map(|claim| view!{<dt>{text("backup-manual-claim","Worker claim ID")}</dt><dd class="break-all">{claim.to_string()}</dd>})}
                            {observed.archive_sha256.map(|digest|view!{<dt>{text("backup-manual-archive","Published archive SHA-256")}</dt><dd class="break-all">{digest}</dd>})}
                        </dl>
                    })}
                    <div class="flex flex-wrap gap-2">
                        <Show when=move || live().can_submit()>
                            <Button disabled=Signal::derive(blocked) on_click=Box::new(move || perform(ManualAction::Submit))>{move || if live().attempt.is_some(){text("backup-manual-retry","Retry same backup request")}else{text("backup-manual-create","Create backup")}}</Button>
                        </Show>
                        <Button variant=rustok_ui_leptos::ButtonVariant::Outline disabled=Signal::derive(move || blocked() || live().id().is_none()) on_click=Box::new(move || perform(ManualAction::Observe))>{text("backup-manual-check","Check backup status")}</Button>
                        <Show when=move || live().can_cancel()>
                            <Button variant=rustok_ui_leptos::ButtonVariant::Outline disabled=Signal::derive(blocked) on_click=Box::new(move || perform(ManualAction::Cancel))>{text("backup-manual-cancel","Cancel pending backup")}</Button>
                        </Show>
                        <Show when=move || live().can_edit() && !live().input.is_empty()>
                            <Button variant=rustok_ui_leptos::ButtonVariant::Outline disabled=Signal::derive(blocked) on_click=Box::new(move || state.update(|current|current.edit(String::new())))>{text("backup-manual-clear","Clear request")}</Button>
                        </Show>
                    </div>
                </div>
            </CardContent>
        </Card>
    }
}
