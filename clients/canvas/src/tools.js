// What the app asks of the page without showing it (`?headless`, in a hidden
// web view): turning Mermaid or Excalidraw's element skeletons into elements
// added to a file's scene, and drawing a scene as a PNG. Mermaid needs a DOM
// to lay a diagram out, which is why this runs in a page at all.
import {
  convertToExcalidrawElements,
  exportToBlob,
  exportToCanvas,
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
 * Mermaid sizes each node for its own font; drawn in Excalidraw's wider hand
 * font, a short label can no longer fit even one word, and breaks inside it
 * ("Y / ou" in a small circle). Widen such a node about its middle so its
 * longest word fits. Only once the fonts are loaded (measured in them).
 */
function fitWords(skeleton) {
  const ctx = document.createElement("canvas").getContext("2d");
  const room = { rectangle: 1, ellipse: Math.SQRT1_2, diamond: 0.5 };
  return skeleton.map((el) => {
    const share = room[el.type];
    const text = el.label?.text;
    if (!share || typeof text !== "string" || typeof el.width !== "number") return el;
    const size = el.label.fontSize || 20;
    ctx.font = `${size}px Excalifont, Xiaolai, sans-serif`;
    // CJK breaks between any two characters, so only spaced words count.
    const longest = Math.max(0, ...text.split(/\s+/).filter((w) => !/[\u3000-\u9fff\uac00-\ud7af]/.test(w))
      .map((w) => ctx.measureText(w).width));
    const needed = (longest + 2 * 5 + 8) / share; // the bound text's padding, and a little slack
    if (needed <= el.width) return el;
    const grow = needed - el.width;
    const out = { ...el, x: el.x - grow / 2, width: needed };
    if (el.type !== "rectangle" && typeof el.height === "number") {
      // A circle squeezed narrow and tall: keep it round enough to read.
      out.height = Math.max(el.height, needed * 0.6);
      out.y = el.y - (out.height - el.height) / 2;
    }
    return out;
  });
}

/**
 * `sceneText` with the elements `input` describes added below what is there
 * (left edges aligned), as the file's new text.
 *   input.mermaid   Mermaid source
 *   input.elements  an array of element skeletons (or whole elements)
 */
export async function compose(sceneText, input) {
  const scene = parseScene(sceneText);
  let skeleton;
  let fromMermaid = false;
  let files = {};
  if (typeof input?.mermaid === "string") {
    const { parseMermaidToExcalidraw } = await import("@excalidraw/mermaid-to-excalidraw");
    const parsed = await parseMermaidToExcalidraw(input.mermaid);
    skeleton = parsed.elements;
    files = parsed.files || {};
    fromMermaid = true;
  } else if (Array.isArray(input?.elements)) {
    skeleton = input.elements;
  } else {
    throw new Error("give mermaid or elements");
  }
  const convert = () => convertToExcalidrawElements(structuredClone(skeleton), { regenerateIds: true });
  let added = convert();
  if (added.length === 0) throw new Error("nothing to add");
  // Text is measured to fit its box as it is converted, in the font it will
  // be drawn in — which a page that never mounted Excalidraw has not loaded,
  // so the first measure is in a stand-in font and the words overflow once
  // drawn. Drawing loads the fonts (for just the characters used); then
  // convert again, measuring in the real ones.
  await exportToCanvas({ elements: added, files, appState: { exportBackground: false } });
  await document.fonts.ready;
  if (fromMermaid) skeleton = fitWords(skeleton);
  added = convert();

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
