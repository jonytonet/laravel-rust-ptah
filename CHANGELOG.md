# Changelog

All notable changes to `laravel-rust-ptah` (ptah for Laravel for Rust) are documented here.

Format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/). Versions follow
[Semantic Versioning](https://semver.org/spec/v2.0.0.html) with the 0.x policy below.

**Versioning policy.** 0.1.x: bug fixes and parity fixes with ptah PHP. 0.2.0: new features that
change the crate's API, a breaking change, or the move to Laravel for Rust 0.2. 0.3.0: a new provider
API (`action_visibility`), still on Laravel for Rust 0.2. 0.4.0: Laravel for Rust 0.7 or newer. 0.5.0 to 0.10.0: new
features. 1.0: when Laravel for
Rust leaves beta.

## [Unreleased]

## [0.10.1] - 2026-12-30

The tag `v0.10.0` was created by mistake on the code of 0.9.0, and there is no 0.10.0 on crates.io. Use 0.10.1.

The plugins go with it: `laravel-rust-ptah-br`, `laravel-rust-ptah-webhooks`, and `laravel-rust-ptah-health` 0.2.0. The
plugins 0.1.0 need ptah 0.9.

### Added

- **The cards of `/ptah-health` open** (`@ptah-ui/kit` 0.7.0): the reason, since when, what to do, the jobs and deliveries that
  failed with their error, what happened in each half hour, and the problems of the last 30 days. Until now the reason of
  a problem was gone when it was over. A new migration creates `ptah_health_events`: run `migrate`.
- `Health::help(name, text)` says what to do about a check. A panel of any plugin opens its cards with `Panel::detail` and
  `Panel::run_card`.
- Passwords and tokens in the error of a health check are hidden, on the screen and in the notices.
- **Charts over the listing.** `charts` in the config of a screen draws bars per day, week, or month (`trend`), or per value
  of a column (`breakdown`), with a count, a sum, or an average. `style` draws them as a `line`, an `area`, or a `donut`.
  A click on a bar filters the listing and the other charts. `--chart=` in `ptah:config`, a field in the visual editor, and `GET /ptah/api/crud/{screen}/charts`.

### Fixed

- **A `breakdown` of the dashboard over a true or false column** showed the false rows as "No value".
- Two bars of a `breakdown` with the same value could change places at each visit.
- On PostgreSQL, a group of a `breakdown` with nothing to sum came first, with 0, and took the place of a real bar.
- A `breakdown` over a date showed it as the database writes it (`2026-10-08T10:00:00`), not as `08/10/2026 10:00`.

### Documentation

- `PTAH_AI_ALLOW_GUESTS` has no effect yet: the chat needs a signed-in person.

## [0.9.0] - 2026-12-29

### Added

- **Plugins** (experimental contract). `PtahServiceProvider::plugin` adds screens, masks, field types, cell methods, lookup
  sources, bulk handlers, settings, AI tools, widgets, and record listeners in one line. Two plugins with the
  same name for something stop the application at the start.
- **Record events.** A plugin hears each record created, updated, deleted, restored, or force deleted, in the
  transaction of the write. Without a listener there is no extra query.
- **`laravel-rust-ptah-br`, a new crate**: the field types `br.cep`, `br.cnpj`, `br.cpf`, `br.phone`, and `br.pix`. The CEP
  and the CNPJ fill other fields of the form (`colsFill`), from BrasilAPI with ViaCEP as the reserve; it can be
  turned off.
- **`laravel-rust-ptah-webhooks`, a new crate**: sends the records that change to other systems, signed (HMAC-SHA256),
  with five attempts and two screens for a MASTER: Webhooks and Deliveries. The delivery is stored with the record, so a
  stopped queue loses nothing.
- **`laravel-rust-ptah-health`, a new crate**: checks of the database, queue, schedule, disk, files, cache, migrations, debug mode,
  certificate, and webhooks, every five minutes. A screen with 24 hours of history and a card for a MASTER, a notification when a check goes wrong
  and when it is back, and the command `ptah:health`, which exits with 1 when there is a problem. An application adds its own checks.
- **Panels.** `Screen::panel` shows cards in place of the listing, with a value, a text, and a history in bars, and a button that
  runs something. Needs `@ptah-ui/kit` 0.6.0 and the page `Ptah/Panel`: run `laravel ptah:install`, which writes only
  the pages that are missing or that nobody edited. `ptah:upgrade-check` says when the page is missing.
- `Widget::stat_from`, a stat whose number and color come from a function, and `Widget::gate`, who sees it.
- For plugins: `Screen::default_config`, the config of a screen while nobody saved one; `notify_masters`,
  `pending_migrations`, and `screen_keys`.
- The mask rule `alnum_upper`: letters and digits, stored in upper case.
- `ptah:map` lists the plugins, `ptah:config:doctor` reports a field type whose plugin is missing, and
  `ptah:check` a `colsFill` that points at no column.

### Fixed

- `ptah:upgrade-check` did not list a migration that `migrate:status` calls "pending, out of order".

## [0.8.1] - 2026-12-29

### Fixed

- **The rule `cnpj` refused a CNPJ with letters**, issued since July 2026: `12.ABC.345/01DE-35` was "invalid" in
  the form, although the mask already took it. The labels of a search field (`colsSDMaskOne: cnpj`) show it with
  its punctuation too.

### Documentation

- The skills for coding agents know the features of 0.5 to 0.8, and no longer say that only PostgreSQL works.
- The editor completes `compare` and `conflictCheck` in the configuration of a screen.

## [0.8.0] - 2026-12-29

### Added

- **MySQL 8.0 or newer**, with the feature `mysql`. The migrations, the screens, the modules, the generators, and
  the developer tools work on both databases. On PostgreSQL the SQL is the same as before, and `postgres` is still
  the default feature. The README lists what MySQL does differently, such as a search that also ignores accents, and
  empty values first in an ascending order. MariaDB and SQLite are not supported yet.

### Fixed

- **The error pages were dark in a light application.** Without a saved theme they followed the operating
  system, and the other pages start light. Now they do the same.

## [0.7.0] - 2026-12-29

### Added

- **Enter as another user.** With `PTAH_IMPERSONATION=true`, the Users screen has a button that opens the
  application as another person. It is for a MASTER, or for a role with `read` on the object `ptah.impersonate`.
  Nobody enters as a MASTER, and a reason is required. A bar on every page has the way back, the start and the
  end go to the permission audit, and the record history shows both people. The password, e-mail, two-factor, and
  sessions of the person stay locked meanwhile, and the
  middleware `ptah::require_own_account` locks pages of your application the same way.
  `ptah::impersonator(&request)` says who is behind a request. Needs `@ptah-ui/kit` 0.5.0.

## [0.6.0] - 2026-12-29

### Added

- **Several related records in one field.** `colsTipo: manytomany` links a record to many others through a
  pivot table, such as the tags of a product. `colsPivotTable`, `colsPivotForeign`, and `colsPivotRelated`
  (`pivot=`, `pivot_foreign=`, `pivot_related=` in `ptah:config`) name the pivot; the `colsSD*` keys name the
  related model and its label. The form has a chip for each record and a search to add more, the listing shows
  tags, and the filter finds the records with, or without, a related one. The links are saved in the transaction
  of the record, and they go to the history.
- **Lists inside a record.** `colsTipo: repeater` keeps a list of lines in one JSON column, such as the items
  of a budget. `colsRepeater` names the fields of each line (`product=Product,required; qty=Quantity,number`),
  and the form draws the lines with buttons to add, remove, and reorder. The server keeps only the known fields,
  each with its type, and says which line has a mistake. The listing, the exports, and the history show the
  lines as text.
- **Formatted text fields.** `colsTipo: richtext` draws an editor with bold, italic, underline, headings,
  lists, quotes, and links. The server never keeps the HTML that it receives: it writes a new one, with a short
  list of tags and no attributes. The listing shows one line of it, with
  bold, italic, and underline; Excel, PDF, and the history show the text without tags.
- **Search everything (Ctrl+K).** With `PTAH_GLOBAL_SEARCH=true` the top bar has a button that finds the
  screens of the menu and the records of the screens registered with `.global_search()`: up to 5 per screen, with
  the search, company, locks, and permissions of that screen. Off by default.
- **Compare records.** With `compare.enabled` (gear → General → Features, or `PTAH_CRUD_COMPARE=true` for
  every screen), the bar of the selected rows has "Compare": 2 to 10 records side by side, one line per
  field, with a search and "Only differences". Columns that the person may not read stay out. Off by
  default.
- **Tabs with a count over the listing.** `tabs` in the config (`--tab=` in `ptah:config`, a field in the
  visual editor): "All 40, Open 12, Late 3". The numbers follow the company, permissions, search, and
  filters, in one query. The active tab goes to the address (`?tab=late`), and the totals, boards, print,
  and exports follow it.
- **A relation links to its record.** With `colsRelacaoLink` (`relation_link=` in `ptah:config`, and a
  field in the visual editor), the text of a relation column opens the related screen filtered by that
  record (`/clients?f[id]=42`). It stays plain text for a person who may not read that screen, and in
  Excel, PDF, and print.
- **`ptah:forge --service`.** Writes `src/services/<entity>.rs` with the rules of the entity: list, find,
  create, update, and delete. The API of `--api` goes through it, and so can jobs, commands, and other
  handlers. A blueprint takes `"service": true`. Without the option, the output does not change.

### Changed

- `?f[id]=` filters every screen, even when the config has no `id` column. A denied column still never
  filters.

### Fixed

- **"This week" started on Monday in Brazil.** With `PTAH_LOCALE=pt_BR` the week of the filters and of the
  dashboard now starts on Sunday, as in ptah PHP. In English it still starts on Monday.
- **The search of a relation offered records from the trash.** They no longer appear, in the form or in the
  filter, and an import by name does not find them.

## [0.5.0] - 2026-12-28

### Added

- **Two people on the same record no longer erase each other's changes**, as in ptah PHP 1.72.0. Changes
  to different fields are both kept, and a message names the fields. When both changed the same field
  nothing is saved: the form shows both values, who changed it and when, and asks which one to keep. It is
  **on by default**: `PTAH_CRUD_CONFLICT_CHECK=false` turns it off for every screen, and
  `conflictCheck.enabled` for one screen. The form needs `@ptah-ui/kit` 0.3; with an older kit it saves as
  before.
- **Kanban: a card that another person already moved is not moved again.** The board says so and reloads.

## [0.4.0] - 2026-12-28

### Breaking

- **Laravel for Rust 0.7 or newer is required.** Laravel for Rust 0.3 replaced its database API, and a
  new application starts on 0.7, where ptah 0.3 did not compile. There is no upper limit, so a new
  release of Laravel for Rust does not wait for one of ptah. Update Laravel for Rust first, with the
  steps in [Versioning](README.md#versioning). In the migrations of your application, `AnyTransaction`
  is now `Transaction`. An application on Laravel for Rust 0.2 stays on ptah 0.3.

### Fixed

- **`ptah:install` left every new application in Portuguese.** The first install now writes
  `PTAH_LOCALE`, in the language of `APP_LOCALE`. An application that already uses ptah is not changed.
- **The installer and the README did not say how to create the first user.** They now show the three
  commands.

### Changed

- **The commands speak English.** Their messages, their errors, `--help`, the log messages, and the
  texts of the generated OpenAPI file were in Portuguese. The screens keep following `PTAH_LOCALE`. A
  script that looks for the Portuguese text in the output of a command needs the new one.
- The administrator of `ptah:seed-defaults` is named `Admin`, not `Administrador`. `PTAH_ADMIN_NAME`
  changes it.

## [0.3.5] - 2026-12-28

### Changed

- **Large tables: a listing reads the table twice, not three times.** The query of the totals also
  counts the rows, and an empty listing does not ask for its page. A screen without totals, or one
  that groups its rows, counts them as before.
- **Faster global search.** A search that also looks in related tables reads every row, and now
  compares with `lower()` and `like`, which costs less than `ilike`. A search in the columns of one
  table keeps `ilike`, so a `pg_trgm` index still serves it.

## [0.3.4] - 2026-12-28

### Security

- **A queued job could answer with the permissions of the request that created it.** What a request
  already read of the permissions travelled in the payload of its jobs, so an export in the queue still
  had a column that the person could no longer read. It now stays in the memory of the request.

### Changed

- **Fewer queries per request.** The config of a screen is read once per request, in one query, and
  not twice for each permission checked; the menu reads the configs of its screens at once.

## [0.3.3] - 2026-12-27

### Security

- **Detail screens showed the columns hidden by `Screen::hidden`.** A master-detail tab now inherits
  them from the registered screen of the same table.

### Fixed

- **Detail screens hashed a password that its screen keeps as typed.** A master-detail tab now
  inherits `Screen::unhashed` from the registered screen of the same table.
- **`ptah:config --column=`: a modifier that says a default was ignored on an existing column.**
  `status:text:nullable` did not turn `required` off, nor did `:filterable` undo `:not_filterable`.
  Every modifier and option written in the definition is applied.
- **`ptah:config --column="id:..."` replaced a row action.** An action is stored as a column of field
  `id`; the definition now changes only the column of that field.
- **`ptah:config`: new options kept the order of the previous ones** (`colsSelectOrder`).
- **`ptah:config` wizard: a select could not be saved, and badges were never drawn.** The wizard now
  asks for the options of a select, and writes the badges as the list of `{value, color, label}` the
  screen reads (it wrote a `value: color` map).
- **`ptah:config:doctor --fix` emptied the options it could not read.** They are now reported as an
  error and left as they are.
- **`ptah:check` cleared the preferences of the `--as` user when the listing query failed.** The query
  now runs before the listing: nothing is removed, and the message is the database's.
- **`ptah:check --write` failed on short text columns.** The sample now fits the column's length.

## [0.3.2] - 2026-12-10

### Added

- **`urlFiltersTitle`**: the screen's own title for the link filters banner. `/filters/url` now
  answers `{ data, title }` (`title` trimmed, null when not set) and the config editor reads and
  writes it, as ptah PHP 1.71.0. Shown by `@ptah-ui/kit` 0.2.1; an older kit keeps the default
  words.

## [0.3.1] - 2026-12-09

### Fixed

- **`%field%` in the row link** (`configLinkLinha`): only `%id%` was replaced, so `/pets/%pet_id%`
  was followed literally. It is now filled like a link row action (`fill_row_template`: URL-encoded,
  never a hidden or denied column), and a field that comes out empty or null leaves the row without
  a link — as ptah PHP 1.70.1. A `false` field fills as `0` in both.
- **The link filters banner showed the stored values**: `/filters/url` now sends, in `value`, each
  value as the option's label (`colsRendererBadges`, then `colsSelect`; Yes/No on a boolean column)
  and the operator in words (`except …` for `!=` / `NOT IN`, `contains …`, `a – b`), as ptah PHP
  1.70.1.

## [0.3.0] - 2026-12-09

### Added

- **Per-row action visibility** (`actionVisibleWhen`, `actionWhenHidden`, `actionDisabledReason` on a
  `colsTipo: "action"` column), the same contract as ptah PHP and `@ptah-ui/kit`: a list of
  `{field, condition, value}` rules (AND; the `contitionStyles` conditions plus `in` / `not in`,
  aliases `not_in` / `nin`) or an `"@Function"` registered with the new
  `PtahServiceProvider::action_visibility`. Fails closed (missing field, denied or hidden column,
  invalid condition, unregistered function: the action is not shown; unregistered names are logged
  once and flagged by `ptah:check`). `actionWhenHidden: "disable"` keeps the action, disabled, with an
  empty `value` and a `reason` (`actionDisabledReason`, else the new `row_action_unavailable`
  message). Each action in a row's `actions` JSON now carries `disabled` and `reason`. The config
  editor, the config CLI and the JSON schema accept the three keys.

## [0.2.2] - 2026-12-09

### Fixed

- **Option order without `colsSelectOrder`**: the order now falls back to the `value`s of
  `colsRendererBadges` (a list, which the database does not re-order) before the map's own order —
  the same precedence as ptah PHP 1.69.3 (`SelectOptions::ordered`). The config editor opens the
  options in that order.

### Added

- `kanbanConfig.columns`: the board's own column order (a list of values; the rest follow), as ptah
  PHP 1.69.3.

## [0.2.1] - 2026-12-08

Found while porting a real app (44 screens) from ptah PHP and comparing both sides on the same
PostgreSQL database.

### Security

- **A secret column reached the browser.** Only the fixed list (`password`, `remember_token`,
  `two_factor_*`) was hidden, and a `colsTipo: password` field opened with its stored value — an
  encrypted API key came back in `GET .../record/{id}`. Now:
  - `Screen::hidden(&["secret"])` is PHP's model `$hidden` for the table: out of the listing, filters,
    search, sort, export, preferences, placeholders, kanban cards, dashboard widgets and history; in the
    form it opens empty and is write-only.
  - `colsTipo: password` behaves as in PHP (1.48.0): opens empty, empty on an edit keeps the current
    value, a typed value is stored as a bcrypt hash before the hooks. It was stored as typed.
    `Screen::password_without_hash("field")` keeps the typed value for a hook that encrypts it
    (**apps that encrypt a password field in a hook must add it**).
  - The listing's `value` of a password cell is `null` (the `html` was already `••••••`).
  - Import skips password and hidden columns (a sheet would store them as typed).

### Fixed

- **`colsReadonly` fields with `colsGravar: false` were missing from the form** (read-only screens
  opened empty). The form shows what PHP's `getFormViewCols` shows: the editable fields plus the
  `colsReadonly` ones, with `readonly: true`, never saved. `colsEditableForm: false` now removes the
  field, as PHP (it was shown read-only). The form's subtitle follows ("Fields with * are required").
- **A 403 on the CRUD API said "Forbidden"**: it now carries ptah's message
  (`crud_permission_denied`, "You do not have permission to perform this action."), as PHP.

### Added

- `Screen::component("Hub/Agents")`: the app's own Inertia page for a screen instead of `Ptah/Crud`
  (PHP's `pages` map), with the same props.

## [0.2.0] - 2026-12-07

Laravel for Rust 0.2 and computed cells (`colsMetodoCustom`).

### Upgrading from 0.1

- **Requires Laravel for Rust 0.2** (`laravel-rust = ">=0.2, <0.3"`). Laravel for Rust 0.2 moved
  `laravel::db::migrations!` to a module-level declaration and rejects the 0.1 form, and 0.1 does
  not accept the new one, so no single version of this crate builds on both. Apps still on Laravel
  for Rust 0.1.x stay on `laravel-rust-ptah = "0.1"`.
- In your app: set `laravel-rust = "0.2"` (keep your features) and `laravel-rust-ptah = "0.2"`, then
  follow Laravel for Rust's upgrade guide (`docs/upgrade.md` of the `laravel-rust` crate) — in
  `src/app.rs`, `laravel::db::migrations!(fn migrations = "database/migrations");` at module level and
  `.with_migrations(migrations())`. Then `cargo update`, `laravel migrate`, `laravel ptah:upgrade-check`.
- No change to the screen config, the HTTP contract or `@ptah-ui/kit`.

### Added

- **`colsMetodoCustom`**: `PtahServiceProvider::cell_method(name, fn)` registers the function a
  config's `"Path\Class\method(%field%, 'literal', 3)"` calls, under the same name, so a config
  imported from ptah PHP works unchanged (with or without `App\Services\`, `/` or `\`, any case).
  The arguments are parsed exactly as PHP's `resolveCustomMethod` (`str_getcsv`, `%field%` = the row's
  value or `""` when null, missing or denied, quoted literals, numbers); the result is escaped unless
  `colsMetodoRaw: true`, and it has the highest priority in the cell, the group-break heading and
  print. The column stays unsortable, as in PHP. An unregistered name keeps the old behaviour (the
  value) and `ptah:check` / `ptah:screen` warn about it. `ptah::cell_arg_text` gives an argument's
  PHP `(string)`; `ptah::CellMethod` is the stored function type.
- README: "Real time in production" — screen broadcasts and the notification bell need a production
  WebSocket server (managed Reverb on Laravel Cloud, self-hosted Laravel Reverb, or another
  Pusher-protocol server), a queue worker and `/broadcasting/auth`; polling is a fallback, not the
  recommended setup.

### Changed

- The crate's embedded migrations use the module-level `migrations!` of Laravel for Rust 0.2.
- Laravel for Rust 0.2 changes inherited by apps: sticky read/write connections by default
  (`DB_STICKY`), zero `Decimal`s keep their scale (`0.00`), JSON key budget tied to `LimitBody`.

### Fixed

- `ptah:check` warned that every route-specific config "is never used", even one a screen reads
  through `Screen::config_route` (or a screen key equal to the route). It now warns only when no
  registered screen of the table reads that route, and renders the check with the screen that does.

### Differences from PHP (colsMetodoCustom)

- A registered Rust function instead of a class of `App\Services`; the arguments are the row's JSON
  values (a date is the database text, not a Carbon; `%relation.field%` only reads nested JSON in the
  row — there are no Eloquent relations).
- An unregistered or failing (panicking) function shows the value escaped once; PHP escapes it twice
  (`&` shows as `&amp;`).
- As in PHP, the Excel/PDF files and the kanban/calendar cards use the stored value, not the method.

## [0.1.0] - 2026-12-03

First public release: a port of [jonytonet/ptah](https://github.com/jonytonet/ptah) (Laravel PHP) to
**Laravel for Rust 0.1.x (beta)**, released together with ptah PHP 1.68.0 and
[`@ptah-ui/kit`](https://www.npmjs.com/package/@ptah-ui/kit) 0.1.0, the React/Vue front end both
share. Low-code CRUD screens configured in the database (`crud_configs`, the PHP JSON), served on the
same headless API contract.

### Requirements

- Rust 1.99+ (edition 2024), Laravel for Rust 0.1.x (`laravel-rust = "0.1"`, tested with 0.1.4).
- PostgreSQL (the `postgres` feature, on by default).
- Node.js/npm for `@ptah-ui/kit` (React 19 or Vue 3.5, Inertia, Vite).

### Install and stacks

- `PtahServiceProvider` with `Screen::new(key, table)` (`.page`, `.gate`, `.label`, `.icon`,
  `.hide_from_menu`, `.hooks`, `.history`, `.attachments`, `.config_route`).
- `ptah:install` (idempotent): provider wiring, `src/ptah_screens.rs`, auth, the Inertia pages
  (CRUD, login/2FA/profile, dashboard, exports, administration), the persistent layout, CSRF, icons,
  error pages, the notification channel and `npm install @ptah-ui/kit` (`--ui-path` for a local
  checkout, `--skip-npm`, `--no-auth`). A generated file is only replaced while it is an unedited
  previous version.
- React (the skeleton's stack) or Vue: `ptah:install --stack vue` (or detected from `@inertiajs/vue3`)
  swaps the Inertia entry, the Vite plugin and writes the `.vue` pages and `PtahShell.vue`.
- `ptah:forge Entity --fields=...` (migration, model, screen config, screen registration; PHP type
  names, `enum(a|b)`, `default=`, real `foreignId` FKs, `--no-menu`), `--db` (from an existing table),
  `--api` (JSON handlers, routes, OpenAPI 3.1) and `--factory` (factory + seeder).

### Listing and filters

- Search (also through relations and masks), sort, pagination, per-type filter operators, quick
  dates, `customFilters` (direct, `whereHas`, aggregate), link filters `?f[...]`, advanced search,
  "filter by this value", saved filters; money in cents filtered in currency units.
- Relations without models (`colsRelacao`, nested, `colsRelacaoBusca`, `colsRelacaoNested`) resolved
  from the database (Laravel conventions or the optional `relations` key); `joins` and `colsSource`
  checked against `information_schema`.
- Every PHP renderer, `contitionStyles` (rows, cards and kanban cards; the front end picks a readable
  text colour and the row's `--pc-row-ink`), hex badges (`pc-hexbadge`), cell style/class/icon, row link.
- Totals, group breaks with subtotals, `groupBy` + aggregates; row actions, bulk actions
  (`ptah::BulkActionHandler`), trash with undo; per-user preferences (`crud.{table}`, PHP's 2.3.0
  format).

### Form and validation

- Searchdropdowns (model, relation labels, cascade, service sources, masked labels), masks
  (`mask_preset`, `mask`), money in cents, uploads (image/file), computed fields (`colsOnChange`, a
  closed evaluator of the `symfony/expression-language` syntax), form drafts.
- The PHP rules (`colsRequired`, `colsValidations`: min/max, digits, between, regex, alpha, dates,
  confirmed, unique, dateFormat, cpf, cnpj, phone, ncm…) with the Laravel validator's messages in en
  and pt_BR.
- Lifecycle hooks (`ptah::CrudHooks`: before/after create/update, before_delete, deletion_blocked);
  `created_by`/`updated_by` filled when the table has them.

### Permissions, RBAC and auth

- Optional auth module: login, forgot/reset password, 2FA (TOTP, e-mail code, recovery codes),
  profile (data, password, photo, appearance, active sessions), with ptah PHP's limits and rules.
- Per-screen `ptah::Gate` and named abilities, or the optional modules: companies (active company,
  switcher, `companyField` scope everywhere) and RBAC (roles, pages, objects, per-company roles,
  `colsPermission`, audit, cache) with their admin screens; `ptah::can`, `require_permission`,
  `require_master`; `PTAH_PERMISSION_DRIVER=gate`. Commands `ptah:module`, `ptah:seed-defaults`,
  `ptah:permission:sync`, `ptah:permission:why`, `ptah:audit-prune`.

### Dashboard

- `ptah::Widget` (`stat`, `trend`, `breakdown`, `latest`) declared in the provider, groups,
  `GET /ptah/api/dashboard`, the `/dashboard` page; PHP's `DashboardService` rules (company, trash,
  permission, cache, periods); numbers in the language's separators; a failing widget shows a
  translated message (detail in the log and with `APP_DEBUG`).

### Kanban, calendar, cards and master/detail

- `kanbanConfig` (locked columns, transitions, `with`, the "invalid value" column) and
  `calendarConfig`; `GET {screen}/kanban`, `GET {screen}/calendar`, `POST {screen}/{id}/move`.
- Each kanban card carries `style` — the row's `contitionStyles` rule, raw or `null` — and the front
  end paints it with the row's readable text colour (as ptah PHP 1.68.0).
- Card view (responsive), master/detail child screens (`masterDetail`, parent key locked).

### History, attachments, import and export

- Record history (`ptah:history:install`), attachments (`ptah:attachments:install`, private disk).
- Import of CSV (Brazilian Excel: `;`, Windows-1252, BOM), XLSX and XLS with review and an
  all-or-nothing transaction.
- Export to XLSX (`rust_xlsxwriter`), PDF (`pdf-writer`, the base fonts as PHP's FPDF) and print, with
  what the listing shows (labels, order, dates) and the language's booleans and number separators;
  queued export for large volumes (`ptah_exports`, the exports panel, `ptah:export-prune`).

### Config editor and CLI

- The visual config editor (the gear of the listing) on PHP's contract: the 24 editor actions,
  preview, audience count, merge and schema validation; it writes to the screen's route.
- `ptah:config` (flags and wizard), `ptah:config:doctor`, `ptah:config:export-all` / `import-all`
  (PHP's envelope — an export from PHP imports here and vice versa), `ptah:config:relabel`,
  `ptah:docs`, `ptah:field {Entity} add`, `ptah:blueprint spec.json` (PHP's spec format).

### Menu, companies, notifications and settings

- Layout with menu (`config` or `database` driver), personal menu, "go to a screen" box; menu admin
  (`PTAH_MODULE_MENU`, `/ptah-menu`, `ptah:menu-sync`, `ptah:menu-cache-clear`).
- Notification centre (optional): `ptah::notify*`, the bell, per-screen rules, real time,
  `ptah:notification-prune`.
- System settings (`ptah::SettingDef`, `ptah::setting*`, `/ptah-settings`, `ptah:settings:install`).

### AI and MCP

- Optional AI assistant (`PTAH_MODULE_AI_AGENT`): the chat and the provider screen, 12 providers
  (OpenAI, Anthropic, Gemini, xAI, DeepSeek, Groq, Mistral, OpenRouter, Perplexity, Z, Ollama,
  OpenAI-compatible) plus a `fake` provider for tests, SSE streaming, tools (`ptah::AiTool`) with
  permissions and confirmable actions, `/commands`, attachments, rate limit and daily token budget.
- `ptah:mcp`: an MCP server (stdio) with the nine read-only tools of PHP's `PtahServer`.
- `ptah:skills` (agent skills + `AGENTS.md` block) and `ptah:ide` (CrudConfig JSON Schema).

### Diagnostic tools

- `ptah:map`, `ptah:screen`, `ptah:check` (with `--write` in a rolled-back transaction),
  `ptah:why-empty`, `ptah:last-error`, `ptah:upgrade-check` — the PHP commands with the same output.

### Language

- Server and screens in `en` or `pt_BR` (`PTAH_LOCALE`, default `pt_BR`): validation, toasts, API
  messages, auth, e-mails, error pages, exports and the dashboard numbers, with the keys and texts of
  ptah PHP's `ui.php`. Tests refuse hard-coded visible text in the generated pages and the views and a
  translation key missing in either language.
- Brand logo and colours (`PTAH_BRAND_LOGO`, `PTAH_COLOR_*`), the saved light/dark theme on the first
  frame, themed error pages (403, 404, 419, 429, 500, 503).

### Compatibility with ptah PHP

- Same JSON contract and screen config. A parity campaign against ptah PHP 1.67.6/1.67.7 on the same
  PostgreSQL database compared ~680 API calls JSON to JSON and 13 exported files cell by cell and page
  by page, in light and dark mode; every difference was fixed on the side that was wrong (several in
  PHP).
- Accepted differences: the body of a bare 404 (`''` vs `Not Found`), `''` vs `null` in `BETWEEN`
  lists, a relative vs absolute export URL, the editor's `hints.traitMissing` (always `false` here).
- By design: the CLI `{model}` is the screen's table (a registered key or the PHP model name also
  work); hooks are code, not names in the config; no `$fillable`/accessors; relations come from the
  database; `ptah:blueprint` needs two runs (the generated code must be compiled).
- Rust additions: the `relations` config key, `ptah:notification-prune`, the `fake` AI provider,
  `PTAH_LOGO_DISK`, `selectAllMatching` in the bulk endpoint.

### Known limitations

- PostgreSQL only; React and Vue only (no Blade/Livewire, no Bootstrap CSS option).
- `colsMetodoCustom` and hooks named in the config (PHP classes) are not available; preferences need
  a logged-in user; the queued-export worker cannot call the app's `Gate`; no guest AI chat; no stack
  traces in `ptah:last-error`; `PTAH_FORCE_LOCALE`, `PTAH_ERROR_PAGES` and the 405 page do not exist.
- Laravel for Rust is in beta: the crate's API may change in 0.2.

### Development history (summary)

Built in phases before this release: F0–F1 (screens, listing, auth, layout, language), F2 (form,
uploads, hooks, export, queued export, computed fields), F3 (companies, permissions, notifications,
settings), F4 (kanban/calendar, master/detail, history, attachments, import, config editor and CLI,
dashboard, menu admin), F5 (diagnostic tools, MCP, skills, AI assistant, Vue stack), followed by two
parity rounds with ptah PHP, a UI and contrast review, a language audit and the move of the front end
to the npm package `@ptah-ui/kit` (an app on the old local `@ptah/ui` is updated by `ptah:install`
and flagged by `ptah:upgrade-check`).

[Unreleased]: https://github.com/jonytonet/laravel-rust-ptah/compare/v0.2.0...HEAD
[0.2.0]: https://github.com/jonytonet/laravel-rust-ptah/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/jonytonet/laravel-rust-ptah/releases/tag/v0.1.0
