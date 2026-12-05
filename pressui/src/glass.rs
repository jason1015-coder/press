//! The crystal surface is real egui-wgpu geometry, not an egui gradient. The
//! shader computes four outward-facing bevel normals and refracts a linear
//! environment through them (air -> IOR 1.45).

use std::sync::{Arc, Mutex};

use bytemuck::{Pod, Zeroable};
use egui_wgpu::wgpu::{self, util::DeviceExt};

use crate::Rgba;

#[derive(Clone)]
pub struct Crystal {
    pub rect: egui::Rect,
    pub color: Rgba,
    pub bevel: f32,
    pub radius: f32,
}

#[derive(Default)]
struct DrawState {
    bind_group: Option<wgpu::BindGroup>,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Uniforms {
    rect: [f32; 4],
    color: [f32; 4],
    params: [f32; 4],
    screen: [f32; 4],
}

pub(crate) struct Resources {
    pipeline: wgpu::RenderPipeline,
    bind_group_layout: wgpu::BindGroupLayout,
}

impl Resources {
    pub(crate) fn install(render_state: &egui_wgpu::RenderState) {
        let resources = Self::new(&render_state.device, render_state.target_format);
        render_state
            .renderer
            .write()
            .callback_resources
            .insert(resources);
    }

    fn new(device: &wgpu::Device, target_format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("pressUI crystal WGSL"),
            source: wgpu::ShaderSource::Wgsl(include_str!("crystal.wgsl").into()),
        });
        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pressUI crystal uniforms"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT | wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("pressUI crystal pipeline layout"),
            bind_group_layouts: &[&bind_group_layout],
            push_constant_ranges: &[],
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("pressUI crystal pipeline"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: target_format,
                    blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview: None,
            cache: None,
        });
        Self {
            pipeline,
            bind_group_layout,
        }
    }
}

impl Crystal {
    pub fn paint(self, painter: &egui::Painter) {
        let callback = egui_wgpu::Callback::new_paint_callback(
            self.rect,
            CrystalCallback {
                crystal: self,
                draw: Arc::new(Mutex::new(DrawState::default())),
            },
        );
        painter.add(callback);
    }
}

struct CrystalCallback {
    crystal: Crystal,
    draw: Arc<Mutex<DrawState>>,
}

impl egui_wgpu::CallbackTrait for CrystalCallback {
    fn prepare(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        screen_descriptor: &egui_wgpu::ScreenDescriptor,
        _encoder: &mut wgpu::CommandEncoder,
        resources: &mut egui_wgpu::CallbackResources,
    ) -> Vec<wgpu::CommandBuffer> {
        let resources = resources
            .get::<Resources>()
            .expect("pressUI eframe backend did not install crystal resources");
        let scale = screen_descriptor.pixels_per_point;
        let color = self.crystal.color.srgba();
        let uniforms = Uniforms {
            rect: [
                self.crystal.rect.min.x * scale,
                self.crystal.rect.min.y * scale,
                self.crystal.rect.width() * scale,
                self.crystal.rect.height() * scale,
            ],
            color,
            params: [
                self.crystal.bevel * scale,
                self.crystal.radius * scale,
                scale,
                0.0,
            ],
            screen: [
                screen_descriptor.size_in_pixels[0] as f32,
                screen_descriptor.size_in_pixels[1] as f32,
                0.0,
                0.0,
            ],
        };
        let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("pressUI crystal instance"),
            contents: bytemuck::bytes_of(&uniforms),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        queue.write_buffer(&buffer, 0, bytemuck::bytes_of(&uniforms));
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pressUI crystal instance bind group"),
            layout: &resources.bind_group_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: buffer.as_entire_binding(),
            }],
        });
        self.draw.lock().expect("crystal draw lock").bind_group = Some(bind_group);
        Vec::new()
    }

    fn paint(
        &self,
        _info: egui::PaintCallbackInfo,
        render_pass: &mut wgpu::RenderPass<'static>,
        resources: &egui_wgpu::CallbackResources,
    ) {
        let resources = resources.get::<Resources>().expect("crystal resources");
        let draw = self.draw.lock().expect("crystal draw lock");
        let bind_group = draw.bind_group.as_ref().expect("crystal was prepared");
        render_pass.set_pipeline(&resources.pipeline);
        render_pass.set_bind_group(0, bind_group, &[]);
        render_pass.draw(0..6, 0..1);
    }
}
