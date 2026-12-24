use laravel::db::{Builder, Condition};
use laravel::http::Method;
use laravel::http::Redirect;
use laravel::model::{HasMany, model};
use laravel::time::{Dates, Timestamp};
use serde_json::{Map, Value, json};

use crate::billable::{Billable, billable_type, find_billable};
use crate::cashier::{Cashier, merge};
use crate::config;
use crate::error::CashierError;
use crate::items::IntoItems;
use crate::models::{SubscriptionItem, Transaction};
use crate::payment::Payment;
use crate::time;

/// A Paddle subscription of one of the application's billable models.
#[model]
pub struct Subscription {
    pub id: i64,
    /// The morph name of the billable model, such as `user`.
    pub billable_type: String,
    pub billable_id: i64,
    /// The subscription's type, such as `default`, which `custom_data.subscription_type` sets.
    pub r#type: String,
    pub paddle_id: String,
    pub status: String,
    pub trial_ends_at: Option<Timestamp>,
    pub paused_at: Option<Timestamp>,
    pub ends_at: Option<Timestamp>,
    /// When the newest `subscription.*` webhook applied to the subscription occurred, its
    /// `occurred_at`. An older webhook that arrives later, such as a retry, is skipped.
    pub last_event_at: Option<Timestamp>,
    pub created_at: Option<Timestamp>,
    pub updated_at: Option<Timestamp>,

    #[has_many]
    pub items: HasMany<SubscriptionItem>,
}

/// How Paddle bills for a change to a subscription.
///
/// See <https://developer.paddle.com/concepts/subscriptions/proration>.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ProrationBehavior {
    /// The prorated amount on the next renewal. The default.
    #[default]
    ProratedNextBillingPeriod,
    /// The full amount on the next renewal.
    FullNextBillingPeriod,
    /// The prorated amount now.
    ProratedImmediately,
    /// The full amount now.
    FullImmediately,
    /// Neither the prorated nor the full amount.
    DoNotBill,
}

impl ProrationBehavior {
    /// Returns the value of Paddle's `proration_billing_mode`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ProratedNextBillingPeriod => "prorated_next_billing_period",
            Self::FullNextBillingPeriod => "full_next_billing_period",
            Self::ProratedImmediately => "prorated_immediately",
            Self::FullImmediately => "full_immediately",
            Self::DoNotBill => "do_not_bill",
        }
    }
}

impl Subscription {
    pub const STATUS_ACTIVE: &'static str = "active";
    pub const STATUS_TRIALING: &'static str = "trialing";
    pub const STATUS_PAST_DUE: &'static str = "past_due";
    pub const STATUS_PAUSED: &'static str = "paused";
    pub const STATUS_CANCELED: &'static str = "canceled";

    pub const INTERVAL_DAY: &'static str = "day";
    pub const INTERVAL_WEEK: &'static str = "week";
    pub const INTERVAL_MONTH: &'static str = "month";
    pub const INTERVAL_YEAR: &'static str = "year";

    pub const DEFAULT_TYPE: &'static str = "default";

    /// Loads the billable model this subscription belongs to.
    pub async fn billable<B: Billable>(&self) -> laravel::Result<Option<B>> {
        if self.billable_type != billable_type::<B>() {
            return Ok(None);
        }

        find_billable::<B>(self.billable_id).await
    }

    /// Finds the subscription's item for `price`, or fails with a `404` `ModelNotFound` error.
    pub async fn find_item_or_fail(&self, price: &str) -> laravel::Result<SubscriptionItem> {
        self.items()
            .filter(SubscriptionItem::price_id.eq(price))
            .first_or_fail()
            .await
    }

    /// Returns the item for `price`, or the subscription's only item when `price` is `None`.
    async fn single_item_or_fail(&self, price: Option<&str>) -> laravel::Result<SubscriptionItem> {
        if price.is_none() && self.items().count().await? > 1 {
            return Err(CashierError::invalid_argument(
                "Please provide a price when retrieving an item of a subscription with multiple prices.",
            ));
        }

        match price {
            Some(price) => self.find_item_or_fail(price).await,
            None => self.items().first_or_fail().await,
        }
    }

