#!/bin/sh
# apdt quartus-fit adopt: registers a Quartus run that was started outside apdt as a job record,
# so status, wait, events, pull and cancel work on it by job id. `setup` writes the record and
# starts a detached `watch`; `watch` waits for the run to end and writes the final state.
JOB_ID=__JOB_ID__
JOB_DIR=__JOB_DIR__
REMOTE_DIR=__REMOTE_DIR__
LABEL=__LABEL__
AGENT=__AGENT__
PROJECT_NAME=__PROJECT_NAME__
GIT_BRANCH=__GIT_BRANCH__
GIVEN_PID=__PID__
LOG_SRC=__LOG__
QRE='__QRE__'
MODE=${1:-setup}
FINAL_WRITTEN=0
FAIL_REASON=''

json_safe() { printf '%s' "$1" | tr -cd 'A-Za-z0-9._:/ -'; }
log_event() { printf '%s\n' "$1" >> "$JOB_DIR/events.ndjson" 2>/dev/null || true; }
now_utc() { date -u +%Y-%m-%dT%H:%M:%SZ; }

RD=$(cd "$REMOTE_DIR" 2>/dev/null && pwd -P)

# Live Quartus processes of the run: the given pid, or every Quartus process whose working
# directory is the remote dir (or below it).
find_pids() {
  if [ -n "$GIVEN_PID" ]; then
    if kill -0 "$GIVEN_PID" 2>/dev/null; then echo "$GIVEN_PID"; fi
    return 0
  fi
  ps -eo pid=,args= 2>/dev/null | grep -E "$QRE" | grep -v '[<]defunct[^a-z]*$' | grep -v ' grep ' | while read -r P _; do
    D=$(readlink "/proc/$P/cwd" 2>/dev/null)
    case "$D" in "$RD"|"$RD"/*) echo "$P" ;; esac
  done
}

write_meta() {
  case "$1" in succeeded|failed|canceled) FINAL_WRITTEN=1 ;; esac
  cat > "$JOB_DIR/meta.env.tmp" <<EOF
JOB_ID=$JOB_ID
STATE=$1
LABEL=$LABEL
AGENT=$AGENT
PROJECT_NAME=$PROJECT_NAME
GIT_BRANCH=$GIT_BRANCH
REMOTE_DIR=$REMOTE_DIR
PROJECT_SUBDIR=
QUEUED_AT=$STARTED_AT
STARTED_AT=$STARTED_AT
FINISHED_AT=$FINISHED_AT
WRAPPER_PID=$WPID
FAIL_REASON=$FAIL_REASON
REQ_JSON={"adopted":true}
EOF
  mv "$JOB_DIR/meta.env.tmp" "$JOB_DIR/meta.env"
}

# Exit status of a finished run, from the newest flow report (full compile) or, when there is
# none, the newest Analysis & Synthesis summary (map-only run).
decide_ec() {
  FLOW=$(find "$RD" -maxdepth 3 -name '*.flow.rpt' -exec ls -t {} + 2>/dev/null | head -n 1)
  if [ -n "$FLOW" ]; then
    if grep -qE 'Flow Status.*Successful' "$FLOW" 2>/dev/null; then return 0; fi
    return 1
  fi
  MAP=$(find "$RD" -maxdepth 3 -name '*.map.summary' -exec ls -t {} + 2>/dev/null | head -n 1)
  if [ -n "$MAP" ] && grep -q 'Analysis & Synthesis Status : Successful' "$MAP" 2>/dev/null; then return 0; fi
  return 1
}

finish() {
  FINISHED_AT=$(now_utc)
  if [ -f "$JOB_DIR/canceled" ]; then
    STATE_NOW=canceled; EC=''
  else
    decide_ec; EC=$?
    if [ "$EC" -eq 0 ]; then STATE_NOW=succeeded; else STATE_NOW=failed; fi
  fi
  rm -f "$JOB_DIR/child.pid"
  write_meta "$STATE_NOW"
  # exit_code is the completion signal, so it is written last (after STATE in meta.env).
  if [ -n "$EC" ]; then
    printf '%s\n' "$EC" > "$JOB_DIR/exit_code.tmp" && mv "$JOB_DIR/exit_code.tmp" "$JOB_DIR/exit_code"
  fi
  log_event "{\"kind\":\"finished\",\"ts\":\"$FINISHED_AT\",\"state\":\"$STATE_NOW\",\"exit_code\":${EC:-null}}"
}

if [ "$MODE" = watch ]; then
  trap '' HUP
  STARTED_AT=$(awk -F= '/^STARTED_AT=/{print $2; exit}' "$JOB_DIR/meta.env" 2>/dev/null)
  FINISHED_AT=''
  WPID=$$
  on_exit() {
    if [ "$FINAL_WRITTEN" != "1" ]; then
      FINISHED_AT=$(now_utc)
      if [ -f "$JOB_DIR/canceled" ]; then
        write_meta canceled
        log_event "{\"kind\":\"finished\",\"ts\":\"$FINISHED_AT\",\"state\":\"canceled\",\"exit_code\":null}"
      else
        printf '%s\n' 125 > "$JOB_DIR/exit_code"
        FAIL_REASON=wrapper_exit
        write_meta failed
        log_event "{\"kind\":\"finished\",\"ts\":\"$FINISHED_AT\",\"state\":\"failed\",\"exit_code\":125}"
      fi
    fi
  }
  trap on_exit EXIT
  # A pid is gone for good at once; a directory's processes may pause between flow stages.
  NEED=6
  if [ -n "$GIVEN_PID" ]; then NEED=1; fi
  EMPTY=0
  while [ "$EMPTY" -lt "$NEED" ]; do
    if [ -f "$JOB_DIR/canceled" ]; then break; fi
    if [ -n "$(find_pids)" ]; then EMPTY=0; else EMPTY=$((EMPTY+1)); fi
    sleep 10
  done
  finish
  exit 0
fi

# ---- setup ----
if [ -z "$RD" ]; then
  echo "ADOPT_ERR=remote dir $REMOTE_DIR does not exist on the VM"
  exit 3
fi
mkdir -p "$JOB_DIR" || { echo "ADOPT_ERR=cannot create $JOB_DIR"; exit 3; }
NOW=$(date -u +%s)
PIDS=$(find_pids)
if [ -n "$GIVEN_PID" ] && [ -z "$PIDS" ]; then
  echo "ADOPT_ERR=process $GIVEN_PID is not running"
  exit 3
fi
# Oldest process = longest running; its age is when the run started.
OLDEST=''; BEST=-1
for P in $PIDS; do
  ET=$(ps -o etimes= -p "$P" 2>/dev/null | tr -d ' ')
  case "$ET" in ''|*[!0-9]*) ET=0 ;; esac
  if [ "$ET" -gt "$BEST" ]; then BEST=$ET; OLDEST=$P; fi
done
if [ -n "$OLDEST" ]; then
  STARTED_AT=$(date -u -d "@$((NOW-BEST))" +%Y-%m-%dT%H:%M:%SZ 2>/dev/null || now_utc)
else
  STARTED_AT=$(now_utc)
fi
FINISHED_AT=''
WPID=''
if [ -n "$LOG_SRC" ] && [ -f "$LOG_SRC" ]; then
  ln -sf "$LOG_SRC" "$JOB_DIR/fit.log"
else
  printf 'apdt: adopted an external run in %s (no log file given; pass --log <file> to follow its output)\n' "$REMOTE_DIR" > "$JOB_DIR/fit.log"
fi
log_event "{\"kind\":\"queued\",\"ts\":\"$STARTED_AT\",\"queued_behind\":\"\"}"
log_event "{\"kind\":\"started\",\"ts\":\"$STARTED_AT\",\"queue_wait_secs\":0}"
if [ -n "$PIDS" ]; then
  echo "$OLDEST" > "$JOB_DIR/child.pid"
  write_meta running
  if command -v setsid >/dev/null 2>&1; then
    nohup setsid sh "$JOB_DIR/adopt.sh" watch </dev/null >/dev/null 2>&1 &
  else
    nohup sh "$JOB_DIR/adopt.sh" watch </dev/null >/dev/null 2>&1 &
  fi
  WPID=$!
  write_meta running
  echo "ADOPT_STATE=running"
else
  # Nothing is running any more: record the finished run from its reports.
  write_meta running
  finish
  echo "ADOPT_STATE=$STATE_NOW"
fi
echo "ADOPT_PIDS=$(echo $PIDS)"
echo "ADOPT_STARTED_AT=$STARTED_AT"
echo "ADOPT_REMOTE_DIR=$RD"
