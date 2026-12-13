mod core;
mod i18n;
mod model;
mod transport;
mod ui;

pub use i18n::translate_ui;
pub use ui::DigitalKeyAdmin;

#[cfg(test)]
mod tests;
