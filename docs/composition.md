# Standalone 2D compositions (v1)

A composition is an immutable snapshot. Edit the JSON in the host, load a
replacement and swap handles after validation. Save returns a normalized UTF-8
document including nested scenes. Media stays external. This format is
independent of sequence project files and does not alter timeline playback.

## Media playback and export

Load a v1 snapshot and create a player with a UTF-8 JSON dictionary such as
`{"title":"/approved/title.png","clip":"/approved/take.mp4"}`. Media names
are opaque identifiers. Only bind local files explicitly chosen by the host.
Use separate players for preview and export and run decoding off the UI thread.
A player retains its document. After an edit or relink, replace the player to
invalidate its cache. Playback decodes the first video stream, resizes it to
the declared layer dimensions and uses the same CPU compositor as raw rendering.

| Operation | Rust SDK | Quercus.NET |
| --- | --- | --- |
| Open player | `Composition::player` | `Composition.CreatePlayer` |
| Sample | `Player::preview([num, den], divider)` | `CompositionPlayer.Render(num, den, span, divider)` |
| Deliver MP4 | `start_export`, `advance`, `cancel` | `ExportVideo` with cancellation and progress |
| Read binary AE data | `composition::import_aep` | `Composition.ImportAep` |

Dividers 1, 2, 4 and 8 round each dimension up. Allocate
`PreviewBytes(divider)` bytes for .NET. The cache budget (0–1024 MiB) is
split equally between decoded frames and composited previews. Decoder memory,
the current render, lazy artwork and the encoder are separate. For exact
color management or other stream selection use the raw frame workflow.

The export path must be a **new** .mp4 file on a filesystem supporting hard
links. The encoder writes a temporary sibling, flushes it and publishes the
completed file without overwriting an existing destination. Dropping the
player or cancelling between frames removes the partial file. H.264 output
is video only, full size, even dimensions, black behind transparency. The
positive frame rate is supplied as a fraction up to 240 fps. Output contains
ceil(duration × fps) frames, starting at zero.

C callers own the reference returned by `quercus_composition_player_new`.
For `quercus_composition_player_copy`, pass denominator zero to read the last
error as UTF-8 bytes. A null destination queries capacity. For
`quercus_composition_player_export`, action 0 takes the output path and fps
and returns the total. Action 1 returns the remaining count after one frame.
Action 2 cancels. Negative results signal an error. Release the player with
`quercus_composition_player_release`.

See [read-only AEP import](aep-import.md) for the report and compatibility limits.

## Raw frame workflow

1. Load a document with Rust `composition::Composition::load`, C
   `quercus_composition_load` or .NET `Quercus.Composition.Load`.
2. Plan at a rational timestamp. At half a second pass [1,2]. The result
   looks like `{"size":[1920,1080],"frames":[{"name":"title","time":[1,2],"size":[640,80]}]}`.
3. Decode or generate each requested image in order, including repeated names.
   Supply exactly the concatenated, top-down, tightly packed straight RGBA8
   bytes. The host chooses how to handle out-of-range media times. Use an
   empty buffer for a scene with no media. Plan and render must use the same
   document and time.
4. Render returns the canvas in the same pixel format. All sources must
   already be in the same working color space. The CPU path uses alpha-aware bilinear
   sampling at pixel centers and rounds to 8 bits after each layer.

For C, copy operations 0, 1 and 2 select save, plan and render respectively.
Use a null destination to query byte length, then provide that capacity.
Short buffers are untouched. A render size query only returns canvas capacity.
Check the second call too. Zero means failure. JSON excludes a trailing NUL.
Keep input and destination separate. Balance each load or add_ref with release.

## Document

```json
{
  "version": 1,
  "root": {
    "size": [1920,1080],
    "duration": [5,1],
    "layers": [
      {"id":1,"source":{"solid":{"size":[1920,1080],"rgba":[20,30,40,255]}}},
      {"id":2,"source":"null","curves":{"x":[
        {"time":[0,1],"value":0,"mode":"bezier","outgoing":[0.4,0]},
        {"time":[1,1],"value":640,"mode":"bezier","incoming":[-0.4,0]}
      ]}},
      {"id":3,"parent":2,"source":{"media":{"name":"title","size":[640,80]}}}
    ]
  }
}
```

- Sizes are positive integer pixel pairs. Times are signed 32-bit numerator
  and positive 32-bit denominator in seconds. Duration is positive. Sample
  from zero inclusive to duration exclusive.
- Layers paint in array order with unique unsigned 64-bit IDs per scene.
  Optional name is retained when saving. Optional fields default to enabled true, start and source_in zero, end at
  scene duration. Each span is half-open. Source time equals scene time
  minus start plus source_in. Animation ignores source_in.
- A source can also be `{"comp":<scene>}` with a complete inline scene in the
  same shape as root. Outside its duration it contributes transparent pixels.
  A parent ID may refer to any layer in the same scene. Cycles are rejected. Parent transforms apply even
  while hidden. Opacity is local. Null layers only supply transforms.
- Curves accept x, y, anchor_x, anchor_y (pixels), scale_x, scale_y (ratios),
  rotation (clockwise degrees) and opacity (clamped to 0 through 1).
  Defaults are zero except unit scale and opacity. Apply negative anchor,
  scale, rotation, position, then parent. Keys are strictly increasing in
  layer-local time. Mode is linear by default, hold or bezier. Incoming and
  outgoing handles are [seconds offset, value offset] from the key.
- A source may be `{"ellipse":{"size":[80,80],"rgba":[120,80,255,255]}}`
  or `{"text":{"size":[640,100],"text":"Oak","font":"Sans","points":32,"rgba":[255,255,255,255]}}`.
  Text uses the Quercus text engine. Font is optional and results depend on
  installed fonts. Artwork is cached on first use, with a 256 MiB budget
  across nested scenes.
- Additional curves are source_time (absolute seconds, overriding source_in),
  exposure (−16 to 16 stops), saturation (0–8, default 1) and blur (box
  radius in source pixels, 0–128). Exposure and saturation precede blur.
- Blend is normal by default, multiply, screen or add. Optional matte consumes
  the immediately preceding layer as a canvas-space mask and hides it from
  the main stack. Use alpha, inverted_alpha, luma or inverted_luma. Luma uses
  weights 0.2126, 0.7152 and 0.0722 multiplied by alpha before inversion.
- Limits are 4096 layers per scene, 12 nested levels, 16,777,216 pixels per
  image and a conservative 384 MiB ancestor frame budget. Plan discards
  inactive layers. Transparent or offscreen active media may still be requested.

## Verification

Run `cargo test --locked -p quercus-render --lib composition` and
`cargo test --locked -p quercus-engine-rs --lib composition`. With a native
debug build and runtime libraries on the loader path, run the examples:

```sh
cc -std=c11 -Icrates/quercus-engine/include examples/c/composition.c -Ltarget/debug -lquercus_engine -o target/composition
target/composition
dotnet run --project examples/dotnet/Composition.csproj
```

The C example verifies every pixel of a 1080p frame. The .NET example
includes the source binding from bindings/Quercus.NET and exercises a
media frame, save/load and animated translation.


The .NET example can also exercise the decoder, quarter-size preview,
seeking and MP4 export with a new output path.

```sh
dotnet run --project examples/dotnet/Composition.csproj -- testdata/demo.mp4 /tmp/new-output.mp4
```
