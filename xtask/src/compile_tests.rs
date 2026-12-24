use std::process::{Command, Stdio};

#[derive(Debug, clap::Args)]
pub(crate) struct CompileTestArgs {
    /// Update the expected compiler output (`.stderr` files) instead of
    /// failing on a mismatch
    ///
    /// This sets `BLESS=1` for the compile test harness
    #[clap(long = "bless")]
    bless: bool,
    /// additional flags passed to the `cargo test` invocation
    ///
    /// A plain argument is a filter that selects the compile tests whose
    /// path contains it, for example `cargo xtask compile-tests has_query`.
    /// Options for the compile test harness itself go after a second `--`.
    flags: Vec<String>,
}

impl CompileTestArgs {
    pub(crate) fn run(&self) {
        let metadata = crate::utils::workspace_metadata();
        // `diesel_compile_tests` is not part of the workspace,
        // so we need to point cargo to its manifest
        let manifest = metadata
            .workspace_root
            .join("diesel_compile_tests")
            .join("Cargo.toml");

        let mut command = Command::new("cargo");
        command
            .args(["test", "--manifest-path"])
            .arg(manifest.as_str())
            .args(&self.flags)
            .current_dir(&metadata.workspace_root);
        if self.bless {
            command.env("BLESS", "1");
        }
        println!(
            "Run compile tests{} via `{command:?}`",
            if self.bless {
                " (blessing the output)"
            } else {
                ""
            }
        );
        let status = command
            .stdout(Stdio::inherit())
            .stderr(Stdio::inherit())
            .status()
            .unwrap();
        if !status.success() {
            if !self.bless {
                println!(
                    "Compile tests failed. If the new compiler output is expected, \
                     run `cargo xtask compile-tests --bless` to update the `.stderr` files"
                );
            }
            std::process::exit(1);
        }
    }
}
