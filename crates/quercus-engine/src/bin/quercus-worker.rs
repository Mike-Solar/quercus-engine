fn main() {
	let args = std::env::args().collect::<Vec<_>>();
	std::process::exit(quercus_engine::worker_process_main(&args));
}
