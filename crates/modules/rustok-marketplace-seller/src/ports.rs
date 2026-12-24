//! Native Seller adapter for the public owner contracts.
use async_trait::async_trait;
use rustok_api::{PortCallPolicy, PortContext, PortError, PortErrorKind};
use uuid::Uuid;

use crate::dto::*;
use crate::error::MarketplaceSellerError;
use crate::receipted_commands::MemberIdentity;
pub use rustok_marketplace_seller_ports::ports::*;

#[async_trait]
impl MarketplaceSellerReadPort for crate::MarketplaceSellerService {
    async fn read_seller(
        &self,
        context: PortContext,
        request: ReadMarketplaceSellerRequest,
    ) -> Result<MarketplaceSellerResponse, PortError> {
        context.require_policy(PortCallPolicy::read())?;
        if request.seller_id.is_nil() {
            return Err(PortError::validation(
                "marketplace_seller.seller_id_invalid",
                "seller_id must not be nil",
            ));
        }
        self.get_seller(
            parse_tenant_id(&context)?,
            request.seller_id,
            context.locale.as_str(),
        )
        .await
        .map_err(map_owner_error)
    }

    async fn list_sellers(
        &self,
        context: PortContext,
        request: ListMarketplaceSellersInput,
    ) -> Result<MarketplaceSellerListResponse, PortError> {
        context.require_policy(PortCallPolicy::read())?;
        let (items, total) = self
            .list_sellers(parse_tenant_id(&context)?, context.locale.as_str(), request)
            .await
            .map_err(map_owner_error)?;
        Ok(MarketplaceSellerListResponse { items, total })
    }

    async fn read_membership(
        &self,
        context: PortContext,
        request: ReadMarketplaceSellerMembershipRequest,
    ) -> Result<MarketplaceSellerMemberResponse, PortError> {
        context.require_policy(PortCallPolicy::read())?;
        if request.seller_id.is_nil() || request.user_id.is_nil() {
            return Err(PortError::validation(
                "marketplace_seller.membership_id_invalid",
                "seller_id and user_id must not be nil",
            ));
        }
        self.get_membership(
            parse_tenant_id(&context)?,
            request.seller_id,
            request.user_id,
        )
        .await
        .map_err(map_owner_error)
    }

    async fn list_members(
        &self,
        context: PortContext,
        request: ListMarketplaceSellerMembersRequest,
    ) -> Result<Vec<MarketplaceSellerMemberResponse>, PortError> {
        context.require_policy(PortCallPolicy::read())?;
        if request.seller_id.is_nil() {
            return Err(PortError::validation(
                "marketplace_seller.seller_id_invalid",
                "seller_id must not be nil",
            ));
        }
        self.list_members(parse_tenant_id(&context)?, request.seller_id)
            .await
            .map_err(map_owner_error)
    }

    async fn list_seller_events(
        &self,
        context: PortContext,
        request: ListMarketplaceSellerEventsRequest,
    ) -> Result<Vec<MarketplaceSellerEventResponse>, PortError> {
        context.require_policy(PortCallPolicy::read())?;
        if request.seller_id.is_nil() {
            return Err(PortError::validation(
                "marketplace_seller.seller_id_invalid",
                "seller_id must not be nil",
            ));
        }
        self.list_events(parse_tenant_id(&context)?, request.seller_id, request.limit)
            .await
            .map_err(map_owner_error)
    }
}

#[async_trait]
impl MarketplaceSellerCommandPort for crate::MarketplaceSellerService {
    async fn create_seller(
        &self,
        context: PortContext,
        request: CreateMarketplaceSellerInput,
    ) -> Result<MarketplaceSellerResponse, PortError> {
        context.require_policy(PortCallPolicy::write())?;
        if request.owner_user_id.is_nil() {
            return Err(PortError::validation(
                "marketplace_seller.owner_user_id_invalid",
                "owner_user_id must not be nil",
            ));
        }
        self.create_seller_with_receipt(
            parse_tenant_id(&context)?,
            parse_actor_id(&context)?,
            parse_idempotency_key(&context)?,
            context.locale.as_str(),
            request,
        )
        .await
        .map_err(map_owner_error)
    }

    async fn update_seller_profile(
        &self,
        context: PortContext,
        request: UpdateMarketplaceSellerProfileRequest,
    ) -> Result<MarketplaceSellerResponse, PortError> {
        context.require_policy(PortCallPolicy::write())?;
        if request.seller_id.is_nil() {
            return Err(PortError::validation(
                "marketplace_seller.seller_id_invalid",
                "seller_id must not be nil",
            ));
        }
        self.update_profile_with_receipt(
            parse_tenant_id(&context)?,
            parse_actor_id(&context)?,
            parse_idempotency_key(&context)?,
            context.locale.as_str(),
            request.seller_id,
            request.input,
        )
        .await
        .map_err(map_owner_error)
    }

