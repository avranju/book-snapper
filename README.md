# 📖 Book Snapper

A small macOS desktop app that saves you from doing something tedious by hand: **it turns the
page of an e-book, takes a screenshot, and repeats**, then uses macOS' own built-in OCR
(text recognition) to turn those pictures back into a text file.

![Book Snapper next to a Kindle window](docs/sample.png)

> **About the book in this picture:** the page shown is from ***Dealing with Murder*** by
> **Christopher Carlson**, who also made this app. It's my own book, shown here with my permission
> as its author, purely as an example.
> If you'd like to read the rest, it's on Amazon: <https://www.amazon.com/dp/B0D6LS3XNM>

## What it does (and doesn't do)

Book Snapper only automates three things you could do yourself with the keyboard and the
Snipping Tool:

1. **Takes a screenshot** of the reader's window, exactly as it already appears on your screen.
2. **Turns the page**, by pressing the Right-arrow key (or Page Down, Space, or a mouse click)
   in that window, the same as you would.
3. **Repeats** until the pages stop changing (the end of the book), a page limit is reached,
   or you press **Esc**.

Afterwards it can optionally:

- trim the edges and split two-page spreads,
- combine the pictures into one PDF,
- read the text out of the pictures with **macOS' built-in OCR engine**
  (the Vision framework, part of macOS itself, works offline) and save it as a `.txt` file.

It does **not** remove, bypass or break any copy protection or DRM. It doesn't open,
decrypt or read e-book files, and it doesn't talk to Amazon or any other service. It sees nothing
that isn't already showing on your own screen. If a reader app blocks screenshots, Book Snapper
just gets a blank picture, the same as the Snipping Tool would.

## Please use it responsibly

Book Snapper is meant for **personal use with books you own or have the right to copy**: making
your own notes, reading your own writing, accessibility, or keeping a personal copy where the
law and the book's terms allow it. Copyright law and e-book store terms differ from country to
country, and **you** are responsible for how you use it. Don't use it to share or sell other
people's books. The software comes with no warranty (see [LICENSE](LICENSE)).

## Download

Get the disk image from the [Releases page](../../releases), open it, and drag
**Book Snapper** into your Applications folder.

- The app isn't code-signed or notarized, so Gatekeeper will warn you the first time.
  Right-click the app, choose **Open**, then click **Open** again.
- macOS 10.15 or later.

### Permissions

The first time you use Book Snapper it asks for two permissions, both under
**System Settings → Privacy & Security**:

1. **Screen Recording** — to take the pictures of the book window (and to see
   window titles in the picker). macOS may ask you to quit and reopen the app
   after granting it.
2. **Accessibility** — to focus the book window, move it when you snap it to
   half the screen, send the page-turn keys and clicks, and watch for **Esc**.

If you'd rather grant them by hand, add Book Snapper to each list in those
settings panes.

> **The app doesn't appear in one of those lists?** macOS only lists apps that
> have a *valid code signature* — an unsigned bundle can't get a stable
> identity, so its permission request is silently dropped and there is no “+”
> button to add it yourself. Book Snapper's build ad-hoc-signs the app (see
> below); if you built it yourself and hit this, re-run `npx tauri build`
> (it signs automatically) and reinstall.

## How to use it

1. Open your book in its reader app (tested with the Mac **Kindle** app and
   **Apple Books**).
2. In Book Snapper, **pick the book's window** from the list. "Snap the book left" puts the book
   on the left half of the screen and Book Snapper on the right. Kindle then shows one page at a
   time.
3. **Choose a folder** and a book name. Pages are saved as `page-0001.png`, `page-0002.png`, …
4. Optional: **Take a test picture & set the trim** to drag guide lines that cut off the title
   bar and page counter.
5. Press **Start capturing**. Book Snapper hides itself while it works, and the book window
   must stay visible. Press **Esc** at any time to stop.

## Building from source

You need Node.js (LTS), Rust (via rustup) and the Xcode Command Line Tools
(`xcode-select --install`).

```sh
npm install
npx tauri dev      # run it
npx tauri build    # make the .app and .dmg (src-tauri/target/release/bundle/)
```

Built with [Tauri 2](https://tauri.app): a Rust back end (`src-tauri/src/main.rs`) and a plain
HTML/CSS/JavaScript front end (`src/`). Run the tests with `cargo test` in `src-tauri`. The OCR
test reads `src-tauri/test-fixtures/screenshot.png`, the same sample picture shown above.

`npx tauri build` **ad-hoc signs** the app (`bundle.macOS.signingIdentity: "-"`
in `tauri.conf.json`). This isn't a Developer ID signature — Gatekeeper still
warns on first launch — but it gives the bundle a valid, stable identity, which
macOS requires before it will list the app under Privacy & Security →
Accessibility / Screen Recording. Without it the app can never be granted
access. To ship a copy that doesn't trip Gatekeeper at all, get an Apple
Developer account, set `signingIdentity` to your *Developer ID Application*
identity, and notarize the build.

The back end talks to macOS directly, with no extra SDKs: CoreGraphics
(`CGWindowListCreateImage` for the pictures, `CGEvent` for the keys and clicks),
the Accessibility API (for focusing and moving other apps' windows) and the
Vision framework (for OCR).

## Licence

[MIT](LICENSE) © 2026 Christopher Carlson
