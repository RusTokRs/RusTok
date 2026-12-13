# rustok-auth-admin / CRATE_API

## Public surface

### Entry Point & Admin Pages
- `AuthAdmin`: module root admin page component for authentication control plane.
- `Login`: administrator login form and session initiator.
- `Register`: operator registration interface.
- `ResetPassword`: password reset request and recovery workflow.
- `Profile`: operator personal profile and settings interface.
- `Security`: password change and active-session management; bulk revocation preserves the current session.
- `Users`: tenant user directory listing, search, and status controls.
- `UserDetails`: detailed user view and role/attribute assignment.
- `OAuthAppsPage`: OAuth client applications management surface.
- `AcceptInvite`: invitation token validation and account onboarding.

### Core View Models & Helpers
- `AuthCopy`: view model for presentation headings and explanatory text.
- `LoginRequest`: structured login credentials request.
- `RegisterRequest`: structured registration request.
- `PasswordResetRequest`: password recovery initiation request.
- `ChangePasswordRequest`: password update command with verification token.

## Platform Capability Bindings
- **Mounted Admin Surface**: Registers `AuthAdmin` and user administration routes within `apps/admin`.
- **Fluid Frontend Architecture**: Strictly isolates Leptos rendering from framework-agnostic presentation logic in `core`.
- **RBAC & User Administration**: Manages user lifecycle states, password policies, and OAuth client credentials.

## Domain Collaborations
- **`rustok-auth`**: Core authentication module providing identity, hashing, tokens, and OAuth services.
- **`rustok-grid-leptos`**: Standard data grid component rendering the user directory with sorting and pagination.
- **`rustok-ui-core`**: Core UI text normalization and layout helpers.
- **`rustok-ui-i18n`**: Package-owned Fluent translations (`en.ftl`, `ru.ftl`) synchronized with host locale context.

## Minimum Contract Set

### Input DTOs/Commands
- `LoginRequest`: payload with tenant, email, and password.
- `RegisterRequest`: payload with tenant, email, password, and optional full name.
- `CreateUserInput`: operator command creating a new tenant user.
- `UpdateUserInput`: sparse operator patch. Omit unchanged values. A role
  change supplies `roleTarget: { id, slug }` from `userRoleChoices` (GraphQL)
  or `admin/user-role-choices` (native). Both transports submit the patch
  once; the owner checks the role identity and authorization in the write
  transaction. GraphQL `updateUser(input: { role: ... })` is deprecated and
  rejected; migrate existing role changes to `roleTarget` or `assignUserRole`.
- `CreateOAuthAppInput`: payload defining new OAuth application parameters.
- `UpdateOAuthAppInput`: payload updating registered OAuth client properties.

### Domain Invariants
- **Non-Swallowed Errors**: Authentication and mutation failures must yield typed UI errors and avoid silent fallback.
- **Tenant Scope Enforcement**: User and OAuth administration on native
  and GraphQL transports require an independently resolved, matching tenant
  before binding credentials or invoking an admin operation.
- **Credential Hygiene**: Passwords and secrets are never logged or exposed in client error states.

### Events / Outbox Side Effects
- Dispatches user creation, update, and suspension mutations producing outbox audit events.
- Emits OAuth client registrations and credential rotations through the native server adapter.

User detail drafts and role-choice reads are bound to the tenant and session
of the selected transport. Native and standalone adapters use the same Auth
owner mutation. Updates require a receipt for the target user and, when
requested, role; the owner checks the exact selected role UUID and slug
in the transaction. A deletion without a positive receipt does not navigate
away as if it succeeded.

### Errors / Failure Codes
- `CreateUserInputError`: user creation validation failure (`MissingCredentials`).
- `AuthFormInputError`: input validation failure (`MissingRequiredFields`).
- `UiError`: presentation and RPC error states across authentication flows.
- `transport::revoke_session` returns `SessionRevocation::Revoked` or
  `AlreadyEnded` only after a positive owner receipt. Rejection, malformed
  receipts and transport failures are errors, never confirmed revocations.
- `transport::revoke_other_sessions` invokes the existing owner GraphQL field
  `revokeAllSessions`. Its positively acknowledged nonnegative count is for
  other sessions only; the client does not chain it to a current-session logout.

OAuth native admin list, create, update, rotate and revoke now require the same expected tenant/session scope DTO as user admin. Update native clients and server together; this is an internal wire cutover, not a new GraphQL API. The owner still performs current authorization and transactional checks.

## Public authentication form binding

Login uses shared form fields and the shared submit button while retaining its existing
native POST action and submit interception. Registration, reset, verification/resend,
and invitation acceptance use `rustok-forms-leptos::Form` with `auto_submitting=false`:
the existing owner callback validates and sets the pending state itself. Verification
keeps one workspace value and two independent submit forms sharing one pending gate.
Interactive forms use POST markup and require hydration; no new native mutation route
is introduced. Passwords and recovery tokens are not emitted as initial HTML values;
non-password tokens use `omit_initial_value`. Existing confirmation receipts, terminal
link cleanup, session fences, request preparation and transport behavior are unchanged.
Profile, Security and user/OAuth administration remain separate integration work.
