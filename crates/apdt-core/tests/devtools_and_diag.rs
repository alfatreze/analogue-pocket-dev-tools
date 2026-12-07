//! Integration tests for APDT developer tools and diagnostics modules:
//! `openfpga_submit`, `package_editor`, `card_role`, `build_series`, `core_lint`,
//! `core_install`, `diag`, and `taud`.

use apdt_core::{
    ErrorCode, build_series,
    builder::{self, ExtraFile, TemplateSource},
    card_role::{self, Role},
    core_install, core_lint, core_pack,
    core_package::Limits,
    diag,
    openfpga_submit::{
        LIBRARY_REPO, SubmissionDraft, format_new_core_issue, parse_github_repo,
        prefilled_browser_url, prepare_submission,
    },
    package_editor::{
        EcosystemSignals, PackagePatch, PreviousCoreRef, UpdatersMeta, apply_patch, open_package,
        save_package_zip, save_package_zip_with_known,
    },
    taud, tpg,
};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use serde_json::{Value, json};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

struct ScratchDir {
    path: PathBuf,
}

impl ScratchDir {
    fn new(prefix: &str) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("{prefix}-{}-{id}", std::process::id()));
        fs::create_dir_all(&path).expect("create scratch dir");
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for ScratchDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn create_minimal_core_package(root: &Path) {
    create_minimal_core_package_with_id(root, "dev", "TestCore");
}

fn create_minimal_core_package_with_id(root: &Path, author: &str, shortname: &str) {
    let core_dir = root.join(format!("Cores/{author}.{shortname}"));
    let plat_dir = root.join("Platforms");
    fs::create_dir_all(&core_dir).expect("create Cores/<id>");
    fs::create_dir_all(&plat_dir).expect("create Platforms");

    let core_json = json!({
        "core": {
            "metadata": {
                "platform_ids": ["test"],
                "shortname": shortname,
                "author": author,
                "url": "https://github.com/dev/openfpga-testcore",
                "version": "1.0.0",
                "date_release": "2026-12-01",
                "description": "Minimal test core"
            },
            "framework": {
                "target_product": "Analogue Pocket",
                "version_required": "1.1",
                "sleep_supported": false,
                "dock": {
                    "supported": false,
                    "analog_output": false
                },
                "hardware": {
                    "link_port": false,
                    "cartridge_adapter": -1
                }
            },
            "cores": [
                {
                    "name": "default",
                    "id": 0,
                    "filename": "bitstream.rbf_r"
                }
            ]
        }
    });
    fs::write(
        core_dir.join("core.json"),
        serde_json::to_vec_pretty(&core_json).unwrap(),
    )
    .unwrap();
    fs::write(
        core_dir.join("data.json"),
        serde_json::to_vec_pretty(&json!({
            "data": {
                "magic": "APF_VER_1",
                "data_slots": [
                    { "name": "ROM", "id": 0, "filename": "", "extensions": ["bin"], "required": true }
                ]
            }
        }))
        .unwrap(),
    )
    .unwrap();
    fs::write(
        core_dir.join("interact.json"),
        serde_json::to_vec_pretty(&json!({
            "interact": { "magic": "APF_VER_1", "variables": [] }
        }))
        .unwrap(),
    )
    .unwrap();
    fs::write(
        core_dir.join("video.json"),
        serde_json::to_vec_pretty(&json!({ "video": { "magic": "APF_VER_1" } })).unwrap(),
    )
    .unwrap();
    fs::write(
        core_dir.join("audio.json"),
        serde_json::to_vec_pretty(&json!({ "audio": { "magic": "APF_VER_1" } })).unwrap(),
    )
    .unwrap();
    fs::write(
        core_dir.join("input.json"),
        serde_json::to_vec_pretty(&json!({ "input": { "magic": "APF_VER_1" } })).unwrap(),
    )
    .unwrap();
    fs::write(
        core_dir.join("variants.json"),
        serde_json::to_vec_pretty(&json!({ "variants": { "magic": "APF_VER_1" } })).unwrap(),
    )
    .unwrap();
    // Non-empty, non-zero bitstream stub
    fs::write(core_dir.join("bitstream.rbf_r"), [0xAA, 0x55, 0x12, 0x34]).unwrap();

    fs::write(
        plat_dir.join("test.json"),
        serde_json::to_vec_pretty(&json!({
            "platform": {
                "category": "Handheld",
                "name": "Test Platform",
                "manufacturer": "TestCo",
                "year": 2001
            }
        }))
        .unwrap(),
    )
    .unwrap();
}

#[test]
fn openfpga_submit_parses_formats_and_builds_urls() {
    assert_eq!(
        parse_github_repo("https://github.com/owner/repo"),
        Some("owner/repo".to_string())
    );
    assert_eq!(
        parse_github_repo("https://github.com/owner/repo.git"),
        Some("owner/repo".to_string())
    );
    assert_eq!(
        parse_github_repo("git@github.com:owner/repo.git"),
        Some("owner/repo".to_string())
    );
    assert_eq!(
        parse_github_repo("owner/repo"),
        Some("owner/repo".to_string())
    );

    for invalid in [
        "",
        "   ",
        "only-owner",
        "https://gitlab.com/owner/repo",
        "owner/..bad",
        ".owner/repo",
        "owner/repo.",
        "owner/bad repo",
    ] {
        assert_eq!(
            parse_github_repo(invalid),
            None,
            "expected {invalid:?} to be rejected"
        );
    }

    let blank_draft = SubmissionDraft {
        repository: "https://github.com/dev/openfpga-core.git".into(),
        title: "   ".into(),
        asset_filter: Some("   ".into()),
        content_path: None,
    };
    let (title, body) = format_new_core_issue(&blank_draft).expect("format blank draft");
    assert_eq!(title, "[New Core]: dev/openfpga-core");
    assert_eq!(
        body,
        "### GitHub Repository\n\ndev/openfpga-core\n\n### Asset Filter\n\n_No response_\n\n### Path\n\n_No response_\n"
    );

    let full_draft = SubmissionDraft {
        repository: "git@github.com:dev/openfpga-core.git".into(),
        title: "TestCore".into(),
        asset_filter: Some("dev\\.TestCore_.*\\.zip".into()),
        content_path: Some("dist/core.zip".into()),
    };
    let (title2, body2) = format_new_core_issue(&full_draft).expect("format full draft");
    assert_eq!(title2, "[New Core]: TestCore");
    assert!(body2.contains("### GitHub Repository\n\ndev/openfpga-core"));
    assert!(body2.contains("### Asset Filter\n\ndev\\.TestCore_.*\\.zip"));
    assert!(body2.contains("### Path\n\ndist/core.zip"));

    let url = prefilled_browser_url(&full_draft).expect("prefilled browser url");
    assert!(url.starts_with(&format!("https://github.com/{LIBRARY_REPO}/issues/new?")));
    assert!(url.contains("template=new-core.yml"));
    assert!(url.contains("title=%5BNew%20Core%5D%3A%20TestCore"));
    assert!(url.contains("repository=dev%2Fopenfpga-core"));
    assert!(url.contains("asset-filter="));
    assert!(url.contains("content-path=dist%2Fcore.zip"));

    let prepared = prepare_submission(&full_draft).expect("prepare submission");
    assert_eq!(prepared.repository, "dev/openfpga-core");
    assert_eq!(prepared.issue_title, title2);
    assert_eq!(prepared.issue_body, body2);
    assert_eq!(prepared.browser_url, url);

    let err = format_new_core_issue(&SubmissionDraft {
        repository: "not-a-repo".into(),
        ..Default::default()
    })
    .expect_err("invalid repo must fail");
    assert_eq!(err.code(), ErrorCode::InvalidPathReference);
}

