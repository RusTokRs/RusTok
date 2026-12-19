//! Controls rendered in the filter row, one per column.

use dioxus::prelude::*;

use rustok_grid::{FilterOption, FilterValue, GridFilterType};

/// When a free-text / number filter publishes its value.
///
/// Dioxus has no cross-platform timer in its own dependency set, so instead of
/// a debounce this adapter makes the trade-off explicit and lets the caller
/// pick. Discrete controls (select, date, boolean) always publish immediately —
/// there is nothing to debounce there.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FilterCommitMode {
    /// Publish when the user is done: `Enter`, `blur`, or a native `change`
    /// event. `Escape` reverts to the last applied value.
    ///
    /// This is the default because a server-backed grid would otherwise issue
    /// one request per keystroke.
    #[default]
    OnCommit,
    /// Publish on every keystroke. Use it for purely client-side data sets.
    Live,
}

impl FilterCommitMode {
    /// `true` when every keystroke should be published.
    pub fn is_live(self) -> bool {
        matches!(self, FilterCommitMode::Live)
    }
}

/// A control can commit only the draft started against the current owner value.
#[derive(Clone, Debug, PartialEq)]
struct Draft<T> {
    base: T,
    value: T,
}

impl<T: PartialEq + Clone> Draft<T> {
    fn pending(draft: Option<&Self>, current: &T) -> Option<T> {
        draft
            .filter(|draft| &draft.base == current)
            .map(|draft| draft.value.clone())
    }
}

type Bounds = (String, String);

enum BoundInput {
    Minimum(String),
    Maximum(String),
}

impl BoundInput {
    fn apply(self, (min, max): Bounds) -> Bounds {
        match self {
            Self::Minimum(value) => (value, max),
            Self::Maximum(value) => (min, value),
        }
    }
}

fn text_of(value: &Option<FilterValue>) -> String {
    match value {
        Some(FilterValue::Text(s)) => s.clone(),
        _ => String::new(),
    }
}

fn number_bounds(value: &Option<FilterValue>) -> (String, String) {
    match value {
        Some(FilterValue::NumberRange { min, max }) => (
            min.map(|n| n.to_string()).unwrap_or_default(),
            max.map(|n| n.to_string()).unwrap_or_default(),
        ),
        _ => (String::new(), String::new()),
    }
}

fn parse_bound(raw: &str) -> Option<f64> {
    raw.trim().parse::<f64>().ok().filter(|n| n.is_finite())
}

