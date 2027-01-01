# Moving to a new OrcaSlicer

CrabSlicer is a port of one version of OrcaSlicer at a time. This is how to move it to a later one, without reading
everything again.

## Which releases

- **Only stable ones.** No betas and no nightly builds.
- **Small ones together**, every month or two. 2.5.5 changed 12 of the 58 files that were ported.
- **A big one once its first fixes are out.** 2.5.0 changed all 58, and was followed by five fixes in seven weeks.
- **One version at a time.** The old one is not kept up after a move.

Every Monday, a [GitHub Action](../.github/workflows/new-release.yml) looks for a new stable release, and opens an issue
with the report of step 1. It opens no second one while an issue for a move is open, so look for a later release before
you start. GitHub stops such a schedule when nothing has happened in the repository for 60 days; then it has to be turned
on again under Actions.

## The steps

`main` stays whole on the old version until the end. The work is on a branch of its own, such as `orca-2.6`, in a worktree
beside it, so that the old reference stays there to compare with.

### 1. See what changed

```sh
./reference/changes.py v2.6.0 > target/changes.md
./reference/changes.py v2.6.0 --diff make_expolygons
```

The first writes a report on what is ported: functions, settings, tests and profiles. The second shows the changes in the
functions with that in their name. See [development.md](development.md#see-what-a-new-orcaslicer-changes).

### 2. Build the new reference

```sh
./reference/version.py v2.6.0
./reference/build.sh
```

`version.py` sets the version wherever it is told, but not in the `Ported from` lines. `build.sh` gets that version and
builds it.

OrcaSlicer's code is changed in a few places for the comparison. Before building, [`fits.sh`](../reference/fits.sh) looks
whether each is still as it was, and stops if not. Don't just put the new number in: look at the code first. A new
`std::sort` matters when two things can be equal and their order changes the result, and so does a new
`std::unordered_map` that is gone through in its own order.

### 3. Compare the two OrcaSlicers

```sh
cargo run --release -p crabslicer-conformance -- versions ../old/reference/build/slice_mesh reference/build/slice_mesh tests/data/*.obj
```

This shows which stages give other results, before any of our code is touched. A stage that gives the same needs no port,
only a look at its differences. Settings that are new in OrcaSlicer may be off in this comparison, so it does not show
what they do.

### 4. Sort the changes

Each change in the report is one of these. Write down which, in the issue or the pull request:

- **Port it**: the result changes.
- **No effect**: renamed, moved or faster, with the same result.
- **Not ours**: in a part that is not ported, or only for the interface.
- **Later**: a new feature. It gets an issue, and a rule in `crates/profiles/src/supported.rs`, so that `Plan::changes`
  tells that it is missing. A new setting that most profiles give comes before one that few do.

### 5. Port, one stage at a time

From the bottom up: `clipper`, `slicing` and its surfaces, `toolpaths`, `gcode`, `simulation`, `profiles`. For each:

1. Update the code, and OrcaSlicer's tests for it.
2. Compare that stage with the new reference, until nothing differs. `ONLY=walls` takes only the cases with that in their
   name.
3. Change the version in its `Ported from` lines. `./reference/version.py` tells how many files are left.
4. Commit, and tick the stage in the issue.

### 6. Compare everything

Each of these finds what the others miss, so run them all, and in full. They take a processor core or more for minutes:
run one at a time.

| | What it found in the move to 2.5.5 |
|---|---|
| OrcaSlicer's own tests | A crash in Arachne, and extra filament after a retraction of no length |
| `compare`, all models | Most of it, stage by stage |
| `whole`, all models with every printer | Islands on the same point, and a sum that was rounded in another order |
| `clip`, 400 rounds | Pieces of wall exactly 0.0001 mm long. It was 2 cases of 2,000,000: 4 rounds showed nothing |
| `profiles` and `times` | Nothing more |

[development.md](development.md#compare-with-orcaslicer) has the commands. Where two things are equal but for the last
digit, look at how the C++ rounds: the order of a sum, `float` or `double`, and whether a constant such as `1e-4 / 1e-6`
is what it seems. That one is 100.00000000000001.

### 7. Measure, and update the numbers

Slice a few models with the [`speed` example](development.md#run-the-app) on the old and the new, with nothing else
running. Then update these, with what was counted and not with what it should be:

- the table in the README
- the speeds in `docs/app.md`
- the list of tests, and where the port differs on purpose, in `docs/porting.md`
- the bugs in `docs/orcaslicer-bugs.md` that the new version has fixed

[The website](https://github.com/crabslicer/crabslicer.github.io) repeats them. Prepare a pull request there, and merge it
after the one here:

- the version, in [`src/data/site.ts`](https://github.com/crabslicer/crabslicer.github.io/blob/main/src/data/site.ts)
- what works, in [`src/data/features.ts`](https://github.com/crabslicer/crabslicer.github.io/blob/main/src/data/features.ts)
- the table and the speeds on [the front page](https://github.com/crabslicer/crabslicer.github.io/blob/main/src/pages/index.astro), CrabSlicer in numbers on
  [the page about what works](https://github.com/crabslicer/crabslicer.github.io/blob/main/src/pages/compatibility/index.astro), and the speeds on
  [the page about the desktop app](https://github.com/crabslicer/crabslicer.github.io/blob/main/src/pages/desktop/index.astro)

### 8. Merge

Bring `main` into the branch, run the tests, and merge. Pushing `main` publishes the app. Then merge the pull
request of the website, remove the branch, and close the issue.
