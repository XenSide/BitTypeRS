# Auto-Type investigation

Target: the signed KeePassXC 2.8.0 x64 Windows build. The REA CLI 7.2.0 artifact inspection identified the PE with SHA-256 `4d979ce9001c5237282f2563a82ddf171eef24419be412be0e9dd5f6ba91d97f`. REA Evidence ID `ev_33f43d0cecad8543d53775baa9a1df7d0bd1552b05ba9ad341c6dfe9967f04c3`, root manifest observation `aio_c6b62bb631ef4a1f5f3065bf010e7d56e5fa47cc2ea2c39adb006d74f577d388`. REA CLI 7.2.0 with Ghidra 12.2 and Temurin JDK 25.0.5.1 subsequently decompiled the Windows Auto-Type routine from the same PE. Further evidence comes from PE imports, call sites and the matching [release source](https://github.com/keepassxreboot/keepassxc/tree/1c2f23ef5914c0f442a00533def1689857afb5a7).

| Question | Evidence and scope |
| --- | --- |
| What initiates selection? | Static disassembly has a RegisterHotKey call at 0x140053dce and GetForegroundWindow at 0x1402244a3. [AutoType.cpp](https://github.com/keepassxreboot/keepassxc/blob/2.8.0/src/autotype/AutoType.cpp#L465-L539) handles the always-ask setting and zero or multiple candidates. |
| Which logins appear? | [Entry.cpp](https://github.com/keepassxreboot/keepassxc/blob/2.8.0/src/core/Entry.cpp#L262-L369) and [Tools.cpp](https://github.com/keepassxreboot/keepassxc/blob/2.8.0/src/core/Tools.cpp#L320-L349) cover title, URL host, wildcard and regular expression associations. |
| How does the user choose? | The executable contains AutoTypeSelectDialog at file offset 0x4d468c and AutoTypeMatchView at 0x4d48d0. [Dialog controls](https://github.com/keepassxreboot/keepassxc/blob/2.8.0/src/autotype/AutoTypeSelectDialog.cpp#L102-L405) and [defaults](https://github.com/keepassxreboot/keepassxc/blob/2.8.0/src/core/Config.cpp#L80-L94) establish search, scope, field shortcuts and 15-second reselection. |
| How does typing work? | The default template appears at file offset 0x2b0b48. SetForegroundWindow at 0x140224a69 and SendInput at 0x14022485f, 0x140224b11 and 0x140224bd0 corroborate [Windows delivery](https://github.com/keepassxreboot/keepassxc/blob/2.8.0/src/autotype/windows/AutoTypeWindows.cpp#L290-L340). The [action loop](https://github.com/keepassxreboot/keepassxc/blob/2.8.0/src/autotype/AutoType.cpp#L329-L381) restores focus and checks the target. |

These observations are static. Personal KeePassXC settings and execution against a real KeePassXC database were outside the test. The Rust implementation uses the [official Bitwarden CLI](https://bitwarden.com/help/cli/) with an isolated user profile. The Rust form test exercises the global shortcut, second match, previous choice, field-only actions, cancellation and all-login search. The CLI-backed flow requires interactive sign-in.

The port implements the account-selection workflow. Differences include a fixed shortcut, one default template per Bitwarden item, Rust regex syntax, locking after 15 idle minutes, additional title/PID checks, fuzzy title matching, and remembering the last login per app until lock instead of for 15 seconds. KeePassXC group inheritance, multiple sequence variants per match, clipboard shortcuts, virtual typing, picking individual characters and advanced template transformations are outside this version.

## Native decompilation

Run from PowerShell on a PC with KeePassXC 2.8.0 installed.

```powershell
rea doctor --provider ghidra --json
rea decompile "$env:ProgramFiles\KeePassXC\KeePassXC.exe" 0x140224763 --provider ghidra --json
```

REA evidence `ev_5ecaf4c529b717c6bca5280e9135fe7018d9ca86efcad7eb6482a7c65cd7b097` resolved the interior address to `FUN_140224630`. Ghidra recovered modifier-bit tests and a layout-aware branch using GetKeyboardLayout, VkKeyScanExW and MapVirtualKeyW. The branch builds a down/up pair and calls SendInput with two records. When mapping fails it calls the same helper as the default character path. Its interpretation as Unicode delivery comes from the matching Windows source. The Rust port uses Unicode for ordinary text and virtual keys for explicit chords. KeePassXC’s optional layout-dependent virtual typing mode remains outside the port.
