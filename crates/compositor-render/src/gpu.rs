//! Reusable wgpu compute pipeline with buffer caching, dynamic storage-limit reporting
//! (for 8K+ band-sliced compositing), and dedicated WGSL compute kernels for:
//! - Layer compositing (`composite.wgsl`)
//! - Camera Raw 33^3 3D LUT (`shaders/camera_raw_lut.wgsl`)
//! - Finishing & Adjustments (`shaders/finishing.wgsl`)
//! - Layer Effects: Outer Glow, Inner Glow, Drop Shadow (`shaders/effects.wgsl`)
//! - Perspective Homography / Perspective Crop (`shaders/warp.wgsl`)
//! - Volumetric Light (with Depth Map), Bilateral Reduce Noise, Dispersion, Bokeh, Big Brush Coverage (`shaders/lens_denoise.wgsl`)
//!
//! Falls back cleanly to Rayon CPU whenever a GPU adapter is unavailable or OOM.

use crate::camera_raw::{build_camera_raw_lut, CameraRawSettings, CAMERA_RAW_LUT_DIM};
use crate::lens::VolumetricLightSettings;
use crate::warp::{DistortWarp, Homography};
use compositor_core::Point;
use std::sync::{Mutex, OnceLock};
use wgpu::util::DeviceExt;

