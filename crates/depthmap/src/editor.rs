//! Editor state and input logic. No GPU or window types in here, so it is
//! unit-testable.

use std::path::{Path, PathBuf};

use depthmap_core::camera::{BASE_PPC, MIN_PPC};
use depthmap_core::colors::DEFAULT_COLORS;
use depthmap_core::raster::{line_cells, square_cells};
use depthmap_core::stamp::Stamp;
use depthmap_core::selection::{
    RegionError, Rows, Selection, MAX_REGION_CELLS, region_of_same, region_of_same_everywhere,
    rows_cell_count,
};
use depthmap_core::shape::{Clip, shape_cells};
use depthmap_core::{
    Camera, Cell, CellEdit, EMPTY, Fill, History, Icon, MapSpec, Node, NodeId, Shape, ShapeStyle,
    World, icons, io, make_cell,
};
use depthmap_core::node::Snap;

/// Nodes are hidden when a cell of their depth is smaller than this on screen.
const MIN_NODE_CELL_PX: f64 = 2.0;
/// Icons are drawn at least this big (so zoomed-out nodes stay recognisable)
/// and never bigger than the maximum.
pub const MIN_NODE_ICON_PX: f64 = 18.0;
const MAX_NODE_ICON_PX: f64 = 1500.0;

/// Fraction of the window the whole map fills when fully zoomed out.
const FIT_MARGIN: f64 = 0.92;
/// Never zoom out past this, however large the map.
const MIN_FIT_PPC: f64 = 0.02;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tool {
    Paint,
    Erase,
}

/// Formats a number with at most two decimals and no trailing zeros.
fn trim_num(v: f64) -> String {
    let s = format!("{v:.2}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// How the brush lays down cells.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BrushStyle {
    /// Every cell the same.
    Solid,
    /// Every cell takes a random entry (colour and texture) of the current palette.
    PaletteMix,
    /// The brush colour, a little lighter or darker from cell to cell.
    Mottled,
    /// Only some cells of the brush are painted, at random.
    Spray,
    /// Every other cell, like a checkerboard.
    Dither,
}

impl BrushStyle {
    pub const ALL: [BrushStyle; 5] =
        [BrushStyle::Solid, BrushStyle::PaletteMix, BrushStyle::Mottled, BrushStyle::Spray, BrushStyle::Dither];

    pub fn name(self) -> &'static str {
        match self {
            BrushStyle::Solid => "Solid",
            BrushStyle::PaletteMix => "Palette mix",
            BrushStyle::Mottled => "Mottled",
            BrushStyle::Spray => "Spray",
            BrushStyle::Dither => "Dither",
        }
    }

    pub fn tip(self) -> &'static str {
        match self {
            BrushStyle::Solid => "Every cell gets the selected texture and colour",
            BrushStyle::PaletteMix => "Every cell gets a random entry (colour and texture) of the current palette",
            BrushStyle::Mottled => "The brush colour, slightly lighter or darker from cell to cell",
            BrushStyle::Spray => "Paints a random third of the cells under the brush (use a big brush)",
            BrushStyle::Dither => "Paints every other cell, like a checkerboard",
        }
    }
}

/// A stable pseudo-random number for a cell, so a stroke is repeatable and
/// two strokes differ by their seed.
fn cell_hash(seed: u32, x: i64, y: i64) -> u32 {
    let mut h = (x as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ (y as u64).wrapping_mul(0xC2B2_AE3D_27D4_EB4F)
        ^ (seed as u64).wrapping_mul(0x1656_67B1_9E37_79F9);
    h ^= h >> 32;
    h = h.wrapping_mul(0xD6E8_FEB8_6659_FD93);
    h ^= h >> 32;
    h as u32
}

/// The cell a style puts at `(x, y)`, or `None` to leave it alone.
fn styled_cell(style: BrushStyle, seed: u32, x: i64, y: i64, solid: Cell, variants: &[Cell]) -> Option<Cell> {
    if solid == EMPTY || variants.is_empty() && style != BrushStyle::Spray && style != BrushStyle::Dither {
        return Some(solid);
    }
    let h = cell_hash(seed, x, y);
    match style {
        BrushStyle::Solid => Some(solid),
        BrushStyle::PaletteMix | BrushStyle::Mottled => Some(variants[h as usize % variants.len()]),
        BrushStyle::Spray => (h % 100 < 33).then_some(solid),
        BrushStyle::Dither => ((x + y) & 1 == 0).then_some(solid),
    }
}

/// What the left mouse button does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolMode {
    /// Brush strokes.
    Paint,
    /// Bucket: replace a whole connected area of equal cells.
    Fill,
    /// Choose the area that painting is limited to.
    Select,
    /// Eyedropper: click a cell to copy its tile and colour, then go back to the brush.
    Pick,
    /// Mark out named regions (lasso, or click to grab connected tiles).
    Zone,
    /// Draw routes between nodes and bend them with extra points.
    Route,
    /// Click points to measure distances in cells.
    Measure,
    /// Drag out the chosen shape (the right mouse button always does).
    Shape,
    /// Click the map to place a node, click a node to edit it.
    Node,
}

/// How Select picks cells.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SelectKind {
    /// Drag a rectangle.
    Rectangle,
    /// Click: the connected area of identical cells.
    Contiguous,
    /// Click: every cell on this layer identical to the one clicked.
    Matching,
}

impl SelectKind {
    pub const ALL: [SelectKind; 3] = [SelectKind::Rectangle, SelectKind::Contiguous, SelectKind::Matching];

    pub fn name(self) -> &'static str {
        match self {
            SelectKind::Rectangle => "Rectangle",
            SelectKind::Contiguous => "Connected",
            SelectKind::Matching => "Same tiles",
        }
    }

    pub fn hint(self) -> &'static str {
        match self {
            SelectKind::Rectangle => "Drag a rectangle",
            SelectKind::Contiguous => "Click: the connected cells with the same colour and texture",
            SelectKind::Matching => "Click: every cell on this layer with the same colour and texture",
        }
    }
}

/// How the Region tool marks cells.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ZoneKind {
    /// Drag a freehand loop.
    Lasso,
    /// Click: the connected cells with the same colour and texture.
    Connected,
    /// Click: every cell of this layer with the same colour and texture.
    SameTiles,
}

impl ZoneKind {
    pub const ALL: [ZoneKind; 3] = [ZoneKind::Lasso, ZoneKind::Connected, ZoneKind::SameTiles];

    pub fn name(self) -> &'static str {
        match self {
            ZoneKind::Lasso => "Lasso",
            ZoneKind::Connected => "Smart: connected",
            ZoneKind::SameTiles => "Smart: same tiles",
        }
    }

    pub fn hint(self) -> &'static str {
        match self {
            ZoneKind::Lasso => "Drag a loop around the area (cells whose centre is inside)",
            ZoneKind::Connected => "Click a tile: grabs the connected tiles of the same kind (click empty floor to fill a room)",
            ZoneKind::SameTiles => "Click a tile: grabs every tile of that kind on this layer",
        }
    }
}

/// A lasso being dragged. Points are kept in cell units relative to `anchor`
/// (precise at any zoom) and in screen pixels (for drawing).
struct LassoDrag {
    depth: u8,
    anchor: (i64, i64),
    cells: Vec<(f64, f64)>,
    screen: Vec<(f64, f64)>,
    subtract: bool,
}

/// Biggest rectangle (in rows) a drag may select.
const MAX_RECT_ROWS: i64 = 1 << 18;

struct SelectDrag {
    depth: u8,
    anchor: (i64, i64),
}

pub struct Editor {
    pub world: World,
    pub history: History,
    /// Regions, routes, tiles and heights as of the last undo step.
    meta_base: depthmap_core::world::Meta,
    meta_seen: u64,
    pub camera: Camera,
    /// Texture id painted by the left button (`1..=TEXTURE_COUNT`).
    pub texture: u8,
    /// Colour painted by the left button. It enters the world's colour table
    /// only when a stroke actually starts, so picking colours is free.
    pub brush_rgb: [u8; 3],
    /// Brush radius in cells; the brush is a `(2r+1)²` square. Shape edges
    /// use it as their thickness.
    pub brush_half: i64,
    /// What the right mouse button draws (its thickness is `brush_half`).
    pub shape: Shape,
    pub fill: Fill,
    /// Also draw a solid edge around a patterned or solid shape.
    pub border: bool,
    /// Draw with the eraser instead of the texture (brush and shapes).
    pub eraser: bool,
    /// The next left click places a node.
    pub placing_node: bool,
    /// Icon given to new nodes (the last one picked or imported).
    pub default_icon: Icon,
    /// Draw nodes (and let clicks grab them).
    pub show_nodes: bool,
    /// Snapping given to new nodes.
    pub node_snap: Snap,
    /// Folder imported icons are copied to.
    pub icons_dir: PathBuf,
    /// Counts events that may change the list of available icons.
    pub icons_revision: u64,
    /// Folder drawn tiles are saved to, so they can be reused in other maps.
    pub tiles_dir: PathBuf,
    /// Counts events that may change the tile library folder.
    pub tiles_revision: u64,
    pub viewport: (f64, f64),
    /// Pixels at the (left, top, right, bottom) of the viewport that the
    /// interface covers; zooming out fits the map in what is left.
    pub insets: (f64, f64, f64, f64),
    pub cursor_px: Option<(f64, f64)>,
    /// File the map is saved to; `None` for an untitled map.
    pub path: Option<PathBuf>,
    pub status: String,
    saved_revision: u64,
    /// Last file successfully read or written, until taken (see
    /// [`Editor::take_touched_path`]).
    touched: Option<PathBuf>,
    stroke: Option<Tool>,
    stroke_cell: Cell,
    stroke_variants: Vec<Cell>,
    stroke_seed: u32,
    pub brush_style: BrushStyle,
    /// The colours and textures `PaletteMix` chooses from (the current palette).
    pub brush_mix: Vec<([u8; 3], u8)>,
    last_cell: Option<(i64, i64)>,
    panning: bool,
    shape_drag: Option<ShapeDrag>,
    shape_buf: Vec<(i64, i64)>,
    node_session: Option<NodeSession>,
    node_drag: Option<NodeDrag>,
    /// What the left mouse button does.
    pub tool: ToolMode,
    pub select_kind: SelectKind,
    /// The last copied area, and whether it is being placed (a preview
    /// follows the mouse; a click pastes it).
    pub clipboard: Option<Stamp>,
    pub pasting: bool,
    /// Saved stamps, kept as files in `stamps_dir`.
    pub stamps: Vec<Stamp>,
    pub stamps_dir: PathBuf,
    stamps_loaded: bool,
    /// The region the Region tool edits (index into `world.zones()`).
    pub zone_active: Option<usize>,
    pub zone_kind: ZoneKind,
    /// Region tool removes instead of adds (Shift flips it for one action).
    pub zone_subtract: bool,
    lasso: Option<LassoDrag>,
    /// The route the Route tool edits (index into `world.routes()`).
    pub route_active: Option<usize>,
    /// Folder that new routes go into.
    pub route_folder: usize,
    /// Id of the folder new nodes are listed in.
    pub node_folder: u32,
    /// A route being started: the node it leaves from.
    pub route_start: Option<depthmap_core::node::NodeId>,
    /// A via point being dragged: (route, point).
    route_drag: Option<(usize, usize)>,
    /// Points being measured, in cells of `measure_depth`.
    pub measure: Vec<(f64, f64)>,
    pub measure_depth: u8,
    selection: Option<Selection>,
    select_drag: Option<SelectDrag>,
}

/// The node whose popup is open. Edits go to the world live; closing the
/// popup records them as one undo step.
struct NodeSession {
    id: NodeId,
    /// The node as it was when the popup opened (`None` for a new node).
    original: Option<Node>,
    revision: u64,
}

struct NodeDrag {
    id: NodeId,
    original: Node,
    moved: bool,
}

/// Where a node is drawn: its centre and the side of its (square) icon, in
/// screen pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NodeScreen {
    pub centre: (f64, f64),
    pub size: f64,
}

/// The cell under the mouse, see [`Editor::hover_info`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HoverInfo {
    pub depth: u8,
    pub cell: (i64, i64),
    /// The cell one depth up that contains it (none at depth 0).
    pub parent: Option<(i64, i64)>,
    /// False when the mouse is outside the map.
    pub inside: bool,
}

impl HoverInfo {
    /// e.g. `d2 cell 13,7 in d1 3,1`
    pub fn text(&self) -> String {
        let mut t = format!("d{} cell {},{}", self.depth, self.cell.0, self.cell.1);
        if let Some((px, py)) = self.parent {
            t.push_str(&format!("  in d{} cell {},{}", self.depth - 1, px, py));
        }
        t
    }
}

/// A shape being dragged out with the right mouse button. It is applied to
/// the map live (so you see the real texture and pattern) and rewound and
/// redrawn whenever the mouse moves; releasing keeps it as one undo step.
struct ShapeDrag {
    depth: u8,
    anchor: (i64, i64),
    cell: Cell,
    /// Cells the current preview changed, with what they held before.
    edits: Vec<CellEdit>,
    /// World revision before the preview touched anything.
    revision: u64,
    /// Inputs of the last draw, to skip redrawing when nothing changed.
    key: Option<(u8, (i64, i64), (i64, i64), Clip, ShapeStyle)>,
}

impl Default for Editor {
    fn default() -> Self {
        Self::new()
    }
}

impl Editor {
    /// An editor on an empty, unbounded map.
    pub fn new() -> Self {
        Self::with_world(World::new())
    }

    /// An editor on an empty map of the given size and depth.
    pub fn with_spec(spec: MapSpec) -> Self {
        let mut e = Self::with_world(World::with_spec(spec));
        e.fit_view();
        e
    }

    fn with_world(world: World) -> Self {
        Self {
            saved_revision: world.revision(),
            world,
            history: History::new(),
            meta_base: World::new().meta(),
            meta_seen: 0,
            camera: Camera::new(),
            texture: 2,
            brush_rgb: DEFAULT_COLORS[2],
            brush_half: 0,
            shape: Shape::Rectangle,
            fill: Fill::Outline,
            border: false,
            eraser: false,
            placing_node: false,
            default_icon: Icon::default(),
            show_nodes: true,
            node_snap: Snap::Auto,
            icons_dir: crate::settings::custom_icons_dir(),
            icons_revision: 0,
            tiles_dir: crate::settings::custom_tiles_dir(),
            tiles_revision: 0,
            viewport: (1280.0, 720.0),
            insets: (0.0, 0.0, 0.0, 0.0),
            cursor_px: None,
            path: None,
            status: String::new(),
            touched: None,
            stroke: None,
            stroke_cell: EMPTY,
            stroke_variants: Vec::new(),
            stroke_seed: 1,
            brush_style: BrushStyle::Solid,
            brush_mix: Vec::new(),
            last_cell: None,
            panning: false,
            shape_drag: None,
            shape_buf: Vec::new(),
            node_session: None,
            node_drag: None,
            tool: ToolMode::Paint,
            select_kind: SelectKind::Rectangle,
            clipboard: None,
            pasting: false,
            stamps: Vec::new(),
            stamps_dir: crate::settings::stamps_dir(),
            stamps_loaded: false,
            zone_active: None,
            zone_kind: ZoneKind::Lasso,
            zone_subtract: false,
            lasso: None,
            route_active: None,
            route_folder: 0,
            node_folder: depthmap_core::node::DEFAULT_FOLDER,
            route_start: None,
            route_drag: None,
            measure: Vec::new(),
            measure_depth: 0,
            selection: None,
            select_drag: None,
        }
    }

    pub fn resize(&mut self, w: f64, h: f64) {
        // A view showing the whole map keeps showing the whole map.
        let was_fit = self.camera.depth == 0 && self.camera.ppc <= self.camera.min_ppc * 1.0001;
        self.viewport = (w, h);
        if was_fit && self.spec().is_bounded() {
            self.fit_view();
        } else {
            self.constrain();
        }
    }

    /// Tells the editor how much of the viewport the interface covers.
    pub fn set_insets(&mut self, insets: (f64, f64, f64, f64)) {
        if insets == self.insets {
            return;
        }
        let was_fit = self.camera.depth == 0 && self.camera.ppc <= self.camera.min_ppc * 1.0001;
        self.insets = insets;
        if was_fit && self.spec().is_bounded() {
            self.fit_view();
        } else {
            self.constrain();
        }
    }

    pub fn spec(&self) -> MapSpec {
        self.world.spec()
    }

    fn centre(&self) -> (f64, f64) {
        (self.viewport.0 * 0.5, self.viewport.1 * 0.5)
    }

    // ---- painting ---------------------------------------------------------

    /// Cell at the active depth under the mouse, if it is over the window.
    pub fn cursor_cell(&self) -> Option<(i64, i64)> {
        let (x, y) = self.cursor_px?;
        Some(self.camera.screen_to_cell(x, y, self.viewport.0, self.viewport.1))
    }

    /// What is under the mouse: the cell at the active depth and the parent
    /// cell (the "superpixel", one depth up) it belongs to.
    pub fn hover_info(&self) -> Option<HoverInfo> {
        let cell = self.cursor_cell()?;
        let depth = self.camera.depth;
        let s = depthmap_core::SUBDIV;
        Some(HoverInfo {
            depth,
            cell,
            parent: (depth > 0).then(|| (cell.0.div_euclid(s), cell.1.div_euclid(s))),
            inside: self.world.in_bounds(depth, cell.0, cell.1),
        })
    }

