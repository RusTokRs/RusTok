#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AutomationAdminNavViewModel {
    pub module_href: String,
    pub template_href: String,
    pub toggle_href: String,
}

pub fn automation_admin_nav_view_model(
    route_segment: Option<&str>,
    showing_templates: bool,
) -> AutomationAdminNavViewModel {
    let raw = route_segment.unwrap_or("automation").trim_matches('/');
    let clean = raw.strip_prefix("modules/").unwrap_or(raw);
    let route_segment = if clean.is_empty() {
        "automation"
    } else {
        clean
    };
    let module_href = format!("/modules/{route_segment}");
    let template_href = format!("{module_href}/templates");
    let toggle_href = if showing_templates {
        module_href.clone()
    } else {
        template_href.clone()
    };

    AutomationAdminNavViewModel {
        module_href,
        template_href,
        toggle_href,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn automation_admin_nav_view_model_owns_module_routes() {
        let overview = automation_admin_nav_view_model(Some("automation"), false);
        assert_eq!(overview.module_href, "/modules/automation");
        assert_eq!(overview.template_href, "/modules/automation/templates");
        assert_eq!(overview.toggle_href, "/modules/automation/templates");
        let templates = automation_admin_nav_view_model(Some("/automation/"), true);
        assert_eq!(templates.toggle_href, "/modules/automation");

        let defaulted = automation_admin_nav_view_model(Some(""), false);
        assert_eq!(defaulted.module_href, "/modules/automation");

        let with_modules_prefix =
            automation_admin_nav_view_model(Some("/modules/automation/"), false);
        assert_eq!(with_modules_prefix.module_href, "/modules/automation");
    }
}
