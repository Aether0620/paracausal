# Limiter

A Windows desktop app for testing how Destiny 2 reacts to network problems. It can block, delay and replay the game's traffic by port group (3074, 27K, 30K, 7500). It also has loadout swap macros, Game Pause, timers, an overlay, a crosshair and an AutoHotkey script manager.

Everything runs on your PC: no sign-in, no uploads, no automatic updates. The app makes no internet requests of its own, with two exceptions, both only to Bungie:

- Six small pictures of the guns that 75 Damage uses, once, without a key. See [Gun pictures](#gun-pictures).
- Only if you enter your own Bungie API key: your activity, fireteam and recent runs (`www.bungie.net`, and `stats.bungie.net` for the details of a run). See [Bungie lookups](#bungie-lookups-optional).

> **Mostly not yet tested in the game.** The automated tests pass, but no block has been confirmed on its own with Destiny running. Of the macros, only 75 Damage has: the user confirmed in preview 4 that it works. See [STATUS.txt](STATUS.txt).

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

## Loadout positions

Every swap finds the loadout slots on your screen by itself when the loadout page opens. You do not have to set anything. It only clicks once it has seen the page. If the page does not appear, it presses the loadout key again, at most 3 times in all. It gives up after 5 to 6 seconds (5.4 to 7.6 for QuickSwap). Then nothing is clicked and the ports are released. The message, also on the Swaps page, says which step failed. If Limiter did not recognise the inventory, it leaves it alone, and the message says that it may still be open.

If a swap says that it did not find them, go to **Swaps > Advanced** and click **Test detection** with a character loaded in Destiny. It opens the loadout page, shows how many slots, columns and rows it found, and never clicks. On the same page you can capture click points by hand with **Edit** or **Capture all**, for each profile. They are only used if the detection fails.

## Swap pace

**Swaps > Timing > Next click** sets what a swap waits for before its next click, for each profile:

- **Sent** (default): the game has sent the loadout.
- **Confirmed**: the server has confirmed the loadout. Slower.
- **Timer**: only the click delay.

Clicks on different slots are always at least 55 ms apart, even with a shorter click delay, because the mouse rests on a slot before it clicks.

QuickSwap always uses fixed times. The result of the last swap stays at the top of the Swaps page.

## 75 Damage

You can start it with any gun equipped, as long as Duality and Lorentz Driver are both in the energy slot or its inventory. It equips Duality first.

- Before it clicks a gun or shoots, it waits up to 2 seconds for you to let go of the left mouse button. If you still hold it then, that counts as a failed try. Do not hold it while 75 Damage aims: that delays the shot with 7500 still ticked.
- If a step fails, it releases the ports and starts again from Duality. After 5 failures in a row it stops and says which step failed last.
- A failed swap to Lorentz Driver still costs one shot. The game only confirms the swap when the inventory opens again after the shot.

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
