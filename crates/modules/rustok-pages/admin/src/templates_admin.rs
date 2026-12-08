use crate::core::{self, LayoutSlots, SymbolValidationError, TemplateValidationError};
use crate::i18n::t;
use crate::layout_slots_editor::{LayoutSlotsEditor, LayoutSymbolCatalog};
use crate::model::SiteSymbolUsagePage;
use crate::symbol_workspace::SymbolWorkspace;
use crate::transport;
use leptos::ev::SubmitEvent;
use leptos::prelude::*;
use leptos::task::spawn_local;
use rustok_auth_ui::ui::leptos::hooks::{use_current_user, use_tenant, use_token};
use rustok_ui_core::{UiCspNonce, UiRouteContext};
use rustok_ui_leptos::{
    Button, ButtonVariant, Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader,
    DialogTitle, DialogTrigger, Input, Size,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TemplatesTab {
    Templates,
    Symbols,
}

#[derive(Clone, PartialEq, Eq)]
struct SymbolCatalogScope {
    token: Option<String>,
    tenant: Option<String>,
    locale: String,
}

#[derive(Clone)]
struct SymbolDeleteDialog {
    request_id: u64,
    symbol_id: String,
    revision: String,
    scope: SymbolCatalogScope,
    // None means the lookup is still running; Err is never an empty dependency list.
    usage: Option<Result<core::SiteSymbolUsageInfo, String>>,
}

impl SymbolDeleteDialog {
    fn is_current(&self, request_id: u64, scope: &SymbolCatalogScope) -> bool {
        self.request_id == request_id && &self.scope == scope
    }

    fn can_confirm(&self, request_id: u64, scope: &SymbolCatalogScope) -> bool {
        self.is_current(request_id, scope)
            && self.usage.as_ref().is_some_and(|usage| {
                usage
                    .as_ref()
                    .is_ok_and(core::SiteSymbolUsageInfo::can_delete_safely)
            })
    }
}

#[derive(Clone)]
struct SymbolUsageReport {
    request_id: u64,
    scope: SymbolCatalogScope,
    symbol_id: String,
    // None is pending; a failed lookup is not an empty report.
    pages: Option<Result<Vec<SiteSymbolUsagePage>, String>>,
}

impl SymbolUsageReport {
    fn is_current(&self, request_id: u64, scope: &SymbolCatalogScope) -> bool {
        self.request_id == request_id && &self.scope == scope
    }
}

#[component]
pub fn TemplatesAdmin(default_locale: String) -> impl IntoView {
    let token = use_token();
    let tenant = use_tenant();
    let active_tab = RwSignal::new(TemplatesTab::Templates);
    let selected_locale = RwSignal::new(default_locale);
    let refresh_generation = RwSignal::new(0_u64);
    let feedback = RwSignal::new(None::<(bool, String)>);

    // Template form state
    let template_key = RwSignal::new(String::new());
    let template_slots = RwSignal::new(LayoutSlots::default());
    let editor_user = use_current_user();
    let template_scope = move || {
        (
            editor_user.get().map(|user| user.id),
            tenant.get(),
            selected_locale.get(),
        )
    };
    let template_scope_now = move || {
        Some((
            editor_user.try_get_untracked()?.map(|user| user.id),
            tenant.try_get_untracked()?,
            selected_locale.try_get_untracked()?,
        ))
    };
    let editor_scope = RwSignal::new(template_scope());
    let editor_epoch = RwSignal::new(0_u64);
    let template_expected_revision = RwSignal::new(None::<String>);
    let template_is_editing = move || template_expected_revision.with(Option::is_some);
    let template_busy = RwSignal::new(false);

    // Symbol form state
    let symbol_id = RwSignal::new(String::new());
    let symbol_name = RwSignal::new(String::new());
    let symbol_content_json = RwSignal::new(core::default_symbol_content_json("Header"));
    let symbol_revision = RwSignal::new(None::<String>);
    let symbol_busy = RwSignal::new(false);
    let visual_workspace = RwSignal::new(None::<SymbolWorkspace>);
    let visual_error = RwSignal::new(None::<String>);
    let visual_generation = RwSignal::new(0_u64);
    let close_visual = move || {
        visual_generation.update(|generation| *generation = generation.wrapping_add(1));
        visual_workspace.set(None);
        visual_error.set(None);
    };
    let visual_available = RwSignal::new(false);
    #[cfg(all(target_arch = "wasm32", any(feature = "csr", feature = "hydrate")))]
    Effect::new(move |_| visual_available.set(true));
    let delete_dialog_target = RwSignal::new(None::<SymbolDeleteDialog>);
    let delete_request_id = RwSignal::new(0_u64);
    let delete_busy = RwSignal::new(false);
    let usage_report = RwSignal::new(None::<SymbolUsageReport>);
    let usage_request_id = RwSignal::new(0_u64);
    let ui_locale = use_context::<UiRouteContext>().unwrap_or_default().locale;
    let visual_title = StoredValue::new(t(
        ui_locale.as_deref(),
        "pages.symbolEditor.visualTitle",
        "Edit in Fly",
    ));
    let visual_help = t(
        ui_locale.as_deref(),
        "pages.symbolEditor.visualHelp",
        "Select a layer to edit its content or styles. Save the symbol to apply changes to the catalog; published pages do not change automatically.",
    );
    let visual_close = StoredValue::new(t(
        ui_locale.as_deref(),
        "pages.symbolEditor.visualClose",
        "Return to JSON",
    ));
    let visual_help = StoredValue::new(visual_help);
    let visual_save = StoredValue::new(t(
        ui_locale.as_deref(),
        "pages.symbolEditor.visualSave",
        "Save symbol",
    ));
    let visual_missing_id = StoredValue::new(t(
        ui_locale.as_deref(),
        "pages.symbolEditor.visualMissingId",
        "Enter a valid symbol ID first.",
    ));
    let visual_messages = StoredValue::new(
        rustok_page_builder_admin::editor::adapter_editor_messages(ui_locale.as_deref()),
    );
    let visual_nonce =
        StoredValue::new(use_context::<UiCspNonce>().map(|nonce| nonce.as_str().to_owned()));
    let draft_preview_label = StoredValue::new(t(
        ui_locale.as_deref(),
        "pages.layoutEditor.previewDraft",
        "Preview unsaved layout",
    ));
    let layout_usage_view = StoredValue::new(t(
        ui_locale.as_deref(),
        "pages.layoutUsage.view",
        "Find published pages",
    ));
    let layout_blockers_view = StoredValue::new(t(
        ui_locale.as_deref(),
        "pages.layoutBlockers.view",
        "Find pages blocking deletion",
    ));
    let usage_title = t(
        ui_locale.as_deref(),
        "pages.symbolUsage.title",
        "Pages to review",
    );
    let usage_view = t(
        ui_locale.as_deref(),
        "pages.symbolUsage.view",
        "View affected pages",
    );
    let usage_loading = t(
        ui_locale.as_deref(),
        "pages.symbolUsage.loading",
        "Checking page references…",
    );
    let usage_failed = t(
        ui_locale.as_deref(),
        "pages.symbolUsage.failed",
        "Could not check affected pages",
    );
    let usage_empty = t(
        ui_locale.as_deref(),
        "pages.symbolUsage.empty",
        "No saved page documents or assigned layouts use this symbol in this locale.",
    );
    #[cfg(feature = "ssr")]
    let usage_help = t(
        ui_locale.as_deref(),
        "pages.symbolUsage.help",
        "Open a saved working copy in this locale to review it. Nothing is saved or published from the preview.",
    );
    #[cfg(not(feature = "ssr"))]
    let usage_help = t(
        ui_locale.as_deref(),
        "pages.symbolUsage.noAutoPublish",
        "Review the reported locale before publishing. Nothing is published automatically.",
    );
    let usage_retry = t(ui_locale.as_deref(), "pages.symbolUsage.retry", "Retry");
    let usage_close = t(ui_locale.as_deref(), "pages.symbolUsage.close", "Close");
    let catalog_scope = move || SymbolCatalogScope {
        token: token.get(),
        tenant: tenant.get(),
        locale: selected_locale.get(),
    };
    let catalog_scope_now = move || {
        Some(SymbolCatalogScope {
            token: token.try_get_untracked()?,
            tenant: tenant.try_get_untracked()?,
            locale: selected_locale.try_get_untracked()?,
        })
    };

    // Changing account, tenant or locale invalidates the inspected scope.
    Effect::new(move |_| {
        let scope = catalog_scope();
        if delete_dialog_target
            .get_untracked()
            .is_some_and(|dialog| dialog.scope != scope)
        {
            delete_dialog_target.set(None);
        }
        if usage_report
            .get_untracked()
            .is_some_and(|report| report.scope != scope)
        {
            usage_report.set(None);
        }
    });

    let load_symbol_usage = move |id: String, scope: SymbolCatalogScope| {
        usage_request_id.update(|value| *value = value.wrapping_add(1));
        let request_id = usage_request_id.get_untracked();
        usage_report.set(Some(SymbolUsageReport {
            request_id,
            scope: scope.clone(),
            symbol_id: id.clone(),
            pages: None,
        }));
        spawn_local(async move {
            let result = transport::fetch_site_symbol_usage_pages(
                scope.token.clone(),
                scope.tenant.clone(),
                id,
                scope.locale.clone(),
            )
            .await
            .map_err(|error| error.to_string());
            if catalog_scope_now().as_ref() == Some(&scope) {
                let _report_present = usage_report.try_update(|current| {
                    if let Some(report) = current
                        .as_mut()
                        .filter(|report| report.is_current(request_id, &scope))
                    {
                        report.pages = Some(result);
                    }
                });
            }
        });
    };

    let check_symbol_deletion = move |symbol_id: String, revision: String| {
        if delete_busy.get_untracked() || editor_scope.get_untracked() != template_scope() {
            return;
        }
        delete_request_id.update(|id| *id = id.wrapping_add(1));
        let request_id = delete_request_id.get_untracked();
        let Some(scope) = catalog_scope_now() else {
            return;
        };
        delete_dialog_target.set(Some(SymbolDeleteDialog {
            request_id,
            symbol_id: symbol_id.clone(),
            revision,
            scope: scope.clone(),
            usage: None,
        }));
        spawn_local(async move {
            let usage = async {
                let pages = transport::fetch_site_symbol_usage(
                    scope.token.clone(),
                    scope.tenant.clone(),
                    symbol_id.clone(),
                    scope.locale.clone(),
                )
                .await?;
                let templates = transport::fetch_page_templates(
                    scope.token.clone(),
                    scope.tenant.clone(),
                    scope.locale.clone(),
                )
                .await?;
                Ok(core::compute_symbol_usage(&symbol_id, &templates, pages))
            }
            .await
            .map_err(|err: transport::TransportError| err.to_string());

            if catalog_scope_now().as_ref() == Some(&scope) {
                // A disposed dialog has no result to display.
                let _dialog_present = delete_dialog_target.try_update(|target| {
                    if let Some(dialog) =
                        target.as_mut().filter(|d| d.is_current(request_id, &scope))
                    {
                        dialog.usage = Some(usage);
                    }
                });
            }
        });
    };

    let confirm_symbol_deletion = move |request_id: u64| {
        if delete_busy.get_untracked() || editor_scope.get_untracked() != template_scope() {
            return;
        }
        let Some(scope) = catalog_scope_now() else {
            return;
        };
        let Some(dialog) = delete_dialog_target
            .get_untracked()
            .filter(|dialog| dialog.can_confirm(request_id, &scope))
        else {
            return;
        };
        let epoch = editor_epoch.get_untracked();
        delete_busy.set(true);
        spawn_local(async move {
            let SymbolDeleteDialog {
                scope,
                symbol_id,
                revision,
                ..
            } = dialog;
            let result = transport::delete_site_symbol(
                scope.token.clone(),
                scope.tenant.clone(),
                symbol_id.clone(),
                scope.locale.clone(),
                revision,
            )
            .await;
            if editor_epoch.try_get_untracked() != Some(epoch) {
                return;
            }
            if catalog_scope_now().as_ref() == Some(&scope) {
                if delete_dialog_target
                    .get_untracked()
                    .is_some_and(|current| current.is_current(request_id, &scope))
                {
                    delete_dialog_target.set(None);
                }
                match result {
                    Ok(true) => feedback.set(Some((
                        false,
                        format!("Symbol `{symbol_id}` deleted successfully"),
                    ))),
                    Ok(false) => feedback.set(Some((
                        true,
                        format!("Symbol `{symbol_id}` no longer exists."),
                    ))),
                    Err(err) => {
                        feedback.set(Some((true, format!("Failed to delete symbol: {err}"))))
                    }
                }
                refresh_generation.update(|g| *g = g.wrapping_add(1));
            }
            delete_busy.set(false);
        });
    };

    // The result key contains no token (Resources may serialize their values during SSR).
    let resource_scope = move || (template_scope(), refresh_generation.get());
    let templates_resource = Resource::new(
        move || (token.get(), resource_scope()),
        move |(token, scope)| async move {
            let (_, tenant, locale) = &scope.0;
            let result =
                transport::fetch_page_templates(token, tenant.clone(), locale.clone()).await;
            (scope, result)
        },
    );
    let symbols_resource = Resource::new(
        move || (token.get(), resource_scope()),
        move |(token, scope)| async move {
            let (_, tenant, locale) = &scope.0;
            let result = transport::fetch_site_symbols(token, tenant.clone(), locale.clone()).await;
            (scope, result)
        },
    );

    let layout_catalog: Signal<LayoutSymbolCatalog> = Signal::derive(move || {
        let scope = resource_scope();
        symbols_resource
            .get()
            .filter(|(loaded, _)| *loaded == scope)
            .map(|(_, result)| result.map_err(|error| error.to_string()))
    });
    let template_symbols_ready = move || {
        layout_catalog.get().is_some_and(|result| {
            result.is_ok_and(|symbols| {
                let available: Vec<_> = symbols
                    .iter()
                    .map(|symbol| symbol.symbol_id.as_str())
                    .collect();
                template_slots.get().all_symbols_present(&available)
            })
        })
    };
    let reset_template_form = move || {
        template_key.set(String::new());
        template_slots.set(LayoutSlots::default());
        template_expected_revision.set(None);
    };

    let reset_symbol_form = move || {
        close_visual();
        symbol_id.set(String::new());
        symbol_name.set(String::new());
        symbol_content_json.set(core::default_symbol_content_json("Header"));
        symbol_revision.set(None);
    };

    Effect::new(move |_| {
        let current = template_scope();
        if editor_scope.get_untracked() != current {
            editor_scope.set(current);
            editor_epoch.update(|value| *value = value.wrapping_add(1));
            reset_template_form();
            reset_symbol_form();
            template_busy.set(false);
            symbol_busy.set(false);
            delete_busy.set(false);
            delete_dialog_target.set(None);
            usage_report.set(None);
            feedback.set(None);
        }
    });

    let open_visual = move || {
        if symbol_busy.get_untracked() || editor_scope.get_untracked() != template_scope() {
            return;
        }
        let Some(Ok(catalog)) = layout_catalog.get_untracked() else {
            return;
        };
        let result = core::validate_symbol_id(&symbol_id.get_untracked())
            .map_err(|_| visual_missing_id.get_value())
            .and_then(|id| {
                SymbolWorkspace::open(&id, &symbol_content_json.get_untracked(), &catalog)
            });
        match result {
            Ok(workspace) => {
                close_visual();
                feedback.set(None);
                visual_workspace.set(Some(workspace));
            }
            Err(error) => feedback.set(Some((true, error))),
        }
    };
    let template_ui_locale = StoredValue::new(ui_locale.clone());
    let review_copy = move || {
        if template_busy.get_untracked()
            || template_expected_revision.get_untracked().is_none()
            || template_scope_now().as_ref() != Some(&editor_scope.get_untracked())
        {
            return;
        }
        // Keep the draft slots and locale; the next explicit save is create-only.
        template_expected_revision.set(None);
        template_key.set(String::new());
        feedback.set(None);
    };
    let review_copy_label = StoredValue::new(t(
        ui_locale.as_deref(),
        "pages.layoutEditor.reviewCopy",
        "Save as new layout…",
    ));
    let create_label = StoredValue::new(t(
        ui_locale.as_deref(),
        "pages.nativeLayout.create",
        "Create layout",
    ));
    let save_label = StoredValue::new(t(
        ui_locale.as_deref(),
        "pages.nativeLayout.save",
        "Save layout",
    ));
    let create_help = StoredValue::new(t(
        ui_locale.as_deref(),
        "pages.layoutEditor.createHelp",
        "Choose a new key. Creating a layout does not change existing layouts or page assignments.",
    ));
    let save_template_action = move |event: SubmitEvent| {
        event.prevent_default();
        let scope = template_scope();
        if template_busy.get_untracked()
            || editor_scope.get_untracked() != scope
            || !template_symbols_ready()
        {
            return;
        }
        let epoch = editor_epoch.get_untracked();
        let exp_rev = template_expected_revision.get_untracked();
        let raw_key = template_key.get_untracked();
        let validated_key = if exp_rev.is_some() {
            raw_key
        } else {
            match core::validate_template_key(&raw_key) {
                Ok(key) => key,
                Err(TemplateValidationError::EmptyKey) => {
                    feedback.set(Some((true, "Template key cannot be empty".to_string())));
                    return;
                }
                Err(TemplateValidationError::InvalidCharacters) => {
                    feedback.set(Some((
                    true,
                    "Template key must contain only alphanumeric characters, dashes, and underscores".to_string(),
                )));
                    return;
                }
                Err(TemplateValidationError::ReservedKey) => {
                    feedback.set(Some((
                        true,
                        t(
                            template_ui_locale.get_value().as_deref(),
                            "pages.nativeLayout.invalidKey",
                            "The default layout key is reserved",
                        ),
                    )));
                    return;
                }
                Err(TemplateValidationError::KeyTooLong) => {
                    feedback.set(Some((
                        true,
                        "Template key must not exceed 64 characters".to_string(),
                    )));
                    return;
                }
            }
        };

        let loc = scope.2.clone();
        let LayoutSlots {
            header: header_ids,
            footer: footer_ids,
        } = template_slots.get_untracked();
        let tok = token.get_untracked();
        let ten = tenant.get_untracked();

        let creating = exp_rev.is_none();
        template_busy.set(true);
        feedback.set(None);

        spawn_local(async move {
            let result = transport::save_page_template(
                tok,
                ten,
                validated_key.clone(),
                loc,
                header_ids,
                footer_ids,
                exp_rev,
            )
            .await;
            if template_scope_now().as_ref() != Some(&scope)
                || editor_epoch.try_get_untracked() != Some(epoch)
            {
                return;
            }
            match result {
                Ok(saved) => {
                    feedback.set(Some((
                        false,
                        format!(
                            "Template `{}` saved successfully (revision {})",
                            saved.key, saved.revision
                        ),
                    )));
                    reset_template_form();
                    refresh_generation.update(|g| *g = g.wrapping_add(1));
                }
                Err(error) => {
                    let (key, fallback) = match (error, creating) {
                        (transport::LayoutSaveFailure::RevisionConflict, true) => (
                            "pages.nativeLayout.keyTaken",
                            "A layout with this key already exists in this locale. Choose another key; your sections are still here.",
                        ),
                        (transport::LayoutSaveFailure::RevisionConflict, false) => (
                            "pages.nativeLayout.conflict",
                            "This layout changed in another editor. Reopen the current version or save your draft as a new layout.",
                        ),
                        (transport::LayoutSaveFailure::Unconfirmed, _) => (
                            "pages.nativeLayout.saveUnconfirmed",
                            "The save was not confirmed. Check the current version before trying again.",
                        ),
                    };
                    feedback.set(Some((
                        true,
                        t(template_ui_locale.get_value().as_deref(), key, fallback),
                    )));
                    refresh_generation.update(|g| *g = g.wrapping_add(1));
                }
            }
            template_busy.set(false);
        });
    };

    let symbol_ui_locale = StoredValue::new(ui_locale.clone());
    let save_symbol_action = move || {
        if symbol_busy.get_untracked()
            || visual_error.with_untracked(Option::is_some)
            || editor_scope.get_untracked() != template_scope()
        {
            return;
        }

        let raw_id = symbol_id.get_untracked();
        let validated_id = match core::validate_symbol_id(&raw_id) {
            Ok(id) => id,
            Err(error) => {
                let message = match error {
                    SymbolValidationError::EmptyId => t(
                        symbol_ui_locale.get_value().as_deref(),
                        "pages.symbolEditor.idRequired",
                        "Symbol ID cannot be empty",
                    ),
                    SymbolValidationError::InvalidCharacters => t(
                        symbol_ui_locale.get_value().as_deref(),
                        "pages.symbolEditor.idCharacters",
                        "Symbol ID must use ASCII letters, digits, hyphens, underscores, dots, or colons",
                    ),
                    SymbolValidationError::IdTooLong => t(
                        symbol_ui_locale.get_value().as_deref(),
                        "pages.symbolEditor.idTooLong",
                        "Symbol ID must not exceed 128 characters",
                    ),
                    _ => "Invalid symbol ID".to_string(),
                };
                feedback.set(Some((true, message)));
                return;
            }
        };

        let raw_json = symbol_content_json.get_untracked();
        if let Err(err) = core::validate_symbol_content_json(&raw_json) {
            let msg = match err {
                SymbolValidationError::InvalidJson(msg) => format!("Invalid JSON: {msg}"),
                SymbolValidationError::RootNotObject => {
                    "Symbol content JSON root must be an object".to_string()
                }
                _ => "Invalid symbol content".to_string(),
            };
            feedback.set(Some((true, msg)));
            return;
        }

        let name_val = {
            let n = symbol_name.get_untracked().trim().to_string();
            if n.is_empty() { None } else { Some(n) }
        };
        let Some(scope) = catalog_scope_now() else {
            return;
        };

        let epoch = editor_epoch.get_untracked();
        let revision = symbol_revision.get_untracked();
        symbol_busy.set(true);
        feedback.set(None);

        spawn_local(async move {
            let result = transport::save_site_symbol(
                scope.token.clone(),
                scope.tenant.clone(),
                validated_id,
                scope.locale.clone(),
                name_val,
                raw_json,
                revision,
            )
            .await;
            if editor_epoch.try_get_untracked() != Some(epoch) {
                return;
            }
            symbol_busy.set(false);
            if catalog_scope_now().as_ref() != Some(&scope) {
                return;
            }
            match result {
                Ok(saved) => {
                    feedback.set(Some((
                        false,
                        format!("Symbol `{}` saved successfully", saved.symbol_id),
                    )));
                    reset_symbol_form();
                    refresh_generation.update(|g| *g = g.wrapping_add(1));
                    load_symbol_usage(saved.symbol_id, scope);
                }
                Err(err) => {
                    feedback.set(Some((true, format!("Failed to save symbol: {err}"))));
                    refresh_generation.update(|g| *g = g.wrapping_add(1));
                }
            }
        });
    };

    view! {
        <div class="space-y-6">
            // Feedback notification
            {move || {
                feedback.get().map(|(is_error, msg)| {
                    let border_class = if is_error { "border-destructive/30 bg-destructive/10 text-destructive" } else { "border-emerald-500/30 bg-emerald-500/10 text-emerald-800 dark:text-emerald-300" };
                    view! {
                        <div class=format!("flex items-center justify-between rounded-xl border p-4 text-sm {border_class}") role="alert">
                            <span>{msg}</span>
                            <Button
                                variant=ButtonVariant::Ghost size=Size::Xs
                                on_click=Box::new(move || feedback.set(None))
                            >
                                "Dismiss"
                            </Button>
                        </div>
                    }
                })
            }}

            // Navigation bar & locale selector
            <div class="flex flex-wrap items-center justify-between gap-4 border-b border-border pb-4">
                <div class="flex items-center gap-2">
                    <button
                        type="button"
                        class=move || {
                            let is_active = active_tab.get() == TemplatesTab::Templates;
                            if is_active {
                                "rounded-lg bg-primary px-4 py-2 text-sm font-medium text-primary-foreground shadow-sm"
                            } else {
                                "rounded-lg border border-border px-4 py-2 text-sm font-medium hover:bg-muted text-muted-foreground"
                            }
                        }
                        on:click=move |_| {
                            active_tab.set(TemplatesTab::Templates);
                            feedback.set(None);
                        }
                    >
                        "Layout Templates"
                    </button>
                    <button
                        type="button"
                        class=move || {
                            let is_active = active_tab.get() == TemplatesTab::Symbols;
                            if is_active {
                                "rounded-lg bg-primary px-4 py-2 text-sm font-medium text-primary-foreground shadow-sm"
                            } else {
                                "rounded-lg border border-border px-4 py-2 text-sm font-medium hover:bg-muted text-muted-foreground"
                            }
                        }
                        on:click=move |_| {
                            active_tab.set(TemplatesTab::Symbols);
                            feedback.set(None);
                        }
                    >
                        "Site Symbols"
                    </button>
                </div>

                <div class="flex items-center gap-2">
                    <label class="text-xs font-medium text-muted-foreground">"Locale:"</label>
                    <input
                        type="text"
                        class="w-20 rounded-lg border border-input bg-background px-2 py-1 text-sm text-center"
                        prop:value=move || selected_locale.get()
                        prop:disabled=move || template_busy.get() || symbol_busy.get() || delete_busy.get()
                        on:change=move |event| {
                            let val = event_target_value(&event).trim().to_ascii_lowercase();
                            if !val.is_empty() {
                                selected_locale.set(val);
                                refresh_generation.update(|g| *g = g.wrapping_add(1));
                            }
                        }
                    />
                </div>
            </div>

            // Active Tab Content
            {move || match active_tab.get() {
                TemplatesTab::Templates => view! {
                    <div class="grid gap-6 lg:grid-cols-[1fr_22rem]">
                        // Templates catalog list
                        <section class="space-y-4">
                            <h2 class="text-lg font-semibold text-card-foreground">"Active Layout Templates"</h2>
                            <Suspense fallback=|| view! {
                                <div class="space-y-3">
                                    <div class="h-24 animate-pulse rounded-2xl border border-border bg-muted"></div>
                                    <div class="h-24 animate-pulse rounded-2xl border border-border bg-muted"></div>
                                </div>
                            }>
                                {move || {
                                    let scope = resource_scope();
                                    templates_resource.get().filter(|(loaded_scope, _)| *loaded_scope == scope)
                                        .map(|(loaded_scope, result)| match result {
                                        Ok(templates) if templates.is_empty() => view! {
                                            <div class="rounded-2xl border border-dashed border-border p-8 text-center text-sm text-muted-foreground">
                                                "No custom layout templates found for this locale. The default canvas layout is available."
                                            </div>
                                        }.into_any(),
                                        Ok(templates) => view! {
                                            <div class="space-y-3">
                                                {templates.into_iter().map(|template| {
                                                    let layout_usage_href = core::layout_usage_href(&template.key, &template.locale, None);
                                                    let layout_usage_view = layout_usage_view.get_value();
                                                    let layout_blockers_href = core::layout_blockers_href(&template.key, &template.locale, None);
                                                    let is_default = template.key == "default";
                                                    let edit_key = template.key.clone();
                                                    let edit_slots = LayoutSlots {
                                                        header: template.header_symbol_ids.clone(),
                                                        footer: template.footer_symbol_ids.clone(),
                                                    };
                                                    let edit_scope = loaded_scope.0.clone();
                                                    let edit_rev = template.revision.clone();
                                                    let delete_key = template.key.clone();
                                                    let delete_rev = template.revision.clone();
                                                    let delete_locale = template.locale.clone();
                                                    let delete_scope = edit_scope.clone();
                                                    let delete_generation = loaded_scope.1;

                                                    view! {
                                                        <div class="flex flex-col justify-between gap-4 rounded-2xl border border-border bg-card p-5 shadow-sm sm:flex-row sm:items-center">
                                                            <div class="space-y-2">
                                                                <div class="flex items-center gap-2">
                                                                    <span class="font-mono text-base font-semibold text-card-foreground">
                                                                        {template.key.clone()}
                                                                    </span>
                                                                    {if is_default {
                                                                        view! {
                                                                            <span class="rounded bg-muted px-2 py-0.5 text-xs font-medium text-muted-foreground">
                                                                                "default virtual"
                                                                            </span>
                                                                        }.into_any()
                                                                    } else {
                                                                        view! {
                                                                            <span class="rounded bg-primary/10 px-2 py-0.5 text-xs font-medium text-primary">
                                                                                {format!("rev {}", template.revision.chars().take(8).collect::<String>())}
                                                                            </span>
                                                                        }.into_any()
                                                                    }}
                                                                </div>
                                                                <div class="flex flex-wrap items-center gap-2 text-xs text-muted-foreground">
                                                                    <span>"Headers: "</span>
                                                                    {if template.header_symbol_ids.is_empty() {
                                                                        view! { <span class="italic text-muted-foreground/60">"none"</span> }.into_any()
                                                                    } else {
                                                                        view! {
                                                                            <div class="flex flex-wrap gap-1">
                                                                                {template.header_symbol_ids.into_iter().map(|id| view! {
                                                                                    <span class="rounded bg-secondary px-1.5 py-0.5 font-mono text-[11px] text-secondary-foreground">{id}</span>
                                                                                }).collect_view()}
                                                                            </div>
                                                                        }.into_any()
                                                                    }}
                                                                    <span class="ml-2">"Footers: "</span>
                                                                    {if template.footer_symbol_ids.is_empty() {
                                                                        view! { <span class="italic text-muted-foreground/60">"none"</span> }.into_any()
                                                                    } else {
                                                                        view! {
                                                                            <div class="flex flex-wrap gap-1">
                                                                                {template.footer_symbol_ids.into_iter().map(|id| view! {
                                                                                    <span class="rounded bg-secondary px-1.5 py-0.5 font-mono text-[11px] text-secondary-foreground">{id}</span>
                                                                                }).collect_view()}
                                                                            </div>
                                                                        }.into_any()
                                                                    }}
                                                                </div>
                                                            </div>
                                                            <div class="flex items-center gap-2 self-end sm:self-center">
                                                                {(!is_default).then(|| view! {
                                                                <Button
                                                                    variant=ButtonVariant::Outline size=Size::Xs
                                                                    on_click=Box::new(move || {
                                                                        if template_busy.get_untracked() || template_scope() != edit_scope {
                                                                            return;
                                                                        }
                                                                        template_key.set(edit_key.clone());
                                                                        template_slots.set(edit_slots.clone());
                                                                        template_expected_revision.set(Some(edit_rev.clone()));
                                                                    })
                                                                >
                                                                    "Edit"
                                                                </Button>
                                                                })}
                                                                {(!is_default).then(|| view! {
                                                                    <a class="rounded-lg border border-border px-3 py-1.5 text-xs font-medium hover:bg-muted" href=layout_usage_href rel="external">{layout_usage_view}</a>
                                                                    <a class="rounded-lg border border-border px-3 py-1.5 text-xs font-medium hover:bg-muted" href=layout_blockers_href target="_blank" rel="noopener noreferrer">{layout_blockers_view.get_value()}</a>
                                                                })}
                                                                {if !is_default {
                                                                    view! {
                                                                        <LayoutDeleteControl
                                                                            layout_key=delete_key.clone()
                                                                            locale=delete_locale.clone()
                                                                            ui_locale=template_ui_locale.get_value()
                                                                            busy=Signal::derive(move || template_busy.get())
                                                                            on_confirm=Callback::new(move |()| {
                                                                                let scope = delete_scope.clone();
                                                                                if template_busy.get_untracked()
                                                                                    || template_scope_now().as_ref() != Some(&scope)
                                                                                    || !layout_delete_locale_matches(&scope.2, &delete_locale)
                                                                                    || refresh_generation.try_get_untracked() != Some(delete_generation)
                                                                                {
                                                                                    return;
                                                                                }
                                                                                let epoch = editor_epoch.get_untracked();
                                                                                let key = delete_key.clone();
                                                                                let locale = delete_locale.clone();
                                                                                let revision = delete_rev.clone();
                                                                                let token = token.get_untracked();
                                                                                let tenant = scope.1.clone();
                                                                                template_busy.set(true);
                                                                                feedback.set(None);
                                                                                spawn_local(async move {
                                                                                    let result = transport::delete_page_template(token, tenant, key.clone(), locale.clone(), revision).await;
                                                                                    if template_scope_now().as_ref() != Some(&scope)
                                                                                        || editor_epoch.try_get_untracked() != Some(epoch)
                                                                                    {
                                                                                        return;
                                                                                    }
                                                                                    template_busy.set(false);
                                                                                    let (message_key, fallback) = layout_delete_message(result);
                                                                                    let message = t(template_ui_locale.get_value().as_deref(), message_key, fallback);
                                                                                    feedback.set(Some((result.is_err(), format!("{key} · {locale}: {message}"))));
                                                                                    if result != Err(transport::LayoutDeleteFailure::InUse) {
                                                                                        refresh_generation.update(|g| *g = g.wrapping_add(1));
                                                                                    }
                                                                                });
                                                                            })
                                                                        />
                                                                    }.into_any()
                                                                } else {
                                                                    ().into_any()
                                                                }}
                                                            </div>
                                                        </div>
                                                    }
                                                }).collect_view()}
                                            </div>
                                        }.into_any(),
                                        Err(err) => view! {
                                            <div class="rounded-xl border border-destructive/30 bg-destructive/10 p-4 text-sm text-destructive">
                                                {format!("Error loading templates: {err}")}
                                            </div>
                                        }.into_any(),
                                    })
                                }}
                            </Suspense>
                        </section>

                        // Template Editor Card
                        <aside class="h-fit rounded-2xl border border-border bg-card p-5 shadow-sm">
                            <h3 class="mb-3 font-semibold text-card-foreground">
                                {move || if template_is_editing() { "Edit Template" } else { "Create Template" }}
                            </h3>
                            <form on:submit=save_template_action class="space-y-4">
                                <div>
                                    <label for="interactive-layout-key" class="block text-xs font-medium text-card-foreground">
                                        "Template Key"
                                    </label>
                                    <Input
                                        id="interactive-layout-key" class="mt-1 font-mono"
                                        placeholder="e.g. landing, sidebar"
                                        value=template_key.read_only()
                                        set_value=template_key.write_only()
                                        disabled=Signal::derive(move || template_is_editing() || template_busy.get())
                                        described_by="interactive-layout-create-help"
                                        required=true
                                    />
                                    <p id="interactive-layout-create-help" class="mt-1 text-[11px] text-muted-foreground">
                                        {create_help.get_value()}
                                    </p>
                                </div>
                                <LayoutSlotsEditor slots=template_slots catalog=layout_catalog busy=template_busy />
                                {move || template_symbols_ready().then(|| {
                                    let href = core::layout_draft_preview_href(
                                        &selected_locale.get(), &template_slots.get(),
                                    );
                                    view! {
                                        <a class="text-sm text-primary underline" href=href target="_blank" rel="noopener noreferrer">
                                            {draft_preview_label.get_value()}
                                        </a>
                                    }
                                })}
                                <div class="flex flex-wrap items-center gap-2 pt-2">
                                    <Button
                                        r#type="submit" class="flex-1"
                                        disabled=move || template_busy.get() || !template_symbols_ready()
                                    >
                                        {move || if template_busy.get() {
                                            "Saving…".to_owned()
                                        } else if template_is_editing() {
                                            save_label.get_value()
                                        } else {
                                            create_label.get_value()
                                        }}
                                    </Button>
                                    {move || template_is_editing().then(|| view! {
                                        <Button
                                            r#type="button" variant=ButtonVariant::Outline size=Size::Sm
                                            disabled=move || template_busy.get()
                                            on_click=Box::new(review_copy)
                                        >
                                            {review_copy_label.get_value()}
                                        </Button>
                                    })}
                                    <Button
                                        r#type="button" variant=ButtonVariant::Outline size=Size::Sm
                                        disabled=move || template_busy.get()
                                        on_click=Box::new(reset_template_form)
                                    >
                                        "Cancel"
                                    </Button>
                                </div>
                            </form>
                        </aside>
                    </div>
                }.into_any(),

                TemplatesTab::Symbols => {
                    let usage_title = usage_title.clone();
                    let usage_view = usage_view.clone();
                    let usage_loading = usage_loading.clone();
                    let usage_failed = usage_failed.clone();
                    let usage_empty = usage_empty.clone();
                    let usage_help = usage_help.clone();
                    let usage_retry = usage_retry.clone();
                    let usage_close = usage_close.clone();
                    view! {
                    <div class="grid gap-6 lg:grid-cols-[1fr_24rem]">
                        // Site Symbols catalog list
                        <section class="space-y-4">
                            <h2 class="text-lg font-semibold text-card-foreground">"Active Site Symbols"</h2>
                            {move || {
                                let scope = catalog_scope();
                                usage_report.get().filter(|report| report.scope == scope).map(|report| {
                                    let title = usage_title.clone();
                                    let close = usage_close.clone();
                                    let loading = usage_loading.clone();
                                    let failed = usage_failed.clone();
                                    let empty = usage_empty.clone();
                                    let help = usage_help.clone();
                                    let retry = usage_retry.clone();
                                    let caption = format!("{title}: {} ({})", report.symbol_id, report.scope.locale);
                                    let locale = report.scope.locale;
                                    let aria_label = caption.clone();
                                    let retry_id = report.symbol_id;
                                    view! {
                                        <section class="space-y-3 rounded-xl border border-border bg-card p-4" aria-label=aria_label>
                                            <div class="flex items-start justify-between gap-2">
                                                <h3 class="font-semibold">{caption}</h3>
                                                <button
                                                    type="button"
                                                    class="text-sm underline"
                                                    on:click=move |_| usage_report.set(None)
                                                >{close}</button>
                                            </div>
                                            {match report.pages {
                                                None => view! { <p role="status">{loading}</p> }.into_any(),
                                                Some(Err(error)) => view! {
                                                    <p role="alert">{format!("{failed}: {error}")}</p>
                                                    <button
                                                        type="button"
                                                        class="text-sm underline"
                                                        on:click=move |_| {
                                                            if let Some(scope) = catalog_scope_now() {
                                                                load_symbol_usage(retry_id.clone(), scope);
                                                            }
                                                        }
                                                    >{retry}</button>
                                                }.into_any(),
                                                Some(Ok(pages)) if pages.is_empty() => view! {
                                                    <p role="status">{empty}</p>
                                                }.into_any(),
                                                Some(Ok(pages)) => view! {
                                                    <p>{help}</p>
                                                    <ul class="max-h-64 list-disc space-y-1 overflow-auto pl-5">
                                                        {pages.into_iter().map(|page| {
                                                            view! { <SymbolUsagePageLink page locale=locale.clone() /> }
                                                        }).collect_view()}
                                                    </ul>
                                                }.into_any(),
                                            }}
                                        </section>
                                    }
                                })
                            }}
                            <Suspense fallback=|| view! {
                                <div class="space-y-3">
                                    <div class="h-24 animate-pulse rounded-2xl border border-border bg-muted"></div>
                                    <div class="h-24 animate-pulse rounded-2xl border border-border bg-muted"></div>
                                </div>
                            }>
                                {move || {
                                    let scope = resource_scope();
                                    symbols_resource.get().filter(|(loaded_scope, _)| *loaded_scope == scope)
                                        .map(|(_, result)| match result {
                                        Ok(symbols) if symbols.is_empty() => view! {
                                            <div class="rounded-2xl border border-dashed border-border p-8 text-center text-sm text-muted-foreground">
                                                "No site symbols found for this locale. Define headers, footers, or promo banners to attach to layout templates."
                                            </div>
                                        }.into_any(),
                                        Ok(symbols) => {
                                            let templates = templates_resource.get()
                                                .filter(|(loaded_scope, _)| *loaded_scope == scope)
                                                .and_then(|(_, result)| result.ok());
                                            let templates_available = templates.is_some();
                                            let current_templates = templates.unwrap_or_default();
                                            view! {
                                                <div class="space-y-3">
                                                    {symbols.into_iter().map(|symbol| {
                                                        let edit_id = symbol.symbol_id.clone();
                                                        let edit_name = symbol.name.clone().unwrap_or_default();
                                                        let edit_json = symbol.content_json.clone();
                                                        let edit_revision = symbol.revision.clone();
                                                        let delete_revision = symbol.revision.clone();
                                                        let edit_scope = scope.clone();
                                                        let delete_scope = scope.clone();
                                                        let delete_id = symbol.symbol_id.clone();
                                                        let usage_id = symbol.symbol_id.clone();
                                                        let usage_view = usage_view.clone();
                                                        let sym_id_check = symbol.symbol_id.clone();

                                                        let used_in_templates: Vec<String> = current_templates
                                                            .iter()
                                                            .filter(|tpl| {
                                                                tpl.header_symbol_ids.iter().any(|id| id == &sym_id_check)
                                                                    || tpl.footer_symbol_ids.iter().any(|id| id == &sym_id_check)
                                                            })
                                                            .map(|tpl| tpl.key.clone())
                                                            .collect();
                                                        let has_template_refs = !used_in_templates.is_empty();
                                                        let tpl_count = used_in_templates.len();
                                                        let tpl_preview = used_in_templates.join(", ");

                                                        view! {
                                                            <div class="flex flex-col justify-between gap-4 rounded-2xl border border-border bg-card p-5 shadow-sm sm:flex-row sm:items-center">
                                                                <div class="space-y-1.5">
                                                                    <div class="flex items-center gap-2">
                                                                        <span class="font-mono text-base font-semibold text-card-foreground">
                                                                            {symbol.symbol_id.clone()}
                                                                        </span>
                                                                        {symbol.name.map(|n| view! {
                                                                            <span class="text-sm text-muted-foreground">
                                                                                {format!("({n})")}
                                                                            </span>
                                                                        })}
                                                                    </div>
                                                                    <div class="flex flex-wrap items-center gap-2">
                                                                        {if has_template_refs {
                                                                            view! {
                                                                                <span class="inline-flex items-center gap-1 rounded-full border border-amber-500/30 bg-amber-500/10 px-2.5 py-0.5 text-[11px] font-medium text-amber-800 dark:text-amber-300">
                                                                                    <span class="inline-block h-1.5 w-1.5 rounded-full bg-amber-500"></span>
                                                                                    {format!("In {tpl_count} template(s): {tpl_preview}")}
                                                                                </span>
                                                                            }.into_any()
                                                                        } else {
                                                                            view! {
                                                                                <span class="inline-flex items-center gap-1 rounded-full border border-border bg-muted/60 px-2.5 py-0.5 text-[11px] font-medium text-muted-foreground">
                                                                                    <span class="inline-block h-1.5 w-1.5 rounded-full bg-muted-foreground/50"></span>
                                                                                    {if templates_available { "No template references" } else { "Template references not checked" }}
                                                                                </span>
                                                                            }.into_any()
                                                                        }}
                                                                        <span class="text-xs text-muted-foreground">
                                                                            {format!("AST: {} bytes", symbol.content_json.len())}
                                                                        </span>
                                                                    </div>
                                                                </div>
                                                                <div class="flex items-center gap-2 self-end sm:self-center">
                                                                    <button
                                                                        type="button"
                                                                        class="rounded-lg border border-border px-3 py-1.5 text-xs font-medium hover:bg-muted"
                                                                        disabled=move || symbol_busy.get()
                                                                        on:click=move |_| {
                                                                            if edit_scope != resource_scope() || symbol_busy.get_untracked() {
                                                                                return;
                                                                            }
                                                                            close_visual();
                                                                            symbol_id.set(edit_id.clone());
                                                                            symbol_name.set(edit_name.clone());
                                                                            symbol_content_json.set(edit_json.clone());
                                                                            symbol_revision.set(Some(edit_revision.clone()));
                                                                        }
                                                                    >
                                                                        "Edit"
                                                                    </button>
                                                                    <button
                                                                        type="button"
                                                                        disabled=move || symbol_busy.get()
                                                                        class="rounded-lg border border-border px-3 py-1.5 text-xs font-medium hover:bg-muted"
                                                                        on:click=move |_| {
                                                                            if let Some(scope) = catalog_scope_now() {
                                                                                load_symbol_usage(usage_id.clone(), scope);
                                                                            }
                                                                        }
                                                                    >
                                                                        {usage_view}
                                                                    </button>
                                                                    <button
                                                                        type="button"
                                                                        class="rounded-lg border border-destructive/40 px-3 py-1.5 text-xs font-medium text-destructive hover:bg-destructive/10"
                                                                        disabled=move || delete_busy.get()
                                                                        on:click=move |_| {
                                                                            if delete_scope == resource_scope() {
                                                                                check_symbol_deletion(delete_id.clone(), delete_revision.clone());
                                                                            }
                                                                        }
                                                                    >
                                                                        "Delete"
                                                                    </button>
                                                                </div>
                                                            </div>
                                                        }
                                                    }).collect_view()}
                                                </div>
                                            }.into_any()
                                        }
                                        Err(err) => view! {
                                            <div class="rounded-xl border border-destructive/30 bg-destructive/10 p-4 text-sm text-destructive">
                                                {format!("Error loading site symbols: {err}")}
                                            </div>
                                        }.into_any(),
                                    })
                                }}
                            </Suspense>
                        </section>

                        // Site Symbol Editor Card
                        <aside class="h-fit rounded-2xl border border-border bg-card p-5 shadow-sm">
                            <h3 class="mb-3 font-semibold text-card-foreground">
                                {move || if symbol_revision.with(|revision| revision.is_some()) { "Edit Site Symbol" } else { "Create Site Symbol" }}
                            </h3>
                            <form on:submit=move |event: SubmitEvent| {
                                event.prevent_default();
                                save_symbol_action();
                            } class="space-y-4">
                                <div>
                                    <label class="block text-xs font-medium text-card-foreground">
                                        "Symbol ID"
                                    </label>
                                    <input
                                        type="text"
                                        class="mt-1 w-full rounded-lg border border-input bg-background px-3 py-2 text-sm font-mono"
                                        placeholder="e.g. site-header, footer-main"
                                        prop:value=move || symbol_id.get()
                                        prop:disabled=move || symbol_revision.with(|revision| revision.is_some()) || visual_workspace.with(Option::is_some) || symbol_busy.get()
                                        on:input=move |event| symbol_id.set(event_target_value(&event))
                                        required
                                    />
                                    <p class="mt-1 text-[11px] text-muted-foreground">
                                        "Unique cross-page identifier for this symbol."
                                    </p>
                                </div>
                                <div>
                                    <label class="block text-xs font-medium text-card-foreground">
                                        "Display Name (Optional)"
                                    </label>
                                    <input
                                        type="text"
                                        class="mt-1 w-full rounded-lg border border-input bg-background px-3 py-2 text-sm"
                                        placeholder="Main Site Header"
                                        prop:value=move || symbol_name.get()
                                        prop:disabled=move || symbol_busy.get()
                                        on:input=move |event| symbol_name.set(event_target_value(&event))
                                    />
                                </div>
                                <div hidden=move || !visual_available.get()>
                                    <Button
                                        variant=ButtonVariant::Secondary size=Size::Sm
                                        disabled=move || symbol_busy.get() || visual_workspace.with(Option::is_some) || !layout_catalog.get().is_some_and(|result| result.is_ok())
                                        on_click=Box::new(open_visual)
                                    >{visual_title.get_value()}</Button>
                                </div>
                                <div hidden=move || visual_workspace.with(Option::is_some)>
                                    <label class="block text-xs font-medium text-card-foreground">
                                        "AST Content JSON"
                                    </label>
                                    <textarea
                                        class="mt-1 h-44 w-full rounded-lg border border-input bg-background px-3 py-2 font-mono text-xs"
                                        prop:value=move || symbol_content_json.get()
                                        prop:disabled=move || symbol_busy.get() || visual_workspace.with(Option::is_some)
                                        on:input=move |event| symbol_content_json.set(event_target_value(&event))
                                        required
                                    />
                                    <p class="mt-1 text-[11px] text-muted-foreground">
                                        "Serialized Fly component tree or section definition."
                                    </p>
                                </div>
                                <div class="flex items-center gap-2 pt-2">
                                    <button
                                        type="submit"
                                        class="flex-1 rounded-lg bg-primary py-2 text-center text-sm font-medium text-primary-foreground hover:opacity-90 disabled:opacity-50"
                                        prop:disabled=move || symbol_busy.get() || visual_error.with(Option::is_some)
                                    >
                                        {move || if symbol_busy.get() { "Saving..." } else { "Save Symbol" }}
                                    </button>
                                    {move || if symbol_revision.with(|revision| revision.is_some()) {
                                        view! {
                                            <button
                                                type="button"
                                                class="rounded-lg border border-border px-3 py-2 text-sm font-medium hover:bg-muted"
                                                disabled=move || symbol_busy.get()
                                                on:click=move |_| {
                                                    if !symbol_busy.get_untracked() {
                                                        reset_symbol_form();
                                                    }
                                                }
                                            >
                                                "Cancel"
                                            </button>
                                        }.into_any()
                                    } else {
                                        ().into_any()
                                    }}
                                </div>
                            </form>
                        </aside>
                    </div>
                    }.into_any()
                },
            }}

            {move || visual_workspace.get().map(|workspace| {
                let generation = visual_generation.get_untracked();
                let scope = template_scope_now();
                let document = workspace.document();
                let on_change = Callback::new(move |document: fly::ProjectDocument| {
                    if visual_generation.try_get_untracked() != Some(generation)
                        || scope != template_scope_now()
                        || symbol_busy.get_untracked()
                    {
                        return;
                    }
                    match workspace.encode(&document) {
                        Ok(json) => {
                            symbol_content_json.set(json);
                            visual_error.set(None);
                        }
                        Err(error) => visual_error.set(Some(error)),
                    }
                });
                let on_error = Callback::new(move |error: String| {
                    if visual_generation.try_get_untracked() == Some(generation) {
                        feedback.set(Some((true, error)));
                    }
                });
                view! {
                    <section class="space-y-3 rounded-xl border border-border p-4" hidden=move || active_tab.get() != TemplatesTab::Symbols>
                        <div class="flex flex-wrap items-center justify-between gap-2">
                            <h3 class="font-semibold">{visual_title.get_value()}</h3>
                            <div class="flex flex-wrap gap-2">
                                <Button variant=ButtonVariant::Secondary size=Size::Sm
                                    disabled=move || symbol_busy.get()
                                    on_click=Box::new(close_visual)>{visual_close.get_value()}</Button>
                                <Button variant=ButtonVariant::Default size=Size::Sm
                                    loading=move || symbol_busy.get()
                                    disabled=move || visual_error.with(Option::is_some)
                                    on_click=Box::new(save_symbol_action)>{visual_save.get_value()}</Button>
                            </div>
                        </div>
                        <p class="text-sm text-muted-foreground">{visual_help.get_value()}</p>
                        {move || visual_error.get().or_else(|| {
                            feedback.get().and_then(|(is_error, message)| is_error.then_some(message))
                        }).map(|error| view! { <p class="text-sm text-destructive" role="alert">{error}</p> })}
                        <fieldset disabled=move || symbol_busy.get()>
                            <fly_leptos::FlyEditorWorkspace
                                document
                                instance_id="pages-section-symbol".to_owned()
                                on_change
                                on_error
                                messages=visual_messages.get_value()
                                capabilities=fly_ui::CapabilityState {
                                    drag_drop: false,
                                    clipboard: false,
                                    publish: false,
                                    ..fly_ui::CapabilityState::full()
                                }
                                csp_nonce=visual_nonce.get_value()
                            />
                        </fieldset>
                    </section>
                }
            })}

            // Safe Deletion Modal Dialog
            {move || {
                let scope = catalog_scope();
                delete_dialog_target.get().filter(|dialog| dialog.scope == scope).map(|dialog| {
                    let SymbolDeleteDialog { request_id, symbol_id: sym_id, revision, usage, .. } = dialog;
                    let retry_id = sym_id.clone();
                    let is_deleting = delete_busy.get();

                    view! {
                        <div class="fixed inset-0 z-50 flex items-center justify-center bg-black/60 backdrop-blur-xs p-4" role="dialog" aria-modal="true">
                            <div class="w-full max-w-lg rounded-2xl border border-border bg-card p-6 shadow-xl space-y-4">
                                <div class="flex items-start justify-between gap-3">
                                    <div>
                                        <h3 class="text-lg font-semibold text-card-foreground">
                                            "Safe Symbol Deletion"
                                        </h3>
                                        <p class="text-xs font-mono text-muted-foreground mt-0.5">
                                            {format!("Symbol ID: {sym_id}")}
                                        </p>
                                    </div>
                                    <button
                                        type="button"
                                        class="rounded-lg p-1 text-muted-foreground hover:bg-muted hover:text-foreground"
                                        on:click=move |_| delete_dialog_target.set(None)
                                    >
                                        <span class="sr-only">"Close"</span>
                                        "✕"
                                    </button>
                                </div>

                                {if usage.is_none() {
                                    view! {
                                        <div class="flex items-center gap-3 py-6 text-sm text-muted-foreground">
                                            <div class="h-5 w-5 animate-spin rounded-full border-2 border-primary border-t-transparent shrink-0"></div>
                                            <span>"Analyzing site-wide symbol references across templates and pages..."</span>
                                        </div>
                                    }.into_any()
                                } else if let Some(Ok(usage)) = usage {
                                    if !usage.can_delete_safely() {
                                        let dep_count = usage.total_dependents();
                                        view! {
                                            <div class="space-y-4">
                                                <div class="rounded-xl border border-amber-500/30 bg-amber-500/10 p-4 text-sm text-amber-900 dark:text-amber-200 space-y-2" role="alert">
                                                    <div class="font-semibold flex items-center gap-1.5">
                                                        <span>{format!("⚠️ Symbol is in active use ({dep_count} reference(s))")}</span>
                                                    </div>
                                                    <p class="text-xs leading-relaxed">
                                                        {usage.deletion_warning().unwrap_or_default()}
                                                    </p>
                                                </div>

                                                <div class="rounded-xl border border-border bg-muted/40 p-3 space-y-2 text-xs">
                                                    <div class="font-medium text-foreground">"Dependency Breakdown:"</div>
                                                    {(!usage.dependent_templates.is_empty()).then(|| view! {
                                                        <div>
                                                            <span class="text-muted-foreground">"Layout Templates (" {usage.dependent_templates.len()} "): "</span>
                                                            <span class="font-mono font-medium">{usage.dependent_templates.join(", ")}</span>
                                                        </div>
                                                    })}
                                                    {(!usage.dependent_page_ids.is_empty()).then(|| view! {
                                                        <div>
                                                            <span class="text-muted-foreground">"Page Documents: "</span>
                                                            <span class="font-mono font-medium">{format!("{} page(s)", usage.dependent_page_ids.len())}</span>
                                                        </div>
                                                    })}
                                                </div>

                                                <p class="text-xs text-muted-foreground">
                                                    "To safely delete this symbol, detach it from the layout templates above and re-publish referencing pages."
                                                </p>

                                                <div class="flex items-center justify-end gap-2 pt-2 border-t border-border">
                                                    <button
                                                        type="button"
                                                        class="rounded-lg border border-border px-4 py-2 text-sm font-medium hover:bg-muted"
                                                        on:click=move |_| delete_dialog_target.set(None)
                                                    >
                                                        "Cancel"
                                                    </button>
                                                </div>
                                            </div>
                                        }.into_any()
                                    } else {
                                        view! {
                                            <div class="space-y-4">
                                                <div class="rounded-xl border border-emerald-500/30 bg-emerald-500/10 p-4 text-sm text-emerald-800 dark:text-emerald-300">
                                                    <p class="text-xs leading-relaxed">
                                                        "No dependencies found in this check. The server checks again before deleting."
                                                    </p>
                                                </div>

                                                <p class="text-sm text-foreground">
                                                    "Are you sure you want to permanently delete site symbol " <code class="font-mono font-semibold">{sym_id.clone()}</code> "?"
                                                </p>

                                                <div class="flex items-center justify-end gap-2 pt-2 border-t border-border">
                                                    <button
                                                        type="button"
                                                        class="rounded-lg border border-border px-4 py-2 text-sm font-medium hover:bg-muted"
                                                        on:click=move |_| delete_dialog_target.set(None)
                                                    >
                                                        "Cancel"
                                                    </button>
                                                    <button
                                                        type="button"
                                                        class="rounded-lg bg-destructive px-4 py-2 text-sm font-medium text-destructive-foreground hover:opacity-90 disabled:opacity-50"
                                                        disabled=is_deleting
                                                        on:click=move |_| confirm_symbol_deletion(request_id)
                                                    >
                                                        {if is_deleting { "Deleting..." } else { "Confirm Delete" }}
                                                    </button>
                                                </div>
                                            </div>
                                        }.into_any()
                                    }
                                } else if let Some(Err(error)) = usage {
                                    view! {
                                        <div class="space-y-3">
                                            <p role="alert" class="text-sm text-destructive">
                                                {format!("Could not verify symbol references: {error}")}
                                            </p>
                                            <button
                                                type="button"
                                                class="rounded-lg border border-border px-4 py-2 text-sm hover:bg-muted"
                                                on:click=move |_| check_symbol_deletion(retry_id.clone(), revision.clone())
                                            >
                                                "Retry"
                                            </button>
                                        </div>
                                    }.into_any()
                                } else {
                                    ().into_any()
                                }}
                            </div>
                        </div>
                    }
                })
            }}
        </div>
    }
}

fn layout_delete_locale_matches(requested: &str, observed: &str) -> bool {
    // The catalog returns the canonical tag; the selected input may use
    // different case or separators. Never accept a language fallback.
    rustok_ui_i18n::normalize_locale_tag(requested).as_deref() == Some(observed)
}

fn layout_delete_message(
    result: Result<(), transport::LayoutDeleteFailure>,
) -> (&'static str, &'static str) {
    use transport::LayoutDeleteFailure;
    match result {
        Ok(()) => ("pages.layoutDelete.deleted", "Layout deleted."),
        Err(LayoutDeleteFailure::InUse) => (
            "pages.nativeLayout.inUse",
            "A page still uses this layout key. Drafts and other locales can also prevent deletion.",
        ),
        Err(LayoutDeleteFailure::RevisionConflict) => (
            "pages.layoutDelete.changed",
            "This layout changed or no longer exists. Review the refreshed catalog before trying again.",
        ),
        Err(LayoutDeleteFailure::Unconfirmed) => (
            "pages.nativeLayout.deleteUnconfirmed",
            "Deletion was not confirmed. Check the current catalog before trying again.",
        ),
    }
}

#[component]
fn LayoutDeleteControl(
    layout_key: String,
    locale: String,
    ui_locale: Option<String>,
    busy: Signal<bool>,
    on_confirm: Callback<()>,
) -> impl IntoView {
    let label = |key, fallback| StoredValue::new(t(ui_locale.as_deref(), key, fallback));
    let review = label("pages.nativeLayout.reviewDelete", "Delete layout…");
    let confirm = label(
        "pages.nativeLayout.confirmDelete",
        "Permanently delete layout",
    );
    let cancel = label("pages.layoutDelete.cancel", "Cancel");
    let help = label(
        "pages.layoutDelete.help",
        "Only this saved layout will be deleted. Your editor draft will stay open, but cannot be saved back to a deleted layout. Published pages will not change.",
    );
    let id = format!("pages-layout-delete-{locale}-{layout_key}");
    let description_id = StoredValue::new(format!("{id}-description"));
    let target = StoredValue::new(format!("{layout_key} · {locale}"));
    let open = RwSignal::new(false);
    view! {
        <Dialog
            id=id
            open=Signal::derive(move || open.get())
            on_open_change=Callback::new(move |next: bool| {
                if !next || !busy.get_untracked() {
                    open.set(next);
                }
            })
        >
            <DialogTrigger class="rounded-lg border border-border px-3 py-1.5 text-xs font-medium text-destructive hover:bg-muted">
                {review.get_value()}
            </DialogTrigger>
            <DialogContent aria_describedby=description_id.get_value()>
                <DialogHeader>
                    <DialogTitle>{confirm.get_value()}</DialogTitle>
                    <DialogDescription>
                        <code>{target.get_value()}</code>
                        <span class="block">{help.get_value()}</span>
                    </DialogDescription>
                </DialogHeader>
                <DialogFooter>
                    <Button variant=ButtonVariant::Outline on_click=Box::new(move || open.set(false))>
                        {cancel.get_value()}
                    </Button>
                    <Button variant=ButtonVariant::Destructive disabled=busy on_click=Box::new(move || {
                        if open.get_untracked() && !busy.get_untracked() {
                            open.set(false);
                            on_confirm.run(());
                        }
                    })>
                        {confirm.get_value()}
                    </Button>
                </DialogFooter>
            </DialogContent>
        </Dialog>
    }
}

#[component]
fn SymbolUsagePageLink(page: SiteSymbolUsagePage, locale: String) -> impl IntoView {
    #[cfg(feature = "ssr")]
    let href = core::saved_translation_preview_href(&page.id, &locale);
    #[cfg(not(feature = "ssr"))]
    let href = None::<String>;
    let editor_href = core::page_document_href(&page.id, &locale);
    let label = page.title.unwrap_or(page.id);
    let ui_locale = use_context::<UiRouteContext>().unwrap_or_default().locale;
    let open = t(
        ui_locale.as_deref(),
        "pages.symbolUsage.openTranslation",
        "Open in Pages",
    );

    view! {
        <li class="space-x-2">
            {match href {
                Some(href) => view! { <a class="text-primary underline" href=href target="_blank" rel="noopener noreferrer">{label}</a> }.into_any(),
                None => label.into_any(),
            }}
            <a class="text-xs text-primary underline" href=editor_href rel="external">{open}</a>
        </li>
    }
}

/// Module-owned read-only report parameters, distinct from workspace page selection.
#[cfg(feature = "ssr")]
const SYMBOL_USAGE_QUERY_KEY: &str = "pages_symbol_usage_id";
#[cfg(feature = "ssr")]
const SYMBOL_USAGE_LOCALE_QUERY_KEY: &str = "pages_symbol_usage_locale";

/// Standalone admin intentionally ships without hydration. A native GET form
/// runs the same authorized lookup without requiring an event handler.
#[cfg(feature = "ssr")]
#[component]
pub(crate) fn SiteSymbolUsageLookup(default_locale: String) -> impl IntoView {
    use leptos_ui_routing::use_route_query_value;

    let token = use_token();
    let tenant = use_tenant();
    let symbol = use_route_query_value(SYMBOL_USAGE_QUERY_KEY);
    let usage_locale = use_route_query_value(SYMBOL_USAGE_LOCALE_QUERY_KEY);
    let ui_locale = use_context::<UiRouteContext>().unwrap_or_default().locale;
    let title = t(
        ui_locale.as_deref(),
        "pages.symbolUsage.title",
        "Pages to review",
    );
    let label = t(
        ui_locale.as_deref(),
        "pages.symbolUsage.symbol",
        "Symbol ID",
    );
    let locale_label = t(
        ui_locale.as_deref(),
        "pages.symbolUsage.locale",
        "Document locale",
    );
    let submit = t(
        ui_locale.as_deref(),
        "pages.symbolUsage.view",
        "View affected pages",
    );
    let loading = t(
        ui_locale.as_deref(),
        "pages.symbolUsage.loading",
        "Checking page references…",
    );
    let failed = t(
        ui_locale.as_deref(),
        "pages.symbolUsage.failed",
        "Could not check affected pages",
    );
    let empty = t(
        ui_locale.as_deref(),
        "pages.symbolUsage.empty",
        "No saved page documents or assigned layouts use this symbol in this locale.",
    );
    let help = t(
        ui_locale.as_deref(),
        "pages.symbolUsage.help",
        "Open a saved working copy in this locale to review it. Nothing is saved or published from the preview.",
    );
    let fallback_locale = default_locale.clone();
    let report = Resource::new(
        move || {
            symbol.get().map(|id| {
                (
                    token.get(),
                    tenant.get(),
                    id,
                    usage_locale
                        .get()
                        .unwrap_or_else(|| fallback_locale.clone()),
                )
            })
        },
        |request| async move {
            let Some((token, tenant, id, locale)) = request else {
                return Ok(None);
            };
            transport::fetch_site_symbol_usage_pages(token, tenant, id, locale.clone())
                .await
                .map(|pages| Some((locale, pages)))
                .map_err(|error| error.to_string())
        },
    );

    view! {
        <details class="space-y-3 rounded-xl border border-border bg-card p-4" open=move || symbol.get().is_some()>
            <summary class="cursor-pointer font-semibold">{title}</summary>
            <form method="get" class="flex flex-wrap items-end gap-3">
                <label class="flex flex-col gap-1">
                    {label}
                    <input name=SYMBOL_USAGE_QUERY_KEY value=move || symbol.get().unwrap_or_default() required maxlength=128 class="rounded border border-border bg-background px-2 py-1" />
                </label>
                <label class="flex flex-col gap-1">
                    {locale_label}
                    <input name=SYMBOL_USAGE_LOCALE_QUERY_KEY value=move || usage_locale.get().unwrap_or_else(|| default_locale.clone()) required maxlength=32 class="rounded border border-border bg-background px-2 py-1" />
                </label>
                <button type="submit" class="rounded border border-border px-3 py-1">{submit}</button>
            </form>
            <Suspense fallback=move || { let loading = loading.clone(); view! { <p role="status">{loading}</p> } }>
                {move || {
                    let failed = failed.clone();
                    let empty = empty.clone();
                    let help = help.clone();
                    report.get().map(|result| match result {
                        Err(error) => view! { <p role="alert">{format!("{failed}: {error}")}</p> }.into_any(),
                        Ok(Some((_, pages))) if pages.is_empty() => view! { <p role="status">{empty}</p> }.into_any(),
                        Ok(Some((locale, pages))) => view! {
                            <p>{help}</p>
                            <ul class="max-h-64 list-disc space-y-1 overflow-auto pl-5">
                                {pages.into_iter().map(|page| {
                                    view! { <SymbolUsagePageLink page locale=locale.clone() /> }
                                }).collect_view()}
                            </ul>
                        }.into_any(),
                        Ok(None) => ().into_any(),
                    })
                }}
            </Suspense>
        </details>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_delete_requires_the_same_document_locale_without_fallback() {
        assert!(layout_delete_locale_matches("fr-ca", "fr-CA"));
        assert!(layout_delete_locale_matches("pt_BR", "pt-BR"));
        assert!(!layout_delete_locale_matches("fr-CA", "fr"));
        assert!(!layout_delete_locale_matches("pt-PT", "pt-BR"));
        assert!(!layout_delete_locale_matches("not a locale", "fr"));
    }

    #[cfg(feature = "ssr")]
    #[test]
    fn layout_delete_starts_as_a_dialog_trigger_not_a_destructive_submit() {
        let html = Owner::new().with(|| {
            view! {
                <LayoutDeleteControl
                    layout_key="Article:Main".to_owned()
                    locale="fr-CA".to_owned()
                    ui_locale=Some("en".to_owned())
                    busy=Signal::derive(|| false)
                    on_confirm=Callback::new(|()| panic!("cannot confirm on render"))
                />
            }
            .to_html()
        });
        assert!(html.contains("aria-haspopup=\"dialog\""));
        assert!(html.contains("aria-expanded=\"false\""));
        assert!(html.contains("aria-controls=\"pages-layout-delete-fr-CA-Article:Main-content\""));
        assert!(!html.contains("Permanently delete layout"));
    }

    #[test]
    fn usage_report_result_cannot_replace_a_newer_request_or_other_locale() {
        let scope = SymbolCatalogScope {
            token: Some("session".into()),
            tenant: Some("store".into()),
            locale: "ru".into(),
        };
        let report = SymbolUsageReport {
            request_id: 2,
            symbol_id: "header".into(),
            scope: scope.clone(),
            pages: None,
        };
        assert!(report.is_current(2, &scope));
        assert!(!report.is_current(1, &scope));
        assert!(!report.is_current(
            2,
            &SymbolCatalogScope {
                locale: "en".into(),
                ..scope
            }
        ));
    }

    #[test]
    fn confirm_requires_a_successful_unused_lookup_in_the_same_request_and_scope() {
        let scope = SymbolCatalogScope {
            token: Some("session".into()),
            tenant: Some("tenant".into()),
            locale: "ru".into(),
        };
        let mut dialog = SymbolDeleteDialog {
            request_id: 7,
            symbol_id: "site-header".into(),
            revision: "observed".into(),
            scope: scope.clone(),
            usage: None,
        };
        assert!(!dialog.can_confirm(7, &scope));
        dialog.usage = Some(Err("network error".into()));
        assert!(!dialog.can_confirm(7, &scope));

        let mut usage = core::compute_symbol_usage("site-header", &[], vec!["page".into()]);
        dialog.usage = Some(Ok(usage.clone()));
        assert!(!dialog.can_confirm(7, &scope));
        usage.dependent_page_ids.clear();
        dialog.usage = Some(Ok(usage));
        assert!(dialog.can_confirm(7, &scope));
        assert!(!dialog.can_confirm(8, &scope));
        assert!(!dialog.can_confirm(
            7,
            &SymbolCatalogScope {
                locale: "en".into(),
                ..scope
            }
        ));
    }
}
