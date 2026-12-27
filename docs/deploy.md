# Run the shared server

Only Jake runs these commands for the real server; agents never do. The last part is about
[the download page](#publish-the-game-for-players). `game` stands for the name of
the server in `~/.ssh/config`. Its address, user and key are only there, never in this repository.

Players need an [invite code](#let-players-in) to join. Never start this server with `--no-login`: the
proxy of exe.dev makes even an address like 127.0.0.1 public.

## The first time

1. Start Docker Desktop. The server is built in a container.
2. Add the server to `~/.ssh/config`:

   ```
   Host game
     HostName <address>
     User <user>
   ```

3. Check that this prints `running` or `degraded`, and no question for a password:
   `ssh game sudo -n systemctl is-system-running`. Anything else means that the scripts cannot
   work there: they need systemd, and `sudo` without a password. They also need Ubuntu or Debian.
4. Find out which port the HTTPS proxy of exe.dev forwards to, and whether it reaches the game on
   `127.0.0.1` or needs `0.0.0.0`. We have not recorded either.
5. Prepare the server with that address: `tools/server/setup.sh game 0.0.0.0:8000`. It installs
   `sqlite3`, `curl` and D-Bus, and makes a user and folders. To change the address later, run it
   again and then `ssh game sudo systemctl restart game`.
6. Deploy as below. Then make the first code, for yourself, and join with it as the next part says.
7. Try a restore once, before anyone builds something that matters.

## Let players in

Make a code for each player and send it to them. This works while the game runs:

```
ssh game sudo -u game /opt/game/current/game-server invite --world /var/lib/game/world.db new
```

It is shown only once, works once, and only for 7 days. The player joins with it, and types it when
the game asks:

```
cargo play --server wss://<name of the server>/play --name Ann --invite
```

With the app, the player types the name of the server and pastes the code on its first page instead.

From then on, `cargo play --server wss://<name of the server>/play` is enough on that computer.

End the first command with one of these instead of `new`:

- `new --name Ann` for a player who is in the world already: one from before there were logins, one with
  a new computer, or one whose login was lost or stolen. What they joined with before stops working
  when they use the code, not earlier.
- `list` shows all codes with their numbers, but not the letters.
- `revoke 3` takes back code 3 if nobody has used it.

After a restore, the logins are those of the backup too. Whoever got one since then needs a new code,
and a code that was open at that time is open again, so look at the list.

## Deploy

```
tools/server/deploy.sh game
```

This builds the files as they are in this folder, so switch to the newest `main` first. The game
keeps running while the new version is built and copied. Then the script stops the game, makes a
backup, starts the new version and checks it for a few seconds: it has to stay up and let players
connect. Players are disconnected for that time.

If the new version cannot start, the script says `NOT DEPLOYED`, and the last line says what runs
now. Usually that is the version from before, with the world from the backup. The world that the new
version may have changed is kept in `/var/lib/game/replaced`.

If the connection breaks, the server finishes on its own. `ssh game cat /var/log/game-admin.log`
shows how it went.

### If the server stops during a deploy

If the machine stops or restarts while a new version is checked, the game does not start again, because
nobody knows whether that version works. `deploy.sh` and `game-admin` then refuse to do anything else
and say so.

1. Go back with the command that they print, usually `ssh game sudo game-admin undo`. The
   version from before runs again with the world from the backup. If this fails, the output says why.
   Solve that and repeat it.
2. The output says where the world of the interrupted version is kept. Usually nobody played in it.
3. Deploy again.

If only the deploy was killed, also run `ssh game sudo game-admin undo` first, even if the game runs:
it could be the new version, which nobody finished checking. Do it soon, because what players build in
that version is not in the world that comes back. Never start the game by hand before that.

If `undo` says that there is nothing to undo, no unchecked version is left. If the game is stopped
then, start it with `ssh game sudo systemctl start game game-backup.timer`, and deploy again.

## Backups

The server makes one every hour and before each deploy, and checks each one. It keeps the newest
24 hourly ones, the last one of each of the newest 14 days, and 10 from before deploys. They are in
`/var/lib/game/backups`, with the time in UTC in the name.

```
ssh game sudo game-admin backups                # list them
ssh game sudo game-admin backup                 # make one now, which is never deleted
ssh game sudo game-admin restore <backup>       # go back to one
ssh game systemctl list-timers game-backup      # when the next one is due
ssh game sudo journalctl -u game-backup -n 20   # whether the last ones worked
```

A restore replaces the whole world for everyone. The world from before moves to
`/var/lib/game/replaced`; nothing there is ever deleted, so remove old ones by hand. If the machine
stops in the middle of a restore, the game does not start again until you repeat the restore.

Backups and restores refuse to start if less than 100 MB would be left for the game to save. A deploy
needs space for five copies of the world on top of that. Going back then needs no more, even if the
disk is full by then. But the game may not start or save on a full disk: delete old worlds in
`/var/lib/game/replaced`, and it starts by itself.

**Backups are only on the server itself.** If its disk is lost, so are they. A copy in S3 comes
later and needs a bucket from Jake's `jacoberrol/infrastructure` repository. Until then, copy one
to the Mac now and then:

```
ssh game 'sudo cat /var/lib/game/backups/<backup>' > <backup>
```

## When something is wrong

```
ssh game systemctl status game                  # does it run?
ssh game sudo journalctl -u game -n 50          # its last messages
ssh game ls /opt/game/releases                  # the last versions
ssh game sudo game-admin release <version>      # go back to one, like a deploy
```

A deploy also stops with "The world is missing" if a version is installed but `world.db` is gone.
Restore a backup then, or look in `/var/lib/game/replaced`.

An older version refuses a world that a newer one has changed to a new format. Then the newer one
runs again.

The game starts again by itself after a crash and with the machine. `systemctl stop game` saves
everything first.

## Publish the game for players

```
tools/publish.sh --dry-run    # makes the page and its files, and uploads nothing
tools/publish.sh
```

This puts the game for Mac and Windows on a download page that everyone can open. The Windows version is
the file of the last good run of the workflow `windows` on `main`. The Mac app is built and tested from
the same commit, which takes a few minutes. To publish something newer, start that workflow first and
wait for it: `gh workflow run windows.yml`.

It needs `gh` and `aws` with a sign-in, and `~/.config/game/publish.env`. These are made-up values. The
real ones are never in this repository:

```
GAME_BUCKET=example-bucket
GAME_DISTRIBUTION=EXAMPLE123
GAME_ADDRESS=https://downloads.example.com
GAME_AWS_PROFILE=example
```

`GAME_DISTRIBUTION` is the id of the CloudFront distribution. The script writes only under `game/`,
because the site also has files of others, and prints the address of the page at the end.

- The page changes last. If the script says `NOT PUBLISHED`, the old page still works. Run it again.
- The names of the files contain the version. They are never replaced or deleted, so old versions stay
  and cost a few cents. There is no command to go back to one yet.
- Everything is made in `target/publish`, with a folder for each version. A finished one is used again.
  You can delete all of it at any time.
- The page is `tools/download-page.html`. When the steps in [the guide for players](play.md) change,
  change them there too.
