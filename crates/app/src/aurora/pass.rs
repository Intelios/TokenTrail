//! Drawing the swirl: the page into a texture of our own when it changes, then
//! that texture with the colour over it into the window.

use std::rc::Rc;

use rune::compose::{Compositor, DeviceKey, Frame};
use rune::{Color, wgpu};

use super::{Palette, Swirl};
use crate::state::State;

/// How bright the leader's spot is at its middle.
const STRENGTH: f32 = 0.18;
/// How long a page's colours take to give way to the next page's.
const FADE_SECS: f32 = 0.6;
/// The palette showing and those fading out under it.
const LAYERS: usize = 3;
const FLOATS: usize = 8 + LAYERS * 28;

#[derive(Default)]
pub struct Aurora {
    /// The app's side, once a frame has brought it.
    swirl: Option<Rc<Swirl>>,
    layers: Vec<(Palette, f32)>,
    fading: bool,
    gpu: Option<Gpu>,
}

/// What lives on one device, for one window format.
struct Gpu {
    key: DeviceKey,
    format: wgpu::TextureFormat,
    layout: wgpu::BindGroupLayout,
    pipeline: wgpu::RenderPipeline,
    scene: wgpu::Buffer,
    page: Option<Page>,
}

/// The page as last drawn.
struct Page {
    size: (u32, u32),
    view: wgpu::TextureView,
    group: wgpu::BindGroup,
    /// Rune's stamp of what it drew.
    drawn: Option<(u64, u64, u64, usize)>,
}

impl Compositor<State> for Aurora {
    fn render(&mut self, f: &mut Frame<'_, State>) {
        let swirl = Rc::clone(&f.rt.state.swirl);
        let still = f.rt.state.reduce_motion.get() || rune::is_headless();
        // Whether this frame may be ours alone: a step, or a fade going on.
        let ours = swirl.due.replace(false) | self.fading;
        self.fading = fade(&mut self.layers, swirl.palette.get(), if still { f32::INFINITY } else { f.dt as f32 });
        self.swirl = Some(Rc::clone(&swirl));
        if self.layers.is_empty() {
            // No colour here: Rune's own frame, and the picture's memory back.
            if let Some(gpu) = &mut self.gpu {
                gpu.page = None;
            }
            return f.draw_ui();
        }

        if self.gpu.as_ref().is_none_or(|g| g.key != f.device_key() || g.format != f.format) {
            self.gpu = Some(Gpu::new(f.device, f.device_key(), f.format));
        }
        let Some(gpu) = self.gpu.as_mut() else { return f.draw_ui() };
        if gpu.page.as_ref().is_none_or(|p| p.size != f.size) {
            gpu.page = Some(gpu.page(f.device, f.size));
        }
        let Some(page) = gpu.page.as_mut() else { return f.draw_ui() };

        let stamp = f.rt.core().instances_digest_key();
        if !ours || page.drawn != Some(stamp) {
            let clear = f.rt.clear_color();
            f.prepare_ui();
            f.ui.draw(f.encoder, &page.view, clear);
            page.drawn = Some(stamp);
        }

        let scene = scene(&self.layers, f.size, swirl.at.get(), f.srgb_blend());
        f.write_buffer(&gpu.scene, 0, &scene);
        let mut pass = f.encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("aurora"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: f.target,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Store },
            })],
            ..Default::default()
        });
        pass.set_pipeline(&gpu.pipeline);
        pass.set_bind_group(0, &page.group, &[]);
        pass.draw(0..3, 0..1);
    }

    fn release_gpu(&mut self) {
        self.gpu = None;
    }

    /// One frame for each step, or every frame of a fade.
    fn animating(&self) -> bool {
        self.fading || self.swirl.as_ref().is_some_and(|s| s.wants_frame())
    }

    /// On a page with no colour the window rests and redraws as Rune's own.
    fn draws_own(&self) -> bool {
        !self.layers.is_empty()
    }

    /// Where there is no GPU the page is drawn plain.
    fn supports_cpu(&self) -> bool {
        true
    }
}

/// Bring `shown` in and everything else out, over `FADE_SECS`. True while any
/// of it has further to go.
fn fade(layers: &mut Vec<(Palette, f32)>, shown: Option<Palette>, dt: f32) -> bool {
    if let Some(p) = shown
        && !layers.iter().any(|(q, _)| *q == p)
    {
        // Room for one more: what has faded furthest goes.
        if layers.len() == LAYERS
            && let Some(least) = (0..LAYERS).min_by(|&a, &b| layers[a].1.total_cmp(&layers[b].1))
        {
            layers.remove(least);
        }
        layers.push((p, 0.0));
    }
    // A frame after a rest is the first of the fade, however long the rest.
    let by = if dt.is_finite() { dt.clamp(0.0, 1.0 / 30.0) / FADE_SECS } else { 1.0 };
    for (p, on) in layers.iter_mut() {
        *on = (*on + if Some(*p) == shown { by } else { -by }).clamp(0.0, 1.0);
    }
    layers.retain(|(p, on)| *on > 0.0 || Some(*p) == shown);
    layers.iter().any(|(p, on)| if Some(*p) == shown { *on < 1.0 } else { true })
}

