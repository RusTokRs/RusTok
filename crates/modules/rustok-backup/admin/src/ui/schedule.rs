use crate::{i18n::t, model::ScheduleDraft, transport};
use leptos::prelude::*;
use rustok_auth_ui::ui::leptos::hooks::{use_tenant, use_token};
use rustok_backup_ports::{
    BackupScheduleChangeRequest, BackupScheduleError, BackupScheduleSettings,
};
use rustok_ui_leptos::{
    Button, Card, CardContent, CardHeader, CardTitle, Checkbox, Input, Label, Select, SelectOption,
};
use rustok_ui_transport::UiTransportPath;
use uuid::Uuid;

#[component]
pub fn ScheduleEditor(
    scope: Memo<Option<u64>>,
    path: UiTransportPath,
    locale: Option<String>,
    on_changed: Callback<()>,
) -> impl IntoView {
    let locale = StoredValue::new(locale);
    let text = move |key: &str, fallback: &str| t(locale.get_value().as_deref(), key, fallback);
    let token = use_token();
    let tenant = use_tenant();
    let settings = RwSignal::<Option<BackupScheduleSettings>>::new(None);
    let pending = RwSignal::<Option<BackupScheduleChangeRequest>>::new(None);
    let busy = RwSignal::new(false);
    let notice = RwSignal::<Option<Result<(), BackupScheduleError>>>::new(None);
    let enabled = RwSignal::new(false);
    let first = RwSignal::new(String::new());
    let interval = RwSignal::new(String::new());
    let vault = RwSignal::new(String::new());
    let apply = move |observed: BackupScheduleSettings| {
        let draft = pending
            .get_untracked()
            .as_ref()
            .map(ScheduleDraft::from_request)
            .unwrap_or_else(|| ScheduleDraft::from_settings(&observed));
        enabled.set(draft.enabled);
        first.set(draft.first_due_utc);
        interval.set(draft.interval);
        vault.set(draft.vault_id);
        settings.set(Some(observed));
    };
    Effect::new(move |_| {
        scope.track();
        // A different authenticated session never receives old data or retries.
        settings.set(None);
        pending.set(None);
        busy.set(false);
        notice.set(None);
        enabled.set(false);
        first.set(String::new());
        interval.set(String::new());
        vault.set(String::new());
    });
    let refresh = move || {
        let Some(key) = scope.get_untracked() else {
            return;
        };
        if busy.get_untracked() {
            return;
        }
        busy.set(true);
        settings.set(None);
        notice.set(None);
        let token = token.get_untracked();
        let tenant = tenant.get_untracked();
        let locale = locale.get_value();
        leptos::task::spawn_local(async move {
            let response = transport::fetch_schedule_settings(path, token, tenant, locale).await;
            if scope.try_get_untracked() != Some(Some(key)) {
                return;
            }
            match response {
                Ok(observed) => apply(observed),
                Err(error) => notice.set(Some(Err(error))),
            }
            busy.set(false);
        });
    };
    let save = move || {
        let Some(key) = scope.get_untracked() else {
            return;
        };
        if busy.get_untracked() {
            return;
        }
        let Some(observed) = settings.get_untracked() else {
            return;
        };
        let retrying = pending.get_untracked().is_some();
        let request = pending.get_untracked().or_else(|| {
            ScheduleDraft {
                enabled: enabled.get_untracked(),
                first_due_utc: first.get_untracked(),
                interval: interval.get_untracked(),
                vault_id: vault.get_untracked(),
            }
            .reviewed_change(&observed, Uuid::new_v4())
        });
        let Some(request) = request else {
            notice.set(Some(Err(BackupScheduleError::InvalidRequest)));
            return;
        };
        busy.set(true);
        pending.set(Some(request.clone()));
        notice.set(None);
        let token = token.get_untracked();
        let tenant = tenant.get_untracked();
        let locale = locale.get_value();
        leptos::task::spawn_local(async move {
            let outcome = transport::change_schedule(
                path,
                request,
                token.clone(),
                tenant.clone(),
                locale.clone(),
            )
            .await;
            if scope.try_get_untracked() != Some(Some(key)) {
                return;
            }
            match outcome {
                Ok(_) => {
                    pending.set(None);
                    notice.set(Some(Ok(())));
                }
                Err(error) => {
                    if error != BackupScheduleError::Unavailable && !retrying {
                        pending.set(None);
                    }
                    notice.set(Some(Err(error)));
                }
            }
            settings.set(None);
            // Re-observe current state. A historical or uncertain receipt is
            // never the new configuration, and no automatic mutation retry.
            let response = transport::fetch_schedule_settings(path, token, tenant, locale).await;
            if scope.try_get_untracked() != Some(Some(key)) {
                return;
            }
            match response {
                Ok(observed) => apply(observed),
                Err(error) => notice.set(Some(Err(error))),
            }
            on_changed.run(());
            busy.set(false);
        });
    };
    let options = Signal::derive(move || {
        settings
            .get()
            .map(|observed| {
                observed
                    .enrolled_vault_ids
                    .into_iter()
                    .map(|id| SelectOption::new(id.to_string(), id.to_string()))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default()
    });
    view! {
        <Card>
            <CardHeader><CardTitle>{text("backup-schedule-edit","Manage schedule")}</CardTitle></CardHeader>
            <CardContent>
                <div class="space-y-3">
                    <Button disabled=Signal::derive(move || busy.get() || scope.get().is_none()) on_click=Box::new(refresh)>{text("backup-schedule-load","Load schedule settings")}</Button>
                    {move || if pending.get().is_some() && !busy.get() {
                        view!{ <p role="alert">{text("backup-schedule-uncertain","Result uncertain. Retry the same request after checking settings.")}</p> }.into_any()
                    } else {
                        match notice.get() {
                            None => ().into_any(),
                            Some(Ok(())) => view!{ <p role="status">{text("backup-schedule-saved","Schedule revision saved.")}</p> }.into_any(),
                            Some(Err(error)) => view!{ <p role="alert">{match error {
                                BackupScheduleError::Forbidden => text("backup-schedule-forbidden","Host Manage authority required."),
                                BackupScheduleError::InvalidRequest => text("backup-schedule-invalid","Enter a valid schedule and enrolled vault."),
                                BackupScheduleError::Conflict => text("backup-schedule-conflict","Schedule changed. Review the current configuration."),
                                BackupScheduleError::Unavailable => text("backup-unavailable","Independent Backup control is unavailable."),
                            }}</p> }.into_any(),
                        }
                    }}
                    <Show when=move || settings.get().is_some() && scope.get().is_some()>
                        <Show when=move || !options.get().is_empty() fallback=move || view!{ <p role="status">{text("backup-schedule-no-vault","No vault enrolled.")}</p> }>
                            <p class="text-sm text-muted-foreground">{text("backup-schedule-note","Saves schedule only; the independent worker executes backups.")}</p>
                            <Show when=move || pending.get().is_some()>
                                {move || settings.get().map(|observed| {
                                    let current = ScheduleDraft::from_settings(&observed);
                                    view!{
                                        <div class="text-sm">
                                            <p>{text("backup-schedule-current","Current observed configuration")}</p>
                                            {observed.schedule.map(|schedule| view!{
                                                <dl class="grid grid-cols-[1fr_auto] gap-2">
                                                    <dt>{text("backup-schedule-revision","Revision")}</dt><dd>{schedule.revision}</dd>
                                                    <dt>{text("backup-status","Status")}</dt><dd>{if current.enabled { text("backup-enabled","Enabled") } else { text("backup-paused","Paused") }}</dd>
                                                    <dt>{text("backup-schedule-first","First due time (UTC)")}</dt><dd>{current.first_due_utc}</dd>
                                                    <dt>{text("backup-interval","Interval (hours)")}</dt><dd>{current.interval}</dd>
                                                    <dt>{text("backup-schedule-vault","Enrolled vault")}</dt><dd class="break-all">{current.vault_id}</dd>
                                                </dl>
                                            }.into_any()).unwrap_or_else(|| view!{<p>{text("backup-unconfigured","Not configured")}</p>}.into_any())}
                                        </div>
                                    }
                                })}
                            </Show>
                            <fieldset disabled=move || busy.get() || pending.get().is_some() class="space-y-3">
                                <div class="flex items-center gap-2">
                                    <Checkbox id="backup-schedule-enabled" checked=enabled.read_only() set_checked=enabled.write_only() />
                                    <Label r#for="backup-schedule-enabled">{text("backup-schedule-enable","Enable automatic backups")}</Label>
                                </div>
                                <div class="space-y-1">
                                    <Label r#for="backup-schedule-first">{text("backup-schedule-first","First due time (UTC)")}</Label>
                                    <Input id="backup-schedule-first" r#type="datetime-local" value=first.read_only() set_value=first.write_only() />
                                </div>
                                <div class="space-y-1">
                                    <Label r#for="backup-schedule-interval">{text("backup-interval","Interval (hours)")}</Label>
                                    <Input id="backup-schedule-interval" r#type="number" value=interval.read_only() set_value=interval.write_only() />
                                </div>
                                <div class="space-y-1">
                                    <Label r#for="backup-schedule-vault">{text("backup-schedule-vault","Enrolled vault")}</Label>
                                    <Select id="backup-schedule-vault" options=options value=vault.read_only() set_value=vault.write_only() placeholder=text("backup-schedule-vault-select","Select a vault") />
                                </div>
                            </fieldset>
                            <Button disabled=Signal::derive(move || busy.get() || settings.get().is_none()) on_click=Box::new(save)>{move || if pending.get().is_some(){text("backup-schedule-retry","Retry same request")}else{text("backup-schedule-save","Save schedule")}}</Button>
                            <Show when=move || pending.get().is_some()>
                                <Button variant=rustok_ui_leptos::ButtonVariant::Outline disabled=Signal::derive(move || busy.get()) on_click=Box::new(move || {
                                    if busy.get_untracked() { return; }
                                    if let Some(observed) = settings.get_untracked() {
                                        pending.set(None); notice.set(None); apply(observed);
                                    }
                                })>{text("backup-schedule-discard","Discard retry after review")}</Button>
                            </Show>
                        </Show>
                    </Show>
                </div>
            </CardContent>
        </Card>
    }
}
