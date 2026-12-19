use std::collections::BTreeMap;

use super::actor::ActorDetails;
use leptos::{prelude::*, task::spawn_local};
use rustok_auth_ui::ui::leptos::hooks::{use_auth, use_tenant, use_token};
use rustok_ui_leptos::{Button, Checkbox, Input, Select, SelectOption};

use crate::{
    core::{editable, input_value, label, set_edit},
    i18n::t,
    model::{Field, FieldDefinition, FieldValues, JournalPage, Workspace},
    transport::{self, ImportError, Scope},
};

#[component]
pub(super) fn PostMovement(locale: String, posted: Callback<()>) -> impl IntoView {
    let locale = StoredValue::new(locale);
    let text = move |key, fallback| locale.with_value(|locale| t(locale, key, fallback));
    let auth = use_auth();
    let token = use_token();
    let tenant = use_tenant();
    let generation = Memo::new(move |_| auth.client_scope().generation);
    let busy = RwSignal::new(false);
    let result = RwSignal::new(None::<Result<uuid::Uuid, ImportError>>);
    let (operation, set_operation) = signal("receive".to_owned());
    let (document, set_document) = signal(String::new());
    Effect::new(move |_| {
        generation.track();
        tenant.track();
        busy.set(false);
        result.set(None);
        set_operation.set("receive".to_owned());
        set_document.set(String::new());
    });

    let post = move |event: leptos::ev::SubmitEvent| {
        event.prevent_default();
        if busy.get_untracked() {
            return;
        }
        let Ok(id) = document.with_untracked(|document| uuid::Uuid::parse_str(document.trim()))
        else {
            result.set(Some(Err(ImportError::Invalid)));
            return;
        };
        let (Some(token), Some(slug)) = (token.get_untracked(), tenant.get_untracked()) else {
            result.set(Some(Err(ImportError::Denied)));
            return;
        };
        let scope = Scope {
            token,
            tenant: slug,
            locale: locale.get_value(),
        };
        let stamp = generation.get_untracked();
        let operation = operation.get_untracked();
        busy.set(true);
        result.set(None);
        spawn_local(async move {
            let outcome = transport::post_movement(&scope, &operation, id).await;
            if generation.try_get_untracked() == Some(stamp)
                && tenant.try_get_untracked().flatten().as_deref() == Some(scope.tenant.as_str())
            {
                result.set(Some(outcome));
                if outcome.is_ok() {
                    posted.run(());
                }
                busy.set(false);
            }
        });
    };
    view! {
        <details class="rounded-lg border p-4">
            <summary class="cursor-pointer font-medium">{text("digital-keys-postMovement", "Post stock movement")}</summary>
            <form class="flex flex-wrap items-end gap-2 pt-4" on:submit=post>
                <label class="grid gap-1">
                    {text("digital-keys-postingOperation", "Operation")}
                    <Select
                        value=operation set_value=set_operation disabled=busy
                        options=vec![
                            SelectOption::new("receive", text("digital-keys-postReceipt", "Stock receipt")),
                            SelectOption::new("issue", text("digital-keys-postIssue", "Write off cost of issued keys")),
                        ]
                        on_change=Callback::new(move |_| { set_document.set(String::new()); result.set(None); })
                    />
                </label>
                <label class="grid gap-1">
                    {move || if operation.read().as_str() == "receive" {
                        text("digital-keys-batchId", "Batch ID")
                    } else { text("digital-keys-receiptId", "Issue receipt ID") }}
                    <Input value=document set_value=set_document required=true disabled=busy
                        on_change=Callback::new(move |_| result.set(None)) />
                </label>
                <Button r#type="submit" loading=busy>{text("digital-keys-postMovement", "Post stock movement")}</Button>
            </form>
            {move || result.get().map(|posted| match posted {
                Ok(id) => view! { <p role="status" class="pt-2 break-all">
                    {text("digital-keys-postedJournalId", "Accounting journal ID")} " " <code>{id.to_string()}</code>
                </p> }.into_any(),
                Err(error) => {
                    let (key, fallback) = match error {
                        ImportError::Denied => ("digital-keys-postingDenied", "You do not have permission to post this movement."),
                        ImportError::Invalid => ("digital-keys-postingInvalid", "Check the document ID, stock movement and configured posting rule."),
                        _ => ("digital-keys-postingUnconfirmed", "Posting could not be confirmed. Retry with the same document ID."),
                    };
                    view! { <p role="alert" class="pt-2">{text(key, fallback)}</p> }.into_any()
                }
            })}
        </details>
    }
}

