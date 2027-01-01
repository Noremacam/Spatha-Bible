# Spatha Bible

<p align="center">
  <img src="data/icons/hicolor/scalable/apps/io.github.noremacam.Spatha.svg" width="128" height="128" alt="Spatha Bible Logo" />
</p>

<p align="center">
  <strong>An open-source Bible study application for GNOME, combining the SWORD Project ecosystem with modern GTK4 and Libadwaita ergonomics.</strong>
</p>

---

## Screenshots

<p align="center">
  <img src="data/screenshots/main-view-modern.png" alt="Main reading view in Dark mode with study notes, multi-color verse bookmarks, red-letter text, and commentary sidebar" />
</p>

| | |
| :---: | :---: |
| ![Dual-translation split view in Light mode with RTL script support](data/screenshots/split-view-light.png)<br>**Dual-Translation Split View & RTL Support** | ![AMOLED mode with commentary sidebar](data/screenshots/amoled-commentary.png)<br>**AMOLED Mode & Commentary Sidebar** |
| ![Study Notes Manager dialog with notes list and rich-text editor](data/screenshots/study-notes-manager.png)<br>**Study Notes Manager** | ![Verse of the Day dialog with purple accent and multi-color bookmarks](data/screenshots/verse-of-the-day.png)<br>**Verse of the Day & Bookmarks** |
| ![Module Manager](data/screenshots/module-manager.png)<br>**Multi-Repository Module Manager** | ![Preferences dialog in Light mode with language selector and accent colors](data/screenshots/preferences.png)<br>**Accent Colors, Language & Reading Preferences** |

---

## Features

- **Ready Out of the Box**: Includes a bundled KJV SWORD module and compressed SQLite database for immediate offline reading and fast full-text scripture search.
- **Dual-Translation Split View**: Read two Bible translations side by side with optional passage and verse synchronization, independent font scaling, and cross-pane verse highlighting.
- **Commentary Sidebar**: Toggleable commentary pane (`Ctrl+Shift+C`) powered by installed SWORD commentary modules.
- **Study Notes & Multi-Color Bookmarks**:
  - Rich-text personal study notes panel (`Ctrl+Shift+I` / `F8`) with formatting controls.
  - Study Notes Manager dialog with a Miller column browser, date view, and note search.
  - Multi-color verse bookmarks (`Ctrl+D`) sortable by color or date.
- **Adwaita Theming & Typography**:
  - **System / Light / Dark / AMOLED Modes**: Follows GNOME style preferences or switches to a pure pitch-black (`#000000`) AMOLED canvas across the reader and study panels.
  - **Selectable Fonts & Scaling**: Choose between System, Serif, Classic Serif, Sans, Atkinson Hyperlegible, and OpenDyslexic, with quick font scaling (`Ctrl++` / `Ctrl+-`).
- **Fast Scripture Navigation**:
  - Passage picker (`Ctrl+J`) with fuzzy search and Testament, Book, Chapter, and Verse grids.
  - Linked previous/next chapter buttons (`Alt+Left` / `Alt+Right`) with automatic book transitions.
- **Multi-Repository Module Manager**: Browse, search, install, and manage SWORD Bibles and commentaries (`Ctrl+M`) from CrossWire Main, Lockman Foundation, eBible.org, Bible.org, CrossWire Wycliffe, German Bible Society (DBG), CrossWire Beta, and IBT, with system-language prioritization.
- **Adaptive & Localized**: Responsive Libadwaita layout (`AdwBreakpoint`) that adapts to the window size, with UI translations for 23 languages, selectable in Preferences.

---

## Architecture & Tech Stack

- **Language**: Rust (2021 Edition)
- **GUI Toolkit**: GTK4 (`gtk4`) and Libadwaita 1.6+ (`libadwaita`)
- **Reader Engine**: WebKitGTK 6.0 (`webkit6`)
- **Storage**: SQLite via `rusqlite`
- **Networking**: `libsoup` 3 (`soup3`)
- **Build System**: Meson (`>= 0.62.0`) + Cargo
- **Target Platform**: GNOME 51 (`org.gnome.Platform//51`)

---

## Building & Installation

