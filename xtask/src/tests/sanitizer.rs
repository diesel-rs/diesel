use std::fmt::Display;
use std::io::Write;
use std::process::{Command, Stdio};

use cargo_metadata::Metadata;

use super::TestArgs;
use crate::Backend;

/// A sanitizer to run the tests with
#[derive(Debug, Clone, Copy, clap::ValueEnum)]
pub(crate) enum Sanitizer {
    /// AddressSanitizer: out of bounds accesses, use after free and leaks,
    /// also in the bundled database client library
    Address,
}

impl Sanitizer {
    fn rustc_flag(self) -> &'static str {
        match self {
            Sanitizer::Address => "-Zsanitizer=address",
        }
    }
}

impl Display for Sanitizer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Sanitizer::Address => write!(f, "address"),
        }
    }
}

impl TestArgs {
    /// Runs the tests of `diesel` and `diesel_tests` with the given sanitizer,
    /// in the same way as the `bundled` CI job
    ///
    /// Before that, the `diesel_cli` tests run against the bundled client
    /// library without the sanitizer; `--no-integration-tests` skips them.
    /// For mysql, every test run uses `RUST_TEST_THREADS=1`.
    ///
    /// The database client library is built from source (the `*-src`
    /// crates) with the sanitizer enabled, and the standard library is
    /// rebuilt with `-Zbuild-std`, which needs the `rust-src` component.
    /// `RUSTC_BOOTSTRAP=1` allows the unstable flags on a stable toolchain.
    pub(super) fn run_sanitizer_tests(&self, sanitizer: Sanitizer, metadata: &Metadata) -> bool {
        let backend = self.backend;
        // features for `diesel_tests` that build the client library from
        // source with the sanitizer
        let bundled_client = match (sanitizer, backend) {
            (Sanitizer::Address, Backend::Sqlite) => {
                "sqlite libsqlite3-sys libsqlite3-sys/bundled libsqlite3-sys/with-asan"
            }
            (Sanitizer::Address, Backend::Postgres) => {
                "postgres pq-sys pq-sys/bundled pq-src/with-asan"
            }
            (Sanitizer::Address, Backend::Mysql) => {
                "mysql mysqlclient-sys mysqlclient-sys/bundled mysqlclient-src/with-asan"
            }
            (Sanitizer::Address, Backend::Mariadb) => {
                eprintln!(
                    "The mariadb backend has no bundled client library that can be built \
                     with the {sanitizer} sanitizer, skipping it"
                );
                return true;
            }
            (_, Backend::All) => unreachable!(),
        };
        let Some(target) = host_target() else {
            eprintln!("Could not determine the host target from `rustc -vV`");
            return false;
        };

        // keep the suppression file alive until the tests are done
        let mut leak_suppressions = None;
        let configure =
            |command: &mut Command, leak_suppressions: &mut Option<tempfile::NamedTempFile>| {
                command
                    .current_dir(&metadata.workspace_root)
                    .env("RUSTC_BOOTSTRAP", "1")
                    .env(
                        "RUSTFLAGS",
                        append_flag("RUSTFLAGS", sanitizer.rustc_flag()),
                    )
                    .env(
                        "RUSTDOCFLAGS",
                        append_flag("RUSTDOCFLAGS", sanitizer.rustc_flag()),
                    );
                if std::env::var("ASAN_OPTIONS").is_err() {
                    command.env(
                        "ASAN_OPTIONS",
                        "symbolize=1,detect_stack_use_after_return=1",
                    );
                }
                if std::env::var("ASAN_SYMBOLIZER_PATH").is_err()
                    && std::path::Path::new("/usr/bin/llvm-symbolizer").exists()
                {
                    command.env("ASAN_SYMBOLIZER_PATH", "/usr/bin/llvm-symbolizer");
                }
                if matches!(backend, Backend::Mysql) {
                    // libmysqlclient leaks memory in `mysql_server_init` on purpose,
                    // and the mysql tests need to run one after another
                    if leak_suppressions.is_none() {
                        let mut file = tempfile::NamedTempFile::new().unwrap();
                        writeln!(file, "leak:mysql_server_init").unwrap();
                        *leak_suppressions = Some(file);
                    }
                    let file = leak_suppressions.as_ref().unwrap();
                    command
                        .env(
                            "LSAN_OPTIONS",
                            format!("suppressions={}", file.path().display()),
                        )
                        .env("RUST_TEST_THREADS", "1");
                }
            };

        if !self.no_integration_tests {
            // diesel_cli against the bundled client library, without the
            // sanitizer, as the `bundled` CI job does
            let mut command = Command::new("cargo");
            command
                .args(["test", "--manifest-path"])
                .arg(
                    metadata
                        .workspace_root
                        .join("diesel_cli")
                        .join("Cargo.toml"),
                )
                .args(["--no-default-features", "--features"])
                .arg(format!("{backend}-bundled"))
                .args(&self.flags)
                .current_dir(&metadata.workspace_root);
            if matches!(backend, Backend::Mysql) {
                // the mysql tests share one database and need to run one after another
                command.env("RUST_TEST_THREADS", "1");
            }
            if !run(
                command,
                &format!("Running the diesel_cli tests with the bundled {backend} client library"),
            ) {
                return false;
            }

            let mut command = Command::new("cargo");
            command
                .args(["-Z", "build-std", "test", "--manifest-path"])
                .arg(
                    metadata
                        .workspace_root
                        .join("diesel_tests")
                        .join("Cargo.toml"),
                )
                .args(["--no-default-features", "--features", bundled_client])
                .args(["--target", &target])
                .args(&self.flags);
            configure(&mut command, &mut leak_suppressions);
            if !run(
                command,
                &format!(
                    "Running the diesel_tests integration tests with the {sanitizer} sanitizer"
                ),
            ) {
                return false;
            }
        } else {
            println!("Integration tests skipped because `--no-integration-tests` was passed");
        }

        // the unit tests and doc tests of diesel itself
        let mut command = Command::new("cargo");
        command
            .args(["-Z", "build-std", "test", "--manifest-path"])
            .arg(metadata.workspace_root.join("diesel").join("Cargo.toml"))
            .args(["--no-default-features", "--features"])
            .arg(format!("{backend} extras __with_asan_tests"))
            .args(["--target", &target]);
        match (self.no_integration_tests, self.no_doc_tests) {
            (false, false) => {}
            (false, true) => {
                command.args(["--lib", "--tests"]);
            }
            (true, false) => {
                command.arg("--doc");
            }
            (true, true) => {
                println!("Unit tests and doc tests of diesel skipped");
                return true;
            }
        }
        command.args(&self.flags);
        configure(&mut command, &mut leak_suppressions);
        run(
            command,
            &format!("Running the diesel unit and doc tests with the {sanitizer} sanitizer"),
        )
    }
}

fn run(mut command: Command, what: &str) -> bool {
    println!("{what} via `{command:?}`: ");
    let status = command
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .status()
        .unwrap();
    if !status.success() {
        eprintln!("Failed: {what}");
    }
    status.success()
}

/// The target triple of the host, as reported by `rustc -vV`
///
/// `-Zbuild-std` needs an explicit `--target`
fn host_target() -> Option<String> {
    let output = Command::new("rustc").arg("-vV").output().ok()?;
    String::from_utf8(output.stdout)
        .ok()?
        .lines()
        .find_map(|line| line.strip_prefix("host: "))
        .map(str::to_owned)
}

/// The value of the environment variable `var` with `flag` appended
fn append_flag(var: &str, flag: &str) -> String {
    match std::env::var(var) {
        Ok(existing) if !existing.trim().is_empty() => format!("{existing} {flag}"),
        _ => flag.to_owned(),
    }
}
