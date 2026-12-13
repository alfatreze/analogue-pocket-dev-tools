//! Disconnect-proof, `flock`-queued Quartus Prime fit orchestration over SSH
//! for Linux VMs (including UTM) running Intel/Altera Quartus.

use crate::{
    ErrorCode, TauError, github_oauth,
    quartus_capacity::{
        CapacityPolicy, CapacityStatus, HARD_MAX_CONCURRENT, capacity_probe, parse_capacity,
    },
    quartus_report::{
        self, QuartusCompareInput, QuartusCompareSummary, QuartusReportInput, QuartusReportSummary,
    },
    tcc_guard,
};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Write as _,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::Mutex,
    time::{SystemTime, UNIX_EPOCH},
};

pub const VM_CONFIG_FILE: &str = "quartus_vm.json";
pub const DEFAULT_LOCK_FILE: &str = "/tmp/apdt-quartus-fit.lock";
/// Job records live in `/var/tmp`, which survives a VM reboot (unlike `/tmp`); the lock, slots and
/// queue stay in `/tmp`, where a reboot clearing them is the right behaviour.
pub const DEFAULT_JOBS_DIR: &str = "/var/tmp/apdt-quartus-jobs";
pub const DEFAULT_OUTPUT_SUBDIR: &str = "output_files";
const DEFAULT_TAIL_LINES: usize = 40;
const MAX_TAIL_LINES: usize = 500;

