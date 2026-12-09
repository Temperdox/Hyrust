//! Shaders: effects written in WGSL, drawn inside the interface.
//!
//! egui paints with triangles; anything beyond that (a per-pixel gradient,
//! foil on a card, a glow, a distortion) is a fragment shader run on the
//! graphics card. This module is the one place that talks to `wgpu`.
//!
//! * An **effect** is a WGSL function, `fn effect(p: vec2<f32>, uv:
//!   vec2<f32>) -> vec4<f32>`, that gives the colour (premultiplied, in
//!   the screen's gamma space, as egui's own colours are) of one pixel.
//!   `p` is the pixel's place in points from the rectangle's top left,
//!   `uv` the same from 0 to 1. The effect reads the [`Draw`]'s numbers
//!   from `u` (see [`PRELUDE`]) and may sample the draw's picture with
//!   `picture(uv)`.
//! * [`install`] sets it up when the app starts and registers the
//!   built-in effects; [`register`] adds another and gives its [`Effect`].
//! * [`paint`] draws an effect in a rectangle, with rounded corners and an
//!   opacity. It gives `false`, having drawn nothing, when there is no
//!   `wgpu` (so the caller can paint something plain instead).
//! * [`upload`] gives a picture a key, for effects that take one.
//!
//! The pieces cost nothing until used: one small buffer per effect drawn
//! in a frame, kept and reused.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};

use eframe::egui::{self, Color32, Context, Id, Painter, Rect};
use eframe::egui_wgpu::{self, CallbackResources, CallbackTrait, RenderState, ScreenDescriptor, wgpu};

/// What every effect is compiled with: the numbers of a [`Draw`], the
/// picture, and a few helpers.
pub const PRELUDE: &str = r#"
struct Draw {
    // the rectangle in points: left, top, width, height
    rect: vec4<f32>,
    // seconds since the app started, pixels per point, corner radius, opacity
    misc: vec4<f32>,
    // the effect's own numbers
    a: vec4<f32>,
    b: vec4<f32>,
    c: vec4<f32>,
    d: vec4<f32>,
};
@group(0) @binding(0) var<uniform> u: Draw;
@group(1) @binding(0) var hy_picture: texture_2d<f32>;
@group(1) @binding(1) var hy_sampler: sampler;

fn time() -> f32 { return u.misc.x; }
fn size() -> vec2<f32> { return u.rect.zw; }

// the draw's picture (white when it has none), premultiplied
fn picture(uv: vec2<f32>) -> vec4<f32> {
    return textureSampleLevel(hy_picture, hy_sampler, uv, 0.0);
}

// 1 inside the rounded rectangle, 0 outside, a pixel of blend between
fn hy_mask(p: vec2<f32>) -> f32 {
    let half = u.rect.zw * 0.5;
    let r = min(u.misc.z, min(half.x, half.y));
    let q = abs(p - half) - (half - vec2<f32>(r));
    let d = length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - r;
    return clamp(0.5 - d * u.misc.y, 0.0, 1.0);
}

// a hue (0 to 1) as a colour
fn hue(h: f32) -> vec3<f32> {
    let k = vec3<f32>(0.0, 2.0 / 3.0, 1.0 / 3.0);
    return clamp(abs(fract(vec3<f32>(h) + k) * 6.0 - vec3<f32>(3.0)) - vec3<f32>(1.0), vec3<f32>(0.0), vec3<f32>(1.0));
}

@vertex
fn hy_vertex(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    // one triangle that covers the rectangle egui gives the callback
    let x = f32(i32(i & 1u) * 4 - 1);
    let y = f32(i32(i >> 1u) * 4 - 1);
    return vec4<f32>(x, y, 0.0, 1.0);
}

@fragment
fn hy_fragment(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    let p = at.xy / u.misc.y - u.rect.xy;
    let colour = effect(p, p / u.rect.zw);
    return colour * hy_mask(p) * u.misc.w;
}
"#;

/// `linear-gradient(<angle>, a, b)`, each pixel worked out, as CSS does.
/// `a` and `b` are the colours; `c.x` is the angle in radians.
const GRADIENT: &str = r#"
fn effect(p: vec2<f32>, uv: vec2<f32>) -> vec4<f32> {
    let dir = vec2<f32>(sin(u.c.x), -cos(u.c.x));
    let len = abs(size().x * dir.x) + abs(size().y * dir.y);
    let t = clamp(dot(p - size() * 0.5, dir) / len + 0.5, 0.0, 1.0);
    return mix(u.a, u.b, t);
}
"#;

