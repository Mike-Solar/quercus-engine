//! Device creation belongs to the host, including when the compatibility
//! renderer needs a view of the native device. Never open a second adapter.
use super::backend_diagnostic;
use wgpu::{Adapter, Device, DeviceDescriptor, Queue};

pub(super) fn open(adapter: &Adapter, desc: &DeviceDescriptor<'_>) -> Option<(Device, Queue)> {
	#[cfg(any(target_os = "linux", target_os = "windows"))]
	if adapter.get_info().backend == wgpu::Backend::Vulkan
		&& native_enabled("QUERCUS_NATIVE_VULKAN")
		&& std::env::var_os("QUERCUS_WGSL_ONLY").is_none()
	{
		if let Some(pair) = vulkan(adapter, desc) {
			backend_diagnostic(format_args!("native Vulkan device and queue adopted"));
			return Some(pair);
		}
		backend_diagnostic(format_args!(
			"native Vulkan device unavailable, trying compatibility device"
		));
	}
	super::pollster_block_on(adapter.request_device(desc))
		.map_err(|error| backend_diagnostic(format_args!("device creation failed: {error}")))
		.ok()
}

#[cfg(any(target_os = "linux", target_os = "windows"))]
fn vulkan(adapter: &Adapter, desc: &DeviceDescriptor<'_>) -> Option<(Device, Queue)> {
	use ash::vk;
	use wgpu::hal::api::Vulkan;
	struct Owner(ash::Device);
	impl Drop for Owner {
		fn drop(&mut self) {
			// SAFETY: the compatibility device holds the last lease through its drop
			// callback. On early errors there are no submissions.
			unsafe { self.0.destroy_device(None) }
		}
	}
	if !desc.required_limits.check_limits(&adapter.limits())
		|| !adapter.features().contains(desc.required_features)
	{
		return None;
	}
	// SAFETY: all feature structs and extension strings come from the same
	// physical adapter that receives the imported logical device below.
	unsafe {
		let hal = adapter.as_hal::<Vulkan>()?;
		let physical = hal.raw_physical_device();
		let instance = hal.shared_instance().raw_instance();
		let queues = instance.get_physical_device_queue_family_properties(physical);
		let family = queues.iter().position(|q| {
			q.queue_count > 0
				&& q.queue_flags
					.contains(vk::QueueFlags::GRAPHICS | vk::QueueFlags::COMPUTE)
		})? as u32;
		let extensions = hal.required_device_extensions(desc.required_features);
		let names = extensions.iter().map(|s| s.as_ptr()).collect::<Vec<_>>();
		let mut flags = hal.physical_device_features(&extensions, desc.required_features);
		let infos = [vk::DeviceQueueCreateInfo::default()
			.queue_family_index(family)
			.queue_priorities(&[1.])];
		let create = vk::DeviceCreateInfo::default()
			.enabled_extension_names(&names)
			.queue_create_infos(&infos);
		let device = instance
			.create_device(physical, &flags.add_to_device_create(create), None)
			.ok()?;
		let owner = Owner(device.clone());
		let shared = hal
			.device_from_raw(
				device,
				Some(Box::new(move || drop(owner))),
				&extensions,
				desc.required_features,
				&desc.required_limits,
				&desc.memory_hints,
				family,
				0,
			)
			.ok()?;
		drop(hal);
		adapter.create_device_from_hal::<Vulkan>(shared, desc).ok()
	}
}

pub(super) fn native_enabled(key: &str) -> bool {
	std::env::var_os(key).is_none_or(|v| v != "0")
}
