//! The egui user interface: menu bar, floating texture/colour panel on the
//! left, zoom panel on the right, and the dialogs. `draw` only touches the
//! [`Editor`] and [`UiState`], so it works with any egui backend (the app
//! uses egui-winit; the tests render it offscreen).

use std::path::PathBuf;
use std::sync::Arc;

use depthmap_core::camera::{MAX_ZOOM_LEVEL, MIN_ZOOM_LEVEL};
use depthmap_core::spec::{MAX_MAP_SIZE, MIN_MAP_SIZE};
use depthmap_core::icons::{self, BUILTIN_COUNT};
use depthmap_core::node::{MAX_DESCRIPTION_CHARS, MAX_NAME_CHARS, MAX_SCALE, MIN_SCALE};
use depthmap_core::{Fill, Icon, MAX_DEPTH, MapSpec, Shape, World};
use depthmap_core::texture::{self, TEXTURE_COUNT, TILE};
use egui::{Align2, Color32, RichText, Sense, Stroke, TextureOptions, vec2};

use crate::editor::{Editor, SelectKind, ToolMode, ZoneKind, format_zoom};
use crate::palette::{self, Entry, Palettes};
use crate::wheel;

/// How the map is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewMode {
    /// The flat map you draw on.
    Edit,
    /// Heightfield seen from an angle (view only).
    Isometric,
    /// Heightfield seen from above with relief shading (view only).
    TopDown,
}

impl ViewMode {
    pub const ALL: [ViewMode; 3] = [ViewMode::Edit, ViewMode::Isometric, ViewMode::TopDown];

    pub fn name(self) -> &'static str {
        match self {
            ViewMode::Edit => "2D",
            ViewMode::Isometric => "Isometric",
            ViewMode::TopDown => "Top-down",
        }
    }

    pub fn is_3d(self) -> bool {
        self != ViewMode::Edit
    }

    /// The next mode in the cycle 2D, isometric, top-down.
    pub fn next(self) -> Self {
        match self {
            ViewMode::Edit => ViewMode::Isometric,
            ViewMode::Isometric => ViewMode::TopDown,
            ViewMode::TopDown => ViewMode::Edit,
        }
    }
}

/// Things the UI cannot do itself (file dialogs, quitting); the app runs them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    /// Asks for a new map; the UI shows the New Map dialog itself and later
    /// produces [`Command::Create`].
    New,
    /// Start an empty map of this size and depth.
    Create(MapSpec),
    /// Pick a file with a dialog, then open it.
    Open,
    /// Open this specific file (recent maps, the startup screen).
    OpenPath(PathBuf),
    SaveAs,
    /// Pick PNG files with a dialog and import them as node icons.
    ImportIcons,
    /// Pick a PNG file with a dialog, then export the map image into it.
    ExportImage(crate::export::ExportOptions),
    /// Load the leftover recovery file as unsaved work.
    RestoreRecovery,
    /// Throw the leftover recovery file away.
    DiscardRecovery,
    Quit,
}

/// A map in the recent list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecentEntry {
    pub path: PathBuf,
    /// Checked once when the list is set, not every frame.
    pub exists: bool,
}

impl RecentEntry {
    pub fn name(&self) -> String {
        self.path
            .file_stem()
            .map_or_else(|| self.path.display().to_string(), |n| n.to_string_lossy().into_owned())
    }

    pub fn folder(&self) -> String {
        self.path.parent().map_or_else(String::new, |p| p.display().to_string())
    }
}

/// Where interactive widgets were drawn last frame (screen points). Lets
/// tests and tooling click on real widgets instead of guessing coordinates.
#[derive(Default, Clone, Debug)]
pub struct UiLayout {
    pub hex_copy: Option<egui::Rect>,
    pub hex_paste: Option<egui::Rect>,
    pub brush_styles: Vec<egui::Rect>,
    pub recovery_discard: Option<egui::Rect>,
    pub view_buttons: Vec<egui::Rect>,
    pub mode_menu: Option<egui::Rect>,
    pub depth_up: Option<egui::Rect>,
    pub depth_down: Option<egui::Rect>,
    pub export_button: Option<egui::Rect>,
    pub textures: Vec<egui::Rect>,
    pub tile_new: Option<egui::Rect>,
    pub tile_edit: Option<egui::Rect>,
    pub swatches: Vec<egui::Rect>,
    pub zoom_out: Option<egui::Rect>,
    pub zoom_in: Option<egui::Rect>,
    pub zoom_reset: Option<egui::Rect>,
    pub startup_continue: Option<egui::Rect>,
    pub startup_open: Option<egui::Rect>,
    pub startup_shortcuts: Option<egui::Rect>,
    pub startup_new: Option<egui::Rect>,
    pub startup_recent: Vec<egui::Rect>,
    pub shapes: Vec<egui::Rect>,
    pub fills: Vec<egui::Rect>,
    pub border_toggle: Option<egui::Rect>,
    pub eraser_toggle: Option<egui::Rect>,
    pub new_presets: Vec<egui::Rect>,
    pub new_create: Option<egui::Rect>,
    pub new_cancel: Option<egui::Rect>,
    pub place_node: Option<egui::Rect>,
    pub import_icons: Option<egui::Rect>,
    /// Icon choices in the node popup: the built-in ones, then imported.
    pub node_icons: Vec<egui::Rect>,
    pub node_done: Option<egui::Rect>,
    pub node_delete: Option<egui::Rect>,
    pub node_cancel: Option<egui::Rect>,
    pub node_import: Option<egui::Rect>,
    pub node_folder_heads: Vec<egui::Rect>,
    pub node_folder_deletes: Vec<egui::Rect>,
    pub node_rows: Vec<egui::Rect>,
    pub node_new_folder: Option<egui::Rect>,
    pub node_tag_chips: Vec<egui::Rect>,
    pub node_tag_input: Option<egui::Rect>,
    pub node_tag_add: Option<egui::Rect>,
    pub tag_suggestions: Vec<egui::Rect>,
    pub tag_list: Vec<egui::Rect>,
    pub tag_head: Option<egui::Rect>,
    /// Brush, Fill, Select.
    pub tool_buttons: Vec<egui::Rect>,
    pub zone_kinds: Vec<egui::Rect>,
    pub zone_new: Option<egui::Rect>,
    pub zone_from_selection: Option<egui::Rect>,
    pub zone_names: Vec<egui::Rect>,
    pub zone_arrows: Vec<egui::Rect>,
    pub zone_sub_new: Option<egui::Rect>,
    pub zone_parent: Option<egui::Rect>,
    pub zone_level_combo: Option<egui::Rect>,
    pub zone_deletes: Vec<egui::Rect>,
    pub route_names: Vec<egui::Rect>,
    pub route_deletes: Vec<egui::Rect>,
    /// Folder headers (click to open / close) and their delete buttons.
    pub brush_menu: Option<egui::Rect>,
    pub shape_menu: Option<egui::Rect>,
    pub fill_menu: Option<egui::Rect>,
    pub folder_heads: Vec<egui::Rect>,
    pub folder_deletes: Vec<egui::Rect>,
    pub select_kinds: Vec<egui::Rect>,
    pub export_areas: Vec<egui::Rect>,
    pub export_mask: Option<egui::Rect>,
    pub export_preview: Option<egui::Rect>,
    pub export_icon_slider: Option<egui::Rect>,
    pub export_level: Option<egui::Rect>,
    pub export_text_slider: Option<egui::Rect>,
    pub preset_save: Option<egui::Rect>,
    pub preset_rows: Vec<egui::Rect>,
    pub preset_deletes: Vec<egui::Rect>,
    pub clip_copy: Option<egui::Rect>,
    pub clip_cut: Option<egui::Rect>,
    pub clip_paste: Option<egui::Rect>,
    pub clip_flip_h: Option<egui::Rect>,
    pub clip_flip_v: Option<egui::Rect>,
    pub clip_rot_cw: Option<egui::Rect>,
    pub clip_rot_ccw: Option<egui::Rect>,
    pub clip_save: Option<egui::Rect>,
    pub stamp_rows: Vec<egui::Rect>,
    pub stamp_deletes: Vec<egui::Rect>,
    pub select_all: Option<egui::Rect>,
    pub select_invert: Option<egui::Rect>,
    pub select_clear: Option<egui::Rect>,
    pub sv_square: Option<egui::Rect>,
    pub hue_bar: Option<egui::Rect>,
    pub rgb_fields: Vec<egui::Rect>,
    pub node_snaps: Vec<egui::Rect>,
    pub depth_minus: Option<egui::Rect>,
    pub depth_plus: Option<egui::Rect>,
    pub depth_field: Option<egui::Rect>,
    pub depth_apply: Option<egui::Rect>,
    pub depth_cancel: Option<egui::Rect>,
    pub hex_field: Option<egui::Rect>,
    pub palette_new: Option<egui::Rect>,
    pub palette_rename: Option<egui::Rect>,
    pub palette_delete: Option<egui::Rect>,
    pub palette_add: Option<egui::Rect>,
    pub palette_entries: Vec<egui::Rect>,
    pub palette_name_field: Option<egui::Rect>,
    pub palette_rename_ok: Option<egui::Rect>,
}

#[derive(Clone, PartialEq, Eq, Hash)]
enum IconKey {
    Builtin(u8),
    Custom(String, u64),
}

/// An icon uploaded to egui in two sizes (the small one avoids shimmering
/// when the icon is drawn tiny).
#[derive(Clone)]
struct IconTex {
    big: egui::TextureHandle,
    small: egui::TextureHandle,
    /// Width and height of the picture, for drawing it with the right shape.
    aspect: (f32, f32),
}

impl IconTex {
    fn id(&self, size: f32) -> egui::TextureId {
        if size <= 40.0 { self.small.id() } else { self.big.id() }
    }
}

/// The New Map dialog's fields.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NewMapForm {
    pub width: u32,
    pub height: u32,
    /// How many times the map can be zoomed into.
    pub depths: u8,
}

impl Default for NewMapForm {
    fn default() -> Self {
        let s = MapSpec::DEFAULT_NEW;
        Self { width: s.width, height: s.height, depths: s.max_depth }
    }
}

impl NewMapForm {
    pub fn spec(&self) -> MapSpec {
        MapSpec::new(self.width, self.height, self.depths)
    }
}

/// A region, route or node name waiting to be placed (see [`crate::labels`]).
struct NameLabel {
    text: String,
    anchor: egui::Pos2,
    align: Align2,
    size: f32,
    /// Lower is placed first: big regions, regions, nodes, routes.
    priority: u8,
}

/// The picture shown in the export dialog.
pub struct ExportPreview {
    pub key: String,
    pub size: (u32, u32),
    pub tex: egui::TextureHandle,
}

pub struct UiState {
    pub export_preview: Option<ExportPreview>,
    pub export_preview_error: Option<String>,
    /// Set by the dialog when the preview is out of date; the app renders it.
    pub export_preview_wanted: Option<String>,
    export_preview_done: Option<String>,
    /// Size, in pixels, the app renders the preview at (set from the free area).
    pub export_preview_max: u32,
    pub layout: UiLayout,
    pub show_grid: bool,
    /// Darken every other cell so single cells are easier to see.
    pub show_checker: bool,
    /// Opacity of the parent layer shown behind the layer being drawn.
    pub ghost_opacity: f32,
    pub show_tools: bool,
    /// The part of the window left for the map once the bars are in place;
    /// overlays and windows stay inside it.
    pub map_area: egui::Rect,
    /// A height menu is open and is using the left and right arrow keys.
    pub arrows_captured: bool,
    /// 2D editing or one of the 3D views.
    pub view_mode: ViewMode,
    /// Turn and height of the 3D views.
    pub view3d: crate::iso::View3d,
    /// The colour wheel and palettes window.
    pub show_colors: bool,
    /// The Regions window.
    pub show_regions: bool,
    /// Draw the regions over the map.
    pub show_zones: bool,
    /// The Routes window.
    pub show_routes: bool,
    /// Shape options replace the Colors sidebar while the Shape tool is chosen.
    pub show_shape: bool,
    /// Node editor in the right sidebar.
    pub show_node: bool,
    last_node_open: bool,
    /// Draw the routes over the map.
    pub show_route_lines: bool,
    /// The Export image window, with the options being edited.
    /// Unsaved work found at startup, waiting for a decision.
    pub recovery: Option<crate::autosave::Recovered>,
    pub export_dialog: Option<crate::export::ExportOptions>,
    /// Options of the last export, offered again next time.
    pub last_export: Option<crate::export::ExportOptions>,
    last_tool: ToolMode,
    /// Colours the map's cells use, refreshed when the map changes.
    used_colors: Vec<u8>,
    used_colors_key: Option<(u64, u64)>,
    /// Colour index being highlighted on the map: hovered, or clicked a moment ago.
    hl_hover: Option<u8>,
    hl_click: Option<(u8, f64)>,
    show_help: bool,
    help_filter: String,
    show_about: bool,
    /// A command waiting for the "unsaved changes" answer.
    confirm: Option<Command>,
    /// The welcome screen shown at launch.
    startup: bool,
    /// The New Map dialog, while it is open.
    new_map: Option<NewMapForm>,
    recent: Vec<RecentEntry>,
    ready: Vec<Command>,
    thumbs: Vec<egui::TextureHandle>,
    /// Toolbar icons, in the order of `TOOL_ICONS`.
    tool_icons: Vec<egui::TextureHandle>,
    thumbs_rgb: Option<[u8; 3]>,
    icon_cache: std::collections::HashMap<IconKey, IconTex>,
    /// Icon files available in the Custom Icons folder or the map.
    icon_names: Vec<String>,
    seen_icons_rev: u64,
    /// The tile editor window, when open.
    pub tile_ed: Option<crate::tile_editor::TileEditor>,
    custom_thumbs: Vec<(u8, egui::TextureHandle)>,
    custom_thumbs_key: Option<(u64, [u8; 3])>,
    tile_lib: Vec<String>,
    seen_tiles_rev: u64,
    /// Node whose name field should grab the keyboard when its popup opens.
    focus_node: Option<depthmap_core::NodeId>,
    /// Text typed in the Nodes list filter and the new-tag field.
    pub node_filter: String,
    pub tag_input: String,
    pub stamp_name: String,
    name_labels: Vec<NameLabel>,
    name_obstacles: Vec<egui::Rect>,
    /// Where each name was drawn in the last frame (for tests).
    pub placed_names: Vec<(String, egui::Rect)>,
    /// Regions whose subregions are folded away in the list (by id).
    pub zones_folded: std::collections::HashSet<u32>,
    /// Show only the regions at this nesting level (`None`: all levels).
    pub zone_level: Option<usize>,
    /// Multiplies the size of the names drawn on the map (the image export raises it).
    pub text_scale: f32,
    /// Multiplies the size of node icons (the image export sets it).
    pub icon_scale: f32,
    pub tags_collapsed: bool,
    pub export_presets: Vec<crate::export::Preset>,
    pub preset_name: String,
    /// Where export presets are saved (`None`: kept in memory only).
    pub presets_file: Option<std::path::PathBuf>,
    palettes: Palettes,
    /// The Map depth dialog: the depth being typed.
    depth_dialog: Option<u8>,
    /// Hue, saturation, brightness of the brush colour (kept so that greys
    /// do not lose their hue while you drag the brightness around).
    hsv: [f32; 3],
    hsv_rgb: [u8; 3],
    hex_text: String,
    tile_cache: std::collections::HashMap<(u8, [u8; 3]), egui::TextureHandle>,
    /// The palette name being edited.
    renaming: Option<String>,
    palette_note: String,
}

impl Default for UiState {
    fn default() -> Self {
        Self::new()
    }
}

