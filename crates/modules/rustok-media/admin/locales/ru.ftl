media-asset-bytes =
    { $count ->
        [one] { $count } байт
        [few] { $count } байта
        [many] { $count } байт
       *[other] { $count } байта
    }
media-asset-notAvailable = н/д
media-assets-title = Файлы
media-badge = медиа
media-detail-created = Создано
media-detail-delete = Удалить
media-detail-empty = Выберите файл, чтобы посмотреть переводы.
media-detail-id = ID
media-detail-mime = MIME
media-detail-originalName = Исходное имя
media-detail-publicUrl = Публичный URL
media-detail-size = Размер
media-detail-storage = Хранилище
media-detail-title = Детали файла
media-error-chooseFileFirst = Сначала выберите файл.
media-error-deleteAsset = Не удалось удалить файл
media-error-deleteRejected = Запрос на удаление был отклонён.
media-error-loadDetail = Не удалось загрузить детали файла
media-error-loadLibrary = Не удалось загрузить медиатеку
media-error-loadTranslations = Не удалось загрузить переводы
media-error-readFile = Не удалось прочитать файл
media-error-saveTranslation = Не удалось сохранить перевод
media-error-selectAsset = Сначала выберите файл.
media-error-uploadFailed = Не удалось загрузить файл
media-error-uploadInputUnavailable = Поле загрузки недоступно.
media-pagination-next = Далее
media-pagination-page = Страница { $count }
media-pagination-prev = Назад
media-subtitle = Module-owned поверхность работы с медиа. Native server functions обрабатывают список, детали, переводы и удаление, а upload сохраняет существующий REST path.
media-title = Медиатека
media-translation-altText = Текст замещения (alt)
media-translation-locale = Локаль
media-translation-save = Сохранить перевод
media-translation-title = Заголовок
media-upload-action = Загрузить файл
media-upload-subtitle = Загрузка остаётся на существующем REST-маршруте /api/media. Native #[server] вызовы покрывают чтение и управление метаданными.
media-upload-title = Загрузка
media-usage-files = Файлы
media-usage-tenant = Тенант
media-usage-totalBytes = Всего байт

media-picker-open = Выбрать из медиатеки
media-picker-close = Закрыть медиатеку
media-picker-filename = Поиск по имени файла
media-picker-loading = Загрузка изображений…
media-picker-empty = На этой странице нет доступных для выбора изображений.
media-picker-retry = Повторить
media-picker-search = Найти
