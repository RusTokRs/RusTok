use leptos::ev::SubmitEvent;
use leptos::prelude::*;
use leptos::task::spawn_local;
use leptos_ui_routing::{use_route_query_value, use_route_query_writer};
use rustok_api::context::{
    ChannelResolutionOutcome, ChannelResolutionSource, ChannelResolutionStage,
};
use rustok_ui_core::{AdminQueryKey, UiRouteContext, normalize_ui_text};
use rustok_ui_leptos::{Alert, AlertVariant, Button, Input};

use crate::core::{
    CHANNEL_DELETE_FEEDBACK, ChannelAdminSection, ChannelPolicySelectionCleanup,
    PolicyRuleFormState, admin_bootstrap_request, admin_pagination,
    channel_admin_section_for_subpath, channel_lifecycle_toggle, channel_policy_selection_cleanup,
    channel_rename_command, channel_selection_exists, channel_status_badge,
    policy_rule_active_update_payload, policy_rule_create_form_state, policy_rule_edit_form_state,
    policy_rule_reorder_payload, selection_matches,
};
use crate::i18n::t;
use crate::model::{
    BindChannelOauthAppPayload, ChannelAdminOption, ChannelAdminPage,
    ChannelResolutionPolicySetDetail, CreateChannelPayload, CreateChannelTargetPayload,
    CreateResolutionPolicySetPayload,
};
use crate::transport;

mod channel_card;
mod policy_set_card;
mod policy_workbench;
mod runtime_context;

use channel_card::ChannelCard;
use policy_set_card::PolicySetCard;
use policy_workbench::PolicyWorkbench;
use runtime_context::RuntimeContext;

/// Builds a resource the response resolves.
///
/// The module admin mounts inside the layout route that declares `SsrMode::Async`, so a
/// `LocalResource` here is `pending()` on the server and the reader is served the `Suspense`
/// fallback. See `DECISIONS/2026-11-13-standalone-admin-editor-delivery.md`.
fn loaded_resource<S, Fut, T>(
    source: impl Fn() -> S + Send + Sync + 'static,
    fetcher: impl Fn(S) -> Fut + Send + Sync + 'static,
) -> Resource<T>
where
    S: PartialEq + Clone + Send + Sync + 'static,
    Fut: std::future::Future<Output = T> + Send + 'static,
    T: serde::Serialize + for<'de> serde::Deserialize<'de> + Send + Sync + 'static,
{
    Resource::new(source, fetcher)
}

// One mounted workspace admits one command at a time. Child cards can be
// disposed while a request is pending, but the root owns the admission flag.
#[derive(Clone, Copy)]
struct MutationGate {
    busy: RwSignal<bool>,
    catalog: Memo<Option<crate::core::CatalogStamp>>,
    auth_generation: Signal<Option<u64>>,
    tenant: Signal<Option<String>>,
    refresh: WriteSignal<u64>,
}

impl MutationGate {
    fn blocked(self) -> bool {
        self.busy.get() || self.catalog.get().is_none()
    }

    fn begin(self, local_busy: RwSignal<bool>) -> Option<MutationGuard> {
        let stamp = self.catalog.try_get_untracked()??;
        if self.busy.try_get_untracked()? || local_busy.try_get_untracked()? {
            return None;
        }
        self.busy.set(true);
        local_busy.set(true);
        Some(MutationGuard {
            gate: self,
            stamp,
            local_busy,
        })
    }
}

struct MutationGuard {
    gate: MutationGate,
    stamp: crate::core::CatalogStamp,
    local_busy: RwSignal<bool>,
}

impl MutationGuard {
    fn can_publish(&self) -> bool {
        self.local_busy.try_get_untracked() == Some(true)
            && self.gate.catalog.try_get_untracked().flatten().as_ref() == Some(&self.stamp)
    }
}

impl Drop for MutationGuard {
    fn drop(&mut self) {
        // An ambiguous transport failure is not proof that the write rolled
        // back. Reconcile through the owner before admitting another command.
        if let (Some(generation), Some(tenant)) = (
            self.gate.auth_generation.try_get_untracked(),
            self.gate.tenant.try_get_untracked(),
        ) && self.stamp.same_scope(generation, tenant.as_deref())
        {
            let _ = self.gate.refresh.try_update(|nonce| *nonce += 1);
        }
        // A disposed card/root has no remaining presentation state to release.
        let _ = self.local_busy.try_update(|busy| *busy = false);
        let _ = self.gate.busy.try_update(|busy| *busy = false);
    }
}

