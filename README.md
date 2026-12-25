# PaperClient Launcher

Gets PaperClient onto your machine and keeps it up to date. It's a beta, so expect rough edges.

It is not a replacement for the Minecraft Launcher. You press the button here, it downloads what's missing, writes a profile called PaperClient and opens the Minecraft Launcher with that profile selected. Then you press Play over there. Your login stays completely in the Minecraft Launcher, this program never asks for it and doesn't read the account files.

You can also add other Fabric mods and shader packs, from Modrinth or from disk. The first shader brings Iris and Sodium with it, you don't have to install those yourself. All of it only ends up in the PaperClient folder, your normal Minecraft doesn't notice.

Minecraft 1.8.9 works too: create an instance and pick that version. It runs on Forge, mods come from Modrinth's Forge list and there are no shaders.

If you want more than one setup, make a second instance. It has its own mods, shaders, worlds and settings and shows up as its own profile in the Minecraft Launcher. Duplicating one copies everything in it, worlds included. You can also turn an instance into a code and send it to a friend. The code only holds the Modrinth IDs of the mods and shaders, the files come straight from Modrinth. Worlds and settings are not in it.

The servers page lists the servers of the selected instance and, if you switch it on, which servers your friends are on. Click one and the game connects as soon as it's running. You still press Play in the Minecraft Launcher.

Coming from another client or plain Minecraft? The import copies keys, servers, packs, shaders and screenshots, for one client also the HUD layout. It only reads from the other folder and never opens account files.

The launcher also updates itself. When there is a new version you get a button for it, it loads the file, checks it and restarts. If the new one doesn't come up, the old one is put back.

Works on Windows (Minecraft Launcher from the website or the Microsoft Store) and on Linux (package or Flatpak). You need to own Minecraft Java Edition.

## What it writes

Everything for the game goes into your `.minecraft` folder. That's `%APPDATA%\.minecraft` on Windows, `~/.minecraft` on Linux and `~/.var/app/com.mojang.Minecraft/.minecraft` for the Flatpak.

- `paperclient/` is the game folder, with its own mods, shader packs, worlds and settings. `launcher.json` in there remembers which files came from the launcher. On the first start your `options.txt` and `servers.dat` are copied over. `paperclient-friends.json` only exists while friends in the launcher are switched on. It holds your friends list and a key that can only ask where they play, so don't pass that file on. `config/paperclient-join.json` is the server you clicked. Picking a shader changes two lines in `config/iris.properties`, that's where Iris looks.
- `paperclient-instances/<name>/` is the same for every instance you make yourself. `instance.json` holds its name, color, Minecraft version and memory. Deleting an instance deletes this folder, and only folders with a matching `instance.json` can be deleted.
- `versions/fabric-loader-.../` gets the Fabric version file
- `versions`, `libraries` and `assets` get Minecraft's own files, because the Minecraft Launcher is slow at that. They come from Mojang's servers (the few Fabric and Forge libraries from their own) and are checked against the checksums from there. Files that Prism, the Modrinth App or a second Minecraft folder already have are copied instead of downloaded. Whatever doesn't work out is left to the Minecraft Launcher, and Java always is.
- `launcher_profiles.json` gets one entry per instance, the rest is left as it is. With the Store version the file is called `launcher_profiles_microsoft_store.json`. Before the first change there is a copy next to it, ending in `.before-paperclient`.

The launcher's own settings and the last file list are in `%APPDATA%\dev.paperstream.paperclient.launcher`, or `~/.config/dev.paperstream.paperclient.launcher` on Linux.

Removing the profile in the settings only takes out the entry of the selected instance. The `paperclient` folder stays because your worlds are in it, delete it yourself if you want it gone.

## Building

You need Rust, the Tauri CLI 2 and the [system packages Tauri wants](https://v2.tauri.app/start/prerequisites/). The interface is plain HTML, CSS and JS in `ui`, there is nothing to install for it.

```
tauri build
```

Every push is also built for Windows and Linux by GitHub Actions, see `.github/workflows/build.yml`.

There is a cargo feature called `dev` that reads an unsigned file list from `PAPERCLIENT_MANIFEST`. `PAPERCLIENT_DATA` and `PAPERCLIENT_PROGRAM` (set both) point it to a different Minecraft folder and launcher, `PAPERCLIENT_CONFIG` moves its own settings. `PAPERCLIENT_LIST` and `PAPERCLIENT_LIST_KEY` (a public key file) use another signed list, and building with `PAPERCLIENT_VERSION` set makes it think it is another version. Never ship a build with it.

## File list

Apart from Minecraft itself and the mods and shaders you pick on Modrinth, the launcher only downloads what is in a signed `manifest.json`. `tools/manifest.py` writes it and reads the versions from a PaperClient checkout next to this folder:

```
python3 tools/manifest.py dev --jar /path/to/paperclient.jar --out /tmp/list

python3 tools/manifest.py release --jar paperclient-0.1.0-BETA.jar \
    --url https://example.org/paperclient-0.1.0-BETA.jar \
    --notes notes.json --out dist
```

The first one is for the `dev` feature. The second one leaves the jar, `manifest.json` and `manifest.json.sig` in `dist`. Upload the jar first, then the other two.

New launchers go in with `--launcher-version`, `--launcher-page` and one `--launcher-file PLATFORM=FILE` each (`windows-x86_64`, `linux-x86_64`, `linux-x86_64-appimage`). They have to be on the same server as the list. `--older old-manifest.json` keeps an earlier Minecraft version available for instances.

It signs with `~/.config/paperclient-launcher/manifest.key`, an unencrypted key from `tauri signer generate`. The public half is `src-tauri/manifest.pub` and gets compiled in. So if you fork this you need your own pair, and your own address in `src-tauri/src/manifest.rs`. Keep a copy of the key somewhere safe. If it's lost, every installed launcher stops getting updates.

Tests: `python3 -m unittest discover -s tools` and `cargo test`. After changing dependencies run `tools/licenses.py`.

## License

MIT. Everything that isn't mine is listed in [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).

Not an official Minecraft product, not approved by or associated with Mojang or Microsoft.

More at https://paperstream.dev. Questions and bugs: https://dc.gg/paperstream or support@paperstream.dev
