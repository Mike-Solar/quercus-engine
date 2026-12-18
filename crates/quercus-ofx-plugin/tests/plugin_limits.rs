//! Exercise the dynamically registered constructors in a fresh registry.
mod common;
use quercus_node::factory::Factory;
use quercus_ofx_plugin::{host::Host, node_factory, property::Value};
#[test]
fn hidden_constructors_and_single_instance_failures() {
	common::with_host(|| {
		let Some(dir) = common::test_plugin_scan_dir() else {
			return;
		};
		let host = Host::global();
		host.cache.scan_path(&dir).unwrap();
		let id = "org.quercus.test-plugin";
		let legacy = "org.quercus.test-plugin.identity";
		host.cache
			.find(id)
			.unwrap()
			.descriptor
			.props
			.set_one("OfxImageEffectPluginPropSingleInstance", Value::Int(1));
		host.cache
			.find(legacy)
			.unwrap()
			.descriptor
			.props
			.set_one("OfxImageEffectPluginPropObsolete", Value::Int(1));
		let ids = node_factory::register_plugin_nodes();
		assert!(ids.iter().any(|s| s == id));
		assert!(!ids.iter().any(|s| s == legacy));
		let f = Factory::global();
		assert!(!f.dynamic_entries().iter().any(|m| m.type_id == legacy));
		assert!(f.create_any(legacy).is_some());
		let first = f.create_any(id).unwrap();
		assert!(f.create_any(id).is_none());
		drop(first);
		assert!(f.create_any(id).is_some());
	});
}
