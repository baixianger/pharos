/*!
 * blob-avatar v2.2.0 (https://github.com/c0le0ni/blob-avatar)
 * MIT License — Copyright (c) 2026 Michel Coleoni, Coleoni Soluções Digitais
 * Bundled as a classic browser IIFE for Pharos WKWebView/file:// compatibility.
 */
(() => {
  "use strict";
//#region src/engine/contour.ts
var make = (n) => ({
	x: new Float64Array(n),
	y: new Float64Array(n)
});
var size = (c) => c.x.length;
/**
* Turn a dense closed polyline into a contour of n points evenly spaced along its
* length, going clockwise on screen. Even spacing keeps morphs from bunching up.
*
* It starts at the top: the highest point, the one nearest the vertical axis if
* several are as high. A shape with two tops (a heart) would start on one of them
* and turn as it morphs into another, so with `start: 'axis'` it starts on the axis
* instead: at the point nearest it, the highest one if several are as near.
*/
function resample(poly, n, { start: from = "top" } = {}) {
	let area = 0;
	for (let i = 0; i < poly.length; i++) {
		const [x1, y1] = poly[i];
		const [x2, y2] = poly[(i + 1) % poly.length];
		area += x1 * y2 - x2 * y1;
	}
	const pts = area < 0 ? [...poly].reverse() : poly;
	const key = ([x, y]) => from === "axis" ? [Math.abs(x), y] : [y, Math.abs(x)];
	let start = 0;
	for (let i = 1; i < pts.length; i++) {
		const [a, b] = key(pts[i]);
		const [c, d] = key(pts[start]);
		if (a < c - 1e-6 || Math.abs(a - c) <= 1e-6 && b < d) start = i;
	}
	const ring = [...pts.slice(start), ...pts.slice(0, start)];
	const lens = [0];
	for (let i = 1; i <= ring.length; i++) {
		const [ax, ay] = ring[i - 1];
		const [bx, by] = ring[i % ring.length];
		lens.push(lens[i - 1] + Math.hypot(bx - ax, by - ay));
	}
	const total = lens[ring.length];
	const out = make(n);
	let j = 0;
	for (let k = 0; k < n; k++) {
		const d = k / n * total;
		while (j < ring.length - 1 && lens[j + 1] < d) j++;
		const [ax, ay] = ring[j];
		const [bx, by] = ring[(j + 1) % ring.length];
		const seg = lens[j + 1] - lens[j] || 1;
		const t = (d - lens[j]) / seg;
		out.x[k] = ax + (bx - ax) * t;
		out.y[k] = ay + (by - ay) * t;
	}
	return out;
}
function clone(c) {
	return {
		x: new Float64Array(c.x),
		y: new Float64Array(c.y)
	};
}
/** blend a into b by t (both must have the same size) */
function blend(a, b, t, out = make(size(a))) {
	for (let i = 0; i < out.x.length; i++) {
		out.x[i] = a.x[i] + (b.x[i] - a.x[i]) * t;
		out.y[i] = a.y[i] + (b.y[i] - a.y[i]) * t;
	}
	return out;
}
function bounds(c) {
	let x0 = Infinity, y0 = Infinity, x1 = -Infinity, y1 = -Infinity;
	for (let i = 0; i < size(c); i++) {
		x0 = Math.min(x0, c.x[i]);
		x1 = Math.max(x1, c.x[i]);
		y0 = Math.min(y0, c.y[i]);
		y1 = Math.max(y1, c.y[i]);
	}
	return {
		x0,
		y0,
		x1,
		y1,
		w: x1 - x0,
		h: y1 - y0
	};
}
/** a number with at most one decimal, without trailing zeros or "-0" */
var num = (v) => {
	const r = Math.round(v * 10) / 10;
	return (Object.is(r, -0) ? 0 : r).toString();
};
/**
* The SVG path of a contour as smooth cubic curves through every point
* (Catmull-Rom tangents). Always "M + n C + Z", whatever the shape.
*/
function toPath(c, tension = 1) {
	const n = size(c);
	const { x, y } = c;
	const k = tension / 6;
	let d = `M${num(x[0])} ${num(y[0])}`;
	for (let i = 0; i < n; i++) {
		const p0 = (i - 1 + n) % n;
		const p2 = (i + 1) % n;
		const p3 = (i + 2) % n;
		const c1x = x[i] + (x[p2] - x[p0]) * k;
		const c1y = y[i] + (y[p2] - y[p0]) * k;
		const c2x = x[p2] - (x[p3] - x[i]) * k;
		const c2y = y[p2] - (y[p3] - y[i]) * k;
		d += `C${num(c1x)} ${num(c1y)} ${num(c2x)} ${num(c2y)} ${num(x[p2])} ${num(y[p2])}`;
	}
	return d + "Z";
}
/**
* An open line through every point, as smooth cubic curves (the ends use their own
* point as the missing neighbor). Always "M + (n-1) C", for stroked trails.
*/
function toOpenPath(x, y) {
	const n = x.length;
	const at = (i) => Math.max(0, Math.min(n - 1, i));
	let d = `M${num(x[0])} ${num(y[0])}`;
	for (let i = 0; i < n - 1; i++) {
		const a = at(i - 1), b = i + 1, c = at(i + 2);
		d += `C${num(x[i] + (x[b] - x[a]) / 6)} ${num(y[i] + (y[b] - y[a]) / 6)} ${num(x[b] - (x[c] - x[i]) / 6)} ${num(y[b] - (y[c] - y[i]) / 6)} ${num(x[b])} ${num(y[b])}`;
	}
	return d;
}
var cache$1 = /* @__PURE__ */ new Map();
/**
* A capsule `w` wide and 1 tall, centered, with EYE_POINTS points evenly spaced
* along its outline, starting at the top middle and going clockwise on screen.
*/
function capsule(w) {
	const key = Math.round(w * 200) / 200;
	const hit = cache$1.get(key);
	if (hit) return hit;
	const W = Math.max(.05, key), H = 1;
	const r = Math.min(W, H) / 2;
	const sx = W / 2 - r, sy = H / 2 - r;
	const arcLen = Math.PI / 2 * r;
	const parts = [
		sx,
		arcLen,
		2 * sy,
		arcLen,
		2 * sx,
		arcLen,
		2 * sy,
		arcLen,
		sx
	];
	const total = parts.reduce((a, b) => a + b, 0);
	const at = (d) => {
		let s = d;
		if (s <= parts[0]) return [s, -1 / 2];
		s -= parts[0];
		const corner = (cx, cy, a0, u) => {
			const a = a0 + u / r;
			return [cx + r * Math.cos(a), cy + r * Math.sin(a)];
		};
		if (s <= parts[1]) return corner(sx, -sy, -Math.PI / 2, s);
		s -= parts[1];
		if (s <= parts[2]) return [W / 2, -sy + s];
		s -= parts[2];
		if (s <= parts[3]) return corner(sx, sy, 0, s);
		s -= parts[3];
		if (s <= parts[4]) return [sx - s, H / 2];
		s -= parts[4];
		if (s <= parts[5]) return corner(-sx, sy, Math.PI / 2, s);
		s -= parts[5];
		if (s <= parts[6]) return [-W / 2, sy - s];
		s -= parts[6];
		if (s <= parts[7]) return corner(-sx, -sy, Math.PI, s);
		s -= parts[7];
		return [-sx + s, -1 / 2];
	};
	const c = make(28);
	for (let i = 0; i < 28; i++) [c.x[i], c.y[i]] = at(i / 28 * total);
	cache$1.set(key, c);
	return c;
}
/** a circle of radius 1 with EYE_POINTS points: the dots some animations draw */
var disc = (() => {
	const c = make(28);
	for (let i = 0; i < 28; i++) {
		const a = i / 28 * Math.PI * 2;
		c.x[i] = Math.sin(a);
		c.y[i] = -Math.cos(a);
	}
	return c;
})();
//#endregion
//#region src/engine/math.ts
var TAU = Math.PI * 2;
var clamp = (v, lo, hi) => v < lo ? lo : v > hi ? hi : v;
var lerp = (a, b, t) => a + (b - a) * t;
var smooth = (t) => {
	const x = clamp(t, 0, 1);
	return x * x * (3 - 2 * x);
};
/** positive modulo */
var mod = (v, m) => (v % m + m) % m;
var ease = {
	linear: ((t) => t),
	in: ((t) => t * t * t),
	out: ((t) => 1 - (1 - t) ** 3),
	inOut: ((t) => t < .5 ? 4 * t * t * t : 1 - (-2 * t + 2) ** 3 / 2),
	sine: ((t) => .5 - .5 * Math.cos(Math.PI * t)),
	/** overshoots then settles: the "jelly" landing */
	back: ((t) => {
		return 1 + 2.9 * (t - 1) ** 3 + 1.9 * (t - 1) ** 2;
	}),
	/** a damped wobble that ends at 1 */
	spring: ((t) => 1 - Math.exp(-6 * t) * Math.cos(t * 13))
};
//#endregion
//#region src/engine/face.ts
var EXPRESSIONS = [
	"neutral",
	"attentive",
	"focused",
	"surprised",
	"excited",
	"happy",
	"laughing",
	"wink",
	"angry",
	"sad",
	"worried",
	"scared",
	"suspicious",
	"confused",
	"curious",
	"proud",
	"smug",
	"shy",
	"unimpressed",
	"sleepy",
	"pleading",
	"determined",
	"tired",
	"crosseyed",
	"content",
	"dreamy"
];
var E = (x, y, w, h, a, b, c, d) => ({
	x,
	y,
	w,
	h,
	m: [
		a,
		b,
		c,
		d
	]
});
/** one eye open, the other shut in a line: an expression, and the pose of the wink animation */
var WINK = {
	left: E(-.345, -.115, .24, .46, .94, .06, -.1, .99),
	right: E(.205, -.065, .45, .09, .97, .12, -.1, .99)
};
var FACES = {
	neutral: {
		left: E(.188, -.406, .186, .412, .889, -.314, .414, .857),
		right: E(.618, -.51, .186, .412, .667, -.061, .414, .857)
	},
	attentive: {
		left: E(-.212, -.065, .21, .44, .973, -.095, .08, .991),
		right: E(.336, -.106, .21, .44, .937, -.046, .08, .991)
	},
	focused: {
		left: E(-.208, -.029, .28, .2, .969, .133, -.136, .991),
		right: E(.305, -.048, .28, .2, .943, -.124, .133, .991)
	},
	surprised: {
		left: E(-.281, .047, .45, .47, .958, .021, -.008, .998),
		right: E(.369, .051, .45, .47, .928, -.012, -.008, .998)
	},
	excited: {
		left: E(-.239, .234, .4, .56, .958, -.091, .149, .967),
		right: E(.425, .231, .4, .56, .887, .083, -.176, .969)
	},
	happy: {
		left: E(-.203, -.155, .27, .17, .952, .198, -.227, .967),
		right: E(.378, -.152, .27, .17, .894, -.188, .233, .969)
	},
	laughing: {
		left: E(-.236, -.229, .34, .13, .919, .257, -.31, .937),
		right: E(.379, -.232, .34, .13, .86, -.265, .338, .934)
	},
	wink: WINK,
	angry: {
		left: E(-.241, -.114, .34, .15, .841, .47, -.481, .874),
		right: E(.343, -.112, .34, .15, .81, -.464, .472, .878)
	},
	sad: {
		left: E(-.228, .214, .22, .4, .862, -.406, .449, .887),
		right: E(.322, .212, .22, .4, .831, .401, -.452, .89)
	},
	worried: {
		left: E(-.352, -.112, .24, .44, .9, -.314, .258, .943),
		right: E(.315, -.142, .24, .44, .912, .318, -.262, .938)
	},
	scared: {
		left: E(-.322, .318, .4, .6, .945, .12, -.011, .939),
		right: E(.377, .319, .4, .6, .925, -.118, -.011, .939)
	},
	suspicious: {
		left: E(-.073, -.069, .21, .4, .989, -.129, .124, .988),
		right: E(.462, -.127, .22, .15, .877, -.073, .124, .988)
	},
	confused: {
		left: E(-.508, -.09, .2, .44, .851, -.192, .122, .977),
		right: E(.036, -.01, .28, .17, .922, .384, -.382, .923)
	},
	curious: {
		left: E(0, .22, .24, .46, .94, -.332, .339, .916),
		right: E(.532, .075, .2, .38, .783, -.419, .317, .904)
	},
	proud: {
		left: E(-.202, -.279, .3, .15, .939, .214, -.274, .935),
		right: E(.379, -.279, .3, .15, .87, -.215, .313, .935)
	},
	smug: {
		left: E(.04, -.12, .29, .14, .984, -.168, .174, .979),
		right: E(.479, -.14, .27, .13, .873, -.027, .092, .99)
	},
	shy: {
		left: E(-.529, .265, .17, .3, .825, -.054, .191, .961),
		right: E(-.08, .209, .17, .3, .977, -.171, .191, .961)
	},
	unimpressed: {
		left: E(-.616, -.036, .3, .12, .785, -.012, -.012, 1),
		right: E(-.106, -.037, .3, .12, .994, .008, -.012, 1)
	},
	pleading: {
		left: E(-.27, -.16, .36, .6, .99, .06, -.06, .99),
		right: E(.33, -.18, .36, .6, .99, -.06, .06, .99)
	},
	determined: {
		left: E(-.22, -.05, .3, .19, .93, .3, -.31, .95),
		right: E(.32, -.06, .3, .19, .93, -.3, .31, .95)
	},
	tired: {
		left: E(-.24, .14, .3, .12, .95, -.24, .24, .95),
		right: E(.3, .13, .3, .12, .95, .24, -.24, .95)
	},
	crosseyed: {
		left: E(-.13, .02, .2, .42, .97, .12, -.12, .97),
		right: E(.19, .02, .2, .42, .97, -.12, .12, .97)
	},
	content: {
		left: E(-.24, .07, .3, .07, .99, .06, -.06, .99),
		right: E(.3, .07, .3, .07, .99, -.06, .06, .99)
	},
	dreamy: {
		left: E(-.5, -.36, .26, .14, .86, .12, .3, .9),
		right: E(-.02, -.42, .26, .14, .97, .05, .3, .9)
	},
	sleepy: {
		left: E(-.178, .163, .2, .42, .983, -.001, .033, .448),
		right: E(.37, .137, .2, .42, .927, -.041, .033, .448)
	}
};
/** eye poses some animations use */
var STATE_EYES = {
	wink: WINK,
	wide: {
		left: E(-.175, .28, .36, .88, .96, .26, -.22, .93),
		right: E(.435, .385, .36, .88, .87, .05, -.22, .93)
	},
	notification: {
		left: E(-.68, .21, .5, .5, .68, -.13, .24, .97),
		right: E(-.12, .09, .5, .5, .96, -.23, .24, .97)
	},
	egg: {
		left: E(.16, -.34, .16, .39, .88, -.35, .44, .86),
		right: E(.43, -.41, .16, .39, .76, -.19, .44, .86)
	},
	hexa: {
		left: E(.14, -.285, .18, .41, .92, -.32, .37, .9),
		right: E(.55, -.42, .18, .41, .76, -.15, .37, .9)
	},
	play: {
		left: E(-.1, .13, .18, .34, .99, -.07, .09, .99),
		right: E(.35, .09, .18, .34, .92, -.13, .09, .99)
	}
};
function blendEye(a, b, t) {
	if (t <= 0) return a;
	if (t >= 1) return b;
	return {
		x: lerp(a.x, b.x, t),
		y: lerp(a.y, b.y, t),
		w: lerp(a.w, b.w, t),
		h: lerp(a.h, b.h, t),
		m: [
			lerp(a.m[0], b.m[0], t),
			lerp(a.m[1], b.m[1], t),
			lerp(a.m[2], b.m[2], t),
			lerp(a.m[3], b.m[3], t)
		]
	};
}
var blendFace = (a, b, t) => t <= 0 ? a : t >= 1 ? b : {
	left: blendEye(a.left, b.left, t),
	right: blendEye(a.right, b.right, t)
};
/**
* Turn the head: rotate the eye's spot and its capsule's axes on the sphere by yaw
* (around the vertical axis, positive turns the face to the right) and pitch
* (positive turns it up). Returns the moved pose and how far it faces the viewer
* (z: 1 straight ahead, 0 at the rim, below 0 behind).
*/
function turnEye(p, yaw, pitch) {
	const r2 = p.x * p.x + p.y * p.y;
	const z = Math.sqrt(Math.max(.0225, 1 - r2));
	if (!yaw && !pitch) return {
		pose: p,
		z
	};
	const [a, b, c, d] = p.m;
	const t1 = [
		a,
		b,
		-(a * p.x + b * p.y) / z
	];
	const t2 = [
		c,
		d,
		-(c * p.x + d * p.y) / z
	];
	const pos = [
		p.x,
		p.y,
		z
	];
	const rot = (v) => {
		const cy = Math.cos(yaw), sy = Math.sin(yaw), cp = Math.cos(pitch), sp = Math.sin(pitch);
		const x1 = v[0] * cy + v[2] * sy, z1 = -v[0] * sy + v[2] * cy;
		return [
			x1,
			v[1] * cp + z1 * sp,
			-v[1] * sp + z1 * cp
		];
	};
	const q = rot(pos), u = rot(t1), v = rot(t2);
	return {
		pose: {
			...p,
			x: q[0],
			y: q[1],
			m: [
				u[0],
				u[1],
				v[0],
				v[1]
			]
		},
		z: q[2]
	};
}
/**
* The turn (yaw, pitch, as turnEye takes them) that carries a spot on the sphere,
* seen at (x, y), to (tx, ty): the yaw slides it across to tx, then the pitch up or
* down to ty. Exact for a spot on the surface; the targets stay inside the circle.
*/
function turnTo(x, y, tx, ty) {
	const z = Math.sqrt(Math.max(.0225, 1 - x * x - y * y));
	const across = Math.hypot(x, z);
	const yaw = Math.asin(clamp(tx / across, -1, 1)) - Math.atan2(x, z);
	const z1 = Math.sqrt(Math.max(0, across * across - tx * tx));
	return [yaw, Math.asin(clamp(ty / Math.hypot(y, z1), -1, 1)) - Math.atan2(y, z1)];
}
/** where a face looks: the point between its eyes */
var faceCenter = (f) => [(f.left.x + f.right.x) / 2, (f.left.y + f.right.y) / 2];
/**
* The outline of one eye, in body radii: the capsule, squeezed along its own
* height by `open` (1 open, a blink goes down to about 0.43), through the pose's
* matrix, at (cx, cy).
*/
function eyeOutline(p, open, cx = p.x, cy = p.y) {
	const g = capsule(p.w / Math.max(.001, p.h));
	const out = make(28);
	const s = clamp(open, .02, 1);
	const [a, b, c, d] = p.m;
	for (let i = 0; i < 28; i++) {
		const lx = g.x[i] * p.h, ly = g.y[i] * p.h * s;
		out.x[i] = cx + a * lx + c * ly;
		out.y[i] = cy + b * lx + d * ly;
	}
	return out;
}
//#endregion
//#region src/engine/prng.ts
/** 32-bit mix (splitmix-style): a well spread integer for any pair of integers */
function mix(a, b) {
	let x = (a ^ Math.imul(b + 2654435769, 2246822507)) >>> 0;
	x = Math.imul(x ^ x >>> 16, 2146121005) >>> 0;
	x = Math.imul(x ^ x >>> 15, 2221713035) >>> 0;
	return (x ^ x >>> 16) >>> 0;
}
/** a number in [0, 1) from a seed and a key */
var hash = (seed, k) => mix(seed | 0, k | 0) / 4294967296;
//#endregion
//#region src/engine/animations.ts
/** the first fourteen, in their order: the cycle an avatar plays when it names none (see state.ts) */
var CLASSIC_ANIMS = [
	"idle",
	"thinking",
	"wink",
	"wide",
	"alert",
	"notification",
	"exclaim",
	"sleep",
	"egg",
	"hexagon",
	"play",
	"orbit",
	"burst",
	"comet"
];
/** every animation: the classic ones, then gestures, moods and states */
var ANIMS = [
	...CLASSIC_ANIMS,
	"nod",
	"shake",
	"jump",
	"spin",
	"love",
	"party",
	"dizzy",
	"shiver",
	"melt",
	"snooze",
	"rain",
	"loading",
	"check",
	"question"
];
var DEFAULT_DUR = {
	idle: 2.4,
	thinking: 2.6,
	wink: 1.6,
	wide: 1.8,
	alert: 2.4,
	notification: 2.2,
	exclaim: 2,
	sleep: 2.4,
	egg: 1.8,
	hexagon: 1.6,
	play: 2,
	orbit: 3.4,
	burst: 2.6,
	comet: 2.4,
	jump: 1.6,
	spin: 1.6,
	nod: 1.4,
	shake: 1.4,
	love: 2,
	dizzy: 2.2,
	melt: 2.4,
	loading: 2,
	check: 1.8,
	question: 2,
	snooze: 2.6,
	rain: 2.4,
	party: 2,
	shiver: 1.4
};
var rest = () => ({
	tx: 0,
	ty: 0,
	sx: 1,
	sy: 1,
	scale: 1,
	rot: 0,
	anchor: 0,
	yaw: 0,
	pitch: 0,
	eyes: null,
	eyesW: 0,
	expr: null,
	exprW: 0,
	eyeAlpha: 1,
	shut: 0,
	fig: null,
	figW: 0,
	holeX: 0,
	holeY: 0,
	holeR: 0,
	parts: [],
	trails: []
});
/** a pastel hue (55% saturation, 62% lightness) as hex */
function pastel(h) {
	const s = .55, l = .62;
	const k = (n) => (n + h / 30) % 12;
	const a = s * Math.min(l, .38);
	const f = (n) => l - a * Math.max(-1, Math.min(k(n) - 3, 9 - k(n), 1));
	return "#" + [
		f(0),
		f(8),
		f(4)
	].map((v) => Math.round(v * 255).toString(16).padStart(2, "0")).join("");
}
var ramp = (h0, span) => [
	pastel(mod(h0, 360)),
	pastel(mod(h0 + span / 2, 360)),
	pastel(mod(h0 + span, 360))
];
/** 0 before a, 1 after b, eased in between */
var step = (t, a, b) => ease.inOut(clamp((t - a) / (b - a), 0, 1));
/** a spring that settles at 1, overshooting a little */
var pop = (u) => u <= 0 ? 0 : u >= 1 ? 1 : 1 - Math.exp(-7 * u) * Math.cos(u * 11);
/** points around a circle of radius r tilted in 3D, from angle a0 over `span` radians; z tells front from back */
function arc3d(r, tiltAxis, tilt, a0, span, cx = 0, cy = 0) {
	const pts = [];
	const z = [];
	const ca = Math.cos(tiltAxis), sa = Math.sin(tiltAxis), ct = Math.cos(tilt), st = Math.sin(tilt);
	for (let i = 0; i < 18; i++) {
		const a = a0 + span * i / 17;
		const x0 = r * Math.cos(a), y0 = r * Math.sin(a) * ct, z0 = r * Math.sin(a) * st;
		pts.push([cx + x0 * ca - y0 * sa, cy + x0 * sa + y0 * ca]);
		z.push(z0);
	}
	return {
		pts,
		z
	};
}
/** split a 3D arc into the part behind the body and the part in front, as two trails */
function halves(arc, colors, width, alpha) {
	const fill = (keep) => {
		const kept = arc.pts.filter((_, i) => keep(arc.z[i]));
		if (kept.length < 2) return null;
		return Array.from({ length: 18 }, (_, i) => kept[Math.round(i / 17 * (kept.length - 1))]);
	};
	const b = fill((z) => z < 0), f = fill((z) => z >= 0);
	return [{
		pts: b ?? arc.pts,
		colors,
		width,
		alpha: b ? alpha : 0,
		front: false
	}, {
		pts: f ?? arc.pts,
		colors,
		width,
		alpha: f ? alpha : 0,
		front: true
	}];
}
/** half a sine over 0..1, flat outside it */
var wave$1 = (v) => Math.sin(Math.PI * clamp(v, 0, 1));
/** one hop, u from 0 to 1: a squash, the air, a smaller squash on landing (as the click's hop) */
function hop(u, height = .33) {
	const a = clamp((u - .2) / .45, 0, 1);
	const e = .08 * wave$1(a) - .16 * wave$1(u / .22) - .09 * wave$1((u - .65) / .35);
	return {
		sx: 1 - .7 * e,
		sy: 1 + e,
		ty: 4 * height * a * (a - 1),
		anchor: 1
	};
}
/** fades in over the first `a` seconds and out over the last `b` */
var span = (t, d, a = .15, b = .2) => clamp(t / a, 0, 1) * clamp((d - t) / b, 0, 1);
/** the "!": the stem (the body) and its dot below, leaning by rot, the stem's center at (x, y) */
function exclamation(x, y, rot, gap, dotR) {
	return {
		fig: "stem",
		figW: 1,
		rot,
		tx: x,
		ty: y,
		eyeAlpha: 0,
		parts: [{
			x: x - gap * Math.sin(rot),
			y: y + gap * Math.cos(rot),
			r: dotR,
			alpha: 1,
			color: null
		}]
	};
}
var CLIPS = {
	idle: () => ({}),
	thinking: (t) => {
		const order = [
			2,
			0,
			1
		];
		const k = Math.floor((t + .23) / .5);
		const into = smooth((t + .23 - k * .5) / .13);
		const now = order[mod(k, 3)], before = order[mod(k - 1, 3)];
		const act = (j) => (j === now ? k === 0 ? 1 : into : 0) + (j === before && k > 0 ? 1 - into : 0);
		const r = (j) => lerp(.164, .207, act(j));
		const o = (j) => lerp(.55, 1, act(j));
		return {
			fig: "circle",
			figW: 1,
			scale: r(1),
			eyeAlpha: 0,
			parts: [{
				x: -.555,
				y: 0,
				r: r(0),
				alpha: o(0),
				color: null
			}, {
				x: .54,
				y: 0,
				r: r(2),
				alpha: o(2),
				color: null
			}]
		};
	},
	wink: () => ({
		eyes: STATE_EYES.wink,
		eyesW: 1
	}),
	wide: () => ({
		eyes: STATE_EYES.wide,
		eyesW: 1
	}),
	alert: (t, d) => {
		const k = d / 2.4;
		return exclamation(lerp(lerp(-.07, .73, step(t, .5 * k, 1.4 * k)), .1, step(t, 1.6 * k, 2 * k)), -.33, .305, .6, .12);
	},
	notification: (t) => {
		const p = pop(t / .3);
		return {
			eyes: STATE_EYES.notification,
			eyesW: 1,
			holeX: .75,
			holeY: -.67,
			holeR: .205 * p,
			parts: [{
				x: .75,
				y: -.67,
				r: .15 * p,
				alpha: clamp(p * 4, 0, 1),
				color: "#2496e8"
			}]
		};
	},
	exclaim: () => exclamation(0, -.215, 0, .745, .11),
	sleep: (t) => ({
		fig: "circle",
		figW: 1,
		scale: .16,
		ty: .11 - .19 * Math.cos(TAU * (t - .47) / .6),
		eyeAlpha: 0
	}),
	egg: () => ({
		fig: "egg",
		figW: 1,
		eyes: STATE_EYES.egg,
		eyesW: 1
	}),
	hexagon: () => ({
		fig: "hexa",
		figW: 1,
		eyes: STATE_EYES.hexa,
		eyesW: 1
	}),
	play: (t, d) => {
		const w = clamp(t / .15, 0, 1) * clamp((d - t) / .2, 0, 1);
		const head = Math.PI * (t - .1) / 1.05;
		const trails = [
			0,
			1,
			2,
			3
		].flatMap((k) => halves(arc3d(1.1 + .15 * k, -.5, 1.45, head - 1.55, 1.55, .02, .05), ramp(95 + 62 * k, 100), .05, w));
		return {
			fig: "play",
			figW: 1,
			eyes: STATE_EYES.play,
			eyesW: 1,
			trails
		};
	},
	orbit: (t, d) => {
		const trails = [
			0,
			1,
			2,
			3,
			4,
			5
		].flatMap((k) => {
			const w = smooth((t - .15 - .08 * k) / .25) * clamp((d - t) / .3, 0, 1);
			const axis = k * Math.PI / 6 + .3 * t;
			const colors = ramp(4 + 60 * k, 62);
			const back = arc3d(1.37, axis, 1.25, Math.PI, Math.PI, 0, .03);
			const front = arc3d(1.37, axis, 1.25, 0, Math.PI, 0, .03);
			return [{
				pts: back.pts,
				colors,
				width: .055,
				alpha: w,
				front: false
			}, {
				pts: front.pts,
				colors,
				width: .055,
				alpha: w,
				front: true
			}];
		});
		const spin = smooth(t / .3) * smooth((d - t) / .4);
		const a = -9.1 * t * spin;
		return {
			fig: "play",
			figW: 1,
			eyes: STATE_EYES.play,
			eyesW: 1,
			rot: a,
			yaw: -a * .5,
			trails
		};
	},
	burst: (t, d, seed) => {
		const k = d / 2.6;
		const back = step(t, 1.75 * k, 2.1 * k);
		const parts = [
			0,
			1,
			2
		].map((i) => {
			const n = Math.floor((t - .1 - .15 * i) / .45);
			const u = (t - .1 - .15 * i - n * .45) / .45;
			const live = n >= 0 && t < 1.55 * k;
			const a = hash(seed, i * 31 + n) * TAU;
			const r = lerp(.55, .08, ease.in(u));
			return {
				x: Math.sin(a) * r,
				y: -Math.cos(a) * r,
				r: lerp(.04, .07, u),
				alpha: live ? smooth(u * 4) * (1 - smooth((u - .85) / .15)) : 0,
				color: null
			};
		});
		return {
			fig: "circle",
			figW: 1 - back,
			scale: lerp(.165, 1, back),
			eyeAlpha: back,
			parts
		};
	},
	comet: (t, d) => {
		const k = d / 2.4;
		const back = step(t, 1.85 * k, 2.05 * k);
		const on = smooth((t - .12) / .15) * (1 - smooth((t - 1.8 * k) / (.12 * k)));
		const head = 2.2 + (t - .27) * TAU / 1.65;
		const trails = [
			0,
			1,
			2,
			3
		].flatMap((i) => halves(arc3d(.82, .54, 1.45, head - 1.3, 1.3, 0, .02 + .04 * (i - 1.5)), ramp(4 + 88 * i, 85), .095, on));
		return {
			fig: "circle",
			figW: 1 - back,
			scale: lerp(.13, 1, back),
			eyeAlpha: back,
			ty: .02 * (1 - back),
			trails
		};
	},
	jump: (t, d) => {
		const u = t % (d / 2) / (d / 2);
		return {
			...hop(u),
			pitch: -.25 * wave$1((u - .2) / .45)
		};
	},
	spin: (t) => {
		const a = TAU * ease.inOut(clamp((t - .15) / 1.15, 0, 1));
		return {
			yaw: a,
			sx: .8 + .2 * Math.abs(Math.cos(a)),
			ty: -.06 * wave$1((t - .15) / 1.15)
		};
	},
	nod: (t) => {
		const u = clamp((t - .1) / 1, 0, 1);
		const n = Math.sin(TAU * 2 * u) * wave$1(u);
		return {
			pitch: .38 * Math.max(0, n) - .12 * Math.max(0, -n),
			ty: .03 * Math.max(0, n),
			sy: 1 - .03 * Math.max(0, n),
			anchor: 1
		};
	},
	shake: (t) => {
		const u = clamp((t - .1) / 1.1, 0, 1);
		const n = Math.sin(TAU * 3 * u) * (1 - u) * smooth(u * 6);
		return {
			yaw: .5 * n,
			tx: .03 * n,
			rot: .03 * n
		};
	},
	love: (t) => {
		const b = t % 1;
		return {
			fig: "heart",
			figW: 1,
			scale: 1 + (.09 * wave$1(b / .16) + .06 * wave$1((b - .22) / .18)),
			expr: "happy",
			exprW: 1
		};
	},
	dizzy: (t, d) => {
		const w = span(t, d, .3, .3);
		const a = TAU * 1.4 * t;
		return {
			yaw: .32 * Math.cos(a) * w,
			pitch: .26 * Math.sin(a) * w,
			rot: .12 * Math.sin(TAU * .7 * t) * w,
			tx: .05 * Math.sin(TAU * .7 * t) * w,
			expr: "confused",
			exprW: .6
		};
	},
	melt: (t, d) => {
		const down = step(t, .1, .8) * (1 - pop(clamp((t - (d - .65)) / .65, 0, 1)));
		return {
			sy: 1 - .42 * down,
			sx: 1 + .32 * down,
			anchor: 1,
			shut: .4 * down,
			pitch: .2 * down
		};
	},
	loading: (t, d) => {
		const w = span(t, d, .2, .25);
		const head = TAU * t / .9 - Math.PI / 2;
		const len = 1.1 + .8 * Math.sin(TAU * t / 1.8);
		return {
			trails: halves(arc3d(1.28, 0, .35, head - len, len, 0, 0), ramp(70, 60), .075, w),
			yaw: .22 * Math.cos(head) * w,
			pitch: .16 * Math.sin(head) * w
		};
	},
	check: (t) => ({
		fig: "check",
		figW: 1,
		eyeAlpha: 0,
		scale: lerp(.7, 1, pop(t / .45)),
		rot: -.08 * (1 - pop(t / .45))
	}),
	question: (t) => {
		const r = .14 * Math.sin(TAU * .6 * t);
		return {
			fig: "hook",
			figW: 1,
			eyeAlpha: 0,
			rot: r,
			ty: -.1,
			parts: [{
				x: .02 - .9 * Math.sin(r),
				y: -.1 + .9 * Math.cos(r),
				r: .13,
				alpha: 1,
				color: null
			}]
		};
	},
	snooze: (t) => {
		const breath = Math.sin(TAU * t / 1.3);
		const parts = [
			0,
			1,
			2
		].map((i) => {
			const u = mod((t - .43 * i) / 1.3, 1);
			return {
				x: .62 + .38 * u,
				y: -.72 - .62 * u,
				r: lerp(.045, .12, u),
				alpha: smooth(u * 5) * (1 - smooth((u - .7) / .3)),
				color: null
			};
		});
		return {
			shut: .88,
			sy: 1 + .035 * breath,
			sx: 1 - .02 * breath,
			anchor: 1,
			pitch: .12,
			parts
		};
	},
	rain: (t) => {
		const parts = [
			0,
			1,
			2
		].map((i) => {
			const u = mod((t - .27 * i) / .8, 1);
			return {
				x: [
					-.42,
					.06,
					.5
				][i],
				y: lerp(.8, 1.55, ease.in(u)),
				r: .075,
				alpha: smooth(u * 6) * (1 - smooth((u - .75) / .25)),
				color: "#5aaaf2"
			};
		});
		return {
			fig: "cloud",
			figW: 1,
			expr: "sad",
			exprW: 1,
			ty: -.12 + .03 * Math.sin(TAU * t / 1.2),
			parts
		};
	},
	party: (t) => {
		const trails = Array.from({ length: 12 }, (_, k) => {
			const a = k * TAU / 12 + .2 * (k % 2);
			const u = clamp((t - .35 - .03 * (k % 3)) / .9, 0, 1);
			const r0 = lerp(1.05, 1.5, ease.out(u)), r1 = r0 + .32 * (1 - u * .6);
			return {
				pts: Array.from({ length: 18 }, (_, i) => {
					const r = lerp(r0, r1, i / 17);
					const bend = .18 * (i / 17) * (k % 2 ? 1 : -1);
					return [r * Math.sin(a + bend), -r * Math.cos(a + bend) + .05];
				}),
				colors: ramp(10 + 30 * k, 50),
				width: .06,
				alpha: u > 0 ? wave$1(u) : 0,
				front: k % 2 === 1
			};
		});
		return {
			...hop(clamp(t / .9, 0, 1)),
			expr: "excited",
			exprW: 1,
			trails
		};
	},
	shiver: (t, d) => {
		const w = span(t, d, .15, .2);
		return {
			tx: .028 * Math.sin(TAU * 13 * t) * w,
			rot: .025 * Math.sin(TAU * 9 * t + 1) * w,
			sx: 1 - .03 * w,
			sy: 1 - .04 * w,
			anchor: 1,
			expr: "scared",
			exprW: 1
		};
	}
};
function clipPose(anim, t, d, seed) {
	return {
		...rest(),
		...CLIPS[anim](clamp(t, 0, d), d, seed)
	};
}
//#endregion
//#region src/engine/color.ts
var isHex = (s) => typeof s === "string" && /^#?[0-9a-f]{6}$/i.test(s);
function toRgb(hex) {
	const h = hex.replace("#", "");
	return [
		parseInt(h.slice(0, 2), 16),
		parseInt(h.slice(2, 4), 16),
		parseInt(h.slice(4, 6), 16)
	];
}
var lin = (v) => (v /= 255) <= .04045 ? v / 12.92 : ((v + .055) / 1.055) ** 2.4;
function toLab([r, g, b]) {
	const [R, G, B] = [
		lin(r),
		lin(g),
		lin(b)
	];
	const l = Math.cbrt(.4122214708 * R + .5363325363 * G + .0514459929 * B);
	const m = Math.cbrt(.2119034982 * R + .6806995451 * G + .1073969566 * B);
	const s = Math.cbrt(.0883024619 * R + .2817188376 * G + .6299787005 * B);
	return [
		.2104542553 * l + .793617785 * m - .0040720468 * s,
		1.9779984951 * l - 2.428592205 * m + .4505937099 * s,
		.0259040371 * l + .7827717662 * m - .808675766 * s
	];
}
/** perceived lightness 0..1 */
var lightness = (hex) => toLab(toRgb(hex))[0];
/** eyes that read on this body: near-black on light bodies, near-white on dark ones */
var autoEyeColor = (body) => lightness(body) > .86 ? "#141416" : "#ffffff";
/** in rows of four: round, geometric, organic, creatures, then the rest */
var SHAPES = [
	"circle",
	"pebble",
	"squircle",
	"capsule",
	"triangle",
	"diamond",
	"hexagon",
	"star",
	"cloud",
	"droplet",
	"heart",
	"ghost",
	"cat",
	"bear",
	"bunny",
	"amoeba",
	"flower",
	"clover",
	"leaf",
	"gem",
	"bubble"
];
/** a polar outline: angle 0 at the top, clockwise on screen */
function polar(r, samples = 720) {
	return Array.from({ length: samples }, (_, i) => {
		const a = i / samples * TAU;
		const rr = r(a);
		return [rr * Math.sin(a), -rr * Math.cos(a)];
	});
}
/** a radius from a short Fourier series: [a0, a1, b1, a2, b2, ...] over the angle from the top */
var series = (c) => (a) => {
	let r = c[0];
	for (let k = 1; 2 * k <= c.length; k++) r += c[2 * k - 1] * Math.cos(k * a) + (c[2 * k] ?? 0) * Math.sin(k * a);
	return r;
};
/** distance from the origin to the far edge of a union of circles, along an angle */
function unionRay(circles, a) {
	const dx = Math.sin(a), dy = -Math.cos(a);
	let best = 0;
	for (const [cx, cy, r] of circles) {
		const b = dx * cx + dy * cy;
		const disc = b * b - (cx * cx + cy * cy - r * r);
		if (disc >= 0) best = Math.max(best, b + Math.sqrt(disc));
	}
	return best;
}
/** a radius from cosines only (shapes symmetric left to right): [a0, a1, a2, ...] */
var cosines = (c) => (a) => c.reduce((r, v, k) => r + v * Math.cos(k * a), 0);
/** a polygon with every corner replaced by a circular arc of the given radius */
function roundedPolygon(verts, radius, perCorner = 24) {
	const pts = [];
	const n = verts.length;
	for (let i = 0; i < n; i++) {
		const [px, py] = verts[(i - 1 + n) % n];
		const [cx, cy] = verts[i];
		const [nx, ny] = verts[(i + 1) % n];
		const la = Math.hypot(px - cx, py - cy), lb = Math.hypot(nx - cx, ny - cy);
		const ux = (px - cx) / la, uy = (py - cy) / la, vx = (nx - cx) / lb, vy = (ny - cy) / lb;
		const half = Math.acos(Math.max(-1, Math.min(1, ux * vx + uy * vy))) / 2;
		const cut = Math.min(radius / Math.tan(half), la / 2, lb / 2);
		const r = cut * Math.tan(half);
		const bx = ux + vx, by = uy + vy;
		const bl = Math.hypot(bx, by) || 1;
		const dist = r / Math.sin(half);
		const ox = cx + bx / bl * dist, oy = cy + by / bl * dist;
		const a0 = Math.atan2(cy + uy * cut - oy, cx + ux * cut - ox);
		let da = Math.atan2(cy + vy * cut - oy, cx + vx * cut - ox) - a0;
		while (da > Math.PI) da -= TAU;
		while (da < -Math.PI) da += TAU;
		for (let k = 0; k <= perCorner; k++) pts.push([ox + r * Math.cos(a0 + da * k / perCorner), oy + r * Math.sin(a0 + da * k / perCorner)]);
	}
	return pts;
}
/** the hull of two circles on the vertical axis: radius rt on top, rb at the bottom, h tall in all */
function taper(rt, rb, h, n = 360) {
	const yt = -h / 2 + rt, yb = h / 2 - rb;
	const a = Math.asin((rt - rb) / (yb - yt));
	const pts = [];
	for (let i = 0; i <= n / 2; i++) {
		const t = Math.PI - a + (Math.PI + 2 * a) * i / (n / 2);
		pts.push([rt * Math.cos(t), yt + rt * Math.sin(t)]);
	}
	for (let i = 0; i <= n / 2; i++) {
		const t = -a + (Math.PI + 2 * a) * i / (n / 2);
		pts.push([rb * Math.cos(t), yb + rb * Math.sin(t)]);
	}
	return pts;
}
/** a stadium (a rectangle with fully round ends), w wide and h tall */
var stadium = (w, h) => roundedPolygon([
	[-w / 2, -h / 2],
	[w / 2, -h / 2],
	[w / 2, h / 2],
	[-w / 2, h / 2]
], Math.min(w, h) / 2 * .999);
/** n corners on a circle of radius R, the first at the top, turned by `turn` */
var regular = (n, R, turn = 0) => Array.from({ length: n }, (_, i) => [R * Math.sin(turn + i * TAU / n), -R * Math.cos(turn + i * TAU / n)]);
/**
* The classic heart curve, y down, scaled by s. Its point is softened (a power p of
* sin where the curve has 3) and its cleft made shallower (a bump of d, as narrow as
* m makes it, lifts the top), so the face sits clearly below the cleft.
*/
function heartCurve(p, s, d, m, samples = 1440) {
	return Array.from({ length: samples }, (_, i) => {
		const t = i / samples * TAU;
		const x = 16 * Math.sign(Math.sin(t)) * Math.abs(Math.sin(t)) ** p;
		const y = -(13 * Math.cos(t) - 5 * Math.cos(2 * t) - 2 * Math.cos(3 * t) - Math.cos(4 * t) + d * Math.cos(t / 2) ** (2 * m));
		return [x * s, y * s];
	});
}
/** a dome of radius r on straight sides, down to a hem of three scallops that hang amp below it */
function ghostOutline(r, top, hem, amp) {
	const pts = [];
	for (let i = 0; i <= 180; i++) pts.push([-r * Math.cos(Math.PI * i / 180), top - r * Math.sin(Math.PI * i / 180)]);
	for (let i = 0; i <= 360; i++) pts.push([r - 2 * r * i / 360, hem + amp * Math.abs(Math.sin(3 * Math.PI * i / 360))]);
	return pts;
}
/** a circle as a dense outline */
var ring = (cx, cy, r, n = 360) => Array.from({ length: n }, (_, i) => [cx + r * Math.sin(i / n * TAU), cy - r * Math.cos(i / n * TAU)]);
/** an outline turned by `a` radians (clockwise on screen) around the origin, then moved */
var place = (pts, a, dx = 0, dy = 0) => pts.map(([x, y]) => [x * Math.cos(a) - y * Math.sin(a) + dx, x * Math.sin(a) + y * Math.cos(a) + dy]);
/**
* A thick line along a path, as an outline: both sides offset by half the width
* (mitred at the bends) and a round cap at each end.
*/
function stroke(path, half, cap = 24) {
	const n = path.length;
	const side = (sign) => path.map((p, i) => {
		const a = path[Math.max(0, i - 1)], b = path[Math.min(n - 1, i + 1)];
		const n1 = norm(i > 0 ? [p[1] - a[1], a[0] - p[0]] : [b[1] - p[1], p[0] - b[0]]);
		const n2 = norm(i < n - 1 ? [b[1] - p[1], p[0] - b[0]] : n1);
		const m = norm([n1[0] + n2[0], n1[1] + n2[1]]);
		const k = half / Math.max(.35, m[0] * n1[0] + m[1] * n1[1]);
		return [p[0] + sign * m[0] * k, p[1] + sign * m[1] * k];
	});
	const left = side(1), right = side(-1).reverse();
	const arc = (c, from) => {
		const a0 = Math.atan2(from[1] - c[1], from[0] - c[0]);
		return Array.from({ length: cap }, (_, i) => [c[0] + half * Math.cos(a0 + Math.PI * (i + 1) / (cap + 1)), c[1] + half * Math.sin(a0 + Math.PI * (i + 1) / (cap + 1))]);
	};
	return [
		...left,
		...arc(path[n - 1], left[n - 1]),
		...right,
		...arc(path[0], right[n - 1])
	];
}
var norm = (v) => {
	const l = Math.hypot(v[0], v[1]) || 1;
	return [v[0] / l, v[1] / l];
};
var disk = (cx, cy, r) => (x, y) => Math.hypot(x - cx, y - cy) - r;
/** a capsule: a segment from (ax, ay) to (bx, by), r around it */
var pill = (ax, ay, bx, by, r) => (x, y) => {
	const ex = bx - ax, ey = by - ay, wx = x - ax, wy = y - ay;
	const t = Math.max(0, Math.min(1, (wx * ex + wy * ey) / (ex * ex + ey * ey)));
	return Math.hypot(wx - ex * t, wy - ey * t) - r;
};
/** a polygon grown by r all round, so its corners are arcs of radius r */
var grown = (v, r) => (x, y) => {
	let d = Infinity, inside = false;
	for (let i = 0, j = v.length - 1; i < v.length; j = i++) {
		const [ax, ay] = v[j], [bx, by] = v[i];
		const ex = bx - ax, ey = by - ay, wx = x - ax, wy = y - ay;
		const t = Math.max(0, Math.min(1, (wx * ex + wy * ey) / (ex * ex + ey * ey)));
		d = Math.min(d, Math.hypot(wx - ex * t, wy - ey * t));
		if (ay > y !== by > y && x < (bx - ax) * (y - ay) / (by - ay) + ax) inside = !inside;
	}
	return (inside ? -d : d) - r;
};
/** the parts as one, each crease between two of them rounded over about k */
var joined = (k, ...parts) => (x, y) => parts.reduce((a, f) => {
	const b = f(x, y);
	const h = Math.max(k - Math.abs(a - b), 0) / k;
	return Math.min(a, b) - h * h * k / 4;
}, Infinity);
/** the outline of a field, as seen from the origin: along each ray, the last point inside */
var traced = (f) => polar((a) => {
	const dx = Math.sin(a), dy = -Math.cos(a);
	let r = 1.8;
	while (r > 0 && f(r * dx, r * dy) > 0) r -= .01;
	let lo = r, hi = r + .01;
	for (let i = 0; i < 24; i++) {
		const mid = (lo + hi) / 2;
		if (f(mid * dx, mid * dy) > 0) hi = mid;
		else lo = mid;
	}
	return lo;
}, 1440);
/** the heads of the shapes with ears, where the eyes go */
var catHead = () => ring(0, .15, .95);
var bunnyHead = () => ring(0, .32, .82);
var OUTLINES = {
	circle: () => polar(() => 1),
	pebble: () => polar(series([
		.9328,
		.0221,
		.01,
		-.0585,
		.0325,
		-.0297,
		.0163,
		-.0015,
		-2e-4
	])),
	squircle: () => polar((a) => ((Math.abs(Math.sin(a)) / .959) ** 4.179 + (Math.abs(Math.cos(a)) / .9552) ** 4.179) ** (-1 / 4.179)),
	capsule: () => stadium(2.0778, 1.2438),
	triangle: () => roundedPolygon([
		[0, -1.5296],
		[1.2656, .647],
		[-1.2656, .647]
	], .3402),
	diamond: () => roundedPolygon([
		[0, -1.2],
		[1, 0],
		[0, 1.2],
		[-1, 0]
	], .3),
	hexagon: () => roundedPolygon([
		[-.5401, -.9368],
		[.5401, -.9368],
		[1.0802, 0],
		[.5401, .9368],
		[-.5401, .9368],
		[-1.0802, 0]
	], .2598),
	star: () => roundedPolygon(regular(10, 1).map(([x, y], i) => [x * (i % 2 ? .66 : 1.2), y * (i % 2 ? .66 : 1.2)]), .18),
	cloud: () => polar((a) => unionRay([
		[
			.4723,
			.1392,
			.4949
		],
		[
			.03,
			.2334,
			.6002
		],
		[
			-.4322,
			.139,
			.535
		],
		[
			-.2296,
			-.3544,
			.4792
		],
		[
			.3097,
			-.2956,
			.4386
		]
	], a), 1440),
	droplet: () => polar(cosines([
		.7341,
		-.1584,
		.1602,
		.0675,
		.0383,
		.0278,
		.0236,
		.0189,
		.014,
		.0109,
		.0095,
		.0083,
		.0067,
		.0055,
		.005,
		.0044,
		.0038,
		.0032,
		.003,
		.0027,
		.0024
	]), 1440),
	heart: () => heartCurve(2.5, .062, 4, 8),
	ghost: () => ghostOutline(.86, -.13, .77, .2),
	cat: () => traced(joined(.09, disk(0, .15, .95), grown([
		[-.66, -.36],
		[-.76, -.94],
		[-.26, -.68]
	], .09), grown([
		[.66, -.36],
		[.76, -.94],
		[.26, -.68]
	], .09))),
	bear: () => traced(joined(.14, disk(0, .15, .95), disk(-.68, -.6, .33), disk(.68, -.6, .33))),
	bunny: () => traced(joined(.14, disk(0, .32, .82), pill(-.27, -.16, -.4, -.8, .18), pill(.27, -.16, .4, -.8, .18))),
	flower: () => traced(joined(.1, disk(0, 0, .74), ...Array.from({ length: 6 }, (_, i) => disk(.66 * Math.sin(i * TAU / 6), -.66 * Math.cos(i * TAU / 6), .4)))),
	bubble: () => traced(joined(.14, grown([
		[-.52, -.34],
		[.52, -.34],
		[.52, .24],
		[-.52, .24]
	], .48), grown([
		[-.7, .36],
		[-.3, .6],
		[-.76, 1.04]
	], .06))),
	amoeba: () => polar((a) => .93 + .075 * Math.cos(2 * a + .7) + .065 * Math.sin(3 * a + .2) + .035 * Math.cos(5 * a + 1.3)),
	gem: () => roundedPolygon([
		[-.56, -.88],
		[.56, -.88],
		[1.06, -.3],
		[0, 1.08],
		[-1.06, -.3]
	], .16),
	clover: () => traced(joined(.12, disk(-.43, -.43, .53), disk(.43, -.43, .53), disk(.43, .43, .53), disk(-.43, .43, .53))),
	leaf: () => place([...ring(.36, 0, 1.11, 720).filter(([x]) => x <= .001), ...ring(-.36, 0, 1.11, 720).filter(([x]) => x >= -.001)].sort((p, q) => Math.atan2(p[0], -p[1]) - Math.atan2(q[0], -q[1])), .55),
	egg: () => polar(series([
		.8993,
		-.0294,
		-.0022,
		.0888,
		-.0056,
		.0221,
		-.0024,
		.013,
		-.0016
	])),
	hexa: () => roundedPolygon(regular(6, 1.0483, -.0273), .3179),
	play: () => roundedPolygon(regular(3, 1.3965, .104).map(([x, y]) => [x, y * 1.0083]), .277),
	stem: () => taper(.131, .085, .84),
	check: () => stroke([
		[-.7, -.02],
		[-.22, .46],
		[.74, -.52]
	], .21),
	hook: () => stroke([...Array.from({ length: 28 }, (_, i) => {
		const a = -2.5 + i / 27 * 3.6;
		return [.4 * Math.cos(a), -.3 + .4 * Math.sin(a)];
	}), [.02, .28]], .17)
};
/** where each outline starts: the top, or where it crosses the vertical axis (shapes with two tops) */
var START = { heart: "axis" };
/**
* How much lower than the middle of its box a shape sits, in body radii. The lobes
* make a heart heavy on top: centered on its box it floats high, and big eyes land
* low, where it narrows. It sits halfway to its center of area instead.
*/
var DROP = { heart: .09 };
/** shapes whose face is only part of them (a head with ears): the eyes fit in that part */
var FACE = {
	cat: catHead,
	bear: catHead,
	bunny: bunnyHead
};
/** how big the face is beside the circle's: the eyes are drawn that much smaller, so a small head keeps its eyes in proportion */
var FACE_SIZE = {
	cat: .95,
	bear: .95,
	bunny: .82
};
var faceSize = (shape) => FACE_SIZE[shape] ?? 1;
var cache = /* @__PURE__ */ new Map();
/** how far each outline was moved to center it on its box */
var offsets = /* @__PURE__ */ new Map();
/** a shape's or figure's contour, centered on its box */
function shapeContour(fig) {
	const hit = cache.get(fig);
	if (hit) return hit;
	const c = resample(OUTLINES[fig](), 56, { start: START[fig] });
	const b = bounds(c);
	const cx = (b.x0 + b.x1) / 2, cy = (b.y0 + b.y1) / 2 - (DROP[fig] ?? 0);
	for (let i = 0; i < 56; i++) {
		c.x[i] -= cx;
		c.y[i] -= cy;
	}
	cache.set(fig, c);
	offsets.set(fig, [cx, cy]);
	return c;
}
/** the part of a shape the eyes fit in, in the shape's own place: the whole shape, or its head */
function faceContour(shape) {
	const head = FACE[shape];
	if (!head) return shapeContour(shape);
	shapeContour(shape);
	const [cx, cy] = offsets.get(shape);
	const c = resample(head(), 56);
	for (let i = 0; i < 56; i++) {
		c.x[i] -= cx;
		c.y[i] -= cy;
	}
	return c;
}
var RAYS = 128;
var reach = /* @__PURE__ */ new Map();
/** how far the edge of the shape's face is from its center along an angle (0 = up, clockwise), in body radii */
function edgeAt(shape, angle) {
	let table = reach.get(shape);
	if (!table) {
		const c = faceContour(shape);
		const n = c.x.length;
		table = new Float64Array(RAYS);
		for (let i = 0; i < RAYS; i++) {
			const a = i / RAYS * TAU, dx = Math.sin(a), dy = -Math.cos(a);
			let best = 0;
			for (let k = 0; k < n; k++) {
				const x1 = c.x[k], y1 = c.y[k], x2 = c.x[(k + 1) % n], y2 = c.y[(k + 1) % n];
				const ex = x2 - x1, ey = y2 - y1, den = dx * ey - dy * ex;
				if (Math.abs(den) < 1e-12) continue;
				const t = (x1 * ey - y1 * ex) / den, u = (x1 * dy - y1 * dx) / den;
				if (t > 0 && u >= -1e-9 && u <= 1 + 1e-9) best = Math.max(best, t);
			}
			table[i] = best;
		}
		reach.set(shape, table);
	}
	const f = angle / TAU * RAYS % RAYS;
	const i = Math.floor(f < 0 ? f + RAYS : f);
	const u = (f < 0 ? f + RAYS : f) - i;
	return table[i] * (1 - u) + table[(i + 1) % RAYS] * u;
}
var DEFAULT_STATE = {
	v: 2,
	shape: "circle",
	color: "#aefa0e",
	expression: "neutral",
	cycle: CLASSIC_ANIMS.map((anim) => ({
		anim,
		dur: DEFAULT_DUR[anim]
	})),
	seed: 1
};
var cloneState = (s) => ({
	...s,
	cycle: s.cycle.map((c) => ({ ...c }))
});
var loopLength = (s) => s.cycle.reduce((n, c) => n + c.dur, 0);
//#endregion
//#region src/engine/motion.ts
var NUMERIC = [
	"tx",
	"ty",
	"sx",
	"sy",
	"scale",
	"rot",
	"anchor",
	"yaw",
	"pitch",
	"eyeAlpha",
	"shut",
	"holeX",
	"holeY",
	"holeR"
];
/** how long one animation takes to turn into the next */
var XFADE = .3;
/** the turn eases out like a quick spring: most of it in the first tenth of a second */
var xfade = (u) => (1 - Math.exp(-u / .075)) / (1 - Math.exp(-4));
/** a period close to `p` that fits a whole number of times in the loop */
var fit = (p, loop) => loop > 0 ? loop / Math.max(1, Math.round(loop / p)) : p;
/** two lists as one, each item's share (its key k) faded: the first list by 1 - w, the second by w */
var join = (a, b, k, w) => [...a, ...b].map((x, i) => ({
	...x,
	[k]: x[k] * (i < a.length ? 1 - w : w)
}));
/** a clip's pose as a motion, its looks as lists that another motion can join */
function toMotion(p) {
	const { expr, exprW, fig, figW, eyes, eyesW, ...rest } = p;
	return {
		...rest,
		exprs: expr ? [{
			expr,
			w: exprW
		}] : [],
		figs: fig ? [{
			fig,
			w: figW
		}] : [],
		faces: eyes ? [{
			face: eyes,
			w: eyesW
		}] : []
	};
}
/**
* One motion on its way to another, w of the way: the numbers in between, and both
* sets of eyes, figures, dots and lines, each faded by its share. The cycle turns
* from clip to clip with it, and a reaction comes in over the cycle with it.
*/
function mixMotion(a, b, w) {
	const out = {
		...b,
		exprs: join(a.exprs, b.exprs, "w", w),
		figs: join(a.figs, b.figs, "w", w),
		faces: join(a.faces, b.faces, "w", w),
		parts: join(a.parts, b.parts, "alpha", w),
		trails: join(a.trails, b.trails, "alpha", w)
	};
	for (const k of NUMERIC) out[k] = lerp(a[k], b[k], w);
	return out;
}
/** the cycle at time t (any t: it loops) */
function sequenceAt(state, t) {
	const seq = state.cycle.length ? state.cycle : [{
		anim: "idle",
		dur: 2.4
	}];
	const local = mod(t, loopLength({
		...state,
		cycle: seq
	}));
	let start = 0;
	let i = 0;
	while (i < seq.length - 1 && local >= start + seq[i].dur) start += seq[i++].dur;
	const tau = local - start;
	const cur = clipPose(seq[i].anim, tau, seq[i].dur, state.seed + i * 101);
	if (seq.length < 2 || tau >= XFADE) return toMotion(cur);
	const j = (i - 1 + seq.length) % seq.length;
	const prev = clipPose(seq[j].anim, seq[j].dur, seq[j].dur, state.seed + j * 101);
	const out = mixMotion(toMotion(prev), toMotion(cur), xfade(tau));
	if (prev.eyes !== cur.eyes || prev.eyeAlpha !== cur.eyeAlpha) out.shut = Math.max(out.shut, .94 * Math.sqrt(Math.sin(Math.PI * Math.min(1, tau / .2))));
	return out;
}
/** breathing: the body grows a little taller and back */
function breath(t, loop) {
	return 1 + .005 * Math.sin(TAU * t / fit(3.4, loop));
}
/** the head wandering: slow, small turns (yaw, pitch in radians) */
function wander(t, seed, loop) {
	const ph = (k) => hash(seed, k) * TAU;
	const s = (p, k) => Math.sin(TAU * t / fit(p, loop) + ph(k));
	return [.055 * s(4.3, 1) + .03 * s(2.7, 2), .045 * s(3.7, 3) + .025 * s(5.9, 4)];
}
/** the eyes' height from blinks: about one every 3.4 s, 0.23 s long, down to 43% */
function blink(t, seed, loop) {
	const win = fit(3.4, loop);
	const k = Math.floor(t / win);
	const offset = .3 + hash(seed, Math.floor(mod(k, Math.max(1, Math.round(loop / win)) || 1e9)) + 7) * (win - .75);
	const u = (t - k * win - offset) / .233;
	return u > 0 && u < 1 ? 1 - .57 * Math.sin(Math.PI * u) ** 1.2 : 1;
}
/** how much of a reaction shows at its time t: in over 0.12 s, out over its last 0.2 s, nothing at either end */
var envelope = (t, dur) => smooth(Math.min(t / .12, (dur - t) / .2));
/** the reaction by default: a wink and a hop */
var POKE = {
	anim: "wink",
	dur: .8,
	hop: true
};
/** half a sine over 0..1, flat outside it */
var wave = (v) => Math.sin(Math.PI * clamp(v, 0, 1));
/** a circle in the drawing, from body units */
var dot = (x, y, r) => {
	const out = make(28);
	for (let k = 0; k < 28; k++) [out.x[k], out.y[k]] = [(x + disc.x[k] * r) * 62, (y + disc.y[k] * r) * 62];
	return out;
};
/** how far the eyes go to look at a point, in body radii from the center, across and up or down */
var LOOK_X = .48;
var LOOK_Y = .44;
/** how much of its own direction an expression keeps while it looks at a point */
var OWN = .12;
/** the space kept between the eyes, in body radii */
var EYE_GAP = .03;
/** whether two eyes, each shrunk by s around its center, keep EYE_GAP between them */
function clear(a, b, s) {
	const at = (e, i) => [e.x + (e.c.x[i] - e.x) * s, e.y + (e.c.y[i] - e.y) * s];
	for (const [p, q] of [[a, b], [b, a]]) for (let i = 0; i < 28; i++) {
		const [x, y] = at(p, i);
		let out = -Infinity;
		for (let j = 0, k = 27; j < 28; k = j++) {
			const [x1, y1] = at(q, k), [x2, y2] = at(q, j);
			const side = (u, v) => ((u - x1) * (y2 - y1) - (v - y1) * (x2 - x1)) / (Math.hypot(x2 - x1, y2 - y1) || 1);
			out = Math.max(out, side(x, y) * -Math.sign(side(q.x, q.y)));
		}
		if (out < EYE_GAP) return false;
	}
	return true;
}
/**
* On a shape that narrows, each eye is pulled toward the center on its own, and the
* two can meet. When they come closer than EYE_GAP, both shrink around their centers
* just enough to keep it (down to 60%); a hidden eye counts less. Eyes that keep
* their distance are left exactly as they are.
*/
function apart(a, b) {
	const weight = Math.min(a.alpha, b.alpha);
	if (weight <= 0 || clear(a, b, 1)) return;
	let lo = .6, hi = 1;
	for (let i = 0; i < 7; i++) {
		const mid = (lo + hi) / 2;
		if (clear(a, b, mid)) lo = mid;
		else hi = mid;
	}
	const s = 1 - (1 - lo) * weight;
	for (const e of [a, b]) for (let i = 0; i < 28; i++) [e.c.x[i], e.c.y[i]] = [e.x + (e.c.x[i] - e.x) * s, e.y + (e.c.y[i] - e.y) * s];
}
function frame(state, t, input = {}) {
	const L = loopLength(state) || 2.4;
	const still = !!input.still;
	let m = sequenceAt(state, still ? 0 : t);
	if (still) {
		Object.assign(m, {
			tx: 0,
			ty: 0,
			sx: 1,
			sy: 1,
			scale: 1,
			rot: 0,
			yaw: 0,
			pitch: 0,
			eyeAlpha: 1,
			shut: 0,
			holeR: 0
		});
		m.exprs = [];
		m.figs = [];
		m.faces = [];
		m.parts = [];
		m.trails = [];
	}
	const r = input.react;
	if (r) {
		const w = envelope(r.t, r.dur);
		m = mixMotion(m, toMotion(clipPose(r.anim, r.t, r.dur, state.seed)), w);
		m.shut = Math.max(m.shut, .94 * Math.sqrt(Math.sin(Math.PI * w)));
	}
	const u = input.poke ?? (r?.hop && !still ? r.t / r.dur : 0);
	let hy = 0;
	if (u > 0 && u < 1) {
		const a = clamp((u - .2) / .45, 0, 1);
		const e = .08 * wave(a) - .16 * wave(u / .22) - .09 * wave((u - .65) / .35);
		hy = a * (a - 1);
		m.sx *= 1 - .7 * e;
		m.sy *= 1 + e;
		m.ty += hy;
		m.anchor = 1;
	}
	const body = clone(shapeContour(state.shape));
	let figured = 0;
	for (const { fig, w } of m.figs) {
		if (w <= .001) continue;
		blend(body, shapeContour(fig), Math.min(1, w), body);
		figured = Math.min(1, figured + w);
	}
	let bottom = 0;
	for (let i = 0; i < size(body); i++) bottom = Math.max(bottom, body.y[i]);
	const ay = bottom * m.anchor;
	const sx = m.sx * m.scale;
	const sy = m.sy * m.scale * (still ? 1 : breath(t, L));
	const cos = Math.cos(m.rot), sin = Math.sin(m.rot);
	const place = (x, y) => {
		const qx = x * sx;
		const qy = ay * m.scale + (y - ay) * sy;
		return [(qx * cos - qy * sin + m.tx) * 62, (qx * sin + qy * cos + m.ty) * 62];
	};
	for (let i = 0; i < size(body); i++) [body.x[i], body.y[i]] = place(body.x[i], body.y[i]);
	let face = FACES[state.expression];
	for (const { expr, w } of m.exprs) if (w > .001) face = blendFace(face, FACES[expr], w);
	const own = faceCenter(face);
	for (const { face: f, w } of m.faces) if (w > .001) face = blendFace(face, f, Math.min(1, w));
	let [wy, wp] = still ? [0, 0] : input.gaze ? [input.gaze[0] * .32, input.gaze[1] * .26] : wander(t, state.seed, L);
	const look = still ? null : input.look;
	if (look && look.w > 0) {
		const [ly, lp] = turnTo(own[0], own[1], lerp(LOOK_X * look.x, own[0], OWN), lerp(LOOK_Y * look.y, own[1], OWN));
		const w = clamp(look.w, 0, 1);
		[wy, wp] = [lerp(wy, ly, w), lerp(wp, lp, w)];
	}
	const yaw = wy + m.yaw, pitch = wp + m.pitch;
	const open = (still ? 1 : blink(t, state.seed, L)) * (1 - clamp(m.shut, 0, 1)) * clamp(input.open ?? 1, 0, 1);
	const eyeFill = autoEyeColor(state.color);
	const eyeSize = lerp(faceSize(state.shape), 1, figured);
	const fitted = (p) => {
		const turned = turnEye(p, yaw, pitch);
		const z = turned.z;
		const pose = eyeSize === 1 ? turned.pose : {
			...turned.pose,
			w: turned.pose.w * eyeSize,
			h: turned.pose.h * eyeSize
		};
		let k = Math.hypot(pose.x, pose.y) > 1e-6 ? lerp(edgeAt(state.shape, Math.atan2(pose.x, -pose.y)), 1, figured) : 1;
		let c = eyeOutline(pose, open, pose.x * k, pose.y * k);
		if (state.shape !== "circle" && figured < .5) for (let pass = 0; pass < 4; pass++) {
			let over = 0;
			for (let i = 0; i < 28; i++) over = Math.max(over, Math.hypot(c.x[i], c.y[i]) / (.9 * edgeAt(state.shape, Math.atan2(c.x[i], -c.y[i]))));
			if (over <= 1) break;
			k *= 1 - Math.min(.5, (over - 1) * 1.1);
			c = eyeOutline(pose, open, pose.x * k, pose.y * k);
		}
		return {
			c,
			x: pose.x * k,
			y: pose.y * k,
			alpha: clamp(m.eyeAlpha, 0, 1) * smooth(z / .12)
		};
	};
	const pair = [fitted(face.left), fitted(face.right)];
	if (state.shape !== "circle" && figured < .5) apart(pair[0], pair[1]);
	const eyes = pair.map(({ c, alpha }) => {
		for (let i = 0; i < 28; i++) [c.x[i], c.y[i]] = place(c.x[i], c.y[i]);
		return {
			c,
			fill: eyeFill,
			alpha
		};
	});
	const parts = [];
	for (let i = 0; i < 3; i++) {
		const p = m.parts[i];
		const live = p && p.alpha > .002 && p.r > .001;
		parts.push({
			c: dot(p?.x ?? 0, (p?.y ?? 0) + hy, live ? p.r : 0),
			fill: p?.color ?? state.color,
			alpha: live ? Math.min(1, p.alpha) : 0
		});
	}
	const hole = dot(m.holeX, m.holeY + hy, Math.max(0, m.holeR));
	const back = [], front = [];
	for (let i = 0; i < 12; i++) {
		const tr = m.trails[i];
		const x = /* @__PURE__ */ new Float64Array(18), y = /* @__PURE__ */ new Float64Array(18);
		if (tr && tr.alpha > .002) for (let k = 0; k < 18; k++) [x[k], y[k]] = [tr.pts[k][0] * 62, (tr.pts[k][1] + hy) * 62];
		(i % 2 ? front : back).push({
			x,
			y,
			colors: tr?.colors ?? [
				state.color,
				state.color,
				state.color
			],
			width: (tr?.width ?? .05) * 62,
			alpha: tr ? Math.min(1, tr.alpha) : 0
		});
	}
	return {
		back,
		body: {
			c: body,
			fill: state.color,
			alpha: 1
		},
		hole,
		parts,
		eyes,
		front
	};
}
//#endregion
//#region src/engine/codec.ts
var oneOf = (list, v, fallback) => v && list.includes(v) ? v : fallback;
var hex = (v, fallback) => v && isHex(v) ? `#${v.replace("#", "").toLowerCase()}` : fallback;
var clampDur = (v) => Math.min(10, Math.max(.4, Math.round(v * 10) / 10));
/**
* Names from the first version of the links, so old links still open close to what
* they showed: shapes that were renamed, and expressions that are gone, each to the
* nearest one now. The rest of the old names (ghost, star, wink...) are still names.
*/
var OLD_SHAPES = {
	orb: "circle",
	bean: "pebble",
	block: "squircle",
	pill: "capsule",
	tri: "triangle",
	hex: "hexagon",
	puff: "cloud",
	drop: "droplet"
};
var OLD_EXPRESSIONS = {
	joy: "laughing",
	love: "happy",
	starry: "excited",
	dizzy: "confused"
};
var renamed = (old, v) => v && Object.prototype.hasOwnProperty.call(old, v) ? old[v] : v;
function parseCycle(v) {
	if (!v) return null;
	const clips = [];
	for (const part of v.split(",").slice(0, 24)) {
		const m = part.match(/^([a-z]+)(?:\.(\d+(?:\.\d)?))?$/);
		if (!m || !ANIMS.includes(m[1])) continue;
		const anim = m[1];
		clips.push({
			anim,
			dur: m[2] ? clampDur(Number(m[2])) : DEFAULT_DUR[anim]
		});
	}
	return clips.length ? clips : null;
}
var cycleToString = (cycle) => cycle.map((c) => `${c.anim}.${clampDur(c.dur)}`).join(",");
var seedOf = (v, fallback) => v && /^[0-9a-z]{1,6}$/.test(v) ? parseInt(v, 36) : fallback;
/** read a state from key/value pairs (link hash, element attributes) */
function fromParams(get, base = DEFAULT_STATE) {
	const s = cloneState(base);
	s.shape = oneOf(SHAPES, renamed(OLD_SHAPES, get("shape")), s.shape);
	s.color = hex(get("color"), s.color);
	s.expression = oneOf(EXPRESSIONS, renamed(OLD_EXPRESSIONS, get("expr") ?? get("expression")), s.expression);
	s.cycle = parseCycle(get("anim") ?? get("animation")) ?? s.cycle;
	s.seed = seedOf(get("seed"), s.seed);
	return s;
}
/** the canonical hash: fixed key order, lowercase, no defaults dropped (links stay stable) */
function toHash(s) {
	return [
		"v=2",
		`shape=${s.shape}`,
		`color=${s.color.slice(1)}`,
		`expr=${s.expression}`,
		`anim=${cycleToString(s.cycle)}`,
		`seed=${s.seed.toString(36)}`
	].join("&");
}
function fromHash(hash, base = DEFAULT_STATE) {
	const p = new URLSearchParams(hash.replace(/^#/, ""));
	return fromParams((k) => p.get(k), base);
}
//#endregion
//#region src/render/svg.ts
var NS = "http://www.w3.org/2000/svg";
var op = (a, attr) => a < .999 ? ` ${attr}="${Math.round(a * 1e3) / 1e3}"` : "";
var bodyPath = (m) => toPath(m.body.c);
/** the area the body may cover: everything but the round gap (an empty circle when unused) */
var gapClip = (m) => `M-200 -200h400v400h-400Z${toPath(m.hole)}`;
/** whether the frame cuts a gap at all */
var hasGap = (m) => {
	let r = 0;
	for (let i = 1; i < m.hole.x.length; i++) r = Math.max(r, Math.abs(m.hole.x[i] - m.hole.x[0]), Math.abs(m.hole.y[i] - m.hole.y[0]));
	return r > .05;
};
/** a trail's gradient runs from its first point to its last */
var gradientEnds = (t) => [
	t.x[0],
	t.y[0],
	t.x[t.x.length - 1],
	t.y[t.y.length - 1]
].map(num);
function trailMarkup(t, id) {
	if (t.alpha <= .002) return {
		def: "",
		path: ""
	};
	const [x1, y1, x2, y2] = gradientEnds(t);
	return {
		def: `<linearGradient id="${id}" gradientUnits="userSpaceOnUse" x1="${x1}" y1="${y1}" x2="${x2}" y2="${y2}">${t.colors.map((c, i) => `<stop offset="${i / 2}" stop-color="${c}"/>`).join("")}</linearGradient>`,
		path: `<path d="${toOpenPath(t.x, t.y)}" fill="none" stroke="url(#${id})" stroke-width="${num(t.width)}" stroke-linecap="round" stroke-linejoin="round"${op(t.alpha, "stroke-opacity")}/>`
	};
}
/** the drawing's layers as SVG elements, back to front, and the gradients they use */
function layersMarkup(m, id = "b") {
	const fill = (l) => l.alpha <= .002 ? "" : `<path d="${toPath(l.c)}" fill="${l.fill}"${op(l.alpha, "fill-opacity")}/>`;
	const back = m.back.map((t, i) => trailMarkup(t, `${id}b${i}`));
	const front = m.front.map((t, i) => trailMarkup(t, `${id}f${i}`));
	const gap = hasGap(m);
	return {
		defs: [...back, ...front].map((x) => x.def).join("") + (gap ? `<clipPath id="${id}gap"><path d="${gapClip(m)}" clip-rule="evenodd"/></clipPath>` : ""),
		body: [
			...back.map((x) => x.path),
			`<path d="${bodyPath(m)}" fill="${m.body.fill}"${gap ? ` clip-path="url(#${id}gap)"` : ""}/>`,
			...m.parts.map(fill),
			...m.eyes.map(fill),
			...front.map((x) => x.path)
		].join("")
	};
}
/**
* A live SVG: build it once, then call update(model) every frame. Only path data,
* colors and opacities change, so the DOM never churns.
*/
var LiveSvg = class {
	el;
	back = [];
	front = [];
	body;
	gap;
	fills = [];
	constructor(doc = document, slots = {
		trails: 6,
		parts: 3
	}, prefix = `l${Math.random().toString(36).slice(2, 7)}`) {
		const el = doc.createElementNS(NS, "svg");
		el.setAttribute("viewBox", `-100 -100 200 200`);
		el.setAttribute("aria-hidden", "true");
		el.style.overflow = "visible";
		const defs = el.appendChild(doc.createElementNS(NS, "defs"));
		const trail = (name) => {
			const grad = defs.appendChild(doc.createElementNS(NS, "linearGradient"));
			grad.id = `${prefix}${name}`;
			grad.setAttribute("gradientUnits", "userSpaceOnUse");
			const stops = [
				0,
				.5,
				1
			].map((o) => {
				const s = grad.appendChild(doc.createElementNS(NS, "stop"));
				s.setAttribute("offset", String(o));
				return s;
			});
			const path = el.appendChild(doc.createElementNS(NS, "path"));
			path.setAttribute("fill", "none");
			path.setAttribute("stroke", `url(#${grad.id})`);
			path.setAttribute("stroke-linecap", "round");
			path.setAttribute("stroke-linejoin", "round");
			return {
				path,
				grad,
				stops
			};
		};
		for (let i = 0; i < slots.trails; i++) this.back.push(trail(`b${i}`));
		const clip = defs.appendChild(doc.createElementNS(NS, "clipPath"));
		clip.id = `${prefix}gap`;
		this.gap = clip.appendChild(doc.createElementNS(NS, "path"));
		this.gap.setAttribute("clip-rule", "evenodd");
		this.body = el.appendChild(doc.createElementNS(NS, "path"));
		this.body.setAttribute("clip-path", `url(#${clip.id})`);
		for (let i = 0; i < slots.parts + 2; i++) this.fills.push(el.appendChild(doc.createElementNS(NS, "path")));
		for (let i = 0; i < slots.trails; i++) this.front.push(trail(`f${i}`));
		this.el = el;
	}
	update(m) {
		const trails = (list, els) => list.forEach((t, i) => {
			const e = els[i];
			if (!e) return;
			if (t.alpha <= .002) return e.path.setAttribute("d", "");
			const [x1, y1, x2, y2] = gradientEnds(t);
			e.grad.setAttribute("x1", x1);
			e.grad.setAttribute("y1", y1);
			e.grad.setAttribute("x2", x2);
			e.grad.setAttribute("y2", y2);
			t.colors.forEach((c, k) => e.stops[k].setAttribute("stop-color", c));
			e.path.setAttribute("d", toOpenPath(t.x, t.y));
			e.path.setAttribute("stroke-width", num(t.width));
			e.path.setAttribute("stroke-opacity", String(Math.round(t.alpha * 1e3) / 1e3));
		});
		trails(m.back, this.back);
		this.body.setAttribute("d", bodyPath(m));
		this.gap.setAttribute("d", gapClip(m));
		this.body.setAttribute("fill", m.body.fill);
		[...m.parts, ...m.eyes].forEach((l, i) => {
			const p = this.fills[i];
			if (!p) return;
			if (l.alpha <= .002) return p.setAttribute("d", "");
			p.setAttribute("d", toPath(l.c));
			p.setAttribute("fill", l.fill);
			p.setAttribute("fill-opacity", String(Math.round(l.alpha * 1e3) / 1e3));
		});
		trails(m.front, this.front);
	}
};
//#endregion
//#region src/engine/gaze.ts
/**
* The spot to look at for a point (client pixels) and the box the blob is drawn in:
* the point's direction from the blob's center, and a length that grows with its
* distance and never quite reaches 1, so the eyes keep turning as the point goes
* away and never pin to a corner.
*/
function lookTarget(px, py, box) {
	const dx = px - box.left - box.width / 2, dy = py - box.top - box.height / 2;
	const d = Math.hypot(dx, dy);
	if (d < 1e-6) return [0, 0];
	const body = Math.min(box.width, box.height) * 62 / 200;
	const k = Math.tanh(d / Math.max(2.4 * body, 110)) / d;
	return [dx * k, dy * k];
}
/** the eyes' spring: quick, with a little give (they pass the spot by about 4% and settle in a third of a second) */
var EYES = {
	k: 225,
	c: 1.44 * 15
};
/** the hand-over between looking and wandering: in over about 0.4 s, out over about 0.8 s, never past */
var HAND_IN = {
	k: 100,
	c: 20
};
var HAND_OUT = {
	k: 25,
	c: 10
};
/** a turn this long (in spots) takes a blink, at most once in this many seconds, the blink this long */
var BLINK_TURN = .75;
var BLINK_GAP = 1.4;
var BLINK_DUR = .22;
/**
* One blob's eyes on a point. step() moves them one frame toward a spot (null when
* there is nothing to look at) and says what to draw; `open` is how open the eyes
* are from the blink a long turn takes. `seed` picks the darts, so the same seed
* and the same frames move the same way.
*/
var Gaze = class {
	x = 0;
	y = 0;
	vx = 0;
	vy = 0;
	w = 0;
	vw = 0;
	/** how open the eyes are, 0..1 */
	open = 1;
	/** the dart off the spot while the point rests, and the seconds until the next one */
	dart = [0, 0];
	next = 1.2;
	darts = 0;
	/** the spot last frame, to tell a resting point from a moving one, and how long it has rested */
	last = null;
	rested = 0;
	/** seconds since the last turn's blink began */
	blinked = BLINK_GAP;
	seed;
	constructor(seed = 1) {
		this.seed = seed;
	}
	step(target, dt) {
		if (dt <= 0) return this.look();
		this.blinked += dt;
		let tx = 0, ty = 0;
		if (target) {
			const moved = !this.last || Math.hypot(target[0] - this.last[0], target[1] - this.last[1]) > .004;
			if (moved && this.w > .5 && this.blinked >= BLINK_GAP && Math.hypot(target[0] - this.x, target[1] - this.y) > BLINK_TURN) this.blinked = 0;
			this.rested = moved ? 0 : this.rested + dt;
			this.last = [target[0], target[1]];
			this.darting(dt, moved);
			[tx, ty] = [target[0] + this.dart[0], target[1] + this.dart[1]];
			const r = Math.hypot(tx, ty);
			if (r > .98) [tx, ty] = [tx / r * .98, ty / r * .98];
		} else {
			this.last = null;
			this.dart = [0, 0];
			this.rested = 0;
		}
		const n = Math.ceil(dt / (1 / 120));
		const h = dt / n;
		const hand = target ? HAND_IN : HAND_OUT;
		for (let i = 0; i < n; i++) {
			this.vx += ((tx - this.x) * EYES.k - EYES.c * this.vx) * h;
			this.vy += ((ty - this.y) * EYES.k - EYES.c * this.vy) * h;
			this.x += this.vx * h;
			this.y += this.vy * h;
			this.vw += (((target ? 1 : 0) - this.w) * hand.k - hand.c * this.vw) * h;
			this.w = Math.min(1, Math.max(0, this.w + this.vw * h));
		}
		const u = this.blinked / BLINK_DUR;
		this.open = u < 1 ? 1 - .6 * Math.sin(Math.PI * u) ** 1.2 : 1;
		if (!target && this.w < .001) {
			[this.x, this.y, this.vx, this.vy, this.w, this.vw] = [
				0,
				0,
				0,
				0,
				0,
				0
			];
			return null;
		}
		return this.look();
	}
	look() {
		return this.w > 0 ? {
			x: this.x,
			y: this.y,
			w: this.w
		} : null;
	}
	/** while the point rests, the eyes dart a little about it and back, every second or two; a moving point has their full attention */
	darting(dt, moved) {
		if (moved || this.rested < .4) {
			this.dart = [0, 0];
			this.next = .5 + hash(this.seed, this.darts * 3) * 1.2;
			return;
		}
		if ((this.next -= dt) > 0) return;
		this.darts++;
		const away = this.dart[0] === 0 && this.dart[1] === 0;
		const a = hash(this.seed, this.darts * 3 + 1) * Math.PI * 2;
		const r = .05 + hash(this.seed, this.darts * 3 + 2) * .06;
		this.dart = away ? [Math.cos(a) * r, Math.sin(a) * r * .7] : [0, 0];
		this.next = (away ? .35 : .9) + hash(this.seed, this.darts * 3) * 1.4;
	}
};
/** watches the pointer on a window; `moved` runs on every move (to wake an animation loop) */
function watchPointer(win = window, moved = () => {}) {
	let spot = null;
	const clock = () => performance.now();
	const touchy = (e) => e.pointerType === "touch";
	const move = (e) => {
		if (touchy(e) && e.type === "pointermove" && !spot?.down) return;
		spot = {
			x: e.clientX,
			y: e.clientY,
			at: clock(),
			touch: touchy(e),
			down: e.type === "pointerdown" || touchy(e) && !!spot?.down
		};
		moved();
	};
	const lift = (e) => {
		if (spot && touchy(e)) spot = {
			...spot,
			at: clock(),
			down: false
		};
	};
	const out = (e) => {
		if (!e.relatedTarget && !touchy(e)) spot = null;
	};
	const leave = (e) => {
		if (e.target === win) spot = null;
	};
	const on = [
		["pointermove", move],
		["pointerdown", move],
		["pointerup", lift],
		["pointercancel", lift],
		["pointerout", out],
		["blur", leave]
	];
	for (const [type, f] of on) win.addEventListener(type, f, {
		passive: true,
		capture: true
	});
	return {
		at(now = clock()) {
			if (!spot) return null;
			if (spot.touch ? !spot.down && now - spot.at > 900 : now - spot.at > 3e3) return null;
			return [spot.x, spot.y];
		},
		stop() {
			for (const [type, f] of on) win.removeEventListener(type, f, { capture: true });
			spot = null;
		}
	};
}
//#endregion
//#region src/driver.ts
/**
* A reaction from the attribute's value: an animation's name, at its own length or
* with seconds as in `animation` (exclaim, exclaim.1.2). Empty or anything else is
* the default, a wink and a hop.
*/
var reactionOf = (v) => parseCycle(v)?.[0] ?? POKE;
var reduced = () => typeof matchMedia === "function" && matchMedia("(prefers-reduced-motion: reduce)").matches;
var live = /* @__PURE__ */ new Map();
var running = false;
var last = 0;
/** the pointer, watched once the first avatar follows it */
var pointer = null;
function loop(now) {
	const dt = Math.min(.05, (now - last) / 1e3);
	last = now;
	let any = false;
	for (const a of live.values()) any = a.step(dt) || any;
	if (any) requestAnimationFrame(loop);
	else running = false;
}
function wake() {
	if (running || typeof requestAnimationFrame !== "function") return;
	running = true;
	last = performance.now();
	requestAnimationFrame(loop);
}
var watcher = typeof IntersectionObserver === "function" ? new IntersectionObserver((entries) => {
	for (const e of entries) {
		const a = live.get(e.target);
		if (a) a.seen = e.isIntersecting;
	}
	wake();
}) : null;
if (typeof document !== "undefined") document.addEventListener("visibilitychange", wake);
function drive(host, svg) {
	let o = {
		state: DEFAULT_STATE,
		gaze: false,
		paused: false,
		reaction: null
	};
	let t = 0;
	const eyes = new Gaze();
	let look = null;
	/** the reaction playing and how far in it is, in seconds */
	let now = null;
	const still = () => o.paused || reduced();
	const draw = () => {
		const s = still();
		const input = s ? { still: s } : look ? {
			look,
			open: eyes.open
		} : {};
		if (now) input.react = {
			...now.re,
			t: s ? now.re.dur / 2 : now.r
		};
		svg.update(frame(o.state, t, input));
	};
	const me = {
		seen: !watcher,
		step(dt) {
			if (still() || !me.seen || document.hidden) return false;
			t = (t + dt) % (loopLength(o.state) || 2.4);
			const at = o.gaze ? pointer?.at() : null;
			look = eyes.step(at ? lookTarget(at[0], at[1], host.getBoundingClientRect()) : null, dt);
			if (now && (now.r += dt) >= now.re.dur) now = null;
			draw();
			return true;
		}
	};
	const react = () => {
		if (now) return;
		now = {
			re: o.reaction ?? POKE,
			r: 0
		};
		if (still()) {
			draw();
			setTimeout(() => {
				now = null;
				draw();
			}, 800);
		} else wake();
	};
	const click = () => o.reaction && react();
	const key = (e) => {
		if (!o.reaction || e.target !== host || e.key !== "Enter" && e.key !== " ") return;
		e.preventDefault();
		react();
	};
	return {
		set(p) {
			o = {
				...o,
				...p
			};
			if (o.gaze && !pointer) pointer = watchPointer(window, wake);
			if (o.reaction) {
				host.addEventListener("click", click);
				host.addEventListener("keydown", key);
			}
			draw();
			wake();
		},
		start() {
			live.set(host, me);
			watcher?.observe(host);
			wake();
		},
		stop() {
			live.delete(host);
			watcher?.unobserve(host);
		},
		react
	};
}
//#endregion
//#region src/element.ts
var ATTRS = [
	"shape",
	"color",
	"expression",
	"expr",
	"animation",
	"anim",
	"seed",
	"size",
	"gaze",
	"paused",
	"state",
	"reaction"
];
var CSS = ":host{display:inline-block;width:160px;height:160px;line-height:0;vertical-align:middle}:host([hidden]){display:none}svg{width:100%;height:100%;overflow:visible}:host([reaction]){cursor:pointer;-webkit-tap-highlight-color:transparent;-webkit-user-select:none;user-select:none}:host(:focus-visible){outline:2px solid;outline-offset:2px}";
var sheet = null;
function styles(root) {
	try {
		if (!sheet) {
			sheet = new CSSStyleSheet();
			sheet.replaceSync(CSS);
		}
		root.adoptedStyleSheets = [sheet];
	} catch {
		const s = document.createElement("style");
		s.textContent = CSS;
		root.appendChild(s);
	}
}
var BlobAvatarElement = class extends HTMLElement {
	static observedAttributes = ATTRS;
	constructor() {
		super();
		const root = this.attachShadow({ mode: "open" });
		styles(root);
		const svg = new LiveSvg(document);
		root.appendChild(svg.el);
		this.driver = drive(this, svg);
	}
	connectedCallback() {
		if (!this.hasAttribute("role")) this.setAttribute("role", "img");
		if (!this.hasAttribute("aria-label") && !this.hasAttribute("aria-labelledby")) this.setAttribute("aria-label", "Blob avatar");
		this.read();
		this.driver.start();
	}
	disconnectedCallback() {
		this.driver.stop();
	}
	attributeChangedCallback() {
		if (this.isConnected) this.read();
	}
	read() {
		const base = this.getAttribute("state") ? fromHash(this.getAttribute("state")) : DEFAULT_STATE;
		const size = Number(this.getAttribute("size"));
		if (size > 0 && size <= 4096) this.style.width = this.style.height = `${size}px`;
		const reaction = this.getAttribute("reaction");
		this.driver.set({
			state: fromParams((k) => this.getAttribute(k), base),
			gaze: this.hasAttribute("gaze"),
			paused: this.hasAttribute("paused"),
			reaction: reaction === null ? null : reactionOf(reaction)
		});
	}
};
if (typeof customElements !== "undefined" && !customElements.get("blob-avatar")) customElements.define("blob-avatar", BlobAvatarElement);
//#endregion
  window.blobAvatar = Object.freeze({
    BlobAvatarElement,
    LiveSvg,
    drive,
    fromParams,
    fromHash,
    toHash,
    frame,
    layersMarkup,
    reactionOf,
    DEFAULT_STATE,
    SHAPES,
    EXPRESSIONS,
    ANIMS
  });
})();
