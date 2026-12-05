media-asset-bytes =
    { $count ->
        [one] { $count } byte
       *[other] { $count } bytes
    }
media-asset-notAvailable = n/a
media-assets-title = Assets
media-badge = media
media-detail-created = Created
media-detail-delete = Delete
media-detail-empty = Select an asset to inspect translations.
media-detail-id = ID
media-detail-mime = MIME
media-detail-originalName = Original Name
media-detail-publicUrl = Public URL
media-detail-size = Size
media-detail-storage = Storage
media-detail-title = Asset Detail
media-error-chooseFileFirst = Choose a file first.
media-error-deleteAsset = Failed to delete asset
media-error-deleteRejected = Delete request was rejected.
media-error-loadDetail = Failed to load media detail
media-error-loadLibrary = Failed to load media library
media-error-loadTranslations = Failed to load translations
media-error-readFile = Failed to read file
media-error-saveTranslation = Failed to save translation
media-error-selectAsset = Select an asset first.
media-error-uploadFailed = Upload failed
media-error-uploadInputUnavailable = Upload input is not available.
media-pagination-next = Next
# plural-exempt: $count is a page number, not a quantity
media-pagination-page = Page { $count }
media-pagination-prev = Prev
media-subtitle = Module-owned media operations surface. Native server functions handle list/detail/translations/delete, while upload keeps the existing REST path.
media-title = Media Library
media-translation-altText = Alt text
media-translation-locale = Locale
media-translation-save = Save Translation
media-translation-title = Title
media-upload-action = Upload Asset
media-upload-subtitle = Upload stays on the existing REST /api/media path. Native #[server] calls cover the read and metadata management flows.
media-upload-title = Upload
media-usage-files = Files
media-usage-tenant = Tenant
media-usage-totalBytes = Total Bytes

media-picker-open = Choose from Media
media-picker-close = Close image library
media-picker-filename = Search by filename
media-picker-loading = Loading images…
media-picker-empty = No selectable images on this page.
media-picker-retry = Retry
media-picker-search = Search
