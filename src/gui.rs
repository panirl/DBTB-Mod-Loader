//! Native window UI (egui/eframe + rfd native file dialogs) — no browser, no
//! server. The window owns the loader state; every long operation (load,
//! import, save, export, GameBanana download, update install) runs on a
//! background thread and reports through a channel so the UI never blocks.
//! The game directory is remembered across runs in a small cfg file next to
//! the executable; app settings live in a sibling JSON file.

use crate::compat;
use crate::cpk::Cpk;
use crate::gamebanana::{self, GbDetail, GbMod};
use crate::http;
use crate::merge;
use crate::mods::{self, State};
use crate::names::Resolver;
use crate::updates::{self, InstallAction, LocalRelease, ReleaseInfo};
use eframe::egui;
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;

pub const APP_NAME: &str = "DBTB Mod Loader";
pub const APP_VERSION: &str = updates::APP_VERSION;
pub const GITHUB_URL: &str = "https://github.com/panirl/DBTB-Mod-Loader";

// ----------------------------------------------------------------- messages

#[derive(Debug)]
pub enum JobMsg {
    Log(String),
    Progress(u8, String),
    State(Box<State>),
    Loaded(Vec<EntryInfo>, String),
    Done(String),
    Failed(String),
    /// a newer GitHub release was found
    ReleaseFound(Box<ReleaseInfo>),
    /// one page of GameBanana mods
    GbPage(Box<gamebanana::GbPage>),
    /// one GameBanana mod profile
    GbDetail(Box<GbDetail>),
    /// release download finished with this outcome
    InstallResult(InstallAction, String),
    /// terminal command output
    TerminalOut(String),
    /// an installed GameBanana mod has a newer file on the site
    /// (mod name, remote version or date)
    GbUpdate(String, String),
    /// a mod imported from a website zip was matched to its GameBanana page
    /// (mod name, GameBanana mod id)
    GbLink(String, u64),
    /// log then quit (used when the new app version takes over)
    Exit(String),
}

#[derive(Debug, Clone)]
pub struct EntryInfo {
    pub raw_key: String,
    pub shown: String,
    pub status: String,
    pub size: u64,
}

pub enum Job {
    /// load state.json for `dir` (or a fresh state) + parse data42.cpk
    Load(PathBuf),
    Import(PathBuf, Box<State>),
    Save(Box<State>),
    Extract { raw_key: String, out: PathBuf },
    ExportMod {
        name: String,
        manifest: BTreeMap<String, String>,
        dest: PathBuf,
        as_zip: bool,
        pak: bool,
    },
    MergeMods {
        name: String,
        sources: Vec<String>,
        winners: BTreeMap<String, String>,
        disable_sources: bool,
        /// source mod to copy version / author / description / splash art from
        inherit: Option<String>,
        st: Box<State>,
    },
    CompatApply,
    CompatRestore,
    CheckUpdates,
    DownloadRelease(Box<ReleaseInfo>),
    GbList(u32),
    GbDetail(u64),
    GbDownload { id: u64, st: Box<State>, page: u32 },
    Terminal(String, PathBuf),
}

// ------------------------------------------------------------------- state

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Mods,
    Browse,
    Gamebanana,
    Updates,
    Terminal,
    Setup,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum View {
    List,
    Grid,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sort {
    Name,
    Priority,
    Enabled,
    Files,
}

impl Sort {
    fn label(self) -> &'static str {
        match self {
            Sort::Name => "Name",
            Sort::Priority => "Priority",
            Sort::Enabled => "Enabled",
            Sort::Files => "Files",
        }
    }
}

/// The zoom presets offered in the bottom-left UI scale dropdown.
pub const UI_SCALES: [f32; 5] = [1.0, 1.25, 1.5, 1.75, 2.0];

#[derive(Debug, Clone)]
pub struct Settings {
    pub check_updates: bool,
    /// relative interface zoom (1.0 = 100%)
    pub ui_scale: f32,
    /// the mod list presentation — List is the default
    pub view: View,
}

impl Default for Settings {
    fn default() -> Self {
        Self { check_updates: false, ui_scale: 1.0, view: View::List }
    }
}

fn closest_scale(n: f32) -> f32 {
    let mut best = UI_SCALES[0];
    for s in UI_SCALES {
        if (n - s).abs() < (n - best).abs() {
            best = s;
        }
    }
    best
}

/// A stable snapshot of the merge dialog data. It is rebuilt only when the
/// set of picked mods changes, so widget ids never shuffle between frames —
/// clicks keep landing on the right control and the dialog stops lagging.
pub struct MergeSnap {
    /// picked mod names this snapshot was built from
    pub sig: String,
    /// conflicts between the picked mods: (file key, providers, highest priority first)
    pub conflicts: Vec<(String, Vec<String>)>,
    /// character-unit tables the merger combines automatically:
    /// (file key, providers, highest priority first)
    pub merged_tables: Vec<(String, Vec<String>)>,
}

#[derive(Default)]
pub struct GbState {
    pub list: Vec<GbMod>,
    pub total: u64,
    pub page: u32,
    pub selected: Option<usize>,
    pub detail: Option<GbDetail>,
    /// installed mod name -> remote version with an update
    pub updates: BTreeMap<String, String>,
    /// GameBanana image url -> texture
    pub images: BTreeMap<String, egui::TextureHandle>,
    /// image urls currently being fetched
    pub pending: HashSet<String>,
    /// a detail request that should open the confirm dialog
    pub action: Option<u64>,
    /// mod awaiting download/update confirmation
    pub confirm: Option<GbDetail>,
    pub message: String,
}

pub struct GuiState {
    pub st: State,
    pub page: Page,
    pub game_dir: String,
    pub search: String,
    pub entries: Option<Arc<Vec<EntryInfo>>>,
    pub log: Vec<String>,
    pub busy: bool,
    pub status: String,
    pub confirm_save: bool,
    pub confirm_restore: bool,
    pub selected: Option<usize>,
    pub loaded_backup: bool,
    // mod editor
    pub sel_mod: Option<String>,
    pub synced_mod: Option<String>,
    pub ed_name: String,
    pub ed_version: String,
    pub ed_author: String,
    pub ed_credits: String,
    pub ed_desc: String,
    pub exp_zip: bool,
    pub exp_pak: bool,
    // mods list presentation
    pub view: View,
    pub sort: Sort,
    pub mod_search: String,
    // merge-mods modal
    pub merge_open: bool,
    pub merge_name: String,
    pub merge_picked: Vec<bool>,
    pub merge_disable: bool,
    pub merge_winners: BTreeMap<String, String>,
    /// mod whose name/version/description/splash art the merged mod copies
    pub merge_inherit: Option<String>,
    pub merge_snap: Option<MergeSnap>,
    // mod splash textures: mod name -> (signature, texture)
    pub textures: BTreeMap<String, (String, egui::TextureHandle)>,
    // screenshot textures: file path -> (signature, texture)
    pub shot_textures: BTreeMap<String, (String, egui::TextureHandle)>,
    // app settings + updates
    pub settings: Settings,
    pub update_prompt: Option<ReleaseInfo>,
    pub releases: Vec<LocalRelease>,
    pub release_sel: Option<usize>,
    pub confirm_switch: Option<usize>,
    // compatibility files
    pub compat: compat::CompatState,
    pub confirm_compat_apply: bool,
    pub confirm_compat_restore: bool,
    // GameBanana
    pub gb: GbState,
    // terminal
    pub terminal_input: String,
    pub terminal_history: Vec<String>,
    pub terminal_hist_idx: Option<usize>,
    // save -> auto reload into browse
    pub pending_reload: bool,
    // first-run setup: the game folder must be bound (and contain
    // cpk\data42.cpk) before anything else — including the compatibility
    // files — becomes available
    pub bound: bool,
    pub setup_pick: String,
    // remove-mod confirmation: name of the mod awaiting confirmation
    pub confirm_remove: Option<String>,
}

pub struct App {
    pub g: GuiState,
    pub rx: Receiver<JobMsg>,
    pub tx: Sender<JobMsg>,
    /// background GameBanana thumbnail fetches: (url, bytes)
    pub img_rx: Receiver<(String, Option<Vec<u8>>)>,
    img_tx: Sender<(String, Option<Vec<u8>>)>,
    /// background splash/screenshot decode results (never decoded on the UI
    /// thread — a slow disk or a huge image must never freeze the mod list)
    tex_rx: Receiver<TexResult>,
    tex_tx: Sender<TexResult>,
    /// mod names with a splash decode in flight
    splash_pending: HashSet<String>,
    /// screenshot paths with a decode in flight
    shot_pending: HashSet<String>,
    /// "key:sig" pairs that failed to decode once (no retry storm)
    tex_failed: HashSet<String>,
    /// the OS pixels-per-point, captured before any UI-scale zoom is applied
    base_ppp: Option<f32>,
}

/// A texture decode that finished on a background thread.
enum TexResult {
    Splash { key: String, sig: String, img: Option<egui::ColorImage> },
    Shot { key: String, sig: String, img: Option<egui::ColorImage> },
}

impl App {
    pub fn log(&mut self, line: impl Into<String>) {
        self.g.log.push(line.into());
        if self.g.log.len() > 4000 {
            self.g.log.drain(0..1000);
        }
    }

    pub fn start_job(&mut self, job: Job) {
        if self.g.busy {
            self.log("another operation is still running…");
            return;
        }
        self.g.busy = true;
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let r = run_job(job, &tx);
            if let Err(e) = r {
                let _ = tx.send(JobMsg::Failed(e));
            }
        });
    }

    pub fn sync_state(&mut self) {
        if let Err(e) = mods::save_state(&self.g.st) {
            self.log(format!("state save failed: {e}"));
        }
    }

    /// Remember the game dir in the cfg file next to the executable.
    pub fn remember_game_dir(&mut self) {
        let dir = self.g.game_dir.trim().trim_matches('"').trim_matches('\'');
        self.g.st.game_dir = PathBuf::from(dir);
        if let Some(cfg) = cfg_path() {
            let _ = std::fs::write(cfg, dir);
        }
    }

    pub fn refresh_compat(&mut self) {
        self.g.compat = compat::status(&self.g.st.game_dir);
    }

    pub fn save_settings(&self) {
        let s = &self.g.settings;
        let view = match s.view {
            View::List => "list",
            View::Grid => "grid",
        };
        let j = format!(
            "{{\n  \"check_updates\": {},\n  \"ui_scale\": {},\n  \"view\": \"{}\"\n}}\n",
            s.check_updates, s.ui_scale, view
        );
        if let Some(p) = settings_path() {
            let _ = std::fs::write(p, j);
        }
    }

    /// A merged-mod name derived from `base` that does not collide with an
    /// existing mod (the source mod stays in the list, so its own name is
    /// always taken).
    fn unique_merge_name(&self, base: &str) -> String {
        let base = base.trim();
        if base.is_empty() {
            return "Merged pack".into();
        }
        let taken = |n: &str| self.g.st.mods.iter().any(|m| m.name == n);
        if !taken(base) {
            return base.to_string();
        }
        for i in 1..100 {
            let cand = if i == 1 {
                format!("{base} (merged)")
            } else {
                format!("{base} (merged {i})")
            };
            if !taken(&cand) {
                return cand;
            }
        }
        format!("{base} merged")
    }

    /// Build (or rebuild) the merge dialog snapshot for the given picked mods.
    fn build_merge_snapshot(&mut self, picked: &[String], sig: String) {
        let mut conflicts: Vec<(String, Vec<String>)> = Vec::new();
        let mut merged_tables: Vec<(String, Vec<String>)> = Vec::new();
        if !picked.is_empty() {
            let mut mf = BTreeMap::new();
            for name in picked {
                if let Some(m) = self.g.st.mods.iter().find(|m| &m.name == name) {
                    mf.insert(name.clone(), m.files.clone());
                }
            }
            for (k, v) in mods::conflicts(&mf) {
                let mut providers = v;
                providers.sort_by_key(|p| {
                    self.g
                        .st
                        .mods
                        .iter()
                        .find(|m| &m.name == p)
                        .map(|m| m.priority)
                        .unwrap_or(0)
                });
                providers.reverse(); // highest priority first = the default pick
                if crate::unitdata::is_unit_path(&k) {
                    // character-unit tables are combined automatically — no
                    // winner to pick, every mod keeps its own content
                    merged_tables.push((k, providers.clone()));
                    continue;
                }
                conflicts.push((k, providers));
            }
        }
        // seed the winner map with each conflict's default provider and drop
        // entries for keys that are no longer conflicted
        for (k, providers) in &conflicts {
            self.g
                .merge_winners
                .entry(k.clone())
                .or_insert_with(|| providers.first().cloned().unwrap_or_default());
        }
        let keys: HashSet<&String> = conflicts.iter().map(|(k, _)| k).collect();
        self.g.merge_winners.retain(|k, _| keys.contains(k));
        self.g.merge_snap = Some(MergeSnap { sig, conflicts, merged_tables });
    }

    fn save_editor_metadata(&mut self, name: &str) {
        let Some(idx) = self.g.st.mods.iter().position(|m| m.name == name) else {
            return;
        };
        let manifest = &mut self.g.st.mods[idx].manifest;
        manifest.insert("name".into(), self.g.ed_name.trim().to_string());
        manifest.insert("version".into(), self.g.ed_version.trim().to_string());
        manifest.insert("author".into(), self.g.ed_author.trim().to_string());
        manifest.insert("credits".into(), self.g.ed_credits.trim().to_string());
        manifest.insert("description".into(), self.g.ed_desc.trim().to_string());
        self.g.synced_mod = self.g.st.mods.get(idx).map(|m| m.name.clone());
        self.sync_state();
    }

    /// Select a mod for the details pane (never panics when the mod vanished).
    fn select_mod(&mut self, name: &str) {
        if self.g.sel_mod.as_deref() != Some(name) {
            self.g.sel_mod = Some(name.to_string());
            self.g.synced_mod = None;
        }
    }

    /// Remove a mod by NAME (never by index), delete its folder on disk when
    /// it exists and clear every reference to it. Missing files are fine —
    /// removing a mod that was never written to disk must not crash.
    fn remove_mod(&mut self, name: &str) {
        if let Some(pos) = self.g.st.mods.iter().position(|m| m.name == name) {
            self.g.st.mods.remove(pos);
        }
        let dir = self.g.st.mod_dir(name);
        if dir.exists() {
            if let Err(e) = std::fs::remove_dir_all(&dir) {
                self.log(format!("could not delete the mod folder: {e}"));
            }
        }
        if self.g.sel_mod.as_deref() == Some(name) {
            self.g.sel_mod = None;
            self.g.synced_mod = None;
        }
        self.g.textures.remove(name);
        self.g.gb.updates.remove(name);
        self.splash_pending.remove(name);
        self.tex_failed.retain(|k| !k.starts_with(&format!("{name}:")));
        self.g.confirm_remove = None;
        self.log(format!("removed mod '{name}'"));
        self.sync_state();
    }

    /// Open the GameBanana confirm dialog for a remote mod id.
    fn gb_request(&mut self, id: u64) {
        if let Some(d) = &self.g.gb.detail {
            if d.base.id == id {
                self.g.gb.confirm = Some(d.clone());
                return;
            }
        }
        self.g.gb.action = Some(id);
        self.start_job(Job::GbDetail(id));
    }

    /// Jump to GameBanana for an installed mod that has an update.
    fn open_gb_update(&mut self, mod_name: &str) {
        let id = self
            .g
            .st
            .mods
            .iter()
            .find(|m| m.name == mod_name)
            .and_then(|m| m.manifest.get("gb_id"))
            .and_then(|s| s.parse::<u64>().ok());
        self.g.page = Page::Gamebanana;
        match id {
            Some(id) => self.gb_request(id),
            None => {
                if self.g.gb.list.is_empty() {
                    self.start_job(Job::GbList(1));
                }
            }
        }
    }

    fn apply_compat(&mut self) {
        match compat::apply(&self.g.st.game_dir) {
            Ok(m) => {
                self.log(m);
                self.refresh_compat();
            }
            Err(e) => self.log(format!("ERROR: {e}")),
        }
    }

    fn restore_compat(&mut self) {
        match compat::restore(&self.g.st.game_dir) {
            Ok(m) => {
                self.log(m);
                self.refresh_compat();
            }
            Err(e) => self.log(format!("ERROR: {e}")),
        }
    }

    /// Fetch a GameBanana thumbnail in the background (once per url).
    fn ensure_gb_image(&mut self, url: &Option<String>) {
        let Some(url) = url else { return };
        if url.is_empty() || self.g.gb.images.contains_key(url) || self.g.gb.pending.contains(url) {
            return;
        }
        self.g.gb.pending.insert(url.clone());
        let tx = self.img_tx.clone();
        let u = url.clone();
        std::thread::spawn(move || match http::get(&u, "image/*", 20) {
            Ok(bytes) => {
                let _ = tx.send((u, Some(bytes)));
            }
            Err(_) => {
                let _ = tx.send((u, None));
            }
        });
    }

    /// Background check: does any installed GameBanana mod have a newer file
    /// on the site? Runs on a free thread (the busy flag stays free for user
    /// actions); results arrive as messages. Mods imported from a website zip
    /// carry no page id — they are matched by their exact mod name against
    /// the community list and linked, so they get update checks too.
    fn spawn_gb_update_checks(&self) {
        let mut linked: Vec<(String, u64, String, String, String)> = Vec::new();
        let mut unnamed: Vec<String> = Vec::new();
        for m in &self.g.st.mods {
            match m
                .manifest
                .get("gb_id")
                .and_then(|s| s.trim().parse::<u64>().ok())
            {
                Some(id) => linked.push((
                    m.name.clone(),
                    id,
                    m.manifest.get("gb_version").cloned().unwrap_or_default(),
                    m.manifest.get("gb_updated").cloned().unwrap_or_default(),
                    m.manifest.get("gb_file_id").cloned().unwrap_or_default(),
                )),
                None => unnamed.push(m.name.clone()),
            }
        }
        // stay polite to the site even with a huge library
        if linked.len() > 25 {
            linked.truncate(25);
        }
        if linked.len() + unnamed.len() > 25 {
            unnamed.clear();
        }
        if linked.is_empty() && unnamed.is_empty() {
            return;
        }
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            if !unnamed.is_empty() {
                // exact-name match against the community list (up to 5 pages)
                let mut by_name: BTreeMap<String, u64> = BTreeMap::new();
                let mut dup: HashSet<String> = HashSet::new();
                for page in 1..=5u32 {
                    match gamebanana::list(page) {
                        Ok(p) => {
                            for r in &p.mods {
                                let k = r.name.to_lowercase();
                                if by_name.insert(k.clone(), r.id).is_some() {
                                    dup.insert(k);
                                }
                            }
                            if (p.page as u64) * gamebanana::PER_PAGE as u64 >= p.total {
                                break;
                            }
                        }
                        Err(_) => break,
                    }
                }
                for n in unnamed {
                    let k = n.to_lowercase();
                    if dup.contains(&k) {
                        continue; // ambiguous — never guess
                    }
                    if let Some(id) = by_name.get(&k) {
                        let _ = tx.send(JobMsg::GbLink(n.clone(), *id));
                        // check the freshly linked page right away; without
                        // stored file metadata this flags the newest file so
                        // one click brings the copy up to date
                        if let Ok(d) = gamebanana::detail(*id) {
                            if gamebanana::detail_has_update("", "", "", &d) {
                                let label = if d.base.version.is_empty() {
                                    d.base.updated_date.clone()
                                } else {
                                    format!("v{}", d.base.version)
                                };
                                let _ = tx.send(JobMsg::GbUpdate(n.clone(), label));
                            }
                        }
                        http::pause(std::time::Duration::from_millis(150));
                    }
                }
            }
            for (name, id, ver, upd, fid) in linked {
                if let Ok(d) = gamebanana::detail(id) {
                    if gamebanana::detail_has_update(&ver, &upd, &fid, &d) {
                        let label = if d.base.version.is_empty() {
                            d.base.updated_date.clone()
                        } else {
                            format!("v{}", d.base.version)
                        };
                        let _ = tx.send(JobMsg::GbUpdate(name, label));
                    }
                }
                http::pause(std::time::Duration::from_millis(150));
            }
        });
    }
}

