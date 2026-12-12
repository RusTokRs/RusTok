use std::collections::BTreeMap;

use super::actor::ActorDetails;
use leptos::{prelude::*, task::spawn_local};
use rustok_auth_ui::ui::leptos::hooks::{use_auth, use_tenant, use_token};
use rustok_ui_leptos::{Button, Input, Select, SelectOption};

use crate::{
    core::{editable, input_value, label, set_edit},
    i18n::t,
    model::{Field, FieldDefinition, FieldValues, JournalPage},
    transport::{self, ImportError, Scope},
};

#[component]
pub(super) fn PostMovement(locale: String) -> impl IntoView {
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
            let posted = transport::post_movement(&scope, &operation, id).await;
            if generation.try_get_untracked() == Some(stamp)
                && tenant.try_get_untracked().flatten().as_deref() == Some(scope.tenant.as_str())
            {
                result.set(Some(posted));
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
pub(super) fn Accounting(locale: String, flex_enabled: bool) -> impl IntoView {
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
    let is_current = move |(stamp, slug, submitted_token): (u64, String, String)| {
        generation.try_get_untracked() == Some(stamp)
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
    let editor = RwSignal::new(Ok::<Option<String>, ()>(None));
    let search = RwSignal::new(String::new());
    let (document_id, set_document_id) = signal(String::new());
    let current_filter = RwSignal::new((None::<String>, None::<String>));
    let field_key = RwSignal::new(String::new());
    let field_label = RwSignal::new(String::new());
    let field_kind = RwSignal::new("text".to_owned());
    let required = RwSignal::new(false);

    let load = move |cursor: Option<String>, filter: (Option<String>, Option<String>)| {
        let Some(scope) = scope().filter(|_| !busy.get_untracked()) else {
            return;
        };
        let request = (
            generation.get_untracked(),
            scope.tenant.clone(),
            scope.token.clone(),
        );
        busy.set(true);
        feedback.set(None);
        selected.set(None);
        values.set(FieldValues::new());
        draft.set(BTreeMap::new());
        current_filter.set(filter.clone());
        spawn_local(async move {
            let (number, document) = filter;
            let entries = transport::journal(scope.clone(), cursor, number, document).await;
            let definitions = if flex_enabled {
                Some(transport::fields(scope).await)
            } else {
                None
            };
            if is_current(request) {
                busy.set(false);
                match entries {
                    Ok(entries) => page.set(Some(entries)),
                    Err(error) => {
                        page.set(None);
                        feedback.set(Some(Err(error)));
                    }
                }
                match definitions {
                    Some(Ok(definitions)) => fields.set(Some(definitions)),
                    Some(Err(error)) => {
                        fields.set(None);
                        feedback.set(Some(Err(error)));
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
        busy.set(false);
        page.set(None);
        fields.set(None);
        selected.set(None);
        values.set(FieldValues::new());
        draft.set(BTreeMap::new());
        feedback.set(None);
        if credential.is_some() && tenant_slug.is_some() {
            load(None, (None, None));
        }
    });
    let open = move |id: String| {
        let Some(scope) = scope().filter(|_| !busy.get_untracked()) else {
            return;
        };
        let request = (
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
                    editor.set(Ok(author));
                    selected.set(Some(id));
                }
                Err(error) => feedback.set(Some(Err(error))),
            }
        });
    };
    let add = move |event: leptos::ev::SubmitEvent| {
        event.prevent_default();
        let Some(scope) = scope().filter(|_| !busy.get_untracked()) else {
            return;
        };
        let request = (
            generation.get_untracked(),
            scope.tenant.clone(),
            scope.token.clone(),
        );
        let definition = FieldDefinition {
            key: field_key.get_untracked().trim().to_owned(),
            label: field_label.get_untracked().trim().to_owned(),
            kind: field_kind.get_untracked(),
            required: required.get_untracked(),
        };
        busy.set(true);
        feedback.set(None);
        spawn_local(async move {
            let result = match transport::add_field(scope.clone(), definition).await {
                Ok(()) => transport::fields(scope).await,
                Err(error) => Err(error),
            };
            if !is_current(request) {
                return;
            }
            busy.set(false);
            match result {
                Ok(definitions) => {
                    fields.set(Some(definitions));
                    field_key.set(String::new());
                    field_label.set(String::new());
                    required.set(false);
                    feedback.set(Some(Ok(())));
                }
                Err(error) => feedback.set(Some(Err(error))),
            }
        });
    };
    let save = move |event: leptos::ev::SubmitEvent| {
        event.prevent_default();
        let Some(scope) = scope().filter(|_| !busy.get_untracked()) else {
            return;
        };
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
            generation.get_untracked(),
            scope.tenant.clone(),
            scope.token.clone(),
        );
        busy.set(true);
        feedback.set(None);
        spawn_local(async move {
            let result = transport::write_values(scope.clone(), &id, patch).await;
            let author = if result.is_ok() {
                transport::annotation_editor(scope, &id)
                    .await
                    .map_err(|_| ())
            } else {
                Ok(None)
            };
            if !is_current(request) {
                return;
            }
            busy.set(false);
            match result {
                Ok(data) => {
                    values.set(data);
                    editor.set(author);
                    draft.set(BTreeMap::new());
                    feedback.set(Some(Ok(())));
                }
                Err(error) => feedback.set(Some(Err(error))),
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
                        load(None, (rustok_ui_core::normalize_ui_text(&value), document_id.with_untracked(|id| rustok_ui_core::normalize_ui_text(id))));
                    }>
                        <label class="grid gap-1">
                            {text("digital-keys-search", "Journal number")}
                            <input class="rounded border bg-background p-2" maxlength="64" prop:value=move || search.get()
                                on:input=move |e| search.set(event_target_value(&e)) />
                        </label>
                        <label class="grid gap-1">
                            {text("digital-keys-postingDocumentId", "Batch or issue receipt ID")}
                            <Input value=document_id set_value=set_document_id />
                        </label>
                        <button class="rounded border px-3 py-2" disabled=move || busy.get()>
                            {text("digital-keys-find", "Find")}
                        </button>
                        <button type="button" class="rounded border px-3 py-2" disabled=move || busy.get()
                            on:click=move |_| { search.set(String::new()); set_document_id.set(String::new()); load(None, (None, None)); }>
                            {text("digital-keys-recent", "Latest")}
                        </button>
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
                                        <span class="text-xs text-muted-foreground">{row.posted_at} " " {metadata}</span>
                                    };
                                    view! {
                                        <li>
                                            {if flex_enabled { view! { <button type="button" class="grid w-full gap-1 py-2 text-start hover:bg-muted"
                                                aria-pressed=move || selected.get().as_deref() == Some(pressed_id.as_str())
                                                disabled=move || busy.get()
                                                on:click=move |_| open(id.clone())>{summary}</button> }.into_any()
                                            } else { view! { <div class="grid gap-1 py-2">{summary}</div> }.into_any() }}
                                            <div class="pb-2 text-xs">
                                                <ActorDetails id=row.initiated_by_user_id locale=locale.get_value() label=text("digital-keys-postedBy", "Posted by") />
                                            </div>
                                        </li>
                                    }
                                }).collect_view()}
                            </ul>
                            {next.map(|cursor| view! {
                                <button type="button" class="rounded border px-3 py-2" disabled=move || busy.get()
                                    on:click=move |_| load(Some(cursor.clone()), current_filter.get_untracked())>
                                    {text("digital-keys-next", "Next page")}
                                </button>
                            })}
                        }
                    })}
                </section>
                {flex_enabled.then(|| view! { <section class="space-y-4 rounded-lg border p-4">
                    <h2 class="text-lg font-medium">{text("digital-keys-fields", "Accounting document fields")}</h2>
                    <p class="text-sm text-muted-foreground">{text("digital-keys-help", "These definitions apply to Accounting documents across modules.")}</p>
                    <Show when=move || fields.get().is_some()>
                        <form on:submit=add>
                            <fieldset class="grid gap-2 border-b pb-4" disabled=move || busy.get()>
                            <label class="grid gap-1">{text("digital-keys-key", "Field key")}
                                <input class="rounded border bg-background p-2" required maxlength="64" placeholder="supplier_reference"
                                    prop:value=move || field_key.get() on:input=move |e| field_key.set(event_target_value(&e)) />
                            </label>
                            <label class="grid gap-1">{text("digital-keys-label", "Label")}
                                <input class="rounded border bg-background p-2" required maxlength="128"
                                    prop:value=move || field_label.get() on:input=move |e| field_label.set(event_target_value(&e)) />
                            </label>
                            <label class="grid gap-1">{text("digital-keys-type", "Field type")}
                                <select class="rounded border bg-background p-2" on:change=move |e| field_kind.set(event_target_value(&e))>
                                    <option value="text">{text("digital-keys-text", "Text")}</option>
                                    <option value="integer">{text("digital-keys-integer", "Whole number")}</option>
                                    <option value="boolean">{text("digital-keys-boolean", "Yes or no")}</option>
                                </select>
                            </label>
                            <label class="flex gap-2"><input type="checkbox" prop:checked=move || required.get()
                                on:change=move |e| required.set(event_target_checked(&e)) />{text("digital-keys-required", "Required")}</label>
                            <button class="justify-self-start rounded border px-3 py-2" disabled=move || busy.get()>
                                {text("digital-keys-add", "Add field")}
                            </button>
                            </fieldset>
                        </form>
                    </Show>
                    <Show when=move || selected.get().is_none()>
                        <p>{text("digital-keys-open", "Select a posted movement to edit its fields.")}</p>
                    </Show>
                    <Show when=move || selected.get().is_some() && fields.get().is_some()>
                        <form on:submit=save>
                            <fieldset class="grid gap-3" disabled=move || busy.get()>
                            <h3 class="font-medium">{selected_number}</h3>
                            {move || match editor.get() {
                                Ok(author) => view! { <ActorDetails id=author locale=locale.get_value() label=text("digital-keys-annotationsEditedBy", "Annotations last edited by") /> }.into_any(),
                                Err(()) => view! { <p>{text("digital-keys-annotationActorUnavailable", "Annotation author is temporarily unavailable.")}</p> }.into_any(),
                            }}
                            {move || fields.get().unwrap_or_default().into_iter().filter(editable).map(|field| {
                                let key = StoredValue::new(field.field_key.clone());
                                let title = locale.with_value(|locale| label(&field, locale));
                                let current = move || key.with_value(|key| draft.with(|draft| draft.get(key).cloned()).unwrap_or_else(|| values.with(|values| input_value(values.get(key)))));
                                let change = move |value| draft.update(|draft| { draft.insert(key.get_value(), value); });
                                let required = field.is_required;
                                let input = if field.field_type == "boolean" {
                                    view! {
                                        <select class="rounded border bg-background p-2" prop:value=current required=required
                                            on:change=move |e| change(event_target_value(&e))>
                                            <option value="">{text("digital-keys-unset", "Unset")}</option>
                                            <option value="true">{text("digital-keys-yes", "Yes")}</option>
                                            <option value="false">{text("digital-keys-no", "No")}</option>
                                        </select>
                                    }.into_any()
                                } else {
                                    view! {
                                        <input class="rounded border bg-background p-2" required=required prop:value=current
                                            inputmode=if field.field_type == "integer" { "numeric" } else { "text" }
                                            on:input=move |e| change(event_target_value(&e)) />
                                    }.into_any()
                                };
                                view! { <label class="grid gap-1">{title}{input}</label> }
                            }).collect_view()}
                            <p class="text-sm text-muted-foreground">
                                {text("digital-keys-unsupported", "This workspace edits shared text, whole number and yes/no fields.")}
                            </p>
                            <button class="justify-self-start rounded border px-3 py-2"
                                disabled=move || busy.get() || draft.with(BTreeMap::is_empty)>
                                {text("digital-keys-save", "Save fields")}
                            </button>
                            </fieldset>
                        </form>
                    </Show>
                </section> })}
            </div>
        </section>
    }
}
