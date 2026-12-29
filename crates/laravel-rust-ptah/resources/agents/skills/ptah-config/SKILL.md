---
name: ptah-config
description: Read and change the CrudConfig JSON of a laravel-rust-ptah screen (Laravel for Rust) correctly — the cols/customFilters/contitionStyles/joins/permissions/exportConfig keys, the ptah:config CLI flags, the visual editor, export/import between environments and the PHP package, the JSON Schema for editors, and the doctor. Use whenever writing, reviewing or debugging a screen's configuration, a crud_configs row, or a ptah:config command.
---

# The CrudConfig of a laravel-rust-ptah screen

One row of `crud_configs` per screen: `model` = the **table**, `route = ""` (the Rust engine reads
only the global config), `config` = the JSON. It is the same JSON as the PHP package: an
`ptah:config:export-all` file from PHP imports here (`ptah:config:import-all`) and back.

## Read first

```shell
laravel ptah:screen products          # the screen in ~20 lines
laravel ptah:config products --list   # the config as a table
laravel ptah:docs column              # every column option, from the parser itself
```

## The keys that matter

- `cols[]`: one entry per column. `colsNomeFisico` (column or relation path), `colsNomeLogico`
  (label), `colsTipo` (text, number, date, select, searchdropdown, boolean, file, image, ... or
  `action` for a row action), `colsGravar` (in the form), `colsRequired`, `colsVisibleList`,
  `colsIsFilterable`, `colsRenderer` (+ `colsRenderer*`), `colsMask`, `colsSelect`, `colsRelacao` /
  `colsRelacaoExibe`, `colsSD*` (searchdropdown), `colsValidations`, `colsPermission`.
  A `cols*` key outside the known list is ignored by the runtime — the doctor names it.
- `colsTipo` also takes `richtext` (formatted text), `repeater` (a list of lines in one JSON column, with
  `colsRepeater: "product=Product,required; qty=Quantity,number"`) and `manytomany` (`colsPivotTable`,
  `colsPivotForeign`, `colsPivotRelated`, with `colsSDModel` and `colsSDLabel`). `colsRelacaoLink: "clients"` turns a
  relation into a link to `/clients?f[id]=<key>`.
- `tabs[]` (`key`, `label`, `color`, `filters[]{field, operator, value}`) are tabs with a count over the listing;
  `compare.enabled` compares the selected rows; `conflictCheck.enabled` (on by default) keeps two people from
  erasing each other's changes.
- A plugin adds types with a dot in the name: `br.cep`, `br.cnpj`, `br.cpf`, `br.phone`, `br.pix` (the crate `laravel-rust-ptah-br`).
  `colsFill` sends what the CEP or the CNPJ finds to other fields: `{"street": "address", "city": "city"}`.
- The crate `laravel-rust-ptah-webhooks` sends the records that change to other systems; its screens are `/ptah-webhooks` and `/ptah-webhook-deliveries`.
- The crate `laravel-rust-ptah-health` watches the application: the screen is `/ptah-health`, and `ptah:health` exits with 1 when there is a problem.
- Row actions are `cols` entries with `colsTipo: "action"` (`actionType`, `actionValue` with
  `%id%`, `actionIcon`, `actionColor`, `actionPermission`). A top-level `actions` is never read.
- `customFilters[]` (`field`, `colsFilterType`, `defaultOperator`, `whereHas`, `aggregate`), never
  `filters`.
- `contitionStyles[]` (`field`, `condition`, `value`, `style`) — the misspelling is the real key.
- `joins[]` (`type`, `table`, `first`, `second`, `select[]{column, alias}`); a column showing a
  joined value uses the alias as `colsNomeFisico` and `colsSource: "table.column"`.
- `permissions` (`permissionIdentifier`, `create|edit|delete|restore|export`, `show*Button`),
  `uiPreferences.perPage`, `exportConfig`, `bulkActions`, `kanbanConfig`, `calendarConfig`,
  `masterDetail`, `importConfig`, `formDraft`, `notifications.rules`, `broadcast`.

## Change it

- CLI (merges into the saved config, validates, `--dry-run` shows the result):
  `laravel ptah:config products --column="field:type[:modifier][:key=value]" --action=... --filter=... --style=... --join=... --tab="late:label=Late:where=due < {today}" --set=key=value --permission=action=gate`
- The visual editor: the gear on the screen (`ptah::can_manage_config`).
- Never write `crud_configs` with raw SQL: every save goes through the validator (same messages as
  PHP), and the engine caches nothing that a direct write would refresh.

## Check it

- `laravel ptah:config:doctor` audits every saved row; `--fix` migrates legacy sections
  (`actions`, `filters`, `styles`, `permissions.identifier`).
- A config you wrote by hand: `laravel ptah:config:doctor --config='<json>' --model=<table>` (or
  `--file=x.json`) before saving.
- Editors: `laravel ptah:ide` writes `.ptah/ide/crud-config.schema.json` (and the export-file
  schema); point `"$schema"` at it.

## Move it between environments

```shell
laravel ptah:config:export-all database/ptah/crud-configs
laravel ptah:config:import-all database/ptah/crud-configs   # refused files are listed; exit 1
```
