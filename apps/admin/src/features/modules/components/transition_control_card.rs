use leptos::prelude::*;
use rustok_ui_leptos::{Button, ButtonVariant, Size};

use rustok_api::{
    ModuleRetentionHoldView, ModuleTransitionCheckpointView, ModuleTransitionStateView,
};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum TransitionAction {
    Finalize,
    Rollback(String),
}

pub fn transition_action_available(
    checkpoint: &ModuleTransitionCheckpointView,
    action: &TransitionAction,
) -> bool {
    if checkpoint.revision <= 0 {
        return false;
    }
    match action {
        TransitionAction::Finalize => matches!(
            checkpoint.state,
            ModuleTransitionStateView::Observing | ModuleTransitionStateView::PointOfNoReturn
        ),
        TransitionAction::Rollback(reason) => {
            !reason.trim().is_empty() && can_rollback_transition(checkpoint)
        }
    }
}

fn can_rollback_transition(checkpoint: &ModuleTransitionCheckpointView) -> bool {
    checkpoint.revision > 0
        && matches!(
            checkpoint.state,
            ModuleTransitionStateView::Observing | ModuleTransitionStateView::InterventionRequired
        )
        && checkpoint.predecessor_digest.is_some()
        && checkpoint.recovery_attempt_count < 1
}

fn short_digest(digest: &str) -> String {
    let chars: Vec<_> = digest.chars().collect();
    if chars.len() > 19 {
        format!(
            "{}...{}",
            chars[..10].iter().collect::<String>(),
            chars[chars.len() - 6..].iter().collect::<String>()
        )
    } else {
        digest.to_string()
    }
}

