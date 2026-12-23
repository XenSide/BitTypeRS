# BitTypeRS

KeePassXC-style auto-type for Bitwarden and Vaultwarden on Windows. Press **Ctrl+Shift+K** in any login window, pick the account, and BitTypeRS types the username and password for you.

![BitTypeRS picking one of two GitHub accounts, then searching the whole vault](docs/demo.webp)

The Bitwarden desktop app has its own auto-type preview, but it types the first matching login without asking. With two accounts on the same site or app you get whichever one the vault lists first. BitTypeRS opens a picker every time, the way KeePassXC does, and remembers what you chose.

## How it works

1. BitTypeRS sits in the notification area and listens for the global shortcut.
2. When you press your Auto-Type shortcut (default **Ctrl+Shift+K**), it notes the active window’s title and executable.
3. The picker lists the logins that match that window. Type to filter, or press **Ctrl+F** to search the whole vault.
4. Pick a login and BitTypeRS returns focus to your window and types into it.

![Two GitHub accounts match the window](docs/matches.webp)

| Key | Action |
| --- | --- |
| Enter or double-click | Type the login's sequence (by default username, Tab, password, Enter) |
| Ctrl+1 / Ctrl+2 / Ctrl+3 | Type only the username, the password, or the current TOTP code |
| Ctrl+4 | Type only the URL. Ctrl+1, Ctrl+3 and Ctrl+4 do nothing when the login has no such field |
| Up, Down, Page Up, Page Down | Move the selection |
| Ctrl+F | Switch between matching logins and the whole vault |
| Esc | Clear the search, then close the picker |
| Ctrl+Alt+Shift+L | Lock BitTypeRS from anywhere |

The picker stays open when you click into another window, so you can drag it aside and look something up. Pressing the shortcut again in any window points the picker at that window and moves it back to the centre.

BitTypeRS remembers the last login you used in each app until it locks. That makes split login pages quick: press Ctrl+1 on the username page, then on the password page reopen the picker and press Ctrl+2 without searching again.

![The whole vault, with site icons](docs/all.webp)

### Which logins match

A login matches when any of these fit the focused window:

- A URL host or the login's name appears in the window title as whole words. "Amazon.com: Sign-In" finds a login for `amazon.com`, while a login called `Origin` does not match "Original profile". The search field is more forgiving and accepts small typos.
- The executable matches the login name, so a login called `Steam` matches `steam.exe`.
- A URI `apptitle://Some Title` appears in the title, or a URI `desktopapp://client.exe` names the executable. The Bitwarden desktop preview uses the same two prefixes, so one login can serve both.
- A custom text field named **Auto-Type Window** matches the title. It takes a case-insensitive glob like `*Atlas*Sign in*`, or a regex between double slashes like `//Atlas (Dev|Prod)//`. Add the field more than once for more rules.

If nothing matches, the picker opens on the whole vault.

![Searching the whole vault](docs/search.webp)

### Typing sequences

A custom text field named **Auto-Type** on a login replaces its sequence. Set it to `off` to hide the login from BitTypeRS. Organization items only accept `off`.

The default is `{USERNAME}{TAB}{PASSWORD}{ENTER}`, shortened when the login has only one of the two. Sequences also accept `{URL}`, `{TOTP}`, `{DELAY 500}`, `{DELAY=30}` for the gap between keys, `{TAB 2}`, `{CLEARFIELD}`, arrow keys and modifier chords such as `^a` for Ctrl+A. Field values are always typed as literal text, so a password containing `{TAB}` types those five characters. A sequence with unknown syntax fails before anything is typed. Keep secrets out of sequences: the picker shows them in a tooltip.

## Install

You need Windows 11, PowerShell 7 and a Rust toolchain with MSVC. Windows 10 should work with a flat window instead of rounded glass, but nobody has tested it.

```powershell
git clone https://github.com/XenSide/BitTypeRS
cd BitTypeRS
pwsh -NoProfile -File .\install.ps1 -Server https://vault.example.com
```

The script builds BitTypeRS, installs it to `%LOCALAPPDATA%\Programs\BitTypeRS` with a Start menu shortcut and starts it with Windows. You can turn that off under Settings → Apps → Startup. It also downloads the official Bitwarden CLI 2026.11.2 and refuses to continue unless both its SHA-256 and its Authenticode signature check out. If your server uses a certificate from a private CA, add `-RootCertificate path\to\ca.cer`. The CLI runs on Node.js, which ignores the Windows certificate store.

