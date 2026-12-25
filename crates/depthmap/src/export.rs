//! Exporting the map as a PNG: the same renderer and overlay drawing as the
//! screen, pointed at an offscreen texture sized to the chosen area.

use crate::editor::{Editor, ToolMode};
use crate::gui::{Gui, draw_map_overlays};
use crate::renderer::{RenderOptions, Renderer};
use depthmap_core::SUBDIV;
use depthmap_core::camera::BASE_PPC;
use std::path::Path;

/// Longest side of an exported image.
pub const MAX_SIDE: u32 = 16_384;
/// Most pixels in an exported image (4 bytes each, plus a copy to read back).
pub const MAX_PIXELS: u64 = 64_000_000;
pub const MIN_PX_PER_CELL: u32 = 1;
pub const MAX_PX_PER_CELL: u32 = 256;
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExportArea {
    WholeMap,
    Selection,
    /// What is on screen now.
    View,
    /// The bounding box of one region ([`ExportOptions::region`]).
    Region,
}

impl ExportArea {
    pub const ALL: [ExportArea; 4] =
        [ExportArea::WholeMap, ExportArea::Selection, ExportArea::View, ExportArea::Region];

    pub fn name(self) -> &'static str {
        match self {
            ExportArea::WholeMap => "Whole map",
            ExportArea::Selection => "Selection",
            ExportArea::View => "Visible view",
            ExportArea::Region => "One region",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExportOptions {
    pub area: ExportArea,
    /// The layer to draw (cells of this depth are `px_per_cell` pixels wide).
    pub depth: u8,
    pub px_per_cell: u32,
    pub grid: bool,
    pub regions: bool,
    pub routes: bool,
    pub nodes: bool,
    /// Show the faded layer above, as on screen.
    pub parent_layer: bool,
    /// Which region (index in the map's list) for [`ExportArea::Region`].
    pub region: usize,
    /// Leave everything outside that region transparent.
    pub mask_to_region: bool,
    /// Size of node icons, in percent of the size on screen.
    pub icon_pct: u32,
    /// Draw only the regions at this nesting level (`None`: all levels).
    pub zone_level: Option<u32>,
    /// Size of region, route and node names, in percent of the size on screen.
    pub text_pct: u32,
}

pub const MIN_ICON_PCT: u32 = 25;
pub const MAX_ICON_PCT: u32 = 300;
pub const MIN_TEXT_PCT: u32 = 50;
pub const MAX_TEXT_PCT: u32 = 400;

impl ExportOptions {
    pub fn new(depth: u8) -> Self {
        Self {
            area: ExportArea::WholeMap,
            depth,
            px_per_cell: 32,
            grid: false,
            regions: true,
            routes: true,
            nodes: true,
            parent_layer: false,
            region: 0,
            mask_to_region: false,
            icon_pct: 100,
            zone_level: None,
            text_pct: 170,
        }
    }
}

/// What an export would produce.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Plan {
    /// Top-left cell and size in cells, all at the export depth.
    pub origin: (i64, i64),
    pub cells: (i64, i64),
    pub size_px: (u32, u32),
}

impl Plan {
    pub fn megabytes(&self) -> f64 {
        self.size_px.0 as f64 * self.size_px.1 as f64 * 4.0 / 1_048_576.0
    }
}

/// Converts an inclusive cell box between depths (growing or shrinking).
fn rebase(((x0, y0), (x1, y1)): ((i64, i64), (i64, i64)), from: u8, to: u8) -> ((i64, i64), (i64, i64)) {
    if to >= from {
        let s = SUBDIV.pow((to - from) as u32);
        ((x0 * s, y0 * s), ((x1 + 1) * s - 1, (y1 + 1) * s - 1))
    } else {
        let s = SUBDIV.pow((from - to) as u32);
        ((x0.div_euclid(s), y0.div_euclid(s)), (x1.div_euclid(s), y1.div_euclid(s)))
    }
}

/// Works out the exported rectangle and image size, or says why not.
pub fn plan(ed: &Editor, opts: &ExportOptions) -> Result<Plan, String> {
    plan_inner(ed, opts, true)
}

fn plan_inner(ed: &Editor, opts: &ExportOptions, check_scale: bool) -> Result<Plan, String> {
    let spec = ed.world.spec();
    let d = opts.depth;
    if d > spec.max_depth {
        return Err(format!("This map only goes down to depth {}", spec.max_depth));
    }
    if check_scale && !(MIN_PX_PER_CELL..=MAX_PX_PER_CELL).contains(&opts.px_per_cell) {
        return Err(format!("Pixels per cell must be {MIN_PX_PER_CELL} to {MAX_PX_PER_CELL}"));
    }
    let extent = spec.extent(d);
    let ((x0, y0), (x1, y1)) = match opts.area {
        ExportArea::WholeMap => {
            let (w, h) = extent.ok_or("This map has no fixed size: export the selection or the visible view")?;
            ((0, 0), (w - 1, h - 1))
        }
        ExportArea::Selection => {
            let sel = ed.selection().ok_or("Select something first (Select tool)")?;
            let b = sel.bounds().ok_or("An \"everything but...\" selection cannot be exported")?;
            rebase(b, sel.depth(), d)
        }
        ExportArea::Region => {
            let zone = ed.world.zones().get(opts.region).ok_or("Pick a region to export")?;
            // A region with subregions covers all of them.
            let full = ed.world.zone_full_area(opts.region).ok_or("That region is too big to export")?;
            let b = full.bounds().ok_or("That region is empty")?;
            rebase(b, full.depth().max(zone.depth()), d)
        }
        ExportArea::View => {
            let (min, max) = ed.camera.at_depth(d).visible_cells(ed.viewport.0, ed.viewport.1);
            (min, max)
        }
    };
    // Keep to the map.
    let (x0, y0, x1, y1) = match extent {
        Some((w, h)) => (x0.max(0), y0.max(0), x1.min(w - 1), y1.min(h - 1)),
        None => (x0, y0, x1, y1),
    };
    if x1 < x0 || y1 < y0 {
        return Err("That area is outside the map".into());
    }
    let (cw, ch) = (x1 - x0 + 1, y1 - y0 + 1);
    let (pw, ph) = (cw.saturating_mul(opts.px_per_cell as i64), ch.saturating_mul(opts.px_per_cell as i64));
    if pw > MAX_SIDE as i64 || ph > MAX_SIDE as i64 || (pw as u64) * (ph as u64) > MAX_PIXELS {
        return Err(format!(
            "{pw} \u{d7} {ph} px is too large (at most {MAX_SIDE} px a side and {} million pixels): use fewer pixels per cell, a shallower depth or a smaller area",
            MAX_PIXELS / 1_000_000
        ));
    }
    Ok(Plan { origin: (x0, y0), cells: (cw, ch), size_px: (pw as u32, ph as u32) })
}

/// Renders the export to RGBA pixels (`width * height * 4` bytes).
pub fn render(
    ed: &mut Editor,
    opts: &ExportOptions,
    ghost_opacity: f32,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
) -> Result<(u32, u32, Vec<u8>), String> {
    render_scaled(ed, opts, ghost_opacity, device, queue, opts.px_per_cell)
}

/// A small copy of the export for the dialog: at most `max_side` pixels
/// on a side, with names and icons scaled down in step so it looks like the
/// real thing.
pub fn render_preview(
    ed: &mut Editor,
    opts: &ExportOptions,
    ghost_opacity: f32,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    max_side: u32,
) -> Result<(u32, u32, Vec<u8>), String> {
    let full = plan(ed, opts)?;
    let side = full.size_px.0.max(full.size_px.1).max(1);
    let mut small = *opts;
    if side > max_side {
        small.px_per_cell = (opts.px_per_cell as f32 * max_side as f32 / side as f32).floor().max(1.0) as u32;
    }
    let (w, h, mut rgba) = render_scaled(ed, &small, ghost_opacity, device, queue, opts.px_per_cell)?;
    if small.mask_to_region {
        mask_outside_region(ed, &small, &mut rgba)?;
    }
    Ok((w, h, rgba))
}

/// `full_ppc`: the pixels per cell of the real export, which sets how big
/// names and icons are drawn when `opts` is a scaled-down preview of it.
fn render_scaled(
    ed: &mut Editor,
    opts: &ExportOptions,
    ghost_opacity: f32,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    full_ppc: u32,
) -> Result<(u32, u32, Vec<u8>), String> {
    let plan = plan_inner(ed, opts, full_ppc == opts.px_per_cell)?;
    let (w, h) = plan.size_px;
    let max_dim = device.limits().max_texture_dimension_2d;
    if w > max_dim || h > max_dim {
        return Err(format!(
            "This graphics card handles images up to {max_dim} px a side; {w} \u{d7} {h} is too large"
        ));
    }

    // Point the editor's camera at the area, draw, then put everything back.
    let saved = (ed.camera, ed.viewport, ed.cursor_px, ed.tool, ed.show_nodes, ed.placing_node);
    let mut cam = ed.camera;
    cam.depth = opts.depth;
    cam.ppc = opts.px_per_cell as f64;
    cam.cell = (plan.origin.0 + plan.cells.0 / 2, plan.origin.1 + plan.cells.1 / 2);
    cam.frac = (0.5 * (plan.cells.0 % 2) as f64, 0.5 * (plan.cells.1 % 2) as f64);
    ed.camera = cam;
    ed.viewport = (w as f64, h as f64);
    ed.cursor_px = None;
    ed.tool = ToolMode::Paint;
    ed.show_nodes = opts.nodes;
    ed.placing_node = false;
    let result = render_inner(ed, opts, ghost_opacity, device, queue, (w, h), full_ppc);
    (ed.camera, ed.viewport, ed.cursor_px, ed.tool, ed.show_nodes, ed.placing_node) = saved;
    result.map(|data| (w, h, data))
}

fn render_inner(
    ed: &mut Editor,
    opts: &ExportOptions,
    ghost_opacity: f32,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    (w, h): (u32, u32),
    full_ppc: u32,
) -> Result<Vec<u8>, String> {
    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("export"),
        size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = target.create_view(&Default::default());
    let mut renderer = Renderer::new(device.clone(), queue.clone(), FORMAT);
    renderer.render(
        &view,
        (w, h),
        &ed.world,
        &ed.camera,
        &RenderOptions {
            cursor: None,
            brush_half: 0,
            show_grid: opts.grid,
            checker: false,
            ghost_opacity: if opts.parent_layer { ghost_opacity } else { 0.0 },
        },
    );

    // Regions, routes and nodes are egui drawings. They scale with the cell
    // size, so a 64 px cell looks like the screen zoomed in twice.
    if opts.regions || opts.routes || opts.nodes {
        let mut gui = Gui::new(device, FORMAT);
        gui.state.show_zones = opts.regions;
        gui.state.show_route_lines = opts.routes;
        gui.state.text_scale = opts.text_pct as f32 / 100.0;
        gui.state.icon_scale = opts.icon_pct as f32 / 100.0;
        gui.state.zone_level = opts.zone_level.map(|l| l as usize);
        // A preview is the real export shrunk, so its drawings shrink with it.
        let ppp = (full_ppc as f32 / BASE_PPC as f32).clamp(0.5, 4.0) * opts.px_per_cell as f32 / full_ppc as f32;
        gui.ctx.set_pixels_per_point(ppp);
        let input = || egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(w as f32 / ppp, h as f32 / ppp),
            )),
            ..Default::default()
        };
        // The first frame only prepares fonts and icons; its shapes are dropped.
        let mut first = gui.ctx.run_ui(input(), |ui| draw_map_overlays(&ui.ctx().clone(), ed, &mut gui.state));
        first.shapes.clear();
        gui.paint(device, queue, &view, [w, h], first);
        let second = gui.ctx.run_ui(input(), |ui| draw_map_overlays(&ui.ctx().clone(), ed, &mut gui.state));
        gui.paint(device, queue, &view, [w, h], second);
    }

    // Read the pixels back (rows are padded to 256 bytes).
    let row = w * 4;
    let padded = row.div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
    let buf = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("export readback"),
        size: padded as u64 * h as u64,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut enc = device.create_command_encoder(&Default::default());
    enc.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture: &target,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &buf,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(padded),
                rows_per_image: Some(h),
            },
        },
        wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
    );
    queue.submit([enc.finish()]);
    let slice = buf.slice(..);
    let (tx, rx) = std::sync::mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |r| {
        let _ = tx.send(r);
    });
    device.poll(wgpu::PollType::wait_indefinitely()).map_err(|e| format!("graphics error: {e}"))?;
    rx.recv().map_err(|e| e.to_string())?.map_err(|e| format!("could not read the image back: {e}"))?;
    let mapped = slice.get_mapped_range().map_err(|e| e.to_string())?;
    let mut out = Vec::with_capacity(row as usize * h as usize);
    for y in 0..h as usize {
        let start = y * padded as usize;
        out.extend_from_slice(&mapped[start..start + row as usize]);
    }
    Ok(out)
}

