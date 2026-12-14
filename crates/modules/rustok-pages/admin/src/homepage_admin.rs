use leptos::{prelude::*, task::spawn_local};
use rustok_auth_ui::ui::leptos::hooks::{use_auth, use_current_user, use_tenant, use_token};
use rustok_ui_leptos::{Button, ButtonVariant, Input, Select, SelectOption};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    access::effective_permissions_grant,
    i18n::t,
    model::{HomepageAssignmentInput, HomepageWorkspace},
    transport,
};

const CHANNEL_DEFAULT: &str = "channel-default";

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(super) struct Session {
    pub(super) tenant: String,
    generation: u64,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(super) struct Scope {
    pub(super) session: Session,
    pub(super) channel: Uuid,
    pub(super) target: Option<Uuid>,
}

fn section_label(locale: &str, key: &str) -> Option<String> {
    let (message, fallback) = match key {
        "site" => ("pages-homepages-site", "Website home"),
        "shop" => ("pages-homepages-shop", "Shop home"),
        "blog" => ("pages-homepages-blog", "Blog home"),
        "forum" => ("pages-homepages-forum", "Forum home"),
        "category" => ("pages-homepages-category", "Shop category layout"),
        _ => return None,
    };
    Some(t(Some(locale), message, fallback))
}

fn workspace_matches(workspace: &HomepageWorkspace, scope: &Scope) -> bool {
    workspace.channel_id == scope.channel
        && workspace.target_id == scope.target
        && workspace.revision >= 0
}

#[component]
pub(crate) fn HomepageAdmin(locale: String) -> impl IntoView {
    let labels = StoredValue::new(locale.clone());
    let text = move |key, fallback| labels.with_value(|locale| t(Some(locale), key, fallback));
    let auth = use_auth();
    let token = use_token();
    let tenant = use_tenant();
    let user = use_current_user();
    let session = Signal::derive(move || {
        let auth_scope = auth.client_scope();
        Some(Session {
            generation: auth_scope.is_ready().then_some(auth_scope.generation)?,
            tenant: tenant.get()?,
        })
    });
    let can_edit = Signal::derive(move || user.get().is_some_and(|user| {
        effective_permissions_grant(&user.permissions, "pages:manage")
    }));
    let (channel, set_channel) = signal(String::new());
    let (target, set_target) = signal(CHANNEL_DEFAULT.to_string());
    let busy = RwSignal::new(false);
    let refresh = RwSignal::new(0_u64);
    let routing_refresh = RwSignal::new(0_u64);
    let acknowledged = RwSignal::new(None::<(Scope, HomepageWorkspace)>);
    let channels = Resource::new(
        move || (session.get(), token.get()),
        |(session, token)| async move {
            let session = session?;
            let result = transport::fetch_homepage_channels(token, Some(session.tenant.clone()))
                .await.map_err(|_| ());
            Some((session, result))
        },
    );
    let admitted_channels = Signal::derive(move || {
        let expected = session.get()?;
        let (read_session, result) = channels.get()??;
        (read_session == expected).then_some(result)
    });
    let selected_channel = Signal::derive(move || {
        let rows = admitted_channels.get()?.ok()?;
        let requested = channel.get();
        if requested.is_empty() && rows.len() == 1 {
            return rows.into_iter().next();
        }
        let requested = Uuid::parse_str(&requested).ok()?;
        rows.into_iter().find(|row| row.id == requested)
    });
    let can_edit_target = Signal::derive(move || {
        let raw = target.get();
        if raw == CHANNEL_DEFAULT {
            return selected_channel.get().is_some();
        }
        Uuid::parse_str(raw.as_str()).ok().is_some_and(|id| selected_channel.get().is_some_and(|channel| {
            channel.targets.iter().any(|target| target.id == id && target.supports_pages)
        }))
    });
    let scope = Signal::derive(move || {
        let channel = selected_channel.get()?;
        let raw_target = target.get();
        let target = if raw_target == CHANNEL_DEFAULT {
            None
        } else {
            let id = Uuid::parse_str(&raw_target).ok()?;
            channel.targets.iter().find(|target| target.id == id)?;
            Some(id)
        };
        Some(Scope { session: session.get()?, channel: channel.id, target })
    });
    let workspace = Resource::new(
        move || (scope.get(), token.get(), refresh.get()),
        |(scope, token, epoch)| async move {
            let scope = scope?;
            let result = transport::fetch_homepage_workspace(
                token, Some(scope.session.tenant.clone()), scope.channel, scope.target,
            )
            .await
            .ok()
            .filter(|workspace| workspace_matches(workspace, &scope))
            .ok_or(());
            Some((scope, epoch, result))
        },
    );
    let warning = RwSignal::new(None::<(Scope, bool)>);
    // An uncertain command retires the observed revision until the operator
    // explicitly reloads; it is never retried against a stale workspace.
    let reconcile = RwSignal::new(None::<(Scope, u64)>);
    let last_edited = RwSignal::new(None::<(Scope, String, String)>);
    let reload = move || {
        acknowledged.set(None);
        warning.set(None);
        refresh.update(|epoch| *epoch = epoch.wrapping_add(1));
    };
    let heading = text("pages-homepages-title", "Homepages");
    let description = text("pages-homepages-help", "Choose a channel and a delivery target. Empty targets inherit only that channel’s default.");
    let channel_label = text("pages-homepages-channel", "Channel");
    let target_label = text("pages-homepages-target", "Delivery target");
    let default_label = text("pages-homepages-default", "Channel default");
    let unsupported = text("pages-homepages-unsupported", "Pages unavailable");
    let fallback = text("pages-homepages-loading", "Loading…");
    let workspace_loading = fallback.clone();

    view! {
        <section class="space-y-4 rounded-lg border border-border bg-card p-4">
            <h2 class="text-lg font-semibold text-card-foreground">{heading}</h2>
            <p class="text-sm text-muted-foreground">{description}</p>
            <Suspense fallback=move || view! { <p role="status">{fallback.clone()}</p> }>
                {move || match admitted_channels.get() {
                    Some(Err(())) => view! {
                        <p role="alert">{text("pages-homepages-read-error", "Homepages could not be loaded.")}</p>
                    }.into_any(),
                    Some(Ok(rows)) if rows.is_empty() => view! {
                        <p>{text("pages-homepages-no-channels", "No active channels with Pages are available.")}</p>
                    }.into_any(),
                    Some(Ok(rows)) => {
                        let show_channel_picker = rows.len() != 1 || selected_channel.get().is_none();
                        let target_label = target_label.clone();
                        let channel_label = channel_label.clone();
                        view! {
                            <div class="grid gap-3 sm:grid-cols-2">
                                <Show when=move || show_channel_picker>
                                <div class="space-y-1">
                                    <label for="pages-homepage-channel">{channel_label.clone()}</label>
                                    <Select
                                        id="pages-homepage-channel"
                                        value=channel
                                        placeholder=channel_label.clone()
                                        disabled=Signal::derive(move || busy.get())
                                        options=Signal::derive(move || admitted_channels.get()
                                            .and_then(Result::ok).unwrap_or_default().into_iter()
                                            .map(|row| SelectOption::new(row.id.to_string(), format!("{} ({})", row.name, row.slug)))
                                            .collect())
                                        on_change=Callback::new(move |id| {
                                            set_channel.set(id);
                                            set_target.set(CHANNEL_DEFAULT.to_string());
                                            warning.set(None);
                                            acknowledged.set(None);
                                        })
                                    />
                                </div>
                                </Show>
                                <div class="space-y-1">
                                    <label for="pages-homepage-target">{target_label}</label>
                                    <Select
                                        id="pages-homepage-target"
                                        value=target
                                        disabled=Signal::derive(move || busy.get() || selected_channel.get().is_none())
                                        options=Signal::derive({
                                            let default_label = default_label.clone();
                                            let unsupported = unsupported.clone();
                                            move || {
                                                let mut options = vec![SelectOption::new(CHANNEL_DEFAULT, default_label.clone())];
                                                if let Some(row) = selected_channel.get() {
                                                    options.extend(row.targets.into_iter().map(|target| {
                                                        let kind = if target.is_web { "Web".to_owned() } else { target.target_type };
                                                        let label = format!("{} ({kind})", target.label);
                                                        let key = target.id.to_string();
                                                        if target.supports_pages { SelectOption::new(key, label) }
                                                        else { SelectOption::new(key, format!("{label} · {unsupported}")) }
                                                    }));
                                                }
                                                options
                                            }
                                        })
                                        on_change=Callback::new(move |id| {
                                            set_target.set(id);
                                            warning.set(None);
                                            acknowledged.set(None);
                                        })
                                    />
                                </div>
                            </div>
                        }.into_any()
                    }
                    None => ().into_any(),
                }}
            </Suspense>
            <Suspense fallback=move || view! { <p role="status">{workspace_loading.clone()}</p> }>
                {move || {
                    let Some(current) = scope.get() else { return ().into_any() };
                    let server = workspace.get().flatten()
                        .filter(|(observed, epoch, _)| observed == &current && *epoch == refresh.get());
                    let snapshot = acknowledged.get()
                        .filter(|(owner, _)| owner == &current)
                        .map(|(_, data)| Ok(data))
                        .or_else(|| server.map(|(_, _, result)| result));
                    let Some(snapshot) = snapshot else { return ().into_any() };
                    let Ok(snapshot) = snapshot else {
                        return view! {
                            <div class="space-y-2">
                                <p role="alert">{text("pages-homepages-read-error", "Homepages could not be loaded.")}</p>
                                <Button variant=ButtonVariant::Outline on_click=Box::new(reload)>
                                    {text("pages-homepages-reload", "Reload")}
                                </Button>
                            </div>
                        }.into_any();
                    };
                    let previous_slot = last_edited.get_untracked()
                        .filter(|(owner, _, _)| owner == &current)
                        .map(|(_, locale, section)| (locale, section));
                    let expected = StoredValue::new(current);
                    let blocked = move || reconcile.get().is_some_and(|(owner, required)| {
                        owner == expected.get_value() && refresh.get() < required
                    });
                    let on_save = Callback::new(move |input: HomepageAssignmentInput| {
                        let expected = expected.get_value();
                        if busy.get_untracked() || !can_edit.get_untracked() || !can_edit_target.get_untracked()
                            || scope.get_untracked().as_ref() != Some(&expected)
                            || reconcile.get_untracked().is_some_and(|(owner, required)| {
                                owner == expected && refresh.get_untracked() < required
                            })
                        {
                            return;
                        }
                        let requested_page = input.page_id;
                        let requested_locale = input.locale.clone();
                        let requested_section = input.section.clone();
                        let revision = input.expected_revision;
                        let token = token.get_untracked();
                        busy.set(true);
                        warning.set(None);
                        spawn_local(async move {
                            let saved = transport::save_homepage_assignment(token, Some(expected.session.tenant.clone()), input).await;
                            if scope.try_get_untracked().flatten().as_ref() != Some(&expected) {
                                let _ = busy.try_set(false);
                                return;
                            }
                            busy.set(false);
                            match saved {
                                Ok(snapshot) if workspace_matches(&snapshot, &expected)
                                    && snapshot.revision >= revision
                                    && snapshot.assignments.iter().find(|assignment| {
                                        assignment.locale == requested_locale && assignment.section == requested_section
                                    }).and_then(|assignment| assignment.page_id) == requested_page =>
                                {
                                    last_edited.set(Some((expected.clone(), requested_locale, requested_section)));
                                    acknowledged.set(Some((expected.clone(), snapshot)));
                                    warning.set(Some((expected, true)));
                                    routing_refresh.update(|epoch| *epoch = epoch.wrapping_add(1));
                                }
                                _ => {
                                    reconcile.set(Some((expected.clone(), refresh.get_untracked().wrapping_add(1))));
                                    routing_refresh.update(|epoch| *epoch = epoch.wrapping_add(1));
                                    warning.set(Some((expected, false)));
                                }
                            }
                        });
                    });
                    view! {
                        <AssignmentEditor
                            snapshot
                            locale=labels.get_value()
                            previous_slot=previous_slot
                            disabled=Signal::derive(move || busy.get() || !can_edit.get() || !can_edit_target.get() || blocked())
                            on_save
                        />
                    }.into_any()
                }}
            </Suspense>
            {move || {
                let selected = scope.get()?;
                let channel = selected_channel.get()?;
                let is_web = match selected.target {
                    Some(id) => channel.targets.iter().any(|target| target.id == id && target.is_web),
                    None => channel.targets.iter().any(|target| target.is_web),
                };
                is_web.then(|| view! {
                    <crate::homepage_web_routing::HomepageWebRoutingAdmin
                        scope=selected current_scope=scope locale=labels.get_value()
                        token busy refresh=routing_refresh on_revision_changed=Callback::new(move |()| reload())
                    />
                })
            }}
            {move || warning.get().filter(|(owner, _)| scope.get().as_ref() == Some(owner)).map(|(_, saved)| {
                if saved {
                    view! { <p role="status">{text("pages-homepages-saved", "Assignment saved.")}</p> }.into_any()
                } else {
                    view! {
                        <div class="space-y-2">
                            <p role="alert">{text("pages-homepages-save-error", "The save was not confirmed. Reload the current assignments before trying again.")}</p>
                            <Button variant=ButtonVariant::Outline on_click=Box::new(reload)>
                                {text("pages-homepages-reload", "Reload")}
                            </Button>
                        </div>
                    }.into_any()
                }
            })}
        </section>
    }
}

#[component]
fn AssignmentEditor(
    snapshot: HomepageWorkspace,
    locale: String,
    #[prop(optional_no_strip)] previous_slot: Option<(String, String)>,
    disabled: Signal<bool>,
    on_save: Callback<HomepageAssignmentInput>,
) -> impl IntoView {
    let text = |key, fallback| t(Some(&locale), key, fallback);
    let locales: Vec<_> = snapshot.locales.iter().map(|value| SelectOption::new(value, value)).collect();
    let sections: Vec<_> = snapshot.sections.iter().filter_map(|section| {
        section_label(&locale, &section.key).map(|label| SelectOption::new(&section.key, label))
    }).collect();
    if locales.is_empty() || sections.is_empty() {
        return view! {
            <p>{text("pages-homepages-no-slots", "No languages or homepage sections are available for this scope.")}</p>
        }.into_any();
    }
    let initial_locale = previous_slot.as_ref().map(|(locale, _)| locale)
        .filter(|locale| locales.iter().any(|option| &option.value == *locale))
        .cloned().unwrap_or_else(|| locales[0].value.clone());
    let initial_section = previous_slot.as_ref().map(|(_, section)| section)
        .filter(|section| sections.iter().any(|option| &option.value == *section))
        .cloned().unwrap_or_else(|| sections[0].value.clone());
    let initial_page = snapshot.assignments.iter()
        .find(|row| row.locale == initial_locale && row.section == initial_section)
        .and_then(|row| row.page_id)
        .map(|page| page.to_string()).unwrap_or_default();
    let (active_locale, set_locale) = signal(initial_locale);
    let (active_section, set_section) = signal(initial_section);
    let (page, set_page) = signal(initial_page);
    let snapshot = StoredValue::new(snapshot);
    let selected_assignment = Signal::derive(move || snapshot.with_value(|snapshot| {
        let locale = active_locale.get();
        let section = active_section.get();
        snapshot.assignments.iter().find(|assignment| {
            assignment.locale == locale && assignment.section == section
        }).cloned()
    }));
    let explicit = Signal::derive(move || selected_assignment.get().and_then(|row| row.page_id));
    let inherited = Signal::derive(move || selected_assignment.get().and_then(|row| row.inherited_page_id));
    Effect::new(move |_| set_page.set(explicit.get().map(|page| page.to_string()).unwrap_or_default()));
    let candidate = Signal::derive(move || {
        let raw = page.get();
        let trimmed = raw.trim();
        if trimmed.is_empty() { Ok(None) }
        else { Uuid::parse_str(trimmed).ok().filter(|id| !id.is_nil()).map(Some).ok_or(()) }
    });
    let invalid = Signal::derive(move || candidate.get().is_err());
    let current_label = text("pages-homepages-explicit", "Assigned page");
    let inherited_label = text("pages-homepages-inherited", "Inherited page");
    let default_label = text("pages-homepages-built-in", "Built-in layout");
    let locale_label = text("pages-homepages-locale", "Language");
    let section_label = text("pages-homepages-section", "Section");
    let page_label = text("pages-homepages-page", "Published page UUID");
    let empty_help = if snapshot.with_value(|snapshot| snapshot.target_id.is_some()) {
        text("pages-homepages-inheritance", "Leave blank to inherit this channel’s default.")
    } else {
        text("pages-homepages-built-in-help", "Leave blank to use the built-in layout.")
    };
    view! {
        <div class="space-y-3">
            <div class="grid gap-3 sm:grid-cols-2">
                <div class="space-y-1">
                    <label for="pages-homepage-locale">{locale_label}</label>
                    <Select id="pages-homepage-locale" options=Signal::derive(move || locales.clone())
                        value=active_locale set_value=set_locale />
                </div>
                <div class="space-y-1">
                    <label for="pages-homepage-section">{section_label}</label>
                    <Select id="pages-homepage-section" options=Signal::derive(move || sections.clone())
                        value=active_section set_value=set_section />
                </div>
            </div>
            <p class="text-sm text-muted-foreground">
                {move || match (explicit.get(), inherited.get()) {
                    (Some(id), _) => format!("{current_label}: {id}"),
                    (None, Some(id)) => format!("{inherited_label}: {id}"),
                    (None, None) => default_label.clone(),
                }}
            </p>
            <label for="pages-homepage-page">{page_label}</label>
            <Input id="pages-homepage-page" value=page set_value=set_page disabled=disabled invalid=invalid
                described_by="pages-homepage-page-help" render_value=true />
            <p id="pages-homepage-page-help" class="text-sm text-muted-foreground">{empty_help}</p>
            <Show when=move || invalid.get()>
                <p role="status">{text("pages-homepages-invalid", "Enter a valid page UUID, or leave the field blank.")}</p>
            </Show>
            <Button
                disabled=Signal::derive(move || disabled.get()
                    || !candidate.get().is_ok_and(|page| page != explicit.get()))
                on_click=Box::new(move || {
                    if disabled.get_untracked() { return; }
                    let Ok(page_id) = candidate.get_untracked() else { return };
                    if page_id == explicit.get_untracked() { return; }
                    let input = snapshot.with_value(|snapshot| HomepageAssignmentInput {
                        channel_id: snapshot.channel_id,
                        target_id: snapshot.target_id,
                        expected_revision: snapshot.revision,
                        locale: active_locale.get_untracked(),
                        section: active_section.get_untracked(),
                        page_id,
                    });
                    on_save.run(input);
                })
            >{text("pages-homepages-save", "Save assignment")}</Button>
        </div>
    }.into_any()
}
