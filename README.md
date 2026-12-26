# Klasor

**A file manager for Linux that feels familiar from the first minute, and is careful with your files.**

[Download](https://github.com/idanbarir/Klasor/releases) · [Everything it does](docs/features.md) · [Hebrew](README.he.md) · [Arabic](README.ar.md)

![The main window: lists of folders with their own colors and icons, tabs that carry them, and a preview at the side](docs/pictures/en/main.png)

Moving to Linux, or from one desktop to another, should not mean learning to manage files all over again. In Klasor things are where you expect them, are called what you expect, and do what you expect. There is much more to it, and it stays out of the way until you want it.

> **This is a beta, the first public version.** Klasor is built to be careful, but keep a backup of what matters, as you should with any file manager. If something does not work as you expect, please [report it](https://github.com/idanbarir/Klasor/issues).

## What it is about

**Familiar and predictable.** Tabs, a sidebar, a path you can click or type, a right-click menu and the shortcuts you already know. A short tour is offered the first time, and a guide is always there in Settings.

**Your files come first.** "Replace" puts the old file in the trash. Copying, moving, renaming and deleting to the trash can be undone, and Undo says what it is about to take back. System folders are locked, and sensitive ones ask first.

**Find what is inside.** Search by name, or in the text of PDF, Word, OpenDocument, spreadsheets, slides and e-books. A small typo still finds the file. No index is built.

**Arranged by you.** Lists of folders with your own names, colors and icons, which the tabs carry too. Five color schemes or any color you pick, light or dark. Every built-in place can be hidden, and the right-click menu can be trimmed or given actions of your own.

| ![Pictures as large icons](docs/pictures/en/photos.png) | ![Two folders side by side, in the dark](docs/pictures/en/two.png) |
|---|---|
| ![What takes up space](docs/pictures/en/space.png) | ![Colors and languages](docs/pictures/en/settings.png) |

## Also in it

- Icons, list, details and columns; two folders side by side in any tab
- Quick look with Space: PDF, documents, sheets, pictures, archives, sound and video
- Compare two folders and copy over what is missing or newer
- Rename many files at once, with every new name shown first
- What takes up space, as a map you can step into
- Tags, encrypted ZIP files, and encrypted folders with [gocryptfs](https://nuetzlich.net/gocryptfs/)
- Cloud services that are connected to your system: their folders work like any other, can have the icon of the service, and files that are only in the cloud are not downloaded by a search
- Servers: SMB, WebDAV, SFTP and FTP
- English, Hebrew and Arabic, with full support for right-to-left languages

Every feature and shortcut is described in [the full list](docs/features.md).

## How it treats your files

- Nothing is ever overwritten. "Replace" puts the old file in the trash, and only when the new one has arrived complete. Where there is no trash, as on servers, it asks.
- An interrupted copy leaves no half-finished file behind.
- Moving to another drive removes the original only after the copy was read back and found the same.
- System folders, whole drives and your home folder cannot be renamed, moved or deleted.
- Sensitive folders (Documents, settings, keys, synced cloud folders) ask first, and deleting them for good means typing their name.
- Undo never destroys anything: what it takes away goes to the trash, and it asks before taking away what was changed since.

All of this lives in [`src/ops.rs`](src/ops.rs), with its tests.

## Install

Needs GTK 4.14 or newer: Ubuntu 24.04, Zorin OS 18, Linux Mint 22, Debian 13, or later.
Download `klasor_…_amd64.deb` from the [Releases](https://github.com/idanbarir/Klasor/releases) page and open it, or run
`sudo apt install ./klasor_*_amd64.deb` in the folder it is in.
Servers need the packages `gvfs-backends` and `gvfs-fuse`, which most of these systems already have.

## Build from source

```bash
sudo apt install build-essential pkg-config libgtk-4-dev libarchive-dev poppler-utils
cargo run --release
```

## Translating

You do not need to know programming. [How to translate Klasor](docs/translating.md) explains how to add a language or correct one, and try it at once.

## Support

Klasor is free, and stays free. If it is useful to you, you can support its development through [GitHub Sponsors](https://github.com/sponsors/idanbarir), or in Bitcoin over Lightning: `quickproof974@walletofsatoshi.com` ([QR code](data/lightning.svg)).

## How it is made

Klasor is planned, designed and tested by one person, Idan Barir. The code, the tests and some of the texts were written with AI (Claude), and the code was then also reviewed with other AI tools. Tests run on every change and update.

## License

MIT. The symbols offered for folders come from [Lucide](https://lucide.dev) (ISC and MIT licenses, see `data/symbols/LICENSE`).
