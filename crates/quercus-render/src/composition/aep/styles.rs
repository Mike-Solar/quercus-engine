//! Only explicit matches are translated. Never resolve file-provided plugin IDs.
use super::*;
fn scalar(group: &Chunk, key: &str, i: usize) -> Option<f64> {
	number(group.named(key)?.get(b"cdat")?, i * 8)
}
pub(super) fn shape(layer: &Chunk, canvas: [u16; 2]) -> Option<Value> {
	let root = layer.child(b"tdgp")?.named("ADBE Root Vectors Group")?;
	let group = root.named("ADBE Vector Group").unwrap_or(root);
	let content = group.named("ADBE Vectors Group").unwrap_or(group);
	if let Some(out) = vector(content, group, canvas) {
		return Some(out);
	}
	let (key, kind) = if content.named("ADBE Vector Shape - Rect").is_some() {
		("Rect", "solid")
	} else {
		("Ellipse", "ellipse")
	};
	let props = content.named(&format!("ADBE Vector Shape - {key}"))?;
	let size = [0, 1].map(|i| {
		scalar(props, &format!("ADBE Vector {key} Size"), i)
			.unwrap_or(100.)
			.round() as u32
	});
	if size.contains(&0) || u64::from(size[0]) * u64::from(size[1]) > 4096 * 4096 {
		return None;
	}
	let rgba = paint(content, "Fill")?;
	Some(json!({(kind):{"size":size,"rgba":rgba}}))
}
pub(super) fn style(layer: &Chunk) -> Option<(f64, [u8; 4])> {
	let b = layer
		.child(b"tdgp")?
		.named("ADBE Text Properties")?
		.named("ADBE Text Document")?
		.get(b"btdk")?;
	let cos = String::from_utf8_lossy(b);
	let style = cos
		.rsplit_once("/1 [ << /0 << /0 (")?
		.1
		.split_once("/6 << /0 [ <<")?
		.1
		.split_once("/6 << /0 ")?
		.1;
	let points = style
		.split_once("/1 ")?
		.1
		.split_whitespace()
		.next()?
		.parse::<f64>()
		.ok()?;
	if !(0.1..=2048.).contains(&points) {
		return None;
	}
	let mut rgba = [255; 4];
	if let Some((_, paint)) = style.split_once("/53 << /99 /SimplePaint /0 << /0 1 /1 [ ") {
		for (k, v) in [3, 0, 1, 2].into_iter().zip(paint.split_whitespace()) {
			rgba[k] = (v.parse::<f64>().ok()? * 255.).round() as u8
		}
	}
	Some((points, rgba))
}
fn path(group: &Chunk, size: [f64; 2], invert: bool) -> Option<Value> {
	let shapes = group.named("ADBE Mask Shape")?.child(b"omks")?;
	let (vertices, closed) = geometry(shapes, size)?;
	if !closed {
		return None;
	}
	let feather = scalar(group, "ADBE Mask Feather", 0)
		.unwrap_or(0.)
		.clamp(0., 128.);
	Some(json!({"keys":[{"time":[0,1],"vertices":vertices}],"invert":invert,"feather":feather}))
}
fn geometry(shapes: &Chunk, size: [f64; 2]) -> Option<(Vec<[f64; 6]>, bool)> {
	let shape = shapes.child(b"shap")?;
	let h = shape.get(b"shph")?;
	let closed = h.get(3)? & 8 == 0;
	let data = shape.child(b"list")?.get(b"ldat")?;
	if data.len() % 24 != 0 || !(2..=4096).contains(&(data.len() / 24)) {
		return None;
	}
	let float = |b: &[u8], i| Some(f32::from_bits(word(b, i)?) as f64);
	let coord = |i: usize, k: usize| {
		let min = float(h, 4 + k * 4)?;
		let max = float(h, 12 + k * 4)?;
		let v = size[k] * (min + (max - min) * float(data, i % data.len() + k * 4)?);
		(v.abs() < 500000.).then_some(v)
	};
	let mut vertices = vec![];
	for i in (0..data.len()).step_by(24) {
		let x = coord(i, 0)?;
		let y = coord(i, 1)?;
		let prev = i + data.len() - 8;
		vertices.push([
			x,
			y,
			coord(prev, 0)? - x,
			coord(prev, 1)? - y,
			coord(i + 8, 0)? - x,
			coord(i + 8, 1)? - y,
		]);
	}
	Some((vertices, closed))
}
fn paint(content: &Chunk, kind: &str) -> Option<[u8; 4]> {
	let paint = content.named(&format!("ADBE Vector Graphic - {kind}"))?;
	let mut rgba = [255; 4];
	if let Some(data) = paint
		.named(&format!("ADBE Vector {kind} Color"))
		.and_then(|v| v.get(b"cdat"))
	{
		for (i, k) in [1, 2, 3, 0].into_iter().enumerate() {
			rgba[i] = (number(data, k * 8)? * 255.).round() as u8;
		}
	}
	rgba[3] = (rgba[3] as f64
		* scalar(paint, &format!("ADBE Vector {kind} Opacity"), 0).unwrap_or(1.))
	.round() as u8;
	Some(rgba)
}
fn vector(content: &Chunk, group: &Chunk, canvas: [u16; 2]) -> Option<Value> {
	let mut contours = vec![];
	for pair in content
		.children
		.windows(2)
		.filter(|p| p[0].tag == b"tdmn" && string(p[0].data) == "ADBE Vector Shape - Group")
		.take(64)
	{
		let (vertices, closed) =
			geometry(pair[1].named("ADBE Vector Shape")?.child(b"omks")?, [1.; 2])?;
		contours.push(json!({"closed":closed,"keys":[{"time":[0,1],"vertices":vertices}]}));
	}
	if contours.is_empty() {
		return None;
	}
	let offset = [0, 1].map(|i| {
		f64::from(canvas[i]) / 2.
			+ group
				.named("ADBE Vector Transform Group")
				.and_then(|g| scalar(g, "ADBE Vector Position", i))
				.unwrap_or(0.)
	});
	let mut shape = json!({"contours":contours,"transform":[1,0,0,1,offset[0],offset[1]]});
	if let Some(c) = paint(content, "Fill") {
		shape["fill"] = json!({"solid":c});
	}
	if let Some(c) = paint(content, "Stroke") {
		let stroke = content.named("ADBE Vector Graphic - Stroke")?;
		let width = scalar(stroke, "ADBE Vector Stroke Width", 0).unwrap_or(2.);
		let cap = match scalar(stroke, "ADBE Vector Stroke Line Cap", 0).unwrap_or(1.) as u8 {
			2 => "round",
			3 => "square",
			_ => "butt",
		};
		let join = match scalar(stroke, "ADBE Vector Stroke Line Join", 0).unwrap_or(1.) as u8 {
			2 => "round",
			3 => "bevel",
			_ => "miter",
		};
		let miter = scalar(stroke, "ADBE Vector Stroke Miter Limit", 0)
			.unwrap_or(4.)
			.clamp(1., 1000.);
		if width > 0. {
			shape["stroke"] = json!({"width":width.clamp(0.01,4096.),"cap":cap,"join":join,"miter_limit":miter,"brush":{"solid":c}});
		}
	}
	if shape["fill"].is_null() && shape["stroke"].is_null() {
		return None;
	}
	Some(json!({"vector":{"size":canvas,"shapes":[shape]}}))
}
pub(super) fn apply(layer: &Chunk, result: &mut Value, size: [f64; 2], notes: &mut Vec<String>) {
	let Some(group) = layer.child(b"tdgp") else {
		return;
	};
	if let Some(masks) = group.named("ADBE Mask Parade") {
		let mut out = vec![];
		for pair in masks.children.windows(2).filter(|p| p[0].tag == b"mkif") {
			let mode = short(pair[0].data, 6);
			if mode == Some(0) {
				continue;
			}
			if out.len() < 64 && (matches!(mode, Some(2 | 3)) || mode == Some(1) && out.is_empty())
			{
				if let Some(m) = path(
					&pair[1],
					size,
					(pair[0].data.first() == Some(&1)) ^ (mode == Some(2)),
				) {
					out.push(m);
					continue;
				}
			}
			notes.push("Unsupported mask geometry or operation omitted".into());
		}
		if !out.is_empty() {
			result["masks"] = json!(out);
			notes.push("Mask uses first shape and uniform feather".into())
		}
	}
	if let Some(fx) = group.named("ADBE Effect Parade") {
		let mut out = vec![];
		for pair in fx
			.children
			.windows(2)
			.filter(|p| p[0].tag == b"tdmn" && p[1].tag == b"sspc")
		{
			let id = string(pair[0].data);
			let value = |i| scalar(pair[1].child(b"tdgp")?, &format!("{id}-{i:04}"), 0);
			let mapped = match id.as_str() {
				"ADBE Invert" => Some(json!({"type_id":"invert"})),
				"ADBE Gaussian Blur 2" | "ADBE Fast Blur" => {
					value(1).map(|v| json!({"type_id":"blur","params":{"radius":v.clamp(0.,128.)}}))
				}
				"ADBE Exposure2" => {
					value(2).map(|v| json!({"type_id":"exposure","params":{"stops":v}}))
				}
				_ => None,
			};
			if let Some(effect) = mapped.filter(|_| out.len() < 64) {
				out.push(effect);
				notes.push(format!("Approximate static effect: {id}"))
			} else {
				notes.push(format!("Effect omitted: {id}"))
			}
		}
		if !out.is_empty() {
			result["effects"] = json!(out)
		}
	}
}
