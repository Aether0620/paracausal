# Limiter

A Windows desktop app for testing how Destiny 2 reacts to network problems. It can block, delay and replay the game's traffic by port group (3074, 27K, 30K, 7500). It also has loadout swap macros, Game Pause, timers, an overlay, a crosshair and an AutoHotkey script manager.

Everything runs on your PC: no sign-in, no uploads, no automatic updates. The app makes no internet requests of its own, with two exceptions, both only to Bungie:

- Six small pictures of the guns that 75 Damage uses, once, without a key. See [Gun pictures](#gun-pictures).
- Only if you enter your own Bungie API key: your activity, fireteam and recent runs (`www.bungie.net`, and `stats.bungie.net` for the details of a run). See [Bungie lookups](#bungie-lookups-optional).

> **Mostly not yet tested in the game.** The automated tests pass, but no block has been confirmed on its own with Destiny running. Of the macros, the user has confirmed three: swaps and 75 Damage work (preview 7), and GroundSkate works most of the time (preview 6). See [STATUS.txt](STATUS.txt).

> **Your account is at risk.** Changing game traffic can get an account banned. Use it at your own risk.

## What you need

- Windows 11, 64-bit (x64).
- Administrator rights, to capture traffic. Windows asks for them each time the app starts.
- `WinDivert.dll` and `WinDivert64.sys` (version 2.2, x64) in a folder named `windivert` beside the program:

```
limiter-app.exe
windivert\
    WinDivert.dll
    WinDivert64.sys
```

- AutoHotkey, only if you want to run scripts. **Scripts started by Limiter also run as administrator**, so only add scripts you trust.

## First use

1. Start `limiter-app.exe` and choose **Yes** when Windows asks.
2. Check the title bar: **Driver** and **Admin** must not be red. Hover over them for the details.
3. Set your keys on the Keybinds page. **No keybinds are set by default.**

Keybinds only work while Destiny is in front, unless you turn on Background binds. The Game Pause keybind always works. The Help page, opened from the title bar, describes every module.

The sidebar shows the pages with icons and names. **Collapse** at its bottom reduces it to icons and makes the window narrower. Click the same icon to show the names again. Limiter remembers your choice.

## Loadout positions

Every swap finds the loadout slots on your screen by itself when the loadout page opens. You do not have to set anything. It only clicks once it has seen the page. If the page does not appear, it presses the loadout key again, at most 3 times in all. It gives up after 5 to 6 seconds. Then nothing is clicked and the ports are released. The message, also on the Swaps page, says which step failed. If Limiter did not recognise the inventory, it leaves it alone, and the message says that it may still be open.

If a swap says that it did not find them, go to **Swaps > Advanced** and click **Test detection** with a character loaded in Destiny. It opens the loadout page, shows how many slots, columns and rows it found, and never clicks. On the same page you can capture click points by hand with **Edit** or **Capture all**, for each profile. They are only used if the detection fails.

## Swap pace

**Swaps > Timing > Next click** sets what a swap waits for before its next click, for each profile:

- **Sent** (default): the game has sent the loadout. In a run that ends after a number of swaps, a swap counted at the watch point is enough too.
- **Confirmed**: the server has confirmed the loadout. Slower.
- **Timer**: only the click delay.

Clicks on different slots are always at least 55 ms apart, even with a shorter click delay, because the mouse rests on a slot before it clicks.

For a good count, choose a watch point whose colour clearly changes with every swap, well beyond the **Watch tolerance**. Runs that end after a time or a number of sent loadouts do not use the watch point. They can be slow for now, because Limiter does not yet recognise every loadout that the game sends.

### The result of a swap

The result of the last swap stays at the top of the Swaps page: swaps, clicks, sent, confirmed and missed.

- **30K per click: smallest / middle / largest bytes** is how much the game sent on 30K for each click. Please pass these numbers on from several runs. They help to recognise sent loadouts better. One run can mislead, because a late send may be added to the next click.
- "The ending loadout was clicked, but its send was not recognised" is a note, not an error.
- "The ending loadout was clicked, but no swap was seen." is a note too. There was no 30K connection, and the last swap did not show at the watch point.
- One swap less than the target, such as 19 / 20, is possible: an ending loadout that shows neither at the watch point nor as a send on 30K does not count.

### Quick Open

**Swaps > Timing > Quick open** opens your loadouts whenever you open the inventory. It is the same for all profiles and off by default. **Inventory open delay** is the wait before it presses the loadout key.

## 75 Damage

**Have Duality and Lorentz Driver in the energy slot or the energy slot's inventory. Keep your hands off the mouse while it runs.** It does not wait for you to let go of a button, and moving the mouse can make a click miss.

- It starts with any energy weapon equipped and equips Duality first. If Duality or Lorentz Driver is missing, it stops, releases the ports and says so, over the game and in Limiter.
- Only the first round looks at the screen. Later rounds click the same places with fixed waits, so a lost click is not noticed: if the guns get out of step, stop it and start it again.
- A later round takes at least 3.84 s with the default untick time.
- In preview 6, weapon models stopped loading after a couple of rounds. Preview 7 went back to the steps and times of preview 3, and the user found it consistent. That only the first round looks is new in preview 8 and not tried yet.

### When 7500 is unticked

If Duality does not shoot with Lorentz Driver's ammo and the weapons just swap, 7500 may be unticked too late. **Modules > 7500 > 75 Damage untick** sets the time from the inventory key that closes the inventory to the untick: 700 to 3000 ms, 1500 by default. The shot comes 50 ms before it. If 1500 does not work well, try 1100 to 1300 ms. In preview 6 the user found the shot really consistent there, but weapon models still failed to load at every delay, so a shorter time does not fix that.

### Gun pictures

75 Damage recognises Duality and Lorentz Driver by Bungie's own pictures of them: the plain gun and two ornaments each. The first time you start 75 Damage or scroll to it on the Modules page, Limiter downloads these six pictures from `www.bungie.net` over HTTPS and keeps them. It needs no API key for that, never sends yours along, and does not ask again. If the download fails, the next start of 75 Damage tries again.

If a gun is not recognised, you can add your own picture, which is then used first:

1. Go to **Modules > 75 Damage** and click **Capture** beside the gun's name.
2. In Destiny, equip the gun in the energy slot and open the inventory.
3. Move the mouse off the gun and press F2.

Take it again if you change your resolution or the look of the gun. **Remove** deletes it.

## Game Pause

Game Pause freezes the game until you turn it off. It has no time limit and stays on when you switch to another window.

Closing the app normally unfreezes the game. **Turn Game Pause off before ending the app in Task Manager.** A small helper process should unfreeze the game if the app dies, but Task Manager may end that helper too.

## Bungie lookups (optional)

The Home page shows whether you are in an instance and for how long, from the game's own connection. With an API key it also shows the activity's name, your fireteam and the last 50 runs of all your characters. **All** and **Completed** choose which of them are listed. Click a run for its players and their results, and a player for their weapons. They open in a window of their own that you can move to any monitor. Escape closes it.

1. Get a free API key at <https://www.bungie.net/developer>.
2. Enter it with your Bungie name (`Name#1234`) on the General page, under Bungie.

The app then sends the key and lookups for that name to `www.bungie.net` over HTTPS, and nothing to anyone else. Only if Bungie redirects the details of a run does it ask Bungie's `stats.bungie.net` instead, and then for the details of all runs until you restart Limiter. It only reads. The current activity is looked up about every 5 seconds while Destiny runs, recent runs once your account is found, when an activity ends and when you press Refresh, the players of a run only when you open it, and the names of weapons only for the player you open. Private profiles can show less.

The key is stored encrypted for your Windows account, not in the settings or backups. **Remove** on the General page deletes it and stops all lookups.

## Timers

**Overlay > Widgets** has one switch each for the Run timer and the First input timer. On means that the timer runs, its keybinds work and it is shown. It also runs while the overlay is hidden. The Run timer starts on each new instance. **Finish** ends the run and keeps your personal best, which is only recorded while the Run timer is on.

## Now playing and Inputs

Two overlay widgets, off by default, under **Overlay > Widgets**. In preview 7 the overlay could not be seen in the game, so neither widget is confirmed there.

**Now playing** shows the track in the Spotify desktop app, from what Windows knows about it: no account and no internet. Home has a tile for it while it is on, which the user has confirmed. Still to check: adverts and closing Spotify.

**Inputs** shows the keys and mouse buttons you hold, and with a mouse layout the wheel and the mouse's movement. The mouse pad redraws the overlay while the mouse moves, so it costs more than the other widgets. Macro input is not shown. Still to check: that keybinds can be set in Limiter's window while it is shown, and mouse movement in the game.

Titles, artists and the keys you press are not saved or logged.

## Test log

**Log > Test log** writes what Limiter does to a file, to find out afterwards what went wrong in the game. It is off by default. **Folder** opens the folder with the files, one for each start of Limiter.

- Recorded, each with its time: a few settings for swaps, 75 Damage and GroundSkate, the start and result of each macro, the keys and clicks that 75 Damage and GroundSkate send, blocks turned on and off and by what, Limiter's windows opening, getting on the screen and closing, whether Limiter is in front, and when Destiny starts, closes or changes its window size.
- Once a minute, numbers that help to find out what slows the game down: memory and processor time of Limiter, memory of Destiny and the PC, memory and name of the graphics card, Limiter's windows, how often they were painted and what Windows says about them (visible, where, on top), and for each port its packets, whether they go through Limiter and how long they waited.
- Not recorded: what you press or type, screenshots, IP addresses, packet contents, character or account names, your Bungie name or API key.

The files stay on this PC in `%APPDATA%\Limiter\TestLogs`. Each is at most 5 MB, and the newest 10 are kept.

**Log > Pause traffic handling** is for comparing: Limiter lets go of everything it holds and no longer touches the game's traffic. Nothing can be blocked while it is on, and the title bar says **Traffic paused**. It is off again after a restart.

## Your data

Everything is in `%APPDATA%\Limiter`:

| Name | Contents |
|---|---|
| `settings.json` | All settings, including keybinds |
| `run-times.json` | Best time of the run timer |
| `bungie-key.dat` | Your Bungie API key, encrypted. Only if you entered one |
| `Backups` | Settings backups you made, and one made before each restore |
| `Ahk` | Your AutoHotkey scripts |
| `Guns` | Pictures of Duality and Lorentz Driver for 75 Damage: yours, and Bungie's in `Bungie` |
| `Crashes` | Crash logs |
| `TestLogs` | Test logs. Only if you turned them on |

## Building

You need Rust with the MSVC toolchain (built with 1.101.0) and the Visual Studio C++ build tools. In the project folder:

```
cargo build --release -p limiter-app
cargo test --workspace
```

The program is then `target\release\limiter-app.exe`, unless you have set another target folder. Add the `windivert` folder beside it.

The program asks for administrator rights, so `cargo run -p limiter-app` only works in an administrator terminal. The tests and the UI demo (`cargo run -p limiter-ui --example demo`) do not need them.

## Status

[STATUS.txt](STATUS.txt) lists what works, what still has to be checked in the game, and the known limits.

## WinDivert licence

WinDivert is a separate project. It is dual-licensed: you can choose the GNU Lesser General Public License (LGPL) version 3 or the GNU General Public License (GPL) version 2. Keep its `LICENSE` file with the WinDivert files when you pass them on.
