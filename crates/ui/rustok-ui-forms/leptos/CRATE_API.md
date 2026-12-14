# rustok-forms-leptos / CRATE_API

## Purpose
`rustok-forms-leptos` provides Leptos 0.8 SSR-first reactive component adapters for the framework-agnostic `rustok-ui-forms` library. It exposes structural form layouts, accessible input controls, lifecycle-aware submit buttons, and reactive context coordination with automated WAI-ARIA wiring.

## Architecture & Responsibilities
- **Reactive Context Coordination**: `<Form>` injects `FormContext` down the Leptos reactive component tree, and `<FormField>` scopes individual `FieldContext` instances for nested controls, labels, and error messages.
- **SSR & Hydration Parity**: Server-side rendering emits exact HTML attributes without hydration mismatches or layout shifts.
- **WAI-ARIA Accessibility**: Automatically computes and links `for`/`id`, `aria-invalid`, `aria-describedby`, and `aria-errormessage` IDs between labels, controls, descriptions, and error messages.
- **Submission Lifecycle & Double-Submit Guard**: `<SubmitButton>` observes the reactive form state, rendering loading spinners and preventing duplicate submissions while the form is in `Submitting` status.
- **Rich Input Primitives**: Provides accessible, Tailwind-styled Leptos components for all standard form input kinds (Text, Password with reveal toggle, Number, Search, Color, Range, Split OTP/2FA, Textarea, Select, Checkbox, Switch, RadioGroup, File input).

## Public Surface
### Primary Components
- `Form`: Interactive top-level form component providing reactive `FormContext`, double-submit guard, and dirty tracker coordination. Callback delivery requires an interactive runtime; a reset cannot release a pending submit.
- `DocumentForm` / `DocumentFormMethod`: Native HTML GET/POST form, explicit mounted action, optional read-only `FormState`, no submit/reset interception and native constraint validation. The owner endpoint is responsible for CSRF, authorization, duplicate-write prevention, validation and response recovery. No automatic transport or mutation is introduced.
- `FormField`: Scoped field container injecting `FieldContext` for children.
- `FormLabel`: Accessible label linked to input controls with required asterisk indicator.
- `FormMessage`: Error message linked to `aria-describedby` / `aria-errormessage`.
- `FormDescription` / `FormHelperText`: Accessible help text linked via ARIA.
- `FormError`: Form-level error banner with alert semantics.
- `FormInput`: General text/email/search input control.
- `FormPasswordInput`: Password input with show/hide toggle.
- `FormNumberInput`: Specialized numeric input control.
- `FormSearchInput`: Search input with clear trigger.
- `FormColorInput`: Color picker with swatch indicator.
- `FormRangeInput`: Range slider with live numerical badge.
- `FormOtpInput`: Split-cell 2FA / OTP verification code input.
- `FormHiddenInput`: Hidden input control.
- `FormTextarea`: Multi-line text input control.
- `FormSelect`: Accessible dropdown select control.
- `FormCheckbox`: Native checkbox with optional submitted value; unchecked controls are omitted from native form data.
- `FormSwitch`: Native checkbox with switch semantics, optional submitted value and required validation.
- `FormRadioGroup`: Native radio group with field-scoped option IDs, accessible group name and required validation.
- `FormFileInput`: Browser-safe file input control.
- `SubmitButton`: Lifecycle-aware submit button with spinner and double-submit guard.
- `ResetButton`: Dispatches native reset to `Form.on_reset` by default; a supplied button-local callback opts into a separate button action. Interactive reset clears errors and dirty state before the callback and cannot unlock an in-flight submission.

### Public Types & Contexts
- `FormContext`: Reactive context managing form lifecycle signals, dirty state, and field errors.
- `FieldContext`: Reactive context scoping a single field's ID, name, error, and ARIA descriptors.
- `ButtonVariant`: Button style presets (`Primary`, `Secondary`, `Destructive`, `Outline`, `Ghost`).
- `ButtonSize`: Button sizing scale (`Sm`, `Md`, `Lg`).

## Invariants & Guarantees
- **Hydration and SSR Parity**: Emits valid, compliant SSR HTML matching client hydration output without divergence.
- **Framework Parity**: Maintained with 1:1 structural and component parity against `rustok-forms-dioxus`.
- **WAI-ARIA Accessibility**: Automated and complete `for`/`id` linking, `aria-invalid`, `aria-describedby`, and `aria-errormessage` bindings.
- **Dynamic Dirty Tracking**: The supplied tracker is reconciled reactively against the mount-time payload; restoring values removes dirty marks. The baseline is not automatically changed by success.
- **Async Ownership**: Request correlation belongs to the owner; presentation state is not a request token.
- **Double-Submit Prevention**: Submission triggers and editable controls are disabled whenever the underlying `FormState` reports `is_submitting`; explicit disabled conditions cannot override this guard.
- **Document Values**: Initial hidden, textarea, color and range values render into HTML independently of hydration. Password and file values are excluded from initial value serialization.
- **Boundary Isolation**: Depends purely on `rustok-ui-forms` core models and `leptos`; never accesses backend storage or private tables directly.

## Dependencies & Boundaries
- **Direct Dependencies**:
  - `rustok-ui-forms`: Framework-agnostic form state, validation, field contracts, and dirty tracking core.
  - `leptos`: Leptos 0.8 reactive framework primitives, view macro, signals, and SSR/hydration support.
- **Zero Host Coupling**: Can be used in any Leptos 0.8 SSR, CSR, or hybrid application.

### Responsive and identity contract

`DynamicForm.id_prefix` optionally scopes generated DOM IDs without changing the
schema keys or submission payload. Provide a unique stable prefix for repeated forms.
Controls and actions use responsive sizes and wrapping; split OTP uses the shared
positional edit helper, not full-code paste or autofill.

`FormInput.omit_initial_value` suppresses the initial HTML value attribute for sensitive non-password fields, without disabling reactive DOM value updates. It is not a transport, cache or authorization boundary. Password and file values remain unconditionally excluded.
