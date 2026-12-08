use crate::{
    Cancel,
    archive::{inventory, read_descriptor},
    descriptor::{Build, Descriptor},
};
use anyhow::Result;
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};
use walkdir::WalkDir;

#[derive(Clone, Debug)]
pub struct Plugin {
    pub directory: PathBuf,
    pub ide: PathBuf,
    pub ide_name: String,
    pub build: String,
    pub descriptor: Descriptor,
}
#[derive(Default)]
pub struct Scan {
    pub plugins: Vec<Plugin>,
    pub notices: Vec<String>,
    pub target_build: String,
}
pub fn default_output() -> PathBuf {
    dirs::download_dir()
        .or_else(dirs::home_dir)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("Rebased Localize")
}
pub fn roots() -> Vec<PathBuf> {
    let home = dirs::home_dir().unwrap_or_default();
    let mut roots = Vec::new();
    if cfg!(target_os = "macos") {
        roots.extend([
            PathBuf::from("/Applications"),
            home.join("Applications"),
            home.join("Library/Application Support/JetBrains/Toolbox/apps"),
        ]);
        // Spotlight includes registered apps installed outside /Applications.
        if let Ok(output) = std::process::Command::new("mdfind")
            .arg("kMDItemCFBundleIdentifier == 'com.jetbrains.*'")
            .output()
        {
            roots.extend(
                String::from_utf8_lossy(&output.stdout)
                    .lines()
                    .map(PathBuf::from),
            );
        }
    } else if cfg!(windows) {
        for env in ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"] {
            if let Some(base) = std::env::var_os(env).map(PathBuf::from) {
                roots.push(base.join("JetBrains"));
                roots.push(base.join("Programs"));
                roots.push(base.join("Rebased"));
            }
        }
        roots.push(home.join("AppData/Local/JetBrains/Toolbox/apps"));
        roots.push(home.join("AppData/Local/Programs"));
    } else {
        roots.extend([
            PathBuf::from("/opt"),
            PathBuf::from("/usr/local"),
            PathBuf::from("/snap"),
            home.join(".local/share/JetBrains/Toolbox/apps"),
            home.join(".local/opt"),
            home.join("Applications"),
        ]);
    }
    roots
}
pub fn build_at(root: &Path) -> String {
    for p in [
        "build.txt",
        "Resources/build.txt",
        "Contents/Resources/build.txt",
        "Contents/build.txt",
    ] {
        if let Ok(s) = fs::read_to_string(root.join(p))
            && Build::parse(&s).is_some()
        {
            return s.trim().to_owned();
        }
    }
    for p in [
        "product-info.json",
        "Resources/product-info.json",
        "Contents/Resources/product-info.json",
    ] {
        if let Ok(data) = fs::read(root.join(p))
            && let Ok(v) = serde_json::from_slice::<serde_json::Value>(&data)
            && let Some(s) = v["buildNumber"].as_str()
            && Build::parse(s).is_some()
        {
            return s.to_owned();
        }
    }
    if let Ok(v) = plist::Value::from_file(root.join("Contents/Info.plist"))
        && let Some(s) = v
            .as_dictionary()
            .and_then(|d| d.get("CFBundleVersion"))
            .and_then(|v| v.as_string())
        && Build::parse(s).is_some()
    {
        return s.to_owned();
    }
    String::new()
}
fn name_at(root: &Path) -> String {
    for p in [
        "product-info.json",
        "Resources/product-info.json",
        "Contents/Resources/product-info.json",
    ] {
        if let Ok(data) = fs::read(root.join(p))
            && let Ok(v) = serde_json::from_slice::<serde_json::Value>(&data)
            && let Some(s) = v["name"].as_str()
        {
            return s.chars().filter(|c| !c.is_control()).collect();
        }
    }
    root.file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}
pub fn scan(
    roots: &[PathBuf],
    cancel: &Cancel,
    mut discovered: impl FnMut(Plugin),
) -> Result<Scan> {
    let mut result = Scan::default();
    let mut seen = BTreeSet::new();
    for root in roots.iter().filter(|p| p.exists()) {
        let mut walk = WalkDir::new(root)
            .max_depth(9)
            .follow_links(false)
            .into_iter();
        while let Some(entry) = walk.next() {
            cancel.check()?;
            let entry = match entry {
                Ok(e) => e,
                Err(e) => {
                    result.notices.push(e.to_string());
                    continue;
                }
            };
            if !entry.file_type().is_dir() {
                continue;
            }
            if entry.depth() > 0
                && matches!(
                    entry.file_name().to_str(),
                    Some("node_modules" | ".git" | "target" | "jbr" | "resources" | "bin" | "lib")
                )
            {
                walk.skip_current_dir();
                continue;
            }
            let path = entry.path();
            if path
                .file_name()
                .is_some_and(|n| n.to_string_lossy().to_lowercase().contains("rebased"))
            {
                let target = build_at(path);
                if !target.is_empty() {
                    if result.target_build.is_empty() {
                        result.target_build = target;
                    }
                    walk.skip_current_dir();
                    continue;
                }
            }
            let plugins = if path.join("Contents/plugins").is_dir() {
                path.join("Contents/plugins")
            } else {
                path.join("plugins")
            };
            if !plugins.is_dir() {
                continue;
            }
            let real = fs::canonicalize(path)?;
            walk.skip_current_dir();
            if !seen.insert(real) {
                continue;
            }
            let build = build_at(path);
            let name = name_at(path);
            if name.to_lowercase().contains("rebased")
                || path
                    .file_name()
                    .is_some_and(|n| n.to_string_lossy().to_lowercase().contains("rebased"))
            {
                if result.target_build.is_empty() {
                    result.target_build = build;
                }
                continue;
            }
            let children = match fs::read_dir(&plugins) {
                Ok(v) => v,
                Err(e) => {
                    result.notices.push(e.to_string());
                    continue;
                }
            };
            for child in children {
                cancel.check()?;
                let child = match child {
                    Ok(c) => c,
                    Err(e) => {
                        result.notices.push(e.to_string());
                        continue;
                    }
                };
                if !child.file_type()?.is_dir() {
                    continue;
                }
                let directory = child.path();
                let read = (|| -> Result<Option<Descriptor>> {
                    let descriptor = read_descriptor(&directory)?;
                    if descriptor.is_some() {
                        inventory(&directory, false, cancel)?;
                    }
                    Ok(descriptor)
                })();
                match read {
                    Ok(Some(descriptor)) => {
                        let plugin = Plugin {
                            directory,
                            ide: path.to_owned(),
                            ide_name: name.clone(),
                            build: build.clone(),
                            descriptor,
                        };
                        discovered(plugin.clone());
                        result.plugins.push(plugin);
                    }
                    Err(e)
                        if child
                            .file_name()
                            .to_string_lossy()
                            .to_lowercase()
                            .contains("localiz") =>
                    {
                        result
                            .notices
                            .push(format!("{}：{e:#}", directory.display()))
                    }
                    _ => (),
                }
            }
        }
    }
    result
        .plugins
        .sort_by(|a, b| (&a.ide_name, &a.directory).cmp(&(&b.ide_name, &b.directory)));
    result.notices.sort();
    result.notices.dedup();
    Ok(result)
}