#[test]
fn package_editor_round_trip_lint_and_invalid_json_rejection() {
    let dir = ScratchDir::new("apdt-pkg-edit");
    let pkg_dir = dir.path().join("pkg");
    create_minimal_core_package(&pkg_dir);

    let folder_src = TemplateSource::Folder {
        path: pkg_dir.to_string_lossy().into_owned(),
    };
    let mut doc = open_package(&folder_src).expect("open package from folder");
    assert_eq!(doc.source_core_id, "dev.TestCore");
    assert_eq!(doc.author, "dev");
    assert_eq!(doc.shortname, "TestCore");
    assert_eq!(doc.platform.id, "test");
    assert_eq!(doc.assets_summary.len(), 1);

    // Edit metadata, framework flags, info_txt, and platform fields
    doc.author = "alice".into();
    doc.shortname = "EditedCore".into();
    doc.description = "Edited description for Pocket".into();
    doc.version = "2.1.0".into();
    doc.framework.dock_supported = true;
    doc.framework.dock_analog_output = true;
    doc.framework.link_port = true;
    doc.framework.sleep_supported = true;
    doc.framework.cartridge_adapter = 2;
    doc.info_txt = "Put ROMs in Assets/test/common/.".into();
    doc.platform.name = "Edited Platform".into();
    doc.platform.category = "Console".into();
    doc.platform.manufacturer = "AliceLabs".into();
    doc.platform.year = Some(1994);

    let out_zip = dir.path().join("out/alice.EditedCore_2.1.0.zip");
    let saved = save_package_zip(&folder_src, &doc, &out_zip).expect("save edited package zip");
    assert_eq!(saved.core_id, "alice.EditedCore");
    assert!(saved.bytes > 0);
    assert_eq!(saved.sha256.len(), 64);

    let lint = core_lint::lint_zip(&out_zip).expect("lint saved zip");
    assert_eq!(lint.core_id, "alice.EditedCore");
    assert_eq!(
        lint.errors, 0,
        "unexpected lint errors: {:?}",
        lint.findings
    );
    assert_eq!(lint, saved.lint);

    // Re-open from the saved Zip and verify all edits persisted
    let zip_src = TemplateSource::Zip {
        path: out_zip.to_string_lossy().into_owned(),
    };
    let reopened = open_package(&zip_src).expect("reopen saved package zip");
    assert_eq!(reopened.source_core_id, "alice.EditedCore");
    assert_eq!(reopened.author, "alice");
    assert_eq!(reopened.shortname, "EditedCore");
    assert_eq!(reopened.description, "Edited description for Pocket");
    assert_eq!(reopened.version, "2.1.0");
    assert!(reopened.framework.dock_supported);
    assert!(reopened.framework.dock_analog_output);
    assert!(reopened.framework.link_port);
    assert!(reopened.framework.sleep_supported);
    assert_eq!(reopened.framework.cartridge_adapter, 2);
    assert_eq!(reopened.info_txt, "Put ROMs in Assets/test/common/.");
    assert_eq!(reopened.platform.name, "Edited Platform");
    assert_eq!(reopened.platform.category, "Console");
    assert_eq!(reopened.platform.manufacturer, "AliceLabs");
    assert_eq!(reopened.platform.year, Some(1994));

    // Invalid JSON in data_json must fail with ErrorCode::Json
    let mut bad_doc = reopened;
    bad_doc.data_json = Some("{ not valid json".into());
    let bad_zip = dir.path().join("out/bad.zip");
    let err = save_package_zip(&zip_src, &bad_doc, &bad_zip).expect_err("invalid data_json fails");
    assert_eq!(err.code(), ErrorCode::Json);
}

fn read_zip_entry(zip_path: &Path, entry_name: &str) -> Option<Vec<u8>> {
    let file = fs::File::open(zip_path).expect("open zip");
    let mut archive = zip::ZipArchive::new(file).expect("read zip archive");
    let mut entry = archive.by_name(entry_name).ok()?;
    let mut buf = Vec::new();
    entry.read_to_end(&mut buf).expect("read zip entry");
    Some(buf)
}