/// Makes every pixel whose cell is not in the chosen region transparent.
pub fn mask_outside_region(ed: &Editor, opts: &ExportOptions, rgba: &mut [u8]) -> Result<(), String> {
    let plan = plan_inner(ed, opts, false)?;
    let zone = ed.world.zone_full_area(opts.region).ok_or("Pick a region to export")?;
    let (w, _) = plan.size_px;
    let ppc = opts.px_per_cell as usize;
    for cy in 0..plan.cells.1 {
        for cx in 0..plan.cells.0 {
            if zone.contains(opts.depth, plan.origin.0 + cx, plan.origin.1 + cy) {
                continue;
            }
            for py in 0..ppc {
                let row = (cy as usize * ppc + py) * w as usize;
                let start = (row + cx as usize * ppc) * 4;
                rgba[start..start + ppc * 4].fill(0);
            }
        }
    }
    Ok(())
}

// ---- presets -----------------------------------------------------------------

/// A named, saved set of export choices. The region is remembered by name,
/// so a preset keeps working in any map with a region of that name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Preset {
    pub name: String,
    pub area: ExportArea,
    pub region_name: String,
    pub depth: u8,
    pub px_per_cell: u32,
    pub grid: bool,
    pub regions: bool,
    pub routes: bool,
    pub nodes: bool,
    pub parent_layer: bool,
    pub mask_to_region: bool,
    pub icon_pct: u32,
    pub text_pct: u32,
    pub zone_level: Option<u32>,
}

