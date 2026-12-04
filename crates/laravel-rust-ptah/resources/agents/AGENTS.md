## Ptah (laravel-rust-ptah) — low-code CRUD screens

This app uses `laravel-rust-ptah` (library `ptah`), the Laravel for Rust port of jonytonet/ptah. A CRUD
screen is **not** hand-written code: it is a `Screen` registered in `src/ptah_screens.rs` plus a JSON
config in the `crud_configs` table (the same JSON as the PHP package), served on ptah's headless API
(`/ptah/api/crud/{screen}`) and drawn by `@ptah-ui/kit` (`resources/js/pages/Ptah/Crud.tsx`).

### Before editing anything

- `laravel ptah:map` — entities, fields, relations, screens, menu and TODOs in one read. Start here.
- `laravel ptah:screen <table>` — one screen in ~20 lines. Read it before changing a config.
- `laravel ptah:docs <topic>` / `laravel ptah:docs --search "<words>"` — the config vocabulary
  (column, filter, style, action, join, mask) and the docs, from the installed version.
- With an MCP client, `laravel ptah:mcp` serves the same tools (ptah-map, ptah-screen, ptah-docs,
  ptah-validate-config, ptah-check, ptah-doctor, ptah-why-empty, ptah-last-error, ptah-upgrade-check).

### Where things belong

| Need | Do | Never |
|---|---|---|
| New entity + screen | `laravel ptah:forge Entity --fields="..."` (or `--db` from a table) | hand-write the migration, model, config and screen line |
| Several related entities | `laravel ptah:blueprint spec.json` | forge them in a random order (FKs) |
| New column on an entity | `laravel ptah:field Entity add "name:type"` | edit the model and forget the config |
| Change a screen (columns, filters, actions, styles, joins, settings) | `laravel ptah:config <table> --column=... --set=...` or the visual editor (the gear on the screen) | edit `crud_configs` with raw SQL |
| A rule before/after saving or deleting | `ptah::CrudHooks` on the `Screen` (`.hooks(...)`) | PHP-style `lifecycleHooks` in the JSON (the Rust engine never runs them) |
| Who may do what | `Screen::gate`, `permissions.permissionIdentifier` + `ptah:permission:sync`, `colsPermission` | checks inside the React page |
| Bulk actions, searchdropdown services, masks | `.bulk_handler`, `.lookup_source`, `.mask` on `PtahServiceProvider` | class names that do not exist in Rust |

The config key (`crud_configs.model`) is the **table** of the screen. Only the global config
(`route = ""`) is read by the Rust engine.

### After a change

- `laravel ptah:config:doctor` — audits every saved config (keys nobody reads, invalid sections).
- `laravel ptah:check` (`--write` to round-trip one record in a rolled-back transaction) — opens
  every screen through the engine and checks the config against the table.
- Something lists nothing: `laravel ptah:why-empty <screen> --as=<user id>`.
- Something broke: `laravel ptah:last-error --file=<log>` (enable `LOG_CHANNEL=stderr,daily`).
- After updating the crate: `laravel ptah:upgrade-check`.

Skills: `ptah-development` (how the pieces fit), `ptah-scaffold` (entity → screen), `ptah-config`
(the CrudConfig JSON and the CLI).