    /// Starts a query of the subscription's transactions, newest first.
    pub fn transactions(&self) -> Builder<Transaction> {
        Transaction::query()
            .filter(Transaction::paddle_subscription_id.eq(&self.paddle_id))
            .order_by(Transaction::created_at.desc())
    }

    /// Determines whether the subscription has more than one price.
    ///
    /// Reads the loaded `items`, which every subscription Cashier returns has.
    pub fn has_multiple_prices(&self) -> bool {
        self.items.len() > 1
    }

    /// Determines whether the subscription has a single price.
    pub fn has_single_price(&self) -> bool {
        !self.has_multiple_prices()
    }

    /// Determines whether the subscription has an item of `product`.
    pub fn has_product(&self, product: &str) -> bool {
        self.items.iter().any(|item| item.product_id == product)
    }

    /// Determines whether the subscription has an item of `price`.
    pub fn has_price(&self, price: &str) -> bool {
        self.items.iter().any(|item| item.price_id == price)
    }

    /// Determines whether the subscription is active, on trial, or past due while past due
    /// subscriptions stay active.
    pub fn valid(&self) -> bool {
        self.on_trial() || self.active() || (!config::deactivates_past_due() && self.past_due())
    }

    /// Determines whether the subscription is on trial.
    pub fn on_trial(&self) -> bool {
        self.status == Self::STATUS_TRIALING
    }

    /// Determines whether the subscription's trial has expired.
    pub fn has_expired_trial(&self) -> bool {
        self.trial_ends_at.is_some_and(|ends_at| ends_at.is_past())
    }

    /// Determines whether the subscription is active.
    pub fn active(&self) -> bool {
        self.status == Self::STATUS_ACTIVE
    }

    /// Determines whether the subscription is active and on neither grace period.
    pub fn recurring(&self) -> bool {
        self.active() && !self.on_paused_grace_period() && !self.on_grace_period()
    }

    /// Determines whether the subscription is past due.
    pub fn past_due(&self) -> bool {
        self.status == Self::STATUS_PAST_DUE
    }

    /// Determines whether the subscription is paused.
    pub fn paused(&self) -> bool {
        self.status == Self::STATUS_PAUSED
    }

    /// Determines whether the subscription will pause, but hasn't yet.
    pub fn on_paused_grace_period(&self) -> bool {
        self.paused_at.is_some_and(|paused_at| paused_at.is_future())
    }

    /// Determines whether the subscription is canceled.
    pub fn canceled(&self) -> bool {
        self.status == Self::STATUS_CANCELED
    }

    /// Determines whether the subscription will end, but hasn't yet.
    pub fn on_grace_period(&self) -> bool {
        self.ends_at.is_some_and(|ends_at| ends_at.is_future())
    }

    /// Valid subscriptions: on trial, active, or past due while past due subscriptions stay active.
    pub fn where_valid() -> Condition {
        let condition = Self::status.eq(Self::STATUS_TRIALING) | Self::status.eq(Self::STATUS_ACTIVE);

        if config::deactivates_past_due() {
            condition
        } else {
            condition | Self::status.eq(Self::STATUS_PAST_DUE)
        }
    }

    /// Subscriptions on trial.
    pub fn where_on_trial() -> Condition {
        Self::status.eq(Self::STATUS_TRIALING)
    }

    /// Subscriptions whose trial has expired.
    pub fn where_expired_trial() -> Condition {
        Self::trial_ends_at.is_not_null() & Self::trial_ends_at.lt(now())
    }

    /// Subscriptions not on trial.
    pub fn where_not_on_trial() -> Condition {
        Self::status.ne(Self::STATUS_TRIALING)
    }

    /// Active subscriptions.
    pub fn where_active() -> Condition {
        Self::status.eq(Self::STATUS_ACTIVE)
    }

