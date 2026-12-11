# DualSense PS5 Parity for LARP (CNF)

This patch adds PS5 save support and PS5-style DualSense behaviour to the
Xbox build running in CNF.

| Feature | What you get |
|---|---|
| **PS5 saves** | Your decrypted PS5 saves (for example, extracted with Garlic Saves) show up under Load Game |
| **DualSense icons** | PlayStation button prompts in game |
| **Adaptive triggers** | The PS5 build's own trigger effects, including the R2 throttle notch |
| **Haptics** | The PS5's haptics, using the PS5 build's engine and vehicle settings |
| **Rumble** | The PS5's motor levels (sparse in cars, spikes in crashes, none on guns) |
| **Light bar** | Off until the game sets it (police pursuit red/blue); only the player 1 LED is lit |
| **Touchpad / Create** | Clicking the touchpad opens the map; Create does nothing in game, as on the PS5 |

Everything was checked against the PS5 build's code and recordings from a real
PS5, not tuned by feel.

**Tested with** a DualSense Edge over USB and the Xbox Series build with hash
`b99f876b…`. Haptics use the controller's USB audio. Bluetooth testing is pending.

---

## What is in this zip

```
README.md               this file
source-files\           the changed source files; copy them over the CNF source
VI Save Transfer\       the save transfer app (PS5 saves to LARP and back)
```

---

## Setup (one time)

### USB controller speaker

The onboard speaker plays the mono controller mix on USB channel 2, including police dispatch when the speaker route is active. The grip actuators continue to use channels 3–4. Run with a wired DualSense or Edge using a four-channel USB playback endpoint.

Set `LARP_DS_SPEAKER=0` in the launch environment to disable controller speaker routing. `LARP_DS_SPEAKER_GAIN` adjusts only the speaker level in dB, with a default of −6 and a range of −24 to +6. Restart the runner after changing either value.

### Step 1: Install the build tools

1. **Visual Studio Build Tools.** Download "Build Tools for Visual Studio" from
   https://visualstudio.microsoft.com/downloads/ (under "Tools for Visual Studio").
   In the installer, tick **"Desktop development with C++"**, install, then reboot.
2. **Rust.** Download the Rust installer from https://rustup.rs, run it, and press
   Enter to accept the defaults. The source pins the Rust version it needs.
Open a new PowerShell and check that each of these prints a version:

```
rustc --version
cargo --version
```

### Step 2: Get CNF

You need **both** files from the same CNF release:

- `src.zip`: the source code. Extract it to a folder; below this is called the **source folder**.
- `larp.zip`: the program. Extract it somewhere else and run its `configure.cmd`
  once, as CNF's own instructions say. Below this is called the **CNF folder**.

The patch was made for CNF built from commit `67a25de` (the `BUILD.txt` in the
CNF folder shows the commit).

### Step 3: Add the patch to the source

