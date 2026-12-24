# DB Gear Tracker

A desktop companion for Dungeon Blitz R to help with Gear Farming.
It has an overlay so that you can play the game full-screen and still see all the relevant information.

![Wide Overlay example](docs/images/example-overlay-wide-dungeon-wish.png)

What it does:
- **Builds:** as many wishlists per class as you like.
- - Besides specific pieces, a build can want
  "any piece like this": pick a slot, rarity, main stat or runes in the item filters and press
  *Want any piece like this* (for example, any Legendary weapon with Expertise and Gear Find).
- - *Share* copies a code for a build to the clipboard
  - pasting it into *Import build* adds that same build for someone else.

  ![Builds](docs/images/app-builds-UI.png)
- **Farm planner:** for the pieces your builds still need, which dungeon and monster drops each one,
  the chance per kill and per run at your Gear Find, and about how many runs to expect.
  
  ![Farm planner](docs/images/app-planner-UI.png)
- **Overlay:** inside a dungeon, the pieces you can still get there, by monster, with chance per kill,
  kills so far and expected vs actual drops.
  - A switch picks what's listed: *wishlisted* (the default:
  what your builds want and you lack), *missing* (everything you lack) or *all* (owned pieces too,
  marked "owned").
  - *Legendary only* (also in Settings) hides Magic and Rare pieces from it.
  - Its layout follows the size you give it: Try making it tall, wide or a small one-line strip (example below). Use your favorite.

  ![Overlay as a one-line strip](docs/images/overlay-strip-dungeon-wish.png)
- **Luck and stats:** How lucky (or unlucky) you've been. Clears and kills per dungeon,
  expected vs actual drops per piece, and a drop log.

## Using it

Start it **before logging in to a character**: the game only sends your full inventory at login.

Your data is saved in `%APPDATA%\dbt-gear-tracker\store.json`.

## Install

1. **Install Npcap** from [npcap.com](https://npcap.com). It lets the tracker read the game's network traffic.
   Leave *Restrict Npcap driver's access to Administrators only*
   unticked, or the tracker can't use it without running as administrator.
2. **Download the tracker** from this repo's [Releases](../../releases/latest) page:
   - `DB-Gear-Tracker-<version>-setup.exe` installs it with a Start menu shortcut, or
   - `DB-Gear-Tracker-<version>-portable.zip` runs from any folder: unzip it and start
     `dbt-gear-tracker.exe` (keep the `data` folder next to it).
3. **Windows may warn you** with "Windows protected your PC" or "unknown publisher". That's
   because the app isn't code-signed: a signing certificate costs money every year, and this is a
   free hobby project. Choose *More info* > *Run anyway*. If you'd like to be sure the file is the
   one built from this code, each release lists how to check it (`SHA256SUMS.txt` and
   `gh attestation verify`).
4. **Start the tracker before logging in to the character** (see above why), then play as usual.

Windows 10 also needs [WebView2](https://developer.microsoft.com/microsoft-edge/webview2/),
which most PCs already have. Windows 11 comes with it.

To uninstall, use *Settings* > *Apps* in Windows (or delete the portable folder). Your builds and
stats stay in `%APPDATA%\dbt-gear-tracker\`; delete that folder too to remove everything.

Something not counted or not working? In the app, *Settings* > *Report a problem* opens a GitHub
issue, and *Open logs folder* shows the daily logs to attach (they hold no login details).

**Updates:** when a new version is out, a small note at the top of the window links to its
download (the app checks GitHub once at start; turn it off in Settings). Nothing updates by
itself: install the new version over the old one, and your data stays.

## Support

The tracker is free and always will be.

If you enjoy using it and you'd like to say thanks, you can [buy me a coffee on Ko-fi](https://ko-fi.com/hazedev).
Starring the repo and reporting bugs help too.


## How the numbers are worked out

- **Drop chances:** a kill rolls once, at the wiki's rate for the monster and your Gear Find. If a
  rarity comes up, one piece of it is picked from those the monster still has to drop for you.
  - Pieces you already own don't drop again, so the ones left get likelier. With 2 Legendaries left
    on a Boss that rolls Legendary 6.5% of the time, each has a 3.25% chance per kill.
  - The chance per run is for a full clear and counts every kill: 1.5% from one Lieutenant and 6.5%
    from the Boss make 1 - 0.985 x 0.935 = 7.9% chance to drop *at least one*.
  - A run gives at most 2 drops before the Boss, of any rarity, so Magic and Rare pieces you still
    lack can use them up. Each drop also changes what's left: a Magic piece and then its Rare version
    takes both drops. The chance per run follows all of this, kill by kill.
  - It assumes you kill Lieutenants and Mini Bosses in an evenly mixed order, with bosses last. This only
    matters once the 2-drop limit comes into play: a little for getting any piece, more for one specific piece.
    The effect fades as you collect the Magic and Rare pieces there.
- **Gear events:** the wiki says a gear event doubles the drop chance, on top of your Gear Find.
  For a Boss that's its Rare and Legendary odds, not the total, as it rolls a rarity on every kill:
  at +400% Gear Find, a Dread Boss's Legendary goes from 6.5% to 13% and a Lieutenant's from 1.5% to 3%.
  The Boss's difference comes out of Magic: once Rare and Legendary reach 100% together, it never drops Magic.
  - While an event is on, the chances in the overlay, the dungeon list, the builds and the farm
    planner are the event's. They turn green and a note says they're doubled until it ends. Chances per
    run can go up by less than double, because of the 2 drops before the Boss.
  - In *Luck & stats*, kills and drops during an event are kept apart, and their expected drops use
    the doubled chances.
  - Event hours are Saturday 00:00 to Monday 00:00 Turkish time (UTC+3) by default, shown in your
    own time in Settings. You can change them there, or switch the event on or off by hand there
    or in the overlay.
- **Dungeon Rifts:** a Rift's reward bonus and *Bountiful* (gear drops 25% more often) raise the drop
  chances while you're in it. How the game combines them isn't documented, so the tracker uses the
  lowest estimate, and the real chances may be higher.
  - It adds both to your Gear Find, up to +50% together: a Rift with +40% rewards counts as +40% Gear
    Find, and one with +30% rewards and Bountiful as +50%.
  - During a gear event, your own Gear Find's chances are doubled first and the Rift is added after.
  - Kills in a Rift are saved with its details, so your luck figures can be corrected once we know more.

## Game data updates in the app

Each time it starts, the app downloads the latest game data from this repo.
If the download fails, the app keeps the data it already has.

When new data changes a piece in one of your builds (name, slot, level, main stat, runes, etc),
the `Now` and `Builds` tabs list each piece, its builds and what changed, until you
press *Got it*. Even after months away, you'll see every change the first time the app gets new
data. "Any piece like this" wishes aren't checked: they match whatever pieces fit.

## License

MIT: see [LICENSE](LICENSE). Not affiliated with the makers of Dungeon Blitz.
