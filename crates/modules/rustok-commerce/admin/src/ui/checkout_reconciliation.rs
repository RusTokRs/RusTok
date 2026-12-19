use leptos::{ev::SubmitEvent, prelude::*, task::spawn_local};
use rustok_auth_ui::ui::leptos::hooks::{use_auth, use_tenant, use_token};
use rustok_ui_core::UiRouteContext;
use rustok_ui_leptos::{Button, ButtonVariant, Input};
use uuid::Uuid;

use crate::{
    i18n::t,
    transport::{
        CheckoutReconciliationEntry, CheckoutReconciliationQueueItem,
        fetch_checkout_reconciliation, fetch_checkout_reconciliation_queue,
    },
};

#[derive(Clone, Copy)]
enum LookupError {
    InvalidId,
    Unavailable,
}

#[derive(Clone)]
enum Lookup {
    Loading,
    Failed(LookupError),
    Loaded(Vec<CheckoutReconciliationEntry>),
}

fn operation_id(value: &str) -> Option<Uuid> {
    let value = value.trim();
    Uuid::parse_str(value)
        .ok()
        .filter(|id| !id.is_nil() && id.hyphenated().to_string().eq_ignore_ascii_case(value))
}

#[component]
pub fn CheckoutReconciliation() -> impl IntoView {
    let locale = use_context::<UiRouteContext>().and_then(|context| context.locale);
    let auth = use_auth();
    let token = use_token();
    let tenant = use_tenant();
    let generation = Signal::derive(move || {
        let scope = auth.client_scope();
        scope.is_ready().then_some(scope.generation)
    });
    let input = RwSignal::new(String::new());
    let lookup = RwSignal::new(None::<(u64, Lookup)>);

    let current = move || {
        let scope = generation.get()?;
        lookup
            .get()
            .filter(|(observed, _)| *observed == scope)
            .map(|(_, result)| result)
    };
    let busy = move || matches!(current(), Some(Lookup::Loading));
    let request_locale = locale.clone();
    let load_journal = Callback::new(move |input_id: String| {
        if untrack(busy) {
            return;
        }
        let (Some(scope), Some(token), Some(tenant)) = (
            generation.get_untracked(),
            token.get_untracked(),
            tenant.get_untracked(),
        ) else {
            return;
        };
        let Some(id) = operation_id(&input_id) else {
            lookup.set(Some((scope, Lookup::Failed(LookupError::InvalidId))));
            return;
        };
        lookup.set(Some((scope, Lookup::Loading)));
        let locale = request_locale.clone();
        spawn_local(async move {
            let result = match fetch_checkout_reconciliation(id, token, tenant, locale).await {
                Ok(entries) => Lookup::Loaded(entries),
                Err(_) => Lookup::Failed(LookupError::Unavailable),
            };
            if generation.try_get_untracked().flatten() == Some(scope) {
                let _ = lookup.try_update(|value| *value = Some((scope, result)));
            }
        });
    });
    let on_submit = move |event: SubmitEvent| {
        event.prevent_default();
        load_journal.run(input.get_untracked());
    };
    let select_operation = Callback::new(move |id: Uuid| {
        if untrack(busy) {
            return;
        }
        let id = id.to_string();
        input.set(id.clone());
        load_journal.run(id);
    });
    let title = t(
        locale.as_deref(),
        "commerce.reconciliation.title",
        "Checkout reconciliation",
    );
    let hint = t(
        locale.as_deref(),
        "commerce.reconciliation.hint",
        "View the latest 50 decisions. This page cannot change a checkout.",
    );
    let label = t(
        locale.as_deref(),
        "commerce.reconciliation.operation",
        "Checkout operation UUID (not the order or cart ID)",
    );
    let load = t(
        locale.as_deref(),
        "commerce.reconciliation.load",
        "Load journal",
    );
    let loading = t(
        locale.as_deref(),
        "commerce.reconciliation.loading",
        "Loading journal…",
    );
    let empty = t(
        locale.as_deref(),
        "commerce.reconciliation.empty",
        "No decisions found for this operation.",
    );
    let invalid = t(
        locale.as_deref(),
        "commerce.reconciliation.invalid",
        "Enter a valid checkout operation UUID.",
    );
    let unavailable = t(
        locale.as_deref(),
        "commerce.reconciliation.unavailable",
        "Could not load the journal. Check your access and try again.",
    );
    view! {
        <section aria-labelledby="checkout-journal-title" class="space-y-4 rounded-3xl border border-border bg-card p-6">
            <h2 id="checkout-journal-title" class="text-2xl font-semibold">{title}</h2>
            <p class="text-sm text-muted-foreground">{hint}</p>
            <ReconciliationQueue select=select_operation journal_busy=Signal::derive(busy) />
            <form class="space-y-2" on:submit=on_submit>
                <label class="block text-sm font-medium" for="checkout-operation-id">{label}</label>
                <div class="flex flex-wrap gap-2">
                    <Input id="checkout-operation-id" class="min-w-56 flex-1" required=true attr:autocomplete="off"
                        value=input.read_only() disabled=Signal::derive(busy)
                        on_change=Callback::new(move |value| {
                            input.set(value);
                            lookup.set(None);
                        }) />
                    <Button variant=ButtonVariant::Outline r#type="submit"
                        disabled=Signal::derive(move || busy() || generation.get().is_none() || token.get().is_none() || tenant.get().is_none())>
                        {load}
                    </Button>
                </div>
            </form>
            {move || match current() {
                None => ().into_any(),
                Some(Lookup::Loading) => view! { <p role="status">{loading.clone()}</p> }.into_any(),
                Some(Lookup::Failed(error)) => view! {
                    <p role="alert" class="text-destructive">{match error {
                        LookupError::InvalidId => invalid.clone(),
                        LookupError::Unavailable => unavailable.clone(),
                    }}</p>
                }.into_any(),
                Some(Lookup::Loaded(entries)) if entries.is_empty() =>
                    view! { <p role="status">{empty.clone()}</p> }.into_any(),
                Some(Lookup::Loaded(entries)) => view! {
                    <ul class="space-y-3">{entries.into_iter().map(|entry| {
                        view! { <JournalEntry entry locale=locale.clone() /> }
                    }).collect_view()}</ul>
                }.into_any(),
            }}
        </section>
    }
}

