// Quercus Video Editor - Non-Linear Video Editor
// Copyright (C) 2026 Quercus Team
//
// This program is free software: you can redistribute it and/or modify
// it under the terms of the GNU General Public License as published by
// the Free Software Foundation, either version 3 of the License, or
// (at your option) any later version.
//
// This program is distributed in the hope that it will be useful,
// but WITHOUT ANY WARRANTY; without even the implied warranty of
// MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
// GNU General Public License for more details.
//
// You should have received a copy of the GNU General Public License
// along with this program.  If not, see <http://www.gnu.org/licenses/>.

//! Progressive straight-alpha RGBA16 sequence. Serialize writes in delivery
//! order, numbering from zero even for a ranged export.
use super::*;
use crate::error::{Error, Result};
use std::{
	fs::File,
	path::{Path, PathBuf},
};

pub(super) struct Sequence {
	params: EncodingParams,
	next: Mutex<Option<u64>>,
}

fn failed(e: impl std::fmt::Display) -> Error {
	Error::Failed(e.to_string())
}
fn numbered(path: &str, index: u64) -> Result<PathBuf> {
	let path = Path::new(path);
	if !path
		.extension()
		.is_some_and(|s| s.eq_ignore_ascii_case("png"))
	{
		return Err(failed("expected .png extension"));
	}
	let stem = path
		.file_stem()
		.and_then(|s| s.to_str())
		.ok_or(Error::Invalid)?;
	let mut markers = stem
		.match_indices('[')
		.filter_map(|(i, _)| placeholder_range(stem.as_bytes(), i));
	let name = if let Some((start, end)) = markers.next() {
		if markers.next().is_some() {
			return Err(failed("use one [#####] in the filename"));
		}
		let width = end - start - 2;
		format!("{}{:0width$}{}.png", &stem[..start], index, &stem[end..])
	} else {
		format!("{stem}_{index:05}.png")
	};
	Ok(path.with_file_name(name))
}

impl Sequence {
	pub(super) fn new(params: EncodingParams) -> Self {
		Self {
			params,
			next: Mutex::new(None),
		}
	}
}
impl Encoder for Sequence {
	fn id(&self) -> String {
		"png".into()
	}
	fn supports_video(&self) -> bool {
		true
	}
	fn supports_image_sequences(&self) -> bool {
		true
	}
	fn configure(&self, _: &EncodingParams) -> Result<()> {
		Err(Error::Invalid)
	}
	fn filename(&self) -> String {
		let b = &self.params.filename;
		std::str::from_utf8(&b[..b.iter().position(|c| *c == 0).unwrap_or(b.len())])
			.unwrap_or_default()
			.into()
	}
	fn open(&self) -> Result<()> {
		let p = &self.params;
		if p.video_enabled == 0
			|| p.video_codec != 5
			|| p.audio_enabled != 0
			|| p.subtitles_enabled != 0
			|| p.video_interlacing != 0
			|| p.video_width <= 0
			|| p.video_height <= 0
		{
			return Err(failed("PNG sequences require progressive video only"));
		}
		numbered(&self.filename(), 0)?;
		let mut index = self.next.lock().map_err(|_| Error::Invalid)?;
		if index.is_some() {
			return Err(Error::Invalid);
		}
		*index = Some(0);
		Ok(())
	}
	fn close(&self) -> Result<()> {
		*self.next.lock().map_err(|_| Error::Invalid)? = None;
		Ok(())
	}
	fn flush(&self) -> Result<()> {
		Ok(())
	}
	fn desired_pixel_format(&self) -> Option<PixelFormat> {
		Some(PixelFormat::F32)
	}
	fn desired_sample_format(&self) -> Option<SampleFormat> {
		None
	}
	fn write_audio(&self, _: &[f32], _: i32) -> Result<()> {
		Err(Error::Invalid)
	}
	fn write_subtitle(&self, _: &str, _: f64, _: f64) -> Result<()> {
		Err(Error::Invalid)
	}
	fn write_video(&self, frame: &Frame) -> Result<()> {
		let mut guard = self.next.lock().map_err(|_| Error::Invalid)?;
		let n = guard.as_mut().ok_or(Error::Invalid)?;
		let path = numbered(&self.filename(), *n)?;
		if frame.format() != PixelFormat::F32
			|| frame.channel_count() != 4
			|| frame.width() != self.params.video_width
			|| frame.height() != self.params.video_height
		{
			return Err(Error::Invalid);
		}
		let w = frame.width() as usize;
		let h = frame.height() as usize;
		let stride = frame.linesize_bytes() as usize;
		let data = frame.data().ok_or(Error::Invalid)?;
		if stride < w * 16 || stride.checked_mul(h).is_none_or(|size| size > data.len()) {
			return Err(Error::Invalid);
		}
		let mut bytes = Vec::with_capacity(w * h * 8);
		for row in data.chunks_exact(stride).take(h) {
			for sample in row[..w * 16].chunks_exact(4) {
				let value = f32::from_ne_bytes(sample.try_into().unwrap());
				if !value.is_finite() {
					return Err(failed("nonfinite PNG sample"));
				}
				bytes.extend_from_slice(
					&((value.clamp(0., 1.) * 65535.).round() as u16).to_be_bytes(),
				);
			}
		}
		let mut encoded = Vec::new();
		let mut png = png::Encoder::new(&mut encoded, w as u32, h as u32);
		png.set_color(png::ColorType::Rgba);
		png.set_depth(png::BitDepth::Sixteen);
		let mut writer = png.write_header().map_err(failed)?;
		writer.write_image_data(&bytes).map_err(failed)?;
		writer.finish().map_err(failed)?;
		use std::io::Write;
		let mut file =
			File::create_new(&path).map_err(|e| failed(format!("{}: {e}", path.display())))?;
		if let Err(e) = file.write_all(&encoded).and_then(|_| file.flush()) {
			drop(file);
			let _ = std::fs::remove_file(&path);
			return Err(failed(e));
		}
		*n += 1;
		Ok(())
	}
}

