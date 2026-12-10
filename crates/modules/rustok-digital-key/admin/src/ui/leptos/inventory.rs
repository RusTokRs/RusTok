use leptos::{html, prelude::*, task::spawn_local};
use rustok_auth_ui::ui::leptos::hooks::{use_auth, use_tenant, use_token};

use crate::{
    core::manual_csv,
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
        search.set(String::new());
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
                    search.set(input.pool.clone());
                    filter.set(UnitFilter {
                        pool: input.pool,
                        batch_id: Some(id.to_string()),
                        cursors: Vec::new(),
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
                filter.set(UnitFilter { pool: search.get_untracked().trim().into(), ..UnitFilter::default() });
            }>
                <label class="grid gap-1">{text("digital-keys-filterPool", "Filter by pool or SKU")}
                    <input class=CONTROL maxlength="128" prop:value=move || search.get() on:input=move |event| search.set(event_target_value(&event)) />
                </label>
                <button class=BUTTON type="submit">{text("digital-keys-find", "Find")}</button>
                <button class=BUTTON type="button" on:click=move |_| { search.set(String::new()); filter.set(UnitFilter::default()); }>{text("digital-keys-allKeys", "All keys")}</button>
                <Show when=move || filter.with(|filter| filter.batch_id.is_some())>
                    <span class="text-sm text-muted-foreground">{text("digital-keys-importedBatch", "Showing the received batch")}</span>
                </Show>
            </form>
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
                                        let date = chrono::DateTime::from_timestamp_millis(unit.received_at)
                                            .map(|date| date.format("%Y-%m-%d").to_string());
                                        let issued = unit.issued_at.and_then(chrono::DateTime::from_timestamp_millis)
                                            .map(|date| date.format("%Y-%m-%d %H:%M").to_string())
                                            .unwrap_or_else(|| "—".into());
                                        let status = if unit.issued_at.is_some() {
                                            text("digital-keys-issued", "Issued")
                                        } else {
                                            text("digital-keys-available", "Available")
                                        };
                                        let sale = unit.sale.map(|sale| {
                                            let channel = sale.channel.unwrap_or_else(|| text("digital-keys-unknownSalesChannel", "Unknown"));
                                            view! {
                                                <span class="font-medium">{channel}</span>
                                                <span class="block text-xs text-muted-foreground">
                                                    {text("digital-keys-saleStore", "Store")} " " {sale.store_id}
                                                    " · " {text("digital-keys-saleOrder", "Order")} " " {sale.order_id}
                                                </span>
                                            }.into_any()
                                        }).unwrap_or_else(|| "—".into_any());
                                        view! { <tr>
                                            <td class="whitespace-nowrap px-3 py-2 font-mono" title=unit.id>{id}</td>
                                            <td class=CELL>{unit.pool}</td><td class=CELL>{status}</td>
                                            <td class=CELL>{sale}</td>
                                            <td class=CELL>{unit.source}</td><td class=CELL>{unit.location}</td>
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
