//! Probing the build environment: what compiler, what codegen flags, what lock.
//!
//! Shared by `preflight` (assert it is right) and `fingerprint` (record what it
//! was). Both exist because "which variable differed?" is the first question
//! asked when the cross-platform replay gate goes red, and answering it by
//! bisection costs a day.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};

/// Environment variables that override `.cargo/config.toml` rustflags entirely.
///
/// Both *replace* rather than append, and `CARGO_ENCODED_RUSTFLAGS` takes
/// precedence over `RUSTFLAGS`. Either one set in a shell profile silently
/// unpins `-Ctarget-cpu`, which is the failure that presents as a determinism
/// bug and costs days to trace back to a dotfile.
pub const RUSTFLAGS_OVERRIDES: [&str; 2] = ["CARGO_ENCODED_RUSTFLAGS", "RUSTFLAGS"];

/// CI environment variables recorded in the fingerprint, so a runner image
/// change shows up as a diff rather than having to be inferred.
const RUNNER_VARS: [&str; 6] = [
    "RUNNER_OS",
    "RUNNER_ARCH",
    "ImageOS",
    "ImageVersion",
    "GITHUB_WORKFLOW",
    "GITHUB_SHA",
];

pub fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("xtask lives one directory below the repo root")
        .to_path_buf()
}

#[derive(Debug)]
pub struct BuildEnv {
    /// Parsed `rustc -vV`, e.g. `release` -> `1.95.0`.
    pub rustc: BTreeMap<String, String>,
    pub host_triple: String,
    /// `channel` from `rust-toolchain.toml`.
    pub pinned_channel: String,
    /// Rustflags configured for `host_triple` in `.cargo/config.toml`.
    pub configured_rustflags: Vec<String>,
    /// The `-Ctarget-cpu=` value extracted from those flags.
    pub configured_target_cpu: Option<String>,
    /// Rustflags under `[build]`, if any. Should be `None`; see `preflight`.
    pub build_level_rustflags: Option<Vec<String>>,
    /// Whichever override variables are set. Should be empty.
    pub rustflags_env: BTreeMap<String, String>,
    /// Target features rustc actually enables under `configured_rustflags`.
    /// This is the resolved answer, not the requested one.
    pub target_features: Vec<String>,
    pub cargo_lock_blake3: String,
    pub runner: BTreeMap<String, String>,
}

impl BuildEnv {
    pub fn probe(root: &Path) -> Result<Self> {
        let rustc = rustc_version_info()?;
        let host_triple = rustc
            .get("host")
            .context("`rustc -vV` did not report a host triple")?
            .clone();

        let pinned_channel = pinned_channel(root)?;
        let (configured_rustflags, build_level_rustflags) =
            cargo_config_rustflags(root, &host_triple)?;
        let configured_target_cpu = extract_target_cpu(&configured_rustflags);
        let target_features = target_features(&configured_rustflags)?;

        let rustflags_env = RUSTFLAGS_OVERRIDES
            .iter()
            .filter_map(|k| std::env::var(k).ok().map(|v| ((*k).to_owned(), v)))
            .collect();

        let lock = root.join("Cargo.lock");
        let lock_bytes =
            std::fs::read(&lock).with_context(|| format!("reading {}", lock.display()))?;
        let cargo_lock_blake3 = blake3::hash(&lock_bytes).to_hex().to_string();

        let runner = RUNNER_VARS
            .iter()
            .filter_map(|k| std::env::var(k).ok().map(|v| ((*k).to_owned(), v)))
            .collect();

        Ok(Self {
            rustc,
            host_triple,
            pinned_channel,
            configured_rustflags,
            configured_target_cpu,
            build_level_rustflags,
            rustflags_env,
            target_features,
            cargo_lock_blake3,
            runner,
        })
    }

    pub fn to_json(&self, profile: Option<&str>) -> serde_json::Value {
        serde_json::json!({
            "schema": 1,
            "rustc": self.rustc,
            "host_triple": self.host_triple,
            "pinned_channel": self.pinned_channel,
            "profile": profile,
            "configured_rustflags": self.configured_rustflags,
            "configured_target_cpu": self.configured_target_cpu,
            "resolved_target_features": self.target_features,
            "rustflags_env_overrides": self.rustflags_env,
            "cargo_lock_blake3": self.cargo_lock_blake3,
            "os": std::env::consts::OS,
            "arch": std::env::consts::ARCH,
            "runner": self.runner,
        })
    }
}

