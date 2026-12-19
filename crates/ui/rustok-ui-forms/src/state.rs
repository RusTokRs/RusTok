//! Form submission lifecycle and state tracking.

use serde::{Deserialize, Serialize};
use std::hash::Hash;

use crate::FieldError;

/// Submission lifecycle of a form.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum FormSubmissionStatus {
    /// Form has not been submitted yet or has been reset to clean state.
    #[default]
    Idle,
    /// An asynchronous submission or validation mutation is currently in flight.
    Submitting,
    /// The submission completed successfully.
    Success,
    /// The submission failed with an error message (top-level error or field error).
    Failure(String),
}

/// Complete form state: submission lifecycle, form-level error, and per-field errors.
///
/// Modules own field values as framework signals. `FormState` owns only the
/// submission lifecycle and validation-result evidence that structural form
/// components need to render labels, error messages, and disabled controls.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FormState {
    /// Whether an asynchronous submit request is currently pending.
    pub is_submitting: bool,
    /// Whether the form submission has completed successfully.
    #[serde(default)]
    pub is_success: bool,
    /// Optional top-level error message attached to the form itself.
    pub form_error: Option<String>,
    /// Collection of validation errors attached to individual field names.
    pub field_errors: Vec<FieldError>,
}

impl Default for FormState {
    fn default() -> Self {
        Self::idle()
    }
}

impl FormState {
    // ── Constructors ────────────────────────────────────────────────

    /// Create an initial idle form state.
    ///
    /// # Example
    ///
    /// ```rust
    /// use rustok_ui_forms::FormState;
    ///
    /// let state = FormState::idle();
    /// assert!(!state.is_submitting);
    /// assert!(!state.is_success());
    /// assert!(state.is_valid());
    /// ```
    pub fn idle() -> Self {
        Self {
            is_submitting: false,
            is_success: false,
            form_error: None,
            field_errors: Vec::new(),
        }
    }

    /// Create a form state in the submitting lifecycle phase.
    pub fn submitting() -> Self {
        Self {
            is_submitting: true,
            is_success: false,
            form_error: None,
            field_errors: Vec::new(),
        }
    }

    /// Create a form state in the successful submission phase.
    pub fn success() -> Self {
        Self {
            is_submitting: false,
            is_success: true,
            form_error: None,
            field_errors: Vec::new(),
        }
    }

    /// Create a form state pre-populated with a form-level error message.
    pub fn with_form_error(message: impl Into<String>) -> Self {
        Self {
            is_submitting: false,
            is_success: false,
            form_error: Some(message.into()),
            field_errors: Vec::new(),
        }
    }

    /// Create a form state pre-populated with a list of field validation errors.
    pub fn with_field_errors(field_errors: Vec<FieldError>) -> Self {
        Self {
            is_submitting: false,
            is_success: false,
            form_error: None,
            field_errors,
        }
    }

    // ── Builder ─────────────────────────────────────────────────────

    /// Builder method to append a field error.
    pub fn with_field_error(
        mut self,
        field: impl Into<String>,
        message: impl Into<String>,
    ) -> Self {
        self.is_success = false;
        self.field_errors.push(FieldError {
            field: field.into(),
            message: message.into(),
        });
        self
    }

    // ── Transitions ─────────────────────────────────────────────────

    /// Begin a new submission attempt, clearing errors from the previous attempt.
    pub fn set_submitting(&mut self) {
        self.is_submitting = true;
        self.is_success = false;
        self.clear_errors();
    }

    /// Mark the form submission as successful and clear all errors.
    pub fn set_submitted_success(&mut self) {
        self.is_submitting = false;
        self.is_success = true;
        self.form_error = None;
        self.field_errors.clear();
    }

    /// Mark the form submission as failed with a top-level error message.
    pub fn set_submitted_failure(&mut self, message: impl Into<String>) {
        self.is_submitting = false;
        self.is_success = false;
        self.form_error = Some(message.into());
    }

    /// Replace the previous validation result with field errors and finish submission.
    pub fn set_field_errors(&mut self, errors: Vec<FieldError>) {
        self.is_submitting = false;
        self.is_success = false;
        self.form_error = None;
        self.field_errors = errors;
    }

    /// Add a single field error.
    pub fn add_field_error(&mut self, field: impl Into<String>, message: impl Into<String>) {
        self.is_success = false;
        self.field_errors.push(FieldError::new(field, message));
    }

    /// Add multiple field errors from an iterator.
    pub fn add_field_errors(&mut self, errors: impl IntoIterator<Item = FieldError>) {
        self.is_success = false;
        self.field_errors.extend(errors);
    }