#[component]
fn ReconciliationQueue(select: Callback<Uuid>, journal_busy: Signal<bool>) -> impl IntoView {
    let locale = use_context::<UiRouteContext>().and_then(|context| context.locale);
    let auth = use_auth();
    let token = use_token();
    let tenant = use_tenant();
    let refresh = RwSignal::new(0_u64);
    let key = Memo::new(move |_| {
        let scope = auth.client_scope();
        (scope.is_ready() && token.get().is_some() && tenant.get().is_some())
            .then(|| (scope.generation, refresh.get()))
    });
    type QueueState = Option<((u64, u64), Result<Vec<CheckoutReconciliationQueueItem>, ()>)>;
    let result = RwSignal::new(QueueState::None);
    let request_locale = locale.clone();
    Effect::new(move |_| {
        let (Some(stamp), Some(token), Some(tenant)) =
            (key.get(), token.get_untracked(), tenant.get_untracked())
        else {
            result.set(None);
            return;
        };
        let locale = request_locale.clone();
        spawn_local(async move {
            let rows = fetch_checkout_reconciliation_queue(token, tenant, locale)
                .await
                .map_err(|_| ());
            if key.try_get_untracked().flatten() == Some(stamp) {
                let _ = result.try_update(|value| *value = Some((stamp, rows)));
            }
        });
    });
    let current = move || {
        let stamp = key.get()?;
        result
            .get()
            .filter(|(observed, _)| *observed == stamp)
            .map(|(_, rows)| rows)
    };
    let text = |key, fallback| t(locale.as_deref(), key, fallback);
    let title = text(
        "commerce.reconciliation.queueTitle",
        "Latest 50 checkouts awaiting reconciliation",
    );
    let refresh_label = text("commerce.reconciliation.queueRefresh", "Refresh list");
    let empty = text(
        "commerce.reconciliation.queueEmpty",
        "No checkouts are awaiting reconciliation.",
    );
    let loading = text(
        "commerce.reconciliation.queueLoading",
        "Loading operations…",
    );
    let unavailable = text(
        "commerce.reconciliation.queueUnavailable",
        "Could not load operations. Refresh to try again.",
    );
    let order_label = text("commerce.reconciliation.queueOrder", "Order");
    view! {
        <section aria-labelledby="checkout-queue-title" class="space-y-3">
            <div class="flex flex-wrap items-center justify-between gap-2">
                <h3 id="checkout-queue-title" class="font-medium">{title}</h3>
                <Button variant=ButtonVariant::Outline
                    disabled=Signal::derive(move || key.get().is_none() || current().is_none())
                    on_click=Box::new(move || refresh.update(|value| *value += 1))>
                    {refresh_label}
                </Button>
            </div>
            {move || match (key.get(), current()) {
                (None, _) => ().into_any(),
                (_, None) => view! { <p role="status">{loading.clone()}</p> }.into_any(),
                (_, Some(Err(()))) => view! { <p role="alert" class="text-destructive">{unavailable.clone()}</p> }.into_any(),
                (_, Some(Ok(rows))) if rows.is_empty() =>
                    view! { <p role="status">{empty.clone()}</p> }.into_any(),
                (_, Some(Ok(rows))) => view! {
                    <ul class="max-h-72 space-y-2 overflow-y-auto">{rows.into_iter().map(|row| {
                        let id = row.id;
                        let order = row.order_id.map(|id| format!("{}: {id}", order_label));
                        let timestamp = row.updated_at.clone();
                        view! {
                            <li>
                                <Button variant=ButtonVariant::Outline class="h-auto w-full justify-start whitespace-normal p-3 text-left"
                                    disabled=journal_busy on_click=Box::new(move || select.run(id))>
                                    <span class="min-w-0">
                                        <span class="block break-all font-mono">{id.to_string()}</span>
                                        {order.map(|label| view! { <span class="block break-all text-sm">{label}</span> })}
                                        <time class="block text-sm text-muted-foreground" datetime=timestamp>{row.updated_at}</time>
                                    </span>
                                </Button>
                            </li>
                        }
                    }).collect_view()}</ul>
                }.into_any(),
            }}
        </section>
    }
}

