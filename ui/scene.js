const VERTEX = `#version 300 es
out vec2 local;
void main() {
    vec2 at = vec2(gl_VertexID & 1, gl_VertexID >> 1) * 2.0;
    local = vec2(at.x, 1.0 - at.y);
    gl_Position = vec4(at * 2.0 - 1.0, 0.0, 1.0);
}`;

// Gleiche Landschaft wie landscape.fsh im Client
const FRAGMENT = `#version 300 es
precision highp float;

uniform float time;
uniform float aspect;
uniform vec2 mouse;
in vec2 local;
out vec4 color;

const int LAYERS = 6;

float hash(float p) {
    p = fract(p * 0.1031);
    p *= p + 33.33;
    p *= p + p;
    return fract(p);
}

float hash2(vec2 p) {
    vec3 q = fract(vec3(p.xyx) * 0.1031);
    q += dot(q, q.yzx + 33.33);
    return fract((q.x + q.y) * q.z);
}

float corner(float i, float seed) {
    return mix(0.18, 0.82, mod(i, 2.0)) + (hash(i * 1.7 + seed) - 0.5) * 0.55;
}

// Gefaltete Kante: x = Höhe, y = Steigung
vec2 ridge(float x, float seed) {
    float i = floor(x);
    float a = corner(i, seed);
    float b = corner(i + 1.0, seed);
    float x2 = x * 2.6 + 3.7;
    float j = floor(x2);
    float c = corner(j, seed + 41.0);
    float d = corner(j + 1.0, seed + 41.0);
    return vec2(mix(a, b, fract(x)) + (mix(c, d, fract(x2)) - 0.5) * 0.3, (b - a) + (d - c) * 0.78);
}

vec3 layerColor(int i) {
    if (i == 0) return vec3(0.330, 0.382, 0.485);
    if (i == 1) return vec3(0.240, 0.284, 0.372);
    if (i == 2) return vec3(0.168, 0.202, 0.272);
    if (i == 3) return vec3(0.112, 0.136, 0.188);
    if (i == 4) return vec3(0.070, 0.085, 0.121);
    return vec3(0.040, 0.048, 0.068);
}

void main() {
    vec2 p = vec2(local.x * aspect, 1.0 - local.y);
    float px = max(abs(dFdy(local.y)), 0.0004);

    float height = clamp((p.y - 0.30) / 0.70, 0.0, 1.0);
    vec3 col = mix(vec3(0.350, 0.405, 0.515), vec3(0.046, 0.055, 0.080), pow(height, 0.62));

    // Mond als Papierscheibe mit ausgeschnittenen Ringen
    vec2 moon = vec2(aspect * 0.715, 0.615) + mouse * vec2(-0.010, 0.006);
    float dist = length(p - moon);
    for (int i = 4; i >= 1; i--) {
        float r = 0.168 + float(i) * 0.078;
        float inside = clamp((r - dist) / px, 0.0, 1.0);
        float shade = smoothstep(0.035, 0.0, dist - r) * (1.0 - inside);
        col *= 1.0 - 0.10 * shade;
        col = mix(col, col + vec3(0.034, 0.038, 0.046), inside);
    }
    float disc = clamp((0.168 - dist) / px, 0.0, 1.0);
    col *= 1.0 - 0.22 * smoothstep(0.045, 0.0, dist - 0.168) * (1.0 - disc);
    vec3 paper = vec3(0.905, 0.925, 0.960) - 0.05 * smoothstep(0.0, 0.168, length(p - moon - vec2(0.03, 0.03)));
    col = mix(col, paper, disc);

    for (int i = 0; i < 2; i++) {
        float scale = 9.0 + float(i) * 7.0;
        vec2 g = p * scale + vec2(time * (0.10 + 0.05 * float(i)), time * (0.07 + 0.03 * float(i)));
        vec2 cell = floor(g);
        float rnd = hash2(cell + float(i) * 17.0);
        vec2 o = vec2(hash2(cell + 3.1), hash2(cell + 7.7)) * 0.6 + 0.2;
        float d = length(fract(g) - o);
        float speck = smoothstep(0.045, 0.0, d - 0.012) * step(0.62, rnd);
        col += speck * (0.10 + 0.14 * hash2(cell + 1.3)) * (0.6 + 0.4 * sin(time * 0.8 + rnd * 40.0)) * (1.0 - disc);
    }

    for (int i = 0; i < LAYERS; i++) {
        float depth = float(i) / float(LAYERS - 1);
        float freq = mix(3.6, 1.35, depth);
        float base = mix(0.430, 0.085, pow(depth, 0.85));
        float amp = mix(0.180, 0.135, depth);
        float x = (p.x + mouse.x * mix(0.004, 0.050, depth) + time * mix(0.0006, 0.0042, depth)) * freq + float(i) * 19.37;
        float y = p.y + mouse.y * mix(0.002, 0.018, depth);
        vec2 r = ridge(x, float(i) * 7.13);
        float top = base + amp * (r.x - 0.5);
        float slope = r.y * amp * freq;
        float edge = (top - y) / sqrt(1.0 + slope * slope);
        float inside = clamp(edge / px + 0.5, 0.0, 1.0);

        // Schatten auf die Ebene dahinter
        float shade = exp(-max(-edge, 0.0) * 26.0) * (1.0 - inside);
        col *= 1.0 - mix(0.20, 0.52, depth) * shade;

        if (inside > 0.0) {
            float fold = max(top - y, 0.0);
            vec2 f = ridge(x + fold * freq * 0.55, float(i) * 7.13);
            float lit = clamp(f.y * 1.6, -1.0, 1.0);
            float keep = exp(-fold * 5.5);
            vec3 c = layerColor(i);
            c *= 1.0 + mix(0.30, 0.42, depth) * lit * keep;
            c = mix(c, c + vec3(0.075, 0.085, 0.105) * (1.0 - depth), smoothstep(0.02, 0.26, fold));
            c += vec3(0.20, 0.22, 0.26) * (1.0 - 0.45 * depth) * smoothstep(2.4 * px, 0.0, edge) * smoothstep(-0.6, 0.6, f.y + 0.25);
            col = mix(col, c, inside);
        }
    }

    vec2 v = local - 0.5;
    col *= 1.0 - 0.55 * dot(v, v);
    col += (hash2(gl_FragCoord.xy) - 0.5) * 0.013;
    color = vec4(col, 1.0);
}`;

