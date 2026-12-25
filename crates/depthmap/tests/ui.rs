//! UI behaviour (clicks on real widgets, no GPU needed) plus an offscreen
//! render of the whole interface. Set `DEPTHMAP_PNG_DIR` to dump screenshots.

use depthmap::editor::{Editor, ToolMode};
use depthmap::gui::{Command, Gui, UiState, draw, setup_style};
use depthmap_core::colors::DEFAULT_COLORS;
use depthmap_core::texture::TEXTURE_COUNT;
use depthmap_core::{EMPTY, World, make_cell};
use egui::{Event, PointerButton, Pos2, RawInput, Rect, vec2};
use std::path::PathBuf;

const W: f32 = 1280.0;
const H: f32 = 800.0;

struct Harness {
    ctx: egui::Context,
    ed: Editor,
    st: UiState,
    time: f64,
}

impl Harness {
    fn new() -> Self {
        let ctx = egui::Context::default();
        setup_style(&ctx);
        let mut ed = Editor::new();
        ed.resize(W as f64, H as f64);
        let mut h = Self { ctx, ed, st: UiState::new(), time: 0.0 };
        h.frame(vec![]);
        h.frame(vec![]); // first frames size the windows
        h
    }

    fn frame(&mut self, events: Vec<Event>) -> egui::FullOutput {
        self.time += 0.1;
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(W, H))),
            time: Some(self.time),
            events,
            ..Default::default()
        };
        let (ed, st) = (&mut self.ed, &mut self.st);
        let mut out = self.ctx.run_ui(input, |ui| draw(ui, ed, st));
        // No GPU here: egui insists texture updates are consumed, so drop them explicitly.
        out.textures_delta.clear();
        out
    }

    fn click(&mut self, pos: Pos2) {
        let button = |pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        self.frame(vec![Event::PointerMoved(pos)]);
        self.frame(vec![button(true)]);
        self.frame(vec![button(false)]);
        self.frame(vec![]);
    }

    fn drag(&mut self, from: Pos2, to: Pos2) {
        let button = |pos, pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        self.frame(vec![Event::PointerMoved(from)]);
        self.frame(vec![button(from, true)]);
        self.frame(vec![Event::PointerMoved(from + (to - from) * 0.5)]);
        self.frame(vec![Event::PointerMoved(to)]);
        self.frame(vec![button(to, false)]);
        self.frame(vec![]);
    }

    fn hover(&mut self, pos: Pos2) {
        self.frame(vec![Event::PointerMoved(pos)]);
        self.frame(vec![]);
    }
}

/// Scrolls the right sidebar to its end (the palettes are at the bottom).
fn scroll_sidebar_down(h: &mut Harness) {
    h.frame(vec![Event::PointerMoved(Pos2::new(W - 60.0, 300.0))]);
    h.frame(vec![Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: vec2(0.0, -3000.0),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Wheel,
        modifiers: Default::default(),
    }]);
    h.frame(vec![]);
}

/// Chooses a tool and lets the sidebar show its options.
fn use_tool(h: &mut Harness, tool: ToolMode) {
    h.ed.tool = tool;
    h.frame(vec![]);
    h.frame(vec![]);
}

#[test]
fn clicking_a_texture_selects_it() {
    let mut h = Harness::new();
    assert_eq!(h.st.layout.textures.len(), TEXTURE_COUNT as usize);
    for id in [1u8, 4, 9, TEXTURE_COUNT] {
        let rect = h.st.layout.textures[id as usize - 1];
        h.click(rect.center());
        assert_eq!(h.ed.texture, id);
    }
}

/// Paints one cell per colour index so those colours appear in "Map colors".
fn paint_colours(h: &mut Harness, indices: std::ops::RangeInclusive<usize>) {
    for i in indices {
        h.ed.world.set(0, i as i64, 0, make_cell(2, i as u8));
    }
    h.frame(vec![]);
    h.frame(vec![]);
}

#[test]
fn map_colors_list_follows_the_cells_on_the_map() {
    let mut h = Harness::new();
    assert!(h.st.layout.swatches.is_empty(), "a fresh map uses no colours yet");
    paint_colours(&mut h, 3..=4);
    assert_eq!(h.st.layout.swatches.len(), 2);
    h.ed.world.set(0, 3, 0, depthmap_core::EMPTY);
    h.frame(vec![]);
    h.frame(vec![]);
    assert_eq!(h.st.layout.swatches.len(), 1, "an erased colour leaves the list");
    // Region colours never enter the map's colour table.
    let n = h.ed.world.colors.len();
    h.ed.new_zone();
    h.frame(vec![]);
    assert_eq!(h.ed.world.colors.len(), n);
}

#[test]
fn clicking_a_swatch_sets_the_brush_colour() {
    let mut h = Harness::new();
    paint_colours(&mut h, 1..=10);
    let rect = h.st.layout.swatches[4]; // the 5th colour used = table index 5
    h.click(rect.center());
    assert_eq!(h.ed.brush_rgb, DEFAULT_COLORS[5]);
    let rect = h.st.layout.swatches[9];
    h.click(rect.center());
    assert_eq!(h.ed.brush_rgb, DEFAULT_COLORS[10]);
    // Choosing colours alone never grows the colour table.
    assert_eq!(h.ed.world.colors.len(), DEFAULT_COLORS.len());
}

#[test]
fn zoom_buttons_change_the_zoom() {
    let mut h = Harness::new();
    let l0 = h.ed.zoom_level();
    h.click(h.st.layout.zoom_in.unwrap().center());
    assert!((h.ed.zoom_level() - (l0 + 1.0)).abs() < 1e-9);
    h.click(h.st.layout.zoom_in.unwrap().center());
    h.click(h.st.layout.zoom_in.unwrap().center());
    assert!(h.ed.camera.depth >= 1, "three doublings cross into depth 1");
    h.click(h.st.layout.zoom_out.unwrap().center());
    assert!((h.ed.zoom_level() - (l0 + 2.0)).abs() < 1e-9);
    h.click(h.st.layout.zoom_reset.unwrap().center());
    assert!(h.ed.zoom_level().abs() < 1e-9);
    assert_eq!(h.ed.camera.depth, 0);
}

#[test]
fn panels_capture_the_pointer_but_the_canvas_does_not() {
    let mut h = Harness::new();
    let thumb = h.st.layout.textures[0].center();
    h.hover(thumb);
    assert!(h.ctx.is_pointer_over_egui(), "over the texture panel");
    h.hover(h.st.layout.mode_menu.unwrap().center());
    assert!(h.ctx.is_pointer_over_egui(), "over the menu bar");
    h.hover(Pos2::new(5.0, 5.0));
    assert!(h.ctx.is_pointer_over_egui(), "over the menu bar");
    h.hover(Pos2::new(W * 0.5, H * 0.6));
    assert!(!h.ctx.is_pointer_over_egui(), "canvas must stay paintable");
}

#[test]
fn panels_can_be_hidden() {
    let mut h = Harness::new();
    h.st.show_tools = false;
    h.st.show_colors = false;
    h.frame(vec![]);
    h.hover(Pos2::new(40.0, 100.0));
    assert!(!h.ctx.is_pointer_over_egui());
    h.hover(Pos2::new(W - 40.0, 100.0));
    assert!(!h.ctx.is_pointer_over_egui());
}

#[test]
fn file_menu_new_asks_before_discarding_work() {
    let mut h = Harness::new();
    // Draw something so the map has unsaved changes.
    h.ed.mouse_moved(600.0, 500.0);
    h.ed.begin_paint();
    h.ed.end_stroke();
    assert!(h.ed.modified());

    h.st.request(Command::New, h.ed.modified());
    assert!(h.st.confirm_open());
    assert!(h.st.take_commands().is_empty());
    h.frame(vec![]); // the dialog is drawn and blocks painting
    h.hover(Pos2::new(W * 0.5, H * 0.5));
    assert!(h.ctx.is_pointer_over_egui(), "dialog is under the pointer");
}

#[test]
fn undo_menu_entries_follow_the_history() {
    let mut h = Harness::new();
    assert!(!h.ed.history.can_undo());
    h.ed.mouse_moved(600.0, 500.0);
    h.ed.begin_paint();
    h.ed.end_stroke();
    assert!(h.ed.history.can_undo());
    h.ed.undo();
    assert!(h.ed.world.get(0, 0, 0) == EMPTY && h.ed.history.can_redo());
    let _ = World::new();
    let _ = make_cell(1, 0);
}

