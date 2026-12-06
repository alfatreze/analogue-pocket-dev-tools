use apdt_core::{
    TauError,
    jtag::{JtagFlashInput, JtagProbeInput, jtag_flash, jtag_probe, parse_jtagconfig},
    quartus_fit::{self, CmdOut, QuartusVmConfig, SshConn, SshTransport},
};
use std::{
    cell::RefCell,
    fs,
    path::{Path, PathBuf},
};

const POCKET_CHAIN: &str = "1) USB-Blaster [1-1.2]\n  02B050DD   5CEBA4(.|ES)/5CEFA4\n";
const OTHER_CHAIN: &str = "1) USB-Blaster [1-1.2]\n  020D10DD   EP3C25/EP4CE22\n";

struct Scratch(PathBuf);
impl Scratch {
    fn new(tag: &str) -> Self {
        let p = std::env::temp_dir().join(format!(
            "apdt-jtag-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&p).unwrap();
        Self(p)
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct Mock {
    jtagconfig: String,
    pgm_exit: i32,
    scripts: RefCell<Vec<String>>,
    uploads: RefCell<Vec<(String, Vec<String>)>>,
}
impl Mock {
    fn new(jtagconfig: &str, pgm_exit: i32) -> Self {
        Self {
            jtagconfig: jtagconfig.into(),
            pgm_exit,
            scripts: RefCell::new(vec![]),
            uploads: RefCell::new(vec![]),
        }
    }
}
impl SshTransport for Mock {
    fn run_ssh(&self, _: &SshConn, script: &str) -> Result<CmdOut, TauError> {
        self.scripts.borrow_mut().push(script.to_string());
        let stdout = if script.contains("---APDT_JTAG_START---") {
            format!(
                "---APDT_JTAG_START---\n{}---APDT_JTAG_END---\n",
                self.jtagconfig
            )
        } else if script.contains("APDT_PGM_EXIT") {
            format!(
                "Info: Quartus Prime Programmer was successful\nAPDT_PGM_EXIT={}\n",
                self.pgm_exit
            )
        } else {
            String::new()
        };
        Ok(CmdOut {
            status: 0,
            stdout,
            stderr: String::new(),
        })
    }
    fn rsync_upload(
        &self,
        _: &SshConn,
        local: &Path,
        remote: &str,
        _: &[String],
    ) -> Result<(), TauError> {
        let names = fs::read_dir(local)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        self.uploads.borrow_mut().push((remote.to_string(), names));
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

fn cfg() -> Scratch {
    let c = Scratch::new("cfg");
    quartus_fit::write_vm_config(
        &c.0,
        &QuartusVmConfig {
            host: Some("user@vm".into()),
            ..Default::default()
        },
    )
    .unwrap();
    c
}

fn sof(dir: &Scratch) -> String {
    let p = dir.0.join("ap_core.sof");
    fs::write(&p, b"SOF-bytes").unwrap();
    p.to_string_lossy().into_owned()
}

#[test]
fn parses_cables_and_devices() {
    let c = parse_jtagconfig(POCKET_CHAIN);
    assert_eq!(c.len(), 1);
    assert_eq!(c[0].name, "USB-Blaster [1-1.2]");
    assert_eq!(c[0].devices[0].idcode, "02B050DD");
    assert!(c[0].devices[0].name.starts_with("5CEBA4"));
    assert!(parse_jtagconfig("No JTAG hardware available\n").is_empty());
}

#[test]
fn probe_finds_the_pocket_idcode() {
    let cfg = cfg();
    let r = jtag_probe(
        &Mock::new(POCKET_CHAIN, 0),
        &cfg.0,
        &JtagProbeInput::default(),
    )
    .unwrap();
    assert!(r.cable_found && r.device_found);
    assert_eq!(r.device_cable.as_deref(), Some("USB-Blaster [1-1.2]"));
    assert_eq!(r.expected_idcode, "02B050DD");

    let r = jtag_probe(
        &Mock::new(OTHER_CHAIN, 0),
        &cfg.0,
        &JtagProbeInput {
            idcode: Some("0x020d10dd".into()),
            ..Default::default()
        },
    )
    .unwrap();
    assert!(r.device_found, "custom idcode, case-insensitive, 0x prefix");

    let r = jtag_probe(
        &Mock::new(OTHER_CHAIN, 0),
        &cfg.0,
        &JtagProbeInput::default(),
    )
    .unwrap();
    assert!(r.cable_found && !r.device_found);
    assert!(r.message.contains("02B050DD"));
    let r = jtag_probe(&Mock::new("", 0), &cfg.0, &JtagProbeInput::default()).unwrap();
    assert!(!r.cable_found);
    assert!(
        jtag_probe(
            &Mock::new("", 0),
            &cfg.0,
            &JtagProbeInput {
                idcode: Some("xyz".into()),
                ..Default::default()
            }
        )
        .is_err()
    );
}

#[test]
fn flash_uploads_the_sof_and_programs_the_probed_cable() {
    let cfg = cfg();
    let work = Scratch::new("sof");
    let mock = Mock::new(POCKET_CHAIN, 0);
    let r = jtag_flash(
        &mock,
        &cfg.0,
        &JtagFlashInput {
            sof: sof(&work),
            ..Default::default()
        },
    )
    .unwrap();
    assert!(r.success && r.idcode_checked);
    assert_eq!(r.cable, "USB-Blaster [1-1.2]");
    let ups = mock.uploads.borrow();
    assert_eq!(ups.len(), 1);
    assert!(ups[0].0.contains("/jtag/"));
    assert_eq!(ups[0].1, vec!["ap_core.sof".to_string()]);
    let pgm = mock.scripts.borrow().last().unwrap().clone();
    assert!(pgm.contains("-m jtag"));
    assert!(pgm.contains("'USB-Blaster [1-1.2]'"));
    assert!(pgm.contains("'p;ap_core.sof'"));
    assert!(pgm.contains("rm -rf"));
}

#[test]
fn flash_refuses_without_the_expected_device_unless_told_not_to() {
    let cfg = cfg();
    let work = Scratch::new("sof2");
    let mock = Mock::new(OTHER_CHAIN, 0);
    let input = JtagFlashInput {
        sof: sof(&work),
        ..Default::default()
    };
    let err = jtag_flash(&mock, &cfg.0, &input).unwrap_err();
    assert!(err.to_string().contains("nothing was programmed"), "{err}");
    assert!(mock.uploads.borrow().is_empty());
    let forced = JtagFlashInput {
        skip_idcode_check: true,
        ..input
    };
    let r = jtag_flash(&mock, &cfg.0, &forced).unwrap();
    assert!(r.success && !r.idcode_checked);
    assert_eq!(mock.uploads.borrow().len(), 1);
}

#[test]
fn flash_reports_programmer_failure_and_validates_input() {
    let cfg = cfg();
    let work = Scratch::new("sof3");
    let r = jtag_flash(
        &Mock::new(POCKET_CHAIN, 2),
        &cfg.0,
        &JtagFlashInput {
            sof: sof(&work),
            ..Default::default()
        },
    )
    .unwrap();
    assert!(!r.success);
    assert_eq!(r.exit_code, 2);

    let txt = work.0.join("x.txt");
    fs::write(&txt, "x").unwrap();
    for bad in [txt.to_string_lossy().into_owned(), "/no/such.sof".into()] {
        let err = jtag_flash(
            &Mock::new(POCKET_CHAIN, 0),
            &cfg.0,
            &JtagFlashInput {
                sof: bad,
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(err.to_string().contains(".sof"), "{err}");
    }
    let err = jtag_flash(
        &Mock::new(POCKET_CHAIN, 0),
        &cfg.0,
        &JtagFlashInput {
            sof: sof(&work),
            cable: Some("x; rm -rf /".into()),
            ..Default::default()
        },
    )
    .unwrap_err();
    assert!(err.to_string().contains("cable"), "{err}");
}
