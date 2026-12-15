// Quercus Video Editor - Non-Linear Video Editor
// Copyright (C) 2026 Quercus Team
//
// This program is free software: you can redistribute it and/or modify
// it under the terms of the GNU General Public License as published by
// the Free Software Foundation, either version 3 of the License, or
// (at your option) any later version.

//! Real plug-in lifecycle recording: Load and per-instance PurgeCaches happen
//! while entries are valid, then the shared binary receives exactly one Unload.

use quercus_ofx_plugin::host::Host;
use std::env;
use std::fs;
use std::process;

mod common;

const PLUGIN_ID: &str = "org.quercus.test-plugin";
const MARKER_ENV: &str = "QUERCUS_TEST_PLUGIN_LIFECYCLE_MARKER";

#[test]
fn load_purge_and_binary_unload_are_ordered() {
	common::with_host(|| {
		let Some(dir) = common::test_plugin_scan_dir() else {
			common::skip("minimal test plugin not built");
			return;
		};
		let marker = env::temp_dir().join(format!("quercus-lifecycle-{}.log", process::id()));
		let _ = fs::remove_file(&marker);
		unsafe { env::set_var(MARKER_ENV, &marker) };
		Host::global()
			.cache
			.scan_path(&dir)
			.expect("test plugin scan");
		let instance = Host::global()
			.create_instance(PLUGIN_ID, None)
			.expect("test plugin instance");
		Host::global().purge_caches().expect("PurgeCaches");
		drop(instance);
		Host::global().shutdown();

		let log = fs::read_to_string(&marker).expect("lifecycle marker");
		let events: Vec<_> = log.lines().collect();
		assert_eq!(events.first(), Some(&"load"), "events: {events:?}");
		assert_eq!(events.last(), Some(&"unload"), "events: {events:?}");
		assert_eq!(
			events.iter().filter(|event| **event == "unload").count(),
			1,
			"one Unload per binary: {events:?}"
		);
		let purge = events
			.iter()
			.position(|event| *event == "purge")
			.expect("PurgeCaches was recorded");
		assert!(purge > 0 && purge + 1 < events.len(), "events: {events:?}");

		unsafe { env::remove_var(MARKER_ENV) };
		let _ = fs::remove_file(marker);
	});
}
