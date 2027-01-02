/**
 * The browser's file window for the game's data*.cpk files and the saved page
 * from Steam's store with what somebody owns. Where the browser
 * has the File System Access API, the files are remembered for the next visit:
 * Chromium has it, and Firefox with the extension "File System Access" by
 * ichaoX. Elsewhere they have to be picked each time.
 *
 * The files stay where they are. Only the browser's references to them are
 * kept, in IndexedDB.
 */

/** What the engine hears (`crates/toki-app/src/web_files.rs`). */
export interface Answer {
  state: "files" | "permission" | "cancelled" | "denied" | "moved" | "key" | "nothing";
  files: File[];
}

type Handle = FileSystemFileHandle & {
  queryPermission(options: { mode: "read" }): Promise<PermissionState>;
  requestPermission(options: { mode: "read" }): Promise<PermissionState>;
  /** The extension takes options: by itself it refuses large files. */
  getFile(options?: { _allowNonNative: boolean }): Promise<File>;
};

declare global {
  interface Window {
    showOpenFilePicker?(options: object): Promise<FileSystemFileHandle[]>;
    /** From the Firefox extension. */
    __FILE_SYSTEM_TOOLS__?: {
      parseHandle(handle: unknown): FileSystemFileHandle | Promise<FileSystemFileHandle>;
    };
  }
}

const DATABASE = "toki-toki-files";
const STORE = "handles";
const READ = { mode: "read" } as const;

const answer = (state: Answer["state"], files: File[] = []): Answer => ({ state, files });

const isNamed = (error: unknown, ...names: string[]): boolean =>
  error instanceof Error && names.includes(error.name);

function finished<T>(request: IDBRequest<T>): Promise<T> {
  return new Promise((resolve, reject) => {
    request.onsuccess = () => resolve(request.result);
    request.onerror = () => reject(request.error);
  });
}

async function withStore<T>(
  mode: IDBTransactionMode,
  work: (store: IDBObjectStore) => IDBRequest<T>,
): Promise<T> {
  const opening = indexedDB.open(DATABASE, 1);
  opening.onupgradeneeded = () => opening.result.createObjectStore(STORE);
  const database = await finished(opening);
  try {
    return await finished(work(database.transaction(STORE, mode).objectStore(STORE)));
  } finally {
    database.close();
  }
}

const PAGE_ENDINGS = [".json", ".txt", ".htm", ".html"];

/** What a file is remembered as. A new one takes the place of the last. */
function placeOf(name: string): string | undefined {
  const lower = name.toLowerCase();
  if (/^data[01]?\.cpk$/.test(lower)) return lower;
  return PAGE_ENDINGS.some((ending) => lower.endsWith(ending)) ? "owned" : undefined;
}

/** Losing them only costs another pick, so failures are only logged. */
async function remember(handles: Handle[]): Promise<void> {
  for (const handle of handles) {
    const place = placeOf(handle.name);
    if (!place) continue;
    try {
      await withStore("readwrite", (store) => store.put(handle, place));
    } catch (error) {
      console.warn(`${handle.name} will not be remembered:`, error);
    }
  }
}

async function forget(): Promise<void> {
  await withStore("readwrite", (store) => store.clear()).catch(() => undefined);
}

async function remembered(): Promise<Handle[]> {
  if (!window.showOpenFilePicker) return [];
  try {
    const stored: unknown[] = await withStore("readonly", (store) => store.getAll());
    const tools = window.__FILE_SYSTEM_TOOLS__;
    // IndexedDB strips the extension's handles of their methods.
    const handles = tools
      ? await Promise.all(stored.map((handle) => tools.parseHandle(handle)))
      : stored;
    return handles as Handle[];
  } catch (error) {
    console.warn("The last files are not known:", error);
    return [];
  }
}

function read(handles: Handle[]): Promise<File[]> {
  const isExtension = window.__FILE_SYSTEM_TOOLS__ !== undefined;
  return Promise.all(
    handles.map((handle) =>
      isExtension ? handle.getFile({ _allowNonNative: true }) : handle.getFile(),
    ),
  );
}

/** The plain file window, which every browser has. */
function pickPlain(): Promise<Answer> {
  return new Promise((resolve) => {
    if (navigator.userActivation && !navigator.userActivation.isActive) {
      resolve(answer("key"));
      return;
    }
    // It never becomes part of the page.
    const input = document.createElement("input");
    input.type = "file";
    input.multiple = true;
    input.accept = [".cpk", ...PAGE_ENDINGS].join(",");
    input.onchange = () => resolve(answer("files", [...(input.files ?? [])]));
    input.oncancel = () => resolve(answer("cancelled"));
    input.click();
  });
}

async function pick(): Promise<Answer> {
  if (!window.showOpenFilePicker) return pickPlain();
  try {
    const handles = (await window.showOpenFilePicker({
      id: "toki-data",
      multiple: true,
      types: [
        {
          description: "data*.cpk and your list from Steam",
          accept: {
            "application/octet-stream": [".cpk"],
            "application/json": [".json"],
            "text/plain": [".txt"],
            "text/html": [".htm", ".html"],
          },
        },
      ],
    })) as Handle[];
    const files = await read(handles);
    await remember(handles);
    return answer("files", files);
  } catch (error) {
    if (isNamed(error, "AbortError")) return answer("cancelled");
    if (isNamed(error, "SecurityError", "NotAllowedError")) return answer("key");
    throw error;
  }
}

/** Those of the last visit that the browser has to ask the player about. */
let waiting: Handle[] = [];

async function readRemembered(handles: Handle[]): Promise<Answer> {
  try {
    return answer("files", await read(handles));
  } catch (error) {
    console.warn("The last files can't be read:", error);
    await forget();
    return answer("moved");
  }
}

export async function restore(): Promise<Answer> {
  const handles = await remembered();
  if (handles.length === 0) return answer("nothing");
  try {
    const states = await Promise.all(handles.map((handle) => handle.queryPermission(READ)));
    if (states.every((state) => state === "granted")) return await readRemembered(handles);
  } catch (error) {
    console.warn("The last files can't be used:", error);
    return answer("nothing");
  }
  waiting = handles;
  return answer("permission");
}

/** Has to be called while a click or key press counts, and may not wait before
 * it asks the browser. */
export async function open(isPlain: boolean): Promise<Answer> {
  if (isPlain) return pickPlain();
  if (waiting.length === 0) return pick();
  const handles = waiting;
  try {
    // Chromium asks once for all of them.
    for (const handle of handles) {
      if ((await handle.requestPermission(READ)) !== "granted") {
        waiting = [];
        return answer("denied");
      }
    }
  } catch (error) {
    if (isNamed(error, "SecurityError", "NotAllowedError")) return answer("key");
    waiting = [];
    throw error;
  }
  waiting = [];
  return readRemembered(handles);
}
