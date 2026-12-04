use laravel::db::AnyTransaction;

// A mesma tabela do ptah PHP (2024_01_04_000004): `obj_key` e unico por pagina + secao.
pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    if tx.schema().has_table("ptah_page_objects").await? {
        return Ok(());
    }

    tx.schema()
        .create("ptah_page_objects", |table| {
            table.id();
            table.foreign_id("page_id").references("ptah_pages").cascade_on_delete();
            table.string("section").default("main");
            table.string("obj_key");
            table.string("obj_label");
            table.enumeration("obj_type", ["page", "button", "field", "link", "section", "api", "report", "tab"]).default("button");
            table.integer("obj_order").default(0);
            table.boolean("is_active").default(true).index();
            table.big_integer("created_by").nullable().index();
            table.big_integer("updated_by").nullable().index();
            table.timestamps();
            table.unique(["page_id", "section", "obj_key"]);
            table.index(["page_id", "is_active"]);
        })
        .await
}
