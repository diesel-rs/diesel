use crate::Backend;
use cargo_metadata::Metadata;
use std::process::Command;
use std::process::Stdio;

mod sanitizer;

#[derive(clap::Args, Debug)]
pub(crate) struct TestArgs {
    /// Run tests for a specific backend
    #[clap(default_value_t = Backend::All)]
    backend: Backend,
    /// skip the unit/integration tests
    #[clap(long = "no-integration-tests")]
    no_integration_tests: bool,
    /// skip the doc tests
    #[clap(long = "no-doc-tests")]
    no_doc_tests: bool,
    // skip the checks for the example schema setup
    #[clap(long = "no-example-schema-check")]
    no_example_schema_check: bool,
    /// do not abort running if we encounter an error
    /// while running tests for all backends
    #[clap(long = "keep-going")]
    keep_going: bool,
    // run wasm tests, currently only supports sqlite
    #[clap(long = "wasm")]
    wasm: bool,
    /// run the miri-compatible subset of the test suite under miri, linking
    /// the sqlite backend against the system libsqlite3 via miri's
    /// `-Zmiri-native-lib` flag. This runs the unit tests, doc tests and
    /// integration tests of the compatible subset. Currently only supports
    /// sqlite.
    #[clap(long = "miri")]
    miri: bool,
    /// run the tests of `diesel` and `diesel_tests` with a sanitizer, as CI
    /// does. This builds the bundled database client library with the
    /// sanitizer and rebuilds the standard library with `-Zbuild-std`, which
    /// needs the `rust-src` component. The `diesel_cli` tests run first
    /// against the bundled client library, without the sanitizer. Supports
    /// sqlite, postgres and mysql, and only runs on linux.
    #[clap(long = "sanitizer")]
    sanitizer: Option<sanitizer::Sanitizer>,
    /// additional flags passed to the cargo nextest/test invocations while
    /// running the unit/integration tests and the doc tests.
    ///
    /// This is useful for passing additional features or custom test
    /// filters/arguments
    ///
    /// See <https://nexte.st/docs/running/> for details
    flags: Vec<String>,
}

impl TestArgs {
    pub(crate) fn run(mut self) {
        if let Some(sanitizer) = self.sanitizer
            && (self.miri || self.wasm)
        {
            eprintln!("The {sanitizer} sanitizer cannot be combined with `--miri` or `--wasm`");
            std::process::exit(1);
        }
        if let Some(sanitizer) = self.sanitizer
            && std::env::consts::OS != "linux"
        {
            eprintln!(
                "Running the tests with the {sanitizer} sanitizer is unsupported on {}, \
                 it is only supported on linux",
                std::env::consts::OS
            );
            std::process::exit(1);
        }
        let metadata = crate::utils::workspace_metadata();
        let success = if matches!(self.backend, Backend::All) {
            let mut success = true;
            for backend in Backend::ALL {
                self.backend = *backend;
                let result = self.run_tests(&metadata);
                success = success && result;
                if !result && !self.keep_going {
                    break;
                }
            }
            success
        } else {
            self.run_tests(&metadata)
        };
        if !success {
            std::process::exit(1);
        }
    }

