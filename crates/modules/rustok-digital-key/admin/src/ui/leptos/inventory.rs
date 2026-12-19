use std::collections::BTreeSet;

use super::actor::ActorName;
use super::key_code::KeyCode;
use leptos::{html, prelude::*, task::spawn_local};
use rustok_auth_ui::ui::leptos::hooks::{use_auth, use_tenant, use_token};
use rustok_grid_leptos::{DataGrid, GridColumnDef, GridCursorPagination};
use rustok_ui_leptos::{Button, Input, Textarea};

use crate::{
    core::{IMPORT_FORMATS, handoff_status, issue_interval, manual_csv, stock_status},
    i18n::t,
    model::{JournalFocus, ReceiptInput, StockJournalBatch, Unit, UnitFilter, UnitsPage},
    transport::{self, ImportError, Scope},
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Manual,
    File,
}

fn error_text(locale: &str, error: ImportError) -> String {
    let (key, fallback) = match error {
        ImportError::Invalid => ("invalidImport", "Check the keys and batch details."),
        ImportError::Denied => ("denied", "You do not have permission for this operation."),
        ImportError::Conflict | ImportError::Insufficient => (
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

fn save_import_template(format: &str, bytes: &[u8]) -> Result<(), ImportError> {
    #[cfg(target_arch = "wasm32")]
    {
        use web_sys::{Blob, HtmlAnchorElement, Url, wasm_bindgen::JsCast};

        let link = document()
            .create_element("a")
            .map_err(|_| ImportError::Unavailable)?
            .dyn_into::<HtmlAnchorElement>()
            .map_err(|_| ImportError::Unavailable)?;
        let parts = js_sys::Array::of1(&js_sys::Uint8Array::from(bytes));
        let url = Blob::new_with_u8_array_sequence(parts.as_ref())
            .and_then(|blob| Url::create_object_url_with_blob(&blob))
            .map_err(|_| ImportError::Unavailable)?;
        link.set_href(&url);
        link.set_download(&format!("digital-keys-template.{format}"));
        link.click();
        set_timeout(
            move || drop(Url::revoke_object_url(&url)),
            std::time::Duration::from_secs(1),
        );
        Ok(())
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = (format, bytes);
        Err(ImportError::Unavailable)
    }
}

#[component]
pub(super) fn Inventory(
    locale: String,
    can_receive: bool,
    reveal_allowed: bool,
    stock: RwSignal<u64>,
    show_journal: Memo<bool>,
    journal: RwSignal<u64>,
    journal_focus: RwSignal<Option<JournalFocus>>,
) -> impl IntoView {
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
    let template_error = RwSignal::new(false);
    let download_template = move |format: &'static str| {
        template_error.set(false);
        let (Some(scope), Some(current)) = (scope(), identity()) else {
            template_error.set(true);
            return;
        };
        spawn_local(async move {
            let result = transport::import_template(&scope, format).await;
            if identity().as_ref() == Some(&current) {
                let saved = result.and_then(|bytes| save_import_template(format, &bytes));
                template_error.set(saved.is_err());
            }
        });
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
    let can_reveal = move || {
        reveal_allowed && result.with(|result| matches!(result, Some(Ok(page)) if page.can_reveal))
    };
    let active_mode = move || {
        mode.get()
            .filter(|mode| *mode == Mode::File || can_reveal())
    };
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
        stock.track();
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

    let stock_links = RwSignal::new(None::<Result<StockJournalBatch, String>>);
    let link_epoch = RwSignal::new(0_u64);
    Effect::new(move |_| {
        token.track();
        journal.track();
        let show = show_journal.get();
        let page = result.get();
        stock_links.set(None);
        link_epoch.update_untracked(|epoch| *epoch = epoch.wrapping_add(1));
        let epoch = link_epoch.get_untracked();
        if let (true, Some(Ok(page)), Some(scope)) = (show, page, scope()) {
            if page.units.is_empty() {
                return;
            }
            let receive_ids = page
                .units
                .iter()
                .map(|unit| unit.batch_id.clone())
                .collect::<BTreeSet<_>>();
            let issue_ids = page
                .units
                .iter()
                .filter_map(|unit| unit.sale.as_ref().map(|sale| sale.receipt_id.clone()))
                .collect::<BTreeSet<_>>();
            let request_identity = identity();
            spawn_local(async move {
                let links = transport::stock_journal_links(
                    scope,
                    receive_ids.into_iter().collect(),
                    issue_ids.into_iter().collect(),
                )
                .await;
                if identity() == request_identity
                    && show_journal.try_get_untracked() == Some(true)
                    && link_epoch.try_get_untracked() == Some(epoch)
                {
                    stock_links.set(Some(links));
                }
            });
        }
    });

    let (pool, set_pool) = signal(String::new());
    let (source, set_source) = signal(String::new());
    let (location, set_location) = signal(String::new());
    let (currency, set_currency) = signal("USD".to_owned());
    let (unit_cost, set_unit_cost) = signal("0".to_owned());
    let (keys, set_keys) = signal(String::new());
    let clear_form = move || {
        attempt.set(None);
        set_keys.set(String::new());
        set_source.set(String::new());
        set_location.set(String::new());
        set_currency.set("USD".to_owned());
        set_unit_cost.set("0".to_owned());
        mode.set(None);
    };
    Effect::new(move |_| {
        if mode.get() == Some(Mode::Manual) && !can_reveal() {
            clear_form();
        }
    });
    let file = NodeRef::<html::Input>::new();

    let open = move |next| {
        if !can_receive || (next == Mode::Manual && !untrack(can_reveal)) {
            return;
        }
        if mode.get_untracked() != Some(next) {
            clear_form();
            set_pool.set(filter.with_untracked(|filter| filter.pool.clone()));
        }
        feedback.set(None);
        mode.set(Some(next));
    };
    let submit = move |event: leptos::ev::SubmitEvent| {
        event.prevent_default();
        let (Some(mode_value), Some(scope)) = (untrack(active_mode), scope()) else {
            return;
        };
        if busy.get_untracked() {
            return;
        }
        let value = |field: ReadSignal<String>| field.with_untracked(|v| v.trim().to_owned());
        let id = attempt.get_untracked().unwrap_or_else(uuid::Uuid::new_v4);
        let input = ReceiptInput {
            id,
            pool: value(pool),
            source: value(source),
            location: value(location),
            currency: value(currency),
            unit_cost: value(unit_cost).replace(',', "."),
        };
        let manual = (mode_value == Mode::Manual).then(|| keys.with_untracked(|k| manual_csv(k)));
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
                    clear_form();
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
        ("keyId", "digital-keys-keyId", "Key ID"),
        ("keyCode", "digital-keys-keyCode", "Key code"),
        ("pool", "digital-keys-pool", "Pool or SKU"),
        ("stockStatus", "digital-keys-stockStatus", "Status"),
        ("salesChannel", "digital-keys-salesChannel", "Sales channel"),
        ("paidAt", "digital-keys-paidAt", "Paid at (UTC)"),
        ("handoff", "digital-keys-handoff", "Handoff (UTC)"),
        ("source", "digital-keys-source", "Source"),
        ("location", "digital-keys-location", "Location"),
        ("receivedAt", "digital-keys-receivedAt", "Received"),
        ("issuedAt", "digital-keys-issuedAt", "Issued at (UTC)"),
        ("unitCost", "digital-keys-unitCost", "Unit cost"),
    ]
    .into_iter()
    .map(|(id, key, fallback)| GridColumnDef::new(id, text(key, fallback)).not_sortable())
    .collect::<Vec<_>>();
    let columns = StoredValue::new(columns);
    let render_cell = Callback::new(move |(unit, column): (Unit, String)| {
        let locale = locale.get_value();
        if column == "keyCode" {
            let allowed = untrack(can_reveal);
            return view! { <KeyCode id=unit.id allowed=allowed locale=locale /> }.into_any();
        }
        if column == "receiptJournal" || column == "issueJournal" {
            let receive = column == "receiptJournal";
            let source = if receive {
                Some(unit.batch_id)
            } else {
                unit.sale.map(|sale| sale.receipt_id)
            };
            return (move || {
                stock_links.with(|links| {
                    stock_journal_cell(receive, source.clone(), links, journal_focus, &locale)
                })
            })
            .into_any();
        }
        unit_cell(unit, &column, &locale)
    });

    view! {
        <section class="space-y-4" aria-label=text("digital-keys-inventory", "Digital keys")>
            <Show when=move || can_receive>
            <div class="flex flex-wrap gap-2">
                <Show when=can_reveal><Button disabled=busy on_click=Box::new(move || open(Mode::Manual))>
                    {text("digital-keys-addKeys", "Add keys")}
                </Button></Show>
                <Button disabled=busy on_click=Box::new(move || {
                    template_error.set(false);
                    open(Mode::File);
                })>
                    {text("digital-keys-importFile", "Import file")}
                </Button>
            </div>
            </Show>
            <Show when=move || active_mode().is_some()>
                <form class="rounded-lg border p-4" on:submit=submit on:input=move |_| attempt.set(None) on:change=move |_| attempt.set(None) autocomplete="off">
                    <fieldset disabled=move || busy.get() class="grid gap-3 md:grid-cols-3">
                        <label class="grid gap-1">{text("digital-keys-pool", "Pool or SKU")}
                            <Input value=pool set_value=set_pool required=true attr:maxlength="128" />
                        </label>
                        <label class="grid gap-1">{text("digital-keys-source", "Source")}<Input value=source set_value=set_source required=true attr:maxlength="128" /></label>
                        <label class="grid gap-1">{text("digital-keys-location", "Location")}<Input value=location set_value=set_location required=true attr:maxlength="128" /></label>
                        <label class="grid gap-1">{text("digital-keys-unitCost", "Unit cost")}<Input value=unit_cost set_value=set_unit_cost input_mode="decimal" required=true attr:maxlength="32" /></label>
                        <label class="grid gap-1">{text("digital-keys-currency", "Currency")}<Input value=currency set_value=set_currency required=true attr:pattern="[A-Z]{3}" attr:maxlength="3" /></label>
                        <p class="self-end text-sm text-muted-foreground">{text("digital-keys-poolHint", "Use the product's key pool or, when unset, its exact Magento SKU.")}</p>
                        <Show when=move || active_mode() == Some(Mode::Manual) fallback=move || view! {
                            <label class="grid gap-1 md:col-span-3">{text("digital-keys-fileFormats", "CSV, Excel (.xlsx) or XML")}
                                <input node_ref=file type="file"
                                    accept=IMPORT_FORMATS.map(|format| format!(".{format}")).join(",") required />
                            </label>
                            <div class="grid gap-2 md:col-span-3">
                                <div class="flex flex-wrap items-center gap-2" role="group"
                                    aria-label=text("digital-keys-downloadTemplate", "Download template")>
                                    <span class="text-sm">{text("digital-keys-downloadTemplate", "Download template")}</span>
                                    {IMPORT_FORMATS.into_iter().map(|format| view! {
                                        <Button on_click=Box::new(move || download_template(format))>
                                            {format.to_ascii_uppercase()}
                                        </Button>
                                    }).collect_view()}
                                </div>
                                <p class="text-sm text-muted-foreground">
                                    {text("digital-keys-templateHint", "Replace the example key with your own before uploading. The file limit is 2 MiB and 1,000 keys.")}
                                </p>
                                <Show when=move || template_error.get()>
                                    <p role="alert">{text("digital-keys-templateFailed", "Could not download the template.")}</p>
                                </Show>
                            </div>
                        }>
                            <label class="grid gap-1 md:col-span-3">{text("digital-keys-onePerLine", "Keys, one per line")}
                                <Textarea value=keys set_value=set_keys required=true rows=4 attr:spellcheck="false" attr:maxlength="2097152"/>
                            </label>
                        </Show>
                        <div class="flex gap-2 md:col-span-3">
                            <Button r#type="submit" loading=busy>{text("digital-keys-receiveKeys", "Receive keys")}</Button>
                            <Button on_click=Box::new(clear_form)>{text("digital-keys-cancelImport", "Cancel")}</Button>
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
                    <Input attr:maxlength="128" value=search.read_only() set_value=search.write_only() />
                </label>
                <label class="grid gap-1">{text("digital-keys-filterChannel", "Filter by sales channel")}
                    <Input attr:maxlength="128" value=sales_channel.read_only() set_value=sales_channel.write_only() />
                </label>
                <label class="grid gap-1">{text("digital-keys-issuedFrom", "Issued from (UTC)")}
                    <Input r#type="date" value=issued_from.read_only() set_value=issued_from.write_only() />
                </label>
                <label class="grid gap-1">{text("digital-keys-issuedThrough", "Issued through (UTC)")}
                    <Input r#type="date" value=issued_through.read_only() set_value=issued_through.write_only() />
                </label>
                <Button r#type="submit">{text("digital-keys-find", "Find")}</Button>
                <Button on_click=Box::new(move || { reset_filters(); filter.set(UnitFilter::default()); })>{text("digital-keys-allKeys", "All keys")}</Button>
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
                    let navigation = GridCursorPagination {
                        on_previous: filter.with_untracked(|filter| !filter.cursors.is_empty()).then(|| {
                            Callback::new(move |()| filter.update(|filter| { filter.cursors.pop(); }))
                        }),
                        on_next: page.next_before_id.map(|cursor| Callback::new(move |()| {
                            filter.update(|filter| filter.cursors.push(cursor.clone()));
                        })),
                    };
                    let mut visible_columns = columns.get_value();
                    if show_journal.get() {
                        visible_columns.extend([
                            GridColumnDef::new("receiptJournal", text("digital-keys-journalReceiptColumn", "Receipt journal")).not_sortable(),
                            GridColumnDef::new("issueJournal", text("digital-keys-journalIssueColumn", "Issue journal")).not_sortable(),
                        ]);
                    }
                    view! {
                        <DataGrid
                            columns=visible_columns
                            data=RwSignal::new(page.units).into()
                            key_fn=|unit: &Unit| unit.id.clone()
                            cell_renderer=render_cell
                            empty_message=text("digital-keys-noKeys", "No keys match.")
                            aria_label=text("digital-keys-inventory", "Key inventory")
                            cursor_pagination=navigation
                        />
                    }.into_any()
                }
            }}
        </section>
    }
}