#[test]
fn package_editor_variants_updaters_instance_packager_roundtrip_and_clear() {
    let dir = ScratchDir::new("apdt-pkg-eco");
    let pkg_dir = dir.path().join("pkg");
    create_minimal_core_package_with_id(&pkg_dir, "dev", "EcoEditCore");

    let folder_src = TemplateSource::Folder {
        path: pkg_dir.to_string_lossy().into_owned(),
    };
    let mut doc = open_package(&folder_src).expect("open minimal package");
    assert!(doc.variants_json.is_some());
    assert!(doc.updaters.is_empty());
    assert!(doc.instance_packager_json.is_none());
    assert_eq!(doc.ecosystem, EcosystemSignals::default());

    let variants_payload = json!({
        "variants": {
            "magic": "APF_VER_1",
            "variant_list": [
                { "name": "Rev B", "id": 1 }
            ]
        }
    });
    let packager_payload = json!({
        "output": "Assets/test/dev.EcoEditCore",
        "platform_id": "test",
        "data_slots": [
            { "id": 0, "filename": "*.bin", "sort": "single", "required": true, "as_filename": true }
        ]
    });

    apply_patch(
        &mut doc,
        &PackagePatch {
            variants_json: Some(serde_json::to_string_pretty(&variants_payload).unwrap()),
            updaters: Some(UpdatersMeta {
                license_filename: "  coinop.key  ".into(),
                previous: vec![PreviousCoreRef {
                    author: "  legacy ".into(),
                    shortname: " OldCore ".into(),
                    platform_id: " test ".into(),
                }],
                plugins: vec![
                    " jotego-analogizer-config ".into(),
                    "".into(),
                    "coinop-license".into(),
                ],
                declare_ai: vec![" Claude ".into(), "   ".into()],
            }),
            instance_packager_json: Some(serde_json::to_string_pretty(&packager_payload).unwrap()),
            ..PackagePatch::default()
        },
    );

    let out_zip = dir.path().join("out/dev.EcoEditCore_1.1.0.zip");
    let saved = save_package_zip(&folder_src, &doc, &out_zip).expect("save package with updaters");
    assert_eq!(
        saved.lint.errors, 0,
        "unexpected lint errors: {:?}",
        saved.lint.findings
    );

    // Inspect raw zip entries directly
    let raw_variants: Value = serde_json::from_slice(
        &read_zip_entry(&out_zip, "Cores/dev.EcoEditCore/variants.json")
            .expect("variants.json written"),
    )
    .unwrap();
    assert_eq!(raw_variants["variants"]["variant_list"][0]["name"], "Rev B");

    let raw_updaters: Value = serde_json::from_slice(
        &read_zip_entry(&out_zip, "Cores/dev.EcoEditCore/updaters.json")
            .expect("updaters.json written"),
    )
    .unwrap();
    assert_eq!(raw_updaters["license"]["filename"], "coinop.key");
    assert_eq!(raw_updaters["previous"][0]["author"], "legacy");
    assert_eq!(raw_updaters["previous"][0]["shortname"], "OldCore");
    assert_eq!(raw_updaters["previous"][0]["platform_id"], "test");
    assert_eq!(
        raw_updaters["plugins"],
        json!(["jotego-analogizer-config", "coinop-license"])
    );
    assert_eq!(raw_updaters["declare_ai"], json!(["Claude"]));

    let raw_packager: Value = serde_json::from_slice(
        &read_zip_entry(&out_zip, "Cores/dev.EcoEditCore/instance-packager.json")
            .expect("instance-packager.json written"),
    )
    .unwrap();
    assert_eq!(raw_packager, packager_payload);

    // Re-open zip and verify parsed fields & ecosystem signals
    let zip_src = TemplateSource::Zip {
        path: out_zip.to_string_lossy().into_owned(),
    };
    let mut reopened = open_package(&zip_src).expect("reopen zip with updaters");
    assert_eq!(
        reopened.updaters,
        UpdatersMeta {
            license_filename: "coinop.key".into(),
            previous: vec![PreviousCoreRef {
                author: "legacy".into(),
                shortname: "OldCore".into(),
                platform_id: "test".into(),
            }],
            plugins: vec!["jotego-analogizer-config".into(), "coinop-license".into()],
            declare_ai: vec!["Claude".into()],
        }
    );
    let reopened_variants: Value =
        serde_json::from_str(reopened.variants_json.as_deref().unwrap()).unwrap();
    assert_eq!(reopened_variants["variants"]["variant_list"][0]["id"], 1);
    let reopened_packager: Value =
        serde_json::from_str(reopened.instance_packager_json.as_deref().unwrap()).unwrap();
    assert_eq!(reopened_packager["output"], "Assets/test/dev.EcoEditCore");
    assert!(reopened.ecosystem.has_updaters_json);
    assert!(reopened.ecosystem.has_instance_packager);

    // Invalid variants.json or instance-packager.json must be rejected with ErrorCode::Json
    let mut bad_variants = reopened.clone();
    bad_variants.variants_json = Some("{ invalid".into());
    assert_eq!(
        save_package_zip(&zip_src, &bad_variants, &dir.path().join("out/bad_v.zip"))
            .expect_err("invalid variants_json fails")
            .code(),
        ErrorCode::Json
    );

    let mut bad_packager = reopened.clone();
    bad_packager.instance_packager_json = Some("[ invalid".into());
    assert_eq!(
        save_package_zip(&zip_src, &bad_packager, &dir.path().join("out/bad_p.zip"))
            .expect_err("invalid instance_packager_json fails")
            .code(),
        ErrorCode::Json
    );

    // Clearing updaters + instance-packager.json via apply_patch removes both files cleanly
    apply_patch(
        &mut reopened,
        &PackagePatch {
            updaters: Some(UpdatersMeta::default()),
            instance_packager_json: Some("   ".into()),
            ..PackagePatch::default()
        },
    );
    assert!(reopened.instance_packager_json.is_none());

    let cleared_zip = dir.path().join("out/dev.EcoEditCore_1.1.1.zip");
    save_package_zip(&zip_src, &reopened, &cleared_zip).expect("save cleared zip");
    assert!(
        read_zip_entry(&cleared_zip, "Cores/dev.EcoEditCore/updaters.json").is_none(),
        "updaters.json should be removed when cleared"
    );
    assert!(
        read_zip_entry(&cleared_zip, "Cores/dev.EcoEditCore/instance-packager.json").is_none(),
        "instance-packager.json should be removed when cleared"
    );

    let cleared_doc = open_package(&TemplateSource::Zip {
        path: cleared_zip.to_string_lossy().into_owned(),
    })
    .expect("reopen cleared zip");
    assert!(cleared_doc.updaters.is_empty());
    assert!(cleared_doc.instance_packager_json.is_none());
    assert!(!cleared_doc.ecosystem.has_updaters_json);
    assert!(!cleared_doc.ecosystem.has_instance_packager);
    assert!(cleared_doc.variants_json.is_some());
}

