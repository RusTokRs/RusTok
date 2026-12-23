forum-badge = forum
forum-categories-label = Категории
forum-categories-noDescription = Описания пока нет.
forum-categories-title = Карта сообщества
forum-categories-grid = Сетка
forum-categories-openMatrix = Открыть сетку категорий с подкатегориями
forum-categories-allTopics = Все темы
forum-categories-allTopicsHint = Посмотреть обсуждения во всех категориях
forum-categories-total =
    { $count ->
        [one] { $count } раздел опубликован из модуля forum.
        [few] { $count } раздела опубликовано из модуля forum.
        [many] { $count } разделов опубликовано из модуля forum.
       *[other] { $count } раздела опубликовано из модуля forum.
    }
forum-composer-bodyPlaceholder = Напишите сообщение здесь. Пустая строка начинает новый абзац.
forum-composer-cancel = Отмена
forum-composer-categoryPlaceholder = Выберите категорию
forum-composer-close = Закрыть
forum-composer-draft = Черновик
forum-composer-draftActive = Черновик активен
forum-composer-expand = Развернуть
forum-composer-minimize = Свернуть
forum-composer-newTopicTitle = Создать новую тему
forum-composer-previewEmpty = Пока нечего показывать.
forum-composer-previewHint = Живой предпросмотр
forum-composer-quotesLabel = Цитаты
forum-composer-replyTitle = Ответ
forum-composer-submitFailed = Форум отклонил эту запись
forum-composer-submitReply = Опубликовать ответ
forum-composer-submitTopic = Создать тему
forum-composer-submitting = Публикация…
forum-composer-tabPreview = Предпросмотр
forum-composer-tabWrite = Текст
forum-composer-tagsLabel = Теги (необязательно, через запятую)
forum-composer-topicTitlePlaceholder = Заголовок темы…
forum-error-loadStorefront = Не удалось загрузить storefront-данные форума
forum-error-updateReadState = Не удалось обновить состояние прочтения форума
forum-feed-emptyBody = Опубликуйте тему из forum admin package, чтобы наполнить эту storefront-ленту.
forum-feed-emptyTitle = Тем пока нет
forum-feed-label = Лента тем
forum-feed-loaded = загружено { $count }
forum-feed-loading = Загрузка…
forum-feed-loadMore = Показать ещё темы
forum-feed-pageFailed = Не удалось загрузить следующую страницу тем
forum-feed-threads =
    { $count ->
        [one] { $count } тред
        [few] { $count } треда
        [many] { $count } тредов
       *[other] { $count } треда
    }
forum-feed-title = Обсуждения
forum-member-replies = ответов
forum-member-solutions = решений
forum-member-topics = тем
forum-richContent-summary =
    { $count ->
        [one] Контент хранится в формате `{ $format }`. Длина сырого содержимого: { $count } символ.
        [few] Контент хранится в формате `{ $format }`. Длина сырого содержимого: { $count } символа.
        [many] Контент хранится в формате `{ $format }`. Длина сырого содержимого: { $count } символов.
       *[other] Контент хранится в формате `{ $format }`. Длина сырого содержимого: { $count } символа.
    }
forum-subtitle = NodeBB-подобная storefront-поверхность, которая читает категории, topic feed и ответы треда через публичный GraphQL contract модуля forum.
forum-thread-loaded = загружено { $count }
forum-thread-loading = Загрузка…
forum-thread-loadMore = Показать ещё ответы
forum-thread-markRead = Отметить тему прочитанной
forum-thread-markingRead = Отмечаем прочитанной…
forum-thread-share = Копировать ссылку на тему
forum-thread-shareCopied = Ссылка на тему скопирована
forum-thread-shareFailed = Не удалось скопировать ссылку
forum-thread-permalink = Открыть ссылку на тему
forum-thread-noReplies = Ответов пока нет.
forum-thread-openBody = Выберите тему в ленте, чтобы прочитать стартовый пост и последние ответы.
forum-thread-openTitle = Откройте тред
forum-thread-pageFailed = Не удалось загрузить следующую страницу ответов
forum-thread-quote = Цитировать
forum-thread-quoteTitle = Цитировать этот ответ
forum-thread-report = Пожаловаться
forum-thread-reportTitle = Пожаловаться на это содержимое
forum-thread-reportReason = Причина
forum-thread-reportSubmit = Отправить жалобу
forum-thread-reportPending = Отправка…
forum-thread-reportDone = Жалоба отправлена
forum-thread-reportFailed = Не удалось отправить жалобу
forum-thread-repliesTitle = Ответы
forum-thread-repliesTotal = { $count } всего
forum-thread-reply = Ответить
forum-thread-replyClosed = Ответы в этой теме закрыты.
forum-thread-slug = slug: { $slug }
forum-timeline-loaded =
    { $count ->
        [one] загружено { $count } сообщение
        [few] загружено { $count } сообщения
       *[other] загружено { $count } сообщений
    }