const START = 96;
const MOON = { x: 0.715, y: 0.385, r: 0.168 };
const TAU = Math.PI * 2;

const clamp = (v, a, b) => Math.min(b, Math.max(a, v));
const mix = (a, b, t) => a + (b - a) * t;
const smooth = (a, b, v) => {
  const t = clamp((v - a) / (b - a), 0, 1);
  return t * t * (3 - 2 * t);
};
const follow = (speed, dt) => 1 - Math.exp(-speed * dt);
const random = (a, b) => a + Math.random() * (b - a);

function bezier(p, t) {
  while (p.length > 1) p = p.slice(1).map((b, i) => [mix(p[i][0], b[0], t), mix(p[i][1], b[1], t)]);
  return p[0];
}

function heading(p, t) {
  const a = bezier(p, t - 0.004);
  const b = bezier(p, t + 0.004);
  return Math.atan2(b[1] - a[1], b[0] - a[0]);
}

// Das Logo als räumliches Modell: Nase, Flügel links, Falz links, Falz rechts, Flügel rechts, Kiel
const NOSE = 0.716;
const VIEW = [[0.6912, 0.7106, -0.1319], [-0.6014, 0.4643, -0.6501], [-0.4007, 0.5287, 0.7483]];
const LIGHT = [-0.36, -0.55, 0.75];
const FACES = [
  { at: [0, 2, 5], near: [170, 179, 194], far: [92, 101, 118] },
  { at: [0, 5, 3], near: [195, 202, 214], far: [127, 137, 155] },
  { at: [0, 1, 2], near: [255, 255, 255], far: [222, 227, 236] },
  { at: [0, 3, 4], near: [255, 255, 255], far: [240, 243, 248] },
];

function shape(roll, pitch, fold) {
  const span = 0.3746;
  const y = 0.0523 + span * Math.cos(fold);
  const z = 0.0413 + span * Math.sin(fold);
  const model = [[0, 0, 0], [-0.9134, -y, z], [-0.775, -0.0523, 0], [-0.775, 0.0523, 0], [-0.9134, y, z], [-0.8259, 0, -0.2862]];
  const cr = Math.cos(roll), sr = Math.sin(roll), cp = Math.cos(pitch), sp = Math.sin(pitch);
  return model.map((m) => {
    const x = m[0] + 0.5;
    const b = m[1] * cr + m[2] * sr;
    const c = m[2] * cr - m[1] * sr;
    const p = [x * cp - c * sp, b, x * sp + c * cp];
    const at = VIEW.map((v) => v[0] * p[0] + v[1] * p[1] + v[2] * p[2]);
    // Ausgleich, damit die Mitte wie in plane.svg liegt
    return [at[0] + 0.1244, at[1] - 0.0597, at[2]];
  });
}

