use leptos::prelude::*;
use rustok_auth_ui::{model::ClientAuthScope, ui::leptos::AuthContext};
use rustok_ui_core::UiRouteContext;

use super::leptos::{NotificationUnreadBadge, notification_scope_is_current};
use crate::i18n::{t, unread_count_label};
use crate::transport::{
    NotificationNavigationTransportContext, load_notification_navigation_unread_count,
};

#[component]
pub fn NotificationNavigation() -> impl IntoView {
    let auth = use_context::<AuthContext>();
    move || {
        let auth = auth.as_ref()?;
        let scope = auth.client_scope();
        if !scope.is_ready() || !auth.is_authenticated() {
            return None;
        }
        Some(view! { <ScopedNotificationNavigation auth=auth.clone() scope=scope /> })
    }
}

#[component]
fn ScopedNotificationNavigation(auth: AuthContext, scope: ClientAuthScope) -> impl IntoView {
    let route_context = use_context::<UiRouteContext>().unwrap_or_default();
    let locale = route_context.locale.clone();
    let href = route_context.module_route_base("notifications");
    let context = NotificationNavigationTransportContext::new(auth.get_token(), auth.get_tenant());
    let auth = StoredValue::new(auth);
    let unread = Resource::new_blocking(
        move || (),
        move |_| {
            let context = context.clone();
            async move {
                if !notification_scope_is_current(auth, scope) {
                    return None;
                }
                Some(load_notification_navigation_unread_count(context).await)
            }
        },
    );
    let link_label = t(
        locale.as_deref(),
        "notifications.navigation.label",
        "Notifications",
    );

    view! {
        <Suspense fallback=|| ()>
            {move || {
                let unread = unread;
                let href = href.clone();
                let link_label = link_label.clone();
                let locale = locale.clone();
                Suspend::new(async move {
                    let result = unread.await;
                    if !notification_scope_is_current(auth, scope) {
                        return ().into_any();
                    }
                    match result {
                        Some(Ok(count)) => {
                            let has_unread = count.unread_count > 0;
                            let unread_count = count.unread_count;
                            let unread_label =
                                unread_count_label(locale.as_deref(), unread_count);
                            let aria_label = if unread_count > 0 {
                                format!("{link_label}. {unread_label}")
                            } else {
                                link_label.clone()
                            };
                            view! {
                                <a
                                    class="inline-flex items-center gap-2 rounded-md px-2 py-1.5 text-sm text-muted-foreground transition-colors hover:bg-accent hover:text-accent-foreground"
                                    href=href
                                    aria-label=aria_label
                                    data-notification-navigation="true"
                                >
                                    <span>{link_label}</span>
                                    <Show when=move || has_unread>
                                        <NotificationUnreadBadge unread_count=unread_count />
                                    </Show>
                                </a>
                            }
                            .into_any()
                        }
                        Some(Err(_)) | None => view! { <span class="hidden" data-notification-navigation="unavailable"></span> }
                            .into_any(),
                    }
                })
            }}
        </Suspense>
    }
}
