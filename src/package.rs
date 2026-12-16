//! Likha Package & Module Ecosystem (`src/package.rs`).
//!
//! Provides SemVer parsing/matching, transitive dependency resolution, conflict and
//! cycle detection, deterministic `likha.lock` lockfiles, SHA-256 package integrity
//! verification (via `crate::crypto::sha256_hex`), a local package cache, a local
//! filesystem registry (`likha publish`), and installed-package import lookup.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::env;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use crate::crypto;
use crate::lexer::Lexer;
use crate::parser::Parser;
use crate::project::{DependencySpec, ProjectManifest, MANIFEST_FILE};

pub const LOCKFILE_NAME: &str = "likha.lock";
pub const PACKAGES_DIR_REL: &str = ".likha/packages";

// --- Semantic Versioning (SemVer) ---

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SemVer {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
}

impl SemVer {
    pub fn parse(raw: &str) -> Result<Self, String> {
        let s = raw.trim().strip_prefix('v').unwrap_or(raw.trim());
        let core = s.split(['-', '+']).next().unwrap_or(s);
        let parts: Vec<&str> = core.split('.').collect();
        if parts.len() != 3 {
            return Err(format!(
                "Invalid SemVer '{}': expected 'MAJOR.MINOR.PATCH'.",
                raw
            ));
        }
        let major = parts[0]
            .parse::<u64>()
            .map_err(|_| format!("Invalid major version in '{}'.", raw))?;
        let minor = parts[1]
            .parse::<u64>()
            .map_err(|_| format!("Invalid minor version in '{}'.", raw))?;
        let patch = parts[2]
            .parse::<u64>()
            .map_err(|_| format!("Invalid patch version in '{}'.", raw))?;
        Ok(Self {
            major,
            minor,
            patch,
        })
    }

    pub fn current_likha() -> Self {
        Self::parse(env!("CARGO_PKG_VERSION")).unwrap_or(Self {
            major: 1,
            minor: 6,
            patch: 0,
        })
    }
}

impl fmt::Display for SemVer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Comparator {
    Any,
    Exact(SemVer),
    Caret(SemVer),
    Tilde(SemVer),
    Gte(SemVer),
    Gt(SemVer),
    Lte(SemVer),
    Lt(SemVer),
}