#[component]
pub(super) fn Accounting(
    locale: String,
    access: Workspace,
    revision: RwSignal<u64>,
    focus: RwSignal<Option<crate::model::JournalFocus>>,
) -> impl IntoView {
    let flex_enabled = access.can_read_fields;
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
    let request_epoch = RwSignal::new(0_u64);
    let is_current = move |(epoch, stamp, slug, submitted_token): (u64, u64, String, String)| {
        request_epoch.try_get_untracked() == Some(epoch)
            && generation.try_get_untracked() == Some(stamp)
            && tenant.try_get_untracked().flatten().as_deref() == Some(slug.as_str())
            && token.try_get_untracked().flatten().as_deref() == Some(submitted_token.as_str())
    };
    let busy = RwSignal::new(false);
    let feedback = RwSignal::new(None::<Result<(), String>>);
    let page = RwSignal::new(None::<JournalPage>);
    let fields = RwSignal::new(None::<Vec<Field>>);
    let values = RwSignal::new(FieldValues::new());
    let draft = RwSignal::new(BTreeMap::<String, String>::new());
    let selected = RwSignal::new(None::<String>);
    let editor = RwSignal::new(None::<String>);
    let search = RwSignal::new(String::new());
    let (document_id, set_document_id) = signal(String::new());
    let current_filter = RwSignal::new((None::<String>, None::<String>));
    let field_key = RwSignal::new(String::new());
    let field_label = RwSignal::new(String::new());
    let field_kind = RwSignal::new("text".to_owned());
    let localized = RwSignal::new(false);
    let cursors = RwSignal::new(Vec::<String>::new());
    let required = RwSignal::new(false);

    let load = move |history: Vec<String>, filter: (Option<String>, Option<String>)| {
        let cursor = history.last().cloned();
        let Some(scope) = scope().filter(|_| !busy.get_untracked()) else {
            return;
        };
        let request = (
            request_epoch.get_untracked(),
            generation.get_untracked(),
            scope.tenant.clone(),
            scope.token.clone(),
        );
        busy.set(true);
        feedback.set(None);
        spawn_local(async move {
            let (number, document) = filter.clone();
            let entries = transport::journal(scope.clone(), cursor, number, document).await;
            let definitions = if flex_enabled && is_current(request.clone()) {
                Some(transport::fields(scope).await)
            } else {
                None
            };
            if is_current(request) {
                busy.set(false);
                match entries {
                    Ok(entries) => {
                        // Only advance pagination after the requested page arrives.
                        page.set(Some(entries));
                        current_filter.set(filter);
                        cursors.set(history);
                        selected.set(None);
                        values.set(FieldValues::new());
                        draft.set(BTreeMap::new());
                        editor.set(None);
                    }
                    Err(_) => {
                        feedback.set(Some(Err(text(
                            "digital-keys-error",
                            "Could not load data.",
                        ))));
                    }
                }
                match definitions {
                    Some(Ok(definitions)) => fields.set(Some(definitions)),
                    Some(Err(_)) => {
                        fields.set(None);
                        feedback.set(Some(Err(text(
                            "digital-keys-error",
                            "Could not load data.",
                        ))));
                    }
                    None => {}
                }
            }
        });
    };
    Effect::new(move |_| {
        generation.track();
        let credential = token.get();
        let tenant_slug = tenant.get();
        let requested = focus.get();
        request_epoch.update_untracked(|epoch| *epoch = epoch.wrapping_add(1));
        busy.set(false);
        page.set(None);
        fields.set(None);
        selected.set(None);
        values.set(FieldValues::new());
        draft.set(BTreeMap::new());
        editor.set(None);
        current_filter.set((None, None));
        cursors.set(Vec::new());
        feedback.set(None);
        if credential.is_some() && tenant_slug.is_some() {
            let (number, document) = requested.map_or((None, None), |requested| {
                (
                    rustok_ui_core::normalize_ui_text(&requested.number),
                    Some(requested.document_id),
                )
            });
            search.set(number.clone().unwrap_or_default());
            set_document_id.set(document.clone().unwrap_or_default());
            load(Vec::new(), (number, document));
        }
    });
    // A confirmed posting refreshes the journal without discarding an open Flex draft.
    let seen = RwSignal::new(revision.get_untracked());
    Effect::new(move |_| {
        let wanted = revision.get();
        if busy.get() || wanted == seen.get_untracked() {
            return;
        }
        let Some(scope) = scope() else {
            return;
        };
        seen.set(wanted);
        let request = (
            request_epoch.get_untracked(),
            generation.get_untracked(),
            scope.tenant.clone(),
            scope.token.clone(),
        );
        let before = cursors.with_untracked(|history| history.last().cloned());
        let (number, document) = current_filter.get_untracked();
        busy.set(true);
        spawn_local(async move {
            let entries = transport::journal(scope, before, number, document).await;
            if is_current(request) {
                busy.set(false);
                match entries {
                    Ok(entries) => page.set(Some(entries)),
                    Err(_) => feedback.set(Some(Err(text(
                        "digital-keys-error",
                        "Could not refresh journal.",
                    )))),
                }
            }
        });
    });
    let open = move |id: String| {
        let Some(scope) = scope().filter(|_| !busy.get_untracked()) else {
            return;
        };
        let request = (
            request_epoch.get_untracked(),
            generation.get_untracked(),
            scope.tenant.clone(),
            scope.token.clone(),
        );
        busy.set(true);
        feedback.set(None);
        selected.set(None);
        draft.set(BTreeMap::new());
        spawn_local(async move {
            let result = transport::values(scope, &id).await;
            if !is_current(request) {
                return;
            }
            busy.set(false);
            match result {
                Ok((data, author)) => {
                    values.set(data);
                    editor.set(author);
                    selected.set(Some(id));
                }
                Err(_) => feedback.set(Some(Err(text(
                    "digital-keys-error",
                    "Could not load data.",
                )))),
            }
        });
    };
    let add = move |event: leptos::ev::SubmitEvent| {
        event.prevent_default();
        let Some(scope) = scope().filter(|_| !busy.get_untracked()) else {
            return;
        };
        let request = (
            request_epoch.get_untracked(),
            generation.get_untracked(),
            scope.tenant.clone(),
            scope.token.clone(),
        );
        let definition = FieldDefinition {
            key: field_key.get_untracked().trim().to_owned(),
            label: field_label.get_untracked().trim().to_owned(),
            kind: field_kind.get_untracked(),
            required: required.get_untracked(),
            localized: field_kind.get_untracked() == "text" && localized.get_untracked(),
        };
        busy.set(true);
        feedback.set(None);
        spawn_local(async move {
            let created = transport::add_field(scope.clone(), definition).await;
            if !is_current(request.clone()) {
                return;
            }
            if created.is_err() {
                busy.set(false);
                feedback.set(Some(Err(text(
                    "digital-keys-error",
                    "Could not create field.",
                ))));
                return;
            }
            let result = transport::fields(scope).await;
            if !is_current(request) {
                return;
            }
            busy.set(false);
            field_key.set(String::new());
            field_label.set(String::new());
            required.set(false);
            localized.set(false);
            match result {
                Ok(definitions) => {
                    fields.set(Some(definitions));
                    feedback.set(Some(Ok(())));
                }
                Err(_) => {
                    fields.set(None);
                    feedback.set(Some(Err(text(
                        "digital-keys-savedRefresh",
                        "Saved. Refresh the page.",
                    ))));
                }
            }
        });
    };
    let save = move |event: leptos::ev::SubmitEvent| {
        event.prevent_default();
        let Some(scope) = scope().filter(|_| !busy.get_untracked()) else {
            return;
        };
        if !access.can_edit_fields {
            return;
        }
        let Some(id) = selected.get_untracked() else {
            return;
        };
        let edits = draft.get_untracked();
        let mut patch = FieldValues::new();
        for field in fields
            .get_untracked()
            .unwrap_or_default()
            .into_iter()
            .filter(editable)
        {
            if let Some(value) = edits.get(&field.field_key)
                && set_edit(&mut patch, &field, value).is_err()
            {
                feedback.set(Some(Err(text(
                    "digital-keys-invalid",
                    "Enter a value that matches the field type.",
                ))));
                return;
            }
        }
        if patch.is_empty() {
            return;
        }
        let request = (
            request_epoch.get_untracked(),
            generation.get_untracked(),
            scope.tenant.clone(),
            scope.token.clone(),
        );
        busy.set(true);
        feedback.set(None);
        spawn_local(async move {
            let result = transport::write_values(scope.clone(), &id, patch).await;
            if !is_current(request.clone()) {
                return;
            }
            if result.is_err() {
                busy.set(false);
                feedback.set(Some(Err(text(
                    "digital-keys-error",
                    "Could not save changes.",
                ))));
                return;
            }
            let result = transport::values(scope, &id).await;
            if !is_current(request) {
                return;
            }
            busy.set(false);
            match result {
                Ok((data, author)) => {
                    values.set(data);
                    editor.set(author);
                    draft.set(BTreeMap::new());
                    feedback.set(Some(Ok(())));
                }
                Err(_) => {
                    selected.set(None);
                    draft.set(BTreeMap::new());
                    values.set(FieldValues::new());
                    feedback.set(Some(Err(text(
                        "digital-keys-savedRefresh",
                        "Saved. Refresh the page.",
                    ))));
                }
            }
        });
    };

    let selected_number = move || {
        let id = selected.get()?;
        page.get()?
            .entries
            .into_iter()
            .find(|row| row.id == id)
            .map(|row| row.transaction_number)
    };

    view! {
        <section class="space-y-6 pt-4" aria-busy=move || busy.get()>
            {move || feedback.get().map(|message| match message {
                Ok(()) => view! { <p role="status">{text("digital-keys-saved", "Saved")}</p> }.into_any(),
                Err(error) => view! { <p role="alert" class="text-destructive">{error}</p> }.into_any(),
            })}
            <div class=if flex_enabled { "grid gap-6 lg:grid-cols-2" } else { "grid gap-6" }>
                <section class="space-y-4 rounded-lg border p-4">
                    <h2 class="text-lg font-medium">{text("digital-keys-journal", "Posted movements")}</h2>
                    <form class="flex flex-wrap items-end gap-2" on:submit=move |event: leptos::ev::SubmitEvent| {
                        event.prevent_default();
                        let value = search.get_untracked();
                        load(Vec::new(), (rustok_ui_core::normalize_ui_text(&value), document_id.with_untracked(|id| rustok_ui_core::normalize_ui_text(id))));
                    }>
                        <label class="grid gap-1">
                            {text("digital-keys-search", "Journal number")}
                            <Input value=search.read_only() set_value=search.write_only() attr:maxlength="64"/>
                        </label>
                        <label class="grid gap-1">
                            {text("digital-keys-postingDocumentId", "Batch or issue receipt ID")}
                            <Input value=document_id set_value=set_document_id />
                        </label>
                        <Button r#type="submit" disabled=busy>
                            {text("digital-keys-find", "Find")}
                        </Button>
                        <Button disabled=busy
                            on_click=Box::new(move || { search.set(String::new()); set_document_id.set(String::new()); load(Vec::new(), (None, None)); })>
                            {text("digital-keys-recent", "Latest")}
                        </Button>
                    </form>
                    {move || page.get().map(|page| {
                        let next = page.next_before_id;
                        let empty = page.entries.is_empty();
                        view! {
                            <Show when=move || empty>
                                <p>{text("digital-keys-empty", "No posted movements match.")}</p>
                            </Show>
                            <ul class="divide-y">
                                {page.entries.into_iter().map(|row| {
                                    let id = row.id;
                                    let pressed_id = id.clone();
                                    let metadata = row.document_id.unwrap_or_default();
                                    let summary = view! {
                                        <span class="font-medium">{row.transaction_number}
                                            {row.is_storno.then(|| format!(" · {}", text("digital-keys-reversal", "Reversal")))}
                                        </span>
                                        <span class="text-xs text-muted-foreground">{crate::core::journal_time(&locale.get_value(), &row.posted_at)} " · " {metadata}</span>
                                    };
                                    view! {
                                        <li>
                                            {if flex_enabled { view! { <Button class="grid h-auto w-full gap-1 py-2 text-start"
                                                attr:aria-pressed=move || selected.get().as_deref() == Some(pressed_id.as_str())
                                                disabled=busy
                                                on_click=Box::new(move || open(id.clone()))>{summary}</Button> }.into_any()
                                            } else { view! { <div class="grid gap-1 py-2">{summary}</div> }.into_any() }}
                                            <div class="pb-2 text-xs">
                                                <ActorDetails id=row.initiated_by_user_id locale=locale.get_value() label=text("digital-keys-postedBy", "Posted by") />
                                            </div>
                                        </li>
                                    }
                                }).collect_view()}
                            </ul>
                            <Show when=move || !cursors.with(Vec::is_empty)>
                                <Button disabled=busy on_click=Box::new(move || {
                                    let mut history = cursors.get_untracked();
                                    history.pop();
                                    load(history, current_filter.get_untracked());
                                })>{text("digital-keys-previous","Previous page")}</Button>
                            </Show>
                            {next.map(|cursor| view! {
                                <Button disabled=busy on_click=Box::new(move || {
                                    let mut history = cursors.get_untracked();
                                    history.push(cursor.clone());
                                    load(history, current_filter.get_untracked());
                                })>
                                    {text("digital-keys-next", "Next page")}
                                </Button>
                            })}
                        }
                    })}
                </section>
                {flex_enabled.then(|| view! { <section class="space-y-4 rounded-lg border p-4">
                    <h2 class="text-lg font-medium">{text("digital-keys-fields", "Accounting document fields")}</h2>
                    <p class="text-sm text-muted-foreground">{text("digital-keys-help", "These definitions apply to Accounting documents across modules.")}</p>
                    <Show when=move || access.can_create_fields && fields.get().is_some()>
                        <form on:submit=add>
                            <fieldset class="grid gap-2 border-b pb-4" disabled=move || busy.get()>
                            <label class="grid gap-1">{text("digital-keys-key", "Field key")}
                                <Input required=true attr:maxlength="64" placeholder="supplier_reference" value=field_key.read_only() set_value=field_key.write_only()/>
                            </label>
                            <label class="grid gap-1">{text("digital-keys-label", "Label")}
                                <Input required=true attr:maxlength="128" value=field_label.read_only() set_value=field_label.write_only() />
                            </label>
                            <label class="grid gap-1">{text("digital-keys-type", "Field type")}
                                <Select value=field_kind.read_only() set_value=field_kind.write_only()
                                    on_change=Callback::new(move |_| localized.set(false))
                                    options=vec![
                                        SelectOption::new("text",text("digital-keys-text","Text")),
                                        SelectOption::new("integer",text("digital-keys-integer","Whole number")),
                                        SelectOption::new("boolean",text("digital-keys-boolean","Yes or no")),
                                    ] />
                            </label>
                            <Show when=move || field_kind.get() == "text">
                                <label class="flex gap-2"><Checkbox checked=localized.read_only() set_checked=localized.write_only()/>
                                {text("digital-keys-localized","Separate text for each language")}</label>
                            </Show>
                            <label class="flex gap-2"><Checkbox checked=required.read_only() set_checked=required.write_only()/>{text("digital-keys-required", "Required")}</label>
                            <Button class="justify-self-start" r#type="submit" disabled=busy>
                                {text("digital-keys-add", "Add field")}
                            </Button>
                            </fieldset>
                        </form>
                    </Show>
                    <Show when=move || selected.get().is_none()>
                        <p>{text("digital-keys-open", "Select a posted movement to view its fields.")}</p>
                    </Show>
                    <Show when=move || selected.get().is_some() && fields.get().is_some()>
                        <form on:submit=save>
                            <fieldset class="grid gap-3" disabled=move || busy.get() || !access.can_edit_fields>
                            <h3 class="font-medium">{selected_number}</h3>
                            {move || view! { <ActorDetails id=editor.get() locale=locale.get_value() label=text("digital-keys-annotationsEditedBy", "Annotations last edited by") /> }}
                            {move || { values.track(); fields.get().unwrap_or_default().into_iter().filter(editable).map(|field| {
                                let key = StoredValue::new(field.field_key.clone());
                                let mut title = locale.with_value(|locale| label(&field, locale));
                                if field.is_localized {
                                    title = format!("{title} · {} · {}", text("digital-keys-localized","Separate text for each language"), locale.get_value());
                                }
                                let current = move || key.with_value(|key| draft.with(|draft| draft.get(key).cloned()).unwrap_or_else(|| values.with(|values| input_value(values.get(key)))));
                                let change = move |value| draft.update(|draft| { draft.insert(key.get_value(), value); });
                                let required = field.is_required;
                                let input = if field.field_type == "boolean" {
                                    view! {
                                        <Select default_value=untrack(current) required=required on_change=Callback::new(change)
                                            options=vec![
                                                SelectOption::new("", text("digital-keys-unset","Unset")),
                                                SelectOption::new("true", text("digital-keys-yes","Yes")),
                                                SelectOption::new("false", text("digital-keys-no","No")),
                                            ]/>
                                    }.into_any()
                                } else {
                                    view! {
                                        <Input required=required derived_value=Signal::derive(current)
                                            input_mode=if field.field_type == "integer" { "numeric" } else { "text" }
                                            on_change=Callback::new(change) />
                                    }.into_any()
                                };
                                view! { <label class="grid gap-1">{title}{input}</label> }
                            }).collect_view() }}
                            <p class="text-sm text-muted-foreground">
                                {text("digital-keys-unsupported", "Text can vary by language. A missing translation may show a fallback. Only edited fields are saved.")}
                            </p>
                            <Show when=move || access.can_edit_fields>
                                <Button r#type="submit" class="justify-self-start"
                                    disabled=Signal::derive(move || busy.get() || draft.with(BTreeMap::is_empty))>
                                    {text("digital-keys-save", "Save fields")}
                                </Button>
                            </Show>
                            </fieldset>
                        </form>
                    </Show>
                </section> })}
            </div>
        </section>
    }
}
