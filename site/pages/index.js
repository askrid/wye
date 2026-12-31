// The threads beside the words. Syrup that runs from a spoon onto a moving belt
// folds into coils, then into loops and waves, and lies straight once the belt
// is as fast as the syrup. Here the page is the belt. It runs faster the
// further down the reader is, and at the end the four threads are the walls of
// a wye.
//
// The threads are worked out once for each size of the window, as strips of
// triangles. A frame only moves them, and none is drawn while nothing moves.
// With reduced motion the threads lie there finished and scroll with the
// words. Without WebGL 2 or scripts, and on paper, there are only the words.

// One step along a thread while it folds, in radii of a coil.
const STEP = 0.06;
// How much higher each thread lies than the one before, in steps.
const APART = 16;
// The end of a thread is a disc with this many corners.
const DISC = 24;
// How long the threads take to run in when the page opens, in milliseconds.
const OPENING = 2400;

const clamp = (x) => Math.min(Math.max(x, 0), 1);
const ease = (x) => clamp(x) ** 2 * (3 - 2 * clamp(x));
const mix = (a, b, part) => a + (b - a) * part;

// How a thread folds, from Brun, Audoly, Ribe, Eaves and Lister, "Liquid ropes",
// Physical Review Letters 114, 174501 (2015): where it lands and which way it
// runs there decide how it bends next. Given are how far from the spot under the
// spoon it lands, in radii of a coil, in which direction from there, which way
// it runs, and how fast the belt is next to the syrup. The answer is how the
// first three change along the thread.
function fold(far, side, way, speed) {
  const along = Math.cos(way - side);
  const across = Math.sin(way - side);
  const bend = Math.sqrt(Math.max(far, 0)) * (1 + 0.715 ** 2 * along / (1 - 0.715 * along) * far);
  return [along + speed * Math.cos(side), (across - speed * Math.sin(side)) / Math.max(far, 0.05), bend * across];
}

// The points of one thread in the order they are laid: across, down, where the
// belt is by then, and whether the thread still folds. It lands around the
// first of the corners, and from there on it is a wall of the wye.
function lay(corners, radius, side) {
  const [[middle, foot]] = corners;
  const round = 0.7 * radius;
  const points = [];
  let far = 1;
  let way = side + 1.7;
  for (let belt = -5; belt * radius < foot - round;) {
    const speed = mix(0.24, 1.05, clamp(belt * radius / foot) ** 1.5);
    const [a, b, c] = fold(far, side, way, speed);
    const [d, e, f] = fold(far + a * STEP / 2, side + b * STEP / 2, way + c * STEP / 2, speed);
    far = Math.max(far + d * STEP, 0.02);
    side += e * STEP;
    way += f * STEP;
    belt += speed * STEP;
    const down = belt * radius;
    // The last folds shrink, so that the thread leads into the wall.
    const size = radius * ease((foot - round - down) / (6 * radius));
    points.push([middle + far * Math.sin(side) * size, down - far * Math.cos(side) * size, down, true]);
  }

  // From a to b, bent towards c.
  const run = (a, b, c = a.map((x, i) => mix(x, b[i], 0.5))) => {
    const steps = Math.ceil(Math.hypot(b[0] - a[0], b[1] - a[1]) / (0.08 * radius));
    for (let k = 1; k <= steps; k++) {
      const [x, y] = [0, 1].map((i) => mix(mix(a[i], c[i], k / steps), mix(c[i], b[i], k / steps), k / steps));
      points.push([x, y, Math.max(points.at(-1)[2] + 0.01 * radius, y), false]);
    }
  };
  // Each corner is rounded from as far before it as behind it.
  const beside = (corner, to) => {
    const part = round / Math.hypot(to[0] - corner[0], to[1] - corner[1]);
    return corner.map((x, i) => mix(x, to[i], part));
  };
  let end = points.at(-1);
  corners.slice(1).forEach((next, i) => {
    const before = beside(corners[i], end);
    if (i) run(end, before);
    end = beside(corners[i], next);
    run(before, end, corners[i]);
  });
  run(end, corners.at(-1));

  // A thread that lands right under the spoon turns on the spot. The mean of a
  // few points takes the notch away.
  return points.map(([, , belt, folds], i) => {
    const wide = Math.min(i, points.length - 1 - i, 3);
    let [x, y] = [0, 0];
    for (let k = i - wide; k <= i + wide; k++) {
      x += points[k][0];
      y += points[k][1];
    }
    return [x / (2 * wide + 1), y / (2 * wide + 1), belt, folds];
  });
}

