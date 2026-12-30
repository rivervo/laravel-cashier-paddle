# Changelog

All notable changes to this package are documented here. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow [Semantic Versioning](https://semver.org/).

## Unreleased

## 0.7.0 — 2026-12-30

- Requires laravel-rust 0.7 (`laravel-rust = "0.7"`). There is no release of this crate for laravel-rust 0.6; it moves straight from laravel-rust 0.5 to 0.7. The default table names of the models (`customers`, `subscriptions`, `subscription_items`, `transactions`) stay the same under 0.6's new plural rules, and the crate uses none of the other APIs 0.6 and 0.7 changed, so there are no code changes. Applications follow the [laravel-rust upgrade guide](https://github.com/laravel/rust-framework/blob/v0.7.0/docs/upgrade.md).
- Dependencies: thiserror 2.0.27 (lockfile).

## 0.6.0 — 2026-12-24

- `subscription.updated`, `subscription.paused` and `subscription.canceled` webhooks are applied in the order they occurred: a new nullable `subscriptions.last_event_at` column keeps the `occurred_at` of the newest one applied (and of `subscription.created`), and an older webhook that arrives later, such as a retry, is skipped and logged instead of undoing newer state. `WebhookReceived` and `WebhookHandled` are still dispatched for it; the subscription's own event isn't. The check and the update run in one transaction. Webhooks without `occurred_at` are applied as before. Cashier Paddle applies whichever webhook arrives last; follows up #2.
- New migration `2026_12_24_000001_add_last_event_at_to_subscriptions_table`. Applications that run their own copies of the migrations (`ignore_migrations()`) add it with `cashier:publish --migrations`, or add the column themselves.

## 0.5.0 — 2026-12-24

- Requires laravel-rust 0.5 (`laravel-rust = "0.5"`). No code changes: the crate uses none of the APIs 0.5 changed. 0.5 runs a query once more when the database connection drops, writes included; the webhook's inserts are covered by the unique `paddle_id` columns of customers, subscriptions and transactions and the unique `(subscription_id, price_id)` of subscription items, so a retried insert fails instead of writing a second row. See the [laravel-rust upgrade guide](https://github.com/laravel/rust-framework/blob/v0.5.0/docs/upgrade.md) for the application side.
- Security: the webhook route now fails closed. Without `PADDLE_WEBHOOK_SECRET` it rejects every webhook with a `403` and logs an error, instead of handling unsigned requests as Paddle events (anyone could post `subscription.created` or `transaction.completed`). Set `CASHIER_WEBHOOK_VERIFY=false` to accept unsigned webhooks for local testing; a configured secret is always checked. Thanks @Mechazawa, #2.
- Signatures dated more than five seconds in the future are rejected, as old ones were.

## 0.4.0 — 2026-12-17

- Requires laravel-rust 0.4 (`laravel-rust = "0.4"`; array choices in validation rules, `load_where` on models, a lowercase `Ulid` type). The crate uses none of the changed APIs, so there are no code changes; see laravel-rust's upgrade guide for the application side. Support laravel-rust 0.4, thanks @MElkmeshi, #1.

## 0.3.0 — 2026-12-09

- Requires laravel-rust 0.3 (unified database API without sqlx; CSRF token mismatches answer `403`). The package's migrations now take `laravel::db::Transaction`, so applications on laravel-rust 0.2 stay on the previous release.

## 0.2.0 — 2026-12-04

- Requires laravel-rust 0.2. Its `laravel::db::migrations!` macro is now declared at module level (`laravel::db::migrations!(fn migrations = "...");`), so applications on laravel-rust 0.1 stay on the previous release.

## 0.1.0 — 2026-12-02

First release.
