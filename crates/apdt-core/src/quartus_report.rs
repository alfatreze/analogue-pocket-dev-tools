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
const SUMMARY_MAX_RAM_BLOCKS: usize = 0;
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
    /// Compact summary mode (sets unconstrained=0, warnings=0, clocks=false, ram_blocks=0).
    pub summary: bool,
    pub max_unconstrained: Option<usize>,
    pub max_warnings: Option<usize>,
    pub max_ram_blocks: Option<usize>,
    pub include_clocks: Option<bool>,
    pub include_ram_warnings: Option<bool>,
    pub include_all_ram_warnings: Option<bool>,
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
    pub worst_setup_corner: Option<String>,
    pub worst_setup_clock: Option<String>,
    pub worst_hold_slack_ns: Option<f64>,
    pub worst_hold_corner: Option<String>,
    pub worst_hold_clock: Option<String>,
    pub worst_recovery_slack_ns: Option<f64>,
    pub worst_recovery_corner: Option<String>,
    pub worst_removal_slack_ns: Option<f64>,
    pub worst_removal_corner: Option<String>,
    pub unconstrained_paths: Vec<String>,
    pub unconstrained_paths_total: usize,
    pub unconstrained_paths_truncated: bool,
    pub corners: Vec<CornerTiming>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct WarningGroup {
    pub message_id: String,
    pub count: usize,
    pub sample: String,
    pub examples: Vec<String>,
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
    pub ram_warnings: Vec<String>,
    pub ram_warnings_total: usize,
    pub ram_warning_groups: Vec<WarningGroup>,
    pub ram_noise_suppressed: usize,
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
    pub candidate_worst_setup_corner: Option<String>,
    pub worst_hold: SlackDelta,
    pub candidate_worst_hold_corner: Option<String>,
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
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Option::is_none"))]
    pub baseline_name: Option<String>,
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Option::is_none"))]
    pub candidate_name: Option<String>,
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
    #[cfg_attr(feature = "serde", serde(default))]
    pub renamed_count: usize,
    pub unchanged_count: usize,
    pub net_m10k_delta: i64,
    #[cfg_attr(feature = "serde", serde(default))]
    pub added_m10k_delta: i64,
    #[cfg_attr(feature = "serde", serde(default))]
    pub removed_m10k_delta: i64,
    #[cfg_attr(feature = "serde", serde(default))]
    pub changed_m10k_delta: i64,
    #[cfg_attr(feature = "serde", serde(default))]
    pub renamed_m10k_delta: i64,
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
    pub ram_warnings_baseline: usize,
    pub ram_warnings_candidate: usize,
    pub ram_warnings_delta: i64,
    pub new_critical_warnings: Vec<String>,
    pub resolved_critical_warnings_count: usize,
    pub new_sdc_warnings: Vec<String>,
    pub resolved_sdc_warnings_count: usize,
    pub new_ram_warnings: Vec<String>,
    pub resolved_ram_warnings_count: usize,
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
                        if timing.worst_setup_slack_ns.is_none_or(|cur| slack < cur) {
                            timing.worst_setup_slack_ns = Some(slack);
                            timing.worst_setup_corner = Some(corner.corner.clone());
                            if !clock_name.is_empty() {
                                timing.worst_setup_clock = Some(clock_name.clone());
                            }
                        }
                        corner.setup_clocks.push(ClockSlack {
                            clock: clock_name,
                            slack_ns: slack,
                            tns_ns: tns,
                        });
                    }
                    StaSectionKind::Hold => {
                        corner.hold_worst_ns = min_opt(corner.hold_worst_ns, slack);
                        if let Some(t) = tns {
                            corner.hold_tns_ns = min_opt(corner.hold_tns_ns, t);
                        }
                        if timing.worst_hold_slack_ns.is_none_or(|cur| slack < cur) {
                            timing.worst_hold_slack_ns = Some(slack);
                            timing.worst_hold_corner = Some(corner.corner.clone());
                            if !clock_name.is_empty() {
                                timing.worst_hold_clock = Some(clock_name.clone());
                            }
                        }
                        corner.hold_clocks.push(ClockSlack {
                            clock: clock_name,
                            slack_ns: slack,
                            tns_ns: tns,
                        });
                    }
                    StaSectionKind::Recovery => {
                        corner.recovery_worst_ns = min_opt(corner.recovery_worst_ns, slack);
                        if timing.worst_recovery_slack_ns.is_none_or(|cur| slack < cur) {
                            timing.worst_recovery_slack_ns = Some(slack);
                            timing.worst_recovery_corner = Some(corner.corner.clone());
                        }
                    }
                    StaSectionKind::Removal => {
                        corner.removal_worst_ns = min_opt(corner.removal_worst_ns, slack);
                        if timing.worst_removal_slack_ns.is_none_or(|cur| slack < cur) {
                            timing.worst_removal_slack_ns = Some(slack);
                            timing.worst_removal_corner = Some(corner.corner.clone());
                        }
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RamLineKind {
    None,
    Actionable,
    Noise,
}

fn classify_ram_warning_line(lower: &str) -> RamLineKind {
    // Benign Quartus Info messages ("Inferred altsyncram megafunction ...", 276027/276029/276031)
    // report normal RAM inference and should not inflate warning counts unless --all-ram-warnings is set.
    let is_info = lower.starts_with("info (")
        || lower.contains("info (276027)")
        || lower.contains("info (276029)")
        || lower.contains("info (276031)");
    if is_info
        && lower.contains("inferred ")
        && !lower.contains("uninferred")
        && !lower.contains("not inferred")
        && !lower.contains("cannot")
        && !lower.contains("could not")
        && !lower.contains("unsupported")
        && !lower.contains("failed")
    {
        return RamLineKind::Noise;
    }

    if lower.contains("warning (276") || lower.contains("critical warning (276") {
        return RamLineKind::Actionable;
    }

    if lower.contains("info (276") {
        let is_actionable_info = lower.contains("276014")
            || lower.contains("276009")
            || lower.contains("276007")
            || lower.contains("276008")
            || lower.contains("276006")
            || lower.contains("276010")
            || lower.contains("276011")
            || lower.contains("276012")
            || lower.contains("276015")
            || lower.contains("276016")
            || lower.contains("276017")
            || lower.contains("uninferred")
            || lower.contains("not inferred")
            || lower.contains("cannot")
            || lower.contains("could not")
            || lower.contains("unsupported")
            || lower.contains("convert")
            || lower.contains("register")
            || lower.contains("mlab")
            || lower.contains("bypass")
            || lower.contains("pass-through")
            || lower.contains("read-during-write")
            || lower.contains("asynchronous")
            || lower.contains("synchronous clear");
        return if is_actionable_info {
            RamLineKind::Actionable
        } else {
            RamLineKind::Noise
        };
    }

    let is_warn = lower.starts_with("warning (") || lower.starts_with("critical warning (");
    let mentions_ram = lower.contains("mlab")
        || lower.contains("m10k")
        || lower.contains("ramstyle")
        || lower.contains("ram_style")
        || lower.contains("uninferred")
        || lower.contains("inferred ram")
        || lower.contains("altsyncram")
        || lower.contains("altdpram")
        || lower.contains("memory block")
        || lower.contains("cannot be implemented in ram")
        || lower.contains("cannot be converted to ram")
        || lower.contains("ram ");
    if !is_warn {
        return RamLineKind::None;
    }
    if lower.contains("synthesized away") && (mentions_ram || lower.contains("node")) {
        return RamLineKind::Noise;
    }
    if mentions_ram && !lower.contains("synthesized away") {
        RamLineKind::Actionable
    } else {
        RamLineKind::None
    }
}

fn scan_warnings(
    text: &str,
    sdc_set: &mut BTreeSet<String>,
    crit_set: &mut BTreeSet<String>,
    ram_warn_set: Option<&mut BTreeSet<String>>,
    ram_noise_set: Option<&mut BTreeSet<String>>,
) {
    let mut ram_warn_set = ram_warn_set;
    let mut ram_noise_set = ram_noise_set;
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
        match classify_ram_warning_line(&lower) {
            RamLineKind::Actionable => {
                if let Some(ref mut set) = ram_warn_set {
                    set.insert(t.to_string());
                }
            }
            RamLineKind::Noise => {
                if let Some(ref mut set) = ram_noise_set {
                    set.insert(t.to_string());
                }
            }
            RamLineKind::None => {}
        }
    }
}