impl Preset {
    pub fn from_options(name: &str, o: &ExportOptions, ed: &Editor) -> Preset {
        Preset {
            name: name.trim().chars().filter(|c| !c.is_control() && *c != '|').take(40).collect(),
            area: o.area,
            region_name: ed.world.zones().get(o.region).map(|z| z.name.clone()).unwrap_or_default(),
            depth: o.depth,
            px_per_cell: o.px_per_cell,
            grid: o.grid,
            regions: o.regions,
            routes: o.routes,
            nodes: o.nodes,
            parent_layer: o.parent_layer,
            mask_to_region: o.mask_to_region,
            icon_pct: o.icon_pct,
            text_pct: o.text_pct,
            zone_level: o.zone_level,
        }
    }

    /// The options for this map: the region is looked up by name, and the
    /// depth is limited to what the map has.
    pub fn options(&self, ed: &Editor) -> Result<ExportOptions, String> {
        let mut o = ExportOptions::new(self.depth.min(ed.spec().max_depth));
        o.area = self.area;
        o.px_per_cell = self.px_per_cell.clamp(MIN_PX_PER_CELL, MAX_PX_PER_CELL);
        (o.grid, o.regions, o.routes, o.nodes) = (self.grid, self.regions, self.routes, self.nodes);
        o.parent_layer = self.parent_layer;
        o.mask_to_region = self.mask_to_region;
        o.icon_pct = self.icon_pct.clamp(MIN_ICON_PCT, MAX_ICON_PCT);
        o.text_pct = self.text_pct.clamp(MIN_TEXT_PCT, MAX_TEXT_PCT);
        o.zone_level = self.zone_level;
        if self.area == ExportArea::Region || self.mask_to_region {
            o.region = ed
                .world
                .zones()
                .iter()
                .position(|z| z.name == self.region_name)
                .ok_or_else(|| format!("This map has no region called \"{}\"", self.region_name))?;
        }
        Ok(o)
    }
}