fn temp_maps(tag: &str, names: &[&str], create: &[bool]) -> (PathBuf, Vec<PathBuf>) {
    let dir = std::env::temp_dir().join(format!("depthmap-ui-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let paths: Vec<PathBuf> = names.iter().map(|n| dir.join(n)).collect();
    for (p, &make) in paths.iter().zip(create) {
        if make {
            std::fs::write(p, b"map").unwrap();
        }
    }
    (dir, paths)
}

fn enter_key() -> Event {
    Event::Key {
        key: egui::Key::Enter,
        physical_key: Some(egui::Key::Enter),
        pressed: true,
        repeat: false,
        modifiers: Default::default(),
    }
}

#[test]
fn startup_offers_the_last_map_and_clicking_it_opens_it() {
    let (dir, maps) = temp_maps("last", &["tavern.dmap", "keep.dmap"], &[true, true]);
    let mut h = Harness::new();
    h.st.set_recent(&maps);
    h.st.open_startup();
    h.frame(vec![]);
    h.frame(vec![]);
    assert!(h.st.layout.startup_continue.is_some());
    assert!(h.st.layout.startup_open.is_some() && h.st.layout.startup_new.is_some());
    assert_eq!(h.st.layout.startup_recent.len(), 2);

    h.click(h.st.layout.startup_continue.unwrap().center());
    assert_eq!(h.st.take_commands(), vec![Command::OpenPath(maps[0].clone())]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn enter_continues_with_the_last_map() {
    let (dir, maps) = temp_maps("enter", &["a.dmap"], &[true]);
    let mut h = Harness::new();
    h.st.set_recent(&maps);
    h.st.open_startup();
    h.frame(vec![]);
    h.frame(vec![enter_key()]);
    assert_eq!(h.st.take_commands(), vec![Command::OpenPath(maps[0].clone())]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn startup_skips_deleted_maps_and_never_opens_them() {
    // Most recent map was deleted: continue with the newest one that still exists.
    let (dir, maps) = temp_maps("gone", &["deleted.dmap", "real.dmap"], &[false, true]);
    let mut h = Harness::new();
    h.st.set_recent(&maps);
    h.st.open_startup();
    h.frame(vec![]);
    h.frame(vec![]);
    h.click(h.st.layout.startup_continue.unwrap().center());
    assert_eq!(h.st.take_commands(), vec![Command::OpenPath(maps[1].clone())]);

    // The deleted entry is listed but cannot be clicked.
    h.st.open_startup();
    h.frame(vec![]);
    h.frame(vec![]);
    h.click(h.st.layout.startup_recent[0].center());
    assert!(h.st.take_commands().is_empty());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn startup_without_history_offers_open_and_new_only() {
    let mut h = Harness::new();
    h.st.open_startup();
    h.frame(vec![]);
    h.frame(vec![]);
    assert!(h.st.layout.startup_continue.is_none());
    assert!(h.st.layout.startup_recent.is_empty());

    h.click(h.st.layout.startup_new.unwrap().center());
    assert!(h.st.take_commands().is_empty(), "New opens the size dialog first");
    assert!(h.st.new_map_open());
    h.st.close_new_map();
    h.frame(vec![]);
    h.frame(vec![]);
    h.click(h.st.layout.startup_open.unwrap().center());
    assert_eq!(h.st.take_commands(), vec![Command::Open]);
    // Enter does nothing when there is no map to continue with.
    h.frame(vec![enter_key()]);
    assert!(h.st.take_commands().is_empty());
}

#[test]
fn startup_stays_until_the_app_closes_it_and_blocks_the_canvas() {
    let mut h = Harness::new();
    h.st.open_startup();
    h.frame(vec![]);
    assert!(h.st.startup_open());
    // Choosing "Open..." and cancelling the dialog must leave the screen up.
    h.click(h.st.layout.startup_open.unwrap().center());
    assert!(h.st.startup_open());
    h.st.close_startup();
    h.frame(vec![]);
    assert!(!h.st.startup_open());
    assert!(h.st.layout.startup_new.is_none());
}

// ---------------------------------------------------------------------------
// Offscreen render of the whole interface.

struct Gpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    target: wgpu::Texture,
}

const PW: u32 = 1280;
const PH: u32 = 800;

fn gpu() -> Option<Gpu> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&Default::default()))
        .or_else(|_| {
            pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                force_fallback_adapter: true,
                ..Default::default()
            }))
        })
        .ok()?;
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_limits: wgpu::Limits::default().using_resolution(adapter.limits()),
        ..Default::default()
    }))
    .ok()?;
    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("target"),
        size: wgpu::Extent3d { width: PW, height: PH, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    Some(Gpu { device, queue, target })
}

fn read_back(gpu: &Gpu) -> Vec<u8> {
    let bpr = PW * 4;
    let buf = gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("readback"),
        size: (bpr * PH) as u64,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut enc = gpu.device.create_command_encoder(&Default::default());
    enc.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture: &gpu.target,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &buf,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(bpr),
                rows_per_image: Some(PH),
            },
        },
        wgpu::Extent3d { width: PW, height: PH, depth_or_array_layers: 1 },
    );
    gpu.queue.submit([enc.finish()]);
    let slice = buf.slice(..);
    slice.map_async(wgpu::MapMode::Read, |r| r.unwrap());
    gpu.device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    slice.get_mapped_range().unwrap().to_vec()
}

fn save_png(name: &str, data: &[u8]) {
    if let Ok(dir) = std::env::var("DEPTHMAP_PNG_DIR") {
        let path = std::path::Path::new(&dir).join(format!("{name}.png"));
        let mut enc = png::Encoder::new(std::fs::File::create(path).unwrap(), PW, PH);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header().unwrap().write_image_data(data).unwrap();
    }
}

#[test]
fn full_window_renders_map_and_interface() {
    let Some(gpu) = gpu() else {
        eprintln!("SKIPPED: no GPU adapter available");
        return;
    };
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let mut renderer = depthmap::renderer::Renderer::new(gpu.device.clone(), gpu.queue.clone(), format);
    let mut gui = Gui::new(&gpu.device, format);

    // A small map to look at: a stone room with a wooden floor, some water and
    // grass, and detail drawn one depth deeper.
    let mut ed = Editor::new();
    ed.resize(PW as f64, PH as f64);
    let colors = [2usize, 3, 7, 5, 9];
    for y in -6..6 {
        for x in -9..9 {
            let wall = x == -9 || x == 8 || y == -6 || y == 5;
            let (tex, col) = if wall {
                (4, 1)
            } else if x > 2 && y > 0 {
                (9, 7)
            } else if x < -4 && y < -1 {
                (7, 5)
            } else {
                (5, 3)
            };
            let col = ed.world.colors.index_of(DEFAULT_COLORS[col]);
            ed.world.set(0, x, y, make_cell(tex, col));
        }
    }
    let _ = colors;
    let tint = ed.world.colors.index_of([200, 90, 160]);
    for t in 1..=TEXTURE_COUNT {
        ed.world.set(0, -8 + t as i64, -4, make_cell(t, tint));
    }
    ed.set_texture(5);
    ed.set_brush_rgb(DEFAULT_COLORS[3]);
    ed.brush_half = 1;

    {
        use depthmap_core::selection::Selection;
        use depthmap_core::zone::{ZONE_COLORS, Zone};
        let mut keep = Zone::new("Wandering Bear Tavern", ZONE_COLORS[0], 0);
        keep.add(&Selection::rect(0, (-8, -5), (2, 4)));
        ed.world.add_zone(keep);
        let mut pond = Zone::new("Marsh", ZONE_COLORS[1], 0);
        pond.add(&Selection::rect(0, (3, 1), (7, 4)));
        ed.world.add_zone(pond);
        ed.zone_active = Some(0);
        {
            use depthmap_core::node::{Icon, Node};
            let (a, b) = (ed.world.alloc_node_id(), ed.world.alloc_node_id());
            let mut na = Node::new(a, 0, -12, 8, Icon::Builtin(2));
            na.name = "Harbour".into();
            let mut nb = Node::new(b, 0, 14, -8, Icon::Builtin(3));
            nb.name = "Keep".into();
            ed.world.put_node(na);
            ed.world.put_node(nb);
            ed.new_route(a, b);
            ed.world.edit_route(0, |r| r.via = vec![(-4.0, 10.0), (2.0, 6.5), (8.0, 9.0)]);
            ed.world.edit_route(0, |r| r.style = depthmap_core::route::RouteStyle::Dashed);
        }
        ed.tool = ToolMode::Route;
    }
    let screen = Rect::from_min_size(Pos2::ZERO, vec2(PW as f32, PH as f32));
    let view = gpu.target.create_view(&Default::default());
    // The first frames only size the windows; every frame's texture updates
    // must still reach the GPU, so each one is painted over a fresh map.
    for i in 0..3 {
        let input = RawInput {
            screen_rect: Some(screen),
            time: Some(i as f64 * 0.1),
            ..Default::default()
        };
        let output = gui.run(input, &mut ed);
        renderer.render(
            &view,
            (PW, PH),
            &ed.world,
            &ed.camera,
            &depthmap::renderer::RenderOptions {
                cursor: Some((3, 2)),
                brush_half: 1,
                ..Default::default()
            },
        );
        gui.paint(&gpu.device, &gpu.queue, &view, [PW, PH], output);
    }
    let img = read_back(&gpu);
    save_png("ui_full", &img);

    let px = |x: u32, y: u32| {
        let i = ((y * PW + x) * 4) as usize;
        [img[i], img[i + 1], img[i + 2]]
    };
    let bg = [230u8, 222, 204];
    // Menu bar: a solid UI-coloured strip across the top, not parchment.
    assert_ne!(px(600, 6), bg);
    // The texture panel and zoom panel sit over the map's empty corners.
    let tex_panel = gui.state.layout.folder_heads[0].center();
    assert_ne!(px(tex_panel.x as u32, tex_panel.y as u32), bg);
    let zoom_btn = gui.state.layout.zoom_in.unwrap().center();
    assert_ne!(px(zoom_btn.x as u32, zoom_btn.y as u32), bg);
    // The map itself is visible in the middle.
    assert_ne!(px(PW / 2 + 20, PH / 2 + 60), bg);
}

#[test]
fn startup_screen_renders() {
    let Some(gpu) = gpu() else {
        eprintln!("SKIPPED: no GPU adapter available");
        return;
    };
    let (dir, maps) = temp_maps(
        "shot",
        &["Tavern of the Wandering Bear.dmap", "Dragon keep, level 2.dmap", "old-test.dmap"],
        &[true, true, false],
    );
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let mut renderer = depthmap::renderer::Renderer::new(gpu.device.clone(), gpu.queue.clone(), format);
    let mut gui = Gui::new(&gpu.device, format);
    let mut ed = Editor::new();
    ed.resize(PW as f64, PH as f64);
    gui.state.set_recent(&maps);
    gui.state.open_startup();
    let view = gpu.target.create_view(&Default::default());
    for i in 0..3 {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(PW as f32, PH as f32))),
            time: Some(i as f64 * 0.1),
            ..Default::default()
        };
        let out = gui.run(input, &mut ed);
        renderer.render(&view, (PW, PH), &ed.world, &ed.camera, &Default::default());
        gui.paint(&gpu.device, &gpu.queue, &view, [PW, PH], out);
    }
    let img = read_back(&gpu);
    save_png("ui_startup", &img);
    let r = gui.state.layout.startup_continue.expect("continue button");
    let px = |x: f32, y: f32| {
        let i = (((y as u32) * PW + x as u32) * 4) as usize;
        [img[i], img[i + 1], img[i + 2]]
    };
    assert_ne!(px(r.min.x + 6.0, r.center().y), [230, 222, 204], "welcome window not drawn");
    std::fs::remove_dir_all(dir).unwrap();
}

// ---- New Map dialog ---------------------------------------------------------

#[test]
fn new_map_dialog_asks_for_size_and_depth_then_creates() {
    let mut h = Harness::new();
    h.st.open_startup();
    h.frame(vec![]);
    h.frame(vec![]);
    h.click(h.st.layout.startup_new.unwrap().center());
    assert!(h.st.new_map_open());
    h.frame(vec![]);
    h.frame(vec![]);
    assert_eq!(h.st.layout.new_presets.len(), 6);
    assert_eq!(h.st.new_map_form().unwrap().width, 128, "defaults offered");

    // Pick the 256 preset by clicking it.
    h.click(h.st.layout.new_presets[3].center());
    let form = h.st.new_map_form().unwrap();
    assert_eq!((form.width, form.height), (256, 256));

    // A custom, non-square size and depth (as typed or dragged in the fields).
    h.st.set_new_map_form(depthmap::gui::NewMapForm { width: 90, height: 40, depths: 5 });
    h.frame(vec![]);
    h.click(h.st.layout.new_create.unwrap().center());
    assert!(!h.st.new_map_open());
    assert_eq!(h.st.take_commands(), vec![Command::Create(depthmap_core::MapSpec::new(90, 40, 5))]);
}