#[component]
pub fn ChannelAdmin() -> impl IntoView {
    let route_context = use_context::<UiRouteContext>().unwrap_or_default();
    // The module declares `targets` and `apps` as child pages and the host serves
    // all of them through this one component, so the module owns the dispatch.
    let section = channel_admin_section_for_subpath(route_context.subpath.as_deref());
    let is_landing_workspace = matches!(section, ChannelAdminSection::Channels);
    let ui_locale = route_context.locale.clone();
    let selected_channel_query = use_route_query_value(AdminQueryKey::ChannelId.as_str());
    let selected_policy_set_query = use_route_query_value(AdminQueryKey::PolicySetId.as_str());
    let selected_policy_rule_query = use_route_query_value(AdminQueryKey::PolicyRuleId.as_str());
    let query_writer = use_route_query_writer();
    let token = rustok_auth_ui::ui::leptos::hooks::use_token();
    let tenant = rustok_auth_ui::ui::leptos::hooks::use_tenant();
    let auth = rustok_auth_ui::ui::leptos::hooks::use_auth();
    // Only a credential-free stamp may be returned in the SSR resource.
    let auth_generation = Signal::derive(move || {
        let scope = auth.client_scope();
        scope.is_ready().then_some(scope.generation)
    });
    let badge_label = t(ui_locale.as_deref(), "channel.badge", "Experimental Core");
    let title_label = t(ui_locale.as_deref(), "channel.title", "Channel Management");
    let subtitle_label = t(
        ui_locale.as_deref(),
        "channel.subtitle",
        "Channels define platform-level external delivery context, targets, enabled module surfaces, and bound OAuth apps.",
    );
    let route_label_locale = ui_locale.clone();
    let create_title = t(
        ui_locale.as_deref(),
        "channel.create.title",
        "Create Channel",
    );
    let create_subtitle = t(
        ui_locale.as_deref(),
        "channel.create.subtitle",
        "Start small: create the channel first, then attach targets and bindings below.",
    );
    let slug_placeholder = t(
        ui_locale.as_deref(),
        "channel.create.slugPlaceholder",
        "slug",
    );
    let name_placeholder = t(
        ui_locale.as_deref(),
        "channel.create.namePlaceholder",
        "name",
    );
    let creating_label = t(
        ui_locale.as_deref(),
        "channel.create.creating",
        "Creating...",
    );
    let create_label = t(ui_locale.as_deref(), "channel.create.submit", "Create");
    let slug_label = t(
        ui_locale.as_deref(),
        "channel.create.slugLabel",
        "Channel slug",
    );
    let name_label = t(
        ui_locale.as_deref(),
        "channel.create.nameLabel",
        "Channel name",
    );
    let empty_channels_label = t(
        ui_locale.as_deref(),
        "channel.empty.channels",
        "No channels configured yet.",
    );
    let load_bootstrap_error = t(
        ui_locale.as_deref(),
        "channel.error.loadBootstrap",
        "Failed to load channel bootstrap",
    );

    let retry_catalog_label = StoredValue::new(t(
        ui_locale.as_deref(),
        "channel.error.retryCatalog",
        "Reload channels",
    ));
    let (refresh_nonce, set_refresh_nonce) = signal(0_u64);
    let (feedback, set_feedback) = signal(Option::<String>::None);
    let (error, set_error) = signal(Option::<String>::None);
    Effect::new(move |_| {
        // Feedback belongs to the observed authenticated tenant.
        let _scope = (auth_generation.get(), tenant.get());
        set_feedback.set(None);
        set_error.set(None);
    });
    let create_slug = RwSignal::new(String::new());
    let create_name = RwSignal::new(String::new());
    let create_busy = RwSignal::new(false);

    let channel_page = RwSignal::new(1_u32);
    let policy_page = RwSignal::new(1_u32);
    let selection = move || {
        admin_bootstrap_request(
            channel_page.get(),
            policy_page.get(),
            selected_channel_query.get().as_deref(),
            is_landing_workspace
                .then(|| selected_policy_set_query.get())
                .flatten()
                .as_deref(),
        )
    };
    let bootstrap = loaded_resource(
        move || {
            (
                token.get(),
                auth_generation.get(),
                tenant.get(),
                refresh_nonce.get(),
                selection(),
            )
        },
        move |(token_value, generation, tenant_value, refresh, input)| async move {
            let loaded = (generation, tenant_value.clone(), refresh, input);
            if generation.is_none() {
                return (loaded, None);
            }
            let request = transport::fetch_bootstrap(token_value, tenant_value, input);
            // Leptos polls browser resources on the JS thread. Keep fetch state
            // on that thread without changing the server's Resource semantics.
            #[cfg(target_arch = "wasm32")]
            let request = send_wrapper::SendWrapper::new(request);
            (loaded, Some(request.await))
        },
    );
    let catalog_stamp = Memo::new(move |_| {
        let expected = (
            auth_generation.get(),
            tenant.get(),
            refresh_nonce.get(),
            selection(),
        );
        let generation = expected.0?;
        let (loaded, Some(Ok(_))) = bootstrap.get()? else {
            return None;
        };
        (loaded == expected).then_some(crate::core::CatalogStamp {
            generation,
            tenant: expected.1,
            refresh: expected.2,
            request: expected.3,
        })
    });
    // Retry only the failed read, not the command whose receipt may have
    // been lost. The nonce immediately prevents another retry of that result.
    let can_retry_catalog = Memo::new(move |_| {
        let expected = (
            auth_generation.get(),
            tenant.get(),
            refresh_nonce.get(),
            selection(),
        );
        expected.0.is_some()
            && bootstrap.get().is_some_and(|(loaded, result)| {
                loaded == expected && matches!(result, Some(Err(_)))
            })
    });
    let mutation_gate = MutationGate {
        busy: RwSignal::new(false),
        catalog: catalog_stamp,
        auth_generation,
        tenant,
        refresh: set_refresh_nonce,
    };
    // Bind the non-empty draft to the catalog language and tenant observed when
    // typing began. A later resource refresh must not relabel an existing draft.
    let create_scope = Memo::new(move |_| {
        let expected = (
            auth_generation.get(),
            tenant.get(),
            refresh_nonce.get(),
            selection(),
        );
        let generation = expected.0?;
        let (loaded, data) = bootstrap.get()?;
        let data = data?.ok()?;
        (loaded == expected && !data.exact_names.locale.is_empty()).then_some(
            crate::core::CreateNameScope {
                auth_generation: generation,
                tenant: loaded.1,
                locale: data.exact_names.locale,
            },
        )
    });
    let draft_scope = RwSignal::new(crate::core::CreateNameDraft::default());
    let bind_create_name = Callback::new(move |name: String| {
        draft_scope.update(|draft| draft.observe(&name, create_scope.get_untracked()));
    });
    let name_language_label = t(
        ui_locale.as_deref(),
        "channel.nameLanguage",
        "Name language",
    );
    let draft_scope_error = t(
        ui_locale.as_deref(),
        "channel.error.createNameContextChanged",
        "The name language or site changed. Clear the name and enter it again for the current site and language.",
    );
    let create_channel_query_writer = query_writer.clone();

    Effect::new(move |_| {
        let expected = (
            auth_generation.get(),
            tenant.get(),
            refresh_nonce.get(),
            selection(),
        );
        let selected_channel_id = selected_channel_query.get();
        let selected_policy_set_id = selected_policy_set_query.get();
        let selected_policy_rule_id = selected_policy_rule_query.get();
        let Some((loaded, Some(Ok(data)))) = bootstrap.get() else {
            return;
        };
        // A previous page is not evidence that a newly selected id is gone.
        if loaded != expected || expected.0.is_none() {
            return;
        }
        let mut updates = Vec::new();
        if let Some(id) = selected_channel_id.as_deref()
            && !channel_selection_exists(&data, id)
        {
            updates.push((AdminQueryKey::ChannelId.as_str().to_string(), None));
        }
        if is_landing_workspace {
            match channel_policy_selection_cleanup(
                &data.policy_sets,
                selected_policy_set_id.as_deref(),
                selected_policy_rule_id.as_deref(),
            ) {
                ChannelPolicySelectionCleanup::None => {}
                ChannelPolicySelectionCleanup::ClearRule => {
                    updates.push((AdminQueryKey::PolicyRuleId.as_str().to_string(), None));
                }
                ChannelPolicySelectionCleanup::ClearPolicySetAndRule => {
                    updates.push((AdminQueryKey::PolicySetId.as_str().to_string(), None));
                    updates.push((AdminQueryKey::PolicyRuleId.as_str().to_string(), None));
                }
            }
        }
        if !updates.is_empty() {
            query_writer.update(updates, true);
        }
    });

    let on_create = move |ev: SubmitEvent| {
        ev.prevent_default();
        if create_busy.get_untracked() {
            return;
        }
        let draft = draft_scope.get_untracked();
        let Some(scope) = draft
            .bound()
            .filter(|draft| create_scope.get_untracked().as_ref() == Some(*draft))
        else {
            set_error.set(Some(draft_scope_error.clone()));
            return;
        };
        let expected_name_locale = scope.locale.clone();
        let draft_tenant = scope.tenant.clone();
        let Some(mutation) = mutation_gate.begin(create_busy) else {
            return;
        };
        set_feedback.set(None);
        set_error.set(None);
        let ui_locale = ui_locale.clone();
        let create_channel_query_writer = create_channel_query_writer.clone();

        spawn_local({
            let token_value = token.get_untracked();
            let tenant_value = draft_tenant;
            let slug = create_slug.get_untracked();
            let name = create_name.get_untracked();
            async move {
                if !mutation.can_publish() {
                    return;
                }
                let result = transport::create_channel(
                    token_value,
                    tenant_value,
                    &CreateChannelPayload {
                        tenant_id: None,
                        slug,
                        name,
                        settings: Some(serde_json::json!({})),
                        expected_name_locale: Some(expected_name_locale),
                    },
                )
                .await;

                if !mutation.can_publish() {
                    return;
                }
                match result {
                    Ok(channel) => {
                        set_feedback.set(Some(crate::i18n::format(
                            ui_locale.as_deref(),
                            "channel.feedback.created",
                            Some(&rustok_ui_i18n::fluent_args!("slug" => channel.slug.to_string())),
                            "Channel `{slug}` created.",
                        )));
                        create_slug.set(String::new());
                        create_name.set(String::new());
                        draft_scope.set(crate::core::CreateNameDraft::Empty);
                        create_channel_query_writer
                            .replace_value(AdminQueryKey::ChannelId.as_str(), channel.id.clone());
                    }
                    Err(err) => set_error.set(Some(err.to_string())),
                }
            }
        });
    };

    let route_segment = route_context
        .route_segment
        .clone()
        .unwrap_or_else(|| "channels".to_string());

    let section_name = section.as_str();

    view! {
        <div class="space-y-6" data-channel-section=section_name>
            <header class="rounded-2xl border border-border bg-card p-6 shadow-sm">
                <div class="flex flex-col gap-3 lg:flex-row lg:items-start lg:justify-between">
                    <div class="space-y-2">
                        <span class="inline-flex items-center rounded-full border border-amber-300 dark:border-amber-700 bg-amber-50 dark:bg-amber-950 px-3 py-1 text-xs font-semibold uppercase tracking-wide text-amber-700 dark:text-amber-300">
                            {badge_label.clone()}
                        </span>
                        <h1 class="text-2xl font-semibold text-card-foreground">{title_label.clone()}</h1>
                        <p class="max-w-3xl text-sm text-muted-foreground">
                            {subtitle_label.clone()}
                        </p>
                    </div>
                    <div class="rounded-xl border border-border bg-background px-4 py-3 text-sm text-muted-foreground">
                        {crate::i18n::format(
                            route_label_locale.as_deref(),
                            "channel.route",
                            Some(&rustok_ui_i18n::fluent_args!("route" => format!("/modules/{route_segment}").to_string())),
                            "Route: {route}",
                        )}
                    </div>
                </div>
            </header>

            {if is_landing_workspace {
                view! {
                    <section class="rounded-2xl border border-border bg-card p-6 shadow-sm">
                        <div class="space-y-1">
                            <h2 class="text-lg font-semibold text-card-foreground">{create_title.clone()}</h2>
                            <p class="text-sm text-muted-foreground">
                                {create_subtitle.clone()}
                            </p>
                        </div>
                        <form class="mt-5 grid gap-4 lg:grid-cols-[1fr_1fr_auto]" on:submit=on_create>
                            <Input
                                placeholder=slug_placeholder.clone()
                                aria_label=slug_label.clone()
                                value=create_slug.read_only()
                                set_value=create_slug.write_only()
                                disabled=move || create_busy.get()
                            />
                            <Input
                                placeholder=name_placeholder.clone()
                                aria_label=name_label.clone()
                                value=create_name.read_only()
                                set_value=create_name.write_only()
                                on_change=bind_create_name
                                disabled=move || create_scope.get().is_none() || create_busy.get()
                                required=true
                            />
                            <Button
                                r#type="submit"
                                loading=move || create_busy.get()
                                disabled=move || mutation_gate.blocked() || create_scope.get().is_none()
                            >
                                {move || if create_busy.get() { creating_label.clone() } else { create_label.clone() }}
                            </Button>
                        </form>
                        <p class="mt-2 text-sm text-muted-foreground" aria-live="polite">
                            {move || draft_scope.get().bound().cloned().or_else(|| create_scope.get()).map(|scope| {
                                format!("{name_language_label}: {}", scope.locale)
                            })}
                        </p>
                    </section>
                }.into_any()
            } else {
                ().into_any()
            }}

            <Show when=move || feedback.get().is_some()>
                <Alert variant=AlertVariant::Success>
                    {move || feedback.get().unwrap_or_default()}
                </Alert>
            </Show>
            <Show when=move || error.get().is_some()>
                <Alert variant=AlertVariant::Destructive>
                    {move || error.get().unwrap_or_default()}
                </Alert>
            </Show>

            <Suspense fallback=move || view! { <div class="h-48 animate-pulse rounded-2xl bg-muted"></div> }>
                {move || {
                    let generation = auth_generation.get();
                    let current_tenant = tenant.get();
                    bootstrap.get().and_then(|(loaded, result)| {
                        // Keep the previous page during same-scope pagination,
                        // never across an auth transition or tenant change.
                        crate::core::catalog_scope_matches(
                            loaded.0, loaded.1.as_deref(), generation, current_tenant.as_deref(),
                        ).then_some(result).flatten()
                    }).map(|result| match result {
                        Ok(bootstrap) => view! {
                            <div class="space-y-6">
                                <RuntimeContext current_channel=bootstrap.current_channel />
                                {if is_landing_workspace {
                                    view! {
                                        <PolicyWorkbench
                                            policy_sets=bootstrap.policy_sets.clone()
                                            legacy_names=bootstrap.legacy_names.policy_sets.clone()
                                            exact_names=bootstrap.exact_names.policy_sets.clone()
                                            name_revisions=bootstrap.exact_names.policy_set_revisions.clone()
                                            edit_locale=bootstrap.exact_names.locale.clone()
                                            channels=bootstrap.channel_options.clone()
                                            oauth_apps=bootstrap.oauth_apps.clone()
                                            token=token.get()
                                            tenant=tenant.get()
                                            set_feedback=set_feedback
                                            set_error=set_error
                                            mutation_gate=mutation_gate
                                        />
                                        <CatalogPagination page=bootstrap.policy_page set_page=policy_page.write_only() policy=true />
                                    }.into_any()
                                } else {
                                    ().into_any()
                                }}
                                {if bootstrap.channels.is_empty() {
                                    view! {
                                        <div class="rounded-2xl border border-dashed border-border bg-card p-8 text-center text-sm text-muted-foreground">
                                            {empty_channels_label.clone()}
                                        </div>
                                    }.into_any()
                                } else {
                                    let selected_id = selected_channel_query.get();
                                    let catalog_rows = bootstrap.channels.clone();
                                    view! {
                                        <div class="space-y-4">
                                            {if is_landing_workspace {
                                                view! { <ChannelCatalogTable rows=catalog_rows tenant_locales=bootstrap.tenant_locales.clone()
                                                    tenant_default_locale=bootstrap.tenant_default_locale.clone()
                                                    token=token.get() tenant=tenant.get() mutation_gate=mutation_gate
                                                    set_feedback=set_feedback set_error=set_error /> }.into_any()
                                            } else { ().into_any() }}
                                            {bootstrap.channels.into_iter().filter(|channel| {
                                                !is_landing_workspace || selected_id.as_deref()==Some(channel.channel.id.as_str())
                                            }).map(|channel| {
                                                let legacy_name = bootstrap.legacy_names.channels.get(&channel.channel.id).cloned();
                                                let exact_name = bootstrap.exact_names.channels.get(&channel.channel.id).cloned();
                                                let name_revision = bootstrap.exact_names.channel_revisions.get(&channel.channel.id).cloned();
                                                view! {
                                                    <ChannelCard
                                                        channel=channel
                                                        legacy_name=legacy_name
                                                        exact_name=exact_name
                                                        name_revision=name_revision
                                                        edit_locale=bootstrap.exact_names.locale.clone()
                                                        section=section
                                                        oauth_apps=bootstrap.oauth_apps.clone()
                                                        token=token.get()
                                                        tenant=tenant.get()
                                                        set_feedback=set_feedback
                                                        set_error=set_error
                                                        mutation_gate=mutation_gate
                                                    />
                                                }
                                            }).collect_view()}
                                        </div>
                                    }.into_any()
                                }}
                                <CatalogPagination page=bootstrap.channel_page set_page=channel_page.write_only() />
                            </div>
                        }.into_any(),
                        Err(err) => view! {
                            <div class="rounded-2xl border border-destructive/30 bg-destructive/10 px-5 py-4 text-sm text-destructive">
                                <p>{format!("{}: {err}", load_bootstrap_error.clone())}</p>
                                <Button
                                    variant=rustok_ui_leptos::ButtonVariant::Outline
                                    class="mt-3"
                                    disabled=move || mutation_gate.busy.get() || !can_retry_catalog.get()
                                    on_click=Box::new(move || {
                                        if !mutation_gate.busy.get_untracked() && can_retry_catalog.get_untracked() {
                                            set_refresh_nonce.update(|nonce| *nonce += 1);
                                        }
                                    })
                                >
                                    {retry_catalog_label.get_value()}
                                </Button>
                            </div>
                        }.into_any(),
                    })
                }}
            </Suspense>
        </div>
    }
}