Copy **everything inside `source-files\`** (`apps`, `crates` and `Cargo.lock`)
into the source folder. Say **yes to replace** every file.

Afterwards, this folder must exist:

```
<source folder>\crates\larp-hle\src\modules\gameinput\dualsense\
```

### Step 4: Build

1. Open the source folder in Explorer, type `powershell` in the address bar, and press Enter.
2. Run:

   ```
   cargo build --release -p larp
   ```

3. When it finishes with "Finished `release` profile" and no red `error:` lines,
   copy the built runner from `<source folder>\target\release` into
   `<CNF folder>\bin`, replacing the installed runner.

### Step 5: Configure the launcher

Open `<CNF folder>\bin\launch.ps1` in Notepad. Under this line:

```
$env:LARP_FRAME_RATE = $opt['frame_rate']
```

add these two lines, then save the file:

```
$env:LARP_PATCH = "0x28d0d60=31c0c3:ffc9f7c1"
$env:LARP_PROMPTS = "playstation"
```

- `LARP_PATCH` lets the game load the PS5 saves.
- `LARP_PROMPTS` turns on the PlayStation button icons.

The DualSense features switch on when a DualSense is connected. With one
DualSense connected, hold R2 at the driving detent to use the unscaled route
speed where the title supplies one. Press through the detent to request full
throttle.

### Step 6: Set up Windows sound

The haptics are sent as audio to the controller. Windows lists the controller as
an output device called **"Speakers (DualSense Wireless Controller)"** (or
"DualSense Edge").

- Set that device's volume to **100%** and make sure it is **not muted**.
  Windows may scale the haptics with that volume.
- Keep your normal speakers or headphones as the **default** output, so game
  sound doesn't go to the controller.

### Step 7: Play

Plug the DualSense in by USB and launch with `series-x.cmd` (or `series-s.cmd`)
in the CNF folder.

To check that everything is on, open `<CNF folder>\logs\play.log`. Near the top it should show:

```
prompts        PlayStation symbols: hook placed
DualSense: trigger effects and light bar: as on the PS5 while a DualSense is connected
DualSense: connected; the PS5 build's triggers, light bar, rumble and haptics
DualSense: haptics: playing on "Speakers (DualSense ...)"
```

If the `DualSense:` lines are missing, the patch is missing from the runner you
are running: redo steps 3 and 4.

---

## Bringing over PS5 saves

1. **Decrypt** your PS5 save, for example with Garlic Saves on a jailbroken
   PS5. Select the decrypted export folder containing the save metadata and archive.
2. **Open VI Save Transfer** and set the folders under **Options**: the CNF
   save folder (choosing the CNF folder itself works; it finds the slots), the
   folder with your decrypted PS5 saves, and the output folders. PS5 to LARP
   writes into the CNF save folder by default.

   The CNF save folder appears after the game has saved once in LARP.
3. **Go to PS5 to LARP**, tick the saves you want and press **Convert**. Each gets
   a free slot; existing slots are never overwritten.
4. **Launch the game** and go to Pause > Load Game. The PS5 save is listed there.

To go the other way, use **LARP to PS5**: it writes decrypted PS5 save folders
for GarlicTransfer to encrypt and upload. Slots the game itself has saved can't
be converted yet (the app shows them greyed out). See the app's README.txt for
details. A save from a different game
update than your Xbox build will say "Couldn't load".

---

## Optional settings

Add any of these to `launch.ps1` the same way as in step 5:

| Line | What it does |
|---|---|
| `$env:LARP_DUALSENSE = "0"` | Turns the PS5 DualSense behaviour off; the controller then works like any other pad |
| `$env:LARP_PROMPTS = "keys"` | Keyboard key caps instead of PlayStation icons (remove the line for Xbox icons) |
| `$env:LARP_DS_LOG = "1"` | Writes what is sent to the controller into play.log four times a second (for bug reports) |
| `$env:LARP_DS_RECORD = "1"` | Records the first six minutes of haptics to `dualsense_haptics.wav` in the CNF folder (for bug reports) |
| `$env:LARP_HAPTICS_GAIN_DB = "3"` | Adds 3 dB to USB grip haptics. The default is 0 dB of extra gain, with a range of −24 to +24 dB. Use a negative value to reduce it. |
| `$env:LARP_HAPTICS_PS5_LAYERS = "0"` | Disables the extra PS5 road haptics layers. They are enabled by default while compatible USB playback is active. |
| `$env:LARP_DS_SPEED_LIMITER = "0"` | Turns off the Adaptive Speed Limiter and the R2 notch, like switching Adaptive Speed Limiter off in the PS5's controller settings |

---

## Troubleshooting

- **The build fails:** copy the first red `error:` line. It is almost always a
  missing tool from step 1.
- **"prompts … unknown build, cannot place hook":** your installed game is a different
  version from the one this was made for (`b99f876b…`).
- **No haptics, but triggers and rumble work:** check step 6, and that the
  controller is plugged in by USB.
- **The light bar is blue at launch, and Create opens the map:** the patch is not
  in the build; see the log check in step 7.

---

## For developers: what changed in the CNF source

The files in `source-files\` replace or add to the CNF source:

| Area | Files |
|---|---|
| PS5 saves (`LARP_PATCH`) and the launch hooks | `apps/larp/src/run.rs` |
| PlayStation icons | `crates/larp-core/src/{lib,pad}.rs`, `crates/larp-formats/src/{lib,gfx}.rs`, `crates/larp-game/Cargo.toml`, `crates/larp-game/src/{lib,prompts}.rs`, `crates/larp-game/src/prompts/{font,hook,playstation}.rs`, `crates/larp-loader/src/{lib,windows}.rs` |
| DualSense (new module) | `crates/larp-hle/src/modules/gameinput/dualsense/` (mod, haptics, limiter, notch, rumble, speaker, trigger, vehicle, watch) |
| DualSense hookup | `crates/larp-hle/Cargo.toml`, `crates/larp-hle/src/modules/{gameinput,d3d12x,kernel,lifecycle}.rs`, `crates/larp-hle/src/modules/gameinput/sdl.rs` |
| Lock file | `Cargo.lock` (adds `windows` to larp-hle's dependencies) |

The DualSense module has offline tests, including all 26 trigger effects
captured from a PS5. Its doc comments name the game addresses it hooks.