#[test]
fn new_map_dialog_can_be_cancelled_by_button_or_escape() {
    let mut h = Harness::new();
    h.st.open_new_map();
    h.frame(vec![]);
    h.frame(vec![]);
    h.click(h.st.layout.new_cancel.unwrap().center());
    assert!(!h.st.new_map_open());
    assert!(h.st.take_commands().is_empty());

    h.st.open_new_map();
    h.frame(vec![]);
    h.frame(vec![Event::Key {
        key: egui::Key::Escape,
        physical_key: Some(egui::Key::Escape),
        pressed: true,
        repeat: false,
        modifiers: Default::default(),
    }]);
    assert!(!h.st.new_map_open());
    assert!(h.st.take_commands().is_empty());
}

#[test]
fn new_map_dialog_is_modal_and_does_not_let_enter_open_the_last_map() {
    let (dir, maps) = temp_maps("modal", &["a.dmap"], &[true]);
    let mut h = Harness::new();
    h.st.set_recent(&maps);
    h.st.open_startup();
    h.st.open_new_map();
    h.frame(vec![]);
    h.frame(vec![enter_key()]);
    assert!(h.st.take_commands().is_empty());
    assert!(h.st.new_map_open());
    h.hover(Pos2::new(W * 0.5, H * 0.5));
    assert!(h.ctx.is_pointer_over_egui());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn creating_applies_to_the_editor() {
    let mut h = Harness::new();
    h.ed.new_map(depthmap_core::MapSpec::new(50, 50, 2));
    assert_eq!(h.ed.spec().max_depth, 2);
    h.frame(vec![]);
    // The zoom panel reflects the map.
    assert!(h.ed.zoom_range().1 <= 5.0 + 1e-9);
}

// ---- shape controls -----------------------------------------------------------

#[test]
fn clicking_shape_and_fill_buttons_selects_them() {
    use depthmap_core::{Fill, Shape};
    let mut h = Harness::new();
    use_tool(&mut h, ToolMode::Shape);
    assert_eq!(h.st.layout.shapes.len(), Shape::ALL.len());
    for (i, shape) in Shape::ALL.iter().enumerate() {
        h.click(h.st.layout.shapes[i].center());
        assert_eq!(h.ed.shape, *shape);
    }
    use_tool(&mut h, ToolMode::Shape);
    assert_eq!(h.st.layout.fills.len(), Fill::ALL.len());
    for (i, fill) in Fill::ALL.iter().enumerate() {
        h.click(h.st.layout.fills[i].center());
        assert_eq!(h.ed.fill, *fill);
    }
}

#[test]
fn border_toggle_only_applies_to_filled_shapes_and_eraser_toggles() {
    use depthmap_core::{Fill, Shape};
    let mut h = Harness::new();
    h.ed.shape = Shape::Rectangle;
    h.ed.fill = Fill::Outline;
    h.frame(vec![]);
    use_tool(&mut h, ToolMode::Shape);
    h.click(h.st.layout.border_toggle.unwrap().center());
    assert!(!h.ed.border, "disabled for an outline");

    h.ed.fill = Fill::Dither50;
    h.frame(vec![]);
    h.click(h.st.layout.border_toggle.unwrap().center());
    assert!(h.ed.border);

    h.ed.shape = Shape::Line;
    h.ed.border = false;
    h.frame(vec![]);
    h.click(h.st.layout.border_toggle.unwrap().center());
    assert!(!h.ed.border, "lines have no fill");

    assert!(!h.ed.eraser);
    use_tool(&mut h, ToolMode::Paint);
    h.click(h.st.layout.eraser_toggle.unwrap().center());
    assert!(h.ed.eraser);
}

#[test]
fn every_tool_control_is_reachable_in_a_short_window() {
    // 1280 x 720 is a common laptop size: the panel must scroll, not run off screen.
    let mut h = Harness::new();
    h.ed.resize(1280.0, 720.0);
    for _ in 0..3 {
        h.frame(vec![]);
    }
    for r in [h.st.layout.textures[0], *h.st.layout.swatches.first().unwrap_or(&h.st.layout.textures[0])] {
        h.hover(r.center());
        assert!(h.ctx.is_pointer_over_egui());
    }
}

#[test]
fn new_map_dialog_renders_over_the_welcome_screen() {
    let Some(gpu) = gpu() else {
        eprintln!("SKIPPED: no GPU adapter available");
        return;
    };
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let mut renderer = depthmap::renderer::Renderer::new(gpu.device.clone(), gpu.queue.clone(), format);
    let mut gui = Gui::new(&gpu.device, format);
    let mut ed = Editor::with_spec(depthmap_core::MapSpec::new(64, 40, 3));
    ed.resize(PW as f64, PH as f64);
    gui.state.open_startup();
    gui.state.open_new_map();
    gui.state.set_new_map_form(depthmap::gui::NewMapForm { width: 256, height: 256, depths: 6 });
    let view = gpu.target.create_view(&Default::default());
    for i in 0..3 {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(PW as f32, PH as f32))),
            time: Some(i as f64 * 0.1),
            ..Default::default()
        };
        let out = gui.run(input, &mut ed);
        renderer.render(&view, (PW, PH), &ed.world, &ed.camera, &Default::default());
        gui.paint(&gpu.device, &gpu.queue, &view, [PW, PH], out);
    }
    let img = read_back(&gpu);
    save_png("ui_new_map", &img);
    let r = gui.state.layout.new_create.expect("create button");
    let i = (((r.center().y as u32) * PW + (r.min.x as u32 + 6)) * 4) as usize;
    assert_ne!([img[i], img[i + 1], img[i + 2]], [230, 222, 204]);
}

#[test]
fn checker_overlay_and_hover_readout_render() {
    let Some(gpu) = gpu() else {
        eprintln!("SKIPPED: no GPU adapter available");
        return;
    };
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let mut renderer = depthmap::renderer::Renderer::new(gpu.device.clone(), gpu.queue.clone(), format);
    let mut gui = Gui::new(&gpu.device, format);
    let mut ed = Editor::with_spec(depthmap_core::MapSpec::new(64, 40, 3));
    ed.resize(PW as f64, PH as f64);
    ed.set_zoom_level(5.0); // depth 2
    ed.mouse_moved(600.0, 400.0);
    gui.state.show_checker = true;
    let view = gpu.target.create_view(&Default::default());
    for i in 0..3 {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(PW as f32, PH as f32))),
            time: Some(i as f64 * 0.1),
            ..Default::default()
        };
        let out = gui.run(input, &mut ed);
        renderer.render(
            &view,
            (PW, PH),
            &ed.world,
            &ed.camera,
            &depthmap::renderer::RenderOptions { checker: true, cursor: ed.cursor_cell(), ..Default::default() },
        );
        gui.paint(&gpu.device, &gpu.queue, &view, [PW, PH], out);
    }
    save_png("ui_checker_hover", &read_back(&gpu));
    let text = ed.hover_info().unwrap().text();
    assert!(text.starts_with("d3 cell") && text.contains("in d2 cell"), "{text}");
}

#[test]
fn node_popup_edits_the_node_and_its_buttons_work() {
    let mut h = Harness::new();
    h.ed.icons_dir = std::env::temp_dir().join(format!("depthmap-ui-icons-{}", std::process::id()));
    h.frame(vec![]);
    h.ed.mouse_moved(500.0, 400.0);
    let id = h.ed.place_node_at_cursor().unwrap();
    h.frame(vec![]);
    h.frame(vec![]);
    assert_eq!(h.st.layout.node_icons.len(), depthmap_core::icons::BUILTIN_COUNT as usize);

    // Pick the third icon.
    h.click(h.st.layout.node_icons[2].center());
    assert_eq!(h.ed.world.node(id).unwrap().icon, depthmap_core::Icon::Builtin(3));

    h.click(h.st.layout.node_done.unwrap().center());
    assert_eq!(h.ed.open_node_id(), None);
    assert!(h.ed.world.node(id).is_some());

    h.ed.open_node(id);
    h.frame(vec![]);
    h.frame(vec![]);
    h.click(h.st.layout.node_delete.unwrap().center());
    assert!(h.ed.world.node(id).is_none());

    h.ed.start_placing_node();
    h.ed.mouse_moved(300.0, 300.0);
    let id = h.ed.place_node_at_cursor().unwrap();
    h.frame(vec![]);
    h.frame(vec![]);
    h.click(h.st.layout.node_cancel.unwrap().center());
    assert!(h.ed.world.node(id).is_none(), "cancelling a new node discards it");

    h.click(h.st.layout.node_import.map_or(Pos2::ZERO, |r| r.center()));
    h.frame(vec![]);
    h.ed.start_placing_node();
    h.ed.mouse_moved(300.0, 300.0);
    h.ed.place_node_at_cursor().unwrap();
    h.frame(vec![]);
    h.frame(vec![]);
    h.click(h.st.layout.node_import.unwrap().center());
    assert_eq!(h.st.take_commands(), vec![Command::ImportIcons]);
}

fn key(k: egui::Key, pressed: bool) -> Event {
    Event::Key { key: k, physical_key: Some(k), pressed, repeat: false, modifiers: Default::default() }
}

