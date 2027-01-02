// Validates the translation packs. It fails on: malformed or duplicate-key JSON, a pack that lacks
// a key English has, keys English does not have, empty values, placeholders that differ from
// English, a registry entry without a file (or the reverse), a Rust enum that disagrees with the
// registry, and UI code that asks for a key English does not define.
//   node scripts/check-locales.mjs          check everything
//   node scripts/check-locales.mjs --report print a per-language table
import { readFileSync, readdirSync, existsSync } from "node:fs";
import { join, dirname } from "node:path";
import { fileURLToPath } from "node:url";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const localeDir = join(root, "src", "locales");
const problems = [];
const fail = (message) => problems.push(message);

/** JSON.parse keeps the last of two equal keys, so find duplicates in the raw text. */
function duplicateKeys(text) {
  const seen = new Set();
  const dupes = [];
  for (const match of text.matchAll(/^\s*"((?:[^"\\]|\\.)*)"\s*:/gm)) {
    if (seen.has(match[1])) dupes.push(match[1]);
    seen.add(match[1]);
  }
  return dupes;
}

const placeholders = (text) => [...text.matchAll(/\{(\w+)\}/g)].map((m) => m[1]).sort().join(",");

const registryText = readFileSync(join(root, "src", "languages.ts"), "utf8");
const registry = [...registryText.matchAll(/\{\s*code:\s*"([^"]+)",\s*native:\s*"([^"]+)",\s*locale:\s*"([^"]+)",\s*dir:\s*"(ltr|rtl)",\s*review:\s*"(source|machine|reviewed)"\s*\}/g)].map(
  (m) => ({ code: m[1], native: m[2], locale: m[3], dir: m[4], review: m[5] }),
);
if (registry.length === 0) fail("languages.ts: no languages found");
const codes = registry.map((l) => l.code);
if (new Set(codes).size !== codes.length) fail("languages.ts: a language code is listed twice");
if (codes[0] !== "en") fail("languages.ts: English must be first");

const files = readdirSync(localeDir).filter((f) => f.endsWith(".json")).map((f) => f.replace(/\.json$/, ""));
for (const code of codes) if (!files.includes(code)) fail(`locales/${code}.json is missing`);
for (const file of files) if (!codes.includes(file)) fail(`locales/${file}.json is not in languages.ts`);

const packs = {};
for (const code of codes) {
  const path = join(localeDir, `${code}.json`);
  if (!existsSync(path)) continue;
  const text = readFileSync(path, "utf8");
  try {
    packs[code] = JSON.parse(text);
  } catch (error) {
    fail(`${code}.json: not valid JSON (${error.message})`);
    continue;
  }
  for (const key of duplicateKeys(text)) fail(`${code}.json: duplicate key "${key}"`);
}

const en = packs.en ?? {};
const report = [];
for (const code of codes) {
  const pack = packs[code];
  if (!pack || code === "en") continue;
  let missing = 0;
  for (const key of Object.keys(en)) {
    if (!(key in pack)) {
      missing += 1;
      fail(`${code}.json: missing key "${key}"`);
      continue;
    }
    if (typeof pack[key] !== "string" || pack[key].trim() === "") fail(`${code}.json: empty value for "${key}"`);
    else if (placeholders(pack[key]) !== placeholders(en[key])) {
      fail(`${code}.json: placeholders of "${key}" differ from English ({${placeholders(en[key])}} vs {${placeholders(pack[key])}})`);
    }
  }
  for (const key of Object.keys(pack)) if (!(key in en)) fail(`${code}.json: unknown key "${key}"`);
  report.push({ code, keys: Object.keys(pack).length, missing });
}
for (const [key, value] of Object.entries(en)) if (typeof value !== "string" || value.trim() === "") fail(`en.json: empty value for "${key}"`);

// Keys used in the UI must exist in English. Template keys such as `settings.${mode}` are skipped.
function walk(dir) {
  return readdirSync(dir, { withFileTypes: true }).flatMap((entry) => {
    const path = join(dir, entry.name);
    if (entry.isDirectory()) return entry.name === "locales" ? [] : walk(path);
    return /\.(ts|tsx)$/.test(entry.name) ? [path] : [];
  });
}
for (const file of walk(join(root, "src"))) {
  const text = readFileSync(file, "utf8");
  for (const match of text.matchAll(/\bt\(\s*"([\w.]+)"/g)) {
    if (!(match[1] in en)) fail(`${file.replace(root + "/", "")}: uses unknown key "${match[1]}"`);
  }
  for (const match of text.matchAll(/label:\s*"((?:nav|state|settings)\.[\w.]+)"/g)) {
    if (!(match[1] in en)) fail(`${file.replace(root + "/", "")}: uses unknown key "${match[1]}"`);
  }
}

// The Rust settings enum must accept exactly the registry's codes.
const modelPath = join(root, "..", "crates", "vshare-core", "src", "model.rs");
if (existsSync(modelPath)) {
  const model = readFileSync(modelPath, "utf8");
  const block = model.match(/pub enum Language \{([\s\S]*?)\n\}/);
  const rustCodes = block ? [...block[1].matchAll(/serde\(rename = "([^"]+)"/g)].map((m) => m[1]) : [];
  if (rustCodes.slice().sort().join() !== codes.slice().sort().join()) {
    fail(`model.rs Language enum (${rustCodes.join(", ")}) does not match languages.ts (${codes.join(", ")})`);
  }
}

if (process.argv.includes("--report")) {
  console.log("language   keys  missing  review   dir");
  for (const l of registry) {
    const r = report.find((x) => x.code === l.code);
    console.log(`${l.code.padEnd(9)}  ${String(r ? r.keys : Object.keys(en).length).padStart(4)}  ${String(r ? r.missing : 0).padStart(7)}  ${l.review.padEnd(7)}  ${l.dir}`);
  }
}
if (problems.length > 0) {
  console.error(problems.join("\n"));
  console.error(`\n${problems.length} problem(s) in the translation packs.`);
  process.exit(1);
}
console.log(`Locale check passed: ${codes.length} languages, ${Object.keys(en).length} keys each.`);
