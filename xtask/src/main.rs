//! Repository tooling for ModelPrepper. Run `cargo xtask --help`.
//!
//! None of this ships in the product. It replaces the former Python and Node
//! scripts so the repository needs only Rust plus the thin installers.

mod archive;
mod captures;
mod cold_storage;
mod container;
mod coverage;
mod desktop;
mod elf;
mod errors;
mod installers;
mod links;
mod notices;
mod package;
mod release;
mod run;
mod units;
mod webseed;

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Parser, Subcommand};

pub type Result<T> = std::result::Result<T, String>;

/// Repository root, fixed at build time so the tool works from any directory.
pub fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("xtask lives one level below the repository root")
}

#[derive(Parser)]
#[command(about = "ModelPrepper repository checks and release tooling")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Check that local Markdown links point at files that exist.
    CheckLinks,
    /// Check that the README CLI captures match the current source.
    CheckCaptures,
    /// Check that every emitted Error code in src/ appears in docs/error-codes.md.
    CheckErrors {
        /// Print all discovered error codes instead of checking docs/error-codes.md.
        #[arg(long)]
        print: bool,
    },
    /// Rebuild the release binary and regenerate the README CLI captures.
    Capture,
    /// Require at least 80% line and branch coverage in a cargo llvm-cov JSON report.
    CheckCoverage {
        #[arg(default_value = "target/coverage.json")]
        report: PathBuf,
        /// Gate these source files (path suffixes) one by one instead of the totals.
        #[arg(long = "file")]
        files: Vec<String>,
    },
    /// Verify the systemd service and timer without installing them.
    CheckUnits {
        #[arg(long)]
        binary: PathBuf,
    },
    /// Verify a Linux ELF64 binary stays within the supported glibc symbol ceiling.
    CheckElf {
        #[arg(long)]
        binary: PathBuf,
        #[arg(long)]
        max_glibc: String,
    },
    /// Exercise the optional container image offline.
    TestContainer {
        #[arg(long)]
        image: String,
    },
    /// Exercise encrypted BagIt export and recovery offline with a local rclone binary.
    TestColdStorage {
        #[arg(long)]
        binary: PathBuf,
        #[arg(long)]
        rclone: PathBuf,
    },
    /// Run the native installer against freshly packaged archives, offline.
    TestInstallers {
        #[arg(long)]
        binary: PathBuf,
    },
    /// Package the native archive and append SHA256SUMS and SHA512SUMS.
    Package {
        #[arg(long)]
        binary: PathBuf,
        #[arg(long)]
        version: String,
        #[arg(long)]
        output_dir: PathBuf,
    },
    /// Package the native desktop app and its license notices separately from the CLI.
    PackageDesktop {
        #[arg(long)]
        binary: PathBuf,
        #[arg(long)]
        version: String,
        #[arg(long)]
        output_dir: PathBuf,
    },
    /// Check every platform's uploaded assets and write combined checksum files.
    AssembleRelease {
        #[arg(long)]
        tag: String,
        #[arg(long)]
        input: PathBuf,
        #[arg(long)]
        output: PathBuf,
    },
    /// Serve the torrent web seed fixture inside the headless sandbox.
    Webseed,
}

fn main() -> ExitCode {
    let result = match Cli::parse().command {
        Command::CheckLinks => links::main(root()),
        Command::CheckCaptures => captures::check(root()),
        Command::CheckErrors { print } => errors::main(root(), print),
        Command::Capture => captures::capture(root()),
        Command::CheckCoverage { report, files } => coverage::main(&report, &files),
        Command::CheckUnits { binary } => units::main(&binary),
        Command::CheckElf { binary, max_glibc } => elf::main(&binary, &max_glibc),
        Command::TestContainer { image } => container::main(&image),
        Command::TestColdStorage { binary, rclone } => cold_storage::drill(&binary, &rclone),
        Command::TestInstallers { binary } => installers::main(&binary),
        Command::Package {
            binary,
            version,
            output_dir,
        } => package::package(&binary, &version, &output_dir)
            .map(|(archive, digest)| println!("{digest}  {}", file_name(&archive))),
        Command::PackageDesktop {
            binary,
            version,
            output_dir,
        } => desktop::package(&binary, &version, &output_dir)
            .map(|(archive, digest)| println!("{digest}  {}", file_name(&archive))),
        Command::AssembleRelease { tag, input, output } => release::assemble(&tag, &input, &output),
        Command::Webseed => webseed::main(),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    }
}

pub fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

pub fn io(context: impl std::fmt::Display) -> impl FnOnce(std::io::Error) -> String {
    move |error| format!("{context}: {error}")
}

/// Fail with the condition's location, like an assertion that returns.
#[macro_export]
macro_rules! ensure {
    ($cond:expr, $($fmt:tt)+) => {
        if !$cond {
            return Err(format!("{}:{}: {}", file!(), line!(), format!($($fmt)+)));
        }
    };
    ($cond:expr) => {
        if !$cond {
            return Err(format!("{}:{}: check failed: {}", file!(), line!(), stringify!($cond)));
        }
    };
}
