//! `--set-param [SCOPE:]NAME=VALUE`: override a (nested) module parameter without editing the
//! tree by hand. Two methods share one grammar:
//!
//! * `qsf` (default): `set_parameter -name NAME VALUE [-to SCOPE]` lines in the QSF. The sources
//!   stay untouched. After the compile, the map report is checked for the value.
//! * `source`: rewrites the default value of the one matching `parameter` declaration in the VM
//!   copy of the sources (`SCOPE` is the module name). Fails unless exactly one declaration matches.

use crate::{ErrorCode, TauError, quartus_fit::shell_quote};

/// Method used to apply parameter overrides.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParamVia {
    Qsf,
    Source,
}

pub fn parse_via(raw: Option<&str>) -> Result<ParamVia, TauError> {
    match raw.map(str::trim).filter(|s| !s.is_empty()) {
        None | Some("qsf") => Ok(ParamVia::Qsf),
        Some("source") => Ok(ParamVia::Source),
        Some(other) => Err(TauError::e(
            ErrorCode::InvalidPathReference,
            format!("invalid set_param_via '{other}' (expected 'qsf' or 'source')."),
        )),
    }
}

/// One validated override.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SetParam {
    /// Instance path (`qsf`) or module name (`source`); `None` = the top-level entity (`qsf`) or
    /// the only declaration of that name (`source`).
    pub scope: Option<String>,
    pub name: String,
    pub value: String,
}

impl SetParam {
    /// Canonical `[SCOPE:]NAME=VALUE` text.
    pub fn text(&self) -> String {
        match &self.scope {
            Some(s) => format!("{s}:{}={}", self.name, self.value),
            None => format!("{}={}", self.name, self.value),
        }
    }
}

fn bad(raw: &str, why: &str) -> TauError {
    TauError::e(
        ErrorCode::InvalidPathReference,
        format!("invalid --set-param '{raw}': {why}."),
    )
}

/// Parses `[SCOPE:]NAME=VALUE`. The name is the text after the last `:` of the left side, so a
/// scope may itself be a hierarchy path such as `top:u1|core:u2`.
pub fn validate_set_param(raw: &str, via: ParamVia) -> Result<SetParam, TauError> {
    let Some((left, value)) = raw.split_once('=') else {
        return Err(bad(raw, "expected [SCOPE:]NAME=VALUE"));
    };
    let (scope, name) = match left.rsplit_once(':') {
        Some((s, n)) => (Some(s.trim()), n.trim()),
        None => (None, left.trim()),
    };
    let ident = |s: &str| {
        s.chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$')
    };
    if !ident(name) {
        return Err(bad(raw, "the parameter name must be a Verilog identifier"));
    }
    if let Some(s) = scope
        && (s.is_empty()
            || !s.chars().all(|c| {
                c.is_ascii_alphanumeric() || matches!(c, '_' | '$' | '|' | ':' | '[' | ']' | '.')
            }))
    {
        return Err(bad(
            raw,
            "the scope may only contain letters, digits and _ $ | : [ ] .",
        ));
    }
    let value = value.trim();
    let value_ok = !value.is_empty()
        && value.len() <= 64
        && value.chars().all(|c| {
            c.is_ascii_alphanumeric()
                || matches!(c, '_' | '.' | '+' | '-')
                || (via == ParamVia::Source && c == '\'')
        });
    if !value_ok {
        return Err(bad(
            raw,
            match via {
                ParamVia::Qsf => "the value must be a plain number or identifier",
                ParamVia::Source => {
                    "the value may only contain letters, digits, _ . + - and ' (Verilog literal)"
                }
            },
        ));
    }
    Ok(SetParam {
        scope: scope.map(str::to_string),
        name: name.to_string(),
        value: value.to_string(),
    })
}

pub fn validate_all(raw: &[String], via: ParamVia) -> Result<Vec<SetParam>, TauError> {
    raw.iter().map(|r| validate_set_param(r, via)).collect()
}