    pub fn mouse_moved(&mut self, x: f64, y: f64) {
        if let (true, Some((px, py))) = (self.panning, self.cursor_px) {
            self.camera.pan_pixels(x - px, y - py);
            self.constrain();
            self.last_cell = None;
        }
        self.cursor_px = Some((x, y));
        if self.stroke.is_some() {
            self.stroke_to_cursor();
        }
        self.update_shape();
        self.update_node_drag();
        self.update_lasso(x, y);
        self.update_route_drag();
    }

    pub fn mouse_left_window(&mut self) {
        self.cursor_px = None;
        self.end_stroke();
        self.panning = false;
    }

    /// Starts a brush stroke with the texture (or the eraser, if selected).
    pub fn begin_paint(&mut self) {
        if self.eraser {
            return self.begin_erase();
        }
        let color = self.world.colors.index_of(self.brush_rgb);
        self.stroke_cell = make_cell(self.texture, color);
        self.stroke_seed = self.stroke_seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        self.stroke_variants = match self.brush_style {
            BrushStyle::PaletteMix => {
                let mix = self.brush_mix.clone();
                mix.into_iter().map(|(rgb, tex)| make_cell(tex, self.world.colors.index_of(rgb))).collect()
            }
            BrushStyle::Mottled => [0.8f32, 0.9, 1.0, 1.0, 1.1, 1.2]
                .into_iter()
                .map(|f| {
                    let c = self.brush_rgb.map(|v| (v as f32 * f).round().clamp(0.0, 255.0) as u8);
                    make_cell(self.texture, self.world.colors.index_of(c))
                })
                .collect(),
            _ => Vec::new(),
        };
        self.begin(Tool::Paint);
    }

    pub fn begin_erase(&mut self) {
        self.stroke_cell = EMPTY;
        self.begin(Tool::Erase);
    }

    fn begin(&mut self, tool: Tool) {
        if self.cursor_px.is_none() || self.shape_drag.is_some() {
            return;
        }
        self.stroke = Some(tool);
        self.last_cell = None;
        self.stroke_to_cursor();
    }

    pub fn end_stroke(&mut self) {
        self.stroke = None;
        self.last_cell = None;
        self.history.end_stroke();
    }

    pub fn set_panning(&mut self, on: bool) {
        self.panning = on;
    }

    fn stroke_to_cursor(&mut self) {
        let (Some(_), Some(cell)) = (self.stroke, self.cursor_cell()) else {
            return;
        };
        let m = self.stroke_cell;
        let depth = self.camera.depth;
        let half = self.brush_half;
        let from = self.last_cell.unwrap_or(cell);
        let (style, seed) = (self.brush_style, self.stroke_seed);
        let variants = std::mem::take(&mut self.stroke_variants);
        let (world, history, sel) = (&mut self.world, &mut self.history, &self.selection);
        line_cells(from, cell, |x, y| {
            square_cells((x, y), half, |a, b| {
                if sel.as_ref().is_none_or(|s| s.contains(depth, a, b)) {
                    if let Some(c) = styled_cell(style, seed, a, b, m, &variants) {
                        history.paint(world, depth, a, b, c);
                    }
                }
            });
        });
        self.stroke_variants = variants;
        self.last_cell = Some(cell);
    }

    pub fn set_texture(&mut self, id: u8) {
        self.texture = id;
    }

    pub fn set_brush_rgb(&mut self, rgb: [u8; 3]) {
        self.brush_rgb = rgb;
    }

    pub fn change_brush(&mut self, delta: i64) {
        self.brush_half = (self.brush_half + delta).clamp(0, 32);
    }

    // ---- view -------------------------------------------------------------

    /// Zoom around the mouse (or the window centre if it is outside).
    pub fn zoom(&mut self, factor: f64) {
        let (vw, vh) = self.viewport;
        let (sx, sy) = self.cursor_px.unwrap_or_else(|| self.centre());
        self.camera.zoom_at(factor, sx, sy, vw, vh);
        self.view_changed();
    }

    /// Zoom around the window centre (used by the zoom panel).
    pub fn zoom_centre(&mut self, factor: f64) {
        let (vw, vh) = self.viewport;
        let (sx, sy) = self.centre();
        self.camera.zoom_at(factor, sx, sy, vw, vh);
        self.view_changed();
    }

    /// Total zoom as a base-2 logarithm; see [`Camera::zoom_level`].
    pub fn zoom_level(&self) -> f64 {
        self.camera.zoom_level()
    }

    /// Lowest and highest zoom level this map allows: the lowest shows the
    /// whole map, the highest is the deepest depth at full zoom.
    pub fn zoom_range(&self) -> (f64, f64) {
        self.camera.zoom_range()
    }

    pub fn set_zoom_level(&mut self, level: f64) {
        let (vw, vh) = self.viewport;
        let (sx, sy) = self.centre();
        self.camera.set_zoom_level(level, sx, sy, vw, vh);
        self.view_changed();
    }

    /// Jumps `delta` depths deeper (or shallower), landing on the default
    /// cell size of that depth.
    pub fn jump_depth(&mut self, delta: i32) {
        let target = (self.camera.depth as i32 + delta).clamp(0, self.spec().max_depth as i32);
        self.set_zoom_level(2.0 * target as f64);
    }

    /// Back to the default zoom (depth 0, 32 px/cell), keeping the position.
    pub fn reset_zoom(&mut self) {
        self.set_zoom_level(0.0);
    }

    /// Shows the whole map: fully zoomed out and centred (an unbounded map
    /// returns to the origin at the default zoom).
    pub fn reset_view(&mut self) {
        self.fit_view();
        self.view_changed();
    }

    fn fit_view(&mut self) {
        let mut cam = Camera::new();
        cam.min_ppc = self.min_ppc();
        cam.max_depth = self.spec().max_depth;
        if let Some((w, h)) = self.spec().extent(0) {
            cam.cell = (w / 2, h / 2);
            cam.frac = ((w % 2) as f64 * 0.5, (h % 2) as f64 * 0.5);
            cam.ppc = cam.min_ppc;
        }
        self.camera = cam;
        self.constrain();
    }

    /// Smallest pixels-per-cell at depth 0: the whole map just fits.
    fn min_ppc(&self) -> f64 {
        match self.spec().extent(0) {
            Some((w, h)) => {
                let (l, t, rt, b) = self.insets;
                let vw = (self.viewport.0 - l - rt).max(1.0);
                let vh = (self.viewport.1 - t - b).max(1.0);
                let fit = (vw / w as f64).min(vh / h as f64);
                (fit * FIT_MARGIN).clamp(MIN_FIT_PPC, BASE_PPC)
            }
            None => MIN_PPC,
        }
    }

    /// Re-applies the map's limits to the camera: zoom range, depth, and
    /// keeping the view over the map.
    fn constrain(&mut self) {
        self.camera.min_ppc = self.min_ppc();
        self.camera.max_depth = self.spec().max_depth;
        self.camera.normalize();
        let Some((w, h)) = self.spec().extent(self.camera.depth) else { return };
        let (vw, vh) = self.viewport;
        let (l, t, r, bt) = self.insets;
        let ppc = self.camera.ppc;
        let cam = &mut self.camera;
        for (extent, view_px, (before, after), cell, frac) in [
            (w, vw, (l, r), &mut cam.cell.0, &mut cam.frac.0),
            (h, vh, (t, bt), &mut cam.cell.1, &mut cam.frac.1),
        ] {
            // Only the part of the window the sidebars leave free counts.
            let free_px = (view_px - before - after).max(1.0);
            if free_px / ppc >= extent as f64 {
                // The whole axis is on screen: keep the map centred in the free area.
                *cell = extent / 2;
                *frac = (extent % 2) as f64 * 0.5 - (before - after) * 0.5 / ppc;
            } else if *cell < 0 {
                (*cell, *frac) = (0, 0.0);
            } else if *cell >= extent {
                (*cell, *frac) = (extent - 1, 0.999_999);
            }
        }
        self.camera.normalize();
    }

    pub fn pan_keys(&mut self, dx: f64, dy: f64) {
        self.camera.pan_pixels(dx, dy);
        self.constrain();
        self.last_cell = None;
        self.update_shape();
    }

    fn view_changed(&mut self) {
        self.constrain();
        // Cells changed meaning (maybe depth too); restart the line segment.
        self.last_cell = None;
        if self.stroke.is_some() {
            self.stroke_to_cursor();
        }
        self.update_shape();
    }

    // ---- nodes ------------------------------------------------------------

    /// Where `node` is on screen, or `None` when it is hidden because the
    /// view is zoomed out too far for its depth.
    pub fn node_screen(&self, node: &Node) -> Option<NodeScreen> {
        let view = self.camera.at_depth(node.depth);
        if view.ppc < MIN_NODE_CELL_PX {
            return None;
        }
        let (vw, vh) = self.viewport;
        let (px, py) = node.position();
        let (cx, cy) = view.cell_origin_px(node.x, node.y, vw, vh);
        let (dx, dy) = (px - node.x as f64, py - node.y as f64);
        Some(NodeScreen {
            centre: (cx + view.ppc * dx, cy + view.ppc * dy),
            size: (node.scale as f64 * view.ppc).clamp(MIN_NODE_ICON_PX, MAX_NODE_ICON_PX),
        })
    }

    /// The topmost node whose icon is under the screen point.
    pub fn node_at(&self, x: f64, y: f64) -> Option<NodeId> {
        if !self.show_nodes {
            return None;
        }
        self.world.nodes().iter().rev().find_map(|n| {
            let s = self.node_screen(n)?;
            let half = s.size * 0.5;
            ((x - s.centre.0).abs() <= half && (y - s.centre.1).abs() <= half).then_some(n.id)
        })
    }

    /// The point of a screen position in cells of depth `k`, fractions
    /// included (`3.5, 2.5` is the middle of cell `3, 2`).
    fn point_at_depth(&self, k: u8, sx: f64, sy: f64) -> (f64, f64) {
        let v = self.camera.at_depth(k);
        let (vw, vh) = self.viewport;
        (
            v.cell.0 as f64 + v.frac.0 + (sx - vw * 0.5) / v.ppc,
            v.cell.1 as f64 + v.frac.1 + (sy - vh * 0.5) / v.ppc,
        )
    }

    // ---- measuring --------------------------------------------------------

    /// Adds a measuring point where the mouse is. The first point fixes the
    /// layer the distances are counted in.
    pub fn measure_click(&mut self) {
        let Some((x, y)) = self.cursor_px else { return };
        if self.measure.is_empty() {
            self.measure_depth = self.camera.depth;
        }
        let p = self.point_at_depth(self.measure_depth, x, y);
        self.measure.push(p);
    }

    /// The measured points plus the mouse position as a moving last point.
    pub fn measure_points(&self) -> Vec<(f64, f64)> {
        let mut pts = self.measure.clone();
        if let (false, Some((x, y))) = (pts.is_empty(), self.cursor_px) {
            pts.push(self.point_at_depth(self.measure_depth, x, y));
        }
        pts
    }

    /// Total length of the measured path in cells of the measured layer, and
    /// the last leg's `(dx, dy)` in cells.
    pub fn measure_totals(&self) -> Option<(f64, (f64, f64))> {
        let pts = self.measure_points();
        if pts.len() < 2 {
            return None;
        }
        let total = pts.windows(2).map(|w| (w[1].0 - w[0].0).hypot(w[1].1 - w[0].1)).sum();
        let (a, b) = (pts[pts.len() - 2], pts[pts.len() - 1]);
        Some((total, ((b.0 - a.0).abs(), (b.1 - a.1).abs())))
    }

    /// One line describing the measurement, e.g. for the label by the cursor.
    pub fn measure_text(&self) -> Option<String> {
        let (total, (dx, dy)) = self.measure_totals()?;
        let d = self.measure_depth;
        let mut s = format!("{} cells", trim_num(total));
        if self.measure.len() > 1 {
            s += &format!(" (last leg dx {} dy {})", trim_num(dx), trim_num(dy));
        } else {
            s += &format!(" (dx {} dy {})", trim_num(dx), trim_num(dy));
        }
        // Counting squares like a board game: diagonals cost the same, or double.
        s += &format!(", {} moves with diagonals / {} without", trim_num(dx.max(dy).round()), trim_num((dx + dy).round()));
        if d > 0 {
            let f = (depthmap_core::SUBDIV as f64).powi(d as i32);
            s += &format!(", {} depth-0 cells", trim_num(total / f));
        }
        Some(s)
    }

    pub fn start_placing_node(&mut self) {
        self.placing_node = true;
        self.status = "Click the map to place a node (Esc cancels)".into();
    }

    pub fn cancel_placing_node(&mut self) {
        if self.placing_node {
            self.placing_node = false;
            self.status.clear();
        }
    }

    /// Places a node on the cell under the mouse (at the current depth) and
    /// opens it for editing.
    pub fn place_node_at_cursor(&mut self) -> Option<NodeId> {
        let (sx, sy) = self.cursor_px?;
        let depth = self.camera.depth;
        let (fx, fy) = self.point_at_depth(depth, sx, sy);
        let mut node = Node::new(0, depth, 0, 0, self.default_icon.clone());
        node.folder = if self.world.node_folders().iter().any(|f| f.id == self.node_folder) {
            self.node_folder
        } else {
            depthmap_core::node::DEFAULT_FOLDER
        };
        node.snap = self.node_snap;
        node.place_at(fx, fy);
        if !self.world.in_bounds(depth, node.x, node.y) {
            self.status = "That spot is outside the map".into();
            return None;
        }
        self.close_node(true);
        let revision = self.world.revision();
        node.id = self.world.alloc_node_id();
        let id = node.id;
        self.world.put_node(node);
        self.node_session = Some(NodeSession { id, original: None, revision });
        self.placing_node = false;
        self.status.clear();
        self.icons_revision += 1;
        Some(id)
    }

    /// Moves the view onto a node, at the depth it sits on.
    pub fn centre_on_node(&mut self, id: NodeId) {
        let Some(n) = self.world.node(id) else { return };
        let (fx, fy) = n.position();
        let depth = n.depth.min(self.spec().max_depth);
        self.camera.depth = depth;
        self.camera.cell = (fx.floor() as i64, fy.floor() as i64);
        self.camera.frac = (fx - fx.floor(), fy - fy.floor());
        self.constrain();
    }

    /// The node whose popup is open.
    pub fn open_node_id(&self) -> Option<NodeId> {
        self.node_session.as_ref().map(|s| s.id)
    }

    pub fn open_node(&mut self, id: NodeId) {
        if self.open_node_id() == Some(id) {
            return;
        }
        self.close_node(true);
        if let Some(node) = self.world.node(id) {
            self.node_session = Some(NodeSession {
                id,
                original: Some(node.clone()),
                revision: self.world.revision(),
            });
            self.icons_revision += 1;
        }
    }

    /// Replaces the open node with an edited copy (the popup's widgets).
    pub fn update_open_node(&mut self, node: Node) {
        if self.open_node_id() == Some(node.id) {
            self.world.put_node(node);
        }
    }

    /// Closes the popup. With `keep`, everything done since it opened is
    /// one undo step; without, the node goes back to how it was (a new node
    /// disappears).
    pub fn close_node(&mut self, keep: bool) {
        let Some(session) = self.node_session.take() else { return };
        if keep {
            if let Some(now) = self.world.node(session.id).cloned() {
                self.history.record_node(session.original, Some(now));
            }
        } else {
            match session.original {
                Some(o) => {
                    self.world.put_node(o);
                }
                None => {
                    self.world.remove_node(session.id);
                }
            }
            self.world.rewind_revision(session.revision);
        }
    }

    /// Moves a node into a folder (one undo step), e.g. by dropping its row.
    pub fn move_node_to_folder(&mut self, id: NodeId, folder: u32) {
        if self.open_node_id().is_some() {
            return;
        }
        let Some(old) = self.world.node(id).cloned() else { return };
        if old.folder == folder {
            return;
        }
        let mut new = old.clone();
        new.folder = folder;
        self.world.put_node(new.clone());
        self.history.record_node(Some(old), Some(new));
    }

    /// Deletes the node whose popup is open.
    pub fn delete_open_node(&mut self) {
        let Some(session) = self.node_session.take() else { return };
        if self.world.remove_node(session.id).is_some() {
            match session.original {
                Some(o) => self.history.record_node(Some(o), None),
                // It never existed as far as undo is concerned.
                None => self.world.rewind_revision(session.revision),
            }
        }
    }

    /// Left press: grab the node under the mouse, if any. Returns whether
    /// there was one (so the press must not paint).
    pub fn press_node(&mut self) -> bool {
        // The Route tool uses nodes as route ends instead of grabbing them.
        if self.tool == ToolMode::Route {
            return false;
        }
        let Some((x, y)) = self.cursor_px else { return false };
        let Some(id) = self.node_at(x, y) else { return false };
        if let Some(n) = self.world.node(id).cloned() {
            self.node_drag = Some(NodeDrag { id, original: n, moved: false });
            return true;
        }
        false
    }

