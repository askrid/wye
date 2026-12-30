// Starts the worker that draws the pipes (pipes.js) and tells it what it cannot
// see from there: how large the canvas is, how far down the page the reader is,
// where the mouse is, and whether the page is dark.
const canvas = document.querySelector("canvas");
const still = matchMedia("(prefers-reduced-motion: reduce)");
const dark = matchMedia("(prefers-color-scheme: dark)");
let worker;
let mouse;

function tell(stage) {
  const { left, top, width, height } = canvas.getBoundingClientRect();
  if (!width && !stage) return;
  const stays = getComputedStyle(canvas).position === "fixed";
  // All is clear at the end of the page. Where the picture scrolls away with
  // the words, it is clear while the wye is still in view.
  const { scrollHeight, clientHeight } = document.documentElement;
  const way = stays ? scrollHeight - clientHeight - 1 : top + scrollY + 0.35 * height;
  worker.postMessage({
    canvas: stage,
    width,
    height,
    scale: Math.min(devicePixelRatio, 2),
    stays,
    wanted: still.matches ? 0 : Math.min(Math.max(scrollY / Math.max(way, 1), 0), 1),
    mouse: mouse && !still.matches && [mouse.clientX - left - width / 2, top + height / 2 - mouse.clientY],
    still: still.matches,
    paper: dark.matches ? 0 : 1,
  }, stage && [stage]);
}

if (canvas.transferControlToOffscreen) {
  worker = new Worker(URL.createObjectURL(new Blob([document.getElementById("pipes").text])));
  // The words stand without the pipes.
  worker.onmessage = worker.onerror = () => canvas.remove();
  tell(canvas.transferControlToOffscreen());
  new ResizeObserver(() => tell()).observe(canvas);
  dark.addEventListener("change", () => tell());
  addEventListener("scroll", () => tell(), { passive: true });
  addEventListener("pointermove", (event) => {
    if (event.pointerType !== "mouse") return;
    mouse = event;
    tell();
  }, { passive: true });
  document.documentElement.addEventListener("pointerleave", () => {
    mouse = null;
    tell();
  });
} else {
  canvas.remove();
}
