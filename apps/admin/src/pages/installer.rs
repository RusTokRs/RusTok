use leptos::prelude::*;
use leptos::task::spawn_local;
#[cfg(target_arch = "wasm32")]
use leptos_use::use_interval_fn;
use rustok_installer::{
    AdminBootstrap, DatabaseConfig, DatabaseEngine, InstallEnvironment, InstallPlan,
    InstallProfile, InstallTopology, InstallTopologyMode, InstancePlacement, ModuleSelection,
    SecretMode, SecretRef, SecretValue, SeedProfile, TenantBootstrap,
};

use crate::features::installer::transport;
use crate::shared::ui::PageHeader;

// The installer is the one page outside the admin layout: it declares no `ssr` mode of its own and
// is served by the default out-of-order stream, so a `LocalResource` here degrades to the page's own
// fallback rather than reaching an `Async` render. It is setup-time UI, outside the surfaces the
// delivery decision covers, so it keeps the browser-side loader.
fn local_resource<S, Fut, T>(
    source: impl Fn() -> S + 'static,
    fetcher: impl Fn(S) -> Fut + 'static,
) -> LocalResource<T>
where
    S: 'static,
    Fut: std::future::Future<Output = T> + 'static,
    T: 'static,
{
    LocalResource::new(move || fetcher(source()))
}