    fn update_node_drag(&mut self) {
        let (Some(id), Some((x, y))) = (self.node_drag.as_ref().map(|d| d.id), self.cursor_px) else { return };
        let Some(node) = self.world.node(id).cloned() else { return };
        let (fx, fy) = self.point_at_depth(node.depth, x, y);
        let mut moved = node.clone();
        moved.place_at(fx, fy);
        if (moved.x, moved.y) != (node.x, node.y) && self.world.in_bounds(node.depth, moved.x, moved.y) {
            self.world.put_node(moved);
            if let Some(d) = self.node_drag.as_mut() {
                d.moved = true;
            }
        }
    }

    /// Left release: a drag keeps the node where it ended (one undo step);
    /// a plain click opens its popup.
    pub fn end_node_drag(&mut self) {
        let Some(drag) = self.node_drag.take() else { return };
        if drag.moved {
            // With the popup open the move is part of that session's undo step.
            if self.open_node_id() != Some(drag.id) {
                if let Some(now) = self.world.node(drag.id).cloned() {
                    self.history.record_node(Some(drag.original), Some(now));
                }
            }
        } else {
            self.open_node(drag.id);
        }
    }

    pub fn node_dragging(&self) -> bool {
        self.node_drag.is_some()
    }

    /// Picks the icon for the open node and for new nodes. An imported icon
    /// that is in the Custom Icons folder but not in this map yet is loaded.
    pub fn choose_icon(&mut self, icon: Icon) {
        if let Icon::Custom(name) = &icon {
            if self.world.custom_icon(name).is_none() {
                let path = self.icons_dir.join(name);
                match std::fs::read(&path) {
                    Ok(bytes) => {
                        if let Err(e) = self.world.add_custom_icon(name, bytes) {
                            self.status = format!("Icon not usable: {e}");
                            return;
                        }
                    }
                    Err(e) => {
                        self.status = format!("Cannot read {}: {e}", path.display());
                        return;
                    }
                }
            }
        }
        self.default_icon = icon.clone();
        if let Some(id) = self.open_node_id() {
            if let Some(mut n) = self.world.node(id).cloned() {
                n.icon = icon;
                self.world.put_node(n);
            }
        }
    }

    /// Imports a PNG as a node icon: it is checked, copied into the Custom
    /// Icons folder (unless it already lives there) and stored in the map.
    /// Returns the icon's file name.
    pub fn import_icon(&mut self, src: &Path) -> Result<String, String> {
        let bytes = std::fs::read(src).map_err(|e| format!("cannot read {}: {e}", src.display()))?;
        icons::decode_png(&bytes).map_err(|e| format!("{}: {e}", src.display()))?;
        let file = src
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .filter(|n| icons::valid_icon_name(n))
            .unwrap_or_else(|| "icon.png".to_string());
        let already_there = src.parent().is_some_and(|p| {
            p.canonicalize().ok().zip(self.icons_dir.canonicalize().ok()).is_some_and(|(a, b)| a == b)
        });
        let name = if already_there {
            file
        } else {
            std::fs::create_dir_all(&self.icons_dir)
                .map_err(|e| format!("cannot create {}: {e}", self.icons_dir.display()))?;
            let name = icons::unique_name(&self.icons_dir, &file);
            std::fs::write(self.icons_dir.join(&name), &bytes)
                .map_err(|e| format!("cannot save the icon: {e}"))?;
            name
        };
        self.world.add_custom_icon(&name, bytes)?;
        self.icons_revision += 1;
        self.choose_icon(Icon::Custom(name.clone()));
        Ok(name)
    }

    /// Imports several PNGs; reports in the status line. Returns how many worked.
    pub fn import_icons(&mut self, paths: &[PathBuf]) -> usize {
        let mut ok = 0;
        let mut last_err = None;
        for p in paths {
            match self.import_icon(p) {
                Ok(_) => ok += 1,
                Err(e) => last_err = Some(e),
            }
        }
        self.status = match (ok, last_err) {
            (0, Some(e)) => format!("Import failed: {e}"),
            (n, Some(e)) => format!("Imported {n} icon(s); one failed: {e}"),
            (1, None) => format!("Icon saved to {}", self.icons_dir.display()),
            (n, None) => format!("{n} icons saved to {}", self.icons_dir.display()),
        };
        ok
    }

    // ---- custom tiles -------------------------------------------------------

    /// Stores a drawn tile in the map (replacing one of the same name), saves
    /// it to the tile library and selects it for painting.
    pub fn save_tile(&mut self, tile: depthmap_core::tile::CustomTile) -> Result<u8, String> {
        let id = self.world.add_tile(tile.clone())?;
        self.tiles_revision += 1;
        self.set_texture(id);
        self.eraser = false;
        self.status = match depthmap_core::tile::save_library(&self.tiles_dir, &tile) {
            Ok(()) => format!("Tile \"{}\" saved to {}", tile.name, self.tiles_dir.display()),
            Err(e) => format!("Tile \"{}\" is in this map, but could not be saved to the library: {e}", tile.name),
        };
        Ok(id)
    }

    /// Brings a tile from the library into this map and selects it.
    pub fn use_library_tile(&mut self, name: &str) -> Result<u8, String> {
        let tile = depthmap_core::tile::load_library(&self.tiles_dir, name)?;
        let id = self.world.add_tile(tile)?;
        self.tiles_revision += 1;
        self.set_texture(id);
        self.eraser = false;
        Ok(id)
    }

    /// Removes a custom tile from this map (cells using it draw as nothing).
    pub fn remove_tile(&mut self, id: u8) {
        if self.world.remove_tile(id) {
            self.tiles_revision += 1;
            if self.texture == id {
                self.set_texture(1);
            }
        }
    }

    // ---- routes ---------------------------------------------------------------

    /// Pixels within which a click grabs a route line or one of its points.
    const ROUTE_GRAB_PX: f64 = 9.0;

    /// A node's position in cells of `depth`.
    fn node_position_at(&self, id: depthmap_core::node::NodeId, depth: u8) -> Option<(f64, f64)> {
        let n = self.world.node(id)?;
        let (x, y) = n.position();
        let f = (depthmap_core::SUBDIV as f64).powi(depth as i32 - n.depth as i32);
        Some((x * f, y * f))
    }

    /// The two end positions of a route, in cells of the route's depth;
    /// `None` while one of its nodes does not exist.
    pub fn route_ends(&self, r: &depthmap_core::route::Route) -> Option<((f64, f64), (f64, f64))> {
        Some((self.node_position_at(r.from, r.depth)?, self.node_position_at(r.to, r.depth)?))
    }

    /// A point in cells of `depth` as a screen position.
    pub fn route_point_px(&self, depth: u8, p: (f64, f64)) -> (f64, f64) {
        let v = self.camera.at_depth(depth);
        let (vw, vh) = self.viewport;
        (
            (p.0 - (v.cell.0 as f64 + v.frac.0)) * v.ppc + vw * 0.5,
            (p.1 - (v.cell.1 as f64 + v.frac.1)) * v.ppc + vh * 0.5,
        )
    }

    /// The route's curve in screen pixels, with the control segment of each
    /// sample, or `None` when it cannot be drawn.
    pub fn route_curve_px(&self, r: &depthmap_core::route::Route) -> Option<depthmap_core::route::Curve> {
        let ends = self.route_ends(r)?;
        let ctrl: Vec<(f64, f64)> =
            r.control_points(ends).into_iter().map(|p| self.route_point_px(r.depth, p)).collect();
        let len: f64 = ctrl.windows(2).map(|w| (w[1].0 - w[0].0).hypot(w[1].1 - w[0].1)).sum();
        let per = ((len / (ctrl.len() - 1) as f64) / 10.0).clamp(6.0, 40.0) as usize;
        Some(depthmap_core::route::spline(&ctrl, per))
    }

    /// Screen positions of a route's via points.
    pub fn route_via_px(&self, r: &depthmap_core::route::Route) -> Vec<(f64, f64)> {
        r.via.iter().map(|&p| self.route_point_px(r.depth, p)).collect()
    }

    pub fn active_route(&self) -> Option<usize> {
        self.route_active.filter(|&i| i < self.world.routes().len())
    }

    /// The via point of the active route under the screen point.
    fn via_at(&self, x: f64, y: f64) -> Option<(usize, usize)> {
        let i = self.active_route()?;
        let r = &self.world.routes()[i];
        if !r.shows_at(self.camera.depth) {
            return None;
        }
        self.route_via_px(r)
            .iter()
            .position(|p| (p.0 - x).hypot(p.1 - y) <= Self::ROUTE_GRAB_PX)
            .map(|j| (i, j))
    }

    /// The visible route whose line passes under the screen point.
    pub fn route_at(&self, x: f64, y: f64) -> Option<usize> {
        let depth = self.camera.depth;
        self.world
            .routes()
            .iter()
            .enumerate()
            .rev()
            .filter(|(_, r)| r.shows_at(depth))
            .find_map(|(i, r)| {
                let c = self.route_curve_px(r)?;
                (c.distance_to((x, y)) <= Self::ROUTE_GRAB_PX + r.width as f64 * 0.5).then_some(i)
            })
    }

    /// Creates a route from node `from` to node `to` on the current depth.
    pub fn new_route(&mut self, from: depthmap_core::node::NodeId, to: depthmap_core::node::NodeId) -> Option<usize> {
        use depthmap_core::route::{ROUTE_COLORS, Route};
        let n = self.world.routes().len();
        let mut k = n + 1;
        let name = loop {
            let c = format!("Route {k}");
            if !self.world.routes().iter().any(|r| r.name == c) {
                break c;
            }
            k += 1;
        };
        let folder = self.route_folder.min(self.world.route_folders().len() - 1);
        let mut route = Route::new(&name, ROUTE_COLORS[n % ROUTE_COLORS.len()], self.camera.depth, from, to);
        route.folder = folder as u16;
        match self.world.add_route(route) {
            Some(i) => {
                self.route_active = Some(i);
                Some(i)
            }
            None => {
                self.status = format!("A map can have at most {} routes", depthmap_core::route::MAX_ROUTES);
                None
            }
        }
    }

    pub fn remove_route(&mut self, index: usize) {
        if self.world.remove_route(index) {
            self.route_drag = None;
            self.route_active = match self.route_active {
                Some(a) if a == index => None,
                Some(a) if a > index => Some(a - 1),
                other => other,
            };
        }
    }

    /// Route tool pressed. In order: grab a point of the active route; click
    /// a node (first = start, second = end of a new route); select a route
    /// line; otherwise add a point to the active route where you clicked.
    pub fn begin_route(&mut self) {
        let Some((x, y)) = self.cursor_px else { return };
        if self.route_start.is_none() {
            if let Some(hit) = self.via_at(x, y) {
                self.route_drag = Some(hit);
                return;
            }
        }
        if let Some(node) = self.node_at(x, y) {
            match self.route_start {
                None => {
                    self.route_start = Some(node);
                    self.status = "Now click the node the route ends at (Esc cancels)".into();
                }
                Some(start) if start != node => {
                    self.route_start = None;
                    if let Some(i) = self.new_route(start, node) {
                        self.status = format!(
                            "Created \"{}\": click the map to add points it must pass through",
                            self.world.routes()[i].name
                        );
                    }
                }
                Some(_) => {}
            }
            return;
        }
        if self.route_start.is_some() {
            return;
        }
        if let Some(i) = self.route_at(x, y) {
            self.route_active = Some(i);
            return;
        }
        let Some(i) = self.active_route() else {
            self.status = "Click a node to start a route".into();
            return;
        };
        let r = &self.world.routes()[i];
        if !r.shows_at(self.camera.depth) {
            self.status = format!("Go to depth {} or deeper to edit this route", r.depth);
            return;
        }
        let Some(ends) = self.route_ends(r) else {
            self.status = "One of this route's nodes was deleted".into();
            return;
        };
        let depth = r.depth;
        let p = self.point_at_depth(depth, x, y);
        let added = self.world.edit_route(i, |r| r.insert_via(ends, p)).flatten();
        if let Some(j) = added {
            self.route_drag = Some((i, j)); // dragging right away fine-tunes it
        } else {
            self.status = "This route has too many points".into();
        }
    }

    fn update_route_drag(&mut self) {
        let Some((i, j)) = self.route_drag else { return };
        let Some((x, y)) = self.cursor_px else { return };
        let Some(depth) = self.world.routes().get(i).map(|r| r.depth) else {
            self.route_drag = None;
            return;
        };
        let p = self.point_at_depth(depth, x, y);
        self.world.edit_route(i, |r| {
            if let Some(v) = r.via.get_mut(j) {
                *v = p;
            }
        });
    }

    /// Right click: removes the active route's point under the mouse.
    fn remove_via_at_cursor(&mut self) {
        let Some((x, y)) = self.cursor_px else { return };
        if let Some((i, j)) = self.via_at(x, y) {
            self.world.edit_route(i, |r| {
                r.via.remove(j);
            });
        }
    }

    // ---- regions (zones) ----------------------------------------------------

    /// The active region's index, if it still exists.
    pub fn active_zone(&self) -> Option<usize> {
        self.zone_active.filter(|&i| i < self.world.zones().len())
    }

    /// Creates an empty region (named and coloured automatically) and makes it active.
    pub fn new_zone(&mut self) -> Option<usize> {
        self.new_zone_in(0)
    }

    /// A new empty region inside the active one (top level when none is active).
    pub fn new_subzone(&mut self) -> Option<usize> {
        let parent = self.active_zone().map_or(0, |i| self.world.zones()[i].id);
        self.new_zone_in(parent)
    }

    fn new_zone_in(&mut self, parent: u32) -> Option<usize> {
        use depthmap_core::zone::{ZONE_COLORS, Zone};
        let n = self.world.zones().len();
        let mut k = n + 1;
        let name = loop {
            let c = format!("Region {k}");
            if !self.world.zones().iter().any(|z| z.name == c) {
                break c;
            }
            k += 1;
        };
        let mut zone = Zone::new(&name, ZONE_COLORS[n % ZONE_COLORS.len()], self.camera.depth);
        zone.parent = parent;
        match self.world.add_zone(zone) {
            Some(i) => {
                self.zone_active = Some(i);
                Some(i)
            }
            None => {
                self.status = format!("A map can have at most {} regions", World::MAX_ZONES);
                None
            }
        }
    }

    pub fn remove_zone(&mut self, index: usize) {
        if self.world.remove_zone(index) {
            self.zone_active = match self.zone_active {
                Some(a) if a == index => None,
                Some(a) if a > index => Some(a - 1),
                other => other,
            };
        }
    }

    /// Adds `area` to the active region (creating one if there is none), or
    /// removes it from there.
    fn apply_to_zone(&mut self, area: Selection, subtract: bool) {
        if area.is_empty() {
            self.status = "Nothing to mark there".into();
            return;
        }
        let index = match self.active_zone() {
            Some(i) => i,
            None if subtract => {
                self.status = "Pick a region to remove from first".into();
                return;
            }
            None => match self.new_zone() {
                Some(i) => i,
                None => return,
            },
        };
        let ok = self
            .world
            .edit_zone(index, |z| if subtract { z.subtract(&area) } else { z.add(&area) })
            .unwrap_or(false);
        if !ok {
            self.status = "Region too large to combine; zoom out or make it smaller".into();
            return;
        }
        let name = self.world.zones()[index].name.clone();
        let n = area.cell_count().unwrap_or(0);
        self.status = format!(
            "{} {} cells {} \"{name}\"",
            if subtract { "Removed" } else { "Added" },
            crate::gui::grouped(n as i64),
            if subtract { "from" } else { "to" },
        );
    }

    /// The current selection becomes part of the active region (or a new one).
    pub fn zone_from_selection(&mut self) {
        let Some(sel) = self.selection.clone() else {
            self.status = "Select something first (Select tool)".into();
            return;
        };
        if sel.is_inverted() {
            self.status = "A selection of \"everything but...\" cannot become a region".into();
            return;
        }
        let subtract = self.zone_subtract;
        self.apply_to_zone(sel, subtract);
    }

    /// Region tool pressed: starts a lasso, or marks tiles straight away.
    pub fn begin_zone(&mut self, shift: bool) {
        let Some(cell) = self.cursor_cell() else { return };
        let Some((sx, sy)) = self.cursor_px else { return };
        let depth = self.camera.depth;
        let subtract = self.zone_subtract != shift;
        match self.zone_kind {
            ZoneKind::Lasso => {
                self.lasso = Some(LassoDrag {
                    depth,
                    anchor: cell,
                    cells: Vec::new(),
                    screen: Vec::new(),
                    subtract,
                });
                self.update_lasso_at(sx, sy, true);
            }
            kind => {
                if !self.world.in_bounds(depth, cell.0, cell.1) {
                    return;
                }
                let found = if kind == ZoneKind::Connected {
                    region_of_same(&self.world, depth, cell, |_, _| true)
                } else {
                    region_of_same_everywhere(&self.world, depth, cell, |_, _| true)
                };
                match found {
                    Ok(rows) => self.apply_to_zone(Selection::from_rows(depth, rows), subtract),
                    Err(e) => self.status = region_error(e, "mark"),
                }
            }
        }
    }

    fn update_lasso(&mut self, x: f64, y: f64) {
        self.update_lasso_at(x, y, false);
    }