// The four threads for a window of this size and a belt of this length.
function threads(width, height, length) {
  // On paper the canvas has no size. The coils need one, or a thread would never
  // get to the foot of the page.
  const size = 0.92 * Math.max(Math.min(width, height), 160);
  const radius = 0.074 * size;
  // The pipe of the wye and its two arms, at 45 degrees, are twice this wide.
  // The walls between the arms meet above the joint.
  const half = 0.078 * size;
  const slant = 2 * Math.SQRT2 * half;
  const joint = length + 0.56 * height;
  const floor = length + 0.84 * height;
  const crotch = joint + half - slant;
  const inner = 1.72 * half;
  const outer = inner + slant;
  const outside = [[outer, joint + half - outer], [half, joint], [half, floor], [0, floor]];
  const inside = [[inner, crotch - inner], [0, crotch]];
  // Each begins a quarter of a turn after the one before, and none of them folds
  // like another.
  const all = [[-1, outside], [-1, inside], [1, inside], [1, outside]]
    .map(([sign, wall], i) => lay(wall.map(([x, y]) => [sign * x, y]), radius, 1.57 * i));

  // For the graphics card: the disc, then the strips. A point has its place and
  // its height, the way from there to the edge of the thread, and whether the
  // thread folds.
  const data = [];
  for (let k = 0; k < DISC; k++) {
    const turn = 2 * Math.PI * k / DISC;
    data.push(0, 0, 0, Math.cos(turn), Math.sin(turn), 1);
  }
  const starts = all.map((points, k) => {
    const start = data.length / 6;
    points.forEach(([x, y, , folds], i) => {
      const a = points[Math.max(i - 1, 0)];
      const b = points[Math.min(i + 1, points.length - 1)];
      const long = Math.hypot(b[0] - a[0], b[1] - a[1]);
      for (const sign of [1, -1]) {
        data.push(x, y, i + APART * k, sign * (a[1] - b[1]) / long, sign * (b[0] - a[0]) / long, +folds);
      }
    });
    return start;
  });
  const top = Math.max(...all.map((points) => points.length)) + 6 * APART;
  return { size, radius, all, starts, top, data: new Float32Array(data) };
}

// Where a thread ends that is laid up to this place of the belt.
function tip(points, end) {
  let i = 0;
  while (i < points.length - 1 && points[i + 1][2] <= end) i++;
  const [x, y, belt, folds] = points[i];
  const next = points[i + 1] ?? points[i];
  const part = clamp((end - belt) / (next[2] - belt || 1));
  return { i, x: mix(x, next[0], part), y: mix(y, next[1], part), folds };
}

// A point goes to where the page has it, out of the way of the mouse, and out
// to the edge of its thread. What was laid later lies on top.
//
// page: half the canvas, across and down, and the highest step. move: from the
// thread's place to the canvas. edge: half the width of a thread, its rim, and
// how much lower the rim lies. hand: the mouse, how far from it the threads
// give way, and by how much.
const VERTEX = `#version 300 es
layout(location = 0) in vec3 place;
layout(location = 1) in vec3 side;
uniform vec3 page, move, edge;
uniform vec4 hand;
void main() {
  vec3 at = place + move;
  vec2 off = at.xy - hand.xy;
  float far = length(off) + .001;
  at.xy += off / far * pow(max(1. - far / hand.z, 0.), 2.) * hand.w;
  at.xy += side.xy * (edge.x + edge.y * side.z);
  gl_Position = vec4(at.x / page.x, 1. - at.y / page.y, 1. - 2. * (at.z - edge.z) / page.z, 1);
}`;
const FRAGMENT = `#version 300 es
precision mediump float;
uniform vec3 tone;
out vec4 color;
void main() {
  color = vec4(tone, 1);
}`;

// Returns what sets a value of the shaders.
function prepare(gl) {
  const program = gl.createProgram();
  for (const [kind, text] of [[gl.VERTEX_SHADER, VERTEX], [gl.FRAGMENT_SHADER, FRAGMENT]]) {
    const shader = gl.createShader(kind);
    gl.shaderSource(shader, text);
    gl.compileShader(shader);
    gl.attachShader(program, shader);
  }
  gl.linkProgram(program);
  gl.useProgram(program);
  gl.enable(gl.DEPTH_TEST);
  gl.depthFunc(gl.LEQUAL);
  gl.bindBuffer(gl.ARRAY_BUFFER, gl.createBuffer());
  for (const i of [0, 1]) {
    gl.enableVertexAttribArray(i);
    gl.vertexAttribPointer(i, 3, gl.FLOAT, false, 24, 12 * i);
  }
  const places = {};
  return (name, ...values) => {
    places[name] ??= gl.getUniformLocation(program, name);
    gl[`uniform${values.length}f`](places[name], ...values);
  };
}

