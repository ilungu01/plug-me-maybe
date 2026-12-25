# Performance

What the app costs, measured against the resource budget in `PLAN.md` §2. The plan measures
three times: the v1 baseline before the device list changes anything, again after the island
(phase 2), and at the end (phase 9).

## How it's measured

- A release build (`cargo build --release`), started from a terminal.
- Left idle for 5 minutes with no window open, sampled every 10 s:
  - **macOS:** the physical footprint with `vmmap --summary <pid>` (what Activity Monitor calls
    *Memory*), RSS and CPU time with `ps -o rss=,time= -p <pid>`, child processes with
    `pgrep -P <pid>`, threads with `ps -M -p <pid>`. RSS counts the shared system frameworks, so
    it reads far higher than the memory the app itself uses; compare the footprint.
  - **Windows:** Task Manager › Details, the *Memory (active private working set)* and *CPU time*
    columns, or PowerShell: `Get-Process plug-me-maybe | Select-Object WS, PM, CPU`.
  - **Linux:** `ps -o rss=,time= -p $(pgrep -x plug-me-maybe)`.
- A gap of more than 30 s between samples means the machine slept; such a window doesn't count.

## v1 baseline (the battery monitor), 2026-12-24

The code at `621cd79` (v1, unchanged since `942bf3d`), release profile. No window was opened.

| | macOS | Windows | Linux |
|---|---|---|---|
| Machine | Apple M3 Pro, 18 GB, macOS 26.6.2; no Bluetooth or USB devices attached | not measured yet | not measured yet |
| Memory, idle | 14.2 MB physical footprint, flat for 5 min (16.8 MB peak at start-up); RSS 75.8 MB | | |
| CPU, 5 min idle | 0.02 s (about 0.007 %) | | |
| CPU, start-up | 0.11 s | | |
| Child processes | none seen; `system_profiler` runs for well under a second every 10 min | | |
| Threads | 15 | | |
| Webviews | 0 | | |

The first attempt on macOS was cut short when the Mac slept after 100 s; those samples match the
table.