    /// Active subscriptions on neither grace period.
    pub fn where_recurring() -> Condition {
        Self::where_active() & Self::where_not_on_paused_grace_period() & Self::where_not_on_grace_period()
    }

    /// Past due subscriptions.
    pub fn where_past_due() -> Condition {
        Self::status.eq(Self::STATUS_PAST_DUE)
    }

    /// Paused subscriptions.
    pub fn where_paused() -> Condition {
        Self::status.eq(Self::STATUS_PAUSED)
    }

    /// Subscriptions that aren't paused.
    pub fn where_not_paused() -> Condition {
        Self::status.ne(Self::STATUS_PAUSED)
    }

    /// Subscriptions that will pause, but haven't yet.
    pub fn where_on_paused_grace_period() -> Condition {
        Self::paused_at.is_not_null() & Self::paused_at.gt(now())
    }

    /// Subscriptions that aren't waiting to pause.
    pub fn where_not_on_paused_grace_period() -> Condition {
        Self::paused_at.is_null() | Self::paused_at.le(now())
    }

    /// Canceled subscriptions.
    pub fn where_canceled() -> Condition {
        Self::status.eq(Self::STATUS_CANCELED)
    }

    /// Subscriptions that aren't canceled.
    pub fn where_not_canceled() -> Condition {
        Self::status.ne(Self::STATUS_CANCELED)
    }

    /// Subscriptions that will end, but haven't yet.
    pub fn where_on_grace_period() -> Condition {
        Self::ends_at.is_not_null() & Self::ends_at.gt(now())
    }

    /// Subscriptions that aren't waiting to end.
    pub fn where_not_on_grace_period() -> Condition {
        Self::ends_at.is_null() | Self::ends_at.le(now())
    }

    /// Bills for one-time charges of `items` on top of the subscription, on the next billing
    /// period, or now when `charge_now` is `true`.
    pub async fn charge(&mut self, items: impl IntoItems, charge_now: bool) -> laravel::Result<&mut Self> {
        let items = items.normalize("price_id");

        if items.is_empty() {
            return Err(CashierError::invalid_argument(
                "Please provide at least one item when charging one-time.",
            ));
        }

        let response = Cashier::api(
            Method::POST,
            &format!("subscriptions/{}/charge", self.paddle_id),
            Some(json!({
                "effective_from": if charge_now { "immediately" } else { "next_billing_period" },
                "items": items,
            })),
        )
        .await?;

        self.save_status(&response["data"]).await?;

        Ok(self)
    }

    /// Bills for one-time charges of `items` on top of the subscription, and invoices now.
    pub async fn charge_and_invoice(&mut self, items: impl IntoItems) -> laravel::Result<&mut Self> {
        self.prorate().charge_and_invoice(items).await
    }

    /// Increments the quantity of the item for `price` (or the only item) by `count`.
    pub async fn increment_quantity(&mut self, count: i64, price: Option<&str>) -> laravel::Result<&mut Self> {
        self.prorate().increment_quantity(count, price).await
    }

    /// Increments the quantity of the item for `price` (or the only item) by `count`, and
    /// invoices now.
    pub async fn increment_and_invoice(&mut self, count: i64, price: Option<&str>) -> laravel::Result<&mut Self> {
        self.prorate().increment_and_invoice(count, price).await
    }

    /// Decrements the quantity of the item for `price` (or the only item) by `count`, to no less
    /// than 1.
    pub async fn decrement_quantity(&mut self, count: i64, price: Option<&str>) -> laravel::Result<&mut Self> {
        self.prorate().decrement_quantity(count, price).await
    }

    /// Sets the quantity of the item for `price` (or the only item).
    pub async fn update_quantity(&mut self, quantity: i64, price: Option<&str>) -> laravel::Result<&mut Self> {
        self.prorate().update_quantity(quantity, price).await
    }

