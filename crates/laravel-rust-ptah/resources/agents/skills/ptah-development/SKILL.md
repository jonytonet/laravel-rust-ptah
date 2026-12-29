---
name: ptah-development
description: Build and change a Laravel for Rust app that uses laravel-rust-ptah (the `ptah` crate) — screens registered in src/ptah_screens.rs and configured in crud_configs, the PtahServiceProvider API (gates, hooks, bulk handlers, searchdropdown sources, masks, menu, widgets, settings), the optional modules (auth, company, permissions, notifications, menu), the @ptah-ui/kit pages and the diagnostic commands. Use whenever creating or modifying an entity, screen, module, permission or page in a ptah-based Rust app.
---

# Developing with laravel-rust-ptah

`laravel-rust-ptah` gives a Laravel for Rust app config-driven CRUD screens. Three pieces, always:

1. **The screen** — `Screen::new("<key>", "<table>")` in `src/ptah_screens.rs`, registered on the
   provider (`.screens(crate::ptah_screens::screens())`). The key is what the API URL uses
   (`/ptah/api/crud/<key>`); the client never names the table. `.page("/path")` gives it a page
   (`Ptah/Crud`), `.gate(G)`, `.hooks(H)`, `.history()`, `.attachments()`, `.label`, `.icon`,
   `.hide_from_menu()`.
2. **The config** — one row in `crud_configs` (`model` = the table, `route = ""`), the same JSON as
   the PHP package: `cols`, `customFilters`, `contitionStyles`, `joins`, `permissions`,
   `uiPreferences`, `exportConfig`, `bulkActions`, `kanbanConfig`, `calendarConfig`,
   `masterDetail`, `notifications.rules`... Without a row the screen lists every column of the
   table (all filterable).
3. **The frontend** — `@ptah-ui/kit` (React) through `resources/js/pages/Ptah/*.tsx` and the persistent
   layout `resources/js/ptah/layout.tsx`, written by `laravel ptah:install`.

Start every session with `laravel ptah:map` and read `laravel ptah:screen <table>` before touching a
screen. Never guess option names: `laravel ptah:docs column` (or filter, style, action, join, mask).

## The provider

```rust
providers.add(
    ptah::PtahServiceProvider::new()
        .auth::<crate::models::User>()               // login, 2FA, profile (optional)
        .screens(crate::ptah_screens::screens())
        .menu(ptah::MenuItem::link("Painel", "/dashboard").icon("bx bx-home"))
        .bulk_handler("Orders", OrdersBulk)          // bulkActions[].method = "Orders@close"
        .lookup_source("Breeds", Breeds)             // colsSDTipo = service
        .mask_preset("br")                           // or PTAH_MASK_PRESETS=br
        .widget(ptah::Widget::stat("Customers").table("customers"))
        .setting("invoice_due_days", ptah::SettingDef::integer("Due days").default(30)),
);
```

- `ptah::Gate` answers `allows(request, Action)` and, optionally, `allows_ability(request, name)` for
  the named abilities of the config (`actionPermission`, `permissions.create`...). An ability nobody
  answers is denied.
- `ptah::CrudHooks`: `before_create`/`before_update` may change the data or refuse
  (`HookError::abort("reason")`, `HookError::fields(...)`); `after_*` may return a redirect;
  `before_delete`/`deletion_blocked` refuse a delete with a reason. JSON `lifecycleHooks` are never
  executed in Rust — `ptah:config:doctor` reports them.

## Modules (all off by default, as in PHP)

`laravel ptah:module company|permissions|notifications` writes the `.env` flags
(`PTAH_MODULE_*`; the menu admin is `PTAH_MODULE_MENU=true`); `laravel migrate` creates the tables. With permissions:
`permissions.permissionIdentifier` on a config gates the screen (`ptah:permission:sync` registers
the page objects), `colsPermission` hides a column, `ptah::can(&request, "key", "read")` in code,
`ptah::require_permission("key", "read")` as route middleware. `PTAH_PERMISSION_DRIVER=gate` sends the
same questions to the app's `Gate`.

## Optional features of the application

- `PTAH_GLOBAL_SEARCH=true`: search everything with Ctrl+K. The records of a screen come in with `.global_search()` on the `Screen`.
- `PTAH_CRUD_COMPARE=true`: compare the selected rows, on every screen.
- `PTAH_IMPERSONATION=true`: a MASTER enters as another user, with a reason and an audit entry. `ptah::require_own_account` locks
  your own sensitive pages, and `ptah::impersonator(&request)` says who is behind the request.
- `laravel ptah:forge Entity --service` writes `src/services/<entity>.rs`: put the rules of the entity there, and the API,
  jobs and commands share them.

## Conventions

- Generated files (`ptah:forge`, `ptah:install`) are the starting point: edit them freely; the
  installer never overwrites an edited file.
- Migrations only go forward (no `down`). A new column: `laravel ptah:field Entity add "..."`.
- Money in cents: `colsRendererCents`/`money_brl`; dates follow `colsRendererFormat`.
- Text the end user sees comes from the pt_BR/en catalogs (`PTAH_LOCALE`); command output is for
  developers.
- PostgreSQL, or MySQL 8.0 or newer. SQL that you write yourself is sent as it is.

## Diagnose instead of guessing

| Symptom | Command |
|---|---|
| A config option has no effect | `laravel ptah:config:doctor` |
| A screen errors or shows empty cells | `laravel ptah:check <table>` (`--write` round-trips a record) |
| A user sees no rows | `laravel ptah:why-empty <screen> --as=<id>` |
| A 500 | `laravel ptah:last-error --file=<log>` |
| A permission denies | `laravel ptah:permission:why <user> <key> --action=read` |
| After `cargo update -p laravel-rust-ptah` | `laravel ptah:upgrade-check` |