fn run_job(job: Job, tx: &Sender<JobMsg>) -> Result<(), String> {
    match job {
        Job::Load(dir) => {
            let _ = tx.send(JobMsg::Progress(5, "loading loader state…".into()));
            let mut st = State {
                game_dir: dir.clone(),
                vanilla_size: crate::cpk::VANILLA_DATA42_SIZE,
                backed_up: false,
                encrypt_content: false,
                ..Default::default()
            };
            let sp = st.state_path();
            if sp.exists() {
                if let Ok(loaded) = mods::load_state(&sp) {
                    st = loaded;
                    st.game_dir = dir.clone();
                }
            }
            let _ = tx.send(JobMsg::State(Box::new(st.clone())));
            let _ = tx.send(JobMsg::Progress(10, "loading data42.cpk…".into()));
            let data42 = st.data42();
            if !data42.exists() {
                return Err(format!(
                    "data42.cpk not found at {} — pick the folder that contains cpk\\data42.cpk",
                    data42.display()
                ));
            }
            let c = Cpk::load(&data42)?;
            for w in &c.warnings {
                let _ = tx.send(JobMsg::Log(w.clone()));
            }
            let size = std::fs::metadata(&data42).map(|m| m.len()).unwrap_or(0);
            let _ = tx.send(JobMsg::Progress(60, "resolving names…".into()));
            let res = Resolver::new();
            let infos: Vec<EntryInfo> = c
                .entries
                .iter()
                .map(|e| {
                    let raw = e.key();
                    let (shown, status) = res.resolve(&raw, e.ident);
                    EntryInfo { raw_key: raw, shown, status: status.to_string(), size: e.extract }
                })
                .collect();
            let backup = st.backup_path().exists();
            let n = infos.len();
            let _ = tx.send(JobMsg::Progress(100, "done".into()));
            let _ = tx.send(JobMsg::Loaded(infos, format!(
                "loaded data42.cpk: {n} entries, {size} bytes (backup: {})",
                if backup { "present" } else { "missing" }
            )));
            Ok(())
        }
        Job::Import(path, mut st) => {
            let _ = tx.send(JobMsg::Progress(20, "importing…".into()));
            let msg = mods::import_path(&mut st, &path)?;
            let _ = tx.send(JobMsg::State(st));
            let _ = tx.send(JobMsg::Done(msg));
            Ok(())
        }
        Job::Save(mut st) => {
            if !compat::installed(&st.game_dir) {
                return Err(
                    "compatibility files are not installed — use Apply in the compatibility banner first"
                        .into(),
                );
            }
            let _ = tx.send(JobMsg::Progress(5, "planning merge…".into()));
            let msg = merge::apply(&mut st)?;
            crate::mods::save_state(&st)?;
            let _ = tx.send(JobMsg::State(st));
            let _ = tx.send(JobMsg::Progress(100, "saved".into()));
            let _ = tx.send(JobMsg::Done(msg));
            Ok(())
        }
        Job::Extract { raw_key, out } => {
            let st = job_state();
            let c = Cpk::load(&st.data42())?;
            let e = c
                .entries
                .iter()
                .find(|e| e.key() == raw_key)
                .ok_or("entry vanished")?;
            let data = c.extract(e)?;
            std::fs::write(&out, &data).map_err(|e| e.to_string())?;
            let _ = tx.send(JobMsg::Done(format!(
                "extracted {} bytes to {}",
                data.len(),
                out.display()
            )));
            Ok(())
        }
        Job::MergeMods { name, sources, winners, disable_sources, inherit, mut st } => {
            let _ = tx.send(JobMsg::Progress(20, "merging mods…".into()));
            let msg = mods::merge_mods_into(
                &mut st,
                &name,
                &sources,
                &winners,
                disable_sources,
                inherit.as_deref(),
            )?;
            let _ = tx.send(JobMsg::State(st));
            let _ = tx.send(JobMsg::Done(msg));
            Ok(())
        }
        Job::ExportMod { name, manifest, dest, as_zip, pak } => {
            let st = job_state();
            let msg = mods::export_mod(
                &st,
                &name,
                &manifest,
                &dest,
                as_zip,
                if pak { "pak" } else { "cpk" },
            )?;
            let _ = tx.send(JobMsg::Done(msg));
            Ok(())
        }
        Job::CompatApply => {
            let st = job_state();
            let msg = compat::apply(&st.game_dir)?;
            let _ = tx.send(JobMsg::Done(msg));
            Ok(())
        }
        Job::CompatRestore => {
            let st = job_state();
            let msg = compat::restore(&st.game_dir)?;
            let _ = tx.send(JobMsg::Done(msg));
            Ok(())
        }
        Job::CheckUpdates => {
            let info = updates::latest_release()?;
            if updates::is_newer(&info.version(), updates::APP_VERSION) {
                let _ = tx.send(JobMsg::ReleaseFound(Box::new(info)));
            } else {
                let _ = tx.send(JobMsg::Done(format!(
                    "up to date — {APP_VERSION} is the latest release on GitHub"
                )));
            }
            Ok(())
        }
        Job::DownloadRelease(info) => {
            let _ = tx.send(JobMsg::Progress(10, format!("downloading {}…", info.tag)));
            let action = updates::download_and_install(&info)?;
            let name = info.name.clone();
            match action {
                InstallAction::AppLaunched => {
                    let _ = tx.send(JobMsg::InstallResult(
                        action,
                        format!("{name} downloaded — switching to the new version…"),
                    ));
                    let _ = tx.send(JobMsg::Exit(format!(
                        "{APP_NAME} {app} closed; the new version is starting",
                        app = updates::APP_VERSION
                    )));
                }
                InstallAction::InstallerStarted => {
                    let _ = tx.send(JobMsg::InstallResult(
                        action,
                        format!(
                            "{name} downloaded — the installer closes this app, installs {} and starts it",
                            info.version()
                        ),
                    ));
                    let _ = tx.send(JobMsg::Done(
                        "the installer is closing the app and installing the new version".into(),
                    ));
                }
            }
            Ok(())
        }
        Job::GbList(page) => {
            let _ = tx.send(JobMsg::Progress(20, format!("loading GameBanana page {page}…")));
            let p = gamebanana::list(page)?;
            let _ = tx.send(JobMsg::GbPage(Box::new(p)));
            Ok(())
        }
        Job::GbDetail(id) => {
            let d = gamebanana::detail(id)?;
            let _ = tx.send(JobMsg::GbDetail(Box::new(d)));
            Ok(())
        }
        Job::GbDownload { id, mut st, page } => {
            let _ = tx.send(JobMsg::Progress(10, "reading mod page…".into()));
            let detail = gamebanana::detail(id)?;
            // always fetch the LATEST file on the page (newest upload = the
            // highest version), never just the first entry
            let file = gamebanana::best_file(&detail)
                .ok_or("this mod has no downloadable file on GameBanana")?
                .clone();
            let ext = std::path::Path::new(&file.name)
                .extension()
                .map(|e| e.to_string_lossy().into_owned())
                .unwrap_or_else(|| "zip".into());
            let tmp = std::env::temp_dir().join(format!("dbtb-gb-{id}.{ext}"));
            let _ = tx.send(JobMsg::Progress(30, format!("downloading {}…", file.name)));
            let n = http::download(&file.url, &tmp, 900)?;
            let _ = tx.send(JobMsg::Progress(70, "importing…".into()));
            let msg = gamebanana::install(&mut st, &tmp, &detail)?;
            let _ = std::fs::remove_file(&tmp);
            let _ = tx.send(JobMsg::State(st));
            if let Ok(p) = gamebanana::list(page) {
                let _ = tx.send(JobMsg::GbPage(Box::new(p)));
            }
            let _ = tx.send(JobMsg::Done(format!(
                "{msg} ({n} bytes downloaded) — not applied to data42.cpk yet: press Save to apply"
            )));
            Ok(())
        }
        Job::Terminal(cmd, dir) => {
            let out = crate::terminal::run(&dir, &cmd)?;
            let _ = tx.send(JobMsg::TerminalOut(out));
            Ok(())
        }
    }
}

/// Fresh state pointing at the remembered game dir (for jobs that don't need
/// the full live state).
fn job_state() -> State {
    let mut st = State::default();
    if let Some(dir) = remembered_game_dir() {
        st.game_dir = dir;
    }
    st
}

// ------------------------------------------------- game dir persistence

fn cfg_path() -> Option<PathBuf> {
    updates::exe_dir().join("dbtb-mod-loader.cfg").into()
}

/// The settings file carried the old app name before 1.4.0 — read it as a
/// fallback so an existing install keeps its bound game folder.
fn legacy_cfg_path() -> Option<PathBuf> {
    updates::exe_dir().join("dbtb-mod-manager.cfg").into()
}

fn remembered_game_dir() -> Option<PathBuf> {
    for p in [cfg_path(), legacy_cfg_path()].into_iter().flatten() {
        if let Ok(s) = std::fs::read_to_string(&p) {
            let s = s.trim().to_string();
            if !s.is_empty() {
                return Some(PathBuf::from(s));
            }
        }
    }
    None
}

// ------------------------------------------------------------ app settings

fn settings_path() -> Option<PathBuf> {
    Some(updates::exe_dir().join("dbtb-mod-loader.settings.json"))
}

fn load_settings() -> Settings {
    let mut s = Settings::default();
    if let Some(p) = settings_path() {
        if let Ok(txt) = std::fs::read_to_string(&p) {
            if let Ok(v) = mods::jparse(&txt) {
                s.check_updates = v.get("check_updates").map(|b| b.as_bool()).unwrap_or(false);
                let n = v
                    .get("ui_scale")
                    .map(|x| x.as_num())
                    .unwrap_or(1.0) as f32;
                s.ui_scale = closest_scale(n);
                s.view = match v
                    .get("view")
                    .map(|x| x.as_str().to_lowercase())
                    .as_deref()
                {
                    Some("grid") => View::Grid,
                    _ => View::List,
                };
            }
        }
    }
    s
}

// -------------------------------------------------------- game dir binding

/// A folder is only usable as the game folder when data42.cpk is there.
fn dir_valid(dir: &Path) -> bool {
    dir.join("cpk").join("data42.cpk").is_file()
}

fn compat_line(installed: bool, present: bool) -> &'static str {
    match (installed, present) {
        (true, _) => "modded (installed)",
        (false, true) => "original (not applied)",
        (false, false) => "missing",
    }
}

// ------------------------------------------------------------- textures

fn file_sig(path: &Path) -> Option<String> {
    let md = std::fs::metadata(path).ok()?;
    let modified = md
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0);
    Some(format!("{}:{modified}", md.len()))
}

fn color_image(img: image::DynamicImage) -> egui::ColorImage {
    let rgba = img.to_rgba8();
    let (w, h) = rgba.dimensions();
    egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], rgba.into_raw().as_slice())
}

/// Decode a mod splash on a background thread and send back a ColorImage.
/// Decoding on the UI thread froze the whole window for large images —
/// exactly when clicks stopped working.
fn decode_splash_async(
    tx: &Sender<TexResult>,
    key: String,
    path: PathBuf,
    sig: String,
) {
    let tx = tx.clone();
    std::thread::spawn(move || {
        let img = std::fs::read(&path)
            .ok()
            .and_then(|b| image::load_from_memory(&b).ok())
            .map(|img| color_image(img.thumbnail(320, 180)));
        let _ = tx.send(TexResult::Splash { key, sig, img });
    });
}

/// Same as [`decode_splash_async`] for a screenshot thumbnail.
fn decode_shot_async(tx: &Sender<TexResult>, key: String, path: PathBuf, sig: String) {
    let tx = tx.clone();
    std::thread::spawn(move || {
        let img = std::fs::read(&path)
            .ok()
            .and_then(|b| image::load_from_memory(&b).ok())
            .map(|img| color_image(img.thumbnail(240, 160)));
        let _ = tx.send(TexResult::Shot { key, sig, img });
    });
}

fn texture_from_bytes(ctx: &egui::Context, key: &str, bytes: &[u8]) -> Option<egui::TextureHandle> {
    let img = image::load_from_memory(bytes).ok()?.thumbnail(256, 256);
    Some(ctx.load_texture(key, color_image(img), egui::TextureOptions::default()))
}

fn load_icon() -> Option<egui::IconData> {
    let bytes = include_bytes!("../assets/icon.png");
    let img = image::load_from_memory(bytes).ok()?;
    let rgba = img.to_rgba8();
    let (w, h) = rgba.dimensions();
    Some(egui::IconData { width: w, height: h, rgba: rgba.into_raw() })
}

// ------------------------------------------------------------------ eframe

