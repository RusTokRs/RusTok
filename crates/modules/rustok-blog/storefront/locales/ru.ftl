blog-badge = Блог
blog-body-rawFormat =
    { $count ->
        [one] Материал хранится в формате `{ $format }`. Длина исходного тела: { $count } символ.
        [few] Материал хранится в формате `{ $format }`. Длина исходного тела: { $count } символа.
        [many] Материал хранится в формате `{ $format }`. Длина исходного тела: { $count } символов.
       *[other] Материал хранится в формате `{ $format }`. Длина исходного тела: { $count } символа.
    }
blog-comments-composer-editorLabel = Комментарий
blog-comments-composer-emptyError = Напишите комментарий перед отправкой.
blog-comments-composer-hint = Форматирование сохраняется с помощью общего редактора форматированного текста.
blog-comments-composer-signInRequired = Войдите, чтобы присоединиться к обсуждению.
blog-comments-composer-submit = Отправить комментарий
blog-comments-composer-submitting = Отправка...
blog-comments-composer-success = Комментарий отправлен на модерацию.
blog-comments-composer-title = Присоединиться к обсуждению
blog-comments-createdLabel = создан
blog-comments-empty = Одобренных комментариев пока нет.
blog-comments-emptyPage = На этой странице нет одобренных комментариев.
blog-comments-localeLabel = язык
blog-comments-next = Вперёд
blog-comments-page = Страница
blog-comments-previous = Назад
blog-comments-reply = ответ
blog-comments-readOnly = Комментарии закрыты для новых ответов.
blog-comments-title = Комментарии
blog-comments-total = всего
blog-error-load = Не удалось загрузить storefront-данные блога
blog-list-empty = Для storefront пока нет опубликованных постов блога.
blog-list-localeLabel = язык
blog-list-noExcerpt = Анонс пока не задан.
blog-list-open = Открыть
blog-list-title = Опубликованные посты
blog-list-total = всего
blog-posts-pages = Страницы архива
blog-posts-firstPage = Вернуться на первую страницу
blog-posts-nextPage = Вперёд
blog-posts-previousPage = Назад
blog-selected-emptyBody = Откройте публикацию из списка ниже, добавив `?slug=`, или опубликуйте её в разделе управления блогом.
blog-selected-emptyTitle = Выберите опубликованный пост
blog-selected-localeLabel = язык
blog-selected-missingSlug = missing-slug
blog-selected-noBody = Тело поста пока не заполнено.
blog-selected-noExcerpt = Анонс пока не задан.
blog-selected-publishedLabel = опубликовано
blog-selected-slugLabel = URL-слаг
blog-selected-unscheduled = Без расписания
blog-subtitle = Эта storefront-поверхность читает blog-данные через GraphQL без blog-specific wiring в host.
blog-title = Истории из модульного пакета
blog-comments-timeout = Комментарии загружаются слишком долго. Статья по-прежнему доступна.
blog-comments-unavailable = Комментарии временно недоступны. Статья по-прежнему доступна.
blog-list-publishedLabel = опубликовано
blog-list-unknownStatus = неизвестно
blog-selected-unknownStatus = неизвестно
blog-category-all = Все
blog-filter-active = Активные фильтры:
blog-filter-category = Рубрика
blog-filter-clear = Очистить всё
blog-filter-clearSearch = Сбросить поиск
blog-filter-removeCategory = Убрать фильтр по рубрике
blog-filter-removeTag = Убрать фильтр по тегу
blog-filter-searchLabel = Поиск: «{ $searchQuery }»
blog-related-title = Читайте также
blog-scrollTop = Наверх
blog-search-placeholder = Поиск по статьям и тегам...

blog-preview-badge = Предпросмотр черновика
blog-preview-banner-body = Эта статья ещё не опубликована. Ссылка перестанет работать после публикации, архивации или истечения срока действия токена.
blog-preview-title = Предпросмотр черновика
blog-preview-subtitle = Вставьте токен предпросмотра или откройте ссылку с фрагментом #token=…
blog-preview-token-placeholder = токен предпросмотра
blog-preview-button-open = Открыть
blog-preview-button-loading = Загрузка…
blog-preview-error-not-found = Токен недействителен, истёк или был отозван.
blog-preview-error-load = Не удалось загрузить черновик.

blog-readingTime = { $minutes ->
    [one] { $minutes } минута чтения
    [few] { $minutes } минуты чтения
   *[many] { $minutes } минут чтения
    }
blog-share-title = Поделиться
blog-feed-title = Блог RusToK
blog-feed-description = Последние статьи и публикации RusToK

blog-comments-cancelReply = Отменить ответ
blog-comments-replying = Ответ на комментарий
blog-comments-replyAction = Ответить

blog-search-pages = Страницы поиска
blog-search-results = Страница { $page } · Найдено: { $total }

blog-reactions-invalid = Реакции для этой статьи недоступны.

blog-comments-composer-submitError = Не удалось подтвердить отправку комментария. Повторите отправку того же комментария.
blog-comments-composer-journalFull = Слишком много неподтверждённых комментариев. Повторите одну из предыдущих отправок перед созданием новой.

blog-layout-label = Вид блога
blog-layout-grid = Сетка
blog-layout-compact = Маленькие миниатюры
blog-layout-sidebar-left = Панель слева
blog-layout-sidebar-right = Панель справа
blog-layout-article = Статья
blog-layout-feature = Широкая обложка
blog-layout-sidebar = Статья с панелью
blog-layout-recent = Недавние статьи
blog-layout-recentUnavailable = Недавние статьи временно недоступны.
blog-layout-back = Ко всем статьям

blog-editorial-empty = Здесь пока нет опубликованных статей.
blog-editorial-manualUnavailable = Выбранная статья здесь недоступна.
blog-editorial-categoryArchive = Все статьи рубрики
blog-editorial-openArchive = Открыть архив
blog-editorial-collectionArchive = Все статьи подборки
blog-editorial-tagsEmpty = У опубликованных статей пока нет тегов.
blog-editorial-tagsUnavailable = Теги блога временно недоступны.
blog-editorial-rssHelp = Добавьте адрес ленты в приложение для чтения RSS, чтобы получать новые статьи.
blog-editorial-rssOpen = Открыть RSS-ленту
blog-editorial-noPinned = Закреплённых статей пока нет.
blog-editorial-unavailable = Статьи блога временно недоступны.
blog-editorial-search = Найти

blog-editorial-categoriesEmpty = Рубрик пока нет.
blog-editorial-categoriesUnavailable = Рубрики блога временно недоступны.
