# laravel-rust-ptah — ptah for Laravel for Rust

> **Admin panel and low-code CRUD for [Laravel for Rust](https://laravel.com/rust)** — listing
> with filters, forms and validation, permissions (RBAC), dashboard, kanban/calendar, import/export,
> AI assistant and MCP; React or Vue. A port of the PHP package
> [jonytonet/ptah](https://github.com/jonytonet/ptah): same headless JSON contract, same screen
> config (`crud_configs`), same front end ([`@ptah-ui/kit`](https://www.npmjs.com/package/@ptah-ui/kit)).

**Who it is for:** teams building back-office / ERP-style apps on Laravel for Rust who want CRUD
screens configured in the database instead of hand-written — and ptah PHP users moving an app (or a
part of it) to Rust, who can carry their screen configs over as they are.

- website: [jonytonet.github.io/ptah](https://jonytonet.github.io/ptah/#rust)
- crate: [`laravel-rust-ptah`](https://crates.io/crates/laravel-rust-ptah) (library name `ptah`)
- front end: [`@ptah-ui/kit`](https://www.npmjs.com/package/@ptah-ui/kit) on npm (React 19 or Vue 3.5) — the same package ptah PHP's React/Vue stacks are built from
- database: **PostgreSQL** (the `postgres` feature, on by default) or **MySQL 8** (the `mysql` feature)
- docs of the PHP package (the screen config reference): [jonytonet/ptah/docs](https://github.com/jonytonet/ptah/tree/main/docs)

> **Status: beta (0.x).** Laravel for Rust itself is in beta (0.7); this crate follows it. The
> API of the crate can change in a minor release (see [Versioning](#versioning)). The screen config
> and the HTTP contract are the PHP package's, and they are the stable part. Apps still on Laravel for
> Rust 0.1.x use `laravel-rust-ptah = "0.1"`.

## Requirements

- Rust **1.99** or newer (edition 2024; `rust-version = "1.99"`)
- Laravel for Rust **0.7 or newer** (tested with 0.7.0) and its CLI (`laravel`). For an older one,
  update it first (see [Versioning](#versioning))
- PostgreSQL (column metadata is read from `information_schema`, schema `public`), or MySQL 8.0 or newer
  (see [MySQL](#mysql))
- Node.js + npm for the front end (Vite, Inertia; React 19 or Vue 3.5)

## From zero to a CRUD screen

```shell
# 1. A Laravel for Rust app (the Laravel CLI; pick Rust or pass --rust)
laravel new my-app --rust
cd my-app

# 2. The crate
cargo add laravel-rust-ptah        # or, in Cargo.toml: laravel-rust-ptah = "0.10"
```

3. Register the provider in `src/app.rs` (a package's commands only exist once its provider is
   registered):

```rust
Application::configure()
    .with_providers(|providers| {
        providers.add(ptah::PtahServiceProvider::new());
    })
    // ...
```

```shell
# 4. The installer (idempotent: running it again breaks nothing)
laravel ptah:install                 # React (the skeleton's stack)
laravel ptah:install --stack vue     # or Vue (swaps the Inertia entry to Vue)
#    --skip-npm: do not run npm; --no-auth: keep your own login; --ui-path ../ptah-ui: a local @ptah-ui/kit checkout

# 5. The tables (crud_configs, ptah_exports; with the auth module: the 2FA/photo columns in users
#    and user_preferences; with PTAH_MODULE_MENU=true or PTAH_MENU_DRIVER=database: menus)
laravel migrate

# 6. A screen: migration, model, the config in crud_configs and the line in src/ptah_screens.rs
laravel ptah:forge Product --fields="name:string(120),price:decimal(10,2),active:boolean:default(true)"
laravel migrate

# 7. Front end and server
npm run build
laravel serve          # or: cargo run -- serve --port 8417
```

The first user, an administrator, comes with the permissions module, which shows the password once:

```shell
laravel ptah:module permissions
laravel migrate
laravel ptah:seed-defaults
```

Open `/login`, then `/products`. On Windows, see [Windows](#windows) (`cargo run -- <command>`).

With `--ui-path` (a local checkout of `@ptah-ui/kit`), run `npm run build` in the checkout first (and
after each change; `npm run dev` rebuilds on change), and let Vite read outside the app:
`server: { fs: { allow: ['.', '../ptah-ui'] } }` and `resolve: { dedupe: ['react', 'react-dom'] }`
(`['vue']` for Vue). The installer reminds you at the end.

## Features

| Area | What you get |
| --- | --- |
| Install and stacks | `ptah:install` (React or `--stack vue`), `@ptah-ui/kit` pages, persistent Inertia layout, error pages, theme on the first frame |
| Listing | Search, per-type filter operators, quick dates, custom filters (`whereHas`, aggregates), saved filters, relations without models, JOINs, every PHP renderer, conditional row styles, totals, group breaks, `groupBy`, row and bulk actions, trash, per-user preferences |
| Form and validation | Searchdropdowns (model, cascade, service), masks, money in cents, uploads, computed fields (`colsOnChange`), the PHP validation rules (cpf, cnpj, unique…), lifecycle hooks, form drafts |
| Permissions and auth | Optional companies + RBAC (roles, pages, objects, column permissions, audit) or your own `Gate`; login, forgot/reset password, 2FA (TOTP, e-mail code, recovery codes), profile, sessions |
| Dashboard | `stat`, `trend`, `breakdown`, `latest` widgets declared in the provider, per company/user cache |
| Boards and detail | Kanban (locked columns, transitions, cards painted by `contitionStyles`), calendar, card view, master/detail child screens |
| Records | History, attachments, import (CSV/XLSX/XLS), export (XLSX, PDF, print; queued for large volumes) |
| Config and CLI | Visual config editor (the gear), `ptah:config`, `ptah:config:doctor`, `export-all`/`import-all` (PHP-compatible), `ptah:field`, `ptah:blueprint`, `ptah:forge` (`--db`, `--api`, `--service`, `--factory`) |
| Shell | Menu (`config` or `database` driver, admin screen, `ptah:menu-sync`), personal menu, company switcher, notification bell, system settings |
| AI and agents | Optional AI assistant (12 providers, tools, confirmable actions, streaming), MCP server, agent skills, JSON Schema for IDEs |
| Plugins | A small contract for extensions, and three crates: `laravel-rust-ptah-br` (CEP, CNPJ, CPF, phone, and Pix key), `laravel-rust-ptah-webhooks`, and `laravel-rust-ptah-health` |
| Diagnostics | `ptah:map`, `ptah:screen`, `ptah:check`, `ptah:why-empty`, `ptah:last-error`, `ptah:upgrade-check` |
| Language | Server and screens in `en` or `pt_BR` (`PTAH_LOCALE`) |

## Compatibility with ptah PHP

- **Same contract.** The HTTP API (`/ptah/api/crud/{screen}` and the shell/admin routes) answers the
  JSON the PHP `HeadlessApi` answers; `@ptah-ui/kit` runs unchanged on both. A parity campaign compared
  ~680 calls JSON to JSON (and 13 exported files cell by cell / page by page) between ptah PHP 1.67.7
  and this crate on the same PostgreSQL database, light and dark mode; every difference found was
  fixed on the side that was wrong.
- **Same config.** `crud_configs` holds the PHP JSON. `laravel ptah:config:export-all` /
  `import-all` read each other's files (the Rust export adds `"table"`, which PHP ignores).
- **Accepted differences:** the body of a bare 404 (`''` vs `Not Found`); `''` vs `null` inside
  `BETWEEN` lists (PHP's `ConvertEmptyStringsToNull`); the export link is relative here, absolute in
  PHP; `hints.traitMissing` of the config editor is always `false` (no trait needed in Rust).
- **By design (no PHP classes in Rust):** the CLI `{model}` and the editor key are the screen's
  table (a registered screen key or the PHP model name also work); hooks are code (`ptah::CrudHooks`),
  not names in the config; `colsMetodoCustom` calls a function the app registers under the config's
  name (`cell_method`); there are no `$fillable`/accessors (the engine writes every real form
  column; `colsGravar` absent = written); relations are resolved from the database, not from models.
- Details per area are in the sections below ("Differences from PHP") and in the
  [CHANGELOG](https://github.com/jonytonet/laravel-rust-ptah/blob/main/CHANGELOG.md).

## What `ptah:install` does

Each step only acts if it was not done yet; a generated file is only replaced if it is still exactly
a previous version generated by ptah (an edited file is left alone, and the command says so).

- `src/ptah_screens.rs` and `pub mod ptah_screens;` in `src/lib.rs`;
- `src/app.rs`: the provider with `.screens(crate::ptah_screens::screens())`,
  `.auth::<crate::models::User>()` and `auth.discover("ptah")` in `with_auth` (ptah's login page for
  `Authenticate`);
- the pages: `resources/js/pages/Ptah/{Login,ForgotPassword,TwoFactor,ResetPassword,Profile,Crud,Dashboard,Exports}.tsx`,
  `resources/js/pages/Ptah/Admin/*.tsx` (companies, RBAC, menu, settings, AI providers) and
  `resources/js/ptah/layout.tsx` (`PtahLayout` as the persistent Inertia layout) — `.vue` pages and
  `resources/js/ptah/PtahShell.vue` with `--stack vue`;
- `resources/views/app.html`: `<meta name="csrf-token">`, the icons (Boxicons),
  `<html {{ ptah_html_attributes() }}>` and `{{ ptah_head() }}` at the end of `<head>`;
- `resources/views/errors/{403,404,419,429,500,503}.html` (each `{% extends "ptah::errors.layout" %}`);
- `src/http/middleware/handle_inertia_requests.rs`: the skeleton's `error_page()` (`Some("Error")`)
  becomes `None` (otherwise the Inertia `Error` component would replace the error views); a custom
  `error_page()` is kept, with a warning;
- `src/routes/channels.rs`: `ptah::notification_channels(channel)` (the real-time bell channel);
- `npm install @ptah-ui/kit` (or the `--ui-path` checkout).

The commands answer in English. The comments of the files they generate are still in Portuguese; the files
are yours to edit.

### `ptah:forge`

```shell
laravel ptah:forge Entity --fields="name:type[:modifier...],..." [--table=name] [--no-soft-deletes] [--no-menu] [--force]
laravel ptah:forge Entity --db [--api] [--service] [--factory]     # from a table that already exists
```

- `--db`: the fields come from the table's `information_schema` (type, length, precision, null,
  simple DEFAULT); no migration; `deleted_at` turns on the trash.
- `--api`: `src/http/handlers/<entity>_api.rs` (paginated index of 25, show, store, update with only
  what was sent, destroy that sets `deleted_at` when there is a trash), validated fill structs, the
  routes in `src/routes/api.rs` (`/api/<table>`) and OpenAPI 3.1 in `docs/openapi/<table>.json`. The
  `api` group has no session: swap the generated `Authenticate` for `Authenticate::via::<YourGuard>()`.
- `--service`: `src/services/<entity>.rs`, with list, find, create, update, and delete. The API of `--api`
  goes through it, so the rule you write there also serves jobs, commands, and other handlers.
- `--factory`: `#[factory(Entity)]` at the end of the model and `database/seeders/<table>.rs`
  (`laravel db:seed <table>`).
- `--no-menu`: `.hide_from_menu()` on the screen.

Types: the PHP names (`string(n)`, `char(n)`, `text`, `longText`, `integer`/`int`, `bigInteger`,
`unsignedBigInteger`, `smallInteger`, `tinyInteger`, `decimal(p,s)`, `float`, `double`,
`boolean`/`bool`, `date`, `datetime`, `timestamp`, `time`, `json`, `jsonb`, `enum(a|b)`,
`foreignId`). Modifiers: `nullable`, `unique`, `index`, `default(value)` / `default=value`,
`label=Label`. A `foreignId` gets a real FK (`references`, cascade/null on delete) and every `*_id`
bigint an index. The model gets `#[model(table = "...")]` when the table is not the conventional one.
It writes `database/migrations/<date>_create_<table>_table.rs`, `src/models/<entity>.rs`, the config
in `crud_configs` (the PHP `CrudConfigGenerator` defaults: export on, totals, `permissionIdentifier`
`page{Entity}`, date-range filters…) and `Screen::new("<table>", "<table>").page("/<table>")` in
`src/ptah_screens.rs`.

## The provider API

```rust
use ptah::{AuthOptions, MenuItem, PtahServiceProvider, Screen};

providers.add(
    PtahServiceProvider::new()
        // login, forgot password, 2FA, profile (optional); .auth::<U>() uses the defaults
        .auth_with::<crate::models::User>(AuthOptions::default().home("/products"))
        // menu items before the automatic screens (`config` driver)
        .menu(MenuItem::link("Dashboard", "/dashboard").icon("bx bx-home"))
        .menu(MenuItem::group("Records").icon("bx bx-folder")
            .child(MenuItem::link("Customers", "/customers")))
        // screens: API key, table, page, gate, menu label/icon
        .add(Screen::new("products", "products").page("/products").label("Products").icon("bx bx-cube"))
        .add(Screen::new("report", "orders").gate(ReadOnly).hide_from_menu())
        .screens(crate::ptah_screens::screens()),
);
```

- `Screen::new(key, table)`: `.page(path)` (the Inertia page `Ptah/Crud`; without it, API only),
  `.gate(G)`, `.label(..)`, `.icon(..)`, `.hide_from_menu()`, `.hooks(H)`, `.history()`,
  `.attachments()`, `.config_route("sales/open")` (reads the config of that route, as PHP's
  `->configRoute()`), `.hidden(&["secret"])` (PHP's model `$hidden`, see [Security](#security)),
  `.password_without_hash("secret")` (see [Form](#form)) and `.component("Hub/Agents")` (the app's own
  Inertia page for this screen instead of `Ptah/Crud`, with the same props — PHP's `pages` map of
  `ptah-app`). The client only knows the key.
- `ptah::Gate`: `fn allows(&self, request, action: ptah::Action) -> GateFuture` with
  `Action::{Read, Create, Update, Delete}`. Without a gate, a logged-in user can do everything on the
  screen. `fn allows_ability(&self, request, ability: &str)` (optional) answers the named abilities of
  the config (`actionPermission` of a row action, `permission` of a bulk action,
  `permissions.create|edit|delete|restore|export|history|attachments`). As Laravel's `Gate::allows`,
  an ability nobody defined is denied.
- `.hooks(H)` (`ptah::CrudHooks`): `before_create`/`before_update` (change the data or refuse:
  `HookError::abort("reason")` becomes `errors._general`, `HookError::fields([..])` a field error),
  `after_create`/`after_update` (`Ok(Some(url))` is the `redirect` of the save result),
  `before_delete` and `deletion_blocked` (PHP's `GuardsDeletion`: the reason goes in a toast; a bulk
  delete leaves the blocked rows in `remaining`).
- `.bulk_handler("Name", handler)`: the `ptah::BulkActionHandler` that the config names in
  `bulkActions[].method` (`"Name@key"`); the ids arrive re-scoped by the screen.
- `.mask_preset("br")` (or `PTAH_MASK_PRESETS=br`) and `.mask("zip_us", &["00000", "00000-0000"], "digits")`
  (PHP's `PtahMask::preset`/`define`): `0` digit, `A` letter, `*` either; what is stored: `digits`,
  `alnum`, `upper`, `lower`, `trim`, `decimal`, `raw`. No preset is on by default, as in PHP.
- `.lookup_source("Name", S)` (`ptah::SearchDropdownSource`): a searchdropdown in `service` mode.
- `.cell_method("CellFormatter\\dateTime", f)`: the function behind a `colsMetodoCustom` (see
  [Computed cells](#computed-cells-colsmetodocustom)).
- `.action_visibility("App\\CrudActions\\Financial\\PodeBaixarTitulo", |row| ...)`: the function behind an
  `actionVisibleWhen: "@App\\CrudActions\\Financial\\PodeBaixarTitulo"`. It receives the row (without denied or
  hidden columns) and returns `bool`; the name matches without the leading `@`/`\\` and case-insensitively.
  Not registered (or panicking): the action stays hidden (fail closed) and a `tracing::warn!` is
  logged once per name; `ptah:check` warns about it.
- `AuthOptions`: `home(..)` (default `/dashboard`), `remember_me(bool)`, `two_factor(bool)`,
  `session_protection(bool)` (all `true`), `profile_photo_disk(..)` (`public`), `dashboard(url)`
  (use the app's own dashboard), `locale(..)` (over `PTAH_LOCALE`; prefer the env).
- `.user::<U>()`: the app's user for the layout when the app keeps its own login.
- `.widget(..)` / `.widget_in("group", ..)`, `.setting(..)` / `.settings(..)`, `.ai_tool(..)`,
  `.ai_command(..)`, `.gate(..)` (the `gate` permission driver) — see the sections below.
- `ptah::layout_props(&request)`: the `ptah` prop for an app page that uses the same layout.
- `ptah::clear_menu_cache()`; `ptah::PtahConfig` / `ptah::MenuConfig` in `with_config`
  (`config.section_mut::<ptah::PtahConfig>().locale = "en".into()`).

Routes: the API under `/ptah/api/crud/{screen}` (schema, listing, create, show, store, update — PUT
or multipart POST —, destroy, duplicate, restore, preferences, saved-filters, columns,
columns/reset, bulk, export, lookup/{field}, filters/meta|url|by-cell|labels, form/change,
form/triggers, form/draft, kanban, calendar, {id}/move, {id}/details, {id}/history,
{id}/attachments, import, config…), the one-time export download `/ptah/export/download/{token}`,
print `/ptah/print/{token}`, the queued export file `/ptah/export/file/{id}`, the exports panel
`/ptah/exports`, the layout (`/ptah/api/menu`, `/ptah/api/me`, `/ptah/menu/personal`), the dashboard
`/ptah/api/dashboard`, and with the auth module `/login`, `/forgot-password`,
`/reset-password/{token}`, `/two-factor-challenge`, `/profile`, `/ptah/api/auth/*` and
`/ptah/appearance/theme-mode` — the same paths as ptah PHP.

## Listing

The listing engine reads the same `crud_configs` keys as PHP and answers the same contract (`Schema`,
`Listing` with `data/meta/state/totals/breaks/messages`, `Preferences`):

- **Filters**: the panel (`colsIsFilterable`) with PHP's operators per type — text (contains, not
  contains, =, ≠, starts/ends with and negations, empty, has value), number (= ≠ > ≥ < ≤ between,
  empty, has value; `4,5` and `4.5` both read; a value that is not a number matches nothing), select
  (is / is not; `colsFilterMultiple`: any of / none of), searchdropdown, dates `_start/_end` (and the
  legacy `_from/_to`) with an operator per end, quick dates (`quickDateColumn`), `customFilters`
  (direct, `whereHas`, `aggregate`; `type` or the alias `colsFilterType`), link filters `?f[...]`
  (the banner's `/filters/url` sends each value as the option's label and the operator in words:
  `except Delivered, Cancelled`; `urlFiltersTitle` names the banner),
  advanced search, "filter by this value", saved filters. Money in cents (`colsRendererCents`) is
  filtered in currency units; `colsMaskTransform`/`colsMask` normalize what is typed.
- **Tabs with a count.** `"tabs": [{"key": "late", "label": "Late", "color": "danger", "filters": [{"field":
  "due", "operator": "<", "value": "{today}"}]}]` puts tabs over the listing: "All 40, Late 3". From the
  command line: `--tab="late:label=Late:color=danger:where=due < {today};status IN open,partial"`.
- **Charts over the listing.** `"charts": [{"key": "month", "type": "trend", "label": "Revenue", "aggregate": "sum", "field":
  "total", "format": "money", "date_field": "issued_at", "group": "month", "days": 365}, {"key": "status", "type":
  "breakdown", "label": "By status", "group_by": "status"}]` draws bars that count what the listing shows, with its
  search, filters, tab, and permissions. A click on a bar filters the listing and the other charts, and another click takes
  the filter off. They load after the records, and each person may hide them. `group_by` also takes a column of a
  `belongsTo` relation (`customer.name`), `limit` says how many bars come before "Others" (5, up to 20), and `labels` names
  the values. `style` draws a `trend` as `bar`, `line`, or `area`, and a `breakdown` as `bar` or `donut` (`count` and
  `sum` only). From the command line:
  `--chart="status:type=breakdown:style=donut:label=By status:group_by=status:labels=open=Open;paid=Paid"`. A chart over a column the
  person may not read does not show, and `ptah:config:doctor` says what is wrong with one.
- **Several related records.** `"colsTipo": "manytomany"` links a record to many others, such as the tags of a
  product: `"colsPivotTable": "product_tag", "colsPivotForeign": "product_id", "colsPivotRelated": "tag_id"`, with
  `colsSDModel` and `colsSDLabel` for the related record.
- **Lists inside a record.** `"colsTipo": "repeater"` keeps a list of lines, such as the items of a budget, in
  one `jsonb` or text column. `"colsRepeater": "product=Product,required; qty=Quantity,number; unit=Unit,select(Box=box|Can=can)"`
  names the fields; `colsRepeaterMin` and `colsRepeaterMax` limit the lines.
- **Formatted text.** `"colsTipo": "richtext"` draws an editor (bold, headings, lists, links). The server
  writes the HTML again with a short list of tags, on saving and on opening; the listing shows one line of
  it, with bold, italic, and underline, and the exports show the text without tags.
- **Search everything (Ctrl+K).** `PTAH_GLOBAL_SEARCH=true` puts a button in the top bar: the screens of
  the menu, and the records of each screen that opts in, `Screen::new("clients", "clients").page("/clients").global_search()`.
- **Compare records.** `"compare": {"enabled": true}` adds "Compare" to the bar of the selected rows: 2
  to 10 records side by side, one line per field, with "Only differences".
- **Link to the related record.** `"colsRelacaoLink": "clients"` turns the text of a relation into a
  link to `/clients?f[id]=<key>`. It stays plain text for a person who may not read that screen.
- **Relations without models**: `colsRelacao` (dotted = nested), `colsRelacaoExibe`,
  `colsRelacaoBusca`, `colsRelacaoNested`, resolved against the database: (1) on the first step, the
  optional `relations` key of the config (Rust extension:
  `"relations": {"customer": {"table": "clients", "foreignKey": "client_id", "ownerKey": "id"}}`,
  `"type": "hasMany"`); (2) belongsTo by Laravel's convention (`<rel>_id` → `plural(rel)`); (3)
  hasMany (`rel`, `plural(rel)` or `<singular(screen)>_<rel>` with `<singular(screen)>_id`). A
  relation that does not resolve does not exist for the screen. Search and filters use `EXISTS`;
  sorting by a relation, a `LEFT JOIN`.
- **`joins`** and **`colsSource`**: only real tables and columns (`table.column`) get in.
- **Renderers** (escaped HTML, the same markup as PHP): badge, pill (named colours or a hex — the
  `pc-hexbadge` with a readable ink), boolean, money, date, datetime, link, image, truncate, number,
  progress, rating, color, code, filesize, duration, qrcode, the legacy `colsHelper`, `colsCellStyle`
  (with `{{column}}`), `colsCellClass`, `colsCellIcon`, `contitionStyles` (rows and cards; the front
  end picks a readable text colour and the `--pc-row-ink` of the row's buttons), `configLinkLinha`
  (`/pets/%pet_id%`: `%field%` filled and URL-encoded like a link action, never a hidden column; a
  field that comes out empty leaves the row without a link).
- **Computed cells** (`colsMetodoCustom`): a function of the app (see
  [below](#computed-cells-colsmetodocustom)).
- **Totals** (`totalizadores`), **group breaks** (`groupBreak`, `groupBreakPeriod`) with subtotals,
  **`groupBy`** + `groupByAggregates`.
- **Row actions** (`colsTipo: action`: link, javascript, livewire → `action`, `%id%`/`%field%`,
  confirmation, colour, icon, `actionPermission`, per-row visibility, see below), **bulk actions** (delete, restore, force delete and
  configured ones) and the **trash** (`trashed=1`). Extension: `"selectAllMatching": true` in the
  `bulk` body selects the whole listing (up to 1000).
- **Per-row action visibility** (`actionVisibleWhen`): either a list of rules
  `[{ "field", "condition", "value" }]` (all must match) or a text starting with `@` naming a
  function registered with `.action_visibility(..)`. Conditions are those of `contitionStyles`
  (`==`, `!=` as text; `>`, `<`, `>=`, `<=` as numbers; `*`; aliases `eq`, `ne`, `lt`, `gt`, `lte`,
  `gte`, `=`, `always`, `any`, `true`) plus `in` / `not in` (aliases `not_in`, `nin`), whose `value` is
  a list or a comma-separated text, compared as text. It fails closed: a field missing from the row
  (including denied or hidden columns), an invalid condition or an unregistered function hides the
  action. The listing reads every column of the table, so a rule may use a column that is not
  shown. `actionWhenHidden: "disable"` keeps the action in the row's `actions` JSON with
  `"disabled": true`, `"value": ""` (nothing executable reaches the browser) and `"reason"` (from
  `actionDisabledReason`, else the `row_action_unavailable` message); otherwise (`"hide"`, the
  default) it is left out. Every action carries `"disabled"` and `"reason"` (`false` / `null` when
  visible).
- **Preferences** per user and table in `user_preferences` (`crud.{table}`, PHP's 2.3.0 format):
  columns (visible, order, widths), view mode, density, page size, page, sort, search history, saved
  filters; `restore=1` reopens where the user left off, `remember=1` saves what the request applied.
  Screens of the same table share them (as PHP's `crud.{Model}`).

### Computed cells (`colsMetodoCustom`)

In ptah PHP, `"colsMetodoCustom": "CellFormatter\\dateTime(%created_at%, 'd/m/Y H:i')"` calls
`App\Services\CellFormatter::dateTime()`. Rust has no class to call by name, so the app registers a
function under the **same name** and the config carries over unchanged:

```rust
use laravel::time::civil::DateTime;
use serde_json::{Map, Value};

/// `CellFormatter\dateTime(%created_at%, 'd/m/Y H:i')`: stored in UTC, shown in Brasília time.
fn date_time(args: &[Value], _row: &Map<String, Value>) -> String {
    let text = args.first().map(ptah::cell_arg_text).unwrap_or_default();
    if text.is_empty() {
        return String::new();
    }
    // The row holds the database text: "2026-10-01T12:00:00" (timestamp) or with a trailing "Z".
    let Ok(dt) = text.trim_end_matches('Z').replacen(' ', "T", 1).parse::<DateTime>() else { return text };
    let Ok(local) = dt.in_tz("UTC").and_then(|utc| utc.in_tz("America/Sao_Paulo")) else { return text };
    // The PHP format 'd/m/Y H:i' (2nd argument) mapped to strftime; one fixed format also works.
    let format = args.get(1).map(ptah::cell_arg_text).unwrap_or_else(|| "d/m/Y H:i".into());
    let strftime: String = format.chars().map(|c| match c {
        'd' => "%d".into(), 'm' => "%m".into(), 'Y' => "%Y".into(), 'H' => "%H".into(),
        'i' => "%M".into(), 's' => "%S".into(), '%' => "%%".into(), other => other.to_string(),
    }).collect();
    local.strftime(&strftime).to_string()
}

/// `CellFormatter\json(%payload%)`: a JSON object as "key: value, key: value".
fn json(args: &[Value], _row: &Map<String, Value>) -> String {
    let raw = args.first().cloned().unwrap_or(Value::Null);
    let value = match &raw {
        Value::String(s) => serde_json::from_str(s).unwrap_or(raw.clone()),
        _ => raw.clone(),
    };
    match value {
        Value::Object(o) => o.iter().map(|(k, v)| format!("{k}: {}", ptah::cell_arg_text(v))).collect::<Vec<_>>().join(", "),
        other => ptah::cell_arg_text(&other),
    }
}

PtahServiceProvider::new()
    .cell_method("CellFormatter\\dateTime", date_time)
    .cell_method("CellFormatter\\json", json)
```

- **The name**: `"CellFormatter\\dateTime"`, `"App\\Services\\CellFormatter\\dateTime"` and
  `"CellFormatter/dateTime"` are the same; case does not matter (as PHP classes and methods).
- **The arguments** are parsed exactly as PHP's `resolveCustomMethod` (`str_getcsv`, then per token):
  `%field%` is the row's value (`""` when null, missing, or a column the user may not see), `'text'`
  and `"text"` are literals (a comma inside single quotes splits, as in PHP; use `"a, b"`), a number
  becomes a number (`3`, `-2.5`, `1e3`), anything else is the token's text. Each argument is a
  `serde_json::Value`; `ptah::cell_arg_text` gives PHP's `(string)` (null/false → `""`, true → `"1"`).
  The second parameter is the whole row (the screen's columns, as the database returns them).
- **The result** is escaped; `"colsMetodoRaw": true` keeps it as HTML (opt-in: escape what comes
  from the row yourself). It wins over every other cell key, in the listing, the group-break heading
  and print; the column is not sortable (as in PHP).
- **Not registered** (or a function that panics): the cell shows the value, as before; `ptah:check`
  and `ptah:screen` warn: `colsMetodoCustom "X" is not registered`.
- Differences from PHP: a date argument is the database text, not a Carbon (convert it as above);
  `%relation.field%` only reads nested JSON in the row (no Eloquent relations); an unregistered
  method shows the value escaped once (PHP escapes it twice). As in PHP, the Excel/PDF files and the
  kanban/calendar cards use the stored value; print uses the method.

## Form

- **Searchdropdown**: model mode (`colsSDModel`/`colsSdTable`, `colsSDLabel` — also through a
  relation, `"colsSDLabel": "customer.name"` —, `colsSDValor`, `colsSDOrder`, `colsSDLimit`,
  `colsSDFilters`, `colsSDArraySearch`, `colsSDInitWithData`), cascade (`colsSDDependsOn` +
  `colsSDFilterColumn`), extra lines (`colsSDLabelTwo|Three`) with masks (`colsSDMaskOne|Two|Three`)
  and the service mode. Opening a record brings each value's label in `labels`; saving checks the
  value is one the dropdown would offer.
- **Masks**: `schema.form` carries `mask`, `maskPatterns`, `maskPlaceholder`, `inputMode`,
  `maxLength`, `emptyNull`; on save, the registered mask's rule, `colsMaskTransform` and
  `colsMaskEmpty`.
- **Money in cents** (`colsRenderer: money` + `colsRendererCents`): shown as money, stored as cents;
  the form edits the stored integer, as PHP.
- **Computed fields** (`colsOnChange`): `POST form/change` runs the formula in the language of
  `symfony/expression-language` (as PHP), with a closed evaluator of its own (no `eval`, no objects):
  `data`, `value`, literals, `?.`, `??`, `?:`, ternary, Symfony's operators and precedence (`~`,
  `in`, `contains`, `starts with`, `matches`, `..`…), functions `merge`, `now`, `upper`, `lower`,
  `slug`, `uuid`; PHP 8 arithmetic. A map result becomes the form data
  (`merge(data, {'total': (data['qty'] ?: 0) * (data['price'] ?: 0)})`). Changing a parent clears the
  dependent searchdropdowns.
- **Required (`*`)**: `colsRequired`, or a NOT NULL column without DEFAULT (PHP's `fieldIsRequired`).
  A NOT NULL boolean is a `switch`; a new form opens with the column's DEFAULT.
- **Select order**: `colsSelectOrder` (written on every save, since jsonb reorders keys), then the
  `value`s of `colsRendererBadges`, then `colsSelect` as a list. The board follows the same order;
  `kanbanConfig.columns` (a list of values) sets its own.
- **Rules** (`colsValidations`): min, max, minLength, maxLength, digits, digitsBetween, between, in,
  notIn, email, url, integer, numeric, alpha, alphaNum, regex, after/before (date, `today`,
  `tomorrow`, `yesterday`), confirmed, `unique:table,column[,ignore]`, dateFormat, cpf, cnpj, phone,
  ncm — with the Laravel validator's messages in en and pt_BR.
- **Files** (`image`, `file`): multipart; `colsUploadDisk` (`public`), `colsUploadPath`,
  `colsUploadMaxSize` (KB, 2048), `colsUploadAllowedTypes`; an `image` must really be an image, never
  SVG; replacing or clearing deletes the old file.
- **Two people on the same record** (`conflictCheck {enabled}`, default `PTAH_CRUD_CONFLICT_CHECK`, on):
  changes to different fields are both kept, with a message; when both changed the same field the update
  answers 409 and the form asks which value to keep. A kanban card already moved by another person is
  not moved again. A client that does not send `base` works as before.
- **Form draft** (`formDraft {enabled, exclude, ttlDays}`, default `PTAH_CRUD_FORM_DRAFT`): kept in
  the browser; the server says the key, the allowed fields and the record's fingerprint.
- **Read-only fields** (`colsReadonly`): shown in the form with `readonly: true`, even with
  `colsGravar: false`, and never saved (PHP's `getFormViewCols`). `colsEditableForm: false` removes the
  field from the form.
- **Passwords** (`colsTipo: password`): the field opens empty (the stored value never reaches the
  browser), left empty on an edit it keeps the current value, and a typed value is stored as a bcrypt
  hash before the hooks run, as PHP. For a secret the app must read back (an API key),
  `Screen::password_without_hash("secret")` hands the typed value to `before_create`/`before_update`
  as is, and the hook encrypts it. The listing's `value` of a password cell is `null`; import skips
  password and hidden columns.
- The form fills `created_by`/`updated_by` when the table has them.

## Plugins

A plugin adds screens, masks, field types, cell methods, lookup sources, bulk handlers, settings, AI tools,
widgets, and record listeners in one line. The contract is experimental: a minor release may change it.

```rust
PtahServiceProvider::new().plugin(ptah_br::Br::new())
```

### `laravel-rust-ptah-br`: Brazilian fields

```bash
cargo add laravel-rust-ptah-br
```

| `colsTipo` | Accepts | Stores | Fills |
| --- | --- | --- | --- |
| `br.cep` | 8 digits | digits | `street`, `district`, `city`, `state` |
| `br.cnpj` | numbers or letters, with the check digits | 14 characters, in upper case | `name`, `trade_name`, `street`, `number`, `complement`, `district`, `city`, `state`, `zip`, `email`, `phone` |
| `br.cpf` | 11 digits, with the check digits | digits | |
| `br.phone` | 10 or 11 digits, with a real area code | digits | |
| `br.pix` | CPF, CNPJ, e-mail, phone, or random key | the key as the banks write it: a phone is `+55...` | |

`colsFill` says which field receives each value, in the config or on the command line
(`zip:br.cep:fill=street=address;city=city`):

```json
{"colsNomeFisico": "zip", "colsTipo": "br.cep",
 "colsFill": {"street": "address", "district": "district", "city": "city", "state": "uf"}}
```

It writes in empty fields, and over what it wrote before. It never replaces what a person typed. When the
service does not answer in 3 seconds, the form goes on without it.

**What leaves your server**: the CEP or the CNPJ, sent to [BrasilAPI](https://brasilapi.com.br); a CEP that it
does not answer goes to [ViaCEP](https://viacep.com.br). Answers stay in the cache for 30 days. `Br::new().offline()`
turns the services off, and `.services(...)` points at your own copy.

### `laravel-rust-ptah-webhooks`: send the records to other systems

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

### `laravel-rust-ptah-health`: know when something stops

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
- **A card opens** (`@ptah-ui/kit` 0.7.0). It shows the reason, since when, and what to do; the jobs or the deliveries that failed
  in the last 24 hours, with the first line of the error; what happened in each half hour; and the problems of the
  last 30 days, with the start, the end, and the reason. A button runs only that check. Passwords and tokens in the text
  of an error become `***`. That is a search for patterns, such as `password=`: do not put a secret in the error of
  a check of your own.
- **Notices.** The MASTERs get one notification when a check goes wrong, and one when it is back.
- **Monitoring.** `ptah:health` runs the checks now, prints them, and exits with 1 when there is a problem.
- **Your own.** An error is a problem, and its text appears on the screen. A check has 10 seconds:

```rust
Health::new().check("erp", "ERP", || async {
    erp::ping().await?;
    Ok("Connected.".to_owned())
})
```

- **What to do, in your words:** `.help("erp", "Call the ERP team.")`, after `.check(...)`. It also replaces the text of a check
  of the plugin.
- **Without one of them:** `.skip(&["certificate"])`. A server that cannot open its own public address needs that one off.
- With Redis or SQS, only the default queue is watched, and SQS does not tell for how long a job waits.

### Writing one

```rust
struct Audit;

impl Plugin for Audit {
    fn name(&self) -> &str { "audit" }

    fn register(&self, r: &mut PluginRegistry<'_>) {
        r.field_type("audit.code", FieldType::new().mask(&["AAA-000"], "upper"));
        r.on_record(Audit);
    }
}

impl RecordListener for Audit {
    fn written<'a>(&'a self, ev: &'a RecordEvent) -> PluginFuture<'a> {
        Box::pin(async move {
            let row = Values::new().set("screen", ev.screen.clone()).set("record", ev.id.clone()).set("event", ev.name);
            db::table("audits").insert(row).await?;
            Ok(())
        })
    }
}
```

A screen may be a **panel**: cards in place of the listing, drawn by the page `Ptah/Panel`. Whoever reads the screen
sees it.

```rust
Screen::new("printers", "printers").panel(
    Panel::new(|| async {
        let card = PanelCard { key: "a1".into(), label: "Warehouse".into(), tone: Tone::Danger, value: "Offline".into(), ..Default::default() };
        Ok(PanelView { title: "1 problem".into(), tone: Tone::Danger, checked_at: Some(laravel::now().timestamp()), cards: vec![card] })
    })
    .action("Check now", || async { check_printers().await }),
)
```

What is wrong comes first, and `history` draws bars.

- **Names.** Two plugins that register the same name stop the application at the start, with the name of both.
  What the application registers replaces what a plugin registers.
- **Field types.** The browser, the filters, and the exports see a text with a mask. Without the plugin the
  field is read-only, and `ptah:config:doctor` says which plugin is missing.
- **Record events.** `created`, `updated`, `deleted`, `restored`, and `force_deleted`, from the form, the inline
  edit, the kanban, the bulk actions, and the import. A listener runs in the transaction of the write: what it
  stores is saved with the record, and its error undoes both. Slow work goes to a queue. Without a listener
  there is no extra query.
- The columns with secrets, and the hidden ones of the screen, are never in an event.
- `ptah::record_changed` tells the plugins about a write your own code did.

## Export and print

`exportConfig.enabled` turns the menu on; `permissions.canExport` is the permission. Formats:
`exportConfig.formats` (excel, pdf) plus Print. `POST export` applies the listing's state (search,
filters, trash, order), re-scopes a selection, respects `exportConfig.maxRows` (5000, with a "showing
the first N" note) and answers a one-time link (10 minutes, owner only, gate re-checked). The file
shows what the listing shows (relation and option labels, dates without time, the listing order) and
follows the language (`Yes`/`No`, `1,253.08` vs `1.253,08`).

- **Excel**: `rust_xlsxwriter` in constant memory; numbers as numbers, text of digits stays text.
- **PDF**: drawn with `pdf-writer` (the base Helvetica fonts, as PHP's FPDF): title, date, totals,
  header on every page, "Page X of Y", orientation (landscape over 6 columns), written page by page.
- **Print**: PHP's print view.
- **Queued export** (`exportConfig.asyncExport {enabled, excel, pdf}` + `asyncThreshold`): above the
  threshold the export goes to the `ptah.export` job, `ptah_exports` table, disk `PTAH_EXPORT_DISK`;
  the panel `/ptah/exports` (`PtahExportsPanel`) lists, downloads and removes; `ptah:export-prune` is
  scheduled hourly. Run a worker (`laravel queue:work`) and the scheduler (`schedule:work`).

## Screen features

All through the screen config (the PHP JSON) and the same API endpoints; `schema.features` tells
`@ptah-ui/kit` what is on for the user, and each endpoint checks again.

- **Kanban and calendar** (`kanbanConfig` / `calendarConfig`): `GET {screen}/kanban`,
  `GET {screen}/calendar?month=Y-m&shift=N`, `POST {screen}/{id}/move {value}` — the same listing
  (search, filters, company, locks). `kanbanConfig`: `field` (a select), `title`, `limit` (50),
  `locked`, `transitions` (`{"from": ["to"]}`), `lockedMessage`, `with`; an "invalid value" column
  collects values outside the options. Each card carries `style` (the row's `contitionStyles`), and
  the front end paints it. Moving is an edit (permission, option check, hooks, history).
  `calendarConfig`: `start`, `end`, `title`, `with`; up to 500 per month.
- **Master/detail** (`masterDetail: [{model, foreignKey, title}]`): `GET {screen}/{id}/details`
  serves child screens `{screen}..{id}.{index}` — a whole screen through the same API, with the
  parent key locked in every query and forced on every write.
- **History** (`Screen::history()` + `laravel ptah:history:install` + `migrate`): PHP's
  `ptah_record_history`. With no model events in Laravel for Rust, the engine records create, edit,
  delete, restore, bulk, move and import; `ptah::record_history(...)` for the app's own writes.
  `GET {screen}/{id}/history`.
- **Attachments** (`Screen::attachments()` + `laravel ptah:attachments:install` + `migrate`): list,
  upload (up to 10), download (streamed after the scope check), remove (soft delete), counts; private
  disk `PTAH_ATTACHMENTS_DISK`.
- **Import** (`importConfig {enabled, mode: create|upsert, key, maxRows, maxKb}`): CSV (Brazilian
  Excel: `;`, Windows-1252, BOM), XLSX, XLS; automatic mapping, review with an error per row, all or
  nothing in one transaction; select label → value, searchdropdown name → id within the company.
- **Real time** (`broadcast`): `schema.broadcast` describes the Echo listener; the app calls
  `ptah::screen_changed(&request, "screen")`; `ptah::crud_channels(channel)` authorizes the default
  private channels. In production it needs a WebSocket server: see
  [Real time in production](#real-time-in-production).

## Config editor, CLI, dashboard and menu

- **Visual config editor** (the gear of the listing, `admin/crud-config` of `@ptah-ui/kit`):
  `GET|PUT {screen}/config`, `GET {screen}/config/can`, `POST {screen}/config/preview`,
  `POST {screen}/config/audience-count`, `POST {screen}/config/actions/{action}` (the 24 actions of
  PHP's component). It writes to the screen's route. Who may configure: `ptah::can_manage_config`
  (MASTER or `read` on `crud.config` with the permissions module; without it, `PTAH_CONFIG_EDITOR=true`).
  Saving merges as PHP does and runs the schema validator (422 with `errors.config` and the JSON `path`).
- **CLI** (the PHP names, options and messages; `{model}` is the screen's table, a registered key or
  the PHP model name):

```shell
laravel ptah:config deals --column="stage:select:options=lead:Lead,won:Won:renderer=badge:badges=won|green|Won"
laravel ptah:config deals --set=displayName=Deals --permission=create=deals.create --dry-run
laravel ptah:config deals --list | --export=deals.json | --import=deals.json | --reset   # no option: the wizard
laravel ptah:config:doctor [--fix] [--file=x.json | --config='{...}' --model=deals]
laravel ptah:config:export-all [database/ptah/crud-configs]   # one JSON per (model, route), PHP's envelope
laravel ptah:config:import-all [database/ptah/crud-configs]   # reads a PHP export too
laravel ptah:config:relabel [--dry-run] [--all]
laravel ptah:docs column | filter | style | action | join | mask [--json] [--search=text]
laravel ptah:field Product add "weight:decimal(8,3):nullable" [--dry-run] [--no-migration] [--no-config]
laravel ptah:blueprint spec.json [--dry-run] [--no-migrate] [--force]
laravel ptah:menu-sync [--prune [--dry-run]] [--fresh [--force]]
laravel ptah:menu-cache-clear
```

  `ptah:blueprint` takes PHP's spec format (FKs in topological order, batch forge, config, menu,
  permissions, seeds) and needs two runs (the generated code exists only after recompiling).
- **Dashboard**: `GET /ptah/api/dashboard[?group=]` and the page `/dashboard` (`PtahDashboard`; with
  the auth module, unless `AuthOptions::dashboard(url)` points to the app's own). Widgets are declared
  in the provider:

```rust
.widget(ptah::Widget::stat("Customers").table("customers").link("/customers"))
.widget(ptah::Widget::stat("Received this month").table("invoices").aggregate("sum").field("amount").format("money").period("month").permission("finance"))
.widget(ptah::Widget::trend("Orders per day").table("orders").days(30).group("day"))
.widget(ptah::Widget::breakdown("By customer").table("orders").group_by("customer.name").limit(5))
.widget(ptah::Widget::latest("Latest").table("customers").columns(&["name", "email", "created_at"]))
.widget_in("finance", ptah::Widget::stat("Receivable").table("invoices").filter("paid", "=", serde_json::json!(false)))
```

  PHP's `DashboardService` rules: identifiers checked, a closed operator list, the active company,
  the trash, `permission` (an RBAC object), a cache per widget/company/user (`cache`, 60 s), numbers in
  the language's separators; a failing widget shows a translated error (the detail in the log, and
  with `APP_DEBUG`) without breaking the page.
- **Menu admin** (`PTAH_MODULE_MENU=true`, or the `database` driver): the `menus` table, the
  `/ptah-menu` screen and `/ptah/api/admin/menu`; `ptah:menu-sync` writes the app's registry (provider
  items and screens with a page) to the table.

## Companies and permissions (optional)

Off by default, as in PHP. `laravel ptah:module permissions` (turns both on in `.env`),
`laravel migrate`, `laravel ptah:seed-defaults` (default company, department, MASTER role and the
admin of `PTAH_ADMIN_EMAIL`) and `laravel ptah:permission:sync` (each `permissions.permissionIdentifier`
becomes a page + object; `--role=Sales --grant=read,update` adds actions).

- **Companies** (`ptah:module company`): the active company is in the session; the top bar shows the
  switcher; a screen whose table has the `companyField` column (default `company_id`) only sees,
  writes and deletes the active company's rows. Admin: `/ptah-companies`, `/ptah-departments`.
- **RBAC**: `"permissions": {"permissionIdentifier": "sales"}` gates the screen by the `sales` object;
  `"colsPermission": "sales.margin"` hides a column from whoever lacks `read`. In code:
  `ptah::can(&request, "sales.export", "read").await?`; on routes:
  `.middleware(ptah::require_permission("sales.export".into(), "read".into()))` or
  `.middleware(ptah::require_master)`. `laravel ptah:permission:why bia@x.test sales --action=delete
  --company=1` explains a denial. Screens: `/ptah-roles`, `/ptah-pages`, `/ptah-users-acl`,
  `/ptah-audit`, `/ptah-permission-guide` (MASTER only). `laravel ptah:audit-prune [--dry-run]`.
- **Gate driver**: `PTAH_PERMISSION_DRIVER=gate` + `PtahServiceProvider::new().gate(MyGate)`: a screen
  asks `allows_ability("{identifier}.{action}")` and a column `allows_ability(colsPermission)`.
- **Enter as another user** (`PTAH_IMPERSONATION=true`): a button in the Users screen opens the application as
  another person, to see what they see. It is for a MASTER, or for a role with `read` on the object
  `ptah.impersonate`; never in the account of a MASTER, and always with a reason. A bar on every page has the way
  back, the audit keeps the start and the end, and the record history shows both people. The e-mail, password,
  two-factor, and sessions of the person stay locked meanwhile; `ptah::require_own_account` locks your own sensitive pages, and
  `ptah::impersonator(&request).await?` says who is behind a request. The framework's login event fires on the way in and on the way back:
  a listener that keeps the "last login" should ask `ptah::impersonator` first.

Differences from PHP: the automatic menu (`config` driver) hides a screen the user cannot read; the
MASTER link of `ptah:seed-defaults` is global; there is no company cache (small, always fresh
queries); a non-integer user id is outside the RBAC (the `user_id` columns are bigint).

## Notifications (optional)

`laravel ptah:module notifications` (turns on `PTAH_MODULE_NOTIFICATIONS` and the real bell) and
`laravel migrate` (`ptah_notifications`, PHP's schema).

```rust
ptah::notify(7, ptah::Notification::new("Rex's vaccine is due in 7 days")
    .kind("warning").category("vaccine").body("Second dose").icon("bx bx-injection")
    .url("/pets/42").action_label("Open")
    .dedupe_key("vaccine:pet=42:dose=2026-09-01")   // idempotent per user
    .company(Some(3)))                              // None: in every company
    .await?;
ptah::notify_current(&request, ptah::Notification::new("Done")).await?;
ptah::notify_role("Finance", ptah::Notification::new("Invoice overdue"), Some(3)).await?;
ptah::notify_all(ptah::Notification::new("Maintenance at 10pm"), None, true).await?;
```

- **The bell** (`PtahNotificationBell`): `GET /ptah/api/notifications`, `POST .../{id}/open`,
  `POST .../read-all`, `POST .../{id}/dismiss`; unsafe URLs become null.
- **Per-screen rules** (`notifications.rules` in the config, the editor's Notifications tab):
  created/updated/deleted, audience user/role/staff, `%column%` placeholders, `notifySelf`; one
  `ptah.notification` job per rule — **run a worker** or set `PTAH_NOTIFICATIONS_QUEUE_CONNECTION=sync`.
- **Real time** (`PTAH_NOTIFICATIONS_BROADCAST=true`): `ptah.notification.created` on the private
  channel `ptah.notifications.{userId}` (Reverb + Echo in the app); see
  [Real time in production](#real-time-in-production). The bell's polling (`PTAH_NOTIFICATIONS_POLL`)
  keeps working without it, but it is a fallback, not the recommended setup.
- **Retention**: `laravel ptah:notification-prune [--days=30] [--chunk=] [--dry-run]` deletes READ
  notifications older than the window (a Rust addition; PHP only has `purgeRead()`).

## Real time in production

Screen broadcasts (`broadcast` in the config + `ptah::screen_changed`) and the notification bell
(`PTAH_NOTIFICATIONS_BROADCAST=true`) need a **production WebSocket server**. Polling is not the
answer: it multiplies requests per open tab and still lags.

How it flows: the app publishes with `BROADCAST_CONNECTION=reverb` (the Pusher protocol, over
Reverb's HTTP API); ptah's events are delivered **through the queue**, so a worker is mandatory; the
browser listens with Laravel Echo + `pusher-js`; private channels are authorized by the app itself at
`POST /broadcasting/auth` (`ptah::crud_channels`, the bell's `ptah.notifications.{userId}`).

`laravel reverb:start` (the `reverb` feature of `laravel-rust`) is **for development only**: one
process, connections and channel state in memory, no horizontal scaling. For production, in this
order:

1. **Managed Reverb on [Laravel Cloud](https://laravel.com/cloud)** — the official path: TLS and
   scaling are handled; point the `REVERB_*` variables at the cluster and do not run `reverb:start`.
2. **Self-hosted Laravel Reverb** as an isolated service (a container or a systemd unit), scaled
   horizontally with Redis, with no business logic in it: the Rust app only publishes and authorizes
   private channels at its own `/broadcasting/auth`.
3. **Another Pusher-protocol server** (for example Soketi) — check that it is still maintained.

Variables (the app's `.env`):

| Variable | What it is |
| --- | --- |
| `BROADCAST_CONNECTION` | `reverb` (unset = `discard`: nothing is published) |
| `REVERB_APP_ID` / `REVERB_APP_KEY` / `REVERB_APP_SECRET` | The application's credentials; the secret never leaves the server, the browser gets the key (`VITE_REVERB_APP_KEY`) |
| `REVERB_HOST` / `REVERB_PORT` / `REVERB_SCHEME` | Where the app publishes and the browser connects (`https` → `wss://`); also `VITE_REVERB_HOST`/`_PORT`/`_SCHEME` |
| `REVERB_SERVER_HOST` / `REVERB_SERVER_PORT` | Only for the local `reverb:start` (the address it binds to) |
| `BROADCAST_QUEUE_CONNECTION` / `BROADCAST_QUEUE` | Optional: a dedicated queue for broadcasts |

Checklist:

- A queue worker running (`laravel queue:work`, supervised) — without it nothing reaches the browser.
- `POST /broadcasting/auth` answers 200 for a user who may listen and **403** for one who may not
  (try another user's `ptah.notifications.{id}`).
- TLS end to end: `REVERB_SCHEME=https` (the page is HTTPS, so the socket must be `wss://`).
- Echo reconnects after a drop (`pusher-js` does it by itself; make sure a proxy or load balancer
  allows long-lived WebSocket connections and does not cut idle ones before the ping interval).
- `ptah:check` warns about a screen broadcasting on a **public** channel; prefer `private`.

## System settings

Typed values an administrator changes without a deploy (PHP's `ptah_setting()`): `text`, `textarea`,
`integer`, `decimal`, `boolean`, `email`, `url`, `date`, `select`. `laravel ptah:settings:install`
writes the `ptah_settings` migration, `src/ptah_settings.rs` (wired to the provider) and the page;
then `laravel migrate`.

```rust
// src/ptah_settings.rs
pub fn settings() -> Vec<(&'static str, ptah::SettingDef)> {
    vec![
        ("invoice_due_days", ptah::SettingDef::integer("Due in (days)").group("Finance").default(30).rules("min:0|max:365")),
        ("orders_require_approval", ptah::SettingDef::boolean("Orders need approval").group("Sales").default(false)),
        ("api_token", ptah::SettingDef::text("Token").group("Integration").secret()),
    ]
}

let days = ptah::setting(&request, "invoice_due_days").await?;  // the company's, else global, else default
let global = ptah::setting_in("invoice_due_days", None).await?; // outside a request (jobs, commands)
ptah::set_setting("invoice_due_days", 45, Some(3), None).await?;
```

The screen `/ptah-settings` and `GET|PUT /ptah/api/admin/settings` (`scope` company or global): who
manages the structure (MASTER with RBAC; without it, `PTAH_STRUCTURE_EDITOR`); a secret never reaches
the browser. Difference from PHP: saving does not copy inherited values nobody changed into the company.

## AI assistant (optional)

PHP's floating chat and provider screen (docs/AiAgent.md), on the same `@ptah-ui/kit` contract:

```shell
laravel ptah:module ai_agent     # PTAH_MODULE_AI_AGENT=true in .env
laravel migrate                  # ptah_ai_model_configs and ptah_ai_conversations
```

In `/ptah-ai/models` (`read` on `ai.config`, or MASTER) create an active default provider: `openai`
(Responses API), `anthropic`, `gemini`, `xai`, `deepseek`, `groq`, `mistral`, `openrouter`,
`perplexity`, `z`, `ollama` or `openai_compatible` (with the endpoint). The key is encrypted with
`APP_KEY`. To try it without a key: `PTAH_AI_FAKE_PROVIDER=true` and the `fake` provider.

```rust
pub struct CountContracts;

impl ptah::AiTool for CountContracts {
    fn name(&self) -> String { "count_contracts".into() }
    fn description(&self) -> String { "Counts the active company's contracts.".into() }
    // Hidden from who cannot, and checked again on the call.
    fn permission(&self) -> Option<(String, String)> { Some(("contracts".into(), "read".into())) }
    fn execute<'a>(&'a self, _args: serde_json::Value, ctx: &'a ptah::AiToolContext<'a>) -> ptah::AiFuture<'a, serde_json::Value> {
        Box::pin(async move {
            let n = laravel::db::table("contracts").filter(laravel::db::col("company_id").eq(ctx.company_id)).count().await?;
            Ok(serde_json::json!({ "contracts": n }))
        })
    }
}

ptah::PtahServiceProvider::new()
    .ai_tool(CountContracts)
    .ai_tool(CreateReminder) // confirmable() + preview/commit: the Confirm/Cancel card
    .ai_command("reminder", ptah::AiCommand::new("create_reminder").description("Creates a reminder"))
```

SSE streaming (`delta`/`done`; not for `z`), a per-minute limit per user, a daily token budget,
attachments narrowed by provider, the built-in tools `getSystemInfo`, `getCurrentDateTime` and
`find_menu`, server-side Markdown with escaped HTML, and `ptah::ai::complete(system, prompt)` for a
tool or a job. The chat API requires login (as PHP's React/Vue).

## Developer tools, MCP and agents

The PHP diagnostic commands, with the same output (for a person and for an AI agent):

```shell
laravel ptah:map [--models=] [--json] [--write]    # entities, fields/FKs, screens, menu and TODOs (.ptah/map.md)
laravel ptah:screen orders [--route=] [--json]     # one screen in ~20 lines (table, key or PHP model)
laravel ptah:check [screen] [--as=1] [--company=] [--write [--force]] [--json]   # opens each screen through the engine
laravel ptah:why-empty customers --as=2            # the rows after each layer and the final SQL
laravel ptah:last-error [--file=server.log] [--json]   # the last ERROR of the log, compact
laravel ptah:upgrade-check [--json] [--strict]     # after updating the crate: .env, generated files, FK, migrations, skills
```

- `ptah:check --write` creates, edits and deletes a record per screen in a transaction that always
  rolls back (refused in production without `--force`).
- **MCP**: `laravel ptah:mcp` is an MCP server (stdio) with the tools of PHP's `PtahServer`:
  ptah-map, ptah-screen, ptah-check, ptah-docs, ptah-why-empty, ptah-last-error, ptah-upgrade-check,
  ptah-doctor and ptah-validate-config (read only). In the project's `.mcp.json`:
  `{ "mcpServers": { "ptah": { "command": "target/debug/app", "args": ["ptah:mcp"] } } }`.
- **Agent skills**: `laravel ptah:skills [--force]` writes `.agents/skills/{ptah-development,
  ptah-scaffold, ptah-config}/SKILL.md` and a ptah block in `AGENTS.md` (between markers).
- **IDE**: `laravel ptah:ide [--path=]` writes the CrudConfig JSON Schema to `.ptah/ide/`
  (`"$schema": "./.ptah/ide/crud-config.schema.json"` in a config JSON).

## Language, theme and error pages

- **Choosing the language (en / pt_BR)**: `PTAH_LOCALE=pt_BR` (default) or `PTAH_LOCALE=en` in
  `.env`; `pt`, `pt_BR` and `pt-BR` give Portuguese, any other value English (PHP's fallback). In code,
  `config.section_mut::<ptah::PtahConfig>().locale = "en".into()` in `with_config`; with the auth
  module, `AuthOptions::locale` wins over `PTAH_LOCALE`. The language is the whole app's (no per-user
  preference, as in PHP). Restart the app after changing it — the front end needs no build: the server
  writes `<html lang>` and `@ptah-ui/kit` (React and Vue) picks its catalog from it. It covers screens,
  toasts, 422s, API messages, error pages, e-mails and exports (`Yes`/`No`, `1,253.08` vs `1.253,08`,
  also the dashboard numbers). It does not change dates (`d/m/Y`), money in its currency's convention
  (`R$ 1.253,08`), the labels written in the config, nor the output of the `ptah:*` commands. In PHP
  the equivalent is `APP_LOCALE` (or `PTAH_FORCE_LOCALE=true` + `PTAH_LOCALE`).
- **Brand**: `PTAH_BRAND_LOGO`, `PTAH_BRAND_LOGO_DARK`, `PTAH_COLOR_*`.
- **First frame**: the crate's middleware finds the user's appearance (saved in `user_preferences`, or
  the `ptah_appearance` cookie for guests) and the MiniJinja functions write it into the HTML:
  `ptah_html_attributes()` (`lang`, the `data-ptah-*` attributes, `class="ptah-dark dark"`) and
  `ptah_head()` (the anti-flash script, the `--ptah-*` tokens at `/vendor/ptah/ptah-tokens.css` and the
  brand colours). Also `ptah_styles()`, `ptah_t("key")`, `ptah_locale()`, `ptah_home()`, `ptah_back()`.
- **Error pages**: `ptah::errors.layout` (no JS, inline CSS, light/dark). JSON requests still get JSON.
  Edit `resources/views/errors/*.html` (blocks `glyph`, `title`, `body`, `actions`, `reference`), or the
  whole layout at `resources/views/vendor/ptah/errors/layout.html`.

## React and Vue (`@ptah-ui/kit`)

The pages `ptah:install` writes import from [`@ptah-ui/kit`](https://www.npmjs.com/package/@ptah-ui/kit):
`@ptah-ui/kit/react` or `@ptah-ui/kit/vue` (components), `@ptah-ui/kit/core` (framework-free) and
`@ptah-ui/kit/ui.css`. It is the same front end ptah PHP 1.68.0 ships, built and published on npm.

The Laravel for Rust 0.1.4 skeleton is React only (there is no Vue starter). `laravel ptah:install
--stack vue` (or detected from `@inertiajs/vue3` in `package.json`) writes `resources/js/app.ts`
(`createInertiaApp` of `@inertiajs/vue3`), switches the entry in `resources/views/app.html`, swaps
`@vitejs/plugin-react` for `@vitejs/plugin-vue` in `vite.config.ts` (`resolve.dedupe: ['vue']`), adds
`.vue` to `tsconfig.json`, runs `npm install vue @inertiajs/vue3 @vitejs/plugin-vue` and writes
`resources/js/ptah/PtahShell.vue` and the `.vue` pages. A page of yours in the layout:
`defineOptions({ layout: PtahShell })`. `ptah:forge` in a Vue app writes `Crud.vue`.

## Environment variables

`laravel ptah:upgrade-check` lists the `PTAH_*` keys of your `.env` that this version does not read.

| Variable | Default | What it does |
| --- | --- | --- |
| `PTAH_LOCALE` | `pt_BR` | Language of everything the server writes and of the screens. `pt`, `pt_BR`, `pt-BR` → pt_BR; anything else → en |
| `PTAH_BRAND_LOGO` | (empty) | Logo on the login, sidebar and top bar: a URL or a path in `public/`. Without it, the initial of `APP_NAME` |
| `PTAH_BRAND_LOGO_DARK` | (empty) | Dark-mode variant of the logo |
| `PTAH_COLOR_PRIMARY` | `#5b21b6` | Brand colour (`--color-primary`); a non-default value adds the `brand` accent |
| `PTAH_COLOR_SUCCESS` / `_DANGER` / `_WARN` / `_DARK` | `#10b981` / `#ef4444` / `#f59e0b` / `#1e293b` | `--color-*` (hex, `rgb()`, `hsl()`, `oklch()` or a name) |
| `PTAH_MENU_DRIVER` | `config` | `config` (provider items + screens with a page) or `database` (`menus` table) |
| `PTAH_MODULE_MENU` | `false` | Menu module: the `menus` table, `/ptah-menu`, `ptah:menu-sync` |
| `PTAH_MENU_CACHE` / `_TTL` | `true` / `300` | Cache of the `database` driver's tree |
| `PTAH_MENU_MAX_DEPTH` | `4` | Depth of the database tree |
| `PTAH_MENU_PERSONAL` | `false` | Personal menu (order, favourites, folders per user) |
| `PTAH_SIDEBAR_JUMP` / `_MIN` | `true` / `8` | "Go to a screen" box in the sidebar, and from how many links |
| `PTAH_GLOBAL_SEARCH` | `false` | Search everything (Ctrl+K): the menu, and the records of the screens that opt in |
| `PTAH_CRUD_RESPONSIVE_CARDS` | `true` | The `auto` view becomes cards on a narrow screen |
| `PTAH_CRUD_FILTER_PANEL` | `accordion` | `modal`: filters open in a dialog |
| `PTAH_CRUD_ROW_ACTIONS` | `merged` | `columns`: row actions in their own columns |
| `PTAH_CRUD_FORM_DRAFT` | `false` | Form draft on screens without `formDraft.enabled` |
| `PTAH_CRUD_COMPARE` | `false` | Compare the selected records, on screens without `compare.enabled` |
| `PTAH_CRUD_CONFLICT_CHECK` | `true` | Two people on the same record, on screens without `conflictCheck.enabled` |
| `PTAH_MASK_PRESETS` | (empty) | Mask presets on (`br`: cpf, cnpj, document, cep, phone, plate, pis, state registration) |
| `PTAH_EXPORT_DISK` / `_PATH` | `local` / `ptah-exports` | Where queued exports are written |
| `PTAH_EXPORT_TTL_HOURS` | `48` | How long a finished file stays (and the age `ptah:export-prune` clears) |
| `PTAH_EXPORT_ASYNC_MAX_ROWS` | `0` | Row cap of a queued export (0 = none) |
| `PTAH_ATTACHMENTS_DISK` | `local` | Attachments disk (keep it private) |
| `PTAH_ATTACHMENTS_MAX_KB` | `10240` | Max size per attachment |
| `PTAH_ATTACHMENTS_MIMES` | `pdf,jpg,jpeg,png,webp,txt,csv,xlsx,xls,doc,docx,zip` | Accepted extensions, checked by content |
| `PTAH_MODULE_COMPANY` | `false` | Companies, switcher and the `companyField` scope |
| `PTAH_MODULE_PERMISSIONS` | `false` | RBAC (turns the company scope on too) |
| `PTAH_PERMISSION_DRIVER` | `ptah` | `gate`: the app's `Gate` instead of the tables |
| `PTAH_PERMISSION_GATE_ABILITY` | `{identifier}.{action}` | The ability name of the `gate` driver |
| `PTAH_PERMISSION_CACHE` / `_CACHE_TTL` | `true` / `3600` | Cache of the permission map |
| `PTAH_COMPANY_SESSION_KEY` | `ptah_company_id` | Session key of the active company |
| `PTAH_MULTI_COMPANY` | `true` | Per-company roles count (otherwise only global ones) |
| `PTAH_PERMISSION_AUDIT` / `_AUDIT_DENIED` / `_AUDIT_MASTER` | `false` / `true` / `false` | Audit |
| `PTAH_PERMISSION_AUDIT_RETENTION_DAYS` | `90` | Window of `ptah:audit-prune` |
| `PTAH_PERMISSION_ALLOW_GUEST` | `false` | Guests pass |
| `PTAH_IMPERSONATION` | `false` | Enter as another user, from the Users screen |
| `PTAH_ADMIN_NAME` / `_EMAIL` / `_PASSWORD` | | The admin of `ptah:seed-defaults` (no password: a random one, shown once) |
| `PTAH_LOGO_DISK` | `public` | Disk of the company logos |
| `PTAH_STRUCTURE_EDITOR` / `PTAH_CONFIG_EDITOR` | `false` | Without RBAC: open the company/settings screens / the config editor |
| `PTAH_SETTINGS_PER_COMPANY` | `true` | System settings per company (otherwise global only) |
| `PTAH_MODULE_NOTIFICATIONS` | `false` | Notification centre |
| `PTAH_NAVBAR_NOTIFICATIONS` | (empty) | The bell: empty = static; `none` = no bell; other = the real one |
| `PTAH_NOTIFICATIONS_POLL` | `60s` | Bell polling (`1500ms`, `none`) |
| `PTAH_NOTIFICATIONS_DROPDOWN_LIMIT` | `20` | How many the bell lists |
| `PTAH_NOTIFICATIONS_RETENTION_DAYS` | `30` | Window of `ptah:notification-prune` |
| `PTAH_NOTIFICATIONS_BROADCAST` | `false` | Real-time event on each push |
| `PTAH_NOTIFICATIONS_QUEUE_CONNECTION` | (empty) | Queue connection of the rules (`sync` = in the request) |
| `PTAH_MODULE_AI_AGENT` | `false` | AI assistant |
| `PTAH_AI_SYSTEM_PROMPT` | `You are a helpful assistant.` | System prompt |
| `PTAH_AI_MAX_HISTORY` / `_MAX_STORED_MESSAGES` | `20` / `500` | Messages sent to the model / kept |
| `PTAH_AI_TOOL_RESULT_HISTORY_BYTES` | `8000` | Tool result kept in the conversation |
| `PTAH_AI_CONFIRMATION_TTL` | `30` | Minutes a confirmation card stays valid |
| `PTAH_AI_MAX_PREVIEW_ROWS` | `50` | Rows in a confirmable preview |
| `PTAH_AI_RATE_LIMIT` | `30` | Messages per minute per user |
| `PTAH_AI_STREAM` | `true` | SSE streaming |
| `PTAH_AI_MAX_MESSAGE_CHARS` / `_MAX_STEPS` | `8000` / `5` | Message size / tool steps per turn |
| `PTAH_AI_DAILY_TOKEN_LIMIT` | `0` | Daily token budget (0 = none) |
| `PTAH_AI_EXPOSE_SYSTEM_DETAILS` / `_NORMALIZE_TOOL_SCHEMA` | `false` / `true` | What `getSystemInfo` tells / tool schemas every provider accepts |
| `PTAH_AI_ALLOW_GUESTS` | `false` | No effect yet: the chat needs a signed-in person |
| `PTAH_AI_ATTACHMENTS` | `true` | Chat attachments |
| `PTAH_AI_ATTACH_MAX_KB` / `_MAX_FILES` / `_MAX_CHARS` | `8192` / `4` / `60000` | Attachment limits |
| `PTAH_AI_ATTACH_EXTENSIONS` | `png,jpg,jpeg,gif,webp,pdf,txt,md,csv,json,docx` | Extensions, narrowed by provider |
| `PTAH_AI_REQUEST_TIMEOUT` | `30` | Seconds to wait for the provider (also reads PHP's `PRISM_REQUEST_TIMEOUT`) |
| `PTAH_AI_FAKE_PROVIDER` | `false` | Offer the `fake` provider (no key, no network) |

## MySQL

Turn on the feature of the crate and of the framework, and point `DATABASE_URL` at the database. The migrations,
the screens, and the commands are the same.

```toml
laravel-rust = { version = "0.7", features = ["database-mysql"] }
laravel-rust-ptah = { version = "0.10", default-features = false, features = ["mysql"] }
```

```ini
DATABASE_URL=mysql://user:password@127.0.0.1:3306/shop
```

What the database itself does differently:

- The search and the filters ignore accents as well as case (`manha` finds `manhã`), with the usual
  `utf8mb4_unicode_ci` collation. On PostgreSQL only case is ignored.
- Empty values come first in an ascending order. On PostgreSQL they come last.
- `tinyint(1)` is a boolean. Any other `tinyint` that holds 0 or 1 is read as one too: use `smallint` for a
  small number.
- The SQL that you write yourself, in hooks, tools, and lookups, is sent as it is: write it for MySQL.

An application can have both features on; the default connection decides. MariaDB is not supported yet, nor is
SQLite.

## Security

- The client names a **screen**, never a table; only config columns that exist in the table become
  SQL identifiers. Relations, `joins`, `colsSource`, totals, `groupBy`, breaks and searchdropdowns go
  through the `information_schema` allow-list; filters, search and sort never use hidden attributes
  (`password`, `remember_token`, `two_factor_*`, and the table's `Screen::hidden` columns — PHP's
  model `$hidden`). A hidden column never leaves the server: not in the listing, the record, the
  preferences, the export, placeholders, kanban cards, dashboard widgets or the history; in the form
  it opens empty and is write-only. Writes only take the config's form fields; `id` and
  audit columns stay with the engine.
- Every CRUD and layout route requires login and goes through the `web` group (session, encrypted
  cookies, CSRF). The screen's gate decides per action (403).
- Auth follows ptah PHP: attempt limits (login, 2FA, code sending, forgot password), current password
  to change 2FA and e-mail, single-use TOTP codes, secrets encrypted with `APP_KEY`, a password reset
  drops sessions and "remember me", session ids never leave the server.
- Appearance input (database, cookie, body) passes a closed list per axis; env colours and logo are
  filtered before reaching `<style>`/`src`.

## Known limitations (vs. ptah PHP)

- PostgreSQL and MySQL only (no MariaDB/SQLite yet); no Bootstrap CSS option; React and Vue only (no Blade/Livewire).
- Listing: preferences need a logged-in user.
- Form: hooks named in the config (`@Class::method`) — use `Screen::hooks`.
- Queued export: the worker cannot call the app's `Gate` (it needs the request); it checks the screen
  and config, and the gate is checked on request and on download.
- AI: no guest chat; tools are registered in the provider (no `ptah.ai_agent.tools` by class name).
- `PTAH_FORCE_LOCALE`, `PTAH_ERROR_PAGES`, `PTAH_ERROR_500_IN_DEBUG`, the 405 page and the "support
  reference" of the 500 page; `presence` channels in `crud_channels`.
- Diagnostics: no stack traces in Rust errors (`ptah:last-error` shows type, location and request);
  the `gate` driver cannot answer outside a request; `components.json` (Blade `<x-forge-*>`) is empty;
  `--guard`/`--route` of the diagnostic commands have no effect.
- `ptah:field` only has `add` (as PHP); `ptah:blueprint` needs two runs.

## Windows

- The `laravel` CLI on Windows fails with "no binary" for app commands: use `cargo run -- <command>`
  (`cargo run -- ptah:install`, `cargo run -- migrate`) or the built binary
  (`target\debug\app.exe <command>`).
- Port 8000 may be reserved: `cargo run -- serve --port 8417`.
- When writing app files from PowerShell 5.1, avoid `Set-Content`/`Out-File` (UTF-8 BOM).
- Stop `app.exe` before recompiling (Windows locks a running binary).

## Versioning

- **0.1.x** — Laravel for Rust 0.1.x; bug fixes and parity fixes with ptah PHP.
- **0.2.x** — Laravel for Rust 0.2.x (`laravel-rust = ">=0.2, <0.3"`) and `colsMetodoCustom`. Laravel
  for Rust 0.2 changed `laravel::db::migrations!` in a way no single crate version can build on both,
  so 0.1.x stays for apps on Laravel for Rust 0.1.
- **0.3.x** — the last one for Laravel for Rust 0.2.x; still Laravel for Rust 0.2.x; adds `PtahServiceProvider::action_visibility` (per-row
  action visibility).
- **0.4.x** — Laravel for Rust **0.7 or newer** (`laravel-rust = ">=0.7"`, with no upper limit).
  Laravel for Rust 0.3 replaced its database API, so no single version of the crate builds on both.
- **0.5.x** — still Laravel for Rust 0.7 or newer; two people on the same record (`@ptah-ui/kit` 0.3).
- **0.6.x** — still Laravel for Rust 0.7 or newer; tabs, comparing records, Ctrl+K, and three new field types
  (`@ptah-ui/kit` 0.4).
- **0.7.x** — still Laravel for Rust 0.7 or newer; entering as another user (`@ptah-ui/kit` 0.5).
- **0.8.x** — still Laravel for Rust 0.7 or newer; MySQL.
- **0.9.x** — still Laravel for Rust 0.7 or newer; plugins and panels (`@ptah-ui/kit` 0.6).
- **0.10.x** — still Laravel for Rust 0.7 or newer; charts over the listing, and health cards that open (`@ptah-ui/kit` 0.7).
- **1.0** — when Laravel for Rust leaves beta.

Depend on `laravel-rust-ptah = "0.10"` (not an exact `=0.10.0`: `ptah:upgrade-check` warns about it).

**From 0.3 or older**, update Laravel for Rust first:

1. In `Cargo.toml`, set `laravel-rust = "0.7"` and `laravel-rust-ptah = "0.10"`, then `cargo update`.
2. Follow the upgrade guide of Laravel for Rust (`docs/upgrade.md` of the `laravel-rust` crate), one
   version at a time. The change that every application meets: in `database/migrations`, including the
   files that `ptah:forge` wrote, `AnyTransaction` is now `Transaction`.

**Keep Laravel for Rust up to date.** Cargo gives ptah the newest release it accepts. When your
application stays on an older one, the build has two copies of the framework, and fails with
`there are multiple different versions of crate laravel in the dependency graph`. Set the newest
version in `Cargo.toml`, or keep yours: `cargo update -p laravel-rust@<newest> --precise <yours>`.

After updating, run `laravel ptah:install` (it refreshes the generated files you did not edit),
`laravel migrate` and `laravel ptah:upgrade-check`.

## License

MIT. See [LICENSE](https://github.com/jonytonet/laravel-rust-ptah/blob/main/LICENSE). Changes: [CHANGELOG.md](https://github.com/jonytonet/laravel-rust-ptah/blob/main/CHANGELOG.md).