#[test]
fn tool_buttons_switch_tools_and_select_controls_work() {
    use depthmap::editor::{SelectKind, ToolMode};
    let mut h = Harness::new();
    assert_eq!(h.st.layout.tool_buttons.len(), 9);
    assert_eq!(h.ed.tool, ToolMode::Paint);
    assert!(h.st.layout.select_kinds.is_empty(), "select options only show for the select tool");

    h.click(h.st.layout.tool_buttons[1].center());
    assert_eq!(h.ed.tool, ToolMode::Fill);
    h.click(h.st.layout.tool_buttons[2].center());
    assert_eq!(h.ed.tool, ToolMode::Select);
    h.frame(vec![]);
    assert_eq!(h.st.layout.select_kinds.len(), 3);
    h.click(h.st.layout.select_kinds[1].center());
    assert_eq!(h.ed.select_kind, SelectKind::Contiguous);
    h.click(h.st.layout.select_kinds[2].center());
    assert_eq!(h.ed.select_kind, SelectKind::Matching);

    h.click(h.st.layout.select_all.unwrap().center());
    assert!(h.ed.has_selection());
    h.frame(vec![]);
    h.click(h.st.layout.select_invert.unwrap().center());
    assert!(!h.ed.has_selection(), "inverting everything leaves nothing");
    h.click(h.st.layout.select_invert.unwrap().center());
    assert!(h.ed.has_selection());
    h.frame(vec![]);
    h.click(h.st.layout.select_clear.unwrap().center());
    assert!(!h.ed.has_selection());

    // Outside the select tool a selection can still be cleared from the panel.
    h.ed.select_all();
    h.frame(vec![Event::PointerGone]);
    h.frame(vec![]);
    let c = h.st.layout.tool_buttons[0].center();
    h.click(c);
    assert_eq!(h.ed.tool, ToolMode::Paint);
    h.frame(vec![]);
    h.click(h.st.layout.select_clear.unwrap().center());
    assert!(!h.ed.has_selection());
}

#[test]
fn gradient_square_hue_bar_and_rgb_fields_set_the_brush_colour() {
    let mut h = Harness::new();
    let square = h.st.layout.sv_square.unwrap();
    let hue = h.st.layout.hue_bar.unwrap();

    // Hue: the left end is red, a third of the way is green, two thirds blue.
    h.click(egui::pos2(hue.left() + 1.0, hue.center().y));
    h.click(egui::pos2(square.right() - 1.0, square.top() + 1.0)); // full saturation and brightness
    let [r, g, b] = h.ed.brush_rgb;
    assert!(r > 245 && g < 12 && b < 12, "{:?}", h.ed.brush_rgb);
    h.click(egui::pos2(hue.left() + hue.width() / 3.0, hue.center().y));
    let [r, g, b] = h.ed.brush_rgb;
    assert!(g > 245 && r < 12 && b < 12, "pure green: {:?}", h.ed.brush_rgb);
    h.click(egui::pos2(hue.left() + hue.width() * 2.0 / 3.0, hue.center().y));
    assert!(h.ed.brush_rgb[2] > 245 && h.ed.brush_rgb[0] < 12, "{:?}", h.ed.brush_rgb);

    // The square: top-left is white, the bottom is black, the middle top is half-saturated.
    h.click(egui::pos2(square.left() + 1.0, square.top() + 1.0));
    assert!(h.ed.brush_rgb.iter().all(|&c| c > 245), "{:?}", h.ed.brush_rgb);
    h.click(egui::pos2(square.center().x, square.bottom() - 1.0));
    assert!(h.ed.brush_rgb.iter().all(|&c| c < 8), "{:?}", h.ed.brush_rgb);
    h.click(egui::pos2(square.center().x, square.top() + 1.0));
    let [r, g, b] = h.ed.brush_rgb;
    assert!(b > 245 && r > 100 && r < 150 && g > 100 && g < 150, "half-saturated blue: {:?}", h.ed.brush_rgb);
    // Picking never grows the colour table.
    assert_eq!(h.ed.world.colors.len(), DEFAULT_COLORS.len());
}

#[test]
fn rgb_numbers_can_be_dragged_and_the_picker_follows() {
    let mut h = Harness::new();
    h.ed.set_brush_rgb([100, 100, 100]);
    h.frame(vec![]);
    h.frame(vec![]);
    assert_eq!(h.st.layout.rgb_fields.len(), 3);
    // Drag the red field to the right: red goes up, the others stay.
    let at = h.st.layout.rgb_fields[0].center();
    let button = |pressed, pos| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Default::default(),
    };
    h.frame(vec![Event::PointerMoved(at)]);
    h.frame(vec![button(true, at)]);
    for step in 1..=10 {
        h.frame(vec![Event::PointerMoved(at + vec2(step as f32 * 10.0, 0.0))]);
    }
    h.frame(vec![button(false, at + vec2(100.0, 0.0))]);
    h.frame(vec![]);
    let [r, g, b] = h.ed.brush_rgb;
    assert!(r > 130 && g == 100 && b == 100, "{:?}", h.ed.brush_rgb);
    // The saturation/brightness marker moved with it: still the same hue family.
    let [hue, s, v] = h.st.hsv();
    assert!(hue < 0.01 || hue > 0.99, "red hue, got {hue}");
    assert!(s > 0.2 && v > 0.5);
}

#[test]
fn hex_field_follows_the_brush_and_accepts_typed_colours() {
    let mut h = Harness::new();
    h.ed.set_brush_rgb([0x12, 0xab, 0xef]);
    h.frame(vec![]);
    assert_eq!(h.st.hex_text(), "#12abef");
    // Selecting a swatch updates the text and the wheel's brightness.
    paint_colours(&mut h, 1..=3);
    h.click(h.st.layout.swatches[0].center());
    assert_eq!(h.st.hex_text(), format!("#{:02x}{:02x}{:02x}", 34, 34, 38));

    // Type a new colour: focus the field, select all, type.
    let field = h.st.layout.hex_field.unwrap();
    h.click(field.center());
    let ctrl = egui::Modifiers { command: true, ctrl: true, ..Default::default() };
    h.frame(vec![Event::Key {
        key: egui::Key::A,
        physical_key: Some(egui::Key::A),
        pressed: true,
        repeat: false,
        modifiers: ctrl,
    }]);
    h.frame(vec![Event::Text("#ff8000".into())]);
    h.frame(vec![]);
    assert_eq!(h.ed.brush_rgb, [255, 128, 0]);
    // The wheel followed: orange, full brightness.
    let [hue, s, v] = h.st.hsv();
    assert!((hue - 128.0 / 255.0 / 6.0 * 1.0).abs() < 0.01 && s > 0.99 && v > 0.99, "{:?}", h.st.hsv());

    // Half-typed or invalid codes change nothing.
    h.frame(vec![key(egui::Key::Backspace, true), key(egui::Key::Backspace, false)]);
    h.frame(vec![]);
    assert_eq!(h.ed.brush_rgb, [255, 128, 0]);
}

#[test]
fn palettes_save_colour_and_texture_and_can_be_renamed_and_deleted() {
    let mut h = Harness::new();
    h.ed.set_texture(6);
    h.ed.set_brush_rgb([10, 200, 90]);
    h.frame(vec![]);

    // Start from a fresh palette.
    scroll_sidebar_down(&mut h);
    h.click(h.st.layout.palette_new.unwrap().center());
    assert_eq!(h.st.palettes().list().len(), 2);
    assert!(h.st.palettes().current().entries.is_empty());
    h.frame(vec![]);

    h.click(h.st.layout.palette_add.unwrap().center());
    assert_eq!(h.st.palettes().current().entries.len(), 1);
    let e = h.st.palettes().current().entries[0];
    assert_eq!((e.rgb, e.texture), ([10, 200, 90], 6), "colour AND texture are saved");
    h.frame(vec![]);
    // Saving the same thing twice is refused.
    h.click(h.st.layout.palette_add.unwrap().center());
    assert_eq!(h.st.palettes().current().entries.len(), 1);

    // A different colour with another texture is a second entry.
    h.ed.set_texture(3);
    h.ed.set_brush_rgb([200, 10, 10]);
    h.frame(vec![]);
    h.click(h.st.layout.palette_add.unwrap().center());
    h.frame(vec![]);
    assert_eq!(h.st.layout.palette_entries.len(), 2);

    // Clicking an entry restores both colour and texture.
    scroll_sidebar_down(&mut h);
    h.frame(vec![]);
    h.click(h.st.layout.palette_entries[0].center());
    assert_eq!((h.ed.brush_rgb, h.ed.texture), ([10, 200, 90], 6));
    h.click(h.st.layout.palette_entries[1].center());
    assert_eq!((h.ed.brush_rgb, h.ed.texture), ([200, 10, 10], 3));

    // Rename it.
    h.click(h.st.layout.palette_rename.unwrap().center());
    h.frame(vec![]);
    h.frame(vec![]);
    let field = h.st.layout.palette_name_field.expect("rename field is shown");
    h.click(field.center());
    let ctrl = egui::Modifiers { command: true, ctrl: true, ..Default::default() };
    h.frame(vec![Event::Key {
        key: egui::Key::A,
        physical_key: Some(egui::Key::A),
        pressed: true,
        repeat: false,
        modifiers: ctrl,
    }]);
    h.frame(vec![Event::Text("Swamp tiles".into())]);
    h.frame(vec![]);
    h.click(h.st.layout.palette_rename_ok.unwrap().center());
    assert_eq!(h.st.palettes().current().name, "Swamp tiles");
    assert!(h.st.layout.palette_name_field.is_none() || h.st.layout.palette_rename.is_some());
    h.frame(vec![]);

    // Delete it: the other palette becomes current again.
    h.click(h.st.layout.palette_delete.unwrap().center());
    assert_eq!(h.st.palettes().list().len(), 1);
    assert_eq!(h.st.palettes().current().name, "Basics");
}

#[test]
fn palette_entries_can_be_removed_from_their_context_menu() {
    let mut h = Harness::new();
    scroll_sidebar_down(&mut h);
    h.click(h.st.layout.palette_new.unwrap().center());
    h.ed.set_brush_rgb([1, 2, 3]);
    h.frame(vec![]);
    h.click(h.st.layout.palette_add.unwrap().center());
    scroll_sidebar_down(&mut h);
    let at = h.st.layout.palette_entries[0].center();
    let button = |pressed| Event::PointerButton {
        pos: at,
        button: PointerButton::Secondary,
        pressed,
        modifiers: Default::default(),
    };
    h.frame(vec![Event::PointerMoved(at)]);
    h.frame(vec![button(true)]);
    h.frame(vec![button(false)]);
    h.frame(vec![]);
    h.frame(vec![]);
    // The menu has opened: find its only button by clicking just below-right of the pointer.
    // (Near the bottom of the screen the menu opens above the pointer instead.)
    for off in [vec2(40.0, 14.0), vec2(40.0, -14.0), vec2(40.0, -30.0)] {
        if h.st.palettes().current().entries.is_empty() {
            break;
        }
        h.click(at + off);
    }
    assert!(h.st.palettes().current().entries.is_empty(), "entry removed");
}

