use laravel::db::Transaction;

/// Coupon redemptions, and one counter row per code that redemptions lock.
pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("money_coupon_usages", |table| {
            table.string("code").length(100).primary();
            table.big_integer("uses").default(0);
            table.timestamp("updated_at");
        })
        .await?;
    tx.schema()
        .create("money_coupon_redemptions", |table| {
            table.id();
            table.string("code").length(100);
            table.string("customer").length(191).nullable();
            table.string("reference").length(191);
            table.timestamp("created_at");
            table.unique(["code", "reference"]);
            table.index(["code", "customer"]);
        })
        .await
}