impl Comparator {
    fn matches(&self, v: SemVer) -> bool {
        match *self {
            Comparator::Any => true,
            Comparator::Exact(req) => v == req,
            Comparator::Gte(req) => v >= req,
            Comparator::Gt(req) => v > req,
            Comparator::Lte(req) => v <= req,
            Comparator::Lt(req) => v < req,
            Comparator::Tilde(req) => v >= req && v.major == req.major && v.minor == req.minor,
            Comparator::Caret(req) => {
                if v < req {
                    return false;
                }
                if req.major > 0 {
                    v.major == req.major
                } else if req.minor > 0 {
                    v.major == 0 && v.minor == req.minor
                } else {
                    v == req
                }
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionReq {
    raw: String,
    comparators: Vec<Comparator>,
}

impl VersionReq {
    pub fn parse(raw: &str) -> Result<Self, String> {
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed == "*" {
            return Ok(Self {
                raw: "*".to_string(),
                comparators: vec![Comparator::Any],
            });
        }
        let mut comparators = Vec::new();
        for clause in trimmed.split(',') {
            let c = clause.trim();
            if c.is_empty() {
                continue;
            }
            if c == "*" {
                comparators.push(Comparator::Any);
            } else if let Some(rest) = c.strip_prefix(">=") {
                comparators.push(Comparator::Gte(SemVer::parse(rest)?));
            } else if let Some(rest) = c.strip_prefix("<=") {
                comparators.push(Comparator::Lte(SemVer::parse(rest)?));
            } else if let Some(rest) = c.strip_prefix('>') {
                comparators.push(Comparator::Gt(SemVer::parse(rest)?));
            } else if let Some(rest) = c.strip_prefix('<') {
                comparators.push(Comparator::Lt(SemVer::parse(rest)?));
            } else if let Some(rest) = c.strip_prefix('^') {
                comparators.push(Comparator::Caret(SemVer::parse(rest)?));
            } else if let Some(rest) = c.strip_prefix('~') {
                comparators.push(Comparator::Tilde(SemVer::parse(rest)?));
            } else if let Some(rest) = c.strip_prefix('=') {
                comparators.push(Comparator::Exact(SemVer::parse(rest)?));
            } else {
                comparators.push(Comparator::Exact(SemVer::parse(c)?));
            }
        }
        if comparators.is_empty() {
            return Err(format!("Empty version requirement '{}'.", raw));
        }
        Ok(Self {
            raw: trimmed.to_string(),
            comparators,
        })
    }

    pub fn matches(&self, version: SemVer) -> bool {
        self.comparators.iter().all(|c| c.matches(version))
    }

    pub fn as_str(&self) -> &str {
        &self.raw
    }
}

pub fn check_likha_compatibility(
    constraint: Option<&str>,
    pkg_name: &str,
    pkg_version: SemVer,
) -> Result<(), String> {
    let Some(req_str) = constraint else {
        return Ok(());
    };
    let req = VersionReq::parse(req_str).map_err(|e| {
        format!(
            "Package '{}@{}' has invalid 'likha' compatibility rule '{}': {}",
            pkg_name, pkg_version, req_str, e
        )
    })?;
    let current = SemVer::current_likha();
    if !req.matches(current) {
        return Err(format!(
            "Package '{}@{}' requires Likha {}, but current Likha version is {}.",
            pkg_name, pkg_version, req_str, current
        ));
    }
    Ok(())
}

// --- Local Cache & Registry Paths ---

pub fn likha_home_dir() -> PathBuf {
    if let Ok(custom) = env::var("LIKHA_HOME") {
        let trimmed = custom.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    if let Ok(profile) = env::var("USERPROFILE") {
        if !profile.trim().is_empty() {
            return PathBuf::from(profile).join(".likha");
        }
    }
    if let Ok(home) = env::var("HOME") {
        if !home.trim().is_empty() {
            return PathBuf::from(home).join(".likha");
        }
    }
    env::temp_dir().join("likha_home")
}

pub fn package_cache_root() -> PathBuf {
    likha_home_dir().join("cache").join("packages")
}

pub fn default_registry_root() -> PathBuf {
    if let Ok(custom) = env::var("LIKHA_REGISTRY") {
        let trimmed = custom.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    likha_home_dir().join("registry")
}

// --- Deterministic SHA-256 Package Integrity ---

/// Computes a deterministic cross-platform SHA-256 digest over a package directory's
/// `likha.toml` and all `.src` files (normalizing CRLF to LF for OS portability).
pub fn compute_package_checksum(pkg_dir: &Path) -> Result<String, String> {
    let mut files = Vec::new();
    collect_package_files(pkg_dir, pkg_dir, &mut files)?;
    files.sort();

    let mut payload = Vec::new();
    for rel in files {
        let full = pkg_dir.join(&rel);
        let raw = fs::read(&full).map_err(|e| {
            format!(
                "Could not read '{}' for integrity check: {}",
                full.display(),
                e
            )
        })?;
        let normalized = normalize_crlf_bytes(&raw);
        let rel_key = rel.to_string_lossy().replace('\\', "/");
        payload.extend_from_slice(rel_key.as_bytes());
        payload.push(0);
        payload.extend_from_slice(&normalized);
        payload.push(0);
    }

    Ok(format!("sha256:{}", crypto::sha256_hex(&payload)))
}

pub fn verify_package_integrity(
    pkg_dir: &Path,
    expected_checksum: &str,
    pkg_name: &str,
) -> Result<(), String> {
    let actual = compute_package_checksum(pkg_dir)?;
    if actual != expected_checksum {
        return Err(format!(
            "Integrity check failed for package '{}': expected {}, found {}. Run 'likha update {}' if this change is intentional.",
            pkg_name, expected_checksum, actual, pkg_name
        ));
    }
    Ok(())
}

fn normalize_crlf_bytes(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\r' && i + 1 < bytes.len() && bytes[i + 1] == b'\n' {
            out.push(b'\n');
            i += 2;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    out
}

fn collect_package_files(root: &Path, dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), String> {
    let entries = fs::read_dir(dir)
        .map_err(|e| format!("Could not read directory '{}': {}", dir.display(), e))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("Directory entry error: {}", e))?;
        let path = entry.path();
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if path.is_dir() {
            if matches!(
                name_str.as_ref(),
                ".git" | ".likha" | "target" | "dist" | "node_modules" | "data"
            ) || name_str.starts_with('.')
            {
                continue;
            }
            collect_package_files(root, &path, out)?;
        } else if name_str == MANIFEST_FILE
            || path.extension().and_then(|e| e.to_str()) == Some("src")
        {
            let rel = path
                .strip_prefix(root)
                .map_err(|e| format!("Path strip error: {}", e))?
                .to_path_buf();
            out.push(rel);
        }
    }
    Ok(())
}

fn copy_package_tree(src_dir: &Path, dst_dir: &Path) -> Result<(), String> {
    if dst_dir.exists() {
        fs::remove_dir_all(dst_dir)
            .map_err(|e| format!("Could not clean '{}': {}", dst_dir.display(), e))?;
    }
    fs::create_dir_all(dst_dir)
        .map_err(|e| format!("Could not create '{}': {}", dst_dir.display(), e))?;

    let mut files = Vec::new();
    collect_package_files(src_dir, src_dir, &mut files)?;
    for rel in files {
        let src_file = src_dir.join(&rel);
        let dst_file = dst_dir.join(&rel);
        if let Some(parent) = dst_file.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("Could not create '{}': {}", parent.display(), e))?;
        }
        fs::copy(&src_file, &dst_file).map_err(|e| {
            format!(
                "Could not copy '{}' to '{}': {}",
                src_file.display(),
                dst_file.display(),
                e
            )
        })?;
    }
    Ok(())
}

// --- Lockfile (`likha.lock`) ---

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LockedPackage {
    pub name: String,
    pub version: String,
    pub source: String,
    pub entry: String,
    pub checksum: String,
    pub dependencies: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lockfile {
    pub lockfile_version: u32,
    pub packages: Vec<LockedPackage>,
}

impl Lockfile {
    pub fn empty() -> Self {
        Self {
            lockfile_version: 1,
            packages: Vec::new(),
        }
    }

    pub fn load(project_dir: &Path) -> Result<Option<Self>, String> {
        let path = project_dir.join(LOCKFILE_NAME);
        if !path.exists() {
            return Ok(None);
        }
        let raw = fs::read_to_string(&path)
            .map_err(|e| format!("Could not read '{}': {}", path.display(), e))?;
        Self::parse(&raw).map(Some)
    }

    pub fn save(&self, project_dir: &Path) -> Result<(), String> {
        let path = project_dir.join(LOCKFILE_NAME);
        fs::write(&path, self.serialize())
            .map_err(|e| format!("Could not write '{}': {}", path.display(), e))
    }

    pub fn find(&self, name: &str) -> Option<&LockedPackage> {
        self.packages.iter().find(|p| p.name == name)
    }

    pub fn serialize(&self) -> String {
        let mut sorted = self.packages.clone();
        sorted.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.version.cmp(&b.version)));

        let mut out = String::new();
        out.push_str("# Automatically generated by Likha — do not edit manually.\n");
        out.push_str(&format!("lockfile_version = {}\n", self.lockfile_version));

        for pkg in &sorted {
            out.push_str("\n[[package]]\n");
            out.push_str(&format!("name = \"{}\"\n", escape_lock_str(&pkg.name)));
            out.push_str(&format!(
                "version = \"{}\"\n",
                escape_lock_str(&pkg.version)
            ));
            out.push_str(&format!("source = \"{}\"\n", escape_lock_str(&pkg.source)));
            out.push_str(&format!("entry = \"{}\"\n", escape_lock_str(&pkg.entry)));
            out.push_str(&format!(
                "checksum = \"{}\"\n",
                escape_lock_str(&pkg.checksum)
            ));
            let mut deps = pkg.dependencies.clone();
            deps.sort();
            let deps_list: Vec<String> = deps
                .iter()
                .map(|d| format!("\"{}\"", escape_lock_str(d)))
                .collect();
            out.push_str(&format!("dependencies = [{}]\n", deps_list.join(", ")));
        }
        out
    }

    pub fn parse(raw: &str) -> Result<Self, String> {
        let mut lockfile_version = 1u32;
        let mut packages = Vec::new();
        let mut current: Option<LockedPackage> = None;

        for (idx, raw_line) in raw.lines().enumerate() {
            let line = raw_line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if line == "[[package]]" {
                if let Some(pkg) = current.take() {
                    packages.push(pkg);
                }
                current = Some(LockedPackage {
                    name: String::new(),
                    version: String::new(),
                    source: String::new(),
                    entry: "src/lib.src".to_string(),
                    checksum: String::new(),
                    dependencies: Vec::new(),
                });
                continue;
            }
            let Some((k, v)) = line.split_once('=') else {
                return Err(format!("Invalid likha.lock syntax on line {}.", idx + 1));
            };
            let key = k.trim();
            let val = v.trim();
            if let Some(ref mut pkg) = current {
                match key {
                    "name" => pkg.name = parse_quoted(val, idx + 1)?,
                    "version" => pkg.version = parse_quoted(val, idx + 1)?,
                    "source" => pkg.source = parse_quoted(val, idx + 1)?,
                    "entry" => pkg.entry = parse_quoted(val, idx + 1)?,
                    "checksum" => pkg.checksum = parse_quoted(val, idx + 1)?,
                    "dependencies" => pkg.dependencies = parse_string_array(val, idx + 1)?,
                    _ => {}
                }
            } else if key == "lockfile_version" {
                lockfile_version = val
                    .parse::<u32>()
                    .map_err(|_| format!("Invalid lockfile_version on line {}.", idx + 1))?;
            }
        }
        if let Some(pkg) = current.take() {
            packages.push(pkg);
        }
        Ok(Self {
            lockfile_version,
            packages,
        })
    }
}

fn escape_lock_str(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

fn parse_quoted(raw: &str, line_num: usize) -> Result<String, String> {
    if raw.len() >= 2 && raw.starts_with('"') && raw.ends_with('"') {
        Ok(raw[1..raw.len() - 1]
            .replace("\\\"", "\"")
            .replace("\\\\", "\\"))
    } else {
        Err(format!(
            "Expected quoted string on line {} of likha.lock, found '{}'.",
            line_num, raw
        ))
    }
}

fn parse_string_array(raw: &str, line_num: usize) -> Result<Vec<String>, String> {
    if !raw.starts_with('[') || !raw.ends_with(']') {
        return Err(format!(
            "Expected array on line {} of likha.lock, found '{}'.",
            line_num, raw
        ));
    }
    let inner = raw[1..raw.len() - 1].trim();
    if inner.is_empty() {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    for item in inner.split(',') {
        let t = item.trim();
        if !t.is_empty() {
            out.push(parse_quoted(t, line_num)?);
        }
    }
    Ok(out)
}

// --- Publish to Local Registry ---

#[derive(Debug, Clone)]
pub struct PublishSummary {
    pub name: String,
    pub version: SemVer,
    pub checksum: String,
    pub destination: PathBuf,
}

/// Validates and publishes the Likha package in `pkg_dir` into the local registry.
pub fn publish_package(
    pkg_dir: &Path,
    registry_override: Option<&Path>,
) -> Result<PublishSummary, String> {
    let manifest = ProjectManifest::load_from_dir(pkg_dir)?
        .ok_or_else(|| format!("No '{}' found in '{}'.", MANIFEST_FILE, pkg_dir.display()))?;
    let version = SemVer::parse(&manifest.version)?;
    check_likha_compatibility(manifest.likha_version.as_deref(), &manifest.name, version)?;

    let entry_path = pkg_dir.join(&manifest.entry);
    if !entry_path.is_file() {
        return Err(format!(
            "Package entry file '{}' does not exist.",
            entry_path.display()
        ));
    }
    // Validate entry syntax before publishing so broken packages never enter the registry.
    let entry_src = fs::read_to_string(&entry_path)
        .map_err(|e| format!("Could not read '{}': {}", entry_path.display(), e))?;
    let tokens = Lexer::new(&entry_src)
        .scan_tokens()
        .map_err(|errs| format!("Lex error in '{}': {}", manifest.entry, errs[0].message))?;
    Parser::new(tokens)
        .parse()
        .map_err(|errs| format!("Parse error in '{}': {}", manifest.entry, errs[0].message))?;

    let registry_root = registry_override
        .map(Path::to_path_buf)
        .unwrap_or_else(default_registry_root);
    let dest = registry_root.join(&manifest.name).join(version.to_string());
    copy_package_tree(pkg_dir, &dest)?;
    let checksum = compute_package_checksum(&dest)?;

    // Also warm the local package cache immediately.
    let cache_dest = package_cache_root()
        .join(&manifest.name)
        .join(version.to_string());
    copy_package_tree(&dest, &cache_dest)?;

    Ok(PublishSummary {
        name: manifest.name,
        version,
        checksum,
        destination: dest,
    })
}

// --- Dependency Resolution, Installation, Add, Remove, Update ---

#[derive(Debug, Clone, Default)]
pub struct InstallOptions {
    pub frozen: bool,
    pub update_all: bool,
    pub update_target: Option<String>,
    pub registry_override: Option<PathBuf>,
}

#[derive(Debug, Clone)]
pub struct InstallSummary {
    pub packages: Vec<LockedPackage>,
    pub pruned: usize,
}

struct ResolvedPkg {
    name: String,
    version: SemVer,
    source: String,
    entry: String,
    source_dir: PathBuf,
    checksum: String,
    dependencies: Vec<String>,
}

pub fn install_dependencies(
    project_dir: &Path,
    opts: &InstallOptions,
) -> Result<InstallSummary, String> {
    let manifest = ProjectManifest::load_from_dir(project_dir)?.ok_or_else(|| {
        format!(
            "No '{}' found in '{}'.",
            MANIFEST_FILE,
            project_dir.display()
        )
    })?;

    let existing_lock = Lockfile::load(project_dir)?;
    if opts.frozen && existing_lock.is_none() && !manifest.dependencies.is_empty() {
        return Err(format!(
            "Cannot run 'likha install --frozen': '{}' is missing.",
            LOCKFILE_NAME
        ));
    }

    let mut resolved: BTreeMap<String, ResolvedPkg> = BTreeMap::new();
    let mut constraints: HashMap<String, Vec<(String, VersionReq)>> = HashMap::new();
    let mut active_stack: Vec<String> = vec![manifest.name.clone()];

    for (dep_name, spec) in &manifest.dependencies {
        resolve_recursive(
            project_dir,
            dep_name,
            spec,
            &manifest.name,
            existing_lock.as_ref(),
            opts,
            &mut resolved,
            &mut constraints,
            &mut active_stack,
        )?;
    }

    // Verify all accumulated constraints against the final resolved set.
    for (pkg_name, reqs) in &constraints {
        if let Some(pkg) = resolved.get(pkg_name) {
            for (requester, req) in reqs {
                if !req.matches(pkg.version) {
                    return Err(format!(
                        "Version conflict for package '{}': resolved {} does not satisfy '{}' required by '{}'.",
                        pkg_name,
                        pkg.version,
                        req.as_str(),
                        requester
                    ));
                }
            }
        }
    }

    // In --frozen mode, ensure lockfile matches resolved versions & checksums exactly.
    if opts.frozen {
        if let Some(ref lock) = existing_lock {
            for (name, pkg) in &resolved {
                let Some(locked) = lock.find(name) else {
                    return Err(format!(
                        "Frozen lockfile mismatch: package '{}' is not listed in '{}'. Run 'likha install' without --frozen.",
                        name, LOCKFILE_NAME
                    ));
                };
                if locked.version != pkg.version.to_string() {
                    return Err(format!(
                        "Frozen lockfile mismatch for '{}': lockfile has {}, manifest resolved {}.",
                        name, locked.version, pkg.version
                    ));
                }
                if locked.checksum != pkg.checksum {
                    return Err(format!(
                        "Integrity check failed for package '{}': expected {}, found {}.",
                        name, locked.checksum, pkg.checksum
                    ));
                }
            }
        }
    }

    // Materialize cache and `<project_dir>/.likha/packages/<name>/`.
    let install_root = project_dir.join(PACKAGES_DIR_REL);
    fs::create_dir_all(&install_root)
        .map_err(|e| format!("Could not create '{}': {}", install_root.display(), e))?;

    let mut lock_entries = Vec::with_capacity(resolved.len());
    let mut keep_names = HashSet::new();

    for pkg in resolved.values() {
        keep_names.insert(pkg.name.clone());

        // 1. Populate local cache `<likha_home>/cache/packages/<name>/<version>/`
        let cache_dir = package_cache_root()
            .join(&pkg.name)
            .join(pkg.version.to_string());
        if !cache_dir.exists()
            || opts.update_all
            || opts.update_target.as_deref() == Some(&pkg.name)
        {
            copy_package_tree(&pkg.source_dir, &cache_dir)?;
        }

        // 2. Populate `<project_dir>/.likha/packages/<name>/`
        let target_dir = install_root.join(&pkg.name);
        copy_package_tree(&pkg.source_dir, &target_dir)?;

        // 3. Re-verify installed files against expected checksum (integrity check)
        verify_package_integrity(&target_dir, &pkg.checksum, &pkg.name)?;

        lock_entries.push(LockedPackage {
            name: pkg.name.clone(),
            version: pkg.version.to_string(),
            source: pkg.source.clone(),
            entry: pkg.entry.clone(),
            checksum: pkg.checksum.clone(),
            dependencies: pkg.dependencies.clone(),
        });
    }

    // Prune stale installed packages that are no longer depended upon.
    let mut pruned = 0usize;
    if let Ok(entries) = fs::read_dir(&install_root) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                let name = entry.file_name().to_string_lossy().to_string();
                if !keep_names.contains(&name) {
                    let _ = fs::remove_dir_all(&path);
                    pruned += 1;
                }
            }
        }
    }