#[component]
pub fn InstallerPage() -> impl IntoView {
    let (setup_token, set_setup_token) = signal(String::new());
    let (instance_root, set_instance_root) = signal("rustok-instance".to_string());
    let (environment, set_environment) = signal("demo".to_string());
    let (profile, set_profile) = signal("dev_local".to_string());
    let (database_engine, set_database_engine) = signal("postgres".to_string());
    let (database_url, set_database_url) = signal(String::new());
    let (database_secret_backend, set_database_secret_backend) = signal("env".to_string());
    let (database_secret_key, set_database_secret_key) = signal("DATABASE_URL".to_string());
    let (create_database, set_create_database) = signal(false);
    let (pg_admin_url, set_pg_admin_url) = signal(String::new());
    let (admin_email, set_admin_email) = signal("admin@local".to_string());
    let (admin_password, set_admin_password) = signal(String::new());
    let (admin_secret_backend, set_admin_secret_backend) = signal("env".to_string());
    let (admin_secret_key, set_admin_secret_key) = signal("SUPERADMIN_PASSWORD".to_string());
    let (tenant_slug, set_tenant_slug) = signal("demo".to_string());
    let (tenant_name, set_tenant_name) = signal("Demo Workspace".to_string());
    let (import_demo_data, set_import_demo_data) = signal(true);
    let (secrets_mode, set_secrets_mode) = signal("dotenv_file".to_string());
    let (enable_modules, set_enable_modules) = signal(String::new());
    let (disable_modules, set_disable_modules) = signal(String::new());
    let (lock_owner, set_lock_owner) = signal("web".to_string());
    let (lock_ttl_secs, set_lock_ttl_secs) = signal("900".to_string());

    let (composition_catalog, set_composition_catalog) =
        signal(None::<Result<transport::InstallerCompositionCatalog, String>>);
    let (selected_distribution_profiles, set_selected_distribution_profiles) =
        signal(Vec::<String>::new());
    let (selected_presets, set_selected_presets) = signal(Vec::<String>::new());
    let (selected_options, set_selected_options) = signal(Vec::<String>::new());
    // The default Content composition must be reviewed; an empty unreviewed
    // module list must not accidentally install only Core.
    let (preset_mode, set_preset_mode) = signal(true);
    let (composition_preview, set_composition_preview) =
        signal(None::<Result<transport::InstallerCompositionPreview, String>>);
    let (preset_review, set_preset_review) = signal(None::<transport::InstallerPresetReview>);

    let (busy, set_busy) = signal(false);
    let (status_refresh, set_status_refresh) = signal(0_u64);
    let (reviewed_plan, set_reviewed_plan) = signal(None::<InstallPlan>);
    let (preflight_result, set_preflight_result) =
        signal(None::<Result<transport::InstallPreflightResponse, String>>);
    let (apply_result, set_apply_result) =
        signal(None::<Result<transport::InstallApplyJobResponse, String>>);
    let (job_id, set_job_id) = signal(None::<uuid::Uuid>);
    let (job_status, set_job_status) =
        signal(None::<Result<transport::InstallJobStatusResponse, String>>);
    let (receipts, set_receipts) =
        signal(None::<Result<transport::InstallReceiptsResponse, String>>);

    // The fresh interactive setup suggests a demo. Production remains an
    // explicit opt-in: entering Production clears the suggested demo choice.
    // Other preset changes never turn content import on or off.
    #[cfg(target_arch = "wasm32")]
    Effect::new(move |_| {
        if environment.get() == "production" {
            set_import_demo_data.set(false);
        }
        set_reviewed_plan.set(None);
        set_preflight_result.set(None);
    });

    // A changed checkbox invalidates the exact plan the operator reviewed.
    #[cfg(target_arch = "wasm32")]
    Effect::new(move |_| {
        let _ = import_demo_data.get();
        set_reviewed_plan.set(None);
        set_preflight_result.set(None);
    });

    let status_resource = local_resource(
        move || status_refresh.get(),
        |_| async move { transport::fetch_status().await },
    );
    #[cfg(target_arch = "wasm32")]
    Effect::new(move |_| {
        let Some(Ok(status)) = status_resource.get() else {
            return;
        };
        if !status.completed {
            return;
        }
        let Some(session_id) = status.session_id else {
            return;
        };
        let token = setup_token.get();
        if token.trim().is_empty() {
            return;
        }
        let loaded = receipts
            .get_untracked()
            .and_then(Result::ok)
            .is_some_and(|response| response.session_id == session_id);
        if loaded {
            return;
        }
        spawn_local(async move {
            set_receipts.set(Some(transport::fetch_receipts(session_id, token).await));
        });
    });

    // The public status projection survives page reloads; the operator re-enters
    // the setup token before the protected job detail endpoint is queried.
    #[cfg(target_arch = "wasm32")]
    Effect::new(move |_| {
        let Some(Ok(status)) = status_resource.get() else {
            return;
        };
        let (Some(restored_job_id), Some(_)) = (status.job_id, status.job_status) else {
            return;
        };
        let token = setup_token.get();
        if token.trim().is_empty() {
            return;
        }
        let already_loaded = job_status
            .get_untracked()
            .and_then(Result::ok)
            .is_some_and(|job| job.job_id == restored_job_id);
        if already_loaded {
            return;
        }
        set_job_id.set(Some(restored_job_id));
        spawn_refresh_job(
            restored_job_id,
            token,
            set_job_status,
            set_receipts,
            set_status_refresh,
        );
    });

    let build_plan = move || {
        build_install_plan(BuildInstallPlanParams {
            instance_root: instance_root.get_untracked(),
            environment: environment.get_untracked(),
            profile: profile.get_untracked(),
            database_engine: database_engine.get_untracked(),
            database_url: database_url.get_untracked(),
            database_secret_backend: database_secret_backend.get_untracked(),
            database_secret_key: database_secret_key.get_untracked(),
            create_database: create_database.get_untracked(),
            admin_email: admin_email.get_untracked(),
            admin_password: admin_password.get_untracked(),
            admin_secret_backend: admin_secret_backend.get_untracked(),
            admin_secret_key: admin_secret_key.get_untracked(),
            tenant_slug: tenant_slug.get_untracked(),
            tenant_name: tenant_name.get_untracked(),
            import_demo_data: import_demo_data.get_untracked(),
            secrets_mode: secrets_mode.get_untracked(),
            enable_modules: enable_modules.get_untracked(),
            disable_modules: disable_modules.get_untracked(),
        })
    };

    let load_composition_catalog = move |_| {
        let token = setup_token.get_untracked();
        set_busy.set(true);
        spawn_local(async move {
            let result = transport::composition_catalog(token).await;
            if let Ok(response) = &result {
                // Named build selection has explicit roots: Core is mandatory,
                // Content is the standard site, and functional presets are opt-in.
                if response.distribution_profiles.is_empty() {
                    set_selected_distribution_profiles.set(Vec::new());
                    set_selected_presets.set(
                        response
                            .catalog
                            .presets
                            .iter()
                            .filter(|preset| preset.default_selected)
                            .map(|preset| preset.id.clone())
                            .collect(),
                    );
                    set_selected_options.set(
                        response
                            .catalog
                            .options
                            .iter()
                            .filter(|option| option.default_selected)
                            .map(|option| option.slug.clone())
                            .collect(),
                    );
                } else {
                    set_selected_distribution_profiles.set(vec!["content".to_owned()]);
                    set_selected_presets.set(Vec::new());
                    set_selected_options.set(Vec::new());
                }
                set_preset_mode.set(true);
                set_composition_preview.set(None);
                set_preset_review.set(None);
                set_reviewed_plan.set(None);
            }
            set_composition_catalog.set(Some(result));
            set_busy.set(false);
        });
    };

    let use_admitted_build = move |_| {
        if let Some(Ok(catalog)) = composition_catalog.get_untracked() {
            set_enable_modules.set(catalog.optional_modules.join(","));
            set_disable_modules.set(String::new());
            set_preset_mode.set(false);
            set_preset_review.set(None);
            set_composition_preview.set(None);
            set_reviewed_plan.set(None);
        }
    };

    let preview_selection = move |_| {
        // The policy endpoint receives an explicit deduplicated root set, not
        // an unverified profile label or a second dependency graph.
        let mut include = selected_options.get_untracked();
        if let Some(Ok(catalog)) = composition_catalog.get_untracked() {
            let selected = selected_distribution_profiles.get_untracked();
            include.extend(
                catalog
                    .distribution_profiles
                    .into_iter()
                    .filter(|profile| selected.contains(&profile.id))
                    .flat_map(|profile| profile.optional_roots),
            );
        }
        include.sort();
        include.dedup();
        let selection = transport::InstallerPresetSelection {
            presets: selected_presets.get_untracked(),
            include,
            exclude: Vec::new(),
        };
        let token = setup_token.get_untracked();
        set_preset_mode.set(true);
        set_preset_review.set(None);
        set_composition_preview.set(None);
        set_reviewed_plan.set(None);
        set_busy.set(true);
        spawn_local(async move {
            let result = transport::composition_preview(selection.clone(), token).await;
            if let Ok(preview) = &result {
                if !preview.build_blocked {
                    set_enable_modules.set(preview.optional_modules.join(","));
                    set_disable_modules.set(String::new());
                    set_preset_review.set(Some(transport::InstallerPresetReview {
                        selection,
                        review_hash: preview.review_hash.clone(),
                    }));
                }
            }
            set_composition_preview.set(Some(result));
            set_busy.set(false);
        });
    };

    let run_preflight = move |_| {
        let plan = match build_plan() {
            Ok(plan) => plan,
            Err(error) => {
                set_preflight_result.set(Some(Err(error)));
                return;
            }
        };
        let review_mode = preset_mode.get_untracked();
        let selection_review = preset_review.get_untracked();
        if review_mode {
            let accepted = selection_review.is_some()
                && composition_preview
                    .get_untracked()
                    .and_then(Result::ok)
                    .is_some_and(|preview| {
                        let mut enabled = plan.modules.enable.clone();
                        enabled.sort();
                        !preview.build_blocked
                            && enabled == preview.optional_modules
                            && plan.modules.disable.is_empty()
                    });
            if !accepted {
                set_preflight_result.set(Some(Err(
                    "Review the selected composition against the admitted build first.".into(),
                )));
                return;
            }
        }
        let token = setup_token.get_untracked();

        set_busy.set(true);
        set_preflight_result.set(None);
        set_reviewed_plan.set(None);
        spawn_local(async move {
            let result = transport::preflight(plan.clone(), token.clone()).await;
            // The operator can edit fields while a network request is pending.
            // An old preflight response must not restore a stale reviewed plan.
            if build_plan().as_ref() == Ok(&plan)
                && preset_mode.get_untracked() == review_mode
                && preset_review.get_untracked() == selection_review
                && setup_token.get_untracked() == token
            {
                if result.as_ref().is_ok_and(|response| response.passed) {
                    set_reviewed_plan.set(Some(plan));
                }
                set_preflight_result.set(Some(result));
            }
            set_busy.set(false);
        });
    };

    let run_apply = move |_| {
        let plan = match build_plan() {
            Ok(plan) => plan,
            Err(error) => {
                set_apply_result.set(Some(Err(error)));
                return;
            }
        };
        if reviewed_plan.get_untracked().as_ref() != Some(&plan)
            || (preset_mode.get_untracked() && preset_review.get_untracked().is_none())
        {
            set_apply_result.set(Some(Err(
                "Run Preflight again for the current module and demo selection.".into(),
            )));
            return;
        }
        let lock_ttl_secs_value = match lock_ttl_secs.get_untracked().trim().parse::<i64>() {
            Ok(value) if value > 0 => value,
            _ => {
                set_apply_result.set(Some(Err("Lock TTL must be a positive number.".to_string())));
                return;
            }
        };
        let token = setup_token.get_untracked();
        let status_token = token.clone();
        let pg_admin_url_value = pg_admin_url.get_untracked();
        let pg_admin_url = if plan.database.create_if_missing {
            match optional_text(pg_admin_url_value) {
                Some(value) => Some(value),
                None => {
                    set_apply_result.set(Some(Err(
                        "Admin PostgreSQL URL is required when database creation is enabled."
                            .to_string(),
                    )));
                    return;
                }
            }
        } else {
            None
        };
        let request = transport::InstallApplyRequest {
            plan,
            preset_review: preset_review.get_untracked(),
            lock_owner: optional_text(lock_owner.get_untracked()),
            lock_ttl_secs: Some(lock_ttl_secs_value),
            pg_admin_url,
        };

        set_busy.set(true);
        set_apply_result.set(None);
        set_job_status.set(None);
        set_receipts.set(None);
        spawn_local(async move {
            match transport::apply(request, token).await {
                Ok(response) => {
                    set_job_id.set(Some(response.job_id));
                    set_job_status.set(Some(
                        transport::fetch_job(response.job_id, status_token).await,
                    ));
                    set_apply_result.set(Some(Ok(response)));
                }
                Err(error) => {
                    set_apply_result.set(Some(Err(error)));
                }
            }
            set_busy.set(false);
        });
    };

    #[cfg(target_arch = "wasm32")]
    let refresh_job = move || {
        let Some(current_job_id) = job_id.get_untracked() else {
            return;
        };
        spawn_refresh_job(
            current_job_id,
            setup_token.get_untracked(),
            set_job_status,
            set_receipts,
            set_status_refresh,
        );
    };

    #[cfg(target_arch = "wasm32")]
    {
        let poller = use_interval_fn(refresh_job, 3000);
        (poller.pause)();
        let pause_polling = poller.pause.clone();
        let resume_polling = poller.resume.clone();
        Effect::new(move |_| {
            if matches!(
                job_status.get(),
                Some(Ok(transport::InstallJobStatusResponse { status, .. }))
                    if status.should_poll()
            ) {
                resume_polling();
            } else {
                pause_polling();
            }
        });
    }

    let apply_disabled = Signal::derive(move || {
        busy.get()
            || reviewed_plan.get().is_none()
            || status_resource
                .get()
                .and_then(Result::ok)
                .is_some_and(|status| status.blocks_apply())
            || job_status
                .get()
                .and_then(Result::ok)
                .is_some_and(|status| status.status.blocks_apply())
    });

    view! {
        <section class="flex flex-1 flex-col p-4 md:px-6">
            <PageHeader
                title="Hybrid installer".to_string()
                eyebrow="Platform setup".to_string()
                subtitle="CLI remains canonical; this screen submits the same install plan to the server installer API.".to_string()
            />

            <div class="grid gap-6 xl:grid-cols-[minmax(0,1.2fr)_minmax(360px,0.8fr)]">
                <div class="space-y-6">
                    <section class="rounded-lg border border-border bg-card p-5 shadow-sm">
                        <div class="mb-4 flex flex-wrap items-center justify-between gap-3">
                            <div>
                                <h2 class="text-base font-semibold text-card-foreground">"Install plan"</h2>
                                <p class="mt-1 text-sm text-muted-foreground">"The backend validates, redacts, locks and applies this plan."</p>
                            </div>
                            <StatusBadge status_resource=status_resource />
                        </div>

                        <div class="grid gap-4 md:grid-cols-2">
                            <TextField
                                label="Instance root"
                                value=instance_root
                                set_value=set_instance_root
                                type_="text"
                                placeholder=". or D:\\Sites\\shop-a"
                            />
                            <SelectField
                                label="Environment"
                                value=environment
                                set_value=set_environment
                                options=vec![
                                    ("local".to_string(), "Local".to_string()),
                                    ("demo".to_string(), "Demo".to_string()),
                                    ("test".to_string(), "Test".to_string()),
                                    ("production".to_string(), "Production".to_string()),
                                ]
                            />
                            <SelectField
                                label="Profile"
                                value=profile
                                set_value=set_profile
                                options=vec![
                                    ("dev_local".to_string(), "Dev local".to_string()),
                                    ("monolith".to_string(), "Monolith".to_string()),
                                    ("hybrid_admin".to_string(), "Hybrid admin".to_string()),
                                    ("headless_leptos".to_string(), "Headless Leptos".to_string()),
                                ]
                            />
                            <SelectField
                                label="Secrets mode"
                                value=secrets_mode
                                set_value=set_secrets_mode
                                options=vec![
                                    ("env".to_string(), "Env".to_string()),
                                    ("dotenv_file".to_string(), "Dotenv file".to_string()),
                                    ("mounted_file".to_string(), "Mounted file".to_string()),
                                    ("external_secret".to_string(), "External secret".to_string()),
                                ]
                            />
                        </div>
                    </section>

                    <section class="rounded-lg border border-border bg-card p-5 shadow-sm">
                        <h2 class="mb-4 text-base font-semibold text-card-foreground">"Database"</h2>
                        <div class="grid gap-4 md:grid-cols-2">
                            <SelectField
                                label="Engine"
                                value=database_engine
                                set_value=set_database_engine
                                options=vec![
                                    ("postgres".to_string(), "PostgreSQL".to_string()),
                                    ("sqlite".to_string(), "SQLite".to_string()),
                                ]
                            />
                            <p class="text-sm text-muted-foreground">
                                "Core uses Events and Outbox. Configure an Iggy broker after setup."
                            </p>
                            <CheckboxField
                                label="Create database if missing"
                                checked=create_database
                                set_checked=set_create_database
                            />
                            <TextField
                                label="Database URL"
                                value=database_url
                                set_value=set_database_url
                                type_="password"
                                placeholder="postgres://..."
                            />
                            <TextField
                                label="Admin PostgreSQL URL"
                                value=pg_admin_url
                                set_value=set_pg_admin_url
                                type_="password"
                                placeholder="required only when creating DB"
                            />
                            <TextField
                                label="DB secret backend"
                                value=database_secret_backend
                                set_value=set_database_secret_backend
                                type_="text"
                                placeholder="env"
                            />
                            <TextField
                                label="DB secret key"
                                value=database_secret_key
                                set_value=set_database_secret_key
                                type_="text"
                                placeholder="DATABASE_URL"
                            />
                        </div>
                    </section>

                    <section class="rounded-lg border border-border bg-card p-5 shadow-sm">
                        <h2 class="mb-4 text-base font-semibold text-card-foreground">"Tenant and admin"</h2>
                        <div class="grid gap-4 md:grid-cols-2">
                            <TextField label="Tenant slug" value=tenant_slug set_value=set_tenant_slug type_="text" placeholder="demo" />
                            <TextField label="Tenant name" value=tenant_name set_value=set_tenant_name type_="text" placeholder="Demo Workspace" />
                            <TextField label="Admin email" value=admin_email set_value=set_admin_email type_="email" placeholder="admin@example.com" />
                            <TextField label="Admin password" value=admin_password set_value=set_admin_password type_="password" placeholder="password or use ref" />
                            <TextField label="Admin secret backend" value=admin_secret_backend set_value=set_admin_secret_backend type_="text" placeholder="env" />
                            <TextField label="Admin secret key" value=admin_secret_key set_value=set_admin_secret_key type_="text" placeholder="SUPERADMIN_PASSWORD" />
                        </div>
                    </section>

                    <section class="rounded-lg border border-border bg-card p-5 shadow-sm">
                        <h2 class="mb-4 text-base font-semibold text-card-foreground">"Build and module selection"</h2>
                        <div class="mb-4 space-y-3">
                            <p class="text-sm text-muted-foreground">"Core is mandatory. Select Content, Digital Case, or both, optionally extending them with functional presets. A different build must be prepared and admitted before installation."</p>
                            <div class="space-y-1">
                                <CheckboxField
                                    label="Import demo data"
                                    checked=import_demo_data
                                    set_checked=set_import_demo_data
                                />
                                <p class="text-xs text-muted-foreground">
                                    "Selected for a new demo site; uncheck for an empty installation. In Production it is off until explicitly selected. Changing builds never changes this choice. Only enabled owners receive demo content; no demo accounts are created."
                                </p>
                            </div>
                            <button type="button" class="rounded border px-3 py-1 text-sm" disabled=busy on:click=load_composition_catalog>
                                "Load build and presets"
                            </button>
                            {move || match composition_catalog.get() {
                                Some(Ok(response)) => {
                                    let admitted = response.admitted_modules.join(", ");
                                    let profiles = response.distribution_profiles.into_iter().map(|profile| {
                                        let id = profile.id;
                                        let mandatory = id == "core";
                                        let checked_id = id.clone();
                                        let toggle_id = id;
                                        view! {
                                            <label class="flex items-center gap-2 text-sm">
                                                <input type="checkbox" disabled=move || mandatory || busy.get()
                                                    prop:checked=move || mandatory || selected_distribution_profiles.get().contains(&checked_id)
                                                    on:change=move |event| {
                                                        if mandatory { return; }
                                                        set_selected_distribution_profiles.update(|ids| {
                                                            ids.retain(|id| id != &toggle_id);
                                                            if event_target_checked(&event) { ids.push(toggle_id.clone()); }
                                                        });
                                                        set_preset_mode.set(true);
                                                        set_preset_review.set(None);
                                                        set_composition_preview.set(None);
                                                        set_reviewed_plan.set(None);
                                                    } />
                                                {profile.label}
                                            </label>
                                        }
                                    }).collect_view();
                                    let presets = response.catalog.presets.into_iter().map(|preset| {
                                        let checked_id = preset.id.clone();
                                        let toggle_id = preset.id;
                                        view! {
                                            <label class="flex items-center gap-2 text-sm">
                                                <input type="checkbox" disabled=busy prop:checked=move || selected_presets.get().contains(&checked_id)
                                                    on:change=move |event| {
                                                        set_selected_presets.update(|ids| {
                                                            ids.retain(|id| id != &toggle_id);
                                                            if event_target_checked(&event) { ids.push(toggle_id.clone()); }
                                                        });
                                                        set_preset_mode.set(true);
                                                        set_preset_review.set(None);
                                                        set_composition_preview.set(None);
                                                        set_reviewed_plan.set(None);
                                                    } />
                                                {preset.label}
                                            </label>
                                        }
                                    }).collect_view();
                                    let options = response.catalog.options.into_iter().map(|option| {
                                        let checked_slug = option.slug.clone();
                                        let toggle_slug = option.slug.clone();
                                        let label = if option.advanced { format!("{} (advanced)", option.slug) } else { option.slug };
                                        view! {
                                            <label class="flex items-center gap-2 text-sm">
                                                <input type="checkbox" disabled=busy prop:checked=move || selected_options.get().contains(&checked_slug)
                                                    on:change=move |event| {
                                                        set_selected_options.update(|ids| {
                                                            ids.retain(|slug| slug != &toggle_slug);
                                                            if event_target_checked(&event) { ids.push(toggle_slug.clone()); }
                                                        });
                                                        set_preset_mode.set(true);
                                                        set_preset_review.set(None);
                                                        set_composition_preview.set(None);
                                                        set_reviewed_plan.set(None);
                                                    } />
                                                {label}
                                            </label>
                                        }
                                    }).collect_view();
                                    view! {
                                        <div class="space-y-3 rounded border border-border p-3">
                                            <p class="text-sm font-medium">"Admitted native build"</p>
                                            <p class="break-words text-xs text-muted-foreground">{admitted}</p>
                                            <button type="button" class="rounded border px-3 py-1 text-sm" disabled=busy on:click=use_admitted_build>
                                                "Use this build"
                                            </button>
                                            <p class="text-sm font-medium">"Distribution builds"</p>
                                            <div class="grid gap-2 md:grid-cols-2">{profiles}</div>
                                            <p class="text-sm font-medium">"Additional functional presets"</p>
                                            <div class="grid gap-2 md:grid-cols-2">{presets}</div>
                                            <div class="grid gap-2 md:grid-cols-2">{options}</div>
                                            <button type="button" class="rounded border px-3 py-1 text-sm" disabled=busy on:click=preview_selection>
                                                "Review composition"
                                            </button>
                                        </div>
                                    }.into_any()
                                }
                                Some(Err(error)) => view! { <p class="text-sm text-destructive">{error}</p> }.into_any(),
                                None => ().into_any(),
                            }}
                            {move || match composition_preview.get() {
                                Some(Ok(preview)) => {
                                    let message = if preview.build_blocked {
                                        format!("Exact build not admitted. Missing: [{}]; additional: [{}]. Prepare the required distribution before Apply.",
                                            preview.missing_from_admitted_build.join(", "),
                                            preview.additional_in_admitted_build.join(", "))
                                    } else {
                                        "Composition matches the admitted native build.".to_string()
                                    };
                                    view! {
                                        <div class="rounded border border-border p-3 text-sm">
                                            <p>{message}</p>
                                            <p class="break-words text-xs">{preview.modules.join(", ")}</p>
                                            {preview.candidate_build_error.map(|error| view! {
                                                <p class="text-sm text-destructive">{error}</p>
                                            })}
                                            {preview.candidate_manifest_toml.map(|manifest| view! {
                                                <details class="mt-3">
                                                    <summary class="cursor-pointer font-medium">"Reviewed native build input (TOML)"</summary>
                                                    <p class="mt-2 text-xs text-muted-foreground">
                                                        "Save as a separate modules.toml. On the authorized build host, use scripts/build/prepare-installer-build.py with this manifest and SHA-256. The prepared binaries must still pass the signed release admission process."
                                                    </p>
                                                    {preview.candidate_manifest_sha256.map(|digest| view! {
                                                        <p class="mt-2 break-all font-mono text-xs">"SHA-256: " {digest}</p>
                                                    })}
                                                    <textarea readonly rows="10" class="mt-2 w-full rounded border border-border bg-background p-2 font-mono text-xs" prop:value=manifest />
                                                </details>
                                            })}
                                        </div>
                                    }.into_any()
                                }
                                Some(Err(error)) => view! { <p class="text-sm text-destructive">{error}</p> }.into_any(),
                                None => ().into_any(),
                            }}
                        </div>
                        <div class="grid gap-4 md:grid-cols-2">
                            <TextField label="Enable modules" value=enable_modules set_value=set_enable_modules type_="text" placeholder="commerce,pages,blog" />
                            <TextField label="Disable modules" value=disable_modules set_value=set_disable_modules type_="text" placeholder="comma-separated slugs" />
                            <TextField label="Lock owner" value=lock_owner set_value=set_lock_owner type_="text" placeholder="web" />
                            <TextField label="Lock TTL seconds" value=lock_ttl_secs set_value=set_lock_ttl_secs type_="number" placeholder="900" />
                            <TextField label="Setup token" value=setup_token set_value=set_setup_token type_="password" placeholder="RUSTOK_INSTALL_SETUP_TOKEN" />
                        </div>
                    </section>
                </div>

                <aside class="space-y-6">
                    <section class="rounded-lg border border-border bg-card p-5 shadow-sm">
                        <h2 class="text-base font-semibold text-card-foreground">"Run"</h2>
                        <p class="mt-2 text-sm text-muted-foreground">
                            {move || if import_demo_data.get() {
                                "Demo content: import for verified enabled modules"
                            } else {
                                "Demo content: do not import"
                            }}
                        </p>
                        <div class="mt-4 flex flex-wrap gap-3">
                            <button
                                type="button"
                                class="inline-flex h-9 items-center rounded-md border border-border bg-background px-4 text-sm font-medium text-foreground transition hover:bg-accent disabled:pointer-events-none disabled:opacity-50"
                                disabled=move || busy.get()
                                on:click=run_preflight
                            >
                                "Preflight"
                            </button>
                            <button
                                type="button"
                                class="inline-flex h-9 items-center rounded-md bg-primary px-4 text-sm font-medium text-primary-foreground transition hover:bg-primary/90 disabled:pointer-events-none disabled:opacity-50"
                                disabled=move || apply_disabled.get()
                                on:click=run_apply
                            >
                                "Apply"
                            </button>
                            <button
                                type="button"
                                class="inline-flex h-9 items-center rounded-md border border-border bg-background px-4 text-sm font-medium text-foreground transition hover:bg-accent"
                                on:click=move |_| {
                                    set_status_refresh.update(|value| *value += 1);
                                    if let Some(current_job_id) = job_id.get_untracked() {
                                        spawn_refresh_job(
                                            current_job_id,
                                            setup_token.get_untracked(),
                                            set_job_status,
                                            set_receipts,
                                            set_status_refresh,
                                        );
                                    }
                                }
                            >
                                "Refresh"
                            </button>
                        </div>
                    </section>

                    <PreflightPanel result=preflight_result />
                    <JobPanel result=apply_result status=job_status install_status=status_resource />
                    <ReceiptsPanel receipts=receipts />
                </aside>
            </div>
        </section>
    }
}