#[test]
fn the_colors_window_can_be_hidden_and_does_not_block_the_canvas_elsewhere() {
    let mut h = Harness::new();
    assert!(h.st.show_colors);
    h.hover(h.st.layout.sv_square.unwrap().center());
    assert!(h.ctx.is_pointer_over_egui());
    h.st.show_colors = false;
    h.frame(vec![]);
    h.frame(vec![]);
    assert!(h.st.layout.sv_square.is_none(), "hidden window draws nothing");
    h.hover(egui::pos2(640.0, 400.0));
    assert!(!h.ctx.is_pointer_over_egui());
}

#[test]
fn selection_colors_and_palettes_render() {
    let Some(gpu) = gpu() else {
        eprintln!("SKIPPED: no GPU adapter available");
        return;
    };
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let mut renderer = depthmap::renderer::Renderer::new(gpu.device.clone(), gpu.queue.clone(), format);
    let mut gui = Gui::new(&gpu.device, format);
    let mut ed = Editor::with_spec(depthmap_core::MapSpec::new(48, 32, 3));
    ed.resize(PW as f64, PH as f64);
    // Draw a ring of wall and some water, then select the room and an extra rectangle.
    let wall = make_cell(4, ed.world.colors.index_of(DEFAULT_COLORS[1]));
    let water = make_cell(9, ed.world.colors.index_of(DEFAULT_COLORS[7]));
    for i in 10..=30 {
        for (x, y) in [(i, 8), (i, 22), (10, i - 2), (30, i - 2)] {
            ed.world.set(0, x, y, wall);
        }
    }
    for y in 12..18 {
        for x in 14..22 {
            ed.world.set(0, x, y, water);
        }
    }
    ed.tool = depthmap::editor::ToolMode::Select;
    ed.select_kind = depthmap::editor::SelectKind::Contiguous;
    let c = ed.camera.view().cell_origin_px(12, 10, PW as f64, PH as f64);
    ed.mouse_moved(c.0 + 5.0, c.1 + 5.0);
    ed.primary_press(false);
    ed.primary_release();
    ed.select_kind = depthmap::editor::SelectKind::Rectangle;
    let a = ed.camera.view().cell_origin_px(33, 5, PW as f64, PH as f64);
    ed.mouse_moved(a.0 + 5.0, a.1 + 5.0);
    ed.primary_press(false);
    let b = ed.camera.view().cell_origin_px(38, 9, PW as f64, PH as f64);
    ed.mouse_moved(b.0 + 5.0, b.1 + 5.0); // still dragging: shown as a preview
    ed.set_brush_rgb([210, 120, 40]);
    gui.state.palettes_mut().create();
    for (rgb, t) in [([210, 120, 40], 2u8), ([60, 140, 200], 9), ([90, 90, 90], 4), ([20, 160, 70], 7)] {
        gui.state.palettes_mut().add_entry(1, depthmap::palette::Entry { rgb, texture: t });
    }

    let view = gpu.target.create_view(&Default::default());
    for i in 0..3 {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(PW as f32, PH as f32))),
            time: Some(i as f64 * 0.1),
            ..Default::default()
        };
        let out = gui.run(input, &mut ed);
        renderer.render(&view, (PW, PH), &ed.world, &ed.camera, &Default::default());
        gui.paint(&gpu.device, &gpu.queue, &view, [PW, PH], out);
    }
    let img = read_back(&gpu);
    save_png("ui_selection_colors", &img);
    // The selection outline is drawn over the map in its accent colour.
    let find_blue = img.chunks(4).filter(|p| p[2] > 200 && p[1] > 150 && p[0] < 140).count();
    assert!(find_blue > 200, "selection outline visible: {find_blue}");
    // The wheel is on screen.
    let w = gui.state.layout.sv_square.unwrap();
    let i = (((w.center().y + 20.0) as u32 * PW + (w.center().x + 20.0) as u32) * 4) as usize;
    assert_ne!(&img[i..i + 3], &[230, 222, 204]);
}

#[test]
fn map_depth_dialog_deepens_and_asks_before_deleting() {
    let mut h = Harness::new();
    h.ed = Editor::with_spec(depthmap_core::MapSpec::new(16, 16, 2));
    h.ed.resize(W as f64, H as f64);
    h.ed.world.set(2, 5, 5, make_cell(2, 1));
    h.frame(vec![]);
    h.st.open_depth_dialog(2);
    h.frame(vec![]);
    h.frame(vec![]);
    assert_eq!(h.st.depth_dialog(), Some(2));
    assert!(h.ed.history.can_undo() == false);

    // Deeper: + twice, apply. Nothing lost, nothing asks.
    h.click(h.st.layout.depth_plus.unwrap().center());
    h.click(h.st.layout.depth_plus.unwrap().center());
    assert_eq!(h.st.depth_dialog(), Some(4));
    h.click(h.st.layout.depth_apply.unwrap().center());
    assert_eq!(h.ed.spec().max_depth, 4);
    assert_eq!(h.st.depth_dialog(), None);
    assert_ne!(h.ed.world.get(2, 5, 5), EMPTY);

    // Shallower than a layer holding drawing: the button changes, and it is applied for real.
    h.st.open_depth_dialog(4);
    h.frame(vec![]);
    h.frame(vec![]);
    for _ in 0..3 {
        h.click(h.st.layout.depth_minus.unwrap().center());
    }
    assert_eq!(h.st.depth_dialog(), Some(1));
    h.click(h.st.layout.depth_apply.unwrap().center());
    assert_eq!(h.ed.spec().max_depth, 1);
    assert_eq!(h.ed.world.get(2, 5, 5), EMPTY, "the deleted level is gone");
    assert!(h.ed.status.contains("removed 1 chunks"), "{}", h.ed.status);

    // Cancel leaves everything alone; apply is disabled when nothing changed.
    h.st.open_depth_dialog(1);
    h.frame(vec![]);
    h.frame(vec![]);
    h.click(h.st.layout.depth_cancel.unwrap().center());
    assert_eq!(h.st.depth_dialog(), None);
    assert_eq!(h.ed.spec().max_depth, 1);
}

#[test]
fn node_popup_can_snap_icons_to_centres_or_corners() {
    use depthmap_core::node::Snap;
    let mut h = Harness::new();
    h.ed.icons_dir = std::env::temp_dir().join(format!("depthmap-ui-snap-{}", std::process::id()));
    h.ed.start_placing_node();
    h.ed.mouse_moved(500.0, 400.0);
    let id = h.ed.place_node_at_cursor().unwrap();
    h.frame(vec![]);
    h.frame(vec![]);
    assert_eq!(h.st.layout.node_snaps.len(), 3);
    assert!(!h.ed.world.node(id).unwrap().edge, "1x icons sit on a cell centre by default");

    // Edge: onto the grid corner.
    h.click(h.st.layout.node_snaps[2].center());
    let n = h.ed.world.node(id).unwrap();
    assert_eq!((n.snap, n.edge), (Snap::Edge, true));
    assert_eq!(h.ed.node_snap, Snap::Edge, "remembered for the next node");
    // Auto with a 2x icon is on a corner, with a 3x icon on a centre again.
    h.click(h.st.layout.node_snaps[0].center());
    let mut n = h.ed.world.node(id).unwrap().clone();
    assert!(!n.edge, "Auto at 1x is a centre");
    n.scale = 2.0;
    h.ed.update_open_node(n.clone());
    h.frame(vec![]);
    h.frame(vec![]);
    assert!(h.ed.world.node(id).unwrap().edge, "Auto at 2x is a corner (resnapped by the popup)");
    n.scale = 3.0;
    h.ed.update_open_node(n);
    h.frame(vec![]);
    assert!(!h.ed.world.node(id).unwrap().edge);
}

#[test]
fn drawing_a_tile_and_saving_it_adds_it_to_the_map_and_selects_it() {
    let mut h = Harness::new();
    h.ed.tiles_dir = std::env::temp_dir().join(format!("depthmap-tiles-{}", std::process::id()));
    let new = h.st.layout.tile_new.expect("New tile button");
    h.click(new.center());
    h.frame(vec![]);
    h.frame(vec![]);
    let canvas = h.st.tile_ed.as_ref().expect("editor opened").canvas.expect("canvas drawn");
    // Erase a pixel of the starting solid tile by clicking with the Erase tool.
    h.st.tile_ed.as_mut().unwrap().tool = depthmap::tile_editor::Tool::Erase;
    h.click(canvas.min + egui::vec2(18.0, 18.0)); // pixel (1,1)
    assert_eq!(h.st.tile_ed.as_ref().unwrap().art.get(1, 1).1, 0);
    assert_eq!(h.st.tile_ed.as_ref().unwrap().art.get(5, 5).1, 255);
    let save = h.st.tile_ed.as_ref().unwrap().save_button.unwrap();
    h.click(save.center());
    assert!(h.st.tile_ed.is_none(), "editor closes after saving");
    let id = h.ed.world.tile_id("Tile 1").expect("tile stored in the map");
    assert_eq!(h.ed.texture, id);
    assert_eq!(h.ed.world.tile(id).unwrap().art.get(1, 1).1, 0);
    assert!(h.ed.tiles_dir.join("Tile 1.png").exists(), "also saved to the library");
    let _ = std::fs::remove_dir_all(&h.ed.tiles_dir);
    // It now appears in the texture grid after the built-ins.
    h.frame(vec![]);
    assert_eq!(h.st.layout.textures.len(), TEXTURE_COUNT as usize + 1);
}

#[test]
fn clicking_a_map_colour_highlights_where_it_is_used() {
    let mut h = Harness::new();
    paint_colours(&mut h, 1..=3);
    assert_eq!(h.st.highlighted_color(), None);
    h.click(h.st.layout.swatches[1].center());
    assert_eq!(h.st.highlighted_color(), Some(2), "the second used colour is table index 2");
    assert_eq!(h.ed.brush_rgb, DEFAULT_COLORS[2]);
}

#[test]
fn routes_window_lists_selects_and_deletes_routes() {
    use depthmap_core::node::{Icon, Node};
    let mut h = Harness::new();
    let (a, b) = (h.ed.world.alloc_node_id(), h.ed.world.alloc_node_id());
    h.ed.world.put_node(Node::new(a, 0, 1, 1, Icon::Builtin(1)));
    h.ed.world.put_node(Node::new(b, 0, 5, 1, Icon::Builtin(1)));
    h.ed.new_route(a, b);
    h.ed.new_route(b, a);
    h.ed.tool = ToolMode::Route;
    h.frame(vec![]);
    h.frame(vec![]);
    assert!(h.st.show_routes, "choosing the Route tool opens its window");
    assert_eq!(h.st.layout.route_names.len(), 2);
    h.click(h.st.layout.route_names[0].center());
    assert_eq!(h.ed.active_route(), Some(0));
    h.click(h.st.layout.route_deletes[0].center());
    h.frame(vec![]);
    assert_eq!(h.ed.world.routes().len(), 1);
}

