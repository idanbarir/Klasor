# Klasor

**A file manager for Linux that is careful with your files, and bends to the way you work.**

[עברית](README.he.md) · [Everything it does](docs/features.md) · [Download](https://github.com/idanbarir/Klasor/releases)

Klasor needs no getting used to: tabs, a sidebar and a right-click menu are where you expect them. More is there when you want it, and out of the way when you do not. *Klasör* is Turkish for "folder".

<!-- picture of the main window -->

> **Young software.** Klasor is built to be careful, but keep a backup of what matters, as you should with any file manager.

## What it is about

**Your files come first.** Nothing is overwritten: "Replace" puts the old file in the trash. Copying, moving, renaming, tags and permissions can be undone, and Undo says what it is about to take back. System folders are locked, and sensitive ones ask first.

**Find what is inside.** Search by name or in the text of PDF, Word, OpenDocument, spreadsheets, slides and e-books. A small typo still finds the file. No index is built.

**At home from right to left.** The whole window turns around in Hebrew, names that mix Hebrew and English read correctly, and shortcuts work whichever keyboard layout is on. Search knows vowel points, final letters, and full and defective spelling.

**Arranged by you.** Make lists of folders with your own names, colors and icons. Every built-in place in the sidebar can be hidden, the right-click menu can be trimmed, and you can add your own actions to it.

## Also in it

- Icons, list, details and columns; two folders side by side in any tab
- Quick look with Space: PDF, documents, sheets, pictures, archives, sound and video
- Compare two folders and copy over what is missing or newer
- Rename many files at once, with every new name shown first
- What takes up space, as a map you can step into
- Tags, encrypted ZIP files, and encrypted folders with [gocryptfs](https://nuetzlich.net/gocryptfs/)
- Servers: SMB, WebDAV, SFTP and FTP

[The full list, with all the shortcuts](docs/features.md)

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

Each language is one file in [`locales`](locales). Copy `en.json`, translate the values, and add a line to `LANGS` in `src/i18n.rs`.

## License

MIT. The symbols offered for folders come from [Lucide](https://lucide.dev) (ISC and MIT licenses, see `data/symbols/LICENSE`).
