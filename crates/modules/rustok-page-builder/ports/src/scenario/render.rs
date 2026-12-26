use fly::{ValidationDiagnostic, ValidationSeverity};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RuntimeScenarioRenderCase {
    pub scenario_id: String,
    pub scenario_label: String,
    pub rendered: bool,
    pub page_id: Option<String>,
    pub html_hash: Option<String>,
    pub css_hash: Option<String>,
    pub document_hash: Option<String>,
    pub diagnostics: Vec<ValidationDiagnostic>,
    pub defaults_applied: usize,
    pub computed_applied: usize,
    pub computed_fallbacks: usize,
    pub unresolved_computed: usize,
    pub context_type_mismatches: usize,
    #[serde(default)]
    pub materialized_forms: usize,
    #[serde(default)]
    pub native_actions: usize,
    #[serde(default)]
    pub custom_actions: usize,
    #[serde(default)]
    pub fallback_actions: usize,
    #[serde(default)]
    pub unresolved_actions: usize,
    pub applied_bindings: usize,
    pub fallback_bindings: usize,
    pub unresolved_bindings: usize,
    pub evaluated_conditions: usize,
    pub hidden_components: usize,
    pub repeated_nodes: usize,
    pub error: Option<String>,
}

impl RuntimeScenarioRenderCase {
    pub fn has_blocking_diagnostics(&self) -> bool {
        self.diagnostics
            .iter()
            .any(|diagnostic| diagnostic.severity == ValidationSeverity::Error)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct RuntimeScenarioRenderMatrix {
    pub cases: Vec<RuntimeScenarioRenderCase>,
    pub rendered_count: usize,
    pub failed_count: usize,
    pub unique_html_outputs: usize,
    pub duplicate_html_groups: Vec<Vec<String>>,
    pub diagnostics: Vec<ValidationDiagnostic>,
}

impl RuntimeScenarioRenderMatrix {
    pub fn is_renderable(&self) -> bool {
        self.failed_count == 0
            && !self
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.severity == ValidationSeverity::Error)
            && !self
                .cases
                .iter()
                .any(RuntimeScenarioRenderCase::has_blocking_diagnostics)
    }

    pub fn case(&self, scenario_id: &str) -> Option<&RuntimeScenarioRenderCase> {
        self.cases
            .iter()
            .find(|case| case.scenario_id == scenario_id)
    }
}
