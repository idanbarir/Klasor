# Everything Klasor does

[Back to the README](../README.md)

- Tabs, with history, reopening and duplicating; drag them into any order
- Four views (icons, list, details, columns), each folder remembering its own view, sorting and size
- **Columns** show the whole way to a folder side by side, and what is in the marked one. The arrow keys walk through them
- **Your own columns** in Details: created, last accessed, extension, location, owner, permissions and more, in any order, with or without the hour. The button over the end of the table opens the list
- Sorting with folders first or mixed in, and grouping by day or type
- **Your own sidebar**: lists of folders with your names, colors and icons, placed anywhere, above or below the system folders. Every built-in place can be shown or hidden
- **Recent files** in the sidebar, by day, from Klasor and other apps, with a way to their folders
- **New file** from a blank (text, Word, Excel, PowerPoint, Markdown) or from your own templates folder
- **Two folders side by side** in any tab, with dragging, copying and moving between them; split tabs come back when Klasor opens again
- **Compare two folders** and everything inside them: what is missing, what is newer, and copying it over in one click. A newer file is never replaced by an older one, and what is replaced goes to the trash
- **Quick look** with Space: PDF, pictures, Word and OpenDocument texts, sheets (XLSX, ODS, CSV) as tables, the files in a ZIP or another archive, sound, video and plain text, without opening an app
- **Your own actions** in the right-click menu: a command, the files it is for, and an icon. Ready-made ones convert pictures, save documents as PDF, join PDF files and more. New files get a free name, and can be taken back with undo
- Permissions can be changed, for a folder with all that is in it too, and undone. AppImages run on double-click, once you allow it
- **Tags** for files and folders: ready-made ones, and your own with any name, colour and icon. Find them in the sidebar or by typing `#name` in the search. They stay on a file that is moved, copied or renamed, in the attribute that other file managers use too (`user.xdg.tags`)
- Photo details: when it was taken, camera, exposure and place; title, artist and cover for music. The date a photo was taken can go into its name when renaming many files
- **Rename many files at once**: replace text, add text or a date, or number them, with every new name shown before anything happens
- **What takes up space**: any folder or drive as rectangles by size that you can step into, beside a list from the largest to the smallest
- New folder, copy, cut, paste, move, rename (click a selected name, or F2), trash and restore, all with **undo and redo**
- **Lock with a password**: right-click files to put them in an encrypted ZIP (AES-256). The originals can go to the trash, once the archive was read back and holds the same
- **Vaults**: folders whose files and file names are encrypted by [gocryptfs](https://nuetzlich.net/gocryptfs/) (`sudo apt install gocryptfs`). With the password they open like any other folder, and lock again when they are not used. A forgotten password cannot be recovered; an optional hint can remind you of it, and lies unencrypted in the vault's folder. In a synced folder only the encrypted files reach the cloud. Klasor keeps names from a vault out of its settings, tags and the list of recent files; other apps you open the files with may still remember them
- **Servers**: Windows shares and storage devices (SMB), WebDAV, SFTP and FTP open as folders and stay in the sidebar, connected in one click. Passwords go to the system's keyring only
- Drives and servers with a button to remove them safely
- **Merge folders** of the same name: what is new goes in, what is the same stays, and you decide about files that differ. All of it can be undone
- **Paste a picture** from the clipboard as a file, such as a screenshot
- Names that Windows drives refuse are changed on the way there, and you are told
- Drag and drop between folders, tabs, the path bar, the sidebar and other programs
- Right-click any folder in the path bar: open it in a terminal, a new tab or the other side, or copy its path
- Clear file icons that say what a file is, or the icons of the apps that open them
- An information panel with previews, page and word counts, dimensions and lengths
- Search in a folder and everything inside it, by name or **inside the files**: Word, OpenDocument, PDF, spreadsheets, slides, e-books and plain text. Vowel points, accents and letter case make no difference, and Quick look opens where the words are. Words that are nearly the same are listed apart, below: with a typo, or in another spelling
- Open in the default app or another one, open in a terminal
- **Cloud folders** that are connected to the system work like any other, and can have the icon of the service. Files that are only in the cloud are not downloaded by a search or a comparison
- A short tour on the first start, and a guide in Settings (F1)
- Interface in English, Hebrew and Arabic, and file names of mixed direction shown correctly
- Light and dark, five color schemes or one made from any color you pick, a choice of colors for the icon of Klasor itself, date formats, single or double click, and a right-click menu you can trim
- A quiet note in the corner when a newer version is out. For that Klasor asks GitHub once a day which version is the newest, and sends nothing else; a switch in Settings, About turns it off
- Shortcuts that also work while another keyboard layout is active

## Archives

ZIP, 7Z, RAR, TAR (gz, xz, zst, bz2), CAB and ISO files are extracted into a new folder on double-click, or can be looked into like folders, read-only (right-click, *Look inside*; Settings has a switch for what double-click does: extract and go into the folder, only extract, look inside, or open in another app). Files in them open in their usual app, and can be extracted one by one or all together. New archives: ZIP (with an optional AES-256 password), 7Z, TAR.GZ, TAR.XZ and TAR.ZST. Nothing in an archive is ever written outside the folder it is extracted to. Needs `libarchive` (and `libarchive-dev` for building).

## Formatting a drive

Right-click a USB drive or a memory card in the sidebar, *Format…*: exFAT, FAT32 or ext4, with a name of your choice. The whole drive is erased, with all its parts, and this cannot be undone; the drive's name has to be typed first. Only drives that can be unplugged and that the system does not use are offered. The work is done by UDisks (`udisks2`); exFAT needs `exfatprogs`, FAT32 needs `dosfstools`.

## In place of the system's file manager

Settings, *External apps*, has three switches, all off at first:

- **Folders open in Klasor**: folders opened by other apps, and "Show in folder" (`org.freedesktop.FileManager1`).
- **Choose files in Klasor when opening and saving**: Klasor becomes the file window of xdg-desktop-portal. It runs as a separate process; if it ever stops answering it ends itself, and the app sees a cancelled question.
- **Ask more apps to use it**: sets `GTK_USE_PORTAL=1` for the session.

They write only inside your home folder, and switching them off removes what they wrote.

## Shortcuts

| Keys | Action |
|---|---|
| Ctrl+T, Ctrl+W, Ctrl+Shift+T | New tab (with its path marked for copying), close it, reopen it |
| Ctrl+Tab, Ctrl+1…9 | Switch tabs |
| Ctrl+Shift+PageUp, Ctrl+Shift+PageDown | Move the tab |
| Alt+arrows, Backspace | Back, forward, up |
| Ctrl+C, Ctrl+X, Ctrl+V | Copy, cut, paste |
| Ctrl+Z, Ctrl+Y | Undo, redo |
| Ctrl+Shift+N, F2 | New folder, rename (one file or many) |
| Space | Quick look; arrows go to the next file |
| Ctrl+Space, Shift+← → | In Quick look: play or pause, 10 seconds back or forward |
| Ctrl+PageUp, Ctrl+PageDown | In Quick look: previous or next sheet |
| F1 | The guide |
| Ctrl+F, Ctrl+Shift+F | Search by name, search inside files |
| Ctrl+L | Type a path |
| F3 | Two sides, or back to one |
| Tab | To the other side |
| Shift+F3 | Compare the two sides |
| Shift+F5, Shift+F6 | Copy, move to the other side |
| Delete, Shift+Delete | Trash, delete for good |
| Ctrl+scroll, Ctrl+plus, Ctrl+minus, Ctrl+0 | Larger or smaller files and text, back to normal |
| Ctrl+H, F5 | Hidden files, refresh |
| Alt+Enter, Ctrl+, | Properties, settings |
