//! Cross-platform path manipulation native module (`import path`).

use std::env;
use std::path::{Component, Path, PathBuf};

pub fn join_segments(segments: &[String]) -> String {
    let mut pb = PathBuf::new();
    for seg in segments {
        if seg.is_empty() {
            continue;
        }
        pb.push(seg);
    }
    normalize_path_buf(&pb)
}

pub fn normalize(raw: &str) -> String {
    let replaced = raw.replace('\\', "/");
    normalize_path_buf(Path::new(&replaced))
}

fn normalize_path_buf(path: &Path) -> String {
    let mut prefix: Option<String> = None;
    let mut has_root = false;
    let mut parts: Vec<String> = Vec::new();

    for comp in path.components() {
        match comp {
            Component::Prefix(p) => {
                prefix = Some(p.as_os_str().to_string_lossy().replace('\\', "/"));
            }
            Component::RootDir => {
                has_root = true;
            }
            Component::CurDir => {}
            Component::ParentDir => {
                if let Some(last) = parts.last() {
                    if last != ".." {
                        parts.pop();
                    } else if !has_root {
                        parts.push("..".to_string());
                    }
                } else if !has_root {
                    parts.push("..".to_string());
                }
            }
            Component::Normal(seg) => {
                parts.push(seg.to_string_lossy().to_string());
            }
        }
    }

    let mut out = String::new();
    if let Some(p) = prefix {
        out.push_str(&p);
    }
    if has_root {
        out.push('/');
    }
    out.push_str(&parts.join("/"));
    if out.is_empty() {
        ".".to_string()
    } else {
        out
    }
}

pub fn basename(raw: &str) -> String {
    let norm = raw.replace('\\', "/");
    Path::new(&norm)
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default()
}

pub fn dirname(raw: &str) -> String {
    let norm = raw.replace('\\', "/");
    match Path::new(&norm).parent() {
        Some(p) if !p.as_os_str().is_empty() => normalize_path_buf(p),
        _ => String::new(),
    }
}

pub fn extension(raw: &str) -> String {
    let norm = raw.replace('\\', "/");
    Path::new(&norm)
        .extension()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default()
}

pub fn stem(raw: &str) -> String {
    let norm = raw.replace('\\', "/");
    Path::new(&norm)
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default()
}

pub fn is_abs(raw: &str) -> bool {
    let p = Path::new(raw);
    p.is_absolute() || raw.starts_with('/')
}

pub fn resolve(raw: &str) -> String {
    let p = Path::new(raw);
    if p.is_absolute() {
        return normalize(raw);
    }
    let cwd = env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let combined = cwd.join(raw.replace('\\', "/"));
    normalize_path_buf(&combined)
}

pub fn exists(raw: &str) -> bool {
    Path::new(raw).exists()
}

pub fn is_file(raw: &str) -> bool {
    Path::new(raw).is_file()
}

pub fn is_dir(raw: &str) -> bool {
    Path::new(raw).is_dir()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_and_splits_paths_cross_platform() {
        assert_eq!(
            join_segments(&["src".into(), "api".into(), "..".into(), "main.src".into()]),
            "src/main.src"
        );
        assert_eq!(basename("src/routes/users.src"), "users.src");
        assert_eq!(dirname("src/routes/users.src"), "src/routes");
        assert_eq!(extension("src/routes/users.src"), "src");
        assert_eq!(stem("src/routes/users.src"), "users");
        assert!(is_abs("/usr/local/bin"));
        assert!(!is_abs("src/main.src"));
    }
}
