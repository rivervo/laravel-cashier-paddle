//! The events Cashier dispatches while handling Paddle's webhooks.
//!
//! The events that carry the billable model are generic over its type, so a listener names the
//! model it bills, such as `Event<SubscriptionCreated<User>>`.

use laravel::event::Event;
use serde_json::Value;

use crate::models::{Customer, Subscription, Transaction};

/// A webhook arrived from Paddle, before Cashier handles it.
#[derive(Debug, Clone, Event)]
pub struct WebhookReceived {
    /// The webhook's JSON payload.
    pub payload: Value,
}

/// Cashier handled a webhook from Paddle.
#[derive(Debug, Clone, Event)]
pub struct WebhookHandled {
    /// The webhook's JSON payload.
    pub payload: Value,
}

/// Paddle updated a customer, and Cashier updated its `customers` row.
#[derive(Debug, Clone, Event)]
pub struct CustomerUpdated<B> {
    /// The billable model the customer belongs to.
    pub billable: B,
    /// The updated customer.
    pub customer: Customer,
    /// The webhook's JSON payload.
    pub payload: Value,
}

/// A transaction completed, and Cashier stored it.
#[derive(Debug, Clone, Event)]
pub struct TransactionCompleted<B> {
    /// The billable model the transaction belongs to.
    pub billable: B,
    /// The stored transaction.
    pub transaction: Transaction,
    /// The webhook's JSON payload.
    pub payload: Value,
}

/// Paddle updated a transaction, and Cashier updated its `transactions` row.
#[derive(Debug, Clone, Event)]
pub struct TransactionUpdated<B> {
    /// The billable model the transaction belongs to.
    pub billable: B,
    /// The updated transaction.
    pub transaction: Transaction,
    /// The webhook's JSON payload.
    pub payload: Value,
}

/// A subscription was created, and Cashier stored it with its items.
#[derive(Debug, Clone, Event)]
pub struct SubscriptionCreated<B> {
    /// The billable model the subscription belongs to.
    pub billable: B,
    /// The stored subscription, with its items.
    pub subscription: Subscription,
    /// The webhook's JSON payload.
    pub payload: Value,
}

/// Paddle updated a subscription, and Cashier updated it and its items.
#[derive(Debug, Clone, Event)]
pub struct SubscriptionUpdated {
    /// The updated subscription.
    pub subscription: Subscription,
    /// The webhook's JSON payload.
    pub payload: Value,
}

/// A subscription was paused.
#[derive(Debug, Clone, Event)]
pub struct SubscriptionPaused {
    /// The paused subscription.
    pub subscription: Subscription,
    /// The webhook's JSON payload.
    pub payload: Value,
}

/// A subscription was canceled.
#[derive(Debug, Clone, Event)]
pub struct SubscriptionCanceled {
    /// The canceled subscription.
    pub subscription: Subscription,
    /// The webhook's JSON payload.
    pub payload: Value,
}