    async fn submit_seller_onboarding(
        &self,
        context: PortContext,
        request: SubmitMarketplaceSellerOnboardingRequest,
    ) -> Result<MarketplaceSellerResponse, PortError> {
        context.require_policy(PortCallPolicy::write())?;
        if request.seller_id.is_nil() {
            return Err(PortError::validation(
                "marketplace_seller.seller_id_invalid",
                "seller_id must not be nil",
            ));
        }
        self.submit_onboarding_with_receipt(
            parse_tenant_id(&context)?,
            parse_actor_id(&context)?,
            parse_idempotency_key(&context)?,
            context.locale.as_str(),
            request.seller_id,
            request.input,
        )
        .await
        .map_err(map_owner_error)
    }

    async fn review_seller_onboarding(
        &self,
        context: PortContext,
        request: ReviewMarketplaceSellerOnboardingRequest,
    ) -> Result<MarketplaceSellerResponse, PortError> {
        context.require_policy(PortCallPolicy::write())?;
        if request.seller_id.is_nil() {
            return Err(PortError::validation(
                "marketplace_seller.seller_id_invalid",
                "seller_id must not be nil",
            ));
        }
        self.review_onboarding_with_receipt(
            parse_tenant_id(&context)?,
            parse_actor_id(&context)?,
            parse_idempotency_key(&context)?,
            context.locale.as_str(),
            request.seller_id,
            request.input,
        )
        .await
        .map_err(map_owner_error)
    }

    async fn suspend_seller(
        &self,
        context: PortContext,
        request: SuspendMarketplaceSellerRequest,
    ) -> Result<MarketplaceSellerResponse, PortError> {
        context.require_policy(PortCallPolicy::write())?;
        if request.seller_id.is_nil() {
            return Err(PortError::validation(
                "marketplace_seller.seller_id_invalid",
                "seller_id must not be nil",
            ));
        }
        self.suspend_seller_with_receipt(
            parse_tenant_id(&context)?,
            parse_actor_id(&context)?,
            parse_idempotency_key(&context)?,
            context.locale.as_str(),
            request.seller_id,
            request.input,
        )
        .await
        .map_err(map_owner_error)
    }

    async fn reactivate_seller(
        &self,
        context: PortContext,
        request: ReactivateMarketplaceSellerRequest,
    ) -> Result<MarketplaceSellerResponse, PortError> {
        context.require_policy(PortCallPolicy::write())?;
        if request.seller_id.is_nil() {
            return Err(PortError::validation(
                "marketplace_seller.seller_id_invalid",
                "seller_id must not be nil",
            ));
        }
        self.reactivate_seller_with_receipt(
            parse_tenant_id(&context)?,
            parse_actor_id(&context)?,
            parse_idempotency_key(&context)?,
            context.locale.as_str(),
            request.seller_id,
        )
        .await
        .map_err(map_owner_error)
    }

    async fn add_seller_member(
        &self,
        context: PortContext,
        request: AddMarketplaceSellerMemberRequest,
    ) -> Result<MarketplaceSellerMemberResponse, PortError> {
        context.require_policy(PortCallPolicy::write())?;
        if request.seller_id.is_nil() || request.input.user_id.is_nil() {
            return Err(PortError::validation(
                "marketplace_seller.member_identity_invalid",
                "seller_id and user_id must not be nil",
            ));
        }
        self.add_member_with_receipt(
            parse_tenant_id(&context)?,
            parse_actor_id(&context)?,
            parse_idempotency_key(&context)?,
            context.locale.as_str(),
            request.seller_id,
            request.input,
        )
        .await
        .map_err(map_owner_error)
    }

    async fn update_seller_member(
        &self,
        context: PortContext,
        request: UpdateMarketplaceSellerMemberRequest,
    ) -> Result<MarketplaceSellerMemberResponse, PortError> {
        context.require_policy(PortCallPolicy::write())?;
        if request.seller_id.is_nil() || request.member_id.is_nil() {
            return Err(PortError::validation(
                "marketplace_seller.member_identity_invalid",
                "seller_id and member_id must not be nil",
            ));
        }
        self.update_member_with_receipt(
            parse_tenant_id(&context)?,
            parse_actor_id(&context)?,
            parse_idempotency_key(&context)?,
            context.locale.as_str(),
            MemberIdentity {
                seller_id: request.seller_id,
                member_id: request.member_id,
            },
            request.input,
        )
        .await
        .map_err(map_owner_error)
    }
}

