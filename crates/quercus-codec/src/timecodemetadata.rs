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

//! `olive::TimecodeMetadata` — parse source timecode strings.
//!
//! Mirrors `src/codec/src/timecodemetadata.h`: parse an SMPTE timecode
//! string or a BWF `time reference` chunk into a rational media timestamp.

use quercus_core::Rational;

/// `TimecodeMetadata::SourceTime` — the parsed result.
pub struct SourceTime {
	/// Media timestamp, rational seconds.
	pub time: Rational,
	/// Source string (normalized form, or the raw input on failure).
	pub source: String,
	/// Parse succeeded.
	pub valid: bool,
}

/// Trim the same whitespace set as the C++ `trimmed()` helper
/// (`" \t\n\r\f\v"`): space, tab, LF, CR, form feed, vertical tab.
fn trimmed(s: &str) -> String {
	s.trim_matches(|c: char| {
		c == ' ' || c == '\t' || c == '\n' || c == '\r' || c == '\u{000c}' || c == '\u{000b}'
	})
	.to_string()
}

/// Port of `str_to_int64_empty_tolerant`: an empty field is a valid `0`,
/// any other unparseable field is an error (`None`).
fn str_to_int64_empty_tolerant(s: &str) -> Option<i64> {
	if s.is_empty() {
		Some(0)
	} else {
		s.parse::<i64>().ok()
	}
}

/// `std::llround` (round half away from zero, truncate to `i64`).
fn llround(x: f64) -> i64 {
	x.round() as i64
}

/// `timebase.flipped().to_double()` — seconds-per-frame to frames-per-second.
fn frame_rate(timebase: &Rational) -> f64 {
	timebase.denominator() as f64 / timebase.numerator() as f64
}

/// Port of `olive::core::Timecode::timecode_to_time` for the
/// `k_timecode_non_drop_frame` / `k_timecode_drop_frame` displays.
///
/// `drop_frame` is true when the (already trimmed) string contains a `;`.
/// Returns `None` on any parse failure.
fn timecode_to_time(timecode: &str, timebase: &Rational, drop_frame: bool) -> Option<Rational> {
	let mut tokens: Vec<&str> = timecode.split([':', ';']).collect();
	let element_count = 4;

	// Keep only the leading `HH:MM:SS:FF` tokens.
	if tokens.len() > element_count {
		tokens.truncate(element_count);
	}
	// Pad missing leading fields with empty strings (which parse to 0).
	while tokens.len() < element_count {
		tokens.insert(0, "");
	}

	let negative = timecode.starts_with('-');

	let hours = str_to_int64_empty_tolerant(tokens[0])?;
	let mins = str_to_int64_empty_tolerant(tokens[1])?;
	let secs = str_to_int64_empty_tolerant(tokens[2])?;
	let frames = str_to_int64_empty_tolerant(tokens[3])?;

	let fr = frame_rate(timebase);
	let rounded_frame_rate = llround(fr);

	let sec_count = hours * 3600 + mins * 60 + secs;
	let mut frame_count = sec_count * rounded_frame_rate + frames;

	if drop_frame && timebase.numerator() != 1 {
		// `timebase_is_drop_frame(timebase)`: numerator != 1.
		// Number of frames dropped on the minute marks ≈ 6% of the framerate.
		let drop_frames = llround(fr * (2.0 / 30.0));

		// `d` and `m` are derived from the real (non-rounded) framerate.
		let real_fr_ts = llround(sec_count as f64 * fr) + frames;

		let frames_per10_minutes = llround(fr * 600.0);
		let d = real_fr_ts / frames_per10_minutes;
		let m = real_fr_ts % frames_per10_minutes;

		if m > drop_frames {
			frame_count -= drop_frames * ((m - drop_frames) / (llround(fr) * 60 - drop_frames));
		}
		frame_count -= drop_frames * 9 * d;
	}

	// `timestamp_to_time`: `timebase.num * frame_count / timebase.den`, reduced.
	let mut time = timebase.timestamp_to_time(frame_count);

	if negative {
		time = time * Rational::new(-1, 1);
	}

	Some(time)
}

