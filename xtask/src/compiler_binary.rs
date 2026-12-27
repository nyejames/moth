//! Build the timed Moth CLI for benchmarks and prepare profiling symbols for Samply.
//! Cargo's executable record owns the output directory, target triple and filename.

use serde::Deserialize;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[derive(Debug)]
pub struct CompilerBinary {
    pub path: PathBuf,
    pub symbol_dirs: Vec<PathBuf>,
    pub profiling_symbols: Option<ProfilingSymbolDiagnostics>,
}

/// Symbol preparation facts for a profiling binary.
///
/// WHAT: Captures the debug-info policy and macOS dSYM UUID health that
/// Samply symbolication depends on.
/// WHY: Raw-address profiles are not actionable. Keeping these facts beside
/// the built binary makes profile runs report whether symbol inputs were
/// actually prepared rather than assuming dSYM generation helped.
#[derive(Debug)]
pub struct ProfilingSymbolDiagnostics {
    pub debug_info_setting: &'static str,
    pub dsym_path: PathBuf,
    pub dsym_uuid_match: DsymUuidMatch,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DsymUuidMatch {
    #[cfg(any(target_os = "macos", test))]
    Yes,
    #[cfg(any(target_os = "macos", test))]
    No,
    Unknown,
}

impl DsymUuidMatch {
    pub fn as_str(self) -> &'static str {
        match self {
            #[cfg(any(target_os = "macos", test))]
            Self::Yes => "yes",
            #[cfg(any(target_os = "macos", test))]
            Self::No => "no",
            Self::Unknown => "unknown",
        }
    }
}

impl CompilerBinary {
    /// Return the path as a borrowed `Path`.
    pub fn as_path(&self) -> &Path {
        &self.path
    }
}

/// Keep the benchmark subprocess on concise aggregate timers.
pub fn build_release_compiler_with_timers(
    repository_root: &Path,
) -> Result<CompilerBinary, String> {
    let mut cargo = compiler_build(repository_root);
    cargo.args(["--release", "--features", "timers"]);

    Ok(CompilerBinary {
        path: run_compiler_build(&mut cargo)?,
        symbol_dirs: Vec::new(),
        profiling_symbols: None,
    })
}

/// Samply needs frame pointers for unwinding and the profiling build's debug info.
pub fn build_profiling_compiler_with_timers(
    repository_root: &Path,
) -> Result<CompilerBinary, String> {
    let mut cargo = compiler_build(repository_root);
    cargo
        .args(["--profile", "profiling", "--features", "detailed_timers"])
        .env("RUSTFLAGS", "-C force-frame-pointers=yes");

    let path = run_compiler_build(&mut cargo)?;
    let dsym_path = path.with_added_extension("dSYM");
    generate_macos_dsym_if_available(&path, &dsym_path);
    let dsym_uuid_match = verify_macos_dsym_uuid(&path, &dsym_path);

    Ok(CompilerBinary {
        symbol_dirs: candidate_symbol_dirs_for_binary(&path, &dsym_path),
        profiling_symbols: Some(ProfilingSymbolDiagnostics {
            debug_info_setting: "debug = true",
            dsym_path,
            dsym_uuid_match,
        }),
        path,
    })
}

fn compiler_build(repository_root: &Path) -> Command {
    let mut cargo = Command::new("cargo");
    cargo
        .current_dir(repository_root)
        .args(["build", "-p", "moth-cli", "--bin", "moth"])
        // Keep human diagnostics on stderr while consuming artifact records on stdout.
        .arg("--message-format=json-render-diagnostics")
        .stderr(Stdio::inherit());
    cargo
}

fn run_compiler_build(cargo: &mut Command) -> Result<PathBuf, String> {
    let output = cargo
        .output()
        .map_err(|error| format!("Failed to execute cargo build: {error}"))?;
    if !output.status.success() {
        return Err(format!("Compiler build failed: {}", output.status));
    }

    compiler_executable(&output.stdout)
}

#[derive(Deserialize)]
struct CargoMessage<'a> {
    reason: &'a str,
    target: Option<CargoTarget>,
    executable: Option<PathBuf>,
}

#[derive(Deserialize)]
struct CargoTarget {
    name: String,
    kind: Vec<String>,
}

