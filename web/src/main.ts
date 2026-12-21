import "./style.css";
import init, { default_stage, list_stages, load_stage_from_cpk, start } from "./pkg/toki_app";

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
  const stageSelect = document.getElementById("stage-select") as HTMLSelectElement | null;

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

  let cpkFile: File | null = null;
  let loadedStage = "";

  /** Loads a stage and both fighters; false if it failed (the old stage stays). */
  const loadStage = async (file: File, code: string, label: string): Promise<boolean> => {
    if (cpkInput) cpkInput.disabled = true;
    if (stageSelect) stageSelect.disabled = true;
    if (loadingTitle) loadingTitle.textContent = "LOADING BATTLE…";
    if (loadingSubtitle) {
      loadingSubtitle.textContent = `Reading ${label}, Goku & Vegeta slices from ${file.name}…`;
    }
    if (cpkStatus) cpkStatus.textContent = `Loading ${label}…`;

    try {
      const summary = await load_stage_from_cpk(file, code);
      loadedStage = code;
      document.title = `Toki-Toki Engine — ${label}`;
      if (loadingOverlay) loadingOverlay.hidden = true;
      if (hud) hud.hidden = false;
      if (cpkStatus) cpkStatus.textContent = `Loaded ${summary}`;
      return true;
    } catch (err) {
      console.error("Battle asset load failed:", err);
      if (loadingTitle) loadingTitle.textContent = "LOAD FAILED";
      if (loadingSubtitle) loadingSubtitle.textContent = String(err);
      if (cpkStatus) cpkStatus.textContent = `Could not load ${label}: ${String(err)}`;
      return false;
    } finally {
      if (cpkInput) cpkInput.disabled = false;
      if (stageSelect) {
        stageSelect.disabled = stageSelect.options.length === 0;
        if (loadedStage) stageSelect.value = loadedStage;
      }
    }
  };

  cpkInput?.addEventListener("change", async () => {
    const file = cpkInput.files?.[0];
    // Let the same file be picked again after a failed load.
    cpkInput.value = "";
    if (!file) return;

    let stages: [string, string][];
    try {
      stages = await list_stages(file);
    } catch (err) {
      console.error("Reading the stage list failed:", err);
      if (loadingTitle) loadingTitle.textContent = "LOAD FAILED";
      if (loadingSubtitle) loadingSubtitle.textContent = String(err);
      if (cpkStatus) cpkStatus.textContent = `Could not read ${file.name}: ${String(err)}`;
      return;
    }
    // Keep the current stage when switching to an archive that has it.
    const wanted = loadedStage || default_stage();
    const [code, label] = stages.find(([c]) => c === wanted) ?? stages[0] ?? [wanted, wanted];
    const previous = stageSelect ? [...stageSelect.options] : [];
    stageSelect?.replaceChildren(...stages.map(([c, name]) => new Option(name, c)));
    if (stageSelect) stageSelect.value = code;
    if (await loadStage(file, code, label)) {
      cpkFile = file;
    } else if (cpkFile && stageSelect) {
      stageSelect.replaceChildren(...previous);
      stageSelect.value = loadedStage;
    }
  });

  stageSelect?.addEventListener("change", async () => {
    const option = stageSelect.selectedOptions[0];
    if (!cpkFile || !option) return;
    await loadStage(cpkFile, option.value, option.text);
    // Give the keyboard back to the game.
    document.getElementById(CANVAS_ID)?.focus();
  });
}

function syncCanvasSize(): void {
  const canvas = document.getElementById(CANVAS_ID) as HTMLCanvasElement | null;
  if (!canvas) return;
  const dpr = Math.min(window.devicePixelRatio || 1, 2);
  canvas.width = Math.max(1, Math.floor(window.innerWidth * dpr));
  canvas.height = Math.max(1, Math.floor(window.innerHeight * dpr));
}

void boot();