#[derive(Debug, Clone)]
pub struct GpuAdapterInfo {
    pub name: String,
    pub backend: String,
    pub max_storage_buffer_binding_size: u32,
    pub max_buffer_size: u64,
    pub max_binding_bytes: u64,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct CameraRawLutUniform {
    width: u32,
    height: u32,
    lut_dim: u32,
    _pad: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct FinishingUniform {
    width: u32,
    height: u32,
    mode: u32,
    flags: u32,
    p0: f32,
    p1: f32,
    p2: f32,
    p3: f32,
    p4: f32,
    p5: f32,
    _pad0: f32,
    _pad1: f32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct EffectsUniform {
    width: u32,
    height: u32,
    pass_mode: u32,
    radius: u32,
    sigma: f32,
    opacity: f32,
    offset_x: f32,
    offset_y: f32,
    color_r: f32,
    color_g: f32,
    color_b: f32,
    _pad: f32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct WarpUniform {
    src_w: u32,
    src_h: u32,
    dst_w: u32,
    dst_h: u32,
    h_a: f32,
    h_b: f32,
    h_x0: f32,
    h_d: f32,
    h_e: f32,
    h_y0: f32,
    h_g: f32,
    h_h: f32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct LensUniform {
    width: u32,
    height: u32,
    mode: u32,
    samples: u32,
    p0: f32,
    p1: f32,
    p2: f32,
    p3: f32,
    p4: f32,
    p5: f32,
    p6: f32,
    p7: f32,
}

fn as_bytes<T: Copy>(val: &T) -> &[u8] {
    unsafe { std::slice::from_raw_parts((val as *const T).cast::<u8>(), std::mem::size_of::<T>()) }
}

fn slice_as_bytes<T: Copy>(slice: &[T]) -> &[u8] {
    unsafe { std::slice::from_raw_parts(slice.as_ptr().cast::<u8>(), std::mem::size_of_val(slice)) }
}

struct Pipeline {
    info: GpuAdapterInfo,
    device: wgpu::Device,
    queue: wgpu::Queue,
    compute: wgpu::ComputePipeline,
    camera_raw_lut: wgpu::ComputePipeline,
    finishing: wgpu::ComputePipeline,
    effects: wgpu::ComputePipeline,
    warp: wgpu::ComputePipeline,
    lens_denoise: wgpu::ComputePipeline,
    max_binding_bytes: u64,
    scratch_size: u64,
    out_buf: Option<wgpu::Buffer>,
    read_buf: Option<wgpu::Buffer>,
}

impl Pipeline {
    async fn compile_pipeline(
        device: &wgpu::Device,
        label: &str,
        desc: wgpu::ShaderModuleDescriptor<'_>,
    ) -> Option<wgpu::ComputePipeline> {
        device.push_error_scope(wgpu::ErrorFilter::Validation);
        let module = device.create_shader_module(desc);
        let pipe = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some(label),
            layout: None,
            module: &module,
            entry_point: "main",
        });
        if let Some(err) = device.pop_error_scope().await {
            eprintln!("GPU shader '{label}' unavailable: {err}");
            return None;
        }
        Some(pipe)
    }

    async fn open() -> Option<Self> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::DX12 | wgpu::Backends::VULKAN,
            ..Default::default()
        });
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                ..Default::default()
            })
            .await?;
        let adapter_meta = adapter.get_info();
        let limits = adapter.limits();
        let (device, queue) = adapter
            .request_device(
                &wgpu::DeviceDescriptor {
                    required_limits: wgpu::Limits {
                        max_storage_buffer_binding_size: limits.max_storage_buffer_binding_size,
                        max_buffer_size: limits.max_buffer_size,
                        ..wgpu::Limits::default()
                    },
                    ..Default::default()
                },
                None,
            )
            .await
            .ok()?;
        let dev_limits = device.limits();
        let max_binding_bytes = dev_limits
            .max_storage_buffer_binding_size
            .min(dev_limits.max_buffer_size as u32) as u64;
        let info = GpuAdapterInfo {
            name: adapter_meta.name,
            backend: format!("{:?}", adapter_meta.backend),
            max_storage_buffer_binding_size: dev_limits.max_storage_buffer_binding_size,
            max_buffer_size: dev_limits.max_buffer_size,
            max_binding_bytes,
        };

        let compute = Self::compile_pipeline(
            &device,
            "Compositor raster layers",
            wgpu::include_wgsl!("composite.wgsl"),
        )
        .await?;
        let camera_raw_lut = Self::compile_pipeline(
            &device,
            "CameraRaw 3D LUT",
            wgpu::include_wgsl!("shaders/camera_raw_lut.wgsl"),
        )
        .await?;
        let finishing = Self::compile_pipeline(
            &device,
            "Finishing & Adjustments",
            wgpu::include_wgsl!("shaders/finishing.wgsl"),
        )
        .await?;
        let effects = Self::compile_pipeline(
            &device,
            "Layer Effects",
            wgpu::include_wgsl!("shaders/effects.wgsl"),
        )
        .await?;
        let warp = Self::compile_pipeline(
            &device,
            "Perspective Warp",
            wgpu::include_wgsl!("shaders/warp.wgsl"),
        )
        .await?;
        let lens_denoise = Self::compile_pipeline(
            &device,
            "Lens, Denoise & Big Brush",
            wgpu::include_wgsl!("shaders/lens_denoise.wgsl"),
        )
        .await?;

        Some(Self {
            info,
            device,
            queue,
            compute,
            camera_raw_lut,
            finishing,
            effects,
            warp,
            lens_denoise,
            max_binding_bytes,
            scratch_size: 0,
            out_buf: None,
            read_buf: None,
        })
    }

    fn ensure_scratch(&mut self, size: u64) -> bool {
        if self.scratch_size >= size && self.out_buf.is_some() && self.read_buf.is_some() {
            return true;
        }
        let d = &self.device;
        d.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        let make = |usage| {
            d.create_buffer(&wgpu::BufferDescriptor {
                label: None,
                size,
                usage,
                mapped_at_creation: false,
            })
        };
        let out = make(wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC);
        let read = make(wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST);
        if pollster::block_on(d.pop_error_scope()).is_some() {
            self.out_buf = None;
            self.read_buf = None;
            self.scratch_size = 0;
            return false;
        }
        self.out_buf = Some(out);
        self.read_buf = Some(read);
        self.scratch_size = size;
        true
    }

    fn readback_scratch(&self, encoder: mut_encoder_tag::Enc, size: u64) -> Option<Vec<u8>> {
        let mut encoder = encoder.0;
        let out = self.out_buf.as_ref()?;
        let read = self.read_buf.as_ref()?;
        encoder.copy_buffer_to_buffer(out, 0, read, 0, size);
        self.queue.submit(Some(encoder.finish()));
        let slice = read.slice(..size);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        self.device.poll(wgpu::Maintain::Wait);
        rx.recv().ok()?.ok()?;
        let result = slice.get_mapped_range().to_vec();
        read.unmap();
        Some(result)
    }

    fn render(&mut self, packed: &[u8], width: u32, height: u32) -> Option<Vec<u8>> {
        let size = u64::from(width) * u64::from(height) * 4;
        if size == 0
            || packed.len() as u64 > self.max_binding_bytes
            || size > self.max_binding_bytes
        {
            return None;
        }
        if !self.ensure_scratch(size) {
            return None;
        }
        let d = &self.device;
        d.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        let input = d.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("Layers"),
            contents: packed,
            usage: wgpu::BufferUsages::STORAGE,
        });
        if pollster::block_on(d.pop_error_scope()).is_some() {
            return None;
        }
        let out = self.out_buf.as_ref()?;
        let group = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &self.compute.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: input.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: out,
                        offset: 0,
                        size: std::num::NonZeroU64::new(size),
                    }),
                },
            ],
        });
        let mut encoder = d.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_pipeline(&self.compute);
            pass.set_bind_group(0, &group, &[]);
            pass.dispatch_workgroups(width.div_ceil(8), height.div_ceil(8), 1);
        }
        self.readback_scratch(mut_encoder_tag::Enc(encoder), size)
    }

    fn run_camera_raw_lut(
        &mut self,
        rgba: &[u8],
        width: u32,
        height: u32,
        lut_rgb: &[[f32; 3]],
    ) -> Option<Vec<u8>> {
        let size = u64::from(width) * u64::from(height) * 4;
        if size == 0 || rgba.len() < size as usize || size > self.max_binding_bytes {
            return None;
        }
        if !self.ensure_scratch(size) {
            return None;
        }
        let lut_vec4: Vec<[f32; 4]> = lut_rgb.iter().map(|c| [c[0], c[1], c[2], 1.0]).collect();
        let params = CameraRawLutUniform {
            width,
            height,
            lut_dim: CAMERA_RAW_LUT_DIM as u32,
            _pad: 0,
        };
        let d = &self.device;
        let u_buf = d.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: None,
            contents: as_bytes(&params),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let src_buf = d.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: None,
            contents: &rgba[..size as usize],
            usage: wgpu::BufferUsages::STORAGE,
        });
        let lut_buf = d.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: None,
            contents: slice_as_bytes(&lut_vec4),
            usage: wgpu::BufferUsages::STORAGE,
        });
        let out = self.out_buf.as_ref()?;
        let group = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &self.camera_raw_lut.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: u_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: src_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: lut_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: out,
                        offset: 0,
                        size: std::num::NonZeroU64::new(size),
                    }),
                },
            ],
        });
        let mut encoder = d.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_pipeline(&self.camera_raw_lut);
            pass.set_bind_group(0, &group, &[]);
            pass.dispatch_workgroups(width.div_ceil(8), height.div_ceil(8), 1);
        }
        self.readback_scratch(mut_encoder_tag::Enc(encoder), size)
    }

    fn run_finishing(&mut self, rgba: &[u8], params: FinishingUniform) -> Option<Vec<u8>> {
        let size = u64::from(params.width) * u64::from(params.height) * 4;
        if size == 0 || rgba.len() < size as usize || size > self.max_binding_bytes {
            return None;
        }
        if !self.ensure_scratch(size) {
            return None;
        }
        let d = &self.device;
        let u_buf = d.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: None,
            contents: as_bytes(&params),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let src_buf = d.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: None,
            contents: &rgba[..size as usize],
            usage: wgpu::BufferUsages::STORAGE,
        });
        let out = self.out_buf.as_ref()?;
        let group = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &self.finishing.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: u_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: src_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: out,
                        offset: 0,
                        size: std::num::NonZeroU64::new(size),
                    }),
                },
            ],
        });
        let mut encoder = d.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_pipeline(&self.finishing);
            pass.set_bind_group(0, &group, &[]);
            pass.dispatch_workgroups(params.width.div_ceil(8), params.height.div_ceil(8), 1);
        }
        self.readback_scratch(mut_encoder_tag::Enc(encoder), size)
    }

    #[allow(clippy::too_many_arguments)]
    fn run_effect(
        &mut self,
        rgba: &[u8],
        width: u32,
        height: u32,
        composite_mode: u32,
        radius: f32,
        opacity: f32,
        offset: [f32; 2],
        color: [f32; 3],
    ) -> Option<Vec<u8>> {
        let size = u64::from(width) * u64::from(height) * 4;
        if size == 0 || rgba.len() < size as usize || size > self.max_binding_bytes {
            return None;
        }
        if !self.ensure_scratch(size) {
            return None;
        }
        let sigma = (radius / 2.0).max(0.5);
        let k_radius = ((sigma * 3.0).ceil() as u32).clamp(1, 64);
        let d = &self.device;
        let src_buf = d.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: None,
            contents: &rgba[..size as usize],
            usage: wgpu::BufferUsages::STORAGE,
        });
        let aux_a = d.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size,
            usage: wgpu::BufferUsages::STORAGE,
            mapped_at_creation: false,
        });
        let aux_b = d.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size,
            usage: wgpu::BufferUsages::STORAGE,
            mapped_at_creation: false,
        });
        let out = self.out_buf.as_ref()?;
        let layout = self.effects.get_bind_group_layout(0);
        let make_u = |pass_mode: u32| {
            let p = EffectsUniform {
                width,
                height,
                pass_mode,
                radius: k_radius,
                sigma,
                opacity,
                offset_x: offset[0],
                offset_y: offset[1],
                color_r: color[0],
                color_g: color[1],
                color_b: color[2],
                _pad: 0.0,
            };
            d.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: None,
                contents: as_bytes(&p),
                usage: wgpu::BufferUsages::UNIFORM,
            })
        };

        let u0 = make_u(0);
        let u1 = make_u(1);
        let u2 = make_u(composite_mode);

        let bg0 = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: u0.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: src_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: aux_b.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: out,
                        offset: 0,
                        size: std::num::NonZeroU64::new(size),
                    }),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: aux_a.as_entire_binding(),
                },
            ],
        });
        let bg1 = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: u1.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: src_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: aux_a.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: out,
                        offset: 0,
                        size: std::num::NonZeroU64::new(size),
                    }),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: aux_b.as_entire_binding(),
                },
            ],
        });
        let bg2 = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: u2.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: src_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: aux_b.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: out,
                        offset: 0,
                        size: std::num::NonZeroU64::new(size),
                    }),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: aux_a.as_entire_binding(),
                },
            ],
        });

        let gx = width.div_ceil(8);
        let gy = height.div_ceil(8);
        let mut encoder = d.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_pipeline(&self.effects);
            pass.set_bind_group(0, &bg0, &[]);
            pass.dispatch_workgroups(gx, gy, 1);
            pass.set_bind_group(0, &bg1, &[]);
            pass.dispatch_workgroups(gx, gy, 1);
            pass.set_bind_group(0, &bg2, &[]);
            pass.dispatch_workgroups(gx, gy, 1);
        }
        self.readback_scratch(mut_encoder_tag::Enc(encoder), size)
    }

    fn run_warp(
        &mut self,
        rgba: &[u8],
        src_w: u32,
        src_h: u32,
        corners: [Point; 4],
        dst_w: u32,
        dst_h: u32,
    ) -> Option<Vec<u8>> {
        let src_size = u64::from(src_w) * u64::from(src_h) * 4;
        let dst_size = u64::from(dst_w) * u64::from(dst_h) * 4;
        if src_size == 0
            || dst_size == 0
            || rgba.len() < src_size as usize
            || src_size > self.max_binding_bytes
            || dst_size > self.max_binding_bytes
            || !DistortWarp::is_usable(corners)
        {
            return None;
        }
        if !self.ensure_scratch(dst_size) {
            return None;
        }
        let h = Homography::from_unit_square(corners);
        let params = WarpUniform {
            src_w,
            src_h,
            dst_w,
            dst_h,
            h_a: h.a as f32,
            h_b: h.b as f32,
            h_x0: h.x0 as f32,
            h_d: h.d as f32,
            h_e: h.e as f32,
            h_y0: h.y0 as f32,
            h_g: h.g as f32,
            h_h: h.h as f32,
        };
        let d = &self.device;
        let u_buf = d.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: None,
            contents: as_bytes(&params),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let src_buf = d.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: None,
            contents: &rgba[..src_size as usize],
            usage: wgpu::BufferUsages::STORAGE,
        });
        let out = self.out_buf.as_ref()?;
        let group = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &self.warp.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: u_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: src_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: out,
                        offset: 0,
                        size: std::num::NonZeroU64::new(dst_size),
                    }),
                },
            ],
        });
        let mut encoder = d.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_pipeline(&self.warp);
            pass.set_bind_group(0, &group, &[]);
            pass.dispatch_workgroups(dst_w.div_ceil(8), dst_h.div_ceil(8), 1);
        }
        self.readback_scratch(mut_encoder_tag::Enc(encoder), dst_size)
    }

    fn run_lens_denoise(
        &mut self,
        rgba: &[u8],
        params: LensUniform,
        depth_map: Option<&[u8]>,
    ) -> Option<Vec<u8>> {
        let size = u64::from(params.width) * u64::from(params.height) * 4;
        if size == 0 || rgba.len() < size as usize || size > self.max_binding_bytes {
            return None;
        }
        if !self.ensure_scratch(size) {
            return None;
        }
        let d = &self.device;
        let u_buf = d.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: None,
            contents: as_bytes(&params),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let src_buf = d.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: None,
            contents: &rgba[..size as usize],
            usage: wgpu::BufferUsages::STORAGE,
        });
        // Pad depth bytes to u32 alignment (or 4 zero bytes dummy if None)
        let depth_padded: Vec<u8> = match depth_map {
            Some(dm) if dm.len() >= (params.width as usize * params.height as usize) => {
                let mut v = dm[..params.width as usize * params.height as usize].to_vec();
                while !v.len().is_multiple_of(4) {
                    v.push(0);
                }
                v
            }
            _ => vec![0u8; 4],
        };
        let depth_buf = d.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: None,
            contents: &depth_padded,
            usage: wgpu::BufferUsages::STORAGE,
        });
        let out = self.out_buf.as_ref()?;
        let group = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &self.lens_denoise.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: u_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: src_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: depth_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: out,
                        offset: 0,
                        size: std::num::NonZeroU64::new(size),
                    }),
                },
            ],
        });
        let mut encoder = d.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_pipeline(&self.lens_denoise);
            pass.set_bind_group(0, &group, &[]);
            pass.dispatch_workgroups(params.width.div_ceil(8), params.height.div_ceil(8), 1);
        }
        self.readback_scratch(mut_encoder_tag::Enc(encoder), size)
    }
}

