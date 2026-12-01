//! The Cores section's read side: the platform tree of the open card and one core's details. Pure reads of `Cores/`,
//! `Platforms/` and the core's own JSON; nothing is written and nothing is guessed that the card does not say.
//!
//! A core belongs to the platform it names first (`platform_ids[0]`); a core with no platform lands under `_none`
//! ("No platform"). Platform names come from `Platforms/<id>.json`; a platform folder with no such file is shown by its id.

use crate::{TauError, cardlayout, inspect_card};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct PlatformInfo {
    pub id: String,
    /// `Platforms/<id>.json` name, else the id.
    pub name: String,
    pub category: String,
    pub manufacturer: String,
    pub year: u32,
    pub has_image: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct CoreRow {
    pub id: String,
    pub shortname: String,
    pub author: String,
    pub version: String,
    pub platform: String,
    pub platforms: Vec<String>,
    /// Required files with a fixed name (a BIOS) that are not on the card: the tree marks the core when this is not zero.
    pub missing: usize,
    /// The core is in `Disabled Cores`: the Pocket does not list it, Omega still does (tagged) so its missing files can be fixed.
    #[cfg_attr(feature = "serde", serde(default))]
    pub disabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct PlatformNode {
    pub platform: PlatformInfo,
    /// Sorted by shortname.
    pub cores: Vec<CoreRow>,
}

pub const NO_PLATFORM: &str = "_none";

fn json_at(path: &Path) -> Option<Value> {
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}

pub fn platform_info(card: &Path, id: &str) -> PlatformInfo {
    if id == NO_PLATFORM || id.is_empty() {
        return PlatformInfo {
            id: NO_PLATFORM.into(),
            name: "No platform".into(),
            ..PlatformInfo::default()
        };
    }
    let json = json_at(&card.join("Platforms").join(format!("{id}.json")));
    let text = |k: &str| {
        json.as_ref()
            .and_then(|j| j.pointer(&format!("/platform/{k}")))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    };
    let name = text("name");
    PlatformInfo {
        id: id.to_string(),
        name: if name.is_empty() {
            id.to_string()
        } else {
            name
        },
        category: text("category"),
        manufacturer: text("manufacturer"),
        year: json
            .as_ref()
            .and_then(|j| j.pointer("/platform/year"))
            .and_then(Value::as_u64)
            .and_then(|y| u32::try_from(y).ok())
            .unwrap_or(0),
        has_image: card
            .join("Platforms/_images")
            .join(format!("{id}.bin"))
            .is_file(),
    }
}

/// Installed cores grouped by main platform, platforms sorted by name, cores by shortname.
pub fn platform_tree(card: &Path) -> Result<Vec<PlatformNode>, TauError> {
    let enabled = inspect_card(card)?.cores;
    let held: Vec<crate::card::Core> = crate::card::disabled_cores(card)
        .into_iter()
        .filter(|d| !enabled.iter().any(|e| e.id.eq_ignore_ascii_case(&d.id)))
        .collect();
    let cores: Vec<(crate::card::Core, bool)> = enabled
        .into_iter()
        .map(|c| (c, false))
        .chain(held.into_iter().map(|c| (c, true)))
        .collect();
    let mut groups: BTreeMap<String, Vec<CoreRow>> = BTreeMap::new();
    for (c, disabled) in cores {
        let key = if is_tau_family(&c) {
            // Tau is one system, like every GBA core is under `gba`: its stable, preview and dev cores share one row and one media folder.
            TAU_PLATFORM.to_string()
        } else if c.platform.is_empty() {
            NO_PLATFORM.to_string()
        } else {
            c.platform.clone()
        };
        let missing =
            core_detail(card, &c.id).map_or(0, |d| crate::core_files::missing(card, &d).len());
        groups.entry(key).or_default().push(CoreRow {
            missing,
            disabled,
            shortname: if c.shortname.is_empty() {
                c.id.clone()
            } else {
                c.shortname.clone()
            },
            id: c.id,
            author: c.author,
            version: c.version,
            platform: c.platform,
            platforms: c.platforms,
        });
    }
    let mut nodes: Vec<PlatformNode> = groups
        .into_iter()
        .map(|(id, mut cores)| {
            cores.sort_by_key(|c| c.shortname.to_lowercase());
            let mut platform = tree_platform_info(card, &id, &cores);
            let (category, manufacturer) =
                crate::taxonomy::resolve(&id, &platform.category, &platform.manufacturer);
            if id != NO_PLATFORM {
                platform.category = category;
                platform.manufacturer = manufacturer;
            }
            PlatformNode { platform, cores }
        })
        .collect();
    nodes.sort_by_key(|n| {
        (
            n.platform.id == NO_PLATFORM,
            crate::taxonomy::category_rank(&n.platform.category),
            n.platform.manufacturer.to_lowercase(),
            n.platform.name.to_lowercase(),
        )
    });
    Ok(nodes)
}

pub const TAU_PLATFORM: &str = "tau";

/// A core of the Tau family: it serves the library index, or its id starts with `alfatreze.TAU`.
fn is_tau_family(c: &crate::card::Core) -> bool {
    c.library_capable || c.id.to_ascii_lowercase().starts_with("alfatreze.tau")
}

/// The platform record of a tree row. The Tau row uses `tau`'s own platform file; a card that only has a dev build's platform file
/// (`tau_dev`) borrows the first Tau-family platform file it finds, so the row still shows the picture and the name.
fn tree_platform_info(card: &Path, id: &str, cores: &[CoreRow]) -> PlatformInfo {
    let own = platform_info(card, id);
    if id != TAU_PLATFORM || card.join("Platforms/tau.json").is_file() {
        return own;
    }
    let borrowed = cores
        .iter()
        .flat_map(|c| c.platforms.iter())
        .find(|p| card.join("Platforms").join(format!("{p}.json")).is_file());
    match borrowed {
        Some(p) => PlatformInfo {
            id: TAU_PLATFORM.into(),
            name: "TAU".into(),
            has_image: false,
            ..platform_info(card, p)
        },
        None => PlatformInfo {
            name: "TAU".into(),
            category: "Media Players".into(),
            manufacturer: "alfatreze".into(),
            ..own
        },
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct SlotInfo {
    pub id: String,
    pub name: String,
    pub required: bool,
    /// A fixed file name (a BIOS), else empty.
    pub filename: String,
    pub extensions: Vec<String>,
    pub nonvolatile: bool,
    /// Read from `Assets/<platform>/<core>/` instead of `common/`.
    pub core_specific: bool,
    /// The platform folder this slot reads from.
    pub platform: String,
    pub size_exact: Option<u64>,
    pub size_maximum: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct CoreDetail {
    pub id: String,
    pub shortname: String,
    pub author: String,
    pub description: String,
    pub url: String,
    pub version: String,
    pub date_release: String,
    /// Minimum Pocket firmware, empty when not stated.
    pub firmware_required: String,
    pub dock_supported: Option<bool>,
    pub link_port: Option<bool>,
    pub sleep_supported: Option<bool>,
    pub platforms: Vec<PlatformInfo>,
    pub slots: Vec<SlotInfo>,
    pub has_icon: bool,
    pub has_interact: bool,
}

fn id_text(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

/// The slots of a core, with the folder rule applied (`core_specific_file`, `platform_index`).
pub fn slots(data_json: Option<&Value>, platform_ids: &[String]) -> Vec<SlotInfo> {
    data_json
        .and_then(|j| j.pointer("/data/data_slots"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|s| {
            let index = cardlayout::slot_platform_index(s);
            let text = |k: &str| {
                s.get(k)
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string()
            };
            SlotInfo {
                id: id_text(s.get("id")),
                name: text("name"),
                required: s.get("required").and_then(Value::as_bool).unwrap_or(false),
                filename: text("filename"),
                extensions: s
                    .get("extensions")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(|e| e.as_str().map(str::to_ascii_lowercase))
                    .collect(),
                nonvolatile: s
                    .get("nonvolatile")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                core_specific: cardlayout::slot_parameters(s) & cardlayout::SLOT_CORE_SPECIFIC != 0,
                platform: platform_ids
                    .get(index)
                    .or(platform_ids.first())
                    .cloned()
                    .unwrap_or_default(),
                size_exact: s
                    .get("size_exact")
                    .and_then(Value::as_u64)
                    .filter(|n| *n > 0),
                size_maximum: s
                    .get("size_maximum")
                    .and_then(Value::as_u64)
                    .filter(|n| *n > 0),
            }
        })
        .collect()
}

/// A core id that is a plain folder name under `Cores/`, or under `Disabled Cores/` (the UI passes ids back to us).
pub fn core_dir(card: &Path, core_id: &str) -> Result<PathBuf, TauError> {
    if core_id.is_empty() || core_id.contains(['/', '\\', '\0']) || core_id.contains("..") {
        return Err(TauError::e(
            crate::ErrorCode::InvalidPathReference,
            "That is not a core id.",
        ));
    }
    let dir = card.join("Cores").join(core_id);
    // A disabled core (moved to `Disabled Cores`) is still a core Omega can read and fix; it is just not listed by the Pocket.
    let held = card.join(crate::core_state::DISABLED_DIR).join(core_id);
    if dir.join("core.json").is_file() {
        Ok(dir)
    } else if held.join("core.json").is_file() {
        Ok(held)
    } else {
        Err(TauError::e(
            crate::ErrorCode::NotFound,
            format!("{core_id} is not on this card."),
        ))
    }
}

pub fn core_detail(card: &Path, core_id: &str) -> Result<CoreDetail, TauError> {
    let dir = core_dir(card, core_id)?;
    let core = json_at(&dir.join("core.json")).ok_or_else(|| {
        TauError::e(
            crate::ErrorCode::Json,
            format!("{core_id}/core.json cannot be read."),
        )
    })?;
    let text = |k: &str| {
        core.pointer(&format!("/core/metadata/{k}"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    };
    let flag = |p: &str| core.pointer(p).and_then(Value::as_bool);
    let platform_ids = cardlayout::platform_ids(&core);
    let data = json_at(&dir.join("data.json"));
    Ok(CoreDetail {
        id: core_id.to_string(),
        shortname: text("shortname"),
        author: text("author"),
        description: text("description"),
        url: text("url"),
        version: text("version"),
        date_release: text("date_release"),
        firmware_required: core
            .pointer("/core/framework/version_required")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        dock_supported: flag("/core/framework/dock/supported"),
        link_port: flag("/core/framework/hardware/link_port"),
        sleep_supported: flag("/core/framework/sleep_supported"),
        platforms: platform_ids
            .iter()
            .map(|p| platform_info(card, p))
            .collect(),
        slots: slots(data.as_ref(), &platform_ids),
        has_icon: dir.join("icon.bin").is_file(),
        has_interact: dir.join("interact.json").is_file(),
    })
}
