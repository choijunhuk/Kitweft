# Kitweft headless benchmark

The benchmark uses only files it creates in a unique system temporary directory. It never opens the desktop window or reads a user project.

Run a release build with reduced scheduling priority.

```sh
nice -n 15 cargo run --release --locked -p kitweft-core --bin kitweft-bench > baseline.json
nice -n 15 cargo run --release --locked -p kitweft-core --bin kitweft-bench -- --baseline baseline.json > comparison.json
```

Each JSON report includes the OS, architecture, CPU model, logical CPU count, fixture size, 20 sorted nanosecond samples, median, 95th percentile, and comparison result. The comparison requires the same machine and fixture metadata. It flags any p95 over **1.35 times** its baseline and exits with code 2. Invalid input exits with code 1. A different machine or fixture is marked incomparable. The threshold is a provisional regression signal, not the product's release target.

The fixture has 1,024 Rust project folders and one 2,097,120-byte UTF-8 document. Three warmups precede 20 measured runs. Search has one match, so the existing 500-hit limit does not cut short traversal. The document measurement includes open, edit, save, and reread verification. Schema 2 uses the same UTF-8 splice routine as the editor for both composed and committed text. Schema 1 measured a separate clone-and-insert operation and is incomparable. Neither test includes GPUI layout or rendering.

## Initial local measurement

2026-12-16, Apple M3 Max, macOS ARM64, 14 logical CPUs, release build. Times below are milliseconds. The baseline and immediate comparison are separate complete runs.

| Operation | Baseline p50 | Baseline p95 | Comparison p50 | Comparison p95 |
| --- | ---: | ---: | ---: | ---: |
| 1,024-project catalog scan | 94.184 | 107.394 | 44.133 | 47.493 |
| Workspace search across fixture | 197.307 | 263.454 | 95.177 | 114.758 |
| 2 MiB UTF-8 in-memory insertion | 0.169 | 0.178 | 0.072 | 0.079 |
| 2 MiB document open, save, verify | 13.262 | 15.874 | 8.879 | 9.139 |

A synthetic baseline with 1 ns p95 values produced `regressed` and exit code 2, confirming the failure path. The second real run stayed within the provisional threshold. Cache warmth and other machine load can materially shift these numbers. Repeat on the same device and compare a stable baseline before treating a change as a regression.

**Outside this measurement** are cold or warm GUI startup, the first usable frame, idle memory and CPU, GPU rendering, language servers, AI processes, and Windows/Linux runtime behavior. Their targets in the product plan remain unverified.

## Local observations, 2026-12-16

On the development Mac, a schema 1 run measured catalog discovery at 249 ms p95 for 1,024 projects. A repeat during active development took 346 ms. Reusing directory entries for stack detection removed a second directory scan. Three later runs without concurrent builds measured 184, 235 and 125 ms. Workspace search measured 476, 370 and 511 ms in the same runs.

The schema 1 clone-and-insert proxy exceeded its original threshold in two of those three runs. The ratios were 1.354 and 2.054. The third run was within threshold. These failures remain part of the measurement history. Schema 2 builds the replacement string from the original prefix, inserted text and suffix in one allocation. Establish a separate baseline before comparing it. These measurements do not certify GUI startup, memory or rendering targets.

Schema 2 measured the shared insertion path at 0.114 ms p95 in its first run. Three later runs measured 0.185, 0.120 and 0.119 ms. The first run exceeded the 1.35 threshold for insertion and document save, and the second exceeded it for discovery. The third was within threshold. The old baseline was rejected as incomparable. No threshold was relaxed. Reproducible performance acceptance on reference devices remains open.

## Session resource controls

The workspace overview offers one, two or three parallel jobs per scheduler. Each scheduler keeps its own lower upper bound. A change affects new starts only. Low mode also reduces visible catalog refreshes to once every two minutes. **Auto** samples available CPU threads, installed RAM and power source every two minutes while that workspace remains open. Manual selection stops sampling. Two threads or fewer or at most 4 GiB selects one job. Four threads or fewer, up to 8 GiB or battery power selects two. Unknown memory and power readings do not count as low readings.

