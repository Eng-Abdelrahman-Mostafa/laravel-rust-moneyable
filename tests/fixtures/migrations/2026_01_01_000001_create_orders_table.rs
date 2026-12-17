use laravel::db::Transaction;
use laravel::db::Driver;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    let sqlite = tx.driver() == Driver::Sqlite;
    tx.schema()
        .create("orders", |table| {
            table.id();
            table.big_integer("total_amount");
            table.string("total_currency");
            table.big_integer("refunded_amount");
            table.string("refunded_currency");
            if sqlite {
                // SQLite has no exact decimal: keep the digits as text.
                table.string("price_amount");
            } else {
                table.decimal("price_amount", 18, 3);
            }
            table.string("price_currency");
            table.json("snapshot");
            table.timestamps();
        })
        .await
}
