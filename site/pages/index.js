// The threads beside the words. Syrup that runs from a spoon onto a moving belt
// folds into coils, then into loops and waves, and lies straight once the belt
// is as fast as the syrup. Here the page is the belt. It runs faster the
// further down the reader is, and at the end the four threads are the walls of
// a wye. On a phone they are laid once, beside the name.
//
// The canvas lies on the page and scrolls with the words. A frame moves it back
// into the window and draws what is there. With reduced motion the threads are
// finished from the start. Without scripts or WebGL 2, and on paper, there are
// only the words.
//
// All lengths are in radii of a coil.

// From one point of a thread to the next.
const STEP = 0.12;
// A thread is drawn in parts of so many points, too short to cross themselves,
// and around each point as a curve of so many straight lines.
const PART = 12;
const LINES = 4;
// Half the width of a thread, and with the rim of paper around it.
const INK = 0.2;
const RIM = 0.304;
// How long the threads take to run in when the page opens, in milliseconds.
const OPENING = 2400;

const clamp = (x) => Math.min(Math.max(x, 0), 1);
const ease = (x) => clamp(x) ** 2 * (3 - 2 * clamp(x));
const mix = (a, b, part) => a + (b - a) * part;
const between = (a, b, part) => a.map((x, i) => mix(x, b[i], part));

// How much a thread bends, from Brun, Audoly, Ribe, Eaves and Lister, "Liquid
// ropes", Physical Review Letters 114, 174501 (2015). It depends only on where
// the thread lands, seen from the spot under the spoon, and on which way it runs
// there: along the line from that spot, or across it.
function bend(x, y, way) {
  const far = Math.hypot(x, y) || 1;
  const along = (x * Math.sin(way) + y * Math.cos(way)) / far;
  const across = (y * Math.sin(way) - x * Math.cos(way)) / far;
  return Math.sqrt(far) * (1 + 0.715 ** 2 * along / (1 - 0.715 * along) * far) * across;
}

// The points of one thread in the order they are laid: across, down, where the
// belt is by then, and whether the thread still folds. It lands around the
// first of the corners, and from there on it is a wall of the wye.
function* lay(corners, way) {
  const [[middle, foot]] = corners;
  const round = 0.7;
  // It begins above the page, and the belt carries away what is laid.
  let belt = -2;
  let [x, y] = [Math.sin(way), Math.cos(way)];
  let end;
  way += 1.7;
  while (belt < foot - round) {
    const speed = mix(0.24, 1.05, clamp(belt / foot) ** 1.5);
    const half = STEP / 2;
    const then = way + bend(x, y, way) * half;
    way += bend(x + Math.sin(way) * half, y + (Math.cos(way) + speed) * half, then) * STEP;
    x += Math.sin(then) * STEP;
    y += (Math.cos(then) + speed) * STEP;
    belt += speed * STEP;
    // The last folds shrink, so that the thread leads into the wall.
    const size = ease((foot - round - belt) / 6);
    end = [middle + size * x, belt - size * y];
    yield [...end, belt, true];
  }

  // From a to b, bent towards c.
  function* run(a, b, c = between(a, b, 0.5)) {
    const steps = Math.ceil(Math.hypot(b[0] - a[0], b[1] - a[1]) / STEP);
    for (let k = 1; k <= steps; k++) {
      const [x, y] = between(between(a, c, k / steps), between(c, b, k / steps), k / steps);
      yield [x, y, belt = Math.max(belt + 0.01, y), false];
    }
  }
  // Each corner is rounded from as far before it as behind it.
  const beside = (corner, to) => between(corner, to, round / Math.hypot(to[0] - corner[0], to[1] - corner[1]));
  for (const [i, next] of corners.slice(1).entries()) {
    const before = beside(corners[i], end);
    if (i) yield* run(end, before);
    end = beside(corners[i], next);
    yield* run(before, end, corners[i]);
  }
  yield* run(end, corners.at(-1));
  // It never gets this far. The round end of the thread is drawn on the way.
  for (const far of [2, 3]) yield [...between(end, corners.at(-1), far), Infinity, false];
}