mod mut_encoder_tag {
    pub(super) struct Enc(pub(super) wgpu::CommandEncoder);
}

fn pipeline() -> Option<&'static Mutex<Pipeline>> {
    static DEVICE: OnceLock<Option<Mutex<Pipeline>>> = OnceLock::new();
    DEVICE
        .get_or_init(|| pollster::block_on(Pipeline::open()).map(Mutex::new))
        .as_ref()
}

pub fn adapter_info() -> Option<GpuAdapterInfo> {
    pipeline()?.lock().ok().map(|p| p.info.clone())
}

pub(crate) fn max_binding_bytes() -> Option<u64> {
    pipeline()?.lock().ok().map(|p| p.max_binding_bytes)
}

pub(crate) fn render(data: &[u8], width: u32, height: u32) -> Option<Vec<u8>> {
    pipeline()?.lock().ok()?.render(data, width, height)
}

/// GPU-accelerated 33³ 3D LUT Camera Raw pass (Basic + HSL + Grading + Calibration).
pub fn gpu_apply_camera_raw_lut(
    rgba: &[u8],
    width: u32,
    height: u32,
    settings: &CameraRawSettings,
) -> Option<Vec<u8>> {
    let lut = build_camera_raw_lut(settings);
    pipeline()?
        .lock()
        .ok()?
        .run_camera_raw_lut(rgba, width, height, &lut)
}

