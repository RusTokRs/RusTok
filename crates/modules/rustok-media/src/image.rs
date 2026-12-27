use std::{
    io::Cursor,
    sync::{Arc, OnceLock},
    time::Duration,
};

use fast_image_resize::{IntoImageView, Resizer, images::Image};
use image::{
    AnimationDecoder, DynamicImage, ExtendedColorType, GenericImageView, ImageDecoder,
    ImageEncoder, ImageFormat, ImageReader, RgbaImage, metadata::Orientation,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;
use tokio::sync::Semaphore;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImageOutputFormat {
    Jpeg,
    Png,
    Webp,
    Avif,
}

impl ImageOutputFormat {
    pub const fn extension(self) -> &'static str {
        match self {
            Self::Jpeg => "jpg",
            Self::Png => "png",
            Self::Webp => "webp",
            Self::Avif => "avif",
        }
    }

    pub const fn mime_type(self) -> &'static str {
        match self {
            Self::Jpeg => "image/jpeg",
            Self::Png => "image/png",
            Self::Webp => "image/webp",
            Self::Avif => "image/avif",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImageBackground {
    pub red: u8,
    pub green: u8,
    pub blue: u8,
}

impl Default for ImageBackground {
    fn default() -> Self {
        Self {
            red: 255,
            green: 255,
            blue: 255,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CropRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImageResize {
    pub width: u32,
    pub height: u32,
    #[serde(default)]
    pub cover: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum QuarterTurn {
    #[default]
    None,
    Clockwise90,
    Clockwise180,
    Clockwise270,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImageRecipe {
    #[serde(default)]
    pub crop: Option<CropRect>,
    #[serde(default)]
    pub resize: Option<ImageResize>,
    #[serde(default)]
    pub rotate: QuarterTurn,
    #[serde(default)]
    pub flip_horizontal: bool,
    #[serde(default)]
    pub flip_vertical: bool,
    pub output: ImageOutputFormat,
    pub quality: u8,
    /// Matte used when a format without alpha support is requested.
    #[serde(default)]
    pub background: ImageBackground,
    #[serde(default = "default_strip_metadata")]
    pub strip_metadata: bool,
}

fn default_strip_metadata() -> bool {
    true
}

impl ImageRecipe {
    pub fn validate(&self, limits: ImageProcessingLimits) -> Result<(), ImageProcessingError> {
        if !(1..=100).contains(&self.quality) {
            return Err(ImageProcessingError::InvalidRecipe(
                "quality must be between 1 and 100".to_string(),
            ));
        }
        if !self.strip_metadata {
            return Err(ImageProcessingError::InvalidRecipe(
                "metadata preservation is not enabled by Media policy".to_string(),
            ));
        }
        if let Some(crop) = self.crop
            && (crop.width == 0 || crop.height == 0)
        {
            return Err(ImageProcessingError::InvalidRecipe(
                "crop dimensions must be non-zero".to_string(),
            ));
        }
        if let Some(resize) = self.resize {
            validate_dimensions(resize.width, resize.height, limits)?;
        }
        Ok(())
    }

    /// SHA-256 over the canonical field-order JSON representation.
    pub fn digest(&self) -> Result<String, ImageProcessingError> {
        let bytes = serde_json::to_vec(self)
            .map_err(|error| ImageProcessingError::RecipeEncoding(error.to_string()))?;
        Ok(hex::encode(Sha256::digest(bytes)))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImageProcessingLimits {
    pub max_input_bytes: usize,
    pub max_output_bytes: usize,
    pub max_width: u32,
    pub max_height: u32,
    pub max_pixels: u64,
    pub max_decoded_bytes: u64,
    pub max_frames: usize,
}

impl Default for ImageProcessingLimits {
    fn default() -> Self {
        Self {
            max_input_bytes: crate::dto::DEFAULT_MAX_SIZE as usize,
            max_output_bytes: 32 * 1024 * 1024,
            max_width: 16_384,
            max_height: 16_384,
            max_pixels: 100_000_000,
            max_decoded_bytes: 256 * 1024 * 1024,
            max_frames: 1,
        }
    }
}

// Pass the owner policy to codec constructors where supported, not only to
// the final raster checks. Codec allocation limits are best-effort; the
// explicit pixel and decoded-buffer checks remain authoritative.
fn decoder_limits(limits: ImageProcessingLimits) -> image::Limits {
    let mut configured = image::Limits::default();
    configured.max_image_width = Some(limits.max_width);
    configured.max_image_height = Some(limits.max_height);
    configured.max_alloc = Some(limits.max_decoded_bytes);
    configured
}

fn bounded_reader(
    input: &[u8],
    format: ImageFormat,
    limits: ImageProcessingLimits,
) -> ImageReader<Cursor<&[u8]>> {
    let mut reader = ImageReader::with_format(Cursor::new(input), format);
    reader.limits(decoder_limits(limits));
    reader
}

// Display geometry follows the same EXIF orientation as rendition processing.
// Do not rotate the original raster just to obtain its metadata dimensions.
fn oriented_dimensions(width: u32, height: u32, orientation: Orientation) -> (u32, u32) {
    match orientation {
        Orientation::Rotate90
        | Orientation::Rotate270
        | Orientation::Rotate90FlipH
        | Orientation::Rotate270FlipH => (height, width),
        _ => (width, height),
    }
}

pub fn inspect_image(
    input: &[u8],
    limits: ImageProcessingLimits,
) -> Result<(u32, u32), ImageProcessingError> {
    if input.is_empty() || input.len() > limits.max_input_bytes {
        return Err(ImageProcessingError::InputBytesLimit {
            actual: input.len(),
            max: limits.max_input_bytes,
        });
    }
    let format = image::guess_format(input)?;
    let mut decoder = bounded_reader(input, format, limits).into_decoder()?;
    let (width, height) = decoder.dimensions();
    validate_dimensions(width, height, limits)?;
    validate_decoded_bytes(decoder.total_bytes(), limits)?;
    let dimensions = oriented_dimensions(width, height, decoder.orientation()?);
    validate_dimensions(dimensions.0, dimensions.1, limits)?;
    Ok(dimensions)
}

// Upload admission decodes the primary raster, not merely its header.
// Animated originals remain unchanged; this does not validate every later frame/page.
fn validate_upload_image(
    input: &[u8],
    limits: ImageProcessingLimits,
) -> Result<(u32, u32), ImageProcessingError> {
    if input.is_empty() || input.len() > limits.max_input_bytes {
        return Err(ImageProcessingError::InputBytesLimit {
            actual: input.len(),
            max: limits.max_input_bytes,
        });
    }
    let mut decoder = bounded_reader(input, image::guess_format(input)?, limits).into_decoder()?;
    let (width, height) = decoder.dimensions();
    validate_dimensions(width, height, limits)?;
    validate_decoded_bytes(decoder.total_bytes(), limits)?;
    let orientation = decoder.orientation()?;
    let dimensions = oriented_dimensions(width, height, orientation);
    validate_dimensions(dimensions.0, dimensions.1, limits)?;
    // Admission still decodes the primary raster in full. The original bytes
    // and metadata remain unchanged; only the stored geometry is normalized.
    let decoded = DynamicImage::from_decoder(decoder)?;
    let (width, height) = decoded.dimensions();
    Ok(oriented_dimensions(width, height, orientation))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageOutput {
    pub bytes: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub mime_type: &'static str,
    pub extension: &'static str,
    pub recipe_digest: String,
}

pub fn process_image(
    input: &[u8],
    recipe: &ImageRecipe,
    limits: ImageProcessingLimits,
) -> Result<ImageOutput, ImageProcessingError> {
    recipe.validate(limits)?;
    if input.is_empty() || input.len() > limits.max_input_bytes {
        return Err(ImageProcessingError::InputBytesLimit {
            actual: input.len(),
            max: limits.max_input_bytes,
        });
    }

    if limits.max_frames != 1 {
        return Err(ImageProcessingError::InvalidLimits(
            "Media rendition processing supports exactly one frame".to_string(),
        ));
    }

    let format = image::guess_format(input)?;
    ensure_single_frame(input, format, limits)?;
    let mut decoder = bounded_reader(input, format, limits).into_decoder()?;
    let (source_width, source_height) = decoder.dimensions();
    validate_dimensions(source_width, source_height, limits)?;
    validate_decoded_bytes(decoder.total_bytes(), limits)?;
    let orientation = decoder.orientation()?;
    let (width, height) = oriented_dimensions(source_width, source_height, orientation);
    validate_dimensions(width, height, limits)?;
    let mut image = DynamicImage::from_decoder(decoder)?;
    image.apply_orientation(orientation);

    if let Some(crop) = recipe.crop {
        let right = crop.x.checked_add(crop.width);
        let bottom = crop.y.checked_add(crop.height);
        if right.is_none_or(|right| right > image.width())
            || bottom.is_none_or(|bottom| bottom > image.height())
        {
            return Err(ImageProcessingError::InvalidRecipe(
                "crop rectangle is outside the decoded image".to_string(),
            ));
        }
        image = image.crop_imm(crop.x, crop.y, crop.width, crop.height);
    }

    image = match recipe.rotate {
        QuarterTurn::None => image,
        QuarterTurn::Clockwise90 => image.rotate90(),
        QuarterTurn::Clockwise180 => image.rotate180(),
        QuarterTurn::Clockwise270 => image.rotate270(),
    };
    if recipe.flip_horizontal {
        image = image.fliph();
    }
    if recipe.flip_vertical {
        image = image.flipv();
    }
    // Validate the actual output geometry before allocating the resized
    // raster or invoking the encoder. Containment bounds are not necessarily
    // the output dimensions, and a crop can make a large source admissible.
    let (width, height) = match recipe.resize {
        Some(resize) => resize_dimensions(image.width(), image.height(), resize),
        None => image.dimensions(),
    };
    validate_encoder_dimensions(width, height, recipe.output)?;
    if let Some(resize) = recipe.resize {
        image = resize_rgba(image, resize, limits)?;
    }

    let (width, height) = image.dimensions();
    validate_dimensions(width, height, limits)?;
    // Every encoder materializes RGBA8, even for a grayscale or RGB source.
    validate_rgba_bytes(width, height, limits)?;
    let bytes = encode_image(image, recipe)?;
    if bytes.len() > limits.max_output_bytes {
        return Err(ImageProcessingError::OutputBytesLimit {
            actual: bytes.len(),
            max: limits.max_output_bytes,
        });
    }
    Ok(ImageOutput {
        bytes,
        width,
        height,
        mime_type: recipe.output.mime_type(),
        extension: recipe.output.extension(),
        recipe_digest: recipe.digest()?,
    })
}

fn ensure_single_frame(
    input: &[u8],
    format: ImageFormat,
    limits: ImageProcessingLimits,
) -> Result<(), ImageProcessingError> {
    let frames = match format {
        ImageFormat::Gif => {
            let mut decoder = image::codecs::gif::GifDecoder::new(Cursor::new(input))?;
            let (width, height) = decoder.dimensions();
            validate_dimensions(width, height, limits)?;
            let frame_bytes = u64::from(width)
                .checked_mul(u64::from(height))
                .and_then(|pixels| pixels.checked_mul(4))
                .ok_or(ImageProcessingError::DecodedBytesLimit {
                    actual: u64::MAX,
                    max: limits.max_decoded_bytes,
                })?;
            validate_decoded_bytes(frame_bytes, limits)?;
            decoder.set_limits(decoder_limits(limits))?;
            let mut frames = decoder.into_frames();
            let first = usize::from(frames.next().transpose()?.is_some());
            let second = usize::from(frames.next().transpose()?.is_some());
            first + second
        }
        ImageFormat::WebP => {
            let mut decoder = image::codecs::webp::WebPDecoder::new(Cursor::new(input))?;
            let (width, height) = decoder.dimensions();
            validate_dimensions(width, height, limits)?;
            validate_decoded_bytes(decoder.total_bytes(), limits)?;
            decoder.set_limits(decoder_limits(limits))?;
            usize::from(decoder.has_animation()) + 1
        }
        ImageFormat::Png => {
            let decoder = image::codecs::png::PngDecoder::with_limits(
                Cursor::new(input),
                decoder_limits(limits),
            )?;
            let (width, height) = decoder.dimensions();
            validate_dimensions(width, height, limits)?;
            validate_decoded_bytes(decoder.total_bytes(), limits)?;
            if decoder.is_apng()? {
                return Err(ImageProcessingError::InvalidRecipe(
                    "animated PNG rendition input is not supported".to_string(),
                ));
            }
            1
        }
        ImageFormat::Tiff => {
            // image's TIFF adapter exposes only the first raster. Consult
            // the same underlying codec's IFD chain without decoding later
            // pages, so a single-frame recipe cannot silently discard them.
            let invalid_tiff =
                |_| ImageProcessingError::InvalidRecipe("invalid TIFF rendition input".to_string());
            let mut decoder =
                tiff::decoder::Decoder::new(Cursor::new(input)).map_err(invalid_tiff)?;
            let (width, height) = decoder.dimensions().map_err(invalid_tiff)?;
            validate_dimensions(width, height, limits)?;
            usize::from(decoder.more_images()) + 1
        }
        _ => 1,
    };
    if frames > limits.max_frames {
        return Err(ImageProcessingError::FrameLimit {
            actual_at_least: frames,
            max: limits.max_frames,
        });
    }
    Ok(())
}

fn encode_image(
    image: DynamicImage,
    recipe: &ImageRecipe,
) -> Result<Vec<u8>, ImageProcessingError> {
    let (width, height) = image.dimensions();
    // Reuse an existing RGBA8 allocation (notably the resize result).
    // Other raster types are consumed during conversion rather than retained
    // beside the converted buffer throughout encoding.
    let rgba = image.into_rgba8();
    match recipe.output {
        ImageOutputFormat::Jpeg => {
            let rgb = flatten_alpha(&rgba, recipe.background);
            drop(rgba);
            mozjpeg_rs::Encoder::progressive_balanced()
                .quality(recipe.quality)
                .encode_rgb(&rgb, width, height)
                .map_err(|error| ImageProcessingError::Encoder(error.to_string()))
        }
        ImageOutputFormat::Png => {
            let mut encoded = Vec::new();
            image::codecs::png::PngEncoder::new(&mut encoded).write_image(
                rgba.as_raw(),
                width,
                height,
                ExtendedColorType::Rgba8,
            )?;
            drop(rgba);
            let preset = match recipe.quality {
                1..=49 => 1,
                50..=84 => 2,
                _ => 3,
            };
            let mut options = oxipng::Options::from_preset(preset);
            options.strip = oxipng::StripChunks::All;
            oxipng::optimize_from_memory(&encoded, &options)
                .map_err(|error| ImageProcessingError::Encoder(error.to_string()))
        }
        ImageOutputFormat::Webp => {
            let encoded = webp::Encoder::from_rgba(rgba.as_raw(), width, height)
                .encode_simple(false, f32::from(recipe.quality))
                .map_err(|error| ImageProcessingError::Encoder(format!("{error:?}")))?;
            Ok(encoded.to_vec())
        }
        ImageOutputFormat::Avif => {
            let mut encoded = Vec::new();
            image::codecs::avif::AvifEncoder::new_with_speed_quality(
                &mut encoded,
                6,
                recipe.quality,
            )
            .with_num_threads(Some(1))
            .write_image(rgba.as_raw(), width, height, ExtendedColorType::Rgba8)?;
            Ok(encoded)
        }
    }
}

fn flatten_alpha(image: &RgbaImage, background: ImageBackground) -> Vec<u8> {
    let capacity = (image.width() as usize)
        .saturating_mul(image.height() as usize)
        .saturating_mul(3);
    let mut rgb = Vec::with_capacity(capacity);
    for pixel in image.pixels() {
        let alpha = u16::from(pixel[3]);
        for (foreground, background) in
            pixel.0[..3]
                .iter()
                .zip([background.red, background.green, background.blue])
        {
            let blended =
                (u16::from(*foreground) * alpha + u16::from(background) * (255 - alpha) + 127)
                    / 255;
            rgb.push(blended as u8);
        }
    }
    rgb
}

// Dropping a Tokio JoinHandle detaches its task. Cancel queued CPU work
// instead when the calling future is dropped (including an outer deadline).
// Tokio cannot interrupt a started blocking job; its closure owns the permit.
struct AbortBlockingOnDrop(tokio::task::AbortHandle);

impl Drop for AbortBlockingOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

#[derive(Debug, Clone)]
pub struct ImageWorker {
    permits: Arc<Semaphore>,
    timeout: Duration,
    limits: ImageProcessingLimits,
}

impl ImageWorker {
    pub fn production() -> Self {
        // Services are constructed per request, so a per-instance semaphore
        // does not bound process-wide decoding/encoding concurrency.
        // Clone the shared worker; explicit custom workers remain isolated.
        static PRODUCTION: OnceLock<ImageWorker> = OnceLock::new();
        PRODUCTION
            .get_or_init(|| {
                let parallelism = std::thread::available_parallelism()
                    .map(usize::from)
                    .unwrap_or(2);
                // INVARIANT: concurrency is in [1, 2], timeout is positive,
                // and the default image limits are valid.
                Self::new(
                    parallelism.div_ceil(2).clamp(1, 2),
                    Duration::from_secs(60),
                    ImageProcessingLimits::default(),
                )
                .expect("production image worker limits are valid")
            })
            .clone()
    }

    pub fn new(
        max_concurrency: usize,
        timeout: Duration,
        limits: ImageProcessingLimits,
    ) -> Result<Self, ImageProcessingError> {
        if !(1..=Semaphore::MAX_PERMITS).contains(&max_concurrency) {
            return Err(ImageProcessingError::InvalidLimits(
                "image worker concurrency is outside the semaphore capacity".to_string(),
            ));
        }
        if timeout.is_zero() || tokio::time::Instant::now().checked_add(timeout).is_none() {
            return Err(ImageProcessingError::InvalidLimits(
                "image worker timeout must be positive and representable".to_string(),
            ));
        }
        if limits.max_input_bytes == 0
            || limits.max_output_bytes == 0
            || limits.max_width == 0
            || limits.max_height == 0
            || limits.max_pixels == 0
            || limits.max_decoded_bytes == 0
            || limits.max_frames != 1
        {
            return Err(ImageProcessingError::InvalidLimits(
                "image worker requires positive resource limits and exactly one frame".to_string(),
            ));
        }
        Ok(Self {
            permits: Arc::new(Semaphore::new(max_concurrency)),
            timeout,
            limits,
        })
    }

    pub async fn process(
        &self,
        input: Vec<u8>,
        recipe: ImageRecipe,
    ) -> Result<ImageOutput, ImageProcessingError> {
        self.process_loaded(async { Ok(bytes::Bytes::from(input)) }, recipe)
            .await
    }

    /// Validate the primary raster on the same bounded blocking pool as
    /// renditions. The caller supplies its upload policy (including profiles).
    pub(crate) async fn validate_upload(
        &self,
        input: bytes::Bytes,
        limits: ImageProcessingLimits,
    ) -> Result<(u32, u32), ImageProcessingError> {
        self.run_loaded(async { Ok(input) }, move |input| {
            validate_upload_image(&input, limits)
        })
        .await
    }

    /// Admit a rendition before polling its source loader. The same permit
    /// covers source buffering, hashing and blocking image processing.
    pub(crate) async fn process_loaded<E>(
        &self,
        load: impl std::future::Future<Output = Result<bytes::Bytes, E>>,
        recipe: ImageRecipe,
    ) -> Result<ImageOutput, E>
    where
        E: From<ImageProcessingError>,
    {
        let limits = self.limits;
        recipe.validate(limits).map_err(E::from)?;
        self.run_loaded(load, move |input| process_image(&input, &recipe, limits))
            .await
    }

    async fn run_loaded<T, E>(
        &self,
        load: impl std::future::Future<Output = Result<bytes::Bytes, E>>,
        process: impl FnOnce(bytes::Bytes) -> Result<T, ImageProcessingError> + Send + 'static,
    ) -> Result<T, E>
    where
        T: Send + 'static,
        E: From<ImageProcessingError>,
    {
        let deadline = tokio::time::Instant::now()
            .checked_add(self.timeout)
            .ok_or_else(|| {
                E::from(ImageProcessingError::InvalidLimits(
                    "image worker deadline is not representable".to_string(),
                ))
            })?;
        let permit = tokio::time::timeout_at(deadline, self.permits.clone().acquire_owned())
            .await
            .map_err(|_| E::from(ImageProcessingError::Timeout))?
            .map_err(|_| E::from(ImageProcessingError::WorkerClosed))?;
        let input = tokio::time::timeout_at(deadline, load)
            .await
            .map_err(|_| E::from(ImageProcessingError::Timeout))??;
        let mut task = tokio::task::spawn_blocking(move || {
            let _permit = permit;
            process(input)
        });
        let _abort_on_drop = AbortBlockingOnDrop(task.abort_handle());
        match tokio::time::timeout_at(deadline, &mut task).await {
            Ok(result) => result
                .map_err(|error| E::from(ImageProcessingError::WorkerJoin(error.to_string())))?
                .map_err(E::from),
            Err(_) => Err(E::from(ImageProcessingError::Timeout)),
        }
    }
}

fn resize_rgba(
    image: DynamicImage,
    resize: ImageResize,
    limits: ImageProcessingLimits,
) -> Result<DynamicImage, ImageProcessingError> {
    let (target_width, target_height) = resize_dimensions(image.width(), image.height(), resize);
    validate_rgba_bytes(image.width(), image.height(), limits)?;
    validate_dimensions(target_width, target_height, limits)?;
    validate_rgba_bytes(target_width, target_height, limits)?;
    let source = DynamicImage::ImageRgba8(image.into_rgba8());
    let pixel_type = source
        .pixel_type()
        .ok_or(ImageProcessingError::UnsupportedPixelType)?;
    let mut destination = Image::new(target_width, target_height, pixel_type);
    let mut resizer = Resizer::new();
    let options = resize
        .cover
        .then(|| fast_image_resize::ResizeOptions::new().fit_into_destination(Some((0.5, 0.5))));
    resizer.resize(&source, &mut destination, options.as_ref())?;
    let buffer = RgbaImage::from_raw(target_width, target_height, destination.into_vec())
        .ok_or(ImageProcessingError::UnsupportedPixelType)?;
    Ok(DynamicImage::ImageRgba8(buffer))
}

fn resize_dimensions(width: u32, height: u32, resize: ImageResize) -> (u32, u32) {
    if resize.cover {
        (resize.width, resize.height)
    } else {
        contained_dimensions(width, height, resize.width, resize.height)
    }
}

fn validate_encoder_dimensions(
    width: u32,
    height: u32,
    output: ImageOutputFormat,
) -> Result<(), ImageProcessingError> {
    // libwebp's WEBP_MAX_DIMENSION is inclusive and smaller than Media's
    // general 16,384-pixel dimension limit.
    const WEBP_MAX_DIMENSION: u32 = 16_383;
    if output == ImageOutputFormat::Webp
        && (width > WEBP_MAX_DIMENSION || height > WEBP_MAX_DIMENSION)
    {
        return Err(ImageProcessingError::InvalidRecipe(format!(
            "WebP output dimensions {width}x{height} exceed the encoder limit of {WEBP_MAX_DIMENSION} pixels per side"
        )));
    }
    Ok(())
}

fn contained_dimensions(
    source_width: u32,
    source_height: u32,
    max_width: u32,
    max_height: u32,
) -> (u32, u32) {
    if source_width == 0 || source_height == 0 {
        return (max_width.max(1), max_height.max(1));
    }
    let width_limited = u64::from(max_width) * u64::from(source_height)
        <= u64::from(max_height) * u64::from(source_width);
    if width_limited {
        let height = (u64::from(source_height) * u64::from(max_width) / u64::from(source_width))
            .max(1) as u32;
        (max_width.max(1), height)
    } else {
        let width = (u64::from(source_width) * u64::from(max_height) / u64::from(source_height))
            .max(1) as u32;
        (width, max_height.max(1))
    }
}

fn validate_dimensions(
    width: u32,
    height: u32,
    limits: ImageProcessingLimits,
) -> Result<(), ImageProcessingError> {
    let pixels = u64::from(width) * u64::from(height);
    if width == 0
        || height == 0
        || width > limits.max_width
        || height > limits.max_height
        || pixels > limits.max_pixels
    {
        return Err(ImageProcessingError::DimensionLimit {
            width,
            height,
            max_width: limits.max_width,
            max_height: limits.max_height,
            max_pixels: limits.max_pixels,
        });
    }
    Ok(())
}

fn validate_rgba_bytes(
    width: u32,
    height: u32,
    limits: ImageProcessingLimits,
) -> Result<(), ImageProcessingError> {
    let bytes = u64::from(width)
        .checked_mul(u64::from(height))
        .and_then(|pixels| pixels.checked_mul(4))
        .ok_or(ImageProcessingError::DecodedBytesLimit {
            actual: u64::MAX,
            max: limits.max_decoded_bytes,
        })?;
    validate_decoded_bytes(bytes, limits)
}

fn validate_decoded_bytes(
    decoded_bytes: u64,
    limits: ImageProcessingLimits,
) -> Result<(), ImageProcessingError> {
    if decoded_bytes > limits.max_decoded_bytes {
        return Err(ImageProcessingError::DecodedBytesLimit {
            actual: decoded_bytes,
            max: limits.max_decoded_bytes,
        });
    }
    Ok(())
}

#[derive(Debug, Error)]
pub enum ImageProcessingError {
    #[error("invalid image recipe: {0}")]
    InvalidRecipe(String),
    #[error("image input is {actual} bytes; maximum is {max}")]
    InputBytesLimit { actual: usize, max: usize },
    #[error("image output is {actual} bytes; maximum is {max}")]
    OutputBytesLimit { actual: usize, max: usize },
    #[error("decoded image requires {actual} bytes; maximum is {max}")]
    DecodedBytesLimit { actual: u64, max: u64 },
    #[error("image has at least {actual_at_least} frames; maximum is {max}")]
    FrameLimit { actual_at_least: usize, max: usize },
    #[error(
        "image dimensions {width}x{height} exceed limits {max_width}x{max_height} or {max_pixels} pixels"
    )]
    DimensionLimit {
        width: u32,
        height: u32,
        max_width: u32,
        max_height: u32,
        max_pixels: u64,
    },
    #[error("unsupported decoded pixel type")]
    UnsupportedPixelType,
    #[error("image codec error: {0}")]
    Codec(#[from] image::ImageError),
    #[error("image resize error: {0}")]
    Resize(#[from] fast_image_resize::ResizeError),
    #[error("image encoder error: {0}")]
    Encoder(String),
    #[error("recipe encoding error: {0}")]
    RecipeEncoding(String),
    #[error("invalid image worker limits: {0}")]
    InvalidLimits(String),
    #[error("image worker timed out")]
    Timeout,
    #[error("image worker is closed")]
    WorkerClosed,
    #[error("image worker task failed: {0}")]
    WorkerJoin(String),
}

impl ImageProcessingError {
    /// Operational failures are not evidence of invalid input. Retrying a
    /// bounded worker is safe; permanent content/policy errors stay terminal.
    pub(crate) fn is_operational(&self) -> bool {
        matches!(
            self,
            Self::Timeout
                | Self::WorkerClosed
                | Self::WorkerJoin(_)
                | Self::InvalidLimits(_)
                | Self::Encoder(_)
                | Self::RecipeEncoding(_)
        )
    }
}

#[cfg(test)]
mod tests {
    use image::{ImageBuffer, Rgba};

    use super::*;

    fn png(width: u32, height: u32) -> Vec<u8> {
        let source = DynamicImage::ImageRgba8(ImageBuffer::from_pixel(
            width,
            height,
            Rgba([10, 20, 30, 255]),
        ));
        let mut bytes = Cursor::new(Vec::new());
        source.write_to(&mut bytes, ImageFormat::Png).unwrap();
        bytes.into_inner()
    }

    fn recipe() -> ImageRecipe {
        ImageRecipe {
            crop: None,
            resize: Some(ImageResize {
                width: 200,
                height: 200,
                cover: false,
            }),
            rotate: QuarterTurn::None,
            flip_horizontal: false,
            flip_vertical: false,
            output: ImageOutputFormat::Png,
            quality: 85,
            background: ImageBackground::default(),
            strip_metadata: true,
        }
    }

    #[test]
    fn recipe_digest_is_deterministic() {
        let recipe = recipe();
        assert_eq!(recipe.digest().unwrap(), recipe.digest().unwrap());
    }

    #[test]
    fn resize_preserves_aspect_ratio_without_updating_original() {
        let input = png(400, 200);
        let output = process_image(&input, &recipe(), ImageProcessingLimits::default()).unwrap();
        assert_eq!((output.width, output.height), (200, 100));
        assert_eq!(
            image::load_from_memory(&input).unwrap().dimensions(),
            (400, 200)
        );
    }

    #[test]
    fn rejects_resource_limit_before_processing() {
        let limits = ImageProcessingLimits {
            max_input_bytes: 8,
            ..ImageProcessingLimits::default()
        };
        assert!(matches!(
            process_image(&png(2, 2), &recipe(), limits),
            Err(ImageProcessingError::InputBytesLimit { .. })
        ));
    }

    #[test]
    fn all_output_formats_are_deterministic_and_decodable() {
        let input = png(16, 8);
        for format in [
            ImageOutputFormat::Jpeg,
            ImageOutputFormat::Png,
            ImageOutputFormat::Webp,
            ImageOutputFormat::Avif,
        ] {
            let mut recipe = recipe();
            recipe.resize = None;
            recipe.output = format;
            let first = process_image(&input, &recipe, ImageProcessingLimits::default()).unwrap();
            let second = process_image(&input, &recipe, ImageProcessingLimits::default()).unwrap();
            assert_eq!(first.bytes, second.bytes, "{format:?} output changed");
            let expected_digest = match format {
                ImageOutputFormat::Jpeg => {
                    Some("cfa3d0c44aab3eab0951bb310dc6ce926359c26635297806572a077c39684e97")
                }
                ImageOutputFormat::Png => {
                    Some("993a5e2ad1e67b33630e77fcf053435d60fa5b41c8a5383c597a19839950db6f")
                }
                // WebP output is deterministic but encoder-specific; the codec is
                // replaceable, so its byte representation is not a media contract.
                ImageOutputFormat::Webp => None,
                ImageOutputFormat::Avif => {
                    Some("0135335872a973e4a3e5fd855082e364ba9b2cd069bc0a868e3c63b8eed02b77")
                }
            };
            if let Some(expected_digest) = expected_digest {
                assert_eq!(hex::encode(Sha256::digest(&first.bytes)), expected_digest);
            }
            if format == ImageOutputFormat::Avif {
                assert_eq!(&first.bytes[4..12], b"ftypavif");
                continue;
            }
            assert_eq!(
                image::load_from_memory_with_format(
                    &first.bytes,
                    match format {
                        ImageOutputFormat::Jpeg => ImageFormat::Jpeg,
                        ImageOutputFormat::Png => ImageFormat::Png,
                        ImageOutputFormat::Webp => ImageFormat::WebP,
                        ImageOutputFormat::Avif => unreachable!(),
                    }
                )
                .unwrap()
                .dimensions(),
                (16, 8)
            );
        }
    }

    #[test]
    fn webp_encoder_limit_applies_to_actual_output_geometry() {
        let limits = ImageProcessingLimits::default();
        let mut output_recipe = recipe();
        output_recipe.output = ImageOutputFormat::Webp;
        for (width, height) in [(16_384, 1), (1, 16_384)] {
            output_recipe.resize = Some(ImageResize {
                width,
                height,
                cover: true,
            });
            let error = process_image(&png(2, 2), &output_recipe, limits).unwrap_err();
            assert!(matches!(&error, ImageProcessingError::InvalidRecipe(_)));
            assert!(!error.is_operational());
        }
        assert!(validate_encoder_dimensions(16_383, 1, ImageOutputFormat::Webp).is_ok());
        assert!(validate_encoder_dimensions(16_384, 1, ImageOutputFormat::Png).is_ok());

        // The requested bounding box is not the actual contained output.
        output_recipe.resize = Some(ImageResize {
            width: 16_384,
            height: 2,
            cover: false,
        });
        let output = process_image(&png(2, 2), &output_recipe, limits).unwrap();
        assert_eq!((output.width, output.height), (2, 2));

        // Large originals remain usable when a crop brings the result within
        // the encoder limit. Without that crop the same input is rejected.
        let input = png(16_384, 1);
        output_recipe.resize = None;
        assert!(matches!(
            process_image(&input, &output_recipe, limits),
            Err(ImageProcessingError::InvalidRecipe(_))
        ));
        output_recipe.crop = Some(CropRect {
            x: 16_382,
            y: 0,
            width: 2,
            height: 1,
        });
        let output = process_image(&input, &output_recipe, limits).unwrap();
        assert_eq!((output.width, output.height), (2, 1));
    }

    #[test]
    fn consuming_encoder_preserves_raster_conversion_and_alpha() {
        let mut output_recipe = recipe();
        output_recipe.resize = None;
        let rgb = ImageBuffer::from_pixel(4, 2, image::Rgb([10, 20, 30]));
        for format in [
            ImageOutputFormat::Jpeg,
            ImageOutputFormat::Png,
            ImageOutputFormat::Webp,
            ImageOutputFormat::Avif,
        ] {
            output_recipe.output = format;
            let rgb_input = DynamicImage::ImageRgb8(rgb.clone());
            let rgba_input = DynamicImage::ImageRgba8(rgb_input.to_rgba8());
            assert_eq!(
                encode_image(rgb_input, &output_recipe).unwrap(),
                encode_image(rgba_input, &output_recipe).unwrap(),
                "{format:?} must encode equivalent rasters identically",
            );
        }
        output_recipe.output = ImageOutputFormat::Png;
        let pixels = ImageBuffer::from_fn(4, 2, |x, _| Rgba([30, 60, 90, 64 + x as u8 * 32]));
        let encoded =
            encode_image(DynamicImage::ImageRgba8(pixels.clone()), &output_recipe).unwrap();
        assert_eq!(
            image::load_from_memory(&encoded).unwrap().into_rgba8(),
            pixels
        );
    }

    #[test]
    fn output_limit_is_enforced_after_encoding() {
        let limits = ImageProcessingLimits {
            max_output_bytes: 8,
            ..ImageProcessingLimits::default()
        };
        assert!(matches!(
            process_image(&png(16, 16), &recipe(), limits),
            Err(ImageProcessingError::OutputBytesLimit { .. })
        ));
    }

    #[test]
    fn decoded_memory_limit_is_enforced_before_allocation() {
        let limits = ImageProcessingLimits {
            max_decoded_bytes: 1,
            ..ImageProcessingLimits::default()
        };
        assert!(matches!(
            process_image(&png(16, 16), &recipe(), limits),
            Err(ImageProcessingError::DecodedBytesLimit { .. }
                | ImageProcessingError::Codec(image::ImageError::Limits(_)))
        ));
    }

    #[test]
    fn animated_input_is_rejected_instead_of_silently_dropping_frames() {
        let frame = || image::Frame::new(ImageBuffer::from_pixel(2, 2, Rgba([10, 20, 30, 255])));
        let mut input = Vec::new();
        image::codecs::gif::GifEncoder::new(&mut input)
            .encode_frames([frame(), frame()])
            .unwrap();
        assert!(matches!(
            process_image(&input, &recipe(), ImageProcessingLimits::default()),
            Err(ImageProcessingError::FrameLimit { .. })
        ));
    }

    #[test]
    fn multipage_tiff_is_rejected_without_flattening() {
        let mut input = Cursor::new(Vec::new());
        let limits = ImageProcessingLimits::default();
        let mut output_recipe = recipe();
        output_recipe.resize = None;
        {
            let mut encoder = tiff::encoder::TiffEncoder::new(&mut input).unwrap();
            encoder
                .write_image::<tiff::encoder::colortype::RGB8>(2, 1, &[255, 0, 0, 0, 255, 0])
                .unwrap();
            encoder
                .write_image::<tiff::encoder::colortype::RGB8>(1, 1, &[0, 0, 255])
                .unwrap();
        }
        // Upload admission still accepts the intact multipage original.
        assert_eq!(
            validate_upload_image(input.get_ref(), limits).unwrap(),
            (2, 1)
        );
        assert!(matches!(
            process_image(input.get_ref(), &output_recipe, limits),
            Err(ImageProcessingError::FrameLimit {
                actual_at_least: 2,
                max: 1
            })
        ));

        let mut single = Cursor::new(Vec::new());
        tiff::encoder::TiffEncoder::new(&mut single)
            .unwrap()
            .write_image::<tiff::encoder::colortype::RGB8>(2, 1, &[255, 0, 0, 0, 255, 0])
            .unwrap();
        let output = process_image(single.get_ref(), &output_recipe, limits).unwrap();
        assert_eq!((output.width, output.height), (2, 1));
    }

    #[test]
    fn animated_png_is_rejected_without_flattening() {
        // Valid two-frame, 1x1 APNG; no new encoder dependency is needed.
        let input = [
            137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1,
            8, 6, 0, 0, 0, 31, 21, 196, 137, 0, 0, 0, 8, 97, 99, 84, 76, 0, 0, 0, 2, 0, 0, 0, 0,
            243, 141, 147, 112, 0, 0, 0, 26, 102, 99, 84, 76, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 1,
            0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 10, 0, 0, 90, 127, 48, 208, 0, 0, 0, 13, 73, 68, 65,
            84, 120, 156, 99, 248, 207, 192, 240, 31, 0, 5, 0, 1, 255, 137, 153, 61, 29, 0, 0, 0,
            26, 102, 99, 84, 76, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1,
            0, 10, 0, 0, 193, 12, 218, 4, 0, 0, 0, 17, 102, 100, 65, 84, 0, 0, 0, 2, 120, 156, 99,
            96, 96, 248, 255, 31, 0, 3, 2, 1, 255, 245, 123, 165, 215, 0, 0, 0, 0, 73, 69, 78, 68,
            174, 66, 96, 130,
        ];
        assert_eq!(
            inspect_image(&input, ImageProcessingLimits::default()).unwrap(),
            (1, 1)
        );
        assert!(matches!(
            process_image(&input, &recipe(), ImageProcessingLimits::default()),
            Err(ImageProcessingError::InvalidRecipe(message)) if message.contains("animated PNG")
        ));
    }

    #[test]
    fn rgba_conversion_and_resize_obey_the_decoded_buffer_budget() {
        let mut grayscale = Cursor::new(Vec::new());
        DynamicImage::ImageLuma8(ImageBuffer::from_pixel(2, 2, image::Luma([42])))
            .write_to(&mut grayscale, ImageFormat::Png)
            .unwrap();
        let limits = ImageProcessingLimits {
            max_decoded_bytes: 8,
            ..ImageProcessingLimits::default()
        };
        let mut output_recipe = recipe();
        output_recipe.resize = None;
        assert!(matches!(
            process_image(grayscale.get_ref(), &output_recipe, limits),
            Err(
                ImageProcessingError::DecodedBytesLimit { actual: 16, max: 8 }
                    | ImageProcessingError::Codec(image::ImageError::Limits(_))
            )
        ));
        assert!(matches!(
            validate_rgba_bytes(2, 2, limits),
            Err(ImageProcessingError::DecodedBytesLimit { actual: 16, max: 8 })
        ));
        let limits = ImageProcessingLimits {
            max_decoded_bytes: 64,
            ..ImageProcessingLimits::default()
        };
        output_recipe.resize = Some(ImageResize {
            width: 8,
            height: 8,
            cover: true,
        });
        assert!(matches!(
            process_image(&png(2, 2), &output_recipe, limits),
            Err(ImageProcessingError::DecodedBytesLimit {
                actual: 256,
                max: 64
            } | ImageProcessingError::Codec(image::ImageError::Limits(_)))
        ));
        let raster = DynamicImage::ImageRgba8(ImageBuffer::from_pixel(2, 2, Rgba([1, 2, 3, 4])));
        assert!(matches!(
            resize_rgba(raster, output_recipe.resize.unwrap(), limits),
            Err(ImageProcessingError::DecodedBytesLimit {
                actual: 256,
                max: 64
            })
        ));
    }

    #[test]
    fn exif_orientation_is_normalized_before_recipe_transforms() {
        let jpeg = mozjpeg_rs::Encoder::progressive_balanced()
            .quality(100)
            .encode_rgb(&[255, 0, 0, 0, 255, 0], 2, 1)
            .unwrap();
        let exif = [
            0xff, 0xe1, 0x00, 0x22, b'E', b'x', b'i', b'f', 0x00, 0x00, b'I', b'I', 0x2a, 0x00,
            0x08, 0x00, 0x00, 0x00, 0x01, 0x00, 0x12, 0x01, 0x03, 0x00, 0x01, 0x00, 0x00, 0x00,
            0x06, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        ];
        let mut oriented = Vec::with_capacity(jpeg.len() + exif.len());
        oriented.extend_from_slice(&jpeg[..2]);
        oriented.extend_from_slice(&exif);
        oriented.extend_from_slice(&jpeg[2..]);
        let mut output_recipe = recipe();
        output_recipe.resize = None;
        let limits = ImageProcessingLimits::default();
        // The EXIF value is the first byte of the SHORT at offset 28
        // within the APP1 fixture (after the two-byte JPEG SOI).
        for value in 1..=8 {
            oriented[2 + 28] = value;
            let expected = if value >= 5 { (1, 2) } else { (2, 1) };
            assert_eq!(inspect_image(&oriented, limits).unwrap(), expected);
            assert_eq!(validate_upload_image(&oriented, limits).unwrap(), expected);
            let output = process_image(&oriented, &output_recipe, limits).unwrap();
            assert_eq!((output.width, output.height), expected);
        }

        oriented[2 + 28] = 6;
        let asymmetric = ImageProcessingLimits {
            max_width: 2,
            max_height: 1,
            ..limits
        };
        for result in [
            inspect_image(&oriented, asymmetric).map(|_| ()),
            validate_upload_image(&oriented, asymmetric).map(|_| ()),
            process_image(&oriented, &output_recipe, asymmetric).map(|_| ()),
        ] {
            assert!(matches!(
                result,
                Err(ImageProcessingError::DimensionLimit { .. })
            ));
        }
    }

    #[test]
    fn jpeg_flattens_alpha_against_explicit_background() {
        let source = DynamicImage::ImageRgba8(ImageBuffer::from_pixel(1, 1, Rgba([0, 0, 0, 0])));
        let mut input = Cursor::new(Vec::new());
        source.write_to(&mut input, ImageFormat::Png).unwrap();
        let mut recipe = recipe();
        recipe.resize = None;
        recipe.output = ImageOutputFormat::Jpeg;
        recipe.quality = 100;
        recipe.background = ImageBackground {
            red: 240,
            green: 10,
            blue: 20,
        };
        let output = process_image(
            &input.into_inner(),
            &recipe,
            ImageProcessingLimits::default(),
        )
        .unwrap();
        let decoded = image::load_from_memory(&output.bytes).unwrap().to_rgb8();
        let pixel = decoded.get_pixel(0, 0);
        assert!(pixel[0] > 200);
        assert!(pixel[1] < 50);
        assert!(pixel[2] < 60);
    }

    #[test]
    fn production_workers_share_process_concurrency_budget() {
        let first = ImageWorker::production();
        let second = ImageWorker::production();
        let custom =
            ImageWorker::new(1, Duration::from_secs(10), ImageProcessingLimits::default()).unwrap();
        assert!(Arc::ptr_eq(&first.permits, &second.permits));
        assert!(!Arc::ptr_eq(&first.permits, &custom.permits));
    }

    #[test]
    fn worker_rejects_unbounded_configuration() {
        assert!(matches!(
            ImageWorker::new(0, Duration::from_secs(1), ImageProcessingLimits::default()),
            Err(ImageProcessingError::InvalidLimits(_))
        ));
        assert!(matches!(
            ImageWorker::new(
                Semaphore::MAX_PERMITS + 1,
                Duration::from_secs(1),
                ImageProcessingLimits::default()
            ),
            Err(ImageProcessingError::InvalidLimits(_))
        ));
    }

    #[test]
    fn decoder_policy_is_shared_by_inspection_upload_and_rendition() {
        let limits = ImageProcessingLimits {
            max_width: 2,
            max_height: 3,
            ..ImageProcessingLimits::default()
        };
        let configured = decoder_limits(limits);
        assert_eq!(configured.max_image_width, Some(2));
        assert_eq!(configured.max_image_height, Some(3));
        assert_eq!(configured.max_alloc, Some(limits.max_decoded_bytes));
        let input = png(4, 2);
        let mut output_recipe = recipe();
        output_recipe.resize = None;
        for result in [
            inspect_image(&input, limits).map(|_| ()),
            validate_upload_image(&input, limits).map(|_| ()),
            process_image(&input, &output_recipe, limits).map(|_| ()),
        ] {
            assert!(matches!(
                result,
                Err(ImageProcessingError::DimensionLimit { .. }
                    | ImageProcessingError::Codec(image::ImageError::Limits(_)))
            ));
        }
    }

    #[test]
    fn worker_rejects_impossible_deadline_and_resource_policy() {
        let defaults = ImageProcessingLimits::default();
        assert!(ImageWorker::new(1, Duration::MAX, defaults).is_err());
        for limits in [
            ImageProcessingLimits {
                max_frames: 0,
                ..defaults
            },
            ImageProcessingLimits {
                max_frames: 2,
                ..defaults
            },
            ImageProcessingLimits {
                max_input_bytes: 0,
                ..defaults
            },
            ImageProcessingLimits {
                max_output_bytes: 0,
                ..defaults
            },
            ImageProcessingLimits {
                max_width: 0,
                ..defaults
            },
            ImageProcessingLimits {
                max_height: 0,
                ..defaults
            },
            ImageProcessingLimits {
                max_pixels: 0,
                ..defaults
            },
            ImageProcessingLimits {
                max_decoded_bytes: 0,
                ..defaults
            },
        ] {
            assert!(matches!(
                ImageWorker::new(1, Duration::from_secs(1), limits),
                Err(ImageProcessingError::InvalidLimits(_))
            ));
        }
    }

    #[tokio::test]
    async fn invalid_recipe_does_not_poll_source_loader() {
        let worker =
            ImageWorker::new(1, Duration::from_secs(1), ImageProcessingLimits::default()).unwrap();
        let mut invalid = recipe();
        invalid.quality = 0;
        let polled = std::cell::Cell::new(false);
        let result = worker
            .process_loaded(
                async {
                    polled.set(true);
                    Ok::<_, ImageProcessingError>(bytes::Bytes::new())
                },
                invalid,
            )
            .await;
        assert!(matches!(
            result,
            Err(ImageProcessingError::InvalidRecipe(_))
        ));
        assert!(!polled.get());
    }

    #[tokio::test]
    async fn worker_processes_on_the_blocking_pool() {
        let worker =
            ImageWorker::new(2, Duration::from_secs(10), ImageProcessingLimits::default()).unwrap();
        let output = worker.process(png(12, 6), recipe()).await.unwrap();
        assert_eq!((output.width, output.height), (200, 100));
    }

    #[tokio::test]
    async fn worker_enforces_concurrency_before_starting_cpu_work() {
        let worker =
            ImageWorker::new(1, Duration::from_secs(10), ImageProcessingLimits::default()).unwrap();
        let held = worker.permits.clone().acquire_owned().await.unwrap();
        let queued_worker = worker.clone();
        let queued = tokio::spawn(async move { queued_worker.process(png(12, 6), recipe()).await });
        tokio::task::yield_now().await;
        assert!(!queued.is_finished());
        drop(held);
        assert!(queued.await.unwrap().is_ok());
    }

    #[tokio::test]
    async fn source_loader_is_not_polled_before_admission() {
        let worker = ImageWorker::new(
            1,
            Duration::from_millis(20),
            ImageProcessingLimits::default(),
        )
        .unwrap();
        let held = worker.permits.clone().acquire_owned().await.unwrap();
        let polled = std::cell::Cell::new(false);
        let result = worker
            .process_loaded(
                async {
                    polled.set(true);
                    Ok::<_, ImageProcessingError>(bytes::Bytes::from(png(12, 6)))
                },
                recipe(),
            )
            .await;
        assert!(matches!(result, Err(ImageProcessingError::Timeout)));
        assert!(!polled.get());
        drop(held);
        assert_eq!(worker.permits.available_permits(), 1);
    }

    #[tokio::test]
    async fn source_loader_timeout_releases_admission() {
        let worker = ImageWorker::new(
            1,
            Duration::from_millis(20),
            ImageProcessingLimits::default(),
        )
        .unwrap();
        let result = worker
            .process_loaded(
                std::future::pending::<Result<bytes::Bytes, ImageProcessingError>>(),
                recipe(),
            )
            .await;
        assert!(matches!(result, Err(ImageProcessingError::Timeout)));
        assert_eq!(worker.permits.available_permits(), 1);
    }

    #[test]
    fn dropping_worker_future_cancels_queued_blocking_job() {
        use std::sync::atomic::{AtomicBool, Ordering};

        // Occupy the only blocking thread so cancellation is tested before
        // the queued codec can start, without depending on CPU timing.
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .max_blocking_threads(1)
            .build()
            .unwrap();
        runtime.block_on(async {
            let worker =
                ImageWorker::new(1, Duration::from_secs(10), ImageProcessingLimits::default())
                    .unwrap();
            let (started_tx, started_rx) = tokio::sync::oneshot::channel();
            let (release_tx, release_rx) = std::sync::mpsc::channel();
            let blocker = tokio::task::spawn_blocking(move || {
                started_tx
                    .send(())
                    .expect("blocking test worker must start");
                release_rx
                    .recv()
                    .expect("blocking test worker must be released");
            });
            started_rx.await.unwrap();

            let processed = Arc::new(AtomicBool::new(false));
            {
                let processed = Arc::clone(&processed);
                let pending = worker.run_loaded(
                    async { Ok::<_, ImageProcessingError>(bytes::Bytes::new()) },
                    move |_| {
                        processed.store(true, Ordering::SeqCst);
                        Ok(())
                    },
                );
                tokio::pin!(pending);
                // Poll once through admission, loading and spawn_blocking,
                // then drop the future instead of waiting for its deadline.
                tokio::select! {
                    biased;
                    result = &mut pending => panic!("queued job completed: {result:?}"),
                    _ = std::future::ready(()) => {}
                }
                assert_eq!(worker.permits.available_permits(), 0);
            }
            release_tx.send(()).unwrap();
            blocker.await.unwrap();
            let permit = tokio::time::timeout(
                Duration::from_secs(5),
                worker.permits.clone().acquire_owned(),
            )
            .await
            .expect("cancelled job must release admission")
            .unwrap();
            assert!(!processed.load(Ordering::SeqCst));
            drop(permit);
        });
    }

    #[tokio::test]
    async fn worker_timeout_includes_queue_wait() {
        let worker = ImageWorker::new(
            1,
            Duration::from_millis(20),
            ImageProcessingLimits::default(),
        )
        .unwrap();
        let held = worker.permits.clone().acquire_owned().await.unwrap();
        let result = worker.process(png(12, 6), recipe()).await;
        drop(held);
        assert!(matches!(result, Err(ImageProcessingError::Timeout)));
    }

    #[test]
    fn test_contained_dimensions_edge_cases() {
        // Zero dimensions do not divide by zero or panic
        assert_eq!(contained_dimensions(0, 0, 100, 200), (100, 200));
        assert_eq!(contained_dimensions(0, 100, 100, 200), (100, 200));
        assert_eq!(contained_dimensions(100, 0, 100, 200), (100, 200));
        assert_eq!(contained_dimensions(0, 0, 0, 0), (1, 1));

        // Normal aspect ratio containment
        assert_eq!(contained_dimensions(1000, 500, 200, 200), (200, 100));
        assert_eq!(contained_dimensions(500, 1000, 200, 200), (100, 200));
        assert_eq!(contained_dimensions(200, 200, 50, 50), (50, 50));
    }
}
