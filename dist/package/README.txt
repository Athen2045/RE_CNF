RE:LARP (release build) for GTA VI, Xbox Series files you supply from your own copy.
A modified version of CNF larp. Source: https://github.com/Athen2045/RE_CNF (GPL-3.0-or-later).

1. configure.cmd   once: asks for the game's folder (the one with game_scarlett_master.exe)
                   and the output size, and offers to download DLSS, Streamline and FSR
                   (below). Run it again to change the size (Enter keeps it) or to download
                   what was left out; the folder is asked for only while none is set
                   (configure.cmd -GameDir D:\GTA6 names another). The folder and the size
                   go into options.ini. On an NVIDIA
                   card it also puts the driver setting the game needs (below) into the
                   driver's profile for bin\larp.exe, asking for administrator rights once.
2. series-x.cmd    starts the game; it sees an Xbox Series X.
   series-s.cmd    the same, as an Xbox Series S.
                   Either keeps the intro video with -Intro: series-x.cmd -Intro

options.ini        the game's folder, the frame-rate cap, the output size, the game's budget for
                   streamed textures (lower it for a card whose memory fills) and the add-ons you
                   bought on your own Xbox account (none by default; name them by hand); read at
                   each launch, the file explains each line and every line can be changed by hand.

Gamepads: Xbox pads, and DualShock 4 and DualSense pads over USB or Bluetooth.

Mouse and keyboard: on while bindings.ini sits beside options.ini (delete or rename it for pads
only). WASD moves, the mouse aims 1:1 through the game's own camera, left click shoots, right click
aims, Shift sprints; bindings.ini lists every key and the aim's speed. On the game's menus and map
the cursor shows: hover selects, left click is A, right click is back, the wheel scrolls; on the map
drag to pan, the wheel zooms, a click sets a waypoint. The weapon wheel takes the mouse as a stick.

In the game: F9 goes through the FPS counter's sizes (simple, full, off). F10 opens the settings
menu: arrows, a pad or the mouse; each option says under the list what it does, and changes are kept
for the next launch. The resolution and the frame rate limit are set in options.ini instead.
The menu's font is Archivo (Copyright 2020 The Archivo Project Authors, SIL Open Font License 1.1,
https://openfontlicense.org).

DLSS, Streamline and FSR are NVIDIA's and AMD's own libraries and are not in this package.
configure.cmd asks whether to download each from their repositories on GitHub, into bin\dlss,
bin\streamline and bin\fsr: DLSS (upscaling, RTX cards, about 59 MB), Streamline (DLSS frame
generation, RTX 40 and 50 cards; a 276 MB archive of which 10 MB is kept) and FSR (upscaling and
frame generation, any card, about 84 MB). A set that is there is not asked about again; one left
out is asked about the next time configure.cmd runs. The game starts without them: without DLSS
and FSR it uses its own upscaler; without Streamline there is no DLSS frame generation (FSR's
works on any card).

NVIDIA's driver needs one setting for this program (0x001ABC0F with bit 0x40000000, a larger heap
for shaders), the one otherwise set by hand with NVIDIA Profile Inspector. Only an administrator
can write the driver's settings, so where it is not there configure.cmd asks, and Windows then
asks for administrator rights for that one step (bin\larp.exe nvprofile). Once written it stays
with the driver; a profile made by hand for larp.exe is used as it is. The game checks it at each
start: logs\play.log says "the shader heap setting is set", or that it is not.

What runs write stays here: cache\ (translated shaders, made during the first runs, so the first
loads are slow), data\ (the game's saves and settings), logs\play.log. To hand on a problem:
logs\play.log. bin\ is the program; BUILD.txt says which build it is.

To update: unpack the new package into a new folder and move data\ (and cache\, bin\dlss,
bin\streamline and bin\fsr, so nothing is made or downloaded again) over. options.ini comes with
the package, so set your values again: configure.cmd asks for the folder and the size; the rest
by hand.

Needs Windows 10/11 x64 and an NVIDIA card with a current driver.

Credits: VIctory by Marvisak and contributors (the base, GPL-3.0-or-later); CNF larp, whose
release package this one follows; Darner by TrustNo1 (mouse and keyboard). See the source
repository's README for the full list. Licence: GPL-3.0-or-later.