fn compiler_executable(stdout: &[u8]) -> Result<PathBuf, String> {
    let mut executable = None;
    for line in stdout.split(|byte| *byte == b'\n') {
        // Wrappers and procedural macros can interleave their own text or JSON.
        let Ok(CargoMessage {
            reason: "compiler-artifact",
            target: Some(target),
            executable: Some(path),
        }) = serde_json::from_slice(line)
        else {
            continue;
        };
        if target.name != "moth" || target.kind != ["bin"] {
            continue;
        }

        // A configured multi-target build can produce more than one moth binary.
        if let Some(previous) = &executable
            && previous != &path
        {
            return Err("Cargo reported multiple moth executables; select one build target".into());
        }
        executable = Some(path);
    }

    let path = executable.ok_or("Cargo did not report an executable for the moth binary")?;
    if !path.is_file() {
        return Err(format!(
            "moth binary not found at '{}' after build",
            path.display()
        ));
    }
    Ok(path)
}

fn candidate_symbol_dirs_for_binary(moth_path: &Path, dsym_bundle: &Path) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(parent) = moth_path.parent() {
        dirs.push(parent.to_path_buf());
    }
    if dsym_bundle.is_dir() {
        dirs.push(dsym_bundle.to_path_buf());
        let dwarf = dsym_bundle.join("Contents/Resources/DWARF");
        if dwarf.is_dir() {
            dirs.push(dwarf);
        }
    }
    dirs
}

#[cfg(target_os = "macos")]
fn verify_macos_dsym_uuid(moth_path: &Path, dsym_bundle: &Path) -> DsymUuidMatch {
    if !dsym_bundle.exists() {
        return DsymUuidMatch::Unknown;
    }

    let binary_output = match dwarfdump_uuid(moth_path) {
        Some(output) => output,
        None => return DsymUuidMatch::Unknown,
    };
    let dsym_output = match dwarfdump_uuid(dsym_bundle) {
        Some(output) => output,
        None => return DsymUuidMatch::Unknown,
    };

    let binary_uuids = parse_dwarfdump_uuids(&binary_output);
    let dsym_uuids = parse_dwarfdump_uuids(&dsym_output);
    if binary_uuids.is_empty() || dsym_uuids.is_empty() {
        return DsymUuidMatch::Unknown;
    }

    if binary_uuids
        .iter()
        .any(|binary_uuid| dsym_uuids.iter().any(|dsym_uuid| dsym_uuid == binary_uuid))
    {
        DsymUuidMatch::Yes
    } else {
        DsymUuidMatch::No
    }
}

#[cfg(not(target_os = "macos"))]
fn verify_macos_dsym_uuid(_moth_path: &Path, _dsym_bundle: &Path) -> DsymUuidMatch {
    DsymUuidMatch::Unknown
}

#[cfg(target_os = "macos")]
fn dwarfdump_uuid(path: &Path) -> Option<String> {
    let output = Command::new("dwarfdump").arg("--uuid").arg(path).output();

    let Ok(output) = output else {
        eprintln!(
            "Warning: dwarfdump was not available; dSYM UUID match is unknown for '{}'.",
            path.display()
        );
        return None;
    };

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        eprintln!(
            "Warning: dwarfdump --uuid failed for '{}': {}",
            path.display(),
            stderr.trim()
        );
        return None;
    }

    Some(String::from_utf8_lossy(&output.stdout).to_string())
}

#[cfg(any(target_os = "macos", test))]
fn parse_dwarfdump_uuids(output: &str) -> Vec<String> {
    output
        .lines()
        .filter_map(|line| {
            let mut parts = line.split_whitespace();
            match (parts.next(), parts.next()) {
                (Some("UUID:"), Some(uuid)) => Some(uuid.to_ascii_uppercase()),
                _ => None,
            }
        })
        .collect()
}

#[cfg(target_os = "macos")]
fn generate_macos_dsym_if_available(moth_path: &Path, dsym_bundle: &Path) {
    let output = Command::new("dsymutil")
        .arg(moth_path)
        .arg("-o")
        .arg(dsym_bundle)
        .output();

    let Ok(output) = output else {
        eprintln!(
            "Warning: dsymutil was not available; Samply symbolication will use binary symbols only."
        );
        return;
    };

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        eprintln!(
            "Warning: dsymutil failed while preparing '{}': {}",
            moth_path.display(),
            stderr.trim()
        );
    }
}

#[cfg(not(target_os = "macos"))]
fn generate_macos_dsym_if_available(_moth_path: &Path, _dsym_bundle: &Path) {}

#[cfg(test)]
mod tests;
