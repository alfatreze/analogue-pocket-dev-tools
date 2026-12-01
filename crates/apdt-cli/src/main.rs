//! Cross-platform CLI for Analogue Pocket Dev Tools (`apdt`).

use apdt_core::{
    ErrorCode, card_role, core_lint, diag, diagnostics, icon::Fit, image_convert, openfpga_submit,
    screenshots, taud,
};
use serde::Serialize;
use std::{
    env,
    path::Path,
    process::ExitCode,
    time::{SystemTime, UNIX_EPOCH},
};

fn flag(args: &[String], name: &str) -> bool {
    args.iter().any(|a| a == name)
}

fn value<'a>(args: &'a [String], key: &str) -> Option<&'a str> {
    args.windows(2).find_map(|w| {
        if w[0] == key {
            Some(w[1].as_str())
        } else {
            None
        }
    })
}

fn positionals(args: &[String]) -> Vec<&str> {
    let mut out = Vec::new();
    let mut skip_next = false;
    for a in args {
        if skip_next {
            skip_next = false;
            continue;
        }
        if matches!(
            a.as_str(),
            "--slot" | "--fit" | "--limit" | "--asset-filter" | "--content-path" | "--title"
        ) {
            skip_next = true;
            continue;
        }
        if a.starts_with("--") {
            continue;
        }
        out.push(a.as_str());
    }
    out
}

fn emit<T: Serialize>(json: bool, data: &T, text: impl FnOnce() -> String) -> Result<(), String> {
    if json {
        let out = serde_json::to_string_pretty(data).map_err(|e| e.to_string())?;
        println!("{out}");
    } else {
        println!("{}", text());
    }
    Ok(())
}

fn parse_slot(raw: Option<&str>) -> Result<image_convert::ImageSlot, String> {
    match raw.unwrap_or("icon").to_ascii_lowercase().as_str() {
        "icon" | "icon.bin" => Ok(image_convert::ImageSlot::Icon),
        "platform" | "banner" | "platform.bin" => Ok(image_convert::ImageSlot::PlatformBanner),
        other => Err(format!(
            "unknown --slot '{other}' (expected icon or platform)"
        )),
    }
}

fn parse_fit(raw: Option<&str>) -> Result<Fit, String> {
    match raw.unwrap_or("contain").to_ascii_lowercase().as_str() {
        "contain" => Ok(Fit::Contain),
        "cover" => Ok(Fit::Cover),
        "stretch" => Ok(Fit::Stretch),
        other => Err(format!(
            "unknown --fit '{other}' (expected contain, cover, or stretch)"
        )),
    }
}

fn run_convert_image(args: &[String], json: bool) -> Result<(), String> {
    let pos = positionals(args);
    let src = pos.first().copied().ok_or("usage: apdt convert-image <src> <dest.bin> [--slot icon|platform] [--fit contain|cover|stretch]")?;
    let dest = pos.get(1).copied().ok_or("missing <dest.bin> path")?;
    let slot = parse_slot(value(args, "--slot"))?;
    let fit = parse_fit(value(args, "--fit"))?;
    let res = image_convert::convert_to_pocket_bin(Path::new(src), Path::new(dest), slot, fit)
        .map_err(|e| e.to_string())?;
    emit(json, &res, || {
        format!(
            "wrote {dest} ({}x{}, {} bytes)",
            res.width, res.height, res.bin_bytes
        )
    })
}

fn run_decode_bin(args: &[String], json: bool) -> Result<(), String> {
    let pos = positionals(args);
    let src = pos
        .first()
        .copied()
        .ok_or("usage: apdt decode-bin <src.bin> <dest.png>")?;
    let dest = pos.get(1).copied().ok_or("missing <dest.png> path")?;
    let res = image_convert::export_pocket_bin_to_png(Path::new(src), Path::new(dest))
        .map_err(|e| e.to_string())?;
    emit(json, &res, || {
        format!("exported {dest} ({}x{})", res.width, res.height)
    })
}

