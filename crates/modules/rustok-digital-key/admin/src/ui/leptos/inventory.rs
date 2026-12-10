use leptos::{html, prelude::*, task::spawn_local};
use rustok_auth_ui::ui::leptos::hooks::{use_auth, use_tenant, use_token};

use crate::{
    core::{issue_interval, manual_csv},
    i18n::t,
    model::{ReceiptInput, UnitFilter, UnitsPage},
    transport::{self, ImportError, Scope},
};

const CONTROL: &str = "rounded border bg-background px-3 py-2";
const BUTTON: &str = "rounded border px-3 py-2 disabled:opacity-50";
const CELL: &str = "px-3 py-2";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Manual,
    File,
}

fn error_text(locale: &str, error: ImportError) -> String {
    let (key, fallback) = match error {
        ImportError::Invalid => ("invalidImport", "Check the keys and batch details."),
        ImportError::Denied => ("denied", "You do not have permission for this operation."),
        ImportError::Conflict => (
            "conflict",
            "This batch or one of its keys is already registered.",
        ),
        ImportError::TooLarge => ("fileTooLarge", "The import must be 2 MiB or smaller."),
        ImportError::Unavailable => (
            "requestFailed",
            "The operation could not be confirmed. Retry without changing the form.",
        ),
    };
    t(locale, &format!("digital-keys-{key}"), fallback)
}

async fn file_payload(input: NodeRef<html::Input>) -> Result<(&'static str, Vec<u8>), ImportError> {
    #[cfg(target_arch = "wasm32")]
    {
        let file = input
            .get_untracked()
            .and_then(|input| input.files())
            .and_then(|files| files.get(0))
            .ok_or(ImportError::Invalid)?;
        let format = crate::core::file_format(&file.name()).ok_or(ImportError::Invalid)?;
        if file.size() > 2.0 * 1024.0 * 1024.0 {
            return Err(ImportError::TooLarge);
        }
        let bytes = wasm_bindgen_futures::JsFuture::from(file.array_buffer())
            .await
            .map_err(|_| ImportError::Invalid)?;
        Ok((format, js_sys::Uint8Array::new(&bytes).to_vec()))
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _input = input;
        Err(ImportError::Invalid)
    }
}

