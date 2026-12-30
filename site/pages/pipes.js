// The pipes beside the words, drawn as a wood engraver of the 1870s drew
// them: in lines that follow each pipe and grow thick where it is dark. No
// picture is loaded, the lines are worked out here. A double wye stands in a
// tangle, and as the reader goes down the page the other pipes draw back, the
// nearest first, until the wye is alone. With reduced motion nothing moves,
// and without WebGL 2 or scripts, and on paper, there are only the words.
//
// The wye and the mouths of the pipes are modelled on Fig. 407, Double Y
// Branches, on page 102 of the illustrated catalogue of the Walworth
// Manufacturing Company, Boston, 1878
// (https://archive.org/details/illustratedcatal00walw).
//
// index.js runs this in a worker. On a first visit the graphics driver takes
// 0.2 to 0.4 seconds to get the shaders ready, and whoever asks whether they
// are waits for them. Chrome can say without waiting, Firefox and Safari
// cannot, and when the page itself asked it stood still for that long before
// its first paint. A second visit finds the shaders in a cache, so measure
// this with a number in them that is new each time.
//
// A frame is drawn only while something moves. It takes about 13 ms on the
// built-in graphics of a 2019 MacBook Pro (Intel UHD 630) at 1744 by 2240
// pixels, and a 60 Hz screen allows 16.7, so measure again after a change to
// the shaders or the shapes.
//
// Lengths are in radii of a pipe. x runs right, y up, and z towards the
// reader, whose eye is this far away.
const EYE = 60;

// The tangle runs through a grid of cells, seen a little from its right and
// from above. A route is the cell a pipe comes in at and a letter for each
// step: right, left, up, down, front, or back. They were grown at random, no
// two through one cell, and this set was picked by eye. Nothing checks one
// that is changed by hand, and two pipes in one cell run through each other.
// The nearest is first.
const CELL = 4.8;
const RIGHT = [0.9211, 0, 0.3894];
const UP = [-0.085, 0.9759, 0.201];
const FRONT = [-0.38, -0.2182, 0.8989];
const ROUTES = [
  "2 6 -3 drrffldrdllufddddrruuuffuub",
  "-1 6 1 dfrrrrbbrdf",
  "0 -6 1 uurrrrfdblfuubuuuuurfdbdfll",
  "1 6 1 dbddffrrdlllubbbburrrrblllb",
  "0 -6 2 urullluurbbbbbbuffrrrfrrfff",
  "3 6 -2 dlllllflbdffrrfrrrrdldddddd",
  "2 6 0 dbllldlbbbblufdlllddrrbrrul",
  "4 -6 0 uuubulllflbulllluuurrrrrrrr",
  "3 -6 -4 uuffffuuulddbbburrbluuburuu",
  "1 -6 1 ubrrblllllffflbuuurddrdf",
  "4 -6 -4 uuulllbuuuufffrrdbrfuuubbul",
  "0 -6 -2 uluuldffubrfddrurrbbbbdlllu",
  "3 6 -4 dllbrddrfffdbbbllluurd",
  "3 -6 -2 urfubbulff",
  "-4 -6 -2 uuuuffrrbbbdbluuuuuuflbblld",
  "0 6 -5 dffdlbbdddddlfuuuurrrdllddf",
  "4 -6 -3 ullllllflffubbuubllbbdrrruf",
  "-4 -6 0 ubufubru",
  "-1 6 -4 dblfflllddddddrflddddbuluub",
  "-4 6 -4 dbdllurf",
  "-2 -6 -4 uublllluuufrrddlddbrrrrrrrr",
];

const clamp = (x) => Math.min(Math.max(x, 0), 1);
const times = (a, by) => a.map((x) => x * by);
const add = (a, b, by = 1) => a.map((x, i) => x + b[i] * by);
const cross = ([a, b, c], [d, e, f]) => [b * f - c * e, c * d - a * f, a * e - b * d];
const unit = (a) => times(a, 1 / Math.hypot(...a));