impl UiState {
    pub fn new() -> Self {
        Self {
            layout: UiLayout::default(),
            show_grid: true,
            show_checker: false,
            ghost_opacity: 0.35,
            show_tools: true,
            map_area: egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(100_000.0, 100_000.0)),
            arrows_captured: false,
            view_mode: ViewMode::Edit,
            view3d: crate::iso::View3d::default(),
            show_colors: true,
            show_regions: false,
            show_zones: true,
            show_routes: false,
            show_shape: false,
            show_node: false,
            last_node_open: false,
            show_route_lines: true,
            recovery: None,
            export_dialog: None,
            last_export: None,
            last_tool: ToolMode::Paint,
            used_colors: Vec::new(),
            used_colors_key: None,
            hl_hover: None,
            hl_click: None,
            show_help: false,
            help_filter: String::new(),
            show_about: false,
            confirm: None,
            startup: false,
            new_map: None,
            recent: Vec::new(),
            ready: Vec::new(),
            thumbs: Vec::new(),
            tool_icons: Vec::new(),
            thumbs_rgb: None,
            icon_cache: Default::default(),
            icon_names: Vec::new(),
            seen_icons_rev: u64::MAX,
            tile_ed: None,
            custom_thumbs: Vec::new(),
            custom_thumbs_key: None,
            tile_lib: Vec::new(),
            seen_tiles_rev: u64::MAX,
            focus_node: None,
            node_filter: String::new(),
            tag_input: String::new(),
            stamp_name: String::new(),
            name_labels: Vec::new(),
            name_obstacles: Vec::new(),
            placed_names: Vec::new(),
            zones_folded: Default::default(),
            zone_level: None,
            text_scale: 1.0,
            export_preview: None,
            export_preview_error: None,
            export_preview_wanted: None,
            export_preview_done: None,
            export_preview_max: 480,
            icon_scale: 1.0,
            tags_collapsed: false,
            export_presets: Vec::new(),
            preset_name: String::new(),
            presets_file: None,
            palettes: Palettes::in_memory(),
            depth_dialog: None,
            hsv: [0.0, 0.0, 1.0],
            hsv_rgb: [255, 255, 255],
            hex_text: String::new(),
            tile_cache: Default::default(),
            renaming: None,
            palette_note: String::new(),
        }
    }

    /// Opens the Map depth dialog on the map's current depth.
    pub fn open_depth_dialog(&mut self, current: u8) {
        self.depth_dialog = Some(current);
    }

    pub fn depth_dialog(&self) -> Option<u8> {
        self.depth_dialog
    }

    pub fn palettes(&self) -> &Palettes {
        &self.palettes
    }

    pub fn palettes_mut(&mut self) -> &mut Palettes {
        &mut self.palettes
    }

    /// Uses these palettes (the app passes the ones stored on disk).
    pub fn set_palettes(&mut self, palettes: Palettes) {
        self.palettes = palettes;
        self.renaming = None;
    }

    /// The text in the hex colour field.
    pub fn hex_text(&self) -> &str {
        &self.hex_text
    }

    /// Hue, saturation and brightness shown on the wheel.
    pub fn hsv(&self) -> [f32; 3] {
        self.hsv
    }

    /// Follows the brush colour when something else changed it (a swatch, a
    /// palette entry), keeping the hue of greys.
    fn follow_brush(&mut self, rgb: [u8; 3]) {
        if self.hsv_rgb == rgb {
            return;
        }
        self.hsv_rgb = rgb;
        let [h, s, v] = wheel::rgb_to_hsv(rgb);
        self.hsv = [if s < 0.001 || v < 0.001 { self.hsv[0] } else { h }, s, v];
    }

    /// A texture tile in a colour, for palette entries.
    fn tile_texture(&mut self, ctx: &egui::Context, texture_id: u8, rgb: [u8; 3]) -> egui::TextureId {
        self.tile_cache
            .entry((texture_id, rgb))
            .or_insert_with(|| {
                ctx.load_texture(
                    format!("tile-{texture_id}-{:02x}{:02x}{:02x}", rgb[0], rgb[1], rgb[2]),
                    egui::ColorImage::from_rgba_unmultiplied([TILE, TILE], &texture::tinted_rgba(texture_id, rgb)),
                    TextureOptions::LINEAR,
                )
            })
            .id()
    }

    /// The picture for an icon, uploading it on first use. Imported icons
    /// that cannot be decoded (or are missing) show the "missing" icon.
    fn icon_tex(&mut self, ctx: &egui::Context, world: &World, icon: &Icon) -> IconTex {
        let (key, image) = match icon {
            Icon::Builtin(id) => (IconKey::Builtin(*id), None),
            Icon::Custom(name) => match world.custom_icon(name) {
                Some(c) => (IconKey::Custom(name.clone(), c.hash), Some(c)),
                None => (IconKey::Builtin(0), None),
            },
        };
        if let Some(t) = self.icon_cache.get(&key) {
            return t.clone();
        }
        let img = match (&key, image) {
            (IconKey::Custom(..), Some(c)) => {
                icons::decode_png(&c.png).unwrap_or_else(|_| icons::builtin_image(0))
            }
            (IconKey::Builtin(id), _) => icons::builtin_image(*id),
            _ => icons::builtin_image(0),
        };
        let upload = |name: String, img: &icons::Image| {
            ctx.load_texture(
                name,
                egui::ColorImage::from_rgba_unmultiplied([img.w, img.h], &img.rgba),
                TextureOptions::LINEAR,
            )
        };
        let tag = match &key {
            IconKey::Builtin(id) => format!("b{id}"),
            IconKey::Custom(n, h) => format!("{n}-{h}"),
        };
        let tex = IconTex {
            big: upload(format!("icon-{tag}"), &icons::downscale(&img, 128)),
            small: upload(format!("icon-{tag}-s"), &icons::downscale(&img, 32)),
            aspect: (img.w as f32, img.h as f32),
        };
        self.icon_cache.insert(key, tex.clone());
        tex
    }

    /// The picture for an icon file that is in the Custom Icons folder but
    /// not (yet) in the map, for the picker.
    fn icon_tex_from_file(&mut self, ctx: &egui::Context, dir: &std::path::Path, name: &str) -> IconTex {
        let key = IconKey::Custom(format!("file:{name}"), 0);
        if let Some(t) = self.icon_cache.get(&key) {
            return t.clone();
        }
        let img = std::fs::read(dir.join(name))
            .ok()
            .and_then(|b| icons::decode_png(&b).ok())
            .unwrap_or_else(|| icons::builtin_image(0));
        let upload = |tag: &str, img: &icons::Image| {
            ctx.load_texture(
                format!("icon-file-{name}{tag}"),
                egui::ColorImage::from_rgba_unmultiplied([img.w, img.h], &img.rgba),
                TextureOptions::LINEAR,
            )
        };
        let tex = IconTex {
            big: upload("", &icons::downscale(&img, 128)),
            small: upload("-s", &icons::downscale(&img, 32)),
            aspect: (img.w as f32, img.h as f32),
        };
        self.icon_cache.insert(key, tex.clone());
        tex
    }

    /// Re-reads which icon files exist when something may have changed.
    fn refresh_icon_names(&mut self, ed: &Editor) {
        if self.seen_icons_rev == ed.icons_revision {
            return;
        }
        self.seen_icons_rev = ed.icons_revision;
        let mut names = icons::list_custom(&ed.icons_dir);
        for (name, _) in ed.world.custom_icons() {
            if !names.contains(name) {
                names.push(name.clone());
            }
        }
        names.sort_by_key(|n| n.to_lowercase());
        self.icon_names = names;
    }

    /// Asks for a command to run. Commands that would throw away unsaved
    /// work first show a confirmation dialog.
    /// Quitting never asks: unsaved work is kept in a recovery file and
    /// offered back at the next start.
    pub fn request(&mut self, cmd: Command, modified: bool) {
        let destructive = matches!(
            cmd,
            Command::New | Command::Open | Command::OpenPath(_)
        );
        if destructive && modified {
            self.confirm = Some(cmd);
        } else {
            self.dispatch(cmd);
        }
    }

    /// Runs a command that needs no confirmation (any more). `New` only
    /// opens the dialog; the app never sees it.
    fn dispatch(&mut self, cmd: Command) {
        match cmd {
            Command::New => self.open_new_map(),
            cmd => self.ready.push(cmd),
        }
    }

    /// Opens the Export image window (with the last options, if any).
    pub fn open_export(&mut self, ed: &Editor) {
        let max = ed.spec().max_depth;
        let mut o = self
            .last_export
            .unwrap_or_else(|| crate::export::ExportOptions::new(ed.camera.depth));
        o.depth = o.depth.min(max);
        if !ed.spec().is_bounded() {
            o.area = crate::export::ExportArea::View;
        }
        self.export_dialog = Some(o);
    }

    /// Opens the New Map dialog with the default size.
    pub fn open_new_map(&mut self) {
        self.new_map = Some(NewMapForm::default());
    }

    pub fn new_map_open(&self) -> bool {
        self.new_map.is_some()
    }

    pub fn new_map_form(&self) -> Option<NewMapForm> {
        self.new_map
    }

    pub fn set_new_map_form(&mut self, form: NewMapForm) {
        if self.new_map.is_some() {
            self.new_map = Some(form);
        }
    }

    /// The app calls this once a map was created.
    pub fn close_new_map(&mut self) {
        self.new_map = None;
    }

    /// Commands the app should execute now.
    pub fn take_commands(&mut self) -> Vec<Command> {
        std::mem::take(&mut self.ready)
    }

    pub fn confirm_open(&self) -> bool {
        self.confirm.is_some()
    }

    /// Shows the welcome screen (continue last map / open / new).
    pub fn open_startup(&mut self) {
        self.startup = true;
    }

    pub fn close_startup(&mut self) {
        self.startup = false;
    }

    pub fn startup_open(&self) -> bool {
        self.startup
    }

    /// Replaces the recent-maps list (most recent first).
    pub fn set_recent(&mut self, paths: &[PathBuf]) {
        self.recent = paths
            .iter()
            .map(|p| RecentEntry { path: p.clone(), exists: p.is_file() })
            .collect();
    }

    pub fn recent(&self) -> &[RecentEntry] {
        &self.recent
    }

    /// Reads the saved export presets from `file` and keeps saving there.
    pub fn load_presets(&mut self, file: Option<std::path::PathBuf>) {
        self.export_presets = file
            .as_deref()
            .and_then(|f| std::fs::read_to_string(f).ok())
            .map(|t| crate::export::presets_from_text(&t))
            .unwrap_or_default();
        self.presets_file = file;
    }

    fn save_presets(&self) {
        let Some(file) = &self.presets_file else { return };
        if let Some(dir) = file.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(file, crate::export::presets_to_text(&self.export_presets));
    }

    /// Names of the regions labelled on the map in the last frame.
    pub fn zone_label_names(&self) -> Vec<String> {
        self.placed_names.iter().map(|l| l.0.clone()).collect()
    }

    /// Stores a rendered preview (or why there is none) for `key`.
    pub fn set_export_preview(&mut self, ctx: &egui::Context, key: String, result: Result<(u32, u32, Vec<u8>), String>) {
        self.export_preview_done = Some(key.clone());
        match result {
            Ok((w, h, rgba)) => {
                let image = egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &rgba);
                let tex = ctx.load_texture("export_preview", image, egui::TextureOptions::LINEAR);
                self.export_preview = Some(ExportPreview { key, size: (w, h), tex });
                self.export_preview_error = None;
            }
            Err(e) => {
                self.export_preview = None;
                self.export_preview_error = Some(e);
            }
        }
    }

    pub fn toggle_help(&mut self) {
        self.show_help = !self.show_help;
    }

    /// Thumbnails of the map's custom tiles (tinted, over a checker so
    /// transparency shows) and the tile library listing.
    /// The colour index currently flashed on the map, if any.
    pub fn highlighted_color(&self) -> Option<u8> {
        self.hl_hover.or(self.hl_click.map(|(c, _)| c))
    }

    fn refresh_custom_thumbs(&mut self, ctx: &egui::Context, ed: &Editor) {
        if self.seen_tiles_rev != ed.tiles_revision {
            self.seen_tiles_rev = ed.tiles_revision;
            self.tile_lib = depthmap_core::tile::list_library(&ed.tiles_dir);
        }
        let key = (ed.world.tiles_version(), ed.brush_rgb);
        if self.custom_thumbs_key == Some(key) {
            return;
        }
        self.custom_thumbs_key = Some(key);
        self.custom_thumbs = ed
            .world
            .tiles()
            .map(|(id, t)| {
                let mut px = t.art.tinted_over(ed.brush_rgb, [200, 196, 186]);
                if let Some(o) = &t.overhang {
                    // Hint that this tile has edge art: a tree-ish corner.
                    let e = o.tinted_over(ed.brush_rgb, [200, 196, 186]);
                    for y in 0..TILE / 3 {
                        for x in 0..TILE / 3 {
                            let i = (y * TILE + x) * 4;
                            px[i..i + 4].copy_from_slice(&e[(y * TILE + x + TILE * (TILE * 2 / 3)) * 4..][..4]);
                        }
                    }
                }
                let img = egui::ColorImage::from_rgba_unmultiplied([TILE, TILE], &px);
                (id, ctx.load_texture(format!("custom-tile-{id}"), img, TextureOptions::LINEAR))
            })
            .collect();
    }

    fn refresh_thumbs(&mut self, ctx: &egui::Context, rgb: [u8; 3]) {
        if self.thumbs_rgb == Some(rgb) && self.thumbs.len() == TEXTURE_COUNT as usize {
            return;
        }
        self.thumbs_rgb = Some(rgb);
        for id in 1..=TEXTURE_COUNT {
            let image = egui::ColorImage::from_rgba_unmultiplied(
                [TILE, TILE],
                &texture::tinted_rgba(id, rgb),
            );
            match self.thumbs.get_mut(id as usize - 1) {
                Some(handle) => handle.set(image, TextureOptions::LINEAR),
                None => self.thumbs.push(ctx.load_texture(
                    format!("texture-{id}"),
                    image,
                    TextureOptions::LINEAR,
                )),
            }
        }
    }
}

pub fn setup_style(ctx: &egui::Context) {
    let mut style = (*ctx.global_style()).clone();
    let fill = style.visuals.window_fill;
    style.visuals.window_fill = Color32::from_rgba_unmultiplied(fill.r(), fill.g(), fill.b(), 238);
    style.visuals.window_shadow = egui::Shadow {
        offset: [0, 2],
        blur: 12,
        spread: 0,
        color: Color32::from_black_alpha(90),
    };
    style.spacing.item_spacing = vec2(6.0, 6.0);
    style.visuals.indent_has_left_vline = false;
    ctx.set_global_style(style);
}

/// Draws the whole interface for one frame.
pub fn draw(ui: &mut egui::Ui, ed: &mut Editor, st: &mut UiState) {
    let ctx = &ui.ctx().clone();
    st.layout.tool_buttons.clear();
    st.layout.view_buttons.clear();
    st.layout.place_node = None;
    st.arrows_captured = false;
    menu_bar(ui, ed, st);
    header_bar(ui, ed, st);
    status_bar(ui, ed, st);
    // Regions and Routes take over the right sidebar while their tool is in use.
    if ed.tool != st.last_tool {
        st.last_tool = ed.tool;
        st.show_regions = ed.tool == ToolMode::Zone;
        st.show_routes = ed.tool == ToolMode::Route;
        st.show_shape = ed.tool == ToolMode::Shape;
        st.show_node = ed.tool == ToolMode::Node;
    }
    let node_open = ed.open_node_id().is_some();
    if node_open != st.last_node_open {
        st.last_node_open = node_open;
        st.show_node = node_open || ed.tool == ToolMode::Node;
    }
    if st.show_regions && st.show_routes {
        st.show_routes = false;
    }
    // The welcome page takes the whole area; the sidebars come back with the map.
    let welcome = st.startup && st.new_map.is_none();
    // The export page also takes over: the picture in the middle, its settings on the right.
    let exporting = st.export_dialog.is_some() && !welcome;
    if st.show_tools && !welcome && !exporting {
        tools_panel(ui, ed, st);
    }
    if exporting {
        export_panel(ui, ed, st);
    } else if !welcome {
        side_panel(ui, ed, st);
    }
    st.map_area = ui.available_rect_before_wrap();
    {
        let ppp = ctx.pixels_per_point() as f64;
        let screen = ctx.content_rect();
        let m = st.map_area;
        ed.set_insets((
            (m.left() - screen.left()) as f64 * ppp,
            (m.top() - screen.top()) as f64 * ppp,
            (screen.right() - m.right()) as f64 * ppp,
            (screen.bottom() - m.bottom()) as f64 * ppp,
        ));
    }
    // Dialogs that ask for something block the Enter shortcut of the welcome screen.
    let modal = st.new_map.is_some() || st.confirm.is_some();
    st.name_labels.clear();
    st.name_obstacles.clear();
    if !st.view_mode.is_3d() && !exporting {
        zones_layer(ctx, ed, st);
        routes_layer(ctx, ed, st);
        highlight_layer(ctx, ed, st);
        selection_layer(ctx, ed, st.map_area);
        measure_layer(ctx, ed, st.map_area);
        nodes_layer(ctx, ed, st);
        names_layer(ctx, st);
    }
    if exporting {
        export_preview_page(ctx, st);
    }
    dialogs(ctx, ed, st);
    startup_window(ctx, st, modal);
    new_map_window(ctx, st);
    depth_window(ctx, ed, st);
    crate::tile_editor::window(ctx, ed, &mut st.tile_ed, st.map_area);
}

fn menu_bar(root: &mut egui::Ui, ed: &mut Editor, st: &mut UiState) {
    egui::Panel::top("menu_bar").show(root, |ui| {
        egui::MenuBar::new().ui(ui, |ui| {
            ui.menu_button("File", |ui| {
                if item(ui, "New", "Ctrl+N") {
                    st.request(Command::New, ed.modified());
                }
                if item(ui, "Open...", "Ctrl+O") {
                    st.request(Command::Open, ed.modified());
                }
                ui.menu_button("Open recent", |ui| {
                    if st.recent.is_empty() {
                        ui.add_enabled(false, egui::Button::new("No recent maps"));
                    }
                    for entry in st.recent.clone().iter().take(8) {
                        let button = ui
                            .add_enabled(entry.exists, egui::Button::new(entry.name()))
                            .on_hover_text(entry.path.display().to_string());
                        if button.clicked() {
                            st.request(Command::OpenPath(entry.path.clone()), ed.modified());
                            ui.close();
                        }
                    }
                });
                ui.separator();
                if item(ui, "Save", "Ctrl+S") {
                    if !ed.save() {
                        st.request(Command::SaveAs, ed.modified());
                    }
                }
                if item(ui, "Save As...", "Ctrl+Shift+S") {
                    st.request(Command::SaveAs, ed.modified());
                }
                ui.separator();
                if item(ui, "Export image...", "Ctrl+E") {
                    st.open_export(ed);
                }
                if item(ui, "Import PNG icons...", "") {
                    st.request(Command::ImportIcons, false);
                }
                ui.separator();
                if item(ui, "Quit", "") {
                    st.request(Command::Quit, ed.modified());
                }
            });
            ui.menu_button("Edit", |ui| {
                ui.add_enabled_ui(ed.history.can_undo(), |ui| {
                    if item(ui, "Undo", "Ctrl+Z") {
                        ed.undo();
                    }
                });
                ui.add_enabled_ui(ed.history.can_redo(), |ui| {
                    if item(ui, "Redo", "Ctrl+Y") {
                        ed.redo();
                    }
                });
                ui.separator();
                if item(ui, "Map depth...", "") {
                    st.open_depth_dialog(ed.spec().max_depth);
                }
                ui.separator();
                if item(ui, "Select all", "Ctrl+A") {
                    ed.select_all();
                }
                if item(ui, "Invert selection", "Ctrl+I") {
                    ed.invert_selection();
                }
                ui.add_enabled_ui(ed.has_selection(), |ui| {
                    if item(ui, "Deselect", "Ctrl+D / Esc") {
                        ed.clear_selection();
                    }
                });
            });
            ui.menu_button("View", |ui| {
                ui.checkbox(&mut st.show_grid, "Show grid");
                ui.checkbox(&mut st.show_checker, "Checker overlay (darken every other cell)");
                ui.checkbox(&mut ed.show_nodes, "Show nodes");
                ui.checkbox(&mut st.show_zones, "Show regions on the map");
                ui.checkbox(&mut st.show_route_lines, "Show routes on the map");
                ui.separator();
                if item(ui, "Zoom in", "") {
                    ed.zoom_centre(2.0);
                }
                if item(ui, "Zoom out", "") {
                    ed.zoom_centre(0.5);
                }
                if item(ui, "Reset zoom", "") {
                    ed.reset_zoom();
                }
                if item(ui, "Reset view", "") {
                    ed.reset_view();
                }
                ui.separator();
                ui.label("Parent layer opacity");
                ui.add(
                    egui::Slider::new(&mut st.ghost_opacity, 0.0..=1.0)
                        .custom_formatter(|v, _| format!("{:.0}%", v * 100.0)),
                )
                .on_hover_text("Opacity of the layer behind the one you are drawing on");
                ui.separator();
                ui.checkbox(&mut st.show_tools, "Tools sidebar");
                ui.checkbox(&mut st.show_colors, "Colors sidebar");
            });
            let mode = ui.menu_button("Mode", |ui| {
                for mode in ViewMode::ALL {
                    let tip = match mode {
                        ViewMode::Edit => "The flat map you draw on (V cycles the views)",
                        ViewMode::Isometric => "See the map as a 3D heightfield from an angle (view only)",
                        ViewMode::TopDown => "See the map from above with relief shading (view only)",
                    };
                    let r = ui.selectable_label(st.view_mode == mode, mode.name()).on_hover_text(tip);
                    st.layout.view_buttons.push(r.rect);
                    if r.clicked() {
                        st.view_mode = mode;
                        ui.close();
                    }
                }
            });
            st.layout.mode_menu = Some(mode.response.rect);
            ui.menu_button("Help", |ui| {
                if item(ui, "Keyboard shortcuts", "F1") {
                    st.show_help = true;
                }
                if item(ui, "About", "") {
                    st.show_about = true;
                }
            });
        });
    });
}

/// A height editor (-255 to 255) for a right-click menu: arrow buttons step
/// by 1 or 10 (the left and right arrow keys do too while it is open); true
/// when the value changed.
fn height_menu(ui: &mut egui::Ui, st: &mut UiState, title: &str, h: &mut i16) -> bool {
    use depthmap_core::world::{MAX_HEIGHT, MIN_HEIGHT};
    ui.label(RichText::new(title).strong());
    let before = *h;
    // The arrow keys belong to this menu while it is open (not the camera).
    st.arrows_captured = true;
    let mut step = 0i16;
    ui.input_mut(|i| {
        let big = i.modifiers.shift;
        for (key, dir) in [(egui::Key::ArrowLeft, -1), (egui::Key::ArrowRight, 1)] {
            if i.consume_key(egui::Modifiers::NONE, key) || i.consume_key(egui::Modifiers::SHIFT, key) {
                step += dir * if big { 10 } else { 1 };
            }
        }
    });
    ui.horizontal(|ui| {
        for (label, d, tip) in [("<<", -10, "Down by 10"), ("<", -1, "Down by 1 (left arrow key)")] {
            if ui.button(label).on_hover_text(tip).clicked() {
                step += d;
            }
        }
        ui.add(egui::DragValue::new(h).range(MIN_HEIGHT..=MAX_HEIGHT).speed(0.5));
        for (label, d, tip) in [(">", 1, "Up by 1 (right arrow key)"), (">>", 10, "Up by 10")] {
            if ui.button(label).on_hover_text(tip).clicked() {
                step += d;
            }
        }
    });
    *h = (*h + step).clamp(MIN_HEIGHT, MAX_HEIGHT);
    ui.add(egui::Slider::new(h, MIN_HEIGHT..=MAX_HEIGHT).show_value(false));
    ui.horizontal(|ui| {
        for v in [-255i16, -50, 0, 10, 50, 255] {
            if ui.small_button(v.to_string()).clicked() {
                *h = v;
            }
        }
    });
    *h != before
}

/// The row under the menu, only in the 3D modes: turn and height controls.
fn header_bar(root: &mut egui::Ui, _ed: &mut Editor, st: &mut UiState) {
    if !st.view_mode.is_3d() {
        return;
    }
    egui::Panel::top("header").show(root, |ui| {
        ui.horizontal_wrapped(|ui| {
            {
                if st.view_mode == ViewMode::Isometric {
                    if ui.small_button("<").on_hover_text("Turn the map left ( , )").clicked() {
                        st.view3d.yaw -= std::f32::consts::FRAC_PI_4;
                    }
                    if ui.small_button(">").on_hover_text("Turn the map right ( . )").clicked() {
                        st.view3d.yaw += std::f32::consts::FRAC_PI_4;
                    }
                }
                ui.add(
                    egui::Slider::new(&mut st.view3d.height_cells, 0.0..=crate::iso::MAX_HEIGHT_CELLS)
                        .text("height")
                        .max_decimals(0),
                )
                .on_hover_text("How tall the highest tile is, in cells. Set tile and colour heights with a right click in the palettes.");
            }
        });
    });
}

/// The strip at the bottom: cell under the mouse, last message, file name.
fn status_bar(root: &mut egui::Ui, ed: &mut Editor, st: &mut UiState) {
    egui::Panel::bottom("status").show(root, |ui| {
        ui.horizontal(|ui| {
            let out = ui.small_button("-").on_hover_text("Zoom out");
            st.layout.zoom_out = Some(out.rect);
            if out.clicked() {
                ed.zoom_centre(0.5);
            }
            let reset = ui.small_button(ed.zoom_label()).on_hover_text("Reset zoom");
            st.layout.zoom_reset = Some(reset.rect);
            if reset.clicked() {
                ed.reset_zoom();
            }
            let zin = ui.small_button("+").on_hover_text("Zoom in");
            st.layout.zoom_in = Some(zin.rect);
            if zin.clicked() {
                ed.zoom_centre(2.0);
            }
            ui.separator();
            let up = ui
                .add_enabled(ed.camera.depth > 0, egui::Button::new("Up").small())
                .on_hover_text("Back to the parent layer");
            st.layout.depth_up = Some(up.rect);
            if up.clicked() {
                ed.jump_depth(-1);
            }
            ui.label(format!("depth {} / {}", ed.camera.depth, ed.spec().max_depth))
                .on_hover_text(format!("Strokes snap to cells of {}", snap_label(ed.camera.depth)));
            let down = ui
                .add_enabled(ed.camera.depth < ed.spec().max_depth, egui::Button::new("Down").small())
                .on_hover_text("Into the next, finer layer");
            st.layout.depth_down = Some(down.rect);
            if down.clicked() {
                ed.jump_depth(1);
            }
            let whole = ui.small_button("Whole map").on_hover_text("Fit the whole map in the window");
            if whole.clicked() {
                ed.reset_view();
            }
            ui.separator();
            if let (false, Some(info)) = (st.view_mode.is_3d(), ed.hover_info()) {
                let mut text = RichText::new(info.text()).monospace();
                if !info.inside {
                    text = text.weak();
                }
                ui.label(text).on_hover_text(
                    "Cell under the mouse at the depth you are drawing on,\nand the parent cell (one depth up) it belongs to",
                );
                ui.separator();
            }
            if !ed.status.is_empty() {
                ui.label(RichText::new(&ed.status).weak());
            }
        });
    });
}