#[test]
fn package_editor_detects_all_ecosystem_signals() {
    let dir = ScratchDir::new("apdt-pkg-signals");
    let pkg_dir = dir.path().join("pkg");
    create_minimal_core_package_with_id(&pkg_dir, "dev", "EcoSigCore");

    let core_dir = pkg_dir.join("Cores/dev.EcoSigCore");
    fs::write(
        core_dir.join("data.json"),
        serde_json::to_vec_pretty(&json!({
            "data": {
                "magic": "APF_VER_1",
                "data_slots": [
                    {
                        "name": "ROM",
                        "id": 0,
                        "filename": "game.bin",
                        "md5": "d41d8cd98f00b204e9800998ecf8427e",
                        "alternate_filenames": ["game_alt.bin"],
                        "extensions": ["bin"],
                        "required": false
                    },
                    {
                        "name": "Jotego Analogizer",
                        "id": 1,
                        "filename": "crtcfg.bin",
                        "extensions": ["bin"],
                        "required": false
                    },
                    {
                        "name": "Standard Analogizer",
                        "id": 2,
                        "filename": "analog/ANALOGIZER.BIN",
                        "extensions": ["bin"],
                        "required": false
                    }
                ]
            }
        }))
        .unwrap(),
    )
    .unwrap();
    fs::write(
        core_dir.join("video.json"),
        serde_json::to_vec_pretty(&json!({
            "video": {
                "magic": "APF_VER_1",
                "display_modes": [
                    { "id": 0, "name": "Trinitron" }
                ]
            }
        }))
        .unwrap(),
    )
    .unwrap();
    fs::write(
        core_dir.join("updaters.json"),
        serde_json::to_vec_pretty(&json!({ "declare_ai": ["Claude"] })).unwrap(),
    )
    .unwrap();
    fs::write(
        core_dir.join("instance-packager.json"),
        serde_json::to_vec_pretty(&json!({ "platform_id": "test", "data_slots": [] })).unwrap(),
    )
    .unwrap();
    fs::write(
        core_dir.join("tau-compat.json"),
        serde_json::to_vec_pretty(&json!({ "schema": 1 })).unwrap(),
    )
    .unwrap();
    let alt_dir = pkg_dir.join("Assets/test/_alternatives/Subset");
    fs::create_dir_all(&alt_dir).unwrap();
    fs::write(alt_dir.join("rom.bin"), [0x01, 0x02]).unwrap();

    let expected = EcosystemSignals {
        has_updaters_json: true,
        has_instance_packager: true,
        has_data_slot_md5: true,
        has_alternate_filenames: true,
        has_jotego_analogizer: true,
        has_standard_analogizer: true,
        has_display_modes: true,
        has_alternatives_folder: true,
        has_tau_compat: true,
    };

    let folder_src = TemplateSource::Folder {
        path: pkg_dir.to_string_lossy().into_owned(),
    };
    let doc = open_package(&folder_src).expect("open package with all ecosystem signals");
    assert_eq!(doc.ecosystem, expected);

    let out_zip = dir.path().join("out/signals.zip");
    save_package_zip(&folder_src, &doc, &out_zip).expect("save zip preserving ecosystem files");
    let reopened = open_package(&TemplateSource::Zip {
        path: out_zip.to_string_lossy().into_owned(),
    })
    .expect("reopen zip with all ecosystem signals");
    assert_eq!(reopened.ecosystem, expected);
}