A later series of three release comparisons against the unchanged schema 2 baseline passed all four metrics. In order, p95 values in milliseconds were 42.188, 40.627 and 47.347 for discovery, 112.004, 83.017 and 88.990 for workspace search, 9.110, 9.085 and 8.971 for document open and save, and 0.028, 0.027 and 0.027 for insertion. These runs confirm that the comparison can pass under lighter load. The variability across runs remains relevant to interpreting regressions.

## Native desktop probe

Use an interactive, dedicated macOS or Linux session. The command below opens eleven real windows in sequence. It never sends global keyboard events. A normal build does not include the measurement callbacks. Build the default release again before packaging.

```sh
cargo build --release --locked -p kitweft-desktop --features startup-probe
cargo xtask measure --warm 5 --fresh 5 --idle
```

The Rust xtask parent times process creation through the first successful GPUI shortcut response in a subsequent frame. Each child opens an empty project with an isolated home. Kitweft simulates Cmd/Ctrl+K inside its window and verifies that Escape closes the palette. The first trial uses a new profile. No OS caches are flushed, so it is not a cold-start series. The warm p95 uses nearest rank. With five samples this is the maximum.

The first launch is reported separately as `first_ms`. With `--fresh N`, the runner starts N additional processes with distinct empty home directories after completing the warm runs. The optional series is named `fresh_profile`. It measures the effect of empty settings with the same executable and project. The first run may be slower than subsequent runs for reasons unrelated to profile setup. Omit this option to retain just `first_ms` and the warm series.

For each warm launch, `palette_open` and `palette_close` measure from dispatching the shortcut to verifying the expected state at the next GPUI frame callback. These are interaction timings, not GPU presentation timestamps. Offline comparison uses the raw samples for each series present in both reports. Older reports can still be compared for the measurements they contain. Series missing on one side are listed in `not_compared`. Display refresh cadence and OS scheduling affect the frame timings.

On the final warm trial, the sampler waits five seconds after the palette closes. It samples process RSS and cumulative CPU time once per second for 60 seconds. Owned RSS includes the desktop and its descendant Kitweft helpers. Tree RSS includes other descendants. Neither counts detached processes. Shared pages may be counted more than once. CPU time is sampled at the precision of the OS ps command and can miss short-lived processes.

### Local release measurement

Apple M3 Max, 14 logical CPUs, 36 GiB, macOS 26.6.2 arm64, development source based on 854fe34 with the probe enabled. First response 998.84 ms. Warm responses in milliseconds were 224.37, 248.91, 216.32, 230.92 and 241.10. Median 230.92 ms, p95 248.91 ms. Mean owned and tree RSS both measured 86,578,790 bytes across 60 samples in 60.03 seconds. Sampled CPU time showed no measurable increase. No external AI or language servers ran. No claim about other devices or the Stable cold-start threshold follows from this run.

### Rust runner measurement

On the same M3 Max, the optimized desktop at fca18d9 responded in 825.78 ms on first launch. The next five samples were 230.29, 229.05, 226.64, 209.95 and 236.14 ms. The median was 229.05 ms and p95 was 236.14 ms. Across 60 samples over 60.04 seconds, both mean owned and process-tree RSS were 86,283,332 bytes. The sampled CPU counter showed no measurable increase. These separate runs do not establish that the runner or application is faster.

The Rust runner uses system ps and uname. Its calculation tests run under `cargo xtask check` without opening a window. Live timing requires an explicit `measure` invocation with the optimized probe build present. Windows measurements remain unavailable.

### Compare native measurements offline