#[component]
fn StatusBadge(
    status_resource: LocalResource<Result<transport::InstallStatusResponse, String>>,
) -> impl IntoView {
    view! {
        <Suspense fallback=|| view! { <span class="rounded-full bg-muted px-3 py-1 text-xs font-medium text-muted-foreground">"checking"</span> }>
            {move || {
                status_resource.get().map(|result| {
                    match result {
                        Ok(status) => {
                            let class = if status.completed {
                                "bg-emerald-500/10 text-emerald-700"
                            } else if status.initialized {
                                "bg-amber-500/10 text-amber-700"
                            } else {
                                "bg-muted text-muted-foreground"
                            };
                            view! {
                                <span class=format!("rounded-full px-3 py-1 text-xs font-medium {class}")>
                                    {status.status}
                                </span>
                            }.into_any()
                        }
                        Err(error) => view! {
                            <span class="rounded-full bg-destructive/10 px-3 py-1 text-xs font-medium text-destructive">
                                {error}
                            </span>
                        }.into_any(),
                    }
                })
            }}
        </Suspense>
    }
}

#[component]
fn PreflightPanel(
    result: ReadSignal<Option<Result<transport::InstallPreflightResponse, String>>>,
) -> impl IntoView {
    view! {
        <section class="rounded-lg border border-border bg-card p-5 shadow-sm">
            <h2 class="text-base font-semibold text-card-foreground">"Preflight"</h2>
            <div class="mt-4">
                {move || match result.get() {
                    None => view! { <p class="text-sm text-muted-foreground">"No report yet."</p> }.into_any(),
                    Some(Err(error)) => view! {
                        <div class="rounded-md border border-destructive/40 bg-destructive/10 px-3 py-2 text-sm text-destructive">
                            {error}
                        </div>
                    }.into_any(),
                    Some(Ok(response)) => {
                        let issues = response.report.issues;
                        view! {
                            <div class="space-y-3">
                                <span class=if response.passed {
                                    "inline-flex rounded-full bg-emerald-500/10 px-3 py-1 text-xs font-medium text-emerald-700"
                                } else {
                                    "inline-flex rounded-full bg-destructive/10 px-3 py-1 text-xs font-medium text-destructive"
                                }>
                                    {if response.passed { "passed" } else { "blocked" }}
                                </span>
                                <div class="space-y-2">
                                    {if issues.is_empty() {
                                        view! { <p class="text-sm text-muted-foreground">"No issues."</p> }.into_any()
                                    } else {
                                        issues
                                            .into_iter()
                                            .map(|issue| {
                                                view! {
                                                    <div class="rounded-md border border-border bg-background px-3 py-2">
                                                        <div class="flex items-center justify-between gap-3">
                                                            <span class="text-sm font-medium text-foreground">{issue.code}</span>
                                                            <span class="shrink-0 rounded-full bg-muted px-2 py-0.5 text-xs text-muted-foreground">
                                                                {format!("{:?}", issue.severity).to_lowercase()}
                                                            </span>
                                                        </div>
                                                        <p class="mt-1 text-sm text-muted-foreground">{issue.message}</p>
                                                    </div>
                                                }
                                            })
                                            .collect_view()
                                            .into_any()
                                    }}
                                </div>
                            </div>
                        }.into_any()
                    }
                }}
            </div>
        </section>
    }
}