fn stock_journal_cell(
    receive: bool,
    source: Option<String>,
    result: &Option<Result<StockJournalBatch, String>>,
    focus: RwSignal<Option<JournalFocus>>,
    locale: &str,
) -> AnyView {
    let Some(source) = source else {
        return "—".into_any();
    };
    let text = |key, fallback| t(locale, key, fallback);
    let unavailable = || {
        text(
            "digital-keys-journalLinksUnavailable",
            "Journal unavailable",
        )
    };
    let batch = match result {
        None => return text("digital-keys-journalLinksLoading", "Loading journal…").into_any(),
        Some(Err(_)) => return unavailable().into_any(),
        Some(Ok(batch)) => batch,
    };
    let sources = if receive {
        &batch.receives
    } else {
        &batch.issues
    };
    let Some(links) = sources.iter().find(|row| row.document_id == source) else {
        return unavailable().into_any();
    };
    if links.entries.is_empty() && !links.incomplete {
        return text("digital-keys-journalLinksEmpty", "Not posted").into_any();
    }
    let show_all = {
        let source = source.clone();
        move |_| {
            focus.set(Some(JournalFocus {
                document_id: source.clone(),
                number: String::new(),
            }))
        }
    };
    let rows = links.entries.iter().cloned().map(|entry| {
        let document_id = source.clone();
        let number = entry.transaction_number.clone();
        let open = move |_| focus.set(Some(JournalFocus { document_id: document_id.clone(), number: number.clone() }));
        view! { <li attr:data-journal-id=entry.id>
            <a class="underline" href="#digital-key-journal" on:click=open>{entry.transaction_number}</a>
            {entry.is_storno.then(|| text("digital-keys-reversal", "Reversal"))}
        </li> }
    }).collect_view();
    view! { <ul class="space-y-1">
        {rows}
        {links.incomplete.then(|| view! { <li>
            <a class="underline" href="#digital-key-journal" on:click=show_all>
                {text("digital-keys-journalLinksIncomplete", "View all in journal")}
            </a>
        </li> })}
    </ul> }
    .into_any()
}