const AREA_KEYS: [(&str, ExportArea); 4] = [
    ("whole", ExportArea::WholeMap),
    ("selection", ExportArea::Selection),
    ("view", ExportArea::View),
    ("region", ExportArea::Region),
];

/// One preset per line, fields separated by `|`.
pub fn presets_to_text(presets: &[Preset]) -> String {
    let mut out = String::new();
    for p in presets {
        let area = AREA_KEYS.iter().find(|(_, a)| *a == p.area).map_or("whole", |(k, _)| k);
        let region: String = p.region_name.chars().filter(|c| !c.is_control() && *c != '|').collect();
        let flags = [p.grid, p.regions, p.routes, p.nodes, p.parent_layer, p.mask_to_region]
            .map(|b| if b { '1' } else { '0' })
            .iter()
            .collect::<String>();
        out.push_str(&format!(
            "{}|{}|{}|{}|{}|{}|{}|{}|{}\n",
            p.name,
            area,
            region,
            p.depth,
            p.px_per_cell,
            flags,
            p.icon_pct,
            p.text_pct,
            p.zone_level.map_or("-".to_string(), |l| l.to_string())
        ));
    }
    out
}

/// Reads [`presets_to_text`] output, skipping lines that make no sense.
pub fn presets_from_text(text: &str) -> Vec<Preset> {
    text.lines()
        .filter_map(|line| {
            let f: Vec<&str> = line.split('|').collect();
            // Older files stop after the flags.
            let (name, area, region, depth, px, flags, sizes, level) = match f[..] {
                [a, b, c, d, e, g] => (a, b, c, d, e, g, None, None),
                [a, b, c, d, e, g, i, t] => (a, b, c, d, e, g, Some((i.parse::<u32>().ok()?, t.parse::<u32>().ok()?)), None),
                [a, b, c, d, e, g, i, t, l] => {
                    (a, b, c, d, e, g, Some((i.parse::<u32>().ok()?, t.parse::<u32>().ok()?)), l.parse::<u32>().ok())
                }
                _ => return None,
            };
            let flags: Vec<bool> = flags.chars().map(|c| c == '1').collect();
            if name.trim().is_empty() || flags.len() != 6 {
                return None;
            }
            Some(Preset {
                name: name.to_string(),
                area: AREA_KEYS.iter().find(|(k, _)| *k == area)?.1,
                region_name: region.to_string(),
                depth: depth.parse().ok()?,
                px_per_cell: px.parse::<u32>().ok()?.clamp(MIN_PX_PER_CELL, MAX_PX_PER_CELL),
                grid: flags[0],
                regions: flags[1],
                routes: flags[2],
                nodes: flags[3],
                parent_layer: flags[4],
                mask_to_region: flags[5],
                icon_pct: sizes.map_or(100, |s| s.0).clamp(MIN_ICON_PCT, MAX_ICON_PCT),
                text_pct: sizes.map_or(170, |s| s.1).clamp(MIN_TEXT_PCT, MAX_TEXT_PCT),
                zone_level: level,
            })
        })
        .collect()
}