#[test]
fn card_role_reads_sets_and_clears_against_pocket_card() {
    let dir = ScratchDir::new("apdt-card-role");
    let not_a_card = dir.path().join("empty");
    fs::create_dir_all(&not_a_card).unwrap();
    assert_eq!(card_role::read(&not_a_card), Role::Real);
    let err = card_role::set_test(&not_a_card, "EMPTY", 1000).expect_err("requires Cores/");
    assert_eq!(err.code(), ErrorCode::InstallRefused);

    let card = dir.path().join("pocket_card");
    fs::create_dir_all(card.join("Cores")).unwrap();
    assert_eq!(card_role::read(&card), Role::Real);
    assert!(!card_role::clear(&card).expect("clear when absent"));

    card_role::set_test(&card, "POCKET_DEV", 1_760_000_000).expect("set test role");
    assert_eq!(card_role::read(&card), Role::Test);
    assert!(card.join(card_role::ROLE_FILE).is_file());

    assert!(card_role::clear(&card).expect("clear marker"));
    assert_eq!(card_role::read(&card), Role::Real);
    assert!(!card.join(card_role::ROLE_FILE).exists());

    // Foreign .omega-role without a "role" field is refused and left untouched
    fs::write(card.join(card_role::ROLE_FILE), br#"{"unrelated": 1}"#).unwrap();
    assert_eq!(card_role::read(&card), Role::Real);
    let err = card_role::clear(&card).expect_err("foreign marker must be left alone");
    assert_eq!(err.code(), ErrorCode::InstallRefused);
    assert!(card.join(card_role::ROLE_FILE).is_file());
}

#[test]
fn build_series_builtin_validate_classify_and_next_name() {
    let schemes = build_series::builtin();
    assert_eq!(schemes.len(), 3);
    for s in &schemes {
        assert!(
            build_series::validate(&s.template).is_ok(),
            "builtin scheme {:?} should validate",
            s.name
        );
    }

    assert!(build_series::validate("").is_err());
    assert!(build_series::validate("{series}{n}").is_err());
    assert!(build_series::validate("{n}-{n}").is_err());
    assert!(build_series::validate("{series}-{any}").is_err());
    assert!(build_series::validate("{unknown}-{n}").is_err());
    assert!(build_series::validate("{series}-{n}").is_ok());

    let p1 = build_series::classify(
        &schemes,
        &build_series::Subject {
            core_id: "dev.TAU_DEV_09",
            shortname: "TAU DEV 09",
            version: "0.6.0",
            file: "dev.TAU_DEV_09",
        },
    )
    .expect("classify shortname series");
    assert_eq!(p1.series, "tau dev");
    assert_eq!(p1.order, [0, 0, 0, 9]);

    let p2 = build_series::classify(
        &schemes,
        &build_series::Subject {
            core_id: "dev.Core",
            shortname: "Core",
            version: "1.2.3-alpha.4",
            file: "dev.Core",
        },
    )
    .expect("classify semver pre-release");
    assert_eq!(p2.series, "dev.core");
    assert_eq!(p2.order, [1, 2, 3, 0]);
    assert_eq!(p2.pre.as_deref(), Some("alpha.4"));

    let p3 = build_series::classify(
        &schemes,
        &build_series::Subject {
            core_id: "dev.Core",
            shortname: "Core",
            version: "1.2.3",
            file: "dev.Core",
        },
    )
    .expect("classify semver release");
    assert_eq!(
        build_series::compare(&p2, &p3),
        std::cmp::Ordering::Less,
        "pre-release sorts before final release"
    );

    let (scheme_name, next_short) =
        build_series::next_name(&schemes, build_series::Field::Shortname, "TAU DEV 09")
            .expect("next shortname");
    assert_eq!(scheme_name, "Name and number (TAU DEV 12)");
    assert_eq!(next_short, "TAU DEV 10");

    let (_, next_pre) =
        build_series::next_name(&schemes, build_series::Field::Version, "0.6.0-alpha.3")
            .expect("next pre-release");
    assert_eq!(next_pre, "0.6.0-alpha.4");

    let (_, next_patch) = build_series::next_name(&schemes, build_series::Field::Version, "0.6.0")
        .expect("next patch");
    assert_eq!(next_patch, "0.6.1");
}

#[test]
fn core_install_and_remove_preserve_user_media_and_clear_catalog_caches() {
    let dir = ScratchDir::new("apdt-core-install");
    let pkg_dir = dir.path().join("pkg");
    create_minimal_core_package(&pkg_dir);

    let zip_dir = dir.path().join("zips");
    let packed = core_pack::pack_folder(&pkg_dir, &zip_dir, Limits::default()).expect("pack core");

    let card = dir.path().join("card");
    let backup_root = dir.path().join("backups");
    fs::create_dir_all(card.join("Cores")).unwrap();
    fs::create_dir_all(card.join("Assets/test/common")).unwrap();
    fs::create_dir_all(card.join("Saves/test/common")).unwrap();
    fs::create_dir_all(card.join("System")).unwrap();

    let rom_path = card.join("Assets/test/common/game.bin");
    let save_path = card.join("Saves/test/common/game.sav");
    fs::write(&rom_path, b"ROMDATA").unwrap();
    fs::write(&save_path, b"SAVEDATA").unwrap();

    let cache_files = [
        "System/core_viewby_platform.bin",
        "System/corelist_cache.bin",
        "System/cores_cache.bin",
        "System/platform_viewby_category.bin",
        "System/platforms_cache.bin",
    ];
    for rel in cache_files {
        fs::write(card.join(rel), b"stale-cache").unwrap();
    }

    // Install plan & mismatch rejection
    let plan = core_install::plan_install(&packed.zip, &card).expect("plan_install");
    assert_eq!(plan.core_id, "dev.TestCore");
    assert_eq!(plan.version, "1.0.0");
    assert!(!plan.already_installed);
    assert!(plan.files >= 7);

    let bad_confirm = core_install::execute_install(
        &packed.zip,
        &card,
        &backup_root,
        "wrong-token",
        "20261201-120000",
    )
    .expect_err("wrong confirmation token must fail");
    assert_eq!(bad_confirm.code(), ErrorCode::ConfirmationMismatch);

    let install_report = core_install::execute_install(
        &packed.zip,
        &card,
        &backup_root,
        &plan.id,
        "20261201-120000",
    )
    .expect("execute_install");
    assert_eq!(install_report.core_id, "dev.TestCore");
    assert!(card.join("Cores/dev.TestCore/core.json").is_file());
    assert!(card.join("Platforms/test.json").is_file());
    assert_eq!(fs::read(&rom_path).unwrap(), b"ROMDATA");
    assert_eq!(fs::read(&save_path).unwrap(), b"SAVEDATA");
    for rel in cache_files {
        assert!(
            !card.join(rel).exists(),
            "expected catalog cache {rel} to be cleared on install"
        );
    }

    // Re-seed caches and test removal preserves Assets/ and Saves/ while clearing caches
    for rel in cache_files {
        fs::write(card.join(rel), b"stale-cache-2").unwrap();
    }
    let rm_plan = core_install::plan_remove_core(&card, "dev.TestCore").expect("plan_remove_core");
    assert_eq!(rm_plan.core_id, "dev.TestCore");
    assert!(rm_plan.files_to_remove >= 7);

    let rm_report = core_install::execute_remove_core(
        &card,
        "dev.TestCore",
        &backup_root,
        &rm_plan.id,
        "20261201-120500",
    )
    .expect("execute_remove_core");
    assert_eq!(rm_report.core_id, "dev.TestCore");
    assert!(!card.join("Cores/dev.TestCore").exists());
    assert!(
        Path::new(&rm_report.backup_dir)
            .join("Cores/dev.TestCore/core.json")
            .is_file()
    );
    assert_eq!(fs::read(&rom_path).unwrap(), b"ROMDATA");
    assert_eq!(fs::read(&save_path).unwrap(), b"SAVEDATA");
    for rel in cache_files {
        assert!(
            !card.join(rel).exists(),
            "expected catalog cache {rel} to be cleared on remove"
        );
    }

    let missing_err =
        core_install::plan_remove_core(&card, "dev.TestCore").expect_err("removed core not found");
    assert_eq!(missing_err.code(), ErrorCode::NotFound);
}

#[test]
fn diag_and_taud_decode_valid_and_reject_invalid_payloads() {
    let dir = ScratchDir::new("apdt-diag-taud");
    let persist_path = dir.path().join("interact_persist.json");
    // Word0: format=1, profile=2 (QUICK), run=3, verdict=1 (all checks passed)
    let w0: u32 = 1 | (2 << 4) | (3 << 7) | (1 << 15);
    // Word1: test 0 & test 5 passed
    let w1: u32 = (1 << 0) | (1 << 5);
    let w2: u32 = 12 | (45 << 9) | (2 << 24);
    let w3: u32 = 15 | (7 << 24);

    fs::write(
        &persist_path,
        serde_json::to_vec(&json!({
            "interact_persist": {
                "magic": "APF_VER_1",
                "variables": [
                    { "id": 20, "type": "u32", "val": w0 },
                    { "id": 21, "type": "u32", "val": w1 },
                    { "id": 22, "type": "u32", "val": w2 },
                    { "id": 23, "type": "u32", "val": w3 }
                ]
            }
        }))
        .unwrap(),
    )
    .unwrap();

    let summary = diag::read_check_summary(&persist_path).expect("read_check_summary");
    assert_eq!(summary.profile, "QUICK");
    assert_eq!(summary.run, 3);
    assert_eq!(summary.verdict, "all checks passed");
    assert_eq!(
        summary.passed,
        vec!["SDRAM window test", "Playback counters"]
    );
    assert!(summary.failed.is_empty());

    let err = diag::decode_check_summary([0, 0, 0, 0]).expect_err("non-format-1 must fail");
    assert_eq!(err.code(), ErrorCode::NotACheckSummary);

    // Construct a minimal CRC32-signed TAUD1 record: header TD + format 1 + profile 2 + one test entry (tag 3, len 6)
    let mut rec = vec![b'T', b'D', 1, 2];
    rec.push(3); // tag = test
    rec.push(6); // len = 6
    rec.push(0); // test id 0 (SDRAM window test)
    rec.push(0); // result = PASS
    rec.extend_from_slice(&42u32.to_le_bytes());
    let crc = crc32fast::hash(&rec);
    rec.extend_from_slice(&crc.to_le_bytes());

    let text = format!("TAUD1:{}", URL_SAFE_NO_PAD.encode(&rec));
    let report = taud::parse_text(&text).expect("parse TAUD1 text");
    assert_eq!(report.format, 1);
    assert_eq!(report.profile, "QUICK");
    assert_eq!(report.verdict, "all checks passed");
    assert_eq!(report.tests.len(), 1);
    assert_eq!(report.tests[0].name, "SDRAM window test");
    assert_eq!(report.tests[0].result, "PASS");
    assert_eq!(report.tests[0].value, 42);

    let bad_crc_err =
        taud::parse_record(&[b'T', b'D', 1, 2, 0, 0, 0, 0]).expect_err("bad CRC must fail");
    assert_eq!(bad_crc_err.code(), ErrorCode::InvalidTaudRecord);
}

#[test]
fn package_editor_raw_rbf_replacement_known_hash_rejection_and_extra_files() {
    let dir = ScratchDir::new("apdt-pkg-rbf-extra");
    let pkg_dir = dir.path().join("pkg");
    create_minimal_core_package(&pkg_dir);

    let raw_bytes = vec![0x01u8, 0xA0, 0x55, 0x12, 0xF0];
    let reversed_bytes = builder::reverse_bits(&raw_bytes);
    let raw_sha = builder::sha256(&raw_bytes);
    let conv_sha = builder::sha256(&reversed_bytes);

    let raw_rbf = dir.path().join("quartus_out.rbf");
    fs::write(&raw_rbf, &raw_bytes).unwrap();
    let fw_src = dir.path().join("fw.bin");
    fs::write(&fw_src, b"FIRMWARE_V1").unwrap();

    let folder_src = TemplateSource::Folder {
        path: pkg_dir.to_string_lossy().into_owned(),
    };
    let mut doc = open_package(&folder_src).expect("open minimal package");
    doc.new_rbf_path = Some(raw_rbf.to_string_lossy().into_owned());
    doc.extra_files = vec![ExtraFile {
        src: fw_src.to_string_lossy().into_owned(),
        dest: "Cores/{id}/fw.bin".into(),
    }];

    let out_zip = dir.path().join("out/dev.TestCore_1.0.1.zip");
    let saved = save_package_zip_with_known(&folder_src, &doc, &out_zip, &[])
        .expect("save package with raw .rbf and extra_files");
    assert_eq!(saved.core_id, "dev.TestCore");
    assert_eq!(
        saved.lint.errors, 0,
        "unexpected lint errors: {:?}",
        saved.lint.findings
    );
    assert_eq!(
        saved.raw_bitstream_sha256.as_deref(),
        Some(raw_sha.as_str())
    );
    assert_eq!(
        saved.converted_bitstream_sha256.as_deref(),
        Some(conv_sha.as_str())
    );
    assert_eq!(
        read_zip_entry(&out_zip, "Cores/dev.TestCore/bitstream.rbf_r"),
        Some(reversed_bytes.clone())
    );
    assert_eq!(
        read_zip_entry(&out_zip, "Cores/dev.TestCore/fw.bin"),
        Some(b"FIRMWARE_V1".to_vec())
    );

    // Reject a .rbf whose SHA-256 matches a known already-converted bitstream
    let double_rbf = dir.path().join("already_reversed.rbf");
    fs::write(&double_rbf, &reversed_bytes).unwrap();
    let mut double_doc = open_package(&folder_src).expect("reopen minimal");
    double_doc.new_rbf_path = Some(double_rbf.to_string_lossy().into_owned());
    let double_err = save_package_zip_with_known(
        &folder_src,
        &double_doc,
        &dir.path().join("out/double.zip"),
        std::slice::from_ref(&conv_sha),
    )
    .expect_err("known converted .rbf hash must be rejected");
    assert_eq!(double_err.code(), ErrorCode::InstallRefused);

    // Reject unsafe ../ traversal paths in extra_files
    for bad_dest in [
        "../escape.bin",
        "Cores/{id}/../../escape.bin",
        "/abs/path.bin",
        "OtherRoot/fw.bin",
    ] {
        let mut bad_extra_doc = open_package(&folder_src).expect("reopen for bad extra");
        bad_extra_doc.extra_files = vec![ExtraFile {
            src: fw_src.to_string_lossy().into_owned(),
            dest: bad_dest.into(),
        }];
        let err = save_package_zip_with_known(
            &folder_src,
            &bad_extra_doc,
            &dir.path().join("out/bad_extra.zip"),
            &[],
        )
        .expect_err("unsafe extra_files path must be rejected");
        assert_eq!(
            err.code(),
            ErrorCode::InstallRefused,
            "expected InstallRefused for dest {bad_dest:?}"
        );
    }
}

fn encode_tpg2_l_png(w: usize, h: usize, payload: &[u8]) -> Vec<u8> {
    let side = tpg::ladder_l(w, h)
        .into_iter()
        .find(|&s| s * s * 2 >= tpg::HDR + payload.len())
        .expect("payload fits in Tier L");
    let crc = crc32fast::hash(payload);
    let mut stream = Vec::with_capacity(tpg::HDR + payload.len());
    stream.extend_from_slice(b"TPG2");
    stream.push(tpg::MODE_L);
    stream.extend_from_slice(&[0, 0, 0]);
    stream.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    stream.extend_from_slice(&crc.to_be_bytes());
    stream.extend_from_slice(payload);

    let mut rgb = vec![0u8; w * h * 3];
    let (x0, y0) = ((w - side) / 2, (h - side) / 2);
    for (idx, chunk) in stream.chunks(2).enumerate() {
        let hi = chunk[0];
        let lo = *chunk.get(1).unwrap_or(&0);
        let val = ((hi as u16) << 8) | (lo as u16);
        let r5 = ((val >> 11) & 0x1F) as u8;
        let g6 = ((val >> 5) & 0x3F) as u8;
        let b5 = (val & 0x1F) as u8;
        let x = x0 + (idx % side);
        let y = y0 + (idx / side);
        let off = (y * w + x) * 3;
        rgb[off] = (r5 << 3) | (r5 >> 2);
        rgb[off + 1] = (g6 << 2) | (g6 >> 4);
        rgb[off + 2] = (b5 << 3) | (b5 >> 2);
    }

    let mut png_bytes = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut png_bytes, w as u32, h as u32);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(&rgb).unwrap();
    }
    png_bytes
}

