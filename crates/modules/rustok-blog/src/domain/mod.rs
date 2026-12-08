//! Transport- and persistence-independent Blog domain policies.

pub use rustok_blog_migrations::BLOG_CATEGORY_SETTINGS_MAX_BYTES;

pub(crate) mod comment_policy;
pub mod normalization;
pub mod richtext;
pub mod state_machine;

#[cfg(test)]
mod state_machine_proptest;
