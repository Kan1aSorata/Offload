# Offload

English · [简体中文](README.zh-CN.md) · [日本語](README.ja.md)

Insert a camera card — Offload backs up your photos and videos to your SSD, verifies every file, and ejects the card automatically.

## Features

- **Hands-free**: Lives quietly in the menu bar — just insert a card, no clicks needed
- **Incremental**: Re-insert the same card later and only new files are copied
- **Verified every time**: Reads every file back from the SSD to confirm integrity before ejecting
- **Organized by date**: Automatically sorts into `YYYY/MM/DD`, optionally with camera model or card name (before or after the date), or any custom folder template
- **Read-only on your card**: Never modifies or deletes files on the original memory card
- **Trilingual UI**: Built-in English, Simplified Chinese, and Japanese support (follows macOS language by default, or switch anytime in Settings)

## Installation

1. Download the latest **[Offload.dmg](https://github.com/Kan1aSorata/Offload/releases/latest/download/Offload.dmg)** (see [Releases](https://github.com/Kan1aSorata/Offload/releases) for earlier versions)
2. Open the disk image and drag **Offload** into **Applications**
3. Requires macOS 12 or later (Universal binary for Apple Silicon & Intel)

## Usage

1. On first launch, choose the SSD and folder where backups should be stored
2. Insert a camera memory card — the menu bar icon shows live backup progress
3. When finished, you receive a notification and the card is ejected safely

Your backup folder looks like this:

```text
Cards/
└── 2026/
    └── 10/
        └── 20/
            ├── DSC01234.ARW
            ├── DSC01234.JPG
            └── C0070.MP4
```

## FAQ

**Why does the Photos app also pop up when I insert a card?**  
Open **Image Capture**, select your camera card, and set **Connecting this camera opens** to **No application**.

**Why does macOS ask for access to "Removable Volumes" on the first card?**  
Click **Allow** — Offload needs this permission to read memory cards and write to your SSD. All files are copied locally and never uploaded.

**What happens if the card or SSD is disconnected mid-backup?**  
Already verified files remain intact, and any partial temporary files are cleaned up automatically. Reconnect to resume where you left off without re-copying finished files.

**What if the SSD does not have enough free space?**  
Offload checks available space before copying. If there isn't enough room, it stops immediately without ejecting the card and tells you how much more space is needed.

## Development

See the [Development Guide](docs/DEVELOPMENT.md) for building, debugging, and architecture details.