#[component]
fn JobPanel(
    result: ReadSignal<Option<Result<transport::InstallApplyJobResponse, String>>>,
    status: ReadSignal<Option<Result<transport::InstallJobStatusResponse, String>>>,
    install_status: LocalResource<Result<transport::InstallStatusResponse, String>>,
) -> impl IntoView {
    view! {
        <section class="rounded-lg border border-border bg-card p-5 shadow-sm">
            <h2 class="text-base font-semibold text-card-foreground">"Job"</h2>
            <div class="mt-4 space-y-3">
                {move || match result.get() {
                    None => match install_status
                        .get()
                        .and_then(Result::ok)
                        .and_then(|projection| projection.job_id.zip(projection.job_status))
                    {
                        Some((job_id, job_state)) => view! {
                            <div class="rounded-md border border-border bg-background px-3 py-2 text-sm">
                                <div class="font-medium text-foreground">{job_id.to_string()}</div>
                                <div class="mt-1 text-muted-foreground">{job_state.label()}</div>
                            </div>
                        }.into_any(),
                        None => view! {
                            <p class="text-sm text-muted-foreground">"No job submitted."</p>
                        }.into_any(),
                    },
                    Some(Err(error)) => view! {
                        <div class="rounded-md border border-destructive/40 bg-destructive/10 px-3 py-2 text-sm text-destructive">
                            {error}
                        </div>
                    }.into_any(),
                    Some(Ok(job)) => view! {
                        <div class="rounded-md border border-border bg-background px-3 py-2 text-sm">
                            <div class="font-medium text-foreground">{job.job_id.to_string()}</div>
                            <div class="mt-1 text-muted-foreground">{job.status.label()}</div>
                        </div>
                    }.into_any(),
                }}

                {move || match status.get() {
                    None => ().into_any(),
                    Some(Err(error)) => view! {
                        <div class="rounded-md border border-destructive/40 bg-destructive/10 px-3 py-2 text-sm text-destructive">
                            {error}
                        </div>
                    }.into_any(),
                    Some(Ok(status)) => view! {
                        <div class="rounded-md border border-border bg-background px-3 py-2 text-sm">
                            <div class="flex items-center justify-between gap-3">
                                <span class="font-medium text-foreground">{status.status.label()}</span>
                                {status.session_id.map(|id| view! {
                                    <span class="truncate text-xs text-muted-foreground">{id.to_string()}</span>
                                })}
                            </div>
                            {status.error.map(|error| view! {
                                <p class="mt-2 text-destructive">{error}</p>
                            })}
                        </div>
                    }.into_any(),
                }}
            </div>
        </section>
    }
}

