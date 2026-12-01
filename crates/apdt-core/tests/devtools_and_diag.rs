//! Integration tests for APDT developer tools and diagnostics modules:
//! `openfpga_submit`, `package_editor`, `card_role`, `build_series`, `core_lint`,
//! `core_install`, `diag`, and `taud`.

use apdt_core::{
    ErrorCode, build_series,
    builder::TemplateSource,
    card_role::{self, Role},
    core_install, core_lint, core_pack,
    core_package::Limits,
    diag,
    openfpga_submit::{
        LIBRARY_REPO, SubmissionDraft, format_new_core_issue, parse_github_repo,
        prefilled_browser_url, prepare_submission,
    },
    package_editor::{open_package, save_package_zip},
    taud,
};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use serde_json::json;
use std::{
    fs,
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
    let core_dir = root.join("Cores/dev.TestCore");
    let plat_dir = root.join("Platforms");
    fs::create_dir_all(&core_dir).expect("create Cores/dev.TestCore");
    fs::create_dir_all(&plat_dir).expect("create Platforms");

    let core_json = json!({
        "core": {
            "metadata": {
                "platform_ids": ["test"],
                "shortname": "TestCore",
                "author": "dev",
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
