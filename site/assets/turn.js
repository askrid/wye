// The wye beside the words. Where it stays beside them, it turns once around
// as the reader goes down the page. Where it scrolls away above them, it
// turns part of that. A hand can turn it too.
//
// The picture is an old engraving and shows one side of the fitting. Its
// three pipes are modelled here, and a point on one of them takes its ink
// from where the engraver drew that part of that pipe: as far along it, and
// as far across it as the point now looks to be. Facing the reader as it was
// drawn, that is the engraving itself; turned, the same lines run along the
// pipe as it now lies.

// The picture. Lengths are thirds of a pixel of the scan it was cut from. Its
// middle is where the fitting turns.
const WIDTH = 1950;
const HEIGHT = 2280;
const AXIS = [WIDTH / 2, -HEIGHT / 2, 0];
const OUTLINE = 10.5;
const SIDES = 128;

// A collar or a rim: an arc that rises from radius foot to top between
// two places along the pipe, or its first part.
const collar = (from, to, foot, top, across, part = 1) =>
  [0, 0.12, 0.3, 0.5, 0.7, 0.88, 1]
    .filter((t) => t <= part)
    .map((t) => [from + (to - from) * t, foot + (top - foot) * Math.sin(Math.PI * t) ** 0.6, across, 0, 0]);

// Each pipe: the middle of its mouth, its direction on the page in degrees,
// how far it leans out of the page, the radii of its lip and its bore, and
// its rings from the far end to the mouth. A ring is its place along the
// pipe, its radius, its centre's place across the pipe, and how far it tips
// back in front and on top.
const PIPES = [
  {
    mouth: [1797, -1132, 0], degrees: 1.2, lean: 0.146, lip: 401, bore: 351,
    rings: [
      [-1622, 395, 4, 60, 25], [-1590, 395, 4, 56, 25], [-1574, 371, 9, 52, 22], [-1240, 371, 9, 0, 0], [-300, 371, 9, 0, 0],
      ...collar(-276, -196, 384, 409, -3), [-85, 385, -1, 0, 0], ...collar(-74, 12, 385, 397, -1, 0.9),
    ],
  },
  {
    mouth: [1684, -315, 88], degrees: 36.4, lean: 0.189, lip: 329, bore: 275,
    rings: [
      [-1440, 268, 31, 0, 0], [-1000, 268, 31, 0, 0], [-340, 266, 24, 0, 0],
      ...collar(-292, -182, 290, 319, 13), [-168, 306, 17, 0, 0], [-85, 306, 17, 0, 0], ...collar(-72, 12, 306, 326, 8, 0.9),
    ],
  },
  {
    mouth: [1688, -1956, 58], degrees: -32.8, lean: 0.172, lip: 310, bore: 266,
    rings: [
      [-1490, 262, 14, 0, 0], [-1000, 262, 14, 0, 0], [-344, 266, 9, 0, 0],
      ...collar(-298, -182, 284, 309, 0), [-85, 293, 0, 0, 0], ...collar(-72, 12, 293, 310, -7, 0.9),
    ],
  },
].map((pipe) => {
  const flat = Math.sqrt(1 - pipe.lean ** 2);
  const [c, s] = [Math.cos(pipe.degrees * Math.PI / 180), Math.sin(pipe.degrees * Math.PI / 180)];
  // Along the pipe, across it on the page, and out of its front.
  return { ...pipe, along: [flat * c, flat * s, pipe.lean], across: [-s, c, 0], front: [-pipe.lean * c, -pipe.lean * s, flat] };
});

// The far end of the main pipe is open too. It is not square to the pipe:
// it faces as its first ring does.
const INLET = (() => {
  const [main] = PIPES;
  const [, radius, , front, top] = main.rings[0];
  const facing = main.along.map((x, i) => -x - main.front[i] * front / radius - main.across[i] * top / radius);
  const length = Math.hypot(...facing);
  return { from: -1632, along: facing.map((x) => x / length), lip: 396, bore: 348 };
})();

