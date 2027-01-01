# Development

You need a recent stable [Rust](https://rustup.rs).

```sh
cargo test --workspace
```

## Run the demo

You also need [Bun](https://bun.sh).

```sh
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version 0.2.130
cd web
bun install
bun run dev
```

The first time, this also fetches OrcaSlicer's source into `reference/src`, for its profiles. `web/pack-profiles.mjs`
puts those of each brand in one file, and the page loads the one it needs.

`bun run build` puts the finished page in `web/dist`. It is only files, so any web host will do, in any folder. Every
push to `main` that passes the tests is published to [the demo's page](https://srs.github.io/crabslicer/).

The engine builds for `wasm32-unknown-unknown` without the `parallel` feature.

## Run the app

The [desktop and browser app](app.md) is a first test.

```sh
cargo run --release -p crabslicer-app -- tests/data/extruder_idler.obj
```

For the browser, with the same `wasm-bindgen` as the demo, and any web server:

```sh
./crates/app/build-web.sh
python3 -m http.server 8377 --directory target/app-web
```

This measures slicing and drawing, here for a model scaled to 250 mm high with layers of 0.2 mm:

```sh
cargo run --release -p crabslicer-app --example speed -- tests/data/extruder_idler.obj 250 0.2
```

## Compare with OrcaSlicer

This builds OrcaSlicer's own code and compares its output with the port's. On macOS with Homebrew:

```sh
brew install boost tbb eigen cereal
./reference/build.sh
cargo run --release -p crabslicer-conformance -- compare reference/build/slice_mesh tests/data/*.obj tests/data/stl/*.stl
cargo run --release -p crabslicer-conformance --features system-math -- clip reference/build/clip 400
cargo run --release -p crabslicer-conformance -- profiles reference/build/profiles reference/src/resources/profiles
cargo run --release -p crabslicer-conformance --features system-math -- whole reference/build/slice_mesh reference/src/resources/profiles tests/data/bridge.obj
```

The script fetches OrcaSlicer 2.4.2 and compiles only the parts it needs. On another system, set `DEPS_PREFIX` to where
the libraries are; only macOS has been tried so far.

- **`compare`** slices each model 114 ways: upright, turned, cut exactly along flat faces, with triangles missing or
  flipped, torn into loose triangles, overlapping themselves, grown and shrunk, with tops, bottoms and bridges found for
  different walls and settings, with walls of 21 kinds, with 34 kinds of solid layers and infill, and
  all the way to G-code with 18 sets of settings.
- **`clip`** unites, cuts and offsets random polygons that cross themselves and each other, and finds the surfaces and
  walls of random layers, 5,000 a round.
- **`profiles`** reads every profile, and fills in the G-code of each printer.
- **`whole`** makes a print of the model with every printer, each with a quality and a filament that go with it, and
  compares all of the G-code. `ONLY=Voron` takes only the printers with that in their name, and `EVERY=10` every tenth.

The original is built with small changes, so that exact ties, and rounding on ARM, come out the same way every time.
[porting.md](porting.md) explains those.