fn encode_tpg2_r_rgb(w: usize, h: usize, cell: usize, payload: &[u8]) -> Vec<u8> {
    let side = tpg::ladder_r(w, h, cell)
        .expect("cell fits")
        .into_iter()
        .find(|&s| s * s * 6 / 8 >= tpg::HDR + payload.len())
        .expect("payload fits in Tier R");
    let crc = crc32fast::hash(payload);
    let mut stream = Vec::with_capacity(tpg::HDR + payload.len());
    stream.extend_from_slice(b"TPG2");
    stream.push(tpg::MODE_R);
    stream.push(if cell == 4 { 0 } else { cell as u8 });
    stream.extend_from_slice(&[0, 0]);
    stream.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    stream.extend_from_slice(&crc.to_be_bytes());
    stream.extend_from_slice(payload);

    let px = side * cell;
    let (x0, y0) = ((w - px) / 2, (h - px) / 2);
    let mut bits = Vec::with_capacity(stream.len() * 8);
    for b in stream {
        for bit in (0..8).rev() {
            bits.push((b >> bit) & 1);
        }
    }
    while !bits.len().is_multiple_of(6) {
        bits.push(0);
    }

    let mut rgb = vec![0u8; w * h * 3];
    for (ci, chunk) in bits.as_chunks::<6>().0.iter().enumerate() {
        let cx = ci % side;
        let cy = ci / side;
        let lv = [
            ((chunk[0] << 1) | chunk[1]) * 85,
            ((chunk[2] << 1) | chunk[3]) * 85,
            ((chunk[4] << 1) | chunk[5]) * 85,
        ];
        for dy in 0..cell {
            for dx in 0..cell {
                let off = ((y0 + cy * cell + dy) * w + (x0 + cx * cell + dx)) * 3;
                rgb[off..off + 3].copy_from_slice(&lv);
            }
        }
    }
    rgb
}