    /// Extends the subscription's trial until `until`, without billing for it.
    pub async fn extend_trial(&mut self, until: Timestamp) -> laravel::Result<&mut Self> {
        let response = self
            .update_paddle_subscription(json!({
                "next_billed_at": time::format(until),
                "proration_billing_mode": ProrationBehavior::DoNotBill.as_str(),
            }))
            .await?;

        let trial_ends_at = time::parse_or_now(&response["next_billed_at"])?;

        self.update()
            .status(status_of(&response))
            .trial_ends_at(trial_ends_at)
            .await?;

        self.sync_subscription_items(&response["items"]).await?;

        Ok(self)
    }

    /// Ends the trial now and activates the subscription.
    pub async fn activate(&mut self) -> laravel::Result<&mut Self> {
        let response = Cashier::api(
            Method::POST,
            &format!("subscriptions/{}/activate", self.paddle_id),
            None,
        )
        .await?["data"]
            .clone();

        self.update()
            .status(status_of(&response))
            .trial_ends_at(None::<Timestamp>)
            .await?;

        self.sync_subscription_items(&response["items"]).await?;

        Ok(self)
    }

    /// Swaps the subscription to `items`.
    pub async fn swap(&mut self, items: impl IntoItems) -> laravel::Result<&mut Self> {
        self.prorate().swap(items).await
    }

    /// Swaps the subscription to `items`, with `options` merged into the request to Paddle.
    pub async fn swap_with_options(&mut self, items: impl IntoItems, options: Value) -> laravel::Result<&mut Self> {
        self.prorate().swap_with_options(items, options).await
    }

    /// Swaps the subscription to `items`, and invoices now.
    pub async fn swap_and_invoice(&mut self, items: impl IntoItems) -> laravel::Result<&mut Self> {
        self.prorate().swap_and_invoice(items).await
    }

    /// Swaps the subscription to `items` with `options`, and invoices now.
    pub async fn swap_and_invoice_with_options(
        &mut self,
        items: impl IntoItems,
        options: Value,
    ) -> laravel::Result<&mut Self> {
        self.prorate().swap_and_invoice_with_options(items, options).await
    }

    /// Moves the subscription's next billing date to `date`.
    pub async fn anchor_billing_cycle_on(&mut self, date: Timestamp) -> laravel::Result<&mut Self> {
        self.prorate().anchor_billing_cycle_on(date).await
    }

    /// Redirects to Paddle's page for updating the payment method.
    pub async fn redirect_to_update_payment_method(&self) -> laravel::Result<Redirect> {
        Ok(Redirect::to(&self.payment_method_update_url().await?))
    }

    /// Returns the URL of Paddle's page for updating the payment method.
    pub async fn payment_method_update_url(&self) -> laravel::Result<String> {
        let subscription = self.as_paddle_subscription(None).await?;

        Ok(text(&subscription["management_urls"]["update_payment_method"]))
    }

    /// Returns the transaction Paddle uses to update the payment method on file.
    pub async fn payment_method_update_transaction(&self) -> laravel::Result<Value> {
        Ok(Cashier::api(
            Method::GET,
            &format!("subscriptions/{}/update-payment-method-transaction", self.paddle_id),
            None,
        )
        .await?["data"]
            .clone())
    }

    /// Redirects to Paddle's page for canceling the subscription.
    pub async fn redirect_to_cancel(&self) -> laravel::Result<Redirect> {
        Ok(Redirect::to(&self.cancel_url().await?))
    }

    /// Returns the URL of Paddle's page for canceling the subscription.
    pub async fn cancel_url(&self) -> laravel::Result<String> {
        let subscription = self.as_paddle_subscription(None).await?;

        Ok(text(&subscription["management_urls"]["cancel"]))
    }

    /// Pauses the subscription at the end of the billing period, or now when `pause_now` is
    /// `true`, until `until` when it's given.
    pub async fn pause(&mut self, pause_now: bool, until: Option<Timestamp>) -> laravel::Result<&mut Self> {
        let response = Cashier::api(
            Method::POST,
            &format!("subscriptions/{}/pause", self.paddle_id),
            Some(json!({
                "effective_from": if pause_now { "immediately" } else { "next_billing_period" },
                "resume_at": until.map(time::format),
            })),
        )
        .await?["data"]
            .clone();

        let paused_at = if pause_now {
            time::parse_or_now(&response["paused_at"])?
        } else {
            time::parse_or_now(&response["scheduled_change"]["effective_at"])?
        };

        self.update().status(status_of(&response)).paused_at(paused_at).await?;

        self.sync_subscription_items(&response["items"]).await?;

        Ok(self)
    }

