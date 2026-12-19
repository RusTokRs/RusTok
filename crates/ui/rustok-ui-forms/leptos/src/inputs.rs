//! Interactive form control components styled with RusToK design tokens.
//!
//! All controls automatically detect when rendered inside a [`FormField`](crate::FormField)
//! via [`FieldContext`], inheriting the field name,
//! accessibility attributes (`aria-invalid`, `aria-describedby`, `aria-errormessage`),
//! error state styling (`border-destructive`), and dirty tracking integration.

use leptos::ev::Event;
use leptos::prelude::*;
use rustok_ui_forms::FieldOption;

use crate::context::{FieldContext, FormContext};

fn control_disabled(disabled: Option<Signal<bool>>, field: Option<FieldContext>) -> Signal<bool> {
    let form = use_context::<FormContext>();
    Signal::derive(move || {
        disabled.is_some_and(|signal| signal.get())
            || field.as_ref().is_some_and(|field| field.is_submitting())
            || form.is_some_and(|form| form.state.get().is_submitting)
    })
}

// ─── FormInput ─────────────────────────────────────────────────────────────

/// Text-like input component (text, email, password, number, search, url, date, etc.).
#[component]
pub fn FormInput(
    /// Value signal.
    #[prop(into)]
    value: Signal<String>,
    /// Suppress the initial value attribute in HTML for sensitive non-password fields.
    /// The live DOM value remains controlled by the value signal.
    #[prop(optional)]
    omit_initial_value: bool,
    /// Callback on input.
    #[prop(optional, into)]
    on_input: Option<Callback<String>>,
    /// Callback on change.
    #[prop(optional, into)]
    on_change: Option<Callback<String>>,
    /// Callback on blur.
    #[prop(optional, into)]
    on_blur: Option<Callback<()>>,
    /// Callback on focus.
    #[prop(optional, into)]
    on_focus: Option<Callback<()>>,
    /// Input type (e.g. "text", "email", "password", "number", "search", "url"). Defaults to "text".
    #[prop(optional)]
    input_type: Option<&'static str>,
    /// Field name. Defaults to the enclosing `FormField` name if omitted.
    #[prop(optional, into)]
    name: Option<String>,
    /// Input ID. Defaults to enclosing `FormField` ID if omitted.
    #[prop(optional, into)]
    id: Option<String>,
    /// Placeholder text.
    #[prop(optional, into)]
    placeholder: Option<String>,
    /// Additional disabled state. Form submission always disables the control.
    #[prop(optional, into)]
    disabled: Option<Signal<bool>>,
    /// Required attribute.
    #[prop(optional)]
    required: bool,
    /// Read-only state.
    #[prop(optional)]
    readonly: bool,
    /// Autofocus state.
    #[prop(optional)]
    autofocus: bool,
    /// Minimum value (for numbers, dates).
    #[prop(optional, into)]
    min: Option<String>,
    /// Maximum value (for numbers, dates).
    #[prop(optional, into)]
    max: Option<String>,
    /// Step value (for numbers).
    #[prop(optional, into)]
    step: Option<String>,
    /// Minimum text length.
    #[prop(optional)]
    minlength: Option<usize>,
    /// Maximum text length.
    #[prop(optional)]
    maxlength: Option<usize>,
    /// Regex pattern for client-side hint.
    #[prop(optional, into)]
    pattern: Option<String>,
    /// Autocomplete attribute.
    #[prop(optional, into)]
    autocomplete: Option<String>,
    /// Optional native datalist ID.
    #[prop(optional_no_strip)]
    list: Option<String>,
    /// Explicit ARIA label.
    #[prop(optional, into)]
    aria_label: Option<String>,
    /// Explicit ARIA describedby override.
    #[prop(optional, into)]
    aria_describedby: Option<String>,
    /// Extra CSS classes.
    #[prop(optional, into)]
    class: String,
) -> impl IntoView {
    let field = use_context::<FieldContext>();

    let t = input_type.unwrap_or("text");
    // HTML must carry the initial value for document rendering, independently
    // of DOM property writes. Never serialize password or file values.
    let initial_html_value = (!omit_initial_value
        && !t.eq_ignore_ascii_case("password")
        && !t.eq_ignore_ascii_case("file"))
    .then(|| value.get_untracked());
    let name_attr = name.or_else(|| field.as_ref().map(|f| f.name.clone()));
    let input_id = id.or_else(|| {
        field
            .as_ref()
            .map(|f| f.id.clone())
            .or_else(|| name_attr.clone())
    });

    let is_disabled = control_disabled(disabled, field.clone());

    let field_for_invalid = field.clone();
    let is_invalid = Signal::derive(move || {
        field_for_invalid
            .as_ref()
            .map(|f| f.is_invalid())
            .unwrap_or(false)
    });

    let id_for_desc = field
        .as_ref()
        .map(|f| f.id.clone())
        .or_else(|| input_id.clone());
    let aria_describedby_signal = move || {
        if let Some(ref explicit) = aria_describedby {
            return Some(explicit.clone());
        }
        id_for_desc.as_ref().map(|n| {
            if is_invalid.get() {
                format!("{n}-message")
            } else {
                format!("{n}-description")
            }
        })
    };

    let id_for_err = field
        .as_ref()
        .map(|f| f.id.clone())
        .or_else(|| input_id.clone());
    let aria_errormessage_signal = move || {
        if is_invalid.get() {
            id_for_err.as_ref().map(|n| format!("{n}-message"))
        } else {
            None
        }
    };

    let input_class = move || {
        let base = "min-w-0 w-full min-h-11 sm:min-h-9 rounded-xl border bg-background px-3 py-2 text-base sm:text-xs text-foreground placeholder:text-muted-foreground/60 outline-none transition disabled:cursor-not-allowed disabled:opacity-50";
        let state_border = if is_invalid.get() {
            "border-destructive text-destructive focus:border-destructive focus:ring-1 focus:ring-destructive/30"
        } else {
            "border-border focus:border-primary focus:ring-1 focus:ring-primary/20"
        };
        if class.is_empty() {
            format!("{base} {state_border}")
        } else {
            format!("{base} {state_border} {class}")
        }
    };

    let field_for_dirty = field;
    let on_input_handler = move |ev| {
        let val = event_target_value(&ev);
        if let Some(ref f) = field_for_dirty {
            f.mark_dirty();
        }
        if let Some(cb) = on_input {
            cb.run(val);
        }
    };

    let on_change_handler = move |ev: Event| {
        if let Some(cb) = on_change {
            cb.run(event_target_value(&ev));
        }
    };

    let on_blur_handler = move |_| {
        if let Some(cb) = on_blur {
            cb.run(());
        }
    };

    let on_focus_handler = move |_| {
        if let Some(cb) = on_focus {
            cb.run(());
        }
    };

    view! {
        <input
            id=input_id
            type=t
            name=name_attr
            placeholder=placeholder
            value=initial_html_value
            list=list
            prop:value=move || value.get()
            {.. (
                leptos::ev::on(leptos::ev::input, on_input_handler),
                leptos::ev::on(leptos::ev::change, on_change_handler),
                leptos::ev::on(leptos::ev::blur, on_blur_handler),
                leptos::ev::on(leptos::ev::focus, on_focus_handler),
            )}
            disabled=move || is_disabled.get()
            required=required
            readonly=readonly
            autofocus=autofocus
            min=min
            max=max
            step=step
            minlength=minlength
            maxlength=maxlength
            pattern=pattern
            autocomplete=autocomplete
            aria-label=aria_label
            aria-invalid=move || if is_invalid.get() { "true" } else { "false" }
            aria-describedby=aria_describedby_signal
            aria-errormessage=aria_errormessage_signal
            class=input_class
        />
    }
}

// ─── FormPasswordInput ─────────────────────────────────────────────────────