/// Returns the greatest common divisor of the magnitudes `a` and `b`.
///
/// Uses the Euclidean algorithm on `u64` values, so callers must pass
/// absolute values (this is the unsigned counterpart of the signed
/// `i64_gcd` helper). `gcd(0, 0)` is `0`; `gcd(a, 0)` is `a`; otherwise
/// the result divides both inputs. Called to reduce the sample-count /
/// sample-rate fraction to lowest terms.
fn gcd_u64(mut a: u64, mut b: u64) -> u64 {
	while b != 0 {
		let t = a % b;
		a = b;
		b = t;
	}
	a
}

impl SourceTime {
	/// New invalid (empty) source time.
	pub fn invalid() -> Self {
		SourceTime {
			time: Rational::NULL,
			source: String::new(),
			valid: false,
		}
	}

	/// Parse an SMPTE timecode string at the given timebase
	/// (`from_timecode_string`).
	///
	/// The string is trimmed; an empty result is invalid. A `;` separator
	/// selects drop-frame, otherwise non-drop-frame. On any parse failure
	/// the result is invalid and `source` holds the trimmed raw input.
	pub fn from_timecode_string(timecode: &str, timebase: &Rational) -> SourceTime {
		let trimmed_tc = trimmed(timecode);
		if trimmed_tc.is_empty() {
			return SourceTime::invalid();
		}

		let drop_frame = trimmed_tc.contains(';');
		match timecode_to_time(&trimmed_tc, timebase, drop_frame) {
			Some(time) => SourceTime {
				time,
				source: "timecode".to_string(),
				valid: true,
			},
			None => SourceTime {
				time: Rational::NULL,
				source: trimmed_tc,
				valid: false,
			},
		}
	}