#[component]
pub(super) fn Inventory(locale: String) -> impl IntoView {
    let locale = StoredValue::new(locale);
    let text = move |key, fallback| locale.with_value(|locale| t(locale, key, fallback));
    let auth = use_auth();
    let token = use_token();
    let tenant = use_tenant();
    let generation = Memo::new(move |_| auth.client_scope().generation);
    let scope = move || {
        Some(Scope {
            token: token.try_get_untracked().flatten()?,
            tenant: tenant.try_get_untracked().flatten()?,
            locale: locale.try_get_value()?,
        })
    };
    let identity = move || {
        Some((
            generation.try_get_untracked()?,
            tenant.try_get_untracked().flatten()?,
        ))
    };
    let filter = RwSignal::new(UnitFilter::default());
    let search = RwSignal::new(String::new());
    let sales_channel = RwSignal::new(String::new());
    let issued_from = RwSignal::new(String::new());
    let issued_through = RwSignal::new(String::new());
    let invalid_interval = RwSignal::new(false);
    let reset_filters = move || {
        search.set(String::new());
        sales_channel.set(String::new());
        issued_from.set(String::new());
        issued_through.set(String::new());
        invalid_interval.set(false);
    };
    let mode = RwSignal::new(None::<Mode>);
    let attempt = RwSignal::new(None::<uuid::Uuid>);
    let result = RwSignal::new(None::<Result<UnitsPage, ImportError>>);
    let feedback = RwSignal::new(None::<Result<(), ImportError>>);
    let busy = RwSignal::new(false);
    let revision = RwSignal::new(0_u64);

    Effect::new(move |_| {
        generation.track();
        tenant.track();
        mode.set(None);
        feedback.set(None);
        busy.set(false);
        attempt.set(None);
        reset_filters();
        filter.set(UnitFilter::default());
    });
    Effect::new(move |_| {
        token.track();
        let requested_filter = filter.get();
        revision.update_untracked(|epoch| *epoch = epoch.wrapping_add(1));
        let request_revision = revision.get_untracked();
        result.set(None);
        if let Some(scope) = scope() {
            let request_identity = identity();
            spawn_local(async move {
                let page = transport::units(&scope, &requested_filter).await;
                if identity() == request_identity
                    && revision.try_get_untracked() == Some(request_revision)
                {
                    result.set(Some(page));
                }
            });
        }
    });

    let pool = NodeRef::<html::Input>::new();
    let source = NodeRef::<html::Input>::new();
    let location = NodeRef::<html::Input>::new();
    let currency = NodeRef::<html::Input>::new();
    let unit_cost = NodeRef::<html::Input>::new();
    let keys = NodeRef::<html::Textarea>::new();
    let file = NodeRef::<html::Input>::new();

    let open = move |next| {
        if mode.get_untracked() != Some(next) {
            attempt.set(None);
        }
        feedback.set(None);
        mode.set(Some(next));
    };
    let submit = move |event: leptos::ev::SubmitEvent| {
        event.prevent_default();
        let (Some(mode_value), Some(scope)) = (mode.get_untracked(), scope()) else {
            return;
        };
        if busy.get_untracked() {
            return;
        }
        let value = |node: NodeRef<html::Input>| {
            node.get_untracked()
                .map(|field| field.value().trim().to_owned())
                .unwrap_or_default()
        };
        let id = attempt.get_untracked().unwrap_or_else(uuid::Uuid::new_v4);
        let input = ReceiptInput {
            id,
            pool: value(pool),
            source: value(source),
            location: value(location),
            currency: value(currency),
            unit_cost: value(unit_cost),
        };
        let manual = keys.get_untracked().map(|area| manual_csv(&area.value()));
        let request_identity = identity();
        attempt.set(Some(id));
        busy.set(true);
        feedback.set(None);
        spawn_local(async move {
            let payload = match mode_value {
                Mode::Manual => manual
                    .map(|bytes| ("csv", bytes))
                    .ok_or(ImportError::Invalid),
                Mode::File => file_payload(file).await,
            };
            if identity() != request_identity {
                return;
            }
            let outcome = match payload {
                Ok((format, bytes)) => transport::receive(&scope, &input, format, bytes).await,
                Err(error) => Err(error),
            };
            if identity() == request_identity {
                busy.set(false);
                feedback.set(Some(outcome));
                if outcome.is_ok() {
                    attempt.set(None);
                    mode.set(None);
                    reset_filters();
                    search.set(input.pool.clone());
                    filter.set(UnitFilter {
                        pool: input.pool,
                        batch_id: Some(id.to_string()),
                        ..UnitFilter::default()
                    });
                }
            }
        });
    };
    let columns = [
        ("digital-keys-keyId", "Key ID"),
        ("digital-keys-pool", "Pool or SKU"),
        ("digital-keys-stockStatus", "Status"),
        ("digital-keys-salesChannel", "Sales channel"),
        ("digital-keys-paidAt", "Paid at (UTC)"),
        ("digital-keys-handoff", "Handoff (UTC)"),
        ("digital-keys-source", "Source"),
        ("digital-keys-location", "Location"),
        ("digital-keys-receivedAt", "Received"),
        ("digital-keys-issuedAt", "Issued at (UTC)"),
        ("digital-keys-unitCost", "Unit cost"),
    ];

    view! {
        <section class="space-y-4" aria-label=text("digital-keys-inventory", "Digital keys")>
            <div class="flex flex-wrap gap-2">
                <button class=BUTTON type="button" disabled=move || busy.get() on:click=move |_| open(Mode::Manual)>
                    {text("digital-keys-addKeys", "Add keys")}
                </button>
                <button class=BUTTON type="button" disabled=move || busy.get() on:click=move |_| open(Mode::File)>
                    {text("digital-keys-importFile", "Import file")}
                </button>
            </div>
            <Show when=move || mode.get().is_some()>
                <form class="rounded-lg border p-4" on:submit=submit on:input=move |_| attempt.set(None) on:change=move |_| attempt.set(None) autocomplete="off">
                    <fieldset disabled=move || busy.get() class="grid gap-3 md:grid-cols-3">
                        <label class="grid gap-1">{text("digital-keys-pool", "Pool or SKU")}
                            <input node_ref=pool class=CONTROL required maxlength="128" prop:value=move || filter.with(|filter| filter.pool.clone()) />
                        </label>
                        <label class="grid gap-1">{text("digital-keys-source", "Source")}<input node_ref=source class=CONTROL required maxlength="128" /></label>
                        <label class="grid gap-1">{text("digital-keys-location", "Location")}<input node_ref=location class=CONTROL required maxlength="128" /></label>
                        <label class="grid gap-1">{text("digital-keys-unitCost", "Unit cost")}<input node_ref=unit_cost class=CONTROL inputmode="decimal" value="0" required maxlength="32" /></label>
                        <label class="grid gap-1">{text("digital-keys-currency", "Currency")}<input node_ref=currency class=CONTROL value="USD" required pattern="[A-Z]{3}" maxlength="3" /></label>
                        <p class="self-end text-sm text-muted-foreground">{text("digital-keys-poolHint", "Use the product's key pool or, when unset, its exact Magento SKU.")}</p>
                        <Show when=move || mode.get() == Some(Mode::Manual) fallback=move || view! {
                            <label class="grid gap-1 md:col-span-3">{text("digital-keys-fileFormats", "CSV, Excel (.xlsx) or XML")}
                                <input node_ref=file class=CONTROL type="file" accept=".csv,.xlsx,.xml" required />
                            </label>
                        }>
                            <label class="grid gap-1 md:col-span-3">{text("digital-keys-onePerLine", "Keys, one per line")}
                                <textarea node_ref=keys class=CONTROL required spellcheck="false" rows="4" maxlength="2097152"></textarea>
                            </label>
                        </Show>
                        <div class="flex gap-2 md:col-span-3">
                            <button type="submit" class=BUTTON>{text("digital-keys-receiveKeys", "Receive keys")}</button>
                            <button type="button" class=BUTTON on:click=move |_| { attempt.set(None); mode.set(None); }>{text("digital-keys-cancelImport", "Cancel")}</button>
                        </div>
                    </fieldset>
                </form>
            </Show>
            {move || feedback.get().map(|feedback| match feedback {
                Ok(()) => view! { <p role="status">{text("digital-keys-imported", "Keys received.")}</p> }.into_any(),
                Err(error) => view! { <p role="alert">{locale.with_value(|locale| error_text(locale, error))}</p> }.into_any(),
            })}
            <form class="flex flex-wrap items-end gap-2" on:submit=move |event: leptos::ev::SubmitEvent| {
                event.prevent_default();
                let Ok((issued_from_ms, issued_until_ms)) = issue_interval(
                    &issued_from.get_untracked(), &issued_through.get_untracked()
                ) else { invalid_interval.set(true); return; };
                invalid_interval.set(false);
                filter.set(UnitFilter {
                    pool: search.get_untracked().trim().into(),
                    sales_channel: sales_channel.get_untracked().trim().into(),
                    issued_from_ms, issued_until_ms,
                    ..UnitFilter::default()
                });
            }>
                <label class="grid gap-1">{text("digital-keys-filterPool", "Filter by pool or SKU")}
                    <input class=CONTROL maxlength="128" prop:value=move || search.get() on:input=move |event| search.set(event_target_value(&event)) />
                </label>
                <label class="grid gap-1">{text("digital-keys-filterChannel", "Filter by sales channel")}
                    <input class=CONTROL maxlength="128" prop:value=move || sales_channel.get() on:input=move |event| sales_channel.set(event_target_value(&event)) />
                </label>
                <label class="grid gap-1">{text("digital-keys-issuedFrom", "Issued from (UTC)")}
                    <input class=CONTROL type="date" prop:value=move || issued_from.get() on:input=move |event| issued_from.set(event_target_value(&event)) />
                </label>
                <label class="grid gap-1">{text("digital-keys-issuedThrough", "Issued through (UTC)")}
                    <input class=CONTROL type="date" prop:value=move || issued_through.get() on:input=move |event| issued_through.set(event_target_value(&event)) />
                </label>
                <button class=BUTTON type="submit">{text("digital-keys-find", "Find")}</button>
                <button class=BUTTON type="button" on:click=move |_| { reset_filters(); filter.set(UnitFilter::default()); }>{text("digital-keys-allKeys", "All keys")}</button>
                <Show when=move || filter.with(|filter| filter.batch_id.is_some())>
                    <span class="text-sm text-muted-foreground">{text("digital-keys-importedBatch", "Showing the received batch")}</span>
                </Show>
            </form>
            <Show when=move || invalid_interval.get()>
                <p role="alert">{text("digital-keys-invalidInterval", "Check the issue dates.")}</p>
            </Show>
            {move || match result.get() {
                None => view! { <p role="status">{text("digital-keys-loadingKeys", "Loading keys…")}</p> }.into_any(),
                Some(Err(error)) => view! { <p role="alert">{locale.with_value(|locale| error_text(locale, error))}</p> }.into_any(),
                Some(Ok(page)) => {
                    let empty = page.units.is_empty();
                    let next = page.next_before_id;
                    view! {
                        <div class="overflow-x-auto rounded-lg border">
                            <table class="w-full text-left text-sm">
                                <thead class="bg-muted text-muted-foreground"><tr>
                                    {columns.iter().map(|(key, fallback)| view! { <th class=CELL scope="col">{text(key, fallback)}</th> }).collect_view()}
                                </tr></thead>
                                <tbody class="divide-y">
                                    {page.units.into_iter().map(|unit| {
                                        let id = unit.id.chars().take(8).collect::<String>();
                                        let as_time = |millis: Option<i64>| millis
                                            .and_then(chrono::DateTime::from_timestamp_millis)
                                            .map(|date| date.format("%Y-%m-%d %H:%M").to_string());
                                        let date = chrono::DateTime::from_timestamp_millis(unit.received_at)
                                            .map(|date| date.format("%Y-%m-%d").to_string());
                                        let issued = as_time(unit.issued_at).unwrap_or_else(|| "—".into());
                                        let status = if unit.issued_at.is_some() {
                                            text("digital-keys-issued", "Issued")
                                        } else {
                                            text("digital-keys-available", "Available")
                                        };
                                        let paid = as_time(unit.sale.as_ref().and_then(|sale| sale.paid_at)).unwrap_or_else(|| "—".into());
                                        let handoff = unit.sale.as_ref().map(|sale| {
                                            let (label, moment) = if let Some(delivered) = sale.delivered_at {
                                                (text("digital-keys-handoffConfirmed", "Handoff confirmed"), Some(delivered))
                                            } else if let Some(started) = sale.delivery_started_at {
                                                (text("digital-keys-handoffFetched", "Fetched, awaiting confirmation"), Some(started))
                                            } else {
                                                (text("digital-keys-handoffWaiting", "Awaiting pickup"), None)
                                            };
                                            view! { {label} <div class="whitespace-nowrap text-xs">{as_time(moment)}</div> }.into_any()
                                        }).unwrap_or_else(|| "—".into_any());
                                        let sale = unit.sale.as_ref().map(|sale| {
                                            let channel = sale.channel.clone().unwrap_or_else(|| text("digital-keys-unknownSalesChannel", "Unknown"));
                                            let store = sale.store_id.clone();
                                            let order = sale.order_id.clone();
                                            view! {
                                                <span class="font-medium">{channel}</span>
                                                <span class="block text-xs text-muted-foreground">
                                                    {text("digital-keys-saleStore", "Store")} " " {store}
                                                    " · " {text("digital-keys-saleOrder", "Order")} " " {order}
                                                </span>
                                            }.into_any()
                                        }).unwrap_or_else(|| "—".into_any());
                                        view! { <tr>
                                            <td class="whitespace-nowrap px-3 py-2 font-mono" title=unit.id>{id}</td>
                                            <td class=CELL>{unit.pool}</td><td class=CELL>{status}</td>
                                            <td class=CELL>{sale}</td><td class="whitespace-nowrap px-3 py-2">{paid}</td>
                                            <td class=CELL>{handoff}</td>
                                            <td class=CELL>{unit.source}
                                                <details class="mt-1 text-xs">
                                                    <summary class="cursor-pointer">{text("digital-keys-trace", "Batch and activity")}</summary>
                                                    <dl class="space-y-1 break-all">
                                                        <dt>{text("digital-keys-batchId", "Batch ID")}</dt><dd class="font-mono">{unit.batch_id}</dd>
                                                        <dt>{text("digital-keys-recordedBy", "Recorded by")}</dt><dd class="font-mono">{unit.recorded_by}</dd>
                                                        {unit.sale.map(|sale| view! {
                                                            <dt>{text("digital-keys-invoiceNumber", "Invoice")}</dt><dd>{sale.invoice_number}</dd>
                                                            <dt>{text("digital-keys-approvedBy", "Approved by")}</dt><dd class="font-mono">{sale.approved_by}</dd>
                                                        })}
                                                    </dl>
                                                </details>
                                            </td><td class=CELL>{unit.location}</td>
                                            <td class=CELL>{date}</td>
                                            <td class="whitespace-nowrap px-3 py-2">{issued}</td>
                                            <td class=CELL>{unit.unit_cost} " " {unit.currency}</td>
                                        </tr> }
                                    }).collect_view()}
                                    {empty.then(|| view! { <tr><td class=CELL colspan=columns.len()>{text("digital-keys-noKeys", "No keys match.")}</td></tr> })}
                                </tbody>
                            </table>
                        </div>
                        <div class="flex gap-2">
                            <Show when=move || filter.with(|filter| !filter.cursors.is_empty())>
                                <button class=BUTTON type="button" on:click=move |_| filter.update(|filter| filter.cursors.truncate(filter.cursors.len().saturating_sub(1)))>{text("digital-keys-previous", "Previous page")}</button>
                            </Show>
                            {next.map(|cursor| view! {
                                <button class=BUTTON type="button" on:click=move |_| filter.update(|filter| filter.cursors.push(cursor.clone()))>{text("digital-keys-next", "Next page")}</button>
                            })}
                        </div>
                    }.into_any()
                }
            }}
        </section>
    }
}
