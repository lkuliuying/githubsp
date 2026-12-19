use super::*;
use crate::{
    store_catalog::{AssetPatterns, StoreCatalog},
    zip_extract::tests::archive,
};

fn release(names: &[&str]) -> Release {
    Release {
        id: 1,
        tag: "v1.2".into(),
        name: String::new(),
        url: String::new(),
        prerelease: false,
        notes: String::new(),
        published_at: None,
        atom: false,
        assets: names
            .iter()
            .enumerate()
            .map(|(i, name)| Asset {
                id: i as u64,
                name: name.to_string(),
                size: 1,
                url: format!("https://github.com/a/b/releases/download/v1.2/{name}"),
                sha256: None,
                hints: vec![],
                unavailable: None,
            })
            .collect(),
    }
}

#[test]
fn selects_gpu_cpu_arm_and_overrides() {
    let tmp = tempfile::tempdir().unwrap();
    let mut app = StoreCatalog::new(tmp.path())
        .load_cached_or_bundled()
        .index
        .apps
        .remove(0);
    let mut host = HostHardware {
        arch: "x64".into(),
        memory_gb: 16,
        gpus: vec![],
    };
    let r = release(&[
        "Cherry-Studio-1.2-win-x64-setup.exe",
        "Cherry-Studio-v1.2-win-x64-portable.exe",
        "Cherry-Studio-1.2-win-arm64-setup.exe",
    ]);
    let selected = resolve_install_asset(&r, Some(&app), &host, None).unwrap();
    assert_eq!(selected.asset.id, 0);
    assert!(selected.smart_screen_tip && selected.hardware_note.unwrap().contains("16 GB"));
    assert_eq!(
        resolve_install_asset(
            &r,
            Some(&app.install_strategy),
            &host,
            Some(InstallMode::PortableExe)
        )
        .unwrap()
        .asset
        .id,
        1
    );
    host.arch = "arm64".into();
    assert_eq!(
        resolve_install_asset(&r, Some(&app), &host, None)
            .unwrap()
            .asset
            .id,
        2
    );
    app.gpu_hint = "recommended_vram_8g".into();
    app.install_strategy.preferred_mode = InstallMode::PortableZip;
    app.install_strategy.asset_patterns = AssetPatterns {
        gpu_cuda_x64: Some("*cuda-?.zip".into()),
        cpu_x64: Some("CPU-{version}.zip".into()),
        portable_x64: Some("normal.zip".into()),
        ..Default::default()
    };
    host.arch = "x64".into();
    let r = release(&["cpu-v1.2.zip", "test-CUDA-1.zip", "normal.zip"]);
    assert_eq!(
        resolve_install_asset(&r, Some(&app), &host, None)
            .unwrap()
            .asset
            .id,
        0
    );
    host.gpus.push(GpuInfo {
        name: "RTX".into(),
        vendor: "NVIDIA".into(),
        vram_mb: Some(4096),
    });
    let selected = resolve_install_asset(&r, Some(&app), &host, None).unwrap();
    assert_eq!(selected.asset.id, 1);
    assert!(selected.hardware_note.unwrap().contains("8 GB"));
    let ambiguous = release(&["cuda-1.zip", "cuda-2.zip"]);
    assert!(resolve_install_asset(&ambiguous, Some(&app), &host, None).is_err());
    for wrong in [
        "app-arm64-cuda-1.zip",
        "linux-x64-cuda-2.zip",
        "debug-cuda-1.zip",
    ] {
        assert!(resolve_install_asset(&release(&[wrong]), Some(&app), &host, None).is_err());
    }
    assert_eq!(
        resolve_install_asset(&release(&["app-win-x64.zip"]), None, &host, None)
            .unwrap()
            .mode,
        InstallMode::PortableZip
    );
    assert!(resolve_install_asset(&release(&["app-win-x64.zip"]), Some(&app), &host, None).is_ok());
    assert!(resolve_install_asset(&release(&["app-win-x64.msi"]), None, &host, None).is_ok());
    assert!(
        resolve_install_asset(&release(&["a-x64.exe", "b-x64.exe"]), None, &host, None).is_err()
    );
}