    /// Pauses the subscription at the end of the billing period, until `until`.
    pub async fn pause_until(&mut self, until: Timestamp) -> laravel::Result<&mut Self> {
        self.pause(false, Some(until)).await
    }

    /// Pauses the subscription now.
    pub async fn pause_now(&mut self) -> laravel::Result<&mut Self> {
        self.pause(true, None).await
    }

    /// Pauses the subscription now, until `until`.
    pub async fn pause_now_until(&mut self, until: Timestamp) -> laravel::Result<&mut Self> {
        self.pause(true, Some(until)).await
    }

    /// Resumes a paused subscription now, or at `resume_at` when it's given. A subscription that
    /// is only scheduled to pause keeps running instead.
    pub async fn resume(&mut self, resume_at: Option<Timestamp>) -> laravel::Result<&mut Self> {
        let response = if self.paused() {
            Cashier::api(
                Method::POST,
                &format!("subscriptions/{}/resume", self.paddle_id),
                Some(json!({
                    "effective_from": match resume_at {
                        Some(resume_at) => time::format(resume_at),
                        None => "immediately".to_owned(),
                    },
                })),
            )
            .await?["data"]
                .clone()
        } else if self.on_paused_grace_period() {
            Cashier::api(
                Method::PATCH,
                &format!("subscriptions/{}", self.paddle_id),
                Some(json!({ "scheduled_change": null })),
            )
            .await?["data"]
                .clone()
        } else {
            return Err(CashierError::logic("Cannot resume a subscription that is not paused."));
        };

        let paused_at = time::parse_optional(&response["paused_at"])?;

        self.update().status(status_of(&response)).paused_at(paused_at).await?;

        self.sync_subscription_items(&response["items"]).await?;

        Ok(self)
    }

    /// Updates the Paddle subscription with `options`, and returns Paddle's subscription.
    pub async fn update_paddle_subscription(&self, options: Value) -> laravel::Result<Value> {
        Ok(Cashier::api(
            Method::PATCH,
            &format!("subscriptions/{}", self.paddle_id),
            Some(options),
        )
        .await?["data"]
            .clone())
    }

    /// Cancels the subscription at the end of the billing period, or now when `cancel_now` is
    /// `true`.
    pub async fn cancel(&mut self, cancel_now: bool) -> laravel::Result<&mut Self> {
        let response = Cashier::api(
            Method::POST,
            &format!("subscriptions/{}/cancel", self.paddle_id),
            Some(json!({
                "effective_from": if cancel_now { "immediately" } else { "next_billing_period" },
            })),
        )
        .await?["data"]
            .clone();

        let ends_at = if cancel_now {
            time::parse_or_now(&response["canceled_at"])?
        } else {
            time::parse_or_now(&response["scheduled_change"]["effective_at"])?
        };

        let trial_ends_at = if cancel_now { None } else { self.trial_ends_at };

        self.update()
            .status(status_of(&response))
            .ends_at(ends_at)
            .trial_ends_at(trial_ends_at)
            .await?;

        Ok(self)
    }

    /// Cancels the subscription now.
    pub async fn cancel_now(&mut self) -> laravel::Result<&mut Self> {
        self.cancel(true).await
    }

    /// Stops the subscription from being canceled at the end of the billing period.
    pub async fn stop_cancelation(&mut self) -> laravel::Result<&mut Self> {
        let response = self
            .update_paddle_subscription(json!({ "scheduled_change": null }))
            .await?;

        self.update()
            .status(status_of(&response))
            .ends_at(None::<Timestamp>)
            .await?;

        Ok(self)
    }

