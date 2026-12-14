#!/usr/bin/env node
// Ship a new version:  npm run release 0.1.1
//
// Bumps the version in package.json, package-lock.json, tauri.conf.json, Cargo.toml and
// Cargo.lock, commits, tags v0.1.1 and pushes. GitHub Actions then builds every platform
// and publishes the release; installed copies of CutForge offer the update.
import { readFileSync, writeFileSync } from "node:fs";
import { execFileSync } from "node:child_process";

const version = process.argv[2];
const fail = (msg) => {
  console.error(msg);
  process.exit(1);
};
if (!/^\d+\.\d+\.\d+$/.test(version ?? "")) fail("Usage: npm run release <major.minor.patch>, e.g. npm run release 0.1.1");

const git = (...args) => execFileSync("git", args, { encoding: "utf8" }).trim();
const run = (...args) => execFileSync("git", args, { stdio: "inherit" });

if (git("status", "--porcelain")) fail("You have uncommitted changes. Commit them first, then run this again.");
if (git("rev-parse", "--abbrev-ref", "HEAD") !== "main") fail("Switch to the main branch first.");
if (git("tag", "-l", `v${version}`)) fail(`v${version} already exists. Pick a higher version.`);

const current = JSON.parse(readFileSync("package.json", "utf8")).version;
const newer = (a, b) => {
  const [x, y] = [a, b].map((v) => v.split(".").map(Number));
  for (let i = 0; i < 3; i++) if (x[i] !== y[i]) return x[i] > y[i];
  return false;
};
if (!newer(version, current)) fail(`${version} must be higher than the current ${current}, or installed apps won't update.`);

const editJson = (path, edit) => {
  const data = JSON.parse(readFileSync(path, "utf8"));
  edit(data);
  writeFileSync(path, JSON.stringify(data, null, 2) + "\n");
};
const editText = (path, pattern, replacement) => {
  const text = readFileSync(path, "utf8");
  if (!pattern.test(text)) fail(`Couldn't find the version in ${path}`);
  writeFileSync(path, text.replace(pattern, replacement));
};

editJson("package.json", (d) => (d.version = version));
editJson("package-lock.json", (d) => {
  d.version = version;
  if (d.packages?.[""]) d.packages[""].version = version;
});
editJson("src-tauri/tauri.conf.json", (d) => (d.version = version));
editText("src-tauri/Cargo.toml", /^version = ".*"$/m, `version = "${version}"`);
editText("src-tauri/Cargo.lock", /(name = "cutforge"\nversion = )".*"/, `$1"${version}"`);

run("add", "package.json", "package-lock.json", "src-tauri/tauri.conf.json", "src-tauri/Cargo.toml", "src-tauri/Cargo.lock");
run("commit", "-m", `Release v${version}`);
run("tag", "-a", `v${version}`, "-m", `CutForge v${version}`);
run("push", "origin", "main");
run("push", "origin", `v${version}`);

console.log(`\nv${version} is on its way. Follow the build at https://github.com/Dufji/cutforge/actions`);
console.log("It publishes itself when every platform has built; installed apps then offer the update.");
