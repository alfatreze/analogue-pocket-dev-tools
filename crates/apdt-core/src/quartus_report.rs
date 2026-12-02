//! Quartus Prime (Lite / Standard) `.map.rpt`, `.fit.rpt`, and `.sta.rpt` analyzer
//! tailored for the Analogue Pocket Cyclone V (`5CEBA4F23C8`) FPGA fabric.

use crate::{ErrorCode, TauError};
use std::{
    collections::BTreeSet,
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

#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
pub struct QuartusReportInput {
    /// Directory containing `.rpt` files or a `output_files/` subdirectory.
    pub dir: Option<String>,
    pub map_rpt: Option<String>,
    pub fit_rpt: Option<String>,
    pub sta_rpt: Option<String>,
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
    pub corners: Vec<CornerTiming>,
}

#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct QuartusReportSummary {
    pub files_parsed: Vec<String>,
    pub resources: ResourceSummary,
    pub timing: TimingSummary,
    pub budget_warnings: Vec<String>,
    pub sdc_warnings: Vec<String>,
    pub critical_warnings: Vec<String>,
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

    timing.unconstrained_paths = unconstrained_set.into_iter().take(40).collect();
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

pub fn analyze(input: &QuartusReportInput) -> Result<QuartusReportSummary, TauError> {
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

    if let Some(ref p) = fit_path {
        let txt = read_capped_rpt(p)?;
        summary.files_parsed.push(p.to_string_lossy().into_owned());
        parse_resources(&txt, &mut summary.resources);
        scan_warnings(&txt, &mut sdc_set, &mut crit_set);
    }
    if let Some(ref p) = map_path {
        let txt = read_capped_rpt(p)?;
        summary.files_parsed.push(p.to_string_lossy().into_owned());
        parse_resources(&txt, &mut summary.resources);
        scan_warnings(&txt, &mut sdc_set, &mut crit_set);
    }
    if let Some(ref p) = sta_path {
        let txt = read_capped_rpt(p)?;
        summary.files_parsed.push(p.to_string_lossy().into_owned());
        parse_sta_timing(&txt, &mut summary.timing);
        scan_warnings(&txt, &mut sdc_set, &mut crit_set);
    }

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

    summary.sdc_warnings = sdc_set.into_iter().take(60).collect();
    summary.critical_warnings = crit_set.into_iter().take(60).collect();
    Ok(summary)
}
