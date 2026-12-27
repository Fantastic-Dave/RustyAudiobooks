# RustyAudiobooks

<img src="android/icon-512.png" width="96" alt="">

A client for [Audiobookshelf](https://www.audiobookshelf.org) on Android, Windows, Mac and Linux, written in Rust and light on memory. Built for Audiobookshelf 3.0; needs a server from 2.26 on, and a 64-bit phone with Android 10 or later, or a 64-bit computer with Windows 10, macOS 11 or a Linux from about 2020, or later. ARM computers have their own versions.

![The six designs by day](docs/designs-day.png)
![The player in each design by night](docs/designs-night.png)
![On a computer](docs/desktop.png)

## What it does

- Plays audiobooks and podcasts, streamed or downloaded, with your place kept in step with the server. Works offline.
- Matches books with Audible for details, tags, covers and chapters.
- Reads EPUB, MOBI, AZW3, PDF, CBZ and CBR.
- Sleep timer that remembers where you dropped off, bookmarks, speed per book, lock screen controls, Android Auto.
- Podcast, library and server administration, and single sign-on (OpenID).
- On a computer: a sidebar and more covers per row in a wide window, keyboard shortcuts (listed under Settings), and your keyboard's media keys.
- Six designs, each with a day and a night version. Classic follows the look of the official app.

Not included: Chromecast and home screen widgets. This is an early release: Android Auto, conversion, email and some admin features have had little or no testing on real phones, computers and servers.

## Install

Everything is under [Releases](https://github.com/Fantastic-Dave/RustyAudiobooks/releases/latest).

- **Android:** open `RustyAudiobooks.apk` on your phone, and allow installs from your browser when Android asks.
- **Windows:** run `RustyAudiobooks-Setup.exe`, or `RustyAudiobooks-Setup-arm64.exe` on an ARM computer such as a Snapdragon laptop. It isn't signed with a paid certificate, so Windows may say it's from an unknown publisher; choose More info, then Run anyway.
- **Mac:** open `RustyAudiobooks-Mac.dmg`, drag the app into Applications and open it. It works on Apple and Intel processors. It isn't signed through a paid Apple account, so macOS stops it the first time: go to System Settings, Privacy & Security, scroll down and choose Open Anyway.
- **Debian, Ubuntu, Mint:** `sudo apt install ./RustyAudiobooks-Linux.deb`
- **Linux on ARM**, such as a 64-bit Raspberry Pi: the same, with the files that have `arm64` in their names.
- **Other Linux:** unpack `RustyAudiobooks-Linux.tar.gz` and run `./install.sh` in it. `./install.sh remove` takes it away again.

## Privacy

The app talks to your own server and nothing else unless you ask it to. Looking for updates on GitHub is off until you turn it on in Settings; then it looks once a day, and downloads only when you say so. There are no analytics.

This is an independent project, not made or endorsed by the Audiobookshelf team.

## What's where

- `core/` is the app without a face: server client, offline store, syncing, downloads, audio engine.
- `app/` is the screens (`app/ui`, in Slint) and the code that drives them (`app/src/ui.rs`).
- `app/src/android.rs` is sound output and the bridge to Android.
- `app/src/desktop.rs` is the same for Windows, Mac and Linux, with `app/src/mac.rs` for what only a Mac needs, and `desktop/` holds the installer files.
- `android/java/` is about 250 lines of Java. Android only accepts Java classes for background playback, lock screen controls and Android Auto.
- `vendor/slint-android-femtovg` is Slint's Android backend, changed to draw with FemtoVG instead of Skia, so there is no C++ in the app.

## Building

On a computer with Android Studio's NDK and the Rust target `aarch64-linux-android` installed:

    cargo install cargo-ndk
    cargo ndk -t arm64-v8a -P 29 build --release -p rustyaudiobooks-app --lib
    PLATFORM_JAR=$ANDROID_HOME/platforms/android-35/android.jar RES_JAR=$PLATFORM_JAR D8=$ANDROID_HOME/build-tools/35.0.0/d8 ./package.sh

`package.sh` needs `aapt2`, `zipalign`, `apksigner` and `javac` on the path. `build-android.sh` is the script used for the first test build, on a machine without the NDK; its paths are specific to that machine.

`package.sh` signs with the key in `KEYSTORE` (password in `KEYPASS`). Make one with `keytool`, and keep it safe and private: Android only installs an update over an app signed with the same key. The key for the published releases isn't in this repository.

For Linux run `./package-linux.sh`, for a Mac `./package-mac.sh` on a Mac, and for Windows `./build-windows.sh` on Linux followed by `makensis` on `desktop/setup.nsi`.

GitHub can do all of it. `.github/workflows/build.yml` builds every version on the right kind of machine, opens each one there to see that it draws, and puts the files in a draft release. To publish an update, raise the version in both `Cargo.toml` files and both version numbers in `android/AndroidManifest.xml`, write what's new in `RELEASE.md`, and push to `main`. When the draft appears under Releases, look it over and press Publish. The Android app is only included when the repository has a secret called `ANDROID_KEY`, holding the signing key file as base64. Keep the file names as they are: the updater looks for them.

## Testing without a phone

Both need a running Audiobookshelf server with the test books in it, and change its data, so don't point them at your real one.

    cargo run -p rustyaudiobooks-core --example live -- 127.0.0.1:13378
    cargo run -p rustyaudiobooks-app --example tour -- /tmp/pictures 390 844

## Licence

GPL-3.0, because Slint is used under the GPL. The fonts are under the Open Font License. The Classic design takes its colours from the official Audiobookshelf app, which is also GPL-3.0.

## Where things are

| Path | What it does |
| --- | --- |
| `core/src/ebook.rs`, `palm.rs` | Ebook formats |
| `core/src/hls.rs` | Server conversion and HE-AAC |
| `core/src/live.rs` | Live updates |
| `core/src/sso.rs` | OpenID |
| `app/src/pages.rs`, `admin.rs` | Podcast, library and admin pages |
| `app/src/reader.rs` | Ebook reader |
| `core/examples/live.rs`, `extra.rs` | Tests against a real server |
| `app/examples/tour.rs` | Drives every screen; set `NEW=1` for the 0.2.0 ones |
| `core/src/update.rs` | The opt-in updater |
| `app/ui/theme.slint`, `classic.slint` | The designs, and the Classic layout |
