//! Runs the real job-list shell (only its JOBS section, the rest needs a Linux VM) against fake job directories,
//! so what the app reads back after Hold or a reorder (`paused`, `queue_rank`) is checked end to end.
#![cfg(unix)]
use apdt_core::{
    TauError,
    quartus_fit::{
        self, CmdOut, FitStatusInput, QuartusVmConfig, SshConn, SshTransport, pause_job,
        reorder_queue,
    },
};
use std::{fs, path::Path, process::Command};

struct Local;
impl SshTransport for Local {
    fn run_ssh(&self, _: &SshConn, script: &str) -> Result<CmdOut, TauError> {
        let script = match (
            script.find("echo '---APDT_JOBS_START---'"),
            script.find("echo '---APDT_JOBS_END---'"),
        ) {
            (Some(a), Some(b)) => {
                let end = b + "echo '---APDT_JOBS_END---'".len();
                script[a..end].to_string()
            }
            _ => script.to_string(),
        };
        let out = Command::new("sh").arg("-c").arg(&script).output().unwrap();
        Ok(CmdOut {
            status: out.status.code().unwrap_or(1),
            stdout: String::from_utf8_lossy(&out.stdout).into(),
            stderr: String::from_utf8_lossy(&out.stderr).into(),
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

#[test]
fn hold_and_reorder_show_up_in_the_job_list_the_app_reads() {
    let dir = std::env::temp_dir().join(format!("apdt-qlist-{}", std::process::id()));
    let jobs = dir.join("jobs");
    let _ = fs::remove_dir_all(&dir);
    for (id, t) in [
        ("fit-1-a", "2026-12-03T11:00:00Z"),
        ("fit-2-b", "2026-12-03T11:01:00Z"),
        ("fit-3-c", "2026-12-03T11:02:00Z"),
    ] {
        fs::create_dir_all(jobs.join(id)).unwrap();
        fs::write(
            jobs.join(id).join("meta.env"),
            format!(
                "JOB_ID={id}\nSTATE=queued\nLABEL={id}\nQUEUED_AT={t}\nWRAPPER_PID={}\n{}",
                std::process::id(),
                if id == "fit-2-b" { "" } else { "QUEUE_CTL=1\n" }
            ),
        )
        .unwrap();
    }
    quartus_fit::write_vm_config(
        &dir,
        &QuartusVmConfig {
            host: Some("u@h".into()),
            jobs_dir: Some(jobs.to_string_lossy().into()),
            ..Default::default()
        },
    )
    .unwrap();

    let ids = vec![
        "fit-3-c".to_string(),
        "fit-1-a".to_string(),
        "fit-2-b".to_string(),
    ];
    let st = reorder_queue(&Local, &dir, None, None, None, &ids).unwrap();
    let rank = |id: &str| {
        st.recent_jobs
            .iter()
            .find(|j| j.job_id == id)
            .unwrap()
            .queue_rank
    };
    assert_eq!(rank("fit-3-c"), Some(1));
    assert_eq!(rank("fit-1-a"), Some(2));
    assert_eq!(rank("fit-2-b"), Some(3));

    let input = FitStatusInput {
        job_id: Some("fit-1-a".into()),
        ..Default::default()
    };
    let flags: Vec<(String, bool)> = st
        .recent_jobs
        .iter()
        .map(|j| (j.job_id.clone(), j.queue_ctl))
        .collect();
    assert!(flags.contains(&("fit-1-a".into(), true)), "{flags:?}");
    assert!(
        flags.contains(&("fit-2-b".into(), false)),
        "a job queued by an older apdt is flagged: {flags:?}"
    );
    // The single-job answer of pause/resume itself.
    let st = pause_job(&Local, &dir, &input, false).unwrap();
    assert!(st.job.as_ref().unwrap().paused, "{:?}", st.job);
    // And the list the app reads back afterwards.
    let list = quartus_fit::check_status(&Local, &dir, &FitStatusInput::default()).unwrap();
    let a = list
        .recent_jobs
        .iter()
        .find(|j| j.job_id == "fit-1-a")
        .unwrap();
    assert!(a.paused, "a held job is reported as paused: {a:?}");
    assert_eq!(a.state, "queued");
    assert_eq!(a.queue_rank, Some(2), "a held job keeps its place");
    let st = pause_job(&Local, &dir, &input, true).unwrap();
    assert!(!st.job.as_ref().unwrap().paused);
    let list = quartus_fit::check_status(&Local, &dir, &FitStatusInput::default()).unwrap();
    assert!(
        !list
            .recent_jobs
            .iter()
            .find(|j| j.job_id == "fit-1-a")
            .unwrap()
            .paused
    );
    assert!(
        list.recent_jobs
            .iter()
            .all(|j| j.git_branch.is_none() && j.label.as_deref() == Some(j.job_id.as_str())),
        "the extra list columns never leak into other fields"
    );
    let _ = fs::remove_dir_all(&dir);
}