    fn update_lasso_at(&mut self, x: f64, y: f64, force: bool) {
        let Some(l) = self.lasso.as_mut() else { return };
        if !force && l.screen.last().is_some_and(|&(px, py)| (px - x).hypot(py - y) < 3.0) {
            return;
        }
        let v = self.camera.at_depth(l.depth);
        let (vw, vh) = self.viewport;
        let rel = (
            (v.cell.0 - l.anchor.0) as f64 + v.frac.0 + (x - vw * 0.5) / v.ppc,
            (v.cell.1 - l.anchor.1) as f64 + v.frac.1 + (y - vh * 0.5) / v.ppc,
        );
        l.cells.push(rel);
        l.screen.push((x, y));
    }

    /// Left button released: a finished lasso marks its cells.
    pub fn end_zone(&mut self) {
        let Some(mut l) = self.lasso.take() else { return };
        if let Some((x, y)) = self.cursor_px {
            self.lasso = Some(l);
            self.update_lasso_at(x, y, false);
            l = self.lasso.take().unwrap();
        }
        let extent = self.spec().extent(l.depth);
        match depthmap_core::zone::lasso_rows(l.anchor, &l.cells, extent, MAX_RECT_ROWS) {
            Ok(rows) if !rows.is_empty() => {
                self.apply_to_zone(Selection::from_rows(l.depth, rows), l.subtract)
            }
            Ok(_) => self.status = "That loop is outside the map".into(),
            Err(depthmap_core::zone::LassoError::TooSmall) => {
                self.status = "Drag a loop around the area".into()
            }
            Err(depthmap_core::zone::LassoError::TooTall) => self.status = "That loop is too tall".into(),
        }
    }

    /// The lasso being drawn, in screen pixels.
    pub fn lasso_screen(&self) -> Option<&[(f64, f64)]> {
        self.lasso.as_ref().map(|l| &l.screen[..])
    }

    // ---- pick -----------------------------------------------------------------

    /// Copies the tile and colour of the cell under the mouse (at the active
    /// depth) into the brush and switches to the brush. An empty cell, or one
    /// off the map, picks nothing and leaves the Pick tool active.
    pub fn pick_at_cursor(&mut self) -> bool {
        let Some((x, y)) = self.cursor_cell() else { return false };
        let depth = self.camera.depth;
        if !self.world.in_bounds(depth, x, y) {
            return false;
        }
        let cell = self.world.get(depth, x, y);
        let texture = depthmap_core::chunk::cell_texture(cell);
        if texture == 0 {
            self.status = "Nothing to pick: that cell is empty".into();
            return false;
        }
        self.set_texture(texture);
        self.set_brush_rgb(self.world.colors.get(depthmap_core::chunk::cell_color(cell)));
        self.eraser = false;
        self.tool = ToolMode::Paint;
        self.status = match self.world.tile(texture) {
            Some(t) => format!("Picked \"{}\"", t.name),
            None => format!("Picked {}", depthmap_core::texture::name(texture)),
        };
        true
    }

    // ---- fill and selection -------------------------------------------------

    /// Left button pressed on the map (not on a panel or node).
    pub fn primary_press(&mut self, shift: bool) {
        match self.tool {
            ToolMode::Paint if shift => self.begin_erase(),
            ToolMode::Paint => self.begin_paint(),
            ToolMode::Fill => {
                self.fill_at_cursor(shift);
            }
            ToolMode::Select => self.begin_select(),
            ToolMode::Pick => {
                self.pick_at_cursor();
            }
            ToolMode::Zone => self.begin_zone(shift),
            ToolMode::Route => self.begin_route(),
            ToolMode::Measure => self.measure_click(),
            ToolMode::Shape => self.begin_shape(shift),
            ToolMode::Node => {
                self.place_node_at_cursor();
            }
        }
    }

    /// Left button released.
    pub fn primary_release(&mut self) {
        self.end_stroke();
        self.end_shape();
        self.end_select();
        self.end_zone();
        self.route_drag = None;
    }

    /// Right button pressed: inverts the selection while selecting, draws a
    /// shape otherwise.
    pub fn secondary_press(&mut self, shift: bool) {
        if self.tool == ToolMode::Select {
            self.invert_selection();
        } else if self.tool == ToolMode::Measure {
            self.measure.pop();
        } else if self.tool == ToolMode::Route {
            self.remove_via_at_cursor();
        } else {
            self.begin_shape(shift);
        }
    }

    pub fn selection(&self) -> Option<&Selection> {
        self.selection.as_ref()
    }

    /// Replaces the selection (used by tests and scripts).
    pub fn set_selection(&mut self, s: Option<Selection>) {
        self.selection = s;
    }

    pub fn has_selection(&self) -> bool {
        self.selection.is_some()
    }

    /// Short description for the tools panel.
    pub fn selection_summary(&self) -> Option<String> {
        let s = self.selection.as_ref()?;
        Some(match s.cell_count() {
            Some(n) => format!("{} cells selected (depth {})", crate::gui::grouped(n as i64), s.depth()),
            None => format!("Everything but the unselected area (depth {})", s.depth()),
        })
    }

    /// Whether painting may change this cell (always, with no selection).
    pub fn selected(&self, depth: u8, x: i64, y: i64) -> bool {
        self.selection.as_ref().is_none_or(|s| s.contains(depth, x, y))
    }

    pub fn clear_selection(&mut self) {
        self.selection = None;
        self.select_drag = None;
    }

    pub fn select_all(&mut self) {
        self.selection = Some(Selection::all(self.camera.depth));
        self.status = "Everything selected".into();
    }

    /// Selects what is not selected (everything, if nothing is).
    pub fn invert_selection(&mut self) {
        match self.selection.as_mut() {
            Some(s) => s.invert(),
            None => self.selection = Some(Selection::all(self.camera.depth)),
        }
        if self.selection.as_ref().is_some_and(|s| s.is_empty()) {
            self.selection = None; // inverting "everything" leaves nothing
        }
    }

    // ---- copy, paste and stamps ----------------------------------------------

    /// Copies the selected cells; false (with a message) when that is not possible.
    pub fn copy_selection(&mut self) -> bool {
        let Some(sel) = self.selection.as_ref() else {
            self.status = "Select an area first, then copy".into();
            return false;
        };
        match Stamp::capture(&self.world, self.camera.depth, sel) {
            Ok(stamp) => {
                self.status = format!("Copied {} x {} cells (Ctrl+V to paste)", stamp.width(), stamp.height());
                self.clipboard = Some(stamp);
                true
            }
            Err(e) => {
                self.status = e.message();
                false
            }
        }
    }

    /// Copies the selection and clears it from the map (one undo step).
    pub fn cut_selection(&mut self) -> bool {
        if !self.copy_selection() {
            return false;
        }
        let depth = self.camera.depth;
        let Some(((x0, y0), (x1, y1))) = self.selection.as_ref().and_then(|s| s.rebased(depth).unwrap_or_else(|| s.clone()).bounds())
        else {
            return false;
        };
        let mut edits = Vec::new();
        for y in y0..=y1 {
            for x in x0..=x1 {
                if self.selected(depth, x, y) {
                    let old = self.world.set(depth, x, y, EMPTY);
                    if old != EMPTY {
                        edits.push(CellEdit { depth, x, y, old, new: EMPTY });
                    }
                }
            }
        }
        self.history.record_applied(edits);
        true
    }

    /// Starts placing the clipboard: a preview follows the mouse.
    pub fn start_paste(&mut self) -> bool {
        if self.clipboard.is_none() {
            self.status = "Nothing copied yet: select an area and press Ctrl+C".into();
            return false;
        }
        self.tool = ToolMode::Select;
        self.pasting = true;
        self.status = "Click to paste, X / Y flip, R rotates, Esc stops".into();
        true
    }

    /// Top-left cell of the paste preview: the clipboard is centred on the mouse.
    pub fn paste_origin(&self) -> Option<(i64, i64)> {
        let c = self.clipboard.as_ref()?;
        let cell = self.cursor_cell()?;
        Some((cell.0 - (c.width() / 2) as i64, cell.1 - (c.height() / 2) as i64))
    }

    pub fn paste_at_cursor(&mut self) -> bool {
        let (Some(origin), Some(stamp)) = (self.paste_origin(), self.clipboard.clone()) else {
            return false;
        };
        let depth = self.camera.depth;
        let edits = stamp.apply(&mut self.world, depth, origin);
        if edits.is_empty() {
            self.status = "Nothing changed (outside the map, or the same tiles)".into();
            return false;
        }
        self.history.record_applied(edits);
        true
    }

    pub fn flip_clipboard(&mut self, horizontal: bool) {
        if let Some(c) = self.clipboard.as_mut() {
            if horizontal { c.flip_horizontal() } else { c.flip_vertical() }
        }
    }

    pub fn rotate_clipboard(&mut self, clockwise: bool) {
        if let Some(c) = self.clipboard.as_mut() {
            if clockwise { c.rotate_clockwise() } else { c.rotate_counter_clockwise() }
        }
    }

    /// Loads the saved stamps once.
    pub fn ensure_stamps(&mut self) {
        if !self.stamps_loaded {
            self.stamps_loaded = true;
            self.reload_stamps();
        }
    }