/// Specialized password input with show/hide password toggle.
#[component]
pub fn FormPasswordInput(
    /// Value signal.
    #[prop(into)]
    value: Signal<String>,
    /// Callback on input.
    #[prop(optional, into)]
    on_input: Option<Callback<String>>,
    /// Callback on change.
    #[prop(optional, into)]
    on_change: Option<Callback<String>>,
    /// Callback on blur.
    #[prop(optional, into)]
    on_blur: Option<Callback<()>>,
    /// Field name. Defaults to the enclosing `FormField` name if omitted.
    #[prop(optional, into)]
    name: Option<String>,
    /// Input ID. Defaults to enclosing `FormField` ID if omitted.
    #[prop(optional, into)]
    id: Option<String>,
    /// Placeholder text.
    #[prop(optional, into)]
    placeholder: Option<String>,
    /// Disabled state.
    #[prop(optional, into)]
    disabled: Option<Signal<bool>>,
    /// Required attribute.
    #[prop(optional)]
    required: bool,
    /// Read-only state.
    #[prop(optional)]
    readonly: bool,
    /// Autocomplete attribute (e.g. "current-password", "new-password").
    #[prop(optional, into)]
    autocomplete: Option<String>,
    /// Extra CSS classes on the input container.
    #[prop(optional, into)]
    class: String,
) -> impl IntoView {
    let field = use_context::<FieldContext>();

    let name_attr = name.or_else(|| field.as_ref().map(|f| f.name.clone()));
    let input_id = id.or_else(|| {
        field
            .as_ref()
            .map(|f| f.id.clone())
            .or_else(|| name_attr.clone())
    });

    let show_password = RwSignal::new(false);

    let is_disabled = control_disabled(disabled, field.clone());

    let field_for_invalid = field.clone();
    let is_invalid = Signal::derive(move || {
        field_for_invalid
            .as_ref()
            .map(|f| f.is_invalid())
            .unwrap_or(false)
    });

    let id_for_desc = field
        .as_ref()
        .map(|f| f.id.clone())
        .or_else(|| input_id.clone());
    let aria_describedby_signal = move || {
        id_for_desc.as_ref().map(|n| {
            if is_invalid.get() {
                format!("{n}-message")
            } else {
                format!("{n}-description")
            }
        })
    };

    let field_for_dirty = field;
    let on_input_handler = move |ev| {
        let val = event_target_value(&ev);
        if let Some(ref f) = field_for_dirty {
            f.mark_dirty();
        }
        if let Some(cb) = on_input {
            cb.run(val);
        }
    };

    let on_change_handler = move |ev: Event| {
        if let Some(cb) = on_change {
            cb.run(event_target_value(&ev));
        }
    };

    let on_blur_handler = move |_| {
        if let Some(cb) = on_blur {
            cb.run(());
        }
    };

    let toggle_visibility = move |_| {
        if !is_disabled.get() {
            show_password.update(|v| *v = !*v);
        }
    };

    let input_class = move || {
        let base = "min-w-0 w-full min-h-11 sm:min-h-9 rounded-xl border bg-background pl-3 pr-12 py-2 text-base sm:text-xs text-foreground placeholder:text-muted-foreground/60 outline-none transition disabled:cursor-not-allowed disabled:opacity-50";
        let state_border = if is_invalid.get() {
            "border-destructive text-destructive focus:border-destructive focus:ring-1 focus:ring-destructive/30"
        } else {
            "border-border focus:border-primary focus:ring-1 focus:ring-primary/20"
        };
        if class.is_empty() {
            format!("{base} {state_border}")
        } else {
            format!("{base} {state_border} {class}")
        }
    };

    view! {
        <div class="relative flex min-w-0 w-full items-center">
            <input
                id=input_id
                type=move || if show_password.get() { "text" } else { "password" }
                name=name_attr
                placeholder=placeholder
                prop:value=move || value.get()
                on:input=on_input_handler
                on:change=on_change_handler
                on:blur=on_blur_handler
                disabled=move || is_disabled.get()
                required=required
                readonly=readonly
                autocomplete=autocomplete
                aria-invalid=move || if is_invalid.get() { "true" } else { "false" }
                aria-describedby=aria_describedby_signal
                class=input_class
            />
            <button
                type="button"
                disabled=move || is_disabled.get()
                on:click=toggle_visibility
                aria-label=move || if show_password.get() { "Hide password" } else { "Show password" }
                class="absolute right-0.5 inline-flex h-10 w-10 sm:h-8 sm:w-8 items-center justify-center text-muted-foreground hover:text-foreground transition rounded focus-visible:outline focus-visible:outline-2 focus-visible:outline-primary disabled:opacity-50"
            >
                {move || if show_password.get() {
                    view! {
                        <svg class="w-4 h-4" fill="none" viewBox="0 0 24 24" stroke="currentColor" stroke-width="2">
                            <path stroke-linecap="round" stroke-linejoin="round" d="M13.875 18.825A10.05 10.05 0 0112 19c-4.478 0-8.268-2.943-9.543-7a9.97 9.97 0 011.563-3.029m5.858.908a3 3 0 114.243 4.243M9.878 9.878l4.242 4.242M9.88 9.88l-3.29-3.29m7.532 7.532l3.29 3.29M3 3l18 18" />
                        </svg>
                    }.into_any()
                } else {
                    view! {
                        <svg class="w-4 h-4" fill="none" viewBox="0 0 24 24" stroke="currentColor" stroke-width="2">
                            <path stroke-linecap="round" stroke-linejoin="round" d="M15 12a3 3 0 11-6 0 3 3 0 016 0z" />
                            <path stroke-linecap="round" stroke-linejoin="round" d="M2.458 12C3.732 7.943 7.523 5 12 5c4.478 0 8.268 2.943 9.542 7-1.274 4.057-5.064 7-9.542 7-4.477 0-8.268-2.943-9.542-7z" />
                        </svg>
                    }.into_any()
                }}
            </button>
        </div>
    }
}

// ─── FormNumberInput ───────────────────────────────────────────────────────

/// Dedicated number input component with numeric constraints.
#[component]
pub fn FormNumberInput(
    /// Numeric string value signal.
    #[prop(into)]
    value: Signal<String>,
    /// Callback on input.
    #[prop(optional, into)]
    on_input: Option<Callback<String>>,
    /// Callback on change.
    #[prop(optional, into)]
    on_change: Option<Callback<String>>,
    /// Callback on blur.
    #[prop(optional, into)]
    on_blur: Option<Callback<()>>,
    /// Field name.
    #[prop(optional, into)]
    name: Option<String>,
    /// Input ID.
    #[prop(optional, into)]
    id: Option<String>,
    /// Placeholder.
    #[prop(optional, into)]
    placeholder: Option<String>,
    /// Minimum value constraint.
    #[prop(optional_no_strip)]
    min: Option<f64>,
    /// Maximum value constraint.
    #[prop(optional_no_strip)]
    max: Option<f64>,
    /// Step interval.
    #[prop(optional_no_strip)]
    step: Option<f64>,
    /// Disabled state.
    #[prop(optional, into)]
    disabled: Option<Signal<bool>>,
    /// Required attribute.
    #[prop(optional)]
    required: bool,
    /// Read-only state.
    #[prop(optional)]
    readonly: bool,
    /// Extra CSS classes.
    #[prop(optional, into)]
    class: String,
) -> impl IntoView {
    let min_str = min.map(|v| v.to_string());
    let max_str = max.map(|v| v.to_string());
    let step_str = step.map(|v| v.to_string());

    FormInput(FormInputProps {
        value,
        omit_initial_value: false,
        on_input,
        on_change,
        on_blur,
        on_focus: None,
        input_type: Some("number"),
        name,
        id,
        placeholder,
        disabled,
        required,
        readonly,
        autofocus: false,
        min: min_str,
        max: max_str,
        step: step_str,
        minlength: None,
        maxlength: None,
        pattern: None,
        autocomplete: None,
        list: None,
        aria_label: None,
        aria_describedby: None,
        class,
    })
}

// ─── FormSearchInput ───────────────────────────────────────────────────────

