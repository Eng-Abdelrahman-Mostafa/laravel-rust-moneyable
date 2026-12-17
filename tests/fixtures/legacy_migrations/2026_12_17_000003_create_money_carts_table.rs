use laravel::db::Transaction;

/// Saved carts (the cart is a JSON document).
pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("money_carts", |table| {
            table.string("id").length(191).primary();
            table.string("owner").length(191).nullable();
            table.text("payload");
            table.timestamp("expires_at").nullable();
            table.timestamps();
            table.index(["owner"]);
        })
        .await
}
