//! `--set-param`: validation, and the generated snippets executed for real in a local `sh`
//! against temp directories (no VM).

#![cfg(unix)]

use apdt_core::quartus_param::{
    ParamVia, qsf_snippet, source_snippet, validate_all, validate_set_param, verify_snippet,
};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicU64, Ordering},
};

static N: AtomicU64 = AtomicU64::new(0);

fn tmp() -> PathBuf {
    let p = std::env::temp_dir().join(format!(
        "apdt-param-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    fs::create_dir_all(&p).unwrap();
    p
}

fn sh(dir: &Path, script: &str) -> (i32, String, String) {
    let o = Command::new("sh")
        .arg("-c")
        .arg(script)
        .current_dir(dir)
        .output()
        .unwrap();
    (
        o.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&o.stdout).into_owned(),
        String::from_utf8_lossy(&o.stderr).into_owned(),
    )
}

fn parse(raw: &str, via: ParamVia) -> apdt_core::quartus_param::SetParam {
    validate_set_param(raw, via).unwrap()
}

#[test]
fn grammar_accepts_scopes_and_rejects_unsafe_text() {
    let p = parse("POLY_SEQ=3", ParamVia::Qsf);
    assert_eq!(
        (p.scope, p.name.as_str(), p.value.as_str()),
        (None, "POLY_SEQ", "3")
    );
    let p = parse("top:u_gpu|raster:u1:POLY_SEQ = 0.5", ParamVia::Qsf);
    assert_eq!(p.scope.as_deref(), Some("top:u_gpu|raster:u1"));
    assert_eq!((p.name.as_str(), p.value.as_str()), ("POLY_SEQ", "0.5"));
    assert_eq!(p.text(), "top:u_gpu|raster:u1:POLY_SEQ=0.5");
    assert_eq!(parse("m:W=8'd5", ParamVia::Source).value, "8'd5");

    for bad in [
        "POLY_SEQ", "=3", "1BAD=3", "A B=3", "A=", "A=3;rm", "A=$(x)", "A=\"x\"", "s;x:A=1", ":A=1",
    ] {
        assert!(validate_set_param(bad, ParamVia::Qsf).is_err(), "{bad}");
    }
    assert!(
        validate_set_param("W=8'd5", ParamVia::Qsf).is_err(),
        "a Verilog literal is only for the source method"
    );
    assert!(validate_all(&["A=1".into(), "B".into()], ParamVia::Qsf).is_err());
}

#[test]
fn qsf_snippet_writes_one_managed_block_and_replaces_it_on_rerun() {
    let d = tmp();
    fs::write(d.join("core.qsf"), "set_global_assignment -name SEED 1\n").unwrap();
    let ps = |v: &[&str]| {
        v.iter()
            .map(|r| parse(r, ParamVia::Qsf))
            .collect::<Vec<_>>()
    };
    let first = qsf_snippet(Some("core.qsf"), &ps(&["POLY_SEQ=3", "u1|g:WIDTH=8"]));
    let (code, _, err) = sh(&d, &first);
    assert_eq!(code, 0, "{err}");
    let qsf = fs::read_to_string(d.join("core.qsf")).unwrap();
    assert!(qsf.contains("set_global_assignment -name SEED 1"));
    assert!(qsf.contains("set_parameter -name POLY_SEQ 3\n"), "{qsf}");
    assert!(
        qsf.contains("set_parameter -name WIDTH 8 -to u1|g\n"),
        "{qsf}"
    );
    // A rerun on the same directory replaces the block instead of stacking it.
    let second = qsf_snippet(Some("core.qsf"), &ps(&["POLY_SEQ=5"]));
    assert_eq!(sh(&d, &second).0, 0);
    let qsf = fs::read_to_string(d.join("core.qsf")).unwrap();
    assert_eq!(qsf.matches("apdt:set_param:begin").count(), 1);
    assert!(qsf.contains("POLY_SEQ 5") && !qsf.contains("POLY_SEQ 3") && !qsf.contains("WIDTH"));
    // No QSF at all is an error, not a silent no-op.
    let empty = tmp();
    let (code, _, err) = sh(&empty, &first);
    assert_eq!(code, 1);
    assert!(err.contains("no .qsf"), "{err}");
}

const NESTED_V: &str = "\
module leaf #(parameter WIDTH = 4, parameter integer POLY_SEQ = 1 /* c */) (input a);\n\
  localparam DEPTH = 2; // localparam is never touched\n\
endmodule\n\
module top;\n\
  parameter MODE = 0;\n\
  leaf #(.POLY_SEQ(9)) u (.a(1'b0));\n\
endmodule\n";

fn have_python() -> bool {
    Command::new("python3").arg("--version").output().is_ok()
}

#[test]
fn source_method_rewrites_exactly_one_declaration() {
    if !have_python() {
        return;
    }
    let d = tmp();
    fs::write(d.join("a.v"), NESTED_V).unwrap();
    let ps = vec![
        parse("POLY_SEQ=3", ParamVia::Source),
        parse("top:MODE=8'd2", ParamVia::Source),
    ];
    let (code, out, err) = sh(&d, &source_snippet(&ps, &[]));
    assert_eq!(code, 0, "{err}");
    assert!(
        out.contains("set-param POLY_SEQ=3 in a.v:1 (was 1)"),
        "{out}"
    );
    let v = fs::read_to_string(d.join("a.v")).unwrap();
    assert!(v.contains("parameter integer POLY_SEQ = 3 /* c */"), "{v}");
    assert!(v.contains("parameter MODE = 8'd2;"), "{v}");
    assert!(v.contains(".POLY_SEQ(9)"), "instance overrides stay: {v}");
    assert!(v.contains("localparam DEPTH = 2;"));
}

#[test]
fn source_method_refuses_unknown_ambiguous_and_local_parameters_without_writing() {
    if !have_python() {
        return;
    }
    let d = tmp();
    fs::write(d.join("a.v"), NESTED_V).unwrap();
    fs::write(
        d.join("b.sv"),
        "module other #(parameter WIDTH = 16) ();\nendmodule\n",
    )
    .unwrap();
    let before = fs::read_to_string(d.join("a.v")).unwrap();

    // WIDTH is declared in two modules: ambiguous until scoped.
    let (code, _, err) = sh(
        &d,
        &source_snippet(&[parse("WIDTH=2", ParamVia::Source)], &[]),
    );
    assert_eq!(code, 1);
    assert!(
        err.contains("declared 2 times") && err.contains("MODULE:WIDTH"),
        "{err}"
    );
    // A localparam cannot be overridden.
    let (code, _, err) = sh(
        &d,
        &source_snippet(&[parse("DEPTH=1", ParamVia::Source)], &[]),
    );
    assert_eq!(code, 1);
    assert!(err.contains("no declaration of parameter DEPTH"), "{err}");
    // One failing spec leaves every file untouched, even when another spec would match.
    let two = [
        parse("POLY_SEQ=3", ParamVia::Source),
        parse("MISSING=1", ParamVia::Source),
    ];
    assert_eq!(sh(&d, &source_snippet(&two, &[])).0, 1);
    assert_eq!(fs::read_to_string(d.join("a.v")).unwrap(), before);
    // Scoped, it works; a file list limits the search.
    let scoped = [parse("other:WIDTH=2", ParamVia::Source)];
    assert_eq!(sh(&d, &source_snippet(&scoped, &[])).0, 0);
    assert!(
        fs::read_to_string(d.join("b.sv"))
            .unwrap()
            .contains("WIDTH = 2")
    );
    let (code, _, _) = sh(
        &d,
        &source_snippet(
            &[parse("POLY_SEQ=4", ParamVia::Source)],
            &["b.sv".to_string()],
        ),
    );
    assert_eq!(code, 1, "POLY_SEQ is not in b.sv");
}

#[test]
fn verify_snippet_reports_confirmed_and_unconfirmed_without_failing() {
    let d = tmp();
    fs::write(
        d.join("p.map.rpt"),
        "; Parameter Name ; Value ; Type ;\n; POLY_SEQ       ; 5     ; Signed Integer ;\n; WIDTH ; 00001000 ; Unsigned Binary ;\n",
    )
    .unwrap();
    let ps = [
        parse("POLY_SEQ=5", ParamVia::Qsf),
        parse("POLY_SEQ=7", ParamVia::Qsf),
        parse("WIDTH=8", ParamVia::Qsf),
        parse("GONE=1", ParamVia::Qsf),
    ];
    let script = format!("false; APDT_RC=$?; {}exit $APDT_RC", verify_snippet(&ps));
    let (code, out, err) = sh(&d, &script);
    assert_eq!(code, 1, "the compile's exit status is preserved: {err}");
    assert!(out.contains("set-param POLY_SEQ=5 confirmed"), "{out}");
    assert!(
        out.contains("POLY_SEQ=7 not confirmed: the map report lists 5"),
        "{out}"
    );
    assert!(
        out.contains("WIDTH=8 not confirmed: the map report lists 00001000"),
        "{out}"
    );
    assert!(
        out.contains("GONE=1 not confirmed: no parameter table lists GONE"),
        "{out}"
    );
    let empty = tmp();
    let (_, out, _) = sh(&empty, &script);
    assert!(out.contains("no map report found"), "{out}");
}
