# Crate API: rustok-channel-admin

## Public surface

### Core
- `channel_selection_exists`: Verifies if a selected channel ID is present in bootstrap data.
- `channel_policy_selection_cleanup`: Normalizes query parameters for policy sets and rules.
- `PolicyRuleFormState`: State management for channel policy rule forms.
- `PolicyRuleFormState::update_payload`: Diffs the submitted form against the
  state observed when the rule editor opened. Each changed field sends its
  observed value and the proposed one. No changes produce no command. A changed
  blank predicate clears it; unchanged predicates are omitted. On a conflict,
  reload the rule before reapplying the edit.
- `policy_rule_reorder_payload`: Builds a move with the observed and proposed order; a concurrent change requires reloading the policy set.

### Models
- `ChannelAdminBootstrap`: Complete bootstrap payload for channel administration, including exact name revisions for conditional renames.
- `ChannelDetail` and `ChannelResolutionPolicySetDetail`: optional
  `display_name_source` reports a translated display name's locale or slug-only
  display. It never replaces the exact editable name in bootstrap.
- `CreateChannelPayload` and `CreateResolutionPolicySetPayload`: the optional
  expected name locale only checks the observed form language against the host
  locale; it is not a locale override.
- `ResolvedChannelContext`: Runtime resolution context for current request.
- `ChannelDetail`: Channel representation with target, module, and OAuth associations.
- `ChannelRecord`: Core channel entity record.
- `ChannelTargetRecord`: Deployment target configuration.
- `ChannelModuleBindingRecord`: Module surface binding record.
- `ChannelOauthAppRecord`: OAuth application binding record.
- `ChannelResolutionPolicySetDetail`: Resolution policy set with ordered rules.
- `ChannelResolutionRuleRecord`: Resolution rule definition and priority.
- `ChannelResolutionPredicateRecord`: Resolution condition predicate variant.
- `ChannelResolutionActionRecord`: Resolution target action.

### Transport
- `ApiError`: Typed error representation for REST and server function failures.
- Native server functions for bootstrap, channel CRUD, target CRUD, module bindings, OAuth bindings, and policy management.
- REST and native transports are selected once; a rejected mutation is not
  replayed through another transport.
- Target, module-binding and OAuth-binding removal require an observed
  snapshot in the admin transport. REST sends it as required JSON to the
  respective resource's POST `/remove` action; existing unconditional DELETE
  endpoints are retained for legacy clients, never used as a fallback.
  Both profiles compare state under the owner transaction and return a
  reloadable conflict on mismatch. An inactive OAuth app may still be unbound.

### UI Components
- `ChannelAdmin`: Root Leptos administration component for channel management.

## Platform Capability Bindings
- Fluid Frontend Architecture (FFA) administration package for `rustok-channel`.
- Compatible with Leptos hydration and SSR modes via `rustok-ui-core` and `rustok-ui-i18n`.
- Uses native server functions through `HostRuntimeContext`.

## Domain Collaborations
- Collaborates with `rustok-channel` domain service for channel routing and target mapping.
- Interacts with host authorization context for operator permissions.

## Minimum Contract Set

### Input DTOs/Commands
- `ChannelAdmin`: View component mounting the channel administration workspace.
- `CreateChannelPayload`: DTO for channel creation.
- `CreateChannelTargetPayload`: DTO for target attachment and modification.
- `BindChannelModulePayload`: DTO for module capability binding.
- `BindChannelOauthAppPayload`: DTO for OAuth application attachment.
- `CreateResolutionPolicySetPayload`: DTO for resolution policy set creation.
- `CreateResolutionRulePayload`: DTO for resolution rule addition.
- `UpdateResolutionRulePayload`: DTO for resolution rule updates.
- `ReorderResolutionRulesPayload`: Command for reordering resolution rules.

### Domain Invariants
- Channels must maintain unique slug identifiers within tenant boundaries.
- Target bindings and module associations validate configuration before mutation.
- Zero business logic in UI view layer; state mapping stays in `core`.
- All permission checks strictly enforce tenant boundary equality before authorization admission.

### Events / Outbox Side Effects
- Mutates channel routes, target deployments, and module bindings via channel service.

### Errors / Failure Codes
- `ApiError::Rest`: REST transport communication or deserialization errors.
- `ApiError::ServerFn`: Native server function execution errors.
- Validation failures propagate with descriptive user feedback.
- Network and server function errors handled gracefully without UI panics.
