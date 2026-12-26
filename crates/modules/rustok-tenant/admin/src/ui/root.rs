use leptos::{prelude::*, task::spawn_local};
use rustok_auth_ui::ui::leptos::hooks::use_auth;
use rustok_ui_leptos::{Button, Input};
use std::collections::HashMap;
use uuid::Uuid;

use crate::{
    i18n::t,
    model::{ChangeGrant, CreateTenant, InitialAdmin, RootRuntimeProfile},
    transport::root::RootAccess,
};

#[derive(Clone)]
enum Command {
    Provision(CreateTenant),
    SetActive(Uuid, bool),
    Grant(Uuid, String, ChangeGrant),
}

#[component]
pub(super) fn RootWorkspace(locale: Option<String>) -> impl IntoView {
    let auth = StoredValue::new(use_auth());
    let role_scope = Memo::new(move |_| {
        auth.with_value(|auth| {
            let scope = auth.client_scope();
            scope.is_ready().then_some(scope.generation)
        })
    });
    let access = move || {
        auth.with_value(|auth| {
            Some(RootAccess {
                token: auth.get_token()?,
                tenant: auth.get_tenant()?,
            })
        })
    };
    let page_number = RwSignal::new(1_u64);
    let revision = RwSignal::new(0_u64);
    let selection = RwSignal::new(None::<Uuid>);
    let pending = RwSignal::new(false);
    let retry = RwSignal::new(None::<Command>);
    let error = RwSignal::new(None::<String>);
    let blocked = Signal::derive(move || pending.get() || retry.with(Option::is_some));
    let name = RwSignal::new(String::new());
    let slug = RwSignal::new(String::new());
    let domain = RwSignal::new(String::new());
    let admin_name = RwSignal::new(String::new());
    let admin_email = RwSignal::new(String::new());
    let admin_password = RwSignal::new(String::new());
    let reset_form = move || {
        for field in [name, slug, domain, admin_name, admin_email, admin_password] {
            field.set(String::new());
        }
    };

    let page = LocalResource::new(move || {
        let source = (role_scope.get(), page_number.get(), revision.get());
        async move {
            source.0?;
            Some((source, access()?.page(source.1).await))
        }
    });
    let assignment_list = LocalResource::new(move || {
        let source = (role_scope.get(), selection.get(), revision.get());
        async move {
            source.0?;
            Some((source, access()?.assignments(source.1?).await))
        }
    });

    Effect::new(move |_| {
        role_scope.track();
        page_number.set(1);
        selection.set(None);
        pending.set(false);
        retry.set(None);
        error.set(None);
        reset_form();
    });

    let submit = Callback::new(move |command: Command| {
        let Some(scope) = role_scope.get_untracked() else {
            return;
        };
        let Some(access) = access() else { return };
        if pending.get_untracked() {
            return;
        }
        pending.set(true);
        error.set(None);
        if matches!(&command, Command::Grant(_, _, _)) {
            retry.set(Some(command.clone()));
        }

        spawn_local(async move {
            let was_provisioning = matches!(&command, Command::Provision(_));
            let result = match command {
                Command::Provision(input) => access.provision(&input).await,
                Command::SetActive(id, active) => access.set_active(id, active).await,
                Command::Grant(id, slug, input) => access.set_grant(id, &slug, &input).await,
            };
            if role_scope.try_get_untracked() != Some(Some(scope)) {
                return;
            }
            pending.set(false);
            match result {
                Ok(()) => {
                    if was_provisioning {
                        reset_form();
                    }
                    retry.set(None);
                    revision.update(|value| *value = value.wrapping_add(1));
                }
                Err(failure) => {
                    error.set(Some(failure.message));
                    if retry.with_untracked(Option::is_none)
                        || matches!(failure.status, Some(400 | 404 | 409 | 422))
                    {
                        retry.set(None);
                        revision.update(|value| *value = value.wrapping_add(1));
                    }
                }
            }
        });
    });

    let provision = move |event: leptos::ev::SubmitEvent| {
        event.prevent_default();
        if blocked.get_untracked() {
            return;
        }
        let domain = domain.get_untracked().trim().to_owned();
        submit.run(Command::Provision(CreateTenant {
            name: name.get_untracked().trim().to_owned(),
            slug: slug.get_untracked().trim().to_owned(),
            domain: (!domain.is_empty()).then_some(domain),
            admin: InitialAdmin {
                name: admin_name.get_untracked().trim().to_owned(),
                email: admin_email.get_untracked().trim().to_owned(),
                password: admin_password.get_untracked(),
            },
        }));
        admin_password.set(String::new());
    };

    let locale = StoredValue::new(locale);
    let text = move |key, fallback| locale.with_value(|locale| t(locale.as_deref(), key, fallback));

    view! {
        <Suspense fallback=|| ()>
        {move || {
            let source = (role_scope.get(), page_number.get(), revision.get());
            source.0?;
            let (loaded, page) = page.get().flatten()?;
            if loaded != source {
                return None;
            }
            let page = match page {
                Ok(page) => page,
                Err(failure) if matches!(failure.status, Some(401 | 403)) => return None,
                Err(failure) => return Some(view! { <p role="alert">{failure.message}</p> }.into_any()),
            };
            let has_next = source.1.saturating_mul(25) < page.total;
            let root = page.root_tenant_id;
            let routing_domain_required = page.routing_domain_required;
            if page.active_profile != RootRuntimeProfile::MultiTenant {
                return Some(view! {
                    <section class="space-y-2 rounded-2xl border border-border bg-card p-5">
                        <h2 class="text-lg font-semibold">{text("tenant.root.title", "Tenants")}</h2>
                        <p>{text("tenant.root.deployment", "Change the active tenant profile through deployment configuration.")}</p>
                    </section>
                }.into_any());
            }
            let tenant_names = page.tenants.iter().map(|tenant| (tenant.id, tenant.name.clone())).collect::<HashMap<_, _>>();
            Some(view! {
                <section class="space-y-4 rounded-2xl border border-border bg-card p-5">
                    <h2 class="text-lg font-semibold">{text("tenant.root.title", "Tenants")}</h2>
                    {move || error.get().map(|message| view! { <p role="alert">{message}</p> })}
                    <form class="space-y-3" on:submit=provision>
                        <fieldset disabled=move || blocked.get() class="grid gap-3 sm:grid-cols-2">
                            <label>{text("tenant.info.name", "Name")}<Input value=name.read_only() set_value=name.write_only() required=true /></label>
                            <label>{text("tenant.root.slug", "Slug")}<Input value=slug.read_only() set_value=slug.write_only() required=true /></label>
                            <label>{text("tenant.info.domain", "Routing domain")}<Input value=domain.read_only() set_value=domain.write_only() required=routing_domain_required /></label>
                            <label>{text("tenant.root.adminName", "Initial administrator name")}<Input value=admin_name.read_only() set_value=admin_name.write_only() required=true /></label>
                            <label>{text("tenant.root.adminEmail", "Initial administrator email")}<Input value=admin_email.read_only() set_value=admin_email.write_only() r#type="email" required=true /></label>
                            <label>{text("tenant.root.adminPassword", "Initial administrator password")}<Input value=admin_password.read_only() set_value=admin_password.write_only() r#type="password" required=true /></label>
                        </fieldset>
                        <Button r#type="submit" disabled=blocked>{text("tenant.root.create", "Create tenant")}</Button>
                    </form>
                    <ul class="divide-y rounded-lg border border-border">
                        {page.tenants.into_iter().map(|tenant| {
                            let id = tenant.id;
                            let action = if tenant.is_active { text("tenant.root.pause", "Pause") } else { text("tenant.root.resume", "Resume") };
                            let status = if tenant.is_active { text("tenant.value.active", "Active") } else { text("tenant.value.inactive", "Inactive") };
                            let is_active = tenant.is_active;
                            view! {
                                <li class="flex flex-wrap items-center gap-3 p-3">
                                    <div class="mr-auto">
                                        <p class="font-medium">{tenant.name}</p>
                                        <p>{tenant.slug} " · " {status} {tenant.domain.map(|domain| format!(" · {domain}"))}</p>
                                    </div>
                                    <Button disabled=blocked on_click=Box::new(move || selection.set(Some(id)))>{text("tenant.root.modules", "Module assignments")}</Button>
                                    {(id != root).then(|| view! {
                                        <Button disabled=blocked on_click=Box::new(move || submit.run(Command::SetActive(id, !is_active)))>{action}</Button>
                                    })}
                                </li>
                            }
                        }).collect_view()}
                    </ul>
                    <div class="flex gap-2">
                        <Button disabled=Signal::derive(move || blocked.get() || page_number.get() <= 1) on_click=Box::new(move || {
                            page_number.update(|value| *value = value.saturating_sub(1).max(1));
                            selection.set(None);
                        })>{text("tenant.root.previous", "Previous")}</Button>
                        <Button disabled=Signal::derive(move || blocked.get() || !has_next) on_click=Box::new(move || {
                            page_number.update(|value| *value = value.saturating_add(1));
                            selection.set(None);
                        })>{text("tenant.root.next", "Next")}</Button>
                    </div>
                    {move || retry.get().map(|command| view! {
                        <Button disabled=pending on_click=Box::new(move || submit.run(command.clone()))>{text("tenant.root.retry", "Retry the same grant command")}</Button>
                    })}
                    {move || {
                        let source = (role_scope.get(), selection.get(), revision.get());
                        let id = source.1?;
                        let (loaded, assignments) = assignment_list.get().flatten()?;
                        if loaded != source {
                            return None;
                        }
                        let tenant_name = tenant_names.get(&id)?.clone();
                        Some(match assignments {
                            Ok(assignments) => view! {
                                <h3 class="text-lg font-semibold">{text("tenant.root.modules", "Module assignments")} " · " {tenant_name}</h3>
                                <p class="text-muted-foreground text-sm">{id.to_string()}</p>
                                <ul class="divide-y rounded-lg border border-border">
                                    {assignments.into_iter().map(|entry| {
                                        let grant = entry.grant;
                                        let slug = grant.module_slug.clone();
                                        let availability = if entry.effective.enabled { text("tenant.root.available", "Available") } else { text("tenant.root.unavailable", "Unavailable") };
                                        let allowance = if grant.allowed { text("tenant.root.allowed", "Allowed") } else { text("tenant.root.denied", "Denied") };
                                        let intent = match entry.tenant_enabled {
                                            Some(true) => text("tenant.root.on", "Requested on"),
                                            Some(false) => text("tenant.root.off", "Requested off"),
                                            None if entry.default_enabled => text("tenant.root.defaultOn", "On by default"),
                                            None => text("tenant.root.defaultOff", "Off by default"),
                                        };
                                        let action = if grant.allowed { text("tenant.root.revoke", "Revoke") } else { text("tenant.root.allow", "Allow") };
                                        view! {
                                            <li class="flex flex-wrap items-center gap-3 p-3">
                                                <div class="mr-auto">
                                                    <p class="font-medium">{slug}</p>
                                                    <p>{allowance} " · " {intent} " · " {availability}</p>
                                                    {entry.effective.denial_reasons.into_iter().map(|reason| {
                                                        view! { <p class="text-sm text-muted-foreground">{reason.code()}</p> }
                                                    }).collect_view()}
                                                </div>
                                                <Button disabled=blocked on_click=Box::new(move || {
                                                    if !blocked.get_untracked() && grant.revision.checked_add(1).is_some() {
                                                        submit.run(Command::Grant(id, grant.module_slug.clone(), ChangeGrant {
                                                            allowed: !grant.allowed,
                                                            expected_revision: grant.revision,
                                                            idempotency_key: Uuid::new_v4(),
                                                        }));
                                                    }
                                                })>{action}</Button>
                                            </li>
                                        }
                                    }).collect_view()}
                                </ul>
                            }.into_any(),
                            Err(failure) => view! { <p role="alert">{failure.message}</p> }.into_any(),
                        })
                    }}
                </section>
            }.into_any())
        }}
        </Suspense>
    }
}
