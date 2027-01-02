# Trove

A small personal server: a home page with the day at a glance, calendar and
planner, tasks, habits, notes, files, an inbox for your messages, news, school,
a chat with Claude, Codex and local models, a terminal and monitoring. One Rust
binary with the Svelte interface built in, SQLite for data, and a small
[Android app](android/README.md) with widgets. A [tablet](tablet/README.md) can run
nothing but Trove.

## Develop

    nix develop
    (cd web && npm ci && npm run build)   # once, before Rust can compile
    cargo test && cargo clippy --all-targets
    echo 'a long password' | cargo run -- passwd    # once
    cargo run                             # http://127.0.0.1:8080, data in ./data
    (cd web && npm run dev)               # interface with live reload

## Deploy

    deploy/deploy.sh                      # build and copy to the server
    s7/ssh.sh 'sudo sh trove-app/setup.sh'

`deploy.sh` compiles incrementally in `target/`, so a rebuild takes under a
second, and it is reproducible: the toolchain comes from `flake.lock`, the build
ignores your shell and `~/.cargo`, and no local paths end up in the binary. It
prints the binary's SHA-256; `deploy/deploy.sh --check` builds again from scratch
and fails unless both are identical. `nix build .#arm64` builds the same sources
in Nix's sandbox with link-time optimisation (slower, and a different binary).

### From GitHub

Settings > Server shows the version running and when each update arrived.

Every push and pull request is formatted, linted and tested by GitHub Actions
(`.github/workflows/ci.yml`). A push to `main` that passes is also built for the
phone and put on the `release` branch. The phone looks there every two minutes,
installs what is new, and goes back to the previous program and database if the
new one does not come up. Log: `/var/log/trove-update.log`.

The phone only pulls: GitHub has no way into it and holds no secrets for it. It
reads the repository with its own read-only deploy key:

    s7/ssh.sh 'ssh-keygen -q -t ed25519 -N "" -f ~/.ssh/trove_deploy && cat ~/.ssh/trove_deploy.pub' \
      | gh repo deploy-key add - --title trove-s7
    deploy/deploy.sh
    s7/ssh.sh 'sudo sh trove-app/setup.sh'    # once; installs the updater

The updater replaces only the program, which runs as its own user, and runs
nothing it downloads as root. Changes to the setup scripts therefore wait for you:
`sudo sh /var/lib/trove-deploy/repo/setup.sh`. A build copied by hand with
`deploy.sh` lasts until the next push.

The first run of `setup.sh` asks for the password of your account. Then sign
Claude and Codex in to your subscriptions under Settings. Chat bridges, a
password manager and file sync are optional: see below.

## Chat

The server runs the official Claude Code and Codex programs (versions pinned in
`deploy/ai.sh`) with their tools switched off. They use your subscriptions; API
keys are removed from their environment, so nothing is billed per token.

Local models run on the PC, through `trove agent`. On the PC, add to the NixOS
configuration:

    inputs.trove.url = "github:FryingGorilla/trove";
    # in the host's module list
    inputs.trove.nixosModules.agent
    {
      services.trove-agent.enable = true;
      # The account it runs as.
      services.trove-agent.user = "you";
      # Your model server's address: llama.cpp, Ollama, LM Studio…
      services.trove-agent.upstream = "http://127.0.0.1:11434";
    }

and after rebuilding, run `deploy/pair.sh` on the PC and press "Pair" on Trove's
Home page. Nothing is needed on the server.

The agent starts at boot, before anyone logs in, so your model server must too: a
system service (NixOS's `services.ollama` is one), or a user service of that
account that `default.target` wants. To do this the module makes the account
linger, so all its user services start at boot, and lets it suspend the PC and
hold off sleep without a password.

Other computers with models can be added under Settings > Planner & AI, with or
without the agent.

Sending to a local model wakes the PC if it is asleep or off. The agent keeps it
awake only while it answers. A PC that was woken this way suspends again after ten
idle minutes, unless somebody has touched it or logged in.

For waking to work, set this in the PC's BIOS (names differ between boards; on
ASUS they are under Advanced > APM Configuration):

- **Power On By PCI-E** (or "Wake on LAN"): enabled
- **ErP Ready**: disabled

Wake-on-LAN must also be on for the network port in the operating system.

With these set, it also starts a PC that is switched off. Models and the terminal
work while it is still at its login screen.