// The rings a line's width further out. Drawn in black behind the pipes,
// they leave the outline showing.
const swell = (rings) => rings.map(([place, radius, ...rest], i) => {
  const normal = (a, b) => {
    const [x, y] = [b[0] - a[0], b[1] - a[1]];
    return [-y / Math.hypot(x, y), x / Math.hypot(x, y)];
  };
  const before = i ? normal(rings[i - 1], rings[i]) : [-1, 0];
  const after = i + 1 < rings.length ? normal(rings[i], rings[i + 1]) : [1, 0];
  const [x, y] = [before[0] + after[0], before[1] + after[1]];
  const by = OUTLINE * 2 / Math.max(x * x + y * y, 1);
  return [place + x * by, radius + y * by, ...rest];
});

// The light of the engraving at a point of it, from its top left. by is where
// on it that point lies from p, which runs on smoothly where by jumps.
const PRINT = `uniform sampler2D engraving;
float print(vec2 p, vec2 by) {
  vec2 whole = vec2(${WIDTH}., ${HEIGHT}.);
  return textureGrad(engraving, (p + by)/whole, dFdx(p)*.66/whole, dFdy(p)*.66/whole).r;
}`;

const PIPE_VERTEX = `#version 300 es
precision highp float;
// A band between two rings of a pipe, drawn as a strip that goes round it.
in vec3 from, to;
in vec2 fromTip, toTip;
in float which;
uniform vec3 mouth[3], along[3], across[3], front[3], axis;
uniform vec2 turn;
out vec3 facing, point;
out vec3 at;
out vec2 tip;
flat out int pipe;
vec3 turned(vec3 p) { return vec3(p.x*turn.x + p.z*turn.y, p.y, p.z*turn.x - p.x*turn.y); }
void main() {
  pipe = int(which);
  bool end = gl_VertexID % 2 == 1;
  at = end ? to : from;
  tip = end ? toTip : fromTip;
  float angle = float(gl_VertexID/2)*${2 * Math.PI / SIDES};
  vec2 round = vec2(cos(angle), sin(angle));
  vec3 outward = round.y*across[pipe] + round.x*front[pipe];
  vec3 p = mouth[pipe] + along[pipe]*(at.x - dot(tip, round)) + across[pipe]*at.z + outward*at.y;
  point = turned(p - axis);
  facing = turned(outward);
  gl_Position = vec4(point.xy/vec2(${WIDTH / 2}., ${HEIGHT / 2}.), -point.z/3000., 1.);
}`;

const PIPE_FRAGMENT = `#version 300 es
precision highp float;
in vec3 facing, point;
in vec3 at;
in vec2 tip;
flat in int pipe;
uniform vec3 mouth[3], along[3], across[3], front[3];
// The same after the turn.
uniform vec3 mouthNow[3], alongNow[3], acrossNow[3];
uniform float outline, pixel, turning;
out vec4 color;
${PRINT}

// Where the pipes meet, the print shows one and hides the other. The hidden
// part of a pipe takes the lines beside it, mirrored at the seam: on the
// main pipe two ovals, on a branch a curve, both measured on the print.
float seen(float s, float v) {
  if (pipe == 0) {
    float e = v > 0. ? (v - .52)/.45 : (-v - .58)/.36;
    if (e <= 0.) return s;
    float middle = v > 0. ? -855. : -905.;
    float left = middle - (v > 0. ? 385. : 340.)*sqrt(e) - 22., right = middle + (v > 0. ? 600. : 700.)*sqrt(e) + 14.;
    if (s < left || s > right) return s;
    float width = left + 1540., t = mod(s - left, 2.*width);
    return left - min(t, 2.*width - t);
  }
  float seam = 26. + (pipe == 1 ? -893. + v*(-640. + v*(-20. + v*330.)) : -1010. + v*(560. + v*(110. - v*60.)));
  if (s > seam) return s;
  float width = max(-345. - seam, 60.), t = mod(seam - s, 2.*width);
  return seam + min(t, 2.*width - t);
}

// 1 on the line where this surface meets another pipe. It comes in as the
// solid turns, since the print has that line already.
float crease(int other, float radius, float offset) {
  vec3 p = point - mouthNow[other];
  float s = dot(p, alongNow[other]);
  if (s < -1430. || s > -262.) return 0.;
  float d = length(p - s*alongNow[other] - offset*acrossNow[other]) - radius;
  return smoothstep(.7, -.7, abs(d)/max(fwidth(d), 1e-4) - 3.4*turning/pixel + .7*(1. - turning));
}

void main() {
  color = vec4(0., 0., 0., 1.);
  if (outline > .5) return;
  vec2 way = normalize(alongNow[pipe].xy);
  if (way.x < 0.) way = -way;
  // How far across the pipe this looks to be, -1 to 1, kept off the edge,
  // where the print's own outline wavers.
  float v = clamp(dot(normalize(facing).xy, vec2(-way.y, way.x)), -1., 1.), h = sqrt(1. - v*v);
  v *= 1. - (at.x > -300. ? .055 : .022)*smoothstep(.8, 1., abs(v));
  vec3 p = mouth[pipe] + along[pipe]*(at.x - tip.x*h - tip.y*v) + across[pipe]*(at.z + at.y*v) + front[pipe]*at.y*h;
  float light = print(vec2(p.x, -p.y), (seen(at.x, v) - at.x)*along[pipe].xy*vec2(1., -1.));
  float line = pipe == 0 ? max(crease(1, 268., 28.), crease(2, 264., 12.)) : crease(0, 371., 9.);
  color.rgb = vec3(light*(1. - line));
}`;

