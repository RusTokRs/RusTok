use leptos::prelude::*;

#[derive(Clone)]
pub(crate) struct SectionShortcut {
    pub(crate) section: &'static str,
    pub(crate) title: String,
    pub(crate) href: String,
}

#[derive(Clone, Default)]
pub(crate) struct SectionShortcuts(pub(crate) Vec<SectionShortcut>);

#[cfg(feature = "ssr")]
impl SectionShortcuts {
    pub(crate) fn href_for(&self, section: &str) -> Option<&str> {
        self.0
            .iter()
            .find(|link| link.section == section)
            .map(|link| link.href.as_str())
    }

    pub(crate) async fn for_document(locale: &str, modules: &[String]) -> Self {
        Self(
            crate::section_routes::navigation_paths(locale, modules)
                .await
                .into_iter()
                .filter_map(|(section, href)| {
                    let message = match section {
                        "shop" => "nav.shop",
                        "blog" => "nav.blog",
                        "forum" => "nav.forum",
                        _ => return None,
                    };
                    Some(SectionShortcut {
                        section,
                        title: crate::shared::local::message(locale, message),
                        href,
                    })
                })
                .collect(),
        )
    }
}

pub(crate) fn header_section_link(link: SectionShortcut) -> impl IntoView {
    view! {
        <a class="rounded-xl px-3.5 py-1.5 text-sm font-medium text-muted-foreground hover:text-foreground hover:bg-secondary/70 transition-all duration-200" href=link.href>
            {link.title}
        </a>
    }
}

#[component]
pub(crate) fn SectionNavigation(
    locale: String,
    links: SectionShortcuts,
    #[prop(optional)] footer: bool,
) -> impl IntoView {
    let label = crate::shared::local::message(&locale, "nav.sections");
    if footer {
        return view! {
            <nav aria-label=label class="flex flex-wrap gap-4">
                {links.0.into_iter().map(|link| view! {
                    <a class="text-sm text-muted-foreground hover:text-foreground transition-colors" href=link.href>{link.title}</a>
                }).collect_view()}
            </nav>
        }.into_any();
    }
    view! {
        <nav aria-label=label class="flex flex-wrap items-center gap-1">
            {links.0.into_iter().map(header_section_link).collect_view()}
        </nav>
    }
    .into_any()
}
