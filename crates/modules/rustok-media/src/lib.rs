//! # RusToK Media Module
//!
//! Media asset management for RusTok — uploads, image transformations, metadata,
//! translations, and transport-neutral asset ports.
//!
//! The `migrations` feature exposes the owner schema contribution without
//! compiling the Media runtime. The default `server` feature includes it.

#[cfg(feature = "server")]
pub use rustok_media_ports::*;

#[cfg(feature = "server")]
pub const PROFILE_IMAGE_MAX_BYTES: u64 = 512 * 1024;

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
pub mod image;
#[cfg(feature = "server")]
pub mod lifecycle;
#[cfg(feature = "migrations")]
pub mod migrations;
#[cfg(feature = "server")]
pub mod module;
#[cfg(feature = "server")]
pub mod ports;
#[cfg(feature = "server")]
pub mod public_image;
#[cfg(feature = "server")]
pub mod service;
#[cfg(feature = "server")]
pub mod storage_inventory;
#[cfg(feature = "server")]
mod translation_evidence;
#[cfg(feature = "server")]
pub mod translation_target;

#[cfg(all(test, feature = "server"))]
mod contract_tests;

#[cfg(feature = "server")]
pub use dto::{
    ALLOWED_MIME_PREFIXES, ApplyExactMediaTranslationInput, CreateRenditionInput, DEFAULT_MAX_SIZE,
    MediaAssetReference, MediaAssetReferenceAdmission, MediaAssetReferenceAdmissionState,
    MediaAssetReferenceInput, MediaImageDeliveryProfile, MediaImageDescriptor, MediaItem,
    MediaRenditionItem, MediaTranslationItem, NormalizedTranslationInput,
    PrepareUploadSessionInput, PreparedUploadSession, UploadInput, UpsertTranslationInput,
};
#[cfg(feature = "server")]
pub use entities::{
    asset, asset_reference, blob, media_translation, rendition, translation_change, upload_session,
};
#[cfg(feature = "server")]
pub use error::{MediaError, Result};
#[cfg(feature = "server")]
pub use graphql::{MediaMutation, MediaQuery};
#[cfg(feature = "server")]
pub use image::{
    CropRect, ImageBackground, ImageOutput, ImageOutputFormat, ImageProcessingError,
    ImageProcessingLimits, ImageRecipe, ImageResize, ImageWorker, QuarterTurn, inspect_image,
};
#[cfg(feature = "server")]
pub use lifecycle::{AssetState, BlobState, RenditionState, UploadState};
#[cfg(feature = "server")]
pub use module::MediaModule;
#[cfg(feature = "server")]
pub use ports::{
    MEDIA_OWNER_STREAMING_UPLOAD_PATH, MediaAssetPorts, MediaAssetReadPort,
    MediaAssetReferenceListPage, MediaAssetReferenceListRequest, MediaAssetReferenceLookupRequest,
    MediaAssetReferenceLookupResult, MediaAssetWritePort, MediaOwnReadyImageProvider,
    MediaOwnReadyImageReadPort, MediaReconciliationRequest, MediaUploadRequest, MediaUploadTarget,
    MediaUploadTransport,
};
#[cfg(feature = "server")]
pub use public_image::{
    MEDIA_PUBLIC_IMAGE_PATH_PREFIX, MediaPublicImageAsset, MediaPublicImageBody,
    MediaPublicImageProvider, MediaPublicImageReadPort, MediaPublicImageService, public_image_path,
};
#[cfg(feature = "server")]
pub use service::{
    MediaReconciliationDecision, MediaService, MediaUsageSnapshot, load_media_usage_snapshot,
};
#[cfg(feature = "server")]
pub use translation_target::MediaTranslationTargetProvider;
