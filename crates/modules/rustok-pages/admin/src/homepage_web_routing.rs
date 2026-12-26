use leptos::{prelude::*, task::spawn_local};
use rustok_ui_leptos::{Button, ButtonVariant, Input, Select, SelectOption};

use crate::{
    homepage_admin::Scope,
    i18n::t,
    model::{HomepageWebRouting, HomepageWebRoutingInput},
    transport,
};

fn in_scope(view: &HomepageWebRouting, scope: &Scope) -> bool {
    view.channel_id == scope.channel && view.target_id == scope.target && view.revision >= 0
}

fn canonical_segment(segment: &str) -> Option<String> {
    let trimmed = segment.trim();
    (!trimmed.is_empty()).then(|| {
        trimmed
            .strip_prefix('/')
            .unwrap_or(trimmed)
            .to_ascii_lowercase()
    })
}

fn segment_edit(can_edit: bool, draft: &str, explicit: Option<&str>) -> Option<String> {
    if !can_edit {
        return None;
    }
    let next = canonical_segment(draft);
    (next.as_deref() != explicit).then(|| next.unwrap_or_default())
}

fn preference_value(hide: Option<bool>) -> String {
    match hide {
        None => "inherit",
        Some(true) => "hide",
        Some(false) => "show",
    }
    .to_owned()
}

