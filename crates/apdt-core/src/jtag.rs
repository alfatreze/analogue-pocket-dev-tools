//! `apdt jtag probe|flash`: JTAG access to a USB Blaster attached to the Quartus VM, over the SSH
//! connection `quartus-fit config` already stores. `probe` lists the cables and chain devices
//! (`jtagconfig`) and looks for the Pocket's Cyclone V IDCODE; `flash` uploads a `.sof` and
//! programs it with `quartus_pgm`. Nothing is installed on the VM.

use crate::{
    ErrorCode, TauError,
    quartus_fit::{
        SshTransport, build_quartus_path_snippet, conn_from_cfg_and_overrides, expand_remote_tilde,
        read_vm_config, shell_quote, validate_remote_path,
    },
    tcc_guard,
};
use std::{fs, path::Path};

/// IDCODE of the Analogue Pocket's Cyclone V (5CEBA4F23C8).
pub const POCKET_IDCODE: &str = "02B050DD";
const MAX_SOF_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct JtagDevice {
    pub idcode: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct JtagCable {
    pub name: String,
    pub devices: Vec<JtagDevice>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct JtagProbeInput {
    pub host: Option<String>,
    pub port: Option<u16>,
    pub identity_file: Option<String>,
    /// IDCODE to look for (8 hex digits); default [`POCKET_IDCODE`].
    pub idcode: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct JtagProbeResult {
    pub host: String,
    pub cable_found: bool,
    pub cables: Vec<JtagCable>,
    pub expected_idcode: String,
    /// The expected IDCODE is on one of the chains.
    pub device_found: bool,
    /// Cable whose chain holds the expected device.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub device_cable: Option<String>,
    pub message: String,
    pub raw_tail: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct JtagFlashInput {
    pub host: Option<String>,
    pub port: Option<u16>,
    pub identity_file: Option<String>,
    /// Local `.sof` file to program.
    pub sof: String,
    /// Cable name as `jtagconfig` prints it; default: the cable holding the expected device.
    pub cable: Option<String>,
    pub idcode: Option<String>,
    /// Program even when the expected IDCODE is not on the chain.
    pub skip_idcode_check: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct JtagFlashResult {
    pub host: String,
    pub cable: String,
    pub sof: String,
    pub idcode_checked: bool,
    pub exit_code: i32,
    pub success: bool,
    pub output_tail: Vec<String>,
}

fn norm_idcode(raw: Option<&str>) -> Result<String, TauError> {
    let s = raw
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(POCKET_IDCODE)
        .trim_start_matches("0x")
        .trim_start_matches("0X")
        .to_ascii_uppercase();
    if s.len() != 8 || !s.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(TauError::e(
            ErrorCode::InvalidPathReference,
            format!("invalid idcode '{s}' (expected 8 hex digits, e.g. {POCKET_IDCODE})."),
        ));
    }
    Ok(s)
}

/// Parses `jtagconfig` output: `1) USB-Blaster [1-1.2]` cable lines, each followed by
/// `  02B050DD   5CEBA4(.|ES)/5CEFA4` device lines.
pub fn parse_jtagconfig(text: &str) -> Vec<JtagCable> {
    let mut cables: Vec<JtagCable> = Vec::new();
    for line in text.lines() {
        let t = line.trim();
        if let Some((num, rest)) = t.split_once(')')
            && !num.is_empty()
            && num.chars().all(|c| c.is_ascii_digit())
            && !rest.trim().is_empty()
        {
            cables.push(JtagCable {
                name: rest.trim().to_string(),
                devices: Vec::new(),
            });
            continue;
        }
        let Some(cable) = cables.last_mut() else {
            continue;
        };
        let mut it = t.splitn(2, char::is_whitespace);
        let first = it.next().unwrap_or("");
        if first.len() == 8 && first.chars().all(|c| c.is_ascii_hexdigit()) {
            cable.devices.push(JtagDevice {
                idcode: first.to_ascii_uppercase(),
                name: it.next().unwrap_or("").trim().to_string(),
            });
        }
    }
    cables
}

fn tail_lines(text: &str, n: usize) -> Vec<String> {
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    lines[lines.len().saturating_sub(n)..]
        .iter()
        .map(|s| s.to_string())
        .collect()
}

fn probe_script(quartus_bin_dir: Option<&str>) -> String {
    format!(
        "{}\n\
         if ! command -v jtagconfig >/dev/null 2>&1; then echo '---APDT_JTAG_MISSING---'; exit 0; fi\n\
         echo '---APDT_JTAG_START---'\n\
         if command -v timeout >/dev/null 2>&1; then timeout 25 jtagconfig 2>&1; else jtagconfig 2>&1; fi\n\
         echo '---APDT_JTAG_END---'\n",
        build_quartus_path_snippet(quartus_bin_dir)
    )
}

fn probe_with<T: SshTransport>(
    transport: &T,
    conn: &crate::quartus_fit::SshConn,
    quartus_bin_dir: Option<&str>,
    idcode: &str,
) -> Result<JtagProbeResult, TauError> {
    let out = transport.run_ssh(conn, &probe_script(quartus_bin_dir))?;
    if out.status != 0 {
        return Err(TauError::e(
            ErrorCode::Io,
            format!(
                "jtag probe over ssh to {} failed: {}",
                conn.host,
                out.stderr.trim()
            ),
        ));
    }
    if out.stdout.contains("---APDT_JTAG_MISSING---") {
        return Err(TauError::e(
            ErrorCode::NotFound,
            format!(
                "jtagconfig was not found on {} (set the Quartus bin directory with `apdt quartus-fit config --quartus-bin <dir>`).",
                conn.host
            ),
        ));
    }
    let body: String = out
        .stdout
        .split("---APDT_JTAG_START---")
        .nth(1)
        .and_then(|s| s.split("---APDT_JTAG_END---").next())
        .unwrap_or("")
        .to_string();
    let cables = parse_jtagconfig(&body);
    let device_cable = cables
        .iter()
        .find(|c| c.devices.iter().any(|d| d.idcode == idcode))
        .map(|c| c.name.clone());
    let message = if cables.is_empty() {
        "no JTAG cable found: check that the USB Blaster is passed through to the VM".to_string()
    } else if let Some(ref c) = device_cable {
        format!("found {idcode} on {c}")
    } else {
        format!(
            "{} cable(s) found, but no device with IDCODE {idcode} (is the Pocket powered and cabled?)",
            cables.len()
        )
    };
    Ok(JtagProbeResult {
        host: conn.host.clone(),
        cable_found: !cables.is_empty(),
        device_found: device_cable.is_some(),
        device_cable,
        cables,
        expected_idcode: idcode.to_string(),
        message,
        raw_tail: tail_lines(&body, 20),
    })
}

pub fn jtag_probe<T: SshTransport>(
    transport: &T,
    cfg_dir: &Path,
    input: &JtagProbeInput,
) -> Result<JtagProbeResult, TauError> {
    let cfg = read_vm_config(cfg_dir)?;
    let conn = conn_from_cfg_and_overrides(
        &cfg,
        input.host.as_deref(),
        input.port,
        input.identity_file.as_deref(),
    )?;
    let idcode = norm_idcode(input.idcode.as_deref())?;
    probe_with(transport, &conn, cfg.quartus_bin_dir.as_deref(), &idcode)
}

fn validate_cable(raw: &str) -> Result<String, TauError> {
    let c = raw.trim();
    if c.is_empty()
        || c.len() > 80
        || !c
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || " ._-[]()#:/".contains(ch))
    {
        return Err(TauError::e(
            ErrorCode::InvalidPathReference,
            format!("invalid cable name '{c}' (use the name `apdt jtag probe` prints)."),
        ));
    }
    Ok(c.to_string())
}

pub fn jtag_flash<T: SshTransport>(
    transport: &T,
    cfg_dir: &Path,
    input: &JtagFlashInput,
) -> Result<JtagFlashResult, TauError> {
    let sof = Path::new(input.sof.trim());
    let is_sof = sof
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("sof"));
    if !is_sof || !sof.is_file() {
        return Err(TauError::e(
            ErrorCode::NotFound,
            format!("'{}' is not an existing .sof file.", sof.display()),
        ));
    }
    tcc_guard::check_path_accessible_default(sof)?;
    let size = fs::metadata(sof)?.len();
    if size == 0 || size > MAX_SOF_BYTES {
        return Err(TauError::e(
            ErrorCode::InvalidPathReference,
            format!("'{}' has an unexpected size ({size} bytes).", sof.display()),
        ));
    }
    let file_name = sof
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default()
        .to_string();
    if !file_name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
    {
        return Err(TauError::e(
            ErrorCode::InvalidPathReference,
            format!("sof file name '{file_name}' may only use letters, digits, '.', '_' and '-'."),
        ));
    }
    let explicit_cable = input.cable.as_deref().map(validate_cable).transpose()?;

    let cfg = read_vm_config(cfg_dir)?;
    let conn = conn_from_cfg_and_overrides(
        &cfg,
        input.host.as_deref(),
        input.port,
        input.identity_file.as_deref(),
    )?;
    let idcode = norm_idcode(input.idcode.as_deref())?;
    let probe = probe_with(transport, &conn, cfg.quartus_bin_dir.as_deref(), &idcode)?;
    if !probe.cable_found {
        return Err(TauError::e(ErrorCode::NotFound, probe.message));
    }
    if !input.skip_idcode_check && !probe.device_found {
        return Err(TauError::e(
            ErrorCode::NotFound,
            format!(
                "{}; nothing was programmed (use --no-idcode-check to program anyway).",
                probe.message
            ),
        ));
    }
    let cable = explicit_cable
        .or(probe.device_cable.clone())
        .or_else(|| probe.cables.first().map(|c| c.name.clone()))
        .unwrap_or_default();

    let mut home_cache = None;
    let base = validate_remote_path(
        cfg.remote_base_dir
            .as_deref()
            .unwrap_or("/tmp/apdt-quartus-builds"),
        "remote_base_dir",
    )?;
    let base = expand_remote_tilde(transport, &conn, &base, &mut home_cache)?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let remote_dir = format!("{}/jtag/{stamp}", base.trim_end_matches('/'));

    let staging = std::env::temp_dir().join(format!("apdt-jtag-{}-{stamp}", std::process::id()));
    fs::create_dir_all(&staging)?;
    // A virus scanner can briefly hold a fresh file open on Windows (os error 32): retry the copy.
    let copy = (0..5)
        .map(|attempt| {
            if attempt > 0 {
                std::thread::sleep(std::time::Duration::from_millis(200));
            }
            fs::copy(sof, staging.join(&file_name))
        })
        .find(|r| r.is_ok())
        .unwrap_or_else(|| fs::copy(sof, staging.join(&file_name)));
    let upload = copy
        .map_err(TauError::from)
        .and_then(|_| transport.rsync_upload(&conn, &staging, &remote_dir, &[]));
    let _ = fs::remove_dir_all(&staging);
    upload?;

    let script = format!(
        "{}\n\
         cd {qdir} || exit 97\n\
         if command -v timeout >/dev/null 2>&1; then PGM=\"timeout 120 quartus_pgm\"; else PGM=quartus_pgm; fi\n\
         $PGM -m jtag -c {qcable} -o {qop} 2>&1\n\
         echo \"APDT_PGM_EXIT=$?\"\n\
         cd / && rm -rf {qdir}\n",
        build_quartus_path_snippet(cfg.quartus_bin_dir.as_deref()),
        qdir = shell_quote(&remote_dir),
        qcable = shell_quote(&cable),
        qop = shell_quote(&format!("p;{file_name}")),
    );
    let out = transport.run_ssh(&conn, &script)?;
    let exit_code = out
        .stdout
        .lines()
        .rev()
        .find_map(|l| l.strip_prefix("APDT_PGM_EXIT="))
        .and_then(|v| v.trim().parse::<i32>().ok())
        .unwrap_or(if out.status == 0 { 1 } else { out.status });
    Ok(JtagFlashResult {
        host: conn.host,
        cable,
        sof: sof.to_string_lossy().into_owned(),
        idcode_checked: !input.skip_idcode_check,
        exit_code,
        success: exit_code == 0,
        output_tail: tail_lines(
            &out.stdout
                .lines()
                .filter(|l| !l.starts_with("APDT_PGM_EXIT="))
                .collect::<Vec<_>>()
                .join("\n"),
            25,
        ),
    })
}
