rbac-badge = rbac
rbac-catalog-title = Module Permission Catalog
rbac-error-loadBootstrap = Failed to load RBAC bootstrap
rbac-info-role = Role
rbac-info-tenant = Tenant
rbac-info-userId = User ID
rbac-permissions-count =
    { $count ->
        [one] { $count } permission
       *[other] { $count } permissions
    }
rbac-permissions-subtitle = Live snapshot derived from the current security context.
rbac-permissions-title = Granted Permissions
rbac-roles-name = Role
rbac-roles-slug = Slug
rbac-roles-permissions = Permissions
rbac-roles-preview = Permission List
rbac-roles-title = Built-in Roles
rbac-roles-type = Type
rbac-roles-system = System
rbac-roles-custom = Custom
rbac-permissions-module = Module
rbac-permissions-key = Permission Key
rbac-permissions-roles = Granted to Roles
rbac-subtitle = Module-owned overview for the live permission snapshot and module-declared access vocabulary.
rbac-surfaces-title = Host Surfaces
rbac-title = RBAC Runtime
rbac-roles-table = Roles
rbac-permissions-table = Permissions

rbac-roles-actions = Actions
rbac-roles-create = Create role
rbac-roles-edit = Edit
rbac-roles-save = Save role
rbac-roles-cancel = Cancel
rbac-roles-delete = Delete
rbac-roles-editTitle = Edit role
rbac-roles-form-name = Name
rbac-roles-form-slug = Slug
rbac-roles-form-description = Description
rbac-roles-form-permissions = Permissions
rbac-roles-form-permissionsHelp = One permission per line; commas and semicolons are also accepted. Disabled modules never activate their grants.
rbac-roles-superAdminPermissions = super_admin permissions are immutable.
rbac-roles-deleteHelp = A role cannot be deleted while assigned to users. This operation cannot be undone.
rbac-roles-deleteConfirm = Confirm delete
rbac-roles-assign = Assign role
rbac-roles-assignHelp = This replaces the user's roles for this tenant.
rbac-roles-assignUserId = User UUID
rbac-roles-assignRole = Role
rbac-roles-assignSelect = Choose a role
rbac-roles-assignInvalid = Enter a valid user UUID and select a persisted role.
rbac-roles-assignLoading = Checking available roles…
rbac-roles-assignEmpty = No roles can be assigned to this user.
rbac-roles-assignUnavailable = Could not check available roles.
rbac-roles-assignRetry = Retry
rbac-roles-assignSuccess = Role assigned.

rbac-roles-readOnlyScope = Role changes are unavailable in this view. Reload RBAC before editing.
rbac-roles-reload = Reload RBAC

rbac-history-title = Role assignment history
rbac-history-time = Time (UTC)
rbac-history-actor = Changed by
rbac-history-user = User
rbac-history-before = Previous roles
rbac-history-after = Assigned role
rbac-history-refresh = Refresh
rbac-history-loading = Loading history…
rbac-history-error = Role history could not be loaded.
rbac-history-empty = No recorded role changes.
rbac-history-filterUser = User UUID
rbac-history-applyUser = Filter
rbac-history-clearUser = Clear
rbac-history-invalidUser = Enter a valid user UUID. The current filter has not changed.
rbac-history-noUserMatches = No recorded role changes for this user.
rbac-history-open = View history
