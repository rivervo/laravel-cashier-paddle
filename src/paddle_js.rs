//! What a page needs to open Paddle's checkout with Paddle.js.
//!
//! Cashier Paddle ships a `@paddleJS` Blade directive and the `<x-paddle-button>` and
//! `<x-paddle-checkout>` components. Cashier renders the same HTML from its views `cashier::js`,
//! `cashier::components.button`, and `cashier::components.checkout`, which you may override in
//! `resources/views/vendor/cashier/` (or copy there with `cashier:publish --views`):
//!
//! - From Rust, call [`paddle_js()`], [`button`], or [`InlineCheckout::render`].
//! - In templates, call `{{ paddle_js() }}`, `{{ paddle_button(checkout, "Subscribe") }}`, or
//!   `{{ paddle_checkout(checkout) }}` (with the default `minijinja` feature).
//!
//! [`seller`] and [`Checkout::options`](crate::Checkout::options) return the JSON these pass to
//! Paddle.js, for pages that load Paddle.js themselves, such as Inertia pages.

use laravel::view::{Html, view};
use serde::Serialize;
use serde_json::{Map, Value, json};

use crate::checkout::{Checkout, is_filled};
use crate::config;
use crate::models::Customer;

/// The URL of Paddle.js.
pub const PADDLE_JS_URL: &str = "https://cdn.paddle.com/paddle/v2/paddle.js";

/// The view that loads and initializes Paddle.js.
pub const JS_VIEW: &str = "cashier::js";

/// The view of the overlay checkout button.
pub const BUTTON_VIEW: &str = "cashier::components.button";

/// The view of the inline checkout.
pub const CHECKOUT_VIEW: &str = "cashier::components.checkout";

/// Returns the object `Paddle.Initialize` takes: the client-side token (or seller ID), and the
/// Retain key with the signed-in customer when `PADDLE_RETAIN_KEY` is set.
///
/// Pass the signed-in user's customer, if any; Cashier Paddle reads it from `Auth::user()`.
pub fn seller(customer: Option<&Customer>) -> Value {
    seller_for(customer.map(|customer| customer.paddle_id.as_str()))
}

fn seller_for(customer_id: Option<&str>) -> Value {
    let config = config::current();
    let mut seller = Map::new();

    let retain_key = config.retain_key.as_deref().map(php_int).unwrap_or(0);
    if retain_key != 0 {
        seller.insert("pwAuth".into(), json!(retain_key));
    }

    if let Some(token) = config.client_side_token.as_deref().filter(|token| !token.is_empty()) {
        seller.insert("token".into(), json!(token));
    } else if let Some(seller_id) = config.seller_id.as_deref().filter(|id| !id.is_empty()) {
        seller.insert("seller".into(), json!(php_int(seller_id)));
    }

    if seller.contains_key("pwAuth")
        && let Some(customer_id) = customer_id
    {
        seller.insert("pwCustomer".into(), json!({ "id": customer_id }));
    }

    Value::Object(seller)
}

/// Whether Paddle.js should use the sandbox: `PADDLE_SANDBOX`.
pub fn sandbox() -> bool {
    config::current().sandbox
}

#[derive(Serialize)]
struct JsView {
    seller: Value,
    sandbox: bool,
    nonce: String,
}

impl JsView {
    fn new(customer_id: Option<&str>, nonce: Option<&str>) -> Self {
        Self {
            seller: seller_for(customer_id),
            sandbox: sandbox(),
            nonce: nonce.unwrap_or_default().to_owned(),
        }
    }
}

/// Renders the scripts that load and initialize Paddle.js: Cashier Paddle's `@paddleJS`
/// directive. Place them in your layout's `<head>`.
///
/// `nonce` sets the scripts' CSP nonce.
pub fn paddle_js(customer: Option<&Customer>, nonce: Option<&str>) -> laravel::Result<Html> {
    view(
        JS_VIEW,
        JsView::new(customer.map(|customer| customer.paddle_id.as_str()), nonce),
    )
    .render()
}

#[derive(Serialize)]
struct ButtonView {
    transaction_id: Option<String>,
    items: Value,
    customer_id: Option<String>,
    custom_data: Value,
    return_url: Option<String>,
    class: String,
    attributes: Vec<(String, String)>,
}

impl ButtonView {
    fn new(
        transaction_id: Option<String>,
        items: Value,
        customer_id: Option<String>,
        custom_data: Value,
        return_url: Option<String>,
        attributes: Vec<(String, String)>,
    ) -> Self {
        let (class, attributes) = merge_class("paddle_button", attributes);

        Self {
            transaction_id,
            items,
            customer_id,
            custom_data: if is_filled(&custom_data) {
                custom_data
            } else {
                Value::Null
            },
            return_url,
            class,
            attributes,
        }
    }

