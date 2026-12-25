<div align="center">
  <img src="src-tauri/icons/cosmog-icon.svg" width="96" height="96" alt="Cosmog" />

# Cosmog

  Your S3 storage, everywhere.  
  A fast, native app for managing files across any S3-compatible provider on desktop and android.

  [Download latest release →](https://github.com/cosmog-app/cosmog/releases/latest) · [Join the Discord →](https://discord.gg/kvVQxJJwyx)

</div>

> [!NOTE]
> **Cosmog is in active development.** Features change often and you may hit bugs. For important buckets, turn on versioning and keep your encryption keys somewhere safe.
> Found a problem? [Open an issue](https://github.com/cosmog-app/cosmog/issues) and we'll fix it.

<div align="center">

<img src="docs/preview.gif" width="76%" alt="Cosmog on desktop: dashboard, file preview, upload, download, copy, tags, search and settings" />
<img src="docs/preview-phone.gif" width="21%" alt="The same tour on an Android phone" />

<sub>The same app on desktop and Android</sub>

</div>

---

## What you can do

### Files

- 🗂️ **Browse** buckets and folders with fast column navigation, or switch to a list
- 📤 **Upload and download** with a background queue, progress tracking, and retry
- 📁 **Upload whole folders** with a summary first, an overwrite check, and resume after restart
- 📥 **Download whole folders** or selected files: accept a summary, skip or overwrite, cancel, and resume after restart
- 📦 **Move and copy** files and folders to another folder, bucket, or account
- 🗑️ **Delete** files or whole folders in the background, with progress and cancel
- 🔍 **Search** a whole bucket by file name or path
- 🔗 **Share** files instantly with presigned links

### View and edit

- 👁️ **Preview** images, audio, PDFs, spreadsheets, JSON, XML, text, and code without downloading
- ✏️ **Create and edit** text files, spreadsheets, and images (crop, rotate, flip) directly in the app
- 🏷️ **Tag files** where your provider supports it
- 🕘 **Version history** see, restore, or delete older versions of a file in versioned buckets
- 🧩 **Plugins** open and edit more file types, starting with [Excalidraw](#plugins) drawings (desktop only, beta)

### Buckets and accounts

- 👤 **Multiple accounts** and providers side by side
- 📊 **Analyze** storage: size by file type, growth over time, and largest objects
- ⚙️ **Bucket settings** manage versioning, CORS rules, and policies where your provider supports them
- 🧹 **Clean up** unfinished uploads that take up hidden, billed space
- 🔒 **Encrypt** entire buckets on your device with per-bucket keys
- 📈 **Request logs** see every S3 call the app makes, with a dashboard for volume, latency, and errors

### Automation and setup

- 🌙 **Night Watcher** keeps a local folder backed up to a bucket, one way, in the background (beta)
- 🤖 **MCP server** lets a local AI client (Claude, Cursor, and more) browse, search, and transfer your objects, safe by default (desktop only, beta)
- 💾 **Back up settings** to move accounts and settings to another device (secret keys are never included)
- 🌍 **Seven languages**, picked automatically from your device

## Why Cosmog

| | Cosmog | S3 Browser | Cyberduck | Transmit 5 |
| --- | :---: | :---: | :---: | :---: |
| macOS | ✅ | ❌ | ✅ | ✅ |
| Windows | ✅ | ✅ | ✅ | ❌ |
| Linux | ✅ | ❌ | ❌ | ❌ |
| **Android** | ✅ | ❌ | ❌ | ❌ |
| Free & open source | ✅ | Personal only | Donationware | ❌ Paid |
| Full-text search | ✅ | ❌ | ❌ | ❌ |
| Client-side encryption | ✅ | ❌ | ✅ (Cryptomator) | ❌ |
| In-app file preview | ✅ | ❌ | ❌ | Limited |
| In-app editor | ✅ | ❌ | ❌ | ❌ |
| Background auto-sync (one-way backup) | ✅ | ❌ | ❌ | ❌ |
| Local AI control (MCP) | ✅ | ❌ | ❌ | ❌ |
| Multiple accounts | ✅ | ✅ | ✅ | ✅ |

## Plugins

Plugins let Cosmog open and edit more file types. Install them from the **Plugins** tab in the app. They are available on desktop only and are still in beta.

| Plugin | Files | What it does |
| --- | --- | --- |
| [Excalidraw](https://github.com/cosmog-app/cosmog-plugins/tree/main/plugins/excalidraw) | `.excalidraw` | Sketch hand-drawn diagrams and whiteboards |

**With Excalidraw you can:**

- Create a drawing from **New File**, or open an existing one from the preview pane or right-click menu
- Edit in the full Excalidraw editor, offline, and save back to the same file in your bucket
- Pick up unsaved work later: drafts are kept on your device until you save or discard them
- Get a warning instead of a silent overwrite if the file changed in the bucket while you were editing
- Open the same files on [excalidraw.com](https://excalidraw.com), since the format is unchanged

Live collaboration and share links are turned off, because plugins have no network access.

**Safe by design:** Cosmog only installs plugins signed by us. Each one runs in a sandbox and never sees your credentials or the rest of your buckets, only the file you open in it. Plugins update automatically by default, and an update that asks for new permissions waits for your approval.

Excalidraw is free, open source software made by [Excalidraw and its contributors](https://github.com/excalidraw/excalidraw). For how plugins work, see [PLUGINS.md](docs/PLUGINS.md).

## Works with your provider

AWS S3, Cloudflare R2, Backblaze B2, DigitalOcean Spaces, Wasabi, MinIO, and any S3-compatible API.

## Languages

Cosmog follows your device language and falls back to English when it has no translation for it. You can change it any time in Settings > General > Language.

🇬🇧 English · 🇨🇳 简体中文 · 🇯🇵 日本語 · 🇪🇸 Español · 🇷🇺 Русский · 🇰🇷 한국어 · 🇧🇷 Português (Brasil)

The translations are new. If something reads wrong, [open an issue](https://github.com/cosmog-app/cosmog/issues) or tell us on [Discord](https://discord.gg/kvVQxJJwyx). To add a language, see [DOCS.md](docs/DOCS.md#i18n).

## Download

| Platform | Link | File to download |
| --- | --- | --- |
| macOS (Apple Silicon) | [Download](https://github.com/cosmog-app/cosmog/releases/latest) | `Cosmog_*_aarch64.dmg` |
| macOS (Intel) | [Download](https://github.com/cosmog-app/cosmog/releases/latest) | `Cosmog_*_x64.dmg` |
| Windows | [Download](https://github.com/cosmog-app/cosmog/releases/latest) | `Cosmog_*_x64-setup.exe` or `.msi` |
| Linux (AppImage) | [Download](https://github.com/cosmog-app/cosmog/releases/latest) | `Cosmog_*_amd64.AppImage` |
| Linux (deb) | [Download](https://github.com/cosmog-app/cosmog/releases/latest) | `Cosmog_*_amd64.deb` |
| Linux (rpm) | [Download](https://github.com/cosmog-app/cosmog/releases/latest) | `Cosmog-*-1.x86_64.rpm` |
| Android (requires 7.0+) | [Download](https://github.com/cosmog-app/cosmog/releases/latest) | `Cosmog-*-android-arm64.apk` (most phones) |

Credentials are stored in the native OS secret store on each platform and never written to disk.

## Community

Questions, feedback, or ideas? Join the [Cosmog Discord](https://discord.gg/kvVQxJJwyx).

## Development

Requires [Rust](https://rustup.rs) and Node 22+.

```sh
npm install
npm run tauri dev    # desktop, hot reload
npm run tauri build  # desktop, production
```

For Android setup and internals, see [DOCS.md](docs/DOCS.md).
