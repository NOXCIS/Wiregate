// `tc_shim` - a drop-in replacement for /sbin/tc used by the parity harness.
//
// Goals:
//   1. Record every invocation's argv (one line per call, NUL-separated
//      between args, newline-terminated between calls) to `$TC_SHIM_LOG`.
//   2. Serve deterministic stdout for read-only tc subcommands (qdisc show,
//      class show, filter show) from a fixture directory so that the binary
//      under test takes the same control-flow path each run.
//   3. Exit 0 for write subcommands (add, change, replace, del) after
//      recording argv.
//   4. Never invoke the real tc or any shell; every operation is a pure
//      function of the shim's argv + fixture directory.
//
// Environment:
//   TC_SHIM_LOG       path to append argv records to (required).
//   TC_SHIM_FIXTURES  optional directory of <key>.out files where <key> is
//                     the argv joined by '_' with non-alnum replaced by '_'.
//                     If a matching file exists its contents are written to
//                     stdout for read subcommands; otherwise empty output.
//   TC_SHIM_FAIL      optional semicolon list of argv substring markers. Any
//                     invocation whose full argv contains a marker exits 1.
//
// Deterministic behaviour is essential: the same argv must always produce
// the same stdout/stderr/exit code, otherwise the parity diff is noise.

use std::env;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::PathBuf;
use std::process::ExitCode;

fn main() -> ExitCode {
    let argv: Vec<String> = env::args().skip(1).collect();
    if let Err(e) = record(&argv) {
        eprintln!("tc_shim: failed to record argv: {e}");
        return ExitCode::from(2);
    }

    if fail_requested(&argv) {
        // Match tc's usual "what went wrong" shape, minimal but non-empty.
        eprint!("RTNETLINK answers: Operation not permitted\n");
        return ExitCode::from(1);
    }

    if is_read_subcommand(&argv) {
        if let Some(body) = fixture_for(&argv) {
            let _ = std::io::stdout().write_all(body.as_bytes());
        }
        return ExitCode::SUCCESS;
    }

    // Write subcommands: record only; exit 0.
    ExitCode::SUCCESS
}

fn record(argv: &[String]) -> std::io::Result<()> {
    let log = match env::var_os("TC_SHIM_LOG") {
        Some(v) => PathBuf::from(v),
        None => return Ok(()), // silent if unconfigured
    };
    let mut f = OpenOptions::new().create(true).append(true).open(log)?;
    let joined = argv.join(" ");
    writeln!(f, "{joined}")
}

fn fail_requested(argv: &[String]) -> bool {
    let Some(markers) = env::var_os("TC_SHIM_FAIL") else {
        return false;
    };
    let Some(markers) = markers.to_str() else { return false };
    let joined = argv.join(" ");
    markers
        .split(';')
        .filter(|m| !m.is_empty())
        .any(|m| joined.contains(m))
}

fn is_read_subcommand(argv: &[String]) -> bool {
    // Pattern matches `tc <obj> show ...` where obj is qdisc|class|filter.
    let obj = argv.iter().position(|a| {
        matches!(a.as_str(), "qdisc" | "class" | "filter")
    });
    let show = argv.iter().position(|a| a == "show");
    matches!((obj, show), (Some(i), Some(j)) if j == i + 1)
}

fn fixture_for(argv: &[String]) -> Option<String> {
    let dir = env::var_os("TC_SHIM_FIXTURES").map(PathBuf::from)?;
    let key = key_for_argv(argv);
    let path = dir.join(format!("{key}.out"));
    std::fs::read_to_string(path).ok()
}

fn key_for_argv(argv: &[String]) -> String {
    let mut s = String::new();
    for (i, a) in argv.iter().enumerate() {
        if i > 0 {
            s.push('_');
        }
        for c in a.chars() {
            if c.is_ascii_alphanumeric() {
                s.push(c);
            } else {
                s.push('_');
            }
        }
    }
    s
}