// A pipe is straights and quarter bends of this radius, one after another.
// Each has the place where it starts, the way it goes, the way it bends (0
// for a straight), its length, and how far along the pipe it starts. The
// pipe's own length counts from six cells outside the grid, where its end is
// out of sight once it has drawn back. The pipe itself comes from farther
// away, for tall windows.
const BEND = 1.9;
const [LEFT, DOWN, BACK] = [RIGHT, UP, FRONT].map((way) => times(way, -1));
const STEPS = { r: RIGHT, l: LEFT, u: UP, d: DOWN, f: FRONT, b: BACK };
const PIPES = ROUTES.map((route) => {
  const [x, y, z, steps] = route.split(" ");
  const ways = [...steps].map((step) => STEPS[step]);
  const parts = [];
  let run = 24 * CELL;
  let from = -18 * CELL;
  let at = add(add(add(times(ways[0], -run), RIGHT, x * CELL), UP, y * CELL), FRONT, z * CELL);
  ways.forEach((way, i) => {
    const next = ways[i + 1];
    run += CELL;
    if (next === way) return;
    if (next) run -= BEND;
    parts.push({ at, way, side: 0, length: run, from });
    at = add(at, way, run);
    from += run;
    if (!next) return;
    parts.push({ at, way, side: next, length: BEND * Math.PI / 2, from });
    at = add(add(at, way, BEND), next, BEND);
    from += BEND * Math.PI / 2;
    run = -BEND;
  });
  return { parts, length: from };
});

// Where a pipe ends when only this much of it is there, and which way it goes.
function end({ parts }, length) {
  const { at, way, side, from } = parts.findLast((part) => part.from <= length);
  const on = length - from;
  if (!side) return [add(at, way, on), way];
  const [c, s] = [Math.cos(on / BEND), Math.sin(on / BEND)];
  return [add(add(at, side, BEND * (1 - c)), way, BEND * s), add(times(way, c), side, s)];
}

// The wye is a pipe down the middle and two that join it from the sides:
// where each starts, the way it goes, and its length. A mouth takes this much
// of a pipe.
const MOUTH = 2.1;
const WYE = [
  [times(UP, 6.6), DOWN, 13.2 - MOUTH],
  ...[LEFT, RIGHT].map((way) => [add(times(way, 5.9), UP, 4.4), unit(add(times(way, -1), UP, -1)), 8.3]),
];

// What the graphics card gets for each part: 13 numbers, the last of them the
// pipe it belongs to. Pipe 0 is what is always there: the wye and every mouth.
const across = (way) => unit(cross(way, Math.abs(way[2]) < 0.8 ? [0, 0, 1] : [0, 1, 0]));
const numbers = ({ at, way, side = 0, length = 1, from = 0 }, pipe = 0) =>
  [...at, ...way, ...(side || across(way)), length, side ? BEND : 0, from, pipe];
const PARTS = [
  ...WYE.map(([at, way, length]) => numbers({ at: add(at, way, MOUTH), way, length: length - MOUTH })),
  ...PIPES.flatMap(({ parts }, i) => parts.map((part) => numbers(part, i + 1))),
];
// The nearest first, by their middles, so that what they hide costs nothing.
PARTS.sort((a, b) => b[2] + b[5] * b[9] / 2 - a[2] - a[5] * a[9] / 2);
const MOUTHS = [...WYE, [times(UP, -6.6), UP]].map(([at, way]) => numbers({ at, way }));