pub fn run_gui(game_dir_arg: Option<PathBuf>) -> Result<(), String> {
    // remove leftovers of finished updates (staged exe copies, extracted
    // release folders) — only the release zips stay in the releases folder
    updates::cleanup_stale_update_files();
    let mut viewport = egui::ViewportBuilder::default()
        .with_title(APP_NAME)
        .with_inner_size([1200.0, 780.0])
        .with_min_inner_size([860.0, 560.0]);
    if let Some(icon) = load_icon() {
        viewport = viewport.with_icon(Arc::new(icon));
    }
    let options = eframe::NativeOptions { viewport, ..Default::default() };
    let remembered = game_dir_arg.or_else(remembered_game_dir);
    let bound = remembered.as_ref().map(|d| dir_valid(d)).unwrap_or(false);
    let initial_dir = remembered.unwrap_or_else(|| PathBuf::from("."));
    eframe::run_native(
        APP_NAME,
        options,
        Box::new(move |cc| {
            let (tx, rx) = mpsc::channel();
            let (img_tx, img_rx) = mpsc::channel();
            let (tex_tx, tex_rx) = mpsc::channel();
            let settings = load_settings();
            let mut app = App {
                g: GuiState {
                    st: State {
                        game_dir: initial_dir.clone(),
                        vanilla_size: crate::cpk::VANILLA_DATA42_SIZE,
                        backed_up: false,
                        encrypt_content: false,
                        ..Default::default()
                    },
                    page: Page::Mods,
                    game_dir: initial_dir.to_string_lossy().into_owned(),
                    search: String::new(),
                    entries: None,
                    log: Vec::new(),
                    busy: false,
                    status: String::new(),
                    confirm_save: false,
                    confirm_restore: false,
                    selected: None,
                    loaded_backup: false,
                    sel_mod: None,
                    synced_mod: None,
                    ed_name: String::new(),
                    ed_version: String::new(),
                    ed_author: String::new(),
                    ed_credits: String::new(),
                    ed_desc: String::new(),
                    exp_zip: true,
                    exp_pak: false,
                    view: settings.view,
                    sort: Sort::Name,
                    mod_search: String::new(),
                    merge_open: false,
                    merge_name: String::new(),
                    merge_picked: Vec::new(),
                    merge_disable: true,
                    merge_winners: BTreeMap::new(),
                    merge_inherit: None,
                    merge_snap: None,
                    textures: BTreeMap::new(),
                    shot_textures: BTreeMap::new(),
                    settings,
                    update_prompt: None,
                    releases: Vec::new(),
                    release_sel: None,
                    confirm_switch: None,
                    compat: compat::status(&initial_dir),
                    confirm_compat_apply: false,
                    confirm_compat_restore: false,
                    gb: GbState::default(),
                    terminal_input: String::new(),
                    terminal_history: Vec::new(),
                    terminal_hist_idx: None,
                    pending_reload: false,
                    bound,
                    setup_pick: initial_dir.to_string_lossy().into_owned(),
                    confirm_remove: None,
                },
                rx,
                tx,
                img_tx,
                img_rx,
                tex_tx,
                tex_rx,
                splash_pending: HashSet::new(),
                shot_pending: HashSet::new(),
                tex_failed: HashSet::new(),
                base_ppp: None,
            };
            let _ = cc.egui_ctx;
            app.log(format!(
                "game dir: {} ({})",
                initial_dir.display(),
                if bound {
                    "bound"
                } else {
                    "not bound — pick the game folder first"
                }
            ));
            if bound {
                app.start_job(Job::Load(initial_dir));
            }
            if app.g.settings.check_updates {
                let tx = app.tx.clone();
                std::thread::spawn(move || match updates::latest_release() {
                    Ok(info) if updates::is_newer(&info.version(), updates::APP_VERSION) => {
                        let _ = tx.send(JobMsg::ReleaseFound(Box::new(info)));
                    }
                    Ok(_) => {}
                    Err(e) => {
                        let _ = tx.send(JobMsg::Log(format!("update check: {e}")));
                    }
                });
            }
            Box::new(app)
        }),
    )
    .map_err(|e| e.to_string())
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.apply_ui_scale(ctx);
        // drain job messages
        while let Ok(msg) = self.rx.try_recv() {
            self.handle_msg(ctx, msg);
        }
        // drain background image fetches
        while let Ok((url, bytes)) = self.img_rx.try_recv() {
            self.g.gb.pending.remove(&url);
            if let Some(b) = bytes {
                if let Some(tex) = texture_from_bytes(ctx, &url, &b) {
                    self.g.gb.images.insert(url, tex);
                }
            }
        }
        // drain background splash/screenshot decodes
        let mut decoded = false;
        while let Ok(res) = self.tex_rx.try_recv() {
            decoded = true;
            match res {
                TexResult::Splash { key, sig, img } => {
                    self.splash_pending.remove(&key);
                    match img {
                        Some(img) => {
                            let tex = ctx.load_texture(
                                format!("splash_{key}"),
                                img,
                                egui::TextureOptions::default(),
                            );
                            self.g.textures.insert(key, (sig, tex));
                        }
                        None => {
                            // remember the failure so it is not retried every frame
                            self.tex_failed.insert(format!("{key}:{sig}"));
                        }
                    }
                }
                TexResult::Shot { key, sig, img } => {
                    self.shot_pending.remove(&key);
                    match img {
                        Some(img) => {
                            let tex = ctx.load_texture(
                                format!("shot_{key}"),
                                img,
                                egui::TextureOptions::default(),
                            );
                            self.g.shot_textures.insert(key, (sig, tex));
                        }
                        None => {
                            self.tex_failed.insert(format!("{key}:{sig}"));
                        }
                    }
                }
            }
        }
        self.ensure_textures(ctx);
        if decoded || !self.splash_pending.is_empty() || !self.shot_pending.is_empty() {
            ctx.request_repaint();
        }
        if self.g.busy {
            ctx.request_repaint_after(std::time::Duration::from_millis(120));
        }

        // The game folder must be bound first — every other page, including
        // the compatibility files, stays out of reach until then.
        if !self.g.bound {
            self.bottom_bar(ctx);
            self.setup_page(ctx);
            self.modals(ctx);
            return;
        }
        self.top_bar(ctx);
        self.bottom_bar(ctx);
        match self.g.page {
            Page::Mods => self.mods_page(ctx),
            Page::Browse => self.browse_page(ctx),
            Page::Gamebanana => self.gamebanana_page(ctx),
            Page::Updates => self.updates_page(ctx),
            Page::Terminal => self.terminal_page(ctx),
            Page::Setup => self.setup_page(ctx),
        }
        self.modals(ctx);
    }
}

impl App {
    fn handle_msg(&mut self, _ctx: &egui::Context, msg: JobMsg) {
        match msg {
            JobMsg::Log(s) => self.log(s),
            JobMsg::Progress(_p, s) => {
                self.g.status = s.clone();
                self.log(s);
            }
            JobMsg::State(st) => {
                // drop update badges whose version now matches the freshly
                // stored state (an update brought the mod to that version)
                let mut stale: Vec<String> = Vec::new();
                for (name, label) in &self.g.gb.updates {
                    if let Some(m) = st.mods.iter().find(|m| &m.name == name) {
                        let lv = label.trim_start_matches('v').trim();
                        let gv = m.manifest.get("gb_version").map(|s| s.trim()).unwrap_or("");
                        let gu = m.manifest.get("gb_updated").map(|s| s.trim()).unwrap_or("");
                        if (!gv.is_empty() && lv == gv) || (!gu.is_empty() && lv == gu) {
                            stale.push(name.clone());
                        }
                    }
                }
                for s in stale {
                    self.g.gb.updates.remove(&s);
                }
                if let Some(i) = self.g.sel_mod.clone() {
                    if !st.mods.iter().any(|m| m.name == i) {
                        self.g.sel_mod = None;
                    }
                }
                self.g.st = *st;
                self.g.synced_mod = None;
                self.refresh_compat();
            }
            JobMsg::Loaded(entries, s) => {
                self.g.entries = Some(Arc::new(entries));
                self.g.busy = false;
                self.g.status = "ready".into();
                self.log(s);
                self.refresh_compat();
                // community update check for installed GameBanana mods
                if self.g.st.mods.iter().any(|m| m.manifest.contains_key("gb_id")) {
                    if self.g.gb.list.is_empty() {
                        self.start_job(Job::GbList(1));
                    }
                    // per-mod background check against each mod's own page —
                    // works even for mods that are not on page 1
                    self.spawn_gb_update_checks();
                }
            }
            JobMsg::Done(s) => {
                self.g.busy = false;
                self.g.status = "done".into();
                self.log(s);
                if self.g.pending_reload {
                    self.g.pending_reload = false;
                    self.g.page = Page::Browse;
                    let dir = self.g.st.game_dir.clone();
                    self.start_job(Job::Load(dir));
                }
            }
            JobMsg::Failed(e) => {
                self.g.busy = false;
                self.g.status = "error".into();
                self.g.pending_reload = false;
                self.log(format!("ERROR: {e}"));
            }
            JobMsg::ReleaseFound(info) => {
                self.g.busy = false;
                self.log(format!(
                    "update available: {} (installed {})",
                    info.tag,
                    updates::APP_VERSION
                ));
                self.g.update_prompt = Some(*info);
            }
            JobMsg::GbPage(p) => {
                self.g.busy = false;
                self.g.status = "ready".into();
                self.g.gb.total = p.total;
                self.g.gb.page = p.page;
                self.g.gb.list = p.mods;
                if self.g.gb.selected.map(|i| i >= self.g.gb.list.len()).unwrap_or(false) {
                    self.g.gb.selected = None;
                    self.g.gb.detail = None;
                }
                // installed mods with a newer GameBanana version — MERGED
                // into the existing map so results of the per-mod background
                // check (which may cover mods far beyond this page) survive
                // a list refresh
                for r in &self.g.gb.list {
                    let id = r.id.to_string();
                    if let Some(installed) = self
                        .g
                        .st
                        .mods
                        .iter()
                        .find(|m| m.manifest.get("gb_id").map(|s| s == &id).unwrap_or(false))
                    {
                        let iv = installed.manifest.get("gb_version").cloned().unwrap_or_default();
                        let iu = installed.manifest.get("gb_updated").cloned().unwrap_or_default();
                        if gamebanana::has_update(&iv, &iu, r) {
                            self.g.gb.updates.insert(installed.name.clone(), r.version.clone());
                        }
                    }
                }
                if !self.g.gb.updates.is_empty() {
                    let names: Vec<String> = self.g.gb.updates.keys().cloned().collect();
                    self.log(format!("GameBanana updates available: {}", names.join(", ")));
                }
                let urls: Vec<Option<String>> =
                    self.g.gb.list.iter().map(|m| m.image.clone()).collect();
                for u in urls {
                    self.ensure_gb_image(&u);
                }
                if self.g.gb.list.is_empty() {
                    self.g.gb.message = format!(
                        "No community mods on GameBanana for this game yet — {}",
                        gamebanana::GAME_URL
                    );
                } else {
                    self.g.gb.message.clear();
                }
            }
            JobMsg::GbDetail(d) => {
                self.g.busy = false;
                let id = d.base.id;
                let action = self.g.gb.action == Some(id);
                let image = d.base.image.clone();
                if action {
                    self.g.gb.action = None;
                    self.g.gb.confirm = Some(*d);
                } else {
                    self.g.gb.detail = Some(*d);
                }
                self.ensure_gb_image(&image);
            }
            JobMsg::InstallResult(action, s) => {
                self.g.busy = false;
                self.log(s);
                if action == InstallAction::AppLaunched {
                    self.log("launching the new version — this window will close");
                }
            }
            JobMsg::TerminalOut(out) => {
                self.g.busy = false;
                self.g.status = "ready".into();
                for l in out.lines() {
                    self.log(l.to_string());
                }
            }
            JobMsg::GbUpdate(name, label) => {
                // from the free-running per-mod check thread — the busy flag
                // is not touched so the user can keep working
                self.g.gb.updates.insert(name.clone(), label);
                self.log(format!("GameBanana update available: {name}"));
            }
            JobMsg::GbLink(name, id) => {
                if let Some(m) = self.g.st.mods.iter_mut().find(|m| m.name == name) {
                    if !m.manifest.contains_key("gb_id") {
                        m.manifest.insert("gb_id".into(), id.to_string());
                        self.sync_state();
                        self.log(format!(
                            "linked '{name}' to its GameBanana page — updates are detected automatically from now on"
                        ));
                    }
                }
            }
            JobMsg::Exit(s) => {
                self.log(s);
                std::process::exit(0);
            }
        }
    }

    /// Apply the saved UI scale on top of the OS pixels-per-point. The OS
    /// factor is captured on the first frame, before any zoom is applied, so
    /// 100% always means "what the system uses".
    fn apply_ui_scale(&mut self, ctx: &egui::Context) {
        let base = *self.base_ppp.get_or_insert(ctx.pixels_per_point());
        let want = base * self.g.settings.ui_scale.max(0.5);
        if (ctx.pixels_per_point() - want).abs() > 0.001 {
            ctx.set_pixels_per_point(want);
        }
    }

    /// Bottom bar: the UI scale dropdown lives on its left edge.
    fn bottom_bar(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::bottom("bottom_bar").show(ctx, |ui| {
            ui.horizontal(|ui| {
                let cur = self.g.settings.ui_scale;
                egui::ComboBox::from_id_source("ui_scale")
                    .selected_text(format!("UI scale: {}%", (cur * 100.0) as u32))
                    .width(130.0)
                    .show_ui(ui, |ui| {
                        for s in UI_SCALES {
                            ui.selectable_value(
                                &mut self.g.settings.ui_scale,
                                s,
                                format!("{}%", (s * 100.0) as u32),
                            );
                        }
                    })
                    .response
                    .on_hover_text("Scale every element and all text in the app (saved automatically)");
                if self.g.settings.ui_scale != cur {
                    self.save_settings();
                }
            });
        });
    }

    fn ensure_textures(&mut self, _ctx: &egui::Context) {
        let mods = self.g.st.mods.clone();
        for m in &mods {
            let path = self.g.st.mod_dir(&m.name).join("splash.png");
            match file_sig(&path) {
                Some(sig) => {
                    let stale = self
                        .g
                        .textures
                        .get(&m.name)
                        .map(|(s, _)| s != &sig)
                        .unwrap_or(true);
                    let failed = self.tex_failed.contains(&format!("{}:{sig}", m.name));
                    if stale && !failed && !self.splash_pending.contains(&m.name) {
                        self.splash_pending.insert(m.name.clone());
                        decode_splash_async(&self.tex_tx, m.name.clone(), path.clone(), sig);
                    }
                }
                None => {
                    self.g.textures.remove(&m.name);
                    self.splash_pending.remove(&m.name);
                }
            }
        }
        let names: HashSet<String> = mods.iter().map(|m| m.name.clone()).collect();
        self.g.textures.retain(|k, _| names.contains(k));
        self.splash_pending.retain(|k| names.contains(k));
        // screenshot textures for the mod open in the details pane
        if let Some(sel) = self.g.sel_mod.clone() {
            let dir = self.g.st.mod_dir(&sel).join("screenshots");
            let mut paths: Vec<PathBuf> = std::fs::read_dir(&dir)
                .map(|rd| {
                    rd.flatten()
                        .map(|f| f.path())
                        .filter(|p| {
                            p.extension()
                                .map(|e| {
                                    let e = e.to_string_lossy().to_lowercase();
                                    e == "png" || e == "jpg" || e == "jpeg"
                                })
                                .unwrap_or(false)
                        })
                        .collect()
                })
                .unwrap_or_default();
            paths.sort();
            let keys: HashSet<String> = paths.iter().map(|p| p.display().to_string()).collect();
            self.g.shot_textures.retain(|k, _| keys.contains(k));
            self.shot_pending.retain(|k| keys.contains(k));
            for p in paths {
                let key = p.display().to_string();
                match file_sig(&p) {
                    Some(sig) => {
                        let stale = self
                            .g
                            .shot_textures
                            .get(&key)
                            .map(|(s, _)| s != &sig)
                            .unwrap_or(true);
                        let failed = self.tex_failed.contains(&format!("{key}:{sig}"));
                        if stale && !failed && !self.shot_pending.contains(&key) {
                            self.shot_pending.insert(key.clone());
                            decode_shot_async(&self.tex_tx, key, p.clone(), sig);
                        }
                    }
                    None => {
                        self.g.shot_textures.remove(&key);
                        self.shot_pending.remove(&key);
                    }
                }
            }
        } else {
            self.g.shot_textures.clear();
            self.shot_pending.clear();
        }
    }

    // ------------------------------------------------------------ top bar

    fn top_bar(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::top("top").show(ctx, |ui| {
            // wrapped so every tab stays reachable at any window size / UI scale
            ui.horizontal_wrapped(|ui| {
                ui.selectable_value(&mut self.g.page, Page::Mods, "Mods")
                    .on_hover_text("Installed mods, merge, conflicts");
                ui.selectable_value(&mut self.g.page, Page::Browse, "Browse")
                    .on_hover_text("Browse and extract files inside data42.cpk");
                ui.selectable_value(&mut self.g.page, Page::Gamebanana, "Browse Community Mods")
                    .on_hover_text("Download community mods from GameBanana (game 26842)");
                ui.selectable_value(&mut self.g.page, Page::Updates, "Updates")
                    .on_hover_text("App updates, version rollback, desktop shortcut");
                ui.selectable_value(&mut self.g.page, Page::Terminal, "Terminal")
                    .on_hover_text("Run CLI commands and see the log");
                ui.selectable_value(&mut self.g.page, Page::Setup, "Setup")
                    .on_hover_text("Game folder, compatibility files, data42 backup");
                ui.separator();
                let compat_ok = self.g.compat.installed();
                ui.label(egui::RichText::new(if compat_ok { "compat ✓" } else { "compat ✗" }).weak())
                    .on_hover_text(if compat_ok {
                        "start_game.exe and the EOS stub match the modding versions"
                    } else {
                        "Install the compatibility files (Setup tab) before saving into data42.cpk"
                    });
                ui.label(
                    egui::RichText::new(if self.g.busy {
                        self.g.status.clone()
                    } else {
                        "idle".to_string()
                    })
                    .weak(),
                );
                ui.label(
                    egui::RichText::new(format!(
                        "v{APP_VERSION} · backup: {}",
                        if self.g.st.backed_up || self.g.loaded_backup {
                            "yes"
                        } else {
                            "no"
                        }
                    ))
                    .weak(),
                );
            });
            ui.add_space(2.0);
        });
    }