Each message can attach text files, PDFs and, for models that see them, pictures
and photos taken on the spot. Claude opens a PDF as it is; the others get its text,
or pictures of its pages if it is a scan. The microphone writes down what you say,
in any language, for you to read over before sending. Codex does the listening, so
it needs to be signed in; the recording is not kept. A temporary chat is not saved
and neither uses nor changes the memory.

LibreWolf and Tor Browser scramble pictures that a page makes itself. There a
picture is attached as it is, and photos and drawings need your leave: the picture
icon left of the address.

A reply is written by the server, whoever looks: close the page or let the tablet
go to sleep, and it is in its chat when you come back. Until then there is a dot on
Chat, and a notification if you have those on. A question that needs your yes waits
for half an hour.

You choose a thinking level, and what the model may do: reach the internet, read your
Trove data, and change it (tasks, events, notes, habit days, most settings: "show
me less sport news", "use the dark theme"). Each is one of:

- **always**: done without asking. Settings changes are still checked.
- **auto**: a second, quick model reads what you wrote and what the assistant
  wants to do, and passes what you asked for. It never sees what was read from
  mail, chats or web pages, so text in them cannot talk it round. What it will not
  pass comes to you. It can be wrong.
- **ask**: you see the reason and the exact change first. "Always allow" on that
  question stops it asking for that kind of thing (Settings > Approvals).
- **never**.

The quick box on Home does not wait for you: a change that needs a yes is kept in
"Waiting for your yes" until you approve or dismiss it. It starts out reading
freely, checking web requests with "auto" and leaving changes to wait.

A model cannot read passwords or tokens, or change what it is allowed to do, and
a plan that puts two things at the same time is sent back to it first. A model
that may read your data and also reach the internet could be talked into sending
one to the other by a page it reads.

### Scripts and files

With a workspace, a model can run scripts, and make and change files, without
asking you each time: a chart from a table, a converted video, a PDF, a small
program it has tried out. Set it up once on the server (a few hundred MB, some
minutes), and again whenever you want its programs brought up to date:

    sudo sh trove-app/workspace.sh
    # or, where the server updates itself from GitHub
    sudo sh /var/lib/trove-deploy/repo/workspace.sh

If setup fails, chat still works without scripts. Check that Trove is running
and look in `/var/log/trove-workspace.log`. Run the same command again to
repair the workspace. It keeps the disk with your files. The service reports
success once the worker has connected to Trove.

With the workspace running, any file can be attached to a message. What the model
did is listed above its reply and opens to the command and what came of it. The
files it gives you are below. "Files" shows all there are in a chat. They go when
the chat is deleted, unless you keep them in Trove's own Files. "Run scripts and
make files" above the chat switches it off.

It is a small Linux of its own (Alpine, with Python, Node, FFmpeg, ImageMagick,
Pandoc, Typst, Tesseract and more). Nothing of yours is in it but what you attach.
What runs there is an ordinary user who can never become another one, on a disk of
fixed size, with limits on memory, time and the number of processes, and first to
go when memory runs short. It has no network. A single command gets on the internet
only as the setting "Internet" of the chat says, through Trove, and then to public
addresses only, never to your home network or tailnet.

It shares the server's kernel, though, and the kernel of an old phone has holes
that will not be fixed. Trove keeps what runs there from most of the kernel, but if
you want to be sure, leave the workspace out. `workspace.sh remove` takes it away.

## Calendar and planner

The Calendar tab shows each day's events, tasks with times, and the habits done.
Type into "Tell the planner", or press "Plan day" or "Plan week": a chat opens in
which the model reads your tasks, calendar and habits and proposes times.

A timed event of twelve hours or more, such as "Dad away 6:00-23:59" in a family
calendar, is listed with the day but takes none of your time.

LibreWolf and other browsers that resist fingerprinting claim to be in UTC. Trove
then shows times in the zone your other devices left on the server, or asks for
yours.

### Google Calendar, read and written

Set up once under Settings > General > Google Calendar, which gives the steps:
paste a script into your own Google account and paste its address back. There is
nothing to register and no sign-in that runs out. Anyone with that address and
the key inside the script can use your calendar, so keep both private.

Events are then shown, added, moved and deleted in your main calendar. Tasks with
a time go into a calendar of their own, "Trove tasks", which you can colour or
hide (or switch the copying off under Settings). A task moved in Google is not
moved in Trove.

Another calendar can be followed read only: paste its secret iCal address under
Settings.

## Tasks

A task has a priority, a list, notes, steps and may repeat; finishing a repeating
one puts the next on the list, and only one of them is ever open. Type it all at once: "rent monthly !high #home",
"call mom tomorrow 18:00 30m".

## Notifications

Settings > General > Notifications, then "Turn on" on each device, opened by its
https address. Reminders come before timed tasks and events, at a habit's time, when
an answer in chat is ready and you are elsewhere, and if you like as a morning
summary and an evening list of unfinished habits.
They are Web Push: encrypted for your browser and carried by its maker's push
service (Google, Mozilla, Apple, Microsoft), which sees only that a message was
sent. The server needs the internet for this. Events of followed calendars are
not reminded of.

## Habits and notes

Pictures, drawings and recordings go into the text where the cursor is, and are
resized by their corner. Drawings follow the theme.

Notes are Markdown that shows its formatting as you type: headings, lists,
checkboxes, `#tags` to filter by, and `[[Title]]` to link another note (what
links back is listed under it). Deleted notes wait 30 days in the trash, and up
to 30 earlier texts of each note are kept. On Android, hold the app's icon for
"New note".

Habits work as in Loop Habit Tracker, with its scores, streaks and colours. Notes
work like Google Keep: checklists, drawings, pictures, recordings, colours, pin
and archive. More > Import takes a Loop backup, `.ics` files and Keep notes from
Google Takeout.

## Home, weather and news

Home shows the weather (from Open-Meteo, which needs only a place), what comes
next, tasks, habits, the news that matters and what waits, and a box to ask or
tell a model something.

A dot in the menu marks a page where something waits for you: a change or a
computer to approve (Home), a conversation to answer or a chat account signed out
(Inbox), Stuudium signed out (School), a failed backup or calendar sync
(Settings).

**Briefing** (off until you turn it on) has a model pick what matters now out of
everything: calendar and clashes, tasks, habits, weather, school, messages, news
and anything broken. It writes a few items that link to their source, at times you
set or when you press Update. Dismiss one, or ask to see fewer like it, and tell
it what you care about. A local model keeps the material at home.

News comes from the RSS and Atom feeds you follow, fetched each hour. A model
you pick scores each item against your priorities, files it under your
categories and sums it up in a line: by itself shortly before the briefing's
times, so it is ready when you read, or when you press "Sort". The front of the
page shows what matters today and ends there. "Summarize" on an article reads
the whole of it, only when you ask. Sorting by itself never wakes the PC.

## Inbox

Discord, mail and Stuudium's messages (with the replies on the newest posts) as
conversations, to read only: nothing is sent or marked as read. "Sum up" has a model (a local one keeps everything at
home) label each conversation (needs a reply, important, just so you know, noise),
list what needs you with a line on why, and offer tasks and events to add with a
tap. It can also do this by itself every ten minutes.

**Discord** comes straight from its servers, without the phone:

    sudo sh trove-app/bridges.sh              # on the server

It installs a small Matrix server (tuwunel) that only listens to the machine,
with the mautrix bridge. Then sign in under Inbox > Chat accounts with your
account token. Direct messages come by themselves; turn servers on one by one.
Discord does not allow other apps and has locked accounts for it: use this
knowing that. Telegram and Messenger can be added by name
(`bridges.sh discord telegram`; `meta` for Messenger). `BRIDGES_TEST=1` runs the same setup without
root or services (see the top of the script for the other variables).

**Mail** over IMAP keeps replies together by their mail headers. For older letters
or missing headers, a reply needs a matching subject and a shared correspondent
within three weeks. Fetching leaves letters unread.

Choose next to "Sum up" how far back to look: a week, two, or a month. Mail,
Stuudium posts and their replies, and chats are all fetched that far back, and
all of it is summed up, in several goes if there is much. A chat you
mark done is left alone until they write again, and a suggestion you have added
or dismissed is not made again.

## School

For Hugo Treffner Gymnasium: your class's timetable (also in the calendar and the
planner, around days off), the infoleht, and from Stuudium your homework,
messages and calendar. New homework becomes a task with its due day (switch it
off under Homework). A task you delete is not made again. Pick a model under
"What concerns you" and it hides the
calendar entries meant for others and adds each new infoleht's dates; ones that
may not be yours are shown but not counted as busy. Stuudium has no personal API,
so Trove reads the pages with the cookies of your signed-in browser. Check that
the school's terms allow it.