/// A menu entry with an optional shortcut hint; closes the menu when clicked.
fn item(ui: &mut egui::Ui, label: &str, shortcut: &str) -> bool {
    let mut button = egui::Button::new(label);
    if !shortcut.is_empty() {
        button = button.shortcut_text(shortcut);
    }
    let clicked = ui.add(button).clicked();
    if clicked {
        ui.close();
    }
    clicked
}

fn tex_name(ed: &Editor, id: u8) -> String {
    match ed.world.tile(id) {
        Some(t) => t.name.clone(),
        None => texture::name(id).to_string(),
    }
}

/// "New tile", "Edit", and the library of tiles saved on this computer.
fn tiles_section(ui: &mut egui::Ui, ed: &mut Editor, st: &mut UiState) {
    ui.horizontal(|ui| {
        let new = ui.button("+ New tile").on_hover_text("Draw your own tile (and forests with tree edges)");
        st.layout.tile_new = Some(new.rect);
        if new.clicked() {
            st.tile_ed = Some(crate::tile_editor::TileEditor::new_tile(ed));
        }
        st.layout.tile_edit = None;
        if let Some(t) = ed.world.tile(ed.texture).cloned() {
            let edit = ui.button("Edit");
            st.layout.tile_edit = Some(edit.rect);
            if edit.clicked() {
                st.tile_ed = Some(crate::tile_editor::TileEditor::from_tile(t, Some(ed.texture)));
            }
            if ui.button("Remove").on_hover_text("Removes the tile from this map (cells using it turn invisible)").clicked() {
                ed.remove_tile(ed.texture);
            }
        }
    });
    if !st.tile_lib.is_empty() {
        egui::CollapsingHeader::new("Tile library").show(ui, |ui| {
            let names = st.tile_lib.clone();
            for n in names {
                if ui.small_button(&n).on_hover_text("Add to this map").clicked() {
                    if let Err(e) = ed.use_library_tile(&n) {
                        ed.status = e;
                    }
                }
            }
        });
    }
}

/// Toolbar icons (white on transparent, tinted when drawn), by tool label.
const TOOL_ICONS: [(&str, &[u8]); 9] = [
    ("Brush", include_bytes!("../assets/tools/brush.png")),
    ("Bucket", include_bytes!("../assets/tools/bucket.png")),
    ("Select", include_bytes!("../assets/tools/select.png")),
    ("Shape", include_bytes!("../assets/tools/shape.png")),
    ("Pick", include_bytes!("../assets/tools/pick.png")),
    ("Measure", include_bytes!("../assets/tools/measure.png")),
    ("Region", include_bytes!("../assets/tools/region.png")),
    ("Route", include_bytes!("../assets/tools/route.png")),
    ("Nodes", include_bytes!("../assets/tools/node.png")),
];

impl UiState {
    fn load_tool_icons(&mut self, ctx: &egui::Context) {
        if !self.tool_icons.is_empty() {
            return;
        }
        for (name, bytes) in TOOL_ICONS {
            let img = icons::decode_png(bytes).expect("built-in toolbar icon");
            self.tool_icons.push(ctx.load_texture(
                format!("tool-{name}"),
                egui::ColorImage::from_rgba_unmultiplied([img.w, img.h], &img.rgba),
                TextureOptions::LINEAR,
            ));
        }
    }
}

/// The vertical toolbar on the left: one button per tool.
fn tools_panel(root: &mut egui::Ui, ed: &mut Editor, st: &mut UiState) {
    // (tool, label, tooltip). A `None` tool is a divider.
    const TOOLS: [Option<(ToolMode, &str, &str)>; 10] = [
        Some((ToolMode::Paint, "Brush", "Brush (B): paint with the left mouse button")),
        Some((ToolMode::Fill, "Bucket", "Bucket (F): fill the connected area of identical cells. Shift erases it.")),
        Some((ToolMode::Select, "Select", "Select (S): painting is limited to the selected cells")),
        Some((ToolMode::Shape, "Shape", "Shape (H): drag out lines, rectangles and more. Choose the shape and its fill on the right.")),
        Some((ToolMode::Pick, "Pick", "Pick (C): click a cell to copy its tile and colour")),
        Some((ToolMode::Measure, "Measure", "Measure (M): click points to measure distances in cells")),
        None,
        Some((ToolMode::Zone, "Region", "Region (R): mark out named places with a lasso or by clicking tiles")),
        Some((ToolMode::Route, "Route", "Route (T): click two nodes to connect them, then click the map to bend the route")),
        Some((ToolMode::Node, "Nodes", "Nodes (N): click the map to place a node, click a node to edit it")),
    ];
    st.load_tool_icons(&root.ctx().clone());
    st.layout.select_kinds.clear();
    st.layout.select_all = None;
    st.layout.select_invert = None;
    st.layout.select_clear = None;
    egui::Panel::left("tools")
        .resizable(false)
        .exact_size(52.0)
        .show(root, |ui| {
            ui.add_enabled_ui(!st.view_mode.is_3d(), |ui| {
                ui.vertical_centered(|ui| {
                    ui.add_space(4.0);
                    for entry in TOOLS {
                        let Some((tool, label, tip)) = entry else {
                            ui.separator();
                            continue;
                        };
                        let (rect, resp) = ui.allocate_exact_size(vec2(40.0, 40.0), Sense::click());
                        st.layout.tool_buttons.push(rect);
                        if ed.tool == tool {
                            ui.painter().rect_filled(rect, 6.0, ui.visuals().selection.bg_fill);
                        } else if resp.hovered() {
                            ui.painter().rect_filled(rect, 6.0, Color32::from_white_alpha(25));
                        }
                        if let Some(i) = TOOL_ICONS.iter().position(|(n, _)| *n == label) {
                            let tint = if ed.tool == tool || resp.hovered() {
                                Color32::WHITE
                            } else {
                                ui.visuals().text_color()
                            };
                            ui.painter().image(
                                st.tool_icons[i].id(),
                                rect.shrink(7.0),
                                egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                                tint,
                            );
                        }
                        if resp.on_hover_text(tip).clicked() {
                            ed.tool = tool;
                        }
                    }
                });
            });
        });
}

/// Options of the chosen tool, at the top of the Colors sidebar: the brush,
/// or the selection and measuring controls.
fn tool_options(ui: &mut egui::Ui, ed: &mut Editor, st: &mut UiState) {
    st.layout.brush_styles.clear();
    st.layout.eraser_toggle = None;
    if ed.brush_style == crate::editor::BrushStyle::PaletteMix {
        ed.brush_mix = st.palettes.current().entries.iter().map(|e| (e.rgb, e.texture)).collect();
    }
    let top = ui.cursor().min.y;
    if ed.tool == ToolMode::Paint {
        let mut half = ed.brush_half;
        ui.horizontal(|ui| {
            ui.label("Size");
            ui.add(
                egui::Slider::new(&mut half, 0..=16)
                    .custom_formatter(|v, _| format!("{0}x{0}", 2 * v as i64 + 1)),
            );
        });
        ed.brush_half = half;
        ui.horizontal_wrapped(|ui| {
            for style in crate::editor::BrushStyle::ALL {
                let r = ui.selectable_label(ed.brush_style == style, style.name()).on_hover_text(style.tip());
                st.layout.brush_styles.push(r.rect);
                if r.clicked() {
                    ed.brush_style = style;
                }
            }
        });
        let eraser = ui
            .checkbox(&mut ed.eraser, "Eraser  (E, or hold Shift)")
            .on_hover_text("Brush and shapes remove cells instead of painting");
        st.layout.eraser_toggle = Some(eraser.rect);
    }
    tool_section(ui, ed, st);
    if ui.cursor().min.y > top {
        ui.separator();
    }
}

/// The Shape tool's options: which shape, and how it is filled.
fn shape_panel(ui: &mut egui::Ui, ed: &mut Editor, st: &mut UiState) {
    st.layout.shapes.clear();
    st.layout.fills.clear();
    st.layout.border_toggle = None;
    let mut open = true;
    sidebar_title(ui, "Back to colors", &mut open);
    ui.label(RichText::new("Shape").strong());
    ui.horizontal_wrapped(|ui| {
        for shape in Shape::ALL {
            let r = ui.selectable_value(&mut ed.shape, shape, shape.name());
            st.layout.shapes.push(r.rect);
        }
    });
    ui.separator();
    ui.label(RichText::new("Fill").strong());
    ui.horizontal_wrapped(|ui| {
        for fill in Fill::ALL {
            let r = ui.selectable_value(&mut ed.fill, fill, fill.name());
            st.layout.fills.push(r.rect);
        }
    });
    let border = ui
        .add_enabled(
            ed.fill != Fill::Outline && ed.shape != Shape::Line,
            egui::Checkbox::new(&mut ed.border, "Solid border around the fill"),
        )
        .on_hover_text("Brush size sets the border / outline thickness");
    st.layout.border_toggle = Some(border.rect);
    ui.separator();
    let eraser = ui
        .checkbox(&mut ed.eraser, "Eraser  (E, or hold Shift)")
        .on_hover_text("Shapes remove cells instead of painting");
    st.layout.eraser_toggle = Some(eraser.rect);
    if !open {
        st.show_shape = false;
    }
}

/// The tile library (textures and custom tiles) at the top of the Colors sidebar.
fn tiles_panel(ui: &mut egui::Ui, ed: &mut Editor, st: &mut UiState) {
    const COLUMNS: usize = 5;
    const THUMB: f32 = 44.0;
            egui::CollapsingHeader::new(RichText::new("Tiles").strong()).default_open(true).show_unindented(ui, |ui| {
            egui::Grid::new("texture_grid")
                .spacing([6.0, 6.0])
                .show(ui, |ui| {
                    let ids: Vec<u8> = (1..=TEXTURE_COUNT)
                        .chain(ed.world.tiles().map(|(i, _)| i))
                        .collect();
                    for (n, &id) in ids.iter().enumerate() {
                        let (rect, resp) =
                            ui.allocate_exact_size(vec2(THUMB, THUMB), Sense::click());
                        let selected = ed.texture == id;
                        st.layout.textures.push(rect);
                        let thumb = if id <= TEXTURE_COUNT {
                            Some(st.thumbs[id as usize - 1].id())
                        } else {
                            st.custom_thumbs.iter().find(|(i, _)| *i == id).map(|(_, h)| h.id())
                        };
                        if let Some(thumb) = thumb {
                          ui.painter().image(
                            thumb,
                            rect,
                            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                            Color32::WHITE,
                          );
                        }
                        let stroke = if selected {
                            Stroke::new(2.5, ui.visuals().selection.stroke.color)
                        } else if resp.hovered() {
                            Stroke::new(1.5, ui.visuals().widgets.hovered.fg_stroke.color)
                        } else {
                            Stroke::new(1.0, ui.visuals().widgets.noninteractive.bg_stroke.color)
                        };
                        ui.painter()
                            .rect_stroke(rect, 3.0, stroke, egui::StrokeKind::Inside);
                        let tip = format!("{}  (height {})\nRight click to set its height", tex_name(ed, id), ed.world.tile_height(id));
                        let resp = resp.on_hover_text(tip);
                        resp.context_menu(|ui| {
                            let mut h = ed.world.tile_height(id);
                            if height_menu(ui, st, &format!("Height of {}", tex_name(ed, id)), &mut h) {
                                ed.world.set_tile_height(id, h);
                            }
                        });
                        if resp.clicked() {
                            ed.set_texture(id);
                        }
                        if (n + 1) % COLUMNS == 0 {
                            ui.end_row();
                        }
                    }
                });
            ui.label(RichText::new(tex_name(ed, ed.texture)).strong());
            tiles_section(ui, ed, st);
            });
    ui.separator();
}

/// Cell size of a depth relative to a depth-0 cell, e.g. `1/16 cell`.
pub fn snap_label(depth: u8) -> String {
    let n = (depth_subdiv() as u128).pow(depth as u32);
    if depth == 0 { "1 cell".to_string() } else { format!("1/{n} cell") }
}

fn depth_subdiv() -> i64 {
    depthmap_core::SUBDIV
}

/// The welcome page: the whole area below the menu, until a map is chosen.
fn startup_window(ctx: &egui::Context, st: &mut UiState, modal: bool) {
    st.layout.startup_continue = None;
    st.layout.startup_open = None;
    st.layout.startup_new = None;
    st.layout.startup_shortcuts = None;
    st.layout.startup_recent.clear();
    // The New Map dialog takes over; the welcome page returns if it is cancelled.
    if !st.startup || st.new_map.is_some() {
        return;
    }
    let recent = st.recent.clone();
    let last = recent.iter().find(|e| e.exists).cloned();
    let enter = !modal && ctx.input(|i| i.key_pressed(egui::Key::Enter));
    let mut chosen: Option<Command> = None;
    let mut show_help = false;
    let area = st.map_area;
    let fill = ctx.global_style().visuals.panel_fill;

    egui::Area::new(egui::Id::unique("welcome_page"))
        .order(egui::Order::Background)
        .fixed_pos(area.min)
        .constrain(false)
        .show(ctx, |ui| {
            ui.set_clip_rect(area);
            egui::Frame::NONE.fill(fill).show(ui, |ui| {
                ui.set_min_size(area.size());
                ui.set_max_size(area.size());
                let width = 760.0f32.min(area.width() - 48.0).max(320.0);
                let side = ((area.width() - width) / 2.0).max(0.0);
                ui.add_space((area.height() * 0.12).min(90.0));
                ui.horizontal(|ui| {
                    ui.add_space(side);
                    ui.vertical(|ui| {
                        ui.set_width(width);
                        ui.label(RichText::new("depthmap").size(44.0).strong());
                        ui.label(
                            RichText::new(format!(
                                "Draw a map, then zoom \u{d7}{} into any cell and keep drawing.",
                                depthmap_core::SUBDIV
                            ))
                            .size(16.0)
                            .weak(),
                        );
                        ui.add_space(22.0);
                        let columns = width >= 560.0;
                        ui.horizontal_top(|ui| {
                            let left = if columns { 300.0 } else { width };
                            ui.vertical(|ui| {
                                ui.set_width(left);
                                ui.label(RichText::new("Start").strong().size(18.0));
                                ui.add_space(4.0);
                                if let Some(entry) = &last {
                                    let button = egui::Button::new(
                                        RichText::new(format!("Continue with  {}", entry.name())).size(15.0).strong(),
                                    )
                                    .fill(ui.visuals().selection.bg_fill)
                                    .truncate();
                                    let resp = ui.add_sized([left, 48.0], button);
                                    st.layout.startup_continue = Some(resp.rect);
                                    ui.label(RichText::new(entry.folder()).weak().small());
                                    if resp.clicked() || enter {
                                        chosen = Some(Command::OpenPath(entry.path.clone()));
                                    }
                                    ui.add_space(6.0);
                                }
                                let new = ui.add_sized([left, 36.0], egui::Button::new(RichText::new("New map").size(15.0)));
                                st.layout.startup_new = Some(new.rect);
                                if new.clicked() {
                                    chosen = Some(Command::New);
                                }
                                let open = ui.add_sized([left, 36.0], egui::Button::new(RichText::new("Open map...").size(15.0)));
                                st.layout.startup_open = Some(open.rect);
                                if open.clicked() {
                                    chosen = Some(Command::Open);
                                }
                                ui.add_space(10.0);
                                let keys = ui.add(egui::Button::new("Keyboard shortcuts").frame(false));
                                st.layout.startup_shortcuts = Some(keys.rect);
                                show_help = keys.clicked();
                            });
                            if columns {
                                ui.add_space(30.0);
                            }
                            ui.vertical(|ui| {
                                ui.label(RichText::new("Recent maps").strong().size(18.0));
                                ui.add_space(4.0);
                                for entry in recent.iter().take(8) {
                                    let text = if entry.exists {
                                        format!("{}    {}", entry.name(), entry.folder())
                                    } else {
                                        format!("{}    (file not found)", entry.name())
                                    };
                                    let resp = ui.add_enabled(
                                        entry.exists,
                                        egui::Button::new(text).frame(false).min_size(vec2(ui.available_width().min(width - 330.0).max(200.0), 24.0)),
                                    );
                                    st.layout.startup_recent.push(resp.rect);
                                    if resp.clicked() {
                                        chosen = Some(Command::OpenPath(entry.path.clone()));
                                    }
                                }
                            });
                        });
                    });
                });
            });
        });

    if show_help {
        st.show_help = true;
    }
    if let Some(cmd) = chosen {
        st.dispatch(cmd);
    }
}

/// Every keyboard and mouse shortcut, by section (the Help window lists them).
pub const SHORTCUTS: &[(&str, &[(&str, &str)])] = &[
    (
        "Files",
        &[
            ("Ctrl+N", "New map"),
            ("Ctrl+O", "Open a map"),
            ("Ctrl+S", "Save"),
            ("Ctrl+Shift+S", "Save as"),
            ("Ctrl+E", "Export image"),
        ],
    ),
    (
        "Tools",
        &[
            ("B", "Brush"),
            ("F", "Bucket (fill a connected area; Shift erases it)"),
            ("S", "Select"),
            ("H", "Shapes"),
            ("C", "Pick a colour and tile from the map"),
            ("M", "Measure"),
            ("R", "Regions"),
            ("T", "Routes"),
            ("N", "Nodes"),
            ("E", "Toggle the eraser"),
            ("1 - 9, 0", "Pick a texture"),
            ("[   ]", "Smaller / larger brush"),
            ("P", "Show or hide the Colors sidebar"),
        ],
    ),
    (
        "Editing",
        &[
            ("Ctrl+Z", "Undo"),
            ("Ctrl+Y / Ctrl+Shift+Z", "Redo"),
            ("Esc", "Back out: placing, node panel, shape, lasso, paste, then the selection"),
            ("Delete", "Delete the node whose panel is open"),
        ],
    ),
    (
        "Selection and clipboard",
        &[
            ("Ctrl+A", "Select all"),
            ("Ctrl+D", "Deselect"),
            ("Ctrl+I", "Invert the selection"),
            ("Ctrl+C", "Copy the selected cells"),
            ("Ctrl+X", "Cut the selected cells"),
            ("Ctrl+V", "Paste: a preview follows the mouse, click to place"),
            ("X / Y (while pasting)", "Flip the copy left-right / top-bottom"),
            ("R / Shift+R (while pasting)", "Turn the copy clockwise / counter-clockwise"),
            ("Esc (while pasting)", "Stop pasting"),
        ],
    ),
    (
        "View",
        &[
            ("V", "Cycle 2D, Isometric and Top-down"),
            (",   .", "Turn the isometric view left / right"),
            ("Arrow keys", "Pan"),
            ("Mouse wheel", "Zoom (deeper zoom is a finer layer)"),
            ("Middle mouse / Space + drag", "Pan"),
            ("F1", "This list"),
        ],
    ),
    (
        "Mouse",
        &[
            ("Left button", "Use the tool: paint, select, place, pick..."),
            ("Right button (drag)", "Draw the chosen shape and fill (Select tool: invert the selection)"),
            ("Shift + left button", "Erase instead"),
            ("Click a node", "Open it; drag to move it"),
            ("Right click a folder or route", "Rename it"),
            ("Right click a palette tile or colour", "Set its height for the 3D views"),
        ],
    ),
];