fn append_pocket_trailer(png_bytes: &mut Vec<u8>, author: &str, core: &str, version: &str) {
    let png_len = png_bytes.len() as u32;
    let (wa, ha): (u16, u16) = (4, 4);
    let (wb, hb): (u16, u16) = (8, 8);
    let a_size = 8 + (wa as usize) * (ha as usize) * 4;
    let b_size = 8 + (wb as usize) * (hb as usize) * 4;

    png_bytes.extend_from_slice(b" IPA");
    png_bytes.extend_from_slice(&wa.to_le_bytes());
    png_bytes.extend_from_slice(&ha.to_le_bytes());
    png_bytes.extend(vec![0xFFu8; (wa as usize) * (ha as usize) * 4]);

    let off_b = png_len + a_size as u32;
    png_bytes.extend_from_slice(b" IPA");
    png_bytes.extend_from_slice(&wb.to_le_bytes());
    png_bytes.extend_from_slice(&hb.to_le_bytes());
    png_bytes.extend(vec![0xAAu8; (wb as usize) * (hb as usize) * 4]);

    let mut foot = vec![0u8; 600];
    foot[0..4].copy_from_slice(b"\x01RPA");
    foot[4..8].copy_from_slice(&png_len.to_le_bytes());
    foot[8..12].copy_from_slice(&off_b.to_le_bytes());
    foot[12..16].copy_from_slice(&(b_size as u32).to_le_bytes());
    let put = |buf: &mut [u8], off: usize, s: &str| {
        let bytes = s.as_bytes();
        buf[off..off + bytes.len()].copy_from_slice(bytes);
    };
    put(&mut foot, 72, author);
    put(&mut foot, 104, core);
    put(&mut foot, 136, version);
    put(&mut foot, 168, "core.rbf_r");
    put(&mut foot, 424, "spectrum");
    put(&mut foot, 440, "ZX Spectrum");
    png_bytes.extend_from_slice(&foot);
}

#[test]
fn tpg2_multires_tier_l_r_resized_crc_and_pocket_trailer_roundtrip() {
    let dir = ScratchDir::new("apdt-tpg2-testkit");

    // 1. 160x144 (Game Boy) Tier L with arbitrary JSON payload + Pocket trailer
    let payload = br#"{"suite":"pocket-testkit","resolution":"160x144","ok":true}"#;
    let mut png_l = encode_tpg2_l_png(160, 144, payload);
    append_pocket_trailer(&mut png_l, "alfatreze", "SpectrumDeck", "0.3.0-m2");
    let shot_l = dir.path().join("gb_tier_l.png");
    fs::write(&shot_l, &png_l).unwrap();

    let decoded = tpg::decode_report_code_file(&shot_l, &tpg::DecodeOptions::default())
        .expect("decode 160x144 TPG2 Tier L");
    assert_eq!(decoded.tier, tpg::CarrierTier::L);
    assert_eq!((decoded.width, decoded.height), (160, 144));
    assert_eq!(
        decoded.payload_json.as_ref().unwrap()["suite"],
        "pocket-testkit"
    );
    assert!(decoded.taud_report.is_none());
    let meta = decoded.pocket_meta.expect("Pocket trailer metadata");
    assert_eq!(meta.author, "alfatreze");
    assert_eq!(meta.core, "SpectrumDeck");
    assert_eq!(meta.version, "0.3.0-m2");
    assert_eq!(meta.platform_id, "spectrum");
    assert_eq!(meta.platform_name, "ZX Spectrum");
    assert!(meta.consistent);

    // 2. 320x240 Tier R with custom cell=8, resized by 0.75x to 240x180 and decoded via native=(320,240)
    let r_payload = b"PKT1 PASS cell=8 resized=0.75";
    let native_rgb = encode_tpg2_r_rgb(320, 240, 8, r_payload);
    let (dw, dh) = (240usize, 180usize);
    let mut scaled_rgb = vec![0u8; dw * dh * 3];
    for y in 0..dh {
        for x in 0..dw {
            let sx = x * 320 / dw;
            let sy = y * 240 / dh;
            let src = (sy * 320 + sx) * 3;
            let dst = (y * dw + x) * 3;
            scaled_rgb[dst..dst + 3].copy_from_slice(&native_rgb[src..src + 3]);
        }
    }
    let shot_r = dir.path().join("resized_tier_r.png");
    {
        let mut enc = png::Encoder::new(fs::File::create(&shot_r).unwrap(), dw as u32, dh as u32);
        enc.set_color(png::ColorType::Rgb);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header()
            .unwrap()
            .write_image_data(&scaled_rgb)
            .unwrap();
    }
    let decoded_r = tpg::decode_report_code_file(
        &shot_r,
        &tpg::DecodeOptions {
            native: Some((320, 240)),
            ..tpg::DecodeOptions::default()
        },
    )
    .expect("decode resized 320x240 Tier R cell=8");
    assert_eq!(decoded_r.tier, tpg::CarrierTier::R);
    assert_eq!(
        decoded_r.payload_utf8.as_deref(),
        Some("PKT1 PASS cell=8 resized=0.75")
    );

    // 3. Corrupt pixel payload inside TPG2 Tier L block -> loud CRC failure (never guessed)
    let mut bad_rgb = vec![0u8; 160 * 144 * 3];
    let (x0, y0) = ((160 - 64) / 2, (144 - 64) / 2);
    // Write valid header bytes for 16-byte payload + wrong CRC
    let bad_head = [
        b'T', b'P', b'G', b'2', 0, 0, 0, 0, 0, 0, 0, 16, 0x12, 0x34, 0x56, 0x78,
    ];
    for (idx, chunk) in bad_head.chunks(2).enumerate() {
        let v = ((chunk[0] as u16) << 8) | (chunk[1] as u16);
        let x = x0 + (idx % 64);
        let y = y0 + (idx / 64);
        let off = (y * 160 + x) * 3;
        bad_rgb[off] = (((v >> 11) & 0x1F) as u8) << 3;
        bad_rgb[off + 1] = (((v >> 5) & 0x3F) as u8) << 2;
        bad_rgb[off + 2] = ((v & 0x1F) as u8) << 3;
    }
    let bad_path = dir.path().join("damaged.png");
    {
        let mut enc = png::Encoder::new(fs::File::create(&bad_path).unwrap(), 160, 144);
        enc.set_color(png::ColorType::Rgb);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header()
            .unwrap()
            .write_image_data(&bad_rgb)
            .unwrap();
    }
    let err = tpg::decode_report_code_file(&bad_path, &tpg::DecodeOptions::default())
        .expect_err("damaged CRC must fail loudly");
    assert_eq!(err.code(), ErrorCode::Io);
}