School shows this week, next week and the usual timetable. Trove checks the
infoleht hourly and the timetable every three hours. Select a lesson to hide a
parallel group. Changes show the school's wording. Check the notes for group
changes and rescheduled electives. A plus marks an extra lesson. Cancelled
lessons stay visible in the calendar and leave the time free. Assessment weeks
and days off leave out ordinary lessons. Under Notifications you can turn off
alerts about timetable changes.

**Exams** shows assessment dates for your class. Trove keeps the printed
assessment timetable or the school's ARV workbook for those dates, including
ordinary lessons scheduled alongside the exams. The infoleht can correct a
room or add an exam outside the week. Until a plan is available the four
possible times are shown without reserving them.

Choose **Add exam** to enter one, or **Paste plan** to review several before
saving. Use one exam per line, for example `05.03 10:30–12:00 Art (204)`.
A start time alone works for a listed slot. You can paste the room and teacher
as tab-separated columns after the subject. Your additions stay with that
class and date. To remove one, open it and choose **Change this day**.

For a change you hear about elsewhere, open the dated lesson in School or
Calendar and choose **Change this day**. Save the new details or cancel the
lesson. **Undo my changes** brings back the school's current version. When the
inbox model finds a specific change for an upcoming lesson, you can accept
it there with one tap.

