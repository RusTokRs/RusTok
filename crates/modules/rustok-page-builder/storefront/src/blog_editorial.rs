//! Find real, empty Blog slots in the reviewed artifact before loading Blog content.
use html5ever::{QualName, local_name, ns, parse_fragment, tendril::TendrilSink};
use markup5ever_rcdom::{NodeData, RcDom};
use rustok_page_builder::blog_editorial_slot::BLOG_EDITORIAL_ATTRIBUTE;

pub use rustok_page_builder::blog_editorial_slot::BlogEditorialSlot;

pub fn discover_blog_editorial_slots(markup: &str) -> Vec<BlogEditorialSlot> {
    let needle = BLOG_EDITORIAL_ATTRIBUTE.as_bytes();
    if !markup
        .as_bytes()
        .windows(needle.len())
        .any(|window| window.eq_ignore_ascii_case(needle))
    {
        return Vec::new();
    }
    let dom = parse_fragment(
        RcDom::default(),
        Default::default(),
        QualName::new(None, ns!(html), local_name!("div")),
        Vec::new(),
        true,
    )
    .one(markup);
    let mut slots = Vec::new();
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
                && let Some(slot) =
                    attr(BLOG_EDITORIAL_ATTRIBUTE).and_then(BlogEditorialSlot::from_marker)
                && !slots.contains(&slot)
                && super::published_slot::empty_slot(&node)
            {
                slots.push(slot);
            }
        }
        pending.extend(node.children.borrow().iter().rev().cloned());
    }
    slots
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn slots_are_unique_empty_and_local_to_this_artifact() {
        assert_eq!(
            discover_blog_editorial_slots(
                r#"
          <!-- <div data-rustok-blog-editorial="latest-v1"></div> -->
          <template><div data-rustok-blog-editorial="latest-v1"></div></template>
          <section data-fly-page-body><div data-rustok-blog-editorial="latest-v1"></div></section>
          <div data-rustok-blog-editorial="featured-v1"><b>not empty</b></div>
          <div data-rustok-blog-editorial="categories-v1"></div>
          <div data-rustok-blog-editorial="featured-v1"></div>
          <div data-rustok-blog-editorial="categories-v1"></div>
        "#
            ),
            [BlogEditorialSlot::Categories, BlogEditorialSlot::Featured]
        );
    }
}
