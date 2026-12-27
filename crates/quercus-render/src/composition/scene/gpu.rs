//! Compute compositor on the engine's shared device.
use super::{raster::Image, Blend, Matrix, Matte};
use quercus_core::backend::GpuContext;
use std::sync::Arc;
use wgpu::{util::DeviceExt, Buffer, BufferUsages as Usage};

pub(in crate::composition) struct Gpu {
	ctx: Arc<GpuContext>,
	device: Arc<wgpu::Device>,
	queue: Arc<wgpu::Queue>,
	pipeline: wgpu::ComputePipeline,
	dummy: Buffer,
}
impl Gpu {
	pub(in crate::composition) fn new() -> Option<Self> {
		let ctx = GpuContext::shared()?;
		if ctx.device_lost() || !ctx.is_gpu() {
			return None;
		}
		let (device, queue) = ctx.device_queue();
		let limits = device.limits();
		if limits.max_storage_buffers_per_shader_stage < 3
			|| limits.max_compute_invocations_per_workgroup < 64
			|| limits.max_storage_buffer_binding_size < 64 * 1024 * 1024
		{
			return None;
		}
		let shader = device.create_shader_module(wgpu::include_wgsl!("composite.wgsl"));
		let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
			label: Some("Quercus composition"),
			layout: None,
			module: &shader,
			entry_point: Some("main"),
			compilation_options: Default::default(),
			cache: None,
		});
		let dummy = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
			label: None,
			contents: &[0; 4],
			usage: Usage::STORAGE,
		});
		Some(Self {
			ctx,
			device,
			queue,
			pipeline,
			dummy,
		})
	}
	pub(in crate::composition) fn name(&self) -> String {
		self.ctx.adapter_name().unwrap_or_else(|| "host GPU".into())
	}
	pub(super) fn canvas(&self, len: usize) -> Buffer {
		self.device.create_buffer(&wgpu::BufferDescriptor {
			label: Some("composition canvas"),
			size: len as u64,
			usage: Usage::STORAGE | Usage::COPY_SRC,
			mapped_at_creation: false,
		})
	}
	#[allow(clippy::too_many_arguments)]
	pub(super) fn draw(
		&self,
		dst: &Buffer,
		previous: Option<&Buffer>,
		canvas: [u32; 2],
		size: [u32; 2],
		image: &Image<'_>,
		matrix: Matrix,
		opacity: f64,
		color: [f32; 2],
		blend: Blend,
		matte: Option<Matte>,
	) -> Result<(), &'static str> {
		let [[a, b, c], [d, e, f]] = matrix;
		let det = a * e - b * d;
		if det == 0. {
			return Ok(());
		}
		let inv = [
			e / det,
			-b / det,
			(b * f - e * c) / det,
			opacity,
			-d / det,
			a / det,
			(d * c - a * f) / det,
			color[0] as f64,
		];
		if !det.is_finite()
			|| inv.iter().any(|v| !(*v as f32).is_finite())
			|| canvas
				.iter()
				.any(|n| n.div_ceil(8) > self.device.limits().max_compute_workgroups_per_dimension)
		{
			return Err("unsupported GPU transform or extent");
		}
		let blend = match blend {
			Blend::Normal => 0,
			Blend::Multiply => 1,
			Blend::Screen => 2,
			Blend::Add => 3,
		};
		let matte = match matte {
			None => 0,
			Some(Matte::Alpha) => 1,
			Some(Matte::InvertedAlpha) => 2,
			Some(Matte::Luma) => 3,
			Some(Matte::InvertedLuma) => 4,
		};
		let pixels: &[u8] = match image {
			Image::Solid(c) => c,
			Image::Pixels(p) => p,
			Image::Nested(p) => p,
			Image::Shared(p) => p,
		};
		let bytes: Vec<u8> = canvas
			.into_iter()
			.chain(size)
			.chain(inv.map(|v| (v as f32).to_bits()))
			.chain([
				u32::from(matches!(image, Image::Solid(_))),
				blend,
				matte,
				color[1].to_bits(),
			])
			.flat_map(u32::to_le_bytes)
			.collect();
		let upload = |contents: &[u8], usage| {
			self.device
				.create_buffer_init(&wgpu::util::BufferInitDescriptor {
					label: None,
					contents,
					usage,
				})
		};
		let src = upload(pixels, Usage::STORAGE);
		let params = upload(&bytes, Usage::UNIFORM);
		let entries: Vec<_> = [&src, dst, previous.unwrap_or(&self.dummy), &params]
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
		Ok(())
	}
	pub(super) fn read(&self, buf: &Buffer) -> Result<Vec<u8>, &'static str> {
		let out = self.device.create_buffer(&wgpu::BufferDescriptor {
			label: Some("composition readback"),
			size: buf.size(),
			usage: Usage::MAP_READ | Usage::COPY_DST,
			mapped_at_creation: false,
		});
		let mut encoder = self.device.create_command_encoder(&Default::default());
		encoder.copy_buffer_to_buffer(buf, 0, &out, 0, buf.size());
		self.queue.submit([encoder.finish()]);
		let (tx, rx) = std::sync::mpsc::channel();
		out.slice(..).map_async(wgpu::MapMode::Read, move |r| {
			let _ = tx.send(r);
		});
		if !self.ctx.wait_idle_for(std::time::Duration::from_secs(10))
			|| !matches!(rx.try_recv(), Ok(Ok(())))
		{
			return Err("GPU readback failed");
		}
		let result = out.slice(..).get_mapped_range().to_vec();
		out.unmap();
		Ok(result)
	}
}