#[allow(clippy::too_many_arguments)]
pub fn gpu_apply_levels(
    rgba: &[u8],
    width: u32,
    height: u32,
    black: f32,
    gamma: f32,
    white: f32,
    out_black: f32,
    out_white: f32,
) -> Option<Vec<u8>> {
    let params = FinishingUniform {
        width,
        height,
        mode: 0,
        flags: 0,
        p0: black / 255.0,
        p1: 1.0 / gamma.max(0.01),
        p2: white / 255.0,
        p3: out_black / 255.0,
        p4: (out_white - out_black) / 255.0,
        p5: 0.0,
        _pad0: 0.0,
        _pad1: 0.0,
    };
    pipeline()?.lock().ok()?.run_finishing(rgba, params)
}

pub fn gpu_apply_exposure(
    rgba: &[u8],
    width: u32,
    height: u32,
    exposure: f32,
    offset: f32,
    gamma: f32,
) -> Option<Vec<u8>> {
    let params = FinishingUniform {
        width,
        height,
        mode: 1,
        flags: 0,
        p0: 2.0f32.powf(exposure),
        p1: offset,
        p2: 1.0 / gamma.max(0.01),
        p3: 0.0,
        p4: 0.0,
        p5: 0.0,
        _pad0: 0.0,
        _pad1: 0.0,
    };
    pipeline()?.lock().ok()?.run_finishing(rgba, params)
}

