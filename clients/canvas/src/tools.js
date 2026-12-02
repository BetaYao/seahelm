// What the app asks of the page without showing it (`?headless`, in a hidden
// web view): turning Mermaid or Excalidraw's element skeletons into elements
// added to a file's scene, and drawing a scene as a PNG. Mermaid needs a DOM
// to lay a diagram out, which is why this runs in a page at all.
import {
  convertToExcalidrawElements,
  exportToBlob,
  getCommonBounds,
  restore,
  serializeAsJSON,
} from "@excalidraw/excalidraw";

/** A file's text as a scene; an empty file is an empty canvas. */
export function parseScene(text) {
  if (!text || !text.trim()) return { elements: [], appState: {}, files: {} };
  const data = JSON.parse(text);
  if (data.type && data.type !== "excalidraw") throw new Error(`not an Excalidraw file (type "${data.type}")`);
  return restore(data, null, null);
}

const GAP = 80;

/**
 * `sceneText` with the elements `input` describes added below what is there
 * (left edges aligned), as the file's new text.
 *   input.mermaid   Mermaid source
 *   input.elements  an array of element skeletons (or whole elements)
 */
export async function compose(sceneText, input) {
  const scene = parseScene(sceneText);
  let added;
  let files = {};
  if (typeof input?.mermaid === "string") {
    const { parseMermaidToExcalidraw } = await import("@excalidraw/mermaid-to-excalidraw");
    const parsed = await parseMermaidToExcalidraw(input.mermaid);
    added = convertToExcalidrawElements(parsed.elements, { regenerateIds: true });
    files = parsed.files || {};
  } else if (Array.isArray(input?.elements)) {
    added = convertToExcalidrawElements(input.elements, { regenerateIds: true });
  } else {
    throw new Error("give mermaid or elements");
  }
  if (added.length === 0) throw new Error("nothing to add");

  const live = scene.elements.filter((e) => !e.isDeleted);
  if (live.length) {
    const [left, , , bottom] = getCommonBounds(live);
    const [minX, minY] = getCommonBounds(added);
    const dx = left - minX;
    const dy = bottom + GAP - minY;
    added = added.map((e) => ({ ...e, x: e.x + dx, y: e.y + dy }));
  }
  const json = serializeAsJSON([...scene.elements, ...added], scene.appState,
                               { ...scene.files, ...files }, "local");
  return { json, added: added.length };
}

/** The scene as a PNG data URL. */
export async function png(sceneText, options = {}) {
  const scene = parseScene(sceneText);
  const elements = scene.elements.filter((e) => !e.isDeleted);
  if (elements.length === 0) throw new Error("the canvas is empty");
  const blob = await exportToBlob({
    elements,
    files: scene.files,
    mimeType: "image/png",
    exportPadding: 24,
    appState: {
      ...scene.appState,
      exportBackground: true,
      exportWithDarkMode: !!options.dark,
      exportScale: options.scale || 2,
    },
  });
  return await new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(reader.result);
    reader.onerror = () => reject(reader.error);
    reader.readAsDataURL(blob);
  });
}
