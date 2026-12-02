//! Quartus Prime (Lite / Standard) `.map.rpt`, `.fit.rpt`, and `.sta.rpt` analyzer
//! tailored for the Analogue Pocket Cyclone V (`5CEBA4F23C8`) FPGA fabric.

use crate::{ErrorCode, TauError};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Read as _,
    path::{Path, PathBuf},
    time::SystemTime,
};

pub const POCKET_TARGET_DEVICE: &str = "5CEBA4F23C8";
pub const POCKET_MAX_ALMS: u64 = 18_480;
pub const POCKET_MAX_M10K_BLOCKS: u64 = 176;
pub const POCKET_MAX_MEM_BITS: u64 = 1_802_240;
pub const POCKET_MAX_DSP: u64 = 66;
pub const POCKET_MAX_PLLS: u64 = 4;
const MAX_RPT_BYTES: u64 = 32 << 20;
const DEFAULT_MAX_UNCONSTRAINED: usize = 20;
const DEFAULT_MAX_WARNINGS: usize = 25;
const DEFAULT_MAX_RAM_BLOCKS: usize = 40;
const SUMMARY_MAX_RAM_BLOCKS: usize = 15;
const DEFAULT_MAX_RAM_DIFFS: usize = 50;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
pub struct QuartusReportInput {
    /// Directory containing `.rpt` files or a `output_files/` subdirectory.
    pub dir: Option<String>,
    pub map_rpt: Option<String>,
    pub fit_rpt: Option<String>,
    pub sta_rpt: Option<String>,
    /// Compact summary mode (sets unconstrained=0, warnings=0, clocks=false, ram_blocks=15).
    pub summary: bool,
    pub max_unconstrained: Option<usize>,
    pub max_warnings: Option<usize>,
    pub max_ram_blocks: Option<usize>,
    pub include_clocks: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct RamBlockEntry {
    pub name: String,
    pub ram_type: String,
    pub mode: Option<String>,
    pub memory_bits: Option<u64>,
    pub m10k_blocks: u64,
    pub mlab_cells: Option<u64>,
    pub port_a: Option<String>,
    pub port_b: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ResourceSummary {
    pub device: Option<String>,
    pub pocket_device_match: Option<bool>,
    pub alms_used: Option<u64>,
    pub alms_total: Option<u64>,
    pub alms_percent: Option<f64>,
    pub registers_used: Option<u64>,
    pub m10k_used: Option<u64>,
    pub m10k_total: Option<u64>,
    pub m10k_percent: Option<f64>,
    pub mem_bits_used: Option<u64>,
    pub mem_bits_total: Option<u64>,
    pub mlab_bits_used: Option<u64>,
    pub dsp_used: Option<u64>,
    pub dsp_total: Option<u64>,
    pub plls_used: Option<u64>,
    pub plls_total: Option<u64>,
    pub pins_used: Option<u64>,
    pub pins_total: Option<u64>,
}

#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ClockSlack {
    pub clock: String,
    pub slack_ns: f64,
    pub tns_ns: Option<f64>,
}

#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ClockFmax {
    pub clock: String,
    pub fmax_mhz: f64,
    pub restricted_fmax_mhz: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct CornerTiming {
    pub corner: String,
    pub setup_worst_ns: Option<f64>,
    pub setup_tns_ns: Option<f64>,
    pub hold_worst_ns: Option<f64>,
    pub hold_tns_ns: Option<f64>,
    pub recovery_worst_ns: Option<f64>,
    pub removal_worst_ns: Option<f64>,
    pub setup_clocks: Vec<ClockSlack>,
    pub hold_clocks: Vec<ClockSlack>,
    pub fmax_clocks: Vec<ClockFmax>,
}

#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct TimingSummary {
    pub corners_found: usize,
    pub timing_met: bool,
    pub worst_setup_slack_ns: Option<f64>,
    pub worst_hold_slack_ns: Option<f64>,
    pub worst_recovery_slack_ns: Option<f64>,
    pub worst_removal_slack_ns: Option<f64>,
    pub unconstrained_paths: Vec<String>,
    pub unconstrained_paths_total: usize,
    pub unconstrained_paths_truncated: bool,
    pub corners: Vec<CornerTiming>,
}

#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct QuartusReportSummary {
    pub files_parsed: Vec<String>,
    pub resources: ResourceSummary,
    pub ram_blocks: Vec<RamBlockEntry>,
    pub ram_blocks_total: usize,
    pub timing: TimingSummary,
    pub budget_warnings: Vec<String>,
    pub sdc_warnings: Vec<String>,
    pub sdc_warnings_total: usize,
    pub critical_warnings: Vec<String>,
    pub critical_warnings_total: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
pub struct QuartusCompareInput {
    pub baseline: QuartusReportInput,
    pub candidate: QuartusReportInput,
    pub max_ram_diffs: Option<usize>,
    pub include_unchanged_rams: bool,
}

#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ResourceDelta {
    pub baseline: Option<u64>,
    pub candidate: Option<u64>,
    pub delta: Option<i64>,
    pub total: Option<u64>,
    pub candidate_percent: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ResourceCompare {
    pub baseline_device: Option<String>,
    pub candidate_device: Option<String>,
    pub device_changed: bool,
    pub alms: ResourceDelta,
    pub registers: ResourceDelta,
    pub m10k: ResourceDelta,
    pub mem_bits: ResourceDelta,
    pub mlab_bits: ResourceDelta,
    pub dsp: ResourceDelta,
    pub plls: ResourceDelta,
    pub pins: ResourceDelta,
}

#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct SlackDelta {
    pub baseline_ns: Option<f64>,
    pub candidate_ns: Option<f64>,
    pub delta_ns: Option<f64>,
    pub regressed: bool,
}

#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct CornerDelta {
    pub corner: String,
    pub setup: SlackDelta,
    pub hold: SlackDelta,
    pub recovery: SlackDelta,
    pub removal: SlackDelta,
}

