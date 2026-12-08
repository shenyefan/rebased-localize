use rebased_localize::{
    Cancel,
    archive::{safe_path, verify_zip},
    descriptor::{Build, Compatibility, Descriptor},
    discovery, export,
};
use std::{
    fs::{self, File},
    io::Write,
    path::Path,
};
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

const XML: &str = r#"<idea-plugin><id>com.intellij.zh</id><name>中文语言包</name><version>1.0</version><idea-version since-build="261.1" until-build="262.*" strict-until-build="262.10"/><depends>com.intellij.modules.platform</depends><depends optional="true">optional</depends><dependencies><plugin id="required"/></dependencies><extensions><languageBundle locale="zh-CN" displayName="中文"/></extensions></idea-plugin>"#;
fn jar(path: &Path, descriptor: bool) {
    let mut zip = ZipWriter::new(File::create(path).unwrap());
    if descriptor {
        zip.start_file(
            "META-INF/plugin.xml",
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated),
        )
        .unwrap();
        zip.write_all(XML.as_bytes()).unwrap();
    }
    zip.start_file(
        "messages/messages.properties",
        SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored),
    )
    .unwrap();
    zip.write_all("hello=你好".as_bytes()).unwrap();
    zip.finish().unwrap();
}
fn fixture(root: &Path, direct: bool) -> std::path::PathBuf {
    let ide = root.join("RustRover");
    let plugin = ide.join("plugins/localization-zh");
    fs::create_dir_all(plugin.join("lib")).unwrap();
    fs::write(
        ide.join("product-info.json"),
        r#"{"name":"RustRover","buildNumber":"RR-262.10"}"#,
    )
    .unwrap();
    jar(&plugin.join("lib/language.jar"), !direct);
    if direct {
        fs::create_dir_all(plugin.join("META-INF")).unwrap();
        fs::write(plugin.join("META-INF/plugin.xml"), XML).unwrap();
    }
    fs::create_dir(plugin.join("empty")).unwrap();
    plugin
}
#[test]
fn builds_follow_jetbrains_numeric_snapshot_and_wildcard_rules() {
    assert_eq!(
        Build::parse("RB-262.1").unwrap(),
        Build::parse("262.1.0").unwrap()
    );
    assert!(Build::parse("262.1.SNAPSHOT").unwrap() > Build::parse("262.1.99999").unwrap());
    for s in [
        "",
        "1..2",
        "262.*",
        "1.-2",
        "RB-1.2junk",
        "1.SNAPSHOT.2",
        "18446744073709551615",
    ] {
        assert!(Build::parse(s).is_none(), "{s}");
    }
    let d = Descriptor::parse(XML.as_bytes()).unwrap().unwrap();
    assert_eq!(
        d.dependencies,
        ["com.intellij.modules.platform", "required"]
    );
    assert_eq!(d.compatibility("262.10"), Compatibility::Matching);
    assert_eq!(d.compatibility("262.11"), Compatibility::Outside);
    assert_eq!(d.compatibility(""), Compatibility::Unknown);
    let patched = d.patched("RB-263.1.SNAPSHOT").unwrap().unwrap();
    assert_eq!(patched.until, "263.1.*");
    assert!(patched.strict_until.is_empty());
    assert_eq!(
        patched.compatibility("263.1.SNAPSHOT"),
        Compatibility::Matching
    );
    let lower = d.patched("260.1").unwrap().unwrap();
    assert_eq!(lower.since, "260.1");
}

#[test]
fn unrestricted_export_removes_all_build_limits_without_changing_source() {
    for direct in [true, false] {
        let temp = tempfile::tempdir().unwrap();
        let source = fixture(temp.path(), direct);
        let plugin = discovery::scan(&[temp.path().join("RustRover")], &Cancel::default(), |_| {})
            .unwrap()
            .plugins
            .remove(0);
        let before =
            rebased_localize::archive::inventory(&source, true, &Cancel::default()).unwrap();
        let result = export::export_with_options(
            &plugin,
            &temp.path().join("output"),
            export::ExportOptions {
                target: "ignored-invalid-build",
                allow_outside: false,
                unrestricted: true,
            },
            &Cancel::default(),
        )
        .unwrap();
        assert!(
            result
                .path
                .file_name()
                .unwrap()
                .to_string_lossy()
                .contains("any-build")
        );
        assert_eq!(result.patched_range.as_deref(), Some("不限构建版本"));
        let mut zip = ZipArchive::new(File::open(result.path).unwrap()).unwrap();
        let extracted = temp.path().join("extracted");
        zip.extract(&extracted).unwrap();
        let descriptor =
            rebased_localize::archive::read_descriptor(&extracted.join("localization-zh"))
                .unwrap()
                .unwrap();
        assert_eq!(descriptor.since, "0");
        assert!(descriptor.until.is_empty() && descriptor.strict_until.is_empty());
        for target in ["1.0", "261.1", "263.99", "99999.1.SNAPSHOT"] {
            assert_eq!(descriptor.compatibility(target), Compatibility::Matching);
        }
        assert_eq!(descriptor.id, plugin.descriptor.id);
        assert_eq!(descriptor.dependencies, plugin.descriptor.dependencies);
        assert_eq!(
            before,
            rebased_localize::archive::inventory(&source, true, &Cancel::default()).unwrap()
        );
    }
}
#[test]
fn descriptors_reject_entities_multiple_languages_and_duplicate_ranges() {
    assert!(Descriptor::parse(b"<!DOCTYPE idea-plugin [<!ENTITY x 'x'>]><idea-plugin/>").is_err());
    let multi = XML.replace(
        "</extensions>",
        "<languageBundle locale=\"ja\"/></extensions>",
    );
    assert!(Descriptor::parse(multi.as_bytes()).is_err());
    assert!(
        Descriptor::parse(
            XML.replace("</idea-plugin>", "<idea-version/></idea-plugin>")
                .as_bytes()
        )
        .is_err()
    );
}

