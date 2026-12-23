use crate::model::WorkflowTemplateDto;
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkflowTemplateCardViewModel {
    pub id: String,
    pub name: String,
    pub description: String,
    pub category: String,
    pub category_class_name: &'static str,
}

pub fn template_category_class_name(category: &str) -> &'static str {
    match category {
        "content" => "bg-blue-100 text-blue-700 dark:bg-blue-900/40 dark:text-blue-300",
        "commerce" => "bg-green-100 text-green-700 dark:bg-green-900/40 dark:text-green-300",
        "auth" => "bg-purple-100 text-purple-700 dark:bg-purple-900/40 dark:text-purple-300",
        "reporting" => "bg-yellow-100 text-yellow-700 dark:bg-yellow-900/40 dark:text-yellow-300",
        "integrations" => {
            "bg-orange-100 text-orange-700 dark:bg-orange-900/40 dark:text-orange-300"
        }
        _ => "bg-muted text-muted-foreground",
    }
}

pub fn workflow_template_card_view_model(
    template: WorkflowTemplateDto,
) -> WorkflowTemplateCardViewModel {
    WorkflowTemplateCardViewModel {
        id: template.id,
        name: template.name,
        description: template.description,
        category_class_name: template_category_class_name(&template.category),
        category: template.category,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn template_view_model_maps_known_and_unknown_category_styles() {
        let template = workflow_template_card_view_model(WorkflowTemplateDto {
            id: "tpl-1".to_string(),
            name: "Content moderation".to_string(),
            description: "Review new content".to_string(),
            category: "content".to_string(),
            trigger_config: serde_json::json!({"type": "manual"}),
        });

        assert_eq!(template.id, "tpl-1");
        assert_eq!(
            template.category_class_name,
            "bg-blue-100 text-blue-700 dark:bg-blue-900/40 dark:text-blue-300"
        );
        assert_eq!(
            template_category_class_name("commerce"),
            "bg-green-100 text-green-700 dark:bg-green-900/40 dark:text-green-300"
        );
        assert_eq!(
            template_category_class_name("auth"),
            "bg-purple-100 text-purple-700 dark:bg-purple-900/40 dark:text-purple-300"
        );
        assert_eq!(
            template_category_class_name("reporting"),
            "bg-yellow-100 text-yellow-700 dark:bg-yellow-900/40 dark:text-yellow-300"
        );
        assert_eq!(
            template_category_class_name("integrations"),
            "bg-orange-100 text-orange-700 dark:bg-orange-900/40 dark:text-orange-300"
        );
        assert_eq!(
            template_category_class_name("custom"),
            "bg-muted text-muted-foreground"
        );
    }
}