    /// Runs the miri-compatible subset of the sqlite test suite.
    ///
    /// Miri does not interpret the native libsqlite3, so we load it via
    /// `-Zmiri-native-lib`. Tests that require native -> rust callbacks
    /// (hooks, custom sql functions, …), that read memory allocated by the
    /// native library, or that otherwise use unsupported operations are
    /// compiled out via `#[cfg(not(miri))]` and are therefore not part of
    /// the run.
    ///
    /// This respects `--no-doc-tests` / `--no-integration-tests` like the
    /// non-miri run: the lib tests of the `diesel` crate and the integration
    /// tests of `diesel_tests` are both classified as integration tests and
    /// are run via nextest, which starts a separate miri context for every
    /// test and therefore can run them in parallel (see
    /// <https://nexte.st/docs/integrations/miri/>), while the doc tests of
    /// the `diesel` crate are run via `cargo miri test --doc` as nextest does
    /// not support doc tests.
    fn run_miri_tests(&self, metadata: &Metadata) -> bool {
        let native_lib = match std::env::var("MIRI_NATIVE_LIB") {
            Ok(path) => path,
            Err(_) => match Command::new("pkg-config")
                .args(["--variable=libdir", "sqlite3"])
                .output()
            {
                Ok(output) if output.status.success() => {
                    let libdir = String::from_utf8_lossy(&output.stdout).trim().to_string();
                    format!("{libdir}/libsqlite3.so")
                }
                _ => {
                    eprintln!(
                        "Failed to locate libsqlite3. Install pkg-config + libsqlite3-dev \
                         or set `MIRI_NATIVE_LIB` to the path of the sqlite library"
                    );
                    return false;
                }
            },
        };
        if !std::path::Path::new(&native_lib).exists() {
            eprintln!(
                "The sqlite library `{native_lib}` does not exist. \
                 Set `MIRI_NATIVE_LIB` to the path of the sqlite library"
            );
            return false;
        }

        // All of these test suites use in-memory sqlite databases,
        // so no migration setup is required here.
        // Additional flags are passed to the test commands as is, so they
        // can be used to enable additional features or to filter the tests
        // to run.
        let mut success = true;

        if !self.no_integration_tests {
            // The unit tests of the `diesel` crate and the integration tests
            // of `diesel_tests` are both classified as integration tests, so
            // they share the same code path here as in the non-miri test run.
            let mut command = Command::new("cargo");
            command
                .args(["+nightly", "miri", "nextest", "run"])
                .args(["-p", "diesel", "-p", "diesel_tests"])
                .args(["--no-default-features", "-F", "sqlite"])
                .current_dir(&metadata.workspace_root)
                .env("MIRIFLAGS", format!("-Zmiri-native-lib={native_lib}"))
                .args(&self.flags);
            println!("Running miri integration tests via `{command:?}`: ");
            let status = command
                .stdout(Stdio::inherit())
                .stderr(Stdio::inherit())
                .status()
                .unwrap();
            if !status.success() {
                eprintln!("Failed to run miri integration tests");
                success = false;
            }
        } else {
            println!("Integration tests skipped because `--no-integration-tests` was passed");
        }

        if !self.no_doc_tests {
            // nextest does not support doc tests, so those are still run via
            // `cargo miri test --doc`. Features that are only required to run
            // the same set of doc tests as the non-miri test run are expected
            // to be passed by the caller via `flags`.
            let mut command = Command::new("cargo");
            command
                .args(["+nightly", "miri", "test", "--doc"])
                .args(["--no-default-features", "-p", "diesel"])
                .args(["-F", "sqlite"])
                .current_dir(&metadata.workspace_root)
                .env("MIRIFLAGS", format!("-Zmiri-native-lib={native_lib}"))
                .args(&self.flags);
            println!("Running miri doc tests via `{command:?}`: ");
            let status = command
                .stdout(Stdio::inherit())
                .stderr(Stdio::inherit())
                .status()
                .unwrap();
            if !status.success() {
                eprintln!("Failed to run miri doc tests");
                success = false;
            }
        } else {
            println!("Doc tests skipped because `--no-doc-tests` was passed");
        }

        success
    }

