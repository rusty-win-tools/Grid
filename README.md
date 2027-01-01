<p align="center"><img src="docs/images/banner.svg" width="100%" alt="Rusty Grid: Analyze large CSV, Excel and Parquet datasets"></p>
<h1 align="center"><img src="docs/images/icon.svg" width="40" height="40" align="middle" alt=""> Rusty Grid</h1>
<p align="center">
  <a href="https://github.com/rusty-win-tools/Grid/actions/workflows/windows.yml"><img src="https://github.com/rusty-win-tools/Grid/actions/workflows/windows.yml/badge.svg?branch=main" alt="Windows CI and release"></a>
  <a href="https://github.com/rusty-win-tools/Grid/actions/workflows/security.yml"><img src="https://github.com/rusty-win-tools/Grid/actions/workflows/security.yml/badge.svg?branch=main" alt="Repository security"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue" alt="MIT license"></a>
</p>

Analyze large CSV, Excel and Parquet datasets.

## Windows downloads

Choose the download that matches **Settings > System > About > System type**. No GitHub account is required.

| Your PC | Installer | Portable |
| --- | --- | --- |
| Intel or AMD (x64) | [Install x64](https://github.com/rusty-win-tools/Grid/releases/latest/download/Grid-windows-x64.msi) | [x64 ZIP](https://github.com/rusty-win-tools/Grid/releases/latest/download/Grid-windows-x64.zip) |
| Windows on Arm (ARM64) | [Install ARM64](https://github.com/rusty-win-tools/Grid/releases/latest/download/Grid-windows-arm64.msi) | [ARM64 ZIP](https://github.com/rusty-win-tools/Grid/releases/latest/download/Grid-windows-arm64.zip) |

- **Installer:** Close the app before updating. Run the MSI, then open **Rusty Grid** from Start. It installs for your account only. Uninstall in **Settings > Apps** without removing your data or portable copies.
- **Portable:** Extract the **entire ZIP** into a new folder and run `Grid.exe`. Keep `rusty-grid-engine.exe`, the runtime, resources and subfolders together.

Both formats contain the WinUI 3 app, its local Rust engine, .NET and the Windows App SDK.
`Grid.exe` alone is not a portable copy. To check the download in PowerShell, run
`Get-FileHash .\Grid-windows-x64.msi -Algorithm SHA256`, replacing the filename with your MSI or ZIP.
Compare the hash with the entry in [SHA256SUMS.txt](https://github.com/rusty-win-tools/Grid/releases/latest/download/SHA256SUMS.txt) from the same release.

## Using Grid

Open one file at a time with **Choose file** or **Ctrl+O**, drop it anywhere in
the window, or send it from Rusty Hub. Grid reads **.csv, .tsv, .xlsx, .xls,
.xlsb, .xlsm, .ods and .parquet**. It does not require Office, a server or an
account. Importing and analyzing data never changes the source.

### Import a table

1. Review the file on **Open**. For delimited text, check the suggested comma,
   tab, semicolon or pipe separator against the sample (up to five records and
   twelve fields from the first 64 KiB). Choose double quotes, single quotes
   or no quoting. Within quoted values, double the quote character to escape it.
   Use UTF-8, UTF-16 with a byte-order mark, or select Windows-1252.
2. For a workbook, choose the worksheet. **Skip first** ignores leading
   records such as a title. Turn off **First record contains field names** to
   keep the next record as data. Parquet uses its own schema.
3. Select **Import table**. Grid streams data into a local, disk-backed index.
   Import, paging, filtering, sorting, analysis and export run on a worker
   thread. Use **Cancel** to stop long operations. A cancelled or failed
   replacement import leaves the previous table available.

Return to **Open** to change settings, choose another worksheet or reimport.
The index is a snapshot, not a live connection to the source.

### Browse, search and filter

- **Table** shows 256 rows at a time and renders only cells in the viewport.
  Scroll across fields or down a page. Use the arrows, **First**, **Last**
  or enter a 1-based result position in **Row #** and press **Go**. Drag
  **Width** to resize columns. Click a cell for its original data-row number
  and **Copy value**. Table text is abbreviated; copy and export use the full
  value. Row numbers refer to imported records, not physical file lines.
- Press **Ctrl+F**, type a literal substring and press Enter or **Apply**.
  Search includes hidden fields. Click a heading to cycle through ascending,
  descending and file order. Right-click it to add a condition, analyze that
  field or hide it.
- **Filter & sort** combines search with up to 12 conditions using AND.
  Choose text, blank or numeric tests. **Match case for text** affects
  search, text comparisons and text sorting. Numeric order puts invalid or
  missing values last in either direction. Equal values keep file order.
  **Apply to table** builds a new view; **Undo edits** restores the applied
  settings. **Clear and apply** returns to the original order and all rows.

### Analyze and export

- On **Analyze**, select a measure, optionally enable **Group by** and choose
  another field, then press **Analyze**. Counts, minimum, maximum, sum and
  mean cover **all matching rows**. The grouped table shows up to 50 exact
  group values by descending row count; case and whitespace matter. Long
  group labels may be abbreviated without changing the calculations.
- **Fields & export** (**Ctrl+E**) controls both the table and CSV. Check the
  fields to show or use **Only**. The field list profiles the original file.
  Apply or undo any pending search or filter edits before exporting.
- **Save CSV** writes field names and every matching row, in view order, to a
  separate comma-delimited UTF-8 file with CRLF record endings. **UTF-8 BOM**
  helps Excel detect the encoding. **Prefix potential formulas** adds an
  apostrophe before formula-like text, including headings. Turn this off for
  exact unprefixed values. Treat untrusted CSV as data, not spreadsheet
  instructions. The destination is replaced only after the write succeeds.

### Requirements, limits and local data

- Use a current 64-bit Windows 10 or 11 system with the Windows SQLite
  component (`winsqlite3.dll`). Grid uses no cloud processing or telemetry.
  Use local folders if you do not want Windows or another application to
  synchronize your input or export.
- Allow space on the system drive for the **expanded** table, row index,
  SQLite sort files and, during replacement, the previous index. Compressed
  sources can expand substantially. **Close table** or normal exit removes
  the working index. It is not encrypted. After an abnormal exit, with Grid
  closed, leftover `grid-index-*` folders under
  `%LOCALAPPDATA%\Rusty\Grid.WinUI` can be removed. Export uses a sibling
  `.grid-*.partial` file until completion.
- Maximum 512 fields, 8 MiB of decoded values per record and 1 KiB per
  heading. Blank or duplicate headings receive unique names. Short records
  are padded with blanks; later extra fields get generated names. Empty
  physical text lines and entirely empty worksheet rows are skipped.
- Workbooks use saved values, not formatting. Grid does not run macros or
  recalculate formulas. XLSX, XLSM and XLSB sheets stream cell by cell;
  shared strings and styles load in memory (192 MiB expanded limit).
  Legacy XLS and ODS readers load workbooks in memory: XLS is limited to
  64 MiB and ODS to 64 MiB of expanded `content.xml`. Convert larger or
  very sparse legacy sheets to CSV or XLSX first. Password-protected files
  are not supported.
- Use a single flat, unencrypted Parquet file with uncompressed, Snappy,
  gzip, Brotli, LZ4 or Zstandard pages. Nested, repeated or external columns
  and LZO are not supported. Metadata, expanded Zstandard pages and Zstandard
  windows are each limited to 64 MiB. The reader buffers metadata,
  dictionaries and column pages, not the entire dataset. Nulls display and
  export as blanks; binary fields use hexadecimal text.
- Values are indexed as text. Numeric comparisons, ordering and calculations
  use finite double-precision numbers with a decimal point or exponent;
  surrounding whitespace is ignored. Thousands separators, currency and
  percentages are not parsed. Rounding is possible, especially for integers
  above 2^53. Use text order for identifiers. Blank counts include whitespace.
  Cancellation is cooperative and may wait for a decoder or disk operation.

## App updates

**App updates > Check for updates** compares this copy with the latest stable release on GitHub.
Turn on **Check automatically** for daily checks while the app is open and an in-app notice for each new version.
Checks are optional and off by default. They request only this app's public release address, never upload
your files or install anything. Check preferences and results are saved locally.

## Worksets and offline guide

Open **Worksets** from the sidebar or press **Ctrl+Alt+J**. Search page names,
saved worksets and the built-in guide. Press Enter to open the first matching page.
Choose **Build**, add pages in the order you use them, rearrange the steps and
save a named workset. Reopen it under **Saved** and choose a step to go there.
Press **Ctrl+Alt+J** again to pick up at the next step. A step changes the view;
it never automatically runs a command. Up to 24 worksets are stored locally in
`worksets.txt` alongside appearance settings.

To reuse inputs, drop them into the app first. **Attach last drop** adds up to
64 local paths to a draft. Saving records the paths in plain text, not the files
or unsaved changes. Review the list and use **Open inputs in this view** to send
it through the normal drop handler. Existing format and item limits still apply.
Removing a workset never removes source files.

## WinUI 3 and local builds

The Windows downloads use WinUI 3 and a local Rust engine. Settings and
Worksets live in `%LOCALAPPDATA%\Rusty\Grid.WinUI`, separate from the classic app.

For a framework-dependent build, use the .NET 10 SDK, Windows App Runtime 2, stable Rust
for MSVC, Visual C++ tools and the Windows SDK:

```powershell
dotnet build .\winui\RustyGrid.csproj -c Release -r win-x64 -p:Platform=x64
cargo test --locked --release --manifest-path .\winui\engine\Cargo.toml
```

Open `Grid.exe` in the build output. Keep `rusty-grid-engine.exe` and
the other output files beside it. Press **Ctrl+Alt+J** for Worksets and help.

For a self-contained build, run `.\release.ps1` from the repository root.
It checks the Rust engine, publishes the WinUI project and verifies the ZIP
under `dist`. The root Cargo project also contains the classic interface.
GitHub Actions builds x64 and ARM64, checks the installers against the ZIPs,
and publishes both formats and checksums only for the PR merge at the tip of `main`.

## Build

Use stable Rust with the MSVC toolchain, Visual Studio C++ build tools and the Windows SDK. Run `cargo test --locked` and `cargo clippy --locked --all-targets -- -D warnings`.

For a native WinUI build, run `.\release.ps1 -Architecture x64` or `.\release.ps1 -Architecture arm64` with the corresponding Rust target and MSVC libraries installed. Run tests on the target architecture when cross-compiling.

### Build the Windows installer

From the repository root in PowerShell 7.3 or later, with the .NET 10 SDK:

```powershell
.\release.ps1 -Architecture x64
.\installer\build.ps1 -Architecture x64
```

Use `arm64` in both commands for Windows on Arm. The installer script restores WiX 5.0.2
in a temporary folder and checks every installed file against the ZIP before writing
the MSI to `dist`.