/// Specialized search input with search icon and optional clear button.
#[component]
pub fn FormSearchInput(
    /// Value signal.
    #[prop(into)]
    value: Signal<String>,
    /// Callback on input.
    #[prop(optional, into)]
    on_input: Option<Callback<String>>,
    /// Callback on clear button click.
    #[prop(optional, into)]
    on_clear: Option<Callback<()>>,
    /// Field name.
    #[prop(optional, into)]
    name: Option<String>,
    /// Input ID.
    #[prop(optional, into)]
    id: Option<String>,
    /// Placeholder text. Defaults to "Search...".
    #[prop(optional, into)]
    placeholder: Option<String>,
    /// Disabled state, including any schema-level constraint.
    #[prop(optional, into)]
    disabled: Option<Signal<bool>>,
    /// Required attribute.
    #[prop(optional)]
    required: bool,
    /// Extra CSS classes.
    #[prop(optional, into)]
    class: String,
) -> impl IntoView {
    let ph = placeholder.unwrap_or_else(|| "Search...".to_string());

    let field = use_context::<FieldContext>();
    let is_disabled = control_disabled(disabled, field);
    let val = value;
    let has_value = Signal::derive(move || !val.get().is_empty());

    let on_clear_click = move |_| {
        if !is_disabled.get_untracked() {
            if let Some(cb) = on_clear {
                cb.run(());
            }
        }
    };

    view! {
        <div class="relative flex min-w-0 w-full items-center">
            <span class="absolute left-3 text-muted-foreground pointer-events-none">
                <svg class="w-3.5 h-3.5" fill="none" viewBox="0 0 24 24" stroke="currentColor" stroke-width="2">
                    <path stroke-linecap="round" stroke-linejoin="round" d="M21 21l-6-6m2-5a7 7 0 11-14 0 7 7 0 0114 0z" />
                </svg>
            </span>
            {FormInput(FormInputProps {
                value,
                omit_initial_value: false,
                on_input,
                on_change: None,
                on_blur: None,
                on_focus: None,
                input_type: Some("search"),
                name,
                id,
                placeholder: Some(ph),
                disabled: Some(is_disabled),
                required,
                readonly: false,
                autofocus: false,
                min: None,
                max: None,
                step: None,
                minlength: None,
                maxlength: None,
                pattern: None,
                autocomplete: None,
                list: None,
                aria_label: None,
                aria_describedby: None,
                class: format!("pl-8 pr-12 {class}"),
            })}
            {move || (on_clear.is_some() && has_value.get()).then(|| view! {
                <button
                    type="button"
                    on:click=on_clear_click
                    disabled=move || is_disabled.get()
                    aria-label="Clear search"
                    class="absolute right-0.5 inline-flex h-10 w-10 sm:h-8 sm:w-8 items-center justify-center text-muted-foreground hover:text-foreground transition rounded focus-visible:outline focus-visible:outline-2 focus-visible:outline-primary disabled:opacity-50"
                >
                    <svg class="w-3.5 h-3.5" fill="none" viewBox="0 0 24 24" stroke="currentColor" stroke-width="2">
                        <path stroke-linecap="round" stroke-linejoin="round" d="M6 18L18 6M6 6l12 12" />
                    </svg>
                </button>
            })}
        </div>
    }
}

// ─── FormHiddenInput ───────────────────────────────────────────────────────

/// Hidden form input for IDs, tokens, or fixed metadata.
#[component]
pub fn FormHiddenInput(
    /// Value signal.
    #[prop(into)]
    value: Signal<String>,
    /// Field name.
    #[prop(into)]
    name: String,
    /// Input ID.
    #[prop(optional, into)]
    id: Option<String>,
) -> impl IntoView {
    let input_id = id.unwrap_or_else(|| name.clone());
    view! {
        <input
            type="hidden"
            id=input_id
            name=name
            value=value.get_untracked()
            prop:value=move || value.get()
        />
    }
}

// ─── FormTextarea ──────────────────────────────────────────────────────────

/// Multi-line textarea component.
#[component]
pub fn FormTextarea(
    /// Value signal.
    #[prop(into)]
    value: Signal<String>,
    /// Callback on input.
    #[prop(optional, into)]
    on_input: Option<Callback<String>>,
    /// Callback on change.
    #[prop(optional, into)]
    on_change: Option<Callback<String>>,
    /// Callback on blur.
    #[prop(optional, into)]
    on_blur: Option<Callback<()>>,
    /// Field name. Defaults to the enclosing `FormField` name if omitted.
    #[prop(optional, into)]
    name: Option<String>,
    /// Textarea ID. Defaults to enclosing `FormField` ID if omitted.
    #[prop(optional, into)]
    id: Option<String>,
    /// Placeholder text.
    #[prop(optional, into)]
    placeholder: Option<String>,
    /// Number of rows. Defaults to 3.
    #[prop(optional)]
    rows: Option<u32>,
    /// Number of columns.
    #[prop(optional)]
    cols: Option<u32>,
    /// Disabled state.
    #[prop(optional, into)]
    disabled: Option<Signal<bool>>,
    /// Required attribute.
    #[prop(optional)]
    required: bool,
    /// Read-only attribute.
    #[prop(optional)]
    readonly: bool,
    /// Autofocus attribute.
    #[prop(optional)]
    autofocus: bool,
    /// Minimum text length.
    #[prop(optional)]
    minlength: Option<usize>,
    /// Maximum text length.
    #[prop(optional)]
    maxlength: Option<usize>,
    /// Explicit ARIA describedby override.
    #[prop(optional, into)]
    aria_describedby: Option<String>,
    /// Extra CSS classes.
    #[prop(optional, into)]
    class: String,
) -> impl IntoView {
    let field = use_context::<FieldContext>();

    let name_attr = name.or_else(|| field.as_ref().map(|f| f.name.clone()));
    let textarea_id = id.or_else(|| {
        field
            .as_ref()
            .map(|f| f.id.clone())
            .or_else(|| name_attr.clone())
    });
    let r = rows.unwrap_or(3);

    let is_disabled = control_disabled(disabled, field.clone());

    let field_for_invalid = field.clone();
    let is_invalid = Signal::derive(move || {
        field_for_invalid
            .as_ref()
            .map(|f| f.is_invalid())
            .unwrap_or(false)
    });

    let id_for_desc = field
        .as_ref()
        .map(|f| f.id.clone())
        .or_else(|| textarea_id.clone());
    let aria_describedby_signal = move || {
        if let Some(ref explicit) = aria_describedby {
            return Some(explicit.clone());
        }
        id_for_desc.as_ref().map(|n| {
            if is_invalid.get() {
                format!("{n}-message")
            } else {
                format!("{n}-description")
            }
        })
    };

    let id_for_err = field
        .as_ref()
        .map(|f| f.id.clone())
        .or_else(|| textarea_id.clone());
    let aria_errormessage_signal = move || {
        if is_invalid.get() {
            id_for_err.as_ref().map(|n| format!("{n}-message"))
        } else {
            None
        }
    };

    let textarea_class = move || {
        let base = "min-w-0 w-full min-h-11 sm:min-h-9 rounded-xl border bg-background px-3 py-2 text-base sm:text-xs text-foreground placeholder:text-muted-foreground/60 outline-none transition resize-y disabled:cursor-not-allowed disabled:opacity-50";
        let state_border = if is_invalid.get() {
            "border-destructive text-destructive focus:border-destructive focus:ring-1 focus:ring-destructive/30"
        } else {
            "border-border focus:border-primary focus:ring-1 focus:ring-primary/20"
        };
        if class.is_empty() {
            format!("{base} {state_border}")
        } else {
            format!("{base} {state_border} {class}")
        }
    };

    let field_for_dirty = field;
    let on_input_handler = move |ev| {
        let val = event_target_value(&ev);
        if let Some(ref f) = field_for_dirty {
            f.mark_dirty();
        }
        if let Some(cb) = on_input {
            cb.run(val);
        }
    };

    let on_change_handler = move |ev: Event| {
        if let Some(cb) = on_change {
            cb.run(event_target_value(&ev));
        }
    };

    let on_blur_handler = move |_| {
        if let Some(cb) = on_blur {
            cb.run(());
        }
    };

    view! {
        <textarea
            id=textarea_id
            name=name_attr
            rows=r
            cols=cols
            placeholder=placeholder
            prop:value=move || value.get()
            on:input=on_input_handler
            on:change=on_change_handler
            on:blur=on_blur_handler
            disabled=move || is_disabled.get()
            required=required
            readonly=readonly
            autofocus=autofocus
            minlength=minlength
            maxlength=maxlength
            aria-invalid=move || if is_invalid.get() { "true" } else { "false" }
            aria-describedby=aria_describedby_signal
            aria-errormessage=aria_errormessage_signal
            class=textarea_class
        >{value.get_untracked()}</textarea>
    }
}

