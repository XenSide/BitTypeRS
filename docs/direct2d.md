# Windows renderer

The picker, unlock prompt and error notices share a Win32 popup and a Direct2D software render target with premultiplied BGRA pixels. DirectWrite paints the text and maps mouse positions to characters. A native single-line edit control handles selection, undo, keyboard layout and clipboard shortcuts. In the unlock prompt, the control uses password mode. The renderer uses only its length for the masked text. Submission reads the value into zeroizing buffers for the existing pipe to the parent.

Error notices use a read-only panel that also works before the tray starts. Press Esc or Enter, or click Dismiss. Long messages wrap and scroll with the mouse wheel or arrow keys. While the tray is running, a new Auto-Type request, lock or quit closes the notice and returns control to the tray.

Shortcut conflicts use the same recorder as the tray menu. It reads key combinations only while the panel has focus. A successful retry closes the warning unless the user has entered a different combination.

![BitTypeRS showing the shortcut recorder on the test display](notice.png)

The picker fetches site icons asynchronously for visible rows and caches decoded pixels separately from the Direct2D bitmaps. Resizing reuses the surface. If Direct2D asks for a replacement target, the window rebuilds its drawing resources. The message loop blocks between events and uses a steady caret.

## Glass

Windows composites the background. The popup tries the optional, undocumented acrylic accent policy through a dynamically resolved user32 function so the glass can remain visible when focus moves away. The fallback uses the standard DWM transient backdrop, which can turn solid when the window is inactive. The app uses a dark, opaque surface if transparency is disabled, high contrast is enabled or backdrop setup fails. The exact appearance can vary with the Windows build and settings.

![Focused native picker over a sharp red and blue split on the test display](acrylic.png)

The window above shows synthetic accounts. The test background changes independently of the picker. Swapping the two colours reverses the tint across the window. Alternating red and blue stripes four pixels wide blend to a nearly uniform tint. Both checks passed on the test system with the picker active and inactive.

## Reproduce the checks

On Windows 11 with a secondary monitor and transparency enabled, run these from the repository root in PowerShell 7.

```powershell
cargo build --release --locked
pwsh -NoProfile -File .\tests\native-picker.ps1
pwsh -NoProfile -File .\tests\typing.ps1
& .\target\release\bittypers.exe --bench-secondary --expiry 2>&1 | Out-Host
```

The two scripts use synthetic entries and address messages directly to the test windows. No global hotkeys, real vault, network icons or input injection are needed. The picker test samples the colour behind three blank points of the header. It also checks search corrections, list resizing, selection across a reordered refresh, mouse actions and exit when the parent closes the pipe. The typing test checks the masked editor with correction keys and Unicode input.

The benchmark reports paired start and flush timestamps in microseconds on the diagnostic stream. It opens 170 synthetic logins, chooses the third one and reuses the process three times. The optional `--expiry` verifies the ten-second release timer. Set `BITTYPERS_BENCH_STRESS=1` for a four-second visible pause and 40 search changes. By default the benchmark does not activate the picker. Setting `BITTYPERS_BENCH_FOCUS=1` requests activation explicitly. Check the actual foreground window before interpreting a focused capture, as Windows can decline the request.

On one Windows 11 system, the median of five launches was 35.7 ms and the median of 15 reopens was 5.1 ms. The child used about 10.7 MiB of private memory. A separate idle check observed no increase in CPU time or I/O counts during three seconds visible and 8.7 seconds hidden. The child exited after the ten-second timer.

Timing starts just before process launch or retargeting and ends after the first visible frame and a DWM flush. It excludes matching, vault operations, focus transfer and typing. These process counters do not measure graphics work in the desktop compositor.