// The three shapes the parts have. Each is a list of rings around the pipe:
// the place along it, the radius, how steeply that rises, what is seen there
// (0 the pipe, 1 a bead, 2 the band between two, 3 the lip, 4 the thread, 5
// only the dark), and how far it lies under a bead. Seen are a shape's inside
// and outside. Shadows and outlines come from its outside and its lid.
const SIDES = 32;
const STEEP = 1000;
const rings = (n, ring) => Array.from({ length: n + 1 }, (_, i) => ring(i / n));
const bead = (from, to) => rings(10, (t) => {
  const [c, s, half] = [-Math.cos(Math.PI * t), Math.sin(Math.PI * t), (to - from) / 2];
  return [from + half + half * c, 1.3 + 0.13 * s, s < 0.05 ? -8 * Math.sign(c) : -0.13 * c / s / half, 1];
});
const SHAPES = {
  straight: { outside: [[[0, 1, 0, 0], [1, 1, 0, 0]]] },
  bend: { outside: [rings(12, (t) => [t, 1, 0, 0])] },
  mouth: {
    inside: [
      [[0, 1.14, STEEP, 3], [0, 1.31, STEEP, 3]],
      [[0.95, 1.14, 0, 4], [0, 1.14, 0, 4]],
      [[0.95, 0.84, 0, 5], [0.95, 1.14, 0, 5]],
      [[2.6, 0, 0, 5], [2.6, 0.84, 0, 5], [0.95, 0.84, 0, 5]],
    ],
    outside: [
      bead(0, 0.24),
      [[0.22, 1.27, 0, 2], [0.84, 1.27, 0, 2]],
      bead(0.82, 1.08),
      rings(12, (t) => [1.04 + 1.06 * t, 1 + 0.2 * (1 - t) ** 2.4, -0.47 * (1 - t) ** 1.4, 0, 1 - t]),
    ],
    lid: [[[0, 0, STEEP, 3], [0, 1.31, STEEP, 3]]],
  },
};

// The points and triangles of a shape, and which of these are seen and which
// cast.
function solid({ inside = [], outside, lid = [] }) {
  const points = [];
  const triangles = [];
  const [first, seen, all] = [inside, outside, lid].map((strips) => {
    for (const strip of strips) {
      const start = points.length / 7;
      strip.forEach(([place, radius, slope, kind, under = 0], j) => {
        for (let i = 0; i <= SIDES; i++) {
          const angle = i / SIDES * 2 * Math.PI;
          points.push(place, radius, Math.cos(angle), Math.sin(angle), slope, kind, under);
          if (!j || i === SIDES) continue;
          const b = start + j * (SIDES + 1) + i;
          const a = b - SIDES - 1;
          triangles.push(a, a + 1, b, a + 1, b + 1, b);
        }
      });
    }
    return triangles.length;
  });
  return { points, triangles, seen: [0, seen], cast: [first, all - first] };
}

// Everything is drawn four times over: what the lamp sees, for the shadows
// (0), the pipes in ink (1), their outlines (2), and the bare paper that sets a
// pipe off from what it crosses (3). The last two are the pipes made thicker
// and seen from within, so that only a rim of them shows.
const VERTEX = `#version 300 es
precision highp float;
layout(location = 0) in vec4 ring;
layout(location = 1) in vec3 skin;
layout(location = 2) in vec3 start;
layout(location = 3) in vec3 way;
layout(location = 4) in vec3 side;
layout(location = 5) in vec4 run;
// How much of each pipe is there.
uniform float reach[${PIPES.length + 1}];
uniform mat4 lens;
uniform int layer;
out vec3 point, outward, normal, along, mark;
const float THICKER[4] = float[4](-.03, 0., .065, .235);
void main() {
  float left = reach[int(run.w)] - run.z, d = min(ring.x*run.x, left);
  vec3 at = start + way*d, across = side;
  along = way;
  if (run.y > 0.) {
    float c = cos(d/run.y), s = sin(d/run.y);
    at = start + run.y*(side*(1. - c) + way*s);
    along = way*c + side*s;
    across = side*c - way*s;
  }
  outward = across*ring.z + cross(along, across)*ring.w;
  normal = normalize(outward - along*skin.x);
  mark = vec3(skin.y, run.z + d, skin.z);
  point = at + outward*ring.y + normal*THICKER[layer];
  gl_Position = left < 0. ? vec4(2., 2., 2., 1.) : lens*vec4(point, 1.);
  // The paper lies well behind its pipe, so that it cuts nothing that the pipe
  // touches.
  if (layer == 3) {
    vec4 behind = lens*vec4(point.xy, point.z - 1.6, 1.);
    gl_Position.z = behind.z/behind.w*gl_Position.w;
  }
}`;