fn run_lint(args: &[String], json: bool) -> Result<(), String> {
    let pos = positionals(args);
    let target = pos
        .first()
        .copied()
        .ok_or("usage: apdt lint <package.zip|core-dir>")?;
    let p = Path::new(target);
    let report = if p.is_dir() {
        let tmp = env::temp_dir().join("apdt-lint-tmp");
        std::fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;
        core_lint::lint_folder(p, &tmp).map_err(|e| e.to_string())?
    } else {
        core_lint::lint_zip(p).map_err(|e| e.to_string())?
    };
    emit(json, &report, || {
        format!(
            "{}: {} errors, {} warnings, {} notes",
            report.core_id, report.errors, report.warnings, report.notes
        )
    })
}

fn run_check_card(args: &[String], json: bool) -> Result<(), String> {
    let pos = positionals(args);
    let card = pos
        .first()
        .copied()
        .ok_or("usage: apdt check-card <card-root>")?;
    let root = Path::new(card);
    let card_info = apdt_core::inspect_card(root).map_err(|e| e.to_string())?;
    let mut reports = Vec::with_capacity(card_info.cores.len());
    for c in &card_info.cores {
        reports.push(core_lint::lint_card_core(root, &c.id).map_err(|e| e.to_string())?);
    }
    emit(json, &reports, || {
        let errs: usize = reports.iter().map(|r| r.errors).sum();
        let warns: usize = reports.iter().map(|r| r.warnings).sum();
        format!(
            "{} cores checked on {card}: {errs} errors, {warns} warnings",
            reports.len()
        )
    })
}

fn run_report_code(args: &[String], json: bool) -> Result<(), String> {
    let pos = positionals(args);
    let img = pos
        .first()
        .copied()
        .ok_or("usage: apdt report-code <screenshot.png>")?;
    let r = taud::read_screenshot_report(img).map_err(|e| e.to_string())?;
    emit(json, &r, || {
        format!("{} · {} · {} tests", r.profile, r.verdict, r.tests.len())
    })
}

fn run_settings(args: &[String], json: bool) -> Result<(), String> {
    #[derive(Serialize)]
    struct Out {
        settings: Vec<diag::PersistedSetting>,
        check_summary: Option<diag::CheckSummary>,
    }
    let pos = positionals(args);
    let path = pos
        .first()
        .copied()
        .ok_or("usage: apdt settings <interact_persist.json>")?;
    let settings = diag::read_persisted_settings(path).map_err(|e| e.to_string())?;
    let check_summary = match diag::read_check_summary(path) {
        Ok(s) => Some(s),
        Err(e) if e.code() == ErrorCode::NotACheckSummary => None,
        Err(e) => return Err(e.to_string()),
    };
    let n = settings.len();
    emit(
        json,
        &Out {
            settings,
            check_summary,
        },
        || format!("{n} saved settings"),
    )
}

fn run_screenshots(args: &[String], json: bool) -> Result<(), String> {
    let pos = positionals(args);
    let card = pos
        .first()
        .copied()
        .ok_or("usage: apdt screenshots <card-root>")?;
    let list = screenshots::list_screenshots(Path::new(card)).map_err(|e| e.to_string())?;
    emit(json, &list, || {
        list.iter()
            .map(|s| s.filename.clone())
            .collect::<Vec<_>>()
            .join("\n")
    })
}

fn run_role(args: &[String], json: bool) -> Result<(), String> {
    let pos = positionals(args);
    let card = pos
        .first()
        .copied()
        .ok_or("usage: apdt role <card-root> [real|test]")?;
    let root = Path::new(card);
    if let Some(new_role) = pos.get(1).copied() {
        match new_role.to_ascii_lowercase().as_str() {
            "real" => {
                let _ = card_role::clear(root).map_err(|e| e.to_string())?;
            }
            "test" => {
                let name = root
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("PocketCard");
                let now = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                card_role::set_test(root, name, now).map_err(|e| e.to_string())?;
            }
            other => return Err(format!("unknown role '{other}' (expected real or test)")),
        }
        let role = card_role::read(root);
        return emit(json, &role, || format!("card role set to {role:?}"));
    }
    let role = card_role::read(root);
    emit(json, &role, || format!("{role:?}"))
}

