# Print to Markdown

Local-first Windows utility for converting **PDF, Word (`.docx`), Excel (`.xlsx`/`.xlsm`), PowerPoint (`.pptx`), Email (`.eml`), and common image formats (`.png`, `.jpg`, `.jpeg`, `.bmp`, `.tif`, `.tiff`, `.webp`, `.gif` via built-in Windows OCR)** into clean GitHub-Flavoured Markdown (GFM).

## Three Operating Levels

1. **Level 1 — Virtual Printer Queue (Signed Inbox Driver, Silent Local File Port)**
   - Registers a **Print to Markdown** queue using Windows' built-in signed `Microsoft Print To PDF` driver on a **silent local file port** (`%LOCALAPPDATA%\PrintToMarkdown\spool\incoming.pdf`) — printing no longer pops a "Save Print Output As PDF" dialog!
   - The tray watcher claims each finished job, wakes the floating dock, performs best-effort detection of the active Office document folder (Word, Excel, PowerPoint), and prompts only for where to save the final **`.md`** file (with a **Remember this custom folder** toggle).
   - Failed, corrupt, cancelled, or oversized files are quarantined cleanly into `spool\failed\`.
   - Also adds a Windows Explorer **Send to → Print to Markdown** shortcut for zero-reprint direct conversion of existing files.

2. **Level 2 — Chromium Browser Extension (Recommended MV3 Companions)**
   - Rather than maintaining a custom DOM-to-Markdown extension from scratch, use one of these established Manifest V3 extensions in Edge, Chrome, Brave, or Vivaldi:
     - **[obsidianmd/obsidian-clipper](https://github.com/obsidianmd/obsidian-clipper)** — clean article/page clipping to Markdown with downloadable `.md` export.
     - **[levz0r/markdown-printer](https://github.com/levz0r/markdown-printer)** — direct page-to-Markdown export to your **Downloads** folder.

3. **Level 3 — Desktop Tray & Floating Drag-and-Drop Dock**
   - Starts quietly sleeping in the Windows notification tray.
   - Left-click the tray icon to toggle a compact, frameless, always-on-top movable floating dock.
   - Drop `.pdf`, `.docx`, `.xlsx`, `.xlsm`, `.pptx`, or `.eml` files directly onto the dock for instant local conversion with clear processing status messages and errors.
   - Encrypted PDFs trigger an interactive masked password prompt (in-memory decryption only; passwords are zeroised and never logged).
   - Right-click the tray icon for **Open Floating Dock**, **Open Output Folder**, **Remembered Folder Settings**, **Pause / Resume Watcher**, **Open Logs Folder**, and **Exit**.

## Chosen Crates & Licences

| Purpose | Crate | Locked Version | Licence |
| --- | --- | --- | --- |
| PDF-to-Markdown (pure Rust, bounded) | `yolowpdf` | `0.1.2` | MIT |
| In-memory encrypted PDF decryption | `lopdf` | `0.48.0` | MIT |
| Office OpenXML ZIP & XML parsing | `zip`, `quick-xml` | `2.6.1`, `0.37.5` | MIT |
| Excel (`.xlsx`/`.xlsm`) parsing | `calamine` | `0.28.0` | MIT |
| Email (`.eml`) parsing | `mail-parser` | `0.9.4` | Apache-2.0 OR MIT |
| Tray icon & floating dock UI | `eframe`, `tray-icon`, `rfd` | `0.31.1`, `0.19.3`, `0.15.4` | MIT OR Apache-2.0 |
| Spool watcher | `notify` | `7.0.0` | CC0-1.0 |
| Offline Windows 10/11 OCR | `windows` | `0.58.0` | MIT OR Apache-2.0 |

## CLI Usage

```powershell
# Launch Level 3 system tray and floating dock (default when run without arguments)
.\print-to-markdown.exe
.\print-to-markdown.exe tray

# Convert a single file
.\print-to-markdown.exe convert "C:\Docs\report.pdf" "C:\Docs\report.md"
.\print-to-markdown.exe convert "C:\Docs\notes.docx" --no-front-matter