    pub fn reload_stamps(&mut self) {
        self.stamps.clear();
        let Ok(dir) = std::fs::read_dir(&self.stamps_dir) else { return };
        let mut found: Vec<(std::path::PathBuf, Stamp)> = dir
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x == "dstamp"))
            .filter_map(|p| std::fs::read(&p).ok().and_then(|b| Stamp::from_bytes(&b)).map(|s| (p, s)))
            .collect();
        found.sort_by(|a, b| a.1.name.to_lowercase().cmp(&b.1.name.to_lowercase()));
        self.stamps = found.into_iter().map(|(_, s)| s).collect();
    }

    fn stamp_path(&self, name: &str) -> PathBuf {
        let safe: String = name
            .chars()
            .map(|c| if c.is_alphanumeric() || c == ' ' || c == '-' || c == '_' { c } else { '_' })
            .collect();
        self.stamps_dir.join(format!("{}.dstamp", safe.trim()))
    }

    /// Saves the clipboard as a named stamp (replacing one of that name).
    pub fn save_stamp(&mut self, name: &str) -> Result<(), String> {
        self.ensure_stamps();
        let Some(mut stamp) = self.clipboard.clone() else {
            return Err("Copy an area first".into());
        };
        let name: String = name.chars().filter(|c| !c.is_control()).collect();
        let name = name.trim();
        if name.is_empty() {
            return Err("Give the stamp a name".into());
        }
        stamp.name = name.chars().take(depthmap_core::stamp::MAX_NAME).collect();
        std::fs::create_dir_all(&self.stamps_dir).map_err(|e| format!("cannot create {}: {e}", self.stamps_dir.display()))?;
        std::fs::write(self.stamp_path(&stamp.name), stamp.to_bytes()).map_err(|e| format!("cannot save the stamp: {e}"))?;
        self.reload_stamps();
        self.status = format!("Saved stamp \"{}\"", stamp.name);
        Ok(())
    }

    /// Makes a saved stamp the clipboard and starts placing it.
    pub fn use_stamp(&mut self, index: usize) {
        if let Some(s) = self.stamps.get(index).cloned() {
            self.clipboard = Some(s);
            self.start_paste();
        }
    }

    pub fn delete_stamp(&mut self, index: usize) {
        if let Some(s) = self.stamps.get(index) {
            let _ = std::fs::remove_file(self.stamp_path(&s.name));
            self.reload_stamps();
        }
    }

    /// Adds to the selection (OR).
    fn add_selection(&mut self, sel: Selection) {
        if sel.is_empty() {
            return;
        }
        match self.selection.as_mut() {
            Some(s) => {
                if !s.union(&sel) {
                    self.status = "Selection too large to combine; zoom out or press Esc first".into();
                }
            }
            None => self.selection = Some(sel),
        }
    }

    /// Starts a selection at the mouse: a rectangle drag, or an immediate
    /// region pick, depending on [`SelectKind`].
    pub fn begin_select(&mut self) {
        if self.pasting {
            self.paste_at_cursor();
            return;
        }
        let Some(cell) = self.cursor_cell() else { return };
        let depth = self.camera.depth;
        match self.select_kind {
            SelectKind::Rectangle => self.select_drag = Some(SelectDrag { depth, anchor: cell }),
            kind => {
                if !self.world.in_bounds(depth, cell.0, cell.1) {
                    return;
                }
                let found = if kind == SelectKind::Contiguous {
                    region_of_same(&self.world, depth, cell, |_, _| true)
                } else {
                    region_of_same_everywhere(&self.world, depth, cell, |_, _| true)
                };
                match found {
                    Ok(rows) => self.add_region(depth, rows),
                    Err(e) => self.status = region_error(e, "select"),
                }
            }
        }
    }

    fn add_region(&mut self, depth: u8, rows: Rows) {
        let n = rows_cell_count(&rows);
        self.add_selection(Selection::from_rows(depth, rows));
        self.status = format!("{} cells selected", crate::gui::grouped(n as i64));
    }

    /// The rectangle being dragged, as a selection (for drawing it).
    pub fn select_preview(&self) -> Option<Selection> {
        let drag = self.select_drag.as_ref()?;
        let cursor = self.cursor_cell()?;
        let cursor = convert_cell(cursor, self.camera.depth, drag.depth);
        self.rect_selection(drag.depth, drag.anchor, cursor)
    }

    fn rect_selection(&self, depth: u8, a: (i64, i64), b: (i64, i64)) -> Option<Selection> {
        let (mut a, mut b) = (a, b);
        if let Some((w, h)) = self.spec().extent(depth) {
            // Only the part inside the map can be selected.
            let clamp = |p: (i64, i64)| (p.0.clamp(0, w - 1), p.1.clamp(0, h - 1));
            let (lo, hi) = ((a.0.min(b.0), a.1.min(b.1)), (a.0.max(b.0), a.1.max(b.1)));
            if hi.0 < 0 || hi.1 < 0 || lo.0 >= w || lo.1 >= h {
                return None;
            }
            (a, b) = (clamp(lo), clamp(hi));
        }
        if (a.1 - b.1).abs() >= MAX_RECT_ROWS {
            return None;
        }
        Some(Selection::rect(depth, a, b))
    }

    /// Left button released: the dragged rectangle joins the selection.
    pub fn end_select(&mut self) {
        let Some(drag) = self.select_drag.take() else { return };
        let Some(cursor) = self.cursor_cell() else { return };
        let cursor = convert_cell(cursor, self.camera.depth, drag.depth);
        match self.rect_selection(drag.depth, drag.anchor, cursor) {
            Some(sel) => {
                self.add_selection(sel);
                self.status.clear();
            }
            None => self.status = "Rectangle is outside the map or too tall".into(),
        }
    }

    /// Replaces a whole connected area of equal cells with the brush (or
    /// with nothing, when erasing). Limited to the selection, if any.
    /// Returns whether anything changed.
    pub fn fill_at_cursor(&mut self, erase: bool) -> bool {
        let Some(start) = self.cursor_cell() else { return false };
        let depth = self.camera.depth;
        if !self.world.in_bounds(depth, start.0, start.1) {
            return false;
        }
        if !self.selected(depth, start.0, start.1) {
            self.status = "That cell is outside the selection".into();
            return false;
        }
        let new = if erase || self.eraser {
            EMPTY
        } else {
            make_cell(self.texture, self.world.colors.index_of(self.brush_rgb))
        };
        if self.world.get(depth, start.0, start.1) == new {
            self.status = "Already filled with that".into();
            return false;
        }
        let sel = &self.selection;
        let rows = match region_of_same(&self.world, depth, start, |x, y| {
            sel.as_ref().is_none_or(|s| s.contains(depth, x, y))
        }) {
            Ok(r) => r,
            Err(e) => {
                self.status = region_error(e, "fill");
                return false;
            }
        };
        let n = rows_cell_count(&rows);
        for (y, spans) in rows {
            for (x0, x1) in spans {
                for x in x0..=x1 {
                    self.history.paint(&mut self.world, depth, x, y, new);
                }
            }
        }
        self.history.end_stroke();
        self.status = format!("Filled {} cells", crate::gui::grouped(n as i64));
        true
    }

    /// Escape: backs out of whatever is going on, innermost first, and
    /// finally drops the selection.
    pub fn escape(&mut self) {
        if self.pasting {
            self.pasting = false;
            self.status.clear();
        } else if self.placing_node {
            self.cancel_placing_node();
        } else if self.open_node_id().is_some() {
            self.close_node(true);
        } else if self.shape_drag.is_some() {
            self.cancel_shape();
        } else if self.lasso.is_some() {
            self.lasso = None;
        } else if self.tool == ToolMode::Measure && !self.measure.is_empty() {
            self.measure.clear();
        } else if self.route_start.is_some() {
            self.route_start = None;
            self.status.clear();
        } else if self.select_drag.is_some() {
            self.select_drag = None;
        } else if self.selection.is_some() {
            self.clear_selection();
            self.status = "Selection cleared".into();
        }
    }

    // ---- shapes -----------------------------------------------------------

    /// Starts dragging a shape from the cell under the mouse. With `erase`
    /// (or the eraser selected) the shape removes cells instead.
    pub fn begin_shape(&mut self, erase: bool) {
        let Some(anchor) = self.cursor_cell() else { return };
        if self.stroke.is_some() {
            return;
        }
        self.end_shape(); // a previous drag whose release was lost
        let cell = if erase || self.eraser {
            EMPTY
        } else {
            make_cell(self.texture, self.world.colors.index_of(self.brush_rgb))
        };
        self.shape_drag = Some(ShapeDrag {
            depth: self.camera.depth,
            anchor,
            cell,
            edits: Vec::new(),
            revision: self.world.revision(),
            key: None,
        });
        self.update_shape();
    }

    pub fn shape_active(&self) -> bool {
        self.shape_drag.is_some()
    }

    /// Keeps the shape being dragged; it becomes one undo step.
    pub fn end_shape(&mut self) {
        if let Some(drag) = self.shape_drag.take() {
            self.history.record_applied(drag.edits);
        }
    }

    /// Drops the shape being dragged, restoring the map exactly.
    pub fn cancel_shape(&mut self) {
        if let Some(mut drag) = self.shape_drag.take() {
            Self::rewind(&mut self.world, &mut drag);
            self.world.rewind_revision(drag.revision);
        }
    }

    fn rewind(world: &mut World, drag: &mut ShapeDrag) {
        for e in drag.edits.iter().rev() {
            world.set(e.depth, e.x, e.y, e.old);
        }
        drag.edits.clear();
        drag.key = None;
    }

    /// Cells of the active depth that are on screen and part of the map.
    fn shape_clip(&self) -> Clip {
        let (vw, vh) = self.viewport;
        let ((x0, y0), (x1, y1)) = self.camera.view().visible_cells(vw, vh);
        let mut clip = ((x0 - 1, y0 - 1), (x1 + 1, y1 + 1));
        if let Some((w, h)) = self.spec().extent(self.camera.depth) {
            clip = (
                (clip.0.0.max(0), clip.0.1.max(0)),
                (clip.1.0.min(w - 1), clip.1.1.min(h - 1)),
            );
        }
        clip
    }

    /// Redraws the dragged shape for the current mouse position and view.
    fn update_shape(&mut self) {
        let Some(mut drag) = self.shape_drag.take() else { return };
        if let Some(cursor) = self.cursor_cell() {
            let depth = self.camera.depth;
            // The view moved to another depth mid-drag: keep the anchor at
            // the same place (the middle of its cell, if it got finer).
            if drag.depth != depth {
                drag.anchor = convert_cell(drag.anchor, drag.depth, depth);
                drag.depth = depth;
            }
            let style = ShapeStyle {
                shape: self.shape,
                fill: self.fill,
                border: self.border,
                half: self.brush_half,
            };
            let clip = self.shape_clip();
            let key = (depth, drag.anchor, cursor, clip, style);
            if drag.key != Some(key) {
                Self::rewind(&mut self.world, &mut drag);
                shape_cells(&style, drag.anchor, cursor, clip, &mut self.shape_buf);
                for &(x, y) in &self.shape_buf {
                    if self.selection.as_ref().is_some_and(|s| !s.contains(depth, x, y)) {
                        continue;
                    }
                    let old = self.world.set(depth, x, y, drag.cell);
                    if old != drag.cell {
                        drag.edits.push(CellEdit { depth, x, y, old, new: drag.cell });
                    }
                }
                drag.key = Some(key);
            }
        }
        self.shape_drag = Some(drag);
    }

    // ---- history and files ------------------------------------------------

    /// Forgets undo history and takes the current regions, routes, tiles and
    /// heights as the starting point.
    fn clear_history(&mut self) {
        self.history.clear();
        self.meta_base = self.world.meta();
        self.meta_seen = self.world.meta_clock();
    }

    /// Turns changes to regions, routes, tiles and heights since the last
    /// call into one undo step. The app calls this every frame while no
    /// mouse button is held, so a drag is a single step.
    pub fn settle(&mut self) {
        if self.world.meta_clock() == self.meta_seen {
            return;
        }
        let now = self.world.meta();
        let before = std::mem::replace(&mut self.meta_base, now.clone());
        self.meta_seen = self.world.meta_clock();
        self.history.record_meta(before, now);
    }

    fn rebase_meta(&mut self) {
        self.meta_base = self.world.meta();
        self.meta_seen = self.world.meta_clock();
    }

    pub fn undo(&mut self) {
        self.settle();
        self.end_stroke();
        self.end_shape();
        self.close_node(true);
        self.history.undo(&mut self.world);
        self.rebase_meta();
    }

    pub fn redo(&mut self) {
        self.settle();
        self.end_stroke();
        self.end_shape();
        self.close_node(true);
        self.history.redo(&mut self.world);
        self.rebase_meta();
    }

    /// True if the map changed since it was last saved, loaded or created.
    pub fn modified(&self) -> bool {
        self.world.revision() != self.saved_revision
    }

    pub fn file_name(&self) -> String {
        self.path
            .as_deref()
            .and_then(|p| p.file_name())
            .map_or_else(|| "Untitled".to_string(), |n| n.to_string_lossy().into_owned())
    }

    /// Forgets everything tied to the map being replaced.
    fn reset_transient(&mut self) {
        self.shape_drag = None;
        self.node_session = None;
        self.node_drag = None;
        self.placing_node = false;
        self.measure.clear();
        self.selection = None;
        self.select_drag = None;
        self.icons_revision += 1;
    }

    /// Changes how many times the map can be zoomed into. Deepening keeps
    /// everything (and the undo history); making it shallower deletes the
    /// finer layers and their nodes for good, so the history is cleared.
    /// Returns what was deleted: `(chunks, nodes)`.
    pub fn set_map_depth(&mut self, max_depth: u8) -> (usize, usize) {
        let before = self.spec().max_depth;
        let max_depth = max_depth.min(depthmap_core::MAX_DEPTH);
        if max_depth == before {
            return (0, 0);
        }
        self.end_stroke();
        self.cancel_shape();
        self.close_node(true);
        self.node_drag = None;
        self.select_drag = None;
        let lost = self.world.set_max_depth(max_depth);
        if max_depth < before {
            self.clear_history();
            self.selection = None;
        }
        self.constrain();
        self.last_cell = None;
        self.status = if max_depth < before && lost != (0, 0) {
            format!("Depth lowered to {max_depth}: removed {} chunks of detail and {} nodes", lost.0, lost.1)
        } else {
            format!("Map depth is now {max_depth}")
        };
        lost
    }

    /// Starts an empty map of the given size and depth.
    pub fn new_map(&mut self, spec: MapSpec) {
        self.end_stroke();
        self.reset_transient();
        self.world = World::with_spec(spec);
        self.clear_history();
        self.path = None;
        self.saved_revision = self.world.revision();
        self.status = match spec.extent(0) {
            Some((w, h)) => format!("New map {w}x{h}, {} zoom levels", spec.max_depth),
            None => String::new(),
        };
        self.fit_view();
    }

    /// Saves to the current path. Returns false if there is no path yet.
    pub fn save(&mut self) -> bool {
        match self.path.clone() {
            Some(p) => {
                self.save_to(&p);
                true
            }
            None => false,
        }
    }

    pub fn save_to(&mut self, path: &Path) {
        self.end_stroke();
        self.end_shape();
        match io::save(&self.world, path) {
            Ok(()) => {
                self.path = Some(path.to_path_buf());
                self.saved_revision = self.world.revision();
                self.touched = Some(path.to_path_buf());
                self.status = format!("Saved {}", path.display());
            }
            Err(e) => self.status = format!("Save failed: {e}"),
        }
    }

    /// Loads a recovery file as unsaved work: the map belongs to `original`
    /// (or is untitled) and counts as modified until it is saved.
    pub fn restore_recovered(&mut self, file: &Path, original: Option<PathBuf>) {
        self.end_stroke();
        match io::load(file) {
            Ok(w) => {
                self.reset_transient();
                self.world = w;
                self.clear_history();
                self.path = original;
                self.saved_revision = u64::MAX;
                self.status = "Restored unsaved work".into();
                self.fit_view();
            }
            Err(e) => self.status = format!("Could not restore: {e}"),
        }
    }

    pub fn load_from(&mut self, path: &Path) {
        self.end_stroke();
        match io::load(path) {
            Ok(w) => {
                self.reset_transient();
                self.world = w;
                self.clear_history();
                self.path = Some(path.to_path_buf());
                self.saved_revision = self.world.revision();
                self.touched = Some(path.to_path_buf());
                self.status.clear();
                self.fit_view();
            }
            Err(e) => self.status = format!("Open failed: {e}"),
        }
    }

    /// The file that was last opened or saved successfully, once. The app uses
    /// this to keep its recent-maps list up to date.
    pub fn take_touched_path(&mut self) -> Option<PathBuf> {
        self.touched.take()
    }

    /// Suggested file name for the "Save as" dialog.
    pub fn file_name_for_dialog(&self) -> String {
        match &self.path {
            Some(_) => self.file_name(),
            None => "map.dmap".to_string(),
        }
    }

    pub fn title(&self) -> String {
        format!(
            "{}{} - depthmap",
            self.file_name(),
            if self.modified() { " *" } else { "" }
        )
    }

    /// Human-readable zoom factor relative to the default view, e.g. `x16`.
    pub fn zoom_label(&self) -> String {
        format_zoom(self.zoom_level())
    }

    pub fn pixels_per_cell(&self) -> f64 {
        self.camera.ppc
    }

    pub const BASE_PPC: f64 = BASE_PPC;
}

/// The cell at depth `to` that stands for `cell` at depth `from`: the
/// containing cell when going coarser, the middle sub-cell when going finer.
fn region_error(e: RegionError, verb: &str) -> String {
    match e {
        RegionError::TooLarge => format!(
            "Area too large to {verb} (over {} cells); it may be open. Zoom out or close the gap",
            crate::gui::grouped(MAX_REGION_CELLS as i64)
        ),
        RegionError::Everything => "Empty cells cannot be matched everywhere; use Connected".into(),
    }
}

fn convert_cell(cell: (i64, i64), from: u8, to: u8) -> (i64, i64) {
    if to >= from {
        let s = depthmap_core::SUBDIV.pow((to - from) as u32);
        (cell.0 * s + s / 2, cell.1 * s + s / 2)
    } else {
        let s = depthmap_core::SUBDIV.pow((from - to) as u32);
        (cell.0.div_euclid(s), cell.1.div_euclid(s))
    }
}

