use leptos::prelude::*;
use leptos::task::spawn_local;
use leptos_router::hooks::use_navigate;
use leptos_ui_routing::mounted_href;
use rustok_auth_ui::ui::leptos::hooks::{use_auth, use_tenant, use_token};
use rustok_ui_core::UiRouteContext;
use rustok_ui_leptos::{Label, Select, SelectOption};

use super::leptos::{ProductAttributeValuesSection, ProductMediaPanel, ProductVariantsPanel};
use super::variant_axes::ProductVariantAxesSection;
use super::variant_create::ProductVariantCreateSection;
use super::variant_mutation::ProductVariantMutationSection;
use crate::catalog_transport;
use crate::core::document_write::{DocumentWritePhase, DocumentWriteRecord, DocumentWriteScope};
use crate::core::write_journal::JournalScope;
use crate::core::{
    ProductAttributeEditorState, ProductKind, slugify, translation_for_locale,
    validate_editor_variant_draft, variant_price_editor_fields_for_currency,
};
use crate::model::{
    CatalogCategorySummary, ProductAdminBootstrap, ProductDetail, ProductDraft,
    ProductEffectiveForm, ProductVariant, VariantUpdateDraft,
};
use crate::transport::{document_write, write_journal};

fn next_product_revision_after_variant_delete(current: i32) -> Option<i32> {
    current.checked_add(1)
}