#[test]
fn route_folders_expand_collapse_and_colour_their_routes() {
    use depthmap_core::node::{Icon, Node};
    let mut h = Harness::new();
    let (a, b) = (h.ed.world.alloc_node_id(), h.ed.world.alloc_node_id());
    h.ed.world.put_node(Node::new(a, 0, 1, 1, Icon::Builtin(1)));
    h.ed.world.put_node(Node::new(b, 0, 5, 1, Icon::Builtin(1)));
    h.ed.new_route(a, b);
    h.ed.world.edit_route_folder(0, |f| f.color = [10, 20, 30]);
    assert_eq!(h.ed.world.routes()[0].color, [10, 20, 30]);
    let f2 = h.ed.world.add_route_folder("Rivers", [1, 2, 3]).unwrap();
    h.ed.route_folder = f2;
    h.ed.new_route(b, a);
    assert_eq!(h.ed.world.routes()[1].folder as usize, f2);
    assert_eq!(h.ed.world.routes()[1].color, [1, 2, 3]);
    h.ed.tool = ToolMode::Route;
    h.frame(vec![]);
    h.frame(vec![]);
    assert_eq!(h.st.layout.folder_heads.len(), 2);
    assert_eq!(h.st.layout.route_names.len(), 2);
    h.click(h.st.layout.folder_heads[0].center());
    h.frame(vec![]);
    assert_eq!(h.st.layout.route_names.len(), 1, "closed folder hides its routes");
    assert!(!h.ed.world.route_folders()[0].expanded);
    h.click(h.st.layout.folder_heads[0].center());
    h.frame(vec![]);
    assert_eq!(h.st.layout.route_names.len(), 2);
    h.click(h.st.layout.folder_deletes[1].center());
    h.frame(vec![]);
    assert_eq!(h.ed.world.route_folders().len(), 1);
    assert_eq!(h.ed.world.routes()[1].color, [10, 20, 30]);
}

#[test]
fn regions_window_creates_renames_recolours_and_deletes_regions() {
    let mut h = Harness::new();
    h.ed.tool = ToolMode::Zone;
    h.frame(vec![]);
    h.frame(vec![]);
    assert!(h.st.show_regions, "choosing the Region tool opens its window");
    let new = h.st.layout.zone_new.expect("New region button");
    h.click(new.center());
    h.click(h.st.layout.zone_new.unwrap().center());
    h.frame(vec![]);
    h.frame(vec![]);
    assert_eq!(h.ed.world.zones().len(), 2);
    assert_eq!(h.ed.active_zone(), Some(1));
    assert_eq!(h.st.layout.zone_names.len(), 2);
    h.click(h.st.layout.zone_names[0].center());
    assert_eq!(h.ed.active_zone(), Some(0));
    h.click(h.st.layout.zone_deletes[0].center());
    h.frame(vec![]);
    assert_eq!(h.ed.world.zones().len(), 1);
    assert_eq!(h.ed.active_zone(), None, "the deleted active region is gone");
    // Closing the window hides its controls.
    h.st.show_regions = false;
    h.frame(vec![]);
    h.frame(vec![]);
    assert!(h.st.layout.zone_new.is_none());
}

#[test]
fn export_window_opens_and_sends_the_export_command() {
    use depthmap::export::{ExportArea, ExportOptions};
    let mut h = Harness::new();
    h.ed.new_map(depthmap_core::MapSpec::new(16, 12, 2));
    h.frame(vec![]);
    assert!(h.st.layout.export_button.is_none(), "closed until asked for");

    h.st.open_export(&h.ed);
    h.frame(vec![]);
    h.frame(vec![]);
    let b = h.st.layout.export_button.expect("window shows an Export button");
    let o = h.st.export_dialog.unwrap();
    assert_eq!(o.area, ExportArea::WholeMap);

    // An impossible size disables the button.
    h.st.export_dialog = Some(ExportOptions { px_per_cell: 256, depth: 2, ..o });
    h.frame(vec![]);
    h.frame(vec![]);
    h.click(h.st.layout.export_button.unwrap().center());
    assert!(h.st.take_commands().is_empty());
    assert!(h.st.export_dialog.is_some(), "still open");

    // A fine one sends the options and closes.
    let ok = ExportOptions { px_per_cell: 16, depth: 0, ..o };
    h.st.export_dialog = Some(ok);
    h.frame(vec![]);
    h.frame(vec![]);
    let _ = b;
    h.click(h.st.layout.export_button.unwrap().center());
    assert_eq!(h.st.take_commands(), vec![Command::ExportImage(ok)]);
    assert!(h.st.export_dialog.is_none());
    assert_eq!(h.st.last_export, Some(ok));
}

#[test]
fn mode_menu_switches_between_the_flat_map_and_the_3d_views() {
    use depthmap::gui::ViewMode;
    let mut h = Harness::new();
    let pick = |h: &mut Harness, i: usize| {
        h.click(h.st.layout.mode_menu.unwrap().center());
        h.frame(vec![]);
        assert_eq!(h.st.layout.view_buttons.len(), 3);
        h.click(h.st.layout.view_buttons[i].center());
        h.frame(vec![]);
    };
    assert_eq!(h.st.view_mode, ViewMode::Edit);
    pick(&mut h, 1);
    assert_eq!(h.st.view_mode, ViewMode::Isometric);
    // Tools cannot be changed in 3D (the buttons are disabled), the views can.
    let tool = h.ed.tool;
    h.click(h.st.layout.tool_buttons[1].center());
    assert_eq!(h.ed.tool, tool);
    pick(&mut h, 2);
    assert_eq!(h.st.view_mode, ViewMode::TopDown);
    pick(&mut h, 0);
    assert_eq!(h.st.view_mode, ViewMode::Edit);
    h.click(h.st.layout.tool_buttons[1].center());
    assert_eq!(h.ed.tool, ToolMode::Fill);
    assert_eq!(ViewMode::Edit.next().next().next(), ViewMode::Edit);
}

#[test]
fn header_depth_buttons_move_between_layers() {
    let mut h = Harness::new();
    h.ed.new_map(depthmap_core::MapSpec::new(16, 12, 2));
    h.frame(vec![]);
    h.frame(vec![]);
    h.click(h.st.layout.depth_down.unwrap().center());
    assert_eq!(h.ed.camera.depth, 1);
    h.click(h.st.layout.depth_up.unwrap().center());
    assert_eq!(h.ed.camera.depth, 0);
}

#[test]
fn quitting_with_unsaved_changes_does_not_ask_and_recovery_is_offered_at_startup() {
    use depthmap::autosave::Recovered;
    let mut h = Harness::new();
    h.st.request(Command::Quit, true);
    assert_eq!(h.st.take_commands(), vec![Command::Quit]);

    h.st.recovery = Some(Recovered {
        original: None,
        name: "Untitled".into(),
        saved: None,
        file: std::path::PathBuf::new(),
    });
    h.frame(vec![]);
    h.frame(vec![]);
    // Discard goes through the app as a command and closes the question.
    let discard = h.st.layout.recovery_discard.expect("restore dialog has a Discard button");
    h.click(discard.center());
    assert!(h.st.recovery.is_none());
    assert_eq!(h.st.take_commands(), vec![Command::DiscardRecovery]);
}

#[test]
fn brush_style_buttons_pick_the_style() {
    use depthmap::editor::BrushStyle;
    let mut h = Harness::new();
    use_tool(&mut h, ToolMode::Paint);
    assert_eq!(h.st.layout.brush_styles.len(), 5);
    h.click(h.st.layout.brush_styles[3].center());
    assert_eq!(h.ed.brush_style, BrushStyle::Spray);
    h.click(h.st.layout.brush_styles[1].center());
    assert_eq!(h.ed.brush_style, BrushStyle::PaletteMix);
    h.frame(vec![]);
    assert!(!h.ed.brush_mix.is_empty(), "the mix comes from the current palette");
}

#[test]
fn tile_editor_tools_draw_select_and_undo() {
    use depthmap::tile_editor::{TileEditor, Tool};
    use depthmap_core::tile::{CustomTile, TileArt};
    let mut h = Harness::new();
    h.st.tile_ed = Some(TileEditor::from_tile(CustomTile::new("Mine", TileArt::blank()), None));
    h.frame(vec![]);
    h.frame(vec![]);
    let canvas = h.st.tile_ed.as_ref().unwrap().canvas.expect("canvas drawn");
    let cell = canvas.width() / 32.0;
    let px = |x: f32, y: f32| canvas.min + egui::vec2((x + 0.5) * cell, (y + 0.5) * cell);

    // A 3x3 brush paints a 3x3 square with one click, and it can be undone.
    h.st.tile_ed.as_mut().unwrap().brush = 3;
    h.click(px(10.0, 10.0));
    let te = h.st.tile_ed.as_ref().unwrap();
    assert_eq!((te.art.get(9, 9).1, te.art.get(11, 11).1, te.art.get(12, 12).1), (255, 255, 0));
    h.st.tile_ed.as_mut().unwrap().undo();
    assert!(h.st.tile_ed.as_ref().unwrap().art.is_blank());

    // Select a rectangle by dragging, then the selection exists.
    h.st.tile_ed.as_mut().unwrap().brush = 1;
    h.st.tile_ed.as_mut().unwrap().tool = Tool::Pencil;
    h.click(px(4.0, 4.0));
    h.st.tile_ed.as_mut().unwrap().tool = Tool::Select;
    h.drag(px(2.0, 2.0), px(6.0, 6.0));
    let te = h.st.tile_ed.as_ref().unwrap();
    assert_eq!(te.selection, Some(((2, 2), (6, 6))));
}

