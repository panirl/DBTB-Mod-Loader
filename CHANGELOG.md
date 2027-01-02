# Changelog

## v1.8.4

### Fixed: the in-app updater really closes and reopens the app now

- **Updates from any old version (1.5.0 and up) work again.** The updater
  used to download the Setup installer and start it while the app was still
  running — but a running app locks its own exe, so the installer's copy
  step failed with "the file is in use by another process" (visible in the
  Windows Event Log) while IExpress still announced "has been installed".
  Nothing was ever replaced and the app never closed, so every retry hit
  the same wall. Two changes fix this for good:
  - **The updater prefers the portable zip.** It is installed the way the
    app always promised: download → the app closes itself → the new exe is
    swapped in at the same path → the new version starts. Desktop shortcut
    and taskbar pin keep opening the newest version. The Setup installer is
    only the fallback now.
  - **The Setup installer force-closes the app first.** Its install script
    now stops every running copy of the loader, waits until the exe is
    writable, copies, refreshes the desktop shortcut and starts the new
    version by itself. So even an old 1.5.0 client — whose own updater
    still downloads the installer — ends up closed, updated and reopened.
    The installer also no longer pops a "has been installed" message; it
    just does it.
- **The Releases version selector truly switches versions.** Switching used
  to launch the selected release from its own folder next to the app,
  leaving the desktop shortcut and taskbar pin on the old copy — and the
  swapped-in version and the shortcut slowly drifted apart. Switching now
  goes through the same in-place swap as an update: pick v1.5.0 while
  running v1.8.4 and the app closes, the exe is replaced and v1.5.0 opens,
  exactly the version the shortcut opens from then on.
- **The swapper force-closes lingering copies.** If a second loader window
  was open during an update, it used to keep the old exe busy; the swapper
  now stops leftover loader processes before finishing the swap, so the
  new version always takes over cleanly.
- The Inno Setup installer (GitHub Actions pipeline) gets the same
  treatment: it installs to the same per-user location as the IExpress
  installer, force-closes a running app before replacing (`CloseApplications=force`)
  and starts the new version after silent installs too.

## v1.8.3

### Fixed: preset-swap (reassignment) mods now combine with each other

- **Two mods that reassign the same special record now merge at page
  level.** Some mods don't add anything — they re-point existing presets at
  other models by rewriting one special record inside
  `CharaPresetList.cpl` (the costume-list record: a fixed header followed by
  variant pages). Two such mods — for example "17 only" and "18 only",
  which swap Gamma 17's and Gamma 18's values around — each rewrite that
  record with their own pages. The old merger could not reconcile the two
  records (different page ids, sometimes the same length) and appended BOTH
  copies, leaving the same entry in the table twice: the game crashed on
  startup whenever such mods were combined, or combined with anything else
  that carries that file. The merger now recognizes the costume-list shape
  and combines the colliding records the way the game-proven manual combine
  does: shared header, every mod's pages (highest priority first), then the
  game's own pages — one record, no duplicates, every mod's reassignment
  active at once. Verified against the real files: merging "17 only" with
  "18 only" now reproduces the pages of the manually combined "17 and 18"
  file exactly, byte for byte, and stacks on top of Pan-GT and addition
  mods.
- **A same-shape rewrite of an existing entry is an edit, not a duplicate.**
  A tool that swaps an entry's reference ids sometimes keeps the record's
  length while changing its identifier bytes. The aligned walk now matches
  such a rewrite to its own slot when the tables agree slot-for-slot, the
  record length is unchanged and the entry's primary identifier survives —
  before, the rewritten entry was appended next to the original, which put
  the same entry key into the table twice and stopped the game from booting.