#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct TimingCompare {
    pub baseline_timing_met: bool,
    pub candidate_timing_met: bool,
    pub worst_setup: SlackDelta,
    pub worst_hold: SlackDelta,
    pub worst_recovery: SlackDelta,
    pub worst_removal: SlackDelta,
    pub unconstrained_paths_baseline: usize,
    pub unconstrained_paths_candidate: usize,
    pub unconstrained_paths_delta: i64,
    pub corners: Vec<CornerDelta>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct RamDiffEntry {
    pub name: String,
    pub status: String,
    pub baseline_type: Option<String>,
    pub candidate_type: Option<String>,
    pub baseline_m10k: Option<u64>,
    pub candidate_m10k: Option<u64>,
    pub delta_m10k: i64,
    pub baseline_memory_bits: Option<u64>,
    pub candidate_memory_bits: Option<u64>,
    pub delta_memory_bits: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct RamCompare {
    pub added_count: usize,
    pub removed_count: usize,
    pub changed_count: usize,
    pub unchanged_count: usize,
    pub net_m10k_delta: i64,
    pub net_memory_bits_delta: i64,
    pub entries: Vec<RamDiffEntry>,
    pub entries_total: usize,
    pub entries_truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct WarningCompare {
    pub critical_baseline: usize,
    pub critical_candidate: usize,
    pub critical_delta: i64,
    pub sdc_baseline: usize,
    pub sdc_candidate: usize,
    pub sdc_delta: i64,
    pub new_critical_warnings: Vec<String>,
    pub resolved_critical_warnings_count: usize,
    pub new_sdc_warnings: Vec<String>,
    pub resolved_sdc_warnings_count: usize,
}

#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct QuartusCompareSummary {
    pub baseline_files: Vec<String>,
    pub candidate_files: Vec<String>,
    pub resources: ResourceCompare,
    pub timing: TimingCompare,
    pub ram_diffs: RamCompare,
    pub warnings: WarningCompare,
    pub highlights: Vec<String>,
}

fn find_report_by_suffix(dir: &Path, suffix: &str) -> Option<PathBuf> {
    let mut candidates: Vec<(SystemTime, PathBuf)> = Vec::new();
    for search_dir in [dir.to_path_buf(), dir.join("output_files")] {
        let Ok(rd) = fs::read_dir(&search_dir) else {
            continue;
        };
        for entry in rd.flatten() {
            let p = entry.path();
            if p.is_file()
                && let Some(name) = p.file_name().and_then(|n| n.to_str())
                && name.to_ascii_lowercase().ends_with(suffix)
            {
                let mtime = entry
                    .metadata()
                    .and_then(|m| m.modified())
                    .unwrap_or(SystemTime::UNIX_EPOCH);
                candidates.push((mtime, p));
            }
        }
    }
    candidates.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    candidates.into_iter().next().map(|(_, p)| p)
}

fn resolve_reports(
    input: &QuartusReportInput,
) -> (Option<PathBuf>, Option<PathBuf>, Option<PathBuf>) {
    let base = input.dir.as_deref().map(Path::new);
    let pick = |explicit: Option<&String>, suffix: &str| -> Option<PathBuf> {
        if let Some(p) = explicit
            .map(String::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let pb = PathBuf::from(p);
            if pb.is_file() {
                return Some(pb);
            }
        }
        base.and_then(|d| find_report_by_suffix(d, suffix))
    };
    (
        pick(input.map_rpt.as_ref(), ".map.rpt"),
        pick(input.fit_rpt.as_ref(), ".fit.rpt"),
        pick(input.sta_rpt.as_ref(), ".sta.rpt"),
    )
}

fn parse_u64_token(raw: &str) -> Option<u64> {
    let digits: String = raw
        .trim()
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == ',')
        .filter(|c| *c != ',')
        .collect();
    if digits.is_empty() {
        None
    } else {
        digits.parse::<u64>().ok()
    }
}

fn parse_used_and_total(rhs: &str) -> (Option<u64>, Option<u64>, Option<f64>) {
    let clean = rhs.trim();
    if let Some((left, right)) = clean.split_once('/') {
        let used = parse_u64_token(left);
        let total = parse_u64_token(right);
        let pct = match (used, total) {
            (Some(u), Some(t)) if t > 0 => Some(((u as f64) * 1000.0 / (t as f64)).round() / 10.0),
            _ => None,
        };
        (used, total, pct)
    } else {
        (parse_u64_token(clean), None, None)
    }
}

fn split_rpt_row(line: &str) -> Option<Vec<String>> {
    let trimmed = line.trim();
    if !trimmed.starts_with(';') || !trimmed.ends_with(';') {
        return None;
    }
    let inner = &trimmed[1..trimmed.len() - 1];
    let cells: Vec<String> = inner.split(';').map(|c| c.trim().to_string()).collect();
    if cells.is_empty() || cells.iter().all(|c| c.starts_with("---") || c.is_empty()) {
        return None;
    }
    Some(cells)
}

fn parse_resources(text: &str, res: &mut ResourceSummary) {
    for line in text.lines() {
        let Some(cells) = split_rpt_row(line) else {
            continue;
        };
        if cells.len() < 2 {
            continue;
        }
        let key = cells[0].to_ascii_lowercase();
        let val = &cells[1];

        if key == "device" && !val.is_empty() && res.device.is_none() {
            let dev = val.trim().to_string();
            let matched = dev.to_ascii_uppercase().contains(POCKET_TARGET_DEVICE);
            res.pocket_device_match = Some(matched);
            res.device = Some(dev);
            continue;
        }

        if (key.starts_with("logic utilization (in alms)") || key == "logic utilization")
            && res.alms_used.is_none()
        {
            let (used, total, pct) = parse_used_and_total(val);
            res.alms_used = used;
            res.alms_total = total.or(Some(POCKET_MAX_ALMS));
            res.alms_percent = pct.or_else(|| {
                used.map(|u| ((u as f64) * 1000.0 / (POCKET_MAX_ALMS as f64)).round() / 10.0)
            });
        } else if (key == "total registers" || key.starts_with("total registers"))
            && res.registers_used.is_none()
        {
            res.registers_used = parse_u64_token(val);
        } else if (key.contains("total block memory bits") || key.starts_with("total memory bits"))
            && res.mem_bits_used.is_none()
        {
            let (used, total, _) = parse_used_and_total(val);
            res.mem_bits_used = used;
            res.mem_bits_total = total.or(Some(POCKET_MAX_MEM_BITS));
        } else if (key.contains("m10k") || key.contains("total ram blocks"))
            && res.m10k_used.is_none()
        {
            let (used, total, pct) = parse_used_and_total(val);
            res.m10k_used = used;
            res.m10k_total = total.or(Some(POCKET_MAX_M10K_BLOCKS));
            res.m10k_percent = pct.or_else(|| {
                used.map(|u| ((u as f64) * 1000.0 / (POCKET_MAX_M10K_BLOCKS as f64)).round() / 10.0)
            });
        } else if key.contains("total mlab memory bits") && res.mlab_bits_used.is_none() {
            res.mlab_bits_used = parse_u64_token(val);
        } else if key.starts_with("total dsp blocks") && res.dsp_used.is_none() {
            let (used, total, _) = parse_used_and_total(val);
            res.dsp_used = used;
            res.dsp_total = total.or(Some(POCKET_MAX_DSP));
        } else if key.starts_with("total plls") && res.plls_used.is_none() {
            let (used, total, _) = parse_used_and_total(val);
            res.plls_used = used;
            res.plls_total = total.or(Some(POCKET_MAX_PLLS));
        } else if key.starts_with("total pins") && res.pins_used.is_none() {
            let (used, total, _) = parse_used_and_total(val);
            res.pins_used = used;
            res.pins_total = total;
        }
    }
}