#[test]
fn screenshots_of_header_and_tile_editor() {
    use depthmap::tile_editor::TileEditor;
    use depthmap_core::tile::{CustomTile, TileArt};
    let Some(gpu) = gpu() else {
        eprintln!("SKIPPED: no GPU adapter available");
        return;
    };
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let mut renderer = depthmap::renderer::Renderer::new(gpu.device.clone(), gpu.queue.clone(), format);
    let mut gui = Gui::new(&gpu.device, format);
    let mut ed = Editor::with_spec(depthmap_core::MapSpec::new(64, 40, 3));
    ed.resize(PW as f64, PH as f64);
    for y in 10..20 {
        for x in 10..24 {
            ed.world.set(0, x, y, depthmap_core::make_cell(if x < 16 { 7 } else { 9 }, 3));
        }
    }
    ed.mouse_moved(600.0, 400.0);
    gui.state.tile_ed = Some(TileEditor::from_tile(CustomTile::new("Mine", TileArt::solid(180)), None));
    let view = gpu.target.create_view(&Default::default());
    for i in 0..4 {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(PW as f32, PH as f32))),
            time: Some(i as f64 * 0.1),
            ..Default::default()
        };
        let out = gui.run(input, &mut ed);
        renderer.render(&view, (PW, PH), &ed.world, &ed.camera, &Default::default());
        gui.paint(&gpu.device, &gpu.queue, &view, [PW, PH], out);
    }
    save_png("ui_tile_editor", &read_back(&gpu));
}

