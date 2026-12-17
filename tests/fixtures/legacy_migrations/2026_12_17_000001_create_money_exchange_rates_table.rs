use laravel::db::Transaction;

/// Dated exchange rates. Rates are text so SQLite keeps every digit; days are `YYYY-MM-DD` text so
/// "on or before" compares the same on every database.
pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("money_exchange_rates", |table| {
            table.id();
            table.string("base").length(8);
            table.string("quote").length(8);
            table.string("rate").length(64);
            table.string("per").length(64);
            table.string("effective_on").length(10);
            table.string("provider").length(100);
            table.timestamps();
            table.index(["base", "quote", "effective_on"]);
        })
        .await
}