Save each Rust runner result as JSON. Run `cargo xtask measure --compare before.json after.json` to compare two existing reports without opening a window. The command recomputes warm median and p95 from raw samples and reports the second run minus the first. Idle reports also show changes in owned and process-tree RSS in bytes and sampled CPU in percentage points. Positive changes indicate higher values. No cold-start claim follows from a first launch.

Use matching operating system releases, architectures, hardware profiles, sample counts and idle settings. The profile includes CPU, logical processor count, RAM in MiB and GPU models on macOS or PCI vendor and device IDs on Linux. It excludes serial numbers and display names. Identical profiles can belong to different machines. Compare runs on the same physical machine. Missing GPU data disallows native comparisons. Headless schema 3 adds the shared hardware profile and requires a new baseline.

### December 17 local run

The optimized startup probe built from desktop revision `abbf033` on an M3 Max with 36 GiB of memory recorded [five warm samples and 60 seconds of idle measurements](benchmarks/abbf033-macos-arm64.json). The first input took 834.46 ms. Warm median was 213.24 ms and p95 was 220.69 ms. Mean owned RSS was 87.23 MB in decimal units, with 0.10% sampled CPU. These results cover one development Mac. They do not establish cold p95 or release acceptance on other devices.

Two local schema 3 headless runs were within the provisional comparison threshold. The second run measured 40.99 ms p95 for scanning 1,024 projects, 86.90 ms for workspace search, 29.29 µs for UTF-8 insertion and 9.14 ms for document open and save.

## Search with saved workspace permissions

Run `cargo test --release --locked -p kitweft-core --bin kitweft-bench -- --ignored --exact tests::search_with_saved_permissions --nocapture`. A child process uses a disposable home and the same 1,024 generated projects for both runs. It measures search before and after blocking editor saves, then checks that blocking reads stops the next search and restoring reads permits it. The JSON includes 20 timings per mode in nanoseconds. Compare each mode against its own earlier runs on the same machine. These timings have no release threshold.

### Workspace guide build on Apple Silicon

The [isolated profile report](benchmarks/8516e1d-profile-macos-arm64.json) used desktop source `8516e1d` with the new measurement callbacks, on an M3 Max with 36 GiB RAM. Both series have five samples. The fresh-profile median was 254.03 ms and p95 was 254.72 ms. The warm median was 247.75 ms and p95 was 270.84 ms. Relative to the earlier `abbf033` measurement, warm p95 increased by 50.16 ms and mean RSS increased by 1.67 MB. This comparison does not isolate the cause.

The separate first launch took 220.98 ms in this run. An earlier trial immediately after building took **1,344.62 ms** on its first launch, over the one-second target. That trial included the initial launch in the fresh-profile series, so its fresh-profile percentiles are excluded from the comparison. Neither trial controlled OS caches. Consistent cold-start behavior remains unverified.

The median palette shortcut response was 15.68 ms to open and 8.23 ms to close. Over 60 seconds the sampled app and helper RSS averaged 88.91 MB, and sampled CPU averaged 0.017%. These are local observations from an empty project. They do not establish performance on other machines or loaded projects.

## Startup with a populated folder

Use `cargo xtask measure --entries 10000 --warm 20` with the release probe. The runner writes 10,000 regular files in the temporary project before timing any launches. It accepts up to 30,000 entries. Reports with different file counts cannot be compared. Reports without the count describe an empty folder.

On macOS ARM64 the [synchronous explorer](benchmarks/folder-before-macos-arm64.json) at revision `77f9c7a` recorded a median of 252.65 ms and p95 of 262.65 ms. The [background explorer](benchmarks/folder-after-macos-arm64.json) recorded 246.40 ms and 262.94 ms. The 20-run comparison measured the background version first. The p95 difference was under one millisecond. The metric ends at the first command-palette response and does not measure the time until every directory entry appears.

A preliminary seven-run series included a 1,786.85 ms synchronous launch. The first 20-run attempt stopped on a missing startup marker. After adding trial and marker details to errors, the full comparison completed. The interrupted run produced no valid percentile and its cause remains unknown.
