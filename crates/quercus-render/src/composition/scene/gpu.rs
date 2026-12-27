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
	pack: wgpu::ComputePipeline,
	unpack: wgpu::ComputePipeline,
	#[cfg(test)]
	pub(in crate::composition) reads: std::sync::atomic::AtomicUsize,
}
impl Gpu {
	pub(in crate::composition) fn new() -> Option<Self> {
		let ctx = GpuContext::shared()?;
		if ctx.device_lost() || !ctx.is_gpu() {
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
		let bridge = device.create_shader_module(wgpu::include_wgsl!("bridge.wgsl"));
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
			#[cfg(test)]
			reads: Default::default(),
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
	// Apply layer-space color and path coverage with the same compositing
	// pass used for a track matte. Only the coverage map crosses the bus.
	pub(super) fn layer(
		&self,
		image: &Image,
		size: [u32; 2],
		color: [f32; 2],
		mask: Option<(&[u8], bool)>,
	) -> Result<Buffer, &'static str> {
		let dst = self.canvas(super::bytes(size)?);
		let coverage = mask.map(|(pixels, _)| {
			self.device
				.create_buffer_init(&wgpu::util::BufferInitDescriptor {
					label: Some("vector coverage"),
					contents: pixels,
					usage: Usage::STORAGE,
				})
		});
		self.draw(
			&dst,
			coverage.as_ref(),
			size,
			size,
			image,
			[[1., 0., 0.], [0., 1., 0.]],
			1.,
			color,
			Blend::Normal,
			mask.map(|(_, invert)| {
				if invert {
					Matte::InvertedAlpha
				} else {
					Matte::Alpha
				}
			}),
		)?;
		Ok(dst)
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
			Image::Device(_) => &[],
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
		let uploaded;
		let src = if let Image::Device(b) = image {
			b
		} else {
			uploaded = upload(pixels, Usage::STORAGE);
			&uploaded
		};
		let params = upload(&bytes, Usage::UNIFORM);
		let entries: Vec<_> = [src, dst, previous.unwrap_or(&self.dummy), &params]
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
		#[cfg(test)]
		self.reads
			.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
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

use quercus_core::{texture::Texture, PixelFormat};
impl Gpu {
	fn convert(&self, buf: &Buffer, token: u64, pack: bool) -> Result<(), &'static str> {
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
					resource: buf.as_entire_binding(),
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
	pub(super) fn unpack(&self, buf: &Buffer, [w, h]: [u32; 2]) -> Result<Texture, &'static str> {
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
	pub(super) fn pack(&self, tex: &Texture, working: bool) -> Result<Buffer, &'static str> {
		use quercus_core::{
			backend::{PackParams, PACK_TRANSFER_SRGB},
			colormath::{rgb_to_rgb_matrix, OutputColorSpec, PRIMARIES_AP1},
		};
		use wgpu::TextureUsages as U;
		let Texture::Gpu {
			token,
			width,
			height,
			..
		} = tex
		else {
			return Err("expected GPU texture");
		};
		let buf = self.canvas((*width as usize) * (*height as usize) * 4);
		if working {
			let id = self
				.ctx
				.create_texture_format(
					*width,
					*height,
					1,
					wgpu::TextureFormat::Rgba8Unorm,
					U::RENDER_ATTACHMENT | U::TEXTURE_BINDING,
				)
				.map_err(|_| "GPU pack allocation")?;
			let result = self
				.ctx
				.pack_output(
					*token,
					id,
					&PackParams {
						matrix: rgb_to_rgb_matrix(
							PRIMARIES_AP1,
							OutputColorSpec::default().gamut.primaries(),
						),
						transfer: PACK_TRANSFER_SRGB,
					},
				)
				.map_err(|_| "GPU color transform")
				.and_then(|_| self.convert(&buf, id, true));
			self.ctx.destroy_texture(id);
			result?;
		} else {
			self.convert(&buf, *token, true)?
		}
		Ok(buf)
	}
}
