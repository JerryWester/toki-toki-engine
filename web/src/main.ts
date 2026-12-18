import "./style.css";
import init, { inspect_cpk_header, start } from "./pkg/toki_app";

const CANVAS_ID = "toki-canvas";

async function boot(): Promise<void> {
  const gpuStatus = document.getElementById("gpu-status");
  const errorBanner = document.getElementById("error-banner");
  const cpkInput = document.getElementById("cpk-input") as HTMLInputElement | null;
  const cpkStatus = document.getElementById("cpk-status");

  const showError = (msg: string) => {
    if (gpuStatus) {
      gpuStatus.textContent = "WebGPU Error";
      gpuStatus.classList.add("badge-error");
    }
    if (errorBanner) {
      errorBanner.textContent = msg;
      errorBanner.hidden = false;
    }
  };

  if (!("gpu" in navigator)) {
    showError(
      "WebGPU is not available in this browser. Try a recent Chromium, Edge, Firefox, or Safari release with WebGPU enabled.",
    );
    return;
  }

  try {
    await init();
    syncCanvasSize();
    window.addEventListener("resize", syncCanvasSize);

    start(CANVAS_ID);
    if (gpuStatus) {
      gpuStatus.textContent = "WebGPU Active • 60Hz";
      gpuStatus.classList.add("badge-ok");
    }
  } catch (err) {
    console.error("Failed to boot toki-toki-engine:", err);
    showError(`Engine startup failed: ${String(err)}`);
    return;
  }

  if (cpkInput && cpkStatus) {
    cpkInput.addEventListener("change", async () => {
      const file = cpkInput.files?.[0];
      if (!file) return;

      try {
        // Slice only the first 64 KiB so even a 9 GB data.cpk inspects instantly.
        const headerSlice = await file.slice(0, 65536).arrayBuffer();
        const summary = inspect_cpk_header(new Uint8Array(headerSlice));
        cpkStatus.textContent = `${file.name}: ${summary}`;
      } catch (err) {
        cpkStatus.textContent = `${file.name}: ${String(err)}`;
      }
    });
  }
}

function syncCanvasSize(): void {
  const canvas = document.getElementById(CANVAS_ID) as HTMLCanvasElement | null;
  if (!canvas) return;
  const dpr = Math.min(window.devicePixelRatio || 1, 2);
  canvas.width = Math.max(1, Math.floor(window.innerWidth * dpr));
  canvas.height = Math.max(1, Math.floor(window.innerHeight * dpr));
}

void boot();
