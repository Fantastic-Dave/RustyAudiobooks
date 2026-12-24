# RustyAudiobooks

<img src="android/icon-512.png" width="96" alt="">

An Android client for [Audiobookshelf](https://www.audiobookshelf.org), written in Rust and light on memory. Built for Audiobookshelf 3.0; needs a server from 2.26 on, and a 64-bit phone with Android 10 or later.

![The six designs by day](docs/designs-day.png)
![The player in each design by night](docs/designs-night.png)

## What it does

- Plays audiobooks and podcasts, streamed or downloaded, with your place kept in step with the server. Works offline.
- Matches books with Audible for details, tags, covers and chapters.
- Reads EPUB, MOBI, AZW3, PDF, CBZ and CBR.
- Sleep timer that remembers where you dropped off, bookmarks, speed per book, lock screen controls, Android Auto.
- Podcast, library and server administration, and single sign-on (OpenID).
- Six designs, each with a day and a night version. Classic follows the look of the official app.

Not included: Chromecast and home screen widgets. This is an early release: Android Auto, conversion, email and some admin features have had little or no testing on real phones and servers.

## Install

Download `RustyAudiobooks.apk` from [Releases](https://github.com/Fantastic-Dave/RustyAudiobooks/releases/latest), open it on your phone, and allow installs from your browser when Android asks.

## Privacy

The app talks to your own server and nothing else unless you ask it to. Looking for updates on GitHub is off until you turn it on in Settings; then it looks once a day, and downloads only when you say so. There are no analytics.

This is an independent project, not made or endorsed by the Audiobookshelf team.

## What's where

- `core/` is the app without a face: server client, offline store, syncing, downloads, audio engine.
- `app/` is the screens (`app/ui`, in Slint) and the code that drives them (`app/src/ui.rs`).
- `app/src/android.rs` is sound output and the bridge to Android.
- `android/java/` is about 250 lines of Java. Android only accepts Java classes for background playback, lock screen controls and Android Auto.
- `vendor/slint-android-femtovg` is Slint's Android backend, changed to draw with FemtoVG instead of Skia, so there is no C++ in the app.

## Building

On a computer with Android Studio's NDK and the Rust target `aarch64-linux-android` installed:

    cargo install cargo-ndk
    cargo ndk -t arm64-v8a -P 29 build --release -p rustyaudiobooks-app --lib
    PLATFORM_JAR=$ANDROID_HOME/platforms/android-35/android.jar RES_JAR=$PLATFORM_JAR D8=$ANDROID_HOME/build-tools/35.0.0/d8 ./package.sh

`package.sh` needs `aapt2`, `zipalign`, `apksigner` and `javac` on the path. `build-android.sh` is the script used for the first test build, on a machine without the NDK; its paths are specific to that machine.

`package.sh` signs with the key in `KEYSTORE` (password in `KEYPASS`). Make one with `keytool`, and keep it safe and private: Android only installs an update over an app signed with the same key. The key for the published releases isn't in this repository.

To publish an update, raise both version numbers in `android/AndroidManifest.xml` and the one in each `Cargo.toml`, then attach `RustyAudiobooks.apk` to a GitHub release tagged like `v0.3.1`.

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