    let lockfile = Lockfile {
        lockfile_version: 1,
        packages: lock_entries.clone(),
    };
    if !opts.frozen {
        lockfile.save(project_dir)?;
    }

    Ok(InstallSummary {
        packages: lock_entries,
        pruned,
    })
}

#[allow(clippy::too_many_arguments)]
fn resolve_recursive(
    requester_dir: &Path,
    dep_name: &str,
    spec: &DependencySpec,
    requester_name: &str,
    existing_lock: Option<&Lockfile>,
    opts: &InstallOptions,
    resolved: &mut BTreeMap<String, ResolvedPkg>,
    constraints: &mut HashMap<String, Vec<(String, VersionReq)>>,
    active_stack: &mut Vec<String>,
) -> Result<(), String> {
    if active_stack.iter().any(|n| n == dep_name) {
        let mut chain = active_stack.clone();
        chain.push(dep_name.to_string());
        return Err(format!(
            "Circular package dependency detected: {}",
            chain.join(" -> ")
        ));
    }

    let req = match &spec.version {
        Some(v) => VersionReq::parse(v)?,
        None => VersionReq::parse("*")?,
    };
    constraints
        .entry(dep_name.to_string())
        .or_default()
        .push((requester_name.to_string(), req.clone()));

    let should_refresh = opts.update_all || opts.update_target.as_deref() == Some(dep_name);

    // If already resolved in this pass, verify compatibility against the new constraint.
    if let Some(existing) = resolved.get(dep_name) {
        if !req.matches(existing.version) {
            return Err(format!(
                "Version conflict for package '{}': already resolved {}, which does not satisfy '{}' required by '{}'.",
                dep_name,
                existing.version,
                req.as_str(),
                requester_name
            ));
        }
        return Ok(());
    }

    // Locate candidate package directory + metadata
    let (pkg_dir, pkg_manifest, pkg_version, source_label) = if let Some(ref rel_path) = spec.path {
        let candidate_dir = if Path::new(rel_path).is_absolute() {
            PathBuf::from(rel_path)
        } else {
            requester_dir.join(rel_path)
        };
        let manifest = ProjectManifest::load_from_dir(&candidate_dir)?.ok_or_else(|| {
            format!(
                "Path dependency '{}' at '{}' is missing '{}'.",
                dep_name,
                candidate_dir.display(),
                MANIFEST_FILE
            )
        })?;
        let ver = SemVer::parse(&manifest.version)?;
        if !req.matches(ver) {
            return Err(format!(
                "Path dependency '{}' has version {}, which does not match required '{}'.",
                dep_name,
                ver,
                req.as_str()
            ));
        }
        let norm_rel = rel_path.replace('\\', "/");
        (candidate_dir, manifest, ver, format!("path:{}", norm_rel))
    } else {
        let registry_root = spec
            .registry
            .as_ref()
            .map(|r| {
                let p = Path::new(r);
                if p.is_absolute() {
                    p.to_path_buf()
                } else {
                    requester_dir.join(p)
                }
            })
            .or_else(|| opts.registry_override.clone())
            .unwrap_or_else(default_registry_root);

        // If lockfile already pins a compatible version and we aren't updating, reproduce it!
        let locked_pin = if !should_refresh {
            existing_lock
                .and_then(|l| l.find(dep_name))
                .and_then(|lp| SemVer::parse(&lp.version).ok().map(|v| (v, lp)))
                .filter(|(v, _)| req.matches(*v))
        } else {
            None
        };

        if let Some((locked_ver, _locked_entry)) = locked_pin {
            let cache_cand = package_cache_root()
                .join(dep_name)
                .join(locked_ver.to_string());
            let reg_cand = registry_root.join(dep_name).join(locked_ver.to_string());
            let chosen_dir = if cache_cand.join(MANIFEST_FILE).is_file() {
                cache_cand
            } else if reg_cand.join(MANIFEST_FILE).is_file() {
                reg_cand
            } else {
                return Err(format!(
                    "Locked package '{}@{}' not found in local cache or registry '{}'.",
                    dep_name,
                    locked_ver,
                    registry_root.display()
                ));
            };
            let manifest = ProjectManifest::load_from_dir(&chosen_dir)?.ok_or_else(|| {
                format!(
                    "Locked package '{}@{}' is missing '{}'.",
                    dep_name, locked_ver, MANIFEST_FILE
                )
            })?;
            (chosen_dir, manifest, locked_ver, "registry".to_string())
        } else {
            let (chosen_dir, manifest, ver) =
                find_highest_matching_version(dep_name, &req, &registry_root)?;
            (chosen_dir, manifest, ver, "registry".to_string())
        }
    };

    // Validate package compatibility with current Likha runtime version.
    check_likha_compatibility(pkg_manifest.likha_version.as_deref(), dep_name, pkg_version)?;

    // Ensure package entry file exists.
    let entry_file = pkg_dir.join(&pkg_manifest.entry);
    if !entry_file.is_file() {
        return Err(format!(
            "Package '{}@{}' declares entry '{}', which was not found in '{}'.",
            dep_name,
            pkg_version,
            pkg_manifest.entry,
            pkg_dir.display()
        ));
    }

    let checksum = compute_package_checksum(&pkg_dir)?;

    // Verify integrity against existing lockfile when not updating this package.
    if !should_refresh {
        if let Some(locked) = existing_lock.and_then(|l| l.find(dep_name)) {
            if locked.version == pkg_version.to_string() && locked.checksum != checksum {
                return Err(format!(
                    "Integrity check failed for package '{}@{}': lockfile expects {}, source has {}. Run 'likha update {}' if this change is intentional.",
                    dep_name, pkg_version, locked.checksum, checksum, dep_name
                ));
            }
        }
    }

    // Resolve transitive dependencies recursively.
    active_stack.push(dep_name.to_string());
    let mut dep_records = Vec::new();
    for (sub_name, sub_spec) in &pkg_manifest.dependencies {
        resolve_recursive(
            &pkg_dir,
            sub_name,
            sub_spec,
            dep_name,
            existing_lock,
            opts,
            resolved,
            constraints,
            active_stack,
        )?;
        if let Some(sub_pkg) = resolved.get(sub_name) {
            dep_records.push(format!("{} {}", sub_pkg.name, sub_pkg.version));
        }
    }
    active_stack.pop();

    resolved.insert(
        dep_name.to_string(),
        ResolvedPkg {
            name: dep_name.to_string(),
            version: pkg_version,
            source: source_label,
            entry: pkg_manifest.entry,
            source_dir: pkg_dir,
            checksum,
            dependencies: dep_records,
        },
    );

    Ok(())
}

