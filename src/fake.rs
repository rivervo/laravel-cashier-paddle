//! A fake of Paddle's API and Cashier's events for application tests.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use laravel::event::{self, EventFake};
use laravel::http::client::{self, HttpFake};
use serde_json::{Value, json};

use crate::billable::Billable;
use crate::cashier::Cashier;
use crate::events::{
    CustomerUpdated, SubscriptionCanceled, SubscriptionCreated, SubscriptionPaused, SubscriptionUpdated,
    TransactionCompleted, TransactionUpdated,
};

type Responses = Arc<Mutex<HashMap<String, Value>>>;

/// Fakes Paddle's API and Cashier's events in a test: `Cashier::fake()` in Cashier Paddle.
///
/// The fake records Cashier's events without running their listeners, and answers the API
/// endpoints you fake. Keep it alive while the test runs; dropping it restores real requests and
/// listeners. The events that carry a billable model are faked for the billable models you name:
///
/// ```ignore
/// let cashier = CashierFake::fake::<User>()
///     .response("customers*", json!([{ "id": "ctm_123", "name": "Taylor", "email": "taylor@example.com" }]));
///
/// app.post("/paddle/webhook").json(payload).await.assert_ok();
///
/// cashier.assert_subscription_created::<User>();
/// ```
pub struct CashierFake {
    http: HttpFake,
    events: EventFake,
    responses: Responses,
}

impl CashierFake {
    /// Starts faking Cashier's events, with the events of the billable model `B`, and Paddle's
    /// API. Requests to endpoints you don't fake get an empty `200` response.
    pub fn fake<B: Billable>() -> Self {
        let events = event::fake()
            .only::<SubscriptionUpdated>()
            .only::<SubscriptionCanceled>()
            .only::<SubscriptionPaused>();

        Self {
            http: client::fake(),
            events,
            responses: Arc::default(),
        }
        .billable::<B>()
    }

    /// Also fakes the events of the billable model `B`.
    pub fn billable<B: Billable>(mut self) -> Self {
        self.events = self
            .events
            .only::<CustomerUpdated<B>>()
            .only::<TransactionCompleted<B>>()
            .only::<TransactionUpdated<B>>()
            .only::<SubscriptionCreated<B>>();
        self
    }

