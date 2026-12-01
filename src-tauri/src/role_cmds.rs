//! Tauri commands for SD-card role management (Real vs Test via `.omega-role`).

use super::{PREFS_FILE, Prefs, config_dir, read_prefs};
use apdt_core::{ErrorCode, TauError, card_role};
use std::path::Path;

fn card_key(card: &str) -> String {
    Path::new(card)
        .file_name()
        .map_or_else(|| card.to_string(), |n| n.to_string_lossy().into_owned())
}

#[tauri::command(async)]
pub fn card_role(card: String) -> String {
    match card_role::read(Path::new(&card)) {
        card_role::Role::Test => "test".into(),
        card_role::Role::Real => "real".into(),
    }
}

#[tauri::command(async)]
pub fn set_card_role(
    app: tauri::AppHandle,
    card: String,
    test: bool,
) -> Result<String, TauError> {
    {
        let _write = crate::begin_card_write(&app, &card)?;
        if test {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs());
            card_role::set_test(Path::new(&card), &card_key(&card), now)?;
        } else {
            card_role::clear(Path::new(&card))?;
        }
    }
    Ok(card_role(card))
}

#[tauri::command(async)]
pub fn set_confirm_real_card(app: tauri::AppHandle, confirm: bool) -> Result<(), TauError> {
    let mut prefs: Prefs = read_prefs(&app)?;
    prefs.confirm_real_card = confirm;
    let dir = config_dir(&app)?;
    std::fs::create_dir_all(&dir)?;
    std::fs::write(
        dir.join(PREFS_FILE),
        serde_json::to_vec_pretty(&prefs).map_err(|e| TauError {
            code: ErrorCode::Json,
            message: e.to_string(),
        })?,
    )?;
    Ok(())
}
