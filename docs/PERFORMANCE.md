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
- **The island** (from phase 2): opened by launching the app a second time, which hands over to the
  running one (the single-instance handover opens the island), and put away by bringing the app
  that was in front back to the front (the island loses the focus). In phase 2 that closed it;
  since the island stays as a pill, it shrinks into the pill and keeps its webview. WebKit's
  helper processes (`com.apple.WebKit.*`) are counted as the ones that weren't running when
  the app started. The app logs the timings of an open that creates the window to stderr
  (`island: shown … ms`): every open in phase 2, only the first since the pill.
- **`system_profiler`** (macOS, from phase 9): its runs are counted from the unified log, by
  process ID: `/usr/bin/log show --predicate 'process == "system_profiler"'` (the full path,
  because zsh has a `log` builtin). A run lasts about a tenth of a second, so polling for child
  processes misses most of them. One run's cost:
  `/usr/bin/time -l /usr/sbin/system_profiler SPBluetoothDataType -json > /dev/null`.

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

## After phase 2 (the island), 2026-12-25

`feature/add-island-window` before its commit (on top of `f01ec1a`), release profile, on the same
Mac. Its only display is 1920 × 1200 points with no notch, so the island grew out of a pill.
There were two runs:
- **First run:** 5 min idle, then three opens. It used WebKit's shared default data store.
- **Second run:** 30 s idle, then two opens. It used the island's own non-persistent store
  (`incognito`), as the code now does.

| | macOS |
|---|---|
| Idle, island never opened | first run: 14.4 MB physical footprint, flat for 5 min; RSS 75.9 MB; 0.02 s CPU; 14 threads; no child processes. Second run: 14.6 MB |
| Island open | 22.5 MB (first run) and 23.1 MB (second run) footprint; RSS 96.3 MB; 19 threads. WebKit helpers: GPU 33 MB, Networking 13–15 MB, WebContent 38 MB (RSS) |
| 60 s after it closed | first run: 21.9 MB, and the Networking helper (15.5 MB) kept running until the app quit. Second run: 22.2 MB (7.6 MB above its idle), RSS 96.8 MB, and no WebKit helper left |
| After more opens | 22.0 MB after three (first run), 22.3 MB after two (second run): it doesn't grow with each open |
| Opening: asked → shown → sized to its content | first open 152–162 ms → 205–215 ms; later opens 75–87 ms → 97–139 ms |

- **Over budget:** §2 wants the app back within ~5 MB of idle 60 s after the island closes; it
  stays 7.6 MB above. That is what WebKit keeps in the app once it has been loaded: about 2.2 MB
  of live allocations, 3.8 MB of freed memory in partly used pages that the allocators keep, and
  0.9 MB of framework data. Asking the allocators to return free pages
  (`malloc_zone_pressure_relief`) returned nothing. See DECISIONS, phase 2.
- **WebKit's helpers:** with the non-persistent store, all three helpers exit within about a
  minute of a close; the GPU helper is the last to go.
- The second run's build also made the `malloc_zone_pressure_relief` call 3 s after each close.
  It returned 0 KB, so it changed nothing, and it was removed.

## At the end (phase 9), 2026-12-26

`feature/update-docs` before its commit (on top of `d5bac9c`; phase 9 changes only docs, comments
and the package description), release profile, with the default settings (a check every
2 minutes). One run: 5 min idle with the island never opened, then the island opened and put away
into its pill, then two more opens.

| | macOS | Windows | Linux |
|---|---|---|---|
| Machine | the same Mac and display; checked right after the run: two USB devices (behind two hubs) and no Bluetooth device connected | not measured yet | not measured yet |
| Memory, idle (island never opened) | 15.2 MB physical footprint, flat for 5 min (1.0 MB above v1); RSS 76.9 MB; 16 threads; 0 webviews | | |
| CPU, start-up, then 5 min idle | 0.12 s, then 0.02 s (about 0.007 %) | | |
| Child processes | `system_profiler` at start-up, on every check and on each open: 0.07–0.15 s wall time, 0.02–0.05 s CPU and 9.8 MB peak RSS (3.0 MB physical footprint) a run | | |
| Island open | 23.7 MB footprint; RSS 97.7 MB; 21 threads. WebKit helpers: GPU 36 MB, Networking 13 MB, WebContent 39 MB (RSS) | | |
| The pill | 23.6–23.7 MB after the first open; 24.2 MB after the last one, flat. The three WebKit helpers stay (GPU 38 MB, Networking 13 MB, WebContent 40 MB). 0.02 s CPU over its last 50 s | | |
| Opening: asked → shown → sized to its content | first open 151 ms → 209 ms (window built in 79 ms, page loaded in 66 ms); a later open grows the pill, whose page is already loaded | | |
| Release binary | 3,841,376 bytes; v1 (`621cd79`, built the same way): 3,673,280 bytes, so 164 KiB more | | |

- **The pill keeps what the island costs.** PLAN §2 wants the app back within ~5 MB of idle 60 s
  after the island closes. The island doesn't close any more: it shrinks into its pill and keeps
  its webview until *Quit* (DECISIONS, "The island stays as a pill"). So once it has been
  opened, the app stays about 9 MB above its idle footprint, and WebKit's three helpers stay
  too, about 90 MB RSS together (much of it shared system frameworks). In phase 2 they exited
  within a minute of a close. Between reads the pill costs no CPU.
- **`system_profiler` keeps to its rule** (§2: at most once a minute, plus each open and
  *Refresh now*). The log shows a run at start-up (+1 s), at both checks (+121 s and +241 s)
  and at each open. With the default 2-minute check it runs on every check: 30 runs an hour,
  which with the app's own reads comes to under 2 s of CPU an hour. Each run shows up as two
  `system_profiler` processes.
- **One refresh was by hand.** The log also shows a run at +368 s, 36 s after the first open,
  that the script didn't cause. Only a refresh asked for by hand runs it that soon after another,
  and hovering doesn't open the pill, so it came from a click: on the pill, the tray icon or
  *Refresh now*. The pill's samples after it may include one more open.
- **The binary** grew by 164 KiB since v1, for everything added: the island, the tray glyph,
  nusb and the USB code, receivers and Bluetooth kinds. nusb's own share can't be told apart;
  the plan estimates about 50 KB.