function light(p, face) {
  const [a, b, c] = face.at.map((i) => p[i]);
  const u = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
  const v = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
  const n = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
  const side = n[2] < 0 ? -1 : 1;
  return side * (n[0] * LIGHT[0] + n[1] * LIGHT[1] + n[2] * LIGHT[2]) / (Math.hypot(...n) || 1);
}

const REST = shape(0, 0, 0);
for (const face of FACES) face.light = light(REST, face);

function tone(rgb, change) {
  const to = change < 0 ? [58, 66, 84] : [255, 255, 255];
  const t = clamp(Math.abs(change) * 0.85, 0, 0.8);
  return `rgb(${rgb.map((v, i) => Math.round(mix(v, to[i], t))).join()})`;
}

function drawPlane(c, { x, y, size, turn = 0, roll = 0, pitch = 0, fold = 0, alpha = 1 }) {
  if (alpha < 0.01 || size < 1) return;
  const p = shape(roll, pitch, fold);
  const depth = (f) => p[f.at[1]][2] + p[f.at[2]][2] + (f === FACES[2] || f === FACES[3] ? 0.4 : 0);
  c.save();
  c.translate(x, y);
  c.rotate(turn);
  c.scale(size, size);
  c.globalAlpha = alpha;
  c.lineWidth = 0.009;
  c.lineJoin = "round";
  for (const face of [...FACES].sort((a, b) => depth(a) - depth(b))) {
    const [a, b, d] = face.at.map((i) => p[i]);
    const change = light(p, face) - face.light;
    const fill = c.createLinearGradient(a[0], a[1], (b[0] + d[0]) / 2, (b[1] + d[1]) / 2);
    fill.addColorStop(0, tone(face.near, change));
    fill.addColorStop(1, tone(face.far, change));
    c.fillStyle = c.strokeStyle = fill;
    c.beginPath();
    c.moveTo(a[0], a[1]);
    c.lineTo(b[0], b[1]);
    c.lineTo(d[0], d[1]);
    c.closePath();
    c.fill();
    c.stroke();
  }
  c.restore();
}

function shadowPicture() {
  const pic = document.createElement("canvas");
  pic.width = pic.height = 160;
  const c = pic.getContext("2d");
  c.shadowColor = "#0E1528";
  c.shadowBlur = 17;
  c.shadowOffsetX = 400;
  c.translate(80 - 400, 80);
  c.scale(100, 100);
  for (const face of FACES) {
    c.beginPath();
    for (const i of face.at) c.lineTo(REST[i][0], REST[i][1]);
    c.fill();
  }
  return pic;
}

// Flugbahn in gleich langen Schritten, mit einem Looping vor dem Mond
function route(w, h, x, y) {
  const mx = MOON.x * w, my = MOON.y * h;
  const line = [[x, y], [x + 0.24 * w, y + 0.05 * h], [mx - 0.22 * w, my + 0.58 * h], [mx - 0.045 * h, my + 0.07 * h]];
  const radius = 0.094 * h;
  const raw = [];
  for (let i = 0; i <= 360; i++) {
    const t = i / 360;
    const p = bezier(line, t);
    const a = heading(line, t);
    const turn = TAU * smooth(0.30, 0.74, t);
    const along = radius * Math.sin(turn), up = radius * (1 - Math.cos(turn));
    raw.push([p[0] + Math.cos(a) * along + Math.sin(a) * up, p[1] + Math.sin(a) * along - Math.cos(a) * up]);
  }
  const sum = [0];
  for (let i = 1; i < raw.length; i++) sum.push(sum[i - 1] + Math.hypot(raw[i][0] - raw[i - 1][0], raw[i][1] - raw[i - 1][1]));
  const length = sum[sum.length - 1] || 1;
  const points = [];
  for (let i = 0, j = 1; i <= 300; i++) {
    const want = (length * i) / 300;
    while (j < raw.length - 1 && sum[j] < want) j++;
    const t = (want - sum[j - 1]) / (sum[j] - sum[j - 1] || 1);
    points.push([mix(raw[j - 1][0], raw[j][0], t), mix(raw[j - 1][1], raw[j][1], t)]);
  }
  const at = (s) => {
    const f = clamp(s, 0, 1) * 300;
    const i = Math.min(299, Math.floor(f));
    return [mix(points[i][0], points[i + 1][0], f - i), mix(points[i][1], points[i + 1][1], f - i)];
  };
  const angle = (s) => {
    const a = at(s - 0.006), b = at(s + 0.006);
    return Math.atan2(b[1] - a[1], b[0] - a[0]);
  };
  const bend = (s) => {
    const d = angle(s + 0.01) - angle(s - 0.01);
    return Math.atan2(Math.sin(d), Math.cos(d)) / (0.02 * length) * radius;
  };
  const free = Math.max(0.38 * w, x + 0.05 * w);
  const first = points.findIndex((p) => p[0] > free) / 300;
  const last = points.findIndex((p) => Math.hypot(p[0] - mx, p[1] - my) < (MOON.r + 0.035) * h) / 300;
  // Platz für Schnipsel und Absturz
  const [xs, ys] = [0, 1].map((axis) => points.map((p) => p[axis]));
  const left = Math.max(0, Math.min(...xs) - 0.3 * h), top = Math.max(0, Math.min(...ys) - 0.2 * h);
  const area = [left, top, Math.min(w, Math.max(...xs) + 0.2 * h) - left, Math.min(h, Math.max(...ys) + 0.2 * h) - top];
  return { at, angle, bend, length, area, first: clamp(first, 0.04, 0.4), last: last > 0.4 ? last : 0.92 };
}