/// Brush / Fill / Select buttons and the selection controls.
fn tool_section(ui: &mut egui::Ui, ed: &mut Editor, st: &mut UiState) {
    match ed.tool {
        ToolMode::Fill | ToolMode::Pick => {}
        ToolMode::Select => {
            ui.horizontal_wrapped(|ui| {
                for kind in SelectKind::ALL {
                    let r = ui.selectable_label(ed.select_kind == kind, kind.name()).on_hover_text(kind.hint());
                    st.layout.select_kinds.push(r.rect);
                    if r.clicked() {
                        ed.select_kind = kind;
                    }
                }
            });
            ui.horizontal(|ui| {
                let all = ui.small_button("All").on_hover_text("Select everything (Ctrl+A)");
                st.layout.select_all = Some(all.rect);
                if all.clicked() {
                    ed.select_all();
                }
                let inv = ui.small_button("Invert").on_hover_text("Select what is not selected (right click, Ctrl+I)");
                st.layout.select_invert = Some(inv.rect);
                if inv.clicked() {
                    ed.invert_selection();
                }
                let clear = ui.add_enabled(ed.has_selection(), egui::Button::new("Clear").small());
                st.layout.select_clear = Some(clear.rect);
                if clear.on_hover_text("Drop the selection (Esc, Ctrl+D)").clicked() {
                    ed.clear_selection();
                }
            });
            clipboard_section(ui, ed, st);
        }
        ToolMode::Zone => {}
        ToolMode::Route => {
            if ed.route_start.is_some() {
                ui.label(RichText::new("Click the node the route ends at (Esc cancels)").small());
            }
        }
        ToolMode::Measure => {
            let text = ed.measure_text().unwrap_or_else(|| "Click to start measuring, click again to add legs".into());
            ui.label(RichText::new(text).small());
        }
        ToolMode::Paint | ToolMode::Shape | ToolMode::Node => {}
    }
    if let Some(summary) = ed.selection_summary() {
        ui.label(RichText::new(summary).color(Color32::from_rgb(90, 190, 255)));
        if ed.tool != ToolMode::Select {
            let clear = ui.small_button("Clear selection  (Esc)");
            st.layout.select_clear = Some(clear.rect);
            if clear.clicked() {
                ed.clear_selection();
            }
        }
    }
}

/// Copy / cut / paste, flip and rotate, and the saved stamps (Select tool).
fn clipboard_section(ui: &mut egui::Ui, ed: &mut Editor, st: &mut UiState) {
    ed.ensure_stamps();
    let l = &mut st.layout;
    (l.clip_copy, l.clip_cut, l.clip_paste, l.clip_flip_h, l.clip_flip_v) = (None, None, None, None, None);
    (l.clip_rot_cw, l.clip_rot_ccw, l.clip_save) = (None, None, None);
    l.stamp_rows.clear();
    l.stamp_deletes.clear();
    ui.separator();
    ui.label(RichText::new("Copy and paste").strong());
    let has_sel = ed.has_selection();
    let has_clip = ed.clipboard.is_some();
    ui.horizontal_wrapped(|ui| {
        let b = ui.add_enabled(has_sel, egui::Button::new("Copy").small()).on_hover_text("Copy the selected cells (Ctrl+C)");
        st.layout.clip_copy = Some(b.rect);
        if b.clicked() {
            ed.copy_selection();
        }
        let b = ui.add_enabled(has_sel, egui::Button::new("Cut").small()).on_hover_text("Copy and clear the selected cells (Ctrl+X)");
        st.layout.clip_cut = Some(b.rect);
        if b.clicked() {
            ed.cut_selection();
        }
        let b = ui
            .add_enabled(has_clip, egui::Button::new("Paste").small().selected(ed.pasting))
            .on_hover_text("Place the copy: a preview follows the mouse, click to paste (Ctrl+V)");
        st.layout.clip_paste = Some(b.rect);
        if b.clicked() {
            ed.start_paste();
        }
    });
    ui.horizontal_wrapped(|ui| {
        ui.add_enabled_ui(has_clip, |ui| {
            for (label, tip, kind) in [
                ("Flip H", "Mirror left to right (X)", 0),
                ("Flip V", "Mirror top to bottom (Y)", 1),
                ("Rot \u{21bb}", "Turn a quarter clockwise (R)", 2),
                ("Rot \u{21ba}", "Turn a quarter counter-clockwise (Shift+R)", 3),
            ] {
                let b = ui.add(egui::Button::new(label).small()).on_hover_text(tip);
                match kind {
                    0 => st.layout.clip_flip_h = Some(b.rect),
                    1 => st.layout.clip_flip_v = Some(b.rect),
                    2 => st.layout.clip_rot_cw = Some(b.rect),
                    _ => st.layout.clip_rot_ccw = Some(b.rect),
                }
                if b.clicked() {
                    match kind {
                        0 => ed.flip_clipboard(true),
                        1 => ed.flip_clipboard(false),
                        2 => ed.rotate_clipboard(true),
                        _ => ed.rotate_clipboard(false),
                    }
                }
            }
        });
    });
    ui.horizontal(|ui| {
        ui.add(egui::TextEdit::singleline(&mut st.stamp_name).hint_text("Stamp name").desired_width(120.0));
        let b = ui.add_enabled(has_clip, egui::Button::new("Save stamp").small()).on_hover_text("Keep the copy as a stamp you can use in any map");
        st.layout.clip_save = Some(b.rect);
        if b.clicked() {
            match ed.save_stamp(&st.stamp_name) {
                Ok(()) => st.stamp_name.clear(),
                Err(e) => ed.status = e,
            }
        }
    });
    if !ed.stamps.is_empty() {
        ui.label(RichText::new("Stamps").strong());
        let mut use_it = None;
        let mut delete = None;
        for (i, s) in ed.stamps.iter().enumerate() {
            ui.horizontal(|ui| {
                let r = ui
                    .selectable_label(false, format!("{}  ({} x {})", s.name, s.width(), s.height()))
                    .on_hover_text("Click to place this stamp");
                st.layout.stamp_rows.push(r.rect);
                if r.clicked() {
                    use_it = Some(i);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let d = ui.add(egui::Button::new("X").small()).on_hover_text("Delete this stamp");
                    st.layout.stamp_deletes.push(d.rect);
                    if d.clicked() {
                        delete = Some(i);
                    }
                });
            });
        }
        if let Some(i) = use_it {
            ed.use_stamp(i);
        }
        if let Some(i) = delete {
            ed.delete_stamp(i);
        }
    }
}

/// The measuring path with a label showing the distance.
fn measure_layer(ctx: &egui::Context, ed: &Editor, area: egui::Rect) {
    if ed.tool != ToolMode::Measure || ed.measure.is_empty() {
        return;
    }
    let ppp = ctx.pixels_per_point();
    let painter = ctx
        .layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("measure")))
        .with_clip_rect(area);
    let pts: Vec<egui::Pos2> = ed
        .measure_points()
        .iter()
        .map(|&p| {
            let (x, y) = ed.route_point_px(ed.measure_depth, p);
            egui::pos2(x as f32 / ppp, y as f32 / ppp)
        })
        .collect();
    painter.add(egui::Shape::line(pts.clone(), Stroke::new(4.0, Color32::from_black_alpha(170))));
    painter.add(egui::Shape::line(pts.clone(), Stroke::new(2.0, Color32::from_rgb(255, 230, 90))));
    for (i, &p) in pts.iter().enumerate() {
        if i < ed.measure.len() {
            painter.circle(p, 4.0, Color32::from_rgb(255, 230, 90), Stroke::new(1.5, Color32::BLACK));
        }
    }
    if let (Some(text), Some(&at)) = (ed.measure_text(), pts.last()) {
        let font = egui::FontId::proportional(13.0);
        let pos = at + vec2(14.0, -14.0);
        let galley = painter.layout_no_wrap(text, font, Color32::WHITE);
        let r = Align2::LEFT_BOTTOM.anchor_size(pos, galley.size()).expand(4.0);
        painter.rect_filled(r, 4.0, Color32::from_black_alpha(200));
        painter.galley(r.min + vec2(4.0, 4.0), galley, Color32::WHITE);
    }
}

/// Draws the selection (and the rectangle being dragged) over the map.
fn selection_layer(ctx: &egui::Context, ed: &Editor, area: egui::Rect) {
    if ed.tool != ToolMode::Paint && !ctx.is_pointer_over_egui() {
        ctx.set_cursor_icon(egui::CursorIcon::Crosshair);
    }
    let preview = ed.select_preview();
    let ppp = ctx.pixels_per_point();
    let painter = ctx
        .layer_painter(egui::LayerId::new(egui::Order::Background, egui::Id::unique("selection")))
        .with_clip_rect(area);
    if let Some(pts) = ed.lasso_screen().filter(|p| p.len() > 1) {
        let colour = ed
            .active_zone()
            .map_or(Color32::from_rgb(255, 214, 90), |i| {
                let c = ed.world.zones()[i].color;
                Color32::from_rgb(c[0], c[1], c[2])
            });
        let line: Vec<egui::Pos2> = pts.iter().map(|&(x, y)| egui::pos2(x as f32 / ppp, y as f32 / ppp)).collect();
        painter.add(egui::Shape::line(line.clone(), Stroke::new(3.5, Color32::from_black_alpha(160))));
        painter.add(egui::Shape::line(line.clone(), Stroke::new(2.0, colour)));
        // The loop closes back to its start when released.
        painter.add(egui::Shape::dashed_line(
            &[*line.last().unwrap(), line[0]],
            Stroke::new(1.5, colour),
            6.0,
            4.0,
        ));
    }
    if ed.pasting {
        draw_paste_preview(&painter, ed, ppp);
    }
    if ed.selection().is_none() && preview.is_none() {
        return;
    }
    if let Some(s) = ed.selection() {
        draw_selection(&painter, ed, s, ppp, Color32::from_rgb(90, 190, 255), 56);
    }
    if let Some(s) = &preview {
        draw_selection(&painter, ed, s, ppp, Color32::from_rgb(255, 214, 90), 56);
    }
}

/// The clipboard under the mouse: its tiles as flat colours, and an outline.
fn draw_paste_preview(painter: &egui::Painter, ed: &Editor, ppp: f32) {
    /// More cells than this on screen are shown as the outline only.
    const MAX_CELLS: usize = 6000;
    let (Some(c), Some((ox, oy))) = (ed.clipboard.as_ref(), ed.paste_origin()) else { return };
    let depth = ed.camera.depth;
    let pt = |x: i64, y: i64| {
        let (px, py) = ed.route_point_px(depth, (x as f64, y as f64));
        egui::pos2(px as f32 / ppp, py as f32 / ppp)
    };
    if c.filled() <= MAX_CELLS {
        for y in 0..c.height() {
            for x in 0..c.width() {
                let cell = c.at(x, y);
                if cell.texture == 0 {
                    continue;
                }
                let (cx, cy) = (ox + x as i64, oy + y as i64);
                let rect = egui::Rect::from_two_pos(pt(cx, cy), pt(cx + 1, cy + 1));
                painter.rect_filled(rect, 0.0, Color32::from_rgba_unmultiplied(cell.rgb[0], cell.rgb[1], cell.rgb[2], 170));
            }
        }
    }
    let outline = egui::Rect::from_two_pos(pt(ox, oy), pt(ox + c.width() as i64, oy + c.height() as i64));
    painter.rect_stroke(outline, 0.0, Stroke::new(2.0, Color32::from_rgb(255, 214, 90)), egui::StrokeKind::Outside);
}

fn draw_selection(
    painter: &egui::Painter,
    ed: &Editor,
    sel: &depthmap_core::Selection,
    ppp: f32,
    colour: Color32,
    fill_alpha: u8,
) -> Option<egui::Pos2> {
    use depthmap_core::selection::spans_subtract;
    /// Enough for any sane selection; keeps a pathological one from stalling the frame.
    const MAX_SHAPES: usize = 20_000;
    let v = ed.camera.at_depth(sel.depth());
    let (vw, vh) = ed.viewport;
    let ((x0, y0), (x1, y1)) = v.visible_cells(vw, vh);
    let (mut x0, mut y0, mut x1, mut y1) = (x0 - 1, y0 - 1, x1 + 1, y1 + 1);
    if let Some((w, h)) = ed.spec().extent(sel.depth()) {
        (x0, y0, x1, y1) = (x0.max(0), y0.max(0), x1.min(w - 1), y1.min(h - 1));
    }
    let blocks = sel.blocks(x0, x1, y0, y1);
    let at = |cx: i64, cy: i64| {
        let (x, y) = v.cell_origin_px(cx, cy, vw, vh);
        egui::pos2(x as f32 / ppp, y as f32 / ppp)
    };
    let fill = Color32::from_rgba_unmultiplied(colour.r(), colour.g(), colour.b(), fill_alpha);
    let mut lines: Vec<[egui::Pos2; 2]> = Vec::new();
    // Where a label fits best: the widest span of the biggest visible block.
    let mut best: Option<(f64, egui::Pos2)> = None;
    for (i, b) in blocks.iter().enumerate() {
        if lines.len() > MAX_SHAPES {
            break;
        }
        for &(a, c) in &b.spans {
            let r = egui::Rect::from_two_pos(at(a, b.y0), at(c + 1, b.y1 + 1));
            let score = r.width() as f64 * r.height().min(60.0) as f64;
            if best.is_none_or(|(s, _)| score > s) {
                best = Some((score, r.center()));
            }
            painter.rect_filled(r, 0.0, fill);
            lines.push([at(a, b.y0), at(a, b.y1 + 1)]);
            lines.push([at(c + 1, b.y0), at(c + 1, b.y1 + 1)]);
        }
        // Top and bottom edges: only where the neighbouring rows are not selected.
        let above = i.checked_sub(1).map(|j| &blocks[j]).filter(|p| p.y1 + 1 == b.y0);
        let below = blocks.get(i + 1).filter(|n| n.y0 == b.y1 + 1);
        for (row, edge_y) in [(above, b.y0), (below, b.y1 + 1)] {
            let open = match row {
                Some(r) => spans_subtract(&b.spans, &r.spans),
                None => b.spans.clone(),
            };
            for (a, c) in open {
                lines.push([at(a, edge_y), at(c + 1, edge_y)]);
            }
        }
    }
    for l in &lines {
        painter.line_segment(*l, Stroke::new(3.0, Color32::from_black_alpha(150)));
    }
    for l in &lines {
        painter.line_segment(*l, Stroke::new(1.5, colour));
    }
    best.map(|(_, p)| p)
}

fn node_label(world: &depthmap_core::World, id: depthmap_core::node::NodeId) -> String {
    match world.node(id) {
        Some(n) if !n.name.is_empty() => n.name.clone(),
        Some(n) => format!("node #{}", n.id),
        None => "(deleted node)".into(),
    }
}

/// Draws the routes visible at the camera's depth: smooth curves through
/// their points, with the active route's points as handles.
fn routes_layer(ctx: &egui::Context, ed: &Editor, st: &mut UiState) {
    let area = st.map_area;
    let ppp = ctx.pixels_per_point();
    let to_pt = |p: (f64, f64)| egui::pos2(p.0 as f32 / ppp, p.1 as f32 / ppp);
    let painter = ctx
        .layer_painter(egui::LayerId::new(egui::Order::Background, egui::Id::unique("routes")))
        .with_clip_rect(area);
    let line = |painter: &egui::Painter, pts: Vec<egui::Pos2>, w: f32, dw: f32, c: Color32, style: depthmap_core::route::RouteStyle| {
        use depthmap_core::route::RouteStyle;
        let stroke = Stroke::new(w, c);
        match style {
            RouteStyle::Solid => {
                painter.add(egui::Shape::line(pts, stroke));
            }
            RouteStyle::Dashed => {
                painter.extend(egui::Shape::dashed_line(&pts, stroke, dw * 3.0, dw * 2.0));
            }
            RouteStyle::Dotted => {
                painter.extend(egui::Shape::dashed_line(&pts, stroke, dw * 0.6, dw * 1.8));
            }
        }
    };
    if st.show_route_lines {
        let depth = ed.camera.depth;
        let active = if ed.tool == ToolMode::Route { ed.active_route() } else { None };
        for (i, r) in ed.world.routes().iter().enumerate() {
            if !r.shows_at(depth) {
                continue;
            }
            let Some(curve) = ed.route_curve_px(r) else { continue };
            let pts: Vec<egui::Pos2> = curve.points.iter().map(|&p| to_pt(p)).collect();
            let w = r.width as f32;
            let c = Color32::from_rgb(r.color[0], r.color[1], r.color[2]);
            line(&painter, pts.clone(), w + 3.0, w, Color32::from_black_alpha(130), r.style);
            if active == Some(i) {
                line(&painter, pts.clone(), w + 6.0, w, Color32::from_rgba_unmultiplied(255, 255, 255, 70), depthmap_core::route::RouteStyle::Solid);
            }
            line(&painter, pts.clone(), w, w, c, r.style);
            if let Some(&mid) = pts.get(pts.len() / 2) {
                if area.contains(mid) && !r.name.is_empty() {
                    st.name_labels.push(NameLabel {
                        text: r.name.clone(),
                        anchor: mid + vec2(0.0, -(w * 0.5 + 9.0 * st.text_scale)),
                        align: Align2::CENTER_CENTER,
                        size: 13.0 * st.text_scale,
                        priority: 3,
                    });
                }
            }
            if active == Some(i) {
                for p in ed.route_via_px(r) {
                    painter.circle(to_pt(p), 6.0, Color32::WHITE, Stroke::new(2.5, c));
                }
            }
        }
    }
    // A route being started follows the mouse from its first node.
    if let (Some(start), Some((mx, my))) = (ed.route_start, ed.cursor_px) {
        if let Some(s) = ed.world.node(start).and_then(|n| ed.node_screen(n)) {
            line(
                &painter,
                vec![to_pt(s.centre), to_pt((mx, my))],
                3.0,
                3.0,
                Color32::from_rgb(255, 255, 255),
                depthmap_core::route::RouteStyle::Dashed,
            );
        }
    }
}

/// The Routes window: the list, and the look of the active route.
fn routes_window(ui: &mut egui::Ui, ed: &mut Editor, st: &mut UiState) {
    use depthmap_core::route::{MAX_ROUTE_NAME, MAX_WIDTH, MIN_WIDTH, RouteStyle};
    let mut open = true;
    sidebar_title(ui, "Back to colors", &mut open);
    st.layout.route_names.clear();
    st.layout.route_deletes.clear();
    st.layout.folder_heads.clear();
    st.layout.folder_deletes.clear();
    ui.checkbox(&mut st.show_route_lines, "Show routes on the map");
    ui.label(
        RichText::new("Route tool (T): click a start node, then an end node. Click the map to add points it must pass through. Routes show on their layer and the deeper ones.")
            .weak()
            .small(),
    );
    if ui.button("New folder").clicked() {
        let n = ed.world.route_folders().len() + 1;
        let color = depthmap_core::route::ROUTE_COLORS[(n - 1) % depthmap_core::route::ROUTE_COLORS.len()];
        if let Some(i) = ed.world.add_route_folder(&format!("Folder {n}"), color) {
            ed.route_folder = i;
        }
    }
    ui.separator();
    if let Some(i) = ed.active_route() {
        let (mut name, mut width, style, from, to, n, depth) = {
            let r = &ed.world.routes()[i];
            (r.name.clone(), r.width, r.style, r.from, r.to, r.via.len(), r.depth)
        };
        ui.horizontal(|ui| {
            ui.label("Name");
            if ui.add(egui::TextEdit::singleline(&mut name).desired_width(150.0)).changed() {
                let nm: String = name.chars().take(MAX_ROUTE_NAME).collect();
                ed.world.edit_route(i, |r| r.name = nm);
            }
        });
        if ui.add(egui::Slider::new(&mut width, MIN_WIDTH..=MAX_WIDTH).text("Width")).changed() {
            ed.world.edit_route(i, |r| r.width = width);
        }
        ui.horizontal(|ui| {
            ui.label("Folder");
            let cur = ed.world.routes()[i].folder as usize;
            egui::ComboBox::from_id_salt("route_folder_pick")
                .selected_text(ed.world.route_folders()[cur].name.clone())
                .show_ui(ui, |ui| {
                    for fi in 0..ed.world.route_folders().len() {
                        let nm = ed.world.route_folders()[fi].name.clone();
                        if ui.selectable_label(cur == fi, nm).clicked() {
                            ed.world.move_route(i, fi);
                        }
                    }
                });
        });
        ui.horizontal(|ui| {
            for s in RouteStyle::ALL {
                if ui.selectable_label(style == s, s.name()).clicked() {
                    ed.world.edit_route(i, |r| r.style = s);
                }
            }
        });
        ui.label(
            RichText::new(format!("{} to {}", node_label(&ed.world, from), node_label(&ed.world, to))).small(),
        );
        ui.label(RichText::new(format!("{n} points, drawn on depth {depth}")).weak().small());
        ui.horizontal(|ui| {
            if ui.add_enabled(n > 0, egui::Button::new("Remove all points")).clicked() {
                ed.world.edit_route(i, |r| r.via.clear());
            }
            if ui.button("Swap ends").clicked() {
                ed.world.edit_route(i, |r| {
                    std::mem::swap(&mut r.from, &mut r.to);
                    r.via.reverse();
                });
            }
        });
        ui.separator();
    }
    let active = ed.active_route();
    let mut remove = None;
    let mut remove_folder = None;
    let nfolders = ed.world.route_folders().len();
    ed.route_folder = ed.route_folder.min(nfolders - 1);
    let mut drop_route: Option<(usize, usize)> = None;
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        drag_autoscroll(ui);
        if ed.world.routes().is_empty() {
            ui.label(RichText::new("No routes yet.").weak());
        }
        for fi in 0..nfolders {
            let (fname, fcolor, folder_open) = {
                let f = &ed.world.route_folders()[fi];
                (f.name.clone(), f.color, f.expanded)
            };
            let count = ed.world.routes().iter().filter(|r| r.folder as usize == fi).count();
            ui.horizontal(|ui| {
                let head = ui
                    .selectable_label(
                        ed.route_folder == fi,
                        format!("{} {} ({})", if folder_open { "v" } else { ">" }, fname, count),
                    )
                    .on_hover_text("Click to open / close. New routes go in the selected folder. Right click to rename");
                st.layout.folder_heads.push(head.rect);
                if let Some(DragItem::Route(r)) = drop_on(ui, &head) {
                    drop_route = Some((r, fi));
                }
                head.context_menu(|ui| {
                    ui.label("Folder name");
                    let mut name = fname.clone();
                    if ui.add(egui::TextEdit::singleline(&mut name).desired_width(160.0)).changed() {
                        ed.world.edit_route_folder(fi, |f| f.name = name);
                    }
                });
                if head.clicked() {
                    ed.route_folder = fi;
                    ed.world.set_route_folder_open(fi, !folder_open);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let del = ui
                        .add_enabled(nfolders > 1, egui::Button::new("X").small())
                        .on_hover_text("Delete this folder (its routes move to another folder)");
                    st.layout.folder_deletes.push(del.rect);
                    if del.clicked() {
                        remove_folder = Some(fi);
                    }
                    let mut rgb = fcolor;
                    if colour_button(ui, &mut rgb) {
                        ed.world.edit_route_folder(fi, |f| f.color = rgb);
                    }
                });
            });
            if !folder_open {
                continue;
            }
            for i in 0..ed.world.routes().len() {
                let (name, visible, depth) = {
                    let r = &ed.world.routes()[i];
                    if r.folder as usize != fi {
                        continue;
                    }
                    (r.name.clone(), r.visible, r.depth)
                };
                ui.horizontal(|ui| {
                    ui.add_space(16.0);
                    let (rect, _) = ui.allocate_exact_size(egui::vec2(10.0, 10.0), egui::Sense::hover());
                    ui.painter().rect_filled(rect, 2.0, rgb32(fcolor));
                    let mut vis = visible;
                    if ui.checkbox(&mut vis, "").on_hover_text("Show / hide").changed() {
                        ed.world.edit_route(i, |r| r.visible = vis);
                    }
                    let label = drag_label(ui, active == Some(i), name.as_str(), DragItem::Route(i))
                        .on_hover_text(format!("Drawn on depth {depth}; click to edit, drag onto a folder to move it"));
                    st.layout.route_names.push(label.rect);
                    if label.clicked() {
                        ed.route_active = Some(i);
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let del = ui.small_button("X").on_hover_text("Delete this route");
                        st.layout.route_deletes.push(del.rect);
                        if del.clicked() {
                            remove = Some(i);
                        }
                    });
                });
            }
        }
    });
    if let Some((r, f)) = drop_route {
        ed.world.move_route(r, f);
    }
    if let Some(i) = remove {
        ed.remove_route(i);
    }
    if let Some(fi) = remove_folder {
        ed.world.remove_route_folder(fi);
        ed.route_folder = ed.route_folder.min(ed.world.route_folders().len() - 1);
    }
    st.show_routes = open;
}