#[component]
fn ReceiptsPanel(
    receipts: ReadSignal<Option<Result<transport::InstallReceiptsResponse, String>>>,
) -> impl IntoView {
    view! {
        <section class="rounded-lg border border-border bg-card p-5 shadow-sm">
            <h2 class="text-base font-semibold text-card-foreground">"Receipts"</h2>
            <div class="mt-4 space-y-2">
                {move || match receipts.get() {
                    None => view! { <p class="text-sm text-muted-foreground">"No receipts loaded."</p> }.into_any(),
                    Some(Err(error)) => view! {
                        <div class="rounded-md border border-destructive/40 bg-destructive/10 px-3 py-2 text-sm text-destructive">
                            {error}
                        </div>
                    }.into_any(),
                    Some(Ok(response)) => {
                        if response.receipts.is_empty() {
                            view! { <p class="text-sm text-muted-foreground">"No receipts persisted."</p> }.into_any()
                        } else {
                            response.receipts.into_iter().map(|receipt| {
                                view! {
                                    <div class="rounded-md border border-border bg-background px-3 py-2">
                                        <div class="flex items-center justify-between gap-3">
                                            <span class="text-sm font-medium text-foreground">{receipt.step}</span>
                                            <span class="shrink-0 rounded-full bg-muted px-2 py-0.5 text-xs text-muted-foreground">{receipt.outcome}</span>
                                        </div>
                                        <p class="mt-1 truncate text-xs text-muted-foreground">{receipt.input_checksum}</p>
                                    </div>
                                }
                            }).collect_view().into_any()
                        }
                    }
                }}
            </div>
        </section>
    }
}