fn extract_message_id(line: &str) -> String {
    let trimmed = line.trim();
    if let Some(open) = trimmed.find('(')
        && let Some(rel_close) = trimmed[open..].find(')')
    {
        let code = trimmed[open + 1..open + rel_close].trim();
        if !code.is_empty() && code.chars().all(|c| c.is_ascii_digit()) {
            return trimmed[..=open + rel_close].to_string();
        }
    }
    "Other".to_string()
}

fn warning_group_priority(message_id: &str) -> u8 {
    let lower = message_id.to_ascii_lowercase();
    if lower.contains("(276014)") {
        0
    } else if lower.contains("(276009)")
        || lower.contains("(276007)")
        || lower.contains("(276008)")
        || lower.contains("(276006)")
        || lower.contains("(276010)")
        || lower.contains("(276011)")
        || lower.contains("(276012)")
    {
        1
    } else if (lower.contains("warning (276")
        || lower.contains("info (276")
        || lower.contains("critical warning (276"))
        && !lower.contains("(276027)")
        && !lower.contains("(276029)")
        && !lower.contains("(276031)")
    {
        2
    } else if lower.starts_with("critical warning") {
        3
    } else if lower.contains("(276027)")
        || lower.contains("(276029)")
        || lower.contains("(276031)")
        || lower.starts_with("info (")
    {
        5
    } else if lower.contains("14284") || lower.contains("14320") {
        6
    } else {
        4
    }
}

fn group_ram_warnings(lines: &BTreeSet<String>, expand_all: bool) -> Vec<WarningGroup> {
    let mut buckets: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for line in lines {
        buckets
            .entry(extract_message_id(line))
            .or_default()
            .push(line.clone());
    }
    let mut groups: Vec<WarningGroup> = buckets
        .into_iter()
        .map(|(message_id, all)| {
            let count = all.len();
            let sample = all.first().cloned().unwrap_or_default();
            let examples = if expand_all {
                all
            } else {
                all.into_iter().take(10).collect()
            };
            WarningGroup {
                message_id,
                count,
                sample,
                examples,
            }
        })
        .collect();
    groups.sort_by(|a, b| {
        warning_group_priority(&a.message_id)
            .cmp(&warning_group_priority(&b.message_id))
            .then_with(|| b.count.cmp(&a.count))
            .then_with(|| a.message_id.cmp(&b.message_id))
    });
    groups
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
    analyze_internal(input).map(|parts| parts.summary)
}

struct AnalyzedReports {
    summary: QuartusReportSummary,
    sdc_set: BTreeSet<String>,
    crit_set: BTreeSet<String>,
    ram_warn_set: BTreeSet<String>,
}

fn format_corner_clock(corner: Option<&str>, clock: Option<&str>) -> String {
    match (corner, clock) {
        (Some(cn), Some(clk)) => format!(" in {cn} (clock '{clk}')"),
        (Some(cn), None) => format!(" in {cn}"),
        (None, Some(clk)) => format!(" (clock '{clk}')"),
        (None, None) => String::new(),
    }
}

