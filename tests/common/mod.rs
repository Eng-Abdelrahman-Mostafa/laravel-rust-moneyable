//! Test applications on SQLite (always), PostgreSQL and MySQL (when their URLs are set).

#![allow(dead_code)]

use laravel::Application;
use laravel::foundation::ApplicationBuilder;

#[cfg(feature = "database")]
laravel::db::migrations!(pub fn fixture_migrations = "tests/fixtures/migrations");

/// An environment variable, `None` when unset or empty.
pub fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|value| !value.is_empty())
}

/// Whether `MONEY_TEST_STRICT` is set: a backend that would be skipped fails instead.
pub fn strict() -> bool {
    env("MONEY_TEST_STRICT").is_some_and(|value| value != "0")
}

/// A database the tests run against.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Backend {
    Sqlite,
    Postgres,
    Mysql,
}

impl Backend {
    /// Every backend compiled in and configured; skipped ones are reported (or fail in strict mode).
    #[allow(unused_mut, clippy::vec_init_then_push)]
    pub fn available() -> Vec<Backend> {
        let mut backends = Vec::new();
        #[cfg(feature = "sqlite")]
        backends.push(Backend::Sqlite);
        #[cfg(feature = "postgres")]
        match env("MONEY_TEST_POSTGRES_URL") {
            Some(_) => backends.push(Backend::Postgres),
            None => skip("MONEY_TEST_POSTGRES_URL is not set"),
        }
        #[cfg(feature = "mysql")]
        match env("MONEY_TEST_MYSQL_URL") {
            Some(_) => backends.push(Backend::Mysql),
            None => skip("MONEY_TEST_MYSQL_URL is not set"),
        }
        backends
    }

    /// The `DATABASE_URL` for this backend.
    pub fn url(self) -> String {
        match self {
            Backend::Sqlite => {
                let dir = std::env::temp_dir().join("laravel_rust_moneyable_tests");
                std::fs::create_dir_all(&dir).expect("a temporary directory");
                format!("sqlite://{}/money.sqlite?mode=rwc", dir.display())
            }
            Backend::Postgres => format!(
                "{}/laravel_rust_moneyable_test",
                env("MONEY_TEST_POSTGRES_URL")
                    .unwrap()
                    .trim_end_matches('/')
            ),
            Backend::Mysql => format!(
                "{}/laravel_rust_moneyable_test",
                env("MONEY_TEST_MYSQL_URL").unwrap().trim_end_matches('/')
            ),
        }
    }

    /// The `DB_CONNECTION` name.
    pub fn connection(self) -> &'static str {
        match self {
            Backend::Sqlite => "sqlite",
            Backend::Postgres => "pgsql",
            Backend::Mysql => "mysql",
        }
    }
}

fn skip(reason: &str) {
    assert!(!strict(), "MONEY_TEST_STRICT is set, but {reason}");
    eprintln!("{reason}; skipping that backend");
}

#[cfg(feature = "database")]
/// An application on `backend` with the package's and the fixtures' migrations, each test in its
/// own rolled-back database copy.
pub fn configure(backend: Backend) -> ApplicationBuilder {
    Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_env("DB_CONNECTION", backend.connection())
        .with_env("DATABASE_URL", backend.url())
        .with_providers(|providers| {
            providers.add(money::MoneyServiceProvider::new());
        })
        .with_migrations(fixture_migrations())
        .refresh_database()
}

/// An application without a database, with the money provider and extra environment.
pub fn plain(env: &[(&str, &str)]) -> ApplicationBuilder {
    let mut builder = Application::configure().for_testing(env!("CARGO_MANIFEST_DIR"));
    for (key, value) in env {
        builder = builder.with_env(*key, *value);
    }
    builder.with_providers(|providers| {
        providers.add(money::MoneyServiceProvider::new());
    })
}

#[cfg(feature = "database")]
/// Run `test` once per available backend, each in a freshly booted application.
pub async fn each_backend<F, Fut>(test: F)
where
    F: Fn(Backend) -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    for backend in Backend::available() {
        let app = configure(backend).create();
        app.scope(async || test(backend).await).await;
    }
}

/// Applications with laravel-rust-tenants: a fresh central database `lrt_<label>_<run>` on a
/// backend, an isolation mode, the money tables migrated centrally and (with database isolation)
/// into every tenant database.
#[cfg(feature = "tenancy")]
pub mod tenancy_app {
    use laravel::Application;
    use money::overrides::DatabaseSettings;
    use tenancy::{Tenancy, TenancyConfig, TenancyServiceProvider, Tenant};