fn find_highest_matching_version(
    pkg_name: &str,
    req: &VersionReq,
    registry_root: &Path,
) -> Result<(PathBuf, ProjectManifest, SemVer), String> {
    let mut candidates: Vec<(SemVer, PathBuf)> = Vec::new();
    let mut seen_versions = HashSet::new();

    for base in [
        registry_root.join(pkg_name),
        package_cache_root().join(pkg_name),
    ] {
        if !base.is_dir() {
            continue;
        }
        if let Ok(entries) = fs::read_dir(&base) {
            for entry in entries.flatten() {
                let path = entry.path();
                if !path.is_dir() || !path.join(MANIFEST_FILE).is_file() {
                    continue;
                }
                let ver_str = entry.file_name().to_string_lossy().to_string();
                if let Ok(ver) = SemVer::parse(&ver_str) {
                    if req.matches(ver) && seen_versions.insert(ver) {
                        candidates.push((ver, path));
                    }
                }
            }
        }
    }

    candidates.sort_by_key(|a| std::cmp::Reverse(a.0));

    let mut compat_errors = Vec::new();
    for (ver, dir) in candidates {
        let manifest = match ProjectManifest::load_from_dir(&dir)? {
            Some(m) => m,
            None => continue,
        };
        if let Err(err) =
            check_likha_compatibility(manifest.likha_version.as_deref(), pkg_name, ver)
        {
            compat_errors.push(err);
            continue;
        }
        return Ok((dir, manifest, ver));
    }

    if !compat_errors.is_empty() {
        return Err(compat_errors.join("\n"));
    }

    Err(format!(
        "Could not find package '{}' matching version '{}' in registry '{}' or local cache '{}'.",
        pkg_name,
        req.as_str(),
        registry_root.display(),
        package_cache_root().display()
    ))
}

