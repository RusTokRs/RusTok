/*
 * Copyright (c) 2026 RusTokRs.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 */

//! Rendering adapter for the explicit sparse selection owned by `core::initial_catalog`.
use crate::core::initial_catalog;
use crate::model::{ProductEffectiveForm, VariantAxisDraft, VariantAxisValueDraft, VariantDraft};
use leptos::prelude::*;
use leptos::task::spawn_local;
use rustok_auth_ui::ui::leptos::hooks::{use_auth, use_tenant, use_token};
use rustok_ui_leptos::{Alert, AlertVariant, Button, Checkbox, Select, SelectOption};

#[component]
pub(super) fn InitialVariantsSection(
    locale: Option<String>,
    form: Signal<Option<ProductEffectiveForm>>,
    busy: ReadSignal<bool>,
    axes: RwSignal<Vec<VariantAxisDraft>>,
    variants: RwSignal<Vec<VariantDraft>>,
    on_add: Callback<Vec<VariantAxisValueDraft>>,
    category: Signal<String>,
    on_shared_option_saved: Callback<()>,
) -> impl IntoView {
    let (attribute, set_attribute) = signal(String::new());
    let pending = RwSignal::new(Vec::<VariantAxisValueDraft>::new());
    let error = RwSignal::new(None::<String>);
    let picker_locale = StoredValue::new(locale);
    let combination_axes = Signal::derive(move || {
        crate::core::combinations::initial_axes(&axes.get(), form.get().as_ref())
    });
    let combination_members =
        Signal::derive(move || crate::core::combinations::draft_members(&variants.get()));
    let fill_manual_tuple = Callback::new(move |values: Vec<VariantAxisValueDraft>| {
        if busy.get_untracked() {
            return;
        }
        pending.set(values);
        error.set(None);
    });
    let select_combination = Callback::new(move |values: Vec<VariantAxisValueDraft>| {
        if busy.get_untracked() {
            return;
        }
        let mut next = variants.get_untracked();
        match crate::core::combinations::append_initial_combination(
            &axes.get_untracked(),
            &mut next,
            form.get_untracked().as_ref(),
            &values,
        ) {
            Ok(()) => {
                variants.set(next);
                error.set(None);
            }
            Err(problem) => error.set(Some(crate::i18n::t(
                picker_locale.get_value().as_deref(),
                problem.message_key(),
                problem.message_key(),
            ))),
        }
    });
    view! {
        <fieldset disabled=move || busy.get()>
        <section class="space-y-3 rounded-xl border border-border p-4">
            <h3>"Initial axes and selected SKUs"</h3>
            <p class="text-xs text-muted-foreground">"Only the selected rows are created, atomically with the Product. No Cartesian grid is generated. Category changes retain this draft. Use the SKU, price and stock fields below to fill each selected row, then add it here."</p>
            {move || error.get().map(|message| view! { <Alert variant=AlertVariant::Destructive>{message}</Alert> })}
            {move || {
                let options: Vec<SelectOption> = form.get().map(|form| form.attributes.into_iter()
                    .filter(crate::core::is_eligible_axis)
                    .map(|attribute| SelectOption::new(attribute.attribute_id, attribute.label)).collect()).unwrap_or_default();
                view! { <label><span>"Add an axis"</span><Select options=options value=attribute set_value=set_attribute placeholder="Select an eligible attribute" /></label> }
            }}
            <Button on_click=Box::new(move || {
                let result = form.get_untracked().ok_or_else(|| "Load the selected category form first".to_string()).and_then(|form| {
                    let mut next = axes.get_untracked();
                    initial_catalog::add_axis(&mut next, &attribute.get_untracked(), &form)?;
                    axes.set(next); Ok(())
                });
                error.set(result.err());
            })>"Add selected axis"</Button>
            <Button on_click=Box::new(move || {
                let result = initial_catalog::suggested_axes_for_empty_draft(&axes.get_untracked(), form.get_untracked().as_ref());
                match result { Ok(next) => { axes.set(next); error.set(None); }, Err(message) => error.set(Some(message)) }
            })>"Use required and suggested axes"</Button>
            <For each=move || axes.get() key=|axis| axis.attribute_id.clone() children=move |axis| {
                let id = axis.attribute_id.clone();
                let remove_id = id.clone();
                let assignment_id = id.clone();
                let shared_option_id = id.clone();
                view! {
                    <fieldset class="space-y-2 rounded border p-3">
                        <legend>{id.clone()}</legend>
                        <Button on_click=Box::new(move || axes.update(|rows| initial_catalog::remove_axis(rows, &remove_id)))>"Remove draft axis"</Button>
                        {move || {
                            let attribute_id = id.clone();
                            let attribute = form.get().and_then(|form| form.attributes.into_iter().find(|attribute| attribute.attribute_id == attribute_id));
                            match attribute {
                                Some(attribute) => view! {
                                    <div class="flex flex-wrap gap-2">
                                        {attribute.options.into_iter().map(|option| view! {
                                            <AllowedValue axes=axes attribute_id=attribute_id.clone() option_id=option.id label=option.label />
                                        }).collect_view()}
                                    </div>
                                }.into_any(),
                                None => view! { <Alert variant=AlertVariant::Destructive>"This axis is not in the selected category. Remove or replace the retained draft axis."</Alert> }.into_any(),
                            }
                        }}
                        <SharedAxisOption
                            attribute_id=shared_option_id
                            locale=picker_locale.get_value().unwrap_or_default()
                            form=form
                            category=category
                            busy=busy
                            on_saved=on_shared_option_saved
                        />
                        <AssignmentSelect axes=axes pending=pending attribute_id=assignment_id form=form busy=busy locale=picker_locale.get_value() />
                    </fieldset>
                }
            } />
            <super::combinations::CombinationPicker
                axes=combination_axes members=combination_members
                disabled=Signal::derive(move || busy.get())
                at_capacity=Signal::derive(move || variants.get().len() >= initial_catalog::MAX_INITIAL_VARIANTS)
                on_pick=select_combination locale=picker_locale.get_value() draft=true on_manual=fill_manual_tuple
            />
            <Button on_click=Box::new(move || { pending.set(Vec::new()); })>"Clear the pending assignment tuple"</Button>
            <Button on_click=Box::new(move || on_add.run(pending.get_untracked()))>"Add selected SKU using the fields below"</Button>
            <p class="text-xs">{move || format!("{} / {} selected SKUs", variants.get().len(), initial_catalog::MAX_INITIAL_VARIANTS)}</p>
            {move || variants.get().into_iter().enumerate().map(|(index, variant)| {
                let summary = initial_catalog::initial_variant_summary(&variant);
                view! { <div class="flex items-center gap-2 text-xs"><span>{summary}</span><Button on_click=Box::new(move || variants.update(|rows| { if index < rows.len() { rows.remove(index); } }))>"Remove draft SKU"</Button></div> }
            }).collect_view()}
        </section>
        </fieldset>
    }
}