    /// Returns the subscription's most recently billed payment.
    pub async fn last_payment(&self) -> laravel::Result<Option<Payment>> {
        let transaction = self
            .transactions()
            .order_by(Transaction::billed_at.desc())
            .first()
            .await?;

        Ok(transaction.map(|transaction| Payment::new(transaction.total, transaction.currency, transaction.billed_at)))
    }

    /// Returns the subscription's next payment, from Paddle.
    pub async fn next_payment(&self) -> laravel::Result<Option<Payment>> {
        let subscription = self.as_paddle_subscription(Some("next_transaction")).await?;
        let transaction = &subscription["next_transaction"];

        if transaction.is_null() {
            return Ok(None);
        }

        Ok(Some(Payment::new(
            text(&transaction["details"]["totals"]["grand_total"]),
            text(&transaction["details"]["totals"]["currency_code"]),
            time::parse_or_now(&transaction["billing_period"]["starts_at"])?,
        )))
    }

    /// Returns Paddle's subscription, with the related entity `include` names when it's given.
    pub async fn as_paddle_subscription(&self, include: Option<&str>) -> laravel::Result<Value> {
        let query = include.map(|include| json!({ "include": include }));

        Ok(Cashier::api(Method::GET, &format!("subscriptions/{}", self.paddle_id), query).await?["data"].clone())
    }

    /// Bills the changes of this subscription as `behavior` says, as Cashier Paddle's `prorate`,
    /// `noProrate`, and the other proration methods do.
    ///
    /// ```ignore
    /// subscription.no_prorate().swap("pri_456").await?;
    /// ```
    pub fn proration(&mut self, behavior: ProrationBehavior) -> Prorated<'_> {
        Prorated {
            subscription: self,
            behavior,
        }
    }

    /// Bills the prorated amount on the next renewal. The default.
    pub fn prorate(&mut self) -> Prorated<'_> {
        self.proration(ProrationBehavior::ProratedNextBillingPeriod)
    }

    /// Bills the full amount on the next renewal.
    pub fn no_prorate(&mut self) -> Prorated<'_> {
        self.proration(ProrationBehavior::FullNextBillingPeriod)
    }

    /// Bills the prorated amount now.
    pub fn prorate_immediately(&mut self) -> Prorated<'_> {
        self.proration(ProrationBehavior::ProratedImmediately)
    }

    /// Bills the full amount now.
    pub fn immediately_without_prorate(&mut self) -> Prorated<'_> {
        self.proration(ProrationBehavior::FullImmediately)
    }

    /// Bills neither the prorated nor the full amount.
    pub fn do_not_bill(&mut self) -> Prorated<'_> {
        self.proration(ProrationBehavior::DoNotBill)
    }

    /// Saves the status of Paddle's subscription `response`.
    async fn save_status(&mut self, response: &Value) -> laravel::Result<()> {
        self.update().status(status_of(response)).await?;

        Ok(())
    }

    /// Syncs the subscription's items with Paddle's `items`, and reloads them.
    pub(crate) async fn sync_subscription_items(&mut self, items: &Value) -> laravel::Result<()> {
        sync_items(self.id, items).await?;

        self.load(Self::items).await?;

        Ok(())
    }
}

/// A subscription whose changes Paddle bills as a [`ProrationBehavior`] says.
pub struct Prorated<'a> {
    subscription: &'a mut Subscription,
    behavior: ProrationBehavior,
}

impl<'a> Prorated<'a> {
    /// Bills the prorated amount on the next renewal.
    pub fn prorate(mut self) -> Self {
        self.behavior = ProrationBehavior::ProratedNextBillingPeriod;
        self
    }

    /// Bills the full amount on the next renewal.
    pub fn no_prorate(mut self) -> Self {
        self.behavior = ProrationBehavior::FullNextBillingPeriod;
        self
    }

    /// Bills the prorated amount now.
    pub fn prorate_immediately(mut self) -> Self {
        self.behavior = ProrationBehavior::ProratedImmediately;
        self
    }