/// Adds a dependency to `likha.toml`, resolves & installs it, and updates `likha.lock`.
/// Rolls back `likha.toml` if resolution fails so the manifest is never left broken.
pub fn add_dependency(
    project_dir: &Path,
    pkg_arg: Option<&str>,
    path_opt: Option<&str>,
    registry_override: Option<PathBuf>,
) -> Result<(String, InstallSummary), String> {
    let mut manifest = ProjectManifest::load_from_dir(project_dir)?.ok_or_else(|| {
        format!(
            "No '{}' found in '{}'.",
            MANIFEST_FILE,
            project_dir.display()
        )
    })?;
    let original_deps = manifest.dependencies.clone();

    let (dep_name, explicit_ver) = match pkg_arg {
        Some(raw) => {
            if let Some((n, v)) = raw.split_once('@') {
                (n.trim().to_string(), Some(v.trim().to_string()))
            } else {
                (raw.trim().to_string(), None)
            }
        }
        None => {
            let Some(p) = path_opt else {
                return Err(
                    "Usage: likha add <package>[@<version>] [--path <dir>] [--registry <dir>]"
                        .to_string(),
                );
            };
            let target = if Path::new(p).is_absolute() {
                PathBuf::from(p)
            } else {
                project_dir.join(p)
            };
            let target_manifest = ProjectManifest::load_from_dir(&target)?.ok_or_else(|| {
                format!("No '{}' found at '{}'.", MANIFEST_FILE, target.display())
            })?;
            (target_manifest.name, None)
        }
    };

    if dep_name.is_empty() {
        return Err("Package name cannot be empty.".to_string());
    }

    let spec = if let Some(p) = path_opt {
        DependencySpec {
            version: explicit_ver,
            path: Some(p.replace('\\', "/")),
            registry: None,
        }
    } else {
        // Resolve concrete default version requirement (`^X.Y.Z`) if none was specified
        let ver_req = match explicit_ver {
            Some(v) => {
                VersionReq::parse(&v)?;
                v
            }
            None => {
                let reg = registry_override
                    .clone()
                    .unwrap_or_else(default_registry_root);
                let any = VersionReq::parse("*")?;
                let (_, _, highest) = find_highest_matching_version(&dep_name, &any, &reg)?;
                format!("^{}", highest)
            }
        };
        DependencySpec {
            version: Some(ver_req),
            path: None,
            registry: registry_override
                .as_ref()
                .map(|r| r.to_string_lossy().replace('\\', "/")),
        }
    };

    manifest.set_dependency(dep_name.clone(), spec);
    ProjectManifest::write_dependencies_to_dir(project_dir, &manifest.dependencies)?;

    let opts = InstallOptions {
        frozen: false,
        update_all: false,
        update_target: Some(dep_name.clone()),
        registry_override,
    };
    match install_dependencies(project_dir, &opts) {
        Ok(summary) => Ok((dep_name, summary)),
        Err(err) => {
            // Roll back likha.toml cleanly
            let _ = ProjectManifest::write_dependencies_to_dir(project_dir, &original_deps);
            Err(err)
        }
    }
}