function start() {
  const canvas = document.querySelector("canvas");
  const gl = canvas.getContext("webgl2", { alpha: false });
  if (!gl) return canvas.remove();

  const still = matchMedia("(prefers-reduced-motion: reduce)");
  let set = prepare(gl);
  let laid = {};
  let asked = 0;
  let began;
  let last;
  // Where the mouse is, from the middle of the canvas's top. The threads give
  // way to it a little late: here is where they have it, and how far they have
  // given way, 0 to 1.
  let mouse;
  let hand = [0, 0];
  let pushed = 0;

  const ask = () => { asked ||= requestAnimationFrame(frame); };

  function frame(now) {
    asked = 0;
    began ??= now;
    const ms = Math.min(now - (last ?? now), 50);
    last = now;
    const { clientWidth: width, clientHeight: height, offsetTop } = canvas;
    const style = getComputedStyle(canvas);
    // Beside the words the belt ends with the page. Above them the picture
    // scrolls away, and the wye is there while it is still in view.
    const stays = style.position === "fixed";
    const { scrollHeight, clientHeight } = document.documentElement;
    const length = stays ? scrollHeight - clientHeight : offsetTop + 0.4 * height;
    if (!stays && scrollY > offsetTop + height) return;

    const scale = Math.min(devicePixelRatio, 2);
    const key = [width, height, length, scale].join();
    if (laid.key !== key) {
      Object.assign(canvas, { width: Math.round(width * scale), height: Math.round(height * scale) });
      const { data, ...figure } = threads(width, height, length);
      gl.bufferData(gl.ARRAY_BUFFER, data, gl.STATIC_DRAW);
      laid = { key, ...figure };
    }
    const { size, radius, all, starts, top } = laid;

    const wanted = mouse && !still.matches ? 1 : 0;
    if (mouse) hand = pushed ? hand.map((x, i) => mix(x, mouse[i], 1 - Math.exp(-ms / 96))) : mouse;
    pushed = mix(pushed, wanted, 1 - Math.exp(-ms / 158));
    const late = mouse ? Math.hypot(hand[0] - mouse[0], hand[1] - mouse[1]) : 0;
    if (Math.abs(wanted - pushed) < 0.01) pushed = wanted;

    // How far down the belt is, and to where the threads are laid by now. The
    // spoons stand near the foot of the window. In the last bit of the page the
    // two outer threads close the pipe.
    const down = still.matches && !stays ? length : Math.min(Math.max(scrollY, 0), length);
    const poured = still.matches ? 1 : (now - began) / OPENING;
    const end = still.matches ? Infinity : down + 0.84 * height * ease(poured) + 30 * clamp((down - length) / 60 + 1);
    const tips = all.map((points) => tip(points, end));

    const [ink, paper] = [style.color, style.backgroundColor]
      .map((color) => color.match(/[\d.]+/g).slice(0, 3).map((part) => part / 255));
    gl.viewport(0, 0, canvas.width, canvas.height);
    gl.clearColor(...paper, 1);
    gl.clear(gl.COLOR_BUFFER_BIT | gl.DEPTH_BUFFER_BIT);
    set("page", width / 2, height / 2, top);
    set("hand", ...hand, 0.2 * size, 0.09 * size * pushed);
    // A thread that crosses another has a rim of paper, which lies a few steps
    // lower than the thread and so leaves the thread's own way free.
    for (const [tone, rim, lower] of [[paper, 0.104 * radius, 13], [ink, 0, 0]]) {
      set("tone", ...tone);
      tips.forEach(({ i, x, y, folds }, k) => {
        set("edge", 0.2 * radius, rim, lower);
        set("move", 0, -down, 0);
        gl.drawArrays(gl.TRIANGLE_STRIP, starts[k], 2 * i + 2);
        if (!folds) set("edge", 0.2 * radius, 0, 0);
        set("move", x, y - down, i + APART * k);
        gl.drawArrays(gl.TRIANGLE_FAN, 0, DISC);
      });
    }
    if (poured < 1 || pushed !== wanted || late > 0.2) ask();
    else last = null;
  }

  new ResizeObserver(ask).observe(canvas);
  matchMedia("(prefers-color-scheme: dark)").addEventListener("change", ask);
  addEventListener("scroll", ask, { passive: true });
  addEventListener("pointermove", (event) => {
    if (event.pointerType !== "mouse") return;
    const { left, top, width } = canvas.getBoundingClientRect();
    const was = mouse;
    mouse = event.clientX > left - 40 && [event.clientX - left - width / 2, event.clientY - top];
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
    ask();
  });
}

// The words come first.
requestAnimationFrame(() => setTimeout(start));
