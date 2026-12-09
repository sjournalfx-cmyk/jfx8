//! Provider implementations, mirroring `providers/__init__.py`.

pub mod base;
pub mod forexfactory_export;
pub mod html;
pub mod saved_html;

// Re-export the legacy provider names at the module root.
pub use base::{EconomicCalendarProvider, FetchOptions};
pub use forexfactory_export::ForexFactoryExportProvider;
pub use html::ForexFactoryHtmlProvider;
pub use saved_html::SavedHtmlProvider;
