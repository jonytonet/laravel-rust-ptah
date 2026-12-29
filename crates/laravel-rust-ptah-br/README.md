# laravel-rust-ptah-br

Brazilian field types for [laravel-rust-ptah](https://crates.io/crates/laravel-rust-ptah), the admin panel and
low-code CRUD for Laravel for Rust: CEP and CNPJ that fill the address and the company, CPF, phone, and Pix key.

```bash
cargo add laravel-rust-ptah-br
```

```rust
PtahServiceProvider::new().plugin(ptah_br::Br::new())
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

Messages are in English or Portuguese, after `PTAH_LOCALE`.

## License

MIT
