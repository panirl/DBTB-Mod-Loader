# DBTB Mod Loader

<img width="535" height="202" alt="dbtbmodloaderlogo" src="https://github.com/user-attachments/assets/50b8c5a9-08ea-46c1-868b-43990d7d439b" />


A standalone **native Windows app** (Rust + egui) for managing local cosmetic-only mods in **Dragon Ball: The
Breakers**. Mods are managed by the app and
**merged into `cpk\data42.cpk` on disk** when you hit **Save** (game closed).
One vanilla backup, made once, guarantees you can always go back to base game.

```
dbtb-mod-loader.exe                      (opens the loader window)
dbtb-mod-loader --game "C:\...\DRAGON BALL THE BREAKERS"
```

<img width="1683" height="581" alt="image" src="https://github.com/user-attachments/assets/7ea3162a-e8bd-4188-a014-e5ece2f8c5f9" />


The app **asks for the game folder once** before anything else: on first
start it shows a setup screen where you bind the **DRAGON BALL THE BREAKERS
install folder** (usually
`C:\Program Files (x86)\Steam\steamapps\common\DRAGON BALL THE BREAKERS`).
Compatibility files must be installed after. The choice is
remembered across runs in a one-line `dbtb-mod-loader.cfg` next to the exe;
the loader state itself lives in `modmanager\state.json` inside the game
folder.

## The window

<img width="1673" height="577" alt="image" src="https://github.com/user-attachments/assets/b09c2845-3df2-47c8-94b2-fd7b5b23f3ff" />

<img width="1675" height="586" alt="image" src="https://github.com/user-attachments/assets/aca67bc4-21d5-44c4-806a-3f0cb9085445" />

<img width="1678" height="578" alt="image" src="https://github.com/user-attachments/assets/ddd12eed-b9a5-45ce-9a14-eab4d1e472f1" />

<img width="1673" height="581" alt="image" src="https://github.com/user-attachments/assets/d27ceed2-0741-40be-8350-709e7f9e88fa" />

<img width="1673" height="578" alt="image" src="https://github.com/user-attachments/assets/f144b675-d304-4a13-946e-2e26e8440132" />


Six tabs, short labels, details on hover:

