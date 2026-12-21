//! Server-side Rust client for the Dominaite merchant API.
//!
//! One call from your backend opens a hosted checkout session; a two-line script
//! tag renders the payment widget on your page. Card details go straight from
//! your customer's browser into the widget. They never touch your server or this
//! crate, which keeps your PCI scope minimal (SAQ A).
//!
//! Keep your API secret on the server. Never ship it to a browser, never commit
//! it, never log it.
//!
//! ```no_run
//! use dominaite::{CheckoutSessionRequest, Client, IdempotencyKey};
//!
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! let client = Client::builder(
//!     std::env::var("DOMINAITE_KEY_ID")?,
//!     std::env::var("DOMINAITE_SECRET")?,
//! )
//! // Required: dominaite::SANDBOX_BASE_URL or dominaite::PRODUCTION_BASE_URL.
//! .base_url(std::env::var("DOMINAITE_BASE_URL")?)
//! .build()?;
//!
//! // Verify credentials and clock before minting anything.
//! client.ping()?;
//!
//! // Derived from the order, so a reload replays this session instead of
//! // opening a second one. The scope keeps your deployments apart.
//! let key = IdempotencyKey::for_order("shop-a1b2c3d4", "order-1042", 2500, "EUR")?;
//! let session = client.create_checkout_session(
//!     &CheckoutSessionRequest::new(2500, "EUR", "order-1042", key), // 2500 = 25.00 EUR
//! )?;
//! // Hand session.cashier_key and session.cashier_token to the embed snippet.
//! # Ok(())
//! # }
//! ```
//!
//! Amounts are always integers in MINOR units; [`to_minor_units`] converts a
//! decimal string by the currency's ISO 4217 exponent. Errors are typed: see
//! [`Error`].

#![forbid(unsafe_code)]
#![warn(missing_docs)]
// Every error keeps its raw body and request id inline, so callers can match on
// plain fields. The copy costs far less than the network call that made it.
#![allow(clippy::result_large_err)]

mod client;
mod error;
mod idempotency;
mod money;
mod signing;
mod types;
mod webhooks;

pub use client::{
    Client, ClientBuilder, RetryOptions, AGREEMENTS_PATH, INTEGRATION_CONTRACT_PATH, PAYMENTS_PATH,
    PAYMENT_METHODS_PATH, PING_PATH, PLANS_PATH, PRODUCTION_BASE_URL, SANDBOX_BASE_URL,
    SESSIONS_PATH, TERMINAL_PAYMENTS_PATH, TRANSACTIONS_PATH, VERSION, WEBHOOKS_PATH,
};
pub use error::{
    auth_error_code, charge_error_code, rate_limit_error_code, recurring_error_code,
    refund_error_code, revoke_error_code, session_error_code, terminal_payment_error_code,
    transient_error_code, validation_error_code, versioning_error_code, webhook_error_code, Error,
    Result,
};
pub use idempotency::IdempotencyKey;
pub use money::{currency_exponent, to_minor_units};
pub use signing::{sha256_hex, sign_request, SignRequest};
pub use types::{
    agreement_status, charge_outcome, charge_status, decline_class, event_type, interval_unit,
    past_due_reason, payment_method, plan_status, refund_failure_code, refund_status,
    retired_reason, status, stored_payment_method_status, terminal_payment_status,
    transaction_type, wallet_type, webhook_endpoint_status, Agreement, AgreementRequest,
    AgreementSummary, ChargeRequest, CheckoutSession, CheckoutSessionRequest, CheckoutStatus,
    Consent, ConsentRecord, Customer, Integration, IntegrationContract, PaymentMethodCharge, Ping,
    Plan, PlanRequest, PlanUpdate, Refund, RefundList, RefundRequest, SkipPayerField,
    StoredPaymentMethod, TerminalPayment, TerminalPaymentRequest, TerminalPaymentResult,
    TerminalPaymentTransaction, Transaction, TransactionListParams, TransactionPage,
    WaitForTerminalPaymentOptions, WebhookEndpoint, WebhookEndpointRequest,
};
pub use webhooks::{
    verify_webhook, AgreementEventData, ChargeEventData, ChargeEventPaymentMethod,
    PaymentEventData, PaymentEventTerminalPayment, WebhookError, WebhookEvent,
    DEFAULT_TOLERANCE_SECS,
};
