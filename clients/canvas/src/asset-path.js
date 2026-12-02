// Before Excalidraw is evaluated: its fonts come from beside index.html,
// never from its default CDN (the page's CSP would refuse that anyway).
window.EXCALIDRAW_ASSET_PATH = new URL("./", document.baseURI).href;