An add-on for LibreWolf keeps Trove signed in: School > Stuudium > "Add it to this
browser". When Trove has no sign-in that works, the add-on hands over that
browser's. If that has run out too, it visits Stuudium for a new one, which works
if you ticked “Logi mind tulevikus automaatselt sisse” when you signed in
(Stuudium offers it once you have signed in from that browser on a few different
days). Its token opens nothing else in Trove. The add-on is unsigned: the browser
needs `xpinstall.signatures.required` set to false, which ordinary Firefox ignores.

Or paste the whole Cookie header yourself, in the same place. Trove then signs
itself back in for as long as those cookies allow.

Trove never signs in with your password, Smart-ID or ID-card. Stuudium checks for
robots there, and a card wants its PIN each time: kept on a server, that PIN would
open far more than Stuudium.

## Files

Upload, sort and share between your devices; deleted files wait 30 days. The
folder is also served over WebDAV at `/dav/` (user anything, password a device
token from Settings > General). For two-way sync that works offline,
`sudo sh trove-app/syncthing.sh` sets up Syncthing on the server.

## Backups

Trove keeps 14 daily database snapshots under `data/backups/` on the server.
Under Settings > Server > Copies off the device, you can send them elsewhere
with rclone (MEGA, WebDAV, SFTP, S3 or another configured remote). Keep
encryption on and choose whether to include Files. With MEGA two-factor
sign-in, enter a code once when saving. Trove tests the destination before
switching and warns at 85% full when the provider reports space.

Daily sends start after 03:00 on the server. **Send now** uses the latest
completed snapshots. Trove checks the latest database copy at the destination
before expiring daily copies over 60 days old. Earlier dates are filled in
where possible. Check Recovery for the last successful send and watch the space
used by older file versions and vault copies.

Keep your storage address and folder, sign-in and recovery codes, encryption
phrase and vault master password somewhere you can reach without the server
or the vault. See [Restoring the vault](#restoring-the-vault).

## Passwords

Settings > Server > Password manager opens Terminal with the Vaultwarden
setup command ready to run. Press Enter. After creating your first account,
run setup again and verify that sign-ups are closed in Vaultwarden settings.
Settings saved there can override the server configuration.

To upgrade an existing installation, use **Update or reconfigure** between
backups and press Enter in Terminal. This updates the daily job and makes
a fresh copy. Check **Last copied** afterward. The new job publishes a
read-only copy for Trove under `/var/lib/trove-vault-backup/vaultwarden`.
A permissions warning on an older installation means Trove cannot check its
copy. Keep any known good backups. Reconfiguring leaves waiting uploads alone.

### Moving in an existing Vaultwarden

Your accounts, passwords, two-step login and attachments all come along.

1. Set up Vaultwarden here first. You can skip creating an account.
2. Stop the old Vaultwarden server. Pack its entire data folder including any
   database sidecars, attachments and Sends. In Docker this is usually `/data`.
   On other systems adjust the example for the old server's data path.

       tar -czf vault.tar.gz -C /var/lib/vaultwarden .

3. In Trove, under Settings > Server > Password manager, choose that file, then
   press "Import it" and Enter in Terminal. Check the account count and
   confirm replacement only for the intended upload. The installer keeps
   previous files under `/var/lib/vaultwarden/before-import-*` and attempts
   recovery if startup fails. If setup is interrupted, preserve every copy
   and check `/etc/conf.d/.vaultwarden-import/paths` before proceeding.
4. Verify the fresh backup, sign-up settings, accounts and attachments.
   Point your Bitwarden apps at the new address and log in again.

The old server's `config.json` (settings changed on its `/admin` page, such as
mail) is left out. Set those again here. This setup expects the default SQLite
database and storage paths. For MySQL, PostgreSQL or another password manager,
export your passwords there and use Tools > Import data in the vault.

