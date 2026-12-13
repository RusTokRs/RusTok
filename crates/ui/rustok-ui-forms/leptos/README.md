# rustok-forms-leptos

Leptos 0.8 SSR-first adapter for the [`rustok-ui-forms`](../) core library.

For public component APIs, contexts, and accessibility invariants, see [CRATE_API.md](CRATE_API.md).

## Overview

`rustok-forms-leptos` provides structural form layout components, accessible input controls, lifecycle-aware buttons, and reactive context coordination designed for Leptos 0.8 and styled using RusToK design tokens.

Features:
- **SSR-First**: Server-side rendering generates correct HTML attributes (`selected`, `checked`, `novalidate`, `aria-*`, `method`, `action`) without hydration mismatches.
- **Accessibility (WAI-ARIA)**: Full `for`/`id` linking between `FormLabel` and controls, `aria-invalid` signaling, `aria-describedby` and `aria-errormessage` pointing to `{field}-message` / `{field}-description`, `aria-busy` on submit buttons, and `role="alert"` on errors.
- **Double-Submit Guard**: `<Form>` automatically suppresses subsequent submit attempts while in the `submitting` state.
- **Dirty Tracking Integration**: `<Form [dirty_tracker=...]>` coordinates with `DirtyTracker`, automatically marking fields dirty on user input and clearing on reset.
- **Layout Shift Prevention**: `<SubmitButton>` displays a spinner without collapsing button dimensions or hiding content when submitting text is omitted.
- **Browser-Safe File Uploads**: `<FormFileInput>` prevents `InvalidStateError` DOM exceptions by avoiding JavaScript `prop:value` bindings on file inputs.
- **Rich Input Controls**: Includes `FormInput`, `FormPasswordInput`, `FormNumberInput`, `FormSearchInput`, `FormColorInput`, `FormRangeInput`, `FormOtpInput`, `FormHiddenInput`, `FormTextarea`, `FormSelect`, `FormCheckbox`, `FormSwitch`, `FormRadioGroup`, and `FormFileInput`.

## Delivery modes

`Form` is interactive: it intercepts submission, disables native constraint validation,
and requires its caller to finish the asynchronous lifecycle. SSR markup alone does not
make its callback executable without hydration. `DocumentForm` is the explicit native
HTML alternative for scriptless SSR and ordinary browser navigation. It renders a typed
`DocumentFormMethod::Get` or `Post`, a supplied mounted action and optional read-only
`FormState`; it does not intercept submit/reset or set `novalidate`. Native constraint
validation remains enabled. POST authorization, CSRF, duplicate-write protection,
validation and post/redirect/error recovery belong to the owner HTTP contract, not this UI crate.
`FormInput` emits initial non-secret values and accepts an optional native datalist ID.
Hidden fields (including owner-provided form tokens), textarea, color and range controls
also render their initial values in the document. Password and file values must not be
serialized into HTML. Interactive controls combine explicit disabled conditions with the
pending form state, including controls placed directly inside the form.
A default `ResetButton` works natively in document mode; interactive button callbacks require hydration.
Do not use document GET for secrets or mutations. Interactive reset cannot unlock a pending submit.

## Components

### Structural Layout & Feedback
- `<DocumentForm method=DocumentFormMethod::Get action=...>`: Native HTML delivery with shared field components; optional read-only state for server-rendered errors.
- `<Form state=... on_submit=... [dirty_tracker=...] [auto_submitting=true] [on_reset=...] [method=...] [action=...] [id=...] [class=...]>`: Top-level form providing reactive `FormContext`.
- `<FormField name="fieldName" [id=...] [class=...]>`: Scope provider injecting `FieldContext` for its children.
- `<FormLabel [html_for=...] [required=true] [class=...]>`: Label that automatically turns `text-destructive` when the field is invalid and displays a red `*` with `aria-hidden="true"` when required.
- `<FormMessage [message=...] [show_all=false] [class=...]>`: Reactive error message with `role="alert"` and ID linked to the input's `aria-describedby` / `aria-errormessage`.
- `<FormDescription [class=...]>`: Subdued help text below input controls (alias: `FormHelperText`).
- `<FormError [title=...] [message=...] [on_dismiss=...] [class=...]>`: Banner displaying form-level (non-field) errors with `role="alert"`.

### Input Controls
- `<FormInput value=... [on_input=...] [input_type="text"|"email"|"search"|...] [required=true] [pattern=...] [min=...] [max=...]>`: Text input with error ring and ARIA attributes.
- `<FormPasswordInput value=... [on_input=...]>`: Dedicated password input with interactive show/hide visibility toggle.
- `<FormNumberInput value=... [min=...] [max=...] [step=...]>`: Specialized numeric input.
- `<FormSearchInput value=... [on_clear=...]>`: Search input with search icon and clear button.
- `<FormColorInput value=... [on_change=...] [label=...]>`: Color picker input with swatch preview.
- `<FormRangeInput value=... [min=0.0] [max=100.0] [step=1.0] [show_value=true]>`: Range slider with live numerical badge.
- `<FormOtpInput value=... [length=6] [on_complete=...]>`: Split-cell 2FA / OTP verification code input.
- `<FormHiddenInput value=... name=...>`: Hidden input for IDs, tokens, or fixed metadata.
- `<FormTextarea value=... [on_input=...] [rows=3] [cols=...]>`: Multi-line text input.
- `<FormSelect value=... options=... [placeholder=...]>`: Dropdown select with SSR `selected` attribute support.
- `<FormCheckbox checked=... [on_change=...] [label=...] [description=...]>`: Boolean checkbox with invalid state indicator.
- `<FormSwitch checked=... [on_change=...] [label=...] [description=...]>`: iOS-style animated toggle switch with ARIA switch semantics.
- `<FormRadioGroup value=... options=... [horizontal=false]>`: Accessible radio option group (`role="radiogroup"`).
- `<FormFileInput [accept=...] [multiple=true] [on_change=...]>`: Browser-safe file input.