#[component]
fn JournalEntry(entry: CheckoutReconciliationEntry, locale: Option<String>) -> impl IntoView {
    let text = |key, fallback| t(locale.as_deref(), key, fallback);
    let approval = entry.write_off_actionable.map(|available| {
        if available {
            text(
                "commerce.reconciliation.approvalCurrent",
                "Approval usable by you for this attempt",
            )
        } else {
            text(
                "commerce.reconciliation.approvalUnavailable",
                "Approval not usable by you for this attempt",
            )
        }
    });
    let amount = entry.amount.map(|amount| match entry.currency_code {
        Some(currency) => format!("{amount} {currency}"),
        None => amount,
    });
    let timestamp = entry.created_at.clone();
    let fields = [
        (
            text("commerce.reconciliation.decision", "Decision ID"),
            Some(entry.id),
        ),
        (
            text("commerce.reconciliation.operator", "Operator"),
            Some(entry.operator_id),
        ),
        (
            text("commerce.reconciliation.approver", "Approver"),
            entry.approver_id,
        ),
        (text("commerce.reconciliation.amount", "Amount"), amount),
        (
            text("commerce.reconciliation.refund", "Refund ID"),
            entry.refund_id,
        ),
        (
            text("commerce.reconciliation.refundStatus", "Refund status"),
            entry.refund_status,
        ),
        (
            text("commerce.reconciliation.evidence", "Evidence"),
            entry.evidence_ref,
        ),
    ];
    view! {
        <li class="space-y-2 rounded-xl border border-border p-4">
            <p class="font-medium"><code>{entry.action}</code>" · "<code>{entry.result_status}</code></p>
            <time class="text-sm text-muted-foreground" datetime=timestamp>{entry.created_at}</time>
            <p class="whitespace-pre-wrap break-words">{entry.reason}</p>
            {approval.map(|label| view! { <p class="text-sm font-medium">{label}</p> })}
            <dl class="grid gap-3 text-sm md:grid-cols-2">
                {fields.into_iter().filter_map(|(label, value)| value.map(|value| view! {
                    <div class="min-w-0">
                        <dt class="text-muted-foreground">{label}</dt>
                        <dd class="whitespace-pre-wrap break-words">{value}</dd>
                    </div>
                })).collect_view()}
            </dl>
        </li>
    }
}

#[cfg(test)]
mod tests {
    use super::operation_id;

    #[test]
    fn accepts_only_non_nil_canonical_checkout_operation_ids() {
        assert!(operation_id(" 1DAEAB3B-C9C8-4207-B30D-E501EE9A2C43 ").is_some());
        assert!(operation_id("00000000-0000-0000-0000-000000000000").is_none());
        assert!(operation_id("1daeab3bc9c84207b30de501ee9a2c43").is_none());
        assert!(operation_id("order-42").is_none());
    }

    #[cfg(feature = "ssr")]
    #[test]
    fn journal_controls_preserve_native_form_and_auth_gating() {
        use super::CheckoutReconciliation;
        use leptos::prelude::*;

        let html = Owner::new().with(|| view! { <CheckoutReconciliation /> }.to_html());
        assert!(html.contains(r#"for="checkout-operation-id""#), "{html}");
        let tags: Vec<_> = html
            .split('<')
            .filter_map(|tag| tag.split_once('>').map(|pair| pair.0))
            .collect();
        assert!(
            tags.iter().any(|tag| {
                tag.starts_with("input ")
                    && tag.contains(r#"id="checkout-operation-id""#)
                    && tag.contains(r#"data-slot="input""#)
                    && tag.contains(" required")
                    && tag.contains(r#"autocomplete="off""#)
            }),
            "{html}"
        );
        for kind in [r#"type="submit""#, r#"type="button""#] {
            assert!(
                tags.iter().any(|tag| {
                    tag.starts_with("button ")
                        && tag.contains(r#"data-slot="button""#)
                        && tag.contains(kind)
                        && tag.contains(" disabled")
                }),
                "{html}"
            );
        }
    }
}