/// A shared dictionary write is not part of the unsaved Product document.
#[component]
fn SharedAxisOption(
    attribute_id: String,
    locale: String,
    form: Signal<Option<ProductEffectiveForm>>,
    category: Signal<String>,
    busy: ReadSignal<bool>,
    on_saved: Callback<()>,
) -> impl IntoView {
    use crate::model::ProductAttributeOptionDraft;

    let auth = use_auth();
    let token = use_token();
    let tenant = use_tenant();
    let scope = Signal::derive(move || auth.client_scope());
    let attribute = StoredValue::new(attribute_id);
    let is_ru = locale == "ru";
    let locale = StoredValue::new(locale);
    let open = RwSignal::new(false);
    let sending = RwSignal::new(false);
    let label = RwSignal::new(String::new());
    let code = RwSignal::new(String::new());
    let message = RwSignal::new(None::<&'static str>);
    let attempt = RwSignal::new(None::<(u64, String, String, ProductAttributeOptionDraft)>);
    let available = move || {
        let selected = category.get();
        let attribute = attribute.get_value();
        !selected.is_empty()
            && scope.get().is_ready()
            && form.get().is_some_and(|form| {
                form.category_id == selected
                    && form.attributes.iter().any(|row| {
                        row.attribute_id == attribute && crate::core::is_eligible_axis(row)
                    })
            })
    };
    let submit = move |_| {
        if busy.get_untracked() || sending.get_untracked() || !available() {
            return;
        }
        let stamp = scope.get_untracked();
        let selected = category.get_untracked();
        let request = if let Some(pending) = attempt.get_untracked() {
            if pending.0 != stamp.generation || pending.1 != selected {
                message.set(Some(if is_ru {
                    "Контекст справочника изменился."
                } else {
                    "The dictionary context changed."
                }));
                return;
            }
            pending
        } else {
            let label = label.get_untracked().trim().to_owned();
            let code = code.get_untracked().trim().to_owned();
            if label.is_empty() || code.is_empty() {
                message.set(Some(if is_ru {
                    "Заполните название и код."
                } else {
                    "Enter both a label and a code."
                }));
                return;
            }
            (
                stamp.generation,
                selected,
                uuid::Uuid::new_v4().to_string(),
                ProductAttributeOptionDraft {
                    attribute_id: attribute.get_value(),
                    label,
                    code,
                    position: 0,
                },
            )
        };
        let tok = token.get_untracked();
        let ten = tenant.get_untracked();
        let loc = locale.get_value();
        sending.set(true);
        message.set(None);
        spawn_local(async move {
            let bootstrap =
                crate::catalog_transport::fetch_bootstrap(tok.clone(), ten.clone()).await;
            if sending.try_get_untracked().is_none() {
                return;
            }
            if scope.try_get_untracked() != Some(stamp)
                || category.try_get_untracked().as_ref() != Some(&request.1)
            {
                sending.set(false);
                return;
            }
            let Ok(bootstrap) = bootstrap else {
                sending.set(false);
                message.set(Some(if is_ru {
                    "Не удалось подтвердить сеанс."
                } else {
                    "Could not verify the session."
                }));
                return;
            };
            attempt.set(Some(request.clone()));
            let result = crate::transport::create_editor_shared_axis_option(
                tok,
                ten,
                bootstrap.current_tenant.id,
                loc,
                request.3,
                request.2,
            )
            .await;
            if sending.try_get_untracked().is_none() {
                return;
            }
            sending.set(false);
            if scope.try_get_untracked() != Some(stamp) {
                return;
            }
            if matches!(result, Ok(true)) {
                attempt.set(None);
                open.set(false);
                label.set(String::new());
                code.set(String::new());
                on_saved.run(());
            } else {
                message.set(Some(if is_ru {
                    "Создание не подтверждено. Нужны права на справочник; повтор отправит тот же запрос."
                } else {
                    "Creation was not confirmed. Dictionary permission is required; retry sends the same request."
                }));
            }
        });
    };
    view! {
        <button type="button" disabled=move || busy.get() || !available() || open.get()
            on:click=move |_| open.set(true)>
            {if is_ru { "Добавить значение в справочник" } else { "Add shared value" }}
        </button>
        <Show when=move || open.get()>
            <div class="space-y-2 rounded border p-3">
                <p>{if is_ru {
                    "Будет изменён общий справочник. Выбранные SKU и допустимые значения товара не изменятся."
                } else {
                    "This changes the shared dictionary, not the selected SKU values or allowed values of this product."
                }}</p>
                <label>
                    <span>{if is_ru { "Название значения" } else { "Option label" }}</span>
                    <input prop:value=move || label.get()
                        disabled=move || sending.get() || attempt.get().is_some()
                        on:input=move |ev| label.set(event_target_value(&ev))
                        on:keydown=move |ev| if ev.key() == "Enter" { ev.prevent_default(); } />
                </label>
                <label>
                    <span>{if is_ru { "Код значения" } else { "Option code" }}</span>
                    <input prop:value=move || code.get()
                        disabled=move || sending.get() || attempt.get().is_some()
                        on:input=move |ev| code.set(event_target_value(&ev))
                        on:keydown=move |ev| if ev.key() == "Enter" { ev.prevent_default(); } />
                </label>
                <button type="button" disabled=move || sending.get() || attempt.get().is_some()
                    on:click=move |_| { open.set(false); message.set(None); }>
                    {if is_ru { "Отмена" } else { "Cancel" }}
                </button>
                <button type="button" disabled=move || sending.get() || busy.get() || !available()
                    on:click=submit>
                    {move || if attempt.get().is_some() {
                        if is_ru { "Повторить тот же запрос" } else { "Retry same request" }
                    } else if is_ru { "Сохранить в справочник" } else { "Save to shared dictionary" }}
                </button>
                {move || message.get().map(|text| view! { <p role="alert">{text}</p> })}
            </div>
        </Show>
    }
}

#[component]
fn AllowedValue(
    axes: RwSignal<Vec<VariantAxisDraft>>,
    attribute_id: String,
    option_id: String,
    label: String,
) -> impl IntoView {
    let checked_initially = axes.get_untracked().iter().any(|axis| {
        axis.attribute_id == attribute_id && axis.allowed_option_ids.contains(&option_id)
    });
    let (checked, set_checked) = signal(checked_initially);
    Effect::new(move |_| {
        let allowed = checked.get();
        axes.update(|axes| {
            initial_catalog::set_allowed_value(axes, &attribute_id, &option_id, allowed)
        });
    });
    view! { <label class="inline-flex items-center gap-1 text-xs"><Checkbox checked=checked set_checked=set_checked />{label}</label> }
}

#[component]
fn AssignmentSelect(
    axes: RwSignal<Vec<VariantAxisDraft>>,
    pending: RwSignal<Vec<VariantAxisValueDraft>>,
    attribute_id: String,
    form: Signal<Option<ProductEffectiveForm>>,
    busy: ReadSignal<bool>,
    locale: Option<String>,
) -> impl IntoView {
    let id = StoredValue::new(attribute_id);
    let locale = StoredValue::new(locale);
    let initial = pending.with_untracked(|values| {
        initial_catalog::pending_assignment_value(values, &id.get_value())
    });
    let (value, set_value) = signal(initial);
    // One-way source -> control reflection. Only an actual DOM change publishes below;
    // mounting, metadata refresh, clear and programmatic picks never erase the tuple.
    Effect::new(move |_| {
        let next = pending
            .with(|values| initial_catalog::pending_assignment_value(values, &id.get_value()));
        if value.get_untracked() != next {
            set_value.set(next);
        }
    });
    view! {
        <label on:change=move |ev| {
            if busy.get_untracked() { return; }
            let selected = event_target_value(&ev);
            pending.update(|values| initial_catalog::set_pending_assignment(values, &id.get_value(), selected));
        }>
            <span>"Value for the next selected SKU"</span>
            {move || {
                let options: Vec<SelectOption> = initial_catalog::pending_assignment_choices(
                    &axes.get(), &pending.get(), &id.get_value(), form.get().as_ref(),
                ).into_iter().map(|option| {
                    let mut view = SelectOption::new(option.id, if option.available { option.label } else {
                        format!("{} · {}", crate::i18n::t(locale.get_value().as_deref(), "product-combinations-retainedAssignment", "product-combinations-retainedAssignment"), option.label)
                    });
                    view.disabled = !option.available;
                    view
                }).collect();
                view! { <Select options=options value=value disabled=busy.get() placeholder="Select an allowed value" /> }
            }}
        </label>
    }
}