    /// Bills the full amount now.
    pub fn immediately_without_prorate(mut self) -> Self {
        self.behavior = ProrationBehavior::FullImmediately;
        self
    }

    /// Bills neither the prorated nor the full amount.
    pub fn do_not_bill(mut self) -> Self {
        self.behavior = ProrationBehavior::DoNotBill;
        self
    }

    /// Bills as `behavior` says.
    pub fn set_proration_behavior(mut self, behavior: ProrationBehavior) -> Self {
        self.behavior = behavior;
        self
    }

    /// Returns how Paddle will bill the changes.
    pub fn behavior(&self) -> ProrationBehavior {
        self.behavior
    }

    /// Bills for one-time charges of `items` on top of the subscription, and invoices now.
    pub async fn charge_and_invoice(mut self, items: impl IntoItems) -> laravel::Result<&'a mut Subscription> {
        self.set_prorate_and_invoice("chargeAndInvoice")?;

        let Self { subscription, .. } = self;

        subscription.charge(items, true).await
    }

    /// Increments the quantity of the item for `price` (or the only item) by `count`.
    pub async fn increment_quantity(self, count: i64, price: Option<&str>) -> laravel::Result<&'a mut Subscription> {
        let item = self.subscription.single_item_or_fail(price).await?;
        let quantity = item.quantity + count;

        self.update_item_quantity(quantity, item).await
    }

    /// Increments the quantity of the item for `price` (or the only item) by `count`, and
    /// invoices now.
    pub async fn increment_and_invoice(
        mut self,
        count: i64,
        price: Option<&str>,
    ) -> laravel::Result<&'a mut Subscription> {
        let item = self.subscription.single_item_or_fail(price).await?;

        self.set_prorate_and_invoice("incrementAndInvoice")?;

        let quantity = item.quantity + count;

        self.update_item_quantity(quantity, item).await
    }

    /// Decrements the quantity of the item for `price` (or the only item) by `count`, to no less
    /// than 1.
    pub async fn decrement_quantity(self, count: i64, price: Option<&str>) -> laravel::Result<&'a mut Subscription> {
        let item = self.subscription.single_item_or_fail(price).await?;
        let quantity = (item.quantity - count).max(1);

        self.update_item_quantity(quantity, item).await
    }

    /// Sets the quantity of the item for `price` (or the only item).
    pub async fn update_quantity(self, quantity: i64, price: Option<&str>) -> laravel::Result<&'a mut Subscription> {
        if quantity < 1 {
            return Err(CashierError::logic("Quantities of zero are not allowed."));
        }

        let item = self.subscription.single_item_or_fail(price).await?;

        self.update_item_quantity(quantity, item).await
    }

    /// Sets the quantity of `item`.
    pub async fn update_item_quantity(
        self,
        quantity: i64,
        mut item: SubscriptionItem,
    ) -> laravel::Result<&'a mut Subscription> {
        if quantity < 1 {
            return Err(CashierError::logic("Quantities of zero are not allowed."));
        }

        let Self { subscription, behavior } = self;

        let items: Vec<Value> = subscription
            .items()
            .get()
            .await?
            .into_iter()
            .map(|existing| {
                json!({
                    "price_id": existing.price_id,
                    "quantity": if existing.price_id == item.price_id { quantity } else { existing.quantity },
                })
            })
            .collect();

        let response = subscription
            .update_paddle_subscription(json!({
                "items": items,
                "proration_billing_mode": behavior.as_str(),
            }))
            .await?;

        subscription.save_status(&response).await?;

        item.update().quantity(quantity).await?;

        subscription.load(Subscription::items).await?;

        Ok(subscription)
    }

    /// Swaps the subscription to `items`.
    pub async fn swap(self, items: impl IntoItems) -> laravel::Result<&'a mut Subscription> {
        self.swap_with_options(items, Value::Null).await
    }

    /// Swaps the subscription to `items`, with `options` merged into the request to Paddle.
    pub async fn swap_with_options(
        self,
        items: impl IntoItems,
        options: Value,
    ) -> laravel::Result<&'a mut Subscription> {
        let items = items.normalize("price_id");

        if items.is_empty() {
            return Err(CashierError::invalid_argument(
                "Please provide at least one item when swapping.",
            ));
        }

        let Self { subscription, behavior } = self;

        let mut payload = Map::new();
        merge(&mut payload, options);
        payload.insert("items".into(), Value::Array(items));
        payload.insert(
            "proration_billing_mode".into(),
            Value::String(behavior.as_str().to_owned()),
        );

        let response = subscription.update_paddle_subscription(Value::Object(payload)).await?;

        subscription.save_status(&response).await?;
        subscription.sync_subscription_items(&response["items"]).await?;

        Ok(subscription)
    }

    /// Swaps the subscription to `items`, and invoices now.
    pub async fn swap_and_invoice(self, items: impl IntoItems) -> laravel::Result<&'a mut Subscription> {
        self.swap_and_invoice_with_options(items, Value::Null).await
    }

    /// Swaps the subscription to `items` with `options`, and invoices now.
    pub async fn swap_and_invoice_with_options(
        mut self,
        items: impl IntoItems,
        options: Value,
    ) -> laravel::Result<&'a mut Subscription> {
        self.set_prorate_and_invoice("swapAndInvoice")?;

        self.swap_with_options(items, options).await
    }

    /// Moves the subscription's next billing date to `date`.
    pub async fn anchor_billing_cycle_on(self, date: Timestamp) -> laravel::Result<&'a mut Subscription> {
        let Self { subscription, behavior } = self;

        subscription
            .update_paddle_subscription(json!({
                "next_billed_at": time::format(date),
                "proration_billing_mode": behavior.as_str(),
            }))
            .await?;

        Ok(subscription)
    }

    /// Switches a "next billing period" behavior to its "immediately" counterpart.
    fn set_prorate_and_invoice(&mut self, method: &str) -> laravel::Result<()> {
        self.behavior = match self.behavior {
            ProrationBehavior::DoNotBill => {
                return Err(CashierError::logic(format!(
                    "You cannot combine {method} and doNotBill."
                )));
            }
            ProrationBehavior::ProratedNextBillingPeriod => ProrationBehavior::ProratedImmediately,
            ProrationBehavior::FullNextBillingPeriod => ProrationBehavior::FullImmediately,
            other => other,
        };

        Ok(())
    }
}

