# The MCP server and the slicing service

*Proposed 1 January 2027. Nothing of this is built yet.*

Two ways to slice from other programs: an MCP server for AI assistants, and a service over HTTP for everything else.
Both are thin, and share one crate that does the work.

## One crate for the whole job

From a file to G-code is now `slice` in the app (`crates/app/src/job.rs`), beside what it needs: the choice of profiles,
the changed settings and the place on the bed. They move to a crate of their own, `crabslicer-job`, which the app, the
MCP server and the service all use. It follows the [rules for the engine
crates](porting.md#rules-for-the-engine-crates).

It gives the G-code, the layers, what the engine did otherwise than the profile asks (`Plan::changes`), and errors that
a program can tell apart. The lines to draw stay with the app.

## MCP server

A program that an assistant starts on your own computer, and talks to over stdin and stdout. It has six tools:

| Tool | What it does |
|---|---|
| `find_profiles` | Searches the printers, and the processes and filaments that go with one. |
| `describe_settings` | Lists the settings that can be changed, with their units, limits and values. |
| `inspect_model` | Tells the size of a model, its triangles, whether it fits on the bed, and which flat sides it can lie on. |
| `slice_model` | Takes a model, profiles, changed settings and a place on the bed. Writes the G-code to a file. |
| `compare_slices` | Slices a model in up to eight ways, and sets their print times and filament side by side. |
| `preview_layers` | Draws the model or one of its layers, so that the assistant can look at its own work. |

- **G-code stays out of the conversation.** It is far too long. `slice_model` answers with where the file is, the print
  time, the filament, the number of layers, and the warnings.
- **`Plan::changes` is always in the answer.** Otherwise an assistant may promise supports that were never made.
- **Errors say what to do next**, such as "the printer reaches 180 mm, and the model is 190 mm high".
- **Only the folders it was given.** It reads and writes nowhere else, and does not replace a file unless told to.
- **Only tools.** Profiles could be MCP resources too, but there are thousands, and a search finds the right one sooner.
- **No sessions.** MCP took them out in its [version of 28 July 2026][changelog]. Each call names its model, by path or
  ID.
- **No long-running tasks**, which that version made an extension. The largest slicing in [app.md](app.md) took 2.3 s. A
  plain call that reports progress and can be cancelled is enough.

It does not send anything to a printer. Nobody has printed with CrabSlicer yet, and starting a printer from a
conversation needs a design of its own, where a person says yes.

[`rmcp`](https://crates.io/crates/rmcp), the official library for Rust, is the first choice. It is under Apache-2.0, and
does both stdin and HTTP. Still to check: how far it supports the version above.

## Slicing service

```text
POST   /v1/models              an STL or OBJ file; gives an ID made from its content
GET    /v1/profiles?search=    printers, processes and filaments
POST   /v1/slices              a model's ID, profiles, changed settings and a place; gives the ID of a job
GET    /v1/slices/{id}         how far it is, and then the summary and warnings, or the error
GET    /v1/slices/{id}/gcode   the G-code
DELETE /v1/slices/{id}         cancels the job, or deletes its result
GET    /source                 where to get the source of this version
```

To slice a model:

```json
{
  "model": "sha256:…",
  "printer": "…",
  "process": "…",
  "filament": "…",
  "settings": { "layer_height": "0.16", "wall_loops": "3" },
  "placement": { "scale": 100, "turn": [0, 0, 90], "at": [0, 0] },
  "time": "2027-01-01T12:00:00"
}
```

Profiles go by their names, and settings are written as in OrcaSlicer's profiles. `placement` is in percent, degrees and
millimetres from the middle of the bed, as in the app. With `?wait=10` the answer waits up to ten seconds for the job to
finish, so that most programs need only ask once.

- **One program.** It has a queue with a limit, a few workers, and files that are deleted after a while. No database and
  no separate queue until one computer is too small. When the queue is full, it says so and when to try again.
- **The same job is done once.** Models, settings, profiles, the time and the version of the engine decide the G-code,
  so together they are the key to a finished one. The time is in the request because a printer's own G-code may ask for
  it.
- **Files from strangers.** There are limits on the size of the file, triangles, layers, time and memory. A public
  service runs each job in a process of its own: `is_cancelled` stops a slow job, but not one that takes all of the
  memory.
- **Who may use it.** It listens only to its own computer unless told otherwise, and then it wants a token.
- **The licence.** Under the AGPL, those who use a changed version over a network must be offered its source. `/source`
  does that.

MCP over HTTP can come later, as `/mcp` in the same program: the same tools, with the IDs of models instead of paths.

## In what order

1. `crabslicer-job`, with the app moved over to it.
2. The MCP server with `find_profiles`, `describe_settings`, `inspect_model` and `slice_model`.
3. `compare_slices` and `preview_layers`.
4. The service, and then MCP over HTTP.

## Not settled yet

- **Drawing on a server.** `crabslicer-view` needs a graphics card, or a program that stands in for one, which has not
  been tried.
- **Where the profiles come from.** They are not in this repository, and the MCP server must find them when it is
  installed: packed with it, or fetched the first time.
- **The limits** for files, memory and time, which have to be measured.

[changelog]: https://modelcontextprotocol.io/specification/2026-07-28/changelog
