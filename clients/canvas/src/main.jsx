// The page the macOS app's Browser shows for an `.excalidraw` file.
//
// The app owns the file: it reads it, hands the text in with
// `seahelmCanvas.load`, and writes back what this page posts as `change`.
// Nothing here touches the network or storage; the scene lives only in the
// file. Messages to the app go through the `seahelmCanvas` script handler:
//   {type: "ready"}                 the page can take `load`
//   {type: "change", json}          the scene, serialized as a file
//   {type: "error", message}        a file this page cannot read
//   {type: "openLink", url}         a link on an element was clicked
import "./asset-path.js";
import React, { useCallback, useEffect, useRef, useState } from "react";
import { createRoot } from "react-dom/client";
import {
  Excalidraw,
  MainMenu,
  CaptureUpdateAction,
  restore,
  serializeAsJSON,
  convertToExcalidrawElements,
} from "@excalidraw/excalidraw";
import "@excalidraw/excalidraw/index.css";

const post = (message) => window.webkit?.messageHandlers?.seahelmCanvas?.postMessage(message);

/** A file's text as a scene; an empty file is an empty canvas. */
function parseScene(text) {
  if (!text || !text.trim()) return { elements: [], appState: {}, files: {} };
  const data = JSON.parse(text);
  if (data.type && data.type !== "excalidraw") throw new Error(`not an Excalidraw file (type "${data.type}")`);
  return restore(data, null, null);
}

function serialize(api) {
  return serializeAsJSON(api.getSceneElementsIncludingDeleted(), api.getAppState(), api.getFiles(), "local");
}

function Canvas({ initial, theme, langCode, bridge }) {
  const apiRef = useRef(null);
  const lastJSON = useRef(null);
  const timer = useRef(null);

  const flush = useCallback(() => {
    clearTimeout(timer.current);
    timer.current = null;
    const api = apiRef.current;
    if (!api) return null;
    const json = serialize(api);
    if (json !== lastJSON.current) {
      lastJSON.current = json;
      post({ type: "change", json });
    }
    return json;
  }, []);

  useEffect(() => {
    bridge.current = {
      // The file changed under the page (an agent wrote it): show it, keeping
      // the view where it is. The user can undo it like their own edit.
      reload(text) {
        const api = apiRef.current;
        if (!api || text === lastJSON.current) return;
        let scene;
        try {
          scene = parseScene(text);
        } catch (e) {
          post({ type: "error", message: String(e.message || e) });
          return;
        }
        api.addFiles(Object.values(scene.files || {}));
        api.updateScene({
          elements: scene.elements,
          appState: { viewBackgroundColor: scene.appState.viewBackgroundColor },
          captureUpdate: CaptureUpdateAction.IMMEDIATELY,
        });
        lastJSON.current = serialize(api);
      },
      flush,
      // Elements written as Excalidraw's skeleton API takes them
      // (`convertToExcalidrawElements`), added to the scene.
      addSkeleton(skeleton) {
        const api = apiRef.current;
        if (!api) return;
        const added = convertToExcalidrawElements(skeleton, { regenerateIds: true });
        api.updateScene({
          elements: [...api.getSceneElementsIncludingDeleted(), ...added],
          captureUpdate: CaptureUpdateAction.IMMEDIATELY,
        });
        api.scrollToContent(added, { fitToContent: true, animate: true });
      },
    };
  }, [bridge, flush]);

  const onChange = useCallback(() => {
    if (lastJSON.current === null) return; // still settling into the loaded scene
    clearTimeout(timer.current);
    timer.current = setTimeout(flush, 300);
  }, [flush]);

  return (
    <Excalidraw
      excalidrawAPI={(api) => {
        apiRef.current = api;
        // Excalidraw normalizes what it loads; that normal form, not the
        // file's own text, is what an edit is measured against.
        requestAnimationFrame(() => {
          lastJSON.current = serialize(api);
        });
      }}
      initialData={{ ...initial, scrollToContent: true }}
      theme={theme}
      langCode={langCode}
      onChange={onChange}
      onLinkOpen={(element, event) => {
        event.preventDefault();
        if (element.link) post({ type: "openLink", url: element.link });
      }}
      UIOptions={{
        canvasActions: {
          loadScene: false,
          saveToActiveFile: false,
          export: false,
          toggleTheme: false,
          saveAsImage: true,
        },
      }}
    >
      <MainMenu>
        <MainMenu.DefaultItems.SaveAsImage />
        <MainMenu.DefaultItems.SearchMenu />
        <MainMenu.DefaultItems.Help />
        <MainMenu.DefaultItems.ClearCanvas />
        <MainMenu.Separator />
        <MainMenu.DefaultItems.ChangeCanvasBackground />
      </MainMenu>
    </Excalidraw>
  );
}

function App() {
  const [state, setState] = useState(null); // {initial, theme, langCode}
  const [error, setError] = useState(null);
  const bridge = useRef(null);

  useEffect(() => {
    window.seahelmCanvas = {
      load(text, options = {}) {
        if (state || bridge.current) {
          bridge.current?.reload(text);
          return;
        }
        try {
          const initial = parseScene(text);
          setError(null);
          setState({
            initial,
            theme: options.theme === "light" ? "light" : "dark",
            langCode: options.langCode || "en",
          });
        } catch (e) {
          const message = String(e.message || e);
          setError(message);
          post({ type: "error", message });
        }
      },
      setTheme(theme) {
        setState((s) => (s ? { ...s, theme: theme === "light" ? "light" : "dark" } : s));
      },
      flush: () => bridge.current?.flush() ?? null,
      addSkeleton: (skeleton) => bridge.current?.addSkeleton(skeleton),
    };
    post({ type: "ready" });
  }, [state]);

  if (error) {
    return (
      <div style={{ padding: 24, fontFamily: "-apple-system, sans-serif", color: "#888" }}>
        This file cannot be opened as a canvas: {error}
      </div>
    );
  }
  if (!state) return null;
  return <Canvas initial={state.initial} theme={state.theme} langCode={state.langCode} bridge={bridge} />;
}

createRoot(document.getElementById("root")).render(<App />);
