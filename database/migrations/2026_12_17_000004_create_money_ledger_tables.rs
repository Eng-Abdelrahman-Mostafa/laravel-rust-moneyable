use laravel::db::Transaction;

/// Ledger accounts (owner + purse + currency) and their append-only entries.
pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("money_ledger_accounts", |table| {
            table.id();
            table.string("owner").length(191);
            table.string("purse").length(100);
            table.string("currency").length(8);
            table.big_integer("balance").default(0);
            table.string("overdraft").length(20);
            table.big_integer("overdraft_limit").nullable();
            table.timestamps();
            table.unique(["owner", "purse", "currency"]);
        })
        .await?;
    tx.schema()
        .create("money_ledger_entries", |table| {
            table.id();
            table.big_integer("account_id");
            table.string("direction").length(10);
            table.big_integer("amount");
            table.big_integer("balance_after");
            table.big_integer("reversed").default(0);
            table.big_integer("reverses").nullable();
            table.string("reference").length(191).nullable();
            table.string("description").nullable();
            table.string("idempotency_key").length(191).nullable();
            table.text("metadata").nullable();
            table.timestamp("created_at");
            table.index(["account_id"]);
            table.unique(["account_id", "idempotency_key"]);
        })
        .await
}
