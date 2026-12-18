use markup5ever_rcdom::{Handle, NodeData};

pub(super) fn empty_slot(node: &Handle) -> bool {
    node.children
        .borrow()
        .iter()
        .all(|child| match &child.data {
            NodeData::Element { .. } => false,
            NodeData::Text { contents } => contents.borrow().chars().all(|character| {
                // Exactly ECMAScript String.trim whitespace, including BOM and
                // excluding NEL, so malformed and empty nodes agree in the bridge.
                matches!(character, '\u{0009}'..='\u{000d}' | ' ' | '\u{00a0}' | '\u{1680}'
                | '\u{2000}'..='\u{200a}' | '\u{2028}' | '\u{2029}' | '\u{202f}'
                | '\u{205f}' | '\u{3000}' | '\u{feff}')
            }),
            _ => true,
        })
}
