use laravel::db::AnyTransaction;

// A mesma tabela do ptah PHP (2024_01_03_000000_create_menus_table): um menu
// montado la vale aqui (e as chaves `m<id>` do menu pessoal tambem). So cria se faltar.
pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    if tx.schema().has_table("menus").await? {
        return Ok(());
    }

    tx.schema()
        .create("menus", |table| {
            table.id();
            table.foreign_id("parent_id").nullable().references("menus").null_on_delete();
            table.string("text");
            table.string("url").nullable();
            table.string("icon").nullable().default("bx bx-circle");
            table.enumeration("type", ["menuLink", "menuGroup"]).default("menuLink");
            table.enumeration("target", ["_self", "_blank"]).default("_self");
            table.small_integer("link_order").default(0);
            table.boolean("is_active").default(true);
            table.big_integer("created_by").nullable();
            table.big_integer("updated_by").nullable();
            table.big_integer("deleted_by").nullable();
            table.timestamps();
            table.soft_deletes();
            table.index(["parent_id", "is_active", "link_order"]);
        })
        .await
}