const FRAGMENT = `#version 300 es
precision highp float;
precision highp sampler2DShadow;
in vec3 point, outward, normal, along, mark;
uniform highp int layer;
uniform vec3 lamp;
uniform mat4 lampLens;
// How many lines a radius has.
uniform float fine;
// 1 for black ink on white, 0 for white lines scratched into black.
uniform float paper;
uniform sampler2DShadow shadows;
out vec4 color;

// Unevenness for the lines, always the same: smooth along x, and another one
// for each whole y. Reading it from a texture takes longer to compile.
float dice(int x, int y) {
  uint n = uint(x)*1597334673u ^ uint(y)*3812015801u;
  return float(n*1597334673u)/4294967296.;
}
float noise(vec2 p) {
  ivec2 at = ivec2(floor(p));
  return mix(dice(at.x, at.y), dice(at.x + 1, at.y), fract(p.x));
}

// Lines at whole numbers of 2u, each as thick as the place is dark. Farther
// away every second one thins out and the others take its share.
float lines(float u, float away, float s, float tone, float seed) {
  float level = floor(away), part = away - level;
  u /= exp2(level);
  float pixel = max(fwidth(u)*2., 1e-4);
  float mine = tone + (noise(vec2(s*1.7, floor(u*2. + .5)*3.7 + seed)) - .5)*.2;
  float d = abs(fract(u + .5) - .5)*2., wide = mine*mix(.5, 1., part), thin = mine*mix(.5, 0., part);
  float ink = max(smoothstep(wide + pixel, wide - pixel, d), smoothstep(thin + pixel, thin - pixel, 1. - d));
  return mix(ink, tone, smoothstep(.45, 1.1, pixel));
}

// How thick a line is where it is this dark.
float cut(float dark) { return mix(1. - dark, dark, paper); }

void main() {
  vec3 n = normalize(normal), w = normalize(along), eye = normalize(vec3(0., 0., ${EYE}.) - point);
  // Every edge fades within a pixel: a pipe into its outline, the outline into
  // the paper around it, and that into what is behind.
  float rim = abs(dot(n, eye)), edge = clamp(rim/max(fwidth(rim), 1e-4)*(layer == 1 ? 1. : 2.), 0., 1.);
  float haze = .6*smoothstep(2., 32., -point.z);
  if (layer == 3) { color = vec4(vec3(paper), edge); return; }
  if (layer != 1) { color = vec4(vec3(abs(paper - edge*(1. - .8*haze))), 1.); return; }

  vec3 light = normalize(lamp - point), sideways = cross(w, eye);
  sideways = dot(sideways, sideways) > 1e-6 ? normalize(sideways) : vec3(1., 0., 0.);
  // Where across the pipe this looks to be, -1 to 1, and how far away it is,
  // in doublings.
  float x = clamp(dot(normalize(outward), sideways), -1., 1.), away = max(log2(1. - point.z/${EYE}.), 0.);
  // Every pipe has its highlight, whichever way it runs.
  float lit = dot(n, light)/mix(1., max(length(light - w*dot(light, w)), .25), .75);
  float shade = 0.;
  vec3 at = (lampLens*vec4(point + n*.06, 1.)).xyz*.5 + .5;
  for (int i = 0; i < 4; i++) {
    vec2 by = (vec2(i & 1, i >> 1) - .5)*3./1024.;
    shade += .25 - .25*texture(shadows, vec3(at.xy + by, at.z - .0015));
  }
  float bright = smoothstep(-.12, 1., lit);
  float tone = mix(1., .03, bright*bright*(1. - shade)) - .5*pow(1. - rim, 1.7)*(1. - .8*bright);
  tone = clamp(cut(tone), .1, .96)*(1. - haze);

  float kind = mark.x, s = mark.y, ink = paper;
  if (kind < .5) {
    // Under a bead it is black, in tongues.
    float under = mark.z > 0. ? mark.z*(.72 + .9*noise(vec2(x*3.1 + 4., 1.))) : 0.;
    ink = lines(x*fine*.5, away, s, mix(tone, cut(1.3) - haze, smoothstep(.35, .95, under)), 1.);
  } else if (kind < 1.5) {
    // On a bead the lines go round.
    float aside = abs(x) + .25*(noise(vec2(floor(s*2.6*fine)*5.1, 2.)) - .5);
    float dark = .9*smoothstep(.45, 1.05, aside) + .8*smoothstep(-.05, -.95, dot(n, light)) + .45*shade;
    ink = lines(s*1.3*fine, away, x*3., cut(dark)*(1. - haze), 3.);
  } else if (kind < 2.5) {
    ink = lines(x*fine*.6, away, s*3., tone, 17.);
  } else if (kind < 3.5) {
    ink = lines(x*fine*.5, away, s, cut(.55*shade - .05), 29.);
  } else if (kind < 4.5) {
    // A few turns of thread catch the light.
    float t = smoothstep(0., .8, -dot(n, light))*smoothstep(1.02, .2, s);
    ink = abs(paper - lines(s*3.4, away, x*3., .5*t, 5.)*step(.02, t));
  }
  if (kind < 2.5) ink = mix(1. - haze, ink, edge);
  color = vec4(vec3(abs(paper - ink)), 1.);
}`;

