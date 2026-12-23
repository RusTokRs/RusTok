//! Locate only empty, artifact-local HTML markers.
use html5ever::{QualName, local_name, ns, parse_fragment, tendril::TendrilSink};
use markup5ever_rcdom::{NodeData, RcDom};
use rustok_page_builder::forum_workspace_slot::{FORUM_WORKSPACE_ATTRIBUTE, FORUM_WORKSPACE_MARKER};

pub fn has_forum_workspace_slot(markup: &str) -> bool {
    if !markup.to_ascii_lowercase().contains(FORUM_WORKSPACE_ATTRIBUTE) {
        return false;
    }
    let dom = parse_fragment(
        RcDom::default(),
        Default::default(),
        QualName::new(None, ns!(html), local_name!("div")),
        Vec::new(),
        true,
    )
    .one(markup);
    let mut pending = vec![dom.document];
    while let Some(node) = pending.pop() {
        if let NodeData::Element { name, attrs, .. } = &node.data {
            let attrs = attrs.borrow();
            let attr = |key: &str| {
                attrs
                    .iter()
                    .find(|a| {
                        let local: &str = a.name.local.as_ref();
                        a.name.ns == ns!() && local == key
                    })
                    .map(|a| a.value.as_ref())
            };
            if name.local == local_name!("template")
                || attr("data-fly-page-body").is_some()
                || attr("data-rustok-page-builder-storefront").is_some()
            {
                continue;
            }
            if name.ns == ns!(html)
                && name.local == local_name!("div")
                && attr(FORUM_WORKSPACE_ATTRIBUTE) == Some(FORUM_WORKSPACE_MARKER)
                && super::published_slot::empty_slot(&node)
            {
                return true;
            }
        }
        pending.extend(node.children.borrow().iter().rev().cloned());
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workspace_ignores_inert_nested_and_occupied_markers() {
        let invalid = r#"
            <!-- <div data-rustok-forum-workspace="v1"></div> -->
            <template><div data-rustok-forum-workspace="v1"></div></template>
            <section data-fly-page-body><div data-rustok-forum-workspace="v1"></div></section>
            <div data-rustok-forum-workspace="v1">Content</div>
            <div data-rustok-forum-workspace="v2"></div>
        "#;
        assert!(!has_forum_workspace_slot(invalid));
        assert!(has_forum_workspace_slot(&format!(
            "{invalid}<div data-rustok-forum-workspace='v1'> </div>"
        )));
    }
}
