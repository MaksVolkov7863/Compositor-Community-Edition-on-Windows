//! Reusable compute pipeline. Pixels and descriptors share one storage buffer.
//! Use the CPU compositor if the adapter cannot fit the frame.
use std::sync::{Mutex, OnceLock};
use wgpu::util::DeviceExt;

struct Pipeline {
    device: wgpu::Device,
    queue: wgpu::Queue,
    compute: wgpu::ComputePipeline,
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
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor::default(), None)
            .await
            .ok()?;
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
            device,
            queue,
            compute,
        })
    }

    fn render(&self, packed: &[u8], width: u32, height: u32) -> Option<Vec<u8>> {
        let size = u64::from(width) * u64::from(height) * 4;
        let limit = self.device.limits().max_storage_buffer_binding_size as u64;
        if packed.len() as u64 > limit || size > limit {
            return None;
        }
        let d = &self.device;
        d.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        let input = d.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("Layers"),
            contents: packed,
            usage: wgpu::BufferUsages::STORAGE,
        });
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
            return None;
        }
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
                    resource: out.as_entire_binding(),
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
        encoder.copy_buffer_to_buffer(&out, 0, &read, 0, size);
        self.queue.submit(Some(encoder.finish()));
        let slice = read.slice(..);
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

pub(crate) fn render(data: &[u8], width: u32, height: u32) -> Option<Vec<u8>> {
    static DEVICE: OnceLock<Option<Mutex<Pipeline>>> = OnceLock::new();
    DEVICE
        .get_or_init(|| pollster::block_on(Pipeline::open()).map(Mutex::new))
        .as_ref()?
        .lock()
        .ok()?
        .render(data, width, height)
}
