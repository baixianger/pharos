// Pharos adapter for MIT blob-avatar@2.2.0: shape normalization, colorful blob palette,
// status-driven expressions/animations, pointer gaze, and lifecycle mount cleanup.
(() => {
  const engine = window.blobAvatar;
  const motion = matchMedia("(prefers-reduced-motion: reduce)");

  const shapes = [
    "circle", "pebble", "squircle", "capsule", "triangle", "diamond", "hexagon",
    "star", "cloud", "droplet", "heart", "ghost", "cat", "bear", "bunny",
    "amoeba", "flower", "clover", "leaf", "gem", "bubble"
  ];

  const legacyShapes = {
    sphere: "circle",
    orb: "circle",
    square: "squircle",
    block: "squircle",
    sparkle: "diamond",
    heartChubby: "heart",
    starFlower: "flower",
    teardrop: "droplet",
    drop: "droplet",
    tablet: "capsule",
    pill: "capsule",
    wedge: "triangle",
    tri: "triangle",
    house: "ghost",
    star6: "star",
    hex: "hexagon",
    bean: "pebble",
    puff: "cloud"
  };

  const colors = {
    purple:  { light: "#8b5cf6", dark: "#8b5cf6" },
    green:   { light: "#10c971", dark: "#10c971" },
    yellow:  { light: "#ffaf38", dark: "#ff9800" },
    pink:    { light: "#ff5eb1", dark: "#e02a88" },
    blue:    { light: "#2a92fe", dark: "#0e74e0" },
    cyan:    { light: "#1cc3b0", dark: "#00a592" },
    orange:  { light: "#ff781c", dark: "#ff6700" },
    red:     { light: "#ff3e51", dark: "#e02135" },
    violet:  { light: "#a97efe", dark: "#804ee0" },
    magenta: { light: "#ff5eb1", dark: "#e02a88" },
    brown:   { light: "#a27952", dark: "#855c36" },
    gray:    { light: "#959595", dark: "#777777" },
    black:   { light: "#1c1c1c", dark: "#f1efe9" }
  };

  const seedColors = ["purple", "green", "yellow", "pink", "blue", "cyan", "orange", "red", "violet", "magenta"];

  const palettes = {
    light: {
      purple:  { primary: "#7c3aed", bubble: "#6d28d9" },
      green:   { primary: "#0ca65d", bubble: "#0a8f50" },
      yellow:  { primary: "#da830e", bubble: "#c2730b" },
      pink:    { primary: "#e52f8b", bubble: "#c82779" },
      blue:    { primary: "#1680f3", bubble: "#126fd4" },
      cyan:    { primary: "#10a693", bubble: "#0d9381" },
      orange:  { primary: "#ee620d", bubble: "#d2550a" },
      red:     { primary: "#e72e3b", bubble: "#c82532" },
      violet:  { primary: "#8351e4", bubble: "#7442d1" },
      magenta: { primary: "#e52f8b", bubble: "#c82779" },
      brown:   { primary: "#9d6937", bubble: "#86592e" },
      gray:    { primary: "#555555", bubble: "#454545" },
      black:   { primary: "#1c1c1c", bubble: "#1c1c1c" }
    },
    dark: {
      purple:  { primary: "#8b5cf6", bubble: "#8b5cf6" },
      green:   { primary: "#0e9f5a", bubble: "#0e9f5a" },
      yellow:  { primary: "#c8770c", bubble: "#c8770c" },
      pink:    { primary: "#cf297e", bubble: "#cf297e" },
      blue:    { primary: "#116dd2", bubble: "#116dd2" },
      cyan:    { primary: "#0e9886", bubble: "#0e9886" },
      orange:  { primary: "#cd5309", bubble: "#cd5309" },
      red:     { primary: "#cf2b35", bubble: "#cf2b35" },
      violet:  { primary: "#7845d7", bubble: "#7845d7" },
      magenta: { primary: "#cf297e", bubble: "#cf297e" },
      brown:   { primary: "#8c5d31", bubble: "#8c5d31" },
      gray:    { primary: "#f5f5f5", bubble: "#f5f5f52e" },
      black:   { primary: "#f5f5f5", bubble: "#f5f5f52e" }
    }
  };

  const idleExpressions = ["happy", "curious", "wink", "calm", "excited", "laughing", "smug", "neutral"];

  function hashString(text) {
    let hash = 2166136261;
    for (const char of String(text ?? "pharos")) hash = Math.imul(hash ^ char.codePointAt(0), 16777619);
    return hash >>> 0;
  }

  function mapShape(shape) {
    if (!shape) return "circle";
    return legacyShapes[shape] ?? (shapes.includes(shape) ? shape : "circle");
  }

  function resolveHex(color, theme) {
    if (typeof color === "string" && /^#[0-9a-fA-F]{6}$/.test(color)) return color.toLowerCase();
    const swatch = colors[color] ?? colors.blue;
    return swatch[theme === "dark" ? "dark" : "light"];
  }

  function moodFor(status, seedHash) {
    switch (String(status ?? "idle").toLowerCase()) {
      case "working":
      case "busy":
        return { expr: "focused", anim: "thinking,loading" };
      case "waiting":
      case "needs_human":
      case "needshuman":
      case "attention":
        return { expr: "surprised", anim: "alert,question" };
      case "stopped":
      case "dead":
      case "error":
        return { expr: "sleepy", anim: "snooze" };
      default:
        return { expr: idleExpressions[seedHash % idleExpressions.length], anim: "idle,wink" };
    }
  }

  function toBlobState(settings) {
    const seedHash = hashString(settings.seed);
    const seedCode = Math.max(1, seedHash % 1_000_000).toString(36).slice(0, 6);
    const mood = moodFor(settings.state, seedHash);
    const params = {
      shape: mapShape(settings.shape),
      color: resolveHex(settings.color, settings.theme),
      expression: mood.expr,
      animation: mood.anim,
      seed: seedCode
    };
    return engine.fromParams(k => params[k], engine.DEFAULT_STATE);
  }

  window.pharosAvatars = {
    shapes,
    colors,
    seedColors,
    mapShape,
    palette: (color, theme) => (palettes[theme === "dark" ? "dark" : "light"][color] ?? palettes[theme === "dark" ? "dark" : "light"].blue),
    mount(host, settings) {
      const doc = host.ownerDocument || document;
      const svg = new engine.LiveSvg(doc);
      svg.el.setAttribute("width", "100%");
      svg.el.setAttribute("height", "100%");
      host.replaceChildren(svg.el);
      const driver = engine.drive(host, svg);

      const sync = next => {
        settings = next;
        driver.set({
          state: toBlobState(settings),
          gaze: !motion.matches,
          paused: motion.matches || !settings.playing,
          reaction: engine.reactionOf("wink")
        });
      };

      const reduce = () => sync(settings);
      motion.addEventListener("change", reduce);
      sync(settings);
      driver.start();

      return {
        update(next) {
          sync(next);
        },
        spin() {
          if (motion.matches) return;
          driver.set({ reaction: engine.reactionOf("spin") });
          driver.react();
        },
        detach() {
          motion.removeEventListener("change", reduce);
          driver.stop();
        }
      };
    }
  };
})();