pub fn gpu_apply_vignette(
    rgba: &[u8],
    width: u32,
    height: u32,
    amount: f32,
    radius: f32,
    roundness: f32,
) -> Option<Vec<u8>> {
    let params = FinishingUniform {
        width,
        height,
        mode: 2,
        flags: 0,
        p0: amount,
        p1: radius,
        p2: roundness,
        p3: 0.0,
        p4: 0.0,
        p5: 0.0,
        _pad0: 0.0,
        _pad1: 0.0,
    };
    pipeline()?.lock().ok()?.run_finishing(rgba, params)
}

pub fn gpu_apply_sharpen(rgba: &[u8], width: u32, height: u32, amount: f32) -> Option<Vec<u8>> {
    let params = FinishingUniform {
        width,
        height,
        mode: 3,
        flags: 0,
        p0: amount,
        p1: 0.0,
        p2: 0.0,
        p3: 0.0,
        p4: 0.0,
        p5: 0.0,
        _pad0: 0.0,
        _pad1: 0.0,
    };
    pipeline()?.lock().ok()?.run_finishing(rgba, params)
}

pub fn gpu_apply_bloom_glow(
    rgba: &[u8],
    width: u32,
    height: u32,
    threshold: f32,
    intensity: f32,
) -> Option<Vec<u8>> {
    let params = FinishingUniform {
        width,
        height,
        mode: 4,
        flags: 0,
        p0: threshold.clamp(0.0, 0.99),
        p1: intensity.max(0.0),
        p2: 0.0,
        p3: 0.0,
        p4: 0.0,
        p5: 0.0,
        _pad0: 0.0,
        _pad1: 0.0,
    };
    pipeline()?.lock().ok()?.run_finishing(rgba, params)
}

