# Go ↔ Rust byte-parity harness

This crate is part of the [Rust port plan](../../../rust_port_of_go_utilities_d120bc42.plan.md). It
exists to give CI an automatic way to answer one question:

> For every supported argv, do the Go and Rust builds of `traffic-weir`,
> `torflux`, and `healthcheck` produce byte-identical side effects?

Where "side effects" means:

1. **Sequence of subprocess calls** made to `tc` (and for `torflux` anything
   else it shells out to). Captured by `tc_shim`, a dumb binary that records
   every argv it was called with.
2. **Stdout** of the binary under test.
3. **Stderr** of the binary under test.
4. **`traffic-weir.log` file** contents.
5. **Exit code.**

Any divergence fails the run and writes a `DIVERGENCE.txt` file next to that
scenario's captured artefacts.

## Binaries

| Binary        | Purpose                                                         |
|---------------|-----------------------------------------------------------------|
| `tc_shim`     | Drops into `/sbin/tc`. Records argv to `$TC_SHIM_LOG`; serves canned output for `qdisc|class|filter show ...` from `$TC_SHIM_FIXTURES/<key>.out`; exit 0 on writes. |
| `diff_runner` | Walks the corpus directory, runs both builds, compares the five artefacts above after stripping wall-clock timestamps. |

## Timestamp normalisation

Both logs and stdout are filtered through a normaliser that strips these
exact formats before byte-compare so wall-clock does not produce false
positives:

- `YYYY/MM/DD HH:MM:SS.ffffff ` (Go `log.Ldate|Ltime|Lmicroseconds` default)
- `[YYYY-MM-DD HH:MM:SS] ` (`torflux` bracketed style)
- `YYYY-MM-DD HH:MM:SS ` (plain ISO-ish)

Nothing else is touched. Any other textual difference is reported.

## Running locally

```bash
cd Src/rust
cargo build --release --bin tc_shim --bin diff_runner
# You also need go builds of the three binaries on your PATH.
sudo cp target/release/tc_shim /sbin/tc   # backup real tc first!
./target/release/diff_runner \
    --go    /path/to/traffic-weir-go \
    --rust  ./target/release/traffic-weir \
    --corpus parity/corpora/traffic_weir \
    --fixtures parity/corpora/tc_fixtures \
    --workdir /tmp/parity
```

## Running in CI

The provided Dockerfile takes care of everything:

```bash
docker build -f Src/rust/parity/Dockerfile -t wiregate-parity .
docker run --rm wiregate-parity
```

Exit code 0 on clean parity, 1 on any scenario diverging.

## Adding a scenario

Drop a new subdirectory under `corpora/traffic_weir/<name>/` containing an
`argv.txt` (one flag or value per line, `#` comments allowed). Optionally add
fixture files under `corpora/tc_fixtures/` named after the tc argv (non-alnum
characters replaced by `_`, e.g. `qdisc show dev wg0` becomes
`qdisc_show_dev_wg0.out`).
