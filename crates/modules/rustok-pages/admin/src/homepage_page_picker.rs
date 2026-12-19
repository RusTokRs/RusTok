use leptos::prelude::*;
use rustok_ui_leptos::{Button, ButtonVariant, Input, Size};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    i18n::t,
    model::{HomepagePageOption, HomepagePageOptions},
    transport,
};

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
struct SearchRequest {
    terms: Option<String>,
    offset: i32,
    generation: u64,
}

#[derive(Clone)]
enum Draft {
    Unchanged,
    Clear,
    Page(HomepagePageOption),
}

impl Draft {
    fn mutation_page(&self) -> Option<Option<Uuid>> {
        match self {
            Self::Unchanged => None,
            Self::Clear => Some(None),
            Self::Page(option) => Some(Some(option.id)),
        }
    }
}

fn option_label(option: &HomepagePageOption) -> String {
    let title = option.title.trim();
    if title.is_empty() {
        return option.slug.clone();
    }
    if option.slug.is_empty() {
        return title.to_owned();
    }
    format!("{title} · {}", option.slug)
}

fn assigned_label(
    result: Option<&HomepagePageOptions>,
    page: Uuid,
    loading_label: &str,
    unavailable_label: &str,
) -> String {
    match result {
        None => loading_label.to_owned(),
        Some(result) => result
            .included
            .iter()
            .find(|option| option.id == page)
            .map(option_label)
            .unwrap_or_else(|| format!("{unavailable_label} ({page})")),
    }
}