/// Flashes the cells drawn with a colour: while its swatch is hovered, and
/// for a few seconds (fading) after it was clicked.
fn highlight_layer(ctx: &egui::Context, ed: &Editor, st: &mut UiState) {
    let area = st.map_area;
    const HOLD: f64 = 3.0;
    let now = ctx.input(|i| i.time);
    let (color, strength) = if let Some(c) = st.hl_hover.take() {
        (c, 1.0)
    } else if let Some((c, t0)) = st.hl_click.filter(|&(_, t0)| now - t0 < HOLD) {
        (c, 1.0 - (now - t0) / HOLD)
    } else {
        st.hl_click = None;
        return;
    };
    ctx.request_repaint();
    let pulse = (0.5 + 0.5 * (now * 7.0).sin()) as f32;
    let a = |base: f32| (base * strength as f32) as u8;
    let view = ed.camera.at_depth(ed.camera.depth);
    let (vw, vh) = ed.viewport;
    let ppp = ctx.pixels_per_point();
    let (min, max) = view.visible_cells(vw, vh);
    let runs = ed.world.color_runs(ed.camera.depth, color, min, max, 20_000);
    let painter = ctx
        .layer_painter(egui::LayerId::new(egui::Order::Background, egui::Id::unique("highlight")))
        .with_clip_rect(area);
    let fill = Color32::from_rgba_unmultiplied(255, 235, 90, a(70.0 + 110.0 * pulse));
    let line = Color32::from_rgba_unmultiplied(255, 255, 255, a(230.0));
    for (y, x0, x1) in runs {
        let (ax, ay) = view.cell_origin_px(x0, y, vw, vh);
        let (bx, by) = view.cell_origin_px(x1 + 1, y + 1, vw, vh);
        let r = egui::Rect::from_min_max(
            egui::pos2(ax as f32 / ppp, ay as f32 / ppp),
            egui::pos2(bx as f32 / ppp, by as f32 / ppp),
        );
        painter.rect_filled(r, 0.0, fill);
        painter.rect_stroke(r, 0.0, Stroke::new(1.5, line), egui::StrokeKind::Inside);
    }
}

/// Draws every visible region: tinted fill, outline and name. Regions of
/// any depth show at the camera's depth, so a boundary drawn on one layer
/// appears on all of them.
fn zones_layer(ctx: &egui::Context, ed: &Editor, st: &mut UiState) {
    let area = st.map_area;
    if !st.show_zones || ed.world.zones().is_empty() {
        return;
    }
    let ppp = ctx.pixels_per_point();
    let painter = ctx
        .layer_painter(egui::LayerId::new(egui::Order::Background, egui::Id::unique("zones")))
        .with_clip_rect(area);
    let active = ed.active_zone();
    for (i, z) in ed.world.zones().iter().enumerate() {
        if !ed.world.zone_shown(i) || st.zone_level.is_some_and(|l| ed.world.zone_level(i) != l) {
            continue;
        }
        let c = Color32::from_rgb(z.color[0], z.color[1], z.color[2]);
        let alpha = if Some(i) == active && ed.tool == ToolMode::Zone { 120 } else { 84 };
        let has_sub = !ed.world.zone_children(z.id).is_empty();
        // A region with subregions is outlined around everything inside it
        // (without a fill), so a kingdom shows as one shape with its provinces.
        let at = if has_sub {
            if !z.is_empty() {
                draw_selection(&painter, ed, z.area(), ppp, c, alpha);
            }
            ed.world.zone_full_area(i).and_then(|full| draw_selection(&painter, ed, &full, ppp, c, 0))
        } else if z.is_empty() {
            None
        } else {
            draw_selection(&painter, ed, z.area(), ppp, c, alpha)
        };
        if let Some(at) = at.filter(|p| area.contains(*p)) {
            let size = if has_sub { 20.0 } else { 15.0 } * st.text_scale;
            st.name_labels.push(NameLabel {
                text: z.name.clone(),
                anchor: at,
                align: Align2::CENTER_CENTER,
                size,
                priority: if has_sub { 0 } else { 1 },
            });
        }
    }
}

/// Every region, route and node name, placed so that none overlaps another
/// or a node icon (a name with no free spot is left out), and drawn over
/// everything else.
fn names_layer(ctx: &egui::Context, st: &mut UiState) {
    st.placed_names.clear();
    let mut labels = std::mem::take(&mut st.name_labels);
    labels.sort_by_key(|l| l.priority);
    if !labels.is_empty() {
        let painter = ctx
            .layer_painter(egui::LayerId::new(egui::Order::Middle, egui::Id::unique("names")))
            .with_clip_rect(st.map_area);
        let boxes: Vec<(Arc<egui::Galley>, egui::FontId)> = labels
            .iter()
            .map(|l| {
                let font = egui::FontId::proportional(l.size);
                (painter.layout_no_wrap(l.text.clone(), font.clone(), Color32::WHITE), font)
            })
            .collect();
        let requests: Vec<crate::labels::Request> = labels
            .iter()
            .zip(&boxes)
            .map(|(l, (galley, _))| crate::labels::Request { anchor: l.anchor, size: galley.size(), align: l.align })
            .collect();
        let placed = crate::labels::place(&requests, &st.name_obstacles, st.map_area);
        for ((l, (_, font)), rect) in labels.iter().zip(&boxes).zip(placed) {
            let Some(rect) = rect else { continue };
            let at = rect.center();
            for d in [(-1.0, 0.0), (1.0, 0.0), (0.0, -1.0), (0.0, 1.0)] {
                painter.text(at + vec2(d.0, d.1), Align2::CENTER_CENTER, &l.text, font.clone(), Color32::from_black_alpha(230));
            }
            painter.text(at, Align2::CENTER_CENTER, &l.text, font.clone(), Color32::WHITE);
            st.placed_names.push((l.text.clone(), rect));
        }
    }
    st.name_obstacles.clear();
}

/// The Regions window: how to mark cells, and the list of regions.
fn regions_window(ui: &mut egui::Ui, ed: &mut Editor, st: &mut UiState) {
    use depthmap_core::zone::MAX_ZONE_NAME;
    let mut open = true;
    sidebar_title(ui, "Back to colors", &mut open);
    st.layout.zone_kinds.clear();
    st.layout.zone_names.clear();
    st.layout.zone_arrows.clear();
    st.layout.zone_sub_new = None;
    st.layout.zone_parent = None;
    st.layout.zone_level_combo = None;
    st.layout.zone_deletes.clear();
    st.layout.zone_new = None;
    st.layout.zone_from_selection = None;
    plain(ui, |ui| {
            ui.checkbox(&mut st.show_zones, "Show regions on the map");
            // Only the regions at one nesting level (0 = top level), none of the others.
            let levels = (0..ed.world.zones().len()).map(|i| ed.world.zone_level(i)).max().unwrap_or(0) + 1;
            if st.zone_level.is_some_and(|l| l >= levels) {
                st.zone_level = None;
            }
            ui.horizontal(|ui| {
                ui.label("Level shown");
                let text = st.zone_level.map_or("All".to_string(), |l| l.to_string());
                let combo = egui::ComboBox::from_id_salt("zone_level_pick").selected_text(text).show_ui(ui, |ui| {
                    ui.selectable_value(&mut st.zone_level, None, "All");
                    for l in 0..levels {
                        ui.selectable_value(&mut st.zone_level, Some(l), l.to_string());
                    }
                });
                st.layout.zone_level_combo = Some(combo.response.rect);
            });
            ui.separator();
            ui.label(RichText::new("Mark with").strong());
            ui.horizontal_wrapped(|ui| {
                for kind in ZoneKind::ALL {
                    let r = ui.selectable_label(ed.zone_kind == kind, kind.name()).on_hover_text(kind.hint());
                    st.layout.zone_kinds.push(r.rect);
                    if r.clicked() {
                        ed.zone_kind = kind;
                        ed.tool = ToolMode::Zone;
                    }
                }
            });
            ui.horizontal(|ui| {
                ui.selectable_value(&mut ed.zone_subtract, false, "Add");
                ui.selectable_value(&mut ed.zone_subtract, true, "Remove");
            });
            ui.horizontal_wrapped(|ui| {
                let new = ui.button("+ New region").on_hover_text("An empty region; then mark cells");
                st.layout.zone_new = Some(new.rect);
                if new.clicked() {
                    ed.new_zone();
                    ed.tool = ToolMode::Zone;
                }
                let sub = ui
                    .add_enabled(ed.active_zone().is_some(), egui::Button::new("+ Subregion"))
                    .on_hover_text("A new region inside the active one");
                st.layout.zone_sub_new = Some(sub.rect);
                if sub.clicked() {
                    ed.new_subzone();
                    ed.tool = ToolMode::Zone;
                }
                let from = ui
                    .add_enabled(ed.has_selection(), egui::Button::new("Selection to region"))
                    .on_hover_text("Add (or remove) the current selection to the active region");
                st.layout.zone_from_selection = Some(from.rect);
                if from.clicked() {
                    ed.zone_from_selection();
                }
            });
            ui.separator();
            if let Some(i) = ed.active_zone() {
                let mut name = ed.world.zones()[i].name.clone();
                ui.horizontal(|ui| {
                    ui.label("Name");
                    if ui.add(egui::TextEdit::singleline(&mut name).desired_width(150.0)).changed() {
                        let n: String = name.chars().take(MAX_ZONE_NAME).collect();
                        ed.world.edit_zone(i, |z| z.name = n);
                    }
                });
                ui.horizontal(|ui| {
                    ui.label("Inside");
                    let cur = ed
                        .world
                        .zone_parent_index(i)
                        .map_or("(top level)".to_string(), |p| ed.world.zones()[p].name.clone());
                    let combo = egui::ComboBox::from_id_salt("zone_parent_pick").selected_text(cur).show_ui(ui, |ui| {
                        if ui.selectable_label(ed.world.zones()[i].parent == 0, "(top level)").clicked() {
                            ed.world.set_zone_parent(i, 0);
                        }
                        let below = ed.world.zone_descendants(i);
                        for p in 0..ed.world.zones().len() {
                            if p == i || below.contains(&p) {
                                continue;
                            }
                            let (pid, pname) = (ed.world.zones()[p].id, ed.world.zones()[p].name.clone());
                            let indent = " ".repeat(ed.world.zone_level(p) * 2);
                            if ui.selectable_label(ed.world.zones()[i].parent == pid, format!("{indent}{pname}")).clicked() {
                                ed.world.set_zone_parent(i, pid);
                            }
                        }
                    });
                    st.layout.zone_parent = Some(combo.response.rect);
                });
                let z = &ed.world.zones()[i];
                let size = z.area().cell_count().map_or(String::new(), |n| {
                    format!("{} cells at depth {}", grouped(n as i64), z.depth())
                });
                ui.label(RichText::new(size).weak().small());
                ui.separator();
            }
            let active = ed.active_zone();
            let mut remove = None;
            let mut drop_zone: Option<(u32, u32)> = None;
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                drag_autoscroll(ui);
                if egui::DragAndDrop::has_payload_of_type::<DragItem>(ui.ctx()) {
                    let top = ui.add(egui::Label::new(RichText::new("Drop here: top level").weak()).sense(Sense::hover()));
                    if let Some(DragItem::Region(z)) = drop_on(ui, &top) {
                        drop_zone = Some((z, 0));
                    }
                }
                // Tree order; a region inside a folded one is skipped.
                let mut hidden_below: Option<usize> = None;
                for (i, level) in ed.world.zone_tree() {
                    if let Some(l) = hidden_below {
                        if level > l {
                            continue;
                        }
                        hidden_below = None;
                    }
                    let (id, name, color, visible) = {
                        let z = &ed.world.zones()[i];
                        (z.id, z.name.clone(), z.color, z.visible)
                    };
                    let has_sub = !ed.world.zone_children(id).is_empty();
                    let folded = st.zones_folded.contains(&id);
                    if has_sub && folded {
                        hidden_below = Some(level);
                    }
                    ui.horizontal(|ui| {
                        ui.add_space(level as f32 * 14.0);
                        if has_sub {
                            let arrow = ui.small_button(if folded { ">" } else { "v" }).on_hover_text("Show or hide the subregions");
                            st.layout.zone_arrows.push(arrow.rect);
                            if arrow.clicked() {
                                if folded {
                                    st.zones_folded.remove(&id);
                                } else {
                                    st.zones_folded.insert(id);
                                }
                            }
                        } else {
                            ui.add_space(18.0);
                        }
                        let mut rgb = color;
                        if colour_button(ui, &mut rgb) {
                            ed.world.edit_zone(i, |z| z.color = rgb);
                        }
                        let mut vis = visible;
                        if ui.checkbox(&mut vis, "").on_hover_text("Show / hide (with everything inside it)").changed() {
                            ed.world.edit_zone(i, |z| z.visible = vis);
                        }
                        let label = drag_label(ui, active == Some(i), name.as_str(), DragItem::Region(id))
                            .on_hover_text("Make this the region being edited; drop another region on it to make that a subregion");
                        st.layout.zone_names.push(label.rect);
                        if let Some(DragItem::Region(z)) = drop_on(ui, &label) {
                            drop_zone = Some((z, id));
                        }
                        if label.clicked() {
                            ed.zone_active = Some(i);
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let del = ui.small_button("X").on_hover_text("Delete this region (its subregions move up)");
                            st.layout.zone_deletes.push(del.rect);
                            if del.clicked() {
                                remove = Some(i);
                            }
                        });
                    });
                }
            });
            if let Some((z, parent)) = drop_zone {
                if let Some(i) = ed.world.zone_index(z) {
                    ed.world.set_zone_parent(i, parent);
                }
            }
            if let Some(i) = remove {
                ed.remove_zone(i);
            }
        });
    st.show_regions = open;
}

/// The colour wheel, hex field, map colours and palettes.
fn colors_window(ui: &mut egui::Ui, ed: &mut Editor, st: &mut UiState) {
    let ctx = &ui.ctx().clone();
    ui.add_space(8.0);
    let l = &mut st.layout;
    l.swatches.clear();
    l.palette_entries.clear();
    (l.sv_square, l.hue_bar, l.hex_field) = (None, None, None);
    (l.hex_copy, l.hex_paste) = (None, None);
    l.rgb_fields.clear();
    (l.palette_new, l.palette_rename, l.palette_delete, l.palette_add) = (None, None, None, None);
    (l.palette_name_field, l.palette_rename_ok) = (None, None);
    st.follow_brush(ed.brush_rgb);
    st.layout.textures.clear();
    st.layout.tile_new = None;
    st.layout.tile_edit = None;
    st.refresh_thumbs(ctx, ed.brush_rgb);
    st.refresh_custom_thumbs(ctx, ed);

    let mut acts: Vec<PaletteAct> = Vec::new();
    plain(ui, |ui| {
            plain(ui, |ui| {
                {
                    tool_options(ui, ed, st);
                    tiles_panel(ui, ed, st);
                    ui.separator();
                    egui::CollapsingHeader::new(RichText::new("Colour picker").strong())
                        .default_open(true)
                        .show_unindented(ui, |ui| picker_section(ui, ed, st));
                    ui.separator();
                    egui::CollapsingHeader::new(RichText::new("Map colors").strong()).default_open(true).show_unindented(ui, |ui| {
                    // Only colours some cell is drawn with; updates as the map changes.
                    let key = (ed.world.revision(), ed.world.colors.version());
                    if st.used_colors_key != Some(key) {
                        st.used_colors_key = Some(key);
                        st.used_colors = ed.world.used_colors();
                    }
                    let colors: Vec<[u8; 3]> = st.used_colors.iter().map(|&i| ed.world.colors.get(i)).collect();
                    egui::Grid::new("swatches").spacing([4.0, 4.0]).min_col_width(0.0).show(ui, |ui| {
                        for (i, rgb) in colors.iter().enumerate() {
                            let (rect, resp) = ui.allocate_exact_size(vec2(22.0, 22.0), Sense::click());
                            ui.painter().rect_filled(rect, 3.0, Color32::from_rgb(rgb[0], rgb[1], rgb[2]));
                            st.layout.swatches.push(rect);
                            let stroke = if ed.brush_rgb == *rgb {
                                Stroke::new(2.5, ui.visuals().selection.stroke.color)
                            } else {
                                Stroke::new(1.0, Color32::from_black_alpha(120))
                            };
                            ui.painter().rect_stroke(rect, 3.0, stroke, egui::StrokeKind::Inside);
                            let idx = st.used_colors[i];
                            let tip = format!(
                                "#{:02x}{:02x}{:02x}  (extra height {})\nRight click to set its height",
                                rgb[0], rgb[1], rgb[2], ed.world.color_height(idx)
                            );
                            let hovered = resp.hovered();
                            let resp = resp.on_hover_text(tip);
                            resp.context_menu(|ui| {
                                let mut h = ed.world.color_height(idx);
                                if height_menu(ui, st, "Extra height of this colour", &mut h) {
                                    ed.world.set_color_height(idx, h);
                                }
                            });
                            if resp.clicked() {
                                ed.set_brush_rgb(*rgb);
                                st.hl_click = Some((st.used_colors[i], ctx.input(|inp| inp.time)));
                            }
                            if hovered {
                                st.hl_hover = Some(st.used_colors[i]);
                            }
                            if (i + 1) % 9 == 0 {
                                ui.end_row();
                            }
                        }
                    });
                    });
                    ui.separator();
                    egui::CollapsingHeader::new(RichText::new("Palettes").strong())
                        .default_open(true)
                        .show_unindented(ui, |ui| palette_section(ui, ctx, ed, st, &mut acts));
                }
            });
        });

    let mut changed = false;
    for act in acts {
        let cur = st.palettes.current_index();
        match act {
            PaletteAct::Select(i) => {
                st.palettes.select(i);
                st.renaming = None;
            }
            PaletteAct::New => {
                changed |= st.palettes.create().is_some();
                st.renaming = None;
                if !changed {
                    st.palette_note = "Too many palettes".into();
                }
            }
            PaletteAct::StartRename => st.renaming = Some(st.palettes.current().name.clone()),
            PaletteAct::Rename(name) => {
                if st.palettes.rename(cur, &name) {
                    st.renaming = None;
                    st.palette_note.clear();
                    changed = true;
                } else {
                    st.palette_note = "A palette needs a name".into();
                }
            }
            PaletteAct::CancelRename => st.renaming = None,
            PaletteAct::Delete => {
                st.palettes.delete(cur);
                st.renaming = None;
                changed = true;
            }
            PaletteAct::Add => {
                let entry = Entry { rgb: ed.brush_rgb, texture: ed.texture };
                if st.palettes.add_entry(cur, entry) {
                    st.palette_note.clear();
                    changed = true;
                } else {
                    st.palette_note = "Already in this palette (or it is full)".into();
                }
            }
            PaletteAct::Remove(i) => {
                st.palettes.remove_entry(cur, i);
                changed = true;
            }
        }
    }
    if changed {
        if let Err(e) = st.palettes.save() {
            ed.status = e;
        }
    }
}