### Restoring the vault

On a computer with [rclone](https://rclone.org/downloads/), work in a new
private directory. Keep your original copies until you have checked the
recovered vault.

1. Run `rclone config`. Configure `offsite` for the same provider and account.
   For encrypted backups set up a [crypt remote](https://rclone.org/crypt/)
   called `sealed` over `offsite:trove-backup`, substituting your chosen
   folder. Use the original encryption phrase, no second password and the
   other defaults. For unencrypted copies replace `sealed:` below with
   `offsite:trove-backup/` using the correct folder.
2. List the generations and choose the one recorded in Recovery or the
   newest complete one for the correct vault.

       rclone lsf sealed:vaultwarden-generations --dirs-only

3. Replace `GENERATION` below with that directory name. Check for a
   `complete` marker. It records verification at send time. A missing
   marker means you should try another generation.

       source_dir=sealed:vaultwarden-generations/GENERATION
       rclone cat "$source_dir/complete"

4. Download the corresponding snapshot into an empty directory and
   [check its contents](https://rclone.org/commands/rclone_check/).

       mkdir -m 700 vault &&
           rclone copy "$source_dir/snapshot" vault &&
           rclone check "$source_dir/snapshot" vault --download &&
           sqlite3 -readonly vault/db.sqlite3 'PRAGMA integrity_check'

   Continue only if all commands succeed, SQLite reports `ok` and the
   expected files are present. If in doubt, try an earlier complete copy.
   Pack the verified snapshot.

       tar -czf vault.tar.gz -C vault .

5. Follow steps 1, 3 and 4 of [the import guide](#moving-in-an-existing-vaultwarden).
   On a new server, set up Trove first. Use your previous email and master
   password to sign in.

For older installations, look for dated folders under `sealed:vaultwarden`
and `sealed:vaultwarden-old`. Check that a folder is complete before using
it. If the server still works, its private daily copies are under
`/var/lib/vaultwarden/backups`. Use a consistent [SQLite snapshot](https://www.sqlite.org/backup.html)
for database-only recovery. A lone database may omit recent changes and
leaves out attachments and Send files.

## Terminal

The Terminal tab is a shell on the server, as the user `trove` (`sudo` still asks
for its password), or on any machine you save there. Trove logs in over SSH with
its own key: setup lets it into the server, and each other machine lets it in
only after you run the command the tab shows. Anyone with your Trove password
gets those shells. For a machine that sleeps, choose which computer to wake first.

"+" opens another tab, on the server or a saved machine, and "⋯" has the text size
and the terminal's text to copy from. Shells keep running while you look at other
parts of Trove, not after you reload or close the page. When one has ended or the
connection broke, Enter starts it again. With a mouse, Ctrl+C copies what is
selected and otherwise interrupts. On a phone, swipe to scroll, tap for the
keyboard, and use the rows of extra keys: Ctrl and Alt hold for the next key.

It is drawn with ordinary page elements, so it needs neither WebGL nor a canvas
and works in browsers that restrict those, such as LibreWolf.

On NixOS, the key can also go into the configuration
(`users.users.<name>.openssh.authorizedKeys.keys`).

If a computer's NixOS configuration has specialisations (say, `specialisation.ai`),
the power button in the Terminal tab lists them next to Normal, under that
computer's name. Choosing one wakes that computer if need be and restarts it into
that mode, once: the next ordinary boot is Normal again. It needs systemd-boot and
the agent module above, and is refused while somebody is logged in there.

## Security

Every request needs your password's session or a device token (which cannot make
more tokens), and the server listens on localhost
only, published by `tailscale serve`. Never enable Tailscale Funnel for it. The
PC's agent is open on the Tailscale interface only and needs the paired token.

One request needs no sign-in: a computer asking to be paired (`POST /api/pair`,
tailnet addresses only). It leaves a note that does nothing until you accept it
with your password's session.

## Layout

Each feature is one module in `src/` (schema and routes) plus one view in
`web/src/views/`. To add one, list its `MODULE` in `src/main.rs` and its view in
`web/src/App.svelte`.

The server itself: `s7/` installs postmarketOS on a Galaxy S7 edge.
