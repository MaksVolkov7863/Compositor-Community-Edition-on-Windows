//! Reusable wgpu compute pipeline with buffer caching and dynamic storage-limit
//! reporting so the raster compositor can slice 8K+ frames into GPU bands.
//! Falls back cleanly to the Rayon CPU compositor when unavailable or OOM.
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

struct Pipeline {
    info: GpuAdapterInfo,
    device: wgpu::Device,
    queue: wgpu::Queue,
    compute: wgpu::ComputePipeline,
    max_binding_bytes: u64,
    scratch_size: u64,
    out_buf: Option<wgpu::Buffer>,
    read_buf: Option<wgpu::Buffer>,
}

impl Pipeline {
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
        device.push_error_scope(wgpu::ErrorFilter::Validation);
        let shader = device.create_shader_module(wgpu::include_wgsl!("composite.wgsl"));
        let compute = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("Compositor raster layers"),
            layout: None,
            module: &shader,
            entry_point: "main",
        });
        if let Some(error) = device.pop_error_scope().await {
            eprintln!("GPU shader unavailable: {error}");
            return None;
        }
        Some(Self {
            info,
            device,
            queue,
            compute,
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
        let read = self.read_buf.as_ref()?;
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
        encoder.copy_buffer_to_buffer(out, 0, read, 0, size);
        self.queue.submit(Some(encoder.finish()));
        let slice = read.slice(..size);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        d.poll(wgpu::Maintain::Wait);
        rx.recv().ok()?.ok()?;
        let result = slice.get_mapped_range().to_vec();
        read.unmap();
        Some(result)
    }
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
