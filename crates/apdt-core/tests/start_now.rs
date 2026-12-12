use apdt_core::{
    TauError,
    quartus_fit::{
        self, CmdOut, FitStatusInput, QuartusVmConfig, SshConn, SshTransport, force_start_job,
    },
};
use std::{
    cell::RefCell,
    fs,
    path::Path,
    sync::atomic::{AtomicUsize, Ordering},
};

static N: AtomicUsize = AtomicUsize::new(0);

struct Mock {
    verdict: &'static str,
    scripts: RefCell<Vec<String>>,
}
impl SshTransport for Mock {
    fn run_ssh(&self, _: &SshConn, script: &str) -> Result<CmdOut, TauError> {
        self.scripts.borrow_mut().push(script.to_string());
        let stdout = if script.contains("force_start") {
            format!("APDT_FORCE={}\n", self.verdict)
        } else {
            "---APDT_META_START---\nJOB_ID=fit-1-a\nSTATE=running\n---APDT_META_END---\n---APDT_STATUS_START---\nALIVE=1\n---APDT_STATUS_END---\n".into()
        };
        Ok(CmdOut {
            status: 0,
            stdout,
            stderr: String::new(),
        })
    }
    fn rsync_upload(&self, _: &SshConn, _: &Path, _: &str, _: &[String]) -> Result<(), TauError> {
        Ok(())
    }
    fn pull_outputs(
        &self,
        _: &SshConn,
        _: &str,
        _: &Path,
        _: bool,
        _: &[String],
    ) -> Result<Vec<String>, TauError> {
        Ok(vec![])
    }
}

fn run(verdict: &'static str, job: &str) -> (Result<(), String>, Vec<String>) {
    let dir = std::env::temp_dir().join(format!(
        "apdt-start-now-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    fs::create_dir_all(&dir).unwrap();
    quartus_fit::write_vm_config(
        &dir,
        &QuartusVmConfig {
            host: Some("user@vm".into()),
            ..Default::default()
        },
    )
    .unwrap();
    let m = Mock {
        verdict,
        scripts: RefCell::new(vec![]),
    };
    let r = force_start_job(
        &m,
        &dir,
        &FitStatusInput {
            job_id: Some(job.into()),
            ..Default::default()
        },
    )
    .map(|_| ())
    .map_err(|e| e.message);
    let _ = fs::remove_dir_all(&dir);
    (r, m.scripts.into_inner())
}

#[test]
fn start_now_writes_the_marker_only_in_the_named_jobs_directory() {
    let (r, scripts) = run("requested", "fit-1-a");
    assert!(r.is_ok(), "{r:?}");
    let first = &scripts[0];
    assert!(first.contains("fit-1-a/force_start"), "{first}");
    assert!(first.contains("'queued'"), "only a queued job is started");
    assert!(scripts.len() >= 2, "status is read back afterwards");
}

#[test]
fn start_now_refuses_a_job_that_is_not_queued_or_unknown() {
    let (r, _) = run("not_queued:running", "fit-1-a");
    assert!(r.unwrap_err().contains("running"));
    let (r, _) = run("missing", "fit-1-a");
    assert!(r.unwrap_err().contains("no record"));
    let (r, scripts) = run("requested", "../etc");
    assert!(
        r.is_err() && scripts.is_empty(),
        "invalid ids never reach the VM"
    );
}