fn missing_name_notice(
    ui_locale: Option<&str>,
    editable_locale: &str,
    has_exact_name: bool,
    displayed_source: Option<&crate::model::ChannelNameDisplaySource>,
) -> Option<String> {
    use crate::core::MissingNameDisplay;
    let source =
        crate::core::missing_name_display(editable_locale, has_exact_name, displayed_source)?;
    let (key, fallback, args) = match source {
        MissingNameDisplay::Translation(source) => (
            "channel.nameFallback.translation",
            "The name is not translated in {locale}. The displayed name is from {source}.",
            rustok_ui_i18n::fluent_args!("locale" => editable_locale.to_owned(), "source" => source.to_owned()),
        ),
        MissingNameDisplay::Slug => (
            "channel.nameFallback.slug",
            "The name is not translated in {locale}. The identifier is shown instead.",
            rustok_ui_i18n::fluent_args!("locale" => editable_locale.to_owned()),
        ),
        MissingNameDisplay::Unspecified => (
            "channel.nameFallback.missing",
            "The name is not translated in {locale}. The displayed name is not an exact translation.",
            rustok_ui_i18n::fluent_args!("locale" => editable_locale.to_owned()),
        ),
    };
    Some(crate::i18n::format(ui_locale, key, Some(&args), fallback))
}