#[test]
fn taud_extended_tags_ct_trk_and_short_code_parity() {
    // 1. TAUD1 record with CT_TRK failure + tags 15, 17, 18, 28
    let mut rec = vec![b'T', b'D', 1, 3]; // STANDARD profile

    // Tag 3 (CT_TRK id=11, FAIL=1): changes=4, queue_len=120, lib_src=true, skip_req_pending=true
    let trk_val: u32 = 4 | (120 << 8) | (1 << 24) | (1 << 25);
    rec.extend_from_slice(&[3, 6, 11, 1]);
    rec.extend_from_slice(&trk_val.to_le_bytes());

    // Tag 15: blit_test (op=4 BLIT, level=3, res=0 PASS, stall=2%, ops_done=900)
    rec.extend_from_slice(&[15, 6, 4, 3, 0, 2]);
    rec.extend_from_slice(&900u16.to_le_bytes());

    // Tag 17: wviz_cfg (scope, preset=2, bands=16, ease=3 spring, hold=450ms)
    rec.extend_from_slice(&[17, 13, 1, 2, 16, 3, 5, 6, 1, 1]);
    rec.extend_from_slice(&450u16.to_le_bytes());
    rec.extend_from_slice(&[4, 2, 3]);

    // Tag 18: meter_sweep (id=14 CHLADNI, busy=320, stall=12, cpu=44, under=0, growth=1, full=1)
    rec.extend_from_slice(&[18, 9, 14]);
    rec.extend_from_slice(&320u16.to_le_bytes());
    rec.extend_from_slice(&12u16.to_le_bytes());
    rec.extend_from_slice(&[44, 0, 1, 1]);

    // Tag 28: track_info (which=0 playing, field=1, "codec\0FLAC 24/96")
    let ti = b"\x00\x01codec\0FLAC 24/96";
    rec.extend_from_slice(&[28, ti.len() as u8]);
    rec.extend_from_slice(ti);

    let crc = crc32fast::hash(&rec);
    rec.extend_from_slice(&crc.to_le_bytes());

    let parsed = taud::parse_record(&rec).expect("parse extended TAUD1 tags");
    assert_eq!(parsed.tests[0].id, 11);
    assert_eq!(parsed.tests[0].result, "FAIL");
    assert_eq!(parsed.tests[0].changes_done, Some(4));
    assert_eq!(parsed.tests[0].queue_len, Some(120));
    assert_eq!(parsed.tests[0].lib_src, Some(true));
    assert_eq!(parsed.tests[0].skip_req_pending, Some(true));

    assert_eq!(parsed.entries.blit_test.len(), 1);
    assert_eq!(parsed.entries.blit_test[0].op, "BLIT");
    assert_eq!(parsed.entries.blit_test[0].ops_done, 900);

    let wviz = parsed.entries.wviz_cfg.expect("wviz_cfg present");
    assert_eq!(wviz.mode, "scope");
    assert_eq!(wviz.preset, Some(2));
    assert_eq!(wviz.ease_mode, "spring");
    assert_eq!(wviz.peak_hold_ms, 450);

    assert_eq!(parsed.entries.meter_sweep[0].meter, "CHLADNI");
    assert_eq!(parsed.entries.meter_sweep[0].sdram_busy_permille, 320);

    assert_eq!(parsed.entries.track_info[0].which, "playing");
    assert_eq!(parsed.entries.track_info[0].label, "codec");
    assert_eq!(parsed.entries.track_info[0].value, "FLAC 24/96");

    // 2. 36-char Crockford Base32 short code round-trip + typo rejection
    let words = [
        1 | (2 << 4) | (3 << 7) | (1 << 15),
        (1 << 0) | (1 << 13),
        12 | (45 << 9),
        15 | (7 << 24),
    ];
    let code = taud::encode_short_code(words, 0xDEAD_BEEF);
    assert_eq!(code.len(), 36);
    // Group with dashes & lowercase + ambiguous O/I/L substitutions
    let noisy = format!(
        "{}-{}-{}-{}",
        code[..9].to_ascii_lowercase().replace('0', "o"),
        code[9..18].replace('1', "i"),
        code[18..27].replace('1', "l"),
        &code[27..]
    );
    let sc = taud::parse_short_code(&noisy).expect("parse normalized short code");
    assert_eq!(sc.bitstream, "DEADBEEF");
    assert_eq!(sc.check.profile, "QUICK");
    assert_eq!(
        sc.check.passed,
        vec!["SDRAM window test", "Blit storm (30 s)"]
    );

    let mut bad = code.as_bytes().to_vec();
    bad[0] = if bad[0] == b'0' { b'2' } else { b'0' };
    let bad_err =
        taud::parse_short_code(&String::from_utf8(bad).unwrap()).expect_err("typo fails CRC16");
    assert_eq!(bad_err.code(), ErrorCode::InvalidTaudRecord);
}

#[test]
fn core_install_removes_only_the_appledouble_sidecars_of_files_it_wrote() {
    let dir = ScratchDir::new("apdt-core-install-ad");
    let pkg_dir = dir.path().join("pkg");
    create_minimal_core_package(&pkg_dir);
    let packed =
        core_pack::pack_folder(&pkg_dir, &dir.path().join("zips"), Limits::default()).unwrap();
    let card = dir.path().join("card");
    fs::create_dir_all(card.join("Cores/dev.TestCore")).unwrap();
    fs::create_dir_all(card.join("Platforms")).unwrap();
    // As macOS leaves them beside copied files, plus an unrelated user file that must stay.
    fs::write(card.join("Cores/dev.TestCore/._core.json"), b"ad").unwrap();
    fs::write(card.join("Platforms/._test.json"), b"ad").unwrap();
    fs::write(card.join("Platforms/._unrelated.txt"), b"keep").unwrap();

    let plan = core_install::plan_install(&packed.zip, &card).unwrap();
    let report = core_install::execute_install(
        &packed.zip,
        &card,
        &dir.path().join("backups"),
        &plan.id,
        "20261201-130000",
    )
    .unwrap();
    assert!(!card.join("Cores/dev.TestCore/._core.json").exists());
    assert!(!card.join("Platforms/._test.json").exists());
    assert!(card.join("Platforms/._unrelated.txt").exists());
    assert_eq!(report.appledouble_removed, 2);
}
