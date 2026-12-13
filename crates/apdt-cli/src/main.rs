//! Cross-platform CLI for Analogue Pocket Dev Tools (`apdt`).

mod parity;

use apdt_core::{
    ErrorCode, TauError, builder, core_lint, diag, diagnostics, github_oauth,
    icon::Fit,
    image_convert,
    mcp::{self, McpCallbacks},
    mcp_http::{self, McpHttpConfig, McpHttpServer},
    openfpga_submit, package_editor,
    quartus_report::{self, QuartusCompareInput, QuartusReportInput},
    screenshots,
    skill_kb::{self, SkillGitHubApi},
    taud, tpg,
};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    env, fs,
    io::{self, Read as _},
    path::Path,
    process::{Command, ExitCode},
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

pub(crate) fn wants_help(args: &[String]) -> bool {
    args.iter()
        .any(|a| matches!(a.as_str(), "--help" | "-h" | "help"))
}

pub(crate) fn flag(args: &[String], name: &str) -> bool {
    args.iter().any(|a| a == name)
}

pub(crate) fn value<'a>(args: &'a [String], key: &str) -> Option<&'a str> {
    args.windows(2).find_map(|w| {
        if w[0] == key {
            Some(w[1].as_str())
        } else {
            None
        }
    })
}

pub(crate) fn values<'a>(args: &'a [String], key: &str) -> Vec<&'a str> {
    args.windows(2)
        .filter_map(|w| {
            if w[0] == key {
                Some(w[1].as_str())
            } else {
                None
            }
        })
        .collect()
}

