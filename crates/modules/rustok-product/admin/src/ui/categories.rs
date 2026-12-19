use leptos::prelude::*;
use leptos::task::spawn_local;
use leptos_ui_routing::mounted_href;
use rustok_auth_ui::ui::leptos::hooks::{use_auth, use_tenant, use_token};
use rustok_grid::{ColumnFilters, GridPagination, RowSelection};
use rustok_grid_leptos::prelude::*;
use rustok_ui_core::UiRouteContext;
use rustok_ui_leptos::{Label, Textarea};

use super::category_image::CategoryImageEditor;
use crate::catalog_transport;
use crate::core::{
    CategoryTreeRowViewModel, build_category_tree, build_category_tree_row_view_models,
    category_create_rule_json, filter_product_categories, flatten_category_tree,
    product_category_grid_columns, slugify,
};
use crate::model::{CatalogCategoryDraft, CatalogCategorySummary};

const STRUCTURAL_CATEGORY_KIND: &str = "structural";

#[component]
fn CategoryTreeGrid(
    #[prop(into)] categories: Signal<Vec<CatalogCategorySummary>>,
    locale: Option<String>,
    empty_label: String,
    is_loading: Signal<bool>,
    on_add_child: Callback<String>,
    on_clone: Callback<CatalogCategorySummary>,
    on_image: Callback<CatalogCategorySummary>,
    show_image: Signal<bool>,
) -> impl IntoView {
    let is_ru = locale
        .as_deref()
        .map(|l| l.starts_with("ru"))
        .unwrap_or(false);
    let columns = product_category_grid_columns(locale.as_deref());
    let search = RwSignal::new(String::new());
    let filters = RwSignal::new(ColumnFilters::default());
    let selection = RwSignal::new(RowSelection::default());
    let pagination = RwSignal::new(GridPagination::new(1, 20, 0));

    let tree_rows = Memo::new(move |_| {
        let cats = categories.get();
        build_category_tree_row_view_models(&cats)
    });

    let filtered_rows = Memo::new(move |_| {
        let rows = tree_rows.get();
        let q = search.get();
        let f = filters.get();
        filter_product_categories(&rows, &f, if q.trim().is_empty() { None } else { Some(&q) })
    });

    Effect::new(move |_| {
        let total = filtered_rows.get().len() as u64;
        pagination.update(|p| p.set_total(total));
    });

    let paged_rows = Memo::new(move |_| {
        let list = filtered_rows.get();
        let p = pagination.get();
        let start = (p.page.saturating_sub(1)) * p.page_size;
        list.into_iter()
            .skip(start)
            .take(p.page_size)
            .collect::<Vec<_>>()
    });

    let on_filters_change = Callback::new(move |new_filters: ColumnFilters| {
        filters.set(new_filters);
    });

    const fn category_indent_class(depth: usize) -> &'static str {
        match depth {
            0 => "pl-0",
            1 => "pl-5",
            2 => "pl-10",
            3 => "pl-14",
            4 => "pl-20",
            5 => "pl-24",
            6 => "pl-28",
            7 => "pl-32",
            _ => "pl-36",
        }
    }

    let image_label = StoredValue::new(crate::i18n::t(
        locale.as_deref(),
        "product-category-image-title",
        "Category image",
    ));
    let cell_renderer = Callback::new(move |(row, col_id): (CategoryTreeRowViewModel, String)| {
        match col_id.as_str() {
            "category" => {
                let indent_class = category_indent_class(row.depth);
                view! {
                    <div class=format!("flex items-center gap-1.5 {indent_class}")>
                        <span class="text-muted-foreground/60 text-xs">
                            {if row.depth == 0 { "📁" } else { "↳ 📄" }}
                        </span>
                        <span class="font-medium text-foreground">{row.category.name.clone()}</span>
                        <span class="text-[10px] font-mono text-muted-foreground/70">
                            {format!("({})", row.category.slug)}
                        </span>
                    </div>
                }.into_any()
            }
            "code" => view! {
                <span class="font-mono text-[11px] text-muted-foreground">{row.category.code.clone()}</span>
            }.into_any(),
            "kind" => {
                let is_virt = row.category.kind.to_lowercase() == "virtual";
                view! {
                    <span class=if is_virt {
                        "inline-flex items-center px-2 py-0.5 rounded-full text-[10px] font-semibold capitalize bg-purple-500/10 text-purple-600 dark:text-purple-400 border border-purple-500/20"
                    } else {
                        "inline-flex items-center px-2 py-0.5 rounded-full text-[10px] font-semibold capitalize bg-blue-500/10 text-blue-600 dark:text-blue-400 border border-blue-500/20"
                    }>
                        {row.category.kind}
                    </span>
                }.into_any()
            }
            "actions" => {
                let cat_id_sub = row.category.id.clone();
                let cat_clone = row.category.clone();
                let image_eligible = row.category.kind == STRUCTURAL_CATEGORY_KIND;
                let cat_image = StoredValue::new(row.category.clone());
                let on_sub = on_add_child;
                let on_cln = on_clone;
                view! {
                    <div class="flex items-center justify-end gap-1.5">
                        <button
                            type="button"
                            class="h-6 px-2 rounded text-[11px] font-medium bg-secondary text-secondary-foreground hover:bg-accent"
                            title=if is_ru { "Добавить дочернюю категорию" } else { "Add child category" }
                            on:click=move |_| on_sub.run(cat_id_sub.clone())
                        >
                            "+ ↳"
                        </button>
                        <Show when=move || image_eligible && show_image.get()>
                            <rustok_ui_leptos::Button size=rustok_ui_leptos::Size::Sm variant=rustok_ui_leptos::ButtonVariant::Outline
                                on_click=Box::new(move || on_image.run(cat_image.get_value()))>
                                {image_label.get_value()}
                            </rustok_ui_leptos::Button>
                        </Show>
                        <button
                            type="button"
                            class="h-6 px-2 rounded text-[11px] font-medium border border-border text-foreground hover:bg-accent"
                            title=if is_ru { "Создать категорию на основе этой" } else { "Create category from this template" }
                            on:click=move |_| on_cln.run(cat_clone.clone())
                        >
                            {if is_ru { "Копия" } else { "Clone" }}
                        </button>
                    </div>
                }.into_any()
            }
            _ => ().into_any(),
        }
    });

    view! {
        <div class="space-y-3">
            <div class="flex items-center justify-between gap-3">
                <input
                    type="text"
                    placeholder=if is_ru { "Поиск по дереву категорий..." } else { "Search category tree..." }
                    prop:value=move || search.get()
                    on:input=move |ev| search.set(event_target_value(&ev))
                    class="text-xs rounded-lg border border-border bg-background px-2.5 py-1 text-foreground outline-none focus:border-primary w-56 font-normal"
                />
            </div>
            <DataGrid
                columns=columns
                data=Signal::derive(move || paged_rows.get())
                key_fn=|row: &CategoryTreeRowViewModel| row.category.id.clone()
                cell_renderer=cell_renderer
                is_loading=is_loading
                empty_message=empty_label
                selection=selection
                pagination=pagination
                filters=filters
                on_filter_change=on_filters_change
                on_row_click=Callback::new(|_| ())
            />
        </div>
    }
}

