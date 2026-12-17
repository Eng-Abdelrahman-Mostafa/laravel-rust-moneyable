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