pub fn default_sync_excludes() -> Vec<String> {
    vec![
        "output_files".into(),
        "db".into(),
        "incremental_db".into(),
        ".git".into(),
        "simulation".into(),
        "*.sof".into(),
        "*.pof".into(),
        "*.rbf".into(),
        "*.rbf_r".into(),
    ]
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
pub struct QuartusVmConfig {
    pub host: Option<String>,
    pub port: Option<u16>,
    pub identity_file: Option<String>,
    pub remote_base_dir: Option<String>,
    pub quartus_bin_dir: Option<String>,
    pub lock_file: Option<String>,
    pub jobs_dir: Option<String>,
    pub sync_excludes: Vec<String>,
    /// Fixed cap on concurrent fits; unset sizes it from the VM's cores and memory.
    pub max_concurrent: Option<u32>,
    /// Estimated peak memory of one fit, in MB (default 6144).
    pub mem_per_fit_mb: Option<u32>,
    /// Memory kept free for the system, in MB (default: the larger of 1 GB and 10% of RAM).
    pub mem_reserve_mb: Option<u32>,
    /// Cores one fit is assumed to use when sizing the automatic cap (default 2).
    pub cores_per_fit: Option<u32>,
}

impl QuartusVmConfig {
    /// The concurrency limits to hand to the VM with each submitted job.
    pub fn capacity_policy(&self) -> CapacityPolicy {
        CapacityPolicy {
            max_concurrent: self.max_concurrent,
            mem_per_fit_mb: self.mem_per_fit_mb,
            mem_reserve_mb: self.mem_reserve_mb,
            cores_per_fit: self.cores_per_fit,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SshConn {
    pub host: String,
    pub port: Option<u16>,
    pub identity_file: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CmdOut {
    pub status: i32,
    pub stdout: String,
    pub stderr: String,
}

pub trait SshTransport {
    fn run_ssh(&self, conn: &SshConn, remote_script: &str) -> Result<CmdOut, TauError>;
    fn rsync_upload(
        &self,
        conn: &SshConn,
        local_dir: &Path,
        remote_dir: &str,
        excludes: &[String],
    ) -> Result<(), TauError>;
    fn upload_file(
        &self,
        _conn: &SshConn,
        _local_file: &Path,
        _remote_path: &str,
    ) -> Result<(), TauError> {
        Ok(())
    }
    fn pull_outputs(
        &self,
        conn: &SshConn,
        remote_output_dir: &str,
        local_out_dir: &Path,
        include_rbf: bool,
        extra_files: &[String],
    ) -> Result<Vec<String>, TauError>;
    /// Copies the job record (`fit.log`, `meta.env`, `run.sh`, `exit_code`, and
    /// `waiting_on` / `events.ndjson` when present) from `remote_job_dir` into
    /// `local_dir`. Missing files are skipped. Default: nothing to copy.
    fn pull_job_record(
        &self,
        _conn: &SshConn,
        _remote_job_dir: &str,
        _local_dir: &Path,
    ) -> Result<(), TauError> {
        Ok(())
    }
}

/// Report/summary globs every default pull fetches (relative to the output dir).
pub const DEFAULT_PULL_PATTERNS: &[&str] = &[
    "*.map.rpt",
    "*.fit.rpt",
    "*.sta.rpt",
    "*.asm.rpt",
    "*.summary",
    "*.flow.rpt",
    "*.smsg",
    "*.done",
];

/// Job-record files copied into `<out>/_apdt_job/` by `pull`.
pub const JOB_RECORD_FILES: &[&str] = &[
    "fit.log",
    "meta.env",
    "run.sh",
    "exit_code",
    "waiting_on",
    "events.ndjson",
    "macros.txt",
];

/// Local sub-directory (inside the pull output dir) holding the job record + manifest.
pub const JOB_RECORD_DIR: &str = "_apdt_job";

#[derive(Debug, Default, Clone, Copy)]
pub struct SystemSshTransport;

fn build_rsh_cmd(conn: &SshConn) -> String {
    let mut parts = vec![
        "ssh".to_string(),
        "-o".into(),
        "BatchMode=yes".into(),
        "-o".into(),
        "ConnectTimeout=10".into(),
        "-o".into(),
        "ServerAliveInterval=15".into(),
        "-o".into(),
        "ServerAliveCountMax=4".into(),
    ];
    if let Some(port) = conn.port {
        parts.push("-p".into());
        parts.push(port.to_string());
    }
    if let Some(ref id) = conn.identity_file {
        parts.push("-i".into());
        parts.push(shell_quote(id));
    }
    parts.join(" ")
}

fn push_ssh_args(cmd: &mut Command, conn: &SshConn, port_flag: &str) {
    cmd.args([
        "-o",
        "BatchMode=yes",
        "-o",
        "ConnectTimeout=10",
        "-o",
        "ServerAliveInterval=15",
        "-o",
        "ServerAliveCountMax=4",
    ]);
    if let Some(port) = conn.port {
        cmd.arg(port_flag).arg(port.to_string());
    }
    if let Some(ref id) = conn.identity_file {
        cmd.arg("-i").arg(id);
    }
}

fn collect_pulled_files_rec(dir: &Path, out: &mut Vec<String>) {
    if let Ok(rd) = fs::read_dir(dir) {
        for entry in rd.flatten() {
            let p = entry.path();
            if p.is_file() {
                out.push(p.to_string_lossy().into_owned());
            } else if p.is_dir() && entry.file_name() != JOB_RECORD_DIR {
                collect_pulled_files_rec(&p, out);
            }
        }
    }
}

fn collect_all_files_rec(dir: &Path, out: &mut Vec<PathBuf>) {
    if let Ok(rd) = fs::read_dir(dir) {
        for entry in rd.flatten() {
            let p = entry.path();
            if p.is_file() {
                out.push(p);
            } else if p.is_dir() {
                collect_all_files_rec(&p, out);
            }
        }
    }
}

fn collect_pulled_files(local_out_dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    collect_pulled_files_rec(local_out_dir, &mut out);
    out.sort();
    out
}

impl SshTransport for SystemSshTransport {
    fn run_ssh(&self, conn: &SshConn, remote_script: &str) -> Result<CmdOut, TauError> {
        let mut cmd = Command::new("ssh");
        push_ssh_args(&mut cmd, conn, "-p");
        cmd.arg("--")
            .arg(&conn.host)
            .arg("sh")
            .arg("-s")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = cmd
            .spawn()
            .map_err(|e| TauError::e(ErrorCode::Io, format!("failed to launch ssh: {e}")))?;
        if let Some(mut stdin) = child.stdin.take() {
            stdin.write_all(remote_script.as_bytes()).map_err(|e| {
                TauError::e(
                    ErrorCode::Io,
                    format!("failed to send the script to ssh ({}): {e}", conn.host),
                )
            })?;
        }
        let output = child
            .wait_with_output()
            .map_err(|e| TauError::e(ErrorCode::Io, format!("ssh execution failed: {e}")))?;
        Ok(CmdOut {
            status: output.status.code().unwrap_or(1),
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        })
    }

    fn rsync_upload(
        &self,
        conn: &SshConn,
        local_dir: &Path,
        remote_dir: &str,
        excludes: &[String],
    ) -> Result<(), TauError> {
        let mkdir_out = self.run_ssh(conn, &format!("mkdir -p -- {}", shell_quote(remote_dir)))?;
        if mkdir_out.status != 0 {
            return Err(TauError::e(
                ErrorCode::Io,
                format!(
                    "failed to prepare remote directory '{}': {}",
                    remote_dir,
                    mkdir_out.stderr.trim()
                ),
            ));
        }

        let rsh = build_rsh_cmd(conn);
        let src_arg = format!("{}/", local_dir.to_string_lossy().trim_end_matches('/'));
        let dest_arg = format!("{}:{}/", conn.host, remote_dir.trim_end_matches('/'));
        let mut cmd = Command::new("rsync");
        cmd.args(["-az", "--delete", "-e", &rsh]);
        for ex in excludes {
            let trimmed = ex.trim();
            if !trimmed.is_empty() {
                cmd.arg("--exclude").arg(trimmed);
            }
        }
        cmd.arg(&src_arg).arg(&dest_arg);
        let out = cmd.output().map_err(|e| {
            TauError::e(
                ErrorCode::Io,
                format!("failed to invoke rsync for VM upload: {e}"),
            )
        })?;
        if !out.status.success() {
            return Err(TauError::e(
                ErrorCode::Io,
                format!(
                    "rsync upload to {} failed: {}",
                    conn.host,
                    String::from_utf8_lossy(&out.stderr).trim()
                ),
            ));
        }
        Ok(())
    }

    fn upload_file(
        &self,
        conn: &SshConn,
        local_file: &Path,
        remote_path: &str,
    ) -> Result<(), TauError> {
        if let Some((parent, _)) = remote_path.rsplit_once('/')
            && !parent.is_empty()
        {
            let mkdir_out = self.run_ssh(conn, &format!("mkdir -p -- {}", shell_quote(parent)))?;
            if mkdir_out.status != 0 {
                return Err(TauError::e(
                    ErrorCode::Io,
                    format!(
                        "failed to prepare remote directory '{}': {}",
                        parent,
                        mkdir_out.stderr.trim()
                    ),
                ));
            }
        }
        let rsh = build_rsh_cmd(conn);
        let dest_arg = format!("{}:{remote_path}", conn.host);
        let mut rsync = Command::new("rsync");
        rsync
            .args(["-az", "-e", &rsh])
            .arg(local_file.as_os_str())
            .arg(&dest_arg);
        if let Ok(out) = rsync.output()
            && out.status.success()
        {
            return Ok(());
        }
        let mut scp = Command::new("scp");
        push_ssh_args(&mut scp, conn, "-P");
        let scp_out = scp
            .arg(local_file.as_os_str())
            .arg(&dest_arg)
            .output()
            .map_err(|e| TauError::e(ErrorCode::Io, format!("failed to upload file: {e}")))?;
        if !scp_out.status.success() {
            return Err(TauError::e(
                ErrorCode::Io,
                format!(
                    "file upload to {} failed: {}",
                    dest_arg,
                    String::from_utf8_lossy(&scp_out.stderr).trim()
                ),
            ));
        }
        Ok(())
    }

    fn pull_outputs(
        &self,
        conn: &SshConn,
        remote_output_dir: &str,
        local_out_dir: &Path,
        include_rbf: bool,
        extra_files: &[String],
    ) -> Result<Vec<String>, TauError> {
        fs::create_dir_all(local_out_dir)?;
        let rsh = build_rsh_cmd(conn);
        let remote_clean = remote_output_dir.trim_end_matches('/');
        let src_arg = format!("{}:{remote_clean}/", conn.host);
        let mut cmd = Command::new("rsync");
        cmd.args(["-avz", "-e", &rsh]);
        for pat in DEFAULT_PULL_PATTERNS {
            cmd.arg(format!("--include={pat}"));
        }
        if include_rbf {
            cmd.arg("--include=*.rbf");
        }
        let mut parent_dirs = BTreeSet::new();
        for pat in extra_files {
            if pat.contains('/') {
                let mut acc = String::new();
                let parts: Vec<&str> = pat.split('/').collect();
                for dir_seg in parts.iter().take(parts.len().saturating_sub(1)) {
                    if !dir_seg.is_empty() {
                        if !acc.is_empty() {
                            acc.push('/');
                        }
                        acc.push_str(dir_seg);
                        parent_dirs.insert(format!("{acc}/"));
                    }
                }
            }
        }
        for dir_inc in parent_dirs {
            cmd.arg(format!("--include={dir_inc}"));
        }
        for pat in extra_files {
            cmd.arg(format!("--include={pat}"));
        }
        cmd.args(["--exclude=*", &src_arg])
            .arg(local_out_dir.as_os_str());
        let rsync_ok = cmd.output().is_ok_and(|o| o.status.success());
        if !rsync_ok {
            // Fallback to scp per pattern in case rsync is absent on the guest VM.
            let mut patterns: Vec<String> = DEFAULT_PULL_PATTERNS
                .iter()
                .map(|p| (*p).to_string())
                .collect();
            if include_rbf {
                patterns.push("*.rbf".to_string());
            }
            for pat in extra_files {
                patterns.push(pat.clone());
            }
            for pat in patterns {
                let mut scp = Command::new("scp");
                push_ssh_args(&mut scp, conn, "-P");
                scp.arg(format!("{}:{remote_clean}/{pat}", conn.host))
                    .arg(local_out_dir.as_os_str());
                let _ = scp.output();
            }
        }
        Ok(collect_pulled_files(local_out_dir))
    }

    fn pull_job_record(
        &self,
        conn: &SshConn,
        remote_job_dir: &str,
        local_dir: &Path,
    ) -> Result<(), TauError> {
        fs::create_dir_all(local_dir)?;
        let rsh = build_rsh_cmd(conn);
        let remote_clean = remote_job_dir.trim_end_matches('/');
        let mut cmd = Command::new("rsync");
        cmd.args(["-az", "-e", &rsh]);
        for f in JOB_RECORD_FILES {
            cmd.arg(format!("--include={f}"));
        }
        cmd.args(["--exclude=*"])
            .arg(format!("{}:{remote_clean}/", conn.host))
            .arg(local_dir.as_os_str());
        if cmd.output().is_ok_and(|o| o.status.success()) {
            return Ok(());
        }
        for f in JOB_RECORD_FILES {
            let mut scp = Command::new("scp");
            push_ssh_args(&mut scp, conn, "-P");
            let _ = scp
                .arg(format!("{}:{remote_clean}/{f}", conn.host))
                .arg(local_dir.as_os_str())
                .output();
        }
        Ok(())
    }
}

pub fn shell_quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('\'');
    for ch in s.chars() {
        if ch == '\'' {
            out.push_str("'\\''");
        } else {
            out.push(ch);
        }
    }
    out.push('\'');
    out
}

pub fn validate_ssh_host(raw: &str) -> Result<String, TauError> {
    let host = raw.trim();
    if host.is_empty() {
        return Err(TauError::e(
            ErrorCode::InvalidPathReference,
            "SSH host cannot be empty.",
        ));
    }
    if host.starts_with('-') {
        return Err(TauError::e(
            ErrorCode::InvalidPathReference,
            format!("invalid SSH host '{host}': cannot start with '-'."),
        ));
    }
    if host.chars().any(|c| {
        c.is_control()
            || c.is_whitespace()
            || matches!(
                c,
                ';' | '|' | '&' | '$' | '`' | '<' | '>' | '(' | ')' | '{' | '}' | '\'' | '"'
            )
    }) {
        return Err(TauError::e(
            ErrorCode::InvalidPathReference,
            format!("invalid SSH host '{host}': contains disallowed characters."),
        ));
    }
    Ok(host.to_string())
}

pub fn validate_job_id(raw: &str) -> Result<String, TauError> {
    let id = raw.trim();
    if id.is_empty() || id.len() > 96 {
        return Err(TauError::e(
            ErrorCode::InvalidPathReference,
            format!("invalid job_id '{id}' (must be 1..=96 chars)."),
        ));
    }
    if id.starts_with('.')
        || id.starts_with('-')
        || id.contains("..")
        || !id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
    {
        return Err(TauError::e(
            ErrorCode::InvalidPathReference,
            format!("invalid job_id '{id}': allowed characters are [A-Za-z0-9._-]."),
        ));
    }
    Ok(id.to_string())
}

pub fn validate_remote_path(raw: &str, what: &str) -> Result<String, TauError> {
    let p = raw.trim();
    if p.is_empty() || p.chars().any(|c| matches!(c, '\0' | '\r' | '\n')) {
        return Err(TauError::e(
            ErrorCode::InvalidPathReference,
            format!("invalid {what} '{p}'."),
        ));
    }
    Ok(p.to_string())
}

pub fn expand_remote_tilde<T: SshTransport>(
    transport: &T,
    conn: &SshConn,
    raw: &str,
    home_cache: &mut Option<String>,
) -> Result<String, TauError> {
    let trimmed = raw.trim();
    let rest_opt = if trimmed == "~" {
        Some("")
    } else if let Some(rest) = trimmed.strip_prefix("~/") {
        Some(rest)
    } else if trimmed.starts_with('~') {
        return Err(TauError::e(
            ErrorCode::InvalidPathReference,
            format!("invalid remote path '{trimmed}': only '~' and '~/' are supported."),
        ));
    } else {
        None
    };
    let Some(rest) = rest_opt else {
        return Ok(trimmed.to_string());
    };
    let home = if let Some(cached) = home_cache.as_ref() {
        cached.clone()
    } else {
        let out = transport.run_ssh(
            conn,
            "echo '---APDT_HOME_START---'\nprintf '%s\\n' \"$HOME\"\necho '---APDT_HOME_END---'\n",
        )?;
        if out.status != 0 {
            return Err(TauError::e(
                ErrorCode::Io,
                format!(
                    "could not resolve remote $HOME on {}: {}",
                    conn.host,
                    out.stderr.trim()
                ),
            ));
        }
        let resolved = extract_section(&out.stdout, "HOME")
            .into_iter()
            .map(|s| s.trim().to_string())
            .find(|s| !s.is_empty())
            .filter(|s| s.starts_with('/'))
            .ok_or_else(|| {
                TauError::e(
                    ErrorCode::Io,
                    format!("could not resolve remote $HOME on {}.", conn.host),
                )
            })?;
        *home_cache = Some(resolved.clone());
        resolved
    };
    let rest_clean = rest.trim_start_matches('/');
    if rest_clean.is_empty() {
        Ok(home)
    } else {
        Ok(format!("{}/{rest_clean}", home.trim_end_matches('/')))
    }
}

pub fn validate_project_name(raw: &str, what: &str) -> Result<String, TauError> {
    let p = raw.trim();
    if p.is_empty()
        || p.chars().any(|c| {
            c.is_control()
                || c.is_whitespace()
                || matches!(
                    c,
                    ';' | '|' | '&' | '$' | '`' | '<' | '>' | '(' | ')' | '{' | '}' | '\'' | '"'
                )
        })
    {
        return Err(TauError::e(
            ErrorCode::InvalidPathReference,
            format!("invalid {what} '{p}'."),
        ));
    }
    Ok(p.to_string())
}

pub fn validate_seed(seed: u32) -> Result<u32, TauError> {
    if seed == 0 {
        return Err(TauError::e(
            ErrorCode::InvalidPathReference,
            "invalid seed '0': Quartus fitter seed must be >= 1.",
        ));
    }
    Ok(seed)
}

pub fn validate_qsf_value(raw: &str, what: &str) -> Result<String, TauError> {
    let val = raw.trim();
    if val.is_empty()
        || val.chars().any(|c| {
            c.is_control() || matches!(c, '\r' | '\n' | ';' | '$' | '[' | ']' | '`' | '\\' | '"')
        })
    {
        return Err(TauError::e(
            ErrorCode::InvalidPathReference,
            format!("invalid {what} '{val}': contains disallowed characters."),
        ));
    }
    Ok(val.to_string())
}

pub fn validate_global_assignment(raw: &str) -> Result<(String, String), TauError> {
    let Some((k, v)) = raw.split_once('=') else {
        return Err(TauError::e(
            ErrorCode::InvalidPathReference,
            format!("invalid --set-global '{raw}': expected KEY=VALUE."),
        ));
    };
    let key = k.trim();
    if key.is_empty() || !key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return Err(TauError::e(
            ErrorCode::InvalidPathReference,
            format!("invalid QSF global assignment key '{key}': allowed [A-Za-z0-9_]."),
        ));
    }
    let val = validate_qsf_value(v, &format!("QSF global value for '{key}'"))?;
    Ok((key.to_string(), val))
}

pub fn validate_relative_input_path(raw: &str, what: &str) -> Result<String, TauError> {
    let p = raw.trim();
    if p.is_empty()
        || p.starts_with('/')
        || p.chars().any(|c| {
            c.is_control()
                || matches!(
                    c,
                    '\r' | '\n'
                        | ';'
                        | '$'
                        | '['
                        | ']'
                        | '`'
                        | '"'
                        | '\''
                        | '|'
                        | '&'
                        | '<'
                        | '>'
                        | '('
                        | ')'
                        | '{'
                        | '}'
                )
        })
    {
        return Err(TauError::e(
            ErrorCode::InvalidPathReference,
            format!("invalid relative {what} path '{p}'."),
        ));
    }
    if Path::new(p).components().any(|c| {
        matches!(
            c,
            std::path::Component::ParentDir
                | std::path::Component::RootDir
                | std::path::Component::Prefix(_)
        )
    }) {
        return Err(TauError::e(
            ErrorCode::InvalidPathReference,
            format!("invalid {what} path '{p}': '..' and absolute roots are disallowed."),
        ));
    }
    Ok(p.to_string())
}

pub fn validate_qsf_port_pattern(raw: &str) -> Result<String, TauError> {
    let p = raw.trim();
    if p.is_empty()
        || p.len() > 256
        || !p.chars().all(|c| {
            c.is_ascii_alphanumeric()
                || matches!(c, '_' | '*' | '?' | '[' | ']' | '.' | ':' | '/' | '|' | '-')
        })
    {
        return Err(TauError::e(
            ErrorCode::InvalidPathReference,
            format!("invalid virtual_pins_except port pattern '{p}'."),
        ));
    }
    Ok(p.to_string())
}

pub fn validate_pull_glob(raw: &str) -> Result<String, TauError> {
    let p = raw.trim();
    if p.is_empty()
        || p.starts_with('/')
        || p.chars().any(|c| {
            c.is_control()
                || c.is_whitespace()
                || matches!(
                    c,
                    ';' | '|'
                        | '&'
                        | '$'
                        | '`'
                        | '<'
                        | '>'
                        | '('
                        | ')'
                        | '{'
                        | '}'
                        | '\''
                        | '"'
                        | '\\'
                        | '['
                        | ']'
                )
        })
    {
        return Err(TauError::e(
            ErrorCode::InvalidPathReference,
            format!("invalid pull glob/file '{p}'."),
        ));
    }
    if p.split('/').any(|seg| seg == "..") {
        return Err(TauError::e(
            ErrorCode::InvalidPathReference,
            format!("invalid pull glob/file '{p}': '..' is disallowed."),
        ));
    }
    Ok(p.to_string())
}

fn sanitize_slug(raw: &str) -> String {
    let mut s: String = raw
        .trim()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if s.len() > 36 {
        s.truncate(36);
    }
    let trimmed = s.trim_matches(['_', '-']).to_string();
    if trimmed.is_empty() {
        "fit".to_string()
    } else {
        trimmed
    }
}

pub fn vm_config_path(cfg_dir: &Path) -> PathBuf {
    cfg_dir.join(VM_CONFIG_FILE)
}

const MAX_MEM_SETTING_MB: u32 = 4_194_304;

/// Validates one concurrency setting. `0` means "unset" (automatic or default); anything else
/// must lie in `min..=max`.
fn limit_setting(n: u32, min: u32, max: u32, name: &str) -> Result<Option<u32>, TauError> {
    if n == 0 {
        return Ok(None);
    }
    if n < min || n > max {
        return Err(TauError::e(
            ErrorCode::InvalidPathReference,
            format!("{name} must be between {min} and {max} (or 0 to reset), got {n}."),
        ));
    }
    Ok(Some(n))
}

pub fn read_vm_config(cfg_dir: &Path) -> Result<QuartusVmConfig, TauError> {
    let path = vm_config_path(cfg_dir);
    match fs::read_to_string(&path) {
        Ok(text) => serde_json::from_str(&text).map_err(|e| {
            TauError::e(
                ErrorCode::Json,
                format!("corrupt Quartus VM config '{}': {e}", path.display()),
            )
        }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(QuartusVmConfig::default()),
        Err(e) => Err(TauError::e(
            ErrorCode::Io,
            format!(
                "cannot read Quartus VM config '{}': {e} (check permissions or override the directory with APDT_CONFIG_DIR)",
                path.display()
            ),
        )),
    }
}

pub fn write_vm_config(cfg_dir: &Path, cfg: &QuartusVmConfig) -> Result<(), TauError> {
    fs::create_dir_all(cfg_dir).map_err(|e| {
        TauError::e(
            ErrorCode::Io,
            format!(
                "cannot prepare Quartus VM config directory '{}': {e} (check permissions or override with APDT_CONFIG_DIR)",
                cfg_dir.display()
            ),
        )
    })?;
    let path = vm_config_path(cfg_dir);
    let body = serde_json::to_string_pretty(cfg)
        .map_err(|e| TauError::e(ErrorCode::Json, e.to_string()))?;
    fs::write(&path, body).map_err(|e| {
        TauError::e(
            ErrorCode::Io,
            format!(
                "cannot write Quartus VM config '{}': {e} (check permissions or override with APDT_CONFIG_DIR)",
                path.display()
            ),
        )
    })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).map_err(|e| {
            TauError::e(
                ErrorCode::Io,
                format!(
                    "cannot set permissions on Quartus VM config '{}': {e}",
                    path.display()
                ),
            )
        })?;
    }
    Ok(())
}

pub fn resolve_default_config_dir() -> PathBuf {
    github_oauth::default_config_dir()
}

pub fn build_quartus_path_snippet(quartus_bin_dir: Option<&str>) -> String {
    let mut parts = Vec::new();
    if let Some(dir) = quartus_bin_dir.map(str::trim).filter(|s| !s.is_empty()) {
        parts.push(format!("PATH={}:$PATH; export PATH", shell_quote(dir)));
    }
    parts.push(
        "if ! command -v quartus_sh >/dev/null 2>&1; then \
         for qdir in /opt/intelFPGA*/*/quartus/bin \"$HOME\"/intelFPGA*/*/quartus/bin /opt/altera*/*/quartus/bin \"$HOME\"/altera*/*/quartus/bin; do \
           if [ -x \"$qdir/quartus_sh\" ]; then PATH=\"$qdir:$PATH\"; export PATH; break; fi; \
         done; \
       fi".into(),
    );
    parts.join("\n")
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
pub struct VmConfigInput {
    pub host: Option<String>,
    pub port: Option<u16>,
    pub identity_file: Option<String>,
    pub remote_base_dir: Option<String>,
    pub quartus_bin_dir: Option<String>,
    pub lock_file: Option<String>,
    pub jobs_dir: Option<String>,
    pub sync_excludes: Option<Vec<String>>,
    /// `0` clears the cap (automatic sizing).
    pub max_concurrent: Option<u32>,
    /// `0` restores the default estimate.
    pub mem_per_fit_mb: Option<u32>,
    /// `0` restores the default reserve.
    pub mem_reserve_mb: Option<u32>,
    /// `0` restores the default.
    pub cores_per_fit: Option<u32>,
    pub clear: bool,
    pub test: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct VmProbeResult {
    pub reachable: bool,
    pub uname: Option<String>,
    pub has_flock: bool,
    pub has_rsync: bool,
    pub quartus_sh_path: Option<String>,
    pub quartus_version: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct VmConfigResult {
    pub config_path: String,
    pub config: QuartusVmConfig,
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Option::is_none"))]
    pub probe: Option<VmProbeResult>,
}

pub(crate) fn conn_from_cfg_and_overrides(
    cfg: &QuartusVmConfig,
    host_override: Option<&str>,
    port_override: Option<u16>,
    identity_override: Option<&str>,
) -> Result<SshConn, TauError> {
    let raw_host = host_override
        .or(cfg.host.as_deref())
        .ok_or_else(|| {
            TauError::e(
                ErrorCode::InvalidPathReference,
                "No Quartus VM SSH host configured. Run `apdt quartus-fit config --host user@vm` or pass `host`.",
            )
        })?;
    let host = validate_ssh_host(raw_host)?;
    let port = port_override.or(cfg.port);
    let identity_file = identity_override
        .or(cfg.identity_file.as_deref())
        .map(|p| validate_remote_path(p, "identity_file"))
        .transpose()?;
    Ok(SshConn {
        host,
        port,
        identity_file,
    })
}

pub fn probe_vm<T: SshTransport>(
    transport: &T,
    conn: &SshConn,
    quartus_bin_dir: Option<&str>,
) -> Result<VmProbeResult, TauError> {
    let qpath = build_quartus_path_snippet(quartus_bin_dir);
    let script = format!(
        "{qpath}\n\
         echo \"UNAME=$(uname -srm 2>/dev/null || echo unknown)\"\n\
         if command -v flock >/dev/null 2>&1; then echo \"FLOCK=1\"; else echo \"FLOCK=0\"; fi\n\
         if command -v rsync >/dev/null 2>&1; then echo \"RSYNC=1\"; else echo \"RSYNC=0\"; fi\n\
         QSH=$(command -v quartus_sh 2>/dev/null || true)\n\
         echo \"QSH=$QSH\"\n\
         if [ -n \"$QSH\" ]; then QVER=$($QSH --version 2>/dev/null | awk 'NR==1{{first=$0}} /^[Vv]ersion /{{print; found=1; exit}} END{{if(!found && first) print first}}'); echo \"QVER=$QVER\"; fi\n"
    );
    let out = match transport.run_ssh(conn, &script) {
        Ok(o) => o,
        Err(e) => {
            return Ok(VmProbeResult {
                reachable: false,
                error: Some(e.message),
                ..Default::default()
            });
        }
    };
    if out.status != 0 {
        return Ok(VmProbeResult {
            reachable: false,
            error: Some(format!("SSH exited {}: {}", out.status, out.stderr.trim())),
            ..Default::default()
        });
    }
    let mut res = VmProbeResult {
        reachable: true,
        ..Default::default()
    };
    for line in out.stdout.lines() {
        if let Some(v) = line.strip_prefix("UNAME=") {
            res.uname = Some(v.trim().to_string());
        } else if let Some(v) = line.strip_prefix("FLOCK=") {
            res.has_flock = v.trim() == "1";
        } else if let Some(v) = line.strip_prefix("RSYNC=") {
            res.has_rsync = v.trim() == "1";
        } else if let Some(v) = line.strip_prefix("QSH=") {
            let t = v.trim();
            if !t.is_empty() {
                res.quartus_sh_path = Some(t.to_string());
            }
        } else if let Some(v) = line.strip_prefix("QVER=") {
            let t = v.trim();
            if !t.is_empty() {
                res.quartus_version = Some(t.to_string());
            }
        }
    }
    Ok(res)
}

pub fn configure_vm<T: SshTransport>(
    transport: &T,
    cfg_dir: &Path,
    input: &VmConfigInput,
) -> Result<VmConfigResult, TauError> {
    if input.clear {
        let p = vm_config_path(cfg_dir);
        let _ = fs::remove_file(&p);
        return Ok(VmConfigResult {
            config_path: p.to_string_lossy().into_owned(),
            config: QuartusVmConfig::default(),
            probe: None,
        });
    }

    let mut cfg = read_vm_config(cfg_dir)?;
    let mut dirty = false;

    if let Some(ref h) = input.host {
        cfg.host = Some(validate_ssh_host(h)?);
        dirty = true;
    }
    if let Some(p) = input.port {
        cfg.port = Some(p);
        dirty = true;
    }
    if let Some(ref id) = input.identity_file {
        cfg.identity_file = Some(validate_remote_path(id, "identity_file")?);
        dirty = true;
    }
    if let Some(ref rb) = input.remote_base_dir {
        cfg.remote_base_dir = Some(validate_remote_path(rb, "remote_base_dir")?);
        dirty = true;
    }
    if let Some(ref qb) = input.quartus_bin_dir {
        cfg.quartus_bin_dir = Some(validate_remote_path(qb, "quartus_bin_dir")?);
        dirty = true;
    }
    if let Some(ref lf) = input.lock_file {
        cfg.lock_file = Some(validate_remote_path(lf, "lock_file")?);
        dirty = true;
    }
    if let Some(ref jd) = input.jobs_dir {
        cfg.jobs_dir = Some(validate_remote_path(jd, "jobs_dir")?);
        dirty = true;
    }
    if let Some(ref ex) = input.sync_excludes {
        cfg.sync_excludes = ex.clone();
        dirty = true;
    }
    if let Some(n) = input.max_concurrent {
        cfg.max_concurrent = limit_setting(n, 1, HARD_MAX_CONCURRENT, "max_concurrent")?;
        dirty = true;
    }
    if let Some(n) = input.mem_per_fit_mb {
        cfg.mem_per_fit_mb = limit_setting(n, 256, MAX_MEM_SETTING_MB, "mem_per_fit_mb")?;
        dirty = true;
    }
    if let Some(n) = input.mem_reserve_mb {
        cfg.mem_reserve_mb = limit_setting(n, 256, MAX_MEM_SETTING_MB, "mem_reserve_mb")?;
        dirty = true;
    }
    if let Some(n) = input.cores_per_fit {
        cfg.cores_per_fit = limit_setting(n, 1, 64, "cores_per_fit")?;
        dirty = true;
    }

    if dirty {
        write_vm_config(cfg_dir, &cfg)?;
    }

    let probe = if input.test {
        let conn = conn_from_cfg_and_overrides(&cfg, None, None, None)?;
        Some(probe_vm(transport, &conn, cfg.quartus_bin_dir.as_deref())?)
    } else {
        None
    };

    Ok(VmConfigResult {
        config_path: vm_config_path(cfg_dir).to_string_lossy().into_owned(),
        config: cfg,
        probe,
    })
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
pub struct StartFitInput {
    pub host: Option<String>,
    pub port: Option<u16>,
    pub identity_file: Option<String>,
    pub local_src: Option<String>,
    pub remote_dir: Option<String>,
    pub project: Option<String>,
    pub revision: Option<String>,
    pub command: Option<String>,
    pub label: Option<String>,
    /// Run only Analysis & Synthesis (`quartus_map`) instead of the full compile flow.
    pub map_only: bool,
    /// Module parameter overrides, `[SCOPE:]NAME=VALUE` (see `quartus_param`).
    pub set_params: Vec<String>,
    /// How `set_params` are applied: `qsf` (default) or `source`.
    pub set_param_via: Option<String>,
    pub skip_sync: bool,
    pub extra_excludes: Vec<String>,
    /// Behavior when VM lock or external Quartus process is active: `"queue"` (default) or `"refuse"`.
    pub if_busy: Option<String>,
    /// Inject `set_instance_assignment -name VIRTUAL_PIN ON -to *` into the target `.qsf` before compiling.
    pub virtual_pins: bool,
    /// Port patterns to keep non-virtual (`VIRTUAL_PIN OFF -to <port>`) when `virtual_pins` is true (defaults to `["clk"]`; pass `["none"]` for all-virtual).
    pub virtual_pins_except: Vec<String>,
    /// Override `TOP_LEVEL_ENTITY` (and bootstrap Cyclone V `.qpf`/`.qsf` if absent).
    pub top_entity: Option<String>,
    /// Set `set_global_assignment -name SEED <seed>` before compiling.
    pub seed: Option<u32>,
    /// Set `set_global_assignment -name OPTIMIZATION_MODE "<mode>"` before compiling.
    pub optimization_mode: Option<String>,
    /// Extra `KEY=VALUE` pairs injected as `set_global_assignment -name KEY VALUE` before compiling.
    pub global_assignments: Vec<String>,
    /// Explicit `.v`/`.sv` source files (relative to `remote_dir`) to register in the target `.qsf`.
    pub verilog_files: Vec<String>,
    /// Explicit `.sdc` constraint files (relative to `remote_dir`) to register in the target `.qsf`.
    pub sdc_files: Vec<String>,
    /// Rename IEEE-1364 escaped identifiers (`\foo.bar `) in VM copies of `.v`/`.sv` files before compiling.
    pub sanitize_identifiers: bool,
    /// Local `.mif` file to upload and swap into `db/` before running `quartus_cdb --update_mif && quartus_asm`.
    pub update_mif: Option<String>,
    /// Optional target glob/path relative to project dir for `--update-mif` (defaults to `db/*.ram0_sprom_*.hdl.mif`).
    pub update_mif_target: Option<String>,
    /// Local QSF fragment files (macros/assignments) uploaded and appended to the target `.qsf` before overrides.
    pub qsf_append_files: Vec<String>,
    /// Caller/AI agent identifier (auto-detected from MCP clientInfo or environment when omitted).
    pub agent: Option<String>,
    /// Local project/repo name override (auto-detected from git root or local_src when omitted).
    pub project_name: Option<String>,
    /// Local git branch override (auto-detected from .git/HEAD when omitted).
    pub git_branch: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct StartFitResult {
    pub job_id: String,
    pub state: String,
    pub detached: bool,
    pub host: String,
    pub remote_dir: String,
    pub remote_job_dir: String,
    pub lock_file: String,
    pub command: String,
    pub synced: bool,
    #[cfg_attr(feature = "serde", serde(default))]
    pub vm_busy: bool,
    #[cfg_attr(feature = "serde", serde(default))]
    pub queued_behind: Vec<String>,
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub agent: Option<String>,
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub project_name: Option<String>,
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub git_branch: Option<String>,
    /// Place in line when the VM had no free slot (1 = next to start); absent when it started at once.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub queue_position: Option<u32>,
    /// Capacity of the VM as seen right before the job was queued.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub capacity: Option<CapacityStatus>,
    /// Job id of the oldest running fit this job waits for, when the VM was busy.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub holder_job_id: Option<String>,
}

static JOB_ID_STATE: Mutex<(u64, u64)> = Mutex::new((0, 0));

fn unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn next_job_id(label: &str) -> Result<String, TauError> {
    let ts = unix_secs();
    let slug = sanitize_slug(label);
    let seq = {
        let mut guard = JOB_ID_STATE
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if guard.0 == ts {
            guard.1 += 1;
        } else {
            guard.0 = ts;
            guard.1 = 1;
        }
        guard.1
    };
    let raw = if seq == 1 {
        format!("fit-{ts}-{slug}")
    } else {
        format!("fit-{ts}-{seq}-{slug}")
    };
    validate_job_id(&raw)
}

pub(crate) const QUARTUS_PROC_REGEX: &str = "[q]uartus_(sh|map|fit|sta|asm|syn|eda|cdb|pow|tan)";

/// Shell stage dropped in after every `grep -E QUARTUS_PROC_REGEX`: a finished child that was not
/// reaped shows up in `ps` as `[quartus_map] <defunct>`. It is not running, so it must not count as
/// an external Quartus process, hold the VM busy, or block the queue.
pub(crate) const DEFUNCT_FILTER: &str = "grep -v '[<]defunct[^a-z]*$'";

fn format_qsf_assignment_arg(val: &str) -> String {
    if val.chars().any(char::is_whitespace) {
        format!("\"{val}\"")
    } else {
        val.to_string()
    }
}

pub fn build_sanitize_identifiers_snippet(verilog_files: &[String]) -> String {
    let quoted_files = verilog_files
        .iter()
        .map(|f| shell_quote(f))
        .collect::<Vec<_>>()
        .join(" ");
    let args_suffix = if quoted_files.is_empty() {
        String::new()
    } else {
        format!(" {quoted_files}")
    };
    r#"if command -v python3 >/dev/null 2>&1; then
python3 -__ARGS_SUFFIX__ <<'__APDT_SAN_PY__'
import os, re, sys
KW = {
    'always','always_comb','always_ff','always_latch','and','assign','automatic','begin',
    'bit','buf','bufif0','bufif1','byte','case','casex','casez','cell','chandle','class',
    'clocking','cmos','config','const','constraint','context','continue','cover',
    'covergroup','coverpoint','cross','deassign','default','defparam','design','disable',
    'dist','do','edge','else','end','endcase','endclass','endclocking','endconfig',
    'endfunction','endgenerate','endgroup','endinterface','endmodule','endpackage',
    'endprimitive','endprogram','endproperty','endspecify','endsequence','endtable',
    'endtask','enum','event','eventually','expect','export','extends','extern','final',
    'first_match','for','force','foreach','forever','fork','forkjoin','function','generate',
    'genvar','global','highz0','highz1','if','iff','ifnone','ignore_bins','illegal_bins',
    'implements','implies','import','incdir','include','initial','inout','input','inside',
    'instance','int','integer','interface','intersect','join','join_any','join_none',
    'large','let','liblist','library','local','localparam','logic','longint','macromodule',
    'matches','medium','modport','module','nand','negedge','new','nexttime','nmos','nor',
    'noshowcancelled','not','notif0','notif1','null','or','output','package','packed',
    'parameter','pmos','posedge','primitive','priority','program','property','protected',
    'pull0','pull1','pulldown','pullup','pulsestyle_ondetect','pulsestyle_onevent',
    'pure','rand','randc','randcase','randsequence','rcmos','real','realtime','ref','reg',
    'reject_on','release','repeat','restrict','return','rnmos','rpmos','rtran','rtranif0',
    'rtranif1','s_always','s_eventually','s_nexttime','s_until','s_until_with','scalared',
    'sequence','shortint','shortreal','showcancelled','signed','small','soft','solve',
    'specify','specparam','static','string','strong','strong0','strong1','struct',
    'super','supply0','supply1','sync_accept_on','sync_reject_on','table','tagged','task',
    'this','throughout','time','timeprecision','timeunit','tran','tranif0','tranif1',
    'tri','tri0','tri1','triand','trior','trireg','type','typedef','union','unique',
    'unique0','unsigned','until','until_with','untyped','use','uwire','var','vectored',
    'virtual','void','wait','wait_order','wand','weak','weak0','weak1','while',
    'wildcard','wire','with','within','wor','xnor','xor',
}
TOKEN_RE = re.compile(r'//[^\n]*|/\*[\s\S]*?\*/|"(?:\\.|[^"\\])*"|\\([^\s]+)')
def repl(m):
    raw = m.group(1)
    if raw is None:
        return m.group(0)
    s = re.sub(r'[^A-Za-z0-9_]', '_', raw)
    if not s or s[0].isdigit() or s in KW:
        s = 'cl_' + s
    return s
targets = sys.argv[1:]
if not targets:
    targets = []
    skip = {'db', 'incremental_db', 'output_files'}
    for root, dirs, files in os.walk('.'):
        dirs[:] = sorted(d for d in dirs if d not in skip)
        for f in sorted(files):
            if f.endswith('.v') or f.endswith('.sv'):
                targets.append(os.path.join(root, f))
for p in targets:
    if not os.path.isfile(p):
        continue
    with open(p, 'r', encoding='utf-8', errors='surrogateescape') as fh:
        src = fh.read()
    dst = TOKEN_RE.sub(repl, src)
    if dst != src:
        with open(p, 'w', encoding='utf-8', errors='surrogateescape') as fh:
            fh.write(dst)
__APDT_SAN_PY__
elif command -v perl >/dev/null 2>&1; then
perl -__ARGS_SUFFIX__ <<'__APDT_SAN_PL__'
use strict;
use warnings;
use File::Find;
my %kw = map { $_ => 1 } qw(
    always always_comb always_ff always_latch and assign automatic begin
    bit buf bufif0 bufif1 byte case casex casez cell chandle class
    clocking cmos config const constraint context continue cover
    covergroup coverpoint cross deassign default defparam design disable
    dist do edge else end endcase endclass endclocking endconfig
    endfunction endgenerate endgroup endinterface endmodule endpackage
    endprimitive endprogram endproperty endspecify endsequence endtable
    endtask enum event eventually expect export extends extern final
    first_match for force foreach forever fork forkjoin function generate
    genvar global highz0 highz1 if iff ifnone ignore_bins illegal_bins
    implements implies import incdir include initial inout input inside
    instance int integer interface intersect join join_any join_none
    large let liblist library local localparam logic longint macromodule
    matches medium modport module nand negedge new nexttime nmos nor
    noshowcancelled not notif0 notif1 null or output package packed
    parameter pmos posedge primitive priority program property protected
    pull0 pull1 pulldown pullup pulsestyle_ondetect pulsestyle_onevent
    pure rand randc randcase randsequence rcmos real realtime ref reg
    reject_on release repeat restrict return rnmos rpmos rtran rtranif0
    rtranif1 scalared sequence shortint shortreal showcancelled signed small
    soft solve specify specparam static string strong strong0 strong1
    struct super supply0 supply1 table tagged task this throughout time
    timeprecision timeunit tran tranif0 tranif1 tri tri0 tri1 triand trior
    trireg type typedef union unique unique0 unsigned until wait wand
    weak weak0 weak1 while wildcard wire with within wor xnor xor
);
my @targets = @ARGV;
if (!@targets) {
    find({
        preprocess => sub { return grep { !/^(\.|db|incremental_db|output_files)$/ } @_; },
        wanted => sub {
            return unless -f $_ && /\.(?:s?v)\z/;
            push @targets, $File::Find::name;
        },
    }, '.');
    @targets = sort @targets;
}
for my $p (@targets) {
    next unless -f $p;
    local $/;
    open my $in, '<:raw', $p or die "open $p: $!";
    my $src = <$in>;
    close $in;
    my $dst = $src;
    $dst =~ s{(//[^\n]*|/\*[\s\S]*?\*/|"(?:\\.|[^"\\])*")|\\([^\s]+)}{
        if (defined $1) { $1 }
        else {
            my $s = $2;
            $s =~ s/[^A-Za-z0-9_]/_/g;
            $s = 'cl_' . $s if $s eq '' || $s =~ /^[0-9]/ || $kw{$s};
            $s;
        }
    }ge;
    if ($dst ne $src) {
        open my $out, '>:raw', $p or die "write $p: $!";
        print {$out} $dst;
        close $out;
    }
}
__APDT_SAN_PL__
else
  echo 'apdt --sanitize-identifiers requires python3 or perl on the VM.' >&2
  exit 1
fi
"#
    .replace("__ARGS_SUFFIX__", &args_suffix)
}

pub fn build_update_mif_snippet(
    remote_mif_staging: &str,
    target_glob: &str,
    local_label: &str,
) -> String {
    format!(
        "if [ ! -f {qmif} ]; then\n\
           echo 'apdt --update-mif: staged .mif missing on VM' >&2\n\
           exit 1\n\
         fi\n\
         set -- {target_glob}\n\
         if [ \"$#\" -eq 0 ] || {{ [ \"$#\" -eq 1 ] && [ ! -f \"$1\" ]; }}; then\n\
           printf 'apdt --update-mif: no MIF file matching %s in %s\\n' {qglob} \"$(pwd)\" >&2\n\
           ls -1 db/*.mif 2>/dev/null >&2 || true\n\
           APDT_ELSEWHERE=$(find . -maxdepth 4 -path '*/db/*.mif' 2>/dev/null | head -n 5)\n\
           if [ -n \"$APDT_ELSEWHERE\" ]; then\n\
             printf 'apdt --update-mif: MIF files exist deeper under %s; --remote-dir must be the directory holding the .qpf and db/ (or pass --project <subdir>/<name>.qpf):\\n%s\\n' \"$(pwd)\" \"$APDT_ELSEWHERE\" >&2\n\
           fi\n\
           exit 1\n\
         fi\n\
         if [ \"$#\" -gt 1 ]; then\n\
           printf 'apdt --update-mif: multiple MIF files match %s; pass --mif-target <path>:\\n' {qglob} >&2\n\
           printf '  %s\\n' \"$@\" >&2\n\
           exit 1\n\
         fi\n\
         cp {qmif} \"$1\" || exit 1\n\
         printf 'apdt --update-mif: updated %s from %s\\n' \"$1\" {qlabel}\n",
        qmif = shell_quote(remote_mif_staging),
        qglob = shell_quote(target_glob),
        qlabel = shell_quote(local_label),
    )
}

#[allow(clippy::too_many_arguments)]
pub fn build_qsf_prep_snippet(
    project: Option<&str>,
    revision: Option<&str>,
    top_entity: Option<&str>,
    virtual_pins: bool,
    seed: Option<u32>,
    optimization_mode: Option<&str>,
    globals: &[(String, String)],
    verilog_files: &[String],
    sdc_files: &[String],
) -> String {
    build_qsf_prep_snippet_with_except(
        project,
        revision,
        top_entity,
        virtual_pins,
        &[],
        seed,
        optimization_mode,
        globals,
        verilog_files,
        sdc_files,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn build_qsf_prep_snippet_with_except(
    project: Option<&str>,
    revision: Option<&str>,
    top_entity: Option<&str>,
    virtual_pins: bool,
    virtual_pins_except: &[String],
    seed: Option<u32>,
    optimization_mode: Option<&str>,
    globals: &[(String, String)],
    verilog_files: &[String],
    sdc_files: &[String],
) -> String {
    let needs_prep = virtual_pins
        || top_entity.is_some()
        || seed.is_some()
        || optimization_mode.is_some()
        || !globals.is_empty()
        || !verilog_files.is_empty()
        || !sdc_files.is_empty();
    if !needs_prep {
        return String::new();
    }
    let proj_base = project
        .map(|p| {
            p.trim_end_matches(".qpf")
                .trim_end_matches(".qsf")
                .to_string()
        })
        .or_else(|| top_entity.map(str::to_string));
    let qsf_name = revision
        .map(|r| format!("{}.qsf", r.trim_end_matches(".qsf")))
        .or_else(|| proj_base.as_ref().map(|b| format!("{b}.qsf")));
    let qpf_name = proj_base.as_ref().map(|b| format!("{b}.qpf"));

    let mut out = String::new();
    for rel in verilog_files.iter().chain(sdc_files.iter()) {
        out.push_str(&format!(
            "if [ ! -f {qrel} ]; then\n\
             printf 'apdt: missing specified file %s in project directory %s\\n' {qrel} \"$(pwd)\" >&2\n\
             exit 1\n\
             fi\n",
            qrel = shell_quote(rel)
        ));
    }
    if let Some(ref qsf) = qsf_name {
        out.push_str(&format!("APDT_QSF={}\n", shell_quote(qsf)));
    } else {
        out.push_str("APDT_QSF=$(ls -1 *.qsf 2>/dev/null | head -n 1)\n");
    }
    if let (Some(qpf), Some(rev)) = (
        qpf_name.as_ref(),
        revision
            .map(|r| r.trim_end_matches(".qsf"))
            .or(proj_base.as_deref()),
    ) {
        out.push_str(&format!(
            "if [ ! -f {qqpf} ]; then\n\
             printf 'PROJECT_REVISION = \"%s\"\\n' {qrev} > {qqpf}\n\
             fi\n",
            qqpf = shell_quote(qpf),
            qrev = shell_quote(rev),
        ));
    }
    let autodiscover_sources = if verilog_files.is_empty() {
        "APDT_FOUND_V=0\n\
         for vf in *.sv; do [ -f \"$vf\" ] && { printf 'set_global_assignment -name SYSTEMVERILOG_FILE \"%s\"\\n' \"$vf\" >> \"$APDT_QSF\"; APDT_FOUND_V=1; }; done\n\
         for vf in *.v; do [ -f \"$vf\" ] && { printf 'set_global_assignment -name VERILOG_FILE \"%s\"\\n' \"$vf\" >> \"$APDT_QSF\"; APDT_FOUND_V=1; }; done\n\
         if [ \"$APDT_FOUND_V\" -eq 0 ]; then\n\
           find . -maxdepth 3 \\( -path './db' -o -path './incremental_db' -o -path './output_files' \\) -prune -o -type f \\( -name '*.sv' -o -name '*.v' \\) -print | sort | while IFS= read -r vf; do\n\
             vf_clean=${vf#./}\n\
             case \"$vf_clean\" in\n\
               *.sv) printf 'set_global_assignment -name SYSTEMVERILOG_FILE \"%s\"\\n' \"$vf_clean\" >> \"$APDT_QSF\" ;;\n\
               *.v) printf 'set_global_assignment -name VERILOG_FILE \"%s\"\\n' \"$vf_clean\" >> \"$APDT_QSF\" ;;\n\
             esac\n\
           done\n\
         fi\n"
    } else {
        ""
    };
    let autodiscover_sdc = if sdc_files.is_empty() {
        "for sf in *.sdc; do [ -f \"$sf\" ] && printf 'set_global_assignment -name SDC_FILE \"%s\"\\n' \"$sf\" >> \"$APDT_QSF\"; done\n"
    } else {
        ""
    };
    out.push_str(&format!(
        "if [ -n \"$APDT_QSF\" ] && [ ! -f \"$APDT_QSF\" ]; then\n\
         cat > \"$APDT_QSF\" <<'__APDT_QSF_BASE__'\n\
         set_global_assignment -name FAMILY \"Cyclone V\"\n\
         set_global_assignment -name DEVICE 5CEBA4F23C8\n\
         __APDT_QSF_BASE__\n\
         {autodiscover_sources}\
         {autodiscover_sdc}\
         fi\n"
    ));

    let mut override_lines = Vec::new();
    for vf in verilog_files {
        let kind = if vf.to_ascii_lowercase().ends_with(".sv") {
            "SYSTEMVERILOG_FILE"
        } else {
            "VERILOG_FILE"
        };
        override_lines.push(format!("set_global_assignment -name {kind} \"{vf}\""));
    }
    for sf in sdc_files {
        override_lines.push(format!("set_global_assignment -name SDC_FILE \"{sf}\""));
    }
    if let Some(top) = top_entity {
        override_lines.push(format!(
            "set_global_assignment -name TOP_LEVEL_ENTITY {top}"
        ));
    }
    if virtual_pins {
        override_lines.push("set_instance_assignment -name VIRTUAL_PIN ON -to *".to_string());
        let all_none = !virtual_pins_except.is_empty()
            && virtual_pins_except
                .iter()
                .all(|p| p.trim().eq_ignore_ascii_case("none"));
        if !all_none {
            let ports: Vec<&str> = if virtual_pins_except.is_empty() {
                vec!["clk"]
            } else {
                virtual_pins_except
                    .iter()
                    .map(|p| p.trim())
                    .filter(|p| !p.is_empty() && !p.eq_ignore_ascii_case("none"))
                    .collect()
            };
            for port in ports {
                override_lines.push(format!(
                    "set_instance_assignment -name VIRTUAL_PIN OFF -to {}",
                    format_qsf_assignment_arg(port)
                ));
            }
        }
    }
    if let Some(s) = seed {
        override_lines.push(format!("set_global_assignment -name SEED {s}"));
    }
    if let Some(mode) = optimization_mode {
        override_lines.push(format!(
            "set_global_assignment -name OPTIMIZATION_MODE \"{mode}\""
        ));
    }
    for (k, v) in globals {
        override_lines.push(format!(
            "set_global_assignment -name {k} {}",
            format_qsf_assignment_arg(v)
        ));
    }

    if !override_lines.is_empty() {
        let block = override_lines.join("\n");
        out.push_str(&format!(
            "if [ -n \"$APDT_QSF\" ]; then\n\
             if [ -f \"$APDT_QSF\" ]; then\n\
               awk '\n\
                 /^# apdt:overrides:begin$/ {{ skip=1; next }}\n\
                 /^# apdt:overrides:end$/ {{ skip=0; next }}\n\
                 /^# apdt:top_entity$/ {{ getline; next }}\n\
                 /^# apdt:virtual_pins$/ {{ getline; next }}\n\
                 !skip {{ print }}\n\
               ' \"$APDT_QSF\" > \"$APDT_QSF.apdt_tmp\" && mv \"$APDT_QSF.apdt_tmp\" \"$APDT_QSF\"\n\
             fi\n\
             cat >> \"$APDT_QSF\" <<'__APDT_QSF_OVR__'\n\
             # apdt:overrides:begin\n\
             {block}\n\
             # apdt:overrides:end\n\
             __APDT_QSF_OVR__\n\
             fi\n"
        ));
    }
    out
}

pub fn build_qsf_append_snippet(qsf_name: Option<&str>, staged_files: &[String]) -> String {
    if staged_files.is_empty() {
        return String::new();
    }
    let mut out = String::new();
    if let Some(qsf) = qsf_name {
        out.push_str(&format!("APDT_QSF={}\n", shell_quote(qsf)));
    } else {
        out.push_str("APDT_QSF=$(ls -1 *.qsf 2>/dev/null | head -n 1)\n");
    }
    out.push_str(
        "if [ -z \"$APDT_QSF\" ] || [ ! -f \"$APDT_QSF\" ]; then\n\
         printf 'apdt --qsf-append: no .qsf found in %s\\n' \"$(pwd)\" >&2\n\
         exit 1\n\
         fi\n\
         {\n\
         echo '# apdt:qsf_append:begin'\n",
    );
    for staged in staged_files {
        out.push_str(&format!(
            "if [ ! -f {qst} ]; then echo 'apdt --qsf-append: staged file missing on VM' >&2; exit 1; fi\n\
             cat {qst}\n\
             printf '\\n'\n",
            qst = shell_quote(staged),
        ));
    }
    out.push_str(
        "echo '# apdt:qsf_append:end'\n\
         } > \"$JOB_DIR/qsf_append.block\"\n\
         awk -v blk=\"$JOB_DIR/qsf_append.block\" '\n\
           function emit_blk(  line) {\n\
             if (!emitted) {\n\
               while ((getline line < blk) > 0) print line;\n\
               close(blk);\n\
               emitted=1;\n\
             }\n\
           }\n\
           /^# apdt:qsf_append:begin$/ { skip=1; next }\n\
           /^# apdt:qsf_append:end$/ { skip=0; next }\n\
           /^# apdt:overrides:begin$/ { emit_blk(); print; next }\n\
           !skip { print }\n\
           END { emit_blk() }\n\
         ' \"$APDT_QSF\" > \"$APDT_QSF.apdt_tmp\" && mv \"$APDT_QSF.apdt_tmp\" \"$APDT_QSF\"\n",
    );
    out
}

fn sanitize_meta_val(s: &str) -> String {
    s.trim()
        .chars()
        .map(|c| {
            if c == '|' || c == '\t' || c == '\n' || c == '\r' || c == '$' || c == '`' {
                '_'
            } else {
                c
            }
        })
        .collect()
}

pub fn detect_caller_agent(explicit: Option<&str>) -> String {
    if let Some(raw) = explicit.map(str::trim).filter(|s| !s.is_empty()) {
        return crate::mcp::normalize_agent_name(raw);
    }
    if let Some(mcp_agent) = crate::mcp::current_caller_agent()
        && !mcp_agent.is_empty()
    {
        return mcp_agent;
    }
    if let Ok(v) = std::env::var("APDT_AGENT")
        && !v.trim().is_empty()
    {
        return crate::mcp::normalize_agent_name(&v);
    }
    let has_nonempty = |k: &str| std::env::var(k).is_ok_and(|v| !v.trim().is_empty());
    if has_nonempty("CLAUDECODE") || has_nonempty("CLAUDE_CODE_ENTRYPOINT") {
        return "claude-code".to_string();
    }
    if has_nonempty("CODEX_CI") || has_nonempty("CODEX_SANDBOX") || has_nonempty("CODEX_THREAD_ID")
    {
        return "codex".to_string();
    }
    if has_nonempty("GEMINI_CLI") || has_nonempty("GEMINI_CLI_SESSION") {
        return "gemini-cli".to_string();
    }
    if has_nonempty("ANTIGRAVITY_AGENT") || has_nonempty("ANTIGRAVITY_CLI") {
        return "antigravity".to_string();
    }
    if has_nonempty("CURSOR_TRACE_ID") || has_nonempty("CURSOR_AGENT") {
        return "cursor".to_string();
    }
    if has_nonempty("WINDSURF_SESSION") || has_nonempty("CODEIUM_API_KEY") {
        return "windsurf".to_string();
    }
    if let Ok(tp) = std::env::var("TERM_PROGRAM") {
        let norm = crate::mcp::normalize_agent_name(&tp);
        if matches!(
            norm.as_str(),
            "antigravity"
                | "cursor"
                | "windsurf"
                | "vscode"
                | "claude-code"
                | "codex"
                | "gemini-cli"
        ) {
            return norm;
        }
    }
    "cli".to_string()
}

pub fn detect_git_project_and_branch(local_src: Option<&str>) -> (Option<String>, Option<String>) {
    let start_dir: Option<PathBuf> = local_src
        .map(PathBuf::from)
        .filter(|p| p.exists())
        .or_else(|| std::env::current_dir().ok());
    // Canonicalize so a relative path (`.`, `src`) resolves to real folder names
    // while walking up to the repository root.
    let start_dir = start_dir.map(|p| fs::canonicalize(&p).unwrap_or(p));
    let Some(mut cur) = start_dir else {
        return (None, None);
    };
    if cur.is_file()
        && let Some(p) = cur.parent()
    {
        cur = p.to_path_buf();
    }

    let mut depth = 0usize;
    let mut probe = Some(cur.as_path());
    while let Some(dir) = probe {
        let dot_git = dir.join(".git");
        if dot_git.exists() {
            let proj = dir.file_name().and_then(|n| n.to_str()).map(str::to_string);
            let head_path = if dot_git.is_dir() {
                dot_git.join("HEAD")
            } else if let Ok(txt) = fs::read_to_string(&dot_git)
                && let Some(gitdir) = txt.trim().strip_prefix("gitdir:")
            {
                let gp = PathBuf::from(gitdir.trim());
                if gp.is_absolute() {
                    gp.join("HEAD")
                } else {
                    dir.join(gp).join("HEAD")
                }
            } else {
                dot_git.join("HEAD")
            };
            let branch = fs::read_to_string(&head_path).ok().and_then(|head| {
                let t = head.trim();
                if let Some(r) = t.strip_prefix("ref: refs/heads/") {
                    Some(r.to_string())
                } else if let Some(r) = t.strip_prefix("ref: ") {
                    Some(r.to_string())
                } else if t.len() >= 7 {
                    Some(format!("@{}", &t[..7]))
                } else {
                    None
                }
            });
            return (proj, branch);
        }
        depth += 1;
        if depth > 12 {
            break;
        }
        probe = dir.parent();
    }

    let fallback_proj = local_src
        .and_then(|s| Path::new(s).file_name())
        .and_then(|n| n.to_str())
        .map(str::to_string);
    (fallback_proj, None)
}

/// Short (8 char) git hash of the repository containing `local_src` (or the current directory) and
/// whether it has uncommitted or untracked changes under `src/fpga`. `(None, None)` outside git.
pub fn detect_git_commit_and_rtl_dirty(local_src: Option<&str>) -> (Option<String>, Option<bool>) {
    let start = local_src
        .map(PathBuf::from)
        .filter(|p| p.exists())
        .or_else(|| std::env::current_dir().ok());
    let Some(mut dir) = start else {
        return (None, None);
    };
    if dir.is_file()
        && let Some(p) = dir.parent()
    {
        dir = p.to_path_buf();
    }
    let git = |args: &[&str]| -> Option<String> {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(&dir)
            .args(args)
            .output()
            .ok()?;
        out.status
            .success()
            .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
    };
    let Some(top) = git(&["rev-parse", "--show-toplevel"]) else {
        return (None, None);
    };
    let Some(commit) = git(&["rev-parse", "--short=8", "HEAD"]).filter(|c| !c.is_empty()) else {
        return (None, None);
    };
    let dirty = std::process::Command::new("git")
        .arg("-C")
        .arg(&top)
        .args(["status", "--porcelain", "--", "src/fpga"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| !o.stdout.iter().all(u8::is_ascii_whitespace));
    (Some(commit), dirty)
}

/// Shell snippet (run inside the job prep, after every QSF edit) saving the `VERILOG_MACRO` lines of
/// the effective QSF to `$JOB_DIR/macros.txt`, which `pull --manifest` turns into the macro list.
pub fn macros_capture_snippet(qsf_name: Option<&str>) -> String {
    let pick = match qsf_name {
        Some(q) => format!("APDT_MQ={}\n", shell_quote(q)),
        None => "APDT_MQ=$(ls -1 *.qsf 2>/dev/null | head -n 1)\n".to_string(),
    };
    format!(
        "{pick}if [ -n \"$APDT_MQ\" ] && [ -f \"$APDT_MQ\" ]; then grep -h 'VERILOG_MACRO' \"$APDT_MQ\" > \"$JOB_DIR/macros.txt\" 2>/dev/null; else : > \"$JOB_DIR/macros.txt\"; fi\n:\n"
    )
}

/// Bare, sorted, de-duplicated macro names from QSF `VERILOG_MACRO` lines. Quotes are optional,
/// `NAME=VALUE` keeps only `NAME`, and a macro whose value is exactly `0` is dropped.
pub fn parse_macro_names(text: &str) -> Vec<String> {
    let mut names = std::collections::BTreeSet::new();
    for line in text.lines() {
        let t = line.trim();
        if t.starts_with('#') {
            continue;
        }
        let Some(idx) = t.find("VERILOG_MACRO") else {
            continue;
        };
        let rest = t[idx + "VERILOG_MACRO".len()..].trim_start();
        let tok = if let Some(q) = rest.strip_prefix('"') {
            q.split('"').next().unwrap_or("")
        } else {
            rest.split_whitespace().next().unwrap_or("")
        };
        let (name, val) = match tok.split_once('=') {
            Some((n, v)) => (n.trim(), Some(v.trim())),
            None => (tok.trim(), None),
        };
        if name.is_empty() || val == Some("0") {
            continue;
        }
        names.insert(name.to_string());
    }
    names.into_iter().collect()
}

/// Render the `<rbf>.json` sidecar: exactly the seven keys the packager expects, in order, with a
/// 1-space indent and a trailing newline.
pub fn render_rbf_manifest(
    name: &str,
    seed: Option<i64>,
    macros: &[String],
    rbf_sha256: &str,
    append: Option<&str>,
    commit: &str,
    rtl_dirty: bool,
) -> String {
    let j = |v: &str| serde_json::to_string(v).unwrap_or_else(|_| "\"\"".into());
    let list = macros.iter().map(|m| j(m)).collect::<Vec<_>>().join(", ");
    format!(
        "{{\n \"name\": {},\n \"seed\": {},\n \"macros\": [{}],\n \"rbf_sha256\": {},\n \"append\": {},\n \"commit\": {},\n \"rtl_dirty\": {}\n}}\n",
        j(name),
        seed.map_or("null".to_string(), |n| n.to_string()),
        list,
        j(rbf_sha256),
        append.map_or("null".to_string(), j),
        j(commit),
        rtl_dirty
    )
}

#[allow(clippy::too_many_arguments)]
pub fn render_run_script(
    job_id: &str,
    remote_job_dir: &str,
    remote_dir: &str,
    project_subdir: Option<&str>,
    lock_file: &str,
    holder_file: &str,
    label: &str,
    quartus_bin_dir: Option<&str>,
    sanitize_snippet: &str,
    qsf_prep: &str,
    compile_cmd: &str,
) -> String {
    render_run_script_with_meta(
        job_id,
        remote_job_dir,
        remote_dir,
        project_subdir,
        lock_file,
        holder_file,
        label,
        None,
        None,
        None,
        quartus_bin_dir,
        sanitize_snippet,
        qsf_prep,
        compile_cmd,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn render_run_script_with_meta(
    job_id: &str,
    remote_job_dir: &str,
    remote_dir: &str,
    project_subdir: Option<&str>,
    lock_file: &str,
    holder_file: &str,
    label: &str,
    agent: Option<&str>,
    project_name: Option<&str>,
    git_branch: Option<&str>,
    quartus_bin_dir: Option<&str>,
    sanitize_snippet: &str,
    qsf_prep: &str,
    compile_cmd: &str,
) -> String {
    render_run_script_full(
        job_id,
        remote_job_dir,
        remote_dir,
        project_subdir,
        lock_file,
        holder_file,
        label,
        agent,
        project_name,
        git_branch,
        None,
        quartus_bin_dir,
        sanitize_snippet,
        qsf_prep,
        compile_cmd,
        &CapacityPolicy::default(),
    )
}

/// Like [`render_run_script_with_meta`], additionally recording the caller's
/// requested settings (`requested_json`, compact single-line JSON) as the
/// optional `REQ_JSON` key of `meta.env` so `pull` can write a manifest.
#[allow(clippy::too_many_arguments)]
pub fn render_run_script_full(
    job_id: &str,
    remote_job_dir: &str,
    remote_dir: &str,
    project_subdir: Option<&str>,
    lock_file: &str,
    holder_file: &str,
    label: &str,
    agent: Option<&str>,
    project_name: Option<&str>,
    git_branch: Option<&str>,
    requested_json: Option<&str>,
    quartus_bin_dir: Option<&str>,
    sanitize_snippet: &str,
    qsf_prep: &str,
    compile_cmd: &str,
    policy: &CapacityPolicy,
) -> String {
    let qpath = build_quartus_path_snippet(quartus_bin_dir);
    let prep_block = if sanitize_snippet.trim().is_empty() && qsf_prep.trim().is_empty() {
        String::new()
    } else {
        format!(
            "(\n\
             :\n\
             {sanitize_snippet}\n\
             {qsf_prep}\n\
             ) >> \"$JOB_DIR/fit.log\" 2>&1 || {{ EC=$?; rm -f \"$MY_SLOT\"; printf '%s\\n' \"$EC\" > \"$JOB_DIR/exit_code.tmp\" && mv \"$JOB_DIR/exit_code.tmp\" \"$JOB_DIR/exit_code\"; FINISHED_AT=$(date -u +%Y-%m-%dT%H:%M:%SZ); write_meta failed; exit \"$EC\"; }}\n"
        )
    };

    format!(
        "#!/bin/sh\n\
         trap '' HUP\n\
         JOB_ID={qid}\n\
         JOB_DIR={qjob_dir}\n\
         REMOTE_DIR={qrdir}\n\
         PROJECT_SUBDIR={qsubdir}\n\
         LOCK_FILE={qlock}\n\
         HOLDER_FILE={qholder}\n\
         {policy_assign}\
         MY_SLOT=''\n\
         MY_TICKET=''\n\
         LABEL={qlabel}\n\
         AGENT={qagent}\n\
         PROJECT_NAME={qpname}\n\
         GIT_BRANCH={qbranch}\n\
         REQ_JSON={qreq}\n\
         FINAL_WRITTEN=0\n\
         FAIL_REASON=''\n\
         on_exit() {{\n\
           RC=$?\n\
           if [ -n \"$MY_SLOT\" ]; then rm -f \"$MY_SLOT\"; fi\n\
           if [ -n \"$MY_TICKET\" ]; then rm -f \"$MY_TICKET\"; fi\n\
           stop_waiter\n\
           if [ \"$FINAL_WRITTEN\" != \"1\" ] && [ -d \"$JOB_DIR\" ]; then\n\
             FINISHED_AT=$(date -u +%Y-%m-%dT%H:%M:%SZ)\n\
             if [ -f \"$JOB_DIR/canceled\" ]; then\n\
               write_meta canceled\n\
             else\n\
               case \"$RC\" in ''|*[!0-9]*) RC=125 ;; esac\n\
               [ \"$RC\" -eq 0 ] && RC=125\n\
               printf '%s\\n' \"$RC\" > \"$JOB_DIR/exit_code.tmp\" && mv \"$JOB_DIR/exit_code.tmp\" \"$JOB_DIR/exit_code\"\n\
               FAIL_REASON=wrapper_exit\n\
               write_meta failed\n\
             fi\n\
           fi\n\
         }}\n\
         trap on_exit EXIT\n\
         QUEUED_AT=$(date -u +%Y-%m-%dT%H:%M:%SZ)\n\
         STARTED_AT=''\n\
         FINISHED_AT=''\n\
         write_meta() {{\n\
           case \"$1\" in succeeded|failed|canceled) FINAL_WRITTEN=1; log_finished \"$1\" ;; esac\n\
           cat > \"$JOB_DIR/meta.env.tmp\" <<EOF\n\
         JOB_ID=$JOB_ID\n\
         STATE=$1\n\
         LABEL=$LABEL\n\
         AGENT=$AGENT\n\
         PROJECT_NAME=$PROJECT_NAME\n\
         GIT_BRANCH=$GIT_BRANCH\n\
         REMOTE_DIR=$REMOTE_DIR\n\
         PROJECT_SUBDIR=$PROJECT_SUBDIR\n\
         QUEUED_AT=$QUEUED_AT\n\
         STARTED_AT=$STARTED_AT\n\
         FINISHED_AT=$FINISHED_AT\n\
         WRAPPER_PID=$$\n\
         QUEUE_CTL=1\n\
         FAIL_REASON=$FAIL_REASON\n\
         REQ_JSON=$REQ_JSON\n\
         EOF\n\
           mv \"$JOB_DIR/meta.env.tmp\" \"$JOB_DIR/meta.env\"\n\
         }}\n\
         {capacity_helpers}\
         {events_helpers}\n\
         mkdir -p \"$JOB_DIR\" \"$REMOTE_DIR\"\n\
         BUILD_DIR=\"$REMOTE_DIR\"\n\
         if [ -n \"$PROJECT_SUBDIR\" ]; then BUILD_DIR=\"$REMOTE_DIR/$PROJECT_SUBDIR\"; fi\n\
         TICKET_NAME=$(printf '%012d-%s' \"$QUEUED_EPOCH\" \"$JOB_ID\")\n\
         cap_write_policy\n\
         write_meta queued\n\
         log_queued\n\
         start_waiter\n\
         admit_wait\n\
         stop_waiter\n\
         if [ -f \"$JOB_DIR/canceled\" ]; then\n\
           FINISHED_AT=$(date -u +%Y-%m-%dT%H:%M:%SZ)\n\
           write_meta canceled\n\
           exit 0\n\
         fi\n\
         STARTED_AT=$(date -u +%Y-%m-%dT%H:%M:%SZ)\n\
         log_started\n\
         write_meta running\n\
         {qpath}\n\
         cd \"$REMOTE_DIR\" || exit 1\n\
         if [ -n \"$PROJECT_SUBDIR\" ]; then cd \"$PROJECT_SUBDIR\" || exit 1; fi\n\
         {prep_block}\
         set +e\n\
         ({compile_cmd}) >> \"$JOB_DIR/fit.log\" 2>&1 &\n\
         CPID=$!\n\
         echo \"$CPID\" > \"$JOB_DIR/child.pid\"\n\
         wait \"$CPID\"\n\
         EC=$?\n\
         rm -f \"$JOB_DIR/child.pid\" \"$MY_SLOT\"\n\
         printf '%s\\n' \"$EC\" > \"$JOB_DIR/exit_code.tmp\" && mv \"$JOB_DIR/exit_code.tmp\" \"$JOB_DIR/exit_code\"\n\
         FINISHED_AT=$(date -u +%Y-%m-%dT%H:%M:%SZ)\n\
         if [ -f \"$JOB_DIR/canceled\" ]; then\n\
           write_meta canceled\n\
         elif [ \"$EC\" -eq 0 ]; then\n\
           write_meta succeeded\n\
         else\n\
           write_meta failed\n\
         fi\n",
        qid = shell_quote(job_id),
        qjob_dir = shell_quote(remote_job_dir),
        qrdir = shell_quote(remote_dir),
        qsubdir = shell_quote(project_subdir.unwrap_or("")),
        qlock = shell_quote(lock_file),
        qholder = shell_quote(holder_file),
        qlabel = shell_quote(label),
        qagent = shell_quote(&sanitize_meta_val(agent.unwrap_or(""))),
        qpname = shell_quote(&sanitize_meta_val(project_name.unwrap_or(""))),
        qbranch = shell_quote(&sanitize_meta_val(git_branch.unwrap_or(""))),
        qreq = shell_quote(&requested_json.unwrap_or("").replace(['\n', '\r'], " ")),
        events_helpers = RUN_SH_EVENT_HELPERS.replace("__QRE__", QUARTUS_PROC_REGEX),
        capacity_helpers = crate::quartus_capacity::run_sh_capacity(),
        policy_assign = policy.shell_assignments(),
    )
}

/// Shell helpers appended to `run.sh` (M2): `events.ndjson` lines and the
/// `waiting_on` file. All writes land inside the job's own directory.
const RUN_SH_EVENT_HELPERS: &str = r#"JOBS_ROOT=${JOB_DIR%/*}
QUEUED_EPOCH=$(date -u +%s)
FINISH_LOGGED=0
WAITER_PID=''
LAST_WAIT_SIG=''
json_safe() { printf '%s' "$1" | tr -cd 'A-Za-z0-9._:/ -'; }
log_event() { printf '%s\n' "$1" >> "$JOB_DIR/events.ndjson" 2>/dev/null || true; }
log_queued() {
  QB=$(cap_holder_line | awk '{print $1}')
  log_event "{\"kind\":\"queued\",\"ts\":\"$QUEUED_AT\",\"queued_behind\":\"$(json_safe "$QB")\"}"
}
log_started() {
  NOW_EPOCH=$(date -u +%s)
  log_event "{\"kind\":\"started\",\"ts\":\"$STARTED_AT\",\"queue_wait_secs\":$((NOW_EPOCH-QUEUED_EPOCH))}"
}
log_finished() {
  [ "$FINISH_LOGGED" = "1" ] && return 0
  FINISH_LOGGED=1
  EXC=''
  [ -f "$JOB_DIR/exit_code" ] && EXC=$(cat "$JOB_DIR/exit_code" 2>/dev/null)
  case "$EXC" in ''|*[!0-9]*) EXC=null ;; esac
  log_event "{\"kind\":\"finished\",\"ts\":\"$FINISHED_AT\",\"state\":\"$1\",\"exit_code\":$EXC}"
}
write_waiting() {
  WH_JOB=''; WH_LABEL=''; WH_STARTED=''; WH_AGENT=''; WH_PROJECT=''
  WH_LINE=$(cap_holder_line)
  if [ -n "$WH_LINE" ]; then read -r WH_JOB WH_LABEL WH_STARTED _ <<WHEOF
$WH_LINE
WHEOF
  fi
  cap_measure
  WH_AHEAD=$(cap_queue_order | awk -v me="$TICKET_NAME" '$2==me{exit} {n++} END{print n+0}')
  if [ "${WH_AHEAD:-0}" -gt 0 ]; then WH_REASON="$WH_AHEAD more in line ahead of this fit"; else WH_REASON=$CAP_REASON; fi
  WH_REASON=$(json_safe "$WH_REASON")
  if [ "$WH_JOB" = "$JOB_ID" ]; then WH_JOB=''; WH_LABEL=''; WH_STARTED=''; fi
  if [ -n "$WH_JOB" ] && [ -f "$JOBS_ROOT/$WH_JOB/meta.env" ]; then
    WH_AGENT=$(awk -F= '/^AGENT=/{print $2; exit}' "$JOBS_ROOT/$WH_JOB/meta.env" 2>/dev/null)
    WH_PROJECT=$(awk -F= '/^PROJECT_NAME=/{print $2; exit}' "$JOBS_ROOT/$WH_JOB/meta.env" 2>/dev/null)
  fi
  WH_JOB=$(json_safe "$WH_JOB"); WH_LABEL=$(json_safe "$WH_LABEL"); WH_STARTED=$(json_safe "$WH_STARTED")
  WH_AGENT=$(json_safe "$WH_AGENT"); WH_PROJECT=$(json_safe "$WH_PROJECT")
  WH_EXT=$(ps -eo pid=,etime=,args= 2>/dev/null | grep -E '__QRE__' | grep -v '[<]defunct[^a-z]*$' | grep -v ' grep ' | head -n 8 | while read -r P ET CMD _; do
    N=${CMD##*/}; D=$(readlink "/proc/$P/cwd" 2>/dev/null); D=${D##*/}
    printf '%s|%s|%s|%s\n' "$(json_safe "$N")" "$P" "$ET" "$(json_safe "$D")"
  done)
  WH_NOW=$(date -u +%Y-%m-%dT%H:%M:%SZ)
  {
    printf 'HOLDER_JOB=%s\nHOLDER_LABEL=%s\nHOLDER_STARTED=%s\nHOLDER_AGENT=%s\nHOLDER_PROJECT=%s\n' "$WH_JOB" "$WH_LABEL" "$WH_STARTED" "$WH_AGENT" "$WH_PROJECT"
    printf '%s\n' "$WH_EXT" | awk 'NF{print "EXT=" $0}'
    printf 'REASON=%s\nRUNNING=%s\nMAX=%s\n' "$WH_REASON" "$CAP_RUNNING" "$CAP_MAX"
    printf 'UPDATED=%s\n' "$WH_NOW"
  } > "$JOB_DIR/waiting_on.tmp" 2>/dev/null && mv "$JOB_DIR/waiting_on.tmp" "$JOB_DIR/waiting_on"
  SIG="$WH_JOB|$(printf '%s\n' "$WH_EXT" | awk -F'|' 'NF>=3{printf "%s:%s,", $1, $2}')"
  if [ "$SIG" != "$LAST_WAIT_SIG" ] && [ "$SIG" != "|" ]; then
    LAST_WAIT_SIG=$SIG
    EXTJ=$(printf '%s\n' "$WH_EXT" | awk -F'|' 'NF>=3{printf "%s{\"name\":\"%s\",\"pid\":%s,\"elapsed\":\"%s\",\"project\":\"%s\"}", (c++?",":""), $1, $2, $3, $4}')
    log_event "{\"kind\":\"waiting_on\",\"ts\":\"$WH_NOW\",\"holder_job_id\":\"$WH_JOB\",\"holder_label\":\"$WH_LABEL\",\"holder_agent\":\"$WH_AGENT\",\"holder_project\":\"$WH_PROJECT\",\"reason\":\"$WH_REASON\",\"running\":$CAP_RUNNING,\"max_concurrent\":$CAP_MAX,\"external_procs\":[$EXTJ]}"
  fi
}
start_waiter() {
  WRAP_PID=$$
  ( while kill -0 "$WRAP_PID" 2>/dev/null; do write_waiting; sleep 60; done ) >/dev/null 2>&1 &
  WAITER_PID=$!
}
stop_waiter() {
  if [ -n "$WAITER_PID" ]; then
    kill "$WAITER_PID" 2>/dev/null
    wait "$WAITER_PID" 2>/dev/null
    WAITER_PID=''
    rm -f "$JOB_DIR/waiting_on" "$JOB_DIR/waiting_on.tmp"
  fi
}"#;

/// Attempts (including the first) for the initial upload of `start`/`run`.
pub const UPLOAD_ATTEMPTS: u32 = 4;
/// First back-off between upload attempts; doubles each retry (5 s, 10 s, 20 s).
pub const UPLOAD_BACKOFF_SECS: u64 = 5;

/// Runs `op` (the upload), retrying transient SSH/rsync transport errors with doubling back-off.
/// Non-transient errors (bad path, permissions) fail immediately. `sleep` is injectable for tests.
pub fn retry_upload<T>(
    mut op: impl FnMut() -> Result<T, TauError>,
    mut sleep: impl FnMut(std::time::Duration),
) -> Result<T, TauError> {
    let mut delay = UPLOAD_BACKOFF_SECS;
    let mut attempt = 1;
    loop {
        match op() {
            Ok(v) => return Ok(v),
            Err(e)
                if attempt < UPLOAD_ATTEMPTS
                    && crate::quartus_wait::is_transient_transport_error(&e) =>
            {
                sleep(std::time::Duration::from_secs(delay));
                delay = delay.saturating_mul(2);
                attempt += 1;
            }
            Err(mut e) => {
                if attempt > 1 {
                    e.message = format!("{} (after {attempt} upload attempts)", e.message);
                }
                return Err(e);
            }
        }
    }
}

pub fn start_fit<T: SshTransport>(
    transport: &T,
    cfg_dir: &Path,
    input: &StartFitInput,
) -> Result<StartFitResult, TauError> {
    let if_busy = input
        .if_busy
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("queue");
    if !matches!(if_busy, "queue" | "refuse") {
        return Err(TauError::e(
            ErrorCode::InvalidPathReference,
            format!("invalid if_busy '{if_busy}' (expected 'queue' or 'refuse')."),
        ));
    }

    let clean_top = input
        .top_entity
        .as_deref()
        .map(|t| validate_project_name(t, "top_entity"))
        .transpose()?;
    let clean_seed = input.seed.map(validate_seed).transpose()?;
    let clean_opt_mode = input
        .optimization_mode
        .as_deref()
        .map(|m| validate_qsf_value(m, "optimization_mode"))
        .transpose()?;
    let mut clean_globals = Vec::with_capacity(input.global_assignments.len());
    for pair in &input.global_assignments {
        clean_globals.push(validate_global_assignment(pair)?);
    }
    let param_via = crate::quartus_param::parse_via(input.set_param_via.as_deref())?;
    let clean_params = crate::quartus_param::validate_all(&input.set_params, param_via)?;
    let mut clean_verilog = Vec::with_capacity(input.verilog_files.len());
    for vf in &input.verilog_files {
        clean_verilog.push(validate_relative_input_path(vf, "verilog_file")?);
    }
    let mut clean_sdc = Vec::with_capacity(input.sdc_files.len());
    for sf in &input.sdc_files {
        clean_sdc.push(validate_relative_input_path(sf, "sdc_file")?);
    }
    let mut clean_vpin_except = Vec::with_capacity(input.virtual_pins_except.len());
    for port in &input.virtual_pins_except {
        clean_vpin_except.push(validate_qsf_port_pattern(port)?);
    }
    let clean_mif_target = input
        .update_mif_target
        .as_deref()
        .map(validate_pull_glob)
        .transpose()?;
    let update_mif_local = input
        .update_mif
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let (project_subdir, proj_file): (Option<String>, Option<String>) =
        match input.project.as_deref() {
            Some(raw) => {
                let clean = validate_relative_input_path(raw, "project")?;
                let clean = validate_project_name(&clean, "project")?;
                if let Some((dir, file)) = clean.rsplit_once('/') {
                    let dir_clean = dir.trim_matches('/');
                    if file.is_empty() || dir_clean.is_empty() {
                        return Err(TauError::e(
                            ErrorCode::InvalidPathReference,
                            format!("invalid project path '{raw}'."),
                        ));
                    }
                    (Some(dir_clean.to_string()), Some(file.to_string()))
                } else {
                    (None, Some(clean))
                }
            }
            None => (None, None),
        };
    let clean_rev = input
        .revision
        .as_deref()
        .map(|r| validate_project_name(r, "revision"))
        .transpose()?;

    let will_sync = input.local_src.is_some() && !input.skip_sync;
    if !clean_verilog.is_empty() || !clean_sdc.is_empty() {
        if !will_sync && input.remote_dir.is_none() {
            return Err(TauError::e(
                ErrorCode::InvalidPathReference,
                "explicit --verilog / --sdc files will not be uploaded without --local-src <dir>; pass --local-src <dir> (or pass --remote-dir <existing-vm-dir> if the files are already on the VM).",
            ));
        }
        if will_sync && let Some(ref src_raw) = input.local_src {
            let local_root = Path::new(src_raw);
            tcc_guard::check_path_accessible_default(local_root)?;
            let base = match project_subdir {
                Some(ref sub) => local_root.join(sub),
                None => local_root.to_path_buf(),
            };
            for rel in clean_verilog.iter().chain(clean_sdc.iter()) {
                if !base.join(rel).is_file() {
                    return Err(TauError::e(
                        ErrorCode::NotFound,
                        format!(
                            "specified file '{rel}' does not exist under '{}'.",
                            base.display()
                        ),
                    ));
                }
            }
        }
    }

    if let Some(raw_mif) = update_mif_local {
        let mif_path = Path::new(raw_mif);
        tcc_guard::check_path_accessible_default(mif_path)?;
        if !mif_path.is_file() {
            return Err(TauError::e(
                ErrorCode::NotFound,
                format!("update_mif file '{raw_mif}' does not exist or is not a file."),
            ));
        }
        if !will_sync && input.remote_dir.is_none() {
            return Err(TauError::e(
                ErrorCode::InvalidPathReference,
                "--update-mif requires an existing --remote-dir <dir> (or --local-src <dir>) containing compiled db/ artifacts.",
            ));
        }
    }

    let mut clean_qsf_append = Vec::with_capacity(input.qsf_append_files.len());
    for raw_app in &input.qsf_append_files {
        let trimmed = raw_app.trim();
        if trimmed.is_empty() {
            continue;
        }
        let app_path = Path::new(trimmed);
        tcc_guard::check_path_accessible_default(app_path)?;
        if !app_path.is_file() {
            return Err(TauError::e(
                ErrorCode::NotFound,
                format!("qsf_append file '{trimmed}' does not exist or is not a file."),
            ));
        }
        clean_qsf_append.push(trimmed.to_string());
    }

    let cfg = read_vm_config(cfg_dir)?;
    let conn = conn_from_cfg_and_overrides(
        &cfg,
        input.host.as_deref(),
        input.port,
        input.identity_file.as_deref(),
    )?;

    if input.map_only && (input.command.is_some() || update_mif_local.is_some()) {
        return Err(TauError::e(
            ErrorCode::InvalidPathReference,
            "map_only cannot be combined with `command` or `update_mif`; use `project` or `top_entity`.",
        ));
    }
    let flow = if input.map_only {
        "quartus_map"
    } else {
        "quartus_sh --flow compile"
    };
    let compile_cmd = if let Some(ref custom) = input.command {
        let trimmed = custom.trim();
        if trimmed.is_empty() {
            return Err(TauError::e(
                ErrorCode::InvalidPathReference,
                "custom fit command cannot be empty.",
            ));
        }
        trimmed.to_string()
    } else if update_mif_local.is_some() {
        let proj_base = proj_file
            .as_deref()
            .map(|p| p.trim_end_matches(".qpf"))
            .or(clean_top.as_deref());
        let rev_flag = clean_rev
            .as_deref()
            .map(|r| format!(" -c {}", shell_quote(r)))
            .unwrap_or_default();
        if let Some(proj) = proj_base {
            let qp = shell_quote(proj);
            format!("quartus_cdb {qp}{rev_flag} --update_mif && quartus_asm {qp}{rev_flag}")
        } else {
            format!(
                "set -- *.qpf; if [ \"$#\" -ne 1 ] || [ ! -f \"$1\" ]; then echo \"apdt --update-mif: expected 1 .qpf in $(pwd) (found $#); pass --project <qpf>.\" >&2; exit 1; fi; APDT_MIF_PROJ=\"${{1%.qpf}}\"; quartus_cdb \"$APDT_MIF_PROJ\"{rev_flag} --update_mif && quartus_asm \"$APDT_MIF_PROJ\"{rev_flag}"
            )
        }
    } else if let Some(ref p) = proj_file {
        // quartus_map takes the project name, quartus_sh --flow the .qpf file.
        let target = if input.map_only {
            p.trim_end_matches(".qpf")
        } else {
            p.as_str()
        };
        if let Some(ref r) = clean_rev {
            format!("{flow} {} -c {}", shell_quote(target), shell_quote(r))
        } else {
            format!("{flow} {}", shell_quote(target))
        }
    } else if let Some(ref top) = clean_top {
        let qpf = if input.map_only {
            top.clone()
        } else {
            format!("{top}.qpf")
        };
        format!("{flow} {}", shell_quote(&qpf))
    } else {
        return Err(TauError::e(
            ErrorCode::InvalidPathReference,
            "provide `project` (for quartus_sh --flow compile), `top_entity`, `update_mif`, or custom `command`.",
        ));
    };

    let local_leaf = input
        .local_src
        .as_deref()
        .and_then(|p| Path::new(p).file_name())
        .and_then(|n| n.to_str())
        .map(sanitize_slug);
    let proj_leaf = proj_file
        .as_deref()
        .or(clean_top.as_deref())
        .map(|p| p.trim_end_matches(".qpf"))
        .map(sanitize_slug);
    let mif_leaf = update_mif_local
        .and_then(|p| Path::new(p).file_stem())
        .and_then(|n| n.to_str())
        .map(sanitize_slug);

    let label = input
        .label
        .clone()
        .or_else(|| proj_leaf.clone())
        .or(local_leaf)
        .or(mif_leaf)
        .unwrap_or_else(|| "fit".into());
    let job_id = next_job_id(&label)?;

    let mut home_cache = None;
    let remote_dir = if let Some(ref rd) = input.remote_dir {
        let valid = validate_remote_path(rd, "remote_dir")?;
        expand_remote_tilde(transport, &conn, &valid, &mut home_cache)?
    } else {
        let raw_base = validate_remote_path(
            cfg.remote_base_dir
                .as_deref()
                .unwrap_or("/tmp/apdt-quartus-builds"),
            "remote_base_dir",
        )?;
        let base = expand_remote_tilde(transport, &conn, &raw_base, &mut home_cache)?;
        format!("{}/{job_id}", base.trim_end_matches('/'))
    };

    let raw_lock = validate_remote_path(
        cfg.lock_file.as_deref().unwrap_or(DEFAULT_LOCK_FILE),
        "lock_file",
    )?;
    let lock_file = expand_remote_tilde(transport, &conn, &raw_lock, &mut home_cache)?;
    let raw_jobs = validate_remote_path(
        cfg.jobs_dir.as_deref().unwrap_or(DEFAULT_JOBS_DIR),
        "jobs_dir",
    )?;
    let jobs_dir = expand_remote_tilde(transport, &conn, &raw_jobs, &mut home_cache)?;
    let holder_file = format!("{lock_file}.holder");

    let mut vm_busy = false;
    let mut queued_behind = Vec::new();
    let mut queue_position = None;
    let mut start_capacity = None;
    let mut holder_job_id = None;
    {
        let busy_script = format!(
            "echo '---APDT_LOCK_START---'\n\
             {capacity_probe}\
             echo '---APDT_LOCK_END---'\n\
             echo '---APDT_PROCS_START---'\n\
             ps -eo pid=,args= 2>/dev/null | grep -E '{QUARTUS_PROC_REGEX}' | {DEFUNCT_FILTER} || true\n\
             echo '---APDT_PROCS_END---'\n",
            capacity_probe = capacity_probe(&shell_quote(&lock_file)),
        );
        let probe = transport.run_ssh(&conn, &busy_script)?;
        if probe.status != 0 {
            return Err(TauError::e(
                ErrorCode::Io,
                format!("SSH VM busy pre-check failed: {}", probe.stderr.trim()),
            ));
        }
        let lock_lines = extract_section(&probe.stdout, "LOCK");
        let lock_refs: Vec<&str> = lock_lines.iter().map(String::as_str).collect();
        let lock_kv = parse_env_kv(&lock_refs);
        let lock_busy = lock_kv.get("LOCK_BUSY").is_some_and(|v| v == "1");
        let lock_holder = lock_kv.get("HOLDER").filter(|s| !s.is_empty()).cloned();
        let procs: Vec<String> = extract_section(&probe.stdout, "PROCS")
            .into_iter()
            .filter(|s| !s.trim().is_empty() && !s.contains("<defunct>"))
            .collect();
        // Busy means a new fit could not start right now (no free slot or not enough memory);
        // other fits already running do not make the VM busy while there is capacity left.
        if lock_busy {
            vm_busy = true;
            let capacity = parse_capacity(&lock_kv);
            queue_position = Some(capacity.as_ref().map_or(1, |c| c.queued + 1));
            holder_job_id = lock_holder
                .as_deref()
                .and_then(crate::quartus_registry::holder_job_id);
            start_capacity = capacity.clone();
            let lock_desc = Some(
                match (
                    capacity.as_ref().and_then(|c| c.reason.clone()),
                    lock_holder,
                ) {
                    (Some(reason), Some(h)) => format!("{reason}; oldest running fit '{h}'"),
                    (Some(reason), None) => reason,
                    (None, Some(h)) => format!("a fit is running ('{h}')"),
                    (None, None) => "no free fit slot".into(),
                },
            );
            if let Some(ref desc) = lock_desc {
                queued_behind.push(desc.clone());
            }
            queued_behind.extend(procs.iter().cloned());
            if if_busy == "refuse" {
                let mut details = Vec::new();
                if let Some(desc) = lock_desc {
                    details.push(desc);
                }
                if !procs.is_empty() {
                    details.push(format!("active Quartus process(es): {}", procs.join("; ")));
                }
                return Err(TauError::e(
                    ErrorCode::InstallRefused,
                    format!(
                        "Refused: VM {} is busy ({}). Retry later or omit `if_busy: refuse` to queue cleanly.",
                        conn.host,
                        details.join("; ")
                    ),
                ));
            }
        }
    }

    let mut synced = false;
    if let Some(ref src_raw) = input.local_src
        && !input.skip_sync
    {
        let local_path = Path::new(src_raw);
        tcc_guard::check_path_accessible_default(local_path)?;
        if !local_path.is_dir() {
            return Err(TauError::e(
                ErrorCode::NotFound,
                format!(
                    "local_src '{}' does not exist or is not a directory.",
                    src_raw
                ),
            ));
        }
        let mut excludes = if cfg.sync_excludes.is_empty() {
            default_sync_excludes()
        } else {
            cfg.sync_excludes.clone()
        };
        excludes.extend(input.extra_excludes.iter().cloned());
        // The upload is idempotent (rsync --delete to a fixed dir) and happens before any job state
        // exists on the VM, so a transient transport error is safe to retry here.
        retry_upload(
            || transport.rsync_upload(&conn, local_path, &remote_dir, &excludes),
            std::thread::sleep,
        )?;
        synced = true;
    }

    let remote_job_dir = format!("{}/{job_id}", jobs_dir.trim_end_matches('/'));
    let mif_snippet = if let Some(raw_mif) = update_mif_local {
        let remote_mif_staging = format!("{remote_job_dir}/update.mif");
        transport.upload_file(&conn, Path::new(raw_mif), &remote_mif_staging)?;
        let target_glob = clean_mif_target
            .as_deref()
            .unwrap_or("db/*.ram0_sprom_*.hdl.mif");
        let local_label = Path::new(raw_mif)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(raw_mif);
        build_update_mif_snippet(&remote_mif_staging, target_glob, local_label)
    } else {
        String::new()
    };
    let mut staged_qsf_append = Vec::with_capacity(clean_qsf_append.len());
    for (idx, local_app) in clean_qsf_append.iter().enumerate() {
        let remote_app = format!("{remote_job_dir}/qsf_append_{idx}.txt");
        transport.upload_file(&conn, Path::new(local_app), &remote_app)?;
        staged_qsf_append.push(remote_app);
    }
    let sanitize_snippet = if input.sanitize_identifiers {
        build_sanitize_identifiers_snippet(&clean_verilog)
    } else {
        String::new()
    };
    let qsf_prep = build_qsf_prep_snippet_with_except(
        proj_file.as_deref(),
        clean_rev.as_deref(),
        clean_top.as_deref(),
        input.virtual_pins,
        &clean_vpin_except,
        clean_seed,
        clean_opt_mode.as_deref(),
        &clean_globals,
        &clean_verilog,
        &clean_sdc,
    );
    let qsf_name_for_append: Option<String> = clean_rev
        .as_deref()
        .map(|r| format!("{}.qsf", r.trim_end_matches(".qsf")))
        .or_else(|| {
            proj_file
                .as_deref()
                .map(|p| {
                    p.trim_end_matches(".qpf")
                        .trim_end_matches(".qsf")
                        .to_string()
                })
                .or(clean_top.clone())
                .map(|b| format!("{b}.qsf"))
        });
    let qsf_append_snippet =
        build_qsf_append_snippet(qsf_name_for_append.as_deref(), &staged_qsf_append);
    let param_snippet = match param_via {
        crate::quartus_param::ParamVia::Qsf => {
            crate::quartus_param::qsf_snippet(qsf_name_for_append.as_deref(), &clean_params)
        }
        crate::quartus_param::ParamVia::Source => {
            crate::quartus_param::source_snippet(&clean_params, &clean_verilog)
        }
    };
    let macros_snippet = macros_capture_snippet(qsf_name_for_append.as_deref());
    let prep_parts: Vec<&str> = [
        mif_snippet.as_str(),
        qsf_prep.as_str(),
        qsf_append_snippet.as_str(),
        param_snippet.as_str(),
        macros_snippet.as_str(),
    ]
    .into_iter()
    .filter(|s| !s.trim().is_empty())
    .collect();
    let prep_script = prep_parts.join("\n");

    let resolved_agent = detect_caller_agent(input.agent.as_deref());
    let (auto_proj, auto_branch) = detect_git_project_and_branch(input.local_src.as_deref());
    let resolved_project_name = input
        .project_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or(auto_proj);
    let resolved_git_branch = input
        .git_branch
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or(auto_branch);

    let (staged_commit, staged_rtl_dirty) =
        detect_git_commit_and_rtl_dirty(input.local_src.as_deref());
    let requested_json = serde_json::json!({
        "project": proj_file,
        "revision": clean_rev,
        "top": clean_top,
        "seed": clean_seed,
        "optimization_mode": clean_opt_mode,
        "set_global": clean_globals
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>(),
        "qsf_append": input
            .qsf_append_files
            .iter()
            .filter_map(|f| Path::new(f).file_name().and_then(|n| n.to_str()))
            .collect::<Vec<_>>(),
        "qsf_append_given": input.qsf_append_files,
        "staged_commit": staged_commit,
        "staged_rtl_dirty": staged_rtl_dirty,
        "virtual_pins": input.virtual_pins,
        "set_param": clean_params.iter().map(|p| p.text()).collect::<Vec<_>>(),
        "set_param_via": if clean_params.is_empty() { None } else { Some(if param_via == crate::quartus_param::ParamVia::Qsf { "qsf" } else { "source" }) },
    })
    .to_string();

    // The qsf method checks the map report once the compile is done; the exit status stays the compile's.
    let run_cmd = if clean_params.is_empty() || param_via != crate::quartus_param::ParamVia::Qsf {
        compile_cmd.clone()
    } else {
        format!(
            "{compile_cmd}; APDT_RC=$?; {}exit $APDT_RC",
            crate::quartus_param::verify_snippet(&clean_params)
        )
    };
    let run_sh = render_run_script_full(
        &job_id,
        &remote_job_dir,
        &remote_dir,
        project_subdir.as_deref(),
        &lock_file,
        &holder_file,
        &label,
        Some(resolved_agent.as_str()),
        resolved_project_name.as_deref(),
        resolved_git_branch.as_deref(),
        Some(requested_json.as_str()),
        cfg.quartus_bin_dir.as_deref(),
        &sanitize_snippet,
        &prep_script,
        &run_cmd,
        &cfg.capacity_policy(),
    );

    let launcher = format!(
        "mkdir -p -- {qjob_dir} && cat > {qrun} <<'__APDT_RUN_SH__'\n\
         {run_sh}\n\
         __APDT_RUN_SH__\n\
         chmod +x {qrun} && if command -v setsid >/dev/null 2>&1; then nohup setsid sh {qrun} </dev/null >/dev/null 2>&1 & else nohup sh {qrun} </dev/null >/dev/null 2>&1 & fi\n\
         echo \"LAUNCHED=$!\"\n",
        qjob_dir = shell_quote(&remote_job_dir),
        qrun = shell_quote(&format!("{remote_job_dir}/run.sh")),
    );

    let out = transport.run_ssh(&conn, &launcher)?;
    if out.status != 0 {
        return Err(TauError::e(
            ErrorCode::Io,
            format!(
                "failed to launch detached fit job on {}: {}",
                conn.host,
                out.stderr.trim()
            ),
        ));
    }

    Ok(StartFitResult {
        job_id,
        state: "queued".into(),
        detached: true,
        host: conn.host,
        remote_dir,
        remote_job_dir,
        lock_file,
        command: compile_cmd,
        synced,
        vm_busy,
        queued_behind,
        agent: Some(resolved_agent),
        project_name: resolved_project_name,
        git_branch: resolved_git_branch,
        queue_position,
        capacity: start_capacity,
        holder_job_id,
    })
}

/// Input of [`adopt_fit`]: a Quartus run started outside apdt that should get a job record.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
pub struct AdoptFitInput {
    pub host: Option<String>,
    pub port: Option<u16>,
    pub identity_file: Option<String>,
    /// Directory on the VM the run uses as its working directory.
    pub remote_dir: Option<String>,
    pub label: Option<String>,
    /// Follow this process instead of every Quartus process under `remote_dir`.
    pub pid: Option<u32>,
    /// Existing log file on the VM to expose as the job's `fit.log`.
    pub log_file: Option<String>,
    pub agent: Option<String>,
    pub project_name: Option<String>,
    pub git_branch: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
pub struct AdoptFitResult {
    pub job_id: String,
    /// `running` while Quartus is still going, otherwise the state decided from its reports.
    pub state: String,
    pub host: String,
    pub remote_dir: String,
    pub remote_job_dir: String,
    pub label: String,
    pub pids: Vec<u32>,
    pub started_at: Option<String>,
    pub agent: Option<String>,
    pub project_name: Option<String>,
    pub git_branch: Option<String>,
}

const ADOPT_SH: &str = include_str!("quartus_adopt.sh");

/// Registers a Quartus run started outside apdt as a job record on the VM, so `status`, `wait`,
/// `events`, `pull` and `cancel` work on it by job id. A detached watcher on the VM records the
/// final state (from the flow report, or the Analysis & Synthesis summary for a map-only run)
/// when the run's processes are gone.
pub fn adopt_fit<T: SshTransport>(
    transport: &T,
    cfg_dir: &Path,
    input: &AdoptFitInput,
) -> Result<AdoptFitResult, TauError> {
    let raw_dir = input
        .remote_dir
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            TauError::e(
                ErrorCode::InvalidPathReference,
                "remote_dir is required: the VM directory the run was started in.",
            )
        })?;
    let valid_dir = validate_remote_path(raw_dir, "remote_dir")?;
    if input.pid.is_some_and(|p| p < 2) {
        return Err(TauError::e(
            ErrorCode::InvalidPathReference,
            "pid must be a process id greater than 1.",
        ));
    }
    let valid_log = input
        .log_file
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|l| validate_remote_path(l, "log_file"))
        .transpose()?;

    let cfg = read_vm_config(cfg_dir)?;
    let conn = conn_from_cfg_and_overrides(
        &cfg,
        input.host.as_deref(),
        input.port,
        input.identity_file.as_deref(),
    )?;
    let mut home_cache = None;
    let remote_dir = expand_remote_tilde(transport, &conn, &valid_dir, &mut home_cache)?;
    let log_file = valid_log
        .map(|l| expand_remote_tilde(transport, &conn, &l, &mut home_cache))
        .transpose()?;
    let raw_jobs = validate_remote_path(
        cfg.jobs_dir.as_deref().unwrap_or(DEFAULT_JOBS_DIR),
        "jobs_dir",
    )?;
    let jobs_dir = expand_remote_tilde(transport, &conn, &raw_jobs, &mut home_cache)?;

    let label = input
        .label
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(sanitize_slug)
        .or_else(|| {
            Path::new(remote_dir.trim_end_matches('/'))
                .file_name()
                .and_then(|n| n.to_str())
                .map(sanitize_slug)
        })
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "adopted".into());
    let job_id = next_job_id(&label)?;
    let remote_job_dir = format!("{}/{job_id}", jobs_dir.trim_end_matches('/'));
    let agent = detect_caller_agent(input.agent.as_deref());
    let meta_val = |v: &Option<String>| {
        v.as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    let project_name = meta_val(&input.project_name);
    let git_branch = meta_val(&input.git_branch);

    let script = ADOPT_SH
        .replace("__JOB_ID__", &shell_quote(&job_id))
        .replace("__JOB_DIR__", &shell_quote(&remote_job_dir))
        .replace("__REMOTE_DIR__", &shell_quote(&remote_dir))
        .replace("__LABEL__", &shell_quote(&label))
        .replace("__AGENT__", &shell_quote(&sanitize_meta_val(&agent)))
        .replace(
            "__PROJECT_NAME__",
            &shell_quote(&sanitize_meta_val(project_name.as_deref().unwrap_or(""))),
        )
        .replace(
            "__GIT_BRANCH__",
            &shell_quote(&sanitize_meta_val(git_branch.as_deref().unwrap_or(""))),
        )
        .replace(
            "__PID__",
            &shell_quote(&input.pid.map(|p| p.to_string()).unwrap_or_default()),
        )
        .replace("__LOG__", &shell_quote(log_file.as_deref().unwrap_or("")))
        .replace("__QRE__", QUARTUS_PROC_REGEX);
    let launcher = format!(
        "mkdir -p -- {qjob_dir} && cat > {qsh} <<'__APDT_ADOPT_SH__'\n\
         {script}\n\
         __APDT_ADOPT_SH__\n\
         chmod +x {qsh} && sh {qsh} setup\n",
        qjob_dir = shell_quote(&remote_job_dir),
        qsh = shell_quote(&format!("{remote_job_dir}/adopt.sh")),
    );
    let out = transport.run_ssh(&conn, &launcher)?;
    let lines: Vec<&str> = out.stdout.lines().collect();
    let kv = parse_env_kv(&lines);
    if let Some(err) = kv.get("ADOPT_ERR") {
        return Err(TauError::e(
            ErrorCode::NotFound,
            format!("adopt failed: {err}"),
        ));
    }
    if out.status != 0 {
        return Err(TauError::e(
            ErrorCode::Io,
            format!(
                "failed to adopt the run on {}: {}",
                conn.host,
                out.stderr.trim()
            ),
        ));
    }
    Ok(AdoptFitResult {
        job_id,
        state: kv
            .get("ADOPT_STATE")
            .cloned()
            .unwrap_or_else(|| "running".into()),
        host: conn.host,
        remote_dir: kv.get("ADOPT_REMOTE_DIR").cloned().unwrap_or(remote_dir),
        remote_job_dir,
        label,
        pids: kv
            .get("ADOPT_PIDS")
            .map(|v| {
                v.split_whitespace()
                    .filter_map(|p| p.parse().ok())
                    .collect()
            })
            .unwrap_or_default(),
        started_at: kv.get("ADOPT_STARTED_AT").cloned(),
        agent: Some(agent),
        project_name,
        git_branch,
    })
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
pub struct FitStatusInput {
    pub host: Option<String>,
    pub port: Option<u16>,
    pub identity_file: Option<String>,
    pub job_id: Option<String>,
    pub tail_lines: Option<usize>,
    pub cancel: bool,
    /// List mode: max recent jobs returned (default 20, max 200).
    pub limit: Option<usize>,
    /// List mode: keep only jobs in this state (`queued|running|succeeded|failed|canceled|lost`).
    pub state: Option<String>,
    /// List mode: keep only jobs whose label starts with this prefix.
    pub label_prefix: Option<String>,
    /// List mode: keep only jobs recorded for this project name.
    pub project: Option<String>,
    /// List mode: keep only jobs whose agent and project match the caller's detected values.
    pub mine: bool,
}

/// Default / maximum number of jobs returned by the list form of `status`.
pub const DEFAULT_STATUS_LIMIT: usize = 20;
pub const MAX_STATUS_LIMIT: usize = 200;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct FitJobSummary {
    pub job_id: String,
    pub state: String,
    pub label: Option<String>,
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub agent: Option<String>,
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub project_name: Option<String>,
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub git_branch: Option<String>,
    pub remote_dir: Option<String>,
    pub queued_at: Option<String>,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
    pub exit_code: Option<i32>,
    /// The job is paused now: a queued job held out of the line, or a running one frozen with `SIGSTOP`.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "std::ops::Not::not")
    )]
    pub paused: bool,
    /// Total seconds this job has spent paused (including the current pause), so the time it really ran can be told.
    #[cfg_attr(feature = "serde", serde(default, skip_serializing_if = "is_zero_u64"))]
    pub paused_secs: u64,
    /// Position set by `quartus-fit reorder` (1 = next in line); queued jobs without one follow in arrival order.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub queue_rank: Option<u32>,
    /// The job's own `run.sh` understands Hold and queue order (jobs queued by apdt before v0.6.2 ignore both).
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "std::ops::Not::not")
    )]
    pub queue_ctl: bool,
}

#[cfg(feature = "serde")]
fn is_zero_u64(n: &u64) -> bool {
    *n == 0
}

#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct VmProcessInfo {
    pub pid: u32,
    pub user: String,
    pub cpu_percent: f64,
    pub mem_percent: f64,
    pub elapsed: String,
    pub command: String,
    pub source: String,
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub job_id: Option<String>,
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub job_label: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct VmFolderUsage {
    pub path: String,
    pub name: String,
    pub size_kb: u64,
}

#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct VmResources {
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub cpu_cores: Option<u32>,
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub load_1m: Option<f64>,
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub load_5m: Option<f64>,
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub load_15m: Option<f64>,
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub mem_total_mb: Option<u64>,
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub mem_used_mb: Option<u64>,
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub mem_available_mb: Option<u64>,
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub swap_total_mb: Option<u64>,
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub swap_used_mb: Option<u64>,
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub disk_mount: Option<String>,
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub disk_path: Option<String>,
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub disk_total_kb: Option<u64>,
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub disk_used_kb: Option<u64>,
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub disk_avail_kb: Option<u64>,
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub disk_used_percent: Option<u8>,
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub folders: Vec<VmFolderUsage>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct FitPhaseInfo {
    pub id: String,
    pub label: String,
    pub state: String,
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub elapsed: Option<String>,
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub elapsed_secs: Option<u64>,
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub avg_processors: Option<String>,
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub peak_memory: Option<String>,
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub detail: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct FitDetailItem {
    pub label: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ActiveFitSummary {
    pub source: String,
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub job_id: Option<String>,
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub label: Option<String>,
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub agent: Option<String>,
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub project_name: Option<String>,
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub git_branch: Option<String>,
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub project: Option<String>,
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub revision: Option<String>,
    pub owner: String,
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub remote_dir: Option<String>,
    pub state: String,
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub current_phase: Option<String>,
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub current_phase_label: Option<String>,
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub current_step: Option<String>,
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub total_elapsed: Option<String>,
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub total_elapsed_secs: Option<u64>,
    pub total_cpu_percent: f64,
    pub total_mem_percent: f64,
    pub process_count: usize,
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub started_at: Option<String>,
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub phases: Vec<FitPhaseInfo>,
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub details: Vec<FitDetailItem>,
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub log_tail: Vec<String>,
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub pids: Vec<u32>,
    /// Batch progress from opt-in `APDT_ITEM` markers (`items: 4/13`).
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub items_label: Option<String>,
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub items_done: Option<u32>,
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub items_total: Option<u32>,
    /// What a queued job is waiting on (holder job / external `quartus_*` process names).
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub waiting_on: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct FitStatusResult {
    pub host: String,
    pub vm_busy: bool,
    pub lock_busy: bool,
    pub lock_holder: Option<String>,
    /// What the VM could take on now (running vs. allowed fits, free memory). Absent when the VM
    /// did not report it.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub capacity: Option<CapacityStatus>,
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub external_quartus_procs: Vec<String>,
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub active_processes: Vec<VmProcessInfo>,
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub active_fits: Vec<ActiveFitSummary>,
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Option::is_none"))]
    pub resources: Option<VmResources>,
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Option::is_none"))]
    pub job: Option<FitJobSummary>,
    pub log_tail: Vec<String>,
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub recent_jobs: Vec<FitJobSummary>,
    /// Batch progress from opt-in `APDT_ITEM(S)` markers in `fit.log` (single-job mode).
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub items: Option<crate::quartus_registry::ItemsProgress>,
}

fn shell_path_expr(p: &str) -> String {
    let trimmed = p.trim();
    if trimmed == "~" {
        "\"$HOME\"".to_string()
    } else if let Some(rest) = trimmed.strip_prefix("~/") {
        format!("\"$HOME\"/{}", shell_quote(rest))
    } else {
        shell_quote(trimmed)
    }
}

fn parse_ps_detail_line(line: &str) -> Option<(u32, u32, VmProcessInfo)> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut fields: [&str; 6] = [""; 6];
    let mut idx = 0usize;
    let bytes = trimmed.as_bytes();
    let mut pos = 0usize;
    while idx < 6 && pos < bytes.len() {
        while pos < bytes.len() && bytes[pos].is_ascii_whitespace() {
            pos += 1;
        }
        let start = pos;
        while pos < bytes.len() && !bytes[pos].is_ascii_whitespace() {
            pos += 1;
        }
        if start == pos {
            return None;
        }
        fields[idx] = &trimmed[start..pos];
        idx += 1;
    }
    if idx < 6 {
        return None;
    }
    let command = trimmed[pos..].trim();
    if command.is_empty() || command.contains("<defunct>") {
        return None;
    }
    let pid = fields[0].parse::<u32>().ok()?;
    let ppid = fields[1].parse::<u32>().unwrap_or(0);
    Some((
        pid,
        ppid,
        VmProcessInfo {
            pid,
            user: fields[2].to_string(),
            cpu_percent: fields[3].parse::<f64>().unwrap_or(0.0),
            mem_percent: fields[4].parse::<f64>().unwrap_or(0.0),
            elapsed: fields[5].to_string(),
            command: command.to_string(),
            source: "external".to_string(),
            job_id: None,
            job_label: None,
        },
    ))
}

struct ParsedJobPids {
    job_id: String,
    label: Option<String>,
    wrapper_pid: Option<u32>,
    child_pid: Option<u32>,
}

fn collect_tagged_processes(stdout: &str) -> Vec<(u32, u32, VmProcessInfo)> {
    let mut job_pids: Vec<ParsedJobPids> = Vec::new();
    for line in extract_section(stdout, "JOB_PIDS") {
        let cols: Vec<&str> = line.split('\t').collect();
        let job_id = cols.first().map(|s| s.trim()).unwrap_or("");
        if job_id.is_empty() {
            continue;
        }
        job_pids.push(ParsedJobPids {
            job_id: job_id.to_string(),
            label: cols
                .get(1)
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .map(str::to_string),
            wrapper_pid: cols.get(2).and_then(|s| s.trim().parse::<u32>().ok()),
            child_pid: cols.get(3).and_then(|s| s.trim().parse::<u32>().ok()),
        });
    }

    let mut rows: Vec<(u32, u32, VmProcessInfo)> = Vec::new();
    for line in extract_section(stdout, "PROC_DETAIL") {
        if let Some(row) = parse_ps_detail_line(&line) {
            rows.push(row);
        }
    }

    let pid_to_idx: BTreeMap<u32, usize> = rows
        .iter()
        .enumerate()
        .map(|(i, (pid, _, _))| (*pid, i))
        .collect();

    for i in 0..rows.len() {
        let mut cur_pid = rows[i].0;
        let mut cur_ppid = rows[i].1;
        let cmd = rows[i].2.command.clone();
        let mut guard = 0usize;
        let mut matched: Option<&ParsedJobPids> = None;
        loop {
            if let Some(jp) = job_pids.iter().find(|jp| {
                jp.wrapper_pid == Some(cur_pid)
                    || jp.child_pid == Some(cur_pid)
                    || jp.wrapper_pid == Some(cur_ppid)
                    || jp.child_pid == Some(cur_ppid)
                    || (guard == 0 && !jp.job_id.is_empty() && cmd.contains(jp.job_id.as_str()))
            }) {
                matched = Some(jp);
                break;
            }
            if guard >= 16 || !pid_to_idx.contains_key(&cur_ppid) {
                break;
            }
            let p_idx = pid_to_idx[&cur_ppid];
            cur_pid = rows[p_idx].0;
            cur_ppid = rows[p_idx].1;
            guard += 1;
        }
        if let Some(jp) = matched {
            rows[i].2.source = "apdt".to_string();
            rows[i].2.job_id = Some(jp.job_id.clone());
            rows[i].2.job_label = jp.label.clone();
        }
    }

    rows
}

pub fn parse_status_telemetry(stdout: &str) -> (Vec<VmProcessInfo>, Option<VmResources>) {
    let active_processes: Vec<VmProcessInfo> = collect_tagged_processes(stdout)
        .into_iter()
        .map(|(_, _, info)| info)
        .collect();

    let sys_lines = extract_section(stdout, "SYS");
    let sys_refs: Vec<&str> = sys_lines.iter().map(String::as_str).collect();
    let sys = parse_env_kv(&sys_refs);

    let mut folders = Vec::new();
    for line in extract_section(stdout, "FOLDERS") {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut parts = trimmed.splitn(2, char::is_whitespace);
        let Some(sz_str) = parts.next() else {
            continue;
        };
        let Some(path_str) = parts.next().map(str::trim).filter(|s| !s.is_empty()) else {
            continue;
        };
        let Ok(size_kb) = sz_str.trim().parse::<u64>() else {
            continue;
        };
        let clean_path = path_str.trim_end_matches('/');
        let name = clean_path
            .rsplit('/')
            .next()
            .filter(|s| !s.is_empty())
            .unwrap_or(clean_path)
            .to_string();
        folders.push(VmFolderUsage {
            path: path_str.to_string(),
            name,
            size_kb,
        });
    }
    folders.sort_by(|a, b| b.size_kb.cmp(&a.size_kb).then_with(|| a.name.cmp(&b.name)));

    let resources = if sys.is_empty() && folders.is_empty() {
        None
    } else {
        Some(VmResources {
            cpu_cores: sys.get("CPU_CORES").and_then(|v| v.parse::<u32>().ok()),
            load_1m: sys.get("LOAD_1M").and_then(|v| v.parse::<f64>().ok()),
            load_5m: sys.get("LOAD_5M").and_then(|v| v.parse::<f64>().ok()),
            load_15m: sys.get("LOAD_15M").and_then(|v| v.parse::<f64>().ok()),
            mem_total_mb: sys.get("MEM_TOTAL_MB").and_then(|v| v.parse::<u64>().ok()),
            mem_used_mb: sys.get("MEM_USED_MB").and_then(|v| v.parse::<u64>().ok()),
            mem_available_mb: sys.get("MEM_AVAIL_MB").and_then(|v| v.parse::<u64>().ok()),
            swap_total_mb: sys.get("SWAP_TOTAL_MB").and_then(|v| v.parse::<u64>().ok()),
            swap_used_mb: sys.get("SWAP_USED_MB").and_then(|v| v.parse::<u64>().ok()),
            disk_mount: sys.get("DISK_MOUNT").filter(|s| !s.is_empty()).cloned(),
            disk_path: sys.get("DISK_PATH").filter(|s| !s.is_empty()).cloned(),
            disk_total_kb: sys.get("DISK_TOTAL_KB").and_then(|v| v.parse::<u64>().ok()),
            disk_used_kb: sys.get("DISK_USED_KB").and_then(|v| v.parse::<u64>().ok()),
            disk_avail_kb: sys.get("DISK_AVAIL_KB").and_then(|v| v.parse::<u64>().ok()),
            disk_used_percent: sys.get("DISK_PCT").and_then(|v| v.parse::<u8>().ok()),
            folders,
        })
    };

    (active_processes, resources)
}

pub fn parse_elapsed_secs(raw: &str) -> Option<u64> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let (days, hms) = match trimmed.split_once('-') {
        Some((d, rest)) => (d.trim().parse::<u64>().ok()?, rest.trim()),
        None => (0, trimmed),
    };
    let parts: Vec<&str> = hms.split(':').collect();
    let secs = match parts.as_slice() {
        [mm, ss] => {
            let m = mm.trim().parse::<u64>().ok()?;
            let s = ss.trim().parse::<u64>().ok()?;
            m.saturating_mul(60).saturating_add(s)
        }
        [hh, mm, ss] => {
            let h = hh.trim().parse::<u64>().ok()?;
            let m = mm.trim().parse::<u64>().ok()?;
            let s = ss.trim().parse::<u64>().ok()?;
            h.saturating_mul(3600)
                .saturating_add(m.saturating_mul(60))
                .saturating_add(s)
        }
        _ => return None,
    };
    Some(days.saturating_mul(86400).saturating_add(secs))
}

pub fn format_elapsed_hms(secs: u64) -> String {
    let h = secs / 3600;
    let m = (secs % 3600) / 60;
    let s = secs % 60;
    if h > 0 {
        format!("{h:02}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

pub(crate) fn canonical_phase_for_name(name: &str) -> Option<(&'static str, &'static str)> {
    let lower = name.trim().to_ascii_lowercase();
    if lower.is_empty() || lower == "total" {
        return None;
    }
    if lower.contains("quartus_map")
        || lower.contains("quartus_syn")
        || lower.contains("analysis")
        || lower.contains("synthesis")
        || lower.contains("elaboration")
    {
        return Some(("map", "Analysis & Synthesis"));
    }
    if lower.contains("quartus_fit") || lower.contains("fitter") {
        return Some(("fit", "Fitter"));
    }
    if lower.contains("quartus_asm") || lower.contains("assembler") {
        return Some(("asm", "Assembler"));
    }
    if lower.contains("quartus_sta") || lower.contains("timing") || lower.contains("timequest") {
        return Some(("sta", "Timing Analyzer"));
    }
    if lower.contains("quartus_eda") || lower.contains("eda") || lower.contains("netlist") {
        return Some(("eda", "EDA Netlist Writer"));
    }
    if lower.contains("quartus_cdb") || lower.contains("update_mif") || lower.contains("database") {
        return Some(("cdb", "MIF / DB Update"));
    }
    None
}

pub fn parse_flow_rpt_elapsed(lines: &[&str]) -> Vec<FitPhaseInfo> {
    let mut phases = Vec::new();
    for line in lines {
        let trimmed = line.trim();
        if !trimmed.starts_with(';') {
            continue;
        }
        let cols: Vec<&str> = trimmed
            .trim_matches(';')
            .split(';')
            .map(str::trim)
            .collect();
        if cols.len() < 2 {
            continue;
        }
        let module_name = cols[0];
        let elapsed_raw = cols[1];
        if module_name.eq_ignore_ascii_case("Module Name")
            || module_name.eq_ignore_ascii_case("Total")
        {
            continue;
        }
        let Some((id, label)) = canonical_phase_for_name(module_name) else {
            continue;
        };
        let elapsed_secs = parse_elapsed_secs(elapsed_raw);
        let elapsed = elapsed_secs.map(format_elapsed_hms).or_else(|| {
            (!elapsed_raw.is_empty() && elapsed_raw != "--").then(|| elapsed_raw.to_string())
        });
        let avg_processors = cols
            .get(2)
            .copied()
            .filter(|s| !s.is_empty() && *s != "--")
            .map(str::to_string);
        let peak_memory = cols
            .get(3)
            .copied()
            .filter(|s| !s.is_empty() && *s != "--")
            .map(str::to_string);
        phases.push(FitPhaseInfo {
            id: id.to_string(),
            label: label.to_string(),
            state: "done".to_string(),
            elapsed,
            elapsed_secs,
            avg_processors,
            peak_memory,
            detail: None,
        });
    }
    phases
}

#[derive(Default)]
struct LogMilestoneSnapshot {
    phases: BTreeMap<String, FitPhaseInfo>,
    extra_details: Vec<FitDetailItem>,
    current_step: Option<String>,
    error_count: usize,
    crit_warn_count: usize,
}

fn parse_fit_log_milestones(lines: &[&str]) -> LogMilestoneSnapshot {
    let mut snap = LogMilestoneSnapshot::default();
    let mut current_id: Option<&'static str> = None;

    for raw in lines {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let lower = trimmed.to_ascii_lowercase();
        if trimmed.starts_with("Error (") || trimmed.starts_with("Error:") {
            snap.error_count += 1;
        } else if trimmed.starts_with("Critical Warning") {
            snap.crit_warn_count += 1;
        }

        if let Some(idx) = trimmed.find("Running Quartus Prime ") {
            let mod_part = trimmed[idx + "Running Quartus Prime ".len()..].trim();
            if let Some((id, label)) = canonical_phase_for_name(mod_part) {
                current_id = Some(id);
                let entry = snap
                    .phases
                    .entry(id.to_string())
                    .or_insert_with(|| FitPhaseInfo {
                        id: id.to_string(),
                        label: label.to_string(),
                        state: "running".to_string(),
                        ..Default::default()
                    });
                if entry.state != "done" && entry.state != "failed" {
                    entry.state = "running".to_string();
                }
                snap.current_step = Some(format!("Running {label}"));
            }
            continue;
        }

        if let Some(idx) = trimmed.find("was successful") {
            let prefix = &trimmed[..idx];
            if let Some((id, label)) = canonical_phase_for_name(prefix) {
                current_id = Some(id);
                let entry = snap
                    .phases
                    .entry(id.to_string())
                    .or_insert_with(|| FitPhaseInfo {
                        id: id.to_string(),
                        label: label.to_string(),
                        state: "done".to_string(),
                        ..Default::default()
                    });
                entry.state = "done".to_string();
                let summary_tail = trimmed[idx + "was successful".len()..]
                    .trim_start_matches(['.', ' '])
                    .trim();
                if !summary_tail.is_empty() {
                    entry.detail = Some(summary_tail.to_string());
                }
            }
            continue;
        }

        if let Some(idx) = trimmed.find("was unsuccessful") {
            let prefix = &trimmed[..idx];
            if let Some((id, label)) = canonical_phase_for_name(prefix) {
                current_id = Some(id);
                let entry = snap
                    .phases
                    .entry(id.to_string())
                    .or_insert_with(|| FitPhaseInfo {
                        id: id.to_string(),
                        label: label.to_string(),
                        state: "failed".to_string(),
                        ..Default::default()
                    });
                entry.state = "failed".to_string();
            }
            continue;
        }

        if lower.contains("fitter preparation operations ending") {
            if let Some(dur) = lower.split("elapsed time is").nth(1) {
                let d = dur.trim().trim_end_matches('.');
                if !d.is_empty() {
                    snap.extra_details.push(FitDetailItem {
                        label: "Fitter Preparation".to_string(),
                        value: d.to_string(),
                    });
                }
            }
            snap.current_step = Some("Fitter placement starting".to_string());
            continue;
        }
        if lower.contains("fitter placement operations beginning") {
            snap.current_step = Some("Fitter: Placement".to_string());
            continue;
        }
        if lower.contains("fitter placement operations ending") {
            if let Some(dur) = lower.split("elapsed time is").nth(1) {
                let d = dur.trim().trim_end_matches('.');
                if !d.is_empty() {
                    snap.extra_details.push(FitDetailItem {
                        label: "Fitter Placement".to_string(),
                        value: d.to_string(),
                    });
                }
            }
            snap.current_step = Some("Fitter: Placement complete".to_string());
            continue;
        }
        if lower.contains("fitter routing operations beginning") {
            snap.current_step = Some("Fitter: Routing".to_string());
            continue;
        }
        if lower.contains("fitter routing operations ending") {
            if let Some(dur) = lower.split("elapsed time is").nth(1) {
                let d = dur.trim().trim_end_matches('.');
                if !d.is_empty() {
                    snap.extra_details.push(FitDetailItem {
                        label: "Fitter Routing".to_string(),
                        value: d.to_string(),
                    });
                }
            }
            snap.current_step = Some("Fitter: Routing complete".to_string());
            continue;
        }

        if let Some(after) = trimmed.split("Elapsed time:").nth(1)
            && let Some(id) = current_id
            && let Some(entry) = snap.phases.get_mut(id)
        {
            let raw_dur = after.trim().trim_end_matches('.');
            if let Some(secs) = parse_elapsed_secs(raw_dur) {
                entry.elapsed_secs = Some(secs);
                entry.elapsed = Some(format_elapsed_hms(secs));
            } else if !raw_dur.is_empty() {
                entry.elapsed = Some(raw_dur.to_string());
            }
        }
    }

    snap
}

/// Argument tokens of every Quartus tool invocation (`quartus_map`, `quartus_sh`, ...) in a
/// process command line, each cut at the next shell separator or redirection. Anything outside
/// those segments (the `bash -c` of a wrapper, `cd`, redirections) is ignored, so a wrapper's own
/// `-c` or `2>&1` is never mistaken for a revision or project.
fn quartus_tool_segments(cmd: &str) -> Vec<Vec<&str>> {
    let unquote = |t: &str| t.trim_matches(|c| c == '\'' || c == '"').to_string();
    let is_sep = |t: &str| {
        let t = t.trim_matches(|c| c == '\'' || c == '"');
        matches!(t, "&&" | "||" | ";" | "|" | "&")
            || t.starts_with('>')
            || t.contains(">&")
            || t.starts_with("2>")
    };
    let mut segments = Vec::new();
    let tokens: Vec<&str> = cmd.split_whitespace().collect();
    let mut i = 0usize;
    while i < tokens.len() {
        let name = unquote(tokens[i]);
        let base = name.rsplit('/').next().unwrap_or(&name);
        if base.starts_with("quartus_") {
            let mut seg = Vec::new();
            i += 1;
            while i < tokens.len() && !is_sep(tokens[i]) {
                let t = tokens[i];
                let ends_cmd = t.ends_with(';') || t.ends_with('\'') || t.ends_with('"');
                seg.push(
                    t.trim_end_matches(';')
                        .trim_matches(|c| c == '\'' || c == '"'),
                );
                i += 1;
                if ends_cmd {
                    break;
                }
            }
            segments.push(seg);
        } else {
            i += 1;
        }
    }
    segments
}

fn extract_project_and_revision(commands: &[&str]) -> (Option<String>, Option<String>) {
    let mut project: Option<String> = None;
    let mut revision: Option<String> = None;

    for cmd in commands {
        for tokens in quartus_tool_segments(cmd) {
            let mut i = 0usize;
            while i < tokens.len() {
                let tok = tokens[i];
                if tok == "-c" || tok == "--rev" {
                    if let Some(next) = tokens.get(i + 1)
                        && revision.is_none()
                    {
                        revision = Some((*next).to_string());
                    }
                    i += 2;
                    continue;
                }
                if let Some(rev_val) = tok.strip_prefix("--rev=") {
                    if revision.is_none() && !rev_val.is_empty() {
                        revision = Some(rev_val.to_string());
                    }
                    i += 1;
                    continue;
                }
                if tok.ends_with(".qpf") && project.is_none() {
                    let leaf = tok.rsplit('/').next().unwrap_or(tok);
                    project = Some(leaf.to_string());
                }
                i += 1;
            }
            if project.is_none()
                && let Some(last) = tokens
                    .iter()
                    .rev()
                    .find(|t| !t.is_empty() && !t.ends_with(".tcl"))
            {
                let clean = last.trim();
                let after_flag = tokens.len() >= 2
                    && matches!(tokens[tokens.len() - 2], "-c" | "--rev" | "-t" | "--flow");
                if !clean.starts_with('-') && !after_flag {
                    project = Some(clean.rsplit('/').next().unwrap_or(clean).to_string());
                }
            }
        }
    }

    (project, revision)
}

#[cfg(test)]
mod project_parse_tests {
    use super::extract_project_and_revision;

    #[test]
    fn a_wrapper_shell_line_does_not_leak_into_project_or_revision() {
        let cmds = [
            "bash -c cd /tmp/x/src/fpga && quartus_map -c ap_core_jtag ap_core > map.log 2>&1",
            "/opt/q/bin/quartus_map -c ap_core_jtag ap_core",
        ];
        let (p, r) = extract_project_and_revision(&cmds);
        assert_eq!(p.as_deref(), Some("ap_core"));
        assert_eq!(r.as_deref(), Some("ap_core_jtag"));
    }

    #[test]
    fn the_outer_line_alone_gives_the_tool_arguments_not_bash_ones() {
        let cmds = ["bash -c cd /tmp/d && quartus_map -c ap_core_jtag ap_core 2>&1"];
        let (p, r) = extract_project_and_revision(&cmds);
        assert_eq!(p.as_deref(), Some("ap_core"));
        assert_eq!(r.as_deref(), Some("ap_core_jtag"));
    }

    #[test]
    fn ssh_wrapped_quoted_chains_and_qpf_arguments_still_parse() {
        let cmds = [
            "ssh host cd '/tmp/s' && '/q/bin/quartus_sh' -t apf/build_id_gen.tcl && /q/bin/quartus_map --read_settings_files=on -c ap_core_jtag ap_core && '/q/bin/quartus_sta' -t ../x.tcl > o.log 2>&1",
            "quartus_sh --flow compile src/fpga/ap_core.qpf",
        ];
        let (p, r) = extract_project_and_revision(&cmds);
        assert_eq!(p.as_deref(), Some("ap_core"));
        assert_eq!(r.as_deref(), Some("ap_core_jtag"));
        let (p, r) =
            extract_project_and_revision(&["quartus_sh --flow compile src/fpga/ap_core.qpf"]);
        assert_eq!(p.as_deref(), Some("ap_core.qpf"));
        assert_eq!(r, None);
        assert_eq!(
            extract_project_and_revision(&["bash -c sleep 5"]),
            (None, None)
        );
    }
}

struct ParsedTelemetryBlock {
    is_apdt_job: bool,
    job_id: Option<String>,
    label: Option<String>,
    started_at: Option<String>,
    remote_dir: Option<String>,
    project_subdir: Option<String>,
    agent: Option<String>,
    project_name: Option<String>,
    git_branch: Option<String>,
    ext_pid: Option<u32>,
    ext_cwd: Option<String>,
    flow_rpt_lines: Vec<String>,
    milestone_lines: Vec<String>,
    item_lines: Vec<String>,
    waiting_lines: Vec<String>,
    log_tail: Vec<String>,
}

pub fn parse_active_fits(stdout: &str) -> Vec<ActiveFitSummary> {
    let proc_rows = collect_tagged_processes(stdout);

    let mut blocks: Vec<ParsedTelemetryBlock> = Vec::new();
    let mut cur: Option<ParsedTelemetryBlock> = None;
    for raw in extract_section(stdout, "FIT_TELEMETRY") {
        if let Some(rest) = raw.strip_prefix("FIT_JOB\t") {
            let cols: Vec<&str> = rest.split('\t').collect();
            cur = Some(ParsedTelemetryBlock {
                is_apdt_job: true,
                job_id: cols
                    .first()
                    .map(|s| s.trim())
                    .filter(|s| !s.is_empty())
                    .map(str::to_string),
                label: cols
                    .get(1)
                    .map(|s| s.trim())
                    .filter(|s| !s.is_empty())
                    .map(str::to_string),
                started_at: cols
                    .get(2)
                    .map(|s| s.trim())
                    .filter(|s| !s.is_empty())
                    .map(str::to_string),
                remote_dir: cols
                    .get(3)
                    .map(|s| s.trim())
                    .filter(|s| !s.is_empty())
                    .map(str::to_string),
                project_subdir: cols
                    .get(4)
                    .map(|s| s.trim())
                    .filter(|s| !s.is_empty())
                    .map(str::to_string),
                agent: cols
                    .get(5)
                    .map(|s| s.trim())
                    .filter(|s| !s.is_empty())
                    .map(str::to_string),
                project_name: cols
                    .get(6)
                    .map(|s| s.trim())
                    .filter(|s| !s.is_empty())
                    .map(str::to_string),
                git_branch: cols
                    .get(7)
                    .map(|s| s.trim())
                    .filter(|s| !s.is_empty())
                    .map(str::to_string),
                ext_pid: None,
                ext_cwd: None,
                flow_rpt_lines: Vec::new(),
                milestone_lines: Vec::new(),
                item_lines: Vec::new(),
                waiting_lines: Vec::new(),
                log_tail: Vec::new(),
            });
        } else if let Some(rest) = raw.strip_prefix("FIT_EXT\t") {
            let cols: Vec<&str> = rest.split('\t').collect();
            cur = Some(ParsedTelemetryBlock {
                is_apdt_job: false,
                job_id: None,
                label: None,
                started_at: None,
                remote_dir: None,
                project_subdir: None,
                agent: None,
                project_name: cols
                    .get(2)
                    .map(|s| s.trim())
                    .filter(|s| !s.is_empty())
                    .map(str::to_string),
                git_branch: cols
                    .get(3)
                    .map(|s| s.trim())
                    .filter(|s| !s.is_empty())
                    .map(str::to_string),
                ext_pid: cols.first().and_then(|s| s.trim().parse::<u32>().ok()),
                ext_cwd: cols
                    .get(1)
                    .map(|s| s.trim())
                    .filter(|s| !s.is_empty())
                    .map(str::to_string),
                flow_rpt_lines: Vec::new(),
                milestone_lines: Vec::new(),
                item_lines: Vec::new(),
                waiting_lines: Vec::new(),
                log_tail: Vec::new(),
            });
        } else if raw == "FIT_END" {
            if let Some(done) = cur.take() {
                blocks.push(done);
            }
        } else if let Some(ref mut b) = cur {
            if let Some(line) = raw.strip_prefix("RPT\t") {
                b.flow_rpt_lines.push(line.to_string());
            } else if let Some(line) = raw.strip_prefix("MIL\t") {
                b.milestone_lines.push(line.to_string());
            } else if let Some(line) = raw.strip_prefix("ITEM\t") {
                b.item_lines.push(line.to_string());
            } else if let Some(line) = raw.strip_prefix("WAIT\t") {
                b.waiting_lines.push(line.to_string());
            } else if let Some(line) = raw.strip_prefix("TAIL\t") {
                b.log_tail.push(line.to_string());
            }
        }
    }
    if let Some(done) = cur.take() {
        blocks.push(done);
    }

    let pid_set: BTreeMap<u32, usize> = proc_rows
        .iter()
        .enumerate()
        .map(|(i, (pid, _, _))| (*pid, i))
        .collect();

    let ext_root_for = |idx: usize| -> u32 {
        let (mut pid, mut ppid, _) = proc_rows[idx];
        let mut guard = 0usize;
        while guard < 16 && pid_set.contains_key(&ppid) {
            let parent_idx = pid_set[&ppid];
            pid = proc_rows[parent_idx].0;
            ppid = proc_rows[parent_idx].1;
            guard += 1;
        }
        pid
    };

    struct FitGroup {
        key: String,
        source: String,
        job_id: Option<String>,
        label: Option<String>,
        proc_indices: Vec<usize>,
    }

    let mut groups: Vec<FitGroup> = Vec::new();
    let mut group_idx_by_key: BTreeMap<String, usize> = BTreeMap::new();

    for (idx, (_, _, info)) in proc_rows.iter().enumerate() {
        let (key, source, job_id, label) = if info.source == "apdt" {
            let jid = info
                .job_id
                .clone()
                .unwrap_or_else(|| format!("apdt-{}", info.pid));
            (
                format!("apdt:{jid}"),
                "apdt".to_string(),
                info.job_id.clone(),
                info.job_label.clone(),
            )
        } else {
            let root = ext_root_for(idx);
            (format!("ext:{root}"), "external".to_string(), None, None)
        };
        if let Some(&gi) = group_idx_by_key.get(&key) {
            groups[gi].proc_indices.push(idx);
        } else {
            let gi = groups.len();
            group_idx_by_key.insert(key.clone(), gi);
            groups.push(FitGroup {
                key,
                source,
                job_id,
                label,
                proc_indices: vec![idx],
            });
        }
    }

    for blk in &blocks {
        if blk.is_apdt_job
            && let Some(ref jid) = blk.job_id
        {
            let key = format!("apdt:{jid}");
            if !group_idx_by_key.contains_key(&key) {
                let gi = groups.len();
                group_idx_by_key.insert(key.clone(), gi);
                groups.push(FitGroup {
                    key,
                    source: "apdt".to_string(),
                    job_id: Some(jid.clone()),
                    label: blk.label.clone(),
                    proc_indices: Vec::new(),
                });
            }
        }
    }

    struct JobMetaEntry {
        state: String,
        label: Option<String>,
        remote_dir: Option<String>,
        started_at: Option<String>,
        agent: Option<String>,
        project_name: Option<String>,
        git_branch: Option<String>,
    }

    let jobs_meta: BTreeMap<String, JobMetaEntry> = extract_section(stdout, "JOBS")
        .into_iter()
        .filter_map(|line| {
            let parts: Vec<&str> = line.splitn(15, '|').collect();
            let jid = parts.first()?.trim();
            if jid.is_empty() {
                return None;
            }
            Some((
                jid.to_string(),
                JobMetaEntry {
                    state: parts
                        .get(1)
                        .map(|s| s.trim())
                        .unwrap_or("running")
                        .to_string(),
                    label: parts
                        .get(2)
                        .map(|s| s.trim())
                        .filter(|s| !s.is_empty())
                        .map(str::to_string),
                    remote_dir: parts
                        .get(3)
                        .map(|s| s.trim())
                        .filter(|s| !s.is_empty())
                        .map(str::to_string),
                    started_at: parts
                        .get(6)
                        .map(|s| s.trim())
                        .filter(|s| !s.is_empty())
                        .map(str::to_string),
                    agent: parts
                        .get(8)
                        .map(|s| s.trim())
                        .filter(|s| !s.is_empty())
                        .map(str::to_string),
                    project_name: parts
                        .get(9)
                        .map(|s| s.trim())
                        .filter(|s| !s.is_empty())
                        .map(str::to_string),
                    git_branch: parts
                        .get(10)
                        .map(|s| s.trim())
                        .filter(|s| !s.is_empty())
                        .map(str::to_string),
                },
            ))
        })
        .collect();

    let mut out = Vec::with_capacity(groups.len());

    for g in groups {
        let group_pids: Vec<u32> = g.proc_indices.iter().map(|&i| proc_rows[i].0).collect();
        let group_procs: Vec<&VmProcessInfo> =
            g.proc_indices.iter().map(|&i| &proc_rows[i].2).collect();

        let matched_block = if let Some(ref jid) = g.job_id {
            blocks
                .iter()
                .find(|b| b.is_apdt_job && b.job_id.as_deref() == Some(jid.as_str()))
        } else {
            blocks
                .iter()
                .find(|b| !b.is_apdt_job && b.ext_pid.is_some_and(|ep| group_pids.contains(&ep)))
        };

        let meta_entry = g.job_id.as_deref().and_then(|jid| jobs_meta.get(jid));
        let owner = group_procs
            .first()
            .map(|p| p.user.clone())
            .unwrap_or_else(|| "vm".to_string());
        let label = g
            .label
            .clone()
            .or_else(|| matched_block.and_then(|b| b.label.clone()))
            .or_else(|| meta_entry.and_then(|m| m.label.clone()));
        let started_at = matched_block
            .and_then(|b| b.started_at.clone())
            .or_else(|| meta_entry.and_then(|m| m.started_at.clone()));
        let remote_dir = matched_block
            .and_then(|b| match (&b.remote_dir, &b.project_subdir) {
                (Some(rd), Some(sub)) => Some(format!("{}/{}", rd.trim_end_matches('/'), sub)),
                (Some(rd), None) => Some(rd.clone()),
                _ => b.ext_cwd.clone(),
            })
            .or_else(|| meta_entry.and_then(|m| m.remote_dir.clone()));

        let cmds: Vec<&str> = group_procs.iter().map(|p| p.command.as_str()).collect();
        let (project, revision) = extract_project_and_revision(&cmds);

        let rpt_refs: Vec<&str> = matched_block
            .map(|b| b.flow_rpt_lines.iter().map(String::as_str).collect())
            .unwrap_or_default();
        let rpt_phases = parse_flow_rpt_elapsed(&rpt_refs);

        let mil_refs: Vec<&str> = matched_block
            .map(|b| b.milestone_lines.iter().map(String::as_str).collect())
            .unwrap_or_default();
        let mut log_snap = parse_fit_log_milestones(&mil_refs);

        // Identify currently running phase(s) from child processes (prefer non-quartus_sh leaf tools).
        let mut active_proc_phases: Vec<(&'static str, &'static str, &VmProcessInfo)> = Vec::new();
        for proc in &group_procs {
            if let Some((pid_id, pid_lbl)) = canonical_phase_for_name(&proc.command) {
                active_proc_phases.push((pid_id, pid_lbl, proc));
            }
        }
        let active_proc_phase = active_proc_phases.last().copied();

        let is_flow_compile = cmds.iter().any(|c| c.contains("--flow compile"))
            || !rpt_phases.is_empty()
            || log_snap.phases.len() > 1;
        let is_mif_flow = !is_flow_compile
            && cmds
                .iter()
                .any(|c| c.contains("quartus_cdb") || c.contains("--update_mif"));

        let mut skeleton: Vec<(&'static str, &'static str)> = if is_mif_flow {
            vec![("cdb", "MIF / DB Update"), ("asm", "Assembler")]
        } else if is_flow_compile {
            vec![
                ("map", "Analysis & Synthesis"),
                ("fit", "Fitter"),
                ("asm", "Assembler"),
                ("sta", "Timing Analyzer"),
            ]
        } else if let Some((aid, albl, _)) = active_proc_phase {
            vec![(aid, albl)]
        } else {
            vec![
                ("map", "Analysis & Synthesis"),
                ("fit", "Fitter"),
                ("asm", "Assembler"),
                ("sta", "Timing Analyzer"),
            ]
        };

        let has_eda = rpt_phases.iter().any(|p| p.id == "eda")
            || log_snap.phases.contains_key("eda")
            || active_proc_phases.iter().any(|(id, _, _)| *id == "eda");
        if has_eda && !skeleton.iter().any(|(id, _)| *id == "eda") {
            skeleton.push(("eda", "EDA Netlist Writer"));
        }

        let active_skel_pos = active_proc_phases
            .iter()
            .filter_map(|(aid, _, _)| skeleton.iter().position(|(id, _)| *id == *aid))
            .min();

        let mut phases: Vec<FitPhaseInfo> = Vec::with_capacity(skeleton.len());
        for (pos, (pid_id, pid_label)) in skeleton.iter().enumerate() {
            let rpt_match = rpt_phases.iter().find(|p| p.id == *pid_id);
            let log_match = log_snap.phases.get(*pid_id);
            let cur_proc_match = active_proc_phases
                .iter()
                .rev()
                .find(|(id, _, _)| *id == *pid_id)
                .map(|(_, _, p)| *p);

            let mut state = "pending".to_string();
            let mut elapsed: Option<String> = None;
            let mut elapsed_secs: Option<u64> = None;
            let mut avg_processors: Option<String> = None;
            let mut peak_memory: Option<String> = None;
            let mut detail: Option<String> = None;

            if let Some(rp) = rpt_match {
                state = "done".to_string();
                elapsed = rp.elapsed.clone();
                elapsed_secs = rp.elapsed_secs;
                avg_processors = rp.avg_processors.clone();
                peak_memory = rp.peak_memory.clone();
            }
            if let Some(lp) = log_match {
                if state != "done" {
                    state = lp.state.clone();
                }
                if elapsed.is_none() {
                    elapsed = lp.elapsed.clone();
                    elapsed_secs = lp.elapsed_secs;
                }
                if lp.detail.is_some() {
                    detail = lp.detail.clone();
                }
            }
            if let Some(aproc) = cur_proc_match {
                state = "running".to_string();
                if let Some(secs) = parse_elapsed_secs(&aproc.elapsed) {
                    elapsed_secs = Some(secs);
                    elapsed = Some(format_elapsed_hms(secs));
                } else {
                    elapsed = Some(aproc.elapsed.clone());
                }
                detail = log_snap.current_step.clone().or(detail);
            } else if state == "pending"
                && let Some(cur_pos) = active_skel_pos
                && pos < cur_pos
            {
                state = "done".to_string();
            }

            phases.push(FitPhaseInfo {
                id: (*pid_id).to_string(),
                label: (*pid_label).to_string(),
                state,
                elapsed,
                elapsed_secs,
                avg_processors,
                peak_memory,
                detail,
            });
        }

        let current_phase_ref = phases
            .iter()
            .find(|p| p.state == "running")
            .or_else(|| phases.iter().rfind(|p| p.state == "done"));
        let current_phase = current_phase_ref.map(|p| p.id.clone());
        let current_phase_label = current_phase_ref.map(|p| p.label.clone());

        let sh_proc = group_procs
            .iter()
            .find(|p| p.command.contains("quartus_sh"));
        let total_elapsed_secs = sh_proc
            .and_then(|p| parse_elapsed_secs(&p.elapsed))
            .or_else(|| {
                let sum: u64 = phases.iter().filter_map(|p| p.elapsed_secs).sum();
                if sum > 0 { Some(sum) } else { None }
            });
        let total_elapsed = sh_proc
            .map(|p| {
                parse_elapsed_secs(&p.elapsed)
                    .map(format_elapsed_hms)
                    .unwrap_or_else(|| p.elapsed.clone())
            })
            .or_else(|| total_elapsed_secs.map(format_elapsed_hms));

        let total_cpu_percent: f64 = group_procs.iter().map(|p| p.cpu_percent).sum();
        let total_mem_percent: f64 = group_procs.iter().map(|p| p.mem_percent).sum();

        let state = meta_entry.map(|m| m.state.clone()).unwrap_or_else(|| {
            if !group_procs.is_empty() {
                "running".to_string()
            } else {
                "queued".to_string()
            }
        });

        let agent = matched_block
            .and_then(|b| b.agent.clone())
            .or_else(|| meta_entry.and_then(|m| m.agent.clone()))
            .or_else(|| (g.source == "apdt").then(|| "apdt".to_string()));
        let project_name = matched_block
            .and_then(|b| b.project_name.clone())
            .or_else(|| meta_entry.and_then(|m| m.project_name.clone()));
        let git_branch = matched_block
            .and_then(|b| b.git_branch.clone())
            .or_else(|| meta_entry.and_then(|m| m.git_branch.clone()));

        let mut details: Vec<FitDetailItem> = Vec::new();
        if let Some(ref ag) = agent {
            details.push(FitDetailItem {
                label: "Caller Agent".to_string(),
                value: ag.clone(),
            });
        }
        if let Some(ref pn) = project_name {
            details.push(FitDetailItem {
                label: "Repository / Project".to_string(),
                value: pn.clone(),
            });
        }
        if let Some(ref br) = git_branch {
            details.push(FitDetailItem {
                label: "Git Branch".to_string(),
                value: br.clone(),
            });
        }
        if let Some(ref jid) = g.job_id {
            details.push(FitDetailItem {
                label: "Job ID".to_string(),
                value: jid.clone(),
            });
        }
        if let Some(ref rd) = remote_dir {
            details.push(FitDetailItem {
                label: "Build Directory".to_string(),
                value: rd.clone(),
            });
        }
        if let Some(ref sa) = started_at {
            details.push(FitDetailItem {
                label: "Started At".to_string(),
                value: sa.clone(),
            });
        }
        if log_snap.crit_warn_count > 0 || log_snap.error_count > 0 {
            details.push(FitDetailItem {
                label: "Log Diagnostics".to_string(),
                value: format!(
                    "{} errors · {} critical warnings",
                    log_snap.error_count, log_snap.crit_warn_count
                ),
            });
        }
        details.append(&mut log_snap.extra_details);
        if let Some(sh) = sh_proc {
            details.push(FitDetailItem {
                label: "Flow Command".to_string(),
                value: sh.command.clone(),
            });
        }

        let (items, waiting_on) = matched_block.map_or((None, None), |b| {
            (
                crate::quartus_registry::parse_items(&b.item_lines),
                crate::quartus_events::waiting_summary(&b.waiting_lines),
            )
        });
        let _key = g.key;
        out.push(ActiveFitSummary {
            source: g.source,
            job_id: g.job_id,
            label,
            agent,
            project_name,
            git_branch,
            project,
            revision,
            owner,
            remote_dir,
            state,
            current_phase,
            current_phase_label,
            current_step: log_snap.current_step,
            total_elapsed,
            total_elapsed_secs,
            total_cpu_percent,
            total_mem_percent,
            process_count: group_procs.len(),
            started_at,
            phases,
            details,
            log_tail: matched_block
                .map(|b| b.log_tail.clone())
                .unwrap_or_default(),
            pids: group_pids,
            items_label: items.as_ref().map(crate::quartus_registry::items_label),
            items_done: items.as_ref().map(|i| i.done),
            items_total: items.as_ref().and_then(|i| i.total),
            waiting_on,
        });
    }

    out
}

pub(crate) fn parse_env_kv(lines: &[&str]) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for line in lines {
        if let Some((k, v)) = line.split_once('=') {
            let kt = k.trim();
            if !kt.is_empty() {
                map.insert(kt.to_string(), v.trim().to_string());
            }
        }
    }
    map
}

pub(crate) fn extract_section(stdout: &str, tag: &str) -> Vec<String> {
    let start = format!("---APDT_{tag}_START---");
    let end = format!("---APDT_{tag}_END---");
    let mut capturing = false;
    let mut out = Vec::new();
    for line in stdout.lines() {
        if line == start {
            capturing = true;
            continue;
        }
        if capturing {
            if line == end {
                break;
            }
            if let Some(prefix) = line.strip_suffix(&end) {
                if !prefix.is_empty() {
                    out.push(prefix.to_string());
                }
                break;
            }
            out.push(line.to_string());
        }
    }
    out
}

/// Start a queued job now, past the queue order and the capacity limits, so it runs in parallel
/// with whatever is already running. Only the named job is touched: its own job directory gets a
/// `force_start` marker that its `run.sh` admission loop honours within a couple of seconds.
/// Fails when the job is not queued. Returns the job status after the request.
pub fn force_start_job<T: SshTransport>(
    transport: &T,
    cfg_dir: &Path,
    input: &FitStatusInput,
) -> Result<FitStatusResult, TauError> {
    let raw_id = input
        .job_id
        .as_deref()
        .ok_or_else(|| TauError::e(ErrorCode::InvalidPathReference, "start-now needs a job_id."))?;
    let job_id = validate_job_id(raw_id)?;
    let cfg = read_vm_config(cfg_dir)?;
    let conn = conn_from_cfg_and_overrides(
        &cfg,
        input.host.as_deref(),
        input.port,
        input.identity_file.as_deref(),
    )?;
    let mut home_cache = None;
    let raw_jobs = validate_remote_path(
        cfg.jobs_dir.as_deref().unwrap_or(DEFAULT_JOBS_DIR),
        "jobs_dir",
    )?;
    let jobs_dir = expand_remote_tilde(transport, &conn, &raw_jobs, &mut home_cache)?;
    let job_dir = format!("{}/{job_id}", jobs_dir.trim_end_matches('/'));
    let script = format!(
        "META={qmeta}\n\
         if [ ! -f \"$META\" ]; then echo 'APDT_FORCE=missing'; exit 0; fi\n\
         ST=$(awk -F= '/^STATE=/{{print $2}}' \"$META\" 2>/dev/null)\n\
         if [ \"$ST\" != 'queued' ]; then echo \"APDT_FORCE=not_queued:$ST\"; exit 0; fi\n\
         touch {qforce}\n\
         i=0\n\
         while [ \"$i\" -lt 10 ]; do\n\
           ST=$(awk -F= '/^STATE=/{{print $2}}' \"$META\" 2>/dev/null)\n\
           if [ \"$ST\" != 'queued' ]; then break; fi\n\
           sleep 1; i=$((i+1))\n\
         done\n\
         echo 'APDT_FORCE=requested'\n",
        qmeta = shell_quote(&format!("{job_dir}/meta.env")),
        qforce = shell_quote(&format!("{job_dir}/force_start")),
    );
    let out = transport.run_ssh(&conn, &script)?;
    if out.status != 0 {
        return Err(TauError::e(
            ErrorCode::Io,
            format!(
                "SSH start-now failed (exit {}): {}",
                out.status,
                out.stderr.trim()
            ),
        ));
    }
    let verdict = out
        .stdout
        .lines()
        .find_map(|l| l.trim().strip_prefix("APDT_FORCE="))
        .unwrap_or("")
        .to_string();
    if verdict == "missing" {
        return Err(TauError::e(
            ErrorCode::InvalidPathReference,
            format!("job {job_id} has no record on the VM."),
        ));
    }
    if let Some(state) = verdict.strip_prefix("not_queued:") {
        return Err(TauError::e(
            ErrorCode::InvalidPathReference,
            format!(
                "job {job_id} is {} and not queued, so there is nothing to start.",
                if state.is_empty() {
                    "not waiting"
                } else {
                    state
                }
            ),
        ));
    }
    check_status(
        transport,
        cfg_dir,
        &FitStatusInput {
            host: input.host.clone(),
            port: input.port,
            identity_file: input.identity_file.clone(),
            job_id: Some(job_id),
            tail_lines: Some(0),
            ..Default::default()
        },
    )
}

/// Put the listed queued jobs in this order at the front of the line (first id runs first when a slot frees).
/// Each listed job that is still queued gets a `rank` file; queued jobs that are not listed lose any old rank
/// and follow in arrival order. Jobs that are not queued (already running, finished, unknown) are skipped.
/// Never starts, pauses or cancels anything. Returns the job list with the new order in `queue_rank`.
pub fn reorder_queue<T: SshTransport>(
    transport: &T,
    cfg_dir: &Path,
    host: Option<&str>,
    port: Option<u16>,
    identity_file: Option<&str>,
    job_ids: &[String],
) -> Result<FitStatusResult, TauError> {
    if job_ids.is_empty() {
        return Err(TauError::e(
            ErrorCode::InvalidPathReference,
            "reorder needs at least one job id, in the order the jobs should run.",
        ));
    }
    let mut ids: Vec<String> = Vec::new();
    for raw in job_ids {
        let id = validate_job_id(raw)?;
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    let cfg = read_vm_config(cfg_dir)?;
    let conn = conn_from_cfg_and_overrides(&cfg, host, port, identity_file)?;
    let mut home_cache = None;
    let raw_jobs = validate_remote_path(
        cfg.jobs_dir.as_deref().unwrap_or(DEFAULT_JOBS_DIR),
        "jobs_dir",
    )?;
    let jobs_dir = expand_remote_tilde(transport, &conn, &raw_jobs, &mut home_cache)?;
    let script = format!(
        "JD={qjobs}\n\
         is_queued() {{ [ -f \"$JD/$1/meta.env\" ] && [ ! -f \"$JD/$1/exit_code\" ] && [ ! -f \"$JD/$1/canceled\" ] && [ \"$(awk -F= '/^STATE=/{{print $2}}' \"$JD/$1/meta.env\" 2>/dev/null)\" = 'queued' ]; }}\n\
         i=0\n\
         for id in {ids}; do\n\
           if is_queued \"$id\"; then i=$((i+1)); printf '%06d' \"$i\" > \"$JD/$id/rank.tmp\" && mv \"$JD/$id/rank.tmp\" \"$JD/$id/rank\"; fi\n\
         done\n\
         for d in \"$JD\"/*/; do\n\
           id=$(basename \"$d\")\n\
           case \" {ids} \" in *\" $id \"*) continue ;; esac\n\
           [ -f \"$JD/$id/rank\" ] && rm -f \"$JD/$id/rank\"\n\
         done\n\
         echo \"APDT_REORDER=$i\"\n",
        qjobs = shell_quote(jobs_dir.trim_end_matches('/')),
        ids = ids.join(" "),
    );
    let out = transport.run_ssh(&conn, &script)?;
    if out.status != 0 {
        return Err(TauError::e(
            ErrorCode::Io,
            format!(
                "SSH reorder failed (exit {}): {}",
                out.status,
                out.stderr.trim()
            ),
        ));
    }
    let placed = out
        .stdout
        .lines()
        .find_map(|l| l.trim().strip_prefix("APDT_REORDER="))
        .and_then(|n| n.parse::<usize>().ok())
        .unwrap_or(0);
    if placed == 0 {
        return Err(TauError::e(
            ErrorCode::InvalidPathReference,
            "none of the listed jobs is queued, so there is no queue order to change.",
        ));
    }
    check_status(
        transport,
        cfg_dir,
        &FitStatusInput {
            host: host.map(str::to_string),
            port,
            identity_file: identity_file.map(str::to_string),
            ..Default::default()
        },
    )
}

/// Pause or resume ONE job on the VM. A queued job gets a `hold` marker (its `run.sh` admission loop
/// parks its ticket, so the jobs behind it can start, and re-queues it in its old place on resume). A
/// running job has its whole process group frozen with `SIGSTOP` (`SIGCONT` resumes it), keeping its
/// memory; the time spent paused is recorded so the time it really ran can be told. Fails for a job that
/// is not queued or running, for one adopted from outside apdt (its wrapper is not Quartus), and for a
/// resume of a job that is not paused. Returns the job status after the change.
pub fn pause_job<T: SshTransport>(
    transport: &T,
    cfg_dir: &Path,
    input: &FitStatusInput,
    resume: bool,
) -> Result<FitStatusResult, TauError> {
    let verb = if resume { "resume" } else { "pause" };
    let raw_id = input.job_id.as_deref().ok_or_else(|| {
        TauError::e(
            ErrorCode::InvalidPathReference,
            format!("{verb} needs a job_id."),
        )
    })?;
    let job_id = validate_job_id(raw_id)?;
    let cfg = read_vm_config(cfg_dir)?;
    let conn = conn_from_cfg_and_overrides(
        &cfg,
        input.host.as_deref(),
        input.port,
        input.identity_file.as_deref(),
    )?;
    let mut home_cache = None;
    let raw_jobs = validate_remote_path(
        cfg.jobs_dir.as_deref().unwrap_or(DEFAULT_JOBS_DIR),
        "jobs_dir",
    )?;
    let jobs_dir = expand_remote_tilde(transport, &conn, &raw_jobs, &mut home_cache)?;
    let job_dir = format!("{}/{job_id}", jobs_dir.trim_end_matches('/'));
    let common = format!(
        "META={qmeta}\n\
         if [ ! -f \"$META\" ]; then echo 'APDT_PAUSE=missing'; exit 0; fi\n\
         ST=$(awk -F= '/^STATE=/{{print $2}}' \"$META\" 2>/dev/null)\n\
         WPID=$(awk -F= '/^WRAPPER_PID=/{{print $2}}' \"$META\" 2>/dev/null)\n\
         if [ -f {qec} ] || [ -f {qcan} ]; then echo 'APDT_PAUSE=not_active'; exit 0; fi\n\
         if grep -q '\"adopted\":true' \"$META\" 2>/dev/null; then echo 'APDT_PAUSE=adopted'; exit 0; fi\n",
        qmeta = shell_quote(&format!("{job_dir}/meta.env")),
        qec = shell_quote(&format!("{job_dir}/exit_code")),
        qcan = shell_quote(&format!("{job_dir}/canceled")),
    );
    let action = if resume {
        format!(
            "if [ -f {qhold} ]; then rm -f {qhold}; echo 'APDT_PAUSE=resumed'; exit 0; fi\n\
             if [ -f {qpz} ]; then\n\
               SINCE=$(cat {qpz} 2>/dev/null); TOT=$(cat {qpzt} 2>/dev/null); NOW=$(date +%s)\n\
               echo $(( ${{TOT:-0}} + NOW - ${{SINCE:-NOW}} )) > {qpzt}\n\
               if [ -n \"$WPID\" ]; then kill -CONT -\"$WPID\" 2>/dev/null || kill -CONT \"$WPID\" 2>/dev/null || true; fi\n\
               rm -f {qpz}\n\
               echo 'APDT_PAUSE=resumed'; exit 0\n\
             fi\n\
             echo 'APDT_PAUSE=not_paused'\n",
            qhold = shell_quote(&format!("{job_dir}/hold")),
            qpz = shell_quote(&format!("{job_dir}/paused")),
            qpzt = shell_quote(&format!("{job_dir}/paused_total")),
        )
    } else {
        format!(
            "if [ -f {qhold} ] || [ -f {qpz} ]; then echo 'APDT_PAUSE=already'; exit 0; fi\n\
             if [ \"$ST\" = 'queued' ]; then touch {qhold}; echo 'APDT_PAUSE=paused'; exit 0; fi\n\
             if [ \"$ST\" = 'running' ] && [ -n \"$WPID\" ] && kill -0 \"$WPID\" 2>/dev/null; then\n\
               date +%s > {qpz}\n\
               kill -STOP -\"$WPID\" 2>/dev/null || kill -STOP \"$WPID\" 2>/dev/null || true\n\
               echo 'APDT_PAUSE=paused'; exit 0\n\
             fi\n\
             echo 'APDT_PAUSE=not_active'\n",
            qhold = shell_quote(&format!("{job_dir}/hold")),
            qpz = shell_quote(&format!("{job_dir}/paused")),
        )
    };
    let out = transport.run_ssh(&conn, &format!("{common}{action}"))?;
    if out.status != 0 {
        return Err(TauError::e(
            ErrorCode::Io,
            format!(
                "SSH {verb} failed (exit {}): {}",
                out.status,
                out.stderr.trim()
            ),
        ));
    }
    let verdict = out
        .stdout
        .lines()
        .find_map(|l| l.trim().strip_prefix("APDT_PAUSE="))
        .unwrap_or("")
        .to_string();
    let refuse = |msg: String| Err(TauError::e(ErrorCode::InvalidPathReference, msg));
    match verdict.as_str() {
        "missing" => return refuse(format!("job {job_id} has no record on the VM.")),
        "not_active" => {
            return refuse(format!(
                "job {job_id} is not queued or running, so there is nothing to {verb}."
            ));
        }
        "adopted" => {
            return refuse(format!(
                "job {job_id} was adopted from a run started outside apdt, so apdt cannot {verb} it."
            ));
        }
        "not_paused" => return refuse(format!("job {job_id} is not paused.")),
        "already" => return refuse(format!("job {job_id} is already paused.")),
        _ => {}
    }
    check_status(
        transport,
        cfg_dir,
        &FitStatusInput {
            host: input.host.clone(),
            port: input.port,
            identity_file: input.identity_file.clone(),
            job_id: Some(job_id),
            tail_lines: Some(0),
            ..Default::default()
        },
    )
}

/// One read-only SSH round trip for a single job: the `status` script plus optional
/// `extras` shell (extra `---APDT_*---` sections). Returns the parsed status and raw stdout.
#[allow(clippy::too_many_arguments)]
pub(crate) fn job_status_roundtrip<T: SshTransport>(
    transport: &T,
    conn: &SshConn,
    lock_file: &str,
    jobs_dir: &str,
    job_id: &str,
    tail_n: usize,
    cancel: bool,
    extras: &str,
) -> Result<(FitStatusResult, String), TauError> {
    let job_dir = format!("{}/{job_id}", jobs_dir.trim_end_matches('/'));
    let cancel_snippet = if cancel {
        format!(
            "touch {qcan}; \
             if [ -f {qcpid} ]; then CPID=$(cat {qcpid} 2>/dev/null); [ -n \"$CPID\" ] && {{ kill -TERM \"$CPID\" 2>/dev/null; kill -CONT \"$CPID\" 2>/dev/null; }} || true; fi; \
             if [ -f {qmeta} ]; then WPID=$(awk -F= '/^WRAPPER_PID=/{{print $2}}' {qmeta} 2>/dev/null); [ -n \"$WPID\" ] && {{ kill -TERM -\"$WPID\" 2>/dev/null || kill -TERM \"$WPID\" 2>/dev/null || true; kill -CONT -\"$WPID\" 2>/dev/null || true; }}; fi;\n",
            qcan = shell_quote(&format!("{job_dir}/canceled")),
            qcpid = shell_quote(&format!("{job_dir}/child.pid")),
            qmeta = shell_quote(&format!("{job_dir}/meta.env")),
        )
    } else {
        String::new()
    };

    let script = format!(
        "{cancel_snippet}\
         echo '---APDT_LOCK_START---'\n\
         {capacity_probe}\
         echo '---APDT_LOCK_END---'\n\
         echo '---APDT_PROCS_START---'\n\
         ps -eo pid=,args= 2>/dev/null | grep -E '{QUARTUS_PROC_REGEX}' | {DEFUNCT_FILTER} || true\n\
         echo '---APDT_PROCS_END---'\n\
         echo '---APDT_META_START---'\n\
         if [ -f {qmeta} ]; then cat {qmeta}; fi\n\
         echo '---APDT_META_END---'\n\
         echo '---APDT_STATUS_START---'\n\
         if [ -f {qec} ]; then printf 'EXIT_CODE=%s\\n' \"$(cat {qec} 2>/dev/null)\"; fi\n\
         if [ -f {qcan} ]; then echo 'CANCELED=1'; else echo 'CANCELED=0'; fi\n\
         WPID=$(awk -F= '/^WRAPPER_PID=/{{print $2}}' {qmeta} 2>/dev/null)\n\
         if [ -n \"$WPID\" ] && kill -0 \"$WPID\" 2>/dev/null; then echo 'ALIVE=1'; else echo 'ALIVE=0'; fi\n\
         PZT=$(cat {qpzt} 2>/dev/null); PZT=${{PZT:-0}}\n\
         if [ -f {qhold} ]; then echo 'PAUSED=1'; elif [ -f {qpz} ]; then echo 'PAUSED=1'; PZS=$(cat {qpz} 2>/dev/null); PZT=$((PZT+$(date +%s)-${{PZS:-0}})); else echo 'PAUSED=0'; fi\n\
         echo \"PAUSED_SECS=$PZT\"\n\
         echo '---APDT_STATUS_END---'\n\
         echo '---APDT_LOG_START---'\n\
         if [ -f {qlog} ] && [ {tail_n} -gt 0 ]; then tail -n {tail_n} {qlog} | awk '{{print}}'; fi\n\
         echo '---APDT_LOG_END---'\n\
         echo '---APDT_ITEMS_START---'\n\
         if [ -f {qlog} ]; then grep -E '^APDT_ITEMS? ' {qlog} 2>/dev/null | tail -n 2000; fi\n\
         echo '---APDT_ITEMS_END---'\n\
         {extras}",
        capacity_probe = capacity_probe(&shell_quote(lock_file)),
        qmeta = shell_quote(&format!("{job_dir}/meta.env")),
        qec = shell_quote(&format!("{job_dir}/exit_code")),
        qcan = shell_quote(&format!("{job_dir}/canceled")),
        qhold = shell_quote(&format!("{job_dir}/hold")),
        qpz = shell_quote(&format!("{job_dir}/paused")),
        qpzt = shell_quote(&format!("{job_dir}/paused_total")),
        qlog = shell_quote(&format!("{job_dir}/fit.log")),
        extras = extras,
    );

    let out = transport.run_ssh(conn, &script)?;
    if out.status != 0 {
        return Err(TauError::e(
            ErrorCode::Io,
            format!(
                "SSH status check failed (exit {}): {}",
                out.status,
                out.stderr.trim()
            ),
        ));
    }

    let lock_lines = extract_section(&out.stdout, "LOCK");
    let lock_refs: Vec<&str> = lock_lines.iter().map(String::as_str).collect();
    let lock_kv = parse_env_kv(&lock_refs);
    let lock_busy = lock_kv.get("LOCK_BUSY").is_some_and(|v| v == "1");
    let lock_holder = lock_kv.get("HOLDER").filter(|s| !s.is_empty()).cloned();
    let capacity = parse_capacity(&lock_kv);
    let external_quartus_procs: Vec<String> = extract_section(&out.stdout, "PROCS")
        .into_iter()
        .filter(|s| !s.trim().is_empty() && !s.contains("<defunct>"))
        .collect();
    let vm_busy = lock_busy || !external_quartus_procs.is_empty();

    let meta_lines = extract_section(&out.stdout, "META");
    if meta_lines.is_empty() {
        return Err(TauError::e(
            ErrorCode::NotFound,
            format!("fit job '{job_id}' not found on {} ({job_dir}).", conn.host),
        ));
    }
    let meta_refs: Vec<&str> = meta_lines.iter().map(String::as_str).collect();
    let meta = parse_env_kv(&meta_refs);

    let st_lines = extract_section(&out.stdout, "STATUS");
    let st_refs: Vec<&str> = st_lines.iter().map(String::as_str).collect();
    let st = parse_env_kv(&st_refs);

    let exit_code = st.get("EXIT_CODE").and_then(|s| s.parse::<i32>().ok());
    let canceled = st.get("CANCELED").is_some_and(|v| v == "1") || cancel;
    let alive = st.get("ALIVE").is_some_and(|v| v == "1");
    let raw_state = meta.get("STATE").map(String::as_str).unwrap_or("unknown");

    let state = if canceled {
        "canceled".to_string()
    } else if let Some(ec) = exit_code {
        if ec == 0 {
            "succeeded".to_string()
        } else {
            "failed".to_string()
        }
    } else if !alive {
        "lost".to_string()
    } else if matches!(raw_state, "queued" | "running") {
        raw_state.to_string()
    } else {
        "running".to_string()
    };

    let log_tail = extract_section(&out.stdout, "LOG");
    let paused = st.get("PAUSED").is_some_and(|v| v == "1")
        && matches!(state.as_str(), "queued" | "running");

    let result = FitStatusResult {
        host: conn.host.clone(),
        vm_busy,
        lock_busy,
        lock_holder,
        capacity,
        external_quartus_procs,
        active_processes: Vec::new(),
        active_fits: Vec::new(),
        resources: None,
        job: Some(FitJobSummary {
            job_id: job_id.to_string(),
            state,
            label: meta.get("LABEL").filter(|s| !s.is_empty()).cloned(),
            agent: meta.get("AGENT").filter(|s| !s.is_empty()).cloned(),
            project_name: meta.get("PROJECT_NAME").filter(|s| !s.is_empty()).cloned(),
            git_branch: meta.get("GIT_BRANCH").filter(|s| !s.is_empty()).cloned(),
            remote_dir: meta.get("REMOTE_DIR").filter(|s| !s.is_empty()).cloned(),
            queued_at: meta.get("QUEUED_AT").filter(|s| !s.is_empty()).cloned(),
            started_at: meta.get("STARTED_AT").filter(|s| !s.is_empty()).cloned(),
            finished_at: meta.get("FINISHED_AT").filter(|s| !s.is_empty()).cloned(),
            exit_code,
            paused,
            paused_secs: st
                .get("PAUSED_SECS")
                .and_then(|v| v.parse::<u64>().ok())
                .unwrap_or(0),
            queue_rank: None,
            queue_ctl: false,
        }),
        log_tail,
        recent_jobs: Vec::new(),
        items: crate::quartus_registry::parse_items(&extract_section(&out.stdout, "ITEMS")),
    };
    Ok((result, out.stdout))
}

pub fn check_status<T: SshTransport>(
    transport: &T,
    cfg_dir: &Path,
    input: &FitStatusInput,
) -> Result<FitStatusResult, TauError> {
    let cfg = read_vm_config(cfg_dir)?;
    let conn = conn_from_cfg_and_overrides(
        &cfg,
        input.host.as_deref(),
        input.port,
        input.identity_file.as_deref(),
    )?;
    let mut home_cache = None;
    let raw_lock = validate_remote_path(
        cfg.lock_file.as_deref().unwrap_or(DEFAULT_LOCK_FILE),
        "lock_file",
    )?;
    let lock_file = expand_remote_tilde(transport, &conn, &raw_lock, &mut home_cache)?;
    let raw_jobs = validate_remote_path(
        cfg.jobs_dir.as_deref().unwrap_or(DEFAULT_JOBS_DIR),
        "jobs_dir",
    )?;
    let jobs_dir = expand_remote_tilde(transport, &conn, &raw_jobs, &mut home_cache)?;
    let tail_n = input
        .tail_lines
        .unwrap_or(DEFAULT_TAIL_LINES)
        .min(MAX_TAIL_LINES);

    if let Some(ref raw_id) = input.job_id {
        let job_id = validate_job_id(raw_id)?;
        let (res, _) = job_status_roundtrip(
            transport,
            &conn,
            &lock_file,
            &jobs_dir,
            &job_id,
            tail_n,
            input.cancel,
            "",
        )?;
        return Ok(res);
    }

    let remote_base = validate_remote_path(
        cfg.remote_base_dir
            .as_deref()
            .unwrap_or("/tmp/apdt-quartus-builds"),
        "remote_base_dir",
    )?;

    let limit = input
        .limit
        .unwrap_or(DEFAULT_STATUS_LIMIT)
        .clamp(1, MAX_STATUS_LIMIT);
    let state_filter = input
        .state
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase);
    if let Some(ref st) = state_filter
        && !matches!(
            st.as_str(),
            "queued" | "running" | "succeeded" | "failed" | "canceled" | "lost"
        )
    {
        return Err(TauError::e(
            ErrorCode::InvalidPathReference,
            format!(
                "invalid state filter '{st}' (expected queued, running, succeeded, failed, canceled or lost)."
            ),
        ));
    }
    let label_prefix = input
        .label_prefix
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let mut project_filter = input
        .project
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let mut agent_filter: Option<String> = None;
    if input.mine {
        agent_filter = Some(detect_caller_agent(None));
        if project_filter.is_none() {
            project_filter = detect_git_project_and_branch(None).0;
        }
    }
    let filtered = state_filter.is_some()
        || label_prefix.is_some()
        || project_filter.is_some()
        || agent_filter.is_some();
    // Filters are applied client-side, so scan the newest MAX jobs when any is set.
    let scan_n = if filtered { MAX_STATUS_LIMIT } else { limit };

    // List recent jobs, lock state, active process owners, phase telemetry & VM resources when no job_id is given.
    let list_script = format!(
        "echo '---APDT_LOCK_START---'\n\
         {capacity_probe}\
         echo '---APDT_LOCK_END---'\n\
         echo '---APDT_PROCS_START---'\n\
         ps -eo pid=,args= 2>/dev/null | grep -E '{QUARTUS_PROC_REGEX}' | {DEFUNCT_FILTER} || true\n\
         echo '---APDT_PROCS_END---'\n\
         echo '---APDT_JOBS_START---'\n\
         if [ -d {qjobs} ]; then\n\
           for d in $(ls -1t {qjobs} 2>/dev/null | head -n {scan_n}); do\n\
             m={qjobs}/\"$d\"/meta.env\n\
             [ -f \"$m\" ] || continue\n\
             st=$(awk -F= '/^STATE=/{{print $2}}' \"$m\" 2>/dev/null)\n\
             lb=$(awk -F= '/^LABEL=/{{print $2}}' \"$m\" 2>/dev/null)\n\
             rd=$(awk -F= '/^REMOTE_DIR=/{{print $2}}' \"$m\" 2>/dev/null)\n\
             qa=$(awk -F= '/^QUEUED_AT=/{{print $2}}' \"$m\" 2>/dev/null)\n\
             sa=$(awk -F= '/^STARTED_AT=/{{print $2}}' \"$m\" 2>/dev/null)\n\
             fa=$(awk -F= '/^FINISHED_AT=/{{print $2}}' \"$m\" 2>/dev/null)\n\
             ag=$(awk -F= '/^AGENT=/{{print $2}}' \"$m\" 2>/dev/null)\n\
             pn=$(awk -F= '/^PROJECT_NAME=/{{print $2}}' \"$m\" 2>/dev/null)\n\
             gb=$(awk -F= '/^GIT_BRANCH=/{{print $2}}' \"$m\" 2>/dev/null)\n\
             ec=''\n\
             [ -f {qjobs}/\"$d\"/exit_code ] && ec=$(cat {qjobs}/\"$d\"/exit_code 2>/dev/null)\n\
             wp=$(awk -F= '/^WRAPPER_PID=/{{print $2}}' \"$m\" 2>/dev/null)\n\
             al=0; [ -n \"$wp\" ] && kill -0 \"$wp\" 2>/dev/null && al=1\n\
             if [ -f {qjobs}/\"$d\"/canceled ]; then st='canceled'; elif [ -z \"$ec\" ] && [ \"$al\" = \"0\" ] && [ \"$st\" != \"canceled\" ]; then st='lost'; fi\n\
             pz=0; pt=$(cat {qjobs}/\"$d\"/paused_total 2>/dev/null); pt=${{pt:-0}}\n\
             if [ -f {qjobs}/\"$d\"/hold ]; then pz=1; elif [ -f {qjobs}/\"$d\"/paused ]; then pz=1; ps0=$(cat {qjobs}/\"$d\"/paused 2>/dev/null); pt=$((pt+$(date +%s)-${{ps0:-0}})); fi\n\
             rk=$(cat {qjobs}/\"$d\"/rank 2>/dev/null)\n\
             qc=0; grep -q '^QUEUE_CTL=1' \"$m\" 2>/dev/null && qc=1\n\
             printf '%s|%s|%s|%s|%s|%s|%s|%s|%s|%s|%s|%s|%s|%s|%s\\n' \"$d\" \"$st\" \"$lb\" \"$rd\" \"$qa\" \"$ec\" \"$sa\" \"$fa\" \"$ag\" \"$pn\" \"$gb\" \"$pz\" \"$pt\" \"$rk\" \"$qc\"\n\
           done\n\
         fi\n\
         echo '---APDT_JOBS_END---'\n\
         echo '---APDT_JOB_PIDS_START---'\n\
         if [ -d {qjobs} ]; then\n\
           for d in $(ls -1t {qjobs} 2>/dev/null | head -n 20); do\n\
             m={qjobs}/\"$d\"/meta.env\n\
             [ -f \"$m\" ] || continue\n\
             [ -f {qjobs}/\"$d\"/exit_code ] && continue\n\
             lb=$(awk -F= '/^LABEL=/{{print $2}}' \"$m\" 2>/dev/null)\n\
             wp=$(awk -F= '/^WRAPPER_PID=/{{print $2}}' \"$m\" 2>/dev/null)\n\
             cp=''\n\
             [ -f {qjobs}/\"$d\"/child.pid ] && cp=$(cat {qjobs}/\"$d\"/child.pid 2>/dev/null)\n\
             printf '%s\\t%s\\t%s\\t%s\\n' \"$d\" \"$lb\" \"$wp\" \"$cp\"\n\
           done\n\
         fi\n\
         echo '---APDT_JOB_PIDS_END---'\n\
         echo '---APDT_PROC_DETAIL_START---'\n\
         LC_ALL=C ps -eo pid=,ppid=,user=,pcpu=,pmem=,etime=,args= 2>/dev/null | grep -E '{QUARTUS_PROC_REGEX}' | {DEFUNCT_FILTER} || true\n\
         echo '---APDT_PROC_DETAIL_END---'\n\
         echo '---APDT_FIT_TELEMETRY_START---'\n\
         APDT_DIRS='|'\n\
         if [ -d {qjobs} ]; then\n\
           for d in $(ls -1t {qjobs} 2>/dev/null | head -n 10); do\n\
             m={qjobs}/\"$d\"/meta.env\n\
             [ -f \"$m\" ] || continue\n\
             [ -f {qjobs}/\"$d\"/exit_code ] && continue\n\
             wp=$(awk -F= '/^WRAPPER_PID=/{{print $2}}' \"$m\" 2>/dev/null)\n\
             [ -n \"$wp\" ] && kill -0 \"$wp\" 2>/dev/null || continue\n\
             lb=$(awk -F= '/^LABEL=/{{print $2}}' \"$m\" 2>/dev/null)\n\
             rd=$(awk -F= '/^REMOTE_DIR=/{{print $2}}' \"$m\" 2>/dev/null)\n\
             psub=$(awk -F= '/^PROJECT_SUBDIR=/{{print $2}}' \"$m\" 2>/dev/null)\n\
             sa=$(awk -F= '/^STARTED_AT=/{{print $2}}' \"$m\" 2>/dev/null)\n\
             ag=$(awk -F= '/^AGENT=/{{print $2}}' \"$m\" 2>/dev/null)\n\
             pn=$(awk -F= '/^PROJECT_NAME=/{{print $2}}' \"$m\" 2>/dev/null)\n\
             gb=$(awk -F= '/^GIT_BRANCH=/{{print $2}}' \"$m\" 2>/dev/null)\n\
             printf 'FIT_JOB\\t%s\\t%s\\t%s\\t%s\\t%s\\t%s\\t%s\\t%s\\n' \"$d\" \"$lb\" \"$sa\" \"$rd\" \"$psub\" \"$ag\" \"$pn\" \"$gb\"\n\
             bdir=\"$rd\"\n\
             [ -n \"$psub\" ] && [ -n \"$rd\" ] && bdir=\"${{rd%/}}/$psub\"\n\
             [ -n \"$bdir\" ] && APDT_DIRS=\"$APDT_DIRS$bdir|\"\n\
             rpt=''\n\
             if [ -n \"$bdir\" ] && [ -d \"$bdir\" ]; then\n\
               rpt=$(ls -1t \"$bdir\"/output_files/*.flow.rpt \"$bdir\"/*.flow.rpt 2>/dev/null | head -n 1)\n\
             fi\n\
             if [ -n \"$rpt\" ] && [ -f \"$rpt\" ] && [ \"$rpt\" -nt \"$m\" ]; then\n\
               awk '/; Flow Elapsed Time/{{f=1}} f{{print \"RPT\\t\" $0; if(/^\\+[-+]+\\+$/){{c++; if(c>=3) exit}}}}' \"$rpt\" 2>/dev/null\n\
             fi\n\
             flog={qjobs}/\"$d\"/fit.log\n\
             if [ -f \"$flog\" ]; then\n\
               grep -E 'Running Quartus Prime|was successful|was unsuccessful|Elapsed time:|operations beginning|operations ending|Error \\([0-9]+\\)|Critical Warning' \"$flog\" 2>/dev/null | tail -n 80 | awk '{{print \"MIL\\t\" $0}}'\n\
               tail -n 20 \"$flog\" 2>/dev/null | awk '{{print \"TAIL\\t\" $0}}'\n\
               grep -E '^APDT_ITEMS? ' \"$flog\" 2>/dev/null | tail -n 400 | awk '{{print \"ITEM\\t\" $0}}'\n\
             fi\n\
             wo={qjobs}/\"$d\"/waiting_on\n\
             if [ -f \"$wo\" ]; then head -n 20 \"$wo\" 2>/dev/null | awk '{{print \"WAIT\\t\" $0}}'; fi\n\
             echo 'FIT_END'\n\
           done\n\
         fi\n\
         for p in $(ps -eo pid=,args= 2>/dev/null | grep -E '{QUARTUS_PROC_REGEX}' | {DEFUNCT_FILTER} | awk '{{print $1}}'); do\n\
           cwd=$(readlink -f \"/proc/$p/cwd\" 2>/dev/null || true)\n\
           [ -n \"$cwd\" ] && [ -d \"$cwd\" ] || continue\n\
           case \"$APDT_DIRS\" in *\"|$cwd|\"*) continue ;; esac\n\
           rpt=$(ls -1t \"$cwd\"/output_files/*.flow.rpt \"$cwd\"/*.flow.rpt 2>/dev/null | head -n 1)\n\
           if [ -n \"$rpt\" ] && [ -f \"$rpt\" ]; then\n\
             egb=''; epn=''\n\
             if command -v git >/dev/null 2>&1; then\n\
               egroot=$(git -C \"$cwd\" rev-parse --show-toplevel 2>/dev/null || true)\n\
               [ -n \"$egroot\" ] && epn=$(basename \"$egroot\") && egb=$(git -C \"$cwd\" rev-parse --abbrev-ref HEAD 2>/dev/null || true)\n\
             fi\n\
             printf 'FIT_EXT\\t%s\\t%s\\t%s\\t%s\\n' \"$p\" \"$cwd\" \"$epn\" \"$egb\"\n\
             awk '/; Flow Elapsed Time/{{f=1}} f{{print \"RPT\\t\" $0; if(/^\\+[-+]+\\+$/){{c++; if(c>=3) exit}}}}' \"$rpt\" 2>/dev/null\n\
             echo 'FIT_END'\n\
           fi\n\
         done\n\
         echo '---APDT_FIT_TELEMETRY_END---'\n\
         echo '---APDT_SYS_START---'\n\
         CORES=$(nproc 2>/dev/null || getconf _NPROCESSORS_ONLN 2>/dev/null || true)\n\
         [ -n \"$CORES\" ] && echo \"CPU_CORES=$CORES\"\n\
         if [ -r /proc/loadavg ]; then read -r L1 L5 L15 _ < /proc/loadavg; echo \"LOAD_1M=$L1\"; echo \"LOAD_5M=$L5\"; echo \"LOAD_15M=$L15\"; fi\n\
         if command -v free >/dev/null 2>&1; then\n\
           LC_ALL=C free -m 2>/dev/null | awk '/^Mem:/ {{ printf \"MEM_TOTAL_MB=%s\\nMEM_USED_MB=%s\\nMEM_AVAIL_MB=%s\\n\", $2, $3, ($7 != \"\" ? $7 : $4) }} /^Swap:/ {{ printf \"SWAP_TOTAL_MB=%s\\nSWAP_USED_MB=%s\\n\", $2, $3 }}'\n\
         fi\n\
         BASE_DIR_P={qbase}\n\
         JOBS_DIR_P={qjobs_expr}\n\
         if [ -d \"$BASE_DIR_P\" ]; then TARGET_DIR=\"$BASE_DIR_P\"; else TARGET_DIR=\"$HOME\"; fi\n\
         echo \"DISK_PATH=$TARGET_DIR\"\n\
         LC_ALL=C df -Pk \"$TARGET_DIR\" 2>/dev/null | awk 'NR==2 {{ pct=$5; gsub(/%/, \"\", pct); printf \"DISK_TOTAL_KB=%s\\nDISK_USED_KB=%s\\nDISK_AVAIL_KB=%s\\nDISK_PCT=%s\\nDISK_MOUNT=%s\\n\", $2, $3, $4, pct, $6 }}'\n\
         echo '---APDT_SYS_END---'\n\
         echo '---APDT_FOLDERS_START---'\n\
         if [ -d \"$TARGET_DIR\" ]; then\n\
           {{ for d in \"$TARGET_DIR\"/*; do [ -d \"$d\" ] && du -sk \"$d\" 2>/dev/null; done; if [ -d \"$JOBS_DIR_P\" ] && [ \"$JOBS_DIR_P\" != \"$TARGET_DIR\" ]; then du -sk \"$JOBS_DIR_P\" 2>/dev/null; fi; }} | LC_ALL=C sort -rn | head -n 12\n\
         elif [ -d \"$JOBS_DIR_P\" ]; then\n\
           du -sk \"$JOBS_DIR_P\" 2>/dev/null\n\
         fi\n\
         echo '---APDT_FOLDERS_END---'\n",
        capacity_probe = capacity_probe(&shell_quote(&lock_file)),
        qjobs = shell_quote(&jobs_dir),
        qbase = shell_path_expr(&remote_base),
        qjobs_expr = shell_path_expr(&jobs_dir),
        scan_n = scan_n,
    );
    let out = transport.run_ssh(&conn, &list_script)?;
    if out.status != 0 {
        return Err(TauError::e(
            ErrorCode::Io,
            format!(
                "SSH job list failed (exit {}): {}",
                out.status,
                out.stderr.trim()
            ),
        ));
    }

    let lock_lines = extract_section(&out.stdout, "LOCK");
    let lock_refs: Vec<&str> = lock_lines.iter().map(String::as_str).collect();
    let lock_kv = parse_env_kv(&lock_refs);
    let lock_busy = lock_kv.get("LOCK_BUSY").is_some_and(|v| v == "1");
    let lock_holder = lock_kv.get("HOLDER").filter(|s| !s.is_empty()).cloned();
    let capacity = parse_capacity(&lock_kv);
    let external_quartus_procs: Vec<String> = extract_section(&out.stdout, "PROCS")
        .into_iter()
        .filter(|s| !s.trim().is_empty() && !s.contains("<defunct>"))
        .collect();
    let (active_processes, resources) = parse_status_telemetry(&out.stdout);
    let active_fits = parse_active_fits(&out.stdout);
    let vm_busy = lock_busy || !external_quartus_procs.is_empty() || !active_processes.is_empty();

    let mut recent_jobs = Vec::new();
    for line in extract_section(&out.stdout, "JOBS") {
        let parts: Vec<&str> = line.splitn(15, '|').collect();
        if parts.len() >= 2 && !parts[0].trim().is_empty() {
            recent_jobs.push(FitJobSummary {
                job_id: parts[0].trim().to_string(),
                state: parts[1].trim().to_string(),
                label: parts
                    .get(2)
                    .map(|s| s.trim())
                    .filter(|s| !s.is_empty())
                    .map(str::to_string),
                agent: parts
                    .get(8)
                    .map(|s| s.trim())
                    .filter(|s| !s.is_empty())
                    .map(str::to_string),
                project_name: parts
                    .get(9)
                    .map(|s| s.trim())
                    .filter(|s| !s.is_empty())
                    .map(str::to_string),
                git_branch: parts
                    .get(10)
                    .map(|s| s.trim())
                    .filter(|s| !s.is_empty())
                    .map(str::to_string),
                remote_dir: parts
                    .get(3)
                    .map(|s| s.trim())
                    .filter(|s| !s.is_empty())
                    .map(str::to_string),
                queued_at: parts
                    .get(4)
                    .map(|s| s.trim())
                    .filter(|s| !s.is_empty())
                    .map(str::to_string),
                started_at: parts
                    .get(6)
                    .map(|s| s.trim())
                    .filter(|s| !s.is_empty())
                    .map(str::to_string),
                finished_at: parts
                    .get(7)
                    .map(|s| s.trim())
                    .filter(|s| !s.is_empty())
                    .map(str::to_string),
                exit_code: parts.get(5).and_then(|s| s.trim().parse::<i32>().ok()),
                paused: parts.get(11).is_some_and(|s| s.trim() == "1")
                    && matches!(parts[1].trim(), "queued" | "running"),
                paused_secs: parts
                    .get(12)
                    .and_then(|s| s.trim().parse::<u64>().ok())
                    .unwrap_or(0),
                queue_rank: parts
                    .get(13)
                    .and_then(|s| s.trim().parse::<u32>().ok())
                    .filter(|_| parts[1].trim() == "queued"),
                queue_ctl: parts.get(14).is_some_and(|s| s.trim() == "1"),
            });
        }
    }

    if filtered {
        recent_jobs.retain(|j| {
            state_filter.as_deref().is_none_or(|s| j.state == s)
                && label_prefix.is_none_or(|p| j.label.as_deref().is_some_and(|l| l.starts_with(p)))
                && project_filter
                    .as_deref()
                    .is_none_or(|p| j.project_name.as_deref() == Some(p))
                && agent_filter
                    .as_deref()
                    .is_none_or(|a| j.agent.as_deref() == Some(a))
        });
    }
    recent_jobs.truncate(limit);

    Ok(FitStatusResult {
        host: conn.host,
        vm_busy,
        lock_busy,
        lock_holder,
        capacity,
        external_quartus_procs,
        active_processes,
        active_fits,
        resources,
        job: None,
        log_tail: Vec::new(),
        recent_jobs,
        items: None,
    })
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
pub struct PullFitInput {
    pub host: Option<String>,
    pub port: Option<u16>,
    pub identity_file: Option<String>,
    pub job_id: Option<String>,
    pub remote_dir: Option<String>,
    pub remote_output_subdir: Option<String>,
    pub local_out_dir: String,
    pub include_rbf: bool,
    /// Also pull `*.sof` (shortcut for an `extra_files` entry of `*.sof`).
    pub include_sof: bool,
    pub extra_files: Vec<String>,
    pub baseline_dir: Option<String>,
    pub summary: Option<bool>,
    /// Write `<rbf>.json` beside the pulled RBF (needs `include_rbf` and a job id).
    pub manifest: bool,
    /// Replace an existing `<rbf>.json` whose `rbf_sha256` differs.
    pub force_manifest: bool,
}

#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct PullFitResult {
    pub host: String,
    pub remote_output_dir: String,
    pub local_out_dir: String,
    pub pulled_files: Vec<String>,
    /// Number of `*.rpt` / `*.summary` report files pulled (job record excluded).
    #[cfg_attr(feature = "serde", serde(default))]
    pub reports: usize,
    /// `<local_out_dir>/_apdt_job` when the job record was pulled (job-id pulls only).
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub job_record_dir: Option<String>,
    /// Path of `_apdt_job/manifest.json` when written.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub manifest: Option<String>,
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Option::is_none"))]
    pub report: Option<QuartusReportSummary>,
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Option::is_none"))]
    pub compare: Option<QuartusCompareSummary>,
    /// Path of the `<rbf>.json` sidecar written by `manifest` (the packager's bitstream manifest).
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub rbf_manifest: Option<String>,
    /// Directory the comparison used as baseline (the pulled copy when `--baseline` was a job id).
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub baseline_dir: Option<String>,
    /// Age in seconds of the newest report file in the baseline directory.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub baseline_age_secs: Option<u64>,
    /// Set when the baseline reports are older than [`STALE_BASELINE_SECS`].
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub baseline_warning: Option<String>,
}

/// A baseline whose newest report is older than this triggers a warning in the pull result.
pub const STALE_BASELINE_SECS: u64 = 7 * 24 * 3600;

/// Newest modification time (seconds since the epoch) of any `*.rpt` / `*.summary` file in `dir`
/// or `dir/output_files`.
fn newest_report_mtime(dir: &Path) -> Option<u64> {
    let mut newest: Option<u64> = None;
    for d in [dir.to_path_buf(), dir.join("output_files")] {
        let Ok(rd) = fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if !(name.ends_with(".rpt") || name.ends_with(".summary")) {
                continue;
            }
            if let Ok(t) = e.metadata().and_then(|m| m.modified())
                && let Ok(d) = t.duration_since(std::time::UNIX_EPOCH)
            {
                newest = Some(newest.map_or(d.as_secs(), |n| n.max(d.as_secs())));
            }
        }
    }
    newest
}

fn human_age(secs: u64) -> String {
    match secs {
        s if s >= 2 * 86400 => format!("{} days", s / 86400),
        s if s >= 3600 => format!("{} h", s / 3600),
        s => format!("{} min", s / 60),
    }
}

pub fn pull_fit<T: SshTransport>(
    transport: &T,
    cfg_dir: &Path,
    input: &PullFitInput,
) -> Result<PullFitResult, TauError> {
    let cfg = read_vm_config(cfg_dir)?;
    let conn = conn_from_cfg_and_overrides(
        &cfg,
        input.host.as_deref(),
        input.port,
        input.identity_file.as_deref(),
    )?;

    let local_out = Path::new(input.local_out_dir.trim());
    if local_out.as_os_str().is_empty() {
        return Err(TauError::e(
            ErrorCode::InvalidPathReference,
            "local_out_dir cannot be empty.",
        ));
    }
    tcc_guard::check_path_accessible_default(local_out)?;
    if input.manifest && !input.include_rbf {
        return Err(TauError::e(
            ErrorCode::InvalidPathReference,
            "--manifest needs --include-rbf: the manifest describes the pulled .rbf, and without it there is nothing to describe.",
        ));
    }
    if input.manifest && input.job_id.is_none() {
        return Err(TauError::e(
            ErrorCode::InvalidPathReference,
            "--manifest needs a job id: the manifest is built from the job record, which a --remote-dir pull does not have.",
        ));
    }

    let mut clean_extra_files = Vec::with_capacity(input.extra_files.len());
    for pat in &input.extra_files {
        clean_extra_files.push(validate_pull_glob(pat)?);
    }
    if input.include_sof && !clean_extra_files.iter().any(|p| p == "*.sof") {
        clean_extra_files.push("*.sof".to_string());
    }

    let mut home_cache = None;
    let mut remote_job_dir: Option<String> = None;
    let (remote_dir, resolved_proj_subdir): (String, Option<String>) =
        if let Some(ref rd) = input.remote_dir {
            let valid = validate_remote_path(rd, "remote_dir")?;
            (
                expand_remote_tilde(transport, &conn, &valid, &mut home_cache)?,
                None,
            )
        } else if let Some(ref raw_id) = input.job_id {
            let job_id = validate_job_id(raw_id)?;
            let raw_jobs = validate_remote_path(
                cfg.jobs_dir.as_deref().unwrap_or(DEFAULT_JOBS_DIR),
                "jobs_dir",
            )?;
            let jobs_dir = expand_remote_tilde(transport, &conn, &raw_jobs, &mut home_cache)?;
            remote_job_dir = Some(format!("{}/{job_id}", jobs_dir.trim_end_matches('/')));
            let meta_path = format!("{}/{job_id}/meta.env", jobs_dir.trim_end_matches('/'));
            let out = transport.run_ssh(
                &conn,
                &format!("cat {} 2>/dev/null || true", shell_quote(&meta_path)),
            )?;
            if out.status != 0 {
                return Err(TauError::e(
                    ErrorCode::NotFound,
                    format!(
                        "could not resolve remote_dir for job '{job_id}' on {}.",
                        conn.host
                    ),
                ));
            }
            let lines: Vec<&str> = out.stdout.lines().collect();
            let kv = parse_env_kv(&lines);
            let raw_rd = kv
                .get("REMOTE_DIR")
                .map(String::as_str)
                .filter(|s| !s.is_empty())
                .or_else(|| {
                    lines
                        .iter()
                        .copied()
                        .map(str::trim)
                        .find(|l| !l.is_empty() && !l.contains('='))
                });
            let Some(rd) = raw_rd else {
                return Err(TauError::e(
                    ErrorCode::NotFound,
                    format!(
                        "could not resolve remote_dir for job '{job_id}' on {}.",
                        conn.host
                    ),
                ));
            };
            let proj_sub = kv
                .get("PROJECT_SUBDIR")
                .map(|s| s.trim_matches('/'))
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let valid_rd = validate_remote_path(rd, "remote_dir")?;
            (
                expand_remote_tilde(transport, &conn, &valid_rd, &mut home_cache)?,
                proj_sub,
            )
        } else {
            return Err(TauError::e(
                ErrorCode::InvalidPathReference,
                "provide either `job_id` or `remote_dir` to pull Quartus outputs.",
            ));
        };

    let base_remote_dir = remote_dir.clone();
    let project_root = match resolved_proj_subdir {
        Some(ref ps) => format!("{}/{ps}", remote_dir.trim_end_matches('/')),
        None => remote_dir.clone(),
    };
    let default_subdir = match resolved_proj_subdir {
        Some(ref ps) => format!("{ps}/{DEFAULT_OUTPUT_SUBDIR}"),
        None => DEFAULT_OUTPUT_SUBDIR.to_string(),
    };
    let explicit_subdir = input
        .remote_output_subdir
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let subdir = explicit_subdir.unwrap_or(&default_subdir).trim_matches('/');
    let mut remote_output_dir = if subdir.is_empty() {
        remote_dir
    } else {
        format!("{}/{subdir}", remote_dir.trim_end_matches('/'))
    };

    let mut tried_dirs = vec![remote_output_dir.clone()];
    let mut pulled_files = transport.pull_outputs(
        &conn,
        &remote_output_dir,
        local_out,
        input.include_rbf,
        &clean_extra_files,
    )?;
    if explicit_subdir.is_none() && pulled_files.is_empty() && remote_output_dir != project_root {
        tried_dirs.push(project_root.clone());
        let fallback_files = transport.pull_outputs(
            &conn,
            &project_root,
            local_out,
            input.include_rbf,
            &clean_extra_files,
        )?;
        if !fallback_files.is_empty() {
            remote_output_dir = project_root.clone();
            pulled_files = fallback_files;
        }
    }
    if explicit_subdir.is_none() && pulled_files.is_empty() {
        let base_clean = base_remote_dir.trim_end_matches('/');
        let qbase = shell_quote(base_clean);
        let discover_script = format!(
            "echo '---APDT_DISCOVER_START---'\n\
             find {qbase} -maxdepth 6 \\( -path '*/db' -o -path '*/incremental_db' \\) -prune -o -type f \\( -name '*.fit.rpt' -o -name '*.map.rpt' -o -name '*.sta.rpt' \\) -exec ls -1t {{}} + 2>/dev/null | head -n 1\n\
             echo '---APDT_DISCOVER_END---'\n"
        );
        if let Ok(disc) = transport.run_ssh(&conn, &discover_script)
            && disc.status == 0
            && let Some(found_rpt) = extract_section(&disc.stdout, "DISCOVER")
                .into_iter()
                .map(|s| s.trim().to_string())
                .find(|s| !s.is_empty())
            && let Some((parent, _)) = found_rpt.rsplit_once('/')
        {
            let parent_clean = parent.trim_end_matches('/');
            let base_prefix = format!("{base_clean}/");
            if (parent_clean == base_clean || parent_clean.starts_with(&base_prefix))
                && validate_remote_path(parent_clean, "remote_output_dir").is_ok()
                && !tried_dirs.iter().any(|t| t == parent_clean)
            {
                tried_dirs.push(parent_clean.to_string());
                let disc_files = transport.pull_outputs(
                    &conn,
                    parent_clean,
                    local_out,
                    input.include_rbf,
                    &clean_extra_files,
                )?;
                if !disc_files.is_empty() {
                    remote_output_dir = parent_clean.to_string();
                    pulled_files = disc_files;
                }
            }
        }
    }
    // The job record (fit.log, meta.env, run.sh, exit_code, ...) is copied next to the
    // reports so a result is self-describing and a failed job is still inspectable.
    let record_dir = local_out.join(JOB_RECORD_DIR);
    let mut record_pulled = false;
    if let Some(ref jd) = remote_job_dir {
        transport.pull_job_record(&conn, jd, &record_dir)?;
        record_pulled =
            record_dir.join("meta.env").is_file() || record_dir.join("fit.log").is_file();
    }
    let record_kv = read_local_job_meta(&record_dir);
    let record_state = local_job_state(&record_dir, &record_kv);

    if pulled_files.is_empty() {
        // A failed job commonly has no reports: succeed with `reports: 0` when its record exists.
        let failed_with_record = record_pulled && record_state == "failed";
        if !failed_with_record {
            let tried = tried_dirs
                .iter()
                .map(|d| format!("'{d}'"))
                .collect::<Vec<_>>()
                .join(", ");
            return Err(TauError::e(
                ErrorCode::NotFound,
                format!(
                    "no Quartus reports or matching output files found on {} (checked {tried}). Check `apdt quartus-fit status <job-id>` for fit.log errors or pass `--output-subdir <dir>` (e.g. `src/fpga/output_files`).",
                    conn.host
                ),
            ));
        }
    }

    let has_rpt = pulled_files.iter().any(|p| {
        [".map.rpt", ".fit.rpt", ".sta.rpt", ".asm.rpt"]
            .iter()
            .any(|ext| p.ends_with(ext))
    });
    let reports = pulled_files
        .iter()
        .filter(|p| p.ends_with(".rpt") || p.ends_with(".summary"))
        .count();
    let report = if has_rpt {
        Some(quartus_report::analyze(&QuartusReportInput {
            dir: Some(local_out.to_string_lossy().into_owned()),
            summary: input.summary.unwrap_or(true),
            include_ram_warnings: Some(true),
            ..Default::default()
        })?)
    } else {
        None
    };

    // A baseline that is not an existing directory but is a valid job id is pulled next to the
    // output directory (`<out>.baseline-<id>`, reused when already pulled).
    let mut baseline_resolved: Option<String> = None;
    if let Some(ref base) = input.baseline_dir
        && has_rpt
    {
        let b = base.trim();
        let looks_like_id = !b.contains('/') && !b.contains('\\') && validate_job_id(b).is_ok();
        if !Path::new(b).exists() && looks_like_id {
            let name = local_out
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "out".into());
            let sibling = local_out.with_file_name(format!("{name}.baseline-{b}"));
            if newest_report_mtime(&sibling).is_none() {
                pull_fit(
                    transport,
                    cfg_dir,
                    &PullFitInput {
                        host: input.host.clone(),
                        port: input.port,
                        identity_file: input.identity_file.clone(),
                        job_id: Some(b.to_string()),
                        local_out_dir: sibling.to_string_lossy().into_owned(),
                        summary: Some(true),
                        ..Default::default()
                    },
                )
                .map_err(|e| {
                    TauError::e(
                        ErrorCode::NotFound,
                        format!(
                            "baseline '{b}' is not a directory and pulling it as a job id failed: {e}"
                        ),
                    )
                })?;
            }
            baseline_resolved = Some(sibling.to_string_lossy().into_owned());
        } else {
            baseline_resolved = Some(base.clone());
        }
    }
    let mut baseline_age_secs = None;
    let mut baseline_warning = None;
    if let Some(ref b) = baseline_resolved {
        match newest_report_mtime(Path::new(b)) {
            Some(m) => {
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(m);
                let age = now.saturating_sub(m);
                baseline_age_secs = Some(age);
                if age > STALE_BASELINE_SECS {
                    baseline_warning = Some(format!(
                        "baseline reports in {b} are {} old (age of its newest *.rpt/*.summary file, by modification time); the baseline may not match the current design.",
                        human_age(age)
                    ));
                }
            }
            None => {
                baseline_warning = Some(format!(
                    "no report files (*.rpt, *.summary) found in baseline {b}; its age is unknown."
                ));
            }
        }
    }

    let compare = if let Some(ref base) = baseline_resolved
        && has_rpt
    {
        tcc_guard::check_path_accessible_default(Path::new(base))?;
        Some(quartus_report::compare(&QuartusCompareInput {
            baseline: QuartusReportInput {
                dir: Some(base.clone()),
                ..Default::default()
            },
            candidate: QuartusReportInput {
                dir: Some(local_out.to_string_lossy().into_owned()),
                ..Default::default()
            },
            ..Default::default()
        })?)
    } else {
        None
    };

    let mut manifest_path = None;
    if record_pulled {
        let manifest = build_pull_manifest(
            &conn.host,
            &record_dir,
            &record_kv,
            &record_state,
            local_out,
        );
        let mp = record_dir.join("manifest.json");
        fs::write(
            &mp,
            serde_json::to_string_pretty(&manifest).unwrap_or_else(|_| manifest.to_string()),
        )?;
        manifest_path = Some(mp.to_string_lossy().into_owned());
    }

    let mut rbf_manifest = None;
    if input.manifest {
        rbf_manifest = Some(write_rbf_manifest(
            local_out,
            &pulled_files,
            &record_dir,
            &record_kv,
            input.force_manifest,
        )?);
    }

    Ok(PullFitResult {
        host: conn.host,
        remote_output_dir,
        local_out_dir: local_out.to_string_lossy().into_owned(),
        pulled_files,
        reports,
        job_record_dir: record_pulled.then(|| record_dir.to_string_lossy().into_owned()),
        manifest: manifest_path,
        report,
        compare,
        rbf_manifest,
        baseline_dir: baseline_resolved,
        baseline_age_secs,
        baseline_warning,
    })
}

/// Build commit of this library (`unknown` outside a git checkout; `-dirty` suffix when modified).
pub const APDT_COMMIT: &str = env!("APDT_CORE_GIT_SHA");

fn read_local_job_meta(record_dir: &Path) -> BTreeMap<String, String> {
    let txt = fs::read_to_string(record_dir.join("meta.env")).unwrap_or_default();
    let lines: Vec<&str> = txt.lines().collect();
    parse_env_kv(&lines)
}

/// Final state of a pulled job record: `canceled` / `succeeded` / `failed` when
/// known, otherwise the raw `STATE` (e.g. `running`) or `unknown`.
fn local_job_state(record_dir: &Path, kv: &BTreeMap<String, String>) -> String {
    let raw = kv.get("STATE").map(String::as_str).unwrap_or("unknown");
    if raw == "canceled" {
        return "canceled".into();
    }
    match fs::read_to_string(record_dir.join("exit_code"))
        .ok()
        .and_then(|t| t.trim().parse::<i32>().ok())
    {
        Some(0) => "succeeded".into(),
        Some(_) => "failed".into(),
        None => raw.to_string(),
    }
}

/// `2026-12-03T11:29:20Z` -> Unix seconds (UTC).
pub(crate) fn parse_utc_secs(ts: &str) -> Option<i64> {
    let ts = ts.trim().strip_suffix('Z')?;
    let (date, time) = ts.split_once('T')?;
    let mut d = date.split('-');
    let y: i64 = d.next()?.parse().ok()?;
    let m: i64 = d.next()?.parse().ok()?;
    let day: i64 = d.next()?.parse().ok()?;
    let mut t = time.split(':');
    let hh: i64 = t.next()?.parse().ok()?;
    let mm: i64 = t.next()?.parse().ok()?;
    let ss: i64 = t.next()?.parse().ok()?;
    // days_from_civil (Howard Hinnant)
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(days * 86_400 + hh * 3_600 + mm * 60 + ss)
}

fn write_rbf_manifest(
    local_out: &Path,
    pulled_files: &[String],
    record_dir: &Path,
    kv: &BTreeMap<String, String>,
    force: bool,
) -> Result<String, TauError> {
    let rbf = pulled_files
        .iter()
        .map(Path::new)
        .find(|p| p.extension().is_some_and(|e| e == "rbf"))
        .ok_or_else(|| {
            TauError::e(
                ErrorCode::NotFound,
                format!(
                    "--manifest: no .rbf in the job's output (pulled into {}); no manifest written.",
                    local_out.display()
                ),
            )
        })?;
    let sha = sha256_hex(rbf).ok_or_else(|| {
        TauError::e(
            ErrorCode::Io,
            format!("--manifest: cannot read {}.", rbf.display()),
        )
    })?;
    let req: serde_json::Value = kv
        .get("REQ_JSON")
        .and_then(|r| serde_json::from_str(r).ok())
        .unwrap_or(serde_json::Value::Null);
    let old_job = |what: &str| {
        TauError::e(
            ErrorCode::NotFound,
            format!(
                "--manifest: the job record has no {what} (job started by an apdt older than v0.5.7, or outside a git checkout); no manifest written."
            ),
        )
    };
    let commit = req
        .get("staged_commit")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| old_job("staged commit"))?;
    let dirty = req
        .get("staged_rtl_dirty")
        .and_then(serde_json::Value::as_bool)
        .ok_or_else(|| old_job("staged src/fpga state"))?;
    let macros_txt = fs::read_to_string(record_dir.join("macros.txt"))
        .map_err(|_| old_job("macros.txt (effective QSF macros)"))?;
    let name = kv.get("LABEL").map(String::as_str).unwrap_or_default();
    let append = req
        .get("qsf_append_given")
        .and_then(serde_json::Value::as_array)
        .and_then(|a| a.first())
        .and_then(serde_json::Value::as_str);
    let body = render_rbf_manifest(
        name,
        req.get("seed").and_then(serde_json::Value::as_i64),
        &parse_macro_names(&macros_txt),
        &sha,
        append,
        commit,
        dirty,
    );
    let mut fname = rbf.file_name().unwrap_or_default().to_os_string();
    fname.push(".json");
    let target = rbf.with_file_name(fname);
    if target.exists() && !force {
        let existing = fs::read_to_string(&target)
            .ok()
            .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok());
        let old_sha = existing
            .as_ref()
            .and_then(|v| v.get("rbf_sha256"))
            .and_then(serde_json::Value::as_str);
        if old_sha != Some(sha.as_str()) {
            return Err(TauError::e(
                ErrorCode::InvalidPathReference,
                format!(
                    "--manifest: warning: {} exists with a different rbf_sha256 (existing {}, pulled {sha}); not replaced. Pass --force to replace it.",
                    target.display(),
                    old_sha.unwrap_or("unreadable")
                ),
            ));
        }
    }
    fs::write(&target, body)?;
    Ok(target.to_string_lossy().into_owned())
}

fn sha256_hex(path: &Path) -> Option<String> {
    let bytes = fs::read(path).ok()?;
    let mut h = Sha256::new();
    h.update(&bytes);
    Some(
        h.finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>(),
    )
}

fn build_pull_manifest(
    host: &str,
    record_dir: &Path,
    kv: &BTreeMap<String, String>,
    state: &str,
    local_out: &Path,
) -> serde_json::Value {
    let get = |k: &str| kv.get(k).filter(|s| !s.is_empty()).cloned();
    let started = get("STARTED_AT");
    let finished = get("FINISHED_AT");
    let duration_secs = match (
        started.as_deref().and_then(parse_utc_secs),
        finished.as_deref().and_then(parse_utc_secs),
    ) {
        (Some(a), Some(b)) if b >= a => Some(b - a),
        _ => None,
    };
    let exit_code = fs::read_to_string(record_dir.join("exit_code"))
        .ok()
        .and_then(|t| t.trim().parse::<i32>().ok());
    let requested: serde_json::Value = get("REQ_JSON")
        .and_then(|j| serde_json::from_str(&j).ok())
        .unwrap_or(serde_json::Value::Null);
    let mut all = Vec::new();
    collect_all_files_rec(local_out, &mut all);
    all.sort();
    let mut files = serde_json::Map::new();
    for f in all {
        if f.file_name().is_some_and(|n| n == "manifest.json")
            && f.parent().is_some_and(|p| p == record_dir)
        {
            continue;
        }
        let Some(hash) = sha256_hex(&f) else { continue };
        let rel = f
            .strip_prefix(local_out)
            .unwrap_or(&f)
            .to_string_lossy()
            .replace('\\', "/");
        files.insert(rel, serde_json::Value::String(hash));
    }
    serde_json::json!({
        "schema": 1,
        "job_id": get("JOB_ID"),
        "label": get("LABEL"),
        "agent": get("AGENT"),
        "project": get("PROJECT_NAME"),
        "branch": get("GIT_BRANCH"),
        "host": host,
        "remote_dir": get("REMOTE_DIR"),
        "requested": requested,
        "queued_at": get("QUEUED_AT"),
        "started_at": started,
        "finished_at": finished,
        "duration_secs": duration_secs,
        "state": state,
        "exit_code": exit_code,
        "fail_reason": get("FAIL_REASON"),
        "apdt_version": env!("CARGO_PKG_VERSION"),
        "apdt_commit": APDT_COMMIT,
        "files": files,
    })
}
