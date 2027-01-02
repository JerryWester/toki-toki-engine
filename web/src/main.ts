import "./style.css";
import { open, restore } from "./dataFiles";
import init, { start } from "./pkg/toki_app";

const CANVAS_ID = "toki-canvas";

/** The page has nothing but the canvas, so a failure is written on it. */
function fail(message: string): void {
  const old = document.getElementById(CANVAS_ID);
  // A canvas that WebGPU has used can't take text any more.
  const canvas = document.createElement("canvas");
  canvas.id = CANVAS_ID;
  canvas.setAttribute("role", "img");
  canvas.setAttribute("aria-label", message);
  old?.replaceWith(canvas);
  document.title = "Toki-Toki Engine — Error";

  const draw = (): void => {
    const context = canvas.getContext("2d");
    if (!context) return;
    const scale = window.devicePixelRatio;
    const [width, height] = [canvas.clientWidth, canvas.clientHeight];
    [canvas.width, canvas.height] = [width * scale, height * scale];
    context.scale(scale, scale);
    context.fillStyle = "#f2f4f8";
    context.font = "18px system-ui, sans-serif";
    context.textAlign = "center";
    const lines = [""];
    for (const word of message.split(" ")) {
      const line = `${lines[lines.length - 1]} ${word}`.trim();
      if (context.measureText(line).width > Math.min(width - 48, 640)) lines.push(word);
      else lines[lines.length - 1] = line;
    }
    lines.forEach((line, i) => {
      context.fillText(line, width / 2, height / 2 + (i - (lines.length - 1) / 2) * 28);
    });
  };
  draw();
  window.addEventListener("resize", draw);
}

async function boot(): Promise<void> {
  if (!("gpu" in navigator)) {
    fail("This browser has no WebGPU. Try a recent Chrome, Edge, Firefox or Safari.");
    return;
  }
  try {
    await init();
    start(CANVAS_ID, {
      restore,
      open,
      fail: (message: string) => fail(`The engine can't draw in this browser: ${message}`),
    });
  } catch (error) {
    console.error("Failed to start the engine:", error);
    fail(`The engine did not start: ${String(error)}`);
  }
}

void boot();