fn run_diag(args: &[String], json: bool) -> Result<(), String> {
    let pos = positionals(args);
    let card = pos
        .first()
        .copied()
        .ok_or("usage: apdt diag <card-root> [dest-dir] [--limit N]")?;
    let limit = value(args, "--limit")
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(diagnostics::DEFAULT_SCREENSHOT_LIMIT);
    let reading = diagnostics::read(Path::new(card), limit).map_err(|e| e.to_string())?;
    if let Some(dest) = pos.get(1).copied() {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let zip = diagnostics::create_zip(&reading, Path::new(card), Path::new(dest), now)
            .map_err(|e| e.to_string())?;
        #[derive(Serialize)]
        struct DiagZipOut<'a> {
            zip_path: String,
            reading: &'a diagnostics::DiagReading,
        }
        return emit(
            json,
            &DiagZipOut {
                zip_path: zip.display().to_string(),
                reading: &reading,
            },
            || format!("wrote diagnostics zip {}", zip.display()),
        );
    }
    emit(json, &reading, || diagnostics::summary_markdown(&reading))
}

fn run_validate_submit(args: &[String], json: bool) -> Result<(), String> {
    let pos = positionals(args);
    let repository = pos
        .first()
        .copied()
        .ok_or("usage: apdt validate-submit <owner/repo|https://github.com/owner/repo> [--title NAME] [--asset-filter REGEX] [--content-path PATH]")?
        .to_string();
    let title = value(args, "--title").unwrap_or("").to_string();
    let asset_filter = value(args, "--asset-filter").map(str::to_string);
    let content_path = value(args, "--content-path").map(str::to_string);
    let draft = openfpga_submit::SubmissionDraft {
        repository,
        title,
        asset_filter,
        content_path,
    };
    let formatted = openfpga_submit::prepare_submission(&draft).map_err(|e| e.to_string())?;
    emit(json, &formatted, || {
        format!(
            "Title: {}\nURL: {}\n\n{}",
            formatted.issue_title, formatted.browser_url, formatted.issue_body
        )
    })
}

fn help() {
    println!(
        "apdt — Analogue Pocket Dev Tools CLI\n\
         \n\
         Commands:\n\
           convert-image <src> <dest.bin> [--slot icon|platform] [--fit contain|cover|stretch] [--json]\n\
           decode-bin <src.bin> <dest.png> [--json]\n\
           lint <package.zip|core-dir> [--json]\n\
           check-card <card-root> [--json]\n\
           report-code <screenshot.png> [--json]\n\
           settings <interact_persist.json> [--json]\n\
           screenshots <card-root> [--json]\n\
           role <card-root> [real|test] [--json]\n\
           diag <card-root> [dest-dir] [--limit N] [--json]\n\
           validate-submit <owner/repo> [--title NAME] [--asset-filter REGEX] [--content-path PATH] [--json]"
    );
}

fn dispatch() -> Result<(), String> {
    let raw: Vec<String> = env::args().skip(1).collect();
    if raw.is_empty() || raw[0] == "--help" || raw[0] == "-h" || raw[0] == "help" {
        help();
        return Ok(());
    }
    let cmd = raw[0].as_str();
    let rest = &raw[1..];
    let json = flag(rest, "--json");
    match cmd {
        "convert-image" => run_convert_image(rest, json),
        "decode-bin" => run_decode_bin(rest, json),
        "lint" => run_lint(rest, json),
        "check-card" => run_check_card(rest, json),
        "report-code" => run_report_code(rest, json),
        "settings" => run_settings(rest, json),
        "screenshots" => run_screenshots(rest, json),
        "role" => run_role(rest, json),
        "diag" => run_diag(rest, json),
        "validate-submit" => run_validate_submit(rest, json),
        other => Err(format!("unknown command '{other}' (run `apdt --help`)")),
    }
}

fn main() -> ExitCode {
    match dispatch() {
        Ok(()) => ExitCode::SUCCESS,
        Err(msg) => {
            eprintln!("error: {msg}");
            ExitCode::FAILURE
        }
    }
}
