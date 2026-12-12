rbac-badge = rbac
rbac-catalog-title = Каталог прав модулей
rbac-error-loadBootstrap = Не удалось загрузить RBAC bootstrap
rbac-info-role = Роль
rbac-info-tenant = Тенант
rbac-info-userId = ID пользователя
rbac-permissions-count =
    { $count ->
        [one] { $count } право
        [few] { $count } права
       *[many] { $count } прав
        [other] { $count } прав
    }
rbac-permissions-subtitle = Live-снимок, вычисленный из текущего security context.
rbac-permissions-title = Выданные права
rbac-roles-name = Роль
rbac-roles-slug = Слаг
rbac-roles-permissions = Разрешения
rbac-roles-preview = Список прав
rbac-roles-title = Встроенные роли
rbac-roles-type = Тип
rbac-roles-system = Системная
rbac-roles-custom = Пользовательская
rbac-permissions-module = Модуль
rbac-permissions-key = Ключ права
rbac-permissions-roles = Назначено ролям
rbac-subtitle = Модульный обзор live-снимка прав и словаря доступа, объявленного модулями.
rbac-surfaces-title = Host-поверхности
rbac-title = RBAC runtime
rbac-roles-table = Роли
rbac-permissions-table = Разрешения

rbac-roles-actions = Действия
rbac-roles-create = Создать роль
rbac-roles-edit = Изменить
rbac-roles-save = Сохранить роль
rbac-roles-cancel = Отмена
rbac-roles-delete = Удалить
rbac-roles-editTitle = Изменить роль
rbac-roles-form-name = Название
rbac-roles-form-slug = Slug
rbac-roles-form-description = Описание
rbac-roles-form-permissions = Разрешения
rbac-roles-form-permissionsHelp = Одно разрешение на строку; также поддерживаются запятая и точка с запятой. Отключённые модули не активируют свои права.
rbac-roles-superAdminPermissions = Разрешения super_admin неизменяемы.
rbac-roles-deleteHelp = Роль нельзя удалить, пока она назначена пользователям. Операция необратима.
rbac-roles-deleteConfirm = Подтвердить удаление
rbac-roles-assign = Назначить роль
rbac-roles-assignHelp = Это заменит текущие роли пользователя в этом тенанте.
rbac-roles-assignUserId = UUID пользователя
rbac-roles-assignRole = Роль
rbac-roles-assignSelect = Выберите роль
rbac-roles-assignInvalid = Введите действительный UUID пользователя и выберите существующую роль.
rbac-roles-assignLoading = Проверяем доступные роли…
rbac-roles-assignEmpty = Нет ролей, доступных для назначения этому пользователю.
rbac-roles-assignUnavailable = Не удалось проверить доступные роли.
rbac-roles-assignRetry = Повторить
rbac-roles-assignSuccess = Роль назначена.

rbac-roles-readOnlyScope = Изменения ролей в этом представлении недоступны. Обновите RBAC перед редактированием.
rbac-roles-reload = Обновить RBAC

rbac-history-title = История назначений ролей
rbac-history-time = Время (UTC)
rbac-history-actor = Кто изменил
rbac-history-user = Пользователь
rbac-history-before = Прежние роли
rbac-history-after = Назначенная роль
rbac-history-refresh = Обновить
rbac-history-loading = Загружаем историю…
rbac-history-error = Не удалось загрузить историю ролей.
rbac-history-empty = Нет записей об изменениях ролей.
rbac-history-filterActor = Кто изменил (UUID)
rbac-history-filterUser = UUID пользователя
rbac-history-applyFilters = Фильтровать
rbac-history-clearFilters = Сбросить фильтры
rbac-history-noMatches = Нет изменений ролей, соответствующих фильтрам.
rbac-history-occurredFrom = С даты (UTC)
rbac-history-occurredThrough = По дату (UTC)
rbac-history-invalidActor = Укажите корректный UUID автора изменения. Текущие фильтры не изменены.
rbac-history-invalidDates = Укажите корректные даты. Начальная дата не должна быть позже конечной.
rbac-history-invalidUser = Укажите корректный UUID пользователя. Текущие фильтры не изменены.
rbac-history-open = Открыть историю
rbac-mutation-unconfirmed = Не удалось подтвердить изменение. Проверьте текущую роль, прежде чем повторить попытку.
rbac-error-unavailable = Не удалось загрузить данные RBAC
rbac-error-signInRequired = Войдите в систему, чтобы продолжить
rbac-roles-recoveryReading = Обновляем список ролей…
rbac-roles-recoveryFailed = Не удалось обновить список ролей. Повторите чтение перед открытием новой формы.
rbac-roles-reopenDraft = Эту форму нельзя отправить повторно. Закройте её и откройте новую из обновлённого списка ролей.