#[test]
fn target_detection_uses_rebased_platform_build_instead_of_source_ide() {
    let temp = tempfile::tempdir().unwrap();
    fixture(temp.path(), false);
    let target = temp.path().join("Rebased");
    fs::create_dir(&target).unwrap();
    fs::write(
        target.join("product-info.json"),
        r#"{"name":"Rebased","buildNumber":"RB-263.99"}"#,
    )
    .unwrap();
    let result = discovery::scan(&[temp.path().to_owned()], &Cancel::default(), |_| {}).unwrap();
    assert_eq!(result.target_build, "RB-263.99");
    assert_eq!(result.plugins[0].build, "RR-262.10");
    fs::write(target.join("build.txt"), "RB-263.100.SNAPSHOT\n").unwrap();
    assert_eq!(discovery::build_at(&target), "RB-263.100.SNAPSHOT");
    let mac = temp.path().join("Rebased.app/Contents/Resources");
    fs::create_dir_all(&mac).unwrap();
    fs::write(mac.join("build.txt"), "RB-263.200").unwrap();
    assert_eq!(
        discovery::build_at(&temp.path().join("Rebased.app")),
        "RB-263.200"
    );
}
#[test]
fn export_preserves_source_rewrites_only_descriptor_and_verifies_every_file() {
    for direct in [true, false] {
        let temp = tempfile::tempdir().unwrap();
        let plugin_path = fixture(temp.path(), direct);
        let original = fs::read(plugin_path.join("lib/language.jar")).unwrap();
        let scan =
            discovery::scan(&[temp.path().join("RustRover")], &Cancel::default(), |_| {}).unwrap();
        assert_eq!(scan.plugins.len(), 1);
        assert_eq!(scan.plugins[0].build, "RR-262.10");
        let output = temp.path().join("exports");
        let plugin = &scan.plugins[0];
        assert!(export::export(plugin, &output, "263.1", false, &Cancel::default()).is_err());
        let result = export::export(plugin, &output, "263.1", true, &Cancel::default()).unwrap();
        assert!(result.patched_range.is_some());
        assert_eq!(result.sha256.len(), 64);
        assert_eq!(
            original,
            fs::read(plugin_path.join("lib/language.jar")).unwrap()
        );
        let mut zip = ZipArchive::new(File::open(&result.path).unwrap()).unwrap();
        let manifest = verify_zip(&mut zip, &Cancel::default()).unwrap();
        assert!(manifest.contains_key("localization-zh/empty/"));
        assert!(manifest.contains_key("localization-zh/lib/language.jar"));
        let unpack = temp.path().join("unpack");
        zip.extract(&unpack).unwrap();
        let descriptor =
            rebased_localize::archive::read_descriptor(&unpack.join("localization-zh"))
                .unwrap()
                .unwrap();
        assert_eq!(descriptor.compatibility("263.1"), Compatibility::Matching);
        assert!(descriptor.strict_until.is_empty());
        let unchanged =
            export::export(plugin, &output, "262.10", false, &Cancel::default()).unwrap();
        assert_ne!(result.path, unchanged.path);
        assert!(unchanged.patched_range.is_none());
        assert_eq!(
            fs::read_dir(&output).unwrap().count(),
            2,
            "temporary workspaces must be removed"
        );
    }
}
#[test]
fn unsafe_destinations_stale_sources_and_cancellation_do_not_publish() {
    let temp = tempfile::tempdir().unwrap();
    let path = fixture(temp.path(), false);
    let plugin = discovery::scan(&[temp.path().join("RustRover")], &Cancel::default(), |_| {})
        .unwrap()
        .plugins
        .remove(0);
    for output in [
        path.join("exports"),
        temp.path().join("RustRover/output"),
        path.join("missing/../export"),
    ] {
        assert!(export::export(&plugin, &output, "262.10", false, &Cancel::default()).is_err());
    }
    let cancel = Cancel::default();
    cancel.cancel();
    let output = temp.path().join("output");
    assert!(export::export(&plugin, &output, "", false, &cancel).is_err());
    assert!(!output.exists());
    fs::write(path.join("lib/language.jar"), b"broken").unwrap();
    assert!(export::export(&plugin, &output, "262.10", false, &Cancel::default()).is_err());
}
#[test]
fn archive_paths_reject_cross_platform_traversal() {
    for name in [
        "/a",
        "../a",
        "a/../../x",
        "C:/x",
        "a\\b",
        "a//b",
        "./x",
        "a\0b",
        "",
        "a/./b",
        "a//",
    ] {
        assert!(!safe_path(name), "{name}");
    }
    assert!(safe_path("lib/messages.jar"));
    assert!(safe_path("empty/"));
}