- **A single mod's copy of the special record is rewritten into the slot
  too** (its pages joined with the game's own pages) instead of being
  appended as a second copy of the entry.

## v1.8.1

### Fixed: reassignment mods (preset-id swaps) no longer crash the game

- **A mod that reassigns an existing entry is now treated differently from
  a mod that adds new content — automatically, for any mod that does this.**
  Some mods don't add anything: they point an existing survivor-skin preset
  (for example Chichi's) at a different in-game model by swapping a few
  reference ids. Mod tools apply that rewrite by keeping the entry's data,
  rewriting its record (references swapped, added or removed, sometimes the
  record shortened) and appending the modified copy at the END of the file.
  The merger used to treat that appended copy as a brand-new entry — the
  combined table then held the original AND the copy, and the game crashed
  on startup the moment such a mod was enabled together with other mods.
  The merger now recognizes the pattern (same data blob, record overlapping
  the slot's own record almost completely, record length changed) and
  replaces the slot's record in place instead of appending — highest
  priority wins when several mods reassign the same entry.
- **A final duplicate guard backs every matcher up.** Nothing appended can
  leave the merger as a rewritten copy of an entry the table already
  carries; such a copy is dropped (the table already holds that entry, so
  nothing is lost) and the save report names the mod it came from. Additions
  that merely share a data blob or an entry id — normal for whole families
  of presets — are never touched.
- Verified against real reassignment mods (a Chichi→Pan-GT preset swap) and
  the tool's own replacement-style output combined with the three example
  character mods in every provider order, with and without the game's own
  table available; regression tests cover the appended-rewrite, priority
  and duplicate-guard paths.

## v1.8.0

### Fixed: preset-list mods now combine cleanly with everything else

- **A table carried by a single mod is now checked against the game's own
  copy.** A mod that is the only one touching a shared table (for example a
  character mod that ships only `CharaPresetList.cpl`) used to have its file
  saved into the game as-is, no questions asked. If that file was built from
  an older game state, it silently deleted entries the current game still
  needs — and the game refused to boot. The manager now validates the mod's
  copy against the game's own table before using it: when the mod's file
  carries every game slot it is kept byte for byte (nothing is
  re-serialized); when it does not, the game's entries are restored and only
  the mod's own edits and additions are carried over.
- **A rewritten record with a different length is an edit, not a new entry.**
  Mod tools can reshape an entry's record — a preset that gains or loses a
  reference list — while keeping its identifiers. Such an entry was treated
  as unknown and appended a second copy of the same identity at the end of
  the table; with two mods sharing the table, the combined file carried the
  same preset twice, which stops the game from loading. The matcher now
  follows the identifiers: one slot per identity, the highest-priority
  mod's data wins.
- **The game's own copy lookup ignores tool layers above the game's own
  archives.** The game ships `data01.cpk` … `data42.cpk`; archives numbered
  above 42 (or not named `dataNN.cpk` at all) were made by other tools and
  are never read as the game's own data — the save report names them
  instead. This replaces the entry-count heuristic, which could also reject
  the game's own copy after a game update (when the game's table
  legitimately holds more entries than a mod's older copy).
- Verified against a real CpkMaker-built preset-list mod combined with the
  three example character mods — alone, with each of them, and with all
  three — with and without an old experiment archive in the game folder:
  the mod's table reaches the game byte for byte in every combination, and
  the combined parts/material-preset tables keep every mod's wiring
  (regression tests included).

## v1.7.0

### Fixed: combined tables could still be built from the wrong base

- **The game's own tables are now verified, not just looked up.** Any
  archive in the game's `cpk` folder that carries a unit table's hashed name
  was trusted as the game's own copy — including archives written by other
  tools (old experiments, half-built packs under game-like names).
  Such a copy sat at the front of the scan order, silently became the merge
  base, and seeded the combined tables with stale data the game rejects on
  startup. Every candidate is now validated before use: it must read as a
  unit table, belong to the same table family as the mods' own copies, hold
  no more entries than any mod's copy, and match the mods' copies slot for
  slot. A copy that fails any check is skipped with a report naming the
  archive and the reason.
- **Combining without a verified game copy can no longer erase anything.**
  When no archive passes validation, the merge previously let mods overwrite
  shared slots of the highest-priority mod's table — an untouched slot in one
  mod looked like an edit and wiped another mod's change. The fallback merge
  is now additions-only: every mod's new entries are added, and no shared
  slot is ever replaced.
- **Combined tables must read back cleanly or the save refuses.** The
  combined table is re-parsed before it enters the archive; on failure the
  highest-priority mod's own (game-proven) file is used and the reason is
  reported.
- **Rebuilt archives are verified before anything is written.** The merged
  `data42.cpk` is re-parsed after the build (every entry present, every
  payload byte-identical); a build that does not read back cleanly never
  replaces the working archive on disk. The same verification covers the
  automatic backup repair and merged-mod archives.
- **The archive writer's index layout is computed, not estimated.** The
  content section started after a fixed-size guess of the id index; an index
  larger than the guess could overlap the first stored files. The index is
  now built first and the content starts strictly after it.
- The three-table union itself was re-checked against three real
  CpkMaker-built example mods that share the parts and material preset
  tables: all three mods' characters keep their wiring and their material
  presets in one combined table (regression tests included).

## v1.6.1

### Fixed: the game crashed on startup when conflicting mods were enabled together

- **Enabling two mods that share a file no longer stops the game from
  launching.** The table merge introduced in v1.6.0 wrote the combined
  character tables in a layout the game has never produced itself: the
  game's own writer (and every mod tool) stores newly appended entries as a
  `blob + record` pair after the table's record region, and the real tables
  carry such pairs (the material preset list alone ships dozens of them).
  The old combined tables flattened those pairs into the body regions —
  a 1.5 MB rearrangement on real tables — and the game refused to load the
  result. Combined tables now reproduce the game's exact region order
  (`entry table → body blobs → record region → appended blob+record pairs`),
  down to every byte: the loader's rebuild of every real game table and mod
  table in the test set is byte-identical to the original file, and a merge
  only changes the entries that actually need to change (an edited slot with
  the same shape touches nothing but its own bytes).
- Same-shape edits stay in place: when a mod's entry keeps the game's field
  count, every other byte of the table — including all appended pairs —
  stays at its original position.
- A mod whose table cannot be read is now reported (its table entries are
  left out of the merge, its other files still load) instead of being
  dropped silently.
- Everything else from v1.5.0 and v1.6.0 is unchanged.

## v1.6.0

### Character mods load together

- **The three character-unit tables are merged, not overridden.**
  `CharaPartsList.cptl`, `CharaPartsMaterialPresetList.cpmp` and
  `CharaPresetList.cpl` list every character part, material preset and
  character preset the game knows. When two mods each replace a character,
  the old behaviour let only ONE mod's table load — the other mods crashed
  the game or showed missing textures. The loader now reads the game's own
  tables out of the archives, aligns every enabled mod's table against them
  entry by entry, keeps one slot per entry (the highest-priority mod's data
  wins a slot two mods both edited) and appends every mod's new entries —
  so **all installed character mods load together**.
- **Exact, verbatim merging.** Entries are matched by their records
  (byte-for-byte where a mod kept the game's structures, by identifier
  strings where a mod's tool rewrote a record in place), and every blob and
  record is copied verbatim into the combined file — nothing inside an
  entry is re-serialized, so the game reads exactly the structures it
  wrote. The merge is verified against real mod tables: every entry of
  every mod survives, byte for byte.
- **Works everywhere the loader works.** The combined tables are built at
  every save, and the "merge mods into one" feature also puts combined
  tables into the merged mod. Disabling a mod (or picking "keep the game's
  original file" for a table) restores the previous behaviour exactly.
- The merge dialog and the per-file conflict list show these tables as
  **"combined"** — there is no winner to pick, every mod keeps its content.

## v1.5.0

### App updates

- **In-place self-update.** Installing an update now replaces the running app
  at its exact current location: the app downloads the release, closes itself,
  a small hidden helper swaps in the new exe and the new version starts by
  itself. No clicks needed after the download.
- **Version-independent shortcuts.** The exe path never changes across
  updates, so the desktop shortcut, the taskbar pin and the Start menu entry
  keep opening the newest version every time. The shortcut is refreshed after
  each update; nothing of the old version is left in shortcuts or bindings.
- **Clean leftovers.** After an update the only thing kept from it is the
  release zip in the `releases` folder (still usable for rollback from the
  Updates tab). Staged exe copies and extracted release folders from previous
  versions are removed automatically.

### No more terminal windows

- Every background action (update checks, downloads, shortcut creation, CLI
  helpers) now runs fully hidden. No console window flashes or flickers while
  the app works — everything happens inside the window.

### Clicking

- Mod splashes and screenshots are decoded on background threads, so the mod
  list and grid never freeze while images load. List rows, grid cards and
  community-mod rows are clickable everywhere — on the text, on the images
  and on the empty space between them — immediately, not only after images
  finish loading.

### GameBanana mod updates

- Installed mods downloaded from GameBanana are checked in the background
  (each mod against its own page, not just the visible browse list). When the
  author uploads a new file, an **Update** button appears next to the mod in
  the Mods list, on the grid card and in the Browse Community Mods tab.
- Updates always fetch the **latest file with the highest version** from the
  mod's page (never just the first file listed) and replace the installed
  copy cleanly — enabled state and priority are kept, no stale files remain.
- Mods installed from a zip downloaded on the website are recognized too:
  they are matched to their GameBanana page automatically and get update
  checks from then on.

### GameBanana metadata

- Export / import keeps the full GameBanana metadata set: splash art,
  author, screenshots, description, key authors and pictures survive an
  export → upload → download → import round trip.

### Fixes carried in this release

- The vanilla `data42.cpk` credits file (`data/Common/UI/Movie/credit.usm`)
  is protected: it can never be deleted by disabling mods, mod files are
  appended next to it, backups and restores always keep it, and a manual
  vanilla backup is refused while mods are installed.
- Grid view shows every mod in compact tiles with the details pane always
  reserved on the right; **List is the default view** and the choice is
  remembered.

## v1.4.0

- Renamed the app to **DBTB Mod Loader** everywhere (window, exe, README,
  installer) and added the in-app terminal, UI scale setting and the
  setup-first game-folder binding.
- CRI-canonical CPK rebuild layout, atomic saves and structural fixtures.