    fn of(checkout: &Checkout, attributes: Vec<(String, String)>) -> Self {
        let transaction = checkout.get_transaction();
        let transaction_id = is_filled(transaction).then(|| text(&transaction["id"]));

        Self::new(
            transaction_id,
            Value::Array(checkout.get_items().to_vec()),
            checkout.get_customer().map(|customer| customer.paddle_id.clone()),
            checkout.get_custom_data().clone(),
            checkout.get_return_url().map(str::to_owned),
            attributes,
        )
    }

    /// Reads the button from the options of `Paddle.Checkout.open`, which a [`Checkout`]
    /// serializes as.
    #[cfg(feature = "minijinja")]
    fn from_options(options: &Value, transaction_id: Option<String>, attributes: Vec<(String, String)>) -> Self {
        Self::new(
            transaction_id,
            options.get("items").cloned().unwrap_or_else(|| json!([])),
            options["customer"]["id"].as_str().map(str::to_owned),
            options.get("customData").cloned().unwrap_or(Value::Null),
            options["settings"]["successUrl"].as_str().map(str::to_owned),
            attributes,
        )
    }
}

/// Renders a link that opens an overlay checkout: Cashier Paddle's `<x-paddle-button>`.
///
/// `attributes` are added to the link, and a `class` attribute is appended to the
/// `paddle_button` class. `content_html` is the link's content, as HTML.
pub fn button(checkout: &Checkout, attributes: &[(&str, &str)], content_html: &str) -> laravel::Result<Html> {
    view(BUTTON_VIEW, ButtonView::of(checkout, owned(attributes)))
        .with_html("slot", Html::raw(content_html))
        .render()
}

/// An inline checkout that Paddle.js renders into the page: Cashier Paddle's
/// `<x-paddle-checkout>`.
#[derive(Debug, Clone)]
pub struct InlineCheckout<'a> {
    checkout: &'a Checkout,
    id: String,
    height: i64,
    settings: Map<String, Value>,
    attributes: Vec<(String, String)>,
}

impl<'a> InlineCheckout<'a> {
    /// Starts an inline checkout of `checkout`, in a container with the class
    /// `paddle-checkout-container`, 366 pixels high to begin with.
    pub fn new(checkout: &'a Checkout) -> Self {
        Self {
            checkout,
            id: "paddle-checkout-container".into(),
            height: 366,
            settings: Map::new(),
            attributes: Vec::new(),
        }
    }

    /// Sets the class of the container Paddle.js renders the checkout into.
    pub fn id(mut self, id: impl Into<String>) -> Self {
        self.id = id.into();
        self
    }

    /// Sets the checkout's initial height, in pixels.
    pub fn height(mut self, height: i64) -> Self {
        self.height = height;
        self
    }

    /// Merges `settings` into the checkout's Paddle.js settings. A `null` setting removes it.
    pub fn settings(mut self, settings: Value) -> Self {
        if let Value::Object(settings) = settings {
            self.settings.extend(settings);
        }
        self
    }

    /// Adds an attribute to the container. A `class` attribute is appended to the container's
    /// class.
    pub fn attribute(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.attributes.push((name.into(), value.into()));
        self
    }

    /// Returns the options for `Paddle.Checkout.open`.
    pub fn options(&self) -> Value {
        inline_options(self.checkout.options(), &self.id, self.height, &self.settings)
    }

    /// Renders the container and the script that opens the checkout in it.
    pub fn render(&self) -> laravel::Result<Html> {
        view(
            CHECKOUT_VIEW,
            CheckoutView::new(self.options(), &self.id, self.attributes.clone()),
        )
        .render()
    }
}

#[derive(Serialize)]
struct CheckoutView {
    options: Value,
    class: String,
    attributes: Vec<(String, String)>,
}

impl CheckoutView {
    fn new(options: Value, id: &str, attributes: Vec<(String, String)>) -> Self {
        let (class, attributes) = merge_class(id, attributes);

        Self {
            options,
            class,
            attributes,
        }
    }
}

fn inline_options(mut options: Value, id: &str, height: i64, extra: &Map<String, Value>) -> Value {
    if let Some(Value::Object(settings)) = options.get_mut("settings") {
        settings.insert("frameTarget".into(), json!(id));
        settings.insert("frameInitialHeight".into(), json!(height));
        settings.extend(extra.clone());
        settings.retain(|_, value| !value.is_null());
    }

    options
}

/// Appends the `class` attributes to `base`, as Blade's `$attributes->merge(['class' => ..])`
/// does, and returns the other attributes.
fn merge_class(base: &str, attributes: Vec<(String, String)>) -> (String, Vec<(String, String)>) {
    let mut class = base.to_owned();
    let mut others = Vec::new();

    for (name, value) in attributes {
        if name == "class" {
            class.push(' ');
            class.push_str(&value);
        } else {
            others.push((name, value));
        }
    }

    (class, others)
}

fn owned(attributes: &[(&str, &str)]) -> Vec<(String, String)> {
    attributes
        .iter()
        .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
        .collect()
}