/// Prep snippet (runs on the VM in the project directory): rewrites the managed `set_parameter`
/// block of the QSF. `qsf_name` is the QSF file name, or `None` to use the first `*.qsf`.
pub fn qsf_snippet(qsf_name: Option<&str>, params: &[SetParam]) -> String {
    if params.is_empty() {
        return String::new();
    }
    let mut out = match qsf_name {
        Some(q) => format!("APDT_QSF={}\n", shell_quote(q)),
        None => "APDT_QSF=$(ls -1 *.qsf 2>/dev/null | head -n 1)\n".to_string(),
    };
    out.push_str(
        "if [ -z \"$APDT_QSF\" ] || [ ! -f \"$APDT_QSF\" ]; then\n\
         printf 'apdt --set-param: no .qsf found in %s\\n' \"$(pwd)\" >&2\n\
         exit 1\n\
         fi\n\
         awk '/^# apdt:set_param:begin$/{skip=1;next} /^# apdt:set_param:end$/{skip=0;next} !skip{print}' \"$APDT_QSF\" > \"$APDT_QSF.apdt.tmp\" && mv \"$APDT_QSF.apdt.tmp\" \"$APDT_QSF\"\n\
         {\n\
         echo '# apdt:set_param:begin'\n",
    );
    for p in params {
        let line = match &p.scope {
            Some(s) => format!("set_parameter -name {} {} -to {}", p.name, p.value, s),
            None => format!("set_parameter -name {} {}", p.name, p.value),
        };
        out.push_str(&format!("printf '%s\\n' {}\n", shell_quote(&line)));
    }
    out.push_str("echo '# apdt:set_param:end'\n} >> \"$APDT_QSF\"\n");
    out
}

const SOURCE_PY: &str = include_str!("quartus_param.py");

/// Prep snippet for the `source` method. `verilog_files` limits the search to those files.
pub fn source_snippet(params: &[SetParam], verilog_files: &[String]) -> String {
    if params.is_empty() {
        return String::new();
    }
    let mut args = String::new();
    for f in verilog_files {
        args.push(' ');
        args.push_str(&shell_quote(&format!("--file={f}")));
    }
    for p in params {
        args.push(' ');
        args.push_str(&shell_quote(&format!(
            "{}\t{}\t{}",
            p.scope.as_deref().unwrap_or(""),
            p.name,
            p.value
        )));
    }
    format!(
        "if ! command -v python3 >/dev/null 2>&1; then echo 'apdt --set-param-via source: python3 is required on the VM' >&2; exit 1; fi\n\
         python3 -__ARGS__ <<'__APDT_PARAM_PY__' || exit 1\n\
         {SOURCE_PY}\n\
         __APDT_PARAM_PY__\n"
    )
    .replace("__ARGS__", &args)
}

/// Commands that run after the compile (same shell, project directory) and append one line per
/// parameter to the log: `confirmed`, or a `Warning (apdt)` when the map report does not list the
/// requested value. Never changes the compile's exit status.
pub fn verify_snippet(params: &[SetParam]) -> String {
    if params.is_empty() {
        return String::new();
    }
    let mut out = String::from(
        "APDT_MAPRPT=$(find . -maxdepth 3 -name '*.map.rpt' -exec ls -t {} + 2>/dev/null | head -n 1); \
         apdt_param_check() { \
         if [ -z \"$APDT_MAPRPT\" ]; then echo \"Warning (apdt): set-param $1=$2 not confirmed: no map report found\"; return 0; fi; \
         GOT=$(awk -F';' -v n=\"$1\" '{k=$2; gsub(/^ +| +$/,\"\",k); if (k==n) {v=$3; gsub(/^ +| +$/,\"\",v); print v}}' \"$APDT_MAPRPT\" | sort -u | tr '\\n' ' '); \
         case \" $GOT \" in \
         *\" $2 \"*) echo \"apdt: set-param $1=$2 confirmed in the map report\" ;; \
         \"  \") echo \"Warning (apdt): set-param $1=$2 not confirmed: no parameter table lists $1 (a localparam or inlined constant cannot be overridden)\" ;; \
         *) echo \"Warning (apdt): set-param $1=$2 not confirmed: the map report lists $GOT\" ;; \
         esac; }; ",
    );
    for p in params {
        out.push_str(&format!(
            "apdt_param_check {} {}; ",
            shell_quote(&p.name),
            shell_quote(&p.value)
        ));
    }
    out
}