// The print shows each mouth nearly edge on. It opens as that print,
// stretched, and what is drawn here takes over as the print runs out.
const MOUTH_VERTEX = `#version 300 es
uniform vec4 box;
uniform vec2 way;
out vec2 point;
void main() {
  point = (vec2(gl_VertexID % 2, gl_VertexID/2)*2. - 1.)*box.zw;
  vec2 there = box.xy + way*point.x + vec2(-way.y, way.x)*point.y;
  gl_Position = vec4(there/vec2(${WIDTH / 2}., ${HEIGHT / 2}.), 0., 1.);
}`;

const MOUTH_FRAGMENT = `#version 300 es
precision highp float;
in vec2 point;
// The mouth on the print: its middle and which way it faces there.
uniform vec2 printed, wayPrinted;
uniform float squarePrinted;
// The radii of the lip and the bore, and how squarely the mouth faces us.
uniform vec3 size;
uniform vec2 way;
// Where the other end of a straight pipe lies from this one, as seen.
uniform vec2 far;
uniform float pixel;
out vec4 color;
${PRINT}
float hash(vec2 p) { return fract(sin(dot(p, vec2(12.99, 78.23)))*43758.55); }
float noise(vec2 p) {
  vec2 i = floor(p), f = smoothstep(0., 1., p - i);
  return mix(mix(hash(i), hash(i + vec2(1., 0.)), f.x), mix(hash(i + vec2(0., 1.)), hash(i + 1.), f.x), f.y);
}
// The distance to an ellipse, near enough for a line.
float oval(vec2 p, vec2 radii) {
  vec2 q = p/radii;
  float l = length(q);
  return (l - 1.)*l/max(length(q/radii), 1e-6);
}
float inside(float d) { return smoothstep(.5, -.5, d/pixel); }
void main() {
  float lip = size.x, bore = size.y, square = size.z, depth = sqrt(1. - square*square);
  vec2 hole = vec2(max(bore*square - 13.*depth, .5), bore);
  // As in the print, a line is heavier low and on the right, and its edge
  // wavers.
  vec2 low = vec2(way.x - way.y, -way.x - way.y)*3.;
  float waver = 4.*noise(vec2(point.x/square, point.y)/46.) - 2.;
  // A few turns of thread catch the light inside.
  float thread = 0., reach = 1. - abs(point.y)/bore;
  for (float k = 1.; k < 6.; k++) {
    float width = (4.6 - .62*k)*smoothstep(.02 + .06*k, .5 + .06*k, reach)*smoothstep(.2, .5, square);
    float line = smoothstep(.6, -.6, (abs(oval(point + vec2((5. + 13.*k)*depth, 0.), hole)) - width)/pixel);
    thread = max(thread, line*step(.15, width/pixel)*step(0., point.x + 13.*k*depth));
  }
  float black = inside(oval(point, hole) + waver);
  // The page shows through while the two ends line up. The far one looks
  // smaller, and a line keeps the rim of this one.
  float through = inside(max(oval(point - far, vec2(square, 1.)*bore*.84), oval(point, hole) + 7.) + waver);
  float drawn = inside(oval(point + low, vec2(lip*square - 1., lip - 1.)) + waver)*(1. - black) + black*max(thread, through);
  float open = squarePrinted > 0. ? smoothstep(1.4, 3.4, square/squarePrinted) : 1.;
  vec2 p = printed + wayPrinted*point.x*squarePrinted/square + vec2(-wayPrinted.y, wayPrinted.x)*point.y;
  float light = open < 1. ? mix(print(vec2(p.x, -p.y), vec2(0.)), drawn, open) : drawn;
  color = vec4(vec3(light), 1.)*inside(oval(point, vec2(lip*square + 9.5, lip + 9.)) + .5*waver);
}`;

