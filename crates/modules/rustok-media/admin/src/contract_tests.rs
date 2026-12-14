#[cfg(test)]
mod tests {
    #[test]
    fn test_crate_api_compliance() {
        let api = include_str!("../CRATE_API.md");
        for section in [
            "## Platform Capability Bindings",
            "## Domain Collaborations",
            "## Public surface",
            "## Minimum Contract Set",
            "### Input DTOs/Commands",
            "### Domain Invariants",
            "### Events / Outbox Side Effects",
            "### Errors / Failure Codes",
        ] {
            assert!(
                api.contains(section),
                "CRATE_API.md must contain '{section}'"
            );
        }
    }

    #[test]
    fn image_picker_actions_are_not_accidentally_permanently_disabled() {
        let picker = include_str!("../ui/image_picker.rs");
        assert!(
            !picker.lines().any(|line| line.trim() == "disabled"),
            "Picker actions must derive disabled state from the authenticated scope and consumer."
        );
        assert!(picker.contains("disabled=move || disabled.get() || !scope.get().1"));
        assert!(picker.contains("on_click=Box::new(apply_search)"));
        assert!(picker.contains("on_pick.run(image.id.clone())"));
    }

}
