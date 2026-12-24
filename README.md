# Klasor

**A clear, fast and familiar file manager for Linux.**

Klasor is meant to need no getting used to: if you have ever used a file manager, you already know this one.
*Klasör* is Turkish for "folder".

> **Early version, view only.** 0.1 shows and opens files. It has no code that can change, move or delete them
> (a test checks this), so it is safe to try beside your current file manager.

## What works

- Tabs, with history, reopening and duplicating
- Three views (icons, list, details), each folder remembering its own view, sorting and size
- **Your own sidebar**: lists of folders with your names, colors and icons, placed anywhere, above or below the system folders
- Clear file icons that say what a file is, or the icons of the apps that open them
- An information panel with previews, page and word counts, dimensions and lengths
- Search in a folder and everything inside it
- Open in the default app or another one, open in a terminal
- English and Hebrew interface, fully right to left, and mixed-direction file names shown correctly
- Light and dark, five color schemes, date formats, single or double click, and a right-click menu you can trim
- Shortcuts that also work while a Hebrew or Arabic keyboard layout is active

## Next

Copying, moving, renaming and deleting with undo; compressing and looking inside archives; connecting to servers (SMB, WebDAV, SFTP).

## Install

Needs GTK 4.14 or newer: Ubuntu 24.04, Zorin OS 18, Linux Mint 22, Debian 13, or later.
Download `klasor_…_amd64.deb` from the [Releases](https://github.com/idanbarir/Klasor/releases) page and open it, or run
`sudo apt install ./klasor_*_amd64.deb` in the folder it is in.

## Build from source

```bash
sudo apt install build-essential pkg-config libgtk-4-dev
cargo run --release
```

## Shortcuts

| Keys | Action |
|---|---|
| Ctrl+T, Ctrl+W, Ctrl+Shift+T | New tab, close it, reopen it |
| Ctrl+Tab, Ctrl+1…9 | Switch tabs |
| Alt+arrows, Backspace | Back, forward, up |
| Ctrl+F, Ctrl+L | Search, type a path |
| Ctrl+H, F5 | Hidden files, refresh |
| Alt+Enter, Ctrl+, | Properties, settings |

## Translating

Each language is one file in [`locales`](locales). Copy `en.json`, translate the values, and add a line to `LANGS` in `src/i18n.rs`.

## License

MIT
