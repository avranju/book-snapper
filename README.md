# 📖 Book Snapper

A small Windows desktop app that saves you from doing something tedious by hand: **it turns the
page of an e-book, takes a screenshot, and repeats**, then uses Windows' own built-in OCR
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
- read the text out of the pictures with **Windows' built-in OCR engine**
  (`Windows.Media.Ocr`, part of Windows itself, works offline) and save it as a `.txt` file.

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

Get the installer from the [Releases page](../../releases). It's a standard Windows installer.

- The installer isn't code-signed, so Windows SmartScreen will warn you the first time.
  Click **More info**, then **Run anyway**.
- Windows 10 or 11 only.

## How to use it

1. Open your book in its reader app (tested with the Microsoft Store **Kindle** app).
2. In Book Snapper, **pick the book's window** from the list. "Snap the book left" puts the book
   on the left half of the screen and Book Snapper on the right. Kindle then shows one page at a
   time.
3. **Choose a folder** and a book name. Pages are saved as `page-0001.png`, `page-0002.png`, …
4. Optional: **Take a test picture & set the trim** to drag guide lines that cut off the title
   bar and page counter.
5. Press **Start capturing**. Book Snapper hides itself while it works, and the book window
   must stay visible. Press **Esc** at any time to stop.

## Building from source

You need Node.js (LTS), Rust (via rustup) and the Visual Studio 2022 C++ Build Tools.

```powershell
npm install
npx tauri dev      # run it
npx tauri build    # make the installer (src-tauri\target\release\bundle\nsis\)
```

Built with [Tauri 2](https://tauri.app): a Rust back end (`src-tauri/src/main.rs`) and a plain
HTML/CSS/JavaScript front end (`src/`). Run the tests with `cargo test` in `src-tauri`. The OCR
test reads `src-tauri/test-fixtures/screenshot.png`, the same sample picture shown above.

## Licence

[MIT](LICENSE) © 2026 Christopher Carlson