| tab | what it does |
|---|---|
| **Mods** | **list (default) or grid** of installed mods (sortable by name / priority / enabled / files, searchable; the choice is remembered). Every mod keeps a fixed **details pane on the right**, whatever the window size. Grid cards are compact (splash art on top, clean name and version) with **Enable/Disable, Info and Update** buttons right on the card — no click-through needed. Rows and cards are clickable everywhere, including on their text and images, and splash art loads in the background so the list never freezes. The list of files a mod contains lives in its details pane. Import, Merge and **Save** live in the toolbar. |
| **Browse** | every file inside `data42.cpk` with search and one-click extract. After a **Save** the app reloads this tab automatically so you can see the result. |
| **Browse Community Mods** | community mods from [gamebanana.com/games/26842](https://gamebanana.com/games/26842) with image, version, author, description and **Download**. Installed mods are checked in the background and show **Update** (here and on the Mods tab) when the author ships a new version — updating always takes the latest file on the mod's page and replaces the installed copy cleanly. Zips downloaded from the website are matched to their page automatically. |
| **Updates** | GitHub releases: check on startup, one-click install after confirmation — the app closes itself, swaps the new exe in at the same location and restarts, so the **desktop shortcut and taskbar pin always open the newest version**. A **version selector to go back** to any previously downloaded release (with a warning) and the Desktop shortcut button are here too. |
| **Terminal** | the CLI in-app (the exe hides its console). Command history with ↑/↓; the job log lives here too. |
| **Setup** | bind / change the game folder, install or restore the **compatibility files**, and back up / restore the vanilla `data42.cpk`. |

Every destructive button asks first; every important control explains itself
on hover. The merge window and all long lists scroll properly, and the
**UI scale dropdown** in the bottom-left corner (100% – 200%, saved
automatically) zooms every element and all text in the app.

## Compatibility files (required before saving)

The game only loads mods with two files in place — both are **embedded in the
app** and installed with one click:

- `start_game.exe` → game root (`...\DRAGON BALL THE BREAKERS\`)
- `EOSSDK-Win64-Shipping.dll` → `...\DRAGON BALL THE BREAKERS\bin\`

The app checks whether both files already match the embedded versions. If
not, the **Setup tab** (and a banner on the Mods tab) shows **Apply** (backs
the originals up as `<file>.bak` next to them, then installs) and
**Restore** (puts the originals back). Both are only reachable after the
game folder is bound, and both refuse to run while the game is open.
**Saving, backing up or restoring data42.cpk is blocked until the
compatibility files are installed**, and everything that writes into the game
folder requires the game to be closed.

## Mods

- **Import mods — three ways, your choice of dialogs:** pick a file
  (`.zip`, `.cpk` or `.pak`) or pick a folder. A bare `.cpk`/`.pak` is turned
  into a mod automatically (the manifest is generated from the file name);
  zips and folders without a `mod.txt` get one generated too, so "importing
  modded cpks" always shows up in the mod list immediately.
- **Make a mod out of a CPK** — the same import path: select any `.cpk`/
  `.pak`, and it becomes an editable mod project.
- **Mod editor** (right pane): edit the **name, version, author, credits and
  description** (saved as soon as a field loses focus), attach a **splash
  image** (png/jpg — saved into the mod as `splash.png`), attach
  **screenshots**, see every file the mod provides, and **export as a ZIP or
  a folder** with the payload as `.cpk` or `.pak` — ready to share.
- **Enable / disable** each mod right on its card; conflicts (two mods
  touching the same file) are flagged with a **dropdown per file**: pick any
  mod as the winner, keep the automatic priority order, or choose **"keep
  the game's original file"** to ignore all mods for that file (the vanilla
  bytes are restored from the backup). By default **every mod file beats the
  game's file**.
- **Character parts from every mod at once** — the three character-unit
  tables (`CharaPartsList`, `CharaPartsMaterialPresetList`,
  `CharaPresetList`) are **merged instead of overridden**: when several mods
  replace characters, each mod's parts, material presets and character
  presets are combined with the game's own tables, so the mods' characters
  load together instead of only one mod working (crashes or missing
  textures were the old behaviour). Edited entries follow the priority
  order; every mod's new entries are added — including entries a tool
  rewrote into a different shape, which stay one entry per identity instead
  of becoming a duplicate. The game's own copy is **verified before it is
  used** — archives made by other tools (anything above the game's own
  `data01`…`data42` set, such as old experiments) are skipped and reported,
  never merged in. A **table carried by a single mod is checked too**: if
  the mod's copy holds every entry the game has, it is saved byte for byte;
  if it was built from an older game state, the game's own entries are
  restored and only the mod's changes are applied on top. If no archive
  holds a matching copy, the merge still runs safely: every mod's new
  entries are added and no shared entry is overwritten.
  No picker — the merge happens automatically on save.
- **Preset-swap mods combine too** — the reassignment kind of mod (one that
  re-points existing presets at other models instead of adding content, for
  example swapping Gamma 17's and Gamma 18's values around) now combines
  with anything: several such mods rewrite the same special costume-list
  record in `CharaPresetList`, and the merger combines them at page level —
  every mod's variant pages plus the game's own pages, one record, no
  duplicates — so "17 only" + "18 only" produce exactly what the manual
  "17 and 18" combined file carries, and they stack on top of addition mods.
  A same-shape rewrite of an existing entry (reference ids swapped, record
  length unchanged) is also recognized as that entry's edit instead of being
  appended as a second copy.
- **Remove** a mod from its details pane (asks first; the mod's folder is
  deleted with it — also when its files are missing on disk).
- **🧩 Merge mods into one** — combine several mods into a single new mod
  (with its own manifest), choosing the winner for every conflicting file;
  the source mods can be disabled automatically. Optionally **inherit the
  name, version, description and splash art** of one of the merged mods so a
  merge can simply extend an existing mod. The merged mod is a normal mod:
  enable it, edit it, export it.
- **Draft → Save** — nothing touches `data42.cpk` until you press **Save**.
  Save always writes a **CRI-canonical rebuild** (details below), verifies
  the result and only then swaps the file in.

## Mod metadata that survives the round trip

Every mod carries its metadata in a plain `mod.txt` next to the payload —
`name`, `version`, `author`, `credits`, `splash`, `screenshots`,
`description`, `url` (plus any extra keys such as the GameBanana
identifiers). Exporting a mod as a **zip or a folder packs all of it
together: mod.txt + payload + splash.png + every stored screenshot**, so:

- a mod exported from the loader keeps **its author, description, credits,
  splash art and screenshots** when someone else imports it — nothing is
  lost between export and import;
- the same package is exactly what you upload to GameBanana: the site's
  screenshots, description and key authors match what the zip carries.

## GameBanana community mods

The Browse Community Mods tab (GameBanana) lists the mods published for the game
(`apiv11/Mod/Index?_aFilters[Generic_Game]=26842`, paged, with thumbnails).
Each entry shows the image, name, version, author, last update and download
count; the right pane shows the full description, the key authors and the
downloadable file.

- **Download** imports the mod into the list like any other import and
  stores `gb_id` / `gb_version` in its manifest. It also pulls the mod's
  **author, description, key authors, splash art and screenshots** from the
  GameBanana page into the installed mod — so a download that ships without
  a `mod.txt` still shows up with its full info. Values inside the package
  itself always win, so a zip exported from the loader keeps its own richer
  metadata.
- If the same GameBanana mod is already installed and the author published a
  new version, the entry (and the mod card in the Mods tab) shows an
  **Update** button. Confirming shows the new version info and changelog
  first; the update replaces the installed mod **but is not applied to
  `data42.cpk` until you press Save**.

## Updates (this app)

- **Check on startup** — a checkbox in the Updates tab. When a newer release
  is found on GitHub a window opens with the release notes and an
  **Install update** button; nothing downloads without your confirmation.
- **Install update** downloads the portable zip into `releases\` next to the
  app, then the app **closes itself, swaps the new exe in at the same path
  and restarts as the new version** — the desktop shortcut and the taskbar
  pin always open the newest version. The Setup installer exe is only the
  fallback (when a release ships no zip); its script force-closes the
  running app first, installs and relaunches, so updates from older
  versions (1.5.0 and up) go through as well.
- **Releases** — the Scan / Open folder / Folder… buttons check the folder
  where previously downloaded releases are kept. When at least one release
  different from the running version is found, a **version selector**
  appears; switching asks for confirmation first. Switching uses the same
  in-place swap as an update — the app closes, the exe is replaced and the
  picked version opens, so shortcut and taskbar pin follow the switch:

  > Older releases may break current mods and app capabilities and can
  > behave unpredictably.

- **Add Desktop shortcut** creates a Desktop link to the running exe.

## Releases

Releases are Windows installs, both artifacts always present:

- `DBTB-Mod-Loader-<version>-portable.zip` — unzip anywhere, run
  `dbtb-mod-loader.exe`.
- `DBTB-Mod-Loader-Setup-<version>.exe` — installer (force-closes a running
  copy, copies the exe to `%LOCALAPPDATA%\DBTB-Mod-Loader`, optional Desktop
  shortcut, app icon, starts the app).

## What it does (CPK side)

- **Browse data42** — every entry with search and one-click extract.
- **Backup / restore** — before the first save the app makes a backup;
  restore puts the untouched vanilla archive back. The vanilla backup can
  only be made while **no mods are installed** (and the first Save makes it
  automatically from the still-untouched `data42.cpk`), so a modded archive
  can never end up as the "vanilla" backup. Both the backup and the restore
  are **verified to contain the credits file**.
- **The credits file is always kept** — the vanilla `data42.cpk` holds one
  file, the credits movie (`data\Common\UI\Movie\credit.usm`). Every save
  keeps it no matter which mods are installed, enabled or disabled: mod
  files are appended next to it, never replace it, and disabling all mods
  and saving never deletes it. A `data42.cpk` that lost it (for example one
  saved by an older version) gets it copied back in from the vanilla backup
  on the next save.
- **Unit-table merging** — the character tables live in the game's own
  archives; the loader reads the game's copy (TOC-only scan, the archive is
  never loaded whole) and **validates it before use** (it must parse, belong
  to the same table family and match the mods' own copies slot for slot;
  archives made by other tools — everything above the game's own
  `data01`…`data42` set — are skipped and reported), then aligns every
  installed mod's table against it entry
  by entry (records are matched by their identifier strings, so tools'
  in-place edits are recognized even when an entry's record changes length),
  keeps one slot per entry with the highest-priority mod's data
  in edited slots, and appends every mod's new entries. A table that only
  one mod carries is checked the same way: a mod copy that holds every game
  entry is saved byte for byte, a copy that lacks game entries gets them
  restored. Entry bytes are
  copied verbatim — nothing inside an entry is re-serialized, so the game
  reads exactly the structures it wrote. The combined table is re-parsed
  before the save, and the rebuilt archive is verified too — a build that
  does not read back cleanly never replaces data42.cpk.
- All long operations (load, import, save, export, downloads) run on a
  background thread — the window never freezes; progress and errors land in
  the Terminal tab.

## The CPK format (confirmed from the game)

The archive side is fully solved, verified against the game and the
community tooling:

- **Stored names**: `UPPER(HEX(SHA-256("IC4" + canonical path)))` — the
  canonical path is cut to 255 bytes, split on `/` and `\`, drops empty
  pieces and `.`, lets `..` remove the piece before it, lower-cases A–Z and
  joins with single `\`. Verified against **62,321 real table entries**.
  This names **brand-new files** (textures, models, sounds) without any
  lookup table.
- **Archive rules**: files are CRILAYLA-compressed when stored and full size
  differ (the loader decompresses natively); the **highest-numbered archive
  that holds a file wins** — and the loader merges into `data42.cpk`, the
  highest one, so anything added there loads over the game's own files.
- **Table format**: the header and indexes are CRI `@UTF` tables behind the
  standard CRI byte mask (flag 0 in the 16-byte section sig = masked body).

**How the loader writes `data42.cpk`** — the exact layout of the community
builder whose archives are proven in-game:

```text
[0x000..0x800] the base's first 0x800 bytes, header block updated in place
[0x800]        "TOC " file index (masked exactly like the base)
[0x40-aligned] "ITOC" id index, rebuilt (ID, TocIndex), when the base had one
[0x800-aligned] files, each on a 2,048-byte boundary, sorted by stored name
```

`FileOffset` counts from the TOC (verified on every shipped archive); new
files are stored uncompressed with fresh sequential IDs; replaced files keep
their original IDs; `EnabledPackedSize = EnabledDataSize = 2 × Σ FileSize`.
Every build is written to a `.part` file and renamed only when complete, then
read back and checked entry by entry — a failed build never damages the game
folder. The parse side scores every scramble convention and offset base
against hard facts (section sigs, table overlap, CRILAYLA magics, name-
database hits, first-payload == ContentOffset) before accepting it.

A slightly truncated data42 copy (the TOC claims a few hundred bytes more
than the file holds) is **not an error**: the rebuild writes the readable
bytes with their true size, which also makes the saved file self-consistent.

## ResCSV — the game's resource tables

The tables inside the archives (character lists, texture registries…) use
the game's little-endian ResCSV format, which the loader reads and writes:
u32 row and column counts, 12 bytes per row (cell-table offset, cell count,
data offset — from the file start), 8 bytes per cell (value offset from the
row's data, type). Types: 0 = text (**AES-256-CBC/PKCS#7 with the game's
table key, upper-case hex**), 2 = u32, 3 = f32, 4 = i8, 5 = i16, 6 = id-like
u32, 1/7 = empty. Validated on the shipped `ui_text_pl.msgc` (5,882 rows —
the text decrypts to readable strings).

## Build

Windows (the usual case):

```
rustup installer from https://rustup.rs
cargo build --release
   ->  target\release\dbtb-mod-loader.exe   (double-click = opens the app)
```

That is the whole story — the published source has no build scripts or
workflows. (The maintainer packages releases with the separate `.bat`
tools kept outside this repository.)

Linux/macOS: the same `cargo build --release`. Dependencies are pure Rust:
`eframe/egui` (window), `rfd` (native file dialogs), `image` (splash
previews), `flate2`, `aes`, `cbc`, plus hash crates for the diagnostics.
HTTP (GitHub / GameBanana / downloads) uses the `curl` that ships with
Windows 10+ — no TLS stack is bundled.

## CLI commands (optional, the window is the main interface)

```
list | browse | extract <name> <out> | import <zip|cpk|pak|folder>
set <Mod>=on|off ... | conflicts | prio <Mod> [delta] | prio-file <file> <Mod>
backup | restore | save | toc | probe | crack ... | hashlab <name>
options: --game <dir> (dir containing cpk\data42.cpk)
```

## Tests

`cargo test` — unit round-trips for every scramble convention, mod
import/export round trips, the canonical rebuild on a truncated base, the
per-file "keep the game's file" restore-from-backup, `merge_mods_into`
with explicit winners, compatibility-file apply/restore round trips,
GameBanana update detection and version comparison, plus regression tests
that parse real archives (skipped when the files are absent).