enum PaletteAct {
    Select(usize),
    New,
    StartRename,
    Rename(String),
    CancelRename,
    Delete,
    Add,
    Remove(usize),
}

/// A rectangle filled with a gradient through `stops` (left to right, or
/// top to bottom when `vertical`).
fn gradient(painter: &egui::Painter, rect: egui::Rect, stops: &[Color32], vertical: bool) {
    let mut mesh = egui::Mesh::default();
    let n = stops.len();
    for (i, &c) in stops.iter().enumerate() {
        let t = i as f32 / (n - 1) as f32;
        let (a, b) = if vertical {
            let y = rect.top() + rect.height() * t;
            (egui::pos2(rect.left(), y), egui::pos2(rect.right(), y))
        } else {
            let x = rect.left() + rect.width() * t;
            (egui::pos2(x, rect.top()), egui::pos2(x, rect.bottom()))
        };
        mesh.colored_vertex(a, c);
        mesh.colored_vertex(b, c);
        if i > 0 {
            let k = 2 * i as u32;
            mesh.add_triangle(k - 2, k - 1, k);
            mesh.add_triangle(k - 1, k, k + 1);
        }
    }
    painter.add(egui::Shape::mesh(mesh));
}

/// A marker ring that stays visible on any colour.
fn ring(painter: &egui::Painter, at: egui::Pos2) {
    painter.circle_stroke(at, 6.0, Stroke::new(2.5, Color32::BLACK));
    painter.circle_stroke(at, 5.0, Stroke::new(1.5, Color32::WHITE));
}

fn rgb32(rgb: [u8; 3]) -> Color32 {
    Color32::from_rgb(rgb[0], rgb[1], rgb[2])
}

/// Saturation/brightness square, hue bar, RGB numbers and hex code.
fn picker_section(ui: &mut egui::Ui, ed: &mut Editor, st: &mut UiState) {
    const W: f32 = 220.0;
    let mut picked = false;
    ui.vertical_centered(|ui| {
        // Saturation (left to right) and brightness (bottom to top) of the current hue.
        let (rect, resp) = ui.allocate_exact_size(vec2(W, 140.0), Sense::click_and_drag());
        st.layout.sv_square = Some(rect);
        let pure = rgb32(wheel::hsv_to_rgb(st.hsv[0], 1.0, 1.0));
        gradient(ui.painter(), rect, &[Color32::WHITE, pure], false);
        gradient(ui.painter(), rect, &[Color32::TRANSPARENT, Color32::BLACK], true);
        ui.painter().rect_stroke(rect, 2.0, Stroke::new(1.0, Color32::from_black_alpha(140)), egui::StrokeKind::Inside);
        if resp.is_pointer_button_down_on() || resp.dragged() || resp.clicked() {
            if let Some(p) = resp.interact_pointer_pos() {
                st.hsv[1] = ((p.x - rect.left()) / rect.width()).clamp(0.0, 1.0);
                st.hsv[2] = 1.0 - ((p.y - rect.top()) / rect.height()).clamp(0.0, 1.0);
                picked = true;
            }
        }
        let at = egui::pos2(rect.left() + rect.width() * st.hsv[1], rect.top() + rect.height() * (1.0 - st.hsv[2]));
        ring(&ui.painter().with_clip_rect(rect.expand(8.0)), at);

        // Hue.
        let (bar, bresp) = ui.allocate_exact_size(vec2(W, 16.0), Sense::click_and_drag());
        st.layout.hue_bar = Some(bar);
        let stops: Vec<Color32> = (0..=6).map(|i| rgb32(wheel::hsv_to_rgb(i as f32 / 6.0, 1.0, 1.0))).collect();
        gradient(ui.painter(), bar, &stops, false);
        ui.painter().rect_stroke(bar, 2.0, Stroke::new(1.0, Color32::from_black_alpha(140)), egui::StrokeKind::Inside);
        if bresp.is_pointer_button_down_on() || bresp.dragged() || bresp.clicked() {
            if let Some(p) = bresp.interact_pointer_pos() {
                st.hsv[0] = ((p.x - bar.left()) / bar.width()).clamp(0.0, 1.0);
                picked = true;
            }
        }
        let x = bar.left() + bar.width() * st.hsv[0];
        let (top, bottom) = (egui::pos2(x, bar.top() - 1.0), egui::pos2(x, bar.bottom() + 1.0));
        ui.painter().line_segment([top, bottom], Stroke::new(3.0, Color32::BLACK));
        ui.painter().line_segment([top, bottom], Stroke::new(1.5, Color32::WHITE));
    });
    if picked {
        let rgb = wheel::hsv_to_rgb(st.hsv[0], st.hsv[1], st.hsv[2]);
        st.hsv_rgb = rgb;
        ed.set_brush_rgb(rgb);
    }

    // Numbers.
    let mut rgb = ed.brush_rgb;
    let mut typed = false;
    ui.horizontal(|ui| {
        for (i, name) in ["R", "G", "B"].into_iter().enumerate() {
            ui.label(RichText::new(name).strong());
            let field = ui.add(egui::DragValue::new(&mut rgb[i]).range(0..=255).speed(0.7));
            st.layout.rgb_fields.push(field.rect);
            typed |= field.changed();
        }
    });
    if typed {
        st.follow_brush(rgb);
        st.hsv_rgb = rgb;
        ed.set_brush_rgb(rgb);
    }

    // Hex code.
    let hex_id = egui::Id::unique("hex-field");
    let typing = ui.memory(|m| m.has_focus(hex_id));
    let canonical = format!("#{:02x}{:02x}{:02x}", ed.brush_rgb[0], ed.brush_rgb[1], ed.brush_rgb[2]);
    if !typing && st.hex_text != canonical {
        st.hex_text = canonical;
    }
    ui.horizontal(|ui| {
        let (sw, _) = ui.allocate_exact_size(vec2(30.0, 22.0), Sense::hover());
        ui.painter().rect_filled(sw, 3.0, rgb32(ed.brush_rgb));
        ui.painter().rect_stroke(sw, 3.0, Stroke::new(1.0, Color32::from_black_alpha(140)), egui::StrokeKind::Inside);
        let edit = ui.add(
            egui::TextEdit::singleline(&mut st.hex_text)
                .id(hex_id)
                .desired_width(74.0)
                .char_limit(7)
                .font(egui::TextStyle::Monospace),
        );
        st.layout.hex_field = Some(edit.rect);
        if edit.changed() {
            if let Some(rgb) = palette::parse_hex(&st.hex_text) {
                st.follow_brush(rgb);
                st.hsv_rgb = rgb;
                ed.set_brush_rgb(rgb);
            }
        }
        ui.label(RichText::new("hex").weak().small());
        let mut c = ed.brush_rgb;
        if let Some((copy, paste)) = hex_copy_paste(ui, &mut c) {
            st.layout.hex_copy = Some(copy);
            st.layout.hex_paste = Some(paste);
        }
        if c != ed.brush_rgb {
            st.follow_brush(c);
            st.hsv_rgb = c;
            ed.set_brush_rgb(c);
        }
    });
}

/// `#rrggbb` text for a colour.
pub fn hex_string(rgb: [u8; 3]) -> String {
    format!("#{:02x}{:02x}{:02x}", rgb[0], rgb[1], rgb[2])
}

/// A colour from whatever is on the system clipboard, if it reads as hex.
fn clipboard_colour() -> Option<[u8; 3]> {
    let text = arboard::Clipboard::new().ok()?.get_text().ok()?;
    palette::parse_hex(text.lines().next()?)
}

/// Copy and Paste buttons for a hex colour: copy puts `#rrggbb` on the
/// clipboard, paste reads one (`#rgb` and `rrggbb` work too) and sets `rgb`.
/// Returns the two button rectangles.
fn hex_copy_paste(ui: &mut egui::Ui, rgb: &mut [u8; 3]) -> Option<(egui::Rect, egui::Rect)> {
    let copy = ui.small_button("Copy").on_hover_text("Copy the hex code to the clipboard");
    if copy.clicked() {
        ui.ctx().copy_text(hex_string(*rgb));
    }
    let paste = ui.small_button("Paste").on_hover_text("Use the hex code on the clipboard");
    if paste.clicked() {
        if let Some(c) = clipboard_colour() {
            *rgb = c;
        }
    }
    Some((copy.rect, paste.rect))
}

/// A colour swatch that opens a picker with the hex code and Copy / Paste;
/// true when the colour changed.
fn colour_button(ui: &mut egui::Ui, rgb: &mut [u8; 3]) -> bool {
    let (rect, resp) = ui.allocate_exact_size(vec2(36.0, 20.0), Sense::click());
    ui.painter().rect_filled(rect, 3.0, rgb32(*rgb));
    ui.painter().rect_stroke(rect, 3.0, Stroke::new(1.0, Color32::from_black_alpha(140)), egui::StrokeKind::Inside);
    let resp = resp.on_hover_text(format!("{}  (click to change)", hex_string(*rgb)));
    let mut changed = false;
    egui::Popup::from_toggle_button_response(&resp)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
            let mut c = rgb32(*rgb);
            if egui::color_picker::color_picker_color32(ui, &mut c, egui::color_picker::Alpha::Opaque) {
                *rgb = [c.r(), c.g(), c.b()];
                changed = true;
            }
            ui.horizontal(|ui| {
                ui.label(RichText::new(hex_string(*rgb)).monospace());
                let before = *rgb;
                hex_copy_paste(ui, rgb);
                changed |= *rgb != before;
            });
        });
    changed
}

fn palette_section(
    ui: &mut egui::Ui,
    ctx: &egui::Context,
    ed: &mut Editor,
    st: &mut UiState,
    acts: &mut Vec<PaletteAct>,
) {
    let names: Vec<String> = st.palettes.list().iter().map(|p| p.name.clone()).collect();
    let cur = st.palettes.current_index();
    egui::ComboBox::from_id_salt("palette_select")
        .selected_text(names[cur].clone())
        .width(200.0)
        .show_ui(ui, |ui| {
            for (i, n) in names.iter().enumerate() {
                if ui.selectable_label(i == cur, n).clicked() {
                    acts.push(PaletteAct::Select(i));
                }
            }
        });

    if let Some(buf) = st.renaming.as_mut() {
        let mut name = std::mem::take(buf);
        ui.horizontal(|ui| {
            let edit = ui.add(egui::TextEdit::singleline(&mut name).desired_width(130.0).char_limit(palette::MAX_NAME_CHARS));
            st.layout.palette_name_field = Some(edit.rect);
            if !edit.has_focus() && !edit.lost_focus() {
                edit.request_focus();
            }
            let ok = ui.button("OK");
            st.layout.palette_rename_ok = Some(ok.rect);
            let cancel = ui.button("Cancel");
            let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            let escape = ui.input(|i| i.key_pressed(egui::Key::Escape));
            if ok.clicked() || enter {
                acts.push(PaletteAct::Rename(name.clone()));
            } else if cancel.clicked() || escape {
                acts.push(PaletteAct::CancelRename);
            }
        });
        if let Some(buf) = st.renaming.as_mut() {
            *buf = name;
        }
    } else {
        ui.horizontal(|ui| {
            let new = ui.small_button("New").on_hover_text("Start an empty palette");
            st.layout.palette_new = Some(new.rect);
            if new.clicked() {
                acts.push(PaletteAct::New);
            }
            let rename = ui.small_button("Rename");
            st.layout.palette_rename = Some(rename.rect);
            if rename.clicked() {
                acts.push(PaletteAct::StartRename);
            }
            let delete = ui.small_button("Delete").on_hover_text("Delete this palette (the last one is only emptied)");
            st.layout.palette_delete = Some(delete.rect);
            if delete.clicked() {
                acts.push(PaletteAct::Delete);
            }
        });
    }

    // Save the current colour and texture.
    ui.horizontal(|ui| {
        let tex = st.tile_texture(ctx, ed.texture, ed.brush_rgb);
        let (rect, _) = ui.allocate_exact_size(vec2(24.0, 24.0), Sense::hover());
        ui.painter().image(tex, rect, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE);
        let add = ui
            .button("Save current")
            .on_hover_text("Adds the current colour together with the selected texture to this palette");
        st.layout.palette_add = Some(add.rect);
        if add.clicked() {
            acts.push(PaletteAct::Add);
        }
    });
    if !st.palette_note.is_empty() {
        ui.label(RichText::new(st.palette_note.clone()).weak().small());
    }

    let entries = st.palettes.current().entries.clone();
    if entries.is_empty() {
        return;
    }
    egui::ScrollArea::vertical().id_salt("palette_entries").max_height(150.0).auto_shrink([false, true]).show(ui, |ui| {
        egui::Grid::new("palette_grid").spacing([4.0, 4.0]).min_col_width(0.0).show(ui, |ui| {
            for (i, e) in entries.iter().enumerate() {
                let (rect, resp) = ui.allocate_exact_size(vec2(24.0, 24.0), Sense::click());
                st.layout.palette_entries.push(rect);
                let tex = st.tile_texture(ctx, e.texture, e.rgb);
                ui.painter().image(tex, rect, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE);
                let stroke = if ed.brush_rgb == e.rgb && ed.texture == e.texture {
                    Stroke::new(2.5, ui.visuals().selection.stroke.color)
                } else {
                    Stroke::new(1.0, Color32::from_black_alpha(120))
                };
                ui.painter().rect_stroke(rect, 3.0, stroke, egui::StrokeKind::Inside);
                let tip = format!("{}  {}\nClick to use, right click to remove", e.hex(), texture::name(e.texture));
                let resp = resp.on_hover_text(tip);
                if resp.clicked() {
                    ed.set_brush_rgb(e.rgb);
                    ed.set_texture(e.texture);
                }
                resp.context_menu(|ui| {
                    if ui.button("Remove from palette").clicked() {
                        acts.push(PaletteAct::Remove(i));
                        ui.close();
                    }
                });
                if (i + 1) % 8 == 0 {
                    ui.end_row();
                }
            }
        });
    });
}

/// `rect` shrunk to the shape of a picture of `aspect` (w, h), centred.
fn fit_rect(rect: egui::Rect, aspect: (f32, f32)) -> egui::Rect {
    let big = aspect.0.max(aspect.1).max(1.0);
    let size = vec2(rect.width() * aspect.0 / big, rect.height() * aspect.1 / big);
    egui::Rect::from_center_size(rect.center(), size)
}

/// Draws every visible node (icon and name) over the map.
fn nodes_layer(ctx: &egui::Context, ed: &mut Editor, st: &mut UiState) {
    let ppp = ctx.pixels_per_point();
    let over_ui = ctx.is_pointer_over_egui();
    if ed.placing_node && !over_ui {
        ctx.set_cursor_icon(egui::CursorIcon::Crosshair);
    } else if !over_ui && ed.cursor_px.is_some_and(|(x, y)| ed.node_at(x, y).is_some()) {
        ctx.set_cursor_icon(if ed.node_dragging() {
            egui::CursorIcon::Grabbing
        } else {
            egui::CursorIcon::PointingHand
        });
    }
    if !ed.show_nodes && !ed.placing_node {
        return;
    }
    let avail = st.map_area;
    let painter = ctx
        .layer_painter(egui::LayerId::new(egui::Order::Background, egui::Id::unique("nodes")))
        .with_clip_rect(avail);
    let uv = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));

    if ed.show_nodes {
        let open = ed.open_node_id();
        let nodes: Vec<_> = ed.world.nodes().to_vec();
        for n in &nodes {
            let Some(s) = ed.node_screen(n) else { continue };
            let size = s.size as f32 / ppp * st.icon_scale;
            let centre = egui::pos2(s.centre.0 as f32 / ppp, s.centre.1 as f32 / ppp);
            // Skip nodes whose icon and label are entirely off screen.
            let reach = egui::Rect::from_center_size(centre, vec2(size + 400.0, size + 60.0));
            if !reach.intersects(avail) {
                continue;
            }
            let tex = st.icon_tex(ctx, &ed.world, &n.icon);
            let rect = fit_rect(egui::Rect::from_center_size(centre, vec2(size, size)), tex.aspect);
            painter.image(tex.id(size), rect, uv, Color32::WHITE);
            st.name_obstacles.push(rect.expand(1.0));
            if open == Some(n.id) {
                painter.rect_stroke(
                    rect.expand(3.0),
                    4.0,
                    Stroke::new(2.0, Color32::from_rgb(120, 200, 255)),
                    egui::StrokeKind::Outside,
                );
            }
            if !n.name.is_empty() {
                st.name_labels.push(NameLabel {
                    text: n.name.clone(),
                    anchor: egui::pos2(centre.x, centre.y + size * 0.5 + 2.0),
                    align: Align2::CENTER_TOP,
                    size: 13.0 * st.text_scale,
                    priority: 2,
                });
            }
        }
    }

    // A faint copy of the icon follows the mouse while placing.
    if ed.placing_node && !over_ui {
        if let Some((x, y)) = ed.cursor_px {
            let tex = st.icon_tex(ctx, &ed.world, &ed.default_icon);
            let size = 32.0;
            let rect = fit_rect(
                egui::Rect::from_center_size(egui::pos2(x as f32 / ppp, y as f32 / ppp), vec2(size, size)),
                tex.aspect,
            );
            painter.image(tex.id(size), rect, uv, Color32::from_white_alpha(150));
        }
    }
}

