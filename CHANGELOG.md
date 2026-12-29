# Changelog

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