#[component]
fn TextField(
    label: &'static str,
    value: ReadSignal<String>,
    set_value: WriteSignal<String>,
    type_: &'static str,
    placeholder: &'static str,
) -> impl IntoView {
    view! {
        <label class="flex flex-col gap-2 text-sm">
            <span class="font-medium text-foreground">{label}</span>
            <input
                type=type_
                class="h-9 rounded-md border border-input bg-background px-3 text-sm text-foreground shadow-sm transition placeholder:text-muted-foreground focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-ring"
                prop:value=value
                placeholder=placeholder
                on:input=move |event| set_value.set(event_target_value(&event))
            />
        </label>
    }
}

#[component]
fn SelectField(
    label: &'static str,
    value: ReadSignal<String>,
    set_value: WriteSignal<String>,
    options: Vec<(String, String)>,
) -> impl IntoView {
    view! {
        <label class="flex flex-col gap-2 text-sm">
            <span class="font-medium text-foreground">{label}</span>
            <select
                class="h-9 rounded-md border border-input bg-background px-3 text-sm text-foreground shadow-sm transition focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-ring"
                on:change=move |event| set_value.set(event_target_value(&event))
            >
                {move || {
                    let current = value.get();
                    options
                        .iter()
                        .map(|(option_value, label)| {
                            let selected = option_value == &current;
                            view! {
                                <option value=option_value.clone() selected=selected>{label.clone()}</option>
                            }
                        })
                        .collect_view()
                }}
            </select>
        </label>
    }
}

