/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

//! # RusToK Accounting
//!
//! Canonical platform owner of universal double-entry bookkeeping, Chart of Accounts,
//! balanced journal transactions, posting rules, and relational subconto analytics across RusToK.

#![deny(clippy::float_arithmetic)]

#[cfg(feature = "server")]
pub mod controllers;
#[cfg(feature = "server")]
pub mod domain;
#[cfg(feature = "server")]
pub mod dto;
#[cfg(feature = "server")]
pub mod error;
#[cfg(feature = "server")]
pub mod events;
#[cfg(feature = "server")]
pub mod graphql;
#[cfg(feature = "migrations")]
pub mod migrations;
#[cfg(feature = "server")]
pub mod module;
#[cfg(feature = "server")]
pub mod ports;
#[cfg(feature = "server")]
mod services;

#[cfg(test)]
#[cfg(feature = "server")]
mod tests;

#[cfg(feature = "server")]
pub use domain::{
    AccountDefinition, AccountType, PostingDirection, PostingRule, standard_accounts,
    validate_transaction_balance,
};
#[cfg(feature = "server")]
pub use dto::{
    AccountResponse, CreateAccountInput, JournalListQuery, JournalPage, JournalPostingItem,
    JournalPostingResponse, JournalSummary, JournalTransactionResponse,
    PostJournalTransactionInput, TrialBalanceLine, TrialBalanceQuery, TrialBalanceResponse,
};
#[cfg(feature = "server")]
pub use error::{AccountingError, AccountingResult};
#[cfg(feature = "server")]
pub use events::{
    ACCOUNTING_EVENT_ACCOUNT_CREATED, ACCOUNTING_EVENT_ACCOUNT_UPDATED,
    ACCOUNTING_EVENT_TRANSACTION_POSTED, AccountCreatedEvent, AccountUpdatedEvent,
    JournalTransactionPostedEvent,
};
#[cfg(feature = "server")]
pub use module::AccountingModule;
#[cfg(feature = "server")]
pub use ports::{
    AccountingBalanceReadPort, AccountingJournalPort, AccountingJournalReadPort,
    AccountingJournalRuntime,
};
pub use rustok_accounting_ports::{
    AccountingDocumentPostingPort, LINKED_CHARGEBACK_OPERATION, LINKED_REFUND_OPERATION,
    LinkedChargebackRequest, LinkedRefundRequest, LinkedSettlementRequest, PostingRuleAmount,
    PostingRuleRequest, SETTLEMENT_MARKETPLACE_FEE_RULE, SETTLEMENT_NET_RULE,
    SETTLEMENT_PROVIDER_FEE_RULE,
};
#[cfg(feature = "server")]
pub use services::document_fields::in_process_document_annotations_port;
#[cfg(feature = "server")]
pub use services::{
    AccountingJournalService, in_process_accounting_journal_runtime,
    in_process_document_posting_port,
};