fn parse_float_cell(raw: &str) -> Option<f64> {
    let cleaned = raw
        .trim()
        .trim_end_matches(" MHz")
        .trim_end_matches(" ns")
        .replace(',', "");
    cleaned.split_whitespace().next()?.parse::<f64>().ok()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum StaSectionKind {
    Setup,
    Hold,
    Recovery,
    Removal,
    Fmax,
    Unconstrained,
}

fn parse_sta_heading(line: &str) -> Option<(String, StaSectionKind)> {
    let trimmed = line.trim();
    if !trimmed.starts_with(';') || !trimmed.ends_with(';') {
        return None;
    }
    let heading = trimmed[1..trimmed.len() - 1].trim();
    if heading.is_empty() || heading.contains(';') {
        return None;
    }
    let lower = heading.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "unconstrained paths summary"
            | "unconstrained paths"
            | "unconstrained input ports"
            | "unconstrained output ports"
            | "unconstrained input port paths"
            | "unconstrained output port paths"
    ) {
        return Some(("Global".to_string(), StaSectionKind::Unconstrained));
    }
    let suffixes = [
        (" model setup summary", StaSectionKind::Setup),
        (" model hold summary", StaSectionKind::Hold),
        (" model recovery summary", StaSectionKind::Recovery),
        (" model removal summary", StaSectionKind::Removal),
        (" model fmax summary", StaSectionKind::Fmax),
        (" setup summary", StaSectionKind::Setup),
        (" hold summary", StaSectionKind::Hold),
        (" recovery summary", StaSectionKind::Recovery),
        (" removal summary", StaSectionKind::Removal),
        (" fmax summary", StaSectionKind::Fmax),
    ];
    for (suf, kind) in suffixes {
        if let Some(pos) = lower.find(suf) {
            let corner_raw = heading[..pos].trim();
            let corner = if corner_raw.is_empty() {
                "Default Corner".to_string()
            } else if lower.contains(" model ")
                && !corner_raw.to_ascii_lowercase().contains("model")
            {
                format!("{corner_raw} Model")
            } else {
                corner_raw.to_string()
            };
            return Some((corner, kind));
        }
    }
    None
}

