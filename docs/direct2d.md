# Native picker experiment

The `direct2d` feature uses a Win32 popup with a Direct2D HWND render target and DirectWrite text. The software target is the default for this feature. The normal build and the unlock dialog use eframe and OpenGL.

Both pickers share the entry list, matching, per-app selection, pipe protocol and ten-second lifetime. The native picker supports searching, keyboard navigation, scope switching, the four field shortcuts and the default sequence. It uses initials, a simpler search editor and a different row layout. Favicon rendering, rich text editing, hover details, mixed-DPI behaviour and recovery after graphics device loss still need work.

## Measurements

One Windows system, 170 synthetic entries, eight visible rows, no network icons. Medians from six interleaved runs per mode, each with a fresh picker process and three reopens.

| Picker | First open | Reopen | Private memory |
| --- | ---: | ---: | ---: |
| OpenGL | 134.3 ms | 7.3 ms | 83.8 MiB |
| Direct2D default target | 142.2 ms | 4.7 ms | 57.7 MiB |
| Direct2D software | 30.3 ms | 5.2 ms | 10.6 MiB |

Timing starts just before spawning the picker or sending the new target. It ends after a visible frame and a DWM flush. The OpenGL instrumentation runs on the next egui update and the native instrumentation follows EndDraw and ShowWindow. Timing excludes matching, user input, vault access, focus transfer and typing. These numbers compare two picker implementations, including their different layouts and startup paths.

In a separate software run, 40 synthetic search changes consumed 62.5 ms of process CPU in total. CPU and I/O counters stayed unchanged across a 3 s visible idle interval and an 8.7 s hidden interval. The picker exited after the 10 s timeout. The test did not measure GPU use or exercise real applications.

## Repeat the test

Build with `cargo build --release --locked --features direct2d`. Run the following in PowerShell with a secondary monitor connected. The test keeps the picker off the primary display and skips foreground activation, hotkeys, real input and the vault. The first choice selects the third entry. The three reopens check that it stays selected.

```powershell
$exe = Join-Path $PWD 'target\release\bittypers.exe'
& $exe --bench-secondary --expiry 2>&1 | Out-Host
```

The child writes a start and flush pair per opening to the combined diagnostic stream. Subtract the timestamps in microseconds. The optional `--expiry` waits for the real tray timer after the last choice. Set one of these process environment variables to `1` before launching and clear it before the next test.

| Variable | Effect |
| --- | --- |
| `BITTYPERS_FORCE_GL` | Select the original OpenGL picker |
| `BITTYPERS_D2D_DEFAULT` | Let Direct2D choose the render target |
| `BITTYPERS_BENCH_STRESS` | In a native benchmark, wait four seconds and toggle a search character 40 times |

The measurements above used external samples of the child process counters. The test itself reports timing and verifies the returned selection and field.
