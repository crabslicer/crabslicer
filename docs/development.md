# Development

You need a recent stable [Rust](https://rustup.rs).

```sh
cargo test --workspace
```

## Code style

Give code vertical space. A blank line goes between the steps of a function: around `if`, `match`, loops and other
statements of several lines, before the last expression, and between what a test sets up and what it asserts. Short lines
that belong together stay together, and so do a comment and what it is about. Fields and variants with a comment of their
own get a blank line before them.

Older code here is denser. It follows when the branches that are under way have landed, so leave it for now.

## Run the app

```sh
./crates/app/get-profiles.sh
cargo run --release -p crabslicer-app -- tests/data/extruder_idler.obj
```

The script fetches OrcaSlicer's source into `reference/src` the first time, and packs the profiles of each brand into one
file in `target/profiles`. The app looks for a folder `profiles` beside the program or one folder up, or where
`CRABSLICER_PROFILES` says. Without it, there are only a few generic printers.

To have them in the program itself, which then needs no folder, name the folder when building. They take 1 MB:

```sh
CRABSLICER_BUILD_PROFILES=target/profiles cargo build --release -p crabslicer-app
```

The window of licences, which About opens, has those of the libraries only when it is told where they are. Name the target
that you build for:

```sh
python3 packaging/licences.py --json aarch64-apple-darwin > target/licences.json
CRABSLICER_BUILD_LICENCES=target/licences.json cargo build --release -p crabslicer-app
```

Profiles from a folder that `CRABSLICER_PROFILES` names go before those in the program, and those go before a folder
near it.

For the browser, and any web server:

```sh
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version 0.2.130
./crates/app/build-web.sh
python3 -m http.server 8377 --directory target/app-web
```

`target/app-web` is only files, so any web host will do, in any folder. Every push to `main` that passes the tests is
published to [the app's page](https://crabslicer.org/app/). The engine builds for `wasm32-unknown-unknown`
without the `parallel` feature.

[app.md](app.md) tells how the app is made.

## Package the desktop app

Each of these runs on its own system, and puts its packages with their checksums into `target/packages`. The profiles are
in the program, and the licences of everything in it are in the app and beside it.

| | Makes | Needs |
|---|---|---|
| `packaging/macos.sh` | A disk image, for Apple and Intel processors | `rustup target add aarch64-apple-darwin x86_64-apple-darwin` |
| `packaging/windows.sh` | An installer and a zip, for x64 | Git's shell, Python and WiX 5: `dotnet tool install --global wix --version 5.0.2` |
| `packaging/linux.sh` | An AppImage, for x86_64 | Python, and a system that is as old as the oldest it should run on |

[GitHub Actions](../.github/workflows/desktop.yml) does the same when started by hand. It first runs all tests on each
system with `packaging/test.sh`, built as the packages are. Then it makes the packages, opens each app to see that it
stays open, and keeps them for two weeks.

To make a release:

1. Set the version in `Cargo.toml`, run `cargo check` so that `Cargo.lock` has it too, and push both.
2. Push a tag with the same version, such as `v0.1.0`. GitHub Actions then makes a draft of a release with the packages.
3. Look at the draft [among the releases](https://github.com/crabslicer/crabslicer/releases), write what is new, and
   publish it.

The names of the files stay the same, so `https://github.com/crabslicer/crabslicer/releases/latest/download/` followed by
a name, such as `crabslicer-macos-universal.dmg`, always gives the one of the latest release.

None of the packages are signed yet, so macOS and Windows warn about them, or refuse to open them until they are allowed
in the system's settings. That and links on the download page are
[still to come](https://github.com/crabslicer/crabslicer/issues/19).

## Compare with OrcaSlicer

This builds OrcaSlicer's own code and compares its output with the port's. On macOS with Homebrew:

```sh
brew install boost tbb eigen cereal
./reference/build.sh
cargo run --release -p crabslicer-conformance -- compare reference/build/slice_mesh tests/data/*.obj tests/data/stl/*.stl
cargo run --release -p crabslicer-conformance --features system-math -- clip reference/build/clip 400
cargo run --release -p crabslicer-conformance -- profiles reference/build/profiles reference/src/resources/profiles
cargo run --release -p crabslicer-conformance --features system-math -- whole reference/build/slice_mesh reference/src/resources/profiles tests/data/bridge.obj
cargo run --release -p crabslicer-conformance --features system-math -- times reference/build/times reference/src/resources/profiles tests/data/bridge.obj 3000
```

The script fetches OrcaSlicer 2.5.5 and compiles only the parts it needs. On another system, set `DEPS_PREFIX` to where
the libraries are; only macOS has been tried so far.

`./reference/build-project.sh` builds one more program, which needs `brew install openssl@3` too. It makes up 3MF projects
and reads them, both with OrcaSlicer's own code:

```sh
mkdir -p target/projects
for n in $(seq 200); do ./reference/build/project write $n target/projects/$n.3mf; done
cargo run --release -p crabslicer-conformance -- projects reference/build/project target/projects/*.3mf
```

- **`projects`** compares every number that is read from them: the meshes, where each part of each copy is, which
  supports and seams are painted, brim ears, settings, the plates with theirs, which copies are on each, and how far
  each copy is moved up or down when it is opened.
- **`compare`** slices each model 544 ways: upright, turned, cut exactly along flat faces, with triangles missing or
  flipped, torn into loose triangles, overlapping themselves, grown and shrunk, with tops, bottoms and bridges found for
  different walls and settings. Then, each with classic and with Arachne walls: 24 kinds of walls, 38 kinds of solid
  layers and infill, and all the way to G-code with 38 sets of settings, for the model alone and for six copies of three
  objects. Then supports with 81 sets of settings, 39 of them trees and 32 with a raft, each layer's areas and lines,
  and G-code with supports with 29 sets, 12 of them trees and 7 with a raft. Last, 33 more kinds of supports where
  random parts of the model are painted or blocked and shapes ask for the same, 20 of them trees, 3 with a raft and 6
  mirrored after they were painted. Cases that OrcaSlicer gives up on, since the model is too far from the origin, are
  counted and left out.
- **`clip`** unites, cuts and offsets random polygons that cross themselves and each other, and finds the surfaces and
  walls of random layers and the shapes of supports, 5,000 a round.
- **`profiles`** reads every profile, and fills in the G-code of each printer.
- **`whole`** makes a print of the model with every printer, each with a quality and a filament that go with it, and
  compares all of the G-code. The original works out its own layers from the height of the model. A third of the prints
  have several objects of different heights, a third have supports, a fifth have a raft, and a fourth have objects with
  settings of their own. A seventh of the models are sunk into the bed, and a seventh hang above it. In a third, seams
  are painted or asked for with shapes, which `SEAMS=all` does in every one and `SEAMS=none` in none. All five
  positions of seams take turns. `ONLY="their own settings"` takes those, `ONLY=Voron` takes only the printers with that in
  their name, and `EVERY=10` every tenth.
- **`parts`**, **`regions`** and **`prints`** put random parts together to objects, with cuts and modifiers: how they are
  split into regions, all lines of those, and the G-code of up to three such objects with supports, rafts and settings of
  their own. They take the number of rounds before the models, and `ONLY=7` is round 7 alone. `regions` and `prints` need
  the folder of the profiles too.
- **`times`** follows that G-code for every printer, and then as many random ones as asked for, and compares every move
  with its speed and its time. `ONLY="random 7"` is that one alone.

The original is built with small changes, so that exact ties, and rounding on ARM, come out the same way every time.
[porting.md](porting.md) explains those.

## See what a new OrcaSlicer changes

For a later version, such as 2.6.0, this tells what changed since the version that the port is of, in what is ported:
functions, settings, tests and profiles. It is the first step of [moving to a new release](upgrading.md).

```sh
./reference/changes.py v2.6.0 > target/changes.md
./reference/changes.py v2.6.0 --diff make_expolygons
```

That says what the code is like. To see what it does, build the reference of both versions, each in a folder of its own,
and compare them with each other. For each case it counts the layers that are identical, in another order, the same shape
with other points on straight lines, the same but for rounding, and different:

```sh
cargo run --release -p crabslicer-conformance -- versions old/build/slice_mesh new/build/slice_mesh tests/data/*.obj
```

The first writes a report, and the second shows the changes in the functions with that in their name. `--since` compares
with another version than the usual one. It needs Python 3.9 or newer, and the first time it fetches both versions, about
150 MB each.

It knows what is ported from the `Ported from OrcaSlicer` lines at the top of the Rust files. So name the file there, and
the functions if it is only some of them. Comments, spaces and `#include`s do not count as changes. What a function calls
in files that no line names is not looked at, and neither is the other branch of an `#if`.
