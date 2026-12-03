//! CLI-level exit-code tests for `apdt quartus-fit wait` (M1). A fake `ssh` executable on
//! PATH answers the status script from canned files, so no VM is ever contacted.
#![cfg(unix)]

use serde_json::Value;
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Command, Output},
    sync::atomic::{AtomicU64, Ordering},
};

const JOB: &str = "fit-1796296248-x";

struct Fake {
    root: PathBuf,
}

impl Fake {
    fn new() -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().join(format!(
            "apdt-exit-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(root.join("bin")).unwrap();
        fs::create_dir_all(root.join("cfg")).unwrap();
        // Calls are numbered; `fail_calls` lists call numbers that fail like an SSH blip.
        let ssh = "#!/bin/sh\n\
            cat >/dev/null\n\
            D=\"$FAKE_DIR\"\n\
            n=$(cat \"$D/count\" 2>/dev/null || echo 0); n=$((n+1)); echo $n > \"$D/count\"\n\
            for f in $(cat \"$D/fail_calls\" 2>/dev/null); do\n\
              if [ \"$f\" = \"$n\" ]; then echo 'ssh: Timeout, server 127.0.0.1 not responding' >&2; exit 255; fi\n\
            done\n\
            if [ -f \"$D/always_fail\" ]; then echo 'ssh: Timeout, server 127.0.0.1 not responding' >&2; exit 255; fi\n\
            cat \"$D/status_out\"\n";
        let p = root.join("bin/ssh");
        fs::write(&p, ssh).unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
        Self { root }
    }

    fn status(&self, meta_state: Option<&str>, exit: Option<i32>, canceled: bool, alive: bool) {
        let meta = match meta_state {
            Some(s) => format!("JOB_ID={JOB}\nSTATE={s}\nLABEL=x\n"),
            None => String::new(),
        };
        let ec = exit.map(|e| format!("EXIT_CODE={e}\n")).unwrap_or_default();
        let out = format!(
            "---APDT_LOCK_START---\nLOCK_BUSY=0\n---APDT_LOCK_END---\n---APDT_PROCS_START---\n---APDT_PROCS_END---\n---APDT_META_START---\n{meta}---APDT_META_END---\n---APDT_STATUS_START---\n{ec}CANCELED={}\nALIVE={}\n---APDT_STATUS_END---\n---APDT_LOG_START---\n---APDT_LOG_END---\n",
            u8::from(canceled),
            u8::from(alive)
        );
        fs::write(self.root.join("status_out"), out).unwrap();
    }

    fn run(&self, extra: &[&str]) -> Output {
        let path = format!(
            "{}:{}",
            self.root.join("bin").display(),
            std::env::var("PATH").unwrap_or_default()
        );
        Command::new(env!("CARGO_BIN_EXE_apdt"))
            .args(["quartus-fit", "wait"])
            .args(extra)
            .args(["--host", "user@vm", "--poll-secs", "1"])
            .env("PATH", path)
            .env("FAKE_DIR", &self.root)
            .env("APDT_CONFIG_DIR", self.root.join("cfg"))
            .output()
            .expect("run apdt")
    }
}

impl Drop for Fake {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn code(o: &Output) -> i32 {
    o.status.code().expect("exit code")
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

#[test]
fn terminal_states_map_to_documented_exit_codes() {
    let f = Fake::new();
    f.status(Some("succeeded"), Some(0), false, false);
    assert_eq!(code(&f.run(&[JOB])), 0);
    f.status(Some("failed"), Some(3), false, false);
    assert_eq!(code(&f.run(&[JOB])), 10);
    f.status(Some("running"), None, true, false);
    assert_eq!(code(&f.run(&[JOB])), 11);
    f.status(Some("running"), None, false, false);
    assert_eq!(code(&f.run(&[JOB])), 12);
    f.status(None, None, false, false);
    assert_eq!(code(&f.run(&[JOB])), 40);
}

#[test]
fn usage_error_is_exit_2() {
    let f = Fake::new();
    let o = f.run(&[]);
    assert_eq!(code(&o), 2, "{}", text(&o.stderr));
    assert!(text(&o.stderr).contains("usage: apdt quartus-fit wait"));
    let o = f.run(&[JOB, "--timeout-secs", "abc"]);
    assert_eq!(code(&o), 2);
}

#[test]
fn timeout_is_exit_20() {
    let f = Fake::new();
    f.status(Some("running"), None, false, true);
    let o = f.run(&[JOB, "--timeout-secs", "2"]);
    assert_eq!(code(&o), 20, "{}", text(&o.stderr));
}

#[test]
fn unreachable_beyond_limit_is_exit_30_with_json_error_object() {
    let f = Fake::new();
    f.status(Some("running"), None, false, true);
    fs::write(f.root.join("always_fail"), "").unwrap();
    let o = f.run(&[JOB, "--max-unreachable-secs", "2", "--json"]);
    assert_eq!(code(&o), 30, "{}", text(&o.stderr));
    let v: Value = serde_json::from_str(&text(&o.stdout)).expect("single JSON object");
    assert_eq!(v["ok"], false);
    assert_eq!(v["exit_code"], 30);
}

#[test]
fn ssh_blip_is_survived_and_text_output_is_quiet() {
    let f = Fake::new();
    f.status(Some("succeeded"), Some(0), false, false);
    // Call 1 succeeds (terminal would end the wait), so make the blip the first call.
    fs::write(f.root.join("fail_calls"), "1\n").unwrap();
    let o = f.run(&[JOB]);
    assert_eq!(code(&o), 0, "{}", text(&o.stderr));
    let err = text(&o.stderr);
    assert!(err.contains("VM unreachable"), "{err}");
    assert!(err.contains("VM reachable again"), "{err}");
    assert!(err.lines().filter(|l| l.contains("waiting on")).count() == 0);
}

#[test]
fn failed_job_json_is_one_object_with_exit_code() {
    let f = Fake::new();
    f.status(Some("failed"), Some(3), false, false);
    let o = f.run(&[JOB, "--json"]);
    assert_eq!(code(&o), 10);
    let v: Value = serde_json::from_str(&text(&o.stdout)).expect("exactly one JSON document");
    assert_eq!(v["exit_code"], 10);
    assert_eq!(v["exit_reason"], "failed");
    assert_eq!(v["status"]["job"]["state"], "failed");
}

#[test]
fn error_json_carries_apdt_error_code() {
    // No host configured and none passed -> a normal apdt error with an E-code, exit 1.
    let f = Fake::new();
    let o = Command::new(env!("CARGO_BIN_EXE_apdt"))
        .args(["quartus-fit", "status", JOB, "--json"])
        .env("APDT_CONFIG_DIR", f.root.join("cfg"))
        .output()
        .unwrap();
    assert_eq!(code(&o), 1);
    let v: Value = serde_json::from_str(&text(&o.stdout)).unwrap();
    assert_eq!(v["exit_code"], 1);
    assert!(
        v["code"].as_str().is_some_and(|c| c.starts_with('E')),
        "{v}"
    );
    let _: &Path = f.root.as_path();
}
