use super::*;
use rustok_ui_leptos::{Button, Checkbox, Input};

#[component]
pub(super) fn PolicyWorkbench(
    policy_sets: Vec<ChannelResolutionPolicySetDetail>,
    legacy_names: std::collections::BTreeMap<String, String>,
    exact_names: std::collections::BTreeMap<String, String>,
    name_revisions: std::collections::BTreeMap<String, String>,
    edit_locale: String,
    channels: Vec<ChannelAdminOption>,
    oauth_apps: Vec<crate::model::AvailableOauthAppItem>,
    token: Option<String>,
    tenant: Option<String>,
    set_feedback: WriteSignal<Option<String>>,
    set_error: WriteSignal<Option<String>>,
    mutation_gate: MutationGate,
) -> impl IntoView {
    let ui_locale = use_context::<UiRouteContext>().unwrap_or_default().locale;
    let create_slug = RwSignal::new(String::new());
    let create_name = RwSignal::new(String::new());
    let create_is_active = RwSignal::new(policy_sets.is_empty());
    let create_busy = RwSignal::new(false);
    let section_title = t(
        ui_locale.as_deref(),
        "channel.policies.title",
        "Resolution Policies",
    );
    let section_subtitle = t(
        ui_locale.as_deref(),
        "channel.policies.subtitle",
        "Tenant-scoped typed rules run after built-in host resolution and before the explicit default channel.",
    );
    let empty_title = t(
        ui_locale.as_deref(),
        "channel.policies.emptyTitle",
        "No policy sets yet.",
    );
    let empty_body = t(
        ui_locale.as_deref(),
        "channel.policies.emptyBody",
        "Create the first policy set when channel selection should depend on locale, OAuth app, or richer host matching instead of only explicit selectors and host targets.",
    );
    let policy_query_writer = use_route_query_writer();
    let create_policy_ctx = StoredValue::new((
        token.clone(),
        tenant.clone(),
        ui_locale.clone(),
        edit_locale.clone(),
    ));
    let create_can_write = !edit_locale.is_empty();
    let name_language_label = t(
        ui_locale.as_deref(),
        "channel.nameLanguage",
        "Name language",
    );
    let create_language_label =
        create_can_write.then(|| format!("{name_language_label}: {edit_locale}"));

    let on_create = move |ev: SubmitEvent| {
        ev.prevent_default();
        if !create_can_write || create_busy.get_untracked() {
            return;
        }
        let Some(mutation) = mutation_gate.begin(create_busy) else {
            return;
        };
        set_feedback.set(None);
        set_error.set(None);
        let (token, tenant, ui_locale, expected_name_locale) = create_policy_ctx.get_value();
        let policy_query_writer = policy_query_writer.clone();
        let payload = CreateResolutionPolicySetPayload {
            slug: create_slug.get_untracked(),
            name: create_name.get_untracked(),
            is_active: create_is_active.get_untracked(),
            expected_name_locale: Some(expected_name_locale),
        };

        spawn_local({
            async move {
                if !mutation.can_publish() {
                    return;
                }
                let result = transport::create_resolution_policy_set(
                    token,
                    tenant,
                    &payload,
                )
                .await;

                if !mutation.can_publish() {

                    return;

                }

                match result {
                    Ok(policy_set) => {
                        set_feedback.set(Some(
                            crate::i18n::format(
                                ui_locale.as_deref(),
                                "channel.policies.feedback.created",
                                Some(&rustok_ui_i18n::fluent_args!("slug" => policy_set.slug.to_string())),
                                "Policy set `{slug}` created.",
                            ),
                        ));
                        create_slug.set(String::new());
                        create_name.set(String::new());
                        create_is_active.set(false);
                        policy_query_writer.update(
                            vec![
                                (
                                    AdminQueryKey::PolicySetId.as_str().to_string(),
                                    Some(policy_set.id),
                                ),
                                (AdminQueryKey::PolicyRuleId.as_str().to_string(), None),
                            ],
                            true,
                        );
                    }
                    Err(err) => set_error.set(Some(err.to_string())),
                }
            }
        });
    };

    view! {
        <section class="rounded-2xl border border-border bg-card p-6 shadow-sm">
            <div class="space-y-1">
                <h2 class="text-lg font-semibold text-card-foreground">{section_title}</h2>
                <p class="text-sm text-muted-foreground">{section_subtitle}</p>
            </div>

            <div class="mt-5 space-y-4">
                {if policy_sets.is_empty() {
                    view! {
                        <EmptyState title=empty_title body=empty_body />
                    }.into_any()
                } else {
                    view! {
                        <div class="space-y-4">
                            {policy_sets.into_iter().map(|policy_set| {
                                let legacy_name = legacy_names.get(&policy_set.policy_set.id).cloned();
                                let exact_name = exact_names.get(&policy_set.policy_set.id).cloned();
                                let name_revision = name_revisions.get(&policy_set.policy_set.id).cloned();
                                view! {
                                    <PolicySetCard
                                        policy_set=policy_set
                                        legacy_name=legacy_name
                                        exact_name=exact_name
                                        name_revision=name_revision
                                        edit_locale=edit_locale.clone()
                                        channels=channels.clone()
                                        oauth_apps=oauth_apps.clone()
                                        token=token.clone()
                                        tenant=tenant.clone()
                                        set_feedback=set_feedback
                                        set_error=set_error
                                        mutation_gate=mutation_gate
                                    />
                                }
                            }).collect_view()}
                        </div>
                    }.into_any()
                }}
            </div>

            <form class="mt-6 grid gap-3 rounded-xl border border-border bg-background p-4 lg:grid-cols-[1fr_1fr_auto_auto]" on:submit=on_create>
                <Input
                    aria_label=t(ui_locale.as_deref(), "channel.policies.slugPlaceholder", "policy slug")
                    placeholder=t(ui_locale.as_deref(), "channel.policies.slugPlaceholder", "policy slug")
                    value=create_slug.read_only()
                    set_value=create_slug.write_only()
                    disabled=move || mutation_gate.blocked()
                />
                <Input
                    aria_label=t(ui_locale.as_deref(), "channel.policies.namePlaceholder", "policy set name")
                    placeholder=t(ui_locale.as_deref(), "channel.policies.namePlaceholder", "policy set name")
                    value=create_name.read_only()
                    set_value=create_name.write_only()
                    disabled=move || !create_can_write || create_busy.get()
                    required=true
                />
                <label class="flex items-center gap-2 text-sm text-muted-foreground">
                    <Checkbox
                        checked=create_is_active.read_only()
                        set_checked=create_is_active.write_only()
                    />
                    {t(ui_locale.as_deref(), "channel.policies.active", "Activate now")}
                </label>
                <Button r#type="submit" disabled=move || !create_can_write || mutation_gate.blocked()>
                    {move || if create_busy.get() {
                        t(ui_locale.as_deref(), "channel.policies.creating", "Creating...")
                    } else {
                        t(ui_locale.as_deref(), "channel.policies.create", "Create Policy Set")
                    }}
                </Button>
            </form>
            <p class="mt-2 text-sm text-muted-foreground">{create_language_label}</p>
        </section>
    }
}