fn text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// Reads the leading integer of `text`, as PHP's `(int)` cast does.
pub(crate) fn php_int(text: &str) -> i64 {
    let text = text.trim_start();
    let end = text
        .char_indices()
        .find(|(index, character)| !(character.is_ascii_digit() || (*index == 0 && matches!(character, '-' | '+'))))
        .map_or(text.len(), |(index, _)| index);

    text[..end].parse().unwrap_or(0)
}

/// Registers the `paddle_js`, `paddle_button`, and `paddle_checkout` template functions.
#[cfg(feature = "minijinja")]
pub(crate) fn register_functions(environment: &mut laravel::view::minijinja::Environment<'static>) {
    use laravel::view::minijinja::value::{Kwargs, Value as JinjaValue};
    use laravel::view::minijinja::{Error, ErrorKind, State, context};

    fn error(error: impl std::fmt::Display) -> Error {
        Error::new(ErrorKind::InvalidOperation, error.to_string())
    }

    fn render(state: &State, name: &str, data: impl Serialize, slot: JinjaValue) -> Result<JinjaValue, Error> {
        let data = serde_json::to_value(data).map_err(error)?;
        let context = context! { slot => slot, ..jinja(&data) };
        let html = state.env().get_template(name)?.render(context)?;

        Ok(JinjaValue::from_safe_string(html))
    }

    /// The keyword arguments that aren't named in `known`, as HTML attributes.
    fn attributes(kwargs: &Kwargs, known: &[&str]) -> Result<Vec<(String, String)>, Error> {
        let mut attributes = Vec::new();

        for name in kwargs.args() {
            if known.contains(&name) {
                continue;
            }
            let value: JinjaValue = kwargs.get(name)?;
            attributes.push((name.replace('_', "-"), value.to_string()));
        }

        Ok(attributes)
    }

    /// Converts JSON into a template value. (`from_serialize` would expose the numbers of
    /// `serde_json`'s `arbitrary_precision` feature as maps.)
    fn jinja(value: &Value) -> JinjaValue {
        match value {
            Value::Null => JinjaValue::from(()),
            Value::Bool(value) => JinjaValue::from(*value),
            Value::String(value) => JinjaValue::from(value.clone()),
            Value::Array(values) => values.iter().map(jinja).collect(),
            Value::Object(map) => map
                .iter()
                .map(|(key, value)| (key.clone(), jinja(value)))
                .collect::<std::collections::BTreeMap<_, _>>()
                .into(),
            Value::Number(number) => {
                if let Some(value) = number.as_i64() {
                    JinjaValue::from(value)
                } else if let Some(value) = number.as_u64() {
                    JinjaValue::from(value)
                } else if let Some(value) = number.as_f64() {
                    JinjaValue::from(value)
                } else {
                    JinjaValue::from(number.to_string())
                }
            }
        }
    }

    fn json(value: &JinjaValue) -> Result<Value, Error> {
        serde_json::to_value(value).map_err(error)
    }

    environment.add_function("paddle_js", |state: &State, kwargs: Kwargs| {
        let customer_id: Option<String> = kwargs.get("customer_id")?;
        let nonce: Option<String> = kwargs.get("nonce")?;
        kwargs.assert_all_used()?;

        render(
            state,
            JS_VIEW,
            JsView::new(customer_id.as_deref(), nonce.as_deref()),
            JinjaValue::from(()),
        )
    });

    environment.add_function(
        "paddle_button",
        |state: &State, checkout: JinjaValue, content: Option<JinjaValue>, kwargs: Kwargs| {
            let transaction_id: Option<String> = kwargs.get("transaction_id")?;
            let attributes = attributes(&kwargs, &["transaction_id"])?;

            let slot = match content {
                Some(content) if content.is_safe() => content,
                Some(content) => JinjaValue::from_safe_string(escape(&content.to_string())),
                None => JinjaValue::from_safe_string(String::new()),
            };

            render(
                state,
                BUTTON_VIEW,
                ButtonView::from_options(&json(&checkout)?, transaction_id, attributes),
                slot,
            )
        },
    );

    environment.add_function(
        "paddle_checkout",
        |state: &State, checkout: JinjaValue, kwargs: Kwargs| {
            let id: Option<String> = kwargs.get("id")?;
            let height: Option<i64> = kwargs.get("height")?;
            let settings: Option<JinjaValue> = kwargs.get("settings")?;
            let attributes = attributes(&kwargs, &["id", "height", "settings"])?;

            let id = id.unwrap_or_else(|| "paddle-checkout-container".into());
            let settings = match settings.map(|settings| json(&settings)).transpose()? {
                Some(Value::Object(settings)) => settings,
                _ => Map::new(),
            };

            let options = inline_options(json(&checkout)?, &id, height.unwrap_or(366), &settings);

            render(
                state,
                CHECKOUT_VIEW,
                CheckoutView::new(options, &id, attributes),
                JinjaValue::from(()),
            )
        },
    );
}

/// Escapes `text` for HTML.
pub fn escape(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());

    for character in text.chars() {
        match character {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&#039;"),
            other => escaped.push(other),
        }
    }

    escaped
}
