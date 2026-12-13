//! Concurrent fits: the capacity probe (how many fits the VM can hold and whether one more can
//! start) and the `run.sh` admission loop (FIFO slots, memory guard, cancel, crashed wrappers).
//!
//! The shell runs for real against a fake `/proc/meminfo` and core count (`APDT_CAP_MEMINFO`,
//! `APDT_CAP_NPROC`), so no VM is involved. The capacity logic reads every Quartus process on the
//! machine, so these tests never overlap.
#![cfg(unix)]

use apdt_core::quartus_capacity::{CapacityPolicy, capacity_probe, parse_capacity};
use apdt_core::quartus_fit::render_run_script_full;
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::Mutex,
    time::{Duration, Instant},
};

static SERIAL: Mutex<()> = Mutex::new(());

fn serial() -> std::sync::MutexGuard<'static, ()> {
    SERIAL.lock().unwrap_or_else(|e| e.into_inner())
}

struct Scratch(PathBuf);

impl Scratch {
    fn new(tag: &str) -> Self {
        let p =
            std::env::temp_dir().join(format!("apdt-cap-{tag}-{}-{}", std::process::id(), nanos()));
        fs::create_dir_all(&p).unwrap();
        Scratch(p)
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

fn nanos() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos()
}

/// Kills the child on drop so a failed assertion never leaves a process behind.
struct Guard(Child);

impl Drop for Guard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn shell() -> String {
    std::env::var("APDT_TEST_SHELL").unwrap_or_else(|_| "sh".into())
}

fn meminfo(dir: &Path, total_mb: u64, avail_mb: u64) -> PathBuf {
    let p = dir.join("meminfo");
    fs::write(
        &p,
        format!(
            "MemTotal:       {} kB\nMemFree:        1 kB\nMemAvailable:   {} kB\n",
            total_mb * 1024,
            avail_mb * 1024
        ),
    )
    .unwrap();
    p
}

/// A lock-file path plus its sibling `.slots`, `.queue` and `.policy` locations.
struct Vm {
    root: Scratch,
    lock: PathBuf,
}

impl Vm {
    fn new() -> Self {
        let root = Scratch::new("vm");
        let lock = root.path().join("fit.lock");
        Vm { root, lock }
    }
    fn side(&self, ext: &str) -> PathBuf {
        PathBuf::from(format!("{}.{ext}", self.lock.display()))
    }
    fn policy(&self, body: &str) {
        fs::write(self.side("policy"), body).unwrap();
    }
    fn slot(&self, job: &str, pid: u32, dir: &Path) {
        fs::create_dir_all(self.side("slots")).unwrap();
        fs::write(
            self.side("slots").join(job),
            format!(
                "PID={pid}\nJOB_ID={job}\nLABEL=x\nSTARTED_AT=2026-12-04T00:00:00Z\nDIR={}\n",
                dir.display()
            ),
        )
        .unwrap();
    }
    fn ticket(&self, name: &str, pid: u32) {
        fs::create_dir_all(self.side("queue")).unwrap();
        fs::write(
            self.side("queue").join(name),
            format!("PID={pid}\nJOB_ID={name}\nLABEL=x\nSTARTED_AT=\nDIR=\n"),
        )
        .unwrap();
    }
    fn slot_names(&self) -> Vec<String> {
        names(&self.side("slots"))
    }
    fn ticket_names(&self) -> Vec<String> {
        names(&self.side("queue"))
    }
}

fn names(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir(dir)
        .map(|d| {
            d.flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|n| !n.starts_with('.'))
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

fn sleeper() -> Guard {
    Guard(Command::new("sleep").arg("60").spawn().unwrap())
}

fn probe_kv(vm: &Vm, mem: Option<&Path>, nproc: u32) -> BTreeMap<String, String> {
    let script = capacity_probe(&format!("'{}'", vm.lock.display()));
    let mut cmd = Command::new(shell());
    cmd.arg("-c")
        .arg(script)
        .env("APDT_CAP_NPROC", nproc.to_string());
    match mem {
        Some(m) => cmd.env("APDT_CAP_MEMINFO", m),
        None => cmd.env("APDT_CAP_MEMINFO", vm.root.path().join("no-such-meminfo")),
    };
    let out = cmd.output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

fn capacity(
    vm: &Vm,
    mem: Option<&Path>,
    nproc: u32,
) -> apdt_core::quartus_capacity::CapacityStatus {
    parse_capacity(&probe_kv(vm, mem, nproc)).expect("probe reports capacity")
}

// ----------------------------------------------------------------- sizing from the VM

#[test]
fn the_limit_is_sized_from_memory_and_cores() {
    let _s = serial();
    let vm = Vm::new();
    let mem = meminfo(vm.root.path(), 32768, 30000);
    let c = capacity(&vm, Some(&mem), 16);
    // 32 GB, 10% reserved (3276 MB), 6144 MB per fit -> 4 by memory; 16 cores / 2 -> 8 by cores.
    assert_eq!(c.max_concurrent, 4);
    assert_eq!(c.auto_max_concurrent, 4);
    assert!(!c.max_is_configured);
    assert_eq!(
        (c.cpu_cores, c.mem_total_mb, c.mem_available_mb),
        (16, Some(32768), Some(30000))
    );
    assert!(c.can_start && c.reason.is_none());
}

#[test]
fn few_cores_cap_the_limit_below_what_memory_allows() {
    let _s = serial();
    let vm = Vm::new();
    let mem = meminfo(vm.root.path(), 65536, 60000);
    assert_eq!(capacity(&vm, Some(&mem), 4).max_concurrent, 2);
    assert_eq!(
        capacity(&vm, Some(&mem), 1).max_concurrent,
        1,
        "never below one"
    );
}

#[test]
fn a_small_vm_still_gets_one_slot_and_the_hard_maximum_holds() {
    let _s = serial();
    let vm = Vm::new();
    let small = meminfo(vm.root.path(), 4096, 3500);
    assert_eq!(capacity(&vm, Some(&small), 16).max_concurrent, 1);
    let huge = meminfo(vm.root.path(), 4_194_304, 4_000_000);
    assert_eq!(capacity(&vm, Some(&huge), 512).max_concurrent, 16);
}

#[test]
fn without_a_memory_reading_the_vm_is_treated_as_one_slot() {
    let _s = serial();
    let vm = Vm::new();
    let c = capacity(&vm, None, 32);
    assert_eq!(
        c.max_concurrent, 1,
        "unknown memory falls back to serial, as before"
    );
    assert_eq!(c.mem_total_mb, None);
}

#[test]
fn a_configured_cap_overrides_the_automatic_size_and_is_flagged() {
    let _s = serial();
    let vm = Vm::new();
    let mem = meminfo(vm.root.path(), 32768, 30000);
    vm.policy("CAP_MAX_OVERRIDE=3\nCAP_MEM_PER_FIT_MB=4096\nCAP_CORES_PER_FIT=1\n");
    let c = capacity(&vm, Some(&mem), 16);
    assert_eq!(c.max_concurrent, 3);
    assert!(c.max_is_configured);
    assert_eq!(c.mem_per_fit_mb, 4096);
    // Auto size with the new estimate: (32768 - 3276) / 4096 = 7 by memory, 16 by cores.
    assert_eq!(c.auto_max_concurrent, 7);
}

#[test]
fn a_garbled_policy_file_falls_back_to_the_defaults() {
    let _s = serial();
    let vm = Vm::new();
    let mem = meminfo(vm.root.path(), 32768, 30000);
    vm.policy("CAP_MAX_OVERRIDE=lots\nCAP_MEM_PER_FIT_MB=-5\nCAP_CORES_PER_FIT=0\nnonsense\n");
    let c = capacity(&vm, Some(&mem), 16);
    assert_eq!((c.max_concurrent, c.mem_per_fit_mb), (4, 6144));
    assert!(!c.max_is_configured);
}

// ----------------------------------------------------------------- guards

#[test]
fn all_slots_taken_blocks_the_next_fit_and_names_the_reason() {
    let _s = serial();
    let vm = Vm::new();
    let mem = meminfo(vm.root.path(), 65536, 60000);
    vm.policy("CAP_MAX_OVERRIDE=2\n");
    let (a, b) = (sleeper(), sleeper());
    vm.slot("fit-1-a", a.0.id(), &vm.root.path().join("a"));
    vm.slot("fit-1-b", b.0.id(), &vm.root.path().join("b"));
    vm.ticket("000000000001-fit-1-c", a.0.id());
    let c = capacity(&vm, Some(&mem), 16);
    assert_eq!((c.running, c.running_own, c.running_external), (2, 2, 0));
    assert!(!c.can_start);
    assert_eq!(c.reason.as_deref(), Some("all 2 fit slots in use"));
    assert_eq!(c.queued, 1);
    let kv = probe_kv(&vm, Some(&mem), 16);
    assert_eq!(kv.get("LOCK_BUSY").map(String::as_str), Some("1"));
    assert!(
        kv.get("HOLDER").is_some_and(|h| h.starts_with("fit-1-a ")),
        "oldest running job: {kv:?}"
    );
}

#[test]
fn a_free_slot_lets_the_next_fit_start() {
    let _s = serial();
    let vm = Vm::new();
    let mem = meminfo(vm.root.path(), 65536, 60000);
    vm.policy("CAP_MAX_OVERRIDE=3\n");
    let a = sleeper();
    vm.slot("fit-1-a", a.0.id(), &vm.root.path().join("a"));
    let c = capacity(&vm, Some(&mem), 16);
    assert_eq!((c.running, c.can_start), (1, true));
}

#[test]
fn slots_and_tickets_of_dead_wrappers_are_ignored() {
    let _s = serial();
    let vm = Vm::new();
    let mem = meminfo(vm.root.path(), 65536, 60000);
    vm.policy("CAP_MAX_OVERRIDE=1\n");
    // 999999 is far above any pid this test machine hands out, so `kill -0` finds nothing.
    vm.slot("fit-1-dead", 999_999, &vm.root.path().join("a"));
    vm.ticket("000000000001-fit-1-gone", 999_999);
    let c = capacity(&vm, Some(&mem), 16);
    assert_eq!((c.running, c.queued, c.can_start), (0, 0, true));
}

#[test]
fn the_memory_guard_holds_a_fit_back_until_running_fits_have_their_share() {
    let _s = serial();
    let vm = Vm::new();
    vm.policy("CAP_MAX_OVERRIDE=4\n");
    let a = sleeper();
    vm.slot("fit-1-a", a.0.id(), &vm.root.path().join("a"));
    // One fit just started (no memory used yet, 6144 MB still to come): of 12000 MB free only
    // 5856 MB remain, short of one more fit (6144) plus the 3276 MB reserve.
    let tight = meminfo(vm.root.path(), 32768, 12000);
    let c = capacity(&vm, Some(&tight), 16);
    assert_eq!(c.mem_committed_mb, 6144);
    assert!(!c.can_start);
    assert!(
        c.reason
            .as_deref()
            .is_some_and(|r| r.starts_with("not enough free memory")),
        "{:?}",
        c.reason
    );
    let roomy = meminfo(vm.root.path(), 32768, 30000);
    assert!(capacity(&vm, Some(&roomy), 16).can_start);
}

#[test]
fn a_lone_fit_is_never_held_back_by_the_memory_estimate() {
    let _s = serial();
    let vm = Vm::new();
    let starved = meminfo(vm.root.path(), 8192, 100);
    let c = capacity(&vm, Some(&starved), 8);
    assert_eq!(c.running, 0);
    assert!(
        c.can_start,
        "with nothing running the estimate must not deadlock the queue"
    );
}

// ----------------------------------------------------------------- external fits

/// A process whose name matches `quartus_fit`, started in `cwd`, standing in for another user's fit.
fn external_fit(bin: &Path, cwd: &Path) -> Guard {
    let perl = ["/usr/bin/perl", "/bin/perl"]
        .into_iter()
        .find(|p| Path::new(p).exists())
        .expect("perl stands in for a running quartus_fit");
    fs::create_dir_all(bin).unwrap();
    let exe = bin.join("quartus_fit");
    let _ = std::os::unix::fs::symlink(perl, &exe);
    Guard(
        Command::new(exe)
            .args(["-e", "sleep 60"])
            .current_dir(cwd)
            .spawn()
            .unwrap(),
    )
}

#[test]
fn external_quartus_processes_count_against_the_limit() {
    let _s = serial();
    let vm = Vm::new();
    let mem = meminfo(vm.root.path(), 65536, 60000);
    vm.policy("CAP_MAX_OVERRIDE=2\n");
    let cwd = vm.root.path().join("other");
    fs::create_dir_all(&cwd).unwrap();
    let _e1 = external_fit(&vm.root.path().join("bin"), &cwd);
    let c = capacity(&vm, Some(&mem), 16);
    assert_eq!(
        (c.running_external, c.running_own, c.can_start),
        (1, 0, true)
    );
    // A second external fit in another directory fills the second slot.
    let cwd2 = vm.root.path().join("other2");
    fs::create_dir_all(&cwd2).unwrap();
    let _e2 = external_fit(&vm.root.path().join("bin"), &cwd2);
    let c = capacity(&vm, Some(&mem), 16);
    assert_eq!((c.running_external, c.can_start), (2, false));
    assert_eq!(c.reason.as_deref(), Some("all 2 fit slots in use"));
}

#[test]
fn processes_in_a_slots_build_directory_belong_to_that_job_not_to_an_external_fit() {
    let _s = serial();
    let vm = Vm::new();
    let mem = meminfo(vm.root.path(), 65536, 60000);
    vm.policy("CAP_MAX_OVERRIDE=2\n");
    let build = vm.root.path().join("build");
    fs::create_dir_all(&build).unwrap();
    // The slot records the physical path (what `/proc/<pid>/cwd` reports), as `run.sh` does.
    let build = fs::canonicalize(&build).unwrap();
    let job = sleeper();
    vm.slot("fit-1-a", job.0.id(), &build);
    let _q = external_fit(&vm.root.path().join("bin"), &build);
    let c = capacity(&vm, Some(&mem), 16);
    assert_eq!(
        (c.running_own, c.running_external, c.running),
        (1, 0, 1),
        "{c:?}"
    );
}

// ----------------------------------------------------------------- run.sh admission

struct JobEnv<'a> {
    vm: &'a Vm,
    meminfo: PathBuf,
    nproc: u32,
    policy: CapacityPolicy,
}

impl JobEnv<'_> {
    fn dir(&self, id: &str) -> PathBuf {
        self.vm.root.path().join("jobs").join(id)
    }

    /// Starts `run.sh` for `id`; `compile` is the flow command (not a Quartus process name).
    fn spawn(&self, id: &str, compile: &str) -> Guard {
        let job_dir = self.dir(id);
        fs::create_dir_all(&job_dir).unwrap();
        let work = self.vm.root.path().join("work").join(id);
        let script = render_run_script_full(
            id,
            &job_dir.to_string_lossy(),
            &work.to_string_lossy(),
            None,
            &self.vm.lock.to_string_lossy(),
            &format!("{}.holder", self.vm.lock.display()),
            id,
            None,
            None,
            None,
            None,
            None,
            "",
            "",
            compile,
            &self.policy,
        );
        let path = self.vm.root.path().join(format!("{id}.sh"));
        fs::write(&path, script).unwrap();
        let trace = std::env::var("APDT_TEST_TRACE").ok();
        let mut cmd = Command::new(shell());
        if trace.is_some() {
            cmd.arg("-x");
        }
        cmd.arg(&path)
            .env("APDT_CAP_MEMINFO", &self.meminfo)
            .env("APDT_CAP_NPROC", self.nproc.to_string())
            .stdin(Stdio::null())
            .stdout(Stdio::null());
        match trace {
            Some(dir) => {
                cmd.stderr(fs::File::create(Path::new(&dir).join(format!("{id}.trace"))).unwrap())
            }
            None => cmd.stderr(Stdio::null()),
        };
        Guard(cmd.spawn().unwrap())
    }

    fn state(&self, id: &str) -> String {
        fs::read_to_string(self.dir(id).join("meta.env"))
            .unwrap_or_default()
            .lines()
            .find_map(|l| l.strip_prefix("STATE=").map(str::to_string))
            .unwrap_or_default()
    }
}

fn wait_for(what: &str, secs: u64, mut ok: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(secs);
    while Instant::now() < end {
        if ok() {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    panic!("timed out waiting for {what}");
}

#[test]
fn two_slots_run_two_fits_at_once_and_the_third_starts_when_one_finishes() {
    let _s = serial();
    let vm = Vm::new();
    let env = JobEnv {
        meminfo: meminfo(vm.root.path(), 65536, 60000),
        vm: &vm,
        nproc: 16,
        policy: CapacityPolicy {
            max_concurrent: Some(2),
            ..Default::default()
        },
    };
    let mut a = env.spawn("fit-1-a", "sleep 9");
    let mut b = env.spawn("fit-1-b", "sleep 9");
    wait_for("both fits to hold a slot", 15, || {
        vm.slot_names().len() == 2
    });
    assert_eq!(vm.slot_names(), ["fit-1-a", "fit-1-b"]);
    wait_for("both fits to report running", 5, || {
        env.state("fit-1-a") == "running" && env.state("fit-1-b") == "running"
    });

    let mut c = env.spawn("fit-1-c", "sleep 1");
    wait_for("the third fit to queue", 15, || {
        env.state("fit-1-c") == "queued"
    });
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(env.state("fit-1-c"), "queued", "no slot is free yet");
    assert_eq!(vm.ticket_names().len(), 1, "one ticket while it waits");
    let cap = capacity(&vm, Some(&env.meminfo), 16);
    assert_eq!((cap.running, cap.queued, cap.can_start), (2, 1, false));

    wait_for("the third fit to get a slot", 25, || {
        vm.slot_names().contains(&"fit-1-c".to_string()) || env.state("fit-1-c") == "succeeded"
    });
    assert!(a.0.wait().unwrap().success() && b.0.wait().unwrap().success());
    assert!(c.0.wait().unwrap().success());
    for id in ["fit-1-a", "fit-1-b", "fit-1-c"] {
        assert_eq!(env.state(id), "succeeded", "{id}");
    }
    assert!(
        vm.slot_names().is_empty(),
        "slots are released: {:?}",
        vm.slot_names()
    );
    assert!(
        vm.ticket_names().is_empty(),
        "tickets are released: {:?}",
        vm.ticket_names()
    );
}

#[test]
fn a_force_start_marker_runs_a_queued_fit_past_the_full_slots() {
    let _s = serial();
    let vm = Vm::new();
    let env = JobEnv {
        meminfo: meminfo(vm.root.path(), 65536, 60000),
        vm: &vm,
        nproc: 16,
        policy: CapacityPolicy {
            max_concurrent: Some(1),
            ..Default::default()
        },
    };
    let mut a = env.spawn("fit-2-a", "sleep 12");
    wait_for("the first fit to run", 15, || {
        env.state("fit-2-a") == "running"
    });
    let mut b = env.spawn("fit-2-b", "sleep 1");
    wait_for("the second fit to queue", 15, || {
        env.state("fit-2-b") == "queued"
    });
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(env.state("fit-2-b"), "queued", "the only slot is taken");

    fs::write(env.dir("fit-2-b").join("force_start"), "").unwrap();
    wait_for("the forced fit to start alongside the first", 10, || {
        env.state("fit-2-b") != "queued"
    });
    assert_eq!(
        env.state("fit-2-a"),
        "running",
        "the first fit is not disturbed"
    );
    assert!(b.0.wait().unwrap().success());
    assert_eq!(env.state("fit-2-b"), "succeeded");
    assert!(a.0.wait().unwrap().success());
}

#[test]
fn a_held_queued_fit_steps_out_of_the_line_and_returns_on_resume() {
    let _s = serial();
    let vm = Vm::new();
    let env = JobEnv {
        meminfo: meminfo(vm.root.path(), 65536, 60000),
        vm: &vm,
        nproc: 16,
        policy: CapacityPolicy {
            max_concurrent: Some(1),
            ..Default::default()
        },
    };
    let mut a = env.spawn("fit-3-a", "sleep 6");
    wait_for("the first fit to run", 15, || {
        env.state("fit-3-a") == "running"
    });
    let mut b = env.spawn("fit-3-b", "true");
    wait_for("the second fit to queue", 15, || {
        env.state("fit-3-b") == "queued"
    });
    fs::write(env.dir("fit-3-b").join("hold"), "").unwrap();
    wait_for("the held fit's ticket to be parked", 10, || {
        env.dir("fit-3-b").join("held_ticket").exists()
    });
    let mut c = env.spawn("fit-3-c", "true");
    assert!(a.0.wait().unwrap().success());
    assert!(
        c.0.wait().unwrap().success(),
        "the fit behind the held one starts first"
    );
    assert_eq!(env.state("fit-3-c"), "succeeded");
    assert_eq!(env.state("fit-3-b"), "queued", "the held fit keeps waiting");

    fs::remove_file(env.dir("fit-3-b").join("hold")).unwrap();
    assert!(b.0.wait().unwrap().success());
    assert_eq!(env.state("fit-3-b"), "succeeded");
    assert!(!env.dir("fit-3-b").join("held_ticket").exists());
}

#[test]
fn a_rank_file_moves_a_later_queued_fit_ahead_of_an_earlier_one() {
    let _s = serial();
    let vm = Vm::new();
    let env = JobEnv {
        meminfo: meminfo(vm.root.path(), 65536, 60000),
        vm: &vm,
        nproc: 16,
        policy: CapacityPolicy {
            max_concurrent: Some(1),
            ..Default::default()
        },
    };
    let mut a = env.spawn("fit-4-a", "sleep 6");
    wait_for("the first fit to run", 15, || {
        env.state("fit-4-a") == "running"
    });
    let mut b = env.spawn("fit-4-b", "true");
    wait_for("b to queue", 15, || env.state("fit-4-b") == "queued");
    let mut c = env.spawn("fit-4-c", "true");
    wait_for("c to queue", 15, || env.state("fit-4-c") == "queued");
    // c was submitted last, but is ranked first.
    fs::write(env.dir("fit-4-c").join("rank"), "000001").unwrap();
    fs::write(env.dir("fit-4-b").join("rank"), "000002").unwrap();
    assert!(a.0.wait().unwrap().success());
    assert!(c.0.wait().unwrap().success(), "c runs first");
    let c_done = env.state("fit-4-c");
    assert_eq!(c_done, "succeeded");
    assert!(b.0.wait().unwrap().success());
    assert_eq!(env.state("fit-4-b"), "succeeded");
}

#[test]
fn the_submit_policy_is_written_next_to_the_lock_file() {
    let _s = serial();
    let vm = Vm::new();
    let env = JobEnv {
        meminfo: meminfo(vm.root.path(), 65536, 60000),
        vm: &vm,
        nproc: 16,
        policy: CapacityPolicy {
            max_concurrent: Some(3),
            mem_per_fit_mb: Some(4096),
            mem_reserve_mb: None,
            cores_per_fit: Some(4),
        },
    };
    let mut a = env.spawn("fit-1-a", "true");
    assert!(a.0.wait().unwrap().success());
    let policy = fs::read_to_string(vm.side("policy")).unwrap();
    assert_eq!(
        policy,
        "CAP_MAX_OVERRIDE=3\nCAP_MEM_PER_FIT_MB=4096\nCAP_MEM_RESERVE_MB=\nCAP_CORES_PER_FIT=4\n"
    );
}

#[test]
fn with_one_slot_fits_start_strictly_in_arrival_order() {
    let _s = serial();
    let vm = Vm::new();
    let env = JobEnv {
        meminfo: meminfo(vm.root.path(), 65536, 60000),
        vm: &vm,
        nproc: 16,
        policy: CapacityPolicy {
            max_concurrent: Some(1),
            ..Default::default()
        },
    };
    let mut kids = vec![env.spawn("fit-1-a", "sleep 2")];
    wait_for("first fit to start", 10, || vm.slot_names() == ["fit-1-a"]);
    kids.push(env.spawn("fit-1-b", "sleep 2"));
    wait_for("second fit to queue", 10, || {
        env.state("fit-1-b") == "queued"
    });
    kids.push(env.spawn("fit-1-c", "sleep 2"));
    wait_for("third fit to queue", 10, || {
        env.state("fit-1-c") == "queued"
    });

    let mut seen: Vec<String> = Vec::new();
    wait_for("all three to finish", 45, || {
        for n in vm.slot_names() {
            if !seen.contains(&n) {
                seen.push(n);
            }
        }
        ["fit-1-a", "fit-1-b", "fit-1-c"]
            .iter()
            .all(|id| env.state(id) == "succeeded")
    });
    assert_eq!(seen, ["fit-1-a", "fit-1-b", "fit-1-c"]);
    for k in &mut kids {
        assert!(k.0.wait().unwrap().success());
    }
}

#[test]
fn a_canceled_queued_job_leaves_the_queue_without_touching_the_running_fit() {
    let _s = serial();
    let vm = Vm::new();
    let env = JobEnv {
        meminfo: meminfo(vm.root.path(), 65536, 60000),
        vm: &vm,
        nproc: 16,
        policy: CapacityPolicy {
            max_concurrent: Some(1),
            ..Default::default()
        },
    };
    let mut a = env.spawn("fit-1-a", "sleep 10");
    wait_for("first fit to start", 10, || vm.slot_names() == ["fit-1-a"]);
    let mut b = env.spawn("fit-1-b", "sleep 1");
    wait_for("second fit to queue", 10, || {
        env.state("fit-1-b") == "queued"
    });
    fs::write(env.dir("fit-1-b").join("canceled"), "").unwrap();
    assert!(b.0.wait().unwrap().success());
    assert_eq!(env.state("fit-1-b"), "canceled");
    assert!(vm.ticket_names().is_empty(), "{:?}", vm.ticket_names());
    assert_eq!(
        vm.slot_names(),
        ["fit-1-a"],
        "the running fit keeps its slot"
    );
    assert_eq!(env.state("fit-1-a"), "running");
    let _ = a.0.kill();
    let _ = a.0.wait();
}

#[test]
fn a_crashed_wrapper_frees_its_slot_for_the_next_fit() {
    let _s = serial();
    let vm = Vm::new();
    let env = JobEnv {
        meminfo: meminfo(vm.root.path(), 65536, 60000),
        vm: &vm,
        nproc: 16,
        policy: CapacityPolicy {
            max_concurrent: Some(1),
            ..Default::default()
        },
    };
    let mut a = env.spawn("fit-1-a", "sleep 30");
    wait_for("first fit to start", 10, || vm.slot_names() == ["fit-1-a"]);
    // SIGKILL runs no exit trap, so the slot file is left behind with a dead pid.
    a.0.kill().unwrap();
    a.0.wait().unwrap();
    assert_eq!(vm.slot_names(), ["fit-1-a"]);
    let cap = capacity(&vm, Some(&env.meminfo), 16);
    assert_eq!(
        (cap.running, cap.can_start),
        (0, true),
        "a dead slot does not count"
    );

    let mut b = env.spawn("fit-1-b", "true");
    wait_for("second fit to finish", 20, || {
        env.state("fit-1-b") == "succeeded"
    });
    assert!(b.0.wait().unwrap().success());
    assert!(
        !vm.slot_names().contains(&"fit-1-a".to_string()),
        "the stale slot is pruned"
    );
}