### Actions
- `<SubmitButton [variant=ButtonVariant::Primary] [size=ButtonSize::Md] [full_width=false] [submitting_text="Saving..."]>`: Submit button with loading spinner, `aria-busy`, and double-submit disable state.
- `<ResetButton [variant=ButtonVariant::Outline] [size=ButtonSize::Md] [full_width=false] [on_reset=...]>`: Form reset button.

## Usage Example

```rust,ignore
use leptos::prelude::*;
use rustok_ui_forms::{DirtyTracker, FormState, FormValidator};
use rustok_forms_leptos::*;

#[component]
pub fn PostEditor() -> impl IntoView {
    let form_state = RwSignal::new(FormState::idle());
    let dirty_tracker = RwSignal::new(DirtyTracker::new());
    let (title, set_title) = signal(String::new());
    let (slug, set_slug) = signal(String::new());

    let on_submit = move |_| {
        let t = title.get();
        let s = slug.get();

        let val_result = FormValidator::new()
            .required("title", &t, "Title is required")
            .slug("slug", &s, "Slug must be valid kebab-case")
            .finish();

        match val_result {
            Ok(_) => {
                // Execute async API mutation...
                form_state.update(|state| state.set_submitted_success());
            }
            Err(errs) => {
                form_state.update(|state| state.set_field_errors(errs));
            }
        }
    };

    view! {
        <Form state=form_state dirty_tracker=dirty_tracker on_submit=on_submit class="space-y-4 max-w-md">
            <FormError />

            <FormField name="title">
                <FormLabel required=true>"Title"</FormLabel>
                <FormInput value=title on_input=set_title placeholder="Enter post title" />
                <FormDescription>"The public title of your article."</FormDescription>
                <FormMessage />
            </FormField>

            <FormField name="slug">
                <FormLabel required=true>"Slug"</FormLabel>
                <FormInput value=slug on_input=set_slug placeholder="e.g. my-first-post" />
                <FormMessage />
            </FormField>

            <div class="flex items-center gap-3">
                <SubmitButton submitting_text="Publishing...">"Publish"</SubmitButton>
                <ResetButton>"Cancel"</ResetButton>
            </div>
        </Form>
    }
}
```

## DynamicForm contract and limitations

`DynamicForm` requires a caller-owned `state` signal. The submit handler must transition it
to success or failure when its work finishes; otherwise the double-submit guard keeps the form
disabled. The `DynamicFormPayload` contains scalar `values` and typed multiple `selections`. Multiple
selections render as checkbox groups and are validated by the shared schema. Reset restores the
mount-time scalar values (including defaults for missing fields) and ordered selections.
When a dirty tracker is supplied, interactive dynamic forms reconcile it against the
mount-time payload after reactive updates, including externally controlled changes in
Leptos. Reverting a scalar or ordered selection clears its dirty mark. Missing and empty
selections compare equally; selection order is significant. The tracker is derived
for this form and should not be shared with unrelated forms. A successful submission
does not implicitly change the reset baseline; the owner remounts for a new saved baseline.
For ordinary `Form`, input events mark fields modified; the owner remains responsible
for comparing custom values and correlating async replies with the active request before
applying completion state. The form guard alone does not fence responses after an
owner-driven reset, record switch or remount.

Remount the form for a new record or a new reset baseline. A default `ResetButton` dispatches
the native reset event to `Form.on_reset`; a button-local callback is an explicit alternative.
Interactive reset is blocked during submission, and clears form errors and dirty tracking
before invoking the owner callback.
File fields remain unsupported: they display a limitation message, are disabled, and block submission;
use dedicated controls and an owner-defined typed upload/selection flow instead.
Leptos `values` and `selections` are optional writable signals.

`FormSelect` is single-select only: its value and callback carry one string.

Standalone `FormFileInput` forwards its native change event via `on_change`; file handling and
upload belong to the owning media/transport flow. This does not yet enable file fields in `DynamicForm`.

## Native control semantics

Checkboxes and switches use native checkbox inputs. The optional `value` prop supplies
the checked submission value (HTML defaults to `on`); unchecked controls are omitted
from native form data. Dynamic multi-select options use their actual option values.
Switches support native required validation, and radio groups support native keyboard
navigation and required validation. Supply a field-specific ID for repeated forms and
an accessible group label (via `FormLabel` or `aria_label`); radio option IDs use the
field ID and indexed suffixes. A password visibility button is keyboard reachable and
disabled during submission, but changing visibility requires an interactive renderer.
Browser-level keyboard and accessibility verification remains necessary.

## Responsive forms

Text inputs use mobile-first text sizing and a 44px minimum height on the default
spacing scale; desktop density is preserved with responsive classes. Form actions
stack on narrow screens and wrap at larger widths. Long messages can wrap without
forcing the form wider than its container. Split OTP cells wrap, expose digit labels
and use shared positional editing; full-code paste/autofill is not implemented.

When rendering multiple dynamic forms with the same schema, pass a distinct stable
`id_prefix` to each instance. This scopes visible and hidden control IDs, labels,
errors and multi-select option IDs without changing the payload field names. Ordinary
forms continue to use explicit `FormField.id` values for repeated field names.
Prefixes must be valid DOM ID fragments and unique within the page. Browser verification
in narrow dialogs, at high zoom and with touch input remains required.

`FormInput.omit_initial_value` suppresses the initial HTML value attribute for sensitive non-password fields, without disabling reactive DOM value updates. It is not a transport, cache or authorization boundary. Password and file values remain unconditionally excluded.
