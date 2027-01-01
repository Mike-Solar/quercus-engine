//! Device-local composition resources. Bindings never escape this backend.
use super::GpuContext;
use crate::{PixelFormat, texture::Texture};
use std::sync::Arc;
use wgpu::{BufferUsages as Usage, util::DeviceExt};
#[derive(Clone, Debug)]
pub struct Buffer(wgpu::Buffer);
pub struct Compute {
	ctx: Arc<GpuContext>,
	device: Arc<wgpu::Device>,
	queue: Arc<wgpu::Queue>,
	pipeline: wgpu::ComputePipeline,
	dummy: Buffer,
	pack: wgpu::ComputePipeline,
	unpack: wgpu::ComputePipeline,
}
impl Compute {
	pub fn max_workgroups(&self) -> u32 {
		self.device.limits().max_compute_workgroups_per_dimension
	}
	pub fn new(ctx: Arc<GpuContext>, composite: &str, bridge: &str) -> Option<Self> {
		if ctx.device_lost() || !ctx.is_gpu() || ctx.is_software_adapter() {
			return None;
		}
		let (device, queue) = ctx.device_queue();
		let limits = device.limits();
		if limits.max_storage_textures_per_shader_stage < 1
			|| limits.max_storage_buffers_per_shader_stage < 3
			|| limits.max_compute_invocations_per_workgroup < 64
			|| limits.max_storage_buffer_binding_size < 64 * 1024 * 1024
		{
			return None;
		}
		let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
			label: Some("composite"),
			source: wgpu::ShaderSource::Wgsl(composite.into()),
		});
		let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
			label: Some("Quercus composition"),
			layout: None,
			module: &shader,
			entry_point: Some("main"),
			compilation_options: Default::default(),
			cache: None,
		});
		let dummy = Buffer(
			device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
				label: None,
				contents: &[0; 16],
				usage: Usage::STORAGE,
			}),
		);
		let bridge = device.create_shader_module(wgpu::ShaderModuleDescriptor {
			label: Some("bridge"),
			source: wgpu::ShaderSource::Wgsl(bridge.into()),
		});
		let compile = |entry| {
			device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
				label: Some("Composition texture conversion"),
				layout: None,
				module: &bridge,
				entry_point: Some(entry),
				compilation_options: Default::default(),
				cache: None,
			})
		};
		Some(Self {
			pack: compile("pack"),
			unpack: compile("unpack"),
			ctx,
			device,
			queue,
			pipeline,
			dummy,
		})
	}
	// The public RGBA8 byte count is also the number of float channels.
	pub fn canvas(&self, channels: usize) -> Result<Buffer, &'static str> {
		let size = self.check_size(channels)?;
		Ok(Buffer(self.device.create_buffer(&wgpu::BufferDescriptor {
			label: Some("composition ACEScg canvas"),
			size,
			usage: Usage::STORAGE | Usage::COPY_SRC,
			mapped_at_creation: false,
		})))
	}
	pub fn check_size(&self, channels: usize) -> Result<u64, &'static str> {
		let bytes = channels as u64 * 4;
		let limits = self.device.limits();
		if bytes > limits.max_storage_buffer_binding_size as u64 || bytes > limits.max_buffer_size {
			return Err("composition exceeds float storage binding limit");
		}
		Ok(bytes)
	}

	pub fn upload(&self, contents: &[u8]) -> Buffer {
		Buffer(
			self.device
				.create_buffer_init(&wgpu::util::BufferInitDescriptor {
					label: Some("composition source"),
					contents,
					usage: Usage::STORAGE,
				}),
		)
	}
	pub fn dispatch(
		&self,
		src: &Buffer,
		dst: &Buffer,
		previous: Option<&Buffer>,
		bytes: &[u8],
		canvas: [u32; 2],
	) {
		let upload = |contents: &[u8], usage| {
			self.device
				.create_buffer_init(&wgpu::util::BufferInitDescriptor {
					label: None,
					contents,
					usage,
				})
		};
		let params = upload(bytes, Usage::UNIFORM);
		let entries: Vec<_> = [&src.0, &dst.0, &previous.unwrap_or(&self.dummy).0, &params]
			.into_iter()
			.enumerate()
			.map(|(i, b)| wgpu::BindGroupEntry {
				binding: i as u32,
				resource: b.as_entire_binding(),
			})
			.collect();
		let group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
			label: None,
			layout: &self.pipeline.get_bind_group_layout(0),
			entries: &entries,
		});
		let mut encoder = self.device.create_command_encoder(&Default::default());
		{
			let mut pass = encoder.begin_compute_pass(&Default::default());
			pass.set_pipeline(&self.pipeline);
			pass.set_bind_group(0, &group, &[]);
			pass.dispatch_workgroups(canvas[0].div_ceil(8), canvas[1].div_ceil(8), 1);
		}
		self.queue.submit([encoder.finish()]);
	}
	pub fn convert(&self, buf: &Buffer, token: u64, pack: bool) -> Result<(), &'static str> {
		let tex = self
			.ctx
			.texture_handle(token)
			.ok_or("missing GPU texture")?;
		let view = tex.create_view(&Default::default());
		let pipeline = if pack { &self.pack } else { &self.unpack };
		let group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
			label: None,
			layout: &pipeline.get_bind_group_layout(0),
			entries: &[
				wgpu::BindGroupEntry {
					binding: 0,
					resource: buf.0.as_entire_binding(),
				},
				wgpu::BindGroupEntry {
					binding: if pack { 1 } else { 2 },
					resource: wgpu::BindingResource::TextureView(&view),
				},
			],
		});
		let mut encoder = self.device.create_command_encoder(&Default::default());
		{
			let mut pass = encoder.begin_compute_pass(&Default::default());
			pass.set_pipeline(pipeline);
			pass.set_bind_group(0, &group, &[]);
			pass.dispatch_workgroups(tex.width().div_ceil(8), tex.height().div_ceil(8), 1);
		}
		self.queue.submit([encoder.finish()]);
		Ok(())
	}
	pub fn unpack(&self, buf: &Buffer, [w, h]: [u32; 2]) -> Result<Texture, &'static str> {
		use wgpu::TextureUsages as U;
		if w.max(h) > self.device.limits().max_texture_dimension_2d {
			return Err("GPU texture too large");
		}
		let id = self
			.ctx
			.create_texture_format(
				w as i32,
				h as i32,
				1,
				wgpu::TextureFormat::Rgba32Float,
				U::STORAGE_BINDING | U::TEXTURE_BINDING | U::COPY_SRC,
			)
			.map_err(|_| "GPU unpack allocation")?;
		let out = Texture::gpu(self.ctx.clone(), id, w as i32, h as i32, PixelFormat::F32);
		self.convert(buf, id, false)?;
		Ok(out)
	}
}