#[component]
fn OpenTranslationLink(
    target: Option<rustok_ui_core::translation_workflow_route::TranslationWorkflowSeed>,
) -> impl IntoView {
    let route = use_context::<UiRouteContext>().unwrap_or_default();
    let label = t(
        route.locale.as_deref(),
        "channel.name.openTranslation",
        "Open in Translation",
    );
    target.and_then(|target| target.admin_href(&route)).map(|href| view! {
        <a href=href class="basis-full text-sm text-primary underline-offset-4 hover:underline">{label}</a>
    })
}

#[component]
fn MissingNameNotice(text: Option<String>) -> impl IntoView {
    text.map(|text| view! {
        <p data-channel-name-fallback class="basis-full text-sm text-muted-foreground">{text}</p>
    })
}

#[component]
fn LegacyNameReview(
    name: Option<String>,
    set_draft: WriteSignal<String>,
    #[prop(into)] disabled: Signal<bool>,
) -> impl IntoView {
    let Some(name) = name else {
        return ().into_any();
    };
    let locale = use_context::<UiRouteContext>().unwrap_or_default().locale;
    let title = t(
        locale.as_deref(),
        "channel.legacyName.title",
        "Previous name (language unknown)",
    );
    let hint = t(
        locale.as_deref(),
        "channel.legacyName.hint",
        "Choose the admin language before saving. Copying only fills the field.",
    );
    let copy_label = t(locale.as_deref(), "channel.legacyName.copy", "Use as draft");
    let draft = name.clone();

    view! {
        <div class="basis-full rounded-lg border border-border bg-muted/40 p-3 text-sm">
            <dl class="space-y-1">
                <dt class="font-medium">{title}</dt>
                <dd class="break-words whitespace-pre-wrap">{name}</dd>
            </dl>
            <p class="mt-1 text-muted-foreground">{hint}</p>
            <Button
                r#type="button"
                variant=rustok_ui_leptos::ButtonVariant::Outline
                size=rustok_ui_leptos::Size::Sm
                class="mt-2"
                disabled=disabled
                on_click=Box::new(move || set_draft.set(draft.clone()))
            >
                {copy_label}
            </Button>
        </div>
    }
    .into_any()
}