    /// Also fakes the event `E`, so its listeners don't run.
    pub fn event<E: Send + Sync + 'static>(mut self) -> Self {
        self.events = self.events.only::<E>();
        self
    }

    /// Answers requests to `endpoint`, such as `customers*` or `subscriptions/sub_123`, with
    /// `response` as the whole JSON body.
    pub fn endpoint(self, endpoint: &str, response: Value) -> Self {
        self.fake_http_response(endpoint, response)
    }

    /// Answers requests to `endpoint` successfully, with `data` as the response's `data`.
    pub fn response(self, endpoint: &str, data: Value) -> Self {
        self.fake_http_response(endpoint, json!({ "data": data }))
    }

    /// Answers requests to `endpoint` with a Paddle error whose detail is `message`.
    pub fn error(self, endpoint: &str, message: &str) -> Self {
        self.fake_http_response(endpoint, json!({ "error": { "detail": message } }))
    }

    fn fake_http_response(mut self, endpoint: &str, response: Value) -> Self {
        let not_faked = self
            .responses
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .insert(endpoint.to_owned(), response)
            .is_none();

        if not_faked {
            let responses = Arc::clone(&self.responses);
            let endpoint = endpoint.to_owned();

            self.http = self
                .http
                .with(&Self::formatted_api_url(&endpoint), move |_: &client::Request| {
                    responses
                        .lock()
                        .unwrap_or_else(|error| error.into_inner())
                        .get(&endpoint)
                        .cloned()
                        .unwrap_or(Value::Null)
                });
        }

        self
    }

    /// Returns the full API URL of `path`.
    pub fn formatted_api_url(path: &str) -> String {
        format!("{}/{}", Cashier::api_url(), path.trim_start_matches('/'))
    }

    /// Returns the HTTP fake, to inspect the requests Cashier sent.
    pub fn http(&self) -> &HttpFake {
        &self.http
    }

    /// Returns the event fake, to inspect the events Cashier dispatched.
    pub fn events(&self) -> &EventFake {
        &self.events
    }

    /// Asserts that [`CustomerUpdated`] was dispatched for the billable model `B`.
    pub fn assert_customer_updated<B: Billable>(&self) -> &Self {
        self.events.assert_dispatched::<CustomerUpdated<B>>();
        self
    }

    /// Asserts that a [`CustomerUpdated`] matching `predicate` was dispatched.
    pub fn assert_customer_updated_where<B: Billable>(&self, predicate: impl Fn(&CustomerUpdated<B>) -> bool) -> &Self {
        self.events.assert_dispatched_where(predicate);
        self
    }

    /// Asserts that [`TransactionCompleted`] was dispatched for the billable model `B`.
    pub fn assert_transaction_completed<B: Billable>(&self) -> &Self {
        self.events.assert_dispatched::<TransactionCompleted<B>>();
        self
    }

    /// Asserts that a [`TransactionCompleted`] matching `predicate` was dispatched.
    pub fn assert_transaction_completed_where<B: Billable>(
        &self,
        predicate: impl Fn(&TransactionCompleted<B>) -> bool,
    ) -> &Self {
        self.events.assert_dispatched_where(predicate);
        self
    }

    /// Asserts that [`TransactionUpdated`] was dispatched for the billable model `B`.
    pub fn assert_transaction_updated<B: Billable>(&self) -> &Self {
        self.events.assert_dispatched::<TransactionUpdated<B>>();
        self
    }

    /// Asserts that a [`TransactionUpdated`] matching `predicate` was dispatched.
    pub fn assert_transaction_updated_where<B: Billable>(
        &self,
        predicate: impl Fn(&TransactionUpdated<B>) -> bool,
    ) -> &Self {
        self.events.assert_dispatched_where(predicate);
        self
    }

    /// Asserts that [`SubscriptionCreated`] was dispatched for the billable model `B`.
    pub fn assert_subscription_created<B: Billable>(&self) -> &Self {
        self.events.assert_dispatched::<SubscriptionCreated<B>>();
        self
    }

    /// Asserts that a [`SubscriptionCreated`] matching `predicate` was dispatched.
    pub fn assert_subscription_created_where<B: Billable>(
        &self,
        predicate: impl Fn(&SubscriptionCreated<B>) -> bool,
    ) -> &Self {
        self.events.assert_dispatched_where(predicate);
        self
    }

    /// Asserts that [`SubscriptionCreated`] wasn't dispatched for the billable model `B`.
    pub fn assert_subscription_not_created<B: Billable>(&self) -> &Self {
        self.events.assert_not_dispatched::<SubscriptionCreated<B>>();
        self
    }

    /// Asserts that no [`SubscriptionCreated`] matching `predicate` was dispatched.
    pub fn assert_subscription_not_created_where<B: Billable>(
        &self,
        predicate: impl Fn(&SubscriptionCreated<B>) -> bool,
    ) -> &Self {
        self.events.assert_not_dispatched_where(predicate);
        self
    }

    /// Asserts that [`SubscriptionUpdated`] was dispatched.
    pub fn assert_subscription_updated(&self) -> &Self {
        self.events.assert_dispatched::<SubscriptionUpdated>();
        self
    }

    /// Asserts that a [`SubscriptionUpdated`] matching `predicate` was dispatched.
    pub fn assert_subscription_updated_where(&self, predicate: impl Fn(&SubscriptionUpdated) -> bool) -> &Self {
        self.events.assert_dispatched_where(predicate);
        self
    }

    /// Asserts that [`SubscriptionCanceled`] was dispatched.
    pub fn assert_subscription_canceled(&self) -> &Self {
        self.events.assert_dispatched::<SubscriptionCanceled>();
        self
    }

    /// Asserts that a [`SubscriptionCanceled`] matching `predicate` was dispatched.
    pub fn assert_subscription_canceled_where(&self, predicate: impl Fn(&SubscriptionCanceled) -> bool) -> &Self {
        self.events.assert_dispatched_where(predicate);
        self
    }

    /// Asserts that [`SubscriptionPaused`] was dispatched.
    pub fn assert_subscription_paused(&self) -> &Self {
        self.events.assert_dispatched::<SubscriptionPaused>();
        self
    }

    /// Asserts that a [`SubscriptionPaused`] matching `predicate` was dispatched.
    pub fn assert_subscription_paused_where(&self, predicate: impl Fn(&SubscriptionPaused) -> bool) -> &Self {
        self.events.assert_dispatched_where(predicate);
        self
    }
}
