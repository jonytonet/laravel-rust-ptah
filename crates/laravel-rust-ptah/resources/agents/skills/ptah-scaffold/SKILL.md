---
name: ptah-scaffold
description: Scaffold a complete laravel-rust-ptah CRUD (Laravel for Rust) from an entity or table description — ptah:forge with fields (or --db from an existing table, --api, --factory), migrate, the post-scaffold checks, then ptah:config for the listing. Use whenever the user wants a new entity, model, screen or CRUD ("gerar entidade", "novo CRUD", "scaffold X", "cria um CRUD de ..."), or hands over a table/fields to turn into a screen, or a set of related entities (ptah:blueprint).
---

# Scaffolding a screen with laravel-rust-ptah

## 1. One entity

```shell
laravel ptah:forge Product --fields="name:string(120),sku:string(40):unique,price:decimal(10,2),status:enum(active|inactive):default(active),category_id:foreignId:nullable"
laravel migrate
```

- Types: `string(n)`, `char(n)`, `text`, `longtext`, `integer`, `bigInteger`, `smallInteger`,
  `unsignedBigInteger`, `tinyInteger`, `decimal(p,s)`, `float`, `double`, `boolean`, `date`,
  `datetime`, `timestamp`, `time`, `json`, `jsonb`, `enum(a|b)`, `foreignId`.
- Modifiers: `nullable`, `unique`, `index`, `default(x)`, `label=Rotulo`.
- Options: `--db` (fields from an existing table, no migration), `--api` (JSON handlers, routes and
  OpenAPI), `--factory` (factory + seeder), `--no-soft-deletes`, `--no-menu`, `--force`.

It writes `database/migrations/<stamp>_create_<table>_table.rs`, `src/models/<entity>.rs`, the
config row in `crud_configs` (the PHP generator's defaults: export on, filterable columns,
`permissionIdentifier` `page<Entity>`) and `Screen::new("<table>", "<table>").page("/<table>")` in
`src/ptah_screens.rs`. **Rebuild** (`cargo build`) before the new screen exists in the binary.

## 2. Several related entities

Write a spec (the PHP `ptah:blueprint` format) and run it; FKs are ordered topologically, a cycle is
refused, migration stamps are strictly increasing:

```shell
laravel ptah:blueprint module.json --dry-run
laravel ptah:blueprint module.json
cargo build && laravel ptah:blueprint module.json   # second pass: config, menu, permissions, seeds
```

## 3. After scaffolding (mandatory)

1. `laravel ptah:check <table>` — the config against the table (NOT NULL columns the form never
   fills, relations, masks). Fix every `error`.
2. `laravel ptah:screen <table>` — confirm columns, labels, filters.
3. Labels: `laravel ptah:config:relabel --dry-run` (accents), then adjust with
   `laravel ptah:config <table> --column="field:type:label=Nice label"`.
4. Relations: a `*_id` column becomes a searchdropdown with
   `--column="category_id:searchdropdown:sd_model=categories:sd_label=name"`
   (see `laravel ptah:docs column`).
5. Permissions (module on): `laravel ptah:permission:sync`.
6. `npm run build`, open `/<table>`.

## 4. Configure the listing

Declarative, repeatable and reviewable — prefer it to the interactive wizard:

```shell
laravel ptah:config products --column="status:select:options=active:Ativo,inactive:Inativo:renderer=badge" \
  --filter="price:number:operator=>=:label=Preço" \
  --style="status:==:inactive:color:#B91C1C;" \
  --set=perPage=50 --dry-run
```

Validate a hand-written JSON before saving: `laravel ptah:config:doctor --config='{"cols":[...]}' --model=products`.