#[allow(clippy::too_many_arguments)]
pub fn gpu_apply_scanlines(
    rgba: &[u8],
    width: u32,
    height: u32,
    spacing: f32,
    line_width: f32,
    intensity: f32,
    horizontal: bool,
    glow: f32,
    black_level: f32,
) -> Option<Vec<u8>> {
    let params = FinishingUniform {
        width,
        height,
        mode: 5,
        flags: u32::from(horizontal),
        p0: spacing,
        p1: line_width,
        p2: intensity,
        p3: glow,
        p4: black_level,
        p5: 0.0,
        _pad0: 0.0,
        _pad1: 0.0,
    };
    pipeline()?.lock().ok()?.run_finishing(rgba, params)
}

pub fn gpu_apply_outer_glow(
    rgba: &[u8],
    width: u32,
    height: u32,
    size: f32,
    opacity: f32,
    color: [f32; 3],
) -> Option<Vec<u8>> {
    pipeline()?
        .lock()
        .ok()?
        .run_effect(rgba, width, height, 2, size, opacity, [0.0, 0.0], color)
}

pub fn gpu_apply_inner_glow(
    rgba: &[u8],
    width: u32,
    height: u32,
    size: f32,
    opacity: f32,
    color: [f32; 3],
) -> Option<Vec<u8>> {
    pipeline()?
        .lock()
        .ok()?
        .run_effect(rgba, width, height, 3, size, opacity, [0.0, 0.0], color)
}

#[allow(clippy::too_many_arguments)]
pub fn gpu_apply_drop_shadow(
    rgba: &[u8],
    width: u32,
    height: u32,
    blur: f32,
    opacity: f32,
    offset_x: f32,
    offset_y: f32,
    color: [f32; 3],
) -> Option<Vec<u8>> {
    pipeline()?.lock().ok()?.run_effect(
        rgba,
        width,
        height,
        4,
        blur,
        opacity,
        [offset_x, offset_y],
        color,
    )
}

