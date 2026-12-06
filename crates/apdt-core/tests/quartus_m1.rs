//! Host-side tests for the Quartus VM alerts brief, milestone M1 (reliable waiting and
//! honest results). Nothing here touches a real VM: transports are mocks or run the
//! generated shell scripts locally against temp directories.

use apdt_core::{
    ErrorCode, TauError,
    quartus_fit::{self, CmdOut, PullFitInput, SshConn, SshTransport, render_run_script},
    quartus_wait::{
        self, EXIT_JOB_CANCELED, EXIT_JOB_FAILED, EXIT_JOB_LOST, EXIT_NOT_FOUND, EXIT_OK,
        EXIT_OTHER, EXIT_TIMEOUT, EXIT_UNREACHABLE, RetryFailure, WaitClock, WaitEvent,
        WaitOptions, WaitOutcome,
    },
};
use serde_json::{Value, json};
use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    fs,
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

struct Scratch(PathBuf);

impl Scratch {
    fn new(tag: &str) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let p = std::env::temp_dir().join(format!(
            "apdt-m1-{tag}-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&p).unwrap();
        Self(p)
    }
    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

// ---------------------------------------------------------------- wait loop

struct FakeClock {
    now: Cell<Duration>,
    sleeps: RefCell<Vec<Duration>>,
}

impl FakeClock {
    fn new() -> Self {
        Self {
            now: Cell::new(Duration::ZERO),
            sleeps: RefCell::new(Vec::new()),
        }
    }
}

impl WaitClock for FakeClock {
    fn elapsed(&self) -> Duration {
        self.now.get()
    }
    fn sleep(&self, d: Duration) {
        self.now.set(self.now.get() + d);
        self.sleeps.borrow_mut().push(d);
    }
}

fn io_err(msg: &str) -> TauError {
    TauError {
        code: ErrorCode::Io,
        message: msg.to_string(),
    }
}

fn blip() -> TauError {
    io_err("SSH status check failed (exit 255): Timeout, server 127.0.0.1 not responding")
}

fn status(state: &str) -> Value {
    json!({"job": {"state": state}, "log_tail": []})
}

fn run_wait(
    opts: WaitOptions,
    script: Vec<Result<Value, TauError>>,
) -> (WaitOutcome, Vec<WaitEvent>, FakeClock) {
    let clock = FakeClock::new();
    let queue = RefCell::new(VecDeque::from(script));
    let mut events = Vec::new();
    let outcome = quartus_wait::wait_for_job(
        &clock,
        &opts,
        || {
            queue
                .borrow_mut()
                .pop_front()
                .expect("poller called more often than scripted")
        },
        |e| events.push(e),
    );
    (outcome, events, clock)
}

fn opts(poll: u64, timeout: u64, max_unreachable: u64) -> WaitOptions {
    WaitOptions::from_secs(poll, timeout, max_unreachable)
}

#[test]
fn ssh_blip_does_not_end_the_wait() {
    // 2nd and 3rd status calls fail with "Timeout, server not responding".
    let (out, events, _) = run_wait(
        opts(10, 86_400, 1_800),
        vec![
            Ok(status("running")),
            Err(blip()),
            Err(blip()),
            Ok(status("succeeded")),
        ],
    );
    assert_eq!(out.exit_code(), EXIT_OK);
    assert!(matches!(out, WaitOutcome::Terminal { .. }));
    let unreachable = events
        .iter()
        .filter(|e| matches!(e, WaitEvent::Unreachable { .. }))
        .count();
    let reachable = events
        .iter()
        .filter(|e| matches!(e, WaitEvent::Reachable { .. }))
        .count();
    assert_eq!((unreachable, reachable), (1, 1), "one line down, one up");
}

#[test]
fn long_outage_exits_30_never_a_job_outcome() {
    let mut script = vec![Ok(status("running"))];
    script.extend((0..50).map(|_| Err(blip())));
    let (out, _, clock) = run_wait(opts(60, 86_400, 600), script);
    assert_eq!(out.exit_code(), EXIT_UNREACHABLE);
    assert!(!matches!(
        out.exit_code(),
        EXIT_JOB_FAILED | EXIT_JOB_CANCELED | EXIT_JOB_LOST
    ));
    // Back-off doubles up to the 300 s cap.
    let sleeps = clock.sleeps.borrow();
    assert_eq!(sleeps[0], Duration::from_secs(60)); // normal poll
    assert_eq!(sleeps[1], Duration::from_secs(120));
    assert_eq!(sleeps[2], Duration::from_secs(240));
    assert!(sleeps.iter().all(|d| *d <= Duration::from_secs(300)));
}

#[test]
fn exit_codes_follow_the_table() {
    let cases = [
        ("succeeded", EXIT_OK),
        ("failed", EXIT_JOB_FAILED),
        ("canceled", EXIT_JOB_CANCELED),
        ("lost", EXIT_JOB_LOST),
    ];
    for (state, code) in cases {
        let (out, _, _) = run_wait(opts(10, 0, 60), vec![Ok(status(state))]);
        assert_eq!(out.exit_code(), code, "state {state}");
        assert_eq!(quartus_wait::exit_code_for_state(state), code);
    }
    assert_eq!(quartus_wait::EXIT_USAGE, 2);

    let nf = TauError {
        code: ErrorCode::NotFound,
        message: "fit job 'x' not found on user@vm (/tmp/x).".into(),
    };
    let (out, _, _) = run_wait(opts(10, 0, 60), vec![Err(nf)]);
    assert_eq!(out.exit_code(), EXIT_NOT_FOUND);

    let perm = io_err("SSH status check failed (exit 1): Permission denied (publickey).");
    let (out, _, _) = run_wait(opts(10, 0, 60), vec![Err(perm)]);
    assert_eq!(
        out.exit_code(),
        EXIT_OTHER,
        "non-transient errors stop at once"
    );
}

#[test]
fn timeout_exits_20_and_zero_means_no_limit() {
    let script = (0..20).map(|_| Ok(status("running"))).collect();
    let (out, _, _) = run_wait(opts(10, 60, 600), script);
    assert_eq!(out.exit_code(), EXIT_TIMEOUT);

    // timeout 0 = unlimited: many polls later the job still finishes with 0.
    let mut script: Vec<_> = (0..500).map(|_| Ok(status("running"))).collect();
    script.push(Ok(status("succeeded")));
    let (out, _, _) = run_wait(opts(10, 0, 600), script);
    assert_eq!(out.exit_code(), EXIT_OK);
}

#[test]
fn default_timeout_is_24h() {
    assert_eq!(quartus_wait::DEFAULT_TIMEOUT_SECS, 86_400);
    assert_eq!(quartus_wait::DEFAULT_MAX_UNREACHABLE_SECS, 1_800);
}

#[test]
fn text_output_is_quiet_only_changes_are_reported() {
    let mut script = vec![Ok(status("queued")), Ok(status("queued"))];
    script.extend((0..30).map(|_| Ok(status("running"))));
    script.push(Ok(json!({
        "job": {"state": "running"},
        "log_tail": [
            "Info: Elapsed time: 00:18:28",
            "Info: Quartus Prime Analysis & Synthesis was successful. 0 errors, 5 warnings"
        ]
    })));
    script.extend((0..5).map(|_| Ok(status("running"))));
    script.push(Ok(status("succeeded")));
    let (_, events, _) = run_wait(opts(10, 0, 600), script);
    let lines: Vec<String> = events.iter().map(|e| e.line("j")).collect();
    assert_eq!(
        lines,
        vec![
            "j: queued",
            "j: queued -> running",
            "j: map done 18m28s",
            "j: running -> succeeded",
        ]
    );
}

#[test]
fn unreachable_event_is_one_bounded_line() {
    let long = format!(
        "SSH status check failed (exit 255): Timeout, server not responding {}\nsecond line",
        "x".repeat(900)
    );
    let (_, events, _) = run_wait(
        opts(10, 0, 600),
        vec![Err(io_err(&long)), Ok(status("lost"))],
    );
    let WaitEvent::Unreachable { error } = &events[0] else {
        panic!("first event should be Unreachable, got {events:?}");
    };
    assert!(!error.contains('\n'));
    assert!(
        error.chars().count() <= 201,
        "len {}",
        error.chars().count()
    );
}

#[test]
fn transient_classification() {
    for m in [
        "SSH status check failed (exit 255): ssh: connect to host x port 22: Operation timed out",
        "SSH status check failed (exit 1): Timeout, server 127.0.0.1 not responding",
        "SSH status check failed (exit 1): ssh: connect to host x port 22: Connection refused",
        "SSH status check failed (exit 1): Connection reset by peer",
        "rsync upload to x failed: rsync: connection unexpectedly closed (0 bytes received so far)",
    ] {
        assert!(
            quartus_wait::is_transient_transport_error(&io_err(m)),
            "should be transient: {m}"
        );
    }
    for m in [
        "SSH status check failed (exit 1): Permission denied (publickey).",
        "cannot prepare Quartus VM config directory '/x': Operation not permitted (check permissions)",
        "invalid job id",
    ] {
        assert!(
            !quartus_wait::is_transient_transport_error(&io_err(m)),
            "must not be transient: {m}"
        );
    }
    let nf = TauError {
        code: ErrorCode::NotFound,
        message: "connection refused".into(),
    };
    assert!(!quartus_wait::is_transient_transport_error(&nf));
}

#[test]
fn retry_transient_recovers_then_gives_up() {
    let clock = FakeClock::new();
    let mut n = 0;
    let r = quartus_wait::retry_transient(
        &clock,
        &opts(10, 0, 600),
        || {
            n += 1;
            if n < 3 { Err(blip()) } else { Ok(7) }
        },
        |_| {},
    );
    assert_eq!(r, Ok(7));

    let clock = FakeClock::new();
    let r: Result<i32, _> =
        quartus_wait::retry_transient(&clock, &opts(10, 0, 100), || Err(blip()), |_| {});
    assert!(matches!(r, Err(RetryFailure::Unreachable { .. })));
    let r: Result<i32, _> = quartus_wait::retry_transient(
        &FakeClock::new(),
        &opts(10, 0, 100),
        || Err(io_err("Permission denied")),
        |_| {},
    );
    assert!(matches!(r, Err(RetryFailure::Error(_))));
}

// ------------------------------------------------- project detection (cwd)

static CWD_LOCK: Mutex<()> = Mutex::new(());

#[test]
fn relative_local_src_records_the_repo_folder_name() {
    let _g = CWD_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let tmp = Scratch::new("git");
    let repo = tmp.path().join("my-fpga-repo");
    fs::create_dir_all(repo.join(".git")).unwrap();
    fs::write(repo.join(".git/HEAD"), "ref: refs/heads/feature/x\n").unwrap();
    let old = std::env::current_dir().unwrap();
    std::env::set_current_dir(&repo).unwrap();
    let (proj, branch) = quartus_fit::detect_git_project_and_branch(Some("."));
    let (proj_cwd, _) = quartus_fit::detect_git_project_and_branch(None);
    std::env::set_current_dir(old).unwrap();
    assert_eq!(proj.as_deref(), Some("my-fpga-repo"));
    assert_eq!(proj_cwd.as_deref(), Some("my-fpga-repo"));
    assert_eq!(branch.as_deref(), Some("feature/x"));
}

// ------------------------------------------- run.sh executed under sh (stubs)

#[cfg(unix)]
mod run_sh {
    use super::*;
    use std::{os::unix::fs::PermissionsExt, process::Command};

    /// run.sh waits while any `quartus_*` process exists, so these tests must not overlap.
    static SERIAL: Mutex<()> = Mutex::new(());

    fn stub(dir: &Path, name: &str, body: &str) {
        let p = dir.join(name);
        fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
    }

    struct Env {
        root: Scratch,
    }

    impl Env {
        fn new() -> Self {
            let root = Scratch::new("runsh");
            let bin = root.path().join("bin");
            fs::create_dir_all(&bin).unwrap();
            // `flock` may be missing (macOS): a single job never contends.
            stub(&bin, "flock", "exit 0");
            stub(
                &bin,
                "quartus_sh",
                "echo 'Info: stub flow'; exit \"${STUB_EXIT:-0}\"",
            );
            Self { root }
        }
        fn job_dir(&self) -> PathBuf {
            self.root.path().join("jobs/fit-1-x")
        }
        fn script(&self, subdir: Option<&str>, compile: &str) -> String {
            let r = self.root.path();
            render_run_script(
                "fit-1-x",
                &r.join("jobs/fit-1-x").to_string_lossy(),
                &r.join("work").to_string_lossy(),
                subdir,
                &r.join("lock").to_string_lossy(),
                &r.join("lock.holder").to_string_lossy(),
                "x",
                None,
                "",
                "",
                compile,
            )
        }
        fn command(&self, script: &str) -> Command {
            let sh = self.root.path().join("run.sh");
            fs::write(&sh, script).unwrap();
            let mut c = Command::new("sh");
            c.arg(&sh).env(
                "PATH",
                format!("{}:/usr/bin:/bin", self.root.path().join("bin").display()),
            );
            c
        }
        fn read(&self, f: &str) -> String {
            fs::read_to_string(self.job_dir().join(f)).unwrap_or_default()
        }
    }

    fn kv(meta: &str, key: &str) -> String {
        meta.lines()
            .find_map(|l| l.strip_prefix(&format!("{key}=")))
            .unwrap_or("")
            .to_string()
    }

    #[test]
    fn success_and_failure_write_final_state() {
        let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let _cwd = super::CWD_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let env = Env::new();
        let s = env.script(None, "quartus_sh --flow compile x");
        assert!(env.command(&s).status().unwrap().success());
        assert_eq!(kv(&env.read("meta.env"), "STATE"), "succeeded");
        assert_eq!(env.read("exit_code").trim(), "0");

        let env = Env::new();
        let s = env.script(None, "quartus_sh --flow compile x");
        env.command(&s).env("STUB_EXIT", "3").status().unwrap();
        let meta = env.read("meta.env");
        assert_eq!(kv(&meta, "STATE"), "failed");
        assert_eq!(
            kv(&meta, "FAIL_REASON"),
            "",
            "ordinary failure is not wrapper_exit"
        );
        assert_eq!(env.read("exit_code").trim(), "3");
    }

    #[test]
    fn wrapper_exit_without_final_state_becomes_failed_wrapper_exit() {
        let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let _cwd = super::CWD_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let env = Env::new();
        // The project subdirectory does not exist -> `cd ... || exit 1` leaves the wrapper
        // without having written a final state; the EXIT trap must finish the record.
        let s = env.script(Some("missing_dir"), "quartus_sh --flow compile x");
        let st = env.command(&s).status().unwrap();
        assert_eq!(st.code(), Some(1));
        let meta = env.read("meta.env");
        assert_eq!(kv(&meta, "STATE"), "failed");
        assert_eq!(kv(&meta, "FAIL_REASON"), "wrapper_exit");
        assert_eq!(env.read("exit_code").trim(), "1");
        assert!(!kv(&meta, "FINISHED_AT").is_empty());
    }

    #[test]
    fn sigkilled_wrapper_leaves_no_final_state() {
        let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let _cwd = super::CWD_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let env = Env::new();
        let s = env.script(None, "sleep 30");
        let mut child = env.command(&s).spawn().unwrap();
        // Wait until the job is running.
        for _ in 0..100 {
            if kv(&env.read("meta.env"), "STATE") == "running"
                && env.job_dir().join("child.pid").exists()
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let child_pid = env.read("child.pid");
        child.kill().unwrap(); // SIGKILL: no trap can run
        let _ = child.wait();
        let _ = Command::new("kill").arg(child_pid.trim()).status();
        assert_eq!(kv(&env.read("meta.env"), "STATE"), "running");
        assert!(
            !env.job_dir().join("exit_code").exists(),
            "stays `lost`, not failed"
        );
    }

    #[test]
    fn meta_keeps_old_keys_and_adds_only_optional_ones() {
        let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let _cwd = super::CWD_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let env = Env::new();
        let s = env.script(None, "quartus_sh --flow compile x");
        env.command(&s).status().unwrap();
        let meta = env.read("meta.env");
        for k in [
            "JOB_ID",
            "STATE",
            "LABEL",
            "AGENT",
            "PROJECT_NAME",
            "GIT_BRANCH",
            "REMOTE_DIR",
            "PROJECT_SUBDIR",
            "QUEUED_AT",
            "STARTED_AT",
            "FINISHED_AT",
            "WRAPPER_PID",
        ] {
            assert!(
                meta.lines().any(|l| l.starts_with(&format!("{k}="))),
                "missing {k}"
            );
        }
    }
}

// ------------------------------------- status/list script run on a local shell

#[cfg(unix)]
mod local_status {
    use super::*;
    use apdt_core::quartus_fit::FitStatusInput;
    use std::{io::Write, process::Command, process::Stdio};

    /// Runs the generated remote script with the local `sh` (no network).
    struct LocalShell;

    impl SshTransport for LocalShell {
        fn run_ssh(&self, _c: &SshConn, script: &str) -> Result<CmdOut, TauError> {
            let mut child = Command::new("sh")
                .arg("-s")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            child
                .stdin
                .take()
                .unwrap()
                .write_all(script.as_bytes())
                .unwrap();
            let o = child.wait_with_output().unwrap();
            Ok(CmdOut {
                status: o.status.code().unwrap_or(1),
                stdout: String::from_utf8_lossy(&o.stdout).into_owned(),
                stderr: String::from_utf8_lossy(&o.stderr).into_owned(),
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

    #[allow(clippy::too_many_arguments)]
    fn make_job(
        jobs: &Path,
        id: &str,
        state: &str,
        label: &str,
        project: &str,
        agent: &str,
        canceled: bool,
        exit: Option<i32>,
    ) {
        let d = jobs.join(id);
        fs::create_dir_all(&d).unwrap();
        fs::write(
            d.join("meta.env"),
            format!(
                "JOB_ID={id}\nSTATE={state}\nLABEL={label}\nAGENT={agent}\nPROJECT_NAME={project}\nGIT_BRANCH=main\nREMOTE_DIR=/x\nQUEUED_AT=2026-01-01T00:00:00Z\nSTARTED_AT=\nFINISHED_AT=\nWRAPPER_PID=999999\n"
            ),
        )
        .unwrap();
        if canceled {
            fs::write(d.join("canceled"), "").unwrap();
        }
        if let Some(e) = exit {
            fs::write(d.join("exit_code"), format!("{e}\n")).unwrap();
        }
    }

    fn setup() -> (Scratch, Scratch) {
        let cfg = Scratch::new("cfg");
        let vm = Scratch::new("vm");
        let jobs = vm.path().join("jobs");
        fs::create_dir_all(&jobs).unwrap();
        // Keep the list script's disk/folder scan inside the temp dir (not $HOME).
        fs::create_dir_all(vm.path().join("base")).unwrap();
        quartus_fit::write_vm_config(
            cfg.path(),
            &quartus_fit::QuartusVmConfig {
                host: Some("user@vm".into()),
                jobs_dir: Some(jobs.to_string_lossy().into_owned()),
                lock_file: Some(vm.path().join("lock").to_string_lossy().into_owned()),
                remote_base_dir: Some(vm.path().join("base").to_string_lossy().into_owned()),
                ..Default::default()
            },
        )
        .unwrap();
        (cfg, vm)
    }

    fn list(cfg: &Scratch, input: FitStatusInput) -> Vec<(String, String)> {
        quartus_fit::check_status(&LocalShell, cfg.path(), &input)
            .unwrap()
            .recent_jobs
            .into_iter()
            .map(|j| (j.job_id, j.state))
            .collect()
    }

    /// Runs the generated script with a fake `ps` first on PATH, so tests control the process table.
    struct FakePs {
        dir: PathBuf,
    }

    impl FakePs {
        fn new(scratch: &Path, with_live_fit: bool) -> Self {
            let dir = scratch.join("fakebin");
            fs::create_dir_all(&dir).unwrap();
            let live_simple = if with_live_fit {
                "echo '  4243 /opt/intelFPGA/bin/quartus_fit --read_settings_files=on core_top'"
            } else {
                ":"
            };
            let live_detail = if with_live_fit {
                "echo '  4243     1 vmuser  95.0  1.0 00:10 /opt/intelFPGA/bin/quartus_fit --read_settings_files=on core_top'"
            } else {
                ":"
            };
            let script = format!(
                "#!/bin/sh\ncase \"$*\" in\n\
                 *ppid=*) echo '  4242     1 vmuser   0.0  0.0 00:10 [quartus_map] <defunct>'; {live_detail} ;;\n\
                 *pid=*) echo '  4242 [quartus_map] <defunct>'; {live_simple} ;;\n\
                 *) echo '[quartus_map] <defunct>'; {live_simple_args} ;;\nesac\n",
                live_simple_args = if with_live_fit {
                    "echo '/opt/intelFPGA/bin/quartus_fit --read_settings_files=on core_top'"
                } else {
                    ":"
                },
            );
            let ps = dir.join("ps");
            fs::write(&ps, script).unwrap();
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&ps, fs::Permissions::from_mode(0o755)).unwrap();
            Self { dir }
        }
    }

    impl SshTransport for FakePs {
        fn run_ssh(&self, c: &SshConn, script: &str) -> Result<CmdOut, TauError> {
            let wrapped = format!(
                "PATH='{}':\"$PATH\"; export PATH\n{script}",
                self.dir.display()
            );
            LocalShell.run_ssh(c, &wrapped)
        }
        fn rsync_upload(
            &self,
            c: &SshConn,
            a: &Path,
            b: &str,
            d: &[String],
        ) -> Result<(), TauError> {
            LocalShell.rsync_upload(c, a, b, d)
        }
        fn pull_outputs(
            &self,
            c: &SshConn,
            a: &str,
            b: &Path,
            d: bool,
            e: &[String],
        ) -> Result<Vec<String>, TauError> {
            LocalShell.pull_outputs(c, a, b, d, e)
        }
    }

    #[test]
    fn a_defunct_quartus_process_is_not_an_external_process_and_does_not_make_the_vm_busy() {
        let (cfg, vm) = setup();
        let ps = FakePs::new(vm.path(), false);
        let res = quartus_fit::check_status(&ps, cfg.path(), &FitStatusInput::default()).unwrap();
        assert!(
            res.external_quartus_procs.is_empty(),
            "zombie listed as external: {:?}",
            res.external_quartus_procs
        );
        assert!(
            res.active_processes.is_empty(),
            "{:?}",
            res.active_processes
        );
        assert!(!res.vm_busy, "a zombie must not hold the VM busy");
    }

    #[test]
    fn a_live_quartus_process_is_still_reported_next_to_a_defunct_one() {
        let (cfg, vm) = setup();
        let ps = FakePs::new(vm.path(), true);
        let res = quartus_fit::check_status(&ps, cfg.path(), &FitStatusInput::default()).unwrap();
        assert_eq!(
            res.external_quartus_procs.len(),
            1,
            "{:?}",
            res.external_quartus_procs
        );
        assert!(res.external_quartus_procs[0].contains("quartus_fit"));
        assert!(res.vm_busy);
    }

    #[test]
    fn canceled_marker_is_listed_canceled_not_lost() {
        let (cfg, vm) = setup();
        let jobs = vm.path().join("jobs");
        // Canceled while running: wrapper killed before it could write STATE=canceled.
        make_job(&jobs, "fit-1-a", "running", "a", "p", "cli", true, None);
        // Wrapper vanished with no marker: lost.
        make_job(&jobs, "fit-2-b", "running", "b", "p", "cli", false, None);
        let got = list(&cfg, FitStatusInput::default());
        assert!(
            got.contains(&("fit-1-a".into(), "canceled".into())),
            "{got:?}"
        );
        assert!(got.contains(&("fit-2-b".into(), "lost".into())), "{got:?}");
    }

    #[test]
    fn cancel_names_one_job_and_touches_nothing_else() {
        let (cfg, vm) = setup();
        let jobs = vm.path().join("jobs");
        make_job(&jobs, "fit-1-a", "running", "a", "p", "cli", false, None);
        make_job(&jobs, "fit-2-b", "running", "b", "p", "cli", false, None);
        let spawn = |id: &str| {
            let child = Command::new("sleep").arg("60").spawn().unwrap();
            fs::write(jobs.join(id).join("child.pid"), child.id().to_string()).unwrap();
            child
        };
        let (mut target, mut bystander) = (spawn("fit-1-a"), spawn("fit-2-b"));
        let res = quartus_fit::check_status(
            &LocalShell,
            cfg.path(),
            &FitStatusInput {
                job_id: Some("fit-1-a".into()),
                cancel: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(res.job.as_ref().unwrap().state, "canceled");
        assert!(jobs.join("fit-1-a/canceled").exists());
        assert!(!jobs.join("fit-2-b/canceled").exists());
        // The named job's process got SIGTERM; the other job's process is untouched.
        assert!(target.wait().is_ok_and(|s| !s.success()));
        assert!(
            bystander.try_wait().unwrap().is_none(),
            "bystander was killed"
        );
        let _ = bystander.kill();
        let _ = bystander.wait();
    }

    #[test]
    fn list_filters_and_limit() {
        let (cfg, vm) = setup();
        let jobs = vm.path().join("jobs");
        make_job(
            &jobs,
            "fit-1-a",
            "failed",
            "seed_s1",
            "alpha",
            "codex",
            false,
            Some(2),
        );
        make_job(
            &jobs,
            "fit-2-b",
            "succeeded",
            "seed_s2",
            "alpha",
            "claude-code",
            false,
            Some(0),
        );
        make_job(
            &jobs,
            "fit-3-c",
            "succeeded",
            "other",
            "beta",
            "claude-code",
            false,
            Some(0),
        );
        let ids = |v: Vec<(String, String)>| {
            let mut ids: Vec<_> = v.into_iter().map(|(i, _)| i).collect();
            ids.sort();
            ids
        };
        let by = |f: &dyn Fn(&mut FitStatusInput)| {
            let mut i = FitStatusInput::default();
            f(&mut i);
            ids(list(&cfg, i))
        };
        assert_eq!(by(&|_| {}).len(), 3);
        assert_eq!(
            by(&|i| i.state = Some("succeeded".into())),
            ["fit-2-b", "fit-3-c"]
        );
        assert_eq!(
            by(&|i| i.label_prefix = Some("seed_".into())),
            ["fit-1-a", "fit-2-b"]
        );
        assert_eq!(by(&|i| i.project = Some("beta".into())), ["fit-3-c"]);
        assert_eq!(by(&|i| i.limit = Some(1)).len(), 1);
        assert!(
            quartus_fit::check_status(
                &LocalShell,
                cfg.path(),
                &FitStatusInput {
                    state: Some("bogus".into()),
                    ..Default::default()
                }
            )
            .is_err()
        );
    }
}

// ------------------------------------------------------------------- pull

struct PullMock {
    /// Remote job record: (file name, contents).
    record: Vec<(&'static str, String)>,
    /// Report files written by `pull_outputs`.
    reports: Vec<(&'static str, &'static str)>,
    meta: String,
}

impl SshTransport for PullMock {
    fn run_ssh(&self, _c: &SshConn, script: &str) -> Result<CmdOut, TauError> {
        let stdout = if script.starts_with("cat ") {
            self.meta.clone()
        } else {
            String::new()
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
        out: &Path,
        _: bool,
        _: &[String],
    ) -> Result<Vec<String>, TauError> {
        let mut v = Vec::new();
        for (name, body) in &self.reports {
            fs::create_dir_all(out).unwrap();
            let p = out.join(name);
            fs::write(&p, body).unwrap();
            v.push(p.to_string_lossy().into_owned());
        }
        Ok(v)
    }
    fn pull_job_record(&self, _: &SshConn, _: &str, local: &Path) -> Result<(), TauError> {
        fs::create_dir_all(local).unwrap();
        for (n, b) in &self.record {
            fs::write(local.join(n), b).unwrap();
        }
        Ok(())
    }
}

fn pull_cfg() -> Scratch {
    let cfg = Scratch::new("pullcfg");
    quartus_fit::write_vm_config(
        cfg.path(),
        &quartus_fit::QuartusVmConfig {
            host: Some("user@vm".into()),
            jobs_dir: Some("/var/jobs".into()),
            ..Default::default()
        },
    )
    .unwrap();
    cfg
}

fn meta_env(state: &str) -> String {
    format!(
        "JOB_ID=fit-1-x\nSTATE={state}\nLABEL=x\nAGENT=codex\nPROJECT_NAME=proj\nGIT_BRANCH=main\nREMOTE_DIR=/var/build\nPROJECT_SUBDIR=\nQUEUED_AT=2026-12-03T10:00:00Z\nSTARTED_AT=2026-12-03T10:10:00Z\nFINISHED_AT=2026-12-03T11:17:00Z\nFAIL_REASON=\nREQ_JSON={{\"seed\":7,\"optimization_mode\":\"Balanced\"}}\n"
    )
}

fn sha256(path: &Path) -> String {
    // In-process, so it never depends on shasum/sha256sum being installed or on their
    // path-escaping output (sha256sum prefixes a backslash for Windows paths).
    use sha2::{Digest, Sha256};
    Sha256::digest(fs::read(path).unwrap())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

#[test]
fn default_pull_patterns_include_summary_flow_smsg_done() {
    for p in [
        "*.summary",
        "*.flow.rpt",
        "*.smsg",
        "*.done",
        "*.map.rpt",
        "*.fit.rpt",
        "*.sta.rpt",
        "*.asm.rpt",
    ] {
        assert!(quartus_fit::DEFAULT_PULL_PATTERNS.contains(&p), "{p}");
    }
    for p in ["*.pin", "*.sof", "*.rbf"] {
        assert!(!quartus_fit::DEFAULT_PULL_PATTERNS.contains(&p), "{p}");
    }
}

#[test]
fn pull_succeeded_job_writes_record_and_matching_manifest() {
    let cfg = pull_cfg();
    let out = Scratch::new("pullout");
    let mock = PullMock {
        record: vec![
            ("fit.log", "Info: log\n".into()),
            ("meta.env", meta_env("succeeded")),
            ("run.sh", "#!/bin/sh\n".into()),
            ("exit_code", "0\n".into()),
        ],
        reports: vec![
            ("x.fit.summary", "Fitter Status : Successful\n"),
            ("x.flow.rpt", "flow\n"),
        ],
        meta: meta_env("succeeded"),
    };
    let res = quartus_fit::pull_fit(
        &mock,
        cfg.path(),
        &PullFitInput {
            job_id: Some("fit-1-x".into()),
            local_out_dir: out.path().to_string_lossy().into_owned(),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(res.reports, 2, "*.summary + *.flow.rpt");
    let rec = out.path().join("_apdt_job");
    for f in ["fit.log", "meta.env", "run.sh", "manifest.json"] {
        assert!(rec.join(f).is_file(), "{f}");
    }
    let m: Value =
        serde_json::from_str(&fs::read_to_string(rec.join("manifest.json")).unwrap()).unwrap();
    assert_eq!(m["job_id"], "fit-1-x");
    assert_eq!(m["state"], "succeeded");
    assert_eq!(m["exit_code"], 0);
    assert_eq!(m["duration_secs"], 4020);
    assert_eq!(m["host"], "user@vm");
    assert_eq!(m["requested"]["seed"], 7);
    assert!(m["apdt_version"].is_string() && m["apdt_commit"].is_string());
    let files = m["files"].as_object().unwrap();
    assert!(files.len() >= 6);
    for (rel, hash) in files {
        assert_eq!(
            hash.as_str().unwrap(),
            sha256(&out.path().join(rel)),
            "{rel}"
        );
    }
    assert!(!files.contains_key("_apdt_job/manifest.json"));
}

#[test]
fn pull_failed_job_with_only_a_log_succeeds_with_zero_reports() {
    let cfg = pull_cfg();
    let out = Scratch::new("pullfail");
    let mock = PullMock {
        record: vec![
            (
                "fit.log",
                "Error (12007): Top-level design entity \"probe\" is undefined\n".into(),
            ),
            ("meta.env", meta_env("failed")),
            ("exit_code", "3\n".into()),
        ],
        reports: vec![],
        meta: meta_env("failed"),
    };
    let input = PullFitInput {
        job_id: Some("fit-1-x".into()),
        local_out_dir: out.path().to_string_lossy().into_owned(),
        ..Default::default()
    };
    let res = quartus_fit::pull_fit(&mock, cfg.path(), &input).unwrap();
    assert_eq!(res.reports, 0);
    assert!(out.path().join("_apdt_job/fit.log").is_file());
    assert!(out.path().join("_apdt_job/manifest.json").is_file());
    // A second pull into the same directory still works (record dir is not counted as reports).
    quartus_fit::pull_fit(&mock, cfg.path(), &input).unwrap();
}

#[test]
fn pull_succeeded_job_with_no_reports_is_still_an_error() {
    let cfg = pull_cfg();
    let out = Scratch::new("pullnone");
    let mock = PullMock {
        record: vec![
            ("meta.env", meta_env("succeeded")),
            ("exit_code", "0\n".into()),
        ],
        reports: vec![],
        meta: meta_env("succeeded"),
    };
    let err = quartus_fit::pull_fit(
        &mock,
        cfg.path(),
        &PullFitInput {
            job_id: Some("fit-1-x".into()),
            local_out_dir: out.path().to_string_lossy().into_owned(),
            ..Default::default()
        },
    )
    .unwrap_err();
    assert_eq!(err.code(), ErrorCode::NotFound);
}

// ------------------------------------------------- run.sh text / ssh options

#[test]
fn rendered_script_has_exit_trap_and_fail_reason() {
    let s = render_run_script(
        "fit-1-x", "/j", "/r", None, "/l", "/h", "x", None, "", "", "true",
    );
    assert!(s.contains("trap on_exit EXIT"));
    assert!(s.contains("FAIL_REASON=wrapper_exit"));
    assert!(s.contains("trap '' HUP"));
}

#[test]
fn rendered_script_never_waits_on_or_reports_a_defunct_quartus_process() {
    let s = render_run_script(
        "fit-1-x", "/j", "/r", None, "/l", "/h", "x", None, "", "", "true",
    );
    let lines: Vec<&str> = s.lines().filter(|l| l.contains("[q]uartus_(")).collect();
    assert!(
        lines.len() >= 2,
        "expected the wait loop and the waiting-on helper: {lines:?}"
    );
    for l in lines {
        assert!(
            l.contains("grep -v '[<]defunct[^a-z]*$'"),
            "ps pipeline would count a zombie as a running Quartus process: {l}"
        );
    }
}

mod upload_retry {
    use apdt_core::quartus_fit::{UPLOAD_ATTEMPTS, retry_upload};
    use apdt_core::{ErrorCode, TauError};
    use std::time::Duration;

    fn blip() -> TauError {
        TauError {
            code: ErrorCode::Io,
            message: "rsync upload to u@vm failed: ssh: connect to host vm: Connection timed out"
                .into(),
        }
    }

    #[test]
    fn transient_error_is_retried_with_doubling_backoff_then_succeeds() {
        let mut calls = 0;
        let mut sleeps: Vec<Duration> = Vec::new();
        let r = retry_upload(
            || {
                calls += 1;
                if calls < 3 { Err(blip()) } else { Ok(calls) }
            },
            |d| sleeps.push(d),
        );
        assert_eq!(r.unwrap(), 3);
        assert_eq!(
            sleeps,
            vec![Duration::from_secs(5), Duration::from_secs(10)]
        );
    }

    #[test]
    fn gives_up_after_the_attempt_limit_and_says_so() {
        let mut calls = 0;
        let e = retry_upload::<()>(
            || {
                calls += 1;
                Err(blip())
            },
            |_| {},
        )
        .unwrap_err();
        assert_eq!(calls, UPLOAD_ATTEMPTS);
        assert!(
            e.message.contains("after 4 upload attempts"),
            "{}",
            e.message
        );
    }

    #[test]
    fn non_transient_error_fails_at_once_without_sleeping() {
        let mut calls = 0;
        let mut slept = false;
        let e = retry_upload::<()>(
            || {
                calls += 1;
                Err(TauError {
                    code: ErrorCode::Io,
                    message: "failed to prepare remote directory '/x': Permission denied".into(),
                })
            },
            |_| slept = true,
        )
        .unwrap_err();
        assert_eq!((calls, slept), (1, false));
        assert!(!e.message.contains("attempts"));
    }
}

fn fit_rpt_mock() -> PullMock {
    PullMock {
        record: vec![
            ("meta.env", meta_env("succeeded")),
            ("exit_code", "0\n".into()),
        ],
        reports: vec![("x.fit.rpt", "Fitter report\n")],
        meta: meta_env("succeeded"),
    }
}

#[test]
fn pull_baseline_accepts_a_job_id_and_reports_its_age() {
    let cfg = pull_cfg();
    let root = Scratch::new("pullbaseid");
    let out = root.path().join("cand");
    let res = quartus_fit::pull_fit(
        &fit_rpt_mock(),
        cfg.path(),
        &PullFitInput {
            job_id: Some("fit-1-x".into()),
            local_out_dir: out.to_string_lossy().into_owned(),
            baseline_dir: Some("fit-0-base".into()),
            ..Default::default()
        },
    )
    .unwrap();
    let b = res.baseline_dir.expect("baseline resolved");
    assert!(b.ends_with("cand.baseline-fit-0-base"), "{b}");
    assert!(Path::new(&b).join("x.fit.rpt").is_file());
    assert!(res.compare.is_some());
    assert!(res.baseline_age_secs.unwrap() < 600);
    assert!(res.baseline_warning.is_none());
}

#[test]
fn pull_baseline_directory_older_than_a_week_warns() {
    let cfg = pull_cfg();
    let root = Scratch::new("pullbasestale");
    let base = root.path().join("old");
    fs::create_dir_all(&base).unwrap();
    let f = base.join("x.fit.rpt");
    fs::write(&f, "Fitter report\n").unwrap();
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(9 * 86400);
    fs::File::options()
        .write(true)
        .open(&f)
        .unwrap()
        .set_modified(old)
        .unwrap();
    let res = quartus_fit::pull_fit(
        &fit_rpt_mock(),
        cfg.path(),
        &PullFitInput {
            job_id: Some("fit-1-x".into()),
            local_out_dir: root.path().join("cand").to_string_lossy().into_owned(),
            baseline_dir: Some(base.to_string_lossy().into_owned()),
            ..Default::default()
        },
    )
    .unwrap();
    assert!(res.baseline_age_secs.unwrap() >= 9 * 86400 - 5);
    let w = res.baseline_warning.expect("stale warning");
    assert!(w.contains("9 days"), "{w}");
}

// ---- pull --manifest (<rbf>.json sidecar for the Tau Alpha packager) ----

const RBF_BYTES: &str = "RBF-bytes-of-the-bitstream";
const RBF_R_BYTES: &str = "reversed-bits";

fn manifest_meta(req: &str) -> String {
    format!(
        "JOB_ID=fit-1-x\nSTATE=succeeded\nLABEL=poly-seq2-b1202-s2\nAGENT=codex\nPROJECT_NAME=proj\nGIT_BRANCH=main\nREMOTE_DIR=/var/build\nPROJECT_SUBDIR=\nQUEUED_AT=2026-12-03T10:00:00Z\nSTARTED_AT=2026-12-03T10:10:00Z\nFINISHED_AT=2026-12-03T11:17:00Z\nFAIL_REASON=\nREQ_JSON={req}\n"
    )
}

const MANIFEST_REQ: &str = "{\"seed\":2,\"qsf_append_given\":[\"tools/a_append.txt\",\"tools/b_append.txt\"],\"staged_commit\":\"0f842d5c\",\"staged_rtl_dirty\":true}";

// Effective QSF lines as grabbed on the VM: two --qsf-append files, "FOO=0" off, bare/quoted
// forms, one duplicate.
const MACRO_LINES: &str = "set_global_assignment -name VERILOG_MACRO \"TAU_SAVE\"\n\
set_global_assignment -name VERILOG_MACRO \"FOO=0\"\n\
set_global_assignment -name VERILOG_MACRO BAR\n\
set_global_assignment -name VERILOG_MACRO \"TAU_SAVE=1\"\n\
# set_global_assignment -name VERILOG_MACRO COMMENTED\n\
set_global_assignment -name VERILOG_MACRO USE_SDRAM -section_id Top\n";

fn manifest_mock(req: &str, with_rbf: bool) -> PullMock {
    let mut reports = vec![("x.fit.rpt", "Fitter report\n")];
    if with_rbf {
        reports.push(("ap_core.rbf", RBF_BYTES));
        reports.push(("ap_core.rbf_r", RBF_R_BYTES));
    }
    PullMock {
        record: vec![
            ("meta.env", manifest_meta(req)),
            ("exit_code", "0\n".into()),
            ("macros.txt", MACRO_LINES.into()),
        ],
        reports,
        meta: manifest_meta(req),
    }
}

fn manifest_input(out: &Path, rbf: bool, manifest: bool) -> PullFitInput {
    PullFitInput {
        job_id: Some("fit-1-x".into()),
        local_out_dir: out.to_string_lossy().into_owned(),
        include_rbf: rbf,
        manifest,
        ..Default::default()
    }
}

#[test]
fn manifest_lists_sorted_deduplicated_macros_without_the_off_ones() {
    assert_eq!(
        quartus_fit::parse_macro_names(MACRO_LINES),
        vec!["BAR", "TAU_SAVE", "USE_SDRAM"]
    );
}

#[test]
fn manifest_has_the_rbf_sha_the_exact_name_and_seven_ordered_keys() {
    let cfg = pull_cfg();
    let out = Scratch::new("mfok");
    let res = quartus_fit::pull_fit(
        &manifest_mock(MANIFEST_REQ, true),
        cfg.path(),
        &manifest_input(out.path(), true, true),
    )
    .unwrap();
    let path = res.rbf_manifest.clone().expect("manifest path");
    assert_eq!(Path::new(&path), out.path().join("ap_core.rbf.json"));
    let text = fs::read_to_string(&path).unwrap();
    assert!(text.ends_with("}\n"));
    // Exactly the seven keys, in order, with a 1-space indent.
    let keys: Vec<&str> = text
        .lines()
        .filter(|l| l.starts_with(" \""))
        .map(|l| l.trim_start().split('"').nth(1).unwrap())
        .collect();
    assert_eq!(
        keys,
        [
            "name",
            "seed",
            "macros",
            "rbf_sha256",
            "append",
            "commit",
            "rtl_dirty"
        ]
    );
    let v: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(v.as_object().unwrap().len(), 7);
    assert_eq!(v["name"], "poly-seq2-b1202-s2");
    assert_eq!(v["seed"], 2);
    assert_eq!(v["macros"], json!(["BAR", "TAU_SAVE", "USE_SDRAM"]));
    assert_eq!(v["append"], "tools/a_append.txt");
    // SHA of the .rbf bytes, not of the .rbf_r.
    assert_eq!(v["rbf_sha256"], sha256(&out.path().join("ap_core.rbf")));
    assert_ne!(v["rbf_sha256"], sha256(&out.path().join("ap_core.rbf_r")));
}

#[test]
fn manifest_commit_and_dirty_come_from_the_job_record() {
    let cfg = pull_cfg();
    let out = Scratch::new("mfrec");
    // The test process runs inside this repository, whose HEAD is not 0f842d5c.
    let res = quartus_fit::pull_fit(
        &manifest_mock(MANIFEST_REQ, true),
        cfg.path(),
        &manifest_input(out.path(), true, true),
    )
    .unwrap();
    let v: Value =
        serde_json::from_str(&fs::read_to_string(res.rbf_manifest.unwrap()).unwrap()).unwrap();
    assert_eq!(v["commit"], "0f842d5c");
    assert_eq!(v["rtl_dirty"], true);
}

#[test]
fn manifest_without_include_rbf_fails_and_a_missing_rbf_writes_nothing() {
    let cfg = pull_cfg();
    let out = Scratch::new("mferr");
    let err = quartus_fit::pull_fit(
        &manifest_mock(MANIFEST_REQ, true),
        cfg.path(),
        &manifest_input(out.path(), false, true),
    )
    .unwrap_err();
    assert!(err.to_string().contains("--include-rbf"), "{err}");
    assert!(!out.path().join("ap_core.rbf.json").exists());

    let out2 = Scratch::new("mfmiss");
    let err = quartus_fit::pull_fit(
        &manifest_mock(MANIFEST_REQ, false),
        cfg.path(),
        &manifest_input(out2.path(), true, true),
    )
    .unwrap_err();
    assert!(err.to_string().contains("no .rbf"), "{err}");
    let any_json = fs::read_dir(out2.path())
        .unwrap()
        .flatten()
        .any(|e| e.file_name().to_string_lossy().ends_with(".rbf.json"));
    assert!(!any_json);
}

#[test]
fn manifest_refuses_to_overwrite_a_different_one_without_force() {
    let cfg = pull_cfg();
    let out = Scratch::new("mfforce");
    fs::create_dir_all(out.path()).unwrap();
    let target = out.path().join("ap_core.rbf.json");
    fs::write(&target, "{\"rbf_sha256\": \"deadbeef\"}\n").unwrap();
    let mock = manifest_mock(MANIFEST_REQ, true);
    let err = quartus_fit::pull_fit(&mock, cfg.path(), &manifest_input(out.path(), true, true))
        .unwrap_err();
    assert!(err.to_string().contains("--force"), "{err}");
    assert!(fs::read_to_string(&target).unwrap().contains("deadbeef"));
    let mut forced = manifest_input(out.path(), true, true);
    forced.force_manifest = true;
    quartus_fit::pull_fit(&mock, cfg.path(), &forced).unwrap();
    assert!(!fs::read_to_string(&target).unwrap().contains("deadbeef"));
    // Same sha again: replaced silently.
    quartus_fit::pull_fit(&mock, cfg.path(), &manifest_input(out.path(), true, true)).unwrap();
}

#[test]
fn manifest_for_a_job_without_recorded_commit_is_an_error() {
    let cfg = pull_cfg();
    let out = Scratch::new("mfold");
    let err = quartus_fit::pull_fit(
        &manifest_mock("{\"seed\":2}", true),
        cfg.path(),
        &manifest_input(out.path(), true, true),
    )
    .unwrap_err();
    assert!(err.to_string().contains("staged commit"), "{err}");
}

#[test]
fn pull_json_includes_the_manifest_path() {
    let cfg = pull_cfg();
    let out = Scratch::new("mfjson");
    let res = quartus_fit::pull_fit(
        &manifest_mock(MANIFEST_REQ, true),
        cfg.path(),
        &manifest_input(out.path(), true, true),
    )
    .unwrap();
    let v = serde_json::to_value(&res).unwrap();
    assert!(
        v["rbf_manifest"]
            .as_str()
            .unwrap()
            .ends_with("ap_core.rbf.json")
    );
}

#[cfg(unix)]
#[test]
fn macro_capture_snippet_reads_the_effective_qsf_on_the_vm() {
    let dir = Scratch::new("mfsh");
    fs::create_dir_all(dir.path()).unwrap();
    fs::write(
        dir.path().join("ap_core.qsf"),
        "set_global_assignment -name VERILOG_MACRO \"A=1\"\nset_global_assignment -name SEED 3\n# apdt:qsf_append:begin\nset_global_assignment -name VERILOG_MACRO B\n# apdt:qsf_append:end\n",
    )
    .unwrap();
    let script = quartus_fit::macros_capture_snippet(Some("ap_core.qsf"));
    let st = std::process::Command::new("sh")
        .arg("-c")
        .arg(&script)
        .current_dir(dir.path())
        .env("JOB_DIR", dir.path())
        .status()
        .unwrap();
    assert!(st.success());
    let got = fs::read_to_string(dir.path().join("macros.txt")).unwrap();
    assert_eq!(quartus_fit::parse_macro_names(&got), vec!["A", "B"]);
}

#[test]
fn staged_commit_and_rtl_dirty_are_detected_from_the_staged_tree() {
    let repo = Scratch::new("mfgit");
    let root = repo.path();
    fs::create_dir_all(root.join("src/fpga")).unwrap();
    fs::write(root.join("src/fpga/a.v"), "module a; endmodule\n").unwrap();
    let git = |args: &[&str]| {
        let ok = std::process::Command::new("git")
            .arg("-C")
            .arg(root)
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
            .args(args)
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false);
        assert!(ok, "git {args:?}");
    };
    git(&["init", "-q"]);
    git(&["add", "-A"]);
    git(&["commit", "-q", "-m", "init"]);
    let src = root.to_string_lossy().into_owned();
    let (c, d) = quartus_fit::detect_git_commit_and_rtl_dirty(Some(&src));
    assert_eq!(c.as_deref().map(str::len), Some(8));
    assert_eq!(d, Some(false));
    // Changes outside src/fpga do not make the RTL dirty; changes under it do.
    fs::write(root.join("notes.txt"), "x").unwrap();
    assert_eq!(
        quartus_fit::detect_git_commit_and_rtl_dirty(Some(&src)).1,
        Some(false)
    );
    fs::write(root.join("src/fpga/a.v"), "module a; wire w; endmodule\n").unwrap();
    assert_eq!(
        quartus_fit::detect_git_commit_and_rtl_dirty(Some(&src)).1,
        Some(true)
    );
}

#[test]
fn include_sof_adds_the_sof_glob_to_the_pull() {
    struct Spy(std::cell::RefCell<Vec<Vec<String>>>);
    impl SshTransport for Spy {
        fn run_ssh(&self, _: &SshConn, _: &str) -> Result<CmdOut, TauError> {
            Ok(CmdOut::default())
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
            out: &Path,
            _: bool,
            extra: &[String],
        ) -> Result<Vec<String>, TauError> {
            self.0.borrow_mut().push(extra.to_vec());
            fs::create_dir_all(out).unwrap();
            let p = out.join("x.fit.rpt");
            fs::write(&p, "r").unwrap();
            Ok(vec![p.to_string_lossy().into_owned()])
        }
    }
    let cfg = pull_cfg();
    let out = Scratch::new("sofpull");
    let spy = Spy(Default::default());
    quartus_fit::pull_fit(
        &spy,
        cfg.path(),
        &PullFitInput {
            remote_dir: Some("/var/build".into()),
            local_out_dir: out.path().to_string_lossy().into_owned(),
            include_sof: true,
            extra_files: vec!["*.sof".into()],
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(spy.0.borrow()[0], vec!["*.sof".to_string()], "no duplicate");
}