#[test]
fn zip_hint_scoring_and_failed_install_cleanup() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let file = root.join("archive.zip");
    fs::write(
        &file,
        archive(
            &[
                "v/setup.exe",
                "v/update.exe",
                "v/unins000.exe",
                "v/main.exe",
                "v/bin/app.exe",
            ],
            true,
            true,
        ),
    )
    .unwrap();
    let output = install_portable_zip(&file, root, "app", "v1", None).unwrap();
    assert!(output.executable_path.ends_with("app/v1/main.exe"));
    assert!(output.executable_path.is_file());
    let hinted = install_portable_zip(&file, root, "app", "rel/v2", Some("APP.exe")).unwrap();
    assert!(hinted.executable_path.ends_with("app/rel_v2/bin/app.exe"));
    fs::write(&file, archive(&["crashpad_handler.exe"], false, false)).unwrap();
    assert!(install_portable_zip(&file, root, "app", "v3", None).is_err());
    assert!(!root.join("app/v3").exists());
}

pub(crate) fn installed(path: &Path) -> InstalledApp {
    InstalledApp {
        app_id: "app".into(),
        repository: "a/b".into(),
        display_name: "App".into(),
        mode: InstalledMode::ManagedSingleExe,
        version_tag: "v1".into(),
        install_dir: Some(path.into()),
        executable_path: Some(path.join("app.exe")),
        installer_path: None,
        shortcuts: vec!["app.lnk".into()],
        installed_at: 1,
        updated_at: 2,
        source_task_id: Some("task".into()),
        verification: Verification::Verified,
        previous_versions: vec![],
    }
}

#[test]
fn single_exe_install_and_scoped_uninstall() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("apps");
    let source = tmp.path().join("portable.exe");
    fs::write(&source, b"data").unwrap();
    for (id, tag, name) in [
        ("../bad", "v1", "x.exe"),
        ("app", "../bad", "x.exe"),
        ("app", "C:bad", "x.exe"),
        ("app", "v1", "../x.exe"),
        ("con", "v1", "x.exe"),
    ] {
        assert!(install_portable_exe(&source, &root, id, tag, Some(name)).is_err());
    }
    let out = install_portable_exe(&source, &root, "app", "v1", Some("app.exe")).unwrap();
    assert_eq!(fs::read(out.executable_path).unwrap(), b"data");
    assert!(install_portable_exe(&source, &root, "app", "v1", None).is_err());
    for bad in [tmp.path(), root.as_path(), &root.join("app")] {
        assert!(uninstall_managed_files(&root, &installed(bad)).is_err());
    }
    let app = installed(&out.install_dir);
    assert_eq!(uninstall_managed_files(&root, &app).unwrap(), app.shortcuts);
    assert!(!out.install_dir.exists() && source.exists());
}

#[test]
fn uninstall_checks_all_versions_before_removing_any_files() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("apps");
    let current = root.join("app/v1");
    let previous = root.join("app/v0");
    let unrelated = root.join("other/v0");
    for dir in [&current, &previous, &unrelated] {
        fs::create_dir_all(dir).unwrap();
    }
    let mut app = installed(&current);
    app.previous_versions = vec![previous.clone(), unrelated.clone()];
    assert!(uninstall_managed_files(&root, &app).is_err());
    assert!(current.exists() && previous.exists() && unrelated.exists());
}

#[test]
fn detects_local_formats() {
    for (name, mode) in [
        ("file.MSI", InstallMode::Installer),
        ("file.msix", InstallMode::Installer),
        ("file.exe", InstallMode::Installer),
        ("AppPortable.exe", InstallMode::PortableExe),
        ("file.ZIP", InstallMode::PortableZip),
    ] {
        assert_eq!(detect_local_install_mode(name), Some(mode))
    }
    assert!(detect_local_install_mode("x.exe.cmd").is_none());
    assert!(!HostHardware::detect().arch.is_empty());
}
