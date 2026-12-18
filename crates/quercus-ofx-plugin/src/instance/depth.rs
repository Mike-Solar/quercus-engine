//! Common pixel-depth policy for descriptor, preferences and CPU/CUDA images.
use crate::{
	error::Error,
	image::BitDepth,
	property::{PropertySet, Value},
};

pub(crate) const SUPPORTED: &str = "OfxImageEffectPropSupportedPixelDepths";
pub(crate) const MULTIPLE: &str = "OfxImageEffectPropMultipleClipDepths";
pub(crate) const LEGACY: &str = "OfxImageEffectPropSupportsMultipleClipDepths";
pub(crate) const DEPTHS: [BitDepth; 4] = [
	BitDepth::Float,
	BitDepth::Half,
	BitDepth::Short,
	BitDepth::Byte,
];

pub(crate) fn supported(props: &PropertySet, d: BitDepth) -> bool {
	// Some older plugins omit this list and negotiate only via preferences.
	let n = props.dimension(SUPPORTED);
	n==0 || (0..n).any(|i|matches!(props.get(SUPPORTED,i),Some(Value::String(s)) if s.as_bytes()==d.to_ofx().as_bytes()))
}

pub(crate) fn preferred(props: &PropertySet) -> Option<BitDepth> {
	DEPTHS.into_iter().find(|d| supported(props, *d))
}

pub(crate) fn requested(
	props: &PropertySet,
	out: &PropertySet,
	name: &str,
	fallback: BitDepth,
) -> Result<BitDepth, Error> {
	let Some(Value::String(s)) = out.get(name, 0) else {
		return Ok(fallback);
	};
	BitDepth::from_ofx(&s.to_string_lossy())
		.filter(|d| supported(props, *d))
		.ok_or_else(|| Error::Failed(format!("unsupported depth {s:?} for {name}")))
}