// Draws the wye on canvas, turned to an angle. Null where WebGL 2 is missing
// or fails.
function drawing(canvas, engraving) {
  const gl = canvas.getContext("webgl2", { alpha: false });
  if (!gl) return null;
  const program = (vertex, fragment) => {
    const p = gl.createProgram();
    for (const [type, source] of [[gl.VERTEX_SHADER, vertex], [gl.FRAGMENT_SHADER, fragment]]) {
      const shader = gl.createShader(type);
      gl.shaderSource(shader, source);
      gl.compileShader(shader);
      gl.attachShader(p, shader);
    }
    gl.linkProgram(p);
    return p;
  };
  const pipes = program(PIPE_VERTEX, PIPE_FRAGMENT);
  const mouths = program(MOUTH_VERTEX, MOUTH_FRAGMENT);
  const pipe = (name) => gl.getUniformLocation(pipes, name);
  const mouth = (name) => gl.getUniformLocation(mouths, name);

  // The bands of all three pipes, from each one's list of rings.
  const tubes = (rings) => {
    const bands = rings.flatMap((list, k) => list.slice(1).map((ring, i) => [...list[i], ...ring, k]));
    const array = gl.createVertexArray();
    gl.bindVertexArray(array);
    gl.bindBuffer(gl.ARRAY_BUFFER, gl.createBuffer());
    gl.bufferData(gl.ARRAY_BUFFER, new Float32Array(bands.flat()), gl.STATIC_DRAW);
    let offset = 0;
    for (const [name, size] of [["from", 3], ["fromTip", 2], ["to", 3], ["toTip", 2], ["which", 1]]) {
      const place = gl.getAttribLocation(pipes, name);
      gl.enableVertexAttribArray(place);
      gl.vertexAttribPointer(place, size, gl.FLOAT, false, 44, offset);
      gl.vertexAttribDivisor(place, 1);
      offset += 4 * size;
    }
    return () => {
      gl.bindVertexArray(array);
      gl.drawArraysInstanced(gl.TRIANGLE_STRIP, 0, 2 * SIDES + 2, bands.length);
    };
  };
  // The middle of a pipe's end, where the outline is a disc.
  const middle = ([place, , across]) => [place, 0, across, 0, 0];
  const surface = tubes(PIPES.map(({ rings }) => rings));
  const outline = tubes(PIPES.map(({ rings }) => {
    const out = swell(rings);
    return [middle(out[0]), ...out, middle(out.at(-1))];
  }));

  gl.bindTexture(gl.TEXTURE_2D, gl.createTexture());
  gl.texImage2D(gl.TEXTURE_2D, 0, gl.R8, gl.RED, gl.UNSIGNED_BYTE, engraving);
  gl.generateMipmap(gl.TEXTURE_2D);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR_MIPMAP_LINEAR);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
  const sharper = gl.getExtension("EXT_texture_filter_anisotropic");
  if (sharper) gl.texParameteri(gl.TEXTURE_2D, sharper.TEXTURE_MAX_ANISOTROPY_EXT, 4);

  gl.useProgram(pipes);
  for (const name of ["mouth", "along", "across", "front"]) gl.uniform3fv(pipe(name), PIPES.flatMap((p) => p[name]));
  gl.uniform3fv(pipe("axis"), AXIS);
  gl.clearColor(1, 1, 1, 1);
  gl.cullFace(gl.FRONT);
  gl.blendFunc(gl.ONE, gl.ONE_MINUS_SRC_ALPHA);
  // The context may be lost by now, a shader refused, or the picture too big.
  if ([pipes, mouths].some((p) => !gl.getProgramParameter(p, gl.LINK_STATUS)) || gl.getError()) return null;

  return (angle) => {
    const [c, s] = [Math.cos(angle), Math.sin(angle)];
    const turned = ([x, y, z]) => [x * c + z * s, y, z * c - x * s];
    const place = (p, from) => turned(p.mouth.map((x, i) => x + p.along[i] * from - AXIS[i]));
    // What is drawn is no sharper than the engraving.
    const pixel = Math.max(WIDTH / canvas.width, 3);
    gl.viewport(0, 0, canvas.width, canvas.height);
    gl.clear(gl.COLOR_BUFFER_BIT | gl.DEPTH_BUFFER_BIT);

    gl.useProgram(pipes);
    gl.enable(gl.DEPTH_TEST);
    gl.uniform2f(pipe("turn"), c, s);
    gl.uniform1f(pipe("pixel"), pixel);
    gl.uniform1f(pipe("turning"), Math.min(Math.abs(s) * 4, 1));
    gl.uniform3fv(pipe("mouthNow"), PIPES.flatMap((p) => place(p, 0)));
    gl.uniform3fv(pipe("alongNow"), PIPES.flatMap((p) => turned(p.along)));
    gl.uniform3fv(pipe("acrossNow"), PIPES.flatMap((p) => turned(p.across)));
    gl.uniform1f(pipe("outline"), 0);
    surface();
    gl.enable(gl.CULL_FACE);
    gl.uniform1f(pipe("outline"), 1);
    outline();
    gl.disable(gl.CULL_FACE);
    gl.disable(gl.DEPTH_TEST);

    gl.useProgram(mouths);
    gl.bindVertexArray(null);
    gl.enable(gl.BLEND);
    gl.uniform1f(mouth("pixel"), pixel);
    // The inlet, then the outlets from the furthest to the nearest. Only the
    // main pipe runs straight through.
    const outlets = PIPES.map((p) => [place(p, 0), turned(p.along), p]).sort(([a], [b]) => a[2] - b[2]);
    const ends = new Map([[INLET, place(PIPES[0], 0)], [PIPES[0], place(PIPES[0], INLET.from)]]);
    for (const [at, facing, end] of [[place(PIPES[0], INLET.from), turned(INLET.along), INLET], ...outlets]) {
      if (facing[2] <= 0) continue;
      const { lip, bore, mouth: printed, along } = end;
      const flat = Math.hypot(facing[0], facing[1]) || 1;
      const [x, y] = [facing[0] / flat, facing[1] / flat];
      const [far, up] = ends.has(end) ? ends.get(end).map((v, i) => v - at[i]) : [1e4, 0];
      gl.uniform2f(mouth("way"), x, y);
      gl.uniform2f(mouth("far"), far * x + up * y, up * x - far * y);
      gl.uniform4f(mouth("box"), at[0], at[1], lip * facing[2] + 14, lip + 14);
      gl.uniform3f(mouth("size"), lip, bore, facing[2]);
      gl.uniform1f(mouth("squarePrinted"), printed ? along[2] : 0);
      if (printed) {
        const long = Math.hypot(along[0], along[1]);
        gl.uniform2f(mouth("printed"), printed[0], printed[1]);
        gl.uniform2f(mouth("wayPrinted"), along[0] / long, along[1] / long);
      }
      gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);
    }
    gl.disable(gl.BLEND);
  };
}

