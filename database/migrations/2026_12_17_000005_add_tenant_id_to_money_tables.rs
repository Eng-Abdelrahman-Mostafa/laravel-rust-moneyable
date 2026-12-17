use laravel::db::Transaction;

/// Give every table an owner: `tenant_id` is `''` for the central application's rows and the
/// tenant's id for a tenant's, and the unique keys become unique per owner.
///
/// Run by `tenants:migrate` on an existing tenant database (with the `tenancy` feature), it marks
/// the rows already there as that tenant's, so they stay visible in the tenant's scope. Rows of a
/// central or shared database stay central.
pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    for table in [
        "money_exchange_rates",
        "money_coupon_usages",
        "money_coupon_redemptions",
        "money_carts",
        "money_ledger_accounts",
        "money_ledger_entries",
    ] {
        tx.schema()
            .alter(table, |table| {
                table.string("tenant_id").length(64).default("");
            })
            .await?;
    }

    tx.schema()
        .alter("money_exchange_rates", |table| {
            table.drop_index("money_exchange_rates_base_quote_effective_on_index");
            table
                .index(["tenant_id", "base", "quote", "effective_on"])
                .name("money_rates_owner_pair_index");
        })
        .await?;

    tx.schema()
        .alter("money_coupon_usages", |table| {
            table.drop_primary();
        })
        .await?;
    tx.schema()
        .alter("money_coupon_usages", |table| {
            table.primary(["tenant_id", "code"]);
        })
        .await?;

    tx.schema()
        .alter("money_coupon_redemptions", |table| {
            table.drop_unique("money_coupon_redemptions_code_reference_unique");
            table.drop_index("money_coupon_redemptions_code_customer_index");
            table
                .unique(["tenant_id", "code", "reference"])
                .name("money_redemptions_owner_reference_unique");
            table
                .index(["tenant_id", "code", "customer"])
                .name("money_redemptions_owner_customer_index");
        })
        .await?;

    tx.schema()
        .alter("money_carts", |table| {
            table.drop_primary();
            table.drop_index("money_carts_owner_index");
        })
        .await?;
    tx.schema()
        .alter("money_carts", |table| {
            table.primary(["tenant_id", "id"]);
            table
                .index(["tenant_id", "owner"])
                .name("money_carts_tenant_owner_index");
        })
        .await?;

    tx.schema()
        .alter("money_ledger_accounts", |table| {
            table.drop_unique("money_ledger_accounts_owner_purse_currency_unique");
            table
                .unique(["tenant_id", "owner", "purse", "currency"])
                .name("money_ledger_accounts_owner_unique");
        })
        .await?;

    tx.schema()
        .alter("money_ledger_entries", |table| {
            table
                .index(["tenant_id", "account_id"])
                .name("money_ledger_entries_tenant_index");
        })
        .await?;

    // Inside a tenant that has its own database or schema (`tenants:migrate`), the rows already
    // there are that tenant's. On the central connection (one shared database) they stay central.
    #[cfg(feature = "tenancy")]
    if let Some(tenant) = tenancy::current_id()
        && let Ok(tenancy) = tenancy::Tenancy::current_instance().await
        && laravel::db::manager().default_connection_name() != tenancy.central_connection()
    {
        let tenant = tenant.to_string();
        for table in [
            "money_exchange_rates",
            "money_coupon_usages",
            "money_coupon_redemptions",
            "money_carts",
            "money_ledger_accounts",
            "money_ledger_entries",
        ] {
            let placeholder = if tx.driver() == laravel::db::Driver::Postgres {
                "$1"
            } else {
                "?"
            };
            tx.query(laravel::db::AssertSqlSafe(format!(
                "UPDATE {table} SET tenant_id = {placeholder} WHERE tenant_id = ''"
            )))
            .bind(tenant.clone())
            .update()
            .await?;
        }
    }
    Ok(())
}