// ─── FormSelect ────────────────────────────────────────────────────────────

/// Dropdown select component.
#[component]
pub fn FormSelect(
    /// Current selected value signal.
    #[prop(into)]
    value: Signal<String>,
    /// Options list.
    options: Vec<FieldOption>,
    /// Callback on value change.
    #[prop(optional, into)]
    on_change: Option<Callback<String>>,
    /// Callback on blur.
    #[prop(optional, into)]
    on_blur: Option<Callback<()>>,
    /// Field name. Defaults to the enclosing `FormField` name if omitted.
    #[prop(optional, into)]
    name: Option<String>,
    /// Select ID. Defaults to enclosing `FormField` ID if omitted.
    #[prop(optional, into)]
    id: Option<String>,
    /// Optional placeholder / empty label (e.g. "Select an option...").
    #[prop(optional, into)]
    placeholder: Option<String>,
    /// Disabled state.
    #[prop(optional, into)]
    disabled: Option<Signal<bool>>,
    /// Required attribute.
    #[prop(optional)]
    required: bool,
    /// Explicit ARIA describedby override.
    #[prop(optional, into)]
    aria_describedby: Option<String>,
    /// Extra CSS classes.
    #[prop(optional, into)]
    class: String,
) -> impl IntoView {
    let field = use_context::<FieldContext>();

    let name_attr = name.or_else(|| field.as_ref().map(|f| f.name.clone()));
    let select_id = id.or_else(|| {
        field
            .as_ref()
            .map(|f| f.id.clone())
            .or_else(|| name_attr.clone())
    });

    let is_disabled = control_disabled(disabled, field.clone());

    let field_for_invalid = field.clone();
    let is_invalid = Signal::derive(move || {
        field_for_invalid
            .as_ref()
            .map(|f| f.is_invalid())
            .unwrap_or(false)
    });

    let id_for_desc = field
        .as_ref()
        .map(|f| f.id.clone())
        .or_else(|| select_id.clone());
    let aria_describedby_signal = move || {
        if let Some(ref explicit) = aria_describedby {
            return Some(explicit.clone());
        }
        id_for_desc.as_ref().map(|n| {
            if is_invalid.get() {
                format!("{n}-message")
            } else {
                format!("{n}-description")
            }
        })
    };

    let select_class = move || {
        let base = "min-w-0 w-full min-h-11 sm:min-h-9 rounded-xl border bg-background px-3 py-2 text-base sm:text-xs text-foreground outline-none transition disabled:cursor-not-allowed disabled:opacity-50";
        let state_border = if is_invalid.get() {
            "border-destructive text-destructive focus:border-destructive"
        } else {
            "border-border focus:border-primary focus:ring-1 focus:ring-primary/20"
        };
        if class.is_empty() {
            format!("{base} {state_border}")
        } else {
            format!("{base} {state_border} {class}")
        }
    };

    let field_for_dirty = field;
    let on_change_handler = move |ev: Event| {
        let val = event_target_value(&ev);
        if let Some(ref f) = field_for_dirty {
            f.mark_dirty();
        }
        if let Some(cb) = on_change {
            cb.run(val);
        }
    };

    let on_blur_handler = move |_| {
        if let Some(cb) = on_blur {
            cb.run(());
        }
    };

    let is_placeholder_selected = {
        let val = value;
        Signal::derive(move || val.get().is_empty())
    };

    view! {
        <select
            id=select_id
            name=name_attr
            prop:value=move || value.get()
            on:change=on_change_handler
            on:blur=on_blur_handler
            disabled=move || is_disabled.get()
            required=required
            aria-invalid=move || if is_invalid.get() { "true" } else { "false" }
            aria-describedby=aria_describedby_signal
            class=select_class
        >
            {placeholder.map(|ph| view! {
                <option value="" selected=move || is_placeholder_selected.get()>{ph}</option>
            })}
            {options.into_iter().map(|opt| {
                let opt_val = opt.value.clone();
                let is_selected = {
                    let opt_v = opt_val.clone();
                    let val = value;
                    Signal::derive(move || val.get() == opt_v)
                };
                view! {
                    <option
                        value=opt_val
                        selected=move || is_selected.get()
                        disabled=opt.disabled
                    >
                        {opt.label}
                    </option>
                }
            }).collect_view()}
        </select>
    }
}

// ─── FormCheckbox ──────────────────────────────────────────────────────────

/// Styled boolean checkbox.
#[component]
pub fn FormCheckbox(
    /// Checked signal.
    #[prop(into)]
    checked: Signal<bool>,
    /// Submitted HTML value when checked. Defaults to the native "on" value.
    #[prop(optional, into)]
    value: Option<String>,
    /// Callback on toggle.
    #[prop(optional, into)]
    on_change: Option<Callback<bool>>,
    /// Callback on blur.
    #[prop(optional, into)]
    on_blur: Option<Callback<()>>,
    /// Field name. Defaults to the enclosing `FormField` name if omitted.
    #[prop(optional, into)]
    name: Option<String>,
    /// Input ID. Defaults to enclosing `FormField` ID if omitted.
    #[prop(optional, into)]
    id: Option<String>,
    /// Label text rendered next to checkbox.
    #[prop(optional, into)]
    label: Option<String>,
    /// Subdued description text below the label.
    #[prop(optional, into)]
    description: Option<String>,
    /// Disabled state.
    #[prop(optional, into)]
    disabled: Option<Signal<bool>>,
    /// Required attribute.
    #[prop(optional)]
    required: bool,
    /// Extra CSS classes.
    #[prop(optional, into)]
    class: String,
) -> impl IntoView {
    let field = use_context::<FieldContext>();

    let name_attr = name.or_else(|| field.as_ref().map(|f| f.name.clone()));
    let input_id = id.or_else(|| {
        field
            .as_ref()
            .map(|f| f.id.clone())
            .or_else(|| name_attr.clone())
    });

    let is_disabled = control_disabled(disabled, field.clone());

    let field_for_invalid = field.clone();
    let is_invalid = Signal::derive(move || {
        field_for_invalid
            .as_ref()
            .map(|f| f.is_invalid())
            .unwrap_or(false)
    });

    // Descriptions and errors belong to the enclosing field, even when individual
    // controls (such as multi-select options) have distinct input IDs.
    let id_for_desc = field
        .as_ref()
        .map(|f| f.id.clone())
        .or_else(|| input_id.clone());
    let aria_describedby_signal = move || {
        id_for_desc.as_ref().map(|n| {
            if is_invalid.get() {
                format!("{n}-message")
            } else {
                format!("{n}-description")
            }
        })
    };

    let field_for_dirty = field;
    let on_change_handler = move |ev: Event| {
        let is_chk = event_target_checked(&ev);
        if let Some(ref f) = field_for_dirty {
            f.mark_dirty();
        }
        if let Some(cb) = on_change {
            cb.run(is_chk);
        }
    };

    let on_blur_handler = move |_| {
        if let Some(cb) = on_blur {
            cb.run(());
        }
    };

    let checkbox_class = move || {
        let base = "w-5 h-5 shrink-0 rounded text-primary focus:ring-primary/20 accent-primary cursor-pointer disabled:cursor-not-allowed disabled:opacity-50 transition";
        let state_border = if is_invalid.get() {
            "border-destructive ring-1 ring-destructive/30"
        } else {
            "border-border"
        };
        format!("{base} {state_border}")
    };

    view! {
        <label class=format!("inline-flex min-h-11 min-w-0 items-center gap-2.5 cursor-pointer select-none text-sm text-foreground {class}")>
            <input
                id=input_id
                type="checkbox"
                name=name_attr
                value=value
                checked=move || checked.get()
                prop:checked=move || checked.get()
                on:change=on_change_handler
                on:blur=on_blur_handler
                disabled=move || is_disabled.get()
                required=required
                aria-invalid=move || if is_invalid.get() { "true" } else { "false" }
                aria-describedby=aria_describedby_signal
                class=checkbox_class
            />
            <div class="min-w-0 flex flex-col [overflow-wrap:anywhere]">
                {label.map(|lbl| view! { <span class="font-medium leading-snug">{lbl}</span> })}
                {description.map(|desc| view! { <span class="text-muted-foreground text-[11px] mt-0.5">{desc}</span> })}
            </div>
        </label>
    }
}

