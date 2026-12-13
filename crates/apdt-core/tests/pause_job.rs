use apdt_core::{
    TauError,
    quartus_fit::{
        self, CmdOut, FitStatusInput, QuartusVmConfig, SshConn, SshTransport, pause_job,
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
        let stdout = if script.contains("APDT_PAUSE=") {
            format!("APDT_PAUSE={}\n", self.verdict)
        } else {
            "---APDT_META_START---\nJOB_ID=fit-1-a\nSTATE=running\n---APDT_META_END---\n---APDT_STATUS_START---\nALIVE=1\nPAUSED=1\nPAUSED_SECS=42\n---APDT_STATUS_END---\n".into()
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

type Outcome = (Result<(bool, u64), String>, Vec<String>);

fn run(verdict: &'static str, job: &str, resume: bool) -> Outcome {
    let dir = std::env::temp_dir().join(format!(
        "apdt-pause-{}-{}",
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
    let r = pause_job(
        &m,
        &dir,
        &FitStatusInput {
            job_id: Some(job.into()),
            ..Default::default()
        },
        resume,
    )
    .map(|s| {
        let j = s.job.unwrap();
        (j.paused, j.paused_secs)
    })
    .map_err(|e| e.message);
    let _ = fs::remove_dir_all(&dir);
    (r, m.scripts.into_inner())
}

#[test]
fn pause_touches_only_the_named_job_and_reads_the_paused_state_back() {
    let (r, scripts) = run("paused", "fit-1-a", false);
    assert_eq!(r.unwrap(), (true, 42));
    let first = &scripts[0];
    assert!(first.contains("fit-1-a/hold"), "{first}");
    assert!(first.contains("kill -STOP"), "{first}");
    assert!(!first.contains("kill -CONT"), "{first}");
    assert!(first.contains("adopted"), "adopted jobs are refused");
    assert!(scripts.len() >= 2, "status is read back afterwards");
}

#[test]
fn resume_continues_the_group_and_records_the_paused_time() {
    let (r, scripts) = run("resumed", "fit-1-a", true);
    assert!(r.is_ok(), "{r:?}");
    let first = &scripts[0];
    assert!(first.contains("kill -CONT"), "{first}");
    assert!(first.contains("paused_total"), "{first}");
    assert!(!first.contains("kill -STOP"), "{first}");
}

#[test]
fn pause_and_resume_refuse_jobs_in_the_wrong_state() {
    for (verdict, resume, word) in [
        ("not_active", false, "not queued or running"),
        ("adopted", false, "adopted"),
        ("already", false, "already paused"),
        ("not_paused", true, "not paused"),
        ("missing", false, "no record"),
    ] {
        let (r, _) = run(verdict, "fit-1-a", resume);
        let e = r.unwrap_err();
        assert!(e.contains(word), "{verdict}: {e}");
    }
    let (r, scripts) = run("paused", "../etc", false);
    assert!(
        r.is_err() && scripts.is_empty(),
        "invalid ids never reach the VM"
    );
}

#[cfg(unix)]
mod real_signals {
    use super::*;
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};

    /// Runs the pause/resume script with a real `sh` on this machine; every other call gets a canned status.
    struct Local;
    impl SshTransport for Local {
        fn run_ssh(&self, _: &SshConn, script: &str) -> Result<CmdOut, TauError> {
            if script.contains("APDT_PAUSE=") {
                let out = Command::new("sh").arg("-c").arg(script).output().unwrap();
                return Ok(CmdOut {
                    status: out.status.code().unwrap_or(1),
                    stdout: String::from_utf8_lossy(&out.stdout).into(),
                    stderr: String::from_utf8_lossy(&out.stderr).into(),
                });
            }
            Ok(CmdOut {
                status: 0,
                stdout: "---APDT_META_START---\nJOB_ID=fit-9-z\nSTATE=running\n---APDT_META_END---\n---APDT_STATUS_START---\nALIVE=1\n---APDT_STATUS_END---\n".into(),
                stderr: String::new(),
            })
        }
        fn rsync_upload(
            &self,
            _: &SshConn,
            _: &Path,
            _: &str,
            _: &[String],
        ) -> Result<(), TauError> {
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

    fn state_of(pid: u32) -> String {
        let out = Command::new("ps")
            .args(["-o", "state=", "-p", &pid.to_string()])
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    fn wait_state(pid: u32, stopped: bool) -> String {
        for _ in 0..50 {
            let st = state_of(pid);
            if st.starts_with('T') == stopped && !st.is_empty() {
                return st;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        state_of(pid)
    }

    #[test]
    fn a_running_jobs_process_group_is_frozen_and_continued_for_real() {
        let dir = std::env::temp_dir().join(format!("apdt-pause-real-{}", std::process::id()));
        let jobs = dir.join("jobs");
        let job = jobs.join("fit-9-z");
        fs::create_dir_all(&job).unwrap();
        quartus_fit::write_vm_config(
            &dir,
            &QuartusVmConfig {
                host: Some("user@vm".into()),
                jobs_dir: Some(jobs.to_string_lossy().into()),
                ..Default::default()
            },
        )
        .unwrap();
        // A stand-in for the wrapper: a shell that is its own process group leader, with a child.
        let mut wrapper = Command::new("sh")
            .args(["-c", "sleep 60 & wait"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0)
            .spawn()
            .unwrap();
        let pid = wrapper.id();
        fs::write(
            job.join("meta.env"),
            format!("JOB_ID=fit-9-z\nSTATE=running\nWRAPPER_PID={pid}\n"),
        )
        .unwrap();
        let input = FitStatusInput {
            job_id: Some("fit-9-z".into()),
            ..Default::default()
        };

        pause_job(&Local, &dir, &input, false).unwrap();
        assert!(
            wait_state(pid, true).starts_with('T'),
            "the wrapper is stopped"
        );
        assert!(job.join("paused").exists());
        let again = pause_job(&Local, &dir, &input, false).unwrap_err();
        assert!(
            again.message.contains("already paused"),
            "{}",
            again.message
        );

        pause_job(&Local, &dir, &input, true).unwrap();
        assert!(
            !wait_state(pid, false).starts_with('T'),
            "the wrapper runs again"
        );
        assert!(!job.join("paused").exists());
        let total: u64 = fs::read_to_string(job.join("paused_total"))
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        assert!(total < 60, "paused time is recorded: {total}");
        let not_paused = pause_job(&Local, &dir, &input, true).unwrap_err();
        assert!(not_paused.message.contains("not paused"));

        // Clean up: stop the stand-in's child, then let the frozen wrapper run to exit.
        pause_job(&Local, &dir, &input, false).unwrap();
        assert!(wait_state(pid, true).starts_with('T'));
        let _ = Command::new("pkill")
            .args(["-TERM", "-P", &pid.to_string()])
            .status();
        let _ = Command::new("kill")
            .args(["-TERM", &pid.to_string()])
            .status();
        let _ = Command::new("kill")
            .args(["-CONT", &pid.to_string()])
            .status();
        let _ = wrapper.wait();
        let _ = fs::remove_dir_all(&dir);
    }
}

#[test]
fn reorder_writes_ranks_only_for_the_listed_jobs_in_order() {
    use apdt_core::quartus_fit::reorder_queue;
    let dir = std::env::temp_dir().join(format!(
        "apdt-reorder-{}-{}",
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
        verdict: "2",
        scripts: RefCell::new(vec![]),
    };
    // The mock answers any script containing APDT_PAUSE=; give reorder its own marker.
    struct Reorder(Mock);
    impl SshTransport for Reorder {
        fn run_ssh(&self, c: &SshConn, script: &str) -> Result<CmdOut, TauError> {
            if script.contains("APDT_REORDER=") {
                self.0.scripts.borrow_mut().push(script.to_string());
                return Ok(CmdOut {
                    status: 0,
                    stdout: "APDT_REORDER=2\n".into(),
                    stderr: String::new(),
                });
            }
            self.0.run_ssh(c, script)
        }
        fn rsync_upload(
            &self,
            c: &SshConn,
            a: &Path,
            b: &str,
            d: &[String],
        ) -> Result<(), TauError> {
            self.0.rsync_upload(c, a, b, d)
        }
        fn pull_outputs(
            &self,
            c: &SshConn,
            a: &str,
            b: &Path,
            d: bool,
            e: &[String],
        ) -> Result<Vec<String>, TauError> {
            self.0.pull_outputs(c, a, b, d, e)
        }
    }
    let t = Reorder(m);
    let ids = vec!["fit-1-b".to_string(), "fit-1-a".to_string()];
    reorder_queue(&t, &dir, None, None, None, &ids).unwrap();
    let script = t.0.scripts.borrow()[0].clone();
    assert!(script.contains("for id in fit-1-b fit-1-a;"), "{script}");
    assert!(script.contains("'queued'"), "only queued jobs get a rank");
    assert!(reorder_queue(&t, &dir, None, None, None, &[]).is_err());
    let bad = vec!["../x".to_string()];
    assert!(reorder_queue(&t, &dir, None, None, None, &bad).is_err());
    let _ = fs::remove_dir_all(&dir);
}