### Building & Installing Locally with Flatpak

1. Install the GNOME 51 SDK and Rust extension:
   ```bash
   flatpak install flathub org.gnome.Platform//51 org.gnome.Sdk//51 org.freedesktop.Sdk.Extension.rust-stable//26.08
   ```
2. Build and install Spatha:
   ```bash
   flatpak-builder --user --install --force-clean build-dir build-aux/io.github.noremacam.Spatha.json
   ```
3. Run Spatha:
   ```bash
   flatpak run io.github.noremacam.Spatha
   ```

### Building with Meson Directly

```bash
meson setup _build --prefix=/usr
ninja -C _build
ninja -C _build install
```

---

## Keyboard Shortcuts

| Shortcut | Action |
| :--- | :--- |
| <kbd>Ctrl</kbd> + <kbd>J</kbd> | Jump to Passage |
| <kbd>Ctrl</kbd> + <kbd>F</kbd> | Search Scripture |
| <kbd>Alt</kbd> + <kbd>Left</kbd> | Previous Chapter |
| <kbd>Alt</kbd> + <kbd>Right</kbd> | Next Chapter |
| <kbd>F9</kbd> | Toggle Library Sidebar |
| <kbd>Ctrl</kbd> + <kbd>Shift</kbd> + <kbd>C</kbd> | Toggle Commentary Sidebar |
| <kbd>Ctrl</kbd> + <kbd>Shift</kbd> + <kbd>I</kbd> / <kbd>F8</kbd> | Toggle Study Notes |
| <kbd>Ctrl</kbd> + <kbd>D</kbd> | Bookmark Current Passage |
| <kbd>Ctrl</kbd> + <kbd>+</kbd> | Increase Font Size |
| <kbd>Ctrl</kbd> + <kbd>-</kbd> | Decrease Font Size |
| <kbd>Ctrl</kbd> + <kbd>M</kbd> | Manage Modules |
| <kbd>Ctrl</kbd> + <kbd>?</kbd> | Keyboard Shortcuts |
| <kbd>Ctrl</kbd> + <kbd>Q</kbd> | Quit Application |

---

## AI Disclosure

Spatha Bible was made almost entirely with AI(mostly Gemini Neon). I am a mediocre programmer and Linux enjoyer who always had a nice Bible app in both MacOS and Windows. Unfortunately, the Linux Bible applications - while wonderful technical achievements - always seemed dated. I wanted a Bible application that fit in with my Gnome desktop, and AI gave me a way to do that. 

I understand and sympathize with anti-AI sentiments. Unlike the two dozen AI-made music players, there's really not a large selection of Bible applications available, so I felt this application filled a meaningful gap. If you love the Bible, are a decent programmer, and hate AI, please make a modern Bible application that will render my modest but consistent efforts moot.

*The application logo was created by a compensated human artist.*

---

## License

Spatha Bible is free software released under the terms of the **GNU General Public License v2.0 or later** (`GPL-2.0-or-later`).
Based on work by Cameron VanNatta and the CrossWire Bible Society.

### Third-Party Fonts, Texts & Licenses

- **Atkinson Hyperlegible**: Copyright (c) 2020-2024, Braille Institute of America, Inc., with Reserved Font Name Atkinson Hyperlegible. Licensed under the SIL Open Font License, Version 1.1 (`data/resources/fonts/AtkinsonHyperlegible/OFL.txt`).
- **OpenDyslexic**: Copyright (c) 2012-2019, Abbie Gonzalez (`https://abbiecod.es`), with Reserved Font Name OpenDyslexic. Licensed under the SIL Open Font License, Version 1.1 (`data/resources/fonts/OpenDyslexic-OFL.txt`).
- **Verse of the Day Dataset**: Adapted from the [AO Lab Free Use Bible API](https://github.com/HelloAOLab/bible-api) Verse of the Day dataset, licensed under the MIT License (`data/resources/verse-of-the-day.json`).
- **Bundled KJV SWORD Module**: Distributed by the CrossWire Bible Society under the GNU General Public License (`data/sword/mods.d/kjv.conf`); rights to the base 1769 King James Version text are held by the Crown in the United Kingdom.