// ─── FormSwitch ────────────────────────────────────────────────────────────

/// Modern iOS-style toggle switch.
#[component]
pub fn FormSwitch(
    /// Checked signal.
    #[prop(into)]
    checked: Signal<bool>,
    /// Submitted HTML value when checked. Defaults to the native "on" value.
    #[prop(optional, into)]
    value: Option<String>,
    /// Callback on toggle.
    #[prop(optional, into)]
    on_change: Option<Callback<bool>>,
    /// Field name. Defaults to the enclosing `FormField` name if omitted.
    #[prop(optional, into)]
    name: Option<String>,
    /// Switch input ID. Defaults to enclosing `FormField` ID if omitted.
    #[prop(optional, into)]
    id: Option<String>,
    /// Label text rendered next to the switch.
    #[prop(optional, into)]
    label: Option<String>,
    /// Subdued description text below the label.
    #[prop(optional, into)]
    description: Option<String>,
    /// Disabled state.
    #[prop(optional, into)]
    disabled: Option<Signal<bool>>,
    /// Required attribute.
    #[prop(optional)]
    required: bool,
    /// Extra CSS classes.
    #[prop(optional, into)]
    class: String,
) -> impl IntoView {
    let field = use_context::<FieldContext>();

    let name_attr = name.or_else(|| field.as_ref().map(|f| f.name.clone()));
    let switch_id = id.or_else(|| {
        field
            .as_ref()
            .map(|f| f.id.clone())
            .or_else(|| name_attr.clone())
    });

    let is_disabled = control_disabled(disabled, field.clone());

    let field_for_invalid = field.clone();
    let is_invalid = Signal::derive(move || {
        field_for_invalid
            .as_ref()
            .map(|f| f.is_invalid())
            .unwrap_or(false)
    });

    let id_for_desc = field
        .as_ref()
        .map(|f| f.id.clone())
        .or_else(|| switch_id.clone());
    let aria_describedby_signal = move || {
        id_for_desc.as_ref().map(|n| {
            if is_invalid.get() {
                format!("{n}-message")
            } else {
                format!("{n}-description")
            }
        })
    };

    let on_toggle = move |ev: Event| {
        if !is_disabled.get() {
            if let Some(ref f) = field {
                f.mark_dirty();
            }
            if let Some(cb) = on_change {
                cb.run(event_target_checked(&ev));
            }
        }
    };

    view! {
        <label class=format!("inline-flex min-h-11 min-w-0 items-center gap-2.5 cursor-pointer select-none {class}")>
            <input
                id=switch_id
                type="checkbox"
                role="switch"
                name=name_attr
                value=value
                checked=move || checked.get()
                prop:checked=move || checked.get()
                required=required
                disabled=move || is_disabled.get()
                aria-invalid=move || if is_invalid.get() { "true" } else { "false" }
                aria-describedby=aria_describedby_signal
                on:change=on_toggle
                class="peer sr-only"
            />
            <span aria-hidden="true"
                class="relative inline-flex h-6 w-11 shrink-0 items-center rounded-full bg-muted border-2 border-transparent transition-colors peer-checked:bg-primary peer-focus-visible:ring-2 peer-focus-visible:ring-primary peer-disabled:opacity-50 peer-disabled:cursor-not-allowed after:content-[''] after:h-4 after:w-4 after:rounded-full after:bg-background after:shadow-sm after:transition-transform peer-checked:after:translate-x-5"
                class:ring-1=move || is_invalid.get()
                class:ring-destructive=move || is_invalid.get()
            />
            <span class="min-w-0 flex flex-col [overflow-wrap:anywhere]">
                {label.map(|lbl| view! { <span class="text-xs font-medium text-foreground leading-none">{lbl}</span> })}
                {description.map(|desc| view! { <span class="text-muted-foreground text-[11px] mt-0.5">{desc}</span> })}
            </span>
        </label>
    }
}

// ─── FormRadioGroup ────────────────────────────────────────────────────────

/// Radio group for choosing one option out of multiple choices.
#[component]
pub fn FormRadioGroup(
    /// Current selected value signal.
    #[prop(into)]
    value: Signal<String>,
    /// Radio options.
    options: Vec<FieldOption>,
    /// Callback on change.
    #[prop(optional, into)]
    on_change: Option<Callback<String>>,
    /// Radio group name. Defaults to the enclosing `FormField` name if omitted.
    #[prop(optional, into)]
    name: Option<String>,
    /// Group HTML ID prefix. Defaults to the enclosing field ID.
    #[prop(optional, into)]
    id: Option<String>,
    /// Accessible group name (otherwise uses the enclosing FormLabel or group name).
    #[prop(optional, into)]
    aria_label: Option<String>,
    /// Layout orientation: horizontal or vertical. Defaults to vertical.
    #[prop(optional)]
    horizontal: bool,
    /// Disabled state.
    #[prop(optional, into)]
    disabled: Option<Signal<bool>>,
    /// Required attribute.
    #[prop(optional)]
    required: bool,
    /// Extra CSS classes.
    #[prop(optional, into)]
    class: String,
) -> impl IntoView {
    let field = use_context::<FieldContext>();

    let group_name = name
        .or_else(|| field.as_ref().map(|f| f.name.clone()))
        .unwrap_or_else(|| "radio_group".to_string());

    let is_disabled = control_disabled(disabled, field.clone());

    let field_for_invalid = field.clone();
    let is_invalid = Signal::derive(move || {
        field_for_invalid
            .as_ref()
            .map(|f| f.is_invalid())
            .unwrap_or(false)
    });

    let field_id = field.as_ref().map(|f| f.id.clone());
    let group_id = id
        .or_else(|| field_id.clone())
        .unwrap_or_else(|| group_name.clone());
    let group_labelledby = if aria_label.is_none() {
        field_id.as_ref().map(|id| format!("{id}-label"))
    } else {
        None
    };
    let aria_label = aria_label.or_else(|| field_id.is_none().then(|| group_name.clone()));
    let group_name_for_desc = field_id.unwrap_or_else(|| group_id.clone());
    let aria_describedby_signal = move || {
        if is_invalid.get() {
            Some(format!("{group_name_for_desc}-message"))
        } else {
            Some(format!("{group_name_for_desc}-description"))
        }
    };

    let layout_class = if horizontal {
        "flex flex-wrap items-center gap-4"
    } else {
        "flex flex-col gap-2"
    };

    let field_for_dirty = field;

    view! {
        <div
            role="radiogroup"
            aria-label=aria_label
            aria-labelledby=group_labelledby
            aria-required=if required { "true" } else { "false" }
            aria-invalid=move || if is_invalid.get() { "true" } else { "false" }
            aria-describedby=aria_describedby_signal
            class=format!("{layout_class} {class}")
        >
            {options.into_iter().enumerate().map(|(index, opt)| {
                let opt_val = opt.value.clone();
                let opt_val_for_click = opt.value.clone();
                let opt_id = if index == 0 { group_id.clone() } else { format!("{group_id}-option-{index}") };
                let is_checked = {
                    let opt_v = opt_val.clone();
                    let val = value;
                    Signal::derive(move || val.get() == opt_v)
                };
                let opt_disabled = opt.disabled;

                let field_dirty = field_for_dirty.clone();
                let on_click = move |_| {
                    if !opt_disabled && !is_disabled.get() {
                        if let Some(ref f) = field_dirty {
                            f.mark_dirty();
                        }
                        if let Some(cb) = on_change {
                            cb.run(opt_val_for_click.clone());
                        }
                    }
                };

                let opt_input_id = opt_id.clone();
                view! {
                    <label
                        for=opt_id
                        class="inline-flex min-h-11 min-w-0 items-center gap-2 cursor-pointer select-none text-sm [overflow-wrap:anywhere] text-foreground"
                    >
                        <input
                            id=opt_input_id
                            type="radio"
                            name=group_name.clone()
                            value=opt_val
                            checked=move || is_checked.get()
                            prop:checked=move || is_checked.get()
                            on:change=on_click
                            aria-invalid=move || if is_invalid.get() { "true" } else { "false" }
                            required=required
                            disabled=move || is_disabled.get() || opt_disabled
                            class="w-5 h-5 shrink-0 border-border text-primary focus:ring-primary/20 accent-primary cursor-pointer disabled:cursor-not-allowed disabled:opacity-50"
                        />
                        <span>{opt.label}</span>
                    </label>
                }
            }).collect_view()}
        </div>
    }
}

