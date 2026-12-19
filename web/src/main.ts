import "./style.css";
import init, { load_stage_from_cpk, start } from "./pkg/toki_app";

const CANVAS_ID = "toki-canvas";

async function boot(): Promise<void> {
  const gpuStatus = document.getElementById("gpu-status");
  const errorBanner = document.getElementById("error-banner");
  const loadingOverlay = document.getElementById("loading-overlay");
  const loadingTitle = document.getElementById("loading-title");
  const loadingSubtitle = document.getElementById("loading-subtitle");
  const hud = document.getElementById("hud");
  const cpkInput = document.getElementById("cpk-input") as HTMLInputElement | null;
  const cpkStatus = document.getElementById("cpk-status");

  const showError = (msg: string) => {
    if (gpuStatus) {
      gpuStatus.textContent = "WebGPU Error";
      gpuStatus.classList.add("badge-error");
    }
    if (loadingTitle) {
      loadingTitle.textContent = "WEBGPU UNAVAILABLE";
    }
    if (loadingSubtitle) {
      loadingSubtitle.textContent = msg;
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

  if (cpkInput) {
    cpkInput.addEventListener("change", async () => {
      const file = cpkInput.files?.[0];
      if (!file) return;

      if (loadingTitle) loadingTitle.textContent = "LOADING BATTLE…";
      if (loadingSubtitle) {
        loadingSubtitle.textContent = `Reading BFsei, Goku & Vegeta slices from ${file.name}…`;
      }
      if (cpkStatus) {
        cpkStatus.textContent = `Loading from ${file.name}…`;
      }

      try {
        const summary = await load_stage_from_cpk(file);
        document.title = `Toki-Toki Engine — ${summary}`;
        if (loadingOverlay) loadingOverlay.hidden = true;
        if (hud) hud.hidden = false;
        if (cpkStatus) cpkStatus.textContent = `Loaded ${summary}`;
      } catch (err) {
        console.error("Battle asset load failed:", err);
        if (loadingTitle) loadingTitle.textContent = "LOAD FAILED";
        if (loadingSubtitle) loadingSubtitle.textContent = String(err);
        if (cpkStatus) cpkStatus.textContent = `Load failed: ${String(err)}`;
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