/// Removes a dependency from `likha.toml`, prunes unused installed packages, and updates `likha.lock`.
pub fn remove_dependency(project_dir: &Path, pkg_name: &str) -> Result<InstallSummary, String> {
    let mut manifest = ProjectManifest::load_from_dir(project_dir)?.ok_or_else(|| {
        format!(
            "No '{}' found in '{}'.",
            MANIFEST_FILE,
            project_dir.display()
        )
    })?;

    if !manifest.remove_dependency(pkg_name) {
        return Err(format!(
            "Dependency '{}' is not listed in [dependencies] of '{}'.",
            pkg_name, MANIFEST_FILE
        ));
    }

    ProjectManifest::write_dependencies_to_dir(project_dir, &manifest.dependencies)?;
    install_dependencies(project_dir, &InstallOptions::default())
}

// --- Installed Package Import Resolution (for loader.rs & LSP) ---

/// Looks up an installed Likha package by module identifier (e.g. `import mathx` or `import my_lib`)
/// starting from `from_dir`, walking up to the nearest `likha.toml` project root.
/// Returns `Ok(Some(entry_file_path))` when found, `Ok(None)` if no matching package is installed,
/// or `Err(message)` if the package exists but fails integrity verification or is broken.
pub fn resolve_installed_package_entry(
    from_dir: &Path,
    module_name: &str,
) -> Result<Option<PathBuf>, String> {
    let mut cur = if from_dir.is_file() {
        from_dir
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .to_path_buf()
    } else {
        from_dir.to_path_buf()
    };
    if cur.as_os_str().is_empty() {
        cur = PathBuf::from(".");
    }
    let mut current = fs::canonicalize(&cur).unwrap_or(cur);

    let candidate_names = if module_name.contains('_') {
        vec![module_name.to_string(), module_name.replace('_', "-")]
    } else {
        vec![module_name.to_string()]
    };

    loop {
        if current.join(MANIFEST_FILE).is_file() || current.join(PACKAGES_DIR_REL).is_dir() {
            let install_root = current.join(PACKAGES_DIR_REL);
            let lock = Lockfile::load(&current).ok().flatten();

            for cand in &candidate_names {
                let pkg_dir = install_root.join(cand);
                if pkg_dir.is_dir() {
                    let entry_rel = if let Some(ref l) = lock {
                        if let Some(lp) = l.find(cand) {
                            verify_package_integrity(&pkg_dir, &lp.checksum, cand)?;
                            lp.entry.clone()
                        } else {
                            manifest_entry_or_default(&pkg_dir)
                        }
                    } else {
                        manifest_entry_or_default(&pkg_dir)
                    };
                    let entry_path = pkg_dir.join(&entry_rel);
                    if entry_path.is_file() {
                        return Ok(Some(entry_path));
                    }
                    return Err(format!(
                        "Installed package '{}' is missing entry file '{}'. Try running 'likha install'.",
                        cand, entry_rel
                    ));
                }

                // Fallback 1: if listed in likha.lock and present in local cache, resolve from cache.
                if let Some(ref l) = lock {
                    if let Some(lp) = l.find(cand) {
                        let cached = package_cache_root().join(cand).join(&lp.version);
                        if cached.is_dir() {
                            verify_package_integrity(&cached, &lp.checksum, cand)?;
                            let entry_path = cached.join(&lp.entry);
                            if entry_path.is_file() {
                                return Ok(Some(entry_path));
                            }
                        }
                    }
                }

                // Fallback 2: local `{ path = "..." }` dependency declared in `likha.toml`
                // (enables zero-friction IDE/LSP & dev usage even before running `likha install`).
                if let Some(manifest) = ProjectManifest::load_from_dir(&current).ok().flatten() {
                    if let Some((_, dep)) =
                        manifest.dependencies.iter().find(|(name, _)| name == cand)
                    {
                        if let Some(ref rel_path) = dep.path {
                            let dep_dir = if Path::new(rel_path).is_absolute() {
                                PathBuf::from(rel_path)
                            } else {
                                current.join(rel_path)
                            };
                            if dep_dir.is_dir() {
                                let entry_rel = manifest_entry_or_default(&dep_dir);
                                let entry_path = dep_dir.join(&entry_rel);
                                if entry_path.is_file() {
                                    return Ok(Some(entry_path));
                                }
                            }
                        }
                    }
                }
            }
        }

        if !current.pop() {
            break;
        }
    }

    Ok(None)
}

