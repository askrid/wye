# Site

The Wye website is a landing page and a 404 page, built from the repository's own files and published to GitHub Pages.

- `pages/` holds the two pages and `site.css`, which the build writes into each of them, minified. They pull text from the repository with the directives that `src/render.rs` lists.
- `assets/` is copied into `out/`, scripts without their comments (`src/main.rs`):
  - `wye.avif` is the [engraving](#the-engraving) beside the words.
  - `turn.js` draws it again with WebGL 2, as a solid. As the reader scrolls, the fitting turns once around. Below 62rem, where it stands above the words and scrolls away with them, it turns about a fifth of the way. A hand can turn it too. Without WebGL 2 or scripts it stays a picture, and with reduced motion the scroll leaves it alone.
  - `icon-dither.svg` is the mark, a Y in one-bit dither with one amber arm. Its PNG copies are Chromium screenshots of it, 32 px on transparency and 180 px on the tile's colour for iOS. The page links the 32 px one last, because browsers take the last icon link they can draw and Safari 26 and later did not show the SVG. Browsers keep an icon long after it changes, so a changed one needs a new address, which is what `?v=2` on the PNG links is.
  - `fonts/` has [Libre Franklin](https://github.com/googlefonts/Libre-Franklin), under the SIL Open Font License, [subset](#font).
- `share/card.html` is the source of `assets/share.jpg`, the image a link preview shows. GitHub's own preview of the repository needs it uploaded by hand, in the repository's settings. To redraw it, serve `site/`, take a 1280 by 640 screenshot of `share/card.html` in any Chromium, and save it with `magick card.png -strip -sampling-factor 4:4:4 -quality 84 assets/share.jpg`.
- `src/` is the generator. It renders `pages/` into `out/`, copies `assets/`, and checks the result.
- `check.sh` runs `cargo fmt --check`, clippy, the tests, the build, and the page budget.

Build it and look at it:

```bash
site/check.sh
python3 -m http.server --directory site/out 8000   # then open http://localhost:8000
```

## Where the facts come from

`README.md` gives the page its opening, the config, and the benchmark table. The other sentences are written for the page. Where one repeats a fact, `{{check FILE|PHRASE}}` above it names the words it relies on, and the build fails once that file no longer has them. Then the sentence has to be read again, not only the check.

The record and the report are real, from one usage log of Claude Code through Wye, October 30 to December 27, 2026: 19,934 requests. The record's ids and its time are cut. The 102 requests are the `main` ones that came more than an hour after the last `main` one of their session and read nothing from the cache; they wrote 52,295,528 of the 141,326,484 tokens written to it. Counted from the last request of any kind they are 63, because Claude Code often sends a small one of its own just before. Two checks fail the build when the record's format or the report's columns change, and then both are taken again.

Some sentences have no check: the 2 ms for a megabyte ([benchmarks.md](../docs/benchmarks.md#current-harness-and-baseline)), Remote Control ([Claude Code's docs](https://code.claude.com/docs/en/remote-control#requirements)), and the lines under News, written by hand at a release (0.2.0's sleep is in [architecture.md](../docs/architecture.md#upstream-connections)). Read them again when their source changes.

The build also fails when a source is missing, when a local link, anchor, or fragment does not resolve, when a link into the repository names a file it does not have, or when a page or a script would load anything from another origin.

## The engraving

It is Fig. 407, Double Y Branches, on page 102 of the [illustrated catalogue of the Walworth Manufacturing Company](https://archive.org/details/illustratedcatal00walw), printed in Boston in 1878, in the public domain, and scanned by the Internet Archive from Boston College Libraries' copy. Plumbers call the fitting a double wye.

`wye.avif` is the 650 by 760 pixels at (1333, 655) of the archive's scan (`illustratedcatal00walw_0106.jp2`), with the tone of the paper divided out and all but the figure cleared. It is enlarged twice, its greys are stretched to run from 12% to 84% of the scan's, and it is saved with `avifenc -y 400 -s 3 -q 50`. Lower quality blurs the finest lines of the upper branch.

The print shows one side of the fitting. `turn.js` has its three pipes as a solid, measured on the scan, and a point on the solid takes its ink from where the engraver drew that part of that pipe. Turned as it was printed, it is the print itself. The other sides are made up from the same lines, and the open mouths are drawn by the script. Its comments say how. Another picture needs `WIDTH` and `HEIGHT` changed and the pipes measured again.

## Font

Libre Franklin is cut to weights 400 to 800, then to the characters the page may use:

```bash
fonttools varLib.instancer FONT.ttf wght=400:800
pyftsubset FONT.ttf --flavor=woff2 --layout-features=kern,liga,tnum,lnum \
  --unicodes=U+20-7E,A0,B5,D7,2013,2014,2018,2019,201C,201D,2026
```

A character outside that list falls back to the next font for that character alone. `site.css` sizes Arial to Libre Franklin's measure, so few lines break anew when the font arrives. Code is in the reader's own monospace font.

## Checks and deploys

The site is its own Cargo workspace, so its dependencies stay out of the gateway's lockfile and a site change never runs the gateway's commit gate. The pre-commit hook runs `site/check.sh` instead, for a commit that changes more of the site than its Markdown and for one that changes a file the hook lists as read by the site. `.github/workflows/site.yml` runs the same check on pull requests and deploys `site/out` to GitHub Pages from `main` ([development.md](../docs/development.md#continuous-integration)).

## Open findings

Known and not fixed, with why:

- `src/check.rs` reads double-quoted `href` and `src`, `url(…)` in a page's `<style>`, and the calls in a script that load a URL (`fetch(…)`, `import(…)`, workers, sockets). A single-quoted or unquoted attribute, `srcset`, `ping`, `@import`, a stylesheet of its own, a static `import`, `img.src`, or an `XMLHttpRequest` would pass. The site has none.