#[component]
fn CatalogPagination(
    page: ChannelAdminPage,
    set_page: WriteSignal<u32>,
    #[prop(default = false)] policy: bool,
) -> impl IntoView {
    let locale = use_context::<UiRouteContext>().unwrap_or_default().locale;
    let state = admin_pagination(page);
    let nav_label = if policy {
        t(
            locale.as_deref(),
            "channel.pagination.policies",
            "Policy set pages",
        )
    } else {
        t(
            locale.as_deref(),
            "channel.pagination.channels",
            "Channel pages",
        )
    };
    let previous = state.previous_page();
    let next = state.next_page();
    if previous.is_none() && next.is_none() {
        return ().into_any();
    }
    let previous_label = t(locale.as_deref(), "channel.pagination.previous", "Previous");
    let next_label = t(locale.as_deref(), "channel.pagination.next", "Next");
    let label = crate::i18n::format(
        locale.as_deref(),
        "channel.pagination.page",
        Some(&rustok_ui_i18n::fluent_args!(
            "page" => state.page.to_string(),
            "total" => state.total_pages().unwrap_or(1).to_string()
        )),
        "Page {page} of {total}",
    );

    view! {
            <nav aria-label=nav_label.clone() class="flex items-center justify-between gap-3">
                <Button
                    disabled=previous.is_none()
                    on_click=Box::new(move || { if let Some(page) = previous { set_page.set(page.page); } })
                >
                    {previous_label.clone()}
                </Button>
                <span aria-live="polite" class="text-sm text-muted-foreground">{label.clone()}</span>
                <Button
                    disabled=next.is_none()
                    on_click=Box::new(move || { if let Some(page) = next { set_page.set(page.page); } })
                >
                    {next_label.clone()}
                </Button>
            </nav>
    }.into_any()
}