#[component]
pub fn TransitionControlCard(
    checkpoint: ModuleTransitionCheckpointView,
    #[prop(default = vec![])] retention_holds: Vec<ModuleRetentionHoldView>,
    retention_holds_available: bool,
    #[prop(into)] is_busy: Signal<bool>,
    on_action: Callback<(String, i64, TransitionAction)>,
) -> impl IntoView {
    let i18n = crate::use_admin_locale();
    let (show_holds, set_show_holds) = signal(false);
    let (show_finalize, set_show_finalize) = signal(false);
    let candidate_digest = checkpoint.candidate_digest.clone();

    let retention_hold_count = retention_holds.len();
    let (show_rollback_prompt, set_show_rollback_prompt) = signal(false);
    let (rollback_reason, set_rollback_reason) = signal(String::new());

    let op_id = checkpoint.operation_id.clone();
    let is_past_point_of_no_return = checkpoint.state == ModuleTransitionStateView::PointOfNoReturn;
    let is_intervention_required =
        checkpoint.state == ModuleTransitionStateView::InterventionRequired;
    let is_converged = checkpoint.state == ModuleTransitionStateView::Converged;
    let recovery_limit_reached = checkpoint.recovery_attempt_count >= 1;
    let can_finalize = transition_action_available(&checkpoint, &TransitionAction::Finalize);
    let can_rollback = can_rollback_transition(&checkpoint);

    let state_badge_class = match checkpoint.state {
        ModuleTransitionStateView::Observing => {
            "bg-amber-500/15 text-amber-500 border-amber-500/30"
        }
        ModuleTransitionStateView::Converged => {
            "bg-emerald-500/15 text-emerald-500 border-emerald-500/30"
        }
        ModuleTransitionStateView::RecoveredToPredecessor => {
            "bg-indigo-500/15 text-indigo-500 border-indigo-500/30"
        }
        ModuleTransitionStateView::PointOfNoReturn => {
            "bg-purple-500/15 text-purple-500 border-purple-500/30"
        }
        ModuleTransitionStateView::InterventionRequired => {
            "bg-rose-500/15 text-rose-500 border-rose-500/30"
        }
        _ => "bg-blue-500/15 text-blue-500 border-blue-500/30",
    };

    let state_label = match checkpoint.state {
        ModuleTransitionStateView::Preflighting => "Preflighting",
        ModuleTransitionStateView::Fenced => "Fenced",
        ModuleTransitionStateView::Prestaging => "Pre-Staging",
        ModuleTransitionStateView::Activating => "Activating",
        ModuleTransitionStateView::Observing => "Observing Window",
        ModuleTransitionStateView::PointOfNoReturn => "Point of No Return (Irreversible)",
        ModuleTransitionStateView::RecoveredToPredecessor => "Recovered to Predecessor",
        ModuleTransitionStateView::Converged => "Converged",
        ModuleTransitionStateView::InterventionRequired => "Intervention Required",
    };

    let expected_revision = checkpoint.revision;
    let finalize_transition_action = Callback::new({
        let op_id = op_id.clone();
        move |()| on_action.run((op_id.clone(), expected_revision, TransitionAction::Finalize))
    });
    let rollback_transition_action = Callback::new(move |()| {
        on_action.run((
            op_id.clone(),
            expected_revision,
            TransitionAction::Rollback(rollback_reason.get_untracked().trim().to_string()),
        ));
    });

    view! {
        <div class="rounded-xl border border-border bg-card p-6 shadow-sm transition-all">
            // Header
            <div class="flex flex-wrap items-center justify-between gap-4 border-b border-border pb-4">
                <div class="space-y-1">
                    <div class="flex items-center gap-2.5">
                        <h3 class="text-base font-semibold tracking-tight text-card-foreground">
                            "Module Transition: " {checkpoint.module_slug.clone()}
                        </h3>
                        <span class=format!("inline-flex items-center rounded-full border px-2.5 py-0.5 text-xs font-medium {}", state_badge_class)>
                            {state_label}
                        </span>
                    </div>
                    <p class="text-xs text-muted-foreground">
                        "Operation ID: " <span class="font-mono">{checkpoint.operation_id.clone()}</span>
                    </p>
                </div>

                <div class="flex items-center gap-2">
                    <span class="inline-flex items-center rounded-md border border-border bg-secondary/50 px-2.5 py-1 text-xs font-medium text-secondary-foreground">
                        "Epoch #" {checkpoint.security_epoch}
                    </span>
                    <span class="inline-flex items-center rounded-md border border-border bg-secondary/50 px-2.5 py-1 text-xs font-medium text-secondary-foreground">
                        "Recovery Attempts: " {checkpoint.recovery_attempt_count} " / 1"
                    </span>
                </div>
            </div>

            // Digest Details & Status Details
            <div class="grid grid-cols-1 gap-4 py-4 md:grid-cols-2 text-xs">
                <div class="space-y-1.5 rounded-lg border border-border/50 bg-background/50 p-3">
                    <span class="font-medium text-muted-foreground">"Direct Predecessor (Hot-Standby N):"</span>
                    <div class="font-mono text-foreground break-all">
                        {checkpoint.predecessor_digest.as_deref().map(short_digest).unwrap_or_else(|| "None (Initial Install)".to_string())}
                    </div>
                </div>

                <div class="space-y-1.5 rounded-lg border border-border/50 bg-background/50 p-3">
                    <span class="font-medium text-muted-foreground">"Candidate Artifact (N+1):"</span>
                    <div class="font-mono text-foreground break-all">
                        {short_digest(&checkpoint.candidate_digest)}
                    </div>
                </div>
            </div>

            // Observation Details Notice
            {checkpoint.state_details.as_ref().map(|details| {
                view! {
                    <div class="mb-4 rounded-lg border border-blue-500/20 bg-blue-500/10 p-3 text-xs text-blue-400">
                        <span class="font-semibold">"Transition Detail: "</span> {details.clone()}
                    </div>
                }
            })}

            // Anti-Flapping Warning
            {if recovery_limit_reached && !is_converged {
                Some(view! {
                    <div class="mb-4 rounded-lg border border-amber-500/20 bg-amber-500/10 p-3 text-xs text-amber-500">
                        <span class="font-semibold">"Zero-Flapping Invariant Enforced: "</span>
                        "Single automatic recovery attempt already executed. Automated bouncing disabled to protect persistent state."
                    </div>
                })
            } else {
                None
            }}

            // Point of No Return Notice
            {if is_past_point_of_no_return {
                Some(view! {
                    <div class="mb-4 rounded-lg border border-purple-500/20 bg-purple-500/10 p-3 text-xs text-purple-500">
                        <span class="font-semibold">"Point of No Return Reached: "</span>
                        "Destructive mutation, compensating action, or candidate-only settings active. Rollback window is closed and traffic/job/write fences are enforced."
                    </div>
                })
            } else {
                None
            }}

            // Intervention Required Notice
            {if is_intervention_required {
                Some(view! {
                    <div class="mb-4 rounded-lg border border-rose-500/20 bg-rose-500/10 p-3 text-xs text-rose-500">
                        <span class="font-semibold">"Intervention Required: "</span>
                        "Automatic transition action stopped, but serving selection was not changed. Explicitly roll back or deactivate the candidate if traffic must move."
                    </div>
                })
            } else {
                None
            }}

            // Retention Holds Section
            {retention_holds_available.then(|| view! { <div class="border-t border-border pt-3">
                <Button variant=ButtonVariant::Ghost size=Size::Xs
                    class="text-muted-foreground hover:text-foreground"
                    on_click=Box::new(move || set_show_holds.update(|v| *v = !*v))
                >
                    <span>{move || if show_holds.get() { "▼ Hide" } else { "▶ View" }}</span>
                    <span>"Tenant Retention Holds (" {retention_hold_count} ")"</span>
                </Button>

                {move || if show_holds.get() {
                    Some(view! {
                        <div class="mt-2.5 space-y-2 rounded-lg border border-border bg-background/40 p-3 text-xs">
                            {if retention_holds.is_empty() {
                                view! { <p class="text-muted-foreground">"No active GC retention holds."</p> }.into_any()
                            } else {
                                view! {
                                    <div class="space-y-1.5">
                                        {retention_holds.iter().map(|hold| {
                                            view! {
                                                <div class="flex items-center justify-between border-b border-border/30 pb-1 font-mono text-[11px]">
                                                    <span class="text-foreground">{hold.target_type.clone()} ": " {short_digest(&hold.target_identity)}</span>
                                                    <span class="rounded bg-secondary/80 px-1.5 py-0.5 text-secondary-foreground">{hold.kind.clone()}</span>
                                                </div>
                                            }
                                        }).collect_view()}
                                    </div>
                                }.into_any()
                            }}
                        </div>
                    })
                } else {
                    None
                }}
            </div> })}

            // Transition action
            <div class="mt-4 flex flex-col gap-3 border-t border-border pt-4">
                <div class="flex flex-wrap items-center justify-between gap-3">
                    <div class="flex flex-wrap items-center gap-2">
                        // Finalize Transition Button
                        {if can_finalize {
                            Some(view! {
                                <button
                                    type="button"
                                    class="inline-flex items-center justify-center rounded-md bg-emerald-600 px-3 py-1.5 text-xs font-medium text-white transition-colors hover:bg-emerald-500 disabled:opacity-50"
                                    disabled=move || is_busy.get()
                                    on:click=move |_| { set_show_finalize.update(|value| *value = !*value); set_show_rollback_prompt.set(false); }
                                >
                                    {move || i18n.translate("modules.inventory.finalize_review")}
                                </button>
                            })
                        } else {
                            None
                        }}

                        // Rollback Button
                        {if can_rollback {
                            Some(view! {
                                <button
                                    type="button"
                                    class="inline-flex items-center justify-center rounded-md bg-rose-600 px-3 py-1.5 text-xs font-medium text-white transition-colors hover:bg-rose-500 disabled:opacity-50"
                                    disabled=move || is_busy.get()
                                    on:click=move |_| { set_show_rollback_prompt.update(|v| *v = !*v); set_show_finalize.set(false); }
                                >
                                    {move || if show_rollback_prompt.get() { "Cancel Rollback" } else { "Rollback to Predecessor" }}
                                </button>
                            })
                        } else {
                            None
                        }}
                    </div>

                    <p class="text-[11px] text-muted-foreground">
                        {if can_rollback {
                            "Direct rollback will safely reactivate the retained predecessor, invalidate candidate bindings, and record recovery in the audit ledger."
                        } else if checkpoint.predecessor_digest.is_none() {
                            "Rollback is unavailable for initial installs (no retained predecessor)."
                        } else if recovery_limit_reached {
                            "Rollback limit reached (1 attempt maximum) to prevent flapping."
                        } else if is_past_point_of_no_return {
                            "Point of no return reached: rollback window closed."
                        } else {
                            "Transition reached terminal state."
                        }}
                    </p>
                </div>

                {move || (can_finalize && show_finalize.get()).then(|| {
                let digest = candidate_digest.clone();
                view! {
                    <div class="space-y-2 rounded-md border p-3 text-sm">
                        <p>{i18n.translate("modules.inventory.finalize_warning")}</p>
                        <p class="font-mono break-all text-xs">{format!("r{expected_revision} · {digest}")}</p>
                        <div class="flex gap-2">
                            <Button disabled=Signal::derive(move || is_busy.get()) on_click=Box::new(move || {
                                if !is_busy.get() && show_finalize.get_untracked() {
                                    set_show_finalize.set(false);
                                    finalize_transition_action.run(());
                                }
                            })>{i18n.translate("modules.inventory.finalize_confirm")}</Button>
                            <Button variant=ButtonVariant::Outline disabled=Signal::derive(move || is_busy.get()) on_click=Box::new(move || set_show_finalize.set(false))>{i18n.translate("modules.inventory.close")}</Button>
                        </div>
                    </div>
                }
            })}
            // Rollback Confirmation & Reason Form
                {move || if show_rollback_prompt.get() && can_rollback {
                    Some(view! {
                        <div class="rounded-lg border border-rose-500/30 bg-rose-500/10 p-3 space-y-2">
                            <div class="text-xs font-semibold text-rose-500">
                                "Confirm Rollback to Retained Predecessor"
                            </div>
                            <p class="text-[11px] text-muted-foreground">
                                "Please supply an operational reason for the audit ledger:"
                            </p>
                            <input
                                type="text"
                                class="w-full rounded-md border border-border bg-background px-2.5 py-1.5 text-xs text-foreground placeholder:text-muted-foreground focus:outline-none focus:ring-1 focus:ring-ring"
                                placeholder="Reason for rollback..."
                                disabled=move || is_busy.get()
                                prop:value=move || rollback_reason.get()
                                on:input=move |ev| set_rollback_reason.set(event_target_value(&ev))
                            />
                            <div class="flex items-center gap-2 pt-1">
                                <button
                                    type="button"
                                    class="inline-flex items-center justify-center rounded-md bg-rose-600 px-3 py-1.5 text-xs font-medium text-white transition-colors hover:bg-rose-500 disabled:opacity-50"
                                    disabled=move || is_busy.get() || rollback_reason.get().trim().is_empty()
                                    on:click=move |_| rollback_transition_action.run(())
                                >
                                    {move || if is_busy.get() { "Busy..." } else { "Confirm & Execute Rollback" }}
                                </button>
                                <button
                                    type="button"
                                    class="inline-flex items-center justify-center rounded-md border border-border bg-background px-3 py-1.5 text-xs font-medium text-foreground transition-colors hover:bg-muted"
                                    on:click=move |_| set_show_rollback_prompt.set(false)
                                >
                                    "Cancel"
                                </button>
                            </div>
                        </div>
                    })
                } else {
                    None
                }}
            </div>
        </div>
    }
}
