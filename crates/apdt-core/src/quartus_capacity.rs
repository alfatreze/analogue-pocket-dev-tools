//! Capacity-aware admission for concurrent Quartus fits on the VM.
//!
//! Before this module a single exclusive `flock` serialised every fit. Now each job asks for a
//! *slot*: it may start when (a) it is first in the FIFO queue, (b) fewer fits are running than
//! the VM can hold, and (c) the free memory, after reserving what the running fits are still
//! expected to grow into, covers one more fit plus a safety reserve. Fits started by other people
//! on the VM ("external" fits) count against both limits.
//!
//! The decision lives in one POSIX `sh` snippet ([`capacity_sh`]) that both `run.sh` (to admit a
//! job) and the status probes (to report capacity) include, so they can never disagree. The
//! shared part only reads `/proc`, `ps` and the slot files; only `run.sh` adds the helpers that
//! write (`cap_prune`, `cap_put`, `admit_wait`), and the status probes never include those.
//!
//! VM-side files, all next to the configured lock file:
//! - `<lock>.slots/<job_id>`: one file per running job (`PID`, `JOB_ID`, `LABEL`, `STARTED_AT`, `DIR`)
//! - `<lock>.queue/<epoch>-<job_id>`: one ticket per waiting job (first ticket is next in line)
//! - `<job dir>/rank`: written by `reorder` (zero-padded position); queued jobs are admitted by rank, then arrival.
//! - `<job dir>/hold`: written by `pause` on a queued job; its ticket is parked in `held_ticket` until `resume`.
//! - `<job dir>/force_start`: written by `start-now`; the job then skips the queue order and limits
//! - `<lock>.policy`: the limits in effect (`CAP_*=` lines), rewritten by every submit
//!
//! A slot or ticket whose `PID` is gone (wrapper killed, VM rebooted) is ignored and removed by
//! the next admission pass.

use crate::quartus_fit::QUARTUS_PROC_REGEX;
use std::collections::BTreeMap;

/// Estimated peak resident memory of one Cyclone V fit, in MB.
pub const DEFAULT_MEM_PER_FIT_MB: u32 = 6144;
/// Cores one fit is assumed to use when sizing the automatic limit.
pub const DEFAULT_CORES_PER_FIT: u32 = 2;
/// Upper bound on concurrent fits, however large the VM is.
pub const HARD_MAX_CONCURRENT: u32 = 16;

/// Limits configured by the user. `None` means automatic (derived from the VM's resources).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CapacityPolicy {
    /// Fixed cap on concurrent fits; `None` sizes it from cores and memory.
    pub max_concurrent: Option<u32>,
    pub mem_per_fit_mb: Option<u32>,
    /// Memory kept free for the system; `None` is the larger of 1 GB and 10% of RAM.
    pub mem_reserve_mb: Option<u32>,
    pub cores_per_fit: Option<u32>,
}

impl CapacityPolicy {
    /// Shell assignments embedded in `run.sh`, which writes them to the policy file.
    pub fn shell_assignments(&self) -> String {
        let n = |v: Option<u32>| v.map(|x| x.to_string()).unwrap_or_default();
        format!(
            "POLICY_MAX={}\nPOLICY_MEM={}\nPOLICY_RESERVE={}\nPOLICY_CORES={}\n",
            n(self.max_concurrent),
            n(self.mem_per_fit_mb),
            n(self.mem_reserve_mb),
            n(self.cores_per_fit),
        )
    }
}

