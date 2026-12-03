use std::{env, fs, path::PathBuf};

fn main() {
    ensure_apdt_sidecar_placeholder();
    tauri_build::build()
}

fn ensure_apdt_sidecar_placeholder() {
    let Ok(target) = env::var("TARGET") else {
        return;
    };
    let Ok(manifest_dir) = env::var("CARGO_MANIFEST_DIR") else {
        return;
    };
    let ext = if target.contains("windows") {
        ".exe"
    } else {
        ""
    };
    let binaries_dir = PathBuf::from(&manifest_dir).join("binaries");
    let sidecar = binaries_dir.join(format!("apdt-{target}{ext}"));
    if sidecar
        .metadata()
        .is_ok_and(|m| m.is_file() && m.len() > 1024)
    {
        return;
    }
    let _ = fs::create_dir_all(&binaries_dir);
    let workspace_target = PathBuf::from(&manifest_dir).join("../target");
    for profile in ["release", "debug"] {
        let candidate = workspace_target.join(profile).join(format!("apdt{ext}"));
        if candidate
            .metadata()
            .is_ok_and(|m| m.is_file() && m.len() > 1024)
            && fs::copy(&candidate, &sidecar).is_ok()
        {
            return;
        }
    }
    if !sidecar.exists() {
        let _ = fs::write(&sidecar, b"");
    }
}