// The four threads. The pipe of the wye ends at the floor, and its two arms
// leave it at the joint, at 45 degrees. Both are twice HALF wide.
function threads(joint, floor) {
  const half = 1.05;
  const slant = 2 * Math.SQRT2 * half;
  const inner = 1.72 * half;
  const outer = inner + slant;
  // The walls between the arms meet above the joint.
  const crotch = joint + half - slant;
  const outside = [[outer, joint + half - outer], [half, joint], [half, floor], [0, floor]];
  const inside = [[inner, crotch - inner], [0, crotch]];
  // Each begins a quarter of a turn after the one before, and none of them folds
  // like another.
  return [[-1, outside], [-1, inside], [1, inside], [1, outside]]
    .map(([sign, wall], i) => ({ rest: lay(wall.map(([x, y]) => [sign * x, y]), 1.57 * i), points: [], at: 0 }));
}

// Lays the threads up to this place of the belt and gives the points of what is
// new, thread by thread and part by part: where a point is, how long the thread
// is by then, and the number of the thread plus half its width. A part that
// still folds is there twice, first with its rim, which hides what it crosses.
// The rim is a point ahead of the ink, or specks of it would show between two
// parts.
function pour(all, to) {
  const data = [];
  for (const [k, { rest, points }] of all.entries()) {
    const start = Math.max(points.length - 3, 0);
    while (!(points.at(-2)?.[3] > to)) {
      const [x, y, belt, folds] = rest.next().value;
      const [a, b, long] = points.at(-1) ?? [x, y, 0];
      points.push([x, y, long + Math.hypot(x - a, y - b), belt, folds]);
    }
    for (let from = start; from < points.length - 3; from += PART) {
      const past = Math.min(from + PART + 2, points.length - 1);
      const strip = (ahead, wide) => {
        for (const [x, y, long] of points.slice(from + ahead, past + ahead)) data.push(x, y, long, k + wide);
      };
      if (points[from + 1][4]) strip(1, RIM);
      strip(0, INK);
    }
  }
  return new Float32Array(data);
}

// Where a thread ends that is laid up to this place of the belt, and how long it
// is.
function tip(thread, belt) {
  const { points } = thread;
  while (points[thread.at + 1][3] <= belt) thread.at++;
  while (thread.at && points[thread.at][3] > belt) thread.at--;
  const [a, b] = points.slice(thread.at);
  return between(a, b, clamp((belt - a[3]) / (b[3] - a[3]))).slice(0, 3);
}

// Draws a thread past one of its points, b, as a curve that begins halfway from
// the point before it and ends halfway to the next one. To either side the ink
// ends softly within a pixel. Past the end of its thread there is only what
// makes the end round, and between two strips there is nothing.
//
// A thread gives way to the mouse, but less right under it, or it would jump as
// the mouse crosses it, and never as far as the edge of the canvas.
//
// page: from radii to the canvas, across and down, where on the page the canvas
// begins, and the size of a pixel. hand: the mouse, and how far it pushes. ends:
// where each of the threads ends, and how long it is.
const VERTEX = `#version 300 es
layout(location = 0) in vec4 a;
layout(location = 1) in vec4 b;
layout(location = 2) in vec4 c;
uniform vec4 page;
uniform vec3 hand, ends[4];
out vec4 at;
flat out vec3 end;
vec2 push(vec2 at) {
  vec2 away = at - hand.xy;
  float far = length(vec3(away, .3));
  away *= pow(max(1. - far / 2.7, 0.), 2.) * hand.z / far;
  float room = 1. / page.x - ${INK} - at.x * sign(away.x);
  away.x /= length(vec2(1, away.x / room / .8));
  return at + away;
}
void main() {
  end = ends[int(a.w)];
  float wide = fract(a.w);
  float edge = float(gl_VertexID % 2 * 2 - 1) * (wide + page.w);
  float part = a.w == c.w && a.z < c.z ? float(gl_VertexID / 2) / ${LINES}. : 0.;
  float left = 1. - part;
  vec3 here = (left * left * a + (1. + 2. * left * part) * b + part * part * c).xyz / 2.;
  vec2 way = .1 * (left * (b - a) + part * (c - b)).xy;
  way = normalize(push(here.xy + way) - push(here.xy - way));
  at = vec4(push(here.xy) + vec2(-way.y, way.x) * edge, edge, here.z - end.z);
  end = vec3(push(end.xy), wide);
  gl_Position = vec4(at.x * page.x, 1. - (at.y - page.z) * page.y, 0, 1);
}`;
const FRAGMENT = `#version 300 es
precision highp float;
uniform vec4 page;
uniform vec3 ink, paper;
in vec4 at;
flat in vec3 end;
out vec4 color;
void main() {
  bool rim = end.z > .25;
  float far = at.w < 0. ? abs(at.z) : rim ? length(at.zw) : distance(at.xy, end.xy);
  color = vec4(rim ? paper : ink, (end.z - far) / page.w + .5);
}`;