forum-timeline-toEnd = Перейти в конец
forum-timeline-postNumber = Номер сообщения
forum-timeline-jumpToPost = Перейти
forum-timeline-continueToPost = Продолжить переход
forum-timeline-postUnavailable = В этой теме нет сообщения с таким номером.
forum-timeline-toTop = К первому сообщению
forum-timeline-total =
    { $count ->
        [one] { $count } сообщение в ветке
        [few] { $count } сообщения в ветке
       *[other] { $count } сообщений в ветке
    }
forum-title = Треды сообщества из пакета модуля
forum-topic-locked = Закрыто
forum-topic-statusOpen = Открыта
forum-topic-statusClosed = Закрыта
forum-topic-statusArchived = В архиве
forum-topic-statusPending = На модерации
forum-topic-statusApproved = Одобрено
forum-topic-statusRejected = Отклонено
forum-topic-statusFlagged = Жалобы
forum-topic-statusHidden = Скрыто
forum-topic-statusDeleted = Удалено
forum-topic-pinned = Закреплено
forum-topic-replies = Ответы
forum-topic-slug = slug треда: { $slug }
forum-topic-unreadCount =
    { $count ->
        [one] { $count } непрочитанное
        [few] { $count } непрочитанных
       *[other] { $count } непрочитанного
    }
forum-topic-updatedUnread = Обновлено
forum-view-categories = Категории
forum-view-discussions = Обсуждения

# Owner-selected topic feeds
forum-feed-latest = Последние
forum-feed-top = Популярные
forum-feed-unread = Непрочитанные
forum-feed-solved = Решённые
forum-feed-backToDiscussions = Вернуться к обсуждениям
forum-feed-searchLink = Ссылка на поиск
forum-feed-search = Найти обсуждения
forum-feed-clear = Сбросить фильтры
forum-feed-tagFilter = Темы по тегу
forum-feed-clearTag = Сбросить тег
forum-feed-noMatches = Подходящих обсуждений нет
forum-feed-noMatchesBody = Нет тем, соответствующих выбранной ленте или поиску.
forum-feed-newTopic = Новая тема
forum-topic-solved = Решено
forum-topic-jumpToSolution = К принятому ответу
forum-reply-acceptedAnswer = Принятый ответ
forum-reply-acceptSolution = Принять ответ
forum-reply-removeSolution = Снять отметку решения
forum-topic-solutionChanged = Принятый ответ изменился. Обновите обсуждение, чтобы увидеть его.
forum-topic-errorChangeSolution = Не удалось изменить принятый ответ.
forum-topic-reloadSolution = Обновить обсуждение

forum-thread-openHistoricalQuote = Открыть историческую цитату
forum-thread-closeHistoricalQuote = Закрыть историческую цитату
forum-thread-loadingHistoricalQuote = Загрузка исторической цитаты…
forum-thread-historicalQuoteUnavailable = Историческая цитата недоступна

forum-categories-subcategories = Подкатегории
forum-categories-overviewRootCount = Корневые категории: { $count }
forum-categories-overviewTotalCount = Всего категорий: { $count }
forum-categories-overviewSubcategoryCount = Подкатегории: { $count }
forum-categories-overviewTopicCount = Темы: { $count }
forum-categories-overviewReplyCount = Ответы: { $count }
forum-categories-overviewLanguage = Язык
forum-categories-overviewFilter = Фильтр категорий или подкатегорий…
forum-categories-overviewClear = Очистить
forum-categories-overviewEmpty = Подходящие категории не найдены
forum-categories-overviewEmptyHint = Попробуйте другой запрос или очистите фильтр.
forum-categories-overviewBrowse = Смотреть
forum-categories-overviewTotalsHint = Общие числа тем и ответов в категориях могут включать недоступные вам обсуждения.
forum-thread-contents = В этом обсуждении
forum-thread-relatedTopics = Другие темы категории
forum-thread-inReplyToPost = Ответ на сообщение №{ $number }
forum-thread-jumpIncomplete = Есть ещё ответы. Нажмите «Перейти в конец» ещё раз, чтобы продолжить.
forum-thread-linkedReplyUnavailable = Ответ по этой ссылке недоступен.
forum-thread-continueToReply = Продолжить поиск ответа
forum-thread-replyPermalink = Ссылка на ответ
forum-thread-cursorStalled = Не удалось перейти к следующей странице ответов.

forum-cover-edit = Изменить обложку темы
forum-cover-image = Изображение
forum-cover-none = Без обложки
forum-cover-current = Текущая обложка
forum-cover-save = Сохранить обложку
forum-cover-reload = Обновить редактор обложки
forum-cover-loading = Загрузка…
forum-cover-unavailable = Обложка недоступна или изменилась. Обновите редактор перед сохранением.
forum-cover-upload = Загрузить изображение
forum-cover-uploadHint = PNG, JPEG или WebP до 2 МиБ. Требуется право на загрузку в Media.
forum-cover-uploaded = Изображение загружено и выбрано. Сохраните обложку, чтобы применить его.
forum-cover-uploadPending = Изображение загружено, но ещё не готово. Обновите редактор.
forum-cover-uploadFailed = Не удалось подтвердить загрузку. Обновите редактор перед повторной попыткой.