/// What the VM could take on right now, as reported by the capacity probe.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
pub struct CapacityStatus {
    /// Fits that may run at once (the configured cap, else sized from the VM).
    pub max_concurrent: u32,
    /// The automatic size, shown even when a fixed cap overrides it.
    pub auto_max_concurrent: u32,
    /// True when `max_concurrent` comes from the user's setting.
    pub max_is_configured: bool,
    /// Fits running now: ours plus other users'.
    pub running: u32,
    pub running_own: u32,
    pub running_external: u32,
    /// Jobs waiting for a slot.
    pub queued: u32,
    pub cpu_cores: u32,
    pub mem_total_mb: Option<u64>,
    pub mem_available_mb: Option<u64>,
    pub mem_per_fit_mb: u64,
    pub mem_reserve_mb: u64,
    /// Memory the running fits are still expected to grow into.
    pub mem_committed_mb: u64,
    /// Whether one more fit would start immediately.
    pub can_start: bool,
    /// Why not, when `can_start` is false.
    pub reason: Option<String>,
}

fn num<T: std::str::FromStr>(kv: &BTreeMap<String, String>, key: &str) -> Option<T> {
    kv.get(key).and_then(|v| v.trim().parse::<T>().ok())
}

/// Parses the `CAP_*` keys of a probe's `LOCK` section. `None` when the VM did not report them
/// (an older probe, or a failed run).
pub fn parse_capacity(kv: &BTreeMap<String, String>) -> Option<CapacityStatus> {
    let max = num::<u32>(kv, "CAP_MAX")?;
    Some(CapacityStatus {
        max_concurrent: max,
        auto_max_concurrent: num(kv, "CAP_AUTO_MAX").unwrap_or(max),
        max_is_configured: num::<u32>(kv, "CAP_OVERRIDE").is_some_and(|v| v > 0),
        running: num(kv, "CAP_RUNNING").unwrap_or(0),
        running_own: num(kv, "CAP_OWN").unwrap_or(0),
        running_external: num(kv, "CAP_EXT").unwrap_or(0),
        queued: num(kv, "CAP_QUEUED").unwrap_or(0),
        cpu_cores: num(kv, "CAP_CORES").unwrap_or(0),
        mem_total_mb: num(kv, "CAP_MEM_TOTAL_MB"),
        mem_available_mb: num(kv, "CAP_MEM_AVAIL_MB"),
        mem_per_fit_mb: num(kv, "CAP_MEM_PER_FIT_MB").unwrap_or(u64::from(DEFAULT_MEM_PER_FIT_MB)),
        mem_reserve_mb: num(kv, "CAP_MEM_RESERVE_MB").unwrap_or(0),
        mem_committed_mb: num(kv, "CAP_COMMITTED_MB").unwrap_or(0),
        can_start: kv.get("CAP_CAN_START").is_some_and(|v| v.trim() == "1"),
        reason: kv
            .get("CAP_REASON")
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty()),
    })
}

