# The desktop and browser app

The app runs on the desktop and [in a browser](https://crabslicer.org/app/), from the same code.
[development.md](development.md) says how to start it. It opens an STL, OBJ or 3MF file or one of a few samples, slices it
with OrcaSlicer's profiles, shows the lines layer by layer, and saves the G-code.

## Profiles

The brand, printer, process and filament are chosen among OrcaSlicer's own, without those of Bambu Lab. Each list can be
searched. The app loads one brand at a time, and remembers the choice. A setting that is changed gets a dot, and choosing
another process undoes the changes. What the engine does not do as the profile asks is listed below the settings.

**All objects** and **Selected object** above the settings say whose they are. Those of an object go over those of all, and
belong to it: copies have them too, and changing them can be undone. What a print has only once, such as the height of the
first layer, the skirt and the speed of travel, is only there for all. When several objects are selected, a change is for
each of them.

[Packages of the desktop app](development.md#package-the-desktop-app) have the profiles in the program. They are not in
this repository, and an app that is built without them has three generic Marlin printers.

## Projects

A 3MF file of OrcaSlicer's is opened as a project when nothing is on any plate: the models stand where they did, and are
printed with the settings of the project, whose names are shown in place of those of the profiles. Choosing another
printer, process or filament goes back to the profiles. When there are models already, those of its first plate are
added to them, its other plates go after those that are there, and the settings stay as they are.

A project with several plates has a button for each at the top of the window, with its name if it has one. One plate is
on the bed at a time, and is sliced and saved by itself. Each keeps its models, its steps to undo, and its own bed type
and start of the skirt. Only one is kept sliced, so another has to be sliced again after coming back to it. The number
and the name of the plate are in the G-code of printers that ask for them; some with two print heads go by the name. As
in OrcaSlicer, a model is on the plate where it stands, whatever the file lists, and one beside all plates is left out.
Plates cannot be added, removed or named here yet, nor can models be moved from one to another.

Of a file from another program, or for a printer of Bambu Lab, only the models are used. All is printed with the first
filament. Parts of an object are put together to one model, and keep their settings. Supports and seams that are painted
come along, and so do modifiers, parts that cut something out, and shapes that say where supports or seams should be. So
do the settings that an object has of its own, and brim ears, which are printed when the brim of the project or of their
object is Painted ears.

Heights are kept as OrcaSlicer keeps them. What is below the bed is cut off. An object that is a single part and hangs
above the bed is put down on it, unless the project says otherwise; one of several parts stays where it is. Models of
other programs all stand on the bed.

What is in the file and not used is listed below the profiles: colors, fuzzy skin, seams painted on a part that is cut
out, other filaments, models beside the plates, and models that are not to be printed. Projects cannot be saved yet.

## egui and wgpu

*Decided 1 January 2027.* The interface is built with [egui](https://github.com/emilk/egui), and the 3D view is drawn
with [wgpu](https://github.com/gfx-rs/wgpu). One Rust codebase gives both the desktop and the browser app.

A slicer is mostly a large 3D view with settings around it, so the 3D view decided it: with egui, our own wgpu drawing
goes straight into the window. [SolidCraft](https://github.com/tangency-labs/solidcraft), a CAD program, is built this
way and runs on both desktop and web.

[GPUI](https://github.com/zed-industries/gpui), which the Zed editor uses, was the alternative. It looks better from the
start and is stronger on text and layout. But we found no public way to put our own 3D drawing in its window: its
element for outside images takes only video buffers, on macOS and iOS. Its default browser build also needs nightly
Rust.

The price is that egui looks plain until it is given a design.

## What follows from it

- **The 3D view is its own crate**, on wgpu, and knows nothing about egui. The interface can then be replaced without
  rewriting the view.
- **Standard egui**, not SolidCraft's patched copy. Parts of SolidCraft's interface code may be borrowed, as it is under
  MIT or Apache-2.0. Its name, logo and interface icons are not.

## Do big previews stay smooth?

Yes, up to a few million lines. Measured 1 January 2027 on an Apple M3 Pro, drawing 2880 × 1800 pixels while the model
turns, with `extruder_idler.obj` scaled up:

| Height | Layers | Lines | Slicing | One picture, typical |
| --- | --- | --- | --- | --- |
| 150 mm | 750 | 557,260 | 0.6 s | 3.7 ms |
| 250 mm | 1,250 | 1,941,347 | 1.7 s | 10.9 ms |
| 250 mm | 3,125 | 3,862,476 | 3.5 s | 25.4 ms |

A screen that shows 60 pictures a second leaves 16.7 ms for each, so the last one is at about 40 a second. The view
always draws every line; leaving out those hidden inside the model is the obvious next gain. A line takes 24 bytes of
graphics memory. The simulation and the colors by value draw as fast, and have lines of their own, which take as much
again once they are switched on.

Slicing includes following the G-code, which is about a third of it. A move takes 52 bytes of memory.

In the browser it was tried with WebGPU, and with WebGL 2 for those without it, up to 577,686 lines. Drawing was not
timed there.

## Placing the models

- **Open** and **Samples** add a model where there is room. In a browser, the sample that the page starts with makes room
  for the first file of your own.
- **A click** selects a model, on the bed or in the list. With Shift, Ctrl or Cmd it adds one, or takes one away.
- **Clone** makes as many copies as are wanted, with the same size and rotation. If there is no room for new models, all
  are arranged anew, unless that does not help either.
- **Arrange** spreads the models over the bed, 5 mm apart. It sees each as a rectangle, and does not turn them.
- **Move** drags what is selected over the bed, or takes the X and Y of a model's middle as the printer counts them.
  **Above bed** is how high its lowest place is: below zero, the model is sunk into the bed and that much of it is cut
  off. One that hangs above the bed needs supports, and is not sliced without.
- **Rotate** turns a model around the axes of the bed, which it goes on standing on. Drag one of the three rings around
  it, which turns in steps of 5°, or 1° with Shift, or type the angles.
- **Lay flat** shows the side under the pointer, and puts it on the bed with a click. A side that another part sticks out
  past cannot be chosen.
- **Paint**, under Supports, marks on a model where it should have supports, in blue, and where not, in red. The brush
  is round, and does not reach through thin walls. The view can be turned to see a model from below. Supports have to be
  on. With the type Normal (manual) or Tree (manual), there are none but those that are asked for.
- **Box, Cylinder and Sphere**, beside the brush in the same tool, are shapes that say the same as paint. A click on a
  model puts one there. Drag it to move it over the bed, or up and down when looking from the side, and type its size,
  its place and how it is turned. It belongs to the model, and moves, turns, grows and is copied with it.
- **Paint**, under Seams, has the same brush and the same shapes for where seams should be, in teal, and where not, in
  orange. Each wall has one seam in each layer. Where nothing is marked, it goes where **Seam position** in the settings,
  under Quality, says. A shape can also say where inside of it the seam goes: in the middle, or at the left or the right
  edge, which count more than all else. Of other shapes, the one that was added last counts most, and all of them count
  more than paint.
- **Modify** puts the same shapes into a model for something else. One for **Settings** has settings of its own, for what of
  the model is inside: they are under Shape in the settings, beside those of all objects and of the one object. One for
  **Cut out** is taken out of the model. All cuts are made before the settings count. The model is see-through while this
  tool is chosen, and shapes inside can be clicked.
- **Ears** puts discs of brim under a model, where it could come off the bed, such as at a corner. A click on a model
  puts one below the pointer. Drag it to move it, and type how wide it is. It belongs to the model, and moves, turns and
  is copied with it, but keeps its width. Ears are printed when the brim is set to Painted ears, and are pale until
  then. One that touches no model is not printed, and in a hole, an ear reaches no further than the width of the brim.
  As with all brims, Simulation shows its lines, and the plain preview does not.
- **Undo** and **Redo** go through the last 100 changes to the models. Settings are not among them.

The arrow in a box over the 3D view folds it down to its title, in Prepare and in Preview.

Models turn red when part of them is outside the bed, or when they may overlap. That is judged by their outlines from
above without dents, so a model that stands in another one's dent turns red too, and can still be sliced.

**Help**, F1 or ? shows what the mouse and the keyboard do.

Each model is sliced on its own, and copies with the same size, rotation and settings only once. All are printed together, layer
by layer, and within a layer each model is finished before the next, in the same order as in OrcaSlicer. Models that
overlap are both printed in full, so there is too much plastic where they meet.

## Printers

The desktop app has a third tab, **Printer**, for printers on your network that run Klipper with Moonraker, or OctoPrint.
It sends prints to them, and shows what they are doing.

- **Add** asks for the address, and a key if the printer wants one. Each printer has its own printer profile. **Test**
  there asks the printer who it is, and changes nothing.
- **Each printer** is asked every 2 seconds for its state, progress and temperatures, for as long as the app is open. One
  that does not answer is asked every 10 seconds. The graph goes back 10 minutes, and starts anew with the app.
- **All printers** are shown at once when there is more than one.
- **The print** of the chosen printer is shown in 3D, as far as it is. The app gets the G-code from the printer for that,
  so it also works for prints that were started elsewhere. Files over 256 MB are not shown. The printer reads a little
  ahead, so the view can be some seconds early. The size of the bed comes from the G-code, or else from the printer's
  profile.
- **The tab** itself tells how far a print is, also from Prepare and Preview, and gets a red dot when a print has failed
  or a printer needs attention.
- **Print** is in Preview once there is a printer, beside **Save G-code**. It first shows the printer and whether it is
  ready, the file's name, the time and the filament, and tells when the plate was sliced for another printer profile. A
  file can also be sent without starting it. An upload can be canceled for as long as it is under way, and is then never
  started.
- **Pause, Resume and Cancel print** are beside the printer's name. Canceling asks first. Klipper does these only once it
  is warm, if it is heating up.
- **A start without an answer** is never repeated, for that could ruin a print. The app looks at what the printer does,
  and says so if it can't tell.
- **Reconnect** reads the key from the keychain again, which the app does not do by itself after a refusal.
- **The key** is in the system's keychain, and the rest is with the app's other settings. On Linux that takes a program
  such as GNOME Keyring or KWallet. Without one, only printers without a key can be added.

[CrabPrint](https://github.com/crabslicer/crabprint) talks to the printers. The browser app has no such tab: a page on
https can't reach most printers, which have only http.

## New versions

The packages of the desktop app ask GitHub for the latest release when they start, and once a day while they are open.
When there is a newer one, a button in the bar at the top says so. It opens a window with the download for the same kind
of package, and with **Remind me later**, for three days, and **Skip this version**. Nothing is installed by itself.

- GitHub sees the address of the computer, as with any visit. The app tells it neither its version nor anything else.
- **About** has a switch for it, and **Look now**, which also works when it is off.
- A build of your own does not ask. With `CRABSLICER_UPDATES` set to an address that answers as
  `https://api.github.com/repos/crabslicer/crabslicer/releases/latest` does, it asks there, which is for trying it out.
- The browser app does not ask either, as it is always the newest.

## Simulation

**Simulation** in Preview plays the G-code move by move, at 1, 5, 20 or 100 times the speed of the printer. Without it,
Preview shows whole layers.

- The moves are read from the G-code itself, by [`crabslicer-simulation`](../crates/simulation), and so is the print
  time. Both are as OrcaSlicer estimates them, without the time to heat up.
- A panel tells in words what the printer does at that moment, with the speed, flow, line, fan and place, and the lines
  of G-code around it.
- A graph in it shows the real speed from two seconds before to two seconds after. The thin line is the speed that the
  G-code asks for. In a small window there is only room for it when the legend is folded.
- **Markers** shows or hides travel, wipes, retractions and restarts, seams, and the nozzle. Seams are those of all
  layers so far, and the others those of the current layer. A seam is marked where the outer wall ends.
- Space plays and pauses, and the left and right arrows go from move to move.
- Within a move the nozzle speeds up and slows down, as the estimate has it.

## The G-code, explained

**File** in Preview opens the whole G-code in place of the settings, with what each line does beside it.

- A click on a line shows the print just after it. The up and down arrows go from line to line. While the simulation
  plays, the file follows.
- **Go to** has the start G-code, the first layer, the layer before, the end G-code, and the next layer, line type,
  change of temperature and change of the fan. Any other text can be searched for, whatever its case.
- What a move does is read from the simulation, so its length and type are right even where the line does not say them.
- A macro, such as `START_PRINT`, is only said to run in the printer, as what it does is not in the file. Commands that
  only some printers have are not explained either.

## Colors, time and filament

**Color by** gives the lines the color of their type or of one of their values, with the simulation or without. Speed has
its own button, and **More** has the others: real speed, flow, line width and height, layer time, fan, nozzle
temperature, acceleration, jerk and pressure advance. All are read from the G-code, and the scale goes from the lowest to
the highest value among the lines of the model.

- **Real speed** is the average along a line, with speeding up and slowing down. OrcaSlicer splits a line where its speed
  changes, and colors each part.
- **Layer time (logarithmic)** tells layers apart when one of them takes much longer than the others.

The legend tells how long each type of line takes, and how much filament. The filament is what the lines need, in grams,
or in metres where the profile does not say how heavy the filament is. Travel, wipes, retractions and restarts have
their time, so that all rows add up to the whole print.

## Slicing beside the interface

On the desktop, slicing has its own thread. In a browser, each slicing gets a new worker, which is handed the page's
engine ready to run. Cancelling stops the worker, and its memory goes with it. Slicing the sample crab at 220 %, which
makes 541,950 lines of G-code, took 4.4 s. In an earlier test, the page never stood still for more than 0.12 s. The
worker uses one processor core; the desktop uses them all.

## What it does not do yet

- The browser has to fetch 4.0 MB, compressed, and then the profiles.
- All models are printed together, layer by layer.
- The parts of a model from a project keep their settings, but cannot be chosen one by one. The app says how many parts
  have some, and can take those away. In OrcaSlicer, a model that comes after a modifier in the file is not changed by it;
  here it is, and the app says so.
- Most of OrcaSlicer's settings can only be had from a profile, not changed. Some that the engine lacks are shown as
  "Not yet".
- Profiles of your own cannot be opened.
- Shapes around a model are boxes, cylinders and spheres. Others only come with a project.
- In a browser, screen readers find nothing in the app: egui draws it as one picture.
- On a phone the page is the desktop's, made smaller.
- Linux and Windows have not been tried.