function landscape(canvas, lost) {
  const gl = canvas.getContext("webgl2", { alpha: false, antialias: false, depth: false, stencil: false, powerPreference: "low-power" });
  if (!gl) return null;
  const program = gl.createProgram();
  for (const [type, text] of [[gl.VERTEX_SHADER, VERTEX], [gl.FRAGMENT_SHADER, FRAGMENT]]) {
    const shader = gl.createShader(type);
    gl.shaderSource(shader, text);
    gl.compileShader(shader);
    gl.attachShader(program, shader);
  }
  gl.linkProgram(program);
  if (!gl.getProgramParameter(program, gl.LINK_STATUS)) {
    console.warn("Landscape shader failed", gl.getProgramInfoLog(program));
    return null;
  }
  gl.useProgram(program);
  const [time, aspect, mouse] = ["time", "aspect", "mouse"].map((name) => gl.getUniformLocation(program, name));
  const pixel = new Uint8Array(4);
  let scale = 1;
  let samples = [];
  canvas.addEventListener("webglcontextlost", lost);
  return {
    size(w, h, ratio) {
      canvas.width = Math.max(1, Math.round(w * ratio * scale));
      canvas.height = Math.max(1, Math.round(h * ratio * scale));
      gl.viewport(0, 0, canvas.width, canvas.height);
      samples = [];
    },
    // Liefert "smaller" oder "stop", wenn die Grafikkarte zu langsam ist
    draw(now, w, h, mx, my) {
      const from = performance.now();
      gl.uniform1f(time, now);
      gl.uniform1f(aspect, w / h);
      gl.uniform2f(mouse, mx, my);
      gl.drawArrays(gl.TRIANGLES, 0, 3);
      if (samples.length >= 7) return "";
      gl.readPixels(0, 0, 1, 1, gl.RGBA, gl.UNSIGNED_BYTE, pixel);
      samples.push(performance.now() - from);
      if (samples.length < 7 || Math.min(...samples) < 11) return "";
      if (scale < 1) return "stop";
      scale = 0.62;
      return "smaller";
    },
    end() {
      canvas.removeEventListener("webglcontextlost", lost);
      gl.getExtension("WEBGL_lose_context")?.loseContext();
    },
  };
}