/// Upserts the items of the subscription `subscription_id` from Paddle's `items`, and deletes the
/// items Paddle no longer lists.
pub(crate) async fn sync_items(subscription_id: i64, items: &Value) -> laravel::Result<()> {
    let mut prices = Vec::new();

    for item in items.as_array().into_iter().flatten() {
        let price_id = text(&item["price"]["id"]);
        prices.push(price_id.clone());

        let existing = SubscriptionItem::query()
            .filter(SubscriptionItem::subscription_id.eq(subscription_id) & SubscriptionItem::price_id.eq(&price_id))
            .first()
            .await?;

        let product_id = text(&item["price"]["product_id"]);
        let status = text(&item["status"]);
        let quantity = item["quantity"].as_i64().unwrap_or(1);

        match existing {
            Some(mut existing) => {
                existing
                    .update()
                    .product_id(product_id)
                    .status(status)
                    .quantity(quantity)
                    .await?;
            }
            None => {
                SubscriptionItem::create()
                    .subscription_id(subscription_id)
                    .price_id(price_id)
                    .product_id(product_id)
                    .status(status)
                    .quantity(quantity)
                    .await?;
            }
        }
    }

    // Delete items that aren't attached to the subscription anymore...
    SubscriptionItem::query()
        .filter(SubscriptionItem::subscription_id.eq(subscription_id) & SubscriptionItem::price_id.is_not_in(prices))
        .delete()
        .await?;

    Ok(())
}

/// Returns the text `value` holds, or an empty string.
pub(crate) fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_owned()
}

fn status_of(response: &Value) -> String {
    text(&response["status"])
}

fn now() -> Timestamp {
    laravel::now().timestamp()
}
