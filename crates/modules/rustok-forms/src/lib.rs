//! # rustok-forms
//!
//! Form submission intake, abuse controls, spam mitigation, and lead triage inbox for the RusToK platform.
//!
//! Exposes REST and GraphQL APIs for dynamic form submissions, rate limiting, honeypot detection,
//! submission state management (`new`, `read`, `handled`, `spam`), and transactional notification dispatch.

#[cfg(feature = "server")]
pub mod controllers;
#[cfg(feature = "server")]
pub mod dto;
#[cfg(feature = "server")]
pub mod entities;
#[cfg(feature = "server")]
pub mod error;
#[cfg(feature = "server")]
pub mod graphql;
#[cfg(feature = "server")]
pub mod http;
#[cfg(feature = "migrations")]
pub mod migrations;
#[cfg(feature = "server")]
pub mod module;
#[cfg(feature = "server")]
pub mod openapi;
#[cfg(feature = "server")]
pub mod services;

#[cfg(all(test, feature = "server"))]
mod contract_tests;

#[cfg(feature = "server")]
pub use dto::{
    FormSubmissionResponse, FormSubmissionState, ListFormSubmissionsFilter, SubmitFormResponse,
    UpdateFormSubmissionStateInput,
};
#[cfg(feature = "server")]
pub use entities::FormSubmission;
#[cfg(feature = "server")]
pub use error::{FormsError, FormsResult};
#[cfg(feature = "server")]
pub use graphql::{FormsMutation, FormsQuery};
#[cfg(feature = "server")]
pub use module::FormsModule;
#[cfg(feature = "server")]
pub use services::{
    FORM_HONEYPOT_FIELD, FORM_SUBMIT_RATE_LIMIT, FORM_SUBMIT_RATE_WINDOW_MINUTES,
    FormsNotification, FormsService, MAX_FORM_PAYLOAD_BYTES, MAX_FORM_PAYLOAD_FIELDS,
    notification_from_shared,
};