/// The Nodes tool without an open node: nodes listed in folders.
fn node_list_panel(ui: &mut egui::Ui, ed: &mut Editor, st: &mut UiState) {
    let ctx = &ui.ctx().clone();
    st.layout.node_folder_heads.clear();
    st.layout.node_folder_deletes.clear();
    st.layout.node_rows.clear();
    let mut open = true;
    sidebar_title(ui, "Back to colors", &mut open);
    if !open {
        st.show_node = false;
    }
    ui.horizontal(|ui| {
        ui.add(
            egui::TextEdit::singleline(&mut st.node_filter)
                .hint_text("Filter by name or tag")
                .desired_width(150.0),
        );
        let new = ui.button("New folder");
        st.layout.node_new_folder = Some(new.rect);
        if new.clicked() {
            let n = ed.world.node_folders().len() + 1;
            if let Some(id) = ed.world.add_node_folder(&format!("Folder {n}")) {
                ed.node_folder = id;
            }
        }
    });
    ui.separator();
    st.layout.tag_list.clear();
    st.layout.tag_head = None;
    let counts = ed.world.tag_counts();
    if !counts.is_empty() {
        let head = ui
            .selectable_label(false, RichText::new(format!("{} Tags ({})", if st.tags_collapsed { ">" } else { "v" }, counts.len())).strong())
            .on_hover_text("Show or hide the tag list");
        st.layout.tag_head = Some(head.rect);
        if head.clicked() {
            st.tags_collapsed = !st.tags_collapsed;
        }
        ui.horizontal_wrapped(|ui| {
            if st.tags_collapsed {
                return;
            }
            for (t, n) in &counts {
                let on = st.node_filter.trim().trim_start_matches('#').eq_ignore_ascii_case(t);
                let b = ui.selectable_label(on, format!("#{t} ({n})")).on_hover_text("Click to list only nodes with this tag");
                st.layout.tag_list.push(b.rect);
                if b.clicked() {
                    st.node_filter = if on { String::new() } else { t.clone() };
                }
            }
        });
        ui.separator();
    }
    let filter = st.node_filter.trim().trim_start_matches('#').to_lowercase();
    let matches = |n: &depthmap_core::Node| {
        filter.is_empty()
            || n.name.to_lowercase().contains(&filter)
            || n.tags.iter().any(|t| t.to_lowercase().contains(&filter))
    };
    let folders: Vec<(u32, String, bool)> =
        ed.world.node_folders().iter().map(|f| (f.id, f.name.clone(), f.expanded)).collect();
    let mut remove_folder = None;
    let mut open_node = None;
    let mut drop_node: Option<(depthmap_core::NodeId, u32)> = None;
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        drag_autoscroll(ui);
        for (fi, (fid, fname, expanded)) in folders.iter().enumerate() {
            let rows: Vec<(depthmap_core::NodeId, String, Vec<String>, Icon)> = ed
                .world
                .nodes()
                .iter()
                .filter(|n| ed.world.node_folder_index(n) == fi && matches(n))
                .map(|n| (n.id, n.name.clone(), n.tags.clone(), n.icon.clone()))
                .collect();
            if !filter.is_empty() && rows.is_empty() {
                continue;
            }
            let shown = *expanded || !filter.is_empty();
            ui.horizontal(|ui| {
                let head = ui
                    .selectable_label(
                        ed.node_folder == *fid,
                        format!("{} {} ({})", if shown { "v" } else { ">" }, fname, rows.len()),
                    )
                    .on_hover_text("Click to open / close. New nodes go in the selected folder. Right click to rename");
                st.layout.node_folder_heads.push(head.rect);
                if let Some(DragItem::Node(n)) = drop_on(ui, &head) {
                    drop_node = Some((n, *fid));
                }
                head.context_menu(|ui| {
                    ui.label("Folder name");
                    let mut name = fname.clone();
                    if ui.add(egui::TextEdit::singleline(&mut name).desired_width(160.0)).changed() {
                        ed.world.rename_node_folder(*fid, &name);
                    }
                });
                if head.clicked() {
                    ed.node_folder = *fid;
                    ed.world.set_node_folder_open(*fid, !expanded);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let del = ui
                        .add_enabled(fi > 0, egui::Button::new("X").small())
                        .on_hover_text("Delete this folder (its nodes move to the first folder)");
                    st.layout.node_folder_deletes.push(del.rect);
                    if del.clicked() {
                        remove_folder = Some(*fid);
                    }
                });
            });
            if !shown {
                continue;
            }
            for (id, name, tags, icon) in rows {
                ui.horizontal(|ui| {
                    ui.add_space(16.0);
                    let tex = st.icon_tex(ctx, &ed.world, &icon);
                    let (rect, _) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::hover());
                    ui.painter().image(
                        tex.id(18.0),
                        fit_rect(rect, tex.aspect),
                        egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                        Color32::WHITE,
                    );
                    let label = if name.is_empty() { "(unnamed)".to_string() } else { name };
                    let r = drag_label(ui, false, label, DragItem::Node(id))
                        .on_hover_text("Click to open it and go there; drag it onto a folder to move it");
                    st.layout.node_rows.push(r.rect);
                    if r.clicked() {
                        open_node = Some(id);
                    }
                    if !tags.is_empty() {
                        let list: Vec<String> = tags.iter().map(|t| format!("#{t}")).collect();
                        ui.label(RichText::new(list.join(" ")).weak().small());
                    }
                });
            }
        }
    });
    if let Some((id, folder)) = drop_node {
        ed.move_node_to_folder(id, folder);
    }
    if let Some(id) = remove_folder {
        ed.world.remove_node_folder(id);
        if ed.node_folder == id {
            ed.node_folder = depthmap_core::node::DEFAULT_FOLDER;
        }
    }
    if let Some(id) = open_node {
        ed.open_node(id);
        ed.centre_on_node(id);
    }
}

/// The open node, edited in the right sidebar.
fn node_panel(ui: &mut egui::Ui, ed: &mut Editor, st: &mut UiState) {
    let ctx = &ui.ctx().clone();
    st.layout.node_icons.clear();
    st.layout.node_done = None;
    st.layout.node_delete = None;
    st.layout.node_cancel = None;
    st.layout.node_import = None;
    st.layout.node_snaps.clear();
    st.layout.node_tag_chips.clear();
    st.layout.node_tag_input = None;
    st.layout.node_tag_add = None;
    let Some(id) = ed.open_node_id() else {
        st.focus_node = None;
        return;
    };
    let Some(mut node) = ed.world.node(id).cloned() else {
        ed.close_node(false);
        return;
    };
    if st.focus_node.is_none() && st.seen_icons_rev != ed.icons_revision {
        // Opening a node: a new one gets the keyboard in its name field.
        st.focus_node = (node.name.is_empty()).then_some(id);
    }
    st.refresh_icon_names(ed);

    let (mut done, mut delete, mut cancel) = (false, false, false);
    let mut chosen: Option<Icon> = None;
    let mut import = false;
    let names = st.icon_names.clone();
    let mut thumbs: Vec<(Icon, IconTex)> = Vec::new();
    for i in 1..=BUILTIN_COUNT {
        let icon = Icon::Builtin(i);
        let t = st.icon_tex(ctx, &ed.world, &icon);
        thumbs.push((icon, t));
    }
    for name in &names {
        let icon = Icon::Custom(name.clone());
        // Icons from the folder that this map has not loaded yet are drawn
        // from the file; only chosen ones are stored in the map.
        let t = if ed.world.custom_icon(name).is_some() {
            st.icon_tex(ctx, &ed.world, &icon)
        } else {
            st.icon_tex_from_file(ctx, &ed.icons_dir, name)
        };
        thumbs.push((icon, t));
    }
    let focus = st.focus_node == Some(id);

    plain(ui, |ui| {
            ui.label(RichText::new("Name").strong());
            let name = ui.add(
                egui::TextEdit::singleline(&mut node.name)
                    .hint_text("Shown under the node")
                    .char_limit(MAX_NAME_CHARS)
                    .desired_width(f32::INFINITY),
            );
            if focus {
                name.request_focus();
            }
            ui.label(RichText::new("Description").strong());
            ui.add(
                egui::TextEdit::multiline(&mut node.description)
                    .hint_text("Notes about this place")
                    .char_limit(MAX_DESCRIPTION_CHARS)
                    .desired_rows(14)
                    .desired_width(f32::INFINITY),
            );

            ui.separator();
            ui.horizontal(|ui| {
                ui.label(RichText::new("Folder").strong());
                let cur = ed
                    .world
                    .node_folders()
                    .iter()
                    .find(|f| f.id == node.folder)
                    .map_or("Nodes".to_string(), |f| f.name.clone());
                egui::ComboBox::from_id_salt("node_folder_pick").selected_text(cur).show_ui(ui, |ui| {
                    for f in ed.world.node_folders() {
                        if ui.selectable_label(node.folder == f.id, &f.name).clicked() {
                            node.folder = f.id;
                        }
                    }
                });
            });
            ui.label(RichText::new("Tags").strong());
            ui.horizontal_wrapped(|ui| {
                let mut remove = None;
                for (i, t) in node.tags.iter().enumerate() {
                    let chip = ui.small_button(format!("{t}  x")).on_hover_text("Remove this tag");
                    st.layout.node_tag_chips.push(chip.rect);
                    if chip.clicked() {
                        remove = Some(i);
                    }
                }
                if let Some(i) = remove {
                    node.tags.remove(i);
                }
            });
            st.layout.tag_suggestions.clear();
            ui.horizontal(|ui| {
                let input = ui.add(
                    egui::TextEdit::singleline(&mut st.tag_input)
                        .hint_text("Add a tag")
                        .char_limit(depthmap_core::node::MAX_TAG_CHARS)
                        .desired_width(140.0),
                );
                st.layout.node_tag_input = Some(input.rect);
                let add = ui.button("Add");
                st.layout.node_tag_add = Some(add.rect);
                let enter = input.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if (add.clicked() || enter) && !st.tag_input.trim().is_empty() {
                    node.tags.push(std::mem::take(&mut st.tag_input));
                    if enter {
                        input.request_focus();
                    }
                }
            });
            // Tags already used in this map that fit what is typed.
            let typed = st.tag_input.trim().trim_start_matches('#').to_lowercase();
            let fits: Vec<String> = ed
                .world
                .tags_in_folder(node.folder, node.id)
                .into_iter()
                .map(|(t, _)| t)
                .filter(|t| {
                    let l = t.to_lowercase();
                    l.contains(&typed) && !node.tags.iter().any(|x| x.to_lowercase() == l)
                })
                .take(8)
                .collect();
            if !fits.is_empty() {
                ui.horizontal_wrapped(|ui| {
                    for t in fits {
                        let b = ui.small_button(format!("#{t}")).on_hover_text("Add this tag");
                        st.layout.tag_suggestions.push(b.rect);
                        if b.clicked() {
                            node.tags.push(t);
                            st.tag_input.clear();
                        }
                    }
                });
            }

            ui.separator();
            ui.horizontal(|ui| {
                ui.label(RichText::new("Icon").strong());
                let label = match &node.icon {
                    Icon::Builtin(i) => icons::builtin_name(*i).to_string(),
                    Icon::Custom(n) => n.clone(),
                };
                ui.label(RichText::new(label).weak());
            });
            ui.scope(|ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
                    for (icon, tex) in &thumbs {
                        let (rect, resp) = ui.allocate_exact_size(vec2(40.0, 40.0), Sense::click());
                        st.layout.node_icons.push(rect);
                        let selected = node.icon == *icon;
                        if selected {
                            ui.painter().rect_filled(rect, 4.0, ui.visuals().selection.bg_fill);
                        } else if resp.hovered() {
                            ui.painter().rect_filled(rect, 4.0, Color32::from_white_alpha(25));
                        }
                        ui.painter().image(
                            tex.id(32.0),
                            fit_rect(rect.shrink(4.0), tex.aspect),
                            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                            Color32::WHITE,
                        );
                        let tip = match icon {
                            Icon::Builtin(i) => icons::builtin_name(*i).to_string(),
                            Icon::Custom(n) => n.clone(),
                        };
                        if resp.on_hover_text(tip).clicked() {
                            chosen = Some(icon.clone());
                        }
                    }
                });
            });
            let imp = ui
                .button("Import PNG...")
                .on_hover_text(format!("Adds PNG files to {}", ed.icons_dir.display()));
            st.layout.node_import = Some(imp.rect);
            import = imp.clicked();

            ui.separator();
            ui.horizontal(|ui| {
                ui.label(RichText::new("Size").strong());
                ui.add(
                    egui::Slider::new(&mut node.scale, MIN_SCALE..=MAX_SCALE)
                        .logarithmic(true)
                        .custom_formatter(|v, _| format!("{v:.2}×")),
                )
                .on_hover_text("Icon size relative to one cell of this node's depth");
                if ui.small_button("1×").clicked() {
                    node.scale = 1.0;
                }
            });
            ui.horizontal(|ui| {
                ui.label(RichText::new("Sits on").strong());
                for snap in depthmap_core::node::Snap::ALL {
                    let r = ui.selectable_label(node.snap == snap, snap.name()).on_hover_text(snap.hint());
                    st.layout.node_snaps.push(r.rect);
                    if r.clicked() {
                        node.snap = snap;
                        ed.node_snap = snap;
                    }
                }
            });

            ui.separator();
            ui.horizontal(|ui| {
                let d = ui.add_sized(
                    [80.0, 28.0],
                    egui::Button::new(RichText::new("Done").strong()).fill(ui.visuals().selection.bg_fill),
                );
                st.layout.node_done = Some(d.rect);
                done = d.clicked();
                let x = ui.add_sized([80.0, 28.0], egui::Button::new("Delete"));
                st.layout.node_delete = Some(x.rect);
                delete = x.clicked();
                let c = ui
                    .add_sized([80.0, 28.0], egui::Button::new("Cancel"))
                    .on_hover_text("Throw away what you changed since opening this node");
                st.layout.node_cancel = Some(c.rect);
                cancel = c.clicked();
            });
        });

    if focus {
        st.focus_node = None;
    }
    if let Some(icon) = chosen {
        ed.choose_icon(icon);
        if let Some(n) = ed.world.node(id) {
            node.icon = n.icon.clone(); // a failed load keeps the old icon
        }
    }
    node.resnap(); // a new size or snapping may move it from a centre to a corner
    ed.update_open_node(node);
    if import {
        st.request(Command::ImportIcons, false);
    }
    if delete {
        ed.delete_open_node();
    } else if cancel {
        ed.close_node(false);
    } else if done {
        ed.close_node(true);
    }
}

/// `1234567` -> `1,234,567`.
pub fn grouped(n: i64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// The Map depth dialog: add or remove zoom levels of the open map.
/// Regions, routes and nodes as drawn over the map (also used by the image
/// export, which draws them onto its own texture).
pub fn draw_map_overlays(ctx: &egui::Context, ed: &mut Editor, st: &mut UiState) {
    st.name_labels.clear();
    st.name_obstacles.clear();
    zones_layer(ctx, ed, st);
    routes_layer(ctx, ed, st);
    nodes_layer(ctx, ed, st);
    names_layer(ctx, st);
}

/// The export settings, in the right sidebar (the picture is in the middle).
/// The picture in the middle of the export page.
fn export_preview_page(ctx: &egui::Context, st: &mut UiState) {
    let area = st.map_area;
    let ppp = ctx.pixels_per_point();
    st.export_preview_max = ((area.width().max(area.height()) * ppp) as u32).clamp(256, 1800);
    egui::Area::new(egui::Id::unique("export_page"))
        .order(egui::Order::Background)
        .fixed_pos(area.min)
        .constrain(false)
        .show(ctx, |ui| {
            ui.set_clip_rect(area);
            let (rect, _) = ui.allocate_exact_size(area.size(), Sense::hover());
            ui.painter().rect_filled(rect, 0.0, Color32::from_gray(24));
            let inner = rect.shrink(20.0);
            st.layout.export_preview = Some(inner);
            match (&st.export_preview, &st.export_preview_error) {
                (Some(p), _) => {
                    let fit = (inner.width() / p.size.0 as f32).min(inner.height() / p.size.1 as f32);
                    let shown = egui::Rect::from_center_size(inner.center(), vec2(p.size.0 as f32 * fit, p.size.1 as f32 * fit));
                    ui.painter().rect_filled(shown, 0.0, Color32::from_gray(40));
                    ui.painter().image(
                        p.tex.id(),
                        shown,
                        egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                        Color32::WHITE,
                    );
                }
                (None, Some(e)) => {
                    ui.painter().text(inner.center(), Align2::CENTER_CENTER, format!("No preview: {e}"), egui::FontId::proportional(16.0), Color32::GRAY);
                }
                (None, None) => {
                    ui.painter().text(inner.center(), Align2::CENTER_CENTER, "Preparing preview...", egui::FontId::proportional(16.0), Color32::GRAY);
                }
            }
        });
}

fn export_panel(root: &mut egui::Ui, ed: &mut Editor, st: &mut UiState) {
    use crate::export::{ExportArea, MAX_PX_PER_CELL, MIN_PX_PER_CELL, plan};
    st.layout.export_button = None;
    let Some(mut o) = st.export_dialog else { return };
    let ctx = root.ctx().clone();
    let (mut go, mut close) = (false, ctx.input(|i| i.key_pressed(egui::Key::Escape)));
    let bounded = ed.spec().is_bounded();
    egui::Panel::right("export_side")
        .resizable(false)
        .exact_size(320.0)
        .show(root, |ui| {
            ui.add_space(8.0);
            ui.label(RichText::new("Export image").strong().size(18.0));
            ui.separator();
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            // A small copy of the picture, redone when anything it shows changes
            // (not while a slider is being dragged).
            let key = format!(
                "{o:?}|{}|{:?}|{:?}|{}|{}|{:?}",
                st.export_preview_max,
                ed.camera,
                ed.viewport,
                ed.world.revision(),
                ed.world.meta_clock(),
                ed.selection().and_then(|s| s.bounds())
            );
            let dragging = ui.input(|i| i.pointer.any_down());
            if !dragging && st.export_preview_done.as_ref() != Some(&key) {
                st.export_preview_wanted = Some(key);
            }
            ui.add_space(4.0);
            ui.label("Area");
            st.layout.export_areas.clear();
            ui.horizontal_wrapped(|ui| {
                for a in ExportArea::ALL {
                    let enabled = match a {
                        ExportArea::WholeMap => bounded,
                        ExportArea::Region => !ed.world.zones().is_empty(),
                        _ => true,
                    };
                    let r = ui.add_enabled_ui(enabled, |ui| ui.radio_value(&mut o.area, a, a.name())).inner;
                    st.layout.export_areas.push(r.rect);
                }
            });
            let zones: Vec<String> = ed.world.zones().iter().map(|z| z.name.clone()).collect();
            if o.region >= zones.len() {
                o.region = 0;
            }
            if o.area == ExportArea::Region || o.mask_to_region {
                ui.horizontal(|ui| {
                    ui.label("Region");
                    egui::ComboBox::from_id_salt("export_region")
                        .selected_text(zones.get(o.region).cloned().unwrap_or_default())
                        .show_ui(ui, |ui| {
                            for (i, n) in zones.iter().enumerate() {
                                ui.selectable_value(&mut o.region, i, n);
                            }
                        });
                });
            }
            st.layout.export_mask = None;
            ui.add_enabled_ui(!zones.is_empty(), |ui| {
                let r = ui.checkbox(&mut o.mask_to_region, "Transparent outside the region");
                st.layout.export_mask = Some(r.rect);
            });
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label("Layer (depth)");
                ui.add(egui::DragValue::new(&mut o.depth).range(0..=ed.spec().max_depth).speed(0.1));
            });
            ui.horizontal(|ui| {
                ui.label("Pixels per cell");
                ui.add(
                    egui::DragValue::new(&mut o.px_per_cell)
                        .range(MIN_PX_PER_CELL..=MAX_PX_PER_CELL)
                        .speed(0.5),
                );
                for p in [8, 16, 32, 64] {
                    if ui.small_button(p.to_string()).clicked() {
                        o.px_per_cell = p;
                    }
                }
            });
            ui.add_space(4.0);
            ui.label("Draw on top");
            ui.horizontal_wrapped(|ui| {
                ui.checkbox(&mut o.regions, "Regions");
                ui.checkbox(&mut o.routes, "Routes");
                ui.checkbox(&mut o.nodes, "Nodes");
                ui.checkbox(&mut o.grid, "Grid lines");
                ui.checkbox(&mut o.parent_layer, "Faded layer above");
            });
            // Which nesting level of regions to draw (like the Regions panel's "Level shown").
            st.layout.export_level = None;
            if o.regions {
                let levels = (0..ed.world.zones().len()).map(|i| ed.world.zone_level(i)).max().unwrap_or(0) as u32 + 1;
                if o.zone_level.is_some_and(|l| l >= levels) {
                    o.zone_level = None;
                }
                ui.horizontal(|ui| {
                    ui.label("Region level");
                    let text = o.zone_level.map_or("All".to_string(), |l| l.to_string());
                    let combo = egui::ComboBox::from_id_salt("export_zone_level").selected_text(text).show_ui(ui, |ui| {
                        ui.selectable_value(&mut o.zone_level, None, "All");
                        for l in 0..levels {
                            ui.selectable_value(&mut o.zone_level, Some(l), l.to_string());
                        }
                    });
                    st.layout.export_level = Some(combo.response.rect);
                });
            }
            ui.add_space(4.0);
            st.layout.export_icon_slider = None;
            st.layout.export_text_slider = None;
            ui.horizontal(|ui| {
                ui.label("Icon size");
                let s = ui.add(egui::Slider::new(&mut o.icon_pct, crate::export::MIN_ICON_PCT..=crate::export::MAX_ICON_PCT).suffix("%"));
                st.layout.export_icon_slider = Some(s.rect);
            });
            ui.horizontal(|ui| {
                ui.label("Text size");
                let s = ui.add(egui::Slider::new(&mut o.text_pct, crate::export::MIN_TEXT_PCT..=crate::export::MAX_TEXT_PCT).suffix("%"));
                st.layout.export_text_slider = Some(s.rect);
            });
            ui.add_space(4.0);
            ui.separator();
            ui.label(RichText::new("Presets").strong());
            st.layout.preset_rows.clear();
            st.layout.preset_deletes.clear();
            let mut apply = None;
            let mut delete = None;
            for (i, p) in st.export_presets.iter().enumerate() {
                ui.horizontal(|ui| {
                    let r = ui.selectable_label(false, &p.name).on_hover_text("Use these settings");
                    st.layout.preset_rows.push(r.rect);
                    if r.clicked() {
                        apply = Some(i);
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let d = ui.add(egui::Button::new("X").small()).on_hover_text("Delete this preset");
                        st.layout.preset_deletes.push(d.rect);
                        if d.clicked() {
                            delete = Some(i);
                        }
                    });
                });
            }
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut st.preset_name).hint_text("Preset name").desired_width(150.0));
                let b = ui
                    .add_enabled(!st.preset_name.trim().is_empty(), egui::Button::new("Save preset"))
                    .on_hover_text("Keep these settings under that name");
                st.layout.preset_save = Some(b.rect);
                if b.clicked() {
                    let p = crate::export::Preset::from_options(&st.preset_name, &o, ed);
                    if !p.name.is_empty() {
                        st.export_presets.retain(|q| q.name != p.name);
                        st.export_presets.push(p);
                        st.preset_name.clear();
                        st.save_presets();
                    }
                }
            });
            if let Some(i) = apply {
                match st.export_presets[i].options(ed) {
                    Ok(opts) => o = opts,
                    Err(e) => ed.status = e,
                }
            }
            if let Some(i) = delete {
                st.export_presets.remove(i);
                st.save_presets();
            }
            ui.separator();
            let result = plan(ed, &o);
            match &result {
                Ok(p) => {
                    ui.label(format!(
                        "Image: {} \u{d7} {} px  ({:.1} MB uncompressed)",
                        p.size_px.0,
                        p.size_px.1,
                        p.megabytes()
                    ));
                }
                Err(e) => {
                    ui.colored_label(Color32::from_rgb(230, 90, 80), e);
                }
            }
            ui.horizontal(|ui| {
                let b = ui.add_enabled(result.is_ok(), egui::Button::new("Export..."));
                st.layout.export_button = Some(b.rect);
                go = b.clicked();
                close |= ui.button("Cancel").clicked();
            });
            });
        });
    st.export_dialog = Some(o);
    if go {
        st.last_export = Some(o);
        st.export_dialog = None;
        st.request(Command::ExportImage(o), false);
    } else if close {
        st.last_export = Some(o);
        st.export_dialog = None;
    }
}