// ─── FormColorInput ────────────────────────────────────────────────────────

/// Color picker input with swatch preview.
#[component]
pub fn FormColorInput(
    /// Hex color value signal (e.g. "#3b82f6").
    #[prop(into)]
    value: Signal<String>,
    /// Callback on value change.
    #[prop(optional, into)]
    on_change: Option<Callback<String>>,
    /// Field name. Defaults to the enclosing `FormField` name if omitted.
    #[prop(optional, into)]
    name: Option<String>,
    /// Input ID. Defaults to enclosing `FormField` ID if omitted.
    #[prop(optional, into)]
    id: Option<String>,
    /// Label text rendered next to the swatch.
    #[prop(optional, into)]
    label: Option<String>,
    /// Disabled state.
    #[prop(optional, into)]
    disabled: Option<Signal<bool>>,
    /// Extra CSS classes.
    #[prop(optional, into)]
    class: String,
) -> impl IntoView {
    let field = use_context::<FieldContext>();

    let name_attr = name.or_else(|| field.as_ref().map(|f| f.name.clone()));
    let input_id = id.or_else(|| {
        field
            .as_ref()
            .map(|f| f.id.clone())
            .or_else(|| name_attr.clone())
    });

    let is_disabled = control_disabled(disabled, field.clone());

    let field_for_dirty = field;
    let on_change_handler = move |ev: Event| {
        let val = event_target_value(&ev);
        if let Some(ref f) = field_for_dirty {
            f.mark_dirty();
        }
        if let Some(cb) = on_change {
            cb.run(val);
        }
    };

    view! {
        <div class=format!("inline-flex items-center gap-3 {class}")>
            <div class="relative w-8 h-8 rounded-lg overflow-hidden border border-border shadow-sm cursor-pointer">
                <input
                    id=input_id
                    type="color"
                    name=name_attr
                    value=value.get_untracked()
                    prop:value=move || value.get()
                    on:change=on_change_handler
                    disabled=move || is_disabled.get()
                    class="absolute -top-2 -left-2 w-12 h-12 cursor-pointer border-0 p-0"
                />
            </div>
            {label.map(|lbl| view! { <span class="text-xs font-medium text-foreground">{lbl}</span> })}
            <span class="text-xs font-mono text-muted-foreground uppercase">{move || value.get()}</span>
        </div>
    }
}

// ─── FormRangeInput ────────────────────────────────────────────────────────

/// Range slider input with minimum/maximum labels and live value preview.
#[component]
pub fn FormRangeInput(
    /// Numeric string value signal.
    #[prop(into)]
    value: Signal<String>,
    /// Callback on input.
    #[prop(optional, into)]
    on_input: Option<Callback<String>>,
    /// Callback on change.
    #[prop(optional, into)]
    on_change: Option<Callback<String>>,
    /// Minimum value. Defaults to 0.0.
    #[prop(default = 0.0)]
    min: f64,
    /// Maximum value. Defaults to 100.0.
    #[prop(default = 100.0)]
    max: f64,
    /// Step interval. Defaults to 1.0.
    #[prop(default = 1.0)]
    step: f64,
    /// Whether to display a badge with the current numerical value. Defaults to true.
    #[prop(default = true)]
    show_value: bool,
    /// Field name. Defaults to the enclosing `FormField` name if omitted.
    #[prop(optional, into)]
    name: Option<String>,
    /// Input ID. Defaults to enclosing `FormField` ID if omitted.
    #[prop(optional, into)]
    id: Option<String>,
    /// Disabled state.
    #[prop(optional, into)]
    disabled: Option<Signal<bool>>,
    /// Extra CSS classes.
    #[prop(optional, into)]
    class: String,
) -> impl IntoView {
    let field = use_context::<FieldContext>();

    let name_attr = name.or_else(|| field.as_ref().map(|f| f.name.clone()));
    let input_id = id.or_else(|| {
        field
            .as_ref()
            .map(|f| f.id.clone())
            .or_else(|| name_attr.clone())
    });

    let is_disabled = control_disabled(disabled, field.clone());

    let field_for_dirty = field;
    let on_input_handler = move |ev| {
        let val = event_target_value(&ev);
        if let Some(ref f) = field_for_dirty {
            f.mark_dirty();
        }
        if let Some(cb) = on_input {
            cb.run(val);
        }
    };

    let on_change_handler = move |ev: Event| {
        if let Some(cb) = on_change {
            cb.run(event_target_value(&ev));
        }
    };

    view! {
        <div class=format!("flex flex-col gap-1.5 w-full {class}")>
            <div class="flex items-center gap-3">
                <input
                    id=input_id
                    type="range"
                    name=name_attr
                    min=min.to_string()
                    max=max.to_string()
                    step=step.to_string()
                    value=value.get_untracked()
                    prop:value=move || value.get()
                    on:input=on_input_handler
                    on:change=on_change_handler
                    disabled=move || is_disabled.get()
                    class="min-w-0 w-full h-6 bg-muted rounded-lg appearance-none cursor-pointer accent-primary disabled:cursor-not-allowed disabled:opacity-50"
                />
                {show_value.then(|| view! {
                    <span class="min-w-[2.5rem] text-right font-mono text-xs font-semibold text-foreground">
                        {move || value.get()}
                    </span>
                })}
            </div>
            <div class="flex justify-between text-[10px] text-muted-foreground px-0.5">
                <span>{min.to_string()}</span>
                <span>{max.to_string()}</span>
            </div>
        </div>
    }
}

// ─── FormOtpInput ──────────────────────────────────────────────────────────

/// One-Time Password / 2FA verification code input component.
#[component]
pub fn FormOtpInput(
    /// Full OTP string value signal (e.g. 6 digits).
    #[prop(into)]
    value: Signal<String>,
    /// Number of digits in the OTP code. Defaults to 6.
    #[prop(default = 6)]
    length: usize,
    /// Callback on value change.
    #[prop(optional, into)]
    on_change: Option<Callback<String>>,
    /// Callback fired when all digits have been entered.
    #[prop(optional, into)]
    on_complete: Option<Callback<String>>,
    /// Field name. Defaults to the enclosing `FormField` name if omitted.
    #[prop(optional, into)]
    name: Option<String>,
    /// Input ID prefix. Defaults to enclosing `FormField` ID if omitted.
    #[prop(optional, into)]
    id: Option<String>,
    /// Disabled state.
    #[prop(optional, into)]
    disabled: Option<Signal<bool>>,
    /// Extra CSS classes.
    #[prop(optional, into)]
    class: String,
) -> impl IntoView {
    let field = use_context::<FieldContext>();

    let name_attr = name
        .or_else(|| field.as_ref().map(|f| f.name.clone()))
        .unwrap_or_else(|| "otp".to_string());
    let base_id = id
        .or_else(|| field.as_ref().map(|f| f.id.clone()))
        .unwrap_or_else(|| name_attr.clone());

    let is_disabled = control_disabled(disabled, field.clone());

    let field_for_invalid = field.clone();
    let is_invalid = Signal::derive(move || {
        field_for_invalid
            .as_ref()
            .map(|f| f.is_invalid())
            .unwrap_or(false)
    });

    let desc_id = field.as_ref().map(|f| f.id.clone());
    let field_for_dirty = field;
    let on_digit_input = std::rc::Rc::new(move |idx: usize, ev: Event| {
        if is_disabled.get_untracked() {
            return;
        }
        let current_val = value.get_untracked();
        let new_val = rustok_ui_forms::form_sanitizer::update_otp_digit(
            &current_val,
            idx,
            &event_target_value(&ev),
            length,
        );
        if new_val == current_val {
            return;
        }

        if let Some(ref f) = field_for_dirty {
            f.mark_dirty();
        }
        if let Some(cb) = on_change {
            cb.run(new_val.clone());
        }
        if rustok_ui_forms::form_sanitizer::is_complete_otp(&new_val, length)
            && let Some(cb) = on_complete
        {
            cb.run(new_val);
        }
    });

    view! {
        <div class=format!("flex min-w-0 w-full flex-wrap items-center gap-1 sm:gap-2 {class}")>
            {(0..length).map(|idx| {
                let cell_id = if idx == 0 { base_id.clone() } else { format!("{base_id}-{idx}") };
                let error_id = desc_id.clone();
                let is_inv = is_invalid;
                let val_sig = value;
                let digit_val = move || {
                    let s = val_sig.get();
                    s.chars().nth(idx).filter(|c| !c.is_whitespace()).map(|c| c.to_string()).unwrap_or_default()
                };

                let cell_class = move || {
                    let base = "w-9 sm:w-10 h-12 min-w-0 text-center text-base font-mono font-bold rounded-xl border bg-background text-foreground outline-none transition disabled:cursor-not-allowed disabled:opacity-50";
                    let state_border = if is_inv.get() {
                        "border-destructive text-destructive focus:border-destructive focus:ring-1 focus:ring-destructive/30"
                    } else {
                        "border-border focus:border-primary focus:ring-1 focus:ring-primary/20"
                    };
                    format!("{base} {state_border}")
                };

                let on_input_fn = on_digit_input.clone();
                view! {
                    <input
                        id=cell_id
                        type="text"
                        inputmode="numeric"
                        pattern="[0-9]*"
                        maxlength="1"
                        aria-label=format!("Digit {} of {}", idx + 1, length)
                        aria-invalid=move || if is_inv.get() { "true" } else { "false" }
                        aria-describedby=move || error_id.as_ref().filter(|_| is_inv.get()).map(|id| format!("{id}-message"))
                        name=format!("{name_attr}[{idx}]")
                        prop:value=digit_val
                        on:input=move |ev| on_input_fn(idx, ev)
                        disabled=move || is_disabled.get()
                        class=cell_class
                    />
                }
            }).collect_view()}
        </div>
    }
}

