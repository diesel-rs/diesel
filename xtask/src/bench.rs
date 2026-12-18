use std::fmt::Display;
use std::process::{Command, Stdio};

use crate::Backend;

/// A benchmarked database library
///
/// Each variant enables the features of `diesel_bench` that the benchmarks
/// of that library need
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
enum BenchVariant {
    /// diesel itself (always included)
    Diesel,
    /// diesel-async (postgres, sqlite and mysql)
    DieselAsync,
    /// sqlx
    Sqlx,
    /// sea-orm
    SeaOrm,
    /// rustorm (mysql only)
    Rustorm,
    /// rusqlite (sqlite only)
    Rusqlite,
    /// the synchronous `postgres` crate (postgres only)
    RustPostgres,
    /// tokio-postgres (postgres only)
    TokioPostgres,
    /// the `mysql` crate (mysql only)
    RustMysql,
    /// zero-postgres, sync and async (postgres only)
    ZeroPostgres,
    /// zero-mysql, sync and async (mysql only)
    ZeroMysql,
    /// wtx (postgres and mysql)
    Wtx,
    /// laravel-rust
    LaravelRust,
    /// every variant supported by the backend
    All,
}

impl BenchVariant {
    const ALL: &'static [Self] = &[
        BenchVariant::Diesel,
        BenchVariant::DieselAsync,
        BenchVariant::Sqlx,
        BenchVariant::SeaOrm,
        BenchVariant::Rustorm,
        BenchVariant::Rusqlite,
        BenchVariant::RustPostgres,
        BenchVariant::TokioPostgres,
        BenchVariant::RustMysql,
        BenchVariant::ZeroPostgres,
        BenchVariant::ZeroMysql,
        BenchVariant::Wtx,
        BenchVariant::LaravelRust,
    ];

    /// The `diesel_bench` features needed for this variant with the given
    /// backend, or `None` if the variant does not support that backend
    fn features(self, backend: Backend) -> Option<Vec<String>> {
        use Backend::*;
        let be = backend.to_string();
        let features: Vec<String> = match (self, backend) {
            (BenchVariant::Diesel, _) => vec![],
            // the diesel-async benchmarks have no mariadb connection setup
            (BenchVariant::DieselAsync, Postgres | Sqlite | Mysql) => {
                vec![
                    "diesel-async".into(),
                    format!("diesel-async/{be}"),
                    "tokio".into(),
                ]
            }
            (BenchVariant::Sqlx, Postgres | Sqlite | Mysql) => {
                vec!["sqlx-bench".into(), format!("sqlx/{be}")]
            }
            // the sea-orm benchmarks set up their connection with sqlx
            (BenchVariant::SeaOrm, Postgres | Sqlite | Mysql) => vec![
                "sea-orm".into(),
                format!("sea-orm/sqlx-{be}"),
                "sqlx".into(),
                format!("sqlx/{be}"),
                "tokio".into(),
                "futures".into(),
                "criterion/async_tokio".into(),
            ],
            (BenchVariant::Rustorm, Mysql) => vec![
                "rustorm".into(),
                "rustorm/with-mysql".into(),
                "rustorm_dao".into(),
            ],
            (BenchVariant::Rusqlite, Sqlite) => vec!["rusqlite".into()],
            (BenchVariant::RustPostgres, Postgres) => vec!["rust_postgres".into()],
            (BenchVariant::TokioPostgres, Postgres) => vec!["tokio_postgres".into()],
            (BenchVariant::RustMysql, Mysql) => vec!["rust_mysql".into()],
            (BenchVariant::ZeroPostgres, Postgres) => vec!["zero-postgres".into()],
            (BenchVariant::ZeroMysql, Mysql) => vec!["zero-mysql".into()],
            (BenchVariant::Wtx, Postgres | Mysql) => {
                vec!["wtx".into(), format!("wtx/{be}"), "tokio".into()]
            }
            (BenchVariant::LaravelRust, Postgres | Sqlite | Mysql) => {
                vec!["laravel-rust".into(), format!("laravel-rust/database-{be}")]
            }
            // laravel-rust supports mariadb through its mysql driver
            (BenchVariant::LaravelRust, Mariadb) => {
                vec!["laravel-rust".into(), "laravel-rust/database-mysql".into()]
            }
            _ => return None,
        };
        Some(features)
    }
}

impl Display for BenchVariant {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let name = match self {
            BenchVariant::Diesel => "diesel",
            BenchVariant::DieselAsync => "diesel-async",
            BenchVariant::Sqlx => "sqlx",
            BenchVariant::SeaOrm => "sea-orm",
            BenchVariant::Rustorm => "rustorm",
            BenchVariant::Rusqlite => "rusqlite",
            BenchVariant::RustPostgres => "rust-postgres",
            BenchVariant::TokioPostgres => "tokio-postgres",
            BenchVariant::RustMysql => "rust-mysql",
            BenchVariant::ZeroPostgres => "zero-postgres",
            BenchVariant::ZeroMysql => "zero-mysql",
            BenchVariant::Wtx => "wtx",
            BenchVariant::LaravelRust => "laravel-rust",
            BenchVariant::All => "all",
        };
        f.write_str(name)
    }
}