/// Foil: bands of colour that drift across, over the picture if there is
/// one. `c.x` is how strong (0 to 1), `c.y` how many bands, `c.z` the
/// speed. A first effect for cards; also the test that time and pictures
/// reach a shader.
const FOIL: &str = r#"
fn effect(p: vec2<f32>, uv: vec2<f32>) -> vec4<f32> {
    let base = picture(uv) * u.a;
    let along = (uv.x + uv.y) * u.c.y + time() * u.c.z;
    let band = 0.5 + 0.5 * sin(along * 6.2831853);
    let shine = hue(along * 0.5) * band * u.c.x;
    // light added on top, never more than the pixel can show
    return vec4<f32>(min(base.rgb + shine * base.a, vec3<f32>(base.a)), base.a);
}
"#;

/// An effect [`register`] gave back. The built-in ones are constants.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Effect(usize);

impl Effect {
    pub const GRADIENT: Effect = Effect(0);
    pub const FOIL: Effect = Effect(1);
}

/// One effect in one rectangle.
#[derive(Clone, Copy, Debug)]
pub struct Draw {
    pub effect: Effect,
    /// Corner radius in points; half the height or more is a pill.
    pub radius: f32,
    pub opacity: f32,
    /// The effect's numbers, as `u.a` to `u.d`.
    pub a: [f32; 4],
    pub b: [f32; 4],
    pub c: [f32; 4],
    pub d: [f32; 4],
    /// The key of an [`upload`]ed picture.
    pub picture: Option<u64>,
    /// Uses `time()`: the interface keeps repainting while it shows.
    pub animated: bool,
}

impl Draw {
    pub fn new(effect: Effect) -> Self {
        Self { effect, radius: 0.0, opacity: 1.0, a: [1.0; 4], b: [1.0; 4], c: [0.0; 4], d: [0.0; 4], picture: None, animated: false }
    }

    pub fn radius(mut self, radius: f32) -> Self {
        self.radius = radius;
        self
    }

    pub fn opacity(mut self, opacity: f32) -> Self {
        self.opacity = opacity;
        self
    }

    pub fn picture(mut self, key: u64) -> Self {
        self.picture = Some(key);
        self
    }

    pub fn animated(mut self) -> Self {
        self.animated = true;
        self
    }

    /// The CSS gradient: `degrees` as in `linear-gradient(135deg, …)`.
    pub fn gradient(degrees: f32, from: Color32, to: Color32) -> Self {
        Self { a: rgba(from), b: rgba(to), c: [degrees.to_radians(), 0.0, 0.0, 0.0], ..Self::new(Effect::GRADIENT) }
    }

    /// Foil over a picture, or over `tint` alone.
    pub fn foil(tint: Color32, strength: f32, bands: f32, speed: f32) -> Self {
        Self { a: rgba(tint), c: [strength, bands, speed, 0.0], animated: true, ..Self::new(Effect::FOIL) }
    }
}

/// A colour as a shader takes it: premultiplied, 0 to 1.
pub fn rgba(c: Color32) -> [f32; 4] {
    let [r, g, b, a] = c.to_array();
    [r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0, a as f32 / 255.0]
}

/// What the renderer keeps for us between frames.
struct Store {
    format: wgpu::TextureFormat,
    numbers: wgpu::BindGroupLayout,
    pictures: wgpu::BindGroupLayout,
    layout: wgpu::PipelineLayout,
    sampler: wgpu::Sampler,
    effects: Vec<wgpu::RenderPipeline>,
    /// One buffer and its bind group per effect drawn in a frame.
    slots: Vec<(wgpu::Buffer, wgpu::BindGroup)>,
    next: usize,
    white: wgpu::BindGroup,
    uploaded: HashMap<u64, wgpu::BindGroup>,
}

const DRAW_BYTES: u64 = 6 * 16;