#[component]
pub fn ProductEditorPage(
    #[prop(optional)] is_new: bool,
    #[prop(optional)] product_id: Option<String>,
    #[prop(optional)] initial_type: Option<String>,
) -> impl IntoView {
    let route_context = use_context::<UiRouteContext>().unwrap_or_default();
    // Legacy unprefixed routes use the platform locale default, never an empty transport tag.
    let locale = route_context
        .locale
        .clone()
        .or_else(|| Some(rustok_api::PLATFORM_FALLBACK_LOCALE.to_owned()));
    let is_ru = locale.as_deref() == Some("ru");
    let base_route = route_context.admin_module_route_base("product");
    let token = use_token();
    let tenant = use_tenant();
    let auth = use_auth();
    let auth_scope = Signal::derive(move || auth.client_scope());

    let (refresh_nonce, set_refresh_nonce) = signal(0_u64);
    let (is_busy, set_is_busy) = signal(false);
    let (axes_locked, set_axes_locked) = signal(!is_new);
    let axes_record = RwSignal::new(None::<crate::core::variant_axes::AxisJournalRecord>);
    let axes_storage_error = RwSignal::new(false);
    let (variant_locked, set_variant_locked) = signal(!is_new);
    let variant_record = RwSignal::new(None::<crate::core::variant_create::VariantCreateRecord>);
    let variant_storage_error = RwSignal::new(false);
    let (variant_mutation_locked, set_variant_mutation_locked) = signal(!is_new);
    let variant_mutation_record =
        RwSignal::new(None::<crate::core::variant_mutation::VariantMutationRecord>);
    let variant_mutation_storage_error = RwSignal::new(false);
    let variant_update_request = RwSignal::new(None::<(String, VariantUpdateDraft)>);
    let variant_delete_request = RwSignal::new(None::<(String, String)>);
    let variant_mutation_lock_copy = StoredValue::new(crate::i18n::t(
        locale.as_deref(),
        "product-variantMutation-editorLocked",
        "product-variantMutation-editorLocked",
    ));
    let axis_lock_copy = StoredValue::new(crate::i18n::t(
        locale.as_deref(),
        "product-variantCreate-editorLocked",
        "product-variantCreate-editorLocked",
    ));
    let (error_msg, set_error_msg) = signal(Option::<String>::None);
    let (success_msg, set_success_msg) = signal(Option::<String>::None);

    // Initial product type from prop or query param
    let start_type = initial_type
        .as_deref()
        .or_else(|| route_context.query.get("type").map(String::as_str))
        .map(ProductKind::parse)
        .unwrap_or(ProductKind::Simple);

    let (active_kind, set_active_kind) = signal(start_type);

    // Form fields
    let (title, set_title) = signal(String::new());
    let (handle, set_handle) = signal(String::new());
    let (description, set_description) = signal(String::new());
    let (status, set_status) = signal("DRAFT".to_string());
    let (vendor, set_vendor) = signal(String::new());
    let (seller_id, set_seller_id) = signal(String::new());
    let (primary_category_id, set_primary_category_id) = signal(String::new());
    let (shipping_profile_slug, set_shipping_profile_slug) = signal(String::new());
    let (tag_input, set_tag_input) = signal(String::new());
    let (tags, set_tags) = signal(Vec::<String>::new());

    // Variant fields retain the exact identity hydrated into these controls.
    // A later document acknowledgement must not retarget them to another first row.
    let (variant_target_id, set_variant_target_id) = signal(Option::<String>::None);

    // Pricing
    let (currency_code, set_currency_code) = signal("USD".to_string());
    let (amount, set_amount) = signal(String::new());
    let (compare_at_amount, set_compare_at_amount) = signal(String::new());
    let (clear_primary_price, set_clear_primary_price) = signal(false);

    // Simple Product Specific
    let (sku, set_sku) = signal(String::new());
    let (variant_image_id, set_variant_image_id) = signal(String::new());
    let (barcode, set_barcode) = signal(String::new());
    let (variant_shipping_profile_slug, set_variant_shipping_profile_slug) = signal(String::new());
    let (inventory_quantity, set_inventory_quantity) = signal(0_i32);
    let (inventory_quantity_text, set_inventory_quantity_text) = signal("0".to_string());
    let (inventory_quantity_valid, set_inventory_quantity_valid) = signal(true);
    let (inventory_policy, set_inventory_policy) = signal("deny".to_string());

    // Variable Product Specific

    // Bundle composition is owned by rustok-product-bundles. Digital fulfillment has no owner yet.

    // SEO
    let (meta_title, set_meta_title) = signal(String::new());
    let (meta_description, set_meta_description) = signal(String::new());

    // Recovery scope is authenticated independently of Product GET.
    let media_bootstrap =
        RwSignal::new(None::<(u64, Option<String>, Option<String>, ProductAdminBootstrap)>);
    let media_record = RwSignal::new(None::<crate::core::media_write::MediaWriteRecord>);
    let media_storage_error = RwSignal::new(false);
    let media_refresh_required = RwSignal::new(false);
    let projection_generation = RwSignal::new(0_u64);
    let panel_bootstrap = Signal::derive(move || {
        let stamp = auth_scope.get();
        media_bootstrap
            .get()
            .and_then(|(generation, tok, ten, bootstrap)| {
                (stamp.is_ready()
                    && generation == stamp.generation
                    && tok == token.get()
                    && ten == tenant.get())
                .then_some(bootstrap)
            })
    });
    let document_record = RwSignal::new(None::<DocumentWriteRecord>);
    let document_storage_error = RwSignal::new(false);
    let document_target = StoredValue::new(product_id.clone());
    let document_locale = StoredValue::new(locale.clone());
    let document_scope = Signal::derive(move || {
        let bootstrap = panel_bootstrap.get()?;
        Some(DocumentWriteScope {
            tenant_id: bootstrap.current_tenant.id,
            actor_id: bootstrap.me.id,
            product_id: document_target.get_value(),
            locale: document_locale.get_value()?,
        })
    });
    let peer_write_conflict = RwSignal::new(false);
    let peer_write_identity = StoredValue::new(None::<(String, String, String)>);
    // The owner drops the local browser channel and its listener on unmount.
    let peer_write_channel =
        StoredValue::new_local(None::<crate::transport::peer_write::ProductPeerWriteChannel>);
    Effect::new(move |_| {
        let Some(scope) = document_scope.get() else {
            peer_write_channel.set_value(None);
            return;
        };
        let Some(product_id) = scope.product_id.clone() else {
            peer_write_channel.set_value(None);
            if peer_write_identity.get_value().is_some() {
                peer_write_identity.set_value(None);
                peer_write_conflict.set(false);
            }
            return;
        };
        let identity = (
            scope.tenant_id.clone(),
            scope.actor_id.clone(),
            product_id.clone(),
        );
        if peer_write_identity.get_value().as_ref() != Some(&identity) {
            peer_write_identity.set_value(Some(identity));
            peer_write_conflict.set(false);
        }
        peer_write_channel.set_value(None);
        peer_write_channel.set_value(Some(
            crate::transport::peer_write::ProductPeerWriteChannel::new(
                scope.tenant_id,
                scope.actor_id,
                product_id,
                move || peer_write_conflict.set(true),
            ),
        ));
    });
    Effect::new(move |_| {
        let Some(scope) = document_scope.get() else {
            return;
        };
        match write_journal::load::<DocumentWritePhase>(&scope) {
            Ok(live)
                if document_record
                    .get_untracked()
                    .as_ref()
                    .is_none_or(|previous| previous.can_restore(&live)) =>
            {
                document_record.set(Some(live));
                document_storage_error.set(false);
            }
            _ => document_storage_error.set(true),
        }
    });
    let catalog_conflict = Signal::derive(move || {
        document_scope.get().is_some_and(|scope| {
            crate::transport::catalog_write::blocks_product(&scope).unwrap_or(true)
        })
    });
    let document_locked = Signal::derive(move || {
        catalog_conflict.get()
            || document_storage_error.get()
            || document_scope.get().is_none_or(|scope| {
                document_record.get().is_none_or(|record| {
                    !record.scope.same_identity(&scope) || record.state.blocks_new_write(is_new)
                })
            })
    });
    let document_recovery_copy = StoredValue::new(crate::i18n::t(
        locale.as_deref(),
        "product-document-recoveryUnavailable",
        "Product recovery is unavailable. Reload without clearing browser storage.",
    ));
    let document_pending_copy = StoredValue::new(crate::i18n::t(
        locale.as_deref(),
        "product-document-pending",
        "The Product write is unresolved. Retry the saved request before editing.",
    ));
    let media_locked = Signal::derive(move || {
        !is_new
            && (media_storage_error.get()
                || panel_bootstrap.get().is_none_or(|bootstrap| {
                    media_record.get().is_none_or(|record| {
                        record.state.is_pending()
                            || record.scope.tenant_id != bootstrap.current_tenant.id
                            || record.scope.actor_id != bootstrap.me.id
                    })
                }))
    });
    let media_lock_copy = StoredValue::new(crate::i18n::t(
        locale.as_deref(),
        "product-media-pending",
        "An image operation is unresolved. Retry the saved request before making another image change.",
    ));

    // Product state in edit mode
    let (loaded_product, set_loaded_product) = signal(Option::<ProductDetail>::None);
    let product_write_blocked = move || {
        if peer_write_conflict.get_untracked() {
            set_error_msg.set(Some(if is_ru {
                "Товар изменён в другой вкладке или клиенте. Перезагрузите его перед новыми изменениями."
            } else {
                "This Product changed in another tab or client. Reload it before making new changes."
            }.into()));
            return true;
        }
        if catalog_conflict.get_untracked() {
            set_error_msg.set(Some(if is_ru {
                "Для товара есть незавершённая операция каталога. Сначала восстановите её в списке товаров."
            } else {
                "This Product has an unresolved catalog operation. Recover it in the catalog first."
            }.into()));
            return true;
        }
        if document_locked.get_untracked() {
            set_error_msg.set(Some(document_pending_copy.get_value()));
            return true;
        }
        if document_record
            .get_untracked()
            .as_ref()
            .is_none_or(|record| write_journal::verify(record).is_err())
        {
            document_storage_error.set(true);
            set_error_msg.set(Some(document_recovery_copy.get_value()));
            return true;
        }
        let axes = axes_record.get_untracked();
        let variant = variant_record.get_untracked();
        let variant_mutation = variant_mutation_record.get_untracked();
        let axes_unresolved = !is_new
            && axes.as_ref().is_none_or(|record| {
                !matches!(
                    record.state,
                    crate::core::variant_axes::AxisJournalPhase::Ready
                )
            });
        let variant_unresolved = !is_new
            && variant.as_ref().is_none_or(|record| {
                !matches!(
                    record.state,
                    crate::core::variant_create::VariantCreatePhase::Ready
                )
            });
        let axes_unavailable = !is_new
            && axes
                .as_ref()
                .is_none_or(|record| crate::transport::write_journal::verify(record).is_err());
        let variant_unavailable = !is_new
            && variant
                .as_ref()
                .is_none_or(|record| crate::transport::write_journal::verify(record).is_err());
        let variant_mutation_pending = !is_new
            && variant_mutation
                .as_ref()
                .is_none_or(|record| record.state.is_pending());
        let variant_mutation_unavailable = !is_new
            && variant_mutation
                .as_ref()
                .is_none_or(|record| crate::transport::write_journal::verify(record).is_err());
        let media_unavailable = !is_new
            && media_record
                .get_untracked()
                .as_ref()
                .is_none_or(|record| crate::transport::write_journal::verify(record).is_err());
        if media_locked.get_untracked() || media_unavailable {
            if media_unavailable && media_record.get_untracked().is_some() {
                media_storage_error.set(true);
            }
            set_error_msg.set(Some(media_lock_copy.get_value()));
            return true;
        }
        if axes_locked.get_untracked()
            || variant_locked.get_untracked()
            || variant_mutation_locked.get_untracked()
            || axes_unresolved
            || variant_unresolved
            || variant_mutation_pending
            || axes_unavailable
            || variant_unavailable
            || variant_mutation_unavailable
            || (!is_new && loaded_product.get_untracked().is_none())
        {
            // A known pending/terminal request is a write fence, not corrupt storage.
            if axes_unavailable {
                axes_storage_error.set(true);
                set_axes_locked.set(true);
            }
            if variant_unavailable {
                variant_storage_error.set(true);
                set_variant_locked.set(true);
            }
            if variant_mutation_unavailable {
                variant_mutation_storage_error.set(true);
                set_variant_mutation_locked.set(true);
            }
            set_error_msg.set(Some(
                if variant_mutation_pending || variant_mutation_unavailable {
                    variant_mutation_lock_copy.get_value()
                } else {
                    axis_lock_copy.get_value()
                },
            ));
            true
        } else {
            false
        }
    };

    let attribute_editor_state = RwSignal::new(ProductAttributeEditorState::default());
    let initial_axes = RwSignal::new(Vec::<crate::model::VariantAxisDraft>::new());
    let initial_variants = RwSignal::new(Vec::<crate::model::VariantDraft>::new());

    // Categories list resource
    let cat_locale = locale.clone();
    let categories_resource = Resource::new(
        move || {
            (
                token.get(),
                tenant.get(),
                cat_locale.clone().unwrap_or_default(),
            )
        },
        move |(tok, ten, loc)| async move {
            let bootstrap = catalog_transport::fetch_bootstrap(tok.clone(), ten.clone())
                .await
                .map_err(|e| e.to_string())?;
            let res = catalog_transport::fetch_catalog_categories(
                tok,
                ten,
                bootstrap.current_tenant.id,
                loc,
            )
            .await
            .map_err(|e| e.to_string())?;
            Ok::<Vec<CatalogCategorySummary>, String>(res.items)
        },
    );

    // Shipping profiles resource
    let shipping_profiles_resource = Resource::new(
        move || (token.get(), tenant.get()),
        move |(tok, ten)| async move {
            let bootstrap = catalog_transport::fetch_bootstrap(tok.clone(), ten.clone())
                .await
                .map_err(|e| e.to_string())?;
            let res =
                catalog_transport::fetch_shipping_profiles(tok, ten, bootstrap.current_tenant.id)
                    .await
                    .map_err(|e| e.to_string())?;
            Ok::<Vec<crate::model::ShippingProfile>, String>(res.items)
        },
    );

    // Effective Category Form resource
    let form_locale = locale.clone();
    let form_pid = product_id.clone();
    let effective_form_resource = Resource::new(
        move || {
            let cat_id = primary_category_id.get();
            let pid = form_pid.clone().filter(|_| {
                loaded_product.get().is_some_and(|product| {
                    product.primary_category_id.as_deref() == Some(cat_id.as_str())
                })
            });
            (
                token.get(),
                tenant.get(),
                form_locale.clone().unwrap_or_default(),
                cat_id,
                pid,
            )
        },
        move |(tok, ten, loc, cat_id, pid)| async move {
            if cat_id.is_empty() {
                return Ok(None);
            }
            let bootstrap = catalog_transport::fetch_bootstrap(tok.clone(), ten.clone())
                .await
                .map_err(|e| e.to_string())?;
            let form = catalog_transport::fetch_effective_product_form(
                tok,
                ten,
                bootstrap.current_tenant.id,
                pid,
                Some(cat_id),
                loc,
            )
            .await
            .map_err(|e| e.to_string())?;
            Ok::<Option<ProductEffectiveForm>, String>(form)
        },
    );

    // Load existing product if in Edit mode
    let target_id = product_id.clone();
    let eff_locale = locale.clone();
    Effect::new(move |_| {
        let nonce = refresh_nonce.get();
        let stamp = auth_scope.get();
        let tok = token.get();
        let ten = tenant.get();
        let pid = target_id.clone();
        let loc = eff_locale.clone();
        let previous = media_bootstrap.get_untracked();
        if previous
            .as_ref()
            .is_some_and(|(generation, old_tok, old_ten, _)| {
                *generation != stamp.generation || old_tok != &tok || old_ten != &ten
            })
            || !stamp.is_ready()
        {
            media_bootstrap.set(None);
            set_loaded_product.set(None);
        }
        projection_generation.update(|generation| *generation = generation.saturating_add(1));
        let generation = projection_generation.get_untracked();
        if !stamp.is_ready() || tok.is_none() {
            return;
        }

        spawn_local(async move {
            let current = || {
                projection_generation.try_get_untracked() == Some(generation)
                    && refresh_nonce.try_get_untracked() == Some(nonce)
                    && auth_scope.try_get_untracked() == Some(stamp)
                    && token.try_get_untracked() == Some(tok.clone())
                    && tenant.try_get_untracked() == Some(ten.clone())
            };
            let bootstrap = catalog_transport::fetch_bootstrap(tok.clone(), ten.clone()).await;
            if !current() {
                return;
            }
            let Ok(bootstrap) = bootstrap else {
                set_error_msg.set(Some("Failed to authenticate bootstrap".into()));
                return;
            };
            // A failed/absent Product GET must not prevent journal recovery.
            media_bootstrap.set(Some((
                stamp.generation,
                tok.clone(),
                ten.clone(),
                bootstrap.clone(),
            )));
            let Some(pid) = pid else {
                return;
            };
            let result = catalog_transport::fetch_product(
                tok.clone(),
                ten.clone(),
                bootstrap.current_tenant.id,
                pid.clone(),
                loc.clone(),
            )
            .await;
            if !current() {
                return;
            }
            if let Ok(Some(detail)) = result {
                if detail.id != pid {
                    return;
                }
                media_refresh_required.set(false);
                // Populate signals from the selected Product language.
                if let Some(tr) = translation_for_locale(&detail.translations, loc.as_deref())
                    .or_else(|| detail.translations.first().cloned())
                {
                    set_title.set(tr.title.clone());
                    set_handle.set(tr.handle.clone());
                    set_description.set(tr.description.clone().unwrap_or_default());
                    set_meta_title.set(tr.meta_title.clone().unwrap_or_default());
                    set_meta_description.set(tr.meta_description.clone().unwrap_or_default());
                }
                set_status.set(detail.status.clone());
                set_vendor.set(detail.vendor.clone().unwrap_or_default());
                set_seller_id.set(detail.seller_id.clone().unwrap_or_default());
                set_primary_category_id.set(detail.primary_category_id.clone().unwrap_or_default());
                set_shipping_profile_slug
                    .set(detail.shipping_profile_slug.clone().unwrap_or_default());
                set_tags.set(detail.tags.clone());

                if let Some(ref kind_str) = detail.product_type {
                    set_active_kind.set(ProductKind::parse(kind_str));
                }

                // Explicitly display/save this exact variant, not a later first row.
                set_variant_target_id
                    .set(detail.variants.first().map(|variant| variant.id.clone()));
                set_amount.set(String::new());
                set_compare_at_amount.set(String::new());
                set_clear_primary_price.set(false);
                if let Some(variant) = detail.variants.first() {
                    set_sku.set(variant.sku.clone().unwrap_or_default());
                    set_variant_image_id.set(variant.image_id.clone().unwrap_or_default());
                    set_barcode.set(variant.barcode.clone().unwrap_or_default());
                    set_variant_shipping_profile_slug
                        .set(variant.shipping_profile_slug.clone().unwrap_or_default());
                    set_inventory_quantity.set(variant.inventory_quantity);
                    set_inventory_quantity_text.set(variant.inventory_quantity.to_string());
                    set_inventory_quantity_valid.set(variant.inventory_quantity >= 0);
                    set_inventory_policy.set(variant.inventory_policy.clone());
                    if let Some(price) = variant.prices.first() {
                        set_currency_code.set(price.currency_code.clone());
                        set_amount.set(price.amount.clone());
                        set_compare_at_amount
                            .set(price.compare_at_amount.clone().unwrap_or_default());
                    }
                }

                set_loaded_product.set(Some(detail));
            } else {
                set_error_msg.set(Some(
                    "Product could not be loaded. Saved Media operations can still be retried."
                        .into(),
                ));
            }
        });
    });

    // Auto-generate slug from title
    let on_generate_slug = move |_| {
        let current_title = title.get_untracked();
        if !current_title.is_empty() {
            set_handle.set(slugify(&current_title));
        }
    };

    // Add tag
    let on_add_tag = move |_| {
        let new_tag = tag_input.get_untracked().trim().to_string();
        if !new_tag.is_empty() {
            set_tags.update(|t| {
                if !t.contains(&new_tag) {
                    t.push(new_tag);
                }
            });
            set_tag_input.set(String::new());
        }
    };

    // Remove tag
    let on_remove_tag = move |tag_to_remove: String| {
        set_tags.update(|t| t.retain(|tag| tag != &tag_to_remove));
    };

    // Refresh only the Media projection after a confirmed image write. A full
    // editor reload would overwrite unsaved document and SKU drafts.
    let on_media_mutated = {
        let loc = locale.clone();
        Callback::new(move |pid: String| {
            media_refresh_required.set(true);
            // Invalidate any older full-document GET before refreshing the image projection.
            projection_generation.update(|generation| *generation = generation.saturating_add(1));
            let generation = projection_generation.get_untracked();
            if loaded_product.get_untracked().is_none() {
                set_refresh_nonce.update(|nonce| *nonce = nonce.saturating_add(1));
                set_is_busy.set(false);
                return;
            }
            set_is_busy.set(true);
            let stamp = auth_scope.get_untracked();
            let tok = token.get_untracked();
            let ten = tenant.get_untracked();
            let loc = loc.clone();
            let Some(bootstrap) = panel_bootstrap.get_untracked() else {
                set_error_msg.set(Some(
                    "Media scope changed; reload the Product before editing images.".into(),
                ));
                set_is_busy.set(false);
                return;
            };
            spawn_local(async move {
                let result = catalog_transport::fetch_product(
                    tok.clone(),
                    ten.clone(),
                    bootstrap.current_tenant.id,
                    pid.clone(),
                    loc,
                )
                .await;
                if loaded_product.try_get_untracked().is_none() {
                    return;
                }
                if projection_generation.try_get_untracked() != Some(generation)
                    || auth_scope.try_get_untracked() != Some(stamp)
                    || token.try_get_untracked() != Some(tok)
                    || tenant.try_get_untracked() != Some(ten)
                {
                    set_is_busy.set(false);
                    return;
                }
                match result {
                    Ok(Some(detail)) if detail.id == pid
                        && loaded_product.get_untracked().is_some_and(|current| current.id == pid) => {
                        set_loaded_product.update(|current| {
                            if let Some(current) = current.as_mut() {
                                current.images = detail.images;
                            }
                        });
                        media_refresh_required.set(false);
                        set_error_msg.set(None);
                    }
                    _ => set_error_msg.set(Some("Image changes may be saved, but the gallery could not be refreshed. Refresh the gallery before making another image change.".into())),
                }
                set_is_busy.set(false);
            });
        })
    };

    let select_variant_editor_target =
        Callback::new(move |variant: Option<crate::model::ProductVariant>| {
            if let Some(variant) = variant {
                set_variant_target_id.set(Some(variant.id.clone()));
                set_sku.set(variant.sku.clone().unwrap_or_default());
                set_variant_image_id.set(variant.image_id.clone().unwrap_or_default());
                set_barcode.set(variant.barcode.clone().unwrap_or_default());
                set_variant_shipping_profile_slug
                    .set(variant.shipping_profile_slug.clone().unwrap_or_default());
                set_inventory_quantity.set(variant.inventory_quantity);
                set_inventory_quantity_text.set(variant.inventory_quantity.to_string());
                set_inventory_quantity_valid.set(variant.inventory_quantity >= 0);
                set_inventory_policy.set(variant.inventory_policy.clone());
                if let Some(price) = variant.prices.first() {
                    set_currency_code.set(price.currency_code.clone());
                    set_amount.set(price.amount.clone());
                    set_compare_at_amount.set(price.compare_at_amount.clone().unwrap_or_default());
                } else {
                    set_amount.set(String::new());
                    set_compare_at_amount.set(String::new());
                }
            } else {
                set_variant_target_id.set(None);
                set_sku.set(String::new());
                set_variant_image_id.set(String::new());
                set_barcode.set(String::new());
                set_variant_shipping_profile_slug.set(String::new());
                set_inventory_quantity.set(0);
                set_inventory_quantity_text.set("0".to_string());
                set_inventory_quantity_valid.set(true);
                set_inventory_policy.set("deny".to_string());
                set_amount.set(String::new());
                set_compare_at_amount.set(String::new());
            }
            set_clear_primary_price.set(false);
        });

    let variant_reload_locale = locale.clone();
    let select_variant_editor_target_for_refresh = select_variant_editor_target;
    let refresh_variant_projection = Callback::new(move |product_id: String| {
        let stamp = auth_scope.get_untracked();
        let generation = projection_generation.get_untracked();
        let tok = token.get_untracked();
        let ten = tenant.get_untracked();
        let loc = variant_reload_locale.clone();
        let select_variant_editor_target = select_variant_editor_target_for_refresh;
        spawn_local(async move {
            let result = async {
                let bootstrap =
                    catalog_transport::fetch_bootstrap(tok.clone(), ten.clone()).await?;
                catalog_transport::fetch_product(
                    tok.clone(),
                    ten.clone(),
                    bootstrap.current_tenant.id,
                    product_id,
                    loc,
                )
                .await
            }
            .await;
            if loaded_product.try_get_untracked().is_none()
                || auth_scope.try_get_untracked() != Some(stamp)
                || projection_generation.try_get_untracked() != Some(generation)
                || token.try_get_untracked() != Some(tok)
                || tenant.try_get_untracked() != Some(ten)
            {
                return;
            }
            match result {
                Ok(Some(detail)) => {
                    let loaded_id = loaded_product
                        .get_untracked()
                        .as_ref()
                        .map(|current| current.id.clone());
                    if loaded_id.as_deref() != Some(detail.id.as_str()) {
                        return;
                    }
                    let target_missing = variant_target_id
                        .get_untracked()
                        .as_deref()
                        .is_some_and(|target_id| {
                            !detail
                                .variants
                                .iter()
                                .any(|variant| variant.id.as_str() == target_id)
                        });
                    let fallback_variant = if target_missing {
                        detail.variants.first().cloned()
                    } else {
                        None
                    };
                    let detail_id = detail.id.clone();
                    set_loaded_product.update(|current| {
                        if let Some(current) = current
                            .as_mut()
                            .filter(|current| current.id == detail_id)
                        {
                            // Keep document fields/revision and any surviving target's dirty
                            // controls untouched. A retired target alone is moved to a survivor.
                            current.variants = detail.variants;
                            current.variant_axes = detail.variant_axes;
                        }
                    });
                    if target_missing {
                        select_variant_editor_target.run(fallback_variant);
                    }
                }
                Ok(None) => set_error_msg.set(Some("The changed Product is no longer available".into())),
                Err(error) => set_error_msg.set(Some(format!("Variant operation was acknowledged, but its projection could not be refreshed: {error}"))),
            }
        });
    });
    let select_variant_editor_target_for_delete = select_variant_editor_target;
    let refresh_variant_projection_for_delete = refresh_variant_projection;
    let on_variant_deleted =
        Callback::new(move |(product_id, deleted_variant_id): (String, String)| {
            if variant_target_id.get_untracked().as_deref() == Some(deleted_variant_id.as_str()) {
                let next_variant = loaded_product.get_untracked().and_then(|product| {
                    product
                        .variants
                        .into_iter()
                        .find(|variant| variant.id != deleted_variant_id)
                });
                select_variant_editor_target_for_delete.run(next_variant);
            }
            set_loaded_product.update(|current| {
                if let Some(current) = current.as_mut().filter(|current| current.id == product_id) {
                    current
                        .variants
                        .retain(|variant| variant.id != deleted_variant_id);
                    // The Product owner advances the aggregate revision once for this confirmed
                    // membership change. Keep the local editor predecessor aligned; any concurrent
                    // Product write still leaves it stale and will be rejected on the next save.
                    if let Some(next_revision) =
                        next_product_revision_after_variant_delete(current.revision)
                    {
                        current.revision = next_revision;
                    }
                }
            });
            refresh_variant_projection_for_delete.run(product_id);
        });

    let on_variant_update_saved = Callback::new(move |saved: ProductVariant| {
        let saved_id = saved.id.clone();
        set_loaded_product.update(|product| {
            if let Some(variant) = product.as_mut().and_then(|product| {
                product
                    .variants
                    .iter_mut()
                    .find(|variant| variant.id == saved_id)
            }) {
                *variant = saved.clone();
            }
        });
        if variant_target_id.get_untracked().as_deref() == Some(saved_id.as_str()) {
            select_variant_editor_target.run(Some(saved));
        }
        set_success_msg.set(Some(
            if is_ru {
                "Вариант сохранён. Документ товара не отправлялся."
            } else {
                "Variant saved. The Product document was not submitted."
            }
            .to_string(),
        ));
    });
    let delete_product_id = product_id.clone();
    let on_variant_delete_saved = Callback::new(move |variant_id: String| {
        if let Some(product_id) = delete_product_id.clone() {
            on_variant_deleted.run((product_id, variant_id));
        }
    });

    let initial_axes_seeded = RwSignal::new(false);
    Effect::new(move |_| {
        if !is_new || initial_axes_seeded.get() {
            return;
        }
        let Some(Ok(Some(form))) = effective_form_resource.get() else {
            return;
        };
        initial_axes_seeded.set(true);
        if !initial_axes.get_untracked().is_empty() || !initial_variants.get_untracked().is_empty()
        {
            return;
        }
        match crate::core::initial_catalog::suggested_axes(&form) {
            Ok(axes) => initial_axes.set(axes),
            Err(message) => set_error_msg.set(Some(message)),
        }
    });

    let combination_locale = StoredValue::new(locale.clone());
    let add_initial_variant = Callback::new(move |axis_values| {
        if is_busy.get_untracked() || product_write_blocked() {
            return;
        }
        if !inventory_quantity_valid.get_untracked() {
            set_error_msg.set(Some(
                "Inventory must be a non-negative 32-bit integer".into(),
            ));
            return;
        }
        let variant = crate::core::initial_catalog::variant_from_editor_fields(
            sku.get_untracked(),
            barcode.get_untracked(),
            inventory_quantity.get_untracked(),
            inventory_policy.get_untracked(),
            crate::model::VariantPriceDraft {
                currency_code: currency_code.get_untracked(),
                amount: amount.get_untracked(),
                compare_at_amount: Some(compare_at_amount.get_untracked()),
            },
            axis_values,
        );
        let form = effective_form_resource
            .get_untracked()
            .and_then(Result::ok)
            .flatten();
        let mut next = initial_variants.get_untracked();
        match crate::core::initial_catalog::append_variant(
            &initial_axes.get_untracked(),
            &mut next,
            variant,
            form.as_ref(),
        ) {
            Ok(()) => {
                initial_variants.set(next);
                set_error_msg.set(None);
            }
            Err(message) => set_error_msg.set(Some(message)),
        }
    });

    // Save product (Create or Update)
    let is_editing = !is_new && product_id.is_some();
    let current_edit_id = product_id.clone();
    let navigate = use_navigate();
    let save_locale = locale.clone();

    // A single dispatch path serves both a new submission and explicit replay.
    // The original persisted draft is never reconstructed from current controls.
    let send_document = {
        let nav = navigate.clone();
        let base_route = base_route.clone();
        move |pending: DocumentWriteRecord, recovered: bool| {
            let stamp = auth_scope.get_untracked();
            let tok = token.get_untracked();
            let ten = tenant.get_untracked();
            if !stamp.is_ready()
                || document_scope
                    .get_untracked()
                    .is_none_or(|scope| !pending.scope.same_identity(&scope))
            {
                set_is_busy.set(false);
                return;
            }
            document_record.set(Some(pending.clone()));
            set_is_busy.set(true);
            set_error_msg.set(None);
            set_success_msg.set(None);
            let nav = nav.clone();
            let base_route = base_route.clone();
            spawn_local(async move {
                let outcome = document_write::send(tok.clone(), ten.clone(), &pending).await;
                if is_busy.try_get_untracked().is_none() {
                    return;
                }
                if auth_scope.try_get_untracked() != Some(stamp)
                    || token.try_get_untracked() != Some(tok)
                    || tenant.try_get_untracked() != Some(ten)
                    || document_record.try_get_untracked().flatten().as_ref() != Some(&pending)
                    || document_scope
                        .get_untracked()
                        .is_none_or(|scope| !pending.scope.same_identity(&scope))
                {
                    set_is_busy.set(false);
                    return;
                }
                match outcome {
                    Ok(document_write::DocumentWriteOutcome::Confirmed(settled, saved)) => {
                        if write_journal::store(&pending, &settled).is_err() {
                            document_storage_error.set(true);
                            set_error_msg.set(Some(document_recovery_copy.get_value()));
                        } else {
                            // A previous GET cannot overwrite the acknowledged document.
                            projection_generation
                                .update(|generation| *generation = generation.saturating_add(1));
                            document_record.set(Some(settled));
                            if pending.scope.product_id.is_none() {
                                let redirect_url = format!("{base_route}/edit/{}", saved.id);
                                nav(&redirect_url, Default::default());
                            } else if recovered {
                                // Recovery may have started before GET; hydrate an authoritative
                                // fresh projection, not the old controls or a receipt snapshot.
                                attribute_editor_state.update(|state| state.acknowledge());
                                set_loaded_product.set(None);
                                set_refresh_nonce.update(|nonce| *nonce = nonce.saturating_add(1));
                            } else {
                                set_status.set(saved.status.clone());
                                set_loaded_product.set(Some(saved));
                                attribute_editor_state.update(|state| state.acknowledge());
                                set_success_msg.set(Some(if is_ru {
                                    "Документ товара сохранён. Вариант сохраняется отдельно."
                                } else {
                                    "Product document saved. Variant changes are saved separately."
                                }.to_string()));
                            }
                        }
                    }
                    Ok(document_write::DocumentWriteOutcome::Rejected(settled, message)) => {
                        if write_journal::store(&pending, &settled).is_err() {
                            document_storage_error.set(true);
                            set_error_msg.set(Some(document_recovery_copy.get_value()));
                        } else {
                            document_record.set(Some(settled));
                            set_error_msg.set(Some(message));
                        }
                    }
                    Ok(document_write::DocumentWriteOutcome::Unknown(message)) => {
                        if write_journal::verify(&pending).is_err() {
                            document_storage_error.set(true);
                            set_error_msg.set(Some(document_recovery_copy.get_value()));
                        } else {
                            set_error_msg.set(Some(message));
                        }
                    }
                    Err(_) => {
                        document_storage_error.set(true);
                        set_error_msg.set(Some(document_recovery_copy.get_value()));
                    }
                }
                // Navigation may dispose the page synchronously.
                if is_busy.try_get_untracked().is_some() {
                    set_is_busy.set(false);
                }
            });
        }
    };
    let retry_document = {
        let send = send_document.clone();
        Callback::new(move |_: leptos::ev::MouseEvent| {
            if is_busy.get_untracked() || document_storage_error.get_untracked() {
                return;
            }
            if let Some(pending) = document_record
                .get_untracked()
                .filter(|record| record.state.is_pending())
            {
                send(pending, true);
            }
        })
    };
    // A confirmed creation must never silently become another create on reload.
    // The administrator may open the confirmed Product or explicitly start another intent.
    let fresh_document = move |_| {
        if is_busy.get_untracked() || document_storage_error.get_untracked() || !is_new {
            return;
        }
        let Some(saved) = document_record.get_untracked() else {
            return;
        };
        let Some(scope) = document_scope.get_untracked() else {
            return;
        };
        if !saved.scope.same_identity(&scope) || saved.state.confirmed_id().is_none() {
            return;
        }
        match write_journal::verify(&saved)
            .and_then(|_| saved.fresh(scope.locale))
            .and_then(|fresh| {
                write_journal::store(&saved, &fresh)?;
                Ok(fresh)
            }) {
            Ok(fresh) => {
                // A failed redirect can leave the previous create controls mounted.
                // Start another Product with a clean draft, not the confirmed body's fields.
                set_title.set(String::new());
                set_handle.set(String::new());
                set_description.set(String::new());
                set_status.set("DRAFT".into());
                set_vendor.set(String::new());
                set_seller_id.set(String::new());
                set_primary_category_id.set(String::new());
                set_shipping_profile_slug.set(String::new());
                set_tag_input.set(String::new());
                set_tags.set(Vec::new());
                set_active_kind.set(start_type);
                set_sku.set(String::new());
                set_variant_image_id.set(String::new());
                set_barcode.set(String::new());
                set_variant_shipping_profile_slug.set(String::new());
                set_currency_code.set("USD".into());
                set_amount.set(String::new());
                set_compare_at_amount.set(String::new());
                set_clear_primary_price.set(false);
                set_inventory_quantity.set(0);
                set_inventory_quantity_text.set("0".into());
                set_inventory_quantity_valid.set(true);
                set_inventory_policy.set("deny".into());
                set_meta_title.set(String::new());
                set_meta_description.set(String::new());
                attribute_editor_state.set(ProductAttributeEditorState::default());
                initial_axes.set(Vec::new());
                initial_variants.set(Vec::new());
                document_record.set(Some(fresh));
                set_error_msg.set(None);
                set_success_msg.set(None);
            }
            Err(_) => {
                document_storage_error.set(true);
                set_error_msg.set(Some(document_recovery_copy.get_value()));
            }
        }
    };

    let save_product = move |target_status: Option<&'static str>| {
        if is_busy.get_untracked() || product_write_blocked() {
            return;
        }
        if !is_editing
            && crate::core::initial_catalog::uses_scalar_initial_variant(
                &initial_axes.get_untracked(),
                &initial_variants.get_untracked(),
            )
            && !inventory_quantity_valid.get_untracked()
        {
            set_error_msg.set(Some(
                "Inventory must be a non-negative 32-bit integer.".to_string(),
            ));
            return;
        }
        let t_val = title.get_untracked().trim().to_string();
        if t_val.is_empty() {
            set_error_msg.set(Some(
                if is_ru {
                    "Введите название товара"
                } else {
                    "Please enter product title"
                }
                .to_string(),
            ));
            return;
        }

        let mut h_val = handle.get_untracked().trim().to_string();
        if h_val.is_empty() {
            h_val = slugify(&t_val);
        }

        let current_status_val = target_status
            .map(|s| s.to_string())
            .unwrap_or_else(|| status.get_untracked());

        if !primary_category_id.get_untracked().is_empty() {
            match effective_form_resource.get_untracked() {
                Some(Ok(Some(_))) => {}
                Some(Err(_)) => {
                    set_error_msg.set(Some("The category form is unavailable. Retry loading it before saving the Product.".into()));
                    return;
                }
                _ => {
                    set_error_msg.set(Some(
                        "Wait for the selected category form before saving the Product.".into(),
                    ));
                    return;
                }
            }
        }

        let kind = active_kind.get_untracked();
        let original_kind = loaded_product
            .get_untracked()
            .and_then(|product| product.product_type.as_deref().map(ProductKind::parse));
        if !kind.can_select_for_product(is_editing, original_kind) {
            set_error_msg.set(Some(if is_ru {
                "Цифровая выдача не поддерживается для новых товаров в текущей конфигурации."
                    .to_string()
            } else {
                "Digital products are not available for new products in the current configuration."
                    .to_string()
            }));
            return;
        }

        let attribute_types = effective_form_resource
            .get_untracked()
            .and_then(Result::ok)
            .flatten()
            .map(|form| {
                form.attributes
                    .into_iter()
                    .map(|attribute| (attribute.attribute_id, attribute.value_type))
                    .collect::<std::collections::HashMap<_, _>>()
            })
            .unwrap_or_default();
        let attribute_patches = match attribute_editor_state
            .get_untracked()
            .patches(save_locale.as_deref(), &attribute_types)
        {
            Ok(patches) => patches,
            Err(message) => {
                set_error_msg.set(Some(message));
                return;
            }
        };
        set_is_busy.set(true);
        set_error_msg.set(None);
        set_success_msg.set(None);

        let loc = save_locale.clone();

        let mt = meta_title.get_untracked().trim().to_string();
        let md = meta_description.get_untracked().trim().to_string();
        let tg = tags.get_untracked();
        let target_status = current_status_val.clone();

        let value_locale = loc.unwrap_or_else(|| "en".to_string());
        let mut draft = ProductDraft {
            variant_axes: Vec::new(),
            initial_variants: None,
            attribute_values: if attribute_patches.is_empty() {
                Vec::new()
            } else {
                vec![crate::model::ProductAttributeValueBatchDraft {
                    locale: value_locale.clone(),
                    patches: attribute_patches,
                }]
            },
            locale: value_locale,
            title: t_val,
            handle: h_val,
            description: description.get_untracked(),
            seller_id: seller_id.get_untracked(),
            vendor: vendor.get_untracked(),
            product_type: kind.as_str().to_string(),
            shipping_profile_slug: Some(shipping_profile_slug.get_untracked())
                .filter(|s| !s.is_empty()),
            primary_category_id: Some(primary_category_id.get_untracked())
                .filter(|s| !s.is_empty()),
            sku: sku.get_untracked(),
            barcode: barcode.get_untracked(),
            currency_code: currency_code.get_untracked(),
            amount: amount.get_untracked(),
            compare_at_amount: compare_at_amount.get_untracked(),
            inventory_quantity: inventory_quantity.get_untracked(),
            inventory_policy: inventory_policy.get_untracked(),
            publish_now: target_status.to_uppercase() == "ACTIVE",
            status: Some(target_status.clone()),
            meta_title: if mt.is_empty() { None } else { Some(mt) },
            meta_description: if md.is_empty() { None } else { Some(md) },
            tags: tg,
            revision: loaded_product
                .get_untracked()
                .map(|product| product.revision),
        };

        if !is_editing {
            let form = match effective_form_resource.get_untracked() {
                Some(Ok(form)) => form,
                Some(Err(message)) => {
                    set_is_busy.set(false);
                    set_error_msg.set(Some(message));
                    return;
                }
                None if draft.primary_category_id.is_none() => None,
                _ => {
                    set_is_busy.set(false);
                    set_error_msg.set(Some("Load the selected category form before saving".into()));
                    return;
                }
            };
            if let Err(message) = crate::core::initial_catalog::apply_selection(
                &mut draft,
                initial_axes.get_untracked(),
                initial_variants.get_untracked(),
                form.as_ref(),
            ) {
                set_is_busy.set(false);
                set_error_msg.set(Some(message));
                return;
            }
        }

        let Some(saved) = document_record.get_untracked() else {
            set_is_busy.set(false);
            return;
        };
        match document_write::prepare(&saved, draft) {
            Ok(pending) => send_document(pending, false),
            Err(_) => {
                document_storage_error.set(true);
                set_error_msg.set(Some(document_recovery_copy.get_value()));
                set_is_busy.set(false);
            }
        }
    };

    // Independent command: never invoked by document Save/Publish. Snapshot every
    // control and the exact target before bootstrap/network IO; do not refetch and
    // overwrite a dirty Product/EAV draft after this acknowledgement.
    let save_variant = move |_| {
        if is_busy.get_untracked() || product_write_blocked() || !is_editing {
            return;
        }
        let Some(target_id) = variant_target_id.get_untracked() else {
            return;
        };
        let Some((target_variant, gallery)) = loaded_product.get_untracked().and_then(|product| {
            product
                .variants
                .into_iter()
                .find(|variant| variant.id == target_id)
                .map(|variant| (variant, product.images))
        }) else {
            set_error_msg.set(Some(
                "The displayed variant is no longer available. Reload the editor.".to_string(),
            ));
            return;
        };
        let variant_amount = amount.get_untracked();
        let variant_compare = compare_at_amount.get_untracked();
        if variant_amount.trim().is_empty() && !variant_compare.trim().is_empty() {
            set_error_msg.set(Some(
                "A compare-at amount requires a base price.".to_string(),
            ));
            return;
        }
        let draft = VariantUpdateDraft::from_editor_state_with_price_clear(
            &target_variant,
            sku.get_untracked(),
            barcode.get_untracked(),
            variant_shipping_profile_slug.get_untracked(),
            currency_code.get_untracked(),
            variant_amount,
            variant_compare,
            inventory_quantity.get_untracked(),
            inventory_policy.get_untracked(),
            clear_primary_price.get_untracked(),
        );
        let Some(draft) =
            draft.with_image_selection(&target_variant, variant_image_id.get_untracked(), &gallery)
        else {
            set_error_msg.set(Some(
                if is_ru {
                    "Выбранное фото больше не прикреплено к товару. Обновите галерею."
                } else {
                    "The selected photo is no longer attached to this product. Refresh the gallery."
                }
                .to_string(),
            ));
            return;
        };
        if draft.image_id.is_changed() && media_refresh_required.get_untracked() {
            return;
        }
        if !inventory_quantity_valid.get_untracked() {
            set_error_msg.set(Some(
                "Inventory must be a non-negative 32-bit integer.".to_string(),
            ));
            return;
        }
        if !draft.has_changes() {
            return;
        }
        if let Err(message) = validate_editor_variant_draft(&draft) {
            set_error_msg.set(Some(message));
            return;
        }
        variant_update_request.set(Some((target_id, draft)));
        set_error_msg.set(None);
        set_success_msg.set(None);
    };

    let variant_image_options = Signal::derive(move || {
        let cover_label = if is_ru {
            "Обложка товара (по умолчанию)"
        } else {
            "Product cover (default)"
        };
        let mut options = vec![SelectOption::new("", cover_label)];
        let current = variant_image_id.get();
        if let Some(product) = loaded_product.get() {
            let mut images = product.images;
            images.sort_by_key(|image| image.position);
            options.extend(images.into_iter().enumerate().map(|(index, image)| {
                let fallback = if is_ru { "Фото" } else { "Photo" };
                let label = image
                    .alt_text
                    .as_deref()
                    .filter(|text| !text.trim().is_empty())
                    .unwrap_or(fallback);
                SelectOption::new(image.id, format!("{} · {label}", index + 1))
            }));
        }
        if !current.is_empty() && !options.iter().any(|option| option.value == current) {
            options.push(SelectOption {
                value: current,
                label: if is_ru {
                    "Фото недоступно"
                } else {
                    "Photo unavailable"
                }
                .to_owned(),
                disabled: true,
            });
        }
        options
    });
    let variant_image_preview = Signal::derive(move || {
        let id = variant_image_id.get();
        loaded_product
            .get()
            .and_then(|product| product.images.into_iter().find(|image| image.id == id))
    });

    let page_title = if is_editing {
        if is_ru {
            "Редактирование товара"
        } else {
            "Edit Product"
        }
    } else {
        if is_ru {
            "Создание товара"
        } else {
            "New Product"
        }
    };

    let save_product_cb_draft = save_product.clone();
    let save_product_cb_active = save_product.clone();

    view! {
        <div class="flex flex-col gap-6 w-full max-w-6xl mx-auto pb-12 animate-in fade-in duration-150">
            // Breadcrumb & Top Bar
            <div class="flex flex-col sm:flex-row sm:items-center sm:justify-between gap-4 border-b border-border pb-4">
                <div class="flex items-center gap-3">
                    <a
                        href=mounted_href(&base_route)
                        class="inline-flex items-center justify-center w-8 h-8 rounded-lg border border-border bg-background text-foreground hover:bg-accent transition text-sm"
                        title=if is_ru { "Назад к каталогу" } else { "Back to catalog" }
                    >
                        "←"
                    </a>
                    <div>
                        <div class="flex items-center gap-2">
                            <span class="text-xs text-muted-foreground">{if is_ru { "Каталог" } else { "Catalog" }}</span>
                            <span class="text-xs text-muted-foreground">"/"</span>
                            <span class="text-xs font-medium text-foreground">{page_title}</span>
                        </div>
                        <h1 class="text-xl font-bold tracking-tight text-foreground flex items-center gap-2.5 mt-0.5">
                            <span>{page_title}</span>
                            <span class=move || active_kind.get().badge_class()>
                                {
                                    let badge_locale = locale.clone();
                                    move || active_kind.get().label(badge_locale.as_deref())
                                }
                            </span>
                        </h1>
                    </div>
                </div>

                <div class="flex items-center gap-2.5 flex-wrap">
                    <a
                        href=mounted_href(&base_route)
                        class="h-9 px-3.5 rounded-xl border border-border bg-background text-xs font-medium text-foreground hover:bg-accent transition flex items-center"
                    >
                        {if is_ru { "Отмена" } else { "Cancel" }}
                    </a>
                    <button
                        type="button"
                        class="h-9 px-3.5 rounded-xl border border-border bg-background text-xs font-medium text-foreground hover:bg-accent transition disabled:opacity-50"
                        disabled=move || peer_write_conflict.get() || is_busy.get() || document_locked.get() || media_locked.get() || axes_locked.get() || variant_locked.get() || (is_editing && loaded_product.get().is_none())
                        on:click=move |_| save_product_cb_draft(Some("DRAFT"))
                    >
                        {if is_ru { "Сохранить документ как черновик" } else { "Save document as Draft" }}
                    </button>
                    <button
                        type="button"
                        class="h-9 px-4 rounded-xl bg-primary text-primary-foreground text-xs font-semibold hover:bg-primary/90 transition shadow-sm disabled:opacity-50"
                        disabled=move || peer_write_conflict.get() || is_busy.get() || document_locked.get() || media_locked.get() || axes_locked.get() || variant_locked.get() || (is_editing && loaded_product.get().is_none())
                        on:click=move |_| save_product_cb_active(if is_editing { None } else { Some("ACTIVE") })
                    >
                        {if is_editing {
                            if is_ru { "Сохранить документ" } else { "Save document" }
                        } else {
                            if is_ru { "Опубликовать товар" } else { "Publish Product" }
                        }}
                    </button>
                </div>
            </div>

            // Alerts
            <Show when=move || error_msg.get().is_some()>
                <div class="rounded-xl border border-destructive/30 bg-destructive/10 px-4 py-3 text-xs text-destructive flex items-center justify-between">
                    <span>{move || error_msg.get().unwrap_or_default()}</span>
                    <button type="button" class="text-xs font-bold" on:click=move |_| set_error_msg.set(None)>"✕"</button>
                </div>
            </Show>
            <Show when=move || success_msg.get().is_some()>
                <div class="rounded-xl border border-emerald-500/30 bg-emerald-500/10 px-4 py-3 text-xs text-emerald-600 dark:text-emerald-400 flex items-center justify-between">
                    <span>{move || success_msg.get().unwrap_or_default()}</span>
                    <button type="button" class="text-xs font-bold" on:click=move |_| set_success_msg.set(None)>"✕"</button>
                </div>
            </Show>

            <Show when=move || peer_write_conflict.get()>
                <div role="alert" class="rounded-xl border border-destructive/30 bg-destructive/10 px-4 py-3 text-sm text-destructive flex items-center justify-between">
                    <span>{if is_ru { "Товар изменён в другой вкладке или клиенте. Новые записи заблокированы до перезагрузки актуальной версии." } else { "This Product changed in another tab or client. New writes are blocked until the current Product is reloaded." }}</span>
                    <button type="button" class="text-xs font-bold underline" on:click=move |_| {
                        if write_journal::reload_owner_document().is_err() {
                            set_error_msg.set(Some(if is_ru { "Не удалось перезагрузить товар." } else { "Could not reload Product." }.to_string()));
                        }
                    }>
                        {if is_ru { "Перезагрузить товар" } else { "Reload Product" }}
                    </button>
                </div>
            </Show>
            <Show when=move || catalog_conflict.get()>
                <p role="alert" class="text-sm text-destructive">
                    {if is_ru { "В каталоге есть незавершённая операция для этого товара либо недоступно её восстановление. Вернитесь в каталог." } else { "A catalog operation for this Product is unresolved or its recovery is unavailable. Return to the catalog." }}
                </p>
            </Show>
            // Explicit recovery stays outside every document/Variant/Media fieldset.
            <Show when=move || document_storage_error.get()>
                <p role="alert" class="text-sm text-destructive">{move || document_recovery_copy.get_value()}</p>
            </Show>
            <Show when=move || document_record.get().is_some_and(|record| record.state.is_pending())>
                <div class="rounded-xl border border-border p-4 space-y-2" role="status">
                    <p>{move || document_pending_copy.get_value()}</p>
                    <button type="button" class="rounded border px-3 py-2 text-sm"
                        disabled=move || is_busy.get() || document_storage_error.get()
                            || document_scope.get().is_none_or(|scope| document_record.get().is_none_or(|record| !record.scope.same_identity(&scope)))
                        on:click=move |event| retry_document.run(event)>
                        {if is_ru { "Повторить сохранённый запрос товара" } else { "Retry saved Product request" }}
                    </button>
                </div>
            </Show>
            {if is_new {
                let route = base_route.clone();
                view! {
                    {move || {
                        let Some(scope) = document_scope.get() else { return ().into_any(); };
                        let Some(id) = document_record.get()
                            .filter(|record| record.scope.same_identity(&scope))
                            .and_then(|record| record.state.confirmed_id().map(str::to_owned)) else {
                            return ().into_any();
                        };
                        let href = mounted_href(&format!("{route}/edit/{id}"));
                        view! {
                            <div class="rounded-xl border border-border p-4 space-y-2">
                                <p>{if is_ru { "Создание уже подтверждено." } else { "Product creation is already confirmed." }}</p>
                                <a class="underline text-sm" href=href>{if is_ru { "Открыть созданный товар" } else { "Open created Product" }}</a>
                                <button type="button" class="ml-3 rounded border px-3 py-2 text-sm"
                                    disabled=move || is_busy.get() || document_storage_error.get()
                                        || document_scope.get().is_none_or(|scope| document_record.get().is_none_or(|record| !record.scope.same_identity(&scope)))
                                    on:click=fresh_document>
                                    {if is_ru { "Начать новый товар" } else { "Start another Product" }}
                                </button>
                            </div>
                        }.into_any()
                    }}
                }.into_any()
            } else { ().into_any() }}

            // Product Type Switcher Hero
            <div class="bg-card rounded-2xl border border-border p-4 shadow-sm">
                <div class="text-xs font-semibold text-muted-foreground uppercase tracking-wider mb-2">
                    {if is_ru { "Тип товара" } else { "Product Type" }}
                </div>
                <div class="grid grid-cols-2 sm:grid-cols-4 gap-2.5">
                    {[ProductKind::Simple, ProductKind::Variable, ProductKind::Bundle, ProductKind::Digital].into_iter().map({
                        let switcher_locale = locale.clone();
                        move |kind| {
                            let is_active = move || active_kind.get() == kind;
                            let is_unavailable = move || {
                                let original_kind = loaded_product.get().and_then(|product| {
                                    product.product_type.as_deref().map(ProductKind::parse)
                                });
                                !kind.can_select_for_product(is_editing, original_kind)
                            };
                            let label = kind.label(switcher_locale.as_deref());
                            let desc = kind.description(switcher_locale.as_deref());
                            view! {
                                <button
                                    type="button"
                                    disabled=move || document_locked.get() || is_busy.get() || is_unavailable()
                                    class=move || {
                                        if is_unavailable() {
                                            "flex flex-col items-start p-3 rounded-xl border border-border bg-muted/30 text-left opacity-50 cursor-not-allowed"
                                        } else if is_active() {
                                            "flex flex-col items-start p-3 rounded-xl border-2 border-primary bg-primary/5 text-left transition"
                                        } else {
                                            "flex flex-col items-start p-3 rounded-xl border border-border bg-background hover:border-primary/40 text-left transition"
                                        }
                                    }
                                    on:click=move |_| set_active_kind.set(kind)
                                >
                                    <div class="flex items-center gap-2 mb-1">
                                        <span class="text-base">
                                            {match kind {
                                                ProductKind::Simple => "📦",
                                                ProductKind::Variable => "🎨",
                                                ProductKind::Bundle => "🎁",
                                                ProductKind::Digital => "💾",
                                            }}
                                        </span>
                                        <span class="text-xs font-bold text-foreground">{label}</span>
                                    </div>
                                    <span class="text-[11px] text-muted-foreground line-clamp-2 leading-tight">
                                        {desc}
                                    </span>
                                </button>
                            }
                        }
                    }).collect_view()}
                </div>
            </div>

            // Main Two-Column Layout
                    {current_edit_id.clone().filter(|_| is_editing).map(|pid| {
                        let refresh_product_id = pid.clone();
                        view! {
                            <ProductVariantAxesSection product_id=pid locale=locale.clone() record=axes_record storage_error=axes_storage_error
                                blocked=Signal::derive(move || peer_write_conflict.get() || document_locked.get() || media_locked.get() || variant_locked.get() || variant_mutation_locked.get() || loaded_product.get().and_then(|product| product.primary_category_id).unwrap_or_default() != primary_category_id.get())
                                parent_busy=Signal::derive(move || is_busy.get())
                                set_parent_busy=set_is_busy
                                before_begin=Callback::new(move |_| !product_write_blocked())
                                on_lock_change=Callback::new(move |locked| set_axes_locked.set(locked))
                                on_saved=Callback::new(move |_| refresh_variant_projection.run(refresh_product_id.clone()))
                            />
                        }
                    })}

            {current_edit_id.clone().filter(|_| is_editing).map(|pid| view! {
                <ProductVariantCreateSection product_id=pid locale=locale.clone()
                    product=Signal::derive(move || loaded_product.get()) record=variant_record storage_error=variant_storage_error
                    blocked=Signal::derive(move || peer_write_conflict.get() || document_locked.get() || media_locked.get() || axes_locked.get() || variant_mutation_locked.get() || loaded_product.get().and_then(|product| product.primary_category_id).unwrap_or_default() != primary_category_id.get())
                    parent_busy=Signal::derive(move || is_busy.get())
                    set_parent_busy=set_is_busy
                    before_begin=Callback::new(move |_| !product_write_blocked())
                    on_lock_change=Callback::new(move |locked| set_variant_locked.set(locked))
                    on_saved=refresh_variant_projection
                />
            })}

            {current_edit_id.clone().filter(|_| is_editing).map(|pid| view! {
                <ProductVariantMutationSection
                    product_id=pid
                    locale=locale.clone()
                    update_request=variant_update_request
                    delete_request=variant_delete_request
                    record=variant_mutation_record
                    storage_error=variant_mutation_storage_error
                    parent_busy=Signal::derive(move || is_busy.get())
                    set_parent_busy=set_is_busy
                    blocked=Signal::derive(move || peer_write_conflict.get() || document_locked.get() || media_locked.get() || axes_locked.get() || variant_locked.get() || loaded_product.get().and_then(|product| product.primary_category_id).unwrap_or_default() != primary_category_id.get())
                    before_begin=Callback::new(move |_| !product_write_blocked())
                    on_lock_change=Callback::new(move |locked| set_variant_mutation_locked.set(locked))
                    on_update_saved=on_variant_update_saved
                    on_delete_saved=on_variant_delete_saved
                />
            })}

            // The stable Media recovery controller is keyed by the route target,
            // never by Product GET or a changing gallery projection.
            {current_edit_id.clone().filter(|_| is_editing).map(|pid| {
                let refresh_id = StoredValue::new(pid.clone());
                view! {
                    <Show when=move || media_refresh_required.get()>
                        <button type="button"
                            disabled=move || is_busy.get() || panel_bootstrap.get().is_none()
                            on:click=move |_| {
                                if !is_busy.get_untracked() {
                                    on_media_mutated.run(refresh_id.get_value());
                                }
                            }
                        >{if is_ru { "Обновить галерею" } else { "Refresh gallery" }}</button>
                    </Show>
                    <ProductMediaPanel
                        locale=locale.clone()
                        product_id=pid
                        product=Signal::derive(move || loaded_product.get())
                        token=token tenant=tenant bootstrap=panel_bootstrap
                        busy=is_busy set_busy=set_is_busy set_error=set_error_msg
                        record=media_record recovery_error=media_storage_error
                        blocked=Signal::derive(move || peer_write_conflict.get() || document_locked.get() || media_refresh_required.get() || axes_locked.get() || variant_locked.get() || variant_mutation_locked.get())
                        before_begin=Callback::new(move |_| !media_refresh_required.get_untracked() && !product_write_blocked())
                        on_media_mutated=on_media_mutated
                    />
                }
            })}

            // Recovery is deliberately outside the locked document fieldset.
            <fieldset class="contents" disabled=move || is_busy.get() || peer_write_conflict.get() || document_locked.get() || media_locked.get() || axes_locked.get() || variant_locked.get() || variant_mutation_locked.get() || (is_editing && loaded_product.get().is_none())>
            <div class="grid grid-cols-1 lg:grid-cols-3 gap-6 items-start">
                // Left Column (2 cols)
                <div class="lg:col-span-2 flex flex-col gap-6">
                    // General Info Card
                    <div class="bg-card rounded-2xl border border-border p-5 shadow-sm space-y-4">
                        <h2 class="text-sm font-semibold text-foreground border-b border-border pb-2.5">
                            {if is_ru { "Основная информация" } else { "General Information" }}
                        </h2>

                        <div class="space-y-1.5">
                            <label class="text-xs font-medium text-foreground">
                                {if is_ru { "Название товара *" } else { "Product Title *" }}
                            </label>
                            <input
                                type="text"
                                placeholder=if is_ru { "Например, Зимняя куртка Oxford..." } else { "e.g. Oxford Winter Jacket..." }
                                prop:value=move || title.get()
                                on:input=move |ev| set_title.set(event_target_value(&ev))
                                class="w-full text-xs rounded-xl border border-border bg-background px-3 py-2.5 text-foreground placeholder:text-muted-foreground/60 outline-none focus:border-primary focus:ring-1 focus:ring-primary/20 transition font-medium"
                            />
                        </div>

                        <div class="space-y-1.5">
                            <div class="flex items-center justify-between">
                                <label class="text-xs font-medium text-foreground">
                                    {if is_ru { "Slug / URL идентификатор" } else { "Handle / Slug" }}
                                </label>
                                <button
                                    type="button"
                                    class="text-[11px] text-primary hover:underline font-medium"
                                    on:click=on_generate_slug
                                >
                                    {if is_ru { "Сгенерировать из названия" } else { "Auto-generate from title" }}
                                </button>
                            </div>
                            <div class="flex items-center rounded-xl border border-border bg-background px-3 py-2 text-xs">
                                <span class="text-muted-foreground font-mono">"/products/"</span>
                                <input
                                    type="text"
                                    placeholder="oxford-winter-jacket"
                                    prop:value=move || handle.get()
                                    on:input=move |ev| set_handle.set(event_target_value(&ev))
                                    class="w-full bg-transparent text-foreground placeholder:text-muted-foreground/60 outline-none font-mono text-xs ml-0.5"
                                />
                            </div>
                        </div>

                        <div class="space-y-1.5">
                            <label class="text-xs font-medium text-foreground">
                                {if is_ru { "Описание товара" } else { "Description" }}
                            </label>
                            <textarea
                                rows="5"
                                placeholder=if is_ru { "Подробное описание товара, состав, особенности..." } else { "Detailed product description, specifications, features..." }
                                prop:value=move || description.get()
                                on:input=move |ev| set_description.set(event_target_value(&ev))
                                class="w-full text-xs rounded-xl border border-border bg-background px-3 py-2.5 text-foreground placeholder:text-muted-foreground/60 outline-none focus:border-primary focus:ring-1 focus:ring-primary/20 transition resize-y"
                            />
                        </div>
                    </div>

                    // Adaptive Type-Specific Section
                    <div class="bg-card rounded-2xl border border-border p-5 shadow-sm space-y-4">
                        <div class="flex items-center justify-between border-b border-border pb-2.5">
                            <h2 class="text-sm font-semibold text-foreground flex items-center gap-2">
                                <span>
                                    {move || match active_kind.get() {
                                        ProductKind::Simple => (if is_ru { "Параметры простого товара" } else { "Simple Product Specifications" }).to_owned(),
                                        ProductKind::Variable => crate::i18n::t(combination_locale.get_value().as_deref(), "product-combinations-configuration", "product-combinations-configuration"),
                                        ProductKind::Bundle => (if is_ru { "Состав комплекта" } else { "Bundle Composition" }).to_owned(),
                                        ProductKind::Digital => (if is_ru { "Настройки цифровой выдачи" } else { "Digital Fulfillment" }).to_owned(),
                                    }}
                                </span>
                            </h2>
                            <span class=move || active_kind.get().badge_class()>
                                {
                                    let loc_label = locale.clone();
                                    move || active_kind.get().label(loc_label.as_deref())
                                }
                            </span>
                        </div>

                        {
                            move || match active_kind.get() {
                            ProductKind::Simple => view! {
                                <p class="text-xs text-muted-foreground">
                                    {if is_ru { "SKU, остаток и базовые цены находятся в блоке варианта ниже." }
                                     else { "SKU, stock and base prices are in the Variant card below." }}
                                </p>
                            }.into_any(),

                            ProductKind::Variable => view! {
                                <p class="text-xs text-muted-foreground">{crate::i18n::t(combination_locale.get_value().as_deref(), "product-combinations-guidance", "product-combinations-guidance")}</p>
                            }.into_any(),

                            ProductKind::Bundle => view! {
                                <div class="space-y-3">
                                    <p class="text-xs text-muted-foreground">
                                        {if is_ru {
                                            "Состав комплекта, его скидки и правила списания остатков управляются отдельным модулем «Комплекты». Поля этого редактора не сохраняют состав комплекта."
                                        } else {
                                            "Bundle composition, discounts and component inventory rules are owned by the separate Product Bundles module. This editor does not save bundle configuration."
                                        }}
                                    </p>
                                    <a
                                        href="/admin/bundles"
                                        class="text-xs text-primary hover:underline font-medium inline-flex items-center gap-1"
                                        target="_blank"
                                    >
                                        {if is_ru { "Открыть управление комплектами →" } else { "Open Bundles Manager →" }}
                                    </a>
                                </div>
                            }.into_any(),

                            ProductKind::Digital => view! {
                                <p class="text-xs text-muted-foreground">
                                    {if is_ru {
                                        "Цифровая выдача пока не поддерживается модулем товаров. URL файла, лимит скачиваний и срок действия здесь не сохраняются. Существующие цифровые товары можно редактировать только как записи каталога."
                                    } else {
                                        "Digital fulfillment is not supported by the Product module yet. File URLs, download limits and expiry settings are not saved here. Existing digital products can only be edited as catalog records."
                                    }}
                                </p>
                            }.into_any(),
                        }}
                    </div>

                    {is_new.then(|| view! {
                        <super::initial_variants::InitialVariantsSection
                            locale=combination_locale.get_value()
                            form=Signal::derive(move || effective_form_resource.get().and_then(Result::ok).flatten())
                            busy=is_busy axes=initial_axes variants=initial_variants on_add=add_initial_variant
                            category=Signal::derive(move || primary_category_id.get())
                            on_shared_option_saved=Callback::new(move |()| effective_form_resource.refetch())

                        />
                    })}

                    {is_editing.then(|| view! { <Show when=move || loaded_product.get().and_then(|product| product.primary_category_id).unwrap_or_default() != primary_category_id.get()>
                        <p class="text-xs text-muted-foreground">"The category has unsaved changes. Save or discard them before editing persisted axes."</p>
                    </Show> })}

                    {is_editing.then(|| {
                        let variant_locale = locale.clone();
                        view! { {move || view! {
                            <ProductVariantsPanel
                                locale=variant_locale.clone()
                                product=loaded_product.get()
                                busy=is_busy
                                set_error=set_error_msg
                                update_request=variant_update_request
                                delete_request=variant_delete_request
                                can_delete_variants=true
                                blocked=Signal::derive(move || peer_write_conflict.get() || document_locked.get() || media_locked.get() || axes_locked.get() || variant_locked.get() || variant_mutation_locked.get() || loaded_product.get().and_then(|product| product.primary_category_id).unwrap_or_default() != primary_category_id.get())
                            />
                        }} }
                    })}

                    // Pricing Card
                    <div class="bg-card rounded-2xl border border-border p-5 shadow-sm space-y-4">
                        <h2 class="text-sm font-semibold text-foreground border-b border-border pb-2.5">
                            {if is_ru { "Вариант: SKU, остаток и базовые цены" } else { "Variant SKU, Stock & Base Prices" }}
                        </h2>
                        {is_editing.then(|| view! {
                            <div class="space-y-2 text-xs text-muted-foreground">
                                <p>{if is_ru { "Цены, SKU, штрихкод, профиль доставки и остаток сохраняются отдельной командой, не кнопками документа. Пустая цена не меняет базовые цены; для удаления цены в основной валюте используйте «Очистить основную цену»." }
                                    else { "Price, SKU, barcode, shipping profile and stock use a separate command, not document Save/Publish. An empty price leaves base prices unchanged; use Clear primary price to remove the primary-currency price." }}</p>
                                <p>{if is_ru { "Вариант: " } else { "Variant target: " }}
                                    <code>{move || variant_target_id.get().unwrap_or_else(|| "—".to_string())}</code>
                                </p>
                                <button type="button"
                                    class="h-9 px-3 rounded-xl border border-border text-foreground disabled:opacity-50"
                                    disabled=move || peer_write_conflict.get() || is_busy.get() || document_locked.get() || media_locked.get() || axes_locked.get() || variant_locked.get() || variant_mutation_locked.get() || variant_target_id.get().is_none()
                                    on:click=save_variant>
                                    {if is_ru { "Сохранить только этот вариант" } else { "Save only this variant" }}
                                </button>
                                <button type="button"
                                    class="h-9 px-3 rounded-xl border border-border text-foreground disabled:opacity-50"
                                    disabled=move || is_busy.get() || document_locked.get() || media_locked.get() || axes_locked.get() || variant_locked.get() || variant_mutation_locked.get() || variant_target_id.get().is_none()
                                    on:click=move |_| {
                                        set_amount.set(String::new());
                                        set_compare_at_amount.set(String::new());
                                        set_clear_primary_price.set(true);
                                    }>
                                    {if is_ru { "Очистить основную цену" } else { "Clear primary price" }}
                                </button>
                            </div>
                        })}
                        {is_editing.then(|| view! {
                            <div class="grid gap-2">
                                <Label r#for="product-variant-image">{if is_ru { "Фото варианта" } else { "Variant photo" }}</Label>
                                <div class="flex min-w-0 items-center gap-3">
                                    {move || variant_image_preview.get().map(|image| view! {
                                        <img src=image.url alt=image.alt_text.unwrap_or_default() class="size-12 shrink-0 rounded border border-border object-contain" />
                                    })}
                                    <Select id="product-variant-image" class="min-w-0"
                                        options=variant_image_options value=variant_image_id set_value=set_variant_image_id
                                        disabled=Signal::derive(move || peer_write_conflict.get() || is_busy.get() || media_refresh_required.get() || document_locked.get() || media_locked.get() || axes_locked.get() || variant_locked.get() || variant_mutation_locked.get() || variant_target_id.get().is_none()) />
                                </div>
                                <p class="text-xs text-muted-foreground">{if is_ru { "Выберите фото из галереи этого товара и сохраните только этот вариант." } else { "Choose a photo from this product’s gallery, then save only this variant." }}</p>
                            </div>
                        })}
                        <div class="grid grid-cols-1 sm:grid-cols-2 gap-4">
                            <div class="space-y-1.5">
                                <label class="text-xs font-medium text-foreground">
                                    {if is_ru { "Артикул (SKU)" } else { "SKU" }}
                                </label>
                                <input
                                    type="text"
                                    placeholder="SKU-1001"
                                    prop:value=move || sku.get()
                                    on:input=move |ev| set_sku.set(event_target_value(&ev))
                                    class="w-full text-xs rounded-xl border border-border bg-background px-3 py-2 text-foreground font-mono outline-none focus:border-primary"
                                />
                            </div>
                            <div class="space-y-1.5">
                                <label class="text-xs font-medium text-foreground">
                                    {if is_ru { "Штрихкод (Barcode)" } else { "Barcode" }}
                                </label>
                                <input
                                    type="text"
                                    placeholder="4600000000000"
                                    prop:value=move || barcode.get()
                                    on:input=move |ev| set_barcode.set(event_target_value(&ev))
                                    class="w-full text-xs rounded-xl border border-border bg-background px-3 py-2 text-foreground font-mono outline-none focus:border-primary"
                                />
                            </div>
                            {is_editing.then(|| view! {
                                <div class="space-y-1.5">
                                    <label class="text-xs font-medium text-foreground">
                                        {if is_ru { "Профиль доставки SKU" } else { "SKU Shipping Profile" }}
                                    </label>
                                    <input
                                        type="text"
                                        maxlength="100"
                                        placeholder=if is_ru { "Код профиля" } else { "Profile slug" }
                                        prop:value=move || variant_shipping_profile_slug.get()
                                        on:input=move |ev| set_variant_shipping_profile_slug.set(event_target_value(&ev))
                                        class="w-full text-xs rounded-xl border border-border bg-background px-3 py-2 text-foreground font-mono outline-none focus:border-primary"
                                    />
                                </div>
                            })}
                            <div class="space-y-1.5">
                                <label class="text-xs font-medium text-foreground">
                                    {if is_ru { "Количество на складе" } else { "Stock Quantity" }}
                                </label>
                                <input
                                    type="number"
                                    min="0"
                                    prop:value=move || inventory_quantity_text.get()
                                    on:input=move |ev| {
                                        let raw = event_target_value(&ev);
                                        set_inventory_quantity_text.set(raw.clone());
                                        let (quantity, valid) =
                                            crate::core::initial_catalog::inventory_input_state(
                                                inventory_quantity.get_untracked(),
                                                &raw,
                                            );
                                        set_inventory_quantity.set(quantity);
                                        set_inventory_quantity_valid.set(valid);
                                    }
                                    class="w-full text-xs rounded-xl border border-border bg-background px-3 py-2 text-foreground font-mono outline-none focus:border-primary"
                                />
                            </div>
                            <div class="space-y-1.5">
                                <label class="text-xs font-medium text-foreground">
                                    {if is_ru { "Политика списания" } else { "Inventory Policy" }}
                                </label>
                                <select
                                    prop:value=move || inventory_policy.get()
                                    on:change=move |ev| set_inventory_policy.set(event_target_value(&ev))
                                    class="w-full text-xs rounded-xl border border-border bg-background px-3 py-2 text-foreground outline-none focus:border-primary"
                                >
                                    <option value="deny">{if is_ru { "Запретить заказ при отсутствии" } else { "Deny when out of stock" }}</option>
                                    <option value="continue">{if is_ru { "Разрешить предзаказ" } else { "Allow backorders" }}</option>
                                </select>
                            </div>
                        </div>

                        <div class="grid grid-cols-1 sm:grid-cols-3 gap-4">
                            <div class="space-y-1.5">
                                <label class="text-xs font-medium text-foreground">
                                    {if is_ru { "Валюта" } else { "Currency" }}
                                </label>
                                <select
                                    prop:value=move || currency_code.get()
                                    on:change=move |ev| {
                                        let next_currency = event_target_value(&ev);
                                        if is_editing
                                            && let Some(variant) = loaded_product.get_untracked().and_then(|product| {
                                                let target_id = variant_target_id.get_untracked()?;
                                                product.variants.into_iter().find(|variant| variant.id == target_id)
                                            })
                                        {
                                            let (next_amount, next_compare_at) =
                                                variant_price_editor_fields_for_currency(&variant, &next_currency);
                                            set_amount.set(next_amount);
                                            set_compare_at_amount.set(next_compare_at);
                                        }
                                        set_currency_code.set(next_currency);
                                        set_clear_primary_price.set(false);
                                    }
                                    class="w-full text-xs rounded-xl border border-border bg-background px-3 py-2 text-foreground outline-none focus:border-primary"
                                >
                                    <option value="USD">"USD - US Dollar"</option>
                                    <option value="EUR">"EUR - Euro"</option>
                                    <option value="RUB">"RUB - Russian Ruble"</option>
                                </select>
                            </div>
                            <div class="space-y-1.5">
                                <label class="text-xs font-medium text-foreground">
                                    {if is_ru { "Цена продажи *" } else { "Price *" }}
                                </label>
                                <input
                                    type="number"
                                    step="0.01"
                                    placeholder="0.00"
                                    prop:value=move || amount.get()
                                    on:input=move |ev| {
                                        set_amount.set(event_target_value(&ev));
                                        set_clear_primary_price.set(false);
                                    }
                                    class="w-full text-xs rounded-xl border border-border bg-background px-3 py-2 text-foreground font-mono outline-none focus:border-primary font-bold"
                                />
                            </div>
                            <div class="space-y-1.5">
                                <label class="text-xs font-medium text-foreground">
                                    {if is_ru { "Старая цена (до скидки)" } else { "Compare-at Price" }}
                                </label>
                                <input
                                    type="number"
                                    step="0.01"
                                    placeholder="0.00"
                                    prop:value=move || compare_at_amount.get()
                                    on:input=move |ev| {
                                        set_compare_at_amount.set(event_target_value(&ev));
                                        set_clear_primary_price.set(false);
                                    }
                                    class="w-full text-xs rounded-xl border border-border bg-background px-3 py-2 text-foreground font-mono outline-none focus:border-primary"
                                />
                            </div>
                        </div>
                    </div>

                    {if !is_editing {
                        view! {
                            <p class="text-xs text-muted-foreground italic py-2">
                                {if is_ru { "Изображения можно будет добавить сразу после сохранения товара" } else { "Images can be added immediately after saving the product" }}
                            </p>
                        }.into_any()
                    } else { ().into_any() }}

                    // Product Relations & Merchandising Panel
                    {
                        let active_pid = if !is_new {
                            product_id.filter(|p| !p.is_empty())
                        } else {
                            None
                        };
                        let ui_loc = locale.clone();
                        let token_sig = token;
                        let tenant_sig = tenant;
                        move || {
                            if let Some(pid) = active_pid.as_ref() {
                                view! {
                                    <div class="bg-card rounded-2xl border border-border p-5 shadow-sm space-y-4">
                                        <rustok_product_relations_admin::ProductRelationsPanel
                                            locale=ui_loc.clone().unwrap_or_else(|| "en".to_string())
                                            product_id=pid.clone()
                                            token=token_sig
                                            tenant=tenant_sig
                                            busy=is_busy
                                            set_busy=set_is_busy
                                            set_error=set_error_msg
                                        />
                                    </div>
                                }.into_any()
                            } else {
                                view! { <div class="hidden" /> }.into_any()
                            }
                        }
                    }
                </div>

                // Right Column (Sidebar 1 col)
                <div class="flex flex-col gap-6">
                    // Status & Visibility Card
                    <div class="bg-card rounded-2xl border border-border p-5 shadow-sm space-y-4">
                        <h2 class="text-sm font-semibold text-foreground border-b border-border pb-2.5">
                            {if is_ru { "Статус и публикация" } else { "Status & Visibility" }}
                        </h2>
                        <div class="space-y-1.5">
                            <label class="text-xs font-medium text-foreground">
                                {if is_ru { "Текущий статус" } else { "Status" }}
                            </label>
                            <select
                                prop:value=move || status.get()
                                on:change=move |ev| set_status.set(event_target_value(&ev))
                                class="w-full text-xs rounded-xl border border-border bg-background px-3 py-2 text-foreground outline-none focus:border-primary"
                            >
                                <option value="DRAFT">{if is_ru { "Черновик (Draft)" } else { "Draft" }}</option>
                                <option value="ACTIVE">{if is_ru { "Активен (Active)" } else { "Active" }}</option>
                                <option value="ARCHIVED">{if is_ru { "В архиве (Archived)" } else { "Archived" }}</option>
                            </select>
                        </div>
                    </div>

                    // Categorization & Organization Card
                    <div class="bg-card rounded-2xl border border-border p-5 shadow-sm space-y-4">
                        <h2 class="text-sm font-semibold text-foreground border-b border-border pb-2.5">
                            {if is_ru { "Классификация" } else { "Organization" }}
                        </h2>

                        <div class="space-y-1.5">
                            <label class="text-xs font-medium text-foreground">
                                {if is_ru { "Основная категория" } else { "Primary Category" }}
                            </label>
                            <select
                                prop:value=move || primary_category_id.get()
                                on:change=move |ev| set_primary_category_id.set(event_target_value(&ev))
                                class="w-full text-xs rounded-xl border border-border bg-background px-3 py-2 text-foreground outline-none focus:border-primary"
                            >
                                <option value="">{if is_ru { "Без категории" } else { "Uncategorized" }}</option>
                                {move || categories_resource.get().and_then(Result::ok).map(|cats| {
                                    cats.into_iter().map(|c| {
                                        view! {
                                            <option value=c.id.clone()>
                                                {format!("{} ({})", c.name, c.slug)}
                                            </option>
                                        }
                                    }).collect_view()
                                }).unwrap_or_default()}
                            </select>
                            {move || {
                                match effective_form_resource.get() {
                                    Some(Ok(Some(form))) if !form.attributes.is_empty() => {
                                        view! {
                                            <div class="mt-2 p-2.5 rounded-xl border border-border bg-muted/20 space-y-1.5">
                                                <div class="flex items-center justify-between text-[11px] font-semibold text-foreground">
                                                    <span>{if is_ru { "Характеристики категории" } else { "Category Attributes" }}</span>
                                                    <span class="text-[10px] text-muted-foreground">{form.attributes.len()}</span>
                                                </div>
                                                <div class="flex flex-wrap gap-1">
                                                    {form.attributes.into_iter().map(|attr| {
                                                        let is_req = attr.is_required;
                                                        view! {
                                                            <span class="inline-flex items-center gap-1 px-1.5 py-0.5 rounded text-[10px] bg-background border border-border/70 text-foreground">
                                                                <span>{attr.label}</span>
                                                                <span class="text-[9px] font-mono text-muted-foreground">({attr.value_type})</span>
                                                                {if is_req {
                                                                    view! { <span class="text-rose-500 font-bold">"*"</span> }.into_any()
                                                                } else {
                                                                    ().into_any()
                                                                }}
                                                            </span>
                                                        }
                                                    }).collect_view()}
                                                </div>
                                            </div>
                                        }.into_any()
                                    }
                                    _ => ().into_any()
                                }
                            }}
                        </div>

                        <div class="md:col-span-2">
                            <ProductAttributeValuesSection
                                product_id=current_edit_id.clone()
                                locale=locale.clone()
                                effective_form=effective_form_resource
                                editor_state=attribute_editor_state
                                owner_busy=Signal::derive(move || peer_write_conflict.get() || is_busy.get() || document_locked.get() || axes_locked.get() || variant_locked.get())
                                owner_refresh_nonce=refresh_nonce
                                on_saved=Callback::new(move |_| set_refresh_nonce.update(|n| *n += 1))
                            />
                        </div>

                        <div class="space-y-1.5">
                            <label class="text-xs font-medium text-foreground">
                                {if is_ru { "Профиль доставки" } else { "Shipping Profile" }}
                            </label>
                            <select
                                prop:value=move || shipping_profile_slug.get()
                                on:change=move |ev| set_shipping_profile_slug.set(event_target_value(&ev))
                                class="w-full text-xs rounded-xl border border-border bg-background px-3 py-2 text-foreground outline-none focus:border-primary"
                            >
                                <option value="">{if is_ru { "Стандартный" } else { "Default Profile" }}</option>
                                {move || shipping_profiles_resource.get().and_then(Result::ok).map(|profs| {
                                    profs.into_iter().map(|p| {
                                        view! {
                                            <option value=p.slug.clone()>
                                                {p.name}
                                            </option>
                                        }
                                    }).collect_view()
                                }).unwrap_or_default()}
                            </select>
                        </div>

                        <div class="space-y-1.5">
                            <label class="text-xs font-medium text-foreground">
                                {if is_ru { "Вендор / Бренд" } else { "Vendor / Brand" }}
                            </label>
                            <input
                                type="text"
                                placeholder="Acme Inc."
                                prop:value=move || vendor.get()
                                on:input=move |ev| set_vendor.set(event_target_value(&ev))
                                class="w-full text-xs rounded-xl border border-border bg-background px-3 py-2 text-foreground outline-none focus:border-primary"
                            />
                        </div>

                        <div class="space-y-1.5">
                            <label class="text-xs font-medium text-foreground">
                                {if is_ru { "Теги (Tags)" } else { "Tags" }}
                            </label>
                            <div class="flex gap-1.5">
                                <input
                                    type="text"
                                    placeholder="new, sale, clothing"
                                    prop:value=move || tag_input.get()
                                    on:input=move |ev| set_tag_input.set(event_target_value(&ev))
                                    class="w-full text-xs rounded-xl border border-border bg-background px-3 py-2 text-foreground outline-none focus:border-primary"
                                />
                                <button
                                    type="button"
                                    class="px-3 rounded-xl bg-secondary text-secondary-foreground text-xs hover:bg-accent"
                                    on:click=on_add_tag
                                >
                                    "+"
                                </button>
                            </div>
                            <div class="flex flex-wrap gap-1.5 mt-2">
                                {move || tags.get().into_iter().map(|tag| {
                                    let tag_cloned = tag.clone();
                                    view! {
                                        <span class="inline-flex items-center gap-1 px-2 py-0.5 rounded-full text-xs bg-secondary text-secondary-foreground border border-border">
                                            <span>{tag.clone()}</span>
                                            <button
                                                type="button"
                                                class="text-muted-foreground hover:text-foreground text-[10px]"
                                                on:click=move |_| on_remove_tag(tag_cloned.clone())
                                            >
                                                "✕"
                                            </button>
                                        </span>
                                    }
                                }).collect_view()}
                            </div>
                        </div>
                    </div>

                    // SEO & Meta Preview Card
                    <div class="bg-card rounded-2xl border border-border p-5 shadow-sm space-y-4">
                        <h2 class="text-sm font-semibold text-foreground border-b border-border pb-2.5">
                            {if is_ru { "Поисковая оптимизация (SEO)" } else { "SEO & Search Preview" }}
                        </h2>

                        <div class="space-y-1.5">
                            <label class="text-xs font-medium text-foreground">
                                {if is_ru { "Meta заголовок" } else { "Meta Title" }}
                            </label>
                            <input
                                type="text"
                                placeholder=move || title.get()
                                prop:value=move || meta_title.get()
                                on:input=move |ev| set_meta_title.set(event_target_value(&ev))
                                class="w-full text-xs rounded-xl border border-border bg-background px-3 py-2 text-foreground outline-none focus:border-primary"
                            />
                        </div>

                        <div class="space-y-1.5">
                            <label class="text-xs font-medium text-foreground">
                                {if is_ru { "Meta описание" } else { "Meta Description" }}
                            </label>
                            <textarea
                                rows="3"
                                placeholder=move || description.get()
                                prop:value=move || meta_description.get()
                                on:input=move |ev| set_meta_description.set(event_target_value(&ev))
                                class="w-full text-xs rounded-xl border border-border bg-background px-3 py-2 text-foreground outline-none focus:border-primary resize-y"
                            />
                        </div>

                        // SERP Preview Box
                        <div class="rounded-xl border border-border/70 bg-background/50 p-3 space-y-1">
                            <div class="text-[11px] text-emerald-600 dark:text-emerald-400 font-mono truncate">
                                {move || {
                                    let h = handle.get();
                                    format!("https://store.domain/products/{}", if h.is_empty() { "slug" } else { &h })
                                }}
                            </div>
                            <div class="text-xs font-semibold text-blue-600 dark:text-blue-400 truncate">
                                {move || {
                                    let mt = meta_title.get();
                                    if !mt.is_empty() {
                                        mt
                                    } else {
                                        let t = title.get();
                                        if t.is_empty() { "Product Title | Store".to_string() } else { t }
                                    }
                                }}
                            </div>
                            <div class="text-[11px] text-muted-foreground line-clamp-2">
                                {move || {
                                    let md = meta_description.get();
                                    if !md.is_empty() {
                                        md
                                    } else {
                                        let d = description.get();
                                        if d.is_empty() { "Product description will appear in search results.".to_string() } else { d }
                                    }
                                }}
                            </div>
                        </div>
                    </div>
                </div>
            </div>
            </fieldset>
        </div>
    }
}

#[cfg(test)]
mod variant_membership_revision_tests {
    use super::next_product_revision_after_variant_delete;

    #[test]
    fn confirmed_variant_deletion_advances_the_local_product_revision_once() {
        assert_eq!(next_product_revision_after_variant_delete(7), Some(8));
    }

    #[test]
    fn product_revision_overflow_does_not_wrap_or_saturate() {
        assert_eq!(next_product_revision_after_variant_delete(i32::MAX), None);
    }
}