pub fn gpu_perspective_crop_rgba(
    rgba: &[u8],
    src_w: u32,
    src_h: u32,
    corners: [Point; 4],
    dst_w: u32,
    dst_h: u32,
) -> Option<Vec<u8>> {
    pipeline()?
        .lock()
        .ok()?
        .run_warp(rgba, src_w, src_h, corners, dst_w, dst_h)
}

pub fn gpu_apply_volumetric_light(
    rgba: &[u8],
    width: u32,
    height: u32,
    settings: &VolumetricLightSettings,
    depth_map: Option<&[u8]>,
) -> Option<Vec<u8>> {
    let params = LensUniform {
        width,
        height,
        mode: 0,
        samples: settings.samples.clamp(8, 96),
        p0: settings.light_x * (width.saturating_sub(1)) as f32,
        p1: settings.light_y * (height.saturating_sub(1)) as f32,
        p2: settings.density.clamp(0.1, 1.5),
        p3: settings.decay.clamp(0.8, 0.995),
        p4: settings.exposure.clamp(0.0, 3.0),
        p5: settings.threshold.clamp(0.0, 0.98),
        p6: if depth_map.is_some() {
            settings.depth_fog.clamp(0.0, 1.0)
        } else {
            0.0
        },
        p7: 0.0,
    };
    pipeline()?
        .lock()
        .ok()?
        .run_lens_denoise(rgba, params, depth_map)
}

pub fn gpu_apply_reduce_noise(
    rgba: &[u8],
    width: u32,
    height: u32,
    strength: f32,
    sigma_range: f32,
    radius: u32,
) -> Option<Vec<u8>> {
    let params = LensUniform {
        width,
        height,
        mode: 1,
        samples: radius.clamp(1, 6),
        p0: strength.clamp(0.0, 1.0),
        p1: sigma_range.clamp(0.02, 1.0),
        p2: 0.0,
        p3: 0.0,
        p4: 0.0,
        p5: 0.0,
        p6: 0.0,
        p7: 0.0,
    };
    pipeline()?
        .lock()
        .ok()?
        .run_lens_denoise(rgba, params, None)
}

#[allow(clippy::too_many_arguments)]
pub fn gpu_apply_dispersion(
    rgba: &[u8],
    width: u32,
    height: u32,
    dx: f32,
    dy: f32,
    radial: bool,
    cx: f32,
    cy: f32,
) -> Option<Vec<u8>> {
    let params = LensUniform {
        width,
        height,
        mode: 2,
        samples: 1,
        p0: dx,
        p1: dy,
        p2: if radial { 1.0 } else { 0.0 },
        p3: cx,
        p4: cy,
        p5: 0.0,
        p6: 0.0,
        p7: 0.0,
    };
    pipeline()?
        .lock()
        .ok()?
        .run_lens_denoise(rgba, params, None)
}

pub fn gpu_apply_bokeh(
    rgba: &[u8],
    width: u32,
    height: u32,
    radius: u32,
    highlight_boost: f32,
) -> Option<Vec<u8>> {
    let params = LensUniform {
        width,
        height,
        mode: 3,
        samples: radius.clamp(1, 10),
        p0: radius as f32,
        p1: highlight_boost,
        p2: 0.0,
        p3: 0.0,
        p4: 0.0,
        p5: 0.0,
        p6: 0.0,
        p7: 0.0,
    };
    pipeline()?
        .lock()
        .ok()?
        .run_lens_denoise(rgba, params, None)
}

#[allow(clippy::too_many_arguments)]
pub fn gpu_apply_brush_dab(
    rgba: &[u8],
    width: u32,
    height: u32,
    cx: f32,
    cy: f32,
    radius: f32,
    hardness: f32,
    opacity: f32,
    color: [f32; 3],
) -> Option<Vec<u8>> {
    let params = LensUniform {
        width,
        height,
        mode: 4,
        samples: 1,
        p0: cx,
        p1: cy,
        p2: radius.max(0.5),
        p3: hardness.clamp(0.0, 1.0),
        p4: opacity.clamp(0.0, 1.0),
        p5: color[0],
        p6: color[1],
        p7: color[2],
    };
    pipeline()?
        .lock()
        .ok()?
        .run_lens_denoise(rgba, params, None)
}
