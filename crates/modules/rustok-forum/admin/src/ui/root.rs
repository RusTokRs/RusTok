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
        Self {
            mounted: StoredValue::new(()),
            ..parent
        }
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
        self.run(future)
            .await
            .unwrap_or_else(|| Err("Forum admin session unavailable".into()))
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
    use std::{
        future::{Future, poll_fn},
        task::{Context, Poll, Waker},
    };

    #[cfg(not(target_arch = "wasm32"))]
    use rustok_auth_ui::{
        model::{AuthSession, AuthUser},
        ui::leptos::{ServerAuthSnapshot, provide_auth_context, provide_server_auth_snapshot},
    };
    #[cfg(not(target_arch = "wasm32"))]
    use std::{cell::Cell, rc::Rc};

    #[cfg(not(target_arch = "wasm32"))]
    fn verified_admin_scope() -> (Owner, ForumAdminScope) {
        let owner = Owner::new();
        let scope = owner.with(|| {
            provide_server_auth_snapshot(ServerAuthSnapshot {
                session: Some(AuthSession {
                    token: "forum-admin-test-access".into(),
                    expires_at: i64::MAX,
                    tenant: "forum-admin-test".into(),
                }),
                user: Some(AuthUser {
                    id: "forum-admin-test-user".into(),
                    email: "moderator@example.test".into(),
                    name: Some("Forum Moderator".into()),
                    role: "admin".into(),
                    email_verification_required: false,
                    permissions: vec!["forum_topics:manage".into()],
                }),
            });
            let auth = provide_auth_context(None);
            let generation = auth.client_scope();
            assert!(generation.is_ready());
            assert!(auth.is_authenticated());
            ForumAdminScope::new(auth, generation)
        });
        (owner, scope)
    }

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

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn stale_auth_generation_is_rejected_even_for_the_same_actor() {
        let (owner, scope) = verified_admin_scope();
        assert!(scope.current());

        let mut stale = scope;
        stale.generation.generation = stale
            .generation
            .generation
            .checked_add(1)
            .expect("test generation must remain representable");
        assert!(!stale.current());

        owner.cleanup();
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn child_scope_disposal_stops_suspended_work_without_invalidating_parent() {
        let (root_owner, root_scope) = verified_admin_scope();
        let child_owner = Owner::new();
        let child_scope = child_owner.with(|| {
            provide_context(root_scope);
            ForumAdminScope::child()
        });

        assert!(root_scope.current());
        assert!(child_scope.current());

        let polls = Rc::new(Cell::new(0));
        let request_polls = polls.clone();
        let request = poll_fn(move |cx| {
            let count = request_polls.get();
            request_polls.set(count + 1);
            if count == 0 {
                cx.waker().wake_by_ref();
                Poll::Pending
            } else {
                Poll::Ready(())
            }
        });
        let mut guarded = Box::pin(child_scope.run(request));
        let mut context = Context::from_waker(Waker::noop());

        assert_eq!(guarded.as_mut().poll(&mut context), Poll::Pending);
        assert_eq!(polls.get(), 1);

        child_owner.cleanup();

        assert!(root_scope.current());
        assert!(!child_scope.current());
        assert_eq!(guarded.as_mut().poll(&mut context), Poll::Ready(None));
        assert_eq!(polls.get(), 1);

        root_owner.cleanup();
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn disposing_auth_owner_invalidates_a_still_mounted_child_scope() {
        let (root_owner, root_scope) = verified_admin_scope();
        let child_owner = Owner::new();
        let child_scope = child_owner.with(|| {
            provide_context(root_scope);
            ForumAdminScope::child()
        });

        assert!(child_scope.current());
        root_owner.cleanup();
        assert!(!child_scope.current());

        child_owner.cleanup();
    }

    #[test]
    fn every_async_forum_admin_surface_uses_the_mounted_scope() {
        let surfaces = [
            ("forum workspace", include_str!("leptos.rs")),
            ("category drag and drop", include_str!("category_dnd.rs")),
            ("topic move", include_str!("topic_move.rs")),
            ("topic merge", include_str!("topic_merge.rs")),
            ("topic split", include_str!("topic_split.rs")),
            ("topic fork", include_str!("topic_fork.rs")),
            ("topic slug rename", include_str!("topic_slug_rename.rs")),
            ("reply range move", include_str!("topic_reply_range.rs")),
        ];

        for (name, source) in surfaces {
            assert!(
                source.contains("auth_scope.current()"),
                "{name} must reject actions from a stale Auth scope"
            );
            assert!(
                source.contains("auth_scope.read(") || source.contains("auth_scope.spawn("),
                "{name} must fence asynchronous work with the mounted Auth scope"
            );
            assert!(
                !source.contains("spawn_local("),
                "{name} must not bypass the mounted Auth scope with a detached task"
            );
        }
    }

    #[test]
    fn admin_rich_text_editor_is_keyed_by_its_owner_epoch() {
        let source = include_str!("richtext.rs");
        assert!(source.contains("each=move || vec![epoch.get()]"));
        assert!(source.contains("key=|value| *value"));
        assert!(source.contains("owner_epoch=Signal::from(epoch)"));
    }

    #[test]
    fn historical_quote_preview_uses_a_non_repeating_request_identity() {
        let source = include_str!("leptos.rs");
        assert!(source.contains("let generation = RwSignal::new(uuid::Uuid::new_v4());"));
        assert!(source.contains("let request = uuid::Uuid::new_v4();"));
        assert!(!source.contains("generation.get_untracked().wrapping_add(1)"));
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
