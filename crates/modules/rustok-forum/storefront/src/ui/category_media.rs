use leptos::prelude::*;

#[component]
pub(super) fn ForumCategoryImage(
    url: Option<String>,
    fallback: String,
    class: String,
) -> impl IntoView {
    let failed = RwSignal::new(false);
    view! {
        <span aria-hidden="true" class=format!("relative overflow-hidden flex shrink-0 items-center justify-center {class}")>
            {fallback}
            {move || url.clone().filter(|_| !failed.get()).map(|url| view! {
                <img src=url alt="" loading="lazy" decoding="async"
                    class="absolute inset-0 h-full w-full object-cover"
                    on:error=move |_| failed.set(true) />
            })}
        </span>
    }
}

#[component]
pub(super) fn ForumCategoryCover(url: Option<String>) -> impl IntoView {
    let failed = RwSignal::new(false);
    move || {
        url.clone().filter(|_| !failed.get()).map(|url| {
            view! {
                <img src=url alt="" loading="lazy" decoding="async"
                    class="mb-4 h-28 w-full rounded-xl object-cover sm:h-36"
                    on:error=move |_| failed.set(true) />
            }
        })
    }
}

#[component]
pub(super) fn ForumTopicCoverBanner(url: String) -> impl IntoView {
    let failed = RwSignal::new(false);
    move || {
        (!failed.get()).then(|| {
            view! {
                <img src=url.clone() alt="" loading="lazy" decoding="async"
                    class="max-h-64 w-full rounded-xl object-cover"
                    on:error=move |_| failed.set(true) />
            }
        })
    }
}
