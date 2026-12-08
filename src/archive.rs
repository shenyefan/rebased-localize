use crate::{
    Cancel,
    descriptor::{Descriptor, XML_LIMIT},
};
use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::{Read, Seek, SeekFrom, Write},
    path::Path,
};
use walkdir::WalkDir;
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

pub const SIZE_LIMIT: u64 = 2 * 1024 * 1024 * 1024;
pub const ENTRY_LIMIT: usize = 60_000;

// Check central records before zip's name-indexed map can hide duplicate names.
// Only ordinary, single-disk ZIP/JAR files up to 2 GiB are accepted.
pub fn open_zip(path: &Path) -> Result<ZipArchive<File>> {
    open_zip_impl(path, true)
}
fn open_zip_impl(path: &Path, check_local: bool) -> Result<ZipArchive<File>> {
    let mut file = File::open(path)?;
    let len = file.metadata()?.len();
    ensure!((22..=SIZE_LIMIT).contains(&len), "ZIP/JAR 大小无效");
    let tail_len = len.min(65557) as usize;
    file.seek(SeekFrom::End(-(tail_len as i64)))?;
    let mut tail = vec![0; tail_len];
    file.read_exact(&mut tail)?;
    let u16_at = |b: &[u8], p: usize| -> u16 { u16::from_le_bytes([b[p], b[p + 1]]) };
    let u32_at =
        |b: &[u8], p: usize| -> u32 { u32::from_le_bytes([b[p], b[p + 1], b[p + 2], b[p + 3]]) };
    let end = (0..=tail_len - 22)
        .rev()
        .find(|&p| {
            tail[p..p + 4] == [0x50, 0x4b, 5, 6]
                && p + 22 + u16_at(&tail, p + 20) as usize == tail_len
        })
        .context("ZIP 尾记录损坏")?;
    let count = u16_at(&tail, end + 10) as usize;
    ensure!(
        u16_at(&tail, end + 4) == 0
            && u16_at(&tail, end + 6) == 0
            && u16_at(&tail, end + 8) as usize == count
            && count < ENTRY_LIMIT,
        "不支持分卷或 ZIP64"
    );
    let central_len = u32_at(&tail, end + 12) as usize;
    let start = u32_at(&tail, end + 16) as u64;
    ensure!(
        central_len <= 64 * 1024 * 1024
            && start + central_len as u64 == len - tail_len as u64 + end as u64,
        "ZIP 中央目录越界"
    );
    file.seek(SeekFrom::Start(start))?;
    let mut central = vec![0; central_len];
    file.read_exact(&mut central)?;
    let mut p = 0;
    let mut names = BTreeSet::new();
    for _ in 0..count {
        ensure!(
            p + 46 <= central.len() && central[p..p + 4] == [0x50, 0x4b, 1, 2],
            "ZIP 中央目录损坏"
        );
        let flags = u16_at(&central, p + 8);
        let method = u16_at(&central, p + 10);
        let name_len = u16_at(&central, p + 28) as usize;
        let next = p
            + 46
            + name_len
            + u16_at(&central, p + 30) as usize
            + u16_at(&central, p + 32) as usize;
        ensure!(
            next <= central.len() && u16_at(&central, p + 34) == 0,
            "ZIP 条目越界或分卷"
        );
        let name = &central[p + 46..p + 46 + name_len];
        ensure!(names.insert(name.to_vec()), "ZIP/JAR 包含重复条目");
        ensure!(
            flags & 1 == 0 && (method == 0 || method == 8),
            "不支持加密或此压缩方式"
        );
        let compressed = u32_at(&central, p + 20) as u64;
        let local_offset = u32_at(&central, p + 42) as u64;
        ensure!(
            compressed != u32::MAX as u64
                && u32_at(&central, p + 24) != u32::MAX
                && local_offset + 30 <= start,
            "不支持 ZIP64 或条目越界"
        );
        if !check_local {
            p = next;
            continue;
        }
        file.seek(SeekFrom::Start(local_offset))?;
        let mut local = [0; 30];
        file.read_exact(&mut local)?;
        ensure!(
            local[..4] == [0x50, 0x4b, 3, 4]
                && u16_at(&local, 6) == flags
                && u16_at(&local, 8) == method
                && u16_at(&local, 26) as usize == name_len,
            "ZIP 本地头与中央目录不一致"
        );
        let mut local_name = vec![0; name_len];
        file.read_exact(&mut local_name)?;
        ensure!(
            local_name == name
                && local_offset + 30 + name_len as u64 + u16_at(&local, 28) as u64 + compressed
                    <= start,
            "ZIP 名称不一致或数据越界"
        );
        p = next;
    }
    ensure!(p == central_len, "ZIP 中央目录长度不一致");
    file.seek(SeekFrom::Start(0))?;
    Ok(ZipArchive::new(file)?)
}

