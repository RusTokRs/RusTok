//! Pure validation of immutable, artifact-local Forum markers. No provider or Forum data.
use crate::forum_layout::{ForumLayoutIssue, ForumLayoutSurface, ForumWorkspacePlan};
use crate::forum_workspace_slot::{FORUM_WORKSPACE_ATTRIBUTE, ForumWorkspaceSlot};
use html5ever::{QualName, local_name, ns, parse_fragment, tendril::TendrilSink};
use markup5ever_rcdom::{NodeData, RcDom};

#[derive(Default)]
struct Inspection {
    plan: ForumWorkspacePlan,
    issue: Option<ForumLayoutIssue>,
}

pub fn has_forum_workspace_slot(markup: &str) -> bool {
    discover_forum_workspace_slots(markup).workspace
}

pub fn discover_forum_workspace_slots(markup: &str) -> ForumWorkspacePlan {
    inspect_forum_workspace_slots(markup).plan
}

/// Validate the exact released HTML at assignment and public layout read.
/// Runtime discovery remains tolerant for standalone artifact consumers.
pub fn validate_forum_layout(
    markup: &str,
    surface: ForumLayoutSurface,
) -> Result<(), ForumLayoutIssue> {
    let inspection = inspect_forum_workspace_slots(markup);
    if let Some(issue) = inspection.issue {
        return Err(issue);
    }
    inspection.plan.validate_surface(surface)
}

fn inspect_forum_workspace_slots(markup: &str) -> Inspection {
    let mut inspection = Inspection::default();
    if !markup
        .to_ascii_lowercase()
        .contains(FORUM_WORKSPACE_ATTRIBUTE)
    {
        return inspection;
    }
    let dom = parse_fragment(
        RcDom::default(),
        Default::default(),
        QualName::new(None, ns!(html), local_name!("div")),
        Vec::new(),
        true,
    )
    .one(markup);
    // RcDom destroys descendant child lists when a parent is dropped.
    // Keep the document root alive until traversal of all slots is complete.
    let mut pending = vec![dom.document.clone()];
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
            if let Some(marker) = attr(FORUM_WORKSPACE_ATTRIBUTE) {
                let issue = match ForumWorkspaceSlot::from_marker(marker) {
                    None => Some(ForumLayoutIssue::UnknownMarker),
                    Some(slot) if name.ns != ns!(html) || name.local != local_name!("div") => {
                        Some(ForumLayoutIssue::InvalidElement(slot))
                    }
                    Some(slot) if !crate::published_slot::empty_slot(&node) => {
                        Some(ForumLayoutIssue::Occupied(slot))
                    }
                    Some(slot) if inspection.plan.contains(slot) => {
                        Some(ForumLayoutIssue::Duplicate(slot))
                    }
                    Some(slot) => {
                        inspection.plan.insert(slot);
                        None
                    }
                };
                if inspection.issue.is_none() {
                    inspection.issue = issue;
                }
            }
        }
        pending.extend(node.children.borrow().iter().rev().cloned());
    }
    inspection
}
