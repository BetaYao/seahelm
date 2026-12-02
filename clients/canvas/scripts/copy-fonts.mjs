// Excalidraw fetches its fonts from window.EXCALIDRAW_ASSET_PATH + "fonts/…"
// (a CDN by default). The page sets that to its own directory, so the fonts
// ship beside it and nothing is fetched from the network.
import { cpSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { dirname, join } from "node:path";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
cpSync(join(root, "node_modules/@excalidraw/excalidraw/dist/prod/fonts"),
       join(root, "dist/fonts"), { recursive: true });