/// `Scene` as the shader lays it out. Written directly into a stack buffer
/// (zero heap allocations per frame) with all frame-constant spot positions,
/// lobe widths and trig phases precomputed on the CPU.
fn scene(layers: &[(Palette, f32)], size: (u32, u32), at: f64, encoded: bool) -> [u8; FLOATS * 4] {
    let mut floats = [0.0f32; FLOATS];
    let w = size.0.max(1) as f32;
    let h = size.1.max(1) as f32;
    let span = [(w / h).sqrt(), (h / w).sqrt()];
    let t = (at * std::f64::consts::TAU) as f32;
    floats[0] = 1.0 / w;
    floats[1] = 1.0 / h;
    floats[2] = span[0];
    floats[3] = span[1];
    floats[4] = 45.0 * t;
    floats[5] = -38.0 * t;
    floats[6] = if encoded { 1.0 } else { 0.0 };
    for (li, (p, on)) in layers.iter().take(LAYERS).enumerate() {
        let base = 8 + li * 28;
        // Eased, and still adding up to one between two.
        let on = on * on * (3.0 - 2.0 * on);
        floats[base] = on;
        floats[base + 1] = if p.twists { -0.6 * (26.0 * t).sin() } else { 0.0 };
        for (i, s) in p.spots.iter().enumerate() {
            let breath = 1.0 + 0.12 * ((43.0 - 5.0 * i as f32) * t + i as f32).sin();
            let head_r = 0.34 * breath;
            let weight = on * s.weight * strength(s.color);
            let sb = base + 4 + i * 4;
            floats[sb] = encode(s.color.r) * weight;
            floats[sb + 1] = encode(s.color.g) * weight;
            floats[sb + 2] = encode(s.color.b) * weight;
            floats[sb + 3] = -1.0 / (head_r * head_r);

            let lb = base + 16 + i * 4;
            for (j, [x, y]) in lobes(p, i, t).into_iter().enumerate() {
                floats[lb + j * 2] = x * span[0];
                floats[lb + j * 2 + 1] = y * span[1];
            }
        }
    }
    let mut out = [0u8; FLOATS * 4];
    for (i, v) in floats.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
    }
    out
}

/// Where spot `i`'s head and tail are, from the middle, as parts of the window.
/// They swing between their full reach and well inside it as they go round, so
/// every part of the window, its corners too, is passed by every colour.
fn lobes(p: &Palette, i: usize, t: f32) -> [[f32; 2]; 2] {
    let k = i as f32;
    let round = 12.0 * t + 2.094_395_1 * k + 0.45 * ((31.0 + 5.0 * k) * t + 1.7 * k).sin();
    let head = 0.75 + 0.25 * ((37.0 - 6.0 * k) * t + 2.3 * k).sin();
    let tail = 0.75 + 0.25 * ((29.0 + 4.0 * k) * t + 1.1 * k).cos();
    let [x, y] = p.spots[i].home;
    [(round, head), (round - p.trail, tail)].map(|(a, r)| {
        // A window has corners, so the way round bulges towards them.
        let r = r * (1.0 + 0.25 * (2.0 * a).sin().powi(2));
        [x + p.reach[0] * r * a.cos(), y + p.reach[1] * r * a.sin()]
    })
}

/// A bright colour (lime, an ink brand's white) is held back, so grey text
/// reads over it as it does over the rest.
fn strength(c: Color) -> f32 {
    STRENGTH * (0.3 / c.luminance().max(0.3)).sqrt()
}

fn encode(v: f32) -> f32 {
    if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }
}