/// Encodes RGBA pixels as a PNG file.
pub fn write_png(path: &Path, w: u32, h: u32, rgba: &[u8]) -> Result<(), String> {
    let file = std::fs::File::create(path).map_err(|e| e.to_string())?;
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header()
        .and_then(|mut wr| wr.write_image_data(rgba))
        .map_err(|e| e.to_string())
}

/// Renders and saves in one go; the message says what was written.
pub fn export_png(
    ed: &mut Editor,
    opts: &ExportOptions,
    ghost_opacity: f32,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    path: &Path,
) -> Result<String, String> {
    let (w, h, mut rgba) = render(ed, opts, ghost_opacity, device, queue)?;
    if opts.mask_to_region {
        mask_outside_region(ed, opts, &mut rgba)?;
    }
    write_png(path, w, h, &rgba)?;
    Ok(format!("Exported {w} \u{d7} {h} px to {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use depthmap_core::selection::Selection;
    use depthmap_core::MapSpec;

    fn editor(w: u32, h: u32, depth: u8) -> Editor {
        let mut e = Editor::with_spec(MapSpec::new(w, h, depth));
        e.resize(800.0, 600.0);
        e
    }

    #[test]
    fn a_region_can_be_exported_alone_and_the_rest_masked() {
        let mut e = editor(64, 64, 1);
        let z = depthmap_core::zone::Zone::from_area("Keep", [200, 50, 50], true, Selection::rect(0, (10, 20), (13, 22)));
        e.world.add_zone(z);
        let mut o = ExportOptions::new(0);
        o.px_per_cell = 4;
        o.area = ExportArea::Region;
        let p = plan(&e, &o).unwrap();
        assert_eq!((p.origin, p.cells, p.size_px), ((10, 20), (4, 3), (16, 12)));
        o.depth = 1;
        assert_eq!(plan(&e, &o).unwrap().cells, (16, 12), "finer layers cover the same area");
        o.region = 5;
        assert!(plan(&e, &o).is_err());

        // Mask: an L-shaped region keeps only its own cells opaque.
        let rows = [(0, vec![(0, 1)]), (1, vec![(0, 0)])].into_iter().collect();
        let l = depthmap_core::zone::Zone::from_area("L", [1, 2, 3], true, Selection::from_rows(0, rows));
        e.world.remove_zone(0);
        e.world.add_zone(l);
        let mut o = ExportOptions::new(0);
        o.px_per_cell = 2;
        o.area = ExportArea::Region;
        o.mask_to_region = true;
        let mut rgba = vec![255u8; 4 * 4 * 4];
        mask_outside_region(&e, &o, &mut rgba).unwrap();
        let alpha = |x: usize, y: usize| rgba[(y * 4 + x) * 4 + 3];
        assert_eq!((alpha(0, 0), alpha(3, 1), alpha(0, 3)), (255, 255, 255));
        assert_eq!((alpha(2, 2), alpha(3, 3)), (0, 0), "the cell outside the L is cleared");
    }

    #[test]
    fn presets_round_trip_and_follow_regions_by_name() {
        let mut e = editor(64, 64, 2);
        let z = depthmap_core::zone::Zone::from_area("Castle", [9, 9, 9], true, Selection::rect(0, (1, 1), (3, 3)));
        e.world.add_zone(depthmap_core::zone::Zone::new("Other", [1, 1, 1], 0));
        e.world.add_zone(z);
        let mut o = ExportOptions::new(1);
        o.area = ExportArea::Region;
        o.region = 1;
        o.px_per_cell = 64;
        o.grid = true;
        o.mask_to_region = true;
        o.zone_level = Some(1);
        let p = Preset::from_options("  Castle | print ", &o, &e);
        assert_eq!(p.name, "Castle  print");
        let text = presets_to_text(&[p.clone()]);
        assert_eq!(presets_from_text(&text), vec![p.clone()]);
        assert_eq!(p.options(&e).unwrap(), o);
        // Another map: the region is found by name wherever it sits in the list...
        e.world.remove_zone(0);
        assert_eq!(p.options(&e).unwrap().region, 0);
        // ...and reported when it is missing.
        e.world.remove_zone(0);
        assert!(p.options(&e).unwrap_err().contains("Castle"));
        // Older lines (no sizes, or no level) still load.
        let old = presets_from_text("A|whole||0|32|111000\nB|view||0|32|111000|150|200\n");
        assert_eq!((old[0].icon_pct, old[0].text_pct, old[0].zone_level), (100, 170, None));
        assert_eq!((old[1].icon_pct, old[1].text_pct, old[1].zone_level), (150, 200, None));
        assert!(presets_from_text("junk\n|whole||0|32|000000\nx|nope||0|32|000000\n").is_empty());
    }

    #[test]
    fn whole_map_size_follows_depth_and_pixels_per_cell() {
        let e = editor(64, 32, 2);
        let mut o = ExportOptions::new(0);
        o.px_per_cell = 16;
        let p = plan(&e, &o).unwrap();
        assert_eq!((p.cells, p.size_px, p.origin), ((64, 32), (1024, 512), (0, 0)));
        o.depth = 1;
        assert_eq!(plan(&e, &o).unwrap().size_px, (4096, 2048), "depth 1 has 4x the cells per side");
        o.depth = 3;
        assert!(plan(&e, &o).unwrap_err().contains("depth 2"));
    }

    #[test]
    fn too_large_exports_are_refused_with_advice() {
        let e = editor(100, 100, 2);
        let mut o = ExportOptions::new(2);
        o.px_per_cell = 16;
        let err = plan(&e, &o).unwrap_err();
        assert!(err.contains("too large"), "{err}");
        o.depth = 0;
        o.px_per_cell = 64;
        assert!(plan(&e, &o).is_ok());
        o.px_per_cell = 0;
        assert!(plan(&e, &o).is_err());
    }

    #[test]
    fn selection_area_is_its_bounding_box_at_the_export_depth() {
        let mut e = editor(64, 64, 2);
        let mut o = ExportOptions::new(0);
        o.area = ExportArea::Selection;
        assert!(plan(&e, &o).unwrap_err().contains("Select"));
        e.set_selection(Some(Selection::rect(1, (8, 12), (23, 15))));
        o.depth = 1;
        let p = plan(&e, &o).unwrap();
        assert_eq!((p.origin, p.cells), ((8, 12), (16, 4)));
        o.depth = 0; // shrinks to the parent cells that contain it
        let p = plan(&e, &o).unwrap();
        assert_eq!((p.origin, p.cells), ((2, 3), (4, 1)));
        o.depth = 2; // grows to the child cells
        let p = plan(&e, &o).unwrap();
        assert_eq!((p.origin, p.cells), ((32, 48), (64, 16)));
    }

    #[test]
    fn view_area_is_clipped_to_the_map() {
        let mut e = editor(8, 8, 1);
        let mut o = ExportOptions::new(0);
        o.area = ExportArea::View;
        e.camera.ppc = 32.0; // 800x600 px = 25 x 19 cells, more than the 8x8 map
        let p = plan(&e, &o).unwrap();
        assert_eq!(p.cells, (8, 8), "never bigger than the map");
    }

    #[test]
    fn rebase_between_depths() {
        assert_eq!(rebase(((1, 1), (2, 2)), 0, 1), ((4, 4), (11, 11)));
        assert_eq!(rebase(((5, 6), (9, 9)), 1, 0), ((1, 1), (2, 2)));
        assert_eq!(rebase(((-1, 0), (0, 0)), 1, 0), ((-1, 0), (0, 0)));
    }
}