// The reader's view: a length at z = 0 keeps its size, and what is drawn lies
// between z = 26 and z = -60.
function view(width, height, radius) {
  const [near, far] = [1 - 26 / EYE, 1 + 60 / EYE];
  const m = (near + far) / (far - near);
  return [
    2 * radius / width, 0, 0, 0,
    0, 2 * radius / height, 0, 0,
    0, 0, -m / EYE, -1 / EYE,
    0, 0, m - 2 * near * far / (far - near), 1,
  ];
}

// The lamp's view, flat and this wide to each side.
function lampView(lamp, span) {
  const out = unit(lamp);
  const right = unit(cross([0, 1, 0.001], out));
  const up = cross(out, right);
  return [...[0, 1, 2].flatMap((i) => [right[i] / span, up[i] / span, -out[i] / span, 0]), 0, 0, 0, 1];
}

// Draws on canvas. Null where WebGL 2 is missing or fails.
const SHADOWS = 2048;
function drawing(canvas) {
  // On a coarse screen an outline is about a pixel wide, and would break up.
  const gl = canvas.getContext("webgl2", { alpha: false, antialias: told.scale < 1.5 });
  if (!gl) return null;
  const program = gl.createProgram();
  for (const [type, source] of [[gl.VERTEX_SHADER, VERTEX], [gl.FRAGMENT_SHADER, FRAGMENT]]) {
    const shader = gl.createShader(type);
    gl.shaderSource(shader, source);
    gl.compileShader(shader);
    gl.attachShader(program, shader);
  }
  gl.linkProgram(program);
  if (!gl.getProgramParameter(program, gl.LINK_STATUS)) return null;
  gl.useProgram(program);
  const at = {};
  for (const name of ["reach", "lens", "layer", "lamp", "lampLens", "fine", "paper"]) {
    at[name] = gl.getUniformLocation(program, name);
  }

  // Numbers for the attributes from first on, each of which takes some.
  const fill = (list, first, sizes, each) => {
    gl.bindBuffer(gl.ARRAY_BUFFER, gl.createBuffer());
    gl.bufferData(gl.ARRAY_BUFFER, new Float32Array(list), gl.STATIC_DRAW);
    let offset = 0;
    const stride = 4 * sizes.reduce((a, b) => a + b);
    sizes.forEach((size, i) => {
      gl.enableVertexAttribArray(first + i);
      gl.vertexAttribPointer(first + i, size, gl.FLOAT, false, stride, offset);
      gl.vertexAttribDivisor(first + i, each);
      offset += 4 * size;
    });
  };
  // The mouths come last, since their buffer has to stay bound: they move.
  const mouths = [...MOUTHS, ...PIPES.map(() => MOUTHS[0])];
  const shapes = Object.entries({
    straight: PARTS.filter((part) => !part[10]),
    bend: PARTS.filter((part) => part[10]),
    mouth: mouths,
  }).map(([name, parts]) => {
    const { points, triangles, seen, cast } = solid(SHAPES[name]);
    const array = gl.createVertexArray();
    gl.bindVertexArray(array);
    fill(points, 0, [4, 3], 0);
    fill(parts.flat(), 2, [3, 3, 3, 4], 1);
    gl.bindBuffer(gl.ELEMENT_ARRAY_BUFFER, gl.createBuffer());
    gl.bufferData(gl.ELEMENT_ARRAY_BUFFER, new Uint16Array(triangles), gl.STATIC_DRAW);
    return { array, seen, cast, count: parts.length };
  });

  const shadows = gl.createTexture();
  gl.bindTexture(gl.TEXTURE_2D, shadows);
  gl.texStorage2D(gl.TEXTURE_2D, 1, gl.DEPTH_COMPONENT24, SHADOWS, SHADOWS);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_COMPARE_MODE, gl.COMPARE_REF_TO_TEXTURE);
  const dark = gl.createFramebuffer();
  gl.bindFramebuffer(gl.FRAMEBUFFER, dark);
  gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.DEPTH_ATTACHMENT, gl.TEXTURE_2D, shadows, 0);

  gl.enable(gl.DEPTH_TEST);
  gl.enable(gl.CULL_FACE);
  gl.blendFunc(gl.SRC_ALPHA, gl.ONE_MINUS_SRC_ALPHA);
  // The context may be lost by now.
  if (gl.getError()) return null;

  const pass = (layer, lens, unseen, which) => {
    gl.uniform1i(at.layer, layer);
    gl.uniformMatrix4fv(at.lens, false, lens);
    gl.cullFace(unseen);
    for (const shape of shapes) {
      gl.bindVertexArray(shape.array);
      gl.drawElementsInstanced(gl.TRIANGLES, shape[which][1], gl.UNSIGNED_SHORT, 2 * shape[which][0], shape.count);
    }
  };
  // How much of each pipe is there, where the lamp is, how many pixels a radius
  // and a line take, and whether the paper is white (1) or black (0).
  return (lengths, lamp, radius, line, paper) => {
    const { width, height } = canvas;
    const ends = lengths.map((length, i) => {
      const [at, way] = end(PIPES[i], length);
      return numbers({ at, way: times(way, -1) });
    });
    gl.bufferSubData(gl.ARRAY_BUFFER, 0, new Float32Array([...MOUTHS, ...ends].flat()));
    // A pipe ends within its mouth.
    gl.uniform1fv(at.reach, [1e9, ...lengths.map((length) => length - 2)]);
    gl.uniform3fv(at.lamp, lamp);
    gl.uniform1f(at.fine, radius / line);
    gl.uniform1f(at.paper, paper);
    gl.clearColor(paper, paper, paper, 1);
    const lampLens = lampView(lamp, Math.max(46, 0.75 * height / radius));
    gl.uniformMatrix4fv(at.lampLens, false, lampLens);

    gl.bindFramebuffer(gl.FRAMEBUFFER, dark);
    gl.bindTexture(gl.TEXTURE_2D, null);
    gl.viewport(0, 0, SHADOWS, SHADOWS);
    gl.clear(gl.DEPTH_BUFFER_BIT);
    pass(0, lampLens, gl.FRONT, "cast");

    gl.bindFramebuffer(gl.FRAMEBUFFER, null);
    gl.bindTexture(gl.TEXTURE_2D, shadows);
    gl.viewport(0, 0, width, height);
    gl.clear(gl.COLOR_BUFFER_BIT | gl.DEPTH_BUFFER_BIT);
    const lens = view(width, height, radius);
    pass(1, lens, gl.BACK, "seen");
    pass(2, lens, gl.FRONT, "cast");
    gl.enable(gl.BLEND);
    pass(3, lens, gl.FRONT, "cast");
    gl.disable(gl.BLEND);
  };
}