/// One cell of the filter row, rendered according to the column's
/// [`GridFilterType`].
#[component]
pub fn GridFilterCell(
    /// Column this control filters.
    column_id: String,
    /// Column title — used to give every control an accessible name.
    #[props(default)]
    column_title: Option<String>,
    /// Control to render.
    filter_type: GridFilterType,
    /// Currently applied value, owned by the grid.
    #[props(default)]
    current_value: Option<FilterValue>,
    /// When free-text input is published.
    #[props(default)]
    commit_mode: FilterCommitMode,
    /// Emitted with `(column_id, value)` whenever a new value is published.
    on_change: EventHandler<(String, FilterValue)>,
) -> Element {
    let messages = crate::grid_messages();
    // Hooks are called unconditionally, before the match: the rules of hooks
    // do not allow the number of hooks to depend on the filter type.
    let text_draft = use_signal(|| None::<Draft<String>>);
    let range_draft = use_signal(|| None::<Draft<Bounds>>);

    let title = column_title.unwrap_or_default();
    let label = |suffix: &str| {
        if title.trim().is_empty() {
            format!("{}{suffix}", messages.text("grid.filter"))
        } else {
            format!("{}: {title}{suffix}", messages.text("grid.filter"))
        }
    };

    match filter_type {
        GridFilterType::Text { placeholder } => {
            let external = text_of(&current_value);
            let mut draft = text_draft;
            let displayed = Draft::pending(draft.read().as_ref(), &external)
                .unwrap_or_else(|| external.clone());
            let live = commit_mode.is_live();
            let placeholder = placeholder.unwrap_or_else(|| messages.text("grid.search"));
            let aria_label = label("");
            let id_input = column_id.clone();
            let ext_input = external.clone();
            // Enter, change and blur may all fire for a single edit. Consume
            // the pending value once and reject it after an owner reset.
            let mut commit = move || {
                let pending = draft.take();
                if let Some(value) = Draft::pending(pending.as_ref(), &external) {
                    on_change.call((column_id.clone(), FilterValue::Text(value)));
                }
            };
            let mut on_blur = commit.clone();
            let mut on_enter = commit.clone();

            rsx! {
                div { class: "relative w-full",
                    input {
                        r#type: "text",
                        placeholder: "{placeholder}",
                        "aria-label": "{aria_label}",
                        value: "{displayed}",
                        class: "w-full text-xs rounded border border-border/80 bg-background/50 px-2 py-1 placeholder:text-muted-foreground/60 focus:border-primary focus:outline-none focus:ring-1 focus:ring-primary/30",
                        oninput: move |ev| {
                            let value = ev.value();
                            if live {
                                on_change.call((id_input.clone(), FilterValue::Text(value)));
                            } else {
                                draft.set(Some(Draft { base: ext_input.clone(), value }));
                            }
                        },
                        onchange: move |_| commit(),
                        onblur: move |_| on_blur(),
                        onkeydown: move |ev| match ev.key() {
                            Key::Escape => {
                                ev.stop_propagation();
                                draft.set(None);
                            }
                            Key::Enter => {
                                ev.prevent_default();
                                on_enter();
                            }
                            _ => {}
                        },
                    }
                }
            }
        }

        GridFilterType::Select {
            options,
            placeholder,
        } => {
            let selected = match current_value {
                Some(FilterValue::Select(ref s)) => s.clone(),
                _ => String::new(),
            };
            let placeholder = placeholder.unwrap_or_else(|| messages.text("grid.all"));
            let aria_label = label("");
            // The empty value is already rendered as the placeholder; a second
            // one would be a dead entry.
            let options = options
                .into_iter()
                .filter(|opt: &FilterOption| !opt.value.is_empty())
                .collect::<Vec<_>>();

            rsx! {
                select {
                    "aria-label": "{aria_label}",
                    value: "{selected}",
                    class: "w-full text-xs rounded border border-border/80 bg-background/50 px-1.5 py-1 text-foreground focus:border-primary focus:outline-none",
                    onchange: move |ev| {
                        on_change.call((column_id.clone(), FilterValue::Select(ev.value())));
                    },
                    option { value: "", selected: selected.is_empty(), "{placeholder}" }
                    {
                        options
                            .into_iter()
                            .map(|opt| {
                                let is_selected = opt.value == selected;
                                rsx! {
                                    option {
                                        key: "{opt.value}",
                                        value: "{opt.value}",
                                        selected: is_selected,
                                        "{opt.label}"
                                    }
                                }
                            })
                    }
                }
            }
        }

        GridFilterType::NumberRange {
            min_placeholder,
            max_placeholder,
            step,
        } => {
            let external = number_bounds(&current_value);
            let mut draft = range_draft;
            let (shown_min, shown_max) = Draft::pending(draft.read().as_ref(), &external)
                .unwrap_or_else(|| external.clone());

            let live = commit_mode.is_live();
            let step_attr = step
                .filter(|s| s.is_finite() && *s > 0.0)
                .map(|s| s.to_string())
                .unwrap_or_else(|| "any".to_string());
            let min_ph = min_placeholder.unwrap_or_else(|| messages.text("grid.from"));
            let max_ph = max_placeholder.unwrap_or_else(|| messages.text("grid.to"));
            let min_label = label(&format!(" ({})", messages.text("grid.minimum")));
            let max_label = label(&format!(" ({})", messages.text("grid.maximum")));

            let publish = move |(min, max): Bounds| {
                on_change.call((
                    column_id.clone(),
                    FilterValue::NumberRange {
                        min: parse_bound(&min),
                        max: parse_bound(&max),
                    },
                ));
            };
            let ext_input = external.clone();
            let send_live = publish.clone();
            let mut edit = move |input: BoundInput| {
                let current = Draft::pending(draft.peek().as_ref(), &ext_input)
                    .unwrap_or_else(|| ext_input.clone());
                let value = input.apply(current);
                if live {
                    send_live(value);
                } else {
                    draft.set(Some(Draft {
                        base: ext_input.clone(),
                        value,
                    }));
                }
            };
            let mut commit = move || {
                let pending = draft.take();
                if let Some(value) = Draft::pending(pending.as_ref(), &external) {
                    publish(value);
                }
            };
            let mut on_enter = commit.clone();
            let on_key = move |ev: KeyboardEvent| match ev.key() {
                Key::Escape => {
                    ev.stop_propagation();
                    draft.set(None);
                }
                Key::Enter => {
                    ev.prevent_default();
                    on_enter();
                }
                _ => {}
            };
            let mut edit_min = edit.clone();
            let mut commit_min = commit.clone();
            let mut blur_min = commit.clone();
            let mut blur_max = commit.clone();

            rsx! {
                div { class: "flex items-center gap-1",
                    input {
                        r#type: "number",
                        step: "{step_attr}",
                        placeholder: "{min_ph}",
                        "aria-label": "{min_label}",
                        value: "{shown_min}",
                        class: "w-1/2 text-xs rounded border border-border/80 bg-background/50 px-1 py-1 placeholder:text-muted-foreground/60 focus:border-primary focus:outline-none",
                        oninput: move |ev| edit_min(BoundInput::Minimum(ev.value())),
                        onchange: move |_| commit_min(),
                        onblur: move |_| blur_min(),
                        onkeydown: on_key.clone(),
                    }
                    span { class: "text-[10px] text-muted-foreground", "aria-hidden": "true", "-" }
                    input {
                        r#type: "number",
                        step: "{step_attr}",
                        placeholder: "{max_ph}",
                        "aria-label": "{max_label}",
                        value: "{shown_max}",
                        class: "w-1/2 text-xs rounded border border-border/80 bg-background/50 px-1 py-1 placeholder:text-muted-foreground/60 focus:border-primary focus:outline-none",
                        oninput: move |ev| edit(BoundInput::Maximum(ev.value())),
                        onchange: move |_| commit(),
                        onblur: move |_| blur_max(),
                        onkeydown: on_key,
                    }
                }
            }
        }

        GridFilterType::DateRange {
            from_placeholder,
            to_placeholder,
        } => {
            let (from, to) = match current_value {
                Some(FilterValue::DateRange { ref from, ref to }) => (
                    from.clone().unwrap_or_default(),
                    to.clone().unwrap_or_default(),
                ),
                _ => (String::new(), String::new()),
            };
            let from_ph = from_placeholder.unwrap_or_else(|| messages.text("grid.from"));
            let to_ph = to_placeholder.unwrap_or_else(|| messages.text("grid.to"));
            let from_label = label(&format!(" ({})", messages.text("grid.from")));
            let to_label = label(&format!(" ({})", messages.text("grid.to")));

            let id_from = column_id.clone();
            let id_to = column_id;
            let to_for_from = to.clone();
            let from_for_to = from.clone();

            rsx! {
                div { class: "flex items-center gap-1",
                    input {
                        r#type: "date",
                        title: "{from_ph}",
                        "aria-label": "{from_label}",
                        value: "{from}",
                        class: "w-1/2 text-[11px] rounded border border-border/80 bg-background/50 px-1 py-1 text-foreground focus:border-primary focus:outline-none",
                        onchange: move |ev| {
                            let next = ev.value();
                            let other = to_for_from.clone();
                            on_change
                                .call((
                                    id_from.clone(),
                                    FilterValue::DateRange {
                                        from: (!next.is_empty()).then_some(next),
                                        to: (!other.is_empty()).then_some(other),
                                    },
                                ));
                        },
                    }
                    input {
                        r#type: "date",
                        title: "{to_ph}",
                        "aria-label": "{to_label}",
                        value: "{to}",
                        class: "w-1/2 text-[11px] rounded border border-border/80 bg-background/50 px-1 py-1 text-foreground focus:border-primary focus:outline-none",
                        onchange: move |ev| {
                            let next = ev.value();
                            let other = from_for_to.clone();
                            on_change
                                .call((
                                    id_to.clone(),
                                    FilterValue::DateRange {
                                        from: (!other.is_empty()).then_some(other),
                                        to: (!next.is_empty()).then_some(next),
                                    },
                                ));
                        },
                    }
                }
            }
        }

        GridFilterType::Boolean {
            true_label,
            false_label,
        } => {
            let selected = match current_value {
                Some(FilterValue::Boolean(true)) => "true",
                Some(FilterValue::Boolean(false)) => "false",
                _ => "",
            };
            let aria_label = label("");

            rsx! {
                select {
                    "aria-label": "{aria_label}",
                    value: "{selected}",
                    class: "w-full text-xs rounded border border-border/80 bg-background/50 px-1.5 py-1 text-foreground focus:border-primary focus:outline-none",
                    onchange: move |ev| {
                        let value = match ev.value().as_str() {
                            "true" => FilterValue::Boolean(true),
                            "false" => FilterValue::Boolean(false),
                            _ => FilterValue::Empty,
                        };
                        on_change.call((column_id.clone(), value));
                    },
                    option { value: "", selected: selected.is_empty(), {messages.text("grid.all")} }
                    option { value: "true", selected: selected == "true", "{true_label}" }
                    option { value: "false", selected: selected == "false", "{false_label}" }
                }
            }
        }
    }
}
