# rustok-forms-dioxus

Dioxus 0.7 adapter for the [`rustok-ui-forms`](../) core library.

For public component APIs, contexts, and accessibility invariants, see [CRATE_API.md](CRATE_API.md).

## Overview

`rustok-forms-dioxus` provides structural form layout components, accessible input controls, lifecycle-aware buttons, and reactive context coordination designed for Dioxus 0.7 and styled using RusToK design tokens.

Features:
- **Full Parity with Leptos Adapter**: Mirrors the same API, structural components, and styling conventions as `rustok-forms-leptos`.
- **Accessibility (WAI-ARIA)**: Full `for`/`id` linking between `FormLabel` and controls, `aria-invalid` signaling, `aria-describedby` and `aria-errormessage` pointing to `{field}-message` / `{field}-description`, `aria-busy` on submit buttons, and `role="alert"` on errors.
- **Double-Submit Guard**: `<Form>` automatically suppresses subsequent submit attempts while in the `submitting` state.
- **Dirty Tracking Integration**: `<Form [dirty_tracker=...]>` coordinates with `DirtyTracker`, automatically marking fields dirty on user input and clearing on reset.
- **Layout Shift Prevention**: `<SubmitButton>` displays a spinner without collapsing button dimensions or hiding content when submitting text is omitted.
- **Rich Input Controls**: Includes `FormInput`, `FormPasswordInput`, `FormNumberInput`, `FormSearchInput`, `FormColorInput`, `FormRangeInput`, `FormOtpInput`, `FormHiddenInput`, `FormTextarea`, `FormSelect`, `FormCheckbox`, `FormSwitch`, `FormRadioGroup`, and `FormFileInput`.

## Components

### Structural Layout & Feedback
- `Form { state, on_submit, [dirty_tracker], [auto_submitting=true], [on_reset], [method], [action], [id], [class] }`: Top-level form providing reactive `FormContext`.
- `FormField { name, [id], [class] }`: Scope provider injecting `FieldContext` for its children.
- `FormLabel { [html_for], [required=true], [class] }`: Label that automatically turns `text-destructive` when the field is invalid and displays a red `*` with `aria-hidden="true"` when required.
- `FormMessage { [message], [show_all=false], [class] }`: Reactive error message with `role="alert"` and ID linked to the input's `aria-describedby` / `aria-errormessage`.
- `FormDescription { [class] }`: Subdued help text below input controls (alias: `FormHelperText`).
- `FormError { [title], [message], [on_dismiss], [class] }`: Banner displaying form-level (non-field) errors with `role="alert"`.

### Input Controls
- `FormInput { value, [on_input], [input_type="text"|"email"|"search"|...], [required=true], [pattern], [min], [max] }`: Text input with error ring and ARIA attributes.
- `FormPasswordInput { value, [on_input] }`: Dedicated password input with interactive show/hide visibility toggle.
- `FormNumberInput { value, [min], [max], [step] }`: Specialized numeric input.
- `FormSearchInput { value, [on_clear] }`: Search input with search icon and clear button.
- `FormColorInput { value, [on_change], [label] }`: Color picker input with swatch preview.
- `FormRangeInput { value, [min=0.0], [max=100.0], [step=1.0], [show_value=true] }`: Range slider with live numerical badge.
- `FormOtpInput { value, [length=6], [on_complete] }`: Split-cell 2FA / OTP verification code input.
- `FormHiddenInput { value, name }`: Hidden input for IDs, tokens, or fixed metadata.
- `FormTextarea { value, [on_input], [rows=3], [cols] }`: Multi-line text input.
- `FormSelect { value, options, [placeholder] }`: Dropdown select with `FieldOption` support.
- `FormCheckbox { checked, [on_change], [label], [description] }`: Boolean checkbox with invalid state indicator.
- `FormSwitch { checked, [on_change], [label], [description] }`: iOS-style animated toggle switch with ARIA switch semantics.
- `FormRadioGroup { value, options, [horizontal=false] }`: Accessible radio option group (`role="radiogroup"`).
- `FormFileInput { [accept], [multiple=true] }`: Browser-safe file input.

### Actions
- `SubmitButton { [variant=ButtonVariant::Primary], [size=ButtonSize::Md], [full_width=false], [submitting_text="Saving..."] }`: Submit button with loading spinner, `aria-busy`, and double-submit disable state.
- `ResetButton { [variant=ButtonVariant::Outline], [size=ButtonSize::Md], [full_width=false], [on_reset] }`: Form reset button.

## Usage Example

```rust,ignore
use dioxus::prelude::*;
use rustok_ui_forms::{DirtyTracker, FormState, FormValidator};
use rustok_forms_dioxus::*;

#[component]
pub fn PostEditor() -> Element {
    let mut form_state = use_signal(FormState::idle);
    let dirty_tracker = use_signal(DirtyTracker::new);
    let mut title = use_signal(String::new);
    let mut slug = use_signal(String::new);

    let on_submit = move |_| {
        let t = title.read().clone();
        let s = slug.read().clone();

        let val_result = FormValidator::new()
            .required("title", &t, "Title is required")
            .slug("slug", &s, "Slug must be valid kebab-case")
            .finish();

        match val_result {
            Ok(_) => {
                // Execute async API mutation...
                form_state.write().set_submitted_success();
            }
            Err(errs) => {
                form_state.write().set_field_errors(errs);
            }
        }
    };

    rsx! {
        Form {
            state: form_state,
            dirty_tracker: dirty_tracker,
            on_submit: on_submit,
            class: "space-y-4 max-w-md",

            FormError {}

            FormField {
                name: "title",
                FormLabel { required: true, "Title" }
                FormInput {
                    value: title.read().clone(),
                    on_input: move |v| title.set(v),
                    placeholder: "Enter post title",
                }
                FormDescription { "The public title of your article." }
                FormMessage {}
            }

            FormField {
                name: "slug",
                FormLabel { required: true, "Slug" }
                FormInput {
                    value: slug.read().clone(),
                    on_input: move |v| slug.set(v),
                    placeholder: "e.g. my-first-post",
                }
                FormMessage {}
            }

            div {
                class: "flex items-center gap-3",
                SubmitButton {
                    submitting_text: "Publishing...",
                    "Publish"
                }
                ResetButton {
                    "Cancel"
                }
            }
        }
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
Dioxus `initial_values` and `initial_selections` are copied on mount, not controlled by later parent changes.

Standalone `FormFileInput` forwards its native `FormEvent` via `on_change`; callers can use
`event.files()` and must route uploads through the owning media/transport flow. This does not yet
enable file fields in `DynamicForm`.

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