// At first the wye is alone for a moment and the pipes grow in around it, the
// farthest first. This is how long that takes, in milliseconds.
const OPENING = 2600;
// Where the lamp is unless a mouse takes it along.
const REST = [-26, 30, 44];

// What index.js last told: the canvas's width and height, how many pixels a
// point has (scale), whether the picture stays beside the words (stays), how
// much of the tangle is to be cleared, 0 to 1 (wanted), where the mouse is from
// the middle, whether nothing is to move (still), and whether the page is white
// (1) or black (0, paper).
let told;
let canvas;
let draw;
// What is shown: how much of the tangle is cleared, how much of the opening
// has passed, where the lamp is, and on what paper.
let cleared;
let opened;
let lamp = REST;
let paper;
let last = 0;
let asked = 0;

// Beside the words the whole tangle is seen, down to its left edge. Above them
// it runs off the page on both sides. The wye always fits.
const radius = () => Math.min(told.width / (told.stays ? 33.5 : 26), told.height / 17);
const goal = () => told.mouse ? [...times(told.mouse, 1.3 / radius()), 30] : REST;
const size = () => [told.width, told.height].map((length) => Math.round(length * told.scale));

function show() {
  const [width, height] = size();
  if (canvas.width !== width || canvas.height !== height) Object.assign(canvas, { width, height });
  const lengths = PIPES.map(({ length }, i) => {
    // The nearest is the first to go and the last to come.
    const place = i / PIPES.length;
    const gone = clamp((cleared - 0.8 * place) / 0.2);
    const come = clamp(2 * opened / OPENING - 1 + place);
    return length * (1 - gone * gone * (3 - 2 * gone)) * (1 - (1 - come) ** 3);
  });
  const { scale } = told;
  paper = told.paper;
  draw?.(lengths, lamp, radius() * scale, Math.max(scale > 1.4 ? 2 : 2.8, 0.11 * radius()) * scale, paper);
}