// ─── FormFileInput ─────────────────────────────────────────────────────────

/// Safe file input component.
///
/// Unlike standard inputs, `FormFileInput` does not bind `prop:value` which would
/// throw an `InvalidStateError` in browsers for security reasons.
#[component]
pub fn FormFileInput(
    /// Callback executed when files are selected.
    #[prop(optional, into)]
    on_change: Option<Callback<Event>>,
    /// Callback on blur.
    #[prop(optional, into)]
    on_blur: Option<Callback<()>>,
    /// Accepted file types/extensions (e.g. `image/*`, `.pdf,.docx`).
    #[prop(optional, into)]
    accept: Option<String>,
    /// Whether multiple files can be selected.
    #[prop(optional)]
    multiple: bool,
    /// Field name. Defaults to the enclosing `FormField` name if omitted.
    #[prop(optional, into)]
    name: Option<String>,
    /// Input ID. Defaults to enclosing `FormField` ID if omitted.
    #[prop(optional, into)]
    id: Option<String>,
    /// Disabled state.
    #[prop(optional, into)]
    disabled: Option<Signal<bool>>,
    /// Required attribute.
    #[prop(optional)]
    required: bool,
    /// Extra CSS classes.
    #[prop(optional, into)]
    class: String,
) -> impl IntoView {
    let field = use_context::<FieldContext>();

    let name_attr = name.or_else(|| field.as_ref().map(|f| f.name.clone()));
    let input_id = id.or_else(|| {
        field
            .as_ref()
            .map(|f| f.id.clone())
            .or_else(|| name_attr.clone())
    });

    let is_disabled = control_disabled(disabled, field.clone());

    let field_for_invalid = field.clone();
    let is_invalid = Signal::derive(move || {
        field_for_invalid
            .as_ref()
            .map(|f| f.is_invalid())
            .unwrap_or(false)
    });

    let id_for_desc = field
        .as_ref()
        .map(|f| f.id.clone())
        .or_else(|| input_id.clone());
    let aria_describedby = move || {
        id_for_desc.as_ref().map(|n| {
            if is_invalid.get() {
                format!("{n}-message")
            } else {
                format!("{n}-description")
            }
        })
    };

    let file_class = move || {
        let base = "min-w-0 w-full min-h-11 sm:min-h-9 text-base sm:text-xs text-foreground file:mr-3 file:py-1.5 file:px-3 file:rounded-lg file:border-0 file:text-xs file:font-medium file:bg-primary/10 file:text-primary hover:file:bg-primary/20 file:cursor-pointer cursor-pointer border rounded-xl px-3 py-1.5 transition disabled:cursor-not-allowed disabled:opacity-50";
        let state_border = if is_invalid.get() {
            "border-destructive text-destructive"
        } else {
            "border-border"
        };
        if class.is_empty() {
            format!("{base} {state_border}")
        } else {
            format!("{base} {state_border} {class}")
        }
    };

    let field_for_dirty = field;
    let on_change_handler = move |ev: Event| {
        if let Some(ref f) = field_for_dirty {
            f.mark_dirty();
        }
        if let Some(cb) = on_change {
            cb.run(ev);
        }
    };

    let on_blur_handler = move |_| {
        if let Some(cb) = on_blur {
            cb.run(());
        }
    };

    view! {
        <input
            id=input_id
            type="file"
            name=name_attr
            accept=accept
            multiple=multiple
            required=required
            disabled=move || is_disabled.get()
            on:change=on_change_handler
            on:blur=on_blur_handler
            aria-invalid=move || if is_invalid.get() { "true" } else { "false" }
            aria-describedby=aria_describedby
            class=file_class
        />
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::context::FormContext;
    use rustok_ui_forms::FormState;

    #[test]
    fn test_form_input_renders_attributes_and_aria() {
        let state = FormState::idle();
        let state_signal = Signal::derive(move || state.clone());
        let form_ctx = FormContext::new(state_signal);

        let val = Signal::derive(|| "Initial".to_string());
        let html = view! {
            <div>
                {provide_context(form_ctx)}
                <FormInput
                    value=val
                    name="username"
                    placeholder="Enter username"
                    class="custom-input"
                    required=true
                />
            </div>
        }
        .to_html();

        assert!(html.contains("id=\"username\""));
        assert!(html.contains("name=\"username\""));
        assert!(html.contains("placeholder=\"Enter username\""));
        assert!(html.contains("value=\"Initial\""));
        assert!(html.contains("aria-invalid=\"false\""));
        assert!(html.contains("aria-describedby=\"username-description\""));
        assert!(html.contains("required"));
        assert!(html.contains("custom-input"));
    }

    #[test]
    fn sensitive_text_value_is_not_serialized_into_document_markup() {
        let owner = Owner::new();
        let html = owner.with(|| {
            view! {
                <FormInput name="token" value=Signal::derive(|| "private-token-value".to_string())
                    omit_initial_value=true />
            }
            .to_html()
        });
        assert!(html.contains("name=\"token\""));
        assert!(!html.contains("private-token-value"));
    }

    #[test]
    fn general_password_input_does_not_serialize_value() {
        let owner = Owner::new();
        let html = owner.with(|| {
            view! {
                <div>
                    <FormInput input_type="password" name="password"
                        value=Signal::derive(|| "must-not-appear".to_string()) />
                    <FormInput input_type="PASSWORD" name="uppercase_password"
                        value=Signal::derive(|| "must-not-appear".to_string()) />
                </div>
            }
            .to_html()
        });
        assert!(!html.contains("must-not-appear"));
    }

    #[test]
    fn document_controls_preserve_initial_values_in_html() {
        use crate::{DocumentForm, DocumentFormMethod};

        let owner = Owner::new();
        let html = owner.with(|| {
            view! {
            <DocumentForm method=DocumentFormMethod::Post action="/owner/submit">
                <FormHiddenInput name="csrf" value=Signal::derive(|| "form-token".to_string()) />
                <FormTextarea name="notes" value=Signal::derive(|| "restored notes".to_string()) />
                <FormColorInput name="color" value=Signal::derive(|| "#123456".to_string()) />
                <FormRangeInput name="range" value=Signal::derive(|| "25".to_string()) />
            </DocumentForm>
        }.to_html()
        });

        for (name, value) in [
            ("csrf", "form-token"),
            ("color", "#123456"),
            ("range", "25"),
        ] {
            let input = html
                .split('<')
                .find(|tag| tag.starts_with("input ") && tag.contains(&format!("name=\"{name}\"")))
                .expect("input must be rendered");
            assert!(input.contains(&format!("value=\"{value}\"")), "{input}");
        }
        let textarea = html
            .split("</textarea>")
            .next()
            .expect("textarea must render");
        assert!(textarea.contains("restored notes"));
    }

    #[test]
    fn explicit_enabled_state_cannot_override_pending_form_submission() {
        use crate::{Form, FormField};

        let owner = Owner::new();
        let html = owner.with(|| {
            let state = RwSignal::new(FormState::submitting());
            view! {
                <Form state=state on_submit=Callback::new(|()| ())>
                    <FormField name="scoped">
                        <FormInput value=Signal::derive(String::new) disabled=Signal::derive(|| false) />
                    </FormField>
                    <FormInput name="direct" value=Signal::derive(String::new) disabled=Signal::derive(|| false) />
                </Form>
            }.to_html()
        });

        for name in ["scoped", "direct"] {
            let input = html
                .split('<')
                .find(|tag| tag.starts_with("input ") && tag.contains(&format!("name=\"{name}\"")))
                .expect("input must be rendered");
            assert!(input.contains(" disabled"), "{input}");
        }
    }

    #[test]
    fn test_form_password_input_renders() {
        let state = FormState::idle();
        let state_signal = Signal::derive(move || state.clone());
        let form_ctx = FormContext::new(state_signal);

        let val = Signal::derive(|| "secret".to_string());
        let html = view! {
            <div>
                {provide_context(form_ctx)}
                <FormPasswordInput
                    value=val
                    name="password"
                    placeholder="Enter password"
                />
            </div>
        }
        .to_html();

        assert!(html.contains("type=\"password\""));
        assert!(html.contains("id=\"password\""));
        assert!(html.contains("aria-label=\"Show password\""));
        assert!(!html.contains("tabindex=\"-1\""));
        assert!(!html.contains("secret"));
    }

    #[test]
    fn test_form_number_and_search_inputs() {
        let state = FormState::idle();
        let state_signal = Signal::derive(move || state.clone());
        let form_ctx = FormContext::new(state_signal);

        let num_val = Signal::derive(|| "42".to_string());
        let q_val = Signal::derive(|| "query".to_string());

        let html = view! {
            <div>
                {provide_context(form_ctx)}
                <FormNumberInput
                    value=num_val
                    name="quantity"
                    min=Some(1.0)
                    max=Some(100.0)
                    step=Some(1.0)
                />
                <FormSearchInput
                    value=q_val
                    name="q"
                />
            </div>
        }
        .to_html();

        assert!(html.contains("type=\"number\""));
        assert!(html.contains("min=\"1\""));
        assert!(html.contains("max=\"100\""));
        assert!(html.contains("type=\"search\""));
        assert!(html.contains("name=\"q\""));
    }

    #[test]
    fn test_form_select_renders_selected_option_in_ssr() {
        let state = FormState::idle();
        let state_signal = Signal::derive(move || state.clone());
        let form_ctx = FormContext::new(state_signal);

        let val = Signal::derive(|| "ru".to_string());
        let opts = vec![
            FieldOption::new("en", "English"),
            FieldOption::new("ru", "Русский"),
        ];

        let html = view! {
            <div>
                {provide_context(form_ctx)}
                <FormSelect
                    value=val
                    name="locale"
                    options=opts
                    placeholder="Choose language"
                />
            </div>
        }
        .to_html();

        assert!(html.contains("id=\"locale\""));
        assert!(html.contains("name=\"locale\""));
        assert!(html.contains("value=\"ru\""));
        assert!(html.contains("value=\"ru\" selected"));
        assert!(html.contains("Русский"));
    }

    #[test]
    fn test_form_checkbox_and_switch_render_checked() {
        let state = FormState::idle();
        let state_signal = Signal::derive(move || state.clone());
        let form_ctx = FormContext::new(state_signal);

        let checked = Signal::derive(|| true);
        let html = view! {
            <div>
                {provide_context(form_ctx)}
                <FormCheckbox
                    checked=checked
                    name="agree"
                    label="I agree to terms"
                />
                <FormSwitch
                    checked=checked
                    name="notifications"
                    label="Enable notifications"
                />
            </div>
        }
        .to_html();

        assert!(html.contains("type=\"checkbox\""));
        assert!(html.contains("name=\"agree\""));
        assert!(html.contains("checked"));
        assert!(html.contains("I agree to terms"));

        assert!(html.contains("role=\"switch\""));
        assert!(html.contains("name=\"notifications\""));
        assert!(!html.contains("type=\"button\""));
        assert!(html.contains("Enable notifications"));
    }

    #[test]
    fn native_document_boolean_controls_submit_explicit_values() {
        use crate::{DocumentForm, DocumentFormMethod};
        let owner = Owner::new();
        let html = owner.with(|| view! {
            <DocumentForm method=DocumentFormMethod::Get action="/search">
                <FormCheckbox name="tags" value="rust" checked=Signal::derive(|| true) label="Rust" />
                <FormSwitch name="enabled" value="true" checked=Signal::derive(|| true) required=true label="Enabled" />
            </DocumentForm>
        }.to_html());
        assert!(html.contains("value=\"rust\""));
        assert!(html.contains("value=\"true\""));
        assert!(html.contains("role=\"switch\""));
        assert!(html.contains("required"));
        assert_eq!(html.matches("type=\"checkbox\"").count(), 2);
    }

    #[test]
    fn test_form_radio_group_renders_active_item() {
        let state = FormState::idle();
        let state_signal = Signal::derive(move || state.clone());
        let form_ctx = FormContext::new(state_signal);

        let val = Signal::derive(|| "dark".to_string());
        let opts = vec![
            FieldOption::new("light", "Light"),
            FieldOption::new("dark", "Dark"),
        ];

        let html = view! {
            <div>
                {provide_context(form_ctx)}
                <FormRadioGroup
                    value=val
                    name="theme"
                    options=opts
                />
            </div>
        }
        .to_html();

        assert!(html.contains("role=\"radiogroup\""));
        assert!(html.contains("name=\"theme\""));
        assert!(html.contains("id=\"theme-option-1\""));
        assert!(html.contains("value=\"dark\" checked"));
        assert!(html.contains("Dark"));
    }

    #[test]
    fn test_form_file_input_renders_safely() {
        let state = FormState::idle();
        let state_signal = Signal::derive(move || state.clone());
        let form_ctx = FormContext::new(state_signal);

        let html = view! {
            <div>
                {provide_context(form_ctx)}
                <FormFileInput
                    name="avatar"
                    accept="image/*"
                    multiple=true
                />
            </div>
        }
        .to_html();

        assert!(html.contains("type=\"file\""));
        assert!(html.contains("name=\"avatar\""));
        assert!(html.contains("accept=\"image/*\""));
        assert!(html.contains("multiple"));
    }

    #[test]
    fn test_form_color_range_and_otp_inputs() {
        let state = FormState::idle();
        let state_signal = Signal::derive(move || state.clone());
        let form_ctx = FormContext::new(state_signal);

        let color = Signal::derive(|| "#ff0000".to_string());
        let range_val = Signal::derive(|| "75".to_string());
        let otp_val = Signal::derive(|| "123456".to_string());

        let html = view! {
            <div>
                {provide_context(form_ctx)}
                <FormColorInput value=color name="theme_color" label="Theme" />
                <FormRangeInput value=range_val name="volume" min=0.0 max=100.0 step=5.0 />
                <FormOtpInput value=otp_val length=6 name="code" />
            </div>
        }
        .to_html();

        assert!(html.contains("type=\"color\""));
        assert!(html.contains("name=\"theme_color\""));
        assert!(html.contains("#ff0000"));

        assert!(html.contains("type=\"range\""));
        assert!(html.contains("min=\"0\""));
        assert!(html.contains("max=\"100\""));

        assert!(html.contains("name=\"code[0]\""));
        assert!(html.contains("name=\"code[5]\""));
        assert!(html.contains("aria-label=\"Digit 1 of 6\""));
        assert!(html.contains("id=\"code\""));
    }
}