// How far it turns, in radians: all the way round where it stays beside the
// words to their end, a part of that where it scrolls away.
const ROUND = 2 * Math.PI;
const PART = 1.3;

function start(wye, engraving) {
  const canvas = document.createElement("canvas");
  // The picture under it has the words for both.
  canvas.setAttribute("aria-hidden", "true");
  const draw = drawing(canvas, engraving);
  if (!draw) return;
  wye.append(canvas);
  wye.classList.add("turns");
  const still = matchMedia("(prefers-reduced-motion: reduce)");
  const end = new AbortController();
  const on = (target, type, act) => target.addEventListener(type, act, { passive: true, signal: end.signal });
  // How far down the reader is, 0 to 1, as shown, and how far a hand has
  // turned it.
  let down = 0;
  let hand = 0;
  let speed = 0;
  // The last event of the pointer that holds it, and the turn it found.
  let held = null;
  let found = 0;
  let last = 0;
  let asked = 0;
  let size;

  const density = () => Math.min(devicePixelRatio, 2);
  const measure = () => {
    const scale = density();
    const stays = getComputedStyle(wye).position === "fixed";
    const { width, height, bottom } = wye.getBoundingClientRect();
    canvas.width = Math.round(width * scale);
    canvas.height = Math.round(height * scale);
    size = { scale, width, stays, bottom: bottom + scrollY };
  };
  const wanted = () => {
    if (still.matches) return 0;
    const { scrollHeight, clientHeight } = document.documentElement;
    // Firefox may stop half a pixel short of the end. Never 0, as where the
    // window shows all of the words.
    const way = Math.max(size.stays ? scrollHeight - clientHeight - 1 : size.bottom, 1);
    return Math.min(Math.max(scrollY / way, 0), 1);
  };
  const show = () => {
    const angle = hand - (size.stays ? ROUND : PART) * down;
    // Turned back to where it began, it is the picture.
    const away = Math.abs(Math.sin(angle / 2)) > 5e-4;
    if (away) draw(angle);
    wye.classList.toggle("drawn", away);
  };
  const step = (now) => {
    const ms = Math.min(now - last, 34);
    last = now;
    asked = 0;
    if (!held && speed) {
      hand += speed * ms;
      speed *= Math.exp(-ms / 420);
      if (Math.abs(speed) < 2e-5) speed = 0;
    }
    // The window may have moved to a screen with finer pixels.
    if (size.scale !== density()) measure();
    const left = wanted() - down;
    down += Math.abs(left) < 2e-4 ? left : left * (1 - Math.exp(-ms / 70));
    show();
    if ((speed && !held) || down !== wanted()) ask();
  };
  const ask = () => { asked ||= requestAnimationFrame(step); };

  measure();
  // Opened part way down, it starts near its place there and does not whirl.
  down = Math.max(wanted() - 0.1, 0);
  const changes = new ResizeObserver(() => { measure(); show(); ask(); });
  changes.observe(wye);
  changes.observe(document.body);
  on(window, "scroll", ask);
  on(wye, "pointerdown", (event) => {
    if (event.button || !event.isPrimary) return;
    held = event;
    found = hand;
    speed = 0;
    wye.setPointerCapture(event.pointerId);
  });
  on(wye, "pointermove", (event) => {
    if (event.pointerId !== held?.pointerId) return;
    // Let go where the page could not hear it, as under a menu.
    if (!event.buttons) return release(event);
    const by = (event.clientX - held.clientX) / (0.42 * size.width);
    speed = 0.7 * by / Math.max(event.timeStamp - held.timeStamp, 1) + 0.3 * speed;
    hand += by;
    held = event;
    ask();
  });
  const release = (event) => {
    if (event.pointerId !== held?.pointerId) return;
    if (still.matches || event.timeStamp - held.timeStamp > 80) speed = 0;
    held = null;
    ask();
  };
  on(wye, "pointerup", release);
  // The browser took the finger for a scroll or a zoom, so it turns nothing.
  on(wye, "pointercancel", (event) => {
    if (event.pointerId !== held?.pointerId) return;
    release(event);
    hand = found;
    speed = 0;
  });
  // A browser may take the drawing away, as phones do in the background.
  // The picture under it stays.
  on(canvas, "webglcontextlost", () => {
    end.abort();
    changes.disconnect();
    cancelAnimationFrame(asked);
    wye.classList.remove("turns", "drawn");
    canvas.remove();
  });
}

const wye = document.querySelector(".wye");
// From the file and not from the picture on the page, so that it is decoded
// away from the page's own work.
wye.querySelector("img").decode()
  .then(() => fetch("assets/wye.avif", { cache: "force-cache" }))
  .then((file) => file.blob())
  .then((blob) => createImageBitmap(blob))
  .then((engraving) => start(wye, engraving))
  // The picture stays as it is.
  .catch(() => {});