function step(now) {
  const ms = last ? Math.min(now - last, 50) : 16;
  last = now;
  asked = 0;
  opened = Math.min(opened + ms, OPENING);
  const left = told.wanted - cleared;
  cleared += Math.abs(left) < 4e-4 ? left : left * (1 - Math.exp(-ms / 120));
  const far = add(goal(), lamp, -1);
  lamp = Math.hypot(...far) < 0.05 ? goal() : add(lamp, far, 1 - Math.exp(-ms / 300));
  show();
  ask();
}

// Asks for a frame unless everything is as told.
function ask() {
  const [width, height] = size();
  const fits = canvas.width === width && canvas.height === height;
  const lit = goal().every((x, i) => x === lamp[i]);
  if (fits && lit && opened === OPENING && cleared === told.wanted && paper === told.paper) last = 0;
  else asked ||= requestAnimationFrame(step);
}

onmessage = ({ data }) => {
  told = data;
  if (data.canvas) {
    canvas = data.canvas;
    draw = drawing(canvas);
    if (!draw) return postMessage("no drawing");
    // A page opened part way down starts as it is there.
    cleared = told.wanted;
    opened = told.still || cleared > 0.05 ? OPENING : 0;
    // A browser may take the drawing away, as phones do in the background, and
    // give it back later.
    canvas.addEventListener("webglcontextlost", (event) => {
      event.preventDefault();
      draw = null;
    });
    canvas.addEventListener("webglcontextrestored", () => {
      draw = drawing(canvas);
      show();
    });
    show();
  }
  ask();
};
