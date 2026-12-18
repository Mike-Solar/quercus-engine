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

//! Process-local diagnostics. A worker's instances are independent of the
//! editor's. Never infer successful dispatch from a device probe.
use crate::instance::{Instance, RenderMode};

/// Environment policy and probed runtime availability, not dispatch.
pub fn policy() -> String {
	static POLICY: std::sync::OnceLock<String> = std::sync::OnceLock::new();
	POLICY.get_or_init(probe_policy).clone()
}
fn probe_policy() -> String {
	let cl = crate::opencl::status();
	let cuda = if crate::host::Host::global().cuda_capabilities().render {
		crate::host::cuda::device_label().unwrap_or_else(|| "available".into())
	} else {
		"unavailable".to_owned()
	};
	let gl = if std::env::var_os("QUERCUS_OFX_GL").is_some() {
		"requested"
	} else {
		"required plugins only"
	};
	format!("OpenCL buffers {cl} · CUDA {cuda} · GL {gl} · OFX Metal unsupported")
}

impl Instance {
	/// Last completed action on this instance in this process. Worker-only
	/// actions are reported in the worker's inherited diagnostic stream.
	pub fn backend_report(&self) -> String {
		let state = self.lifecycle.lock().unwrap_or_else(|e| e.into_inner());
		state
			.last_dispatch
			.clone()
			.unwrap_or_else(|| "unknown (no local dispatch)".into())
	}
	pub(crate) fn backend_fallback(&self, path: &str, reason: &dyn std::fmt::Display) {
		let mut s = self.lifecycle.lock().unwrap_or_else(|e| e.into_inner());
		s.fallback = Some(format!("{path} fallback ({reason})"));
	}
	pub(crate) fn backend_completed(&self, mode: RenderMode) {
		let mut state = self.lifecycle.lock().unwrap_or_else(|e| e.into_inner());
		let path = match mode {
			RenderMode::Cpu => "CPU",
			RenderMode::OpenCl => "OpenCL buffer",
			RenderMode::OpenGl => "OpenGL",
			RenderMode::Cuda => "CUDA",
		};
		if state.fallback.is_none() && state.last_dispatch.as_deref() == Some(path) {
			return;
		}
		let report = match state.fallback.as_ref() {
			Some(reason) => format!("{path} · {reason}"),
			None => path.to_owned(),
		};
		if state.last_dispatch.as_ref() != Some(&report) {
			eprintln!(
				"[ofx pid={}] {} dispatch {report}",
				std::process::id(),
				self.plugin.identifier
			);
			state.last_dispatch = Some(report);
		}
	}
}
