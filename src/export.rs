use crate::{
    Cancel,
    archive::{
        SIZE_LIMIT, digest, inventory, open_zip, patch_jar, read_descriptor, safe_path, verify_zip,
    },
    descriptor::{Build, Compatibility},
    discovery::Plugin,
};
use anyhow::{Context, Result, ensure};
use std::{
    fs::{self, File},
    io::Write,
    path::{Component, Path, PathBuf},
};
use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

#[derive(Clone, Debug)]
pub struct ExportResult {
    pub path: PathBuf,
    pub sha256: String,
    pub files: usize,
    pub bytes: u64,
    pub patched_range: Option<String>,
}

fn resolved_output(path: &Path) -> Result<PathBuf> {
    let absolute = if path.is_absolute() {
        path.to_owned()
    } else {
        std::env::current_dir()?.join(path)
    };
    let mut clean = PathBuf::new();
    for c in absolute.components() {
        match c {
            Component::CurDir => (),
            Component::ParentDir => {
                clean.pop();
            }
            _ => clean.push(c.as_os_str()),
        }
    }
    let mut tail = Vec::new();
    let mut ancestor = clean.as_path();
    while !ancestor.exists() {
        tail.push(ancestor.file_name().context("输出目录无效")?.to_os_string());
        ancestor = ancestor.parent().context("输出目录无效")?;
    }
    let mut resolved = fs::canonicalize(ancestor)?;
    for p in tail.into_iter().rev() {
        resolved.push(p);
    }
    Ok(resolved)
}

pub fn export(
    plugin: &Plugin,
    output: &Path,
    target: &str,
    allow_outside: bool,
    cancel: &Cancel,
) -> Result<ExportResult> {
    export_with_options(
        plugin,
        output,
        ExportOptions {
            target,
            allow_outside,
            unrestricted: false,
        },
        cancel,
    )
}

pub struct ExportOptions<'a> {
    pub target: &'a str,
    pub allow_outside: bool,
    pub unrestricted: bool,
}

