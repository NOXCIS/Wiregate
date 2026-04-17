// Argv / stdout / log / exit-code diff harness.
//
// Given a corpus of argv scenarios, run both the Go and Rust builds of a
// binary under test (traffic-weir, torflux, healthcheck) against the `tc_shim`
// fixture tree and assert that every observable output matches byte-for-byte
// once timestamps are normalised.
//
// Usage:
//   diff_runner \
//       --go    /app/traffic-weir-go \
//       --rust  /app/traffic-weir-rust \
//       --corpus Src/rust/parity/corpora/traffic_weir \
//       --fixtures Src/rust/parity/corpora/tc_fixtures \
//       [--workdir /tmp/parity]
//
// Corpus layout (one scenario per directory):
//   <corpus>/<name>/argv.txt      # one flag per line
//   <corpus>/<name>/allow.txt     # optional list of expected-divergences,
//                                 #  one regex per line, applied to both
//                                 #  streams before diffing (rare).
//
// Each scenario produces an artefact dir with the raw streams from both
// sides and a unified diff if anything differs. Exit 0 means all scenarios
// agreed; exit 1 means at least one divergence.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

#[derive(Default)]
struct Args {
    go: PathBuf,
    rust: PathBuf,
    corpus: PathBuf,
    fixtures: Option<PathBuf>,
    workdir: Option<PathBuf>,
    shim: Option<PathBuf>,
}

fn usage() -> ! {
    eprintln!(
        "diff_runner --go PATH --rust PATH --corpus DIR [--fixtures DIR] \
         [--workdir DIR] [--shim PATH]"
    );
    std::process::exit(2);
}

fn parse_args() -> Args {
    let mut it = std::env::args().skip(1);
    let mut a = Args::default();
    while let Some(f) = it.next() {
        macro_rules! next_val {
            () => {
                it.next().unwrap_or_else(|| usage())
            };
        }
        match f.as_str() {
            "--go" => a.go = PathBuf::from(next_val!()),
            "--rust" => a.rust = PathBuf::from(next_val!()),
            "--corpus" => a.corpus = PathBuf::from(next_val!()),
            "--fixtures" => a.fixtures = Some(PathBuf::from(next_val!())),
            "--workdir" => a.workdir = Some(PathBuf::from(next_val!())),
            "--shim" => a.shim = Some(PathBuf::from(next_val!())),
            "-h" | "--help" => usage(),
            _ => {
                eprintln!("unknown flag: {f}");
                usage();
            }
        }
    }
    if a.go.as_os_str().is_empty() || a.rust.as_os_str().is_empty()
        || a.corpus.as_os_str().is_empty()
    {
        usage();
    }
    a
}

fn main() -> ExitCode {
    let args = parse_args();
    let workdir = args
        .workdir
        .clone()
        .unwrap_or_else(|| PathBuf::from("/tmp/parity"));
    if let Err(e) = fs::create_dir_all(&workdir) {
        eprintln!("cannot create workdir {}: {e}", workdir.display());
        return ExitCode::from(2);
    }

    let scenarios = match collect_scenarios(&args.corpus) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("failed to scan corpus {}: {e}", args.corpus.display());
            return ExitCode::from(2);
        }
    };
    if scenarios.is_empty() {
        eprintln!("no scenarios found under {}", args.corpus.display());
        return ExitCode::from(2);
    }

    let mut failures = 0usize;
    for (name, argv) in &scenarios {
        let scenario_dir = workdir.join(name);
        let _ = fs::remove_dir_all(&scenario_dir);
        fs::create_dir_all(&scenario_dir).expect("mkdir scenario");

        let go_run = run_one(&args.go, argv, &args, &scenario_dir.join("go"));
        let rs_run = run_one(&args.rust, argv, &args, &scenario_dir.join("rust"));

        let diffs = compare(&go_run, &rs_run);
        if diffs.is_empty() {
            println!("PASS  {name}");
        } else {
            failures += 1;
            println!("FAIL  {name}");
            for d in &diffs {
                println!("      - {d}");
            }
            // Persist a human-readable diff summary next to the artefacts.
            let mut f = fs::File::create(scenario_dir.join("DIVERGENCE.txt"))
                .expect("write divergence");
            for d in &diffs {
                let _ = writeln!(f, "{d}");
            }
        }
    }

    println!(
        "\n{} scenarios run, {} passed, {} failed",
        scenarios.len(),
        scenarios.len() - failures,
        failures
    );
    if failures == 0 { ExitCode::SUCCESS } else { ExitCode::from(1) }
}

fn collect_scenarios(corpus: &Path) -> std::io::Result<BTreeMap<String, Vec<String>>> {
    let mut out = BTreeMap::new();
    for entry in fs::read_dir(corpus)? {
        let entry = entry?;
        let ft = entry.file_type()?;
        if !ft.is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        let argv_path = entry.path().join("argv.txt");
        if !argv_path.is_file() {
            continue;
        }
        let text = fs::read_to_string(&argv_path)?;
        let argv: Vec<String> = text
            .lines()
            .map(str::trim)
            .filter(|s| !s.is_empty() && !s.starts_with('#'))
            .map(str::to_owned)
            .collect();
        out.insert(name, argv);
    }
    Ok(out)
}

struct RunArtefacts {
    stdout: Vec<u8>,
    stderr: Vec<u8>,
    exit: i32,
    log: Vec<u8>,
    shim_log: Vec<u8>,
}

