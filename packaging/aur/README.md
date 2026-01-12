# AUR packaging

The AUR package builds from source with cargo and installs straight into the
system. There is no installer on Linux: `makepkg` and `pacman` do that job.

```
cd packaging/aur
makepkg -si
```

`sha256sums` is `SKIP` until there is a tagged release to hash. Once the tag
exists, replace it with the real digest:

```
updpkgsums
```

Installed files:

| Path | What |
| --- | --- |
| `/usr/bin/alterion-open-sheets` | the spreadsheet application |
| `/usr/bin/alterion-sheets-launcher` | the splash the menu entry starts; it checks for an update, then starts the application |
| `/usr/share/applications/alterion-open-sheets.desktop` | menu entry, listed under "Open with" for .xlsx, .xls, .ods, .csv and .tsv |
| `/usr/share/icons/hicolor/scalable/apps/alterion-open-sheets.svg` | the icon |
| `/usr/share/icons/hicolor/scalable/mimetypes/alterion-sheets-document.svg` | the spreadsheet document artwork, under its own name |
| `/usr/share/mime/packages/alterion-open-sheets.xml` | globs for the five standard types, nothing redefined |

The package does not make itself the default for any file type. Choose it with
the file manager's "Open with", or `xdg-mime default alterion-open-sheets.desktop <type>`.

The window is drawn by gpui, so the dependencies are what it reaches the
display and the fonts through (xcb, Wayland, xkbcommon, fontconfig). No webview
is needed.