export function scene(root) {
  const add = (tag, name) => {
    const el = document.createElement(tag);
    el.className = name;
    root.append(el);
    return el;
  };
  add("div", "scene-still");
  const ground = add("canvas", "scene-land");
  const flock = [[0, 34, 0.27, 0.055, 26, 1], [0.42, 47, 0.15, 0.035, 15, 0.75], [0.73, 58, 0.44, 0.045, 11, 0.55]].map((bird) => [sheet(), ...bird]);
  const front = sheet();
  const berth = sheet();
  const shade = add("div", "scene-shade");
  const shadow = shadowPicture();
  const reduce = matchMedia("(prefers-reduced-motion: reduce)");

  let c, w = 0, h = 0, ratio = 1;
  let clock = START, drift = START, last = 0, drawn = 0, fresh = 0, frame = 0, half = false;
  let repeats = [];
  let wanted = true, open = false, away = false, awayTimer = 0;
  let mouseX = 0, mouseY = 0, aimX = 0, aimY = 0;
  let show = 1, quiet = 0;
  let hero = { mode: "in", t: 0 };
  let flight = null;
  let dust = [];

  const dropLand = () => {
    if (!land) return;
    land.end();
    land = null;
    ground.remove();
  };
  let land = landscape(ground, dropLand);
  if (!land) ground.remove();

  // Kleine Flächen, weil WebKit unter Linux nur das Geänderte neu zusammensetzt
  function sheet() {
    const own = add("canvas", "scene-sheet").getContext("2d");
    const { canvas } = own;
    const fit = (width, height) => {
      if (canvas.width === width && canvas.height === height) return;
      Object.assign(canvas, { width, height });
      Object.assign(canvas.style, { width: `${width / ratio}px`, height: `${height / ratio}px` });
    };
    return {
      open(x, y, wide, high) {
        const left = Math.floor(x * ratio), top = Math.floor(y * ratio);
        fit(Math.ceil(wide * ratio), Math.ceil(high * ratio));
        canvas.style.transform = `translate(${left / ratio}px, ${top / ratio}px)`;
        own.setTransform(1, 0, 0, 1, 0, 0);
        own.clearRect(0, 0, canvas.width, canvas.height);
        own.setTransform(ratio, 0, 0, ratio, -left, -top);
        c = own;
      },
      // Auch leer kostet eine große Fläche bei jedem Bild
      close: () => fit(1, 1),
    };
  }

  const moving = () => wanted && !reduce.matches;
  const px = () => h / 700;
  // Das stehende Bild (1,9 zu 1) wächst in breiten Fenstern mit
  const disc = () => MOON.r * (land ? h : Math.max(h, w / 1.9));

  function circle(x, y, r, style, alpha) {
    if (alpha < 0.01 || r < 0.05) return;
    c.globalAlpha = alpha;
    c.fillStyle = style;
    c.beginPath();
    c.arc(x, y, r, 0, TAU);
    c.fill();
  }

  // Weiße Punkte wären auf dem Mond unsichtbar
  function dot(p, r, alpha) {
    const inside = Math.hypot(p[0] - MOON.x * w, p[1] - MOON.y * h) < disc();
    circle(p[0], p[1], r, inside ? "#77829A" : "#FFFFFF", alpha);
  }

  const clear = (x) => smooth(0.36, 0.46, x / w);

  function smallPlanes() {
    const calm = 1 - 0.65 * quiet;
    for (const [own, offset, seconds, height, swing, size, alpha] of flock) {
      const t = (clock / seconds + offset) % 1;
      const path = (v) => [-120 + (w + 240) * v, h * (height - 0.10 * v + swing * Math.sin(v * 11) + swing * 0.4 * Math.sin(v * 23 + 1))];
      const p = path(t);
      if (clear(p[0]) < 0.01) {
        own.close();
        continue;
      }
      const trail = Array.from({ length: 17 }, (_, i) => path(t - i * 0.0085));
      const top = Math.min(...trail.map((dot) => dot[1]));
      own.open(trail[16][0] - 4, top - size, 0.136 * (w + 240) + size + 8, 0.136 * h * (0.1 + 20.2 * swing) + 2 * size);
      for (let i = 1; i <= 16; i++) {
        const [x, y] = trail[i];
        circle(x, y, size * 0.045 * (1 - i / 20) + 0.35, "#FFFFFF", alpha * calm * clear(x) * 0.42 * (1 - i / 17));
      }
      const a = path(t - 0.002), b = path(t + 0.002);
      const angle = Math.atan2(b[1] - a[1], b[0] - a[0]);
      drawPlane(c, { x: p[0], y: p[1], size, turn: angle + NOSE, roll: 0.35 * Math.sin(t * 11 + 1.6), alpha: alpha * calm * clear(p[0]) });
    }
  }

  function rest() {
    const live = moving() ? 1 : 0;
    const t = clock - START;
    return {
      x: MOON.x * w - 0.006 * h + live * h * 0.007 * Math.sin(t * 0.53) - mouseX * 0.016 * h,
      y: MOON.y * h + 0.008 * h + live * h * 0.012 * Math.sin(t * 0.9) - mouseY * 0.010 * h,
      size: disc() * 2.5,
      turn: live * 0.035 * Math.sin(t * 0.47 + 1),
      roll: live * 0.13 * Math.sin(t * 0.71) + mouseX * 0.06,
      pitch: live * 0.06 * Math.sin(t * 0.9 + 1.3),
      alpha: 1,
      lift: 0,
    };
  }

  function heroPose() {
    const at = rest();
    if (hero.mode === "in") {
      const k = 1 - Math.pow(1 - clamp(hero.t / 2.3, 0, 1), 3);
      const line = [[0.22 * w, 0.16 * h], [0.40 * w, 0.62 * h], [at.x - 0.13 * w, at.y + 0.19 * h], [at.x, at.y]];
      const p = bezier(line, k);
      const near = smooth(0.55, 1, k);
      const angle = heading(line, Math.min(k, 0.99));
      return { ...at, x: p[0], y: p[1], size: at.size * mix(0.30, 1, k * k), turn: mix(angle + NOSE, at.turn, near), roll: mix(-0.55, at.roll, near), alpha: clear(p[0]), lift: 1 - near };
    }
    if (hero.mode === "out") {
      const t = clamp(hero.t / 1.02, 0, 1);
      const back = Math.sin(Math.PI * smooth(0, 0.34, t)) * 0.028 * h;
      const k = Math.pow(smooth(0.10, 1.35, t) / smooth(0.10, 1.35, 1), 1.5);
      const line = outLine(at);
      const p = bezier(line, k);
      const angle = heading(line, Math.max(k, 0.01));
      return { ...at, x: p[0] - back * 0.75, y: p[1] + back * 0.65, size: at.size * (1 + 0.30 * k), turn: mix(at.turn, angle + NOSE, smooth(0, 0.15, k)), roll: at.roll - 0.4 * Math.sin(Math.PI * smooth(0, 1, k)), pitch: at.pitch + back / h * 5, lift: k * 3.5, trail: k, line };
    }
    return hero.mode === "rest" ? at : null;
  }

  const outLine = (at) => [[at.x, at.y], [at.x + 0.10 * w, at.y - 0.10 * h], [w * 0.93, h * 0.20], [w + 0.10 * h, -0.36 * h]];

  function bigPlane() {
    const at = heroPose();
    const alpha = at ? at.alpha * show : 0;
    if (hero.mode !== "rest" || alpha < 0.01) berth.close();
    else berth.open(MOON.x * w - 0.72 * at.size - 0.03 * h, MOON.y * h - 0.62 * at.size - 0.015 * h, 1.5 * at.size + 0.05 * h, 1.42 * at.size + 0.05 * h);
    if (alpha < 0.01) return;
    const size = at.size * mix(0.93, 1, show);
    const moon = new Path2D();
    moon.arc(MOON.x * w, MOON.y * h, disc(), 0, TAU);
    const around = new Path2D(moon);
    around.rect(-w, -h, 3 * w, 3 * h);
    for (const [area, dark, far] of [[moon, 0.5, 1], [around, 0.42, 1.7]]) {
      c.save();
      c.clip(area, "evenodd");
      c.globalAlpha = alpha * dark / (1 + 1.6 * at.lift);
      c.translate(at.x + 0.014 * h * far * (1 + at.lift), at.y + 0.040 * h * far * (1 + at.lift));
      c.rotate(at.turn);
      c.scale(size / 100, size / 100);
      c.drawImage(shadow, -80, -80);
      c.restore();
    }
    for (let i = 1; at.trail && i <= 26; i++) {
      const k = at.trail - i * 0.022 - 0.10;
      if (k > 0) dot(bezier(at.line, k), 2.1 * px() * (1 - i / 40), 0.7 * (1 - i / 27) * show);
    }
    drawPlane(c, { ...at, size, alpha });
  }

  function puff(x, y, wide, count, speed) {
    for (let i = 0; i < count; i++) {
      dust.push({ x: x + random(-wide, wide), y: y + random(-0.2, 0.2) * wide, vx: random(-0.7, 1) * speed, vy: random(-1, 0.15) * speed, turn: random(0, TAU), spin: random(-5, 5), size: random(1.4, 3.8) * px(), age: 0, life: random(0.7, 1.7) });
    }
  }

  function scraps(dt) {
    dust = dust.filter((d) => (d.age += dt) < d.life);
    for (const d of dust) {
      const drag = Math.exp(-2.2 * dt);
      d.vx *= drag;
      d.vy = d.vy * drag + 46 * px() * dt;
      d.x += (d.vx + Math.sin(d.age * 6 + d.turn) * 9 * px()) * dt;
      d.y += d.vy * dt;
      d.turn += d.spin * dt;
      c.save();
      c.translate(d.x, d.y);
      c.rotate(d.turn);
      c.scale(1, 0.25 + 0.75 * Math.abs(Math.cos(d.age * 5 + d.spin)));
      c.globalAlpha = 0.85 * smooth(d.life, d.life * 0.45, d.age);
      c.fillStyle = d.spin > 0 ? "#FFFFFF" : "#C3CAD6";
      c.beginPath();
      c.moveTo(-d.size, -d.size * 0.7);
      c.lineTo(d.size, -d.size * 0.5);
      c.lineTo(d.size * 0.5, d.size * 0.8);
      c.fill();
      c.restore();
    }
  }

  function fly(dt) {
    const f = flight;
    const r = f.route;
    f.age += dt;
    if (f.end) f.endAge += dt;
    const before = f.s;
    if (!moving()) {
      f.s = f.goal();
    } else if (f.end === "arrive") {
      const t = clamp(f.endAge / f.rush, 0, 1);
      f.s = mix(f.from, 1, t * t * (2 - t));
    } else if (f.age > 0.12) {
      f.v = clamp(f.v + (15 * (f.goal() - f.s) - 7.6 * f.v) * dt, 0, 1.1);
      f.s = Math.min(1, f.s + f.v * dt);
    }
    if (before < r.first * 0.8 && f.s >= r.first * 0.8) puff(...r.at(f.s), 10 * px(), 9, 90 * px());

    const folding = f.end === "abort" ? smooth(0, 0.55, f.endAge) : 0;
    const arrived = f.end === "arrive" ? Math.max(0, f.endAge - f.rush) : 0;
    const head = moving() ? 1 - Math.pow(1 - clamp(f.age / 1.0, 0, 1), 3) : 1;
    const count = Math.round(r.length / (13.5 * px()));
    for (let i = 1; i < count; i++) {
      const s = i / count;
      const born = clamp((head * 1.08 - s) * 14, 0, 1);
      const left = 1 - smooth(0, 0.3, arrived * 1.7 - s);
      const inRange = smooth(-0.02, 0.02, s - mix(-0.1, f.s, folding)) * smooth(-0.02, 0.02, mix(1.1, f.s, folding) - s);
      const done = smooth(0.012, -0.012, s - f.s);
      const glow = Math.exp(-Math.max(0, f.s - s) * 9) * done;
      const p = r.at(s);
      p[1] += (1 - left) * 9 * px();
      dot(p, mix(1.25, 1.75 + 0.55 * glow, done) * px() * (0.4 + 0.6 * born), mix(0.46, 0.74 + 0.28 * glow, done) * born * left * inRange);
    }

    f.roll += (clamp(-0.6 * r.bend(f.s), -0.6, 0.6) - f.roll) * (moving() ? follow(9, dt) : 1);
    const calm = moving() ? 1 - clamp(f.v * 6, 0, 1) : 0;
    const p = r.at(f.s);
    const fall = f.end === "abort" ? clamp(f.endAge / 0.85, 0, 1) : 0;
    const size = 46 * px() * mix(1, 0.72, smooth(0.6, 1, f.s)) * smooth(0, 0.05, f.s) * (1 - 0.45 * fall);
    drawPlane(c, {
      x: p[0] + fall * 0.035 * h,
      y: p[1] + calm * 3.2 * px() * Math.sin(clock * 2.1) + fall * fall * 0.11 * h,
      size,
      turn: r.angle(f.s) + NOSE + calm * 0.05 * Math.sin(clock * 1.7) + fall * 1.1,
      roll: f.roll + calm * 0.16 * Math.sin(clock * 1.4),
      fold: smooth(0, 0.7, fall) * 1.35,
      alpha: (1 - smooth(0.45, 1, fall)) * (1 - smooth(0, 0.08, arrived)),
    });

    if (f.end === "arrive" && hero.mode === "rest" && f.endAge > f.rush - 0.14) {
      hero = { mode: "out", t: 0 };
      if (show > 0.5) puff(MOON.x * w - 0.05 * h, MOON.y * h + 0.09 * h, 0.05 * h, 16, 150 * px());
    }
    if (arrived > 0.95 || (f.end === "abort" && f.endAge > 0.9)) flight = null;
  }

  const busy = () => flight || dust.length > 0 || hero.mode === "in" || hero.mode === "out";
  const fast = () => busy() && !(flight && !flight.end && flight.age > 1.2 && flight.v < 0.06 && !dust.length && hero.mode === "rest");

  // WebKit verwirft Bilder, die beim Einblenden oder gleich nach einer neuen Größe gezeichnet wurden
  function again() {
    fresh = performance.now() + 700;
    repeats.forEach(clearTimeout);
    repeats = [100, 600].map((wait) => setTimeout(() => frame || paint(0, true), wait));
  }

  function drawLand() {
    if (!land) return;
    const state = land.draw(drift, w, h, mouseX, mouseY);
    if (!ground.classList.contains("on")) {
      ground.classList.add("on");
      again();
    }
    if (state === "stop") dropLand();
    if (state === "smaller") {
      land.size(w, h, ratio);
      drawLand();
    }
  }

  function paint(dt, both, all = true) {
    if (!w || !h) return;
    if (both) drawLand();
    if (all) smallPlanes();
    if (!busy()) front.close();
    else if (flight && flight.end !== "arrive" && hero.mode === "rest") front.open(...flight.route.area);
    else front.open(0, 0, w, h);
    if (flight) fly(dt);
    if (hero.mode === "rest") {
      scraps(dt);
      if (all || hero.t < 0.1) bigPlane();
    } else {
      bigPlane();
      scraps(dt);
    }
  }

  function tick(now) {
    frame = requestAnimationFrame(tick);
    const quick = fast() && !open;
    if (now - last < (quick ? 1000 / 60 - 2 : 1000 / 30 - 4)) return;
    const dt = Math.min((now - last) / 1000, 0.1);
    last = now;
    clock += dt;
    // Jedes Bild der Landschaft kostet das ganze Fenster: im Flug steht sie, sonst treibt sie mit 10 Bildern pro Sekunde
    const steady = quick || open;
    if (!steady) {
      drift += dt;
      mouseX += (aimX - mouseX) * follow(4, dt);
      mouseY += (aimY - mouseY) * follow(4, dt);
    }
    show += ((open ? 0 : 1) - show) * follow(9, dt);
    quiet += ((flight ? 1 : 0) - quiet) * follow(4, dt);
    hero.t += dt;
    if (hero.mode === "in" && hero.t > 2.3) hero = { mode: "rest", t: 0 };
    if (hero.mode === "out" && hero.t > 1.02) hero = { mode: "gone", t: 0 };
    if (hero.mode === "gone" && hero.t > 1.1) hero = { mode: "in", t: 0 };
    const sway = Math.abs(aimX - mouseX) + Math.abs(aimY - mouseY) > 0.004;
    const rate = now < fresh || (sway && !steady) ? 30 : steady ? 0 : 10;
    const both = now - drawn >= 1000 / rate - 4;
    if (both) drawn = now;
    half = quick && !half;
    paint(dt, both, !half);
    // Unter einer offenen Seite ruht alles
    if (open && show < 0.01 && !busy()) {
      cancelAnimationFrame(frame);
      frame = 0;
    }
  }

  function settle() {
    flight = null;
    hero = { mode: "rest", t: 0 };
    dust = [];
    paint(0, true);
  }

  const awake = () => moving() && !away && !document.hidden;

  function run() {
    if (awake()) {
      if (frame) return;
      last = performance.now();
      frame = requestAnimationFrame(tick);
      return;
    }
    cancelAnimationFrame(frame);
    frame = 0;
    if (moving()) return;
    hero = { mode: "rest", t: 0 };
    dust = [];
    show = open ? 0 : 1;
    quiet = 0;
    mouseX = mouseY = 0;
    if (flight?.end) flight = null;
    paint(0, true);
  }

  new ResizeObserver(() => {
    w = root.clientWidth;
    h = root.clientHeight;
    if (!w || !h) return;
    ratio = Math.min(devicePixelRatio || 1, 1.5);
    land?.size(w, h, ratio);
    if (flight) flight.route = route(w, h, flight.x * w, flight.y * h);
    paint(0, true);
    again();
  }).observe(root);

  addEventListener("pointermove", (e) => {
    aimX = clamp((e.clientX / innerWidth) * 2 - 1, -1, 1);
    aimY = clamp((e.clientY / innerHeight) * 2 - 1, -1, 1);
  });
  document.addEventListener("visibilitychange", run);
  reduce.addEventListener("change", run);
  run();

  return {
    motion(on) {
      wanted = on;
      run();
    },

    // Liegt ein anderes Fenster vorne, steht nach kurzer Zeit alles still
    focus(on) {
      clearTimeout(awayTimer);
      const set = () => {
        away = !on;
        run();
      };
      if (on) set();
      else awayTimer = setTimeout(set, 2000);
    },

    page(on) {
      open = on;
      shade.classList.toggle("on", on);
      run();
    },

    // Während eines Flugs verschiebt ein weiterer Aufruf nur den Startpunkt
    takeoff(x, y) {
      if (!w || !h) return;
      const start = { x: x / w, y: y / h, route: route(w, h, x, y) };
      if (flight && !flight.end) {
        Object.assign(flight, start);
      } else {
        flight = { ...start, age: 0, s: 0, v: 0, p: 0, roll: 0, end: "", endAge: 0 };
        flight.goal = function () {
          return mix(this.route.first, this.route.last, this.p);
        };
        if (awake()) puff(x, y, 80 * px(), 26, 210 * px());
      }
      run();
    },

    // Rückwärts fliegt ein Papierflieger nicht
    progress(p) {
      if (!flight || flight.end) return;
      flight.p = Math.max(flight.p, clamp(p || 0, 0, 1));
      if (!moving()) run();
    },

    arrive() {
      const still = !awake();
      if (still) {
        settle();
      } else if (flight && !flight.end) {
        Object.assign(flight, { end: "arrive", endAge: 0, from: flight.s, rush: mix(0.34, 0.56, 1 - flight.s) });
      }
      return new Promise((done) => setTimeout(done, still ? 200 : 1400));
    },

    abort() {
      if (!flight || flight.end) return;
      if (awake()) Object.assign(flight, { end: "abort", endAge: 0 });
      else settle();
    },
  };
}