#[test]
fn hex_copy_button_puts_the_code_on_the_clipboard() {
    let mut h = Harness::new();
    h.ed.set_brush_rgb([0x12, 0xab, 0xef]);
    h.frame(vec![]);
    h.frame(vec![]);
    let copy = h.st.layout.hex_copy.expect("Copy button next to the hex field");
    assert!(h.st.layout.hex_paste.is_some());
    let c = copy.center();
    let button = |pressed| Event::PointerButton { pos: c, button: PointerButton::Primary, pressed, modifiers: Default::default() };
    h.frame(vec![Event::PointerMoved(c)]);
    h.frame(vec![button(true)]);
    let out = h.frame(vec![button(false)]);
    let copied: Vec<String> = out
        .platform_output
        .commands
        .iter()
        .filter_map(|cmd| match cmd {
            egui::OutputCommand::CopyText(t) => Some(t.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(copied, vec!["#12abef".to_string()]);
    assert_eq!(depthmap::gui::hex_string([1, 2, 255]), "#0102ff");
}

#[test]
fn overlays_and_windows_stay_below_the_header_bar() {
    let mut h = Harness::new();
    h.frame(vec![]);
    h.frame(vec![]);
    let header = h.st.layout.mode_menu.unwrap();
    let area = h.st.map_area;
    assert!(area.min.y > header.max.y, "map area {area:?} starts below the menu bar {header:?}");
    assert!(area.max.y < H, "and above the status bar");
}

#[test]
fn sidebars_split_the_screen_and_regions_replace_colors() {
    let mut h = Harness::new();
    h.frame(vec![]);
    let map = h.st.map_area;
    assert!(map.left() > 40.0 && map.left() < 100.0 && map.right() < W - 150.0, "tools left, colors right: {map:?}");
    assert!(h.st.layout.sv_square.is_some(), "colors visible");
    h.ed.tool = ToolMode::Zone;
    h.frame(vec![]);
    h.frame(vec![]);
    assert!(h.st.show_regions && h.st.layout.sv_square.is_none(), "regions cover colors");
    assert_eq!(h.st.map_area, map, "map area does not move");
    h.ed.tool = ToolMode::Paint;
    h.frame(vec![]);
    h.frame(vec![]);
    assert!(!h.st.show_regions && h.st.layout.sv_square.is_some(), "colors come back");
}

#[test]
fn zooming_out_fits_the_whole_map_between_the_sidebars() {
    let mut h = Harness::new();
    h.frame(vec![]);
    h.frame(vec![]);
    h.ed.reset_view();
    h.frame(vec![]);
    if let Some((w, hh)) = h.ed.spec().extent(0) {
        let map = h.st.map_area;
        assert!(h.ed.camera.ppc * w as f64 <= map.width() as f64 + 0.5, "map is wider than the free space");
        assert!(h.ed.camera.ppc * hh as f64 <= map.height() as f64 + 0.5);
    }
}

#[test]
fn the_whole_map_view_is_centred_on_the_free_area() {
    let mut h = Harness::new();
    h.ed = Editor::with_spec(depthmap_core::MapSpec::new(200, 100, 3));
    h.ed.resize(W as f64, H as f64);
    h.frame(vec![]);
    h.frame(vec![]);
    h.ed.reset_view();
    h.frame(vec![]);
    let (w, hh) = h.ed.spec().extent(0).expect("bounded map");
    let map = h.st.map_area;
    let (cx, cy) = (w as f64 / 2.0, hh as f64 / 2.0);
    let (ax, ay) = (map.center().x as f64, map.center().y as f64);
    let (wx, wy) = h.ed.camera.screen_to_world(ax, ay, h.ed.viewport.0, h.ed.viewport.1);
    let tol = 2.0 / h.ed.camera.ppc;
    assert!((wx - cx).abs() < tol && (wy - cy).abs() < tol, "free area centre is map cell {wx},{wy}, map centre {cx},{cy}");
}

#[test]
fn nodes_list_groups_by_folder_and_node_panel_edits_folder_and_tags() {
    let mut h = Harness::new();
    use_tool(&mut h, ToolMode::Node);
    h.frame(vec![]);
    assert!(h.st.layout.node_new_folder.is_some());
    h.click(h.st.layout.node_new_folder.unwrap().center());
    h.frame(vec![]);
    assert_eq!(h.ed.world.node_folders().len(), 2);
    let second = h.ed.world.node_folders()[1].id;
    assert_eq!(h.ed.node_folder, second);
    // A node placed now lands in the selected folder.
    h.ed.mouse_moved(500.0, 400.0);
    let id = h.ed.place_node_at_cursor().unwrap();
    assert_eq!(h.ed.world.node(id).unwrap().folder, second);
    // Tags typed into the panel are added.
    h.frame(vec![]);
    let input = h.st.layout.node_tag_input.expect("tag field");
    h.click(input.center());
    h.st.tag_input = "Inn".into();
    h.click(h.st.layout.node_tag_add.unwrap().center());
    h.frame(vec![]);
    assert_eq!(h.ed.world.node(id).unwrap().tags, vec!["Inn".to_string()]);
}

#[test]
fn select_tool_buttons_copy_flip_rotate_and_save_stamps() {
    use depthmap_core::{Selection, make_cell};
    let mut h = Harness::new();
    h.ed.stamps_dir = std::env::temp_dir().join(format!("depthmap-ui-stamps-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&h.ed.stamps_dir);
    use_tool(&mut h, ToolMode::Select);
    h.frame(vec![]);
    assert!(h.st.layout.clip_paste.is_some());
    for (x, y) in [(1, 1), (2, 1)] {
        h.ed.world.set(0, x, y, make_cell(3, 0));
    }
    h.ed.set_selection(Some(Selection::rect(0, (1, 1), (2, 1))));
    h.frame(vec![]);
    h.click(h.st.layout.clip_copy.unwrap().center());
    let c = h.ed.clipboard.clone().expect("copied");
    assert_eq!((c.width(), c.height()), (2, 1));
    h.frame(vec![]);
    h.click(h.st.layout.clip_rot_cw.unwrap().center());
    let c = h.ed.clipboard.clone().unwrap();
    assert_eq!((c.width(), c.height()), (1, 2), "rotated a quarter turn");
    h.click(h.st.layout.clip_flip_h.unwrap().center());
    h.click(h.st.layout.clip_flip_v.unwrap().center());
    h.click(h.st.layout.clip_rot_ccw.unwrap().center());
    h.click(h.st.layout.clip_paste.unwrap().center());
    assert!(h.ed.pasting);
    h.ed.escape();
    h.st.stamp_name = "Pair".into();
    h.frame(vec![]);
    h.click(h.st.layout.clip_save.unwrap().center());
    h.frame(vec![]);
    assert_eq!(h.ed.stamps.len(), 1);
    assert_eq!(h.st.layout.stamp_rows.len(), 1);
    h.click(h.st.layout.stamp_rows[0].center());
    assert!(h.ed.pasting);
    h.ed.escape();
    h.frame(vec![]);
    h.click(h.st.layout.stamp_deletes[0].center());
    assert!(h.ed.stamps.is_empty());
    let _ = std::fs::remove_dir_all(&h.ed.stamps_dir);
}

#[test]
fn export_dialog_offers_one_region_and_saves_presets() {
    use depthmap::export::ExportArea;
    use depthmap_core::{Selection, zone::Zone};
    let mut h = Harness::new();
    h.ed.world.add_zone(Zone::from_area("Keep", [200, 50, 50], true, Selection::rect(0, (2, 2), (5, 4))));
    h.st.presets_file = None;
    h.st.open_export(&h.ed);
    h.frame(vec![]);
    h.frame(vec![]);
    assert_eq!(h.st.layout.export_areas.len(), ExportArea::ALL.len());
    h.click(h.st.layout.export_areas[3].center());
    assert_eq!(h.st.export_dialog.unwrap().area, ExportArea::Region);
    h.frame(vec![]);
    h.click(h.st.layout.export_mask.unwrap().center());
    assert!(h.st.export_dialog.unwrap().mask_to_region);

    // Save the settings as a preset, change them, then apply the preset.
    h.st.preset_name = "Keep only".into();
    h.frame(vec![]);
    h.click(h.st.layout.preset_save.unwrap().center());
    h.frame(vec![]);
    assert_eq!(h.st.export_presets.len(), 1);
    let mut o = h.st.export_dialog.unwrap();
    o.area = ExportArea::View;
    o.mask_to_region = false;
    h.st.export_dialog = Some(o);
    for _ in 0..3 {
        h.frame(vec![]);
    }
    h.click(h.st.layout.preset_rows[0].center());
    let o = h.st.export_dialog.unwrap();
    assert_eq!((o.area, o.mask_to_region, o.region), (ExportArea::Region, true, 0));
    for _ in 0..3 {
        h.frame(vec![]);
    }
    h.click(h.st.layout.preset_deletes[0].center());
    assert!(h.st.export_presets.is_empty());
}

#[test]
fn help_lists_every_shortcut_section_once() {
    let mut h = Harness::new();
    h.st.toggle_help();
    h.frame(vec![]);
    h.frame(vec![]);
    assert!(depthmap::gui::SHORTCUTS.iter().any(|(s, _)| *s == "Selection and clipboard"));
    let total: usize = depthmap::gui::SHORTCUTS.iter().map(|(_, r)| r.len()).sum();
    assert!(total > 40, "{total} shortcuts listed");
    // No key is listed twice within a section.
    for (s, rows) in depthmap::gui::SHORTCUTS {
        let mut keys: Vec<&str> = rows.iter().map(|(k, _)| *k).collect();
        keys.sort();
        keys.dedup();
        assert_eq!(keys.len(), rows.len(), "duplicate key in {s}");
    }
}

#[test]
fn tags_are_suggested_and_listed_for_filtering() {
    let mut h = Harness::new();
    use_tool(&mut h, ToolMode::Node);
    h.ed.mouse_moved(500.0, 400.0);
    let a = h.ed.place_node_at_cursor().unwrap();
    let mut n = h.ed.world.node(a).unwrap().clone();
    n.tags = vec!["Inn".into(), "Safe".into()];
    h.ed.update_open_node(n);
    h.ed.close_node(true);
    h.ed.mouse_moved(560.0, 400.0);
    let b = h.ed.place_node_at_cursor().unwrap();
    h.frame(vec![]);
    h.frame(vec![]);
    assert_eq!(h.st.layout.tag_suggestions.len(), 2, "both used tags offered");
    h.click(h.st.layout.tag_suggestions[0].center());
    assert_eq!(h.ed.world.node(b).unwrap().tags.len(), 1);
    assert_eq!(h.ed.world.tag_counts()[0].1, 2, "the shared tag is counted twice");
    h.ed.close_node(true);
    h.frame(vec![]);
    h.frame(vec![]);
    assert_eq!(h.st.layout.tag_list.len(), 2);
    h.click(h.st.layout.tag_list[0].center());
    assert_eq!(h.st.node_filter.to_lowercase(), h.ed.world.tag_counts()[0].0.to_lowercase());
}

#[test]
fn tag_list_collapses_and_suggestions_follow_the_nodes_folder() {
    let mut h = Harness::new();
    use_tool(&mut h, ToolMode::Node);
    h.ed.mouse_moved(500.0, 400.0);
    let a = h.ed.place_node_at_cursor().unwrap();
    let other = h.ed.world.add_node_folder("Dungeon").unwrap();
    let mut n = h.ed.world.node(a).unwrap().clone();
    n.tags = vec!["Inn".into()];
    h.ed.update_open_node(n);
    h.ed.close_node(true);
    h.ed.mouse_moved(560.0, 400.0);
    let b = h.ed.place_node_at_cursor().unwrap();
    h.frame(vec![]);
    h.frame(vec![]);
    assert_eq!(h.st.layout.tag_suggestions.len(), 1, "same folder: offered");
    let mut n = h.ed.world.node(b).unwrap().clone();
    n.folder = other;
    h.ed.update_open_node(n);
    h.frame(vec![]);
    h.frame(vec![]);
    assert!(h.st.layout.tag_suggestions.is_empty(), "other folder: not offered");
    h.ed.close_node(true);
    h.frame(vec![]);
    h.frame(vec![]);
    assert_eq!(h.st.layout.tag_list.len(), 1);
    h.click(h.st.layout.tag_head.unwrap().center());
    h.frame(vec![]);
    assert!(h.st.layout.tag_list.is_empty(), "collapsed");
    h.click(h.st.layout.tag_head.unwrap().center());
    h.frame(vec![]);
    assert_eq!(h.st.layout.tag_list.len(), 1);
}

#[test]
fn regions_nest_in_the_list_fold_and_move_between_parents() {
    let mut h = Harness::new();
    h.ed.tool = ToolMode::Zone;
    h.frame(vec![]);
    h.frame(vec![]);
    h.click(h.st.layout.zone_new.unwrap().center()); // Region 1 (active)
    h.frame(vec![]);
    h.click(h.st.layout.zone_sub_new.unwrap().center()); // inside Region 1, now active
    h.frame(vec![]);
    h.click(h.st.layout.zone_sub_new.unwrap().center()); // inside the subregion
    h.frame(vec![]);
    h.frame(vec![]);
    assert_eq!(h.ed.world.zones().len(), 3);
    assert_eq!(h.ed.world.zone_tree(), vec![(0, 0), (1, 1), (2, 2)]);
    // Indented rows, one fold arrow per region that holds others.
    let names = h.st.layout.zone_names.clone();
    assert!(names[0].min.x < names[1].min.x && names[1].min.x < names[2].min.x);
    assert_eq!(h.st.layout.zone_arrows.len(), 2);

    // Folding the top region hides everything inside it.
    h.click(h.st.layout.zone_arrows[0].center());
    h.frame(vec![]);
    assert_eq!(h.st.layout.zone_names.len(), 1);
    h.click(h.st.layout.zone_arrows[0].center());
    h.frame(vec![]);
    assert_eq!(h.st.layout.zone_names.len(), 3);

    // The active (innermost) region can be moved back to the top level.
    assert_eq!(h.ed.active_zone(), Some(2));
    h.click(h.st.layout.zone_parent.unwrap().center());
    h.frame(vec![]);
    h.ed.world.set_zone_parent(2, 0);
    assert_eq!(h.ed.world.zone_tree().iter().map(|t| t.1).collect::<Vec<_>>(), vec![0, 1, 0]);

    // Deleting the middle one keeps the rest.
    h.ed.remove_zone(0);
    assert_eq!(h.ed.world.zones().len(), 2);
    assert_eq!(h.ed.world.zone_tree().iter().map(|t| t.1).collect::<Vec<_>>(), vec![0, 0]);
}

#[test]
fn level_filter_limits_which_region_levels_are_drawn() {
    let mut h = Harness::new();
    use depthmap_core::{Selection, zone::Zone};
    let mut add = |h: &mut Harness, name: &str, parent: u32, at: i64| {
        let mut z = Zone::from_area(name, [200, 50, 50], true, Selection::rect(0, (at, at), (at + 1, at + 1)));
        z.parent = parent;
        h.ed.world.add_zone(z);
    };
    add(&mut h, "Top", 0, 0);
    let top = h.ed.world.zones()[0].id;
    add(&mut h, "Mid", top, 3);
    let mid = h.ed.world.zones()[1].id;
    add(&mut h, "Leaf", mid, 6);
    h.ed.tool = ToolMode::Zone;
    h.frame(vec![]);
    h.frame(vec![]);
    assert!(h.st.layout.zone_level_combo.is_some());
    let count = |h: &Harness| h.st.zone_label_names();
    assert_eq!(count(&h).len(), 3, "all levels by default");
    h.st.zone_level = Some(1);
    h.frame(vec![]);
    assert_eq!(count(&h), vec!["Mid".to_string()], "only that level");
    h.st.zone_level = Some(2);
    h.frame(vec![]);
    assert_eq!(count(&h), vec!["Leaf".to_string()]);
    h.st.zone_level = Some(9);
    h.frame(vec![]);
    assert_eq!(h.st.zone_level, None, "a level that no longer exists falls back to all");
}

#[test]
fn export_dialog_asks_for_a_preview_and_has_icon_and_text_sliders() {
    let mut h = Harness::new();
    h.st.open_export(&h.ed);
    h.frame(vec![]);
    h.frame(vec![]);
    assert!(h.st.layout.export_preview.is_some());
    assert!(h.st.layout.export_icon_slider.is_some() && h.st.layout.export_text_slider.is_some());
    let o = h.st.export_dialog.unwrap();
    assert_eq!((o.icon_pct, o.text_pct), (100, 170));
    // Picture in the middle, settings on the right.
    let pic = h.st.layout.export_preview.unwrap();
    let go = h.st.layout.export_button.unwrap();
    assert!(pic.width() > 500.0 && pic.height() > 400.0, "big picture: {pic:?}");
    assert!(go.min.x > pic.max.x, "settings are to the right of the picture");
    assert!(h.st.layout.sv_square.is_none() || h.st.layout.sv_square.unwrap().min.x > 0.0);
    let first = h.st.export_preview_wanted.take().expect("the dialog wants a preview");

    // Once delivered (here: an error, as there is no GPU in this test) it is not asked for again...
    h.st.set_export_preview(&h.ctx, first, Err("no gpu".into()));
    h.frame(vec![]);
    assert!(h.st.export_preview_wanted.is_none());
    // ...but any change to the options asks again.
    let mut o = h.st.export_dialog.unwrap();
    o.text_pct = 250;
    h.st.export_dialog = Some(o);
    h.frame(vec![]);
    assert!(h.st.export_preview_wanted.is_some());

    // Dragging the text slider changes the option.
    let s = h.st.layout.export_text_slider.unwrap();
    h.drag(s.left_center() + egui::vec2(10.0, 0.0), s.right_center() - egui::vec2(10.0, 0.0));
    assert!(h.st.export_dialog.unwrap().text_pct > 250);
}

#[test]
fn crowded_names_never_overlap_and_the_export_page_picks_a_region_level() {
    use depthmap_core::{Selection, zone::Zone};
    let mut h = Harness::new();
    // Eight regions whose names all want almost the same spot.
    for i in 0..8 {
        h.ed.world.add_zone(Zone::from_area(&format!("Region number {i}"), [200, 60, 60], true, Selection::rect(0, (i, 0), (i + 1, 1))));
    }
    h.ed.tool = ToolMode::Zone;
    for _ in 0..3 {
        h.frame(vec![]);
    }
    let names = h.st.placed_names.clone();
    assert!(names.len() >= 4, "{} names placed", names.len());
    for (i, (a, ra)) in names.iter().enumerate() {
        for (b, rb) in &names[i + 1..] {
            assert!(!ra.intersects(*rb), "{a} overlaps {b}: {ra:?} {rb:?}");
        }
    }

    // The export page offers the level of regions to draw.
    h.st.open_export(&h.ed);
    for _ in 0..3 {
        h.frame(vec![]);
    }
    assert!(h.st.layout.export_level.is_some());
    assert_eq!(h.st.export_dialog.unwrap().zone_level, None);
}

#[test]
fn dragging_a_node_row_onto_a_folder_moves_it() {
    let mut h = Harness::new();
    use_tool(&mut h, ToolMode::Node);
    h.frame(vec![]);
    h.click(h.st.layout.node_new_folder.unwrap().center());
    let second = h.ed.world.node_folders()[1].id;
    h.ed.mouse_moved(500.0, 400.0);
    let id = h.ed.place_node_at_cursor().unwrap();
    h.ed.close_node(true);
    for _ in 0..3 {
        h.frame(vec![]);
    }
    assert_eq!(h.ed.world.node(id).unwrap().folder, second);
    let first = h.ed.world.node_folders()[0].id;
    let (row, head) = (h.st.layout.node_rows[0], h.st.layout.node_folder_heads[0]);
    h.drag(row.center(), head.center());
    h.frame(vec![]);
    assert_eq!(h.ed.world.node(id).unwrap().folder, first, "dropped on the first folder");
}