    fn run_tests(&self, metadata: &Metadata) -> bool {
        let backend_name = self.backend.to_string();
        println!("Running tests for {backend_name}");
        if self.miri && !matches!(self.backend, Backend::Sqlite) {
            eprintln!(
                "Only the sqlite backend supports miri for now, skipping the current backend ({backend_name})"
            );
            return true;
        }
        if self.miri {
            return self.run_miri_tests(metadata);
        }
        let exclude = crate::utils::get_exclude_for_backend(&backend_name, metadata, self.wasm);
        if std::env::var("DATABASE_URL").is_err() {
            match self.backend {
                Backend::Postgres => {
                    if std::env::var("PG_DATABASE_URL").is_err() {
                        println!(
                            "Remember to set `PG_DATABASE_URL` for running the postgres tests"
                        );
                    }
                }
                Backend::Sqlite => {
                    if std::env::var("SQLITE_DATABASE_URL").is_err() {
                        println!(
                            "Remember to set `SQLITE_DATABASE_URL` for running the sqlite tests"
                        );
                    }
                }
                Backend::Mysql => {
                    if std::env::var("MYSQL_DATABASE_URL").is_err()
                        || std::env::var("MYSQL_UNIT_TEST_DATABASE_URL").is_err()
                    {
                        println!(
                            "Remember to set `MYSQL_DATABASE_URL` and `MYSQL_UNIT_TEST_DATABASE_URL` for running the mysql tests"
                        );
                    }
                }
                Backend::Mariadb => {
                    if std::env::var("MARIADB_DATABASE_URL").is_err()
                        || std::env::var("MARIADB_UNIT_TEST_DATABASE_URL").is_err()
                    {
                        println!(
                            "Remember to set `MARIADB_DATABASE_URL` and `MARIADB_UNIT_TEST_DATABASE_URL` for running the mariadb tests"
                        );
                    }
                }
                Backend::All => unreachable!(),
            }
        }
        if let Some(sanitizer) = self.sanitizer {
            return self.run_sanitizer_tests(sanitizer, metadata);
        }
        let backend = &self.backend;
        if matches!(backend, Backend::Postgres | Backend::Mysql | Backend::Mariadb | Backend::All if self.wasm)
        {
            eprintln!(
                "Only the sqlite backend supports wasm for now, the current backend is {backend}"
            );
            return true;
        }
        let url = match backend {
            Backend::Postgres => std::env::var("PG_DATABASE_URL"),
            Backend::Sqlite => std::env::var("SQLITE_DATABASE_URL"),
            Backend::Mysql => std::env::var("MYSQL_DATABASE_URL"),
            Backend::Mariadb => std::env::var("MARIADB_DATABASE_URL"),
            Backend::All => unreachable!(),
        };
        let url = url
            .or_else(|_| std::env::var("DATABASE_URL"))
            .expect("DATABASE_URL is set for tests");

        if !self.wasm {
            // run the migrations
            let mut command = Command::new("cargo");
            command
                .current_dir(&metadata.workspace_root)
                .args(["run", "-p", "diesel_cli", "--no-default-features", "-F"])
                .arg(backend.to_string())
                .args(["--", "migration", "run", "--migration-dir"])
                .arg(
                    metadata
                        .workspace_root
                        .join("migrations")
                        .join(backend.to_string()),
                )
                .arg("--database-url")
                .arg(&url);
            println!("Run database migration via `{command:?}`");
            let status = command
                .stdout(Stdio::inherit())
                .stderr(Stdio::inherit())
                .status()
                .unwrap();
            if !status.success() {
                eprintln!("Failed to run migrations");
                return false;
            }
        }

        if !self.no_integration_tests {
            // run the normal tests via nextest
            let mut command = Command::new("cargo");
            // wasm tests are slow with cargo nextest
            // as this spawns a new node.js runtime for each test
            // which then needs to translate the wasm to bytecode which takes a bit time.
            // ordinary cargo test only spawns one node.js instance and therefore needs
            // to translate the wasm only once
            if self.wasm {
                command.args(["test", "--tests", "--benches", "--examples"]);
            } else {
                command.args(["nextest", "run"]);
            }
            command
                .args(["--workspace", "--no-default-features"])
                .current_dir(&metadata.workspace_root)
                .args(exclude)
                .arg("-F")
                .arg(format!("diesel/{backend}"))
                .args(["-F", "diesel/extras"])
                .arg("-F")
                .arg(format!("diesel_derives/{backend}"))
                .arg("-F")
                .arg(format!("migrations_macros/{backend}"))
                .arg("-F")
                .arg(format!("diesel_migrations/{backend}"))
                .arg("-F")
                .arg(format!("diesel_tests/{backend}"))
                .arg("-F")
                .arg(format!("diesel-dynamic-schema/{backend}"))
                .arg("-F")
                .arg(format!("diesel_migrations/{backend}"));
            if !self.wasm {
                command
                    .arg("-F")
                    .arg(format!("diesel-async/{backend}"))
                    .args(&self.flags);
            }

            if matches!(self.backend, Backend::Mysql | Backend::Mariadb) {
                // cannot run mysql tests in parallel
                command.args(["--profile", "mysql"]);
            }
            if self.wasm {
                command
                    .env("WASM_BINDGEN_TEST_TIMEOUT", "120")
                    .env(
                        "CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUNNER",
                        "wasm-bindgen-test-runner",
                    )
                    .env("RUSTFLAGS", "--cfg getrandom_backend=\"wasm_js\"")
                    .arg("--target")
                    .arg("wasm32-unknown-unknown");
            } else {
                command.arg("-F").arg(format!("diesel_cli/{backend}"));
            }
            println!("Running tests via `{command:?}`: ");

            let out = command
                .stderr(Stdio::inherit())
                .stdout(Stdio::inherit())
                .status()
                .unwrap();
            if !out.success() {
                eprintln!("Failed to run integration tests");
                return false;
            }
        } else {
            println!("Integration tests skipped because `--no-integration-tests` was passed");
        }
        if !self.no_doc_tests {
            let mut command = Command::new("cargo");

            command
                .current_dir(&metadata.workspace_root)
                .args([
                    "test",
                    "--doc",
                    "--no-default-features",
                    "-p",
                    "diesel",
                    "-p",
                    "diesel_derives",
                    "-p",
                    "diesel_migrations",
                    "-p",
                    "diesel-dynamic-schema",
                    "-p",
                    "dsl_auto_type",
                    "-p",
                    "diesel_table_macro_syntax",
                    "-p",
                    "sqlstate",
                    "-p",
                    "migrations_macros",
                    "-F",
                    "diesel/extras",
                ])
                .arg("-F")
                .arg(format!("diesel/{backend}"))
                .arg("-F")
                .arg(format!("diesel_derives/{backend}"))
                .arg("-F")
                .arg(format!("diesel-dynamic-schema/{backend}"))
                .arg("-F")
                .arg(format!("diesel_migrations/{backend}"))
                .arg("-F")
                .arg(format!("migrations_macros/{backend}"));
            if !self.wasm {
                command
                    .args(["-p", "diesel-async", "-F"])
                    .arg(format!("diesel-async/{backend}"));
            };
            if matches!(backend, Backend::Mysql | Backend::Mariadb) {
                // cannot run mysql tests in parallel
                command.args(["-j", "1"]);
            }
            if self.wasm {
                command
                    .env("WASM_BINDGEN_TEST_TIMEOUT", "120")
                    .env(
                        "CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUNNER",
                        "wasm-bindgen-test-runner",
                    )
                    .env("RUSTFLAGS", "--cfg getrandom_backend=\"wasm_js\"")
                    .arg("--target")
                    .arg("wasm32-unknown-unknown");
            }
            println!("Running tests via `{command:?}`: ");
            let status = command
                .stdout(Stdio::inherit())
                .stderr(Stdio::inherit())
                .status()
                .unwrap();
            if !status.success() {
                eprintln!("Failed to run doc tests");
                return false;
            }
        } else {
            println!("Doc tests are skipped because `--no-doc-tests` was passed");
        }

        if !self.no_example_schema_check {
            let examples = metadata
                .workspace_root
                .join("examples")
                .join(backend.to_string());
            let temp_dir = if matches!(backend, Backend::Sqlite) {
                Some(tempfile::tempdir().unwrap())
            } else {
                None
            };
            let mut fail = false;
            for p in metadata
                .workspace_packages()
                .into_iter()
                .filter(|p| p.manifest_path.starts_with(&examples))
            {
                let example_root = p.manifest_path.parent().unwrap();
                if example_root.join("migrations").exists() {
                    let db_url = if matches!(backend, Backend::Sqlite) {
                        temp_dir
                            .as_ref()
                            .unwrap()
                            .path()
                            .join(&*p.name)
                            .display()
                            .to_string()
                    } else {
                        // it's a url with the structure postgres://[user:password@host:port/database?options
                        // we parse it manually as we don't want to pull in the url crate with all
                        // its features
                        let (start, end) = url.rsplit_once('/').unwrap();
                        let query = end.split_once('?').map(|(_, q)| q);

                        let mut url = format!("{start}/{}", p.name);
                        if let Some(query) = query {
                            url.push('?');
                            url.push_str(query);
                        }
                        url
                    };

                    let mut command = Command::new("cargo");
                    command
                        .current_dir(example_root)
                        .args(["run", "-p", "diesel_cli", "--no-default-features", "-F"])
                        .arg(backend.to_string())
                        .args(["--", "database", "reset", "--locked-schema"])
                        .env("DATABASE_URL", db_url);
                    println!(
                        "Check schema for example `{}` ({example_root}) with command `{command:?}`",
                        p.name,
                    );
                    let status = command.status().unwrap();
                    if !status.success() {
                        fail = true;
                        eprintln!("Failed to check example schema for `{}`", p.name);
                        if !self.keep_going {
                            return false;
                        }
                    }
                }
            }
            if fail {
                return false;
            }
        } else {
            println!(
                "Example schema check is skipped because `--no-example-schema-check` was passed"
            );
        }

        true
    }
}