#[component]
fn InfoPill(label: String, value: String) -> impl IntoView {
    view! {
        <div class="rounded-xl border border-border bg-background px-4 py-3">
            <div class="text-xs font-medium uppercase tracking-wide text-muted-foreground">{label}</div>
            <div class="mt-1 text-sm font-medium text-card-foreground">{value}</div>
        </div>
    }
}

#[component]
fn EmptyState(title: String, body: String) -> impl IntoView {
    view! {
        <div class="rounded-lg border border-dashed border-border px-3 py-4 text-sm">
            <div class="font-medium text-card-foreground">{title}</div>
            <div class="mt-1 text-muted-foreground">{body}</div>
        </div>
    }
}

#[derive(Clone, Copy)]
pub(crate) struct PolicyRuleFormSignals {
    pub priority: RwSignal<i32>,
    pub is_active: RwSignal<bool>,
    pub action_channel_id: RwSignal<String>,
    pub host_equals: RwSignal<String>,
    pub host_suffix: RwSignal<String>,
    pub locale: RwSignal<String>,
    pub surface: RwSignal<String>,
    pub oauth_app_id: RwSignal<String>,
}

impl PolicyRuleFormSignals {
    pub fn snapshot(&self) -> PolicyRuleFormState {
        PolicyRuleFormState {
            priority: self.priority.get(),
            is_active: self.is_active.get(),
            action_channel_id: self.action_channel_id.get(),
            host_equals: self.host_equals.get(),
            host_suffix: self.host_suffix.get(),
            locale: self.locale.get(),
            surface: self.surface.get(),
            oauth_app_id: self.oauth_app_id.get(),
        }
    }

    pub fn apply(&self, state: &PolicyRuleFormState) {
        self.priority.set(state.priority);
        self.is_active.set(state.is_active);
        self.action_channel_id.set(state.action_channel_id.clone());
        self.host_equals.set(state.host_equals.clone());
        self.host_suffix.set(state.host_suffix.clone());
        self.locale.set(state.locale.clone());
        self.surface.set(state.surface.clone());
        self.oauth_app_id.set(state.oauth_app_id.clone());
    }
}