impl Store {
    fn new(device: &wgpu::Device, queue: &wgpu::Queue, format: wgpu::TextureFormat) -> Self {
        let numbers = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("hyrust_effect_numbers"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: std::num::NonZeroU64::new(DRAW_BYTES) },
                count: None,
            }],
        });
        let pictures = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("hyrust_effect_picture"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture { multisampled: false, sample_type: wgpu::TextureSampleType::Float { filterable: true }, view_dimension: wgpu::TextureViewDimension::D2 },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry { binding: 1, visibility: wgpu::ShaderStages::FRAGMENT, ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering), count: None },
            ],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("hyrust_effect_layout"),
            bind_group_layouts: &[Some(&numbers), Some(&pictures)],
            immediate_size: 0,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("hyrust_effect_sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let white = picture_group(device, queue, &pictures, &sampler, [1, 1], &[255, 255, 255, 255]);
        Self { format, numbers, pictures, layout, sampler, effects: Vec::new(), slots: Vec::new(), next: 0, white, uploaded: HashMap::new() }
    }

    fn add(&mut self, device: &wgpu::Device, name: &str, body: &str) -> Effect {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some(name),
            source: wgpu::ShaderSource::Wgsl(format!("{PRELUDE}\n{body}").into()),
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(name),
            layout: Some(&self.layout),
            vertex: wgpu::VertexState { module: &module, entry_point: Some("hy_vertex"), buffers: &[], compilation_options: wgpu::PipelineCompilationOptions::default() },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("hy_fragment"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: self.format,
                    // premultiplied colours over what is there, as egui blends
                    blend: Some(wgpu::BlendState {
                        color: wgpu::BlendComponent { src_factor: wgpu::BlendFactor::One, dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha, operation: wgpu::BlendOperation::Add },
                        alpha: wgpu::BlendComponent { src_factor: wgpu::BlendFactor::OneMinusDstAlpha, dst_factor: wgpu::BlendFactor::One, operation: wgpu::BlendOperation::Add },
                    }),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            multiview_mask: None,
            cache: None,
        });
        self.effects.push(pipeline);
        Effect(self.effects.len() - 1)
    }

    /// A buffer for one more draw this frame; gives its place.
    fn slot(&mut self, device: &wgpu::Device) -> usize {
        if self.next == self.slots.len() {
            let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("hyrust_effect_draw"),
                size: DRAW_BYTES,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("hyrust_effect_draw"),
                layout: &self.numbers,
                entries: &[wgpu::BindGroupEntry { binding: 0, resource: buffer.as_entire_binding() }],
            });
            self.slots.push((buffer, group));
        }
        self.next += 1;
        self.next - 1
    }
}

fn picture_group(device: &wgpu::Device, queue: &wgpu::Queue, layout: &wgpu::BindGroupLayout, sampler: &wgpu::Sampler, [w, h]: [u32; 2], rgba: &[u8]) -> wgpu::BindGroup {
    let extent = wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 };
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("hyrust_effect_picture"),
        size: extent,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    queue.write_texture(
        wgpu::TexelCopyTextureInfo { texture: &texture, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
        rgba,
        wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(4 * w), rows_per_image: Some(h) },
        extent,
    );
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("hyrust_effect_picture"),
        layout,
        entries: &[wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&view) }, wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(sampler) }],
    })
}

/// The renderer, kept where every piece can reach it.
#[derive(Clone)]
struct Handle(RenderState);

fn handle(ctx: &Context) -> Option<Handle> {
    ctx.data(|d| d.get_temp::<Handle>(Id::unique("hyrust_shaders")))
}

/// Set shaders up as the app starts. False when the app is not drawing
/// with `wgpu`: then [`paint`] draws nothing and says so.
pub fn install(cc: &eframe::CreationContext<'_>) -> bool {
    let Some(state) = cc.wgpu_render_state.clone() else { return false };
    let mut store = Store::new(&state.device, &state.queue, state.target_format);
    // in the order of the constants on `Effect`
    store.add(&state.device, "hyrust_gradient", GRADIENT);
    store.add(&state.device, "hyrust_foil", FOIL);
    state.renderer.write().callback_resources.insert(store);
    cc.egui_ctx.data_mut(|d| d.insert_temp(Id::unique("hyrust_shaders"), Handle(state)));
    true
}

/// Whether effects can be drawn.
pub fn available(ctx: &Context) -> bool {
    handle(ctx).is_some()
}