fn depth_window(ctx: &egui::Context, ed: &mut Editor, st: &mut UiState) {
    st.layout.depth_minus = None;
    st.layout.depth_plus = None;
    st.layout.depth_field = None;
    st.layout.depth_apply = None;
    st.layout.depth_cancel = None;
    let Some(mut depth) = st.depth_dialog else { return };
    let current = ed.spec().max_depth;
    let (chunks, nodes) = ed.world.depth_loss(depth);
    let loses = depth < current && (chunks > 0 || nodes > 0);
    let (mut apply, mut cancel) = (false, ctx.input(|i| i.key_pressed(egui::Key::Escape)));
    let (mut minus, mut plus, mut field, mut ok, mut no) = (None, None, None, None, None);

    egui::Window::new("Map depth")
        .constrain_to(st.map_area)
        .order(egui::Order::Foreground)
        .collapsible(false)
        .resizable(false)
        .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
        .show(ctx, |ui| {
            ui.set_width(340.0);
            ui.label("How many times the map can be zoomed into. Each level has 4 × 4 cells for every cell of the one above.");
            ui.horizontal(|ui| {
                let m = ui.add_enabled(depth > 0, egui::Button::new("−"));
                minus = Some(m.rect);
                if m.clicked() {
                    depth -= 1;
                }
                let f = ui.add(egui::DragValue::new(&mut depth).range(0..=MAX_DEPTH).speed(0.1));
                field = Some(f.rect);
                let p = ui.add_enabled(depth < MAX_DEPTH, egui::Button::new("+"));
                plus = Some(p.rect);
                if p.clicked() {
                    depth += 1;
                }
                ui.label(RichText::new(format!("(now {current})")).weak());
            });
            match ed.spec().extent(depth) {
                Some((w, h)) => {
                    ui.label(
                        RichText::new(format!(
                            "Finest layer: {} × {} cells ({})",
                            grouped(w),
                            grouped(h),
                            snap_label(depth)
                        ))
                        .weak(),
                    );
                }
                None => {
                    ui.label(RichText::new(format!("Finest layer: {}", snap_label(depth))).weak());
                }
            }
            if loses {
                ui.colored_label(
                    Color32::from_rgb(240, 120, 90),
                    format!(
                        "This deletes the finest {} level(s): {} chunks of drawing and {} nodes. \
                         It cannot be undone and clears the undo history.",
                        current - depth,
                        chunks,
                        nodes
                    ),
                );
            } else if depth < current {
                ui.label(RichText::new("Those levels are empty; nothing is lost.").weak());
            }
            ui.separator();
            ui.horizontal(|ui| {
                let label = if loses { "Delete and apply" } else { "Apply" };
                let a = ui.add_enabled(depth != current, egui::Button::new(RichText::new(label).strong()));
                ok = Some(a.rect);
                apply = a.clicked();
                let c = ui.button("Cancel");
                no = Some(c.rect);
                cancel |= c.clicked();
            });
        });
    st.layout.depth_minus = minus;
    st.layout.depth_plus = plus;
    st.layout.depth_field = field;
    st.layout.depth_apply = ok;
    st.layout.depth_cancel = no;

    if apply {
        ed.set_map_depth(depth);
        st.depth_dialog = None;
    } else if cancel {
        st.depth_dialog = None;
    } else {
        st.depth_dialog = Some(depth);
    }
}

fn new_map_window(ctx: &egui::Context, st: &mut UiState) {
    st.layout.new_presets.clear();
    st.layout.new_create = None;
    st.layout.new_cancel = None;
    let Some(mut form) = st.new_map else { return };
    let mut create = false;
    let mut cancel = ctx.input(|i| i.key_pressed(egui::Key::Escape));
    let mut rects = Vec::new();
    let mut create_rect = None;
    let mut cancel_rect = None;

    egui::Window::new("New map")
        .constrain_to(st.map_area)
        .order(egui::Order::Foreground)
        .collapsible(false)
        .resizable(false)
        .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
        .show(ctx, |ui| {
            ui.set_width(360.0);
            ui.label(RichText::new("Map size").strong());
            ui.label(
                RichText::new("Cells across the whole map, as seen fully zoomed out.")
                    .weak()
                    .small(),
            );
            ui.horizontal(|ui| {
                for n in [32u32, 64, 128, 256, 512, 1024] {
                    let selected = form.width == n && form.height == n;
                    let r = ui.selectable_label(selected, format!("{n}"));
                    rects.push(r.rect);
                    if r.clicked() {
                        form.width = n;
                        form.height = n;
                    }
                }
            });
            ui.horizontal(|ui| {
                ui.label("Width");
                ui.add(
                    egui::DragValue::new(&mut form.width)
                        .range(MIN_MAP_SIZE..=MAX_MAP_SIZE)
                        .speed(1.0),
                );
                ui.label("Height");
                ui.add(
                    egui::DragValue::new(&mut form.height)
                        .range(MIN_MAP_SIZE..=MAX_MAP_SIZE)
                        .speed(1.0),
                );
                ui.label("cells");
            });

            ui.separator();
            ui.label(RichText::new("Depth").strong());
            ui.label(
                RichText::new("How many times you can zoom into a cell to draw finer detail.")
                    .weak()
                    .small(),
            );
            let mut depths = form.depths;
            ui.spacing_mut().slider_width = 250.0;
            ui.add(egui::Slider::new(&mut depths, 0..=MAX_DEPTH));
            form.depths = depths;

            let spec = form.spec();
            if let Some((fw, fh)) = spec.finest_extent() {
                let per = depthmap_core::SUBDIV.pow(spec.max_depth as u32);
                ui.add_space(4.0);
                ui.label(
                    RichText::new(format!(
                        "Finest layer: {} × {} cells\n1 map cell = {} × {} cells at the deepest zoom",
                        grouped(fw),
                        grouped(fh),
                        grouped(per),
                        grouped(per)
                    ))
                    .weak(),
                );
            }

            ui.separator();
            ui.horizontal(|ui| {
                let c = ui.add_sized(
                    [140.0, 30.0],
                    egui::Button::new(RichText::new("Create").strong())
                        .fill(ui.visuals().selection.bg_fill),
                );
                create_rect = Some(c.rect);
                create = c.clicked();
                let x = ui.add_sized([100.0, 30.0], egui::Button::new("Cancel"));
                cancel_rect = Some(x.rect);
                cancel |= x.clicked();
            });
        });

    st.layout.new_presets = rects;
    st.layout.new_create = create_rect;
    st.layout.new_cancel = cancel_rect;
    if create {
        st.new_map = None;
        st.ready.push(Command::Create(form.spec()));
    } else if cancel {
        st.new_map = None;
    } else {
        st.new_map = Some(form);
    }
}

fn dialogs(ctx: &egui::Context, ed: &mut Editor, st: &mut UiState) {
    if let Some(cmd) = st.confirm.clone() {
        egui::Window::new("Unsaved changes")
        .constrain_to(st.map_area)
            .order(egui::Order::Foreground)
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.label(format!("\"{}\" has changes that are not saved.", ed.file_name()));
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    if ui.button("Save").clicked() {
                        st.confirm = None;
                        if ed.save() {
                            st.dispatch(cmd.clone());
                        } else {
                            // Untitled: pick a file first; the user then retries.
                            st.ready.push(Command::SaveAs);
                        }
                    }
                    if ui.button("Discard").clicked() {
                        st.confirm = None;
                        st.dispatch(cmd);
                    }
                    if ui.button("Cancel").clicked() {
                        st.confirm = None;
                    }
                });
            });
    }

    if let Some(r) = st.recovery.clone() {
        egui::Window::new("Restore unsaved work?")
        .constrain_to(st.map_area)
            .order(egui::Order::Foreground)
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.set_max_width(380.0);
                ui.label(format!("Depthmap kept a copy of \"{}\" with changes that were never saved.", r.name));
                if let Some(p) = &r.original {
                    ui.label(RichText::new(p.display().to_string()).weak().small());
                }
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    if ui.button("Restore").clicked() {
                        st.recovery = None;
                        st.ready.push(Command::RestoreRecovery);
                    }
                    let d = ui.button("Discard");
                    st.layout.recovery_discard = Some(d.rect);
                    if d.clicked() {
                        st.recovery = None;
                        st.ready.push(Command::DiscardRecovery);
                    }
                });
            });
    }

    if st.show_help {
        let filter = st.help_filter.trim().to_lowercase();
        let mut shown = 0;
        egui::Window::new("Keyboard shortcuts")
            .constrain_to(st.map_area)
            .open(&mut st.show_help)
            .resizable(true)
            .default_size([560.0, 520.0])
            .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label("Find");
                    ui.add(egui::TextEdit::singleline(&mut st.help_filter).hint_text("a key or an action").desired_width(220.0));
                });
                ui.separator();
                egui::ScrollArea::vertical().auto_shrink([false, false]).min_scrolled_height(300.0).show(ui, |ui| {
                    for (section, rows) in SHORTCUTS {
                        let rows: Vec<&(&str, &str)> = rows
                            .iter()
                            .filter(|(k, v)| {
                                filter.is_empty()
                                    || k.to_lowercase().contains(&filter)
                                    || v.to_lowercase().contains(&filter)
                                    || section.to_lowercase().contains(&filter)
                            })
                            .collect();
                        if rows.is_empty() {
                            continue;
                        }
                        shown += rows.len();
                        ui.add_space(4.0);
                        ui.label(RichText::new(*section).strong().size(15.0));
                        egui::Grid::new(*section).striped(true).num_columns(2).show(ui, |ui| {
                            for (k, v) in rows {
                                ui.label(RichText::new(*k).monospace());
                                ui.label(*v);
                                ui.end_row();
                            }
                        });
                    }
                    if shown == 0 {
                        ui.label("No shortcut matches.");
                    }
                });
            });
    }

    if st.show_about {
        egui::Window::new("About depthmap")
        .constrain_to(st.map_area)
            .open(&mut st.show_about)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.label("Multi-depth map editor.");
                ui.label(format!(
                    "Zoom ×{} into any cell to draw finer detail on top of the layer you started with.",
                    depthmap_core::SUBDIV
                ));
                ui.label(RichText::new(format!("Zoom range: {} to {}", format_zoom(MIN_ZOOM_LEVEL), format_zoom(MAX_ZOOM_LEVEL))).weak());
            });
    }
}

/// egui rendering on top of wgpu.
pub struct Gui {
    pub ctx: egui::Context,
    pub state: UiState,
    renderer: egui_wgpu::Renderer,
}

impl Gui {
    pub fn new(device: &wgpu::Device, target_format: wgpu::TextureFormat) -> Self {
        let ctx = egui::Context::default();
        setup_style(&ctx);
        Self {
            ctx,
            state: UiState::new(),
            renderer: egui_wgpu::Renderer::new(device, target_format, Default::default()),
        }
    }

    /// Runs one UI frame.
    pub fn run(&mut self, input: egui::RawInput, ed: &mut Editor) -> egui::FullOutput {
        let Self { ctx, state, .. } = self;
        ctx.run_ui(input, |ui| draw(ui, ed, state))
    }

    /// True while the pointer is over any panel or window (so clicks there
    /// must not paint).
    pub fn pointer_over_ui(&self) -> bool {
        self.ctx.is_pointer_over_egui()
            || self.state.confirm_open()
            || self.state.startup_open()
            || self.state.new_map_open()
    }

    /// Draws the UI into `target` on top of what is already there.
    pub fn paint(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        target: &wgpu::TextureView,
        size_in_pixels: [u32; 2],
        mut output: egui::FullOutput,
    ) {
        let pixels_per_point = output.pixels_per_point;
        let primitives = self.ctx.tessellate(std::mem::take(&mut output.shapes), pixels_per_point);
        // egui hands out texture updates exactly once; they must be consumed.
        let mut textures = std::mem::take(&mut output.textures_delta);
        for (id, deltas) in std::mem::take(&mut textures.set) {
            for delta in &deltas {
                self.renderer.update_texture(device, queue, id, delta);
            }
        }
        let screen = egui_wgpu::ScreenDescriptor { size_in_pixels, pixels_per_point };
        let mut encoder = device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("egui") });
        let extra = self
            .renderer
            .update_buffers(device, queue, &mut encoder, &primitives, &screen);
        {
            let pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("egui"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            self.renderer.render(&mut pass.forget_lifetime(), &primitives, &screen);
        }
        queue.submit(extra.into_iter().chain([encoder.finish()]));
        for id in &textures.free {
            self.renderer.free_texture(id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opening_a_specific_map_also_asks_before_discarding_work() {
        let mut st = UiState::new();
        st.request(Command::OpenPath(PathBuf::from("/maps/a.dmap")), true);
        assert!(st.confirm_open());
        assert!(st.take_commands().is_empty());
    }

    #[test]
    fn new_map_with_unsaved_work_asks_first_then_opens_the_dialog() {
        let mut st = UiState::new();
        st.request(Command::New, true);
        assert!(st.confirm_open() && !st.new_map_open());
    }

    #[test]
    fn grouped_numbers() {
        assert_eq!(grouped(7), "7");
        assert_eq!(grouped(1234), "1,234");
        assert_eq!(grouped(4_398_046_511_104), "4,398,046,511,104");
    }

    #[test]
    fn snap_label_shows_the_cell_size_of_each_depth() {
        assert_eq!(snap_label(0), "1 cell");
        assert_eq!(snap_label(1), "1/4 cell");
        assert_eq!(snap_label(3), "1/64 cell");
    }

    #[test]
    fn destructive_commands_ask_first_only_when_there_are_unsaved_changes() {
        let mut st = UiState::new();
        st.request(Command::New, false);
        assert!(st.take_commands().is_empty(), "New opens the dialog instead");
        assert!(st.new_map_open() && !st.confirm_open());

        st.request(Command::Open, true);
        assert!(st.confirm_open());
        assert!(st.take_commands().is_empty(), "must wait for the answer");

        // Saving never needs confirmation.
        let mut st = UiState::new();
        st.request(Command::SaveAs, true);
        assert_eq!(st.take_commands(), vec![Command::SaveAs]);
    }
}

/// Runs `f` on `ui` (lets a block keep the shape it had inside a window).
fn plain(ui: &mut egui::Ui, f: impl FnOnce(&mut egui::Ui)) {
    f(ui);
}

/// Title row of a panel that replaces the Colors sidebar; `open` turns false
/// when the button is pressed.
/// What a list row being dragged stands for.
#[derive(Clone, Copy)]
enum DragItem {
    Node(depthmap_core::NodeId),
    Route(usize),
    Region(u32),
}

/// A list row that can be clicked or picked up and dropped on a folder / region.
fn drag_label(ui: &mut egui::Ui, selected: bool, text: impl Into<egui::WidgetText>, item: DragItem) -> egui::Response {
    let r = ui.add(egui::Button::selectable(selected, text.into()).sense(Sense::click_and_drag()));
    r.dnd_set_drag_payload(item);
    r
}

/// The row dropped on `target` this frame, outlining `target` while one hovers it.
fn drop_on(ui: &egui::Ui, target: &egui::Response) -> Option<DragItem> {
    if target.dnd_hover_payload::<DragItem>().is_some() {
        let c = ui.visuals().selection.stroke.color;
        ui.painter().rect_stroke(target.rect.expand(1.0), 3.0, Stroke::new(2.0, c), egui::StrokeKind::Outside);
    }
    target.dnd_release_payload::<DragItem>().map(|p| *p)
}

/// While a row is being dragged, holding it near the top or bottom of the
/// scroll area scrolls the list that way (call first thing inside the area).
fn drag_autoscroll(ui: &egui::Ui) {
    let ctx = ui.ctx();
    if !egui::DragAndDrop::has_payload_of_type::<DragItem>(ctx) {
        return;
    }
    let Some(p) = ctx.pointer_latest_pos() else { return };
    const EDGE: f32 = 40.0;
    let r = ui.clip_rect();
    if !r.expand2(vec2(60.0, 0.0)).x_range().contains(p.x) {
        return;
    }
    let dy = if p.y < r.top() + EDGE {
        r.top() + EDGE - p.y
    } else if p.y > r.bottom() - EDGE {
        -(p.y - (r.bottom() - EDGE))
    } else {
        return;
    };
    ui.scroll_with_delta(vec2(0.0, dy.clamp(-60.0, 60.0) * 0.4));
    ctx.request_repaint();
}

fn sidebar_title(ui: &mut egui::Ui, back: &str, open: &mut bool) {
    ui.horizontal(|ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.small_button(back).clicked() {
                *open = false;
            }
        });
    });
    ui.separator();
}

/// The right sidebar: Colors, or Regions / Routes on top of it while their
/// tool is in use.
fn side_panel(root: &mut egui::Ui, ed: &mut Editor, st: &mut UiState) {
    if !(st.show_colors || st.show_regions || st.show_routes || st.show_shape || st.show_node) {
        clear_color_layout(st);
        clear_region_layout(st);
        clear_route_layout(st);
        clear_shape_layout(st);
        clear_node_layout(st);
        return;
    }
    egui::Panel::right("side")
        .resizable(false)
        .exact_size(280.0)
        .show(root, |ui| {
            // Node editor, then Shape, Regions and Routes, cover Colors in that order.
            let which = if st.show_node {
                0
            } else if st.show_shape {
                1
            } else if st.show_regions {
                2
            } else if st.show_routes {
                3
            } else {
                4
            };
            if which != 4 {
                clear_color_layout(st);
            }
            if which != 0 {
                clear_node_layout(st);
            }
            if which != 1 {
                clear_shape_layout(st);
            }
            if which != 2 {
                clear_region_layout(st);
            }
            if which != 3 {
                clear_route_layout(st);
            }
            match which {
                0 => {
                    if ed.open_node_id().is_some() {
                        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                            node_panel(ui, ed, st);
                        });
                    } else {
                        node_list_panel(ui, ed, st);
                    }
                }
                1 => shape_panel(ui, ed, st),
                2 => regions_window(ui, ed, st),
                3 => routes_window(ui, ed, st),
                _ => {
                    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                        colors_window(ui, ed, st);
                    });
                }
            }
        });
}

fn clear_shape_layout(st: &mut UiState) {
    st.layout.shapes.clear();
    st.layout.fills.clear();
    st.layout.border_toggle = None;
}

fn clear_node_layout(st: &mut UiState) {
    let l = &mut st.layout;
    l.node_folder_heads.clear();
    l.node_folder_deletes.clear();
    l.node_rows.clear();
    l.node_new_folder = None;
    l.node_tag_chips.clear();
    (l.node_tag_input, l.node_tag_add) = (None, None);
    l.node_icons.clear();
    l.node_snaps.clear();
    (l.node_done, l.node_delete, l.node_cancel, l.node_import) = (None, None, None, None);
}

fn clear_color_layout(st: &mut UiState) {
    st.layout.brush_styles.clear();
    st.layout.eraser_toggle = None;
    st.layout.select_kinds.clear();
    st.layout.select_all = None;
    st.layout.select_invert = None;
    st.layout.select_clear = None;
    st.layout.textures.clear();
    st.layout.tile_new = None;
    st.layout.tile_edit = None;
    // Nothing is drawn, so nothing can be clicked.
    let l = &mut st.layout;
    (l.sv_square, l.hue_bar, l.hex_field, l.palette_new) = (None, None, None, None);
    (l.palette_rename, l.palette_delete, l.palette_add) = (None, None, None);
    (l.palette_name_field, l.palette_rename_ok) = (None, None);
    l.rgb_fields.clear();
    l.swatches.clear();
    l.palette_entries.clear();
}

fn clear_region_layout(st: &mut UiState) {
    let l = &mut st.layout;
    (l.zone_new, l.zone_from_selection) = (None, None);
    l.zone_kinds.clear();
    l.zone_names.clear();
    l.zone_arrows.clear();
    (l.zone_sub_new, l.zone_parent, l.zone_level_combo) = (None, None, None);
    l.zone_deletes.clear();
}

fn clear_route_layout(st: &mut UiState) {
    st.layout.route_names.clear();
    st.layout.route_deletes.clear();
    st.layout.folder_heads.clear();
    st.layout.folder_deletes.clear();
}
