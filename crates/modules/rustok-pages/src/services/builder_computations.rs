//! Build-selected trusted local computations. No database, actor or publication authority
//! enters either engine; Pages applies its own entrypoint checks and transaction fences.
use std::sync::Arc;

use rustok_api::HostRuntimeContext;
use rustok_core::error::{ErrorKind, RichError};
use rustok_page_builder_ports::{
    render::PageBuilderDocumentRenderingPort, static_landing::PageBuilderStaticLandingPort,
};

use crate::error::{
    PAGE_BUILDER_RENDERER_UNAVAILABLE, PAGE_BUILDER_STATIC_ENGINE_UNAVAILABLE, PagesError,
    PagesResult,
};

#[derive(Clone, Default)]
pub(super) struct BuilderComputations {
    static_landing: Option<Arc<dyn PageBuilderStaticLandingPort>>,
    renderer: Option<Arc<dyn PageBuilderDocumentRenderingPort>>,
}

impl BuilderComputations {
    pub(super) fn from_host(host: Option<&HostRuntimeContext>) -> Self {
        let Some(host) = host else {
            return Self::default();
        };
        Self {
            static_landing: host
                .shared_get::<Option<Arc<dyn PageBuilderStaticLandingPort>>>()
                .unwrap_or_else(|| host.shared_get::<Arc<dyn PageBuilderStaticLandingPort>>()),
            renderer: host
                .shared_get::<Option<Arc<dyn PageBuilderDocumentRenderingPort>>>()
                .unwrap_or_else(|| host.shared_get::<Arc<dyn PageBuilderDocumentRenderingPort>>()),
        }
    }

    pub(super) fn static_landing_opt(&self) -> Option<&dyn PageBuilderStaticLandingPort> {
        self.static_landing.as_deref()
    }

    pub(super) fn static_landing(&self) -> PagesResult<&dyn PageBuilderStaticLandingPort> {
        self.static_landing_opt().ok_or_else(|| {
            unavailable(
                PAGE_BUILDER_STATIC_ENGINE_UNAVAILABLE,
                "Page Builder static engine is unavailable",
            )
        })
    }

    pub(super) fn renderer(&self) -> PagesResult<&dyn PageBuilderDocumentRenderingPort> {
        self.renderer.as_deref().ok_or_else(|| {
            unavailable(
                PAGE_BUILDER_RENDERER_UNAVAILABLE,
                "Page Builder document renderer is unavailable",
            )
        })
    }
}

fn unavailable(code: &'static str, message: &'static str) -> PagesError {
    PagesError::Rich(Box::new(
        RichError::new(ErrorKind::ExternalService, message).with_error_code(code),
    ))
}