fn min_opt(a: Option<f64>, b: f64) -> Option<f64> {
    Some(match a {
        Some(x) => x.min(b),
        None => b,
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TableState {
    Idle,
    AwaitingHeader,
    AwaitingData,
    InData,
}

fn is_single_cell_heading(trimmed: &str) -> bool {
    if !trimmed.starts_with(';') || !trimmed.ends_with(';') || trimmed.len() < 2 {
        return false;
    }
    let inner = trimmed[1..trimmed.len() - 1].trim();
    !inner.is_empty() && !inner.contains(';')
}

fn cells_match_header(cells: &[String], col_map: &[String]) -> bool {
    !col_map.is_empty()
        && cells.len() == col_map.len()
        && cells
            .iter()
            .zip(col_map.iter())
            .all(|(c, h)| c.trim().eq_ignore_ascii_case(h))
}

fn parse_sta_timing(text: &str, timing: &mut TimingSummary) {
    let mut current: Option<(usize, StaSectionKind)> = None;
    let mut col_map: Vec<String> = Vec::new();
    let mut state = TableState::Idle;
    let mut unconstrained_set: BTreeSet<String> = BTreeSet::new();

    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("+---") {
            match state {
                TableState::AwaitingData => state = TableState::InData,
                TableState::InData => {
                    current = None;
                    col_map.clear();
                    state = TableState::Idle;
                }
                TableState::Idle | TableState::AwaitingHeader => {}
            }
            continue;
        }
        if is_single_cell_heading(trimmed) {
            current = None;
            col_map.clear();
            state = TableState::Idle;
            if let Some((corner_name, kind)) = parse_sta_heading(trimmed) {
                if kind == StaSectionKind::Unconstrained {
                    current = Some((usize::MAX, kind));
                    state = TableState::AwaitingHeader;
                    continue;
                }
                let idx = if let Some(pos) =
                    timing.corners.iter().position(|c| c.corner == corner_name)
                {
                    pos
                } else {
                    timing.corners.push(CornerTiming {
                        corner: corner_name,
                        ..CornerTiming::default()
                    });
                    timing.corners.len() - 1
                };
                current = Some((idx, kind));
                state = TableState::AwaitingHeader;
            }
            continue;
        }

        if trimmed.is_empty() {
            if state == TableState::InData {
                current = None;
                col_map.clear();
                state = TableState::Idle;
            }
            continue;
        }
        let Some((corner_idx, kind)) = current else {
            continue;
        };
        let Some(cells) = split_rpt_row(trimmed) else {
            if !trimmed.starts_with(';') && !trimmed.starts_with('+') {
                current = None;
                col_map.clear();
                state = TableState::Idle;
            }
            continue;
        };

        match state {
            TableState::Idle => continue,
            TableState::AwaitingHeader => {
                col_map = cells.iter().map(|c| c.to_ascii_lowercase()).collect();
                state = TableState::AwaitingData;
                continue;
            }
            TableState::AwaitingData => {
                state = TableState::InData;
            }
            TableState::InData => {}
        }

        if kind == StaSectionKind::Unconstrained {
            if cells.len() < 2
                || cells_match_header(&cells, &col_map)
                || cells
                    .iter()
                    .any(|c| c.trim().eq_ignore_ascii_case("constrained"))
            {
                continue;
            }
            let line_summary = cells.join(" | ");
            if !line_summary.is_empty() {
                unconstrained_set.insert(line_summary);
            }
            continue;
        }

        let Some(corner) = timing.corners.get_mut(corner_idx) else {
            continue;
        };
        let col_idx = |needles: &[&str]| -> Option<usize> {
            col_map
                .iter()
                .position(|h| needles.iter().any(|n| h.contains(n)))
        };

        match kind {
            StaSectionKind::Setup
            | StaSectionKind::Hold
            | StaSectionKind::Recovery
            | StaSectionKind::Removal => {
                let clk_i = col_idx(&["clock"]).unwrap_or(0);
                let slack_i = col_idx(&["slack"]).unwrap_or(1);
                let tns_i = col_idx(&["tns"]);
                let clock_name = cells.get(clk_i).cloned().unwrap_or_default();
                let Some(slack) = cells.get(slack_i).and_then(|s| parse_float_cell(s)) else {
                    continue;
                };
                let tns = tns_i
                    .and_then(|i| cells.get(i))
                    .and_then(|s| parse_float_cell(s));
                match kind {
                    StaSectionKind::Setup => {
                        corner.setup_worst_ns = min_opt(corner.setup_worst_ns, slack);
                        if let Some(t) = tns {
                            corner.setup_tns_ns = min_opt(corner.setup_tns_ns, t);
                        }
                        corner.setup_clocks.push(ClockSlack {
                            clock: clock_name,
                            slack_ns: slack,
                            tns_ns: tns,
                        });
                        timing.worst_setup_slack_ns = min_opt(timing.worst_setup_slack_ns, slack);
                    }
                    StaSectionKind::Hold => {
                        corner.hold_worst_ns = min_opt(corner.hold_worst_ns, slack);
                        if let Some(t) = tns {
                            corner.hold_tns_ns = min_opt(corner.hold_tns_ns, t);
                        }
                        corner.hold_clocks.push(ClockSlack {
                            clock: clock_name,
                            slack_ns: slack,
                            tns_ns: tns,
                        });
                        timing.worst_hold_slack_ns = min_opt(timing.worst_hold_slack_ns, slack);
                    }
                    StaSectionKind::Recovery => {
                        corner.recovery_worst_ns = min_opt(corner.recovery_worst_ns, slack);
                        timing.worst_recovery_slack_ns =
                            min_opt(timing.worst_recovery_slack_ns, slack);
                    }
                    StaSectionKind::Removal => {
                        corner.removal_worst_ns = min_opt(corner.removal_worst_ns, slack);
                        timing.worst_removal_slack_ns =
                            min_opt(timing.worst_removal_slack_ns, slack);
                    }
                    _ => {}
                }
            }
            StaSectionKind::Fmax => {
                let fmax_i = col_idx(&["fmax"]).unwrap_or(0);
                let rfmax_i = col_idx(&["restricted fmax"]);
                let clk_i = col_idx(&["clock name", "clock"]).unwrap_or_else(|| cells.len() - 1);
                let Some(fmax) = cells.get(fmax_i).and_then(|s| parse_float_cell(s)) else {
                    continue;
                };
                let rfmax = rfmax_i
                    .and_then(|i| cells.get(i))
                    .and_then(|s| parse_float_cell(s));
                let clock_name = cells.get(clk_i).cloned().unwrap_or_default();
                corner.fmax_clocks.push(ClockFmax {
                    clock: clock_name,
                    fmax_mhz: fmax,
                    restricted_fmax_mhz: rfmax,
                });
            }
            StaSectionKind::Unconstrained => {}
        }
    }

    timing.unconstrained_paths = unconstrained_set.into_iter().collect();
    timing.unconstrained_paths_total = timing.unconstrained_paths.len();
    timing.corners_found = timing.corners.len();
    let setup_ok = timing.worst_setup_slack_ns.is_none_or(|s| s >= 0.0);
    let hold_ok = timing.worst_hold_slack_ns.is_none_or(|s| s >= 0.0);
    let recovery_ok = timing.worst_recovery_slack_ns.is_none_or(|s| s >= 0.0);
    let removal_ok = timing.worst_removal_slack_ns.is_none_or(|s| s >= 0.0);
    let has_slack = timing.worst_setup_slack_ns.is_some()
        || timing.worst_hold_slack_ns.is_some()
        || timing.worst_recovery_slack_ns.is_some()
        || timing.worst_removal_slack_ns.is_some();
    timing.timing_met =
        timing.corners_found > 0 && has_slack && setup_ok && hold_ok && recovery_ok && removal_ok;
}

fn read_capped_rpt(path: &Path) -> Result<String, TauError> {
    let meta = fs::metadata(path)?;
    if meta.len() > MAX_RPT_BYTES {
        return Err(TauError::e(
            ErrorCode::Io,
            format!(
                "Quartus report '{}' exceeds {} MiB limit ({} bytes).",
                path.display(),
                MAX_RPT_BYTES >> 20,
                meta.len()
            ),
        ));
    }
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(MAX_RPT_BYTES + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_RPT_BYTES {
        return Err(TauError::e(
            ErrorCode::Io,
            format!(
                "Quartus report '{}' exceeds {} MiB limit.",
                path.display(),
                MAX_RPT_BYTES >> 20,
            ),
        ));
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

fn scan_warnings(text: &str, sdc_set: &mut BTreeSet<String>, crit_set: &mut BTreeSet<String>) {
    for line in text.lines() {
        let t = line.trim();
        let lower = t.to_ascii_lowercase();
        if lower.contains("critical warning (") {
            crit_set.insert(t.to_string());
        }
        let is_sdc = lower.contains("warning (332")
            || lower.contains("ignored filter")
            || lower.contains("could not be matched")
            || lower.contains("no clocks defined")
            || lower.contains("was determined to be a clock");
        if is_sdc {
            sdc_set.insert(t.to_string());
        }
    }
}

fn single_cell_heading_text(trimmed: &str) -> Option<&str> {
    if !trimmed.starts_with(';') || !trimmed.ends_with(';') || trimmed.len() < 2 {
        return None;
    }
    let inner = trimmed[1..trimmed.len() - 1].trim();
    if inner.is_empty() || inner.contains(';') {
        None
    } else {
        Some(inner)
    }
}

fn is_ram_summary_heading(heading: &str) -> bool {
    matches!(
        heading.to_ascii_lowercase().as_str(),
        "fitter ram summary" | "ram summary" | "analysis & synthesis ram summary"
    )
}

fn format_port_dims(
    cells: &[String],
    depth_col: Option<usize>,
    width_col: Option<usize>,
) -> Option<String> {
    let d = depth_col
        .and_then(|i| cells.get(i))
        .and_then(|s| parse_u64_token(s))?;
    let w = width_col
        .and_then(|i| cells.get(i))
        .and_then(|s| parse_u64_token(s))?;
    Some(format!("{d}x{w}"))
}

fn parse_ram_summary(text: &str) -> Vec<RamBlockEntry> {
    let mut entries = Vec::new();
    let mut in_ram_table = false;
    let mut col_map: Vec<String> = Vec::new();
    let mut state = TableState::Idle;

    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("+---") {
            match state {
                TableState::AwaitingData => state = TableState::InData,
                TableState::InData => {
                    in_ram_table = false;
                    col_map.clear();
                    state = TableState::Idle;
                }
                TableState::Idle | TableState::AwaitingHeader => {}
            }
            continue;
        }
        if let Some(heading) = single_cell_heading_text(trimmed) {
            col_map.clear();
            if is_ram_summary_heading(heading) {
                in_ram_table = true;
                state = TableState::AwaitingHeader;
            } else {
                in_ram_table = false;
                state = TableState::Idle;
            }
            continue;
        }
        if trimmed.is_empty() {
            if state == TableState::InData {
                in_ram_table = false;
                col_map.clear();
                state = TableState::Idle;
            }
            continue;
        }
        if !in_ram_table {
            continue;
        }
        let Some(cells) = split_rpt_row(trimmed) else {
            if !trimmed.starts_with(';') && !trimmed.starts_with('+') {
                in_ram_table = false;
                col_map.clear();
                state = TableState::Idle;
            }
            continue;
        };

        match state {
            TableState::Idle => continue,
            TableState::AwaitingHeader => {
                col_map = cells.iter().map(|c| c.to_ascii_lowercase()).collect();
                state = TableState::AwaitingData;
                continue;
            }
            TableState::AwaitingData => {
                state = TableState::InData;
            }
            TableState::InData => {}
        }

        if cells.len() < 2 || cells_match_header(&cells, &col_map) {
            continue;
        }

        let name_col = col_map.iter().position(|h| h.contains("name")).unwrap_or(0);
        let name = cells.get(name_col).map(|s| s.trim()).unwrap_or("");
        if name.is_empty() {
            continue;
        }

        let type_col = col_map.iter().position(|h| h == "type").or_else(|| {
            col_map
                .iter()
                .position(|h| h.contains("type") && !h.contains("clock"))
        });
        let ram_type = type_col
            .and_then(|i| cells.get(i))
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .unwrap_or("AUTO")
            .to_string();

        let mode_col = col_map.iter().position(|h| h == "mode").or_else(|| {
            col_map
                .iter()
                .position(|h| h.contains("mode") && !h.contains("clock mode"))
        });
        let mode = mode_col
            .and_then(|i| cells.get(i))
            .map(|s| s.trim())
            .filter(|s| !s.is_empty() && *s != "--")
            .map(str::to_string);

        let m10k_col = col_map.iter().position(|h| h.contains("m10k"));
        let m10k_blocks = m10k_col
            .and_then(|i| cells.get(i))
            .and_then(|s| parse_u64_token(s))
            .unwrap_or(0);

        let mlab_col = col_map.iter().position(|h| h.contains("mlab"));
        let mlab_cells = mlab_col
            .and_then(|i| cells.get(i))
            .and_then(|s| parse_u64_token(s));

        let bits_col = col_map
            .iter()
            .position(|h| h.contains("implementation bits"))
            .or_else(|| col_map.iter().position(|h| h.contains("memory bits")))
            .or_else(|| col_map.iter().position(|h| h.contains("size")));
        let memory_bits = bits_col
            .and_then(|i| cells.get(i))
            .and_then(|s| parse_u64_token(s));

        let pa_d = col_map.iter().position(|h| h.contains("port a depth"));
        let pa_w = col_map.iter().position(|h| h.contains("port a width"));
        let pb_d = col_map.iter().position(|h| h.contains("port b depth"));
        let pb_w = col_map.iter().position(|h| h.contains("port b width"));

        entries.push(RamBlockEntry {
            name: name.to_string(),
            ram_type,
            mode,
            memory_bits,
            m10k_blocks,
            mlab_cells,
            port_a: format_port_dims(&cells, pa_d, pa_w),
            port_b: format_port_dims(&cells, pb_d, pb_w),
        });
    }

    entries
}

pub fn analyze(input: &QuartusReportInput) -> Result<QuartusReportSummary, TauError> {
    analyze_internal(input).map(|(summary, _, _)| summary)
}

fn analyze_internal(
    input: &QuartusReportInput,
) -> Result<(QuartusReportSummary, BTreeSet<String>, BTreeSet<String>), TauError> {
    let (map_path, fit_path, sta_path) = resolve_reports(input);
    if map_path.is_none() && fit_path.is_none() && sta_path.is_none() {
        return Err(TauError::e(
            ErrorCode::NotFound,
            "No Quartus report files (.map.rpt, .fit.rpt, or .sta.rpt) found.",
        ));
    }

    let mut summary = QuartusReportSummary::default();
    let mut sdc_set = BTreeSet::new();
    let mut crit_set = BTreeSet::new();
    let mut fit_rams = Vec::new();
    let mut map_rams = Vec::new();

    if let Some(ref p) = fit_path {
        let txt = read_capped_rpt(p)?;
        summary.files_parsed.push(p.to_string_lossy().into_owned());
        parse_resources(&txt, &mut summary.resources);
        fit_rams = parse_ram_summary(&txt);
        scan_warnings(&txt, &mut sdc_set, &mut crit_set);
    }
    if let Some(ref p) = map_path {
        let txt = read_capped_rpt(p)?;
        summary.files_parsed.push(p.to_string_lossy().into_owned());
        parse_resources(&txt, &mut summary.resources);
        map_rams = parse_ram_summary(&txt);
        scan_warnings(&txt, &mut sdc_set, &mut crit_set);
    }
    if let Some(ref p) = sta_path {
        let txt = read_capped_rpt(p)?;
        summary.files_parsed.push(p.to_string_lossy().into_owned());
        parse_sta_timing(&txt, &mut summary.timing);
        scan_warnings(&txt, &mut sdc_set, &mut crit_set);
    }

    let mut ram_blocks = if !fit_rams.is_empty() {
        fit_rams
    } else {
        map_rams
    };
    ram_blocks.sort_by(|a, b| {
        b.m10k_blocks
            .cmp(&a.m10k_blocks)
            .then_with(|| b.memory_bits.unwrap_or(0).cmp(&a.memory_bits.unwrap_or(0)))
            .then_with(|| a.name.cmp(&b.name))
    });

    if let Some(false) = summary.resources.pocket_device_match
        && let Some(ref dev) = summary.resources.device
    {
        summary.budget_warnings.push(format!(
            "Target device '{dev}' does not match Analogue Pocket FPGA '{POCKET_TARGET_DEVICE}'."
        ));
    }
    if let Some(pct) = summary.resources.alms_percent
        && pct >= 85.0
    {
        summary.budget_warnings.push(format!(
            "High ALM utilization ({pct}% of {POCKET_MAX_ALMS} Pocket ALMs) may cause routing congestion and timing closure failures."
        ));
    }
    if let Some(pct) = summary.resources.m10k_percent
        && pct >= 85.0
    {
        summary.budget_warnings.push(format!(
            "High M10K block utilization ({pct}% of {POCKET_MAX_M10K_BLOCKS} Pocket M10Ks)."
        ));
    }
    if let Some(ws) = summary.timing.worst_setup_slack_ns
        && ws < 0.0
    {
        summary
            .budget_warnings
            .push(format!("Negative setup slack detected ({ws:.3} ns)."));
    }
    if let Some(wh) = summary.timing.worst_hold_slack_ns
        && wh < 0.0
    {
        summary
            .budget_warnings
            .push(format!("Negative hold slack detected ({wh:.3} ns)."));
    }
    if let Some(wrec) = summary.timing.worst_recovery_slack_ns
        && wrec < 0.0
    {
        summary
            .budget_warnings
            .push(format!("Negative recovery slack detected ({wrec:.3} ns)."));
    }
    if let Some(wrem) = summary.timing.worst_removal_slack_ns
        && wrem < 0.0
    {
        summary
            .budget_warnings
            .push(format!("Negative removal slack detected ({wrem:.3} ns)."));
    }

    let max_unconstrained = input.max_unconstrained.unwrap_or(if input.summary {
        0
    } else {
        DEFAULT_MAX_UNCONSTRAINED
    });
    let max_warnings = input.max_warnings.unwrap_or(if input.summary {
        0
    } else {
        DEFAULT_MAX_WARNINGS
    });
    let max_ram_blocks = input.max_ram_blocks.unwrap_or(if input.summary {
        SUMMARY_MAX_RAM_BLOCKS
    } else {
        DEFAULT_MAX_RAM_BLOCKS
    });
    let include_clocks = input.include_clocks.unwrap_or(!input.summary);

    summary
        .timing
        .unconstrained_paths
        .truncate(max_unconstrained);
    summary.timing.unconstrained_paths_truncated =
        summary.timing.unconstrained_paths_total > summary.timing.unconstrained_paths.len();
    if !include_clocks {
        for corner in &mut summary.timing.corners {
            corner.setup_clocks.clear();
            corner.hold_clocks.clear();
            corner.fmax_clocks.clear();
        }
    }

    summary.ram_blocks_total = ram_blocks.len();
    ram_blocks.truncate(max_ram_blocks);
    summary.ram_blocks = ram_blocks;

    summary.sdc_warnings_total = sdc_set.len();
    summary.sdc_warnings = sdc_set.iter().take(max_warnings).cloned().collect();
    summary.critical_warnings_total = crit_set.len();
    summary.critical_warnings = crit_set.iter().take(max_warnings).cloned().collect();

    Ok((summary, sdc_set, crit_set))
}

fn diff_u64_resource(
    baseline: Option<u64>,
    candidate: Option<u64>,
    total: Option<u64>,
    candidate_percent: Option<f64>,
) -> ResourceDelta {
    let delta = match (baseline, candidate) {
        (Some(b), Some(c)) => Some(c as i64 - b as i64),
        _ => None,
    };
    ResourceDelta {
        baseline,
        candidate,
        delta,
        total,
        candidate_percent,
    }
}

fn round_ns(val: f64) -> f64 {
    let r = (val * 1000.0).round() / 1000.0;
    if r == 0.0 { 0.0 } else { r }
}

fn diff_slack(baseline_ns: Option<f64>, candidate_ns: Option<f64>) -> SlackDelta {
    let delta_ns = match (baseline_ns, candidate_ns) {
        (Some(b), Some(c)) => Some(round_ns(c - b)),
        _ => None,
    };
    let regressed = match (baseline_ns, candidate_ns) {
        (Some(b), Some(c)) => c < b - 1e-9 || (c < 0.0 && b >= 0.0),
        (None, Some(c)) => c < 0.0,
        _ => false,
    };
    SlackDelta {
        baseline_ns,
        candidate_ns,
        delta_ns,
        regressed,
    }
}

fn diff_count(base: usize, cand: usize) -> i64 {
    cand as i64 - base as i64
}

fn fmt_signed_i64(v: i64) -> String {
    if v >= 0 {
        format!("+{v}")
    } else {
        v.to_string()
    }
}

fn fmt_signed_ns(v: f64) -> String {
    if v >= 0.0 {
        format!("+{v:.3} ns")
    } else {
        format!("{v:.3} ns")
    }
}

pub fn compare(input: &QuartusCompareInput) -> Result<QuartusCompareSummary, TauError> {
    let mut base_in = input.baseline.clone();
    base_in.summary = false;
    base_in.max_unconstrained = Some(0);
    base_in.max_warnings = Some(usize::MAX);
    base_in.max_ram_blocks = Some(usize::MAX);
    base_in.include_clocks = Some(false);

    let mut cand_in = input.candidate.clone();
    cand_in.summary = false;
    cand_in.max_unconstrained = Some(0);
    cand_in.max_warnings = Some(usize::MAX);
    cand_in.max_ram_blocks = Some(usize::MAX);
    cand_in.include_clocks = Some(false);

    let (base, base_sdc, base_crit) = analyze_internal(&base_in)?;
    let (cand, cand_sdc, cand_crit) = analyze_internal(&cand_in)?;

    let br = &base.resources;
    let cr = &cand.resources;
    let resources = ResourceCompare {
        baseline_device: br.device.clone(),
        candidate_device: cr.device.clone(),
        device_changed: br.device != cr.device,
        alms: diff_u64_resource(
            br.alms_used,
            cr.alms_used,
            cr.alms_total.or(br.alms_total),
            cr.alms_percent,
        ),
        registers: diff_u64_resource(br.registers_used, cr.registers_used, None, None),
        m10k: diff_u64_resource(
            br.m10k_used,
            cr.m10k_used,
            cr.m10k_total.or(br.m10k_total),
            cr.m10k_percent,
        ),
        mem_bits: diff_u64_resource(
            br.mem_bits_used,
            cr.mem_bits_used,
            cr.mem_bits_total.or(br.mem_bits_total),
            None,
        ),
        mlab_bits: diff_u64_resource(br.mlab_bits_used, cr.mlab_bits_used, None, None),
        dsp: diff_u64_resource(
            br.dsp_used,
            cr.dsp_used,
            cr.dsp_total.or(br.dsp_total),
            None,
        ),
        plls: diff_u64_resource(
            br.plls_used,
            cr.plls_used,
            cr.plls_total.or(br.plls_total),
            None,
        ),
        pins: diff_u64_resource(
            br.pins_used,
            cr.pins_used,
            cr.pins_total.or(br.pins_total),
            None,
        ),
    };

    let mut corner_names: Vec<String> = Vec::new();
    for c in &cand.timing.corners {
        if !corner_names.contains(&c.corner) {
            corner_names.push(c.corner.clone());
        }
    }
    for b in &base.timing.corners {
        if !corner_names.contains(&b.corner) {
            corner_names.push(b.corner.clone());
        }
    }
    let corners: Vec<CornerDelta> = corner_names
        .into_iter()
        .map(|name| {
            let bc = base.timing.corners.iter().find(|c| c.corner == name);
            let cc = cand.timing.corners.iter().find(|c| c.corner == name);
            CornerDelta {
                corner: name,
                setup: diff_slack(
                    bc.and_then(|c| c.setup_worst_ns),
                    cc.and_then(|c| c.setup_worst_ns),
                ),
                hold: diff_slack(
                    bc.and_then(|c| c.hold_worst_ns),
                    cc.and_then(|c| c.hold_worst_ns),
                ),
                recovery: diff_slack(
                    bc.and_then(|c| c.recovery_worst_ns),
                    cc.and_then(|c| c.recovery_worst_ns),
                ),
                removal: diff_slack(
                    bc.and_then(|c| c.removal_worst_ns),
                    cc.and_then(|c| c.removal_worst_ns),
                ),
            }
        })
        .collect();

    let timing = TimingCompare {
        baseline_timing_met: base.timing.timing_met,
        candidate_timing_met: cand.timing.timing_met,
        worst_setup: diff_slack(
            base.timing.worst_setup_slack_ns,
            cand.timing.worst_setup_slack_ns,
        ),
        worst_hold: diff_slack(
            base.timing.worst_hold_slack_ns,
            cand.timing.worst_hold_slack_ns,
        ),
        worst_recovery: diff_slack(
            base.timing.worst_recovery_slack_ns,
            cand.timing.worst_recovery_slack_ns,
        ),
        worst_removal: diff_slack(
            base.timing.worst_removal_slack_ns,
            cand.timing.worst_removal_slack_ns,
        ),
        unconstrained_paths_baseline: base.timing.unconstrained_paths_total,
        unconstrained_paths_candidate: cand.timing.unconstrained_paths_total,
        unconstrained_paths_delta: diff_count(
            base.timing.unconstrained_paths_total,
            cand.timing.unconstrained_paths_total,
        ),
        corners,
    };

    let mut base_ram_map: BTreeMap<&str, &RamBlockEntry> = BTreeMap::new();
    for entry in &base.ram_blocks {
        base_ram_map.insert(entry.name.as_str(), entry);
    }
    let mut cand_ram_map: BTreeMap<&str, &RamBlockEntry> = BTreeMap::new();
    for entry in &cand.ram_blocks {
        cand_ram_map.insert(entry.name.as_str(), entry);
    }
    let all_ram_names: BTreeSet<&str> = base_ram_map
        .keys()
        .chain(cand_ram_map.keys())
        .copied()
        .collect();

    let mut added_count = 0usize;
    let mut removed_count = 0usize;
    let mut changed_count = 0usize;
    let mut unchanged_count = 0usize;
    let mut net_m10k_delta = 0i64;
    let mut net_memory_bits_delta = 0i64;
    let mut ram_entries: Vec<RamDiffEntry> = Vec::new();

    for name in all_ram_names {
        let b = base_ram_map.get(name).copied();
        let c = cand_ram_map.get(name).copied();
        let (status, delta_m10k, delta_memory_bits) = match (b, c) {
            (None, Some(ce)) => {
                added_count += 1;
                (
                    "added",
                    ce.m10k_blocks as i64,
                    ce.memory_bits.map(|v| v as i64),
                )
            }
            (Some(be), None) => {
                removed_count += 1;
                (
                    "removed",
                    -(be.m10k_blocks as i64),
                    be.memory_bits.map(|v| -(v as i64)),
                )
            }
            (Some(be), Some(ce)) => {
                let dm = ce.m10k_blocks as i64 - be.m10k_blocks as i64;
                let db = match (be.memory_bits, ce.memory_bits) {
                    (Some(bb), Some(cb)) => Some(cb as i64 - bb as i64),
                    (None, Some(cb)) => Some(cb as i64),
                    (Some(bb), None) => Some(-(bb as i64)),
                    (None, None) => None,
                };
                if dm != 0 || db.unwrap_or(0) != 0 || be.ram_type != ce.ram_type {
                    changed_count += 1;
                    ("changed", dm, db)
                } else {
                    unchanged_count += 1;
                    ("unchanged", 0, Some(0))
                }
            }
            (None, None) => continue,
        };
        net_m10k_delta += delta_m10k;
        if let Some(db) = delta_memory_bits {
            net_memory_bits_delta += db;
        }
        if status == "unchanged" && !input.include_unchanged_rams {
            continue;
        }
        ram_entries.push(RamDiffEntry {
            name: name.to_string(),
            status: status.to_string(),
            baseline_type: b.map(|e| e.ram_type.clone()),
            candidate_type: c.map(|e| e.ram_type.clone()),
            baseline_m10k: b.map(|e| e.m10k_blocks),
            candidate_m10k: c.map(|e| e.m10k_blocks),
            delta_m10k,
            baseline_memory_bits: b.and_then(|e| e.memory_bits),
            candidate_memory_bits: c.and_then(|e| e.memory_bits),
            delta_memory_bits,
        });
    }

    ram_entries.sort_by(|a, b| {
        b.delta_m10k
            .unsigned_abs()
            .cmp(&a.delta_m10k.unsigned_abs())
            .then_with(|| {
                b.delta_memory_bits
                    .unwrap_or(0)
                    .unsigned_abs()
                    .cmp(&a.delta_memory_bits.unwrap_or(0).unsigned_abs())
            })
            .then_with(|| a.name.cmp(&b.name))
    });

    let entries_total = ram_entries.len();
    let max_ram_diffs = input.max_ram_diffs.unwrap_or(DEFAULT_MAX_RAM_DIFFS);
    ram_entries.truncate(max_ram_diffs);
    let entries_truncated = entries_total > ram_entries.len();

    let ram_diffs = RamCompare {
        added_count,
        removed_count,
        changed_count,
        unchanged_count,
        net_m10k_delta,
        net_memory_bits_delta,
        entries: ram_entries,
        entries_total,
        entries_truncated,
    };

    let new_critical_warnings: Vec<String> =
        cand_crit.difference(&base_crit).take(20).cloned().collect();
    let resolved_critical_warnings_count = base_crit.difference(&cand_crit).count();
    let new_sdc_warnings: Vec<String> = cand_sdc.difference(&base_sdc).take(20).cloned().collect();
    let resolved_sdc_warnings_count = base_sdc.difference(&cand_sdc).count();

    let warnings = WarningCompare {
        critical_baseline: base_crit.len(),
        critical_candidate: cand_crit.len(),
        critical_delta: diff_count(base_crit.len(), cand_crit.len()),
        sdc_baseline: base_sdc.len(),
        sdc_candidate: cand_sdc.len(),
        sdc_delta: diff_count(base_sdc.len(), cand_sdc.len()),
        new_critical_warnings,
        resolved_critical_warnings_count,
        new_sdc_warnings,
        resolved_sdc_warnings_count,
    };

    let mut highlights = Vec::new();
    if let (Some(b), Some(c), Some(d)) = (
        resources.m10k.baseline,
        resources.m10k.candidate,
        resources.m10k.delta,
    ) {
        let total = resources.m10k.total.unwrap_or(POCKET_MAX_M10K_BLOCKS);
        highlights.push(format!(
            "M10K: {} ({b} -> {c} / {total})",
            fmt_signed_i64(d)
        ));
    }
    if let (Some(b), Some(c), Some(d)) = (
        resources.alms.baseline,
        resources.alms.candidate,
        resources.alms.delta,
    ) {
        let total = resources.alms.total.unwrap_or(POCKET_MAX_ALMS);
        highlights.push(format!(
            "ALMs: {} ({b} -> {c} / {total})",
            fmt_signed_i64(d)
        ));
    }
    if let (Some(b), Some(c), Some(d)) = (
        resources.dsp.baseline,
        resources.dsp.candidate,
        resources.dsp.delta,
    ) && d != 0
    {
        let total = resources.dsp.total.unwrap_or(POCKET_MAX_DSP);
        highlights.push(format!("DSP: {} ({b} -> {c} / {total})", fmt_signed_i64(d)));
    }
    if let (Some(b), Some(c), Some(d)) = (
        timing.worst_setup.baseline_ns,
        timing.worst_setup.candidate_ns,
        timing.worst_setup.delta_ns,
    ) {
        highlights.push(format!(
            "Worst setup slack: {} ({b:.3} -> {c:.3} ns)",
            fmt_signed_ns(d)
        ));
    }
    if let (Some(b), Some(c), Some(d)) = (
        timing.worst_hold.baseline_ns,
        timing.worst_hold.candidate_ns,
        timing.worst_hold.delta_ns,
    ) && (d != 0.0 || c < 0.0)
    {
        highlights.push(format!(
            "Worst hold slack: {} ({b:.3} -> {c:.3} ns)",
            fmt_signed_ns(d)
        ));
    }
    if timing.baseline_timing_met != timing.candidate_timing_met {
        highlights.push(format!(
            "Timing closure changed: {} -> {}",
            if timing.baseline_timing_met {
                "MET"
            } else {
                "FAILED"
            },
            if timing.candidate_timing_met {
                "MET"
            } else {
                "FAILED"
            }
        ));
    }
    if added_count > 0 || removed_count > 0 || changed_count > 0 {
        let mut msg = format!(
            "RAM changes: +{added_count} added, {removed_count} removed, {changed_count} changed"
        );
        if let Some(top) = ram_diffs.entries.first() {
            msg.push_str(&format!(
                " (top: {} {} M10K)",
                top.name,
                fmt_signed_i64(top.delta_m10k)
            ));
        }
        highlights.push(msg);
    }

    Ok(QuartusCompareSummary {
        baseline_files: base.files_parsed,
        candidate_files: cand.files_parsed,
        resources,
        timing,
        ram_diffs,
        warnings,
        highlights,
    })
}
