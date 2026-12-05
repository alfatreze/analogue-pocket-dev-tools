//! `quartus-fit adopt`: registers a run started outside apdt. The adopt script runs for real in a
//! local `sh` against temp directories; there is no VM.

#![cfg(unix)]

use apdt_core::{
    TauError,
    quartus_fit::{
        AdoptFitInput, CmdOut, QuartusVmConfig, SshConn, SshTransport, adopt_fit, write_vm_config,
    },
};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant},
};

static N: AtomicU64 = AtomicU64::new(0);

struct Scratch {
    root: PathBuf,
    cfg: PathBuf,
    jobs: PathBuf,
}

impl Scratch {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "apdt-adopt-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        let root = fs::canonicalize({
            fs::create_dir_all(&root).unwrap();
            &root
        })
        .unwrap();
        let cfg = root.join("cfg");
        let jobs = root.join("jobs");
        fs::create_dir_all(&cfg).unwrap();
        write_vm_config(
            &cfg,
            &QuartusVmConfig {
                host: Some("tester@localhost".into()),
                jobs_dir: Some(jobs.to_string_lossy().into_owned()),
                ..QuartusVmConfig::default()
            },
        )
        .unwrap();
        Scratch { root, cfg, jobs }
    }

    fn run_dir(&self, name: &str, files: &[(&str, &str)]) -> PathBuf {
        let d = self.root.join(name);
        fs::create_dir_all(&d).unwrap();
        for (f, body) in files {
            fs::write(d.join(f), body).unwrap();
        }
        d
    }

    fn job_file(&self, job: &str, name: &str) -> Option<String> {
        fs::read_to_string(self.jobs.join(job).join(name)).ok()
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

/// Runs the "remote" script in a local shell.
struct Local;

impl SshTransport for Local {
    fn run_ssh(&self, _conn: &SshConn, script: &str) -> Result<CmdOut, TauError> {
        let o = Command::new("sh").arg("-c").arg(script).output().unwrap();
        Ok(CmdOut {
            status: o.status.code().unwrap_or(-1),
            stdout: String::from_utf8_lossy(&o.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&o.stderr).into_owned(),
        })
    }
    fn rsync_upload(&self, _: &SshConn, _: &Path, _: &str, _: &[String]) -> Result<(), TauError> {
        unreachable!()
    }
    fn pull_outputs(
        &self,
        _: &SshConn,
        _: &str,
        _: &Path,
        _: bool,
        _: &[String],
    ) -> Result<Vec<String>, TauError> {
        unreachable!()
    }
}

fn adopt(
    s: &Scratch,
    dir: &Path,
    pid: Option<u32>,
) -> Result<apdt_core::quartus_fit::AdoptFitResult, TauError> {
    adopt_fit(
        &Local,
        &s.cfg,
        &AdoptFitInput {
            remote_dir: Some(dir.to_string_lossy().into_owned()),
            label: Some("ext_s1".into()),
            pid,
            project_name: Some("proj".into()),
            agent: Some("tester".into()),
            ..AdoptFitInput::default()
        },
    )
}

const FLOW_OK: &str = "; Flow Status ; Successful - Thu Dec  3 23:05:53 2026 ;\n";
const FLOW_BAD: &str = "; Flow Status ; Flow Failed - Thu Dec  3 23:05:53 2026 ;\n";

#[test]
fn a_finished_full_compile_is_recorded_from_its_flow_report() {
    let s = Scratch::new();
    let dir = s.run_dir("ok", &[("probe.flow.rpt", FLOW_OK)]);
    let res = adopt(&s, &dir, None).unwrap();
    assert_eq!(res.state, "succeeded");
    assert!(res.pids.is_empty());
    assert!(res.job_id.starts_with("fit-") && res.job_id.contains("ext_s1"));
    let meta = s.job_file(&res.job_id, "meta.env").unwrap();
    assert!(meta.contains("STATE=succeeded"), "{meta}");
    assert!(meta.contains("LABEL=ext_s1") && meta.contains("PROJECT_NAME=proj"));
    assert_eq!(s.job_file(&res.job_id, "exit_code").unwrap().trim(), "0");
    let events = s.job_file(&res.job_id, "events.ndjson").unwrap();
    assert!(events.contains("\"kind\":\"started\"") && events.contains("\"state\":\"succeeded\""));
}

#[test]
fn a_failed_flow_is_recorded_as_failed() {
    let s = Scratch::new();
    let dir = s.run_dir("bad", &[("probe.flow.rpt", FLOW_BAD)]);
    let res = adopt(&s, &dir, None).unwrap();
    assert_eq!(res.state, "failed");
    assert_eq!(s.job_file(&res.job_id, "exit_code").unwrap().trim(), "1");
}

#[test]
fn a_map_only_run_is_judged_by_its_synthesis_summary() {
    let s = Scratch::new();
    let ok = s.run_dir(
        "map_ok",
        &[(
            "probe.map.summary",
            "Analysis & Synthesis Status : Successful - Thu Dec  3 22:21:36 2026\n",
        )],
    );
    assert_eq!(adopt(&s, &ok, None).unwrap().state, "succeeded");
    let none = s.run_dir("no_reports", &[]);
    assert_eq!(
        adopt(&s, &none, None).unwrap().state,
        "failed",
        "no report at all cannot count as success"
    );
}

#[test]
fn a_log_file_becomes_the_jobs_fit_log() {
    let s = Scratch::new();
    let dir = s.run_dir(
        "withlog",
        &[("probe.flow.rpt", FLOW_OK), ("my.log", "Info: hello\n")],
    );
    let res = adopt_fit(
        &Local,
        &s.cfg,
        &AdoptFitInput {
            remote_dir: Some(dir.to_string_lossy().into_owned()),
            log_file: Some(dir.join("my.log").to_string_lossy().into_owned()),
            ..AdoptFitInput::default()
        },
    )
    .unwrap();
    assert_eq!(s.job_file(&res.job_id, "fit.log").unwrap(), "Info: hello\n");
    assert!(
        res.label.contains("withlog"),
        "label defaults to the dir name"
    );
}

#[test]
fn bad_input_is_refused() {
    let s = Scratch::new();
    let missing = s.root.join("nope");
    let err = adopt(&s, &missing, None).unwrap_err();
    assert!(err.message.contains("does not exist"), "{}", err.message);
    let dir = s.run_dir("d", &[]);
    let err = adopt(&s, &dir, Some(999_999)).unwrap_err();
    assert!(err.message.contains("not running"), "{}", err.message);
    let err = adopt_fit(&Local, &s.cfg, &AdoptFitInput::default()).unwrap_err();
    assert!(err.message.contains("remote_dir"));
    let err = adopt(&s, &dir, Some(1)).unwrap_err();
    assert!(err.message.contains("pid"));
}

#[test]
fn a_running_process_is_followed_until_it_ends() {
    let s = Scratch::new();
    let dir = s.run_dir("live", &[("probe.flow.rpt", FLOW_OK)]);
    let mut child = Command::new("sleep").arg("120").spawn().unwrap();
    let res = adopt(&s, &dir, Some(child.id())).unwrap();
    assert_eq!(res.state, "running");
    assert_eq!(res.pids, vec![child.id()]);
    let meta = s.job_file(&res.job_id, "meta.env").unwrap();
    assert!(meta.contains("STATE=running"), "{meta}");
    assert_eq!(
        s.job_file(&res.job_id, "child.pid").unwrap().trim(),
        child.id().to_string()
    );
    assert!(s.job_file(&res.job_id, "exit_code").is_none());

    child.kill().unwrap();
    child.wait().unwrap();
    let deadline = Instant::now() + Duration::from_secs(45);
    while s.job_file(&res.job_id, "exit_code").is_none() {
        assert!(Instant::now() < deadline, "watcher never recorded the end");
        std::thread::sleep(Duration::from_millis(500));
    }
    let meta = s.job_file(&res.job_id, "meta.env").unwrap();
    assert!(meta.contains("STATE=succeeded"), "{meta}");
    assert!(s.job_file(&res.job_id, "child.pid").is_none());
}