	/// Parse a BWF `time reference` chunk into a timestamp
	/// (`from_bwf_time_reference`).
	///
	/// A non-positive `sample_rate`, or a string that is not a single
	/// base-10 unsigned integer, yields an invalid result. The parsed
	/// sample count over `sample_rate` is reduced by their GCD; if the
	/// reduced numerator or denominator exceed `i32::MAX` the value falls
	/// back to the (capped, reduced) `Rational::new(samples, sample_rate)`
	/// approximation, since `quercus_core::Rational` exposes no `from_double`.
	pub fn from_bwf_time_reference(time_reference: &str, sample_rate: i32) -> SourceTime {
		if sample_rate <= 0 {
			return SourceTime::invalid();
		}

		let trimmed_ref = trimmed(time_reference);
		// `std::strtoull` base 10 with a "whole string consumed" check:
		// at least one digit, no leading/trailing junk.
		let samples: u64 = match trimmed_ref.parse() {
			Ok(v) => v,
			Err(_) => return SourceTime::invalid(),
		};

		let mut numerator = samples;
		let mut denominator = sample_rate as u64;
		let divisor = gcd_u64(numerator, denominator);
		numerator /= divisor;
		denominator /= divisor;

		let rational_limit = i32::MAX as u64;
		let time = if numerator <= rational_limit && denominator <= rational_limit {
			Rational::new(numerator as i64, denominator as i64)
		} else {
			// `Rational::from_double` is not part of the quercuscore_rs public
			// API; `Rational::new` applies the same INT_MAX-capped reduction
			// (FFmpeg `av_reduce`), which is the intended approximation.
			let n = i64::try_from(samples).unwrap_or(i64::MAX);
			Rational::new(n, sample_rate as i64)
		};

		SourceTime {
			time,
			source: "bwf_time_reference".to_string(),
			valid: true,
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	fn tc(s: &str, timebase: &Rational) -> SourceTime {
		SourceTime::from_timecode_string(s, timebase)
	}

	#[test]
	fn invalid_is_null() {
		let inv = SourceTime::invalid();
		assert!(inv.time.is_null());
		assert!(inv.source.is_empty());
		assert!(!inv.valid);
	}

	#[test]
	fn empty_or_whitespace_is_invalid() {
		let tb = Rational::new(1, 25);
		assert!(!tc("", &tb).valid);
		assert!(!tc("   \t\n", &tb).valid);
	}

	#[test]
	fn non_drop_integral_fps() {
		let tb = Rational::new(1, 25);
		let r = tc("00:00:00:10", &tb);
		assert!(r.valid);
		assert_eq!(r.source, "timecode");
		assert_eq!(r.time, Rational::new(2, 5)); // 10 frames @ 25fps = 0.4s
	}

	#[test]
	fn non_drop_leading_zeros_and_whitespace() {
		let tb = Rational::new(1, 25);
		let r = tc("  01:02:03:04  ", &tb);
		assert!(r.valid);
		// 1*3600+2*60+3 = 3723s * 25 + 4 frames = 93079 frames
		assert_eq!(r.time, Rational::new(93079, 25));
	}

	#[test]
	fn missing_leading_fields_pad_from_front() {
		let tb = Rational::new(1, 25);
		let r = tc("00:01:02", &tb);
		assert!(r.valid);
		// C++ pads missing leading fields at the front, so 3 fields become
		// ["",00,01,02] = HH=0, MM=0, SS=1, FF=2 -> 27 frames @25fps.
		assert_eq!(r.time, Rational::new(27, 25));
	}

	#[test]
	fn negative_timecode_is_negated() {
		let tb = Rational::new(1, 25);
		let r = tc("-00:00:00:05", &tb);
		assert!(r.valid);
		assert_eq!(r.time, Rational::new(-1, 5));
	}

	#[test]
	fn parse_failure_is_invalid_with_raw_source() {
		let tb = Rational::new(1, 25);
		let r = tc("abc:def", &tb);
		assert!(!r.valid);
		assert!(r.time.is_null());
		assert_eq!(r.source, "abc:def");
	}

	#[test]
	fn drop_frame_29_97_first_minute_no_correction() {
		// 29.97fps -> timebase 1001/30000.
		let tb = Rational::new(1001, 30000);
		let r = tc("00:01:00;00", &tb);
		assert!(r.valid);
		// No frames dropped in the first minute: `frame_count` stays at
		// 60s * 30fps = 1800 frames (a minute boundary at 29.97 is 60.06s).
		assert_eq!(r.time, tb.timestamp_to_time(1800));
	}

	#[test]
	fn drop_frame_29_97_later_minute_corrects() {
		let tb = Rational::new(1001, 30000);
		// At 10 minutes of drop-frame timecode the running correction is
		// 2 frames dropped per minute for 9 of the 10 minutes (18 frames).
		let r = tc("00:10:00;00", &tb);
		assert!(r.valid);
		// NDF would be 10*60*30 = 18000 frames; 18 dropped -> 17982 frames.
		assert_eq!(r.time, tb.timestamp_to_time(17982));
	}

	#[test]
	fn non_drop_uses_colon() {
		let tb = Rational::new(1001, 30000);
		let r = tc("00:10:00:00", &tb);
		assert!(r.valid);
		// Non-drop: 18000 frames, no correction.
		assert_eq!(r.time, tb.timestamp_to_time(18000));
	}

	#[test]
	fn bwf_valid_reduces() {
		let r = SourceTime::from_bwf_time_reference("48000", 48000);
		assert!(r.valid);
		assert_eq!(r.source, "bwf_time_reference");
		assert_eq!(r.time, Rational::new(1, 1));
	}

	#[test]
	fn bwf_valid_whitespace_trimmed() {
		let r = SourceTime::from_bwf_time_reference("  24000  ", 48000);
		assert!(r.valid);
		assert_eq!(r.time, Rational::new(1, 2));
	}

	#[test]
	fn bwf_bad_sample_rate_is_invalid() {
		for sr in [0, -1] {
			let r = SourceTime::from_bwf_time_reference("100", sr);
			assert!(!r.valid);
			assert!(r.time.is_null());
		}
	}

	#[test]
	fn bwf_unparseable_is_invalid() {
		for s in ["", "   ", "abc", "12x", "1.5", "-5", "1 2"] {
			let r = SourceTime::from_bwf_time_reference(s, 48000);
			assert!(!r.valid, "should reject {:?}", s);
			assert!(r.time.is_null());
		}
	}

	#[test]
	fn bwf_no_common_divisor() {
		let r = SourceTime::from_bwf_time_reference("3", 48000);
		assert!(r.valid);
		assert_eq!(r.time, Rational::new(1, 16000));
	}

	#[test]
	fn bwf_zero_sample_count_across_sample_rates() {
		let cases = [
			("0", 44_100),
			("0", 48_000),
			("0", 96_000),
			(" \t0\r\n ", 44_100),
			("  0  ", 48_000),
			("\u{000b}0\u{000c}", 96_000),
		];

		for (input, sample_rate) in cases {
			let r = SourceTime::from_bwf_time_reference(input, sample_rate);
			assert!(
				r.valid,
				"expected valid for input={input:?} sr={sample_rate}"
			);
			assert_eq!(r.source, "bwf_time_reference");
			assert_eq!(r.time, Rational::new(0, 1));
			assert_eq!(r.time.numerator(), 0);
			assert_eq!(r.time.denominator(), 1);
			assert!(!r.time.is_nan());
			assert_eq!(r.time.to_f64(), 0.0);
		}
	}

	#[test]
	fn bwf_standard_sample_rates_exact_table() {
		let max_i32 = i32::MAX as u64;
		let cases = [
			("44100".to_string(), 44_100, 1, 1),
			("22050".to_string(), 44_100, 1, 2),
			("44101".to_string(), 44_100, 44_101, 44_100),
			("48000".to_string(), 48_000, 1, 1),
			("24000".to_string(), 48_000, 1, 2),
			("48001".to_string(), 48_000, 48_001, 48_000),
			("96000".to_string(), 96_000, 1, 1),
			("48000".to_string(), 96_000, 1, 2),
			("96001".to_string(), 96_000, 96_001, 96_000),
			// i32::MAX is prime (2^31 - 1), so it stays coprime at all three rates.
			(max_i32.to_string(), 44_100, i32::MAX as i64, 44_100),
			(max_i32.to_string(), 48_000, i32::MAX as i64, 48_000),
			(max_i32.to_string(), 96_000, i32::MAX as i64, 96_000),
			// Unreduced sample counts exceed u32::MAX, but reduce cleanly by GCD to i32::MAX/1.
			((max_i32 * 44_100).to_string(), 44_100, i32::MAX as i64, 1),
			((max_i32 * 48_000).to_string(), 48_000, i32::MAX as i64, 1),
			((max_i32 * 96_000).to_string(), 96_000, i32::MAX as i64, 1),
		];

		for (input, sample_rate, expected_num, expected_den) in cases {
			let r = SourceTime::from_bwf_time_reference(&input, sample_rate);
			assert!(
				r.valid,
				"expected valid for input={input:?} sr={sample_rate}"
			);
			assert_eq!(r.source, "bwf_time_reference");
			assert_eq!(r.time, Rational::new(expected_num, expected_den));
			assert!(!r.time.is_nan());
			assert!(r.time.to_f64().is_finite() && r.time.to_f64() > 0.0);
		}
	}

	#[test]
	fn bwf_reduced_exceeds_i32_approximates_finitely() {
		// Every entry has reduced numerator > i32::MAX while exact seconds <= i32::MAX,
		// exercising the continued-fraction approximation fallback.
		let just_above_i32_coprime = i32::MAX as u64 + 4; // 2_147_483_651 (coprime to 2, 3, 5, 7, and i32::MAX)
		let hundred_billion_plus_one = 100_000_000_001u64; // coprime to 2, 3, 5, 7
		let just_below_max_seconds_48k = (i32::MAX as u64) * 48_000 - 1;

		let cases = [
			(just_above_i32_coprime, 44_100, 1e-2),
			(just_above_i32_coprime, 48_000, 1e-2),
			(just_above_i32_coprime, 96_000, 1e-2),
			// Reduced denominator sits at the i32::MAX ceiling while reduced numerator exceeds it.
			(just_above_i32_coprime, i32::MAX, 1e-6),
			(hundred_billion_plus_one, 44_100, 1e-2),
			(hundred_billion_plus_one, 48_000, 1e-2),
			(hundred_billion_plus_one, 96_000, 1e-2),
			(just_below_max_seconds_48k, 48_000, 1e-2),
		];

		for (samples, sample_rate, max_abs_err) in cases {
			let reduced_num = samples / gcd_u64(samples, sample_rate as u64);
			assert!(
				reduced_num > i32::MAX as u64,
				"test case must exceed i32::MAX after GCD reduction: samples={samples} sr={sample_rate}"
			);

			let input = samples.to_string();
			let r = SourceTime::from_bwf_time_reference(&input, sample_rate);
			assert!(
				r.valid,
				"expected valid for samples={samples} sr={sample_rate}"
			);
			assert_eq!(r.source, "bwf_time_reference");
			assert!(!r.time.is_nan());
			assert!(
				r.time.numerator() > 0 && r.time.numerator() <= i32::MAX as i64,
				"numerator out of positive i32 range: {:?} (samples={samples}, sr={sample_rate})",
				r.time
			);
			assert!(
				r.time.denominator() > 0 && r.time.denominator() <= i32::MAX as i64,
				"denominator out of positive i32 range: {:?} (samples={samples}, sr={sample_rate})",
				r.time
			);

			let secs = r.time.to_f64();
			let expected_secs = samples as f64 / sample_rate as f64;
			assert!(
				secs.is_finite() && secs > 0.0,
				"expected finite positive seconds, got {secs} (samples={samples}, sr={sample_rate})"
			);
			assert!(
				(secs - expected_secs).abs() <= max_abs_err,
				"approximation error too large: got {secs}, expected {expected_secs} (samples={samples}, sr={sample_rate})"
			);
		}
	}

	#[test]
	fn bwf_large_and_near_u64_max_table() {
		let max_i32 = i32::MAX as u64;
		let rational_max = Rational::new(i32::MAX as i64, 1);

		let cases = [
			// Just above i32::MAX seconds at each standard sample rate.
			((max_i32 * 44_100 + 1).to_string(), 44_100),
			((max_i32 * 48_000 + 1).to_string(), 48_000),
			((max_i32 * 96_000 + 1).to_string(), 96_000),
			// Signed i64::MAX boundary and i64::MAX + 1 (must not wrap negative).
			((i64::MAX as u64).to_string(), 44_100),
			((i64::MAX as u64).to_string(), 48_000),
			((i64::MAX as u64).to_string(), 96_000),
			((i64::MAX as u64 + 1).to_string(), 44_100),
			((i64::MAX as u64 + 1).to_string(), 48_000),
			((i64::MAX as u64 + 1).to_string(), 96_000),
			// Values near and at u64::MAX.
			((u64::MAX - 1).to_string(), 44_100),
			((u64::MAX - 1).to_string(), 48_000),
			((u64::MAX - 1).to_string(), 96_000),
			(u64::MAX.to_string(), 44_100),
			(u64::MAX.to_string(), 48_000),
			(u64::MAX.to_string(), 96_000),
			(u64::MAX.to_string(), i32::MAX),
			(format!("  {}\t\n", u64::MAX), 48_000),
		];

		for (input, sample_rate) in cases {
			let r = SourceTime::from_bwf_time_reference(&input, sample_rate);
			assert!(
				r.valid,
				"expected valid for input={input:?} sr={sample_rate}"
			);
			assert_eq!(r.source, "bwf_time_reference");
			assert!(!r.time.is_nan());
			assert_eq!(
				r.time, rational_max,
				"expected saturation at i32::MAX/1 for input={input:?} sr={sample_rate}, got {:?}",
				r.time
			);
			assert!(r.time.numerator() > 0 && r.time.denominator() > 0);
			let secs = r.time.to_f64();
			assert!(secs.is_finite() && secs > 0.0);
		}
	}

	#[test]
	fn bwf_malformed_inputs_table() {
		let u64_overflow = (u64::MAX as u128 + 1).to_string();
		let cases = [
			("", 44_100),
			("", 48_000),
			("", 96_000),
			("   ", 48_000),
			("\t\n\r", 44_100),
			("abc", 48_000),
			("12x", 48_000),
			("1.5", 48_000),
			("-5", 48_000),
			("-0", 48_000),
			("-1", 96_000),
			("1 2", 48_000),
			(u64_overflow.as_str(), 44_100),
			(u64_overflow.as_str(), 48_000),
			(u64_overflow.as_str(), 96_000),
			("99999999999999999999999999999", 48_000),
			("0", 0),
			("100", 0),
			("100", -1),
			("48000", -48_000),
			("18446744073709551615", 0),
			("18446744073709551615", i32::MIN),
		];

		for (input, sample_rate) in cases {
			let r = SourceTime::from_bwf_time_reference(input, sample_rate);
			assert!(
				!r.valid,
				"expected invalid for input={input:?} sr={sample_rate}"
			);
			assert!(r.time.is_null());
			assert!(r.time.is_nan());
			assert!(r.source.is_empty());
		}
	}
}