// Returns what sets a value of the shaders. Asking for the first one waits for
// the graphics card to be done with them.
function prepare(gl) {
  const program = gl.createProgram();
  for (const [kind, text] of [[gl.VERTEX_SHADER, VERTEX], [gl.FRAGMENT_SHADER, FRAGMENT]]) {
    const shader = gl.createShader(kind);
    gl.shaderSource(shader, text);
    gl.compileShader(shader);
    gl.attachShader(program, shader);
  }
  gl.linkProgram(program);
  gl.enable(gl.BLEND);
  gl.blendFunc(gl.SRC_ALPHA, gl.ONE_MINUS_SRC_ALPHA);
  gl.bindBuffer(gl.ARRAY_BUFFER, gl.createBuffer());
  for (const i of [0, 1, 2]) {
    gl.enableVertexAttribArray(i);
    gl.vertexAttribDivisor(i, 1);
  }
  const places = {};
  return (name, ...values) => {
    if (!places.page) gl.useProgram(program);
    places[name] ??= gl.getUniformLocation(program, name);
    gl[`uniform${values.length}f`](places[name], ...values);
  };
}

function start() {
  const box = document.querySelector(".threads");
  const canvas = box.firstElementChild;
  const gl = canvas.getContext("webgl2", { alpha: false, antialias: false, depth: false });
  if (!gl) {
    box.remove();
    return;
  }

  const still = matchMedia("(prefers-reduced-motion: reduce)");
  let set = prepare(gl);
  let laid = {};
  let drawn;
  let asked = 0;
  let began;
  let last;
  // Where the mouse is in the window, in pixels. The threads give way to it a
  // little late: here is where they have it, and how far they have given way,
  // 0 to 1.
  let mouse;
  let hand = [0, 0];
  let pushed = 0;

  const ask = () => { asked ||= requestAnimationFrame(frame); };

  function frame(now) {
    asked = 0;
    began ??= now;
    const ms = Math.min(now - (last ?? now), 50);
    last = now;
    const { clientWidth: width, clientHeight: tall } = canvas;
    if (!width) return;
    // The canvas is a fifth higher than the window, and the belt is the page. On
    // a phone the box, which has the threads as a whole, is both.
    const height = Math.round(tall / 1.2);
    const length = box.clientHeight - height;
    // The coils need a size even where the window has next to none, or a thread
    // would never get to the foot of the page.
    const radius = 0.068 * Math.max(Math.min(width, height), 160);
    const key = [width, height, length].join();
    if (laid.key !== key) {
      const floor = (length + 0.84 * height) / radius;
      laid = { key, all: threads(floor - 0.28 * height / radius, floor), stretches: [], to: 0, size: 0 };
      // Room for the threads if they were coils down to the floor.
      gl.bufferData(gl.ARRAY_BUFFER, Math.ceil((floor + 20) / 0.24 / STEP) * 4 * 2.5 * 16, gl.STATIC_DRAW);
    }

    // How far down the belt is, and to where the threads are laid by now. The
    // spoons stand near the foot of the window. In the last bit of the page the
    // two outer threads close the pipe.
    const down = Math.min(Math.max(scrollY, 0), length);
    const poured = still.matches ? 1 : (now - began) / OPENING;
    const end = (still.matches ? down + 1.5 * height : down + 0.84 * height * ease(poured) + 30 * clamp((down - length) / 60 + 1)) / radius;

    // The mouse.
    const wanted = mouse && !still.matches ? 1 : 0;
    const goal = mouse && [mouse[0] / radius, (mouse[1] + scrollY) / radius];
    if (mouse) hand = pushed ? between(hand, goal, 1 - Math.exp(-ms / 96)) : goal;
    const late = mouse ? Math.hypot(hand[0] - goal[0], hand[1] - goal[1]) : 0;
    pushed = mix(pushed, wanted, 1 - Math.exp(-ms / 158));
    if (Math.abs(wanted - pushed) < 0.01) pushed = wanted;
    if (poured < 1 || pushed !== wanted || late > 0.005) ask();
    else last = null;

    const scale = Math.min(devicePixelRatio, 3);
    const { color, backgroundColor } = getComputedStyle(box);
    const state = [key, scale, color, backgroundColor, end, down, pushed && hand, pushed].join();
    if (drawn === state) return;
    drawn = state;

    // Scrolling moves the canvas along with the words until the next frame. So
    // it begins far above the window, and a fast scroll up still finds threads
    // there. Below their ends it has nothing to show.
    const top = Math.round((down - 0.26 * height) * scale) / scale;
    const [wide, high] = [width, tall].map((side) => Math.round(side * scale));
    if (canvas.width !== wide || canvas.height !== high) Object.assign(canvas, { width: wide, height: high });
    canvas.style.transform = `translateY(${top}px)`;

    while (laid.to < end + 0.5) {
      laid.to += 2;
      const data = pour(laid.all, laid.to);
      gl.bufferSubData(gl.ARRAY_BUFFER, 16 * laid.size, data);
      laid.stretches.push({ first: laid.size, past: laid.size += data.length / 4, to: laid.to });
    }
    // A loop lands up to 4 above and 2 below its place on the belt.
    const { first } = laid.stretches.find(({ to }) => to > top / radius - 2);
    const { past } = laid.stretches.find(({ to }) => to >= Math.min(end, (top + tall) / radius + 4) + 0.5);

    const [ink, paper] = [color, backgroundColor].map((tone) => tone.match(/[\d.]+/g).slice(0, 3).map((part) => part / 255));
    gl.viewport(0, 0, wide, high);
    gl.clearColor(...paper, 1);
    gl.clear(gl.COLOR_BUFFER_BIT);
    set("page", 2 * radius / width, 2 * radius / tall, top / radius, 1 / radius / scale);
    set("hand", ...hand, 1.2 * pushed);
    set("ink", ...ink);
    set("paper", ...paper);
    laid.all.forEach((thread, k) => set(`ends[${k}]`, ...tip(thread, end)));
    for (const i of [0, 1, 2]) gl.vertexAttribPointer(i, 4, gl.FLOAT, false, 16, 16 * (first + i));
    gl.drawArraysInstanced(gl.TRIANGLE_STRIP, 0, 2 * LINES + 2, past - first - 2);
  }

  const watch = new ResizeObserver(ask);
  watch.observe(box);
  watch.observe(canvas);
  matchMedia("(prefers-color-scheme: dark)").addEventListener("change", ask);
  addEventListener("scroll", ask, { passive: true });
  addEventListener("pointermove", (event) => {
    if (event.pointerType !== "mouse") return;
    const { left, width } = box.getBoundingClientRect();
    const was = mouse;
    mouse = event.clientX > left - 40 && [event.clientX - left - width / 2, event.clientY];
    if (mouse || was) ask();
  }, { passive: true });
  document.documentElement.addEventListener("pointerleave", () => {
    mouse = null;
    ask();
  });
  // A browser may take the drawing away, as phones do in the background, and
  // give it back later.
  canvas.addEventListener("webglcontextlost", (event) => event.preventDefault());
  canvas.addEventListener("webglcontextrestored", () => {
    set = prepare(gl);
    laid = {};
    drawn = null;
    ask();
  });
}

// The words come first.
requestAnimationFrame(() => setTimeout(start));
