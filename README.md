# <img src="assets/logo-256.png" width="40" alt=""> Paracausal

Called Limiter before version 1.0.0.

A Windows desktop app for testing how Destiny 2 reacts to network problems. It can block, delay and replay the game's traffic by port group (3074, 27K, 30K, 7500). It also has loadout swap macros, Game Pause, timers, an overlay, a crosshair and an AutoHotkey script manager.

Everything runs on your PC: no sign-in, no uploads, no automatic updates. The app makes no internet requests of its own, with two exceptions, both only to Bungie:

- Six small pictures of the guns that 75 Damage uses, once, without a key. See [Gun pictures](#gun-pictures).
- Only if you turn on Bungie lookups and have your own Bungie API key: your activity, fireteam and recent runs (`www.bungie.net`, and `stats.bungie.net` for the details of a run). See [Bungie lookups](#bungie-lookups-optional).

> **Not everything has been measured.** The features were tried in the game and work, but not every block, resolution and setting was checked on its own. See [STATUS.txt](STATUS.txt).

> **Your account is at risk.** Changing game traffic can get an account banned. Use it at your own risk.

## What you need

- Windows 11, 64-bit (x64).
- Administrator rights, to capture traffic. Windows asks for them each time the app starts.
- `WinDivert.dll` and `WinDivert64.sys` (version 2.2, x64) in a folder named `windivert` beside the program:

```
paracausal.exe
windivert\
    WinDivert.dll
    WinDivert64.sys
```

- A folder that can be written, such as one in your documents. The app keeps its data beside the program, see [Your data](#your-data).

- AutoHotkey, only if you want to run scripts. **Scripts started by the app also run as administrator**, so only add scripts you trust.

## First use

1. Start `paracausal.exe` and choose **Yes** when Windows asks.
2. Check the title bar: **Driver** and **Admin** must not be red. Hover over them for the details.
3. Set your keys on the Keybinds page. **No keybinds are set by default.**

Keybinds only work while Destiny is in front, unless you turn on Background binds. The Game Pause keybind always works. The Help page, opened from the title bar, describes every module.

The sidebar shows the pages with icons and names. **Collapse** at its bottom reduces it to icons and makes the window narrower. Click the same icon to show the names again. The app remembers your choice.

**Search** at the top of the sidebar, or Ctrl+F, finds pages, settings, modules and keybinds. Choose a result with the mouse or the arrow keys and Enter, and the app goes there and flashes it.

## Loadout positions

Every swap finds the loadout slots on your screen by itself when the loadout page opens. You do not have to set anything. It only clicks once it has seen the page. If the page does not appear, it presses the loadout key again, at most 3 times in all. It gives up after 5 to 6 seconds. Then nothing is clicked and the ports are released. The message, also on the Swaps page, says which step failed. If the app did not recognise the inventory, it leaves it alone, and the message says that it may still be open.

If a swap says that it did not find them, go to **Swaps > Advanced** and click **Test detection** with a character loaded in Destiny. It opens the loadout page, shows how many slots, columns and rows it found, and never clicks. On the same page you can capture click points by hand with **Edit** or **Capture all**, for each profile. They are only used if the detection fails.

## Swap pace

**Swaps > Timing > Next click** sets what a swap waits for before its next click, for each profile:

- **Sent** (default): the game has sent the loadout. In a run that ends after a number of swaps, a swap counted at the watch point is enough too.
- **Confirmed**: the server has confirmed the loadout. Slower.
- **Timer**: only the click delay.

Clicks on different slots are always at least 55 ms apart, even with a shorter click delay, because the mouse rests on a slot before it clicks.

For a good count, choose a watch point whose colour clearly changes with every swap, well beyond the **Watch tolerance**. Runs that end after a time or a number of sent loadouts do not use the watch point. They can be slow, because the app does not yet recognise every loadout that the game sends.

### The result of a swap

The result of the last swap stays at the top of the Swaps page: swaps, clicks, sent, confirmed and missed.

- **30K per click: smallest / middle / largest bytes** is how much the game sent on 30K for each click. Please pass these numbers on from several runs. They help to recognise sent loadouts better. One run can mislead, because a late send may be added to the next click.
- "The ending loadout was clicked, but its send was not recognised" is a note, not an error.
- "The ending loadout was clicked, but no swap was seen." is a note too. There was no 30K connection, and the last swap did not show at the watch point.
- One swap less than the target, such as 19 / 20, is possible: an ending loadout that shows neither at the watch point nor as a send on 30K does not count.

## 75 Damage

**Have Duality and Lorentz Driver in the energy slot or the energy slot's inventory. Keep your hands off the mouse while it runs.** It does not wait for you to let go of a button, and moving the mouse can make a click miss.

- It starts with any energy weapon equipped and equips Duality first. If Duality or Lorentz Driver is missing, it stops, releases the ports and says so, over the game and in the app.
- Only the first round looks at the screen. Later rounds click the same places with fixed waits, so a lost click is not noticed: if the guns get out of step, stop it and start it again.
- A later round takes at least 3.84 s with the default untick time.

### When 7500 is unticked

If Duality does not shoot with Lorentz Driver's ammo and the weapons just swap, 7500 may be unticked too late. **Modules > 7500 > 75 Damage untick** sets the time from the inventory key that closes the inventory to the untick: 700 to 3000 ms, 1500 by default. The shot comes 50 ms before it. If 1500 does not work well, try 1100 to 1300 ms.

### Gun pictures

75 Damage recognises Duality and Lorentz Driver by Bungie's own pictures of them: the plain gun and two ornaments each. The first time you start 75 Damage or scroll to it on the Modules page, the app downloads these six pictures from `www.bungie.net` over HTTPS and keeps them. It needs no API key for that, never sends yours along, and does not ask again. This does not depend on the switch for Bungie lookups. If the download fails, the next start of 75 Damage tries again.

If a gun is not recognised, you can add your own picture, which is then used first:

1. Go to **Modules > 75 Damage** and click **Capture** beside the gun's name.
2. In Destiny, equip the gun in the energy slot and open the inventory.
3. Move the mouse off the gun and press F2.

Take it again if you change your resolution or the look of the gun. **Remove** deletes it.

## Game Pause

Game Pause freezes the game until you turn it off. It has no time limit and stays on when you switch to another window.

Closing the app normally unfreezes the game. **Turn Game Pause off before ending the app in Task Manager.** A small helper process should unfreeze the game if the app dies, but Task Manager may end that helper too.

## Bungie lookups (optional)

The Home page shows whether you are in an instance and for how long, from the game's own connection. With Bungie lookups it also shows the activity's name, your fireteam and the last 50 runs of all your characters. **All** and **Completed** choose which of them are listed. Click a run for its players and their results, and a player for their weapons. They open in a window of their own that you can move to any monitor. Escape closes it.

They are off by default. To use them:

1. Get a free API key at <https://www.bungie.net/developer>.
2. Make a text file named `.env` beside `paracausal.exe` with this line, and your key after the `=`. You can copy `.env.example` for it.

   ```
   BUNGIE_API_KEY=
   ```

3. Start Paracausal again. It only reads the file when it starts.
4. Turn on **General > Bungie > Bungie lookups**, and enter your Bungie name (`Name#1234`) below it.

If the page says that the .env file has no usable BUNGIE_API_KEY, check that the file is beside the program and is not named `.env.txt`. Windows hides such endings at first.

While the switch is off, the app asks Bungie nothing about you, even with a key. Turning it off also ends lookups that are going on: at most, one question that has already been sent is still answered, and the answer is thrown away.

While it is on, the app sends the key and lookups for that name to `www.bungie.net` over HTTPS, and nothing to anyone else. Only if Bungie redirects the details of a run does it ask Bungie's `stats.bungie.net` instead, and then for the details of all runs until you restart the app. It only reads. The current activity is looked up about every 5 seconds while Destiny runs, recent runs once your account is found, when an activity ends and when you press Refresh, the players of a run only when you open it, and the names of weapons only for the player you open. Private profiles can show less.

**The key in `.env` is not encrypted. Everyone who gets the file can read it**, so leave it out when you pass the app on. The app does not show the key or write it to its settings, backups or logs.

## Timers

**Overlay > Widgets** has one switch each for the Run timer and the First input timer. On means that the timer runs, its keybinds work and it is shown. It also runs while the overlay is hidden. The Run timer starts on each new instance. **Finish** ends the run and keeps your personal best, which is only recorded while the Run timer is on.

## Now playing and Inputs

Two overlay widgets, off by default, under **Overlay > Widgets**.

**Now playing** shows the track in the Spotify desktop app, from what Windows knows about it: no account and no internet. Home has a tile for it while it is on.

**Inputs** shows the keys and mouse buttons you hold, and with a mouse layout the wheel and the mouse's movement. The mouse pad redraws the overlay while the mouse moves, so it costs more than the other widgets. Macro input is not shown.

Titles, artists and the keys you press are not saved or logged.

## Test log

**Log > Test log** writes what the app does to a file, to find out afterwards what went wrong in the game. It is off by default. **Folder** opens the folder with the files, one for each start of the app.

- Recorded, each with its time: a few settings for swaps, 75 Damage and GroundSkate, the start and result of each macro, the keys and clicks that 75 Damage and GroundSkate send, blocks turned on and off and by what, the app's windows opening, getting on the screen and closing, whether the app is in front, and when Destiny starts, closes or changes its window size.
- Once a minute, numbers that help to find out what slows the game down: memory and processor time of the app, memory of Destiny and the PC, memory and name of the graphics card, the app's windows, how often they were painted and what Windows says about them (visible, where, on top), and for each port its packets, whether they go through the app and how long they waited.
- Not recorded: what you press or type, screenshots, IP addresses, packet contents, character or account names, your Bungie name or API key.

The files stay on this PC in `Data\TestLogs` beside the program. Each is at most 5 MB, and the newest 10 are kept.

**Log > Pause traffic handling** is for comparing: the app lets go of everything it holds and no longer touches the game's traffic. Nothing can be blocked while it is on, and the title bar says **Traffic paused**. It is off again after a restart.

## Your data

Everything is in the folder `Data` beside `paracausal.exe`:

| Name | Contents |
|---|---|
| `settings.json` | All settings, including keybinds |
| `run-times.json` | Best time of the run timer |
| `Backups` | Settings backups you made, and one made before each restore |
| `Ahk` | Your AutoHotkey scripts |
| `Guns` | Pictures of Duality and Lorentz Driver for 75 Damage: yours, and Bungie's in `Bungie` |
| `Crashes` | Crash logs |
| `TestLogs` | Test logs. Only if you turned them on |

Images and sounds that you chose are not copied there. The settings only remember where they are.

**Do not pass on your own `Data` folder.** It holds your Bungie name, your settings and your logs. Pass on Paracausal without `Data` and `.env`.

If the program's folder cannot be written, the app uses `%APPDATA%\Limiter` instead and says so at each start.

### Updating to a new version

1. Close Paracausal. The app does not start while an older version, called Limiter, is still running.
2. Copy the `Data` folder and, if you have one, `.env` from the old version's folder into the new version's folder, before you start the new one.
3. Start the new `paracausal.exe`.

### Coming from a version before 1.0.0

Those kept everything in `%APPDATA%\Limiter`. If there is no `Data` folder yet, the first start copies your settings, best run time, backups, scripts and gun pictures from there. Crash logs, test logs and a saved Bungie key are not copied: the key now belongs in `.env`. The old folder is not changed. If the copying fails, the app says so, uses the old folder this time and tries again at the next start. Images and sounds that you chose from the old folder are still used from there.

## Building

You need Rust with the MSVC toolchain (built with 1.101.0) and the Visual Studio C++ build tools. In the project folder:

```
cargo build --release -p limiter-app
cargo test --workspace
```

The program is then `target\release\paracausal.exe`, unless you have set another target folder. Add the `windivert` folder beside it.

The program asks for administrator rights, so `cargo run -p limiter-app` only works in an administrator terminal. The tests and the UI demo (`cargo run -p limiter-ui --example demo`) do not need them.

## Status

[STATUS.txt](STATUS.txt) lists what works, what still has to be checked in the game, and the known limits.

## License

Copyright (C) 2027 Aether0620. Paracausal is licensed under the GNU General Public License version 3. It comes with no warranty. See [LICENSE](LICENSE).

## WinDivert license

WinDivert is a separate project and keeps its own license, not that of Paracausal. It is dual-licensed: you can choose the GNU Lesser General Public License (LGPL) version 3 or the GNU General Public License (GPL) version 2. Keep its `LICENSE` file with the WinDivert files when you pass them on.