    // ------------------------------------------------------------- setup

    /// First-run screen (nothing else is reachable until a game folder is
    /// bound) and the Setup tab afterwards.
    fn setup_page(&mut self, ctx: &egui::Context) {
        egui::CentralPanel::default().show(ctx, |ui| {
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    if !self.g.bound {
                        ui.add_space(48.0);
                        ui.vertical_centered(|ui| {
                            ui.set_max_width(560.0);
                            ui.heading(APP_NAME);
                            ui.label(egui::RichText::new(format!("v{APP_VERSION}")).weak());
                            ui.add_space(10.0);
                            ui.label("Bind your DRAGON BALL THE BREAKERS install folder to start.");
                            ui.weak("Compatibility files, mods and data42.cpk all live inside it.");
                        });
                        ui.add_space(14.0);
                    } else {
                        ui.heading("Setup");
                        ui.add_space(6.0);
                    }
                    self.setup_folder_box(ui);
                    if self.g.bound {
                        ui.add_space(10.0);
                        self.setup_compat_box(ui);
                        ui.add_space(10.0);
                        self.setup_data42_box(ui);
                    }
                });
        });
    }

    fn setup_folder_box(&mut self, ui: &mut egui::Ui) {
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.set_max_width(560.0);
            ui.label(egui::RichText::new("Game folder").strong())
                .on_hover_text("The DRAGON BALL THE BREAKERS install folder (contains cpk\\data42.cpk)");
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.g.setup_pick)
                        .desired_width(400.0)
                        .hint_text("…\\Steam\\steamapps\\common\\DRAGON BALL THE BREAKERS"),
                );
                if ui.button("Browse…").clicked() {
                    if let Some(dir) = rfd::FileDialog::new()
                        .set_title("Pick the DRAGON BALL THE BREAKERS folder")
                        .pick_folder()
                    {
                        self.g.setup_pick = dir.to_string_lossy().into_owned();
                    }
                }
            });
            let dir = PathBuf::from(
                self.g.setup_pick.trim().trim_matches('"').trim_matches('\''),
            );
            let ok = dir_valid(&dir);
            if ok {
                ui.label(
                    egui::RichText::new("cpk\\data42.cpk found — this folder can be bound.")
                        .color(egui::Color32::from_rgb(120, 220, 140)),
                );
            } else {
                ui.label(
                    egui::RichText::new(
                        "No cpk\\data42.cpk here. Pick the game install folder — usually\n\
                         C:\\Program Files (x86)\\Steam\\steamapps\\common\\DRAGON BALL THE BREAKERS",
                    )
                    .color(egui::Color32::from_rgb(235, 130, 120)),
                );
            }
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                if self.g.bound {
                    let same = self.g.st.game_dir == dir;
                    if ui
                        .add_enabled(ok && !same && !self.g.busy, egui::Button::new("Bind this folder"))
                        .on_hover_text("Use this folder and reload the mod list")
                        .clicked()
                    {
                        self.bind_folder(&dir);
                    }
                    if ui
                        .add_enabled(
                            !self.g.busy && dir_valid(&self.g.st.game_dir),
                            egui::Button::new("Reload data42"),
                        )
                        .on_hover_text("Re-read state.json and data42.cpk from the bound folder")
                        .clicked()
                    {
                        let d = self.g.st.game_dir.clone();
                        self.g.entries = None;
                        self.start_job(Job::Load(d));
                    }
                    if same {
                        ui.label(egui::RichText::new("current folder").weak());
                    }
                } else if ui
                    .add_enabled(
                        ok && !self.g.busy,
                        egui::Button::new(egui::RichText::new("Bind this folder").strong()),
                    )
                    .on_hover_text("Remember this folder and open the mod loader")
                    .clicked()
                {
                    self.bind_folder(&dir);
                }
            });
        });
    }

    fn bind_folder(&mut self, dir: &Path) {
        let text = dir.to_string_lossy().into_owned();
        self.g.setup_pick = text.clone();
        self.g.game_dir = text.clone();
        self.g.st.game_dir = dir.to_path_buf();
        if let Some(cfg) = cfg_path() {
            let _ = std::fs::write(cfg, text.trim());
        }
        self.g.bound = true;
        self.g.entries = None;
        self.g.sel_mod = None;
        self.g.synced_mod = None;
        self.g.page = Page::Mods;
        self.refresh_compat();
        self.start_job(Job::Load(dir.to_path_buf()));
    }

    fn setup_compat_box(&mut self, ui: &mut egui::Ui) {
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.set_max_width(560.0);
            ui.label(egui::RichText::new("Compatibility files").strong())
                .on_hover_text(
                    "The modding start_game.exe and the EOS stub let the game load mods. \
                     Originals are backed up next to them as <file>.bak.",
                );
            let c = self.g.compat.clone();
            let running = merge::game_locked(&self.g.st.data42());
            ui.monospace(format!(
                "start_game.exe              {}",
                compat_line(c.start_installed, c.start_present)
            ));
            ui.monospace(format!(
                "EOSSDK-Win64-Shipping.dll   {}",
                compat_line(c.eos_installed, c.eos_present)
            ));
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let can = !self.g.busy && !running;
                if ui
                    .add_enabled(can && !c.installed(), egui::Button::new("Apply"))
                    .on_hover_text(if running {
                        "The game is running — close it first"
                    } else {
                        "Install the modding start_game.exe (game root) and EOSSDK-Win64-Shipping.dll (bin)"
                    })
                    .clicked()
                {
                    self.g.confirm_compat_apply = true;
                }
                if ui
                    .add_enabled(can && c.can_restore(), egui::Button::new("Restore originals"))
                    .on_hover_text("Put the original files back from the .bak copies")
                    .clicked()
                {
                    self.g.confirm_compat_restore = true;
                }
                if running {
                    ui.label(egui::RichText::new("game running — close it to modify files").weak());
                }
            });
            if !c.installed() {
                ui.weak("Required before saving into data42.cpk.");
            }
        });
    }

    fn setup_data42_box(&mut self, ui: &mut egui::Ui) {
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.set_max_width(560.0);
            ui.label(egui::RichText::new("data42.cpk").strong())
                .on_hover_text("The archive the enabled mods are merged into on Save");
            let running = merge::game_locked(&self.g.st.data42());
            let backed_up = self.g.st.backed_up || self.g.loaded_backup || self.g.st.backup_path().exists();
            ui.label(egui::RichText::new(format!(
                "vanilla backup: {}",
                if backed_up { "present" } else { "not made yet (Save makes one automatically)" }
            )).weak());
            ui.weak("The backup is verified to contain the credits file the vanilla data42 always carries.");
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let can = !self.g.busy && !running && self.g.compat.installed();
                let has_mods = !self.g.st.mods.is_empty();
                if ui
                    .add_enabled(can && !has_mods, egui::Button::new("Backup"))
                    .on_hover_text(if has_mods {
                        "Mods are installed — the vanilla backup can only be made before any mod \
                         is saved into data42.cpk. Remove all mods first, or press Save: the first \
                         Save makes the vanilla backup automatically from the untouched data42.cpk."
                    } else {
                        "Back up the pristine vanilla data42.cpk once (verified to contain the credits file)"
                    })
                    .clicked()
                {
                    let st = self.g.st.clone();
                    match merge::backup(&st) {
                        Ok(m) => {
                            self.g.st.backed_up = true;
                            self.log(m);
                        }
                        Err(e) => self.log(format!("ERROR: {e}")),
                    }
                }
                if has_mods {
                    ui.label(egui::RichText::new("remove all mods for a manual backup").weak());
                }
                if ui
                    .add_enabled(can, egui::Button::new("Restore vanilla"))
                    .on_hover_text("Put the vanilla data42.cpk back from the backup (verified to contain the credits file)")
                    .clicked()
                {
                    self.g.confirm_restore = true;
                }
                if running {
                    ui.label(egui::RichText::new("game running — close it first").weak());
                }
            });
        });
    }

    // ---------------------------------------------------------- mods page

    fn mods_page(&mut self, ctx: &egui::Context) {
        // Fixed width so the info tab is always visible, whatever the window
        // size or UI scale. The mod list adapts to the space that is left.
        egui::SidePanel::right("editor")
            .exact_width(340.0)
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| self.editor_pane(ui, ctx));
            });

        egui::CentralPanel::default().show(ctx, |ui| {
            self.mods_toolbar(ui);
            ui.separator();
            self.compat_banner(ui);
            ui.add_space(6.0);
            self.mods_list(ui, ctx);
        });
    }

    fn compat_banner(&mut self, ui: &mut egui::Ui) {
        let c = self.g.compat.clone();
        if c.installed() {
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Compatibility: installed").weak());
                if c.can_restore() && ui.small_button("Restore originals").on_hover_text("Put the original start_game.exe and EOS stub back").clicked() {
                    self.g.confirm_compat_restore = true;
                }
            });
            return;
        }
        egui::Frame::default()
            .fill(egui::Color32::from_rgb(70, 45, 15))
            .inner_margin(6.0)
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        egui::RichText::new("Compatibility files not installed")
                            .strong(),
                    )
                    .on_hover_text(
                        "The modding start_game.exe (game root) and EOSSDK-Win64-Shipping.dll \
                         (bin) let the game load mods. Originals are backed up next to them.",
                    );
                    if ui.button("Apply").clicked() {
                        self.g.confirm_compat_apply = true;
                    }
                    if c.can_restore() && ui.button("Restore").clicked() {
                        self.g.confirm_compat_restore = true;
                    }
                    ui.label(egui::RichText::new("required before saving into data42.cpk").weak());
                });
            });
    }

    fn mods_toolbar(&mut self, ui: &mut egui::Ui) {
        // wrapped so Import/Merge/Search/Save never clip at high UI scale
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(!self.g.busy, egui::Button::new("Import"))
                .on_hover_text("Import a mod package (.zip / .cpk / .pak)")
                .clicked()
            {
                if let Some(p) = rfd::FileDialog::new()
                    .set_title("Pick a mod package")
                    .add_filter("Mod packages", &["zip", "cpk", "pak"])
                    .pick_file()
                {
                    self.start_job(Job::Import(p, Box::new(self.g.st.clone())));
                }
            }
            if ui
                .add_enabled(!self.g.busy, egui::Button::new("Folder"))
                .on_hover_text("Import a mod folder (one .cpk/.pak + optional mod.txt)")
                .clicked()
            {
                if let Some(p) = rfd::FileDialog::new()
                    .set_title("Pick a mod folder")
                    .pick_folder()
                {
                    self.start_job(Job::Import(p, Box::new(self.g.st.clone())));
                }
            }
            if ui
                .add_enabled(!self.g.busy, egui::Button::new("Merge"))
                .on_hover_text("Combine picked mods into a single new mod")
                .clicked()
            {
                self.open_merge_modal();
            }
            ui.separator();
            let view_before = self.g.view;
            ui.selectable_value(&mut self.g.view, View::List, "List")
                .on_hover_text("Compact rows (the default view)");
            ui.selectable_value(&mut self.g.view, View::Grid, "Grid")
                .on_hover_text("Compact cards with splash art");
            if self.g.view != view_before {
                self.g.settings.view = self.g.view;
                self.save_settings();
            }
            egui::ComboBox::from_id_source("sort")
                .selected_text(format!("Sort: {}", self.g.sort.label()))
                .width(120.0)
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.g.sort, Sort::Name, "Name");
                    ui.selectable_value(&mut self.g.sort, Sort::Priority, "Priority");
                    ui.selectable_value(&mut self.g.sort, Sort::Enabled, "Enabled");
                    ui.selectable_value(&mut self.g.sort, Sort::Files, "Files");
                });
            ui.add(
                egui::TextEdit::singleline(&mut self.g.mod_search)
                    .desired_width(150.0)
                    .hint_text("Search…"),
            );
            ui.separator();
            let can_save = !self.g.busy && self.g.compat.installed();
            if ui
                .add_enabled(
                    can_save,
                    egui::Button::new(egui::RichText::new("Save").strong()),
                )
                .on_hover_text(if self.g.compat.installed() {
                    "Merge enabled mods into data42.cpk (the game must be closed)"
                } else {
                    "Install the compatibility files first (Setup tab)"
                })
                .clicked()
            {
                if merge::game_locked(&self.g.st.data42()) {
                    self.log("ERROR: the game appears to be running — close it before saving");
                } else {
                    self.g.confirm_save = true;
                }
            }
        });
    }

    fn sorted_mod_indices(&self) -> Vec<usize> {
        let mut idx: Vec<usize> = (0..self.g.st.mods.len()).collect();
        let q = self.g.mod_search.to_lowercase();
        idx.retain(|i| {
            let m = &self.g.st.mods[*i];
            if q.is_empty() {
                return true;
            }
            display_name(m).to_lowercase().contains(&q)
                || m.manifest.get("description").map(|d| d.to_lowercase().contains(&q)).unwrap_or(false)
                || m.manifest.get("version").map(|v| v.to_lowercase().contains(&q)).unwrap_or(false)
                || m.manifest.get("author").map(|a| a.to_lowercase().contains(&q)).unwrap_or(false)
        });
        match self.g.sort {
            Sort::Name => idx.sort_by_key(|i| display_name(&self.g.st.mods[*i]).to_lowercase()),
            Sort::Priority => idx.sort_by_key(|i| std::cmp::Reverse(self.g.st.mods[*i].priority)),
            Sort::Enabled => idx.sort_by_key(|i| !self.g.st.mods[*i].enabled),
            Sort::Files => idx.sort_by_key(|i| std::cmp::Reverse(self.g.st.mods[*i].files.len())),
        }
        idx
    }

    fn mods_list(&mut self, ui: &mut egui::Ui, _ctx: &egui::Context) {
        let sorted = self.sorted_mod_indices();
        if self.g.st.mods.is_empty() {
            ui.vertical_centered(|ui| {
                ui.add_space(40.0);
                ui.label("No mods yet");
                ui.weak("Import a zip, cpk/pak or folder — or grab one from the Browse Community Mods tab.");
            });
            return;
        }
        let count = sorted.len();
        ui.label(
            egui::RichText::new(format!(
                "{count} mod{} ({} enabled)",
                if count == 1 { "" } else { "s" },
                self.g.st.mods.iter().filter(|m| m.enabled).count()
            ))
            .weak(),
        );
        ui.add_space(4.0);
        match self.g.view {
            View::Grid => {
                // Compact card grid: small fixed tiles, columns computed from
                // the width, laid out with egui::Grid — every mod is always
                // placed (rows never clip horizontally) and the list scrolls
                // vertically to all of them. The details pane on the right is
                // a fixed-width SidePanel, so the grid can never cover it.
                const TILE_W: f32 = 156.0;
                const GAP: f32 = 8.0;
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        let avail = ui.available_width();
                        let cols =
                            (((avail + GAP) / (TILE_W + GAP)).floor() as usize).clamp(1, 8);
                        let tile = if avail >= TILE_W {
                            TILE_W
                        } else {
                            (avail - GAP).max(110.0)
                        };
                        egui::Grid::new("mods_grid")
                            .spacing([GAP, GAP])
                            .num_columns(cols)
                            .min_col_width(tile)
                            .show(ui, |ui| {
                                let mut placed = 0usize;
                                for idx in &sorted {
                                    self.mod_card(ui, *idx, tile);
                                    placed += 1;
                                    if placed % cols == 0 {
                                        ui.end_row();
                                    }
                                }
                                if placed % cols != 0 {
                                    ui.end_row();
                                }
                            });
                    });
            }
            View::List => {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        for idx in sorted {
                            self.mod_row(ui, idx);
                            ui.add_space(4.0);
                        }
                    });
            }
        }
    }

    /// Card info shared by the grid tile and the list row.
    fn mod_card_info(st: &mods::State, idx: usize) -> (String, String, String, String, String, bool, usize, u64) {
        let m = &st.mods[idx];
        (
            m.name.clone(),
            display_name(m),
            m.manifest.get("version").cloned().unwrap_or_default(),
            m.manifest.get("author").cloned().unwrap_or_default(),
            m.manifest.get("description").cloned().unwrap_or_default(),
            m.enabled,
            m.files.len(),
            m.priority,
        )
    }

    fn mod_card(&mut self, ui: &mut egui::Ui, idx: usize, tile_w: f32) {
        let (name, title, version, author, desc, enabled, files_n, prio) =
            Self::mod_card_info(&self.g.st, idx);
        let selected = self.g.sel_mod.as_deref() == Some(name.as_str());
        let has_update = self.g.gb.updates.contains_key(&name);
        let tex = self.g.textures.get(&name).map(|(_, t)| t.clone());
        let tip = format!(
            "{title}\n{} files · priority {}\n{}",
            files_n,
            prio,
            if desc.is_empty() { "(no description)".to_string() } else { desc.clone() }
        );

        const PAD: f32 = 8.0;
        // splash art scales with the (smaller) tile: 42% of its width, clamped
        let img_h = (tile_w * 0.42).clamp(52.0, 104.0);
        let content_w = (tile_w - 2.0 * PAD).max(94.0);

        let fill = if selected {
            egui::Color32::from_rgb(30, 44, 72)
        } else {
            ui.visuals().faint_bg_color
        };
        let stroke = if selected {
            egui::Stroke::new(1.5_f32, ui.visuals().selection.stroke.color)
        } else {
            egui::Stroke::new(1.0_f32, ui.visuals().widgets.noninteractive.bg_stroke.color)
        };

        // Colors for the prominent action button: green = will enable,
        // amber = will disable.
        let (btn_label, btn_fill) = if enabled {
            ("Disable", egui::Color32::from_rgb(146, 106, 20))
        } else {
            ("Enable", egui::Color32::from_rgb(34, 120, 68))
        };

        // A unique id per card is ESSENTIAL: sibling frames otherwise share one
        // auto id, which merges every card's click background into a single
        // hit-testing widget — only the last painted card would stay clickable.
        ui.push_id(name.clone(), |ui| {
        egui::Frame::none()
            .fill(fill)
            .stroke(stroke)
            .rounding(8.0)
            .inner_margin(PAD)
            .show(ui, |ui| {
                ui.set_width(content_w);
                // splash art on top — always the same height
                match &tex {
                    Some(t) => {
                        ui.add(
                            egui::Image::from_texture(t)
                                .max_size(egui::vec2(content_w, img_h))
                                .rounding(6.0),
                        );
                    }
                    None => {
                        let (rect, _) = ui.allocate_exact_size(
                            egui::vec2(content_w, img_h),
                            egui::Sense::hover(),
                        );
                        ui.painter()
                            .rect_filled(rect, 6.0, ui.visuals().extreme_bg_color);
                        ui.painter().text(
                            rect.center(),
                            egui::Align2::CENTER_CENTER,
                            "no splash",
                            egui::TextStyle::Small.resolve(ui.style()),
                            ui.visuals().weak_text_color(),
                        );
                    }
                }
                ui.add_space(4.0);
                // clean name — one line
                ui.add_sized(
                    egui::vec2(content_w, 18.0),
                    egui::Label::new(egui::RichText::new(&title).strong())
                        .truncate(true),
                );
                // version + author — one small line
                ui.horizontal(|ui| {
                    let vtxt = if version.is_empty() {
                        "v—".to_string()
                    } else {
                        format!("v{version}")
                    };
                    ui.add_sized(
                        egui::vec2(48.0, 14.0),
                        egui::Label::new(egui::RichText::new(vtxt).weak()).truncate(true),
                    );
                    let atxt = if author.is_empty() {
                        String::new()
                    } else {
                        format!("by {author}")
                    };
                    ui.add_sized(
                        egui::vec2((content_w - 52.0).max(40.0), 14.0),
                        egui::Label::new(egui::RichText::new(atxt).weak()).truncate(true),
                    );
                });
                ui.add_space(3.0);
                // basic actions, available without opening the mod — large and
                // color-coded so they are easy to spot; they wrap instead of
                // clipping when the card gets narrow at high UI scale
                let bw = ((content_w - 6.0) / 2.0).max(62.0);
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add_sized(
                            egui::vec2(bw, 26.0),
                            egui::Button::new(
                                egui::RichText::new(btn_label)
                                    .strong()
                                    .color(egui::Color32::WHITE),
                            )
                            .fill(btn_fill),
                        )
                        .on_hover_text(if enabled {
                            "Stop merging this mod into data42.cpk"
                        } else {
                            "Merge this mod into data42.cpk on the next Save"
                        })
                        .clicked()
                    {
                        if let Some(m) = self.g.st.mods.iter_mut().find(|m| m.name == name) {
                            m.enabled = !m.enabled;
                        }
                        self.sync_state();
                    }
                    if ui
                        .add_sized(
                            egui::vec2((content_w - bw - 6.0).max(52.0), 26.0),
                            egui::Button::new("Info"),
                        )
                        .on_hover_text("View details, files and export options")
                        .clicked()
                    {
                        self.select_mod(&name);
                    }
                });
                if has_update {
                    ui.add_space(2.0);
                    if ui
                        .add_sized(
                            egui::vec2(content_w, 22.0),
                            egui::Button::new(
                                egui::RichText::new("Update mod")
                                    .color(egui::Color32::from_rgb(255, 200, 90)),
                            ),
                        )
                        .on_hover_text("A newer version is on GameBanana — review and confirm")
                        .clicked()
                    {
                        self.open_gb_update(&name);
                    }
                }
                // LAST: make the whole card clickable without stealing clicks
                // from the buttons above (this updates the Ui background
                // widget that was registered before all of them).
                let bg = ui.interact_bg(egui::Sense::click());
                if bg.clicked() {
                    self.select_mod(&name);
                }
                if bg.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                bg.on_hover_text(&tip);
            });
        });
    }

    fn mod_row(&mut self, ui: &mut egui::Ui, idx: usize) {
        let (name, title, version, author, desc, enabled, files_n, prio) =
            Self::mod_card_info(&self.g.st, idx);
        let selected = self.g.sel_mod.as_deref() == Some(name.as_str());
        let has_update = self.g.gb.updates.contains_key(&name);
        let tex = self.g.textures.get(&name).map(|(_, t)| t.clone());
        let tip = format!(
            "{title}\n{} files · priority {}\n{}",
            files_n,
            prio,
            if desc.is_empty() { "(no description)".to_string() } else { desc.clone() }
        );

        let fill = if selected {
            egui::Color32::from_rgb(30, 44, 72)
        } else {
            ui.visuals().faint_bg_color
        };
        let stroke = if selected {
            egui::Stroke::new(1.5_f32, ui.visuals().selection.stroke.color)
        } else {
            egui::Stroke::new(1.0_f32, ui.visuals().widgets.noninteractive.bg_stroke.color)
        };
        let (btn_label, btn_fill) = if enabled {
            ("Disable", egui::Color32::from_rgb(146, 106, 20))
        } else {
            ("Enable", egui::Color32::from_rgb(34, 120, 68))
        };

        // Unique id per row — without it every row's click background shares
        // one auto id and only the last painted row stays clickable.
        ui.push_id(name.clone(), |ui| {
        egui::Frame::none()
            .fill(fill)
            .stroke(stroke)
            .rounding(6.0)
            .inner_margin(6.0)
            .show(ui, |ui| {
                let row_w = ui.available_width().max(200.0);
                ui.set_min_width(row_w - 2.0);
                // wrapped so the buttons drop to their own line instead of
                // clipping when the window is small or the UI scale is high
                ui.horizontal_wrapped(|ui| {
                    match &tex {
                        Some(t) => {
                            ui.add(
                                egui::Image::from_texture(t)
                                    .max_size(egui::vec2(56.0, 56.0))
                                    .rounding(4.0),
                            );
                        }
                        None => {
                            let (rect, _) = ui.allocate_exact_size(
                                egui::vec2(56.0, 56.0),
                                egui::Sense::hover(),
                            );
                            ui.painter().rect_filled(
                                rect,
                                4.0,
                                ui.visuals().extreme_bg_color,
                            );
                            ui.painter().text(
                                rect.center(),
                                egui::Align2::CENTER_CENTER,
                                "—",
                                egui::TextStyle::Small.resolve(ui.style()),
                                ui.visuals().weak_text_color(),
                            );
                        }
                    }
                    ui.add_space(4.0);
                    ui.vertical(|ui| {
                        let w = (row_w - 330.0).max(120.0);
                        ui.set_width(w);
                        ui.add_sized(
                            egui::vec2(w, 16.0),
                            egui::Label::new(egui::RichText::new(&title).strong())
                                .truncate(true),
                        )
                        .on_hover_text(&tip);
                        ui.horizontal(|ui| {
                            let vtxt = if version.is_empty() {
                                "v—".to_string()
                            } else {
                                format!("v{version}")
                            };
                            ui.label(egui::RichText::new(vtxt).weak());
                            if !author.is_empty() {
                                ui.label(egui::RichText::new(format!("by {author}")).weak());
                            }
                            ui.label(egui::RichText::new(format!(
                                "{} files · prio {}",
                                files_n, prio
                            )).weak());
                        });
                    });
                    // actions — fixed size, they wrap instead of clipping
                    if has_update
                        && ui
                            .small_button("Update")
                            .on_hover_text("A newer version is on GameBanana")
                            .clicked()
                    {
                        self.open_gb_update(&name);
                    }
                    if ui
                        .add_sized(egui::vec2(56.0, 24.0), egui::Button::new("Info"))
                        .on_hover_text("View details, files and export options")
                        .clicked()
                    {
                        self.select_mod(&name);
                    }
                    if ui
                        .add_sized(
                            egui::vec2(92.0, 24.0),
                            egui::Button::new(
                                egui::RichText::new(btn_label)
                                    .strong()
                                    .color(egui::Color32::WHITE),
                            )
                            .fill(btn_fill),
                        )
                        .on_hover_text(if enabled {
                            "Stop merging this mod into data42.cpk"
                        } else {
                            "Merge this mod into data42.cpk on the next Save"
                        })
                        .clicked()
                    {
                        if let Some(m) = self.g.st.mods.iter_mut().find(|m| m.name == name) {
                            m.enabled = !m.enabled;
                        }
                        self.sync_state();
                    }
                });
                // whole row clickable, without stealing button clicks
                let bg = ui.interact_bg(egui::Sense::click());
                if bg.clicked() {
                    self.select_mod(&name);
                }
                if bg.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                bg.on_hover_text(&tip);
            });
        });
    }

    // ------------------------------------------------------- editor pane

    fn editor_pane(&mut self, ui: &mut egui::Ui, _ctx: &egui::Context) {
        ui.heading("Mod details");
        ui.add_space(4.0);
        let sel = self.g.sel_mod.clone();
        let Some(name) = sel else {
            ui.weak("Select a mod — the card's Info button opens it here.");
            ui.add_space(8.0);
            self.conflicts_section(ui);
            return;
        };
        let Some(idx) = self.g.st.mods.iter().position(|m| m.name == name) else {
            self.g.sel_mod = None;
            return;
        };
        if self.g.synced_mod.as_deref() != Some(name.as_str()) {
            let m = &self.g.st.mods[idx];
            self.g.ed_name = m
                .manifest
                .get("name")
                .cloned()
                .filter(|n| !n.trim().is_empty())
                .unwrap_or_else(|| m.name.clone());
            self.g.ed_version = m.manifest.get("version").cloned().unwrap_or_default();
            self.g.ed_author = m.manifest.get("author").cloned().unwrap_or_default();
            self.g.ed_credits = m.manifest.get("credits").cloned().unwrap_or_default();
            self.g.ed_desc = m.manifest.get("description").cloned().unwrap_or_default();
            self.g.synced_mod = Some(name.clone());
        }

        // splash art on top
        let texture = self.g.textures.get(&name).map(|(_, t)| t.clone());
        match texture {
            Some(tex) => {
                let sw = (ui.available_width() - 8.0).max(120.0);
                ui.add(
                    egui::Image::from_texture(&tex)
                        .max_size(egui::vec2(sw, 180.0))
                        .maintain_aspect_ratio(true)
                        .rounding(6.0),
                );
            }
            None => {
                ui.weak("(no splash image)");
            }
        }
        let mod_dir = self.g.st.mod_dir(&name);
        let splash_path = mod_dir.join("splash.png");

        // screenshots the mod carries (imported from a package or pulled in
        // from GameBanana) — shown small, with a picker to add more
        let shot_dir = mod_dir.join("screenshots");
        let shot_paths: Vec<PathBuf> = std::fs::read_dir(&shot_dir)
            .map(|rd| {
                let mut v: Vec<PathBuf> = rd
                    .flatten()
                    .map(|f| f.path())
                    .filter(|p| {
                        p.extension()
                            .map(|e| {
                                let e = e.to_string_lossy().to_lowercase();
                                e == "png" || e == "jpg" || e == "jpeg"
                            })
                            .unwrap_or(false)
                    })
                    .collect();
                v.sort();
                v
            })
            .unwrap_or_default();
        if !shot_paths.is_empty() {
            ui.add_space(4.0);
            ui.label(
                egui::RichText::new(format!("Screenshots ({})", shot_paths.len())).weak(),
            );
            egui::ScrollArea::horizontal()
                .id_source("mod_shots")
                .auto_shrink([false, true])
                .max_height(86.0)
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        for p in &shot_paths {
                            let key = p.display().to_string();
                            if let Some((_, tex)) = self.g.shot_textures.get(&key) {
                                ui.add(
                                    egui::Image::from_texture(tex)
                                        .max_size(egui::vec2(110.0, 78.0))
                                        .rounding(4.0),
                                )
                                .on_hover_text(
                                    p.file_name().unwrap_or_default().to_string_lossy(),
                                );
                            }
                        }
                    });
                });
        }
        ui.add_space(2.0);
        ui.horizontal(|ui| {
            if ui
                .button("Choose splash…")
                .on_hover_text("Pick a png/jpg shown on the mod card")
                .clicked()
            {
                if let Some(p) = rfd::FileDialog::new()
                    .set_title("Pick a splash image (png / jpg)")
                    .add_filter("Images", &["png", "jpg", "jpeg"])
                    .pick_file()
                {
                    match std::fs::read(&p)
                        .map_err(|e| e.to_string())
                        .and_then(|b| image::load_from_memory(&b).map_err(|e| e.to_string()))
                    {
                        Ok(img) => {
                            let (w, h) = (img.width(), img.height());
                            let png_bytes = {
                                let mut out = std::io::Cursor::new(Vec::new());
                                match img.write_to(&mut out, image::ImageFormat::Png) {
                                    Ok(()) => out.into_inner(),
                                    Err(e) => {
                                        self.log(format!("ERROR: cannot encode splash: {e}"));
                                        return;
                                    }
                                }
                            };
                            std::fs::create_dir_all(&mod_dir).ok();
                            match std::fs::write(&splash_path, &png_bytes) {
                                Err(e) => self.log(format!("ERROR: cannot save splash: {e}")),
                                Ok(()) => {
                                    self.g.st.mods[idx]
                                        .manifest
                                        .insert("splash".into(), "splash.png".into());
                                    self.g.textures.remove(&name);
                                    self.sync_state();
                                    self.log(format!("splash image set ({w}×{h})"));
                                }
                            }
                        }
                        Err(e) => self.log(format!("ERROR: not a readable image: {e}")),
                    }
                }
            }
            if ui
                .button("Add screenshot…")
                .on_hover_text("Attach a screenshot to the mod — it is stored with the mod, exported with it and survives re-importing (GameBanana compatible)")
                .clicked()
            {
                if let Some(p) = rfd::FileDialog::new()
                    .set_title("Pick a screenshot (png / jpg)")
                    .add_filter("Images", &["png", "jpg", "jpeg"])
                    .pick_file()
                {
                    match std::fs::read(&p).map_err(|e| e.to_string()) {
                        Ok(bytes) => {
                            let n = shot_paths.len();
                            let fname = format!("shot_{}.png", n + 1);
                            let _ = std::fs::create_dir_all(&shot_dir);
                            let mut manifest = self.g.st.mods[idx].manifest.clone();
                            let stored = mods::store_images_into(
                                &mod_dir,
                                vec![(fname, bytes)],
                                &mut manifest,
                            );
                            if stored > 0 {
                                self.g.st.mods[idx].manifest = manifest;
                                self.sync_state();
                                self.log("screenshot added".to_string());
                            } else {
                                self.log("ERROR: could not store the screenshot".to_string());
                            }
                        }
                        Err(e) => self.log(format!("ERROR: cannot read the image: {e}")),
                    }
                }
            }
        });

        // base info
        ui.add_space(6.0);
        let (v, a) = (
            self.g.ed_version.clone(),
            self.g.ed_author.clone(),
        );
        ui.horizontal(|ui| {
            if !v.trim().is_empty() {
                ui.label(format!("v{}", v.trim()));
            }
            if !a.trim().is_empty() {
                ui.label(egui::RichText::new(format!("by {}", a.trim())).weak());
            }
            ui.label(
                egui::RichText::new(format!("{} files", self.g.st.mods[idx].files.len())).weak(),
            );
        });

        // big, color-coded actions — easy to spot
        ui.add_space(8.0);
        let enabled = self.g.st.mods[idx].enabled;
        let (en_label, en_fill, en_tip) = if enabled {
            (
                "Disable mod",
                egui::Color32::from_rgb(146, 106, 20),
                "Stop merging this mod into data42.cpk",
            )
        } else {
            (
                "Enable mod",
                egui::Color32::from_rgb(34, 120, 68),
                "Merge this mod into data42.cpk on the next Save",
            )
        };
        ui.horizontal(|ui| {
            let bw = ((ui.available_width() - 10.0) / 2.0).max(96.0);
            if ui
                .add_sized(
                    egui::vec2(bw, 34.0),
                    egui::Button::new(
                        egui::RichText::new(en_label)
                            .strong()
                            .color(egui::Color32::WHITE),
                    )
                    .fill(en_fill),
                )
                .on_hover_text(en_tip)
                .clicked()
            {
                if let Some(m) = self.g.st.mods.iter_mut().find(|m| m.name == name) {
                    m.enabled = !m.enabled;
                }
                self.sync_state();
            }
            if ui
                .add_sized(
                    egui::vec2(bw, 34.0),
                    egui::Button::new(
                        egui::RichText::new("Delete mod")
                            .strong()
                            .color(egui::Color32::WHITE),
                    )
                    .fill(egui::Color32::from_rgb(150, 44, 38)),
                )
                .on_hover_text("Delete this mod and its files (asks first)")
                .clicked()
            {
                self.g.confirm_remove = Some(name.clone());
            }
        });
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            if ui
                .button("Open folder")
                .on_hover_text("Show the mod's files on disk")
                .clicked()
            {
                let dir = self.g.st.mod_dir(&name);
                if let Err(e) = http::open_folder(&dir) {
                    self.log(format!("ERROR: {e}"));
                }
            }
        });

        // editable metadata
        ui.add_space(6.0);
        egui::CollapsingHeader::new(egui::RichText::new("Details").strong())
            .default_open(true)
            .show(ui, |ui| {
                egui::Grid::new("meta").num_columns(2).spacing([8.0, 4.0]).show(ui, |ui| {
                    ui.label("Name:");
                    let r = ui.add(
                        egui::TextEdit::singleline(&mut self.g.ed_name).desired_width(200.0),
                    );
                    if r.lost_focus() {
                        self.save_editor_metadata(&name);
                    }
                    ui.end_row();
                    ui.label("Version:");
                    let r = ui.add(
                        egui::TextEdit::singleline(&mut self.g.ed_version).desired_width(200.0),
                    );
                    if r.lost_focus() {
                        self.save_editor_metadata(&name);
                    }
                    ui.end_row();
                    ui.label("Author:");
                    let r = ui.add(
                        egui::TextEdit::singleline(&mut self.g.ed_author).desired_width(200.0),
                    );
                    if r.lost_focus() {
                        self.save_editor_metadata(&name);
                    }
                    ui.end_row();
                    ui.label("Credits:")
                        .on_hover_text("Key authors / contributors — kept with the mod, exported with it and restored on import (what GameBanana shows as Key Authors)");
                    let r = ui.add(
                        egui::TextEdit::singleline(&mut self.g.ed_credits).desired_width(200.0),
                    );
                    if r.lost_focus() {
                        self.save_editor_metadata(&name);
                    }
                    ui.end_row();
                });
                ui.label("Description:");
                let r = ui.add(
                    egui::TextEdit::multiline(&mut self.g.ed_desc)
                        .desired_width((ui.available_width() - 8.0).max(120.0))
                        .desired_rows(3),
                );
                if r.lost_focus() {
                    self.save_editor_metadata(&name);
                }
                // priority
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.label("Priority:");
                    if ui
                        .small_button("−")
                        .on_hover_text("Lower priority (loses conflicts)")
                        .clicked()
                    {
                        self.g.st.mods[idx].priority = self.g.st.mods[idx].priority.saturating_sub(1);
                        self.sync_state();
                    }
                    ui.label(format!("{}", self.g.st.mods[idx].priority));
                    if ui
                        .small_button("+")
                        .on_hover_text("Higher priority (wins conflicts)")
                        .clicked()
                    {
                        self.g.st.mods[idx].priority += 1;
                        self.sync_state();
                    }
                });
            });

        // the files this mod provides (detail view only)
        ui.add_space(4.0);
        let n = self.g.st.mods[idx].files.len();
        egui::CollapsingHeader::new(egui::RichText::new(format!("Files ({n})")).strong())
            .default_open(false)
            .show(ui, |ui| {
                egui::ScrollArea::vertical().max_height(150.0).show(ui, |ui| {
                    let files = self.g.st.mods[idx].files.clone();
                    if files.is_empty() {
                        ui.weak("(none)");
                    }
                    for f in &files {
                        // width-constrained so long paths never overflow the panel
                        let w = ui.available_width().max(60.0);
                        ui.add_sized(
                            egui::vec2(w, 14.0),
                            egui::Label::new(egui::RichText::new(f).monospace()).truncate(true),
                        )
                        .on_hover_text(f);
                    }
                });
            });

        // export
        ui.add_space(4.0);
        egui::CollapsingHeader::new(egui::RichText::new("Export").strong())
            .default_open(false)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut self.g.exp_zip, false, "Folder");
                    ui.selectable_value(&mut self.g.exp_zip, true, "ZIP");
                    ui.selectable_value(&mut self.g.exp_pak, false, ".cpk");
                    ui.selectable_value(&mut self.g.exp_pak, true, ".pak");
                });
                if ui
                    .add_enabled(!self.g.busy, egui::Button::new("Export…"))
                    .on_hover_text("Save this mod as a shareable zip or folder")
                    .clicked()
                {
                    let mut manifest = self.g.st.mods[idx].manifest.clone();
                    manifest.insert("name".into(), self.g.ed_name.trim().to_string());
                    manifest.insert("version".into(), self.g.ed_version.trim().to_string());
                    manifest.insert("author".into(), self.g.ed_author.trim().to_string());
                    manifest.insert("credits".into(), self.g.ed_credits.trim().to_string());
                    manifest.insert("description".into(), self.g.ed_desc.trim().to_string());
                    if splash_path.exists() {
                        manifest.insert("splash".into(), "splash.png".into());
                    } else {
                        manifest.remove("splash");
                    }
                    // drop a stale screenshots list when the folder is empty
                    let has_shots = mod_dir
                        .join("screenshots")
                        .read_dir()
                        .map(|mut rd| rd.any(|f| f.is_ok()))
                        .unwrap_or(false);
                    if !has_shots {
                        manifest.remove("screenshots");
                    }
                    self.g.st.mods[idx].manifest = manifest.clone();
                    self.sync_state();
                    let safe = mods::safe_name(self.g.ed_name.trim());
                    if self.g.exp_zip {
                        if let Some(dest) = rfd::FileDialog::new()
                            .set_title("Save mod package as…")
                            .set_file_name(format!("{safe}.zip"))
                            .add_filter("ZIP package", &["zip"])
                            .save_file()
                        {
                            self.start_job(Job::ExportMod {
                                name: name.clone(),
                                manifest,
                                dest,
                                as_zip: true,
                                pak: self.g.exp_pak,
                            });
                        }
                    } else if let Some(dest) = rfd::FileDialog::new()
                        .set_title("Pick the folder to write the mod into")
                        .pick_folder()
                    {
                        self.start_job(Job::ExportMod {
                            name: name.clone(),
                            manifest,
                            dest,
                            as_zip: false,
                            pak: self.g.exp_pak,
                        });
                    }
                }
            });

        ui.add_space(8.0);
        self.conflicts_section(ui);
    }

    fn conflicts_section(&mut self, ui: &mut egui::Ui) {
        ui.separator();
        ui.heading("Conflicts")
            .on_hover_text("Files provided by two or more enabled mods — pick the winner");
        let mut mf = BTreeMap::new();
        for m in self.g.st.mods.iter().filter(|m| m.enabled) {
            mf.insert(m.name.clone(), m.files.clone());
        }
        let conf = mods::conflicts(&mf);
        if conf.is_empty() {
            ui.weak("none among enabled mods");
            return;
        }
        let mut updates: Vec<(String, Option<String>)> = Vec::new();
        for (k, v) in &conf {
            let mut providers = v.clone();
            providers.sort();
            // character-unit tables combine automatically — no winner exists
            if crate::unitdata::is_unit_path(k) {
                ui.horizontal(|ui| {
                    let combo_w = (ui.available_width() * 0.55).clamp(140.0, 210.0);
                    let w = (ui.available_width() - combo_w - 8.0).max(60.0);
                    ui.add_sized(
                        egui::vec2(w, 16.0),
                        egui::Label::new(egui::RichText::new(k).monospace()).truncate(true),
                    )
                    .on_hover_text(k);
                    let n_mods = providers.len();
                    ui.weak(format!("combined ({n_mods} mod{})", if n_mods == 1 { "" } else { "s" }))
                    .on_hover_text(
                        "Parts, material presets and character presets are merged \
                         with the game's own tables so every mod keeps working",
                    );
                });
                continue;
            }
            let cur_pick = self.g.st.per_file.get(k);
            let cur_idx = match cur_pick {
                None => 0usize,
                Some(w) if w == mods::VANILLA_PICK => providers.len() + 1,
                Some(w) => providers
                    .iter()
                    .position(|p| p == w)
                    .map(|i| i + 1)
                    .unwrap_or(0),
            };
            let auto = providers
                .iter()
                .map(|p| {
                    self.g
                        .st
                        .mods
                        .iter()
                        .find(|m| &m.name == p)
                        .map(|m| m.priority)
                        .unwrap_or(0)
                })
                .max()
                .unwrap_or(0);
            let labels: Vec<String> = std::iter::once(format!("auto — highest priority ({auto})"))
                .chain(providers.iter().cloned())
                .chain(std::iter::once("keep the game's original file".to_string()))
                .collect();
            let mut sel = cur_idx;
            ui.horizontal(|ui| {
                // the combo takes a proportional slice; the file name gets the
                // rest and is truncated — nothing may overflow the panel
                let combo_w = (ui.available_width() * 0.55).clamp(140.0, 210.0);
                let w = (ui.available_width() - combo_w - 8.0).max(60.0);
                ui.add_sized(
                    egui::vec2(w, 16.0),
                    egui::Label::new(egui::RichText::new(k).monospace()).truncate(true),
                )
                .on_hover_text(k);
                egui::ComboBox::from_id_source(format!("conf_{k}"))
                    .selected_text(labels.get(sel).cloned().unwrap_or_default())
                    .width(combo_w)
                    .show_ui(ui, |ui| {
                        for (i, l) in labels.iter().enumerate() {
                            ui.selectable_value(&mut sel, i, l);
                        }
                    });
            });
            let new_pick: Option<String> = match sel {
                0 => None,
                i if i == providers.len() + 1 => Some(mods::VANILLA_PICK.to_string()),
                i => providers.get(i - 1).cloned(),
            };
            if new_pick.as_deref() != cur_pick.map(|s| s.as_str()) {
                updates.push((k.clone(), new_pick));
            }
        }
        for (k, pick) in updates {
            match pick {
                Some(p) => {
                    self.g.st.per_file.insert(k.clone(), p.clone());
                    self.log(format!("{k} → winner {p}"));
                }
                None => {
                    self.g.st.per_file.remove(&k);
                    self.log(format!("{k} → auto (priority)"));
                }
            }
            self.sync_state();
        }
    }

    /// Modal: pick mods, pick the winner for every file provided by two or
    /// more of them, optionally inherit name/version/description/splash art
    /// from one of the sources, and combine everything into one new mod.
    /// All conflict data is snapshotted once per picked-set so the dialog
    /// stays responsive and every widget keeps a stable id.
    fn merge_modal(&mut self, ctx: &egui::Context) {
        let mut create: Option<(
            String,
            Vec<String>,
            BTreeMap<String, String>,
            bool,
            Option<String>,
        )> = None;
        let mut open = self.g.merge_open;
        egui::Window::new("Merge mods into one")
            .open(&mut open)
            .default_size([720.0, 620.0])
            .min_size([560.0, 430.0])
            .resizable(true)
            .constrain(true)
            .show(ctx, |ui| {
                if self.g.st.mods.is_empty() {
                    ui.label("no mods imported yet");
                    return;
                }
                if self.g.merge_picked.len() != self.g.st.mods.len() {
                    self.g.merge_picked.resize(self.g.st.mods.len(), false);
                }
                ui.horizontal(|ui| {
                    ui.label("New mod name:");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.g.merge_name)
                            .desired_width(240.0),
                    );
                });
                ui.add_space(4.0);

                // which picked mods are selected (stable order)
                let picked_names: Vec<String> = self
                    .g
                    .st
                    .mods
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| self.g.merge_picked.get(*i).copied().unwrap_or(false))
                    .map(|(_, m)| m.name.clone())
                    .collect();

                // inherit metadata from one of the picked mods
                ui.horizontal(|ui| {
                    ui.label("Inherit info from:");
                    let before = self.g.merge_inherit.clone();
                    let sel_label = match &self.g.merge_inherit {
                        Some(n) => self
                            .g
                            .st
                            .mods
                            .iter()
                            .find(|m| &m.name == n)
                            .map(|m| display_name(m))
                            .unwrap_or_else(|| n.clone()),
                        None => "nothing — start fresh".to_string(),
                    };
                    egui::ComboBox::from_id_source("mg_inherit")
                        .selected_text(truncate(&sel_label, 30))
                        .width(230.0)
                        .show_ui(ui, |ui| {
                            ui.selectable_value(
                                &mut self.g.merge_inherit,
                                None,
                                "nothing — start fresh",
                            );
                            for n in &picked_names {
                                if let Some(m) = self.g.st.mods.iter().find(|m| &m.name == n) {
                                    ui.selectable_value(
                                        &mut self.g.merge_inherit,
                                        Some(n.clone()),
                                        display_name(m),
                                    );
                                }
                            }
                        })
                        .response
                        .on_hover_text(
                            "Copy the name, version, description and splash art of one of the picked mods onto the merged one",
                        );
                    if self.g.merge_inherit != before {
                        if let Some(src) = &self.g.merge_inherit {
                            let base = self
                                .g
                                .st
                                .mods
                                .iter()
                                .find(|m| &m.name == src)
                                .map(display_name)
                                .unwrap_or_default();
                            self.g.merge_name = self.unique_merge_name(&base);
                        }
                    }
                });
                ui.weak("inherit copies version, description and splash art; the name field above is pre-filled");

                // mods to combine — the whole row toggles the checkbox
                ui.add_space(6.0);
                ui.label("Mods to combine:");
                let rows: Vec<(String, String, u64, usize, bool)> = self
                    .g
                    .st
                    .mods
                    .iter()
                    .enumerate()
                    .map(|(i, m)| {
                        (
                            m.name.clone(),
                            display_name(m),
                            m.priority,
                            m.files.len(),
                            self.g.merge_picked.get(i).copied().unwrap_or(false),
                        )
                    })
                    .collect();
                egui::ScrollArea::vertical()
                    .id_source("mg_mods")
                    .max_height(150.0)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        for (i, (name, title, prio, files_n, checked)) in rows.iter().enumerate() {
                            let fill = if *checked {
                                egui::Color32::from_rgb(30, 44, 72)
                            } else {
                                ui.visuals().faint_bg_color
                            };
                            // unique id per row so the whole-row click area is
                            // its own widget (see mod_card)
                            ui.push_id(name.clone(), |ui| {
                            egui::Frame::none()
                                .fill(fill)
                                .rounding(6.0)
                                .inner_margin(egui::Margin::symmetric(6.0, 3.0))
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        let mut cb = *checked;
                                        if ui.checkbox(&mut cb, "").changed() {
                                            self.g.merge_picked[i] = cb;
                                        }
                                        ui.add_sized(
                                            [ui.available_width().max(40.0), 16.0],
                                            egui::Label::new(egui::RichText::new(title).strong())
                                                .truncate(true),
                                        )
                                        .on_hover_text(format!(
                                            "{title}\n{files_n} files · priority {prio}\n{name}"
                                        ));
                                    });
                                    // whole-row click toggles the checkbox
                                    let bg = ui.interact_bg(egui::Sense::click());
                                    if bg.clicked() {
                                        self.g.merge_picked[i] = !*checked;
                                    }
                                    if bg.hovered() {
                                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                    }
                                });
                            });
                            ui.add_space(2.0);
                        }
                    });

                // rebuild the conflict snapshot only when the picked set changed
                let sig = picked_names.join("\u{1}");
                let stale = self
                    .g
                    .merge_snap
                    .as_ref()
                    .map(|s| s.sig != sig)
                    .unwrap_or(true);
                if stale {
                    self.build_merge_snapshot(&picked_names, sig);
                }

                ui.add_space(6.0);
                // character-unit tables the merger combines automatically
                let merged_tables = self
                    .g
                    .merge_snap
                    .as_ref()
                    .map(|s| s.merged_tables.clone())
                    .unwrap_or_default();
                if !merged_tables.is_empty() {
                    ui.heading("Combined automatically");
                    ui.weak(
                        "Character parts, material presets and character presets \
                         are merged so every mod's content loads together",
                    );
                    for (k, providers) in &merged_tables {
                        ui.horizontal(|ui| {
                            ui.add_sized(
                                egui::vec2((ui.available_width() - 120.0).max(70.0), 16.0),
                                egui::Label::new(egui::RichText::new(k).monospace())
                                    .truncate(true),
                            )
                            .on_hover_text(k);
                            ui.weak(format!(
                                "{} mod{} combined",
                                providers.len(),
                                if providers.len() == 1 { "" } else { "s" }
                            ));
                        });
                    }
                    ui.add_space(4.0);
                }
                ui.heading("Conflicts — pick the file to keep");
                let conflicts = self
                    .g
                    .merge_snap
                    .as_ref()
                    .map(|s| s.conflicts.clone())
                    .unwrap_or_default();
                if conflicts.is_empty() {
                    ui.weak("none between the picked mods");
                }
                // Give the conflict list every bit of space that remains above
                // the footer buttons so they can never be pushed out of view.
                let conflicts_h = (ui.available_height() - 46.0).clamp(90.0, 340.0);
                egui::ScrollArea::vertical()
                    .id_source("mg_conflicts")
                    .max_height(conflicts_h)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        for (i, (k, providers)) in conflicts.iter().enumerate() {
                            ui.horizontal(|ui| {
                                let combo_w = (ui.available_width() * 0.45).clamp(120.0, 190.0);
                                // file name takes the remaining width and is
                                // truncated — nothing overflows the window
                                let w = (ui.available_width() - combo_w - 8.0).max(70.0);
                                ui.add_sized(
                                    egui::vec2(w, 16.0),
                                    egui::Label::new(egui::RichText::new(k).monospace())
                                        .truncate(true),
                                )
                                .on_hover_text(k);
                                let cur = self
                                    .g
                                    .merge_winners
                                    .get(k)
                                    .cloned()
                                    .unwrap_or_else(|| {
                                        providers.first().cloned().unwrap_or_default()
                                    });
                                let mut sel = cur;
                                egui::ComboBox::from_id_source(("mg_conf", i))
                                    .selected_text(truncate(&sel, 24))
                                    .width(combo_w)
                                    .show_ui(ui, |ui| {
                                        for p in providers {
                                            ui.selectable_value(&mut sel, p.clone(), truncate(p, 32));
                                        }
                                    });
                                if sel != *self
                                    .g
                                    .merge_winners
                                    .get(k)
                                    .unwrap_or(&String::new())
                                {
                                    self.g.merge_winners.insert(k.clone(), sel.clone());
                                    self.log(format!("{k} → {}", truncate(&sel, 40)));
                                }
                            });
                        }
                    });
                ui.add_space(4.0);
                ui.checkbox(
                    &mut self.g.merge_disable,
                    "disable the source mods after merging",
                );
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(
                            !picked_names.is_empty() && !self.g.busy,
                            egui::Button::new(
                                egui::RichText::new("Create merged mod").strong(),
                            ),
                        )
                        .on_hover_text("Build one new mod from the picked mods")
                        .clicked()
                    {
                        create = Some((
                            self.g.merge_name.clone(),
                            picked_names.clone(),
                            self.g.merge_winners.clone(),
                            self.g.merge_disable,
                            self.g.merge_inherit.clone(),
                        ));
                    }
                    if ui.button("Cancel").clicked() {
                        self.g.merge_open = false;
                    }
                });
            });
        self.g.merge_open = open;
        if !open {
            self.g.merge_snap = None;
        }
        if let Some((name, sources, winners, disable, inherit)) = create {
            self.g.merge_open = false;
            self.g.merge_snap = None;
            self.start_job(Job::MergeMods {
                name,
                sources,
                winners,
                disable_sources: disable,
                inherit,
                st: Box::new(self.g.st.clone()),
            });
        }
    }

    fn open_merge_modal(&mut self) {
        let n = self.g.st.mods.len();
        self.g.merge_open = true;
        self.g.merge_name = "Merged pack".into();
        self.g.merge_picked = self.g.st.mods.iter().map(|m| m.enabled).collect();
        if self.g.merge_picked.iter().all(|p| !*p) && n > 0 {
            self.g.merge_picked = vec![true; n];
        }
        self.g.merge_winners.clear();
        self.g.merge_inherit = None;
        self.g.merge_snap = None;
        self.g.merge_disable = true;
    }

    fn browse_page(&mut self, ctx: &egui::Context) {
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label("Search:");
                ui.add(
                    egui::TextEdit::singleline(&mut self.g.search)
                        .desired_width(320.0)
                        .hint_text("filter entries…"),
                );
                ui.label(
                    egui::RichText::new(format!(
                        "{} entries",
                        self.g.entries.as_ref().map(|e| e.len()).unwrap_or(0)
                    ))
                    .weak(),
                );
                if ui
                    .add_enabled(!self.g.busy, egui::Button::new("Reload"))
                    .on_hover_text("Re-read data42.cpk")
                    .clicked()
                {
                    let dir = self.g.st.game_dir.clone();
                    self.g.entries = None;
                    self.start_job(Job::Load(dir));
                }
            });
            ui.add_space(4.0);
            let sel = self.g.selected;
            let entries = self.g.entries.clone();
            if let Some(entries) = entries {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        let q = self.g.search.to_lowercase();
                        for (i, e) in entries.iter().enumerate() {
                            if !q.is_empty()
                                && !e.shown.to_lowercase().contains(&q)
                                && !e.raw_key.to_lowercase().contains(&q)
                            {
                                continue;
                            }
                            let label = format!("{}  [{}] ({} B)", e.shown, e.status, e.size);
                            if ui.selectable_label(sel == Some(i), label).clicked() {
                                self.g.selected = Some(i);
                            }
                        }
                    });
                if let Some(i) = sel {
                    if let Some(e) = entries.get(i) {
                        ui.separator();
                        ui.horizontal(|ui| {
                            let w = (ui.available_width() - 110.0).max(80.0);
                            ui.add_sized(
                                egui::vec2(w, 16.0),
                                egui::Label::new(egui::RichText::new(&e.raw_key).monospace())
                                    .truncate(true),
                            )
                            .on_hover_text(&e.raw_key);
                            if ui
                                .add_enabled(!self.g.busy, egui::Button::new("Extract…"))
                                .on_hover_text("Save this file out of the archive")
                                .clicked()
                            {
                                if let Some(dir) = rfd::FileDialog::new()
                                    .set_title("Pick where to extract")
                                    .pick_folder()
                                {
                                    let fname = e
                                        .raw_key
                                        .rsplit('/')
                                        .next()
                                        .unwrap_or("entry.bin")
                                        .to_string();
                                    self.start_job(Job::Extract {
                                        raw_key: e.raw_key.clone(),
                                        out: dir.join(fname),
                                    });
                                }
                            }
                        });
                    }
                }
            } else {
                ui.label(if self.g.busy {
                    "loading data42.cpk…"
                } else {
                    "press Load"
                });
            }
        });
    }

    // --------------------------------------------------- gamebanana page

    fn gamebanana_page(&mut self, ctx: &egui::Context) {
        egui::SidePanel::right("gb_detail")
            .exact_width(340.0)
            .show(ctx, |ui| self.gb_detail_pane(ui));

        egui::CentralPanel::default().show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.heading("Browse Community Mods");
                if ui
                    .add_enabled(!self.g.busy, egui::Button::new("Refresh"))
                    .on_hover_text("Reload the community mod list")
                    .clicked()
                {
                    self.start_job(Job::GbList(self.g.gb.page.max(1)));
                }
                if ui
                    .button("Open")
                    .on_hover_text(gamebanana::GAME_URL)
                    .clicked()
                {
                    if let Err(e) = http::open_url(gamebanana::GAME_URL) {
                        self.log(format!("ERROR: {e}"));
                    }
                }
                ui.label(
                    egui::RichText::new(format!(
                        "{} mods · page {}/{}",
                        self.g.gb.total,
                        self.g.gb.page.max(1),
                        total_pages(self.g.gb.total)
                    ))
                    .weak(),
                );
            });
            ui.separator();
            if !self.g.gb.message.is_empty() {
                ui.label(egui::RichText::new(&self.g.gb.message).weak());
                ui.add_space(4.0);
            }
            if self.g.gb.list.is_empty() {
                if self.g.busy {
                    ui.label("loading…");
                } else if self.g.gb.message.is_empty() {
                    ui.label("No community mods found.");
                }
                return;
            }
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    let list = self.g.gb.list.clone();
                    for (i, m) in list.iter().enumerate() {
                        self.gb_row(ui, i, m);
                    }
                });
            ui.separator();
            ui.horizontal(|ui| {
                let page = self.g.gb.page.max(1);
                if ui
                    .add_enabled(!self.g.busy && page > 1, egui::Button::new("←"))
                    .on_hover_text("Previous page")
                    .clicked()
                {
                    self.start_job(Job::GbList(page - 1));
                }
                if ui
                    .add_enabled(!self.g.busy && self.g.gb.list.len() as u64 == gamebanana::PER_PAGE as u64, egui::Button::new("→"))
                    .on_hover_text("Next page")
                    .clicked()
                {
                    self.start_job(Job::GbList(page + 1));
                }
            });
        });
    }

    fn gb_row(&mut self, ui: &mut egui::Ui, idx: usize, m: &GbMod) {
        let sel = self.g.gb.selected == Some(idx);
        let installed = self
            .g
            .st
            .mods
            .iter()
            .find(|im| im.manifest.get("gb_id").map(|s| s == &m.id.to_string()).unwrap_or(false))
            .cloned();
        let needs_update = installed
            .as_ref()
            .map(|im| {
                let iv = im.manifest.get("gb_version").cloned().unwrap_or_default();
                let iu = im.manifest.get("gb_updated").cloned().unwrap_or_default();
                gamebanana::has_update(&iv, &iu, m)
            })
            .unwrap_or(false);
        self.ensure_gb_image(&m.image);
        let tex = m.image.as_ref().and_then(|u| self.g.gb.images.get(u).cloned());
        let installed_version = installed
            .as_ref()
            .and_then(|im| im.manifest.get("gb_version").cloned())
            .unwrap_or_default();

        let fill = if sel {
            egui::Color32::from_rgb(30, 44, 72)
        } else {
            ui.visuals().faint_bg_color
        };
        let stroke = if sel {
            egui::Stroke::new(1.5_f32, ui.visuals().selection.stroke.color)
        } else {
            egui::Stroke::new(1.0_f32, ui.visuals().widgets.noninteractive.bg_stroke.color)
        };

        let pick = |app: &mut Self| {
            app.g.gb.selected = Some(idx);
            app.g.gb.detail = None;
            app.start_job(Job::GbDetail(m.id));
        };

        // A unique id per row: the row's click background gets its own widget
        // and every row stays clickable for its whole lifetime.
        ui.push_id(format!("gbrow_{}", m.id), |ui| {
        egui::Frame::none()
            .fill(fill)
            .stroke(stroke)
            .rounding(6.0)
            .inner_margin(6.0)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let tip = format!(
                        "{}\nby {}\nupdated {}",
                        m.name,
                        if m.author.is_empty() { "unknown" } else { m.author.as_str() },
                        if m.updated_date.is_empty() { "unknown" } else { m.updated_date.as_str() }
                    );
                    let thumb = match &tex {
                        Some(t) => ui.add(
                            egui::Button::image(
                                    egui::Image::from_texture(t)
                                        .max_size(egui::vec2(56.0, 56.0))
                                        .rounding(4.0),
                                )
                        ),
                        None => {
                            let (rect, resp) = ui.allocate_exact_size(
                                egui::vec2(56.0, 56.0),
                                egui::Sense::click(),
                            );
                            ui.painter()
                                .rect_filled(rect, 4.0, ui.visuals().extreme_bg_color);
                            ui.painter().text(
                                rect.center(),
                                egui::Align2::CENTER_CENTER,
                                "—",
                                egui::TextStyle::Small.resolve(ui.style()),
                                ui.visuals().weak_text_color(),
                            );
                            resp
                        }
                    };
                    if thumb.clicked() {
                        pick(self);
                    }
                    thumb.on_hover_text(&tip);
                    ui.add_space(4.0);
                    ui.vertical(|ui| {
                        let w = (ui.available_width() - 130.0).max(160.0);
                        ui.set_width(w);
                        let name_resp = ui.add_sized(
                            egui::vec2(w, 16.0),
                            egui::Label::new(egui::RichText::new(&m.name).strong())
                                .truncate(true)
                                .sense(egui::Sense::click()),
                        );
                        if name_resp.clicked() {
                            pick(self);
                        }
                        name_resp.on_hover_text(&tip);
                        ui.horizontal(|ui| {
                            if !m.version.is_empty() {
                                ui.label(egui::RichText::new(format!("v{}", m.version)).weak());
                            }
                            if !m.author.is_empty() {
                                ui.label(egui::RichText::new(format!("by {}", m.author)).weak());
                            }
                            ui.label(
                                egui::RichText::new(format!(
                                    "updated {} · {} downloads",
                                    if m.updated_date.is_empty() {
                                        "—".to_string()
                                    } else {
                                        m.updated_date.clone()
                                    },
                                    m.downloads
                                ))
                                .weak(),
                            );
                        });
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        match &installed {
                            Some(_) => {
                                if needs_update {
                                    if ui
                                        .small_button("Update")
                                        .on_hover_text(format!(
                                            "{} installed → {} on GameBanana — downloads the latest file and replaces this copy cleanly",
                                            if installed_version.is_empty() {
                                                "unknown version".to_string()
                                            } else {
                                                format!("v{installed_version}")
                                            },
                                            if m.version.is_empty() {
                                                m.updated_date.clone()
                                            } else {
                                                format!("v{}", m.version)
                                            }
                                        ))
                                        .clicked()
                                    {
                                        self.gb_request(m.id);
                                    }
                                } else {
                                    ui.label(egui::RichText::new("installed").weak());
                                }
                            }
                            None => {
                                if ui
                                    .add_sized(egui::vec2(96.0, 22.0), egui::Button::new("Download"))
                                    .clicked()
                                {
                                    self.gb_request(m.id);
                                }
                            }
                        }
                    });
                });
                // whole row clickable — clicks on the text or between the
                // widgets select the mod too, without stealing button clicks
                let bg = ui.interact_bg(egui::Sense::click());
                if bg.clicked() {
                    pick(self);
                }
                if bg.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
            });
        });
        ui.add_space(2.0);
    }
    fn gb_detail_pane(&mut self, ui: &mut egui::Ui) {
        ui.heading("Mod details");
        ui.add_space(4.0);
        let Some(d) = self.g.gb.detail.clone() else {
            if self.g.gb.selected.is_some() {
                ui.label("loading…");
            } else {
                ui.weak("Pick a mod on the list to see its details.");
            }
            return;
        };
        if let Some(img) = &d.base.image {
            self.ensure_gb_image(&Some(img.clone()));
            if let Some(tex) = self.g.gb.images.get(img).cloned() {
                ui.add(
                    egui::Image::from_texture(&tex)
                        .max_size(egui::vec2(340.0, 190.0))
                        .maintain_aspect_ratio(true)
                        .rounding(6.0),
                );
            }
        }
        ui.add(egui::Label::new(egui::RichText::new(d.base.name.as_str()).heading().strong()).wrap(true));
        ui.horizontal(|ui| {
            if !d.base.version.is_empty() {
                ui.label(format!("v{}", d.base.version));
            }
            if !d.base.author.is_empty() {
                ui.label(egui::RichText::new(format!("by {}", d.base.author)).weak());
            }
            if !d.base.updated_date.is_empty() {
                ui.label(egui::RichText::new(d.base.updated_date.as_str()).weak());
            }
        });
        if !d.authors.is_empty() {
            ui.label(
                egui::RichText::new(format!("Key authors: {}", d.authors.join(", "))).weak(),
            );
        }
        ui.add_space(4.0);
        ui.add(egui::Label::new(egui::RichText::new(&d.text).weak()).wrap(true));
        ui.add_space(4.0);
        if !d.files.is_empty() {
            ui.weak(format!(
                "{} file(s): {} ({:.1} MB)",
                d.files.len(),
                d.files[0].name,
                d.files[0].size as f64 / 1_048_576.0
            ));
        }
        ui.add_space(6.0);
        let installed = self
            .g
            .st
            .mods
            .iter()
            .find(|im| im.manifest.get("gb_id").map(|s| s == &d.base.id.to_string()).unwrap_or(false))
            .cloned();
        let needs_update = installed
            .as_ref()
            .map(|im| {
                let iv = im.manifest.get("gb_version").cloned().unwrap_or_default();
                let iu = im.manifest.get("gb_updated").cloned().unwrap_or_default();
                gamebanana::has_update(&iv, &iu, &d.base)
            })
            .unwrap_or(false);
        ui.horizontal(|ui| {
            match &installed {
                Some(_) => {
                    if needs_update {
                        if ui.button("Update").clicked() {
                            self.g.gb.confirm = Some(d.clone());
                        }
                    } else {
                        ui.label(egui::RichText::new("installed").weak());
                    }
                }
                None => {
                    if ui.button("Download").clicked() {
                        self.g.gb.confirm = Some(d.clone());
                    }
                }
            }
            if ui
                .button("Open page")
                .on_hover_text(&d.base.profile)
                .clicked()
            {
                if let Err(e) = http::open_url(&d.base.profile) {
                    self.log(format!("ERROR: {e}"));
                }
            }
        });
        if let Some(im) = &installed {
            ui.weak(format!(
                "installed as '{}' — press Save to apply changes to data42.cpk",
                im.name
            ));
        }
    }

    // ------------------------------------------------------- updates page

    fn updates_page(&mut self, ctx: &egui::Context) {
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.heading("Updates");
            ui.horizontal(|ui| {
                let mut check = self.g.settings.check_updates;
                if ui
                    .checkbox(&mut check, "Check on startup")
                    .on_hover_text("Ask GitHub for a newer release every time the app starts")
                    .changed()
                {
                    self.g.settings.check_updates = check;
                    self.save_settings();
                }
                if ui
                    .add_enabled(!self.g.busy, egui::Button::new("Check now"))
                    .on_hover_text("Check GitHub for the latest release")
                    .clicked()
                {
                    self.start_job(Job::CheckUpdates);
                }
                ui.label(egui::RichText::new(format!("installed: v{APP_VERSION}")).weak());
                if ui.button("GitHub").on_hover_text(GITHUB_URL).clicked() {
                    let _ = http::open_url(GITHUB_URL);
                }
            });
            ui.add_space(6.0);
            if let Some(info) = self.g.update_prompt.clone() {
                let tag = info.tag.clone();
                let name = info.name.clone();
                let body = info.body.clone();
                egui::Frame::default()
                    .fill(egui::Color32::from_rgb(18, 50, 30))
                    .inner_margin(8.0)
                    .show(ui, |ui| {
                        ui.label(egui::RichText::new(format!("{tag} available")).strong());
                        if !name.is_empty() && name != tag {
                            ui.label(egui::RichText::new(name.as_str()).weak());
                        }
                        if !body.is_empty() {
                            egui::ScrollArea::vertical().max_height(120.0).show(ui, |ui| {
                                ui.add(
                                    egui::Label::new(egui::RichText::new(body.as_str()).weak())
                                        .wrap(true),
                                );
                            });
                        }
                        ui.horizontal(|ui| {
                            if ui
                                .add_enabled(!self.g.busy, egui::Button::new("Install update"))
                                .on_hover_text(
                                    "Download the release, replace the app in place and restart — the desktop shortcut and taskbar pin keep working",
                                )
                                .clicked()
                            {
                                let info = self.g.update_prompt.take().unwrap();
                                self.start_job(Job::DownloadRelease(Box::new(info)));
                            }
                            if ui.button("Not now").clicked() {
                                self.g.update_prompt = None;
                            }
                        });
                    });
            } else {
                ui.weak("No update prompt — use Check now to look on GitHub.");
            }

            ui.add_space(8.0);
            ui.separator();
            ui.heading("Releases")
                .on_hover_text("Previously downloaded releases, kept next to the app");
            ui.horizontal(|ui| {
                if ui
                    .button("Scan")
                    .on_hover_text("List the releases folder")
                    .clicked()
                {
                    self.g.releases = updates::scan_releases(&updates::releases_dir());
                    self.log(format!(
                        "found {} downloaded release(s) in {}",
                        self.g.releases.len(),
                        updates::releases_dir().display()
                    ));
                }
                if ui
                    .button("Open folder")
                    .on_hover_text("Show the releases folder in Explorer")
                    .clicked()
                {
                    let dir = updates::releases_dir();
                    let _ = std::fs::create_dir_all(&dir);
                    if let Err(e) = http::open_folder(&dir) {
                        self.log(format!("ERROR: {e}"));
                    }
                }
                if ui
                    .button("Folder…")
                    .on_hover_text("Check any folder for downloaded releases")
                    .clicked()
                {
                    if let Some(dir) = rfd::FileDialog::new()
                        .set_title("Pick a folder with downloaded releases")
                        .pick_folder()
                    {
                        self.g.releases = updates::scan_releases(&dir);
                        self.log(format!(
                            "found {} release(s) in {}",
                            self.g.releases.len(),
                            dir.display()
                        ));
                    }
                }
            });
            if self.g.releases.is_empty() {
                ui.weak("No downloaded releases found yet.");
            } else {
                let labels: Vec<String> = self
                    .g
                    .releases
                    .iter()
                    .map(|r| {
                        format!(
                            "v{} — {}",
                            r.version,
                            match r.kind {
                                updates::ReleaseKind::Installer => "installer",
                                updates::ReleaseKind::Portable => "portable",
                                updates::ReleaseKind::Zip => "zip",
                            }
                        )
                    })
                    .collect();
                let cur = self
                    .g
                    .release_sel
                    .unwrap_or(0)
                    .min(self.g.releases.len() - 1);
                egui::ComboBox::from_id_source("local_release")
                    .selected_text(labels.get(cur).cloned().unwrap_or_default())
                    .show_ui(ui, |ui| {
                        for (i, l) in labels.iter().enumerate() {
                            ui.selectable_value(&mut self.g.release_sel, Some(i), l);
                        }
                    });
                let same = self
                    .g
                    .releases
                    .get(cur)
                    .map(|r| r.version == updates::APP_VERSION)
                    .unwrap_or(true);
                if ui
                    .add_enabled(!same && !self.g.busy, egui::Button::new("Switch"))
                    .on_hover_text(if same {
                        "This version is already running"
                    } else {
                        "Swap the app to the selected release — it closes, the exe is replaced and the picked version starts"
                    })
                    .clicked()
                {
                    self.g.confirm_switch = Some(cur);
                }
            }

            ui.add_space(8.0);
            ui.separator();
            ui.horizontal(|ui| {
                if ui
                    .button("Add Desktop shortcut")
                    .on_hover_text("Create a shortcut to this app on the Desktop")
                    .clicked()
                {
                    match updates::create_desktop_shortcut() {
                        Ok(m) => self.log(m),
                        Err(e) => self.log(format!("ERROR: {e}")),
                    }
                }
            });

        });
    }

    // ------------------------------------------------------ terminal page

    fn terminal_page(&mut self, ctx: &egui::Context) {
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.heading("Terminal");
                if ui.button("Clear").clicked() {
                    self.g.log.clear();
                }
                if ui.button("Help").on_hover_text("Show every CLI command").clicked() {
                    self.g.terminal_input = "help".into();
                }
                ui.weak("Commands run against the selected game folder.");
            });
            ui.separator();
            let lines = self.g.log.clone();
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .stick_to_bottom(true)
                .show(ui, |ui| {
                    for l in &lines {
                        ui.monospace(l);
                    }
                });
            ui.separator();
            ui.horizontal(|ui| {
                ui.label(">");
                let resp = ui.add(
                    egui::TextEdit::singleline(&mut self.g.terminal_input)
                        .desired_width(520.0)
                        .hint_text("list · probe · save · help…"),
                );
                let enter = resp.lost_focus()
                    && ui.input(|i| i.key_pressed(egui::Key::Enter));
                let up = resp.lost_focus()
                    && ui.input(|i| i.key_pressed(egui::Key::ArrowUp));
                let down = resp.lost_focus()
                    && ui.input(|i| i.key_pressed(egui::Key::ArrowDown));
                let run_now = ui
                    .add_enabled(!self.g.busy, egui::Button::new("Run"))
                    .clicked();
                if run_now || enter {
                    let cmd = self.g.terminal_input.trim().to_string();
                    if !cmd.is_empty() {
                        self.g.terminal_history.push(cmd.clone());
                        self.g.terminal_hist_idx = None;
                        self.g.terminal_input.clear();
                        let dir = self.g.st.game_dir.clone();
                        self.start_job(Job::Terminal(cmd, dir));
                    }
                } else if up {
                    if let Some(i) = self
                        .g
                        .terminal_hist_idx
                        .map(|i| i.min(self.g.terminal_history.len().saturating_sub(1)))
                        .or_else(|| Some(self.g.terminal_history.len().saturating_sub(1)))
                    {
                        if let Some(c) = self.g.terminal_history.get(i) {
                            self.g.terminal_input = c.clone();
                        }
                        self.g.terminal_hist_idx = Some(i);
                    }
                } else if down {
                    if let Some(i) = self.g.terminal_hist_idx {
                        let next = i + 1;
                        if next >= self.g.terminal_history.len() {
                            self.g.terminal_input.clear();
                            self.g.terminal_hist_idx = None;
                        } else if let Some(c) = self.g.terminal_history.get(next) {
                            self.g.terminal_input = c.clone();
                            self.g.terminal_hist_idx = Some(next);
                        }
                    }
                }
            });
        });
    }

    // ------------------------------------------------------------- modals

    fn modals(&mut self, ctx: &egui::Context) {
        if self.g.merge_open {
            self.merge_modal(ctx);
        }
        if self.g.confirm_save {
            egui::Window::new("Merge into data42?").show(ctx, |ui| {
                ui.label("This rewrites cpk\\data42.cpk with all enabled mods merged.");
                ui.label("The game must be closed. A backup is made automatically on first save.");
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if ui.button("Save").clicked() {
                        self.g.confirm_save = false;
                        self.g.pending_reload = true;
                        self.start_job(Job::Save(Box::new(self.g.st.clone())));
                    }
                    if ui.button("Cancel").clicked() {
                        self.g.confirm_save = false;
                    }
                });
            });
        }
        if self.g.confirm_restore {
            egui::Window::new("Restore vanilla data42?").show(ctx, |ui| {
                ui.label("Replaces data42.cpk with the backup (all merged mods are removed).");
                ui.label(
                    "The backup is verified to contain the credits file — if it is missing, \
                     it is copied back in from the current data42.cpk before the restore.",
                );
                ui.horizontal(|ui| {
                    if ui.button("Restore").clicked() {
                        self.g.confirm_restore = false;
                        let st = self.g.st.clone();
                        match merge::restore(&st) {
                            Ok(m) => {
                                self.g.st.backed_up = false;
                                self.log(m);
                                self.g.entries = None;
                                let dir = st.game_dir.clone();
                                self.start_job(Job::Load(dir));
                            }
                            Err(e) => self.log(format!("ERROR: {e}")),
                        }
                    }
                    if ui.button("Cancel").clicked() {
                        self.g.confirm_restore = false;
                    }
                });
            });
        }
        if self.g.confirm_compat_apply {
            egui::Window::new("Install compatibility files?").show(ctx, |ui| {
                ui.label(
                    "Replaces start_game.exe (game root) and bin\\EOSSDK-Win64-Shipping.dll \
                     with the modding versions.",
                );
                ui.label("The originals are backed up next to them. The game must be closed.");
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if ui.button("Apply").clicked() {
                        self.g.confirm_compat_apply = false;
                        self.apply_compat();
                    }
                    if ui.button("Cancel").clicked() {
                        self.g.confirm_compat_apply = false;
                    }
                });
            });
        }
        if self.g.confirm_compat_restore {
            egui::Window::new("Restore original files?").show(ctx, |ui| {
                ui.label("Puts the original start_game.exe and EOS stub back from the backups.");
                ui.horizontal(|ui| {
                    if ui.button("Restore").clicked() {
                        self.g.confirm_compat_restore = false;
                        self.restore_compat();
                    }
                    if ui.button("Cancel").clicked() {
                        self.g.confirm_compat_restore = false;
                    }
                });
            });
        }
        if let Some(name) = self.g.confirm_remove.clone() {
            let mut open = true;
            egui::Window::new("Remove mod?")
                .open(&mut open)
                .show(ctx, |ui| {
                    ui.label(format!("Remove '{name}'?"));
                    ui.weak("This deletes the mod's folder (cpk, splash) from modmanager\\mods.");
                    ui.horizontal(|ui| {
                        if ui
                            .button(
                                egui::RichText::new("Remove")
                                    .color(egui::Color32::from_rgb(235, 130, 120)),
                            )
                            .clicked()
                        {
                            self.remove_mod(&name);
                        }
                        if ui.button("Cancel").clicked() {
                            self.g.confirm_remove = None;
                        }
                    });
                });
            if !open {
                self.g.confirm_remove = None;
            }
        }
        if let Some(idx) = self.g.confirm_switch {
            let local = self.g.releases.get(idx).cloned();
            egui::Window::new("Switch version?").show(ctx, |ui| {
                if let Some(l) = &local {
                    ui.label(format!("Switch to v{}?", l.version));
                }
                ui.label(
                    egui::RichText::new(
                        "Older releases may break current mods and app capabilities and can \
                         behave unpredictably.",
                    )
                    .strong(),
                );
                ui.horizontal(|ui| {
                    if ui.button("Switch").clicked() {
                        self.g.confirm_switch = None;
                        if let Some(l) = local.clone() {
                            match updates::launch_local(&l) {
                                Ok(InstallAction::AppLaunched) => {
                                    self.log(format!("starting v{}…", l.version));
                                    std::process::exit(0);
                                }
                                Ok(InstallAction::InstallerStarted) => {
                                    self.log(format!(
                                        "installer for v{} started — it closes this app, installs v{} and restarts it",
                                        l.version, l.version
                                    ));
                                }
                                Err(e) => self.log(format!("ERROR: {e}")),
                            }
                        }
                    }
                    if ui.button("Cancel").clicked() {
                        self.g.confirm_switch = None;
                    }
                });
            });
        }
        if self.g.update_prompt.is_some() {
            egui::Window::new("Update available").show(ctx, |ui| {
                if let Some(info) = &self.g.update_prompt {
                    ui.label(
                        egui::RichText::new(format!(
                            "{} is available (installed {})",
                            info.tag,
                            updates::APP_VERSION
                        ))
                        .strong(),
                    );
                    if !info.name.is_empty() && info.name != info.tag {
                        ui.label(egui::RichText::new(&info.name).weak());
                    }
                    if !info.body.is_empty() {
                        egui::ScrollArea::vertical().max_height(160.0).show(ui, |ui| {
                            ui.add(egui::Label::new(egui::RichText::new(&info.body).weak()).wrap(true));
                        });
                    }
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        if ui
                            .add_enabled(!self.g.busy, egui::Button::new("Install update"))
                            .on_hover_text(
                                "Download the release, replace the app in place and restart — the desktop shortcut and taskbar pin keep working",
                            )
                            .clicked()
                        {
                            let info = self.g.update_prompt.take().unwrap();
                            self.start_job(Job::DownloadRelease(Box::new(info)));
                        }
                        if ui.button("Not now").clicked() {
                            self.g.update_prompt = None;
                        }
                    });
                }
            });
        }
        if let Some(d) = self.g.gb.confirm.clone() {
            let installed = self
                .g
                .st
                .mods
                .iter()
                .find(|im| im.manifest.get("gb_id").map(|s| s == &d.base.id.to_string()).unwrap_or(false))
                .cloned();
            egui::Window::new(format!("GameBanana — {}", d.base.name)).show(ctx, |ui| {
                if !d.base.version.is_empty() {
                    ui.label(format!("version v{}", d.base.version));
                }
                if let Some(im) = &installed {
                    let iv = im.manifest.get("gb_version").cloned().unwrap_or_default();
                    ui.weak(format!(
                        "installed version: {}",
                        if iv.is_empty() { "unknown".into() } else { format!("v{iv}") }
                    ));
                }
                if !d.text.is_empty() {
                    egui::ScrollArea::vertical().max_height(180.0).show(ui, |ui| {
                        ui.add(egui::Label::new(egui::RichText::new(&d.text).weak()).wrap(true));
                    });
                }
                if let Some(f) = d.files.first() {
                    ui.weak(format!(
                        "{} — {:.1} MB",
                        f.name,
                        f.size as f64 / 1_048_576.0
                    ));
                }
                ui.label(
                    egui::RichText::new(
                        "The download is imported into the mod list; it is NOT applied to \
                         data42.cpk until you press Save.",
                    )
                    .weak(),
                );
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    let label = if installed.is_some() { "Update" } else { "Download" };
                    if ui
                        .add_enabled(!self.g.busy, egui::Button::new(label))
                        .clicked()
                    {
                        self.g.gb.confirm = None;
                        self.start_job(Job::GbDownload {
                            id: d.base.id,
                            st: Box::new(self.g.st.clone()),
                            page: self.g.gb.page.max(1),
                        });
                    }
                    if ui.button("Cancel").clicked() {
                        self.g.gb.confirm = None;
                    }
                });
            });
        }
    }
}