pub fn safe_path(name: &str) -> bool {
    !name.is_empty()
        && !name.contains(['\\', ':'])
        && !name.chars().any(char::is_control)
        && name
            .strip_suffix('/')
            .unwrap_or(name)
            .split('/')
            .all(|s| !s.is_empty() && s != "." && s != "..")
}
pub fn digest(mut input: impl Read, cancel: &Cancel) -> Result<(String, u64)> {
    let mut hash = Sha256::new();
    let mut total = 0;
    let mut buf = [0; 65536];
    loop {
        cancel.check()?;
        let n = input.read(&mut buf)?;
        if n == 0 {
            break;
        }
        total += n as u64;
        ensure!(total <= SIZE_LIMIT, "文件超过 2 GiB");
        hash.update(&buf[..n]);
    }
    Ok((format!("{:x}", hash.finalize()), total))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    pub hash: String,
    pub size: u64,
    pub directory: bool,
    pub mode: u32,
}
pub fn inventory(root: &Path, hashes: bool, cancel: &Cancel) -> Result<BTreeMap<String, Record>> {
    ensure!(fs::symlink_metadata(root)?.is_dir(), "插件必须是普通目录");
    let mut records = BTreeMap::new();
    let mut total = 0;
    for entry in WalkDir::new(root).min_depth(1).follow_links(false) {
        cancel.check()?;
        let entry = entry?;
        let metadata = fs::symlink_metadata(entry.path())?;
        ensure!(
            metadata.is_file() || metadata.is_dir(),
            "插件包含链接或特殊文件：{}",
            entry.path().display()
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            ensure!(
                !metadata.is_file() || metadata.nlink() == 1,
                "插件包含硬链接"
            );
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            ensure!(metadata.file_attributes() & 0x400 == 0, "插件包含重解析点");
            if metadata.is_file() {
                ensure!(
                    winapi_util::file::information(File::open(entry.path())?)?.number_of_links()
                        == 1,
                    "插件包含硬链接"
                );
            }
        }
        let mut name = entry
            .path()
            .strip_prefix(root)?
            .to_str()
            .context("文件名不是 UTF-8")?
            .replace('\\', "/");
        if metadata.is_dir() {
            name.push('/');
        }
        ensure!(
            safe_path(&name) && records.len() < ENTRY_LIMIT - 1,
            "不安全文件名或条目过多"
        );
        let size = if metadata.is_file() {
            metadata.len()
        } else {
            0
        };
        total += size;
        ensure!(total <= SIZE_LIMIT, "插件总大小超过 2 GiB");
        let hash = if hashes && metadata.is_file() {
            let (h, n) = digest(File::open(entry.path())?, cancel)?;
            ensure!(n == size, "文件读取期间变化");
            h
        } else {
            String::new()
        };
        #[cfg(unix)]
        let mode = {
            use std::os::unix::fs::PermissionsExt;
            metadata.permissions().mode() & 0o777
        };
        #[cfg(not(unix))]
        let mode = if metadata.is_dir() { 0o755 } else { 0o644 };
        records.insert(
            name,
            Record {
                hash,
                size,
                directory: metadata.is_dir(),
                mode,
            },
        );
    }
    ensure!(
        records
            .keys()
            .any(|n| n.starts_with("lib/") && n.to_lowercase().ends_with(".jar")),
        "插件缺少 lib 下的 JAR"
    );
    Ok(records)
}

pub fn descriptor_in_jar(path: &Path) -> Result<Option<Vec<u8>>> {
    ensure!(fs::metadata(path)?.len() <= SIZE_LIMIT, "JAR 超过 2 GiB");
    let mut archive = open_zip_impl(path, false)?;
    let names: Vec<_> = archive
        .file_names()
        .filter(|n| *n == "META-INF/plugin.xml")
        .collect();
    ensure!(names.len() <= 1, "JAR 内描述符重复");
    if names.is_empty() {
        return Ok(None);
    }
    let file = archive.by_name("META-INF/plugin.xml")?;
    ensure!(file.size() <= XML_LIMIT as u64, "JAR 描述符超过 2 MiB");
    let mut xml = Vec::new();
    file.take(XML_LIMIT as u64 + 1).read_to_end(&mut xml)?;
    ensure!(xml.len() <= XML_LIMIT, "JAR 描述符超过 2 MiB");
    Ok(Some(xml))
}