fn unit_cell(unit: Unit, column: &str, locale: &str) -> AnyView {
    let text = |key, fallback| t(locale, key, fallback);
    let as_time = |millis: Option<i64>| crate::core::utc_time(locale, millis);
    match column {
        "keyId" => {
            let id = unit.id.chars().take(8).collect::<String>();
            view! { <span class="font-mono" title=unit.id>{id}</span> }.into_any()
        }
        "pool" => unit.pool.into_any(),
        "stockStatus" => {
            let (key, fallback) = stock_status(&unit);
            text(key, fallback).into_any()
        }
        "salesChannel" => match unit.sale {
            Some(sale) => view! {
                <span class="font-medium">
                    {sale.channel.unwrap_or_else(|| text("digital-keys-unknownSalesChannel", "Unknown"))}
                </span>
                <span class="block text-xs text-muted-foreground">
                    {text("digital-keys-saleStore", "Store")} " " {sale.store_id}
                    " · " {text("digital-keys-saleOrder", "Order")} " " {sale.order_id}
                </span>
            }.into_any(),
            None => "—".into_any(),
        },
        "paidAt" => as_time(unit.sale.and_then(|sale| sale.paid_at)).into_any(),
        "handoff" => match unit.sale {
            Some(sale) => {
                let ((key, fallback), moment) =
                    handoff_status(sale.delivered_at, sale.delivery_started_at);
                let label = text(key, fallback);
                view! { {label} {moment.map(|time| view! {
                    <div class="whitespace-nowrap text-xs">{as_time(Some(time))}</div>
                })} }.into_any()
            }
            None => "—".into_any(),
        },
        "source" => {
            let details = NodeRef::<html::Details>::new();
            let opened = RwSignal::new(false);
            let locale = locale.to_owned();
            let approval_locale = locale.clone();
            let actor = unit.recorded_by;
            view! {
            {unit.source}
            <details class="mt-1 text-xs" node_ref=details on:toggle=move |_| {
                if details.get_untracked().is_some_and(|element| element.open()) { opened.set(true); }
            }>
                <summary class="cursor-pointer">{text("digital-keys-trace", "Batch and activity")}</summary>
                <dl class="space-y-1 break-all">
                    <dt>{text("digital-keys-batchId", "Batch ID")}</dt><dd class="font-mono">{unit.batch_id}</dd>
                    <dt>{text("digital-keys-recordedBy", "Recorded by")}</dt>
                    <dd><Show when=move || opened.get()><ActorName id=actor.clone() locale=locale.clone() /></Show></dd>
                    {unit.sale.map(|sale| view! {
                        <dt>{text("digital-keys-receiptId", "Issue receipt ID")}</dt><dd class="font-mono">{sale.receipt_id}</dd>
                        <dt>{text("digital-keys-externalInvoiceId", "External invoice ID")}</dt><dd>{sale.invoice_id}</dd>
                        <dt>{text("digital-keys-invoiceNumber", "Invoice")}</dt><dd>{sale.invoice_number}</dd>
                        <dt>{text("digital-keys-lineId", "Invoice line ID")}</dt><dd>{sale.line_id}</dd>
                        <dt>{text("digital-keys-approvedBy", "Approved by")}</dt><dd><Show when=move || opened.get()><ActorName id=sale.approved_by.clone() locale=approval_locale.clone()/></Show></dd>
                    })}
                </dl>
            </details>
            }.into_any()
        }
        "location" => unit.location.into_any(),
        "receivedAt" => as_time(Some(unit.received_at)).into_any(),
        "issuedAt" => as_time(unit.issued_at).into_any(),
        "unitCost" => crate::core::unit_cost(locale, &unit).into_any(),
        _ => ().into_any(),
    }
}
