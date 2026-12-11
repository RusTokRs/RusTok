/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

//! # RusToK UI Leptos
//!
//! SSR-first Leptos 0.8 design system adapter for RusToK UI components,
//! providing reactive component implementations of the design system.

pub mod alert;
pub mod avatar;
pub mod badge;
pub mod button;
pub mod card;
pub mod checkbox;
pub mod dialog;
pub mod icon;
pub mod input;
pub mod label;
pub mod language_toggle;
pub mod progress;
pub mod retained_journal;
pub mod richtext;
pub mod select;
pub mod separator;
pub mod skeleton;
pub mod spinner;
pub mod success_message;
pub mod switch;
pub mod tabs;
pub mod textarea;
pub mod toc;

#[cfg(test)]
mod contract_tests;
#[cfg(test)]
mod tests;

pub use alert::Alert;
pub use avatar::Avatar;
pub use badge::Badge;
pub use button::Button;
pub use card::{Card, CardAction, CardContent, CardDescription, CardFooter, CardHeader, CardTitle};
pub use checkbox::Checkbox;
pub use dialog::{
    Dialog, DialogClose, DialogContent, DialogDescription, DialogFooter, DialogHeader,
    DialogOverlay, DialogPortal, DialogTitle, DialogTrigger,
};
pub use icon::{Icon, IconName};
pub use input::Input;
pub use label::Label;
pub use language_toggle::{LanguageToggle, LanguageToggleOption};
pub use progress::Progress;
pub use richtext::{
    RichTextEditorFrame, RichTextFrameCopy, RichTextHtml, localized_richtext_frame_copy,
};
pub use select::Select;
pub use separator::Separator;
pub use skeleton::Skeleton;
pub use spinner::Spinner;
pub use success_message::SuccessMessage;
pub use switch::Switch;
pub use tabs::{Tabs, TabsContent, TabsContext, TabsList, TabsTrigger, use_tabs_context};
pub use textarea::Textarea;
pub use toc::TableOfContents;

// Re-export core types and contracts
pub use rustok_ui::{
    AlertVariant, AvatarSize, BadgeVariant, ButtonVariant, CardVariant, DISABLED_CONTROL_CLASSES,
    DISABLED_INPUT_CLASSES, DialogState, FOCUS_RING_CLASSES, INPUT_FOCUS_RING_CLASSES, InputType,
    Orientation, SelectOption, Size, SkeletonVariant, SwitchSize, TRANSITION_COLORS_CLASSES,
    TabItem, TabsState, TocItem, alert_classes, avatar_classes, badge_classes, button_classes,
    card_action_classes, card_classes, card_content_classes, card_description_classes,
    card_footer_classes, card_header_classes, card_title_classes, checkbox_classes,
    dialog_backdrop_classes, dialog_close_classes, dialog_content_classes,
    dialog_description_classes, dialog_footer_classes, dialog_header_classes, dialog_title_classes,
    extract_headings_from_html, extract_initials, input_classes, label_classes, merge_classes,
    normalize_progress_max, normalize_progress_value, normalize_progress_value_for_max,
    progress_classes, progress_value_percentage, radius, select_classes, separator_classes, shadow,
    skeleton_classes, slugify_heading, spinner_classes, switch_classes, tabs_content_classes,
    tabs_list_classes, tabs_trigger_classes, textarea_classes, toc_header_classes,
    toc_item_classes, toc_list_classes, toc_nav_classes,
};

// Canonical ui_ prefixed re-exports for module consistency
pub use alert::Alert as ui_alert;
pub use avatar::Avatar as ui_avatar;
pub use badge::Badge as ui_badge;
pub use button::Button as ui_button;
pub use card::{
    Card as ui_card, CardAction as ui_card_action, CardContent as ui_card_content,
    CardDescription as ui_card_description, CardFooter as ui_card_footer,
    CardHeader as ui_card_header, CardTitle as ui_card_title,
};
pub use checkbox::Checkbox as ui_checkbox;
pub use dialog::{
    Dialog as ui_dialog, DialogClose as ui_dialog_close, DialogContent as ui_dialog_content,
    DialogDescription as ui_dialog_description, DialogFooter as ui_dialog_footer,
    DialogHeader as ui_dialog_header, DialogOverlay as ui_dialog_overlay,
    DialogPortal as ui_dialog_portal, DialogTitle as ui_dialog_title,
    DialogTrigger as ui_dialog_trigger,
};
pub use input::Input as ui_input;
pub use label::Label as ui_label;
pub use language_toggle::LanguageToggle as ui_language_toggle;
pub use progress::Progress as ui_progress;
pub use select::Select as ui_select;
pub use separator::Separator as ui_separator;
pub use skeleton::Skeleton as ui_skeleton;
pub use spinner::Spinner as ui_spinner;
pub use success_message::SuccessMessage as ui_success_message;
pub use switch::Switch as ui_switch;
pub use tabs::{
    Tabs as ui_tabs, TabsContent as ui_tabs_content, TabsContext as ui_tabs_context,
    TabsList as ui_tabs_list, TabsTrigger as ui_tabs_trigger,
    use_tabs_context as use_ui_tabs_context,
};
pub use textarea::Textarea as ui_textarea;
pub use toc::TableOfContents as ui_table_of_contents;