#[test]
fn sequence_filenames() {
	assert_eq!(numbered("out.png", 1).unwrap(), Path::new("out_00001.png"));
	assert_eq!(
		numbered("帧_[###].png", 9).unwrap(),
		Path::new("帧_009.png")
	);
	assert!(numbered("[#]_[#].png", 0).is_err());
	assert!(numbered("movie.mp4", 0).is_err());
}

#[test]
fn png_sequence_respects_stride_depth_and_existing_files() {
	use quercus_core::videoparams::VideoParams;
	let dir = std::env::temp_dir().join(format!(
		"quercus-png-{}-{}",
		std::process::id(),
		std::time::SystemTime::now()
			.duration_since(std::time::UNIX_EPOCH)
			.unwrap()
			.as_nanos()
	));
	std::fs::create_dir(&dir).unwrap();
	let path = dir.join("img_[##].png");
	let name = path.to_str().unwrap().as_bytes();
	let mut p = EncodingParams::default();
	p.filename[..name.len()].copy_from_slice(name);
	p.video_width = 1;
	p.video_height = 2;
	p.video_codec = 5;
	p.format = 5;
	p.video_enabled = 1;
	p.audio_enabled = 0;
	p.subtitles_enabled = 0;
	let mut f = Frame::with_params(VideoParams::new_basic(
		1,
		2,
		quercus_core::ocioutils::PixelFormat::F32,
		4,
		1,
		1,
		0,
		1,
	));
	f.allocate().unwrap();
	let stride = f.linesize_bytes() as usize;
	for (row, value) in [0.5f32, 0.25].into_iter().enumerate() {
		for c in f.data_mut().unwrap()[row * stride..row * stride + 16].chunks_exact_mut(4) {
			c.copy_from_slice(&value.to_ne_bytes());
		}
	}
	let encoder = Sequence::new(p);
	assert!(encoder.write_video(&f).is_err());
	encoder.open().unwrap();
	assert!(encoder.open().is_err());
	encoder.write_video(&f).unwrap();
	let target = dir.join("img_01.png");
	std::fs::write(&target, b"keep").unwrap();
	assert!(encoder.write_video(&f).is_err());
	assert_eq!(std::fs::read(&target).unwrap(), b"keep");
	encoder.close().unwrap();
	let mut reader = png::Decoder::new(std::io::BufReader::new(
		File::open(dir.join("img_00.png")).unwrap(),
	))
	.read_info()
	.unwrap();
	let mut buf = [0; 16];
	let info = reader.next_frame(&mut buf).unwrap();
	assert_eq!(info.bit_depth, png::BitDepth::Sixteen);
	assert_eq!(buf[..8], [128, 0].repeat(4));
	assert_eq!(buf[8..], [64, 0].repeat(4));
	std::fs::remove_dir_all(dir).unwrap();
}