#[component]
pub fn CategoriesPage() -> impl IntoView {
    let route_context = use_context::<UiRouteContext>().unwrap_or_default();
    let locale = route_context.locale.clone();
    let is_ru = locale.as_deref() == Some("ru");
    let base_route = route_context.admin_module_route_base("product");
    let token = use_token();
    let tenant = use_tenant();

    let image_access = super::category_image::category_image_access();
    let image_auth = use_auth();
    let image_category = RwSignal::new(None);
    let (refresh_nonce, set_refresh_nonce) = signal(0_u64);
    let (is_busy, set_is_busy) = signal(false);
    let (error_msg, set_error_msg) = signal(Option::<String>::None);
    let (success_msg, set_success_msg) = signal(Option::<String>::None);

    // Form fields for creating/editing category
    let (editing_id, set_editing_id) = signal(Option::<String>::None);
    let (cat_name, set_cat_name) = signal(String::new());
    let (cat_slug, set_cat_slug) = signal(String::new());
    let (cat_code, set_cat_code) = signal(String::new());
    let (cat_parent_id, set_cat_parent_id) = signal(String::new());
    let (cat_kind, set_cat_kind) = signal(STRUCTURAL_CATEGORY_KIND.to_owned());
    let (cat_rule_json, set_cat_rule_json) = signal(String::new());
    let rule_label = StoredValue::new(crate::i18n::t(
        locale.as_deref(),
        "product-category-rule-label",
        "Virtual category rule",
    ));
    let rule_hint = StoredValue::new(crate::i18n::t(
        locale.as_deref(),
        "product-category-rule-hint",
        "Enter a V1 JSON object with at least one condition. Example:",
    ));
    let rule_required = crate::i18n::t(
        locale.as_deref(),
        "product-category-rule-required",
        "Enter a rule for the virtual category.",
    );
    let (cat_description, set_cat_description) = signal(String::new());

    // Load categories
    let res_locale = locale.clone();
    // Resolved by the request: the page is served from an `Async` admin route, and a
    // `LocalResource` is `pending()` on the server, so the reader got the fallback.
    let categories_resource = Resource::new(
        move || {
            (
                token.get(),
                tenant.get(),
                res_locale.clone().unwrap_or_default(),
                refresh_nonce.get(),
            )
        },
        move |(tok, ten, loc, _generation)| async move {
            let bootstrap = catalog_transport::fetch_bootstrap(tok.clone(), ten.clone())
                .await
                .map_err(|e| e.to_string())?;
            let res = catalog_transport::fetch_catalog_categories(
                tok,
                ten,
                bootstrap.current_tenant.id,
                loc,
            )
            .await
            .map_err(|e| e.to_string())?;
            Ok::<Vec<CatalogCategorySummary>, String>(res.items)
        },
    );

    // Auto-generate slug and code from name
    let on_name_input = move |val: String| {
        let slug = slugify(&val);
        set_cat_name.set(val);
        if editing_id.get_untracked().is_none() {
            set_cat_slug.set(slug.clone());
            set_cat_code.set(slug.to_uppercase().replace('-', "_"));
        }
    };

    let reset_form = move || {
        set_editing_id.set(None);
        set_cat_name.set(String::new());
        set_cat_slug.set(String::new());
        set_cat_code.set(String::new());
        set_cat_parent_id.set(String::new());
        set_cat_kind.set(STRUCTURAL_CATEGORY_KIND.to_owned());
        set_cat_rule_json.set(String::new());
        set_cat_description.set(String::new());
        set_error_msg.set(None);
        set_success_msg.set(None);
    };

    // Save category
    let save_locale = locale.clone();
    let on_save_category = move |_| {
        let name = cat_name.get_untracked().trim().to_string();
        if name.is_empty() {
            set_error_msg.set(Some(
                if is_ru {
                    "Введите название категории"
                } else {
                    "Enter category name"
                }
                .to_string(),
            ));
            return;
        }

        let mut slug = cat_slug.get_untracked().trim().to_string();
        if slug.is_empty() {
            slug = slugify(&name);
        }

        let mut code = cat_code.get_untracked().trim().to_string();
        if code.is_empty() {
            code = slug.to_uppercase().replace('-', "_");
        }

        let parent_id_val = cat_parent_id.get_untracked().trim().to_string();
        let parent_id = if parent_id_val.is_empty() {
            None
        } else {
            Some(parent_id_val)
        };

        let kind = cat_kind.get_untracked();
        let Ok(rule_json) = category_create_rule_json(&kind, cat_rule_json.get_untracked()) else {
            set_error_msg.set(Some(rule_required.clone()));
            return;
        };
        let desc = cat_description.get_untracked().trim().to_string();
        let description = if desc.is_empty() { None } else { Some(desc) };

        set_is_busy.set(true);
        set_error_msg.set(None);
        set_success_msg.set(None);

        let tok = token.get_untracked();
        let ten = tenant.get_untracked();
        let loc = save_locale.clone().unwrap_or_default();

        let draft = CatalogCategoryDraft {
            parent_id,
            code,
            slug,
            kind,
            rule_json,
            name,
            description,
        };

        spawn_local(async move {
            let Ok(bootstrap) = catalog_transport::fetch_bootstrap(tok.clone(), ten.clone()).await
            else {
                set_is_busy.set(false);
                set_error_msg.set(Some("Failed to authenticate bootstrap".to_string()));
                return;
            };

            let res = catalog_transport::create_catalog_category(
                tok,
                ten,
                bootstrap.current_tenant.id,
                bootstrap.me.id,
                loc,
                draft,
            )
            .await;

            set_is_busy.set(false);
            match res {
                Ok(_) => {
                    set_success_msg.set(Some(
                        if is_ru {
                            "Категория успешно сохранена"
                        } else {
                            "Category saved successfully"
                        }
                        .to_string(),
                    ));
                    reset_form();
                    set_refresh_nonce.update(|n| *n += 1);
                }
                Err(err) => set_error_msg.set(Some(err.to_string())),
            }
        });
    };

    view! {
        <div class="flex flex-col gap-6 w-full max-w-6xl mx-auto pb-12 animate-in fade-in duration-150">
            // Header
            <div class="flex flex-col sm:flex-row sm:items-center sm:justify-between gap-4 bg-card rounded-2xl border border-border p-4 shadow-sm">
                <div class="flex items-center gap-3">
                    <a
                        href=mounted_href(&base_route)
                        class="inline-flex items-center justify-center w-8 h-8 rounded-lg border border-border bg-background text-foreground hover:bg-accent transition text-sm"
                        title=if is_ru { "Назад к каталогу" } else { "Back to catalog" }
                    >
                        "←"
                    </a>
                    <div>
                        <h1 class="text-xl font-bold tracking-tight text-foreground flex items-center gap-2">
                            <span>{if is_ru { "Категории каталога" } else { "Product Categories" }}</span>
                            <span class="text-xs font-normal px-2 py-0.5 rounded-full bg-primary/10 text-primary border border-primary/20">
                                {move || categories_resource.get().and_then(Result::ok).map(|c| c.len()).unwrap_or(0)}
                            </span>
                        </h1>
                        <p class="text-xs text-muted-foreground mt-0.5">
                            {if is_ru {
                                "Иерархическая структура каталога, физические и виртуальные категории"
                            } else {
                                "Hierarchical catalog taxonomy with physical and virtual category modes"
                            }}
                        </p>
                    </div>
                </div>

                <div class="flex items-center gap-2">
                    <a
                        href=mounted_href(&format!("{base_route}/attributes"))
                        class="h-9 px-3 rounded-xl border border-border bg-background text-xs font-medium text-foreground hover:bg-accent transition inline-flex items-center"
                    >
                        {if is_ru { "🏷️ Атрибуты" } else { "🏷️ Attributes" }}
                    </a>
                    <button
                        type="button"
                        class="h-9 px-3 rounded-xl border border-border bg-background text-xs font-medium text-foreground hover:bg-accent transition"
                        on:click=move |_| set_refresh_nonce.update(|n| *n += 1)
                    >
                        "↻ " {if is_ru { "Обновить" } else { "Refresh" }}
                    </button>
                    <button
                        type="button"
                        class="h-9 px-3.5 rounded-xl bg-primary text-primary-foreground text-xs font-semibold hover:bg-primary/90 transition shadow-sm"
                        on:click=move |_| reset_form()
                    >
                        "+ " {if is_ru { "Новая категория" } else { "New Category" }}
                    </button>
                </div>
            </div>

            // Alerts
            <Show when=move || error_msg.get().is_some()>
                <div class="rounded-xl border border-destructive/30 bg-destructive/10 px-4 py-3 text-xs text-destructive flex items-center justify-between">
                    <span>{move || error_msg.get().unwrap_or_default()}</span>
                    <button type="button" class="text-xs font-bold" on:click=move |_| set_error_msg.set(None)>"✕"</button>
                </div>
            </Show>
            <Show when=move || success_msg.get().is_some()>
                <div class="rounded-xl border border-emerald-500/30 bg-emerald-500/10 px-4 py-3 text-xs text-emerald-600 dark:text-emerald-400 flex items-center justify-between">
                    <span>{move || success_msg.get().unwrap_or_default()}</span>
                    <button type="button" class="text-xs font-bold" on:click=move |_| set_success_msg.set(None)>"✕"</button>
                </div>
            </Show>

            // Main Two-Column Layout
            <div class="grid grid-cols-1 lg:grid-cols-3 gap-6 items-start">
                // Left Column: Hierarchical Category Tree (2 cols)
                <div class="lg:col-span-2 bg-card rounded-2xl border border-border p-5 shadow-sm space-y-4">
                    <h2 class="text-sm font-semibold text-foreground border-b border-border pb-2.5">
                        {if is_ru { "Дерево категорий" } else { "Category Taxonomy Tree" }}
                    </h2>

                    <CategoryTreeGrid
                        categories=Signal::derive(move || categories_resource.get().and_then(Result::ok).unwrap_or_default())
                        locale=locale.clone()
                        empty_label=if is_ru { "Категории ещё не созданы" } else { "No categories found" }.to_string()
                        is_loading=Signal::derive(move || is_busy.get() || categories_resource.get().is_none())
                        on_add_child=Callback::new(move |parent_id: String| {
                            reset_form();
                            set_cat_parent_id.set(parent_id);
                        })
                        show_image=image_access
                        on_image=Callback::new({
                            let image_auth = image_auth.clone();
                            move |cat: CatalogCategorySummary| {
                                image_category.set(Some((cat, image_auth.client_scope_untracked(), tenant.get_untracked())));
                            }
                        })
                        on_clone=Callback::new(move |cat: CatalogCategorySummary| {
                            set_editing_id.set(Some(cat.id));
                            set_cat_name.set(format!("{} (copy)", cat.name));
                            set_cat_slug.set(format!("{}-copy", cat.slug));
                            set_cat_code.set(format!("{}_COPY", cat.code));
                            set_cat_kind.set(cat.kind);
                            set_cat_rule_json.set(String::new());
                        })
                    />
                </div>

                // Right Column: add/template form and separate persisted-image editor.
                <div class="space-y-4">
                    {move || image_category.get().filter(|(category, stamp, expected_tenant)| {
                        image_auth.client_scope() == *stamp
                            && tenant.get().as_ref() == expected_tenant.as_ref()
                            && image_access.get()
                            && categories_resource.get().and_then(Result::ok).is_some_and(|items| {
                                items.iter().any(|item| item.id == category.id && item.kind == STRUCTURAL_CATEGORY_KIND)
                            })
                    }).map(|(category, _, _)| view! {
                        <CategoryImageEditor
                            category_id=category.id category_name=category.name
                            on_close=Callback::new(move |()| image_category.set(None)) />
                    })}
                    // Add / template form
                <div class="bg-card rounded-2xl border border-border p-5 shadow-sm space-y-4">
                    <div class="flex items-center justify-between border-b border-border pb-2.5">
                        <h2 class="text-sm font-semibold text-foreground">
                            {move || if editing_id.get().is_some() {
                                if is_ru { "Категория на основе шаблона" } else { "Category from Template" }
                            } else {
                                if is_ru { "Новая категория" } else { "Add Category" }
                            }}
                        </h2>
                        <Show when=move || editing_id.get().is_some()>
                            <button
                                type="button"
                                class="text-xs text-muted-foreground hover:text-foreground"
                                on:click=move |_| reset_form()
                            >
                                {if is_ru { "Сбросить" } else { "Cancel" }}
                            </button>
                        </Show>
                    </div>

                    <div class="space-y-1.5">
                        <label class="text-xs font-medium text-foreground">
                            {if is_ru { "Название категории *" } else { "Category Name *" }}
                        </label>
                        <input
                            type="text"
                            placeholder=if is_ru { "Например, Одежда" } else { "e.g. Apparel" }
                            prop:value=move || cat_name.get()
                            on:input=move |ev| on_name_input(event_target_value(&ev))
                            class="w-full text-xs rounded-xl border border-border bg-background px-3 py-2 text-foreground font-medium outline-none focus:border-primary"
                        />
                    </div>

                    <div class="space-y-1.5">
                        <label class="text-xs font-medium text-foreground">
                            {if is_ru { "Slug (URL идентификатор) *" } else { "Slug *" }}
                        </label>
                        <input
                            type="text"
                            placeholder="apparel"
                            prop:value=move || cat_slug.get()
                            on:input=move |ev| set_cat_slug.set(event_target_value(&ev))
                            class="w-full text-xs rounded-xl border border-border bg-background px-3 py-2 text-foreground font-mono outline-none focus:border-primary"
                        />
                    </div>

                    <div class="space-y-1.5">
                        <label class="text-xs font-medium text-foreground">
                            {if is_ru { "Код категории *" } else { "Code *" }}
                        </label>
                        <input
                            type="text"
                            placeholder="APPAREL"
                            prop:value=move || cat_code.get()
                            on:input=move |ev| set_cat_code.set(event_target_value(&ev))
                            class="w-full text-xs rounded-xl border border-border bg-background px-3 py-2 text-foreground font-mono outline-none focus:border-primary"
                        />
                    </div>

                    <div class="space-y-1.5">
                        <label class="text-xs font-medium text-foreground">
                            {if is_ru { "Родительская категория" } else { "Parent Category" }}
                        </label>
                        <select
                            prop:value=move || cat_parent_id.get()
                            on:change=move |ev| set_cat_parent_id.set(event_target_value(&ev))
                            class="w-full text-xs rounded-xl border border-border bg-background px-3 py-2 text-foreground outline-none focus:border-primary"
                        >
                            <option value="">{if is_ru { "— Верхний уровень (Корень) —" } else { "— Root Level (No Parent) —" }}</option>
                            {move || {
                                let cats = categories_resource.get().and_then(Result::ok).unwrap_or_default();
                                let tree = build_category_tree(&cats);
                                let flattened = flatten_category_tree(&tree);
                                flattened.into_iter().map(|(c, depth)| {
                                    let indent = "— ".repeat(depth);
                                    view! {
                                        <option value=c.id.clone()>
                                            {format!("{}{}", indent, c.name)}
                                        </option>
                                    }
                                }).collect_view()
                            }}
                        </select>
                    </div>

                    <div class="space-y-1.5">
                        <label class="text-xs font-medium text-foreground">
                            {if is_ru { "Тип категории" } else { "Category Kind" }}
                        </label>
                        <select
                            prop:value=move || cat_kind.get()
                            on:change=move |ev| set_cat_kind.set(event_target_value(&ev))
                            class="w-full text-xs rounded-xl border border-border bg-background px-3 py-2 text-foreground outline-none focus:border-primary"
                        >
                            <option value=STRUCTURAL_CATEGORY_KIND>{if is_ru { "Структурная" } else { "Structural" }}</option>
                            <option value="virtual">{if is_ru { "Виртуальная (Цифровые услуги / Смарт-правила)" } else { "Virtual (Digital / Smart Rules)" }}</option>
                        </select>
                    </div>

                    <Show when=move || cat_kind.get() == "virtual">
                        <div class="space-y-1.5">
                            <Label r#for="catalog-category-rule">{rule_label.get_value()}</Label>
                            <Textarea
                                id="catalog-category-rule"
                                described_by="catalog-category-rule-help"
                                class="font-mono"
                                rows=5
                                required=true
                                disabled=is_busy
                                value=cat_rule_json
                                set_value=set_cat_rule_json
                            />
                            <p id="catalog-category-rule-help" class="text-xs text-muted-foreground">
                                {rule_hint.get_value()} " "
                                <code>{r#"{"version":1,"statuses":["active"],"in_stock":true}"#}</code>
                            </p>
                        </div>
                    </Show>

                    <div class="space-y-1.5">
                        <label class="text-xs font-medium text-foreground">
                            {if is_ru { "Описание" } else { "Description" }}
                        </label>
                        <textarea
                            rows="3"
                            placeholder=if is_ru { "Описание категории для каталога и SEO..." } else { "Category description for catalog and SEO..." }
                            prop:value=move || cat_description.get()
                            on:input=move |ev| set_cat_description.set(event_target_value(&ev))
                            class="w-full text-xs rounded-xl border border-border bg-background px-3 py-2 text-foreground outline-none focus:border-primary resize-y"
                        />
                    </div>

                    <div class="pt-2">
                        <button
                            type="button"
                            class="w-full h-9 rounded-xl bg-primary text-primary-foreground text-xs font-semibold hover:bg-primary/90 transition shadow-sm disabled:opacity-50"
                            disabled=move || is_busy.get()
                            on:click=on_save_category
                        >
                            {move || if is_busy.get() {
                                if is_ru { "Сохранение..." } else { "Saving..." }
                            } else {
                                if is_ru { "Сохранить категорию" } else { "Save Category" }
                            }}
                        </button>
                    </div>
                </div>
                </div>
            </div>
        </div>
    }
}