fn rustc_version_info() -> Result<BTreeMap<String, String>> {
    let out = Command::new("rustc")
        .arg("-vV")
        .output()
        .context("running `rustc -vV`")?;
    if !out.status.success() {
        bail!("`rustc -vV` failed with {}", out.status);
    }
    let text = String::from_utf8(out.stdout).context("`rustc -vV` emitted non-UTF-8")?;
    Ok(text
        .lines()
        .filter_map(|line| line.split_once(": "))
        .map(|(k, v)| (k.trim().to_owned(), v.trim().to_owned()))
        .collect())
}

fn pinned_channel(root: &Path) -> Result<String> {
    let path = root.join("rust-toolchain.toml");
    let text =
        std::fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
    let doc: toml::Table = text
        .parse()
        .with_context(|| format!("parsing {}", path.display()))?;
    doc.get("toolchain")
        .and_then(|t| t.get("channel"))
        .and_then(|c| c.as_str())
        .map(str::to_owned)
        .context("rust-toolchain.toml has no [toolchain] channel")
}

/// Returns the rustflags configured for `triple`, and any configured under
/// `[build]`.
fn cargo_config_rustflags(root: &Path, triple: &str) -> Result<(Vec<String>, Option<Vec<String>>)> {
    let path = root.join(".cargo").join("config.toml");
    let text =
        std::fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
    let doc: toml::Table = text
        .parse()
        .with_context(|| format!("parsing {}", path.display()))?;

    fn as_flags(v: &toml::Value) -> Vec<String> {
        v.as_array()
            .map(|a| {
                a.iter()
                    .filter_map(toml::Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default()
    }

    let target = doc
        .get("target")
        .and_then(|t| t.get(triple))
        .and_then(|t| t.get("rustflags"))
        .map(as_flags)
        .unwrap_or_default();

    let build = doc
        .get("build")
        .and_then(|b| b.get("rustflags"))
        .map(as_flags);

    Ok((target, build))
}

fn extract_target_cpu(flags: &[String]) -> Option<String> {
    // Accepts `-Ctarget-cpu=x`, `-C target-cpu=x` and `--codegen target-cpu=x`.
    flags
        .join(" ")
        .split_once("target-cpu=")
        .map(|(_, rest)| {
            rest.split_whitespace()
                .next()
                .unwrap_or_default()
                .to_owned()
        })
        .filter(|s| !s.is_empty())
}

/// What rustc *actually* enables under these flags, as opposed to what the
/// `-Ctarget-cpu` string asks for. This is the field worth diffing first when
/// two platforms disagree.
fn target_features(flags: &[String]) -> Result<Vec<String>> {
    let out = Command::new("rustc")
        .args(flags)
        .args(["--print", "cfg"])
        .output()
        .context("running `rustc --print cfg`")?;
    if !out.status.success() {
        bail!(
            "`rustc --print cfg` failed with {}: {}",
            out.status,
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    let text = String::from_utf8(out.stdout).context("`rustc --print cfg` emitted non-UTF-8")?;
    let mut features: Vec<String> = text
        .lines()
        .filter_map(|line| line.strip_prefix("target_feature=\""))
        .filter_map(|rest| rest.strip_suffix('"'))
        .map(str::to_owned)
        .collect();
    features.sort();
    Ok(features)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flags(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn extracts_target_cpu_in_every_spelling() {
        // preflight fails the build when it finds no target-cpu, so a parse miss
        // here would read as "this host is unpinned" and block a correct setup.
        assert_eq!(
            extract_target_cpu(&flags(&["-Ctarget-cpu=x86-64-v2"])).as_deref(),
            Some("x86-64-v2")
        );
        assert_eq!(
            extract_target_cpu(&flags(&["-C", "target-cpu=apple-m1"])).as_deref(),
            Some("apple-m1")
        );
        assert_eq!(
            extract_target_cpu(&flags(&["--codegen", "target-cpu=native", "-Cdebuginfo=1"]))
                .as_deref(),
            Some("native")
        );
    }

    #[test]
    fn reports_no_target_cpu_when_absent_or_empty() {
        assert_eq!(extract_target_cpu(&[]), None);
        assert_eq!(extract_target_cpu(&flags(&["-Cdebuginfo=1"])), None);
        assert_eq!(extract_target_cpu(&flags(&["-Ctarget-cpu="])), None);
    }

    #[test]
    fn override_variables_are_listed_in_precedence_order() {
        // CARGO_ENCODED_RUSTFLAGS wins over RUSTFLAGS. preflight reports in this
        // order so the one that is actually in effect is named first.
        assert_eq!(
            RUSTFLAGS_OVERRIDES,
            ["CARGO_ENCODED_RUSTFLAGS", "RUSTFLAGS"]
        );
    }
}