pub fn export_with_options(
    plugin: &Plugin,
    output: &Path,
    options: ExportOptions<'_>,
    cancel: &Cancel,
) -> Result<ExportResult> {
    let ExportOptions {
        target,
        allow_outside,
        unrestricted,
    } = options;
    cancel.check()?;
    ensure!(
        unrestricted || target.trim().is_empty() || Build::parse(target).is_some(),
        "目标构建号格式无效"
    );
    ensure!(
        unrestricted
            || allow_outside
            || plugin.descriptor.compatibility(target) != Compatibility::Outside,
        "目标构建号超出声明范围，请先确认"
    );
    let source = fs::canonicalize(&plugin.directory)?;
    let output = resolved_output(output)?;
    ensure!(
        !output.starts_with(&source) && !output.starts_with(fs::canonicalize(&plugin.ide)?),
        "输出目录不能在来源 IDE 或插件内部"
    );
    ensure!(
        !output.components().any(|c| c
            .as_os_str()
            .to_string_lossy()
            .to_lowercase()
            .ends_with(".app")),
        "输出目录不能在应用包内部"
    );
    let top = source
        .file_name()
        .and_then(|s| s.to_str())
        .context("插件目录名称无效")?;
    ensure!(
        safe_path(top) && !top.starts_with('.'),
        "插件顶层目录名称不安全"
    );
    let before = inventory(&source, true, cancel)?;
    ensure!(
        read_descriptor(&source)?.as_ref() == Some(&plugin.descriptor),
        "来源描述符已变化，请重新扫描"
    );
    fs::create_dir_all(&output)?;
    let workspace = tempfile::Builder::new()
        .prefix(".rebased-localize-")
        .tempdir_in(&output)?;
    let staged = workspace.path().join(top);
    fs::create_dir(&staged)?;
    for (name, record) in &before {
        cancel.check()?;
        let dest = staged.join(name);
        if record.directory {
            fs::create_dir_all(&dest)?;
        } else {
            if let Some(parent) = dest.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::copy(source.join(name), &dest)?;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&dest, fs::Permissions::from_mode(record.mode))?;
        }
    }
    ensure!(
        inventory(&staged, true, cancel)? == before && inventory(&source, true, cancel)? == before,
        "来源已变化或复制不完整，请重新扫描"
    );
    let patched = if unrestricted {
        Some(plugin.descriptor.without_build_limits()?)
    } else {
        plugin.descriptor.patched(target)?
    };
    if let Some(new) = &patched {
        let direct = staged.join("META-INF/plugin.xml");
        if direct.is_file() && fs::read(&direct)? == plugin.descriptor.xml {
            fs::write(direct, &new.xml)?;
        }
        for name in before
            .keys()
            .filter(|n| n.starts_with("lib/") && n.to_lowercase().ends_with(".jar"))
        {
            patch_jar(&staged.join(name), &plugin.descriptor.xml, &new.xml, cancel)?;
        }
        ensure!(
            read_descriptor(&staged)?.as_ref() == Some(new),
            "改写后的描述符校验失败"
        );
    }
    let records = inventory(&staged, true, cancel)?;
    for name in records
        .keys()
        .filter(|n| n.starts_with("lib/") && n.to_lowercase().ends_with(".jar"))
    {
        verify_zip(&mut open_zip(&staged.join(name))?, cancel)?;
    }
    let mut archive = tempfile::NamedTempFile::new_in(&output)?;
    {
        let mut writer = ZipWriter::new(archive.as_file_mut());
        writer.add_directory(
            format!("{top}/"),
            SimpleFileOptions::default().unix_permissions(0o755),
        )?;
        for (name, record) in &records {
            cancel.check()?;
            let options = SimpleFileOptions::default()
                .compression_method(CompressionMethod::Stored)
                .unix_permissions(record.mode);
            if record.directory {
                writer.add_directory(format!("{top}/{name}"), options)?;
            } else {
                writer.start_file(format!("{top}/{name}"), options)?;
                let mut input = File::open(staged.join(name))?;
                let mut buf = [0; 65536];
                loop {
                    use std::io::Read;
                    cancel.check()?;
                    let n = input.read(&mut buf)?;
                    if n == 0 {
                        break;
                    }
                    writer.write_all(&buf[..n])?;
                }
            }
        }
        writer.finish()?.sync_all()?;
    }
    ensure!(
        archive.as_file().metadata()?.len() <= SIZE_LIMIT,
        "生成 ZIP 超过 2 GiB"
    );
    let mut check = open_zip(archive.path())?;
    let actual = verify_zip(&mut check, cancel)?;
    ensure!(
        actual.len() == records.len() + 1 && actual.contains_key(&format!("{top}/")),
        "ZIP 目录清单不一致"
    );
    for (name, record) in &records {
        let (hash, size) = actual
            .get(&format!("{top}/{name}"))
            .context("ZIP 缺少文件")?;
        ensure!(
            *size == record.size && (record.directory || *hash == record.hash),
            "ZIP 内容校验失败"
        );
    }
    drop(check);
    let (sha256, bytes) = digest(File::open(archive.path())?, cancel)?;
    let version: String = plugin
        .descriptor
        .version
        .chars()
        .take(60)
        .map(|c| {
            if c.is_ascii_alphanumeric() || "._-".contains(c) {
                c
            } else {
                '_'
            }
        })
        .collect();
    let unique = workspace
        .path()
        .file_name()
        .context("暂存目录无效")?
        .to_string_lossy();
    let tag = if unrestricted { "-any-build" } else { "" };
    let path = output.join(format!(
        "{top}-{version}{tag}-{}.zip",
        unique.trim_start_matches(".rebased-localize-")
    ));
    cancel.check()?;
    archive.persist_noclobber(&path).map_err(|e| e.error)?;
    Ok(ExportResult {
        path,
        sha256,
        bytes,
        files: records.values().filter(|r| !r.directory).count(),
        patched_range: patched.map(|d| {
            if unrestricted {
                "不限构建版本".to_owned()
            } else {
                format!("{} – {}", d.since, d.until)
            }
        }),
    })
}