    use super::{Backend, env};

    /// This run's SQLite directory.
    pub fn sqlite_dir() -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("money_lrt_{}", tenancy::testing::run_id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn url(backend: Backend, database: &str) -> String {
        match backend {
            Backend::Sqlite => format!(
                "sqlite://{}/{database}.sqlite?mode=rwc",
                sqlite_dir().display()
            ),
            Backend::Postgres => format!(
                "{}/{database}",
                env("MONEY_TEST_POSTGRES_URL")
                    .unwrap()
                    .trim_end_matches('/')
            ),
            Backend::Mysql => format!(
                "{}/{database}",
                env("MONEY_TEST_MYSQL_URL").unwrap().trim_end_matches('/')
            ),
        }
    }

    /// The tenant migrations: the money tables and the settings table.
    pub fn tenant_migrations() -> laravel::db::Migrations {
        let mut migrations = money::migrations::tenant();
        migrations.add(money::migrations::settings_table());
        migrations
    }

    /// Run `test` in an application on `backend` with `isolation` (`none` or `database`);
    /// `settings` is the money settings provider (none: the defaults); `tenant_migrations`
    /// replaces the money migrations (of each tenant, or of the shared database).
    pub async fn run<F, Fut>(
        backend: Backend,
        isolation: &str,
        label: &str,
        settings: Option<DatabaseSettings>,
        tenant_migrations: Option<fn() -> laravel::db::Migrations>,
        test: F,
    ) where
        F: FnOnce(Tenancy) -> Fut,
        Fut: std::future::Future<Output = ()>,
    {
        eprintln!("{label}: {backend:?}, TENANCY_ISOLATION={isolation}");
        let label = format!("{label}_{}", backend.connection());
        let central = tenancy::testing::database_name(&label);
        let per_tenant = isolation != "none";
        let app = Application::configure()
            .for_testing(env!("CARGO_MANIFEST_DIR"))
            .with_env("DB_CONNECTION", backend.connection())
            .with_env("DATABASE_URL", url(backend, &central))
            .with_env("CACHE_STORE", "memory")
            .with_env("QUEUE_CONNECTION", "sync")
            .with_env("SESSION_DRIVER", "memory")
            .with_env("TENANCY_ISOLATION", isolation)
            .with_env("TENANCY_CENTRAL_DOMAINS", "central.test")
            .with_config({
                let label = label.clone();
                move |config, _| {
                    tenancy::testing::configure(config.section_mut::<TenancyConfig>(), &label);
                }
            })
            .with_providers(move |providers| {
                providers.add(TenancyServiceProvider::new().bootstrappers(move |builder| {
                    let builder = builder
                        .default_bootstrappers()
                        .bootstrapper(money::settings::SettingsBootstrapper::new());
                    if per_tenant {
                        builder.tenant_migrations(
                            tenant_migrations.map_or_else(self::tenant_migrations, |make| make()),
                        )
                    } else {
                        builder
                    }
                }));
                let mut money = money::MoneyServiceProvider::new().without_migrations();
                if let Some(settings) = settings.clone() {
                    money = money.settings(money::overrides::TenantDataSettings::new());
                    money = money.settings(settings);
                }
                providers.add(money);
            })
            .create();
        app.scope(async || {
            let tenancy = Tenancy::current_instance().await.unwrap();
            let admin = tenancy.admin();
            admin.drop_database(&central).await.unwrap();
            admin.create_database(&central).await.unwrap();
            let mut migrations = tenancy::migrations::central();
            // With one shared database, `tenant_migrations` (when given) are the central money tables.
            match (per_tenant, tenant_migrations) {
                (false, Some(make)) => {
                    migrations.add(make());
                }
                _ => {
                    migrations.add(money::migrations::central());
                }
            }
            migrations.add(money::migrations::settings_table());
            tenancy::testing::fresh_central(&tenancy, &migrations)
                .await
                .unwrap();
            test(tenancy.clone()).await;
            tenancy.registry().flush_idle();
            for tenant in tenancy.store().all(None).await.unwrap_or_default() {
                let _ = tenancy::testing::teardown(&tenancy, &tenant).await;
            }
            laravel::db::manager().disconnect(&tenancy.central_connection());
            admin.drop_database(&central).await.unwrap();
        })
        .await;
    }

    /// Provision a tenant.
    pub async fn provision(tenancy: &Tenancy, tenant: Tenant) -> Tenant {
        tenancy::provision::Provisioner::new(tenancy.clone())
            .provision(tenant)
            .await
            .unwrap()
    }
}