// ---------------------------------------------------------------- helpers

fn display_name(m: &mods::Mod) -> String {
    m.manifest
        .get("name")
        .map(|n| n.trim().to_string())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| m.name.clone())
}

fn total_pages(total: u64) -> u64 {
    ((total + gamebanana::PER_PAGE as u64 - 1) / gamebanana::PER_PAGE as u64).max(1)
}

fn truncate(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        format!("{}…", s.chars().take(n).collect::<String>())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncate_works() {
        assert_eq!(truncate("abc", 5), "abc");
        assert_eq!(truncate("abcdef", 3), "abc…");
    }

    #[test]
    fn splash_decode_png_bytes() {
        let img = image::DynamicImage::new_rgba8(4, 3);
        let mut out = std::io::Cursor::new(Vec::new());
        img.write_to(&mut out, image::ImageFormat::Png).unwrap();
        let decoded = image::load_from_memory(&out.into_inner()).unwrap();
        assert_eq!(decoded.to_rgba8().dimensions(), (4, 3));
    }

    #[test]
    fn display_name_prefers_manifest() {
        let mut m = mods::Mod::default();
        m.name = "folder_key".into();
        m.manifest.insert("name".into(), "Clean Name".into());
        assert_eq!(display_name(&m), "Clean Name");
    }
}
