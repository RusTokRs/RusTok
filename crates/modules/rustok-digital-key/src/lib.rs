//! Embedded owner of digital key stock and fulfilment intake.

#![doc = include_str!("../CRATE_API.md")]

#[cfg(feature = "server")]
pub mod controllers;
#[cfg(feature = "server")]
mod dto;
#[cfg(feature = "server")]
pub mod error;
pub mod migrations;
mod module;
#[cfg(feature = "server")]
mod services;

pub use module::DigitalKeyModule;

#[cfg(test)]
mod tests;
