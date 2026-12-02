// dist/licenses.txt: every production dependency the page bundles, with its
// license text where the package ships one, and the fonts' licenses.
import { execFileSync } from "node:child_process";
import { readFileSync, readdirSync, writeFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { dirname, join } from "node:path";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const dirs = execFileSync("npm", ["ls", "--omit=dev", "--all", "--parseable"], { cwd: root, encoding: "utf8" })
  .split("\n").filter((d) => d && d !== root);

const seen = new Set();
const parts = [
  "Seahelm canvas page: third-party software it bundles.",
  "",
  "Fonts (Contents/Resources/canvas/fonts, from @excalidraw/excalidraw):",
  "  Virgil, Excalifont, Xiaolai, Cascadia Code, Nunito, Lilita One, Assistant,",
  "  Liberation Sans — SIL Open Font License 1.1; Comic Shanns — MIT.",
  "",
];
for (const dir of dirs) {
  let pkg;
  try { pkg = JSON.parse(readFileSync(join(dir, "package.json"), "utf8")); } catch { continue; }
  const id = `${pkg.name}@${pkg.version}`;
  if (seen.has(id)) continue;
  seen.add(id);
  const license = typeof pkg.license === "string" ? pkg.license : pkg.license?.type ?? "UNKNOWN";
  const file = readdirSync(dir).find((f) => /^(licen[cs]e|copying|notice)(\..*)?$/i.test(f));
  parts.push("=".repeat(72), `${id} — ${license}`, "=".repeat(72));
  parts.push(file ? readFileSync(join(dir, file), "utf8").trim() : "(the package ships no license file)", "");
}
writeFileSync(join(root, "dist/licenses.txt"), parts.join("\n"));