#[component]
fn CheckboxField(
    label: &'static str,
    checked: ReadSignal<bool>,
    set_checked: WriteSignal<bool>,
) -> impl IntoView {
    view! {
        <label class="flex min-h-9 items-center gap-3 rounded-md border border-input bg-background px-3 text-sm shadow-sm">
            <input
                type="checkbox"
                class="h-4 w-4 rounded border-input"
                prop:checked=checked
                on:change=move |event| set_checked.set(event_target_checked(&event))
            />
            <span class="font-medium text-foreground">{label}</span>
        </label>
    }
}

struct BuildInstallPlanParams {
    instance_root: String,
    environment: String,
    profile: String,
    database_engine: String,
    database_url: String,
    database_secret_backend: String,
    database_secret_key: String,
    create_database: bool,
    admin_email: String,
    admin_password: String,
    admin_secret_backend: String,
    admin_secret_key: String,
    tenant_slug: String,
    tenant_name: String,
    import_demo_data: bool,
    secrets_mode: String,
    enable_modules: String,
    disable_modules: String,
}

fn build_install_plan(params: BuildInstallPlanParams) -> Result<InstallPlan, String> {
    let tenant_slug = require_text("Tenant slug", params.tenant_slug)?;
    let instance_root = require_text("Instance root", params.instance_root)?;
    let tenant_name = require_text("Tenant name", params.tenant_name)?;
    let admin_email = require_text("Admin email", params.admin_email)?;
    require_secret(
        "Database URL",
        &params.database_url,
        &params.database_secret_key,
    )?;
    require_secret(
        "Admin password",
        &params.admin_password,
        &params.admin_secret_key,
    )?;

    Ok(InstallPlan {
        placement: InstancePlacement::new(instance_root),
        environment: parse_environment(&params.environment)?,
        profile: parse_profile(&params.profile)?,
        database: DatabaseConfig {
            engine: parse_database_engine(&params.database_engine)?,
            url: secret_value(
                params.database_url,
                params.database_secret_backend,
                params.database_secret_key,
            ),
            create_if_missing: params.create_database,
        },
        tenant: TenantBootstrap {
            slug: tenant_slug,
            name: tenant_name,
        },
        admin: AdminBootstrap {
            email: admin_email,
            password: secret_value(
                params.admin_password,
                params.admin_secret_backend,
                params.admin_secret_key,
            ),
        },
        modules: ModuleSelection {
            enable: parse_module_list(&params.enable_modules),
            disable: parse_module_list(&params.disable_modules),
        },
        topology: InstallTopology::for_mode(InstallTopologyMode::Monolith),
        seed_profile: SeedProfile::Minimal,
        import_demo_data: params.import_demo_data,
        secrets_mode: parse_secret_mode(&params.secrets_mode)?,
    })
}