impl Gpu {
    fn new(device: &wgpu::Device, key: DeviceKey, format: wgpu::TextureFormat) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("aurora"),
            source: wgpu::ShaderSource::Wgsl(include_str!("aurora.wgsl").into()),
        });
        let entry = |binding, ty| wgpu::BindGroupLayoutEntry { binding, visibility: wgpu::ShaderStages::FRAGMENT, ty, count: None };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("aurora"),
            entries: &[
                entry(
                    0,
                    wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                ),
                entry(
                    1,
                    wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                ),
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("aurora"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("aurora"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(format.into())],
            }),
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            multiview_mask: None,
            cache: None,
        });
        let scene = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("aurora"),
            size: (FLOATS * 4) as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Gpu { key, format, layout, pipeline, scene, page: None }
    }

    fn page(&self, device: &wgpu::Device, size: (u32, u32)) -> Page {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("aurora page"),
            size: wgpu::Extent3d { width: size.0.max(1), height: size.1.max(1), depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: self.format,
            // Frosted tooltips read back what is under them.
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = texture.create_view(&Default::default());
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("aurora"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: self.scene.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&view) },
            ],
        });
        Page { size, view, group, drawn: None }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DT: f32 = 1.0 / 60.0;

    fn p(hex: u32) -> Palette {
        Palette::one(Color::srgb(hex))
    }

    /// Frames until the fade lands.
    fn land(layers: &mut Vec<(Palette, f32)>, shown: Option<Palette>) -> usize {
        (1..1000).find(|_| !fade(layers, shown, DT)).expect("the fade lands")
    }

    #[test]
    fn one_pages_colours_give_way_to_the_nexts_and_the_fade_ends() {
        let (a, b) = (p(0xd97757), p(0x10a37f));
        let mut layers = vec![];
        let frames = land(&mut layers, Some(a));
        assert!((frames as f32 * DT - FADE_SECS).abs() < 2.0 * DT, "{frames} frames");
        assert_eq!(layers, [(a, 1.0)]);

        assert!(fade(&mut layers, Some(b), DT));
        assert!(layers[0].1 < 1.0 && layers[1].1 > 0.0, "both at once");
        land(&mut layers, Some(b));
        assert_eq!(layers, [(b, 1.0)]);

        land(&mut layers, None);
        assert!(layers.is_empty(), "a page without colour ends with none");
    }

    #[test]
    fn going_back_mid_fade_turns_round_where_it_is() {
        let (a, b) = (p(0xd97757), p(0x10a37f));
        let mut layers = vec![(a, 1.0)];
        for _ in 0..10 {
            fade(&mut layers, Some(b), DT);
        }
        let (was_a, was_b) = (layers[0].1, layers[1].1);
        fade(&mut layers, Some(a), DT);
        assert!((layers[0].1 - was_a).abs() < 0.05 && (layers[1].1 - was_b).abs() < 0.05);
    }

    #[test]
    fn quick_changes_keep_to_the_layers_there_are() {
        let mut layers = vec![];
        for hex in [0xd97757, 0x10a37f, 0x4d6bfe, 0x007cff, 0xff3763] {
            fade(&mut layers, Some(p(hex)), DT);
            assert!(layers.len() <= LAYERS);
            assert!(layers.iter().any(|(q, _)| *q == p(hex)), "the one showing is always there");
        }
        land(&mut layers, Some(p(0xff3763)));
        assert_eq!(layers, [(p(0xff3763), 1.0)]);
    }

    #[test]
    fn under_reduce_motion_it_changes_at_once() {
        let mut layers = vec![(p(0xd97757), 1.0)];
        assert!(!fade(&mut layers, Some(p(0x10a37f)), f32::INFINITY));
        assert_eq!(layers, [(p(0x10a37f), 1.0)]);
    }

    /// How near spot `i` comes to a place in the window over the whole loop.
    fn nearest(p: &Palette, i: usize, [x, y]: [f32; 2]) -> f32 {
        (0..4800)
            .flat_map(|n| lobes(p, i, n as f32 / 4800.0 * std::f32::consts::TAU))
            .map(|[lx, ly]| (lx - x).hypot(ly - y))
            .fold(f32::INFINITY, f32::min)
    }

    #[test]
    fn every_colour_goes_all_over_the_window() {
        let p = p(0xd97757);
        for i in 0..3 {
            for at in [-0.45, 0.0, 0.45].into_iter().flat_map(|x| [-0.45, 0.0, 0.45].map(|y| [x, y])) {
                // A spot is about 0.3 across, so this is well inside it.
                let near = nearest(&p, i, at);
                assert!(near < if at == [0.0; 2] { 0.31 } else { 0.1 }, "spot {i} keeps {near} from {at:?}");
            }
        }
    }

    #[test]
    fn two_sides_go_top_to_bottom_and_never_cross() {
        let p = Palette::sides(Color::srgb(0xd97757), Color::srgb(0x10a37f));
        for (i, side) in [(0, -1.0), (1, 1.0)] {
            assert!(nearest(&p, i, [side * 0.32, -0.45]) < 0.1 && nearest(&p, i, [side * 0.32, 0.45]) < 0.1);
            assert!((0..4800).all(|n| lobes(&p, i, n as f32 / 4800.0 * std::f32::consts::TAU).iter().all(|l| l[0] * side > 0.0)));
        }
    }

    #[test]
    fn what_goes_to_the_shader_fills_its_struct() {
        let layers = [(p(0xd97757), 1.0), (p(0x10a37f), 0.5), (p(0x4d6bfe), 0.1)];
        for n in 0..=LAYERS {
            assert_eq!(scene(&layers[..n], (1240, 820), 0.5, true).len(), FLOATS * 4);
        }
    }
}
