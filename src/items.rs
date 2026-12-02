//! The lists of prices that checkouts, swaps, and charges take.

use serde_json::{Map, Value};

/// One entry of a list of items: a price ID with its quantity, or an item object that Paddle
/// receives as it is, such as a non-catalog price.
#[derive(Debug, Clone, PartialEq)]
pub struct Item(Kind);

#[derive(Debug, Clone, PartialEq)]
enum Kind {
    Price { price_id: String, quantity: Value },
    Raw(Value),
}

impl Item {
    /// The price `price_id` with `quantity`.
    pub fn price(price_id: impl Into<String>, quantity: i64) -> Self {
        Self(Kind::Price {
            price_id: price_id.into(),
            quantity: Value::from(quantity),
        })
    }

    /// An item object that Paddle receives as it is.
    pub fn raw(item: Value) -> Self {
        Self(Kind::Raw(item))
    }

    fn into_value(self, price_key: &str) -> Value {
        match self.0 {
            Kind::Price { price_id, quantity } => {
                let mut item = Map::new();
                item.insert(price_key.to_owned(), Value::String(price_id));
                item.insert("quantity".to_owned(), quantity);
                Value::Object(item)
            }
            Kind::Raw(value) => value,
        }
    }
}

/// A value that converts into a list of [`Item`]s, as the items of Cashier Paddle's methods do.
///
/// - A price ID, such as `"pri_123"`, is that price with a quantity of 1.
/// - A `(price_id, quantity)` pair is that price with that quantity.
/// - A list (an array, a `Vec`, or a slice) of either is each of its entries.
/// - A JSON object, such as `json!({"pri_123": 2})`, maps price IDs to quantities.
/// - A JSON array holds price IDs and item objects, which Paddle receives as they are.
pub trait IntoItems {
    /// Converts the value into its items.
    fn into_items(self) -> Vec<Item>;

    /// Converts the value into the objects Paddle accepts, naming each price `price_key`.
    fn normalize(self, price_key: &str) -> Vec<Value>
    where
        Self: Sized,
    {
        self.into_items()
            .into_iter()
            .map(|item| item.into_value(price_key))
            .collect()
    }
}

/// A value that converts into one [`Item`].
pub trait IntoItem {
    /// Converts the value into its item.
    fn into_item(self) -> Item;
}

impl IntoItem for Item {
    fn into_item(self) -> Item {
        self
    }
}

impl IntoItem for &str {
    fn into_item(self) -> Item {
        Item::price(self, 1)
    }
}

impl IntoItem for String {
    fn into_item(self) -> Item {
        Item::price(self, 1)
    }
}

impl IntoItem for &String {
    fn into_item(self) -> Item {
        self.as_str().into_item()
    }
}

macro_rules! quantities {
    ($($quantity:ty),*) => { $(
        impl IntoItem for (&str, $quantity) {
            fn into_item(self) -> Item {
                Item::price(self.0, i64::from(self.1))
            }
        }

        impl IntoItem for (String, $quantity) {
            fn into_item(self) -> Item {
                Item::price(self.0, i64::from(self.1))
            }
        }

        impl IntoItem for (&String, $quantity) {
            fn into_item(self) -> Item {
                (self.0.as_str(), self.1).into_item()
            }
        }
    )* };
}

quantities!(i32, i64, u8, u16, u32);

impl IntoItem for Value {
    fn into_item(self) -> Item {
        match self {
            Value::String(price_id) => price_id.into_item(),
            other => Item::raw(other),
        }
    }
}

impl IntoItems for Item {
    fn into_items(self) -> Vec<Item> {
        vec![self]
    }
}

impl IntoItems for &str {
    fn into_items(self) -> Vec<Item> {
        vec![self.into_item()]
    }
}

impl IntoItems for String {
    fn into_items(self) -> Vec<Item> {
        vec![self.into_item()]
    }
}

impl IntoItems for &String {
    fn into_items(self) -> Vec<Item> {
        vec![self.into_item()]
    }
}

impl<P: AsRef<str>, Q: Into<i64>> IntoItems for (P, Q) {
    fn into_items(self) -> Vec<Item> {
        vec![Item::price(self.0.as_ref(), self.1.into())]
    }
}

impl<T: IntoItem> IntoItems for Vec<T> {
    fn into_items(self) -> Vec<Item> {
        self.into_iter().map(IntoItem::into_item).collect()
    }
}

impl<T: IntoItem, const N: usize> IntoItems for [T; N] {
    fn into_items(self) -> Vec<Item> {
        self.into_iter().map(IntoItem::into_item).collect()
    }
}

impl<T: IntoItem + Clone> IntoItems for &[T] {
    fn into_items(self) -> Vec<Item> {
        self.iter().cloned().map(IntoItem::into_item).collect()
    }
}

impl IntoItems for Value {
    fn into_items(self) -> Vec<Item> {
        match self {
            Value::Null => Vec::new(),
            Value::Array(items) => items.into_iter().map(IntoItem::into_item).collect(),
            Value::Object(items) => items
                .into_iter()
                .map(|(price_id, quantity)| match quantity {
                    Value::Object(_) | Value::Array(_) => Item::raw(quantity),
                    quantity => Item(Kind::Price { price_id, quantity }),
                })
                .collect(),
            other => vec![other.into_item()],
        }
    }
}