fn policy_rule_summary(
    rule: &crate::model::ChannelResolutionRuleRecord,
    channels: &[ChannelAdminOption],
) -> String {
    let action_channel = channels
        .iter()
        .find(|channel| channel.id == rule.action_channel_id)
        .map(|channel| channel.slug.clone())
        .unwrap_or_else(|| short_id(rule.action_channel_id.as_str()));
    let predicates = rule
        .definition
        .predicates
        .iter()
        .map(|predicate| match predicate {
            crate::model::ChannelResolutionPredicateRecord::HostEquals(value) => {
                format!("host = {value}")
            }
            crate::model::ChannelResolutionPredicateRecord::HostSuffix(value) => {
                format!("host suffix = {value}")
            }
            crate::model::ChannelResolutionPredicateRecord::OAuthAppEquals(value) => {
                format!("oauth app = {}", short_id(value.as_str()))
            }
            crate::model::ChannelResolutionPredicateRecord::SurfaceIs(value) => {
                format!("surface = {value}")
            }
            crate::model::ChannelResolutionPredicateRecord::LocaleEquals(value) => {
                format!("locale = {value}")
            }
        })
        .collect::<Vec<_>>()
        .join(" + ");

    format!("{predicates} -> {action_channel}")
}

fn short_id(value: &str) -> String {
    value.chars().take(8).collect()
}

fn optional_text(value: String) -> Option<String> {
    normalize_ui_text(value.as_str())
}

fn resolution_source_label(source: &ChannelResolutionSource, locale: Option<&str>) -> String {
    match source {
        ChannelResolutionSource::HeaderId => t(locale, "channel.source.headerId", "Header ID"),
        ChannelResolutionSource::HeaderSlug => {
            t(locale, "channel.source.headerSlug", "Header Slug")
        }
        ChannelResolutionSource::Query => t(locale, "channel.source.query", "Query"),
        ChannelResolutionSource::Host => t(locale, "channel.source.host", "Host"),
        ChannelResolutionSource::Policy => t(locale, "channel.source.policy", "Policy"),
        ChannelResolutionSource::Default => t(locale, "channel.source.default", "Default"),
    }
}

fn resolution_source_description(source: &ChannelResolutionSource, locale: Option<&str>) -> String {
    match source {
        ChannelResolutionSource::HeaderId => t(
            locale,
            "channel.sourceDescription.headerId",
            "The current request explicitly selected this channel through the X-Channel-ID header.",
        ),
        ChannelResolutionSource::HeaderSlug => t(
            locale,
            "channel.sourceDescription.headerSlug",
            "The current request explicitly selected this channel through the X-Channel-Slug header.",
        ),
        ChannelResolutionSource::Query => t(
            locale,
            "channel.sourceDescription.query",
            "The current request selected this channel through the query parameter fallback.",
        ),
        ChannelResolutionSource::Host => t(
            locale,
            "channel.sourceDescription.host",
            "The current request matched this channel through host-based target resolution.",
        ),
        ChannelResolutionSource::Policy => t(
            locale,
            "channel.sourceDescription.policy",
            "The current request matched a tenant-scoped typed channel resolution policy.",
        ),
        ChannelResolutionSource::Default => t(
            locale,
            "channel.sourceDescription.default",
            "No explicit channel selector matched, so the tenant's explicit default channel was used.",
        ),
    }
}

fn resolution_stage_label(stage: &ChannelResolutionStage, locale: Option<&str>) -> String {
    match stage {
        ChannelResolutionStage::HeaderId => t(locale, "channel.trace.stage.headerId", "Header ID"),
        ChannelResolutionStage::HeaderSlug => {
            t(locale, "channel.trace.stage.headerSlug", "Header Slug")
        }
        ChannelResolutionStage::Query => t(locale, "channel.trace.stage.query", "Query"),
        ChannelResolutionStage::Host => t(locale, "channel.trace.stage.host", "Host"),
        ChannelResolutionStage::Policy => t(locale, "channel.trace.stage.policy", "Policy"),
        ChannelResolutionStage::Default => t(locale, "channel.trace.stage.default", "Default"),
    }
}

fn resolution_outcome_label(outcome: &ChannelResolutionOutcome, locale: Option<&str>) -> String {
    match outcome {
        ChannelResolutionOutcome::Matched => t(locale, "channel.trace.outcome.matched", "Matched"),
        ChannelResolutionOutcome::Miss => t(locale, "channel.trace.outcome.miss", "Miss"),
        ChannelResolutionOutcome::Rejected => {
            t(locale, "channel.trace.outcome.rejected", "Rejected")
        }
    }
}

fn resolution_outcome_badge_class(outcome: &ChannelResolutionOutcome) -> &'static str {
    match outcome {
        ChannelResolutionOutcome::Matched => {
            "inline-flex items-center rounded-full border border-emerald-200 dark:border-emerald-800 bg-emerald-50 dark:bg-emerald-950 px-2 py-1 font-medium text-emerald-700 dark:text-emerald-300"
        }
        ChannelResolutionOutcome::Miss => {
            "inline-flex items-center rounded-full border border-amber-200 dark:border-amber-800 bg-amber-50 dark:bg-amber-950 px-2 py-1 font-medium text-amber-700 dark:text-amber-300"
        }
        ChannelResolutionOutcome::Rejected => {
            "inline-flex items-center rounded-full border border-rose-200 dark:border-rose-800 bg-rose-50 dark:bg-rose-950 px-2 py-1 font-medium text-rose-700 dark:text-rose-300"
        }
    }
}