fn analyze_internal(input: &QuartusReportInput) -> Result<AnalyzedReports, TauError> {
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
    let mut ram_warn_set = BTreeSet::new();
    let mut ram_noise_set = BTreeSet::new();
    let mut fit_rams = Vec::new();
    let mut map_rams = Vec::new();

    if let Some(ref p) = fit_path {
        let txt = read_capped_rpt(p)?;
        summary.files_parsed.push(p.to_string_lossy().into_owned());
        parse_resources(&txt, &mut summary.resources);
        fit_rams = parse_ram_summary(&txt);
        scan_warnings(
            &txt,
            &mut sdc_set,
            &mut crit_set,
            Some(&mut ram_warn_set),
            Some(&mut ram_noise_set),
        );
    }
    if let Some(ref p) = map_path {
        let txt = read_capped_rpt(p)?;
        summary.files_parsed.push(p.to_string_lossy().into_owned());
        parse_resources(&txt, &mut summary.resources);
        map_rams = parse_ram_summary(&txt);
        scan_warnings(
            &txt,
            &mut sdc_set,
            &mut crit_set,
            Some(&mut ram_warn_set),
            Some(&mut ram_noise_set),
        );
    }
    if let Some(ref p) = sta_path {
        let txt = read_capped_rpt(p)?;
        summary.files_parsed.push(p.to_string_lossy().into_owned());
        parse_sta_timing(&txt, &mut summary.timing);
        scan_warnings(&txt, &mut sdc_set, &mut crit_set, None, None);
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
        let where_str = format_corner_clock(
            summary.timing.worst_setup_corner.as_deref(),
            summary.timing.worst_setup_clock.as_deref(),
        );
        summary.budget_warnings.push(format!(
            "Negative setup slack detected ({ws:.3} ns){where_str}."
        ));
    }
    if let Some(wh) = summary.timing.worst_hold_slack_ns
        && wh < 0.0
    {
        let where_str = format_corner_clock(
            summary.timing.worst_hold_corner.as_deref(),
            summary.timing.worst_hold_clock.as_deref(),
        );
        summary.budget_warnings.push(format!(
            "Negative hold slack detected ({wh:.3} ns){where_str}."
        ));
    }
    if let Some(wrec) = summary.timing.worst_recovery_slack_ns
        && wrec < 0.0
    {
        let where_str = format_corner_clock(summary.timing.worst_recovery_corner.as_deref(), None);
        summary.budget_warnings.push(format!(
            "Negative recovery slack detected ({wrec:.3} ns){where_str}."
        ));
    }
    if let Some(wrem) = summary.timing.worst_removal_slack_ns
        && wrem < 0.0
    {
        let where_str = format_corner_clock(summary.timing.worst_removal_corner.as_deref(), None);
        summary.budget_warnings.push(format!(
            "Negative removal slack detected ({wrem:.3} ns){where_str}."
        ));
    }
    if !ram_warn_set.is_empty() {
        summary.budget_warnings.push(format!(
            "{} RAM/MLAB inference message(s) found in map/fit reports (inspect ram_warnings).",
            ram_warn_set.len()
        ));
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
    let include_all_ram = input.include_all_ram_warnings.unwrap_or(false);
    if include_all_ram {
        ram_warn_set.extend(ram_noise_set.iter().cloned());
        summary.ram_noise_suppressed = 0;
    } else {
        summary.ram_noise_suppressed = ram_noise_set.len();
    }

    let ram_warn_cap = if include_all_ram {
        usize::MAX
    } else {
        match input.include_ram_warnings {
            Some(true) => input
                .max_warnings
                .unwrap_or(DEFAULT_MAX_WARNINGS)
                .max(DEFAULT_MAX_WARNINGS),
            Some(false) => 0,
            None => max_warnings,
        }
    };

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
    summary.ram_warnings_total = ram_warn_set.len();
    let grouped = group_ram_warnings(&ram_warn_set, include_all_ram);
    let mut flat_ram_warns: Vec<String> = Vec::new();
    for g in &grouped {
        for ex in &g.examples {
            if flat_ram_warns.len() >= ram_warn_cap {
                break;
            }
            flat_ram_warns.push(ex.clone());
        }
        if flat_ram_warns.len() >= ram_warn_cap {
            break;
        }
    }
    summary.ram_warnings = flat_ram_warns;
    summary.ram_warning_groups = if ram_warn_cap > 0 {
        grouped
    } else {
        Vec::new()
    };

    Ok(AnalyzedReports {
        summary,
        sdc_set,
        crit_set,
        ram_warn_set,
    })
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

const MEGAFUNCTION_BASES: &[&str] = &[
    "altsyncram",
    "altdpram",
    "scfifo",
    "dcfifo",
    "a_dpfifo",
    "a_fefifo",
    "dpram",
    "altshift_taps",
    "shift_taps",
    "lpm_ram_dq",
    "lpm_ram_dp",
    "lpm_rom",
    "lpm_fifo",
    "ram_block",
];

fn is_preserved_ram_suffix(suffix: &str) -> bool {
    matches!(
        suffix.to_ascii_lowercase().as_str(),
        "component"
            | "auto"
            | "inst"
            | "wrapper"
            | "ram"
            | "rom"
            | "fifo"
            | "top"
            | "rtl"
            | "bypass"
            | "generated"
    )
}

fn strip_megafunction_hashes_in_segment(seg: &str) -> String {
    let bytes = seg.as_bytes();
    let lower = seg.to_ascii_lowercase();
    let lbytes = lower.as_bytes();
    let mut out = String::with_capacity(seg.len());
    let mut i = 0;
    while i < bytes.len() {
        let mut matched_len = 0usize;
        let mut prefix_len = 0usize;
        for base in MEGAFUNCTION_BASES {
            let bl = base.len();
            let prev_ok =
                base.starts_with("alt") || i == 0 || !bytes[i - 1].is_ascii_alphanumeric();
            if !prev_ok || i + bl >= lbytes.len() || &lbytes[i..i + bl] != base.as_bytes() {
                continue;
            }
            if lbytes[i + bl] == b'_' {
                let rest_start = i + bl + 1;
                let mut end = rest_start;
                while end < bytes.len()
                    && (bytes[end].is_ascii_alphanumeric() || bytes[end] == b'$')
                {
                    end += 1;
                }
                let suffix = &seg[rest_start..end];
                if (2..=16).contains(&suffix.len()) && !is_preserved_ram_suffix(suffix) {
                    prefix_len = bl;
                    matched_len = end - i;
                    break;
                }
            } else if bytes[i + bl].is_ascii_digit() {
                // Strip trailing Quartus sequential numbering on inferred megafunction instances
                // (`altsyncram1`, `altsyncram12`) and M10K primitive indices (`ram_block3a0`).
                let mut end = i + bl;
                while end < bytes.len() && bytes[end].is_ascii_digit() {
                    end += 1;
                }
                if *base == "ram_block"
                    && end < bytes.len()
                    && (bytes[end] == b'a' || bytes[end] == b'b')
                    && end + 1 < bytes.len()
                    && bytes[end + 1].is_ascii_digit()
                {
                    end += 1;
                    while end < bytes.len() && bytes[end].is_ascii_digit() {
                        end += 1;
                    }
                }
                if end == bytes.len() || !bytes[end].is_ascii_alphanumeric() {
                    prefix_len = bl;
                    matched_len = end - i;
                    break;
                }
            }
        }
        if matched_len > 0 {
            out.push_str(&seg[i..i + prefix_len]);
            i += matched_len;
        } else {
            let ch = seg[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

fn strip_megafunction_hash(entity: &str) -> String {
    if let Some((base, suffix)) = entity.rsplit_once('_')
        && (2..=16).contains(&suffix.len())
        && suffix.chars().all(|c| c.is_ascii_alphanumeric())
        && !is_preserved_ram_suffix(suffix)
    {
        return base.to_string();
    }
    entity.to_string()
}

fn strip_instance_hash(inst: &str) -> &str {
    let mut s = inst;
    if let Some((head, tail)) = s.rsplit_once('~')
        && !tail.is_empty()
        && tail.chars().all(|c| c.is_ascii_digit())
    {
        s = head;
    }
    if let Some((head, tail)) = s.rsplit_once('_')
        && (6..=16).contains(&tail.len())
        && tail.chars().all(|c| c.is_ascii_hexdigit())
        && tail.chars().any(|c| c.is_ascii_digit())
        && tail.chars().any(|c| matches!(c, 'a'..='f' | 'A'..='F'))
    {
        return head;
    }
    s
}

/// Normalizes a Quartus Fitter RAM hierarchical name by stripping transient
/// auto-generated megafunction hashes (including letter-only suffixes like
/// `altsyncram_ukbm` or embedded `_altsyncram_xxxx`), fitter `~<n>` duplicate
/// suffixes, and long mixed-hex hash suffixes while preserving RTL names like
/// `d1_1_RAM_rtl_0` and `altsyncram_component`.
pub fn normalize_ram_name(raw: &str) -> String {
    raw.split('|')
        .map(|seg| {
            let cleaned_seg = strip_megafunction_hashes_in_segment(seg);
            if let Some((entity, inst)) = cleaned_seg.split_once(':') {
                let clean_entity = if inst.eq_ignore_ascii_case("auto_generated") {
                    strip_megafunction_hash(entity)
                } else {
                    entity.to_string()
                };
                format!("{clean_entity}:{}", strip_instance_hash(inst))
            } else {
                strip_instance_hash(&cleaned_seg).to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("|")
}

fn is_ram_boilerplate_segment(seg: &str) -> bool {
    let lower = seg.trim().to_ascii_lowercase();
    lower.is_empty()
        || matches!(
            lower.as_str(),
            "auto_generated"
                | "altsyncram"
                | "altsyncram_component"
                | "altdpram"
                | "ram_block"
                | "scfifo"
                | "dcfifo"
                | "a_dpfifo"
                | "a_fefifo"
                | "shift_taps"
                | "altshift_taps"
                | "dpram"
                | "lpm_ram_dq"
                | "lpm_ram_dp"
                | "lpm_rom"
                | "lpm_fifo"
        )
}

fn ram_instance_segments(raw: &str) -> Vec<String> {
    let norm = normalize_ram_name(raw);
    norm.split('|')
        .filter_map(|seg| {
            let core = seg.split_once(':').map_or(seg, |(_, inst)| inst).trim();
            let stripped = core
                .strip_suffix("_altsyncram")
                .or_else(|| core.strip_suffix("_altdpram"))
                .unwrap_or(core);
            if is_ram_boilerplate_segment(stripped) {
                None
            } else {
                Some(stripped.to_string())
            }
        })
        .collect()
}

fn ram_instance_path(raw: &str) -> String {
    ram_instance_segments(raw).join("|")
}

fn ram_leaf_name(raw: &str) -> String {
    ram_instance_segments(raw)
        .into_iter()
        .last()
        .unwrap_or_default()
}

fn stem_segment(seg: &str) -> String {
    seg.split('_')
        .filter_map(|tok| {
            let trimmed = tok.trim();
            if trimmed.is_empty() || trimmed.chars().all(|c| c.is_ascii_digit()) {
                return None;
            }
            let stemmed = trimmed.trim_end_matches(|c: char| c.is_ascii_digit());
            if stemmed.is_empty() {
                None
            } else {
                Some(stemmed.to_string())
            }
        })
        .collect::<Vec<_>>()
        .join("_")
}

fn ram_stemmed_segments(raw: &str) -> Vec<String> {
    ram_instance_segments(raw)
        .into_iter()
        .map(|s| stem_segment(&s))
        .filter(|s| !s.is_empty())
        .collect()
}

fn ram_stemmed_path(raw: &str) -> String {
    ram_stemmed_segments(raw).join("|")
}

fn ram_stemmed_tail(raw: &str) -> String {
    let segs = ram_stemmed_segments(raw);
    let start = segs.len().saturating_sub(2);
    segs[start..].join("|")
}

fn ram_has_signature(e: &RamBlockEntry) -> bool {
    e.port_a.is_some() || e.port_b.is_some() || e.memory_bits.is_some()
}

fn format_rename_display(be: &RamBlockEntry, ce: &RamBlockEntry) -> String {
    let lb = ram_leaf_name(&be.name);
    let lc = ram_leaf_name(&ce.name);
    if !lb.is_empty() && !lc.is_empty() && lb != lc {
        format!("{lb} -> {lc}")
    } else {
        format!(
            "{} -> {}",
            normalize_ram_name(&be.name),
            normalize_ram_name(&ce.name)
        )
    }
}

fn ram_exact_sig_match(be: &RamBlockEntry, ce: &RamBlockEntry) -> bool {
    ce.ram_type == be.ram_type
        && ce.m10k_blocks == be.m10k_blocks
        && ce.memory_bits == be.memory_bits
        && ce.port_a == be.port_a
        && ce.port_b == be.port_b
}

fn ram_shape_match(be: &RamBlockEntry, ce: &RamBlockEntry) -> bool {
    if ce.ram_type != be.ram_type {
        return false;
    }
    if (be.port_a.is_some() || be.port_b.is_some()) && (ce.port_a.is_some() || ce.port_b.is_some())
    {
        ce.port_a == be.port_a && ce.port_b == be.port_b
    } else if be.memory_bits.is_some() && ce.memory_bits.is_some() {
        ce.memory_bits == be.memory_bits
    } else {
        false
    }
}

type RamMatch<'a> = (String, Option<&'a RamBlockEntry>, Option<&'a RamBlockEntry>);

fn match_ram_buckets<'a, F>(
    rem_base: Vec<&'a RamBlockEntry>,
    rem_cand: Vec<&'a RamBlockEntry>,
    require_shape_match: bool,
    key_fn: F,
) -> (
    Vec<RamMatch<'a>>,
    Vec<&'a RamBlockEntry>,
    Vec<&'a RamBlockEntry>,
)
where
    F: Fn(&RamBlockEntry) -> Option<String>,
{
    let mut base_groups: BTreeMap<String, Vec<&RamBlockEntry>> = BTreeMap::new();
    let mut cand_groups: BTreeMap<String, Vec<&RamBlockEntry>> = BTreeMap::new();
    let mut out_rem_base: Vec<&RamBlockEntry> = Vec::new();
    let mut out_rem_cand: Vec<&RamBlockEntry> = Vec::new();

    for entry in rem_base {
        match key_fn(entry).filter(|s| !s.is_empty()) {
            Some(k) => base_groups.entry(k).or_default().push(entry),
            None => out_rem_base.push(entry),
        }
    }
    for entry in rem_cand {
        match key_fn(entry).filter(|s| !s.is_empty()) {
            Some(k) => cand_groups.entry(k).or_default().push(entry),
            None => out_rem_cand.push(entry),
        }
    }

    let all_keys: BTreeSet<String> = base_groups
        .keys()
        .chain(cand_groups.keys())
        .cloned()
        .collect();
    let mut pairs = Vec::new();

    for key in all_keys {
        let bg = base_groups.get(&key).map(Vec::as_slice).unwrap_or(&[]);
        let cg = cand_groups.get(&key).map(Vec::as_slice).unwrap_or(&[]);
        if bg.len() == 1 && cg.len() == 1 {
            let be = bg[0];
            let ce = cg[0];
            if !require_shape_match || ram_exact_sig_match(be, ce) || ram_shape_match(be, ce) {
                let display_name = if be.name != ce.name {
                    key
                } else {
                    be.name.clone()
                };
                pairs.push((display_name, Some(be), Some(ce)));
            } else {
                out_rem_base.push(be);
                out_rem_cand.push(ce);
            }
        } else if bg.is_empty() {
            out_rem_cand.extend_from_slice(cg);
        } else if cg.is_empty() {
            out_rem_base.extend_from_slice(bg);
        } else {
            let mut matched_b = vec![false; bg.len()];
            let mut matched_c = vec![false; cg.len()];

            // Pass 1: exact raw name match
            for (bi, be) in bg.iter().enumerate() {
                if let Some((ci, ce)) = cg
                    .iter()
                    .enumerate()
                    .find(|(ci, ce)| !matched_c[*ci] && ce.name == be.name)
                {
                    matched_b[bi] = true;
                    matched_c[ci] = true;
                    pairs.push((be.name.clone(), Some(be), Some(ce)));
                }
            }

            // Pass 2: exact resource signature match (type, M10K blocks, memory bits, port A/B dimensions)
            for (bi, be) in bg.iter().enumerate() {
                if matched_b[bi] {
                    continue;
                }
                if let Some((ci, ce)) = cg
                    .iter()
                    .enumerate()
                    .find(|(ci, ce)| !matched_c[*ci] && ram_exact_sig_match(be, ce))
                {
                    matched_b[bi] = true;
                    matched_c[ci] = true;
                    let display = if be.name == ce.name {
                        be.name.clone()
                    } else {
                        key.clone()
                    };
                    pairs.push((display, Some(be), Some(ce)));
                }
            }

            // Pass 3: match remaining entries sharing a key by port dimensions or bit size
            for (bi, be) in bg.iter().enumerate() {
                if matched_b[bi] {
                    continue;
                }
                if let Some((ci, ce)) = cg
                    .iter()
                    .enumerate()
                    .find(|(ci, ce)| !matched_c[*ci] && ram_shape_match(be, ce))
                {
                    matched_b[bi] = true;
                    matched_c[ci] = true;
                    let display = if be.name == ce.name {
                        be.name.clone()
                    } else {
                        key.clone()
                    };
                    pairs.push((display, Some(be), Some(ce)));
                }
            }

            for (bi, be) in bg.iter().enumerate() {
                if !matched_b[bi] {
                    out_rem_base.push(be);
                }
            }
            for (ci, ce) in cg.iter().enumerate() {
                if !matched_c[ci] {
                    out_rem_cand.push(ce);
                }
            }
        }
    }

    (pairs, out_rem_base, out_rem_cand)
}

fn normalize_single_file_ref(raw_path: &str) -> String {
    let slash_path = raw_path.trim().replace('\\', "/");
    if let Some(pos) = slash_path.find("/src/") {
        return format!("src/{}", &slash_path[pos + 5..]);
    }
    let is_abs = slash_path.starts_with('/')
        || (slash_path.len() >= 3
            && slash_path.as_bytes()[0].is_ascii_alphabetic()
            && slash_path.as_bytes()[1] == b':'
            && slash_path.as_bytes()[2] == b'/');
    if is_abs {
        let segs: Vec<&str> = slash_path.split('/').filter(|s| !s.is_empty()).collect();
        if segs.len() > 3 {
            return segs[segs.len() - 3..].join("/");
        }
    }
    slash_path
}

fn normalize_warning_file_paths(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(idx) = rest.find("File:") {
        let before = &rest[..idx];
        out.push_str(before);
        out.push_str("File:");
        let after = &rest[idx + "File:".len()..];
        let trimmed_start_len = after.len() - after.trim_start().len();
        out.push_str(&after[..trimmed_start_len]);
        let path_region = &after[trimmed_start_len..];
        let line_marker = path_region
            .find(" Line:")
            .or_else(|| path_region.to_ascii_lowercase().find(" line:"));
        match line_marker {
            Some(end_idx) => {
                let raw_path = &path_region[..end_idx];
                out.push_str(&normalize_single_file_ref(raw_path));
                rest = &path_region[end_idx..];
            }
            None => {
                out.push_str(&normalize_single_file_ref(path_region));
                rest = "";
            }
        }
    }
    out.push_str(rest);
    out
}

fn diff_warning_sets(
    base_set: &BTreeSet<String>,
    cand_set: &BTreeSet<String>,
) -> (Vec<String>, usize) {
    let base_norm: BTreeSet<String> = base_set
        .iter()
        .map(|l| normalize_warning_file_paths(l))
        .collect();
    let mut cand_norm: BTreeMap<String, String> = BTreeMap::new();
    for line in cand_set {
        cand_norm
            .entry(normalize_warning_file_paths(line))
            .or_insert_with(|| line.clone());
    }
    let resolved = base_norm
        .iter()
        .filter(|k| !cand_norm.contains_key(*k))
        .count();
    let new_lines: Vec<String> = cand_norm
        .into_iter()
        .filter(|(k, _)| !base_norm.contains(k))
        .map(|(_, orig)| orig)
        .collect();
    (new_lines, resolved)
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

    let AnalyzedReports {
        summary: base,
        sdc_set: base_sdc,
        crit_set: base_crit,
        ram_warn_set: base_ram_warn,
    } = analyze_internal(&base_in)?;
    let AnalyzedReports {
        summary: cand,
        sdc_set: cand_sdc,
        crit_set: cand_crit,
        ram_warn_set: cand_ram_warn,
    } = analyze_internal(&cand_in)?;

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
        candidate_worst_setup_corner: cand.timing.worst_setup_corner.clone(),
        worst_hold: diff_slack(
            base.timing.worst_hold_slack_ns,
            cand.timing.worst_hold_slack_ns,
        ),
        candidate_worst_hold_corner: cand.timing.worst_hold_corner.clone(),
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

    let rem_base: Vec<&RamBlockEntry> = base.ram_blocks.iter().collect();
    let rem_cand: Vec<&RamBlockEntry> = cand.ram_blocks.iter().collect();

    // Tier 1: full normalized hierarchy (stripping transient megafunction hashes)
    let (mut pairs, rem_base, rem_cand) = match_ram_buckets(rem_base, rem_cand, false, |e| {
        Some(normalize_ram_name(&e.name))
    });

    // Tier 2: normalized instance hierarchy (ignores renamed module/entity prefixes & boilerplate)
    let (tier2_pairs, rem_base, rem_cand) = match_ram_buckets(rem_base, rem_cand, false, |e| {
        Some(ram_instance_path(&e.name))
    });
    pairs.extend(tier2_pairs);

    // Tier 3: leaf RTL instance name (matches when a top-level wrapper name changed between fits)
    let (tier3_pairs, rem_base, rem_cand) =
        match_ram_buckets(rem_base, rem_cand, false, |e| Some(ram_leaf_name(&e.name)));
    pairs.extend(tier3_pairs);

    // Tier 4a: full stemmed instance path (strips Clash numeric suffixes like result_93 / map_14 / fx3)
    let (tier4a_pairs, rem_base, rem_cand) = match_ram_buckets(rem_base, rem_cand, false, |e| {
        Some(ram_stemmed_path(&e.name))
    });
    pairs.extend(tier4a_pairs);

    // Tier 4b: last 1-2 stemmed segments with required resource signature/shape match
    // (pairs renamed hierarchy prefixes + Clash counters without falsely merging distinct RAMs)
    let (tier4b_pairs, rem_base, rem_cand) = match_ram_buckets(rem_base, rem_cand, true, |e| {
        Some(ram_stemmed_tail(&e.name))
    });
    pairs.extend(tier4b_pairs);

    // Track paired slots with an explicit `renamed` flag and detect renumbered shifts/renames.
    let mut matched: Vec<(String, &RamBlockEntry, &RamBlockEntry, bool)> = pairs
        .into_iter()
        .filter_map(|(name, b, c)| match (b, c) {
            (Some(be), Some(ce)) => Some((name, be, ce, false)),
            _ => None,
        })
        .collect();

    // Pass A: Chain-shift re-pairing across signature-mismatched ("changed") pairs.
    // Resolves Clash index shifts (e.g. d1_1 -> d1_3 -> d1_6) where an intermediate block
    // matched by name but swapped sizes with an adjacent numbered instance.
    let mut used_rem_b = vec![false; rem_base.len()];
    let mut used_rem_c = vec![false; rem_cand.len()];
    const MAX_SHIFT_CHAIN: usize = 8;

    for bi in 0..rem_base.len() {
        if used_rem_b[bi] {
            continue;
        }
        let r = rem_base[bi];
        if !ram_has_signature(r) {
            continue;
        }

        // BFS over mismatched slots in `matched` to reach an unused candidate leftover in `rem_cand`.
        // Store parent pointer: `None` for root (`r` -> slot), or `Some(prev_slot_idx)`.
        let mut visited_slot = vec![false; matched.len()];
        let mut parent: Vec<Option<usize>> = vec![None; matched.len()];
        let mut queue: std::collections::VecDeque<(usize, usize)> =
            std::collections::VecDeque::new();

        for (si, (_, be, ce, already_renamed)) in matched.iter().enumerate() {
            if *already_renamed || ram_exact_sig_match(be, ce) || !ram_has_signature(ce) {
                continue;
            }
            if ram_exact_sig_match(r, ce) {
                visited_slot[si] = true;
                parent[si] = None;
                queue.push_back((si, 1));
            }
        }

        let mut found: Option<(Vec<usize>, usize)> = None;
        while let Some((curr_si, depth)) = queue.pop_front() {
            let curr_base = matched[curr_si].1;
            if ram_has_signature(curr_base) {
                // Prefer a matching leftover sharing stemmed tail before falling back to any exact match.
                let cand_match = (0..rem_cand.len())
                    .filter(|&ci| !used_rem_c[ci] && ram_exact_sig_match(curr_base, rem_cand[ci]))
                    .min_by_key(|&ci| {
                        usize::from(
                            ram_stemmed_tail(&curr_base.name)
                                != ram_stemmed_tail(&rem_cand[ci].name),
                        )
                    });
                if let Some(ci) = cand_match {
                    let mut chain = vec![curr_si];
                    let mut p = parent[curr_si];
                    while let Some(prev) = p {
                        chain.push(prev);
                        p = parent[prev];
                    }
                    chain.reverse();
                    found = Some((chain, ci));
                    break;
                }
            }
            if depth >= MAX_SHIFT_CHAIN {
                continue;
            }
            if ram_has_signature(curr_base) {
                for (next_si, (_, nbe, nce, n_renamed)) in matched.iter().enumerate() {
                    if visited_slot[next_si]
                        || *n_renamed
                        || ram_exact_sig_match(nbe, nce)
                        || !ram_has_signature(nce)
                    {
                        continue;
                    }
                    if ram_exact_sig_match(curr_base, nce) {
                        visited_slot[next_si] = true;
                        parent[next_si] = Some(curr_si);
                        queue.push_back((next_si, depth + 1));
                    }
                }
            }
        }

        if let Some((chain, ci)) = found {
            used_rem_b[bi] = true;
            used_rem_c[ci] = true;
            let final_cand = rem_cand[ci];
            let mut old_bases: Vec<&RamBlockEntry> = Vec::with_capacity(chain.len());
            let mut old_cands: Vec<&RamBlockEntry> = Vec::with_capacity(chain.len());
            for &si in &chain {
                old_bases.push(matched[si].1);
                old_cands.push(matched[si].2);
            }
            // Re-wire: r -> c_0, b_0 -> c_1, ..., b_{k-1} -> final_cand
            matched[chain[0]] = (
                format_rename_display(r, old_cands[0]),
                r,
                old_cands[0],
                true,
            );
            for k in 1..chain.len() {
                matched[chain[k]] = (
                    format_rename_display(old_bases[k - 1], old_cands[k]),
                    old_bases[k - 1],
                    old_cands[k],
                    true,
                );
            }
            let last_b = old_bases[chain.len() - 1];
            matched.push((
                format_rename_display(last_b, final_cand),
                last_b,
                final_cand,
                true,
            ));
        }
    }

    // Pass B (Tier 5): Exact-dimension/signature 2-way rename matching on remaining leftovers.
    for require_same_tail in [true, false] {
        for (bi, be) in rem_base.iter().enumerate() {
            if used_rem_b[bi] || !ram_has_signature(be) {
                continue;
            }
            let tail_b = if require_same_tail {
                ram_stemmed_tail(&be.name)
            } else {
                String::new()
            };
            if let Some((ci, ce)) = rem_cand.iter().enumerate().find(|(ci, ce)| {
                !used_rem_c[*ci]
                    && ram_exact_sig_match(be, ce)
                    && (!require_same_tail || ram_stemmed_tail(&ce.name) == tail_b)
            }) {
                used_rem_b[bi] = true;
                used_rem_c[ci] = true;
                matched.push((format_rename_display(be, ce), be, ce, true));
            }
        }
    }

    let mut all_slots: Vec<(String, Option<&RamBlockEntry>, Option<&RamBlockEntry>, bool)> =
        matched
            .into_iter()
            .map(|(n, b, c, ren)| (n, Some(b), Some(c), ren))
            .collect();

    // Genuinely added or removed RAM instances remaining after all tiers + rename detection.
    for (bi, be) in rem_base.into_iter().enumerate() {
        if !used_rem_b[bi] {
            all_slots.push((be.name.clone(), Some(be), None, false));
        }
    }
    for (ci, ce) in rem_cand.into_iter().enumerate() {
        if !used_rem_c[ci] {
            all_slots.push((ce.name.clone(), None, Some(ce), false));
        }
    }

    let mut added_count = 0usize;
    let mut removed_count = 0usize;
    let mut changed_count = 0usize;
    let mut renamed_count = 0usize;
    let mut unchanged_count = 0usize;
    let mut net_m10k_delta = 0i64;
    let mut added_m10k_delta = 0i64;
    let mut removed_m10k_delta = 0i64;
    let mut changed_m10k_delta = 0i64;
    let mut renamed_m10k_delta = 0i64;
    let mut net_memory_bits_delta = 0i64;
    let mut ram_entries: Vec<RamDiffEntry> = Vec::new();

    for (name, b, c, is_renamed) in all_slots {
        let (status, delta_m10k, delta_memory_bits) = match (b, c) {
            (None, Some(ce)) => {
                added_count += 1;
                let dm = ce.m10k_blocks as i64;
                added_m10k_delta += dm;
                ("added", dm, ce.memory_bits.map(|v| v as i64))
            }
            (Some(be), None) => {
                removed_count += 1;
                let dm = -(be.m10k_blocks as i64);
                removed_m10k_delta += dm;
                ("removed", dm, be.memory_bits.map(|v| -(v as i64)))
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
                    changed_m10k_delta += dm;
                    ("changed", dm, db)
                } else if is_renamed {
                    renamed_count += 1;
                    renamed_m10k_delta += dm;
                    ("renamed", 0, Some(0))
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
        let (baseline_name, candidate_name) = match (b, c) {
            (Some(be), Some(ce)) if be.name != ce.name => {
                (Some(be.name.clone()), Some(ce.name.clone()))
            }
            _ => (None, None),
        };
        ram_entries.push(RamDiffEntry {
            name,
            baseline_name,
            candidate_name,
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

    let status_rank = |s: &str| match s {
        "added" | "removed" | "changed" => 0u8,
        "renamed" => 1u8,
        _ => 2u8,
    };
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
            .then_with(|| status_rank(&a.status).cmp(&status_rank(&b.status)))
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
        renamed_count,
        unchanged_count,
        net_m10k_delta,
        added_m10k_delta,
        removed_m10k_delta,
        changed_m10k_delta,
        renamed_m10k_delta,
        net_memory_bits_delta,
        entries: ram_entries,
        entries_total,
        entries_truncated,
    };

    let (new_crit_all, resolved_critical_warnings_count) =
        diff_warning_sets(&base_crit, &cand_crit);
    let new_critical_warnings: Vec<String> = new_crit_all.into_iter().take(20).collect();
    let (new_sdc_all, resolved_sdc_warnings_count) = diff_warning_sets(&base_sdc, &cand_sdc);
    let new_sdc_warnings: Vec<String> = new_sdc_all.into_iter().take(20).collect();
    let (mut new_ram_sorted, resolved_ram_warnings_count) =
        diff_warning_sets(&base_ram_warn, &cand_ram_warn);
    new_ram_sorted.sort_by(|a, b| {
        warning_group_priority(&extract_message_id(a))
            .cmp(&warning_group_priority(&extract_message_id(b)))
            .then_with(|| a.cmp(b))
    });
    let new_ram_warnings: Vec<String> = new_ram_sorted.into_iter().take(20).collect();

    let warnings = WarningCompare {
        critical_baseline: base_crit.len(),
        critical_candidate: cand_crit.len(),
        critical_delta: diff_count(base_crit.len(), cand_crit.len()),
        sdc_baseline: base_sdc.len(),
        sdc_candidate: cand_sdc.len(),
        sdc_delta: diff_count(base_sdc.len(), cand_sdc.len()),
        ram_warnings_baseline: base_ram_warn.len(),
        ram_warnings_candidate: cand_ram_warn.len(),
        ram_warnings_delta: diff_count(base_ram_warn.len(), cand_ram_warn.len()),
        new_critical_warnings,
        resolved_critical_warnings_count,
        new_sdc_warnings,
        resolved_sdc_warnings_count,
        new_ram_warnings: new_ram_warnings.clone(),
        resolved_ram_warnings_count,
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
        resources.registers.baseline,
        resources.registers.candidate,
        resources.registers.delta,
    ) && d != 0
    {
        highlights.push(format!("Registers: {} ({b} -> {c})", fmt_signed_i64(d)));
    }
    match (
        resources.mlab_bits.baseline,
        resources.mlab_bits.candidate,
        resources.mlab_bits.delta,
    ) {
        (Some(b), Some(c), Some(d)) if d != 0 => {
            highlights.push(format!("MLAB bits: {} ({b} -> {c})", fmt_signed_i64(d)));
        }
        (None, Some(c), _) if c > 0 => {
            highlights.push(format!("MLAB bits: +{c} ({c} bits)"));
        }
        (Some(b), None, _) if b > 0 => {
            highlights.push(format!("MLAB bits: -{b} ({b} -> 0)"));
        }
        _ => {}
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
        let corner = timing
            .candidate_worst_setup_corner
            .as_deref()
            .map(|cn| format!(" [{cn}]"))
            .unwrap_or_default();
        highlights.push(format!(
            "Worst setup slack: {} ({b:.3} -> {c:.3} ns){corner}",
            fmt_signed_ns(d)
        ));
    }
    if let (Some(b), Some(c), Some(d)) = (
        timing.worst_hold.baseline_ns,
        timing.worst_hold.candidate_ns,
        timing.worst_hold.delta_ns,
    ) && (d != 0.0 || c < 0.0)
    {
        let corner = timing
            .candidate_worst_hold_corner
            .as_deref()
            .map(|cn| format!(" [{cn}]"))
            .unwrap_or_default();
        highlights.push(format!(
            "Worst hold slack: {} ({b:.3} -> {c:.3} ns){corner}",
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
    if added_count > 0 || removed_count > 0 || changed_count > 0 || renamed_count > 0 {
        let fmt_m10k_delta = |d: i64| {
            if d == 0 {
                "0 M10K".to_string()
            } else {
                format!("{} M10K", fmt_signed_i64(d))
            }
        };
        let added_part = if added_count > 0 {
            format!(
                "+{added_count} added ({})",
                fmt_m10k_delta(added_m10k_delta)
            )
        } else {
            "+0 added".to_string()
        };
        let removed_part = if removed_count > 0 {
            format!(
                "{removed_count} removed ({})",
                fmt_m10k_delta(removed_m10k_delta)
            )
        } else {
            "0 removed".to_string()
        };
        let changed_part = if changed_count > 0 {
            format!(
                "{changed_count} changed ({})",
                fmt_m10k_delta(changed_m10k_delta)
            )
        } else {
            "0 changed".to_string()
        };
        let mut msg = format!("RAM changes: {added_part}, {removed_part}, {changed_part}");
        if renamed_count > 0 {
            msg.push_str(&format!(
                ", {renamed_count} renamed ({})",
                fmt_m10k_delta(renamed_m10k_delta)
            ));
        }
        if let Some(top) = ram_diffs
            .entries
            .iter()
            .find(|e| e.status != "renamed" && e.status != "unchanged")
        {
            msg.push_str(&format!(
                " (top: {} {} M10K)",
                top.name,
                fmt_signed_i64(top.delta_m10k)
            ));
        }
        highlights.push(msg);
    }
    if new_ram_warnings.len() == 1 {
        highlights.push(format!(
            "RAM/MLAB inference: +1 new map/fit message: {}",
            new_ram_warnings[0]
        ));
    } else if !new_ram_warnings.is_empty() {
        let show_n = if new_ram_warnings.len() <= 6 {
            new_ram_warnings.len()
        } else {
            5
        };
        let mut msg = format!(
            "RAM/MLAB inference: +{} new map/fit messages:",
            new_ram_warnings.len()
        );
        for line in new_ram_warnings.iter().take(show_n) {
            msg.push_str("\n  ");
            msg.push_str(line);
        }
        if new_ram_warnings.len() > show_n {
            msg.push_str(&format!(
                "\n  ... (+{} more)",
                new_ram_warnings.len() - show_n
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