pub(crate) fn positionals(args: &[String]) -> Vec<&str> {
    let mut out = Vec::new();
    let mut skip_next = false;
    for a in args {
        if skip_next {
            skip_next = false;
            continue;
        }
        if matches!(
            a.as_str(),
            "--slot"
                | "--fit"
                | "--limit"
                | "--asset-filter"
                | "--content-path"
                | "--title"
                | "--client-id"
                | "--author"
                | "--shortname"
                | "--platform"
                | "--version"
                | "--description"
                | "--rbf"
                | "--icon"
                | "--banner"
                | "--port"
                | "--host"
                | "--token"
                | "--native"
                | "--text"
                | "--code"
                | "--max-unconstrained"
                | "--max-warnings"
                | "--max-ram-blocks"
                | "--max-ram-diffs"
                | "--known-hash"
                | "--map-rpt"
                | "--fit-rpt"
                | "--sta-rpt"
                | "--mode"
                | "--args"
                | "--args-file"
                | "--core-id"
                | "--edits"
                | "--template"
                | "--date"
                | "--suggest-next"
                | "--field"
                | "--card"
                | "--bitstream"
                | "--backup-dir"
                | "--kind"
                | "--prefix"
                | "--status"
                | "--file"
                | "--target-kb-id"
                | "--title-contains"
                | "--confidence"
                | "--tags"
                | "--applies-to"
                | "--claim"
                | "--evidence"
                | "--how-to-validate"
                | "--sources"
                | "--project-note"
                | "--private-patterns"
                | "--filter"
                | "--identity"
                | "--remote-base"
                | "--quartus-bin"
                | "--lock-file"
                | "--max-concurrent"
                | "--mem-per-fit"
                | "--mem-reserve"
                | "--cores-per-fit"
                | "--jobs-dir"
                | "--local-src"
                | "--remote-dir"
                | "--project"
                | "--revision"
                | "--cmd"
                | "--cable"
                | "--extra-file"
                | "--glob"
                | "--grep"
                | "--op"
                | "--idcode"
                | "--label"
                | "--pid"
                | "--log"
                | "--tail"
                | "--output-subdir"
                | "--baseline"
                | "--pull"
                | "--until"
                | "--after"
                | "--wait-secs"
                | "--queue-alert-mins"
                | "--stall-mins"
                | "--poll-secs"
                | "--timeout-secs"
                | "--max-unreachable-secs"
                | "--state"
                | "--label-prefix"
                | "--exclude"
                | "--if-busy"
                | "--top"
                | "--seed"
                | "--optimization-mode"
                | "--set-global"
                | "--set-param"
                | "--set-param-via"
                | "--verilog"
                | "--sdc"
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

pub(crate) fn emit<T: Serialize>(
    json: bool,
    data: &T,
    text: impl FnOnce() -> String,
) -> Result<(), String> {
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

const EDIT_IMAGE_USAGE: &str = "usage: apdt edit-image <src> <dest.png> --op <edit> [--op <edit>]... [--json]\n  edits (applied in order): flip-h flip-v rotate-cw rotate-ccw invert grayscale threshold[:N] brightness:N contrast:N\n    crop:x,y,w,h  resize:WxH|icon|platform  fit:WxH|icon|platform  pixel:x,y,#rrggbb|clear  rect:x,y,w,h,#rrggbb|clear  fill:x,y,#rrggbb|clear[,tol]\n  src may be a PNG, JPEG or Pocket .bin; dest is a PNG (feed it to convert-image)";

fn run_edit_image(args: &[String], json: bool) -> Result<(), String> {
    let pos = positionals(args);
    let src = pos.first().copied().ok_or(EDIT_IMAGE_USAGE)?;
    let dest = pos.get(1).copied().ok_or(EDIT_IMAGE_USAGE)?;
    let ops: Vec<String> = values(args, "--op")
        .into_iter()
        .map(str::to_string)
        .collect();
    let res = apdt_core::image_edit::edit_image(Path::new(src), Path::new(dest), &ops)
        .map_err(|e| e.to_string())?;
    emit(json, &res, || {
        format!(
            "wrote {dest} ({}x{}) after {}",
            res.width,
            res.height,
            res.ops_applied.join(", ")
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

fn parse_native_dims(raw: &str) -> Result<(usize, usize), String> {
    let (w, h) = raw
        .trim()
        .split_once(['x', 'X'])
        .ok_or_else(|| format!("invalid --native '{raw}' (expected WxH like 400x360)"))?;
    let width: usize = w
        .trim()
        .parse()
        .map_err(|_| format!("invalid --native width '{w}'"))?;
    let height: usize = h
        .trim()
        .parse()
        .map_err(|_| format!("invalid --native height '{h}'"))?;
    if !(16..=4096).contains(&width) || !(16..=4096).contains(&height) {
        return Err(format!(
            "--native dimensions {width}x{height} must be between 16 and 4096"
        ));
    }
    Ok((width, height))
}

fn run_report_code(args: &[String], json: bool) -> Result<(), String> {
    let grep = value(args, "--grep");
    let rows = flag(args, "--rows") || flag(args, "--table") || grep.is_some();
    // Rows are listed (text) or filtered (JSON); a report is trimmed to the matches when grepping.
    let finish = |report: &mut taud::TaudReport| -> String {
        let counts = grep.map(|g| report.filter_rows(g));
        let mut out = report.rows_table();
        if let Some((kept, total)) = counts {
            out.push_str(&format!("\n{kept} of {total} rows match"));
        }
        out
    };
    if let Some(text) = value(args, "--text") {
        let mut r = taud::parse_text(text).map_err(|e| e.to_string())?;
        let summary = format!("{} · {} · {} tests", r.profile, r.verdict, r.tests.len());
        let hint = row_hint(&r);
        if json {
            if let Some(g) = grep {
                r.filter_rows(g);
            }
            return emit(json, &r, String::new);
        }
        let table = rows.then(|| finish(&mut r));
        return emit(json, &r, || match table {
            Some(t) => t,
            None => format!("{summary}{hint}"),
        });
    }
    if let Some(code) = value(args, "--code") {
        let sc = taud::parse_short_code(code).map_err(|e| e.to_string())?;
        return emit(json, &sc, || {
            format!(
                "{} · {} · bitstream {}",
                sc.check.profile, sc.check.verdict, sc.bitstream
            )
        });
    }
    let pos = positionals(args);
    let img = pos.first().copied().ok_or(
        "usage: apdt report-code <image.png|jpg> [--native WxH] [--rows|--table] [--grep <text>] | --text 'TAUD1:...' | --code 'XXXXXX-...'",
    )?;
    let native = value(args, "--native").map(parse_native_dims).transpose()?;
    let opts = tpg::DecodeOptions {
        native,
        ..tpg::DecodeOptions::default()
    };
    let mut decoded =
        tpg::decode_report_code_file(Path::new(img), &opts).map_err(|e| e.to_string())?;
    let hint = decoded
        .taud_report
        .as_ref()
        .map(row_hint)
        .unwrap_or_default();
    if json && let (Some(g), Some(r)) = (grep, decoded.taud_report.as_mut()) {
        r.filter_rows(g);
    }
    let table = if rows && !json {
        decoded.taud_report.as_mut().map(&finish)
    } else {
        None
    };
    emit(json, &decoded, || {
        if let Some(t) = table {
            return t;
        }
        let mut line = format!(
            "tier {} · {}x{} · {} bytes",
            decoded.tier.as_str(),
            decoded.width,
            decoded.height,
            decoded.bytes_len
        );
        if let Some(ref tau) = decoded.taud_report {
            line.push_str(&format!(
                " · {} · {} ({} tests){hint}",
                tau.profile,
                tau.verdict,
                tau.tests.len()
            ));
        }
        if let Some(ref meta) = decoded.pocket_meta {
            line.push_str(&format!(
                " · {}.{} {}",
                meta.author, meta.core, meta.version
            ));
        }
        line
    })
}

/// Tells a plain `report-code` run that rows exist (they sit in `entries`, not in the summary).
fn row_hint(r: &taud::TaudReport) -> String {
    let n = r.entries.info_rows.len() + r.entries.track_info.len();
    if n == 0 {
        String::new()
    } else {
        format!(" · {n} info rows (--rows lists them, --grep <text> filters)")
    }
}

fn run_settings(args: &[String], json: bool) -> Result<(), String> {
    let pos = positionals(args);
    let path = pos
        .first()
        .copied()
        .ok_or("usage: apdt settings <interact_persist.json> [--mode settings|check_summary]")?;
    if let Some(mode) = value(args, "--mode") {
        let res = mcp::invoke_tool_json(
            "pocket_read_persisted_settings",
            &json!({ "path": path, "mode": mode }),
            None,
        )
        .map_err(|e| e.to_string())?;
        return emit(json, &res, || {
            if mode == "check_summary" {
                format!(
                    "{} · {}",
                    res["profile"].as_str().unwrap_or_default(),
                    res["verdict"].as_str().unwrap_or_default()
                )
            } else {
                format!("{} saved settings", res["count"].as_u64().unwrap_or(0))
            }
        });
    }
    #[derive(Serialize)]
    struct Out {
        settings: Vec<diag::PersistedSetting>,
        check_summary: Option<diag::CheckSummary>,
    }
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

pub(crate) fn run_role(args: &[String], json_out: bool) -> Result<(), String> {
    let pos = positionals(args);
    let card = pos
        .first()
        .copied()
        .ok_or("usage: apdt role <card-root> [real|test]")?;
    let mut payload = json!({ "card_root": card });
    let setting = pos.get(1).copied().is_some_and(|new_role| {
        payload["set_role"] = json!(new_role);
        true
    });
    let res =
        mcp::invoke_tool_json("pocket_card_role", &payload, None).map_err(|e| e.to_string())?;
    let role_str = res["role"].as_str().unwrap_or("real");
    emit(json_out, &res, || {
        if setting {
            format!("card role set to {role_str}")
        } else {
            role_str.to_string()
        }
    })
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

fn http_agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(10)))
        .timeout_global(Some(Duration::from_secs(20)))
        .build()
        .new_agent()
}

fn github_post_json(url: &str, token: Option<&str>, payload: Value) -> Result<Value, String> {
    let raw = serde_json::to_vec(&payload).map_err(|e| e.to_string())?;
    let mut req = http_agent()
        .post(url)
        .header("User-Agent", "analogue-pocket-dev-tools/0.1")
        .header("Accept", "application/json")
        .header("Content-Type", "application/json");
    if let Some(tok) = token.filter(|s| !s.is_empty()) {
        req = req
            .header("Accept", "application/vnd.github+json")
            .header("X-GitHub-Api-Version", "2022-11-28")
            .header("Authorization", &format!("Bearer {tok}"));
    }
    let mut resp = req
        .send(&raw)
        .map_err(|e| format!("GitHub request failed: {e}"))?;
    let body = resp
        .body_mut()
        .read_to_string()
        .map_err(|e| e.to_string())?;
    serde_json::from_str(&body).map_err(|e| e.to_string())
}

fn github_get_user(token: &str) -> Result<(String, String, String), String> {
    let mut resp = http_agent()
        .get("https://api.github.com/user")
        .header("User-Agent", "analogue-pocket-dev-tools/0.1")
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .header("Authorization", &format!("Bearer {token}"))
        .call()
        .map_err(|e| format!("GitHub user lookup failed: {e}"))?;
    let body = resp
        .body_mut()
        .read_to_string()
        .map_err(|e| e.to_string())?;
    let v: Value = serde_json::from_str(&body).map_err(|e| e.to_string())?;
    let login = v
        .get("login")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or("GitHub user lookup missing login")?
        .to_string();
    let name = v
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or(&login)
        .to_string();
    let avatar = v
        .get("avatar_url")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    Ok((login, name, avatar))
}

fn tau_err(code: ErrorCode, msg: impl Into<String>) -> TauError {
    TauError {
        code,
        message: msg.into(),
    }
}

fn submit_openfpga_core_from_host(
    draft: &openfpga_submit::SubmissionDraft,
) -> Result<Value, TauError> {
    let (title, body) = openfpga_submit::format_new_core_issue(draft)?;
    let cfg_dir = github_oauth::default_config_dir();
    if let Some(saved) = github_oauth::read_stored_auth(&cfg_dir) {
        let v = github_post_json(
            &format!(
                "https://api.github.com/repos/{}/issues",
                openfpga_submit::LIBRARY_REPO
            ),
            Some(&saved.token),
            json!({ "title": title, "body": body }),
        )
        .map_err(|e| tau_err(ErrorCode::Io, e))?;
        let html_url = v["html_url"].as_str().unwrap_or_default().to_string();
        if html_url.is_empty() {
            return Err(tau_err(
                ErrorCode::Io,
                "GitHub did not return an issue URL; verify OAuth token has public_repo scope.",
            ));
        }
        return Ok(json!({
            "issue_number": v["number"].as_u64().unwrap_or(0),
            "html_url": html_url,
            "title": title,
            "submitted_as": saved.login,
        }));
    }

    let ok = Command::new("gh")
        .args(["auth", "status"])
        .output()
        .is_ok_and(|o| o.status.success());
    if ok {
        let out = Command::new("gh")
            .args([
                "issue",
                "create",
                "--repo",
                openfpga_submit::LIBRARY_REPO,
                "--title",
                &title,
                "--body",
                &body,
            ])
            .output()
            .map_err(|e| tau_err(ErrorCode::Io, format!("gh failed: {e}")))?;
        if !out.status.success() {
            let msg = String::from_utf8_lossy(&out.stderr).trim().to_string();
            return Err(tau_err(
                ErrorCode::Io,
                format!("gh issue create failed: {msg}"),
            ));
        }
        let html_url = String::from_utf8_lossy(&out.stdout).trim().to_string();
        let issue_number = html_url
            .rsplit('/')
            .next()
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(0);
        return Ok(json!({
            "issue_number": issue_number,
            "html_url": html_url,
            "title": title,
            "submitted_as": "gh_cli",
        }));
    }

    Err(tau_err(
        ErrorCode::InstallRefused,
        "No linked GitHub account found. Run `apdt auth login` or connect GitHub inside the desktop app first.",
    ))
}

fn open_browser(url: &str) {
    #[cfg(target_os = "macos")]
    let _ = Command::new("open").arg(url).status();
    #[cfg(target_os = "windows")]
    let _ = Command::new("cmd").args(["/C", "start", "", url]).status();
    #[cfg(all(unix, not(target_os = "macos")))]
    let _ = Command::new("xdg-open").arg(url).status();
}

fn run_auth(args: &[String], json: bool) -> Result<(), String> {
    if wants_help(args) {
        println!(
            "usage:\n  apdt auth [status] [--client-id <id>] [--json]\n  apdt auth login [--client-id <id>] [--save-client-id] [--json]\n  apdt auth logout [--json]"
        );
        return Ok(());
    }
    let sub = positionals(args).first().copied().unwrap_or("status");
    let cfg_dir = github_oauth::default_config_dir();
    match sub {
        "status" => {
            #[derive(Serialize)]
            struct AuthStatusOut {
                connected: bool,
                login: String,
                method: String,
                oauth_configured: bool,
                oauth_client_id_hint: String,
                oauth_source: github_oauth::OAuthClientIdSource,
                config_dir: String,
            }
            let auth = github_oauth::read_stored_auth(&cfg_dir);
            let env_val = env::var(github_oauth::ENV_OAUTH_CLIENT_ID).ok();
            let saved_cfg = github_oauth::read_oauth_config(&cfg_dir);
            let resolved = github_oauth::resolve_client_id(
                None,
                env_val.as_deref(),
                saved_cfg.as_ref().map(|c| c.client_id.as_str()),
                option_env!("APDT_GITHUB_OAUTH_CLIENT_ID"),
            );
            let out = AuthStatusOut {
                connected: auth.is_some(),
                login: auth.as_ref().map_or_else(String::new, |a| a.login.clone()),
                method: auth
                    .as_ref()
                    .map_or_else(|| "none".into(), |a| a.method.clone()),
                oauth_configured: resolved.is_some(),
                oauth_client_id_hint: resolved
                    .as_ref()
                    .map_or_else(String::new, |r| github_oauth::mask_client_id(&r.client_id)),
                oauth_source: resolved
                    .map_or(github_oauth::OAuthClientIdSource::None, |r| r.source),
                config_dir: cfg_dir.display().to_string(),
            };
            emit(json, &out, || {
                if out.connected {
                    format!(
                        "Linked as @{} ({}) · OAuth Client ID: {}",
                        out.login,
                        out.method,
                        if out.oauth_configured {
                            &out.oauth_client_id_hint
                        } else {
                            "not set"
                        }
                    )
                } else {
                    format!(
                        "Not signed in · OAuth Client ID: {} ({})",
                        if out.oauth_configured {
                            &out.oauth_client_id_hint
                        } else {
                            "not set"
                        },
                        out.config_dir
                    )
                }
            })
        }
        "login" => {
            let explicit = value(args, "--client-id");
            if let Some(cid) = explicit
                && flag(args, "--save-client-id")
            {
                let clean = github_oauth::validate_client_id(cid).map_err(|e| e.to_string())?;
                github_oauth::write_oauth_config(
                    &cfg_dir,
                    Some(&github_oauth::OAuthConfig { client_id: clean }),
                )
                .map_err(|e| e.to_string())?;
            }
            let env_val = env::var(github_oauth::ENV_OAUTH_CLIENT_ID).ok();
            let saved_cfg = github_oauth::read_oauth_config(&cfg_dir);
            let resolved = github_oauth::resolve_client_id(
                explicit,
                env_val.as_deref(),
                saved_cfg.as_ref().map(|c| c.client_id.as_str()),
                option_env!("APDT_GITHUB_OAUTH_CLIENT_ID"),
            )
            .ok_or(
                "No GitHub OAuth Client ID configured. Pass `--client-id <id> --save-client-id` or set APDT_GITHUB_OAUTH_CLIENT_ID.",
            )?;
            let clean_cid =
                github_oauth::validate_client_id(&resolved.client_id).map_err(|e| e.to_string())?;
            let code_val = github_post_json(
                github_oauth::DEVICE_CODE_URL,
                None,
                json!({ "client_id": clean_cid, "scope": github_oauth::DEFAULT_SCOPE }),
            )?;
            let start =
                github_oauth::parse_device_code_response(&code_val).map_err(|e| e.to_string())?;
            eprintln!(
                "Open {} and enter code: {}",
                start.verification_uri, start.user_code
            );
            open_browser(&start.verification_uri);

            let mut wait_secs = start.interval.max(3);
            let mut remaining = i64::try_from(start.expires_in).unwrap_or(900);
            while remaining > 0 {
                thread::sleep(Duration::from_secs(wait_secs));
                remaining -= i64::try_from(wait_secs).unwrap_or(5);
                let poll_val = github_post_json(
                    github_oauth::ACCESS_TOKEN_URL,
                    None,
                    json!({
                        "client_id": clean_cid,
                        "device_code": start.device_code,
                        "grant_type": "urn:ietf:params:oauth:grant-type:device_code",
                    }),
                )?;
                match github_oauth::parse_device_poll_response(&poll_val, wait_secs) {
                    github_oauth::DevicePollOutcome::Pending { interval } => {
                        wait_secs = interval;
                    }
                    github_oauth::DevicePollOutcome::SlowDown { interval } => {
                        wait_secs = interval;
                    }
                    github_oauth::DevicePollOutcome::Error { code, message } => {
                        return Err(format!("OAuth error ({code}): {message}"));
                    }
                    github_oauth::DevicePollOutcome::Authorized { access_token, .. } => {
                        let (login, name, avatar_url) = github_get_user(&access_token)?;
                        let auth = github_oauth::StoredGitHubAuth {
                            token: access_token,
                            method: "device_oauth".into(),
                            login: login.clone(),
                            name,
                            avatar_url,
                        };
                        github_oauth::write_stored_auth(&cfg_dir, &auth)
                            .map_err(|e| e.to_string())?;
                        let redacted = json!({
                            "connected": true,
                            "method": auth.method,
                            "login": auth.login,
                            "name": auth.name,
                            "avatar_url": auth.avatar_url,
                        });
                        return emit(json, &redacted, || {
                            format!("Signed in to GitHub as @{login}")
                        });
                    }
                }
            }
            Err("GitHub Device Flow timed out before authorization completed.".into())
        }
        "logout" => {
            github_oauth::clear_stored_auth(&cfg_dir).map_err(|e| e.to_string())?;
            emit(json, &json!({ "connected": false }), || "Signed out".into())
        }
        other => Err(format!(
            "unknown auth subcommand '{other}' (expected status, login, logout)"
        )),
    }
}

fn resolve_cli_github_token() -> Option<String> {
    let cfg_dir = github_oauth::default_config_dir();
    if let Some(saved) = github_oauth::read_stored_auth(&cfg_dir)
        && !saved.token.trim().is_empty()
    {
        return Some(saved.token);
    }
    if let Ok(out) = Command::new("gh").args(["auth", "token"]).output()
        && out.status.success()
    {
        let tok = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if !tok.is_empty() {
            return Some(tok);
        }
    }
    None
}

struct CliSkillGitHub {
    token: Option<String>,
}

impl SkillGitHubApi for CliSkillGitHub {
    fn get_json(&self, url: &str) -> Result<Value, TauError> {
        let mut req = http_agent()
            .get(url)
            .header("User-Agent", "analogue-pocket-dev-tools/0.1")
            .header("Accept", "application/vnd.github+json")
            .header("X-GitHub-Api-Version", "2022-11-28");
        if let Some(tok) = self.token.as_deref().filter(|s| !s.is_empty()) {
            req = req.header("Authorization", &format!("Bearer {tok}"));
        }
        let mut resp = req
            .call()
            .map_err(|e| tau_err(ErrorCode::Io, format!("GitHub request failed: {e}")))?;
        let body = resp
            .body_mut()
            .read_to_string()
            .map_err(|e| tau_err(ErrorCode::Io, e.to_string()))?;
        serde_json::from_str(&body).map_err(|e| tau_err(ErrorCode::Json, e.to_string()))
    }

    fn post_json(&self, url: &str, payload: Value) -> Result<Value, TauError> {
        github_post_json(url, self.token.as_deref(), payload).map_err(|e| tau_err(ErrorCode::Io, e))
    }

    fn put_json(&self, url: &str, payload: Value) -> Result<Value, TauError> {
        let tok = self
            .token
            .as_deref()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                tau_err(
                    ErrorCode::InstallRefused,
                    "No linked GitHub account found. Run `apdt auth login` or connect GitHub inside the desktop app first.",
                )
            })?;
        let raw =
            serde_json::to_vec(&payload).map_err(|e| tau_err(ErrorCode::Json, e.to_string()))?;
        let mut resp = http_agent()
            .put(url)
            .header("User-Agent", "analogue-pocket-dev-tools/0.1")
            .header("Accept", "application/vnd.github+json")
            .header("X-GitHub-Api-Version", "2022-11-28")
            .header("Authorization", &format!("Bearer {tok}"))
            .header("Content-Type", "application/json")
            .send(&raw)
            .map_err(|e| tau_err(ErrorCode::Io, format!("GitHub PUT failed: {e}")))?;
        let body = resp
            .body_mut()
            .read_to_string()
            .map_err(|e| tau_err(ErrorCode::Io, e.to_string()))?;
        serde_json::from_str(&body).map_err(|e| tau_err(ErrorCode::Json, e.to_string()))
    }

    fn download_bytes(&self, url: &str) -> Result<Vec<u8>, TauError> {
        let mut req = http_agent()
            .get(url)
            .header("User-Agent", "analogue-pocket-dev-tools/0.1");
        if let Some(tok) = self.token.as_deref().filter(|s| !s.is_empty()) {
            req = req.header("Authorization", &format!("Bearer {tok}"));
        }
        let mut resp = req
            .call()
            .map_err(|e| tau_err(ErrorCode::Io, format!("Download failed: {e}")))?;
        let mut buf = Vec::new();
        resp.body_mut()
            .as_reader()
            .take(32 << 20)
            .read_to_end(&mut buf)
            .map_err(|e| tau_err(ErrorCode::Io, e.to_string()))?;
        Ok(buf)
    }
}

pub(crate) fn cli_mcp_callbacks() -> McpCallbacks {
    McpCallbacks {
        submit_openfpga_core: Some(Box::new(submit_openfpga_core_from_host)),
        sync_skill: Some(Box::new(|force: bool, check_only: bool| {
            let root = skill_kb::default_skill_root();
            let api = CliSkillGitHub {
                token: resolve_cli_github_token(),
            };
            let outcome = skill_kb::sync_from_github(&root, &api, force, check_only)?;
            serde_json::to_value(outcome).map_err(|e| tau_err(ErrorCode::Json, e.to_string()))
        })),
        submit_skill_pr: Some(Box::new(|id: &str| {
            let token = resolve_cli_github_token().ok_or_else(|| {
                tau_err(
                    ErrorCode::InstallRefused,
                    "No linked GitHub account found. Run `apdt auth login` or connect GitHub inside the desktop app first.",
                )
            })?;
            let root = skill_kb::default_skill_root();
            let api = CliSkillGitHub { token: Some(token) };
            let outcome = skill_kb::submit_learning_pr(&root, &api, id)?;
            serde_json::to_value(outcome).map_err(|e| tau_err(ErrorCode::Json, e.to_string()))
        })),
        skill_root: None,
    }
}

fn mcp_help() {
    println!(
        "apdt mcp: start the Model Context Protocol server\n\
         \n\
         Usage: apdt mcp [--http] [--port <u16>] [--host <addr>] [--lan] [--token <secret>]\n\
         \n\
         With no flags it serves JSON-RPC over stdin/stdout (what MCP clients launch).\n\
         \n\
         Options:\n\
           --http             Serve Streamable HTTP (+ /skill/* and /health) instead of stdio\n\
           --port <u16>       HTTP listen port (default 41737; 0 picks a free port)\n\
           --host <addr>      HTTP bind address (default 127.0.0.1)\n\
           --lan              Bind 0.0.0.0 and require a Bearer token (generated unless given)\n\
           --token <secret>   Require 'Authorization: Bearer <secret>' (or set APDT_MCP_TOKEN)\n\
           -h, --help         Show this help and exit\n"
    );
}

fn run_mcp(args: &[String]) -> Result<(), String> {
    if flag(args, "--help") || flag(args, "-h") {
        mcp_help();
        return Ok(());
    }
    let callbacks = cli_mcp_callbacks();
    if flag(args, "--http") {
        let host = if flag(args, "--lan") {
            "0.0.0.0".to_string()
        } else {
            value(args, "--host").unwrap_or("127.0.0.1").to_string()
        };
        let port = match value(args, "--port") {
            Some(raw) => raw
                .parse::<u16>()
                .map_err(|_| format!("invalid --port '{raw}'"))?,
            None => mcp_http::DEFAULT_PORT,
        };
        let auth_token = value(args, "--token").map(str::to_string).or_else(|| {
            env::var("APDT_MCP_TOKEN")
                .ok()
                .filter(|s| !s.trim().is_empty())
        });
        let server = McpHttpServer::start(
            McpHttpConfig {
                host,
                port,
                auth_token,
            },
            Some(std::sync::Arc::new(callbacks)),
        )
        .map_err(|e| e.to_string())?;
        let snap = server.snapshot();
        eprintln!(
            "apdt MCP HTTP server listening on {} (health: http://{}:{}/health)",
            snap.url, snap.host, snap.port
        );
        if snap.auth_required
            && let Some(tok) = snap.auth_token.as_deref()
        {
            eprintln!("Authorization required: Bearer {tok}");
        }
        loop {
            thread::sleep(Duration::from_secs(3600));
        }
    }
    let stdin = io::stdin();
    let stdout = io::stdout();
    mcp::serve_stdio(stdin.lock(), stdout.lock(), Some(&callbacks)).map_err(|e| e.to_string())
}

fn run_reverse_rbf(args: &[String], json: bool) -> Result<(), String> {
    let pos = positionals(args);
    let src = pos
        .first()
        .copied()
        .ok_or("usage: apdt reverse-rbf <src.rbf> <dest.rbf_r> [--known-hash <sha256>]")?;
    let dest = pos.get(1).copied().ok_or("missing <dest.rbf_r> path")?;
    let known: Vec<String> = values(args, "--known-hash")
        .into_iter()
        .map(str::to_string)
        .collect();
    let raw = builder::read_raw_bitstream(Path::new(src), &known).map_err(|e| e.to_string())?;
    let rev = builder::reverse_bits(&raw);
    if let Some(parent) = Path::new(dest).parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    fs::write(dest, &rev).map_err(|e| e.to_string())?;
    let out = json!({
        "src": src,
        "dest": dest,
        "bytes": rev.len(),
        "raw_sha256": builder::sha256(&raw),
        "converted_sha256": builder::sha256(&rev),
    });
    emit(json, &out, || format!("wrote {dest} ({} bytes)", rev.len()))
}

fn run_scaffold(args: &[String], json: bool) -> Result<(), String> {
    let pos = positionals(args);
    let dest = pos
        .first()
        .copied()
        .ok_or("usage: apdt scaffold <dest-dir-or-zip> --author <A> --shortname <S> --platform <ID> [--rbf <file>]")?;
    let spec = package_editor::ScaffoldSpec {
        author: value(args, "--author")
            .ok_or("missing --author")?
            .to_string(),
        shortname: value(args, "--shortname")
            .ok_or("missing --shortname")?
            .to_string(),
        platform_id: value(args, "--platform")
            .ok_or("missing --platform")?
            .to_string(),
        version: value(args, "--version").unwrap_or("0.1.0").to_string(),
        description: value(args, "--description").unwrap_or("").to_string(),
        rbf_path: value(args, "--rbf").map(str::to_string),
        icon_path: value(args, "--icon").map(str::to_string),
        banner_path: value(args, "--banner").map(str::to_string),
        ..package_editor::ScaffoldSpec::default()
    };
    let res =
        package_editor::scaffold_package(&spec, Path::new(dest)).map_err(|e| e.to_string())?;
    emit(json, &res, || {
        format!(
            "scaffolded {} -> {} ({} errors, {} warnings)",
            res.core_id, res.zip, res.lint.errors, res.lint.warnings
        )
    })
}

pub(crate) fn parse_opt_usize(args: &[String], key: &str) -> Result<Option<usize>, String> {
    let Some(raw) = value(args, key) else {
        return Ok(None);
    };
    let n = raw
        .trim()
        .parse::<usize>()
        .map_err(|_| format!("invalid {key} '{raw}' (expected non-negative integer)"))?;
    Ok(Some(n))
}

fn run_quartus_report(args: &[String], json: bool) -> Result<(), String> {
    if wants_help(args) {
        println!(
            "usage: apdt quartus-report [<dir>] [--map-rpt <file>] [--fit-rpt <file>] [--sta-rpt <file>] [--summary] [--ram-warnings] [--all-ram-warnings] [--max-unconstrained N] [--max-warnings N] [--max-ram-blocks N] [--no-clocks] [--json]"
        );
        return Ok(());
    }
    let pos = positionals(args);
    let dir = pos.first().copied().map(str::to_string);
    let map_rpt = value(args, "--map-rpt").map(str::to_string);
    let fit_rpt = value(args, "--fit-rpt").map(str::to_string);
    let sta_rpt = value(args, "--sta-rpt").map(str::to_string);
    if dir.is_none() && map_rpt.is_none() && fit_rpt.is_none() && sta_rpt.is_none() {
        return Err(
            "usage: apdt quartus-report [<dir>] [--map-rpt <file>] [--fit-rpt <file>] [--sta-rpt <file>] [--summary] [--ram-warnings] [--all-ram-warnings] [--max-unconstrained N] [--max-warnings N] [--max-ram-blocks N] [--no-clocks] [--json]"
                .into(),
        );
    }
    let show_all_ram = flag(args, "--all-ram-warnings");
    let show_ram_warnings = flag(args, "--ram-warnings") || show_all_ram;
    let input = QuartusReportInput {
        dir,
        map_rpt,
        fit_rpt,
        sta_rpt,
        summary: flag(args, "--summary"),
        max_unconstrained: parse_opt_usize(args, "--max-unconstrained")?,
        max_warnings: parse_opt_usize(args, "--max-warnings")?,
        max_ram_blocks: parse_opt_usize(args, "--max-ram-blocks")?,
        include_clocks: if flag(args, "--no-clocks") {
            Some(false)
        } else {
            None
        },
        include_ram_warnings: if show_ram_warnings { Some(true) } else { None },
        include_all_ram_warnings: if show_all_ram { Some(true) } else { None },
    };
    let res = quartus_report::analyze(&input).map_err(|e| e.to_string())?;
    emit(json, &res, || {
        let alms = res
            .resources
            .alms_used
            .map_or_else(|| "?".into(), |u| u.to_string());
        let m10k = res
            .resources
            .m10k_used
            .map_or_else(|| "?".into(), |u| u.to_string());
        let dsp = res
            .resources
            .dsp_used
            .map_or_else(|| "?".into(), |u| u.to_string());
        let setup = res.timing.worst_setup_slack_ns.map_or_else(
            || "?".into(),
            |v| match res.timing.worst_setup_corner.as_deref() {
                Some(cn) => format!("{v:.3} ns ({cn})"),
                None => format!("{v:.3} ns"),
            },
        );
        let hold = res.timing.worst_hold_slack_ns.map_or_else(
            || "?".into(),
            |v| match res.timing.worst_hold_corner.as_deref() {
                Some(cn) => format!("{v:.3} ns ({cn})"),
                None => format!("{v:.3} ns"),
            },
        );
        let regs_part = res
            .resources
            .registers_used
            .map(|r| format!(" · Regs: {r}"))
            .unwrap_or_default();
        let mlab_part = res
            .resources
            .mlab_bits_used
            .filter(|&m| m > 0)
            .map(|m| format!(" · MLAB: {m} bits"))
            .unwrap_or_default();
        let mut out = format!(
            "ALMs: {alms}{regs_part} · M10K: {m10k} ({} RAM blocks){mlab_part} · DSP: {dsp} · setup: {setup} · hold: {hold} · timing_met: {} · unconstrained: {} · ram_warnings: {}",
            res.ram_blocks_total,
            res.timing.timing_met,
            res.timing.unconstrained_paths_total,
            res.ram_warnings_total
        );
        if show_ram_warnings {
            if !res.ram_warning_groups.is_empty() {
                for g in &res.ram_warning_groups {
                    out.push_str(&format!("\n{} (x{})", g.message_id, g.count));
                    for ex in &g.examples {
                        out.push_str(&format!("\n  {ex}"));
                    }
                    if g.count > g.examples.len() {
                        out.push_str(&format!(
                            "\n  ... (+{} more; pass --all-ram-warnings to expand)",
                            g.count - g.examples.len()
                        ));
                    }
                }
            } else if !res.ram_warnings.is_empty() {
                for w in &res.ram_warnings {
                    out.push('\n');
                    out.push_str(w);
                }
            }
            if res.ram_noise_suppressed > 0 {
                out.push_str(&format!(
                    "\n({} benign / 'synthesized away' message(s) suppressed; pass --all-ram-warnings to include them)",
                    res.ram_noise_suppressed
                ));
            }
        }
        out
    })
}

fn run_quartus_compare(args: &[String], json: bool) -> Result<(), String> {
    if wants_help(args) {
        println!(
            "usage: apdt quartus-compare <baseline-dir> <candidate-dir> [--entries] [--max-ram-diffs N] [--include-unchanged-rams] [--json]"
        );
        return Ok(());
    }
    let pos = positionals(args);
    let baseline_dir = pos.first().copied().ok_or(
        "usage: apdt quartus-compare <baseline-dir> <candidate-dir> [--entries] [--max-ram-diffs N] [--include-unchanged-rams] [--json]",
    )?;
    let candidate_dir = pos.get(1).copied().ok_or("missing <candidate-dir> path")?;
    let show_entries = flag(args, "--entries");
    let include_unchanged = flag(args, "--include-unchanged-rams");
    let res = quartus_report::compare(&QuartusCompareInput {
        baseline: QuartusReportInput {
            dir: Some(baseline_dir.to_string()),
            ..Default::default()
        },
        candidate: QuartusReportInput {
            dir: Some(candidate_dir.to_string()),
            ..Default::default()
        },
        max_ram_diffs: parse_opt_usize(args, "--max-ram-diffs")?,
        include_unchanged_rams: include_unchanged,
    })
    .map_err(|e| e.to_string())?;
    emit(json, &res, || {
        let mut out = if res.highlights.is_empty() {
            "No resource, timing, or RAM deltas detected.".to_string()
        } else {
            res.highlights.join("\n")
        };
        if show_entries {
            let entries = &res.ram_diffs.entries;
            if entries.is_empty() {
                out.push_str(
                    "\nRAM entries: none (pass --include-unchanged-rams to list unchanged blocks)",
                );
            } else {
                out.push_str(&format!(
                    "\nRAM entries ({}/{}):",
                    entries.len(),
                    res.ram_diffs.entries_total
                ));
                for e in entries {
                    let sym = match e.status.as_str() {
                        "added" => "+",
                        "removed" => "-",
                        "changed" => "~",
                        "renamed" => "->",
                        _ => "=",
                    };
                    let type_str = match (&e.baseline_type, &e.candidate_type) {
                        (Some(bt), Some(ct)) if bt != ct => format!("{bt} -> {ct}"),
                        (_, Some(ct)) => ct.clone(),
                        (Some(bt), None) => bt.clone(),
                        (None, None) => "AUTO".into(),
                    };
                    let m10k_str = if e.status == "renamed" {
                        format!("{} M10K", e.candidate_m10k.unwrap_or(0))
                    } else {
                        match (e.baseline_m10k, e.candidate_m10k) {
                            (Some(bm), Some(cm)) if bm != cm => {
                                format!("{:+} M10K ({bm} -> {cm})", e.delta_m10k)
                            }
                            _ => format!("{:+} M10K", e.delta_m10k),
                        }
                    };
                    let bits_str = if e.status == "added" || e.status == "renamed" {
                        e.candidate_memory_bits
                            .map(|b| format!(" ({b} bits)"))
                            .unwrap_or_default()
                    } else if e.status == "removed" {
                        e.baseline_memory_bits
                            .map(|b| format!(" (-{b} bits)"))
                            .unwrap_or_default()
                    } else {
                        match e.delta_memory_bits {
                            Some(db) if db != 0 => format!(" ({db:+} bits)"),
                            _ => String::new(),
                        }
                    };
                    out.push_str(&format!(
                        "\n  {sym} [{}] {} · {type_str} · {m10k_str}{bits_str}",
                        e.status, e.name
                    ));
                }
                if res.ram_diffs.entries_truncated && res.ram_diffs.entries_total > entries.len() {
                    out.push_str(&format!(
                        "\n  ... (+{} more; pass --max-ram-diffs N to expand)",
                        res.ram_diffs.entries_total - entries.len()
                    ));
                }
            }
        }
        out
    })
}

fn help() {
    println!(
        "apdt — Analogue Pocket Dev Tools CLI & MCP Server (1:1 MCP parity)\n\
         \n\
         Commands:\n\
           tools [--json]                         List all 49 MCP tools and their mapped CLI commands\n\
           call <tool> [<json>|--args-file <p>]   Invoke any MCP tool directly by name with JSON arguments\n\
           mcp [--http] [--port N] [--lan]        Start Model Context Protocol server (stdio or HTTP)\n\
           auth <status|login|logout> [--client-id ID] [--save-client-id] [--json]\n\
           build <plan|run|list> ... [--json]     Plan core build, build core .zip, or list build series\n\
           scaffold <dest-dir|zip> --author A --shortname S --platform P [--rbf file] [--json]\n\
           package <open|edit> ... [--json]       Inspect or patch an existing core .zip, folder, or card core\n\
           reverse-rbf <src.rbf> <dest.rbf_r> [--known-hash sha256] [--json]\n\
           verify-bitstream <source> [<target.rbf_r> | --card root --core-id id] [--json]\n\
           convert-image <src> <dest.bin> [--slot icon|platform] [--fit contain|cover|stretch] [--json]\n\
           edit-image <src> <dest.png> --op <edit>... [--json]   (pixel edits: flip, rotate, invert, crop, resize, fit, fill ...)\n\
           decode-bin <src.bin> <dest.png> [--json]\n\
           lint <package.zip|core-dir> [--json]\n\
           quartus-report [<dir>] [--map-rpt p] [--fit-rpt p] [--sta-rpt p] [--summary] [--ram-warnings] [--all-ram-warnings] [--json]\n\
           quartus-compare <baseline-dir> <candidate-dir> [--entries] [--max-ram-diffs N] [--include-unchanged-rams] [--json]\n\
           jtag <probe|flash> ... [--json]        USB Blaster on the Quartus VM: probe the chain (Pocket IDCODE), flash a .sof\n\
           quartus-fit <config|start|status|history|cancel|start-now|pause|resume|reorder|adopt|events|watch|wait|pull|run> ... [--json]\n\
           card <list|check|install-plan|install|eject|role> ... [--json]\n\
           check-card <card-root> [--core-id id] [--only-issues] [--json]\n\
           report-code <image.png|jpg> [--native WxH] [--rows|--table] [--grep <text>] | --text 'TAUD1:...' | --code 'XXXXXX-...' [--json]\n\
           settings <interact_persist.json> [--mode settings|check_summary] [--json]\n\
           screenshots <card-root> [--json]\n\
           role <card-root> [real|test] [--json]\n\
           diag <card-root> [dest-dir] [--limit N] [--json]\n\
           validate-submit <owner/repo> [--title NAME] [--asset-filter REGEX] [--content-path PATH] [--json]\n\
           submit <owner/repo> [--title NAME] [--asset-filter REGEX] [--content-path PATH] --confirm [--json]\n\
           skill <list|status|sync|search|read|learn|queue|validate|queue-remove|submit-pr> ... [--json]\n\
           --version | -V | version [--json]    Print apdt CLI version and build info\n\
         \n\
         Tip: run `apdt <command> --help` for subcommand usage and flags (e.g. `apdt quartus-fit --help`)."
    );
}

fn dispatch() -> Result<(), String> {
    let raw: Vec<String> = env::args().skip(1).collect();
    if raw.is_empty() || raw[0] == "--help" || raw[0] == "-h" || raw[0] == "help" {
        help();
        return Ok(());
    }
    if matches!(raw[0].as_str(), "--version" | "-V" | "version") {
        let ver = env!("CARGO_PKG_VERSION");
        let sha = option_env!("APDT_GIT_SHA").unwrap_or("unknown");
        let build_time = option_env!("APDT_BUILD_TIME").unwrap_or("unknown");
        let json = flag(&raw[1..], "--json");
        return emit(
            json,
            &json!({
                "name": "apdt",
                "version": ver,
                "git_sha": sha,
                "commit": sha,
                "build_time": build_time,
            }),
            || {
                if sha != "unknown" && !sha.is_empty() {
                    format!("apdt {ver} ({sha}, built {build_time})")
                } else {
                    format!("apdt {ver} (built {build_time})")
                }
            },
        );
    }
    let cmd = raw[0].as_str();
    let rest = &raw[1..];
    let json = flag(rest, "--json");
    match cmd {
        "tools" => parity::run_tools(json),
        "call" => parity::run_call(rest, json),
        "mcp" => run_mcp(rest),
        "auth" => run_auth(rest, json),
        "build" => parity::run_build(rest, json),
        "scaffold" => run_scaffold(rest, json),
        "package" => parity::run_package(rest, json),
        "reverse-rbf" => run_reverse_rbf(rest, json),
        "verify-bitstream" => parity::run_verify_bitstream(rest, json),
        "convert-image" => run_convert_image(rest, json),
        "edit-image" => run_edit_image(rest, json),
        "decode-bin" => run_decode_bin(rest, json),
        "lint" => run_lint(rest, json),
        "card" => parity::run_card(rest, json),
        "check-card" => parity::run_check_card_parity(rest, json),
        "quartus-report" => run_quartus_report(rest, json),
        "quartus-compare" => run_quartus_compare(rest, json),
        "quartus-fit" => parity::run_quartus_fit(rest, json),
        "jtag" => parity::run_jtag(rest, json),
        "report-code" => run_report_code(rest, json),
        "settings" => run_settings(rest, json),
        "screenshots" => run_screenshots(rest, json),
        "role" => run_role(rest, json),
        "diag" => run_diag(rest, json),
        "validate-submit" => run_validate_submit(rest, json),
        "submit" => parity::run_submit(rest, json),
        "skill" => parity::run_skill(rest, json),
        other => Err(format!("unknown command '{other}' (run `apdt --help`)")),
    }
}

/// Leading apdt error code (`E42: ...` -> `E42`), when the message carries one.
fn leading_error_code(msg: &str) -> Option<&str> {
    let (head, _) = msg.split_once(": ")?;
    let digits = head.strip_prefix('E')?;
    (!digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())).then_some(head)
}

fn main() -> ExitCode {
    let want_json = env::args().skip(1).any(|a| a == "--json");
    match dispatch() {
        Ok(()) => ExitCode::SUCCESS,
        Err(msg) => {
            // `quartus-fit wait/run` set a documented exit code (see `apdt quartus-fit --help`);
            // every other failure keeps exit 1.
            let (exit, quiet_json) = parity::exit_override().unwrap_or((1, false));
            if want_json {
                if !quiet_json {
                    let mut payload = json!({
                        "ok": false,
                        "error": msg,
                        "exit_code": exit,
                    });
                    if let Some(code) = leading_error_code(&msg) {
                        payload["code"] = json!(code);
                    }
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&payload)
                            .unwrap_or_else(|_| payload.to_string())
                    );
                }
            } else {
                eprintln!("error: {msg}");
            }
            ExitCode::from(u8::try_from(exit).unwrap_or(1))
        }
    }
}