    /// Replace or set an error for a specific field name.
    pub fn set_field_error(&mut self, field: &str, message: impl Into<String>) {
        self.is_success = false;
        self.clear_field_error(field);
        self.field_errors.push(FieldError::new(field, message));
    }

    // ── Queries ─────────────────────────────────────────────────────

    /// Calculate the current high-level submission status.
    pub fn submission_status(&self) -> FormSubmissionStatus {
        if self.is_submitting {
            FormSubmissionStatus::Submitting
        } else if let Some(ref err) = self.form_error {
            FormSubmissionStatus::Failure(err.clone())
        } else if let Some(first_field_err) = self.field_errors.first() {
            FormSubmissionStatus::Failure(first_field_err.message.clone())
        } else if self.is_success {
            FormSubmissionStatus::Success
        } else {
            FormSubmissionStatus::Idle
        }
    }

    /// Whether the form submission has completed successfully.
    pub fn is_success(&self) -> bool {
        self.is_success && !self.is_submitting && !self.has_errors()
    }

    /// Whether the form currently has no form-level error and no field-level errors.
    pub fn is_valid(&self) -> bool {
        !self.has_errors()
    }

    /// First error message for a specific field name, if any.
    pub fn field_error(&self, field: &str) -> Option<&str> {
        self.field_errors
            .iter()
            .find(|fe| fe.field == field)
            .map(|fe| fe.message.as_str())
    }

    /// All error messages associated with the given field name.
    pub fn field_errors_for(&self, field: &str) -> Vec<&str> {
        self.field_errors
            .iter()
            .filter(|fe| fe.field == field)
            .map(|fe| fe.message.as_str())
            .collect()
    }

    /// Check whether a specific field has validation errors.
    pub fn is_field_invalid(&self, field: &str) -> bool {
        self.field_errors.iter().any(|fe| fe.field == field)
    }

    /// Whether the form has any form-level or field-level errors.
    pub fn has_errors(&self) -> bool {
        self.form_error.is_some() || !self.field_errors.is_empty()
    }

    /// Whether the form has a form-level error.
    pub fn has_form_error(&self) -> bool {
        self.form_error.is_some()
    }

    /// Whether the form has any field-level errors.
    pub fn has_field_errors(&self) -> bool {
        !self.field_errors.is_empty()
    }

    /// Total count of errors (form-level + field-level).
    pub fn error_count(&self) -> usize {
        let form_err_count = if self.form_error.is_some() { 1 } else { 0 };
        form_err_count + self.field_errors.len()
    }

    /// Count of errors specifically for a given field name.
    pub fn field_error_count(&self, field: &str) -> usize {
        self.field_errors
            .iter()
            .filter(|fe| fe.field == field)
            .count()
    }

    /// Return the first error message available (form-level error, or first field-level error).
    pub fn first_error(&self) -> Option<&str> {
        if let Some(ref err) = self.form_error {
            Some(err.as_str())
        } else {
            self.field_errors.first().map(|fe| fe.message.as_str())
        }
    }

    /// Collect all error messages into a vector of strings.
    pub fn all_errors(&self) -> Vec<String> {
        let mut list = Vec::new();
        if let Some(ref err) = self.form_error {
            list.push(err.clone());
        }
        for fe in &self.field_errors {
            list.push(fe.message.clone());
        }
        list
    }

    /// Clear all validation errors for a specific field name.
    pub fn clear_field_error(&mut self, field: &str) {
        self.field_errors.retain(|fe| fe.field != field);
    }

    /// Clear the form-level error.
    pub fn clear_form_error(&mut self) {
        self.form_error = None;
    }

    /// Retain only field errors that satisfy the given predicate.
    pub fn retain_field_errors<F>(&mut self, f: F)
    where
        F: FnMut(&FieldError) -> bool,
    {
        self.field_errors.retain(f);
    }

    /// Clear all form-level and field-level errors.
    pub fn clear_errors(&mut self) {
        self.form_error = None;
        self.field_errors.clear();
    }