/// One row per Channel; complex lifecycle/target/application settings are
/// opened using the existing URL-selected Channel card below the grid.
#[component]
fn ChannelCatalogTable(
    rows: Vec<crate::model::ChannelDetail>,
    tenant_locales: Vec<String>,
    tenant_default_locale: String,
    token: Option<String>,
    tenant: Option<String>,
    mutation_gate: MutationGate,
    set_feedback: WriteSignal<Option<String>>,
    set_error: WriteSignal<Option<String>>,
) -> impl IntoView {
    use crate::model::ChannelDetail;
    use rustok_grid_leptos::{DataGrid, GridColumnDef};
    let locale = use_context::<UiRouteContext>().unwrap_or_default().locale;
    let label = |key, fallback| t(locale.as_deref(), key, fallback);
    let columns = vec![
        GridColumnDef::new("name", label("channel.card.nameLabel", "Channel name"))
            .not_sortable()
            .not_filterable(),
        GridColumnDef::new("slug", label("channel.create.slugLabel", "Slug"))
            .not_sortable()
            .not_filterable(),
        GridColumnDef::new("targets", label("channel.targets.title", "Targets"))
            .not_sortable()
            .not_filterable(),
        GridColumnDef::new(
            "languages",
            label("channel.languages.title", "Publication languages"),
        )
        .not_sortable()
        .not_filterable(),
        GridColumnDef::new(
            "default_language",
            label("channel.languages.default", "Default language"),
        )
        .not_sortable()
        .not_filterable(),
        GridColumnDef::new("status", label("channel.table.status", "Status"))
            .not_sortable()
            .not_filterable(),
        GridColumnDef::actions("actions", label("channel.table.actions", "Actions")),
    ];
    let aria = label("channel.title", "Channels");
    let locale = StoredValue::new(locale);
    let languages = StoredValue::new(tenant_locales);
    let default_locale = StoredValue::new(tenant_default_locale);
    let token = StoredValue::new(token);
    let tenant = StoredValue::new(tenant);
    let writer = StoredValue::new(use_route_query_writer());
    let renderer = Callback::new(move |(detail, column): (ChannelDetail, String)| {
        let locale = locale.get_value();
        let record = detail.channel;
        let configuration =
            rustok_channel_ports::ChannelLocaleConfiguration::from_settings(&record.settings);
        match column.as_str() {
            "name" => record.name.into_any(),
            "slug" => record.slug.into_any(),
            "targets" => detail.targets.into_iter().map(|target| target.value).collect::<Vec<_>>().join(", ").into_any(),
            "languages" => match configuration {
                Ok(configuration) => view! {
                    <channel_card::ChannelLanguageEditor channel_id=record.id configuration=configuration
                        tenant_locales=languages.get_value() tenant_default_locale=default_locale.get_value()
                        token=token.get_value() tenant=tenant.get_value() set_feedback=set_feedback set_error=set_error mutation_gate=mutation_gate />
                }.into_any(),
                Err(_) => t(locale.as_deref(), "channel.languages.invalid", "Invalid language policy").into_any()
            },
            "default_language" => match configuration {
                Ok(configuration) => {
                    let configured = configuration.policy.as_ref().map(|policy| policy.default_locale.as_str().to_owned());
                    let effective = rustok_api::TenantLocale::new(default_locale.get_value()).ok().and_then(|default| {
                        let allowed = languages.get_value().into_iter().filter_map(|locale| rustok_api::TenantLocale::new(locale).ok()).collect::<Vec<_>>();
                        configuration.effective(&allowed, &default).ok()
                    });
                    match effective {
                        Some(policy) => policy.default_locale.into_inner().into_any(),
                        None => format!("{} ({})", configured.unwrap_or_default(), t(locale.as_deref(), "channel.languages.unavailable","Unavailable")).into_any()
                    }
                },
                Err(_) => "-".into_any(),
            },
            "status" => {
                let state = if record.is_active { t(locale.as_deref(), "channel.card.statusActive", "Active") } else { t(locale.as_deref(), "channel.card.statusInactive", "Inactive") };
                if record.is_default { format!("{} · {}",state,t(locale.as_deref(),"channel.card.default","Default")).into_any() } else { state.into_any() }
            },
            "actions" => {
                let id = record.id;
                view! { <Button disabled=move || mutation_gate.blocked() on_click=Box::new(move || {
                    writer.get_value().replace_value(AdminQueryKey::ChannelId.as_str(), id.clone());
                })>{t(locale.as_deref(), "common.edit", "Edit")}</Button> }.into_any()
            },
            _ => ().into_any(),
        }
    });
    view! {
        <DataGrid columns=columns data=RwSignal::new(rows).into()
            key_fn=|row:&crate::model::ChannelDetail| row.channel.id.clone()
            cell_renderer=renderer show_pagination=false allow_infinite_scroll=false aria_label=aria />
    }
}