# Run the Level 1 spool watcher in the foreground
.\print-to-markdown.exe watch "$env:LOCALAPPDATA\PrintToMarkdown\spool" "$env:USERPROFILE\Documents"
```

## Installing the Virtual Printer Queue

Run PowerShell **as Administrator**:

```powershell
.\scripts\Install-PrintToMarkdown.ps1
```

To remove the printer queue (and optionally local data/logs):

```powershell
.\scripts\Uninstall-PrintToMarkdown.ps1
# Or with data removal:
.\scripts\Uninstall-PrintToMarkdown.ps1 -RemoveData
```

## Security & Privacy Defaults

- `#![forbid(unsafe_code)]` on the core conversion library (`src/lib.rs`).
- `panic = "abort"` and `overflow-checks = true` in `[profile.release]`.
- Strict limits: `50 MiB` max input, `500` max pages/slides/sheets, `20 MiB` max Markdown output, and zip-bomb decompression guards.
- Symbolic links and NTFS reparse points are rejected; filenames are sanitised against Windows reserved names (`CON`, `PRN`, `AUX`, `NUL`, `COM1–9`, `LPT1–9`).
- Output files are written atomically via temporary sibling files.
- Zero network calls, zero listening TCP/HTTP ports, zero telemetry.
- Local-first daily logs under `%LOCALAPPDATA%\PrintToMarkdown\logs\` with automatic 2-day retention pruning. Document content and PDF passwords are never logged.

## Building & Verification (Windows MSVC)

If Rust is not yet installed:

```powershell
winget install Rustlang.Rustup
```

Then run:

```powershell
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test --release
cargo build --release
```

## Windows Packaging, Code Signing & EDR Hygiene

- Built as a native Rust binary (no `--onefile` self-extracting packer and no UPX compression).
- `build.rs` embeds PE version metadata (`CompanyName`, `ProductName`, `FileDescription`, `FileVersion`).
- Use `packaging\print-to-markdown.iss` with Inno Setup to produce a standard installer.
- Sign the application binary, PowerShell scripts, and final installer with an **RSA (`<= 4096-bit`)** publisher certificate (avoid ECC/ECDSA for Windows Defender Application Control / App Control compatibility) and SHA-256 with an RFC 3161 counter-signature over **`http://timestamp.digicert.com`** (avoid `https://` timestamp URLs, which can silently omit timestamps on Windows 11 24H2 SDK `10.0.26100.0` / PowerShell Issue #25130):

```powershell
signtool.exe sign /fd SHA256 /tr http://timestamp.digicert.com /td SHA256 /a "target\release\print-to-markdown.exe"
signtool.exe verify /pa /v "target\release\print-to-markdown.exe"

Set-AuthenticodeSignature -FilePath "scripts\Install-PrintToMarkdown.ps1" -HashAlgorithm SHA256 -TimestampServer http://timestamp.digicert.com
Set-AuthenticodeSignature -FilePath "scripts\Uninstall-PrintToMarkdown.ps1" -HashAlgorithm SHA256 -TimestampServer http://timestamp.digicert.com

signtool.exe sign /fd SHA256 /tr http://timestamp.digicert.com /td SHA256 /a "packaging\Output\PrintToMarkdown-Setup-0.3.1.exe"
signtool.exe verify /pa /v "packaging\Output\PrintToMarkdown-Setup-0.3.1.exe"
```

- In managed corporate environments, whitelist by **code-signing certificate thumbprint/subject**, not file hash.
- Submit signed release binaries to Microsoft Security Intelligence if flagged as a new publisher false positive.

## Android Companion App (`.apk`)

An offline-first Android companion app lives under `android/` (`minSdk 26`, `targetSdk 35`, intentionally requesting **no `INTERNET` permission**):

- Accepts files from the Android **Share Sheet**, **Open With**, or in-app document picker (`.pdf`, `.docx`, `.xlsx`/`.xlsm`, `.pptx`, `.eml`, and images via on-device ML Kit OCR).
- Prompts with a masked dialog for password-protected PDFs.
- Saves `.md` output to `Downloads/PrintToMarkdown` or a remembered custom folder via Android's Storage Access Framework.
- Built automatically on GitHub Actions (`.github/workflows/build-android.yml`) — download the `print-to-markdown-android-apk` artifact from the **Actions** tab (or from Releases once attached).

## Code signing policy

Free code signing provided by [SignPath.io](https://signpath.io/), certificate by [SignPath Foundation](https://signpath.org/).

### Team roles

- **Committers & Reviewers:** `@jacosmitza` (Jaco Smit)
- **Approvers:** `@jacosmitza` (Jaco Smit)

### Privacy policy

This program will not transfer any information to other networked systems unless specifically requested by the user or the person installing or operating it. All document conversion, spool watching, and logging run locally on the user's machine. Optional browser-extension links open only when clicked explicitly by the user.

## Licence

MIT — Copyright (c) 2026 Jaco Smit. See [LICENSE](LICENSE).
