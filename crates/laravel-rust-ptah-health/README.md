# laravel-rust-ptah-health

Health checks for [laravel-rust-ptah](https://crates.io/crates/laravel-rust-ptah), the admin panel and low-code CRUD
for Laravel for Rust.

```bash
cargo add laravel-rust-ptah-health
```

```rust
PtahServiceProvider::new().plugin(ptah_health::Health::new())
```

It watches the application. For a MASTER (or for everyone, with the permissions module off and
`PTAH_STRUCTURE_EDITOR=true`), a screen at `/ptah-health` has a card for each check, with its value and its last
24 hours, and a card on the dashboard counts the problems. Run `laravel migrate` after you add it, and keep the
schedule running. The screen needs `@ptah-ui/kit` 0.7.0 and the page `Ptah/Panel`, which `laravel ptah:install`
writes in a project that does not have it.

| Check | It is a problem when |
| --- | --- |
| `database` | It does not answer, or takes more than 500 ms |
| `queue` | A job has been waiting for more than 10 minutes, or one failed in the last 24 hours |
| `schedule` | It has not run for more than 10 minutes |
| `disk` | Less than 10% is free where `storage` is |
| `storage`, `cache` | What is written does not come back |
| `migrations` | One did not run |
| `debug` | `APP_DEBUG` is on in production |
| `certificate` | The one of an https `APP_URL` is not accepted, or expires in less than 15 days |
| `webhooks` | A delivery failed in the last 24 hours, with the webhooks plugin in use |

- **When.** The schedule runs them every 5 minutes and stores the last result, and 24 hours of history. The
  screen only reads them, and asks again every minute. "Check now" runs the checks. A schedule that stopped cannot tell, so the screen and the card look at it when they open.
- **Notices.** The MASTERs get one notification when a check goes wrong, and one when it is back.
- **Monitoring.** `ptah:health` runs the checks now, prints them, and exits with 1 when there is a problem.
- **Your own.** An error is a problem, and its text appears on the screen. A check has 10 seconds:

```rust
Health::new().check("erp", "ERP", || async {
    erp::ping().await?;
    Ok("Connected.".to_owned())
})
```

- **Without one of them:** `.skip(&["certificate"])`. A server that cannot open its own public address needs that one off.
- With Redis or SQS, only the default queue is watched, and SQS does not tell for how long a job waits.

Messages are in English or Portuguese, after `PTAH_LOCALE`.

## License

MIT