/// Add an effect: the WGSL of `fn effect(p: vec2<f32>, uv: vec2<f32>) ->
/// vec4<f32>` and whatever it needs beside. `None` without `wgpu`. WGSL
/// that does not compile is a mistake in the program and stops it, with
/// the compiler's message.
pub fn register(ctx: &Context, name: &str, wgsl: &str) -> Option<Effect> {
    let Handle(state) = handle(ctx)?;
    let mut renderer = state.renderer.write();
    let store = renderer.callback_resources.get_mut::<Store>()?;
    Some(store.add(&state.device, name, wgsl))
}

/// Give a picture (`rgba`: four bytes a pixel, premultiplied, row by row)
/// the key effects name it by. Uploading a key again replaces the picture.
pub fn upload(ctx: &Context, key: u64, size: [u32; 2], rgba: &[u8]) -> bool {
    let Some(Handle(state)) = handle(ctx) else { return false };
    if rgba.len() != (size[0] * size[1] * 4) as usize || size[0] == 0 || size[1] == 0 {
        return false;
    }
    let mut renderer = state.renderer.write();
    let Some(store) = renderer.callback_resources.get_mut::<Store>() else { return false };
    let group = picture_group(&state.device, &state.queue, &store.pictures, &store.sampler, size, rgba);
    store.uploaded.insert(key, group);
    true
}

/// Forget an uploaded picture.
pub fn forget(ctx: &Context, key: u64) {
    if let Some(Handle(state)) = handle(ctx)
        && let Some(store) = state.renderer.write().callback_resources.get_mut::<Store>()
    {
        store.uploaded.remove(&key);
    }
}

struct Call {
    draw: Draw,
    rect: Rect,
    time: f32,
    slot: AtomicUsize,
}

impl CallbackTrait for Call {
    fn prepare(&self, device: &wgpu::Device, queue: &wgpu::Queue, screen: &ScreenDescriptor, _encoder: &mut wgpu::CommandEncoder, resources: &mut CallbackResources) -> Vec<wgpu::CommandBuffer> {
        let Some(store) = resources.get_mut::<Store>() else { return Vec::new() };
        let slot = store.slot(device);
        self.slot.store(slot, Ordering::Relaxed);
        let d = &self.draw;
        let numbers: [[f32; 4]; 6] = [
            [self.rect.left(), self.rect.top(), self.rect.width(), self.rect.height()],
            [self.time, screen.pixels_per_point, d.radius, d.opacity],
            d.a,
            d.b,
            d.c,
            d.d,
        ];
        let bytes: Vec<u8> = numbers.iter().flatten().flat_map(|f| f.to_ne_bytes()).collect();
        queue.write_buffer(&store.slots[slot].0, 0, &bytes);
        Vec::new()
    }

    fn finish_prepare(&self, _device: &wgpu::Device, _queue: &wgpu::Queue, _encoder: &mut wgpu::CommandEncoder, resources: &mut CallbackResources) -> Vec<wgpu::CommandBuffer> {
        // every draw of this frame has its buffer: the next frame starts over
        if let Some(store) = resources.get_mut::<Store>() {
            store.next = 0;
        }
        Vec::new()
    }

    fn paint(&self, _info: egui::PaintCallbackInfo, pass: &mut wgpu::RenderPass<'static>, resources: &CallbackResources) {
        let Some(store) = resources.get::<Store>() else { return };
        let (Some(pipeline), Some(slot)) = (store.effects.get(self.draw.effect.0), store.slots.get(self.slot.load(Ordering::Relaxed))) else { return };
        let picture = self.draw.picture.and_then(|k| store.uploaded.get(&k)).unwrap_or(&store.white);
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &slot.1, &[]);
        pass.set_bind_group(1, picture, &[]);
        pass.draw(0..3, 0..1);
    }
}

/// Draw an effect in `rect`. False, with nothing drawn, without `wgpu`.
pub fn paint(painter: &Painter, rect: Rect, draw: Draw) -> bool {
    let ctx = painter.ctx();
    if !available(ctx) {
        return false;
    }
    if draw.animated {
        ctx.request_repaint();
    }
    let time = ctx.input(|i| i.time) as f32;
    painter.add(egui_wgpu::Callback::new_paint_callback(rect, Call { draw, rect, time, slot: AtomicUsize::new(0) }));
    true
}
