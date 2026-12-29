# Site

The Wye website is a landing page and a 404 page, built from the repository's own files and published to GitHub Pages.

- `pages/` holds the two pages, and what the build writes into them so that a visit loads no second file for it: `site.css`, minified, and the scripts, without their comments. `pipes.js` draws [the pipes](#the-pipes), and `index.js` starts it. The pages pull text from the repository with the directives that `src/render.rs` lists.
- `assets/` is copied into `out/`:
  - `icon-wye.svg` is the icon, the joint of a wye that runs off a black tile. `icon-wye-32.png` is made from it with `rsvg-convert -w 32 -h 32`. The page links the PNG last, because browsers take the last icon link they can draw and Safari 26 and later did not show an SVG. `icon-wye-180.png`, for iOS home screens, is larger and has more lines, drawn once with the shader of `pipes.js`. Browsers keep an icon long after it changes, so give a changed one a new name.
  - `fonts/` has [Libre Franklin](https://github.com/googlefonts/Libre-Franklin), under the SIL Open Font License, [subset](#font).
- `share/card.html` is the source of `assets/share.jpg`, the image a link preview shows. GitHub's own preview of the repository needs it uploaded by hand, in the repository's settings. To redraw it, serve `site/` and open `share/card.html` in any Chromium, in a window of 1280 by 640 at two pixels to the point. Take a screenshot and save it with `magick card.png -resize 50% -strip -sampling-factor 4:4:4 -quality 84 assets/share.jpg`.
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

## The pipes

There is no picture file. `pipes.js` builds the pipes as solids and draws the engraver's lines on them in a WebGL 2 shader, and its comments say how. The wye in the middle and the mouths of the other pipes are modelled on Fig. 407, Double Y Branches, on page 102 of the [illustrated catalogue of the Walworth Manufacturing Company](https://archive.org/details/illustratedcatal00walw), printed in Boston in 1878. Plumbers call the fitting a double wye.

As the reader scrolls, the 21 pipes around the wye draw back, the nearest first, until it stands alone at the end of the page. Below 62rem, where the picture is above the words and scrolls away with them, it is alone once about a third of the picture has left the window. The lamp follows the mouse. With reduced motion the whole tangle stays and nothing moves. Without WebGL 2 or scripts, and on paper, there are only the words.

Each route is a string in `ROUTES`, one letter for each step. A script grew them at random through a grid, so that no two share a cell, and this set was picked by eye. Nothing checks a route that is changed by hand, and two pipes in one cell run through each other.

The script runs in a worker, and the page only tells it the size of the canvas, how far the reader has scrolled, and where the mouse is. On a first visit the graphics driver compiles the shader, for 0.2 to 0.4 seconds, and whoever asks whether it is done waits for it. Chrome can say without waiting, Firefox and Safari cannot. When the page itself asked, it was blocked for 0.3 to 0.5 seconds before its first paint, and a phone's Lighthouse score was 71. A second visit finds the shader in a cache, so measure this with a number in the shader that is new each time.

A frame is drawn only while something moves. It takes about 13 ms on the built-in graphics of a 2019 MacBook Pro (Intel UHD 630) at 1744 by 2240 pixels, and a 60 Hz screen allows 16.7, so measure again after a change to the shader or the shapes.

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
