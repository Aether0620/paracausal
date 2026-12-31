# Limiter

A Windows desktop app for testing how Destiny 2 reacts to network problems. It can block, delay and replay the game's traffic by port group (3074, 27K, 30K, 7500). It also has loadout swap macros, Game Pause, timers, an overlay, a crosshair and an AutoHotkey script manager.

Everything runs on your PC: no sign-in, no uploads, no automatic updates. The app makes no internet requests of its own, with one optional exception: if you enter your own Bungie API key, it looks up your activity, fireteam and recent runs at Bungie (`www.bungie.net`, and `stats.bungie.net` for the details of a run). See [Bungie lookups](#bungie-lookups-optional).

> **Not yet tested in the game.** The automated tests pass, but no block or macro has been confirmed with Destiny running. See [STATUS.txt](STATUS.txt).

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

Keybinds only work while Destiny is in front, unless you turn on Background binds. The Game Pause keybind always works. The Help page describes every module.

## Find my loadouts

Limiter can find the loadout slots on your screen, so that you do not have to set each click point by hand.

1. Start Destiny and load in with a character.
2. In Limiter, go to **Swaps > Find loadouts** and click **Find my loadouts**.
3. Leave the mouse and keyboard alone until it is done. Limiter opens the loadouts and moves the mouse over the slots. It never clicks. **Stop search** or Escape ends it.

The click points are saved for all profiles. They only count for the window size they were found in, so run the search again after changing Destiny's resolution. You can still set a slot by hand with **Edit**, for one profile. That point is then used first.

## Swap pace

**Swaps > Timing > Next click** sets what a swap waits for before its next click, for each profile:

- **Sent** (default): the game has sent the loadout.
- **Confirmed**: the server has confirmed the loadout. Slower.
- **Timer**: only the click delay.

QuickSwap always uses fixed times. The result of the last swap stays at the top of the Swaps page.

## Gun pictures for 75 Damage

75 Damage needs a picture of Duality and of Lorentz Driver, and does not start without them. For each gun:

1. Go to **Modules > 75 Damage** and click **Capture** beside the gun's name.
2. In Destiny, equip the gun in the energy slot and open the inventory.
3. Move the mouse off the gun and press F2.

Take both again if you change your resolution or the look of a gun.

## Game Pause

Game Pause freezes the game until you turn it off. It has no time limit and stays on when you switch to another window.

Closing the app normally unfreezes the game. **Turn Game Pause off before ending the app in Task Manager.** A small helper process should unfreeze the game if the app dies, but Task Manager may end that helper too.

## Bungie lookups (optional)

The Home page shows whether you are in an instance and for how long, from the game's own connection. With an API key it also shows the activity's name, your fireteam and the last 50 runs of all your characters. **All** and **Completed** choose which of them are listed. Click a run for its players and their results, and a player for their weapons.

1. Get a free API key at <https://www.bungie.net/developer>.
2. Enter it with your Bungie name (`Name#1234`) on the General page, under Bungie.

The app then sends the key and lookups for that name to `www.bungie.net` over HTTPS, and nothing to anyone else. Only if Bungie redirects the details of a run does it ask Bungie's `stats.bungie.net` instead, and then for the details of all runs until you restart Limiter. It only reads. The current activity is looked up about every 5 seconds while Destiny runs, recent runs once your account is found, when an activity ends and when you press Refresh, the players of a run only when you open it, and the names of weapons only for the player you open. Private profiles can show less.

The key is stored encrypted for your Windows account, not in the settings or backups. **Remove** on the General page deletes it and stops all requests.

## Your data

Everything is in `%APPDATA%\Limiter`:

| Name | Contents |
|---|---|
| `settings.json` | All settings, including keybinds |
| `run-times.json` | Best time of the run timer |
| `bungie-key.dat` | Your Bungie API key, encrypted. Only if you entered one |
| `Backups` | Settings backups you made, and one made before each restore |
| `Ahk` | Your AutoHotkey scripts |
| `Guns` | The pictures of Duality and Lorentz Driver you took for 75 Damage |
| `Crashes` | Crash logs |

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