#[component]
pub(crate) fn HomepagePagePicker(
    ui_locale: String,
    channel_id: Uuid,
    tenant_slug: String,
    language: String,
    #[prop(optional_no_strip)] explicit: Option<Uuid>,
    #[prop(optional_no_strip)] inherited: Option<Uuid>,
    target_override: bool,
    token: Signal<Option<String>>,
    scope_current: Signal<bool>,
    can_edit: Signal<bool>,
    disabled: Signal<bool>,
    on_save: Callback<Option<Uuid>>,
) -> impl IntoView {
    let ui_locale = StoredValue::new(ui_locale);
    let text = move |key, fallback| ui_locale.with_value(|locale| t(Some(locale), key, fallback));
    let draft = RwSignal::new(Draft::Unchanged);
    let (entry, set_entry) = signal(String::new());
    let request = RwSignal::new(SearchRequest::default());
    let previous = RwSignal::new(Vec::<i32>::new());
    let include_page_ids = explicit
        .into_iter()
        .chain(inherited.filter(|page| Some(*page) != explicit))
        .collect::<Vec<_>>();
    let fetch_without_editor = !include_page_ids.is_empty();
    let options = Resource::new(
        move || {
            (
                scope_current.get() && (can_edit.get() || fetch_without_editor),
                request.get(),
                token.get(),
            )
        },
        move |(allowed, request, token)| {
            let include_page_ids = include_page_ids.clone();
            let tenant = tenant_slug.clone();
            let language = language.clone();
            async move {
                if !allowed {
                    return None;
                }
                let result = transport::fetch_homepage_page_options(
                    token,
                    tenant,
                    channel_id,
                    language,
                    request.terms.clone(),
                    request.offset,
                    include_page_ids,
                )
                .await
                .map_err(|_| ());
                Some((request, result))
            }
        },
    );
    let current_result = Signal::derive(move || {
        if !scope_current.get() {
            return None;
        }
        let expected = request.get();
        options
            .get()
            .flatten()
            .filter(|(read, _)| read == &expected)
            .map(|(_, result)| result)
    });
    let unavailable = text(
        "pages-homepages-page-unavailable",
        "Page no longer eligible",
    );
    let unknown = text("pages-homepages-page-unconfirmed", "Title unavailable");
    let current_label = text("pages-homepages-explicit", "Assigned page");
    let inherited_label = text("pages-homepages-inherited", "Inherited page");
    let built_in = text("pages-homepages-built-in", "Built-in layout");
    let clear = if target_override {
        text("pages-homepages-clear-override", "Use channel default")
    } else {
        text("pages-homepages-clear-default", "Use built-in layout")
    };
    let clear = StoredValue::new(clear);
    let loading = text("pages-homepages-loading", "Loading…");
    let can_act = Signal::derive(move || scope_current.get() && can_edit.get() && !disabled.get());
    let search = move || {
        if !can_act.get_untracked() {
            return;
        }
        let raw = entry.get_untracked();
        let terms = raw.trim();
        previous.set(Vec::new());
        request.update(|request| {
            request.generation = request.generation.wrapping_add(1);
            request.offset = 0;
            request.terms = (!terms.is_empty()).then(|| terms.to_owned());
        });
    };
    view! {
        <div class="space-y-3">
            <Suspense fallback=move || view! { <p role="status">{loading.clone()}</p> }>
                {move || {
                    let result = current_result.get();
                    let result = result.as_ref().and_then(|result| result.as_ref().ok());
                    let assigned = explicit.map(|page| format!(
                        "{current_label}: {}", assigned_label(result, page, &unknown, &unavailable),
                    ));
                    let inherited = inherited.map(|page| format!(
                        "{inherited_label}: {}", assigned_label(result, page, &unknown, &unavailable),
                    ));
                    if assigned.is_none() && inherited.is_none() {
                        return view! { <p class="text-sm text-muted-foreground">{built_in.clone()}</p> }.into_any();
                    }
                    view! {
                        <div class="space-y-1 text-sm text-muted-foreground">
                            {assigned.map(|label| view! { <p>{label}</p> })}
                            {inherited.map(|label| view! { <p>{label}</p> })}
                        </div>
                    }.into_any()
                }}
            </Suspense>
            <Show when=move || can_edit.get() && scope_current.get()>
                <form class="space-y-1" on:submit=move |event| { event.prevent_default(); search(); }>
                    <label for="pages-homepage-page-search">{text("pages-homepages-search", "Search published pages")}</label>
                    <div class="flex flex-wrap items-center gap-2">
                        <Input id="pages-homepage-page-search" r#type="search" value=entry set_value=set_entry
                            attr:maxlength="128" disabled=Signal::derive(move || !can_act.get())
                            class="min-w-0 flex-1" />
                        <Button r#type="submit" variant=ButtonVariant::Outline
                            disabled=Signal::derive(move || !can_act.get())>
                            {text("pages-homepages-search-submit", "Search")}
                        </Button>
                    </div>
                </form>
                <Suspense fallback=move || view! { <p role="status">{text("pages-homepages-loading", "Loading…")}</p> }>
                    {move || {
                        let displayed = request.get();
                        let Some(result) = current_result.get() else {
                            return view! { <p role="status">{text("pages-homepages-loading", "Loading…")}</p> }.into_any();
                        };
                        let Ok(result) = result else {
                            return view! {
                                <div class="space-y-2">
                                    <p role="alert">{text("pages-homepages-page-load-error", "Published pages could not be loaded.")}</p>
                                    <Button variant=ButtonVariant::Outline disabled=Signal::derive(move || !can_act.get())
                                        on_click=Box::new(move || {
                                            if can_act.get_untracked() {
                                                request.update(|request| request.generation = request.generation.wrapping_add(1));
                                            }
                                        })>{text("pages-homepages-reload", "Reload")}</Button>
                                </div>
                            }.into_any();
                        };
                        let next_offset = result.next_offset.filter(|next| *next > displayed.offset);
                        let request_at_click = StoredValue::new(displayed.clone());
                        let is_current = move || can_act.get_untracked() && request.get_untracked() == request_at_click.get_value();
                        let empty = result.options.is_empty();
                        view! {
                            {empty.then(|| view! {
                                <p role="status">{text("pages-homepages-page-empty", "No eligible published pages match this search.")}</p>
                            })}
                            <ul class="space-y-1" aria-label=text("pages-homepages-page", "Published page")>
                                {result.options.into_iter().map(|option| {
                                    let id = option.id;
                                    let label = option_label(&option);
                                    view! {
                                        <li>
                                            <Button variant=ButtonVariant::Outline size=Size::Sm
                                                disabled=Signal::derive(move || !can_act.get())
                                                attr:aria-pressed=move || draft.with(|draft| matches!(draft, Draft::Page(page) if page.id == id)).to_string()
                                                on_click=Box::new(move || {
                                                    if is_current() { draft.set(Draft::Page(option.clone())); }
                                                })>{label}</Button>
                                        </li>
                                    }
                                }).collect_view()}
                            </ul>
                            <div class="flex flex-wrap gap-2">
                                {(!previous.read().is_empty()).then(|| view! {
                                    <Button variant=ButtonVariant::Outline size=Size::Sm
                                        disabled=Signal::derive(move || !can_act.get())
                                        on_click=Box::new(move || {
                                            if !is_current() { return; }
                                            if let Some(offset) = previous.try_update(|trail| trail.pop()).flatten() {
                                                request.update(|request| {
                                                    request.offset = offset;
                                                    request.generation = request.generation.wrapping_add(1);
                                                });
                                            }
                                        })>{text("pages-homepages-page-previous", "Previous")}</Button>
                                })}
                                {next_offset.map(|offset| view! {
                                    <Button variant=ButtonVariant::Outline size=Size::Sm
                                        disabled=Signal::derive(move || !can_act.get())
                                        on_click=Box::new(move || {
                                            if !is_current() { return; }
                                            previous.update(|trail| trail.push(displayed.offset));
                                            request.update(|request| {
                                                request.offset = offset;
                                                request.generation = request.generation.wrapping_add(1);
                                            });
                                        })>{text("pages-homepages-page-next", "Next")}</Button>
                                })}
                            </div>
                        }.into_any()
                    }}
                </Suspense>
                {move || match draft.get() {
                    Draft::Unchanged => None,
                    Draft::Clear => Some(clear.get_value()),
                    Draft::Page(option) => Some(option_label(&option)),
                }.map(|label| view! {
                    <p role="status">{format!("{}: {label}", text("pages-homepages-page-selected", "Selected"))}</p>
                })}
                <div class="flex flex-wrap gap-2">
                    <Button variant=ButtonVariant::Outline
                        disabled=Signal::derive(move || !can_act.get()
                            || !(explicit.is_some() || draft.with(|draft| matches!(draft, Draft::Page(_))))
                            || draft.with(|draft| matches!(draft, Draft::Clear)))
                        on_click=Box::new(move || {
                            if can_act.get_untracked() { draft.set(Draft::Clear); }
                        })>{clear.get_value()}</Button>
                    <Button disabled=Signal::derive(move || !can_act.get()
                        || !draft.with(Draft::mutation_page).is_some_and(|page| page != explicit))
                        on_click=Box::new(move || {
                            if !can_act.get_untracked() { return; }
                            if let Some(page) = draft.with_untracked(Draft::mutation_page).filter(|page| *page != explicit) {
                                on_save.run(page);
                            }
                        })>{text("pages-homepages-save", "Save assignment")}</Button>
                </div>
            </Show>
        </div>
    }
}
