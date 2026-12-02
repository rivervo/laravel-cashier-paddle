use laravel::model::model;
use laravel::time::{Dates, Timestamp};

use crate::billable::{Billable, billable_type, find_billable};

/// A Paddle customer linked to one of the application's billable models.
#[model]
pub struct Customer {
    pub id: i64,
    /// The morph name of the billable model, such as `user`.
    pub billable_type: String,
    pub billable_id: i64,
    pub paddle_id: String,
    pub name: String,
    pub email: String,
    pub trial_ends_at: Option<Timestamp>,
    pub created_at: Option<Timestamp>,
    pub updated_at: Option<Timestamp>,
}

impl Customer {
    /// Loads the billable model this customer belongs to.
    ///
    /// Returns `None` when the customer belongs to another model type, or when the billable row no
    /// longer exists.
    pub async fn billable<B: Billable>(&self) -> laravel::Result<Option<B>> {
        if self.billable_type != billable_type::<B>() {
            return Ok(None);
        }

        find_billable::<B>(self.billable_id).await
    }

    /// Determines whether the customer is on a "generic" trial at the model level.
    pub fn on_generic_trial(&self) -> bool {
        self.trial_ends_at.is_some_and(|ends_at| ends_at.is_future())
    }

    /// Determines whether the customer's "generic" trial at the model level has expired.
    pub fn has_expired_generic_trial(&self) -> bool {
        self.trial_ends_at.is_some_and(|ends_at| ends_at.is_past())
    }
}