#[test]
fn zip_preflight_rejects_duplicate_central_entries_and_crc_damage() {
    use rebased_localize::archive::open_zip;
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("test.jar");
    jar(&path, false);
    let original = fs::read(&path).unwrap();
    let mut damaged = original.clone();
    let payload = damaged
        .windows("hello=你好".len())
        .position(|b| b == "hello=你好".as_bytes())
        .unwrap();
    damaged[payload] ^= 1;
    fs::write(&path, damaged).unwrap();
    assert!(verify_zip(&mut open_zip(&path).unwrap(), &Cancel::default()).is_err());
    let end = original.len() - 22;
    let central = u32::from_le_bytes(original[end + 16..end + 20].try_into().unwrap()) as usize;
    let record = original[central..end].to_vec();
    let mut duplicate = original[..end].to_vec();
    duplicate.extend_from_slice(&record);
    duplicate.extend_from_slice(&original[end..]);
    let new_end = duplicate.len() - 22;
    duplicate[new_end + 8..new_end + 10].copy_from_slice(&2u16.to_le_bytes());
    duplicate[new_end + 10..new_end + 12].copy_from_slice(&2u16.to_le_bytes());
    duplicate[new_end + 12..new_end + 16]
        .copy_from_slice(&((record.len() * 2) as u32).to_le_bytes());
    fs::write(&path, duplicate).unwrap();
    assert!(open_zip(&path).is_err());
}

#[test]
fn hard_linked_files_are_rejected() {
    let temp = tempfile::tempdir().unwrap();
    let path = fixture(temp.path(), false);
    fs::hard_link(path.join("lib/language.jar"), path.join("lib/link.jar")).unwrap();
    assert!(rebased_localize::archive::inventory(&path, false, &Cancel::default()).is_err());
}

#[test]
#[ignore = "set REBASED_LOCALIZE_TEST_IDE to a real IDE installation"]
fn installed_language_pack_can_be_exported_and_patched() {
    let ide = std::env::var_os("REBASED_LOCALIZE_TEST_IDE").expect("IDE directory required");
    let scan = discovery::scan(&[ide.into()], &Cancel::default(), |_| {}).unwrap();
    let plugin = scan
        .plugins
        .iter()
        .find(|p| p.descriptor.locale == "zh-CN")
        .expect("Chinese language pack required");
    let temp = tempfile::tempdir().unwrap();
    let original = export::export(plugin, temp.path(), "", false, &Cancel::default()).unwrap();
    assert!(original.patched_range.is_none());
    let patched = export::export(plugin, temp.path(), "999.1", true, &Cancel::default()).unwrap();
    assert!(patched.patched_range.is_some());
    assert_ne!(original.sha256, patched.sha256);
    let mut zip = ZipArchive::new(File::open(&patched.path).unwrap()).unwrap();
    let unpack = temp.path().join("verify");
    zip.extract(&unpack).unwrap();
    let top = plugin.directory.file_name().unwrap();
    let d = rebased_localize::archive::read_descriptor(&unpack.join(top))
        .unwrap()
        .unwrap();
    assert_eq!(d.compatibility("999.1"), Compatibility::Matching);
    assert_eq!(
        rebased_localize::archive::read_descriptor(&plugin.directory)
            .unwrap()
            .as_ref(),
        Some(&plugin.descriptor)
    );
}
#[cfg(unix)]
#[test]
fn linked_plugin_files_are_rejected() {
    let temp = tempfile::tempdir().unwrap();
    let path = fixture(temp.path(), false);
    std::os::unix::fs::symlink("language.jar", path.join("lib/link.jar")).unwrap();
    assert!(rebased_localize::archive::inventory(&path, false, &Cancel::default()).is_err());
}