#[component]
pub(crate) fn HomepageWebRoutingAdmin(
    scope: Scope,
    current_scope: Signal<Option<Scope>>,
    locale: String,
    token: Signal<Option<String>>,
    busy: RwSignal<bool>,
    refresh: RwSignal<u64>,
    on_revision_changed: Callback<()>,
) -> impl IntoView {
    let locale = StoredValue::new(locale);
    let text = move |key, fallback| locale.with_value(|locale| t(Some(locale), key, fallback));
    let expected = StoredValue::new(scope);
    let loaded = Resource::new(
        move || (refresh.get(), token.get()),
        move |(epoch, token)| async move {
            let scope = expected.get_value();
            let routing = transport::fetch_homepage_web_routing(
                token,
                scope.session.tenant.clone(),
                scope.channel,
                scope.target,
            )
            .await
            .ok()
            .filter(|view| in_scope(view, &scope))
            .ok_or(());
            (epoch, routing)
        },
    );
    let confirmed = RwSignal::new(None::<(u64, HomepageWebRouting)>);
    let locked = RwSignal::new(None::<u64>);
    let retry = StoredValue::new(crate::homepage_retry_identity::HomepageRetryIdentity::<
        HomepageWebRoutingInput,
    >::default());
    // Keep the selected locale after a successful mutation replaces the snapshot.
    let edited_locale = RwSignal::new(None::<String>);
    let status = RwSignal::new(None::<bool>);
    let reload = move || {
        confirmed.set(None);
        status.set(None);
        refresh.update(|epoch| *epoch = epoch.wrapping_add(1));
        on_revision_changed.run(());
    };
    let loading = text("pages-homepages-loading", "Loading…");
    view! {
        <section class="space-y-3 rounded-lg border border-border p-4">
            <h3 class="font-semibold text-card-foreground">{text("pages-web-routing-title", "Web URLs")}</h3>
            <p class="text-sm text-muted-foreground">
                {text("pages-web-routing-help", "These settings affect Web URLs only. They do not change which page is assigned.")}
            </p>
            <Suspense fallback=move || view! { <p role="status">{loading.clone()}</p> }>
                {move || {
                    let epoch = refresh.get();
                    let selected = confirmed.get().filter(|(stored, _)| *stored == epoch)
                        .map(|(_, view)| Ok(view))
                        .or_else(|| loaded.get().filter(|(stored, _)| *stored == epoch).map(|(_, result)| result));
                    let Some(selected) = selected else { return ().into_any() };
                    let Ok(selected) = selected else {
                        return view! {
                            <p role="alert">{text("pages-web-routing-read-error", "Web URLs could not be loaded.")}</p>
                            <Button variant=ButtonVariant::Outline on_click=Box::new(reload)>
                                {text("pages-homepages-reload", "Reload")}
                            </Button>
                        }.into_any();
                    };
                    let on_save = Callback::new(move |mut input: HomepageWebRoutingInput| {
                        let scope = expected.get_value();
                        if busy.get_untracked() || current_scope.get_untracked().as_ref() != Some(&scope)
                            || locked.get_untracked() == Some(epoch) || refresh.get_untracked() != epoch
                        {
                            return;
                        }
                        let mut identity = retry.get_value();
                        let key = identity.key_for(&scope, &input);
                        retry.set_value(identity);
                        input.idempotency_key = Some(key);
                        let requested_locale = input.locale.clone();
                        let segment = input.segment.clone();
                        let blog = input.blog_segment.as_deref().map(canonical_segment);
                        let forum = input.forum_segment.as_deref().map(canonical_segment);
                        let hide = input.hide_locale_prefix;
                        let revision = input.expected_revision;
                        let auth = token.get_untracked();
                        busy.set(true);
                        status.set(None);
                        spawn_local(async move {
                            let result = transport::save_homepage_web_routing(auth, scope.session.tenant.clone(), input).await;
                            if current_scope.try_get_untracked().flatten().as_ref() != Some(&scope) {
                                let _ = busy.try_set(false);
                                return;
                            }
                            busy.set(false);
                            match result {
                                Ok(view) if in_scope(&view, &scope) && view.revision >= revision
                                    && view.hide_locale_prefix == hide
                                    && view.routes.iter().any(|route| route.locale == requested_locale
                                        && segment.as_ref().is_none_or(|segment| &route.segment == segment)
                                        && blog.as_ref().is_none_or(|blog| &route.explicit_blog_segment == blog)
                                        && forum.as_ref().is_none_or(|forum| &route.explicit_forum_segment == forum)) =>
                                {
                                    retry.update_value(|identity| identity.clear_if_key_matches(key));
                                    edited_locale.set(Some(requested_locale));
                                    confirmed.set(Some((epoch, view)));
                                    status.set(Some(true));
                                    on_revision_changed.run(());
                                }
                                _ => {
                                    locked.set(Some(epoch));
                                    // Both reads share a revision. A possibly committed
                                    // routing save must also invalidate the assignment view.
                                    on_revision_changed.run(());
                                    status.set(Some(false));
                                }
                            }
                        });
                    });
                    view! {
                        <WebRoutingEditor
                            snapshot=selected ui_locale=locale.get_value() initial_locale=edited_locale.get_untracked()
                            disabled=Signal::derive(move || busy.get() || locked.get() == Some(epoch))
                            on_save
                        />
                    }.into_any()
                }}
            </Suspense>
            {move || status.get().map(|success| {
                if success {
                    view! { <p role="status">{text("pages-web-routing-saved", "Web URLs saved.")}</p> }.into_any()
                } else {
                    view! {
                        <div class="space-y-2">
                            <p role="alert">{text("pages-web-routing-save-error", "The save was not confirmed. Reload the Web URLs before trying again.")}</p>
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
fn WebRoutingEditor(
    snapshot: HomepageWebRouting,
    ui_locale: String,
    #[prop(optional_no_strip)] initial_locale: Option<String>,
    disabled: Signal<bool>,
    on_save: Callback<HomepageWebRoutingInput>,
) -> impl IntoView {
    let label = StoredValue::new(ui_locale);
    let text = move |key, fallback| label.with_value(|locale| t(Some(locale), key, fallback));
    let Some(initial) = initial_locale
        .and_then(|locale| snapshot.routes.iter().find(|route| route.locale == locale))
        .or_else(|| snapshot.routes.first())
        .cloned()
    else {
        return view! { <p>{text("pages-web-routing-empty", "No Web languages are available.")}</p> }.into_any();
    };
    let options = snapshot
        .routes
        .iter()
        .map(|route| SelectOption::new(&route.locale, &route.locale))
        .collect::<Vec<_>>();
    let (language, set_language) = signal(initial.locale);
    let (segment, set_segment) = signal(initial.segment.unwrap_or_default());
    let (blog, set_blog) = signal(initial.explicit_blog_segment.unwrap_or_default());
    let (forum, set_forum) = signal(initial.explicit_forum_segment.unwrap_or_default());
    let (prefix, set_prefix) = signal(preference_value(snapshot.hide_locale_prefix));
    let can_edit = snapshot.can_edit_routing;
    let can_edit_shop = snapshot.can_edit_shop_urls;
    let can_edit_blog = snapshot.can_edit_blog_segment;
    let can_edit_forum = snapshot.can_edit_forum_segment;
    let preference = snapshot.hide_locale_prefix;
    let inherited_hide = snapshot.inherited_hide_locale_prefix;
    let expected = StoredValue::new(snapshot);
    let route = Signal::derive(move || {
        expected.with_value(|snapshot| {
            let locale = language.get();
            snapshot
                .routes
                .iter()
                .find(|route| route.locale == locale)
                .cloned()
        })
    });
    let selected_segment = Signal::derive(move || {
        if can_edit_shop {
            canonical_segment(&segment.get())
        } else {
            route.get().and_then(|route| route.segment)
        }
    });
    let blog_edit = Signal::derive(move || {
        route.get().and_then(|route| {
            segment_edit(
                can_edit_blog,
                &blog.get(),
                route.explicit_blog_segment.as_deref(),
            )
        })
    });
    let forum_edit = Signal::derive(move || {
        route.get().and_then(|route| {
            segment_edit(
                can_edit_forum,
                &forum.get(),
                route.explicit_forum_segment.as_deref(),
            )
        })
    });
    let hide_selected = Signal::derive(move || match prefix.get().as_str() {
        "hide" => Some(true),
        "show" => Some(false),
        _ => None,
    });
    let edit_disabled = Signal::derive(move || disabled.get() || !can_edit);
    let save_disabled = Signal::derive(move || {
        edit_disabled.get()
            || route.get().is_none_or(|route| {
                hide_selected.get() == preference
                    && selected_segment.get() == route.segment
                    && blog_edit.get().is_none()
                    && forum_edit.get().is_none()
            })
    });
    let inherited_label = text("pages-web-routing-inherited", "Inherited");
    let effective_label = text("pages-web-routing-effective", "Effective");
    let inherited_prefix_label = if inherited_hide {
        text("pages-web-routing-hide", "Hide locale prefix")
    } else {
        text("pages-web-routing-show", "Show locale prefix")
    };
    let effective_prefix_label = if preference.unwrap_or(inherited_hide) {
        text("pages-web-routing-hide", "Hide locale prefix")
    } else {
        text("pages-web-routing-show", "Show locale prefix")
    };
    let prefix_options = vec![
        SelectOption::new("inherit", text("pages-web-routing-inherit", "Inherit")),
        SelectOption::new("show", text("pages-web-routing-show", "Show locale prefix")),
        SelectOption::new("hide", text("pages-web-routing-hide", "Hide locale prefix")),
    ];
    view! {
        <div class="space-y-3">
            {(!can_edit).then(|| view! {
                <p class="text-sm text-muted-foreground">
                    {text("pages-web-routing-read-only", "You can view these URLs but cannot change them.")}
                </p>
            })}
            <div class="grid gap-3 sm:grid-cols-2">
                <div class="space-y-1">
                    <label for="pages-web-routing-language">{text("pages-homepages-locale", "Language")}</label>
                    <Select id="pages-web-routing-language" options=Signal::derive(move || options.clone())
                        value=language set_value=set_language disabled=disabled
                        on_change=Callback::new(move |locale| {
                            let saved = expected.with_value(|snapshot| snapshot.routes.iter()
                                .find(|route| route.locale == locale).cloned());
                            set_segment.set(saved.as_ref().and_then(|route| route.segment.clone()).unwrap_or_default());
                            set_blog.set(saved.as_ref().and_then(|route| route.explicit_blog_segment.clone()).unwrap_or_default());
                            set_forum.set(saved.and_then(|route| route.explicit_forum_segment).unwrap_or_default());
                        })
                    />
                </div>
                <div class="space-y-1">
                    <label for="pages-web-routing-prefix">{text("pages-web-routing-prefix", "Locale prefix policy")}</label>
                    <Select id="pages-web-routing-prefix" options=Signal::derive(move || prefix_options.clone())
                        value=prefix set_value=set_prefix disabled=edit_disabled />
                    <p class="text-sm text-muted-foreground">
                        {format!("{inherited_label}: {inherited_prefix_label} · {effective_label}: {effective_prefix_label}")}
                    </p>
                </div>
            </div>
            <label for="pages-web-routing-segment">{text("pages-web-routing-shop", "Shop URL segment")}</label>
            <Input id="pages-web-routing-segment" value=segment set_value=set_segment
                render_value=true placeholder="shop" described_by="pages-web-routing-shop-help"
                disabled=Signal::derive(move || edit_disabled.get() || !can_edit_shop) />
            <p class="text-sm text-muted-foreground">
                {move || route.get().map(|route| {
                    let fallback = route.inherited_segment.as_str();
                    let saved = route.segment.as_deref().unwrap_or(fallback);
                    format!("{inherited_label}: /{fallback} · {effective_label}: /{saved}")
                })}
            </p>
            <p id="pages-web-routing-shop-help" class="text-sm text-muted-foreground">
                {if can_edit_shop { text("pages-web-routing-shop-help", "Enter one URL segment or leave it blank to inherit.") }
                else { text("pages-web-routing-shop-locked", "Shop URL editing is not available for this scope.") }}
            </p>
            <IndexSegmentField
                id="pages-web-routing-blog"
                label=text("pages-web-routing-blog", "Blog index URL segment")
                value=blog setter=set_blog
                effective=Signal::derive(move || route.get().map(|route| route.effective_blog_segment))
                default_segment="blog"
                inherited=Signal::derive(move || route.get().is_some_and(|route| route.explicit_blog_segment.is_none()))
                disabled=Signal::derive(move || edit_disabled.get() || !can_edit_blog)
                ui_locale=label.get_value()
            />
            <IndexSegmentField
                id="pages-web-routing-forum"
                label=text("pages-web-routing-forum", "Forum index URL segment")
                value=forum setter=set_forum
                effective=Signal::derive(move || route.get().map(|route| route.effective_forum_segment))
                default_segment="forum"
                inherited=Signal::derive(move || route.get().is_some_and(|route| route.explicit_forum_segment.is_none()))
                disabled=Signal::derive(move || edit_disabled.get() || !can_edit_forum)
                ui_locale=label.get_value()
            />
            <Button disabled=save_disabled on_click=Box::new(move || {
                if save_disabled.get_untracked() { return; }
                let locale = language.get_untracked();
                let input = expected.with_value(|snapshot| HomepageWebRoutingInput {
                    idempotency_key: None,
                    channel_id: snapshot.channel_id,
                    target_id: snapshot.target_id,
                    expected_revision: snapshot.revision,
                    locale,
                    segment: route.get_untracked().and_then(|route| {
                        let next = selected_segment.get_untracked();
                        (can_edit_shop && next != route.segment).then_some(next)
                    }),
                    hide_locale_prefix: hide_selected.get_untracked(),
                    blog_segment: blog_edit.get_untracked(),
                    forum_segment: forum_edit.get_untracked(),
                });
                on_save.run(input);
            })>{text("pages-web-routing-save", "Save Web URLs")}</Button>
        </div>
    }.into_any()
}

#[component]
fn IndexSegmentField(
    id: &'static str,
    label: String,
    value: ReadSignal<String>,
    setter: WriteSignal<String>,
    effective: Signal<Option<String>>,
    default_segment: &'static str,
    inherited: Signal<bool>,
    disabled: Signal<bool>,
    ui_locale: String,
) -> impl IntoView {
    let text = |key, fallback| t(Some(&ui_locale), key, fallback);
    let default = text("pages-web-routing-index-default", "Standard index URL");
    let effective_label = text("pages-web-routing-effective", "Effective");
    let inherited_label = text("pages-web-routing-inherited", "Inherited");
    let help_id = format!("{id}-help");
    view! {
        <div class="space-y-1">
            <label for=id>{label}</label>
            <Input id=id value=value set_value=setter render_value=true disabled
                described_by=help_id.clone() />
            <p class="text-sm text-muted-foreground">{move || {
                let source = if inherited.get() { &inherited_label } else { &effective_label };
                let path = effective.get().map_or_else(|| default.clone(), |segment| {
                    if segment == default_segment { format!("/modules/{segment}") }
                    else { format!("/{segment}") }
                });
                format!("{source}: {path}")
            }}</p>
            <p id=help_id class="text-sm text-muted-foreground">
                {text("pages-web-routing-index-help", "Enter one segment for the index address. Leave blank to inherit; post, topic and feed links do not change.")}
            </p>
        </div>
    }
}