pub fn read_descriptor(root: &Path) -> Result<Option<Descriptor>> {
    let mut found = Vec::new();
    let direct = root.join("META-INF/plugin.xml");
    if direct.is_file() {
        ensure!(
            !fs::symlink_metadata(&direct)?.file_type().is_symlink(),
            "描述符是符号链接"
        );
        ensure!(
            fs::metadata(&direct)?.len() <= XML_LIMIT as u64,
            "描述符过大"
        );
        if let Some(d) = Descriptor::parse(&fs::read(direct)?)? {
            found.push(d);
        }
    }
    let lib = root.join("lib");
    ensure!(
        !fs::symlink_metadata(&lib)?.file_type().is_symlink(),
        "lib 是符号链接"
    );
    for entry in WalkDir::new(lib).follow_links(false) {
        let entry = entry?;
        if entry.file_type().is_file()
            && entry
                .path()
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("jar"))
            && let Some(xml) = descriptor_in_jar(entry.path())?
            && let Some(d) = Descriptor::parse(&xml)?
        {
            found.push(d);
        }
    }
    let first = found.first().cloned();
    ensure!(
        found.iter().all(|d| Some(d) == first.as_ref()),
        "插件包含冲突描述符"
    );
    Ok(first)
}

pub fn verify_zip<R: Read + Seek>(
    archive: &mut ZipArchive<R>,
    cancel: &Cancel,
) -> Result<BTreeMap<String, (String, u64)>> {
    ensure!(archive.len() < ENTRY_LIMIT, "ZIP 条目超过限制");
    let mut files = BTreeMap::new();
    let mut total = 0;
    for i in 0..archive.len() {
        cancel.check()?;
        let mut entry = archive.by_index(i)?;
        let name = entry.name().to_owned();
        ensure!(
            safe_path(&name) && !files.contains_key(&name),
            "ZIP 不安全路径或重复条目"
        );
        ensure!(!entry.is_symlink(), "ZIP 包含符号链接");
        if let Some(mode) = entry.unix_mode() {
            let kind = mode & 0o170000;
            ensure!(
                kind == 0 || kind == 0o100000 || kind == 0o040000,
                "ZIP 包含特殊文件"
            );
        }
        total += entry.size();
        ensure!(total <= SIZE_LIMIT, "ZIP 解压总大小超过 2 GiB");
        let expected = entry.size();
        let (hash, size) = digest(&mut entry, cancel)?;
        ensure!(size == expected, "ZIP 解压大小不一致");
        files.insert(name, (hash, size));
    }
    Ok(files)
}

pub fn patch_jar(path: &Path, old: &[u8], new: &[u8], cancel: &Cancel) -> Result<()> {
    if descriptor_in_jar(path)?.as_deref() != Some(old) {
        return Ok(());
    }
    let mut source = open_zip(path)?;
    let before = verify_zip(&mut source, cancel)?;
    let mut temp = tempfile::NamedTempFile::new_in(path.parent().context("JAR 无父目录")?)?;
    {
        let mut writer = ZipWriter::new(temp.as_file_mut());
        for i in 0..source.len() {
            cancel.check()?;
            let entry = source.by_index(i)?;
            if entry.name() == "META-INF/plugin.xml" {
                writer.start_file(
                    entry.name(),
                    SimpleFileOptions::default()
                        .compression_method(entry.compression())
                        .unix_permissions(entry.unix_mode().unwrap_or(0o644)),
                )?;
                writer.write_all(new)?;
            } else {
                writer.raw_copy_file(entry)?;
            }
        }
        writer.finish()?;
    }
    let mut rebuilt = open_zip(temp.path())?;
    let mut after = verify_zip(&mut rebuilt, cancel)?;
    after.insert(
        "META-INF/plugin.xml".into(),
        before
            .get("META-INF/plugin.xml")
            .context("缺少原描述符")?
            .clone(),
    );
    ensure!(after == before, "JAR 改写影响了其他文件");
    ensure!(
        descriptor_in_jar(temp.path())?.as_deref() == Some(new),
        "JAR 描述符改写失败"
    );
    drop(rebuilt);
    drop(source);
    temp.persist(path).map_err(|e| e.error)?;
    Ok(())
}