On the first install the script signs you in to the CLI in its own console, including two-step login. Start **BitTypeRS** from the Start menu. It starts locked and unlocks on the first Ctrl+Shift+K.

### Unlocking through the Bitwarden desktop app

If the Bitwarden desktop app is installed, unlocked and has **Unlock with Windows Hello** turned on, BitTypeRS unlocks through it: Windows Hello asks for your fingerprint, face or PIN and the desktop app hands the key over its local IPC, the same way `bw unlock` does without a password. Bitwarden only shares the key after that Windows Hello check, so there is no fully silent hand-off.

Otherwise BitTypeRS shows its own master password prompt and passes the password to one `bw unlock` process, then forgets it. If the CLI already asked the desktop app and got no key, that same process takes the password over a pipe; otherwise a new one gets it through `--passwordenv`. In the prompt, hold Tab to see the password while the key is down, or click the eye to show or hide it.

### Shared unlock (experimental)

Bitwarden is adding shared unlock: unlock the desktop app once and `bw unlock` takes its key with no prompt, and `bw lock` locks the desktop app too. It lives in [bitwarden/clients#25069](https://github.com/bitwarden/clients/pull/25069), which no CLI release includes yet. Until one does, you can build a CLI with it:

```powershell
pwsh -NoProfile -File .\tools\build-shared-unlock-cli.ps1
pwsh -NoProfile -File .\install.ps1
```

The build script applies the reviewed PR diff to CLI 2026.11.2 and starts the desktop proxy without `--client=cli`, because desktop app 2026.11.2 shares unlock only with browser peers and counts such a proxy as one. It packages the result into `%LOCALAPPDATA%\BitTypeRS\shared-unlock-cli\bw.exe`. While that folder exists, install.ps1 installs that `bw.exe` instead of the signed official one. The server must also send the `innovation-sprint-shared-unlock-part-2` feature flag: on Vaultwarden 1.38.0 or later, add it to `EXPERIMENTAL_CLIENT_FEATURE_FLAGS`.

With it, the Auto-Type shortcut unlocks with no prompt while the desktop app is unlocked (BitTypeRS still asks the desktop app only when **Unlock with Windows Hello** is on), and every BitTypeRS lock (shortcut, tray, timeout) locks the desktop app too. Locking the desktop app does not lock BitTypeRS, because each `bw` command runs on its own and none is running when the desktop app locks.

**Go back to the official `bw.exe` once a CLI release includes #25069:** delete `%LOCALAPPDATA%\BitTypeRS\shared-unlock-cli`, bump the CLI version and hashes in install.ps1 and run it again.

The flag makes the desktop app hand its key, with no prompt, to any program running under your Windows account that connects to its IPC pipe. Bitwarden's shared unlock threat model says it offers "no further protection against active attackers running in userspace while the vault is unlocked". Without the flag, the desktop app asks for Windows Hello before it hands the key to the CLI.

### Change a shortcut

Right-click the BitTypeRS tray icon and choose **Change Auto-Type shortcut** or **Change Lock shortcut**. Both work while the vault is locked. Press a combination with Ctrl, Alt or Win, then press Enter to save. Delete restores the default in the editor. Esc cancels. Windows saves your choices for your account, and the previous shortcut stays active if a replacement fails.

If another app has the shortcut at startup, you can change it directly in the warning. Choose **Retry** after freeing the shortcut, or **To tray** to let BitTypeRS wait in the background. Opening the tray menu, unlocking Windows or waking the PC triggers a retry. BitTypeRS also checks every five minutes while a shortcut is unavailable and stops checking once both work.

![Change a busy Auto-Type shortcut or wait in the tray](docs/notice.png)

## Locking

BitTypeRS uses its own CLI profile, separate from the Bitwarden desktop app, so locking one leaves the other unlocked. To avoid asking for Windows Hello while the desktop app is still unlocked, BitTypeRS copies the desktop app's **Vault timeout** each time it unlocks:

| Desktop vault timeout | BitTypeRS locks |
| --- | --- |
| On restart, Never | only when it quits, for example at shutdown |
| On system lock, On system idle | when Windows locks, a remote session disconnects or the PC sleeps |
| On sleep | when the PC sleeps |
| A number of minutes | after that many minutes without a completed fill |

Without the desktop app it locks after 15 minutes without a fill, when Windows locks and when the PC sleeps. Ctrl+Alt+Shift+L or **Lock** in the tray menu always locks.

Locking runs `bw lock` and forgets the login list and the per-app memory. The tray icon stays. The next Auto-Type shortcut unlocks again, through the desktop app when it can, then opens the picker for the window you were in. **Quit** in the tray menu locks and exits.

## Performance

The picker and unlock prompt use Direct2D software and DirectWrite. Windows supplies the blurred background. On a Windows 11 test machine the picker opened in a median 35.7 ms with 170 synthetic logins and used about 10.7 MiB of private memory. Those measurements exclude vault access and typing.

After a choice, the picker hides for up to 10 seconds. Reopening it for the next field reuses the same process, window and graphics resources. The median reopen took 5.1 ms. Escape with an empty search, locking, quitting or reaching the timeout releases the process. The tray waits in `GetMessageW` between events.

See [renderer notes and glass verification](docs/direct2d.md) for measurements and test details.

BitTypeRS starts fetching the requested password or TOTP while Windows restores focus. It waits for the target to be in front and the modifier keys to be released, with a 500 ms timeout. It checks the window again before typing. The hidden picker never receives passwords or TOTP codes.

## Security notes

- The CLI hands decrypted item data to BitTypeRS over an anonymous pipe. BitTypeRS keeps names, usernames, URLs and folders in memory for the picker and drops passwords right away. On each fill it asks the CLI for that one item again.
- Logins marked for master password re-prompt are skipped, because the CLI cannot ask for the re-prompt.
- Site icons come from your own server's `/icons/<domain>/icon.png` endpoint, the same one the official clients use, and are kept in memory only. Icons load only for rows on screen.
- BitTypeRS opens no network port.
- Like the Bitwarden desktop app, BitTypeRS sets a process DACL so other programs running under your Windows account cannot read its memory, start threads in it, copy its handles or change that DACL. They can still see it, wait for it and end it. The tray, picker, unlock prompt and every `bw.exe` it starts are covered, since they hold the session key, the master password or decrypted logins. As with the desktop app, programs elevated with SeDebugPrivilege still get in, and so does code injected through thread handles or window hooks. PowerShell's `Stop-Process` needs `-Force` and `Wait-Process` fails on these processes, so scripts use `WaitForExit()`. `bw.exe` gets its DACL a few microseconds after it starts.
- The experimental shared unlock CLI lets any program running under your Windows account take the key from an unlocked desktop app. See [Shared unlock](#shared-unlock-experimental).
- Typing stops if the target window changes, its title changes, or you hold Esc or any modifier key. Windows blocks simulated input into apps running as administrator unless BitTypeRS also runs elevated.
- Like KeePassXC, BitTypeRS cannot tell which field has focus or which site a browser tab really shows. Window titles can be faked, so check the target named in the picker footer on machines you share.

## Build and test

```powershell
cargo test --release --locked
cargo build --release --locked
pwsh -NoProfile -File .\tests\windows-smoke.ps1
pwsh -NoProfile -File .\tests\perf.ps1
pwsh -NoProfile -File .\tests\typing.ps1
pwsh -NoProfile -File .\tests\native-picker.ps1
```

`tests\perf.ps1` is the performance regression test. It checks the tray's idle CPU and memory, the time from shortcut to picker, the open picker's idle CPU and memory, CPU per keypress, the hidden picker after a choice and its exit after 10 seconds, and memory after closing, each against a limit. With a second monitor, its test window and the picker open there. `cargo test` also checks that the CLI calls of an unlock run in parallel, using a fake CLI from `examples/fake_bw.rs`. The smoke and performance scripts skip themselves while a fullscreen app such as a game has focus. The typing and native picker scripts use a second monitor. The native picker test checks Acrylic, editing, selection and reuse. `tests\typing.ps1` checks that the master password prompt keeps AltGr and dead-key characters such as `@`, `#`, `€` and `é`, and that holding Tab or clicking the eye shows the password and hides it again. It never takes the focus.

BitTypeRS writes timings, errors and crashes to `%LOCALAPPDATA%\BitTypeRS\bittypers.log`. It never logs passwords, logins or window titles.

`target\release\bittypers.exe --demo` runs against a built-in vault of fake logins, with icons from `icons.bitwarden.net`. The smoke test drives the real shortcut and picker against a throwaway Windows form and checks what lands in its fields. Quit any running BitTypeRS and KeePassXC first so the shortcut is free.

[EVIDENCE.md](EVIDENCE.md) records how KeePassXC 2.8.0's auto-type was examined and where BitTypeRS differs.