/// POSIX `sh` helpers; expects `LOCK_FILE` to be set. Defines `cap_measure`, `cap_report` and the
/// slot/ticket helpers `run.sh` uses. Written for `dash`: no arrays, no `[[ ]]`, no `local`.
const CAPACITY_SH: &str = r#"CAP_SLOTS="$LOCK_FILE.slots"
CAP_QUEUE="$LOCK_FILE.queue"
CAP_POLICY="$LOCK_FILE.policy"
cap_int() { case "$1" in ''|*[!0-9]*) return 1 ;; esac; [ "${#1}" -le 7 ]; }
cap_load_policy() {
  CAP_MAX_OVERRIDE=''; CAP_MEM_PER_FIT_MB=__DEF_MEM__; CAP_MEM_RESERVE_MB=''; CAP_CORES_PER_FIT=__DEF_CORES__
  [ -r "$CAP_POLICY" ] || return 0
  while IFS='=' read -r PK PV; do
    cap_int "$PV" || continue
    case "$PK" in
      CAP_MAX_OVERRIDE) [ "$PV" -ge 1 ] && CAP_MAX_OVERRIDE=$PV ;;
      CAP_MEM_PER_FIT_MB) [ "$PV" -ge 256 ] && CAP_MEM_PER_FIT_MB=$PV ;;
      CAP_MEM_RESERVE_MB) CAP_MEM_RESERVE_MB=$PV ;;
      CAP_CORES_PER_FIT) [ "$PV" -ge 1 ] && CAP_CORES_PER_FIT=$PV ;;
    esac
  done < "$CAP_POLICY"
  return 0
}
cap_cwd() {
  if [ -d /proc/self ]; then readlink "/proc/$1/cwd" 2>/dev/null; else lsof -a -d cwd -p "$1" -Fn 2>/dev/null | sed -n 's/^n//p' | head -n 1; fi
}
cap_field() { sed -n "s/^$2=//p" "$1" 2>/dev/null | head -n 1; }
cap_alive() {
  CP=$(cap_field "$1" PID)
  cap_int "$CP" || return 1
  kill -0 "$CP" 2>/dev/null
}
cap_live_files() {
  for CF in "$1"/*; do
    [ -f "$CF" ] || continue
    cap_alive "$CF" && printf '%s\n' "$CF"
  done
  return 0
}
cap_holder_line() {
  cap_live_files "$CAP_SLOTS" | while IFS= read -r CF; do
    printf '%s|%s|%s|%s\n' "$(cap_field "$CF" STARTED_AT)" "$(cap_field "$CF" JOB_ID)" "$(cap_field "$CF" LABEL)" "$(cap_field "$CF" PID)"
  done | LC_ALL=C sort | head -n 1 | awk -F'|' '!(NF<4){printf "%s %s %s %s", $2, ($3==""?"-":$3), $1, $4}'
}
cap_measure() {
  cap_load_policy
  CAP_CORES=${APDT_CAP_NPROC:-}
  cap_int "$CAP_CORES" || CAP_CORES=$(nproc 2>/dev/null)
  cap_int "$CAP_CORES" || CAP_CORES=1
  [ "$CAP_CORES" -ge 1 ] || CAP_CORES=1
  CAP_MI=${APDT_CAP_MEMINFO:-/proc/meminfo}
  CAP_MEM_TOTAL_MB=''; CAP_MEM_AVAIL_MB=''
  if [ -r "$CAP_MI" ]; then
    CAP_MEM_TOTAL_MB=$(awk '/^MemTotal:/{printf "%d", $2/1024; exit}' "$CAP_MI" 2>/dev/null)
    CAP_MEM_AVAIL_MB=$(awk '/^MemAvailable:/{printf "%d", $2/1024; exit}' "$CAP_MI" 2>/dev/null)
    cap_int "$CAP_MEM_TOTAL_MB" || CAP_MEM_TOTAL_MB=''
    cap_int "$CAP_MEM_AVAIL_MB" || CAP_MEM_AVAIL_MB=''
  fi
  CAP_MEM_RESERVE_EFF=$CAP_MEM_RESERVE_MB
  if [ -z "$CAP_MEM_RESERVE_EFF" ]; then
    CAP_MEM_RESERVE_EFF=1024
    if [ -n "$CAP_MEM_TOTAL_MB" ] && [ $((CAP_MEM_TOTAL_MB / 10)) -gt 1024 ]; then CAP_MEM_RESERVE_EFF=$((CAP_MEM_TOTAL_MB / 10)); fi
  fi
  CAP_AUTO_MAX=1
  if [ -n "$CAP_MEM_TOTAL_MB" ]; then
    CAP_BYMEM=$(( (CAP_MEM_TOTAL_MB - CAP_MEM_RESERVE_EFF) / CAP_MEM_PER_FIT_MB ))
    CAP_BYCPU=$(( CAP_CORES / CAP_CORES_PER_FIT ))
    [ "$CAP_BYMEM" -ge 1 ] || CAP_BYMEM=1
    [ "$CAP_BYCPU" -ge 1 ] || CAP_BYCPU=1
    CAP_AUTO_MAX=$CAP_BYMEM
    [ "$CAP_BYCPU" -lt "$CAP_AUTO_MAX" ] && CAP_AUTO_MAX=$CAP_BYCPU
  fi
  [ "$CAP_AUTO_MAX" -le __HARD_MAX__ ] || CAP_AUTO_MAX=__HARD_MAX__
  CAP_MAX=$CAP_AUTO_MAX
  if [ -n "$CAP_MAX_OVERRIDE" ]; then
    CAP_MAX=$CAP_MAX_OVERRIDE
    [ "$CAP_MAX" -le __HARD_MAX__ ] || CAP_MAX=__HARD_MAX__
  fi
  CAP_SLOT_LINES=''
  while IFS= read -r CF; do
    [ -n "$CF" ] || continue
    CAP_SLOT_LINES="$CAP_SLOT_LINES$(cap_field "$CF" JOB_ID)|$(cap_field "$CF" DIR)
"
  done <<CAPEOF
$(cap_live_files "$CAP_SLOTS")
CAPEOF
  CAP_KEYS=$(printf '%s' "$CAP_SLOT_LINES" | awk -F'|' '$1!=""{print "own:" $1 "|0"}')
  CAP_PROCS=$(LC_ALL=C ps -eo pid=,user=,rss=,args= 2>/dev/null | grep -E '__QRE__' | grep -v '[<]defunct[^a-z]*$' | grep -v ' grep ')
  CAP_PK=''
  while read -r CPID CUSER CRSS CREST; do
    [ -n "$CPID" ] || continue
    cap_int "$CRSS" || CRSS=0
    CCWD=$(cap_cwd "$CPID")
    CKEY=''
    while IFS='|' read -r SJ SD; do
      [ -n "$SJ" ] && [ -n "$SD" ] || continue
      case "$CCWD" in "$SD"|"$SD"/*) CKEY="own:$SJ"; break ;; esac
    done <<CAPEOF2
$CAP_SLOT_LINES
CAPEOF2
    [ -n "$CKEY" ] || CKEY="ext:$CUSER:$CCWD"
    CAP_PK="$CAP_PK$CKEY|$CRSS
"
  done <<CAPEOF3
$CAP_PROCS
CAPEOF3
  CAP_AGG=$( { printf '%s\n' "$CAP_KEYS"; printf '%s' "$CAP_PK"; } | awk -F'|' -v est="$CAP_MEM_PER_FIT_MB" '!(NF<2) && $1!="" { rss[$1] += $2 } END { own=0; ext=0; c=0; for (k in rss) { if (k ~ /^own:/) own++; else ext++; m=int(rss[k]/1024); if (m<est) c+=est-m } printf "%d %d %d", own, ext, c }')
  set -- $CAP_AGG
  CAP_OWN=${1:-0}; CAP_EXT=${2:-0}; CAP_COMMITTED_MB=${3:-0}
  CAP_RUNNING=$((CAP_OWN + CAP_EXT))
  CAP_CAN_START=1; CAP_REASON=''
  if [ "$CAP_RUNNING" -eq 0 ]; then
    : # nothing running: a lone fit is never held back by an estimate
  elif [ "$CAP_RUNNING" -ge "$CAP_MAX" ]; then
    CAP_CAN_START=0; CAP_REASON="all $CAP_MAX fit slots in use"
  elif [ -n "$CAP_MEM_AVAIL_MB" ]; then
    CAP_NEED=$((CAP_MEM_PER_FIT_MB + CAP_MEM_RESERVE_EFF)); CAP_HAVE=$((CAP_MEM_AVAIL_MB - CAP_COMMITTED_MB))
    if [ "$CAP_HAVE" -lt "$CAP_NEED" ]; then
      CAP_CAN_START=0; CAP_REASON="not enough free memory: $CAP_HAVE MB left after reserving for running fits, need $CAP_NEED MB"
    fi
  fi
  return 0
}
cap_report() {
  cap_measure
  CAP_QUEUED=$(cap_live_files "$CAP_QUEUE" | wc -l | tr -d ' ')
  printf 'CAP_MAX=%s\nCAP_AUTO_MAX=%s\nCAP_OVERRIDE=%s\nCAP_RUNNING=%s\nCAP_OWN=%s\nCAP_EXT=%s\nCAP_QUEUED=%s\nCAP_CORES=%s\n' "$CAP_MAX" "$CAP_AUTO_MAX" "$CAP_MAX_OVERRIDE" "$CAP_RUNNING" "$CAP_OWN" "$CAP_EXT" "$CAP_QUEUED" "$CAP_CORES"
  printf 'CAP_MEM_TOTAL_MB=%s\nCAP_MEM_AVAIL_MB=%s\nCAP_MEM_PER_FIT_MB=%s\nCAP_MEM_RESERVE_MB=%s\nCAP_COMMITTED_MB=%s\nCAP_CAN_START=%s\nCAP_REASON=%s\n' "$CAP_MEM_TOTAL_MB" "$CAP_MEM_AVAIL_MB" "$CAP_MEM_PER_FIT_MB" "$CAP_MEM_RESERVE_EFF" "$CAP_COMMITTED_MB" "$CAP_CAN_START" "$CAP_REASON"
  if [ "$CAP_CAN_START" = "1" ]; then printf 'LOCK_BUSY=0\n'; else printf 'LOCK_BUSY=1\n'; fi
  CAP_H=$(cap_holder_line)
  if [ -n "$CAP_H" ]; then printf 'HOLDER=%s\n' "$CAP_H"; fi
}
"#;

/// The shared shell snippet with the Quartus process regex and defaults filled in.
pub fn capacity_sh() -> String {
    CAPACITY_SH
        .replace("__QRE__", QUARTUS_PROC_REGEX)
        .replace("__DEF_MEM__", &DEFAULT_MEM_PER_FIT_MB.to_string())
        .replace("__DEF_CORES__", &DEFAULT_CORES_PER_FIT.to_string())
        .replace("__HARD_MAX__", &HARD_MAX_CONCURRENT.to_string())
}

/// Read-only probe body for the `LOCK` section of every status script: defines the helpers, then
/// prints the capacity keys plus `LOCK_BUSY` ("a new fit would have to wait") and `HOLDER` (the
/// oldest running job). `lock_file_quoted` is already shell-quoted.
pub fn capacity_probe(lock_file_quoted: &str) -> String {
    format!(
        "LOCK_FILE={lock_file_quoted}\n{}cap_report\n",
        capacity_sh()
    )
}

/// `run.sh` helpers: the shared snippet plus the policy writer, the slot/ticket writer and the
/// admission loop. Expects `JOB_ID`, `LABEL`, `JOB_DIR`, `BUILD_DIR`, `TICKET_NAME`,
/// `QUEUED_EPOCH`, `LOCK_FILE` and the `POLICY_*` assignments from
/// [`CapacityPolicy::shell_assignments`] to be set.
pub fn run_sh_capacity() -> String {
    format!("{}{RUN_SH_ADMISSION}", capacity_sh())
}

const RUN_SH_ADMISSION: &str = r#"cap_prune() {
  for CD in "$CAP_SLOTS" "$CAP_QUEUE"; do
    for CF in "$CD"/*; do
      [ -f "$CF" ] || continue
      cap_alive "$CF" || rm -f "$CF"
    done
  done
  return 0
}
cap_write_policy() {
  mkdir -p "${CAP_POLICY%/*}" 2>/dev/null
  { printf 'CAP_MAX_OVERRIDE=%s\nCAP_MEM_PER_FIT_MB=%s\nCAP_MEM_RESERVE_MB=%s\nCAP_CORES_PER_FIT=%s\n' "$POLICY_MAX" "$POLICY_MEM" "$POLICY_RESERVE" "$POLICY_CORES"; } > "$CAP_POLICY.tmp.$$" 2>/dev/null && mv "$CAP_POLICY.tmp.$$" "$CAP_POLICY"
}
cap_put() {
  CL=$(printf '%s' "$LABEL" | tr -d '\n\r')
  CT="${1%/*}/.${1##*/}.tmp"
  CD=$( (cd "$3" 2>/dev/null && pwd -P) || printf '%s' "$3")
  printf 'PID=%s\nJOB_ID=%s\nLABEL=%s\nSTARTED_AT=%s\nDIR=%s\n' "$$" "$JOB_ID" "$CL" "$2" "$CD" > "$CT" 2>/dev/null && mv "$CT" "$1"
}
cap_queue_order() {
  # One line per waiting ticket, in line order: the job's own `rank` file (written by `quartus-fit reorder`),
  # else after every ranked job in arrival order. Parked (held) tickets are not in the queue at all.
  QD="${JOB_DIR%/*}"
  for CT in $(LC_ALL=C ls -1 "$CAP_QUEUE" 2>/dev/null); do
    CJ=${CT#*-}
    CR=$(cat "$QD/$CJ/rank" 2>/dev/null)
    printf '%s %s\n' "${CR:-999999}" "$CT"
  done | LC_ALL=C sort
}
admit_wait() {
  mkdir -p "$CAP_SLOTS" "$CAP_QUEUE" 2>/dev/null
  MY_TICKET="$CAP_QUEUE/$TICKET_NAME"
  MY_SLOT="$CAP_SLOTS/$JOB_ID"
  cap_put "$MY_TICKET" "" "$BUILD_DIR"
  exec 9>>"$LOCK_FILE"
  HAVE_FLOCK=0
  if command -v flock >/dev/null 2>&1; then HAVE_FLOCK=1; fi
  while :; do
    if [ -f "$JOB_DIR/canceled" ]; then break; fi
    if [ -f "$JOB_DIR/force_start" ]; then
      # `quartus-fit start-now`: the owner chose to run this job now, past the queue and the limits.
      cap_put "$MY_SLOT" "$(date -u +%Y-%m-%dT%H:%M:%SZ)" "$BUILD_DIR"
      rm -f "$MY_TICKET" "$JOB_DIR/held_ticket" "$JOB_DIR/hold"
      break
    fi
    if [ -f "$JOB_DIR/hold" ]; then
      # `quartus-fit pause` on a queued job: step out of the line (the ticket is parked, so the jobs behind
      # can start) and keep waiting until `resume` removes the marker.
      if [ -f "$MY_TICKET" ]; then mv "$MY_TICKET" "$JOB_DIR/held_ticket" 2>/dev/null; fi
      sleep 2
      continue
    fi
    if [ -f "$JOB_DIR/held_ticket" ]; then
      # Resumed: the parked ticket keeps its name, so the job returns to its old place in the line.
      mv "$JOB_DIR/held_ticket" "$MY_TICKET" 2>/dev/null
    fi
    if [ "$HAVE_FLOCK" = "1" ]; then
      flock -x -n 9 || { sleep 1; continue; }
    fi
    cap_prune
    FIRST=$(cap_queue_order | head -n 1 | cut -d' ' -f2)
    ADMITTED=0
    if [ -z "$FIRST" ] || [ "$FIRST" = "$TICKET_NAME" ]; then
      cap_measure
      if [ "$CAP_CAN_START" = "1" ]; then
        cap_put "$MY_SLOT" "$(date -u +%Y-%m-%dT%H:%M:%SZ)" "$BUILD_DIR"
        rm -f "$MY_TICKET"
        ADMITTED=1
      fi
    fi
    if [ "$HAVE_FLOCK" = "1" ]; then flock -u 9; fi
    if [ "$ADMITTED" = "1" ]; then break; fi
    sleep 2
  done
  exec 9>&-
}
"#;