#[derive(Debug, clap::Args)]
pub(crate) struct BenchArgs {
    /// Run the benchmarks for a specific backend
    #[clap(default_value_t = Backend::All)]
    backend: Backend,
    /// The libraries to benchmark, as a comma separated list or by
    /// repeating the option
    ///
    /// diesel itself is always benchmarked. Variants that do not support
    /// the selected backend are skipped
    #[clap(long = "variant", value_delimiter = ',', default_value = "diesel")]
    variants: Vec<BenchVariant>,
    /// Run every benchmark only once as a test, like CI does,
    /// instead of measuring it
    #[clap(long = "test")]
    test: bool,
    /// Use a shorter measurement time (enables the `fast_run` feature)
    #[clap(long = "fast-run")]
    fast_run: bool,
    /// Count instructions instead of measuring the time (enables the
    /// `instruction_count` feature, requires access to perf events)
    #[clap(long = "instruction-count")]
    instruction_count: bool,
    /// do not abort running if we encounter an error
    /// while running the benchmarks for all backends
    #[clap(long = "keep-going")]
    keep_going: bool,
    /// additional flags passed to the `cargo bench` invocation
    ///
    /// Arguments after a second `--` are passed to criterion, for example
    /// `cargo xtask bench postgres -- -- --save-baseline main` or a
    /// benchmark filter like `-- -- bench_trivial_query`
    flags: Vec<String>,
}

impl BenchArgs {
    pub(crate) fn run(&self) {
        let backends = if matches!(self.backend, Backend::All) {
            Backend::ALL
        } else {
            std::slice::from_ref(&self.backend)
        };
        let mut success = true;
        for backend in backends {
            let result = self.run_for_backend(*backend);
            success = success && result;
            if !result && !self.keep_going {
                break;
            }
        }
        if !success {
            std::process::exit(1);
        }
    }

    fn variants(&self) -> Vec<BenchVariant> {
        if self.variants.contains(&BenchVariant::All) {
            BenchVariant::ALL.to_vec()
        } else {
            self.variants.clone()
        }
    }

    fn run_for_backend(&self, backend: Backend) -> bool {
        let metadata = crate::utils::workspace_metadata();
        let mut features = vec![backend.to_string()];
        let mut variants = Vec::new();
        for variant in self.variants() {
            match variant.features(backend) {
                Some(f) => {
                    variants.push(variant.to_string());
                    features.extend(f);
                }
                // `--variant all` means every variant the backend supports,
                // so only mention explicitly selected ones
                None if !self.variants.contains(&BenchVariant::All) => println!(
                    "The {variant} benchmarks do not support the {backend} backend, skipping them"
                ),
                None => {}
            }
        }
        if self.fast_run {
            features.push("fast_run".into());
        }
        if self.instruction_count {
            features.push("instruction_count".into());
        }
        let mut seen = std::collections::HashSet::new();
        features.retain(|f| seen.insert(f.clone()));

        // the build script of `diesel_bench` runs the migrations, so a
        // database is already needed to compile the benchmarks
        let url_var = match backend {
            Backend::Postgres => Some("PG_DATABASE_URL"),
            Backend::Sqlite => Some("SQLITE_DATABASE_URL"),
            Backend::Mysql => Some("MYSQL_DATABASE_URL"),
            Backend::Mariadb => Some("MARIADB_DATABASE_URL"),
            Backend::All => None,
        };
        // the sqlx query macros connect to `DATABASE_URL` at compile time
        let database_url = url_var.and_then(|v| std::env::var(v).ok()).map(|url| {
            if matches!(backend, Backend::Sqlite) && !url.contains("://") {
                format!("sqlite://{url}")
            } else {
                url
            }
        });
        if let Some(url_var) = url_var
            && database_url.is_none()
            && std::env::var("DATABASE_URL").is_err()
        {
            println!(
                "Remember to set `{url_var}`: the {backend} benchmarks need a database \
                 to be built and run"
            );
        }

        // `diesel_bench` is not part of the workspace,
        // so we need to point cargo to its manifest
        let manifest = metadata
            .workspace_root
            .join("diesel_bench")
            .join("Cargo.toml");
        let mut command = Command::new("cargo");
        if self.test {
            command.arg("test");
        } else {
            command.arg("bench");
        }
        command
            .arg("--manifest-path")
            .arg(manifest.as_str())
            .args(["--no-default-features", "--features"])
            .arg(features.join(" "));
        if self.test {
            command.args(["--bench", "benchmarks"]);
        }
        command
            .args(&self.flags)
            .current_dir(&metadata.workspace_root);
        if let Some(database_url) = database_url
            && std::env::var("DATABASE_URL").is_err()
        {
            command.env("DATABASE_URL", database_url);
        }
        println!(
            "Run the {backend} benchmarks for {} via `{command:?}`",
            variants.join(", ")
        );
        command
            .stdout(Stdio::inherit())
            .stderr(Stdio::inherit())
            .status()
            .unwrap()
            .success()
    }
}