fn manifest_entry_or_default(pkg_dir: &Path) -> String {
    ProjectManifest::load_from_dir(pkg_dir)
        .ok()
        .flatten()
        .map(|m| m.entry)
        .unwrap_or_else(|| "src/lib.src".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_matches_semver_constraints() {
        let v100 = SemVer::parse("1.0.0").unwrap();
        let v125 = SemVer::parse("1.2.5").unwrap();
        let v130 = SemVer::parse("1.3.0").unwrap();
        let v200 = SemVer::parse("2.0.0").unwrap();

        let caret = VersionReq::parse("^1.2.0").unwrap();
        assert!(!caret.matches(v100));
        assert!(caret.matches(v125));
        assert!(caret.matches(v130));
        assert!(!caret.matches(v200));

        let tilde = VersionReq::parse("~1.2.0").unwrap();
        assert!(tilde.matches(v125));
        assert!(!tilde.matches(v130));

        let range = VersionReq::parse(">=1.0.0, <2.0.0").unwrap();
        assert!(range.matches(v100));
        assert!(range.matches(v130));
        assert!(!range.matches(v200));

        let caret_zero = VersionReq::parse("^0.2.1").unwrap();
        assert!(caret_zero.matches(SemVer::parse("0.2.9").unwrap()));
        assert!(!caret_zero.matches(SemVer::parse("0.3.0").unwrap()));
    }

    #[test]
    fn lockfile_round_trips_deterministically() {
        let lock = Lockfile {
            lockfile_version: 1,
            packages: vec![LockedPackage {
                name: "mathx".to_string(),
                version: "1.2.0".to_string(),
                source: "registry".to_string(),
                entry: "src/lib.src".to_string(),
                checksum: "sha256:abcdef0123456789".to_string(),
                dependencies: vec!["core 0.1.0".to_string()],
            }],
        };
        let text = lock.serialize();
        let parsed = Lockfile::parse(&text).unwrap();
        assert_eq!(parsed, lock);
    }

    #[test]
    fn checksum_detects_tampering_and_is_crlf_independent() {
        let dir = env::temp_dir().join(format!("likha_pkg_hash_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("src")).unwrap();
        fs::write(
            dir.join("likha.toml"),
            "[package]\nname = \"demo\"\nversion = \"1.0.0\"\nentry = \"src/lib.src\"\n",
        )
        .unwrap();
        fs::write(dir.join("src/lib.src"), "fn hi():\n    return 1\n").unwrap();
        let h_lf = compute_package_checksum(&dir).unwrap();

        fs::write(dir.join("src/lib.src"), "fn hi():\r\n    return 1\r\n").unwrap();
        let h_crlf = compute_package_checksum(&dir).unwrap();
        assert_eq!(h_lf, h_crlf);

        fs::write(dir.join("src/lib.src"), "fn hi():\n    return 2\n").unwrap();
        let err = verify_package_integrity(&dir, &h_lf, "demo").unwrap_err();
        assert!(err.contains("Integrity check failed"));

        let _ = fs::remove_dir_all(&dir);
    }
}