fn require_text(label: &str, value: String) -> Result<String, String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        Err(format!("{label} is required."))
    } else {
        Ok(trimmed.to_string())
    }
}

fn require_secret(label: &str, value: &str, key: &str) -> Result<(), String> {
    if optional_text(value.to_string()).is_some() || optional_text(key.to_string()).is_some() {
        Ok(())
    } else {
        Err(format!("{label} or secret key is required."))
    }
}

fn optional_text(value: String) -> Option<String> {
    let trimmed = value.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

fn spawn_refresh_job(
    job_id: uuid::Uuid,
    setup_token: String,
    set_job_status: WriteSignal<Option<Result<transport::InstallJobStatusResponse, String>>>,
    set_receipts: WriteSignal<Option<Result<transport::InstallReceiptsResponse, String>>>,
    set_status_refresh: WriteSignal<u64>,
) {
    spawn_local(async move {
        let result = transport::fetch_job(job_id, setup_token.clone()).await;
        if let Ok(status) = &result
            && let Some(session_id) = status
                .session_id
                .filter(|_| status.status.should_load_receipts())
        {
            set_receipts.set(Some(
                transport::fetch_receipts(session_id, setup_token).await,
            ));
            set_status_refresh.update(|value| *value += 1);
        }
        set_job_status.set(Some(result));
    });
}

fn secret_value(value: String, backend: String, key: String) -> SecretValue {
    if let Some(key) = optional_text(key) {
        SecretValue::Reference {
            reference: SecretRef {
                backend: optional_text(backend).unwrap_or_else(|| "env".to_string()),
                key,
            },
        }
    } else {
        SecretValue::Plaintext { value }
    }
}

fn parse_module_list(value: &str) -> Vec<String> {
    value
        .split(',')
        .map(str::trim)
        .filter(|slug| !slug.is_empty())
        .map(ToString::to_string)
        .collect()
}

fn parse_environment(value: &str) -> Result<InstallEnvironment, String> {
    match value {
        "local" => Ok(InstallEnvironment::Local),
        "demo" => Ok(InstallEnvironment::Demo),
        "test" => Ok(InstallEnvironment::Test),
        "production" => Ok(InstallEnvironment::Production),
        _ => Err(format!("Unknown environment `{value}`.")),
    }
}

fn parse_profile(value: &str) -> Result<InstallProfile, String> {
    match value {
        "dev_local" => Ok(InstallProfile::DevLocal),
        "monolith" => Ok(InstallProfile::Monolith),
        "hybrid_admin" => Ok(InstallProfile::HybridAdmin),
        "headless_leptos" => Ok(InstallProfile::HeadlessLeptos),
        _ => Err(format!("Unknown profile `{value}`.")),
    }
}

fn parse_database_engine(value: &str) -> Result<DatabaseEngine, String> {
    match value {
        "postgres" => Ok(DatabaseEngine::Postgres),
        "sqlite" => Ok(DatabaseEngine::Sqlite),
        _ => Err(format!("Unknown database engine `{value}`.")),
    }
}

fn parse_secret_mode(value: &str) -> Result<SecretMode, String> {
    match value {
        "env" => Ok(SecretMode::Env),
        "dotenv_file" => Ok(SecretMode::DotenvFile),
        "mounted_file" => Ok(SecretMode::MountedFile),
        "external_secret" => Ok(SecretMode::ExternalSecret),
        _ => Err(format!("Unknown secret mode `{value}`.")),
    }
}