    /// Reset form state back to clean idle.
    pub fn reset(&mut self) {
        self.is_submitting = false;
        self.is_success = false;
        self.clear_errors();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lifecycle_idle_to_submitting_to_success() {
        let mut state = FormState::idle();
        assert!(!state.is_submitting);
        assert!(!state.has_errors());
        assert!(!state.is_success());
        assert_eq!(state.error_count(), 0);
        assert_eq!(state.submission_status(), FormSubmissionStatus::Idle);

        state.set_submitting();
        assert!(state.is_submitting);
        assert!(!state.is_success());
        assert_eq!(state.submission_status(), FormSubmissionStatus::Submitting);

        state.set_submitted_success();
        assert!(!state.is_submitting);
        assert!(state.is_success());
        assert_eq!(state.submission_status(), FormSubmissionStatus::Success);
    }

    #[test]
    fn lifecycle_submitting_to_failure() {
        let mut state = FormState::submitting();
        state.set_submitted_failure("Network error");
        assert!(!state.is_submitting);
        assert!(!state.is_success());
        assert!(state.has_errors());
        assert_eq!(state.error_count(), 1);
        assert_eq!(
            state.submission_status(),
            FormSubmissionStatus::Failure("Network error".to_string())
        );
        assert_eq!(state.first_error(), Some("Network error"));
    }

    #[test]
    fn field_errors_query() {
        let state = FormState::idle()
            .with_field_error("email", "Invalid email")
            .with_field_error("name", "Required");
        assert!(state.is_field_invalid("email"));
        assert_eq!(state.field_error("email"), Some("Invalid email"));
        assert!(!state.is_field_invalid("password"));
        assert_eq!(state.field_error("password"), None);
        assert_eq!(state.first_error(), Some("Invalid email"));
        assert_eq!(state.all_errors(), vec!["Invalid email", "Required"]);
        assert_eq!(state.error_count(), 2);
    }

    #[test]
    fn set_field_errors_replaces() {
        let mut state = FormState::submitting();
        state.set_field_errors(vec![FieldError {
            field: "slug".into(),
            message: "Already taken".into(),
        }]);
        assert!(!state.is_submitting);
        assert!(!state.is_success());
        assert!(state.is_field_invalid("slug"));
        assert_eq!(
            state.submission_status(),
            FormSubmissionStatus::Failure("Already taken".to_string())
        );
    }

    #[test]
    fn new_attempt_clears_previous_form_and_field_errors() {
        let mut state = FormState::with_form_error("Old request failed")
            .with_field_error("title", "Old validation error");
        state.set_submitting();
        assert_eq!(state.submission_status(), FormSubmissionStatus::Submitting);
        assert!(!state.has_errors());
        state.set_submitted_failure("New request failed");
        assert_eq!(state.all_errors(), vec!["New request failed"]);
    }

    #[test]
    fn replacement_validation_result_does_not_keep_previous_form_error() {
        let mut state = FormState::with_form_error("Old network error");
        state.set_field_errors(vec![FieldError::new("title", "Required")]);
        assert_eq!(
            state.submission_status(),
            FormSubmissionStatus::Failure("Required".into())
        );
        assert_eq!(state.error_count(), 1);
    }

    #[test]
    fn reset_clears_everything() {
        let mut state = FormState::with_form_error("Boom").with_field_error("x", "bad");
        state.reset();
        assert!(!state.is_submitting);
        assert!(!state.has_errors());
        assert!(state.is_valid());
        assert!(!state.is_success());
        assert_eq!(state.submission_status(), FormSubmissionStatus::Idle);
    }

    #[test]
    fn clear_field_error_retains_others() {
        let mut state = FormState::idle()
            .with_field_error("email", "Bad email")
            .with_field_error("username", "Too short");

        assert!(!state.is_valid());
        assert_eq!(state.field_errors_for("email"), vec!["Bad email"]);

        state.clear_field_error("email");
        assert!(!state.is_field_invalid("email"));
        assert!(state.is_field_invalid("username"));
        assert!(!state.is_valid());

        state.clear_field_error("username");
        assert!(state.is_valid());
    }

    #[test]
    fn add_and_set_field_error() {
        let mut state = FormState::idle();
        state.add_field_error("title", "Too short");
        state.add_field_error("title", "Must not contain swear words");
        assert_eq!(state.field_errors_for("title").len(), 2);
        assert_eq!(state.field_error_count("title"), 2);

        state.set_field_error("title", "New error");
        assert_eq!(state.field_errors_for("title"), vec!["New error"]);
        assert_eq!(state.field_error_count("title"), 1);
    }

    #[test]
    fn serde_backward_compatibility() {
        let json = r#"{"is_submitting":false,"form_error":null,"field_errors":[]}"#;
        let deserialized: FormState = serde_json::from_str(json).unwrap();
        assert_eq!(deserialized, FormState::idle());
        assert!(!deserialized.is_success());
    }
}
