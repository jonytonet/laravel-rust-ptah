# laravel-rust-ptah-webhooks

Webhooks for [laravel-rust-ptah](https://crates.io/crates/laravel-rust-ptah), the admin panel and low-code CRUD
for Laravel for Rust.

```bash
cargo add laravel-rust-ptah-webhooks
```

```rust
PtahServiceProvider::new().plugin(ptah_webhooks::Webhooks::new())
```

It sends the records that change to other systems. Two screens, only for a MASTER (or for everyone, with the
permissions module off and `PTAH_STRUCTURE_EDITOR=true`): **Webhooks**, with who receives what, and
**Deliveries**, with the status, the attempts, the answer, and the action "Send again". Run `laravel migrate`
after you add it, and keep `laravel queue:work` and the schedule running.

Each delivery is a `POST`:

```text
X-Ptah-Event: updated
X-Ptah-Delivery: 42
X-Ptah-Timestamp: 1798560000
X-Ptah-Signature: sha256=5f0c...

{"event": "updated", "screen": "orders", "record_id": "7", "company_id": 1, "user_id": "3",
 "before": {...}, "after": {...}, "changes": {"status": ["open", "paid"]}, "occurred_at": "2026-12-29T12:00:00Z"}
```

- **Signature.** The HMAC-SHA256, with the secret of the webhook, of the timestamp, a dot, and the body.
  `ptah_webhooks::verify(secret, timestamp, signature, body)` checks it and refuses what is more than 5 minutes old. The secret is
  typed in the form, stored encrypted, and never shown again.
- **Nothing is lost.** The delivery is stored in the transaction of the record. The queue sends it, and
  `ptah:webhooks-send`, every minute, takes what is waiting. The same delivery may arrive twice: compare
  `X-Ptah-Delivery`.
- **Attempts.** Any answer other than 2xx is tried again after 1 minute, 5 minutes, 30 minutes, and 2 hours. After
  the fifth attempt it is "failed", and the MASTERs get a notification, once a day for each webhook.
- **Addresses.** Only https, and never the internal network, checked when connecting. Redirects are not followed, and
  no proxy is used. The `local` and `testing` environments accept any address. For a system of your own network:
  `Webhooks::new().allow(&["erp.internal"])`.
- **What is sent**: the whole record, without the hidden columns of the screen. A webhook of one company receives only
  the records of that company.
- **Cleaning.** `ptah:webhooks-prune`, every day, deletes the finished deliveries of more than 30 days ago
  (`.keep(days)`).

Messages are in English or Portuguese, after `PTAH_LOCALE`.

## License

MIT
