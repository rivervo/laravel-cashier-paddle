//! Cashier's errors.

use serde_json::Value;

/// An error response from the Paddle API: `PaddleException` in Cashier Paddle.
///
/// The message names Paddle's error detail and, for validation failures, the field errors.
/// [`error`](Self::error) holds Paddle's whole `error` object.
#[derive(Debug, Clone, thiserror::Error)]
#[error("{message}")]
pub struct PaddleError {
    message: String,
    error: Value,
}

impl PaddleError {
    /// Creates the error from the `error` object of a Paddle API response.
    pub fn new(error: Value) -> Self {
        let detail = match &error["detail"] {
            Value::String(detail) => detail.clone(),
            Value::Null => String::new(),
            other => other.to_string(),
        };
        let mut message = format!("Paddle API error '{detail}' occurred");

        if let Some(errors) = error.get("errors").filter(|errors| !errors.is_null()) {
            message.push_str(&format!(" with validation errors ({errors})"));
        }

        Self { message, error }
    }

    /// Returns the `error` object of Paddle's response.
    pub fn error(&self) -> &Value {
        &self.error
    }
}

/// A misuse of Cashier's API, such as resuming a subscription that isn't paused.
///
/// Cashier Paddle throws a `LogicException` or an `InvalidArgumentException` for these.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CashierError {
    /// A `LogicException` in Cashier Paddle.
    #[error("{0}")]
    Logic(String),
    /// An `InvalidArgumentException` in Cashier Paddle.
    #[error("{0}")]
    InvalidArgument(String),
    /// A generic `Exception` in Cashier Paddle, such as a missing API key.
    #[error("{0}")]
    Other(String),
}

impl CashierError {
    pub(crate) fn logic(message: impl Into<String>) -> laravel::Error {
        Self::Logic(message.into()).into()
    }

    pub(crate) fn invalid_argument(message: impl Into<String>) -> laravel::Error {
        Self::InvalidArgument(message.into()).into()
    }

    pub(crate) fn other(message: impl Into<String>) -> laravel::Error {
        Self::Other(message.into()).into()
    }
}
