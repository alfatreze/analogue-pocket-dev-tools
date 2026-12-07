#![cfg(unix)]
use apdt_core::quartus_fit::build_update_mif_snippet;
use std::{fs, path::Path, process::Command};

fn run(snippet: &str, cwd: &Path) -> (bool, String) {
    let out = Command::new("sh")
        .arg("-c")
        .arg(snippet)
        .current_dir(cwd)
        .output()
        .unwrap();
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn a_remote_dir_one_level_too_high_gets_a_pointer_to_the_real_project_dir() {
    let root = std::env::temp_dir().join(format!("apdt-mif-hint-{}", std::process::id()));
    let proj = root.join("fpga");
    fs::create_dir_all(proj.join("db")).unwrap();
    fs::write(proj.join("db/ap_core.ram0_sprom_1.hdl.mif"), "old").unwrap();
    let staged = root.join("new.mif");
    fs::write(&staged, "new").unwrap();
    let snippet = build_update_mif_snippet(
        &staged.to_string_lossy(),
        "db/*.ram0_sprom_*.hdl.mif",
        "new.mif",
    );

    let (ok, err) = run(&snippet, &root);
    assert!(!ok);
    assert!(err.contains("no MIF file matching"), "{err}");
    assert!(err.contains("deeper under"), "{err}");
    assert!(
        err.contains("fpga/db/ap_core.ram0_sprom_1.hdl.mif"),
        "{err}"
    );

    let (ok, err) = run(&snippet, &proj);
    assert!(ok, "{err}");
    assert_eq!(
        fs::read_to_string(proj.join("db/ap_core.ram0_sprom_1.hdl.mif")).unwrap(),
        "new"
    );
    let _ = fs::remove_dir_all(&root);
}