fn run_one(
    bin: &Path,
    argv: &[String],
    args: &Args,
    dir: &Path,
) -> RunArtefacts {
    fs::create_dir_all(dir).expect("mkdir run");
    let log_path = dir.join("traffic-weir.log");
    let shim_log = dir.join("tc_shim.log");
    let _ = fs::remove_file(&log_path);
    let _ = fs::remove_file(&shim_log);

    let mut cmd = Command::new(bin);
    cmd.args(argv);
    cmd.current_dir(dir);
    cmd.env("TC_SHIM_LOG", &shim_log);
    if let Some(fx) = args.fixtures.as_ref() {
        cmd.env("TC_SHIM_FIXTURES", fx);
    }
    // If the test host has `tc` at a non-standard path, allow the shim to be
    // injected via PATH (the CI image installs the shim at /sbin/tc directly).
    if let Some(shim) = args.shim.as_ref() {
        if let Some(parent) = shim.parent() {
            let mut path = OsString::from(parent);
            if let Some(existing) = std::env::var_os("PATH") {
                path.push(":");
                path.push(existing);
            }
            cmd.env("PATH", path);
        }
    }
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    let out = cmd.output().expect("spawn binary under test");

    RunArtefacts {
        stdout: out.stdout,
        stderr: out.stderr,
        exit: out.status.code().unwrap_or(-1),
        log: fs::read(&log_path).unwrap_or_default(),
        shim_log: fs::read(&shim_log).unwrap_or_default(),
    }
}

fn compare(go: &RunArtefacts, rs: &RunArtefacts) -> Vec<String> {
    let mut diffs = Vec::new();
    if go.exit != rs.exit {
        diffs.push(format!("exit code: go={} rust={}", go.exit, rs.exit));
    }
    let go_stdout = normalize_timestamps(&String::from_utf8_lossy(&go.stdout));
    let rs_stdout = normalize_timestamps(&String::from_utf8_lossy(&rs.stdout));
    if go_stdout != rs_stdout {
        diffs.push(format!(
            "stdout diverges ({} vs {} bytes post-normalise)",
            go_stdout.len(),
            rs_stdout.len()
        ));
    }
    let go_stderr = normalize_timestamps(&String::from_utf8_lossy(&go.stderr));
    let rs_stderr = normalize_timestamps(&String::from_utf8_lossy(&rs.stderr));
    if go_stderr != rs_stderr {
        diffs.push(format!(
            "stderr diverges ({} vs {} bytes post-normalise)",
            go_stderr.len(),
            rs_stderr.len()
        ));
    }
    let go_log = normalize_timestamps(&String::from_utf8_lossy(&go.log));
    let rs_log = normalize_timestamps(&String::from_utf8_lossy(&rs.log));
    if go_log != rs_log {
        diffs.push(format!(
            "log file diverges ({} vs {} bytes post-normalise)",
            go_log.len(),
            rs_log.len()
        ));
    }
    if go.shim_log != rs.shim_log {
        diffs.push(format!(
            "tc argv sequence diverges ({} vs {} bytes)",
            go.shim_log.len(),
            rs.shim_log.len()
        ));
    }
    diffs
}

/// Replace timestamp-looking prefixes with a placeholder so wall-clock
/// differences between two runs do not produce false positives. Covers:
///   2006/01/02 15:04:05.000000      (Go log.Ldate|Ltime|Lmicroseconds)
///   [2006-01-02 15:04:05]           (torflux bracket style)
///   2006-01-02 15:04:05             (plain ISO-ish)
fn normalize_timestamps(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for line in s.split_inclusive('\n') {
        let trimmed = strip_ts(line);
        out.push_str(trimmed);
    }
    out
}

fn strip_ts(line: &str) -> &str {
    // "[YYYY-MM-DD HH:MM:SS]"
    if line.starts_with('[') {
        if let Some(end) = line.find("] ") {
            if looks_like_date(&line[1..end]) {
                return &line[end + 2..];
            }
        }
    }
    // "YYYY/MM/DD HH:MM:SS.ffffff " or "YYYY-MM-DD HH:MM:SS "
    let bytes = line.as_bytes();
    if bytes.len() >= 20 && bytes[4].is_ascii_punctuation() && bytes[7].is_ascii_punctuation() {
        if let Some(space) = line[10..].find(' ') {
            let next_space_in_rest = line[10 + space + 1..].find(' ');
            if looks_like_date(&line[..10]) {
                // Move past "YYYY/MM/DD HH:MM:SS[.ffffff] "
                if let Some(sp) = next_space_in_rest {
                    let idx = 10 + space + 1 + sp + 1;
                    return &line[idx..];
                }
            }
        }
    }
    line
}

fn looks_like_date(s: &str) -> bool {
    // Accept YYYY[-/]MM[-/]DD or YYYY-MM-DD HH:MM:SS.
    let b = s.as_bytes();
    if b.len() < 10 { return false; }
    b[0..4].iter().all(|c| c.is_ascii_digit())
        && (b[4] == b'-' || b[4] == b'/')
        && b[5..7].iter().all(|c| c.is_ascii_digit())
        && (b[7] == b'-' || b[7] == b'/')
        && b[8..10].iter().all(|c| c.is_ascii_digit())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_go_style_timestamp() {
        let line = "2025/05/17 08:01:02.123456 Starting rate limit\n";
        assert_eq!(strip_ts(line), "Starting rate limit\n");
    }

    #[test]
    fn strips_bracket_timestamp() {
        let line = "[2025-05-17 08:01:02] Bridges fetched\n";
        assert_eq!(strip_ts(line), "Bridges fetched\n");
    }

    #[test]
    fn leaves_non_timestamped_lines_alone() {
        let line = "ERROR: bad input\n";
        assert_eq!(strip_ts(line), "ERROR: bad input\n");
    }

    #[test]
    fn normalize_applies_per_line() {
        let input = "2025/05/17 08:01:02.111111 foo\nraw\n[2025-05-17 08:02:00] bar\n";
        let got = normalize_timestamps(input);
        assert_eq!(got, "foo\nraw\nbar\n");
    }
}
