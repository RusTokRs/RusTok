use thiserror::Error;

pub type StarterResult<T> = Result<T, StarterError>;

#[derive(Debug, Error)]
pub enum StarterError {
    #[error("Database error: {0}")]
    Database(#[from] sea_orm::DbErr),

    #[error("Serialization error: {0}")]
    Json(#[from] serde_json::Error),

    #[cfg(any(feature = "mod-pages", feature = "mod-navigation"))]
    #[error("Channel domain error: {0}")]
    Channel(#[from] rustok_channel::ChannelError),

    #[cfg(feature = "mod-pages")]
    #[error("Pages domain error: {0}")]
    Pages(#[from] rustok_pages::error::PagesError),

    #[cfg(feature = "mod-blog")]
    #[error("Blog domain error: {0}")]
    Blog(#[from] rustok_blog::BlogError),

    #[cfg(feature = "mod-forum")]
    #[error("Forum domain error: {0:?}")]
    Forum(#[from] rustok_forum::error::ForumError),

    #[error("Starter contains data for the uninstalled module '{0}'")]
    ModuleNotInstalled(&'static str),

    #[cfg(feature = "mod-navigation")]
    #[error("Navigation domain error: {0}")]
    Navigation(#[from] rustok_navigation::error::NavigationError),

    #[error("Validation error: {0}")]
    Validation(String),

    #[error("Tenant not found: {0}")]
    TenantNotFound(String),

    #[error("Starter blueprint not found: {0}")]
    BlueprintNotFound(String),

    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),
}
