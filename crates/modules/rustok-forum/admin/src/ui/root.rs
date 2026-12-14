use leptos::prelude::*;
use rustok_auth_ui::{model::ClientAuthScope, ui::leptos::AuthContext};
use std::future::{Future, poll_fn};
use std::task::Poll;

/// A mounted admin workspace belongs to one verified Auth generation. A child
/// marker additionally fences futures when a component is removed within it.
#[derive(Clone, Copy)]
pub(super) struct ForumAdminScope {
    auth: StoredValue<AuthContext>,
    generation: ClientAuthScope,
    mounted: StoredValue<()>,
}

impl ForumAdminScope {
    fn new(auth: AuthContext, generation: ClientAuthScope) -> Self {
        Self {
            auth: StoredValue::new(auth),
            generation,
            mounted: StoredValue::new(()),
        }
    }

    pub(super) fn child() -> Self {
        let parent = expect_context::<Self>();
        Self { mounted: StoredValue::new(()), ..parent }
    }

    pub(super) fn current(self) -> bool {
        self.mounted.try_get_value().is_some()
            && self.generation.is_ready()
            && self.auth.try_get_value().is_some_and(|auth| {
                auth.client_scope_untracked() == self.generation
                    && untrack(|| auth.is_authenticated())
            })
    }

    // Check before every poll, including first dispatch and resumption after IO.
    // Dropping a future does not undo a request already committed.
    async fn run<F: Future>(self, future: F) -> Option<F::Output> {
        let mut future = Box::pin(future);
        poll_fn(move |cx| {
            if !self.current() {
                return Poll::Ready(None);
            }
            future.as_mut().poll(cx).map(Some)
        })
        .await
    }

    pub(super) async fn read<T>(
        self,
        future: impl Future<Output = Result<T, String>>,
    ) -> Result<T, String> {
        self.run(future).await.unwrap_or_else(|| Err("Forum admin session unavailable".into()))
    }

    pub(super) fn spawn(self, future: impl Future<Output = ()> + 'static) {
        leptos::task::spawn_local(async move {
            // None deliberately discards the obsolete UI continuation.
            match self.run(future).await {
                Some(()) | None => {}
            }
        });
    }
}
use rustok_api::normalize_locale_tag;
use rustok_ui_core::UiRouteContext;

use super::topic_fork::ForumTopicForkAdmin;
use super::topic_merge::ForumTopicMergeAdmin;
use super::topic_move::ForumTopicMoveAdmin;
use super::topic_reply_range::ForumTopicReplyRangeAdmin;
use super::topic_slug_rename::ForumTopicSlugRenameAdmin;
use super::topic_split::ForumTopicSplitAdmin;

fn forum_admin_ui_locale(locale: Option<&str>) -> String {
    locale
        .and_then(normalize_locale_tag)
        .unwrap_or_else(|| "und".to_string())
}

fn forum_category_route_locale(subpath: Option<&str>) -> Option<String> {
    let mut segments = subpath?.trim_matches('/').split('/');
    if segments.next()? != "categories" {
        return None;
    }
    let locale = segments.next()?;
    if segments.next().is_some() {
        return None;
    }
    normalize_locale_tag(locale)
}

#[component]
pub fn ForumAdmin() -> impl IntoView {
    let auth = use_context::<AuthContext>();
    let admission = Memo::new({
        let auth = auth.clone();
        move |_| {
            let auth = auth.as_ref()?;
            let generation = auth.client_scope();
            (generation.is_ready() && auth.is_authenticated()).then_some(generation)
        }
    });
    move || {
        let auth = auth.as_ref()?;
        let generation = admission.get()?;
        Some(view! { <ScopedForumAdmin auth=auth.clone() generation=generation /> })
    }
}

#[component]
fn ScopedForumAdmin(auth: AuthContext, generation: ClientAuthScope) -> impl IntoView {
    provide_context(ForumAdminScope::new(auth, generation));
    let route_context = use_context::<UiRouteContext>().unwrap_or_default();
    let route_locale = forum_category_route_locale(route_context.subpath());
    let ui_locale = route_locale
        .clone()
        .unwrap_or_else(|| forum_admin_ui_locale(route_context.locale.as_deref()));

    if let Some(route_locale) = route_locale {
        let mut localized_route_context = route_context.clone();
        localized_route_context.locale = Some(route_locale);
        provide_context(localized_route_context);
    }

    let content = if route_context.subpath_matches("reply-range") {
        view! { <ForumTopicReplyRangeAdmin /> }.into_any()
    } else if route_context.subpath_matches("rename-slug") {
        view! { <ForumTopicSlugRenameAdmin /> }.into_any()
    } else if route_context.subpath_matches("fork") {
        view! { <ForumTopicForkAdmin /> }.into_any()
    } else if route_context.subpath_matches("split") {
        view! { <ForumTopicSplitAdmin /> }.into_any()
    } else if route_context.subpath_matches("merge") {
        view! { <ForumTopicMergeAdmin /> }.into_any()
    } else if route_context.subpath_matches("move") {
        view! { <ForumTopicMoveAdmin /> }.into_any()
    } else {
        view! { <super::leptos::ForumAdmin /> }.into_any()
    };

    view! {
        <div data-forum-admin-locale="" lang=ui_locale dir="auto">
            {content}
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::{ForumAdminScope, forum_admin_ui_locale, forum_category_route_locale};
    use leptos::prelude::*;
    use rustok_auth_ui::{model::ClientAuthScope, ui::leptos::AuthContext};
    use std::future::{Future, poll_fn};
    use std::task::{Context, Poll, Waker};

    #[test]
    fn unverified_admin_scope_does_not_poll_request() {
        let owner = Owner::new();
        owner.with(|| {
            let scope = ForumAdminScope::new(AuthContext::default(), ClientAuthScope::new(false));
            let request = poll_fn(|_| -> Poll<()> { panic!("unverified request was polled") });
            let mut guarded = std::pin::pin!(scope.run(request));
            let mut cx = Context::from_waker(Waker::noop());
            assert_eq!(guarded.as_mut().poll(&mut cx), Poll::Ready(None));
        });
    }

    #[test]
    fn admin_ui_locale_uses_the_shared_canonical_locale_contract() {
        assert_eq!(forum_admin_ui_locale(Some(" ar_sa ")), "ar-SA");
        assert_eq!(forum_admin_ui_locale(Some("pt_br")), "pt-BR");
    }

    #[test]
    fn admin_ui_locale_falls_back_to_unknown_for_missing_or_invalid_input() {
        assert_eq!(forum_admin_ui_locale(None), "und");
        assert_eq!(forum_admin_ui_locale(Some("not a locale")), "und");
    }

    #[test]
    fn category_route_locale_normalizes_the_exact_mounted_locale_segment() {
        assert_eq!(
            forum_category_route_locale(Some("categories/ar_sa")),
            Some("ar-SA".to_string())
        );
        assert_eq!(
            forum_category_route_locale(Some("/categories/pt_br/")),
            Some("pt-BR".to_string())
        );
    }

    #[test]
    fn category_route_locale_ignores_legacy_or_unrelated_subpaths() {
        assert_eq!(forum_category_route_locale(Some("categories")), None);
        assert_eq!(
            forum_category_route_locale(Some("categories/not a locale")),
            None
        );
        assert_eq!(
            forum_category_route_locale(Some("categories/ar/edit")),
            None
        );
        assert_eq!(forum_category_route_locale(Some("reply-range/ar")), None);
        assert_eq!(forum_category_route_locale(None), None);
    }
}
