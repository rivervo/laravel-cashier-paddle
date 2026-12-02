use laravel::model::{BelongsTo, model};
use laravel::time::Timestamp;

use crate::models::Subscription;

/// A price on a [`Subscription`], with its quantity.
#[model]
pub struct SubscriptionItem {
    pub id: i64,
    pub subscription_id: i64,
    pub product_id: String,
    pub price_id: String,
    pub status: String,
    pub quantity: i64,
    pub created_at: Option<Timestamp>,
    pub updated_at: Option<Timestamp>,

    #[belongs_to]
    pub subscription: BelongsTo<Subscription>,
}