/// Formats a zoom level (log2 scale) as a multiplier: `x0.25`, `x16`, `x1.0e6`.
pub fn format_zoom(level: f64) -> String {
    let z = level.exp2();
    if z >= 100_000.0 {
        format!("x{z:.1e}")
    } else if z >= 100.0 {
        format!("x{z:.0}")
    } else if z >= 10.0 {
        format!("x{z:.1}")
    } else {
        format!("x{z:.2}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use depthmap_core::{cell_color, cell_texture};

    fn editor() -> Editor {
        let mut e = Editor::new();
        e.resize(1000.0, 800.0);
        e
    }

    /// Screen position of the centre of a cell at the active depth.
    fn centre_of(e: &Editor, cell: (i64, i64)) -> (f64, f64) {
        let v = e.camera.view();
        let (x, y) = v.cell_origin_px(cell.0, cell.1, e.viewport.0, e.viewport.1);
        (x + v.ppc * 0.5, y + v.ppc * 0.5)
    }

    #[test]
    fn fast_drag_leaves_no_gaps_and_undoes_as_one_stroke() {
        let mut e = editor();
        e.mouse_moved(100.0, 100.0);
        e.begin_paint();
        e.mouse_moved(900.0, 500.0); // jump of many cells in one event
        e.end_stroke();

        let (a, b) = (
            e.camera.screen_to_cell(100.0, 100.0, 1000.0, 800.0),
            e.camera.screen_to_cell(900.0, 500.0, 1000.0, 800.0),
        );
        let mut missing = 0;
        line_cells(a, b, |x, y| {
            if cell_texture(e.world.get(0, x, y)) != e.texture {
                missing += 1;
            }
        });
        assert_eq!(missing, 0);

        e.undo();
        assert_eq!(e.world.total_chunks(), 0);
        e.redo();
        assert_ne!(e.world.get(0, a.0, a.1), EMPTY);
    }

    #[test]
    fn strokes_use_the_selected_texture_and_any_colour() {
        let mut e = editor();
        e.set_texture(5);
        e.set_brush_rgb([12, 200, 99]); // not in the default table
        let before = e.world.colors.len();
        e.mouse_moved(500.0, 400.0);
        e.begin_paint();
        e.end_stroke();
        let c = e.cursor_cell().unwrap();
        let cell = e.world.get(0, c.0, c.1);
        assert_eq!(cell_texture(cell), 5);
        assert_eq!(e.world.colors.get(cell_color(cell)), [12, 200, 99]);
        assert_eq!(e.world.colors.len(), before + 1);

        // Painting again with the same colour reuses the table entry.
        e.mouse_moved(560.0, 400.0);
        e.begin_paint();
        e.end_stroke();
        assert_eq!(e.world.colors.len(), before + 1);
    }

    #[test]
    fn previewing_colours_does_not_touch_the_table() {
        let mut e = editor();
        let before = e.world.colors.len();
        for i in 0..50u8 {
            e.set_brush_rgb([i, i, i]);
        }
        assert_eq!(e.world.colors.len(), before);
    }

    #[test]
    fn painting_after_zooming_in_goes_to_the_deeper_layer() {
        let mut e = editor();
        e.mouse_moved(500.0, 400.0);
        for _ in 0..8 {
            e.zoom(1.5);
        }
        assert!(e.camera.depth >= 1);
        let d = e.camera.depth;
        let cell = e.cursor_cell().unwrap();
        let (x, y) = centre_of(&e, cell);
        e.mouse_moved(x, y);
        e.begin_paint();
        e.end_stroke();
        assert_ne!(e.world.get(d, cell.0, cell.1), EMPTY);
        assert!(e.world.layer_is_empty(0));
    }

    #[test]
    fn right_button_erases_and_brush_is_square() {
        let mut e = editor();
        e.brush_half = 1;
        e.mouse_moved(500.0, 400.0);
        e.begin_paint();
        e.end_stroke();
        let c = e.cursor_cell().unwrap();
        for dy in -1..=1 {
            for dx in -1..=1 {
                assert_ne!(e.world.get(0, c.0 + dx, c.1 + dy), EMPTY);
            }
        }
        e.begin_erase();
        e.end_stroke();
        assert_eq!(e.world.total_chunks(), 0);
    }

    #[test]
    fn panning_moves_the_view_not_the_map() {
        let mut e = editor();
        e.mouse_moved(500.0, 400.0);
        e.set_panning(true);
        let before = e.camera.world_pos();
        e.mouse_moved(564.0, 400.0); // drag right by 2 cells (32 px/cell)
        let after = e.camera.world_pos();
        assert!((before.0 - after.0 - 2.0).abs() < 1e-9);
        assert_eq!(e.world.total_chunks(), 0);
    }

    #[test]
    fn zoom_panel_actions() {
        let mut e = editor();
        e.zoom_centre(2.0);
        assert!((e.zoom_level() - 1.0).abs() < 1e-9);
        // x2 crossed the depth threshold, so we are already at depth 1.
        assert_eq!(e.camera.depth, 1);
        e.jump_depth(2);
        assert_eq!(e.camera.depth, 3);
        assert!((e.zoom_level() - 6.0).abs() < 1e-9);
        e.jump_depth(-5);
        assert_eq!(e.camera.depth, 0);
        e.set_zoom_level(3.0);
        e.reset_zoom();
        assert!(e.zoom_level().abs() < 1e-9);
        assert_eq!(format_zoom(0.0), "x1.00");
        assert_eq!(format_zoom(4.0), "x16.0");
        assert_eq!(format_zoom(-2.0), "x0.25");
        assert_eq!(format_zoom(40.0), "x1.1e12");
    }

    #[test]
    fn modified_flag_and_file_round_trip() {
        let dir = std::env::temp_dir().join(format!("depthmap-editor-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("a.dmap");

        let mut e = editor();
        assert!(!e.modified());
        assert_eq!(e.title(), "Untitled - depthmap");
        assert!(!e.save(), "untitled map has no path to save to");
        e.mouse_moved(500.0, 400.0);
        e.begin_paint();
        e.end_stroke();
        assert!(e.modified());
        assert!(e.title().contains('*'));

        e.save_to(&path);
        assert!(!e.modified());
        assert_eq!(e.file_name(), "a.dmap");
        assert!(e.save());

        let mut e2 = editor();
        e2.load_from(&path);
        assert!(!e2.modified());
        assert_eq!(e2.world.total_chunks(), 1);
        e2.new_map(MapSpec::UNBOUNDED);
        assert_eq!(e2.world.total_chunks(), 0);
        assert!(e2.path.is_none());

        e2.load_from(&dir.join("missing.dmap"));
        assert!(e2.status.starts_with("Open failed"));
        assert_eq!(e2.take_touched_path(), Some(path.clone()), "failed open must not count");
        assert_eq!(e2.take_touched_path(), None, "reported only once");
        std::fs::remove_dir_all(dir).unwrap();
    }

    // ---- map size / depth ---------------------------------------------------

    fn bounded(w: u32, h: u32, d: u8) -> Editor {
        let mut e = Editor::with_spec(MapSpec::new(w, h, d));
        e.resize(1000.0, 800.0);
        e
    }

    #[test]
    fn a_new_map_starts_fully_zoomed_out_and_centred() {
        let e = bounded(64, 32, 3);
        // 64 cells across 1000 px, with a margin: 14.4 px/cell.
        assert!((e.camera.ppc - 1000.0 / 64.0 * FIT_MARGIN).abs() < 1e-9);
        assert_eq!(e.camera.depth, 0);
        let (lo, _) = e.zoom_range();
        assert!((e.zoom_level() - lo).abs() < 1e-9);
        assert_eq!(e.camera.cell, (32, 16));
        // Both edges of the map are on screen.
        let v = e.camera.view();
        let (x0, _) = v.cell_origin_px(0, 0, 1000.0, 800.0);
        let (x1, _) = v.cell_origin_px(64, 0, 1000.0, 800.0);
        assert!(x0 > 0.0 && x1 < 1000.0);
    }

    #[test]
    fn cannot_zoom_out_past_the_map_or_in_past_its_depth() {
        let mut e = bounded(128, 128, 2);
        for _ in 0..100 {
            e.zoom(0.5);
        }
        let (lo, hi) = e.zoom_range();
        assert!((e.zoom_level() - lo).abs() < 1e-9);
        for _ in 0..200 {
            e.zoom(2.0);
        }
        assert_eq!(e.camera.depth, 2);
        assert!((e.zoom_level() - hi).abs() < 1e-9);
        e.jump_depth(5);
        assert_eq!(e.camera.depth, 2);
        e.jump_depth(-9);
        assert_eq!(e.camera.depth, 0);
        e.set_zoom_level(-50.0);
        assert!((e.zoom_level() - lo).abs() < 1e-9);
    }

    #[test]
    fn small_maps_do_not_zoom_out_below_normal_size() {
        let e = bounded(8, 8, 1);
        assert_eq!(e.camera.ppc, BASE_PPC);
        let (lo, _) = e.zoom_range();
        assert!(lo.abs() < 1e-12);
    }

    #[test]
    fn painting_outside_the_map_does_nothing() {
        let mut e = bounded(16, 16, 1);
        e.set_zoom_level(0.0); // 32 px/cell: the 16-cell map is 512 px wide
        e.mouse_moved(5.0, 5.0); // far above-left of the map
        e.begin_paint();
        e.mouse_moved(995.0, 795.0);
        e.end_stroke();
        for (x, y) in [(-1, -1), (16, 16), (-3, 7)] {
            assert_eq!(e.world.get(0, x, y), EMPTY);
        }
        assert!(e.world.get(0, 8, 8) != EMPTY, "the stroke crosses the map");
        for y in -30..60 {
            for x in -30..60 {
                if !e.spec().contains(0, x, y) {
                    assert_eq!(e.world.get(0, x, y), EMPTY, "({x},{y})");
                }
            }
        }
    }

    #[test]
    fn panning_keeps_the_view_over_the_map() {
        let mut e = bounded(256, 256, 2);
        e.set_zoom_level(0.0);
        for _ in 0..200 {
            e.pan_keys(-2000.0, -2000.0);
        }
        let (w, h) = e.spec().extent(e.camera.depth).unwrap();
        assert!(e.camera.cell.0 >= 0 && e.camera.cell.0 < w);
        assert!(e.camera.cell.1 >= 0 && e.camera.cell.1 < h);
        for _ in 0..200 {
            e.pan_keys(2000.0, 2000.0);
        }
        assert!(e.camera.cell.0 < w && e.camera.cell.1 < h);
        // When the whole map is visible the view stays centred.
        e.set_zoom_level(e.zoom_range().0);
        e.pan_keys(500.0, 500.0);
        let (w0, h0) = e.spec().extent(0).unwrap();
        assert_eq!(e.camera.cell, (w0 / 2, h0 / 2));
    }

    #[test]
    fn new_map_replaces_size_depth_and_view_and_fit_view_resets() {
        let mut e = bounded(64, 64, 1);
        e.mouse_moved(500.0, 400.0);
        e.begin_paint();
        e.end_stroke();
        e.new_map(MapSpec::new(200, 100, 5));
        assert_eq!(e.spec(), MapSpec::new(200, 100, 5));
        assert_eq!(e.world.total_chunks(), 0);
        assert!(!e.modified() && e.status.contains("200x100"));
        e.set_zoom_level(6.0);
        e.reset_view();
        assert_eq!(e.camera.depth, 0);
        assert!((e.zoom_level() - e.zoom_range().0).abs() < 1e-9);
    }

    #[test]
    fn size_and_depth_survive_save_and_open() {
        let dir = std::env::temp_dir().join(format!("depthmap-size-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("s.dmap");
        let mut e = bounded(96, 48, 4);
        e.save_to(&path);
        let mut e2 = editor();
        e2.load_from(&path);
        assert_eq!(e2.spec(), MapSpec::new(96, 48, 4));
        assert!((e2.zoom_level() - e2.zoom_range().0).abs() < 1e-9);
        std::fs::remove_dir_all(dir).unwrap();
    }

    // ---- shapes ----------------------------------------------------------------

    /// Mouse position (pixels) at the centre of a cell of the active depth.
    fn at(e: &mut Editor, cell: (i64, i64)) {
        let (x, y) = centre_of(e, cell);
        e.mouse_moved(x, y);
    }

    fn count(e: &Editor, depth: u8, x: std::ops::RangeInclusive<i64>, y: std::ops::RangeInclusive<i64>) -> usize {
        let mut n = 0;
        for yy in y {
            for xx in x.clone() {
                if e.world.get(depth, xx, yy) != EMPTY {
                    n += 1;
                }
            }
        }
        n
    }

    #[test]
    fn dragging_a_rectangle_previews_live_and_is_one_undo_step() {
        let mut e = editor();
        e.shape = Shape::Rectangle;
        e.fill = Fill::Solid;
        at(&mut e, (0, 0));
        e.begin_shape(false);
        assert!(e.shape_active());
        at(&mut e, (4, 2));
        assert_eq!(count(&e, 0, -2..=8, -2..=8), 15, "5 x 3 live preview");
        at(&mut e, (1, 1)); // shrink: the old preview is rewound
        assert_eq!(count(&e, 0, -2..=8, -2..=8), 4);
        at(&mut e, (6, 3));
        e.end_shape();
        assert!(!e.shape_active());
        assert_eq!(count(&e, 0, -2..=9, -2..=9), 28);
        assert!(e.modified());

        e.undo();
        assert_eq!(e.world.total_chunks(), 0, "one undo removes the whole shape");
        e.redo();
        assert_eq!(count(&e, 0, -2..=9, -2..=9), 28);
    }

    #[test]
    fn shape_uses_texture_colour_and_current_depth() {
        let mut e = editor();
        e.set_texture(7);
        e.set_brush_rgb([1, 2, 3]);
        for _ in 0..8 {
            e.zoom_centre(1.5);
        }
        let d = e.camera.depth;
        assert!(d >= 1);
        let cell = e.camera.screen_to_cell(500.0, 400.0, 1000.0, 800.0);
        e.fill = Fill::Solid;
        at(&mut e, cell);
        e.begin_shape(false);
        at(&mut e, (cell.0 + 2, cell.1 + 1));
        e.end_shape();
        let m = e.world.get(d, cell.0 + 1, cell.1);
        assert_eq!(cell_texture(m), 7);
        assert_eq!(e.world.colors.get(cell_color(m)), [1, 2, 3]);
        assert!(e.world.layer_is_empty(0));
    }

    #[test]
    fn cancelling_a_shape_restores_the_map_and_the_saved_flag() {
        let mut e = editor();
        e.mouse_moved(500.0, 400.0);
        e.begin_paint();
        e.end_stroke();
        e.save_to(&std::env::temp_dir().join(format!("depthmap-cancel-{}.dmap", std::process::id())));
        assert!(!e.modified());
        let before: Vec<_> = (-5..10).map(|x| e.world.get(0, x, 0)).collect();
        e.fill = Fill::Solid;
        e.shape = Shape::Ellipse;
        at(&mut e, (-3, -3));
        e.begin_shape(false);
        at(&mut e, (8, 6));
        assert!(count(&e, 0, -5..=10, -5..=10) > 5);
        e.cancel_shape();
        assert!(!e.shape_active() && !e.modified());
        let after: Vec<_> = (-5..10).map(|x| e.world.get(0, x, 0)).collect();
        assert_eq!(before, after);
        assert!(!e.history.can_redo());
        let _ = std::fs::remove_file(std::env::temp_dir().join(format!("depthmap-cancel-{}.dmap", std::process::id())));
    }

    #[test]
    fn shapes_overwrite_and_erase_shapes_restore_on_undo() {
        let mut e = editor();
        e.fill = Fill::Solid;
        at(&mut e, (0, 0));
        e.begin_shape(false);
        at(&mut e, (5, 5));
        e.end_shape();
        assert_eq!(count(&e, 0, -1..=6, -1..=6), 36);
        // Shift (erase=true) removes the inside of a smaller rectangle.
        at(&mut e, (1, 1));
        e.begin_shape(true);
        at(&mut e, (4, 4));
        e.end_shape();
        assert_eq!(count(&e, 0, -1..=6, -1..=6), 36 - 16);
        e.undo();
        assert_eq!(count(&e, 0, -1..=6, -1..=6), 36);
        // The eraser toggle does the same without Shift, for brush and shape.
        e.eraser = true;
        at(&mut e, (0, 0));
        e.begin_shape(false);
        at(&mut e, (5, 5));
        e.end_shape();
        assert_eq!(e.world.total_chunks(), 0);
        e.undo();
        at(&mut e, (2, 2));
        e.begin_paint();
        e.end_stroke();
        assert_eq!(e.world.get(0, 2, 2), EMPTY);
    }

    #[test]
    fn lines_and_patterns_and_borders_through_the_editor() {
        let mut e = editor();
        e.shape = Shape::Line;
        e.fill = Fill::Outline;
        at(&mut e, (0, 0));
        e.begin_shape(false);
        at(&mut e, (9, 0));
        e.end_shape();
        assert_eq!(count(&e, 0, -1..=10, -1..=1), 10);

        e.shape = Shape::Rectangle;
        e.fill = Fill::Dither50;
        e.border = true;
        at(&mut e, (0, -11));
        e.begin_shape(false);
        at(&mut e, (9, -2));
        e.end_shape();
        let n = count(&e, 0, 0..=9, -11..=-2);
        // Solid border (36 cells) plus half of the 8 x 8 interior.
        assert_eq!(n, 36 + 32);
    }

    #[test]
    fn zooming_during_a_drag_moves_the_shape_to_the_new_depth() {
        let mut e = editor();
        e.fill = Fill::Solid;
        at(&mut e, (0, 0));
        e.begin_shape(false);
        at(&mut e, (3, 3));
        assert!(!e.world.layer_is_empty(0));
        for _ in 0..8 {
            e.zoom(1.5); // wheel zoom around the mouse, crossing into depth 1
        }
        assert!(e.camera.depth >= 1);
        e.end_shape();
        // The preview at depth 0 was rewound; the shape now lives at the new depth.
        assert!(e.world.layer_is_empty(0));
        assert!(!e.world.layer_is_empty(e.camera.depth));
        e.undo();
        assert_eq!(e.world.total_chunks(), 0);
    }

    #[test]
    fn a_shape_cannot_start_during_a_stroke_and_strokes_wait_for_shapes() {
        let mut e = editor();
        e.mouse_moved(400.0, 400.0);
        e.begin_paint();
        e.begin_shape(false);
        assert!(!e.shape_active());
        e.end_stroke();
        e.begin_shape(false);
        assert!(e.shape_active());
        e.begin_paint(); // ignored while the shape is dragged
        e.mouse_moved(600.0, 500.0);
        e.end_stroke();
        e.end_shape();
        e.undo();
        e.undo();
        assert_eq!(e.world.total_chunks(), 0);
    }

    #[test]
    fn convert_cell_round_trips_through_a_finer_depth() {
        assert_eq!(convert_cell((3, -2), 1, 2), (3 * 4 + 2, -2 * 4 + 2));
        let fine = convert_cell((3, -2), 1, 3);
        assert_eq!(convert_cell(fine, 3, 1), (3, -2));
        assert_eq!(convert_cell((-1, 5), 2, 2), (-1 * 1 + 0, 5));
    }

    #[test]
    fn hover_info_names_the_cell_and_its_parent() {
        let mut e = bounded(16, 16, 3);
        assert_eq!(e.hover_info(), None);
        e.set_zoom_level(0.0);
        e.mouse_moved(500.0, 400.0);
        let h = e.hover_info().unwrap();
        assert_eq!((h.depth, h.parent, h.inside), (0, None, true));
        assert_eq!(h.text(), format!("d0 cell {},{}", h.cell.0, h.cell.1));

        e.set_zoom_level(4.0); // depth 2
        e.mouse_moved(500.0, 400.0);
        let h = e.hover_info().unwrap();
        assert_eq!(h.depth, 2);
        let p = h.parent.unwrap();
        assert_eq!(p, (h.cell.0.div_euclid(4), h.cell.1.div_euclid(4)));
        assert!(h.text().contains("in d1 cell"));
        // The parent really contains the cell: it is the cell under the mouse one depth up.
        let up = e.camera.at_depth(1);
        let (vw, vh) = e.viewport;
        let px = up.frac.0 + (500.0 - vw * 0.5) / up.ppc;
        let py = up.frac.1 + (400.0 - vh * 0.5) / up.ppc;
        assert_eq!(p, (up.cell.0 + px.floor() as i64, up.cell.1 + py.floor() as i64));

        e.mouse_moved(1.0, 1.0);
        e.set_zoom_level(0.0);
        e.mouse_moved(0.0, 0.0);
        assert!(!e.hover_info().unwrap().inside, "off the map");
    }

    fn node_editor() -> Editor {
        let mut e = editor();
        e.icons_dir = std::env::temp_dir().join(format!("depthmap-icons-{}", std::process::id()));
        e
    }

    #[test]
    fn placing_a_node_opens_its_popup_and_undo_removes_it() {
        let mut e = node_editor();
        e.start_placing_node();
        e.mouse_moved(500.0, 400.0);
        let id = e.place_node_at_cursor().expect("placed");
        assert!(!e.placing_node);
        assert_eq!(e.open_node_id(), Some(id));
        let mut n = e.world.node(id).unwrap().clone();
        n.name = "Inn".into();
        n.description = "Cosy".into();
        e.update_open_node(n);
        e.close_node(true);
        assert_eq!(e.world.node(id).unwrap().name, "Inn");
        e.undo();
        assert!(e.world.node(id).is_none());
        e.redo();
        assert_eq!(e.world.node(id).unwrap().name, "Inn");
    }

    #[test]
    fn cancelling_a_new_node_removes_it_and_leaves_the_map_unmodified() {
        let mut e = node_editor();
        e.start_placing_node();
        e.mouse_moved(500.0, 400.0);
        let id = e.place_node_at_cursor().unwrap();
        e.close_node(false);
        assert!(e.world.node(id).is_none());
        assert!(!e.history.can_undo());
    }

    #[test]
    fn clicking_opens_and_dragging_moves_a_node() {
        let mut e = node_editor();
        e.start_placing_node();
        e.mouse_moved(500.0, 400.0);
        let id = e.place_node_at_cursor().unwrap();
        e.close_node(true);
        let before = e.world.node(id).unwrap().clone();
        let (px, py) = centre_of(&e, (before.x, before.y));

        e.mouse_moved(px, py);
        assert_eq!(e.node_at(px, py), Some(id));
        assert!(e.press_node());
        e.end_node_drag();
        assert_eq!(e.open_node_id(), Some(id), "a click opens it");
        e.close_node(true);

        e.mouse_moved(px, py);
        assert!(e.press_node());
        e.mouse_moved(px + 100.0, py + 50.0);
        e.end_node_drag();
        let after = e.world.node(id).unwrap();
        assert_ne!((after.x, after.y), (before.x, before.y));
        assert_eq!(e.open_node_id(), None);
        e.undo();
        assert_eq!((e.world.node(id).unwrap().x, e.world.node(id).unwrap().y), (before.x, before.y));
    }

    #[test]
    fn hidden_nodes_cannot_be_hit_and_delete_works() {
        let mut e = node_editor();
        e.start_placing_node();
        e.mouse_moved(500.0, 400.0);
        let id = e.place_node_at_cursor().unwrap();
        let n = e.world.node(id).unwrap().clone();
        let (px, py) = centre_of(&e, (n.x, n.y));
        e.show_nodes = false;
        assert_eq!(e.node_at(px, py), None);
        e.show_nodes = true;
        e.close_node(true);
        e.open_node(id);
        e.delete_open_node();
        assert!(e.world.node(id).is_none());
        e.undo();
        assert!(e.world.node(id).is_some(), "deleting is undoable");
    }

    #[test]
    fn importing_a_png_copies_it_to_the_icons_folder_and_embeds_it() {
        let mut e = node_editor();
        let src_dir = e.icons_dir.with_extension("src");
        std::fs::create_dir_all(&src_dir).unwrap();
        let img = depthmap_core::icons::builtin_image(3);
        let png = depthmap_core::icons::encode_png(&img);
        let src = src_dir.join("castle.png");
        std::fs::write(&src, &png).unwrap();
        let name = e.import_icon(&src).unwrap();
        assert!(e.icons_dir.join(&name).exists());
        assert!(e.world.custom_icon(&name).is_some());
        assert_eq!(e.default_icon, Icon::Custom(name));
        let bad = src_dir.join("bad.png");
        std::fs::write(&bad, b"not a png").unwrap();
        assert!(e.import_icon(&bad).is_err());
        let _ = std::fs::remove_dir_all(&src_dir);
        let _ = std::fs::remove_dir_all(&e.icons_dir);
    }

    /// Screen position of the middle of a depth-0 cell of a bounded editor.
    fn px(e: &Editor, x: i64, y: i64) -> (f64, f64) {
        centre_of(e, (x, y))
    }

    /// A 16x16 map with a 3-cell-wide ring of cells drawn at depth 0.
    fn walled() -> Editor {
        let mut e = bounded(16, 16, 2);
        let wall = make_cell(2, 1);
        for i in 4..=11 {
            for (x, y) in [(i, 4), (i, 11), (4, i), (11, i)] {
                e.world.set(0, x, y, wall);
            }
        }
        e
    }

    fn lasso_around(e: &mut Editor, cells: ((i64, i64), (i64, i64)), shift: bool) {
        let h = e.camera.ppc / 2.0;
        let ((x0, y0), (x1, y1)) = cells;
        let (ax, ay) = px(e, x0, y0);
        let (bx, by) = px(e, x1, y1);
        let corners = [(ax - h, ay - h), (bx + h, ay - h), (bx + h, by + h), (ax - h, by + h)];
        e.mouse_moved(corners[0].0, corners[0].1);
        e.primary_press(shift);
        for c in &corners[1..] {
            e.mouse_moved(c.0, c.1);
        }
        e.mouse_moved(corners[0].0 + 4.0, corners[0].1 + 4.0);
        e.primary_release();
    }

    #[test]
    fn a_lasso_creates_a_region_and_shift_lasso_removes_from_it() {
        let mut e = walled();
        e.tool = ToolMode::Zone;
        lasso_around(&mut e, ((6, 6), (8, 8)), false);
        let i = e.active_zone().expect("a region was created and selected");
        let z = &e.world.zones()[i];
        assert_eq!(z.area().cell_count(), Some(9), "{}", e.status);
        assert!(z.contains(0, 6, 6) && z.contains(0, 8, 8) && !z.contains(0, 9, 9));
        e.settle();
        e.undo();
        assert!(e.world.zones().is_empty(), "undo removes the region");
        e.redo();
        assert_eq!(e.world.zones().len(), 1);
        // Shift removes the middle column.
        lasso_around(&mut e, ((7, 5), (7, 9)), true);
        let z = &e.world.zones()[i];
        assert_eq!(z.area().cell_count(), Some(6), "{}", e.status);
        assert!(!z.contains(0, 7, 7));
        // A second lasso adds to the same active region.
        lasso_around(&mut e, ((10, 10), (10, 10)), false);
        assert_eq!(e.world.zones().len(), 1);
        assert_eq!(e.world.zones()[i].area().cell_count(), Some(7));
    }

    #[test]
    fn smart_marking_grabs_a_room_and_a_region_shows_on_other_depths() {
        let mut e = walled();
        e.tool = ToolMode::Zone;
        e.zone_kind = ZoneKind::Connected;
        let (x, y) = px(&e, 7, 7);
        e.mouse_moved(x, y);
        e.primary_press(false); // empty floor inside the ring
        e.primary_release();
        let z = &e.world.zones()[e.active_zone().unwrap()];
        assert_eq!(z.area().cell_count(), Some(36), "{}", e.status);
        assert!(z.contains(0, 5, 5) && !z.contains(0, 4, 4), "walls are not part of the room");
        // Finer layers see it too: depth-1 cells inside (5..10) x4, not in the wall.
        assert!(z.contains(1, 5 * 4 + 1, 5 * 4 + 2));
        assert!(!z.contains(1, 4 * 4 + 1, 4 * 4 + 1));
    }

    #[test]
    fn the_selection_can_become_a_region_and_esc_cancels_a_lasso() {
        let mut e = walled();
        e.tool = ToolMode::Select;
        e.select_kind = SelectKind::Contiguous;
        let (x, y) = px(&e, 4, 4);
        e.mouse_moved(x, y);
        e.primary_press(false);
        e.primary_release(); // the whole connected wall ring
        let n = e.selection().unwrap().cell_count().unwrap();
        e.zone_from_selection();
        assert_eq!(e.world.zones().len(), 1);
        assert_eq!(e.world.zones()[0].area().cell_count(), Some(n));
        // A lasso in progress is dropped by Esc and marks nothing.
        e.tool = ToolMode::Zone;
        let h = e.camera.ppc;
        let (cx, cy) = px(&e, 7, 7);
        e.mouse_moved(cx, cy);
        e.primary_press(false);
        e.mouse_moved(cx + h, cy);
        e.mouse_moved(cx + h, cy + h);
        assert!(e.lasso_screen().is_some());
        e.escape();
        e.primary_release();
        assert!(e.lasso_screen().is_none());
        assert_eq!(e.world.zones()[0].area().cell_count(), Some(n));
    }

    #[test]
    fn copy_paste_cut_and_saved_stamps_work_through_the_select_tool() {
        let mut e = walled();
        e.stamps_dir = std::env::temp_dir().join(format!("depthmap-stamps-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&e.stamps_dir);
        e.tool = ToolMode::Select;
        let red = e.world.colors.index_of([250, 0, 0]);
        for (x, y) in [(2, 2), (3, 2), (2, 3)] {
            e.world.set(0, x, y, make_cell(4, red));
        }
        assert!(!e.copy_selection(), "no selection yet");
        e.set_selection(Some(Selection::rect(0, (2, 2), (3, 3))));
        assert!(e.copy_selection());
        assert_eq!(e.clipboard.as_ref().unwrap().filled(), 3);

        // Paste, rotated, at another spot; undo removes it in one step.
        assert!(e.start_paste());
        e.rotate_clipboard(true);
        let (x, y) = centre_of(&e, (9, 9));
        e.mouse_moved(x, y);
        let origin = e.paste_origin().unwrap();
        assert!(e.paste_at_cursor());
        let placed = (0..2).flat_map(|dy| (0..2).map(move |dx| (origin.0 + dx, origin.1 + dy)))
            .filter(|&(x, y)| e.world.get(0, x, y) != EMPTY)
            .count();
        assert_eq!(placed, 3);
        e.undo();
        assert_eq!(e.world.get(0, origin.0, origin.1), EMPTY);
        assert_eq!(e.world.get(0, 2, 2), make_cell(4, red), "the original stays");

        // Esc stops placing; a click while placing pastes instead of selecting.
        e.escape();
        assert!(!e.pasting);
        e.start_paste();
        e.begin_select();
        assert!(e.world.get(0, origin.0, origin.1) != EMPTY || e.world.get(0, origin.0 + 1, origin.1) != EMPTY);
        e.escape();

        // Cut clears the cells and can be undone.
        assert!(e.cut_selection());
        assert_eq!(e.world.get(0, 2, 2), EMPTY);
        e.undo();
        assert_eq!(e.world.get(0, 2, 2), make_cell(4, red));

        // Stamps are files that reload.
        assert!(e.save_stamp("  ").is_err());
        e.save_stamp("Corner").unwrap();
        assert_eq!(e.stamps.len(), 1);
        e.stamps.clear();
        e.stamps_loaded = false;
        e.clipboard = None;
        e.ensure_stamps();
        assert_eq!(e.stamps[0].name, "Corner");
        e.use_stamp(0);
        assert!(e.pasting && e.clipboard.is_some());
        e.delete_stamp(0);
        assert!(e.stamps.is_empty());
        let _ = std::fs::remove_dir_all(&e.stamps_dir);
    }

    #[test]
    fn routes_connect_two_nodes_and_pass_through_every_added_point() {
        use depthmap_core::node::{Icon, Node};
        let mut e = walled();
        let (a, b) = (e.world.alloc_node_id(), e.world.alloc_node_id());
        e.world.put_node(Node::new(a, 0, 3, 3, Icon::Builtin(1)));
        e.world.put_node(Node::new(b, 0, 12, 3, Icon::Builtin(1)));
        e.tool = ToolMode::Route;
        let click = |e: &mut Editor, cx: i64, cy: i64| {
            let (x, y) = px(e, cx, cy);
            e.mouse_moved(x, y);
            e.primary_press(false);
            e.primary_release();
        };
        let p = |e: &Editor, x: i64, y: i64| px(e, x, y);
        // First node: pending start; Esc cancels it.
        click(&mut e, 3, 3);
        assert_eq!(e.route_start, Some(a));
        e.escape();
        assert_eq!(e.route_start, None);
        // Second try: start then end creates a route and selects it.
        click(&mut e, 3, 3);
        click(&mut e, 12, 3);
        assert_eq!(e.world.routes().len(), 1, "{}", e.status);
        let r = &e.world.routes()[0];
        assert_eq!((r.from, r.to, r.depth), (a, b, 0));
        assert_eq!(e.active_route(), Some(0));
        // Clicking the map adds points; the curve goes through each.
        click(&mut e, 7, 9);
        click(&mut e, 9, 0);
        let r = &e.world.routes()[0];
        assert_eq!(r.via.len(), 2);
        let curve = e.route_curve_px(r).unwrap();
        for (x, y) in [p(&e, 7, 9), p(&e, 9, 0)] {
            assert!(curve.distance_to((x, y)) < 1.0, "the route misses a point");
        }
        // Points are ordered along the route: (7,9) comes before (9,0).
        assert!(r.via[0].0 < r.via[1].0);
        // Dragging a point moves it.
        let (vx, vy) = p(&e, 7, 9);
        e.mouse_moved(vx, vy);
        e.primary_press(false);
        let (nx, ny) = p(&e, 6, 11);
        e.mouse_moved(nx, ny);
        e.primary_release();
        let moved = e.world.routes()[0].via[0];
        assert_eq!((moved.0.floor(), moved.1.floor()), (6.0, 11.0));
        assert_eq!(e.world.routes()[0].via.len(), 2, "grabbing a point does not add one");
        // Right click removes a point.
        let (rx, ry) = p(&e, 6, 11);
        e.mouse_moved(rx, ry);
        e.secondary_press(false);
        e.end_shape();
        assert_eq!(e.world.routes()[0].via.len(), 1);
        // Deleting an end node hides the route but keeps it.
        e.world.remove_node(b);
        assert!(e.route_curve_px(&e.world.routes()[0]).is_none());
        assert_eq!(e.world.routes().len(), 1);
    }

    #[test]
    fn routes_show_on_their_depth_and_deeper_never_shallower() {
        use depthmap_core::node::{Icon, Node};
        let mut e = walled();
        let (a, b) = (e.world.alloc_node_id(), e.world.alloc_node_id());
        e.world.put_node(Node::new(a, 0, 3, 3, Icon::Builtin(1)));
        e.world.put_node(Node::new(b, 0, 12, 3, Icon::Builtin(1)));
        e.tool = ToolMode::Route;
        e.new_route(a, b);
        let r = e.world.routes()[0].clone();
        assert!(r.shows_at(0) && r.shows_at(1) && r.shows_at(5));
        // Seen from a deeper camera the curve is the same place, just bigger.
        let (x0, y0) = e.route_point_px(0, r.control_points(e.route_ends(&r).unwrap())[0]);
        e.camera.depth = 1;
        let (x1, y1) = e.route_point_px(0, r.control_points(e.route_ends(&r).unwrap())[0]);
        assert!(x0.is_finite() && x1.is_finite() && y0.is_finite() && y1.is_finite());
        // A route made at depth 1 is not shown at depth 0.
        let c = e.new_route(a, b).unwrap();
        assert_eq!(e.world.routes()[c].depth, 1);
        assert!(!e.world.routes()[c].shows_at(0));
        e.camera.depth = 0;
        let mid = e.route_curve_px(&e.world.routes()[0]).unwrap().points[10];
        assert_eq!(e.route_at(mid.0, mid.1), Some(0), "only the depth-0 route can be picked here");
    }

    #[test]
    fn pick_copies_tile_and_colour_and_switches_to_the_brush() {
        let mut e = walled();
        e.texture = 5;
        e.eraser = true;
        e.set_brush_rgb([1, 2, 3]);
        e.tool = ToolMode::Pick;
        let (x, y) = px(&e, 4, 4); // a wall: texture 2, colour index 1
        e.mouse_moved(x, y);
        e.primary_press(false);
        e.primary_release();
        assert_eq!(e.tool, ToolMode::Paint);
        assert_eq!(e.texture, 2);
        assert_eq!(e.brush_rgb, e.world.colors.get(1));
        assert!(!e.eraser, "picking turns the eraser off");
        assert_eq!(e.world.get(0, 4, 4), make_cell(2, 1), "picking changes nothing on the map");
        assert!(!e.history.can_undo());
    }

    #[test]
    fn picking_an_empty_cell_does_nothing_and_stays_in_pick() {
        let mut e = walled();
        e.texture = 5;
        e.tool = ToolMode::Pick;
        let (x, y) = px(&e, 2, 2); // empty, outside the ring
        e.mouse_moved(x, y);
        e.primary_press(false);
        assert_eq!(e.tool, ToolMode::Pick);
        assert_eq!(e.texture, 5);
        assert!(e.status.contains("empty"), "{}", e.status);
    }

    #[test]
    fn fill_replaces_only_the_connected_area_and_undoes_in_one_step() {
        let mut e = walled();
        e.texture = 3;
        e.set_brush_rgb([10, 20, 30]);
        e.tool = ToolMode::Fill;
        let (x, y) = px(&e, 7, 7);
        e.mouse_moved(x, y);
        e.primary_press(false);
        e.primary_release();
        let want = make_cell(3, e.world.colors.index_of([10, 20, 30]));
        assert_eq!(e.world.get(0, 5, 5), want);
        assert_eq!(e.world.get(0, 10, 10), want);
        assert_eq!(e.world.get(0, 4, 4), make_cell(2, 1), "walls untouched");
        assert_eq!(e.world.get(0, 2, 2), EMPTY, "outside the ring untouched");
        assert!(e.status.contains("Filled 36"), "{}", e.status);
        e.undo();
        assert_eq!(e.world.get(0, 5, 5), EMPTY);
        assert!(!e.history.can_undo(), "the whole fill was one step");
    }

    #[test]
    fn shift_fill_erases_and_refilling_with_the_same_thing_does_nothing() {
        let mut e = walled();
        e.tool = ToolMode::Fill;
        let (x, y) = px(&e, 4, 4);
        e.mouse_moved(x, y);
        e.primary_press(true); // shift: erase the connected wall
        assert_eq!(e.world.get(0, 4, 4), EMPTY);
        assert_eq!(e.world.get(0, 11, 11), EMPTY);
        let n = e.history.can_undo();
        let (x, y) = px(&e, 1, 1);
        e.mouse_moved(x, y);
        assert!(!e.fill_at_cursor(true), "already empty");
        assert!(n && e.status.contains("Already"));
    }

    #[test]
    fn filling_an_open_area_is_refused_instead_of_freezing() {
        let mut e = Editor::new(); // unbounded and empty
        e.mouse_moved(500.0, 400.0);
        assert!(!e.fill_at_cursor(false));
        assert!(e.status.contains("too large"), "{}", e.status);
        assert!(!e.history.can_undo());
        assert_eq!(e.world.revision(), 0, "nothing was touched");
    }

    #[test]
    fn dragging_selects_a_rectangle_and_further_drags_add_to_it() {
        let mut e = bounded(16, 16, 2);
        e.tool = ToolMode::Select;
        let (a, b) = (px(&e, 2, 2), px(&e, 4, 3));
        e.mouse_moved(a.0, a.1);
        e.primary_press(false);
        e.mouse_moved(b.0, b.1);
        assert!(e.select_preview().is_some(), "the drag is previewed");
        assert!(!e.has_selection(), "but not selected until released");
        e.primary_release();
        let s = e.selection().unwrap();
        assert_eq!(s.cell_count(), Some(3 * 2));
        assert!(s.contains(0, 4, 3) && !s.contains(0, 5, 3));

        let (c, d) = (px(&e, 10, 10), px(&e, 10, 10));
        e.mouse_moved(c.0, c.1);
        e.primary_press(false);
        e.mouse_moved(d.0, d.1);
        e.primary_release();
        let s = e.selection().unwrap();
        assert_eq!(s.cell_count(), Some(7), "OR: the first rectangle is still there");
        assert!(s.contains(0, 10, 10) && s.contains(0, 2, 2));
    }

    #[test]
    fn rectangles_are_cut_off_at_the_map_edge() {
        let mut e = bounded(16, 16, 1);
        e.tool = ToolMode::Select;
        let a = px(&e, 14, 14);
        e.mouse_moved(a.0, a.1);
        e.primary_press(false);
        e.mouse_moved(a.0 + 400.0, a.1 + 300.0); // far outside the map
        e.primary_release();
        assert_eq!(e.selection().unwrap().cell_count(), Some(4), "only the 2x2 inside");
    }

    #[test]
    fn right_click_inverts_while_selecting_and_draws_shapes_otherwise() {
        let mut e = bounded(16, 16, 1);
        e.tool = ToolMode::Select;
        e.selection = Some(Selection::rect(0, (2, 2), (3, 3)));
        e.secondary_press(false);
        let s = e.selection().unwrap();
        assert!(!s.contains(0, 2, 2) && s.contains(0, 8, 8));
        e.secondary_press(false);
        assert!(e.selection().unwrap().contains(0, 2, 2));
        // With nothing selected, inverting selects everything.
        e.clear_selection();
        e.secondary_press(false);
        assert!(e.selection().unwrap().contains(0, 0, 0));
        // Brush mode: the right button starts a shape instead.
        e.clear_selection();
        e.tool = ToolMode::Paint;
        let (x, y) = px(&e, 3, 3);
        e.mouse_moved(x, y);
        e.secondary_press(false);
        assert!(e.shape_active() && !e.has_selection());
        e.cancel_shape();
    }

    #[test]
    fn escape_backs_out_step_by_step_and_finally_clears_the_selection() {
        let mut e = bounded(16, 16, 1);
        e.selection = Some(Selection::rect(0, (1, 1), (2, 2)));
        e.start_placing_node();
        e.escape();
        assert!(!e.placing_node && e.has_selection(), "first Esc only leaves node placing");
        e.escape();
        assert!(!e.has_selection());
        e.escape(); // nothing left to do
    }

    #[test]
    fn painting_is_limited_to_the_selection() {
        let mut e = bounded(16, 16, 1);
        e.texture = 2;
        e.brush_half = 1; // 3x3 brush
        e.selection = Some(Selection::rect(0, (4, 4), (7, 7)));
        let a = px(&e, 3, 5);
        e.mouse_moved(a.0, a.1);
        e.begin_paint();
        let b = px(&e, 9, 5);
        e.mouse_moved(b.0, b.1); // sweeps across and out of the selection
        e.end_stroke();
        for x in 0..16 {
            let inside = (4..=7).contains(&x);
            assert_eq!(e.world.get(0, x, 5) != EMPTY, inside, "x={x}");
        }
        assert_eq!(e.world.get(0, 5, 3), EMPTY, "above the selection");
        assert_ne!(e.world.get(0, 5, 4), EMPTY, "the brush is 3 tall and the selection starts at row 4");
        // The eraser obeys it too.
        e.selection = Some(Selection::rect(0, (0, 0), (5, 15)));
        let c = px(&e, 3, 5);
        e.mouse_moved(c.0, c.1);
        e.begin_erase();
        let d = px(&e, 9, 5);
        e.mouse_moved(d.0, d.1);
        e.end_stroke();
        assert_eq!(e.world.get(0, 5, 5), EMPTY);
        assert_ne!(e.world.get(0, 6, 5), EMPTY, "outside the selection, survives");
    }

    #[test]
    fn shapes_and_fills_stay_inside_the_selection() {
        let mut e = bounded(16, 16, 1);
        e.selection = Some(Selection::rect(0, (4, 4), (7, 7)));
        e.shape = Shape::Rectangle;
        e.fill = Fill::Solid;
        let a = px(&e, 2, 2);
        e.mouse_moved(a.0, a.1);
        e.secondary_press(false);
        let b = px(&e, 9, 9);
        e.mouse_moved(b.0, b.1);
        e.end_shape();
        assert_ne!(e.world.get(0, 5, 5), EMPTY);
        assert_eq!(e.world.get(0, 3, 3), EMPTY);
        assert_eq!(e.world.get(0, 8, 8), EMPTY);
        // Fill: the empty area is bounded by the selection, not just the map.
        let mut f = bounded(16, 16, 1);
        f.selection = Some(Selection::rect(0, (4, 4), (7, 7)));
        f.tool = ToolMode::Fill;
        let c = px(&f, 5, 5);
        f.mouse_moved(c.0, c.1);
        f.primary_press(false);
        assert_eq!(f.world.get(0, 4, 4), make_cell(f.texture, f.world.colors.index_of(f.brush_rgb)));
        assert_eq!(f.world.get(0, 8, 8), EMPTY);
        assert_eq!(f.world.get(0, 3, 4), EMPTY);
        // Clicking outside the selection with the bucket does nothing.
        let out = px(&f, 12, 12);
        f.mouse_moved(out.0, out.1);
        assert!(!f.fill_at_cursor(false));
        assert!(f.status.contains("outside the selection"));
    }

    #[test]
    fn clicking_selects_connected_or_matching_tiles() {
        let mut e = walled();
        e.world.set(0, 14, 1, make_cell(2, 1)); // a lone cell of the same kind as the wall
        e.tool = ToolMode::Select;
        e.select_kind = SelectKind::Contiguous;
        let w = px(&e, 4, 4);
        e.mouse_moved(w.0, w.1);
        e.primary_press(false);
        e.primary_release();
        let s = e.selection().unwrap().clone();
        assert_eq!(s.cell_count(), Some(28), "the ring only");
        assert!(!s.contains(0, 14, 1));

        e.clear_selection();
        e.select_kind = SelectKind::Matching;
        e.primary_press(false);
        e.primary_release();
        assert_eq!(e.selection().unwrap().cell_count(), Some(29), "the ring and the lone cell");

        // Connected selection of empty space works; "same tiles" on empty is refused.
        e.clear_selection();
        let o = px(&e, 0, 0);
        e.mouse_moved(o.0, o.1);
        e.select_kind = SelectKind::Matching;
        e.primary_press(false);
        assert!(!e.has_selection() && e.status.contains("Empty cells"));
        e.select_kind = SelectKind::Contiguous;
        e.primary_press(false);
        assert_eq!(e.selection().unwrap().cell_count(), Some(256 - 29 - 36 + 0 - 0), "outside area");
    }

    #[test]
    fn a_selection_made_zoomed_out_still_limits_painting_when_zoomed_in() {
        let mut e = bounded(16, 16, 2);
        e.selection = Some(Selection::rect(0, (4, 4), (4, 4))); // one coarse cell
        // Go into depth 1 right at that cell.
        let (x, y) = px(&e, 4, 4);
        e.mouse_moved(x, y);
        e.zoom(4.0);
        assert!(e.camera.depth >= 1);
        let d = e.camera.depth;
        let s = depthmap_core::SUBDIV.pow(d as u32);
        let inside = e.cursor_cell().unwrap();
        assert!((4 * s..5 * s).contains(&inside.0) && (4 * s..5 * s).contains(&inside.1));
        assert!(e.selected(d, inside.0, inside.1), "the zoomed-in cell is inside the coarse cell");
        assert!(e.selected(d, 4 * s, 5 * s - 1) && e.selected(d, 5 * s - 1, 4 * s));
        assert!(!e.selected(d, 4 * s - 1, 4 * s + 1) && !e.selected(d, 5 * s, 4 * s + 1));
        assert!(!e.selected(d, 4 * s + 1, 4 * s - 1) && !e.selected(d, 4 * s + 1, 5 * s));
    }

    #[test]
    fn new_and_loaded_maps_start_without_a_selection() {
        let mut e = bounded(16, 16, 1);
        e.selection = Some(Selection::all(0));
        e.new_map(MapSpec::new(8, 8, 1));
        assert!(!e.has_selection());
        assert_eq!(e.selection_summary(), None);
        e.select_all();
        assert!(e.selection_summary().unwrap().contains("Everything"));
    }

    #[test]
    fn a_2x_icon_on_a_corner_covers_exactly_the_2x2_cells_around_it() {
        let mut e = bounded(16, 16, 1);
        e.icons_dir = std::env::temp_dir().join(format!("depthmap-corner-{}", std::process::id()));
        e.node_snap = Snap::Auto;
        e.start_placing_node();
        // Aim at the grid corner between cells 7|8 and 7|8.
        let (cx, cy) = e.camera.view().cell_origin_px(8, 8, 1000.0, 800.0);
        e.mouse_moved(cx + 1.0, cy + 1.0);
        let id = e.place_node_at_cursor().unwrap();
        let mut n = e.world.node(id).unwrap().clone();
        assert!(!n.edge, "a new 1x icon is centred on a cell");
        n.scale = 2.0;
        n.resnap();
        e.update_open_node(n);
        e.close_node(true);
        // Drag it onto the corner by moving the mouse there.
        e.mouse_moved(cx + 1.0, cy + 1.0);
        let at = e.node_screen(e.world.node(id).unwrap()).unwrap();
        e.mouse_moved(at.centre.0, at.centre.1);
        assert!(e.press_node());
        e.mouse_moved(cx + 2.0, cy + 2.0);
        e.end_node_drag();
        e.close_node(true);
        let n = e.world.node(id).unwrap().clone();
        assert!(n.edge);
        assert_eq!(n.position(), (8.0, 8.0), "centred on the corner of cells 7|8");
        let s = e.node_screen(&n).unwrap();
        let ppc = e.camera.view().ppc;
        assert!((s.centre.0 - cx).abs() < 1e-6 && (s.centre.1 - cy).abs() < 1e-6, "{s:?} vs {cx},{cy}");
        assert!((s.size - 2.0 * ppc).abs() < 1e-6, "twice the cell size");
        // Its edges are on the cell grid: left edge at cell 7's left side.
        let left = e.camera.view().cell_origin_px(7, 7, 1000.0, 800.0);
        assert!((s.centre.0 - s.size / 2.0 - left.0).abs() < 1e-6);
    }

    #[test]
    fn centre_snapping_keeps_even_icons_on_cell_centres_and_scale_range_is_01_to_10() {
        use depthmap_core::node::{MAX_SCALE, MIN_SCALE};
        assert_eq!((MIN_SCALE, MAX_SCALE), (0.1, 10.0));
        let mut e = bounded(16, 16, 1);
        e.node_snap = Snap::Centre;
        e.start_placing_node();
        e.mouse_moved(500.0, 400.0);
        let id = e.place_node_at_cursor().unwrap();
        let mut n = e.world.node(id).unwrap().clone();
        n.scale = 4.0;
        n.resnap();
        e.update_open_node(n);
        assert!(!e.world.node(id).unwrap().edge);
        let mut n = e.world.node(id).unwrap().clone();
        n.scale = 50.0;
        e.update_open_node(n);
        assert_eq!(e.world.node(id).unwrap().scale, MAX_SCALE);
    }

    #[test]
    fn lowering_the_map_depth_clears_history_and_keeps_the_camera_valid() {
        let mut e = bounded(16, 16, 3);
        e.set_zoom_level(6.0); // depth 3
        assert_eq!(e.camera.depth, 3);
        e.world.set(3, 1, 1, make_cell(2, 1));
        e.begin_paint();
        e.end_stroke();
        let lost = e.set_map_depth(1);
        assert_eq!(lost.0, 1);
        assert!(!e.history.can_undo());
        assert!(e.camera.depth <= 1, "the camera climbs back up: {}", e.camera.depth);
        assert!(e.status.contains("Depth lowered"));
        // Deepening keeps the history.
        e.start_placing_node();
        e.mouse_moved(500.0, 400.0);
        e.place_node_at_cursor().unwrap();
        e.close_node(true);
        assert!(e.history.can_undo());
        e.set_map_depth(5);
        assert!(e.history.can_undo());
        assert_eq!(e.spec().max_depth, 5);
        e.set_zoom_level(10.0);
        assert!(e.camera.depth >= 4, "the new levels can be zoomed into");
    }

    #[test]
    fn regions_tiles_and_heights_undo_and_redo_in_order_with_cells() {
        let mut e = bounded(32, 32, 1);
        e.mouse_moved(400.0, 300.0);
        e.begin_paint();
        e.end_stroke();
        e.world.set_tile_height(3, 99);
        e.settle();
        e.world.add_zone(depthmap_core::zone::Zone::new("Z", [1, 2, 3], 0));
        e.settle();
        e.world.set_tile_height(3, 120);
        e.world.set_color_height(5, 7);
        e.settle(); // two changes before the next settle are one step
        assert_eq!(e.world.tile_height(3), 120);
        e.undo();
        assert_eq!((e.world.tile_height(3), e.world.color_height(5)), (99, 0));
        assert_eq!(e.world.zones().len(), 1);
        e.undo();
        assert!(e.world.zones().is_empty());
        e.undo();
        assert_eq!(e.world.tile_height(3), depthmap_core::texture::default_heights()[3]);
        assert!(e.history.can_undo(), "the painted stroke is still undoable");
        e.redo();
        e.redo();
        e.redo();
        assert_eq!((e.world.tile_height(3), e.world.color_height(5)), (120, 7));
        assert_eq!(e.world.zones().len(), 1);
        // New work clears the redo stack.
        e.undo();
        e.world.set_tile_height(1, 5);
        e.settle();
        e.redo();
        assert_eq!(e.world.tile_height(1), 5);
        assert_eq!(e.world.tile_height(3), 99, "redo did nothing after new work");
    }

    #[test]
    fn a_new_map_starts_with_clean_undo() {
        let mut e = bounded(8, 8, 1);
        e.world.set_tile_height(2, 1);
        e.settle();
        e.new_map(MapSpec::new(8, 8, 1));
        e.undo();
        assert_eq!(e.world.tile_height(2), depthmap_core::texture::default_heights()[2]);
    }

    #[test]
    fn measuring_counts_cells_across_legs_and_depths() {
        fn mclick(e: &mut Editor, x: i64, y: i64) {
            let (px, py) = centre_of(e, (x, y));
            e.mouse_moved(px, py);
            e.primary_press(false);
            e.primary_release();
        }
        let mut e = bounded(64, 64, 2);
        e.tool = ToolMode::Measure;
        assert!(e.measure_text().is_none());
        mclick(&mut e, 10, 10);
        assert!(e.measure_text().is_some() || e.measure.len() == 1);
        // A second click 3 right and 4 down is 5 cells away.
        mclick(&mut e, 13, 14);
        let (total, (dx, dy)) = e.measure_totals().unwrap();
        assert!((total - 5.0).abs() < 0.6, "{total}");
        assert_eq!((dx, dy), (0.0, 0.0), "the last leg runs to the mouse, which is on the last point");
        let (px, py) = centre_of(&e, (13, 20));
        e.mouse_moved(px, py);
        let (total, (dx, dy)) = e.measure_totals().unwrap();
        assert!((total - 11.0).abs() < 0.6 && dx < 0.6 && (dy - 6.0).abs() < 0.6, "{total} {dx} {dy}");
        // Right click drops the last point; Esc clears.
        e.secondary_press(false);
        assert_eq!(e.measure.len(), 1);
        e.escape();
        assert!(e.measure.is_empty());
        // The first point fixes the layer; deeper depths report depth-0 cells too.
        e.camera.depth = 1;
        mclick(&mut e, 0, 0);
        mclick(&mut e, 4, 0);
        let t = e.measure_text().unwrap();
        assert!(t.contains("depth-0"), "{t}");
    }

    #[test]
    fn brush_styles_lay_down_cells_differently() {
        let paint = |style: BrushStyle, mix: Vec<([u8; 3], u8)>| {
            let mut e = bounded(32, 32, 1);
            e.brush_style = style;
            e.brush_mix = mix;
            e.brush_half = 5; // 11 x 11
            e.texture = 4;
            e.set_brush_rgb([200, 100, 50]);
            let (px, py) = centre_of(&e, (16, 16));
            e.mouse_moved(px, py);
            e.begin_paint();
            e.end_stroke();
            let mut cells = Vec::new();
            for y in 11..=21 {
                for x in 11..=21 {
                    cells.push(e.world.get(0, x, y));
                }
            }
            (e, cells)
        };
        let (_, solid) = paint(BrushStyle::Solid, vec![]);
        assert!(solid.iter().all(|&c| c == solid[0] && c != EMPTY));

        let (_, dither) = paint(BrushStyle::Dither, vec![]);
        let filled = dither.iter().filter(|&&c| c != EMPTY).count();
        assert_eq!(filled, 61, "a checkerboard of 11x11 has 61 of one colour");

        let (_, spray) = paint(BrushStyle::Spray, vec![]);
        let filled = spray.iter().filter(|&&c| c != EMPTY).count();
        assert!((15..=70).contains(&filled), "about a third of 121: {filled}");

        let (_, mottled) = paint(BrushStyle::Mottled, vec![]);
        let colours: std::collections::HashSet<_> = mottled.iter().map(|&c| depthmap_core::chunk::cell_color(c)).collect();
        assert!(colours.len() >= 3 && mottled.iter().all(|&c| depthmap_core::chunk::cell_texture(c) == 4));

        let (e, mix) = paint(BrushStyle::PaletteMix, vec![([255, 0, 0], 1), ([0, 255, 0], 2), ([0, 0, 255], 3)]);
        let textures: std::collections::HashSet<_> = mix.iter().map(|&c| depthmap_core::chunk::cell_texture(c)).collect();
        assert_eq!(textures, [1u8, 2, 3].into_iter().collect(), "all three entries appear");
        assert!(e.world.colors.as_slice().contains(&[0, 255, 0]));

        // The eraser ignores styles.
        let mut e2 = bounded(32, 32, 1);
        e2.brush_style = BrushStyle::Spray;
        e2.brush_half = 3;
        let (px, py) = centre_of(&e2, (16, 16));
        e2.mouse_moved(px, py);
        e2.begin_paint();
        e2.end_stroke();
        e2.brush_style = BrushStyle::Dither;
        e2.eraser = true;
        e2.begin_paint();
        e2.end_stroke();
        assert!((13..=19).all(|y| (13..=19).all(|x| e2.world.get(0, x, y) == EMPTY)), "erased completely");
    }
}