fn parse_tenant_id(context: &PortContext) -> Result<Uuid, PortError> {
    let id = Uuid::parse_str(context.tenant_id.as_str()).map_err(|_| {
        PortError::validation(
            "marketplace_seller.tenant_id_invalid",
            "PortContext.tenant_id must be a UUID for marketplace seller ports",
        )
    })?;
    if id.is_nil() {
        return Err(PortError::validation(
            "marketplace_seller.tenant_id_invalid",
            "PortContext.tenant_id must not be nil for marketplace seller ports",
        ));
    }
    Ok(id)
}

fn parse_actor_id(context: &PortContext) -> Result<Uuid, PortError> {
    let id = Uuid::parse_str(context.actor.id.as_str()).map_err(|_| {
        PortError::validation(
            "marketplace_seller.actor_id_invalid",
            "write PortContext.actor.id must be a UUID for marketplace seller audit",
        )
    })?;
    if id.is_nil() {
        return Err(PortError::validation(
            "marketplace_seller.actor_id_invalid",
            "write PortContext.actor.id must not be nil for marketplace seller audit",
        ));
    }
    Ok(id)
}

fn parse_idempotency_key(context: &PortContext) -> Result<String, PortError> {
    context
        .idempotency_key
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .ok_or_else(|| {
            PortError::validation(
                "marketplace_seller.idempotency_key_required",
                "write marketplace seller ports require an idempotency key",
            )
        })
}

