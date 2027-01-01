# Composition compute path

The scene renderer owns paint order, transforms and uniform packing.
`quercus-core/src/backend/compute.rs` owns buffers, pipeline layouts, GPU
texture conversion and queue submission. It uses the existing device, including
devices adopted from the host. Storage stays straight RGBA F32 in ACEScg.

Edit the WGSL files under `shaders/`. The core build script uses this crate to
validate all three entry points and compare active resource types and workgroup
sizes against the host ABI. It writes SPIR-V, MSL, HLSL and exported entry names
under Cargo's OUT_DIR. Metal uses slot 4 for runtime buffer sizes.

On Vulkan devices advertising PASSTHROUGH_SHADERS the main kernel uses the
embedded SPIR-V. Texture bridges use the WGSL frontend. Metal and D3D12
can select embedded MSL and HLSL on engine-created devices. Both use wgpu
pipeline creation and submission. The separate Vulkan accelerator records
native commands into the shared queue and retains resources through completion.

See the [architecture review](../../docs/zh/composition-architecture.md).

## Diagnostics

* Set QUERCUS_NATIVE_VULKAN=1 to enable the ash accelerator on Vulkan.
* Set QUERCUS_NATIVE_SHADERS=1 for generated MSL or HLSL on capable devices.
* Set OAK_DEBUG_HW=1 to log shader selection and pipeline cache hits.
* Set QUERCUS_WGSL_ONLY=1 before engine device creation to compare the
  standard WGSL path. Adopted devices retain their host feature set.
* Each context keeps one set of composition pipelines. Linux Vulkan additionally
  persists driver blobs under XDG_CACHE_HOME/quercus-pipelines (default
  ~/.cache/quercus-pipelines). The directory must be private. Driver, adapter,
  shader and path changes separate entries. Entries have a 16 MiB limit each.
  Delete the directory with the app closed to reset the driver cache.

Run from the workspace root with the normal FFmpeg build environment.

```sh
cargo test --release --locked -p quercus-gpu
OAK_DEBUG_HW=1 QUERCUS_REQUIRE_GPU=1 cargo test --release --locked -p quercus-render --lib composition::pixels::gpu -- --nocapture
```