fn map_owner_error(error: MarketplaceSellerError) -> PortError {
    match error {
        MarketplaceSellerError::SellerNotFound(id) => PortError::not_found(
            "marketplace_seller.seller_not_found",
            format!("marketplace seller {id} not found"),
        ),
        MarketplaceSellerError::MemberNotFound(id) => PortError::not_found(
            "marketplace_seller.member_not_found",
            format!("marketplace seller member {id} not found"),
        ),
        MarketplaceSellerError::MembershipNotFound { seller_id, user_id } => PortError::not_found(
            "marketplace_seller.membership_not_found",
            format!("membership for user {user_id} in seller {seller_id} not found"),
        ),
        MarketplaceSellerError::DuplicateHandle(handle) => PortError::conflict(
            "marketplace_seller.handle_conflict",
            format!("marketplace seller handle `{handle}` is already in use"),
        ),
        MarketplaceSellerError::DuplicateMembership { seller_id, user_id } => PortError::conflict(
            "marketplace_seller.membership_conflict",
            format!("user {user_id} is already a member of seller {seller_id}"),
        ),
        MarketplaceSellerError::IdempotencyConflict(_) => PortError::conflict(
            "marketplace_seller.idempotency_conflict",
            "marketplace seller idempotency key is already bound to another command",
        ),
        MarketplaceSellerError::CommandReceiptCorrupt(_) => PortError::invariant_violation(
            "marketplace_seller.command_receipt_corrupt",
            "marketplace seller command receipt requires operator review",
        ),
        MarketplaceSellerError::InvalidTransition { from, to } => PortError::conflict(
            "marketplace_seller.lifecycle_conflict",
            format!("marketplace seller transition from `{from}` to `{to}` is not allowed"),
        ),
        MarketplaceSellerError::Validation(message)
            if message.starts_with(crate::service::MISSING_TRANSLATION_PREFIX) =>
        {
            PortError::invariant_violation(
                "marketplace_seller.translation_missing",
                "marketplace seller translation is missing for the effective locale",
            )
        }
        MarketplaceSellerError::Validation(message) => {
            PortError::validation("marketplace_seller.validation", message)
        }
        MarketplaceSellerError::Database(_) => PortError::new(
            PortErrorKind::Unavailable,
            "marketplace_seller.storage_unavailable",
            "marketplace seller storage is temporarily unavailable",
            true,
        ),
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use rustok_api::{PortActor, PortErrorKind};

    use super::*;
    use crate::dto::MarketplaceSellerMemberRole;

    #[test]
    fn read_and_write_policies_are_explicit() {
        let base = PortContext::new(
            Uuid::nil().to_string(),
            PortActor::user(Uuid::nil().to_string()),
            "en",
            "marketplace-seller-contract",
        );
        assert_eq!(
            base.require_policy(PortCallPolicy::read())
                .unwrap_err()
                .kind,
            PortErrorKind::Timeout
        );
        let read = base.clone().with_deadline(Duration::from_secs(3));
        assert!(read.require_policy(PortCallPolicy::read()).is_ok());
        assert_eq!(
            read.require_policy(PortCallPolicy::write())
                .unwrap_err()
                .code,
            "port.idempotency_key_required"
        );
        assert!(
            read.with_idempotency_key("marketplace-seller-command")
                .require_policy(PortCallPolicy::write())
                .is_ok()
        );
    }

    #[test]
    fn parse_tenant_id_rejects_nil_and_invalid() {
        let nil_context = PortContext::new(
            Uuid::nil().to_string(),
            PortActor::user(Uuid::new_v4().to_string()),
            "en",
            "contract",
        );
        let err = parse_tenant_id(&nil_context).unwrap_err();
        assert_eq!(err.code, "marketplace_seller.tenant_id_invalid");

        let invalid_context = PortContext::new(
            "not-a-uuid",
            PortActor::user(Uuid::new_v4().to_string()),
            "en",
            "contract",
        );
        let err2 = parse_tenant_id(&invalid_context).unwrap_err();
        assert_eq!(err2.code, "marketplace_seller.tenant_id_invalid");

        let valid_id = Uuid::new_v4();
        let valid_context = PortContext::new(
            valid_id.to_string(),
            PortActor::user(Uuid::new_v4().to_string()),
            "en",
            "contract",
        );
        assert_eq!(parse_tenant_id(&valid_context).unwrap(), valid_id);
    }

    #[test]
    fn parse_actor_id_rejects_nil_and_invalid() {
        let nil_context = PortContext::new(
            Uuid::new_v4().to_string(),
            PortActor::user(Uuid::nil().to_string()),
            "en",
            "contract",
        );
        let err = parse_actor_id(&nil_context).unwrap_err();
        assert_eq!(err.code, "marketplace_seller.actor_id_invalid");

        let invalid_context = PortContext::new(
            Uuid::new_v4().to_string(),
            PortActor::user("bad-actor"),
            "en",
            "contract",
        );
        let err2 = parse_actor_id(&invalid_context).unwrap_err();
        assert_eq!(err2.code, "marketplace_seller.actor_id_invalid");

        let valid_id = Uuid::new_v4();
        let valid_context = PortContext::new(
            Uuid::new_v4().to_string(),
            PortActor::user(valid_id.to_string()),
            "en",
            "contract",
        );
        assert_eq!(parse_actor_id(&valid_context).unwrap(), valid_id);
    }

    #[test]
    fn parse_idempotency_key_requires_non_empty() {
        let base = PortContext::new(
            Uuid::new_v4().to_string(),
            PortActor::user(Uuid::new_v4().to_string()),
            "en",
            "contract",
        );
        let err = parse_idempotency_key(&base).unwrap_err();
        assert_eq!(err.code, "marketplace_seller.idempotency_key_required");

        let whitespace = base.clone().with_idempotency_key("   ");
        let err2 = parse_idempotency_key(&whitespace).unwrap_err();
        assert_eq!(err2.code, "marketplace_seller.idempotency_key_required");

        let valid = base.with_idempotency_key("key-123");
        assert_eq!(parse_idempotency_key(&valid).unwrap(), "key-123");
    }

    #[test]
    fn nil_uuid_inputs_are_rejected() {
        let nil_id = Uuid::nil();

        let read_seller = ReadMarketplaceSellerRequest { seller_id: nil_id };
        assert!(read_seller.seller_id.is_nil());

        let read_membership = ReadMarketplaceSellerMembershipRequest {
            seller_id: nil_id,
            user_id: nil_id,
        };
        assert!(read_membership.seller_id.is_nil());
        assert!(read_membership.user_id.is_nil());

        let list_members = ListMarketplaceSellerMembersRequest { seller_id: nil_id };
        assert!(list_members.seller_id.is_nil());

        let list_events = ListMarketplaceSellerEventsRequest {
            seller_id: nil_id,
            limit: 10,
        };
        assert!(list_events.seller_id.is_nil());

        let create_seller = CreateMarketplaceSellerInput {
            handle: "test-seller".to_string(),
            display_name: "Test Seller".to_string(),
            legal_name: None,
            owner_user_id: nil_id,
            metadata: serde_json::json!({}),
        };
        assert!(create_seller.owner_user_id.is_nil());

        let add_member = AddMarketplaceSellerMemberRequest {
            seller_id: nil_id,
            input: AddMarketplaceSellerMemberInput {
                user_id: nil_id,
                role: MarketplaceSellerMemberRole::Member,
                metadata: serde_json::json!({}),
            },
        };
        assert!(add_member.seller_id.is_nil());
        assert!(add_member.input.user_id.is_nil());

        let update_member = UpdateMarketplaceSellerMemberRequest {
            seller_id: nil_id,
            member_id: nil_id,
            input: UpdateMarketplaceSellerMemberInput {
                role: None,
                status: None,
                metadata: None,
            },
        };
        assert!(update_member.seller_id.is_nil());
        assert!(update_member.member_id.is_nil());
    }
}
